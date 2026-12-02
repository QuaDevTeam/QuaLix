use super::*;
use crate::entropy::{Bits, Decoding, HAS_TABLES, Stream};

/// Opcode 8 over canvas pixels `start..start + count`. A flagged table set
/// replaces the codes held for this group.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode(
    src: &[u8],
    canvas: &mut [u8],
    start: usize,
    count: usize,
    width: usize,
    color: Color,
    key: bool,
    drop_bits: u8,
    tables: &mut Decoding,
) -> io::Result<()> {
    let (&flags, data) = src
        .split_first()
        .ok_or_else(|| invalid("short residual header"))?;
    let mut bits = Bits::new(data);
    let hdr = color != Color::Srgb8;
    let widths = if hdr {
        Grid::new::<true>(drop_bits).widths
    } else {
        Grid::new::<false>(drop_bits).widths
    };
    if flags & HAS_TABLES != 0 {
        tables.read(&mut bits, widths)?;
    } else if !tables.ready() {
        return Err(invalid("residual span without codes"));
    }
    let zero = std::array::from_fn(|c| flags >> (4 + c) & 1 != 0);
    let samples = Stream::new(bits, tables, zero);
    let span = Span {
        flags: flags & 7,
        start,
        count,
        width,
        key,
        drop_bits,
    };
    match (hdr, drop_bits == 0) {
        (false, true) => reconstruct::<false, false>(span, samples, canvas),
        (true, true) => reconstruct::<true, false>(span, samples, canvas),
        (false, false) => reconstruct::<false, true>(span, samples, canvas),
        (true, false) => reconstruct::<true, true>(span, samples, canvas),
    }
}

#[derive(Clone, Copy)]
struct Span {
    flags: u8,
    start: usize,
    count: usize,
    width: usize,
    key: bool,
    drop_bits: u8,
}

/// Same predictions as `prediction`, with the left, upper and upper-left
/// neighbours carried in registers: each pixel loads only its upper one.
fn reconstruct<const HDR: bool, const QUANTIZED: bool>(
    span: Span,
    mut samples: Stream,
    canvas: &mut [u8],
) -> io::Result<()> {
    let mode = span.flags & !COUPLE_GREEN;
    let grid = Grid::new::<HDR>(span.drop_bits);
    let p = canvas.as_chunks_mut::<4>().0;
    let (w, start) = (span.width, span.start);
    let contexts = samples.uses_activity();
    let mut x = start % w;
    let mut left = if x > 0 {
        channels::<HDR>(p[start - 1])
    } else {
        [0; 4]
    };
    let mut corner = if x > 0 && start >= w {
        channels::<HDR>(p[start - w - 1])
    } else {
        [0; 4]
    };
    let mut old_left = [0; 4];
    for i in start..start + span.count {
        let has_up = i >= w;
        let up = if has_up {
            channels::<HDR>(p[i - w])
        } else {
            [0; 4]
        };
        let pred = if mode >= TIME && !span.key {
            let old = channels::<HDR>(p[i]);
            let pred = if mode == TIME_GRADIENT && i > start && x > 0 {
                temporal_gradient::<HDR>(old, left, old_left)
            } else {
                old
            };
            old_left = old;
            pred
        } else {
            match (x > 0, has_up) {
                (false, false) => [0, 0, 0, if HDR { 3 } else { 255 }],
                (true, false) => left,
                (false, true) => up,
                (true, true) => match mode {
                    LEFT => left,
                    PLANE => std::array::from_fn(|j| {
                        (left[j] + up[j] - corner[j]).clamp(left[j].min(up[j]), left[j].max(up[j]))
                    }),
                    UP => up,
                    AVERAGE => std::array::from_fn(|j| (left[j] + up[j]) >> 1),
                    _ => unreachable!(),
                },
            }
        };
        let pred = if QUANTIZED { grid.indices(pred) } else { pred };
        let level = if contexts && x > 0 && has_up {
            activity_of::<HDR>(left, up, corner)
        } else {
            0
        };
        let z = samples.pixel(level)?;
        let mut d: [i32; 4] = z.map(|v| i32::from(v >> 1) ^ -i32::from(v & 1));
        if span.flags & COUPLE_GREEN != 0 {
            d[0] += d[1];
            d[2] += d[1];
        }
        let sum = std::array::from_fn(|j| pred[j] + d[j]);
        let pixel = packed::<HDR>(if QUANTIZED { grid.expand(sum)? } else { sum });
        p[i] = pixel;
        left = channels::<HDR>(pixel);
        corner = up;
        x += 1;
        if x == w {
            x = 0;
        }
    }
    if !samples.finished() {
        return Err(invalid("extra residual bits"));
    }
    Ok(())
}
