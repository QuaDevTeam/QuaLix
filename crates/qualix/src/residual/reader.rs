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
    dispatch_reconstruct(hdr, drop_bits == 0, span, samples, canvas)
}

/// Opcode 8 over a tile band using immutable frame-level entropy tables.
/// Inline `HAS_TABLES` is rejected so tile threads stay completely race-free.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_shared(
    src: &[u8],
    canvas: &mut [u8],
    start: usize,
    count: usize,
    width: usize,
    color: Color,
    key: bool,
    drop_bits: u8,
    tables: &Decoding,
) -> io::Result<()> {
    let (&flags, data) = src
        .split_first()
        .ok_or_else(|| invalid("short residual header"))?;
    if flags & HAS_TABLES != 0 {
        return Err(invalid("inline entropy tables forbidden in tiled packet"));
    }
    if !tables.ready() {
        return Err(invalid("residual span without codes"));
    }
    let bits = Bits::new(data);
    let hdr = color != Color::Srgb8;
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
    dispatch_reconstruct(hdr, drop_bits == 0, span, samples, canvas)
}

fn dispatch_reconstruct(
    hdr: bool,
    lossless: bool,
    span: Span,
    samples: Stream,
    canvas: &mut [u8],
) -> io::Result<()> {
    match (hdr, lossless) {
        (false, true) => reconstruct_srgb8_lossless(span, samples, canvas),
        (true, true) => reconstruct::<true, false>(span, samples, canvas),
        (false, false) => reconstruct::<false, true>(span, samples, canvas),
        (true, false) => reconstruct::<true, true>(span, samples, canvas),
    }
}

/// Fast-path specialization for lossless sRGB8: hoists mode, green-coupling,
/// and activity context flags out of the per-pixel loop.
fn reconstruct_srgb8_lossless(
    span: Span,
    samples: Stream,
    canvas: &mut [u8],
) -> io::Result<()> {
    let mode = span.flags & !COUPLE_GREEN;
    let couple = span.flags & COUPLE_GREEN != 0;
    let contexts = samples.uses_activity();
    if mode >= TIME && !span.key {
        match (mode == TIME_GRADIENT, couple, contexts) {
            (false, false, false) => {
                reconstruct_srgb8_time::<false, false, false>(span, samples, canvas)
            }
            (false, true, false) => {
                reconstruct_srgb8_time::<false, true, false>(span, samples, canvas)
            }
            (false, false, true) => {
                reconstruct_srgb8_time::<false, false, true>(span, samples, canvas)
            }
            (false, true, true) => {
                reconstruct_srgb8_time::<false, true, true>(span, samples, canvas)
            }
            (true, false, false) => {
                reconstruct_srgb8_time::<true, false, false>(span, samples, canvas)
            }
            (true, true, false) => {
                reconstruct_srgb8_time::<true, true, false>(span, samples, canvas)
            }
            (true, false, true) => {
                reconstruct_srgb8_time::<true, false, true>(span, samples, canvas)
            }
            (true, true, true) => {
                reconstruct_srgb8_time::<true, true, true>(span, samples, canvas)
            }
        }
    } else {
        match (mode, couple, contexts) {
            (LEFT, false, false) => {
                reconstruct_srgb8_spatial::<LEFT, false, false>(span, samples, canvas)
            }
            (LEFT, true, false) => {
                reconstruct_srgb8_spatial::<LEFT, true, false>(span, samples, canvas)
            }
            (LEFT, false, true) => {
                reconstruct_srgb8_spatial::<LEFT, false, true>(span, samples, canvas)
            }
            (LEFT, true, true) => {
                reconstruct_srgb8_spatial::<LEFT, true, true>(span, samples, canvas)
            }
            (PLANE, false, false) => {
                reconstruct_srgb8_spatial::<PLANE, false, false>(span, samples, canvas)
            }
            (PLANE, true, false) => {
                reconstruct_srgb8_spatial::<PLANE, true, false>(span, samples, canvas)
            }
            (PLANE, false, true) => {
                reconstruct_srgb8_spatial::<PLANE, false, true>(span, samples, canvas)
            }
            (PLANE, true, true) => {
                reconstruct_srgb8_spatial::<PLANE, true, true>(span, samples, canvas)
            }
            (UP, false, false) => {
                reconstruct_srgb8_spatial::<UP, false, false>(span, samples, canvas)
            }
            (UP, true, false) => {
                reconstruct_srgb8_spatial::<UP, true, false>(span, samples, canvas)
            }
            (UP, false, true) => {
                reconstruct_srgb8_spatial::<UP, false, true>(span, samples, canvas)
            }
            (UP, true, true) => reconstruct_srgb8_spatial::<UP, true, true>(span, samples, canvas),
            (_, false, false) => {
                reconstruct_srgb8_spatial::<AVERAGE, false, false>(span, samples, canvas)
            }
            (_, true, false) => {
                reconstruct_srgb8_spatial::<AVERAGE, true, false>(span, samples, canvas)
            }
            (_, false, true) => {
                reconstruct_srgb8_spatial::<AVERAGE, false, true>(span, samples, canvas)
            }
            (_, true, true) => {
                reconstruct_srgb8_spatial::<AVERAGE, true, true>(span, samples, canvas)
            }
        }
    }
}

#[inline(always)]
fn apply_srgb8<const COUPLE: bool>(pred: [i32; 4], z: [u16; 4]) -> ([u8; 4], [i32; 4]) {
    let mut d0 = i32::from(z[0] >> 1) ^ -i32::from(z[0] & 1);
    let d1 = i32::from(z[1] >> 1) ^ -i32::from(z[1] & 1);
    let mut d2 = i32::from(z[2] >> 1) ^ -i32::from(z[2] & 1);
    let d3 = i32::from(z[3] >> 1) ^ -i32::from(z[3] & 1);
    if COUPLE {
        d0 += d1;
        d2 += d1;
    }
    let px = [
        (pred[0] + d0) as u8,
        (pred[1] + d1) as u8,
        (pred[2] + d2) as u8,
        (pred[3] + d3) as u8,
    ];
    let ch = [
        i32::from(px[0]),
        i32::from(px[1]),
        i32::from(px[2]),
        i32::from(px[3]),
    ];
    (px, ch)
}

fn reconstruct_srgb8_spatial<const MODE: u8, const COUPLE: bool, const CONTEXTS: bool>(
    span: Span,
    mut samples: Stream,
    canvas: &mut [u8],
) -> io::Result<()> {
    let p = canvas.as_chunks_mut::<4>().0;
    let (w, start) = (span.width, span.start);
    let end = start + span.count;
    let mut x = start % w;
    let mut left = if x > 0 {
        channels::<false>(p[start - 1])
    } else {
        [0; 4]
    };
    let mut corner = if x > 0 && start >= w {
        channels::<false>(p[start - w - 1])
    } else {
        [0; 4]
    };
    let mut i = start;
    // Fast row-chunked loop: handle top row (i < w) separately, then interior rows without `i >= w` checks.
    while i < end && i < w {
        let pred = if x > 0 { left } else { [0, 0, 0, 255] };
        let z = samples.pixel(0)?;
        let (px, ch) = apply_srgb8::<COUPLE>(pred, z);
        p[i] = px;
        left = ch;
        i += 1;
        x += 1;
        if x == w {
            x = 0;
        }
    }
    while i < end {
        if x == 0 {
            let up = channels::<false>(p[i - w]);
            let z = samples.pixel(0)?;
            let (px, ch) = apply_srgb8::<COUPLE>(up, z);
            p[i] = px;
            left = ch;
            corner = up;
            i += 1;
            x = if w == 1 { 0 } else { 1 };
            continue;
        }
        // Interior run on this row: x >= 1 and i >= w guaranteed!
        let run_end = end.min(i + (w - x));
        while i < run_end {
            let up = channels::<false>(p[i - w]);
            let pred = match MODE {
                LEFT => left,
                UP => up,
                AVERAGE => [
                    (left[0] + up[0]) >> 1,
                    (left[1] + up[1]) >> 1,
                    (left[2] + up[2]) >> 1,
                    (left[3] + up[3]) >> 1,
                ],
                _ => [
                    (left[0] + up[0] - corner[0]).clamp(left[0].min(up[0]), left[0].max(up[0])),
                    (left[1] + up[1] - corner[1]).clamp(left[1].min(up[1]), left[1].max(up[1])),
                    (left[2] + up[2] - corner[2]).clamp(left[2].min(up[2]), left[2].max(up[2])),
                    (left[3] + up[3] - corner[3]).clamp(left[3].min(up[3]), left[3].max(up[3])),
                ],
            };
            let level = if CONTEXTS {
                activity_of::<false>(left, up, corner)
            } else {
                0
            };
            let z = samples.pixel(level)?;
            let (px, ch) = apply_srgb8::<COUPLE>(pred, z);
            p[i] = px;
            left = ch;
            corner = up;
            i += 1;
        }
        x = i % w;
    }
    if !samples.finished() {
        return Err(invalid("extra residual bits"));
    }
    Ok(())
}

fn reconstruct_srgb8_time<const GRAD: bool, const COUPLE: bool, const CONTEXTS: bool>(
    span: Span,
    mut samples: Stream,
    canvas: &mut [u8],
) -> io::Result<()> {
    let p = canvas.as_chunks_mut::<4>().0;
    let (w, start) = (span.width, span.start);
    let end = start + span.count;
    let mut x = start % w;
    let mut left = if x > 0 {
        channels::<false>(p[start - 1])
    } else {
        [0; 4]
    };
    let mut corner = if x > 0 && start >= w {
        channels::<false>(p[start - w - 1])
    } else {
        [0; 4]
    };
    let mut old_left = [0; 4];
    for i in start..end {
        let has_up = i >= w;
        let up = if CONTEXTS && has_up {
            channels::<false>(p[i - w])
        } else {
            [0; 4]
        };
        let old = channels::<false>(p[i]);
        let pred = if GRAD && i > start && x > 0 {
            temporal_gradient::<false>(old, left, old_left)
        } else {
            old
        };
        old_left = old;
        let level = if CONTEXTS && x > 0 && has_up {
            activity_of::<false>(left, up, corner)
        } else {
            0
        };
        let z = samples.pixel(level)?;
        let (px, ch) = apply_srgb8::<COUPLE>(pred, z);
        p[i] = px;
        left = ch;
        if CONTEXTS {
            corner = up;
        }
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
