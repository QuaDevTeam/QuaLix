//! Offline whole-file rate control. Budgets include every framing and index byte.
use super::{Encoder, choose_pan, quantize, spans::varint};
use crate::{
    adaptive::{self, search},
    format::*,
    invalid,
};
use std::io::{self, Read, Seek, SeekFrom, Write};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateMode {
    Vbr,
    Cbr,
}

#[derive(Debug)]
pub struct RateReport {
    pub bytes: u64,
    pub picture_bytes: u64,
    pub padding_bytes: u64,
    /// Physical per-frame packet lengths, including their prefixes.
    pub min_packet: u64,
    pub max_packet: u64,
    /// Pictures whose decoded packed pixels exactly match the input.
    pub exact_frames: u32,
    pub fixed_lossless_stream: bool,
    pub grid_frames: u32,
    pub cosine_frames: u32,
    pub region_frames: u32,
    pub held_frames: u32,
}

impl Default for RateReport {
    fn default() -> Self {
        Self {
            bytes: 0,
            picture_bytes: 0,
            padding_bytes: 0,
            min_packet: u64::MAX,
            max_packet: 0,
            exact_frames: 0,
            fixed_lossless_stream: false,
            grid_frames: 0,
            cosine_frames: 0,
            region_frames: 0,
            held_frames: 0,
        }
    }
}

impl RateReport {
    fn record(&mut self, slot: u64, picture: u64) {
        self.min_packet = self.min_packet.min(slot);
        self.max_packet = self.max_packet.max(slot);
        self.picture_bytes += picture;
        self.bytes += slot;
    }
}

struct Allocation {
    minimum: u64,
    lossless_bytes: u64,
    weight: u64,
    complexity: u64,
    shared_candidate: bool,
    lossless_shared: bool,
}

/// Subsampled pan-compensated pixel match check for shared-key eligibility.
fn match_ratio_with_pan(a: &[u8], b: &[u8], info: ClipInfo, l1_tol: u32) -> (usize, usize) {
    let pa = a.as_chunks::<4>().0;
    let pb = b.as_chunks::<4>().0;
    if pa.len() != pb.len() || pa.is_empty() {
        return (0, 1);
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let bits = if info.color == Color::Srgb8 { 8 } else { 10 };
    let mask = (1u32 << bits) - 1;
    let step_x = w.div_ceil(24).max(1);
    let step_y = h.div_ceil(24).max(1);
    let pan = if w >= 8 && h >= 8 {
        choose_pan(a, b, info)
    } else {
        (0, 0)
    };
    let count_for = |dx: i32, dy: i32| -> (usize, usize) {
        let mut close = 0usize;
        let mut total = 0usize;
        for y in (0..h).step_by(step_y) {
            let ry = y as i32 - dy;
            if ry < 0 || ry >= h as i32 {
                continue;
            }
            for x in (0..w).step_by(step_x) {
                let rx = x as i32 - dx;
                if rx < 0 || rx >= w as i32 {
                    continue;
                }
                let va = u32::from_le_bytes(pa[y * w + x]);
                let vb = u32::from_le_bytes(pb[ry as usize * w + rx as usize]);
                let diff: u32 = [0, bits, 2 * bits]
                    .into_iter()
                    .map(|k| ((va >> k) & mask).abs_diff((vb >> k) & mask))
                    .sum();
                close += usize::from(diff <= l1_tol);
                total += 1;
            }
        }
        (close, total.max(1))
    };
    let best0 = count_for(0, 0);
    if pan != (0, 0) {
        let best1 = count_for(pan.0, pan.1);
        if best1.0 * best0.1 > best0.0 * best1.1 {
            return best1;
        }
    }
    best0
}

fn is_shared_key_candidate(pixels: &[u8], last_key_src: &[u8], info: ClipInfo) -> bool {
    let tol = if info.color == Color::Srgb8 { 16 } else { 64 };
    let (close, total) = match_ratio_with_pan(pixels, last_key_src, info, tol);
    close * 100 >= total * 60
        && frame_complexity(pixels, last_key_src, info) * 100
            < frame_complexity(pixels, &[], info) * 88
}

fn can_patch_lossy_key(source: &[u8], last_key: &[u8], info: ClipInfo) -> bool {
    let tol = if info.color == Color::Srgb8 { 64 } else { 256 };
    let (close, total) = match_ratio_with_pan(source, last_key, info, tol);
    close * 100 >= total * 55
}

fn has_flat_runs(source: &[u8], info: ClipInfo) -> bool {
    let pa = source.as_chunks::<4>().0;
    if pa.len() < 4 {
        return false;
    }
    let mask = if info.color == Color::Srgb8 {
        0x00ff_ffffu32
    } else {
        0x3fff_ffffu32
    };
    let step = (pa.len() / 256).max(2);
    let mut flat = 0usize;
    let mut total = 0usize;
    for i in (1..pa.len()).step_by(step) {
        let a = u32::from_le_bytes(pa[i]) & mask;
        let b = u32::from_le_bytes(pa[i - 1]) & mask;
        flat += usize::from(a == b);
        total += 1;
    }
    flat * 8 >= total
}

/// Fast subsampled 8-bit 8×8 motion-compensated complexity for VBR bit allocation.
fn frame_complexity(source: &[u8], previous: &[u8], info: ClipInfo) -> u64 {
    let (w, h) = (info.width as usize, info.height as usize);
    if w < 8 || h < 8 {
        return 64;
    }
    let cur = source.as_chunks::<4>().0;
    let bits = if info.color == Color::Srgb8 { 8 } else { 10 };
    let mask = (1 << bits) - 1;
    let shift = bits - 8; // 8-bit precision per channel (0..=255)
    let sample = |p: [u8; 4]| -> [i32; 3] {
        let v = u32::from_le_bytes(p);
        let r = ((v & mask) >> shift) as i32;
        let g = (((v >> bits) & mask) >> shift) as i32;
        let b = (((v >> (2 * bits)) & mask) >> shift) as i32;
        [r, g, b]
    };
    let diff = |a: [i32; 3], b: [i32; 3]| -> i32 {
        (a[0] - b[0]).abs() + 2 * (a[1] - b[1]).abs() + (a[2] - b[2]).abs()
    };
    let diff_dz = |a: [i32; 3], b: [i32; 3]| -> u32 {
        a[0].abs_diff(b[0]).saturating_sub(1)
            + 2 * a[1].abs_diff(b[1]).saturating_sub(1)
            + a[2].abs_diff(b[2]).saturating_sub(1)
    };
    let step_x = (w / 8).div_ceil(24).max(1) * 8;
    let step_y = (h / 8).div_ceil(16).max(1) * 8;
    let pan = if previous.is_empty() {
        (0, 0)
    } else {
        choose_pan(source, previous, info)
    };
    let prev = previous.as_chunks::<4>().0;
    let has_prev = !previous.is_empty();
    let mut sum_energy = 0u64;
    let mut count = 0u64;
    for y in (0..=h - 8).step_by(step_y) {
        for x in (0..=w - 8).step_by(step_x) {
            let mut blk = [[0i32; 3]; 64];
            let mut sum = [0i32; 3];
            for j in 0..8 {
                for i in 0..8 {
                    let v = sample(cur[(y + j) * w + x + i]);
                    blk[j * 8 + i] = v;
                    sum[0] += v[0];
                    sum[1] += v[1];
                    sum[2] += v[2];
                }
            }
            let mean = [(sum[0] + 32) >> 6, (sum[1] + 32) >> 6, (sum[2] + 32) >> 6];
            let dc_e: i32 = blk.iter().map(|&v| diff(v, mean)).sum();
            let mut h_sum = 0i32;
            for j in 0..8 {
                for i in 1..8 {
                    h_sum += diff(blk[j * 8 + i], blk[j * 8 + i - 1]);
                }
            }
            let mut v_sum = 0i32;
            for j in 1..8 {
                for i in 0..8 {
                    v_sum += diff(blk[j * 8 + i], blk[(j - 1) * 8 + i]);
                }
            }
            let h_e = h_sum * 8 / 7;
            let v_e = v_sum * 8 / 7;
            let spatial = dc_e.min(h_e).min(v_e) as u64;
            let mut best = spatial;
            if has_prev {
                let eval = |dx: i32, dy: i32| -> u64 {
                    let rx = x as i32 + dx;
                    let ry = y as i32 + dy;
                    if rx < 0 || ry < 0 || rx + 8 > w as i32 || ry + 8 > h as i32 {
                        return u64::MAX;
                    }
                    let (rx, ry) = (rx as usize, ry as usize);
                    let mut sad = 0u32;
                    for j in 0..8 {
                        for i in 0..8 {
                            sad += diff_dz(blk[j * 8 + i], sample(prev[(ry + j) * w + rx + i]));
                        }
                    }
                    u64::from(sad)
                        + 12 * u64::from((dx - pan.0).unsigned_abs() + (dy - pan.1).unsigned_abs())
                };
                let (mut best_dx, mut best_dy) = (0i32, 0i32);
                let mut best_sad = eval(0, 0);
                if pan != (0, 0) {
                    let ps = eval(pan.0, pan.1);
                    if ps < best_sad {
                        best_sad = ps;
                        (best_dx, best_dy) = pan;
                    }
                }
                for step in [16, 8, 4, 2, 1] {
                    let (cx, cy) = (best_dx, best_dy);
                    for (ix, iy) in [
                        (-1, 0),
                        (1, 0),
                        (0, -1),
                        (0, 1),
                        (-1, -1),
                        (1, -1),
                        (-1, 1),
                        (1, 1),
                    ] {
                        let nx = cx + ix * step;
                        let ny = cy + iy * step;
                        if nx.abs() <= 64 && ny.abs() <= 36 {
                            let s = eval(nx, ny);
                            if s < best_sad {
                                best_sad = s;
                                best_dx = nx;
                                best_dy = ny;
                            }
                        }
                    }
                }
                best = best.min(best_sad);
            }
            sum_energy += best;
            count += 1;
        }
    }
    if has_prev && sum_energy == 0 {
        return 0;
    }
    let avg = sum_energy / count.max(1);
    let avg = if has_prev { avg.max(1) } else { avg.max(16) };
    // Scale sublinearly (E^0.75) to match cosine R(Q) bit demand across textures.
    let c = avg.min(65536);
    let scaled = (c * c * c).isqrt().isqrt();
    if has_prev { scaled.max(1) } else { scaled.max(8) }
}
struct Pilot {
    frames: Vec<Allocation>,
    minimum: u64,
    lossless_bytes: u64,
    weights: u64,
    lossless: RateReport,
}

impl Encoder<io::Sink> {
    fn matching<W: Write>(&self, out: W) -> io::Result<Encoder<W>> {
        let mut enc = Encoder::new(out, self.info)?;
        if self.blocks.search.is_none() {
            enc = enc.with_fast_search();
        }
        if self.blocks.dense {
            enc = enc.with_dense_search();
        }
        if !self.residuals {
            enc = enc.with_playback_search();
        }
        if self.raw_keys {
            enc = enc.with_raw_keys();
        }
        Ok(enc)
    }

    fn pilot(&self, input: &mut impl Read, pixels: &mut [u8], overhead: u64) -> io::Result<Pilot> {
        let info = self.info;
        let mut enc = self.matching(io::sink())?;
        let mut plan = Pilot {
            frames: Vec::with_capacity(info.frames as usize),
            minimum: 0,
            lossless_bytes: 0,
            weights: 0,
            lossless: RateReport {
                bytes: overhead,
                exact_frames: info.frames,
                fixed_lossless_stream: true,
                ..Default::default()
            },
        };
        let mut key_cost = 0;
        let mut last_key_anchor = 0u32;
        let mut last_key_src = Vec::new();
        for i in 0..info.frames {
            input.read_exact(pixels)?;
            let key = i.is_multiple_of(info.key_interval);
            let same_as_prev = !key && pixels == enc.previous.as_slice();
            let delta_comp = if key || same_as_prev || enc.previous.is_empty() {
                0
            } else {
                frame_complexity(pixels, &enc.previous, info)
            };
            let alpha = search::alpha_payload(pixels, if key { &[] } else { &enc.previous }, info);
            let minimum = minimum(key, &alpha);
            enc.write_frame(pixels)?;
            let n = enc.packet.len() as u64;
            plan.lossless.record(4 + n, n);
            plan.lossless.held_frames += u32::from(n == 0);
            let shared_candidate = key
                && !self.raw_keys
                && ((enc.key_frame != i && n * 100 < key_cost.max(1) * 55)
                    || (!last_key_src.is_empty()
                        && is_shared_key_candidate(pixels, &last_key_src, info)));
            let complexity = if key {
                if shared_candidate {
                    frame_complexity(pixels, &last_key_src, info)
                } else {
                    frame_complexity(pixels, &[], info)
                }
            } else {
                delta_comp
            };
            if key && !shared_candidate {
                key_cost = n;
                last_key_anchor = i;
                last_key_src.clear();
                last_key_src.extend_from_slice(pixels);
            }
            let lossless_shared = key && shared_candidate && enc.key_frame == last_key_anchor;
            let lossless_bytes = n;
            let weight = lossless_bytes;
            plan.frames.push(Allocation {
                minimum,
                lossless_bytes,
                weight,
                complexity,
                shared_candidate,
                lossless_shared,
            });
            plan.minimum += minimum;
            plan.lossless_bytes += lossless_bytes;
            plan.weights += weight;
        }
        Ok(plan)
    }

    /// Encode a seekable sequence of native packed frames at the specified file
    /// bitrate in decimal bits/second. Construct a fresh q=0 encoder on
    /// `io::sink()` to select the same search profiles as fixed-quality encoding.
    /// VBR reads the sequence twice. CBR reads once. The writer starts at byte zero.
    pub fn encode_bitrate(
        mut self,
        input: &mut (impl Read + Seek),
        out: &mut impl Write,
        mode: RateMode,
        bps: u64,
    ) -> io::Result<RateReport> {
        let info = self.info;
        if bps == 0 || self.number != 0 || info.drop_bits != 0 {
            return Err(invalid(
                "rate control requires a positive bitrate and a fresh q=0 encoder",
            ));
        }
        let total = u128::from(bps) * u128::from(info.frames) * u128::from(info.fps_den)
            / (8 * u128::from(info.fps_num));
        let target = u64::try_from(total).map_err(|_| invalid("target file is too large"))?;
        let overhead = HEADER_BYTES + 8 * info.groups() as u64;
        let n = u64::from(info.frames);
        let mut pixels = vec![0; info.frame_bytes()?];
        let plan = if mode == RateMode::Vbr {
            let start = input.stream_position()?;
            let mut plan = self.pilot(input, &mut pixels, overhead)?;
            input.seek(SeekFrom::Start(start))?;
            if plan.lossless.bytes <= target {
                let mut encoder = self.matching(out)?;
                for _ in 0..info.frames {
                    input.read_exact(&mut pixels)?;
                    encoder.write_frame(&pixels)?;
                }
                encoder.finish()?;
                return Ok(plan.lossless);
            }
            // A group's independent picture supplies every following temporal prediction.
            // Bias its budget towards the length of that dependency chain. Identical
            // originals can still refine a lossy reconstruction on later frame slots.
            if u128::from(target) * 100 < u128::from(plan.lossless.bytes) * 90 {
                let total_px =
                    (u128::from(info.width) * u128::from(info.height) * u128::from(info.frames))
                        .max(1);
                let bpp_milli = (u128::from(target) * 8000 / total_px) as u64;
                let g_step = (info.key_interval as usize).max(1);
                let num_groups = plan.frames.len().div_ceil(g_step);
                let mut shared_span = vec![1usize; num_groups];
                let mut trailing_shared = 0usize;
                for g in (0..num_groups).rev() {
                    if plan.frames[g * g_step].shared_candidate {
                        trailing_shared += 1;
                    } else {
                        shared_span[g] = 1 + trailing_shared;
                        trailing_shared = 0;
                    }
                }

                let rel_demand =
                    |comp: u64, anchor_c: u64, loss: u64, anchor_l: u64, kind: u8| -> u64 {
                        let comp_r = (comp * 1024 / anchor_c.max(16)).clamp(4, 1280);
                        let loss_r = (loss * 1024 / anchor_l.max(256)).clamp(4, 1280);
                        if kind == 0 && comp_r < 32 && loss_r > 240 && loss_r > comp_r * 10 {
                            return ((comp_r * 3 + loss_r.min(comp_r * 2)) / 4).clamp(8, 1280);
                        }
                        let eff_cr = comp_r.min(loss_r * 5 / 4 + 32);
                        let raw = match kind {
                            1 => (eff_cr + loss_r * 2) / 3,
                            2 => (comp_r * 2 + loss_r) / 3,
                            _ => {
                                let lin = (eff_cr + loss_r) / 2;
                                if lin <= 192 {
                                    lin
                                } else {
                                    192 + (lin - 192) * 3 / 4
                                }
                            }
                        };
                        raw.clamp(8, 1280)
                    };

                let mut anchor_lossless =
                    plan.frames.first().map_or(256, |a| a.lossless_bytes.max(256));
                let mut anchor_comp = plan.frames.first().map_or(16, |a| a.complexity.max(16));
                let mut group_anchor_comp = vec![anchor_comp; num_groups];
                let mut group_anchor_lossless = vec![anchor_lossless; num_groups];
                let mut group_delta_sums = vec![0u64; num_groups];
                let mut group_lens = vec![1usize; num_groups];
                let mut key_weights = vec![0u64; num_groups];

                // Pass 1: assign delta frame weights with backward TPL + 4-frame mini-anchor hierarchy.
                for (g, group) in plan.frames.chunks_mut(g_step).enumerate() {
                    let shared_key = group[0].shared_candidate;
                    if !shared_key {
                        anchor_lossless = group[0].lossless_bytes.max(256);
                        anchor_comp = group[0].complexity.max(16);
                    }
                    group_anchor_comp[g] = anchor_comp;
                    group_anchor_lossless[g] = anchor_lossless;
                    group_lens[g] = group.len();
                    if group.len() > 1 {
                        let mut base_rels = vec![0u64; group.len()];
                        for (j, a) in group.iter().enumerate().skip(1) {
                            base_rels[j] = if a.lossless_bytes == 0 {
                                8
                            } else {
                                rel_demand(
                                    a.complexity,
                                    anchor_comp,
                                    a.lossless_bytes,
                                    anchor_lossless,
                                    0,
                                )
                            };
                        }
                        let max_r = base_rels[1..].iter().copied().max().unwrap_or(0);
                        let mut calm_run = 0u64;
                        for j in (1..group.len()).rev() {
                            let r = base_rels[j];
                            if r >= 160 && calm_run >= 2 {
                                let boost_pct =
                                    100 + ((calm_run.min(20) * 10000).isqrt() * 8 / 10);
                                group[j].weight = (r * boost_pct / 100).min(1664);
                                if j + 1 < group.len() {
                                    group[j + 1].weight = group[j + 1].weight.max(r / 5);
                                }
                                calm_run = 0;
                            } else {
                                group[j].weight = r;
                                if r < 48 {
                                    calm_run += 1;
                                } else {
                                    calm_run = 0;
                                }
                            }
                            if r >= 160 {
                                let hold_w = (r / 4).max(36);
                                for k in (j + 1)..group.len().min(j + 6) {
                                    if group[k].lossless_bytes == 0 {
                                        group[k].weight = group[k].weight.max(hold_w);
                                    } else {
                                        break;
                                    }
                                }
                            }
                        }
                        let init_hold_w = if max_r >= 160 {
                            (max_r / 4).max(36)
                        } else {
                            36
                        };
                        for k in 1..group.len().min(6) {
                            if group[k].lossless_bytes == 0 {
                                group[k].weight = group[k].weight.max(init_hold_w);
                            } else {
                                break;
                            }
                        }
                        if group.len() >= 8 {
                            let group_n = group.len();
                            let g_len = group_n as u64;
                            for (j, a) in group.iter_mut().enumerate().skip(1) {
                                if base_rels[j] >= 48 {
                                    let chain_pct = 110u64.saturating_sub((j as u64 * 20) / g_len);
                                    let hier_pct = if j % 4 == 0 && j + 2 < group_n {
                                        116u64
                                    } else if j % 2 == 1 {
                                        94u64
                                    } else {
                                        100u64
                                    };
                                    a.weight = (a.weight * chain_pct * hier_pct / 10_000).max(10);
                                }
                            }
                        }
                        group_delta_sums[g] = group[1..].iter().map(|a| a.weight).sum();
                    }
                }

                // Pass 2a: set shared-key weights from patch demand + downstream GOP persistence.
                for g in 0..num_groups {
                    if plan.frames[g * g_step].shared_candidate {
                        let a = &plan.frames[g * g_step];
                        let k_base = rel_demand(
                            a.complexity,
                            group_anchor_comp[g],
                            a.lossless_bytes,
                            group_anchor_lossless[g],
                            if a.lossless_shared { 1 } else { 2 },
                        )
                        .min(768);
                        let w_k = if group_lens[g] > 1 {
                            let d_sum = group_delta_sums[g];
                            let mean_d = d_sum / (group_lens[g] as u64 - 1).max(1);
                            let calm_gop = 768u64.saturating_sub(mean_d.min(768));
                            let persist_pct = 115 + calm_gop * 35 / 768;
                            let gop_floor = if a.complexity >= 4 {
                                mean_d * 5 / 2
                            } else {
                                mean_d
                            };
                            let base_w = (k_base * persist_pct / 100).max(gop_floor);
                            if a.complexity * 100 >= group_anchor_comp[g] * 10 {
                                base_w.max(640)
                            } else {
                                base_w
                            }
                        } else {
                            k_base
                        };
                        key_weights[g] = w_k;
                        plan.frames[g * g_step].weight = w_k;
                    }
                }

                // Pass 2b: set anchor keyframe weights on 1024-anchor spatial scale + TPL span.
                for g in 0..num_groups {
                    if !plan.frames[g * g_step].shared_candidate {
                        let w_k = if group_lens[g] > 1 || shared_span[g] >= 2 {
                            let end_g = num_groups.min(g + shared_span[g]);
                            let span_frames: usize = (g..end_g).map(|k| group_lens[k] - 1).sum();
                            let span_delta_sum: u64 = (g..end_g).map(|k| group_delta_sums[k]).sum();
                            let span_mean_d =
                                (span_delta_sum / (span_frames.max(1) as u64)).max(8);
                            let calm = 768u64.saturating_sub(span_mean_d.min(768));
                            let calm_sq = calm * calm / 768;
                            let span_mult_pct = 100
                                + (shared_span[g].min(6) as u64 - 1) * (20 + calm * 40 / 768);
                            let spatial_w = (1400 + calm * 1400 / 768) * span_mult_pct / 100;
                            let tpl_w = span_mean_d * (410 + calm * 270 / 768) / 100;
                            let mut raw_key_w = spatial_w.max(tpl_w);
                            if bpp_milli < 250 {
                                let low_pct = 100 + (250 - bpp_milli) * 16 / 250;
                                raw_key_w = raw_key_w * low_pct / 100;
                            }
                            let child_sh_sum: u64 = (g + 1..end_g).map(|k| key_weights[k]).sum();
                            let rest_sum = span_delta_sum + child_sh_sum;
                            let max_key_w = if shared_span[g] >= 2 {
                                let sh_calm = 96u64.saturating_sub(span_mean_d.min(96));
                                let sh_calm_sq = sh_calm * sh_calm / 96;
                                let cap_num = 14 + sh_calm_sq * 130 / 96;
                                let calm_anchor_floor = if span_mean_d <= 48 {
                                    let c = 48u64.saturating_sub(span_mean_d);
                                    spatial_w * (35 + c * 45 / 48) / 100
                                } else {
                                    0
                                };
                                (rest_sum * cap_num / 100)
                                    .max(span_mean_d * 4)
                                    .max(calm_anchor_floor)
                            } else {
                                let cap_num = 20 + calm_sq * 60 / 768;
                                (span_delta_sum * cap_num / 100).max(span_mean_d * 4)
                            };
                            let max_child_shared =
                                (g + 1..end_g).map(|k| key_weights[k]).max().unwrap_or(0);
                            let w_anchor = raw_key_w
                                .max(span_mean_d * 4)
                                .max(max_child_shared * 5 / 4)
                                .min(max_key_w.max(max_child_shared * 5 / 4));
                            for k in (g + 1)..end_g {
                                let capped = key_weights[k].min(w_anchor * 7 / 10).max(16);
                                key_weights[k] = capped;
                                plan.frames[k * g_step].weight = capped;
                            }
                            w_anchor
                        } else {
                            1536
                        };
                        plan.frames[g * g_step].weight = w_k;
                    }
                }
                // Scale independent GOP spans by relative anchor complexity/lossless demand.
                let anchor_groups: Vec<usize> = (0..num_groups)
                    .filter(|&g| !plan.frames[g * g_step].shared_candidate)
                    .collect();
                if anchor_groups.len() >= 2 {
                    let n_ag = anchor_groups.len() as u64;
                    let mean_ac = (anchor_groups
                        .iter()
                        .map(|&g| group_anchor_comp[g])
                        .sum::<u64>()
                        / n_ag)
                        .max(16);
                    let mean_al = (anchor_groups
                        .iter()
                        .map(|&g| group_anchor_lossless[g])
                        .sum::<u64>()
                        / n_ag)
                        .max(256);
                    for &g in &anchor_groups {
                        let end_g = num_groups.min(g + shared_span[g]);
                        let c_r = (group_anchor_comp[g] * 100 / mean_ac).clamp(45, 180);
                        let l_r = (group_anchor_lossless[g] * 100 / mean_al).clamp(45, 180);
                        let gop_scale = ((c_r * 2 + l_r) / 3).clamp(50, 175);
                        let end_f = (end_g * g_step).min(plan.frames.len());
                        for a in &mut plan.frames[g * g_step..end_f] {
                            if a.weight > 0 {
                                a.weight = (a.weight * gop_scale / 100).max(8);
                            }
                        }
                    }
                }
                plan.weights = plan.frames.iter().map(|a| a.weight).sum();
            }
            Some(plan)
        } else {
            None
        };
        let room = target
            .checked_sub(overhead + 8 * n)
            .ok_or_else(|| invalid("bitrate is too small for the clip header and packet index"))?;
        if mode == RateMode::Cbr && room.div_ceil(n) > u64::from(KEY_SHARED - 5) {
            return Err(invalid("CBR frame exceeds packet size limit"));
        }
        let lossy_vbr = plan
            .as_ref()
            .is_some_and(|p| u128::from(target) * 100 < u128::from(p.lossless.bytes) * 80);
        let fill_cap = mode == RateMode::Cbr;
        let mut weight = plan.as_ref().map_or(0, |p| p.weights);
        let mut remaining_minimum = plan.as_ref().map_or(0, |p| p.minimum);
        let mut remaining_lossless = plan.as_ref().map_or(0, |p| p.lossless_bytes);
        let mut surplus = room.checked_sub(remaining_minimum).ok_or_else(|| {
            invalid("bitrate budget cannot preserve the required picture and alpha data")
        })?;
        let mut previous = Vec::new();
        let mut last_key = Vec::new();
        let mut key_frame = 0u32;
        let mut report = RateReport {
            bytes: overhead,
            ..Default::default()
        };
        let mut offset = HEADER_BYTES;
        let mut index = Vec::with_capacity(info.groups());
        ClipInfo {
            drop_bits: ADAPTIVE_QUANTIZATION,
            ..info
        }
        .write(out)?;
        for i in 0..info.frames {
            input.read_exact(&mut pixels)?;
            let key = i.is_multiple_of(info.key_interval);
            if key {
                index.push(offset);
            }
            let cap = if let Some(p) = &plan {
                let a = &p.frames[i as usize];
                let extra = if weight == 0 {
                    0
                } else {
                    (u128::from(surplus) * u128::from(a.weight) / u128::from(weight)) as u64
                };
                let mut cap = a.minimum + extra;
                // A nearly affordable lossless picture can keep many following
                // residuals small. Spend at most the unreserved balance and
                // continue this preference only while the remaining deficit is small.
                if a.lossless_bytes > 0
                    && u128::from(surplus + remaining_minimum) * 100
                        >= u128::from(remaining_lossless) * 96
                {
                    cap = cap
                        .max(a.lossless_bytes + 1 + a.lossless_bytes / 20)
                        .min(a.minimum + surplus);
                }
                weight -= a.weight;
                remaining_minimum -= a.minimum;
                remaining_lossless -= a.lossless_bytes;
                cap.min(u64::from(KEY_SHARED - 5))
            } else {
                // Quotient and remainder keep the rational schedule exact without overflow.
                let i = u64::from(i);
                room / n + ((room % n) * (i + 1)) / n - ((room % n) * i) / n
            };
            let must_anchor = key
                && plan.as_ref().is_some_and(|p| {
                    !p.frames[i as usize].shared_candidate
                        && (i + info.key_interval) < info.frames
                        && p.frames[(i + info.key_interval) as usize].shared_candidate
                });
            let choice = if key {
                let back = (i - key_frame) / info.key_interval;
                let ref_key = if must_anchor { &[][..] } else { &last_key[..] };
                self.select_key(&pixels, ref_key, back, cap as usize, lossy_vbr, fill_cap)?
            } else {
                self.select(&pixels, &previous, cap as usize, lossy_vbr, fill_cap)?
            };
            let used = choice.body.len() as u64;
            let padding = if mode == RateMode::Cbr { cap - used } else { 0 };
            let length = (4 + used + padding) as u32;
            out.write_all(&length.to_le_bytes())?;
            out.write_all(&(used as u32).to_le_bytes())?;
            out.write_all(&choice.body)?;
            write_padding(out, padding)?;
            let slot = 4 + u64::from(length);
            offset += slot;
            report.record(slot, used);
            report.padding_bytes += padding;
            report.exact_frames += u32::from(choice.pixels == pixels);
            report.grid_frames += u32::from(choice.body.first() == Some(&adaptive::GRID));
            report.cosine_frames +=
                u32::from(matches!(choice.body.first(), Some(&adaptive::COSINE)));
            report.region_frames += u32::from(choice.body.first() == Some(&adaptive::REGIONS));
            report.held_frames += u32::from(choice.body.is_empty());
            if let Some(p) = &plan {
                surplus = surplus + p.frames[i as usize].minimum - used;
            }
            if key && choice.body.first() != Some(&adaptive::SHARED_KEY) {
                last_key.clear();
                last_key.extend_from_slice(&choice.pixels);
                key_frame = i;
            }
            previous = choice.pixels;
        }
        for pos in index {
            out.write_all(&pos.to_le_bytes())?;
        }
        out.flush()?;
        Ok(report)
    }

    fn select_key(
        &mut self,
        source: &[u8],
        last_key: &[u8],
        back: u32,
        cap: usize,
        lossy_vbr: bool,
        fill_cap: bool,
    ) -> io::Result<Choice> {
        let best_intra = self.select(source, &[], cap, lossy_vbr, fill_cap)?;
        let intra_err = best_intra.error;
        let intra_len = best_intra.body.len();
        let mut best = Some(best_intra);
        if self.raw_keys || last_key.is_empty() || back == 0 {
            return Ok(best.unwrap());
        }
        let mut prefix = vec![adaptive::SHARED_KEY];
        varint(&mut prefix, u64::from(back));
        if prefix.len() > cap {
            return Ok(best.unwrap());
        }
        consider(
            &mut best,
            source,
            last_key.to_vec(),
            prefix.clone(),
            self.info.color,
        );
        if best.as_ref().is_some_and(|c| c.error == 0) {
            return Ok(best.unwrap());
        }
        if prefix.len() < cap
            && can_patch_lossy_key(source, last_key, self.info)
            && let Ok(delta) = self.select(source, last_key, cap - prefix.len(), lossy_vbr, fill_cap)
            && !delta.body.is_empty()
        {
            let mut body = prefix;
            body.extend_from_slice(&delta.body);
            let total_len = body.len();
            if delta.error == 0
                || delta.error * 100 < intra_err * 88
                || (delta.error <= intra_err && total_len * 100 < intra_len * 80)
            {
                save_choice(&mut best, delta.pixels, body, delta.error);
            }
        }
        Ok(best.unwrap())
    }

    fn select(
        &mut self,
        source: &[u8],
        old: &[u8],
        cap: usize,
        lossy_vbr: bool,
        fill_cap: bool,
    ) -> io::Result<Choice> {
        let info = self.info;
        let key = old.is_empty();
        if !key && source == old {
            return Ok(Choice {
                body: Vec::new(),
                pixels: old.to_vec(),
                error: 0,
            });
        }
        let pan = if key {
            (0, 0)
        } else {
            let pan = choose_pan(source, old, info);
            if pan == (0, 0) {
                super::motion::choose_lossy_pan(source, old, info)
            } else {
                pan
            }
        };
        let mut best = None;
        self.previous.clear();
        self.previous.extend_from_slice(old);
        if !key {
            translate(&mut self.previous, info, pan.0, pan.1)?;
        }
        // Try exact samples first. Finer full-resolution levels compete when
        // the coarse packet fits. Each candidate reads the actual reconstruction.
        for q in [0, 4, 2, 1, 3] {
            let recon = quantize(source, info.color, q);
            self.info.drop_bits = q;
            self.blocks.info.drop_bits = q;
            self.held = None;
            self.group.clear();
            self.compress_picture(&recon, key, pan, None);
            let q0_pct = if key { 88 } else { 65 };
            if self.packet.len() < cap {
                if q == 0 && lossy_vbr && cap > 8192 && self.packet.len() * 100 > cap * q0_pct {
                    continue;
                }
                let mut body = vec![q];
                body.extend_from_slice(&self.packet);
                consider(&mut best, source, recon.into_owned(), body, info.color);
                if best.as_ref().is_some_and(|c| c.error == 0) {
                    return Ok(best.unwrap());
                }
            } else if q == 4 {
                break;
            }
        }
        let alpha = search::alpha_payload(source, old, info);
        let mut pictures = PictureSearch {
            source,
            old,
            info,
            alpha: &alpha,
            cap,
            scratch: Vec::new(),
        };
        if !key && alpha == [0] {
            consider(&mut best, source, old.to_vec(), Vec::new(), info.color);
        } else if !key && alpha.len() < cap {
            pictures.compare(&mut best, adaptive::KEEP_RGB, &[])?;
        }
        let prefix = 1 + alpha.len();
        if prefix + 4 <= cap {
            pictures.compare(
                &mut best,
                adaptive::SOLID,
                &search::solid(source, info.color),
            )?;
        }
        if prefix + 8 <= cap {
            let search =
                adaptive::CosineSearch::new(source, old, info, pan, self.residuals, cap - prefix)?;
            if let Some(data) = search.fit_budget(cap - prefix, fill_cap) {
                pictures.compare(&mut best, adaptive::COSINE, &data)?;
            }
            if !key && search::scene_change(source, old, info) {
                let intra =
                    adaptive::CosineSearch::new(source, &[], info, (0, 0), false, cap - prefix)?;
                if let Some(mut data) = intra.fit_budget(cap - prefix, fill_cap) {
                    data[2] = (data[2] & !3) | 2;
                    pictures.compare(&mut best, adaptive::COSINE, &data)?;
                }
            }
        }
        let px_count = u64::from(info.width) * u64::from(info.height);
        let alpha_scale = if info.color == Color::Srgb8 { 256u64 } else { 87040u64 };
        let high_err = best
            .as_ref()
            .is_none_or(|b| b.error > px_count * alpha_scale * 24);
        if prefix + 30 <= cap
            && best.as_ref().is_none_or(|b| b.error > 0)
            && (high_err || has_flat_runs(source, info))
        {
            let regions = adaptive::RegionSearch::new(source, info);
            for (q, coherent) in [(0, false), (3, false), (0, true)] {
                if let Some(data) = regions.packet(cap - prefix, q, coherent) {
                    pictures.compare(&mut best, adaptive::REGIONS, &data)?;
                }
            }
        }
        if prefix + 7 <= cap && high_err {
            let (w, h) = (info.width as usize, info.height as usize);
            let extent = w.max(h);
            for q in [0, 2, 4] {
                let (mut lo, mut hi) = (1, extent);
                let mut candidate = None;
                while lo <= hi {
                    let mid = lo + (hi - lo) / 2;
                    let gw = ((w * mid + extent / 2) / extent).max(1);
                    let gh = ((h * mid + extent / 2) / extent).max(1);
                    if let Some(grid) = search::grid(source, old, info, gw, gh, q, cap - prefix) {
                        candidate = Some(grid);
                        lo = mid + 1;
                    } else {
                        hi = mid - 1;
                    }
                }
                if let Some(grid) = candidate {
                    pictures.compare(&mut best, adaptive::GRID, &grid)?;
                }
            }
        }
        best.ok_or_else(|| invalid("frame budget cannot encode a key picture or its exact alpha"))
    }
}

fn minimum(key: bool, alpha: &[u8]) -> u64 {
    if key {
        5 + alpha.len() as u64
    } else if alpha == [0] {
        0
    } else {
        1 + alpha.len() as u64
    }
}

struct Choice {
    body: Vec<u8>,
    pixels: Vec<u8>,
    error: u64,
}

fn consider(
    best: &mut Option<Choice>,
    source: &[u8],
    pixels: Vec<u8>,
    body: Vec<u8>,
    color: Color,
) {
    let error = if pixels == source {
        0
    } else {
        search::distortion(source, &pixels, color)
    };
    save_choice(best, pixels, body, error);
}

fn save_choice(best: &mut Option<Choice>, pixels: Vec<u8>, body: Vec<u8>, error: u64) {
    if best
        .as_ref()
        .is_none_or(|c| (error, body.len()) < (c.error, c.body.len()))
    {
        *best = Some(Choice {
            body,
            pixels,
            error,
        });
    }
}

struct PictureSearch<'a> {
    source: &'a [u8],
    old: &'a [u8],
    info: ClipInfo,
    alpha: &'a [u8],
    cap: usize,
    scratch: Vec<u8>,
}
impl PictureSearch<'_> {
    fn compare(&mut self, best: &mut Option<Choice>, kind: u8, data: &[u8]) -> io::Result<()> {
        let mut body = Vec::with_capacity(1 + self.alpha.len() + data.len());
        body.push(kind);
        body.extend_from_slice(self.alpha);
        body.extend_from_slice(data);
        let key = self.old.is_empty();
        let mut pixels = if key {
            vec![0; self.source.len()]
        } else {
            self.old.to_vec()
        };
        let mut payload = (&body[1..]).take((body.len() - 1) as u64);
        adaptive::decode(
            kind,
            &mut payload,
            self.info,
            &mut pixels,
            key,
            &mut self.scratch,
        )?;
        let mut error = search::distortion(self.source, &pixels, self.info.color);
        if kind == adaptive::REGIONS
            && let Some(mask) =
                adaptive::repairs(self.source, &pixels, self.info, self.cap + 1 - body.len())
        {
            let mut repaired = pixels.clone();
            adaptive::read_repairs(&mut &mask[..], self.info, repaired.as_chunks_mut::<4>().0)?;
            let score = search::distortion(self.source, &repaired, self.info.color);
            if score < error {
                body.pop();
                body.extend(mask);
                pixels = repaired;
                error = score;
            }
        }
        save_choice(best, pixels, body, error);
        Ok(())
    }
}

fn write_padding(out: &mut impl Write, mut bytes: u64) -> io::Result<()> {
    const ZERO: [u8; 16384] = [0; 16384];
    while bytes > 0 {
        let n = bytes.min(ZERO.len() as u64) as usize;
        out.write_all(&ZERO[..n])?;
        bytes -= n as u64;
    }
    Ok(())
}
