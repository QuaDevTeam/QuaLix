import hashlib
import json
import os
import subprocess
import sys
import time
from fractions import Fraction

from playback.sequence import assess
from playback.vmaf import vmaf_1080p

from studies.common import FF, GOP, QLX, ROOT, digest, run


def encode_qlx(raw, clip, w, h, fps, color, q, profile):
    clip.unlink(missing_ok=True)
    cmd = [QLX, "encode-raw", raw, clip, w, h, fps, color, GOP, q, profile]
    start = time.perf_counter()
    run(cmd)
    return time.perf_counter() - start


def decoded_hash(clip):
    with subprocess.Popen([QLX, "decode", clip, "-"], stdout=subprocess.PIPE) as p:
        sha = hashlib.file_digest(p.stdout, "sha256").hexdigest()
        if p.wait():
            raise ValueError("QLX decode failed")
    return sha


def metal_scores(player, clip, raw, tmp, dims, visible):
    w, h, fps, color = dims
    capture = tmp / "metal.rgba16f"
    capture.unlink(missing_ok=True)
    run([player, "--capture-linear", clip, capture])
    out = {
        "rgba16f_sha256": digest(capture),
        "shader_output": assess(raw, capture, w, h, color, fps, capture=True),
    }
    if visible:
        measured = run(
            [sys.executable, ROOT / "tools/measure-player.py", player, clip, "1", "--fullscreen"],
            env={**os.environ, "QLX_TRACE_PRESENTATION": "1"},
            capture_output=True,
        )
        metadata = json.loads(measured.stdout)
        trace = metadata["presentation_trace"]
        if (
            trace["encoded_sha256"] != digest(clip)
            or len(trace["events"]) != metadata["present_callbacks"]
        ):
            raise ValueError("presentation trace clip or callback count mismatch")
        out["player"] = metadata
        out["clock_aligned_shader_output"] = (
            assess(raw, capture, w, h, color, fps, trace, capture=True) if trace["events"] else None
        )
    return out


def held_frame_control(raw, decoded, dims, count):
    w, h, fps, color = dims
    rate = Fraction(fps)
    trace = {
        "kind": "presentation",
        "width": w,
        "height": h,
        "fps_num": rate.numerator,
        "fps_den": rate.denominator,
        "color": 1,
        "clip_frames": count,
        "timeline_frames": count,
        "events": [[float(i / rate), i] for i in range(count) if i == 0 or i % 12],
    }
    return assess(raw, decoded, w, h, color, rate, trace)


def dominated_levels(case):
    # Size and signal quality only. List all measured dominators without fitting a curve.
    def costs(quality):
        result = [quality["rgb_peak_error"], quality["alpha_peak_error"]]
        for v in quality["views"].values():
            result.extend([-v["ssim_frame_p05"], v["temporal_error_rms"]])
            if "delta_e_itp_worst_frame_p95" in v:
                result.append(v["delta_e_itp_worst_frame_p95"])
        return result

    points = {
        q: [d["profiles"]["compact"]["bytes"], *costs(d["quality"])] for q, d in case["qlx"].items()
    }
    return {
        q: [
            other
            for other, v in points.items()
            if other != q and v != p and all(a <= b for a, b in zip(v, p))
        ]
        for q, p in points.items()
    }


def qlx_pair(raw, tmp, dims, q, original):
    w, h, fps, color = dims
    profiles = {p: {"encode_s": []} for p in ("fast", "compact")}
    for repeat in range(3 if q == 0 else 1):
        for p in ("fast", "compact") if repeat % 2 == 0 else ("compact", "fast"):
            clip = tmp / (p + ".qlx")
            profiles[p]["encode_s"].append(encode_qlx(raw, clip, *dims, q, p))
    for p, row in profiles.items():
        clip = tmp / (p + ".qlx")
        row.update(bytes=clip.stat().st_size, encoded_sha256=digest(clip))
        if q == 0:
            row["core"] = json.loads(run([QLX, "bench", clip, 5], capture_output=True).stdout)
    fast_sha = decoded_hash(tmp / "fast.qlx")
    decoded = tmp / "decoded.raw"
    decoded.unlink(missing_ok=True)
    run([QLX, "decode", tmp / "compact.qlx", decoded])
    if fast_sha != digest(decoded) or (q == 0 and fast_sha != original):
        raise ValueError("QLX profiles differ in reconstructed samples")
    quality = assess(raw, decoded, w, h, color, Fraction(fps))
    if quality["alpha_peak_error"] or quality["rgb_peak_error"] > (2 ** (q - 1) if q else 0):
        raise ValueError("bounded reconstruction error exceeded")
    row = {"profiles": profiles, "decoded_sha256": fast_sha, "quality": quality}
    return row


def peer(raw, tmp, w, h, fps, crf, use_vmaf):
    clip, decoded = tmp / "peer.mkv", tmp / "peer.raw"
    run(
        FF
        + [
            "-y",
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
            "-an",
            "-c:v",
            "libx264rgb",
            "-crf",
            crf,
            "-preset",
            "medium",
            "-pix_fmt",
            "rgb24",
            "-g",
            GOP,
            "-bf",
            "0",
            "-x264-params",
            f"keyint={GOP}:min-keyint={GOP}:scenecut=0",
            "-threads:v",
            "1",
            clip,
        ]
    )
    run(
        FF
        + [
            "-y",
            "-hwaccel",
            "none",
            "-threads:v",
            "1",
            "-i",
            clip,
            "-an",
            "-pix_fmt",
            "rgba",
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
            decoded,
        ]
    )
    quality = assess(raw, decoded, w, h, "srgb8", Fraction(fps))
    if use_vmaf:
        quality["vmaf_1080p"] = vmaf_1080p(raw, decoded, w, h, fps)
    if crf == 0 and not quality["bit_exact_on_scored_slots"]:
        raise ValueError("peer lossless failed")
    return {"bytes": clip.stat().st_size, "decoded_sha256": digest(decoded), "quality": quality}
