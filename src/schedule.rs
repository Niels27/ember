//! Profiles, the fade curve and settings persistence.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

pub const B_MIN: f64 = 10.0;
pub const B_MAX: f64 = 100.0;
pub const K_MIN: f64 = 1900.0;
pub const K_MAX: f64 = 6500.0;

/// One value (brightness % or Kelvin) that fades from `day` to `night` in the evening and back in the morning.
/// Times are minutes since midnight.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub day: f64,
    pub night: f64,
    pub eve_start: f64,
    pub eve_dur: f64,
    pub mor_start: f64,
    pub mor_dur: f64,
}

impl Channel {
    /// The curve is laid out from noon so a fade that crosses midnight stays in order.
    pub fn value_at(&self, minute: f64) -> f64 {
        let rel = |t: f64| (t - 720.0).rem_euclid(1440.0);
        let t = rel(minute);
        let (e0, m0) = (rel(self.eve_start), rel(self.mor_start));
        let ease = |x: f64| {
            let x = x.clamp(0.0, 1.0);
            x * x * (3.0 - 2.0 * x)
        };
        let mix = |from: f64, to: f64, x: f64| from + (to - from) * ease(x);
        if t < e0 {
            self.day
        } else if t < e0 + self.eve_dur {
            mix(self.day, self.night, (t - e0) / self.eve_dur)
        } else if t < m0 {
            self.night
        } else if t < m0 + self.mor_dur {
            mix(self.night, self.day, (t - m0) / self.mor_dur)
        } else {
            self.day
        }
    }

    /// True when a fade began after minute `prev`, up to `now`. `gap` is the real time passed in minutes:
    /// a day or more always counts, and a clock that was set back never does.
    pub fn fade_started(&self, prev: f64, now: f64, gap: f64) -> bool {
        let passed = (now - prev).rem_euclid(1440.0);
        let reached = |start: f64| {
            let d = (start - prev).rem_euclid(1440.0);
            d > 0.0 && d <= passed
        };
        gap >= 1440.0 || (passed <= gap + 90.0 && (reached(self.eve_start) || reached(self.mor_start)))
    }
}

/// How quickly the screen follows a change (profile switch, slider, shortcut).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Speed {
    Slow,
    #[default]
    #[serde(alias = "fast")]
    Normal,
    Instant,
}

impl Speed {
    /// Time constant of the exponential approach, in seconds; 0 jumps straight to the target.
    pub fn tau(self) -> f64 {
        match self {
            Speed::Slow => 2.4,
            Speed::Normal => 1.2,
            Speed::Instant => 0.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Brightness and temperature share one timetable while linked.
    pub linked: bool,
    #[serde(default)]
    pub speed: Speed,
    /// Programs (exe names, lower case) that switch to this profile while they run.
    #[serde(default)]
    pub apps: Vec<String>,
    /// The ones in `apps` that only count while they are in front.
    #[serde(default, rename = "focusApps")]
    pub focus_apps: Vec<String>,
    pub b: Channel,
    pub k: Channel,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub active: String,
    #[serde(rename = "quitOnClose")]
    pub quit_on_close: bool,
    /// Off means manual: profiles' Apps lists are kept but no longer switch anything.
    #[serde(rename = "autoSwitch")]
    pub auto_switch: bool,
    /// Ask GitHub once a day whether a newer release exists.
    #[serde(rename = "checkUpdates")]
    pub check_updates: bool,
    /// Show times as 7:30 PM instead of 19:30. Only the interface reads it.
    pub clock12: bool,
    /// Whether the Open Ember and Open tray shortcuts put the window over everything else.
    #[serde(rename = "onTopMain")]
    pub on_top_main: bool,
    #[serde(rename = "onTopTray")]
    pub on_top_tray: bool,
    /// Show a small pop-up on screen for what a shortcut did.
    pub toasts: bool,
    /// Whether an adjustment by hand goes along when a program switches the profile, or stays with its own profile.
    #[serde(rename = "adjustAll")]
    pub adjust_all: bool,
    /// Programs (exe names, lower case) that turn Ember off while they run, mostly games.
    pub exclude: Vec<String>,
    pub hotkeys: BTreeMap<String, String>,
    pub profiles: Vec<Profile>,
}

pub const ACTIONS: [&str; 10] = ["toggle", "next", "prev", "brUp", "brDown", "warmer", "cooler", "reset", "openMain", "openTray"];

const NEW_KEYS: [(&str, &str); 10] = [
    ("toggle", "ctrl+alt+End"),
    ("next", "ctrl+alt+PageUp"),
    ("prev", "ctrl+alt+PageDown"),
    ("brUp", "ctrl+alt+ArrowUp"),
    ("brDown", "ctrl+alt+ArrowDown"),
    ("warmer", "ctrl+alt+ArrowLeft"),
    ("cooler", "ctrl+alt+ArrowRight"),
    ("reset", "ctrl+alt+Home"),
    ("openMain", "ctrl+alt+Insert"),
    ("openTray", "ctrl+alt+Enter"),
];
/// The first release used four-key shortcuts; files that still hold exactly those get the shorter ones.
const OLD_KEYS: [(&str, &str); 8] = [
    ("toggle", "ctrl+alt+shift+KeyE"),
    ("next", "ctrl+alt+shift+PageUp"),
    ("prev", "ctrl+alt+shift+PageDown"),
    ("brUp", "ctrl+alt+shift+ArrowUp"),
    ("brDown", "ctrl+alt+shift+ArrowDown"),
    ("warmer", "ctrl+alt+shift+ArrowLeft"),
    ("cooler", "ctrl+alt+shift+ArrowRight"),
    ("reset", "ctrl+alt+shift+Digit0"),
];

fn default_hotkeys() -> BTreeMap<String, String> {
    NEW_KEYS.iter().map(|(a, k)| (a.to_string(), k.to_string())).collect()
}

fn profile(id: &str, name: &str, b: (f64, f64), k: (f64, f64), eve: (f64, f64), mor: (f64, f64)) -> Profile {
    let ch = |day, night| Channel { day, night, eve_start: eve.0, eve_dur: eve.1, mor_start: mor.0, mor_dur: mor.1 };
    Profile { id: id.into(), name: name.into(), linked: true, speed: Speed::Normal, apps: vec![], focus_apps: vec![], b: ch(b.0, b.1), k: ch(k.0, k.1) }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            active: "default".into(),
            quit_on_close: false,
            auto_switch: true,
            check_updates: true,
            clock12: false,
            on_top_main: false,
            on_top_tray: false,
            toasts: true,
            adjust_all: false,
            exclude: vec![],
            hotkeys: default_hotkeys(),
            profiles: vec![profile("default", "Default", (100.0, 65.0), (6500.0, 3400.0), (1200.0, 90.0), (390.0, 90.0))],
        }
    }
}

/// Exe names compare case-insensitively, so they are stored trimmed and lower case.
fn clean_names(list: &mut Vec<String>) {
    for n in list.iter_mut() {
        *n = n.trim().to_lowercase();
    }
    list.retain(|n| !n.is_empty() && n.len() < 120);
    let mut seen = std::collections::HashSet::new();
    list.retain(|n| seen.insert(n.clone()));
    list.truncate(60);
}

impl Settings {
    /// The profile programs switch to: the one whose program is in front, else the current one while any of its
    /// programs still runs, else the first profile with a running program. Programs in `focus_apps` only count in front.
    /// None when no program counts.
    pub fn auto_profile(&self, front: Option<&str>, running: &std::collections::HashSet<String>, current: Option<&str>) -> Option<String> {
        let runs = |p: &&Profile| p.apps.iter().any(|a| running.contains(a) && !p.focus_apps.contains(a));
        front
            .and_then(|exe| self.profiles.iter().find(|p| p.apps.iter().any(|a| a == exe)))
            .or_else(|| current.and_then(|id| self.profiles.iter().find(|p| p.id == id)).filter(runs))
            .or_else(|| self.profiles.iter().find(runs))
            .map(|p| p.id.clone())
    }

    pub fn active_profile(&self) -> &Profile {
        self.profiles.iter().find(|p| p.id == self.active).unwrap_or(&self.profiles[0])
    }

    /// Repairs anything a hand-edited or old file could break; the UI keeps the same bounds.
    pub fn sanitize(&mut self) {
        if self.profiles.is_empty() {
            self.profiles = Settings::default().profiles;
        }
        if !self.profiles.iter().any(|p| p.id == self.active) {
            self.active = self.profiles[0].id.clone();
        }
        for (action, key) in default_hotkeys() {
            self.hotkeys.entry(action).or_insert(key);
        }
        self.hotkeys.retain(|a, _| ACTIONS.contains(&a.as_str()));
        clean_names(&mut self.exclude);
        for p in &mut self.profiles {
            clean_names(&mut p.apps);
            clean_names(&mut p.focus_apps);
            p.focus_apps.retain(|a| p.apps.contains(a));
            for (c, lo, hi) in [(&mut p.b, B_MIN, B_MAX), (&mut p.k, K_MIN, K_MAX)] {
                c.day = c.day.clamp(lo, hi);
                c.night = c.night.clamp(lo, hi);
                c.eve_dur = c.eve_dur.clamp(1.0, 720.0);
                c.mor_dur = c.mor_dur.clamp(1.0, 720.0);
                c.eve_start = c.eve_start.rem_euclid(1440.0);
                c.mor_start = c.mor_start.rem_euclid(1440.0);
            }
        }
    }
}

fn path() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Ember").join(if cfg!(debug_assertions) { "settings-dev.json" } else { "settings.json" })
}

/// Whether Ember has never saved settings for this user.
pub fn first_run() -> bool {
    !path().exists()
}

pub fn load() -> Settings {
    let mut s = match std::fs::read_to_string(path()) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            eprintln!("ember: settings.json is unreadable ({e}); using defaults");
            let _ = std::fs::rename(path(), path().with_extension("json.bad"));
            Settings::default()
        }),
        Err(_) => Settings::default(),
    };
    for (action, old) in OLD_KEYS {
        if s.hotkeys.get(action).is_some_and(|k| k.eq_ignore_ascii_case(old)) {
            s.hotkeys.insert(action.into(), default_hotkeys()[action].clone());
        }
    }
    s.sanitize();
    s
}

pub fn save(s: &Settings) -> std::io::Result<()> {
    let p = path();
    std::fs::create_dir_all(p.parent().unwrap())?;
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
    std::fs::rename(tmp, p)
}

/// Keeps the hand adjustments (brightness, temperature) of the profiles that are not on screen.
#[derive(Default)]
pub struct Parked {
    /// The profile the adjustment on screen belongs to.
    owner: String,
    others: HashMap<String, (f64, f64)>,
}

impl Parked {
    /// Called with the profile now on screen; returns the adjustment to use from here on. `shared` takes it along.
    pub fn follow(&mut self, id: &str, shared: bool, current: (f64, f64)) -> (f64, f64) {
        if shared {
            self.others.clear();
        }
        if id == self.owner {
            return current;
        }
        let left = std::mem::replace(&mut self.owner, id.into());
        if shared {
            return current;
        }
        self.others.insert(left, current);
        self.others.remove(id).unwrap_or_default()
    }

    pub fn clear(&mut self) {
        self.others.clear();
    }

    /// Drops what a fade that started since `prev` ends, like for the profile on screen.
    pub fn expire(&mut self, profiles: &[Profile], prev: f64, now: f64, gap: f64) {
        self.others.retain(|id, off| {
            let Some(p) = profiles.iter().find(|p| p.id == *id) else { return false };
            if p.b.fade_started(prev, now, gap) {
                off.0 = 0.0;
            }
            if p.k.fade_started(prev, now, gap) {
                off.1 = 0.0;
            }
            *off != (0.0, 0.0)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch() -> Channel {
        Channel { day: 100.0, night: 40.0, eve_start: 1200.0, eve_dur: 60.0, mor_start: 360.0, mor_dur: 60.0 }
    }

    #[test]
    fn adjustments_follow_or_stay_with_their_profile() {
        let mut p = Parked::default();
        assert_eq!(p.follow("desk", false, (0.0, 0.0)), (0.0, 0.0));
        assert_eq!(p.follow("game", false, (-20.0, 0.0)), (0.0, 0.0));
        assert_eq!(p.follow("desk", false, (5.0, 100.0)), (-20.0, 0.0));
        assert_eq!(p.follow("game", false, (-20.0, 0.0)), (5.0, 100.0));
        // Shared again: the one on screen goes along and the parked ones are forgotten.
        assert_eq!(p.follow("desk", true, (5.0, 100.0)), (5.0, 100.0));
        assert_eq!(p.follow("game", false, (5.0, 100.0)), (0.0, 0.0));
    }

    #[test]
    fn a_parked_adjustment_ends_with_its_profiles_fade() {
        let desk = profile("desk", "Desk", (100.0, 40.0), (6500.0, 3000.0), (1200.0, 60.0), (360.0, 60.0));
        let mut p = Parked::default();
        p.follow("desk", false, (0.0, 0.0));
        p.follow("game", false, (-20.0, 0.0));
        p.expire(std::slice::from_ref(&desk), 1100.0, 1101.0, 1.0);
        assert_eq!(p.others.len(), 1);
        p.expire(&[desk], 1199.5, 1200.5, 1.0);
        assert!(p.others.is_empty());
    }

    #[test]
    fn plateaus_and_midpoints() {
        let c = ch();
        assert_eq!(c.value_at(12.0 * 60.0), 100.0);
        assert_eq!(c.value_at(23.0 * 60.0), 40.0);
        assert!((c.value_at(1230.0) - 70.0).abs() < 1e-9); // halfway through the evening fade
        assert!((c.value_at(390.0) - 70.0).abs() < 1e-9);
    }

    #[test]
    fn fade_may_cross_midnight() {
        let c = Channel { eve_start: 1380.0, eve_dur: 120.0, mor_start: 420.0, ..ch() };
        assert!((c.value_at(0.0) - 70.0).abs() < 1e-9); // 00:00 is the midpoint of 23:00 to 01:00
        assert_eq!(c.value_at(180.0), 40.0);
    }

    #[test]
    fn a_new_fade_is_noticed() {
        let c = ch();
        assert!(c.fade_started(1199.9, 1200.0, 0.1), "evening fade begins");
        assert!(!c.fade_started(1200.0, 1200.1, 0.1), "already under way");
        assert!(c.fade_started(1320.0, 420.0, 540.0), "slept through the morning fade");
        assert!(c.fade_started(720.0, 721.0, 1441.0), "asleep for more than a day");
        assert!(!c.fade_started(1230.0, 1170.0, 0.1), "clock set back an hour");
    }

    #[test]
    fn old_profiles_without_speed_still_load() {
        let json = r#"{"id":"a","name":"A","linked":true,
            "b":{"day":100,"night":60,"eveStart":1200,"eveDur":90,"morStart":390,"morDur":90},
            "k":{"day":6500,"night":3000,"eveStart":1200,"eveDur":90,"morStart":390,"morDur":90}}"#;
        let p: Profile = serde_json::from_str(json).unwrap();
        assert_eq!(p.speed, Speed::Normal);
    }

    #[test]
    fn lists_are_normalised() {
        let mut v = vec![" Game.EXE ".to_string(), "game.exe".to_string(), "".to_string()];
        clean_names(&mut v);
        assert_eq!(v, ["game.exe"]);
    }

    #[test]
    fn sanitize_repairs_bad_files() {
        let mut s = Settings { active: "gone".into(), profiles: vec![], hotkeys: Default::default(), enabled: true, quit_on_close: false, auto_switch: true, check_updates: true, clock12: false, on_top_main: false, on_top_tray: false, toasts: false, adjust_all: true, exclude: vec![] };
        s.sanitize();
        assert_eq!(s.active_profile().id, s.profiles[0].id);
        assert_eq!(s.hotkeys.len(), ACTIONS.len());
    }

    #[test]
    fn auto_profile_follows_running_programs() {
        let mut s = Settings::default();
        let mut game = s.profiles[0].clone();
        game.id = "game".into();
        game.apps = vec!["game.exe".into(), "launcher.exe".into()];
        let mut read = s.profiles[0].clone();
        read.id = "read".into();
        read.apps = vec!["reader.exe".into()];
        s.profiles.push(game);
        s.profiles.push(read);
        let run = |list: &[&str]| list.iter().map(|x| x.to_string()).collect::<std::collections::HashSet<_>>();
        assert_eq!(s.auto_profile(Some("reader.exe"), &run(&["reader.exe", "game.exe"]), Some("game")).as_deref(), Some("read"), "front program wins");
        assert_eq!(s.auto_profile(Some("browser.exe"), &run(&["game.exe", "reader.exe"]), Some("game")).as_deref(), Some("game"), "stays while its program runs");
        assert_eq!(s.auto_profile(None, &run(&["launcher.exe"]), Some("game")).as_deref(), Some("game"), "any of its programs keeps it");
        assert_eq!(s.auto_profile(Some("browser.exe"), &run(&["reader.exe"]), Some("game")).as_deref(), Some("read"), "moves to another running one");
        assert_eq!(s.auto_profile(Some("browser.exe"), &run(&[]), Some("game")), None, "nothing running: back to the picked profile");
        s.profiles[1].focus_apps = vec!["game.exe".into()];
        assert_eq!(s.auto_profile(Some("game.exe"), &run(&["game.exe"]), None).as_deref(), Some("game"), "in focus");
        assert_eq!(s.auto_profile(Some("ember.exe"), &run(&["game.exe"]), Some("game")), None, "focus only: running is not enough");
        assert_eq!(s.auto_profile(Some("ember.exe"), &run(&["game.exe", "launcher.exe"]), Some("game")).as_deref(), Some("game"), "its other program still runs");
    }
}
