import json
import statistics

import numpy as np

from studies.activity_sources import activity, source
from studies.common import GOP, digest, run, timed_decode, timed_encode
from studies.peer_runs import measure_aom, measure_peers
from studies.quality import keyframes, quality_summary


def measure(args, name):
    folder = args.work / name
    folder.mkdir()
    raw = folder / "source.raw"
    w, h, fps, color, origin = source(name, raw, args)
    dims = (w, h, fps, color)
    count, remainder = divmod(raw.stat().st_size, w * h * 4)
    if remainder or count < 2:
        raise ValueError("source is not a whole sequence")
    opaque, change = activity(raw, w, h, color)
    hdr = color != "srgb8"
    fmt = "gbrap10le" if hdr else "rgba"
    src = raw
    planar_cost = None
    if hdr:
        src = folder / "source.planar"
        planar_cost, _ = timed_encode([args.cli, "unpack10", raw, src, w, h, fmt])
    sha, planar_sha = digest(raw), digest(src) if hdr else None
    case = {
        "origin": origin,
        "width": w,
        "height": h,
        "fps": fps,
        "color": color,
        "frames": count,
        "opaque": opaque,
        "fraction_pixels_changed_mean": change,
        "raw_bytes": raw.stat().st_size,
        "source_sha256": sha,
        "timed_output": fmt,
        "results": [],
    }
    quality_cache = {}

    def record(family, setting, clip, enc, dec, exact, qlx=False, colors=None, preparation=None):
        if args.resource_points and not qlx and family not in ("AVC-VT", "HEVC-VT") and setting not in (
            "level3", "rgb-crf0", "rgb-crf8", "420-crf18", "420-10-crf18", "420-10-crf20",
            "rgba-lossless", "rgb-lossless", "4444",
        ):
            return
        encode_cost, stdout = timed_encode(enc)
        prep = preparation or (planar_cost if not qlx else None)
        if prep:
            wall, cpu = (prep[k] + encode_cost[k] for k in ("wall_s", "cpu_s"))
            encode_cost = {
                "wall_s": wall, "cpu_s": cpu, "cpu_pct_one_core": 100 * cpu / wall,
                "peak_rss_bytes": max(prep["peak_rss_bytes"], encode_cost["peak_rss_bytes"]),
            }
        keys = list(range(0, count, GOP)) if qlx else keyframes(clip, count, fps)
        delivery = folder / "decoded.pipe"
        with delivery.open("wb") as output:
            run(dec, stdout=output)
        recon = delivery
        planar_exact = None
        alpha10 = None
        if hdr:
            planar_exact = digest(delivery) == planar_sha
            if delivery.stat().st_size != w * h * 8 * count:
                raise ValueError("wrong planar output size")

            def alphas(path):
                return np.memmap(path, dtype="<u2", mode="r").reshape(count, 4, h, w)[:, 3]

            alpha10 = max(
                int(np.max(np.abs(a.astype(np.int32) - b))) for a, b in zip(alphas(src), alphas(delivery))
            )
            recon = folder / "decoded.raw"
            run([args.cli, "pack10", delivery, recon, w, h, fmt])
        decoded_hash = digest(recon)
        if exact and (sha != decoded_hash or planar_exact is False):
            raise ValueError(f"{family} {setting} did not meet its exact contract")
        if decoded_hash not in quality_cache:
            quality_cache[decoded_hash] = quality_summary(raw, recon, dims)
        quality = dict(quality_cache[decoded_hash])
        if alpha10:
            quality["pass"] = False
        row = {
            "family": family,
            "setting": setting,
            "bytes": clip.stat().st_size,
            "bpp": 8 * clip.stat().st_size / (w * h * count),
            "encode_s": encode_cost["wall_s"],
            "encode_process": encode_cost,
            "encode_sha256": digest(clip),
            "decoded_sha256": decoded_hash,
            "keys": keys,
            "quality": quality,
            "encoded_pixels": colors or color,
        }
        if hdr:
            row.update(planar_exact=planar_exact, planar10_alpha_peak_error=alpha10)
        if setting.endswith("perceptual"):
            row["selected_q"] = json.loads(stdout)["selected_q"]
        if qlx:
            row["core"] = json.loads(run([enc[0], "bench", clip, args.runs], capture_output=True).stdout)
        trials = [timed_decode(dec, w * h * (8 if hdr else 4), count) for _ in range(args.runs)]
        row["pipe_median"] = {
            k: statistics.median(t[k] for t in trials) if trials[0][k] is not None else None
            for k in trials[0]
        }
        row["pipe_trials"] = trials
        case["results"].append(row)
        delivery.unlink()
        if recon != delivery:
            recon.unlink()
        print(f"{name:12s} {family:10s} {setting:18s} {row['bytes']:10d} gate={quality['pass']}", flush=True)

    settings = ("fast", "playback", "compact", "dense", "q1", "q2", "q3", "q4", "perceptual")
    if args.playback_sweep:
        settings = ("playback", "playback-q1", "playback-q2", "playback-q3", "playback-q4", "playback-perceptual")
    elif args.resource_points:
        settings = ("fast", "playback", "compact", "q2", "perceptual")
    for setting in settings:
        clip = folder / f"QLX-{setting}.qlx"
        quality = setting.removeprefix("playback-")
        q = quality[1:] if quality.startswith("q") else ("perceptual" if quality == "perceptual" else "0")
        profile = "playback" if setting.startswith("playback") else (setting if setting in ("fast", "compact") else "dense")
        record(
            "QLX",
            setting,
            clip,
            [
                args.cli,
                "encode-raw",
                raw,
                clip,
                w,
                h,
                fps,
                color,
                GOP,
                q,
                profile,
            ],
            [args.cli, "decode", clip, "-"] + ([fmt] if hdr else []),
            q == "0",
            qlx=True,
        )
    if args.playback_sweep:
        return case
    measure_peers(record, name, folder, src, dims, fmt, opaque, args.apple_encoders)
    if opaque and not hdr:
        measure_aom(record, folder, raw, dims, fmt)
    return case
