use super::*;

#[test]
fn dirty_rows_cover_every_changed_sample_including_seek() {
    let h = info(67, 53, 10, Color::Pq10);
    let mut frames = vec![vec![0; h.frame_bytes().unwrap()]; h.frames as usize];
    for (i, f) in frames.iter_mut().enumerate() {
        f[268 * i..268 * i + 4].fill(221);
    }
    let bytes = encode(h, &frames);
    let mut dec = Decoder::open(Cursor::new(bytes), DEFAULT_BUDGET).unwrap();
    let mut texture = vec![123; h.frame_bytes().unwrap()];
    for n in [0, 1, 3, 8, 4, 4, 7, 2] {
        let f = dec.decode(n).unwrap();
        let span = f.dirty_rows.start as usize * 268..f.dirty_rows.end as usize * 268;
        texture[span.clone()].copy_from_slice(&f.pixels[span]);
        assert_eq!(texture, frames[n as usize]);
    }
}

#[test]
fn moving_background_writes_only_exposed_edges() {
    let h = info(640, 160, 2, Color::Srgb8);
    let pixels = |shift: u32| {
        let mut raw = Vec::new();
        for y in 0..h.height {
            for x in 0..h.width {
                let word = (y * 9371 + x + shift).wrapping_mul(0x9e3779b9);
                raw.extend_from_slice(&(word ^ word.rotate_left(13)).to_le_bytes());
            }
        }
        raw
    };
    let frames = [pixels(0), pixels(3)];
    let encoded = encode(h, &frames);
    let key_size = u32::from_le_bytes(encoded[32..36].try_into().unwrap()) as usize;
    let delta = 36 + key_size;
    let delta_size = u32::from_le_bytes(encoded[delta..delta + 4].try_into().unwrap()) as usize;
    assert!(delta_size < h.frame_bytes().unwrap() / 40);
    let mut dec = Decoder::open(Cursor::new(encoded), DEFAULT_BUDGET).unwrap();
    assert_eq!(dec.decode(1).unwrap().pixels, frames[1]);
}

#[test]
fn host_surface_preserves_pointer_size_budget_and_seek_correctness() {
    let h = info(127, 71, 12, Color::Hlg10);
    let frames = clip(h);
    let encoded = encode(h, &frames);
    let bytes = h.frame_bytes().unwrap();
    let mut backing = vec![0xa5; bytes + 2];
    // Surface, index, two block buffers and 64 KiB of residual code tables.
    let budget = bytes + 3 * 8 + 32768 + 65536;
    assert!(Decoder::open_into(Cursor::new(&encoded), budget, &mut backing).is_err());
    let surface = &mut backing[1..bytes + 1];
    assert!(Decoder::open_into(Cursor::new(&encoded), budget - 1, surface).is_err());
    let original = surface.as_ptr();
    let mut dec = Decoder::open_into(Cursor::new(&encoded), budget, surface).unwrap();
    for n in [0, 2, 11, 7, 3, 8] {
        let f = dec.decode(n).unwrap();
        assert_eq!(f.pixels.as_ptr(), original);
        assert_eq!(f.pixels, frames[n as usize]);
    }
    drop(dec);
    assert_eq!((backing[0], backing[bytes + 1]), (0xa5, 0xa5));
}
