use super::{display::Display, guard::Guard};
use qualix::Color;

#[test]
fn appearance_matches_independent_colour_science_vectors() {
    let data = include_str!("../../../../tools/tests/colour-vectors.csv");
    for row in data.lines().skip(1) {
        let cells: Vec<_> = row.split(',').collect();
        let display = Display::new(crate::color(cells[0]).unwrap());
        let sample = |i: usize| cells[i].parse().unwrap();
        let actual = display.appearance(
            [sample(2), sample(3), sample(4)],
            sample(5),
            cells[6] == "1",
        );
        for (component, text) in actual.iter().zip(&cells[10..13]) {
            let expected: f64 = text.parse().unwrap();
            assert!((component - expected).abs() < 0.0001, "{row}: {actual:?}");
        }
    }
}

#[test]
fn guards_isolate_small_details_dark_bias_flicker_and_alpha() {
    let gray = |v| [v, v, v, 255];
    let mut dark = Guard::new(Color::Srgb8, 1, 1);
    dark.frame(&gray(5), &gray(6)).unwrap();
    assert_eq!(dark.failure(), Some("dark_frame_bias"));
    let mut temporal = Guard::new(Color::Srgb8, 1, 1);
    temporal.frame(&gray(128), &gray(128)).unwrap();
    temporal.frame(&gray(127), &gray(128)).unwrap();
    assert_eq!(temporal.failure(), Some("temporal_lightness_rms"));
    let mut point = Guard::new(Color::Srgb8, 2048, 2048);
    let reference = gray(128).repeat(2048);
    let mut test = reference.clone();
    test[13] = 255;
    point.frame(&reference, &test).unwrap();
    assert_eq!(point.failure(), Some("peak_color"));
    let mut alpha = Guard::new(Color::Srgb8, 1, 1);
    alpha.frame(&[0, 0, 255, 0], &[255, 0, 0, 0]).unwrap();
    assert_eq!(alpha.scores.peak, 0.0);
    assert!(alpha.frame(&gray(0), &[0, 0, 0, 254]).is_err());
}

#[test]
fn guards_protect_transparent_fades_and_ramps_along_each_axis() {
    let mut dark = Guard::new(Color::Srgb8, 32, 32);
    let mut a = [5, 5, 5, 255].repeat(32);
    let mut b = [6, 6, 6, 255].repeat(32);
    a[3] = 0;
    b[3] = 0;
    dark.frame(&a, &b).unwrap();
    assert_eq!(dark.failure(), Some("dark_frame_bias"));
    for plateau in [1, 4, 32] {
        let reference: Vec<u8> = (96..128)
            .flat_map(|v| [v, v, v, 255].repeat(plateau))
            .collect();
        let test: Vec<u8> = (96..128)
            .flat_map(|v| {
                let even = (v + 1) & !1;
                [even, even, even, 255].repeat(plateau)
            })
            .collect();
        let pixels = reference.len() / 4;
        for width in [1, pixels] {
            let mut guard = Guard::new(Color::Srgb8, width, pixels);
            guard.frame(&reference, &test).unwrap();
            assert_eq!(guard.failure(), Some("collapsed_smooth_ramp"));
            let mut exact = Guard::new(Color::Srgb8, width, pixels);
            exact.frame(&reference, &reference).unwrap();
            assert!(exact.failure().is_none());
        }
    }
}

#[test]
fn local_flicker_catches_a_small_glitch_the_frame_average_misses() {
    let (w, h) = (256usize, 256usize);
    let gray = |v: u8| [v, v, v, 255];
    let frame = |inside: u8| -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                gray(if (16..32).contains(&x) && (16..32).contains(&y) {
                    inside
                } else {
                    60
                })
            })
            .collect()
    };
    // The source moves one code in a 16×16 patch. A coarse quantizer turns
    // that into a four-code jump of the decoded patch.
    let mut guard = Guard::new(Color::Srgb8, w, w * h);
    for n in 0..4 {
        let (source, decoded) = if n % 2 == 0 { (61, 60) } else { (62, 64) };
        guard.frame(&frame(source), &frame(decoded)).unwrap();
    }
    assert!(guard.scores.temporal <= super::guard::TEMPORAL_RMS);
    assert_eq!(guard.failure(), Some("local_flicker"));
    // A constant error on a steady patch is not flicker.
    let mut constant = Guard::new(Color::Srgb8, w, w * h);
    for _ in 0..4 {
        constant.frame(&frame(61), &frame(62)).unwrap();
    }
    assert_eq!(constant.scores.flicker, 0.0);
}

#[test]
fn local_flicker_follows_a_rigid_pan_and_ignores_moving_content() {
    let (w, h) = (192usize, 128usize);
    // A hash, so no small shift maps the texture onto itself.
    let texture = |x: usize, y: usize| {
        let v = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77);
        (v.wrapping_mul(0xc2b2_ae3d) >> 24) as u8 / 2 + 20
    };
    // Content and its two-code error move right by 3 pixels per frame.
    let picture = |shift: usize, error: u8| -> Vec<u8> {
        (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                let v = texture(x + 1000 - shift, y);
                let e = if (x + 1000 - shift).is_multiple_of(5) {
                    error
                } else {
                    0
                };
                [v.saturating_add(e), v, v, 255]
            })
            .collect()
    };
    let mut pan = Guard::new(Color::Srgb8, w, w * h);
    for n in 0..4 {
        pan.frame(&picture(3 * n, 0), &picture(3 * n, 2)).unwrap();
    }
    assert_eq!(pan.scores.flicker, 0.0);
    assert!(pan.scores.temporal > pan.scores.temporal_mc);
}
