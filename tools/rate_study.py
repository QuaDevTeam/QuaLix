#!/usr/bin/env python3
"""Measure complete-file targets, source-relative quality and process costs on frozen packed inputs."""

import argparse
import json
import os
import platform
import statistics
import struct
import subprocess
import tempfile
from pathlib import Path

from studies.common import FF, GOP, QLX, digest, run, timed_decode, timed_encode
from studies.quality import keyframes, quality_summary

CASES = (
    "opening",
    "sintel",
    "alpha-ui",
    "ramp-pq10",
    "ramp-hlg10",
    "still",
    "overlay",
    "pan",
    "cuts",
)


def packets(clip, count):
    with clip.open("rb") as f:
        assert f.read(4) == b"QLX\x08"
        f.seek(7)
        adaptive = f.read(1) == b"\xff"
        f.seek(32)
        sizes, used = [], []
        for _ in range(count):
            size = struct.unpack("<I", f.read(4))[0] & 0x7FFFFFFF
            sizes.append(4 + size)
            if adaptive:
                length = struct.unpack("<I", f.read(4))[0]
                assert length <= size - 4
                used.append(length)
                f.seek(size - 4, 1)
            else:
                used.append(size)
                f.seek(size, 1)
        assert clip.stat().st_size - f.tell() == 8 * ((count + GOP - 1) // GOP)
    return sizes, used


def peer(raw, clip, w, h, fps, family, bps):
    raw, clip = raw.resolve(), clip.resolve()
    source = FF + [
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        f"{w}x{h}",
        "-framerate",
        fps,
        "-i",
        raw,
        "-an",
    ]
    stages = []
    restore = []
    if family in ("H.264 RGB HRD CBR", "H.264 RGB CBR 1s", "H.264 420 CBR 1s"):
        yuv = family == "H.264 420 CBR 1s"
        convert = (
            [
                "-vf",
                "scale=in_range=pc:out_range=tv:out_color_matrix=bt709:flags=accurate_rnd+full_chroma_int",
            ]
            if yuv
            else ["-bf", 0]
        )
        if yuv:
            restore = [
                "-vf",
                "scale=in_range=tv:out_range=pc:in_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=rgba",
            ]
        enc = source + [
            "-c:v",
            "libx264" if yuv else "libx264rgb",
            "-pix_fmt",
            "yuv420p" if yuv else "rgb24",
            "-preset",
            "medium",
            *convert,
            "-g",
            GOP,
            "-force_key_frames",
            f"expr:gte(n,n_forced*{GOP})",
            "-threads:v",
            1,
            "-x264-params",
            "scenecut=0:nal-hrd=cbr:vbv-init=1:force-cfr=1",
            "-b:v",
            bps,
            "-minrate",
            bps,
            "-maxrate",
            bps,
            "-bufsize",
            bps // fps if family == "H.264 RGB HRD CBR" else bps,
            "-color_range",
            "tv" if yuv else "pc",
            "-colorspace",
            "bt709" if yuv else "rgb",
            "-color_trc",
            "iec61966-2-1",
            "-color_primaries",
            "bt709",
            clip,
        ]
        cost, _ = timed_encode(enc, cwd=clip.parent)
        stages.append(cost)
    elif family in ("AV1 RGB", "AV1 lossless"):
        planes = clip.with_suffix(".gbr")
        preparation, _ = timed_encode(
            source + ["-pix_fmt", "gbrp", "-threads:v", 1, "-f", "rawvideo", planes],
            cwd=clip.parent,
        )
        stages.append(preparation)
        rate_options = (
            ["--passes=1", "--end-usage=q", "--cq-level=0", "--lossless=1"]
            if family == "AV1 lossless"
            else [
                "--passes=2",
                f"--fpf={clip.with_suffix('.stats')}",
                "--end-usage=vbr",
                f"--target-bitrate={bps // 1000}",
            ]
        )
        enc = [
            "aomenc",
            "--codec=av1",
            "--i444",
            "--profile=1",
            f"--width={w}",
            f"--height={h}",
            f"--fps={fps}/1",
            "--bit-depth=8",
            "--input-bit-depth=8",
            "--color-primaries=bt709",
            "--transfer-characteristics=srgb",
            "--matrix-coefficients=identity",
            *rate_options,
            f"--kf-min-dist={GOP}",
            f"--kf-max-dist={GOP}",
            "--lag-in-frames=0",
            "--threads=1",
            "--cpu-used=6",
            "--ivf",
            "--quiet",
            "-o",
            clip,
            planes,
        ]
        cost, _ = timed_encode(enc, cwd=clip.parent)
        stages.append(cost)
    else:
        codecs = {
            "H.264 RGB": [
                "-c:v",
                "libx264rgb",
                "-pix_fmt",
                "rgb24",
                "-preset",
                "medium",
                "-bf",
                0,
                "-x264-params",
                "scenecut=0",
            ],
            "HEVC RGB": ["-c:v", "libx265", "-pix_fmt", "gbrp", "-preset", "medium"],
            "VP9 RGB": [
                "-c:v",
                "libvpx-vp9",
                "-pix_fmt",
                "gbrp",
                "-deadline",
                "good",
                "-cpu-used",
                3,
                "-lag-in-frames",
                0,
                "-auto-alt-ref",
                0,
            ],
        }
        enc = source + [
            *codecs[family],
            "-g",
            GOP,
            "-force_key_frames",
            f"expr:gte(n,n_forced*{GOP})",
            "-colorspace",
            "rgb",
            "-color_range",
            "pc",
            "-color_trc",
            "iec61966-2-1",
            "-color_primaries",
            "bt709",
            "-threads:v",
            1,
            "-b:v",
            bps,
        ]
        for phase in (1, 2):
            if family == "HEVC RGB":
                opts = [
                    "-x265-params",
                    f"log-level=error:pools=none:frame-threads=1:bframes=0:open-gop=0:scenecut=0:keyint={GOP}:pass={phase}:stats={clip.with_suffix('.stats')}",
                ]
            else:
                opts = ["-passlogfile", clip.with_suffix(".pass"), "-pass", phase]
            cost, _ = timed_encode(
                enc + opts + (["-f", "null", "-"] if phase == 1 else [clip]),
                cwd=clip.parent,
            )
            stages.append(cost)
    dec = FF + [
        "-hwaccel",
        "none",
        "-threads:v",
        1,
        "-i",
        clip,
        "-an",
        *restore,
        "-pix_fmt",
        "rgba",
        "-threads:v",
        1,
        "-f",
        "rawvideo",
        "-",
    ]
    return {
        "cpu_s": sum(v["cpu_s"] for v in stages),
        "wall_s": sum(v["wall_s"] for v in stages),
        "peak_rss_bytes": max(v["peak_rss_bytes"] for v in stages),
        "stages": stages,
    }, dec


def measure(name, mode, bps, raw, work, dims, profile="compact"):
    w, h, fps, color = dims
    count = raw.stat().st_size // (4 * w * h)
    qlx = mode in ("vbr", "cbr", "lossless")
    clip = work / (
        "clip.qlx" if qlx else ("clip.ivf" if mode == "AV1 RGB" else "clip.mkv")
    )
    extra = {}
    if qlx:
        cmd = [
            QLX,
            "encode-raw",
            raw,
            clip,
            w,
            h,
            fps,
            color,
            "--key-interval",
            GOP,
            "--profile",
            profile,
        ]
        enc, stdout = timed_encode(
            cmd + ([] if mode == "lossless" else ["--" + mode, bps])
        )
        dec = [QLX, "decode", clip, "-"]
        sizes, used = packets(clip, count)
        extra.update(packet_bytes=sizes, picture_bytes_per_frame=used)
        if stdout:
            control = json.loads(stdout)
            assert control["bytes"] == clip.stat().st_size and control[
                "picture_bytes"
            ] == sum(used)
            assert (min(sizes), max(sizes)) == (
                control["min_packet_bytes"],
                control["max_packet_bytes"],
            )
            target = bps * count // (8 * fps)
            if mode == "cbr":
                assert max(sizes) - min(sizes) <= 1 and clip.stat().st_size == target
            else:
                assert control["padding_bytes"] == 0 and clip.stat().st_size <= target
            extra["control"] = control
        extra["core"] = json.loads(
            run([QLX, "bench", clip, 5], capture_output=True).stdout
        )
    else:
        enc, dec = peer(raw, clip, w, h, fps, mode, bps)
        extra["keyframes"] = keyframes(clip, count, fps)
        if mode == "H.264 RGB HRD CBR":
            sizes = json.loads(
                run(
                    [
                        "ffprobe",
                        "-v",
                        "error",
                        "-show_entries",
                        "packet=size",
                        "-of",
                        "json",
                        clip,
                    ],
                    capture_output=True,
                ).stdout
            )
            extra["hrd_packet_bytes"] = [int(row["size"]) for row in sizes["packets"]]
    costs = [timed_decode(dec, w * h * 4, count) for _ in range(3)]
    recon = work / "decoded.raw"
    with recon.open("xb") as out:
        run(dec, stdout=out)
    quality = quality_summary(raw, recon, dims)
    if qlx:
        assert quality["peak_alpha_codes"] == 0
        if mode == "lossless":
            assert quality["exact"] and digest(recon) == digest(raw)
    size = clip.stat().st_size
    return dict(
        case=name,
        mode=mode,
        profile=profile if qlx else None,
        target_bps=bps,
        actual_bps=size * 8 * fps / count,
        bytes=size,
        compression_ratio=raw.stat().st_size / size,
        frames=count,
        sha256=digest(clip),
        decoded_sha256=digest(recon),
        quality=quality,
        encode=enc,
        decode_trials=costs,
        encode_cpu_ms_frame=1000 * enc["cpu_s"] / count,
        decode_cpu_ms_frame=1000 * statistics.median(c["cpu_s"] for c in costs) / count,
        **extra,
    )


def measure_matched_peer(name, family, target, raw, work, dims):
    """Tune the requested payload rate against the measured complete-file rate."""
    requested = target
    best = None
    trials = []
    for trial in range(4):
        attempt = work / f"trial-{trial}"
        attempt.mkdir()
        result = measure(name, family, requested, raw, attempt, dims, profile=None)
        actual = result["actual_bps"]
        trials.append({"encoder_target_bps": requested, "actual_bps": actual})
        if best is None or abs(actual - target) < abs(best["actual_bps"] - target):
            best = result
            retained = attempt
        if abs(actual - target) <= 0.015 * target:
            break
        requested = max(1000, round(requested * target / actual / 1000) * 1000)
        if any(row["encoder_target_bps"] == requested for row in trials):
            break
    best.update(comparison_target_bps=target, rate_search=trials)
    return best, retained


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "sources", type=Path, help="activity study directory containing CASE/source.raw"
    )
    p.add_argument("output", type=Path)
    p.add_argument("--native-opening", type=Path)
    p.add_argument(
        "--holdout-sintel",
        type=Path,
        help="640x360 72-frame packed independent excerpt",
    )
    p.add_argument(
        "--matched-peers",
        action="store_true",
        help="search peer encoder rates to within 1.5%% of the complete-file target",
    )
    p.add_argument(
        "--skip-peers",
        action="store_true",
        help="rerun only the QuaLix rate-control points",
    )
    p.add_argument(
        "--hrd-cbr",
        action="store_true",
        help="include a one-pass RGB H.264 CBR comparison with a one-frame VBV",
    )
    p.add_argument("--cases", nargs="*", choices=CASES, default=CASES)
    args = p.parse_args()
    if not (args.cases or args.native_opening or args.holdout_sintel):
        p.error("select at least one source clip")
    cli_hash = digest(Path(QLX))
    report = {
        "qlx_cli_sha256": cli_hash,
        "host": platform.platform(),
        "cpu": subprocess.getoutput("sysctl -n machdep.cpu.brand_string")
        if platform.system() == "Darwin"
        else platform.machine(),
        "ffmpeg": run(["ffmpeg", "-version"], capture_output=True)
        .stdout.decode()
        .splitlines()[0],
        "fps": 24,
        "gop": GOP,
        "inputs": {},
        "results": [],
    }
    directory = args.output.parent
    directory.mkdir(parents=True, exist_ok=True)
    for name in [
        *args.cases,
        *(["opening-native"] if args.native_opening else []),
        *(["sintel-holdout"] if args.holdout_sintel else []),
    ]:
        hdr = name.startswith("ramp-")
        if name == "opening-native":
            raw, w, h = args.native_opening, 960, 540
        elif name == "sintel-holdout":
            raw, w, h = args.holdout_sintel, 640, 360
        else:
            raw = args.sources / name / "source.raw"
            w, h = (256, 144) if hdr else (384, 216)
        dims = w, h, 24, name[5:] if hdr else "srgb8"
        rates = (
            (2_000_000, 6_000_000)
            if name == "opening-native"
            else ((800_000, 2_000_000) if hdr else (512_000, 2_000_000))
        )
        report["inputs"][name] = {
            "sha256": digest(raw),
            "width": w,
            "height": h,
            "color": dims[-1],
        }
        cases = [("lossless", None, "compact")]
        for rate in rates:
            cases.extend((mode, rate, "compact") for mode in ("vbr", "cbr"))
            if not args.skip_peers and name in (
                "opening",
                "sintel",
                "opening-native",
                "sintel-holdout",
            ):
                cases.extend(
                    (mode, rate, None)
                    for mode in ("H.264 RGB", "VP9 RGB", "HEVC RGB", "AV1 RGB")
                )
                if args.hrd_cbr:
                    cases.append(("H.264 RGB HRD CBR", rate, None))
        if name in ("opening", "opening-native"):
            cases.extend((mode, rates[-1], "playback") for mode in ("vbr", "cbr"))
        for mode, rate, profile in cases:
            with tempfile.TemporaryDirectory(dir=directory) as tmp:
                print(f"{name} {mode} {rate} {profile or ''}", flush=True)
                if (
                    args.matched_peers
                    and profile is None
                    and mode != "H.264 RGB HRD CBR"
                ):
                    result, _ = measure_matched_peer(
                        name, mode, rate, raw, Path(tmp), dims
                    )
                else:
                    result = measure(name, mode, rate, raw, Path(tmp), dims, profile)
            report["results"].append(result)
            tmp_report = args.output.with_suffix(".partial")
            tmp_report.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
            os.replace(tmp_report, args.output)


if __name__ == "__main__":
    main()
