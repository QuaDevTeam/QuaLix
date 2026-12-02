#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["matplotlib>=3.7"]
# ///
"""Plot actual rate and worst-frame color errors on paired opaque SDR game assets."""

import argparse
import json
import math
from pathlib import Path

import matplotlib.pyplot as plt
from matplotlib.lines import Line2D
from matplotlib.ticker import FixedLocator, FuncFormatter

STYLES = {
    "QLX": ("QuaLix", "#005a67", "D"),
    "AVC": ("H.264", "#2863a2", "o"),
    "HEVC": ("HEVC", "#52a0b0", "v"),
    "VP9": ("VP9", "#7451a4", "^"),
    "AV1": ("AV1", "#b04372", "s"),
    "Bink 1": ("Bink 1", "#b36600", "P"),
    "Bink 2": ("Bink 2", "#e04b21", "*"),
    "FFV1": ("FFV1", "#506b3d", "X"),
    "UtVideo": ("Ut Video", "#73935e", "<"),
    "Animation": ("QT Animation", "#797077", ">"),
    "ProRes": ("ProRes 4444", "#494956", "h"),
}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    for name in ["activity", "bink", "output"]:
        p.add_argument(name, type=Path)
    args = p.parse_args()
    activity = json.loads(args.activity.read_text())["cases"]
    bink = json.loads(args.bink.read_text())["cases"]
    maximum_error = max(
        r["quality"]["color_worst_frame_p95"]
        for case in ("overlay", "opening")
        for source in (activity, bink)
        for r in source[case]["results"]
    )
    powers = max(2, math.ceil(math.log2(max(1.0, maximum_error))))
    ticks = [0, *(2**i for i in range(powers + 1))]
    fig, axes = plt.subplots(1, 2, figsize=(10, 4.7), sharex=True, sharey=True)
    for ax, (key, title) in zip(
        axes,
        [("overlay", "Moving sprites over a still background"), ("opening", "QuaEngine title sequence")],
        strict=True,
    ):
        if not any(row["family"] == "QLX" for row in activity[key]["results"]):
            raise ValueError(f"{key} requires a current QuaLix activity measurement")
        if bink[key]["source_sha256"] != activity[key]["source_sha256"]:
            raise ValueError("source digests do not match")
        ax.axhline(2, ls="--", color="#616b6c", lw=0.9, zorder=0)
        for row in [*activity[key]["results"], *bink[key]["results"]]:
            family = row["family"]
            if family not in STYLES:
                continue
            _, color, marker = STYLES[family]
            q = row["quality"]
            ax.scatter(
                row["bpp"],
                q["color_worst_frame_p95"],
                marker=marker,
                s=58 if family == "QLX" else 40,
                edgecolors=color,
                linewidths=1,
                facecolors=color if q["pass"] else "none",
                zorder=3 if family == "QLX" else 2,
            )
        ax.set(xscale="log", xlabel="Encoded bits per pixel")
        ax.set_yscale("symlog", linthresh=1)
        ax.set_ylim(-0.13, ticks[-1])
        ax.yaxis.set_major_locator(FixedLocator(ticks))
        ax.yaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:g}"))
        ax.xaxis.set_major_formatter(FuncFormatter(lambda v, _: f"{v:g}"))
        ax.set_title(title, loc="left", fontsize=11, fontweight="bold")
        ax.grid(axis="both", which="major", alpha=0.22)
        ax.spines[["top", "right"]].set_visible(False)
    axes[0].set_ylabel("Worst-frame pixel P95 CIEDE2000")
    handles = [
        Line2D([], [], ls="none", marker=m, color=c, markersize=6, label=label)
        for label, c, m in STYLES.values()
    ]
    fig.legend(
        handles=handles,
        loc="lower center",
        ncol=6,
        frameon=False,
        fontsize=8.5,
        bbox_to_anchor=(0.5, 0.018),
        columnspacing=1.6,
    )
    fig.text(
        0.5,
        0.143,
        "Filled markers pass all study limits. The dashed line is the SDR color limit.",
        ha="center",
        fontsize=9,
        color="#3e4748",
    )
    fig.subplots_adjust(top=0.91, left=0.085, right=0.98, bottom=0.29, wspace=0.13)
    fig.savefig(args.output, dpi=165, facecolor="white")
    plt.close(fig)


if __name__ == "__main__":
    main()
