//! Thin Win32 bindings for the few things std and the window crates don't cover.
use std::ffi::c_void;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[repr(C)]
struct SystemTime {
    year: u16,
    month: u16,
    dow: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    ms: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(t: *mut SystemTime);
    fn CreateMutexW(attr: *const c_void, owner: i32, name: *const u16) -> *mut c_void;
    fn GetLastError() -> u32;
    fn GetTickCount() -> u32;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegSetKeyValueW(key: isize, sub: *const u16, name: *const u16, ty: u32, data: *const c_void, size: u32) -> i32;
    fn RegDeleteKeyValueW(key: isize, sub: *const u16, name: *const u16) -> i32;
    fn RegGetValueW(key: isize, sub: *const u16, name: *const u16, flags: u32, ty: *mut u32, data: *mut c_void, size: *mut u32) -> i32;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(hwnd: isize, attr: u32, value: *const c_void, size: u32) -> i32;
}

/// Local time as minutes since midnight, with fractional seconds.
pub fn local_minutes() -> f64 {
    let mut t: SystemTime = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    t.hour as f64 * 60.0 + t.minute as f64 + t.second as f64 / 60.0
}

/// False when another Ember is already running.
pub fn single_instance() -> bool {
    let name = wide("Local\\Ember.SingleInstance");
    unsafe {
        CreateMutexW(std::ptr::null(), 0, name.as_ptr()); // handle lives until the process exits
        GetLastError() != 183 // ERROR_ALREADY_EXISTS
    }
}

const HKCU: isize = 0x8000_0001u32 as i32 as isize;
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub fn autostart_enabled() -> bool {
    let (key, name) = (wide(RUN_KEY), wide("Ember"));
    let mut size = 0u32;
    unsafe { RegGetValueW(HKCU, key.as_ptr(), name.as_ptr(), 0x2, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) == 0 }
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let (key, name) = (wide(RUN_KEY), wide("Ember"));
    let code = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = wide(&format!("\"{}\" --tray", exe.display()));
        unsafe { RegSetKeyValueW(HKCU, key.as_ptr(), name.as_ptr(), 1, cmd.as_ptr() as *const c_void, (cmd.len() * 2) as u32) }
    } else {
        let code = unsafe { RegDeleteKeyValueW(HKCU, key.as_ptr(), name.as_ptr()) };
        if code == 2 { 0 } else { code } // already absent
    };
    if code == 0 { Ok(()) } else { Err(format!("Windows refused the startup entry (error {code})")) }
}

/// Windows 11 window chrome: dark title bar, tinted caption and optional rounded corners.
pub fn style_window(hwnd: isize, caption_bgr: u32, rounded: bool) {
    let set = |attr: u32, v: u32| unsafe {
        DwmSetWindowAttribute(hwnd, attr, &v as *const u32 as *const c_void, 4);
    };
    set(20, 1); // immersive dark mode
    set(34, caption_bgr); // border
    set(35, caption_bgr); // caption
    set(36, 0x00E3ECF4); // caption text
    if rounded {
        set(33, 2); // DWMWCP_ROUND
    }
}

// ---- running programs ----

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    prio: i32,
    flags: u32,
    exe: [u16; 260],
}

#[repr(C)]
struct OpenFileName {
    size: u32,
    owner: isize,
    instance: isize,
    filter: *const u16,
    custom: *mut u16,
    max_custom: u32,
    filter_index: u32,
    file: *mut u16,
    max_file: u32,
    file_title: *mut u16,
    max_file_title: u32,
    initial_dir: *const u16,
    title: *const u16,
    flags: u32,
    file_offset: u16,
    file_ext: u16,
    def_ext: *const u16,
    cust_data: isize,
    hook: isize,
    template: *const u16,
    reserved: *mut c_void,
    reserved2: u32,
    flags_ex: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn CloseHandle(h: *mut c_void) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
    fn QueryFullProcessImageNameW(h: *mut c_void, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Process32FirstW(snap: isize, e: *mut ProcessEntry) -> i32;
    fn Process32NextW(snap: isize, e: *mut ProcessEntry) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetLastInputInfo(info: *mut [u32; 2]) -> i32;
    fn SetWindowPos(hwnd: isize, after: isize, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, param: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn GetWindow(hwnd: isize, cmd: u32) -> isize;
    fn GetWindowTextW(hwnd: isize, buf: *mut u16, max: i32) -> i32;
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(token: *mut c_void, class: i32, info: *mut c_void, size: u32, len: *mut u32) -> i32;
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(owner: isize, verb: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32) -> isize;
}
#[link(name = "comdlg32")]
unsafe extern "system" {
    fn GetOpenFileNameW(o: *mut OpenFileName) -> i32;
}
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(hwnd: isize, attr: u32, value: *mut c_void, size: u32) -> i32;
}

/// Whether this process runs as administrator.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), 0x8, &mut token) == 0 {
            return false; // TOKEN_QUERY refused
        }
        let (mut elevated, mut len) = (0u32, 0u32);
        let ok = GetTokenInformation(token, 20, &mut elevated as *mut u32 as *mut c_void, 4, &mut len) != 0; // TokenElevation
        CloseHandle(token);
        ok && elevated != 0
    }
}

/// Starts `exe` as administrator, which shows the Windows prompt. False if that was refused.
pub fn run_as_admin(exe: &std::path::Path, args: &str) -> bool {
    let (verb, exe, args) = (wide("runas"), wide(&exe.to_string_lossy()), wide(args));
    // Success is any value above 32.
    unsafe { ShellExecuteW(0, verb.as_ptr(), exe.as_ptr(), args.as_ptr(), std::ptr::null(), 1) > 32 }
}

/// The window in front, 0 while Windows is switching.
pub fn foreground_window() -> isize {
    unsafe { GetForegroundWindow() }
}

/// Milliseconds since the last keyboard or mouse input.
pub fn idle_ms() -> u32 {
    let mut info = [8u32, 0]; // LASTINPUTINFO: its size, then the tick count of the last input
    unsafe { if GetLastInputInfo(&mut info) == 0 { 0 } else { GetTickCount().wrapping_sub(info[1]) } }
}

/// Puts `hwnd` right behind `front`. Leaving the always-on-top layer alone would still keep it over normal windows.
pub fn place_behind(hwnd: isize, front: isize) {
    unsafe { SetWindowPos(hwnd, front, 0, 0, 0, 0, 0x13) }; // SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE
}

fn base_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_lowercase()
}

fn exe_of_pid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        ok.then(|| base_name(&String::from_utf16_lossy(&buf[..n as usize])))
    }
}

/// The program that owns the window in front, as a lower-case file name.
pub fn foreground_exe() -> Option<String> {
    let mut pid = 0u32;
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd == 0 || GetWindowThreadProcessId(hwnd, &mut pid) == 0 {
            return None;
        }
    }
    // Games with anti-cheat often refuse OpenProcess even for this limited query; the snapshot still names them.
    exe_of_pid(pid).or_else(|| processes().into_iter().find(|(p, _)| *p == pid).map(|(_, exe)| exe))
}

/// File names (lower case) of every running process.
pub fn running_exes() -> std::collections::HashSet<String> {
    processes().into_iter().map(|(_, exe)| exe).collect()
}

/// Process ids and file names (lower case) from a process snapshot, which needs no access to the processes themselves.
fn processes() -> Vec<(u32, String)> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(0x2, 0); // TH32CS_SNAPPROCESS
        if snap == -1 {
            return out;
        }
        let mut e: ProcessEntry = std::mem::zeroed();
        e.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snap, &mut e) != 0;
        while more {
            let len = e.exe.iter().position(|&c| c == 0).unwrap_or(e.exe.len());
            out.push((e.pid, String::from_utf16_lossy(&e.exe[..len]).to_lowercase()));
            more = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap as *mut c_void);
    }
    out
}

unsafe extern "system" fn collect_window(hwnd: isize, param: isize) -> i32 {
    let out = unsafe { &mut *(param as *mut Vec<(String, String)>) };
    unsafe {
        let mut cloaked = 0u32; // UWP apps keep invisible "cloaked" windows around
        DwmGetWindowAttribute(hwnd, 14, &mut cloaked as *mut u32 as *mut c_void, 4);
        if IsWindowVisible(hwnd) == 0 || GetWindow(hwnd, 4) != 0 || cloaked != 0 {
            return 1;
        }
        let mut title = [0u16; 256];
        let n = GetWindowTextW(hwnd, title.as_mut_ptr(), 256);
        if n <= 0 {
            return 1;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if let Some(exe) = exe_of_pid(pid) {
            out.push((exe, String::from_utf16_lossy(&title[..n as usize])));
        }
    }
    1
}

/// Programs with a visible top-level window, as (file name, window title), one per program.
pub fn open_windows() -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = vec![];
    unsafe { EnumWindows(collect_window, &mut all as *mut _ as isize) };
    let mut seen = std::collections::HashSet::new();
    all.retain(|(exe, _)| seen.insert(exe.clone()));
    all
}

/// Shows the Windows file picker for programs; returns the chosen file name in lower case.
pub fn pick_exe(owner: isize) -> Option<String> {
    let filter = "Programs\0*.exe\0\0".encode_utf16().collect::<Vec<u16>>();
    let title = wide("Choose a program");
    let mut file = [0u16; 1024];
    let mut o: OpenFileName = unsafe { std::mem::zeroed() };
    o.size = std::mem::size_of::<OpenFileName>() as u32;
    o.owner = owner;
    o.filter = filter.as_ptr();
    o.filter_index = 1;
    o.file = file.as_mut_ptr();
    o.max_file = file.len() as u32;
    o.title = title.as_ptr();
    o.flags = 0x1000 | 0x800 | 0x8 | 0x80000; // file must exist, path must exist, keep the working folder, explorer style
    if unsafe { GetOpenFileNameW(&mut o) } == 0 {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(base_name(&String::from_utf16_lossy(&file[..len])))
}
