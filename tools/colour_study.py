#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=1.26", "scipy>=1.11", "scikit-image>=0.24"]
# ///
"""Compare dense q0 and perceptual mastering against compact q0 on identical masters."""


import argparse
import json
import platform
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
from playback.sequence import assess
from playback.vmaf import vmaf_1080p
from studies.common import GOP, QLX, ROOT, digest, run, timed_decode
from studies.masters import UHD, prepare
from studies.sources import FROZEN, SINTEL_SHA

CASES = (
    "engine-motion",
    "opening",
    "sintel",
    "sintel-held",
    "ui",
    "ramp-pq10",
    "ramp-hlg10",
    "midtone-pq10",
    "midtone-hlg10",
    "sparse-pq10",
    "smooth-srgb8",
)
FROZEN_MASTERS = {
    **FROZEN,
    "sintel-held": "8e27941970b55832e3d60e00c042d5e485f68aa9dd4b7891fa4f8d1933837768",
}


def measure(name, args):
    work = args.work / name
    work.mkdir()
    raw = work / "source.raw"
    w, h, fps, color, origin = prepare(name, raw, args)
    raw_hash = digest(raw)
    if name in FROZEN_MASTERS and FROZEN_MASTERS[name] != raw_hash:
        raise ValueError(f"{name} source differs from frozen packed pixels")
    size = raw.stat().st_size
    count = size // (w * h * 4)
    rows = {}
    for mode, quant, profile in [
        ("compact", 0, "compact"),
        ("dense", 0, "dense"),
        ("perceptual", "perceptual", "dense"),
    ]:
        clip = work / f"{mode}.qlx"
        start = time.perf_counter()
        proc = run([QLX, "encode-raw", raw, clip, w, h, fps, color, GOP, quant, profile], capture_output=True)
        wall_s = time.perf_counter() - start
        chosen = json.loads(proc.stdout) if mode == "perceptual" else None
        decoded = work / f"{mode}.raw"
        run([QLX, "decode", clip, decoded])
        sha = digest(decoded)
        if (chosen is None or chosen["selected_q"] == 0) and sha != raw_hash:
            raise ValueError("lossless pixels differ from the source")
        row = {
            "bytes": clip.stat().st_size,
            "sha256": digest(clip),
            "decoded_sha256": sha,
            "wall_encode_s": wall_s,
            "compression_ratio": size / clip.stat().st_size,
            "decode": json.loads(run([QLX, "bench", clip, 5], capture_output=True).stdout),
            "pipe": timed_decode([QLX, "decode", clip, "-"], w * h * 4, count),
        }
        if chosen:
            row["selection"] = chosen
            row["quality"] = assess(raw, decoded, w, h, color, fps, sdr_delta_e00=color == "srgb8")
            if args.vmaf and name in ("engine-motion", "opening", "sintel", "sintel-held"):
                reference = vmaf_1080p(raw, raw, w, h, fps, per_frame=True)
                scored = (
                    reference.copy()
                    if raw_hash == sha
                    else vmaf_1080p(raw, decoded, w, h, fps, per_frame=True)
                )
                loss = np.subtract(reference.pop("per_frame"), scored.pop("per_frame"))
                row["vmaf"] = scored
                row["vmaf_reference"] = reference
                row["vmaf_paired_worst_drop"] = float(loss.max())
                row["vmaf_paired_worst_frame"] = int(loss.argmax())
        rows[mode] = row
        decoded.unlink()
    if rows["perceptual"]["bytes"] > rows["dense"]["bytes"]:
        raise ValueError("perceptual master exceeded its own lossless candidate")
    return {
        "case": name,
        "color": color,
        "origin": origin,
        "width": w,
        "height": h,
        "frames": count,
        "fps": fps,
        "source_sha256": raw_hash,
        "raw_bytes": size,
        "results": rows,
    }


def render_saved(args):
    study = json.loads(args.render_from.read_text())
    cases = {c["case"]: c for c in study["cases"]}
    result = {
        "study": "QuaLix guarded mastering Metal readback",
        "source_report_sha256": digest(args.render_from),
        "cases": [],
    }
    for name in args.cases or cases:
        case = cases[name]
        color = case["color"]
        folder = args.work / name
        raw = folder / "source.raw"
        if digest(raw) != case["source_sha256"]:
            raise ValueError(f"source digest changed: {name}")
        row = {"case": name, "color": color, "profiles": {}}
        for mode in ("dense", "perceptual"):
            clip = folder / (mode + ".qlx")
            sha = digest(clip)
            if sha != case["results"][mode]["sha256"]:
                raise ValueError(f"encoded digest changed: {name}/{mode}")
            sample = {"encoded_sha256": sha}
            for matte in ("black", "white"):
                with tempfile.TemporaryDirectory() as tmp:
                    capture = Path(tmp) / "capture.rgba16f"
                    run([args.player, "--capture-linear", clip, capture, matte])
                    quality = assess(
                        raw,
                        capture,
                        case["width"],
                        case["height"],
                        color,
                        case["fps"],
                        capture=True,
                        capture_matte=matte,
                        sdr_delta_e00=color == "srgb8",
                    )
                    sample[matte] = {"capture_sha256": digest(capture), **quality}
            if name == "opening":
                sample["playback_process"] = json.loads(
                    run(
                        [sys.executable, ROOT / "tools/measure-player.py", args.player, clip, 1],
                        capture_output=True,
                    ).stdout
                )
            row["profiles"][mode] = sample
        result["cases"].append(row)
        print(name, flush=True)
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engine", type=Path, default=ROOT.parent / "QuaEngine")
    p.add_argument("--sintel", type=Path, help="frozen Sintel trailer when either Sintel case is selected")
    p.add_argument(
        "--work",
        type=Path,
        required=True,
        help="clip directory, new for encoding and existing for readback",
    )
    p.add_argument("--report", type=Path, required=True)
    p.add_argument("--cases", choices=CASES + UHD, nargs="+")
    p.add_argument("--vmaf", action="store_true")
    p.add_argument("--render-from", type=Path, help="run GPU checks on the masters recorded in this report")
    p.add_argument("--player", type=Path, help="Metal player with black and white readback")
    args = p.parse_args()
    args.color = "srgb8"
    if args.report.exists():
        p.error("report destination exists")
    if args.render_from or args.player:
        if not (args.render_from and args.player):
            p.error("provide both --render-from and --player for readback")
        report = render_saved(args)
    else:
        args.cases = args.cases or CASES
        has_sintel = any(n in ("sintel", "sintel-held") for n in args.cases)
        if has_sintel and (not args.sintel or digest(args.sintel) != SINTEL_SHA):
            p.error("provide the frozen Sintel trailer with --sintel")
        args.work.mkdir(parents=True)
        report = {
            "study": "QuaLix colour and guarded mastering",
            "host": platform.platform(),
            "encoder_sha256": digest(Path(QLX)),
            "key_interval": GOP,
            "sintel_sha256": SINTEL_SHA if has_sintel else None,
            "numpy": np.__version__,
            "ffmpeg": run(["ffmpeg", "-version"], capture_output=True, text=True).stdout.splitlines()[0],
            "cases": [],
        }
        for name in args.cases:
            print(name, flush=True)
            report["cases"].append(measure(name, args))
    with args.report.open("x") as output:
        json.dump(report, output, indent=2, allow_nan=False)
        output.write("\n")


if __name__ == "__main__":
    main()
