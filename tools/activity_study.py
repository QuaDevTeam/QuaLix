#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=1.26", "scipy>=1.11", "scikit-image>=0.22"]
# ///
"""Same-source rate, quality and software decode costs by game asset activity."""


import argparse
import json
import platform
import sys
from pathlib import Path

from studies.activity import measure
from studies.activity_sources import CASES, OPTIONAL
from studies.common import GOP, QLX, ROOT, digest, run
from studies.quality import LIMITS
from studies.sources import SINTEL_SHA
from studies.videotoolbox import videotoolbox


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cli", type=Path, default=Path(QLX))
    p.add_argument("--engine", type=Path, default=ROOT.parent / "QuaEngine")
    p.add_argument("--work", type=Path, required=True, help="new directory for this run")
    p.add_argument("--report", type=Path, required=True)
    p.add_argument("--sintel", type=Path, help="optional W3C-hosted Sintel trailer with the frozen digest")
    p.add_argument("--cases", choices=CASES + OPTIONAL, nargs="+", default=CASES)
    p.add_argument("--runs", type=int, default=3)
    p.add_argument("--apple-encoders", action="store_true", help="include hardware-required AVC/HEVC encodes on macOS")
    p.add_argument("--vt-surfaces", type=Path, help="compiled vt-surfaces probe for verified native hardware surfaces")
    sweep = p.add_mutually_exclusive_group()
    sweep.add_argument("--resource-points", action="store_true", help="shorter sweep of lossless and delivery settings")
    sweep.add_argument("--playback-sweep", action="store_true", help="measure the playback profile across all quality levels")
    p.add_argument(
        "--videotoolbox-from", type=Path, help="replay existing 4:2:0 masters via Apple VideoToolbox"
    )
    args = p.parse_args()
    if args.runs < 1 or args.report.exists():
        p.error("use positive runs and a new report path")
    if args.videotoolbox_from:
        report = videotoolbox(args)
        args.report.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
        return
    if "sintel" in args.cases and (not args.sintel or digest(args.sintel) != SINTEL_SHA):
        p.error("supply the frozen trailer with --sintel for this optional case")
    args.work.mkdir(parents=True)
    host = (
        run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True).stdout.strip()
        if sys.platform == "darwin"
        else platform.processor()
    )
    report = {
        "study": "QLX game asset activity and codec matrix",
        "platform": platform.platform(),
        "cpu": host,
        "ffmpeg": run(["ffmpeg", "-version"], capture_output=True, text=True).stdout.splitlines()[0],
        "qlx_sha256": digest(args.cli),
        "aomenc": next(
            v.strip()
            for v in run(["aomenc", "--help"], capture_output=True, text=True).stdout.splitlines()
            if "AOMedia Project AV1 Encoder" in v
        ),
        "quality_limits": LIMITS,
        "key_interval": GOP,
        "pipe_repetitions": args.runs,
        "apple_encoders": args.apple_encoders,
        "resource_points": args.resource_points,
        "playback_sweep": args.playback_sweep,
        "cases": {},
    }
    for case in args.cases:
        report["cases"][case] = measure(args, case)
        (args.work / "progress.json").write_text(json.dumps(report, allow_nan=False))
    args.report.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
