//! The app icon, drawn in code so the tray, the window and the exe file all share one source.
//! "Horizon": a half sun on the horizon above two fading bars. The same shapes are in ui/index.html
//! and assets/ember.svg, on a 64-unit grid.

const AMBER: [u8; 3] = [255, 168, 87]; // #ffa857
const SAMPLES: usize = 4; // per axis, for smooth edges

/// Opacity of the drawing at a point of the 64 x 64 grid.
fn coverage(x: f32, y: f32) -> f32 {
    let y = y + 3.0; // the shapes sit a little low on the grid; this centres them
    let sun = y <= 38.0 && (x - 32.0).powi(2) + (y - 38.0).powi(2) <= 25.0 * 25.0;
    let bar = |x0: f32, x1: f32, y0: f32, y1: f32| {
        let r = (y1 - y0) / 2.0;
        let cx = x.clamp(x0 + r, x1 - r);
        y >= y0 && y <= y1 && (x - cx).powi(2) + (y - (y0 + r)).powi(2) <= r * r
    };
    if sun {
        1.0
    } else if bar(7.0, 57.0, 44.0, 49.0) {
        0.65
    } else if bar(15.0, 49.0, 53.0, 58.0) {
        0.35
    } else {
        0.0
    }
}

/// An n x n RGBA image of the icon on a transparent background.
pub fn icon_rgba(n: usize) -> Vec<u8> {
    let mut px = vec![0u8; n * n * 4];
    let step = 64.0 / n as f32;
    for y in 0..n {
        for x in 0..n {
            let mut a = 0.0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let fx = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) * step;
                    let fy = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) * step;
                    a += coverage(fx, fy);
                }
            }
            a /= (SAMPLES * SAMPLES) as f32;
            let i = (y * n + x) * 4;
            px[i..i + 3].copy_from_slice(&AMBER);
            px[i + 3] = (a * 255.0).round() as u8;
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_is_solid_and_corners_are_clear() {
        let n = 64;
        let px = icon_rgba(n);
        let alpha = |x: usize, y: usize| px[(y * n + x) * 4 + 3];
        assert_eq!(alpha(32, 26), 255); // inside the sun
        assert_eq!(alpha(1, 1), 0);
        assert_eq!(alpha(62, 62), 0);
        assert!(alpha(32, 43) > 100 && alpha(32, 43) < 200); // the first, partly faded bar
    }

    /// `cargo test export_icon -- --ignored` writes a 512 px RGBA dump, which is turned into assets/ember-512.png.
    #[test]
    #[ignore]
    fn export_icon() {
        std::fs::create_dir_all("assets").unwrap();
        std::fs::write("assets/ember-512.rgba", icon_rgba(512)).unwrap();
    }
}
