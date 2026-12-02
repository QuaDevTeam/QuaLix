use super::Result;
use qualix::{ClipInfo, Color};
use std::io::Write;

fn hash(mut n: u32) -> u32 {
    n ^= n >> 16;
    n = n.wrapping_mul(0x7feb352d);
    n ^= n >> 15;
    n = n.wrapping_mul(0x846ca68b);
    n ^ (n >> 16)
}

// Full-range ten-bit source, including non-eight-bit values and alpha edges.
fn paint(v: [u32; 4], color: Color) -> [u8; 4] {
    if color == Color::Srgb8 {
        return v.map(|c| (c >> 2) as u8);
    }
    (v[0] | v[1] << 10 | v[2] << 20 | (v[3] >> 8) << 30).to_le_bytes()
}

pub fn write(out: &mut impl Write, info: ClipInfo, scene: &str) -> Result<()> {
    if !["ui", "pan", "particles", "cuts"].contains(&scene) {
        return Err("unknown synthetic scene".into());
    }
    let (w, h) = (info.width, info.height);
    let mut pixels = vec![0; info.frame_bytes()?];
    for n in 0..info.frames {
        let shift = if scene == "pan" {
            3 * n
        } else if scene == "cuts" {
            83 * (n / 7)
        } else {
            0
        };
        for y in 0..h {
            for x in 0..w {
                let sx = x + shift;
                let cell = hash((sx / 31).wrapping_add((y / 27) * 12347));
                let grain = hash(sx.wrapping_mul(7867).wrapping_add(y)) & 15;
                let mut c = [
                    cell.wrapping_add(sx & 255) & 1023,
                    ((y * 5 + grain) & 1023),
                    ((cell >> 22) + grain) & 1023,
                    1023,
                ];
                if scene == "particles" {
                    let k = hash((y * w + x).wrapping_add(n.wrapping_mul(2246822519)));
                    c = [k & 1023, (k >> 10) & 1023, (k >> 20) & 1023, 1023];
                } else if scene == "ui"
                    && x.abs_diff((n * 9) % w) < w / 25 + 1
                    && y.abs_diff(h / 2) < h / 15 + 1
                {
                    c = [1023, 709, 41, if x % 5 == 0 { 511 } else { 1023 }];
                }
                let pos = (y * w + x) as usize * 4;
                pixels[pos..pos + 4].copy_from_slice(&paint(c, info.color));
            }
        }
        out.write_all(&pixels)?;
    }
    Ok(())
}
