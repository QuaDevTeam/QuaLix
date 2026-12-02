use crate::ClipInfo;

/// Sample just the overlap. The exposed border has no matching requirement.
pub(super) fn mostly_matches(
    current: &[u8],
    reference: &[u8],
    info: ClipInfo,
    dx: i32,
    dy: i32,
) -> bool {
    let (w, h) = (info.width as usize, info.height as usize);
    let (ax, ay) = (dx.unsigned_abs() as usize, dy.unsigned_abs() as usize);
    if ax >= w || ay >= h {
        return false;
    }
    let (cols, rows) = (w - ax, h - ay);
    let from = (-dy).max(0) as usize * w + (-dx).max(0) as usize;
    let to = dy.max(0) as usize * w + dx.max(0) as usize;
    let (pixels, old) = (current.as_chunks::<4>().0, reference.as_chunks::<4>().0);
    let count = rows * cols;
    let step = (count / 256).max(1);
    let matches = (0..count)
        .step_by(step)
        .filter(|i| {
            let p = i / cols * w + i % cols;
            pixels[to + p] == old[from + p]
        })
        .count();
    matches * 4 >= count.div_ceil(step) * 3
}

pub(super) fn choose_pan(current: &[u8], previous: &[u8], info: ClipInfo) -> (i32, i32) {
    let (w, h) = (info.width as usize, info.height as usize);
    let rx = 12.min((w - 1) / 4) as i32;
    let ry = 12.min((h - 1) / 4) as i32;
    let mut probes = [0usize; 192];
    for (i, p) in probes.iter_mut().enumerate() {
        let x = rx as usize + (w - 2 * rx as usize) * (2 * (i % 16) + 1) / 32;
        let y = ry as usize + (h - 2 * ry as usize) * (2 * (i / 16) + 1) / 24;
        *p = (y * w + x) * 4;
    }
    let score = |dx: i32, dy: i32| {
        let delta = (dy * w as i32 + dx) * 4;
        probes
            .iter()
            .filter(|&&p| {
                let q = (p as i32 - delta) as usize;
                current[p..p + 4] == previous[q..q + 4]
            })
            .count()
    };
    let base = score(0, 0);
    if base >= probes.len() * 7 / 8 {
        return (0, 0);
    }
    let (mut best, mut pan) = (base, (0i32, 0i32));
    for dy in -ry..=ry {
        for dx in -rx..=rx {
            let hits = score(dx, dy);
            if hits > best || (hits == best && dx.abs() + dy.abs() < pan.0.abs() + pan.1.abs()) {
                best = hits;
                pan = (dx, dy);
            }
        }
    }
    if best > base + probes.len() / 8 {
        pan
    } else {
        (0, 0)
    }
}

/// A lossy reference seldom has byte-identical pixels. Compare color distances
/// on the same interior samples for every translation. Require a clear gain
/// before moving the reference or changing its alpha predictor.
pub(super) fn choose_lossy_pan(source: &[u8], previous: &[u8], info: ClipInfo) -> (i32, i32) {
    use crate::Color;
    let (w, h) = (info.width as usize, info.height as usize);
    let rx = ((w - 1) / 4).min(12);
    let ry = ((h - 1) / 4).min(12);
    let points: [usize; 96] = std::array::from_fn(|i| {
        let x = rx + (w - 2 * rx) * (2 * (i % 12) + 1) / 24;
        let y = ry + (h - 2 * ry) * (2 * (i / 12) + 1) / 16;
        y * w + x
    });
    let (a, b) = (source.as_chunks::<4>().0, previous.as_chunks::<4>().0);
    let (bits, mask) = if info.color == Color::Srgb8 {
        (8, 255)
    } else {
        (10, 1023)
    };
    let score = |dx: i32, dy: i32| {
        let d = dy * w as i32 + dx;
        points
            .iter()
            .map(|&i| {
                let x = u32::from_le_bytes(a[i]);
                let y = u32::from_le_bytes(b[(i as i32 - d) as usize]);
                (x & mask).abs_diff(y & mask)
                    + 2 * ((x >> bits) & mask).abs_diff((y >> bits) & mask)
                    + ((x >> (bits * 2)) & mask).abs_diff((y >> (bits * 2)) & mask)
            })
            .sum::<u32>()
    };
    let base = score(0, 0);
    if base == 0 {
        return (0, 0);
    }
    let (mut best, mut pan) = (base, (0i32, 0i32));
    for dy in -(ry as i32)..=ry as i32 {
        for dx in -(rx as i32)..=rx as i32 {
            let s = score(dx, dy);
            if (s, dx.abs() + dy.abs()) < (best, pan.0.abs() + pan.1.abs()) {
                best = s;
                pan = (dx, dy);
            }
        }
    }
    if best * 8 < base * 7 { pan } else { (0, 0) }
}
