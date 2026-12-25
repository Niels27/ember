//! Monitor names and whether Windows HDR is on, from the display configuration API.
use std::collections::HashMap;

pub struct Monitor {
    /// The name in Windows settings; empty for most laptop panels.
    pub name: String,
    pub hdr: bool,
}

const ONLY_ACTIVE_PATHS: u32 = 2;
const GET_SOURCE_NAME: u32 = 1;
const GET_TARGET_NAME: u32 = 2;
const GET_ADVANCED_COLOR: u32 = 9;
/// Windows 11 24H2 and later. It tells HDR apart from SDR wide color, which the older query also reports as on.
const GET_ADVANCED_COLOR_2: u32 = 15;
const MODE_HDR: u32 = 2;

type Luid = [u32; 2];

#[repr(C)]
#[derive(Clone, Copy)]
struct Path {
    source: Luid,
    source_id: u32,
    source_rest: [u32; 2],
    target: Luid,
    target_id: u32,
    target_rest: [u32; 9],
    flags: u32,
}

/// DISPLAYCONFIG_MODE_INFO, which is only passed through.
type Mode = [u64; 8];

#[repr(C)]
struct Info<T> {
    kind: u32,
    size: u32,
    adapter: Luid,
    id: u32,
    data: T,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TargetName {
    flags_to_connector: [u32; 4],
    name: [u16; 64],
    path: [u16; 128],
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetDisplayConfigBufferSizes(flags: u32, paths: *mut u32, modes: *mut u32) -> i32;
    fn QueryDisplayConfig(flags: u32, path_count: *mut u32, paths: *mut Path, mode_count: *mut u32, modes: *mut Mode, topology: *mut u32) -> i32;
    fn DisplayConfigGetDeviceInfo(info: *mut std::ffi::c_void) -> i32;
}

/// `T` must be the plain-data body that `kind` fills in.
fn query<T: Copy>(kind: u32, adapter: Luid, id: u32) -> Option<T> {
    let mut info: Info<T> = unsafe { std::mem::zeroed() };
    info.kind = kind;
    info.size = size_of::<Info<T>>() as u32;
    info.adapter = adapter;
    info.id = id;
    (unsafe { DisplayConfigGetDeviceInfo((&raw mut info).cast()) } == 0).then_some(info.data)
}

fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(s.split(|c| *c == 0).next().unwrap_or_default())
}

fn is_hdr(p: &Path) -> bool {
    // Flags, color encoding, bits per channel, active mode.
    if let Some([_, _, _, mode]) = query::<[u32; 4]>(GET_ADVANCED_COLOR_2, p.target, p.target_id) {
        return mode == MODE_HDR;
    }
    // Bit 1: advanced color is on. Bit 2: it is SDR wide color, not HDR.
    query::<[u32; 3]>(GET_ADVANCED_COLOR, p.target, p.target_id).is_some_and(|[flags, ..]| flags & 0b110 == 0b010)
}

/// Active monitors by GDI device name (`\\.\DISPLAY1`). Empty when Windows can't tell.
pub fn monitors() -> HashMap<String, Monitor> {
    let mut out: HashMap<String, Monitor> = HashMap::new();
    let (mut paths, mut modes) = (0, 0);
    if unsafe { GetDisplayConfigBufferSizes(ONLY_ACTIVE_PATHS, &mut paths, &mut modes) } != 0 {
        return out;
    }
    let mut path_buf: Vec<Path> = vec![unsafe { std::mem::zeroed() }; paths as usize];
    let mut mode_buf: Vec<Mode> = vec![[0; 8]; modes as usize];
    let ok = unsafe { QueryDisplayConfig(ONLY_ACTIVE_PATHS, &mut paths, path_buf.as_mut_ptr(), &mut modes, mode_buf.as_mut_ptr(), std::ptr::null_mut()) } == 0;
    if !ok {
        return out;
    }
    for p in path_buf.iter().take(paths as usize) {
        let Some(device) = query::<[u16; 32]>(GET_SOURCE_NAME, p.source, p.source_id) else { continue };
        let name = query::<TargetName>(GET_TARGET_NAME, p.target, p.target_id).map(|t| text(&t.name)).unwrap_or_default();
        let hdr = is_hdr(p);
        // Mirrored monitors share one device; HDR on either of them counts.
        out.entry(text(&device)).and_modify(|m| m.hdr |= hdr).or_insert(Monitor { name, hdr });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_match_windows() {
        assert_eq!(size_of::<Path>(), 72);
        assert_eq!(size_of::<Info<[u16; 32]>>(), 84);
        assert_eq!(size_of::<Info<TargetName>>(), 420);
        assert_eq!(size_of::<Info<[u32; 3]>>(), 32);
        assert_eq!(size_of::<Info<[u32; 4]>>(), 36);
    }

    #[test]
    #[ignore = "prints the monitors of this PC"]
    fn list_monitors() {
        let mut paths = (0, 0);
        assert_eq!(unsafe { GetDisplayConfigBufferSizes(ONLY_ACTIVE_PATHS, &mut paths.0, &mut paths.1) }, 0);
        let start = std::time::Instant::now();
        let found = monitors();
        println!("{} paths, read in {:?}", paths.0, start.elapsed());
        for (device, m) in found {
            println!("{device} {:?} hdr={}", m.name, m.hdr);
        }
    }
}
