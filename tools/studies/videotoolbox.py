import json
import platform
import tempfile
from pathlib import Path

from studies.common import FF, digest, run, timed_decode, timed_encode
from studies.quality import LIMITS, quality_summary


def videotoolbox(args):
    study = json.loads(args.videotoolbox_from.read_text())
    samples = [
        ("AVC", "420-crf18", "nv12"),
        ("HEVC", "420-10-crf18", "p010le"),
        ("AV1", "420-10-crf20", "p010le"),
    ]
    if study.get("apple_encoders"):
        samples.extend((("AVC-VT", "420-target-0.5bpp", "nv12"), ("HEVC-VT", "420-target-0.5bpp", "p010le")))
    cases = {}
    for name in args.cases:
        c = study["cases"][name]
        if not c["opaque"] or c["color"] != "srgb8":
            continue
        folder = args.work / name
        raw = folder / "source.raw"
        if digest(raw) != c["source_sha256"]:
            raise ValueError("VideoToolbox source digest mismatch")
        w, h, fps, count = (c[k] for k in ("width", "height", "fps", "frames"))
        results = []
        for family, setting, native in samples:
            row = next(r for r in c["results"] if (r["family"], r["setting"]) == (family, setting))
            clip = folder / f"{family}-{setting}.mkv"
            if digest(clip) != row["encode_sha256"]:
                raise ValueError("VideoToolbox encoded digest mismatch")
            # hwdownload requires a real hardware frame. A software-format fallback fails this filter.
            filters = f"hwdownload,format={native},scale=in_range=tv:out_range=pc:in_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=rgba"
            dec = FF + [
                "-hwaccel",
                "videotoolbox",
                "-hwaccel_output_format",
                "videotoolbox_vld",
                "-threads:v",
                1,
                "-i",
                clip,
                "-an",
                "-vf",
                filters,
                "-pix_fmt",
                "rgba",
                "-threads:v",
                1,
                "-f",
                "rawvideo",
                "-",
            ]
            with tempfile.TemporaryDirectory() as tmp:
                restored = Path(tmp) / "vt.raw"
                with restored.open("wb") as out:
                    run(dec, stdout=out)
                sha = digest(restored)
                quality = (
                    row["quality"]
                    if sha == row["decoded_sha256"]
                    else quality_summary(raw, restored, (w, h, fps, "srgb8"))
                )
            results.append(
                {
                    "family": family,
                    "setting": setting,
                    "encoded_sha256": row["encode_sha256"],
                    "decoded_sha256": sha,
                    "same_as_software": sha == row["decoded_sha256"],
                    "surface_format": native,
                    "quality": quality,
                    "pipe_trials": [timed_decode(dec, w * h * 4, count) for _ in range(args.runs)],
                }
            )
            if args.vt_surfaces:
                with tempfile.TemporaryDirectory() as tmp:
                    movie = Path(tmp) / "video.mp4"
                    tag = ["-tag:v", "hvc1"] if family.startswith("HEVC") else []
                    run(FF + ["-i", clip, "-map", "0:v:0", "-c", "copy", *tag, movie])
                    trials = []
                    for _ in range(args.runs):
                        cost, output = timed_encode([args.vt_surfaces, movie])
                        surfaces = json.loads(output)
                        if surfaces["frames"] != count:
                            raise ValueError("wrong native surface count")
                        trials.append({**cost, **surfaces})
                    results[-1]["native_surface_trials"] = trials
        cases[name] = results
    return {
        "study": "VideoToolbox surface to RGBA software readback",
        "platform": platform.platform(),
        "source_report_sha256": digest(args.videotoolbox_from),
        "quality_limits": LIMITS,
        "cases": cases,
    }
