"""Frozen four-second excerpts of externally published gameplay, camera, film and desktop sources."""

import json
import math
import os
import re
import shutil
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from fractions import Fraction

from studies.common import FF, digest, run

XIPH = "https://xiph-media.s3.amazonaws.com/media.xiph.org/"
SCREEN = "https://huggingface.co/datasets/nickossaf/Screen-Content-Video/resolve/3ec6141f8da1f1bbbb4990593f883ed0691b79fd/"
FPS = 24
FRAMES = 96

# Selection is by subject. The integer is the first source frame (one-based for the PNG archives).
SOURCES = {
    "csgo": ("game", "y4m", "video/derf/twitch/y4m/CSGO.y4m", 720),
    "dota2": ("game", "y4m", "video/derf/twitch/y4m/DOTA2.y4m", 720),
    "euro-truck": ("game", "y4m", "video/derf/twitch/y4m/EuroTruckSimulator2.y4m", 720),
    "hearthstone": ("game", "y4m", "video/derf/twitch/y4m/Hearthstone.y4m", 720),
    "minecraft": ("game", "y4m", "video/derf/twitch/y4m/MINECRAFT.y4m", 720),
    "crowd-run": ("camera", "y4m", "video/derf/y4m/crowd_run_1080p50.y4m", 100),
    "ducks": ("camera", "y4m", "video/derf/y4m/ducks_take_off_420_720p50.y4m", 200),
    "four-people": ("camera", "y4m", "video/derf/y4m/FourPeople_1280x720_60.y4m", 120),
    "park-joy": ("camera", "y4m", "video/derf/y4m/park_joy_420_720p50.y4m", 100),
    "riverbed": ("camera", "y4m", "video/derf/y4m/riverbed_1080p25.y4m", 50),
    "rush-hour": ("camera", "y4m", "video/derf/y4m/rush_hour_1080p25.y4m", 50),
    "big-buck-bunny": (
        "animation",
        "png",
        "BBB/BBB-360-png/big_buck_bunny_%05d.png",
        3121,
    ),
    "elephants-dream": ("animation", "png", "ED/ED-360-png/%05d.png", 2401),
    "paint": ("screen", "mp4", "1/orig.mp4", 30),
    "ubuntu": ("screen", "mp4", "42/orig.mp4", 30),
    "pdf": ("screen", "mp4", "77/orig.mp4", 30),
}

# Chosen before evaluating the current predictor or its rate control.
HOLDOUTS = {
    "starcraft": ("game", "y4m", "video/derf/twitch/y4m/STARCRAFT.y4m", 720),
    "gta-v": ("game", "y4m", "video/derf/twitch/y4m/GTAV.y4m", 720),
    "old-town": ("camera", "y4m", "video/derf/y4m/old_town_cross_420_720p50.y4m", 100),
    "life": ("animation", "y4m", "video/derf/y4m/life_1080p30.y4m", 360),
    "tokenizer": ("screen", "mp4", "17/orig.mp4", 30),
    "arcade": ("screen", "mp4", "90/orig.mp4", 30),
}
CATALOG = {**SOURCES, **HOLDOUTS}


def fetch(url, byte_range=None):
    for attempt in range(4):
        try:
            headers = (
                {"Range": f"bytes={byte_range[0]}-{byte_range[1]}"}
                if byte_range
                else {}
            )
            with urllib.request.urlopen(
                urllib.request.Request(url, headers=headers), timeout=60
            ) as r:
                if byte_range:
                    span = f"bytes {byte_range[0]}-{byte_range[1]}/"
                    if r.status != 206 or not r.headers.get(
                        "Content-Range", ""
                    ).startswith(span):
                        raise ValueError(
                            f"server did not return the requested slice of {url}"
                        )
                data = r.read()
                if byte_range and len(data) != byte_range[1] - byte_range[0] + 1:
                    raise ValueError(f"incomplete range from {url}")
                return data
        except OSError:
            if attempt == 3:
                raise
            time.sleep(2**attempt)


def y4m_excerpt(url, start, file, frames, fps_out):
    header = fetch(url, (0, 255)).split(b"\n", 1)[0] + b"\n"
    fields = {x[:1]: x[1:] for x in header.rstrip().split()[1:]}
    if not header.startswith(b"YUV4MPEG2 ") or fields.get(b"C", b"420jpeg") not in (
        b"420",
        b"420jpeg",
        b"420mpeg2",
    ):
        raise ValueError(f"unexpected Y4M layout: {header!r}")
    width, height = int(fields[b"W"]), int(fields[b"H"])
    fps = Fraction(fields[b"F"].decode().replace(":", "/"))
    stride = width * height * 3 // 2 + len(b"FRAME\n")
    count = math.ceil(frames * fps / fps_out) + 1
    offset = len(header) + start * stride
    length = count * stride
    if not file.exists():
        end = offset + length
        chunk = 8 * 2**20
        # Four independent range requests keep large uncompressed downloads bounded.
        with file.with_suffix(".part").open("wb") as out, ThreadPoolExecutor(4) as pool:
            out.write(header)
            common = file.with_name("source.y4m")
            if (
                common != file
                and common.is_file()
                and common.stat().st_size <= length + len(header)
            ):
                with common.open("rb") as prefix:
                    if prefix.readline() == header:
                        shutil.copyfileobj(prefix, out)
            first = offset + out.tell() - len(header)
            spans = [(i, min(i + chunk, end) - 1) for i in range(first, end, chunk)]
            for i in range(0, len(spans), 8):
                for part in pool.map(lambda s: fetch(url, s), spans[i : i + 8]):
                    out.write(part)
        os.replace(file.with_suffix(".part"), file)
    with file.open("rb") as f:
        if f.readline() != header or file.stat().st_size != len(header) + length:
            raise ValueError(f"incomplete Y4M excerpt: {file}")
        for _ in range(count):
            if f.read(6) != b"FRAME\n":
                raise ValueError(f"frame boundary mismatch: {file}")
            f.seek(stride - 6, 1)
    return header.decode().strip()


def source_input(folder, kind, url, start, frames, fps):
    if kind == "y4m":
        src = folder / (
            "source.y4m"
            if (frames, fps) == (FRAMES, FPS)
            else f"source-{frames}f-{fps}hz.y4m"
        )
        header = y4m_excerpt(url, start, src, frames, fps)
        return ["-i", src], {"excerpt_sha256": digest(src), "source_header": header}
    if kind == "png":

        def get(index):
            target = folder / f"{index:05d}.png"
            if not target.exists():
                tmp = target.with_suffix(".part")
                tmp.write_bytes(fetch(url % index))
                os.replace(tmp, target)
            return digest(target)

        with ThreadPoolExecutor(8) as pool:
            count = math.ceil(frames * FPS / fps)
            hashes = list(pool.map(get, range(start, start + count)))
        return ["-framerate", FPS, "-start_number", start, "-i", folder / "%05d.png"], {
            "png_sha256": hashes
        }
    src = folder / "source.mp4"
    if not src.exists():
        tmp = src.with_suffix(".part")
        tmp.write_bytes(fetch(url))
        os.replace(tmp, src)
    return ["-i", src], {"published_file_sha256": digest(src)}


def case_id(name, width, frames, fps):
    base = f"{name}-{width}"
    return base if (frames, fps) == (FRAMES, FPS) else f"{base}-{frames}f-{fps}hz"


def prepare(root, name, width=640, frames=FRAMES, fps=FPS):
    group, kind, path, start = CATALOG[name]
    url = (SCREEN if kind == "mp4" else XIPH) + path
    cache = root / "media" / name
    cache.mkdir(parents=True, exist_ok=True)
    folder = root / "sources" / case_id(name, width, frames, fps)
    folder.mkdir(parents=True, exist_ok=True)
    raw, manifest = folder / "source.rgba", folder / "source.json"
    if manifest.exists():
        info = json.loads(manifest.read_text())
        if raw.exists() and digest(raw) == info["sha256"]:
            return raw, info
    args, info = source_input(cache, kind, url, start, frames, fps)
    filters = []
    if kind == "mp4":
        filters += [f"trim=start_frame={start}", "setpts=PTS-STARTPTS"]
    filters.append(f"fps={fps}:start_time=0")
    # HD Y4M headers generally lack matrix/range tags. Screen originals explicitly tag SMPTE 170M.
    matrix = (
        ""
        if kind == "png"
        else ":in_range=tv:out_range=pc:in_color_matrix="
        + ("smpte170m" if kind == "mp4" else "bt709")
    )
    filters += [
        f"scale={width}:-2:flags=lanczos+accurate_rnd+full_chroma_int{matrix}",
        "format=rgba",
        "setsar=1",
    ]
    tmp = folder / "normalizing.rgba"
    run(
        FF
        + [
            "-y",
            "-threads:v",
            1,
            *args,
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
    height, rem = divmod(tmp.stat().st_size, width * 4 * frames)
    if rem or not height:
        raise ValueError(f"incomplete source {name}: {tmp.stat().st_size}")
    # Read the filter's negotiated dimensions independently of file size.
    manifest_probe = run(
        FF
        + [
            "-y",
            "-threads:v",
            1,
            *args,
            "-vf",
            ",".join(filters),
            "-frames:v",
            1,
            "-threads:v",
            1,
            "-f",
            "framehash",
            "-",
        ],
        capture_output=True,
    ).stdout.decode()
    if not re.search(rf"#dimensions 0:\s*{width}x{height}\b", manifest_probe):
        raise ValueError(f"unexpected geometry for {name}: {manifest_probe[:450]}")
    os.replace(tmp, raw)
    info.update(
        name=name,
        group=group,
        url=url,
        first_source_frame=start,
        width=width,
        height=height,
        fps=fps,
        frames=frames,
        filter=",".join(filters),
        sha256=digest(raw),
    )
    manifest.write_text(json.dumps(info, indent=2) + "\n")
    return raw, info
