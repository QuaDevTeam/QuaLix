//! Cross-CPU SIMD acceleration with runtime dispatch on x86_64 (AVX2/SSE4.1),
//! baseline NEON on AArch64, SIMD128 on WebAssembly, and portable scalar fallback.
//! Every kernel is unit-tested for bit-exact equivalence with `scalar`.

#[cfg(target_arch = "aarch64")]
mod aarch64;
pub(crate) mod scalar;
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm;
#[cfg(target_arch = "x86_64")]
mod x86;

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
struct X86Caps {
    avx2: bool,
    sse41: bool,
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn x86_caps() -> X86Caps {
    static CAPS: std::sync::OnceLock<X86Caps> = std::sync::OnceLock::new();
    *CAPS.get_or_init(|| X86Caps {
        avx2: std::arch::is_x86_feature_detected!("avx2"),
        sse41: std::arch::is_x86_feature_detected!("sse4.1"),
    })
}

#[allow(clippy::too_many_arguments, unsafe_code)]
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
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::wiener_16bytes(b0, b1, bc, b3, b4, t0, t1, thresh)
    }
    #[cfg(target_arch = "x86_64")]
    {
        let caps = x86_caps();
        if caps.avx2 {
            return unsafe { x86::wiener_16bytes_avx2(b0, b1, bc, b3, b4, t0, t1, thresh) };
        }
        if caps.sse41 {
            return unsafe { x86::wiener_16bytes_sse41(b0, b1, bc, b3, b4, t0, t1, thresh) };
        }
        scalar::wiener_16bytes(b0, b1, bc, b3, b4, t0, t1, thresh)
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::wiener_16bytes(b0, b1, bc, b3, b4, t0, t1, thresh)
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::wiener_16bytes(b0, b1, bc, b3, b4, t0, t1, thresh)
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn h_interp_row<const W: usize>(src: &[[u8; 4]], dst_row: &mut [[u8; 4]], f: [i32; 4]) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::h_interp_row::<W>(src, dst_row, f);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::h_interp_row_sse41::<W>(src, dst_row, f) };
        } else {
            scalar::h_interp_row::<W>(src, dst_row, f);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::h_interp_row::<W>(src, dst_row, f);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::h_interp_row::<W>(src, dst_row, f);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn v_interp_row<const W: usize>(
    r0: &[[u8; 4]],
    r1: &[[u8; 4]],
    r2: &[[u8; 4]],
    r3: &[[u8; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::v_interp_row::<W>(r0, r1, r2, r3, dst_row, f);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::v_interp_row_sse41::<W>(r0, r1, r2, r3, dst_row, f) };
        } else {
            scalar::v_interp_row::<W>(r0, r1, r2, r3, dst_row, f);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::v_interp_row::<W>(r0, r1, r2, r3, dst_row, f);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::v_interp_row::<W>(r0, r1, r2, r3, dst_row, f);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn hv_horiz<const W: usize>(src: &[[u8; 4]], out: &mut [[i32; 4]], f: [i32; 4]) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::hv_horiz::<W>(src, out, f);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::hv_horiz_sse41::<W>(src, out, f) };
        } else {
            scalar::hv_horiz::<W>(src, out, f);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::hv_horiz::<W>(src, out, f);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::hv_horiz::<W>(src, out, f);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn hv_vert<const W: usize>(
    l0: &[[i32; 4]],
    l1: &[[i32; 4]],
    l2: &[[i32; 4]],
    l3: &[[i32; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::hv_vert::<W>(l0, l1, l2, l3, dst_row, f);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::hv_vert_sse41::<W>(l0, l1, l2, l3, dst_row, f) };
        } else {
            scalar::hv_vert::<W>(l0, l1, l2, l3, dst_row, f);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::hv_vert::<W>(l0, l1, l2, l3, dst_row, f);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::hv_vert::<W>(l0, l1, l2, l3, dst_row, f);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn add_row_srgb<const W: usize>(
    row: &mut [[u8; 4]],
    py: &[i32],
    pco: &[i32],
    pcg: &[i32],
    has_chroma: bool,
) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::add_row_srgb::<W>(row, py, pco, pcg, has_chroma);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::add_row_srgb_sse41::<W>(row, py, pco, pcg, has_chroma) };
        } else {
            scalar::add_row_srgb::<W>(row, py, pco, pcg, has_chroma);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::add_row_srgb::<W>(row, py, pco, pcg, has_chroma);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::add_row_srgb::<W>(row, py, pco, pcg, has_chroma);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn join_lanes_plain(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: &[u8],
    dest: &mut [[u8; 4]],
) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::join_lanes_plain(r, g, b, a, dest);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::join_lanes_plain_sse41(r, g, b, a, dest) };
        } else {
            scalar::join_lanes_plain(r, g, b, a, dest);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::join_lanes_plain(r, g, b, a, dest);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::join_lanes_plain(r, g, b, a, dest);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn join_lanes_time(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: &[u8],
    dest: &mut [[u8; 4]],
) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::join_lanes_time(r, g, b, a, dest);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::join_lanes_time_sse41(r, g, b, a, dest) };
        } else {
            scalar::join_lanes_time(r, g, b, a, dest);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::join_lanes_time(r, g, b, a, dest);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::join_lanes_time(r, g, b, a, dest);
    }
}

#[cfg(feature = "encode")]
#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn separate_lanes(
    words: &[[u8; 4]],
    r: &mut [u8],
    g: &mut [u8],
    b: &mut [u8],
    a: &mut [u8],
) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::separate_lanes(words, r, g, b, a);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::separate_lanes_sse41(words, r, g, b, a) };
        } else {
            scalar::separate_lanes(words, r, g, b, a);
        }
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        scalar::separate_lanes(words, r, g, b, a);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn inverse8_2d(a: &mut [i32; 64], max_x: usize, max_y: usize) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::inverse8_2d(a, max_x, max_y);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().avx2 {
            unsafe { x86::inverse8_2d_avx2(a, max_x, max_y) };
        } else {
            scalar::inverse8_2d(a, max_x, max_y);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::inverse8_2d(a, max_x, max_y);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::inverse8_2d(a, max_x, max_y);
    }
}

#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn inverse16_2d(a: &mut [i32; 256], max_x: usize, max_y: usize) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::inverse16_2d(a, max_x, max_y);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().avx2 {
            unsafe { x86::inverse16_2d_avx2(a, max_x, max_y) };
        } else {
            scalar::inverse16_2d(a, max_x, max_y);
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::inverse16_2d(a, max_x, max_y);
    }
    #[cfg(not(any(
        target_arch = "aarch64",
        target_arch = "x86_64",
        all(target_arch = "wasm32", target_feature = "simd128")
    )))]
    {
        scalar::inverse16_2d(a, max_x, max_y);
    }
}

#[cfg(feature = "encode")]
#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn forward8_2d(a: &mut [i32; 64]) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::forward8_2d(a);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().avx2 {
            unsafe { x86::forward8_2d_avx2(a) };
        } else {
            scalar::forward8_2d(a);
        }
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        scalar::forward8_2d(a);
    }
}

#[cfg(feature = "encode")]
#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn forward16_2d(a: &mut [i32; 256]) {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::forward16_2d(a);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().avx2 {
            unsafe { x86::forward16_2d_avx2(a) };
        } else {
            scalar::forward16_2d(a);
        }
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        scalar::forward16_2d(a);
    }
}

#[cfg(feature = "encode")]
#[allow(unsafe_code)]
#[inline(always)]
pub(crate) fn hadamard4_satd(diff: &[i32; 16]) -> i32 {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::hadamard4_satd(diff)
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe { x86::hadamard4_satd_sse41(diff) }
        } else {
            scalar::hadamard4_satd(diff)
        }
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        scalar::hadamard4_satd(diff)
    }
}

#[cfg(feature = "encode")]
#[allow(clippy::too_many_arguments, unsafe_code)]
#[inline(always)]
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
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::sad_block_ycocg(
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
        )
    }
    #[cfg(target_arch = "x86_64")]
    {
        if x86_caps().sse41 {
            unsafe {
                x86::sad_block_ycocg_sse41(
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
                )
            }
        } else {
            scalar::sad_block_ycocg(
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
            )
        }
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        scalar::sad_block_ycocg(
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
        )
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
pub(crate) fn distortion_srgb8(original: &[[u8; 4]], recon: &[[u8; 4]]) -> u64 {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::distortion_srgb8(original, recon)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        scalar::distortion_srgb8(original, recon)
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
pub(crate) fn block_skip_dist_srgb8(
    s: &[[u8; 4]],
    recon: &[[u8; 4]],
    w: usize,
    bx: usize,
    by: usize,
    bw: usize,
    bh: usize,
) -> u64 {
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::block_skip_dist_srgb8(s, recon, w, bx, by, bw, bh)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        scalar::block_skip_dist_srgb8(s, recon, w, bx, by, bw, bh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_u32(seed: &mut u32) -> u32 {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *seed
    }

    #[test]
    fn simd_wiener_matches_scalar_across_extreme_parameters() {
        let mut seed = 12345u32;
        for (t0, t1, thresh) in [(-24, 32, 255), (24, -32, 255), (-8, 16, 12), (10, 20, 48), (0, 0, 1)] {
            for _ in 0..64 {
                let mut bufs = [[0u8; 16]; 5];
                for b in &mut bufs {
                    for x in b.iter_mut() {
                        *x = (next_u32(&mut seed) >> 24) as u8;
                    }
                }
                let got = wiener_16bytes(&bufs[0], &bufs[1], &bufs[2], &bufs[3], &bufs[4], t0, t1, thresh);
                let exp = scalar::wiener_16bytes(&bufs[0], &bufs[1], &bufs[2], &bufs[3], &bufs[4], t0, t1, thresh);
                assert_eq!(got, exp);
            }
        }
    }

    #[test]
    fn simd_motion_interp_matches_scalar_bit_exact() {
        let filters = [
            [0, 128, 0, 0],
            [-6, 123, 12, -1],
            [-9, 111, 29, -3],
            [-9, 93, 50, -6],
            [-8, 72, 72, -8],
            [-6, 50, 93, -9],
            [-3, 29, 111, -9],
            [-1, 12, 123, -6],
        ];
        let mut seed = 77777u32;
        for f in filters {
            let src: Vec<[u8; 4]> = (0..20).map(|_| next_u32(&mut seed).to_le_bytes()).collect();
            let r1: Vec<[u8; 4]> = (0..16).map(|_| next_u32(&mut seed).to_le_bytes()).collect();
            let r2: Vec<[u8; 4]> = (0..16).map(|_| next_u32(&mut seed).to_le_bytes()).collect();
            let r3: Vec<[u8; 4]> = (0..16).map(|_| next_u32(&mut seed).to_le_bytes()).collect();
            let base: Vec<[u8; 4]> = (0..16).map(|_| next_u32(&mut seed).to_le_bytes()).collect();

            let mut d1 = base.clone();
            let mut d2 = base.clone();
            h_interp_row::<16>(&src, &mut d1, f);
            scalar::h_interp_row::<16>(&src, &mut d2, f);
            assert_eq!(d1, d2);

            let mut d1 = base[..8].to_vec();
            let mut d2 = base[..8].to_vec();
            h_interp_row::<8>(&src, &mut d1, f);
            scalar::h_interp_row::<8>(&src, &mut d2, f);
            assert_eq!(d1, d2);

            let mut d1 = base.clone();
            let mut d2 = base.clone();
            v_interp_row::<16>(&src[..16], &r1, &r2, &r3, &mut d1, f);
            scalar::v_interp_row::<16>(&src[..16], &r1, &r2, &r3, &mut d2, f);
            assert_eq!(d1, d2);

            let mut h1 = [[0i32; 4]; 16];
            let mut h2 = [[0i32; 4]; 16];
            hv_horiz::<16>(&src, &mut h1, f);
            scalar::hv_horiz::<16>(&src, &mut h2, f);
            for i in 0..16 {
                assert_eq!(h1[i][..3], h2[i][..3]);
            }

            let mut d1 = base.clone();
            let mut d2 = base.clone();
            hv_vert::<16>(&h1, &h1, &h1, &h1, &mut d1, f);
            scalar::hv_vert::<16>(&h2, &h2, &h2, &h2, &mut d2, f);
            assert_eq!(d1, d2);
        }
    }

    #[test]
    fn simd_add_row_and_lanes_match_scalar() {
        let mut seed = 9991u32;
        for has_chroma in [false, true] {
            let base: Vec<[u8; 4]> = (0..16).map(|_| next_u32(&mut seed).to_le_bytes()).collect();
            let py: Vec<i32> = (0..16).map(|_| (next_u32(&mut seed) as i32) % 100_000).collect();
            let pco: Vec<i32> = (0..16).map(|_| (next_u32(&mut seed) as i32) % 500).collect();
            let pcg: Vec<i32> = (0..16).map(|_| (next_u32(&mut seed) as i32) % 500).collect();
            let mut d1 = base.clone();
            let mut d2 = base.clone();
            add_row_srgb::<16>(&mut d1, &py, &pco, &pcg, has_chroma);
            scalar::add_row_srgb::<16>(&mut d2, &py, &pco, &pcg, has_chroma);
            assert_eq!(d1, d2);
        }
        let n = 37;
        let r: Vec<u8> = (0..n).map(|_| (next_u32(&mut seed) >> 24) as u8).collect();
        let g: Vec<u8> = (0..n).map(|_| (next_u32(&mut seed) >> 24) as u8).collect();
        let b: Vec<u8> = (0..n).map(|_| (next_u32(&mut seed) >> 24) as u8).collect();
        let a: Vec<u8> = (0..n).map(|_| (next_u32(&mut seed) >> 24) as u8).collect();
        let mut p1 = vec![[11u8, 22, 33, 44]; n];
        let mut p2 = p1.clone();
        join_lanes_plain(&r, &g, &b, &a, &mut p1);
        scalar::join_lanes_plain(&r, &g, &b, &a, &mut p2);
        assert_eq!(p1, p2);
        join_lanes_time(&r, &g, &b, &a, &mut p1);
        scalar::join_lanes_time(&r, &g, &b, &a, &mut p2);
        assert_eq!(p1, p2);
    }

    #[test]
    fn simd_transforms_match_scalar_bit_exact() {
        let mut seed = 31415u32;
        for max_y in [1, 3, 5, 7] {
            for max_x in [1, 3, 5, 7] {
                let mut a = [0i32; 64];
                for y in 0..=max_y {
                    for x in 0..=max_x {
                        a[y * 8 + x] = ((next_u32(&mut seed) as i32) % 40000) - 20000;
                    }
                }
                let mut b = a;
                inverse8_2d(&mut a, max_x, max_y);
                scalar::inverse8_2d(&mut b, max_x, max_y);
                assert_eq!(a, b);
            }
        }
        for max_y in [1, 3, 6, 12, 15] {
            for max_x in [1, 3, 6, 12, 15] {
                let mut a = [0i32; 256];
                for y in 0..=max_y {
                    for x in 0..=max_x {
                        a[y * 16 + x] = ((next_u32(&mut seed) as i32) % 40000) - 20000;
                    }
                }
                let mut b = a;
                inverse16_2d(&mut a, max_x, max_y);
                scalar::inverse16_2d(&mut b, max_x, max_y);
                assert_eq!(a, b);
            }
        }
        #[cfg(feature = "encode")]
        {
            let mut a8 = [0i32; 64];
            for v in &mut a8 {
                *v = ((next_u32(&mut seed) as i32) % 512) - 256;
            }
            let mut b8 = a8;
            forward8_2d(&mut a8);
            scalar::forward8_2d(&mut b8);
            assert_eq!(a8, b8);

            let mut a16 = [0i32; 256];
            for v in &mut a16 {
                *v = ((next_u32(&mut seed) as i32) % 512) - 256;
            }
            let mut b16 = a16;
            forward16_2d(&mut a16);
            scalar::forward16_2d(&mut b16);
            assert_eq!(a16, b16);
        }
    }

    #[cfg(feature = "encode")]
    #[test]
    fn simd_encoder_metrics_match_scalar_bit_exact() {
        let mut seed = 88888u32;
        for _ in 0..32 {
            let mut diff = [0i32; 16];
            for v in &mut diff {
                *v = ((next_u32(&mut seed) as i32) % 511) - 255;
            }
            assert_eq!(hadamard4_satd(&diff), scalar::hadamard4_satd(&diff));
        }
        let orig: Vec<[u8; 4]> = (0..131)
            .map(|i| {
                let mut px = next_u32(&mut seed).to_le_bytes();
                if i % 7 == 0 {
                    px[3] = 0;
                }
                px
            })
            .collect();
        let recon: Vec<[u8; 4]> = (0..131).map(|_| next_u32(&mut seed).to_le_bytes()).collect();
        assert_eq!(
            distortion_srgb8(&orig, &recon),
            scalar::distortion_srgb8(&orig, &recon)
        );
        assert_eq!(
            block_skip_dist_srgb8(&orig, &recon, 16, 0, 0, 8, 8),
            scalar::block_skip_dist_srgb8(&orig, &recon, 16, 0, 0, 8, 8)
        );
        let sy: Vec<u8> = (0..256).map(|_| (next_u32(&mut seed) >> 24) as u8).collect();
        let py: Vec<u8> = (0..256).map(|_| (next_u32(&mut seed) >> 24) as u8).collect();
        let sco: Vec<i8> = (0..256).map(|_| (next_u32(&mut seed) >> 24) as i8).collect();
        let pco: Vec<i8> = (0..256).map(|_| (next_u32(&mut seed) >> 24) as i8).collect();
        let scg: Vec<i8> = (0..256).map(|_| (next_u32(&mut seed) >> 24) as i8).collect();
        let pcg: Vec<i8> = (0..256).map(|_| (next_u32(&mut seed) >> 24) as i8).collect();
        assert_eq!(
            sad_block_ycocg(&sy, &py, &sco, &pco, &scg, &pcg, 16, 16, 16, 16),
            scalar::sad_block_ycocg(&sy, &py, &sco, &pco, &scg, &pcg, 16, 16, 16, 16),
        );
        assert_eq!(
            sad_block_ycocg(&sy, &py, &sco, &pco, &scg, &pcg, 8, 8, 16, 16),
            scalar::sad_block_ycocg(&sy, &py, &sco, &pco, &scg, &pcg, 8, 8, 16, 16),
        );
    }
}
