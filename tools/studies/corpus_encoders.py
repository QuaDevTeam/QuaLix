"""Black-box encoding and full-reference measurements for the opaque SDR corpus."""

import json
import math
import re

import numpy as np
from rate_study import packets, peer

from studies.common import FF, GOP, QLX, digest, run, timed_encode
from studies.quality import keyframes

RGB = ("H.264 RGB", "HEVC RGB", "VP9 RGB", "AV1 RGB")
DELIVERY = ("H.264 420", "HEVC 420", "VP9 420", "AV1 420")
EXACT = (
    "QLX lossless",
    "FFV1",
    "H.264 lossless",
    "HEVC lossless",
    "VP9 lossless",
    "AV1 lossless",
)
QLX_MODES = ("QLX VBR", "QLX CBR")
HRD = "H.264 RGB HRD CBR"
CBR_PEERS = (HRD, "H.264 RGB CBR 1s", "H.264 420 CBR 1s")
# Complete-file targets normalized per displayed RGB pixel and frame.
BITS_PER_PIXEL = (0.09, 0.18, 0.36, 0.72, 1.44, 0.0025, 0.005, 0.01, 0.02, 0.04)


def raw_input(path, width, height, fps):
    return [
        "-threads:v",
        1,
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        f"{width}x{height}",
        "-framerate",
        fps,
        "-i",
        path,
    ]


def ffmpeg_codec(raw, clip, width, height, fps, family, level):
    x265 = (
        f"log-level=error:pools=none:frame-threads=1:scenecut=0:open-gop=0:keyint={GOP}"
    )
    if family in EXACT:
        pixels, opts = {
            "FFV1": ("bgra", ["-c:v", "ffv1", "-level", 3]),
            "H.264 lossless": (
                "rgb24",
                [
                    "-c:v",
                    "libx264rgb",
                    "-preset",
                    "medium",
                    "-crf",
                    0,
                    "-bf",
                    0,
                    "-x264-params",
                    "scenecut=0",
                ],
            ),
            "HEVC lossless": (
                "gbrp",
                [
                    "-c:v",
                    "libx265",
                    "-preset",
                    "medium",
                    "-x265-params",
                    x265 + ":bframes=0:lossless=1",
                ],
            ),
            "VP9 lossless": (
                "gbrp",
                [
                    "-c:v",
                    "libvpx-vp9",
                    "-lossless",
                    1,
                    "-b:v",
                    0,
                    "-deadline",
                    "good",
                    "-cpu-used",
                    3,
                    "-lag-in-frames",
                    0,
                    "-auto-alt-ref",
                    0,
                ],
            ),
        }[family]
        forward = ["-pix_fmt", pixels, "-color_range", "pc", "-colorspace", "rgb"]
        restore = []
    else:
        # Closed 24-frame GOP. These distribution configurations allow reordered prediction.
        specs = {
            "H.264 420": (
                "yuv420p",
                (40, 34, 28, 22, 16, 51, 49, 47, 45, 43),
                [
                    "-c:v",
                    "libx264",
                    "-preset",
                    "medium",
                    "-x264-params",
                    "scenecut=0:open-gop=0",
                ],
            ),
            "HEVC 420": (
                "yuv420p10le",
                (42, 35, 28, 21, 14, 51, 49, 47, 45, 43),
                ["-c:v", "libx265", "-preset", "medium", "-x265-params", x265],
            ),
            "VP9 420": (
                "yuv420p",
                (52, 43, 34, 25, 16, 63, 61, 59, 57, 55),
                ["-c:v", "libvpx-vp9", "-deadline", "good", "-cpu-used", 3, "-b:v", 0],
            ),
            "AV1 420": (
                "yuv420p10le",
                (52, 43, 34, 25, 16, 63, 61, 59, 57, 55),
                ["-c:v", "libsvtav1", "-preset", 6, "-svtav1-params", "lp=1"],
            ),
        }
        pixels, crfs, opts = specs[family]
        opts = opts + ["-crf", crfs[level]]
        forward = [
            "-vf",
            (
                "scale=in_range=pc:out_range=tv:out_color_matrix=bt709:"
                f"flags=accurate_rnd+full_chroma_int,format={pixels}"
            ),
            "-colorspace",
            "bt709",
            "-color_range",
            "tv",
        ]
        restore = [
            "-vf",
            (
                "scale=in_range=tv:out_range=pc:in_color_matrix=bt709:"
                "flags=accurate_rnd+full_chroma_int,format=rgba"
            ),
        ]
    enc, _ = timed_encode(
        FF
        + [
            "-y",
            *raw_input(raw, width, height, fps),
            "-an",
            *forward,
            *opts,
            "-g",
            GOP,
            "-force_key_frames",
            f"expr:gte(n,n_forced*{GOP})",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "iec61966-2-1",
            "-threads:v",
            1,
            clip,
        ]
    )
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
    return enc, dec


def rgb_metrics(raw, decoded, width, height, frames, fps, work):
    if (
        decoded.stat().st_size != width * height * 4 * frames
        or raw.stat().st_size != decoded.stat().st_size
    ):
        raise ValueError("decoded frame count or dimensions changed")
    data = np.memmap(decoded, dtype=np.uint8, mode="r").reshape(-1, 4)
    if np.min(data[:, 3]) != 255:
        raise ValueError("decoder changed alpha on an opaque source")
    graph = (
        "[0:v]format=gbrp[d];[1:v]format=gbrp,split[r1][r2];"
        "[d][r1]psnr=shortest=1:repeatlast=0[p];[p][r2]ssim=stats_file=ssim.txt:shortest=1:repeatlast=0"
    )
    args = FF + [
        "-loglevel",
        "info",
        "-nostats",
        *raw_input(decoded, width, height, fps),
        *raw_input(raw, width, height, fps),
        "-filter_complex_threads",
        1,
        "-filter_complex",
        graph,
        "-f",
        "null",
        "-",
    ]
    log = run(args, cwd=work, capture_output=True).stderr.decode()
    psnr = float(re.search(r"PSNR .*? average:([\d.]+|inf)", log)[1])
    by_frame = [
        float(v) for v in re.findall(r"\bAll:([\d.]+)", (work / "ssim.txt").read_text())
    ]
    if len(by_frame) != frames:
        raise ValueError(f"incomplete SSIM coverage: {len(by_frame)}")
    return {
        "psnr_db": psnr if math.isfinite(psnr) else None,
        "ssim": sum(by_frame) / frames,
        "min_ssim": min(by_frame),
        "min_ssim_frame": by_frame.index(min(by_frame)),
    }


def measure(work, raw, info, family, level):
    width, height = info["width"], info["height"]
    frames, fps = info["frames"], info["fps"]
    bps = (
        round(BITS_PER_PIXEL[level] * width * height * fps)
        if family not in EXACT
        else None
    )
    qlx = family.startswith("QLX ")
    clip = work / (
        "clip.qlx"
        if qlx
        else ("clip.ivf" if family in ("AV1 RGB", "AV1 lossless") else "clip.mkv")
    )
    extra = {}
    if qlx:
        key = family.split()[1].lower()
        opts = [] if key == "lossless" else [f"--{key}", bps]
        enc, output = timed_encode(
            [
                QLX,
                "encode-raw",
                raw,
                clip,
                width,
                height,
                fps,
                "srgb8",
                "--key-interval",
                GOP,
                "--profile",
                "compact",
                *opts,
            ]
        )
        if opts:
            control = json.loads(output)
            sizes, _ = packets(clip, frames)
            budget = bps * frames // (fps * 8)
            if key == "cbr":
                if max(sizes) - min(sizes) > 1 or clip.stat().st_size != budget:
                    raise ValueError("CBR budget or frame pacing failed")
            elif clip.stat().st_size > budget or control["padding_bytes"]:
                raise ValueError("VBR budget failed")
            extra.update(
                target_bps=bps,
                padding_bytes=control["padding_bytes"],
                min_packet_bytes=min(sizes),
                max_packet_bytes=max(sizes),
            )
        dec = [QLX, "decode", clip, "-"]
    elif family in RGB or family in CBR_PEERS or family == "AV1 lossless":
        enc, dec = peer(raw, clip, width, height, fps, family, bps)
        if bps is not None:
            extra["target_bps"] = bps
    else:
        enc, dec = ffmpeg_codec(raw, clip, width, height, fps, family, level)
    if not qlx:
        extra["keyframes"] = keyframes(clip, frames, fps)
    else:
        with clip.open("rb") as f:
            if f.read(4) != b"QLX\x08":
                raise ValueError("the study requires a QLX bitstream with the standard signature")
    decoded = work / "decoded.rgba"
    # Time the same decode process that produces the bytes subsequently scored.
    if qlx:
        command = [*dec[:-1], decoded]
    else:
        command = [*dec[:-1], "-y", decoded]
    dec_cost, _ = timed_encode(command)
    h = digest(decoded)
    exact = h == info["sha256"]
    if family in EXACT and not exact:
        raise ValueError(f"{family} failed exact round-trip on {info['name']}")
    if exact:
        qual = {"psnr_db": None, "ssim": 1.0, "min_ssim": 1.0, "min_ssim_frame": 0}
    else:
        qual = rgb_metrics(raw, decoded, width, height, frames, fps, work)
        if qual["psnr_db"] is None:
            raise ValueError("infinite RGB PSNR despite different opaque RGBA bytes")
    size = clip.stat().st_size
    decoded.unlink()
    # Pass files are single-use; keep only the playable artifact and measurements.
    for file in work.glob("clip.*"):
        if file != clip:
            file.unlink()
    return dict(
        source=info["name"],
        input_sha256=info["sha256"],
        family=family,
        level=level,
        width=width,
        height=height,
        frames=frames,
        bytes=size,
        actual_bps=size * 8 * fps / frames,
        compression=raw.stat().st_size / size,
        stream_sha256=digest(clip),
        decoded_sha256=h,
        exact=exact,
        encode_cpu_ms=enc["cpu_s"] * 1000 / frames,
        encode_peak_mib=enc["peak_rss_bytes"] / 2**20,
        decode_cpu_ms=dec_cost["cpu_s"] * 1000 / frames,
        decode_peak_mib=dec_cost["peak_rss_bytes"] / 2**20,
        **qual,
        **extra,
    )
