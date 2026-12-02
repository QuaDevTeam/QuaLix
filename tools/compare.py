#!/usr/bin/env python3
"""Compare black-box command-line codecs on identical SDR or HDR sources (POSIX)."""


import argparse
import json
import platform
import re
import statistics
import sys
import tempfile
import time
from pathlib import Path

from studies.common import FF, GOP, QLX, ROOT, digest, run, timed_decode
from studies.game_assets import make_source


def measure_case(name, folder, args):
    w, h, fps, raw, origin = make_source(name, folder / "source.rgba", args)
    frame_bytes = w * h * 4
    raw_size = raw.stat().st_size
    count, remainder = divmod(raw_size, frame_bytes)
    if not count or remainder:
        raise ValueError("invalid raw length for source dimensions")
    hdr = args.color != "srgb8"
    interchange = "gbrap10le" if hdr else "rgba"
    peer_source = raw
    if hdr:
        peer_source = folder / "source.planar"
        run([QLX, "unpack10", raw, peer_source, w, h, interchange])
    feed = FF + ["-f", "rawvideo", "-pixel_format", interchange, "-video_size", f"{w}x{h}",
                 "-framerate", fps, "-i", peer_source, "-an"]
    source_hash = digest(raw)
    result = {"source": origin, "packed_sha256": source_hash, "width": w, "height": h,
              "fps": fps, "frames": count, "raw_bytes": raw_size, "codecs": {}}
    modes = ["QLX-q0", "FFV1", "QLX-q2"]
    # RGB H.264 has no alpha channel. Only compare it on proven opaque sources.
    with raw.open("rb") as f:
        opaque = not hdr and all(chunk[3::4].count(255) == len(chunk) // 4
                     for chunk in iter(lambda: f.read(1024 * 1024), b""))
    if opaque:
        modes += ["x264rgb-lossless", "x264rgb-crf18"]
    peers = {}
    for adapter in args.adapters:
        if args.color not in adapter["colors"] or (not adapter["alpha"] and not opaque):
            continue
        peer_name = adapter["name"]
        if peer_name in modes:
            raise ValueError(f"duplicate codec name: {peer_name}")
        modes.append(peer_name)
        peers[peer_name] = adapter
    for mode in modes:
        qlx = mode in ("QLX-q0", "QLX-q2")
        packed = folder / (mode + (".qlx" if qlx else ".mkv"))
        lossless = mode in ["QLX-q0", "FFV1", "x264rgb-lossless"]
        if mode in peers:
            adapter = peers[mode]
            packed = folder / (mode + ".encoded")
            fields = {"raw": peer_source, "encoded": packed, "width": w, "height": h, "frames": count,
                      "fps": fps, "key_interval": GOP, "color": args.color, "pixel_format": interchange}
            enc = [arg.format_map(fields) for arg in adapter["encode"]]
            dec = [arg.format_map(fields) for arg in adapter["decode"]]
            lossless = adapter["lossless"]
        elif qlx:
            enc = [QLX, "encode-raw", raw, packed, w, h, fps, args.color, GOP, mode[-1]]
            dec = [QLX, "decode", packed, "-"] + ([interchange] if hdr else [])
        else:
            if mode == "FFV1":
                opts = ["-c:v", "ffv1", "-level", "3", "-g", GOP, "-pix_fmt", interchange if hdr else "bgra"]
                if hdr:
                    opts += ["-color_primaries", "bt2020", "-color_trc",
                             "smpte2084" if args.color == "pq10" else "arib-std-b67",
                             "-colorspace", "rgb", "-color_range", "pc"]
            else:
                crf = 0 if mode.endswith("lossless") else 18
                opts = ["-c:v", "libx264rgb", "-crf", crf, "-preset", "medium", "-pix_fmt", "rgb24",
                        "-g", GOP, "-bf", "0", "-x264-params", f"keyint={GOP}:min-keyint={GOP}:scenecut=0"]
            enc = feed + opts + ["-threads:v", "1", packed]
            dec = FF + ["-hwaccel", "none", "-threads:v", "1", "-i", packed,
                        "-an", "-pix_fmt", interchange, "-threads:v", "1", "-f", "rawvideo", "-"]
        t = time.perf_counter()
        run(enc)
        encode_s = time.perf_counter() - t
        reconstructed = folder / "reconstructed.rgba"
        with reconstructed.open("wb") as f:
            run(dec, stdout=f)
        if hdr:
            if lossless and digest(reconstructed) != digest(peer_source):
                raise ValueError(f"{mode} failed exact 10-bit planar delivery")
            planar = reconstructed.rename(folder / "decoded.planar")
            run([QLX, "pack10", planar, reconstructed, w, h, interchange])
            planar.unlink()
        quality = json.loads(run([QLX, "quality", raw, reconstructed, args.color], capture_output=True).stdout)
        if lossless and digest(reconstructed) != source_hash:
            raise ValueError(f"{mode} failed lossless roundtrip")
        if args.playback_quality:
            from playback.sequence import assess
            quality["playback"] = assess(raw, reconstructed, w, h, args.color, fps)
        reconstructed.unlink()
        trials = [timed_decode(dec, frame_bytes * (2 if hdr else 1), count) for _ in range(args.runs)]
        size = packed.stat().st_size
        data = {"bytes": size, "bpp": 8 * size / (w*h*count), "ratio": raw_size/size,
                "encode_s": encode_s, "quality": quality, "trials": trials,
                "median_cpu_pct": statistics.median(t["cpu_pct_one_core"] for t in trials),
                "median_peak_rss_bytes": statistics.median(t["peak_rss_bytes"] for t in trials)}
        if qlx:
            data["core"] = json.loads(run([QLX, "bench", packed, args.runs], capture_output=True).stdout)
        result["codecs"][mode] = data
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--engine", type=Path, default=ROOT.parent / "QuaEngine")
    p.add_argument("--case", choices=["ui", "pan", "particles", "cuts", "painted-pan", "engine-motion"], action="append")
    p.add_argument("--color", choices=["srgb8", "pq10", "hlg10"], default="srgb8")
    p.add_argument("--input", type=Path, help="own tightly packed raw clip in selected color profile")
    p.add_argument("--width", type=int)
    p.add_argument("--height", type=int)
    p.add_argument("--fps", default="24")
    p.add_argument("--runs", type=int, default=5)
    p.add_argument("--playback-quality", action="store_true",
                   help="score reconstructed frames on black/white mattes with NumPy and SciPy")
    p.add_argument("--adapter", type=Path, action="append", default=[],
                   help="trusted black-box codec descriptor, see docs/content/docs/benchmarks.md")
    p.add_argument("--report", type=Path, required=True)
    args = p.parse_args()
    if args.playback_quality:
        try:
            import playback.sequence  # noqa: F401
        except ImportError as err:
            p.error(f"--playback-quality needs NumPy and SciPy: {err}")
    args.adapters = [json.loads(path.read_text()) for path in args.adapter]
    for peer in args.adapters:
        if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", peer["name"]):
            p.error("invalid adapter name")
        if not all(isinstance(peer[k], bool) for k in ["lossless", "alpha"]):
            p.error("adapter lossless and alpha must be booleans")
        for k in ["encode", "decode", "colors"]:
            if not isinstance(peer[k], list) or not peer[k] or not all(isinstance(v, str) for v in peer[k]):
                p.error(f"expected a nonempty array of strings for adapter {k}")
    if args.runs < 1 or (args.input and (not args.width or not args.height)):
        p.error("positive runs and explicit input dimensions are required")
    defaults = ["ui", "painted-pan", "engine-motion", "particles", "cuts"] if args.color == "srgb8" else ["ui", "pan", "particles", "cuts"]
    cases = args.case or ([] if args.input else defaults)
    if args.color != "srgb8" and set(cases) & {"painted-pan", "engine-motion"}:
        p.error("the two QuaEngine source assets are SDR")
    if args.input:
        cases = [*cases, "input"]
    report = {"suite": "QuaLix game video", "platform": platform.platform(), "color": args.color,
              "timed_output": "rgba" if args.color == "srgb8" else "gbrap10le",
              "cpu": platform.processor(), "key_interval": GOP, "runs": args.runs,
              "ffmpeg": run(["ffmpeg", "-version"], capture_output=True, text=True).stdout.splitlines()[0],
              "rustc": run(["rustc", "-V"], capture_output=True, text=True).stdout.strip(), "cases": {}}
    if sys.platform == "darwin":
        report["cpu"] = run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True).stdout.strip()
    if args.adapters:
        report["adapters"] = args.adapters
    for case in cases:
        print(f"Measuring {case}", file=sys.stderr, flush=True)
        with tempfile.TemporaryDirectory(prefix="qualix-bench-") as folder:
            report["cases"][case] = measure_case(case, Path(folder), args)
    args.report.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
