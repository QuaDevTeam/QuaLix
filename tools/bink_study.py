#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=1.26", "scipy>=1.11", "scikit-image>=0.22"]
# ///
"""Score public RAD Video Tools output against the activity study's original SDR pixels."""

import argparse
import hashlib
import json
import os
import platform
import re
import sys
import time
from pathlib import Path

from studies.common import FF, GOP, ROOT, digest, run, timed_decode
from studies.quality import LIMITS, keyframes, quality_summary


def as_windows(path, wine):
    return "Z:" + str(path.resolve()).replace("/", "\\") if wine else str(path.resolve())


def restore_pngs(folder, target, count):
    files = sorted(folder.glob("frame*.png"), key=lambda f: int(re.fullmatch(r"frame(\d+)", f.stem)[1]))
    if [int(f.stem[5:]) for f in files] != list(range(count)):
        raise ValueError(f"RAD converter returned an incomplete sequence in {folder}")
    # Decode the entire numbered sequence; frame count and extent are checked by the quality scorer.
    width = len(files[0].stem) - 5
    run(
        FF
        + [
            "-framerate",
            "24",
            "-start_number",
            "0",
            "-i",
            folder / f"frame%0{width}d.png",
            "-pix_fmt",
            "rgba",
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
            target,
        ]
    )
    return files


def measure(name, src, case, work, args):
    folder = work / name
    folder.mkdir()
    w, h, fps, count = (case[k] for k in ("width", "height", "fps", "frames"))
    raw = src / name / "source.raw"
    if digest(raw) != case["source_sha256"]:
        raise ValueError("activity source digest mismatch")
    imgs = folder / "source"
    imgs.mkdir()
    # Numbered PNG sequence and an explicit list avoid AVI import time-base rounding.
    run(
        FF
        + [
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            f"{w}x{h}",
            "-framerate",
            fps,
            "-i",
            raw,
            "-start_number",
            0,
            "-threads:v",
            1,
            imgs / "frame%04d.png",
        ]
    )
    control = imgs / "check.raw"
    pngs = restore_pngs(imgs, control, count)
    if digest(control) != case["source_sha256"]:
        raise ValueError("PNG input conversion changed samples")
    control.unlink()
    listing = imgs / "input.lst"
    listing.write_bytes(("\r\n".join(as_windows(f, args.wine) for f in pngs) + "\r\n").encode())

    def rad(action, input_path, output_path, *opts):
        run(
            [
                *args.wine,
                args.rad_exe,
                action,
                as_windows(input_path, args.wine),
                as_windows(output_path, args.wine),
                *opts,
                "/O",
                "/AutoClose",
            ],
            timeout=150,
        )

    results = []
    cache = {}
    for version in args.versions:
        for rate in [*args.rates, "quality1"]:
            dest = folder / f"bink{version}-{rate}"
            dest.mkdir()
            clip = dest / ("movie.bk2" if version == 2 else "movie.bik")
            opts = [f"/V{version}00", f"/K{GOP}", f"/F{fps}"]
            if rate == "quality1":
                opts.append("/DataRateByQuality1.0")
            elif rate:
                opts.append(f"/D{rate}")
            start = time.perf_counter()
            rad("binkc", listing, clip, *opts)
            encode_wall = time.perf_counter() - start
            # Use the vendor's own decoder for both generations and for alpha.
            rad("binkconv", clip, dest / "frame.png")
            decoded = dest / "decoded.raw"
            frames = restore_pngs(dest, decoded, count)
            sha = digest(decoded)
            if sha not in cache:
                cache[sha] = quality_summary(raw, decoded, (w, h, fps, "srgb8"))
            row = {
                "family": f"Bink {version}",
                "setting": str(rate or "auto"),
                "target_bytes_per_s": rate if isinstance(rate, int) and rate else None,
                "switches": opts,
                "bytes": clip.stat().st_size,
                "bpp": 8 * clip.stat().st_size / (w * h * count),
                "encode_and_tool_startup_s": encode_wall,
                "encoded_sha256": digest(clip),
                "decoded_sha256": sha,
                "quality": cache[sha],
                "official_png_frames": len(frames),
            }
            # Request group starts individually and check them against sequential vendor output.
            seeks = list(range(GOP, count, GOP))
            for idx in seeks:
                picked = dest / f"seek-{idx}.png"
                rad("binkconv", clip, picked, f"/Include({idx + 1})")
                if digest(picked) != digest(frames[idx]):
                    raise ValueError(f"{name}/{version}/{rate}: group-start output differs at {idx}")
            row["checked_group_starts"] = seeks
            if version == 1:
                row["demux_key_indices"] = keyframes(clip, count, fps)
                # Native FFmpeg Bink 1 is a distinct playback implementation and color conversion.
                dec = FF + [
                    "-hwaccel",
                    "none",
                    "-threads:v",
                    1,
                    "-i",
                    clip,
                    "-an",
                    "-pix_fmt",
                    "rgba",
                    "-threads:v",
                    1,
                    "-f",
                    "rawvideo",
                    "-",
                ]
                if hasattr(os, "wait4"):
                    row["ffmpeg_software_pipe_trials"] = [
                        timed_decode(dec, w * h * 4, count) for _ in range(3)
                    ]
                with decoded.open("wb") as sink:
                    run(dec, stdout=sink)
                row["ffmpeg_decoded_sha256"] = digest(decoded)
                row["ffmpeg_quality"] = quality_summary(raw, decoded, (w, h, fps, "srgb8"))
            results.append(row)
            print(name, row["family"], rate or "auto", row["bytes"], row["quality"]["pass"], flush=True)
            decoded.unlink()
    return {"source_sha256": case["source_sha256"], "opaque": case["opaque"], "results": results}


def native_playback(args):
    peers = json.loads(args.playback_from.read_text())
    comparison = json.loads(args.study.read_text())
    wrapper = [sys.executable, ROOT / "tools/measure-player.py"]
    rows = []
    for name in args.cases:
        entry = peers["cases"][name]
        case = comparison["cases"][name]
        if entry["source_sha256"] != case["source_sha256"]:
            raise ValueError("native players require the same original frames")
        for family in ("QLX", "Bink 1", "Bink 2"):
            if family == "QLX":
                row = next(
                    r for r in case["results"] if r["family"] == family and r["setting"] == "perceptual"
                )
                clip = args.sources / name / "QLX-perceptual.qlx"
                sha = row["encode_sha256"]
                cmd = [*wrapper, args.qlx_player, clip, "1"]
            else:
                version = family[-1]
                row = next(
                    r
                    for r in entry["results"]
                    if r["family"] == family and r["target_bytes_per_s"] == 1000000
                )
                clip = (
                    args.work
                    / name
                    / f"bink{version}-1000000"
                    / ("movie.bik" if version == "1" else "movie.bk2")
                )
                sha = row["encoded_sha256"]
                cmd = [*wrapper, "--external", args.native_player, clip]
            if digest(clip) != sha:
                raise ValueError("native player master changed")
            trials = [json.loads(run(cmd, capture_output=True).stdout) for _ in range(3)]
            rows.append(
                {
                    "case": name,
                    "family": family,
                    "encoded_sha256": sha,
                    "quality": row["quality"],
                    "backend": "Metal" if family == "QLX" else "player default (OpenGL)",
                    "process_trials": trials,
                }
            )
    return {
        "study": "native macOS players, normal speed, startup and presentation included",
        "native_player_sha256": digest(args.native_player),
        "qlx_player_sha256": digest(args.qlx_player),
        "bink_report_sha256": digest(args.playback_from),
        "activity_report_sha256": digest(args.study),
        "platform": platform.platform(),
        "rows": rows,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--study", type=Path, required=True)
    p.add_argument("--sources", type=Path, required=True, help="work directory from activity_study.py")
    p.add_argument("--work", type=Path, required=True)
    p.add_argument("--report", type=Path, required=True)
    p.add_argument("--rad-exe", type=Path, help="official radvideo64.exe on this machine")
    p.add_argument(
        "--wine", type=json.loads, default=[], help="optional JSON argv prefix for Wine or CrossOver"
    )
    p.add_argument("--cases", nargs="+", default=["still", "overlay", "pan", "opening"])
    p.add_argument("--rates", type=int, nargs="+", default=[0, 250000, 1000000, 4000000])
    p.add_argument("--versions", type=int, choices=[1, 2], nargs="+", default=[1, 2])
    p.add_argument("--playback-from", type=Path, help="existing Bink report for a native macOS player replay")
    p.add_argument("--native-player", type=Path, help="public Apple Silicon Bink player executable")
    p.add_argument("--qlx-player", type=Path, help="QuaLix Metal reference player")
    args = p.parse_args()
    if args.playback_from:
        if not (args.native_player and args.qlx_player) or args.report.exists():
            p.error("native replay needs both players and a new report")
        args.report.write_text(json.dumps(native_playback(args), indent=2, allow_nan=False) + "\n")
        return
    if not args.rad_exe:
        p.error("--rad-exe is required for encoding")
    if not isinstance(args.wine, list) or not all(isinstance(v, str) for v in args.wine):
        p.error("wine must be a JSON array of strings")
    if args.report.exists() or any(r != 0 and r < 1000 for r in args.rates):
        p.error("use a new report path and absolute byte rates >=1000 or automatic rate 0")
    study = json.loads(args.study.read_text())
    if study["key_interval"] != GOP or study["quality_limits"] != LIMITS:
        p.error("activity study protocol mismatch")
    args.work.mkdir(parents=True)
    report = {
        "study": "Bink public tools, same-source non-commercial evaluation",
        "platform": platform.platform(),
        "rad_exe_sha256": digest(args.rad_exe),
        "source_manifest_sha256": hashlib.sha256(
            json.dumps(
                {name: study["cases"][name]["source_sha256"] for name in args.cases}, sort_keys=True
            ).encode()
        ).hexdigest(),
        "windows_tool_on_wine": bool(args.wine),
        "quality_limits": LIMITS,
        "key_interval_requested": GOP,
        "cases": {},
    }
    for name in args.cases:
        case = study["cases"][name]
        if case["color"] != "srgb8":
            p.error("this PNG comparison accepts SDR only")
        report["cases"][name] = measure(name, args.sources, case, args.work, args)
        (args.work / "progress.json").write_text(json.dumps(report, allow_nan=False))
    args.report.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
