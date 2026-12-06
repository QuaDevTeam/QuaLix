//! Rate-distortion encoder for QLX adaptive cosine pictures.
use super::super::{layout, put_rgb, rgb, search::distortion};
use super::coder::{
    CTX_AQ, CTX_BLK_MODE, CTX_BLK_SKIP, CTX_CBF, CTX_CCC, CTX_CCC_COLOR, CTX_CCC_MAP, CTX_CCC_REM,
    CTX_CCC_SAME, CTX_CFL_ON, CTX_CHROMA_ACT, CTX_DC, CTX_IBC_DX, CTX_IBC_DY, CTX_IBC_KEEP,
    CTX_LAST_K, CTX_LAST_NZ, CTX_MB_MODE, CTX_MB_SKIP, Writer,
};
use super::filter::{BLK_CODED, BLK_IS16, deblock, fit_wiener, wiener};
use super::intra::{IntraMode, copy_ibc, est_mode_bits, predict, valid_ibc, write_mode};
use super::motion::{self, MotionBlock};
use super::transform::{
    NB4, NB8, NB16, SCAN4, SCAN8, SCAN16, forward4, forward8, forward16, inverse4, inverse8,
    inverse16,
};
use super::{
    DcRow, aq_step, ccc_ref_rgb, ccc_step, est_cfl_alpha_bits, gt1_ctx, gt2_ctx, level, rem_ctx,
    sig_ctx, spacing, write_cfl_alpha,
};
use crate::{ClipInfo, Color};
use std::io;

const CH_WEIGHT: [u64; 3] = [26, 4, 6];
const IBC_BUCKETS: usize = 16384;

#[inline(always)]
fn sample_rgb(p: &[u8; 4], bits: u32, mask: u32) -> [u32; 3] {
    if bits == 8 {
        [u32::from(p[0]), u32::from(p[1]), u32::from(p[2])]
    } else {
        rgb(p, bits, mask)
    }
}

#[allow(clippy::too_many_arguments)]
fn luma_var_8bit(
    px: &[[u8; 4]],
    w: usize,
    bits: u32,
    mask: u32,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    step_px: usize,
) -> i64 {
    let mut sum = 0i64;
    let mut sum2 = 0i64;
    let mut cnt = 0i64;
    let sh = bits - 6;
    for y in (by..by + bh).step_by(step_px) {
        for x in (bx..bx + bw).step_by(step_px) {
            let [r, g, b] = sample_rgb(&px[y * w + x], bits, mask);
            let l = i64::from(r + 2 * g + b) >> sh;
            sum += l;
            sum2 += l * l;
            cnt += 1;
        }
    }
    (sum2 - (sum * sum) / cnt.max(1)).max(0) / cnt.max(1)
}

#[inline(always)]
fn px_dist(act: [u32; 3], rec: [u32; 3], transparent: bool) -> u64 {
    let d0 = act[0] as i64 - rec[0] as i64;
    let d1 = act[1] as i64 - rec[1] as i64;
    let d2 = act[2] as i64 - rec[2] as i64;
    let dy = (d0 + 2 * d1 + d2) >> 2;
    let e = (4 * (d0 * d0 + d1 * d1 + d2 * d2) + dy * dy) as u64 * 32;
    if transparent { e >> 6 } else { e }
}

#[allow(clippy::too_many_arguments)]
fn block_skip_dist(
    s: &[[u8; 4]],
    recon: &[[u8; 4]],
    w: usize,
    bits: u32,
    mask: u32,
    color: Color,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
) -> u64 {
    if color == Color::Srgb8 {
        return crate::simd::block_skip_dist_srgb8(s, recon, w, bx, by, bw, bh);
    }
    let mut dist = 0u64;
    for j in 0..bh {
        for i in 0..bw {
            let idx = (by + j) * w + bx + i;
            let sp = &s[idx];
            let act = sample_rgb(sp, bits, mask);
            let rec = sample_rgb(&recon[idx], bits, mask);
            dist += px_dist(act, rec, super::super::alpha(sp, color) == 0);
        }
    }
    dist
}

#[inline(always)]
fn to_ycocg(a: [u32; 3], b: [u32; 3]) -> [i32; 3] {
    let dr = a[0] as i32 - b[0] as i32;
    let dg = a[1] as i32 - b[1] as i32;
    let db = a[2] as i32 - b[2] as i32;
    let co = dr - db;
    let t = db + (co >> 1);
    let cg = dg - t;
    let y = t + (cg >> 1);
    [y, co, cg]
}

struct PlaneQuant<const NN: usize> {
    q: [i32; NN],
    last: usize,
    dc_q: i32,
    alpha: i32,
    cbf: bool,
    dequant: [i32; NN],
    spatial: [i32; NN],
    rate_q8: u32,
}

#[allow(clippy::large_enum_variant)]
enum Tx8Planes {
    B8([PlaneQuant<64>; 3]),
    B4 {
        y: [PlaneQuant<16>; 4],
        y_len: usize,
        co: PlaneQuant<64>,
        cg: PlaneQuant<64>,
    },
}

impl Tx8Planes {
    fn y_last(&self) -> usize {
        match self {
            Self::B8(pqs) => pqs[0].last,
            Self::B4 { y, .. } => y[0].last,
        }
    }
    fn any_coded(&self) -> bool {
        match self {
            Self::B8(pqs) => pqs.iter().any(|p| p.cbf || p.alpha != 0),
            Self::B4 { y, y_len, co, cg } => {
                y[..*y_len].iter().any(|p| p.cbf || p.alpha != 0)
                    || co.cbf
                    || co.alpha != 0
                    || cg.cbf
                    || cg.alpha != 0
            }
        }
    }
}

fn quantize_plane_fast<const NN: usize>(
    raw: &[i32; NN],
    c: usize,
    tx_idx: usize,
    step: i32,
    dc_pred: i32,
    cfl_y: Option<(&[i32], usize)>,
) -> PlaneQuant<NN> {
    let nn = NN;
    let dc_s = spacing(step, c, true);
    let ac_s = spacing(step, c, false);
    let mut best_alpha = 0i32;
    if let Some((y_coeffs, last_y)) = cfl_y
        && last_y > 0
    {
        let scan = if tx_idx == 1 { &SCAN8[..] } else { &SCAN16[..] };
        let mut num = 0i64;
        let mut den = 0i64;
        for (i, &pos) in scan.iter().enumerate().take(last_y + 1).skip(1) {
            let yv = i64::from(y_coeffs[usize::from(pos)]);
            num += i64::from(raw[i]) * yv;
            den += yv * yv;
        }
        if den > 0 {
            best_alpha = ((num * 8 + if num >= 0 { den / 2 } else { -den / 2 }) / den)
                .clamp(-8, 8) as i32;
        }
    }

    let mut q = [0i32; NN];
    let mut dequant = [0i32; NN];
    let dc_mul = (1u32 << 20).div_ceil(dc_s as u32);
    let dc_bias = (dc_s / 2) as u32;
    let ac_mul = (1u32 << 20).div_ceil(ac_s as u32);

    let dc_k = (((raw[0].unsigned_abs() + dc_bias) as u64 * u64::from(dc_mul)) >> 20) as i32;
    let dc_q = if raw[0] < 0 { -dc_k } else { dc_k };
    q[0] = dc_q;
    dequant[0] = level(dc_q, dc_s).unwrap_or(0);

    let scan = match tx_idx {
        0 => &SCAN4[..],
        1 => &SCAN8[..],
        _ => &SCAN16[..],
    };
    let low_lim = match tx_idx {
        0 => 3,
        1 => 5,
        _ => 9,
    };
    let shift_y = tx_idx + 2;
    let mask_x = (1usize << shift_y) - 1;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut last = 0usize;
    let mut has_ac = false;
    let mut zero_run = 0usize;
    for i in 1..nn {
        let pos = usize::from(scan[i]);
        let pred_cfl = if best_alpha != 0 {
            if let Some((y_coeffs, last_y)) = cfl_y {
                if i <= last_y {
                    (best_alpha * y_coeffs[pos] + 4) >> 3
                } else {
                    0
                }
            } else {
                0
            }
        } else {
            0
        };
        let res = raw[i] - pred_cfl;
        let ac_bias = if i <= low_lim {
            (ac_s * 3 / 10) as u32
        } else {
            (ac_s / 5) as u32
        };
        let k = (((res.unsigned_abs() + ac_bias) as u64 * u64::from(ac_mul)) >> 20) as i32;
        if k != 0 && !(i > 12 && zero_run >= 6 && k == 1) {
            let signed_k = if res < 0 { -k } else { k };
            q[i] = signed_k;
            let dq = level(signed_k, ac_s).unwrap_or(0) + pred_cfl;
            dequant[pos] = dq;
            if dq != 0 {
                max_x = max_x.max(pos & mask_x);
                max_y = max_y.max(pos >> shift_y);
            }
            last = i;
            has_ac = true;
            zero_run = 0;
        } else {
            zero_run += 1;
            if pred_cfl != 0 {
                dequant[pos] = pred_cfl;
                max_x = max_x.max(pos & mask_x);
                max_y = max_y.max(pos >> shift_y);
            }
        }
    }
    let cfl_last = if best_alpha != 0 {
        cfl_y.map_or(0, |v| v.1)
    } else {
        0
    };
    let cbf = dc_q != 0 || has_ac;
    if !cbf && best_alpha == 0 {
        return PlaneQuant {
            q,
            last: 0,
            dc_q: 0,
            alpha: 0,
            cbf: false,
            dequant,
            spatial: [0; NN],
            rate_q8: 256,
        };
    }

    let mut spatial = dequant;
    let eff_last = last.max(cfl_last);
    match tx_idx {
        0 => inverse4(spatial.as_mut_slice().try_into().unwrap(), eff_last),
        1 => inverse8(spatial.as_mut_slice().try_into().unwrap(), max_x, max_y),
        _ => inverse16(spatial.as_mut_slice().try_into().unwrap(), max_x, max_y),
    }
    let nz = q[1..=last].iter().filter(|&&v| v != 0).count() as u32;
    let rate_q8 = (if cbf {
        (1 + (dc_q - dc_pred).unsigned_abs().max(1).ilog2()) * 256 + nz * 400 + (last as u32) * 100
    } else {
        256
    }) + if best_alpha != 0 { 768 } else { 0 };
    PlaneQuant {
        q,
        last,
        dc_q,
        alpha: best_alpha,
        cbf,
        dequant,
        spatial,
        rate_q8,
    }
}

#[allow(clippy::too_many_arguments)]
fn quantize_plane_rdoq<const NN: usize>(
    raw: &[i32; NN],
    c: usize,
    tx_idx: usize,
    step: i32,
    dc_pred: i32,
    cfl_y: Option<(&[i32], usize)>,
    w: &Writer,
    lambda_4x: u64,
    subtle_tex: bool,
) -> PlaneQuant<NN> {
    let nn = NN;
    let t = usize::from(c != 0);
    let dc_s = spacing(step, c, true);
    let ac_s = spacing(step, c, false);
    let wt = CH_WEIGHT[c];
    let plane_lambda = lambda_4x;
    let scan = match tx_idx {
        0 => &SCAN4[..],
        1 => &SCAN8[..],
        _ => &SCAN16[..],
    };
    let nbs = match tx_idx {
        0 => &NB4[..],
        1 => &NB8[..],
        _ => &NB16[..],
    };

    // Estimate CfL alpha when enabled
    let mut best_alpha = 0i32;
    let cfl_last = if let Some((y_coeffs, last_y)) = cfl_y {
        if last_y > 0 {
            let mut num = 0i64;
            let mut den = 0i64;
            for (i, &pos) in scan.iter().enumerate().take(last_y + 1).skip(1) {
                let yv = i64::from(y_coeffs[usize::from(pos)]);
                num += i64::from(raw[i]) * yv;
                den += yv * yv;
            }
            if den > 0 {
                let cand = ((num * 8 + if num >= 0 { den / 2 } else { -den / 2 }) / den)
                    .clamp(-8, 8) as i32;
                if cand != 0 {
                    // Verify CfL actually improves RD cost over alpha=0
                    let mut d0 = 0i64;
                    let mut d1 = 0i64;
                    for (i, &pos) in scan.iter().enumerate().take(last_y + 1).skip(1) {
                        let r0 = i64::from(raw[i]);
                        let r1 = r0 - i64::from((cand * y_coeffs[usize::from(pos)] + 4) >> 3);
                        d0 += r0 * r0;
                        d1 += r1 * r1;
                    }
                    let saving = (d0 - d1) * wt as i64;
                    let cfl_bits = w.est_bit(CTX_CFL_ON + c - 1, true) + est_cfl_alpha_bits(w, cand);
                    if saving > ((lambda_4x * u64::from(cfl_bits)) >> 8) as i64 {
                        best_alpha = cand;
                    }
                }
            }
            if best_alpha != 0 { last_y } else { 0 }
        } else {
            0
        }
    } else {
        0
    };

    // 1. Optimal DC quantization (compare dc_q vs dc_q - sign vs 0)
    let dc_max = (4 * 65536 + 1) / dc_s as u32;
    let dc_cand = (((raw[0].unsigned_abs() + (dc_s / 2) as u32) / dc_s as u32).min(dc_max)) as i32;
    let dc_signed = if raw[0] < 0 { -dc_cand } else { dc_cand };
    let dc_lambda = (plane_lambda * 3 + 2) >> 2;
    let mut best_dc = 0i32;
    let mut best_dc_cost = u64::MAX;
    for cand in [0, dc_signed, dc_signed - dc_signed.signum()] {
        if cand.unsigned_abs() > dc_max {
            continue;
        }
        let rec = cand * dc_s;
        let err = (i64::from(raw[0]) - i64::from(rec)).pow(2) as u64 * wt;
        let bits = w.est_signed(CTX_DC + 6 * c, cand - dc_pred);
        let cost = err + ((dc_lambda * u64::from(bits)) >> 8);
        if cost < best_dc_cost {
            best_dc_cost = cost;
            best_dc = cand;
        }
    }

    // 2. Per-coefficient RDOQ + optimal last truncation
    let mut q = [0i32; NN];
    let mut d_zero = [0u64; 256];
    let mut d_coded = [0u64; 256];
    let mut r_coded = [0u32; 256];
    let mut r_zero = [0u32; 256];
    let mut sig_arr = [0u8; 256];
    let mut prev_sig = 0usize;
    let mut prev_gt1 = 0usize;

    let ac_mul = (1u32 << 20).div_ceil(ac_s as u32);
    let ac_max = (4 * 65536 + 1) / ac_s as u32;
    let low_lim = match tx_idx {
        0 => 3,
        1 => 5,
        _ => 9,
    };
    let mut last_nz = 0usize;

    for i in 1..nn {
        let pos = usize::from(scan[i]);
        let pred_cfl = if best_alpha != 0 && i <= cfl_last {
            (best_alpha * cfl_y.unwrap().0[pos] + 4) >> 3
        } else {
            0
        };
        let res = raw[i] - pred_cfl;
        let err0 = i64::from(res).pow(2) as u64 * wt;
        d_zero[i] = err0;

        let nb = nbs[i];
        let has_nb = usize::from(sig_arr[usize::from(nb[0])] | sig_arr[usize::from(nb[1])]);
        let sc = sig_ctx(t, tx_idx, i, prev_sig, has_nb);
        let r0 = w.est_bit(sc, false);
        r_zero[i] = r0;

        let k0 = (((res.unsigned_abs() + (ac_s * 3 / 4) as u32) as u64 * u64::from(ac_mul)) >> 20)
            as i32;
        if k0 == 0 {
            prev_sig = 0;
            prev_gt1 = 0;
            continue;
        }
        let mid_lim = match tx_idx {
            0 => 7,
            1 => 20,
            _ => 48,
        };
        let base_lambda = if i <= low_lim {
            (plane_lambda * 3 + 2) >> 2
        } else if i <= mid_lim {
            (plane_lambda * 7 + 4) >> 3
        } else {
            plane_lambda
        };
        let ac_lambda = if subtle_tex && c == 0 && i <= mid_lim && res.unsigned_abs() * 2 > ac_s as u32 {
            (base_lambda * 11 / 16).max(1)
        } else {
            base_lambda
        };
        let k_signed = if res < 0 { -k0 } else { k0 };
        let mut chosen_k = 0i32;
        let mut chosen_err = err0;
        let mut chosen_rate = r0;
        let mut chosen_rd = err0 + ((ac_lambda * u64::from(r0)) >> 8);
        let sig_rate = w.est_bit(sc, true);
        let g1_ctx = gt1_ctx(t, i, prev_gt1, has_nb);
        let g2_ctx = gt2_ctx(t, i, has_nb);
        let rm_ctx = rem_ctx(t, i);

        for cand in [k_signed, k_signed - k_signed.signum()] {
            let m = cand.unsigned_abs();
            if m == 0 || m > ac_max {
                continue;
            }
            let rec = cand * ac_s;
            let err = (i64::from(res) - i64::from(rec)).pow(2) as u64 * wt;
            let mag_rate = if m == 1 {
                w.est_bit(g1_ctx, false)
            } else if m == 2 {
                w.est_bit(g1_ctx, true) + w.est_bit(g2_ctx, false)
            } else {
                w.est_bit(g1_ctx, true) + w.est_bit(g2_ctx, true) + w.est_uint(rm_ctx, m - 3)
            };
            let rate = sig_rate + mag_rate + 256; // +1 sign bit
            let rd = err + ((ac_lambda * u64::from(rate)) >> 8);
            if rd < chosen_rd {
                chosen_rd = rd;
                chosen_k = cand;
                chosen_err = err;
                chosen_rate = rate;
            }
        }
        if chosen_k != 0 {
            q[i] = chosen_k;
            d_coded[i] = chosen_err;
            r_coded[i] = chosen_rate;
            sig_arr[i] = 1;
            prev_sig = 1;
            prev_gt1 = usize::from(chosen_k.unsigned_abs() > 1);
            last_nz = i;
        } else {
            prev_sig = 0;
            prev_gt1 = 0;
        }
    }

    // 3. Optimal `last` truncation across nonzero coefficients
    let struct_lambda = (plane_lambda * 7 + 4) >> 3;
    let has_strict_mse = (1..=last_nz).any(|i| q[i] != 0 && d_coded[i] < d_zero[i]);
    let eff_struct_lambda = if subtle_tex && c == 0 && has_strict_mse {
        (struct_lambda * 11 / 16).max(1)
    } else {
        struct_lambda
    };
    let mut best_last = 0usize;
    let last_nz_ctx = CTX_LAST_NZ + t * 3 + tx_idx;
    let est_last_bits = |last: usize| -> u32 {
        if last == 0 {
            return w.est_bit(last_nz_ctx, false);
        }
        let max_k = match tx_idx {
            0 => 3,
            1 => 5,
            _ => 7,
        };
        let k_base = CTX_LAST_K + (t * 3 + tx_idx) * 8;
        let k = (usize::BITS - last.leading_zeros() - 1) as usize;
        let mut bits = w.est_bit(last_nz_ctx, true) + ((k as u32) << 8);
        for j in 0..k {
            bits += w.est_bit(k_base + j, true);
        }
        if k < max_k {
            bits += w.est_bit(k_base + k, false);
        }
        bits
    };

    if last_nz > 0 {
        let mut sum_d: u64 = d_zero[1..nn].iter().sum();
        let mut sum_r: u32 = est_last_bits(0);
        let mut best_rd = sum_d + ((eff_struct_lambda * u64::from(sum_r)) >> 8);
        let mut cum_sig_r: u32 = 0;
        let mut prev_s = 0usize;
        for i in 1..=last_nz {
            if q[i] != 0 {
                sum_d = sum_d + d_coded[i] - d_zero[i];
                // At i == last, sig bit is implicit (subtract sig_bit vs r_coded)
                let nb = nbs[i];
                let has_nb = usize::from(sig_arr[usize::from(nb[0])] | sig_arr[usize::from(nb[1])]);
                let implicit_save = w.est_bit(sig_ctx(t, tx_idx, i, prev_s, has_nb), true);
                let total_r = cum_sig_r + r_coded[i] - implicit_save + est_last_bits(i);
                let rd = sum_d + ((eff_struct_lambda * u64::from(total_r)) >> 8);
                if rd < best_rd {
                    best_rd = rd;
                    best_last = i;
                    sum_r = total_r;
                }
                cum_sig_r += r_coded[i];
                prev_s = 1;
            } else {
                cum_sig_r += r_zero[i];
                prev_s = 0;
            }
        }
        let _ = sum_r;
        for v in &mut q[best_last + 1..] {
            *v = 0;
        }
    }

    // 4. Decide `cbf = 0` vs `cbf = 1`
    let dc_zero_err = i64::from(raw[0]).pow(2) as u64 * wt;
    let ac_zero_err: u64 = d_zero[1..nn].iter().sum();
    let zero_plane_err = dc_zero_err + ac_zero_err;
    let cbf_ctx = CTX_CBF + 4 * t + tx_idx;
    let cfl_bits = if cfl_y.is_some() && cfl_last > 0 {
        w.est_bit(CTX_CFL_ON + c - 1, best_alpha != 0)
            + if best_alpha != 0 {
                est_cfl_alpha_bits(w, best_alpha)
            } else {
                0
            }
    } else {
        0
    };
    let dc_rec_err =
        (i64::from(raw[0]) - i64::from(level(best_dc, dc_s).unwrap_or(0))).pow(2) as u64 * wt;
    let keep_strict = (best_dc != 0 && dc_rec_err < dc_zero_err)
        || (1..=best_last).any(|i| q[i] != 0 && d_coded[i] < d_zero[i]);
    let cbf_lambda = if subtle_tex && c == 0 && keep_strict {
        (struct_lambda * 11 / 16).max(1)
    } else {
        struct_lambda
    };
    let rate_no_cbf = w.est_bit(cbf_ctx, false) + cfl_bits;
    let rd_no_cbf = zero_plane_err + ((cbf_lambda * u64::from(rate_no_cbf)) >> 8);

    let mut coded_err = dc_rec_err;
    let mut coded_rate =
        w.est_bit(cbf_ctx, true) + w.est_signed(CTX_DC + 6 * c, best_dc - dc_pred) + cfl_bits + est_last_bits(best_last);
    for i in 1..=best_last {
        if q[i] != 0 {
            coded_err += d_coded[i];
            coded_rate += r_coded[i];
        } else {
            coded_err += d_zero[i];
            coded_rate += r_zero[i];
        }
    }
    coded_err += d_zero[best_last + 1..nn].iter().sum::<u64>();
    let rd_coded = coded_err + ((cbf_lambda * u64::from(coded_rate)) >> 8);

    let use_cbf = (best_dc != 0 || best_last > 0) && rd_coded < rd_no_cbf;
    let (final_dc, final_last, final_cbf, rate_q8) = if use_cbf {
        q[0] = best_dc;
        (best_dc, best_last, true, coded_rate)
    } else {
        q.fill(0);
        (0, 0, false, rate_no_cbf)
    };

    let shift_y = tx_idx + 2;
    let mask_x = (1usize << shift_y) - 1;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut dequant = [0i32; NN];
    if final_cbf {
        dequant[0] = level(final_dc, dc_s).unwrap_or(0);
        for (i, &pos) in scan.iter().enumerate().take(final_last + 1).skip(1) {
            if q[i] != 0 {
                let pi = usize::from(pos);
                let dq = level(q[i], ac_s).unwrap_or(0);
                dequant[pi] = dq;
                if dq != 0 {
                    max_x = max_x.max(pi & mask_x);
                    max_y = max_y.max(pi >> shift_y);
                }
            }
        }
    }
    if best_alpha != 0 {
        let y_coeffs = cfl_y.unwrap().0;
        for &pos in &scan[1..=cfl_last] {
            let pi = usize::from(pos);
            let v = dequant[pi] + ((best_alpha * y_coeffs[pi] + 4) >> 3);
            dequant[pi] = v;
            if v != 0 {
                max_x = max_x.max(pi & mask_x);
                max_y = max_y.max(pi >> shift_y);
            }
        }
    }
    let eff_last = final_last.max(cfl_last);
    let mut spatial = dequant;
    if final_cbf || best_alpha != 0 {
        match tx_idx {
            0 => inverse4(spatial.as_mut_slice().try_into().unwrap(), eff_last),
            1 => inverse8(spatial.as_mut_slice().try_into().unwrap(), max_x, max_y),
            _ => inverse16(spatial.as_mut_slice().try_into().unwrap(), max_x, max_y),
        }
    }

    PlaneQuant {
        q,
        last: final_last,
        dc_q: final_dc,
        alpha: best_alpha,
        cbf: final_cbf,
        dequant,
        spatial,
        rate_q8,
    }
}

fn write_plane<const NN: usize>(
    w: &mut Writer,
    c: usize,
    tx_idx: usize,
    dc_pred: i32,
    has_cfl_option: bool,
    pq: &PlaneQuant<NN>,
) {
    let t = usize::from(c != 0);
    w.bit(CTX_CBF + 4 * t + tx_idx, pq.cbf);
    if !pq.cbf {
        if has_cfl_option {
            w.bit(CTX_CFL_ON + c - 1, pq.alpha != 0);
            if pq.alpha != 0 {
                write_cfl_alpha(w, pq.alpha);
            }
        }
        return;
    }
    w.signed(CTX_DC + 6 * c, pq.dc_q - dc_pred);
    if has_cfl_option {
        w.bit(CTX_CFL_ON + c - 1, pq.alpha != 0);
        if pq.alpha != 0 {
            write_cfl_alpha(w, pq.alpha);
        }
    }
    w.bit(CTX_LAST_NZ + t * 3 + tx_idx, pq.last != 0);
    if pq.last != 0 {
        let max_k = match tx_idx {
            0 => 3,
            1 => 5,
            _ => 7,
        };
        let k_base = CTX_LAST_K + (t * 3 + tx_idx) * 8;
        let k = (usize::BITS - pq.last.leading_zeros() - 1) as usize;
        for j in 0..k {
            w.bit(k_base + j, true);
        }
        if k < max_k {
            w.bit(k_base + k, false);
        }
        for j in (0..k).rev() {
            w.raw((pq.last & (1 << j)) != 0);
        }
    }
    let nbs = match tx_idx {
        0 => &NB4[..],
        1 => &NB8[..],
        _ => &NB16[..],
    };
    let mut sig_arr = [0u8; 256];
    let mut prev_sig = 0usize;
    let mut prev_gt1 = 0usize;
    for i in 1..=pq.last {
        let v = pq.q[i];
        let is_sig = v != 0;
        let nb = nbs[i];
        let has_nb = usize::from(sig_arr[usize::from(nb[0])] | sig_arr[usize::from(nb[1])]);
        if i < pq.last {
            w.bit_coef(sig_ctx(t, tx_idx, i, prev_sig, has_nb), is_sig);
        }
        prev_sig = usize::from(is_sig);
        if is_sig {
            sig_arr[i] = 1;
            let m = v.unsigned_abs();
            if m == 1 {
                w.bit_coef(gt1_ctx(t, i, prev_gt1, has_nb), false);
                prev_gt1 = 0;
            } else {
                w.bit_coef(gt1_ctx(t, i, prev_gt1, has_nb), true);
                prev_gt1 = 1;
                if m == 2 {
                    w.bit_coef(gt2_ctx(t, i, has_nb), false);
                } else {
                    w.bit_coef(gt2_ctx(t, i, has_nb), true);
                    w.uint_coef(rem_ctx(t, i), m - 3);
                }
            }
            w.raw(v < 0);
        } else {
            prev_gt1 = 0;
        }
    }
}

fn write_aq(w: &mut Writer, idx: usize) {
    if idx == 2 {
        w.bit(CTX_AQ, false);
    } else {
        w.bit(CTX_AQ, true);
        if idx <= 1 {
            w.bit(CTX_AQ + 1, false);
            w.bit(CTX_AQ + 2, idx == 0);
        } else {
            w.bit(CTX_AQ + 1, true);
            w.bit(CTX_AQ + 3, idx == 4);
        }
    }
}

fn est_aq_bits(w: &Writer, idx: usize) -> u32 {
    if idx == 2 {
        w.est_bit(CTX_AQ, false)
    } else if idx <= 1 {
        w.est_bit(CTX_AQ, true)
            + w.est_bit(CTX_AQ + 1, false)
            + w.est_bit(CTX_AQ + 2, idx == 0)
    } else {
        w.est_bit(CTX_AQ, true)
            + w.est_bit(CTX_AQ + 1, true)
            + w.est_bit(CTX_AQ + 3, idx == 4)
    }
}

/// Fixed-bucket causal IBC index (2px gate + optional 1px stride on <=720p UI/screen).
struct IbcTable {
    slots: Vec<[(u16, u16); 4]>,
    counts: Vec<u8>,
}

impl IbcTable {
    fn new(src: &[[u8; 4]], info: ClipInfo) -> (Self, bool) {
        let (w, h) = (info.width as usize, info.height as usize);
        let (bits, mask) = layout(info.color);
        let mut slots = vec![[(0u16, 0u16); 4]; IBC_BUCKETS];
        let mut counts = vec![0u8; IBC_BUCKETS];
        let min_span = 16u32 << (bits - 8);
        let max_block_l1 = (4u32 << (bits - 8)) * 64;
        let insert_slot =
            |slots: &mut [[(u16, u16); 4]], counts: &mut [u8], b: usize, x: usize, y: usize| {
                let c = counts[b];
                let prev_cnt = usize::from(c.min(4));
                if slots[b][..prev_cnt].iter().any(|&(sx, sy)| {
                    x.abs_diff(usize::from(sx)) <= 2 && y.abs_diff(usize::from(sy)) <= 2
                }) {
                    return;
                }
                if c < 4 {
                    slots[b][usize::from(c)] = (x as u16, y as u16);
                    counts[b] = c + 1;
                } else {
                    let idx = 2 + (usize::from(c) & 1);
                    slots[b][idx] = (x as u16, y as u16);
                    counts[b] = if c == 255 { 4 } else { c + 1 };
                }
            };
        let mut sharp_repeats = 0usize;
        for y in (0..h.saturating_sub(7)).step_by(2) {
            for x in (0..w.saturating_sub(7)).step_by(2) {
                let (hval, span) = Self::hash_and_span(src, w, bits, mask, x, y);
                if span < min_span {
                    continue;
                }
                let b = (hval as usize) & (IBC_BUCKETS - 1);
                let c = counts[b];
                if c > 0 {
                    let prev_cnt = usize::from(c.min(4));
                    for &(sx, sy) in &slots[b][..prev_cnt] {
                        let (sxu, syu) = (usize::from(sx), usize::from(sy));
                        if x.abs_diff(sxu) + y.abs_diff(syu) >= 8
                            && Self::hash_and_span(src, w, bits, mask, sxu, syu).0 == hval
                            && Self::block_l1_within(
                                src,
                                w,
                                bits,
                                mask,
                                x,
                                y,
                                sxu,
                                syu,
                                max_block_l1,
                            )
                        {
                            sharp_repeats += 1;
                            break;
                        }
                    }
                }
                insert_slot(&mut slots, &mut counts, b, x, y);
            }
        }
        let allow_ibc = sharp_repeats >= 6;
        if sharp_repeats >= 16 && w * h <= 921_600 {
            slots.fill([(0, 0); 4]);
            counts.fill(0);
            for y in 0..h.saturating_sub(7) {
                for x in 0..w.saturating_sub(7) {
                    let (hval, span) = Self::hash_and_span(src, w, bits, mask, x, y);
                    if span < min_span {
                        continue;
                    }
                    let b = (hval as usize) & (IBC_BUCKETS - 1);
                    insert_slot(&mut slots, &mut counts, b, x, y);
                }
            }
        }
        (Self { slots, counts }, allow_ibc)
    }
    #[inline]
    fn hash_8x8(src: &[[u8; 4]], w: usize, bits: u32, mask: u32, x: usize, y: usize) -> u64 {
        Self::hash_and_span(src, w, bits, mask, x, y).0
    }
    #[inline]
    fn hash_and_span(
        src: &[[u8; 4]],
        w: usize,
        bits: u32,
        mask: u32,
        x: usize,
        y: usize,
    ) -> (u64, u32) {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut min_l = u32::MAX;
        let mut max_l = 0u32;
        for (dx, dy) in [(0, 0), (3, 1), (6, 2), (1, 5), (4, 6), (7, 7)] {
            let [r, g, b] = sample_rgb(&src[(y + dy) * w + x + dx], bits, mask);
            let luma = (r + 2 * g + b) >> 2;
            min_l = min_l.min(luma);
            max_l = max_l.max(luma);
            let q = ((r >> (bits - 5)) << 10) | ((g >> (bits - 5)) << 5) | (b >> (bits - 5));
            h ^= u64::from(q);
            h = h.wrapping_mul(0x1000_0000_01b3);
        }
        (h, max_l - min_l)
    }
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn block_l1_within(
        src: &[[u8; 4]],
        w: usize,
        bits: u32,
        mask: u32,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        limit: u32,
    ) -> bool {
        let mut sum = 0u32;
        for j in 0..8 {
            for i in 0..8 {
                let a = sample_rgb(&src[(y0 + j) * w + x0 + i], bits, mask);
                let b = sample_rgb(&src[(y1 + j) * w + x1 + i], bits, mask);
                sum += a[0].abs_diff(b[0]) + a[1].abs_diff(b[1]) + a[2].abs_diff(b[2]);
                if sum > limit {
                    return false;
                }
            }
        }
        true
    }
    #[allow(clippy::too_many_arguments)]
    fn search(
        &self,
        src: &[[u8; 4]],
        recon: &[[u8; 4]],
        info: ClipInfo,
        mx: usize,
        mby: usize,
        bx: usize,
        by: usize,
        bw: usize,
        bh: usize,
        last_ibc: [i32; 2],
        tile_y0: usize,
    ) -> Option<([i32; 2], u64)> {
        let (w, h) = (info.width as usize, info.height as usize);
        if bw < 8 || bh < 8 || (mx == 0 && mby == 0) {
            return None;
        }
        let (bits, mask) = layout(info.color);
        let eval_cand = |dx: i32, dy: i32| -> Option<u64> {
            if dx == 0 && dy == 0 {
                return None;
            }
            let (sx, sy) = valid_ibc(mx, mby, bx, by, bw, bh, w, h, dx, dy).ok()?;
            let mut dist = 0u64;
            for j in 0..bh {
                for i in 0..bw {
                    let sp = &src[(by + j) * w + bx + i];
                    let act = sample_rgb(sp, bits, mask);
                    let rec = sample_rgb(&recon[(sy + j) * w + sx + i], bits, mask);
                    dist += px_dist(act, rec, super::super::alpha(sp, info.color) == 0);
                }
            }
            Some(dist)
        };
        let mut cands = [
            last_ibc,
            [-8, 0],
            [-16, 0],
            [0, -8],
            [0, -16],
            [-12, 0],
            [0, -12],
            [-24, 0],
            [0, -24],
            [0, 0],
            [0, 0],
            [0, 0],
            [0, 0],
        ];
        let mut n = 9usize;
        let b = (Self::hash_8x8(src, w, bits, mask, bx, by) as usize) & (IBC_BUCKETS - 1);
        let cnt = usize::from(self.counts[b].min(4));
        for &(cx, cy) in &self.slots[b][..cnt] {
            let cyu = usize::from(cy);
            if cyu >= tile_y0 && cyu < tile_y0 + h {
                cands[n] = [i32::from(cx) - bx as i32, (cyu - tile_y0) as i32 - by as i32];
                n += 1;
            }
        }
        let mut best: Option<([i32; 2], u64)> = None;
        for &[dx, dy] in &cands[..n] {
            if let Some(d) = eval_cand(dx, dy)
                && best.is_none_or(|b| d < b.1)
            {
                best = Some(([dx, dy], d));
                if d == 0 {
                    return best;
                }
            }
        }
        if let Some((bmv, bdist)) = best
            && bdist > 0
        {
            for iy in -1..=1 {
                for ix in -1..=1 {
                    if ix == 0 && iy == 0 {
                        continue;
                    }
                    let cand = [bmv[0] + ix, bmv[1] + iy];
                    if let Some(d) = eval_cand(cand[0], cand[1])
                        && d < best.unwrap().1
                    {
                        best = Some((cand, d));
                        if d == 0 {
                            return best;
                        }
                    }
                }
            }
        }
        best
    }
}

fn est_ibc_mv_bits(w_out: &Writer, mv: [i32; 2], last_ibc: [i32; 2]) -> u32 {
    if last_ibc != [0, 0] {
        if mv == last_ibc {
            w_out.est_bit(CTX_IBC_KEEP, false)
        } else {
            w_out.est_bit(CTX_IBC_KEEP, true)
                + w_out.est_signed(CTX_IBC_DX, mv[0] - last_ibc[0])
                + w_out.est_signed(CTX_IBC_DY, mv[1] - last_ibc[1])
        }
    } else {
        w_out.est_signed(CTX_IBC_DX, mv[0]) + w_out.est_signed(CTX_IBC_DY, mv[1])
    }
}

fn write_ibc_mv(w_out: &mut Writer, mv: [i32; 2], last_ibc: &mut [i32; 2]) {
    if *last_ibc != [0, 0] && mv == *last_ibc {
        w_out.bit(CTX_IBC_KEEP, false);
    } else {
        if *last_ibc != [0, 0] {
            w_out.bit(CTX_IBC_KEEP, true);
        }
        w_out.signed(CTX_IBC_DX, mv[0] - last_ibc[0]);
        w_out.signed(CTX_IBC_DY, mv[1] - last_ibc[1]);
        *last_ibc = mv;
    }
}

pub(crate) struct CosineSearch {
    src: Vec<u8>,
    warped: Vec<u8>,
    scroll: Option<super::scroll::Scroll>,
    vectors: Vec<MotionBlock>,
    mv_prec: u8,
    obmc_on: bool,
    info: ClipInfo,
    intra: bool,
    aq_map: Vec<u8>,
    has_aq_contrast: bool,
    natural_scene: bool,
    frame_median: i64,
    ibc_table: IbcTable,
    allow_ibc: bool,
    allow_ccc: bool,
    tile_count: usize,
}

impl CosineSearch {
    pub(crate) fn new(
        src: &[u8],
        old: &[u8],
        info: ClipInfo,
        pan: (i32, i32),
        fractional: bool,
        cap: usize,
    ) -> io::Result<Self> {
        let (w, h) = (info.width as usize, info.height as usize);
        let (bits, mask) = layout(info.color);
        let s = src.as_chunks::<4>().0;
        let mb_cols = w.div_ceil(16);
        let mb_rows = h.div_ceil(16);

        let analyze_intra = || {
            let (ibc_table, allow_ibc) = IbcTable::new(s, info);
            let (allow_ccc, strict_ccc) = if allow_ibc {
                let mut sampled_blocks = 0usize;
                let mut loose_ccc_blocks = 0usize;
                let mut strict_ccc_blocks = 0usize;
                let tol_loose = if bits == 8 { 12u32 } else { 48u32 };
                let min_pair_loose = 32u32 << (bits - 8);
                let tol_strict = if bits == 8 { 9u32 } else { 36u32 };
                let min_pair_strict = 48u32 << (bits - 8);
                for by in (0..h.saturating_sub(7)).step_by(16) {
                    for bx in (0..w.saturating_sub(7)).step_by(16) {
                        sampled_blocks += 1;
                        let is_ccc = |tol: u32, min_pair: u32| -> bool {
                            let mut reps = [[0u32; 3]; 4];
                            let mut n_rep = 0usize;
                            for j in 0..8 {
                                for i in 0..8 {
                                    let px = sample_rgb(&s[(by + j) * w + bx + i], bits, mask);
                                    let matched = reps[..n_rep].iter().any(|r| {
                                        r[0].abs_diff(px[0])
                                            + r[1].abs_diff(px[1])
                                            + r[2].abs_diff(px[2])
                                            <= tol
                                    });
                                    if !matched {
                                        if n_rep < 4 {
                                            reps[n_rep] = px;
                                            n_rep += 1;
                                        } else {
                                            return false;
                                        }
                                    }
                                }
                            }
                            if n_rep < 2 {
                                return false;
                            }
                            let max_pair = (0..n_rep)
                                .flat_map(|a| {
                                    ((a + 1)..n_rep).map(move |b| {
                                        reps[a][0].abs_diff(reps[b][0])
                                            + reps[a][1].abs_diff(reps[b][1])
                                            + reps[a][2].abs_diff(reps[b][2])
                                    })
                                })
                                .max()
                                .unwrap_or(0);
                            max_pair >= min_pair
                        };
                        if is_ccc(tol_loose, min_pair_loose) {
                            loose_ccc_blocks += 1;
                        }
                        if is_ccc(tol_strict, min_pair_strict) {
                            strict_ccc_blocks += 1;
                        }
                    }
                }
                (
                    loose_ccc_blocks * 16 >= sampled_blocks.max(1),
                    strict_ccc_blocks * 50 >= sampled_blocks.max(1),
                )
            } else {
                (false, false)
            };

            let mut vars = Vec::with_capacity(mb_cols * mb_rows);
            for mby in (0..h).step_by(16) {
                for mx in (0..w).step_by(16) {
                    let mut sum = 0i64;
                    let mut sum2 = 0i64;
                    let mut cnt = 0i64;
                    let mut vmin8 = i64::MAX;
                    for qy in [0, 8] {
                        for qx in [0, 8] {
                            if mby + qy >= h || mx + qx >= w {
                                continue;
                            }
                            let mut qs = 0i64;
                            let mut qs2 = 0i64;
                            let mut qc = 0i64;
                            for y in ((mby + qy)..(mby + qy + 8).min(h)).step_by(2) {
                                for x in ((mx + qx)..(mx + qx + 8).min(w)).step_by(2) {
                                    let [r, g, b] = sample_rgb(&s[y * w + x], bits, mask);
                                    let luma = i64::from(r + 2 * g + b) >> (bits - 6);
                                    qs += luma;
                                    qs2 += luma * luma;
                                    qc += 1;
                                }
                            }
                            let qvar = (qs2 - (qs * qs) / qc.max(1)).max(0) / qc.max(1);
                            vmin8 = vmin8.min(qvar);
                            sum += qs;
                            sum2 += qs2;
                            cnt += qc;
                        }
                    }
                    let var = (sum2 - (sum * sum) / cnt.max(1)).max(0) / cnt.max(1);
                    vars.push((var, vmin8.min(var)));
                }
            }
            let mut sorted: Vec<i64> = vars.iter().map(|&(v, _)| v).collect();
            sorted.sort_unstable();
            let median = sorted[sorted.len() / 2].max(8);
            let p20 = sorted[sorted.len() / 5];
            let p85 = sorted[sorted.len() * 85 / 100];
            let natural_scene = !strict_ccc
                && (!allow_ibc || (p20 >= 52 && median >= 150 && (median >= 260 || p85 > p20 * 11)));
            let has_aq_contrast = median >= 16 && p85 > p20 * 3 + 24 && natural_scene;
            let tex_ref = median.max(160);
            let mut raw_aq: Vec<(usize, i64, i64, u8)> = vars
                .iter()
                .enumerate()
                .map(|(idx, &(v, vmin8))| {
                    let q = if (v >= 2 && v * 4 < median) || (v > tex_ref * 3 / 2 && vmin8 <= 12) {
                        0u8 // 0.75x
                    } else if (v >= 3 && v * 2 < median && vmin8 <= median / 2)
                        || (v > tex_ref && vmin8 <= 20)
                    {
                        1u8 // 0.875x
                    } else if vmin8 > tex_ref * 2 {
                        4u8 // 1.25x
                    } else if vmin8 > tex_ref {
                        3u8 // 1.125x
                    } else {
                        2u8 // 1.00x default
                    };
                    (idx, v, vmin8, q)
                })
                .collect();
            let cap0 = (vars.len() * 18) / 100;
            let mut zeros: Vec<(usize, i64, i64)> = raw_aq
                .iter()
                .filter(|x| x.3 == 0)
                .map(|&(idx, v, vm, _)| (idx, v, vm))
                .collect();
            if zeros.len() > cap0 {
                zeros.sort_unstable_by_key(|&(idx, v, vm)| (vm, v, idx));
                for &(idx, _, _) in &zeros[cap0..] {
                    raw_aq[idx].3 = 1;
                }
            }
            let cap01 = (vars.len() * 34) / 100;
            let mut low_aq: Vec<(usize, i64, i64)> = raw_aq
                .iter()
                .filter(|x| x.3 <= 1)
                .map(|&(idx, v, vm, _)| (idx, v, vm))
                .collect();
            if low_aq.len() > cap01 {
                low_aq.sort_unstable_by_key(|&(idx, v, vm)| (raw_aq[idx].3, vm, v, idx));
                for &(idx, _, _) in &low_aq[cap01..] {
                    if raw_aq[idx].3 == 1 {
                        raw_aq[idx].3 = 2;
                    }
                }
            }
            let aq_map: Vec<u8> = raw_aq.into_iter().map(|x| x.3).collect();
            (ibc_table, allow_ibc, allow_ccc, aq_map, has_aq_contrast, natural_scene, median)
        };

        let ((ibc_table, allow_ibc, allow_ccc, aq_map, has_aq_contrast, natural_scene, median), cand_scroll) =
            if old.is_empty() {
                (analyze_intra(), None)
            } else if w * h >= 200_000 {
                crate::parallel::join(analyze_intra, || super::find_scroll::find(src, old, info))
            } else {
                (analyze_intra(), super::find_scroll::find(src, old, info))
            };

        let mut scroll = None;
        let mut vectors = Vec::new();
        let mut mv_prec = 0u8;
        let mut obmc_on = false;
        let mut moved;
        let eval_motion = |old_buf: &[u8],
                           hint: Option<motion::Vector>,
                           budget: usize|
         -> io::Result<(Vec<MotionBlock>, u8, bool, Vec<u8>)> {
            let (blocks, prec, total_gain) =
                super::estimate::field(src, old_buf, info, pan, fractional, budget, hint);
            let active = blocks.iter().any(|b| b.split || b.mv[0] != [0, 0]);
            if active && budget >= 96 && total_gain > 256 {
                let mut chosen_warped = motion::apply(info, old_buf, &blocks, false)?;
                let mut chosen_obmc = false;
                if fractional {
                    let edge_diffs: usize = blocks
                        .chunks(mb_cols)
                        .enumerate()
                        .map(|(y, row)| {
                            row.iter()
                                .enumerate()
                                .filter(|&(x, b)| {
                                    b.split
                                        || (x > 0 && b.mv[0] != row[x - 1].mv[0])
                                        || (y > 0 && b.mv[0] != blocks[(y - 1) * mb_cols + x].mv[0])
                                })
                                .count()
                        })
                        .sum();
                    if edge_diffs >= 12 {
                        let cand_obmc = motion::apply(info, old_buf, &blocks, true)?;
                        if distortion(src, &cand_obmc, info.color) * 1000
                            < distortion(src, &chosen_warped, info.color) * 986
                        {
                            chosen_warped = cand_obmc;
                            chosen_obmc = true;
                        }
                    }
                }
                Ok((blocks, prec, chosen_obmc, chosen_warped))
            } else {
                Ok((Vec::new(), 0, false, old_buf.to_vec()))
            }
        };
        let warped = if old.is_empty() {
            Vec::new()
        } else {
            let keep_long_scroll = cand_scroll.as_ref().is_some_and(|r| {
                !natural_scene
                    || !fractional
                    || cap < 192
                    || r.dx.unsigned_abs() as usize > motion::RADIUS_X
                    || r.dy.unsigned_abs() as usize > motion::RADIUS_Y
            });
            if let Some(rect) = cand_scroll {
                if keep_long_scroll {
                    moved = old.to_vec();
                    rect.apply(moved.as_chunks_mut::<4>().0, info);
                    scroll = Some(rect);
                    let (b, pr, ob, wbuf) = eval_motion(&moved, None, cap)?;
                    vectors = b;
                    mv_prec = pr;
                    obmc_on = ob;
                    wbuf
                } else {
                    let hint = Some([rect.dx * 8, rect.dy * 8]);
                    let (ub, upr, uob, uwbuf) = eval_motion(old, hint, cap)?;
                    let u_err = distortion(src, &uwbuf, info.color);
                    moved = old.to_vec();
                    rect.apply(moved.as_chunks_mut::<4>().0, info);
                    let (sb, spr, sob, swbuf) = eval_motion(&moved, None, cap.saturating_sub(12))?;
                    let s_err = distortion(src, &swbuf, info.color);
                    let scroll_keep = if cap * 2048 < w * h * 28 { 94 } else { 98 };
                    if u_err * 100 >= s_err * scroll_keep {
                        scroll = Some(rect);
                        vectors = sb;
                        mv_prec = spr;
                        obmc_on = sob;
                        swbuf
                    } else {
                        vectors = ub;
                        mv_prec = upr;
                        obmc_on = uob;
                        uwbuf
                    }
                }
            } else {
                let (b, pr, ob, wbuf) = eval_motion(old, None, cap)?;
                vectors = b;
                mv_prec = pr;
                obmc_on = ob;
                wbuf
            }
        };

        let tile_count = crate::format::choose_tile_count(w, h, mb_rows);
        Ok(Self {
            src: src.to_vec(),
            warped,
            scroll,
            vectors,
            mv_prec,
            obmc_on,
            info,
            intra: old.is_empty(),
            aq_map,
            has_aq_contrast,
            natural_scene,
            frame_median: median,
            ibc_table,
            allow_ibc,
            allow_ccc,
            tile_count,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_tile_count(mut self, tile_count: usize) -> Self {
        let mb_rows = (self.info.height as usize).div_ceil(16);
        self.tile_count = tile_count.clamp(1, mb_rows.min(16));
        self
    }

    #[allow(clippy::too_many_arguments)]
    fn score_residual_block<const N: usize, const NN: usize, const BYTES: usize>(
        &self,
        recon: &[[u8; 4]],
        s: &[[u8; 4]],
        bx: usize,
        by: usize,
        bw: usize,
        bh: usize,
        base: Option<&[[u32; 3]]>,
        blend_pmc: bool,
        y_sp: &[i32; NN],
        co_sp: &[i32; NN],
        cg_sp: &[i32; NN],
        use_chroma: bool,
    ) -> ([u8; BYTES], u64) {
        let width = self.info.width as usize;
        let (bits, mask) = layout(self.info.color);
        let mut out = [0u8; BYTES];
        let out_px = out.as_chunks_mut::<4>().0;
        let srgb = self.info.color == Color::Srgb8;
        let mut dist = 0u64;
        for j in 0..bh {
            for i in 0..bw {
                let k = j * N + i;
                let idx = (by + j) * width + bx + i;
                let mut px = recon[idx];
                let b = match (base, blend_pmc) {
                    (None, _) => sample_rgb(&px, bits, mask),
                    (Some(pred), false) => pred[j * bw + i],
                    (Some(pred), true) => {
                        let pmc = sample_rgb(&px, bits, mask);
                        let pr = pred[j * bw + i];
                        [
                            (pmc[0] + pr[0] + 1) >> 1,
                            (pmc[1] + pr[1] + 1) >> 1,
                            (pmc[2] + pr[2] + 1) >> 1,
                        ]
                    }
                };
                let l = y_sp[k];
                let (add0, add1, add2) = if use_chroma {
                    let (co, cg) = (co_sp[k], cg_sp[k]);
                    let t = l - (cg >> 1);
                    let bl = t - (co >> 1);
                    (bl + co, t + cg, bl)
                } else {
                    (l, l, l)
                };
                let rec = [
                    (b[0] as i32 + add0).clamp(0, mask as i32) as u32,
                    (b[1] as i32 + add1).clamp(0, mask as i32) as u32,
                    (b[2] as i32 + add2).clamp(0, mask as i32) as u32,
                ];
                if srgb {
                    px[0] = rec[0] as u8;
                    px[1] = rec[1] as u8;
                    px[2] = rec[2] as u8;
                } else {
                    put_rgb(&mut px, 10, rec);
                }
                out_px[j * bw + i] = px;
                let sp = &s[idx];
                let act = sample_rgb(sp, bits, mask);
                dist += px_dist(act, rec, super::super::alpha(sp, self.info.color) == 0);
            }
        }
        (out, dist)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_tx16(
        &self,
        recon: &[[u8; 4]],
        s: &[[u8; 4]],
        w: &Writer,
        bx: usize,
        by: usize,
        bw: usize,
        bh: usize,
        mstep: i32,
        cfl_enabled: bool,
        base: Option<&[[u32; 3]]>,
        blend_pmc: bool,
        dc_pred: [i32; 3],
        rdoq: bool,
        lambda_4x: u64,
        intra: bool,
    ) -> ([PlaneQuant<256>; 3], [u8; 4 * 256], u64, u32) {
        let width = self.info.width as usize;
        let (bits, mask) = layout(self.info.color);
        let mut raw_y = [0i32; 256];
        let mut raw_co = [0i32; 256];
        let mut raw_cg = [0i32; 256];
        for j in 0..16 {
            let sy = (by + j).min(by + bh - 1);
            for i in 0..16 {
                let sx = (bx + i).min(bx + bw - 1);
                let actual = sample_rgb(&s[sy * width + sx], bits, mask);
                let k = j * 16 + i;
                let b = match (base, blend_pmc) {
                    (None, _) => sample_rgb(&recon[sy * width + sx], bits, mask),
                    (Some(pred), false) => pred[j.min(bh - 1) * bw + i.min(bw - 1)],
                    (Some(pred), true) => {
                        let pmc = sample_rgb(&recon[sy * width + sx], bits, mask);
                        let pr = pred[j.min(bh - 1) * bw + i.min(bw - 1)];
                        [
                            (pmc[0] + pr[0] + 1) >> 1,
                            (pmc[1] + pr[1] + 1) >> 1,
                            (pmc[2] + pr[2] + 1) >> 1,
                        ]
                    }
                };
                let [y, co, cg] = to_ycocg(actual, b);
                raw_y[k] = y;
                raw_co[k] = co;
                raw_cg[k] = cg;
            }
        }
        let subtle_steps = if bits == 8 { 24..=180 } else { 96..=720 };
        let subtle_tex = rdoq
            && self.natural_scene
            && self.frame_median >= 180
            && subtle_steps.contains(&mstep)
            && {
                let sv = luma_var_8bit(s, width, bits, mask, bx, by, bw, bh, 2);
                (5..=110).contains(&sv) && sv * 3 < self.frame_median
            };
        let fy = forward16(raw_y);
        let fco = forward16(raw_co);
        let fcg = forward16(raw_cg);
        let pq_y = if rdoq {
            quantize_plane_rdoq(&fy, 0, 2, mstep, dc_pred[0], None, w, lambda_4x, subtle_tex)
        } else {
            quantize_plane_fast(&fy, 0, 2, mstep, dc_pred[0], None)
        };
        let cfl_arg = if cfl_enabled && pq_y.cbf && pq_y.last > 0 {
            Some((&pq_y.dequant[..], pq_y.last))
        } else {
            None
        };
        let mut pq_co = if rdoq {
            quantize_plane_rdoq(&fco, 1, 2, mstep, dc_pred[1], cfl_arg, w, lambda_4x, false)
        } else {
            quantize_plane_fast(&fco, 1, 2, mstep, dc_pred[1], cfl_arg)
        };
        let mut pq_cg = if rdoq {
            quantize_plane_rdoq(&fcg, 2, 2, mstep, dc_pred[2], cfl_arg, w, lambda_4x, false)
        } else {
            quantize_plane_fast(&fcg, 2, 2, mstep, dc_pred[2], cfl_arg)
        };
        let y_sp = pq_y.spatial;
        let co_sp = pq_co.spatial;
        let cg_sp = pq_cg.spatial;
        let chroma_ctx = CTX_CHROMA_ACT + 2 * usize::from(intra) + 1;
        let (block_out, dist, rate_q8) = self.pick_chroma_activity::<16, 256, 1024>(
            recon, s, w, bx, by, bw, bh, base, blend_pmc, chroma_ctx, lambda_4x, pq_y.rate_q8,
            &y_sp, &co_sp, &cg_sp, &mut pq_co, &mut pq_cg,
        );
        ([pq_y, pq_co, pq_cg], block_out, dist, rate_q8)
    }

    #[allow(clippy::too_many_arguments)]
    fn pick_chroma_activity<const N: usize, const NN: usize, const BYTES: usize>(
        &self,
        recon: &[[u8; 4]],
        s: &[[u8; 4]],
        w: &Writer,
        bx: usize,
        by: usize,
        bw: usize,
        bh: usize,
        base: Option<&[[u32; 3]]>,
        blend_pmc: bool,
        chroma_ctx: usize,
        lambda_4x: u64,
        y_rate: u32,
        y_sp: &[i32; NN],
        co_sp: &[i32; NN],
        cg_sp: &[i32; NN],
        pq_co: &mut PlaneQuant<NN>,
        pq_cg: &mut PlaneQuant<NN>,
    ) -> ([u8; BYTES], u64, u32) {
        let (out_l, dist_l) = self.score_residual_block::<N, NN, BYTES>(
            recon, s, bx, by, bw, bh, base, blend_pmc, y_sp, co_sp, cg_sp, false,
        );
        let rate_l = y_rate + w.est_bit(chroma_ctx, false);
        let has_any_c = pq_co.cbf || pq_co.alpha != 0 || pq_cg.cbf || pq_cg.alpha != 0;
        if has_any_c {
            let (out_c, dist_c) = self.score_residual_block::<N, NN, BYTES>(
                recon, s, bx, by, bw, bh, base, blend_pmc, y_sp, co_sp, cg_sp, true,
            );
            let rate_c = y_rate + w.est_bit(chroma_ctx, true) + pq_co.rate_q8 + pq_cg.rate_q8;
            let rd_l = dist_l + ((lambda_4x * u64::from(rate_l)) >> 8);
            let rd_c = dist_c + ((lambda_4x * u64::from(rate_c)) >> 8);
            if rd_c < rd_l {
                return (out_c, dist_c, rate_c);
            }
            *pq_co = zero_pq();
            *pq_cg = zero_pq();
        }
        (out_l, dist_l, rate_l)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_tx8(
        &self,
        recon: &[[u8; 4]],
        s: &[[u8; 4]],
        w: &Writer,
        bx: usize,
        by: usize,
        bw: usize,
        bh: usize,
        mstep: i32,
        cfl_enabled: bool,
        base: Option<&[[u32; 3]]>,
        blend_pmc: bool,
        dc_pred: [i32; 3],
        rdoq: bool,
        try_4x4: bool,
        lambda_4x: u64,
        intra: bool,
    ) -> (bool, Tx8Planes, [u8; 4 * 64], u64, u32) {
        let width = self.info.width as usize;
        let (bits, mask) = layout(self.info.color);
        let mut raw_y = [0i32; 64];
        let mut raw_co = [0i32; 64];
        let mut raw_cg = [0i32; 64];
        for j in 0..8 {
            let sy = (by + j).min(by + bh - 1);
            for i in 0..8 {
                let sx = (bx + i).min(bx + bw - 1);
                let actual = sample_rgb(&s[sy * width + sx], bits, mask);
                let k = j * 8 + i;
                let b = match (base, blend_pmc) {
                    (None, _) => sample_rgb(&recon[sy * width + sx], bits, mask),
                    (Some(pred), false) => pred[j.min(bh - 1) * bw + i.min(bw - 1)],
                    (Some(pred), true) => {
                        let pmc = sample_rgb(&recon[sy * width + sx], bits, mask);
                        let pr = pred[j.min(bh - 1) * bw + i.min(bw - 1)];
                        [
                            (pmc[0] + pr[0] + 1) >> 1,
                            (pmc[1] + pr[1] + 1) >> 1,
                            (pmc[2] + pr[2] + 1) >> 1,
                        ]
                    }
                };
                let [y, co, cg] = to_ycocg(actual, b);
                raw_y[k] = y;
                raw_co[k] = co;
                raw_cg[k] = cg;
            }
        }

        // Option A: 8×8 Y + 8×8 Co/Cg (with CfL)
        let subtle_steps = if bits == 8 { 24..=180 } else { 96..=720 };
        let subtle_tex = rdoq
            && self.natural_scene
            && self.frame_median >= 180
            && subtle_steps.contains(&mstep)
            && {
                let sv = luma_var_8bit(s, width, bits, mask, bx, by, bw, bh, 1);
                (5..=110).contains(&sv) && sv * 3 < self.frame_median
            };
        let fy8 = forward8(raw_y);
        let fco8 = forward8(raw_co);
        let fcg8 = forward8(raw_cg);
        let pq_y8 = if rdoq {
            quantize_plane_rdoq(&fy8, 0, 1, mstep, dc_pred[0], None, w, lambda_4x, subtle_tex)
        } else {
            quantize_plane_fast(&fy8, 0, 1, mstep, dc_pred[0], None)
        };
        let cfl_arg = if cfl_enabled && pq_y8.cbf && pq_y8.last > 0 {
            Some((&pq_y8.dequant[..], pq_y8.last))
        } else {
            None
        };
        let mut pq_co8 = if rdoq {
            quantize_plane_rdoq(&fco8, 1, 1, mstep, dc_pred[1], cfl_arg, w, lambda_4x, false)
        } else {
            quantize_plane_fast(&fco8, 1, 1, mstep, dc_pred[1], cfl_arg)
        };
        let mut pq_cg8 = if rdoq {
            quantize_plane_rdoq(&fcg8, 2, 1, mstep, dc_pred[2], cfl_arg, w, lambda_4x, false)
        } else {
            quantize_plane_fast(&fcg8, 2, 1, mstep, dc_pred[2], cfl_arg)
        };

        let y8_sp = pq_y8.spatial;
        let co8_sp = pq_co8.spatial;
        let cg8_sp = pq_cg8.spatial;
        let flag_4_ctx = CTX_BLK_MODE + 5 + usize::from(intra);
        let can_4 = bw >= 5 && bh >= 5;
        let can_4_rate = if can_4 { w.est_bit(flag_4_ctx, false) } else { 0 };
        let chroma_ctx = CTX_CHROMA_ACT + 2 * usize::from(intra);
        let (out8, dist8, rate8) = self.pick_chroma_activity::<8, 64, 256>(
            recon,
            s,
            w,
            bx,
            by,
            bw,
            bh,
            base,
            blend_pmc,
            chroma_ctx,
            lambda_4x,
            can_4_rate + pq_y8.rate_q8,
            &y8_sp,
            &co8_sp,
            &cg8_sp,
            &mut pq_co8,
            &mut pq_cg8,
        );
        let rd8 = dist8 + ((lambda_4x * u64::from(rate8)) >> 8);

        // Option B: 4×4 Y sub-blocks (when sharp edges/high energy make 4×4 worthwhile)
        if try_4x4 && can_4 && pq_y8.cbf && pq_y8.last >= 4 {
            let mut sub_y: [PlaneQuant<16>; 4] = std::array::from_fn(|_| zero_pq());
            let mut y_len = 0usize;
            let mut y4_sp = [0i32; 64];
            let mut prev_dc4 = dc_pred[0] / 2;
            let mut rate4_y = w.est_bit(flag_4_ctx, true);
            for (sub_idx, (sx, sy)) in [(0, 0), (4, 0), (0, 4), (4, 4)].into_iter().enumerate() {
                let mut sub_raw = [0i32; 16];
                for j in 0..4 {
                    for i in 0..4 {
                        sub_raw[j * 4 + i] = raw_y[(sy + j) * 8 + sx + i];
                    }
                }
                let f4 = forward4(sub_raw);
                let pq4 = quantize_plane_rdoq(&f4, 0, 0, mstep, prev_dc4, None, w, lambda_4x, false);
                prev_dc4 = if sub_idx == 0 && !pq4.cbf { 0 } else { pq4.dc_q };
                rate4_y += pq4.rate_q8;
                for j in 0..4 {
                    for i in 0..4 {
                        y4_sp[(sy + j) * 8 + sx + i] = pq4.spatial[j * 4 + i];
                    }
                }
                sub_y[y_len] = pq4;
                y_len += 1;
            }
            // Re-quantize Co/Cg without CfL if Y used 4×4
            let (mut co4_pq, mut cg4_pq) = (
                quantize_plane_rdoq(&fco8, 1, 1, mstep, dc_pred[1], None, w, lambda_4x, false),
                quantize_plane_rdoq(&fcg8, 2, 1, mstep, dc_pred[2], None, w, lambda_4x, false),
            );
            let co4_sp = co4_pq.spatial;
            let cg4_sp = cg4_pq.spatial;
            let (out4, dist4, rate4) = self.pick_chroma_activity::<8, 64, 256>(
                recon,
                s,
                w,
                bx,
                by,
                bw,
                bh,
                base,
                blend_pmc,
                chroma_ctx,
                lambda_4x,
                rate4_y,
                &y4_sp,
                &co4_sp,
                &cg4_sp,
                &mut co4_pq,
                &mut cg4_pq,
            );
            let rd4 = dist4 + ((lambda_4x * u64::from(rate4)) >> 8);
            if rd4 < rd8 {
                return (
                    true,
                    Tx8Planes::B4 {
                        y: sub_y,
                        y_len,
                        co: co4_pq,
                        cg: cg4_pq,
                    },
                    out4,
                    dist4,
                    rate4,
                );
            }
        }

        (false, Tx8Planes::B8([pq_y8, pq_co8, pq_cg8]), out8, dist8, rate8)
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_ccc8(
        &self,
        recon: &[[u8; 4]],
        s: &[[u8; 4]],
        w_out: &Writer,
        bx: usize,
        by: usize,
        bw: usize,
        bh: usize,
        mstep: i32,
        lambda_4x: u64,
    ) -> Option<(CccBlock, [u8; 4 * 64], u64, u32)> {
        let n_px = bw * bh;
        if n_px < 4 {
            return None;
        }
        let width = self.info.width as usize;
        let (bits, mask) = layout(self.info.color);
        let srgb = self.info.color == Color::Srgb8;
        let mut samples = [([0u32; 3], false); 64];
        for j in 0..bh {
            for i in 0..bw {
                let sp = &s[(by + j) * width + bx + i];
                samples[j * bw + i] = (
                    sample_rgb(sp, bits, mask),
                    super::super::alpha(sp, self.info.color) == 0,
                );
            }
        }
        let l2 = |a: [u32; 3], b: [u32; 3]| -> i64 {
            let d0 = a[0] as i64 - b[0] as i64;
            let d1 = a[1] as i64 - b[1] as i64;
            let d2 = a[2] as i64 - b[2] as i64;
            d0 * d0 + 2 * d1 * d1 + d2 * d2
        };
        let ref_c = ccc_ref_rgb(recon, width, bits, mask, bx, by);
        let c_step = ccc_step(mstep, bits);
        let max_q = mask.div_ceil(c_step) as i32;

        // Deterministic farthest-point seeding over 2..=4 colors.
        let mut seeds = [[0u32; 3]; 4];
        let mut best_s0 = i64::MAX;
        for &(rgb_v, trans) in &samples[..n_px] {
            let sc = l2(rgb_v, ref_c) * if trans { 64 } else { 1 };
            if sc < best_s0 {
                best_s0 = sc;
                seeds[0] = rgb_v;
            }
        }
        for c in 1..4 {
            let mut max_d = -1i64;
            let mut picked = seeds[0];
            for &(rgb_v, trans) in &samples[..n_px] {
                let mut md = i64::MAX;
                for prev in &seeds[..c] {
                    md = md.min(l2(rgb_v, *prev));
                }
                let sc = if trans { md >> 4 } else { md };
                if sc > max_d {
                    max_d = sc;
                    picked = rgb_v;
                }
            }
            if c == 1 && max_d <= 0 {
                return None;
            }
            seeds[c] = picked;
        }

        let mut best: Option<(u64, CccBlock, [u8; 4 * 64], u64, u32)> = None;
        for cand_k in [2usize, 4usize] {
            let mut cent = seeds;
            for _ in 0..2 {
                let mut sums = [[0u64; 3]; 4];
                let mut wts = [0u64; 4];
                for &(rgb_v, trans) in &samples[..n_px] {
                    let mut best_c = 0usize;
                    let mut best_e = i64::MAX;
                    for (ci, &cv) in cent[..cand_k].iter().enumerate() {
                        let e = l2(rgb_v, cv);
                        if e < best_e {
                            best_e = e;
                            best_c = ci;
                        }
                    }
                    let wt = if trans { 1 } else { 16 };
                    wts[best_c] += wt;
                    for ch in 0..3 {
                        sums[best_c][ch] += u64::from(rgb_v[ch]) * wt;
                    }
                }
                for ci in 0..cand_k {
                    let wt = wts[ci];
                    if wt > 0 {
                        for ch in 0..3 {
                            cent[ci][ch] =
                                sums[ci][ch].saturating_add(wt / 2).checked_div(wt).unwrap() as u32;
                        }
                    }
                }
            }

            // Snap to c_step grid and keep unique quantized colors.
            let mut raw_pal = [[0u32; 3]; 4];
            let mut raw_k = 0usize;
            for &cv in &cent[..cand_k] {
                let snapped: [u32; 3] = std::array::from_fn(|ch| {
                    let cq = ((cv[ch] + c_step / 2) / c_step).min(max_q as u32);
                    (cq * c_step).min(mask)
                });
                if !raw_pal[..raw_k].contains(&snapped) {
                    raw_pal[raw_k] = snapped;
                    raw_k += 1;
                }
            }
            if raw_k < 2 {
                continue;
            }
            // Place entry closest to ref_c first to minimize prediction delta.
            if let Some((i0, _)) = raw_pal[..raw_k]
                .iter()
                .enumerate()
                .min_by_key(|&(_, &c)| l2(c, ref_c))
            {
                raw_pal.swap(0, i0);
            }

            let allow_exact = (0..3).all(|ch| ref_c[ch].abs_diff(raw_pal[0][ch]) <= c_step);
            let exact_opts: &[bool] = if allow_exact { &[false, true] } else { &[false] };
            for &c0_exact in exact_opts {
                let mut pal = raw_pal;
                let mut dq = [[0i32; 3]; 4];
                if c0_exact {
                    pal[0] = ref_c;
                }
                for idx in usize::from(c0_exact)..raw_k {
                    let pred_c = if idx == 0 { ref_c } else { pal[idx - 1] };
                    for ch in 0..3 {
                        let pq = ((pred_c[ch] + c_step / 2) / c_step).min(max_q as u32) as i32;
                        let cq = ((pal[idx][ch] + c_step / 2) / c_step).min(max_q as u32) as i32;
                        dq[idx][ch] = cq - pq;
                        pal[idx][ch] = (cq as u32 * c_step).min(mask);
                    }
                }
                if raw_k == 2 && pal[0] == pal[1] {
                    continue;
                }
                let mut pal_rate = w_out.est_bit(CTX_CCC, raw_k > 2)
                    + if raw_k > 2 {
                        w_out.est_bit(CTX_CCC + 1, raw_k == 4)
                    } else {
                        0
                    }
                    + w_out.est_bit(CTX_CCC + 2, c0_exact);
                for row in dq.iter().take(raw_k).skip(usize::from(c0_exact)) {
                    for (ch, &val) in row.iter().enumerate() {
                        pal_rate += w_out.est_signed(CTX_CCC_COLOR + ch * 6, val);
                    }
                }

                let mut idx_map = [0u8; 64];
                let mut out_buf = [0u8; 4 * 64];
                let out_px = out_buf.as_chunks_mut::<4>().0;
                let mut dist = 0u64;
                let mut idx_rate = 0u32;
                let mut used_mask = 0u8;
                for j in 0..bh {
                    for i in 0..bw {
                        let left_i = if i > 0 {
                            idx_map[j * 8 + i - 1]
                        } else if j > 0 {
                            idx_map[(j - 1) * 8]
                        } else {
                            0
                        };
                        let top_i = if j > 0 {
                            idx_map[(j - 1) * 8 + i]
                        } else {
                            left_i
                        };
                        let (act, trans) = samples[j * bw + i];
                        let mut best_ci = 0u8;
                        let mut best_d = 0u64;
                        let mut best_r = 0u32;
                        let mut best_px_rd = u64::MAX;
                        for ci in 0..raw_k as u8 {
                            let d = px_dist(act, pal[usize::from(ci)], trans);
                            let r = est_ccc_index_bits(w_out, raw_k, left_i, top_i, ci);
                            let rd = d + ((lambda_4x * u64::from(r)) >> 8);
                            if rd < best_px_rd {
                                best_px_rd = rd;
                                best_ci = ci;
                                best_d = d;
                                best_r = r;
                            }
                        }
                        idx_map[j * 8 + i] = best_ci;
                        used_mask |= 1 << best_ci;
                        dist += best_d;
                        idx_rate += best_r;
                        let mut px = recon[(by + j) * width + bx + i];
                        let rgb_v = pal[usize::from(best_ci)];
                        if srgb {
                            px[0] = rgb_v[0] as u8;
                            px[1] = rgb_v[1] as u8;
                            px[2] = rgb_v[2] as u8;
                        } else {
                            put_rgb(&mut px, 10, rgb_v);
                        }
                        out_px[j * bw + i] = px;
                    }
                }
                if used_mask.count_ones() < 2 {
                    continue;
                }
                let total_rate = pal_rate + idx_rate;
                let total_rd = dist + ((lambda_4x * u64::from(total_rate)) >> 8);
                if best.as_ref().is_none_or(|b| total_rd < b.0) {
                    best = Some((
                        total_rd,
                        CccBlock {
                            k: raw_k,
                            dq,
                            c0_exact,
                            idx_map,
                        },
                        out_buf,
                        dist,
                        total_rate,
                    ));
                }
            }
        }
        best.map(|(_, blk, out, dist, rate)| (blk, out, dist, rate))
    }

    #[allow(clippy::too_many_arguments)]
    fn best_intra_mode(
        &self,
        recon: &[[u8; 4]],
        s: &[[u8; 4]],
        w_out: &Writer,
        bx: usize,
        by: usize,
        bw: usize,
        bh: usize,
        has_top: bool,
        has_left: bool,
        top_m: u8,
        left_m: u8,
        mstep: i32,
        all_modes: bool,
    ) -> IntraMode {
        let width = self.info.width as usize;
        let (bits, mask) = layout(self.info.color);
        let mut cand_buf = [[0u32; 3]; 256];
        let mut best_mode = IntraMode::Dc;
        let mut best_score = u64::MAX;
        let modes = if all_modes {
            &[
                IntraMode::Dc,
                IntraMode::Planar,
                IntraMode::Vertical,
                IntraMode::Horizontal,
                IntraMode::Paeth,
                IntraMode::DiagDr,
                IntraMode::DiagDl,
            ][..]
        } else {
            &[
                IntraMode::Dc,
                IntraMode::Planar,
                IntraMode::Vertical,
                IntraMode::Horizontal,
                IntraMode::Paeth,
            ][..]
        };
        let step_px = if bw == 16 && !all_modes { 2 } else { 1 };
        for &m in modes {
            predict(recon, width, bits, bx, by, bw, bh, m, &mut cand_buf[..bw * bh]);
            let mut sad = 0u64;
            for j in (0..bh).step_by(step_px) {
                for i in (0..bw).step_by(step_px) {
                    let act = sample_rgb(&s[(by + j) * width + bx + i], bits, mask);
                    let pr = cand_buf[j * bw + i];
                    sad += u64::from(act[0].abs_diff(pr[0]))
                        + 2 * u64::from(act[1].abs_diff(pr[1]))
                        + u64::from(act[2].abs_diff(pr[2]));
                }
            }
            let sad_scaled = if step_px == 2 { sad * 4 } else { sad };
            let mbits = u64::from(est_mode_bits(w_out, m as u8, has_top, has_left, top_m, left_m));
            let score = sad_scaled + ((mstep as u64 * mbits) >> 4);
            if score < best_score {
                best_score = score;
                best_mode = m;
            }
        }
        best_mode
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_tile_band(
        &self,
        w_out: &mut Writer,
        band_info: ClipInfo,
        tile_y0: usize,
        s: &[[u8; 4]],
        recon: &mut [[u8; 4]],
        aq_map: &[u8],
        blk_info: &mut [u8],
        step: i32,
        band_cap: usize,
        tail_fixed: usize,
        full_rdo: bool,
        aq_enabled: bool,
        cfl_enabled: bool,
        ibc_enabled: bool,
        ccc_enabled: bool,
        allow_partial_skip: bool,
    ) -> Result<(), u64> {
        let (w, h) = (band_info.width as usize, band_info.height as usize);
        let (bits, mask) = layout(band_info.color);
        let mb_cols = w.div_ceil(16);
        let mb_rows = h.div_ceil(16);
        let total_mbs = mb_cols * mb_rows;
        let b8_cols = w.div_ceil(8);
        let b8_rows = h.div_ceil(8);
        let mut dc_mem = vec![0u8; b8_cols * 12];
        let mut dc = DcRow::from_slice(&mut dc_mem);
        let mut skip_above = vec![0u8; mb_cols];
        let mut imode_above = vec![0u8; b8_cols];
        let mut last_ibc = [0i32; 2];
        let mut pred_buf = [[0u32; 3]; 256];
        let mut pred_buf2 = [[0u32; 3]; 256];
        let mut any_ibc_used = false;

        let write_recon = |recon: &mut [[u8; 4]], bx: usize, by: usize, bw: usize, bh: usize, px_bytes: &[u8]| {
            let src_px = px_bytes.as_chunks::<4>().0;
            for j in 0..bh {
                recon[(by + j) * w + bx..(by + j) * w + bx + bw]
                    .copy_from_slice(&src_px[j * bw..(j + 1) * bw]);
            }
        };

        for (mby_idx, mby) in (0..h).step_by(16).enumerate() {
            let mh = 16.min(h - mby);
            let mut skip_left = 0u8;
            let mut imode_left = [0u8; 2];
            for (mbx_idx, mx) in (0..w).step_by(16).enumerate() {
                if (!allow_partial_skip || self.intra) && w_out.len() + 4 > band_cap {
                    let done = (mby_idx * mb_cols + mbx_idx).max(1) as u64;
                    return Err((w_out.len() as u64 + 4) * (total_mbs as u64) / done);
                }
                let rem_mbs = total_mbs - (mby_idx * mb_cols + mbx_idx);
                let tail_reserve = tail_fixed + rem_mbs / 16 + 2;
                let mw = 16.min(w - mx);
                let b8x = mbx_idx * 2;
                let b8y = mby_idx * 2;
                let can_split = mw > 8 || mh > 8;
                let aq_idx = if aq_enabled {
                    usize::from(aq_map[mby_idx * mb_cols + mbx_idx])
                } else {
                    2
                };
                let mstep = aq_step(step, aq_idx);
                let lstep = if mstep < step {
                    ((step + 2 * mstep) / 3).max(2) as u64
                } else {
                    ((2 * step + mstep) / 3).max(2) as u64
                };
                let lambda_4x = (9 * lstep * lstep / 4).max(1);
                let qcell_16 = (mw * mh) as u64 * (mstep as u64).pow(2);
                let smooth_thresh_16 = qcell_16 * 2;

                // 1) Check fast MB skip on Delta frames (compute RDO skip metrics for reuse)
                let mut localized = false;
                let mut mb_tex_collapse = false;
                let mut skip_info: Option<(u64, u64, usize)> = None;
                if !self.intra {
                    let s_ctx =
                        usize::from(skip_left != 0) + usize::from(skip_above[mbx_idx] != 0);
                    if allow_partial_skip && w_out.len() + tail_reserve + 4 > band_cap {
                        emit_mb_skip(
                            w_out,
                            s_ctx,
                            mbx_idx,
                            b8x,
                            b8_cols,
                            &mut skip_left,
                            &mut skip_above,
                            &mut dc,
                            &mut imode_left,
                            &mut imode_above,
                        );
                        continue;
                    }
                    mb_tex_collapse = self.natural_scene
                        && self.frame_median >= 180
                        && (if bits == 8 { 24..=180 } else { 96..=720 }).contains(&mstep)
                        && {
                            let sv = luma_var_8bit(s, w, bits, mask, mx, mby, mw, mh, 2);
                            (5..=110).contains(&sv)
                                && sv * 3 < self.frame_median
                                && luma_var_8bit(recon, w, bits, mask, mx, mby, mw, mh, 2) * 2 < sv
                        };
                    let mut q_dist = [0u64; 4];
                    for (qi, (qy_idx, qx_idx)) in [(0, 0), (0, 1), (1, 0), (1, 1)].into_iter().enumerate() {
                        let bx = mx + qx_idx * 8;
                        let by = mby + qy_idx * 8;
                        if bx < w && by < h {
                            q_dist[qi] = block_skip_dist(
                                s,
                                recon,
                                w,
                                bits,
                                mask,
                                band_info.color,
                                bx,
                                by,
                                8.min(w - bx),
                                8.min(h - by),
                            );
                        }
                    }
                    let skip_dist: u64 = q_dist.iter().sum();
                    localized = q_dist.into_iter().max().unwrap_or(0) * 2 > skip_dist;
                    let skip_rd = skip_dist
                        + ((lambda_4x * u64::from(w_out.est_bit(CTX_MB_SKIP + s_ctx, false))) >> 8);
                    // Skip immediately only when total skip distortion cannot beat coding cost.
                    if skip_dist == 0 || (!mb_tex_collapse && skip_dist <= ((lambda_4x * 384) >> 8)) {
                        emit_mb_skip(
                            w_out,
                            s_ctx,
                            mbx_idx,
                            b8x,
                            b8_cols,
                            &mut skip_left,
                            &mut skip_above,
                            &mut dc,
                            &mut imode_left,
                            &mut imode_above,
                        );
                        continue;
                    }
                    skip_info = Some((skip_dist, skip_rd, s_ctx));
                }

                // 2) Evaluate Intra_16, IBC_16 (if enabled), and Inter_16 / Inter_16+Blend
                let dc_pred_intra16 = dc.peek(b8x, mby == 0, true);
                let dc_pred_inter16 = if self.intra {
                    dc_pred_intra16
                } else {
                    dc.peek(b8x, mby == 0, false)
                };
                let intra_mode_16 = self.best_intra_mode(
                    recon,
                    s,
                    w_out,
                    mx,
                    mby,
                    mw,
                    mh,
                    mby > 0,
                    mx > 0,
                    imode_above[b8x],
                    imode_left[0],
                    mstep,
                    full_rdo,
                );
                predict(
                    recon,
                    w,
                    bits,
                    mx,
                    mby,
                    mw,
                    mh,
                    intra_mode_16,
                    &mut pred_buf[..mw * mh],
                );
                let (pqs_intra16, px_intra16, d_intra16, r_intra16) = self.encode_tx16(
                    recon,
                    s,
                    w_out,
                    mx,
                    mby,
                    mw,
                    mh,
                    mstep,
                    cfl_enabled,
                    Some(&pred_buf[..mw * mh]),
                    false,
                    dc_pred_intra16,
                    full_rdo,
                    lambda_4x,
                    true,
                );
                let intra16_rd = d_intra16
                    + ((lambda_4x
                        * u64::from(
                            r_intra16
                                + est_mode_bits(
                                    w_out,
                                    intra_mode_16 as u8,
                                    mby > 0,
                                    mx > 0,
                                    imode_above[b8x],
                                    imode_left[0],
                                )
                                + if aq_enabled { est_aq_bits(w_out, aq_idx) } else { 0 },
                        ))
                        >> 8);

                // Check IBC 16x16
                let ibc16_cand = if ibc_enabled && mw >= 8 && mh >= 8 {
                    self.ibc_table
                        .search(s, recon, band_info, mx, mby, mx, mby, mw, mh, last_ibc, tile_y0)
                        .map(|(mv, dist)| (mv, dist, est_ibc_mv_bits(w_out, mv, last_ibc)))
                } else {
                    None
                };

                let aq_bits = if aq_enabled { est_aq_bits(w_out, aq_idx) } else { 0 };
                let (inter16_opt, use_intra_mb) = if self.intra {
                    (None, true)
                } else {
                    let res = self.encode_tx16(
                        recon,
                        s,
                        w_out,
                        mx,
                        mby,
                        mw,
                        mh,
                        mstep,
                        cfl_enabled,
                        None,
                        false,
                        dc_pred_inter16,
                        full_rdo,
                        lambda_4x,
                        false,
                    );
                    let blend_avail = mby > 0 || mx > 0;
                    let no_blend_rate = res.3
                        + aq_bits
                        + if blend_avail {
                            w_out.est_bit(CTX_MB_MODE + 5, false)
                        } else {
                            0
                        };
                    let res_rd = res.2 + ((lambda_4x * u64::from(no_blend_rate)) >> 8);
                    let mut best_inter = (res, IntraMode::Dc, false, res_rd);
                    if blend_avail && (!localized || best_inter.0.2 > qcell_16) {
                        let mut plain_sad = 0u64;
                        let mut sad_mode = 0u64;
                        for j in (0..mh).step_by(2) {
                            for i in (0..mw).step_by(2) {
                                let act = sample_rgb(&s[(mby + j) * w + mx + i], bits, mask);
                                let pmc = sample_rgb(&recon[(mby + j) * w + mx + i], bits, mask);
                                let pr = pred_buf[j * mw + i];
                                plain_sad += u64::from(act[0].abs_diff(pmc[0]))
                                    + 2 * u64::from(act[1].abs_diff(pmc[1]))
                                    + u64::from(act[2].abs_diff(pmc[2]));
                                sad_mode += u64::from(act[0].abs_diff((pmc[0] + pr[0] + 1) >> 1))
                                    + 2 * u64::from(act[1].abs_diff((pmc[1] + pr[1] + 1) >> 1))
                                    + u64::from(act[2].abs_diff((pmc[2] + pr[2] + 1) >> 1));
                            }
                        }
                        let mut use_planar = false;
                        let mut best_bsad = sad_mode;
                        let mut cand_mode = intra_mode_16;
                        if intra_mode_16 != IntraMode::Planar {
                            predict(
                                recon,
                                w,
                                bits,
                                mx,
                                mby,
                                mw,
                                mh,
                                IntraMode::Planar,
                                &mut pred_buf2[..mw * mh],
                            );
                            let mut sad_planar = 0u64;
                            for j in (0..mh).step_by(2) {
                                for i in (0..mw).step_by(2) {
                                    let act = sample_rgb(&s[(mby + j) * w + mx + i], bits, mask);
                                    let pmc = sample_rgb(&recon[(mby + j) * w + mx + i], bits, mask);
                                    let pr = pred_buf2[j * mw + i];
                                    sad_planar += u64::from(act[0].abs_diff((pmc[0] + pr[0] + 1) >> 1))
                                        + 2 * u64::from(act[1].abs_diff((pmc[1] + pr[1] + 1) >> 1))
                                        + u64::from(act[2].abs_diff((pmc[2] + pr[2] + 1) >> 1));
                                }
                            }
                            if sad_planar < best_bsad {
                                best_bsad = sad_planar;
                                cand_mode = IntraMode::Planar;
                                use_planar = true;
                            }
                        }
                        if best_bsad * 100 < plain_sad * 95 {
                            let b_pred = if use_planar {
                                &pred_buf2[..mw * mh]
                            } else {
                                &pred_buf[..mw * mh]
                            };
                            let res_b = self.encode_tx16(
                                recon,
                                s,
                                w_out,
                                mx,
                                mby,
                                mw,
                                mh,
                                mstep,
                                cfl_enabled,
                                Some(b_pred),
                                true,
                                dc_pred_inter16,
                                full_rdo,
                                lambda_4x,
                                false,
                            );
                            let b_rate = res_b.3
                                + aq_bits
                                + w_out.est_bit(CTX_MB_MODE + 5, true)
                                + est_mode_bits(
                                    w_out,
                                    cand_mode as u8,
                                    mby > 0,
                                    mx > 0,
                                    imode_above[b8x],
                                    imode_left[0],
                                );
                            let b_rd = res_b.2 + ((lambda_4x * u64::from(b_rate)) >> 8);
                            if b_rd < best_inter.3 {
                                best_inter = (res_b, cand_mode, true, b_rd);
                            }
                        }
                    }

                    let inter16_base_rd = best_inter.3;
                    let inter16_rd = inter16_base_rd
                        + ((lambda_4x * u64::from(w_out.est_bit(CTX_MB_MODE + 2, false))) >> 8);
                    let intra_mb_rd = intra16_rd
                        + ((lambda_4x * u64::from(w_out.est_bit(CTX_MB_MODE + 2, true))) >> 8);
                    let mut use_intra = intra_mb_rd < inter16_rd;
                    if !use_intra
                        && let Some((_, ibc_d, ibc_r)) = ibc16_cand
                    {
                        let ibc_mb_rd = ibc_d
                            + ((lambda_4x
                                * u64::from(
                                    ibc_r
                                        + 512
                                        + w_out.est_bit(CTX_MB_MODE + 2, true)
                                        + w_out.est_bit(CTX_MB_MODE + 1, true),
                                ))
                                >> 8);
                        if ibc_mb_rd < inter16_rd {
                            use_intra = true;
                        }
                    }

                    if let Some((skip_dist, skip_rd, s_ctx)) = skip_info {
                        if allow_partial_skip {
                            let est_q8 = if use_intra {
                                u64::from(r_intra16) + 2048
                            } else {
                                u64::from(best_inter.0.3) + 1536
                            };
                            let est_bytes = ((est_q8 as usize) + 2047) >> 11;
                            if w_out.len() + est_bytes + est_bytes / 8 + tail_reserve + 2 > band_cap {
                                emit_mb_skip(
                                    w_out,
                                    s_ctx,
                                    mbx_idx,
                                    b8x,
                                    b8_cols,
                                    &mut skip_left,
                                    &mut skip_above,
                                    &mut dc,
                                    &mut imode_left,
                                    &mut imode_above,
                                );
                                continue;
                            }
                        }
                        if !use_intra && !localized && skip_dist <= qcell_16 * 4 {
                            let split_off_rate = if can_split {
                                w_out.est_bit(CTX_MB_MODE + 4, false)
                            } else {
                                0
                            };
                            let coded_rd = inter16_rd
                                + ((lambda_4x
                                    * u64::from(
                                        w_out.est_bit(CTX_MB_SKIP + s_ctx, true) + split_off_rate,
                                    ))
                                    >> 8);
                            let cmp_coded_rd = if mb_tex_collapse && best_inter.0.2 < skip_dist {
                                best_inter.0.2 + ((coded_rd.saturating_sub(best_inter.0.2) * 11) >> 4)
                            } else {
                                coded_rd
                            };
                            if skip_rd <= cmp_coded_rd {
                                emit_mb_skip(
                                    w_out,
                                    s_ctx,
                                    mbx_idx,
                                    b8x,
                                    b8_cols,
                                    &mut skip_left,
                                    &mut skip_above,
                                    &mut dc,
                                    &mut imode_left,
                                    &mut imode_above,
                                );
                                continue;
                            }
                        }
                        w_out.bit(CTX_MB_SKIP + s_ctx, true);
                        skip_left = 0;
                        skip_above[mbx_idx] = 0;
                    }
                    (Some(best_inter), use_intra)
                };

                if use_intra_mb {
                    if !self.intra {
                        w_out.bit(CTX_MB_MODE + 2, true);
                    }
                    // Compare Intra_16 vs Intra_8x8 vs IBC_16
                    let use_ibc16 = if let Some((_mv, ibc_d, ibc_r)) = ibc16_cand {
                        let ibc_rd = ibc_d
                            + ((lambda_4x
                                * u64::from(ibc_r + w_out.est_bit(CTX_MB_MODE + 1, true) + 256))
                                >> 8);
                        let intra_flag_rd = intra16_rd
                            + ((lambda_4x * u64::from(w_out.est_bit(CTX_MB_MODE + 1, false)))
                                >> 8);
                        ibc_rd < intra_flag_rd
                    } else {
                        false
                    };

                    if use_ibc16 {
                        let (mv, d_nores, _) = ibc16_cand.unwrap();
                        any_ibc_used = true;
                        w_out.bit(CTX_MB_MODE + 1, true);
                        write_ibc_mv(w_out, mv, &mut last_ibc);
                        let (sx, sy) = valid_ibc(mx, mby, mx, mby, mw, mh, w, h, mv[0], mv[1]).unwrap();
                        copy_ibc(recon, band_info, sx, sy, mx, mby, mw, mh);
                        let (pqs, px_out, d_res, r_res) = self.encode_tx16(
                            recon, s, w_out, mx, mby, mw, mh, mstep, cfl_enabled, None, false,
                            dc_pred_intra16, full_rdo, lambda_4x, true,
                        );
                        let has_res = (d_res + ((lambda_4x * u64::from(r_res + aq_bits + 256)) >> 8))
                            < (d_nores + ((lambda_4x * 256) >> 8))
                            && pqs.iter().any(|p| p.cbf || p.alpha != 0);
                        w_out.bit(CTX_BLK_SKIP, has_res);
                        let _ = dc.predict(b8x, mby == 0, true);
                        let stored = if has_res {
                            if aq_enabled {
                                write_aq(w_out, aq_idx);
                            }
                            write_tx16_planes(
                                w_out,
                                dc_pred_intra16,
                                cfl_enabled,
                                true,
                                &pqs,
                            );
                            write_recon(recon, mx, mby, mw, mh, &px_out[..mw * mh * 4]);
                            [pqs[0].dc_q / 2, pqs[1].dc_q / 2, pqs[2].dc_q / 2]
                        } else {
                            [0; 3]
                        };
                        dc.store(b8x, stored);
                        if b8x + 1 < b8_cols {
                            dc.store(b8x + 1, stored);
                        }
                        imode_left = [0, 0];
                        imode_above[b8x] = 0;
                        if b8x + 1 < b8_cols {
                            imode_above[b8x + 1] = 0;
                        }
                        let flag = BLK_IS16 | if has_res { BLK_CODED } else { 0 };
                        for dy in 0..2 {
                            for dx in 0..2 {
                                if b8y + dy < b8_rows && b8x + dx < b8_cols {
                                    blk_info[(b8y + dy) * b8_cols + b8x + dx] = flag;
                                }
                            }
                        }
                        continue;
                    }

                    // Evaluate INTRA_8x8 if split is legal and helpful
                    let try_split_intra = can_split
                        && !(allow_partial_skip && w_out.len() + tail_reserve + 64 > band_cap)
                        && d_intra16 > 0
                        && if ccc_enabled || ibc_enabled {
                            !(pqs_intra16[0].last == 0 && d_intra16 <= smooth_thresh_16 / 4)
                        } else {
                            !(pqs_intra16[0].last <= 1 && d_intra16 <= smooth_thresh_16)
                                && (full_rdo || d_intra16 > qcell_16 * 3)
                        };
                    let mut use_split = false;
                    if try_split_intra {
                        let mut rd_split = (lambda_4x
                            * u64::from(
                                (if ibc_enabled { w_out.est_bit(CTX_MB_MODE + 1, false) } else { 0 })
                                    + w_out.est_bit(CTX_MB_MODE, true)
                                    + aq_bits,
                            ))
                            >> 8;
                        // Simulate in-place on `recon` and restore the `mw × mh` macroblock afterwards
                        let mut sim_dc = dc_pred_intra16;
                        let mut sim_last_ibc = last_ibc;
                        let mut sim_row0 = [
                            imode_above[b8x],
                            if b8x + 1 < b8_cols { imode_above[b8x + 1] } else { 0 },
                        ];
                        let mut sim_left = imode_left;
                        let mut saved_mb = [[0u8; 4]; 256];
                        for j in 0..mh {
                            saved_mb[j * mw..(j + 1) * mw]
                                .copy_from_slice(&recon[(mby + j) * w + mx..(mby + j) * w + mx + mw]);
                        }
                        for (qy_idx, qx_idx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                            let bx = mx + qx_idx * 8;
                            let by = mby + qy_idx * 8;
                            if bx >= w || by >= h {
                                continue;
                            }
                            let bw = 8.min(w - bx);
                            let bh = 8.min(h - by);
                            let top_m = if qy_idx == 0 {
                                imode_above[b8x + qx_idx]
                            } else {
                                sim_row0[qx_idx]
                            };
                            let m8 = self.best_intra_mode(
                                recon,
                                s,
                                w_out,
                                bx,
                                by,
                                bw,
                                bh,
                                by > 0,
                                bx > 0,
                                top_m,
                                sim_left[qy_idx],
                                mstep,
                                full_rdo,
                            );
                            predict(
                                recon,
                                w,
                                bits,
                                bx,
                                by,
                                bw,
                                bh,
                                m8,
                                &mut pred_buf2[..bw * bh],
                            );
                            let (is4, pqs8, out8, d8, r8) = self.encode_tx8(
                                recon,
                                s,
                                w_out,
                                bx,
                                by,
                                bw,
                                bh,
                                mstep,
                                cfl_enabled,
                                Some(&pred_buf2[..bw * bh]),
                                false,
                                sim_dc,
                                full_rdo,
                                full_rdo,
                                lambda_4x,
                                true,
                            );
                            let mbits = est_mode_bits(
                                w_out,
                                m8 as u8,
                                by > 0,
                                bx > 0,
                                top_m,
                                sim_left[qy_idx],
                            );
                            let mut q_rd = d8
                                + ((lambda_4x
                                    * u64::from(
                                        r8
                                            + mbits
                                            + if ibc_enabled {
                                                w_out.est_bit(CTX_BLK_MODE, false)
                                            } else {
                                                0
                                            }
                                            + if ccc_enabled {
                                                w_out.est_bit(CTX_BLK_MODE + 1, false)
                                            } else {
                                                0
                                            },
                                    ))
                                    >> 8);
                            let mut picked = 0u8; // 0=intra, 1=ibc, 2=ccc
                            let mut sim_ibc_mv = [0i32; 2];
                            let mut sim_ccc_out = [0u8; 4 * 64];
                            if ibc_enabled
                                && bw >= 8
                                && bh >= 8
                                && let Some((mv, ibc_d)) = self.ibc_table.search(
                                    s,
                                    recon,
                                    band_info,
                                    mx,
                                    mby,
                                    bx,
                                    by,
                                    bw,
                                    bh,
                                    sim_last_ibc,
                                    tile_y0,
                                )
                            {
                                let ibc_rd = ibc_d
                                    + ((lambda_4x
                                        * u64::from(
                                            est_ibc_mv_bits(w_out, mv, sim_last_ibc)
                                                + w_out.est_bit(CTX_BLK_MODE, true)
                                                + 256,
                                        ))
                                        >> 8);
                                if ibc_rd < q_rd {
                                    q_rd = ibc_rd;
                                    picked = 1;
                                    sim_ibc_mv = mv;
                                }
                            }
                            if picked == 0
                                && ccc_enabled
                                && d8 > 0
                                && let Some((_, ccc_out, ccc_d, ccc_r)) = self.encode_ccc8(
                                    recon, s, w_out, bx, by, bw, bh, mstep, lambda_4x,
                                )
                            {
                                let ccc_rd = ccc_d
                                    + ((lambda_4x
                                        * u64::from(
                                            ccc_r
                                                + if ibc_enabled {
                                                    w_out.est_bit(CTX_BLK_MODE, false)
                                                } else {
                                                    0
                                                }
                                                + w_out.est_bit(CTX_BLK_MODE + 1, true),
                                        ))
                                        >> 8);
                                if ccc_rd < q_rd {
                                    q_rd = ccc_rd;
                                    picked = 2;
                                    sim_ccc_out = ccc_out;
                                }
                            }
                            match picked {
                                1 => {
                                    let (sx, sy) = valid_ibc(
                                        mx, mby, bx, by, bw, bh, w, h, sim_ibc_mv[0], sim_ibc_mv[1],
                                    )
                                    .unwrap();
                                    copy_ibc(recon, band_info, sx, sy, bx, by, bw, bh);
                                    sim_last_ibc = sim_ibc_mv;
                                    sim_dc = [0; 3];
                                    if qy_idx == 0 {
                                        sim_row0[qx_idx] = 0;
                                    }
                                    sim_left[qy_idx] = 0;
                                }
                                2 => {
                                    write_recon(recon, bx, by, bw, bh, &sim_ccc_out[..bw * bh * 4]);
                                    sim_dc = [0; 3];
                                    if qy_idx == 0 {
                                        sim_row0[qx_idx] = 0;
                                    }
                                    sim_left[qy_idx] = 0;
                                }
                                _ => {
                                    write_recon(recon, bx, by, bw, bh, &out8[..bw * bh * 4]);
                                    sim_dc = dc8_of(is4, &pqs8);
                                    if qy_idx == 0 {
                                        sim_row0[qx_idx] = m8 as u8;
                                    }
                                    sim_left[qy_idx] = m8 as u8;
                                }
                            }
                            rd_split += q_rd;
                        }
                        for j in 0..mh {
                            recon[(mby + j) * w + mx..(mby + j) * w + mx + mw]
                                .copy_from_slice(&saved_mb[j * mw..(j + 1) * mw]);
                        }
                        let rd_16_full = intra16_rd
                            + ((lambda_4x
                                * u64::from(
                                    (if ibc_enabled { w_out.est_bit(CTX_MB_MODE + 1, false) } else { 0 })
                                        + w_out.est_bit(CTX_MB_MODE, false),
                                ))
                                >> 8);
                        use_split = rd_split < rd_16_full;
                    }

                    if ibc_enabled {
                        w_out.bit(CTX_MB_MODE + 1, false);
                    }
                    if can_split {
                        w_out.bit(CTX_MB_MODE, use_split);
                    }
                    if !use_split {
                        write_mode(
                            w_out,
                            intra_mode_16 as u8,
                            mby > 0,
                            mx > 0,
                            imode_above[b8x],
                            imode_left[0],
                        );
                        if aq_enabled {
                            write_aq(w_out, aq_idx);
                        }
                        let _ = dc.predict(b8x, mby == 0, true);
                        write_tx16_planes(
                            w_out,
                            dc_pred_intra16,
                            cfl_enabled,
                            true,
                            &pqs_intra16,
                        );
                        write_recon(recon, mx, mby, mw, mh, &px_intra16[..mw * mh * 4]);
                        let stored = [
                            pqs_intra16[0].dc_q / 2,
                            pqs_intra16[1].dc_q / 2,
                            pqs_intra16[2].dc_q / 2,
                        ];
                        dc.store(b8x, stored);
                        if b8x + 1 < b8_cols {
                            dc.store(b8x + 1, stored);
                        }
                        let m = intra_mode_16 as u8;
                        imode_left = [m, m];
                        imode_above[b8x] = m;
                        if b8x + 1 < b8_cols {
                            imode_above[b8x + 1] = m;
                        }
                        let flag = BLK_IS16 | BLK_CODED;
                        for dy in 0..2 {
                            for dx in 0..2 {
                                if b8y + dy < b8_rows && b8x + dx < b8_cols {
                                    blk_info[(b8y + dy) * b8_cols + b8x + dx] = flag;
                                }
                            }
                        }
                    } else {
                        if aq_enabled {
                            write_aq(w_out, aq_idx);
                        }
                        for (qy_idx, qx_idx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                            let bx = mx + qx_idx * 8;
                            let by = mby + qy_idx * 8;
                            if bx >= w || by >= h {
                                continue;
                            }
                            let bw = 8.min(w - bx);
                            let bh = 8.min(h - by);
                            let qb8x = b8x + qx_idx;
                            let qb8y = b8y + qy_idx;
                            let dc_pred = dc.predict(qb8x, by == 0, true);
                            let m8 = self.best_intra_mode(
                                recon,
                                s,
                                w_out,
                                bx,
                                by,
                                bw,
                                bh,
                                by > 0,
                                bx > 0,
                                imode_above[qb8x],
                                imode_left[qy_idx],
                                mstep,
                                full_rdo,
                            );
                            predict(
                                recon,
                                w,
                                bits,
                                bx,
                                by,
                                bw,
                                bh,
                                m8,
                                &mut pred_buf[..bw * bh],
                            );
                            let (is_4x4, pqs8, out8, d8, r8) = self.encode_tx8(
                                recon,
                                s,
                                w_out,
                                bx,
                                by,
                                bw,
                                bh,
                                mstep,
                                cfl_enabled,
                                Some(&pred_buf[..bw * bh]),
                                false,
                                dc_pred,
                                full_rdo,
                                full_rdo,
                                lambda_4x,
                                true,
                            );
                            let intra8_rd = d8
                                + ((lambda_4x
                                    * u64::from(
                                        r8
                                            + est_mode_bits(
                                                w_out,
                                                m8 as u8,
                                                by > 0,
                                                bx > 0,
                                                imode_above[qb8x],
                                                imode_left[qy_idx],
                                            ),
                                    ))
                                    >> 8);
                            let ccc_cand = if ccc_enabled && d8 > 0 {
                                self.encode_ccc8(
                                    recon, s, w_out, bx, by, bw, bh, mstep, lambda_4x,
                                )
                            } else {
                                None
                            };
                            let (best_spatial_rd, use_ccc) = if let Some((_, _, ccc_d, ccc_r)) =
                                &ccc_cand
                            {
                                let ccc_rd = ccc_d
                                    + ((lambda_4x
                                        * u64::from(*ccc_r + w_out.est_bit(CTX_BLK_MODE + 1, true)))
                                        >> 8);
                                let i8_rd = intra8_rd
                                    + ((lambda_4x * u64::from(w_out.est_bit(CTX_BLK_MODE + 1, false)))
                                        >> 8);
                                if ccc_rd < i8_rd {
                                    (ccc_rd, true)
                                } else {
                                    (i8_rd, false)
                                }
                            } else if ccc_enabled {
                                (
                                    intra8_rd
                                        + ((lambda_4x
                                            * u64::from(w_out.est_bit(CTX_BLK_MODE + 1, false)))
                                            >> 8),
                                    false,
                                )
                            } else {
                                (intra8_rd, false)
                            };
                            let ibc8 = if ibc_enabled && bw >= 8 && bh >= 8 {
                                self.ibc_table
                                    .search(s, recon, band_info, mx, mby, bx, by, bw, bh, last_ibc, tile_y0)
                                    .filter(|&(mv, ibc_d)| {
                                        let ibc_rd = ibc_d
                                            + ((lambda_4x
                                                * u64::from(
                                                    est_ibc_mv_bits(w_out, mv, last_ibc)
                                                        + w_out.est_bit(CTX_BLK_MODE, true)
                                                        + 256,
                                                ))
                                                >> 8);
                                        let sp_rd = best_spatial_rd
                                            + ((lambda_4x * u64::from(w_out.est_bit(CTX_BLK_MODE, false)))
                                                >> 8);
                                        ibc_rd < sp_rd
                                    })
                            } else {
                                None
                            };
                            if let Some((mv, d_nores)) = ibc8 {
                                any_ibc_used = true;
                                w_out.bit(CTX_BLK_MODE, true);
                                write_ibc_mv(w_out, mv, &mut last_ibc);
                                let (sx, sy) =
                                    valid_ibc(mx, mby, bx, by, bw, bh, w, h, mv[0], mv[1]).unwrap();
                                copy_ibc(recon, band_info, sx, sy, bx, by, bw, bh);
                                let (ibc_4, ibc_pqs, ibc_out, d_res, r_res) = self.encode_tx8(
                                    recon, s, w_out, bx, by, bw, bh, mstep, cfl_enabled, None,
                                    false, dc_pred, full_rdo, false, lambda_4x, true,
                                );
                                let has_res = (d_res + ((lambda_4x * u64::from(r_res + 256)) >> 8))
                                    < (d_nores + ((lambda_4x * 256) >> 8))
                                    && ibc_pqs.any_coded();
                                w_out.bit(CTX_BLK_SKIP + 1, has_res);
                                let stored = if has_res {
                                    write_tx8_planes(
                                        w_out,
                                        bw,
                                        bh,
                                        dc_pred,
                                        cfl_enabled,
                                        true,
                                        ibc_4,
                                        &ibc_pqs,
                                    );
                                    write_recon(recon, bx, by, bw, bh, &ibc_out[..bw * bh * 4]);
                                    dc8_of(ibc_4, &ibc_pqs)
                                } else {
                                    [0; 3]
                                };
                                dc.store(qb8x, stored);
                                imode_left[qy_idx] = 0;
                                imode_above[qb8x] = 0;
                                blk_info[qb8y * b8_cols + qb8x] = u8::from(has_res);
                            } else {
                                if ibc_enabled {
                                    w_out.bit(CTX_BLK_MODE, false);
                                }
                                if use_ccc {
                                    let (ccc_blk, ccc_out, _, _) = ccc_cand.unwrap();
                                    w_out.bit(CTX_BLK_MODE + 1, true);
                                    write_ccc8(w_out, bw, bh, &ccc_blk);
                                    write_recon(recon, bx, by, bw, bh, &ccc_out[..bw * bh * 4]);
                                    dc.store(qb8x, [0; 3]);
                                    imode_left[qy_idx] = 0;
                                    imode_above[qb8x] = 0;
                                    blk_info[qb8y * b8_cols + qb8x] = 0;
                                } else {
                                    if ccc_enabled {
                                        w_out.bit(CTX_BLK_MODE + 1, false);
                                    }
                                    write_mode(
                                        w_out,
                                        m8 as u8,
                                        by > 0,
                                        bx > 0,
                                        imode_above[qb8x],
                                        imode_left[qy_idx],
                                    );
                                    write_tx8_planes(
                                        w_out,
                                        bw,
                                        bh,
                                        dc_pred,
                                        cfl_enabled,
                                        true,
                                        is_4x4,
                                        &pqs8,
                                    );
                                    write_recon(recon, bx, by, bw, bh, &out8[..bw * bh * 4]);
                                    dc.store(qb8x, dc8_of(is_4x4, &pqs8));
                                    let m = m8 as u8;
                                    imode_left[qy_idx] = m;
                                    imode_above[qb8x] = m;
                                    blk_info[qb8y * b8_cols + qb8x] = BLK_CODED;
                                }
                            }
                        }
                    }
                    continue;
                }

                // 3) Delta Frame non-skipped MB: Inter_16 vs Inter_8x8
                let ((pqs_inter16, px_inter16, d_inter16, _r_inter16), blend_mode, use_blend16, inter16_rd) =
                    inter16_opt.unwrap();
                w_out.bit(CTX_MB_MODE + 2, false);
                let try_split_inter = can_split
                    && !(allow_partial_skip && w_out.len() + tail_reserve + 64 > band_cap)
                    && (localized
                        || !(pqs_inter16[0].last <= 1 && d_inter16 <= smooth_thresh_16))
                    && (full_rdo || localized || d_inter16 > qcell_16 * 3);
                let mut use_split_inter = false;
                if try_split_inter {
                    let mut saved_mb = [[0u8; 4]; 256];
                    for j in 0..mh {
                        saved_mb[j * mw..(j + 1) * mw]
                            .copy_from_slice(&recon[(mby + j) * w + mx..(mby + j) * w + mx + mw]);
                    }
                    let mut rd8_sum = (lambda_4x
                        * u64::from(
                            w_out.est_bit(CTX_MB_MODE + 4, true)
                                + if aq_enabled { est_aq_bits(w_out, aq_idx) } else { 0 },
                        ))
                        >> 8;
                    let mut sim_dc = dc_pred_inter16;
                    for (qy_idx, qx_idx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                        let bx = mx + qx_idx * 8;
                        let by = mby + qy_idx * 8;
                        if bx >= w || by >= h {
                            continue;
                        }
                        let bw = 8.min(w - bx);
                        let bh = 8.min(h - by);
                        let blk_tex_collapse = self.natural_scene
                            && self.frame_median >= 180
                            && (if bits == 8 { 24..=180 } else { 96..=720 }).contains(&mstep)
                            && {
                                let sv = luma_var_8bit(s, w, bits, mask, bx, by, bw, bh, 1);
                                (5..=110).contains(&sv)
                                    && sv * 3 < self.frame_median
                                    && luma_var_8bit(recon, w, bits, mask, bx, by, bw, bh, 1) * 2
                                        < sv
                            };
                        let skip_d =
                            block_skip_dist(s, recon, w, bits, mask, band_info.color, bx, by, bw, bh);
                        let skip_rd = skip_d
                            + ((lambda_4x * u64::from(w_out.est_bit(CTX_BLK_SKIP + 2, false)))
                                >> 8);
                        if skip_d == 0
                            || (!blk_tex_collapse && skip_d <= ((lambda_4x * 256) >> 8))
                        {
                            rd8_sum += skip_rd;
                            sim_dc = [0; 3];
                            continue;
                        }
                        let (is4, pqs8, out8, d8, r8) = self.encode_tx8(
                            recon,
                            s,
                            w_out,
                            bx,
                            by,
                            bw,
                            bh,
                            mstep,
                            cfl_enabled,
                            None,
                            false,
                            sim_dc,
                            full_rdo,
                            full_rdo,
                            lambda_4x,
                            false,
                        );
                        let coded_rd = d8
                            + ((lambda_4x
                                * u64::from(
                                    r8
                                        + w_out.est_bit(CTX_BLK_SKIP + 2, true)
                                        + w_out.est_bit(CTX_BLK_MODE + 2, false),
                                ))
                                >> 8);
                        let cmp_coded_rd = if blk_tex_collapse && d8 < skip_d {
                            d8 + ((coded_rd.saturating_sub(d8) * 11) >> 4)
                        } else {
                            coded_rd
                        };
                        let mut best_q_rd = skip_rd.min(cmp_coded_rd);
                        let wrote_out = skip_rd >= cmp_coded_rd;
                        if ccc_enabled
                            && skip_rd > cmp_coded_rd
                            && d8 > 0
                            && let Some((_, ccc_out, ccc_d, ccc_r)) = self.encode_ccc8(
                                recon, s, w_out, bx, by, bw, bh, mstep, lambda_4x,
                            )
                        {
                            let ccc_rd = ccc_d
                                + ((lambda_4x
                                    * u64::from(
                                        ccc_r
                                            + w_out.est_bit(CTX_BLK_SKIP + 2, true)
                                            + w_out.est_bit(CTX_BLK_MODE + 2, true)
                                            + w_out.est_bit(CTX_BLK_MODE + 3, true)
                                            + w_out.est_bit(CTX_BLK_MODE + 4, false)
                                            + w_out.est_bit(CTX_BLK_MODE + 1, true),
                                    ))
                                    >> 8);
                            if ccc_rd < best_q_rd {
                                best_q_rd = ccc_rd;
                                write_recon(recon, bx, by, bw, bh, &ccc_out[..bw * bh * 4]);
                                sim_dc = [0; 3];
                            } else {
                                write_recon(recon, bx, by, bw, bh, &out8[..bw * bh * 4]);
                                sim_dc = dc8_of(is4, &pqs8);
                            }
                        } else if wrote_out {
                            write_recon(recon, bx, by, bw, bh, &out8[..bw * bh * 4]);
                            sim_dc = dc8_of(is4, &pqs8);
                        } else {
                            sim_dc = [0; 3];
                        }
                        rd8_sum += best_q_rd;
                    }
                    for j in 0..mh {
                        recon[(mby + j) * w + mx..(mby + j) * w + mx + mw]
                            .copy_from_slice(&saved_mb[j * mw..(j + 1) * mw]);
                    }
                    let rd16_full = inter16_rd
                        + ((lambda_4x * u64::from(w_out.est_bit(CTX_MB_MODE + 4, false))) >> 8);
                    use_split_inter = rd8_sum < rd16_full;
                }

                if can_split {
                    w_out.bit(CTX_MB_MODE + 4, use_split_inter);
                }
                if aq_enabled {
                    write_aq(w_out, aq_idx);
                }

                if !use_split_inter {
                    if mby > 0 || mx > 0 {
                        w_out.bit(CTX_MB_MODE + 5, use_blend16);
                    }
                    let m_used = if use_blend16 {
                        write_mode(
                            w_out,
                            blend_mode as u8,
                            mby > 0,
                            mx > 0,
                            imode_above[b8x],
                            imode_left[0],
                        );
                        blend_mode as u8
                    } else {
                        0
                    };
                    let _ = dc.predict(b8x, mby == 0, false);
                    write_tx16_planes(
                        w_out,
                        dc_pred_inter16,
                        cfl_enabled,
                        false,
                        &pqs_inter16,
                    );
                    write_recon(recon, mx, mby, mw, mh, &px_inter16[..mw * mh * 4]);
                    let stored = [
                        pqs_inter16[0].dc_q / 2,
                        pqs_inter16[1].dc_q / 2,
                        pqs_inter16[2].dc_q / 2,
                    ];
                    dc.store(b8x, stored);
                    if b8x + 1 < b8_cols {
                        dc.store(b8x + 1, stored);
                    }
                    imode_left = [m_used, m_used];
                    imode_above[b8x] = m_used;
                    if b8x + 1 < b8_cols {
                        imode_above[b8x + 1] = m_used;
                    }
                    let coded_res = use_blend16 || pqs_inter16.iter().any(|p| p.cbf || p.alpha != 0);
                    let flag = BLK_IS16 | if coded_res { BLK_CODED } else { 0 };
                    for dy in 0..2 {
                        for dx in 0..2 {
                            if b8y + dy < b8_rows && b8x + dx < b8_cols {
                                blk_info[(b8y + dy) * b8_cols + b8x + dx] = flag;
                            }
                        }
                    }
                } else {
                    for (qy_idx, qx_idx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                        let bx = mx + qx_idx * 8;
                        let by = mby + qy_idx * 8;
                        if bx >= w || by >= h {
                            continue;
                        }
                        let bw = 8.min(w - bx);
                        let bh = 8.min(h - by);
                        let qb8x = b8x + qx_idx;
                        let qb8y = b8y + qy_idx;

                        let skip_d =
                            block_skip_dist(s, recon, w, bits, mask, band_info.color, bx, by, bw, bh);
                        let dc_pred = dc.peek(qb8x, by == 0, false);
                        let (is4_i, pqs_i, out_i, d_i, r_i) = self.encode_tx8(
                            recon,
                            s,
                            w_out,
                            bx,
                            by,
                            bw,
                            bh,
                            mstep,
                            cfl_enabled,
                            None,
                            false,
                            dc_pred,
                            full_rdo,
                            full_rdo,
                            lambda_4x,
                            false,
                        );
                        let blk_tex_collapse = self.natural_scene
                            && self.frame_median >= 180
                            && (if bits == 8 { 24..=180 } else { 96..=720 }).contains(&mstep)
                            && {
                                let sv = luma_var_8bit(s, w, bits, mask, bx, by, bw, bh, 1);
                                (5..=110).contains(&sv)
                                    && sv * 3 < self.frame_median
                                    && luma_var_8bit(recon, w, bits, mask, bx, by, bw, bh, 1) * 2
                                        < sv
                            };
                        let skip_rd = skip_d
                            + ((lambda_4x * u64::from(w_out.est_bit(CTX_BLK_SKIP + 2, false)))
                                >> 8);
                        let inter_rd = d_i
                            + ((lambda_4x
                                * u64::from(
                                    r_i
                                        + w_out.est_bit(CTX_BLK_SKIP + 2, true)
                                        + w_out.est_bit(CTX_BLK_MODE + 2, false),
                                ))
                                >> 8);
                        let cmp_inter_rd = if blk_tex_collapse && d_i < skip_d {
                            d_i + ((inter_rd.saturating_sub(d_i) * 11) >> 4)
                        } else {
                            inter_rd
                        };
                        if skip_rd <= cmp_inter_rd {
                            w_out.bit(CTX_BLK_SKIP + 2, false);
                            dc.store(qb8x, [0; 3]);
                            imode_left[qy_idx] = 0;
                            imode_above[qb8x] = 0;
                            continue;
                        }

                        // Compare Inter vs Inter+SpatialBlend vs Intra/CCC vs IBC
                        let mut best_qmode = 0u8;
                        let mut best_rd = inter_rd;
                        let mut chosen_4 = is4_i;
                        let mut chosen_pqs = pqs_i;
                        let mut chosen_out = out_i;
                        let mut chosen_imode = IntraMode::Dc;
                        let mut chosen_ccc: Option<CccBlock> = None;

                        let try_spatial_quad = (bx > 0 || by > 0)
                            && (ccc_enabled
                                || chosen_pqs.y_last() >= 2
                                || skip_d > (bw * bh) as u64 * 4 * (mstep as u64).pow(2));
                        if try_spatial_quad {
                            let m8 = self.best_intra_mode(
                                recon,
                                s,
                                w_out,
                                bx,
                                by,
                                bw,
                                bh,
                                by > 0,
                                bx > 0,
                                imode_above[qb8x],
                                imode_left[qy_idx],
                                mstep,
                                full_rdo,
                            );
                            predict(
                                recon,
                                w,
                                bits,
                                bx,
                                by,
                                bw,
                                bh,
                                m8,
                                &mut pred_buf[..bw * bh],
                            );
                            let mbits = est_mode_bits(
                                w_out,
                                m8 as u8,
                                by > 0,
                                bx > 0,
                                imode_above[qb8x],
                                imode_left[qy_idx],
                            );
                            if full_rdo {
                                // Mode 1: Inter + Spatial Blend
                                let (is4_b, pqs_b, out_b, d_b, r_b) = self.encode_tx8(
                                    recon,
                                    s,
                                    w_out,
                                    bx,
                                    by,
                                    bw,
                                    bh,
                                    mstep,
                                    cfl_enabled,
                                    Some(&pred_buf[..bw * bh]),
                                    true,
                                    dc_pred,
                                    true,
                                    false,
                                    lambda_4x,
                                    false,
                                );
                                let blend_rd = d_b
                                    + ((lambda_4x
                                        * u64::from(
                                            r_b
                                                + mbits
                                                + w_out.est_bit(CTX_BLK_SKIP + 2, true)
                                                + w_out.est_bit(CTX_BLK_MODE + 2, true)
                                                + w_out.est_bit(CTX_BLK_MODE + 3, false),
                                        ))
                                        >> 8);
                                if blend_rd < best_rd {
                                    best_rd = blend_rd;
                                    best_qmode = 1;
                                    chosen_4 = is4_b;
                                    chosen_pqs = pqs_b;
                                    chosen_out = out_b;
                                    chosen_imode = m8;
                                }
                            }
                            let mode2_base_bits = w_out.est_bit(CTX_BLK_SKIP + 2, true)
                                + w_out.est_bit(CTX_BLK_MODE + 2, true)
                                + w_out.est_bit(CTX_BLK_MODE + 3, true)
                                + if ibc_enabled {
                                    w_out.est_bit(CTX_BLK_MODE + 4, false)
                                } else {
                                    0
                                };
                            // Mode 2a: Pure Intra
                            let (is4_s, pqs_s, out_s, d_s, r_s) = self.encode_tx8(
                                recon,
                                s,
                                w_out,
                                bx,
                                by,
                                bw,
                                bh,
                                mstep,
                                cfl_enabled,
                                Some(&pred_buf[..bw * bh]),
                                false,
                                dc_pred,
                                full_rdo,
                                full_rdo,
                                lambda_4x,
                                true,
                            );
                            let intra_rd = d_s
                                + ((lambda_4x
                                    * u64::from(
                                        r_s
                                            + mbits
                                            + mode2_base_bits
                                            + if ccc_enabled {
                                                w_out.est_bit(CTX_BLK_MODE + 1, false)
                                            } else {
                                                0
                                            },
                                    ))
                                    >> 8);
                            if intra_rd < best_rd {
                                best_rd = intra_rd;
                                best_qmode = 2;
                                chosen_4 = is4_s;
                                chosen_pqs = pqs_s;
                                chosen_out = out_s;
                                chosen_imode = m8;
                                chosen_ccc = None;
                            }
                            // Mode 2b: CCC
                            if ccc_enabled
                                && let Some((ccc_blk, ccc_out, ccc_d, ccc_r)) = self.encode_ccc8(
                                    recon, s, w_out, bx, by, bw, bh, mstep, lambda_4x,
                                )
                            {
                                let ccc_rd = ccc_d
                                    + ((lambda_4x
                                        * u64::from(
                                            ccc_r
                                                + mode2_base_bits
                                                + w_out.est_bit(CTX_BLK_MODE + 1, true),
                                        ))
                                        >> 8);
                                if ccc_rd < best_rd {
                                    best_rd = ccc_rd;
                                    best_qmode = 2;
                                    chosen_out = ccc_out;
                                    chosen_ccc = Some(ccc_blk);
                                }
                            }
                        }

                        // Mode 3: IBC
                        let mut ibc_choice = None;
                        if ibc_enabled
                            && bw >= 8
                            && bh >= 8
                            && let Some((mv, ibc_d)) =
                                self.ibc_table.search(s, recon, band_info, mx, mby, bx, by, bw, bh, last_ibc, tile_y0)
                        {
                            let ibc_rd = ibc_d
                                + ((lambda_4x
                                    * u64::from(
                                        est_ibc_mv_bits(w_out, mv, last_ibc)
                                            + w_out.est_bit(CTX_BLK_SKIP + 2, true)
                                            + w_out.est_bit(CTX_BLK_MODE + 2, true)
                                            + w_out.est_bit(CTX_BLK_MODE + 3, true)
                                            + w_out.est_bit(CTX_BLK_MODE + 4, true)
                                            + 256,
                                    ))
                                    >> 8);
                            if ibc_rd < best_rd {
                                best_qmode = 3;
                                ibc_choice = Some((mv, ibc_d));
                            }
                        }

                        w_out.bit(CTX_BLK_SKIP + 2, true);
                        let _ = dc.predict(qb8x, by == 0, false);
                        match best_qmode {
                            0 => {
                                w_out.bit(CTX_BLK_MODE + 2, false);
                                write_tx8_planes(
                                    w_out,
                                    bw,
                                    bh,
                                    dc_pred,
                                    cfl_enabled,
                                    false,
                                    chosen_4,
                                    &chosen_pqs,
                                );
                                write_recon(recon, bx, by, bw, bh, &chosen_out[..bw * bh * 4]);
                                dc.store(qb8x, dc8_of(chosen_4, &chosen_pqs));
                                imode_left[qy_idx] = 0;
                                imode_above[qb8x] = 0;
                                let coded = chosen_pqs.any_coded();
                                blk_info[qb8y * b8_cols + qb8x] = u8::from(coded);
                            }
                            1 => {
                                w_out.bit(CTX_BLK_MODE + 2, true);
                                w_out.bit(CTX_BLK_MODE + 3, false);
                                write_mode(
                                    w_out,
                                    chosen_imode as u8,
                                    by > 0,
                                    bx > 0,
                                    imode_above[qb8x],
                                    imode_left[qy_idx],
                                );
                                write_tx8_planes(
                                    w_out,
                                    bw,
                                    bh,
                                    dc_pred,
                                    cfl_enabled,
                                    false,
                                    chosen_4,
                                    &chosen_pqs,
                                );
                                write_recon(recon, bx, by, bw, bh, &chosen_out[..bw * bh * 4]);
                                dc.store(qb8x, dc8_of(chosen_4, &chosen_pqs));
                                let m = chosen_imode as u8;
                                imode_left[qy_idx] = m;
                                imode_above[qb8x] = m;
                                blk_info[qb8y * b8_cols + qb8x] = BLK_CODED;
                            }
                            2 => {
                                w_out.bit(CTX_BLK_MODE + 2, true);
                                w_out.bit(CTX_BLK_MODE + 3, true);
                                if ibc_enabled {
                                    w_out.bit(CTX_BLK_MODE + 4, false);
                                }
                                if let Some(ccc_blk) = chosen_ccc {
                                    w_out.bit(CTX_BLK_MODE + 1, true);
                                    write_ccc8(w_out, bw, bh, &ccc_blk);
                                    write_recon(recon, bx, by, bw, bh, &chosen_out[..bw * bh * 4]);
                                    dc.store(qb8x, [0; 3]);
                                    imode_left[qy_idx] = 0;
                                    imode_above[qb8x] = 0;
                                    blk_info[qb8y * b8_cols + qb8x] = 0;
                                } else {
                                    if ccc_enabled {
                                        w_out.bit(CTX_BLK_MODE + 1, false);
                                    }
                                    write_mode(
                                        w_out,
                                        chosen_imode as u8,
                                        by > 0,
                                        bx > 0,
                                        imode_above[qb8x],
                                        imode_left[qy_idx],
                                    );
                                    write_tx8_planes(
                                        w_out,
                                        bw,
                                        bh,
                                        dc_pred,
                                        cfl_enabled,
                                        true,
                                        chosen_4,
                                        &chosen_pqs,
                                    );
                                    write_recon(recon, bx, by, bw, bh, &chosen_out[..bw * bh * 4]);
                                    dc.store(qb8x, dc8_of(chosen_4, &chosen_pqs));
                                    let m = chosen_imode as u8;
                                    imode_left[qy_idx] = m;
                                    imode_above[qb8x] = m;
                                    blk_info[qb8y * b8_cols + qb8x] = BLK_CODED;
                                }
                            }
                            _ => {
                                let (mv, d_nores) = ibc_choice.unwrap();
                                any_ibc_used = true;
                                w_out.bit(CTX_BLK_MODE + 2, true);
                                w_out.bit(CTX_BLK_MODE + 3, true);
                                w_out.bit(CTX_BLK_MODE + 4, true);
                                write_ibc_mv(w_out, mv, &mut last_ibc);
                                let (sx, sy) =
                                    valid_ibc(mx, mby, bx, by, bw, bh, w, h, mv[0], mv[1]).unwrap();
                                copy_ibc(recon, band_info, sx, sy, bx, by, bw, bh);
                                let (ibc_4, ibc_pqs, ibc_out, d_res, r_res) = self.encode_tx8(
                                    recon, s, w_out, bx, by, bw, bh, mstep, cfl_enabled, None,
                                    false, dc_pred, full_rdo, false, lambda_4x, true,
                                );
                                let has_res = (d_res + ((lambda_4x * u64::from(r_res + 256)) >> 8))
                                    < (d_nores + ((lambda_4x * 256) >> 8))
                                    && ibc_pqs.any_coded();
                                w_out.bit(CTX_BLK_SKIP + 1, has_res);
                                let stored = if has_res {
                                    write_tx8_planes(
                                        w_out,
                                        bw,
                                        bh,
                                        dc_pred,
                                        cfl_enabled,
                                        true,
                                        ibc_4,
                                        &ibc_pqs,
                                    );
                                    write_recon(recon, bx, by, bw, bh, &ibc_out[..bw * bh * 4]);
                                    dc8_of(ibc_4, &ibc_pqs)
                                } else {
                                    [0; 3]
                                };
                                dc.store(qb8x, stored);
                                imode_left[qy_idx] = 0;
                                imode_above[qb8x] = 0;
                                blk_info[qb8y * b8_cols + qb8x] = u8::from(has_res);
                            }
                        }
                    }
                }
            }
        }
        let _ = any_ibc_used;
        Ok(())
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn packet(
        &self,
        step: i32,
        cap: usize,
        full_rdo: bool,
        use_aq: bool,
        use_cfl: bool,
        use_ibc: bool,
        allow_partial_skip: bool,
    ) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), u64> {
        let ibc_enabled = use_ibc && self.allow_ibc;
        let ccc_enabled = ibc_enabled && self.allow_ccc;
        let aq_enabled = use_aq && self.has_aq_contrast;
        let cfl_enabled = use_cfl;
        let (w, h) = (self.info.width as usize, self.info.height as usize);
        let s = self.src.as_chunks::<4>().0;
        let mut recon_bytes = if self.intra {
            vec![0u8; self.src.len()]
        } else {
            self.warped.clone()
        };
        // Sync destination alpha in recon buffer (matching read_alpha before cosine::decode)
        for (dst, src) in recon_bytes
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.src.as_chunks::<4>().0)
        {
            super::super::set_alpha(
                dst,
                self.info.color,
                super::super::alpha(src, self.info.color),
            );
        }

        let mb_cols = w.div_ceil(16);
        let mb_rows = h.div_ceil(16);
        let b8_cols = w.div_ceil(8);
        let b8_rows = h.div_ceil(8);
        let mut blk_info = vec![0u8; b8_cols * b8_rows];
        let hdr_len = if self.scroll.is_some() { 16 } else { 4 };
        let tile_count = self.tile_count;
        let flags = u8::from(!self.vectors.is_empty())
            | (u8::from(self.scroll.is_some()) << 3)
            | (u8::from(aq_enabled) << 4)
            | (u8::from(cfl_enabled) << 6)
            | (u8::from(ibc_enabled) << 7);
        let tile_byte = ((tile_count - 1) as u8) | (u8::from(ccc_enabled) << 4);

        let mut data = Vec::new();
        data.extend_from_slice(&(step as u16).to_le_bytes());
        data.push(flags);
        data.push(tile_byte);
        if let Some(rect) = self.scroll {
            rect.write(&mut data);
        }

        if tile_count == 1 {
            let mut w_out = Writer::new();
            if !self.vectors.is_empty() {
                motion::write(&mut w_out, self.info, &self.vectors, self.mv_prec, self.obmc_on);
            }
            self.encode_tile_band(
                &mut w_out,
                self.info,
                0,
                s,
                recon_bytes.as_chunks_mut::<4>().0,
                &self.aq_map,
                &mut blk_info,
                step,
                cap,
                hdr_len + 5,
                full_rdo,
                aq_enabled,
                cfl_enabled,
                ibc_enabled,
                ccc_enabled,
                allow_partial_skip,
            )?;
            data.extend(w_out.finish());
        } else {
            let motion_bytes = if !self.vectors.is_empty() {
                let mut mw = Writer::new();
                motion::write(&mut mw, self.info, &self.vectors, self.mv_prec, self.obmc_on);
                mw.finish()
            } else {
                Vec::new()
            };
            let overhead = hdr_len
                + if !self.vectors.is_empty() {
                    4 + motion_bytes.len()
                } else {
                    0
                }
                + (tile_count - 1) * 4;
            if overhead + tile_count * 4 > cap {
                return Err((overhead + tile_count * 4) as u64);
            }
            let tiles_cap = cap - overhead;

            struct TileTask<'a> {
                band_info: ClipInfo,
                tile_y0: usize,
                src: &'a [[u8; 4]],
                recon: &'a mut [[u8; 4]],
                aq_map: &'a [u8],
                blk_info: &'a mut [u8],
                band_cap: usize,
                band_mbs: usize,
                out: Result<Vec<u8>, u64>,
            }
            let mut tasks: Vec<TileTask<'_>> = Vec::with_capacity(tile_count);
            let mut rem_recon = recon_bytes.as_chunks_mut::<4>().0;
            let mut rem_blk = &mut blk_info[..];
            for t in 0..tile_count {
                let mb_y0 = t * mb_rows / tile_count;
                let mb_y1 = (t + 1) * mb_rows / tile_count;
                let y0 = mb_y0 * 16;
                let y1 = (mb_y1 * 16).min(h);
                let band_h = y1 - y0;
                let band_b8_rows = band_h.div_ceil(8);
                let (recon_band, rest_recon) = rem_recon.split_at_mut(band_h * w);
                rem_recon = rest_recon;
                let (blk_band, rest_blk) = rem_blk.split_at_mut(band_b8_rows * b8_cols);
                rem_blk = rest_blk;
                let band_mbs = (mb_y1 - mb_y0) * mb_cols;
                let band_cap = if allow_partial_skip && !self.intra {
                    let c0 = tiles_cap * mb_y0 / mb_rows;
                    let c1 = tiles_cap * mb_y1 / mb_rows;
                    c1 - c0
                } else {
                    tiles_cap
                };
                tasks.push(TileTask {
                    band_info: ClipInfo {
                        height: band_h as u32,
                        ..self.info
                    },
                    tile_y0: y0,
                    src: &s[y0 * w..y1 * w],
                    recon: recon_band,
                    aq_map: &self.aq_map[mb_y0 * mb_cols..mb_y1 * mb_cols],
                    blk_info: blk_band,
                    band_cap,
                    band_mbs,
                    out: Ok(Vec::new()),
                });
            }
            crate::parallel::for_each_mut(&mut tasks, |_, task| {
                let mut w_out = Writer::new();
                task.out = self
                    .encode_tile_band(
                        &mut w_out,
                        task.band_info,
                        task.tile_y0,
                        task.src,
                        task.recon,
                        task.aq_map,
                        task.blk_info,
                        step,
                        task.band_cap,
                        5,
                        full_rdo,
                        aq_enabled,
                        cfl_enabled,
                        ibc_enabled,
                        ccc_enabled,
                        allow_partial_skip,
                    )
                    .map(|()| w_out.finish());
            });
            let total_mbs = mb_cols * mb_rows;
            let mut tile_bufs: Vec<Vec<u8>> = Vec::with_capacity(tile_count);
            for task in tasks {
                match task.out {
                    Ok(buf) => tile_bufs.push(buf),
                    Err(est) => {
                        let scaled = est * (total_mbs as u64) / (task.band_mbs.max(1) as u64);
                        return Err(overhead as u64 + scaled);
                    }
                }
            }
            let tiles_total: usize = tile_bufs.iter().map(Vec::len).sum();
            let total_len = overhead + tiles_total;
            if total_len > cap {
                return Err(total_len as u64);
            }
            data.reserve(total_len - data.len());
            if !self.vectors.is_empty() {
                data.extend_from_slice(&(motion_bytes.len() as u32).to_le_bytes());
                data.extend_from_slice(&motion_bytes);
            }
            for buf in &tile_bufs[..tile_count - 1] {
                data.extend_from_slice(&(buf.len() as u32).to_le_bytes());
            }
            for buf in &tile_bufs {
                data.extend_from_slice(buf);
            }
        }

        if data.len() <= cap {
            Ok((data, recon_bytes, blk_info))
        } else {
            Err(data.len() as u64)
        }
    }

    fn finalize_loop_filters(
        &self,
        mut data: Vec<u8>,
        mut recon_bytes: Vec<u8>,
        blk_info: &[u8],
        step: i32,
        cap: usize,
    ) -> (Vec<u8>, Vec<u8>) {
        let base_err = distortion(&self.src, &recon_bytes, self.info.color);
        let header_prefix = if self.scroll.is_some() { 16 } else { 4 };
        let mut deblocked = recon_bytes.clone();
        deblock(
            self.info,
            deblocked.as_chunks_mut::<4>().0,
            blk_info,
            step,
        );
        let deb_err = distortion(&self.src, &deblocked, self.info.color);
        let best_err = if deb_err < base_err {
            data[2] |= 4;
            recon_bytes = deblocked;
            deb_err
        } else {
            base_err
        };
        let wiener_min_step = if self.intra { 40 } else { 88 }
            * if self.info.color == Color::Srgb8 { 1 } else { 4 };
        let wiener_gate = if self.intra { 990 } else { 972 };
        if step >= wiener_min_step
            && data.len() + 3 <= cap
            && let Some(wp) = fit_wiener(
                self.src.as_chunks::<4>().0,
                recon_bytes.as_chunks::<4>().0,
                self.info,
                step,
            )
        {
            let mut filtered = recon_bytes.clone();
            let mut scratch = Vec::new();
            wiener(
                self.info,
                filtered.as_chunks_mut::<4>().0,
                wp,
                &mut scratch,
            );
            let w_err = distortion(&self.src, &filtered, self.info.color);
            if w_err * 1000 < best_err * wiener_gate {
                data[2] |= 32;
                let wb = [wp.t0 as u8, wp.t1 as u8, wp.thresh];
                data.splice(header_prefix..header_prefix, wb);
                recon_bytes = filtered;
            }
        }
        (data, recon_bytes)
    }

    #[cfg(test)]
    pub(crate) fn fit(&self, cap: usize) -> Option<Vec<u8>> {
        self.fit_inner(cap, false).map(|(data, _)| data)
    }

    pub(crate) fn fit_budget(&self, cap: usize, fill_cap: bool) -> Option<Vec<u8>> {
        self.fit_inner(cap, fill_cap).map(|(data, _)| data)
    }

    #[cfg(test)]
    pub(crate) fn fit_with_recon(&self, cap: usize) -> Option<(Vec<u8>, Vec<u8>)> {
        self.fit_inner(cap, false)
    }

    fn fit_inner(&self, cap: usize, fill_cap: bool) -> Option<(Vec<u8>, Vec<u8>)> {
        let (w, h) = (self.info.width as usize, self.info.height as usize);
        let bpp_milli = ((cap.max(1) as u64 * 8000) / (w * h).max(1) as u64).max(1);
        let s8_guess = ((2800 / bpp_milli.isqrt().max(1)) as i32).clamp(6, 2000);
        let mut step = if self.info.color == Color::Srgb8 {
            s8_guess
        } else {
            (s8_guess * 4).clamp(16, 8000)
        };
        let aq_min_step = if self.info.color == Color::Srgb8 { 20 } else { 80 };
        let use_cfl = true;
        let use_ibc = self.allow_ibc;

        struct FitCandidate {
            data: Vec<u8>,
            recon: Vec<u8>,
            blk: Vec<u8>,
            step: i32,
            err: u64,
        }
        let base_err = if self.intra {
            u64::MAX
        } else {
            distortion(&self.src, &self.warped, self.info.color)
        };
        // Phase 1: fast bracket search without full RDOQ
        let (mut lo, mut hi) = (2, 16384);
        let target = cap.max(1) as u64;
        let mut fitted: Option<FitCandidate> = None;
        let mut over = None;
        let mut under = None;
        let mut probes = 0usize;
        while lo <= hi {
            let max_probes = if fitted.as_ref().is_none_or(|f| f.err >= base_err) {
                9
            } else {
                7
            };
            if probes >= max_probes {
                break;
            }
            probes += 1;
            let probe_aq = self.has_aq_contrast && step >= aq_min_step;
            let size = match self.packet(step, cap, false, probe_aq, use_cfl, use_ibc, false) {
                Ok((data, recon, blk)) => {
                    let n = data.len() as u64;
                    let err = distortion(&self.src, &recon, self.info.color);
                    fitted = Some(FitCandidate {
                        data,
                        recon,
                        blk,
                        step,
                        err,
                    });
                    under = Some((step, n));
                    hi = step - 1;
                    n
                }
                Err(n) => {
                    over = Some((step, n));
                    lo = step + 1;
                    n
                }
            };
            if lo > hi {
                break;
            }
            if let (Some((a, _)), Some((b, small))) = (over, under)
                && ((b - a) * 20 <= b && fitted.as_ref().is_some_and(|f| f.err < base_err)
                    || (small * 100 >= target * 96 && probes >= 3))
            {
                break;
            }
            step = if let (Some((a, large)), Some((b, small))) = (over, under) {
                let span = (hi - lo) / 10;
                let range = (large - small).max(1);
                let offset = ((b - a) as u64 * (target - small) + range / 2) / range;
                let guess = b - offset as i32;
                guess.clamp(lo + span, hi - span)
            } else {
                let r_q8 = ((size.max(1) * 256) / target).clamp(16, 4096);
                let scale_q8 = (r_q8 * r_q8 * r_q8 * 256).isqrt().isqrt();
                let guess = ((step as u64 * scale_q8 + 128) >> 8).clamp(2, 16384) as i32;
                guess.clamp((step / 4).max(2), step * 4).clamp(lo, hi)
            };
        }

        // Phase 2: 3-probe RDOQ bracket/secant refinement
        let base_step = fitted
            .as_ref()
            .map(|x| x.step)
            .or(over.map(|x| x.0))
            .unwrap_or(16384);
        let mut best = fitted;
        let consider = |best: &mut Option<FitCandidate>,
                        data: Vec<u8>,
                        recon: Vec<u8>,
                        blk: Vec<u8>,
                        st: i32| {
            let err = distortion(&self.src, &recon, self.info.color);
            if best
                .as_ref()
                .is_none_or(|b| (err, data.len()) < (b.err, b.data.len()))
            {
                *best = Some(FitCandidate {
                    data,
                    recon,
                    blk,
                    step: st,
                    err,
                });
            }
        };
        let scale_step = |st: i32, actual: u64, tgt: u64| -> i32 {
            let r_q8 = ((actual.max(1) * 256) / tgt.max(1)).clamp(16, 4096);
            let s_half = (r_q8 * 256).isqrt(); // r^0.5 in Q8
            let s_3q = (r_q8 * r_q8 * r_q8 * 256).isqrt().isqrt(); // r^0.75 in Q8
            let scale_q8 = (s_half + s_3q) / 2; // ~r^0.625 in Q8
            (((st as u64 * scale_q8 + 128) >> 8) as i32).clamp(2, 16384)
        };
        let mut rdo_over: Option<(i32, u64)> = None;
        let mut rdo_under: Option<(i32, u64)> = None;
        let mut r_step = (base_step * 84 / 100).max(2);
        for r_iter in 0..4 {
            let r_aq = self.has_aq_contrast && r_step >= aq_min_step;
            match self.packet(r_step, cap, true, r_aq, use_cfl, use_ibc, false) {
                Ok((data, recon, blk)) => {
                    let n = data.len() as u64;
                    consider(&mut best, data, recon, blk, r_step);
                    if rdo_under.is_none_or(|(b, _)| r_step < b) {
                        rdo_under = Some((r_step, n));
                    }
                    if best.as_ref().is_some_and(|b| b.err < base_err)
                        && (n * 100 >= target * 94 || r_step <= 2)
                    {
                        break;
                    }
                }
                Err(over_n) => {
                    if rdo_over.is_none_or(|(a, _)| r_step > a) {
                        rdo_over = Some((r_step, over_n));
                    }
                }
            }
            if !fill_cap
                && r_iter == 2
                && best
                    .as_ref()
                    .is_some_and(|b| b.err < base_err && (b.data.len() as u64) * 100 >= target * 90)
            {
                break;
            }
            if r_iter < 3 {
                if let (Some((a, large)), Some((b, small))) = (rdo_over, rdo_under) {
                    if b - a <= 1 {
                        break;
                    }
                    let tgt98 = (target * 98 / 100).max(1);
                    let range = large.saturating_sub(small).max(1);
                    let offset = ((b - a) as u64 * tgt98.saturating_sub(small) + range / 2) / range;
                    r_step = (b - offset as i32).clamp(a + 1, b - 1);
                } else if let Some((b, small)) = rdo_under {
                    if b <= 2 {
                        break;
                    }
                    let tgt98 = (target * 98 / 100).max(1);
                    r_step = scale_step(b, small, tgt98).clamp((b * 2 / 5).max(2), b - 1);
                } else if let Some((a, large)) = rdo_over {
                    if a >= 16384 {
                        break;
                    }
                    let tgt96 = (target * 96 / 100).max(1);
                    r_step = if r_iter >= 1
                        && base_step > a
                        && best.as_ref().is_some_and(|x| x.err < base_err)
                    {
                        scale_step(a, large, tgt96).clamp(a + 1, base_step)
                    } else {
                        scale_step(a, large, tgt96).clamp(a + 1, (a * 5 / 2).max(a + 2).min(16384))
                    };
                }
            }
        }
        // Phase 3: guarantee progressive delta refinement when whole-frame step straddles cap
        let cbr_underused = fill_cap
            && (rdo_over.is_some() || over.is_some())
            && best
                .as_ref()
                .is_some_and(|b| b.err > 0 && (b.data.len() as u64) * 100 < target * 80);
        if !self.intra
            && cap >= 20
            && (best.as_ref().is_none_or(|b| b.err >= base_err) || cbr_underused)
        {
            let p_step = rdo_over
                .or(over)
                .map(|(a, _)| a)
                .unwrap_or_else(|| (base_step * 3 / 4).max(2));
            let p_aq = self.has_aq_contrast && p_step >= aq_min_step;
            if let Ok((dp, rp, bp)) = self.packet(p_step, cap, true, p_aq, use_cfl, use_ibc, true)
            {
                consider(&mut best, dp, rp, bp, p_step);
            } else if p_step + 1 < base_step {
                let mid = (p_step + base_step) / 2;
                let m_aq = self.has_aq_contrast && mid >= aq_min_step;
                if let Ok((dp, rp, bp)) = self.packet(mid, cap, true, m_aq, use_cfl, use_ibc, true)
                {
                    consider(&mut best, dp, rp, bp, mid);
                }
            }
        }
        let chosen = best?;
        Some(self.finalize_loop_filters(chosen.data, chosen.recon, &chosen.blk, chosen.step, cap))
    }
}

fn zero_pq<const NN: usize>() -> PlaneQuant<NN> {
    PlaneQuant {
        q: [0; NN],
        last: 0,
        dc_q: 0,
        alpha: 0,
        cbf: false,
        dequant: [0; NN],
        spatial: [0; NN],
        rate_q8: 0,
    }
}

struct CccBlock {
    k: usize,
    dq: [[i32; 3]; 4],
    c0_exact: bool,
    idx_map: [u8; 64],
}

fn est_ccc_index_bits(w_out: &Writer, k: usize, left_i: u8, top_i: u8, ci: u8) -> u32 {
    if k == 2 {
        return w_out.est_bit(CTX_CCC_MAP + usize::from(left_i) * 2 + usize::from(top_i), ci != 0);
    }
    if ci == left_i {
        return w_out.est_bit(CTX_CCC_SAME + usize::from(left_i == top_i), true);
    }
    let mut cost = w_out.est_bit(CTX_CCC_SAME + usize::from(left_i == top_i), false);
    if top_i != left_i {
        if ci == top_i {
            return cost + w_out.est_bit(CTX_CCC_SAME + 2, true);
        }
        cost += w_out.est_bit(CTX_CCC_SAME + 2, false);
    }
    let mut rem = [0u8; 4];
    let mut rn = 0usize;
    for cand in 0..k as u8 {
        if cand != left_i && cand != top_i {
            rem[rn] = cand;
            rn += 1;
        }
    }
    let pos = rem[..rn].iter().position(|&v| v == ci).unwrap_or(0);
    match rn {
        1 => cost,
        2 => cost + w_out.est_bit(CTX_CCC_REM, pos == 1),
        _ => {
            cost + w_out.est_bit(CTX_CCC_REM, pos > 0)
                + if pos > 0 {
                    w_out.est_bit(CTX_CCC_REM + 1, pos == 2)
                } else {
                    0
                }
        }
    }
}

fn write_ccc8(w_out: &mut Writer, bw: usize, bh: usize, blk: &CccBlock) {
    w_out.bit(CTX_CCC, blk.k > 2);
    if blk.k > 2 {
        w_out.bit(CTX_CCC + 1, blk.k == 4);
    }
    for idx in 0..blk.k {
        if idx == 0 {
            w_out.bit(CTX_CCC + 2, blk.c0_exact);
            if blk.c0_exact {
                continue;
            }
        }
        for (ch, &val) in blk.dq[idx].iter().enumerate() {
            w_out.signed(CTX_CCC_COLOR + ch * 6, val);
        }
    }
    for j in 0..bh {
        for i in 0..bw {
            let left_i = if i > 0 {
                blk.idx_map[j * 8 + i - 1]
            } else if j > 0 {
                blk.idx_map[(j - 1) * 8]
            } else {
                0
            };
            let top_i = if j > 0 {
                blk.idx_map[(j - 1) * 8 + i]
            } else {
                left_i
            };
            let ci = blk.idx_map[j * 8 + i];
            if blk.k == 2 {
                w_out.bit(CTX_CCC_MAP + usize::from(left_i) * 2 + usize::from(top_i), ci != 0);
            } else if ci == left_i {
                w_out.bit(CTX_CCC_SAME + usize::from(left_i == top_i), true);
            } else {
                w_out.bit(CTX_CCC_SAME + usize::from(left_i == top_i), false);
                if top_i != left_i {
                    if ci == top_i {
                        w_out.bit(CTX_CCC_SAME + 2, true);
                        continue;
                    }
                    w_out.bit(CTX_CCC_SAME + 2, false);
                }
                let mut rem = [0u8; 4];
                let mut rn = 0usize;
                for cand in 0..blk.k as u8 {
                    if cand != left_i && cand != top_i {
                        rem[rn] = cand;
                        rn += 1;
                    }
                }
                let pos = rem[..rn].iter().position(|&v| v == ci).unwrap();
                match rn {
                    1 => {}
                    2 => w_out.bit(CTX_CCC_REM, pos == 1),
                    _ => {
                        w_out.bit(CTX_CCC_REM, pos > 0);
                        if pos > 0 {
                            w_out.bit(CTX_CCC_REM + 1, pos == 2);
                        }
                    }
                }
            }
        }
    }
}

fn write_tx16_planes(
    w_out: &mut Writer,
    dc_pred: [i32; 3],
    cfl_enabled: bool,
    intra: bool,
    pqs: &[PlaneQuant<256>; 3],
) {
    let cfl_on = cfl_enabled && pqs[0].cbf && pqs[0].last > 0;
    write_plane(w_out, 0, 2, dc_pred[0], false, &pqs[0]);
    let chroma_act = pqs[1].cbf || pqs[1].alpha != 0 || pqs[2].cbf || pqs[2].alpha != 0;
    w_out.bit(CTX_CHROMA_ACT + 2 * usize::from(intra) + 1, chroma_act);
    if chroma_act {
        write_plane(w_out, 1, 2, dc_pred[1], cfl_on, &pqs[1]);
        write_plane(w_out, 2, 2, dc_pred[2], cfl_on, &pqs[2]);
    }
}

#[allow(clippy::too_many_arguments)]
fn write_tx8_planes(
    w_out: &mut Writer,
    bw: usize,
    bh: usize,
    dc_pred: [i32; 3],
    cfl_enabled: bool,
    intra: bool,
    is_4x4: bool,
    pqs: &Tx8Planes,
) {
    let can_4 = bw >= 5 && bh >= 5;
    if can_4 {
        w_out.bit(CTX_BLK_MODE + 5 + usize::from(intra), is_4x4);
    }
    match pqs {
        Tx8Planes::B8(arr) => {
            write_plane(w_out, 0, 1, dc_pred[0], false, &arr[0]);
            let cfl_on = cfl_enabled && arr[0].cbf && arr[0].last > 0;
            let chroma_act = arr[1].cbf || arr[1].alpha != 0 || arr[2].cbf || arr[2].alpha != 0;
            w_out.bit(CTX_CHROMA_ACT + 2 * usize::from(intra), chroma_act);
            if chroma_act {
                write_plane(w_out, 1, 1, dc_pred[1], cfl_on, &arr[1]);
                write_plane(w_out, 2, 1, dc_pred[2], cfl_on, &arr[2]);
            }
        }
        Tx8Planes::B4 { y, co, cg, .. } => {
            let mut prev_dc4 = dc_pred[0] / 2;
            let mut idx = 0usize;
            for (sx, sy) in [(0, 0), (4, 0), (0, 4), (4, 4)] {
                if sx >= bw || sy >= bh {
                    continue;
                }
                write_plane(w_out, 0, 0, prev_dc4, false, &y[idx]);
                prev_dc4 = if idx == 0 && !y[idx].cbf {
                    0
                } else {
                    y[idx].dc_q
                };
                idx += 1;
            }
            let chroma_act = co.cbf || co.alpha != 0 || cg.cbf || cg.alpha != 0;
            w_out.bit(CTX_CHROMA_ACT + 2 * usize::from(intra), chroma_act);
            if chroma_act {
                write_plane(w_out, 1, 1, dc_pred[1], false, co);
                write_plane(w_out, 2, 1, dc_pred[2], false, cg);
            }
        }
    }
}

fn dc8_of(_is_4x4: bool, pqs: &Tx8Planes) -> [i32; 3] {
    match pqs {
        Tx8Planes::B8(arr) => [arr[0].dc_q, arr[1].dc_q, arr[2].dc_q],
        Tx8Planes::B4 { y, y_len, co, cg } => {
            let dc_y = if *y_len > 0 && y[*y_len - 1].cbf {
                y[*y_len - 1].dc_q * 2
            } else {
                0
            };
            [dc_y, co.dc_q, cg.dc_q]
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_mb_skip(
    w_out: &mut Writer,
    s_ctx: usize,
    mbx_idx: usize,
    b8x: usize,
    b8_cols: usize,
    skip_left: &mut u8,
    skip_above: &mut [u8],
    dc: &mut DcRow<'_>,
    imode_left: &mut [u8; 2],
    imode_above: &mut [u8],
) {
    w_out.bit(CTX_MB_SKIP + s_ctx, false);
    *skip_left = 1;
    skip_above[mbx_idx] = 1;
    dc.store(b8x, [0; 3]);
    if b8x + 1 < b8_cols {
        dc.store(b8x + 1, [0; 3]);
    }
    *imode_left = [0, 0];
    imode_above[b8x] = 0;
    if b8x + 1 < b8_cols {
        imode_above[b8x + 1] = 0;
    }
}
