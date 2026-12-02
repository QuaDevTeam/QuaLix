import json

from playback.sequence import assess

from studies.common import GOP, run

# Applied to all decoded pictures on both black and white. These are operational study limits.
LIMITS = {
    "min_frame_ssim": 0.99,
    "max_frame_p95_delta_e00": 2.0,
    "max_frame_p95_delta_eitp": 1.0,
    "max_transition_rms": 0.01,
    "max_alpha_error": 0,
}


def keyframes(clip, count, fps):
    fields = "frame=key_frame,best_effort_timestamp_time"
    data = json.loads(
        run(
            [
                "ffprobe",
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_frames",
                "-show_entries",
                fields,
                "-of",
                "json",
                clip,
            ],
            capture_output=True,
        ).stdout
    )["frames"]
    if len(data) != count or any(
        abs(float(f["best_effort_timestamp_time"]) - i / int(fps)) > 0.0011 for i, f in enumerate(data)
    ):
        raise ValueError(f"changed frame count or presentation timestamps: {clip.name}")
    packets = json.loads(
        run(
            [
                "ffprobe",
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_packets",
                "-show_entries",
                "packet=pts_time,flags",
                "-of",
                "json",
                clip,
            ],
            capture_output=True,
        ).stdout
    )["packets"]
    keys = sorted(round(float(p["pts_time"]) * int(fps)) for p in packets if "K" in p["flags"])
    if not keys or keys[0] or max(b - a for a, b in zip(keys, keys[1:] + [count])) > GOP:
        raise ValueError(f"key interval exceeds {GOP}: {clip.name}, {keys}")
    return keys


def quality_summary(raw, decoded, dims):
    w, h, fps, color = dims
    report = assess(raw, decoded, w, h, color, fps, sdr_delta_e00=color == "srgb8")
    prefix = "delta_e_00" if color == "srgb8" else "delta_e_itp"
    views = list(report["views"].values())
    delta = max(v[prefix + "_worst_frame_p95"] for v in views)
    ssim = min(v["ssim_worst"] for v in views)
    temporal = max(v["temporal_worst_rms"] or 0.0 for v in views)
    gate = (
        report["alpha_peak_error"] <= LIMITS["max_alpha_error"]
        and ssim >= LIMITS["min_frame_ssim"]
        and delta <= LIMITS["max_frame_p95_delta_e00" if color == "srgb8" else "max_frame_p95_delta_eitp"]
        and temporal <= LIMITS["max_transition_rms"]
    )
    return {
        "pass": bool(gate),
        "exact": report["bit_exact_on_scored_slots"],
        "ssim_worst": ssim,
        "color_worst_frame_p95": delta,
        "transition_worst_rms": temporal,
        "psnr_rgb": report["rgb_psnr_db"],
        "peak_rgb_codes": report["rgb_peak_error"],
        "peak_alpha_codes": report["alpha_peak_error"],
    }
