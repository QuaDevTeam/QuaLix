import numpy as np

from studies.common import FF, QLX, run
from studies.sources import source

UHD = ("ui4k-pq10", "pan8k-hlg10")


def prepare(name, raw, args):
    if name in UHD:
        w, h, fps, color, scene = (
            (3840, 2160, "120", "pq10", "ui")
            if name == UHD[0]
            else (7680, 4320, "120000/1001", "hlg10", "pan")
        )
        run([QLX, "synth", raw, w, h, 4, color, scene])
        return w, h, fps, color, {"kind": "four-frame UHD working-set smoke", "scene": scene}
    if name == "smooth-srgb8":
        h, w = 32, 192
        y, x = np.indices((h, w))
        with raw.open("wb") as f:
            for t in range(8):
                v = 96 + ((x + t) % 64)
                np.stack([v, v, v, np.where(y < 16, 255, 192)], axis=-1).astype(np.uint8).tofile(f)
        return w, h, "24", "srgb8", {"kind": "single-code neutral gradients, opaque and translucent"}
    if name == "sintel-held":
        run(
            FF
            + [
                "-threads",
                "1",
                "-i",
                args.sintel,
                "-vf",
                "trim=start_frame=744:end_frame=816,setpts=PTS-STARTPTS,scale=640:360:flags=bicubic,format=rgba",
                "-frames:v",
                "72",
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
        return 640, 360, "24", "srgb8", {"asset": "Sintel trailer", "frames_half_open": [744, 816]}
    if name.startswith(("midtone-", "sparse-")):
        # A deterministic positive control. Each 10-bit channel carries independent
        # single-code texture on a moving neutral, mid-luminance background.
        h, w = 96, 160
        y, x = np.indices((h, w), dtype=np.uint32)
        rng = np.random.Generator(np.random.PCG64(71029))
        with raw.open("wb") as f:
            for t in range(16):
                base = 512 + 16 * (((x + t) // 16 + y // 12) % 5)
                if name == "sparse-pq10":
                    # Companion control with sparse achromatic noise.
                    neutral = base - (rng.integers(0, 8, size=(h, w), dtype=np.uint32) == 0)
                    rgb = [neutral] * 3
                else:
                    rgb = [base - rng.integers(0, 2, size=(h, w), dtype=np.uint32) for _ in range(3)]
                (rgb[0] | rgb[1] << 10 | rgb[2] << 20 | ((x // 40) << 30)).astype("<u4").tofile(f)
        return (
            w,
            h,
            "24",
            name.split("-")[1],
            {"kind": name.split("-")[0] + " synthetic near-grid values and four alpha levels"},
        )
    return source(name, raw, args)
