#![allow(unsafe_code, clippy::needless_range_loop)]

use super::scalar::{BASIS8, BASIS16};
use std::arch::aarch64::*;

#[inline(always)]
unsafe fn transpose4x4_arr(r: [int32x4_t; 4]) -> [int32x4_t; 4] {
    unsafe {
        let t0 = vtrn1q_s32(r[0], r[1]);
        let t1 = vtrn2q_s32(r[0], r[1]);
        let t2 = vtrn1q_s32(r[2], r[3]);
        let t3 = vtrn2q_s32(r[2], r[3]);
        [
            vreinterpretq_s32_s64(vtrn1q_s64(vreinterpretq_s64_s32(t0), vreinterpretq_s64_s32(t2))),
            vreinterpretq_s32_s64(vtrn1q_s64(vreinterpretq_s64_s32(t1), vreinterpretq_s64_s32(t3))),
            vreinterpretq_s32_s64(vtrn2q_s64(vreinterpretq_s64_s32(t0), vreinterpretq_s64_s32(t2))),
            vreinterpretq_s32_s64(vtrn2q_s64(vreinterpretq_s64_s32(t1), vreinterpretq_s64_s32(t3))),
        ]
    }
}

#[inline(always)]
unsafe fn transpose4x4(r0: &mut int32x4_t, r1: &mut int32x4_t, r2: &mut int32x4_t, r3: &mut int32x4_t) {
    let [o0, o1, o2, o3] = unsafe { transpose4x4_arr([*r0, *r1, *r2, *r3]) };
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
        let v0 = vld1q_u8(b0.as_ptr());
        let v1 = vld1q_u8(b1.as_ptr());
        let vc = vld1q_u8(bc.as_ptr());
        let v3 = vld1q_u8(b3.as_ptr());
        let v4 = vld1q_u8(b4.as_ptr());
        let vt = vdupq_n_s16(thresh);
        let v64 = vdupq_n_s16(64);

        let process = |p0: uint8x8_t, p1: uint8x8_t, pc: uint8x8_t, p3: uint8x8_t, p4: uint8x8_t| -> uint8x8_t {
            let cv = vreinterpretq_s16_u16(vmovl_u8(pc));
            let d0 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(p0)), cv);
            let d4 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(p4)), cv);
            let d1 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(p1)), cv);
            let d3 = vsubq_s16(vreinterpretq_s16_u16(vmovl_u8(p3)), cv);

            let m0 = vcleq_s16(vabsq_s16(d0), vt);
            let m4 = vcleq_s16(vabsq_s16(d4), vt);
            let m1 = vcleq_s16(vabsq_s16(d1), vt);
            let m3 = vcleq_s16(vabsq_s16(d3), vt);

            let s0 = vaddq_s16(
                vandq_s16(d0, vreinterpretq_s16_u16(m0)),
                vandq_s16(d4, vreinterpretq_s16_u16(m4)),
            );
            let s1 = vaddq_s16(
                vandq_s16(d1, vreinterpretq_s16_u16(m1)),
                vandq_s16(d3, vreinterpretq_s16_u16(m3)),
            );
            let acc = vaddq_s16(vmlaq_n_s16(vmulq_n_s16(s0, t0), s1, t1), v64);
            let out = vaddq_s16(cv, vshrq_n_s16::<7>(acc));
            vqmovun_s16(out)
        };

        let lo = process(
            vget_low_u8(v0),
            vget_low_u8(v1),
            vget_low_u8(vc),
            vget_low_u8(v3),
            vget_low_u8(v4),
        );
        let hi = process(
            vget_high_u8(v0),
            vget_high_u8(v1),
            vget_high_u8(vc),
            vget_high_u8(v3),
            vget_high_u8(v4),
        );
        let combined = vcombine_u8(lo, hi);
        let rgb_mask = vreinterpretq_u8_u32(vdupq_n_u32(0x00ff_ffff));
        let final_v = vbslq_u8(rgb_mask, combined, vc);
        let mut out = [0u8; 16];
        vst1q_u8(out.as_mut_ptr(), final_v);
        out
    }
}

#[inline(always)]
unsafe fn interp4_16bytes(
    p0: uint8x16_t,
    p1: uint8x16_t,
    p2: uint8x16_t,
    p3: uint8x16_t,
    dst_orig: uint8x16_t,
    f: [i16; 4],
) -> uint8x16_t {
    unsafe {
        let interp_half = |a0: uint8x8_t, a1: uint8x8_t, a2: uint8x8_t, a3: uint8x8_t| -> uint8x8_t {
            let s0 = vreinterpretq_s16_u16(vmovl_u8(a0));
            let s1 = vreinterpretq_s16_u16(vmovl_u8(a1));
            let s2 = vreinterpretq_s16_u16(vmovl_u8(a2));
            let s3 = vreinterpretq_s16_u16(vmovl_u8(a3));

            let mut lo = vmull_n_s16(vget_low_s16(s0), f[0]);
            lo = vmlal_n_s16(lo, vget_low_s16(s1), f[1]);
            lo = vmlal_n_s16(lo, vget_low_s16(s2), f[2]);
            lo = vmlal_n_s16(lo, vget_low_s16(s3), f[3]);

            let mut hi = vmull_n_s16(vget_high_s16(s0), f[0]);
            hi = vmlal_n_s16(hi, vget_high_s16(s1), f[1]);
            hi = vmlal_n_s16(hi, vget_high_s16(s2), f[2]);
            hi = vmlal_n_s16(hi, vget_high_s16(s3), f[3]);

            let lo_s = vrshrq_n_s32::<7>(lo);
            let hi_s = vrshrq_n_s32::<7>(hi);
            let packed16 = vcombine_s16(vqmovn_s32(lo_s), vqmovn_s32(hi_s));
            vqmovun_s16(packed16)
        };
        let lo = interp_half(
            vget_low_u8(p0),
            vget_low_u8(p1),
            vget_low_u8(p2),
            vget_low_u8(p3),
        );
        let hi = interp_half(
            vget_high_u8(p0),
            vget_high_u8(p1),
            vget_high_u8(p2),
            vget_high_u8(p3),
        );
        let rgb_mask = vreinterpretq_u8_u32(vdupq_n_u32(0x00ff_ffff));
        vbslq_u8(rgb_mask, vcombine_u8(lo, hi), dst_orig)
    }
}

pub(crate) fn h_interp_row<const W: usize>(src: &[[u8; 4]], dst_row: &mut [[u8; 4]], f: [i32; 4]) {
    debug_assert!(src.len() >= W + 3 && dst_row.len() >= W);
    let f16 = [f[0] as i16, f[1] as i16, f[2] as i16, f[3] as i16];
    let sp = src.as_ptr().cast::<u8>();
    let dp = dst_row.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let off = i * 4;
            let p0 = vld1q_u8(sp.add(off));
            let p1 = vld1q_u8(sp.add(off + 4));
            let p2 = vld1q_u8(sp.add(off + 8));
            let p3 = vld1q_u8(sp.add(off + 12));
            let dst = vld1q_u8(dp.add(off));
            let out = interp4_16bytes(p0, p1, p2, p3, dst, f16);
            vst1q_u8(dp.add(off), out);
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
    debug_assert!(
        r0.len() >= W && r1.len() >= W && r2.len() >= W && r3.len() >= W && dst_row.len() >= W
    );
    let f16 = [f[0] as i16, f[1] as i16, f[2] as i16, f[3] as i16];
    let p0p = r0.as_ptr().cast::<u8>();
    let p1p = r1.as_ptr().cast::<u8>();
    let p2p = r2.as_ptr().cast::<u8>();
    let p3p = r3.as_ptr().cast::<u8>();
    let dp = dst_row.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let off = i * 4;
            let p0 = vld1q_u8(p0p.add(off));
            let p1 = vld1q_u8(p1p.add(off));
            let p2 = vld1q_u8(p2p.add(off));
            let p3 = vld1q_u8(p3p.add(off));
            let dst = vld1q_u8(dp.add(off));
            let out = interp4_16bytes(p0, p1, p2, p3, dst, f16);
            vst1q_u8(dp.add(off), out);
        }
        i += 4;
    }
}

pub(crate) fn hv_horiz<const W: usize>(src: &[[u8; 4]], out: &mut [[i32; 4]], f: [i32; 4]) {
    debug_assert!(src.len() >= W + 3 && out.len() >= W);
    let f16 = [f[0] as i16, f[1] as i16, f[2] as i16, f[3] as i16];
    let sp = src.as_ptr().cast::<u8>();
    let op = out.as_mut_ptr().cast::<i32>();
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let off = i * 4;
            let p0 = vld1q_u8(sp.add(off));
            let p1 = vld1q_u8(sp.add(off + 4));
            let p2 = vld1q_u8(sp.add(off + 8));
            let p3 = vld1q_u8(sp.add(off + 12));

            let s0_lo = vreinterpretq_s16_u16(vmovl_u8(vget_low_u8(p0)));
            let s1_lo = vreinterpretq_s16_u16(vmovl_u8(vget_low_u8(p1)));
            let s2_lo = vreinterpretq_s16_u16(vmovl_u8(vget_low_u8(p2)));
            let s3_lo = vreinterpretq_s16_u16(vmovl_u8(vget_low_u8(p3)));

            let mut px0 = vmull_n_s16(vget_low_s16(s0_lo), f16[0]);
            px0 = vmlal_n_s16(px0, vget_low_s16(s1_lo), f16[1]);
            px0 = vmlal_n_s16(px0, vget_low_s16(s2_lo), f16[2]);
            px0 = vmlal_n_s16(px0, vget_low_s16(s3_lo), f16[3]);

            let mut px1 = vmull_n_s16(vget_high_s16(s0_lo), f16[0]);
            px1 = vmlal_n_s16(px1, vget_high_s16(s1_lo), f16[1]);
            px1 = vmlal_n_s16(px1, vget_high_s16(s2_lo), f16[2]);
            px1 = vmlal_n_s16(px1, vget_high_s16(s3_lo), f16[3]);

            let s0_hi = vreinterpretq_s16_u16(vmovl_u8(vget_high_u8(p0)));
            let s1_hi = vreinterpretq_s16_u16(vmovl_u8(vget_high_u8(p1)));
            let s2_hi = vreinterpretq_s16_u16(vmovl_u8(vget_high_u8(p2)));
            let s3_hi = vreinterpretq_s16_u16(vmovl_u8(vget_high_u8(p3)));

            let mut px2 = vmull_n_s16(vget_low_s16(s0_hi), f16[0]);
            px2 = vmlal_n_s16(px2, vget_low_s16(s1_hi), f16[1]);
            px2 = vmlal_n_s16(px2, vget_low_s16(s2_hi), f16[2]);
            px2 = vmlal_n_s16(px2, vget_low_s16(s3_hi), f16[3]);

            let mut px3 = vmull_n_s16(vget_high_s16(s0_hi), f16[0]);
            px3 = vmlal_n_s16(px3, vget_high_s16(s1_hi), f16[1]);
            px3 = vmlal_n_s16(px3, vget_high_s16(s2_hi), f16[2]);
            px3 = vmlal_n_s16(px3, vget_high_s16(s3_hi), f16[3]);

            vst1q_s32(op.add(i * 4), px0);
            vst1q_s32(op.add((i + 1) * 4), px1);
            vst1q_s32(op.add((i + 2) * 4), px2);
            vst1q_s32(op.add((i + 3) * 4), px3);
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
    debug_assert!(
        l0.len() >= W && l1.len() >= W && l2.len() >= W && l3.len() >= W && dst_row.len() >= W
    );
    let p0 = l0.as_ptr().cast::<i32>();
    let p1 = l1.as_ptr().cast::<i32>();
    let p2 = l2.as_ptr().cast::<i32>();
    let p3 = l3.as_ptr().cast::<i32>();
    let dp = dst_row.as_mut_ptr().cast::<u8>();
    let rgb_mask = unsafe { vreinterpretq_u8_u32(vdupq_n_u32(0x00ff_ffff)) };
    let mut i = 0;
    while i + 4 <= W {
        unsafe {
            let mut acc = [vdupq_n_s32(0); 4];
            for k in 0..4 {
                let off = (i + k) * 4;
                let mut v = vmulq_n_s32(vld1q_s32(p0.add(off)), f[0]);
                v = vmlaq_n_s32(v, vld1q_s32(p1.add(off)), f[1]);
                v = vmlaq_n_s32(v, vld1q_s32(p2.add(off)), f[2]);
                v = vmlaq_n_s32(v, vld1q_s32(p3.add(off)), f[3]);
                acc[k] = vrshrq_n_s32::<14>(v);
            }
            let lo16 = vcombine_s16(vqmovn_s32(acc[0]), vqmovn_s32(acc[1]));
            let hi16 = vcombine_s16(vqmovn_s32(acc[2]), vqmovn_s32(acc[3]));
            let out8 = vcombine_u8(vqmovun_s16(lo16), vqmovun_s16(hi16));
            let dst = vld1q_u8(dp.add(i * 4));
            vst1q_u8(dp.add(i * 4), vbslq_u8(rgb_mask, out8, dst));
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
    debug_assert!(row.len() >= W && py.len() >= W && pco.len() >= W && pcg.len() >= W);
    let dp = row.as_mut_ptr().cast::<u8>();
    let mut i = 0;
    if has_chroma {
        while i + 8 <= W {
            unsafe {
                let y0 = vld1q_s32(py.as_ptr().add(i));
                let y1 = vld1q_s32(py.as_ptr().add(i + 4));
                let co0 = vld1q_s32(pco.as_ptr().add(i));
                let co1 = vld1q_s32(pco.as_ptr().add(i + 4));
                let cg0 = vld1q_s32(pcg.as_ptr().add(i));
                let cg1 = vld1q_s32(pcg.as_ptr().add(i + 4));

                let t0 = vsubq_s32(y0, vshrq_n_s32::<1>(cg0));
                let t1 = vsubq_s32(y1, vshrq_n_s32::<1>(cg1));
                let bl0 = vsubq_s32(t0, vshrq_n_s32::<1>(co0));
                let bl1 = vsubq_s32(t1, vshrq_n_s32::<1>(co1));
                let dr0 = vaddq_s32(bl0, co0);
                let dr1 = vaddq_s32(bl1, co1);
                let dg0 = vaddq_s32(t0, cg0);
                let dg1 = vaddq_s32(t1, cg1);

                let dr = vcombine_s16(vqmovn_s32(dr0), vqmovn_s32(dr1));
                let dg = vcombine_s16(vqmovn_s32(dg0), vqmovn_s32(dg1));
                let db = vcombine_s16(vqmovn_s32(bl0), vqmovn_s32(bl1));

                let mut px = vld4_u8(dp.add(i * 4));
                let r16 = vqaddq_s16(vreinterpretq_s16_u16(vmovl_u8(px.0)), dr);
                let g16 = vqaddq_s16(vreinterpretq_s16_u16(vmovl_u8(px.1)), dg);
                let b16 = vqaddq_s16(vreinterpretq_s16_u16(vmovl_u8(px.2)), db);
                px.0 = vqmovun_s16(r16);
                px.1 = vqmovun_s16(g16);
                px.2 = vqmovun_s16(b16);
                vst4_u8(dp.add(i * 4), px);
            }
            i += 8;
        }
    } else {
        while i + 8 <= W {
            unsafe {
                let y0 = vld1q_s32(py.as_ptr().add(i));
                let y1 = vld1q_s32(py.as_ptr().add(i + 4));
                let dl = vcombine_s16(vqmovn_s32(y0), vqmovn_s32(y1));

                let mut px = vld4_u8(dp.add(i * 4));
                let r16 = vqaddq_s16(vreinterpretq_s16_u16(vmovl_u8(px.0)), dl);
                let g16 = vqaddq_s16(vreinterpretq_s16_u16(vmovl_u8(px.1)), dl);
                let b16 = vqaddq_s16(vreinterpretq_s16_u16(vmovl_u8(px.2)), dl);
                px.0 = vqmovun_s16(r16);
                px.1 = vqmovun_s16(g16);
                px.2 = vqmovun_s16(b16);
                vst4_u8(dp.add(i * 4), px);
            }
            i += 8;
        }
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
    let mut i = 0;
    let dp = dest.as_mut_ptr().cast::<u8>();
    while i + 16 <= n {
        unsafe {
            let v = uint8x16x4_t(
                vld1q_u8(r.as_ptr().add(i)),
                vld1q_u8(g.as_ptr().add(i)),
                vld1q_u8(b.as_ptr().add(i)),
                vld1q_u8(a.as_ptr().add(i)),
            );
            vst4q_u8(dp.add(i * 4), v);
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
    let mut i = 0;
    let mut tmp = [[0u8; 4]; 16];
    let dp = dest.as_mut_ptr().cast::<u32>();
    while i + 16 <= n {
        unsafe {
            let v = uint8x16x4_t(
                vld1q_u8(r.as_ptr().add(i)),
                vld1q_u8(g.as_ptr().add(i)),
                vld1q_u8(b.as_ptr().add(i)),
                vld1q_u8(a.as_ptr().add(i)),
            );
            vst4q_u8(tmp.as_mut_ptr().cast::<u8>(), v);
            let tp = tmp.as_ptr().cast::<u32>();
            for k in 0..4 {
                let cur = vld1q_u32(dp.add(i + k * 4));
                let add = vld1q_u32(tp.add(k * 4));
                vst1q_u32(dp.add(i + k * 4), vaddq_u32(cur, add));
            }
        }
        i += 16;
    }
    for j in i..n {
        let old = u32::from_le_bytes(dest[j]);
        let d = u32::from_le_bytes([r[j], g[j], b[j], a[j]]);
        dest[j] = old.wrapping_add(d).to_le_bytes();
    }
}

#[cfg(feature = "encode")]
pub(crate) fn separate_lanes(
    words: &[[u8; 4]],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    a: &mut [u8],
) {
    let n = words.len();
    let sp = words.as_ptr().cast::<u8>();
    let mut i = 0;
    while i + 16 <= n {
        unsafe {
            let px = vld4q_u8(sp.add(i * 4));
            vst1q_u8(r.as_mut_ptr().add(i), px.0);
            vst1q_u8(g.as_mut_ptr().add(i), px.1);
            vst1q_u8(b.as_mut_ptr().add(i), px.2);
            vst1q_u8(a.as_mut_ptr().add(i), px.3);
        }
        i += 16;
    }
    for j in i..n {
        let p = words[j];
        r[j] = p[0];
        g[j] = p[1];
        b[j] = p[2];
        a[j] = p[3];
    }
}

#[inline(always)]
unsafe fn inv8_4cols_low4(r: [int32x4_t; 4], shift_12: bool) -> [int32x4_t; 8] {
    unsafe {
        let mut out = [vdupq_n_s32(0); 8];
        for y in 0..4 {
            let even = vmlaq_n_s32(vmulq_n_s32(r[0], BASIS8[0][y]), r[2], BASIS8[2][y]);
            let odd = vmlaq_n_s32(vmulq_n_s32(r[1], BASIS8[1][y]), r[3], BASIS8[3][y]);
            let top = vaddq_s32(even, odd);
            let bot = vsubq_s32(even, odd);
            if shift_12 {
                out[y] = vrshrq_n_s32::<12>(top);
                out[7 - y] = vrshrq_n_s32::<12>(bot);
            } else {
                out[y] = vrshrq_n_s32::<10>(top);
                out[7 - y] = vrshrq_n_s32::<10>(bot);
            }
        }
        out
    }
}

#[inline(always)]
unsafe fn inv8_4cols_full(r: [int32x4_t; 8], shift_12: bool) -> [int32x4_t; 8] {
    unsafe {
        let mut out = [vdupq_n_s32(0); 8];
        for y in 0..4 {
            let mut even = vmulq_n_s32(r[0], BASIS8[0][y]);
            even = vmlaq_n_s32(even, r[2], BASIS8[2][y]);
            even = vmlaq_n_s32(even, r[4], BASIS8[4][y]);
            even = vmlaq_n_s32(even, r[6], BASIS8[6][y]);

            let mut odd = vmulq_n_s32(r[1], BASIS8[1][y]);
            odd = vmlaq_n_s32(odd, r[3], BASIS8[3][y]);
            odd = vmlaq_n_s32(odd, r[5], BASIS8[5][y]);
            odd = vmlaq_n_s32(odd, r[7], BASIS8[7][y]);

            let top = vaddq_s32(even, odd);
            let bot = vsubq_s32(even, odd);
            if shift_12 {
                out[y] = vrshrq_n_s32::<12>(top);
                out[7 - y] = vrshrq_n_s32::<12>(bot);
            } else {
                out[y] = vrshrq_n_s32::<10>(top);
                out[7 - y] = vrshrq_n_s32::<10>(bot);
            }
        }
        out
    }
}

pub(crate) fn inverse8_2d(a: &mut [i32; 64], max_x: usize, max_y: usize) {
    let col_w = if max_x < 4 { 4 } else { 8 };
    unsafe {
        let ptr = a.as_mut_ptr();
        // Column pass
        let left_cols = if max_y < 4 {
            let r = [
                vld1q_s32(ptr),
                vld1q_s32(ptr.add(8)),
                vld1q_s32(ptr.add(16)),
                vld1q_s32(ptr.add(24)),
            ];
            inv8_4cols_low4(r, false)
        } else {
            let r = [
                vld1q_s32(ptr),
                vld1q_s32(ptr.add(8)),
                vld1q_s32(ptr.add(16)),
                vld1q_s32(ptr.add(24)),
                vld1q_s32(ptr.add(32)),
                vld1q_s32(ptr.add(40)),
                vld1q_s32(ptr.add(48)),
                vld1q_s32(ptr.add(56)),
            ];
            inv8_4cols_full(r, false)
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
                    vst1q_s32(ptr.add((off + y) * 8), lo[y]);
                    vst1q_s32(ptr.add((off + y) * 8 + 4), hi[y]);
                }
            }
        } else {
            let right_cols = if max_y < 4 {
                let r = [
                    vld1q_s32(ptr.add(4)),
                    vld1q_s32(ptr.add(12)),
                    vld1q_s32(ptr.add(20)),
                    vld1q_s32(ptr.add(28)),
                ];
                inv8_4cols_low4(r, false)
            } else {
                let r = [
                    vld1q_s32(ptr.add(4)),
                    vld1q_s32(ptr.add(12)),
                    vld1q_s32(ptr.add(20)),
                    vld1q_s32(ptr.add(28)),
                    vld1q_s32(ptr.add(36)),
                    vld1q_s32(ptr.add(44)),
                    vld1q_s32(ptr.add(52)),
                    vld1q_s32(ptr.add(60)),
                ];
                inv8_4cols_full(r, false)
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
                    vst1q_s32(ptr.add((off + y) * 8), lo[y]);
                    vst1q_s32(ptr.add((off + y) * 8 + 4), hi[y]);
                }
            }
        }
    }
}

#[inline(always)]
unsafe fn inv16_4cols_low4(r: [int32x4_t; 4], shift_12: bool) -> [int32x4_t; 16] {
    unsafe {
        let mut out = [vdupq_n_s32(0); 16];
        for y in 0..8 {
            let even = vmlaq_n_s32(vmulq_n_s32(r[0], BASIS16[0][y]), r[2], BASIS16[2][y]);
            let odd = vmlaq_n_s32(vmulq_n_s32(r[1], BASIS16[1][y]), r[3], BASIS16[3][y]);
            let top = vaddq_s32(even, odd);
            let bot = vsubq_s32(even, odd);
            if shift_12 {
                out[y] = vrshrq_n_s32::<12>(top);
                out[15 - y] = vrshrq_n_s32::<12>(bot);
            } else {
                out[y] = vrshrq_n_s32::<10>(top);
                out[15 - y] = vrshrq_n_s32::<10>(bot);
            }
        }
        out
    }
}

#[inline(always)]
unsafe fn inv16_4cols_low8(r: [int32x4_t; 8], shift_12: bool) -> [int32x4_t; 16] {
    unsafe {
        let mut out = [vdupq_n_s32(0); 16];
        for y in 0..8 {
            let mut even = vmulq_n_s32(r[0], BASIS16[0][y]);
            even = vmlaq_n_s32(even, r[2], BASIS16[2][y]);
            even = vmlaq_n_s32(even, r[4], BASIS16[4][y]);
            even = vmlaq_n_s32(even, r[6], BASIS16[6][y]);

            let mut odd = vmulq_n_s32(r[1], BASIS16[1][y]);
            odd = vmlaq_n_s32(odd, r[3], BASIS16[3][y]);
            odd = vmlaq_n_s32(odd, r[5], BASIS16[5][y]);
            odd = vmlaq_n_s32(odd, r[7], BASIS16[7][y]);

            let top = vaddq_s32(even, odd);
            let bot = vsubq_s32(even, odd);
            if shift_12 {
                out[y] = vrshrq_n_s32::<12>(top);
                out[15 - y] = vrshrq_n_s32::<12>(bot);
            } else {
                out[y] = vrshrq_n_s32::<10>(top);
                out[15 - y] = vrshrq_n_s32::<10>(bot);
            }
        }
        out
    }
}

#[inline(always)]
unsafe fn inv16_4cols_full(r: [int32x4_t; 16], shift_12: bool) -> [int32x4_t; 16] {
    unsafe {
        let mut out = [vdupq_n_s32(0); 16];
        for y in 0..8 {
            let mut even = vmulq_n_s32(r[0], BASIS16[0][y]);
            even = vmlaq_n_s32(even, r[2], BASIS16[2][y]);
            even = vmlaq_n_s32(even, r[4], BASIS16[4][y]);
            even = vmlaq_n_s32(even, r[6], BASIS16[6][y]);
            even = vmlaq_n_s32(even, r[8], BASIS16[8][y]);
            even = vmlaq_n_s32(even, r[10], BASIS16[10][y]);
            even = vmlaq_n_s32(even, r[12], BASIS16[12][y]);
            even = vmlaq_n_s32(even, r[14], BASIS16[14][y]);

            let mut odd = vmulq_n_s32(r[1], BASIS16[1][y]);
            odd = vmlaq_n_s32(odd, r[3], BASIS16[3][y]);
            odd = vmlaq_n_s32(odd, r[5], BASIS16[5][y]);
            odd = vmlaq_n_s32(odd, r[7], BASIS16[7][y]);
            odd = vmlaq_n_s32(odd, r[9], BASIS16[9][y]);
            odd = vmlaq_n_s32(odd, r[11], BASIS16[11][y]);
            odd = vmlaq_n_s32(odd, r[13], BASIS16[13][y]);
            odd = vmlaq_n_s32(odd, r[15], BASIS16[15][y]);

            let top = vaddq_s32(even, odd);
            let bot = vsubq_s32(even, odd);
            if shift_12 {
                out[y] = vrshrq_n_s32::<12>(top);
                out[15 - y] = vrshrq_n_s32::<12>(bot);
            } else {
                out[y] = vrshrq_n_s32::<10>(top);
                out[15 - y] = vrshrq_n_s32::<10>(bot);
            }
        }
        out
    }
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
        // Column pass: compute into a (only first `col_w` columns needed).
        for g in 0..n_groups {
            let xoff = g * 4;
            let cols = if max_y < 4 {
                let r = [
                    vld1q_s32(ptr.add(xoff)),
                    vld1q_s32(ptr.add(16 + xoff)),
                    vld1q_s32(ptr.add(32 + xoff)),
                    vld1q_s32(ptr.add(48 + xoff)),
                ];
                inv16_4cols_low4(r, false)
            } else if max_y < 8 {
                let mut r = [vdupq_n_s32(0); 8];
                for ry in 0..8 {
                    r[ry] = vld1q_s32(ptr.add(ry * 16 + xoff));
                }
                inv16_4cols_low8(r, false)
            } else {
                let mut r = [vdupq_n_s32(0); 16];
                for ry in 0..16 {
                    r[ry] = vld1q_s32(ptr.add(ry * 16 + xoff));
                }
                inv16_4cols_full(r, false)
            };
            for y in 0..16 {
                vst1q_s32(ptr.add(y * 16 + xoff), cols[y]);
            }
        }

        // Row pass: process 4 rows at a time via 4x4 transposes.
        for by in (0..16).step_by(4) {
            let out = match col_w {
                4 => {
                    let mut r0 = vld1q_s32(ptr.add(by * 16));
                    let mut r1 = vld1q_s32(ptr.add((by + 1) * 16));
                    let mut r2 = vld1q_s32(ptr.add((by + 2) * 16));
                    let mut r3 = vld1q_s32(ptr.add((by + 3) * 16));
                    transpose4x4(&mut r0, &mut r1, &mut r2, &mut r3);
                    inv16_4cols_low4([r0, r1, r2, r3], true)
                }
                8 => {
                    let mut r0 = vld1q_s32(ptr.add(by * 16));
                    let mut r1 = vld1q_s32(ptr.add((by + 1) * 16));
                    let mut r2 = vld1q_s32(ptr.add((by + 2) * 16));
                    let mut r3 = vld1q_s32(ptr.add((by + 3) * 16));
                    transpose4x4(&mut r0, &mut r1, &mut r2, &mut r3);
                    let mut r4 = vld1q_s32(ptr.add(by * 16 + 4));
                    let mut r5 = vld1q_s32(ptr.add((by + 1) * 16 + 4));
                    let mut r6 = vld1q_s32(ptr.add((by + 2) * 16 + 4));
                    let mut r7 = vld1q_s32(ptr.add((by + 3) * 16 + 4));
                    transpose4x4(&mut r4, &mut r5, &mut r6, &mut r7);
                    inv16_4cols_low8([r0, r1, r2, r3, r4, r5, r6, r7], true)
                }
                _ => {
                    let mut inp = [vdupq_n_s32(0); 16];
                    for g in 0..4 {
                        let xoff = g * 4;
                        let mut c0 = vld1q_s32(ptr.add(by * 16 + xoff));
                        let mut c1 = vld1q_s32(ptr.add((by + 1) * 16 + xoff));
                        let mut c2 = vld1q_s32(ptr.add((by + 2) * 16 + xoff));
                        let mut c3 = vld1q_s32(ptr.add((by + 3) * 16 + xoff));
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
                vst1q_s32(ptr.add(by * 16 + xoff), tr[0]);
                vst1q_s32(ptr.add((by + 1) * 16 + xoff), tr[1]);
                vst1q_s32(ptr.add((by + 2) * 16 + xoff), tr[2]);
                vst1q_s32(ptr.add((by + 3) * 16 + xoff), tr[3]);
            }
        }
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
unsafe fn fwd8_4cols(c: [int32x4_t; 8], row_pass: bool) -> [int32x4_t; 8] {
    unsafe {
        let sum = [
            vaddq_s32(c[0], c[7]),
            vaddq_s32(c[1], c[6]),
            vaddq_s32(c[2], c[5]),
            vaddq_s32(c[3], c[4]),
        ];
        let diff = [
            vsubq_s32(c[0], c[7]),
            vsubq_s32(c[1], c[6]),
            vsubq_s32(c[2], c[5]),
            vsubq_s32(c[3], c[4]),
        ];
        let mut out = [vdupq_n_s32(0); 8];
        for k in 0..8 {
            let v = if k % 2 == 0 { &sum } else { &diff };
            let b = BASIS8[k];
            let mut dot = vmulq_n_s32(v[0], b[0]);
            dot = vmlaq_n_s32(dot, v[1], b[1]);
            dot = vmlaq_n_s32(dot, v[2], b[2]);
            dot = vmlaq_n_s32(dot, v[3], b[3]);
            out[k] = if row_pass {
                vrshrq_n_s32::<8>(dot)
            } else {
                vrshrq_n_s32::<10>(dot)
            };
        }
        out
    }
}

#[cfg(feature = "encode")]
pub(crate) fn forward8_2d(a: &mut [i32; 64]) {
    unsafe {
        let ptr = a.as_mut_ptr();
        // Row pass: transpose 4 rows at a time, transform, write transposed (so col pass reads rows!)
        let mut tmp = [0i32; 64];
        let tp = tmp.as_mut_ptr();
        for by in (0..8).step_by(4) {
            let mut l0 = vld1q_s32(ptr.add(by * 8));
            let mut l1 = vld1q_s32(ptr.add((by + 1) * 8));
            let mut l2 = vld1q_s32(ptr.add((by + 2) * 8));
            let mut l3 = vld1q_s32(ptr.add((by + 3) * 8));
            transpose4x4(&mut l0, &mut l1, &mut l2, &mut l3);
            let mut r0 = vld1q_s32(ptr.add(by * 8 + 4));
            let mut r1 = vld1q_s32(ptr.add((by + 1) * 8 + 4));
            let mut r2 = vld1q_s32(ptr.add((by + 2) * 8 + 4));
            let mut r3 = vld1q_s32(ptr.add((by + 3) * 8 + 4));
            transpose4x4(&mut r0, &mut r1, &mut r2, &mut r3);
            let res = fwd8_4cols([l0, l1, l2, l3, r0, r1, r2, r3], true);
            // Store directly in transposed layout: tmp[k * 8 + by..by+4] = res[k]
            for k in 0..8 {
                vst1q_s32(tp.add(k * 8 + by), res[k]);
            }
        }
        // Col pass on transposed `tmp`: each row k of tmp is column k of row-transformed `a`!
        for bx in (0..8).step_by(4) {
            let mut l0 = vld1q_s32(tp.add(bx * 8));
            let mut l1 = vld1q_s32(tp.add((bx + 1) * 8));
            let mut l2 = vld1q_s32(tp.add((bx + 2) * 8));
            let mut l3 = vld1q_s32(tp.add((bx + 3) * 8));
            transpose4x4(&mut l0, &mut l1, &mut l2, &mut l3);
            let mut r0 = vld1q_s32(tp.add(bx * 8 + 4));
            let mut r1 = vld1q_s32(tp.add((bx + 1) * 8 + 4));
            let mut r2 = vld1q_s32(tp.add((bx + 2) * 8 + 4));
            let mut r3 = vld1q_s32(tp.add((bx + 3) * 8 + 4));
            transpose4x4(&mut r0, &mut r1, &mut r2, &mut r3);
            let res = fwd8_4cols([l0, l1, l2, l3, r0, r1, r2, r3], false);
            for y in 0..8 {
                vst1q_s32(ptr.add(y * 8 + bx), res[y]);
            }
        }
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
unsafe fn fwd16_4cols(c: [int32x4_t; 16], row_pass: bool) -> [int32x4_t; 16] {
    unsafe {
        let mut sum = [vdupq_n_s32(0); 8];
        let mut diff = [vdupq_n_s32(0); 8];
        for i in 0..8 {
            sum[i] = vaddq_s32(c[i], c[15 - i]);
            diff[i] = vsubq_s32(c[i], c[15 - i]);
        }
        let mut out = [vdupq_n_s32(0); 16];
        for k in 0..16 {
            let v = if k % 2 == 0 { &sum } else { &diff };
            let b = BASIS16[k];
            let mut dot = vmulq_n_s32(v[0], b[0]);
            dot = vmlaq_n_s32(dot, v[1], b[1]);
            dot = vmlaq_n_s32(dot, v[2], b[2]);
            dot = vmlaq_n_s32(dot, v[3], b[3]);
            dot = vmlaq_n_s32(dot, v[4], b[4]);
            dot = vmlaq_n_s32(dot, v[5], b[5]);
            dot = vmlaq_n_s32(dot, v[6], b[6]);
            dot = vmlaq_n_s32(dot, v[7], b[7]);
            out[k] = if row_pass {
                vrshrq_n_s32::<8>(dot)
            } else {
                vrshrq_n_s32::<10>(dot)
            };
        }
        out
    }
}

#[cfg(feature = "encode")]
pub(crate) fn forward16_2d(a: &mut [i32; 256]) {
    unsafe {
        let ptr = a.as_mut_ptr();
        let mut tmp = [0i32; 256];
        let tp = tmp.as_mut_ptr();
        for by in (0..16).step_by(4) {
            let mut inp = [vdupq_n_s32(0); 16];
            for g in 0..4 {
                let xoff = g * 4;
                let mut c0 = vld1q_s32(ptr.add(by * 16 + xoff));
                let mut c1 = vld1q_s32(ptr.add((by + 1) * 16 + xoff));
                let mut c2 = vld1q_s32(ptr.add((by + 2) * 16 + xoff));
                let mut c3 = vld1q_s32(ptr.add((by + 3) * 16 + xoff));
                transpose4x4(&mut c0, &mut c1, &mut c2, &mut c3);
                inp[xoff] = c0;
                inp[xoff + 1] = c1;
                inp[xoff + 2] = c2;
                inp[xoff + 3] = c3;
            }
            let res = fwd16_4cols(inp, true);
            for k in 0..16 {
                vst1q_s32(tp.add(k * 16 + by), res[k]);
            }
        }
        for bx in (0..16).step_by(4) {
            let mut inp = [vdupq_n_s32(0); 16];
            for g in 0..4 {
                let yoff = g * 4;
                let mut c0 = vld1q_s32(tp.add(bx * 16 + yoff));
                let mut c1 = vld1q_s32(tp.add((bx + 1) * 16 + yoff));
                let mut c2 = vld1q_s32(tp.add((bx + 2) * 16 + yoff));
                let mut c3 = vld1q_s32(tp.add((bx + 3) * 16 + yoff));
                transpose4x4(&mut c0, &mut c1, &mut c2, &mut c3);
                inp[yoff] = c0;
                inp[yoff + 1] = c1;
                inp[yoff + 2] = c2;
                inp[yoff + 3] = c3;
            }
            let res = fwd16_4cols(inp, false);
            for y in 0..16 {
                vst1q_s32(ptr.add(y * 16 + bx), res[y]);
            }
        }
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
pub(crate) fn hadamard4_satd(diff: &[i32; 16]) -> i32 {
    unsafe {
        let p = diff.as_ptr();
        let mut r0 = vld1q_s32(p);
        let mut r1 = vld1q_s32(p.add(4));
        let mut r2 = vld1q_s32(p.add(8));
        let mut r3 = vld1q_s32(p.add(12));

        // Column butterfly
        let s0 = vaddq_s32(r0, r1);
        let s1 = vsubq_s32(r0, r1);
        let s2 = vaddq_s32(r2, r3);
        let s3 = vsubq_s32(r2, r3);
        r0 = vaddq_s32(s0, s2);
        r1 = vaddq_s32(s1, s3);
        r2 = vsubq_s32(s0, s2);
        r3 = vsubq_s32(s1, s3);

        // Transpose so row butterfly runs in columns
        transpose4x4(&mut r0, &mut r1, &mut r2, &mut r3);

        let t0 = vaddq_s32(r0, r1);
        let t1 = vsubq_s32(r0, r1);
        let t2 = vaddq_s32(r2, r3);
        let t3 = vsubq_s32(r2, r3);
        let a0 = vabsq_s32(vaddq_s32(t0, t2));
        let a1 = vabsq_s32(vaddq_s32(t1, t3));
        let a2 = vabsq_s32(vsubq_s32(t0, t2));
        let a3 = vabsq_s32(vsubq_s32(t1, t3));
        let sum = vaddvq_s32(vaddq_s32(vaddq_s32(a0, a1), vaddq_s32(a2, a3)));
        (sum + 2) >> 2
    }
}

#[cfg(feature = "encode")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn sad_block_ycocg(
    src_y: &[u8],
    prev_y: &[u8],
    src_co: &[i8],
    prev_co: &[i8],
    src_cg: &[i8],
    prev_cg: &[i8],
    bw: usize,
    bh: usize,
    src_stride: usize,
    prev_stride: usize,
) -> i32 {
    if bw != 16 && bw != 8 {
        return super::scalar::sad_block_ycocg(
            src_y,
            prev_y,
            src_co,
            prev_co,
            src_cg,
            prev_cg,
            bw,
            bh,
            src_stride,
            prev_stride,
        );
    }
    unsafe {
        let bias = vdupq_n_u8(0x80);
        let mut acc = vdupq_n_u32(0);
        if bw == 16 {
            for j in 0..bh {
                let s = j * src_stride;
                let p = j * prev_stride;
                let dy = vabdq_u8(vld1q_u8(src_y.as_ptr().add(s)), vld1q_u8(prev_y.as_ptr().add(p)));
                let dco = vabdq_u8(
                    veorq_u8(vld1q_u8(src_co.as_ptr().add(s).cast()), bias),
                    veorq_u8(vld1q_u8(prev_co.as_ptr().add(p).cast()), bias),
                );
                let dcg = vabdq_u8(
                    veorq_u8(vld1q_u8(src_cg.as_ptr().add(s).cast()), bias),
                    veorq_u8(vld1q_u8(prev_cg.as_ptr().add(p).cast()), bias),
                );
                let dc = vhaddq_u8(dco, dcg);
                let pair = vaddq_u16(vpaddlq_u8(dy), vpaddlq_u8(dc));
                acc = vpadalq_u16(acc, pair);
            }
        } else {
            let bias8 = vdup_n_u8(0x80);
            for j in 0..bh {
                let s = j * src_stride;
                let p = j * prev_stride;
                let dy = vabd_u8(vld1_u8(src_y.as_ptr().add(s)), vld1_u8(prev_y.as_ptr().add(p)));
                let dco = vabd_u8(
                    veor_u8(vld1_u8(src_co.as_ptr().add(s).cast()), bias8),
                    veor_u8(vld1_u8(prev_co.as_ptr().add(p).cast()), bias8),
                );
                let dcg = vabd_u8(
                    veor_u8(vld1_u8(src_cg.as_ptr().add(s).cast()), bias8),
                    veor_u8(vld1_u8(prev_cg.as_ptr().add(p).cast()), bias8),
                );
                let dc = vhadd_u8(dco, dcg);
                let pair = vaddl_u8(dy, dc);
                acc = vpadalq_u16(acc, pair);
            }
        }
        vaddvq_u32(acc) as i32
    }
}

#[cfg(feature = "encode")]
pub(crate) fn distortion_srgb8(original: &[[u8; 4]], recon: &[[u8; 4]]) -> u64 {
    let n = original.len().min(recon.len());
    let mut total = 0u64;
    let mut i = 0;
    let op = original.as_ptr().cast::<u8>();
    let rp = recon.as_ptr().cast::<u8>();
    unsafe {
        let v3 = vdupq_n_s16(3);
        let v1 = vdupq_n_u16(1);
        let mut acc_u64 = vdupq_n_u64(0);
        while i + 8 <= n {
            let a = vld4_u8(op.add(i * 4));
            let b = vld4_u8(rp.add(i * 4));
            let d0 = vsubq_s16(
                vreinterpretq_s16_u16(vmovl_u8(a.0)),
                vreinterpretq_s16_u16(vmovl_u8(b.0)),
            );
            let d1 = vsubq_s16(
                vreinterpretq_s16_u16(vmovl_u8(a.1)),
                vreinterpretq_s16_u16(vmovl_u8(b.1)),
            );
            let d2 = vsubq_s16(
                vreinterpretq_s16_u16(vmovl_u8(a.2)),
                vreinterpretq_s16_u16(vmovl_u8(b.2)),
            );
            // Exact truncating division by 4: (s + ((s >> 15) & 3)) >> 2
            let s = vaddq_s16(vaddq_s16(d0, d2), vaddq_s16(d1, d1));
            let neg_bias = vandq_s16(vshrq_n_s16::<15>(s), v3);
            let y = vshrq_n_s16::<2>(vaddq_s16(s, neg_bias));

            let w = vaddq_u16(vmovl_u8(a.3), v1);

            let sq_lo = {
                let mut e = vmull_s16(vget_low_s16(d0), vget_low_s16(d0));
                let e1 = vmull_s16(vget_low_s16(d1), vget_low_s16(d1));
                e = vaddq_s32(e, vaddq_s32(e1, e1));
                e = vmlal_s16(e, vget_low_s16(d2), vget_low_s16(d2));
                let ey = vmull_s16(vget_low_s16(y), vget_low_s16(y));
                vaddq_s32(e, vshlq_n_s32::<2>(ey))
            };
            let sq_hi = {
                let mut e = vmull_s16(vget_high_s16(d0), vget_high_s16(d0));
                let e1 = vmull_s16(vget_high_s16(d1), vget_high_s16(d1));
                e = vaddq_s32(e, vaddq_s32(e1, e1));
                e = vmlal_s16(e, vget_high_s16(d2), vget_high_s16(d2));
                let ey = vmull_s16(vget_high_s16(y), vget_high_s16(y));
                vaddq_s32(e, vshlq_n_s32::<2>(ey))
            };

            let w_lo = vmovl_u16(vget_low_u16(w));
            let w_hi = vmovl_u16(vget_high_u16(w));
            let e_lo = vreinterpretq_u32_s32(sq_lo);
            let e_hi = vreinterpretq_u32_s32(sq_hi);
            // Max e <= 255^2 * 8 = 520200, w <= 256 -> e * w <= 133_171_200 < u32::MAX!
            let p_lo = vmulq_u32(e_lo, w_lo);
            let p_hi = vmulq_u32(e_hi, w_hi);
            acc_u64 = vpadalq_u32(acc_u64, p_lo);
            acc_u64 = vpadalq_u32(acc_u64, p_hi);
            i += 8;
        }
        total += vaddvq_u64(acc_u64);
    }
    if i < n {
        total += super::scalar::distortion_srgb8(&original[i..n], &recon[i..n]);
    }
    total
}

#[cfg(feature = "encode")]
pub(crate) fn block_skip_dist_srgb8(
    s: &[[u8; 4]],
    recon: &[[u8; 4]],
    w: usize,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
) -> u64 {
    if bw != 8 {
        return super::scalar::block_skip_dist_srgb8(s, recon, w, bx, by, bw, bh);
    }
    let sp = s.as_ptr().cast::<u8>();
    let rp = recon.as_ptr().cast::<u8>();
    unsafe {
        let z8 = vdup_n_u8(0);
        let mut acc = vdupq_n_u64(0);
        for j in 0..bh {
            let off = ((by + j) * w + bx) * 4;
            let a = vld4_u8(sp.add(off));
            let b = vld4_u8(rp.add(off));
            let d0 = vsubq_s16(
                vreinterpretq_s16_u16(vmovl_u8(a.0)),
                vreinterpretq_s16_u16(vmovl_u8(b.0)),
            );
            let d1 = vsubq_s16(
                vreinterpretq_s16_u16(vmovl_u8(a.1)),
                vreinterpretq_s16_u16(vmovl_u8(b.1)),
            );
            let d2 = vsubq_s16(
                vreinterpretq_s16_u16(vmovl_u8(a.2)),
                vreinterpretq_s16_u16(vmovl_u8(b.2)),
            );
            let dy = vshrq_n_s16::<2>(vaddq_s16(vaddq_s16(d0, d2), vaddq_s16(d1, d1)));
            let trans = vceq_u8(a.3, z8);
            let trans_lo = vmovl_u16(vget_low_u16(vmovl_u8(trans)));
            let trans_hi = vmovl_u16(vget_high_u16(vmovl_u8(trans)));
            let trans_mask_lo = vtstq_u32(trans_lo, trans_lo);
            let trans_mask_hi = vtstq_u32(trans_hi, trans_hi);

            let calc = |v0: int16x4_t, v1: int16x4_t, v2: int16x4_t, vy: int16x4_t, tmask: uint32x4_t| -> uint32x4_t {
                let mut sum_sq = vmull_s16(v0, v0);
                sum_sq = vmlal_s16(sum_sq, v1, v1);
                sum_sq = vmlal_s16(sum_sq, v2, v2);
                let dy_sq = vmull_s16(vy, vy);
                let base = vreinterpretq_u32_s32(vaddq_s32(vshlq_n_s32::<2>(sum_sq), dy_sq));
                // base <= 4 * 3 * 255^2 + 255^2 = 845_325 -> base << 5 <= 27_050_400 < u32::MAX
                let e = vshlq_n_u32::<5>(base);
                vbslq_u32(tmask, vshrq_n_u32::<6>(e), e)
            };
            let p_lo = calc(
                vget_low_s16(d0),
                vget_low_s16(d1),
                vget_low_s16(d2),
                vget_low_s16(dy),
                trans_mask_lo,
            );
            let p_hi = calc(
                vget_high_s16(d0),
                vget_high_s16(d1),
                vget_high_s16(d2),
                vget_high_s16(dy),
                trans_mask_hi,
            );
            acc = vpadalq_u32(acc, p_lo);
            acc = vpadalq_u32(acc, p_hi);
        }
        vaddvq_u64(acc)
    }
}
