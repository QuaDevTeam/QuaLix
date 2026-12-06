"""Build small real input files and inspect QLX independently of the CLI's metadata printer."""

import os
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[2]
CLI = Path(os.environ.get("QUALIX_CLI", ROOT / "target/release/qualix"))
FF = ["ffmpeg", "-hide_banner", "-nostdin", "-v", "error", "-y"]


def call(*args, data=None):
    proc = subprocess.run(args, input=data, capture_output=True, check=False)
    if proc.returncode:
        raise AssertionError(f"{args!s}\n{proc.stderr.decode(errors='replace')}")
    return proc.stdout


class Header(NamedTuple):
    color: int
    q: int
    width: int
    height: int
    num: int
    den: int
    count: int
    gop: int


class MediaCase(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def source(self, name, pixels, fmt, size, *opts, rate="24"):
        path = self.root / name
        call(
            *FF,
            "-f",
            "rawvideo",
            "-pixel_format",
            fmt,
            "-video_size",
            size,
            "-framerate",
            rate,
            "-i",
            "pipe:0",
            *opts,
            path,
            data=pixels,
        )
        return path

    def transcode(self, source, *opts, name="clip"):
        dest = self.root / (name + ".qlx")
        report = call(CLI, "encode", source, dest, *opts)
        with dest.open("rb") as stream:
            magic, size, *fields = struct.unpack("<4sHBB6I", stream.read(32))
        self.assertEqual((magic, size), (b"QLX\x08", 32))
        h = Header(*fields)
        pixels = call(CLI, "decode", dest, "-")
        self.assertEqual(len(pixels), h.width * h.height * h.count * 4)
        return h, pixels, dest, report

    def rejects(self, source, *opts):
        dest = self.root / "rejected.qlx"
        p = subprocess.run(
            [CLI, "encode", source, dest, *opts], capture_output=True, check=False
        )
        self.assertNotEqual(p.returncode, 0)
        self.assertFalse(dest.exists())
        self.assertFalse(list(self.root.glob("*.partial")))
        return p.stderr.decode(errors="replace")
