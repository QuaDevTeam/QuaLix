import struct
import tempfile
import unittest
from fractions import Fraction
from pathlib import Path

from studies.scenario_sources import (
    parse_y4m_header,
    sparse_y4m_indices,
    y4m_plane_bytes,
)


class ScenarioStudyTest(unittest.TestCase):
    def test_sparse_y4m_indices_match_ffmpeg_fps_grid(self):
        # 50 Hz -> 24 Hz (old_town_cross_444_720p50, start=100)
        idx50 = sparse_y4m_indices(100, 12, Fraction(50, 1), 24)
        self.assertEqual(idx50, [101, 103, 105, 107, 109, 111, 113, 115, 117, 119, 121, 123])
        # 60 Hz -> 24 Hz (Twitch 60fps Y4M, start=720)
        idx60 = sparse_y4m_indices(720, 6, Fraction(60, 1), 24)
        self.assertEqual(idx60, [721, 723, 726, 728, 731, 733])
        # 60 Hz -> 24 Hz 1-based PNG master (start=721)
        idx_png = sparse_y4m_indices(721, 6, Fraction(60, 1), 24)
        self.assertEqual(idx_png, [722, 724, 727, 729, 732, 734])

    def test_y4m_header_and_plane_strides(self):
        hdr, w, h, fps, cs = parse_y4m_header(
            b"YUV4MPEG2 W1280 H720 F50:1 Ip A1:1 C444\nFRAME\n"
        )
        self.assertTrue(hdr.endswith(b"\n"))
        self.assertEqual((w, h, fps, cs), (1280, 720, Fraction(50, 1), b"444"))
        self.assertEqual(y4m_plane_bytes(w, h, cs), 1280 * 720 * 3)
        self.assertEqual(y4m_plane_bytes(1920, 1080, b"420jpeg"), 1920 * 1080 * 3 // 2)

    def test_only_v7_header_matches_signature(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "hdr.qlx"
            p.write_bytes(struct.pack("<4sHBB6I", b"QLX\x07", 32, 1, 255, 64, 64, 24, 1, 1, 24))
            self.assertEqual(p.read_bytes()[:4], b"QLX\x07")
