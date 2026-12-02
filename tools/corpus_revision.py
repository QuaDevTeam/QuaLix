#!/usr/bin/env python3
"""Verify measured streams and compare QLX revisions on identical original pixels."""

import argparse
import csv
import json
from collections import defaultdict
from pathlib import Path

from corpus_report import TITLES
from corpus_study import environment
from studies.common import digest
from studies.corpus_analysis import compare, summarize
from studies.corpus_encoders import CBR_PEERS, DELIVERY, RGB
from studies.corpus_sources import HOLDOUTS, SOURCES


def load(path):
    return json.loads(path.read_text())


def build(args):
    inputs = {}
    for parent in args.sources:
        for file in parent.glob("*/source.json"):
            info = load(file)
            if digest(file.with_name("source.rgba")) != info["sha256"]:
                raise ValueError(f"original pixels changed in {file.parent}")
            inputs[info["sha256"]] = (file.parent.name, info)

    rows = []
    series = defaultdict(lambda: defaultdict(list))

    def record(row, stream, revision):
        case, info = inputs[row["input_sha256"]]
        if (
            info["name"] != row["source"]
            or stream.stat().st_size != row["bytes"]
            or digest(stream) != row["stream_sha256"]
        ):
            raise ValueError(f"control or measured stream changed: {stream}")
        if row["actual_bps"] != row["bytes"] * 8 * info["fps"] / info["frames"]:
            raise ValueError(f"invalid file bitrate: {stream}")
        family = row["family"]
        if ("lossless" in family or family == "FFV1") and row["decoded_sha256"] != row[
            "input_sha256"
        ]:
            raise ValueError(f"lossless output differs: {stream}")
        if revision == "v7":
            with stream.open("rb") as f:
                signature = f.read(4)
            if signature != b"QLX\x07":
                raise ValueError(f"unexpected current bitstream version: {stream}")
            if family == "QLX CBR" and (
                row["max_packet_bytes"] - row["min_packet_bytes"] > 1
                or row["bytes"]
                != row["target_bps"] * info["frames"] // (8 * info["fps"])
            ):
                raise ValueError(f"strict CBR budget differs: {stream}")
            if family == "QLX VBR" and (
                row["padding_bytes"] or row["actual_bps"] > row["target_bps"]
            ):
                raise ValueError(f"VBR budget differs: {stream}")
        row = dict(row, revision=revision, case=case, fps=info["fps"])
        series[case][(revision, family)].append(row)
        rows.append(row)

    baseline_label = args.baseline_label
    sources = [(args.current, "current")]
    if args.baseline_qlx:
        sources.append((args.baseline_qlx, "baseline"))
    sources.extend((p, "peer") for p in args.controls)

    for parent, kind in sources:
        for file in sorted(parent.glob("*/*/*/point.json")):
            row = load(file)
            (stream,) = file.parent.glob("clip.*")
            is_qlx = row["family"].startswith("QLX ")
            if kind == "current":
                revision = "v7" if is_qlx else "peer"
            elif kind == "baseline":
                if not is_qlx:
                    continue
                revision = baseline_label
            else:
                if is_qlx:
                    continue
                revision = "peer"
            record(row, stream, revision)

    if args.bink:
        for name, case in load(args.bink / "measurements.json")["cases"].items():
            for point in case["points"]:
                info = inputs[point["input_sha256"]][1]
                row = dict(
                    point,
                    family="Bink 2",
                    **{k: info[k] for k in ("width", "height", "frames")},
                )
                record(row, args.bink / name / str(point["level"]) / "clip.bk2", "peer")

    for name, (group, *_) in {**SOURCES, **HOLDOUTS}.items():
        case = name + "-640"
        needed = list(range(10 if group == "screen" else 5))
        controls = [
            ("v7", "QLX VBR"),
            ("v7", "QLX CBR"),
            *(
                [(baseline_label, "QLX VBR"), (baseline_label, "QLX CBR")]
                if args.baseline_qlx
                else []
            ),
            *(("peer", family) for family in (*RGB, *DELIVERY)),
        ]
        for key in controls:
            levels = sorted(p["level"] for p in series[case].get(key, []))
            if levels != needed:
                raise ValueError(
                    f"incomplete or duplicate measurements for {case}, {key}"
                )
        if len(series[case].get(("v7", "QLX lossless"), [])) != 1:
            raise ValueError(f"missing default lossless measurement for {case}")

    comparisons = {}
    for case, groups in series.items():
        case_result = {}
        for mode in ("QLX VBR", "QLX CBR"):
            current = groups.get(("v7", mode), [])
            if not current:
                continue
            controls = ([(baseline_label, mode)] if args.baseline_qlx else []) + [
                ("peer", f)
                for f in (
                    (*RGB, *DELIVERY, "Bink 2") if mode == "QLX VBR" else CBR_PEERS
                )
            ]
            for revision, family in controls:
                ref = groups.get((revision, family))
                if ref:
                    label = (
                        f"{family} {baseline_label}"
                        if revision == baseline_label
                        else family
                    )
                    case_result[label] = {
                        metric: compare(current, ref, metric)
                        for metric in ("psnr_db", "ssim_db")
                    }
        comparisons[case] = case_result

    summary = {}
    for cohort, names in [
        ("original", list(SOURCES)),
        ("holdout", list(HOLDOUTS)),
        ("all", [*SOURCES, *HOLDOUTS]),
    ]:
        cases = [comparisons[name + "-640"] for name in names]
        labels = set.union(*(set(c) for c in cases))
        summary[cohort] = {
            key: {
                metric: summarize(
                    [c[key][metric]["delta_percent"] for c in cases if key in c]
                )
                for metric in ("psnr_db", "ssim_db")
            }
            for key in sorted(labels)
        }

    summary_env = environment()
    if digest(args.encoder) != summary_env["qlx_sha256"]:
        raise ValueError("the frozen encoder differs from the current release build")
    if args.baseline_qlx and not args.control_environment:
        raise ValueError(
            "--control-environment is required when --baseline-qlx is provided"
        )
    previous = None
    if args.control_environment:
        prev_raw = load(args.control_environment)
        previous = prev_raw.get("environment", prev_raw)
        for key in ("ffmpeg_sha256", "aomenc_sha256"):
            if previous[key] != summary_env[key]:
                raise ValueError(f"industry control build has changed: {key}")
        if args.control_encoder and previous["qlx_sha256"] != digest(
            args.control_encoder
        ):
            raise ValueError("control encoder differs from the original study")
    return rows, {
        "environment": summary_env,
        "control_environment": previous,
        "original_sources": list(SOURCES),
        "holdout_sources": list(HOLDOUTS),
        "inputs": {case: info for case, info in inputs.values()},
        "comparisons": comparisons,
        "summary": summary,
    }


def plot(report, dest, baseline_label="v6"):
    import matplotlib.pyplot as plt

    names = [*SOURCES, *HOLDOUTS]
    fig, (ax, bx) = plt.subplots(
        1, 2, figsize=(11.5, 8.8), sharey=True, gridspec_kw={"width_ratios": [1, 1.65]}
    )
    for axis, columns in [
        (
            ax,
            [
                (f"QLX VBR {baseline_label}", "VBR", "#107567"),
                (f"QLX CBR {baseline_label}", "CBR", "#68849c"),
            ],
        ),
        (
            bx,
            [
                ("Bink 2", "Bink 2", "#c84b31"),
                ("H.264 RGB", "H.264 RGB", "#4276aa"),
                ("AV1 RGB", "AV1 RGB", "#8d5b9d"),
                ("AV1 420", "AV1 4:2:0", "#bd6727"),
            ],
        ),
    ]:
        for k, (key, label, color) in enumerate(columns):
            pts = [
                (j, val)
                for j, n in enumerate(names)
                if key in report["comparisons"][n + "-640"]
                for val in (
                    report["comparisons"][n + "-640"][key]["psnr_db"]["delta_percent"],
                )
                if val is not None
            ]
            axis.scatter(
                [val for _, val in pts],
                [j + (k - (len(columns) - 1) / 2) * 0.19 for j, _ in pts],
                s=23,
                color=color,
                label=label,
                edgecolors="white",
                linewidths=0.4,
            )
        axis.axvline(0, color="#535d65", linewidth=0.8)
        axis.axhline(len(SOURCES) - 0.5, color="#819099", linewidth=0.8, linestyle="--")
        axis.grid(axis="x", color="#e2e6e8", linewidth=0.7)
        axis.set_axisbelow(True)
        axis.spines[["top", "right", "left"]].set_visible(False)
        axis.legend(
            loc="upper center",
            bbox_to_anchor=(0.5, -0.08),
            ncol=len(columns),
            frameon=False,
        )
        axis.tick_params(axis="y", length=0)
    labels = {
        **TITLES,
        "starcraft": "StarCraft",
        "gta-v": "GTA V",
        "old-town": "Old Town Cross",
        "life": "Life",
        "tokenizer": "Tokenizer",
        "arcade": "Arcade",
    }
    ax.set_yticks(range(len(names)), [labels[n] for n in names])
    ax.invert_yaxis()
    ax.set_title("QLX vs development baseline", loc="left")
    bx.set_title("QLX VBR vs industry encoders", loc="left")
    for axis in (ax, bx):
        axis.set_xlabel("Difference in complete-file bitrate (%)")
    fig.suptitle(
        "Bitrate at equal RGB PSNR", x=0.15, ha="left", fontsize=18, fontweight="bold"
    )
    fig.text(
        0.15,
        0.925,
        "Six held-out sources below the dashed line. Negative values favour QuaLix.",
        fontsize=10,
    )
    fig.subplots_adjust(top=0.86, bottom=0.13, left=0.15, right=0.98, wspace=0.13)
    fig.savefig(dest, dpi=150)
    plt.close(fig)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("current", "encoder", "output"):
        parser.add_argument("--" + arg, type=Path, required=True)
    for arg in ("controls", "sources"):
        parser.add_argument("--" + arg, type=Path, nargs="+", required=True)
    for arg in (
        "baseline-qlx",
        "control-environment",
        "control-encoder",
        "bink",
        "resources",
        "visuals",
        "devices",
        "hardware",
        "hd-decodes",
        "game-multimetric",
    ):
        parser.add_argument("--" + arg, type=Path)
    parser.add_argument("--baseline-label", default="v6")
    args = parser.parse_args()
    rows, report = build(args)
    if args.resources:
        report["resources"] = load(args.resources)
    if args.visuals:
        report["visuals"] = load(args.visuals)
    if args.hd_decodes:
        report["hd_decodes"] = load(args.hd_decodes)
    if args.hardware:
        report["hardware"] = load(args.hardware)
    if args.devices:
        report["device_checks"] = {
            p.stem: load(p) for p in sorted(args.devices.glob("*.json"))
        }
    if args.game_multimetric:
        report["game_multimetric"] = load(args.game_multimetric)
    args.output.mkdir(parents=True, exist_ok=True)
    fields = (
        "case",
        "source",
        "revision",
        "family",
        "level",
        "width",
        "height",
        "fps",
        "frames",
        "bytes",
        "target_bps",
        "actual_bps",
        "compression",
        "exact",
        "psnr_db",
        "ssim",
        "min_ssim",
        "min_ssim_frame",
        "padding_bytes",
        "min_packet_bytes",
        "max_packet_bytes",
        "encode_cpu_ms",
        "encode_peak_mib",
        "decode_cpu_ms",
        "decode_peak_mib",
        "input_sha256",
        "stream_sha256",
        "decoded_sha256",
    )
    with (args.output / "corpus-v7-points.csv").open("w", newline="") as f:
        writer = csv.DictWriter(f, fields, extrasaction="ignore")
        writer.writeheader()
        writer.writerows(
            sorted(
                rows, key=lambda r: (r["case"], r["revision"], r["family"], r["level"])
            )
        )
    revisions = ("v7", args.baseline_label, "peer") if args.baseline_qlx else ("v7", "peer")
    report["point_counts"] = {
        revision: sum(r["revision"] == revision for r in rows)
        for revision in revisions
    }
    (args.output / "m5-max-corpus-v7.json").write_text(
        json.dumps(report, allow_nan=False, separators=(",", ":")) + "\n"
    )
    plot(report, args.output / "corpus-v7-bitrate.png", args.baseline_label)
    print(report["point_counts"])


if __name__ == "__main__":
    main()
