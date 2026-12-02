import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from colour_conformance import check_anchors, negative_controls, pictures
from playback.display import Display
from playback.metrics import picture
from playback.sequence import assess


class ColourTests(unittest.TestCase):
    def test_full_range_and_reference_vectors(self):
        for color, codes, alpha_levels in [("srgb8", 256, 256), ("pq10", 1024, 4), ("hlg10", 1024, 4)]:
            with self.subTest(color=color):
                rgb, alpha, packed = pictures(color)
                for channel in range(3):
                    np.testing.assert_array_equal(np.unique(rgb[..., channel]), np.arange(codes))
                self.assertEqual(len(np.unique(alpha)), alpha_levels)
                self.assertEqual(packed.shape[-1], 4)
                self.assertEqual(check_anchors(color), 44 if color == "srgb8" else 54)
                self.assertEqual(len(negative_controls(color)), 4 if color == "srgb8" else 5)

    def test_sdr_hue_change_at_similar_luma(self):
        a, b = (
            np.tile(np.array(pixel, dtype=np.uint8), (15, 13, 1))
            for pixel in ([255, 0, 0, 255], [0, 75, 0, 255])
        )
        row, _ = picture(a, b, Display("srgb8", 1000, 203), False, False, sdr_delta_e00=True)
        self.assertGreater(row["ssim"], 0.999)
        # Independent reference: colour-science 0.4.7, D65, CIE 2000.
        self.assertAlmostEqual(row["de_max"], 68.18629, delta=0.005)

    def test_white_linear_capture_and_transparent_rgb(self):
        a = np.zeros((2, 12, 13, 4), dtype=np.uint8)
        a[..., 0] = 255
        with tempfile.TemporaryDirectory() as tmp:
            orig, test = (Path(tmp) / name for name in ("source", "capture"))
            a.tofile(orig)
            np.ones(a.shape, dtype="<f2").tofile(test)
            row = assess(
                orig, test, 13, 12, "srgb8", 24, capture=True, capture_matte="white", sdr_delta_e00=True
            )
            self.assertEqual(set(row["views"]), {"white"})
            self.assertEqual(row["views"]["white"]["delta_e_00_max"], 0)
            self.assertEqual(row["output_alpha_peak_error"], 0)
            with self.assertRaises(ValueError):
                assess(orig, test, 13, 12, "pq10", 24, capture=True, sdr_delta_e00=True)


if __name__ == "__main__":
    unittest.main()
