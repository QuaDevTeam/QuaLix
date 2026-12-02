#!/usr/bin/env python3
"""Build same-size visual comparisons and repeat decoder CPU/RSS measurements on archived files."""

import argparse
import itertools
import json
import math
import shutil
import statistics
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from corpus_report import TITLES
from PIL import Image, ImageDraw, ImageFont
from rate_study import peer
from studies.common import FF, QLX, digest, run, timed_decode
from studies.corpus_encoders import RGB, rgb_metrics
from studies.corpus_sources import FPS, FRAMES, SOURCES
from studies.quality import keyframes

VISUALS = ("csgo", "hearthstone", "park-joy", "four-people", "big-buck-bunny", "pdf")


def archive(root, name, family):
    directory = root / "points" / (name + "-640") / family.replace(" ", "-").lower()
    return [
        (p.parent, json.loads(p.read_text()))
        for p in sorted(directory.glob("*/point.json"))
    ]


def decode_cmd(family, clip):
    if family.startswith("QLX"):
        return [QLX, "decode", clip, "-"]
    return FF + [
        "-hwaccel",
        "none",
        "-threads:v",
        1,
        "-i",
        clip,
        "-pix_fmt",
        "rgba",
        "-threads:v",
        1,
        "-f",
        "rawvideo",
        "-",
    ]


def stream(path):
    (clip,) = path.glob("clip.*")
    return clip


def match(root, name, family, target, raw, width, height, work):
    cached, row = min(
        archive(root, name, family),
        key=lambda pair: abs(pair[1]["actual_bps"] - target),
    )
    best, actual = stream(cached), row["actual_bps"]
    trials = [{"requested": row["target_bps"], "actual": actual}]
    request = row["target_bps"]
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        for i in range(7):
            if abs(actual / target - 1) <= 0.015:
                break
            request = max(
                1000, round(request * target / trials[-1]["actual"] / 1000) * 1000
            )
            if any(t["requested"] == request for t in trials):
                break
            d = Path(tmp) / str(i)
            d.mkdir()
            clip = d / ("clip.ivf" if family == "AV1 RGB" else "clip.mkv")
            peer(raw, clip, width, height, FPS, family, request)
            rate = clip.stat().st_size * 8 * FPS / FRAMES
            trials.append({"requested": request, "actual": rate})
            if abs(rate - target) < abs(actual - target):
                best, actual = clip, rate
        dest = work / best.name
        shutil.copyfile(best, dest)
    keyframes(dest, FRAMES, FPS)
    return dest, trials


def select_visual(root, name):
    base = root / "sources" / (name + "-640")
    info = json.loads((base / "source.json").read_text())
    w, h = info["width"], info["height"]
    raw = base / "source.rgba"
    refs = np.memmap(raw, dtype="u1", mode="r").reshape(FRAMES, h, w, 4)
    qdir, qrow = next(
        pair for pair in archive(root, name, "QLX VBR") if pair[1]["level"] == 2
    )
    frame = qrow["min_ssim_frame"]
    result = {
        "source": name,
        "frame": frame,
        "input_sha256": info["sha256"],
        "encoders": {},
    }
    pictures = [refs[frame, :, :, :3].copy()]
    for family in ("QLX VBR", "H.264 RGB", "AV1 RGB"):
        folder = root / "matched" / name / family.replace(" ", "-")
        folder.mkdir(parents=True, exist_ok=True)
        if family == "QLX VBR":
            clip, trials = stream(qdir), []
        else:
            clip, trials = match(
                root, name, family, qrow["actual_bps"], raw, w, h, folder
            )
        with tempfile.TemporaryDirectory(dir=folder) as temp:
            tmp = Path(temp)
            rec = tmp / "decoded.rgba"
            with rec.open("wb") as out:
                run(decode_cmd(family, clip), stdout=out)
            signature = digest(rec)
            if family == "QLX VBR" and signature != qrow["decoded_sha256"]:
                raise ValueError(f"repeated decode differs for {name}")
            metrics = rgb_metrics(raw, rec, w, h, FRAMES, FPS, tmp)
            pix = np.memmap(rec, dtype="u1", mode="r").reshape(refs.shape)
            pictures.append(pix[frame, :, :, :3].copy())
            del pix
        result["encoders"][family] = dict(
            actual_bps=clip.stat().st_size * 8 * FPS / FRAMES,
            bytes=clip.stat().st_size,
            decoded_sha256=signature,
            trials=trials,
            **metrics,
        )
    # All four columns show the same native pixels. Select the QLX-error maximum on a fixed grid.
    tw, th = 240, 128
    error = np.abs(pictures[0].astype("i2") - pictures[1]).mean(axis=2)
    _, x, y = max(
        (error[y : y + th, x : x + tw].mean(), x, y)
        for y in range(0, h - th + 1, 16)
        for x in range(0, w - tw + 1, 16)
    )
    result["crop_xywh"] = [x, y, tw, th]
    return result, [Image.fromarray(p[y : y + th, x : x + tw]) for p in pictures]


def visuals(root):
    directory = root / "matched"
    directory.mkdir(exist_ok=True)
    with ThreadPoolExecutor(3) as pool:
        panels = list(pool.map(lambda n: select_visual(root, n), VISUALS))
    margin, column, row = 16, 250, 180
    sheet = Image.new(
        "RGB", (margin * 2 + 4 * column, 62 + len(panels) * row), "#fafaf9"
    )
    draw = ImageDraw.Draw(sheet)
    header = ImageFont.load_default(size=18)
    font = ImageFont.load_default(size=15)
    draw.text(
        (margin, 8),
        "Same-size visual comparison  /  native 240 x 128 crops",
        fill="#18202b",
        font=header,
    )
    for i, title in enumerate(("Original", "QuaLix VBR", "H.264 RGB", "AV1 RGB")):
        draw.text((margin + i * column, 38), title, fill="#18202b", font=header)
    for i, (entry, crops) in enumerate(panels):
        y = 62 + i * row
        draw.text(
            (margin, y),
            f"{TITLES[entry['source']]}  /  frame {entry['frame']}",
            fill="#243546",
            font=font,
        )
        for j, crop in enumerate(crops):
            x = margin + j * column
            sheet.paste(crop, (x, y + 22))
            if j:
                item = list(entry["encoders"].values())[j - 1]
                draw.text(
                    (x, y + 153),
                    f"{item['actual_bps'] / 1e6:.3f} Mb/s    {item['psnr_db']:.2f} dB",
                    fill="#243546",
                    font=font,
                )
    sheet.save(directory / "same-size-crops.png")
    (directory / "measurements.json").write_text(
        json.dumps([p[0] for p in panels], indent=2) + "\n"
    )


def isolated(root):
    results = []
    for name in SOURCES:
        qpoints = archive(root, name, "QLX VBR")
        _, middle = next(pair for pair in qpoints if pair[1]["level"] == 2)
        for family in ("QLX VBR", "QLX CBR", *RGB):
            rows = archive(root, name, family)
            folder, row = min(
                rows,
                key=lambda item: (
                    abs(math.log(item[1]["actual_bps"] / middle["actual_bps"])),
                    item[1]["level"] != 2,
                ),
            )
            command = decode_cmd(family, stream(folder))
            samples = [
                timed_decode(command, row["width"] * row["height"] * 4, FRAMES)
                for _ in range(3)
            ]
            results.append(
                {
                    "source": name,
                    "family": family,
                    "actual_bps": row["actual_bps"],
                    "stream_sha256": row["stream_sha256"],
                    "cpu_ms_frame": 1000
                    * statistics.median(t["cpu_s"] for t in samples)
                    / FRAMES,
                    "peak_mib": statistics.median(t["peak_rss_bytes"] for t in samples)
                    / 2**20,
                    "trials": samples,
                }
            )
    (root / "isolated-decodes.json").write_text(
        json.dumps(results, allow_nan=False) + "\n"
    )


def perceptual(root):
    from playback.vmaf import vmaf_1080p

    rows = []
    for case in json.loads((root / "matched/measurements.json").read_text()):
        name = case["source"]
        src = root / "sources" / (name + "-640")
        info = json.loads((src / "source.json").read_text())
        w, h = info["width"], info["height"]
        if w * 9 != h * 16:
            continue
        for family, point in case["encoders"].items():
            if family == "QLX VBR":
                folder, _ = next(
                    p for p in archive(root, name, family) if p[1]["level"] == 2
                )
            else:
                folder = root / "matched" / name / family.replace(" ", "-")
            with tempfile.TemporaryDirectory(dir=root) as tmp:
                dec = Path(tmp) / "decoded.rgba"
                with dec.open("wb") as f:
                    run(decode_cmd(family, stream(folder)), stdout=f)
                if digest(dec) != point["decoded_sha256"]:
                    raise ValueError(f"VMAF input changed: {name}/{family}")
                scores = vmaf_1080p(src / "source.rgba", dec, w, h, FPS)
            rows.append(
                {"source": name, "family": family, "bps": point["actual_bps"], **scores}
            )
    (root / "matched/vmaf.json").write_text(json.dumps(rows, allow_nan=False) + "\n")


def reel(root):
    directory = root / "matched"
    cases = json.loads((directory / "measurements.json").read_text())
    frames = []
    labels = ("Original", "QuaLix VBR", "H.264 RGB", "AV1 RGB")
    font = ImageFont.load_default(size=16)
    for case in cases:
        name = case["source"]
        source = root / "sources" / (name + "-640")
        info = json.loads((source / "source.json").read_text())
        x, y, w, h = case["crop_xywh"]
        with tempfile.TemporaryDirectory(dir=directory) as tmp:
            files = [source / "source.rgba"]
            for family, point in case["encoders"].items():
                if family == "QLX VBR":
                    where, _ = next(
                        pair
                        for pair in archive(root, name, family)
                        if pair[1]["level"] == 2
                    )
                else:
                    where = directory / name / family.replace(" ", "-")
                decoded = Path(tmp) / (family + ".rgba")
                with decoded.open("wb") as out:
                    run(decode_cmd(family, stream(where)), stdout=out)
                if digest(decoded) != point["decoded_sha256"]:
                    raise ValueError(f"reel pixels changed: {name}/{family}")
                files.append(decoded)
            clips = [
                np.memmap(f, mode="r", dtype="u1").reshape(
                    FRAMES, info["height"], info["width"], 4
                )
                for f in files
            ]
            for i in range(FRAMES):
                canvas = Image.new("RGB", (4 * (w + 8) + 8, h + 57), "#fafaf9")
                draw = ImageDraw.Draw(canvas)
                draw.text(
                    (8, 3),
                    f"{TITLES[name]}  /  frame {i + 1} of {FRAMES}",
                    font=font,
                    fill="#18202b",
                )
                for j, (label, clip) in enumerate(zip(labels, clips, strict=True)):
                    left = 8 + j * (w + 8)
                    draw.text((left, 25), label, font=font, fill="#243546")
                    canvas.paste(
                        Image.fromarray(clip[i, y : y + h, x : x + w, :3]), (left, 49)
                    )
                frames.append(canvas)
            del clips
    path = directory / "same-size-motion.webp"
    times = [round(1000 * i / FPS) for i in range(len(frames) + 1)]
    durations = [b - a for a, b in itertools.pairwise(times)]
    frames[0].save(
        path,
        save_all=True,
        append_images=frames[1:],
        duration=durations,
        loop=0,
        lossless=True,
        method=3,
    )
    with Image.open(path) as check:
        if check.n_frames != len(frames):
            raise ValueError("animated comparison changed the frame count")
        for i, frame in enumerate(frames):
            check.seek(i)
            if (
                check.convert("RGB").tobytes() != frame.tobytes()
                or check.info["duration"] != durations[i]
            ):
                raise ValueError(f"animated comparison changed frame {i}")
    (directory / "reel.json").write_text(
        json.dumps(
            {
                "frames": len(frames),
                "duration_ms": times[-1],
                "verified_rgb_frames": len(frames),
                "sha256": digest(path),
            }
        )
        + "\n"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    tasks = {"visuals": visuals, "isolated": isolated, "vmaf": perceptual, "reel": reel}
    parser.add_argument("task", choices=tasks)
    args = parser.parse_args()
    tasks[args.task](args.work.resolve())
