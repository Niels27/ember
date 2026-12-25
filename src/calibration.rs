//! The calibration curve a monitor's color profile asks the graphics card to apply.
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum Curve {
    /// Evenly spaced output levels (0 to 1) for red, green and blue.
    Table([Vec<f64>; 3]),
    /// Gamma, output at black and output at white for red, green and blue.
    Power([[f64; 3]; 3]),
}

impl Curve {
    /// Output level for an input level, both 0 to 1.
    pub fn at(&self, channel: usize, x: f64) -> f64 {
        let y = match self {
            Curve::Table(t) => {
                let t = &t[channel];
                let pos = x * (t.len() - 1) as f64;
                let i = (pos as usize).min(t.len() - 2);
                t[i] + (t[i + 1] - t[i]) * (pos - i as f64)
            }
            Curve::Power(p) => {
                let [gamma, lo, hi] = p[channel];
                lo + (hi - lo) * x.powf(gamma)
            }
        };
        y.clamp(0.0, 1.0)
    }

    /// A damaged profile must not black out or invert the screen.
    fn usable(&self) -> bool {
        (0..3).all(|c| self.at(c, 1.0) >= 0.5 && self.at(c, 0.0) <= 0.25)
    }
}

/// The calibration in a color profile file, if it has one.
pub fn load(path: &Path) -> Option<Curve> {
    match std::fs::read(path) {
        Ok(icc) => parse(&icc),
        Err(e) => {
            eprintln!("ember: could not read the color profile {}: {e}", path.display());
            None
        }
    }
}

fn parse(icc: &[u8]) -> Option<Curve> {
    // `vcgt` is what calibration tools write; `MS00` is where the Windows calibration wizard keeps its result.
    let curve = tag(icc, b"vcgt").and_then(vcgt).or_else(|| tag(icc, b"MS00").and_then(windows))?;
    curve.usable().then_some(curve)
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn slice(b: &[u8], at: u32, len: u32) -> Option<&[u8]> {
    b.get(at as usize..(at as usize).checked_add(len as usize)?)
}

fn tag<'a>(icc: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let entry = icc.get(132..)?.chunks_exact(12).take(u32_at(icc, 128)? as usize).find(|e| e.starts_with(name))?;
    slice(icc, u32_at(entry, 4)?, u32_at(entry, 8)?)
}

fn vcgt(t: &[u8]) -> Option<Curve> {
    if u32_at(t, 8)? == 1 {
        let mut p = [[0.0; 3]; 3];
        for (i, v) in p.iter_mut().flatten().enumerate() {
            *v = u32_at(t, 12 + i * 4)? as i32 as f64 / 65536.0;
        }
        return p.iter().all(|c| c[0] > 0.0).then_some(Curve::Power(p));
    }
    let (channels, count, size) = (u16_at(t, 12)? as usize, u16_at(t, 14)? as usize, u16_at(t, 16)? as usize);
    if !matches!(channels, 1 | 3) || count < 2 || !matches!(size, 1 | 2) {
        return None;
    }
    let data = t.get(18..18 + channels * count * size)?;
    let channel = |c: usize| -> Vec<f64> {
        let c = if channels == 1 { 0 } else { c };
        let bytes = &data[c * count * size..(c + 1) * count * size];
        bytes.chunks_exact(size).map(|v| if size == 1 { v[0] as f64 / 255.0 } else { u16::from_be_bytes([v[0], v[1]]) as f64 / 65535.0 }).collect()
    };
    Some(Curve::Table([channel(0), channel(1), channel(2)]))
}

/// shortcut: reads the curves the Windows wizard writes, not the schema's HDRToneResponseCurves; add those if a
/// tool turns out to use them.
fn windows(t: &[u8]) -> Option<Curve> {
    let xml = slice(t, u32_at(t, 8)?, u32_at(t, 12)?)?;
    let xml = String::from_utf16_lossy(&xml.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>());
    let curves = xml.split_once("ParameterizedCurves>")?.1.split_once("ParameterizedCurves>")?.0;
    let mut p = [[0.0; 3]; 3];
    for (out, name) in p.iter_mut().zip(["RedTRC", "GreenTRC", "BlueTRC"]) {
        let attrs = curves.split_once(name)?.1.split_once('>')?.0;
        let get = |key: &str, default: f64| match attrs.split_once(&format!(" {key}=\"")) {
            Some((_, v)) => v.split_once('"')?.0.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
            None => Some(default),
        };
        *out = [get("Gamma", 1.0).filter(|g| *g > 0.0)?, get("Offset1", 0.0)?, get("Gain", 1.0)?];
    }
    Some(Curve::Power(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut icc = vec![0; 128];
        icc.extend(1u32.to_be_bytes());
        icc.extend(name);
        icc.extend(144u32.to_be_bytes());
        icc.extend((data.len() as u32).to_be_bytes());
        icc.extend(data);
        icc
    }

    fn table(channels: u16, size: u16, data: &[u8]) -> Vec<u8> {
        let mut t = b"vcgt\0\0\0\0\0\0\0\0".to_vec();
        for v in [channels, (data.len() as u16) / channels / size, size] {
            t.extend(v.to_be_bytes());
        }
        t.extend(data);
        t
    }

    #[test]
    fn reads_tables() {
        let c = parse(&profile(b"vcgt", &table(3, 1, &[0, 255, 0, 204, 0, 153]))).unwrap();
        assert!((c.at(0, 0.5) - 0.5).abs() < 1e-9);
        assert!((c.at(1, 1.0) - 0.8).abs() < 1e-9);
        assert!((c.at(2, 1.0) - 0.6).abs() < 1e-9);
        let c = parse(&profile(b"vcgt", &table(1, 2, &[0, 0, 0x40, 0, 0xff, 0xff]))).unwrap();
        assert!((c.at(2, 0.5) - 0.25).abs() < 1e-3);
    }

    #[test]
    fn reads_formulas() {
        let mut t = b"vcgt\0\0\0\0\0\0\0\x01".to_vec();
        for v in [2.0, 0.0, 1.0, 1.0, 0.0, 0.9, 1.0, 0.0, 0.8] {
            t.extend(((v * 65536.0) as i32).to_be_bytes());
        }
        let c = parse(&profile(b"vcgt", &t)).unwrap();
        assert!((c.at(0, 0.5) - 0.25).abs() < 1e-3);
        assert!((c.at(2, 1.0) - 0.8).abs() < 1e-3);
    }

    #[test]
    fn reads_the_windows_wizard() {
        let xml = r#"<cal:ParameterizedCurves><wcs:RedTRC Gamma="0.5" Gain="1.0" Offset1="0.0"/><wcs:GreenTRC Gamma="1" Gain="0.9" Offset1="0.0"/><wcs:BlueTRC Gamma="1"/></cal:ParameterizedCurves>"#;
        let xml: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut t = b"MS10\0\0\0\0\0\0\0\x10".to_vec();
        t.extend((xml.len() as u32).to_be_bytes());
        t.extend(xml);
        let c = parse(&profile(b"MS00", &t)).unwrap();
        assert_eq!(c, Curve::Power([[0.5, 0.0, 1.0], [1.0, 0.0, 0.9], [1.0, 0.0, 1.0]]));
    }

    #[test]
    fn ignores_missing_damaged_and_black_curves() {
        assert_eq!(parse(&profile(b"rTRC", &[0; 20])), None);
        assert_eq!(parse(&[0; 40]), None);
        let good = profile(b"vcgt", &table(3, 1, &[0, 255, 0, 255, 0, 255]));
        assert!(parse(&good).is_some());
        for len in 0..good.len() {
            assert_eq!(parse(&good[..len]), None);
        }
        assert_eq!(parse(&profile(b"vcgt", &table(3, 1, &[0; 6]))), None);
    }

    #[test]
    #[ignore = "reads a profile named in EMBER_ICC"]
    fn read_a_real_profile() {
        println!("{:?}", load(Path::new(&std::env::var("EMBER_ICC").unwrap())));
    }
}
