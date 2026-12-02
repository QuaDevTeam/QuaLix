use super::*;

/// Mode ranking and folded residuals for candidate spans.
#[derive(Default)]
pub(crate) struct Search {
    folded: Vec<[u16; 4]>,
    activity: Vec<u8>,
}

struct Frame<'a> {
    canvas: &'a [[u8; 4]],
    old: Option<&'a [[u8; 4]]>,
    width: usize,
}

fn differences<const HDR: bool, const QUANTIZED: bool>(
    f: &Frame,
    start: usize,
    i: usize,
    mode: u8,
    grid: Grid,
) -> [i32; 4] {
    let actual = channels::<HDR>(f.canvas[i]);
    let pred = prediction::<HDR>(
        mode & !COUPLE_GREEN,
        f.canvas,
        f.old,
        start,
        i,
        i % f.width,
        f.width,
    );
    let (actual, pred) = if QUANTIZED {
        (grid.indices(actual), grid.indices(pred))
    } else {
        (actual, pred)
    };
    std::array::from_fn(|j| actual[j] - pred[j])
}

fn fold(mut d: [i32; 4], mode: u8, grid: Grid) -> [u16; 4] {
    if mode & COUPLE_GREEN != 0 {
        d[0] -= d[1];
        d[2] -= d[1];
    }
    std::array::from_fn(|j| {
        let half = 1 << (grid.widths[j] - 1);
        let signed = ((d[j] + half) & (2 * half - 1)) - half;
        ((signed << 1) ^ (signed >> 31)) as u16
    })
}

fn rank<const HDR: bool, const QUANTIZED: bool>(
    f: &Frame,
    span: Range<usize>,
    grid: Grid,
) -> ([(u32, u8); 8], usize) {
    let mut modes = [(u32::MAX, 0u8); 8];
    let mut used = 0;
    let step = (span.len() / 64).max(1);
    for predictor in [LEFT, PLANE, TIME, TIME_GRADIENT] {
        let mut candidates = [(0, predictor), (0, predictor | COUPLE_GREEN)];
        for i in span.clone().step_by(step) {
            let d = differences::<HDR, QUANTIZED>(f, span.start, i, predictor, grid);
            for (score, mode) in &mut candidates {
                *score += fold(d, *mode, grid)
                    .into_iter()
                    .map(|z| u16::BITS - z.leading_zeros())
                    .sum::<u32>();
            }
        }
        modes[used..used + 2].copy_from_slice(&candidates);
        used += 2;
    }
    modes[..used].sort_unstable();
    (modes, used)
}

use std::ops::Range;

impl Search {
    /// Predictor modes ordered by an estimate of their coded size.
    pub(crate) fn ranked(
        &self,
        frame: &[u8],
        reference: Option<&[u8]>,
        start: usize,
        count: usize,
        info: crate::ClipInfo,
    ) -> ([(u32, u8); 8], usize) {
        let f = Frame {
            canvas: frame.as_chunks::<4>().0,
            old: reference.map(|v| v.as_chunks::<4>().0),
            width: info.width as usize,
        };
        let span = start..start + count;
        let q = info.drop_bits;
        match (info.color == Color::Srgb8, q == 0) {
            (true, true) => rank::<false, false>(&f, span, Grid::new::<false>(0)),
            (false, true) => rank::<true, false>(&f, span, Grid::new::<true>(0)),
            (true, false) => rank::<false, true>(&f, span, Grid::new::<false>(q)),
            (false, false) => rank::<true, true>(&f, span, Grid::new::<true>(q)),
        }
    }

    /// Folded residuals of pixels `start..start + count` for one mode, and
    /// each pixel's neighbourhood activity level.
    pub(crate) fn residuals(
        &mut self,
        frame: &[u8],
        reference: Option<&[u8]>,
        start: usize,
        count: usize,
        info: crate::ClipInfo,
        mode: u8,
    ) -> (&[[u16; 4]], &[u8]) {
        fn fill<const HDR: bool, const QUANTIZED: bool>(
            out: &mut Vec<[u16; 4]>,
            levels: &mut Vec<u8>,
            f: &Frame,
            span: Range<usize>,
            mode: u8,
            grid: Grid,
        ) {
            out.clear();
            levels.clear();
            let start = span.start;
            for i in span {
                let d = differences::<HDR, QUANTIZED>(f, start, i, mode, grid);
                out.push(fold(d, mode, grid));
                levels.push(activity::<HDR>(f.canvas, i, i % f.width, f.width));
            }
        }
        let f = Frame {
            canvas: frame.as_chunks::<4>().0,
            old: reference.map(|v| v.as_chunks::<4>().0),
            width: info.width as usize,
        };
        let span = start..start + count;
        let (out, levels, q) = (&mut self.folded, &mut self.activity, info.drop_bits);
        match (info.color == Color::Srgb8, q == 0) {
            (true, true) => {
                fill::<false, false>(out, levels, &f, span, mode, Grid::new::<false>(0))
            }
            (false, true) => fill::<true, false>(out, levels, &f, span, mode, Grid::new::<true>(0)),
            (true, false) => {
                fill::<false, true>(out, levels, &f, span, mode, Grid::new::<false>(q))
            }
            (false, false) => fill::<true, true>(out, levels, &f, span, mode, Grid::new::<true>(q)),
        }
        (&self.folded, &self.activity)
    }
}
