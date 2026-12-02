"""Extended scenario dataset definitions and sparse fetchers for QLX v7 evaluation."""

import json
import math
import os
import re
from concurrent.futures import ThreadPoolExecutor
from fractions import Fraction
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

from studies.common import FF, QLX, ROOT, digest, run
from studies.corpus_sources import FPS, FRAMES, XIPH, fetch

QUA_DEMO = ROOT.parent / "QuaEngine/demo/assets"
CACHED_EURO_TRUCK_Y4M = ROOT / ".local/corpus-v4/media/euro-truck/source.y4m"

# Normalized 4s@24fps (or 2s@24fps for HDR) scenario specifications.
SCENARIOS = {
    # Group 1: Three previously unseen AAA 3D Twitch captures (blind out-of-sample).
    "fallout4": {
        "group": "game",
        "kind": "y4m_sparse",
        "path": "video/derf/twitch/y4m/Fallout4.y4m",
        "start": 720,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    "rust": {
        "group": "game",
        "kind": "y4m_sparse",
        "path": "video/derf/twitch/y4m/RUST.y4m",
        "start": 720,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    "witcher3": {
        "group": "game",
        "kind": "y4m_sparse",
        "path": "video/derf/twitch/y4m/WITCHER3.y4m",
        "start": 720,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    # Group 2: Controlled Euro Truck diagnostics (720p & uncompressed RGB PNG master).
    "euro-truck-1280": {
        "group": "diagnostic",
        "kind": "y4m_sparse",
        "path": "video/derf/twitch/y4m/EuroTruckSimulator2.y4m",
        "start": 720,
        "width": 1280,
        "height": 720,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    "euro-truck-rgb-640": {
        "group": "diagnostic",
        "kind": "twitch_png",
        "path": "video/derf/twitch/png/EuroTruckSimulator2/EuroTruckSimulator2_%04d.png",
        "start": 721,
        "fps_in": 60,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    # Group 3: True native 4:4:4 camera captures, real engine opening, and 2D VN/JRPG.
    "old-town-444": {
        "group": "native444",
        "kind": "y4m_sparse",
        "path": "video/derf/y4m/old_town_cross_444_720p50.y4m",
        "start": 100,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    "in-to-tree-444": {
        "group": "native444",
        "kind": "y4m_sparse",
        "path": "video/derf/y4m/in_to_tree_444_720p50.y4m",
        "start": 100,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    "qua-opening": {
        "group": "cutscene",
        "kind": "local_mp4",
        "path": str(QUA_DEMO / "video/opening/title-motion.mp4"),
        "start": 0,
        "width": 960,
        "height": 540,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    "vn-dialogue": {
        "group": "cutscene",
        "kind": "synth_vn",
        "path": None,
        "start": 0,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    # Group 4: Straight-alpha game character VFX & HUD overlay (srgb8).
    "alpha-character-fx": {
        "group": "alpha",
        "kind": "synth_alpha_fx",
        "path": None,
        "start": 0,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    "alpha-hud-ui": {
        "group": "alpha",
        "kind": "qlx_synth",
        "path": "ui",
        "start": 0,
        "width": 640,
        "height": 360,
        "frames": FRAMES,
        "fps": FPS,
        "color": "srgb8",
    },
    # Group 5: 10-bit HDR (PQ & HLG) + 2-bit alpha game HUD & bloom.
    "hdr-pq10-hud": {
        "group": "hdr",
        "kind": "synth_hdr",
        "path": "pq10",
        "start": 0,
        "width": 640,
        "height": 360,
        "frames": 48,
        "fps": FPS,
        "color": "pq10",
    },
    "hdr-hlg10-hud": {
        "group": "hdr",
        "kind": "synth_hdr",
        "path": "hlg10",
        "start": 0,
        "width": 640,
        "height": 360,
        "frames": 48,
        "fps": FPS,
        "color": "hlg10",
    },
}


def sparse_y4m_indices(start, frames_out, fps_in, fps_out=FPS):
    """Return exact source frame indices selected by FFmpeg fps=fps_out:start_time=0."""
    rate = Fraction(fps_in)
    return [
        start + ((2 * k + 1) * rate.numerator) // (2 * fps_out * rate.denominator)
        for k in range(frames_out)
    ]


def y4m_plane_bytes(width, height, colorspace):
    """Return payload bytes per frame (excluding FRAME\\n) for supported Y4M layouts."""
    if colorspace in (b"420", b"420jpeg", b"420mpeg2"):
        return width * height * 3 // 2
    if colorspace == b"444":
        return width * height * 3
    raise ValueError(f"unsupported Y4M colorspace: {colorspace!r}")


def parse_y4m_header(header_bytes):
    """Parse first-line YUV4MPEG2 header tokens."""
    header = header_bytes.split(b"\n", 1)[0] + b"\n"
    if not header.startswith(b"YUV4MPEG2 "):
        raise ValueError(f"unexpected Y4M header: {header!r}")
    fields = {tok[:1]: tok[1:] for tok in header.rstrip().split()[1:]}
    width = int(fields[b"W"])
    height = int(fields[b"H"])
    fps = Fraction(fields[b"F"].decode().replace(":", "/"))
    cs = fields.get(b"C", b"420jpeg")
    return header, width, height, fps, cs


def y4m_excerpt_sparse(url, start, file, frames_out, fps_out):
    """Fetch only the selected output frames of a remote Y4M stream via HTTP Range."""
    raw_hdr = fetch(url, (0, 255))
    header, w, h, fps_in, cs = parse_y4m_header(raw_hdr)
    stride = y4m_plane_bytes(w, h, cs) + len(b"FRAME\n")
    indices = sparse_y4m_indices(start, frames_out, fps_in, fps_out)
    out_header = (
        re.sub(rb"\bF\S+", f"F{fps_out}:1".encode(), header.rstrip()) + b"\n"
    )
    if not file.exists():
        hdr_len = len(header)
        spans = [(hdr_len + idx * stride, hdr_len + idx * stride + stride - 1) for idx in indices]
        part = file.with_suffix(".part")
        with part.open("wb") as out, ThreadPoolExecutor(12) as pool:
            out.write(out_header)
            for chunk in pool.map(lambda s: fetch(url, s), spans):
                if len(chunk) != stride or not chunk.startswith(b"FRAME\n"):
                    raise ValueError(f"unexpected Y4M frame boundary from {url}")
                out.write(chunk)
        os.replace(part, file)
    return out_header.decode().strip(), indices


def fetch_twitch_pngs(url_template, folder, start, frames_out, fps_in, fps_out):
    """Fetch selected RGB PNG master frames in parallel and store as 0-based sequence."""
    indices = sparse_y4m_indices(start, frames_out, fps_in, fps_out)

    def get(pair):
        slot, idx = pair
        target = folder / f"{slot:04d}.png"
        if not target.exists():
            tmp = target.with_suffix(".part")
            tmp.write_bytes(fetch(url_template % idx))
            os.replace(tmp, target)
        return digest(target)

    with ThreadPoolExecutor(8) as pool:
        hashes = list(pool.map(get, enumerate(indices)))
    return hashes, indices


def _fit_sprite(path, max_h):
    im = Image.open(path).convert("RGBA")
    scale = max_h / im.height
    return im.resize((round(im.width * scale), round(im.height * scale)), Image.Resampling.LANCZOS)


def _alpha_over(dst, src, x, y, alpha_mul=1.0):
    """Composite straight-RGBA src onto dst at (x, y) handling clipping cleanly."""
    h, w = dst.shape[:2]
    sh, sw = src.shape[:2]
    x0, y0 = max(0, x), max(0, y)
    x1, y1 = min(w, x + sw), min(h, y + sh)
    if x0 >= x1 or y0 >= y1:
        return
    sub_src = src[y0 - y : y1 - y, x0 - x : x1 - x].astype(np.float32)
    a = (sub_src[..., 3:4] / 255.0) * alpha_mul
    dst_roi = dst[y0:y1, x0:x1].astype(np.float32)
    dst[y0:y1, x0:x1, :3] = np.clip(
        sub_src[..., :3] * a + dst_roi[..., :3] * (1.0 - a), 0, 255
    ).astype(np.uint8)
    dst[y0:y1, x0:x1, 3] = 255


def generate_vn_dialogue(raw_path, width, height, frames):
    """Generate a deterministic 2D visual-novel / JRPG scene with camera pan and dialogue UI."""
    bg_path = QUA_DEMO / "images/backgrounds/stationery-street-evening-anime-v3.webp"
    bg = np.array(Image.open(bg_path).convert("RGBA").resize((768, 432), Image.Resampling.LANCZOS))
    mara_exprs = [
        np.array(_fit_sprite(QUA_DEMO / f"characters/mara/{name}.png", 290))
        for name in ("neutral", "hesitant", "pose-explaining", "smile")
    ]
    rin_exprs = [
        np.array(_fit_sprite(QUA_DEMO / f"characters/rin/{name}.png", 285))
        for name in ("neutral", "pose-listening", "blush", "smile")
    ]
    title_font = ImageFont.load_default(size=15)
    body_font = ImageFont.load_default(size=16)
    lines = [
        "Mara: Signal check clear across the western relay at 24 fps.",
        "Rin:  All telemetry overlays locked cleanly to the evening sky.",
        "Mara: Keep the text crisp — subtle twilight gradients stay intact.",
        "Rin:  Recording complete. Next transition cues on frame 96!",
    ]
    tmp = raw_path.with_suffix(".part")
    with tmp.open("wb") as f:
        for t in range(frames):
            dx = t
            frame = bg[36 : 36 + height, dx : dx + width].copy()
            stage = (t // 24) % 4
            bob_m = round(2.0 * math.sin(2.0 * math.pi * t / 48.0))
            bob_r = round(2.0 * math.cos(2.0 * math.pi * t / 48.0))
            m_sp = mara_exprs[stage]
            r_sp = rin_exprs[stage]
            _alpha_over(frame, m_sp, 58, 76 + bob_m)
            _alpha_over(frame, r_sp, width - r_sp.shape[1] - 58, 82 + bob_r)
            im = Image.fromarray(frame, "RGBA")
            overlay = Image.new("RGBA", (width, height), (0, 0, 0, 0))
            draw = ImageDraw.Draw(overlay)
            # Nameplate + semi-transparent navy RPG dialogue window with gold border.
            draw.rounded_rectangle((22, 224, 152, 248), radius=4, fill=(18, 28, 52, 232), outline=(232, 194, 96, 255), width=2)
            draw.rounded_rectangle((20, 248, width - 20, height - 14), radius=6, fill=(12, 18, 36, 214), outline=(232, 194, 96, 255), width=2)
            speaker = "MARA" if stage % 2 == 0 else "RIN"
            draw.text((38, 228), speaker, fill=(248, 220, 128, 255), font=title_font)
            line1 = lines[stage]
            revealed = min(len(line1), 8 + (t % 24) * 3)
            draw.text((36, 266), line1[:revealed], fill=(242, 246, 255, 255), font=body_font)
            next_hint = f"[LOG {stage + 1}/4]  FRAME {t:02d}  //  RELAY TELEMETRY ACTIVE"
            draw.text((36, 304), next_hint, fill=(142, 196, 236, 255), font=title_font)
            if (t // 6) % 2 == 0:
                draw.polygon([(width - 48, height - 30), (width - 36, height - 30), (width - 42, height - 22)], fill=(232, 194, 96, 255))
            composited = Image.alpha_composite(im, overlay).convert("RGBA")
            np.asarray(composited, dtype=np.uint8).tofile(f)
    os.replace(tmp, raw_path)


def generate_alpha_character_fx(raw_path, width, height, frames):
    """Generate straight-alpha character cutouts + localized translucent VFX emblem + HUD."""
    mara_exprs = [
        np.array(_fit_sprite(QUA_DEMO / f"characters/mara/{expr}.png", 260))
        for expr in ("smile", "neutral")
    ]
    haruka_exprs = [
        np.array(_fit_sprite(QUA_DEMO / f"characters/haruka/{expr}.png", 250))
        for expr in ("pose-script", "smile")
    ]
    yy, xx = np.indices((height, width), dtype=np.float32)
    font = ImageFont.load_default(size=15)
    tmp = raw_path.with_suffix(".part")
    with tmp.open("wb") as f:
        for t in range(frames):
            canvas = np.zeros((height, width, 4), dtype=np.uint8)
            # Localized translucent magic emblem ring (~72% of frame remains alpha = 0).
            cx = width * 0.5 + 32.0 * math.sin(2.0 * math.pi * t / frames)
            cy = height * 0.48 + 10.0 * math.cos(2.0 * math.pi * t / frames)
            r = np.hypot(xx - cx, yy - cy)
            emblem = np.abs(r - 72.0) <= 16.0
            radial = np.clip(1.0 - np.abs(r - 72.0) / 16.0, 0.0, 1.0)
            pulse = 0.75 + 0.25 * math.sin(2.0 * math.pi * t / 24.0)
            a_steps = (np.rint(radial * pulse * 7.0).astype(np.uint8)) * 24
            mask = emblem & (a_steps >= 24)
            canvas[mask, 0] = np.clip(80 + 165 * radial[mask], 0, 255).astype(np.uint8)
            canvas[mask, 1] = np.clip(188 + 60 * radial[mask], 0, 255).astype(np.uint8)
            canvas[mask, 2] = 255
            canvas[mask, 3] = np.clip(a_steps[mask], 24, 168)

            stage = 0 if t < frames // 2 else 1
            mara = mara_exprs[stage]
            haruka = haruka_exprs[stage]
            mx = 88 + round(18 * math.sin(2.0 * math.pi * t / frames))
            my = 64 + round(4 * math.sin(4.0 * math.pi * t / frames))
            hx = width - haruka.shape[1] - 88 - round(18 * math.sin(2.0 * math.pi * t / frames))
            hy = 72 + round(4 * math.cos(4.0 * math.pi * t / frames))
            for sp, x0, y0 in ((mara, mx, my), (haruka, hx, hy)):
                sh, sw = sp.shape[:2]
                roi = canvas[y0 : y0 + sh, x0 : x0 + sw]
                sa = sp[..., 3:4].astype(np.float32) / 255.0
                da = roi[..., 3:4].astype(np.float32) / 255.0
                out_a = sa + da * (1.0 - sa)
                safe = np.maximum(out_a, 1e-6)
                out_rgb = (sp[..., :3].astype(np.float32) * sa + roi[..., :3].astype(np.float32) * da * (1.0 - sa)) / safe
                nz = out_a[..., 0] > 0.0
                roi_out = np.zeros_like(roi)
                roi_out[nz, :3] = np.clip(out_rgb[nz], 0, 255).astype(np.uint8)
                roi_out[..., 3] = np.clip(out_a[..., 0] * 255.0, 0, 255).astype(np.uint8)
                canvas[y0 : y0 + sh, x0 : x0 + sw] = roi_out

            # Crisp semi-transparent & opaque HUD telemetry overlay preserving straight alpha.
            hud = Image.new("RGBA", (width, height), (0, 0, 0, 0))
            draw = ImageDraw.Draw(hud)
            draw.rounded_rectangle((16, 14, 248, 46), radius=5, fill=(20, 28, 44, 196), outline=(120, 224, 255, 255), width=2)
            draw.text((28, 22), f"OVERLAY FX  F{t:02d}  SYNC OK", fill=(236, 248, 255, 255), font=font)
            hp_w = 18 + round(140 * (0.5 + 0.5 * math.sin(2.0 * math.pi * t / frames)))
            draw.rectangle((18, height - 30, 178, height - 16), fill=(18, 24, 34, 180), outline=(220, 230, 240, 255), width=1)
            draw.rectangle((20, height - 28, 20 + hp_w, height - 18), fill=(86, 224, 160, 255))
            hud_arr = np.array(hud, dtype=np.uint8)
            hm = hud_arr[..., 3] > 0
            canvas[hm] = hud_arr[hm]
            canvas.tofile(f)
    os.replace(tmp, raw_path)


def generate_hdr_hud(raw_path, color, width, height, frames):
    """Generate 10-bit PQ or HLG game lighting + 2-bit alpha (0,1,2,3) HUD sequence."""
    yy, xx = np.indices((height, width), dtype=np.int32)
    tmp = raw_path.with_suffix(".part")
    with tmp.open("wb") as f:
        for t in range(frames):
            # Panning deep sky / horizon gradient with specular highlight orb.
            u = (xx + 3 * t) % width
            if color == "pq10":
                r = np.clip(24 + (yy * 140) // height + ((u * 80) // width), 0, 1023)
                g = np.clip(18 + (yy * 90) // height + ((u * 60) // width), 0, 1023)
                b = np.clip(48 + (yy * 210) // height + ((width - u) * 70) // width, 0, 1023)
                cx = 120 + (t * 8) % (width - 240)
                cy = 140 + round(36 * math.sin(2.0 * math.pi * t / frames))
                dist2 = (xx - cx) ** 2 + (yy - cy) ** 2
                bloom = np.maximum(0, 740 - dist2 // 3)
                r = np.minimum(1023, r + bloom)
                g = np.minimum(1023, g + bloom * 7 // 8)
                b = np.minimum(1023, b + bloom // 2)
            else:
                r = np.clip(64 + ((height - 1 - yy) * 260) // height + ((u * 140) // width), 0, 1023)
                g = np.clip(80 + (yy * 320) // height + ((width - u) * 90) // width, 0, 1023)
                b = np.clip(110 + ((height - 1 - yy) * 340) // height + ((u * 110) // width), 0, 1023)
                cx = width - 120 - (t * 7) % (width - 240)
                cy = 160 + round(28 * math.cos(2.0 * math.pi * t / frames))
                dist2 = (xx - cx) ** 2 + (yy - cy) ** 2
                bloom = np.maximum(0, 620 - dist2 // 4)
                r = np.minimum(1023, r + bloom * 3 // 4)
                g = np.minimum(1023, g + bloom)
                b = np.minimum(1023, b + bloom * 2 // 3)

            # Exercise all four 2-bit alpha values (0, 1, 2, 3) with crisp game HUD regions.
            alpha = np.full((height, width), 3, dtype=np.uint32)
            # Top-right transparent cutout margin (A=0) and translucent vignette band (A=1, A=2).
            alpha[12:44, width - 160 : width - 16] = 0
            alpha[44:76, width - 160 : width - 16] = 1
            alpha[76:108, width - 160 : width - 16] = 2
            # Left telemetry HUD bars (solid A=3 inside translucent A=2 panel).
            panel = (yy >= height - 64) & (yy < height - 16) & (xx >= 16) & (xx < 224)
            alpha[panel] = 2
            bar_w = 24 + (t * 3) % 160
            bar = (yy >= height - 48) & (yy < height - 32) & (xx >= 28) & (xx < 28 + bar_w)
            alpha[bar] = 3
            r[bar] = 960 if color == "pq10" else 880
            g[bar] = 760 if color == "pq10" else 920
            b[bar] = 280 if color == "pq10" else 340

            words = (
                r.astype(np.uint32)
                | (g.astype(np.uint32) << 10)
                | (b.astype(np.uint32) << 20)
                | (alpha << 30)
            )
            words.astype("<u4").tofile(f)
    os.replace(tmp, raw_path)


def prepare_scenario(work, name):
    """Prepare or validate cached normalized raw frames for one extended scenario."""
    spec = SCENARIOS[name]
    w, h, frames, fps, color = (
        spec["width"],
        spec["height"],
        spec["frames"],
        spec["fps"],
        spec["color"],
    )
    folder = work / "sources" / name
    folder.mkdir(parents=True, exist_ok=True)
    ext = "rgba" if color == "srgb8" else "raw"
    raw = folder / f"source.{ext}"
    manifest = folder / "source.json"
    if manifest.exists():
        info = json.loads(manifest.read_text())
        if raw.exists() and digest(raw) == info["sha256"]:
            return raw, info

    cache = work / "media" / name
    cache.mkdir(parents=True, exist_ok=True)
    kind = spec["kind"]
    extra = {}
    if kind == "y4m_sparse":
        url = XIPH + spec["path"]
        # Reuse existing full Euro Truck Y4M cache if already present on disk.
        if name == "euro-truck-1280" and CACHED_EURO_TRUCK_Y4M.is_file():
            src_y4m = CACHED_EURO_TRUCK_Y4M
            filters = [
                f"fps={fps}:start_time=0",
                f"scale={w}:{h}:flags=lanczos+accurate_rnd+full_chroma_int:in_range=tv:out_range=pc:in_color_matrix=bt709",
                "format=rgba",
                "setsar=1",
            ]
            extra = {"url": url, "source_y4m": str(src_y4m)}
        else:
            src_y4m = cache / f"sparse-{w}x{h}.y4m"
            hdr, indices = y4m_excerpt_sparse(url, spec["start"], src_y4m, frames, fps)
            filters = [
                f"scale={w}:{h}:flags=lanczos+accurate_rnd+full_chroma_int:in_range=tv:out_range=pc:in_color_matrix=bt709",
                "format=rgba",
                "setsar=1",
            ]
            extra = {"url": url, "source_header": hdr, "selected_indices": indices}
        tmp = raw.with_suffix(".part")
        run(
            FF
            + [
                "-y",
                "-threads:v",
                1,
                "-i",
                src_y4m,
                "-an",
                "-vf",
                ",".join(filters),
                "-frames:v",
                frames,
                "-threads:v",
                1,
                "-f",
                "rawvideo",
                tmp,
            ]
        )
        os.replace(tmp, raw)
    elif kind == "twitch_png":
        url = XIPH + spec["path"]
        hashes, indices = fetch_twitch_pngs(
            url, cache, spec["start"], frames, spec["fps_in"], fps
        )
        filters = [
            f"scale={w}:{h}:flags=lanczos+accurate_rnd+full_chroma_int",
            "format=rgba",
            "setsar=1",
        ]
        tmp = raw.with_suffix(".part")
        run(
            FF
            + [
                "-y",
                "-framerate",
                fps,
                "-start_number",
                0,
                "-threads:v",
                1,
                "-i",
                cache / "%04d.png",
                "-an",
                "-vf",
                ",".join(filters),
                "-frames:v",
                frames,
                "-threads:v",
                1,
                "-f",
                "rawvideo",
                tmp,
            ]
        )
        os.replace(tmp, raw)
        extra = {"url": url, "png_sha256": hashes, "selected_indices": indices}
    elif kind == "local_mp4":
        src = Path(spec["path"])
        filters = [
            "scale=in_range=tv:out_range=pc:in_color_matrix=bt709:flags=accurate_rnd+full_chroma_int",
            "format=rgba",
            "setsar=1",
        ]
        tmp = raw.with_suffix(".part")
        run(
            FF
            + [
                "-y",
                "-threads:v",
                1,
                "-i",
                src,
                "-an",
                "-vf",
                ",".join(filters),
                "-frames:v",
                frames,
                "-threads:v",
                1,
                "-f",
                "rawvideo",
                tmp,
            ]
        )
        os.replace(tmp, raw)
        extra = {"source_file": src.name, "source_sha256": digest(src)}
    elif kind == "synth_vn":
        generate_vn_dialogue(raw, w, h, frames)
        extra = {"generator": "QuaEngine VN dialogue"}
    elif kind == "synth_alpha_fx":
        generate_alpha_character_fx(raw, w, h, frames)
        extra = {"generator": "QuaEngine straight-alpha FX"}
    elif kind == "qlx_synth":
        tmp = raw.with_suffix(".part")
        if tmp.exists():
            tmp.unlink()
        run([QLX, "synth", tmp, w, h, frames, color, spec["path"]])
        os.replace(tmp, raw)
        extra = {"generator": f"qualix synth {spec['path']}"}
    elif kind == "synth_hdr":
        generate_hdr_hud(raw, color, w, h, frames)
        extra = {"generator": f"HDR10+2bit-alpha {color} HUD"}
    else:
        raise ValueError(f"unknown scenario kind: {kind}")

    expected_bytes = w * h * 4 * frames
    if raw.stat().st_size != expected_bytes:
        raise ValueError(
            f"unexpected normalized size for {name}: {raw.stat().st_size} != {expected_bytes}"
        )
    info = {
        "name": name,
        "group": spec["group"],
        "width": w,
        "height": h,
        "frames": frames,
        "fps": fps,
        "color": color,
        "sha256": digest(raw),
        **extra,
    }
    manifest.write_text(json.dumps(info, indent=2) + "\n")
    return raw, info
