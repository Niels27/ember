//! Writes ember.ico from the in-code icon and links it into the exe as its file icon.
#[path = "src/icon.rs"]
mod icon;

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=src/icon.rs");
    let sizes = [16usize, 32, 48, 64, 128];
    let mut images = vec![];
    for &n in &sizes {
        let rgba = icon::icon_rgba(n);
        // 32-bit BMP payload, rows bottom-up as BGRA, followed by an empty AND mask.
        let mut bmp = vec![];
        for v in [40u32, n as u32, 2 * n as u32] {
            bmp.extend(v.to_le_bytes());
        }
        bmp.extend(1u16.to_le_bytes()); // planes
        bmp.extend(32u16.to_le_bytes()); // bits per pixel
        bmp.extend([0u8; 24]); // compression, size, resolution, palette: all default
        for y in (0..n).rev() {
            for x in 0..n {
                let i = (y * n + x) * 4;
                bmp.extend([rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        bmp.extend(vec![0u8; n.div_ceil(32) * 4 * n]);
        images.push(bmp);
    }

    let mut ico = vec![0, 0, 1, 0];
    ico.extend((sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len();
    for (&n, img) in sizes.iter().zip(&images) {
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((img.len() as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        offset += img.len();
    }
    images.iter().for_each(|img| ico.extend(img));

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("ember.ico"), ico).unwrap();
    let rc = out.join("ember.rc");
    fs::write(&rc, format!("1 ICON \"{}\"\n", out.join("ember.ico").to_string_lossy().replace('\\', "/"))).unwrap();
    embed_resource::compile(rc, embed_resource::NONE).manifest_optional().unwrap();
}
