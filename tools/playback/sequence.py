import math
from fractions import Fraction
from pathlib import Path

import numpy as np
import scipy

from playback.display import Display
from playback.metrics import View, picture, raw_stats
from playback.timeline import presentation_slots


def assess(
    ref_path,
    test_path,
    width,
    height,
    color,
    fps,
    trace=None,
    hlg_peak=1000.0,
    hdr_white=203.0,
    per_frame=False,
    capture=False,
    sdr_delta_e00=False,
    capture_matte="black",
):
    fps = Fraction(fps)
    if (
        min(width, height) < 1
        or fps <= 0
        or not 400 <= hlg_peak <= 2000
        or not 0 < hdr_white <= (hlg_peak if color == "hlg10" else 10000)
    ):
        raise ValueError("invalid dimensions, frame rate or reference display luminance")
    size = width * height * 4
    length = Path(ref_path).stat().st_size
    n, rem = divmod(length, size)
    if not n or rem or Path(test_path).stat().st_size != length * (2 if capture else 1):
        raise ValueError("inputs must have matching, nonzero counts of whole frames")
    shape = (n, height, width, 4)
    ref = np.memmap(ref_path, dtype=np.uint8, mode="r", shape=shape)
    test = np.memmap(test_path, dtype="<f2" if capture else np.uint8, mode="r", shape=shape)
    indices, timing = (
        presentation_slots(trace, width, height, color, n, fps) if trace else (range(n), None)
    )
    display = Display(color, hlg_peak, hdr_white)
    if sdr_delta_e00 and display.hdr:
        raise ValueError("CIEDE2000 scoring requires sRGB")
    if capture_matte not in ("black", "white") or (capture_matte == "white" and not capture):
        raise ValueError("capture matte applies to linear readback only")
    first_matte = capture_matte if capture else "black"
    views = {name: View() for name in ((first_matte,) if capture else ("black", "white"))}
    sse = peak = alpha_peak = compared = 0
    capture_alpha_error = 0.0
    for slot, shown in enumerate(indices):
        if shown is None:
            continue
        a, b = ref[slot % n], test[shown % n]
        exact = not capture and np.array_equal(a, b)
        if capture:
            if not np.isfinite(b).all() or np.any(b[..., :3] < 0):
                raise ValueError("invalid Metal linear-light frame")
            capture_alpha_error = max(capture_alpha_error, float(np.max(np.abs(b[..., 3] - 1))))
        elif not exact:
            sq, mx, ax = raw_stats(a, b, display.hdr)
            sse += sq
            peak, alpha_peak = max(peak, mx), max(alpha_peak, ax)
        first = picture(a, b, display, first_matte == "white", exact, capture, sdr_delta_e00)
        views[first_matte].add(slot, first, width * height)
        if not capture:
            mask = 192 if display.hdr else 255
            opaque = exact or (np.all(a[..., 3] >= mask) and np.all(b[..., 3] >= mask))
            white = first if opaque else picture(a, b, display, True, exact, sdr_delta_e00=sdr_delta_e00)
            views["white"].add(slot, white, width * height)
        compared += 1
    if not compared:
        raise ValueError("no visible frames in trace")
    maximum = 1023 if display.hdr else 255
    out = {
        "protocol": "QuaLix playback quality",
        "width": width,
        "height": height,
        "fps": str(fps),
        "color": color,
        "clip_frames": n,
        "scored_slots": compared,
        "timing": timing,
        "display": {
            "black_nits": 0,
            "sdr_white_nits": 100,
            "hdr_matte_white_nits": hdr_white,
            "hlg_peak_nits": hlg_peak,
            "hlg_system_gamma": display.gamma,
        },
        "views": {name: view.summary(width * height, display.hdr) for name, view in views.items()},
        "numpy": np.__version__,
        "scipy": scipy.__version__,
    }
    if capture:
        out.update(
            stage="metal_linear_readback",
            capture_matte=capture_matte,
            output_alpha_peak_error=capture_alpha_error,
            linear_units={"srgb8": "relative to SDR white", "pq10": "cd/m2", "hlg10": "scene relative"}[
                color
            ],
        )
    else:
        out.update(
            stage="packed_pixels",
            rgb_psnr_db=10 * math.log10(maximum**2 * 3 * width * height * compared / sse)
            if sse
            else None,
            bit_exact_on_scored_slots=sse == 0 and alpha_peak == 0,
            rgb_peak_error=peak,
            alpha_peak_error=alpha_peak,
        )
    if per_frame:
        out["per_frame"] = {}
        for name, view in views.items():
            flicker = {end: math.sqrt(mse) for end, mse in view.transitions}
            out["per_frame"][name] = [
                {"slot": i, "shown_ordinal": indices[i], **row, "temporal_error_rms": flicker.get(i)}
                for i, row in view.frames
            ]
    if sdr_delta_e00:
        import skimage
        out["scikit_image"] = skimage.__version__
    return out
