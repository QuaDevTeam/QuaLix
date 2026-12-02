import csv
import json
import struct
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from blind_review import descriptor, prepare, summarize


class BlindReviewTests(unittest.TestCase):
    def test_only_current_bitstream_version_can_enter_review(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "header.qlx"
            for version in range(256):
                path.write_bytes(struct.pack("<3sBHBB6I", b"QLX", version, 32, 1, 0, 1, 1, 24, 1, 1, 1))
                if version == 7:
                    descriptor(path)
                else:
                    with self.assertRaises(ValueError):
                        descriptor(path)

    def test_blinding_balance_empty_partial_and_paired_observers(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for name, q in [("a", 0), ("b", 2)]:
                (root / f"{name}.qlx").write_bytes(
                    struct.pack("<4sHBB6I", b"QLX\x07", 32, 1, q, 12, 12, 24, 1, 1, 1)
                )
            manifest = root / "input.json"
            manifest.write_text(
                json.dumps(
                    {"clips": [{"id": "title", "reference": "a.qlx", "conditions": {"q2": "b.qlx"}}]}
                )
            )
            out = root / "test"
            prepare(manifest, out, 2, 7)
            self.assertIsNone(summarize(out)["results"])
            key = json.loads((out / "private/key.json").read_text())
            orders = list(key["sheets"].values())
            self.assertEqual(orders[0], list(reversed(orders[1])))

            def save(path, ratings):
                with path.open("w", newline="") as f:
                    writer = csv.DictWriter(f, fieldnames=list(ratings[0]))
                    writer.writeheader()
                    writer.writerows(ratings)

            for sheet in key["sheets"]:
                file = out / "blind" / sheet
                with file.open() as f:
                    rows = list(csv.DictReader(f))
                for r in rows:
                    self.assertNotEqual(r["reference"], r["test"])
                    r["score"] = (
                        "5" if key["trials"][r["trial"]]["condition"] == "hidden_reference" else "3"
                    )

                save(file, rows)
            scores = summarize(out)
            self.assertEqual(scores["complete_observers"], 2)
            self.assertEqual(
                scores["results"]["q2"]["paired_difference_from_hidden_reference"],
                {"mean": -2, "ci95": [-2, -2]},
            )
            self.assertEqual(
                scores["per_clip"]["title"]["q2"]["score_histogram_1_to_5"], [0, 0, 2, 0, 0]
            )
            rows[0]["score"] = ""
            save(file, rows)
            with self.assertRaises(ValueError):
                summarize(out)
