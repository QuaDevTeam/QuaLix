#!/usr/bin/env python3
"""Measure QLX and peer rate–distortion curves on independent public video excerpts."""

import argparse
import errno
import hashlib
import json
import platform
import shutil
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

from studies.common import QLX, digest, run
from studies.corpus_encoders import (
    BITS_PER_PIXEL,
    CBR_PEERS,
    DELIVERY,
    EXACT,
    QLX_MODES,
    RGB,
    measure,
)
from studies.corpus_sources import CATALOG, FPS, FRAMES, SOURCES, case_id, prepare

FAMILIES = (*QLX_MODES, *RGB, *DELIVERY, *CBR_PEERS, *EXACT)


def environment():
    ff = run(["ffmpeg", "-version"], capture_output=True).stdout.decode().splitlines()
    return {
        "qlx_sha256": digest(Path(QLX)),
        "ffmpeg": ff[0],
        "ffmpeg_config": ff[2],
        "ffmpeg_sha256": digest(Path(shutil.which("ffmpeg"))),
        "aomenc_sha256": digest(Path(shutil.which("aomenc"))),
        "cpu": run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True)
        .stdout.decode()
        .strip()
        if platform.system() == "Darwin"
        else platform.machine(),
        "platform": platform.platform(),
    }


def run_point(work, source, family, level, fingerprint):
    raw, info = source
    parent = (
        work
        / "points"
        / case_id(info["name"], info["width"], info["frames"], info["fps"])
        / family.replace(" ", "-").lower()
    )
    parent.mkdir(parents=True, exist_ok=True)
    final = parent / str(level)

    def check_cached():
        previous = json.loads((final / "point.json").read_text())
        if (
            previous["input_sha256"] != info["sha256"]
            or previous["environment_sha256"] != fingerprint
        ):
            raise ValueError(
                f"different source or encoder build in cached point {final}"
            )

    if final.exists():
        check_cached()
        return False
    with tempfile.TemporaryDirectory(dir=parent) as temp:
        stage = Path(temp) / "result"
        stage.mkdir()
        row = measure(stage, raw, info, family, level)
        row["environment_sha256"] = fingerprint
        (stage / "point.json").write_text(json.dumps(row, allow_nan=False) + "\n")
        try:
            stage.rename(final)
        except OSError as exc:
            if exc.errno not in (errno.EEXIST, errno.ENOTEMPTY) or not final.is_dir():
                raise
            check_cached()
            return False
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("--sources", nargs="+", choices=CATALOG, default=list(SOURCES))
    parser.add_argument("--families", nargs="+", choices=FAMILIES, default=FAMILIES)
    parser.add_argument("--width", type=int, default=640)
    parser.add_argument("--frames", type=int, default=FRAMES)
    parser.add_argument("--fps", type=int, default=FPS)
    parser.add_argument(
        "--levels",
        type=int,
        nargs="+",
        choices=range(len(BITS_PER_PIXEL)),
        default=range(5),
    )
    parser.add_argument("--jobs", type=int, default=6)
    parser.add_argument("--prepare-only", action="store_true")
    args = parser.parse_args()
    if min(args.frames, args.fps, args.jobs) < 1 or args.width < 2:
        parser.error(
            "frames, fps and jobs must be positive and width must be at least two pixels"
        )
    work = args.work.resolve()
    env = environment()
    fingerprint = hashlib.sha256(json.dumps(env, sort_keys=True).encode()).hexdigest()
    work.mkdir(parents=True, exist_ok=True)
    (work / f"environment-{fingerprint[:12]}.json").write_text(
        json.dumps(env, indent=2) + "\n"
    )
    with ThreadPoolExecutor(min(args.jobs, 4)) as pool:
        sources = list(
            pool.map(
                lambda n: prepare(work, n, args.width, args.frames, args.fps),
                args.sources,
            )
        )
    if args.prepare_only:
        return
    jobs = [
        (s, f, level)
        for level in args.levels
        for f in args.families
        for s in sources
        if f not in EXACT or level == args.levels[0]
    ]
    # Lossless has a single canonical point, independent of the requested lossy levels.
    jobs = [(s, f, 0 if f in EXACT else level) for s, f, level in jobs]
    failed = []
    finished = 0
    with ThreadPoolExecutor(args.jobs) as pool:
        tasks = {
            pool.submit(run_point, work, s, f, lev, fingerprint): (s[1]["name"], f, lev)
            for s, f, lev in jobs
        }
        for task in as_completed(tasks):
            case = tasks[task]
            try:
                added = task.result()
                finished += int(added)
                if added and finished % 25 == 0:
                    print(f"{finished} new points; latest {case}", flush=True)
            except (
                OSError,
                ValueError,
                RuntimeError,
                AssertionError,
                subprocess.SubprocessError,
            ) as exc:
                reason = (
                    exc.stderr.decode(errors="replace")[-1500:]
                    if isinstance(exc, subprocess.CalledProcessError) and exc.stderr
                    else str(exc)
                )
                print(f"FAILED {case}: {reason}", flush=True)
                failed.append(case)
    print(
        f"{finished} new points, {len(jobs)} requested, {len(failed)} failed",
        flush=True,
    )
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
