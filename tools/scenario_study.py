#!/usr/bin/env python3
"""Extended game, native 4:4:4, straight-alpha, and 10-bit HDR scenario evaluation for QLX v7."""

import argparse
import hashlib
import json
import math
import os
import shutil
import statistics
import subprocess
import tempfile
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

import matplotlib
import numpy as np
from bink_study import as_windows, restore_pngs
from playback.display import Display
from playback.sequence import assess
from playback.vmaf import vmaf_1080p
from rate_study import packets
from studies.common import FF, GOP, QLX, ROOT, digest, run, timed_decode, timed_encode
from studies.corpus_analysis import compare, summarize
from studies.corpus_encoders import BITS_PER_PIXEL, measure, raw_input, rgb_metrics
from studies.scenario_sources import SCENARIOS, prepare_scenario

matplotlib.use("Agg")
import matplotlib.pyplot as plt

DEFAULT_RAD = (
    ROOT
    / ".local/activity-work/bottles/QuaLix-Benchmark/drive_c/Program Files (x86)/RADVideo/radvideo64.exe"
)
DEFAULT_WINE = [
    "/Applications/CrossOver.app/Contents/SharedSupport/CrossOver/bin/wine",
    "--bottle",
    "QuaLix-Benchmark",
]
DEFAULT_BOTTLE_PATH = ROOT / ".local/activity-work/bottles"

OPAQUE_FAMILIES = (
    "QLX VBR",
    "QLX CBR",
    "QLX lossless",
    "H.264 RGB",
    "HEVC RGB",
    "VP9 RGB",
    "AV1 RGB",
    "H.264 RGB HRD CBR",
    "AV1 420",
    "FFV1",
)
SCENARIO_TITLES = {
    "fallout4": "Fallout 4",
    "rust": "Rust",
    "witcher3": "The Witcher 3",
    "euro-truck-1280": "Euro Truck (720p)",
    "euro-truck-rgb-640": "Euro Truck (RGB Master)",
    "old-town-444": "Old Town (Native 4:4:4)",
    "in-to-tree-444": "In To Tree (Native 4:4:4)",
    "qua-opening": "QuaEngine Opening (540p)",
    "vn-dialogue": "2D VN Dialogue",
    "alpha-character-fx": "Alpha Character FX",
    "alpha-hud-ui": "Alpha HUD UI",
    "hdr-pq10-hud": "HDR10 PQ + 2-bit Alpha",
    "hdr-hlg10-hud": "HDR10 HLG + 2-bit Alpha",
}


def scenario_env():
    """Return tool build hashes matching the corpus provenance schema."""
    ff = run(["ffmpeg", "-version"], capture_output=True).stdout.decode().splitlines()
    return {
        "qlx_sha256": digest(Path(QLX)),
        "ffmpeg": ff[0],
        "ffmpeg_sha256": digest(Path(shutil.which("ffmpeg"))),
        "aomenc_sha256": digest(Path(shutil.which("aomenc"))),
    }


def _slug(family):
    return family.replace(" ", "-").replace(":", "").lower()


def _verify_qlx_v7(clip, mode, bps, frames, fps, raw_sha):
    with clip.open("rb") as f:
        if f.read(4) != b"QLX\x07":
            raise ValueError(f"expected current v7 bitstream signature in {clip}")
    sizes, _ = packets(clip, frames)
    if mode in ("vbr", "cbr"):
        budget = bps * frames // (fps * 8)
        if mode == "cbr" and (max(sizes) - min(sizes) > 1 or clip.stat().st_size != budget):
            raise ValueError(f"CBR packet pacing or total byte budget failed: {clip}")
        if mode == "vbr" and clip.stat().st_size > budget:
            raise ValueError(f"VBR budget exceeded: {clip}")
    elif mode == "lossless":
        with tempfile.TemporaryDirectory(prefix="qlxchk-") as tmp:
            dec = Path(tmp) / "dec.raw"
            run([QLX, "decode", clip, dec])
            if digest(dec) != raw_sha:
                raise ValueError(f"lossless round-trip SHA-256 mismatch: {clip}")
    return sizes


def ms_ssim_ffmpeg(ref_path, test_path, w, h, fps):
    """Measure frame-mean and min float MS-SSIM via FFmpeg libvmaf."""
    cmd = FF + [
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgba",
        "-video_size",
        f"{w}x{h}",
        "-framerate",
        str(fps),
        "-i",
        str(Path(test_path).resolve()),
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgba",
        "-video_size",
        f"{w}x{h}",
        "-framerate",
        str(fps),
        "-i",
        str(Path(ref_path).resolve()),
        "-filter_complex",
        "[0:v]format=gbrp[d];[1:v]format=gbrp[r];[d][r]libvmaf=feature=name=float_ms_ssim:n_threads=4:log_fmt=json:log_path=ms.json",
        "-f",
        "null",
        "-",
    ]
    with tempfile.TemporaryDirectory(prefix="msssim-") as tmp:
        run(cmd, cwd=tmp)
        data = json.loads((Path(tmp) / "ms.json").read_text())
        vals = [f["metrics"]["float_ms_ssim"] for f in data["frames"]]
        return sum(vals) / len(vals), min(vals)


def _decode_cmd(family, clip, hdr_color="srgb8"):
    if family.startswith("QLX"):
        return [QLX, "decode", clip, "-"]
    if "420" in family and hdr_color == "srgb8":
        if "YUVA" in family:
            return FF + [
                "-hwaccel",
                "none",
                "-threads:v",
                "1",
                "-c:v",
                "libvpx-vp9",
                "-i",
                clip,
                "-an",
                "-vf",
                "scale=in_range=tv:out_range=pc:in_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=rgba",
                "-pix_fmt",
                "rgba",
                "-threads:v",
                "1",
                "-f",
                "rawvideo",
                "-",
            ]
        return FF + [
            "-hwaccel",
            "none",
            "-threads:v",
            "1",
            "-i",
            clip,
            "-an",
            "-vf",
            "scale=in_range=tv:out_range=pc:in_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=rgba",
            "-pix_fmt",
            "rgba",
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
            "-",
        ]
    dec_vcodec = ["-c:v", "libvpx-vp9"] if family.startswith("VP9 RGBA") else []
    return FF + [
        "-hwaccel",
        "none",
        "-threads:v",
        "1",
        *dec_vcodec,
        "-i",
        clip,
        "-an",
        "-pix_fmt",
        "rgba",
        "-threads:v",
        "1",
        "-f",
        "rawvideo",
        "-",
    ]


def _serial_decode_timing(cmd, frame_bytes, frames, trials=3):
    """Run isolated serial decode timing trials and return median CPU ms/frame and RSS MiB."""
    samples = [timed_decode(cmd, frame_bytes, frames) for _ in range(trials)]
    return (
        1000.0 * statistics.median(s["cpu_s"] for s in samples) / frames,
        statistics.median(s["peak_rss_bytes"] for s in samples) / (2**20),
    )


def _seed_source_from_peer_cache(work, name, peer_cache):
    """Copy a validated raw scenario input from peer_cache into work if missing."""
    if not peer_cache:
        return
    dst_dir = work / "sources" / name
    src_dir = peer_cache / "sources" / name
    if (dst_dir / "source.json").exists() or not (src_dir / "source.json").exists():
        return
    info = json.loads((src_dir / "source.json").read_text())
    ext = "rgba" if info["color"] == "srgb8" else "raw"
    src_raw = src_dir / f"source.{ext}"
    if not src_raw.is_file() or digest(src_raw) != info["sha256"]:
        return
    dst_dir.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src_raw, dst_dir / src_raw.name)
    shutil.copy2(src_dir / "source.json", dst_dir / "source.json")


def run_opaque_point(work, raw, info, family, level, fingerprint, env, peer_cache=None):
    """Encode and score one cached opaque scenario point via corpus_encoders.measure."""
    parent = work / "points" / info["name"] / _slug(family)
    parent.mkdir(parents=True, exist_ok=True)
    final = parent / str(level)
    is_qlx = family.startswith("QLX ")
    if final.exists():
        prev = json.loads((final / "point.json").read_text())
        clips = list(final.glob("clip.*"))
        if len(clips) != 1 or digest(clips[0]) != prev.get("stream_sha256"):
            raise ValueError(f"corrupt cached clip at {final}")
        if prev["input_sha256"] != info["sha256"]:
            raise ValueError(f"stale cached point at {final}")
        if is_qlx:
            if prev.get("environment_sha256") != fingerprint:
                raise ValueError(f"stale cached QLX point at {final}")
            with clips[0].open("rb") as f:
                if f.read(4) != b"QLX\x07":
                    raise ValueError(f"stale QLX bitstream signature at {final}")
        else:
            if (prev.get("ffmpeg_sha256") and prev["ffmpeg_sha256"] != env["ffmpeg_sha256"]) or (
                prev.get("aomenc_sha256") and prev["aomenc_sha256"] != env["aomenc_sha256"]
            ):
                raise ValueError(f"peer tool hash changed for {final}")
        return False

    if not is_qlx and peer_cache:
        cached = peer_cache / "points" / info["name"] / _slug(family) / str(level)
        if (cached / "point.json").is_file():
            prev = json.loads((cached / "point.json").read_text())
            clips = list(cached.glob("clip.*"))
            tool_ok = (
                (not prev.get("ffmpeg_sha256") or prev["ffmpeg_sha256"] == env["ffmpeg_sha256"])
                and (not prev.get("aomenc_sha256") or prev["aomenc_sha256"] == env["aomenc_sha256"])
            )
            if (
                tool_ok
                and len(clips) == 1
                and prev.get("input_sha256") == info["sha256"]
                and digest(clips[0]) == prev.get("stream_sha256")
            ):
                with tempfile.TemporaryDirectory(dir=parent) as tmp:
                    stage = Path(tmp) / "stage"
                    stage.mkdir()
                    shutil.copy2(clips[0], stage / clips[0].name)
                    row = dict(
                        prev,
                        environment_sha256=fingerprint,
                        ffmpeg_sha256=env["ffmpeg_sha256"],
                        aomenc_sha256=env["aomenc_sha256"],
                    )
                    (stage / "point.json").write_text(json.dumps(row, allow_nan=False) + "\n")
                    stage.rename(final)
                return False

    with tempfile.TemporaryDirectory(dir=parent) as tmp:
        stage = Path(tmp) / "stage"
        stage.mkdir()
        row = measure(stage, raw, info, family, level)
        row["environment_sha256"] = fingerprint
        if not is_qlx:
            row["ffmpeg_sha256"] = env["ffmpeg_sha256"]
            row["aomenc_sha256"] = env["aomenc_sha256"]
        (stage / "point.json").write_text(json.dumps(row, allow_nan=False) + "\n")
        stage.rename(final)
    return True


def _wine_env(bottle_path):
    return dict(os.environ, CX_BOTTLE_PATH=str(bottle_path.resolve()), WINEDEBUG="-all")


def run_bink_opaque(work, raw, info, rad_exe, wine_cmd, bottle_path, rad_sha, peer_cache=None):
    """Encode and decode all 5 bitrate levels for Bink 2 on an opaque scenario."""
    name = info["name"]
    w, h, fps, frames = (info[k] for k in ("width", "height", "fps", "frames"))
    parent = work / "points" / name / "bink-2"
    parent.mkdir(parents=True, exist_ok=True)
    needed = range(5)
    if peer_cache:
        for lvl in needed:
            final = parent / str(lvl)
            if final.exists():
                continue
            cached = peer_cache / "points" / name / "bink-2" / str(lvl)
            src_clip = cached / "clip.bk2"
            if (cached / "point.json").is_file() and src_clip.is_file():
                row = json.loads((cached / "point.json").read_text())
                if (
                    row.get("input_sha256") == info["sha256"]
                    and row.get("rad_exe_sha256") == rad_sha
                    and digest(src_clip) == row.get("stream_sha256")
                ):
                    with tempfile.TemporaryDirectory(dir=parent) as tmp:
                        stage = Path(tmp) / "stage"
                        stage.mkdir()
                        shutil.copy2(src_clip, stage / "clip.bk2")
                        shutil.copy2(cached / "point.json", stage / "point.json")
                        stage.rename(final)
    all_cached = all((parent / str(lvl) / "point.json").exists() for lvl in needed)
    if all_cached:
        rows = []
        for lvl in needed:
            row = json.loads((parent / str(lvl) / "point.json").read_text())
            clip = parent / str(lvl) / "clip.bk2"
            if (
                row["input_sha256"] != info["sha256"]
                or row.get("rad_exe_sha256") != rad_sha
                or digest(clip) != row["stream_sha256"]
            ):
                raise ValueError(f"changed cached Bink clip: {clip}")
            rows.append(row)
        return rows

    env = _wine_env(bottle_path)
    with tempfile.TemporaryDirectory(dir=parent, prefix="bkstage-") as tmp:
        stage = Path(tmp)
        png_dir = stage / "png"
        png_dir.mkdir()
        run(
            FF
            + [
                *raw_input(raw, w, h, fps),
                "-start_number",
                0,
                "-threads:v",
                1,
                png_dir / "frame%04d.png",
            ]
        )
        check = stage / "check.rgba"
        pngs = restore_pngs(png_dir, check, frames)
        if digest(check) != info["sha256"]:
            raise ValueError(f"PNG export altered input pixels for {name}")
        check.unlink()
        lst = png_dir / "input.lst"
        lst.write_bytes(("\r\n".join(as_windows(p, wine_cmd) for p in pngs) + "\r\n").encode())

        def rad(action, src_p, dst_p, *opts):
            run(
                [
                    *wine_cmd,
                    rad_exe,
                    action,
                    as_windows(src_p, wine_cmd),
                    as_windows(dst_p, wine_cmd),
                    *opts,
                    "/O",
                    "/AutoClose",
                ],
                env=env,
                timeout=240,
            )

        rows = []
        for lvl in needed:
            final = parent / str(lvl)
            if final.exists():
                rows.append(json.loads((final / "point.json").read_text()))
                continue
            target = round(w * h * fps * BITS_PER_PIXEL[lvl] / 8)
            sub = stage / str(lvl)
            sub.mkdir()
            clip = sub / "clip.bk2"
            opts = ["/V200", f"/K{GOP}", f"/F{fps}", f"/D{target}"]
            rad("binkc", lst, clip, *opts)
            rad("binkconv", clip, sub / "frame.png")
            dec = sub / "decoded.rgba"
            dec_pngs = restore_pngs(sub, dec, frames)
            qual = rgb_metrics(raw, dec, w, h, frames, fps, sub)
            for i in range(GOP, frames, GOP):
                seek_png = sub / f"seek-{i}.png"
                rad("binkconv", clip, seek_png, f"/Include({i + 1})")
                if digest(seek_png) != digest(dec_pngs[i]):
                    raise ValueError(f"Bink seek mismatch at {name}/{lvl}/{i}")
                seek_png.unlink()
            for p in dec_pngs:
                p.unlink()
            dec.unlink()
            dest = stage / f"fin-{lvl}"
            dest.mkdir()
            clip.rename(dest / "clip.bk2")
            row = {
                "source": name,
                "family": "Bink 2",
                "level": lvl,
                "width": w,
                "height": h,
                "frames": frames,
                "target_bps": target * 8,
                "bytes": (dest / "clip.bk2").stat().st_size,
                "actual_bps": (dest / "clip.bk2").stat().st_size * 8 * fps / frames,
                "input_sha256": info["sha256"],
                "stream_sha256": digest(dest / "clip.bk2"),
                "rad_exe_sha256": rad_sha,
                "options": opts,
                **qual,
            }
            (dest / "point.json").write_text(json.dumps(row, allow_nan=False) + "\n")
            dest.rename(final)
            rows.append(row)
            print(f"Bink 2 {name} L{lvl}: {row['actual_bps']/1e6:.3f} Mb/s PSNR={row['psnr_db']:.2f}", flush=True)
        return rows


def bink_decode_to(clip, out_rgba, frames, rad_exe, wine_cmd, bottle_path, alpha=False):
    """Decode a .bk2 file via CrossOver RAD converter to tightly packed RGBA8."""
    env = _wine_env(bottle_path)
    with tempfile.TemporaryDirectory(prefix="bkdec-") as tmp:
        t = Path(tmp)
        args = [
            *wine_cmd,
            rad_exe,
            "binkconv",
            as_windows(clip, wine_cmd),
            as_windows(t / "frame.png", wine_cmd),
            *(["/Alpha"] if alpha else []),
            "/O",
            "/AutoClose",
        ]
        run(args, env=env, timeout=240)
        restore_pngs(t, out_rgba, frames)


def score_opaque_multimetric(work, name, levels, rad_exe, wine_cmd, bottle_path, peer_cache=None):
    """Evaluate MS-SSIM, 1080p VMAF NEG, worst-frame ΔE00 P95, and serial CPU decode cost."""
    src_dir = work / "sources" / name
    info = json.loads((src_dir / "source.json").read_text())
    w, h, fps, frames = (info[k] for k in ("width", "height", "fps", "frames"))
    raw = src_dir / "source.rgba"
    results = {}
    for lvl in levels:
        cache_file = work / "points" / name / f"multimetric-L{lvl}.json"
        cached_local = json.loads(cache_file.read_text()) if cache_file.exists() else {}
        cached_peer = (
            json.loads((peer_cache / "points" / name / f"multimetric-L{lvl}.json").read_text())
            if peer_cache and (peer_cache / "points" / name / f"multimetric-L{lvl}.json").is_file()
            else {}
        )
        fams = ["QLX VBR", "QLX CBR", "Bink 2", "H.264 RGB", "AV1 RGB"]
        lvl_map = {}
        missing = []
        for fam in fams:
            pt_dir = work / "points" / name / _slug(fam) / str(lvl)
            if not (pt_dir / "point.json").is_file():
                continue
            pt = json.loads((pt_dir / "point.json").read_text())
            if fam.startswith("QLX "):
                c = cached_local.get(fam)
                if (
                    c
                    and c.get("input_sha256") == info["sha256"]
                    and c.get("stream_sha256") == pt["stream_sha256"]
                ):
                    lvl_map[fam] = c
                else:
                    missing.append((fam, pt, pt_dir))
                continue

            reused = None
            for cand_src, pt_base in ((cached_local, work), (cached_peer, peer_cache)):
                c = cand_src.get(fam) if cand_src else None
                if not c or not pt_base:
                    continue
                peer_pt_file = pt_base / "points" / name / _slug(fam) / str(lvl) / "point.json"
                if not peer_pt_file.is_file():
                    continue
                peer_pt = json.loads(peer_pt_file.read_text())
                if peer_pt.get("input_sha256") != info["sha256"] or peer_pt.get("stream_sha256") != pt["stream_sha256"]:
                    continue
                if c.get("stream_sha256"):
                    if c["stream_sha256"] == pt["stream_sha256"] and c.get("input_sha256") == info["sha256"]:
                        reused = dict(c)
                        break
                elif round(peer_pt["actual_bps"] / 1e6, 3) == c.get("mbps"):
                    reused = dict(c, stream_sha256=pt["stream_sha256"], input_sha256=info["sha256"])
                    break
            if reused is not None:
                lvl_map[fam] = reused
            else:
                missing.append((fam, pt, pt_dir))

        if missing:
            with tempfile.TemporaryDirectory(dir=work / "points" / name, prefix=f"mm-L{lvl}-") as tmp:
                t = Path(tmp)
                for fam, pt, pt_dir in missing:
                    (clip,) = pt_dir.glob("clip.*")
                    dec = t / f"{_slug(fam)}.rgba"
                    if fam == "Bink 2":
                        bink_decode_to(clip, dec, frames, rad_exe, wine_cmd, bottle_path, alpha=False)
                        cpu_ms, rss_mib = None, None
                    else:
                        cmd = _decode_cmd(fam, clip)
                        with dec.open("wb") as out:
                            run(cmd, stdout=out)
                        cpu_ms, rss_mib = _serial_decode_timing(cmd, w * h * 4, frames)
                    ms_mean, ms_min = ms_ssim_ffmpeg(raw, dec, w, h, fps)
                    vmaf_res = vmaf_1080p(raw, dec, w, h, fps)
                    seq_res = assess(raw, dec, w, h, "srgb8", fps, sdr_delta_e00=True)
                    dec.unlink()
                    lvl_map[fam] = {
                        "mbps": round(pt["actual_bps"] / 1e6, 3),
                        "psnr_db": round(pt["psnr_db"], 2) if pt["psnr_db"] is not None else None,
                        "ssim": round(pt["ssim"], 4),
                        "min_ssim": round(pt["min_ssim"], 4),
                        "ms_ssim": round(ms_mean, 4),
                        "ms_ssim_min": round(ms_min, 4),
                        "vmaf_neg": round(vmaf_res["mean"], 2),
                        "de00_p95": round(seq_res["views"]["black"]["delta_e_00_worst_frame_p95"], 2),
                        "decode_cpu_ms": round(cpu_ms, 2) if cpu_ms is not None else None,
                        "decode_peak_mib": round(rss_mib, 2) if rss_mib is not None else None,
                        "stream_sha256": pt["stream_sha256"],
                        "input_sha256": info["sha256"],
                    }
        cache_file.write_text(json.dumps(lvl_map, indent=2) + "\n")
        results[str(lvl)] = lvl_map
    return results


def _srgb_matte_psnrs(raw_path, dec_path, width, height, frames):
    """Compute composited sRGB 8-bit PSNR over black and white mattes plus min/max RGB channel PSNR."""
    disp = Display("srgb8", 1000, 203)
    ref = np.memmap(raw_path, dtype=np.uint8, mode="r", shape=(frames, height, width, 4))
    tst = np.memmap(dec_path, dtype=np.uint8, mode="r", shape=(frames, height, width, 4))

    def encode_srgb(lin):
        return np.clip(
            np.where(lin <= 0.0031308, 12.92 * lin, 1.055 * (np.maximum(lin, 0.0) ** (1.0 / 2.4)) - 0.055),
            0.0,
            1.0,
        ) * 255.0

    sse_blk = sse_wht = 0.0
    for i in range(frames):
        rb, tb = encode_srgb(disp.light(ref[i], False)), encode_srgb(disp.light(tst[i], False))
        rw, tw = encode_srgb(disp.light(ref[i], True)), encode_srgb(disp.light(tst[i], True))
        sse_blk += float(np.square(rb - tb).sum())
        sse_wht += float(np.square(rw - tw).sum())
    denom = frames * height * width * 3 * (255.0**2)
    return (
        None if sse_blk == 0 else 10.0 * math.log10(denom / sse_blk),
        None if sse_wht == 0 else 10.0 * math.log10(denom / sse_wht),
    )


def score_straight_alpha(raw, dec, w, h, fps):
    """Assess straight-alpha quality on both black and white mattes + alpha fidelity."""
    seq = assess(raw, dec, w, h, "srgb8", fps, sdr_delta_e00=True)
    blk_psnr, wht_psnr = _srgb_matte_psnrs(raw, dec, w, h, seq["clip_frames"])
    vb, vw = seq["views"]["black"], seq["views"]["white"]
    return {
        "exact": seq["bit_exact_on_scored_slots"],
        "packed_psnr_db": round(seq["rgb_psnr_db"], 2) if seq["rgb_psnr_db"] is not None else None,
        "black_psnr_db": round(blk_psnr, 2) if blk_psnr is not None else None,
        "white_psnr_db": round(wht_psnr, 2) if wht_psnr is not None else None,
        "worst_matte_psnr_db": (
            None if (blk_psnr is None or wht_psnr is None) else round(min(blk_psnr, wht_psnr), 2)
        ),
        "black_ssim": round(vb["ssim_mean"], 4),
        "white_ssim": round(vw["ssim_mean"], 4),
        "worst_matte_ssim": round(min(vb["ssim_mean"], vw["ssim_mean"]), 4),
        "worst_frame_ssim": round(min(vb["ssim_worst"], vw["ssim_worst"]), 4),
        "black_de00_p95": round(vb["delta_e_00_worst_frame_p95"], 2),
        "white_de00_p95": round(vw["delta_e_00_worst_frame_p95"], 2),
        "worst_matte_de00_p95": round(
            max(vb["delta_e_00_worst_frame_p95"], vw["delta_e_00_worst_frame_p95"]), 2
        ),
        "temporal_worst_rms": round(
            max(vb["temporal_worst_rms"], vw["temporal_worst_rms"]), 4
        ),
        "alpha_peak_error": seq["alpha_peak_error"],
    }


def _encode_qlx_or_floor(raw, clip, w, h, fps, color, frames, raw_sha, mode, bps, opts, skipped_floor, tag):
    """Encode one QLX v7 point or record a clean below-exact-alpha-floor skip."""
    try:
        enc_cost, _ = timed_encode(
            [QLX, "encode-raw", raw, clip, w, h, fps, color, "--key-interval", GOP, "--profile", "compact", *opts]
        )
    except subprocess.CalledProcessError as exc:
        floor_msgs = (
            b"bitrate budget cannot preserve the required picture and alpha data",
            b"frame budget cannot encode a key picture or its exact alpha",
        )
        if mode in ("vbr", "cbr") and exc.stderr and any(m in exc.stderr for m in floor_msgs):
            if clip.exists():
                clip.unlink()
            skipped_floor.append(
                {"mode": mode, "target_bps": bps, "reason": "below_exact_alpha_floor"}
            )
            print(f"[{tag}] skipped (below exact-alpha floor)", flush=True)
            return None
        raise
    _verify_qlx_v7(clip, mode, bps, frames, fps, raw_sha)
    return enc_cost


def _load_verified_peer_rows(peer_cache, sub_dir, json_name, name, raw_sha, dst_pts_root):
    """Copy and return verified non-QLX peer rows from peer_cache if all clip hashes match."""
    if not peer_cache:
        return None
    cached_json = peer_cache / json_name
    if not cached_json.is_file():
        return None
    cached = json.loads(cached_json.read_text())
    if cached.get("info", {}).get("sha256") != raw_sha:
        return None
    peer_rows = [r for r in cached.get("points", []) if not r["family"].startswith("QLX ")]
    if not peer_rows:
        return None
    src_root = peer_cache / sub_dir / name
    copies = []
    for r in peer_rows:
        sdir = src_root / _slug(r["family"]) / r["setting"]
        clips = list(sdir.glob("clip.*")) if sdir.is_dir() else []
        if len(clips) != 1 or digest(clips[0]) != r.get("stream_sha256"):
            return None
        copies.append((clips[0], dst_pts_root / _slug(r["family"]) / r["setting"] / clips[0].name))
    for src, dst in copies:
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
    return peer_rows


def run_alpha_scenario(work, name, rad_exe, wine_cmd, bottle_path, peer_cache=None):
    """Run all straight-alpha codecs on one alpha scenario and cache results."""
    out_file = work / f"alpha-{name}.json"
    if out_file.exists():
        cached = json.loads(out_file.read_text())
        if cached.get("qlx_sha256") == digest(Path(QLX)):
            return cached
    _seed_source_from_peer_cache(work, name, peer_cache)
    raw, info = prepare_scenario(work, name)
    w, h, fps, frames = (info[k] for k in ("width", "height", "fps", "frames"))
    pts_root = work / "alpha-points" / name
    pts_root.mkdir(parents=True, exist_ok=True)
    rows = []

    def record_point(family, label, clip, dec_cmd, encode_cpu_ms, is_bink=False):
        with tempfile.TemporaryDirectory(dir=pts_root, prefix="dec-") as tmp:
            dec = Path(tmp) / "decoded.rgba"
            if is_bink:
                bink_decode_to(clip, dec, frames, rad_exe, wine_cmd, bottle_path, alpha=True)
                dec_cpu_ms, dec_rss = None, None
            else:
                with dec.open("wb") as out:
                    run(dec_cmd, stdout=out)
                dec_cpu_ms, dec_rss = _serial_decode_timing(dec_cmd, w * h * 4, frames)
            qual = score_straight_alpha(raw, dec, w, h, fps)
        size = clip.stat().st_size
        row = {
            "source": name,
            "family": family,
            "setting": label,
            "bytes": size,
            "actual_bps": size * 8 * fps / frames,
            "mbps": round(size * 8 * fps / frames / 1e6, 3),
            "encode_cpu_ms": round(encode_cpu_ms, 2) if encode_cpu_ms is not None else None,
            "decode_cpu_ms": round(dec_cpu_ms, 2) if dec_cpu_ms is not None else None,
            "decode_peak_mib": round(dec_rss, 2) if dec_rss is not None else None,
            "stream_sha256": digest(clip),
            **qual,
        }
        rows.append(row)
        print(
            f"[alpha {name}] {family:14s} {label:10s}: {row['mbps']:6.3f} Mb/s "
            f"wPSNR={row['worst_matte_psnr_db']} wSSIM={row['worst_matte_ssim']:.4f} "
            f"dE00={row['worst_matte_de00_p95']} A_err={row['alpha_peak_error']}",
            flush=True,
        )

    # 1. QLX v7: lossless, perceptual, VBR (0.5/1/2/4/8 Mb/s), CBR (1/2/4/8 Mb/s)
    skipped_floor = []
    qlx_jobs = [
        ("QLX lossless", "lossless", "lossless", None, []),
        ("QLX perceptual", "perceptual", "perceptual", None, ["--quality", "perceptual"]),
        *[("QLX VBR", f"{r//1000}k", "vbr", r, ["--vbr", r]) for r in (500_000, 1_000_000, 2_000_000, 4_000_000, 8_000_000)],
        *[("QLX CBR", f"{r//1000}k", "cbr", r, ["--cbr", r]) for r in (1_000_000, 2_000_000, 4_000_000, 8_000_000)],
    ]
    for fam, lbl, mode, bps, opts in qlx_jobs:
        d = pts_root / _slug(fam) / lbl
        d.mkdir(parents=True, exist_ok=True)
        clip = d / "clip.qlx"
        if clip.exists():
            clip.unlink()
        enc_cost = _encode_qlx_or_floor(
            raw, clip, w, h, fps, "srgb8", frames, info["sha256"], mode, bps, opts, skipped_floor, f"alpha {name} {fam} {lbl}"
        )
        if enc_cost is None:
            continue
        record_point(fam, lbl, clip, [QLX, "decode", clip, "-"], enc_cost["cpu_s"] * 1000 / frames)

    cached_peers = _load_verified_peer_rows(
        peer_cache, "alpha-points", f"alpha-{name}.json", name, info["sha256"], pts_root
    )
    if cached_peers is not None:
        rows.extend(cached_peers)
    else:
        # 2. Bink 2 Alpha (/V200 /Alpha /K24 /F24)
        env = _wine_env(bottle_path)
        with tempfile.TemporaryDirectory(dir=pts_root, prefix="bka-") as tmp:
            stage = Path(tmp)
            png_dir = stage / "src"
            png_dir.mkdir()
            run(FF + [*raw_input(raw, w, h, fps), "-start_number", 0, "-threads:v", 1, png_dir / "frame%04d.png"])
            chk = stage / "check.rgba"
            pngs = restore_pngs(png_dir, chk, frames)
            if digest(chk) != info["sha256"]:
                raise ValueError("PNG roundtrip changed alpha source")
            chk.unlink()
            lst = png_dir / "in.lst"
            lst.write_bytes(("\r\n".join(as_windows(p, wine_cmd) for p in pngs) + "\r\n").encode())
            for lbl, dflag in [
                ("auto", []),
                ("500k", ["/D62500"]),
                ("1000k", ["/D125000"]),
                ("2000k", ["/D250000"]),
                ("4000k", ["/D500000"]),
                ("8000k", ["/D1000000"]),
            ]:
                bd = pts_root / "bink-2-alpha" / lbl
                bd.mkdir(parents=True, exist_ok=True)
                clip = bd / "clip.bk2"
                if clip.exists():
                    clip.unlink()
                run(
                    [
                        *wine_cmd,
                        rad_exe,
                        "binkc",
                        as_windows(lst, wine_cmd),
                        as_windows(clip, wine_cmd),
                        "/V200",
                        "/Alpha",
                        f"/K{GOP}",
                        f"/F{fps}",
                        *dflag,
                        "/O",
                        "/AutoClose",
                    ],
                    env=env,
                    timeout=240,
                )
                record_point("Bink 2 Alpha", lbl, clip, None, None, is_bink=True)

        # 3. FFmpeg alpha codecs: VP9 RGBA, VP9 YUVA 4:2:0, ProRes 4444, FFV1, QTRLE
        ff_jobs = [
            ("VP9 RGBA", "lossless", "clip.mkv", ["-pix_fmt", "gbrap", "-c:v", "libvpx-vp9", "-strict", "experimental", "-lossless", 1, "-b:v", 0, "-deadline", "good", "-cpu-used", 3, "-lag-in-frames", 0, "-auto-alt-ref", 0]),
            *[("VP9 RGBA", f"cq{cq}", "clip.mkv", ["-pix_fmt", "gbrap", "-c:v", "libvpx-vp9", "-strict", "experimental", "-b:v", 0, "-crf", cq, "-deadline", "good", "-cpu-used", 3, "-lag-in-frames", 0, "-auto-alt-ref", 0]) for cq in (40, 28, 16)],
            *[("VP9 YUVA 420", f"cq{cq}", "clip.mkv", ["-vf", "scale=in_range=pc:out_range=tv:out_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=yuva420p", "-colorspace", "bt709", "-color_range", "tv", "-c:v", "libvpx-vp9", "-b:v", 0, "-crf", cq, "-deadline", "good", "-cpu-used", 3, "-lag-in-frames", 0, "-auto-alt-ref", 0]) for cq in (40, 28, 16)],
            ("ProRes 4444", "4444", "clip.mov", ["-vf", "scale=in_range=pc:out_range=tv:out_color_matrix=bt709:flags=accurate_rnd+full_chroma_int,format=yuva444p10le", "-c:v", "prores_ks", "-profile:v", "4444", "-alpha_bits", 16, "-pix_fmt", "yuva444p10le"]),
            ("FFV1", "level3", "clip.mkv", ["-pix_fmt", "bgra", "-c:v", "ffv1", "-level", 3]),
            ("QTRLE", "rle", "clip.mov", ["-pix_fmt", "argb", "-c:v", "qtrle"]),
        ]
        for fam, lbl, fname, opts in ff_jobs:
            d = pts_root / _slug(fam) / lbl
            d.mkdir(parents=True, exist_ok=True)
            clip = d / fname
            if clip.exists():
                clip.unlink()
            enc_cost, _ = timed_encode(
                FF
                + [
                    "-y",
                    *raw_input(raw, w, h, fps),
                    "-an",
                    *opts,
                    "-g",
                    GOP,
                    "-color_primaries",
                    "bt709",
                    "-color_trc",
                    "iec61966-2-1",
                    "-threads:v",
                    1,
                    clip,
                ]
            )
            record_point(fam, lbl, clip, _decode_cmd(fam, clip), enc_cost["cpu_s"] * 1000 / frames)

    out = {
        "source": name,
        "info": info,
        "qlx_sha256": digest(Path(QLX)),
        "skipped_below_alpha_floor": skipped_floor,
        "points": rows,
    }
    out_file.write_text(json.dumps(out, indent=2, allow_nan=False) + "\n")
    return out


def run_hdr_scenario(work, name, peer_cache=None):
    """Run 10-bit PQ/HLG + 2-bit alpha codecs and score delta_e_itp and alpha fidelity."""
    out_file = work / f"hdr-{name}.json"
    if out_file.exists():
        cached = json.loads(out_file.read_text())
        if cached.get("qlx_sha256") == digest(Path(QLX)):
            return cached
    _seed_source_from_peer_cache(work, name, peer_cache)
    raw, info = prepare_scenario(work, name)
    w, h, fps, frames, color = (info[k] for k in ("width", "height", "fps", "frames", "color"))
    trc = "smpte2084" if color == "pq10" else "arib-std-b67"
    pts_root = work / "hdr-points" / name
    pts_root.mkdir(parents=True, exist_ok=True)
    rows = []

    def score_packed(dec_raw):
        seq = assess(raw, dec_raw, w, h, color, fps)
        vb, vw = seq["views"]["black"], seq["views"]["white"]
        return {
            "exact": seq["bit_exact_on_scored_slots"],
            "rgb_psnr_db": round(seq["rgb_psnr_db"], 2) if seq["rgb_psnr_db"] is not None else None,
            "black_ssim": round(vb["ssim_mean"], 4),
            "white_ssim": round(vw["ssim_mean"], 4),
            "black_deitp_p95": round(vb["delta_e_itp_worst_frame_p95"], 2),
            "white_deitp_p95": round(vw["delta_e_itp_worst_frame_p95"], 2),
            "worst_matte_deitp_p95": round(
                max(vb["delta_e_itp_worst_frame_p95"], vw["delta_e_itp_worst_frame_p95"]), 2
            ),
            "alpha_peak_error": seq["alpha_peak_error"],
        }

    # 1. QLX v7: lossless, perceptual, VBR (1/2/4M), CBR (2M)
    skipped_floor = []
    qlx_jobs = [
        ("QLX lossless", "lossless", "lossless", None, []),
        ("QLX perceptual", "perceptual", "perceptual", None, ["--quality", "perceptual"]),
        *[("QLX VBR", f"{r//1000}k", "vbr", r, ["--vbr", r]) for r in (1_000_000, 2_000_000, 4_000_000)],
        ("QLX CBR", "2000k", "cbr", 2_000_000, ["--cbr", 2_000_000]),
    ]
    for fam, lbl, mode, bps, opts in qlx_jobs:
        d = pts_root / _slug(fam) / lbl
        d.mkdir(parents=True, exist_ok=True)
        clip = d / "clip.qlx"
        if clip.exists():
            clip.unlink()
        enc_cost = _encode_qlx_or_floor(
            raw, clip, w, h, fps, color, frames, info["sha256"], mode, bps, opts, skipped_floor, f"hdr {name} {fam} {lbl}"
        )
        if enc_cost is None:
            continue
        cmd = [QLX, "decode", clip, "-"]
        dec_cpu, dec_rss = _serial_decode_timing(cmd, w * h * 4, frames)
        with tempfile.TemporaryDirectory(dir=d) as tmp:
            dec = Path(tmp) / "dec.raw"
            with dec.open("wb") as out:
                run(cmd, stdout=out)
            qual = score_packed(dec)
        sz = clip.stat().st_size
        rows.append({
            "source": name,
            "family": fam,
            "setting": lbl,
            "bytes": sz,
            "actual_bps": sz * 8 * fps / frames,
            "mbps": round(sz * 8 * fps / frames / 1e6, 3),
            "encode_cpu_ms": round(enc_cost["cpu_s"] * 1000 / frames, 2),
            "decode_cpu_ms": round(dec_cpu, 2),
            "decode_peak_mib": round(dec_rss, 2),
            "stream_sha256": digest(clip),
            **qual,
        })

    cached_peers = _load_verified_peer_rows(
        peer_cache, "hdr-points", f"hdr-{name}.json", name, info["sha256"], pts_root
    )
    if cached_peers is not None:
        rows.extend(cached_peers)
    else:
        # 2. FFmpeg 10-bit planar interchange (VP9 10-bit RGBA, ProRes 4444, FFV1, HEVC 420, AV1 420)
        with tempfile.TemporaryDirectory(dir=pts_root, prefix="hdrsrc-") as tmp:
            t = Path(tmp)
            pa = t / "src_rgba.planes"
            p3 = t / "src_rgb.planes"
            run([QLX, "unpack10", raw, pa, w, h, "gbrap10le"])
            run([QLX, "unpack10", raw, p3, w, h, "gbrp10le"])

            ff_hdr_jobs = [
                ("VP9 10-bit RGBA", "lossless", "clip.mkv", pa, "gbrap10le", "gbrap10le", ["-c:v", "libvpx-vp9", "-strict", "experimental", "-lossless", 1, "-b:v", 0, "-deadline", "good", "-cpu-used", 3, "-lag-in-frames", 0, "-auto-alt-ref", 0, "-color_range", "pc", "-colorspace", "rgb"], [], True),
                *[("VP9 10-bit RGBA", f"cq{cq}", "clip.mkv", pa, "gbrap10le", "gbrap10le", ["-c:v", "libvpx-vp9", "-strict", "experimental", "-b:v", 0, "-crf", cq, "-deadline", "good", "-cpu-used", 3, "-lag-in-frames", 0, "-auto-alt-ref", 0, "-color_range", "pc", "-colorspace", "rgb"], [], True) for cq in (32, 16)],
                ("ProRes 4444", "4444", "clip.mov", pa, "gbrap10le", "yuva444p10le", ["-vf", "scale=in_range=pc:out_range=tv:out_color_matrix=bt2020:flags=accurate_rnd+full_chroma_int,format=yuva444p10le", "-c:v", "prores_ks", "-profile:v", "4444", "-alpha_bits", 16, "-pix_fmt", "yuva444p10le", "-colorspace", "bt2020nc", "-color_range", "tv"], ["-vf", "scale=in_range=tv:out_range=pc:in_color_matrix=bt2020:flags=accurate_rnd+full_chroma_int,format=gbrap10le"], True),
                ("FFV1 10-bit", "level3", "clip.mkv", pa, "gbrap10le", "gbrap10le", ["-c:v", "ffv1", "-level", 3, "-color_range", "pc", "-colorspace", "rgb"], [], True),
                *[("HEVC 420 10-bit", f"crf{crf}", "clip.mkv", p3, "gbrp10le", "yuv420p10le", ["-vf", "scale=in_range=pc:out_range=tv:out_color_matrix=bt2020:flags=accurate_rnd+full_chroma_int,format=yuv420p10le", "-c:v", "libx265", "-preset", "medium", "-crf", crf, "-x265-params", f"log-level=error:pools=none:frame-threads=1:scenecut=0:open-gop=0:keyint={GOP}", "-colorspace", "bt2020nc", "-color_range", "tv"], ["-vf", "scale=in_range=tv:out_range=pc:in_color_matrix=bt2020:flags=accurate_rnd+full_chroma_int,format=gbrp10le"], False) for crf in (30, 22, 14)],
                *[("AV1 420 10-bit", f"crf{crf}", "clip.mkv", p3, "gbrp10le", "yuv420p10le", ["-vf", "scale=in_range=pc:out_range=tv:out_color_matrix=bt2020:flags=accurate_rnd+full_chroma_int,format=yuv420p10le", "-c:v", "libsvtav1", "-preset", 6, "-crf", crf, "-svtav1-params", "lp=1", "-colorspace", "bt2020nc", "-color_range", "tv"], ["-vf", "scale=in_range=tv:out_range=pc:in_color_matrix=bt2020:flags=accurate_rnd+full_chroma_int,format=gbrp10le"], False) for crf in (36, 26, 16)],
            ]
            for fam, lbl, fname, in_planes, in_fmt, _enc_pix, enc_opts, dec_vf, has_alpha in ff_hdr_jobs:
                d = pts_root / _slug(fam) / lbl
                d.mkdir(parents=True, exist_ok=True)
                clip = d / fname
                if clip.exists():
                    clip.unlink()
                enc_cost, _ = timed_encode(
                    FF
                    + [
                        "-y",
                        "-f",
                        "rawvideo",
                        "-pix_fmt",
                        in_fmt,
                        "-s",
                        f"{w}x{h}",
                        "-framerate",
                        fps,
                        "-i",
                        in_planes,
                        "-an",
                        *enc_opts,
                        "-g",
                        GOP,
                        "-color_primaries",
                        "bt2020",
                        "-color_trc",
                        trc,
                        "-threads:v",
                        1,
                        clip,
                    ]
                )
                dec_vcodec = ["-c:v", "libvpx-vp9"] if fam.startswith("VP9") else []
                dec_cmd = FF + [
                    "-hwaccel",
                    "none",
                    "-threads:v",
                    1,
                    *dec_vcodec,
                    "-i",
                    clip,
                    "-an",
                    *dec_vf,
                    "-pix_fmt",
                    in_fmt,
                    "-threads:v",
                    1,
                    "-f",
                    "rawvideo",
                    "-",
                ]
                plane_frame_bytes = w * h * (8 if has_alpha else 6)
                dec_cpu, dec_rss = _serial_decode_timing(dec_cmd, plane_frame_bytes, frames)
                out_planes = t / "dec.planes"
                dec_packed = t / "dec.raw"
                for tmpf in (out_planes, dec_packed):
                    if tmpf.exists():
                        tmpf.unlink()
                with out_planes.open("wb") as out:
                    run(dec_cmd, stdout=out)
                run([QLX, "pack10", out_planes, dec_packed, w, h, in_fmt])
                qual = score_packed(dec_packed)
                sz = clip.stat().st_size
                rows.append({
                    "source": name,
                    "family": fam,
                    "setting": lbl,
                    "bytes": sz,
                    "actual_bps": sz * 8 * fps / frames,
                    "mbps": round(sz * 8 * fps / frames / 1e6, 3),
                    "encode_cpu_ms": round(enc_cost["cpu_s"] * 1000 / frames, 2),
                    "decode_cpu_ms": round(dec_cpu, 2),
                    "decode_peak_mib": round(dec_rss, 2),
                    "stream_sha256": digest(clip),
                    **qual,
                })

    for r in rows:
        print(
            f"[hdr {name}] {r['family']:16s} {r['setting']:10s}: {r['mbps']:6.3f} Mb/s "
            f"PSNR10={r['rgb_psnr_db']} dEITP={r['worst_matte_deitp_p95']} A_err={r['alpha_peak_error']}",
            flush=True,
        )
    out = {
        "source": name,
        "info": info,
        "qlx_sha256": digest(Path(QLX)),
        "skipped_below_alpha_floor": skipped_floor,
        "points": rows,
    }
    out_file.write_text(json.dumps(out, indent=2, allow_nan=False) + "\n")
    return out


def plot_scenarios(report, dest):
    """Render 4-panel summary figure for all new game, 4:4:4, alpha, and HDR scenarios."""
    fig = plt.figure(figsize=(15.0, 9.6))
    gs = fig.add_gridspec(2, 2, width_ratios=[1.05, 1.0], height_ratios=[1.05, 1.0], hspace=0.36, wspace=0.50)
    ax_twitch = fig.add_subplot(gs[0, 0])
    ax_diag = fig.add_subplot(gs[0, 1])
    ax_alpha = fig.add_subplot(gs[1, 0])
    ax_hdr = fig.add_subplot(gs[1, 1])

    # Panel A: 10 Twitch Games BD-rate (% at equal RGB PSNR)
    games_10 = report["twitch_10_games"]
    g_names = [g["title"] for g in games_10]
    y_pos = np.arange(len(g_names))
    peers = [
        ("bink2_psnr_bd", "vs Bink 2", "#c84b31"),
        ("av1_rgb_psnr_bd", "vs AV1 RGB", "#8d5b9d"),
        ("h264_rgb_psnr_bd", "vs H.264 RGB", "#4276aa"),
    ]
    for k, (key, lbl, col) in enumerate(peers):
        pts = [(i, g[key]) for i, g in enumerate(games_10) if g.get(key) is not None]
        ax_twitch.scatter(
            [v for _, v in pts],
            [i + (k - 1) * 0.22 for i, _ in pts],
            s=36,
            color=col,
            label=lbl,
            edgecolors="white",
            linewidths=0.5,
        )
    ax_twitch.axvline(0, color="#495057", lw=0.9)
    ax_twitch.axhline(6.5, color="#868e96", lw=0.9, ls="--")
    ax_twitch.set_yticks(y_pos, g_names)
    ax_twitch.invert_yaxis()
    ax_twitch.grid(axis="x", color="#e9ecef", lw=0.8)
    ax_twitch.set_axisbelow(True)
    ax_twitch.spines[["top", "right", "left"]].set_visible(False)
    ax_twitch.set_xlabel("Complete-file BD-rate (%) at equal RGB PSNR (negative = QLX v7 smaller)")
    ax_twitch.set_title("A. All 10 Twitch Games (3 blind below dashed line)", loc="left", fontweight="bold", fontsize=11)
    ax_twitch.legend(loc="lower left", frameon=True, framealpha=0.92, fontsize=8.5)
    hs_idx = next((i for i, g in enumerate(games_10) if g["id"] == "hearthstone"), None)
    if hs_idx is not None:
        ax_twitch.text(-2, hs_idx - 0.20, "Bink 2 below overlap (no PSNR overlap)", fontsize=7.5, color="#c84b31", ha="right")

    # Panel B: Diagnostics & Native 4:4:4 / Game Cutscenes
    diag_specs = [
        ("euro-truck-640", "Euro Truck 4:2:0 640p"),
        ("euro-truck-rgb-640", "Euro Truck RGB Master"),
        ("euro-truck-1280", "Euro Truck 720p"),
        ("old-town-640", "Old Town 4:2:0 640p"),
        ("old-town-444", "Old Town Native 4:4:4"),
        ("in-to-tree-444", "In To Tree Native 4:4:4"),
        ("qua-opening", "QuaEngine Opening 540p"),
        ("vn-dialogue", "2D VN Dialogue"),
    ]
    d_rows = report["diag_and_444_summary"]
    d_keys = [k for k, _ in diag_specs if k in d_rows]
    d_labels = [lbl for k, lbl in diag_specs if k in d_rows]
    for k, (field, lbl, col) in enumerate(peers):
        pts = [(i, d_rows[cid][field]) for i, cid in enumerate(d_keys) if d_rows[cid].get(field) is not None]
        ax_diag.scatter(
            [v for _, v in pts],
            [i + (k - 1) * 0.22 for i, _ in pts],
            s=36,
            color=col,
            label=lbl,
            edgecolors="white",
            linewidths=0.5,
        )
    ax_diag.axvline(0, color="#495057", lw=0.9)
    ax_diag.axhline(2.5, color="#adb5bd", lw=0.8, ls=":")
    ax_diag.set_yticks(range(len(d_keys)), d_labels)
    ax_diag.invert_yaxis()
    ax_diag.grid(axis="x", color="#e9ecef", lw=0.8)
    ax_diag.set_axisbelow(True)
    ax_diag.spines[["top", "right", "left"]].set_visible(False)
    ax_diag.set_xlabel("Complete-file BD-rate (%) at equal RGB PSNR")
    ax_diag.set_title("B. Diagnostics, Native 4:4:4 & Game Cutscenes", loc="left", fontweight="bold", fontsize=11)
    ax_diag.legend(loc="lower right", frameon=True, framealpha=0.92, fontsize=8.5)

    # Panel C: Straight-Alpha Overlay (alpha-character-fx)
    alpha_pts = report["alpha_scenarios"]["alpha-character-fx"]["points"]
    alpha_styles = [
        ("QLX VBR", "#107567", "o", "-"),
        ("QLX CBR", "#68849c", "s", "--"),
        ("Bink 2 Alpha", "#c84b31", "^", "-"),
        ("VP9 RGBA", "#8d5b9d", "D", "-"),
        ("VP9 YUVA 420", "#bd6727", "v", "-."),
    ]
    for fam, col, mk, ls in alpha_styles:
        sub = sorted([p for p in alpha_pts if p["family"] == fam], key=lambda x: x["mbps"])
        if sub:
            ax_alpha.plot(
                [p["mbps"] for p in sub],
                [-10 * math.log10(max(1 - p["worst_matte_ssim"], 1e-5)) for p in sub],
                marker=mk,
                linestyle=ls,
                color=col,
                label=f"{fam} (max A err={max(p['alpha_peak_error'] for p in sub)})",
                lw=1.6,
                ms=5.5,
            )
    for fam, col, mk in [("QLX perceptual", "#2b8a3e", "^"), ("QLX lossless", "#0b4f45", "*"), ("ProRes 4444", "#4276aa", "P")]:
        sub = [p for p in alpha_pts if p["family"] == fam]
        for p in sub:
            ax_alpha.scatter(
                [p["mbps"]],
                [-10 * math.log10(max(1 - p["worst_matte_ssim"], 1e-5))],
                color=col,
                marker=mk,
                s=75 if mk == "*" else 55,
                label=f"{fam} ({p['mbps']:.2f} Mb/s, A err={p['alpha_peak_error']})",
                zorder=5,
            )
    ax_alpha.set_xscale("log")
    ax_alpha.set_ylim(12, 54)
    ax_alpha.grid(True, which="both", color="#e9ecef", lw=0.7)
    ax_alpha.spines[["top", "right"]].set_visible(False)
    ax_alpha.set_xlabel("Complete-file bitrate (Mb/s, log scale)")
    ax_alpha.set_ylabel("Worst-matte SSIM (dB, −10 log10(1−SSIM))")
    ax_alpha.set_title("C. Straight-Alpha Character FX (black & white mattes)", loc="left", fontweight="bold", fontsize=11)
    ax_alpha.legend(loc="upper left", frameon=True, framealpha=0.92, fontsize=7.6)

    # Panel D: 10-bit HDR PQ + 2-bit Alpha (hdr-pq10-hud)
    hdr_pts = report["hdr_scenarios"]["hdr-pq10-hud"]["points"]
    for fam, col, mk, ls in [
        ("QLX VBR", "#107567", "o", "-"),
        ("VP9 10-bit RGBA", "#8d5b9d", "D", "-"),
    ]:
        sub = sorted([p for p in hdr_pts if p["family"] == fam and p["rgb_psnr_db"] is not None], key=lambda x: x["mbps"])
        if sub:
            ax_hdr.plot(
                [p["mbps"] for p in sub],
                [p["worst_matte_deitp_p95"] for p in sub],
                marker=mk,
                linestyle=ls,
                color=col,
                label=f"{fam} (A err={max(p['alpha_peak_error'] for p in sub)})",
                lw=1.6,
                ms=5.5,
            )
    for fam, col, mk in [("QLX CBR", "#68849c", "s"), ("QLX perceptual", "#2b8a3e", "^"), ("ProRes 4444", "#4276aa", "P")]:
        for p in [r for r in hdr_pts if r["family"] == fam]:
            ax_hdr.scatter(
                [p["mbps"]],
                [p["worst_matte_deitp_p95"]],
                color=col,
                marker=mk,
                s=65,
                label=f"{fam} ({p['mbps']:.2f} Mb/s, ΔEITP={p['worst_matte_deitp_p95']}, A={p['alpha_peak_error']})",
                zorder=5,
            )
    ax_hdr.set_xscale("log")
    ax_hdr.grid(True, which="both", color="#e9ecef", lw=0.7)
    ax_hdr.spines[["top", "right"]].set_visible(False)
    ax_hdr.set_xlabel("Complete-file bitrate (Mb/s, log scale)")
    ax_hdr.set_ylabel("Worst-matte ΔEITP P95 (lower is better)")
    ax_hdr.set_title("D. 10-bit PQ + 2-bit Alpha HUD (lower ΔEITP = better)", loc="left", fontweight="bold", fontsize=11)
    ax_hdr.legend(loc="upper right", frameon=True, framealpha=0.92, fontsize=7.6)

    fig.suptitle(
        "QuaLix v7 Extended Game, Native 4:4:4, Alpha & 10-bit HDR Scenarios",
        x=0.05,
        ha="left",
        fontsize=15.5,
        fontweight="bold",
    )
    fig.subplots_adjust(top=0.90, bottom=0.07, left=0.11, right=0.98)
    fig.savefig(dest, dpi=150)
    plt.close(fig)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("work", type=Path)
    parser.add_argument("--rad-exe", type=Path, default=DEFAULT_RAD)
    parser.add_argument("--wine", type=json.loads, default=DEFAULT_WINE)
    parser.add_argument("--bottle-path", type=Path, default=DEFAULT_BOTTLE_PATH)
    parser.add_argument("--peer-cache", type=Path, default=None)
    parser.add_argument(
        "--corpus-report", type=Path, default=ROOT / "benchmarks/m5-max-corpus-v7.json"
    )
    parser.add_argument(
        "--output-json", type=Path, default=ROOT / "benchmarks/m5-max-scenarios-v7.json"
    )
    parser.add_argument(
        "--output-plot", type=Path, default=ROOT / "benchmarks/game-scenarios-v7.png"
    )
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--only-cases", nargs="+", choices=SCENARIOS)
    parser.add_argument("--prepare-only", action="store_true")
    args = parser.parse_args()

    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    peer_cache = args.peer_cache.resolve() if args.peer_cache else None
    env = scenario_env()
    fingerprint = hashlib.sha256(json.dumps(env, sort_keys=True).encode()).hexdigest()
    rad_sha = digest(args.rad_exe)

    selected = args.only_cases or list(SCENARIOS)
    prepared = {}
    def _prep(name):
        _seed_source_from_peer_cache(work, name, peer_cache)
        return prepare_scenario(work, name)

    with ThreadPoolExecutor(min(args.jobs, 4)) as pool:
        futs = {pool.submit(_prep, name): name for name in selected}
        for fut in as_completed(futs):
            name = futs[fut]
            prepared[name] = fut.result()
            print(f"Prepared {name}: {prepared[name][1]['width']}x{prepared[name][1]['height']}@{prepared[name][1]['frames']}f ({prepared[name][1]['color']})", flush=True)

    if args.prepare_only:
        return

    opaque_names = [n for n in selected if SCENARIOS[n]["group"] in ("game", "diagnostic", "native444", "cutscene")]
    alpha_names = [n for n in selected if SCENARIOS[n]["group"] == "alpha"]
    hdr_names = [n for n in selected if SCENARIOS[n]["group"] == "hdr"]

    # Run all FFmpeg / aomenc / QLX opaque points in parallel, then Bink 2 serially.
    jobs = []
    for name in opaque_names:
        raw, info = prepared[name]
        for fam in OPAQUE_FAMILIES:
            lvls = [0] if fam in ("QLX lossless", "FFV1") else range(5)
            for lvl in lvls:
                jobs.append((raw, info, fam, lvl))
    failed = []
    done_new = 0
    with ThreadPoolExecutor(args.jobs) as pool:
        tasks = {
            pool.submit(run_opaque_point, work, raw, info, fam, lvl, fingerprint, env, peer_cache): (info["name"], fam, lvl)
            for raw, info, fam, lvl in jobs
        }
        for fut in as_completed(tasks):
            case = tasks[fut]
            try:
                if fut.result():
                    done_new += 1
                    if done_new % 15 == 0:
                        print(f"[opaque] {done_new} new points; latest {case}", flush=True)
            except (
                OSError,
                ValueError,
                RuntimeError,
                AssertionError,
                subprocess.SubprocessError,
            ) as exc:
                print(f"FAILED opaque {case}: {exc}", flush=True)
                failed.append(case)
    if failed:
        raise SystemExit(1)

    opaque_bink = {}
    for name in opaque_names:
        raw, info = prepared[name]
        opaque_bink[name] = run_bink_opaque(
            work, raw, info, args.rad_exe, args.wine, args.bottle_path, rad_sha, peer_cache
        )

    # Compute BD-rates & multimetric comparisons for opaque scenarios.
    opaque_cases = {}
    for name in opaque_names:
        series = defaultdict(list)
        for pt_file in sorted((work / "points" / name).glob("*/*/point.json")):
            row = json.loads(pt_file.read_text())
            series[row["family"]].append(row)
        comps = {}
        for fam in ("Bink 2", "H.264 RGB", "HEVC RGB", "VP9 RGB", "AV1 RGB", "AV1 420"):
            if series.get("QLX VBR") and series.get(fam):
                comps[fam] = {
                    m: compare(series["QLX VBR"], series[fam], m) for m in ("psnr_db", "ssim_db")
                }
        if series.get("QLX CBR") and series.get("H.264 RGB HRD CBR"):
            comps["H.264 RGB HRD CBR"] = {
                m: compare(series["QLX CBR"], series["H.264 RGB HRD CBR"], m)
                for m in ("psnr_db", "ssim_db")
            }
        mm_levels = [1, 2] if name == "euro-truck-1280" else [2]
        mm = score_opaque_multimetric(
            work, name, mm_levels, args.rad_exe, args.wine, args.bottle_path, peer_cache
        )
        # Store compact clean point list per family.
        opaque_cases[name] = {
            "info": prepared[name][1],
            "comparisons": comps,
            "multimetric": mm,
            "points": {fam: sorted(pts, key=lambda r: r["level"]) for fam, pts in series.items()},
        }

    # Alpha & HDR scenarios (serial so Wine & CPU timings remain uncontended).
    alpha_cases = {
        n: run_alpha_scenario(work, n, args.rad_exe, args.wine, args.bottle_path, peer_cache)
        for n in alpha_names
    }
    hdr_cases = {n: run_hdr_scenario(work, n, peer_cache) for n in hdr_names}

    # Build combined 10-game Twitch summary & diag/444 summary using published corpus v7.
    corpus = json.loads(args.corpus_report.read_text())
    existing_games = [
        ("csgo", "CS:GO"),
        ("dota2", "Dota 2"),
        ("euro-truck", "Euro Truck 2"),
        ("hearthstone", "Hearthstone"),
        ("minecraft", "Minecraft"),
        ("starcraft", "StarCraft"),
        ("gta-v", "GTA V"),
    ]
    twitch_10 = []
    for gid, title in existing_games:
        comp = corpus["comparisons"][gid + "-640"]
        twitch_10.append({
            "id": gid,
            "title": title,
            "blind_addition": False,
            "bink2_psnr_bd": comp["Bink 2"]["psnr_db"]["delta_percent"] if "Bink 2" in comp else None,
            "bink2_ssim_bd": comp["Bink 2"]["ssim_db"]["delta_percent"] if "Bink 2" in comp else None,
            "av1_rgb_psnr_bd": comp["AV1 RGB"]["psnr_db"]["delta_percent"],
            "av1_rgb_ssim_bd": comp["AV1 RGB"]["ssim_db"]["delta_percent"],
            "h264_rgb_psnr_bd": comp["H.264 RGB"]["psnr_db"]["delta_percent"],
            "h264_rgb_ssim_bd": comp["H.264 RGB"]["ssim_db"]["delta_percent"],
        })
    for gid in ("fallout4", "rust", "witcher3"):
        if gid in opaque_cases:
            comp = opaque_cases[gid]["comparisons"]
            twitch_10.append({
                "id": gid,
                "title": SCENARIO_TITLES[gid],
                "blind_addition": True,
                "bink2_psnr_bd": comp["Bink 2"]["psnr_db"]["delta_percent"],
                "bink2_ssim_bd": comp["Bink 2"]["ssim_db"]["delta_percent"],
                "av1_rgb_psnr_bd": comp["AV1 RGB"]["psnr_db"]["delta_percent"],
                "av1_rgb_ssim_bd": comp["AV1 RGB"]["ssim_db"]["delta_percent"],
                "h264_rgb_psnr_bd": comp["H.264 RGB"]["psnr_db"]["delta_percent"],
                "h264_rgb_ssim_bd": comp["H.264 RGB"]["ssim_db"]["delta_percent"],
            })

    twitch_summary = {
        metric: summarize([g[metric] for g in twitch_10])
        for metric in (
            "bink2_psnr_bd",
            "bink2_ssim_bd",
            "av1_rgb_psnr_bd",
            "av1_rgb_ssim_bd",
            "h264_rgb_psnr_bd",
            "h264_rgb_ssim_bd",
        )
    }

    diag_and_444 = {}
    for cid, title in [("euro-truck-640", "Euro Truck (4:2:0 640p)"), ("old-town-640", "Old Town (4:2:0 640p)")]:
        comp = corpus["comparisons"][cid]
        diag_and_444[cid] = {
            "title": title,
            "bink2_psnr_bd": comp["Bink 2"]["psnr_db"]["delta_percent"] if "Bink 2" in comp else None,
            "av1_rgb_psnr_bd": comp["AV1 RGB"]["psnr_db"]["delta_percent"],
            "h264_rgb_psnr_bd": comp["H.264 RGB"]["psnr_db"]["delta_percent"],
            "bink2_ssim_bd": comp["Bink 2"]["ssim_db"]["delta_percent"] if "Bink 2" in comp else None,
            "av1_rgb_ssim_bd": comp["AV1 RGB"]["ssim_db"]["delta_percent"],
            "av1_420_psnr_bd": comp["AV1 420"]["psnr_db"]["delta_percent"],
        }
    for cid in ("euro-truck-rgb-640", "euro-truck-1280", "old-town-444", "in-to-tree-444", "qua-opening", "vn-dialogue"):
        if cid in opaque_cases:
            comp = opaque_cases[cid]["comparisons"]
            diag_and_444[cid] = {
                "title": SCENARIO_TITLES[cid],
                "bink2_psnr_bd": comp["Bink 2"]["psnr_db"]["delta_percent"],
                "av1_rgb_psnr_bd": comp["AV1 RGB"]["psnr_db"]["delta_percent"],
                "h264_rgb_psnr_bd": comp["H.264 RGB"]["psnr_db"]["delta_percent"],
                "bink2_ssim_bd": comp["Bink 2"]["ssim_db"]["delta_percent"],
                "av1_rgb_ssim_bd": comp["AV1 RGB"]["ssim_db"]["delta_percent"],
                "av1_420_psnr_bd": comp["AV1 420"]["psnr_db"]["delta_percent"],
            }

    report = {
        "environment": {**env, "rad_exe_sha256": rad_sha},
        "corpus_v7_sha256": digest(args.corpus_report),
        "twitch_10_games": twitch_10,
        "twitch_10_summary": twitch_summary,
        "diag_and_444_summary": diag_and_444,
        "opaque_scenarios": opaque_cases,
        "alpha_scenarios": alpha_cases,
        "hdr_scenarios": hdr_cases,
    }
    args.output_json.parent.mkdir(parents=True, exist_ok=True)
    args.output_json.write_text(json.dumps(report, allow_nan=False, indent=2) + "\n")
    plot_scenarios(report, args.output_plot)
    print("Wrote", args.output_json, "and", args.output_plot, flush=True)


if __name__ == "__main__":
    main()
