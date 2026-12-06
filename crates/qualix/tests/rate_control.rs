#![cfg(feature = "encode")]
use qualix::{
    ADAPTIVE_QUANTIZATION, ClipInfo, Color, DEFAULT_BUDGET, Decoder, Encoder, RateMode, RateReport,
};
use std::io::{self, BufReader, Cursor};

fn metadata(color: Color) -> ClipInfo {
    ClipInfo {
        width: 37,
        height: 23,
        frames: 9,
        fps_num: 24000,
        fps_den: 1001,
        key_interval: 4,
        color,
        drop_bits: 0,
    }
}
fn sequence(h: ClipInfo) -> Vec<u8> {
    let mut out = Vec::new();
    let mut seed = 33u32;
    let mut prev = Vec::new();
    for n in 0..h.frames {
        if n % 4 == 1 || n % 4 == 2 {
            out.extend_from_slice(&prev);
            continue;
        }
        prev.clear();
        for i in 0..h.width * h.height {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let p = match h.color {
                Color::Srgb8 => (seed & 0xffffff) | (((i / h.width / 5 + n) % 3) * 127) << 24,
                _ => (seed & 0x3fffffff) | (((i / h.width / 4 + n) % 4) << 30),
            };
            prev.extend(p.to_le_bytes());
        }
        out.extend_from_slice(&prev);
    }
    out
}
fn encode(h: ClipInfo, src: &[u8], mode: RateMode, bps: u64) -> io::Result<(Vec<u8>, RateReport)> {
    let mut out = Vec::new();
    let report =
        Encoder::new(io::sink(), h)?.encode_bitrate(&mut Cursor::new(src), &mut out, mode, bps)?;
    Ok((out, report))
}
fn sizes(bytes: &[u8], h: ClipInfo) -> Vec<(usize, usize)> {
    let mut pos = 32;
    (0..h.frames)
        .map(|_| {
            let field = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            let used = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
            assert!(
                used <= field - 4
                    && bytes[pos + 8 + used..pos + 4 + field]
                        .iter()
                        .all(|&v| v == 0)
            );
            pos += 4 + field;
            (4 + field, used)
        })
        .collect()
}

#[test]
fn file_and_frame_budgets_include_fractional_cadence_and_partial_gop() {
    for color in [Color::Srgb8, Color::Pq10, Color::Hlg10] {
        let h = metadata(color);
        let src = sequence(h);
        for mode in [RateMode::Cbr, RateMode::Vbr] {
            let bps = 60091;
            let (file, report) = encode(h, &src, mode, bps).unwrap();
            let target = (bps * u64::from(h.frames) * u64::from(h.fps_den)
                / (8 * u64::from(h.fps_num))) as usize;
            assert_eq!(file[7], ADAPTIVE_QUANTIZATION);
            let fields = sizes(&file, h);
            assert_eq!(
                fields.iter().map(|v| v.0).sum::<usize>() + 32 + 3 * 8,
                file.len()
            );
            assert_eq!(file.len() as u64, report.bytes);
            if mode == RateMode::Cbr {
                assert_eq!(target, file.len());
                assert!(report.max_packet - report.min_packet <= 1);
            } else {
                assert!(file.len() <= target && report.padding_bytes == 0);
                assert!(report.max_packet > report.min_packet * 3);
            }
            let mut d = Decoder::open(
                BufReader::with_capacity(3, Cursor::new(&file)),
                DEFAULT_BUDGET,
            )
            .unwrap();
            let frames: Vec<Vec<u8>> = (0..h.frames)
                .map(|i| d.decode(i).unwrap().pixels.to_vec())
                .collect();
            let mut exact = 0;
            for (recon, orig) in frames
                .iter()
                .zip(src.chunks_exact(h.frame_bytes().unwrap()))
            {
                exact += u32::from(recon == orig);
                for (a, b) in recon
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(orig.as_chunks::<4>().0.iter())
                {
                    let mask = if color == Color::Srgb8 { 255 } else { 192 };
                    assert_eq!(a[3] & mask, b[3] & mask);
                }
            }
            assert_eq!(exact, report.exact_frames);
            for i in [8, 2, 4, 3, 7, 0, 5] {
                assert_eq!(d.decode(i).unwrap().pixels, frames[i as usize]);
                let mut cold = Decoder::open(Cursor::new(&file), DEFAULT_BUDGET).unwrap();
                assert_eq!(cold.decode(i).unwrap().pixels, frames[i as usize]);
            }
        }
    }
}

#[test]
fn vbr_stops_at_exact_samples_and_cbr_pads_the_same_picture() {
    let h = metadata(Color::Pq10);
    let src = sequence(h);
    let (v, r) = encode(h, &src, RateMode::Vbr, 3_000_000).unwrap();
    let mut fixed = Encoder::new(Vec::new(), h).unwrap();
    for p in src.chunks_exact(h.frame_bytes().unwrap()) {
        fixed.write_frame(p).unwrap();
    }
    assert!(r.fixed_lossless_stream && r.padding_bytes == 0);
    assert_eq!(v, fixed.finish().unwrap());
    let (c, r) = encode(h, &src, RateMode::Cbr, 3_000_000).unwrap();
    assert!(r.padding_bytes > 0 && r.exact_frames == h.frames);
    let mut d = Decoder::open(Cursor::new(c), DEFAULT_BUDGET).unwrap();
    for (i, f) in src.chunks_exact(h.frame_bytes().unwrap()).enumerate() {
        assert_eq!(d.decode(i as u32).unwrap().pixels, f);
    }
    assert!(encode(h, &src, RateMode::Cbr, 10).is_err());
    assert!(encode(h, &src[..src.len() - 1], RateMode::Vbr, 2_000_000).is_err());
    assert!(
        Encoder::new(
            Vec::new(),
            ClipInfo {
                drop_bits: ADAPTIVE_QUANTIZATION,
                ..h
            }
        )
        .is_err()
    );
}

fn one_frame(body: &[u8], w: u32, height: u32) -> Vec<u8> {
    let mut b = b"QLX\x08\x20\x00\x01\xff".to_vec();
    for v in [w, height, 24, 1, 1, 1] {
        b.extend(v.to_le_bytes());
    }
    b.extend((body.len() as u32 + 4).to_le_bytes());
    b.extend((body.len() as u32).to_le_bytes());
    b.extend(body);
    b.extend(32u64.to_le_bytes());
    b
}
#[test]
fn independent_adaptive_vectors_and_invalid_boundaries() {
    // Minimal cosine key packet: Dc intra with zero residuals fills midpoint 128 grey.
    // [kind=8, alpha_mode=1, alpha=127, step=4u16, flags=0, tile_byte=0, arith 5B]
    let tile = one_frame(&[8, 1, 127, 4, 0, 0, 0, 0, 0, 0, 0, 0], 3, 2);
    let frame = [128, 128, 128, 127].repeat(6);
    assert_eq!(
        Decoder::open(Cursor::new(&tile), DEFAULT_BUDGET)
            .unwrap()
            .decode(0)
            .unwrap()
            .pixels,
        frame
    );
    // 2x1 grid with one-bit wrapped red residuals: signed -1, 0 -> full red at both endpoints.
    let grid = one_frame(&[5, 1, 222, 2, 0, 1, 0, 0, 1, 0, 1], 3, 1);
    assert_eq!(
        Decoder::open(Cursor::new(&grid), DEFAULT_BUDGET)
            .unwrap()
            .decode(0)
            .unwrap()
            .pixels,
        [255, 0, 0, 222].repeat(3)
    );
    // Solid fill vector.
    let solid = one_frame(&[6, 1, 90, 11, 22, 33, 0], 3, 2);
    assert_eq!(
        Decoder::open(Cursor::new(&solid), DEFAULT_BUDGET)
            .unwrap()
            .decode(0)
            .unwrap()
            .pixels,
        [11, 22, 33, 90].repeat(6)
    );
    for body in [
        &[8, 1, 255, 0, 0, 0, 0][..],                       // step = 0
        &[8, 1, 255, 1, 0, 0, 0, 0, 0, 0, 0, 0],            // step = 1 (< 2)
        &[8, 1, 0, 4, 0, 1, 0, 0, 0, 0, 0, 0],              // prediction = 1 on key
        &[8, 1, 0, 4, 0, 8, 0, 0, 0, 0, 0, 0],              // scroll on key
        &[8, 1, 0, 4, 0, 0, 0x20, 0, 0, 0, 0, 0],           // reserved tile_byte bit
        &[8, 1, 0, 4, 0, 0, 0x10, 0, 0, 0, 0, 0],           // ccc without ibc
        &[8, 1, 0, 4, 0, 0, 0x01, 0, 0, 0, 0, 0],           // tile_count = 2 > mb_rows (1)
        &[8, 1, 0, 4, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0],    // invalid wiener thresh = 0
        &[8, 1, 0, 4, 0, 32, 0, 25, 0, 1, 0, 0, 0, 0, 0],   // invalid wiener |t0| > 24
        &[8, 1, 127, 4, 0, 0, 0, 0, 0, 0, 0, 0, 99],        // trailing cosine data
        &[5, 1, 0, 0, 0, 1, 0, 0],
        &[5, 1, 0, 1, 0, 1, 0, 0, 0, 16],
        &[6, 0, 0, 0, 0, 0],
        &[7, 0],
        &[9, 1, 0, 0],
        &[10, 0],                                        // shared key back = 0
        &[10, 1],                                        // shared key on group 0
        &[],
    ] {
        let mut d = Decoder::open(Cursor::new(one_frame(body, 3, 2)), DEFAULT_BUDGET).unwrap();
        assert!(d.decode(0).is_err(), "{body:?}");
    }
    for (at, v) in [(35, 128), (36, 255), (32, 3)] {
        let mut corrupt = tile.clone();
        corrupt[at] = v;
        let mut d = Decoder::open(Cursor::new(corrupt), DEFAULT_BUDGET).unwrap();
        assert!(d.decode(0).is_err());
    }
}

#[test]
fn random_alpha_crosses_scratch_blocks_without_changing_one_sample() {
    let h = ClipInfo {
        width: 65,
        height: 67,
        frames: 2,
        key_interval: 2,
        ..metadata(Color::Srgb8)
    };
    let mut state = 871u32;
    let mut source = vec![0; h.frame_bytes().unwrap() * 2];
    for channel in &mut source {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *channel = (state >> 24) as u8;
    }
    let (file, _) = encode(h, &source, RateMode::Cbr, 1_200_000).unwrap();
    let mut d = Decoder::open(
        BufReader::with_capacity(7, Cursor::new(file)),
        DEFAULT_BUDGET,
    )
    .unwrap();
    for (i, a) in source.chunks_exact(h.frame_bytes().unwrap()).enumerate() {
        let b = d.decode(i as u32).unwrap().pixels;
        assert!(
            a.as_chunks::<4>()
                .0
                .iter()
                .zip(b.as_chunks::<4>().0.iter())
                .all(|(a, b)| a[3] == b[3])
        );
    }
    assert!(encode(h, &source, RateMode::Cbr, 30_000).is_err());
}

#[test]
fn static_detail_can_improve_across_consecutive_constant_rate_packets() {
    let h = ClipInfo {
        width: 68,
        height: 47,
        frames: 12,
        key_interval: 12,
        ..metadata(Color::Srgb8)
    };
    let one = &sequence(h)[..h.frame_bytes().unwrap()];
    let (file, _) = encode(h, &one.repeat(h.frames as usize), RateMode::Cbr, 70_000).unwrap();
    let mut decoder = Decoder::open(Cursor::new(file), DEFAULT_BUDGET).unwrap();
    let mut errors = Vec::new();
    for i in 0..h.frames {
        let p = decoder.decode(i).unwrap().pixels;
        errors.push(
            p.iter()
                .zip(one)
                .map(|(&a, &b)| u64::from(a.abs_diff(b)).pow(2))
                .sum::<u64>(),
        );
    }
    assert!(errors.last().unwrap() < &errors[0]);
}

#[test]
fn sparse_alpha_runs_propagate_down_rows_and_update_a_delta_in_place() {
    // Solid black. Change alpha on x=1 of row zero. The row below copies it.
    let key = [6, 3, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 33, 0, 0, 0, 0];
    let mut file = one_frame(&key, 3, 2);
    let index = file.split_off(file.len() - 8);
    file[24..28].copy_from_slice(&2u32.to_le_bytes());
    file[28..32].copy_from_slice(&2u32.to_le_bytes());
    let delta = [7u8, 4, 1, 0, 0, 0, 4, 0, 0, 0, 1, 0, 88];
    file.extend((delta.len() as u32 + 4).to_le_bytes());
    file.extend((delta.len() as u32).to_le_bytes());
    file.extend(delta);
    file.extend(index);
    let mut d = Decoder::open(Cursor::new(file), DEFAULT_BUDGET).unwrap();
    for (i, expected) in [[255, 33, 255, 255, 33, 255], [255, 33, 255, 255, 88, 88]]
        .iter()
        .enumerate()
    {
        let p = d.decode(i as u32).unwrap().pixels;
        assert!(
            p.as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[3])
                .eq(expected.iter().copied())
        );
    }
    for (pos, v) in [(1, 4), (2, 7), (6, 6), (10, 6)] {
        let mut bad = key;
        bad[pos] = v;
        let mut d = Decoder::open(Cursor::new(one_frame(&bad, 3, 2)), DEFAULT_BUDGET).unwrap();
        assert!(d.decode(0).is_err());
    }
}

#[test]
fn region_planes_and_sparse_repairs_preserve_alpha_on_odd_widths() {
    // Two horizontal bands and independent channel slopes, hand-packed.
    let mut body = vec![9, 1, 81];
    for (dx, dy, center) in [(1i16, 0i16, 250u8), (0, -2, 73), (0, 0, 111)] {
        body.push(if dx != 0 { 128 } else { 0 });
        body.extend(dx.to_le_bytes());
        body.extend(dy.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.push(center);
        if dx != 0 {
            body.push(0);
        }
        body.extend(3u16.to_le_bytes());
        body.push(center);
        if dx != 0 {
            body.push(1);
        }
    }
    body.extend([1, 2, 0, 0b00000001, 0b00000010]); // R endpoints at positions zero and nine.
    let clip = one_frame(&body, 5, 3);
    let mut d = Decoder::open(
        BufReader::with_capacity(1, Cursor::new(&clip)),
        DEFAULT_BUDGET,
    )
    .unwrap();
    let p = d.decode(0).unwrap().pixels.as_chunks::<4>().0;
    for (i, pixel) in p.iter().enumerate() {
        assert_eq!(
            *pixel,
            [
                if [0, 9].contains(&i) {
                    0
                } else if i < 5 {
                    250 + i as u8
                } else {
                    250
                },
                73 - 2 * (i / 5) as u8,
                111,
                81
            ]
        );
    }
    *body.last_mut().unwrap() = 128;
    let mut bad = Decoder::open(Cursor::new(one_frame(&body, 5, 3)), DEFAULT_BUDGET).unwrap();
    assert!(bad.decode(0).is_err());
}

#[test]
fn adaptive_admission_includes_displacement_window() {
    let h = ClipInfo {
        width: 85,
        height: 140,
        frames: 1,
        key_interval: 1,
        ..metadata(Color::Srgb8)
    };
    let b = one_frame(&[6, 1, 255, 10, 15, 20, 0], h.width, h.height);
    let fixed = h.frame_bytes().unwrap() + 8 + 96 * 1024;
    let scratch = 4 * h.width as usize * 115 + h.width.div_ceil(16) as usize * 8;
    let budget = fixed + scratch;
    assert!(Decoder::open(Cursor::new(&b), budget - 1).is_err());
    assert!(Decoder::open(Cursor::new(b), budget).is_ok());

    let uhd8k = one_frame(&[6, 1, 255, 10, 15, 20, 0], 7680, 4320);
    assert!(Decoder::open(Cursor::new(uhd8k), DEFAULT_BUDGET).is_ok());
}

#[test]
fn adaptive_shared_keys_round_trip_and_seek_identically() {
    let h = ClipInfo {
        width: 64,
        height: 40,
        frames: 12,
        key_interval: 4,
        ..metadata(Color::Srgb8)
    };
    let fb = h.frame_bytes().unwrap();
    let mut base_frame = Vec::with_capacity(fb);
    let mut seed = 424242u32;
    for y in 0..h.height {
        for x in 0..h.width {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let n = ((seed >> 24) & 31) as u8;
            let r = (((x * 7 + y * 5) & 223) as u8).saturating_add(n);
            let g = ((((x * 3) ^ (y * 11)) & 223) as u8).saturating_add(n);
            let b = ((((x + y) * 9) & 223) as u8).saturating_add(n);
            base_frame.extend_from_slice(&[r, g, b, 255]);
        }
    }
    // GOP 0: base gradient + motion; GOP 1: repeats key 0 exactly; GOP 2: patches small corner badge.
    let mut src = Vec::with_capacity(fb * h.frames as usize);
    for n in 0..h.frames {
        let mut frame = base_frame.clone();
        if n >= 8 {
            for y in 4..20 {
                for x in 4..20 {
                    let i = (y * h.width + x) as usize * 4;
                    frame[i..i + 4].copy_from_slice(&[240, 20, 20, 255]);
                }
            }
        } else if (1..4).contains(&n) {
            for y in 16..24 {
                for x in 20..36 {
                    let i = (y * h.width + x) as usize * 4;
                    frame[i..i + 4].copy_from_slice(&[20, 230, 80, 255]);
                }
            }
        }
        src.extend_from_slice(&frame);
    }

    let key_tags = |bytes: &[u8]| -> Vec<u8> {
        let sizes = sizes(bytes, h);
        let mut pos = 32usize;
        let mut tags = Vec::new();
        for (i, (slot, used)) in sizes.into_iter().enumerate() {
            if (i as u32).is_multiple_of(h.key_interval) {
                assert!(used > 0);
                tags.push(bytes[pos + 8]);
            }
            pos += slot;
        }
        tags
    };

    for mode in [RateMode::Vbr, RateMode::Cbr] {
        let (clip, _) = encode(h, &src, mode, 100_000).unwrap();
        assert_eq!(clip[7], ADAPTIVE_QUANTIZATION);
        let tags = key_tags(&clip);
        assert_eq!(tags[1], 10, "repeated key 4 must share key 0 ({mode:?}): {tags:?}");
        assert_eq!(tags[2], 10, "small corner patch on key 8 must share key 0 ({mode:?}): {tags:?}");

        let mut seq = Decoder::open(Cursor::new(&clip), DEFAULT_BUDGET).unwrap();
        let seq_frames: Vec<Vec<u8>> = (0..h.frames)
            .map(|i| seq.decode(i).unwrap().pixels.to_vec())
            .collect();
        for i in [8u32, 4, 11, 5, 9, 0, 8, 4] {
            assert_eq!(seq.decode(i).unwrap().pixels, seq_frames[i as usize]);
            let mut cold = Decoder::open(Cursor::new(&clip), DEFAULT_BUDGET).unwrap();
            assert_eq!(cold.decode(i).unwrap().pixels, seq_frames[i as usize]);
        }
    }

    let mut raw_bytes = Vec::new();
    Encoder::new(io::sink(), h)
        .unwrap()
        .with_raw_keys()
        .encode_bitrate(&mut Cursor::new(&src), &mut raw_bytes, RateMode::Vbr, 100_000)
        .unwrap();
    assert_eq!(raw_bytes[7], ADAPTIVE_QUANTIZATION);
    let raw_tags = key_tags(&raw_bytes);
    assert!(raw_tags.iter().all(|&t| t != 10), "with_raw_keys emitted shared key: {raw_tags:?}");
}

#[test]
fn vbr_can_refine_a_lossy_hold_after_a_cut() {
    let h = ClipInfo {
        width: 64,
        height: 40,
        frames: 18,
        key_interval: 18,
        ..metadata(Color::Srgb8)
    };
    let mut pixels = Vec::new();
    let mut seed = 89172u32;
    for _ in 0..3 {
        let shot: Vec<u8> = (0..h.width * h.height)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed | 0xff00_0000).to_le_bytes()
            })
            .collect();
        pixels.extend(shot.repeat(6));
    }
    let (clip, _) = encode(h, &pixels, RateMode::Vbr, 110000).unwrap();
    let mut decoder = Decoder::open(Cursor::new(&clip), DEFAULT_BUDGET).unwrap();
    let size = h.frame_bytes().unwrap();
    for frame in [0, 6, 12] {
        let source = &pixels[frame * size..(frame + 1) * size];
        let error = |p: &[u8]| {
            p.iter()
                .zip(source)
                .map(|(&a, &b)| i64::from(a.abs_diff(b)).pow(2))
                .sum::<i64>()
        };
        let initial = error(decoder.decode(frame as u32).unwrap().pixels);
        let refined = error(decoder.decode(frame as u32 + 5).unwrap().pixels);
        assert!(refined * 100 < initial * 90, "{frame} {initial} {refined}");
    }
}
