//! The small notice in the corner of the screen after a shortcut. It is a plain layered window drawn in code: a web
//! page would load WebView2 for every key press. It lives on its own thread, because the main one is busy writing gamma
//! ramps right when a brightness toast moves, and has no window at all while nothing is shown.
use crate::gamma::kelvin_to_rgb;
use crate::icon::icon_rgba;
use crate::schedule::{B_MAX, B_MIN, K_MAX, K_MIN};
use std::ffi::c_void;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

const FADE_IN: f32 = 0.2;
const FADE_OUT: f32 = 0.35;
const HOLD: Duration = Duration::from_millis(1500);
/// Time constant with which the bar follows a new value.
const BAR_TAU: f32 = 0.06;

// Sizes at 100% display scaling.
const WIDTH: f32 = 256.0;
const HEIGHT: f32 = 46.0;
const HEIGHT_BAR: f32 = 62.0;
const SHADOW: f32 = 14.0;
/// Distance from the card to the edges of the work area.
const GAP: f32 = 18.0;
const SLIDE: f32 = 12.0;
/// Text is drawn this much larger and scaled down, because GDI bends small letters to whole pixels.
const FINE: usize = 4;

const PANEL: [f32; 3] = [27.0, 23.0, 36.0]; // #1b1724
const LINE: [f32; 3] = [255.0, 235.0, 215.0];
const TEXT: [f32; 3] = [243.0, 235.0, 226.0]; // #f3ebe2
const LABEL: [f32; 3] = [203.0, 194.0, 206.0]; // between --text and --dim, for reading at a glance

#[derive(Clone, Copy, PartialEq)]
pub enum Bar {
    None,
    Brightness(f64),
    Kelvin(f64),
}

impl Bar {
    /// Position on the bar, 0 to 1.
    fn level(self) -> f32 {
        match self {
            Bar::None => 0.0,
            Bar::Brightness(b) => ((b - B_MIN) / (B_MAX - B_MIN)).clamp(0.0, 1.0) as f32,
            Bar::Kelvin(k) => ((k - K_MIN) / (K_MAX - K_MIN)).clamp(0.0, 1.0) as f32,
        }
    }

    fn color(self, t: f32) -> [f32; 3] {
        match self {
            Bar::Kelvin(_) => kelvin_to_rgb(K_MIN + t as f64 * (K_MAX - K_MIN)).map(|c| c as f32 * 255.0),
            _ => mix([74.0, 65.0, 92.0], [243.0, 226.0, 203.0], t),
        }
    }
}

pub struct Toast {
    pub label: String,
    pub value: String,
    pub bar: Bar,
}

/// Hands toasts to their thread, which starts with the first one.
#[derive(Default)]
pub struct Toaster(Option<Sender<Toast>>);

impl Toaster {
    pub fn show(&mut self, toast: Toast) {
        let tx = self.0.get_or_insert_with(|| {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                while let Ok(toast) = rx.recv() {
                    run(toast, &rx);
                }
            });
            tx
        });
        let _ = tx.send(toast);
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}
#[repr(C)]
struct MonitorInfo {
    size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
}
#[repr(C)]
#[derive(Default)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    ppm: [i32; 2],
    colors: [u32; 3],
}
#[repr(C)]
struct WinMsg {
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
    private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: isize, menu: isize, instance: isize, param: *const c_void) -> isize;
    fn DestroyWindow(hwnd: isize) -> i32;
    fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
    fn UpdateLayeredWindow(hwnd: isize, screen: isize, pos: *const Point, size: *const Point, dc: isize, src: *const Point, key: u32, blend: *const [u8; 4], flags: u32) -> i32;
    fn PeekMessageW(msg: *mut WinMsg, hwnd: isize, min: u32, max: u32, remove: u32) -> i32;
    fn DispatchMessageW(msg: *const WinMsg) -> isize;
    fn GetForegroundWindow() -> isize;
    fn MonitorFromWindow(hwnd: isize, flags: u32) -> isize;
    fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
    fn SystemParametersInfoW(action: u32, param: u32, out: *mut c_void, flags: u32) -> i32;
    fn DrawTextW(dc: isize, text: *const u16, len: i32, rect: *mut Rect, format: u32) -> i32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: isize) -> isize;
    fn DeleteDC(dc: *mut c_void) -> i32;
    fn CreateDIBSection(dc: isize, info: *const BitmapInfo, usage: u32, bits: *mut *mut u32, section: isize, offset: u32) -> isize;
    fn SelectObject(dc: isize, object: isize) -> isize;
    fn DeleteObject(object: isize) -> i32;
    fn CreateFontW(h: i32, w: i32, esc: i32, orient: i32, weight: i32, italic: u32, under: u32, strike: u32, charset: u32, out: u32, clip: u32, quality: u32, pitch: u32, face: *const u16) -> isize;
    fn SetTextColor(dc: isize, color: u32) -> u32;
    fn SetBkMode(dc: isize, mode: i32) -> i32;
    fn GdiFlush() -> i32;
}
#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(monitor: isize, kind: i32, x: *mut u32, y: *mut u32) -> i32;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmFlush() -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// A 32-bit top-down bitmap with a device context to draw on.
struct Canvas {
    dc: isize,
    bitmap: isize,
    old: isize,
    bits: *mut u32,
    w: usize,
    h: usize,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Option<Canvas> {
        let info = BitmapInfo { size: 40, width: w as i32, height: -(h as i32), planes: 1, bits: 32, ..Default::default() };
        unsafe {
            let dc = CreateCompatibleDC(0);
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut bits, 0, 0);
            if bitmap == 0 {
                DeleteDC(dc as *mut c_void);
                return None;
            }
            Some(Canvas { dc, bitmap, old: SelectObject(dc, bitmap), bits, w, h })
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.w * self.h)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc as *mut c_void);
        }
    }
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// Distance from a point to a rounded rectangle, negative inside it.
fn rounded(x: f32, y: f32, r: [f32; 4], radius: f32) -> f32 {
    let dx = (r[0] + radius - x).max(x - r[2] + radius);
    let dy = (r[1] + radius - y).max(y - r[3] + radius);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

/// How much of a pixel lies inside a shape at this distance.
fn cover(distance: f32) -> f32 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// The toast without its bar, which moves: the card, the icon and the text, in color and opacity.
struct Card {
    w: usize,
    h: usize,
    scale: f32,
    pixels: Vec<([f32; 3], f32)>,
}

fn over(dst: &mut ([f32; 3], f32), color: [f32; 3], a: f32) {
    let out = a + dst.1 * (1.0 - a);
    if a > 0.0 && out > 0.0 {
        *dst = (mix(dst.0, color, a / out), out);
    }
}

impl Card {
    fn new(toast: &Toast, scale: f32) -> Option<Card> {
        let s = |v: f32| v * scale;
        let height = if toast.bar == Bar::None { HEIGHT } else { HEIGHT_BAR };
        let (w, h) = (s(WIDTH + 2.0 * SHADOW).ceil() as usize, s(height + 2.0 * SHADOW).ceil() as usize);
        let rect = [s(SHADOW), s(SHADOW), s(SHADOW + WIDTH), s(SHADOW + height)];
        let mut pixels = vec![([0.0; 3], 0.0); w * h];
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let px = &mut pixels[y * w + x];
                let shadow = (1.0 - rounded(fx, fy - s(3.0), rect, s(12.0)).max(0.0) / s(SHADOW - 3.0)).max(0.0);
                over(px, [0.0; 3], 0.32 * shadow * shadow);
                let d = rounded(fx, fy, rect, s(12.0));
                over(px, PANEL, cover(d) * 0.97);
                over(px, LINE, cover(d) * cover(-d - scale.max(1.0)) * 0.13);
            }
        }
        // The first line sits in the middle of a card without a bar.
        let middle = SHADOW + if toast.bar == Bar::None { HEIGHT / 2.0 } else { 23.0 };
        let n = s(20.0).round() as usize;
        let (ix, iy) = (s(SHADOW + 14.0) as usize, s(middle - 10.0) as usize);
        for (i, p) in icon_rgba(n).chunks_exact(4).enumerate() {
            over(&mut pixels[(iy + i / n) * w + ix + i % n], [p[0], p[1], p[2]].map(f32::from), p[3] as f32 / 255.0);
        }
        let line = |x0: f32| Rect { left: s(x0) as i32, top: s(middle - 14.0) as i32, right: s(SHADOW + WIDTH - 16.0) as i32, bottom: s(middle + 14.0) as i32 };
        let mut card = Card { w, h, scale, pixels };
        let used = card.text(&toast.label, line(SHADOW + 43.0), ("Segoe UI", 14.0, 600), LABEL, false)?;
        let mut value = line(0.0);
        value.left = used + s(12.0) as i32;
        card.text(&toast.value, value, ("Bahnschrift", 19.0, 400), TEXT, true)?;
        Some(card)
    }

    /// Draws one line of text, shortened with an ellipsis if needed; returns where it ends.
    fn text(&mut self, text: &str, rect: Rect, font: (&str, f32, i32), color: [f32; 3], right: bool) -> Option<i32> {
        // GDI leaves no opacity behind, so white text on black gives the coverage.
        let n = FINE as i32;
        let mut canvas = Canvas::new(self.w * FINE, (rect.bottom - rect.top) as usize * FINE)?;
        let text = wide(text);
        let mut fine = Rect { left: rect.left * n, top: 0, right: rect.right * n, bottom: (rect.bottom - rect.top) * n };
        let mut measured = fine;
        unsafe {
            let height = -(font.1 * self.scale * FINE as f32).round() as i32;
            let handle = CreateFontW(height, 0, 0, 0, font.2, 0, 0, 0, 1, 0, 0, 4, 0, wide(font.0).as_ptr()); // ANTIALIASED_QUALITY
            let old = SelectObject(canvas.dc, handle);
            SetTextColor(canvas.dc, 0x00FF_FFFF);
            SetBkMode(canvas.dc, 1);
            let format = 0x0004 | 0x0020 | 0x0800 | 0x8000 | if right { 0x0002 } else { 0 }; // VCENTER, SINGLELINE, NOPREFIX, END_ELLIPSIS, RIGHT
            DrawTextW(canvas.dc, text.as_ptr(), -1, &mut measured, format | 0x0400); // CALCRECT
            DrawTextW(canvas.dc, text.as_ptr(), -1, &mut fine, format);
            SelectObject(canvas.dc, old);
            DeleteObject(handle);
        }
        let start = rect.top as usize * self.w;
        let mut sums = vec![0u32; self.w * (rect.bottom - rect.top) as usize];
        for (i, p) in canvas.pixels().iter().enumerate() {
            sums[i / (self.w * FINE) / FINE * self.w + i % (self.w * FINE) / FINE] += *p >> 8 & 0xff;
        }
        for (dst, sum) in self.pixels[start..].iter_mut().zip(sums) {
            over(dst, color, sum as f32 / (255 * FINE * FINE) as f32);
        }
        Some(measured.right / n)
    }

    /// The finished picture, with the bar at `level`, as premultiplied BGRA.
    fn paint(&self, bar: Bar, level: f32, out: &mut [u32]) {
        let s = |v: f32| v * self.scale;
        let (x0, x1, y) = (s(SHADOW + 16.0), s(SHADOW + WIDTH - 16.0), s(SHADOW + 46.0));
        let knob = x0 + s(5.0) + (x1 - x0 - s(10.0)) * level;
        for (i, (out, px)) in out.iter_mut().zip(&self.pixels).enumerate() {
            let mut px = *px;
            let (fx, fy) = ((i % self.w) as f32 + 0.5, (i / self.w) as f32 + 0.5);
            if bar != Bar::None && (fy - y).abs() < s(8.0) {
                let color = bar.color(((fx - x0) / (x1 - x0)).clamp(0.0, 1.0));
                let track = cover(rounded(fx, fy, [x0, y - s(2.0), x1, y + s(2.0)], s(2.0)));
                over(&mut px, color, track * if fx <= knob { 1.0 } else { 0.22 });
                let d = (fx - knob).hypot(fy - y);
                over(&mut px, PANEL, cover(d - s(7.0)));
                over(&mut px, [255.0; 3], cover(d - s(5.0)));
            }
            let c = px.0.map(|c| (c * px.1).round() as u32);
            *out = ((px.1 * 255.0).round() as u32) << 24 | c[0] << 16 | c[1] << 8 | c[2];
        }
    }
}

/// Work area and scale of the monitor with the window in front.
fn place() -> Option<(Rect, f32)> {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), 1); // the primary one if there is no window
        let mut info: MonitorInfo = std::mem::zeroed();
        info.size = std::mem::size_of::<MonitorInfo>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let (mut dpi, mut y) = (96, 96);
        GetDpiForMonitor(monitor, 0, &mut dpi, &mut y);
        Some((info.work, dpi as f32 / 96.0))
    }
}

/// Shows a toast, and any that follow while it is visible in the same window, until it has faded out.
fn run(toast: Toast, rx: &Receiver<Toast>) {
    let Some((work, scale)) = place() else { return };
    // WS_EX_LAYERED | TRANSPARENT | TOOLWINDOW | TOPMOST | NOACTIVATE: clicks go through it and it never takes focus.
    let hwnd = unsafe { CreateWindowExW(0x0808_00A8, wide("Static").as_ptr(), wide("Ember notice").as_ptr(), 0x8000_0000, 0, 0, 0, 0, 0, 0, 0, std::ptr::null()) };
    if hwnd == 0 {
        eprintln!("ember: could not create the shortcut pop-up");
        return;
    }
    if animate(hwnd, toast, rx, work, scale).is_none() {
        eprintln!("ember: could not draw the shortcut pop-up");
    }
    unsafe { DestroyWindow(hwnd) };
}

fn animate(hwnd: isize, mut toast: Toast, rx: &Receiver<Toast>, work: Rect, scale: f32) -> Option<()> {
    let mut slide = 1i32;
    unsafe { SystemParametersInfoW(0x1042, 0, &mut slide as *mut i32 as *mut c_void, 0) }; // SPI_GETCLIENTAREAANIMATION
    let slide = if slide != 0 { SLIDE * scale } else { 0.0 };
    let mut card = Card::new(&toast, scale)?;
    let mut canvas = Canvas::new(card.w, card.h)?;
    let (mut level, mut shown) = (toast.bar.level(), 0.0f32);
    let (mut until, mut last) = (Instant::now() + HOLD, Instant::now());
    let mut dirty = true;
    loop {
        let target = toast.bar.level();
        let steady = !dirty && shown == 1.0 && level == target && Instant::now() < until;
        let wait = if steady { Duration::from_millis(50) } else { Duration::ZERO };
        let next = match rx.recv_timeout(wait) {
            Ok(first) => Some(rx.try_iter().last().unwrap_or(first)),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Some(()),
        };
        unsafe {
            let mut msg: WinMsg = std::mem::zeroed();
            while PeekMessageW(&mut msg, 0, 0, 0, 1) != 0 {
                DispatchMessageW(&msg);
            }
        }
        if let Some(next) = next {
            // The same bar glides on from where it is.
            if std::mem::discriminant(&next.bar) != std::mem::discriminant(&toast.bar) {
                level = next.bar.level();
            }
            toast = next;
            card = Card::new(&toast, scale)?;
            canvas = Canvas::new(card.w, card.h)?;
            until = Instant::now() + HOLD;
            dirty = true;
        } else if steady {
            last = Instant::now();
            continue;
        }
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().min(0.05);
        last = now;
        shown = if now < until { (shown + dt / FADE_IN).min(1.0) } else { shown - dt / FADE_OUT };
        if shown <= 0.0 {
            return Some(());
        }
        let target = toast.bar.level();
        if level != target {
            level += (target - level) * (1.0 - (-dt / BAR_TAU).exp());
            if (level - target).abs() < 0.002 {
                level = target;
            }
            dirty = true;
        }
        if dirty {
            card.paint(toast.bar, level, canvas.pixels());
            dirty = false;
        }
        let ease = 1.0 - (1.0 - shown).powi(3);
        let pos = Point {
            x: work.right - (GAP * scale) as i32 - card.w as i32 + (SHADOW * scale) as i32,
            y: work.bottom - (GAP * scale) as i32 - card.h as i32 + (SHADOW * scale) as i32 + ((1.0 - ease) * slide).round() as i32,
        };
        let size = Point { x: card.w as i32, y: card.h as i32 };
        let blend = [0, 0, (ease * 255.0) as u8, 1]; // AC_SRC_OVER, AC_SRC_ALPHA
        unsafe {
            UpdateLayeredWindow(hwnd, 0, &pos, &size, canvas.dc, &Point::default(), 0, &blend, 2); // ULW_ALPHA
            ShowWindow(hwnd, 8); // SW_SHOWNA
            if DwmFlush() != 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toast(label: &str, value: &str, bar: Bar) -> Toast {
        Toast { label: label.into(), value: value.into(), bar }
    }

    #[test]
    fn draws_valid_pixels_at_any_scale() {
        for scale in [1.0, 1.25, 1.5, 3.0] {
            for t in [toast("Brightness up", "70%", Bar::Brightness(70.0)), toast("Profile", &"Long name ".repeat(20), Bar::None)] {
                let card = Card::new(&t, scale).unwrap();
                let mut out = vec![0; card.w * card.h];
                card.paint(t.bar, t.bar.level(), &mut out);
                // Premultiplied colors never exceed their opacity, and the corners stay clear.
                assert!(out.iter().all(|p| (0..3).all(|c| p >> (c * 8) & 0xff <= p >> 24)));
                assert_eq!(out[0], 0);
                assert!(out[card.h / 2 * card.w + card.w / 2] >> 24 > 240);
            }
        }
    }

    #[test]
    fn bar_positions_stay_in_range() {
        assert_eq!((Bar::Brightness(B_MIN).level(), Bar::Brightness(200.0).level()), (0.0, 1.0));
        assert_eq!((Bar::Kelvin(0.0).level(), Bar::Kelvin(K_MAX).level()), (0.0, 1.0));
    }

    #[test]
    #[ignore = "shows toasts on this screen"]
    fn show() {
        let mut t = Toaster::default();
        for (toast, ms) in [
            (toast("Brightness up", "70%", Bar::Brightness(70.0)), 700),
            (toast("Brightness up", "75%", Bar::Brightness(75.0)), 700),
            (toast("Warmer", "3400 K", Bar::Kelvin(3400.0)), 700),
            (toast("Profile", "Late night reading in bed with the lamp off", Bar::None), 2600),
            (toast("Ember", "Off", Bar::None), 2600),
        ] {
            t.show(toast);
            std::thread::sleep(Duration::from_millis(ms));
        }
    }
}
