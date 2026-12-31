#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod calibration;
mod gamma;
mod hdr;
mod icon;
mod schedule;
mod sys;
mod toast;
mod update;

use global_hotkey::{hotkey::HotKey, GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use icon::icon_rgba;
use schedule::{Settings, B_MAX, B_MIN, K_MAX, K_MIN};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use toast::{Bar, Toast};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::platform::windows::{WindowBuilderExtWindows, WindowExtWindows};
use tao::window::{Icon as WinIcon, Window, WindowBuilder, WindowId};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use wry::{MemoryUsageLevel, WebContext, WebView, WebViewBuilder, WebViewExtWindows};

const UI: &str = include_str!("../ui/index.html");
const INK: (u8, u8, u8, u8) = (19, 16, 25, 255); // #131019
const INK_BGR: u32 = 0x0019_1013; // the same as a COLORREF
const AUTOSTART_DEFAULT: bool = true;
const BRIGHTNESS_STEP: f64 = 5.0;
const KELVIN_STEP: f64 = 200.0;
/// The UI is designed at 100% and shown at this scale, so windows are sized as design size * ZOOM.
const ZOOM: f64 = 0.77;
const POPUP_GRACE: Duration = Duration::from_millis(500);
const PUSH_GAP: Duration = Duration::from_millis(30);
/// How often the ramp is checked, and rewritten if Windows, a driver or a game reset it.
const REAPPLY: Duration = Duration::from_secs(1);
/// How often it is written regardless, for drivers that report a ramp the screen no longer has.
const REWRITE: Duration = Duration::from_secs(10);
/// Monitors lose the ramp most of all when they wake up. That takes input after a while without any, so for this long
/// after such a return, and after startup and sleep, every check writes.
const SETTLE: Duration = Duration::from_secs(15);
const AWAY_MS: u32 = 60_000;
/// How often the running programs are listed; a change of the window in front does it right away.
const SCAN: Duration = Duration::from_secs(5);
/// How long the hidden tray popup keeps its WebView, which takes about 100 MB, for a quick reopen.
const POPUP_KEEP: Duration = Duration::from_secs(20);
/// The loop runs at least every 500 ms; a longer gap in wall-clock time means the PC slept.
const SLEPT: Duration = Duration::from_secs(3);
/// The first automatic update check waits this long after startup, then the timer looks again every hour.
const UPDATE_FIRST: Duration = Duration::from_secs(30);
const UPDATE_RETRY: Duration = Duration::from_secs(3600);
const DAY_SECS: u64 = 24 * 3600;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Main,
    Popup,
}

enum Ev {
    Ipc(String),
    Tray(TrayIconEvent),
    Hotkey(GlobalHotKeyEvent),
    /// Result of an update check; `manual` when the user asked for it.
    UpdateChecked { result: Result<Option<update::Release>, String>, manual: bool },
    UpdateDownloaded(Result<std::path::PathBuf, update::DownloadError>),
}

/// Messages from the web UI.
#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
enum Msg {
    /// The page has loaded; `popup` when it is the tray popup's.
    Ready { popup: bool },
    Settings { v: Settings },
    Nudge { b: Option<f64>, k: Option<f64> },
    ResetOffset,
    Activate { id: String },
    Enabled { on: bool },
    Preview { min: Option<f64> },
    Autostart { on: bool },
    ListApps,
    PickExe,
    /// Restart elevated, so the open shortcuts also work over programs that run as administrator.
    RunAsAdmin,
    CheckUpdate,
    InstallUpdate,
    /// "Don't remind me about this version" in the important-update prompt.
    SkipUpdate { version: String },
    /// The release page of the available update, for what is new.
    OpenUpdatePage,
    Open,
    Quit,
    Hide,
}

struct App {
    s: Settings,
    /// Hand adjustments on top of the schedule. They last until the next fade starts, "back to profile" or a
    /// profile picked by hand. When a program switches the profile they go along or are parked, see `adjust_all`.
    off_b: f64,
    off_k: f64,
    parked: schedule::Parked,
    preview: Option<f64>,
    shown: (f64, f64),
    applied: (f64, f64),
    screens: gamma::Screens,
    /// The profile on screen at the last tick and its time constant.
    last_profile: (String, f64),
    /// Time constant of a profile switch still fading; 0 when none is.
    switch_tau: f64,
    last_apply: Instant,
    last_write: Instant,
    /// When the user or the PC last came back, see SETTLE.
    returned: Instant,
    last_idle: u32,
    last_tick: Instant,
    last_wall: std::time::SystemTime,
    last_minute: f64,
    last_push: Instant,
    save_at: Option<Instant>,
    animating: bool,
    /// A state push is waiting for the 30 ms gap; the next push carries settings only if they changed behind the UI's back.
    push_pending: bool,
    settings_dirty: bool,
    /// Profile that a program in front or running asks for.
    fg: Option<String>,
    /// Set to `fg` when another profile was picked by hand over it; the pick wins until `fg` changes.
    held: Option<String>,
    /// The program last seen in front.
    front: Option<String>,
    front_window: isize,
    /// The excluded program that is running, if any; the screen stays neutral meanwhile.
    excluded: Option<String>,
    /// Programs on any Apps or exclude list that are running now, for the counters in the UI.
    apps_running: Vec<String>,
    last_scan: Instant,
    /// When the tray popup last opened; the click that opens it can steal focus right back.
    popup_shown: Instant,
    /// When the popup was last visible or preloaded.
    popup_used: Instant,
    autostart: bool,
    notice: Option<String>,
    /// The notice is news, not an error, and shows in the calm style.
    notice_info: bool,
    quit: bool,
    started: Instant,
    upd: update::State,
    /// "checking" or "downloading" while a background update job runs.
    upd_busy: Option<&'static str>,
    upd_tried: Option<Instant>,

    proxy: EventLoopProxy<Ev>,
    ctx: WebContext,
    main: Option<(WebView, Window)>,
    /// The main window was opened over everything else; true once it has been in front.
    main_top: Option<bool>,
    /// The main window is minimized and its WebView was told to use less memory.
    main_low: bool,
    /// The WebView exists only while the popup is in use.
    popup: (Option<WebView>, Window),
    popup_ready: bool,
    /// Arguments of a `show_popup` that waits for the page to load; showing it earlier flashes an empty window.
    popup_waiting: Option<((f64, f64), (f64, f64), bool)>,
    tray: TrayIcon,
    toaster: toast::Toaster,
    elevated: bool,
    hk: GlobalHotKeyManager,
    hk_keys: Vec<HotKey>,
    hk_ids: HashMap<u32, String>,
    hk_errors: Vec<String>,
}

fn webview(win: &Window, view: View, proxy: &EventLoopProxy<Ev>, ctx: &mut WebContext) -> Option<WebView> {
    let p = proxy.clone();
    let init = if view == View::Popup { "window.VIEW='popup'" } else { "window.VIEW='main'" };
    let wv = WebViewBuilder::new_with_web_context(ctx)
        .with_html(UI)
        .with_initialization_script(init)
        .with_background_color(INK)
        .with_devtools(cfg!(debug_assertions))
        .with_ipc_handler(move |req| {
            let _ = p.send_event(Ev::Ipc(req.body().clone()));
        })
        .build(win)
        .inspect_err(|e| eprintln!("ember: could not start WebView2 (it ships with Windows 11): {e}"))
        .ok()?;
    if let Err(e) = wv.zoom(ZOOM) {
        eprintln!("ember: could not scale the UI: {e}");
    }
    Some(wv)
}

/// The default options for the reset button; profiles and program lists are the user's own and stay out of it.
fn default_options() -> serde_json::Value {
    let d = Settings::default();
    serde_json::json!({ "toasts": d.toasts, "quitOnClose": d.quit_on_close, "clock12": d.clock12, "checkUpdates": d.check_updates,
        "onTopMain": d.on_top_main, "onTopTray": d.on_top_tray, "adjustAll": d.adjust_all, "hotkeys": d.hotkeys })
}

impl App {
    fn profile(&self) -> &schedule::Profile {
        self.auto_id().and_then(|id| self.s.profiles.iter().find(|p| &p.id == id)).unwrap_or_else(|| self.s.active_profile())
    }

    /// The profile a program switched to, unless auto switching is off or another one was picked over it.
    fn auto_id(&self) -> Option<&String> {
        self.fg.as_ref().filter(|_| self.s.auto_switch && self.held != self.fg)
    }

    /// Looks at the front window and the running programs; true when either changed what Ember should do.
    fn scan(&mut self) -> bool {
        // Windows briefly reports no front window while switching; that is not a loss of focus.
        // The tray menu is a quick look over the current program, so it does not count as leaving it either.
        let front = if self.popup.1.is_visible() { None } else { sys::foreground_exe() }.or_else(|| self.front.clone());
        let listed = self.s.profiles.iter().flat_map(|p| &p.apps).chain(&self.s.exclude);
        let running = if self.s.exclude.is_empty() && listed.clone().next().is_none() { Default::default() } else { sys::running_exes() };
        let fg = self.s.auto_profile(front.as_deref().filter(|f| running.contains(*f)), &running, self.fg.as_deref());
        let excluded = self.s.exclude.iter().find(|e| running.contains(*e)).cloned();
        let mut apps_running: Vec<String> = listed.filter(|e| running.contains(*e)).cloned().collect();
        apps_running.sort();
        apps_running.dedup();
        if fg != self.held {
            self.held = None;
        }
        let changed = fg != self.fg || front != self.front || excluded != self.excluded || apps_running != self.apps_running;
        self.fg = fg;
        self.front = front;
        self.excluded = excluded;
        self.apps_running = apps_running;
        self.follow_profile();
        changed
    }

    /// Must run after anything that can change the profile on screen, before an adjustment is read or made.
    fn follow_profile(&mut self) {
        let id = self.profile().id.clone();
        (self.off_b, self.off_k) = self.parked.follow(&id, self.s.adjust_all, (self.off_b, self.off_k));
    }

    fn scheduled(&self) -> (f64, f64) {
        let m = self.preview.unwrap_or_else(sys::local_minutes);
        let p = self.profile();
        (p.b.value_at(m), p.k.value_at(m))
    }

    fn target(&self) -> (f64, f64) {
        if !self.s.enabled || self.excluded.is_some() {
            return (B_MAX, K_MAX);
        }
        let (b, k) = self.scheduled();
        ((b + self.off_b).clamp(B_MIN, B_MAX), (k + self.off_k).clamp(K_MIN, K_MAX))
    }

    /// Moves the on-screen values toward the target and writes the gamma ramp when something changed.
    fn tick(&mut self) {
        let now = Instant::now();
        if self.update_due(now) {
            self.check_update(false);
        }
        let dt = (now - self.last_tick).as_secs_f64().min(0.25);
        self.last_tick = now;
        let wall = std::time::SystemTime::now();
        let gap = wall.duration_since(self.last_wall);
        let woke = gap.as_ref().map_or(true, |d| *d > SLEPT);
        self.last_wall = wall;
        self.expire_offsets(gap.map_or(0.0, |d| d.as_secs_f64() / 60.0));
        let (tb, tk) = self.target();
        // After sleep the schedule may have moved on: show the right level at once instead of fading to it.
        if woke {
            self.shown = (tb, tk);
            self.last_apply = now - REAPPLY;
            self.returned = now;
        }
        let idle = sys::idle_ms();
        if idle < self.last_idle && self.last_idle >= AWAY_MS {
            self.last_apply = now - REAPPLY;
            self.returned = now;
        }
        self.last_idle = idle;
        let ui_visible = self.ui_visible();
        let p = self.profile();
        let (id, own) = (p.id.clone(), p.speed.tau());
        // A switch fades at the slower of the two speeds, or it would fade one way and jump back.
        if id != self.last_profile.0 && !self.last_profile.0.is_empty() {
            self.switch_tau = own.max(self.last_profile.1);
        }
        self.last_profile = (id, own);
        let tau = own.max(self.switch_tau);
        let a = if tau == 0.0 { 1.0 } else { 1.0 - (-dt / tau).exp() };
        self.shown.0 += (tb - self.shown.0) * a;
        self.shown.1 += (tk - self.shown.1) * a;
        if (tb - self.shown.0).abs() < 0.05 {
            self.shown.0 = tb;
        }
        if (tk - self.shown.1).abs() < 2.0 {
            self.shown.1 = tk;
        }
        self.animating = self.shown != (tb, tk);
        if !self.animating {
            self.switch_tau = 0.0;
        }
        let moved = (self.shown.0 - self.applied.0).abs() >= 0.02 || (self.shown.1 - self.applied.1).abs() >= 0.5;
        if moved || now - self.last_apply >= REAPPLY {
            let force = moved || now - self.returned < SETTLE || now - self.last_write >= REWRITE;
            self.screens.apply(self.shown.0 / 100.0, self.shown.1, force, ui_visible);
            if force {
                self.last_write = now;
            }
            self.applied = self.shown;
            self.last_apply = now;
        }
        self.lower_main();
        // Safety net for a focus loss that arrived during the grace period.
        if self.popup.1.is_visible() && self.popup_shown.elapsed() > POPUP_GRACE && !self.popup.1.is_focused() {
            self.popup.1.set_visible(false);
        }
        self.free_webviews(now);
        let front = sys::foreground_window();
        let front_changed = front != 0 && front != self.front_window;
        if front_changed || now - self.last_scan >= SCAN {
            self.last_scan = now;
            if front != 0 {
                self.front_window = front;
            }
            if self.scan() {
                self.settings_dirty = true;
                self.push_pending = true;
            }
        }
        let since_push = now - self.last_push;
        if self.push_pending && since_push >= PUSH_GAP {
            let with_settings = std::mem::take(&mut self.settings_dirty);
            self.push(with_settings);
        } else if ui_visible && since_push >= Duration::from_secs(1) {
            self.push(true);
        }
        if self.save_at.is_some_and(|t| now >= t || self.quit) {
            self.save_at = None;
            if let Err(e) = schedule::save(&self.s) {
                eprintln!("ember: could not save settings: {e}");
                self.notice = Some(format!("Couldn't save your settings: {e}"));
            }
        }
    }

    fn ui_visible(&self) -> bool {
        self.popup.1.is_visible() || self.main.as_ref().is_some_and(|(_, w)| !w.is_minimized())
    }

    /// Unloads the popup's WebView some time after it was hidden and shrinks that of a minimized main window.
    fn free_webviews(&mut self, now: Instant) {
        if self.popup.1.is_visible() {
            self.popup_used = now;
        } else if self.popup.0.is_some() && now - self.popup_used >= POPUP_KEEP {
            self.popup.0 = None;
            self.popup_waiting = None;
        }
        let low = self.main.as_ref().is_some_and(|(_, w)| w.is_minimized());
        if low != self.main_low {
            self.main_low = low;
            if let Some((wv, _)) = &self.main {
                let _ = wv.set_memory_usage_level(if low { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal });
            }
        }
    }

    fn load_popup(&mut self) {
        self.popup_used = Instant::now();
        if self.popup.0.is_none() {
            self.popup_ready = false;
            self.popup.0 = webview(&self.popup.1, View::Popup, &self.proxy, &mut self.ctx);
        }
    }

    /// Drops a hand adjustment once the profile starts its next fade, so it never lingers into the next day.
    fn expire_offsets(&mut self, gap: f64) {
        let (prev, now) = (self.last_minute, sys::local_minutes());
        self.last_minute = now;
        let p = self.profile();
        let (b, k) = (p.b.fade_started(prev, now, gap), p.k.fade_started(prev, now, gap));
        if b {
            self.off_b = 0.0;
        }
        if k {
            self.off_k = 0.0;
        }
        self.parked.expire(&self.s.profiles, prev, now, gap);
    }

    fn push(&mut self, with_settings: bool) {
        self.last_push = Instant::now();
        self.push_pending = false;
        if self.main.is_none() && self.popup.0.is_none() {
            return; // a new WebView asks for everything when it is ready
        }
        let (b, k) = self.target();
        let (sb, sk) = self.scheduled();
        // At neutral there is nothing a display could fail to show.
        let issues = if (b, k) == (B_MAX, K_MAX) { Vec::new() } else { self.screens.issues() };
        let state = serde_json::json!({
            "settings": with_settings.then_some(&self.s),
            "rt": { "offB": self.off_b, "offK": self.off_k, "b": b, "k": k, "sb": sb, "sk": sk,
                    "minute": sys::local_minutes(), "preview": self.preview, "effective": self.profile().id, "excluded": self.excluded,
                    "auto": self.auto_id().is_some_and(|id| *id != self.s.active), "running": self.apps_running, "front": self.front, "issues": issues },
            "autostart": self.autostart,
            "defaults": { "autostart": AUTOSTART_DEFAULT, "settings": default_options() },
            "admin": self.elevated,
            "update": {
                "current": update::current(),
                "available": self.upd.release.as_ref().map(|r| serde_json::json!({ "version": r.version, "important": r.important, "skipped": r.version == self.upd.skip, "page": r.page })),
                "busy": self.upd_busy,
            },
            "errors": self.hk_errors,
            "notice": self.notice.take(),
            "noticeInfo": std::mem::take(&mut self.notice_info),
        });
        let js = format!("window.__push&&window.__push({state})");
        if let Some((wv, _)) = &self.main {
            let _ = wv.evaluate_script(&js);
        }
        // Also while hidden, so the popup opens already filled in.
        if let Some(wv) = &self.popup.0 {
            let _ = wv.evaluate_script(&js);
        }
    }

    /// Something changed that the UI may not know about yet.
    fn changed(&mut self) {
        self.settings_dirty = true;
        self.touched();
    }

    /// Only live values changed (slider, preview); a push follows within one gap.
    fn touched(&mut self) {
        self.tick();
        self.push_pending = true;
    }

    fn settings_changed(&mut self, hotkeys_differ: bool) {
        if hotkeys_differ {
            self.register_hotkeys();
        }
        self.save_at = Some(Instant::now() + Duration::from_millis(600));
        self.changed();
    }

    fn register_hotkeys(&mut self) {
        for k in self.hk_keys.drain(..) {
            let _ = self.hk.unregister(k);
        }
        self.hk_ids.clear();
        self.hk_errors.clear();
        for (action, combo) in &self.s.hotkeys {
            if combo.is_empty() {
                continue;
            }
            let registered = combo.parse::<HotKey>().ok().and_then(|h| self.hk.register(h).ok().map(|_| h));
            match registered {
                Some(h) => {
                    self.hk_ids.insert(h.id(), action.clone());
                    self.hk_keys.push(h);
                }
                None => {
                    eprintln!("ember: could not register {combo} for {action}");
                    self.hk_errors.push(action.clone());
                }
            }
        }
    }

    fn nudge(&mut self, db: f64, dk: f64) {
        let (sb, sk) = self.scheduled();
        self.off_b = ((sb + self.off_b + db).clamp(B_MIN, B_MAX)) - sb;
        self.off_k = ((sk + self.off_k + dk).clamp(K_MIN, K_MAX)) - sk;
    }

    /// A profile picked by hand wins over the one a program asked for.
    fn pick(&mut self, id: String) {
        self.held = self.fg.clone().filter(|f| *f != id);
        self.s.active = id;
        self.follow_profile();
        self.parked.clear();
        self.off_b = 0.0;
        self.off_k = 0.0;
        self.settings_changed(false);
    }

    fn cycle_profile(&mut self, step: isize) {
        let n = self.s.profiles.len() as isize;
        let shown = &self.profile().id;
        let i = self.s.profiles.iter().position(|p| p.id == *shown).unwrap_or(0) as isize;
        self.pick(self.s.profiles[(i + step).rem_euclid(n) as usize].id.clone());
    }

    /// A main window opened on top stays there until another window takes over, then drops behind it.
    fn lower_main(&mut self) {
        let (Some(seen), Some((_, win))) = (self.main_top, &self.main) else { return };
        let (hwnd, front) = (win.hwnd() as isize, sys::foreground_window());
        if front == hwnd {
            self.main_top = Some(true);
        } else if front != 0 && seen {
            self.main_top = None;
            win.set_always_on_top(false);
            sys::place_behind(hwnd, front);
        }
    }

    fn hotkey(&mut self, action: &str, target: &EventLoopWindowTarget<Ev>) {
        match action {
            "openMain" => {
                self.open_main(target);
                if let Some((_, win)) = &self.main {
                    if self.s.on_top_main {
                        win.set_always_on_top(true);
                        self.main_top = Some(false);
                    }
                    win.set_focus();
                }
            }
            "openTray" if self.popup.1.is_visible() => self.popup.1.set_visible(false),
            "openTray" => {
                let (pos, size) = self.tray.rect().map_or(((f64::MAX, f64::MAX), (0.0, 0.0)), |r| {
                    ((r.position.x, r.position.y), (r.size.width as f64, r.size.height as f64))
                });
                self.show_popup(pos, size, self.s.on_top_tray);
            }
            "toggle" => {
                self.s.enabled = !self.s.enabled;
                self.settings_changed(false);
            }
            "next" => self.cycle_profile(1),
            "prev" => self.cycle_profile(-1),
            "brUp" => self.nudge(BRIGHTNESS_STEP, 0.0),
            "brDown" => self.nudge(-BRIGHTNESS_STEP, 0.0),
            "warmer" => self.nudge(0.0, -KELVIN_STEP),
            "cooler" => self.nudge(0.0, KELVIN_STEP),
            "reset" => {
                self.off_b = 0.0;
                self.off_k = 0.0;
            }
            _ => {}
        }
        self.changed();
        if self.s.toasts {
            if let Some(toast) = self.toast_for(action) {
                self.toaster.show(toast);
            }
        }
    }

    /// What the pop-up says after a shortcut; nothing for the ones that open a window.
    fn toast_for(&self, action: &str) -> Option<Toast> {
        let toast = |label: &str, value: String, bar| Some(Toast { label: label.into(), value, bar });
        let adjusts = matches!(action, "brUp" | "brDown" | "warmer" | "cooler" | "reset");
        if adjusts && !self.s.enabled {
            return toast("Ember", "Off".into(), Bar::None); // the screen stays neutral, so a level would be wrong
        }
        if adjusts && self.excluded.is_some() {
            return toast("Ember", "Paused".into(), Bar::None);
        }
        let (b, k) = self.target();
        let brightness = |label| toast(label, format!("{b:.0}%"), Bar::Brightness(b));
        let temperature = |label| toast(label, format!("{:.0} K", (k / 10.0).round() * 10.0), Bar::Kelvin(k));
        match action {
            "brUp" => brightness("Brightness up"),
            "brDown" => brightness("Brightness down"),
            "warmer" => temperature("Warmer"),
            "cooler" => temperature("Cooler"),
            "reset" => toast("Back to profile", self.profile().name.clone(), Bar::None),
            "next" | "prev" => toast("Profile", self.profile().name.clone(), Bar::None),
            "toggle" => toast("Ember", if self.s.enabled { "On" } else { "Off" }.into(), Bar::None),
            _ => None,
        }
    }

    fn handle(&mut self, msg: Msg, target: &EventLoopWindowTarget<Ev>) {
        match msg {
            Msg::Ready { popup } => {
                if popup {
                    self.popup_ready = true;
                    if let Some((pos, size, on_top)) = self.popup_waiting.take() {
                        self.show_popup(pos, size, on_top);
                    }
                }
            }
            Msg::Settings { v } => {
                let before = std::mem::replace(&mut self.s, v);
                self.s.sanitize();
                if !before.auto_switch && self.s.auto_switch {
                    self.held = None;
                }
                self.follow_profile();
                if before.active != self.s.active {
                    self.parked.clear();
                    self.off_b = 0.0;
                    self.off_k = 0.0;
                }
                if !before.toasts && self.s.toasts {
                    self.toaster.show(Toast { label: "Shortcut pop-ups".into(), value: "On".into(), bar: Bar::None });
                }
                if before.hotkeys != self.s.hotkeys {
                    self.register_hotkeys();
                }
                self.save_at = Some(Instant::now() + Duration::from_millis(600));
                self.touched(); // the UI already has these settings; echoing them back during a drag only adds lag
                return;
            }
            Msg::Nudge { b, k } => {
                let (sb, sk) = self.scheduled();
                if let Some(b) = b {
                    self.off_b = b.clamp(B_MIN, B_MAX) - sb;
                }
                if let Some(k) = k {
                    self.off_k = k.clamp(K_MIN, K_MAX) - sk;
                }
                self.touched();
                return;
            }
            Msg::ResetOffset => {
                self.off_b = 0.0;
                self.off_k = 0.0;
            }
            Msg::Activate { id } => {
                if self.s.profiles.iter().any(|p| p.id == id) {
                    self.pick(id);
                    return;
                }
            }
            Msg::Enabled { on } => {
                self.s.enabled = on;
                self.settings_changed(false);
                return;
            }
            Msg::Preview { min } => {
                self.preview = min;
                self.touched();
                return;
            }
            Msg::Autostart { on } => {
                if let Err(e) = sys::set_autostart(on) {
                    self.notice = Some(e);
                }
                self.autostart = sys::autostart_enabled();
            }
            Msg::ListApps => {
                let list: Vec<_> = sys::open_windows().into_iter().map(|(exe, title)| serde_json::json!({ "exe": exe, "title": title })).collect();
                self.to_main(&format!("window.__apps&&window.__apps({})", serde_json::Value::Array(list)));
                return;
            }
            Msg::PickExe => {
                let owner = self.main.as_ref().map(|(_, w)| w.hwnd() as isize).unwrap_or(0);
                let picked = sys::pick_exe(owner);
                self.to_main(&format!("window.__picked&&window.__picked({})", serde_json::json!(picked)));
                return;
            }
            Msg::RunAsAdmin => self.run_as_admin(),
            Msg::CheckUpdate => self.check_update(true),
            Msg::InstallUpdate => self.download_update(),
            Msg::SkipUpdate { version } => {
                self.upd.skip = version;
                self.save_update_state();
            }
            Msg::OpenUpdatePage => {
                if let Some(r) = &self.upd.release {
                    update::open_page(&r.page);
                }
            }
            Msg::Open => self.open_main(target),
            Msg::Quit => self.quit = true,
            Msg::Hide => self.popup.1.set_visible(false),
        }
        self.changed();
    }

    fn to_main(&self, js: &str) {
        if let Some((wv, _)) = &self.main {
            let _ = wv.evaluate_script(js);
        }
    }

    fn open_main(&mut self, target: &EventLoopWindowTarget<Ev>) {
        self.popup.1.set_visible(false);
        if let Some((_, win)) = &self.main {
            win.set_minimized(false);
            win.set_visible(true);
            win.set_focus();
            return;
        }
        let win = WindowBuilder::new()
            .with_title("Ember")
            .with_background_color(INK)
            .with_inner_size(LogicalSize::new(1176.0 * ZOOM, 905.0 * ZOOM))
            .with_min_inner_size(LogicalSize::new(780.0 * ZOOM, 560.0 * ZOOM))
            .with_window_icon(WinIcon::from_rgba(icon_rgba(64), 64, 64).ok())
            .build(target)
            .expect("could not create the window");
        sys::style_window(win.hwnd() as isize, INK_BGR, false);
        self.main = webview(&win, View::Main, &self.proxy, &mut self.ctx).map(|wv| (wv, win));
    }

    fn show_popup(&mut self, pos: (f64, f64), size: (f64, f64), on_top: bool) {
        self.load_popup();
        if !self.popup_ready {
            self.popup_waiting = Some((pos, size, on_top));
            return;
        }
        let win = &self.popup.1;
        win.set_always_on_top(on_top);
        let (w, h) = {
            let s = win.outer_size();
            (s.width as f64, s.height as f64)
        };
        let monitor = win
            .available_monitors()
            .find(|m| {
                let (p, s) = (m.position(), m.size());
                pos.0 >= p.x as f64 && pos.0 < (p.x + s.width as i32) as f64 && pos.1 >= p.y as f64 && pos.1 < (p.y + s.height as i32) as f64
            })
            .or_else(|| win.primary_monitor());
        let (mx, my, mw, mh) = monitor
            .map(|m| (m.position().x as f64, m.position().y as f64, m.size().width as f64, m.size().height as f64))
            .unwrap_or((0.0, 0.0, 1920.0, 1080.0));
        // Right edges line up so Quit, the last button, sits right above the tray icon.
        let x = (pos.0 + size.0 - w + 12.0).clamp(mx + 8.0, mx + mw - w - 8.0);
        let y = if pos.1 > my + mh / 2.0 { pos.1 - h - 10.0 } else { pos.1 + size.1 + 10.0 }.clamp(my + 8.0, my + mh - h - 8.0);
        win.set_outer_position(PhysicalPosition::new(x, y));
        self.popup_shown = Instant::now();
        win.set_visible(true);
        win.set_focus();
        self.push(true);
    }

    /// Automatic checks: on by default, at most once a day, first 30 s after startup, retried hourly after a failure.
    fn update_due(&self, now: Instant) -> bool {
        self.s.check_updates
            && self.upd_busy.is_none()
            && now - self.started >= UPDATE_FIRST
            && self.upd_tried.is_none_or(|t| now - t >= UPDATE_RETRY)
            && update::unix_now().saturating_sub(self.upd.last_check) >= DAY_SECS
    }

    fn check_update(&mut self, manual: bool) {
        if self.upd_busy.is_some() {
            return;
        }
        self.upd_busy = Some("checking");
        self.upd_tried = Some(Instant::now());
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = p.send_event(Ev::UpdateChecked { result: update::check(), manual });
        });
    }

    fn download_update(&mut self) {
        let Some(release) = self.upd.release.clone() else { return };
        if self.upd_busy.is_some() {
            return;
        }
        self.upd_busy = Some("downloading");
        let p = self.proxy.clone();
        std::thread::spawn(move || {
            let result = std::env::current_exe().map_err(|e| update::DownloadError::Other(e.to_string())).and_then(|exe| update::download(&release, &exe));
            let _ = p.send_event(Ev::UpdateDownloaded(result));
        });
    }

    fn save_update_state(&mut self) {
        if let Err(e) = update::save_state(&self.upd) {
            eprintln!("ember: could not save the update state: {e}");
        }
    }

    /// Starts an elevated copy that takes over once this one has quit.
    fn run_as_admin(&mut self) {
        let args = format!("{} {}", update::AFTER_UPDATE_ARG, std::process::id());
        if std::env::current_exe().is_ok_and(|exe| sys::run_as_admin(&exe, &args)) {
            self.quit = true;
        } else {
            eprintln!("ember: the restart as administrator was refused");
            self.notice = Some("Ember wasn't restarted as administrator.".into());
            self.notice_info = true;
        }
    }

    /// Swaps the verified download in, starts it and quits; it waits for this process to exit before it takes over.
    fn finish_update(&mut self, new: &std::path::Path) {
        let result = std::env::current_exe().map_err(|e| e.to_string()).and_then(|exe| {
            update::install(new, &exe)?;
            let mut cmd = std::process::Command::new(&exe);
            cmd.arg(update::AFTER_UPDATE_ARG).arg(std::process::id().to_string());
            if self.main.is_none() {
                cmd.arg("--tray");
            }
            cmd.spawn().map(|_| ()).map_err(|e| format!("Could not start the new version: {e}"))
        });
        match result {
            Ok(()) => self.quit = true,
            Err(e) => {
                eprintln!("ember: update failed: {e}");
                self.notice = Some(format!("Couldn't install the update: {e}"));
            }
        }
    }

    fn on_event(&mut self, ev: Ev, target: &EventLoopWindowTarget<Ev>) {
        match ev {
            Ev::UpdateChecked { result, manual } => {
                self.upd_busy = None;
                match result {
                    Ok(release) => {
                        if manual && release.is_none() {
                            self.notice = Some(format!("Ember {} is the latest version.", update::current()));
                            self.notice_info = true;
                        }
                        self.upd.release = release;
                        self.upd.last_check = update::unix_now();
                        self.save_update_state();
                    }
                    Err(e) => {
                        eprintln!("ember: update check failed: {e}");
                        if manual {
                            self.notice = Some(format!("Couldn't check for updates: {e}"));
                        }
                    }
                }
                self.changed();
            }
            Ev::UpdateDownloaded(result) => {
                self.upd_busy = None;
                match result {
                    Ok(new) => self.finish_update(&new),
                    Err(update::DownloadError::NotWritable) => {
                        self.notice = Some("Ember's folder is read-only, so the release page opened instead.".into());
                        self.notice_info = true;
                        if let Some(r) = &self.upd.release {
                            update::open_page(&r.page);
                        }
                    }
                    Err(update::DownloadError::Other(e)) => {
                        eprintln!("ember: update download failed: {e}");
                        self.notice = Some(format!("Couldn't download the update: {e}"));
                    }
                }
                self.changed();
            }
            Ev::Ipc(body) => match serde_json::from_str::<Msg>(&body) {
                Ok(msg) => self.handle(msg, target),
                Err(e) => eprintln!("ember: ignored a bad message from the UI: {e}"),
            },
            Ev::Hotkey(e) => {
                if e.state == HotKeyState::Pressed {
                    if let Some(action) = self.hk_ids.get(&e.id).cloned() {
                        self.hotkey(&action, target);
                    }
                }
            }
            Ev::Tray(TrayIconEvent::Click { button, button_state: MouseButtonState::Up, rect, .. }) => match button {
                MouseButton::Right => self.show_popup((rect.position.x, rect.position.y), (rect.size.width as f64, rect.size.height as f64), true),
                MouseButton::Left => self.open_main(target),
                _ => {}
            },
            // Starting the WebView takes a moment, so it starts when the pointer reaches the icon.
            Ev::Tray(TrayIconEvent::Enter { .. }) => self.load_popup(),
            Ev::Tray(_) => {}
        }
    }

    fn on_window(&mut self, id: WindowId, event: WindowEvent) {
        if id == self.popup.1.id() {
            match event {
                // Windows often moves focus away again within a few ms of the tray click; that must not close the popup.
                WindowEvent::Focused(false) if self.popup_shown.elapsed() < POPUP_GRACE => self.popup.1.set_focus(),
                WindowEvent::Focused(false) | WindowEvent::CloseRequested => self.popup.1.set_visible(false),
                _ => {}
            }
        } else if self.main.as_ref().is_some_and(|(_, w)| w.id() == id) && matches!(event, WindowEvent::CloseRequested) {
            if self.s.quit_on_close {
                self.quit = true;
            }
            // Closing the window frees its WebView; the app keeps running in the tray.
            self.main = None;
            self.main_top = None;
            self.preview = None;
            self.changed();
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Started by the previous version after an update: let it finish quitting before taking the single-instance lock.
    if let Some(pid) = args.iter().position(|a| a == update::AFTER_UPDATE_ARG).and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok()) {
        update::wait_for_exit(pid);
    }
    // Debug builds may run beside an installed copy so the UI can be tested while the real one keeps running.
    let dev = cfg!(debug_assertions);
    if !dev && !sys::single_instance() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        update::clean_up(&exe);
    }
    std::panic::set_hook(Box::new(|info| {
        gamma::reset();
        eprintln!("ember crashed: {info}");
    }));

    let first_run = schedule::first_run();
    let early = schedule::load();
    // Start with Windows is on by default. Saving marks the first run as done, so turning it off later sticks.
    if first_run && !dev {
        match schedule::save(&early) {
            Ok(()) => {
                if let Err(e) = sys::set_autostart(AUTOSTART_DEFAULT) {
                    eprintln!("ember: {e}");
                }
            }
            Err(e) => eprintln!("ember: could not save settings: {e}"),
        }
    }
    if early.enabled {
        let p = early.active_profile();
        let m = sys::local_minutes();
        gamma::apply(p.b.value_at(m) / 100.0, p.k.value_at(m));
    }
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(Ev::Tray(e));
        }));
        let p = proxy.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(Ev::Hotkey(e));
        }));
    }

    let elevated = sys::is_elevated();
    let data_dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Ember").join(match (dev, elevated) {
        (true, _) => "webview-dev",
        // WebView2 refuses to share one folder between an elevated and a normal process.
        (_, true) => "webview-admin",
        _ => "webview",
    });
    let ctx = WebContext::new(Some(data_dir));

    let popup_win = WindowBuilder::new()
        .with_title("Ember quick settings")
        .with_background_color(INK)
        .with_decorations(false)
        .with_undecorated_shadow(true)
        .with_always_on_top(true)
        .with_resizable(false)
        .with_visible(false)
        .with_skip_taskbar(true)
        .with_inner_size(LogicalSize::new(365.0 * ZOOM, 226.0 * ZOOM))
        .build(&event_loop)
        .expect("could not create the tray popup");
    sys::style_window(popup_win.hwnd() as isize, INK_BGR, true);

    let tray_icon = tray_icon::Icon::from_rgba(icon_rgba(32), 32, 32).expect("tray icon");
    let tray = TrayIconBuilder::new().with_icon(tray_icon).with_tooltip("Ember").build().expect("could not create the tray icon");

    let settings = early;
    let now = Instant::now();
    let mut app = App {
        s: settings,
        off_b: 0.0,
        off_k: 0.0,
        parked: Default::default(),
        preview: None,
        shown: (B_MAX, K_MAX),
        applied: (-1.0, -1.0),
        screens: Default::default(),
        last_profile: Default::default(),
        switch_tau: 0.0,
        last_apply: now,
        last_write: now,
        returned: now,
        last_idle: 0,
        last_tick: now,
        last_wall: std::time::SystemTime::now(),
        last_minute: sys::local_minutes(),
        last_push: now,
        save_at: None,
        animating: false,
        push_pending: false,
        settings_dirty: true,
        fg: None,
        held: None,
        front: None,
        front_window: 0,
        excluded: None,
        apps_running: Vec::new(),
        last_scan: now,
        popup_shown: now,
        popup_used: now,
        autostart: sys::autostart_enabled(),
        notice: None,
        notice_info: false,
        quit: false,
        started: now,
        upd: update::load_state(),
        upd_busy: None,
        upd_tried: None,
        proxy,
        ctx,
        main: None,
        main_top: None,
        main_low: false,
        popup: (None, popup_win),
        popup_ready: false,
        popup_waiting: None,
        tray,
        toaster: Default::default(),
        elevated,
        hk: GlobalHotKeyManager::new().expect("could not start the hotkey manager"),
        hk_keys: vec![],
        hk_ids: HashMap::new(),
        hk_errors: vec![],
    };
    app.register_hotkeys();
    app.follow_profile();
    app.shown = app.target(); // start at the right level instead of fading in from neutral
    let start_hidden = args.iter().any(|a| a == "--tray");
    let mut first = true;

    event_loop.run(move |event, target, flow| {
        if first {
            first = false;
            if !start_hidden {
                app.open_main(target);
            }
        }
        match event {
            Event::UserEvent(ev) => app.on_event(ev, target),
            Event::WindowEvent { window_id, event, .. } => app.on_window(window_id, event),
            Event::LoopDestroyed => gamma::reset(),
            _ => {}
        }
        app.tick();
        *flow = if app.quit {
            gamma::reset();
            ControlFlow::Exit
        } else {
            let wait = if app.animating || app.push_pending {
                16
            } else if app.ui_visible() {
                250
            } else {
                500
            };
            ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(wait))
        };
    });
}
