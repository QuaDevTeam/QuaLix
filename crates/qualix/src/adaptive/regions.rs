//! Piecewise planar color for pictures with long, axis-aligned edges. Each
//! channel can place discontinuities independently. Alpha is already decoded.
use super::{byte, layout, short};
use crate::{ClipInfo, invalid};
use std::io::{self, Read};

pub(super) fn decode(
    r: &mut impl Read,
    info: ClipInfo,
    p: &mut [[u8; 4]],
    scratch: &mut Vec<u8>,
) -> io::Result<()> {
    let (bits, mask) = layout(info.color);
    let (w, h) = (info.width as usize, info.height as usize);
    for c in 0..3 {
        let header = byte(r)?;
        let q = u32::from(header & 127);
        let mixed = header >> 7;
        let dx = short(r)? as i16 as i32;
        let dy = short(r)? as i16 as i32;
        let nx = short(r)?;
        if q >= bits
            || (mixed != 0 && dx == 0 && dy == 0)
            || dx.abs() > mask as i32
            || dy.abs() > mask as i32
            || nx == 0
            || nx > w
        {
            return Err(invalid("invalid region plane"));
        }
        let len = 2 * (nx - 1);
        if scratch.len() < len {
            scratch
                .try_reserve_exact(len - scratch.len())
                .map_err(io::Error::other)?;
            scratch.resize(len, 0);
        }
        r.read_exact(&mut scratch[..len])?;
        let end = |i: usize| {
            if i == nx - 1 {
                w
            } else {
                u16::from_le_bytes([scratch[2 * i], scratch[2 * i + 1]]) as usize
            }
        };
        let mut last = 0;
        for i in 0..nx {
            let x = end(i);
            if x <= last || x > w {
                return Err(invalid("invalid region columns"));
            }
            last = x;
        }
        let channel = bits * c;
        let mut y = 0;
        while y < h {
            let bottom = short(r)?;
            if bottom <= y || bottom > h {
                return Err(invalid("invalid region band"));
            }
            let width = bits - q + u32::from(mixed);
            let (mut acc, mut have, mut x) = (0u32, 0u32, 0usize);
            for i in 0..nx {
                while have < width {
                    acc |= u32::from(byte(r)?) << have;
                    have += 8;
                }
                let base = ((acc & ((1 << (bits - q)) - 1)) << q) as i32;
                let flat = mixed != 0 && acc & (1 << (bits - q)) != 0;
                let (dx, dy) = if flat { (0, 0) } else { (dx, dy) };
                have -= width;
                acc >>= width;
                let right = end(i);
                for j in y..bottom {
                    let mut v = base + j as i32 * dy + x as i32 * dx;
                    for dst in &mut p[j * w + x..j * w + right] {
                        let code = v as u32 & mask;
                        v += dx;
                        if bits == 8 {
                            dst[c as usize] = code as u8;
                        } else {
                            *dst = ((u32::from_le_bytes(*dst) & !(mask << channel))
                                | (code << channel))
                                .to_le_bytes();
                        }
                    }
                }
                x = right;
            }
            if acc != 0 {
                return Err(invalid("nonzero region padding"));
            }
            y = bottom;
        }
    }
    read_repairs(r, info, p)
}

const MASK_BYTES: usize = 4096;
pub(crate) fn read_repairs(r: &mut impl Read, info: ClipInfo, p: &mut [[u8; 4]]) -> io::Result<()> {
    let channels = byte(r)?;
    if channels > 7 {
        return Err(invalid("invalid region correction channels"));
    }
    let (bits, max) = layout(info.color);
    let mut coded = [0; MASK_BYTES];
    let mut mask = [0; MASK_BYTES];
    for c in 0..3 {
        if channels & (1 << c) == 0 {
            continue;
        }
        for pixels in p.chunks_mut(MASK_BYTES * 8) {
            let n = short(r)?;
            let bytes = pixels.len().div_ceil(8);
            if n == 0 {
                continue;
            }
            if n > bytes {
                return Err(invalid("invalid correction mask size"));
            }
            if n == bytes {
                r.read_exact(&mut mask[..bytes])?;
            } else {
                r.read_exact(&mut coded[..n])?;
                if lz4_flex::block::decompress_into(&coded[..n], &mut mask[..bytes]).ok()
                    != Some(bytes)
                {
                    return Err(invalid("invalid correction mask block"));
                }
            }
            let tail = pixels.len() % 8;
            if tail != 0 && mask[bytes - 1] >> tail != 0 {
                return Err(invalid("invalid correction mask tail"));
            }
            for (group, &marks) in pixels.chunks_mut(8).zip(&mask) {
                let mut remaining = marks;
                while remaining != 0 {
                    let pixel = &mut group[remaining.trailing_zeros() as usize];
                    let word = u32::from_le_bytes(*pixel);
                    let shift = c * bits;
                    let v = if (word >> shift) & max <= max / 2 {
                        max
                    } else {
                        0
                    };
                    *pixel = ((word & !(max << shift)) | (v << shift)).to_le_bytes();
                    remaining &= remaining - 1;
                }
            }
        }
    }
    Ok(())
}

#[cfg(feature = "encode")]
mod encoder;
#[cfg(feature = "encode")]
pub(crate) use encoder::{RegionSearch, repairs};
