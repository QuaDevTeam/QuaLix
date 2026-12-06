#![allow(unsafe_code, clippy::needless_range_loop)]

use super::scalar::{BASIS8, BASIS16};
use core::arch::wasm32::*;

#[inline(always)]
fn transpose4x4_arr(r: [v128; 4]) -> [v128; 4] {
    let t0 = i32x4_shuffle::<0, 4, 1, 5>(r[0], r[1]);
    let t1 = i32x4_shuffle::<2, 6, 3, 7>(r[0], r[1]);
    let t2 = i32x4_shuffle::<0, 4, 1, 5>(r[2], r[3]);
    let t3 = i32x4_shuffle::<2, 6, 3, 7>(r[2], r[3]);
    [
        i32x4_shuffle::<0, 1, 4, 5>(t0, t2),
        i32x4_shuffle::<2, 3, 6, 7>(t0, t2),
        i32x4_shuffle::<0, 1, 4, 5>(t1, t3),
        i32x4_shuffle::<2, 3, 6, 7>(t1, t3),
    ]
}

#[inline(always)]
fn transpose4x4(r0: &mut v128, r1: &mut v128, r2: &mut v128, r3: &mut v128) {
    let [o0, o1, o2, o3] = transpose4x4_arr([*r0, *r1, *r2, *r3]);
    *r0 = o0;
    *r1 = o1;
    *r2 = o2;
    *r3 = o3;
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) fn wiener_16bytes(
    b0: &[u8; 16],
    b1: &[u8; 16],
    bc: &[u8; 16],
    b3: &[u8; 16],
    b4: &[u8; 16],
    t0: i16,
    t1: i16,
    thresh: i16,
) -> [u8; 16] {
    unsafe {
        let v0 = v128_load(b0.as_ptr().cast());
        let v1 = v128_load(b1.as_ptr().cast());
        let vc = v128_load(bc.as_ptr().cast());
        let v3 = v128_load(b3.as_ptr().cast());
        let v4 = v128_load(b4.as_ptr().cast());
        let vt = i16x8_splat(thresh);
        let vt0 = i16x8_splat(t0);
        let vt1 = i16x8_splat(t1);
        let v64 = i16x8_splat(64);

        let clamp_d = |d: v128| -> v128 {
            let le = i16x8_le(i16x8_abs(d), vt);
            v128_and(d, le)
        };
        let half = |p0: v128, p1: v128, pc: v128, p3: v128, p4: v128| -> v128 {
            let d0 = clamp_d(i16x8_sub(p0, pc));
            let d4 = clamp_d(i16x8_sub(p4, pc));
            let d1 = clamp_d(i16x8_sub(p1, pc));
            let d3 = clamp_d(i16x8_sub(p3, pc));
            let s0 = i16x8_mul(i16x8_add(d0, d4), vt0);
            let s1 = i16x8_mul(i16x8_add(d1, d3), vt1);
            let acc = i16x8_shr(i16x8_add(i16x8_add(s0, s1), v64), 7);
            i16x8_add(pc, acc)
        };
        let lo = half(
            u16x8_extend_low_u8x16(v0),
            u16x8_extend_low_u8x16(v1),
            u16x8_extend_low_u8x16(vc),
            u16x8_extend_low_u8x16(v3),
            u16x8_extend_low_u8x16(v4),
        );
        let hi = half(
            u16x8_extend_high_u8x16(v0),
            u16x8_extend_high_u8x16(v1),
            u16x8_extend_high_u8x16(vc),
            u16x8_extend_high_u8x16(v3),
            u16x8_extend_high_u8x16(v4),
        );
        let packed = u8x16_narrow_i16x8(lo, hi);
        let rgb_mask = u32x4_splat(0x00ff_ffff);
        let blended = v128_bitselect(packed, vc, rgb_mask);
        let mut out = [0u8; 16];
        v128_store(out.as_mut_ptr().cast(), blended);
        out
    }
}

#[inline(always)]
fn interp4_16bytes(
    p0: v128,
    p1: v128,
    p2: v128,
    p3: v128,
    dst_orig: v128,
    f0: v128,
    f1: v128,
    f2: v128,
    f3: v128,
) -> v128 {
    let v64 = i32x4_splat(64);
    let interp_half = |a0: v128, a1: v128, a2: v128, a3: v128| -> v128 {
        let lo = i32x4_shr(
            i32x4_add(
                i32x4_add(
                    i32x4_add(
                        i32x4_extmul_low_i16x8(a0, f0),
                        i32x4_extmul_low_i16x8(a1, f1),
                    ),
                    i32x4_add(
                        i32x4_extmul_low_i16x8(a2, f2),
                        i32x4_extmul_low_i16x8(a3, f3),
                    ),
                ),
                v64,
            ),
            7,
        );
        let hi = i32x4_shr(
            i32x4_add(
                i32x4_add(
                    i32x4_add(
                        i32x4_extmul_high_i16x8(a0, f0),
                        i32x4_extmul_high_i16x8(a1, f1),
                    ),
                    i32x4_add(
                        i32x4_extmul_high_i16x8(a2, f2),
                        i32x4_extmul_high_i16x8(a3, f3),
                    ),
                ),
                v64,
            ),
            7,
        );
        i16x8_narrow_i32x4(lo, hi)
    };
    let lo16 = interp_half(
        u16x8_extend_low_u8x16(p0),
        u16x8_extend_low_u8x16(p1),
        u16x8_extend_low_u8x16(p2),
        u16x8_extend_low_u8x16(p3),
    );
    let hi16 = interp_half(
        u16x8_extend_high_u8x16(p0),
        u16x8_extend_high_u8x16(p1),
        u16x8_extend_high_u8x16(p2),
        u16x8_extend_high_u8x16(p3),
    );
    let packed = u8x16_narrow_i16x8(lo16, hi16);
    v128_bitselect(packed, dst_orig, u32x4_splat(0x00ff_ffff))
}

pub(crate) fn h_interp_row<const W: usize>(src: &[[u8; 4]], dst_row: &mut [[u8; 4]], f: [i32; 4]) {
    let f0 = i16x8_splat(f[0] as i16);
    let f1 = i16x8_splat(f[1] as i16);
    let f2 = i16x8_splat(f[2] as i16);
    let f3 = i16x8_splat(f[3] as i16);
    let sp = src.as_ptr().cast::<u8>();
    let dp = dst_row.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let off = i * 4;
            let p0 = v128_load(sp.add(off).cast());
            let p1 = v128_load(sp.add(off + 4).cast());
            let p2 = v128_load(sp.add(off + 8).cast());
            let p3 = v128_load(sp.add(off + 12).cast());
            let dst = v128_load(dp.add(off).cast());
            v128_store(dp.add(off).cast(), interp4_16bytes(p0, p1, p2, p3, dst, f0, f1, f2, f3));
        }
        i += 4;
    }
}

pub(crate) fn v_interp_row<const W: usize>(
    r0: &[[u8; 4]],
    r1: &[[u8; 4]],
    r2: &[[u8; 4]],
    r3: &[[u8; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    let f0 = i16x8_splat(f[0] as i16);
    let f1 = i16x8_splat(f[1] as i16);
    let f2 = i16x8_splat(f[2] as i16);
    let f3 = i16x8_splat(f[3] as i16);
    let p0p = r0.as_ptr().cast::<u8>();
    let p1p = r1.as_ptr().cast::<u8>();
    let p2p = r2.as_ptr().cast::<u8>();
    let p3p = r3.as_ptr().cast::<u8>();
    let dp = dst_row.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let off = i * 4;
            let p0 = v128_load(p0p.add(off).cast());
            let p1 = v128_load(p1p.add(off).cast());
            let p2 = v128_load(p2p.add(off).cast());
            let p3 = v128_load(p3p.add(off).cast());
            let dst = v128_load(dp.add(off).cast());
            v128_store(dp.add(off).cast(), interp4_16bytes(p0, p1, p2, p3, dst, f0, f1, f2, f3));
        }
        i += 4;
    }
}

pub(crate) fn hv_horiz<const W: usize>(src: &[[u8; 4]], out: &mut [[i32; 4]], f: [i32; 4]) {
    let f0 = i16x8_splat(f[0] as i16);
    let f1 = i16x8_splat(f[1] as i16);
    let f2 = i16x8_splat(f[2] as i16);
    let f3 = i16x8_splat(f[3] as i16);
    let sp = src.as_ptr().cast::<u8>();
    let op = out.as_mut_ptr().cast::<i32>();
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let off = i * 4;
            let p0 = v128_load(sp.add(off).cast());
            let p1 = v128_load(sp.add(off + 4).cast());
            let p2 = v128_load(sp.add(off + 8).cast());
            let p3 = v128_load(sp.add(off + 12).cast());
            let s0_lo = u16x8_extend_low_u8x16(p0);
            let s1_lo = u16x8_extend_low_u8x16(p1);
            let s2_lo = u16x8_extend_low_u8x16(p2);
            let s3_lo = u16x8_extend_low_u8x16(p3);
            let px0 = i32x4_add(
                i32x4_add(i32x4_extmul_low_i16x8(s0_lo, f0), i32x4_extmul_low_i16x8(s1_lo, f1)),
                i32x4_add(i32x4_extmul_low_i16x8(s2_lo, f2), i32x4_extmul_low_i16x8(s3_lo, f3)),
            );
            let px1 = i32x4_add(
                i32x4_add(i32x4_extmul_high_i16x8(s0_lo, f0), i32x4_extmul_high_i16x8(s1_lo, f1)),
                i32x4_add(i32x4_extmul_high_i16x8(s2_lo, f2), i32x4_extmul_high_i16x8(s3_lo, f3)),
            );
            let s0_hi = u16x8_extend_high_u8x16(p0);
            let s1_hi = u16x8_extend_high_u8x16(p1);
            let s2_hi = u16x8_extend_high_u8x16(p2);
            let s3_hi = u16x8_extend_high_u8x16(p3);
            let px2 = i32x4_add(
                i32x4_add(i32x4_extmul_low_i16x8(s0_hi, f0), i32x4_extmul_low_i16x8(s1_hi, f1)),
                i32x4_add(i32x4_extmul_low_i16x8(s2_hi, f2), i32x4_extmul_low_i16x8(s3_hi, f3)),
            );
            let px3 = i32x4_add(
                i32x4_add(i32x4_extmul_high_i16x8(s0_hi, f0), i32x4_extmul_high_i16x8(s1_hi, f1)),
                i32x4_add(i32x4_extmul_high_i16x8(s2_hi, f2), i32x4_extmul_high_i16x8(s3_hi, f3)),
            );
            v128_store(op.add(i * 4).cast(), px0);
            v128_store(op.add((i + 1) * 4).cast(), px1);
            v128_store(op.add((i + 2) * 4).cast(), px2);
            v128_store(op.add((i + 3) * 4).cast(), px3);
        }
        i += 4;
    }
}

pub(crate) fn hv_vert<const W: usize>(
    l0: &[[i32; 4]],
    l1: &[[i32; 4]],
    l2: &[[i32; 4]],
    l3: &[[i32; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    let vf0 = i32x4_splat(f[0]);
    let vf1 = i32x4_splat(f[1]);
    let vf2 = i32x4_splat(f[2]);
    let vf3 = i32x4_splat(f[3]);
    let v8192 = i32x4_splat(8192);
    let rgb_mask = u32x4_splat(0x00ff_ffff);
    let p0 = l0.as_ptr().cast::<i32>();
    let p1 = l1.as_ptr().cast::<i32>();
    let p2 = l2.as_ptr().cast::<i32>();
    let p3 = l3.as_ptr().cast::<i32>();
    let dp = dst_row.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let mut acc = [i32x4_splat(0); 4];
            for k in 0..4 {
                let off = (i + k) * 4;
                let sum = i32x4_add(
                    i32x4_add(
                        i32x4_mul(v128_load(p0.add(off).cast()), vf0),
                        i32x4_mul(v128_load(p1.add(off).cast()), vf1),
                    ),
                    i32x4_add(
                        i32x4_mul(v128_load(p2.add(off).cast()), vf2),
                        i32x4_mul(v128_load(p3.add(off).cast()), vf3),
                    ),
                );
                acc[k] = i32x4_shr(i32x4_add(sum, v8192), 14);
            }
            let lo16 = i16x8_narrow_i32x4(acc[0], acc[1]);
            let hi16 = i16x8_narrow_i32x4(acc[2], acc[3]);
            let out8 = u8x16_narrow_i16x8(lo16, hi16);
            let dst = v128_load(dp.add(i * 4).cast());
            v128_store(dp.add(i * 4).cast(), v128_bitselect(out8, dst, rgb_mask));
        }
        i += 4;
    }
}

pub(crate) fn add_row_srgb<const W: usize>(
    row: &mut [[u8; 4]],
    py: &[i32],
    pco: &[i32],
    pcg: &[i32],
    has_chroma: bool,
) {
    let dp = row.as_mut_ptr().cast::<u8>();
    let rgb_mask = u32x4_splat(0x00ff_ffff);
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let y = v128_load(py.as_ptr().add(i).cast());
            let (mut r, mut g, mut b) = if has_chroma {
                let co = v128_load(pco.as_ptr().add(i).cast());
                let cg = v128_load(pcg.as_ptr().add(i).cast());
                let t = i32x4_sub(y, i32x4_shr(cg, 1));
                let bl = i32x4_sub(t, i32x4_shr(co, 1));
                (i32x4_add(bl, co), i32x4_add(t, cg), bl)
            } else {
                (y, y, y)
            };
            let mut a = i32x4_splat(0);
            transpose4x4(&mut r, &mut g, &mut b, &mut a);
            let d01 = i16x8_narrow_i32x4(r, g);
            let d23 = i16x8_narrow_i32x4(b, a);
            let dst = v128_load(dp.add(i * 4).cast());
            let lo = i16x8_add_sat(u16x8_extend_low_u8x16(dst), d01);
            let hi = i16x8_add_sat(u16x8_extend_high_u8x16(dst), d23);
            let packed = u8x16_narrow_i16x8(lo, hi);
            v128_store(dp.add(i * 4).cast(), v128_bitselect(packed, dst, rgb_mask));
        }
        i += 4;
    }
}

pub(crate) fn join_lanes_plain(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: &[u8],
    dest: &mut [[u8; 4]],
) {
    let n = dest.len();
    let dp = dest.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    while i + 16 <= n {
        unsafe {
            let vr = v128_load(r.as_ptr().add(i).cast());
            let vg = v128_load(g.as_ptr().add(i).cast());
            let vb = v128_load(b.as_ptr().add(i).cast());
            let va = v128_load(a.as_ptr().add(i).cast());
            let rg_lo = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(vr, vg);
            let rg_hi = i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(vr, vg);
            let ba_lo = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(vb, va);
            let ba_hi = i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(vb, va);
            v128_store(dp.add(i * 4).cast(), i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(rg_lo, ba_lo));
            v128_store(dp.add(i * 4 + 16).cast(), i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(rg_lo, ba_lo));
            v128_store(dp.add(i * 4 + 32).cast(), i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(rg_hi, ba_hi));
            v128_store(dp.add(i * 4 + 48).cast(), i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(rg_hi, ba_hi));
        }
        i += 16;
    }
    for j in i..n {
        dest[j] = [r[j], g[j], b[j], a[j]];
    }
}

pub(crate) fn join_lanes_time(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: &[u8],
    dest: &mut [[u8; 4]],
) {
    let n = dest.len();
    let dp = dest.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    while i + 16 <= n {
        unsafe {
            let vr = v128_load(r.as_ptr().add(i).cast());
            let vg = v128_load(g.as_ptr().add(i).cast());
            let vb = v128_load(b.as_ptr().add(i).cast());
            let va = v128_load(a.as_ptr().add(i).cast());
            let rg_lo = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(vr, vg);
            let rg_hi = i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(vr, vg);
            let ba_lo = i8x16_shuffle::<0, 16, 1, 17, 2, 18, 3, 19, 4, 20, 5, 21, 6, 22, 7, 23>(vb, va);
            let ba_hi = i8x16_shuffle::<8, 24, 9, 25, 10, 26, 11, 27, 12, 28, 13, 29, 14, 30, 15, 31>(vb, va);
            let c0 = i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(rg_lo, ba_lo);
            let c1 = i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(rg_lo, ba_lo);
            let c2 = i16x8_shuffle::<0, 8, 1, 9, 2, 10, 3, 11>(rg_hi, ba_hi);
            let c3 = i16x8_shuffle::<4, 12, 5, 13, 6, 14, 7, 15>(rg_hi, ba_hi);
            let d0 = v128_load(dp.add(i * 4).cast());
            let d1 = v128_load(dp.add(i * 4 + 16).cast());
            let d2 = v128_load(dp.add(i * 4 + 32).cast());
            let d3 = v128_load(dp.add(i * 4 + 48).cast());
            v128_store(dp.add(i * 4).cast(), i32x4_add(d0, c0));
            v128_store(dp.add(i * 4 + 16).cast(), i32x4_add(d1, c1));
            v128_store(dp.add(i * 4 + 32).cast(), i32x4_add(d2, c2));
            v128_store(dp.add(i * 4 + 48).cast(), i32x4_add(d3, c3));
        }
        i += 16;
    }
    for j in i..n {
        let old = u32::from_le_bytes(dest[j]);
        let d = u32::from_le_bytes([r[j], g[j], b[j], a[j]]);
        dest[j] = old.wrapping_add(d).to_le_bytes();
    }
}

#[inline(always)]
fn inv8_4cols_low4(r: [v128; 4], shift_12: bool) -> [v128; 8] {
    let bias = i32x4_splat(if shift_12 { 2048 } else { 512 });
    let mut out = [i32x4_splat(0); 8];
    for y in 0..4 {
        let even = i32x4_add(
            i32x4_mul(r[0], i32x4_splat(BASIS8[0][y])),
            i32x4_mul(r[2], i32x4_splat(BASIS8[2][y])),
        );
        let odd = i32x4_add(
            i32x4_mul(r[1], i32x4_splat(BASIS8[1][y])),
            i32x4_mul(r[3], i32x4_splat(BASIS8[3][y])),
        );
        let top = i32x4_add(i32x4_add(even, odd), bias);
        let bot = i32x4_add(i32x4_sub(even, odd), bias);
        if shift_12 {
            out[y] = i32x4_shr(top, 12);
            out[7 - y] = i32x4_shr(bot, 12);
        } else {
            out[y] = i32x4_shr(top, 10);
            out[7 - y] = i32x4_shr(bot, 10);
        }
    }
    out
}

#[inline(always)]
fn inv8_4cols_full(r: [v128; 8], shift_12: bool) -> [v128; 8] {
    let bias = i32x4_splat(if shift_12 { 2048 } else { 512 });
    let mut out = [i32x4_splat(0); 8];
    for y in 0..4 {
        let even = i32x4_add(
            i32x4_add(
                i32x4_mul(r[0], i32x4_splat(BASIS8[0][y])),
                i32x4_mul(r[2], i32x4_splat(BASIS8[2][y])),
            ),
            i32x4_add(
                i32x4_mul(r[4], i32x4_splat(BASIS8[4][y])),
                i32x4_mul(r[6], i32x4_splat(BASIS8[6][y])),
            ),
        );
        let odd = i32x4_add(
            i32x4_add(
                i32x4_mul(r[1], i32x4_splat(BASIS8[1][y])),
                i32x4_mul(r[3], i32x4_splat(BASIS8[3][y])),
            ),
            i32x4_add(
                i32x4_mul(r[5], i32x4_splat(BASIS8[5][y])),
                i32x4_mul(r[7], i32x4_splat(BASIS8[7][y])),
            ),
        );
        let top = i32x4_add(i32x4_add(even, odd), bias);
        let bot = i32x4_add(i32x4_sub(even, odd), bias);
        if shift_12 {
            out[y] = i32x4_shr(top, 12);
            out[7 - y] = i32x4_shr(bot, 12);
        } else {
            out[y] = i32x4_shr(top, 10);
            out[7 - y] = i32x4_shr(bot, 10);
        }
    }
    out
}

pub(crate) fn inverse8_2d(a: &mut [i32; 64], max_x: usize, max_y: usize) {
    let col_w = if max_x < 4 { 4 } else { 8 };
    unsafe {
        let ptr = a.as_mut_ptr();
        let left_cols = if max_y < 4 {
            inv8_4cols_low4(
                [
                    v128_load(ptr.cast()),
                    v128_load(ptr.add(8).cast()),
                    v128_load(ptr.add(16).cast()),
                    v128_load(ptr.add(24).cast()),
                ],
                false,
            )
        } else {
            inv8_4cols_full(
                [
                    v128_load(ptr.cast()),
                    v128_load(ptr.add(8).cast()),
                    v128_load(ptr.add(16).cast()),
                    v128_load(ptr.add(24).cast()),
                    v128_load(ptr.add(32).cast()),
                    v128_load(ptr.add(40).cast()),
                    v128_load(ptr.add(48).cast()),
                    v128_load(ptr.add(56).cast()),
                ],
                false,
            )
        };
        if col_w == 4 {
            for half in 0..2 {
                let off = half * 4;
                let tr = transpose4x4_arr([
                    left_cols[off],
                    left_cols[off + 1],
                    left_cols[off + 2],
                    left_cols[off + 3],
                ]);
                let out = inv8_4cols_low4(tr, true);
                let lo = transpose4x4_arr([out[0], out[1], out[2], out[3]]);
                let hi = transpose4x4_arr([out[4], out[5], out[6], out[7]]);
                for y in 0..4 {
                    v128_store(ptr.add((off + y) * 8).cast(), lo[y]);
                    v128_store(ptr.add((off + y) * 8 + 4).cast(), hi[y]);
                }
            }
        } else {
            let right_cols = if max_y < 4 {
                inv8_4cols_low4(
                    [
                        v128_load(ptr.add(4).cast()),
                        v128_load(ptr.add(12).cast()),
                        v128_load(ptr.add(20).cast()),
                        v128_load(ptr.add(28).cast()),
                    ],
                    false,
                )
            } else {
                inv8_4cols_full(
                    [
                        v128_load(ptr.add(4).cast()),
                        v128_load(ptr.add(12).cast()),
                        v128_load(ptr.add(20).cast()),
                        v128_load(ptr.add(28).cast()),
                        v128_load(ptr.add(36).cast()),
                        v128_load(ptr.add(44).cast()),
                        v128_load(ptr.add(52).cast()),
                        v128_load(ptr.add(60).cast()),
                    ],
                    false,
                )
            };
            for half in 0..2 {
                let off = half * 4;
                let tl = transpose4x4_arr([
                    left_cols[off],
                    left_cols[off + 1],
                    left_cols[off + 2],
                    left_cols[off + 3],
                ]);
                let tr = transpose4x4_arr([
                    right_cols[off],
                    right_cols[off + 1],
                    right_cols[off + 2],
                    right_cols[off + 3],
                ]);
                let out = inv8_4cols_full(
                    [tl[0], tl[1], tl[2], tl[3], tr[0], tr[1], tr[2], tr[3]],
                    true,
                );
                let lo = transpose4x4_arr([out[0], out[1], out[2], out[3]]);
                let hi = transpose4x4_arr([out[4], out[5], out[6], out[7]]);
                for y in 0..4 {
                    v128_store(ptr.add((off + y) * 8).cast(), lo[y]);
                    v128_store(ptr.add((off + y) * 8 + 4).cast(), hi[y]);
                }
            }
        }
    }
}

#[inline(always)]
fn inv16_4cols_low4(r: [v128; 4], shift_12: bool) -> [v128; 16] {
    let bias = i32x4_splat(if shift_12 { 2048 } else { 512 });
    let mut out = [i32x4_splat(0); 16];
    for y in 0..8 {
        let even = i32x4_add(
            i32x4_mul(r[0], i32x4_splat(BASIS16[0][y])),
            i32x4_mul(r[2], i32x4_splat(BASIS16[2][y])),
        );
        let odd = i32x4_add(
            i32x4_mul(r[1], i32x4_splat(BASIS16[1][y])),
            i32x4_mul(r[3], i32x4_splat(BASIS16[3][y])),
        );
        let top = i32x4_add(i32x4_add(even, odd), bias);
        let bot = i32x4_add(i32x4_sub(even, odd), bias);
        if shift_12 {
            out[y] = i32x4_shr(top, 12);
            out[15 - y] = i32x4_shr(bot, 12);
        } else {
            out[y] = i32x4_shr(top, 10);
            out[15 - y] = i32x4_shr(bot, 10);
        }
    }
    out
}

#[inline(always)]
fn inv16_4cols_low8(r: [v128; 8], shift_12: bool) -> [v128; 16] {
    let bias = i32x4_splat(if shift_12 { 2048 } else { 512 });
    let mut out = [i32x4_splat(0); 16];
    for y in 0..8 {
        let even = i32x4_add(
            i32x4_add(
                i32x4_mul(r[0], i32x4_splat(BASIS16[0][y])),
                i32x4_mul(r[2], i32x4_splat(BASIS16[2][y])),
            ),
            i32x4_add(
                i32x4_mul(r[4], i32x4_splat(BASIS16[4][y])),
                i32x4_mul(r[6], i32x4_splat(BASIS16[6][y])),
            ),
        );
        let odd = i32x4_add(
            i32x4_add(
                i32x4_mul(r[1], i32x4_splat(BASIS16[1][y])),
                i32x4_mul(r[3], i32x4_splat(BASIS16[3][y])),
            ),
            i32x4_add(
                i32x4_mul(r[5], i32x4_splat(BASIS16[5][y])),
                i32x4_mul(r[7], i32x4_splat(BASIS16[7][y])),
            ),
        );
        let top = i32x4_add(i32x4_add(even, odd), bias);
        let bot = i32x4_add(i32x4_sub(even, odd), bias);
        if shift_12 {
            out[y] = i32x4_shr(top, 12);
            out[15 - y] = i32x4_shr(bot, 12);
        } else {
            out[y] = i32x4_shr(top, 10);
            out[15 - y] = i32x4_shr(bot, 10);
        }
    }
    out
}

#[inline(always)]
fn inv16_4cols_full(r: [v128; 16], shift_12: bool) -> [v128; 16] {
    let bias = i32x4_splat(if shift_12 { 2048 } else { 512 });
    let mut out = [i32x4_splat(0); 16];
    for y in 0..8 {
        let mut even = i32x4_add(
            i32x4_mul(r[0], i32x4_splat(BASIS16[0][y])),
            i32x4_mul(r[2], i32x4_splat(BASIS16[2][y])),
        );
        even = i32x4_add(
            even,
            i32x4_add(
                i32x4_mul(r[4], i32x4_splat(BASIS16[4][y])),
                i32x4_mul(r[6], i32x4_splat(BASIS16[6][y])),
            ),
        );
        even = i32x4_add(
            even,
            i32x4_add(
                i32x4_mul(r[8], i32x4_splat(BASIS16[8][y])),
                i32x4_mul(r[10], i32x4_splat(BASIS16[10][y])),
            ),
        );
        even = i32x4_add(
            even,
            i32x4_add(
                i32x4_mul(r[12], i32x4_splat(BASIS16[12][y])),
                i32x4_mul(r[14], i32x4_splat(BASIS16[14][y])),
            ),
        );
        let mut odd = i32x4_add(
            i32x4_mul(r[1], i32x4_splat(BASIS16[1][y])),
            i32x4_mul(r[3], i32x4_splat(BASIS16[3][y])),
        );
        odd = i32x4_add(
            odd,
            i32x4_add(
                i32x4_mul(r[5], i32x4_splat(BASIS16[5][y])),
                i32x4_mul(r[7], i32x4_splat(BASIS16[7][y])),
            ),
        );
        odd = i32x4_add(
            odd,
            i32x4_add(
                i32x4_mul(r[9], i32x4_splat(BASIS16[9][y])),
                i32x4_mul(r[11], i32x4_splat(BASIS16[11][y])),
            ),
        );
        odd = i32x4_add(
            odd,
            i32x4_add(
                i32x4_mul(r[13], i32x4_splat(BASIS16[13][y])),
                i32x4_mul(r[15], i32x4_splat(BASIS16[15][y])),
            ),
        );
        let top = i32x4_add(i32x4_add(even, odd), bias);
        let bot = i32x4_add(i32x4_sub(even, odd), bias);
        if shift_12 {
            out[y] = i32x4_shr(top, 12);
            out[15 - y] = i32x4_shr(bot, 12);
        } else {
            out[y] = i32x4_shr(top, 10);
            out[15 - y] = i32x4_shr(bot, 10);
        }
    }
    out
}

pub(crate) fn inverse16_2d(a: &mut [i32; 256], max_x: usize, max_y: usize) {
    let col_w = if max_x < 4 {
        4
    } else if max_x < 8 {
        8
    } else {
        16
    };
    let n_groups = col_w / 4;
    unsafe {
        let ptr = a.as_mut_ptr();
        for g in 0..n_groups {
            let xoff = g * 4;
            let cols = if max_y < 4 {
                inv16_4cols_low4(
                    [
                        v128_load(ptr.add(xoff).cast()),
                        v128_load(ptr.add(16 + xoff).cast()),
                        v128_load(ptr.add(32 + xoff).cast()),
                        v128_load(ptr.add(48 + xoff).cast()),
                    ],
                    false,
                )
            } else if max_y < 8 {
                let mut r = [i32x4_splat(0); 8];
                for ry in 0..8 {
                    r[ry] = v128_load(ptr.add(ry * 16 + xoff).cast());
                }
                inv16_4cols_low8(r, false)
            } else {
                let mut r = [i32x4_splat(0); 16];
                for ry in 0..16 {
                    r[ry] = v128_load(ptr.add(ry * 16 + xoff).cast());
                }
                inv16_4cols_full(r, false)
            };
            for y in 0..16 {
                v128_store(ptr.add(y * 16 + xoff).cast(), cols[y]);
            }
        }
        for by in (0..16).step_by(4) {
            let out = match col_w {
                4 => {
                    let mut r0 = v128_load(ptr.add(by * 16).cast());
                    let mut r1 = v128_load(ptr.add((by + 1) * 16).cast());
                    let mut r2 = v128_load(ptr.add((by + 2) * 16).cast());
                    let mut r3 = v128_load(ptr.add((by + 3) * 16).cast());
                    transpose4x4(&mut r0, &mut r1, &mut r2, &mut r3);
                    inv16_4cols_low4([r0, r1, r2, r3], true)
                }
                8 => {
                    let mut r0 = v128_load(ptr.add(by * 16).cast());
                    let mut r1 = v128_load(ptr.add((by + 1) * 16).cast());
                    let mut r2 = v128_load(ptr.add((by + 2) * 16).cast());
                    let mut r3 = v128_load(ptr.add((by + 3) * 16).cast());
                    transpose4x4(&mut r0, &mut r1, &mut r2, &mut r3);
                    let mut r4 = v128_load(ptr.add(by * 16 + 4).cast());
                    let mut r5 = v128_load(ptr.add((by + 1) * 16 + 4).cast());
                    let mut r6 = v128_load(ptr.add((by + 2) * 16 + 4).cast());
                    let mut r7 = v128_load(ptr.add((by + 3) * 16 + 4).cast());
                    transpose4x4(&mut r4, &mut r5, &mut r6, &mut r7);
                    inv16_4cols_low8([r0, r1, r2, r3, r4, r5, r6, r7], true)
                }
                _ => {
                    let mut inp = [i32x4_splat(0); 16];
                    for g in 0..4 {
                        let xoff = g * 4;
                        let mut c0 = v128_load(ptr.add(by * 16 + xoff).cast());
                        let mut c1 = v128_load(ptr.add((by + 1) * 16 + xoff).cast());
                        let mut c2 = v128_load(ptr.add((by + 2) * 16 + xoff).cast());
                        let mut c3 = v128_load(ptr.add((by + 3) * 16 + xoff).cast());
                        transpose4x4(&mut c0, &mut c1, &mut c2, &mut c3);
                        inp[xoff] = c0;
                        inp[xoff + 1] = c1;
                        inp[xoff + 2] = c2;
                        inp[xoff + 3] = c3;
                    }
                    inv16_4cols_full(inp, true)
                }
            };
            for g in 0..4 {
                let xoff = g * 4;
                let tr = transpose4x4_arr([
                    out[xoff],
                    out[xoff + 1],
                    out[xoff + 2],
                    out[xoff + 3],
                ]);
                v128_store(ptr.add(by * 16 + xoff).cast(), tr[0]);
                v128_store(ptr.add((by + 1) * 16 + xoff).cast(), tr[1]);
                v128_store(ptr.add((by + 2) * 16 + xoff).cast(), tr[2]);
                v128_store(ptr.add((by + 3) * 16 + xoff).cast(), tr[3]);
            }
        }
    }
}
