import itertools

import numpy as np

from studies.common import FF, digest, run
from studies.masters import prepare

CASES = ("still", "overlay", "pan", "opening", "alpha-ui", "cuts", "ramp-pq10", "ramp-hlg10")
OPTIONAL = ("sintel", "opening-native")


def source(name, raw, args):
    if name == "opening-native":
        return prepare("opening", raw, args)
    if name.startswith("ramp-"):
        return prepare(name, raw, args)
    w, h, fps, frames = 384, 216, "24", 54
    if name in ("alpha-ui", "cuts"):
        scene = "ui" if name == "alpha-ui" else name
        run([args.cli, "synth", raw, w, h, frames, "srgb8", scene])
        return w, h, fps, "srgb8", {"kind": "QuaLix synthetic", "scene": scene}
    demo = args.engine / "demo/assets"
    if name in ("opening", "sintel"):
        path = demo / "video/opening/title-motion.mp4" if name == "opening" else args.sintel
        first = 18 if name == "opening" else 744
        # Take the middle section of the actual game opening, including a transition.
        run(
            FF
            + [
                "-threads",
                "1",
                "-i",
                path,
                "-vf",
                f"trim=start_frame={first}:end_frame={first + frames},scale={w}:{h}:flags=bicubic,format=rgba",
                "-fps_mode",
                "passthrough",
                "-an",
                "-threads:v",
                "1",
                "-f",
                "rawvideo",
                raw,
            ]
        )
        return w, h, fps, "srgb8", {"asset": path.name, "sha256": digest(path), "start_frame": first}
    path = demo / "images/backgrounds/cafe-day.webp"
    data = run(
        FF
        + [
            "-i",
            path,
            "-vf",
            "scale=560:300:flags=bicubic,format=rgba",
            "-frames:v",
            "1",
            "-threads:v",
            "1",
            "-f",
            "rawvideo",
            "-",
        ],
        capture_output=True,
    ).stdout
    background = np.frombuffer(data, np.uint8).reshape(300, 560, 4)
    with raw.open("xb") as f:
        for t in range(frames):
            dx = t * 3 if name == "pan" else 0
            frame = background[42 : 42 + h, dx : dx + w].copy()
            if name == "overlay":
                # Independent opaque sprites cross a static painted background.
                for x, y, rgb in [
                    (8 + 5 * t, 43 + t // 4, [224, 191, 73]),
                    (w - 39 - 4 * t, 149 - t, [64, 145, 211]),
                ]:
                    frame[y : y + 21, x : x + 28, :3] = rgb
                    frame[y + 4 : y + 7, x + 4 : x + 24, :3] = 245
            frame.tofile(f)
    return w, h, fps, "srgb8", {"asset": path.name, "sha256": digest(path), "scene": name}


def activity(raw, w, h, color):
    words = np.memmap(raw, dtype="<u4", mode="r").reshape(-1, w * h)
    high = 255 if color == "srgb8" else 3
    shift = 24 if color == "srgb8" else 30
    changed = [np.count_nonzero(a != b) / (w * h) for a, b in itertools.pairwise(words)]
    return bool(all(np.all(frame >> shift == high) for frame in words)), float(np.mean(changed))
