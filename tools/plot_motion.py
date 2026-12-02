#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["matplotlib>=3.7"]
# ///
"""Plot measured SDR rate–quality points from the motion study."""

import argparse
import json

import matplotlib.pyplot as plt
from matplotlib.ticker import FixedLocator, FuncFormatter, NullLocator


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("report")
    args.add_argument("output")
    opt = args.parse_args()
    with open(opt.report) as f:
        cases = json.load(f)["cases"]
    fig, axes = plt.subplots(2, 3, figsize=(10.2, 5.3), sharex=True, sharey="row", layout="constrained")
    for col, (name, title) in enumerate(
        [
            ("engine-motion", "QuaEngine QA motion"),
            ("opening", "QuaEngine opening"),
            ("sintel", "Sintel excerpt"),
        ]
    ):
        case = cases[name]
        axes[0, col].set_title(title, fontsize=11, loc="left", fontweight="semibold")
        for family, label, color, marker in [
            ("qlx", "QuaLix compact", "#2273a5", "o"),
            ("x264rgb", "x264rgb", "#ae6029", "^"),
        ]:
            points = []
            for row in case[family].values():
                size = row["profiles"]["compact"]["bytes"] if family == "qlx" else row["bytes"]
                score = row["quality"]["vmaf_1080p"]
                points.append((32 * size / case["raw_bytes"], score["mean"], score["frame_p05"]))
            points.sort()
            rate, mean, p05 = zip(*points)
            for ax, y in zip(axes[:, col], [mean, p05]):
                ax.plot(rate, y, color=color, marker=marker, label=label, linewidth=1.6, markersize=4)
        for ax in axes[:, col]:
            ax.set_xscale("log", base=2)
            ax.xaxis.set_major_locator(FixedLocator([0.5, 1, 2, 4, 8, 16]))
            ax.xaxis.set_major_formatter(FuncFormatter(lambda x, _: f"{x:g}"))
            ax.xaxis.set_minor_locator(NullLocator())
            ax.set_xlim(0.35, 18)
            ax.spines[["top", "right"]].set_visible(False)
            ax.grid(axis="y", linewidth=0.5, alpha=0.3)
    axes[0, 0].set(ylabel="Mean VMAF NEG", ylim=(68, 101.5))
    axes[1, 0].set(ylabel="Frame P05 VMAF NEG", ylim=(30, 103))
    axes[1, 0].legend(frameon=False, loc="lower right", fontsize=8)
    fig.supxlabel("Coded bits per source pixel (log scale)", fontsize=10)
    fig.savefig(opt.output, dpi=170, facecolor="white")


if __name__ == "__main__":
    main()
