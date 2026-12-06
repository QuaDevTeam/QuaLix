use super::*;

#[test]
fn a_solid_key_uses_one_fill_across_block_boundaries() {
    let h = info(321, 75, 1, Color::Hlg10);
    let pixels = [23, 71, 255, 136].repeat((h.width * h.height) as usize);
    let bytes = encode(h, std::slice::from_ref(&pixels));
    assert_eq!(opcodes(&bytes), [0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        Decoder::open(Cursor::new(bytes), DEFAULT_BUDGET)
            .unwrap()
            .decode(0)
            .unwrap()
            .pixels,
        pixels
    );
}

#[test]
fn fragmented_motion_encodes_smaller_at_identical_reconstruction() {
    let h = info(127, 67, 7, Color::Srgb8);
    let frames: Vec<_> = (0..h.frames)
        .map(|t| {
            let mut pixels = Vec::new();
            for i in 0..h.width * h.height {
                let base = (i * 13 % 253) as u8;
                let moving = if i % 37 < 19 { (t * 11) as u8 } else { 0 };
                pixels.extend([base.wrapping_add(moving), base, moving, 255]);
            }
            pixels
        })
        .collect();
    let compact = encode(h, &frames);
    let mut fast = Encoder::new(Vec::new(), h).unwrap().with_fast_search();
    let mut playback = Encoder::new(Vec::new(), h).unwrap().with_playback_search();
    for f in &frames {
        fast.write_frame(f).unwrap();
        playback.write_frame(f).unwrap();
    }
    let fast = fast.finish().unwrap();
    let playback = playback.finish().unwrap();
    assert_eq!(opcodes(&playback)[8], 0);
    assert!(compact.len() < fast.len());
    for bytes in [compact, fast, playback] {
        let mut decoder = Decoder::open(Cursor::new(bytes), DEFAULT_BUDGET).unwrap();
        for n in [6, 1, 4, 0, 3] {
            assert_eq!(decoder.decode(n).unwrap().pixels, frames[n as usize]);
        }
    }
}

#[test]
fn lossless_seek_pan_hold_and_small_io_buffers() {
    for color in [Color::Srgb8, Color::Pq10, Color::Hlg10] {
        for (w, h) in [(1, 1), (3, 5), (131, 45), (4097, 1)] {
            let h = info(w, h, 11, color);
            let frames = clip(h);
            let bytes = encode(h, &frames);
            let mut dec = Decoder::open(
                BufReader::with_capacity(13, Cursor::new(&bytes)),
                DEFAULT_BUDGET,
            )
            .unwrap();
            assert_eq!(dec.info(), h);
            for n in (0..h.frames).chain([6, 0, 10, 1, 2, 2, 8]) {
                assert_eq!(dec.decode(n).unwrap().pixels, frames[n as usize]);
            }
            dec.decode(0).unwrap();
            assert!(dec.decode(1).unwrap().dirty_rows.is_empty());
            assert!(dec.memory_usage().bytes() <= w as usize * h.height as usize * 4 + 24 + 32768);
        }
    }
}

#[test]
fn bounded_rgb_error_and_exact_alpha_across_key_boundaries() {
    for color in [Color::Srgb8, Color::Pq10, Color::Hlg10] {
        for bits in 1..=4 {
            let h = ClipInfo {
                drop_bits: bits,
                ..info(53, 29, 9, color)
            };
            let frames = clip(h);
            let bytes = encode(h, &frames);
            let mut dec = Decoder::open(Cursor::new(bytes), DEFAULT_BUDGET).unwrap();
            for (n, raw) in frames.iter().enumerate() {
                let out = dec.decode(n as u32).unwrap().pixels;
                for (a, b) in raw
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(out.as_chunks::<4>().0.iter())
                {
                    if color == Color::Srgb8 {
                        assert_eq!(a[3], b[3]);
                        for i in 0..3 {
                            assert!(a[i].abs_diff(b[i]) <= 1 << (bits - 1));
                        }
                    } else {
                        let (a, b) = (u32::from_le_bytes(*a), u32::from_le_bytes(*b));
                        assert_eq!(a >> 30, b >> 30);
                        for s in [0, 10, 20] {
                            assert!(((a >> s) & 1023).abs_diff((b >> s) & 1023) <= 1 << (bits - 1));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn dense_search_keeps_incumbent_size_and_samples_across_seeks() {
    for (w, h) in [(5, 3), (127, 67), (256, 33), (4097, 2)] {
        for color in [Color::Srgb8, Color::Pq10, Color::Hlg10] {
            let h = ClipInfo {
                drop_bits: if color == Color::Srgb8 { 0 } else { 2 },
                ..info(w, h, 6, color)
            };
            let frames = clip(h);
            let compact = encode(h, &frames);
            let mut dense = Encoder::new(Vec::new(), h).unwrap().with_dense_search();
            for frame in &frames {
                dense.write_frame(frame).unwrap();
            }
            let bytes = dense.finish().unwrap();
            assert!(bytes.len() <= compact.len());
            let mut dec = Decoder::open(Cursor::new(bytes), DEFAULT_BUDGET).unwrap();
            assert_eq!(dec.info(), h);
            for i in [5, 0, 3, 4, 1, 2] {
                assert_eq!(
                    dec.decode(i).unwrap().pixels,
                    &*h.quantize_frame(&frames[i as usize]).unwrap()
                );
            }
        }
    }
}

// Manually specified independently of the encoder. Two keys, one hold.

#[test]
fn counted_stream_finishes_the_same_index_at_a_nonzero_member_offset() {
    let header = info(7, 4, 5, Color::Srgb8);
    let pictures = clip(header);
    let expected = encode(header, &pictures);
    let prefix = b"member";
    let mut cursor = Cursor::new(prefix.to_vec());
    cursor.set_position(prefix.len() as u64);
    let mut writer = Encoder::new(
        cursor,
        ClipInfo {
            frames: qualix::MAX_FRAMES,
            ..header
        },
    )
    .unwrap();
    for frame in &pictures {
        writer.write_frame(frame).unwrap();
    }
    let output = writer.finish_counted().unwrap().into_inner();
    assert_eq!(&output[..prefix.len()], prefix);
    assert_eq!(&output[prefix.len()..], expected);
}

// Independent walk over packets and spans, counting each opcode.
fn opcodes(bytes: &[u8]) -> [usize; 9] {
    let u32at = |p: usize| u32::from_le_bytes(bytes[p..p + 4].try_into().unwrap()) as usize;
    let number = |p: &mut usize| {
        let mut v = 0;
        for shift in (0..).step_by(7) {
            let byte = bytes[*p] as usize;
            *p += 1;
            v |= (byte & 0x7f) << shift;
            if byte < 0x80 {
                return v;
            }
        }
        unreachable!()
    };
    let (pixels, frames, key) = (u32at(8) * u32at(12), u32at(24), u32at(28));
    let end = bytes.len() - 8 * frames.div_ceil(key);
    let mut counts = [0; 9];
    let mut pos = 32;
    while pos < end {
        let n = u32at(pos);
        let (shared, n) = (n >> 31 != 0, n & 0x7fff_ffff);
        let (mut p, stop) = (pos + 4, pos + 4 + n);
        if shared {
            number(&mut p);
        }
        if p < stop {
            number(&mut p);
            number(&mut p);
            let tile_byte = bytes[p];
            p += 1;
            let tile_count = usize::from(tile_byte & 0x0f) + 1;
            if tile_byte & 0x80 != 0 {
                let tbl_len = number(&mut p);
                p += tbl_len;
            }
            for _ in 1..tile_count {
                number(&mut p);
            }
            let mut covered = 0;
            while covered < pixels {
                let header = number(&mut p);
                let (tag, count) = (header & 15, (header >> 4) + 1);
                covered += count;
                counts[tag] += 1;
                p += match tag {
                    0 => 0,
                    1 => 4,
                    2 => 4 * count,
                    _ => number(&mut p),
                };
            }
        }
        assert_eq!(p, stop);
        pos = stop;
    }
    counts
}

#[test]
fn dense_entropy_coded_residuals_decode_exactly_in_any_order() {
    let mut state = 99u32;
    let mut noise = move || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state >> 16
    };
    for (color, q) in [
        (Color::Srgb8, 0),
        (Color::Srgb8, 2),
        (Color::Pq10, 0),
        (Color::Hlg10, 3),
    ] {
        let h = ClipInfo {
            drop_bits: q,
            ..info(97, 61, 9, color)
        };
        // Smooth gradients with low-amplitude noise and a slow drift favour
        // native residual coding over byte compression.
        let frames: Vec<Vec<u8>> = (0..h.frames)
            .map(|n| {
                let mut out = Vec::new();
                for y in 0..h.height {
                    for x in 0..h.width {
                        let mut base = |k: u32| x * (3 + k) + y * 2 + n * 2 + noise() % 5;
                        if color == Color::Srgb8 {
                            out.extend([base(0) as u8, base(1) as u8, base(2) as u8, 255]);
                        } else {
                            let v = (base(0) & 1023)
                                | (base(1) & 1023) << 10
                                | (base(2) & 1023) << 20
                                | 3 << 30;
                            out.extend(v.to_le_bytes());
                        }
                    }
                }
                out
            })
            .collect();
        let mut dense = Encoder::new(Vec::new(), h).unwrap().with_dense_search();
        for frame in &frames {
            dense.write_frame(frame).unwrap();
        }
        let bytes = dense.finish().unwrap();
        assert!(
            opcodes(&bytes)[8] > 0,
            "{color:?} q{q} used no residual span"
        );
        let reference = Encoder::new(Vec::new(), h).unwrap().with_fast_search();
        let mut fast = reference;
        for frame in &frames {
            fast.write_frame(frame).unwrap();
        }
        let fast = fast.finish().unwrap();
        assert_eq!(opcodes(&fast)[8], 0);
        assert_eq!(
            (fast[3], bytes[3]),
            (qualix::FORMAT_VERSION, qualix::FORMAT_VERSION)
        );
        let mut seq = Decoder::open(Cursor::new(&fast), DEFAULT_BUDGET).unwrap();
        let expected: Vec<Vec<u8>> = (0..h.frames)
            .map(|i| seq.decode(i).unwrap().pixels.to_vec())
            .collect();
        let mut dec = Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).unwrap();
        for i in [8, 0, 5, 4, 1, 7, 2, 6, 3] {
            assert_eq!(dec.decode(i).unwrap().pixels, &expected[i as usize][..]);
        }
        // The same stream through a reader that splits every block.
        let mut slow = Decoder::open(
            BufReader::with_capacity(7, Cursor::new(&bytes)),
            DEFAULT_BUDGET,
        )
        .unwrap();
        for i in 0..h.frames {
            assert_eq!(slow.decode(i).unwrap().pixels, &expected[i as usize][..]);
        }
    }
}
