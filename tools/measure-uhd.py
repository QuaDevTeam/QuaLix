#!/usr/bin/env python3
"""UHD HDR working set, exact output, seek latency and optional Metal presentation."""
import argparse
import hashlib
import json
import os
import platform
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from studies.common import timed_encode

ROOT = Path(__file__).resolve().parents[1]
QLX = ROOT / "target/release/qualix"


def call(*args, **kwargs):
    return subprocess.run([str(x) for x in args], check=True, **kwargs)


def verify(clip, expected):
    with subprocess.Popen([QLX, "decode", clip, "-"], stdout=subprocess.PIPE) as p:
        result = hashlib.file_digest(p.stdout, "sha256").hexdigest()
        if p.wait() or result != expected:
            raise ValueError(f"roundtrip mismatch in {clip}")


def process_usage(clip):
    start = time.perf_counter()
    p = subprocess.Popen([QLX, "decode", clip, "-"], stdout=subprocess.DEVNULL)
    _, status, usage = os.wait4(p.pid, 0)
    p.returncode = os.waitstatus_to_exitcode(status)
    if p.returncode:
        raise RuntimeError("decode failed")
    elapsed = time.perf_counter() - start
    cpu = usage.ru_utime + usage.ru_stime
    return {"wall_s": elapsed, "peak_rss_bytes": usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
            "cpu_s": cpu, "cpu_pct_one_core": 100 * cpu / elapsed}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--report", required=True, type=Path)
    p.add_argument("--player", type=Path, help="optional macOS Metal player; opens a window")
    p.add_argument("--cases", choices=("ui1080", "ui4k", "pan8k"), nargs="+", default=("ui4k", "pan8k"))
    p.add_argument("--profiles", choices=("fast", "playback", "compact", "dense", "raw-keys"), nargs="+",
                   default=("compact", "raw-keys"))
    p.add_argument("--frames", type=int, help="override the frame count per clip")
    args = p.parse_args()
    if args.frames is not None and args.frames < 1:
        p.error("frame count must be positive")
    report = {"host": platform.platform(), "runs": 5, "cli_sha256": hashlib.sha256(QLX.read_bytes()).hexdigest(),
              "cases": {}}
    for label, w, h, count, fps, gop, color, scene in [
        ("ui1080", 1920, 1080, 120, "60", 30, "srgb8", "ui"),
        ("ui4k", 3840, 2160, 120, "120", 30, "pq10", "ui"),
        ("pan8k", 7680, 4320, 36, "120000/1001", 12, "hlg10", "pan"),
    ]:
        if label not in args.cases:
            continue
        count = args.frames or count
        print(f"Measuring {label}", file=sys.stderr, flush=True)
        with tempfile.TemporaryDirectory(prefix="qualix-uhd-") as folder:
            raw = Path(folder) / "source.raw"
            call(QLX, "synth", raw, w, h, count, color, scene)
            with raw.open("rb") as src:
                expected = hashlib.file_digest(src, "sha256").hexdigest()
            case = {"width": w, "height": h, "frames": count, "fps": fps, "key_interval": gop,
                    "color": color, "raw_sha256": expected, "profiles": {}}
            for profile in args.profiles:
                clip = Path(folder) / (profile + ".qlx")
                enc, _ = timed_encode([QLX, "encode-raw", raw, clip, w, h, fps, color, gop, 0, profile])
                verify(clip, expected)
                row = {"bytes": clip.stat().st_size, "ratio": raw.stat().st_size / clip.stat().st_size,
                       "bit_exact": True, "encode_process": enc, "decode_process": process_usage(clip),
                       "core": json.loads(call(QLX, "bench", clip, 5, capture_output=True).stdout)}
                if args.player and profile == "raw-keys":
                    loops = 4 if label == "ui4k" else 12
                    for key, copy in [("metal_copy", "1"), ("metal", "0")]:
                        row[key] = json.loads(call(sys.executable, ROOT / "tools/measure-player.py",
                                              args.player, clip, loops, "--fullscreen", capture_output=True,
                                              env={**os.environ, "QLX_METAL_COPY_UPLOAD": copy}).stdout)
                case["profiles"][profile] = row
        report["cases"][label] = case
    args.report.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
