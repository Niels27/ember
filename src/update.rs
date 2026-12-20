//! Finds, downloads and installs new releases from GitHub. The download is checked against the release's
//! SHA256SUMS.txt, then swapped in next to the running exe, which Windows allows to be renamed but not overwritten.
//! HTTPS and SHA-256 come from Windows itself (WinHTTP, CNG), so the exe needs no TLS library.

use serde::{Deserialize, Serialize};
use std::ffi::c_void;
use std::path::{Path, PathBuf};

const REPO: &str = "Niels27/ember";
const ASSET: &str = "Ember.exe";
/// Release notes containing this line make the app prompt users; other releases only show in the menus.
const IMPORTANT_MARKER: &str = "<!-- important -->";
const MAX_JSON: usize = 1_000_000;
const MAX_SUMS: usize = 10_000;
const MAX_EXE: usize = 50_000_000;
pub const AFTER_UPDATE_ARG: &str = "--after-update";

/// A release newer than the running app.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub important: bool,
    pub page: String,
    exe: String,
    sums: String,
}

/// What the updater remembers between runs, in its own file so the UI's settings round trips cannot overwrite it.
#[derive(Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct State {
    /// Unix seconds of the last successful check.
    pub last_check: u64,
    /// The newer release that check found, if any.
    pub release: Option<Release>,
    /// "Don't remind me about this version": the one version whose prompt is skipped.
    pub skip: String,
}

pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn state_path() -> PathBuf {
    let name = if cfg!(debug_assertions) { "update-dev.json" } else { "update.json" };
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Ember").join(name)
}

pub fn load_state() -> State {
    let mut s: State = std::fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    forget_installed(&mut s, current());
    s
}

/// After an update the remembered release is the one now running; it must not be offered again.
fn forget_installed(s: &mut State, current: &str) {
    if s.release.as_ref().is_some_and(|r| parse_tag(&format!("v{}", r.version)) <= parse_tag(&format!("v{current}"))) {
        s.release = None;
    }
}

pub fn save_state(s: &State) -> Result<(), String> {
    let path = state_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "v1.2.3" as numbers; anything else is refused.
fn parse_tag(tag: &str) -> Option<(u32, u32, u32)> {
    let mut it = tag.strip_prefix('v')?.split('.').map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// Reads GitHub's "latest release" JSON. Ok(None) when it is not newer than `current`.
pub fn parse_release(json: &str, current: &str) -> Result<Option<Release>, String> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        browser_download_url: String,
    }
    #[derive(Deserialize)]
    struct Latest {
        tag_name: String,
        #[serde(default)]
        body: Option<String>,
        assets: Vec<Asset>,
    }
    let r: Latest = serde_json::from_str(json).map_err(|e| format!("GitHub's release information is not in the expected format: {e}"))?;
    let version = parse_tag(&r.tag_name).ok_or_else(|| format!("Release tag \"{}\" is not a version like v1.2.3.", r.tag_name))?;
    let mine = parse_tag(&format!("v{current}")).ok_or("The running version is not a version like 1.2.3.")?;
    if version <= mine {
        return Ok(None);
    }
    // Only files of this repository's releases are accepted, whatever the JSON says.
    let prefix = format!("https://github.com/{REPO}/releases/download/");
    let url = |name: &str| {
        r.assets.iter().find(|a| a.name == name && a.browser_download_url.starts_with(&prefix)).map(|a| a.browser_download_url.clone()).ok_or_else(|| format!("The release has no {name}."))
    };
    Ok(Some(Release {
        version: r.tag_name[1..].to_string(),
        important: r.body.as_deref().unwrap_or("").contains(IMPORTANT_MARKER),
        page: format!("https://github.com/{REPO}/releases/tag/{}", r.tag_name),
        exe: url(ASSET)?,
        sums: url("SHA256SUMS.txt")?,
    }))
}

/// The SHA-256 that SHA256SUMS.txt lists for `name`, in lower-case hex.
pub fn expected_hash(sums: &str, name: &str) -> Result<String, String> {
    sums.lines()
        .filter_map(|l| l.trim().split_once(' '))
        .find(|(h, f)| h.len() == 64 && f.trim().trim_start_matches('*') == name)
        .map(|(h, _)| h.to_lowercase())
        .ok_or_else(|| format!("SHA256SUMS.txt does not list {name}."))
}

/// The newest release when it is newer than the running app.
pub fn check() -> Result<Option<Release>, String> {
    let json = http_get(&format!("https://api.github.com/repos/{REPO}/releases/latest"), MAX_JSON)?;
    parse_release(&String::from_utf8_lossy(&json), current())
}

/// Why a download could not be installed: the folder is read-only (link to the release page instead) or anything else.
pub enum DownloadError {
    NotWritable,
    Other(String),
}

/// Downloads the new exe next to `exe` as `.new` and checks it against the release's checksums.
pub fn download(r: &Release, exe: &Path) -> Result<PathBuf, DownloadError> {
    let sums = http_get(&r.sums, MAX_SUMS).map_err(DownloadError::Other)?;
    let expected = expected_hash(&String::from_utf8_lossy(&sums), ASSET).map_err(DownloadError::Other)?;
    let bytes = http_get(&r.exe, MAX_EXE).map_err(DownloadError::Other)?;
    let actual = sha256_hex(&bytes).map_err(DownloadError::Other)?;
    if actual != expected {
        return Err(DownloadError::Other(format!("The download does not match its checksum (expected {expected}, got {actual}).")));
    }
    let target = with_suffix(exe, "new");
    std::fs::write(&target, &bytes).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => DownloadError::NotWritable,
        _ => DownloadError::Other(format!("{}: {e}", target.display())),
    })?;
    Ok(target)
}

/// Puts `new` in place of the running `exe`, which is kept as `.old` until the next start.
pub fn install(new: &Path, exe: &Path) -> Result<(), String> {
    let old = with_suffix(exe, "old");
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| format!("Could not move the running exe aside: {e}"))?;
    if let Err(e) = std::fs::rename(new, exe) {
        let _ = std::fs::rename(&old, exe); // put the running version back
        return Err(format!("Could not move the new exe in: {e}"));
    }
    Ok(())
}

/// Deletes what an earlier update left next to the exe.
pub fn clean_up(exe: &Path) {
    for s in ["old", "new"] {
        let p = with_suffix(exe, s);
        if p.exists()
            && let Err(e) = std::fs::remove_file(&p)
        {
            eprintln!("ember: could not delete {}: {e}", p.display());
        }
    }
}

fn with_suffix(exe: &Path, s: &str) -> PathBuf {
    let mut p = exe.as_os_str().to_owned();
    p.push(".");
    p.push(s);
    PathBuf::from(p)
}

/// Blocks until process `pid` has exited, at most 30 s: the new version starts while the old one is still closing.
pub fn wait_for_exit(pid: u32) {
    unsafe {
        let h = OpenProcess(0x0010_0000, 0, pid); // SYNCHRONIZE
        if !h.is_null() {
            WaitForSingleObject(h, 30_000);
            CloseHandle(h);
        }
    }
}

/// Opens a web page in the default browser.
pub fn open_page(url: &str) {
    if url.starts_with("https://github.com/") {
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
    fn CloseHandle(h: *mut c_void) -> i32;
}

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptHash(alg: usize, secret: *const u8, secret_len: u32, input: *const u8, input_len: u32, out: *mut u8, out_len: u32) -> i32;
}

fn sha256_hex(data: &[u8]) -> Result<String, String> {
    const BCRYPT_SHA256_ALG_HANDLE: usize = 0x41; // pseudo handle, Windows 10 and later
    let mut out = [0u8; 32];
    let len = u32::try_from(data.len()).map_err(|_| "file too large to hash")?;
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null(), 0, data.as_ptr(), len, out.as_mut_ptr(), 32) };
    if status != 0 {
        return Err(format!("Windows could not compute SHA-256 (status {status:#x})."));
    }
    Ok(out.iter().map(|b| format!("{b:02x}")).collect())
}

#[link(name = "winhttp")]
unsafe extern "system" {
    fn WinHttpOpen(agent: *const u16, access: u32, proxy: *const u16, bypass: *const u16, flags: u32) -> *mut c_void;
    fn WinHttpConnect(session: *mut c_void, host: *const u16, port: u16, reserved: u32) -> *mut c_void;
    fn WinHttpOpenRequest(conn: *mut c_void, verb: *const u16, path: *const u16, version: *const u16, referrer: *const u16, accept: *const *const u16, flags: u32) -> *mut c_void;
    fn WinHttpSendRequest(req: *mut c_void, headers: *const u16, headers_len: u32, optional: *const c_void, optional_len: u32, total: u32, context: usize) -> i32;
    fn WinHttpReceiveResponse(req: *mut c_void, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(req: *mut c_void, level: u32, name: *const u16, buf: *mut c_void, len: *mut u32, index: *mut u32) -> i32;
    fn WinHttpReadData(req: *mut c_void, buf: *mut c_void, len: u32, read: *mut u32) -> i32;
    fn WinHttpCloseHandle(h: *mut c_void) -> i32;
}

/// Closes a WinHTTP handle when it goes out of scope.
struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

/// GETs an https URL, following redirects (release downloads redirect to GitHub's file host), up to `max` bytes.
fn http_get(url: &str, max: usize) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://").ok_or("Only https addresses are allowed.")?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let fail = |what: &str| format!("{what} failed for {host} (error {}).", std::io::Error::last_os_error());
    unsafe {
        let agent = wide(&format!("Ember/{}", current()));
        let session = Handle(WinHttpOpen(agent.as_ptr(), 4, std::ptr::null(), std::ptr::null(), 0)); // automatic proxy
        if session.0.is_null() {
            return Err(fail("Starting WinHTTP"));
        }
        let conn = Handle(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0));
        if conn.0.is_null() {
            return Err(fail("Connecting"));
        }
        let req = Handle(WinHttpOpenRequest(conn.0, wide("GET").as_ptr(), wide(&path).as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0x0080_0000)); // WINHTTP_FLAG_SECURE
        if req.0.is_null() {
            return Err(fail("Opening the request"));
        }
        let headers = wide("Accept: application/vnd.github+json, application/octet-stream\r\n");
        if WinHttpSendRequest(req.0, headers.as_ptr(), u32::MAX, std::ptr::null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0 {
            return Err(fail("The request"));
        }
        let (mut status, mut len) = (0u32, 4u32);
        WinHttpQueryHeaders(req.0, 19 | 0x2000_0000, std::ptr::null(), &mut status as *mut u32 as *mut c_void, &mut len, std::ptr::null_mut()); // STATUS_CODE | FLAG_NUMBER
        if status != 200 {
            return Err(format!("{url} returned HTTP {status}."));
        }
        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            if WinHttpReadData(req.0, chunk.as_mut_ptr() as *mut c_void, chunk.len() as u32, &mut read) == 0 {
                return Err(fail("Reading the response"));
            }
            if read == 0 {
                return Ok(body);
            }
            body.extend_from_slice(&chunk[..read as usize]);
            if body.len() > max {
                return Err(format!("{url} is larger than the {max} byte limit."));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DL: &str = "https://github.com/Niels27/ember/releases/download/v1.3.0/";

    fn json(tag: &str, body: &str, exe_url: &str) -> String {
        serde_json::json!({ "tag_name": tag, "body": body, "assets": [
            { "name": "Ember.exe", "browser_download_url": exe_url },
            { "name": "SHA256SUMS.txt", "browser_download_url": format!("{DL}SHA256SUMS.txt") } ] })
        .to_string()
    }

    #[test]
    fn newer_release_is_found_and_marked() {
        let r = parse_release(&json("v1.3.0", "notes\n<!-- important -->", &format!("{DL}Ember.exe")), "1.2.0").unwrap().unwrap();
        assert_eq!(r.version, "1.3.0");
        assert!(r.important);
        assert_eq!(r.page, "https://github.com/Niels27/ember/releases/tag/v1.3.0");
        assert!(!parse_release(&json("v1.3.0", "notes", &format!("{DL}Ember.exe")), "1.2.0").unwrap().unwrap().important);
    }

    #[test]
    fn same_or_older_is_not_an_update() {
        assert_eq!(parse_release(&json("v1.2.0", "", &format!("{DL}Ember.exe")), "1.2.0").unwrap(), None);
        assert_eq!(parse_release(&json("v1.10.0", "", &format!("{DL}Ember.exe")), "1.9.9").unwrap().unwrap().version, "1.10.0");
        assert_eq!(parse_release(&json("v0.9.0", "", &format!("{DL}Ember.exe")), "1.2.0").unwrap(), None);
    }

    #[test]
    fn bad_tags_and_foreign_downloads_are_refused() {
        assert!(parse_release(&json("1.3.0", "", &format!("{DL}Ember.exe")), "1.2.0").is_err());
        assert!(parse_release(&json("v1.3", "", &format!("{DL}Ember.exe")), "1.2.0").is_err());
        assert!(parse_release(&json("v1.3.0-beta", "", &format!("{DL}Ember.exe")), "1.2.0").is_err());
        assert!(parse_release(&json("v1.3.0", "", "https://example.com/Ember.exe"), "1.2.0").is_err());
    }

    #[test]
    fn installed_release_is_forgotten() {
        let rel = |v: &str| Some(Release { version: v.into(), important: false, page: String::new(), exe: String::new(), sums: String::new() });
        let mut s = State { release: rel("1.3.0"), ..Default::default() };
        forget_installed(&mut s, "1.2.0");
        assert!(s.release.is_some(), "a newer release stays");
        forget_installed(&mut s, "1.3.0");
        assert!(s.release.is_none(), "the running version is not offered");
    }

    #[test]
    fn checksum_lines_are_read() {
        let h = "d791f40df823a03733a9d420fd6d76459dce12f7a9fe46b8e3b34552b40064bd";
        assert_eq!(expected_hash(&format!("{h}  Ember.exe\r\n"), "Ember.exe").unwrap(), h);
        assert_eq!(expected_hash(&format!("{}  *Ember.exe\n", h.to_uppercase()), "Ember.exe").unwrap(), h);
        assert!(expected_hash(&format!("{h}  Other.exe\n"), "Ember.exe").is_err());
    }

    #[test]
    fn sha256_matches_a_known_value() {
        assert_eq!(sha256_hex(b"abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn install_swaps_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("ember-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Ember.exe");
        std::fs::write(&exe, b"old").unwrap();
        let new = with_suffix(&exe, "new");
        std::fs::write(&new, b"new").unwrap();
        install(&new, &exe).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(with_suffix(&exe, "old")).unwrap(), b"old");
        clean_up(&exe);
        assert!(!with_suffix(&exe, "old").exists());
        std::fs::remove_file(&exe).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    /// Downloads the real latest release and checks it against its checksum. `cargo test real_download -- --ignored`
    #[test]
    #[ignore]
    fn real_download() {
        let r = parse_release(&String::from_utf8(http_get(&format!("https://api.github.com/repos/{REPO}/releases/latest"), MAX_JSON).unwrap()).unwrap(), "0.0.1").unwrap().unwrap();
        let sums = http_get(&r.sums, MAX_SUMS).unwrap();
        let exe = http_get(&r.exe, MAX_EXE).unwrap();
        assert_eq!(sha256_hex(&exe).unwrap(), expected_hash(&String::from_utf8_lossy(&sums), ASSET).unwrap());
    }
}
