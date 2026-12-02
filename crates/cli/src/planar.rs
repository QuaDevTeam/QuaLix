//! Interchange with tools accepting planar 10-bit G, B, R[, A] in LE u16.
use super::Result;
use qualix::{ClipInfo, Color};
use std::fs::File;
use std::io::{BufReader, Read, Write};

pub fn to_planar(packed: &[u8], planar: &mut [u8], alpha: bool) {
    let plane = packed.len() / 2;
    for (i, dest) in planar.chunks_exact_mut(plane).enumerate() {
        for (pair, p) in dest
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(packed.as_chunks::<4>().0.iter())
        {
            let w = u32::from_le_bytes(*p);
            let v = match i {
                0 => (w >> 10) & 1023,
                1 => (w >> 20) & 1023,
                2 => w & 1023,
                _ => {
                    debug_assert!(alpha);
                    (w >> 30) * 341
                }
            };
            pair.copy_from_slice(&(v as u16).to_le_bytes());
        }
    }
}

fn from_planar(planar: &[u8], packed: &mut [u8], alpha: bool) -> Result<()> {
    let n = packed.len() / 4;
    for (i, p) in packed.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let read = |channel: usize| -> Result<u32> {
            let offset = 2 * (channel * n + i);
            let sample = u16::from_le_bytes([planar[offset], planar[offset + 1]]) as u32;
            if sample > 1023 {
                return Err("planar sample exceeds ten bits".into());
            }
            Ok(sample)
        };
        let a = if alpha { (read(3)? + 170) / 341 } else { 3 };
        let value = read(2)? | (read(0)? << 10) | (read(1)? << 20) | (a << 30);
        p.copy_from_slice(&value.to_le_bytes());
    }
    Ok(())
}

pub fn convert(args: &[String]) -> Result<()> {
    let pack = args[0] == "pack10";
    let alpha = match args[5].as_str() {
        "gbrp10le" => false,
        "gbrap10le" => true,
        _ => return Err("expected gbrp10le or gbrap10le".into()),
    };
    let info = ClipInfo {
        width: args[3].parse()?,
        height: args[4].parse()?,
        frames: 1,
        fps_num: 1,
        fps_den: 1,
        color: Color::Pq10,
        drop_bits: 0,
        key_interval: 1,
    };
    let size = info.frame_bytes()?;
    let mut raw = vec![0; size];
    let mut planes = vec![0; size / 2 * if alpha { 4 } else { 3 }];
    let mut input = BufReader::new(File::open(&args[1])?);
    let input_len = if pack { planes.len() } else { raw.len() } as u64;
    let bytes = input.get_ref().metadata()?.len();
    if bytes == 0 || !bytes.is_multiple_of(input_len) {
        return Err("incomplete input frames".into());
    }
    super::write_new(&args[2], |out| {
        for _ in 0..bytes / input_len {
            if pack {
                input.read_exact(&mut planes)?;
                from_planar(&planes, &mut raw, alpha)?;
                out.write_all(&raw)?;
            } else {
                input.read_exact(&mut raw)?;
                to_planar(&raw, &mut planes, alpha);
                out.write_all(&planes)?;
            }
        }
        Ok(())
    })
}
