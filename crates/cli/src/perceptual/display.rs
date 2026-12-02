use crate::Result;
use qualix::Color;
pub(super) const RAMP_EDGES: usize = 16;
pub(super) const RAMP_PLATEAU: usize = 32;
const M1: f64 = 2610.0 / 16384.0;
const M2: f64 = 2523.0 / 32.0;
const C1: f64 = 3424.0 / 4096.0;
const C2: f64 = 2413.0 / 128.0;
const C3: f64 = 2392.0 / 128.0;

fn dot(v: [f64; 3], weights: [f64; 3]) -> f64 {
    v[0] * weights[0] + v[1] * weights[1] + v[2] * weights[2]
}

pub(super) struct Display {
    pub(super) color: Color,
    linear: Vec<f64>,
}

impl Display {
    pub(super) fn new(color: Color) -> Self {
        let max = if color == Color::Srgb8 { 255 } else { 1023 };
        let linear = (0..=max)
            .map(|i| {
                let n = f64::from(i) / f64::from(max);
                match color {
                    Color::Srgb8 if n <= 0.04045 => n / 12.92,
                    Color::Srgb8 => ((n + 0.055) / 1.055).powf(2.4),
                    Color::Pq10 => {
                        let p = n.powf(1.0 / M2);
                        10000.0 * ((p - C1).max(0.0) / (C2 - C3 * p)).powf(1.0 / M1)
                    }
                    Color::Hlg10 if n <= 0.5 => n * n / 3.0,
                    Color::Hlg10 => (((n - 0.55991073) / 0.17883277).exp() + 0.28466892) / 12.0,
                }
            })
            .collect();
        Self { color, linear }
    }

    fn samples(&self, word: u32) -> ([usize; 3], usize) {
        if self.color == Color::Srgb8 {
            let [r, g, b, a] = word.to_le_bytes();
            ([r.into(), g.into(), b.into()], a.into())
        } else {
            (
                [0, 10, 20].map(|n| ((word >> n) & 1023u32) as usize),
                (word >> 30) as usize,
            )
        }
    }

    // D65 Lab units, or 720 × (I, Ct/2, Cp) in BT.2124 units.
    pub(super) fn appearance(&self, rgb: [usize; 3], alpha: usize, white: bool) -> [f64; 3] {
        let coverage = alpha as f64
            / if self.color == Color::Srgb8 {
                255.0
            } else {
                3.0
            };
        let matte = if !white {
            0.0
        } else {
            match self.color {
                Color::Srgb8 => 1.0,
                Color::Pq10 => 203.0,
                Color::Hlg10 => (203.0_f64 / 1000.0).powf(1.0 / 1.2),
            }
        };
        let mut light = rgb.map(|v| self.linear[v] * coverage + matte * (1.0 - coverage));
        if self.color == Color::Srgb8 {
            let lab = |n: f64| {
                if n > 216.0 / 24389.0 {
                    n.cbrt()
                } else {
                    (24389.0 / 27.0 * n + 16.0) / 116.0
                }
            };
            // sRGB D65 XYZ matrix, each row normalized by its reference white.
            let x = lab(dot(light, [0.4123907993, 0.3575843394, 0.1804807884]) / 0.9504559271);
            let y = lab(dot(light, [0.2126390059, 0.7151686788, 0.0721923153]));
            let z = lab(dot(light, [0.0193308187, 0.1191947798, 0.9505321522]) / 1.0890577507);
            return [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)];
        }
        if self.color == Color::Hlg10 {
            let gain = 1000.0 * dot(light, [0.2627, 0.6780, 0.0593]).powf(0.2);
            light = light.map(|v| v * gain);
        }
        let lms = [
            [1688., 2146., 262.],
            [683., 2951., 462.],
            [99., 309., 3688.],
        ]
        .map(|row| {
            let p = (dot(light, row) / (4096.0 * 10000.0)).powf(M1);
            ((C1 + C2 * p) / (1.0 + C3 * p)).powf(M2)
        });
        [
            [2048., 2048., 0.],
            [3305., -6806.5, 3501.5],
            [17933., -17390., -543.],
        ]
        .map(|row| dot(lms, row) * (720.0 / 4096.0))
    }

    pub(super) fn difference(&self, a: u32, b: u32) -> Result<[ViewError; 2]> {
        let (r, alpha) = self.samples(a);
        let (t, beta) = self.samples(b);
        if alpha != beta {
            return Err("candidate changed alpha".into());
        }
        if a == b || alpha == 0 {
            return Ok([ViewError::default(); 2]);
        }
        let diff = |white| {
            let x = self.appearance(r, alpha, white);
            let y = self.appearance(t, alpha, white);
            let d = [y[0] - x[0], y[1] - x[1], y[2] - x[2]];
            ViewError {
                squared: dot(d, d),
                light: d[0]
                    / if self.color == Color::Srgb8 {
                        100.0
                    } else {
                        720.0
                    },
            }
        };
        let black = diff(false);
        let opaque = if self.color == Color::Srgb8 { 255 } else { 3 };
        Ok([black, if alpha == opaque { black } else { diff(true) }])
    }

    pub(super) fn sdr_luma(&self, p: &[u8; 4], matte: usize) -> f64 {
        let rgb = [p[0], p[1], p[2]];
        let code = if p[3] == 255 {
            rgb.map(f64::from)
        } else {
            let alpha = f64::from(p[3]) / 255.0;
            rgb.map(|v| {
                let light = self.linear[v as usize] * alpha + matte as f64 * (1.0 - alpha);
                255.0
                    * if light <= 0.0031308 {
                        12.92 * light
                    } else {
                        1.055 * light.powf(1.0 / 2.4) - 0.055
                    }
            })
        };
        dot(code, [0.2126, 0.7152, 0.0722])
    }

    fn unit_step(&self, from: [u8; 4], to: [u8; 4]) -> Option<[i16; 3]> {
        let (a, alpha) = self.samples(u32::from_le_bytes(from));
        let (b, beta) = self.samples(u32::from_le_bytes(to));
        let d = [0, 1, 2].map(|i| b[i] as i16 - a[i] as i16);
        (alpha != 0 && alpha == beta && d != [0; 3] && d.iter().all(|v| v.abs() <= 1)).then_some(d)
    }

    pub(super) fn collapsed_ramp(
        &self,
        reference: &[[u8; 4]],
        test: &[[u8; 4]],
        width: usize,
    ) -> bool {
        let check = |i: usize, first: usize, end: usize, stride: usize| {
            if i == first || test[i] != test[i - stride] || reference[i] == reference[i - stride] {
                return false;
            }
            let Some(step) = self.unit_step(reference[i - stride], reference[i]) else {
                return false;
            };
            let left = (first + stride..i).step_by(stride).rev();
            let before = self.matching_steps(reference, left, stride, step, RAMP_EDGES - 1);
            let needed = RAMP_EDGES - 1 - before;
            let right = (i + stride..end).step_by(stride);
            needed == 0 || self.matching_steps(reference, right, stride, step, needed) == needed
        };
        for (y, row) in reference.chunks_exact(width).enumerate() {
            let start = width * y;
            for x in 0..row.len() {
                let i = start + x;
                if check(i, start, start + width, 1) || check(i, x, reference.len(), width) {
                    return true;
                }
            }
        }
        false
    }

    fn matching_steps(
        &self,
        pixels: &[[u8; 4]],
        positions: impl Iterator<Item = usize>,
        stride: usize,
        step: [i16; 3],
        limit: usize,
    ) -> usize {
        let (mut edges, mut repeated) = (0, 0);
        for j in positions {
            let (a, b) = (pixels[j - stride], pixels[j]);
            if a == b {
                repeated += 1;
                if repeated >= RAMP_PLATEAU {
                    break;
                }
            } else if self.unit_step(a, b) == Some(step) {
                edges += 1;
                if edges == limit {
                    break;
                }
                repeated = 0;
            } else {
                break;
            }
        }
        edges
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct ViewError {
    pub(super) squared: f64,
    pub(super) light: f64,
}
