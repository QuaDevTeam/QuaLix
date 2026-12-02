#!/usr/bin/env python3
"""Compare official Bink 2 output against QLX on the five gameplay sources of the corpus."""

import argparse
import json
import tempfile
from pathlib import Path

from bink_study import as_windows, restore_pngs
from studies.common import FF, GOP, digest, run
from studies.corpus_analysis import compare, summarize
from studies.corpus_encoders import BITS_PER_PIXEL, raw_input, rgb_metrics
from studies.corpus_sources import CATALOG, prepare


def measure(root, name, exe, wine, qlx_points):
    raw, info = prepare(root, name)
    w, h, fps, frames = (info[k] for k in ("width", "height", "fps", "frames"))
    base = root / "bink" / name
    base.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=base) as tmp:
        stage = Path(tmp)
        src = stage / "png"
        src.mkdir()
        run(
            FF
            + [
                *raw_input(raw, w, h, fps),
                "-start_number",
                0,
                "-threads:v",
                1,
                src / "frame%04d.png",
            ]
        )
        control = stage / "input.rgba"
        pngs = restore_pngs(src, control, frames)
        if digest(control) != info["sha256"]:
            raise ValueError("PNG input changed RGB/alpha")
        listing = src / "input.lst"
        listing.write_bytes(
            ("\r\n".join(as_windows(p, wine) for p in pngs) + "\r\n").encode()
        )

        def rad(action, src_file, dst_file, *options):
            run(
                [
                    *wine,
                    exe,
                    action,
                    as_windows(src_file, wine),
                    as_windows(dst_file, wine),
                    *options,
                    "/O",
                    "/AutoClose",
                ],
                timeout=180,
            )

        rows = []
        for level, bpp in enumerate(BITS_PER_PIXEL[:5]):
            target = round(w * h * fps * bpp / 8)
            folder = base / str(level)
            folder.mkdir(exist_ok=True)
            clip = folder / "clip.bk2"
            manifest = folder / "point.json"
            if manifest.exists():
                row = json.loads(manifest.read_text())
                if (
                    row["stream_sha256"] != digest(clip)
                    or row["input_sha256"] != info["sha256"]
                ):
                    raise ValueError(f"changed cached Bink file: {folder}")
                rows.append(row)
                continue
            out = stage / str(level)
            out.mkdir()
            options = ["/V200", f"/K{GOP}", f"/F{fps}", f"/D{target}"]
            rad("binkc", listing, clip, *options)
            rad("binkconv", clip, out / "frame.png")
            decoded = out / "decoded.rgba"
            pngs = restore_pngs(out, decoded, frames)
            quality = rgb_metrics(raw, decoded, w, h, frames, fps, out)
            # Verify independent reads at each subsequent group boundary against sequential decoding.
            for i in range(GOP, frames, GOP):
                one = out / f"seek-{i}.png"
                rad("binkconv", clip, one, f"/Include({i + 1})")
                if digest(one) != digest(pngs[i]):
                    raise ValueError(f"Bink seek mismatch at {name}/{level}/{i}")
            row = {
                "source": name,
                "level": level,
                "target_bytes_s": target,
                "bytes": clip.stat().st_size,
                "actual_bps": clip.stat().st_size * 8 * fps / frames,
                "input_sha256": info["sha256"],
                "stream_sha256": digest(clip),
                "decoded_sha256": digest(decoded),
                "options": options,
                "verified_seek_frames": list(range(GOP, frames, GOP)),
                **quality,
            }
            manifest.write_text(json.dumps(row) + "\n")
            rows.append(row)
            print(name, level, row["actual_bps"], quality["psnr_db"], flush=True)
    qlx = [
        json.loads(p.read_text())
        for p in (qlx_points / (name + "-640") / "qlx-vbr").glob("*/point.json")
    ]
    return {
        "points": rows,
        "vs_qlx": {m: compare(qlx, rows, m) for m in ("psnr_db", "ssim_db")},
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("rad_exe", type=Path)
    parser.add_argument(
        "--wine",
        type=json.loads,
        default=[],
        help="JSON argv prefix for the official executable",
    )
    parser.add_argument(
        "--qlx-points",
        type=Path,
        help="Directory containing <source>-640/qlx-vbr/*/point.json (defaults to <work>/points)",
    )
    parser.add_argument(
        "--sources",
        nargs="+",
        default=[n for n, spec in CATALOG.items() if spec[0] == "game"],
    )
    args = parser.parse_args()
    root = args.work.resolve()
    qlx_points = args.qlx_points.resolve() if args.qlx_points else (root / "points")
    cases = {
        n: measure(root, n, args.rad_exe.resolve(), args.wine, qlx_points)
        for n in args.sources
    }
    outcome = {
        "rad_exe_sha256": digest(args.rad_exe),
        "cases": cases,
        "summary": {
            m: summarize([c["vs_qlx"][m]["delta_percent"] for c in cases.values()])
            for m in ("psnr_db", "ssim_db")
        },
    }
    (root / "bink" / "measurements.json").write_text(
        json.dumps(outcome, allow_nan=False, indent=2) + "\n"
    )
