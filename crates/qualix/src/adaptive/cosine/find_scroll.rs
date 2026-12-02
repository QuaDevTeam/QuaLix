//! Search for a dominant translation on changed detail, then isolate a moving region.
use super::super::{layout, rgb};
use super::scroll::Scroll;
use crate::ClipInfo;

pub(super) fn find(source: &[u8], old: &[u8], info: ClipInfo) -> Option<Scroll> {
    let (w, h) = (info.width as usize, info.height as usize);
    if w < 16 || h < 16 {
        return None;
    }
    let (bits, mask) = layout(info.color);
    let value = |p: &[u8; 4]| {
        let [r, g, b] = rgb(p, bits, mask);
        ((r + 2 * g + b) >> (bits - 6)) as i32
    };
    let a = source.as_chunks::<4>().0;
    let b = old.as_chunks::<4>().0;
    let mut points = Vec::new();
    let stride = w.max(h).div_ceil(48).max(4);
    for y in (2..h - 2).step_by(stride) {
        for x in ((2 + (y / stride * 3) % (stride - 1))..w - 2).step_by(stride) {
            let at = y * w + x;
            let v = value(&a[at]);
            let err = (v - value(&b[at])).abs().min(80);
            if err >= 10 {
                points.push((x as i32, y as i32, v, err));
            }
        }
    }
    if points.len() < 10 {
        return None;
    }
    let step = points.len().div_ceil(320);
    let total: i32 = points.iter().step_by(step).map(|p| p.3).sum();
    let mut best = (total / 4, 0, 0);
    let score = |dx: i32, dy: i32| {
        let mut gain = 0;
        for &(x, y, v, err) in points.iter().step_by(step) {
            let (xx, yy) = (x + dx, y + dy);
            if (xx as usize) < w && (yy as usize) < h {
                gain += err - (v - value(&b[yy as usize * w + xx as usize])).abs().min(80);
            }
        }
        gain
    };
    let consider = |dx, dy, best: &mut (i32, i32, i32)| {
        let gain = score(dx, dy);
        if gain > best.0 {
            *best = (gain, dx, dy);
        }
    };
    for (ax, ay, limit) in [(0, 1, h), (1, 0, w)] {
        let range = (limit * 2 / 3).min(512) as i32;
        for d in -range..=range {
            if d != 0 {
                consider(d * ax, d * ay, &mut best);
            }
        }
    }
    // Coarse-to-fine 2D shifts capture camera pans that move on both axes.
    let rx = (w / 3).min(96) as i32;
    let ry = (h / 3).min(64) as i32;
    for dy in (-ry..=ry).step_by(8) {
        for dx in (-rx..=rx).step_by(8) {
            consider(dx, dy, &mut best);
        }
    }
    for delta in [4, 2, 1] {
        let (_, cx, cy) = best;
        for dy in [-delta, 0, delta] {
            for dx in [-delta, 0, delta] {
                if dx != 0 || dy != 0 {
                    consider(cx + dx, cy + dy, &mut best);
                }
            }
        }
    }
    let (_, dx, dy) = best;
    if dx == 0 && dy == 0 {
        return None;
    }
    let x0 = (-dx).max(0) as usize;
    let y0 = (-dy).max(0) as usize;
    let x1 = w - dx.max(0) as usize;
    let y1 = h - dy.max(0) as usize;
    let tile = stride.max(8);
    let cols = (x1 - x0).div_ceil(tile);
    let rows = (y1 - y0).div_ceil(tile);
    let mut gains = vec![0; cols * rows];
    for (j, y) in (y0..y1).step_by(tile).enumerate() {
        for (i, x) in (x0..x1).step_by(tile).enumerate() {
            let mut g = 0;
            for yy in (y..(y + tile).min(y1)).step_by((tile / 4).max(1)) {
                for xx in (x..(x + tile).min(x1)).step_by((tile / 4).max(1)) {
                    let at = yy * w + xx;
                    let v = value(&a[at]);
                    let dest = (yy as i32 + dy) as usize * w + (xx as i32 + dx) as usize;
                    g += (v - value(&b[at])).abs().min(80) - (v - value(&b[dest])).abs().min(80);
                }
            }
            gains[j * cols + i] = g;
        }
    }
    // Maximum-sum rectangle admits stationary toolbars and exposed areas on any edge.
    let mut rect = None;
    let mut high = 120;
    let mut sums = vec![0; cols];
    for top in 0..rows {
        sums.fill(0);
        for bottom in top..rows {
            let mut running = 0;
            let mut left = 0;
            for (right, acc) in sums.iter_mut().enumerate() {
                *acc += gains[bottom * cols + right];
                running += *acc;
                if running > high {
                    let x = x0 + left * tile;
                    let y = y0 + top * tile;
                    rect = Some(Scroll {
                        x,
                        y,
                        w: (x0 + (right + 1) * tile).min(x1) - x,
                        h: (y0 + (bottom + 1) * tile).min(y1) - y,
                        dx,
                        dy,
                    });
                    high = running;
                }
                if running < 0 {
                    running = 0;
                    left = right + 1;
                }
            }
        }
    }
    rect
}
