//! Portable scalar reference implementations for every SIMD kernel.
//! All architecture-specific SIMD backends are tested to be bit-exact against these.
#![allow(dead_code)]

pub(crate) const BASIS8: [[i32; 4]; 8] = [
    [362, 362, 362, 362],
    [502, 426, 284, 100],
    [473, 196, -196, -473],
    [426, -100, -502, -284],
    [362, -362, -362, 362],
    [284, -502, 100, 426],
    [196, -473, 473, -196],
    [100, -284, 426, -502],
];

pub(crate) const BASIS16: [[i32; 8]; 16] = [
    [256, 256, 256, 256, 256, 256, 256, 256],
    [360, 346, 319, 280, 230, 171, 105, 35],
    [355, 301, 201, 71, -71, -201, -301, -355],
    [346, 230, 35, -171, -319, -360, -280, -105],
    [334, 139, -139, -334, -334, -139, 139, 334],
    [319, 35, -280, -346, -105, 230, 360, 171],
    [301, -71, -355, -201, 201, 355, 71, -301],
    [280, -171, -346, 35, 360, 105, -319, -230],
    [256, -256, -256, 256, 256, -256, -256, 256],
    [230, -319, -105, 360, -35, -346, 171, 280],
    [201, -355, 71, 301, -301, -71, 355, -201],
    [171, -360, 230, 105, -346, 280, 35, -319],
    [139, -334, 334, -139, -139, 334, -334, 139],
    [105, -280, 360, -319, 171, 35, -230, 346],
    [71, -201, 301, -355, 355, -301, 201, -71],
    [35, -105, 171, -230, 280, -319, 346, -360],
];

#[inline(always)]
fn rounded(v: i32) -> i32 {
    (v + 512) >> 10
}

#[cfg(feature = "encode")]
#[inline(always)]
fn rounded_q8(v: i32) -> i32 {
    (v + 128) >> 8
}

#[inline(always)]
fn rounded_q12(v: i32) -> i32 {
    (v + 2048) >> 12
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
    let mut res = [0u8; 16];
    for k in 0..16 {
        let cv = i16::from(bc[k]);
        let mut d0 = i16::from(b0[k]) - cv;
        if d0.abs() > thresh {
            d0 = 0;
        }
        let mut d4 = i16::from(b4[k]) - cv;
        if d4.abs() > thresh {
            d4 = 0;
        }
        let mut d1 = i16::from(b1[k]) - cv;
        if d1.abs() > thresh {
            d1 = 0;
        }
        let mut d3 = i16::from(b3[k]) - cv;
        if d3.abs() > thresh {
            d3 = 0;
        }
        res[k] = (cv + ((t0 * (d0 + d4) + t1 * (d1 + d3) + 64) >> 7)).clamp(0, 255) as u8;
    }
    res[3] = bc[3];
    res[7] = bc[7];
    res[11] = bc[11];
    res[15] = bc[15];
    res
}

pub(crate) fn h_interp_row<const W: usize>(src: &[[u8; 4]], dst_row: &mut [[u8; 4]], f: [i32; 4]) {
    let s = &src[..W + 3];
    let row = &mut dst_row[..W];
    for i in 0..W {
        let (p0, p1, p2, p3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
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
}

pub(crate) fn v_interp_row<const W: usize>(
    r0: &[[u8; 4]],
    r1: &[[u8; 4]],
    r2: &[[u8; 4]],
    r3: &[[u8; 4]],
    dst_row: &mut [[u8; 4]],
    f: [i32; 4],
) {
    let (r0, r1, r2, r3) = (&r0[..W], &r1[..W], &r2[..W], &r3[..W]);
    let row = &mut dst_row[..W];
    for i in 0..W {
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
}

pub(crate) fn hv_horiz<const W: usize>(src: &[[u8; 4]], out: &mut [[i32; 4]], f: [i32; 4]) {
    let s = &src[..W + 3];
    for (i, dst) in out[..W].iter_mut().enumerate() {
        let (p0, p1, p2, p3) = (s[i], s[i + 1], s[i + 2], s[i + 3]);
        *dst = [
            i32::from(p0[0]) * f[0]
                + i32::from(p1[0]) * f[1]
                + i32::from(p2[0]) * f[2]
                + i32::from(p3[0]) * f[3],
            i32::from(p0[1]) * f[0]
                + i32::from(p1[1]) * f[1]
                + i32::from(p2[1]) * f[2]
                + i32::from(p3[1]) * f[3],
            i32::from(p0[2]) * f[0]
                + i32::from(p1[2]) * f[1]
                + i32::from(p2[2]) * f[2]
                + i32::from(p3[2]) * f[3],
            0,
        ];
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
    let (l0, l1, l2, l3) = (&l0[..W], &l1[..W], &l2[..W], &l3[..W]);
    let row = &mut dst_row[..W];
    for i in 0..W {
        let (a0, a1, a2, a3) = (l0[i], l1[i], l2[i], l3[i]);
        row[i] = [
            ((a0[0] * f[0] + a1[0] * f[1] + a2[0] * f[2] + a3[0] * f[3] + 8192) >> 14)
                .clamp(0, 255) as u8,
            ((a0[1] * f[0] + a1[1] * f[1] + a2[1] * f[2] + a3[1] * f[3] + 8192) >> 14)
                .clamp(0, 255) as u8,
            ((a0[2] * f[0] + a1[2] * f[1] + a2[2] * f[2] + a3[2] * f[3] + 8192) >> 14)
                .clamp(0, 255) as u8,
            row[i][3],
        ];
    }
}

pub(crate) fn add_row_srgb<const W: usize>(
    row: &mut [[u8; 4]],
    py: &[i32],
    pco: &[i32],
    pcg: &[i32],
    has_chroma: bool,
) {
    let row = &mut row[..W];
    let py = &py[..W];
    let pco = &pco[..W];
    let pcg = &pcg[..W];
    if has_chroma {
        for i in 0..W {
            let dst = &mut row[i];
            let l = py[i];
            let (co, cg) = (pco[i], pcg[i]);
            let t = l - (cg >> 1);
            let bl = t - (co >> 1);
            *dst = [
                (i32::from(dst[0]) + bl + co).clamp(0, 255) as u8,
                (i32::from(dst[1]) + t + cg).clamp(0, 255) as u8,
                (i32::from(dst[2]) + bl).clamp(0, 255) as u8,
                dst[3],
            ];
        }
    } else {
        for i in 0..W {
            let dst = &mut row[i];
            let l = py[i];
            *dst = [
                (i32::from(dst[0]) + l).clamp(0, 255) as u8,
                (i32::from(dst[1]) + l).clamp(0, 255) as u8,
                (i32::from(dst[2]) + l).clamp(0, 255) as u8,
                dst[3],
            ];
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
    for (i, p) in dest.iter_mut().enumerate() {
        *p = [r[i], g[i], b[i], a[i]];
    }
}

pub(crate) fn join_lanes_time(
    r: &[u8],
    g: &[u8],
    b: &[u8],
    a: &[u8],
    dest: &mut [[u8; 4]],
) {
    for (i, p) in dest.iter_mut().enumerate() {
        let old = u32::from_le_bytes(*p);
        let d = u32::from_le_bytes([r[i], g[i], b[i], a[i]]);
        *p = old.wrapping_add(d).to_le_bytes();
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
    for (i, p) in words.iter().enumerate() {
        r[i] = p[0];
        g[i] = p[1];
        b[i] = p[2];
        a[i] = p[3];
    }
}

#[inline(always)]
fn inverse_line8(a: [i32; 8], row_pass: bool) -> [i32; 8] {
    let mut v = [0; 8];
    for x in 0..4 {
        let e = BASIS8[0][x] * a[0]
            + BASIS8[2][x] * a[2]
            + BASIS8[4][x] * a[4]
            + BASIS8[6][x] * a[6];
        let o = BASIS8[1][x] * a[1]
            + BASIS8[3][x] * a[3]
            + BASIS8[5][x] * a[5]
            + BASIS8[7][x] * a[7];
        if row_pass {
            v[x] = rounded_q12(e + o);
            v[7 - x] = rounded_q12(e - o);
        } else {
            v[x] = rounded(e + o);
            v[7 - x] = rounded(e - o);
        }
    }
    v
}

#[inline(always)]
fn inverse8_low4(a: [i32; 4], row_pass: bool) -> [i32; 8] {
    let mut out = [0; 8];
    for x in 0..4 {
        let even = BASIS8[0][x] * a[0] + BASIS8[2][x] * a[2];
        let odd = BASIS8[1][x] * a[1] + BASIS8[3][x] * a[3];
        if row_pass {
            out[x] = rounded_q12(even + odd);
            out[7 - x] = rounded_q12(even - odd);
        } else {
            out[x] = rounded(even + odd);
            out[7 - x] = rounded(even - odd);
        }
    }
    out
}

pub(crate) fn inverse8_2d(a: &mut [i32; 64], max_x: usize, max_y: usize) {
    let col_w = if max_x < 4 { 4 } else { 8 };
    if max_y < 4 {
        let mut r = [[0i32; 8]; 4];
        for ry in 0..4 {
            r[ry][..=max_x].copy_from_slice(&a[ry * 8..ry * 8 + max_x + 1]);
        }
        for y in 0..4 {
            let (b0, b1, b2, b3) = (BASIS8[0][y], BASIS8[1][y], BASIS8[2][y], BASIS8[3][y]);
            for x in 0..col_w {
                let even = b0 * r[0][x] + b2 * r[2][x];
                let odd = b1 * r[1][x] + b3 * r[3][x];
                a[y * 8 + x] = rounded(even + odd);
                a[(7 - y) * 8 + x] = rounded(even - odd);
            }
        }
    } else {
        let mut r = [[0i32; 8]; 8];
        for ry in 0..8 {
            r[ry][..=max_x].copy_from_slice(&a[ry * 8..ry * 8 + max_x + 1]);
        }
        for y in 0..4 {
            let (b0, b2, b4, b6) = (BASIS8[0][y], BASIS8[2][y], BASIS8[4][y], BASIS8[6][y]);
            let (b1, b3, b5, b7) = (BASIS8[1][y], BASIS8[3][y], BASIS8[5][y], BASIS8[7][y]);
            for x in 0..col_w {
                let even = b0 * r[0][x] + b2 * r[2][x] + b4 * r[4][x] + b6 * r[6][x];
                let odd = b1 * r[1][x] + b3 * r[3][x] + b5 * r[5][x] + b7 * r[7][x];
                a[y * 8 + x] = rounded(even + odd);
                a[(7 - y) * 8 + x] = rounded(even - odd);
            }
        }
    }
    for row in a.as_chunks_mut::<8>().0 {
        *row = if col_w == 4 {
            inverse8_low4([row[0], row[1], row[2], row[3]], true)
        } else {
            inverse_line8(*row, true)
        };
    }
}

#[inline(always)]
fn inverse_line16(a: [i32; 16], row_pass: bool) -> [i32; 16] {
    let mut v = [0; 16];
    for x in 0..8 {
        let e = BASIS16[0][x] * a[0]
            + BASIS16[2][x] * a[2]
            + BASIS16[4][x] * a[4]
            + BASIS16[6][x] * a[6]
            + BASIS16[8][x] * a[8]
            + BASIS16[10][x] * a[10]
            + BASIS16[12][x] * a[12]
            + BASIS16[14][x] * a[14];
        let o = BASIS16[1][x] * a[1]
            + BASIS16[3][x] * a[3]
            + BASIS16[5][x] * a[5]
            + BASIS16[7][x] * a[7]
            + BASIS16[9][x] * a[9]
            + BASIS16[11][x] * a[11]
            + BASIS16[13][x] * a[13]
            + BASIS16[15][x] * a[15];
        if row_pass {
            v[x] = rounded_q12(e + o);
            v[15 - x] = rounded_q12(e - o);
        } else {
            v[x] = rounded(e + o);
            v[15 - x] = rounded(e - o);
        }
    }
    v
}

#[inline(always)]
fn inverse16_low4(a: [i32; 4], row_pass: bool) -> [i32; 16] {
    let mut out = [0; 16];
    for x in 0..8 {
        let even = BASIS16[0][x] * a[0] + BASIS16[2][x] * a[2];
        let odd = BASIS16[1][x] * a[1] + BASIS16[3][x] * a[3];
        if row_pass {
            out[x] = rounded_q12(even + odd);
            out[15 - x] = rounded_q12(even - odd);
        } else {
            out[x] = rounded(even + odd);
            out[15 - x] = rounded(even - odd);
        }
    }
    out
}

#[inline(always)]
fn inverse16_low8(a: [i32; 8], row_pass: bool) -> [i32; 16] {
    let mut out = [0; 16];
    for x in 0..8 {
        let even = BASIS16[0][x] * a[0]
            + BASIS16[2][x] * a[2]
            + BASIS16[4][x] * a[4]
            + BASIS16[6][x] * a[6];
        let odd = BASIS16[1][x] * a[1]
            + BASIS16[3][x] * a[3]
            + BASIS16[5][x] * a[5]
            + BASIS16[7][x] * a[7];
        if row_pass {
            out[x] = rounded_q12(even + odd);
            out[15 - x] = rounded_q12(even - odd);
        } else {
            out[x] = rounded(even + odd);
            out[15 - x] = rounded(even - odd);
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
    if max_y < 4 {
        let mut r = [[0i32; 16]; 4];
        for ry in 0..4 {
            r[ry][..=max_x].copy_from_slice(&a[ry * 16..ry * 16 + max_x + 1]);
        }
        for y in 0..8 {
            let (b0, b1, b2, b3) = (BASIS16[0][y], BASIS16[1][y], BASIS16[2][y], BASIS16[3][y]);
            for x in 0..col_w {
                let even = b0 * r[0][x] + b2 * r[2][x];
                let odd = b1 * r[1][x] + b3 * r[3][x];
                a[y * 16 + x] = rounded(even + odd);
                a[(15 - y) * 16 + x] = rounded(even - odd);
            }
        }
    } else if max_y < 8 {
        let mut r = [[0i32; 16]; 8];
        for ry in 0..8 {
            r[ry][..=max_x].copy_from_slice(&a[ry * 16..ry * 16 + max_x + 1]);
        }
        for y in 0..8 {
            let (b0, b2, b4, b6) = (BASIS16[0][y], BASIS16[2][y], BASIS16[4][y], BASIS16[6][y]);
            let (b1, b3, b5, b7) = (BASIS16[1][y], BASIS16[3][y], BASIS16[5][y], BASIS16[7][y]);
            for x in 0..col_w {
                let even = b0 * r[0][x] + b2 * r[2][x] + b4 * r[4][x] + b6 * r[6][x];
                let odd = b1 * r[1][x] + b3 * r[3][x] + b5 * r[5][x] + b7 * r[7][x];
                a[y * 16 + x] = rounded(even + odd);
                a[(15 - y) * 16 + x] = rounded(even - odd);
            }
        }
    } else {
        let mut r = [[0i32; 16]; 16];
        for ry in 0..16 {
            r[ry][..=max_x].copy_from_slice(&a[ry * 16..ry * 16 + max_x + 1]);
        }
        for y in 0..8 {
            let (b0, b2, b4, b6) = (BASIS16[0][y], BASIS16[2][y], BASIS16[4][y], BASIS16[6][y]);
            let (b8, b10, b12, b14) = (
                BASIS16[8][y],
                BASIS16[10][y],
                BASIS16[12][y],
                BASIS16[14][y],
            );
            let (b1, b3, b5, b7) = (BASIS16[1][y], BASIS16[3][y], BASIS16[5][y], BASIS16[7][y]);
            let (b9, b11, b13, b15) = (
                BASIS16[9][y],
                BASIS16[11][y],
                BASIS16[13][y],
                BASIS16[15][y],
            );
            for x in 0..col_w {
                let even = b0 * r[0][x]
                    + b2 * r[2][x]
                    + b4 * r[4][x]
                    + b6 * r[6][x]
                    + b8 * r[8][x]
                    + b10 * r[10][x]
                    + b12 * r[12][x]
                    + b14 * r[14][x];
                let odd = b1 * r[1][x]
                    + b3 * r[3][x]
                    + b5 * r[5][x]
                    + b7 * r[7][x]
                    + b9 * r[9][x]
                    + b11 * r[11][x]
                    + b13 * r[13][x]
                    + b15 * r[15][x];
                a[y * 16 + x] = rounded(even + odd);
                a[(15 - y) * 16 + x] = rounded(even - odd);
            }
        }
    }
    for row in a.as_chunks_mut::<16>().0 {
        *row = match col_w {
            4 => inverse16_low4([row[0], row[1], row[2], row[3]], true),
            8 => inverse16_low8(
                [
                    row[0], row[1], row[2], row[3], row[4], row[5], row[6], row[7],
                ],
                true,
            ),
            _ => inverse_line16(*row, true),
        };
    }
}

#[cfg(feature = "encode")]
pub(crate) fn forward8_2d(a: &mut [i32; 64]) {
    for line in a.as_chunks_mut::<8>().0 {
        let sum = [
            line[0] + line[7],
            line[1] + line[6],
            line[2] + line[5],
            line[3] + line[4],
        ];
        let diff = [
            line[0] - line[7],
            line[1] - line[6],
            line[2] - line[5],
            line[3] - line[4],
        ];
        *line = std::array::from_fn(|k| {
            let v = if k % 2 == 0 { sum } else { diff };
            let b = BASIS8[k];
            rounded_q8(b[0] * v[0] + b[1] * v[1] + b[2] * v[2] + b[3] * v[3])
        });
    }
    for x in 0..8 {
        let c: [i32; 8] = std::array::from_fn(|i| a[i * 8 + x]);
        let sum = [c[0] + c[7], c[1] + c[6], c[2] + c[5], c[3] + c[4]];
        let diff = [c[0] - c[7], c[1] - c[6], c[2] - c[5], c[3] - c[4]];
        for k in 0..8 {
            let v = if k % 2 == 0 { sum } else { diff };
            let b = BASIS8[k];
            a[k * 8 + x] = rounded(b[0] * v[0] + b[1] * v[1] + b[2] * v[2] + b[3] * v[3]);
        }
    }
}

#[cfg(feature = "encode")]
pub(crate) fn forward16_2d(a: &mut [i32; 256]) {
    for line in a.as_chunks_mut::<16>().0 {
        let sum: [i32; 8] = std::array::from_fn(|i| line[i] + line[15 - i]);
        let diff: [i32; 8] = std::array::from_fn(|i| line[i] - line[15 - i]);
        *line = std::array::from_fn(|k| {
            let v = if k % 2 == 0 { sum } else { diff };
            let b = BASIS16[k];
            rounded_q8(
                b[0] * v[0]
                    + b[1] * v[1]
                    + b[2] * v[2]
                    + b[3] * v[3]
                    + b[4] * v[4]
                    + b[5] * v[5]
                    + b[6] * v[6]
                    + b[7] * v[7],
            )
        });
    }
    for x in 0..16 {
        let c: [i32; 16] = std::array::from_fn(|i| a[i * 16 + x]);
        let sum: [i32; 8] = std::array::from_fn(|i| c[i] + c[15 - i]);
        let diff: [i32; 8] = std::array::from_fn(|i| c[i] - c[15 - i]);
        for k in 0..16 {
            let v = if k % 2 == 0 { sum } else { diff };
            let b = BASIS16[k];
            a[k * 16 + x] = rounded(
                b[0] * v[0]
                    + b[1] * v[1]
                    + b[2] * v[2]
                    + b[3] * v[3]
                    + b[4] * v[4]
                    + b[5] * v[5]
                    + b[6] * v[6]
                    + b[7] * v[7],
            );
        }
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
pub(crate) fn hadamard4_satd(diff: &[i32; 16]) -> i32 {
    let mut m = [0i32; 16];
    for r in 0..4 {
        let a = diff[r * 4];
        let b = diff[r * 4 + 1];
        let c = diff[r * 4 + 2];
        let d = diff[r * 4 + 3];
        let s0 = a + b;
        let s1 = a - b;
        let s2 = c + d;
        let s3 = c - d;
        m[r * 4] = s0 + s2;
        m[r * 4 + 1] = s1 + s3;
        m[r * 4 + 2] = s0 - s2;
        m[r * 4 + 3] = s1 - s3;
    }
    let mut sum = 0;
    for col in 0..4 {
        let a = m[col];
        let b = m[4 + col];
        let c = m[8 + col];
        let d = m[12 + col];
        let s0 = a + b;
        let s1 = a - b;
        let s2 = c + d;
        let s3 = c - d;
        sum += (s0 + s2).abs() + (s1 + s3).abs() + (s0 - s2).abs() + (s1 - s3).abs();
    }
    (sum + 2) >> 2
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
    let mut err = 0i32;
    for j in 0..bh {
        let s = j * src_stride;
        let p = j * prev_stride;
        for i in 0..bw {
            let dy = i32::from(src_y[s + i]).abs_diff(i32::from(prev_y[p + i])) as i32;
            let dco = i32::from(src_co[s + i]).abs_diff(i32::from(prev_co[p + i])) as i32;
            let dcg = i32::from(src_cg[s + i]).abs_diff(i32::from(prev_cg[p + i])) as i32;
            err += dy + ((dco + dcg) >> 1);
        }
    }
    err
}

#[cfg(feature = "encode")]
pub(crate) fn distortion_srgb8(original: &[[u8; 4]], recon: &[[u8; 4]]) -> u64 {
    let mut total = 0u64;
    for (a, b) in original.iter().zip(recon) {
        let d0 = i64::from(a[0]) - i64::from(b[0]);
        let d1 = i64::from(a[1]) - i64::from(b[1]);
        let d2 = i64::from(a[2]) - i64::from(b[2]);
        let weight = 1 + u64::from(a[3]);
        let y = (d0 + 2 * d1 + d2) / 4;
        total += ((d0 * d0 + 2 * d1 * d1 + d2 * d2 + 4 * y * y) as u64) * weight;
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
    let mut dist = 0u64;
    for j in 0..bh {
        let row = (by + j) * w + bx;
        for i in 0..bw {
            let sp = s[row + i];
            let rp = recon[row + i];
            let d0 = i64::from(sp[0]) - i64::from(rp[0]);
            let d1 = i64::from(sp[1]) - i64::from(rp[1]);
            let d2 = i64::from(sp[2]) - i64::from(rp[2]);
            let dy = (d0 + 2 * d1 + d2) >> 2;
            let e = (4 * (d0 * d0 + d1 * d1 + d2 * d2) + dy * dy) as u64 * 32;
            dist += if sp[3] == 0 { e >> 6 } else { e };
        }
    }
    dist
}
