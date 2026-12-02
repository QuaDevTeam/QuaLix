#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=1.26", "scipy>=1.11"]
# ///
"""Paired QLX encoder and playback-quality study on fixed motion sources."""


import argparse
import json
import platform
import tempfile
from pathlib import Path

from playback.vmaf import vmaf_1080p
from studies.common import GOP, QLX, ROOT, digest, run
from studies.motion import (
    dominated_levels,
    held_frame_control,
    metal_scores,
    peer,
    qlx_pair,
)
from studies.sources import FROZEN, SINTEL_SHA, source


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engine", type=Path, default=ROOT.parent / "QuaEngine")
    p.add_argument("--sintel", type=Path, help="W3C-hosted Sintel trailer with the documented digest")
    p.add_argument(
        "--player", type=Path, help="optional Metal player for shader readback and one visible playback"
    )
    p.add_argument(
        "--vmaf-1080p", action="store_true", help="also score SDR motion clips using FFmpeg/libvmaf"
    )
    p.add_argument("--report", type=Path, required=True)
    p.add_argument(
        "--case",
        choices=[
            "engine-motion",
            "opening",
            "sintel",
            "ui",
            "painted-pan",
            "particles",
            "cuts",
            "ramp-pq10",
            "ramp-hlg10",
        ],
        action="append",
    )
    args = p.parse_args()
    args.color = "srgb8"
    cases = args.case or [
        "engine-motion",
        "opening",
        *(["sintel"] if args.sintel else []),
        "ui",
        "painted-pan",
        "particles",
        "cuts",
        "ramp-pq10",
        "ramp-hlg10",
    ]
    if "sintel" in cases and (not args.sintel or digest(args.sintel) != SINTEL_SHA):
        p.error("Sintel requires the frozen W3C trailer")
    report = {
        "protocol": "QuaLix motion study",
        "platform": platform.platform(),
        "cpu": (
            run(
                ["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True
            ).stdout.strip()
            if platform.system() == "Darwin"
            else platform.machine()
        ),
        "ffmpeg": run(["ffmpeg", "-version"], capture_output=True, text=True).stdout.splitlines()[0],
        "rustc": run(["rustc", "-V"], capture_output=True, text=True).stdout.strip(),
        "gop": GOP,
        "cli_sha256": digest(Path(QLX)),
        "cases": {},
    }
    for name in cases:
        with tempfile.TemporaryDirectory(prefix="qualix-motion-") as folder:
            tmp = Path(folder)
            raw = tmp / "input.raw"
            w, h, fps, color, desc = source(name, raw, args)
            sha = digest(raw)
            if name in FROZEN and sha != FROZEN[name]:
                raise ValueError(f"source drift for {name}: {sha}")
            case = {
                "usage": "tuning"
                if name == "engine-motion"
                else "holdout"
                if name in FROZEN
                else "control",
                "source": desc,
                "raw_sha256": sha,
                "raw_bytes": raw.stat().st_size,
                "width": w,
                "height": h,
                "fps": fps,
                "color": color,
                "qlx": {},
                "x264rgb": {},
            }
            levels = range(5) if name in FROZEN else (0, 2, 4) if name.startswith("ramp-") else (0,)
            for q in levels:
                print(f"{name} QLX q{q}", flush=True)
                case["qlx"][str(q)] = qlx_pair(raw, tmp, (w, h, fps, color), q, sha)
                if args.vmaf_1080p and name in FROZEN:
                    case["qlx"][str(q)]["quality"]["vmaf_1080p"] = vmaf_1080p(
                        raw, tmp / "decoded.raw", w, h, fps
                    )
                if name == "engine-motion" and q == 0:
                    case["synthetic_hold_control"] = held_frame_control(
                        raw, tmp / "decoded.raw", (w, h, fps, color), raw.stat().st_size // (4 * w * h)
                    )
                if args.player and (
                    (name == "engine-motion" and q == 0)
                    or (name == "opening" and q == 2)
                    or name.startswith("ramp-")
                ):
                    case["qlx"][str(q)]["metal"] = metal_scores(
                        args.player,
                        tmp / "compact.qlx",
                        raw,
                        tmp,
                        (w, h, fps, color),
                        name == "engine-motion",
                    )
            case["qlx_size_quality_dominated_by"] = dominated_levels(case)
            if name in FROZEN:
                for crf in (0, 6, 12, 18):
                    print(f"{name} x264rgb CRF {crf}", flush=True)
                    case["x264rgb"][str(crf)] = peer(raw, tmp, w, h, fps, crf, args.vmaf_1080p)
            report["cases"][name] = case
    args.report.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
