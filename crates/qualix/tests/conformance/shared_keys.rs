use super::*;

#[test]
fn delta_after_an_exact_alias_uses_only_the_new_groups_codes() {
    let mut h = info(64, 32, 4, Color::Srgb8);
    h.key_interval = 2;
    // A is incompressible. B differs by at most one code per RGB channel
    // (modulo 256), so the first delta builds a useful temporal codebook.
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let mut state = 5u32;
    for i in 0..h.frame_bytes().unwrap() {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        let v = (state >> 24) as u8;
        a.push(v);
        b.push(if i % 4 == 3 {
            v
        } else {
            v.wrapping_add(((state >> 16) % 3) as u8).wrapping_sub(1)
        });
    }
    let frames = [a.clone(), b.clone(), a, b];
    for dense in [false, true] {
        let mut enc = Encoder::new(Vec::new(), h).unwrap();
        if dense {
            enc = enc.with_dense_search();
        }
        for frame in &frames {
            enc.write_frame(frame).unwrap();
        }
        let bytes = enc.finish().unwrap();
        let at = u64::from_le_bytes(bytes[bytes.len() - 8..].try_into().unwrap()) as usize;
        assert_eq!(&bytes[at..at + 5], &[1, 0, 0, 128, 1]);
        for order in [&[0, 1, 2, 3][..], &[3, 0, 3, 1, 3]] {
            let mut d = Decoder::open(
                BufReader::with_capacity(7, Cursor::new(&bytes)),
                DEFAULT_BUDGET,
            )
            .unwrap();
            for &n in order {
                assert_eq!(d.decode(n).unwrap().pixels, frames[n as usize]);
            }
        }
    }
}

#[test]
fn distant_aliases_use_a_multibyte_group_distance() {
    let mut h = info(1, 1, 130, Color::Srgb8);
    h.key_interval = 1;
    let bytes = encode(h, &vec![vec![1, 2, 3, 4]; h.frames as usize]);
    let at = u64::from_le_bytes(bytes[bytes.len() - 8..].try_into().unwrap()) as usize;
    assert_eq!(&bytes[at..at + 6], &[2, 0, 0, 128, 0x81, 1]);
    let mut d = Decoder::open(Cursor::new(bytes), DEFAULT_BUDGET).unwrap();
    assert_eq!(d.decode(129).unwrap().pixels, [1, 2, 3, 4]);
    assert!(d.decode(128).unwrap().dirty_rows.is_empty());
}

#[test]
fn shared_keys_hold_seek_and_recover_without_another_surface() {
    let mut h = info(17, 5, 8, Color::Srgb8);
    h.key_interval = 2;
    let a: Vec<_> = (0..h.width * h.height).flat_map(u32::to_le_bytes).collect();
    let b = vec![7; a.len()];
    // Groups one and two refer to key zero, reached both from a held key and a different frame.
    let frames = vec![
        a.clone(),
        a.clone(),
        a.clone(),
        b.clone(),
        a.clone(),
        b.clone(),
        b.clone(),
        a.clone(),
    ];
    let bytes = encode(h, &frames);
    let table = bytes.len() - 32;
    let offsets: Vec<_> = bytes[table..]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|s| u64::from_le_bytes(*s) as usize)
        .collect();
    for (i, &at) in offsets[1..3].iter().enumerate() {
        assert_eq!(&bytes[at..at + 4], &0x8000_0001u32.to_le_bytes());
        assert_eq!(bytes[at + 4], i as u8 + 1);
    }
    let mut d = Decoder::open(
        BufReader::with_capacity(1, Cursor::new(&bytes)),
        DEFAULT_BUDGET,
    )
    .unwrap();
    for (n, frame) in frames.iter().enumerate() {
        let decoded = d.decode(n as u32).unwrap();
        assert_eq!(decoded.pixels, frame);
        if matches!(n, 1 | 2) {
            assert!(decoded.dirty_rows.is_empty());
        }
        if n == 4 {
            assert_eq!(decoded.dirty_rows, 0..h.height);
        }
    }
    for n in [4, 7, 2, 1, 6, 3] {
        let mut cold = Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).unwrap();
        let f = cold.decode(n).unwrap();
        assert_eq!(f.pixels, frames[n as usize]);
        assert_eq!(f.dirty_rows, 0..h.height);
    }
    for distance in [0, 1, 3, 127, 128, 255] {
        let mut bad = bytes.clone();
        let at = offsets[2] + 4;
        bad[at] = distance;
        let mut d = Decoder::open(Cursor::new(bad), DEFAULT_BUDGET).unwrap();
        assert!(d.decode(4).is_err());
        assert_eq!(d.decode(1).unwrap().pixels, a);
    }
    let mut bad = bytes;
    bad[..4].copy_from_slice(b"BAD!");
    assert!(Decoder::open(Cursor::new(bad), DEFAULT_BUDGET).is_err());
}

#[test]
fn sparse_key_patch_is_one_hop_and_restores_the_stream_cursor() {
    let mut h = info(128, 63, 7, Color::Srgb8);
    h.key_interval = 2;
    let a = clip(h).remove(0);
    let mut frames = vec![a.clone(); h.frames as usize];
    for (n, f) in frames.iter_mut().enumerate().skip(1) {
        let start = n * 180;
        f[start..start + 36].fill(223 - n as u8);
    }
    let bytes = encode(h, &frames);
    let table = bytes.len() - 32;
    let starts: Vec<_> = bytes[table..]
        .as_chunks::<8>()
        .0
        .iter()
        .map(|v| u64::from_le_bytes(*v) as usize)
        .collect();
    for (i, &at) in starts[1..].iter().enumerate() {
        let field = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        assert!(field > 0x8000_0001);
        assert_eq!(bytes[at + 4], i as u8 + 1);
    }
    let mut dec = Decoder::open(
        BufReader::with_capacity(5, Cursor::new(&bytes)),
        DEFAULT_BUDGET,
    )
    .unwrap();
    for n in [0, 1, 2, 3, 6, 4, 5, 2, 0] {
        assert_eq!(dec.decode(n).unwrap().pixels, frames[n as usize]);
    }
    // A patch may not refer to another patch. A malformed patch cannot poison the next seek.
    let at = starts[2];
    for invalid in [1, 3] {
        let mut bad = bytes.clone();
        bad[at + 4] = invalid;
        let mut dec = Decoder::open(Cursor::new(bad), DEFAULT_BUDGET).unwrap();
        assert!(dec.decode(5).is_err());
        assert_eq!(dec.decode(2).unwrap().pixels, frames[2]);
    }
    let mut malformed = bytes;
    malformed[at + 7] = 122;
    let mut dec = Decoder::open(Cursor::new(malformed), DEFAULT_BUDGET).unwrap();
    assert!(dec.decode(4).is_err());
    assert_eq!(dec.decode(3).unwrap().pixels, frames[3]);
}

#[test]
fn translated_shared_key_rebuilds_the_exposed_border_on_cold_seek() {
    let mut h = info(128, 47, 7, Color::Pq10);
    h.key_interval = 3;
    let frames: Vec<Vec<u8>> = (0..h.frames)
        .map(|t| {
            (0..h.height)
                .flat_map(|y| {
                    (0..h.width).flat_map(move |x| {
                        let v = (x + 3 * t + 491 * y).wrapping_mul(0x6ed9eba1);
                        (v ^ v.rotate_left(11)).to_le_bytes()
                    })
                })
                .collect()
        })
        .collect();
    let bytes = encode(h, &frames);
    let table = bytes.len() - 24;
    for (group, offset) in bytes[table..].as_chunks::<8>().0.iter().enumerate().skip(1) {
        let at = u64::from_le_bytes(*offset) as usize;
        assert!(u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) > 0x8000_0001);
        assert_eq!(bytes[at + 4], group as u8);
        assert_eq!(bytes[at + 5], 2 * group as u8 * 9 - 1);
        let mut d = Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).unwrap();
        for n in [group * 3, 1, group * 3, 6] {
            assert_eq!(d.decode(n as u32).unwrap().pixels, frames[n]);
        }
    }
}

#[test]
fn wide_camera_pan_can_share_a_key_in_both_directions_and_axes() {
    for vertical in [false, true] {
        let (w, height) = if vertical { (17, 319) } else { (319, 17) };
        let mut h = info(w, height, 13, Color::Pq10);
        h.key_interval = 12;
        for positive in [false, true] {
            let frames: Vec<Vec<u8>> = (0..h.frames)
                .map(|n| {
                    let shift = 12 * if positive { 12 - n } else { n };
                    (0..w * height)
                        .flat_map(|i| {
                            let x = i % w + if vertical { 0 } else { shift };
                            let y = i / w + if vertical { shift } else { 0 };
                            let v = (x + 9371 * y).wrapping_mul(0x9e3779b9);
                            ((v ^ (v >> 13)).wrapping_mul(0x85ebca6b)).to_le_bytes()
                        })
                        .collect()
                })
                .collect();
            let bytes = encode(h, &frames);
            let at = u64::from_le_bytes(bytes[bytes.len() - 8..].try_into().unwrap()) as usize;
            assert_ne!(bytes[at + 3] & 0x80, 0);
            assert_eq!(bytes[at + 4], 1);
            let axis = at + 5 + usize::from(vertical);
            assert_eq!(
                &bytes[axis..axis + 2],
                &[if positive { 0xa0 } else { 0x9f }, 0x02]
            );
            let mut d = Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).unwrap();
            for n in [12, 1, 11, 12] {
                assert_eq!(d.decode(n).unwrap().pixels, frames[n as usize]);
            }
        }
    }
}
