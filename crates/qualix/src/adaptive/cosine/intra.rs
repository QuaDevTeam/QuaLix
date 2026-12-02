//! Causal spatial intra prediction and safe intra block copy on the single canvas.
use super::super::rgb;
use super::coder::{CTX_INTRA_MPM, Reader};
use crate::{ClipInfo, Color, invalid};
use std::io::{self, Read};

pub(super) const INTRA_MODES: usize = 7;

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
#[repr(u8)]
pub(super) enum IntraMode {
    Dc = 0,
    Planar = 1,
    Vertical = 2,
    Horizontal = 3,
    Paeth = 4,
    DiagDr = 5,
    DiagDl = 6,
}

impl IntraMode {
    pub(super) fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Dc,
            1 => Self::Planar,
            2 => Self::Vertical,
            3 => Self::Horizontal,
            4 => Self::Paeth,
            5 => Self::DiagDr,
            _ => Self::DiagDl,
        }
    }
}

pub(super) fn mpms(top: u8, left: u8) -> [u8; 2] {
    let m0 = top;
    let m1 = if left != top {
        left
    } else if top != IntraMode::Planar as u8 {
        IntraMode::Planar as u8
    } else {
        IntraMode::Dc as u8
    };
    [m0, m1]
}

pub(super) fn read_mode(
    r: &mut Reader<'_, impl Read>,
    has_top: bool,
    has_left: bool,
    top: u8,
    left: u8,
) -> io::Result<IntraMode> {
    let mpm = mpms(
        if has_top { top } else { 0 },
        if has_left { left } else { 0 },
    );
    let ctx = usize::from(has_top && has_left && top == left);
    if !r.bit(CTX_INTRA_MPM + ctx) {
        let which = usize::from(r.bit(CTX_INTRA_MPM + 2));
        return Ok(IntraMode::from_u8(mpm[which]));
    }
    let rem = if !r.bit(CTX_INTRA_MPM + 3) {
        usize::from(r.bit(CTX_INTRA_MPM + 4))
    } else if !r.bit(CTX_INTRA_MPM + 5) {
        2
    } else if !r.bit(CTX_INTRA_MPM + 5) {
        3
    } else {
        4
    };
    let mut k = 0usize;
    for m in 0..INTRA_MODES as u8 {
        if m == mpm[0] || m == mpm[1] {
            continue;
        }
        if k == rem {
            return Ok(IntraMode::from_u8(m));
        }
        k += 1;
    }
    unreachable!()
}

#[cfg(feature = "encode")]
pub(super) fn write_mode(
    w: &mut super::coder::Writer,
    mode: u8,
    has_top: bool,
    has_left: bool,
    top: u8,
    left: u8,
) {
    let mpm = mpms(
        if has_top { top } else { 0 },
        if has_left { left } else { 0 },
    );
    let ctx = usize::from(has_top && has_left && top == left);
    if mode == mpm[0] || mode == mpm[1] {
        w.bit(CTX_INTRA_MPM + ctx, false);
        w.bit(CTX_INTRA_MPM + 2, mode == mpm[1]);
        return;
    }
    w.bit(CTX_INTRA_MPM + ctx, true);
    let rem = (0..mode).filter(|&m| m != mpm[0] && m != mpm[1]).count();
    if rem < 2 {
        w.bit(CTX_INTRA_MPM + 3, false);
        w.bit(CTX_INTRA_MPM + 4, rem == 1);
    } else {
        w.bit(CTX_INTRA_MPM + 3, true);
        if rem == 2 {
            w.bit(CTX_INTRA_MPM + 5, false);
        } else {
            w.bit(CTX_INTRA_MPM + 5, true);
            w.bit(CTX_INTRA_MPM + 5, rem == 4);
        }
    }
}

#[cfg(feature = "encode")]
pub(super) fn est_mode_bits(
    w: &super::coder::Writer,
    mode: u8,
    has_top: bool,
    has_left: bool,
    top: u8,
    left: u8,
) -> u32 {
    let mpm = mpms(
        if has_top { top } else { 0 },
        if has_left { left } else { 0 },
    );
    let ctx = usize::from(has_top && has_left && top == left);
    if mode == mpm[0] || mode == mpm[1] {
        return w.est_bit(CTX_INTRA_MPM + ctx, false)
            + w.est_bit(CTX_INTRA_MPM + 2, mode == mpm[1]);
    }
    let mut cost = w.est_bit(CTX_INTRA_MPM + ctx, true);
    let rem = (0..mode).filter(|&m| m != mpm[0] && m != mpm[1]).count();
    if rem < 2 {
        cost += w.est_bit(CTX_INTRA_MPM + 3, false) + w.est_bit(CTX_INTRA_MPM + 4, rem == 1);
    } else {
        cost += w.est_bit(CTX_INTRA_MPM + 3, true);
        if rem == 2 {
            cost += w.est_bit(CTX_INTRA_MPM + 5, false);
        } else {
            cost +=
                w.est_bit(CTX_INTRA_MPM + 5, true) + w.est_bit(CTX_INTRA_MPM + 5, rem == 4);
        }
    }
    cost
}

#[inline(always)]
fn sample_rgb(p: &[u8; 4], bits: u32, mask: u32) -> [u32; 3] {
    if bits == 8 {
        [u32::from(p[0]), u32::from(p[1]), u32::from(p[2])]
    } else {
        rgb(p, bits, mask)
    }
}

/// Fill `out[0..bw * bh]` with spatial intra prediction for block `(x, y)` of size `bw × bh`.
#[allow(clippy::too_many_arguments)]
pub(super) fn predict(
    p: &[[u8; 4]],
    w: usize,
    bits: u32,
    x: usize,
    y: usize,
    bw: usize,
    bh: usize,
    mode: IntraMode,
    out: &mut [[u32; 3]],
) {
    let mask = (1u32 << bits) - 1;
    let mid = 1u32 << (bits - 1);
    let has_left = x > 0;
    let has_top = y > 0;
    let mut top = [[mid; 3]; 16];
    let mut top_right = [[mid; 3]; 16];
    let mut left = [[mid; 3]; 16];
    let top_left = if has_left && has_top {
        sample_rgb(&p[(y - 1) * w + x - 1], bits, mask)
    } else {
        [mid; 3]
    };
    if has_top {
        let row = (y - 1) * w;
        let max_tr_x = if y.is_multiple_of(16) {
            w - 1
        } else {
            (((x / 16) + 1) * 16).min(w) - 1
        };
        for i in 0..bw {
            top[i] = sample_rgb(&p[row + x + i], bits, mask);
        }
        for i in 0..bw {
            top_right[i] = sample_rgb(&p[row + (x + bw + i).min(max_tr_x)], bits, mask);
        }
    }
    if has_left {
        for j in 0..bh {
            left[j] = sample_rgb(&p[(y + j) * w + x - 1], bits, mask);
        }
    }
    match mode {
        IntraMode::Dc => {
            let dc = if !has_left && !has_top {
                [mid; 3]
            } else {
                let mut sum = [0u32; 3];
                let mut count = 0u32;
                if has_top {
                    for v in &top[..bw] {
                        for c in 0..3 {
                            sum[c] += v[c];
                        }
                    }
                    count += bw as u32;
                }
                if has_left {
                    for v in &left[..bh] {
                        for c in 0..3 {
                            sum[c] += v[c];
                        }
                    }
                    count += bh as u32;
                }
                sum.map(|v| (v + count / 2) / count)
            };
            out[..bw * bh].fill(dc);
        }
        IntraMode::Planar => {
            if !has_left && !has_top {
                out[..bw * bh].fill([mid; 3]);
            } else if !has_left {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].copy_from_slice(&top[..bw]);
                }
            } else if !has_top {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].fill(left[j]);
                }
            } else {
                let tr = top_right[0];
                let bl = left[bh - 1];
                let den = (2 * bw * bh) as u32;
                let half = (bw * bh) as u32;
                for j in 0..bh {
                    for i in 0..bw {
                        let dst = &mut out[j * bw + i];
                        if bw == 16 && bh == 16 {
                            for c in 0..3 {
                                let h_val = (15 - i) as u32 * left[j][c] + (i + 1) as u32 * tr[c];
                                let v_val = (15 - j) as u32 * top[i][c] + (j + 1) as u32 * bl[c];
                                dst[c] = (h_val + v_val + 16) >> 5;
                            }
                        } else if bw == 8 && bh == 8 {
                            for c in 0..3 {
                                let h_val = (7 - i) as u32 * left[j][c] + (i + 1) as u32 * tr[c];
                                let v_val = (7 - j) as u32 * top[i][c] + (j + 1) as u32 * bl[c];
                                dst[c] = (h_val + v_val + 8) >> 4;
                            }
                        } else {
                            for c in 0..3 {
                                let h_val =
                                    (bw - 1 - i) as u32 * left[j][c] + (i + 1) as u32 * tr[c];
                                let v_val =
                                    (bh - 1 - j) as u32 * top[i][c] + (j + 1) as u32 * bl[c];
                                dst[c] = (h_val * bh as u32 + v_val * bw as u32 + half) / den;
                            }
                        }
                    }
                }
            }
        }
        IntraMode::Vertical => {
            if has_top {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].copy_from_slice(&top[..bw]);
                }
            } else if has_left {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].fill(left[j]);
                }
            } else {
                out[..bw * bh].fill([mid; 3]);
            }
        }
        IntraMode::Horizontal => {
            if has_left {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].fill(left[j]);
                }
            } else if has_top {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].copy_from_slice(&top[..bw]);
                }
            } else {
                out[..bw * bh].fill([mid; 3]);
            }
        }
        IntraMode::Paeth => {
            if has_left && has_top {
                for j in 0..bh {
                    for i in 0..bw {
                        let dst = &mut out[j * bw + i];
                        for c in 0..3 {
                            let l = left[j][c] as i32;
                            let t = top[i][c] as i32;
                            let tl = top_left[c] as i32;
                            dst[c] = (l + t - tl).clamp(l.min(t), l.max(t)) as u32;
                        }
                    }
                }
            } else if has_top {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].copy_from_slice(&top[..bw]);
                }
            } else if has_left {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].fill(left[j]);
                }
            } else {
                out[..bw * bh].fill([mid; 3]);
            }
        }
        IntraMode::DiagDr => {
            for j in 0..bh {
                for i in 0..bw {
                    let d = i as isize - j as isize;
                    out[j * bw + i] = if d == 0 {
                        if has_left && has_top {
                            top_left
                        } else if has_top {
                            top[0]
                        } else if has_left {
                            left[0]
                        } else {
                            [mid; 3]
                        }
                    } else if d > 0 {
                        if has_top {
                            top[(d - 1) as usize]
                        } else if has_left {
                            left[0]
                        } else {
                            [mid; 3]
                        }
                    } else if has_left {
                        left[(-d - 1) as usize]
                    } else if has_top {
                        top[0]
                    } else {
                        [mid; 3]
                    };
                }
            }
        }
        IntraMode::DiagDl => {
            if has_top {
                for j in 0..bh {
                    for i in 0..bw {
                        let k = i + j + 1;
                        out[j * bw + i] = if k < bw {
                            top[k]
                        } else {
                            top_right[(k - bw).min(bw - 1)]
                        };
                    }
                }
            } else if has_left {
                for j in 0..bh {
                    out[j * bw..(j + 1) * bw].fill(left[j]);
                }
            } else {
                out[..bw * bh].fill([mid; 3]);
            }
        }
    }
}

/// Verify an intra block copy offset lies entirely inside the causal, finalized
/// region of the canvas and inside image bounds.
#[allow(clippy::too_many_arguments)]
pub(super) fn valid_ibc(
    mx: usize,
    mby: usize,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    w: usize,
    h: usize,
    dx: i32,
    dy: i32,
) -> io::Result<(usize, usize)> {
    let sx = bx as i32 + dx;
    let sy = by as i32 + dy;
    if sx < 0 || sy < 0 {
        return Err(invalid("intra block copy outside picture"));
    }
    let (sx, sy) = (sx as usize, sy as usize);
    if sx + bw > w || sy + bh > h {
        return Err(invalid("intra block copy outside picture"));
    }
    let causal = sy + bh <= mby
        || (sy >= mby && sy + bh <= mby + 16 && sx + bw <= mx)
        || (sx >= mx
            && sx + bw <= mx + 16
            && sy >= mby
            && (sy + bh <= by || (sy == by && sx + bw <= bx)));
    if !causal {
        return Err(invalid("non-causal intra block copy"));
    }
    Ok((sx, sy))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn copy_ibc(
    p: &mut [[u8; 4]],
    info: ClipInfo,
    sx: usize,
    sy: usize,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
) {
    let w = info.width as usize;
    if info.color == Color::Srgb8 {
        for j in 0..bh {
            let src_row = (sy + j) * w + sx;
            let dst_row = (by + j) * w + bx;
            for i in 0..bw {
                let s = p[src_row + i];
                p[dst_row + i][0] = s[0];
                p[dst_row + i][1] = s[1];
                p[dst_row + i][2] = s[2];
            }
        }
    } else {
        for j in 0..bh {
            let src_row = (sy + j) * w + sx;
            let dst_row = (by + j) * w + bx;
            for i in 0..bw {
                let s = u32::from_le_bytes(p[src_row + i]) & 0x3fff_ffff;
                let d = u32::from_le_bytes(p[dst_row + i]) & 0xc000_0000;
                p[dst_row + i] = (s | d).to_le_bytes();
            }
        }
    }
}
