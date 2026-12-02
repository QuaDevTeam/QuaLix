import unittest

from studies.corpus_analysis import compare, frontier, summarize


def observations(factor=1):
    return [
        {"actual_bps": n * factor, "psnr_db": q, "ssim": 1 - 10 ** (-q / 10)}
        for n, q in zip((100, 200, 400, 800, 1600), (20, 23, 26, 29, 32))
    ]


class CorpusAnalysisTest(unittest.TestCase):
    def test_direction_and_shared_interval(self):
        for metric in ("psnr_db", "ssim_db"):
            test, anchor = observations(2), observations()
            # Trim an endpoint from each side, keeping an exactly doubled rate on the overlap.
            result = compare(test[1:], anchor[:-1], metric)
            self.assertAlmostEqual(result["delta_percent"], 100, places=8)
            self.assertAlmostEqual(
                compare(anchor[:-1], test[1:], metric)["delta_percent"], -50, places=8
            )

    def test_exact_and_dominated_points(self):
        points = observations()
        points += [
            {"actual_bps": 190, "psnr_db": 19, "ssim": 0.5},
            {"actual_bps": 800, "psnr_db": None, "ssim": 1},
        ]
        self.assertEqual(frontier(points, "psnr_db"), [(100, 20), (200, 23), (400, 26)])
        self.assertIsNone(compare(points, observations(), "psnr_db")["delta_percent"])

    def test_no_extrapolation_or_implicit_win(self):
        much_higher = [{**r, "psnr_db": r["psnr_db"] + 50} for r in observations()]
        self.assertIsNone(
            compare(much_higher, observations(), "psnr_db")["delta_percent"]
        )
        result = summarize([100, -50, None])
        self.assertAlmostEqual(result["geomean_percent"], 0)
        self.assertEqual(
            (result["eligible"], result["total"], result["qlx_smaller"]), (2, 3, 1)
        )
