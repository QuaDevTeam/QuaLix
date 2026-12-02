use super::super::{layout, rgb};
use crate::ClipInfo;

struct Plane {
    dx: i32,
    dy: i32,
    edges: [Vec<(usize, u64)>; 2],
}
pub(crate) struct RegionSearch<'a> {
    pixels: &'a [[u8; 4]],
    info: ClipInfo,
    planes: [Plane; 3],
}
fn wrapped(v: i32, mask: u32) -> i32 {
    let half = (mask as i32 + 1) / 2;
    ((v + half) & mask as i32) - half
}
fn slopes(p: &[[u8; 4]], w: usize, h: usize, bits: u32, mask: u32) -> [[i32; 2]; 3] {
    let mut hist = [[[0u32; 129]; 2]; 3];
    for y in (0..h).step_by((h / 59).max(1)) {
        for x in (0..w).step_by((w / 67).max(1)) {
            let a = rgb(&p[y * w + x], bits, mask);
            for (axis, (xx, yy)) in [(x.saturating_sub(7), y), (x, y.saturating_sub(7))]
                .into_iter()
                .enumerate()
            {
                let distance = (x - xx + y - yy) as i32;
                if distance == 0 {
                    continue;
                }
                let b = rgb(&p[yy * w + xx], bits, mask);
                for c in 0..3 {
                    let d = wrapped(a[c] as i32 - b[c] as i32, mask);
                    let slope = (d + d.signum() * (distance / 2)) / distance;
                    hist[c][axis][(slope.clamp(-64, 64) + 64) as usize] += 1;
                }
            }
        }
    }
    hist.map(|axes| {
        axes.map(|v| {
            let half = v.iter().sum::<u32>().div_ceil(2);
            let mut sum = 0;
            if half == 0 {
                return 0;
            }
            (v.iter()
                .position(|n| {
                    sum += n;
                    sum >= half
                })
                .unwrap() as i32)
                - 64
        })
    })
}
impl<'a> RegionSearch<'a> {
    pub(crate) fn new(src: &'a [u8], info: ClipInfo) -> Self {
        let (w, h) = (info.width as usize, info.height as usize);
        let (bits, mask) = layout(info.color);
        let pixels = src.as_chunks::<4>().0;
        let slope = slopes(pixels, w, h, bits, mask);
        let mut planes = std::array::from_fn(|c| Plane {
            dx: slope[c][0],
            dy: slope[c][1],
            edges: [Vec::new(), Vec::new()],
        });
        for axis in 0..2 {
            let (along, other, stride, cross) = if axis == 0 {
                (w, h, 1, w)
            } else {
                (h, w, w, 1)
            };
            let mut energy = vec![[0u64; 3]; along];
            let skip = (other / 83).max(1);
            for j in (0..other).step_by(skip) {
                let mut prev = rgb(&pixels[j * cross], bits, mask);
                for (i, e) in energy.iter_mut().enumerate().skip(1) {
                    let next = rgb(&pixels[j * cross + i * stride], bits, mask);
                    for c in 0..3 {
                        let mut d = next[c] as i32 - prev[c] as i32 - slope[c][axis];
                        if slope[c] != [0, 0] {
                            d = wrapped(d, mask);
                        }
                        d = d.clamp(-(mask as i32 / 4), mask as i32 / 4);
                        e[c] += (d * d) as u64;
                    }
                    prev = next;
                }
            }
            for c in 0..3 {
                let edges = &mut planes[c].edges[axis];
                edges.extend(energy.iter().enumerate().skip(1).map(|(i, e)| (i, e[c])));
                edges.sort_unstable_by_key(|&(i, v)| (std::cmp::Reverse(v), i));
                if !edges.is_empty() {
                    let floor = (edges[edges.len() / 2].1 * 8)
                        .max(edges[0].1 / 96)
                        .max(other.div_ceil(skip) as u64 * ((mask + 1) / 256).pow(2) as u64 * 9);
                    edges.retain(|&(_, e)| e > floor);
                }
            }
        }
        Self {
            pixels,
            info,
            planes,
        }
    }
    pub(crate) fn packet(&self, cap: usize, q: u32, coherent: bool) -> Option<Vec<u8>> {
        let (w, h) = (self.info.width as usize, self.info.height as usize);
        let (bits, mask) = layout(self.info.color);
        let depth = (bits - q) as usize;
        let mut counts = [[0usize; 2]; 3];
        let mixed = self
            .planes
            .each_ref()
            .map(|p| coherent && (p.dx != 0 || p.dy != 0));
        let size = |c: usize, [xs, ys]: [usize; 2]| {
            7 + 2 * xs + (ys + 1) * (2 + ((xs + 1) * (depth + usize::from(mixed[c]))).div_ceil(8))
        };
        let mut used: usize = (0..3).map(|c| size(c, [0, 0])).sum();
        if used >= cap {
            return None;
        }
        loop {
            let mut best = None;
            let mut rank = 0;
            for c in 0..3 {
                for axis in 0..2 {
                    let n = counts[c];
                    let Some(&(_, e)) = self.planes[c].edges[axis].get(n[axis]) else {
                        continue;
                    };
                    if coherent && e * 10 < self.planes[c].edges[axis][0].1 {
                        continue;
                    }
                    let mut next = n;
                    next[axis] += 1;
                    let extra = size(c, next) - size(c, n);
                    if used + extra >= cap {
                        continue;
                    }
                    let v = e;
                    if best.is_none() || v > rank {
                        rank = v;
                        best = Some((c, axis, extra));
                    }
                }
            }
            let Some((c, axis, extra)) = best else {
                break;
            };
            used += extra;
            counts[c][axis] += 1;
        }
        let mut out = Vec::with_capacity(used);
        for (c, plane) in self.planes.iter().enumerate() {
            let mut ends: [Vec<usize>; 2] = std::array::from_fn(|a| {
                plane.edges[a][..counts[c][a]]
                    .iter()
                    .map(|&(i, _)| i)
                    .collect()
            });
            ends[0].sort_unstable();
            ends[0].push(w);
            ends[1].sort_unstable();
            ends[1].push(h);
            out.push(q as u8 | (u8::from(mixed[c]) << 7));
            out.extend((plane.dx as i16).to_le_bytes());
            out.extend((plane.dy as i16).to_le_bytes());
            out.extend((ends[0].len() as u16).to_le_bytes());
            for &x in &ends[0][..ends[0].len() - 1] {
                out.extend((x as u16).to_le_bytes());
            }
            let mut y = 0;
            for &bottom in &ends[1] {
                out.extend((bottom as u16).to_le_bytes());
                let mut x = 0;
                let mut acc = 0u32;
                let mut have = 0;
                for &right in &ends[0] {
                    let sample = |i: usize, j: usize| {
                        rgb(&self.pixels[j * w + i], bits, mask)[c] as i32
                            - i as i32 * plane.dx
                            - j as i32 * plane.dy
                    };
                    let center = sample((x + right - 1) / 2, (y + bottom - 1) / 2) & mask as i32;
                    let mut sum = 0;
                    let mut n = 0;
                    let mut flat_sum = 0;
                    let mut points = [(0i32, 0i32); 25];
                    let sx = (right - x).min(5);
                    let sy = (bottom - y).min(5);
                    for j in 0..sy {
                        for i in 0..sx {
                            let xx = x + (2 * i + 1) * (right - x) / (2 * sx);
                            let yy = y + (2 * j + 1) * (bottom - y) / (2 * sy);
                            let trend = xx as i32 * plane.dx + yy as i32 * plane.dy;
                            let v = sample(xx, yy);
                            points[n as usize] = (v + trend, trend);
                            flat_sum += v + trend;
                            sum += if plane.dx == 0 && plane.dy == 0 {
                                v
                            } else {
                                center + wrapped(v - center, mask)
                            };
                            n += 1;
                        }
                    }
                    let mean = ((sum + n / 2).div_euclid(n) as u32) & mask;
                    let index_of = |v: u32| ((v + (1 << q) / 2) >> q).min(mask >> q);
                    let mut index = index_of(mean);
                    if mixed[c] {
                        let flat = index_of(((flat_sum + n / 2) / n) as u32);
                        let mut errors = [0i64; 2];
                        for &(target, trend) in &points[..n as usize] {
                            let plane = (((index << q) as i32 + trend) & mask as i32) - target;
                            let solid = (flat << q) as i32 - target;
                            errors[0] += i64::from(plane * plane);
                            errors[1] += i64::from(solid * solid);
                        }
                        if errors[1] < errors[0] {
                            index = flat | (1 << depth);
                        }
                    }
                    acc |= index << have;
                    have += depth + usize::from(mixed[c]);
                    while have >= 8 {
                        out.push(acc as u8);
                        acc >>= 8;
                        have -= 8;
                    }
                    x = right;
                }
                if have != 0 {
                    out.push(acc as u8);
                }
                y = bottom;
            }
        }
        debug_assert_eq!(out.len(), used);
        out.push(0);
        Some(out)
    }
}

/// Mask blocks compete for the spare bytes by their measured decrease in squared error.
pub(crate) fn repairs(source: &[u8], recon: &[u8], info: ClipInfo, cap: usize) -> Option<Vec<u8>> {
    let (bits, max) = layout(info.color);
    let src = source.as_chunks::<4>().0;
    let baseline = recon.as_chunks::<4>().0;
    let chunks = src.len().div_ceil(super::MASK_BYTES * 8);
    if cap < 2 * chunks + 2 {
        return None;
    }
    let mut entries = Vec::new();
    for c in 0..3u32 {
        let mut mask = [0u8; super::MASK_BYTES];
        for (j, (a, b)) in src
            .chunks(super::MASK_BYTES * 8)
            .zip(baseline.chunks(super::MASK_BYTES * 8))
            .enumerate()
        {
            mask.fill(0);
            let mut gain = 0u64;
            for (i, (a, b)) in a.iter().zip(b).enumerate() {
                let word = u32::from_le_bytes(*a);
                let target = (word >> (bits * c)) & max;
                let old = (u32::from_le_bytes(*b) >> (bits * c)) & max;
                let endpoint = if old <= max / 2 { max } else { 0 };
                let before = target.abs_diff(old);
                let after = target.abs_diff(endpoint);
                if before > max / 2 && after < max / 8 && before > 2 * after {
                    mask[i / 8] |= 1 << (i % 8);
                    gain += u64::from(before * before - after * after)
                        * (1 + u64::from(word >> (3 * bits)));
                }
            }
            if gain != 0 {
                let raw = &mask[..a.len().div_ceil(8)];
                let coded = lz4_flex::block::compress(raw);
                let data = if coded.len() < raw.len() {
                    coded
                } else {
                    raw.to_vec()
                };
                entries.push((gain / data.len() as u64, c as usize, j, data));
            }
        }
    }
    entries.sort_unstable_by_key(|(v, c, j, _)| (std::cmp::Reverse(*v), *c, *j));
    let mut chosen: [Vec<&[u8]>; 3] = std::array::from_fn(|_| vec![&[][..]; chunks]);
    let mut channels = 0u8;
    let mut used = 1;
    for (_, c, j, data) in &entries {
        let first = channels & (1 << c) == 0;
        let extra = data.len() + if first { 2 * chunks } else { 0 };
        if used + extra <= cap {
            used += extra;
            channels |= 1 << c;
            chosen[*c][*j] = data;
        }
    }
    if channels == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(used);
    out.push(channels);
    for (c, blocks) in chosen.iter().enumerate() {
        if channels & (1 << c) != 0 {
            for &data in blocks {
                out.extend((data.len() as u16).to_le_bytes());
                out.extend(data);
            }
        }
    }
    Some(out)
}
