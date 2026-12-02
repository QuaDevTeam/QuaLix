#!/usr/bin/env python3
"""Verify all published points, compare independent clips and plot the bitrate differences."""

import argparse
import csv
import json
import math
from collections import defaultdict
from pathlib import Path

from studies.common import digest
from studies.corpus_analysis import compare, summarize
from studies.corpus_encoders import CBR_PEERS, DELIVERY, EXACT, HRD, QLX_MODES, RGB
from studies.corpus_sources import FPS, FRAMES, SOURCES, case_id

HD_FAMILIES = ("QLX VBR", *RGB, "H.264 420", "AV1 420")
FAST_FAMILIES = (*QLX_MODES, "H.264 RGB", "AV1 RGB", HRD)
NAMES = (
    "CS:GO",
    "Dota 2",
    "Euro Truck Simulator 2",
    "Hearthstone",
    "Minecraft",
    "Crowd Run",
    "Ducks Take Off",
    "Four People",
    "Park Joy",
    "Riverbed",
    "Rush Hour",
    "Big Buck Bunny",
    "Elephants Dream",
    "Paint",
    "Ubuntu desktop",
    "PDF reader",
)
TITLES = dict(zip(SOURCES, NAMES, strict=True))


def protocol():
    for name, (group, *_) in SOURCES.items():
        levels = range(10 if group == "screen" else 5)
        yield (
            name,
            640,
            FRAMES,
            FPS,
            [(f, l) for f in (*QLX_MODES, *RGB, *DELIVERY, *CBR_PEERS) for l in levels]
            + [(f, 0) for f in EXACT],
        )
    for name, width in (("csgo", 1920), ("four-people", 1280), ("pdf", 1280)):
        yield name, width, FRAMES, FPS, [(f, l) for f in HD_FAMILIES for l in range(5)]
    for name in ("csgo", "four-people"):
        yield name, 1280, 420, 60, [(f, 2) for f in FAST_FAMILIES]


def collect(root):
    inputs, points, comparisons = {}, [], {}
    for name, width, frames, fps, expected in protocol():
        case = case_id(name, width, frames, fps)
        source = root / "sources" / case
        info = json.loads((source / "source.json").read_text())
        if (info["width"], info["frames"], info["fps"]) != (width, frames, fps):
            raise ValueError(f"geometry changed: {case}")
        if digest(source / "source.rgba") != info["sha256"]:
            raise ValueError(f"source changed: {case}")
        inputs[case] = info
        families = defaultdict(list)
        for family, level in expected:
            folder = (
                root / "points" / case / family.replace(" ", "-").lower() / str(level)
            )
            row = json.loads((folder / "point.json").read_text())
            (stream,) = folder.glob("clip.*")
            if (
                row["input_sha256"] != info["sha256"]
                or stream.stat().st_size != row["bytes"]
                or digest(stream) != row["stream_sha256"]
            ):
                raise ValueError(f"stale measurement: {folder}")
            if (
                row["family"],
                row["level"],
                row["source"],
                row["height"],
                row["frames"],
            ) != (family, level, name, info["height"], frames) or row[
                "actual_bps"
            ] != row["bytes"] * 8 * fps / frames:
                raise ValueError(f"measurement does not describe the point: {folder}")
            if family in EXACT and row["decoded_sha256"] != info["sha256"]:
                raise ValueError(f"lossless sample changed: {folder}")
            row.update(case=case, fps=fps)
            families[family].append(row)
            points.append(row)
        if len(families["QLX VBR"]) >= 4:
            comparisons[case] = {
                f: {
                    metric: compare(
                        families["QLX CBR" if f in CBR_PEERS else "QLX VBR"],
                        families[f],
                        metric,
                    )
                    for metric in ("psnr_db", "ssim_db")
                }
                for f in (*RGB, *DELIVERY, *CBR_PEERS)
                if f in families
            }
    environments = {p["environment_sha256"] for p in points}
    if len(environments) != 1:
        raise ValueError("measurement spans multiple builds")
    env = json.loads(
        (root / ("environment-" + environments.pop()[:12] + ".json")).read_text()
    )
    summary = {
        f: {
            metric: summarize(
                [comparisons[n + "-640"][f][metric]["delta_percent"] for n in SOURCES]
            )
            for metric in ("psnr_db", "ssim_db")
        }
        for f in (*RGB, *DELIVERY, *CBR_PEERS)
    }
    lossless = {}
    for x in SOURCES:
        sizes = {
            r["family"]: r["bytes"]
            for r in points
            if r["case"] == x + "-640" and r["family"] in EXACT
        }
        q = sizes.pop("QLX lossless")
        best = min(sizes, key=sizes.get)
        lossless[x] = {
            "qlx_bytes": q,
            "peer_bytes": sizes,
            "best_peer": best,
            "delta_vs_best_percent": 100 * (q / sizes[best] - 1),
        }
    return {
        "environment": env,
        "primary_sources": list(SOURCES),
        "inputs": inputs,
        "points": points,
        "comparisons": comparisons,
        "summary": summary,
        "lossless": lossless,
    }


def plot(report, dest):
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    import numpy as np
    from matplotlib.colors import TwoSlopeNorm

    groups = (*RGB, *DELIVERY)
    rows = [
        [
            report["comparisons"][n + "-640"][f]["psnr_db"]["delta_percent"]
            for f in groups
        ]
        for n in SOURCES
    ]
    grid = np.array(
        [
            [math.log2(1 + v / 100) if v is not None else float("nan") for v in row]
            for row in rows
        ]
    )
    fig, ax = plt.subplots(figsize=(12.1, 8.8))
    fig.subplots_adjust(left=0.21, right=0.98, top=0.80, bottom=0.075)
    cmap = plt.get_cmap("RdBu_r").copy()
    cmap.set_bad("#e9ecef")
    ax.imshow(
        grid,
        cmap=cmap,
        norm=TwoSlopeNorm(vcenter=0, vmin=-1.5, vmax=2.5),
        aspect="auto",
        interpolation="none",
    )
    ax.set_xticks(range(len(groups)), [f.split()[0] for f in groups])
    ax.set_yticks(range(len(SOURCES)), list(TITLES.values()))
    ax.tick_params(
        top=True, labeltop=True, bottom=False, labelbottom=False, length=0, pad=6
    )
    for i, row in enumerate(rows):
        for j, v in enumerate(row):
            label = (
                "n/a" if v is None else (f"{v:+.1f}%" if abs(v) < 1 else f"{v:+.0f}%")
            )
            ax.text(
                j,
                i,
                label,
                ha="center",
                va="center",
                fontsize=9,
                color="white"
                if v is not None and (grid[i, j] > 1.6 or grid[i, j] < -1.05)
                else "#182027",
            )
    for y in (4.5, 10.5, 12.5):
        ax.axhline(y, color="white", lw=2.8)
    ax.axvline(3.5, color="white", lw=4)
    for side in ax.spines:
        ax.spines[side].set_visible(False)
    fig.text(
        0.21,
        0.948,
        "QuaLix file size at equal RGB PSNR",
        fontsize=21,
        fontweight="bold",
    )
    fig.text(
        0.21,
        0.91,
        "Per-source BD-rate on actual files.  − = smaller QuaLix file,   + = larger QuaLix file.",
        fontsize=11,
    )
    ax.text(
        0.25,
        1.078,
        "RGB 4:4:4  ·  forward prediction",
        transform=ax.transAxes,
        ha="center",
        fontweight="bold",
    )
    ax.text(
        0.75,
        1.078,
        "Distribution 4:2:0  ·  frame reordering allowed",
        transform=ax.transAxes,
        ha="center",
        fontweight="bold",
    )
    fig.text(
        0.21,
        0.033,
        "16 independent SDR excerpts  /  24 fps  /  maximum GOP 24  /  complete files including headers",
        fontsize=10,
        color="#4d5862",
    )
    fig.savefig(dest, dpi=160, facecolor="white")
    plt.close(fig)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("work", type=Path)
    p.add_argument("output", type=Path)
    args = p.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    report = collect(args.work)
    for section, file in (
        ("matched_visuals", "matched/measurements.json"),
        ("matched_vmaf", "matched/vmaf.json"),
        ("matched_animation", "matched/reel.json"),
        ("previous_controls", "previous-controls.json"),
        ("bink2_gameplay", "bink/measurements.json"),
        ("isolated_decodes", "isolated-decodes.json"),
    ):
        if (args.work / file).is_file():
            report[section] = json.loads((args.work / file).read_text())
    vendor_rows = []
    if "bink2_gameplay" in report:
        for name, item in report["bink2_gameplay"]["cases"].items():
            case = name + "-640"
            src = report["inputs"][case]
            for row in item["points"]:
                clip = args.work / "bink" / name / str(row["level"]) / "clip.bk2"
                if (
                    digest(clip) != row["stream_sha256"]
                    or clip.stat().st_size != row["bytes"]
                    or src["sha256"] != row["input_sha256"]
                ):
                    raise ValueError(f"Bink measurement changed: {clip}")
                vendor_rows.append(
                    {
                        **row,
                        "family": "Bink 2",
                        "case": case,
                        **{k: src[k] for k in ("width", "height", "fps", "frames")},
                        "compression": src["width"]
                        * src["height"]
                        * src["frames"]
                        * 4
                        / row["bytes"],
                        "exact": row["decoded_sha256"] == src["sha256"],
                    }
                )
    (args.output / "corpus-full.json").write_text(
        json.dumps(report, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        + "\n"
    )
    columns = (
        "source",
        "case",
        "family",
        "level",
        "width",
        "height",
        "fps",
        "frames",
        "bytes",
        "actual_bps",
        "compression",
        "exact",
        "psnr_db",
        "ssim",
        "min_ssim",
        "min_ssim_frame",
        "encode_cpu_ms",
        "encode_peak_mib",
        "decode_cpu_ms",
        "decode_peak_mib",
        "input_sha256",
        "decoded_sha256",
    )
    with (args.output / "corpus-points.csv").open("w", newline="") as f:
        writer = csv.DictWriter(f, columns, extrasaction="ignore")
        writer.writeheader()
        writer.writerows(report["points"])
        writer.writerows(vendor_rows)
    plot(report, args.output / "corpus-bitrate.png")
    print(
        f"{len(report['inputs'])} variants, {len(report['points']) + len(vendor_rows)} verified bitstreams"
    )


if __name__ == "__main__":
    main()
