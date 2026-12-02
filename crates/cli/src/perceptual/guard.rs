use super::display::{Display, ViewError};
use crate::Result;
use qualix::Color;
pub(super) const TEMPORAL_RMS: f64 = 0.002;
pub(super) const DARK_BIAS: f64 = 0.25;
pub(super) const DARK_MEAN: f64 = 20.0;
/// Side of the square regions scored for local flicker, in pixels.
pub(super) const FLICKER_TILE: usize = 16;
/// Steady source pixels move by at most this many codes per channel.
pub(super) const STEADY_CODES: u32 = 1;
#[derive(Default, Clone, Copy)]
struct CacheEntry {
    key: u64,
    views: [ViewError; 2],
}

#[derive(Default)]
pub(super) struct Scores {
    pub(super) peak: f64,
    pub(super) rms: f64,
    pub(super) temporal: f64,
    /// Error change after compensating global integer motion of the source.
    /// Reported for review; the gate still uses the fixed-position score.
    pub(super) temporal_mc: f64,
    /// Worst 16×16 tile RMS of the error change over steady source pixels.
    pub(super) flicker: f64,
    pub(super) dark: f64,
    pub(super) ramp: bool,
    pub(super) frames: u32,
}

pub(super) struct Guard {
    width: usize,
    display: Display,
    pub(super) scores: Scores,
    previous: Vec<[f32; 2]>,
    current: Vec<[f32; 2]>,
    previous_reference: Vec<u8>,
    cache: Vec<CacheEntry>,
}

impl Guard {
    pub(super) fn new(color: Color, width: usize, pixels: usize) -> Self {
        Self {
            width,
            display: Display::new(color),
            scores: Scores::default(),
            previous: vec![[0.0; 2]; pixels],
            current: vec![[0.0; 2]; pixels],
            previous_reference: Vec::new(),
            cache: vec![CacheEntry::default(); 1 << 14],
        }
    }

    pub(super) fn frame(&mut self, reference: &[u8], test: &[u8]) -> Result<()> {
        let (mut sse, mut change) = ([0.0; 2], [0.0; 2]);
        let (mut dark_sum, mut dark_difference) = ([0.0; 2], [0.0; 2]);
        let n = self.previous.len() as f64;
        let mut peak_squared = 0.0_f64;
        for (((r, t), prev), cur) in reference
            .as_chunks::<4>()
            .0
            .iter()
            .zip(test.as_chunks::<4>().0)
            .zip(&self.previous)
            .zip(&mut self.current)
        {
            let (a, b) = (u32::from_le_bytes(*r), u32::from_le_bytes(*t));
            if self.display.color == Color::Srgb8 {
                for matte in 0..2 {
                    // Once the accumulated nonnegative source luma exceeds this
                    // limit, this frame cannot qualify as dark on this matte.
                    if dark_sum[matte] <= DARK_MEAN * n {
                        let y = self.display.sdr_luma(r, matte);
                        dark_sum[matte] += y;
                        if a != b {
                            dark_difference[matte] += self.display.sdr_luma(t, matte) - y;
                        }
                    }
                }
            }
            let views = if a == b {
                [ViewError::default(); 2]
            } else {
                let key = (u64::from(a) << 32) | u64::from(b);
                let slot = (a ^ b.rotate_left(11)).wrapping_mul(0x9e3779b9) >> 18;
                let cached = &mut self.cache[slot as usize];
                if cached.key != key {
                    *cached = CacheEntry {
                        key,
                        views: self.display.difference(a, b)?,
                    };
                }
                cached.views
            };
            for (i, v) in views.iter().enumerate() {
                peak_squared = peak_squared.max(v.squared);
                sse[i] += v.squared;
                if self.scores.frames != 0 {
                    change[i] += (v.light - f64::from(prev[i])).powi(2);
                }
                cur[i] = v.light as f32;
            }
        }
        let mut change_mc = change;
        let mut flicker = 0.0_f64;
        if self.scores.frames != 0 {
            let (dx, dy) = global_motion(reference, &self.previous_reference, self.width);
            let (w, h) = (self.width, self.current.len() / self.width);
            let hdr = self.display.color != Color::Srgb8;
            let words =
                |p: &[u8], i: usize| u32::from_le_bytes(p[4 * i..4 * i + 4].try_into().unwrap());
            let columns = w.div_ceil(FLICKER_TILE);
            // Per tile: pixels, steady pixels, and squared error change per matte.
            let mut tiles = vec![(0u32, 0u32, [0.0f64; 2]); columns * h.div_ceil(FLICKER_TILE)];
            change_mc = [0.0; 2];
            for y in 0..h {
                for x in 0..w {
                    let tile = &mut tiles[y / FLICKER_TILE * columns + x / FLICKER_TILE];
                    tile.0 += 1;
                    let (sx, sy) = (x as isize - dx, y as isize - dy);
                    if sx < 0 || sy < 0 || sx >= w as isize || sy >= h as isize {
                        continue; // newly exposed content has no earlier error
                    }
                    let (i, j) = (y * w + x, sy as usize * w + sx as usize);
                    let (c, p) = (self.current[i], self.previous[j]);
                    let d = [0, 1].map(|m| (f64::from(c[m]) - f64::from(p[m])).powi(2));
                    for m in 0..2 {
                        change_mc[m] += d[m];
                    }
                    if steady(words(reference, i), words(&self.previous_reference, j), hdr) {
                        tile.1 += 1;
                        for m in 0..2 {
                            tile.2[m] += d[m];
                        }
                    }
                }
            }
            for (pixels, steady, energy) in tiles {
                // A tile counts once at least half of it held still.
                if steady > 0 && 2 * steady >= pixels {
                    flicker = flicker.max((energy[0].max(energy[1]) / f64::from(steady)).sqrt());
                }
            }
        }
        std::mem::swap(&mut self.previous, &mut self.current);
        self.previous_reference.clear();
        self.previous_reference.extend_from_slice(reference);
        let s = &mut self.scores;
        s.peak = s.peak.max(peak_squared.sqrt());
        s.rms = s.rms.max((sse[0].max(sse[1]) / n).sqrt());
        s.temporal = s.temporal.max((change[0].max(change[1]) / n).sqrt());
        s.temporal_mc = s
            .temporal_mc
            .max((change_mc[0].max(change_mc[1]) / n).sqrt());
        s.flicker = s.flicker.max(flicker);
        for matte in 0..2 {
            if dark_sum[matte] <= DARK_MEAN * n {
                s.dark = s.dark.max((dark_difference[matte] / n).abs());
            }
        }
        s.frames += 1;
        if self.failure().is_none() {
            self.scores.ramp = self.display.collapsed_ramp(
                reference.as_chunks::<4>().0,
                test.as_chunks::<4>().0,
                self.width,
            );
        }
        Ok(())
    }

    pub(super) fn failure(&self) -> Option<&'static str> {
        let s = &self.scores;
        let (peak, rms) = color_limits(self.display.color);
        if s.peak > peak {
            Some("peak_color")
        } else if s.rms > rms {
            Some("frame_color_rms")
        } else if s.temporal > TEMPORAL_RMS {
            Some("temporal_lightness_rms")
        } else if s.flicker > flicker_limit(self.display.color) {
            Some("local_flicker")
        } else if s.dark > DARK_BIAS {
            Some("dark_frame_bias")
        } else if s.ramp {
            Some("collapsed_smooth_ramp")
        } else {
            None
        }
    }
}

/// About one just-noticeable lightness step: 1 L* unit for SDR, and the I
/// change that alone gives ΔE_ITP = 1 for PQ and HLG.
pub(super) fn flicker_limit(color: Color) -> f64 {
    if color == Color::Srgb8 {
        0.01
    } else {
        1.0 / 720.0
    }
}

/// Same alpha and every RGB channel within `STEADY_CODES`.
fn steady(a: u32, b: u32, hdr: bool) -> bool {
    let (bits, alpha_shift) = if hdr { (10, 30) } else { (8, 24) };
    let mask = (1 << bits) - 1;
    a >> alpha_shift == b >> alpha_shift
        && (0..3)
            .all(|c| ((a >> (bits * c)) & mask).abs_diff((b >> (bits * c)) & mask) <= STEADY_CODES)
}

pub(super) fn color_limits(color: Color) -> (f64, f64) {
    if color == Color::Srgb8 {
        (2.0, 0.60)
    } else {
        (1.0, 0.40)
    }
}

/// Integer translation of the source between frames, from exact pixel matches
/// on a sparse probe grid. Returns (0, 0) unless a shift clearly explains more.
fn global_motion(current: &[u8], previous: &[u8], width: usize) -> (isize, isize) {
    let (cur, prev) = (current.as_chunks::<4>().0, previous.as_chunks::<4>().0);
    let (w, h) = (width as isize, (cur.len() / width) as isize);
    let (rx, ry) = (12.min((w - 1) / 4), 12.min((h - 1) / 4));
    let probes: Vec<(isize, isize)> = (0..192)
        .map(|i| {
            let x = rx + (w - 2 * rx) * (2 * (i % 16) + 1) / 32;
            let y = ry + (h - 2 * ry) * (2 * (i / 16) + 1) / 24;
            (x, y)
        })
        .collect();
    let score = |dx: isize, dy: isize| {
        probes
            .iter()
            .filter(|&&(x, y)| cur[(y * w + x) as usize] == prev[((y - dy) * w + x - dx) as usize])
            .count()
    };
    let base = score(0, 0);
    let (mut best, mut pan): (usize, (isize, isize)) = (base, (0, 0));
    for dy in -ry..=ry {
        for dx in -rx..=rx {
            let hits = score(dx, dy);
            // Prefer the smallest shift among equally good ones.
            if hits > best || (hits == best && dx.abs() + dy.abs() < pan.0.abs() + pan.1.abs()) {
                (best, pan) = (hits, (dx, dy));
            }
        }
    }
    if best > base + probes.len() / 8 {
        pan
    } else {
        (0, 0)
    }
}
