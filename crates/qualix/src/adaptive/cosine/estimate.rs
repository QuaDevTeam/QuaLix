//! Hierarchical luminance+chroma motion search with Hadamard SATD and cubic subpixel refinement.
use super::super::{layout, rgb};
use super::motion::{FILTER, LIMIT_X, LIMIT_Y, MotionBlock, RADIUS_X, RADIUS_Y, SIDE, Vector, median_pred};
use crate::ClipInfo;

const BORDER_X: usize = RADIUS_X + 2;
const BORDER_Y: usize = RADIUS_Y + 2;

#[inline(always)]
fn hadamard4_satd(diff: &[i32; 16]) -> i32 {
    crate::simd::hadamard4_satd(diff)
}

struct Planes {
    w: usize,
    h: usize,
    stride: usize,
    src_y: Vec<u8>,
    prev_y: Vec<u8>,
    src_co: Vec<i8>,
    prev_co: Vec<i8>,
    src_cg: Vec<i8>,
    prev_cg: Vec<i8>,
    src_pyr: Vec<u8>,
    prev_pyr: Vec<u8>,
    pw: usize,
    ph: usize,
    p_stride: usize,
}

impl Planes {
    fn new(src: &[u8], prev: &[u8], info: ClipInfo) -> Self {
        let (w, h) = (info.width as usize, info.height as usize);
        let stride = w + 2 * BORDER_X;
        let (bits, mask) = layout(info.color);
        let shift = bits - 8;
        let orig = src.as_chunks::<4>().0;
        let old = prev.as_chunks::<4>().0;
        let (pw, ph) = (w.div_ceil(4), h.div_ceil(4));
        let p_pad = 32;
        let p_stride = pw + 2 * p_pad;

        let build_src = || {
            let mut src_y = Vec::with_capacity(w * h);
            let mut src_co = Vec::with_capacity(w * h);
            let mut src_cg = Vec::with_capacity(w * h);
            for p in orig {
                let [r, g, b] = rgb(p, bits, mask).map(|v| (v >> shift) as i32);
                let co = r - b;
                let t = b + (co >> 1);
                let cg = g - t;
                let y = t + (cg >> 1);
                src_y.push(y as u8);
                src_co.push((co >> 1) as i8);
                src_cg.push((cg >> 1) as i8);
            }
            let mut src_pyr = vec![0u8; pw * ph];
            for py in 0..ph {
                for px in 0..pw {
                    let mut sum = 0u32;
                    let mut cnt = 0u32;
                    for j in 0..4 {
                        let yy = (py * 4 + j).min(h - 1);
                        for i in 0..4 {
                            let xx = (px * 4 + i).min(w - 1);
                            sum += u32::from(src_y[yy * w + xx]);
                            cnt += 1;
                        }
                    }
                    src_pyr[py * pw + px] = (sum / cnt) as u8;
                }
            }
            (src_y, src_co, src_cg, src_pyr)
        };

        let build_prev = || {
            let mut prev_y = vec![0u8; stride * (h + 2 * BORDER_Y)];
            let mut prev_co = vec![0i8; stride * (h + 2 * BORDER_Y)];
            let mut prev_cg = vec![0i8; stride * (h + 2 * BORDER_Y)];
            for row in 0..h + 2 * BORDER_Y {
                let y = row.saturating_sub(BORDER_Y).min(h - 1);
                let line = &old[y * w..(y + 1) * w];
                let dst_base = row * stride;
                let to_ycocg = |p: &[u8; 4]| {
                    let [r, g, b] = rgb(p, bits, mask).map(|v| (v >> shift) as i32);
                    let co = r - b;
                    let t = b + (co >> 1);
                    let cg = g - t;
                    let luma = t + (cg >> 1);
                    (luma as u8, (co >> 1) as i8, (cg >> 1) as i8)
                };
                let first = to_ycocg(&line[0]);
                let last = to_ycocg(&line[w - 1]);
                prev_y[dst_base..dst_base + BORDER_X].fill(first.0);
                prev_co[dst_base..dst_base + BORDER_X].fill(first.1);
                prev_cg[dst_base..dst_base + BORDER_X].fill(first.2);
                for (i, p) in line.iter().enumerate() {
                    let (ly, lco, lcg) = to_ycocg(p);
                    prev_y[dst_base + BORDER_X + i] = ly;
                    prev_co[dst_base + BORDER_X + i] = lco;
                    prev_cg[dst_base + BORDER_X + i] = lcg;
                }
                prev_y[dst_base + BORDER_X + w..dst_base + stride].fill(last.0);
                prev_co[dst_base + BORDER_X + w..dst_base + stride].fill(last.1);
                prev_cg[dst_base + BORDER_X + w..dst_base + stride].fill(last.2);
            }
            let mut prev_pyr = vec![0u8; p_stride * (ph + 2 * p_pad)];
            for row in 0..ph + 2 * p_pad {
                let py = row.saturating_sub(p_pad).min(ph - 1);
                let dst = row * p_stride;
                for px in 0..pw {
                    let mut sum = 0u32;
                    for j in 0..4 {
                        let yy = (py * 4 + j).min(h - 1) + BORDER_Y;
                        for i in 0..4 {
                            let xx = (px * 4 + i).min(w - 1) + BORDER_X;
                            sum += u32::from(prev_y[yy * stride + xx]);
                        }
                    }
                    prev_pyr[dst + p_pad + px] = (sum / 16) as u8;
                }
                let first = prev_pyr[dst + p_pad];
                let last = prev_pyr[dst + p_pad + pw - 1];
                prev_pyr[dst..dst + p_pad].fill(first);
                prev_pyr[dst + p_pad + pw..dst + p_stride].fill(last);
            }
            (prev_y, prev_co, prev_cg, prev_pyr)
        };

        let ((src_y, src_co, src_cg, src_pyr), (prev_y, prev_co, prev_cg, prev_pyr)) =
            if w * h >= 200_000 {
                crate::parallel::join(build_src, build_prev)
            } else {
                (build_src(), build_prev())
            };

        Self {
            w,
            h,
            stride,
            src_y,
            prev_y,
            src_co,
            prev_co,
            src_cg,
            prev_cg,
            src_pyr,
            prev_pyr,
            pw,
            ph,
            p_stride,
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn sad_int(
        &self,
        x: usize,
        y: usize,
        bw: usize,
        bh: usize,
        dx: i32,
        dy: i32,
        full: bool,
    ) -> i32 {
        let mut err = 0i32;
        let step = if bw == 16 && !full { 2 } else { 1 };
        if step == 1 && (bw == 16 || bw == 8) {
            let s0 = y * self.w + x;
            let p0 = ((y + BORDER_Y) as isize + dy as isize) as usize * self.stride
                + ((x + BORDER_X) as isize + dx as isize) as usize;
            return crate::simd::sad_block_ycocg(
                &self.src_y[s0..],
                &self.prev_y[p0..],
                &self.src_co[s0..],
                &self.prev_co[p0..],
                &self.src_cg[s0..],
                &self.prev_cg[p0..],
                bw,
                bh,
                self.w,
                self.stride,
            );
        }
        for j in (0..bh).step_by(step) {
            let sy = (y + j) * self.w;
            let py = (y + j + BORDER_Y) as isize + dy as isize;
            let p_row = (py as usize) * self.stride;
            for i in (0..bw).step_by(step) {
                let s_idx = sy + x + i;
                let p_idx = p_row + ((x + i + BORDER_X) as isize + dx as isize) as usize;
                let dy_err = i32::from(self.src_y[s_idx]).abs_diff(i32::from(self.prev_y[p_idx])) as i32;
                let dco = i32::from(self.src_co[s_idx]).abs_diff(i32::from(self.prev_co[p_idx])) as i32;
                let dcg = i32::from(self.src_cg[s_idx]).abs_diff(i32::from(self.prev_cg[p_idx])) as i32;
                err += dy_err + ((dco + dcg) >> 1);
            }
        }
        if step == 2 { err * 4 } else { err }
    }

    #[inline]
    fn satd_cubic(&self, x: usize, y: usize, bw: usize, bh: usize, mv: Vector) -> i32 {
        let [dx, dy] = mv.map(|v| v.div_euclid(8));
        let [fx, fy] = mv.map(|v| v.rem_euclid(8) as usize);
        let [cx, cy] = mv.map(|v| (v + 4).div_euclid(8));
        if fx == 0 && fy == 0 && bw >= 4 && bh >= 4 {
            let mut total = 0;
            for by in (0..bh.min(self.h - y)).step_by(4) {
                for bx in (0..bw.min(self.w - x)).step_by(4) {
                    if by + 4 > self.h - y || bx + 4 > self.w - x {
                        continue;
                    }
                    let mut diff = [0i32; 16];
                    for j in 0..4 {
                        let s_row = (y + by + j) * self.w + x + bx;
                        let p_row = ((y + by + j + BORDER_Y) as isize + dy as isize) as usize
                            * self.stride
                            + ((x + bx + BORDER_X) as isize + dx as isize) as usize;
                        for i in 0..4 {
                            diff[j * 4 + i] = i32::from(self.src_y[s_row + i])
                                - i32::from(self.prev_y[p_row + i]);
                        }
                    }
                    total += hadamard4_satd(&diff);
                }
            }
            // Add chroma penalty
            let mut cerr = 0i32;
            for j in (0..bh.min(self.h - y)).step_by(2) {
                let s_row = (y + j) * self.w + x;
                let p_row = ((y + j + BORDER_Y) as isize + cy as isize) as usize * self.stride
                    + ((x + BORDER_X) as isize + cx as isize) as usize;
                for i in (0..bw.min(self.w - x)).step_by(2) {
                    cerr += (i32::from(self.src_co[s_row + i]) - i32::from(self.prev_co[p_row + i])).abs()
                        + (i32::from(self.src_cg[s_row + i]) - i32::from(self.prev_cg[p_row + i])).abs();
                }
            }
            return total + cerr * 2;
        }
        // Cubic 4-tap subpixel interpolation matching decoder FILTER
        let fx_w = FILTER[fx];
        let fy_w = FILTER[fy];
        let mut pred = [0i32; 256];
        let width = bw.min(self.w - x);
        let height = bh.min(self.h - y);
        let mut hbuf = [0i32; SIDE * (SIDE + 3)];
        for j in 0..height + 3 {
            let py = ((y + BORDER_Y) as isize + dy as isize + j as isize - 1) as usize * self.stride;
            for i in 0..width {
                let px = ((x + i + BORDER_X) as isize + dx as isize) as usize;
                hbuf[j * SIDE + i] = if fx == 0 {
                    i32::from(self.prev_y[py + px]) * 128
                } else {
                    i32::from(self.prev_y[py + px - 1]) * fx_w[0]
                        + i32::from(self.prev_y[py + px]) * fx_w[1]
                        + i32::from(self.prev_y[py + px + 1]) * fx_w[2]
                        + i32::from(self.prev_y[py + px + 2]) * fx_w[3]
                };
            }
        }
        for j in 0..height {
            for i in 0..width {
                let v = if fy == 0 {
                    (hbuf[(j + 1) * SIDE + i] + 64) >> 7
                } else {
                    (hbuf[j * SIDE + i] * fy_w[0]
                        + hbuf[(j + 1) * SIDE + i] * fy_w[1]
                        + hbuf[(j + 2) * SIDE + i] * fy_w[2]
                        + hbuf[(j + 3) * SIDE + i] * fy_w[3]
                        + 8192)
                        >> 14
                };
                pred[j * SIDE + i] = v.clamp(0, 255);
            }
        }
        let mut total = 0;
        for by in (0..height).step_by(4) {
            for bx in (0..width).step_by(4) {
                if by + 4 > height || bx + 4 > width {
                    continue;
                }
                let mut diff = [0i32; 16];
                for j in 0..4 {
                    let s_row = (y + by + j) * self.w + x + bx;
                    let p_row = (by + j) * SIDE + bx;
                    for i in 0..4 {
                        diff[j * 4 + i] = i32::from(self.src_y[s_row + i]) - pred[p_row + i];
                    }
                }
                total += hadamard4_satd(&diff);
            }
        }
        let mut cerr = 0i32;
        for j in (0..height).step_by(2) {
            let s_row = (y + j) * self.w + x;
            let p_row = ((y + j + BORDER_Y) as isize + cy as isize) as usize * self.stride
                + ((x + BORDER_X) as isize + cx as isize) as usize;
            for i in (0..width).step_by(2) {
                cerr += (i32::from(self.src_co[s_row + i]) - i32::from(self.prev_co[p_row + i])).abs()
                    + (i32::from(self.src_cg[s_row + i]) - i32::from(self.prev_cg[p_row + i])).abs();
            }
        }
        total + cerr * 2
    }

    fn sad_pyr(&self, px: usize, py: usize, dx: i32, dy: i32) -> i32 {
        let mut err = 0i32;
        let p_pad = 32isize;
        for j in 0..4.min(self.ph - py) {
            let s_row = (py + j) * self.pw + px;
            let r_row = ((py + j) as isize + p_pad + dy as isize) as usize * self.p_stride
                + ((px as isize + p_pad + dx as isize) as usize);
            for i in 0..4.min(self.pw - px) {
                err += i32::from(self.src_pyr[s_row + i])
                    .abs_diff(i32::from(self.prev_pyr[r_row + i])) as i32;
            }
        }
        err * 16
    }
}

#[inline]
fn mv_cost(mv: Vector, mvp: Vector, prec: u8) -> i32 {
    if mv == mvp {
        return 0;
    }
    if mv == [0, 0] {
        return 3;
    }
    let dx = (mv[0] - mvp[0]) >> prec;
    let dy = (mv[1] - mvp[1]) >> prec;
    5 + 2 * (1 + dx.unsigned_abs()).ilog2() as i32 + 2 * (1 + dy.unsigned_abs()).ilog2() as i32
}

pub(super) fn field(
    src: &[u8],
    prev: &[u8],
    info: ClipInfo,
    pan: (i32, i32),
    fractional: bool,
    cap: usize,
    scroll_hint: Option<Vector>,
) -> (Vec<MotionBlock>, u8, i64) {
    let planes = Planes::new(src, prev, info);
    let (w, h) = (planes.w, planes.h);
    let mb_cols = w.div_ceil(SIDE);
    let mb_rows = h.div_ceil(SIDE);
    let bpp_q8 = (cap * 8 * 256) / (w * h).max(1);
    let prec: u8 = if !fractional || bpp_q8 < 6 {
        3 // full pixel
    } else if bpp_q8 < 20 {
        2 // 1/2 px
    } else if bpp_q8 < 56 {
        1 // 1/4 px
    } else {
        0 // 1/8 px
    };
    let step_unit = 1i32 << prec;
    let bpp_milli = ((cap.max(1) as u64 * 8000) / (w * h).max(1) as u64).max(1);
    let est_qstep = (580 / bpp_milli.isqrt().max(1)).clamp(2, 48) as i32;
    let price = est_qstep.clamp(2, 28);
    let satd_price = price + (price >> 2);
    let frac_bias = |v: Vector, pred_v: Vector| {
        if v == pred_v {
            0
        } else {
            i32::from(v[0] & 7 != 0) * 2 + i32::from(v[1] & 7 != 0) * 2
        }
    };

    let pan_mv = [-pan.0 * 8, -pan.1 * 8];
    let quantize_mv = |v: Vector| [(v[0] >> prec) * step_unit, (v[1] >> prec) * step_unit];

    let solve_mb = |mbx: usize,
                    mby: usize,
                    left: Vector,
                    top: Vector,
                    top_right: Vector,
                    top_left: Vector|
     -> (MotionBlock, Vector, i64) {
        let x = mbx * SIDE;
        let y = mby * SIDE;
        let bw = SIDE.min(w - x);
        let bh = SIDE.min(h - y);
        let mvp = median_pred(left, top, top_right, mbx, mby);
        let mvp_q = quantize_mv(mvp);

        // 1) Test integer candidates + coarse 4x pyramid search
        let mut best_int = [0i32; 2];
        let zero_sad = planes.sad_int(x, y, bw, bh, 0, 0, true);
        let mut best_cost = zero_sad + mv_cost([0, 0], mvp_q, prec) * price;

        for cand in [
            mvp_q,
            left,
            top,
            top_right,
            top_left,
            pan_mv,
            scroll_hint.unwrap_or([0, 0]),
        ] {
            let c_int = [cand[0] >> 3, cand[1] >> 3];
            if c_int[0].abs() <= RADIUS_X as i32 && c_int[1].abs() <= RADIUS_Y as i32 {
                let sc = planes.sad_int(x, y, bw, bh, c_int[0], c_int[1], true)
                    + mv_cost([c_int[0] * 8, c_int[1] * 8], mvp_q, prec) * price;
                if sc < best_cost {
                    best_cost = sc;
                    best_int = c_int;
                }
            }
        }

        // Coarse pyramid search over +/-96 x +/-48 (+/-24 x +/-12 at 4x downsampled)
        if best_cost > 48 {
            let (px, py) = (x / 4, y / 4);
            let mvp_pyr = [mvp_q[0] >> 5, mvp_q[1] >> 5];
            let mut pyr_best = [best_int[0] / 4, best_int[1] / 4];
            let mut pyr_score = planes.sad_pyr(px, py, pyr_best[0], pyr_best[1])
                + ((pyr_best[0] - mvp_pyr[0]).abs() + (pyr_best[1] - mvp_pyr[1]).abs()) * 3;
            for step in [8, 4, 2, 1] {
                let cur = pyr_best;
                for [ix, iy] in [
                    [-1, 0],
                    [1, 0],
                    [0, -1],
                    [0, 1],
                    [-1, -1],
                    [1, -1],
                    [-1, 1],
                    [1, 1],
                ] {
                    let nx = cur[0] + ix * step;
                    let ny = cur[1] + iy * step;
                    if nx.abs() <= 24 && ny.abs() <= 12 {
                        let sc = planes.sad_pyr(px, py, nx, ny)
                            + ((nx - mvp_pyr[0]).abs() + (ny - mvp_pyr[1]).abs()) * 3;
                        if sc < pyr_score {
                            pyr_score = sc;
                            pyr_best = [nx, ny];
                        }
                    }
                }
            }
            let p_cand = [
                (pyr_best[0] * 4).clamp(-(RADIUS_X as i32), RADIUS_X as i32),
                (pyr_best[1] * 4).clamp(-(RADIUS_Y as i32), RADIUS_Y as i32),
            ];
            let p_sc = planes.sad_int(x, y, bw, bh, p_cand[0], p_cand[1], false)
                + mv_cost([p_cand[0] * 8, p_cand[1] * 8], mvp_q, prec) * price;
            if p_sc < best_cost {
                best_cost = p_sc;
                best_int = p_cand;
            }
            // Local full-pixel integer refinement around best_int
            for step in [8, 4, 2, 1] {
                let full = step <= 2;
                let cur = best_int;
                for [ix, iy] in [
                    [-1, 0],
                    [1, 0],
                    [0, -1],
                    [0, 1],
                    [-1, -1],
                    [1, -1],
                    [-1, 1],
                    [1, 1],
                ] {
                    let nx = cur[0] + ix * step;
                    let ny = cur[1] + iy * step;
                    if nx.abs() <= RADIUS_X as i32 && ny.abs() <= RADIUS_Y as i32 {
                        let sc = planes.sad_int(x, y, bw, bh, nx, ny, full)
                            + mv_cost([nx * 8, ny * 8], mvp_q, prec) * price;
                        if sc < best_cost {
                            best_cost = sc;
                            best_int = [nx, ny];
                        }
                    }
                }
            }
        } else if best_cost > 8 {
            for step in [2, 1] {
                let cur = best_int;
                for [ix, iy] in [
                    [-1, 0],
                    [1, 0],
                    [0, -1],
                    [0, 1],
                    [-1, -1],
                    [1, -1],
                    [-1, 1],
                    [1, 1],
                ] {
                    let nx = cur[0] + ix * step;
                    let ny = cur[1] + iy * step;
                    if nx.abs() <= RADIUS_X as i32 && ny.abs() <= RADIUS_Y as i32 {
                        let sc = planes.sad_int(x, y, bw, bh, nx, ny, true)
                            + mv_cost([nx * 8, ny * 8], mvp_q, prec) * price;
                        if sc < best_cost {
                            best_cost = sc;
                            best_int = [nx, ny];
                        }
                    }
                }
            }
        }

        // 2) Subpixel Hadamard SATD refinement at allowed precision
        let mut best_mv = [best_int[0] * 8, best_int[1] * 8];
        let mut best_satd = planes.satd_cubic(x, y, bw, bh, best_mv)
            + mv_cost(best_mv, mvp_q, prec) * satd_price;
        // Also evaluate mvp_q directly with SATD so fractional mvp wins cleanly
        if mvp_q != best_mv && mvp_q[0].abs() <= LIMIT_X && mvp_q[1].abs() <= LIMIT_Y {
            let sc = planes.satd_cubic(x, y, bw, bh, mvp_q) + frac_bias(mvp_q, mvp_q);
            if sc < best_satd {
                best_satd = sc;
                best_mv = mvp_q;
            }
        }
        if prec < 3 && best_satd > 24 {
            for &step in &[4, 2, 1] {
                if step < step_unit {
                    break;
                }
                let cur = best_mv;
                for [ix, iy] in [
                    [-1, 0],
                    [1, 0],
                    [0, -1],
                    [0, 1],
                    [-1, -1],
                    [1, -1],
                    [-1, 1],
                    [1, 1],
                ] {
                    let cand = [cur[0] + ix * step, cur[1] + iy * step];
                    if cand[0].abs() <= LIMIT_X && cand[1].abs() <= LIMIT_Y {
                        let sc = planes.satd_cubic(x, y, bw, bh, cand)
                            + mv_cost(cand, mvp_q, prec) * satd_price
                            + frac_bias(cand, mvp_q);
                        if sc < best_satd {
                            best_satd = sc;
                            best_mv = cand;
                        }
                    }
                }
            }
        }

        // 3) Evaluate 4x 8x8 split on high-residual boundary macroblocks
        let mut mb = MotionBlock {
            mv: [best_mv; 4],
            split: false,
        };
        let mut final_satd = best_satd;
        if w - x > 8 && h - y > 8 && best_satd > 232 + satd_price * 9 {
            let mut split_mvs = [best_mv; 4];
            let mut split_satd = 6 * satd_price; // split signaling penalty
            let mut prev_q = mvp_q;
            let radial_cand = if mby > 0 && mbx > 0 {
                [
                    (2 * left[0] - top_left[0]).clamp(-LIMIT_X, LIMIT_X),
                    (2 * top[1] - top_left[1]).clamp(-LIMIT_Y, LIMIT_Y),
                ]
            } else {
                [0, 0]
            };
            for (q, (qx, qy)) in [(0, 0), (8, 0), (0, 8), (8, 8)].into_iter().enumerate() {
                let qbw = 8.min(w - (x + qx));
                let qbh = 8.min(h - (y + qy));
                let mut q_best = best_mv;
                let mut q_sc = planes.satd_cubic(x + qx, y + qy, qbw, qbh, q_best)
                    + mv_cost(q_best, prev_q, prec) * satd_price
                    + frac_bias(q_best, prev_q);
                for cand in [
                    [0, 0],
                    left,
                    top,
                    top_right,
                    radial_cand,
                    prev_q,
                    scroll_hint.unwrap_or([0, 0]),
                ] {
                    let cq = quantize_mv(cand);
                    if cq != q_best && cq[0].abs() <= LIMIT_X && cq[1].abs() <= LIMIT_Y {
                        let sc = planes.satd_cubic(x + qx, y + qy, qbw, qbh, cq)
                            + mv_cost(cq, prev_q, prec) * satd_price
                            + frac_bias(cq, prev_q);
                        if sc < q_sc {
                            q_sc = sc;
                            q_best = cq;
                        }
                    }
                }
                for &step in &[8, 4, 2, 1] {
                    if step < step_unit {
                        break;
                    }
                    let cur = q_best;
                    for [ix, iy] in [[-1, 0], [1, 0], [0, -1], [0, 1]] {
                        let cand = [cur[0] + ix * step, cur[1] + iy * step];
                        if cand[0].abs() <= LIMIT_X && cand[1].abs() <= LIMIT_Y {
                            let sc = planes.satd_cubic(x + qx, y + qy, qbw, qbh, cand)
                                + mv_cost(cand, prev_q, prec) * satd_price
                                + frac_bias(cand, prev_q);
                            if sc < q_sc {
                                q_sc = sc;
                                q_best = cand;
                            }
                        }
                    }
                }
                split_mvs[q] = q_best;
                split_satd += q_sc;
                prev_q = q_best;
            }
            if split_satd < best_satd {
                final_satd = split_satd;
                mb = MotionBlock {
                    mv: split_mvs,
                    split: true,
                };
            }
        }
        let gain = if mb.split || mb.mv[0] != [0, 0] {
            let zero_satd = planes.satd_cubic(x, y, bw, bh, [0, 0]);
            i64::from((zero_satd - final_satd).max(0))
        } else {
            0
        };
        let rep = if mb.split { mb.mv[3] } else { mb.mv[0] };
        (mb, rep, gain)
    };

    let mut total_gain = 0i64;
    if mb_cols * mb_rows >= 512 && crate::parallel::num_threads() > 1 {
        let mut out = vec![
            MotionBlock {
                mv: [[0; 2]; 4],
                split: false,
            };
            mb_cols * mb_rows
        ];
        let mut rep_grid = vec![[0i32; 2]; mb_cols * mb_rows];
        let mut wave: Vec<(usize, usize, MotionBlock, Vector, i64)> = Vec::with_capacity(mb_rows);
        let num_waves = mb_cols + 2 * mb_rows.saturating_sub(1);
        for d in 0..num_waves {
            let mby_start = (d + 1).saturating_sub(mb_cols).div_ceil(2);
            let mby_end = (d / 2 + 1).min(mb_rows);
            wave.clear();
            for mby in mby_start..mby_end {
                let mbx = d - 2 * mby;
                wave.push((
                    mbx,
                    mby,
                    MotionBlock {
                        mv: [[0; 2]; 4],
                        split: false,
                    },
                    [0, 0],
                    0,
                ));
            }
            let grid_ref = &rep_grid;
            crate::parallel::for_each_mut(&mut wave, |_, item| {
                let (mbx, mby) = (item.0, item.1);
                let left = if mbx > 0 {
                    grid_ref[mby * mb_cols + mbx - 1]
                } else {
                    [0, 0]
                };
                let top = if mby > 0 {
                    grid_ref[(mby - 1) * mb_cols + mbx]
                } else {
                    [0, 0]
                };
                let top_left = if mby > 0 && mbx > 0 {
                    grid_ref[(mby - 1) * mb_cols + mbx - 1]
                } else {
                    [0, 0]
                };
                let top_right = if mby > 0 && mbx + 1 < mb_cols {
                    grid_ref[(mby - 1) * mb_cols + mbx + 1]
                } else if mby > 0 && mbx > 0 {
                    top_left
                } else {
                    [0, 0]
                };
                let (mb, rep, gain) = solve_mb(mbx, mby, left, top, top_right, top_left);
                item.2 = mb;
                item.3 = rep;
                item.4 = gain;
            });
            for &(mbx, mby, ref mb, rep, gain) in &wave {
                let idx = mby * mb_cols + mbx;
                out[idx] = mb.clone();
                rep_grid[idx] = rep;
                total_gain += gain;
            }
        }
        return (out, prec, total_gain);
    }

    let mut out = Vec::with_capacity(mb_cols * mb_rows);
    let mut above = vec![[0i32; 2]; mb_cols];
    for mby in 0..mb_rows {
        let mut left = [0i32; 2];
        let mut top_left = [0i32; 2];
        for mbx in 0..mb_cols {
            let top = above[mbx];
            let top_right = if mby > 0 && mbx + 1 < mb_cols {
                above[mbx + 1]
            } else if mby > 0 && mbx > 0 {
                top_left
            } else {
                [0, 0]
            };
            let (mb, rep, gain) = solve_mb(mbx, mby, left, top, top_right, top_left);
            total_gain += gain;
            top_left = top;
            above[mbx] = rep;
            left = rep;
            out.push(mb);
        }
    }
    (out, prec, total_gain)
}
