#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=1.26", "scipy>=1.11", "scikit-image>=0.24"]
# ///
"""Full-reference picture and presentation quality of packed QuaLix video."""


import argparse
import hashlib
import json
from fractions import Fraction
from pathlib import Path

from playback.display import COLORS
from playback.sequence import assess
from playback.vmaf import vmaf_1080p


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for arg in ("reference", "decoded"):
        p.add_argument(arg, type=Path)
    p.add_argument("--width", type=int, required=True)
    p.add_argument("--height", type=int, required=True)
    p.add_argument("--color", choices=COLORS, required=True)
    p.add_argument("--fps", required=True, type=Fraction)
    p.add_argument("--trace", type=Path, help="Metal player JSON with QLX_TRACE_PRESENTATION=1")
    p.add_argument("--clip", type=Path, help="verify the encoded asset SHA-256 in a presentation trace")
    p.add_argument(
        "--metal-capture", action="store_true", help="second input is linear RGBA16Float GPU readback"
    )
    p.add_argument(
        "--vmaf-1080p", action="store_true", help="also run the opaque SDR 1080p/3H VMAF NEG model"
    )
    p.add_argument("--hlg-peak", type=float, default=1000.0)
    p.add_argument("--capture-matte", choices=["black", "white"], default="black")
    p.add_argument("--sdr-delta-e00", action="store_true", help="also score D65 CIEDE2000 on sRGB")
    p.add_argument("--hdr-white", type=float, default=203.0)
    p.add_argument("--per-frame", action="store_true")
    p.add_argument("--report", type=Path)
    args = p.parse_args()
    if args.vmaf_1080p and (args.color != "srgb8" or args.trace or args.metal_capture):
        p.error("VMAF 1080p accepts frame-aligned packed sRGB inputs only")
    trace = json.loads(args.trace.read_text())["presentation_trace"] if args.trace else None
    if args.clip:
        if not trace or not trace.get("encoded_sha256"):
            p.error("--clip needs a trace containing the encoded asset digest")
        with args.clip.open("rb") as f:
            if hashlib.file_digest(f, "sha256").hexdigest() != trace["encoded_sha256"]:
                p.error("encoded file does not match the trace digest")
    result = assess(
        args.reference,
        args.decoded,
        args.width,
        args.height,
        args.color,
        args.fps,
        trace,
        args.hlg_peak,
        args.hdr_white,
        args.per_frame,
        args.metal_capture,
        args.sdr_delta_e00,
        args.capture_matte,
    )
    if args.vmaf_1080p:
        result["vmaf_1080p"] = vmaf_1080p(
            args.reference, args.decoded, args.width, args.height, args.fps, args.per_frame
        )
    if trace:
        result["trace_asset_check"] = "encoded_sha256" if args.clip else "geometry_color_count_and_fps"
    for key, path in [("reference", args.reference), ("decoded", args.decoded), ("trace", args.trace)]:
        if path:
            with path.open("rb") as f:
                result[key + "_sha256"] = hashlib.file_digest(f, "sha256").hexdigest()
    report = json.dumps(result, indent=2, allow_nan=False)
    if args.report:
        args.report.write_text(report + "\n")
    else:
        print(report)


if __name__ == "__main__":
    main()
