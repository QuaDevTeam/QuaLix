import json
import subprocess
import tempfile
from pathlib import Path

import numpy as np


def vmaf_1080p(ref_path, test_path, w, h, fps, per_frame=False):
    """Netflix v0 NEG viewing condition, opaque 16:9 sRGB sources only."""
    if w * 9 != h * 16:
        raise ValueError("the 1080p VMAF protocol requires a 16:9 asset")
    cmd = ["ffmpeg", "-nostdin", "-loglevel", "error", "-filter_complex_threads", "2"]
    count = Path(ref_path).stat().st_size // (w * h * 4)
    for path in [test_path, ref_path]:  # libvmaf takes distorted input first.
        data = np.memmap(path, dtype=np.uint8, mode="r").reshape(-1, h, w, 4)
        if len(data) != count or not all(np.all(f[..., 3] == 255) for f in data):
            raise ValueError("VMAF needs equal frame counts and explicitly opaque SDR clips")
        cmd.extend(
            [
                "-threads:v",
                "1",
                "-f",
                "rawvideo",
                "-pixel_format",
                "rgba",
                "-video_size",
                f"{w}x{h}",
                "-framerate",
                str(fps),
                "-i",
                str(Path(path).resolve()),
            ]
        )
    # Convert the sRGB display light to the signal for an ideal black, gamma
    # 2.4 SDR TV. Both inputs follow the identical 16-bit LUT and resize.
    v = "val/maxval"
    transfer = f"maxval*pow(if(lte({v},0.04045),{v}/12.92,pow(({v}+0.055)/1.055,2.4)),1/2.4)"
    lut = ":".join(f"{c}='{transfer}'" for c in "rgb")
    normalize = (
        f"format=gbrp16le,lutrgb={lut},scale=1920:1080:flags=bicubic+accurate_rnd:"
        "in_range=full:out_range=limited:out_color_matrix=bt709,format=yuv420p10le,setsar=1"
    )
    model = "vmaf_v0.6.1neg"
    graph = (
        f"[0:v]{normalize}[dist];[1:v]{normalize}[ref];[dist][ref]"
        f"libvmaf=model=version={model}:n_threads=4:n_subsample=1:shortest=1:repeatlast=0:"
        "log_fmt=json:log_path=metrics.json"
    )
    with tempfile.TemporaryDirectory(prefix="qualix-vmaf-") as tmp:
        subprocess.run(cmd + ["-filter_complex", graph, "-f", "null", "-"], cwd=tmp, check=True)
        data = json.loads((Path(tmp) / "metrics.json").read_text())
    scores = [r["metrics"]["vmaf"] for r in data["frames"]]
    if not scores or len(scores) != count:
        raise ValueError("incomplete VMAF scoring")
    result = {
        "model": model,
        "libvmaf": data["version"],
        "frames": count,
        "view": "1080p SDR at 3H",
        "mean": float(np.mean(scores)),
        "frame_p05": float(np.percentile(scores, 5)),
        "worst": min(scores),
        "worst_frame": scores.index(min(scores)),
    }
    if per_frame:
        result["per_frame"] = scores
    return result
