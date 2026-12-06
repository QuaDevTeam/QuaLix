use super::{CosineSearch, decode, scroll::Scroll};
use crate::{ClipInfo, Color};
use std::io::Read;

fn decode_slice(
    data: &[u8],
    info: ClipInfo,
    out: &mut [[u8; 4]],
    key: bool,
    scratch: &mut Vec<u8>,
) -> std::io::Result<()> {
    let mut r = data.take(data.len() as u64);
    decode(&mut r, info, out, key, scratch)?;
    if r.limit() != 0 {
        return Err(crate::invalid("trailing bytes"));
    }
    Ok(())
}

fn info(color: Color, width: u32, height: u32) -> ClipInfo {
    ClipInfo {
        width,
        height,
        frames: 2,
        key_interval: 2,
        fps_num: 24,
        fps_den: 1,
        color,
        drop_bits: 0,
    }
}
fn surface(info: ClipInfo) -> Vec<[u8; 4]> {
    let mut seed = 17u32;
    (0..info.width * info.height)
        .map(|_| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed.to_le_bytes()
        })
        .collect()
}

#[test]
fn scroll_reads_previous_rgb_and_keeps_destination_alpha() {
    for color in [Color::Srgb8, Color::Pq10, Color::Hlg10] {
        let info = info(color, 19, 23);
        let old = surface(info);
        let mask = if color == Color::Srgb8 {
            0xffffff
        } else {
            0x3fffffff
        };
        for (dx, dy) in [(0, 5), (0, -4), (3, 0), (-4, 0), (-3, -4), (4, 5)] {
            let rect = Scroll {
                x: 4,
                y: 5,
                w: 10,
                h: 12,
                dx,
                dy,
            };
            let mut bytes = Vec::new();
            rect.write(&mut bytes);
            let mut out = old.clone();
            Scroll::read(&mut &bytes[..], info)
                .unwrap()
                .apply(&mut out, info);
            for (i, (&a, &b)) in old.iter().zip(&out).enumerate() {
                let (x, y) = (i % 19, i / 19);
                let src = if (4..14).contains(&x) && (5..17).contains(&y) {
                    old[(y as i32 + dy) as usize * 19 + (x as i32 + dx) as usize]
                } else {
                    a
                };
                let expected = u32::from_le_bytes(src) & mask | u32::from_le_bytes(a) & !mask;
                assert_eq!(u32::from_le_bytes(b), expected);
            }
        }
        let rect = Scroll {
            x: 0,
            y: 0,
            w: 19,
            h: 23,
            dx: -1,
            dy: 0,
        };
        let mut bytes = Vec::new();
        rect.write(&mut bytes);
        assert!(Scroll::read(&mut &bytes[..], info).is_err());
    }
}

#[test]
fn cosine_v8_round_trips_colors_and_rejects_malformed_headers() {
    for color in [Color::Srgb8, Color::Pq10, Color::Hlg10] {
        // Odd dimensions exercise partial 8x8/16x16 blocks, intra, CfL, AQ, and loop filters.
        let info = info(color, 35, 27);
        let src_px = surface(info);
        let src: Vec<u8> = src_px.iter().flatten().copied().collect();
        let search = CosineSearch::new(&src, &[], info, (0, 0), true, 16_384).unwrap();
        let data = search.fit(16_384).unwrap();
        let mut out = surface(info);
        let orig_out = out.clone();
        decode_slice(&data, info, &mut out, true, &mut Vec::new()).unwrap();
        // Decoder must preserve destination alpha samples untouched.
        let alpha_mask = if color == Color::Srgb8 {
            0xff00_0000
        } else {
            0xc000_0000
        };
        for (a, b) in orig_out.iter().zip(&out) {
            assert_eq!(
                u32::from_le_bytes(*a) & alpha_mask,
                u32::from_le_bytes(*b) & alpha_mask
            );
        }
        // Keyframe decode must not depend on prior RGB canvas contents (causal intra check).
        let mut zero_out: Vec<[u8; 4]> = orig_out
            .iter()
            .map(|p| (u32::from_le_bytes(*p) & alpha_mask).to_le_bytes())
            .collect();
        let dirty_rgb: u32 = if color == Color::Srgb8 {
            200 | (100 << 8) | (50 << 16)
        } else {
            800 | (400 << 10) | (200 << 20)
        };
        let mut dirty_out: Vec<[u8; 4]> = orig_out
            .iter()
            .map(|p| ((u32::from_le_bytes(*p) & alpha_mask) | dirty_rgb).to_le_bytes())
            .collect();
        decode_slice(&data, info, &mut zero_out, true, &mut Vec::new()).unwrap();
        decode_slice(&data, info, &mut dirty_out, true, &mut Vec::new()).unwrap();
        assert_eq!(zero_out, dirty_out, "dirty canvas leaked into {color:?} key decode");

        // Invalid step/flags/tile_byte/scroll/wiener header combinations must be rejected.
        for bad_hdr in [
            [0, 0, 0, 0],     // step = 0
            [1, 0, 0, 0],     // step = 1 (< 2)
            [1, 64, 0, 0],    // step = 16385 (> 16384)
            [48, 0, 3, 0],    // prediction = 3
            [48, 0, 1, 0],    // key with prediction = 1
            [48, 0, 2, 0],    // key with prediction = 2
            [48, 0, 8, 0],    // key with has_scroll
            [48, 0, 8 | 2, 0], // intra with has_scroll
            [48, 0, 0, 0x20], // reserved tile_byte bit set
            [48, 0, 0, 0x10], // ccc_enabled without ibc_enabled
            [48, 0, 0, 0x05], // tile_count = 6 > mb_rows (2)
        ] {
            let mut b = data.clone();
            b[..4].copy_from_slice(&bad_hdr);
            assert!(decode_slice(&b, info, &mut out, true, &mut Vec::new()).is_err());
        }
        // Invalid Wiener filter parameters (flags |= 32).
        for wb in [
            [0u8, 0, 0],   // thresh == 0
            [25, 0, 1],    // t0 > 24
            [0, 33, 1],    // t1 > 32
            [20, 44, 1],   // center weight 128 - 2*t0 - 2*t1 <= 0
        ] {
            let mut b = vec![48, 0, 32, 0];
            b.extend_from_slice(&wb);
            b.extend_from_slice(&[0; 8]);
            assert!(decode_slice(&b, info, &mut out, true, &mut Vec::new()).is_err());
        }
    }

    // Repeating UI tile pattern exercises causal IBC + inter prediction.
    let info = info(Color::Srgb8, 64, 32);
    let mut tile_px = Vec::with_capacity(64 * 32 * 4);
    for y in 0..32usize {
        for x in 0..64usize {
            let tx = x % 16;
            let ty = y % 16;
            let r = ((tx * 17 + ty * 7) & 255) as u8;
            let g = if tx == 0 || ty == 0 { 240 } else { ((tx * 9 + ty * 13) & 255) as u8 };
            let b = ((tx ^ ty) * 15) as u8;
            tile_px.extend_from_slice(&[r, g, b, 255]);
        }
    }
    let key_search = CosineSearch::new(&tile_px, &[], info, (0, 0), true, 8192).unwrap();
    let key_pkt = key_search.fit(8192).unwrap();
    let mut out = vec![[0u8; 4]; 64 * 32];
    decode_slice(&key_pkt, info, &mut out, true, &mut Vec::new()).unwrap();
    let mse: u64 = tile_px
        .as_chunks::<4>()
        .0
        .iter()
        .zip(&out)
        .map(|(a, b)| (0..3).map(|c| u64::from(a[c].abs_diff(b[c])).pow(2)).sum::<u64>())
        .sum::<u64>()
        / (64 * 32 * 3);
    assert!(mse < 25, "repeating tile key MSE too high: {mse}");
}

#[test]
fn wide_motion_search_finds_a_scrolling_pane_with_stationary_chrome() {
    let info = info(Color::Srgb8, 192, 150);
    let old = surface(info);
    let mut a = old.clone();
    let expected = Scroll {
        x: 25,
        y: 16,
        w: 142,
        h: 81,
        dx: 0,
        dy: 47,
    };
    expected.apply(&mut a, info);
    let to_bytes = |a: &[[u8; 4]]| a.iter().flatten().copied().collect::<Vec<_>>();
    let found = super::find_scroll::find(&to_bytes(&a), &to_bytes(&old), info).unwrap();
    assert_eq!((found.dx, found.dy), (0, 47));
    let mut out = old.clone();
    found.apply(&mut out, info);
    let mismatches = |b: &[[u8; 4]]| a.iter().zip(b).filter(|(x, y)| x != y).count();
    assert!(mismatches(&out) < mismatches(&old) / 3);
}

#[test]
fn wide_opposite_sign_ibc_vectors_round_trip() {
    use super::coder::{CTX_IBC_DX, CTX_IBC_DY, CTX_IBC_KEEP, Reader, Writer};
    use super::read_ibc_mv;

    // 1) Direct coder round-trip when opposite-sign causal IBC vectors differ by > w.
    let (w, h) = (96usize, 48usize);
    let mvs = [[-80i32, 0], [80, -16], [-80, -16]];
    let mut writer = Writer::new();
    let mut last = [0i32; 2];
    for &mv in &mvs {
        if last != [0, 0] {
            writer.bit(CTX_IBC_KEEP, true);
        }
        writer.signed(CTX_IBC_DX, mv[0] - last[0]);
        writer.signed(CTX_IBC_DY, mv[1] - last[1]);
        last = mv;
    }
    let coded = writer.finish();
    let mut reader = Reader::new(&coded).unwrap();
    let mut dec_last = [0i32; 2];
    for &expected in &mvs {
        assert_eq!(read_ibc_mv(&mut reader, w, h, &mut dec_last).unwrap(), expected);
    }
    reader.finish().unwrap();

    // 2) Full 96x48 encode/decode with unique sprites placed on opposite canvas edges across rows.
    let info = info(Color::Srgb8, w as u32, h as u32);
    let mut frame = vec![[16u8, 24, 32, 255]; w * h];
    let stamp = |img: &mut [[u8; 4]], ox: usize, oy: usize, phase: usize| {
        for j in 0..16 {
            for i in 0..16 {
                let r = (((i + phase) * 29) ^ (j * 43)) as u8;
                let g = ((i * 19 + j * 37 + phase * 11) & 255) as u8;
                let b = (((i ^ j) * 51) & 255) as u8;
                img[(oy + j) * w + ox + i] = [r, g, b, 255];
            }
        }
    };
    stamp(&mut frame, 0, 0, 1);
    stamp(&mut frame, 80, 0, 1);
    stamp(&mut frame, 0, 16, 1);
    stamp(&mut frame, 80, 16, 2);
    stamp(&mut frame, 0, 32, 2);
    let src: Vec<u8> = frame.iter().flatten().copied().collect();
    let search = CosineSearch::new(&src, &[], info, (0, 0), true, 8192).unwrap();
    let pkt = search.fit(8192).unwrap();
    let mut recon = vec![[0u8; 4]; w * h];
    decode_slice(&pkt, info, &mut recon, true, &mut Vec::new()).unwrap();
    let mse: u64 = frame
        .iter()
        .zip(&recon)
        .map(|(a, b)| (0..3).map(|c| u64::from(a[c].abs_diff(b[c])).pow(2)).sum::<u64>())
        .sum::<u64>()
        / (w * h * 3) as u64;
    assert!(mse < 40, "wide opposite-sign IBC MSE too high: {mse}");
}

#[test]
fn encoder_reconstruction_matches_decoder_bit_for_bit() {
    for (color, w, h) in [
        (Color::Srgb8, 65u32, 43u32),
        (Color::Pq10, 65, 43),
        (Color::Hlg10, 96, 54),
    ] {
        let info = info(color, w, h);
        let fb = info.frame_bytes().unwrap();
        let make_frame = |shift: u32| -> Vec<u8> {
            let mut px = Vec::with_capacity(fb);
            let max_c = if color == Color::Srgb8 { 255u32 } else { 1023u32 };
            let sh = if color == Color::Srgb8 { 0u32 } else { 2u32 };
            for y in 0..h {
                for x in 0..w {
                    // Mix repeated sharp 8x8 UI glyphs (CCC + IBC), strong luma+chroma edges (CfL),
                    // and smooth gradients (AQ / Deblock / Wiener).
                    let (r, g, b) = if y < 24 {
                        let gx = (x + shift) % 16;
                        let gy = y % 12;
                        let c = match ((gx / 4 + gy / 4) % 4, (x / 16 + y / 12) % 2) {
                            (0, _) => [22, 26, 30],
                            (1, 0) => [240, 210, 60],
                            (2, _) => [60, 175, 230],
                            _ => [220, 70, 90],
                        };
                        (c[0] << sh, c[1] << sh, c[2] << sh)
                    } else {
                        let base_y = (x * 5 + y * 3 + shift * 7) % 200;
                        let tint = if (x / 8 + y / 8) % 2 == 0 { 45 } else { 0 };
                        let r = (base_y + tint).min(255) << sh;
                        let g = (base_y + 15).min(255) << sh;
                        let b = (base_y.saturating_sub(tint / 2)).min(255) << sh;
                        (r, g, b)
                    };
                    let a = if color == Color::Srgb8 {
                        if (x + y) % 11 == 0 { 0u32 } else { 255u32 }
                    } else {
                        3u32
                    };
                    let word = if color == Color::Srgb8 {
                        r | (g << 8) | (b << 16) | (a << 24)
                    } else {
                        (r.min(max_c)) | (g.min(max_c) << 10) | (b.min(max_c) << 20) | (a << 30)
                    };
                    px.extend_from_slice(&word.to_le_bytes());
                }
            }
            px
        };

        let f0 = make_frame(0);
        let f1 = make_frame(2);
        for tile_count in [1usize, 3usize] {
            let s0 = CosineSearch::new(&f0, &[], info, (0, 0), true, 12_000)
                .unwrap()
                .with_tile_count(tile_count);
            let (pkt0, enc_recon0) = s0.fit_with_recon(12_000).unwrap();
            let mut dec0: Vec<[u8; 4]> = vec![[0xaa, 0x55, 0x77, 0xff]; (w * h) as usize];
            // Initialize decoder surface with source alpha so alpha channels match `enc_recon0`.
            for (dst, src) in dec0.iter_mut().zip(f0.as_chunks::<4>().0.iter()) {
                super::super::set_alpha(dst, color, super::super::alpha(src, color));
            }
            decode_slice(&pkt0, info, &mut dec0, true, &mut Vec::new()).unwrap();
            let dec0_bytes: Vec<u8> = dec0.iter().flatten().copied().collect();
            assert_eq!(enc_recon0, dec0_bytes, "keyframe drift on {color:?} {w}x{h} tiles={tile_count}");

            // Delta frame with low-to-medium cap to trigger CfL (!cbf and cbf), AQ, Deblock, Wiener, CCC, IBC.
            for cap in [900usize, 3200, 9000] {
                let s1 = CosineSearch::new(&f1, &dec0_bytes, info, (0, 0), true, cap)
                    .unwrap()
                    .with_tile_count(tile_count);
                let (pkt1, enc_recon1) = s1.fit_with_recon(cap).unwrap();
                let mut dec1 = dec0.clone();
                for (dst, src) in dec1.iter_mut().zip(f1.as_chunks::<4>().0.iter()) {
                    super::super::set_alpha(dst, color, super::super::alpha(src, color));
                }
                if let Err(e) = decode_slice(&pkt1, info, &mut dec1, false, &mut Vec::new()) {
                    panic!(
                        "decode failed on {color:?} {w}x{h} tiles={tile_count} cap={cap} step={} flags={:#04x}: {e:?}",
                        u16::from_le_bytes([pkt1[0], pkt1[1]]),
                        pkt1[2]
                    );
                }
                let dec1_bytes: Vec<u8> = dec1.iter().flatten().copied().collect();
                assert_eq!(enc_recon1, dec1_bytes, "delta frame drift on {color:?} {w}x{h} tiles={tile_count} cap={cap}");
            }
        }
    }
}

#[test]
fn ibc_rejects_right_macroblock_in_current_row_and_matches_dirty_canvas() {
    assert!(super::intra::valid_ibc(16, 16, 16, 24, 8, 8, 64, 64, 16, -8).is_err());
    assert!(super::intra::valid_ibc(16, 16, 16, 24, 8, 8, 64, 64, 9, -8).is_err());
    assert!(super::intra::valid_ibc(16, 16, 16, 24, 8, 8, 64, 64, 8, -8).is_ok());

    let (w, h) = (64usize, 32usize);
    let info = info(Color::Srgb8, w as u32, h as u32);
    let mut src = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let px = if y < 16 {
                [32u8, 64, 96, 255]
            } else if y < 24 {
                [((x * 3 + 40) & 255) as u8, 120, 180, 255]
            } else {
                [0u8, 0, 0, 255]
            };
            src.extend_from_slice(&px);
        }
    }
    let search = CosineSearch::new(&src, &[], info, (0, 0), true, 4096).unwrap();
    let (pkt, enc_recon) = search.fit_with_recon(4096).unwrap();
    let mut dec = vec![[0xab, 0xcd, 0xef, 0xff]; w * h];
    decode_slice(&pkt, info, &mut dec, true, &mut Vec::new()).unwrap();
    let dec_bytes: Vec<u8> = dec.iter().flatten().copied().collect();
    assert_eq!(enc_recon, dec_bytes);
}
