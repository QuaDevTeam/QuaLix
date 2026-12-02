use super::*;
use crate::entropy::{ACTIVITY_LEVELS, BUCKETS, Decoding, HAS_TABLES, PIXEL_TABLES};

/// Pixel table for previous-residual level `r`, without activity contexts.
fn px(r: usize) -> usize {
    r * ACTIVITY_LEVELS
}

/// Channel table for channel `c` and bucket `b`.
fn ch(c: usize, b: usize) -> usize {
    PIXEL_TABLES + c * BUCKETS + b
}

/// Least-significant-first bit composer for hand-built vectors.
#[derive(Default)]
struct Composer(Vec<u8>, u32);
impl Composer {
    fn put(&mut self, v: u64, n: u32) -> &mut Self {
        for i in 0..n {
            if self.1.is_multiple_of(8) {
                self.0.push(0);
            }
            *self.0.last_mut().unwrap() |=
                (v.checked_shr(i).unwrap_or(0) as u8 & 1) << (self.1 % 8);
            self.1 += 1;
        }
        self
    }
}

/// A body whose tables each hold one symbol (no code bits), then `tail`.
fn sole(flags: u8, tables: &[(usize, usize)], tail: &[(u64, u32)]) -> Vec<u8> {
    let mut c = Composer(vec![flags | HAS_TABLES], 8);
    c.put(tables.iter().map(|&(t, _)| 1u64 << t).sum(), 64);
    c.put(0, 1); // no activity contexts
    for &(_, symbol) in tables {
        c.put(symbol as u64, 7).put(1, 1);
    }
    for &(v, n) in tail {
        c.put(v, n);
    }
    c.0
}

fn one(body: &[u8], canvas: &mut [u8], color: Color, key: bool, q: u8) -> io::Result<()> {
    decode(
        body,
        canvas,
        0,
        canvas.len() / 4,
        1,
        color,
        key,
        q,
        &mut Decoding::default(),
    )
}

const G_B_A_ZERO: u8 = 0b1110 << 4;
const ESCAPE: usize = 64;

#[test]
fn temporal_gradient_restarts_at_each_span_and_scanline() {
    let body = sole(TIME_GRADIENT | G_B_A_ZERO, &[(px(0), 2), (px(2), 2)], &[]);
    for (color, q, expected) in [
        (Color::Srgb8, 0, [200, 9, 22, 81, 90]),
        (Color::Pq10, 2, [200, 12, 28, 84, 96]),
        (Color::Hlg10, 2, [200, 12, 28, 84, 96]),
    ] {
        let pack = |r: i32| {
            if color == Color::Srgb8 {
                [r as u8, 0, 0, 255]
            } else {
                packed::<true>([r, 0, 0, 3])
            }
        };
        let mut canvas: Vec<u8> = [200, 8, 20, 80, 88].into_iter().flat_map(pack).collect();
        decode(
            &body,
            &mut canvas,
            1,
            4,
            3,
            color,
            false,
            q,
            &mut Decoding::default(),
        )
        .unwrap();
        assert_eq!(
            canvas,
            expected.into_iter().flat_map(pack).collect::<Vec<_>>()
        );
    }
}

#[test]
fn quantized_residuals_distinguish_clipped_white_from_the_last_regular_step() {
    // Red alone, escaped to channel table 8 (red, bucket 0) at the canvas start.
    for (color, q, token, raw_bits, below, white, illegal) in [
        (Color::Srgb8, 2, 21, 5, 126, 127, 125),
        (Color::Pq10, 3, 23, 6, 254, 255, 253),
        (Color::Hlg10, 3, 23, 6, 254, 255, 253),
    ] {
        let body = |z: u64| {
            sole(
                LEFT | G_B_A_ZERO,
                &[(px(0), ESCAPE), (ch(0, 0), token)],
                &[(z, raw_bits)],
            )
        };
        let raw = |z: u64| z & ((1 << raw_bits) - 1);
        for (z, expected) in [
            (below, if q == 2 { 252 } else { 1016 }),
            (white, if q == 2 { 255 } else { 1023 }),
        ] {
            let mut p = [0; 4];
            one(&body(raw(z)), &mut p, color, true, q).unwrap();
            let components = if color == Color::Srgb8 {
                channels::<false>(p)
            } else {
                channels::<true>(p)
            };
            assert_eq!(components, [expected, 0, 0, if q == 2 { 255 } else { 3 }]);
        }
        assert!(one(&body(raw(illegal)), &mut [0; 4], color, true, q).is_err());
    }
}

#[test]
fn independent_residual_vectors_and_body_bounds() {
    // Joint symbols: red +1 (folded 2), then red -1 (folded 1). The second
    // pixel's residual sum 2 selects pixel table px(2).
    let mut pixels = [0x88; 8];
    let body = sole(LEFT | G_B_A_ZERO, &[(px(0), 2), (px(2), 1)], &[]);
    one(&body, &mut pixels, Color::Srgb8, true, 0).unwrap();
    assert_eq!(pixels, [1, 0, 0, 255, 0, 0, 0, 255]);
    // Green +1 coupled to red and blue, over the temporal reference.
    let mut temporal = [10, 20, 30, 255];
    let body = sole(TIME | COUPLE_GREEN | 0b1101 << 4, &[(0, 8)], &[]);
    one(&body, &mut temporal, Color::Srgb8, false, 0).unwrap();
    assert_eq!(temporal, [11, 21, 31, 255]);
    // Two-bit alpha -1 from the opaque seed, through alpha table 32.
    for color in [Color::Pq10, Color::Hlg10] {
        let mut p = [0; 4];
        one(
            &sole(PLANE | 0b0111 << 4, &[(ch(3, 0), 1)], &[]),
            &mut p,
            color,
            true,
            0,
        )
        .unwrap();
        assert_eq!(u32::from_le_bytes(p), 2 << 30);
    }
    // Prediction reads the canvas above and to the left, not the span.
    let mut canvas = [7, 7, 7, 255, 9, 9, 9, 255, 0, 0, 0, 0];
    let error = decode(
        &[PLANE | 0xf0],
        &mut canvas,
        2,
        1,
        2,
        Color::Srgb8,
        true,
        0,
        &mut Decoding::default(),
    );
    assert_eq!(
        error.unwrap_err().to_string(),
        "residual span without codes"
    );
    let mut codes = Decoding::default();
    let set = sole(PLANE | 0b1000 << 4, &[(0, 0)], &[]);
    decode(
        &set,
        &mut canvas,
        2,
        1,
        2,
        Color::Srgb8,
        true,
        0,
        &mut codes,
    )
    .unwrap();
    assert_eq!(canvas[8..], [7, 7, 7, 255]); // pixel 2 sits below pixel 0
    let valid = sole(LEFT | G_B_A_ZERO, &[(0, 0)], &[]);
    for body in [
        Vec::new(),
        [&valid[..], &[0]].concat(),
        sole(LEFT | G_B_A_ZERO, &[(0, 0)], &[(1, 1)]),
        vec![LEFT | G_B_A_ZERO],
    ] {
        assert!(
            one(&body, &mut [0; 4], Color::Srgb8, true, 0).is_err(),
            "{body:?}"
        );
    }
    // Keyframe modes 2 (UP) and 3 (AVERAGE) predict from the upper row and left+up mean.
    let mut key_canvas = [10, 0, 0, 255, 20, 0, 0, 255, 30, 0, 0, 255, 0, 0, 0, 0];
    let up_body = sole(UP | G_B_A_ZERO, &[(px(0), 2)], &[]);
    decode(
        &up_body,
        &mut key_canvas,
        3,
        1,
        2,
        Color::Srgb8,
        true,
        0,
        &mut Decoding::default(),
    )
    .unwrap();
    assert_eq!(key_canvas[12..], [21, 0, 0, 255]);
    let avg_body = sole(AVERAGE | G_B_A_ZERO, &[(px(0), 2)], &[]);
    decode(
        &avg_body,
        &mut key_canvas,
        3,
        1,
        2,
        Color::Srgb8,
        true,
        0,
        &mut Decoding::default(),
    )
    .unwrap();
    assert_eq!(key_canvas[12..], [26, 0, 0, 255]);
}

#[cfg(feature = "encode")]
mod entropy {
    use super::*;
    use crate::entropy::{Stats, Tables};

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 33
        }
    }

    // Pixels of a LEFT-predicted span starting at opaque black.
    fn span(z: &[[u16; 4]], widths: [u8; 4]) -> Vec<u8> {
        let mut value = [0i32, 0, 0, (1 << widths[3]) - 1];
        let mut out = Vec::new();
        for p in z {
            for c in 0..4 {
                let d = i32::from(p[c] >> 1) ^ -i32::from(p[c] & 1);
                value[c] = (value[c] + d) & ((1 << widths[c]) - 1);
            }
            if widths[0] == 8 {
                out.extend(value.map(|v| v as u8));
            } else {
                out.extend(packed::<true>(value));
            }
        }
        out
    }

    fn residuals(rng: &mut Rng, n: usize, widths: [u8; 4], spread: u32) -> Vec<[u16; 4]> {
        (0..n)
            .map(|_| {
                std::array::from_fn(|c| {
                    let shift = 1 + rng.next() as u32 % spread;
                    ((rng.next() as u32 >> (31 - shift)) & ((1 << widths[c]) - 1)) as u16
                })
            })
            .collect()
    }

    fn run(body: &[u8], out: &mut [u8], color: Color, tables: &mut Decoding) -> io::Result<()> {
        decode(body, out, 0, out.len() / 4, 9999, color, true, 0, tables)
    }

    #[test]
    fn prefix_codes_round_trip_every_width_and_reject_truncation_and_corruption() {
        let mut rng = Rng(7);
        for (color, widths) in [(Color::Srgb8, [8, 8, 8, 8]), (Color::Pq10, [10, 10, 10, 2])] {
            for spread in [1, 2, 4, 9, u32::from(widths[0]) + 1] {
                let z = residuals(&mut rng, 777, widths, spread);
                // One row: no pixel has an upper neighbour, so activity is 0.
                let levels = vec![0; z.len()];
                let mut stats = Stats::default();
                stats.add(&z, &levels);
                let tables = Tables::build(&stats, &stats, None, widths).unwrap();
                let mut body = Vec::new();
                assert!(tables.encode(LEFT, &z, &levels, true, &mut body));
                let expected = span(&z, widths);
                let mut out = vec![0; expected.len()];
                let mut decoding = Decoding::default();
                run(&body, &mut out, color, &mut decoding).unwrap();
                assert_eq!(out, expected);
                // A later span in the same packet reuses the tables.
                let mut plain = Vec::new();
                assert!(tables.encode(LEFT, &z, &levels, false, &mut plain));
                assert!(plain.len() < body.len());
                run(&plain, &mut out, color, &mut decoding).unwrap();
                assert_eq!(out, expected);
                decoding.reset();
                assert!(run(&plain, &mut out, color, &mut decoding).is_err());
                for cut in 0..body.len() {
                    assert!(run(&body[..cut], &mut out, color, &mut Decoding::default()).is_err());
                }
                let mut extra = body.clone();
                extra.push(0);
                assert!(run(&extra, &mut out, color, &mut Decoding::default()).is_err());
                // Corruption is reported or decodes to some picture, never panics.
                for i in 0..body.len().min(400) {
                    for bit in 0..8 {
                        let mut bad = body.clone();
                        bad[i] ^= 1 << bit;
                        let _ = run(&bad, &mut out, color, &mut Decoding::default());
                    }
                }
            }
        }
    }

    #[test]
    fn an_all_zero_span_is_coded_by_its_flags_alone() {
        let mut stats = Stats::default();
        stats.add(&[[2, 0, 0, 0]], &[0]);
        let tables = Tables::build(&stats, &stats, None, [8; 4]).unwrap();
        let mut body = Vec::new();
        assert!(tables.encode(LEFT, &[[0u16; 4]; 5], &[0; 5], false, &mut body));
        assert_eq!(body, [0xf0 | LEFT]);
        let mut decoding = Decoding::default();
        let mut first = Vec::new();
        assert!(tables.encode(LEFT, &[[2, 0, 0, 0]], &[0], true, &mut first));
        let mut out = [0u8; 20];
        run(&first, &mut out[..4], Color::Srgb8, &mut decoding).unwrap();
        assert_eq!(out[..4], [1, 0, 0, 255]);
        run(&body, &mut out, Color::Srgb8, &mut decoding).unwrap();
        assert_eq!(out, [0, 0, 0, 255].repeat(5)[..]);
    }

    #[test]
    fn independent_table_vectors_and_rejections() {
        let flags = HAS_TABLES | LEFT | 0b1000 << 4; // alpha all zero
        // Description: count - 1 (7 bits), a sole flag, then for each symbol
        // but the last a presence bit, and a 4-bit length when present.
        let table = |mask: u64, entries: &[(u64, u32)]| {
            let mut c = Composer::default();
            c.0.push(flags);
            c.1 = 8;
            c.put(mask, 64).put(0, 1);
            for &(v, n) in entries {
                c.put(v, n);
            }
            c.0
        };
        let bit = |t: usize| 1u64 << t;
        let mut out = [0u8; 12];
        // Pixel table px(0) with one symbol (joint 0): zero bits per pixel.
        let sole = table(bit(px(0)), &[(0, 7), (1, 1)]);
        run(&sole, &mut out, Color::Srgb8, &mut Decoding::default()).unwrap();
        assert_eq!(out, [0, 0, 0, 255].repeat(3)[..]);
        // Symbol 21 is joint (1, 1, 1): each pixel adds -1 to R, G and B. After
        // the first pixel the residual sum 3 selects pixel table px(2).
        let sole21 = [(21, 7), (1, 1)];
        let one = table(bit(px(0)) | bit(px(2)), &[sole21, sole21].concat());
        run(&one, &mut out, Color::Srgb8, &mut Decoding::default()).unwrap();
        assert_eq!(
            out,
            [255, 255, 255, 255, 254, 254, 254, 255, 253, 253, 253, 255]
        );
        // Two symbols of length 1: code 0 is joint 0, code 1 is joint 1 (R folded
        // 1, a difference of -1). Residual sum 1 then selects pixel table px(1).
        let pair = [(1, 7), (0, 1), (1, 1), (1, 4), (1, 4)];
        let two = table(
            bit(px(0)) | bit(px(1)),
            &[&pair[..], &pair[..], &[(0b010, 3)]].concat(),
        );
        run(&two, &mut out, Color::Srgb8, &mut Decoding::default()).unwrap();
        assert_eq!(out, [0, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255]);
        let failures = [
            (
                table(bit(px(1)), &[(0, 7), (1, 1)]),
                "missing entropy table",
            ),
            (
                table(bit(px(0)), &[(1, 7), (0, 1), (1, 1), (1, 4), (2, 4)]),
                "incomplete or oversubscribed prefix code",
            ),
            (
                table(bit(px(0)), &[(1, 7), (0, 1), (0, 1), (1, 4)]),
                "incomplete or oversubscribed prefix code",
            ),
            (
                table(bit(px(0)), &[(1, 7), (0, 1), (1, 1), (0, 4), (1, 4)]),
                "invalid code length",
            ),
            (
                table(bit(px(0)), &[(1, 7), (0, 1), (1, 1), (15, 4), (1, 4)]),
                "invalid code length",
            ),
            (table(0, &[]), "empty entropy table set"),
        ];
        for (body, message) in failures {
            let error = run(&body, &mut out, Color::Srgb8, &mut Decoding::default()).unwrap_err();
            assert_eq!(error.to_string(), message);
        }
        // Activity contexts: a 2×2 canvas. Pixels 0 and 2 have no upper-left
        // neighbourhood (level 0); pixel 3 sees |254 − 255| + |255 − 255| = 1 in
        // red, level 1, so with contexts on it reads table px(1) + 1.
        for (activity, last_red) in [(1, 255), (0, 254)] {
            let mut c = Composer(vec![flags], 8);
            let tables = [(px(0), 1), (px(1), 0), (px(1) + 1, 2)];
            c.put(tables.iter().map(|&(t, _)| bit(t)).sum(), 64)
                .put(activity, 1);
            for (_, symbol) in tables {
                c.put(symbol, 7).put(1, 1);
            }
            let mut canvas = [0u8; 16];
            let mut codes = Decoding::default();
            decode(
                &c.0,
                &mut canvas,
                0,
                4,
                2,
                Color::Srgb8,
                true,
                0,
                &mut codes,
            )
            .unwrap();
            let red: Vec<u8> = canvas.chunks(4).map(|p| p[0]).collect();
            assert_eq!(red, [255, 255, 254, last_red]);
        }
        // Two-bit HDR alpha allows four tokens; a fifth is rejected.
        let mut alpha = Composer::default();
        alpha.0.push(HAS_TABLES | LEFT | 0b0111 << 4);
        alpha.1 = 8;
        alpha.put(1 << ch(3, 0), 64).put(0, 1).put(4, 7);
        let error = run(&alpha.0, &mut [0; 4], Color::Pq10, &mut Decoding::default()).unwrap_err();
        assert_eq!(error.to_string(), "entropy table exceeds its alphabet");
    }
}
