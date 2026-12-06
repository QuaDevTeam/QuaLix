//! Bounded-rate pictures. Grid anchors live on the existing output surface.
//! Expand between them after all predictors have read the previous picture.
use crate::{ClipInfo, Color, invalid};
use std::io::{self, BufRead, Read};

mod cosine;
mod regions;
#[cfg(feature = "encode")]
pub(crate) use regions::read_repairs;
#[cfg(feature = "encode")]
pub(crate) use regions::{RegionSearch, repairs};
#[cfg(feature = "encode")]
pub(crate) mod search;
pub(crate) use cosine::scratch_bytes;
#[cfg(feature = "encode")]
pub(crate) use cosine::CosineSearch;

pub(crate) const GRID: u8 = 5;
pub(crate) const SOLID: u8 = 6;
pub(crate) const KEEP_RGB: u8 = 7;
pub(crate) const COSINE: u8 = 8;
pub(crate) const REGIONS: u8 = 9;
pub(crate) const SHARED_KEY: u8 = 10;
const ALPHA_BLOCK: usize = 4096;
const RUN: usize = 32;
type Rgb = [u32; 3];

#[inline]
fn layout(color: Color) -> (u32, u32) {
    if color == Color::Srgb8 {
        (8, 255)
    } else {
        (10, 1023)
    }
}
#[inline]
fn rgb(pixel: &[u8; 4], bits: u32, mask: u32) -> Rgb {
    let word = u32::from_le_bytes(*pixel);
    [
        word & mask,
        (word >> bits) & mask,
        (word >> (2 * bits)) & mask,
    ]
}
#[inline]
fn put_rgb(p: &mut [u8; 4], bits: u32, v: Rgb) {
    let alpha = u32::from_le_bytes(*p) >> (3 * bits);
    *p = (v[0] | v[1] << bits | v[2] << (2 * bits) | alpha << (3 * bits)).to_le_bytes();
}
#[inline]
fn alpha(p: &[u8; 4], color: Color) -> u8 {
    if color == Color::Srgb8 {
        p[3]
    } else {
        p[3] >> 6
    }
}
#[inline]
fn set_alpha(p: &mut [u8; 4], color: Color, a: u8) {
    if color == Color::Srgb8 {
        p[3] = a;
    } else {
        p[3] = (p[3] & 63) | a << 6;
    }
}
fn byte(r: &mut impl Read) -> io::Result<u8> {
    let mut v = [0];
    r.read_exact(&mut v)?;
    Ok(v[0])
}
fn short(r: &mut impl Read) -> io::Result<usize> {
    let mut v = [0; 2];
    r.read_exact(&mut v)?;
    Ok(u16::from_le_bytes(v) as usize)
}

fn read_alpha(
    r: &mut impl Read,
    pixels: &mut [[u8; 4]],
    info: ClipInfo,
    key: bool,
) -> io::Result<()> {
    let color = info.color;
    let max = if color == Color::Srgb8 { 255 } else { 3 };
    match byte(r)? {
        0 if !key => (),
        1 => {
            let a = byte(r)?;
            if a > max {
                return Err(invalid("invalid constant alpha"));
            }
            for p in pixels {
                set_alpha(p, color, a);
            }
        }
        2 => {
            let mut coded = [0; ALPHA_BLOCK];
            let mut raw = [0; ALPHA_BLOCK];
            for block in pixels.chunks_mut(ALPHA_BLOCK) {
                let n = short(r)?;
                if n == 0 || n > block.len() {
                    return Err(invalid("invalid alpha block size"));
                }
                let out = &mut raw[..block.len()];
                if n == out.len() {
                    r.read_exact(out)?;
                } else {
                    r.read_exact(&mut coded[..n])?;
                    if lz4_flex::block::decompress_into(&coded[..n], out).ok() != Some(out.len()) {
                        return Err(invalid("invalid compressed alpha block"));
                    }
                }
                for (p, &a) in block.iter_mut().zip(out.iter()) {
                    if a > max {
                        return Err(invalid("invalid alpha sample"));
                    }
                    set_alpha(p, color, a);
                }
            }
        }
        mode @ (3 | 4) if mode == 3 || !key => {
            let count = crate::format::read_u32(r)? as usize;
            if count > pixels.len() {
                return Err(invalid("too many alpha spans"));
            }
            let width = info.width as usize;
            let inherit = |p: &mut [[u8; 4]], start: usize, end: usize| {
                if mode == 3 {
                    for i in start..end {
                        let a = if i < width {
                            max
                        } else {
                            alpha(&p[i - width], color)
                        };
                        set_alpha(&mut p[i], color, a);
                    }
                }
            };
            let mut pos = 0;
            for _ in 0..count {
                let gap = crate::format::read_u32(r)? as usize;
                let length = short(r)? + 1;
                if gap > pixels.len() - pos || length > pixels.len() - pos - gap {
                    return Err(invalid("alpha span exceeds picture"));
                }
                let a = byte(r)?;
                if a > max {
                    return Err(invalid("invalid alpha span value"));
                }
                inherit(pixels, pos, pos + gap);
                pos += gap;
                for p in &mut pixels[pos..pos + length] {
                    set_alpha(p, color, a);
                }
                pos += length;
            }
            inherit(pixels, pos, pixels.len());
        }
        _ => return Err(invalid("invalid alpha mode")),
    }
    Ok(())
}

pub(crate) fn decode(
    kind: u8,
    r: &mut io::Take<impl BufRead>,
    info: ClipInfo,
    surface: &mut [u8],
    key: bool,
    motion_scratch: &mut Vec<u8>,
) -> io::Result<()> {
    if !matches!(kind, GRID | SOLID | KEEP_RGB | COSINE | REGIONS) || (key && kind == KEEP_RGB) {
        return Err(invalid("invalid adaptive picture kind"));
    }
    let pixels = surface.as_chunks_mut::<4>().0;
    read_alpha(r, pixels, info, key)?;
    match kind {
        COSINE => cosine::decode(r, info, pixels, key, motion_scratch),
        REGIONS => regions::decode(r, info, pixels, motion_scratch),
        GRID => read_grid(r, info, pixels, key),
        SOLID => {
            let mut word = [0; 4];
            r.read_exact(&mut word)?;
            if alpha(&word, info.color) != 0 {
                return Err(invalid("reserved solid color bits"));
            }
            let (bits, mask) = layout(info.color);
            let v = rgb(&word, bits, mask);
            for p in pixels {
                put_rgb(p, bits, v);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[inline]
fn anchor(i: usize, count: usize, size: usize) -> usize {
    if count == 1 {
        0
    } else {
        (i * (size - 1) + (count - 1) / 2) / (count - 1)
    }
}
#[inline]
fn expand(v: u32, max: u32, levels: u32) -> u32 {
    (v * max + levels / 2) / levels
}
#[inline]
fn index(v: u32, max: u32, levels: u32) -> u32 {
    (v * levels + max / 2) / max
}

// Interpolate the interior of a horizontal or vertical segment. The endpoints
// survive in place. Weights are Q12 with one final rounding per channel.
#[inline]
fn between(pixels: &mut [[u8; 4]], start: usize, step: usize, len: usize, bits: u32, mask: u32) {
    if len <= 1 {
        return;
    }
    let a = rgb(&pixels[start], bits, mask);
    let b = rgb(&pixels[start + step * len], bits, mask);
    let slope =
        std::array::from_fn::<_, 3, _>(|c| ((b[c] as i32 - a[c] as i32) << 12) / len as i32);
    let mut sum = a.map(|v| (v as i32) * 4096 + 2048);
    for i in 1..len {
        for c in 0..3 {
            sum[c] += slope[c];
        }
        put_rgb(
            &mut pixels[start + i * step],
            bits,
            sum.map(|v| (v >> 12) as u32),
        );
    }
}

fn interpolate(p: &mut [[u8; 4]], w: usize, h: usize, gw: usize, gh: usize, bits: u32, mask: u32) {
    for j in 0..gh {
        let row = anchor(j, gh, h) * w;
        if gw == 1 {
            let v = rgb(&p[row], bits, mask);
            for pixel in &mut p[row + 1..row + w] {
                put_rgb(pixel, bits, v);
            }
        } else if gw < w {
            let mut left = 0;
            for i in 1..gw {
                let right = anchor(i, gw, w);
                between(p, row + left, 1, right - left, bits, mask);
                left = right;
            }
        }
    }
    if gh == 1 {
        for i in w..p.len() {
            let v = rgb(&p[i % w], bits, mask);
            put_rgb(&mut p[i], bits, v);
        }
    } else if gh < h {
        let mut top = 0;
        for j in 1..gh {
            let bottom = anchor(j, gh, h);
            let len = bottom - top;
            if len > 1 {
                // Row-major vertical interpolation for sequential cache access.
                let mut slopes = vec![[0i32; 3]; w];
                let mut sums = vec![[0i32; 3]; w];
                for x in 0..w {
                    let a = rgb(&p[top * w + x], bits, mask);
                    let b = rgb(&p[bottom * w + x], bits, mask);
                    slopes[x] = [
                        ((b[0] as i32 - a[0] as i32) << 12) / len as i32,
                        ((b[1] as i32 - a[1] as i32) << 12) / len as i32,
                        ((b[2] as i32 - a[2] as i32) << 12) / len as i32,
                    ];
                    sums[x] = [
                        (a[0] as i32) * 4096 + 2048,
                        (a[1] as i32) * 4096 + 2048,
                        (a[2] as i32) * 4096 + 2048,
                    ];
                }
                for y in top + 1..bottom {
                    let row = &mut p[y * w..(y + 1) * w];
                    for ((dst, sum), slope) in row.iter_mut().zip(&mut sums).zip(&slopes) {
                        sum[0] += slope[0];
                        sum[1] += slope[1];
                        sum[2] += slope[2];
                        put_rgb(
                            dst,
                            bits,
                            [(sum[0] >> 12) as u32, (sum[1] >> 12) as u32, (sum[2] >> 12) as u32],
                        );
                    }
                }
            }
            top = bottom;
        }
    }
}

fn read_grid(
    r: &mut impl Read,
    info: ClipInfo,
    pixels: &mut [[u8; 4]],
    key: bool,
) -> io::Result<()> {
    let (w, h) = (info.width as usize, info.height as usize);
    let (gw, gh, q) = (short(r)?, short(r)?, byte(r)?);
    if !(1..=w).contains(&gw) || !(1..=h).contains(&gh) || q > 4 {
        return Err(invalid("invalid adaptive grid"));
    }
    let (bits, mask) = layout(info.color);
    let precision = bits - u32::from(q);
    let levels = (1 << precision) - 1;
    for j in 0..gh {
        let row = anchor(j, gh, h) * w;
        let mut left = [0; 3];
        for start in (0..gw).step_by(RUN) {
            let n = RUN.min(gw - start);
            let field = short(r)?;
            let widths = [field & 15, (field >> 4) & 15, (field >> 8) & 15];
            let temporal = field & 4096 != 0;
            if field >> 13 != 0
                || (key && temporal)
                || widths.iter().any(|&v| v > precision as usize)
            {
                return Err(invalid("invalid grid residual widths"));
            }
            let count = n * widths.iter().sum::<usize>();
            let mut bytes = [0; RUN * 30 / 8];
            let coded = &mut bytes[..count.div_ceil(8)];
            r.read_exact(coded)?;
            let (mut acc, mut have, mut pos) = (0u32, 0usize, 0usize);
            for i in start..start + n {
                let dest = &mut pixels[row + anchor(i, gw, w)];
                let pred = if temporal {
                    rgb(dest, bits, mask).map(|v| index(v, mask, levels))
                } else {
                    left
                };
                for c in 0..3 {
                    while have < widths[c] {
                        acc |= u32::from(coded[pos]) << have;
                        have += 8;
                        pos += 1;
                    }
                    let z = acc & ((1 << widths[c]) - 1);
                    acc >>= widths[c];
                    have -= widths[c];
                    let delta = (z >> 1) as i32 ^ -((z & 1) as i32);
                    left[c] = pred[c].wrapping_add_signed(delta) & levels;
                }
                put_rgb(dest, bits, left.map(|v| expand(v, mask, levels)));
            }
            if acc != 0 {
                return Err(invalid("nonzero grid padding"));
            }
        }
    }
    interpolate(pixels, w, h, gw, gh, bits, mask);
    Ok(())
}
