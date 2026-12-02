//! Native RGB/A sample residuals, predicted from the picture being rebuilt.
use crate::{Color, invalid};
use std::io;

const LEFT: u8 = 0;
const PLANE: u8 = 1;
const UP: u8 = 2;
const AVERAGE: u8 = 3;
const TIME: u8 = 2;
const TIME_GRADIENT: u8 = 3;
const COUPLE_GREEN: u8 = 4;

fn widths<const HDR: bool>() -> [u8; 4] {
    if HDR { [10, 10, 10, 2] } else { [8; 4] }
}

// Quantized RGB has one extra endpoint because the upper step is clamped to white.
// Keeping its index distinct preserves white, near-white and alpha exactly.
#[derive(Clone, Copy)]
struct Grid {
    drop: u8,
    widths: [u8; 4],
    max_rgb: i32,
}
impl Grid {
    fn new<const HDR: bool>(drop: u8) -> Self {
        let mut widths = widths::<HDR>();
        let max_rgb = (1 << widths[0]) - 1;
        for w in &mut widths[..3] {
            *w -= drop.saturating_sub(1);
        }
        Self {
            drop,
            widths,
            max_rgb,
        }
    }
    fn indices(self, mut v: [i32; 4]) -> [i32; 4] {
        let bias = (1 << self.drop) - 1;
        for c in &mut v[..3] {
            *c = (*c + bias) >> self.drop;
        }
        v
    }
    fn expand(self, mut indices: [i32; 4]) -> io::Result<[i32; 4]> {
        let mask = (1 << self.widths[0]) - 1;
        let endpoint = (self.max_rgb >> self.drop) + 1;
        for c in &mut indices[..3] {
            let index = *c & mask;
            if index > endpoint {
                return Err(invalid("residual outside quantization grid"));
            }
            *c = (index << self.drop).min(self.max_rgb);
        }
        Ok(indices)
    }
}

fn channels<const HDR: bool>(p: [u8; 4]) -> [i32; 4] {
    if HDR {
        let v = u32::from_le_bytes(p);
        [
            (v & 1023) as i32,
            ((v >> 10) & 1023) as i32,
            ((v >> 20) & 1023) as i32,
            (v >> 30) as i32,
        ]
    } else {
        p.map(i32::from)
    }
}

fn packed<const HDR: bool>(v: [i32; 4]) -> [u8; 4] {
    if HDR {
        ((v[0] as u32 & 1023)
            | ((v[1] as u32 & 1023) << 10)
            | ((v[2] as u32 & 1023) << 20)
            | ((v[3] as u32) << 30))
            .to_le_bytes()
    } else {
        v.map(|x| x as u8)
    }
}

/// Carry the change of the left pixel into the current reference sample.
#[inline(always)]
fn temporal_gradient<const HDR: bool>(
    old: [i32; 4],
    left: [i32; 4],
    old_left: [i32; 4],
) -> [i32; 4] {
    let max = if HDR { [1023, 1023, 1023, 3] } else { [255; 4] };
    std::array::from_fn(|j| (old[j] + left[j] - old_left[j]).clamp(0, max[j]))
}

/// Predict pixel `i` of the canvas from its left and upper neighbours, which
/// are final for this frame when a span reaches `i`, or from the temporal
/// reference `old`. `x` is the column of `i`.
#[inline(always)]
#[cfg(feature = "encode")]
fn prediction<const HDR: bool>(
    mode: u8,
    canvas: &[[u8; 4]],
    reference: Option<&[[u8; 4]]>,
    start: usize,
    i: usize,
    x: usize,
    width: usize,
) -> [i32; 4] {
    if mode >= TIME
        && let Some(reference) = reference
    {
        let old = channels::<HDR>(reference[i]);
        return if mode == TIME_GRADIENT && i > start && x > 0 {
            temporal_gradient::<HDR>(
                old,
                channels::<HDR>(canvas[i - 1]),
                channels::<HDR>(reference[i - 1]),
            )
        } else {
            old
        };
    }
    match (x > 0, i >= width) {
        (false, false) => [0, 0, 0, if HDR { 3 } else { 255 }],
        (true, false) => channels::<HDR>(canvas[i - 1]),
        (false, true) => channels::<HDR>(canvas[i - width]),
        (true, true) => {
            let left = channels::<HDR>(canvas[i - 1]);
            if mode == LEFT {
                return left;
            }
            let up = channels::<HDR>(canvas[i - width]);
            match mode {
                PLANE => {
                    let corner = channels::<HDR>(canvas[i - width - 1]);
                    std::array::from_fn(|j| {
                        (left[j] + up[j] - corner[j]).clamp(left[j].min(up[j]), left[j].max(up[j]))
                    })
                }
                UP => up,
                AVERAGE => std::array::from_fn(|j| (left[j] + up[j]) >> 1),
                _ => unreachable!(),
            }
        }
    }
}

/// Texture level of the decoded neighbourhood of pixel `i`, 0 to 3: the sum
/// over R, G and B of |left − corner| + |up − corner|, in 8-bit units.
#[inline(always)]
#[cfg(feature = "encode")]
fn activity<const HDR: bool>(canvas: &[[u8; 4]], i: usize, x: usize, width: usize) -> u8 {
    if x == 0 || i < width {
        return 0;
    }
    let left = channels::<HDR>(canvas[i - 1]);
    let up = channels::<HDR>(canvas[i - width]);
    let corner = channels::<HDR>(canvas[i - width - 1]);
    activity_of::<HDR>(left, up, corner)
}

#[inline(always)]
fn activity_of<const HDR: bool>(left: [i32; 4], up: [i32; 4], corner: [i32; 4]) -> u8 {
    let mut a = 0;
    for j in 0..3 {
        a += (left[j] - corner[j]).unsigned_abs() + (up[j] - corner[j]).unsigned_abs();
    }
    if HDR {
        a >>= 2;
    }
    u8::from(a > ACTIVITY[0]) + u8::from(a > ACTIVITY[1]) + u8::from(a > ACTIVITY[2])
}

/// Upper bounds of the lower activity levels.
const ACTIVITY: [u32; 3] = [0, 6, 30];

/// Coded channel widths of a clip.
#[cfg(feature = "encode")]
pub(crate) fn coded_widths(info: crate::ClipInfo) -> [u8; 4] {
    if info.color == Color::Srgb8 {
        Grid::new::<false>(info.drop_bits).widths
    } else {
        Grid::new::<true>(info.drop_bits).widths
    }
}

mod reader;
pub(crate) use reader::decode;
#[cfg(feature = "encode")]
mod encoder;
#[cfg(feature = "encode")]
pub(crate) use encoder::Search;
#[cfg(test)]
mod tests;
