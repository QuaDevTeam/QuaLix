//! Block motion compensation with macroblock median predictors, optional 8×8
//! splits, adaptive vector precision, and single-surface stripe protection.
use super::super::{put_rgb, rgb};
use super::coder::{
    CTX_MV_DX, CTX_MV_DY, CTX_MV_KEEP, CTX_MV_SPLIT, CTX_MV_ZERO, CTX_MV8_KEEP, Reader,
};
use crate::{ClipInfo, Color, invalid};
use std::io;

pub(super) const SIDE: usize = 16;
pub(super) const RADIUS_X: usize = 96;
pub(super) const RADIUS_Y: usize = 48;
pub(super) const LIMIT_X: i32 = (RADIUS_X * 8) as i32;
pub(super) const LIMIT_Y: i32 = (RADIUS_Y * 8) as i32;
pub(super) type Vector = [i32; 2];

#[derive(Clone)]
pub(super) struct MotionBlock {
    pub mv: [Vector; 4], // 4 quadrants in 1/8-pixel units
    pub split: bool,
}

pub(super) fn stripe_bytes(w: usize, h: usize) -> usize {
    w * h.min(2 * RADIUS_Y + SIDE + 3) * 4
}

pub(crate) fn scratch_bytes(w: usize, h: usize) -> usize {
    stripe_bytes(w, h) + w.div_ceil(SIDE) * 8
}

// Four-tap cubic interpolation sampled at eighth-pixel phases, Q7. Each
// phase sums to 128, preserving a constant color exactly.
pub(super) const FILTER: [[i32; 4]; 8] = [
    [0, 128, 0, 0],
    [-6, 123, 12, -1],
    [-9, 111, 29, -3],
    [-9, 93, 50, -6],
    [-8, 72, 72, -8],
    [-6, 50, 93, -9],
    [-3, 29, 111, -9],
    [-1, 12, 123, -6],
];

struct Stripe<'a> {
    bytes: &'a mut [u8],
    w: usize,
    h: usize,
    rows: usize,
    saved: usize,
    dest_y0: usize,
    down_pad: usize,
}
impl<'a> Stripe<'a> {
    fn new(bytes: &'a mut [u8], w: usize, h: usize) -> Self {
        let rows = bytes.len() / (w * 4);
        Self {
            bytes,
            w,
            h,
            rows,
            saved: 0,
            dest_y0: 0,
            down_pad: RADIUS_Y + 2,
        }
    }
    fn new_band(
        bytes: &'a mut [u8],
        w: usize,
        h: usize,
        dest_y0: usize,
        start_saved: usize,
        down_pad: usize,
    ) -> Self {
        let rows = bytes.len() / (w * 4);
        Self {
            bytes,
            w,
            h,
            rows,
            saved: start_saved,
            dest_y0,
            down_pad,
        }
    }
    fn save(&mut self, y: usize, surface: &[[u8; 4]]) {
        let end = (y + SIDE + self.down_pad).min(self.h);
        for row in self.saved..end {
            let at = (row % self.rows) * self.w * 4;
            self.bytes[at..at + self.w * 4]
                .copy_from_slice(surface[row * self.w..(row + 1) * self.w].as_flattened());
        }
        self.saved = end;
    }
    #[allow(clippy::too_many_arguments)]
    fn save_band(
        &mut self,
        y: usize,
        band_y0: usize,
        band_y1: usize,
        top_y0: usize,
        top_halo: &[[u8; 4]],
        band_px: &[[u8; 4]],
        bot_halo: &[[u8; 4]],
    ) {
        let end = (y + SIDE + self.down_pad).min(self.h);
        for row in self.saved..end {
            let src = if row < band_y0 {
                let r = row - top_y0;
                &top_halo[r * self.w..(r + 1) * self.w]
            } else if row >= band_y1 {
                let r = row - band_y1;
                &bot_halo[r * self.w..(r + 1) * self.w]
            } else {
                let r = row - band_y0;
                &band_px[r * self.w..(r + 1) * self.w]
            };
            let at = (row % self.rows) * self.w * 4;
            self.bytes[at..at + self.w * 4].copy_from_slice(src.as_flattened());
        }
        self.saved = end;
    }
    #[inline(always)]
    fn row(&self, y: i32) -> &[[u8; 4]] {
        let row = y.clamp(0, self.h as i32 - 1) as usize % self.rows;
        self.row_at(row)
    }
    #[inline(always)]
    fn row_at(&self, slot: usize) -> &[[u8; 4]] {
        self.bytes[slot * self.w * 4..(slot + 1) * self.w * 4]
            .as_chunks::<4>()
            .0
    }
}

#[inline(always)]
fn copy_row<const W: usize>(src: &[[u8; 4]], dst_row: &mut [[u8; 4]]) {
    for (dst, p) in dst_row[..W].iter_mut().zip(&src[..W]) {
        *dst = [p[0], p[1], p[2], dst[3]];
    }
}

#[inline(always)]
fn h_interp_row<const W: usize>(src: &[[u8; 4]], dst_row: &mut [[u8; 4]], f: [i32; 4]) {
    crate::simd::h_interp_row::<W>(src, dst_row, f);
}

#[inline(always)]
fn v_interp_row<const W: usize>(
    r0: &[[u8; 4]],
    r1: &[[u8; 4]],
    r2: &[[u8; 4]],
    r3: &[[u8; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    crate::simd::v_interp_row::<W>(r0, r1, r2, r3, dst_row, f);
}

#[inline(always)]
fn hv_horiz<const W: usize>(src: &[[u8; 4]], out: &mut [[i32; 4]], f: [i32; 4]) {
    crate::simd::hv_horiz::<W>(src, out, f);
}

#[inline(always)]
fn hv_vert<const W: usize>(
    l0: &[[i32; 4]],
    l1: &[[i32; 4]],
    l2: &[[i32; 4]],
    l3: &[[i32; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    crate::simd::hv_vert::<W>(l0, l1, l2, l3, dst_row, f);
}

fn block_srgb8(
    s: &Stripe<'_>,
    dest: &mut [[u8; 4]],
    x: usize,
    y: usize,
    bw: usize,
    bh: usize,
    mv: Vector,
) {
    let [dx, dy] = mv.map(|v| v.div_euclid(8));
    let [fx, fy] = mv.map(|v| v.rem_euclid(8) as usize);
    let width = bw.min(s.w - x);
    let height = bh.min(s.h - y);
    let y_out = y - s.dest_y0;
    let sx = x as i32 + dx;
    let sy = y as i32 + dy;
    let next_slot = |slot: usize| {
        let n = slot + 1;
        if n == s.rows { 0 } else { n }
    };

    if fy == 0 && fx == 0 && sx >= 0 && sx + (width as i32) <= s.w as i32 {
        let sxu = sx as usize;
        if sy >= 0 && sy + (height as i32) <= s.h as i32 {
            let mut slot = (sy as usize) % s.rows;
            match width {
                16 => {
                    for j in 0..height {
                        let src = &s.row_at(slot)[sxu..sxu + 16];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 16];
                        copy_row::<16>(src, row);
                        slot = next_slot(slot);
                    }
                }
                8 => {
                    for j in 0..height {
                        let src = &s.row_at(slot)[sxu..sxu + 8];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 8];
                        copy_row::<8>(src, row);
                        slot = next_slot(slot);
                    }
                }
                _ => {
                    for j in 0..height {
                        let src = &s.row_at(slot)[sxu..sxu + width];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
                        for (dst, p) in row.iter_mut().zip(src) {
                            *dst = [p[0], p[1], p[2], dst[3]];
                        }
                        slot = next_slot(slot);
                    }
                }
            }
        } else {
            for j in 0..height {
                let src = &s.row(sy + j as i32)[sxu..sxu + width];
                let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
                for (dst, p) in row.iter_mut().zip(src) {
                    *dst = [p[0], p[1], p[2], dst[3]];
                }
            }
        }
        return;
    }

    let interior = sx >= 1 && sx + (width as i32) + 2 <= s.w as i32;
    let interior_y = sy >= 1 && sy + (height as i32) + 2 <= s.h as i32;
    if interior && interior_y {
        let sxu = sx as usize;
        if fy == 0 {
            let f = FILTER[fx];
            let mut slot = (sy as usize) % s.rows;
            match width {
                16 => {
                    for j in 0..height {
                        let src = &s.row_at(slot)[sxu - 1..sxu + 18];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 16];
                        h_interp_row::<16>(src, row, f);
                        slot = next_slot(slot);
                    }
                }
                8 => {
                    for j in 0..height {
                        let src = &s.row_at(slot)[sxu - 1..sxu + 10];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 8];
                        h_interp_row::<8>(src, row, f);
                        slot = next_slot(slot);
                    }
                }
                _ => {
                    for j in 0..height {
                        let src = &s.row_at(slot)[sxu - 1..sxu + width + 2];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
                        for (i, dst) in row.iter_mut().enumerate() {
                            let (p0, p1, p2, p3) = (src[i], src[i + 1], src[i + 2], src[i + 3]);
                            *dst = [
                                ((i32::from(p0[0]) * f[0]
                                    + i32::from(p1[0]) * f[1]
                                    + i32::from(p2[0]) * f[2]
                                    + i32::from(p3[0]) * f[3]
                                    + 64)
                                    >> 7)
                                    .clamp(0, 255) as u8,
                                ((i32::from(p0[1]) * f[0]
                                    + i32::from(p1[1]) * f[1]
                                    + i32::from(p2[1]) * f[2]
                                    + i32::from(p3[1]) * f[3]
                                    + 64)
                                    >> 7)
                                    .clamp(0, 255) as u8,
                                ((i32::from(p0[2]) * f[0]
                                    + i32::from(p1[2]) * f[1]
                                    + i32::from(p2[2]) * f[2]
                                    + i32::from(p3[2]) * f[3]
                                    + 64)
                                    >> 7)
                                    .clamp(0, 255) as u8,
                                dst[3],
                            ];
                        }
                        slot = next_slot(slot);
                    }
                }
            }
            return;
        }
        if fx == 0 {
            let f = FILTER[fy];
            let mut s0 = ((sy - 1) as usize) % s.rows;
            let mut s1 = next_slot(s0);
            let mut s2 = next_slot(s1);
            let mut s3 = next_slot(s2);
            match width {
                16 => {
                    for j in 0..height {
                        let r0 = &s.row_at(s0)[sxu..sxu + 16];
                        let r1 = &s.row_at(s1)[sxu..sxu + 16];
                        let r2 = &s.row_at(s2)[sxu..sxu + 16];
                        let r3 = &s.row_at(s3)[sxu..sxu + 16];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 16];
                        v_interp_row::<16>(r0, r1, r2, r3, row, f);
                        s0 = s1;
                        s1 = s2;
                        s2 = s3;
                        s3 = next_slot(s3);
                    }
                }
                8 => {
                    for j in 0..height {
                        let r0 = &s.row_at(s0)[sxu..sxu + 8];
                        let r1 = &s.row_at(s1)[sxu..sxu + 8];
                        let r2 = &s.row_at(s2)[sxu..sxu + 8];
                        let r3 = &s.row_at(s3)[sxu..sxu + 8];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 8];
                        v_interp_row::<8>(r0, r1, r2, r3, row, f);
                        s0 = s1;
                        s1 = s2;
                        s2 = s3;
                        s3 = next_slot(s3);
                    }
                }
                _ => {
                    for j in 0..height {
                        let r0 = &s.row_at(s0)[sxu..sxu + width];
                        let r1 = &s.row_at(s1)[sxu..sxu + width];
                        let r2 = &s.row_at(s2)[sxu..sxu + width];
                        let r3 = &s.row_at(s3)[sxu..sxu + width];
                        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
                        for i in 0..width {
                            let (p0, p1, p2, p3) = (r0[i], r1[i], r2[i], r3[i]);
                            row[i] = [
                                ((i32::from(p0[0]) * f[0]
                                    + i32::from(p1[0]) * f[1]
                                    + i32::from(p2[0]) * f[2]
                                    + i32::from(p3[0]) * f[3]
                                    + 64)
                                    >> 7)
                                    .clamp(0, 255) as u8,
                                ((i32::from(p0[1]) * f[0]
                                    + i32::from(p1[1]) * f[1]
                                    + i32::from(p2[1]) * f[2]
                                    + i32::from(p3[1]) * f[3]
                                    + 64)
                                    >> 7)
                                    .clamp(0, 255) as u8,
                                ((i32::from(p0[2]) * f[0]
                                    + i32::from(p1[2]) * f[1]
                                    + i32::from(p2[2]) * f[2]
                                    + i32::from(p3[2]) * f[3]
                                    + 64)
                                    >> 7)
                                    .clamp(0, 255) as u8,
                                row[i][3],
                            ];
                        }
                        s0 = s1;
                        s1 = s2;
                        s2 = s3;
                        s3 = next_slot(s3);
                    }
                }
            }
            return;
        }
        let fx_w = FILTER[fx];
        let fy_w = FILTER[fy];
        let mut lines = [[[0i32; 4]; SIDE]; 4];
        let mut slot = ((sy - 1) as usize) % s.rows;
        match width {
            16 => {
                for l in &mut lines[..3] {
                    hv_horiz::<16>(&s.row_at(slot)[sxu - 1..sxu + 18], l, fx_w);
                    slot = next_slot(slot);
                }
                for j in 0..height {
                    hv_horiz::<16>(
                        &s.row_at(slot)[sxu - 1..sxu + 18],
                        &mut lines[(j + 3) % 4],
                        fx_w,
                    );
                    slot = next_slot(slot);
                    let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 16];
                    hv_vert::<16>(
                        &lines[j % 4],
                        &lines[(j + 1) % 4],
                        &lines[(j + 2) % 4],
                        &lines[(j + 3) % 4],
                        row,
                        fy_w,
                    );
                }
            }
            8 => {
                for l in &mut lines[..3] {
                    hv_horiz::<8>(&s.row_at(slot)[sxu - 1..sxu + 10], l, fx_w);
                    slot = next_slot(slot);
                }
                for j in 0..height {
                    hv_horiz::<8>(
                        &s.row_at(slot)[sxu - 1..sxu + 10],
                        &mut lines[(j + 3) % 4],
                        fx_w,
                    );
                    slot = next_slot(slot);
                    let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + 8];
                    hv_vert::<8>(
                        &lines[j % 4],
                        &lines[(j + 1) % 4],
                        &lines[(j + 2) % 4],
                        &lines[(j + 3) % 4],
                        row,
                        fy_w,
                    );
                }
            }
            _ => {
                let horizontal = |slot: usize, out: &mut [[i32; 4]; SIDE]| {
                    let src = &s.row_at(slot)[sxu - 1..sxu + width + 2];
                    for (i, dst) in out[..width].iter_mut().enumerate() {
                        let (p0, p1, p2, p3) = (src[i], src[i + 1], src[i + 2], src[i + 3]);
                        *dst = [
                            i32::from(p0[0]) * fx_w[0]
                                + i32::from(p1[0]) * fx_w[1]
                                + i32::from(p2[0]) * fx_w[2]
                                + i32::from(p3[0]) * fx_w[3],
                            i32::from(p0[1]) * fx_w[0]
                                + i32::from(p1[1]) * fx_w[1]
                                + i32::from(p2[1]) * fx_w[2]
                                + i32::from(p3[1]) * fx_w[3],
                            i32::from(p0[2]) * fx_w[0]
                                + i32::from(p1[2]) * fx_w[1]
                                + i32::from(p2[2]) * fx_w[2]
                                + i32::from(p3[2]) * fx_w[3],
                            0,
                        ];
                    }
                };
                for l in &mut lines[..3] {
                    horizontal(slot, l);
                    slot = next_slot(slot);
                }
                for j in 0..height {
                    horizontal(slot, &mut lines[(j + 3) % 4]);
                    slot = next_slot(slot);
                    let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
                    let l0 = &lines[j % 4];
                    let l1 = &lines[(j + 1) % 4];
                    let l2 = &lines[(j + 2) % 4];
                    let l3 = &lines[(j + 3) % 4];
                    for (i, dst) in row.iter_mut().enumerate() {
                        *dst = [
                            ((l0[i][0] * fy_w[0]
                                + l1[i][0] * fy_w[1]
                                + l2[i][0] * fy_w[2]
                                + l3[i][0] * fy_w[3]
                                + 8192)
                                >> 14)
                                .clamp(0, 255) as u8,
                            ((l0[i][1] * fy_w[0]
                                + l1[i][1] * fy_w[1]
                                + l2[i][1] * fy_w[2]
                                + l3[i][1] * fy_w[3]
                                + 8192)
                                >> 14)
                                .clamp(0, 255) as u8,
                            ((l0[i][2] * fy_w[0]
                                + l1[i][2] * fy_w[1]
                                + l2[i][2] * fy_w[2]
                                + l3[i][2] * fy_w[3]
                                + 8192)
                                >> 14)
                                .clamp(0, 255) as u8,
                            dst[3],
                        ];
                    }
                }
            }
        }
        return;
    }

    let mut columns = [[0usize; 4]; SIDE];
    for (i, col) in columns[..width].iter_mut().enumerate() {
        for (k, c) in col.iter_mut().enumerate() {
            *c = (x as i32 + i as i32 + dx + k as i32 - 1).clamp(0, s.w as i32 - 1) as usize;
        }
    }
    if fy == 0 && fx == 0 {
        for j in 0..height {
            let r = s.row(sy + j as i32);
            let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
            for (dst, ix) in row.iter_mut().zip(&columns[..width]) {
                let p = r[ix[1]];
                *dst = [p[0], p[1], p[2], dst[3]];
            }
        }
        return;
    }
    let horizontal = |row: i32, out: &mut [[i32; 3]; SIDE]| {
        let r = s.row(row);
        if fx == 0 {
            for (dst, ix) in out[..width].iter_mut().zip(&columns[..width]) {
                let p = r[ix[1]];
                *dst = [
                    i32::from(p[0]) * 128,
                    i32::from(p[1]) * 128,
                    i32::from(p[2]) * 128,
                ];
            }
        } else {
            let f = FILTER[fx];
            for (dst, ix) in out[..width].iter_mut().zip(&columns[..width]) {
                let (p0, p1, p2, p3) = (r[ix[0]], r[ix[1]], r[ix[2]], r[ix[3]]);
                *dst = [0, 1, 2].map(|c| {
                    i32::from(p0[c]) * f[0]
                        + i32::from(p1[c]) * f[1]
                        + i32::from(p2[c]) * f[2]
                        + i32::from(p3[c]) * f[3]
                });
            }
        }
    };
    let mut lines = [[[0i32; 3]; SIDE]; 4];
    if fy == 0 {
        for j in 0..height {
            horizontal(sy + j as i32, &mut lines[0]);
            let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
            for (dst, v) in row.iter_mut().zip(&lines[0][..width]) {
                *dst = [
                    ((v[0] + 64) >> 7).clamp(0, 255) as u8,
                    ((v[1] + 64) >> 7).clamp(0, 255) as u8,
                    ((v[2] + 64) >> 7).clamp(0, 255) as u8,
                    dst[3],
                ];
            }
        }
        return;
    }
    for (k, l) in lines[..3].iter_mut().enumerate() {
        horizontal(sy + k as i32 - 1, l);
    }
    let f = FILTER[fy];
    for j in 0..height {
        horizontal(sy + j as i32 + 2, &mut lines[(j + 3) % 4]);
        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
        let l0 = &lines[j % 4];
        let l1 = &lines[(j + 1) % 4];
        let l2 = &lines[(j + 2) % 4];
        let l3 = &lines[(j + 3) % 4];
        for (i, dst) in row.iter_mut().enumerate() {
            *dst = [
                ((l0[i][0] * f[0] + l1[i][0] * f[1] + l2[i][0] * f[2] + l3[i][0] * f[3] + 8192)
                    >> 14)
                    .clamp(0, 255) as u8,
                ((l0[i][1] * f[0] + l1[i][1] * f[1] + l2[i][1] * f[2] + l3[i][1] * f[3] + 8192)
                    >> 14)
                    .clamp(0, 255) as u8,
                ((l0[i][2] * f[0] + l1[i][2] * f[1] + l2[i][2] * f[2] + l3[i][2] * f[3] + 8192)
                    >> 14)
                    .clamp(0, 255) as u8,
                dst[3],
            ];
        }
    }
}

fn block_hdr(
    s: &Stripe<'_>,
    dest: &mut [[u8; 4]],
    x: usize,
    y: usize,
    bw: usize,
    bh: usize,
    mv: Vector,
) {
    let mask = 1023u32;
    let [dx, dy] = mv.map(|v| v.div_euclid(8));
    let [fx, fy] = mv.map(|v| v.rem_euclid(8) as usize);
    let width = bw.min(s.w - x);
    let height = bh.min(s.h - y);
    let mut columns = [[0usize; 4]; SIDE];
    for (i, col) in columns[..width].iter_mut().enumerate() {
        for (k, c) in col.iter_mut().enumerate() {
            *c = (x as i32 + i as i32 + dx + k as i32 - 1).clamp(0, s.w as i32 - 1) as usize;
        }
    }
    let horizontal = |row: i32, out: &mut [[i32; 3]; SIDE]| {
        let r = s.row(row);
        for (dst, ix) in out[..width].iter_mut().zip(&columns[..width]) {
            *dst = if fx == 0 {
                rgb(&r[ix[1]], 10, mask).map(|v| (v * 128) as i32)
            } else {
                let p = ix.map(|j| rgb(&r[j], 10, mask));
                let f = FILTER[fx];
                std::array::from_fn(|c| {
                    p[0][c] as i32 * f[0]
                        + p[1][c] as i32 * f[1]
                        + p[2][c] as i32 * f[2]
                        + p[3][c] as i32 * f[3]
                })
            };
        }
    };
    let mut lines = [[[0i32; 3]; SIDE]; 4];
    let sy = y as i32 + dy;
    let y_out = y - s.dest_y0;
    if fy != 0 {
        for (k, l) in lines[..3].iter_mut().enumerate() {
            horizontal(sy + k as i32 - 1, l);
        }
    }
    for j in 0..height {
        let row = &mut dest[(y_out + j) * s.w + x..(y_out + j) * s.w + x + width];
        if fy == 0 && fx == 0 {
            let r = s.row(sy + j as i32);
            for (dst, ix) in row.iter_mut().zip(&columns[..width]) {
                put_rgb(dst, 10, rgb(&r[ix[1]], 10, mask));
            }
        } else if fy == 0 {
            horizontal(sy + j as i32, &mut lines[0]);
            for (dst, v) in row.iter_mut().zip(&lines[0][..width]) {
                put_rgb(
                    dst,
                    10,
                    v.map(|a| ((a + 64) >> 7).clamp(0, mask as i32) as u32),
                );
            }
        } else {
            horizontal(sy + j as i32 + 2, &mut lines[(j + 3) % 4]);
            let f = FILTER[fy];
            for (i, dst) in row.iter_mut().enumerate() {
                put_rgb(
                    dst,
                    10,
                    std::array::from_fn(|c| {
                        let v = lines[j % 4][i][c] * f[0]
                            + lines[(j + 1) % 4][i][c] * f[1]
                            + lines[(j + 2) % 4][i][c] * f[2]
                            + lines[(j + 3) % 4][i][c] * f[3];
                        ((v + 8192) >> 14).clamp(0, mask as i32) as u32
                    }),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sample_nb_strip(
    s: &Stripe<'_>,
    info: ClipInfo,
    bx: usize,
    by: usize,
    pw: usize,
    ph: usize,
    mv: Vector,
    out: &mut [[u32; 3]],
) {
    let [dx, dy] = mv.map(|v| v.div_euclid(8));
    let [fx, fy] = mv.map(|v| v.rem_euclid(8) as usize);
    let (bits, mask) = super::super::layout(info.color);
    let srgb = info.color == Color::Srgb8;
    let load = |px: &[u8; 4]| -> [u32; 3] {
        if srgb {
            [u32::from(px[0]), u32::from(px[1]), u32::from(px[2])]
        } else {
            rgb(px, bits, mask)
        }
    };
    let mut columns = [[0usize; 4]; SIDE];
    for (i, col) in columns[..pw].iter_mut().enumerate() {
        for (k, c) in col.iter_mut().enumerate() {
            *c = (bx as i32 + i as i32 + dx + k as i32 - 1).clamp(0, s.w as i32 - 1) as usize;
        }
    }
    let sy = by as i32 + dy;
    if fx == 0 && fy == 0 {
        for j in 0..ph {
            let r = s.row(sy + j as i32);
            for (i, ix) in columns[..pw].iter().enumerate() {
                out[j * pw + i] = load(&r[ix[1]]);
            }
        }
        return;
    }
    if fy == 0 {
        let f = FILTER[fx];
        for j in 0..ph {
            let r = s.row(sy + j as i32);
            for (i, ix) in columns[..pw].iter().enumerate() {
                let p0 = load(&r[ix[0]]);
                let p1 = load(&r[ix[1]]);
                let p2 = load(&r[ix[2]]);
                let p3 = load(&r[ix[3]]);
                out[j * pw + i] = std::array::from_fn(|c| {
                    ((p0[c] as i32 * f[0]
                        + p1[c] as i32 * f[1]
                        + p2[c] as i32 * f[2]
                        + p3[c] as i32 * f[3]
                        + 64)
                        >> 7)
                        .clamp(0, mask as i32) as u32
                });
            }
        }
        return;
    }
    let mut hbuf = [[0i32; 3]; 19 * SIDE];
    for row_off in 0..ph + 3 {
        let r = s.row(sy + row_off as i32 - 1);
        for (i, ix) in columns[..pw].iter().enumerate() {
            hbuf[row_off * pw + i] = if fx == 0 {
                load(&r[ix[1]]).map(|v| (v * 128) as i32)
            } else {
                let f = FILTER[fx];
                let p = ix.map(|k| load(&r[k]));
                std::array::from_fn(|c| {
                    p[0][c] as i32 * f[0]
                        + p[1][c] as i32 * f[1]
                        + p[2][c] as i32 * f[2]
                        + p[3][c] as i32 * f[3]
                })
            };
        }
    }
    let fy_w = FILTER[fy];
    for j in 0..ph {
        for i in 0..pw {
            let l0 = hbuf[j * pw + i];
            let l1 = hbuf[(j + 1) * pw + i];
            let l2 = hbuf[(j + 2) * pw + i];
            let l3 = hbuf[(j + 3) * pw + i];
            out[j * pw + i] = std::array::from_fn(|c| {
                ((l0[c] * fy_w[0]
                    + l1[c] * fy_w[1]
                    + l2[c] * fy_w[2]
                    + l3[c] * fy_w[3]
                    + 8192)
                    >> 14)
                    .clamp(0, mask as i32) as u32
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_left_edge(
    s: &Stripe<'_>,
    p: &mut [[u8; 4]],
    info: ClipInfo,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    cur_mv: Vector,
    left_mv: Vector,
) {
    if bx == 0 || bw < 2 || bh == 0 || cur_mv == left_mv {
        return;
    }
    let mut nb = [[0u32; 3]; 32];
    sample_nb_strip(s, info, bx, by, 2, bh, left_mv, &mut nb);
    let w = info.width as usize;
    let srgb = info.color == Color::Srgb8;
    let by_out = by - s.dest_y0;
    let cols = if bw >= 4 { 2 } else { 1 };
    for j in 0..bh {
        for i in 0..cols {
            let w_cur = if i == 0 { 5i32 } else { 7 };
            let w_nb = 8 - w_cur;
            let dst = &mut p[(by_out + j) * w + bx + i];
            let n = nb[j * 2 + i];
            if srgb {
                for ch in 0..3 {
                    let v = (w_cur * i32::from(dst[ch]) + w_nb * n[ch] as i32 + 4) >> 3;
                    dst[ch] = v as u8;
                }
            } else {
                let cur = rgb(dst, 10, 1023);
                put_rgb(
                    dst,
                    10,
                    std::array::from_fn(|c| {
                        ((w_cur * cur[c] as i32 + w_nb * n[c] as i32 + 4) >> 3) as u32
                    }),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blend_top_edge(
    s: &Stripe<'_>,
    p: &mut [[u8; 4]],
    info: ClipInfo,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
    cur_mv: Vector,
    top_mv: Vector,
) {
    if by == 0 || bh < 2 || bw == 0 || cur_mv == top_mv {
        return;
    }
    let mut nb = [[0u32; 3]; 32];
    sample_nb_strip(s, info, bx, by, bw, 2, top_mv, &mut nb);
    let w = info.width as usize;
    let srgb = info.color == Color::Srgb8;
    let by_out = by - s.dest_y0;
    let rows = if bh >= 4 { 2 } else { 1 };
    for j in 0..rows {
        let w_cur = if j == 0 { 5i32 } else { 7 };
        let w_nb = 8 - w_cur;
        for i in 0..bw {
            let dst = &mut p[(by_out + j) * w + bx + i];
            let n = nb[j * bw + i];
            if srgb {
                for ch in 0..3 {
                    let v = (w_cur * i32::from(dst[ch]) + w_nb * n[ch] as i32 + 4) >> 3;
                    dst[ch] = v as u8;
                }
            } else {
                let cur = rgb(dst, 10, 1023);
                put_rgb(
                    dst,
                    10,
                    std::array::from_fn(|c| {
                        ((w_cur * cur[c] as i32 + w_nb * n[c] as i32 + 4) >> 3) as u32
                    }),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn reconstruct_mb(
    s: &Stripe<'_>,
    p: &mut [[u8; 4]],
    info: ClipInfo,
    x: usize,
    y: usize,
    obmc_on: bool,
    split: bool,
    q_mvs: [Vector; 4],
    left_sub: [Vector; 2],
    top_sub: [Vector; 2],
) -> ([Vector; 2], [Vector; 2]) {
    let (w, h) = (info.width as usize, info.height as usize);
    let mw = SIDE.min(w - x);
    let mh = SIDE.min(h - y);
    if !split {
        let mv = q_mvs[0];
        block(s, p, info, x, y, mw, mh, mv);
        if obmc_on {
            if x > 0 && mw >= 2 {
                let h0 = 8.min(mh);
                blend_left_edge(s, p, info, x, y, mw, h0, mv, left_sub[0]);
                if mh > 8 {
                    blend_left_edge(s, p, info, x, y + 8, mw, mh - 8, mv, left_sub[1]);
                }
            }
            if y > 0 && mh >= 2 {
                let w0 = 8.min(mw);
                blend_top_edge(s, p, info, x, y, w0, mh, mv, top_sub[0]);
                if mw > 8 {
                    blend_top_edge(s, p, info, x + 8, y, mw - 8, mh, mv, top_sub[1]);
                }
            }
        }
        ([mv, mv], [mv, mv])
    } else {
        for (q, (qx, qy)) in [(0, 0), (8, 0), (0, 8), (8, 8)].into_iter().enumerate() {
            if x + qx >= w || y + qy >= h {
                continue;
            }
            let bx = x + qx;
            let by = y + qy;
            let bw = 8.min(w - bx);
            let bh = 8.min(h - by);
            let mv = q_mvs[q];
            block(s, p, info, bx, by, bw, bh, mv);
            if obmc_on {
                if bx > 0 {
                    let l_mv = if qx == 0 { left_sub[qy / 8] } else { q_mvs[q - 1] };
                    blend_left_edge(s, p, info, bx, by, bw, bh, mv, l_mv);
                }
                if by > 0 {
                    let t_mv = if qy == 0 { top_sub[qx / 8] } else { q_mvs[q - 2] };
                    blend_top_edge(s, p, info, bx, by, bw, bh, mv, t_mv);
                }
            }
        }
        ([q_mvs[1], q_mvs[3]], [q_mvs[2], q_mvs[3]])
    }
}

#[inline(always)]
fn read_above_pair(slot: &[u8; 8]) -> [Vector; 2] {
    [
        [
            i32::from(i16::from_le_bytes(slot[0..2].try_into().unwrap())),
            i32::from(i16::from_le_bytes(slot[2..4].try_into().unwrap())),
        ],
        [
            i32::from(i16::from_le_bytes(slot[4..6].try_into().unwrap())),
            i32::from(i16::from_le_bytes(slot[6..8].try_into().unwrap())),
        ],
    ]
}

#[inline(always)]
fn write_above_pair(slot: &mut [u8; 8], pair: [Vector; 2]) {
    slot[0..2].copy_from_slice(&(pair[0][0] as i16).to_le_bytes());
    slot[2..4].copy_from_slice(&(pair[0][1] as i16).to_le_bytes());
    slot[4..6].copy_from_slice(&(pair[1][0] as i16).to_le_bytes());
    slot[6..8].copy_from_slice(&(pair[1][1] as i16).to_le_bytes());
}

#[allow(clippy::too_many_arguments)]
fn block(
    s: &Stripe<'_>,
    dest: &mut [[u8; 4]],
    info: ClipInfo,
    x: usize,
    y: usize,
    bw: usize,
    bh: usize,
    mv: Vector,
) {
    if mv != [0, 0] {
        if info.color == Color::Srgb8 {
            block_srgb8(s, dest, x, y, bw, bh, mv);
        } else {
            block_hdr(s, dest, x, y, bw, bh, mv);
        }
    }
}

#[inline]
pub(super) fn median_pred(left: Vector, top: Vector, top_right: Vector, mbx: usize, mby: usize) -> Vector {
    if mby == 0 {
        left
    } else if mbx == 0 {
        top
    } else {
        [0, 1].map(|c| {
            let (a, b, d) = (left[c], top[c], top_right[c]);
            a + b + d - a.min(b).min(d) - a.max(b).max(d)
        })
    }
}

fn bot_sub_of(mb: &MotionBlock) -> [Vector; 2] {
    if mb.split {
        [mb.mv[2], mb.mv[3]]
    } else {
        [mb.mv[0], mb.mv[0]]
    }
}

pub(super) fn read(
    r: &mut Reader<'_>,
    info: ClipInfo,
    p: &mut [[u8; 4]],
    scratch: &mut Vec<u8>,
) -> io::Result<()> {
    let prec = (u8::from(r.raw()) << 1) | u8::from(r.raw());
    let obmc_on = r.raw();
    let lim_x = LIMIT_X >> prec;
    let lim_y = LIMIT_Y >> prec;
    let (w, h) = (info.width as usize, info.height as usize);
    let mb_cols = w.div_ceil(SIDE);
    let mb_rows = h.div_ceil(SIDE);

    if w * h >= 500_000 && crate::parallel::num_threads() > 1 && mb_rows >= 8 {
        let mut blocks = Vec::with_capacity(mb_cols * mb_rows);
        let mut above = vec![[0i32; 2]; mb_cols];
        let mut top_left = [0i32; 2];
        let mut min_dy = 0i32;
        let mut max_dy = 0i32;
        for (mby, y) in (0..h).step_by(SIDE).enumerate() {
            let mut left = [0i32; 2];
            for (mbx, x) in (0..w).step_by(SIDE).enumerate() {
                let top = above[mbx];
                let top_right = if mby > 0 && mbx + 1 < mb_cols {
                    above[mbx + 1]
                } else if mby > 0 && mbx > 0 {
                    top_left
                } else {
                    [0, 0]
                };
                let mvp = median_pred(left, top, top_right, mbx, mby);
                let ctx_keep = if left == top {
                    usize::from(left != [0, 0])
                } else {
                    2
                };
                let (mb_mv, split, q_mvs) = if !r.bit(CTX_MV_KEEP + ctx_keep) {
                    let full_mv = [mvp[0] << prec, mvp[1] << prec];
                    (mvp, false, [full_mv; 4])
                } else if mvp != [0, 0]
                    && r.bit(CTX_MV_ZERO + usize::from(left != [0, 0] && top != [0, 0]))
                {
                    ([0, 0], false, [[0, 0]; 4])
                } else {
                    let can_split = w - x > 8 && h - y > 8;
                    let split = can_split && r.bit(CTX_MV_SPLIT + usize::from(left != top));
                    if !split {
                        let dx = r.signed(CTX_MV_DX, (2 * lim_x) as u32)?;
                        let dy = r.signed(CTX_MV_DY, (2 * lim_y) as u32)?;
                        let mv = [mvp[0] + dx, mvp[1] + dy];
                        if mv[0].abs() > lim_x || mv[1].abs() > lim_y {
                            return Err(invalid("motion vector outside window"));
                        }
                        let full_mv = [mv[0] << prec, mv[1] << prec];
                        (mv, false, [full_mv; 4])
                    } else {
                        let mut prev_q = mvp;
                        let mut q_mvs = [[0i32; 2]; 4];
                        for (q, (qx, qy)) in [(0, 0), (8, 0), (0, 8), (8, 8)].into_iter().enumerate()
                        {
                            if x + qx >= w || y + qy >= h {
                                continue;
                            }
                            if r.bit(CTX_MV8_KEEP + usize::from(q == 0)) {
                                let dx = r.signed(CTX_MV_DX, (2 * lim_x) as u32)?;
                                let dy = r.signed(CTX_MV_DY, (2 * lim_y) as u32)?;
                                prev_q = [prev_q[0] + dx, prev_q[1] + dy];
                                if prev_q[0].abs() > lim_x || prev_q[1].abs() > lim_y {
                                    return Err(invalid("sub-block motion vector outside window"));
                                }
                            }
                            q_mvs[q] = [prev_q[0] << prec, prev_q[1] << prec];
                        }
                        (prev_q, true, q_mvs)
                    }
                };
                if split {
                    for mv in q_mvs {
                        let dy = mv[1].div_euclid(8);
                        min_dy = min_dy.min(dy);
                        max_dy = max_dy.max(dy);
                    }
                } else {
                    let dy = q_mvs[0][1].div_euclid(8);
                    min_dy = min_dy.min(dy);
                    max_dy = max_dy.max(dy);
                }
                top_left = top;
                above[mbx] = mb_mv;
                left = mb_mv;
                blocks.push(MotionBlock { mv: q_mvs, split });
            }
        }

        let up_pad = (1 - min_dy).max(1) as usize;
        let down_pad = (max_dy + 2).max(2) as usize;
        let ring_rows = (up_pad + SIDE + down_pad + 1).min(h);
        let bands = crate::parallel::num_threads().min(12).min(mb_rows / 4).max(1);

        struct HaloBand {
            mb_y0: usize,
            mb_y1: usize,
            y0: usize,
            y1: usize,
            top_y0: usize,
            top_halo: Vec<[u8; 4]>,
            bot_halo: Vec<[u8; 4]>,
        }
        let mut halos = Vec::with_capacity(bands);
        for t in 0..bands {
            let mb_y0 = t * mb_rows / bands;
            let mb_y1 = (t + 1) * mb_rows / bands;
            let y0 = mb_y0 * SIDE;
            let y1 = (mb_y1 * SIDE).min(h);
            let top_y0 = y0.saturating_sub(up_pad);
            let bot_end = (y1 + down_pad).min(h);
            halos.push(HaloBand {
                mb_y0,
                mb_y1,
                y0,
                y1,
                top_y0,
                top_halo: p[top_y0 * w..y0 * w].to_vec(),
                bot_halo: p[y1 * w..bot_end * w].to_vec(),
            });
        }
        struct WarpJob<'a> {
            halo: HaloBand,
            pixels: &'a mut [[u8; 4]],
        }
        let mut jobs = Vec::with_capacity(bands);
        let mut rem = &mut p[..];
        for halo in halos {
            let (slice, rest) = rem.split_at_mut((halo.y1 - halo.y0) * w);
            rem = rest;
            jobs.push(WarpJob { halo, pixels: slice });
        }
        let blocks_ref = &blocks;
        crate::parallel::for_each_mut(&mut jobs, |_, job| {
            let mut ring_buf = vec![0u8; ring_rows * w * 4];
            let mut stripe = Stripe::new_band(
                &mut ring_buf,
                w,
                h,
                job.halo.y0,
                job.halo.top_y0,
                down_pad,
            );
            let mut above_sub: Vec<[Vector; 2]> = if job.halo.mb_y0 > 0 {
                let prev_row = (job.halo.mb_y0 - 1) * mb_cols;
                (0..mb_cols)
                    .map(|mbx| bot_sub_of(&blocks_ref[prev_row + mbx]))
                    .collect()
            } else {
                vec![[[0, 0]; 2]; mb_cols]
            };
            for mby in job.halo.mb_y0..job.halo.mb_y1 {
                let y = mby * SIDE;
                stripe.save_band(
                    y,
                    job.halo.y0,
                    job.halo.y1,
                    job.halo.top_y0,
                    &job.halo.top_halo,
                    job.pixels,
                    &job.halo.bot_halo,
                );
                let mut left_sub = [[0i32; 2]; 2];
                for (mbx, x) in (0..w).step_by(SIDE).enumerate() {
                    let mb = &blocks_ref[mby * mb_cols + mbx];
                    let (new_left_sub, new_bot_sub) = reconstruct_mb(
                        &stripe,
                        job.pixels,
                        info,
                        x,
                        y,
                        obmc_on,
                        mb.split,
                        mb.mv,
                        left_sub,
                        above_sub[mbx],
                    );
                    above_sub[mbx] = new_bot_sub;
                    left_sub = new_left_sub;
                }
            }
        });
        return Ok(());
    }

    let sbytes = stripe_bytes(w, h);
    let need = sbytes + mb_cols * 8;
    if scratch.len() < need {
        scratch
            .try_reserve_exact(need - scratch.len())
            .map_err(io::Error::other)?;
        scratch.resize(need, 0);
    }
    let (stripe_mem, above_mem) = scratch[..need].split_at_mut(sbytes);
    above_mem.fill(0);
    let mut stripe = Stripe::new(stripe_mem, w, h);
    let above = above_mem.as_chunks_mut::<8>().0;
    let mut top_left = [0i32; 2];
    for (mby, y) in (0..h).step_by(SIDE).enumerate() {
        stripe.save(y, p);
        let mut left = [0i32; 2];
        let mut left_sub = [[0i32; 2]; 2];
        for (mbx, x) in (0..w).step_by(SIDE).enumerate() {
            let top_pair = read_above_pair(&above[mbx]);
            let top = [top_pair[1][0] >> prec, top_pair[1][1] >> prec];
            let top_right = if mby > 0 && mbx + 1 < mb_cols {
                let tr_pair = read_above_pair(&above[mbx + 1]);
                [tr_pair[1][0] >> prec, tr_pair[1][1] >> prec]
            } else if mby > 0 && mbx > 0 {
                top_left
            } else {
                [0, 0]
            };
            let mvp = median_pred(left, top, top_right, mbx, mby);
            let ctx_keep = if left == top {
                usize::from(left != [0, 0])
            } else {
                2
            };
            let (mb_mv, split, q_mvs) = if !r.bit(CTX_MV_KEEP + ctx_keep) {
                let full_mv = [mvp[0] << prec, mvp[1] << prec];
                (mvp, false, [full_mv; 4])
            } else if mvp != [0, 0]
                && r.bit(CTX_MV_ZERO + usize::from(left != [0, 0] && top != [0, 0]))
            {
                ([0, 0], false, [[0, 0]; 4])
            } else {
                let can_split = w - x > 8 && h - y > 8;
                let split = can_split && r.bit(CTX_MV_SPLIT + usize::from(left != top));
                if !split {
                    let dx = r.signed(CTX_MV_DX, (2 * lim_x) as u32)?;
                    let dy = r.signed(CTX_MV_DY, (2 * lim_y) as u32)?;
                    let mv = [mvp[0] + dx, mvp[1] + dy];
                    if mv[0].abs() > lim_x || mv[1].abs() > lim_y {
                        return Err(invalid("motion vector outside window"));
                    }
                    let full_mv = [mv[0] << prec, mv[1] << prec];
                    (mv, false, [full_mv; 4])
                } else {
                    let mut prev_q = mvp;
                    let mut q_mvs = [[0i32; 2]; 4];
                    for (q, (qx, qy)) in [(0, 0), (8, 0), (0, 8), (8, 8)].into_iter().enumerate() {
                        if x + qx >= w || y + qy >= h {
                            continue;
                        }
                        if r.bit(CTX_MV8_KEEP + usize::from(q == 0)) {
                            let dx = r.signed(CTX_MV_DX, (2 * lim_x) as u32)?;
                            let dy = r.signed(CTX_MV_DY, (2 * lim_y) as u32)?;
                            prev_q = [prev_q[0] + dx, prev_q[1] + dy];
                            if prev_q[0].abs() > lim_x || prev_q[1].abs() > lim_y {
                                return Err(invalid("sub-block motion vector outside window"));
                            }
                        }
                        q_mvs[q] = [prev_q[0] << prec, prev_q[1] << prec];
                    }
                    (prev_q, true, q_mvs)
                }
            };
            let (new_left_sub, new_bot_sub) = reconstruct_mb(
                &stripe, p, info, x, y, obmc_on, split, q_mvs, left_sub, top_pair,
            );
            top_left = top;
            write_above_pair(&mut above[mbx], new_bot_sub);
            left = mb_mv;
            left_sub = new_left_sub;
        }
    }
    Ok(())
}

#[cfg(feature = "encode")]
pub(super) fn apply(
    info: ClipInfo,
    old: &[u8],
    blocks: &[MotionBlock],
    obmc_on: bool,
) -> io::Result<Vec<u8>> {
    let mut p = old.to_vec();
    let (w, h) = (info.width as usize, info.height as usize);
    let cols = w.div_ceil(SIDE);
    let mb_rows = h.div_ceil(SIDE);
    if w * h >= 500_000 && crate::parallel::num_threads() > 1 && mb_rows >= 8 {
        let mut min_dy = 0i32;
        let mut max_dy = 0i32;
        for mb in blocks {
            if mb.split {
                for mv in mb.mv {
                    let dy = mv[1].div_euclid(8);
                    min_dy = min_dy.min(dy);
                    max_dy = max_dy.max(dy);
                }
            } else {
                let dy = mb.mv[0][1].div_euclid(8);
                min_dy = min_dy.min(dy);
                max_dy = max_dy.max(dy);
            }
        }
        let up_pad = (1 - min_dy).max(1) as usize;
        let down_pad = (max_dy + 2).max(2) as usize;
        let ring_rows = (up_pad + SIDE + down_pad + 1).min(h);
        let bands = crate::parallel::num_threads().min(12).min(mb_rows / 4).max(1);
        let old_px = old.as_chunks::<4>().0;
        let mut jobs: Vec<(usize, usize, usize, &mut [[u8; 4]])> = Vec::with_capacity(bands);
        let mut rem = p.as_chunks_mut::<4>().0;
        for t in 0..bands {
            let mb_y0 = t * mb_rows / bands;
            let mb_y1 = (t + 1) * mb_rows / bands;
            let y0 = mb_y0 * SIDE;
            let y1 = (mb_y1 * SIDE).min(h);
            let (slice, rest) = rem.split_at_mut((y1 - y0) * w);
            rem = rest;
            jobs.push((mb_y0, mb_y1, y0, slice));
        }
        crate::parallel::for_each_mut(&mut jobs, |_, (mb_y0, mb_y1, y0, out_band)| {
            let top_y0 = y0.saturating_sub(up_pad);
            let mut ring_buf = vec![0u8; ring_rows * w * 4];
            let mut stripe = Stripe::new_band(&mut ring_buf, w, h, *y0, top_y0, down_pad);
            let mut above_sub: Vec<[Vector; 2]> = if *mb_y0 > 0 {
                let prev_row = (*mb_y0 - 1) * cols;
                (0..cols)
                    .map(|mbx| bot_sub_of(&blocks[prev_row + mbx]))
                    .collect()
            } else {
                vec![[[0, 0]; 2]; cols]
            };
            for mby in *mb_y0..*mb_y1 {
                let y = mby * SIDE;
                stripe.save(y, old_px);
                let mut left_sub = [[0i32; 2]; 2];
                for (mbx, x) in (0..w).step_by(SIDE).enumerate() {
                    let mb = &blocks[mby * cols + mbx];
                    let (new_left_sub, new_bot_sub) = reconstruct_mb(
                        &stripe,
                        out_band,
                        info,
                        x,
                        y,
                        obmc_on,
                        mb.split,
                        mb.mv,
                        left_sub,
                        above_sub[mbx],
                    );
                    above_sub[mbx] = new_bot_sub;
                    left_sub = new_left_sub;
                }
            }
        });
        return Ok(p);
    }
    let sbytes = stripe_bytes(w, h);
    let mut scratch = vec![0u8; sbytes];
    let mut stripe = Stripe::new(&mut scratch, w, h);
    let pixels = p.as_chunks_mut::<4>().0;
    let mut above = vec![[[0i32; 2]; 2]; cols];
    for (mby, y) in (0..h).step_by(SIDE).enumerate() {
        stripe.save(y, pixels);
        let mut left_sub = [[0i32; 2]; 2];
        for (mbx, x) in (0..w).step_by(SIDE).enumerate() {
            let mb = &blocks[mby * cols + mbx];
            let (new_left_sub, new_bot_sub) = reconstruct_mb(
                &stripe,
                pixels,
                info,
                x,
                y,
                obmc_on,
                mb.split,
                mb.mv,
                left_sub,
                above[mbx],
            );
            above[mbx] = new_bot_sub;
            left_sub = new_left_sub;
        }
    }
    Ok(p)
}

#[cfg(feature = "encode")]
pub(super) fn write(
    w_out: &mut super::coder::Writer,
    info: ClipInfo,
    blocks: &[MotionBlock],
    prec: u8,
    obmc_on: bool,
) {
    w_out.raw(prec & 2 != 0);
    w_out.raw(prec & 1 != 0);
    w_out.raw(obmc_on);
    let (w, h) = (info.width as usize, info.height as usize);
    let mb_cols = w.div_ceil(SIDE);
    let mut above = vec![[0i32; 2]; mb_cols];
    let mut top_left = [0i32; 2];
    for (mby, row) in blocks.chunks(mb_cols).enumerate() {
        let y = mby * SIDE;
        let mut left = [0i32; 2];
        for (mbx, mb) in row.iter().enumerate() {
            let x = mbx * SIDE;
            let top = above[mbx];
            let top_right = if mby > 0 && mbx + 1 < mb_cols {
                above[mbx + 1]
            } else if mby > 0 && mbx > 0 {
                top_left
            } else {
                [0, 0]
            };
            let mvp = median_pred(left, top, top_right, mbx, mby);
            let ctx_keep = if left == top {
                usize::from(left != [0, 0])
            } else {
                2
            };
            let q_mv = |v: Vector| [v[0] >> prec, v[1] >> prec];
            let m0 = q_mv(mb.mv[0]);
            let rep_mv = if !mb.split && m0 == mvp {
                w_out.bit(CTX_MV_KEEP + ctx_keep, false);
                mvp
            } else if !mb.split && m0 == [0, 0] && mvp != [0, 0] {
                w_out.bit(CTX_MV_KEEP + ctx_keep, true);
                w_out.bit(CTX_MV_ZERO + usize::from(left != [0, 0] && top != [0, 0]), true);
                [0, 0]
            } else {
                w_out.bit(CTX_MV_KEEP + ctx_keep, true);
                if mvp != [0, 0] {
                    w_out.bit(
                        CTX_MV_ZERO + usize::from(left != [0, 0] && top != [0, 0]),
                        false,
                    );
                }
                let can_split = w - x > 8 && h - y > 8;
                if can_split {
                    w_out.bit(CTX_MV_SPLIT + usize::from(left != top), mb.split);
                }
                if !mb.split {
                    w_out.signed(CTX_MV_DX, m0[0] - mvp[0]);
                    w_out.signed(CTX_MV_DY, m0[1] - mvp[1]);
                    m0
                } else {
                    let mut prev_q = mvp;
                    for (q, (qx, qy)) in [(0, 0), (8, 0), (0, 8), (8, 8)].into_iter().enumerate() {
                        if x + qx >= w || y + qy >= h {
                            continue;
                        }
                        let mq = q_mv(mb.mv[q]);
                        let diff = mq != prev_q;
                        w_out.bit(CTX_MV8_KEEP + usize::from(q == 0), diff);
                        if diff {
                            w_out.signed(CTX_MV_DX, mq[0] - prev_q[0]);
                            w_out.signed(CTX_MV_DY, mq[1] - prev_q[1]);
                            prev_q = mq;
                        }
                    }
                    prev_q
                }
            };
            top_left = top;
            above[mbx] = rep_mv;
            left = rep_mv;
        }
    }
}

#[cfg(all(test, feature = "encode"))]
mod tests {
    use super::*;
    use crate::Color;
    #[test]
    fn in_place_warp_matches_immutable_reference_across_stripes_and_edges() {
        let (w, h) = (37usize, 131usize);
        for color in [Color::Srgb8, Color::Pq10, Color::Hlg10] {
            let info = ClipInfo {
                width: w as u32,
                height: h as u32,
                fps_num: 24,
                fps_den: 1,
                frames: 2,
                key_interval: 2,
                color,
                drop_bits: 0,
            };
            let (bits, max) = super::super::super::layout(color);
            let mut seed = 17u32;
            let source: Vec<[u8; 4]> = (0..w * h)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    seed.to_le_bytes()
                })
                .collect();
            let phases = [
                [0, 0],
                [-768, 384],
                [768, -384],
                [-187, -95],
                [15, 105],
                [0, 3],
                [7, 0],
                [77, -9],
            ];
            let cols = w.div_ceil(SIDE);
            let blocks: Vec<MotionBlock> = (0..cols * h.div_ceil(SIDE))
                .map(|i| {
                    let split = i % 3 == 0 && (i % cols) * 16 + 8 < w && (i / cols) * 16 + 8 < h;
                    MotionBlock {
                        mv: if split {
                            [
                                phases[i % 8],
                                phases[(i + 1) % 8],
                                phases[(i + 2) % 8],
                                phases[(i + 3) % 8],
                            ]
                        } else {
                            [phases[i % 8]; 4]
                        },
                        split,
                    }
                })
                .collect();
            let sample_ref = |x: usize, y: usize, mv: Vector| -> [u32; 3] {
                let [dx, dy] = mv;
                let mut sum = [0; 3];
                for j in 0..4i32 {
                    for i in 0..4i32 {
                        let xx =
                            (x as i32 + dx.div_euclid(8) + i - 1).clamp(0, w as i32 - 1) as usize;
                        let yy =
                            (y as i32 + dy.div_euclid(8) + j - 1).clamp(0, h as i32 - 1) as usize;
                        let pixel = rgb(&source[yy * w + xx], bits, max);
                        for c in 0..3 {
                            sum[c] += pixel[c] as i32
                                * FILTER[dx.rem_euclid(8) as usize][i as usize]
                                * FILTER[dy.rem_euclid(8) as usize][j as usize];
                        }
                    }
                }
                sum.map(|v| ((v + 8192) >> 14).clamp(0, max as i32) as u32)
            };
            let result = apply(info, source.as_flattened(), &blocks, false).unwrap();
            for y in 0..h {
                for x in 0..w {
                    let mut expected = source[y * w + x];
                    let mb = &blocks[(y / SIDE) * cols + x / SIDE];
                    let q = usize::from(mb.split) * (((y % 16) / 8) * 2 + (x % 16) / 8);
                    put_rgb(&mut expected, bits, sample_ref(x, y, mb.mv[q]));
                    assert_eq!(result.as_chunks::<4>().0[y * w + x], expected);
                }
            }
            for obmc_on in [false, true] {
                let applied = apply(info, source.as_flattened(), &blocks, obmc_on).unwrap();
                let mut writer = super::super::coder::Writer::new();
                write(&mut writer, info, &blocks, 0, obmc_on);
                let encoded = writer.finish();
                let mut reader = Reader::new(&encoded).unwrap();
                let mut decoded = source.clone();
                let mut scratch = Vec::new();
                read(&mut reader, info, &mut decoded, &mut scratch).unwrap();
                reader.finish().unwrap();
                assert_eq!(decoded.as_flattened(), applied.as_slice());
            }
            // Verify causal 2-px OBMC weights against independent reference.
            let obmc_applied = apply(info, source.as_flattened(), &blocks, true).unwrap();
            let mut ref_obmc = result.as_chunks::<4>().0.to_vec();
            let blend_px = |dst: &mut [u8; 4], nb_rgb: [u32; 3], w_cur: u32| {
                let cur = rgb(dst, bits, max);
                let out = std::array::from_fn(|c| (w_cur * cur[c] + (8 - w_cur) * nb_rgb[c] + 4) >> 3);
                put_rgb(dst, bits, out);
            };
            for mby in 0..h.div_ceil(SIDE) {
                for mbx in 0..cols {
                    let mb = &blocks[mby * cols + mbx];
                    let get_mv = |mx: isize, my: isize, qx: usize, qy: usize| -> Vector {
                        let m = &blocks[(my as usize) * cols + (mx as usize)];
                        if m.split {
                            m.mv[(qy / 8) * 2 + (qx / 8)]
                        } else {
                            m.mv[0]
                        }
                    };
                    if !mb.split {
                        let (x, y) = (mbx * SIDE, mby * SIDE);
                        let (mw, mh) = (SIDE.min(w - x), SIDE.min(h - y));
                        let cur = mb.mv[0];
                        if x > 0 && mw >= 2 {
                            for seg in [(0usize, 8.min(mh), 0usize), (8, mh.saturating_sub(8), 8)] {
                                if seg.1 == 0 {
                                    continue;
                                }
                                let lmv = get_mv(mbx as isize - 1, mby as isize, 8, seg.2);
                                if lmv != cur {
                                    for j in 0..seg.1 {
                                        blend_px(&mut ref_obmc[(y + seg.0 + j) * w + x], sample_ref(x, y + seg.0 + j, lmv), 5);
                                        if mw >= 4 {
                                            blend_px(&mut ref_obmc[(y + seg.0 + j) * w + x + 1], sample_ref(x + 1, y + seg.0 + j, lmv), 7);
                                        }
                                    }
                                }
                            }
                        }
                        if y > 0 && mh >= 2 {
                            for seg in [(0usize, 8.min(mw), 0usize), (8, mw.saturating_sub(8), 8)] {
                                if seg.1 == 0 {
                                    continue;
                                }
                                let tmv = get_mv(mbx as isize, mby as isize - 1, seg.2, 8);
                                if tmv != cur {
                                    for i in 0..seg.1 {
                                        blend_px(&mut ref_obmc[y * w + x + seg.0 + i], sample_ref(x + seg.0 + i, y, tmv), 5);
                                        if mh >= 4 {
                                            blend_px(&mut ref_obmc[(y + 1) * w + x + seg.0 + i], sample_ref(x + seg.0 + i, y + 1, tmv), 7);
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        for (q, (qx, qy)) in [(0, 0), (8, 0), (0, 8), (8, 8)].into_iter().enumerate() {
                            let (bx, by) = (mbx * SIDE + qx, mby * SIDE + qy);
                            if bx >= w || by >= h {
                                continue;
                            }
                            let (bw, bh) = (8.min(w - bx), 8.min(h - by));
                            let cur = mb.mv[q];
                            if bx > 0 && bw >= 2 {
                                let lmv = if qx == 0 { get_mv(mbx as isize - 1, mby as isize, 8, qy) } else { mb.mv[q - 1] };
                                if lmv != cur {
                                    for j in 0..bh {
                                        blend_px(&mut ref_obmc[(by + j) * w + bx], sample_ref(bx, by + j, lmv), 5);
                                        if bw >= 4 {
                                            blend_px(&mut ref_obmc[(by + j) * w + bx + 1], sample_ref(bx + 1, by + j, lmv), 7);
                                        }
                                    }
                                }
                            }
                            if by > 0 && bh >= 2 {
                                let tmv = if qy == 0 { get_mv(mbx as isize, mby as isize - 1, qx, 8) } else { mb.mv[q - 2] };
                                if tmv != cur {
                                    for i in 0..bw {
                                        blend_px(&mut ref_obmc[by * w + bx + i], sample_ref(bx + i, by, tmv), 5);
                                        if bh >= 4 {
                                            blend_px(&mut ref_obmc[(by + 1) * w + bx + i], sample_ref(bx + i, by + 1, tmv), 7);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            assert_eq!(obmc_applied.as_chunks::<4>().0, ref_obmc.as_slice());
        }
    }
}
