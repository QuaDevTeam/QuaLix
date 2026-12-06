#!/usr/bin/env python3
"""Prepare blinded QLX reference/test trials or summarize completed observer sheets."""

import argparse
import csv
import hashlib
import json
import random
import secrets
import shutil
import statistics
import struct
import tempfile
from fractions import Fraction
from pathlib import Path


def descriptor(path):
    with path.open("rb") as f:
        magic, size, color, _, w, h, num, den, count, _ = struct.unpack("<4sHBB6I", f.read(32))
        if magic != b"QLX\x08" or size != 32:
            raise ValueError(f"invalid QLX header in {path}")
        f.seek(0)
        return (w, h, Fraction(num, den), count, color), hashlib.file_digest(f, "sha256").hexdigest()


def prepare(manifest, dest, observers, seed):
    clips = json.loads(manifest.read_text())["clips"]
    if observers < 1 or not clips or dest.exists():
        raise ValueError("provide at least one observer and clip, and a new output directory")
    names = sorted(clips[0]["conditions"])
    if not names or "hidden_reference" in names or len({c["id"] for c in clips}) != len(clips):
        raise ValueError("supply uniquely named clips and conditions")
    rng = random.Random(seed)
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as folder:
        out = Path(folder) / "review"
        public = out / "blind"
        media = public / "media"
        media.mkdir(parents=True)
        (out / "private").mkdir()
        key = {"seed": seed, "conditions": ["hidden_reference", *names], "trials": {}, "sheets": {}}

        def stage(src):
            filename = f"{rng.getrandbits(96):024x}.qlx"
            shutil.copyfile(src, media / filename)
            return "media/" + filename

        for clip in clips:
            if sorted(clip["conditions"]) != names:
                raise ValueError("every clip must supply the same conditions")
            ref = manifest.parent / clip["reference"]
            spec, ref_sha = descriptor(ref)
            reference_file = stage(ref)
            for name, path in {"hidden_reference": ref, **clip["conditions"]}.items():
                src = path if name == "hidden_reference" else manifest.parent / path
                other, sha = descriptor(src)
                if spec != other:
                    raise ValueError(f"mismatched viewing conditions in {clip['id']}, {name}")
                trial = f"{rng.getrandbits(64):016x}"
                key["trials"][trial] = {
                    "clip": clip["id"],
                    "condition": name,
                    "reference": reference_file,
                    "test": stage(src),
                    "reference_sha256": ref_sha,
                    "test_sha256": sha,
                }
        order = list(key["trials"])
        for i in range(observers):
            shift = i % len(order)
            if shift == 0:
                rng.shuffle(order)
            sheet = f"observer-{i + 1:03}.csv"
            rows = order[shift:] + order[:shift]
            key["sheets"][sheet] = rows
            with (public / sheet).open("w", newline="") as f:
                writer = csv.writer(f)
                writer.writerow(["trial", "reference", "test", "score"])
                for trial in rows:
                    item = key["trials"][trial]
                    writer.writerow([trial, item["reference"], item["test"], ""])
        (out / "private" / "key.json").write_text(json.dumps(key, indent=2) + "\n")
        out.rename(dest)


def interval(values, rng):
    mean = statistics.fmean(values)
    if len(values) == 1:
        return {"mean": mean, "ci95": None}
    draws = sorted(statistics.fmean(rng.choices(values, k=len(values))) for _ in range(5000))
    return {"mean": mean, "ci95": [draws[124], draws[4874]]}


def summarize(folder):
    key = json.loads((folder / "private" / "key.json").read_text())
    observers = []
    by_clip = {}
    for sheet, expected in key["sheets"].items():
        with (folder / "blind" / sheet).open(newline="") as f:
            rows = list(csv.DictReader(f))
        if [r["trial"] for r in rows] != expected:
            raise ValueError(f"trial order or count changed in {sheet}")
        if all(not r["score"].strip() for r in rows):
            continue
        scores = {name: [] for name in key["conditions"]}
        for row in rows:
            item = key["trials"][row["trial"]]
            if row["reference"] != item["reference"] or row["test"] != item["test"]:
                raise ValueError(f"changed stimulus in {sheet}")
            if row["score"].strip() not in {"1", "2", "3", "4", "5"}:
                raise ValueError(f"incomplete or invalid score in {sheet}")
            rating = int(row["score"])
            scores[item["condition"]].append(rating)
            by_clip.setdefault(item["clip"], {}).setdefault(item["condition"], []).append(rating)
        observers.append({k: statistics.fmean(v) for k, v in scores.items()})
    rng = random.Random(key["seed"])
    results = {}
    if observers:
        for name in key["conditions"]:
            results[name] = {
                "dcr_mean_score": interval([p[name] for p in observers], rng),
                "paired_difference_from_hidden_reference": interval(
                    [p[name] - p["hidden_reference"] for p in observers], rng
                ),
            }
    details = {}
    for clip, groups in by_clip.items():
        details[clip] = {}
        for name, ratings in groups.items():
            paired = [
                score - ref for score, ref in zip(ratings, groups["hidden_reference"], strict=True)
            ]
            details[clip][name] = {
                "dcr_mean_score": interval(ratings, rng),
                "paired_difference_from_hidden_reference": interval(paired, rng),
                "score_histogram_1_to_5": [ratings.count(i) for i in range(1, 6)],
            }
    return {
        "complete_observers": len(observers),
        "empty_sheets": len(key["sheets"]) - len(observers),
        "bootstrap_unit": "observer, fixed clip set",
        "results": results or None,
        "per_clip": details or None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    prep = commands.add_parser("prepare")
    prep.add_argument("manifest", type=Path)
    prep.add_argument("out", type=Path)
    prep.add_argument("--observers", type=int, required=True)
    prep.add_argument("--seed", type=int)
    analyze = commands.add_parser("summarize")
    analyze.add_argument("review", type=Path)
    args = parser.parse_args()
    if args.action == "prepare":
        prepare(
            args.manifest,
            args.out,
            args.observers,
            secrets.randbits(64) if args.seed is None else args.seed,
        )
    else:
        print(json.dumps(summarize(args.review), indent=2))


if __name__ == "__main__":
    main()
