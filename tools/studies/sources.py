import numpy as np

from studies.common import FF, digest, run
from studies.game_assets import make_source

SINTEL_SHA = "b670602fa00934ca27c4351bb0efe7ea7a07fae57284e44226025eeed7c51254"
FROZEN = {
    "engine-motion": "62e564546c7a68ba06d1e7cfd49afacba4a2e7411581013f55f76bd12c2b53c5",
    "opening": "0068583c8344469b2eeb31f912c8b011c29ef0ef0d582d2d1e1ec98b5561fca5",
    "sintel": "fc521462f138d42f7278643ff33c1d0e6e9b6d6d26475025e7590bc29c185bd1",
}


def hdr_motion(raw, w, h):
    y, x = np.indices((h, w), dtype=np.int32)
    with raw.open("wb") as f:
        for i in range(24):
            ramp = (x * 4 + y + 3 * i) % 1024
            glow = np.maximum(0, 900 - (x - 5 * i - 40) ** 2 - (y - 68) ** 2)
            r = np.minimum(1023, ramp + glow)
            g = (3 * y + x + 5 * i) % 1024
            b = np.minimum(1023, (x + 2 * y + i) % 512 + glow)
            alpha = np.minimum(3, np.abs(x + y - 4 * i) // 9)
            (r | (g << 10) | (b << 20) | (alpha << 30)).astype("<u4").tofile(f)


def source(name, raw, args):
    if name.startswith("ramp-"):
        hdr_motion(raw, 256, 144)
        return (
            256,
            144,
            "24",
            name.split("-")[1],
            {"kind": "moving ten-bit ramp, highlight and alpha edge"},
        )
    if name in ("opening", "sintel"):
        path = (
            args.engine / "demo/assets/video/opening/title-motion.mp4"
            if name == "opening"
            else args.sintel
        )
        filters = (
            [
                "-vf",
                "trim=start_frame=432:end_frame=504,setpts=PTS-STARTPTS,scale=640:360:flags=bicubic,format=rgba",
                "-frames:v",
                "72",
            ]
            if name == "sintel"
            else []
        )
        run(
            FF
            + [
                "-threads",
                "1",
                "-i",
                path,
                *filters,
                "-fps_mode",
                "passthrough",
                "-an",
                "-threads:v",
                "1",
                "-pix_fmt",
                "rgba",
                "-f",
                "rawvideo",
                raw,
            ]
        )
        w, h = (960, 540) if name == "opening" else (640, 360)
        return w, h, "24", "srgb8", {"asset": path.name, "source_sha256": digest(path)}
    w, h, fps, _, desc = make_source(name, raw, args)
    return w, h, fps, "srgb8", desc
