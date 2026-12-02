import math
import sys
import tempfile
import unittest
from fractions import Fraction
from pathlib import Path

import numpy as np
from numpy.lib.stride_tricks import sliding_window_view

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from playback.display import Display, itp_from_nits, pq_nits
from playback.metrics import picture
from playback.sequence import assess
from playback.timeline import presentation_slots


class QualityTests(unittest.TestCase):
    def score(self, a, b, color="srgb8", trace=None):
        with tempfile.TemporaryDirectory() as folder:
            ref, decoded = (Path(folder) / n for n in ("reference", "decoded"))
            a.tofile(ref)
            b.tofile(decoded)
            return assess(ref, decoded, a.shape[2], a.shape[1], color, 24, trace)

    def test_valid_gaussian_ssim_across_stripe_boundary(self):
        rng = np.random.default_rng(54)
        a, b = [rng.integers(0, 256, (141, 23), dtype=np.uint8) for _ in range(2)]
        frames = [np.dstack([v, v, v, np.full_like(v, 255)]) for v in (a, b)]
        stats, _ = picture(*frames, Display("srgb8", 1000, 203), False, False)
        windows = [sliding_window_view(x.astype(float) / 255, (11, 11)) for x in (a, b)]
        kernel = np.exp(-(np.arange(-5, 6, dtype=float) ** 2) / (2 * 1.5**2))
        weights = np.outer(kernel, kernel) / kernel.sum() ** 2
        x, y = windows
        mx, my = [(v * weights).sum(axis=(-2, -1)) for v in windows]
        dx, dy = x - mx[..., None, None], y - my[..., None, None]

        def avg(v):
            return (v * weights).sum(axis=(-2, -1))

        expected = (
            (2 * mx * my + 0.01**2)
            * (2 * avg(dx * dy) + 0.03**2)
            / ((mx**2 + my**2 + 0.01**2) * (avg(dx * dx) + avg(dy * dy) + 0.03**2))
        )
        self.assertAlmostEqual(stats["ssim"], expected.mean(), places=12)

    def test_reference_transfers_and_annex_blue(self):
        np.testing.assert_allclose(
            pq_nits(np.array([0, 0.5080784215, 0.7518270962, 1])), [0, 100, 1000, 10000], atol=1e-5
        )
        # The published Annex 4 intermediate values are rounded.
        expected = [0.3554, 0.1346, -0.1613]
        np.testing.assert_allclose(
            itp_from_nits(np.array([8.753, 2.291, 181.3])), expected, atol=0.00035
        )
        np.testing.assert_allclose(
            itp_from_nits(np.array([100.0, 100.0, 100.0])), [0.5080784215, 0, 0], atol=1e-8
        )
        hlg = Display("hlg10", 1000, 203)
        self.assertAlmostEqual(hlg.peak * hlg.lookup[767] ** hlg.gamma, 203.0, delta=1.0)

    def test_hidden_rgb_and_alpha_backgrounds(self):
        a = np.zeros((2, 12, 15, 4), dtype=np.uint8)
        b = a.copy()
        b[..., :3] = 255
        result = self.score(a, b)
        self.assertFalse(result["bit_exact_on_scored_slots"])
        self.assertEqual(result["views"]["white"]["ssim_mean"], 1)
        self.assertEqual(result["views"]["black"]["ssim_mean"], 1)
        a[..., :3] = 255
        b[..., 3] = 255
        result = self.score(a, b)
        self.assertEqual(result["alpha_peak_error"], 255)
        self.assertAlmostEqual(result["views"]["white"]["ssim_mean"], 1)
        self.assertLess(result["views"]["black"]["ssim_mean"], 0.001)

    def test_identical_psnr_different_temporal_error(self):
        a = np.full((4, 12, 13, 4), 128, dtype=np.uint8)
        a[..., 3] = 255
        steady = a.copy()
        steady[..., :3] += 4
        flicker = steady.copy()
        flicker[1::2, ..., :3] -= 8
        one, two = self.score(a, steady), self.score(a, flicker)
        self.assertEqual(one["rgb_psnr_db"], two["rgb_psnr_db"])
        self.assertEqual(one["views"]["black"]["temporal_error_rms"], 0)
        self.assertAlmostEqual(two["views"]["black"]["temporal_error_rms"], 8 / 255)

    def test_trace_holds_loops_and_uncovered_start(self):
        a = np.zeros((4, 12, 13, 4), dtype=np.uint8)
        a[..., 3] = 255
        for n in range(4):
            a[n, ..., :3] = n * 30
        t = {
            "kind": "presentation",
            "width": 13,
            "height": 12,
            "color": 1,
            "fps_num": 24,
            "fps_den": 1,
            "clip_frames": 4,
            "timeline_frames": 8,
            "events": [[0.1 + n / 24, n] for n in (1, 2, 4, 5, 6, 7)],
        }
        result = self.score(a, a, trace=t)
        self.assertEqual(result["timing"]["unobserved_slots"], 1)
        self.assertEqual(result["timing"]["wrong_frame_slots"], 1)
        self.assertEqual(result["timing"]["held_slots"], 1)
        self.assertEqual(result["rgb_peak_error"], 30)
        self.assertGreater(result["views"]["black"]["temporal_error_rms"], 0)
        for invalid in [[], [[0, 0], [0, 1]], [[math.nan, 1]], [[0.5, 8]]]:
            with self.assertRaises(ValueError):
                presentation_slots({**t, "events": invalid}, 13, 12, "srgb8", 4, Fraction(24))
        with self.assertRaises(ValueError):
            presentation_slots(t, 13, 12, "srgb8", 4, Fraction(60))

    def test_hdr_mattes_and_exact_identity(self):
        for color in ("pq10", "hlg10"):
            a = np.full((2, 11, 14), 512 | (512 << 10) | (512 << 20), dtype="<u4")
            b = a.copy()
            b[:, 0:3] |= np.uint32(3 << 30)
            result = self.score(a, b, color)
            self.assertGreater(result["views"]["black"]["delta_e_itp_mean"], 0)
            self.assertGreater(result["views"]["white"]["delta_e_itp_fraction_above_1"], 0)
            same = self.score(a, a, color)
            self.assertEqual(same["views"]["white"]["delta_e_itp_max"], 0)

    def test_linear_capture_measures_shader_output(self):
        packed = np.zeros((2, 13, 12, 4), dtype=np.uint8)
        packed[..., 3] = 255
        out = np.zeros_like(packed, dtype="<f2")
        out[..., 3] = 1
        with tempfile.TemporaryDirectory() as folder:
            a, b = (Path(folder) / n for n in ("packed", "gpu"))
            packed.tofile(a)
            out.tofile(b)
            result = assess(a, b, 12, 13, "srgb8", 24, capture=True)
            self.assertEqual(result["views"]["black"]["linear_rgb_rmse"], 0)
            self.assertEqual(set(result["views"]), {"black"})
            out[1, 4, 4, 0] = 0.25
            out.tofile(b)
            result = assess(a, b, 12, 13, "srgb8", 24, capture=True)
            self.assertEqual(result["views"]["black"]["linear_rgb_peak_error"], 0.25)
            self.assertGreater(result["views"]["black"]["temporal_error_rms"], 0)
            out[0, 0, 0, 0] = np.nan
            out.tofile(b)
            with self.assertRaises(ValueError):
                assess(a, b, 12, 13, "srgb8", 24, capture=True)


if __name__ == "__main__":
    unittest.main()
