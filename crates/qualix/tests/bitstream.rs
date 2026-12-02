use qualix::{DEFAULT_BUDGET, Decoder};
use std::io::Cursor;

fn golden() -> Vec<u8> {
    let mut s = b"QLX\x07\x20\x00\x01\x00".to_vec();
    for n in [2u32, 1, 60, 1, 3, 2] {
        s.extend(n.to_le_bytes());
    }
    // Span header 0x11: (2 - 1) × 16 + FILL.
    s.extend([7, 0, 0, 0, 0, 0, 0x11, 10, 20, 30, 40]); // key 0 at 32
    s.extend([0; 4]); // hold
    s.extend([7, 0, 0, 0, 0, 0, 0x11, 99, 88, 77, 66]); // key 2 at 47
    for n in [32u64, 47] {
        s.extend(n.to_le_bytes());
    }
    s
}

#[test]
fn only_the_current_version_is_accepted() {
    let mut bytes = golden();
    for version in 0..=u8::MAX {
        bytes[3] = version;
        assert_eq!(
            Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).is_ok(),
            version == qualix::FORMAT_VERSION,
        );
    }
}

#[test]
fn borrowing_key_pixels_does_not_import_its_residual_tables() {
    let mut bytes = b"QLX\x07\x20\x00\x01\x00".to_vec();
    for n in [1u32, 1, 24, 1, 4, 2] {
        bytes.extend(n.to_le_bytes());
    }
    // Materialized opaque black via pixel table zero (sole joint symbol zero).
    bytes.extend([15, 0, 0, 0, 0, 0, 8, 11, 0x88, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
    bytes.extend([0; 4]);
    let alias = bytes.len() as u64;
    bytes.extend([1, 0, 0, 128, 1]); // exact alias to group zero
    bytes.extend([5, 0, 0, 0, 0, 0, 8, 1, 0x80]); // asks for the preceding group's table
    bytes.extend(32u64.to_le_bytes());
    bytes.extend(alias.to_le_bytes());
    for warm in [false, true] {
        let mut d = Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).unwrap();
        if warm {
            d.decode(0).unwrap();
        }
        assert_eq!(d.decode(2).unwrap().pixels, [0, 0, 0, 255]);
        assert!(d.decode(3).is_err());
        assert_eq!(d.decode(1).unwrap().pixels, [0, 0, 0, 255]);
    }
}
#[test]
fn golden_limits_recovery_and_isolation() {
    let bytes = golden();
    // Surface, index, two block buffers and the residual code tables.
    let working_set = 8 + 16 + 32768 + 65536;
    assert!(Decoder::open(Cursor::new(&bytes), working_set - 1).is_err());
    let mut dec = Decoder::open(Cursor::new(&bytes), working_set).unwrap();
    assert_eq!(
        dec.decode(2).unwrap().pixels,
        [99, 88, 77, 66, 99, 88, 77, 66]
    );
    let first = dec.decode(0).unwrap();
    assert_eq!(first.dirty_rows, 0..1);
    assert_eq!(first.pixels, [10, 20, 30, 40, 10, 20, 30, 40]);
    assert!(dec.decode(3).is_err());
    assert_eq!(dec.decode(1).unwrap().dirty_rows, 0..0);
    for cut in 0..bytes.len() {
        if let Ok(mut d) = Decoder::open(Cursor::new(&bytes[..cut]), DEFAULT_BUDGET) {
            assert!(d.decode(2).is_err() || d.decode(1).is_err());
        }
    }
    // A bad second key must not expose a stale reference or damage replay
    // from an earlier valid key. This also covers a partially applied packet.
    // Pan on a key, skip on a key, overlong count, short fill, unterminated
    // and non-minimal numbers, and wrong packet lengths.
    for (pos, value) in [
        (51, 1),
        (53, 0x10),
        (53, 0x31),
        (53, 0x01),
        (53, 0x91),
        (47, 10),
        (47, 6),
    ] {
        let mut corrupt = bytes.clone();
        corrupt[pos] = value;
        let mut d = Decoder::open(Cursor::new(corrupt), DEFAULT_BUDGET).unwrap();
        assert!(d.decode(2).is_err());
        assert_eq!(
            d.decode(1).unwrap().pixels,
            [10, 20, 30, 40, 10, 20, 30, 40]
        );
    }
}

#[test]
fn all_block_modes_match_independent_vectors_and_reject_short_expansion() {
    let words = [0x7342c123u32, 0xff2045f1, 0x3480ff12];
    let old = 0x92271000u32;
    for tag in 3..=7 {
        let mut bytes = b"QLX\x07\x20\x00\x02\x00".to_vec();
        for n in [3u32, 1, 120, 1, 2, 2] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend([7, 0, 0, 0, 0, 0, 0x21]); // fill three pixels
        bytes.extend(old.to_le_bytes());
        let transformed: Vec<_> = words
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                match tag {
                    4 | 6 if i > 0 => v.wrapping_sub(words[i - 1]),
                    7 => v.wrapping_sub(old),
                    _ => v,
                }
                .to_le_bytes()
            })
            .collect();
        let mut block = vec![0xc0]; // LZ4 literal-only sequence of twelve bytes.
        if tag >= 5 {
            for lane in 0..4 {
                block.extend(transformed.iter().map(|p| p[lane]));
            }
        } else {
            block.extend(transformed.iter().flatten());
        }
        bytes.extend([17, 0, 0, 0, 0, 0, 0x20 | tag, 13]); // three pixels, 13-byte block
        bytes.extend(&block);
        bytes.extend(32u64.to_le_bytes());
        let expected: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let mut decoder = Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).unwrap();
        assert_eq!(decoder.decode(1).unwrap().pixels, expected);
        // Retain the same outer length and corrupt the block's literal count.
        let pos = bytes.len() - 8 - block.len();
        bytes[pos] = 0xf0;
        let mut decoder = Decoder::open(Cursor::new(&bytes), DEFAULT_BUDGET).unwrap();
        assert!(decoder.decode(1).is_err());
        assert!(decoder.decode(0).is_ok());
    }
}
