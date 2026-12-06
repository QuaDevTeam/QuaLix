use super::*;

pub(crate) fn alpha_payload(source: &[u8], previous: &[u8], info: ClipInfo) -> Vec<u8> {
    let color = info.color;
    let pixels = source.as_chunks::<4>().0;
    if !previous.is_empty()
        && pixels
            .iter()
            .zip(previous.as_chunks::<4>().0)
            .all(|(a, b)| alpha(a, color) == alpha(b, color))
    {
        return vec![0];
    }
    let first = alpha(&pixels[0], color);
    if pixels.iter().all(|p| alpha(p, color) == first) {
        return vec![1, first];
    }
    let mut result = vec![2];
    for block in pixels.chunks(ALPHA_BLOCK) {
        let raw: Vec<_> = block.iter().map(|p| alpha(p, color)).collect();
        let coded = lz4_flex::block::compress(&raw);
        let keep = if coded.len() < raw.len() {
            &coded
        } else {
            &raw
        };
        result.extend_from_slice(&(keep.len() as u16).to_le_bytes());
        result.extend_from_slice(keep);
    }
    let width = info.width as usize;
    let max = if color == Color::Srgb8 { 255 } else { 3 };
    for mode in [3, 4] {
        if mode == 4 && previous.is_empty() {
            continue;
        }
        let old = previous.as_chunks::<4>().0;
        let predicted = |i: usize| {
            if mode == 4 {
                alpha(&old[i], color)
            } else if i < width {
                max
            } else {
                alpha(&pixels[i - width], color)
            }
        };
        let mut spans = vec![mode, 0, 0, 0, 0];
        let mut i = 0;
        let mut last = 0;
        while i < pixels.len() && spans.len() < result.len() {
            let a = alpha(&pixels[i], color);
            if a == predicted(i) {
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < pixels.len()
                && i - start < 65536
                && alpha(&pixels[i], color) == a
                && a != predicted(i)
            {
                i += 1;
            }
            spans.extend_from_slice(&((start - last) as u32).to_le_bytes());
            spans.extend_from_slice(&((i - start - 1) as u16).to_le_bytes());
            spans.push(a);
            last = i;
        }
        if i == pixels.len() && spans.len() < result.len() {
            let count = ((spans.len() - 5) / 7) as u32;
            spans[1..5].copy_from_slice(&count.to_le_bytes());
            result = spans;
        }
    }
    result
}

pub(crate) fn solid(source: &[u8], color: Color) -> [u8; 4] {
    let (bits, mask) = layout(color);
    let mut sum = [0u64; 3];
    let mut weights = 0;
    for p in source.as_chunks::<4>().0 {
        let a = u64::from(alpha(p, color)) + 1;
        let values = rgb(p, bits, mask);
        weights += a;
        for c in 0..3 {
            sum[c] += a * u64::from(values[c]);
        }
    }
    let mut result = [0; 4];
    put_rgb(
        &mut result,
        bits,
        sum.map(|v| ((v + weights / 2) / weights) as u32),
    );
    result
}

/// Favor luminance detail and the colors that are visible after compositing.
/// Full-frame scoring avoids ignoring a tiny moving sprite or an isolated edge.
pub(crate) fn distortion(original: &[u8], recon: &[u8], color: Color) -> u64 {
    if color == Color::Srgb8 {
        return crate::simd::distortion_srgb8(
            original.as_chunks::<4>().0,
            recon.as_chunks::<4>().0,
        );
    }
    let (bits, mask) = layout(color);
    original
        .as_chunks::<4>()
        .0
        .iter()
        .zip(recon.as_chunks::<4>().0)
        .map(|(a, b)| {
            let a_rgb = rgb(a, bits, mask);
            let b_rgb = rgb(b, bits, mask);
            let d = std::array::from_fn::<_, 3, _>(|c| i64::from(a_rgb[c]) - i64::from(b_rgb[c]));
            let weight =
                1 + u64::from(alpha(a, color)) * if color == Color::Srgb8 { 1 } else { 85 };
            let y = (d[0] + 2 * d[1] + d[2]) / 4;
            ((d[0] * d[0] + 2 * d[1] * d[1] + d[2] * d[2] + 4 * y * y) as u64) * weight
        })
        .sum()
}

struct GridSource<'a> {
    pixels: &'a [[u8; 4]],
    w: usize,
    h: usize,
    color: Color,
    rx: usize,
    ry: usize,
}
impl GridSource<'_> {
    fn sample(&self, x: usize, y: usize, bits: u32, mask: u32) -> Rgb {
        if self.rx == 0 && self.ry == 0 {
            return rgb(&self.pixels[y * self.w + x], bits, mask);
        }
        let xs = [x.saturating_sub(self.rx), x, (x + self.rx).min(self.w - 1)];
        let ys = [y.saturating_sub(self.ry), y, (y + self.ry).min(self.h - 1)];
        let mut sum = [0; 3];
        let mut total = 0;
        for (j, y) in ys.into_iter().enumerate() {
            for (i, x) in xs.into_iter().enumerate() {
                let p = &self.pixels[y * self.w + x];
                let weight = (1 + u32::from(alpha(p, self.color)))
                    * (1 + u32::from(i == 1))
                    * (1 + u32::from(j == 1));
                let values = rgb(p, bits, mask);
                total += weight;
                for c in 0..3 {
                    sum[c] += weight * values[c];
                }
            }
        }
        sum.map(|v| (v + total / 2) / total)
    }
}

fn residual(a: Rgb, b: Rgb, levels: u32) -> Rgb {
    let half = (levels + 1) >> 1;
    std::array::from_fn(|c| {
        let d = ((a[c].wrapping_sub(b[c]).wrapping_add(half)) & levels) as i32 - half as i32;
        ((d << 1) ^ (d >> 31)) as u32
    })
}

pub(crate) fn grid(
    source: &[u8],
    previous: &[u8],
    info: ClipInfo,
    gw: usize,
    gh: usize,
    q: u8,
    limit: usize,
) -> Option<Vec<u8>> {
    let (bits, mask) = layout(info.color);
    let levels = (1 << (bits - u32::from(q))) - 1;
    let (w, h) = (info.width as usize, info.height as usize);
    let filter = GridSource {
        pixels: source.as_chunks::<4>().0,
        w,
        h,
        color: info.color,
        rx: w / (3 * gw),
        ry: h / (3 * gh),
    };
    let previous = previous.as_chunks::<4>().0;
    let mut out = Vec::new();
    out.extend_from_slice(&(gw as u16).to_le_bytes());
    out.extend_from_slice(&(gh as u16).to_le_bytes());
    out.push(q);
    for j in 0..gh {
        let y = anchor(j, gh, h);
        let mut left = [0; 3];
        for start in (0..gw).step_by(RUN) {
            let n = RUN.min(gw - start);
            let mut deltas = [[[0; 3]; RUN]; 2];
            let mut used = [[0u32; 3]; 2];
            for i in 0..n {
                let x = anchor(start + i, gw, w);
                let value = filter
                    .sample(x, y, bits, mask)
                    .map(|v| index(v, mask, levels));
                deltas[0][i] = residual(value, left, levels);
                if !previous.is_empty() {
                    let old = rgb(&previous[y * w + x], bits, mask).map(|v| index(v, mask, levels));
                    deltas[1][i] = residual(value, old, levels);
                }
                for (flags, samples) in used.iter_mut().zip(&deltas) {
                    for (f, v) in flags.iter_mut().zip(samples[i]) {
                        *f |= v;
                    }
                }
                left = value;
            }
            let widths = used.map(|a| a.map(|v| 32 - v.leading_zeros()));
            let temporal = usize::from(
                !previous.is_empty()
                    && widths[1].iter().sum::<u32>() < widths[0].iter().sum::<u32>(),
            );
            let ws = widths[temporal];
            let field = ws[0] | ws[1] << 4 | ws[2] << 8 | (temporal as u32) << 12;
            out.extend_from_slice(&(field as u16).to_le_bytes());
            let (mut acc, mut have) = (0u32, 0);
            for values in &deltas[temporal][..n] {
                for (v, width) in values.iter().zip(ws) {
                    acc |= v << have;
                    have += width;
                    while have >= 8 {
                        out.push(acc as u8);
                        acc >>= 8;
                        have -= 8;
                    }
                }
            }
            if have != 0 {
                out.push(acc as u8);
            }
            if out.len() > limit {
                return None;
            }
        }
    }
    Some(out)
}

/// Compare temporal change to the picture's local spatial contrast on a coarse lattice.
/// A shot change may warrant independently coding RGB between scheduled random access points.
pub(crate) fn scene_change(source: &[u8], old: &[u8], info: ClipInfo) -> bool {
    let p = source.as_chunks::<4>().0;
    let prev = old.as_chunks::<4>().0;
    let (w, h) = (info.width as usize, info.height as usize);
    let (bits, mask) = layout(info.color);
    let (mut temporal, mut spatial, mut samples) = (0u64, 0u64, 0u64);
    for y in (0..h).step_by(11) {
        for x in (0..w).step_by(13) {
            let k = y * w + x;
            let a = rgb(&p[k], bits, mask);
            let b = rgb(&prev[k], bits, mask);
            let near = rgb(&p[y * w + (x + 1).min(w - 1)], bits, mask);
            for c in 0..3 {
                temporal += u64::from(a[c].abs_diff(b[c]));
                spatial += u64::from(a[c].abs_diff(near[c]));
            }
            samples += 3;
        }
    }
    temporal * 9 > samples * u64::from(mask) && temporal > 2 * spatial
}
