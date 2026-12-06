//! Adaptive transform-boundary deblocking and edge-clamped symmetric 5-tap Wiener loop filter.
use super::super::{put_rgb, rgb};
use crate::{ClipInfo, Color};

/// Block metadata bit flags stored per 8×8 block for boundary-aware deblocking.
pub(super) const BLK_CODED: u8 = 1;
pub(super) const BLK_IS16: u8 = 2;

#[inline(always)]
fn edge_srgb8_vals(
    mut a: [u8; 4],
    mut b: [u8; 4],
    mut c: [u8; 4],
    mut e: [u8; 4],
    t_grad: i32,
    t_delta: i32,
    max_c: i32,
) -> ([u8; 4], [u8; 4], [u8; 4], [u8; 4]) {
    let h_grad = t_grad / 2 + 1;
    for k in 0..3 {
        let av = i32::from(a[k]);
        let bv = i32::from(b[k]);
        let cv = i32::from(c[k]);
        let ev = i32::from(e[k]);
        let l = bv - av;
        let r = ev - cv;
        let delta = cv - bv;
        if l.abs() + r.abs() < t_grad && delta.abs() < t_delta {
            let change = ((2 * delta - l - r) / 6).clamp(-max_c, max_c);
            b[k] = (bv + change).clamp(0, 255) as u8;
            c[k] = (cv - change).clamp(0, 255) as u8;
            if l.abs() < h_grad {
                a[k] = (av + change / 3).clamp(0, 255) as u8;
            }
            if r.abs() < h_grad {
                e[k] = (ev - change / 3).clamp(0, 255) as u8;
            }
        }
    }
    (a, b, c, e)
}

#[inline(always)]
fn edge_srgb8(row: &mut [[u8; 4]], i: usize, t_grad: i32, t_delta: i32, max_c: i32) {
    let (na, nb, nc, ne) = edge_srgb8_vals(
        row[i - 2],
        row[i - 1],
        row[i],
        row[i + 1],
        t_grad,
        t_delta,
        max_c,
    );
    row[i - 2] = na;
    row[i - 1] = nb;
    row[i] = nc;
    row[i + 1] = ne;
}

#[inline(always)]
fn edge_hdr(row: &mut [[u8; 4]], i: usize, d: usize, step: i32) {
    let mask = 1023;
    let s = (step + 2) / 4;
    let t_grad = s / 3 + 8;
    let t_delta = s + 8;
    let max_c = s / 4 + 4;
    let mut a = rgb(&row[i - 2 * d], 10, mask);
    let mut b = rgb(&row[i - d], 10, mask);
    let mut c = rgb(&row[i], 10, mask);
    let mut e = rgb(&row[i + d], 10, mask);
    for k in 0..3 {
        let av = a[k] as i32;
        let bv = b[k] as i32;
        let cv = c[k] as i32;
        let ev = e[k] as i32;
        let l = bv - av;
        let r = ev - cv;
        let delta = cv - bv;
        if l.abs() + r.abs() < t_grad && delta.abs() < t_delta {
            let change = ((2 * delta - l - r) / 6).clamp(-max_c, max_c);
            b[k] = (bv + change).clamp(0, mask as i32) as u32;
            c[k] = (cv - change).clamp(0, mask as i32) as u32;
            if l.abs() < t_grad / 2 + 2 {
                a[k] = (av + change / 3).clamp(0, mask as i32) as u32;
            }
            if r.abs() < t_grad / 2 + 2 {
                e[k] = (ev - change / 3).clamp(0, mask as i32) as u32;
            }
        }
    }
    put_rgb(&mut row[i - 2 * d], 10, a);
    put_rgb(&mut row[i - d], 10, b);
    put_rgb(&mut row[i], 10, c);
    put_rgb(&mut row[i + d], 10, e);
}

#[inline]
fn filter_edge(left: u8, right: u8, interior_16: bool) -> bool {
    if (left | right) & BLK_CODED == 0 {
        return false;
    }
    if interior_16 && (left & right & BLK_IS16) != 0 {
        return false;
    }
    true
}

pub(crate) fn deblock(info: ClipInfo, p: &mut [[u8; 4]], blk_info: &[u8], step: i32) {
    let (w, h) = (info.width as usize, info.height as usize);
    let b8_cols = w.div_ceil(8);
    let b8_rows = h.div_ceil(8);
    let srgb = info.color == Color::Srgb8;
    let s = (step + 2) / 4;
    let t_grad = s / 3 + 2;
    let t_delta = s + 2;
    let max_c = s / 4 + 2;

    let run_vert_band = |band_p: &mut [[u8; 4]], by0: usize, by1: usize| {
        let base_y = by0 * 8;
        for by in by0..by1 {
            let y0 = by * 8 - base_y;
            let y1 = ((by + 1) * 8).min(h) - base_y;
            for bx in 1..b8_cols {
                let x = bx * 8;
                if x + 1 >= w {
                    continue;
                }
                let l = blk_info[by * b8_cols + bx - 1];
                let r = blk_info[by * b8_cols + bx];
                if !filter_edge(l, r, bx % 2 == 1) {
                    continue;
                }
                if srgb {
                    for y in y0..y1 {
                        let row = &mut band_p[y * w..(y + 1) * w];
                        edge_srgb8(row, x, t_grad, t_delta, max_c);
                    }
                } else {
                    for y in y0..y1 {
                        let row = &mut band_p[y * w..(y + 1) * w];
                        edge_hdr(row, x, 1, step);
                    }
                }
            }
        }
    };

    let run_horiz_band = |band_p: &mut [[u8; 4]], base_y: usize, by0: usize, by1: usize| {
        for by in by0..by1 {
            let y = by * 8;
            if y + 1 >= h {
                continue;
            }
            let ly = y - base_y;
            if srgb {
                let (before, rest) = band_p.split_at_mut(ly * w);
                let (_, band_top) = before.split_at_mut((ly - 2) * w);
                let (rm2, rm1) = band_top.split_at_mut(w);
                let (r0, rp1_full) = rest.split_at_mut(w);
                let rp1 = &mut rp1_full[..w];
                for bx in 0..b8_cols {
                    let t = blk_info[(by - 1) * b8_cols + bx];
                    let b = blk_info[by * b8_cols + bx];
                    if !filter_edge(t, b, by % 2 == 1) {
                        continue;
                    }
                    let x0 = bx * 8;
                    let x1 = (x0 + 8).min(w);
                    for (((pa, pb), pc), pe) in rm2[x0..x1]
                        .iter_mut()
                        .zip(&mut rm1[x0..x1])
                        .zip(&mut r0[x0..x1])
                        .zip(&mut rp1[x0..x1])
                    {
                        let (na, nb, nc, ne) =
                            edge_srgb8_vals(*pa, *pb, *pc, *pe, t_grad, t_delta, max_c);
                        *pa = na;
                        *pb = nb;
                        *pc = nc;
                        *pe = ne;
                    }
                }
            } else {
                for bx in 0..b8_cols {
                    let t = blk_info[(by - 1) * b8_cols + bx];
                    let b = blk_info[by * b8_cols + bx];
                    if !filter_edge(t, b, by % 2 == 1) {
                        continue;
                    }
                    let x0 = bx * 8;
                    let x1 = (x0 + 8).min(w);
                    for x in x0..x1 {
                        edge_hdr(band_p, ly * w + x, w, step);
                    }
                }
            }
        }
    };

    let threads = crate::parallel::num_threads();
    if w * h >= 500_000 && threads > 1 && b8_rows >= 8 {
        let bands = threads.min(12).min(b8_rows / 2);
        // Pass 1: vertical edges across disjoint 8-row aligned horizontal bands.
        let mut v_jobs: Vec<(&mut [[u8; 4]], usize, usize)> = Vec::with_capacity(bands);
        let mut rem = &mut p[..];
        for t in 0..bands {
            let by0 = t * b8_rows / bands;
            let by1 = (t + 1) * b8_rows / bands;
            let y0 = by0 * 8;
            let y1 = (by1 * 8).min(h);
            let (slice, rest) = rem.split_at_mut((y1 - y0) * w);
            rem = rest;
            v_jobs.push((slice, by0, by1));
        }
        crate::parallel::for_each_mut(&mut v_jobs, |_, (slice, by0, by1)| {
            run_vert_band(slice, *by0, *by1);
        });

        // Pass 2: horizontal edges at y = by*8 touch only [by*8-2 .. by*8+2].
        // Slicing `p` at row `by0*8 - 2` produces completely disjoint bands.
        let h_edges = b8_rows - 1;
        let h_bands = bands.min(h_edges);
        let mut h_jobs: Vec<(&mut [[u8; 4]], usize, usize, usize)> = Vec::with_capacity(h_bands);
        let mut rem = &mut p[6 * w..];
        let mut cur_row = 6usize;
        for t in 0..h_bands {
            let by0 = 1 + t * h_edges / h_bands;
            let by1 = 1 + (t + 1) * h_edges / h_bands;
            let next_row = if t + 1 == h_bands {
                h
            } else {
                by1 * 8 - 2
            };
            let (slice, rest) = rem.split_at_mut((next_row - cur_row) * w);
            rem = rest;
            h_jobs.push((slice, cur_row, by0, by1));
            cur_row = next_row;
        }
        crate::parallel::for_each_mut(&mut h_jobs, |_, (slice, base_y, by0, by1)| {
            run_horiz_band(slice, *base_y, *by0, *by1);
        });
    } else {
        run_vert_band(p, 0, b8_rows);
        if b8_rows > 1 {
            run_horiz_band(p, 0, 1, b8_rows);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Wiener {
    pub t0: i8,
    pub t1: i8,
    pub thresh: u8,
}

#[inline(always)]
fn clamp_diff(n: i32, c: i32, thresh: i32) -> i32 {
    let d = n - c;
    if d.abs() <= thresh { d } else { 0 }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn wiener_px(
    p0: [u8; 4],
    p1: [u8; 4],
    c: [u8; 4],
    p3: [u8; 4],
    p4: [u8; 4],
    t0: i16,
    t1: i16,
    thresh: i16,
) -> [u8; 4] {
    let mut out = c;
    for ch in 0..3 {
        let cv = i16::from(c[ch]);
        let mut d0 = i16::from(p0[ch]) - cv;
        if d0.abs() > thresh {
            d0 = 0;
        }
        let mut d4 = i16::from(p4[ch]) - cv;
        if d4.abs() > thresh {
            d4 = 0;
        }
        let mut d1 = i16::from(p1[ch]) - cv;
        if d1.abs() > thresh {
            d1 = 0;
        }
        let mut d3 = i16::from(p3[ch]) - cv;
        if d3.abs() > thresh {
            d3 = 0;
        }
        out[ch] = (cv + ((t0 * (d0 + d4) + t1 * (d1 + d3) + 64) >> 7)).clamp(0, 255) as u8;
    }
    out
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn wiener_16bytes(
    b0: &[u8; 16],
    b1: &[u8; 16],
    bc: &[u8; 16],
    b3: &[u8; 16],
    b4: &[u8; 16],
    t0: i16,
    t1: i16,
    thresh: i16,
) -> [u8; 16] {
    crate::simd::wiener_16bytes(b0, b1, bc, b3, b4, t0, t1, thresh)
}

/// Apply separable symmetric 5-tap edge-clamped Wiener filter in-place using a 5-row rolling buffer.
pub(super) fn wiener(
    info: ClipInfo,
    p: &mut [[u8; 4]],
    params: Wiener,
    scratch: &mut Vec<u8>,
) {
    let (w, h) = (info.width as usize, info.height as usize);
    if w < 5 || h < 5 || (params.t0 == 0 && params.t1 == 0) {
        return;
    }
    let need = 5 * w * 4;
    if scratch.len() < need {
        scratch.resize(need, 0);
    }
    let ring = scratch[..need].as_chunks_mut::<4>().0;
    let t0 = i32::from(params.t0);
    let t1 = i32::from(params.t1);
    let t0_16 = params.t0 as i16;
    let t1_16 = params.t1 as i16;
    let srgb = info.color == Color::Srgb8;
    let thresh = if srgb {
        i32::from(params.thresh)
    } else {
        i32::from(params.thresh) << 2
    };
    let thresh_16 = params.thresh as i16;
    let mask = if srgb { 255i32 } else { 1023i32 };

    // First run horizontal pass across all rows into rolling buffer and immediately emit vertical output
    let horiz_row = |src_row: &[[u8; 4]], dst_row: &mut [[u8; 4]]| {
        if srgb {
            let edge_px = |x: usize| {
                wiener_px(
                    src_row[x.saturating_sub(2)],
                    src_row[x.saturating_sub(1)],
                    src_row[x],
                    src_row[(x + 1).min(w - 1)],
                    src_row[(x + 2).min(w - 1)],
                    t0_16,
                    t1_16,
                    thresh_16,
                )
            };
            for x in [0, 1, w - 2, w - 1] {
                dst_row[x] = edge_px(x);
            }
            let n_int = w - 4;
            let chunks = n_int / 4;
            let s0 = src_row[0..chunks * 4].as_flattened().as_chunks::<16>().0;
            let s1 = src_row[1..1 + chunks * 4]
                .as_flattened()
                .as_chunks::<16>()
                .0;
            let sc = src_row[2..2 + chunks * 4]
                .as_flattened()
                .as_chunks::<16>()
                .0;
            let s3 = src_row[3..3 + chunks * 4]
                .as_flattened()
                .as_chunks::<16>()
                .0;
            let s4 = src_row[4..4 + chunks * 4]
                .as_flattened()
                .as_chunks::<16>()
                .0;
            let d_flat = dst_row[2..2 + chunks * 4]
                .as_flattened_mut()
                .as_chunks_mut::<16>()
                .0;
            for (((((b0, b1), bc), b3), b4), dst) in s0
                .iter()
                .zip(s1)
                .zip(sc)
                .zip(s3)
                .zip(s4)
                .zip(d_flat)
            {
                *dst = wiener_16bytes(b0, b1, bc, b3, b4, t0_16, t1_16, thresh_16);
            }
            for x in (2 + chunks * 4)..(w - 2) {
                dst_row[x] = wiener_px(
                    src_row[x - 2],
                    src_row[x - 1],
                    src_row[x],
                    src_row[x + 1],
                    src_row[x + 2],
                    t0_16,
                    t1_16,
                    thresh_16,
                );
            }
        } else {
            for (x, dst) in dst_row.iter_mut().enumerate().take(w) {
                let xm2 = x.saturating_sub(2);
                let xm1 = x.saturating_sub(1);
                let xp1 = (x + 1).min(w - 1);
                let xp2 = (x + 2).min(w - 1);
                let c = rgb(&src_row[x], 10, mask as u32);
                let p0 = rgb(&src_row[xm2], 10, mask as u32);
                let p1 = rgb(&src_row[xm1], 10, mask as u32);
                let p3 = rgb(&src_row[xp1], 10, mask as u32);
                let p4 = rgb(&src_row[xp2], 10, mask as u32);
                let out = std::array::from_fn(|ch| {
                    let cv = c[ch] as i32;
                    let d0 = clamp_diff(p0[ch] as i32, cv, thresh)
                        + clamp_diff(p4[ch] as i32, cv, thresh);
                    let d1 = clamp_diff(p1[ch] as i32, cv, thresh)
                        + clamp_diff(p3[ch] as i32, cv, thresh);
                    (cv + ((t0 * d0 + t1 * d1 + 64) >> 7)).clamp(0, mask) as u32
                });
                let mut tmp = src_row[x];
                put_rgb(&mut tmp, 10, out);
                *dst = tmp;
            }
        }
    };

    let vert_row = |ring: &[[u8; 4]],
                    ym2: usize,
                    ym1: usize,
                    yc: usize,
                    yp1: usize,
                    yp2: usize,
                    out_row: &mut [[u8; 4]]| {
        if srgb {
            let r_m2 = &ring[ym2..ym2 + w];
            let r_m1 = &ring[ym1..ym1 + w];
            let r_c = &ring[yc..yc + w];
            let r_p1 = &ring[yp1..yp1 + w];
            let r_p2 = &ring[yp2..yp2 + w];
            let chunks = w / 4;
            let tail = chunks * 4;
            let m2_c = r_m2[..tail].as_flattened().as_chunks::<16>().0;
            let m1_c = r_m1[..tail].as_flattened().as_chunks::<16>().0;
            let rc_c = r_c[..tail].as_flattened().as_chunks::<16>().0;
            let p1_c = r_p1[..tail].as_flattened().as_chunks::<16>().0;
            let p2_c = r_p2[..tail].as_flattened().as_chunks::<16>().0;
            let o_c = out_row[..tail].as_flattened_mut().as_chunks_mut::<16>().0;
            for (((((b0, b1), bc), b3), b4), dst) in
                m2_c.iter().zip(m1_c).zip(rc_c).zip(p1_c).zip(p2_c).zip(o_c)
            {
                *dst = wiener_16bytes(b0, b1, bc, b3, b4, t0_16, t1_16, thresh_16);
            }
            for x in tail..w {
                out_row[x] = wiener_px(
                    r_m2[x], r_m1[x], r_c[x], r_p1[x], r_p2[x], t0_16, t1_16, thresh_16,
                );
            }
        } else {
            for x in 0..w {
                let c = rgb(&ring[yc + x], 10, mask as u32);
                let p0 = rgb(&ring[ym2 + x], 10, mask as u32);
                let p1 = rgb(&ring[ym1 + x], 10, mask as u32);
                let p3 = rgb(&ring[yp1 + x], 10, mask as u32);
                let p4 = rgb(&ring[yp2 + x], 10, mask as u32);
                let out = std::array::from_fn(|ch| {
                    let cv = c[ch] as i32;
                    let d0 = clamp_diff(p0[ch] as i32, cv, thresh)
                        + clamp_diff(p4[ch] as i32, cv, thresh);
                    let d1 = clamp_diff(p1[ch] as i32, cv, thresh)
                        + clamp_diff(p3[ch] as i32, cv, thresh);
                    (cv + ((t0 * d0 + t1 * d1 + 64) >> 7)).clamp(0, mask) as u32
                });
                put_rgb(&mut out_row[x], 10, out);
            }
        }
    };

    let threads = crate::parallel::num_threads();
    if w * h >= 500_000 && threads > 1 && h >= 40 {
        let bands = threads.min(12).min(h / 16);
        struct Band<'a> {
            y0: usize,
            y1: usize,
            top_halo: Vec<[u8; 4]>,
            bot_halo: Vec<[u8; 4]>,
            pixels: &'a mut [[u8; 4]],
        }
        struct Halo {
            y0: usize,
            y1: usize,
            top: Vec<[u8; 4]>,
            bot: Vec<[u8; 4]>,
        }
        // Snapshot the 2-row top/bottom halos before splitting `p` mutably.
        let mut halos: Vec<Halo> = Vec::with_capacity(bands);
        for t in 0..bands {
            let y0 = t * h / bands;
            let y1 = (t + 1) * h / bands;
            let mut top_halo = vec![[0u8; 4]; 2 * w];
            let mut bot_halo = vec![[0u8; 4]; 2 * w];
            let tm2 = y0.saturating_sub(2);
            let tm1 = y0.saturating_sub(1);
            top_halo[..w].copy_from_slice(&p[tm2 * w..(tm2 + 1) * w]);
            top_halo[w..2 * w].copy_from_slice(&p[tm1 * w..(tm1 + 1) * w]);
            let bp0 = y1.min(h - 1);
            let bp1 = (y1 + 1).min(h - 1);
            bot_halo[..w].copy_from_slice(&p[bp0 * w..(bp0 + 1) * w]);
            bot_halo[w..2 * w].copy_from_slice(&p[bp1 * w..(bp1 + 1) * w]);
            halos.push(Halo {
                y0,
                y1,
                top: top_halo,
                bot: bot_halo,
            });
        }
        let mut jobs: Vec<Band<'_>> = Vec::with_capacity(bands);
        let mut rem = &mut p[..];
        for h_item in halos {
            let (slice, rest) = rem.split_at_mut((h_item.y1 - h_item.y0) * w);
            rem = rest;
            jobs.push(Band {
                y0: h_item.y0,
                y1: h_item.y1,
                top_halo: h_item.top,
                bot_halo: h_item.bot,
                pixels: slice,
            });
        }
        crate::parallel::for_each_mut(&mut jobs, |_, job| {
            let mut local_ring = vec![[0u8; 4]; 5 * w];
            let (y0, y1) = (job.y0, job.y1);
            let mut primed_up_to: Option<usize> = None;
            let prime_row = |gy: usize,
                             pixels: &[[u8; 4]],
                             ring: &mut [[u8; 4]],
                             primed: &mut Option<usize>| {
                if primed.is_some_and(|p_max| gy <= p_max) {
                    return;
                }
                let src = if gy < y0 {
                    if gy + 2 == y0 {
                        &job.top_halo[..w]
                    } else {
                        &job.top_halo[w..2 * w]
                    }
                } else if gy >= y1 {
                    if gy == y1 {
                        &job.bot_halo[..w]
                    } else {
                        &job.bot_halo[w..2 * w]
                    }
                } else {
                    let ly = gy - y0;
                    &pixels[ly * w..(ly + 1) * w]
                };
                horiz_row(src, &mut ring[(gy % 5) * w..(gy % 5 + 1) * w]);
                *primed = Some(gy);
            };
            let start_r = y0.saturating_sub(2);
            let init_end = (y0 + 2).min(h - 1);
            for r in start_r..=init_end {
                prime_row(r, job.pixels, &mut local_ring, &mut primed_up_to);
            }
            for y in y0..y1 {
                let r_next = (y + 2).min(h - 1);
                prime_row(r_next, job.pixels, &mut local_ring, &mut primed_up_to);
                let ym2 = (y.saturating_sub(2) % 5) * w;
                let ym1 = (y.saturating_sub(1) % 5) * w;
                let yc = (y % 5) * w;
                let yp1 = ((y + 1).min(h - 1) % 5) * w;
                let yp2 = ((y + 2).min(h - 1) % 5) * w;
                let ly = y - y0;
                vert_row(
                    &local_ring,
                    ym2,
                    ym1,
                    yc,
                    yp1,
                    yp2,
                    &mut job.pixels[ly * w..(ly + 1) * w],
                );
            }
        });
        return;
    }

    // Prime initial 3 rows (for y=0, 1, 2)
    for r in 0..3 {
        horiz_row(&p[r * w..(r + 1) * w], &mut ring[(r % 5) * w..(r % 5 + 1) * w]);
    }
    for y in 0..h {
        if y + 2 < h && y + 2 >= 3 {
            let r = y + 2;
            horiz_row(&p[r * w..(r + 1) * w], &mut ring[(r % 5) * w..(r % 5 + 1) * w]);
        }
        let ym2 = (y.saturating_sub(2) % 5) * w;
        let ym1 = (y.saturating_sub(1) % 5) * w;
        let yc = (y % 5) * w;
        let yp1 = ((y + 1).min(h - 1) % 5) * w;
        let yp2 = ((y + 2).min(h - 1) % 5) * w;
        vert_row(ring, ym2, ym1, yc, yp1, yp2, &mut p[y * w..(y + 1) * w]);
    }
}

/// Fit optimal symmetric 5-tap edge-clamped Wiener filter taps on subsampled pixels.
#[cfg(feature = "encode")]
pub(super) fn fit_wiener(
    source: &[[u8; 4]],
    recon: &[[u8; 4]],
    info: ClipInfo,
    step: i32,
) -> Option<Wiener> {
    let (w, h) = (info.width as usize, info.height as usize);
    if w < 5 || h < 5 {
        return None;
    }
    let (bits, mask) = super::super::layout(info.color);
    let s8 = if bits == 8 { step } else { step >> 2 };
    let thresh = ((s8 / 4) * 3 / 2).clamp(10, 48) as u8;
    let thresh_native = if bits == 8 {
        i32::from(thresh)
    } else {
        i32::from(thresh) << 2
    };
    let stride = w.max(h).div_ceil(160).max(1);
    let (mut s00, mut s01, mut s11, mut b0, mut b1) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for y in (2..h - 2).step_by(stride) {
        for x in (2..w - 2).step_by(stride) {
            let src = rgb(&source[y * w + x], bits, mask);
            let c = rgb(&recon[y * w + x], bits, mask);
            let xm2 = rgb(&recon[y * w + x - 2], bits, mask);
            let xm1 = rgb(&recon[y * w + x - 1], bits, mask);
            let xp1 = rgb(&recon[y * w + x + 1], bits, mask);
            let xp2 = rgb(&recon[y * w + x + 2], bits, mask);
            let ym2 = rgb(&recon[(y - 2) * w + x], bits, mask);
            let ym1 = rgb(&recon[(y - 1) * w + x], bits, mask);
            let yp1 = rgb(&recon[(y + 1) * w + x], bits, mask);
            let yp2 = rgb(&recon[(y + 2) * w + x], bits, mask);
            for ch in 0..3 {
                let wt = if ch == 1 { 2.0 } else { 1.0 };
                let cv = c[ch] as i32;
                let sv = src[ch] as i32;
                let d0 = (clamp_diff(xm2[ch] as i32, cv, thresh_native)
                    + clamp_diff(xp2[ch] as i32, cv, thresh_native)
                    + clamp_diff(ym2[ch] as i32, cv, thresh_native)
                    + clamp_diff(yp2[ch] as i32, cv, thresh_native)) as f64
                    / 128.0;
                let d1 = (clamp_diff(xm1[ch] as i32, cv, thresh_native)
                    + clamp_diff(xp1[ch] as i32, cv, thresh_native)
                    + clamp_diff(ym1[ch] as i32, cv, thresh_native)
                    + clamp_diff(yp1[ch] as i32, cv, thresh_native)) as f64
                    / 128.0;
                let err = (sv - cv) as f64;
                s00 += wt * d0 * d0;
                s01 += wt * d0 * d1;
                s11 += wt * d1 * d1;
                b0 += wt * d0 * err;
                b1 += wt * d1 * err;
            }
        }
    }
    let reg = 16.0;
    s00 += reg;
    s11 += reg;
    let det = s00 * s11 - s01 * s01;
    if det.abs() < 1e-6 {
        return None;
    }
    let t0 = ((b0 * s11 - b1 * s01) / det).round().clamp(-16.0, 16.0) as i8;
    let t1 = ((b1 * s00 - b0 * s01) / det).round().clamp(-16.0, 28.0) as i8;
    if (t0 == 0 && t1 == 0) || 128 - 2 * i32::from(t0) - 2 * i32::from(t1) <= 16 {
        return None;
    }
    Some(Wiener { t0, t1, thresh })
}
