#![cfg(feature = "encode")]

use qualix::{ClipInfo, Color, DEFAULT_BUDGET, Decoder, Encoder};
use std::io::{BufReader, Cursor};

fn info(w: u32, h: u32, n: u32, color: Color) -> ClipInfo {
    ClipInfo {
        width: w,
        height: h,
        frames: n,
        color,
        fps_num: 120_000,
        fps_den: 1001,
        key_interval: 4,
        drop_bits: 0,
    }
}
fn encode(h: ClipInfo, frames: &[Vec<u8>]) -> Vec<u8> {
    let mut enc = Encoder::new(Vec::new(), h).unwrap();
    for p in frames {
        enc.write_frame(p).unwrap();
    }
    enc.finish().unwrap()
}
fn clip(h: ClipInfo) -> Vec<Vec<u8>> {
    (0..h.frames)
        .map(|n| {
            let mut out = Vec::new();
            for y in 0..h.height {
                for x in 0..h.width {
                    let pos = (x + n / 2 * 3, y + n / 3);
                    let v = pos.0.wrapping_mul(0x1234567) ^ pos.1.wrapping_mul(0x9abcdef);
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            out
        })
        .collect()
}

#[path = "conformance/decoder.rs"]
mod decoder;
#[path = "conformance/encoding.rs"]
mod encoding;
#[path = "conformance/shared_keys.rs"]
mod shared_keys;
