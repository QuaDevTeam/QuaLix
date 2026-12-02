//! Orthonormal 4-, 8-, and 16-point cosine bases rounded to Q10. Symmetry
//! halves multiplications in each separable pass, with exact sparse early-outs.

const BASIS4_ODD: [i32; 2] = [669, 277];

const BASIS8: [[i32; 4]; 8] = [
    [362, 362, 362, 362],
    [502, 426, 284, 100],
    [473, 196, -196, -473],
    [426, -100, -502, -284],
    [362, -362, -362, 362],
    [284, -502, 100, 426],
    [196, -473, 473, -196],
    [100, -284, 426, -502],
];

const BASIS16: [[i32; 8]; 16] = [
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

const fn make_scan<const N: usize, const NN: usize>() -> [u8; NN] {
    let mut a = [0u8; NN];
    let mut i = 0;
    let mut d = 0;
    while d < 2 * N - 1 {
        let mut j = 0;
        while j < N {
            let y = if d % 2 == 0 { N - 1 - j } else { j };
            if d >= y && d - y < N {
                a[i] = (y * N + d - y) as u8;
                i += 1;
            }
            j += 1;
        }
        d += 1;
    }
    a
}

const fn make_neighbors<const N: usize, const NN: usize>(scan: &[u8; NN]) -> [[u8; 2]; NN] {
    let mut inv = [0u8; NN];
    let mut i = 0;
    while i < NN {
        inv[scan[i] as usize] = i as u8;
        i += 1;
    }
    // DC is scan index 0 and sig_arr[0] is always 0, so 0 doubles as an absent-neighbor sentinel.
    let mut out = [[0u8; 2]; NN];
    let mut i = 1;
    while i < NN {
        let pos = scan[i] as usize;
        let x = pos % N;
        let y = pos / N;
        if x > 0 {
            out[i][0] = inv[pos - 1];
        }
        if y > 0 {
            out[i][1] = inv[pos - N];
        }
        i += 1;
    }
    out
}

pub(super) const SCAN4: [u8; 16] = make_scan::<4, 16>();
pub(super) const SCAN8: [u8; 64] = make_scan::<8, 64>();
pub(super) const SCAN16: [u8; 256] = make_scan::<16, 256>();

pub(super) const NB4: [[u8; 2]; 16] = make_neighbors::<4, 16>(&SCAN4);
pub(super) const NB8: [[u8; 2]; 64] = make_neighbors::<8, 64>(&SCAN8);
pub(super) const NB16: [[u8; 2]; 256] = make_neighbors::<16, 256>(&SCAN16);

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

#[cfg(feature = "encode")]
#[inline(always)]
fn forward_row4(a: [i32; 4]) -> [i32; 4] {
    let s0 = a[0] + a[3];
    let s1 = a[1] + a[2];
    let d0 = a[0] - a[3];
    let d1 = a[1] - a[2];
    [
        rounded_q8(512 * (s0 + s1)),
        rounded_q8(BASIS4_ODD[0] * d0 + BASIS4_ODD[1] * d1),
        rounded_q8(512 * (s0 - s1)),
        rounded_q8(BASIS4_ODD[1] * d0 - BASIS4_ODD[0] * d1),
    ]
}

#[cfg(feature = "encode")]
#[inline(always)]
fn forward_col4(a: [i32; 4]) -> [i32; 4] {
    let s0 = a[0] + a[3];
    let s1 = a[1] + a[2];
    let d0 = a[0] - a[3];
    let d1 = a[1] - a[2];
    [
        rounded(512 * (s0 + s1)),
        rounded(BASIS4_ODD[0] * d0 + BASIS4_ODD[1] * d1),
        rounded(512 * (s0 - s1)),
        rounded(BASIS4_ODD[1] * d0 - BASIS4_ODD[0] * d1),
    ]
}

#[cfg(feature = "encode")]
pub(super) fn forward4(mut a: [i32; 16]) -> [i32; 16] {
    for line in a.as_chunks_mut::<4>().0 {
        *line = forward_row4(*line);
    }
    for x in 0..4 {
        let p = forward_col4([a[x], a[4 + x], a[8 + x], a[12 + x]]);
        for y in 0..4 {
            a[y * 4 + x] = p[y];
        }
    }
    SCAN4.map(|i| a[usize::from(i)])
}

#[inline(always)]
fn inverse_col4(a: [i32; 4]) -> [i32; 4] {
    let e0 = 512 * (a[0] + a[2]);
    let e1 = 512 * (a[0] - a[2]);
    let o0 = BASIS4_ODD[0] * a[1] + BASIS4_ODD[1] * a[3];
    let o1 = BASIS4_ODD[1] * a[1] - BASIS4_ODD[0] * a[3];
    [
        rounded(e0 + o0),
        rounded(e1 + o1),
        rounded(e1 - o1),
        rounded(e0 - o0),
    ]
}

#[inline(always)]
fn inverse_row4(a: [i32; 4]) -> [i32; 4] {
    let e0 = 512 * (a[0] + a[2]);
    let e1 = 512 * (a[0] - a[2]);
    let o0 = BASIS4_ODD[0] * a[1] + BASIS4_ODD[1] * a[3];
    let o1 = BASIS4_ODD[1] * a[1] - BASIS4_ODD[0] * a[3];
    [
        rounded_q12(e0 + o0),
        rounded_q12(e1 + o1),
        rounded_q12(e1 - o1),
        rounded_q12(e0 - o0),
    ]
}

pub(super) fn inverse4(a: &mut [i32; 16], last: usize) {
    if last == 0 {
        let dc = rounded_q12(512 * rounded(512 * a[0]));
        a.fill(dc);
        return;
    }
    for x in 0..4 {
        let p = inverse_col4([a[x], a[4 + x], a[8 + x], a[12 + x]]);
        for y in 0..4 {
            a[y * 4 + x] = p[y];
        }
    }
    for row in a.as_chunks_mut::<4>().0 {
        *row = inverse_row4(*row);
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
fn forward_line8(a: [i32; 8], row_pass: bool) -> [i32; 8] {
    let sum = [a[0] + a[7], a[1] + a[6], a[2] + a[5], a[3] + a[4]];
    let diff = [a[0] - a[7], a[1] - a[6], a[2] - a[5], a[3] - a[4]];
    std::array::from_fn(|k| {
        let v = if k % 2 == 0 { sum } else { diff };
        let b = BASIS8[k];
        let dot = b[0] * v[0] + b[1] * v[1] + b[2] * v[2] + b[3] * v[3];
        if row_pass { rounded_q8(dot) } else { rounded(dot) }
    })
}

#[cfg(feature = "encode")]
pub(super) fn forward8(mut a: [i32; 64]) -> [i32; 64] {
    for line in a.as_chunks_mut::<8>().0 {
        *line = forward_line8(*line, true);
    }
    for x in 0..8 {
        let p = forward_line8(std::array::from_fn(|i| a[i * 8 + x]), false);
        for (y, v) in p.into_iter().enumerate() {
            a[y * 8 + x] = v;
        }
    }
    SCAN8.map(|i| a[usize::from(i)])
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

#[inline(always)]
fn inv8_cols_low4<const W: usize>(a: &mut [i32; 64], max_x: usize) {
    let mut r = [[0i32; W]; 4];
    for ry in 0..4 {
        r[ry][..=max_x].copy_from_slice(&a[ry * 8..ry * 8 + max_x + 1]);
    }
    for y in 0..4 {
        let b0 = BASIS8[0][y];
        let b1 = BASIS8[1][y];
        let b2 = BASIS8[2][y];
        let b3 = BASIS8[3][y];
        let mut top = [0i32; W];
        let mut bot = [0i32; W];
        for x in 0..W {
            let even = b0 * r[0][x] + b2 * r[2][x];
            let odd = b1 * r[1][x] + b3 * r[3][x];
            top[x] = rounded(even + odd);
            bot[x] = rounded(even - odd);
        }
        a[y * 8..y * 8 + W].copy_from_slice(&top);
        a[(7 - y) * 8..(7 - y) * 8 + W].copy_from_slice(&bot);
    }
}

#[inline(always)]
fn inv8_cols_full<const W: usize>(a: &mut [i32; 64], max_x: usize) {
    let mut r = [[0i32; W]; 8];
    for ry in 0..8 {
        r[ry][..=max_x].copy_from_slice(&a[ry * 8..ry * 8 + max_x + 1]);
    }
    for y in 0..4 {
        let (b0, b2, b4, b6) = (BASIS8[0][y], BASIS8[2][y], BASIS8[4][y], BASIS8[6][y]);
        let (b1, b3, b5, b7) = (BASIS8[1][y], BASIS8[3][y], BASIS8[5][y], BASIS8[7][y]);
        let mut top = [0i32; W];
        let mut bot = [0i32; W];
        for x in 0..W {
            let even = b0 * r[0][x] + b2 * r[2][x] + b4 * r[4][x] + b6 * r[6][x];
            let odd = b1 * r[1][x] + b3 * r[3][x] + b5 * r[5][x] + b7 * r[7][x];
            top[x] = rounded(even + odd);
            bot[x] = rounded(even - odd);
        }
        a[y * 8..y * 8 + W].copy_from_slice(&top);
        a[(7 - y) * 8..(7 - y) * 8 + W].copy_from_slice(&bot);
    }
}

pub(super) fn inverse8(a: &mut [i32; 64], max_x: usize, max_y: usize) {
    if max_x == 0 && max_y == 0 {
        let dc = rounded_q12(362 * rounded(362 * a[0]));
        a.fill(dc);
        return;
    }
    if max_x == 0 {
        let col = if max_y < 4 {
            inverse8_low4([a[0], a[8], a[16], a[24]], false)
        } else {
            inverse_line8(std::array::from_fn(|i| a[i * 8]), false)
        };
        for (y, &v) in col.iter().enumerate() {
            let row_val = rounded_q12(362 * v);
            a[y * 8..y * 8 + 8].fill(row_val);
        }
        return;
    }
    if max_y == 0 {
        let col_w = if max_x < 4 { 4 } else { 8 };
        let mut r0 = [0i32; 8];
        for (dst, &src) in r0[..=max_x].iter_mut().zip(&a[..=max_x]) {
            *dst = rounded(362 * src);
        }
        let out = if col_w == 4 {
            inverse8_low4([r0[0], r0[1], r0[2], r0[3]], true)
        } else {
            inverse_line8(r0, true)
        };
        for row in a.as_chunks_mut::<8>().0 {
            *row = out;
        }
        return;
    }
    let col_w = if max_x < 4 { 4 } else { 8 };
    match (max_y < 4, col_w) {
        (true, 4) => inv8_cols_low4::<4>(a, max_x),
        (true, _) => inv8_cols_low4::<8>(a, max_x),
        (false, 4) => inv8_cols_full::<4>(a, max_x),
        (false, _) => inv8_cols_full::<8>(a, max_x),
    }
    for row in a.as_chunks_mut::<8>().0 {
        *row = if col_w == 4 {
            inverse8_low4([row[0], row[1], row[2], row[3]], true)
        } else {
            inverse_line8(*row, true)
        };
    }
}

#[cfg(feature = "encode")]
#[inline(always)]
fn forward_line16(a: [i32; 16], row_pass: bool) -> [i32; 16] {
    let sum: [i32; 8] = std::array::from_fn(|i| a[i] + a[15 - i]);
    let diff: [i32; 8] = std::array::from_fn(|i| a[i] - a[15 - i]);
    std::array::from_fn(|k| {
        let v = if k % 2 == 0 { sum } else { diff };
        let b = BASIS16[k];
        let dot = b[0] * v[0]
            + b[1] * v[1]
            + b[2] * v[2]
            + b[3] * v[3]
            + b[4] * v[4]
            + b[5] * v[5]
            + b[6] * v[6]
            + b[7] * v[7];
        if row_pass { rounded_q8(dot) } else { rounded(dot) }
    })
}

#[cfg(feature = "encode")]
pub(super) fn forward16(mut a: [i32; 256]) -> [i32; 256] {
    for line in a.as_chunks_mut::<16>().0 {
        *line = forward_line16(*line, true);
    }
    for x in 0..16 {
        let p = forward_line16(std::array::from_fn(|i| a[i * 16 + x]), false);
        for (y, v) in p.into_iter().enumerate() {
            a[y * 16 + x] = v;
        }
    }
    SCAN16.map(|i| a[usize::from(i)])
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

#[inline(always)]
fn inv16_cols_low4<const W: usize>(a: &mut [i32; 256], max_x: usize) {
    let mut r = [[0i32; W]; 4];
    for ry in 0..4 {
        r[ry][..=max_x].copy_from_slice(&a[ry * 16..ry * 16 + max_x + 1]);
    }
    for y in 0..8 {
        let (b0, b1, b2, b3) = (BASIS16[0][y], BASIS16[1][y], BASIS16[2][y], BASIS16[3][y]);
        let mut top = [0i32; W];
        let mut bot = [0i32; W];
        for x in 0..W {
            let even = b0 * r[0][x] + b2 * r[2][x];
            let odd = b1 * r[1][x] + b3 * r[3][x];
            top[x] = rounded(even + odd);
            bot[x] = rounded(even - odd);
        }
        a[y * 16..y * 16 + W].copy_from_slice(&top);
        a[(15 - y) * 16..(15 - y) * 16 + W].copy_from_slice(&bot);
    }
}

#[inline(always)]
fn inv16_cols_low8<const W: usize>(a: &mut [i32; 256], max_x: usize) {
    let mut r = [[0i32; W]; 8];
    for ry in 0..8 {
        r[ry][..=max_x].copy_from_slice(&a[ry * 16..ry * 16 + max_x + 1]);
    }
    for y in 0..8 {
        let (b0, b2, b4, b6) = (BASIS16[0][y], BASIS16[2][y], BASIS16[4][y], BASIS16[6][y]);
        let (b1, b3, b5, b7) = (BASIS16[1][y], BASIS16[3][y], BASIS16[5][y], BASIS16[7][y]);
        let mut top = [0i32; W];
        let mut bot = [0i32; W];
        for x in 0..W {
            let even = b0 * r[0][x] + b2 * r[2][x] + b4 * r[4][x] + b6 * r[6][x];
            let odd = b1 * r[1][x] + b3 * r[3][x] + b5 * r[5][x] + b7 * r[7][x];
            top[x] = rounded(even + odd);
            bot[x] = rounded(even - odd);
        }
        a[y * 16..y * 16 + W].copy_from_slice(&top);
        a[(15 - y) * 16..(15 - y) * 16 + W].copy_from_slice(&bot);
    }
}

#[inline(always)]
fn inv16_cols_full<const W: usize>(a: &mut [i32; 256], max_x: usize) {
    let mut r = [[0i32; W]; 16];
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
        let mut top = [0i32; W];
        let mut bot = [0i32; W];
        for x in 0..W {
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
            top[x] = rounded(even + odd);
            bot[x] = rounded(even - odd);
        }
        a[y * 16..y * 16 + W].copy_from_slice(&top);
        a[(15 - y) * 16..(15 - y) * 16 + W].copy_from_slice(&bot);
    }
}

pub(super) fn inverse16(a: &mut [i32; 256], max_x: usize, max_y: usize) {
    if max_x == 0 && max_y == 0 {
        let dc = rounded_q12(256 * rounded(256 * a[0]));
        a.fill(dc);
        return;
    }
    if max_x == 0 {
        let col = if max_y < 4 {
            inverse16_low4([a[0], a[16], a[32], a[48]], false)
        } else if max_y < 8 {
            inverse16_low8(std::array::from_fn(|i| a[i * 16]), false)
        } else {
            inverse_line16(std::array::from_fn(|i| a[i * 16]), false)
        };
        for (y, &v) in col.iter().enumerate() {
            let row_val = rounded_q12(256 * v);
            a[y * 16..y * 16 + 16].fill(row_val);
        }
        return;
    }
    let col_w = if max_x < 4 {
        4
    } else if max_x < 8 {
        8
    } else {
        16
    };
    if max_y == 0 {
        let mut r0 = [0i32; 16];
        for (dst, &src) in r0[..=max_x].iter_mut().zip(&a[..=max_x]) {
            *dst = rounded(256 * src);
        }
        let out = match col_w {
            4 => inverse16_low4([r0[0], r0[1], r0[2], r0[3]], true),
            8 => inverse16_low8(
                [r0[0], r0[1], r0[2], r0[3], r0[4], r0[5], r0[6], r0[7]],
                true,
            ),
            _ => inverse_line16(r0, true),
        };
        for row in a.as_chunks_mut::<16>().0 {
            *row = out;
        }
        return;
    }
    let y_tier = if max_y < 4 { 0 } else if max_y < 8 { 1 } else { 2 };
    match (y_tier, col_w) {
        (0, 4) => inv16_cols_low4::<4>(a, max_x),
        (0, 8) => inv16_cols_low4::<8>(a, max_x),
        (0, _) => inv16_cols_low4::<16>(a, max_x),
        (1, 4) => inv16_cols_low8::<4>(a, max_x),
        (1, 8) => inv16_cols_low8::<8>(a, max_x),
        (1, _) => inv16_cols_low8::<16>(a, max_x),
        (_, 4) => inv16_cols_full::<4>(a, max_x),
        (_, 8) => inv16_cols_full::<8>(a, max_x),
        (_, _) => inv16_cols_full::<16>(a, max_x),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_inverse_matches_dense_for_every_low_frequency_extent() {
        for max_y in 0..8 {
            for max_x in 0..8 {
                let clear_dim = if max_x < 4 && max_y < 4 { 4 } else { 8 };
                let mut dense = [0; 64];
                for y in 0..=max_y {
                    for x in 0..=max_x {
                        dense[y * 8 + x] = ((y * 131 + x * 97 + 19) % 103) as i32 * 491 - 2100;
                    }
                }
                let mut sparse = [999_999i32; 64];
                for y in 0..clear_dim {
                    for x in 0..clear_dim {
                        sparse[y * 8 + x] = dense[y * 8 + x];
                    }
                }
                for x in 0..8 {
                    let col = inverse_line8(std::array::from_fn(|i| dense[i * 8 + x]), false);
                    for (y, v) in col.into_iter().enumerate() {
                        dense[y * 8 + x] = v;
                    }
                }
                for row in dense.as_chunks_mut::<8>().0 {
                    *row = inverse_line8(*row, true);
                }
                inverse8(&mut sparse, max_x, max_y);
                assert_eq!(sparse, dense, "8x8 mismatch at ({max_x}, {max_y})");
            }
        }
        for max_y in 0..16 {
            for max_x in 0..16 {
                let clear_dim = if max_x < 4 && max_y < 4 {
                    4
                } else if max_x < 8 && max_y < 8 {
                    8
                } else {
                    16
                };
                let mut dense = [0; 256];
                for y in 0..=max_y {
                    for x in 0..=max_x {
                        dense[y * 16 + x] = ((y * 211 + x * 73 + 29) % 101) as i32 * 317 - 1501;
                    }
                }
                let mut sparse = [999_999i32; 256];
                for y in 0..clear_dim {
                    for x in 0..clear_dim {
                        sparse[y * 16 + x] = dense[y * 16 + x];
                    }
                }
                for x in 0..16 {
                    let col = inverse_line16(std::array::from_fn(|i| dense[i * 16 + x]), false);
                    for (y, v) in col.into_iter().enumerate() {
                        dense[y * 16 + x] = v;
                    }
                }
                for row in dense.as_chunks_mut::<16>().0 {
                    *row = inverse_line16(*row, true);
                }
                inverse16(&mut sparse, max_x, max_y);
                assert_eq!(sparse, dense, "16x16 mismatch at ({max_x}, {max_y})");
            }
        }
    }
}
