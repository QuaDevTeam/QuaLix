//! Adaptive cosine picture codec with causal intra prediction, intra block copy,
//! multi-scale transforms (4×4/8×8/16×16), CfL, adaptive quantization, and loop filters.
mod coder;
#[cfg(feature = "encode")]
mod encoder;
#[cfg(feature = "encode")]
mod estimate;
mod filter;
#[cfg(feature = "encode")]
mod find_scroll;
mod intra;
mod motion;
mod scroll;
mod transform;

use super::{byte, layout, put_rgb, rgb, short};
use crate::{ClipInfo, Color, invalid};
use coder::{
    CTX_AQ, CTX_BLK_MODE, CTX_BLK_SKIP, CTX_CBF, CTX_CCC, CTX_CCC_COLOR, CTX_CCC_MAP, CTX_CCC_REM,
    CTX_CCC_SAME, CTX_CFL_ALPHA, CTX_CFL_ON, CTX_CFL_ZERO, CTX_CHROMA_ACT, CTX_DC, CTX_GT1,
    CTX_GT2, CTX_IBC_DX, CTX_IBC_DY, CTX_IBC_KEEP, CTX_LAST_K, CTX_LAST_NZ, CTX_MB_MODE,
    CTX_MB_SKIP, CTX_REM, CTX_SIG, Reader,
};
use filter::{BLK_CODED, BLK_IS16, Wiener, deblock, wiener};
use intra::{copy_ibc, predict, read_mode, valid_ibc};
use std::io::{self, BufRead, Read};
use transform::{NB4, NB8, NB16, SCAN4, SCAN8, SCAN16, inverse4, inverse8, inverse16};

#[cfg(feature = "encode")]
pub(crate) use encoder::CosineSearch;

pub(crate) fn scratch_bytes(w: usize, h: usize) -> usize {
    let m = motion::scratch_bytes(w, h);
    let b8_cols = w.div_ceil(8);
    let b8_rows = h.div_ceil(8);
    let mb_cols = w.div_ceil(16);
    let loop_need = b8_cols * 12 + mb_cols + b8_cols + b8_cols * b8_rows;
    let wiener_need = 5 * w * 4;
    m.max(loop_need).max(wiener_need)
}

pub(super) const AQ_MULTS: [i32; 5] = [6, 7, 8, 9, 10]; // over 8 -> 0.75x, 0.875x, 1.00x, 1.125x, 1.25x

#[inline]
pub(super) fn aq_step(step: i32, idx: usize) -> i32 {
    ((step * AQ_MULTS[idx] + 4) >> 3).clamp(2, 16384)
}

#[inline]
pub(super) fn spacing(step: i32, c: usize, dc: bool) -> i32 {
    let s = match c {
        0 => step,
        1 => step + ((step - 4).max(0) * 7 + 4) / 8,
        _ => step + ((step - 4).max(0) * 5 + 4) / 8,
    };
    if dc { ((s * 2 + 1) / 3).max(1) } else { s }
}

#[inline]
fn level(v: i32, space: i32) -> io::Result<i32> {
    if v.unsigned_abs() > (4 * 65536 + 1) / space as u32 {
        return Err(invalid("cosine coefficient outside range"));
    }
    Ok(v * space)
}

fn read_cfl_alpha(r: &mut Reader<'_>) -> io::Result<i32> {
    let neg = r.bit(CTX_CFL_ZERO);
    let mag = 1 + r.uint(CTX_CFL_ALPHA, 7)? as i32; // 1..=8
    Ok(if neg { -mag } else { mag })
}

#[cfg(feature = "encode")]
fn write_cfl_alpha(w: &mut coder::Writer, alpha: i32) {
    w.bit(CTX_CFL_ZERO, alpha < 0);
    w.uint(CTX_CFL_ALPHA, alpha.unsigned_abs() - 1);
}

#[cfg(feature = "encode")]
fn est_cfl_alpha_bits(w: &coder::Writer, alpha: i32) -> u32 {
    w.est_bit(CTX_CFL_ZERO, alpha < 0) + w.est_uint(CTX_CFL_ALPHA, alpha.unsigned_abs() - 1)
}

const BAND8: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut i = 1usize;
    while i < 256 {
        t[i] = i.ilog2() as u8;
        i += 1;
    }
    t
};

#[inline(always)]
fn sig_ctx(t: usize, tx_idx: usize, i: usize, prev_sig: usize, has_nb: usize) -> usize {
    let band = usize::from(BAND8[i]);
    CTX_SIG + (((t * 3 + tx_idx) * 8 + band) * 4 + prev_sig + 2 * has_nb)
}

#[inline(always)]
fn gt1_ctx(t: usize, i: usize, prev_gt1: usize, has_nb: usize) -> usize {
    let band4 = usize::from(BAND8[i] >> 1);
    CTX_GT1 + ((t * 4 + band4) * 4 + prev_gt1 + 2 * has_nb)
}

#[inline(always)]
fn gt2_ctx(t: usize, i: usize, has_nb: usize) -> usize {
    let band4 = usize::from(BAND8[i] >> 1);
    CTX_GT2 + ((t * 4 + band4) * 2 + has_nb)
}

#[inline(always)]
fn rem_ctx(t: usize, i: usize) -> usize {
    let band5 = usize::from(BAND8[i].min(4));
    CTX_REM + (t * 5 + band5) * 6
}

#[inline(always)]
fn clear_subblock<const NN: usize>(block: &mut [i32; NN], eff_last: usize) {
    if eff_last == 0 {
        return;
    }
    if NN == 256 && eff_last <= 9 {
        for y in 0..4 {
            block[y * 16..y * 16 + 4].fill(0);
        }
    } else if NN == 256 && eff_last <= 35 {
        for y in 0..8 {
            block[y * 16..y * 16 + 8].fill(0);
        }
    } else if NN == 64 && eff_last <= 9 {
        for y in 0..4 {
            block[y * 8..y * 8 + 4].fill(0);
        }
    } else {
        block.fill(0);
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_plane<const NN: usize>(
    r: &mut Reader<'_>,
    c: usize,
    tx_idx: usize,
    step: i32,
    dc_pred: i32,
    cfl_y: Option<(&[i32], usize)>,
    block: &mut [i32; NN],
    sig_buf: &mut [u8; 256],
    scan: &[u8; NN],
    nbs: &[[u8; 2]; NN],
) -> io::Result<(i32, bool, usize, usize, usize)> {
    let t = usize::from(c != 0);
    let shift_y = tx_idx + 2;
    let mask_x = (1usize << shift_y) - 1;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let cbf = r.bit(CTX_CBF + 4 * t + tx_idx);
    if !cbf {
        if let Some((y_coeffs, last_y)) = cfl_y
            && last_y > 0
            && r.bit(CTX_CFL_ON + c - 1)
        {
            clear_subblock(block, last_y);
            block[0] = 0;
            let alpha = read_cfl_alpha(r)?;
            for &pos in &scan[1..=last_y] {
                let pi = usize::from(pos);
                let v = (alpha * y_coeffs[pi] + 4) >> 3;
                block[pi] = v;
                if v != 0 {
                    max_x = max_x.max(pi & mask_x);
                    max_y = max_y.max(pi >> shift_y);
                }
            }
            return Ok((0, true, last_y, max_x, max_y));
        }
        return Ok((0, false, 0, 0, 0));
    }

    let dc_q = dc_pred + r.signed(CTX_DC + 6 * c, 262_144)?;
    let dc_val = level(dc_q, spacing(step, c, true))?;
    let mut alpha = 0i32;
    let mut cfl_last = 0usize;
    if let Some((_, last_y)) = cfl_y
        && last_y > 0
        && r.bit(CTX_CFL_ON + c - 1)
    {
        alpha = read_cfl_alpha(r)?;
        cfl_last = last_y;
    }

    let last = if r.bit(CTX_LAST_NZ + t * 3 + tx_idx) {
        let max_k = match tx_idx {
            0 => 3,
            1 => 5,
            _ => 7,
        };
        let k_base = CTX_LAST_K + (t * 3 + tx_idx) * 8;
        let mut k = 0usize;
        while k < max_k && r.bit(k_base + k) {
            k += 1;
        }
        let mut v = 1usize;
        for _ in 0..k {
            v = (v << 1) | usize::from(r.raw());
        }
        if v >= NN {
            return Err(invalid("cosine last position outside block"));
        }
        v
    } else {
        0
    };

    if last == 0 && dc_q == 0 && alpha == 0 {
        return Err(invalid("empty coded cosine plane"));
    }

    let eff_last = last.max(cfl_last);
    clear_subblock(block, eff_last);
    block[0] = dc_val;

    if last > 0 {
        let space = spacing(step, c, false);
        let max_mag = (4 * 65536 + 1) / space as u32;
        let mut prev_sig = 0usize;
        let mut prev_gt1 = 0usize;
        sig_buf[..=last].fill(0);

        for i in 1..=last {
            let pos = scan[i];
            let nb = nbs[i];
            let has_nb = usize::from(sig_buf[usize::from(nb[0])] | sig_buf[usize::from(nb[1])]);
            let is_sig = i == last || r.bit_coef(sig_ctx(t, tx_idx, i, prev_sig, has_nb));
            prev_sig = usize::from(is_sig);
            if is_sig {
                sig_buf[i] = 1;
                let m = if !r.bit_coef(gt1_ctx(t, i, prev_gt1, has_nb)) {
                    prev_gt1 = 0;
                    1u32
                } else {
                    prev_gt1 = 1;
                    if !r.bit_coef(gt2_ctx(t, i, has_nb)) {
                        2
                    } else {
                        3 + r.uint_coef(rem_ctx(t, i), 262_140)?
                    }
                };
                if m > max_mag {
                    return Err(invalid("cosine coefficient outside range"));
                }
                let val = (m as i32) * space;
                let pi = usize::from(pos);
                let sign = -(r.raw() as i32);
                block[pi] = (val ^ sign) - sign;
                max_x = max_x.max(pi & mask_x);
                max_y = max_y.max(pi >> shift_y);
            } else {
                prev_gt1 = 0;
            }
        }
    }

    if let Some((y_coeffs, _)) = cfl_y
        && alpha != 0
    {
        for &pos in &scan[1..=cfl_last] {
            let pi = usize::from(pos);
            let v = block[pi] + ((alpha * y_coeffs[pi] + 4) >> 3);
            block[pi] = v;
            if v != 0 {
                max_x = max_x.max(pi & mask_x);
                max_y = max_y.max(pi >> shift_y);
            }
        }
    }

    Ok((dc_q, true, eff_last, max_x, max_y))
}

struct DcRow<'a> {
    above: &'a mut [[u8; 12]],
    left: [i32; 3],
    corner: [i32; 3],
}
impl<'a> DcRow<'a> {
    fn from_slice(buf: &'a mut [u8]) -> Self {
        buf.fill(0);
        Self {
            above: buf.as_chunks_mut::<12>().0,
            left: [0; 3],
            corner: [0; 3],
        }
    }
    #[cfg(feature = "encode")]
    #[inline]
    fn peek(&self, x: usize, first_row: bool, intra: bool) -> [i32; 3] {
        let up = self.above[x].as_chunks::<4>().0;
        let top = std::array::from_fn(|c| i32::from_le_bytes(up[c]));
        if x == 0 {
            top
        } else if first_row {
            self.left
        } else {
            std::array::from_fn(|c| {
                let l = self.left[c];
                let u = top[c];
                if intra {
                    (l + u - self.corner[c]).clamp(l.min(u), l.max(u))
                } else {
                    (l + u) / 2
                }
            })
        }
    }
    #[inline]
    fn predict(&mut self, x: usize, first_row: bool, intra: bool) -> [i32; 3] {
        let up = self.above[x].as_chunks::<4>().0;
        let top = std::array::from_fn(|c| i32::from_le_bytes(up[c]));
        let guess = if x == 0 {
            top
        } else if first_row {
            self.left
        } else {
            std::array::from_fn(|c| {
                let l = self.left[c];
                let u = top[c];
                if intra {
                    (l + u - self.corner[c]).clamp(l.min(u), l.max(u))
                } else {
                    (l + u) / 2
                }
            })
        };
        self.corner = top;
        guess
    }
    #[inline]
    fn store(&mut self, x: usize, dc: [i32; 3]) {
        for (bytes, v) in self.above[x].as_chunks_mut::<4>().0.iter_mut().zip(dc) {
            *bytes = v.to_le_bytes();
        }
        self.left = dc;
    }
}

#[inline(always)]
fn add_row_srgb<const W: usize, const HAS_CHROMA: bool>(
    row: &mut [[u8; 4]],
    py: &[i32],
    pco: &[i32],
    pcg: &[i32],
) {
    crate::simd::add_row_srgb::<W>(row, py, pco, pcg, HAS_CHROMA);
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn add_block_inner<
    const SRGB: bool,
    const HAS_CHROMA: bool,
    const HAS_BASE: bool,
    const BLEND: bool,
>(
    p: &mut [[u8; 4]],
    w: usize,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    stride: usize,
    base: &[[u32; 3]],
    planes: [&[i32]; 3],
) {
    if SRGB && !HAS_BASE && bw == 16 {
        for j in 0..bh {
            let off = j * stride;
            add_row_srgb::<16, HAS_CHROMA>(
                &mut p[(by + j) * w + bx..(by + j) * w + bx + 16],
                &planes[0][off..],
                &planes[1][off..],
                &planes[2][off..],
            );
        }
        return;
    }
    if SRGB && !HAS_BASE && bw == 8 {
        for j in 0..bh {
            let off = j * stride;
            add_row_srgb::<8, HAS_CHROMA>(
                &mut p[(by + j) * w + bx..(by + j) * w + bx + 8],
                &planes[0][off..],
                &planes[1][off..],
                &planes[2][off..],
            );
        }
        return;
    }
    let mask = if SRGB { 255i32 } else { 1023i32 };
    for j in 0..bh {
        let row = &mut p[(by + j) * w + bx..(by + j) * w + bx + bw];
        let off = j * stride;
        let po = j * bw;
        for (i, dst) in row.iter_mut().enumerate().take(bw) {
            let k = off + i;
            let b = if !HAS_BASE {
                if SRGB {
                    [u32::from(dst[0]), u32::from(dst[1]), u32::from(dst[2])]
                } else {
                    rgb(dst, 10, 1023)
                }
            } else if !BLEND {
                base[po + i]
            } else {
                let pmc = if SRGB {
                    [u32::from(dst[0]), u32::from(dst[1]), u32::from(dst[2])]
                } else {
                    rgb(dst, 10, 1023)
                };
                let pr = base[po + i];
                [
                    (pmc[0] + pr[0] + 1) >> 1,
                    (pmc[1] + pr[1] + 1) >> 1,
                    (pmc[2] + pr[2] + 1) >> 1,
                ]
            };
            let l = planes[0][k];
            let add = if HAS_CHROMA {
                let (co, cg) = (planes[1][k], planes[2][k]);
                let t = l - (cg >> 1);
                let bl = t - (co >> 1);
                [bl + co, t + cg, bl]
            } else {
                [l, l, l]
            };
            if SRGB {
                *dst = [
                    (b[0] as i32 + add[0]).clamp(0, 255) as u8,
                    (b[1] as i32 + add[1]).clamp(0, 255) as u8,
                    (b[2] as i32 + add[2]).clamp(0, 255) as u8,
                    dst[3],
                ];
            } else {
                put_rgb(
                    dst,
                    10,
                    std::array::from_fn(|c| (b[c] as i32 + add[c]).clamp(0, mask) as u32),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn add_block_from_base(
    p: &mut [[u8; 4]],
    w: usize,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    stride: usize,
    base: Option<&[[u32; 3]]>,
    blend_pmc: bool,
    planes: [&[i32]; 3],
    has_chroma: bool,
    color: Color,
) {
    let srgb = color == Color::Srgb8;
    match (srgb, has_chroma, base, blend_pmc) {
        (true, false, None, _) => {
            add_block_inner::<true, false, false, false>(p, w, bx, by, bw, bh, stride, &[], planes);
        }
        (true, true, None, _) => {
            add_block_inner::<true, true, false, false>(p, w, bx, by, bw, bh, stride, &[], planes);
        }
        (true, false, Some(pred), false) => {
            add_block_inner::<true, false, true, false>(
                p, w, bx, by, bw, bh, stride, pred, planes,
            );
        }
        (true, true, Some(pred), false) => {
            add_block_inner::<true, true, true, false>(p, w, bx, by, bw, bh, stride, pred, planes);
        }
        (true, false, Some(pred), true) => {
            add_block_inner::<true, false, true, true>(p, w, bx, by, bw, bh, stride, pred, planes);
        }
        (true, true, Some(pred), true) => {
            add_block_inner::<true, true, true, true>(p, w, bx, by, bw, bh, stride, pred, planes);
        }
        (false, _, None, _) => {
            add_block_inner::<false, true, false, false>(p, w, bx, by, bw, bh, stride, &[], planes);
        }
        (false, _, Some(pred), false) => {
            add_block_inner::<false, true, true, false>(p, w, bx, by, bw, bh, stride, pred, planes);
        }
        (false, _, Some(pred), true) => {
            add_block_inner::<false, true, true, true>(p, w, bx, by, bw, bh, stride, pred, planes);
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn write_base(
    p: &mut [[u8; 4]],
    w: usize,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    pred: &[[u32; 3]],
    blend_pmc: bool,
    color: Color,
) {
    let srgb = color == Color::Srgb8;
    for j in 0..bh {
        let row = &mut p[(by + j) * w + bx..(by + j) * w + bx + bw];
        for (i, dst) in row.iter_mut().enumerate().take(bw) {
            let pk = j * bw + i;
            let v = if blend_pmc {
                let pmc = if srgb {
                    [u32::from(dst[0]), u32::from(dst[1]), u32::from(dst[2])]
                } else {
                    rgb(dst, 10, 1023)
                };
                [
                    (pmc[0] + pred[pk][0] + 1) >> 1,
                    (pmc[1] + pred[pk][1] + 1) >> 1,
                    (pmc[2] + pred[pk][2] + 1) >> 1,
                ]
            } else {
                pred[pk]
            };
            if srgb {
                *dst = [v[0] as u8, v[1] as u8, v[2] as u8, dst[3]];
            } else {
                put_rgb(dst, 10, v);
            }
        }
    }
}

fn read_aq(r: &mut Reader<'_>) -> usize {
    if !r.bit(CTX_AQ) {
        2 // 1.00x default
    } else if !r.bit(CTX_AQ + 1) {
        usize::from(!r.bit(CTX_AQ + 2)) // 0: 0.75x, 1: 0.875x
    } else if !r.bit(CTX_AQ + 3) {
        3 // 1.125x
    } else {
        4 // 1.25x
    }
}

fn read_ibc_mv(
    r: &mut Reader<'_>,
    w: usize,
    h: usize,
    last_ibc: &mut [i32; 2],
) -> io::Result<[i32; 2]> {
    if *last_ibc != [0, 0] && !r.bit(CTX_IBC_KEEP) {
        return Ok(*last_ibc);
    }
    let dx = r.signed(CTX_IBC_DX, (2 * w) as u32)?;
    let dy = r.signed(CTX_IBC_DY, (2 * h) as u32)?;
    let mv = [last_ibc[0] + dx, last_ibc[1] + dy];
    *last_ibc = mv;
    Ok(mv)
}

pub(super) fn ccc_step(mstep: i32, bits: u32) -> u32 {
    ((mstep / 8).max(1) as u32).min(if bits == 8 { 32 } else { 128 })
}

pub(super) fn ccc_ref_rgb(
    p: &[[u8; 4]],
    w: usize,
    bits: u32,
    mask: u32,
    bx: usize,
    by: usize,
) -> [u32; 3] {
    let sample = |px: &[u8; 4]| {
        if bits == 8 {
            [u32::from(px[0]), u32::from(px[1]), u32::from(px[2])]
        } else {
            rgb(px, bits, mask)
        }
    };
    if bx > 0 {
        sample(&p[by * w + bx - 1])
    } else if by > 0 {
        sample(&p[(by - 1) * w + bx])
    } else {
        [1u32 << (bits - 1); 3]
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_ccc8(
    r: &mut Reader<'_>,
    p: &mut [[u8; 4]],
    info: ClipInfo,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    mstep: i32,
) -> io::Result<()> {
    let k = if !r.bit(CTX_CCC) {
        2usize
    } else if !r.bit(CTX_CCC + 1) {
        3
    } else {
        4
    };
    let (bits, mask) = layout(info.color);
    let w = info.width as usize;
    let c_step = ccc_step(mstep, bits);
    let max_q = mask.div_ceil(c_step) as i32;
    let ref_c = ccc_ref_rgb(p, w, bits, mask, bx, by);
    let mut palette = [[0u32; 3]; 4];
    for idx in 0..k {
        if idx == 0 && r.bit(CTX_CCC + 2) {
            palette[0] = ref_c;
        } else {
            let pred_c = if idx == 0 { ref_c } else { palette[idx - 1] };
            for ch in 0..3 {
                let pq = ((pred_c[ch] + c_step / 2) / c_step).min(max_q as u32) as i32;
                let dq = r.signed(CTX_CCC_COLOR + ch * 6, (2 * max_q) as u32)?;
                let cq = pq + dq;
                if !(0..=max_q).contains(&cq) {
                    return Err(invalid("ccc color outside valid palette range"));
                }
                palette[idx][ch] = (cq as u32 * c_step).min(mask);
            }
        }
    }
    let mut idx_map = [0u8; 64];
    let srgb = info.color == Color::Srgb8;
    for j in 0..bh {
        let row = &mut p[(by + j) * w + bx..(by + j) * w + bx + bw];
        for (i, dst) in row.iter_mut().enumerate().take(bw) {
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
            let ci = if k == 2 {
                u8::from(r.bit(CTX_CCC_MAP + usize::from(left_i) * 2 + usize::from(top_i)))
            } else if r.bit(CTX_CCC_SAME + usize::from(left_i == top_i)) {
                left_i
            } else if top_i != left_i && r.bit(CTX_CCC_SAME + 2) {
                top_i
            } else {
                let mut rem = [0u8; 4];
                let mut rn = 0usize;
                for cand in 0..k as u8 {
                    if cand != left_i && cand != top_i {
                        rem[rn] = cand;
                        rn += 1;
                    }
                }
                match rn {
                    1 => rem[0],
                    2 => rem[usize::from(r.bit(CTX_CCC_REM))],
                    _ => {
                        if !r.bit(CTX_CCC_REM) {
                            rem[0]
                        } else {
                            rem[1 + usize::from(r.bit(CTX_CCC_REM + 1))]
                        }
                    }
                }
            };
            idx_map[j * 8 + i] = ci;
            let rgb_val = palette[usize::from(ci)];
            if srgb {
                *dst = [rgb_val[0] as u8, rgb_val[1] as u8, rgb_val[2] as u8, dst[3]];
            } else {
                put_rgb(dst, 10, rgb_val);
            }
        }
    }
    Ok(())
}

static ZERO_PLANE: [i32; 256] = [0; 256];

#[allow(clippy::too_many_arguments)]
fn decode_tx16(
    r: &mut Reader<'_>,
    p: &mut [[u8; 4]],
    info: ClipInfo,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    step: i32,
    cfl_enabled: bool,
    base: Option<&[[u32; 3]]>,
    blend_pmc: bool,
    dc_pred: [i32; 3],
    intra: bool,
    blk: &mut [[i32; 256]; 3],
    sig_buf: &mut [u8; 256],
) -> io::Result<([i32; 3], bool)> {
    let w = info.width as usize;
    let [y_blk, co_blk, cg_blk] = blk;
    let (dc_y, has_y, last_y, max_xy, max_yy) = decode_plane(
        r, 0, 2, step, dc_pred[0], None, y_blk, sig_buf, &SCAN16, &NB16,
    )?;
    let chroma_act = r.bit(CTX_CHROMA_ACT + 2 * usize::from(intra) + 1);
    let (dc_co, has_co, dc_cg, has_cg) = if chroma_act {
        let cfl_slice = if cfl_enabled && has_y && last_y > 0 {
            Some((&y_blk[..], last_y))
        } else {
            None
        };
        let (dc_co, has_co, _, max_xco, max_yco) = decode_plane(
            r, 1, 2, step, dc_pred[1], cfl_slice, co_blk, sig_buf, &SCAN16, &NB16,
        )?;
        if has_co {
            inverse16(co_blk, max_xco, max_yco);
        }
        let (dc_cg, has_cg, _, max_xcg, max_ycg) = decode_plane(
            r, 2, 2, step, dc_pred[2], cfl_slice, cg_blk, sig_buf, &SCAN16, &NB16,
        )?;
        if has_cg {
            inverse16(cg_blk, max_xcg, max_ycg);
        }
        if !has_co && !has_cg {
            return Err(invalid("empty coded chroma"));
        }
        (dc_co, has_co, dc_cg, has_cg)
    } else {
        (0, false, 0, false)
    };
    if has_y {
        inverse16(y_blk, max_xy, max_yy);
    }
    let any = has_y || has_co || has_cg;
    if any {
        let has_chroma = has_co || has_cg;
        add_block_from_base(
            p,
            w,
            bx,
            by,
            bw,
            bh,
            16,
            base,
            blend_pmc,
            [
                if has_y { &y_blk[..] } else { &ZERO_PLANE[..256] },
                if has_co { &co_blk[..] } else { &ZERO_PLANE[..256] },
                if has_cg { &cg_blk[..] } else { &ZERO_PLANE[..256] },
            ],
            has_chroma,
            info.color,
        );
    } else if let Some(pred) = base {
        write_base(p, w, bx, by, bw, bh, pred, blend_pmc, info.color);
    }
    Ok(([dc_y / 2, dc_co / 2, dc_cg / 2], any))
}

#[allow(clippy::too_many_arguments)]
fn decode_tx8(
    r: &mut Reader<'_>,
    p: &mut [[u8; 4]],
    info: ClipInfo,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    step: i32,
    cfl_enabled: bool,
    base: Option<&[[u32; 3]]>,
    blend_pmc: bool,
    dc_pred: [i32; 3],
    intra: bool,
    blk: &mut [[i32; 64]; 3],
    sig_buf: &mut [u8; 256],
) -> io::Result<([i32; 3], bool)> {
    let w = info.width as usize;
    let tx_4x4 = bw >= 5 && bh >= 5 && r.bit(CTX_BLK_MODE + 5 + usize::from(intra));
    let [y_blk, co_blk, cg_blk] = blk;

    let (dc_y, has_y, inv_y8) = if !tx_4x4 {
        let (dc_y, has_y, last_y, max_xy, max_yy) =
            decode_plane(r, 0, 1, step, dc_pred[0], None, y_blk, sig_buf, &SCAN8, &NB8)?;
        (dc_y, has_y, Some((last_y, max_xy, max_yy)))
    } else {
        y_blk.fill(0);
        let mut any_4 = false;
        let mut prev_dc4 = dc_pred[0] / 2;
        let mut sub = [0i32; 16];
        for (sub_idx, (sx, sy)) in [(0, 0), (4, 0), (0, 4), (4, 4)].into_iter().enumerate() {
            if sx >= bw || sy >= bh {
                continue;
            }
            let (dc4, has4, last4, _, _) =
                decode_plane(r, 0, 0, step, prev_dc4, None, &mut sub, sig_buf, &SCAN4, &NB4)?;
            prev_dc4 = if sub_idx == 0 && !has4 { 0 } else { dc4 };
            if has4 {
                any_4 = true;
                inverse4(&mut sub, last4);
                for j in 0..4 {
                    for i in 0..4 {
                        y_blk[(sy + j) * 8 + sx + i] = sub[j * 4 + i];
                    }
                }
            }
        }
        (prev_dc4 * 2, any_4, None)
    };

    let chroma_act = r.bit(CTX_CHROMA_ACT + 2 * usize::from(intra));
    let (dc_co, has_co, dc_cg, has_cg) = if chroma_act {
        let cfl_slice = if let Some((last_y, _, _)) = inv_y8
            && cfl_enabled
            && has_y
            && last_y > 0
        {
            Some((&y_blk[..], last_y))
        } else {
            None
        };
        let (dc_co, has_co, _, max_xco, max_yco) = decode_plane(
            r, 1, 1, step, dc_pred[1], cfl_slice, co_blk, sig_buf, &SCAN8, &NB8,
        )?;
        if has_co {
            inverse8(co_blk, max_xco, max_yco);
        }
        let (dc_cg, has_cg, _, max_xcg, max_ycg) = decode_plane(
            r, 2, 1, step, dc_pred[2], cfl_slice, cg_blk, sig_buf, &SCAN8, &NB8,
        )?;
        if has_cg {
            inverse8(cg_blk, max_xcg, max_ycg);
        }
        if !has_co && !has_cg {
            return Err(invalid("empty coded chroma"));
        }
        (dc_co, has_co, dc_cg, has_cg)
    } else {
        (0, false, 0, false)
    };
    if let Some((_, max_xy, max_yy)) = inv_y8
        && has_y
    {
        inverse8(y_blk, max_xy, max_yy);
    }
    let any = has_y || has_co || has_cg;
    if any {
        let has_chroma = has_co || has_cg;
        add_block_from_base(
            p,
            w,
            bx,
            by,
            bw,
            bh,
            8,
            base,
            blend_pmc,
            [
                if has_y { &y_blk[..] } else { &ZERO_PLANE[..64] },
                if has_co { &co_blk[..] } else { &ZERO_PLANE[..64] },
                if has_cg { &cg_blk[..] } else { &ZERO_PLANE[..64] },
            ],
            has_chroma,
            info.color,
        );
    } else if let Some(pred) = base {
        write_base(p, w, bx, by, bw, bh, pred, blend_pmc, info.color);
    }
    Ok(([dc_y, dc_co, dc_cg], any))
}

#[allow(clippy::too_many_arguments)]
fn decode_tile_band(
    r: &mut Reader<'_>,
    info: ClipInfo,
    p: &mut [[u8; 4]],
    dc_mem: &mut [u8],
    skip_above: &mut [u8],
    imode_above: &mut [u8],
    blk_info: &mut [u8],
    step: i32,
    intra_pic: bool,
    aq_enabled: bool,
    cfl_enabled: bool,
    ibc_enabled: bool,
    ccc_enabled: bool,
) -> io::Result<()> {
    let (w, h) = (info.width as usize, info.height as usize);
    let (bits, _) = layout(info.color);
    let b8_cols = w.div_ceil(8);
    let b8_rows = h.div_ceil(8);
    skip_above.fill(0);
    imode_above.fill(0);
    blk_info.fill(0);

    let mut dc = DcRow::from_slice(dc_mem);
    let mut last_ibc = [0i32; 2];
    let mut pred_buf = [[0u32; 3]; 256];
    let mut blk16 = [[0i32; 256]; 3];
    let mut blk8 = [[0i32; 64]; 3];
    let mut sig_buf = [0u8; 256];

    for (mby_idx, mby) in (0..h).step_by(16).enumerate() {
        let mh = 16.min(h - mby);
        let mut skip_left = 0u8;
        let mut imode_left = [0u8; 2];
        for (mbx_idx, mx) in (0..w).step_by(16).enumerate() {
            let mw = 16.min(w - mx);
            let b8x = mbx_idx * 2;
            let b8y = mby_idx * 2;
            let can_split = mw > 8 || mh > 8;

            let use_intra_mb = if intra_pic {
                true
            } else {
                let s_ctx = usize::from(skip_left != 0) + usize::from(skip_above[mbx_idx] != 0);
                let coded = r.bit(CTX_MB_SKIP + s_ctx);
                if !coded {
                    skip_left = 1;
                    skip_above[mbx_idx] = 1;
                    dc.store(b8x, [0; 3]);
                    if b8x + 1 < b8_cols {
                        dc.store(b8x + 1, [0; 3]);
                    }
                    imode_left = [0, 0];
                    imode_above[b8x] = 0;
                    if b8x + 1 < b8_cols {
                        imode_above[b8x + 1] = 0;
                    }
                    continue;
                }
                skip_left = 0;
                skip_above[mbx_idx] = 0;
                r.bit(CTX_MB_MODE + 2)
            };

            if use_intra_mb {
                let is_ibc_16 = ibc_enabled && r.bit(CTX_MB_MODE + 1);
                let split_8 = !is_ibc_16 && can_split && r.bit(CTX_MB_MODE);
                if is_ibc_16 {
                    let mv = read_ibc_mv(r, w, h, &mut last_ibc)?;
                    let (sx, sy) = valid_ibc(mx, mby, mx, mby, mw, mh, w, h, mv[0], mv[1])?;
                    copy_ibc(p, info, sx, sy, mx, mby, mw, mh);
                    let has_res = r.bit(CTX_BLK_SKIP);
                    let dc_pred = dc.predict(b8x, mby == 0, true);
                    let (stored_dc, coded_res) = if has_res {
                        let mstep = if aq_enabled {
                            aq_step(step, read_aq(r))
                        } else {
                            step
                        };
                        decode_tx16(
                            r,
                            p,
                            info,
                            mx,
                            mby,
                            mw,
                            mh,
                            mstep,
                            cfl_enabled,
                            None,
                            false,
                            dc_pred,
                            true,
                            &mut blk16,
                            &mut sig_buf,
                        )?
                    } else {
                        ([0; 3], false)
                    };
                    dc.store(b8x, stored_dc);
                    if b8x + 1 < b8_cols {
                        dc.store(b8x + 1, stored_dc);
                    }
                    imode_left = [0, 0];
                    imode_above[b8x] = 0;
                    if b8x + 1 < b8_cols {
                        imode_above[b8x + 1] = 0;
                    }
                    let flag = if coded_res { BLK_CODED | BLK_IS16 } else { BLK_IS16 };
                    for dy in 0..2 {
                        for dx in 0..2 {
                            if b8y + dy < b8_rows && b8x + dx < b8_cols {
                                blk_info[(b8y + dy) * b8_cols + b8x + dx] = flag;
                            }
                        }
                    }
                } else if !split_8 {
                    let mode = read_mode(
                        r,
                        mby > 0,
                        mx > 0,
                        imode_above[b8x],
                        imode_left[0],
                    )?;
                    predict(
                        p,
                        w,
                        bits,
                        mx,
                        mby,
                        mw,
                        mh,
                        mode,
                        &mut pred_buf[..mw * mh],
                    );
                    let mstep = if aq_enabled {
                        aq_step(step, read_aq(r))
                    } else {
                        step
                    };
                    let dc_pred = dc.predict(b8x, mby == 0, true);
                    let (stored_dc, coded_res) = decode_tx16(
                        r,
                        p,
                        info,
                        mx,
                        mby,
                        mw,
                        mh,
                        mstep,
                        cfl_enabled,
                        Some(&pred_buf[..mw * mh]),
                        false,
                        dc_pred,
                        true,
                        &mut blk16,
                        &mut sig_buf,
                    )?;
                    dc.store(b8x, stored_dc);
                    if b8x + 1 < b8_cols {
                        dc.store(b8x + 1, stored_dc);
                    }
                    let m = mode as u8;
                    imode_left = [m, m];
                    imode_above[b8x] = m;
                    if b8x + 1 < b8_cols {
                        imode_above[b8x + 1] = m;
                    }
                    let _ = coded_res;
                    let flag = BLK_IS16 | BLK_CODED;
                    for dy in 0..2 {
                        for dx in 0..2 {
                            if b8y + dy < b8_rows && b8x + dx < b8_cols {
                                blk_info[(b8y + dy) * b8_cols + b8x + dx] = flag;
                            }
                        }
                    }
                } else {
                    let mstep = if aq_enabled {
                        aq_step(step, read_aq(r))
                    } else {
                        step
                    };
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
                        let is_ibc = ibc_enabled && r.bit(CTX_BLK_MODE);
                        if is_ibc {
                            let mv = read_ibc_mv(r, w, h, &mut last_ibc)?;
                            let (sx, sy) = valid_ibc(mx, mby, bx, by, bw, bh, w, h, mv[0], mv[1])?;
                            copy_ibc(p, info, sx, sy, bx, by, bw, bh);
                            let has_res = r.bit(CTX_BLK_SKIP + 1);
                            let (stored_dc, coded_res) = if has_res {
                                decode_tx8(
                                    r, p, info, bx, by, bw, bh, mstep, cfl_enabled, None,
                                    false, dc_pred, true, &mut blk8, &mut sig_buf,
                                )?
                            } else {
                                ([0; 3], false)
                            };
                            dc.store(qb8x, stored_dc);
                            imode_left[qy_idx] = 0;
                            imode_above[qb8x] = 0;
                            blk_info[qb8y * b8_cols + qb8x] = u8::from(coded_res);
                        } else if ccc_enabled && r.bit(CTX_BLK_MODE + 1) {
                            decode_ccc8(r, p, info, bx, by, bw, bh, mstep)?;
                            dc.store(qb8x, [0; 3]);
                            imode_left[qy_idx] = 0;
                            imode_above[qb8x] = 0;
                            blk_info[qb8y * b8_cols + qb8x] = 0;
                        } else {
                            let mode = read_mode(
                                r,
                                by > 0,
                                bx > 0,
                                imode_above[qb8x],
                                imode_left[qy_idx],
                            )?;
                            predict(
                                p,
                                w,
                                bits,
                                bx,
                                by,
                                bw,
                                bh,
                                mode,
                                &mut pred_buf[..bw * bh],
                            );
                            let (stored_dc, _) = decode_tx8(
                                r,
                                p,
                                info,
                                bx,
                                by,
                                bw,
                                bh,
                                mstep,
                                cfl_enabled,
                                Some(&pred_buf[..bw * bh]),
                                false,
                                dc_pred,
                                true,
                                &mut blk8,
                                &mut sig_buf,
                            )?;
                            dc.store(qb8x, stored_dc);
                            let m = mode as u8;
                            imode_left[qy_idx] = m;
                            imode_above[qb8x] = m;
                            blk_info[qb8y * b8_cols + qb8x] = BLK_CODED;
                        }
                    }
                }
            } else {
                // Non-skipped Inter MB
                let split_8 = can_split && r.bit(CTX_MB_MODE + 4);
                let mstep = if aq_enabled {
                    aq_step(step, read_aq(r))
                } else {
                    step
                };
                if !split_8 {
                    let is_blend16 = (mby > 0 || mx > 0) && r.bit(CTX_MB_MODE + 5);
                    let dc_pred = dc.predict(b8x, mby == 0, false);
                    let (stored_dc, coded_res, m_used) = if is_blend16 {
                        let mode = read_mode(
                            r,
                            mby > 0,
                            mx > 0,
                            imode_above[b8x],
                            imode_left[0],
                        )?;
                        predict(
                            p,
                            w,
                            bits,
                            mx,
                            mby,
                            mw,
                            mh,
                            mode,
                            &mut pred_buf[..mw * mh],
                        );
                        let (sd, _) = decode_tx16(
                            r,
                            p,
                            info,
                            mx,
                            mby,
                            mw,
                            mh,
                            mstep,
                            cfl_enabled,
                            Some(&pred_buf[..mw * mh]),
                            true,
                            dc_pred,
                            false,
                            &mut blk16,
                            &mut sig_buf,
                        )?;
                        (sd, true, mode as u8)
                    } else {
                        let (sd, cr) = decode_tx16(
                            r,
                            p,
                            info,
                            mx,
                            mby,
                            mw,
                            mh,
                            mstep,
                            cfl_enabled,
                            None,
                            false,
                            dc_pred,
                            false,
                            &mut blk16,
                            &mut sig_buf,
                        )?;
                        (sd, cr, 0)
                    };
                    dc.store(b8x, stored_dc);
                    if b8x + 1 < b8_cols {
                        dc.store(b8x + 1, stored_dc);
                    }
                    imode_left = [m_used, m_used];
                    imode_above[b8x] = m_used;
                    if b8x + 1 < b8_cols {
                        imode_above[b8x + 1] = m_used;
                    }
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
                        if !r.bit(CTX_BLK_SKIP + 2) {
                            dc.store(qb8x, [0; 3]);
                            imode_left[qy_idx] = 0;
                            imode_above[qb8x] = 0;
                            continue;
                        }
                        let dc_pred = dc.predict(qb8x, by == 0, false);
                        // Quad mode: 0 = Inter, 1 = Inter+SpatialBlend, 2 = Intra, 3 = IBC
                        let qmode = if !r.bit(CTX_BLK_MODE + 2) {
                            0
                        } else if !r.bit(CTX_BLK_MODE + 3) {
                            1
                        } else if ibc_enabled && r.bit(CTX_BLK_MODE + 4) {
                            3
                        } else {
                            2
                        };
                        match qmode {
                            0 => {
                                let (stored_dc, coded_res) = decode_tx8(
                                    r, p, info, bx, by, bw, bh, mstep, cfl_enabled, None,
                                    false, dc_pred, false, &mut blk8, &mut sig_buf,
                                )?;
                                dc.store(qb8x, stored_dc);
                                imode_left[qy_idx] = 0;
                                imode_above[qb8x] = 0;
                                blk_info[qb8y * b8_cols + qb8x] = u8::from(coded_res);
                            }
                            1 => {
                                let mode = read_mode(
                                    r,
                                    by > 0,
                                    bx > 0,
                                    imode_above[qb8x],
                                    imode_left[qy_idx],
                                )?;
                                predict(
                                    p,
                                    w,
                                    bits,
                                    bx,
                                    by,
                                    bw,
                                    bh,
                                    mode,
                                    &mut pred_buf[..bw * bh],
                                );
                                let (stored_dc, _) = decode_tx8(
                                    r,
                                    p,
                                    info,
                                    bx,
                                    by,
                                    bw,
                                    bh,
                                    mstep,
                                    cfl_enabled,
                                    Some(&pred_buf[..bw * bh]),
                                    true,
                                    dc_pred,
                                    false,
                                    &mut blk8,
                                    &mut sig_buf,
                                )?;
                                dc.store(qb8x, stored_dc);
                                let m = mode as u8;
                                imode_left[qy_idx] = m;
                                imode_above[qb8x] = m;
                                blk_info[qb8y * b8_cols + qb8x] = BLK_CODED;
                            }
                            2 => {
                                if ccc_enabled && r.bit(CTX_BLK_MODE + 1) {
                                    decode_ccc8(r, p, info, bx, by, bw, bh, mstep)?;
                                    dc.store(qb8x, [0; 3]);
                                    imode_left[qy_idx] = 0;
                                    imode_above[qb8x] = 0;
                                    blk_info[qb8y * b8_cols + qb8x] = 0;
                                } else {
                                    let mode = read_mode(
                                        r,
                                        by > 0,
                                        bx > 0,
                                        imode_above[qb8x],
                                        imode_left[qy_idx],
                                    )?;
                                    predict(
                                        p,
                                        w,
                                        bits,
                                        bx,
                                        by,
                                        bw,
                                        bh,
                                        mode,
                                        &mut pred_buf[..bw * bh],
                                    );
                                    let (stored_dc, _) = decode_tx8(
                                        r,
                                        p,
                                        info,
                                        bx,
                                        by,
                                        bw,
                                        bh,
                                        mstep,
                                        cfl_enabled,
                                        Some(&pred_buf[..bw * bh]),
                                        false,
                                        dc_pred,
                                        true,
                                        &mut blk8,
                                        &mut sig_buf,
                                    )?;
                                    dc.store(qb8x, stored_dc);
                                    let m = mode as u8;
                                    imode_left[qy_idx] = m;
                                    imode_above[qb8x] = m;
                                    blk_info[qb8y * b8_cols + qb8x] = BLK_CODED;
                                }
                            }
                            _ => {
                                let mv = read_ibc_mv(r, w, h, &mut last_ibc)?;
                                let (sx, sy) =
                                    valid_ibc(mx, mby, bx, by, bw, bh, w, h, mv[0], mv[1])?;
                                copy_ibc(p, info, sx, sy, bx, by, bw, bh);
                                let has_res = r.bit(CTX_BLK_SKIP + 1);
                                let (stored_dc, coded_res) = if has_res {
                                    decode_tx8(
                                        r, p, info, bx, by, bw, bh, mstep, cfl_enabled, None,
                                        false, dc_pred, true, &mut blk8, &mut sig_buf,
                                    )?
                                } else {
                                    ([0; 3], false)
                                };
                                dc.store(qb8x, stored_dc);
                                imode_left[qy_idx] = 0;
                                imode_above[qb8x] = 0;
                                blk_info[qb8y * b8_cols + qb8x] = u8::from(coded_res);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

pub(super) fn decode(
    r: &mut io::Take<impl BufRead>,
    info: ClipInfo,
    p: &mut [[u8; 4]],
    key: bool,
    scratch: &mut Vec<u8>,
) -> io::Result<()> {
    let step = short(r)? as i32;
    let flags = byte(r)?;
    let tile_byte = byte(r)?;
    let prediction = flags & 3;
    let (w, h) = (info.width as usize, info.height as usize);
    let mb_rows = h.div_ceil(16);
    let tile_count = usize::from(tile_byte & 0x0f) + 1;
    let ccc_enabled = tile_byte & 0x10 != 0;
    let ibc_enabled = flags & 128 != 0;
    if !(2..=16384).contains(&step)
        || prediction == 3
        || (key && prediction != 0)
        || (flags & 8 != 0 && (key || prediction == 2))
        || tile_byte & 0xe0 != 0
        || tile_count > mb_rows
        || (ccc_enabled && !ibc_enabled)
    {
        return Err(invalid("invalid cosine picture header"));
    }
    let deblock_on = flags & 4 != 0;
    let has_scroll = flags & 8 != 0;
    let aq_enabled = flags & 16 != 0;
    let has_wiener = flags & 32 != 0;
    let cfl_enabled = flags & 64 != 0;

    if has_scroll {
        scroll::Scroll::read(r, info)?.apply(p, info);
    }
    let wiener_params = if has_wiener {
        let mut wb = [0u8; 3];
        r.read_exact(&mut wb)?;
        let t0 = wb[0] as i8;
        let t1 = wb[1] as i8;
        let thresh = wb[2];
        if t0.abs() > 24
            || t1.abs() > 32
            || 128 - 2 * i32::from(t0) - 2 * i32::from(t1) <= 0
            || thresh == 0
        {
            return Err(invalid("invalid wiener filter parameters"));
        }
        Some(Wiener { t0, t1, thresh })
    } else {
        None
    };

    let rem = r.limit() as usize;
    let mut owned = Vec::new();
    let zero_copy = r.fill_buf()?.len() >= rem;
    let payload: &[u8] = if zero_copy {
        &r.fill_buf()?[..rem]
    } else {
        r.read_to_end(&mut owned)?;
        if owned.len() != rem {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated cosine payload",
            ));
        }
        &owned
    };

    let intra_pic = key || prediction == 2;
    let mb_cols = w.div_ceil(16);
    let b8_cols = w.div_ceil(8);
    let b8_rows = h.div_ceil(8);
    let dc_bytes = b8_cols * 12;
    let skip_bytes = mb_cols;
    let imode_bytes = b8_cols;
    let blk_bytes = b8_cols * b8_rows;
    let need = dc_bytes + skip_bytes + imode_bytes + blk_bytes;

    if tile_count == 1 {
        let mut ar = Reader::new(payload)?;
        if prediction == 1 {
            motion::read(&mut ar, info, p, scratch)?;
        }
        if scratch.len() < need {
            scratch
                .try_reserve_exact(need - scratch.len())
                .map_err(io::Error::other)?;
            scratch.resize(need, 0);
        }
        let (dc_mem, rest) = scratch[..need].split_at_mut(dc_bytes);
        let (skip_above, rest) = rest.split_at_mut(skip_bytes);
        let (imode_above, blk_info) = rest.split_at_mut(imode_bytes);
        decode_tile_band(
            &mut ar,
            info,
            p,
            dc_mem,
            skip_above,
            imode_above,
            blk_info,
            step,
            intra_pic,
            aq_enabled,
            cfl_enabled,
            ibc_enabled,
            ccc_enabled,
        )?;
        ar.finish()?;
    } else {
        let mut pos = 0usize;
        if prediction == 1 {
            if payload.len() < 4 {
                return Err(invalid("truncated cosine motion length"));
            }
            let mlen = u32::from_le_bytes(payload[..4].try_into().unwrap()) as usize;
            pos = 4;
            if mlen > payload.len() - pos {
                return Err(invalid("cosine motion payload exceeds packet"));
            }
            let mut mr = Reader::new(&payload[pos..pos + mlen])?;
            motion::read(&mut mr, info, p, scratch)?;
            mr.finish()?;
            pos += mlen;
        }
        let sizes_bytes = (tile_count - 1) * 4;
        if payload.len() - pos < sizes_bytes {
            return Err(invalid("truncated cosine tile length table"));
        }
        let mut tile_lens = [0usize; 16];
        let mut sum_lens = 0usize;
        for slot in tile_lens.iter_mut().take(tile_count - 1) {
            let len = u32::from_le_bytes(payload[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
            sum_lens = sum_lens
                .checked_add(len)
                .ok_or_else(|| invalid("cosine tile length overflow"))?;
            *slot = len;
        }
        if sum_lens > payload.len() - pos {
            return Err(invalid("cosine tile payloads exceed packet"));
        }
        tile_lens[tile_count - 1] = (payload.len() - pos) - sum_lens;

        if scratch.len() < need {
            scratch
                .try_reserve_exact(need - scratch.len())
                .map_err(io::Error::other)?;
            scratch.resize(need, 0);
        }
        let blk_copy_start = dc_bytes + skip_bytes + imode_bytes;
        let blk_slice = &mut scratch[blk_copy_start..blk_copy_start + blk_bytes];

        struct TileJob<'a> {
            tile_bytes: &'a [u8],
            band_info: ClipInfo,
            pixels: &'a mut [[u8; 4]],
            blk_info: &'a mut [u8],
            result: io::Result<()>,
        }
        let mut jobs: Vec<TileJob<'_>> = Vec::with_capacity(tile_count);
        let mut rem_px = &mut p[..];
        let mut rem_blk = &mut blk_slice[..];
        let mut tile_off = pos;
        for (t, &tlen) in tile_lens.iter().enumerate().take(tile_count) {
            let mb_y0 = t * mb_rows / tile_count;
            let mb_y1 = (t + 1) * mb_rows / tile_count;
            let y0 = mb_y0 * 16;
            let y1 = (mb_y1 * 16).min(h);
            let band_h = y1 - y0;
            let band_b8_rows = band_h.div_ceil(8);
            let (px_band, rest_px) = rem_px.split_at_mut(band_h * w);
            rem_px = rest_px;
            let (blk_band, rest_blk) = rem_blk.split_at_mut(band_b8_rows * b8_cols);
            rem_blk = rest_blk;
            let tile_bytes = &payload[tile_off..tile_off + tlen];
            tile_off += tlen;
            jobs.push(TileJob {
                tile_bytes,
                band_info: ClipInfo {
                    height: band_h as u32,
                    ..info
                },
                pixels: px_band,
                blk_info: blk_band,
                result: Ok(()),
            });
        }
        crate::parallel::for_each_mut(&mut jobs, |_, job| {
            job.result = (|| -> io::Result<()> {
                let mut ar = Reader::new(job.tile_bytes)?;
                let mut dc_mem = vec![0u8; dc_bytes];
                let mut skip_above = vec![0u8; skip_bytes];
                let mut imode_above = vec![0u8; imode_bytes];
                decode_tile_band(
                    &mut ar,
                    job.band_info,
                    job.pixels,
                    &mut dc_mem,
                    &mut skip_above,
                    &mut imode_above,
                    job.blk_info,
                    step,
                    intra_pic,
                    aq_enabled,
                    cfl_enabled,
                    ibc_enabled,
                    ccc_enabled,
                )?;
                ar.finish()
            })();
        });
        for job in jobs {
            job.result?;
        }
    }

    if zero_copy {
        r.consume(rem);
    }

    if deblock_on {
        let blk_copy_start = dc_bytes + skip_bytes + imode_bytes;
        deblock(
            info,
            p,
            &scratch[blk_copy_start..blk_copy_start + blk_bytes],
            step,
        );
    }
    if let Some(wp) = wiener_params {
        wiener(info, p, wp, scratch);
    }
    Ok(())
}

#[cfg(all(test, feature = "encode"))]
mod tests;
