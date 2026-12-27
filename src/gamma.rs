//! Software dimming and colour temperature through the GDI gamma ramp, applied to every attached display.
use crate::calibration::{self, Curve};
use crate::hdr;
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

/// How often color profiles, HDR and refused settings are looked at while the UI shows them, and otherwise.
const CHECK: Duration = Duration::from_secs(3);
const CHECK_HIDDEN: Duration = Duration::from_secs(30);
/// Checks in a row that must fail before a setting counts as refused; locking or waking the PC fails for a moment too.
const REFUSED_AFTER: u32 = 2;
/// Drivers round the ramp, so a readback this close (about 2%) counts as accepted.
const TOLERANCE: u16 = 1311;

#[repr(C)]
struct DisplayDevice {
    cb: u32,
    name: [u16; 32],
    string: [u16; 128],
    flags: u32,
    id: [u16; 128],
    key: [u16; 128],
}

#[link(name = "user32")]
unsafe extern "system" {
    fn EnumDisplayDevicesW(device: *const u16, index: u32, out: *mut DisplayDevice, flags: u32) -> i32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDCW(driver: *const u16, device: *const u16, port: *const u16, mode: *const c_void) -> *mut c_void;
    fn DeleteDC(dc: *mut c_void) -> i32;
    fn SetDeviceGammaRamp(dc: *mut c_void, ramp: *const c_void) -> i32;
    fn GetDeviceGammaRamp(dc: *mut c_void, ramp: *mut c_void) -> i32;
    fn GetICMProfileW(dc: *mut c_void, len: *mut u32, path: *mut u16) -> i32;
}

type Ramp = [[u16; 256]; 3];

/// Per-channel multipliers for a colour temperature, normalised so 6500 K is neutral.
pub fn kelvin_to_rgb(kelvin: f64) -> [f64; 3] {
    fn raw(k: f64) -> [f64; 3] {
        let t = k.clamp(1000.0, 10000.0) / 100.0;
        let r = if t <= 66.0 { 255.0 } else { 329.698727446 * (t - 60.0).powf(-0.1332047592) };
        let g = if t <= 66.0 { 99.4708025861 * t.ln() - 161.1195681661 } else { 288.1221695283 * (t - 60.0).powf(-0.0755148492) };
        let b = if t >= 66.0 { 255.0 } else if t <= 19.0 { 0.0 } else { 138.5177312231 * (t - 10.0).ln() - 305.0447927307 };
        [r, g, b].map(|c| c.clamp(0.0, 255.0))
    }
    let (c, white) = (raw(kelvin), raw(6500.0));
    [0, 1, 2].map(|i| (c[i] / white[i]).min(1.0))
}

fn ramp(brightness: f64, kelvin: f64, calibration: Option<&Curve>) -> Ramp {
    let mult = kelvin_to_rgb(kelvin);
    let mut r = [[0u16; 256]; 3];
    for (c, m) in mult.iter().enumerate() {
        for i in 0..256 {
            let v = i as f64 / 255.0 * brightness.clamp(0.0, 1.0) * m;
            // The calibration corrects what is finally shown, so it comes after Ember's own change.
            r[c][i] = (calibration.map_or(v, |cal| cal.at(c, v)) * 65535.0).round() as u16;
        }
    }
    r
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Problem {
    /// Windows HDR is on, where gamma ramps have no defined effect.
    Hdr,
    /// The driver did not take the ramp.
    Refused,
}

#[derive(Serialize)]
pub struct Issue {
    /// The monitor's name; empty when Windows has none.
    name: String,
    kind: Problem,
}

#[derive(Default)]
struct Screen {
    name: String,
    hdr: bool,
    /// Checks in a row in which the ramp did not take.
    failed: u32,
    /// The color profile the calibration was read from, with its modification time.
    profile: Option<(PathBuf, Option<SystemTime>)>,
    calibration: Option<Curve>,
}

impl Screen {
    fn load_calibration(&mut self, dc: *mut c_void) {
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let found = unsafe { GetICMProfileW(dc, &mut len, buf.as_mut_ptr()) } != 0;
        let profile = found.then(|| {
            let path = PathBuf::from(text(&buf));
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            (path, modified)
        });
        if profile != self.profile {
            self.calibration = profile.as_ref().and_then(|(path, _)| calibration::load(path));
            self.profile = profile;
        }
    }

    fn problem(&self) -> Option<Problem> {
        if self.hdr {
            Some(Problem::Hdr)
        } else {
            (self.failed >= REFUSED_AFTER).then_some(Problem::Refused)
        }
    }
}

/// What is known about the attached displays, by device name.
#[derive(Default)]
pub struct Screens {
    screens: HashMap<String, Screen>,
    checked: Option<Instant>,
}

impl Screens {
    /// Applies the values to all attached displays, on top of each monitor's own calibration. Without `force` a display
    /// that already has them is left alone, because reading a ramp costs a fraction of writing one.
    pub fn apply(&mut self, brightness: f64, kelvin: f64, force: bool, ui_visible: bool) {
        let check = self.checked.is_none_or(|t| t.elapsed() >= if ui_visible { CHECK } else { CHECK_HIDDEN });
        let mut monitors = HashMap::new();
        if check {
            self.checked = Some(Instant::now());
            monitors = hdr::monitors();
        }
        let mut attached = Vec::new();
        for_each_display(|device, dc| {
            let new = !self.screens.contains_key(&device);
            let screen = self.screens.entry(device.clone()).or_default();
            if check || new {
                screen.load_calibration(dc);
            }
            let ramp = ramp(brightness, kelvin, screen.calibration.as_ref());
            if !force && !check && !new && read(dc).is_some_and(|now| close(&now, &ramp)) {
                attached.push(device);
                return;
            }
            let accepted = unsafe { SetDeviceGammaRamp(dc, ramp.as_ptr() as *const c_void) } != 0;
            if check {
                if let Some(m) = monitors.remove(&device) {
                    (screen.name, screen.hdr) = (m.name, m.hdr);
                }
                screen.failed = if accepted && took(dc, &ramp) { 0 } else { screen.failed + 1 };
            }
            attached.push(device);
        });
        self.screens.retain(|device, _| attached.contains(device));
    }

    /// Displays that currently can't show what Ember asks for.
    pub fn issues(&self) -> Vec<Issue> {
        let mut out: Vec<Issue> = self.screens.values().filter_map(|s| Some(Issue { name: s.name.clone(), kind: s.problem()? })).collect();
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
}

/// Whether the display really has this ramp: Windows reports success for some ramps it ignores.
fn took(dc: *mut c_void, ramp: &Ramp) -> bool {
    // If it can't be read, go by the reported success.
    read(dc).is_none_or(|now| close(&now, ramp))
}

fn read(dc: *mut c_void) -> Option<Ramp> {
    let mut now: Ramp = [[0; 256]; 3];
    (unsafe { GetDeviceGammaRamp(dc, now.as_mut_ptr() as *mut c_void) } != 0).then_some(now)
}

fn close(a: &Ramp, b: &Ramp) -> bool {
    a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| a.abs_diff(*b) <= TOLERANCE)
}

fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(s.split(|c| *c == 0).next().unwrap_or_default())
}

fn for_each_display(mut f: impl FnMut(String, *mut c_void)) {
    let driver: Vec<u16> = "DISPLAY\0".encode_utf16().collect();
    let mut dev: DisplayDevice = unsafe { std::mem::zeroed() };
    for index in 0.. {
        dev.cb = std::mem::size_of::<DisplayDevice>() as u32;
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut dev, 0) } == 0 {
            break;
        }
        if dev.flags & 1 == 0 {
            continue; // not attached to the desktop
        }
        let dc = unsafe { CreateDCW(driver.as_ptr(), dev.name.as_ptr(), std::ptr::null(), std::ptr::null()) };
        if dc.is_null() {
            continue;
        }
        f(text(&dev.name), dc);
        unsafe { DeleteDC(dc) };
    }
}

/// Applies the values once, without remembering anything about the displays.
pub fn apply(brightness: f64, kelvin: f64) {
    Screens::default().apply(brightness, kelvin, true, false);
}

/// Back to neutral, which for a calibrated monitor is its calibration.
pub fn reset() {
    apply(1.0, 6500.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_is_identity() {
        let r = ramp(1.0, 6500.0, None);
        assert_eq!(r[0][255], 65535);
        assert_eq!(r[1][128], 128 * 257);
    }

    #[test]
    fn neutral_keeps_the_calibration_and_dimming_goes_through_it() {
        let cal = Curve::Power([[2.0, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 0.0, 0.8]]);
        let r = ramp(1.0, 6500.0, Some(&cal));
        assert_eq!((r[0][255], r[1][255], r[2][255]), (65535, 65535, 52428));
        let r = ramp(0.5, 6500.0, Some(&cal));
        assert_eq!((r[0][255], r[2][255]), (16384, 26214));
    }

    #[test]
    fn rounding_is_not_a_refusal() {
        let want = ramp(0.6, 3000.0, None);
        assert!(close(&want.map(|c| c.map(|v| v & 0xff00)), &want));
        assert!(!close(&ramp(1.0, 6500.0, None), &want));
    }

    #[test]
    fn only_lasting_failures_are_reported() {
        let problem = |hdr, failed| Screen { hdr, failed, ..Default::default() }.problem();
        assert!(problem(false, 0).is_none() && problem(false, 1).is_none());
        assert!(problem(false, 2) == Some(Problem::Refused));
        assert!(problem(true, 2) == Some(Problem::Hdr));
    }

    #[test]
    fn warm_cuts_blue_most() {
        let m = kelvin_to_rgb(2700.0);
        assert!(m[0] > m[1] && m[1] > m[2]);
    }
}
