//! Software dimming and colour temperature through the GDI gamma ramp, applied to every attached display.
use std::ffi::c_void;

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

pub fn ramp(brightness: f64, kelvin: f64) -> Ramp {
    let mult = kelvin_to_rgb(kelvin);
    let mut r = [[0u16; 256]; 3];
    for (c, m) in mult.iter().enumerate() {
        for i in 0..256 {
            r[c][i] = (i as f64 * 257.0 * brightness.clamp(0.0, 1.0) * m).round() as u16;
        }
    }
    r
}

/// Applies the ramp to all attached displays; returns how many accepted it.
pub fn apply(brightness: f64, kelvin: f64) -> usize {
    let ramp = ramp(brightness, kelvin);
    let mut accepted = 0;
    let mut dev: DisplayDevice = unsafe { std::mem::zeroed() };
    for index in 0.. {
        dev.cb = std::mem::size_of::<DisplayDevice>() as u32;
        if unsafe { EnumDisplayDevicesW(std::ptr::null(), index, &mut dev, 0) } == 0 {
            break;
        }
        if dev.flags & 1 == 0 {
            continue; // not attached to the desktop
        }
        let driver: Vec<u16> = "DISPLAY\0".encode_utf16().collect();
        let dc = unsafe { CreateDCW(driver.as_ptr(), dev.name.as_ptr(), std::ptr::null(), std::ptr::null()) };
        if dc.is_null() {
            continue;
        }
        if unsafe { SetDeviceGammaRamp(dc, ramp.as_ptr() as *const c_void) } != 0 {
            accepted += 1;
        }
        unsafe { DeleteDC(dc) };
    }
    accepted
}

pub fn reset() {
    apply(1.0, 6500.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutral_is_identity() {
        let r = ramp(1.0, 6500.0);
        assert_eq!(r[0][255], 65535);
        assert_eq!(r[1][128], 128 * 257);
    }

    #[test]
    fn warm_cuts_blue_most() {
        let m = kelvin_to_rgb(2700.0);
        assert!(m[0] > m[1] && m[1] > m[2]);
    }
}
