#![allow(unsafe_code, clippy::needless_range_loop)]

use super::scalar::{BASIS8, BASIS16};
use std::arch::x86_64::*;

// ============================================================================
// SSE4.1 (128-bit) kernels — works on virtually all x86_64 CPUs since 2008
// ============================================================================

#[inline(always)]
#[target_feature(enable = "sse4.1")]
unsafe fn transpose4x4_sse(r0: &mut __m128i, r1: &mut __m128i, r2: &mut __m128i, r3: &mut __m128i) {
    let t0 = _mm_unpacklo_epi32(*r0, *r1);
    let t1 = _mm_unpackhi_epi32(*r0, *r1);
    let t2 = _mm_unpacklo_epi32(*r2, *r3);
    let t3 = _mm_unpackhi_epi32(*r2, *r3);
    *r0 = _mm_unpacklo_epi64(t0, t2);
    *r1 = _mm_unpackhi_epi64(t0, t2);
    *r2 = _mm_unpacklo_epi64(t1, t3);
    *r3 = _mm_unpackhi_epi64(t1, t3);
}

#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn wiener_16bytes_sse41(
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
        let zero = _mm_setzero_si128();
        let v0 = _mm_loadu_si128(b0.as_ptr().cast());
        let v1 = _mm_loadu_si128(b1.as_ptr().cast());
        let vc = _mm_loadu_si128(bc.as_ptr().cast());
        let v3 = _mm_loadu_si128(b3.as_ptr().cast());
        let v4 = _mm_loadu_si128(b4.as_ptr().cast());
        let vt = _mm_set1_epi16(thresh);
        let vt0 = _mm_set1_epi16(t0);
        let vt1 = _mm_set1_epi16(t1);
        let v64 = _mm_set1_epi16(64);

        let clamp_d = |d: __m128i| -> __m128i {
            let gt = _mm_cmpgt_epi16(_mm_abs_epi16(d), vt);
            _mm_andnot_si128(gt, d)
        };
        let half = |p0: __m128i, p1: __m128i, pc: __m128i, p3: __m128i, p4: __m128i| -> __m128i {
            let d0 = clamp_d(_mm_sub_epi16(p0, pc));
            let d4 = clamp_d(_mm_sub_epi16(p4, pc));
            let d1 = clamp_d(_mm_sub_epi16(p1, pc));
            let d3 = clamp_d(_mm_sub_epi16(p3, pc));
            let s0 = _mm_mullo_epi16(_mm_add_epi16(d0, d4), vt0);
            let s1 = _mm_mullo_epi16(_mm_add_epi16(d1, d3), vt1);
            let acc = _mm_srai_epi16(_mm_add_epi16(_mm_add_epi16(s0, s1), v64), 7);
            _mm_add_epi16(pc, acc)
        };

        let lo = half(
            _mm_unpacklo_epi8(v0, zero),
            _mm_unpacklo_epi8(v1, zero),
            _mm_unpacklo_epi8(vc, zero),
            _mm_unpacklo_epi8(v3, zero),
            _mm_unpacklo_epi8(v4, zero),
        );
        let hi = half(
            _mm_unpackhi_epi8(v0, zero),
            _mm_unpackhi_epi8(v1, zero),
            _mm_unpackhi_epi8(vc, zero),
            _mm_unpackhi_epi8(v3, zero),
            _mm_unpackhi_epi8(v4, zero),
        );
        let packed = _mm_packus_epi16(lo, hi);
        let rgb_mask = _mm_set1_epi32(0x00ff_ffff_u32 as i32);
        let blended = _mm_or_si128(_mm_and_si128(packed, rgb_mask), _mm_andnot_si128(rgb_mask, vc));
        let mut out = [0u8; 16];
        _mm_storeu_si128(out.as_mut_ptr().cast(), blended);
        out
    }
}

#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "avx2")]
pub(crate) unsafe fn wiener_16bytes_avx2(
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
        let vc128 = _mm_loadu_si128(bc.as_ptr().cast());
        let p0 = _mm256_cvtepu8_epi16(_mm_loadu_si128(b0.as_ptr().cast()));
        let p1 = _mm256_cvtepu8_epi16(_mm_loadu_si128(b1.as_ptr().cast()));
        let pc = _mm256_cvtepu8_epi16(vc128);
        let p3 = _mm256_cvtepu8_epi16(_mm_loadu_si128(b3.as_ptr().cast()));
        let p4 = _mm256_cvtepu8_epi16(_mm_loadu_si128(b4.as_ptr().cast()));
        let vt = _mm256_set1_epi16(thresh);
        let vt0 = _mm256_set1_epi16(t0);
        let vt1 = _mm256_set1_epi16(t1);
        let v64 = _mm256_set1_epi16(64);

        let clamp_d = |d: __m256i| -> __m256i {
            let gt = _mm256_cmpgt_epi16(_mm256_abs_epi16(d), vt);
            _mm256_andnot_si256(gt, d)
        };
        let d0 = clamp_d(_mm256_sub_epi16(p0, pc));
        let d4 = clamp_d(_mm256_sub_epi16(p4, pc));
        let d1 = clamp_d(_mm256_sub_epi16(p1, pc));
        let d3 = clamp_d(_mm256_sub_epi16(p3, pc));
        let s0 = _mm256_mullo_epi16(_mm256_add_epi16(d0, d4), vt0);
        let s1 = _mm256_mullo_epi16(_mm256_add_epi16(d1, d3), vt1);
        let acc = _mm256_srai_epi16(_mm256_add_epi16(_mm256_add_epi16(s0, s1), v64), 7);
        let res16 = _mm256_add_epi16(pc, acc);
        let lo = _mm256_castsi256_si128(res16);
        let hi = _mm256_extracti128_si256::<1>(res16);
        let packed = _mm_packus_epi16(lo, hi);
        let rgb_mask = _mm_set1_epi32(0x00ff_ffff_u32 as i32);
        let blended = _mm_or_si128(
            _mm_and_si128(packed, rgb_mask),
            _mm_andnot_si128(rgb_mask, vc128),
        );
        let mut out = [0u8; 16];
        _mm_storeu_si128(out.as_mut_ptr().cast(), blended);
        out
    }
}

#[inline(always)]
#[target_feature(enable = "sse4.1")]
unsafe fn interp4_16bytes_sse41(
    p0: __m128i,
    p1: __m128i,
    p2: __m128i,
    p3: __m128i,
    dst_orig: __m128i,
    f01: __m128i,
    f23: __m128i,
) -> __m128i {
    let zero = _mm_setzero_si128();
    let v64 = _mm_set1_epi32(64);
    let interp_half = |a0: __m128i, a1: __m128i, a2: __m128i, a3: __m128i| -> __m128i {
        // Interleave (a0, a1) as i16 pairs so madd_epi16 computes a0*f0 + a1*f1 in i32.
        let p01_lo = _mm_unpacklo_epi16(a0, a1);
        let p01_hi = _mm_unpackhi_epi16(a0, a1);
        let p23_lo = _mm_unpacklo_epi16(a2, a3);
        let p23_hi = _mm_unpackhi_epi16(a2, a3);
        let lo = _mm_srai_epi32(
            _mm_add_epi32(
                _mm_add_epi32(_mm_madd_epi16(p01_lo, f01), _mm_madd_epi16(p23_lo, f23)),
                v64,
            ),
            7,
        );
        let hi = _mm_srai_epi32(
            _mm_add_epi32(
                _mm_add_epi32(_mm_madd_epi16(p01_hi, f01), _mm_madd_epi16(p23_hi, f23)),
                v64,
            ),
            7,
        );
        _mm_packs_epi32(lo, hi)
    };
    let lo16 = interp_half(
        _mm_unpacklo_epi8(p0, zero),
        _mm_unpacklo_epi8(p1, zero),
        _mm_unpacklo_epi8(p2, zero),
        _mm_unpacklo_epi8(p3, zero),
    );
    let hi16 = interp_half(
        _mm_unpackhi_epi8(p0, zero),
        _mm_unpackhi_epi8(p1, zero),
        _mm_unpackhi_epi8(p2, zero),
        _mm_unpackhi_epi8(p3, zero),
    );
    let packed = _mm_packus_epi16(lo16, hi16);
    let rgb_mask = _mm_set1_epi32(0x00ff_ffff_u32 as i32);
    _mm_or_si128(
        _mm_and_si128(packed, rgb_mask),
        _mm_andnot_si128(rgb_mask, dst_orig),
    )
}

#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn h_interp_row_sse41<const W: usize>(
    src: &[[u8; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    unsafe {
        let f01 = _mm_set1_epi32(((f[1] as u16 as u32) << 16 | (f[0] as u16 as u32)) as i32);
        let f23 = _mm_set1_epi32(((f[3] as u16 as u32) << 16 | (f[2] as u16 as u32)) as i32);
        let sp = src.as_ptr().cast::<u8>();
        let dp = dst_row.as_mut_ptr().cast::<u8>();
        let mut i = 0;
        while i + 4 <= W {
            let off = i * 4;
            let p0 = _mm_loadu_si128(sp.add(off).cast());
            let p1 = _mm_loadu_si128(sp.add(off + 4).cast());
            let p2 = _mm_loadu_si128(sp.add(off + 8).cast());
            let p3 = _mm_loadu_si128(sp.add(off + 12).cast());
            let dst = _mm_loadu_si128(dp.add(off).cast());
            let out = interp4_16bytes_sse41(p0, p1, p2, p3, dst, f01, f23);
            _mm_storeu_si128(dp.add(off).cast(), out);
            i += 4;
        }
    }
}

#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn v_interp_row_sse41<const W: usize>(
    r0: &[[u8; 4]],
    r1: &[[u8; 4]],
    r2: &[[u8; 4]],
    r3: &[[u8; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    unsafe {
        let f01 = _mm_set1_epi32(((f[1] as u16 as u32) << 16 | (f[0] as u16 as u32)) as i32);
        let f23 = _mm_set1_epi32(((f[3] as u16 as u32) << 16 | (f[2] as u16 as u32)) as i32);
        let p0p = r0.as_ptr().cast::<u8>();
        let p1p = r1.as_ptr().cast::<u8>();
        let p2p = r2.as_ptr().cast::<u8>();
        let p3p = r3.as_ptr().cast::<u8>();
        let dp = dst_row.as_mut_ptr().cast::<u8>();
        let mut i = 0;
        while i + 4 <= W {
            let off = i * 4;
            let p0 = _mm_loadu_si128(p0p.add(off).cast());
            let p1 = _mm_loadu_si128(p1p.add(off).cast());
            let p2 = _mm_loadu_si128(p2p.add(off).cast());
            let p3 = _mm_loadu_si128(p3p.add(off).cast());
            let dst = _mm_loadu_si128(dp.add(off).cast());
            let out = interp4_16bytes_sse41(p0, p1, p2, p3, dst, f01, f23);
            _mm_storeu_si128(dp.add(off).cast(), out);
            i += 4;
        }
    }
}

#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn hv_horiz_sse41<const W: usize>(
    src: &[[u8; 4]],
    out: &mut [[i32; 4]],
    f: [i32; 4],
) {
    unsafe {
        let zero = _mm_setzero_si128();
        let f01 = _mm_set1_epi32(((f[1] as u16 as u32) << 16 | (f[0] as u16 as u32)) as i32);
        let f23 = _mm_set1_epi32(((f[3] as u16 as u32) << 16 | (f[2] as u16 as u32)) as i32);
        let sp = src.as_ptr().cast::<u8>();
        let op = out.as_mut_ptr().cast::<i32>();
        let mut i = 0;
        while i + 4 <= W {
            let off = i * 4;
            let p0 = _mm_loadu_si128(sp.add(off).cast());
            let p1 = _mm_loadu_si128(sp.add(off + 4).cast());
            let p2 = _mm_loadu_si128(sp.add(off + 8).cast());
            let p3 = _mm_loadu_si128(sp.add(off + 12).cast());

            let s0_lo = _mm_unpacklo_epi8(p0, zero);
            let s1_lo = _mm_unpacklo_epi8(p1, zero);
            let s2_lo = _mm_unpacklo_epi8(p2, zero);
            let s3_lo = _mm_unpacklo_epi8(p3, zero);
            let px0 = _mm_add_epi32(
                _mm_madd_epi16(_mm_unpacklo_epi16(s0_lo, s1_lo), f01),
                _mm_madd_epi16(_mm_unpacklo_epi16(s2_lo, s3_lo), f23),
            );
            let px1 = _mm_add_epi32(
                _mm_madd_epi16(_mm_unpackhi_epi16(s0_lo, s1_lo), f01),
                _mm_madd_epi16(_mm_unpackhi_epi16(s2_lo, s3_lo), f23),
            );

            let s0_hi = _mm_unpackhi_epi8(p0, zero);
            let s1_hi = _mm_unpackhi_epi8(p1, zero);
            let s2_hi = _mm_unpackhi_epi8(p2, zero);
            let s3_hi = _mm_unpackhi_epi8(p3, zero);
            let px2 = _mm_add_epi32(
                _mm_madd_epi16(_mm_unpacklo_epi16(s0_hi, s1_hi), f01),
                _mm_madd_epi16(_mm_unpacklo_epi16(s2_hi, s3_hi), f23),
            );
            let px3 = _mm_add_epi32(
                _mm_madd_epi16(_mm_unpackhi_epi16(s0_hi, s1_hi), f01),
                _mm_madd_epi16(_mm_unpackhi_epi16(s2_hi, s3_hi), f23),
            );

            _mm_storeu_si128(op.add(i * 4).cast(), px0);
            _mm_storeu_si128(op.add((i + 1) * 4).cast(), px1);
            _mm_storeu_si128(op.add((i + 2) * 4).cast(), px2);
            _mm_storeu_si128(op.add((i + 3) * 4).cast(), px3);
            i += 4;
        }
    }
}

#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn hv_vert_sse41<const W: usize>(
    l0: &[[i32; 4]],
    l1: &[[i32; 4]],
    l2: &[[i32; 4]],
    l3: &[[i32; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    unsafe {
        let vf0 = _mm_set1_epi32(f[0]);
        let vf1 = _mm_set1_epi32(f[1]);
        let vf2 = _mm_set1_epi32(f[2]);
        let vf3 = _mm_set1_epi32(f[3]);
        let v8192 = _mm_set1_epi32(8192);
        let rgb_mask = _mm_set1_epi32(0x00ff_ffff_u32 as i32);
        let p0 = l0.as_ptr().cast::<i32>();
        let p1 = l1.as_ptr().cast::<i32>();
        let p2 = l2.as_ptr().cast::<i32>();
        let p3 = l3.as_ptr().cast::<i32>();
        let dp = dst_row.as_mut_ptr().cast::<u8>();
        let mut i = 0;
        while i + 4 <= W {
            let mut acc = [_mm_setzero_si128(); 4];
            for k in 0..4 {
                let off = (i + k) * 4;
                let s0 = _mm_mullo_epi32(_mm_loadu_si128(p0.add(off).cast()), vf0);
                let s1 = _mm_mullo_epi32(_mm_loadu_si128(p1.add(off).cast()), vf1);
                let s2 = _mm_mullo_epi32(_mm_loadu_si128(p2.add(off).cast()), vf2);
                let s3 = _mm_mullo_epi32(_mm_loadu_si128(p3.add(off).cast()), vf3);
                let sum = _mm_add_epi32(_mm_add_epi32(s0, s1), _mm_add_epi32(s2, s3));
                acc[k] = _mm_srai_epi32(_mm_add_epi32(sum, v8192), 14);
            }
            let lo16 = _mm_packs_epi32(acc[0], acc[1]);
            let hi16 = _mm_packs_epi32(acc[2], acc[3]);
            let out8 = _mm_packus_epi16(lo16, hi16);
            let dst = _mm_loadu_si128(dp.add(i * 4).cast());
            let res = _mm_or_si128(
                _mm_and_si128(out8, rgb_mask),
                _mm_andnot_si128(rgb_mask, dst),
            );
            _mm_storeu_si128(dp.add(i * 4).cast(), res);
            i += 4;
        }
    }
}

#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn add_row_srgb_sse41<const W: usize>(
    row: &mut [[u8; 4]],
    py: &[i32],
    pco: &[i32],
    pcg: &[i32],
    has_chroma: bool,
) {
    unsafe {
        let dp = row.as_mut_ptr().cast::<u8>();
        let zero = _mm_setzero_si128();
        let rgb_mask = _mm_set1_epi32(0x00ff_ffff_u32 as i32);
        let mut i = 0;
        while i + 4 <= W {
            let y = _mm_loadu_si128(py.as_ptr().add(i).cast());
            let (mut r, mut g, mut b) = if has_chroma {
                let co = _mm_loadu_si128(pco.as_ptr().add(i).cast());
                let cg = _mm_loadu_si128(pcg.as_ptr().add(i).cast());
                let t = _mm_sub_epi32(y, _mm_srai_epi32(cg, 1));
                let bl = _mm_sub_epi32(t, _mm_srai_epi32(co, 1));
                (_mm_add_epi32(bl, co), _mm_add_epi32(t, cg), bl)
            } else {
                (y, y, y)
            };
            let mut a = zero;
            transpose4x4_sse(&mut r, &mut g, &mut b, &mut a);
            // r, g, b, a now hold pixel 0, 1, 2, 3 deltas [dr, dg, db, 0]
            let d01 = _mm_packs_epi32(r, g);
            let d23 = _mm_packs_epi32(b, a);
            let dst = _mm_loadu_si128(dp.add(i * 4).cast());
            let lo = _mm_adds_epi16(_mm_unpacklo_epi8(dst, zero), d01);
            let hi = _mm_adds_epi16(_mm_unpackhi_epi8(dst, zero), d23);
            let packed = _mm_packus_epi16(lo, hi);
            let res = _mm_or_si128(
                _mm_and_si128(packed, rgb_mask),
                _mm_andnot_si128(rgb_mask, dst),
            );
            _mm_storeu_si128(dp.add(i * 4).cast(), res);
            i += 4;
        }
    }
}

#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn join_lanes_plain_sse41(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: &[u8],
    dest: &mut [[u8; 4]],
) {
    unsafe {
        let n = dest.len();
        let dp = dest.as_mut_ptr().cast::<u8>();
        let mut i = 0;
        while i + 16 <= n {
            let vr = _mm_loadu_si128(r.as_ptr().add(i).cast());
            let vg = _mm_loadu_si128(g.as_ptr().add(i).cast());
            let vb = _mm_loadu_si128(b.as_ptr().add(i).cast());
            let va = _mm_loadu_si128(a.as_ptr().add(i).cast());
            let rg_lo = _mm_unpacklo_epi8(vr, vg);
            let rg_hi = _mm_unpackhi_epi8(vr, vg);
            let ba_lo = _mm_unpacklo_epi8(vb, va);
            let ba_hi = _mm_unpackhi_epi8(vb, va);
            _mm_storeu_si128(dp.add(i * 4).cast(), _mm_unpacklo_epi16(rg_lo, ba_lo));
            _mm_storeu_si128(dp.add(i * 4 + 16).cast(), _mm_unpackhi_epi16(rg_lo, ba_lo));
            _mm_storeu_si128(dp.add(i * 4 + 32).cast(), _mm_unpacklo_epi16(rg_hi, ba_hi));
            _mm_storeu_si128(dp.add(i * 4 + 48).cast(), _mm_unpackhi_epi16(rg_hi, ba_hi));
            i += 16;
        }
        for j in i..n {
            dest[j] = [r[j], g[j], b[j], a[j]];
        }
    }
}

#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn join_lanes_time_sse41(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: &[u8],
    dest: &mut [[u8; 4]],
) {
    unsafe {
        let n = dest.len();
        let dp = dest.as_mut_ptr().cast::<u8>();
        let mut i = 0;
        while i + 16 <= n {
            let vr = _mm_loadu_si128(r.as_ptr().add(i).cast());
            let vg = _mm_loadu_si128(g.as_ptr().add(i).cast());
            let vb = _mm_loadu_si128(b.as_ptr().add(i).cast());
            let va = _mm_loadu_si128(a.as_ptr().add(i).cast());
            let rg_lo = _mm_unpacklo_epi8(vr, vg);
            let rg_hi = _mm_unpackhi_epi8(vr, vg);
            let ba_lo = _mm_unpacklo_epi8(vb, va);
            let ba_hi = _mm_unpackhi_epi8(vb, va);
            let c0 = _mm_unpacklo_epi16(rg_lo, ba_lo);
            let c1 = _mm_unpackhi_epi16(rg_lo, ba_lo);
            let c2 = _mm_unpacklo_epi16(rg_hi, ba_hi);
            let c3 = _mm_unpackhi_epi16(rg_hi, ba_hi);
            let d0 = _mm_loadu_si128(dp.add(i * 4).cast());
            let d1 = _mm_loadu_si128(dp.add(i * 4 + 16).cast());
            let d2 = _mm_loadu_si128(dp.add(i * 4 + 32).cast());
            let d3 = _mm_loadu_si128(dp.add(i * 4 + 48).cast());
            _mm_storeu_si128(dp.add(i * 4).cast(), _mm_add_epi32(d0, c0));
            _mm_storeu_si128(dp.add(i * 4 + 16).cast(), _mm_add_epi32(d1, c1));
            _mm_storeu_si128(dp.add(i * 4 + 32).cast(), _mm_add_epi32(d2, c2));
            _mm_storeu_si128(dp.add(i * 4 + 48).cast(), _mm_add_epi32(d3, c3));
            i += 16;
        }
        for j in i..n {
            let old = u32::from_le_bytes(dest[j]);
            let d = u32::from_le_bytes([r[j], g[j], b[j], a[j]]);
            dest[j] = old.wrapping_add(d).to_le_bytes();
        }
    }
}

#[cfg(feature = "encode")]
#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn separate_lanes_sse41(
    words: &[[u8; 4]],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    a: &mut [u8],
) {
    unsafe {
        let n = words.len();
        let sp = words.as_ptr().cast::<u8>();
        let shuf = _mm_setr_epi8(0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15);
        let mut i = 0;
        while i + 16 <= n {
            let mut v0 = _mm_shuffle_epi8(_mm_loadu_si128(sp.add(i * 4).cast()), shuf);
            let mut v1 = _mm_shuffle_epi8(_mm_loadu_si128(sp.add(i * 4 + 16).cast()), shuf);
            let mut v2 = _mm_shuffle_epi8(_mm_loadu_si128(sp.add(i * 4 + 32).cast()), shuf);
            let mut v3 = _mm_shuffle_epi8(_mm_loadu_si128(sp.add(i * 4 + 48).cast()), shuf);
            transpose4x4_sse(&mut v0, &mut v1, &mut v2, &mut v3);
            _mm_storeu_si128(r.as_mut_ptr().add(i).cast(), v0);
            _mm_storeu_si128(g.as_mut_ptr().add(i).cast(), v1);
            _mm_storeu_si128(b.as_mut_ptr().add(i).cast(), v2);
            _mm_storeu_si128(a.as_mut_ptr().add(i).cast(), v3);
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
}

// ============================================================================
// AVX2 (256-bit) DCT/IDCT kernels — 8 i32 lanes per instruction!
// ============================================================================

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn inv8_8cols_low4_avx2(r: [__m256i; 4], shift_12: bool) -> [__m256i; 8] {
    let bias = _mm256_set1_epi32(if shift_12 { 2048 } else { 512 });
    let mut out = [_mm256_setzero_si256(); 8];
    for y in 0..4 {
        let even = _mm256_add_epi32(
            _mm256_mullo_epi32(r[0], _mm256_set1_epi32(BASIS8[0][y])),
            _mm256_mullo_epi32(r[2], _mm256_set1_epi32(BASIS8[2][y])),
        );
        let odd = _mm256_add_epi32(
            _mm256_mullo_epi32(r[1], _mm256_set1_epi32(BASIS8[1][y])),
            _mm256_mullo_epi32(r[3], _mm256_set1_epi32(BASIS8[3][y])),
        );
        let top = _mm256_add_epi32(_mm256_add_epi32(even, odd), bias);
        let bot = _mm256_add_epi32(_mm256_sub_epi32(even, odd), bias);
        if shift_12 {
            out[y] = _mm256_srai_epi32(top, 12);
            out[7 - y] = _mm256_srai_epi32(bot, 12);
        } else {
            out[y] = _mm256_srai_epi32(top, 10);
            out[7 - y] = _mm256_srai_epi32(bot, 10);
        }
    }
    out
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn inv8_8cols_full_avx2(r: [__m256i; 8], shift_12: bool) -> [__m256i; 8] {
    let bias = _mm256_set1_epi32(if shift_12 { 2048 } else { 512 });
    let mut out = [_mm256_setzero_si256(); 8];
    for y in 0..4 {
        let e0 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[0], _mm256_set1_epi32(BASIS8[0][y])),
            _mm256_mullo_epi32(r[2], _mm256_set1_epi32(BASIS8[2][y])),
        );
        let e1 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[4], _mm256_set1_epi32(BASIS8[4][y])),
            _mm256_mullo_epi32(r[6], _mm256_set1_epi32(BASIS8[6][y])),
        );
        let even = _mm256_add_epi32(e0, e1);
        let o0 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[1], _mm256_set1_epi32(BASIS8[1][y])),
            _mm256_mullo_epi32(r[3], _mm256_set1_epi32(BASIS8[3][y])),
        );
        let o1 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[5], _mm256_set1_epi32(BASIS8[5][y])),
            _mm256_mullo_epi32(r[7], _mm256_set1_epi32(BASIS8[7][y])),
        );
        let odd = _mm256_add_epi32(o0, o1);
        let top = _mm256_add_epi32(_mm256_add_epi32(even, odd), bias);
        let bot = _mm256_add_epi32(_mm256_sub_epi32(even, odd), bias);
        if shift_12 {
            out[y] = _mm256_srai_epi32(top, 12);
            out[7 - y] = _mm256_srai_epi32(bot, 12);
        } else {
            out[y] = _mm256_srai_epi32(top, 10);
            out[7 - y] = _mm256_srai_epi32(bot, 10);
        }
    }
    out
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn transpose8x8_avx2(r: &mut [__m256i; 8]) {
    let t0 = _mm256_unpacklo_epi32(r[0], r[1]);
    let t1 = _mm256_unpackhi_epi32(r[0], r[1]);
    let t2 = _mm256_unpacklo_epi32(r[2], r[3]);
    let t3 = _mm256_unpackhi_epi32(r[2], r[3]);
    let t4 = _mm256_unpacklo_epi32(r[4], r[5]);
    let t5 = _mm256_unpackhi_epi32(r[4], r[5]);
    let t6 = _mm256_unpacklo_epi32(r[6], r[7]);
    let t7 = _mm256_unpackhi_epi32(r[6], r[7]);

    let s0 = _mm256_unpacklo_epi64(t0, t2);
    let s1 = _mm256_unpackhi_epi64(t0, t2);
    let s2 = _mm256_unpacklo_epi64(t1, t3);
    let s3 = _mm256_unpackhi_epi64(t1, t3);
    let s4 = _mm256_unpacklo_epi64(t4, t6);
    let s5 = _mm256_unpackhi_epi64(t4, t6);
    let s6 = _mm256_unpacklo_epi64(t5, t7);
    let s7 = _mm256_unpackhi_epi64(t5, t7);

    r[0] = _mm256_permute2x128_si256::<0x20>(s0, s4);
    r[1] = _mm256_permute2x128_si256::<0x20>(s1, s5);
    r[2] = _mm256_permute2x128_si256::<0x20>(s2, s6);
    r[3] = _mm256_permute2x128_si256::<0x20>(s3, s7);
    r[4] = _mm256_permute2x128_si256::<0x31>(s0, s4);
    r[5] = _mm256_permute2x128_si256::<0x31>(s1, s5);
    r[6] = _mm256_permute2x128_si256::<0x31>(s2, s6);
    r[7] = _mm256_permute2x128_si256::<0x31>(s3, s7);
}

#[target_feature(enable = "avx2")]
pub(crate) unsafe fn inverse8_2d_avx2(a: &mut [i32; 64], max_x: usize, max_y: usize) {
    unsafe {
        let ptr = a.as_mut_ptr();
        let mut cols = if max_y < 4 {
            let r = [
                _mm256_loadu_si256(ptr.cast()),
                _mm256_loadu_si256(ptr.add(8).cast()),
                _mm256_loadu_si256(ptr.add(16).cast()),
                _mm256_loadu_si256(ptr.add(24).cast()),
            ];
            inv8_8cols_low4_avx2(r, false)
        } else {
            let r = [
                _mm256_loadu_si256(ptr.cast()),
                _mm256_loadu_si256(ptr.add(8).cast()),
                _mm256_loadu_si256(ptr.add(16).cast()),
                _mm256_loadu_si256(ptr.add(24).cast()),
                _mm256_loadu_si256(ptr.add(32).cast()),
                _mm256_loadu_si256(ptr.add(40).cast()),
                _mm256_loadu_si256(ptr.add(48).cast()),
                _mm256_loadu_si256(ptr.add(56).cast()),
            ];
            inv8_8cols_full_avx2(r, false)
        };
        transpose8x8_avx2(&mut cols);
        let mut out = if max_x < 4 {
            inv8_8cols_low4_avx2([cols[0], cols[1], cols[2], cols[3]], true)
        } else {
            inv8_8cols_full_avx2(cols, true)
        };
        transpose8x8_avx2(&mut out);
        for y in 0..8 {
            _mm256_storeu_si256(ptr.add(y * 8).cast(), out[y]);
        }
    }
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn inv16_8cols_low4_avx2(r: [__m256i; 4], shift_12: bool) -> [__m256i; 16] {
    let bias = _mm256_set1_epi32(if shift_12 { 2048 } else { 512 });
    let mut out = [_mm256_setzero_si256(); 16];
    for y in 0..8 {
        let even = _mm256_add_epi32(
            _mm256_mullo_epi32(r[0], _mm256_set1_epi32(BASIS16[0][y])),
            _mm256_mullo_epi32(r[2], _mm256_set1_epi32(BASIS16[2][y])),
        );
        let odd = _mm256_add_epi32(
            _mm256_mullo_epi32(r[1], _mm256_set1_epi32(BASIS16[1][y])),
            _mm256_mullo_epi32(r[3], _mm256_set1_epi32(BASIS16[3][y])),
        );
        let top = _mm256_add_epi32(_mm256_add_epi32(even, odd), bias);
        let bot = _mm256_add_epi32(_mm256_sub_epi32(even, odd), bias);
        if shift_12 {
            out[y] = _mm256_srai_epi32(top, 12);
            out[15 - y] = _mm256_srai_epi32(bot, 12);
        } else {
            out[y] = _mm256_srai_epi32(top, 10);
            out[15 - y] = _mm256_srai_epi32(bot, 10);
        }
    }
    out
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn inv16_8cols_low8_avx2(r: [__m256i; 8], shift_12: bool) -> [__m256i; 16] {
    let bias = _mm256_set1_epi32(if shift_12 { 2048 } else { 512 });
    let mut out = [_mm256_setzero_si256(); 16];
    for y in 0..8 {
        let e0 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[0], _mm256_set1_epi32(BASIS16[0][y])),
            _mm256_mullo_epi32(r[2], _mm256_set1_epi32(BASIS16[2][y])),
        );
        let e1 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[4], _mm256_set1_epi32(BASIS16[4][y])),
            _mm256_mullo_epi32(r[6], _mm256_set1_epi32(BASIS16[6][y])),
        );
        let even = _mm256_add_epi32(e0, e1);
        let o0 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[1], _mm256_set1_epi32(BASIS16[1][y])),
            _mm256_mullo_epi32(r[3], _mm256_set1_epi32(BASIS16[3][y])),
        );
        let o1 = _mm256_add_epi32(
            _mm256_mullo_epi32(r[5], _mm256_set1_epi32(BASIS16[5][y])),
            _mm256_mullo_epi32(r[7], _mm256_set1_epi32(BASIS16[7][y])),
        );
        let odd = _mm256_add_epi32(o0, o1);
        let top = _mm256_add_epi32(_mm256_add_epi32(even, odd), bias);
        let bot = _mm256_add_epi32(_mm256_sub_epi32(even, odd), bias);
        if shift_12 {
            out[y] = _mm256_srai_epi32(top, 12);
            out[15 - y] = _mm256_srai_epi32(bot, 12);
        } else {
            out[y] = _mm256_srai_epi32(top, 10);
            out[15 - y] = _mm256_srai_epi32(bot, 10);
        }
    }
    out
}

#[inline(always)]
#[target_feature(enable = "avx2")]
unsafe fn inv16_8cols_full_avx2(r: [__m256i; 16], shift_12: bool) -> [__m256i; 16] {
    let bias = _mm256_set1_epi32(if shift_12 { 2048 } else { 512 });
    let mut out = [_mm256_setzero_si256(); 16];
    for y in 0..8 {
        let mut even = _mm256_add_epi32(
            _mm256_mullo_epi32(r[0], _mm256_set1_epi32(BASIS16[0][y])),
            _mm256_mullo_epi32(r[2], _mm256_set1_epi32(BASIS16[2][y])),
        );
        even = _mm256_add_epi32(
            even,
            _mm256_add_epi32(
                _mm256_mullo_epi32(r[4], _mm256_set1_epi32(BASIS16[4][y])),
                _mm256_mullo_epi32(r[6], _mm256_set1_epi32(BASIS16[6][y])),
            ),
        );
        even = _mm256_add_epi32(
            even,
            _mm256_add_epi32(
                _mm256_mullo_epi32(r[8], _mm256_set1_epi32(BASIS16[8][y])),
                _mm256_mullo_epi32(r[10], _mm256_set1_epi32(BASIS16[10][y])),
            ),
        );
        even = _mm256_add_epi32(
            even,
            _mm256_add_epi32(
                _mm256_mullo_epi32(r[12], _mm256_set1_epi32(BASIS16[12][y])),
                _mm256_mullo_epi32(r[14], _mm256_set1_epi32(BASIS16[14][y])),
            ),
        );

        let mut odd = _mm256_add_epi32(
            _mm256_mullo_epi32(r[1], _mm256_set1_epi32(BASIS16[1][y])),
            _mm256_mullo_epi32(r[3], _mm256_set1_epi32(BASIS16[3][y])),
        );
        odd = _mm256_add_epi32(
            odd,
            _mm256_add_epi32(
                _mm256_mullo_epi32(r[5], _mm256_set1_epi32(BASIS16[5][y])),
                _mm256_mullo_epi32(r[7], _mm256_set1_epi32(BASIS16[7][y])),
            ),
        );
        odd = _mm256_add_epi32(
            odd,
            _mm256_add_epi32(
                _mm256_mullo_epi32(r[9], _mm256_set1_epi32(BASIS16[9][y])),
                _mm256_mullo_epi32(r[11], _mm256_set1_epi32(BASIS16[11][y])),
            ),
        );
        odd = _mm256_add_epi32(
            odd,
            _mm256_add_epi32(
                _mm256_mullo_epi32(r[13], _mm256_set1_epi32(BASIS16[13][y])),
                _mm256_mullo_epi32(r[15], _mm256_set1_epi32(BASIS16[15][y])),
            ),
        );
        let top = _mm256_add_epi32(_mm256_add_epi32(even, odd), bias);
        let bot = _mm256_add_epi32(_mm256_sub_epi32(even, odd), bias);
        if shift_12 {
            out[y] = _mm256_srai_epi32(top, 12);
            out[15 - y] = _mm256_srai_epi32(bot, 12);
        } else {
            out[y] = _mm256_srai_epi32(top, 10);
            out[15 - y] = _mm256_srai_epi32(bot, 10);
        }
    }
    out
}

#[target_feature(enable = "avx2")]
pub(crate) unsafe fn inverse16_2d_avx2(a: &mut [i32; 256], max_x: usize, max_y: usize) {
    unsafe {
        let ptr = a.as_mut_ptr();
        let n_groups = if max_x < 8 { 1 } else { 2 };
        for g in 0..n_groups {
            let xoff = g * 8;
            let cols = if max_y < 4 {
                let r = [
                    _mm256_loadu_si256(ptr.add(xoff).cast()),
                    _mm256_loadu_si256(ptr.add(16 + xoff).cast()),
                    _mm256_loadu_si256(ptr.add(32 + xoff).cast()),
                    _mm256_loadu_si256(ptr.add(48 + xoff).cast()),
                ];
                inv16_8cols_low4_avx2(r, false)
            } else if max_y < 8 {
                let mut r = [_mm256_setzero_si256(); 8];
                for ry in 0..8 {
                    r[ry] = _mm256_loadu_si256(ptr.add(ry * 16 + xoff).cast());
                }
                inv16_8cols_low8_avx2(r, false)
            } else {
                let mut r = [_mm256_setzero_si256(); 16];
                for ry in 0..16 {
                    r[ry] = _mm256_loadu_si256(ptr.add(ry * 16 + xoff).cast());
                }
                inv16_8cols_full_avx2(r, false)
            };
            for y in 0..16 {
                _mm256_storeu_si256(ptr.add(y * 16 + xoff).cast(), cols[y]);
            }
        }

        // Row pass: 8 rows at a time via 8x8 transpose!
        for by in (0..16).step_by(8) {
            let mut left = [_mm256_setzero_si256(); 8];
            for k in 0..8 {
                left[k] = _mm256_loadu_si256(ptr.add((by + k) * 16).cast());
            }
            transpose8x8_avx2(&mut left);
            let mut out = if max_x < 4 {
                inv16_8cols_low4_avx2([left[0], left[1], left[2], left[3]], true)
            } else if max_x < 8 {
                inv16_8cols_low8_avx2(left, true)
            } else {
                let mut right = [_mm256_setzero_si256(); 8];
                for k in 0..8 {
                    right[k] = _mm256_loadu_si256(ptr.add((by + k) * 16 + 8).cast());
                }
                transpose8x8_avx2(&mut right);
                inv16_8cols_full_avx2(
                    [
                        left[0], left[1], left[2], left[3], left[4], left[5], left[6], left[7],
                        right[0], right[1], right[2], right[3], right[4], right[5], right[6],
                        right[7],
                    ],
                    true,
                )
            };
            let mut out_l = [
                out[0], out[1], out[2], out[3], out[4], out[5], out[6], out[7],
            ];
            let mut out_r = [
                out[8], out[9], out[10], out[11], out[12], out[13], out[14], out[15],
            ];
            transpose8x8_avx2(&mut out_l);
            transpose8x8_avx2(&mut out_r);
            for k in 0..8 {
                _mm256_storeu_si256(ptr.add((by + k) * 16).cast(), out_l[k]);
                _mm256_storeu_si256(ptr.add((by + k) * 16 + 8).cast(), out_r[k]);
            }
        }
    }
}

#[cfg(feature = "encode")]
#[target_feature(enable = "avx2")]
pub(crate) unsafe fn forward8_2d_avx2(a: &mut [i32; 64]) {
    unsafe {
        let ptr = a.as_mut_ptr();
        let mut r = [_mm256_setzero_si256(); 8];
        for y in 0..8 {
            r[y] = _mm256_loadu_si256(ptr.add(y * 8).cast());
        }
        let fwd_pass = |c: [__m256i; 8], row_pass: bool| -> [__m256i; 8] {
            let sum = [
                _mm256_add_epi32(c[0], c[7]),
                _mm256_add_epi32(c[1], c[6]),
                _mm256_add_epi32(c[2], c[5]),
                _mm256_add_epi32(c[3], c[4]),
            ];
            let diff = [
                _mm256_sub_epi32(c[0], c[7]),
                _mm256_sub_epi32(c[1], c[6]),
                _mm256_sub_epi32(c[2], c[5]),
                _mm256_sub_epi32(c[3], c[4]),
            ];
            let bias = _mm256_set1_epi32(if row_pass { 128 } else { 512 });
            let mut out = [_mm256_setzero_si256(); 8];
            for k in 0..8 {
                let v = if k % 2 == 0 { &sum } else { &diff };
                let b = BASIS8[k];
                let d0 = _mm256_add_epi32(
                    _mm256_mullo_epi32(v[0], _mm256_set1_epi32(b[0])),
                    _mm256_mullo_epi32(v[1], _mm256_set1_epi32(b[1])),
                );
                let d1 = _mm256_add_epi32(
                    _mm256_mullo_epi32(v[2], _mm256_set1_epi32(b[2])),
                    _mm256_mullo_epi32(v[3], _mm256_set1_epi32(b[3])),
                );
                let dot = _mm256_add_epi32(_mm256_add_epi32(d0, d1), bias);
                out[k] = if row_pass {
                    _mm256_srai_epi32(dot, 8)
                } else {
                    _mm256_srai_epi32(dot, 10)
                };
            }
            out
        };
        transpose8x8_avx2(&mut r);
        let mut mid = fwd_pass(r, true);
        transpose8x8_avx2(&mut mid);
        let fin = fwd_pass(mid, false);
        for y in 0..8 {
            _mm256_storeu_si256(ptr.add(y * 8).cast(), fin[y]);
        }
    }
}

#[cfg(feature = "encode")]
#[target_feature(enable = "avx2")]
pub(crate) unsafe fn forward16_2d_avx2(a: &mut [i32; 256]) {
    unsafe {
        let ptr = a.as_mut_ptr();
        let fwd_pass = |c: [__m256i; 16], row_pass: bool| -> [__m256i; 16] {
            let mut sum = [_mm256_setzero_si256(); 8];
            let mut diff = [_mm256_setzero_si256(); 8];
            for i in 0..8 {
                sum[i] = _mm256_add_epi32(c[i], c[15 - i]);
                diff[i] = _mm256_sub_epi32(c[i], c[15 - i]);
            }
            let bias = _mm256_set1_epi32(if row_pass { 128 } else { 512 });
            let mut out = [_mm256_setzero_si256(); 16];
            for k in 0..16 {
                let v = if k % 2 == 0 { &sum } else { &diff };
                let b = BASIS16[k];
                let mut dot = _mm256_add_epi32(
                    _mm256_mullo_epi32(v[0], _mm256_set1_epi32(b[0])),
                    _mm256_mullo_epi32(v[1], _mm256_set1_epi32(b[1])),
                );
                dot = _mm256_add_epi32(
                    dot,
                    _mm256_add_epi32(
                        _mm256_mullo_epi32(v[2], _mm256_set1_epi32(b[2])),
                        _mm256_mullo_epi32(v[3], _mm256_set1_epi32(b[3])),
                    ),
                );
                dot = _mm256_add_epi32(
                    dot,
                    _mm256_add_epi32(
                        _mm256_mullo_epi32(v[4], _mm256_set1_epi32(b[4])),
                        _mm256_mullo_epi32(v[5], _mm256_set1_epi32(b[5])),
                    ),
                );
                dot = _mm256_add_epi32(
                    dot,
                    _mm256_add_epi32(
                        _mm256_mullo_epi32(v[6], _mm256_set1_epi32(b[6])),
                        _mm256_mullo_epi32(v[7], _mm256_set1_epi32(b[7])),
                    ),
                );
                dot = _mm256_add_epi32(dot, bias);
                out[k] = if row_pass {
                    _mm256_srai_epi32(dot, 8)
                } else {
                    _mm256_srai_epi32(dot, 10)
                };
            }
            out
        };
        let mut tmp = [0i32; 256];
        let tp = tmp.as_mut_ptr();
        for by in (0..16).step_by(8) {
            let mut l = [_mm256_setzero_si256(); 8];
            let mut r = [_mm256_setzero_si256(); 8];
            for k in 0..8 {
                l[k] = _mm256_loadu_si256(ptr.add((by + k) * 16).cast());
                r[k] = _mm256_loadu_si256(ptr.add((by + k) * 16 + 8).cast());
            }
            transpose8x8_avx2(&mut l);
            transpose8x8_avx2(&mut r);
            let res = fwd_pass(
                [
                    l[0], l[1], l[2], l[3], l[4], l[5], l[6], l[7], r[0], r[1], r[2], r[3], r[4],
                    r[5], r[6], r[7],
                ],
                true,
            );
            for k in 0..16 {
                _mm256_storeu_si256(tp.add(k * 16 + by).cast(), res[k]);
            }
        }
        for bx in (0..16).step_by(8) {
            let mut l = [_mm256_setzero_si256(); 8];
            let mut r = [_mm256_setzero_si256(); 8];
            for k in 0..8 {
                l[k] = _mm256_loadu_si256(tp.add((bx + k) * 16).cast());
                r[k] = _mm256_loadu_si256(tp.add((bx + k) * 16 + 8).cast());
            }
            transpose8x8_avx2(&mut l);
            transpose8x8_avx2(&mut r);
            let res = fwd_pass(
                [
                    l[0], l[1], l[2], l[3], l[4], l[5], l[6], l[7], r[0], r[1], r[2], r[3], r[4],
                    r[5], r[6], r[7],
                ],
                false,
            );
            for y in 0..16 {
                _mm256_storeu_si256(ptr.add(y * 16 + bx).cast(), res[y]);
            }
        }
    }
}

#[cfg(feature = "encode")]
#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn hadamard4_satd_sse41(diff: &[i32; 16]) -> i32 {
    unsafe {
        let p = diff.as_ptr();
        let mut r0 = _mm_loadu_si128(p.cast());
        let mut r1 = _mm_loadu_si128(p.add(4).cast());
        let mut r2 = _mm_loadu_si128(p.add(8).cast());
        let mut r3 = _mm_loadu_si128(p.add(12).cast());

        let s0 = _mm_add_epi32(r0, r1);
        let s1 = _mm_sub_epi32(r0, r1);
        let s2 = _mm_add_epi32(r2, r3);
        let s3 = _mm_sub_epi32(r2, r3);
        r0 = _mm_add_epi32(s0, s2);
        r1 = _mm_add_epi32(s1, s3);
        r2 = _mm_sub_epi32(s0, s2);
        r3 = _mm_sub_epi32(s1, s3);

        transpose4x4_sse(&mut r0, &mut r1, &mut r2, &mut r3);

        let t0 = _mm_add_epi32(r0, r1);
        let t1 = _mm_sub_epi32(r0, r1);
        let t2 = _mm_add_epi32(r2, r3);
        let t3 = _mm_sub_epi32(r2, r3);
        let a0 = _mm_abs_epi32(_mm_add_epi32(t0, t2));
        let a1 = _mm_abs_epi32(_mm_add_epi32(t1, t3));
        let a2 = _mm_abs_epi32(_mm_sub_epi32(t0, t2));
        let a3 = _mm_abs_epi32(_mm_sub_epi32(t1, t3));
        let sum4 = _mm_add_epi32(_mm_add_epi32(a0, a1), _mm_add_epi32(a2, a3));
        let sum2 = _mm_add_epi32(sum4, _mm_shuffle_epi32::<0b01_00_11_10>(sum4));
        let sum1 = _mm_add_epi32(sum2, _mm_shuffle_epi32::<0b10_11_00_01>(sum2));
        (_mm_cvtsi128_si32(sum1) + 2) >> 2
    }
}

#[cfg(feature = "encode")]
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "sse4.1")]
pub(crate) unsafe fn sad_block_ycocg_sse41(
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
    if bw != 16 {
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
        let zero = _mm_setzero_si128();
        let bias = _mm_set1_epi8(-128i8);
        let mut acc_y = zero;
        let mut acc_c = zero;
        for j in 0..bh {
            let s = j * src_stride;
            let p = j * prev_stride;
            let sy = _mm_loadu_si128(src_y.as_ptr().add(s).cast());
            let py = _mm_loadu_si128(prev_y.as_ptr().add(p).cast());
            acc_y = _mm_add_epi64(acc_y, _mm_sad_epu8(sy, py));

            let sco = _mm_xor_si128(_mm_loadu_si128(src_co.as_ptr().add(s).cast()), bias);
            let pco = _mm_xor_si128(_mm_loadu_si128(prev_co.as_ptr().add(p).cast()), bias);
            let scg = _mm_xor_si128(_mm_loadu_si128(src_cg.as_ptr().add(s).cast()), bias);
            let pcg = _mm_xor_si128(_mm_loadu_si128(prev_cg.as_ptr().add(p).cast()), bias);
            let dco = _mm_sub_epi8(_mm_max_epu8(sco, pco), _mm_min_epu8(sco, pco));
            let dcg = _mm_sub_epi8(_mm_max_epu8(scg, pcg), _mm_min_epu8(scg, pcg));
            let lo = _mm_srli_epi16(
                _mm_add_epi16(_mm_unpacklo_epi8(dco, zero), _mm_unpacklo_epi8(dcg, zero)),
                1,
            );
            let hi = _mm_srli_epi16(
                _mm_add_epi16(_mm_unpackhi_epi8(dco, zero), _mm_unpackhi_epi8(dcg, zero)),
                1,
            );
            acc_c = _mm_add_epi64(acc_c, _mm_sad_epu8(_mm_packus_epi16(lo, hi), zero));
        }
        let tot = _mm_add_epi64(acc_y, acc_c);
        (_mm_cvtsi128_si64(tot) + _mm_extract_epi64::<1>(tot)) as i32
    }
}
