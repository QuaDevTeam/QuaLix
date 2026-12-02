import math

import numpy as np
from scipy.ndimage import gaussian_filter

from playback.display import SRGB_TO_XYZ, channels


def ssim_map(a, b):
    def window(x):
        return gaussian_filter(x, sigma=1.5, radius=5)

    x, y = window(a), window(b)
    xx, yy, xy = x * x, y * y, x * y
    return (
        (2 * xy + 0.01**2)
        * (2 * (window(a * b) - xy) + 0.03**2)
        / ((xx + yy + 0.01**2) * (window(a * a) - xx + window(b * b) - yy + 0.03**2))
    )


def picture(ref, test, display, white, identical, capture=False, sdr_delta_e00=False):
    h, w = ref.shape[:2]
    windows = max(0, h - 10) * max(0, w - 10)
    if identical:
        row = {"ssim": 1.0 if windows else None}
        if display.hdr or sdr_delta_e00:
            row.update(de_mean=0.0, de_p95=0.0, de_max=0.0, de_over_one=0)
        return row, None
    error = np.empty((h, w), dtype=np.float32)
    delta = np.empty((h, w), dtype=np.float32) if display.hdr or sdr_delta_e00 else None
    if sdr_delta_e00:
        from skimage.color import deltaE_ciede2000, xyz2lab
    ssim_sum = 0.0
    linear_sse = linear_max = 0.0
    for start in range(0, h, 128):
        end = min(start + 128, h)
        lo, hi = max(0, start - 5), min(h, end + 5)
        inner = slice(start - lo, end - lo)
        ref_light = display.light(ref[lo:hi], white)
        if capture:
            test_light = test[lo:hi, ..., :3].astype(np.float64)
            if display.color == "pq10":
                test_light *= 100  # Metal layer unit to absolute cd/m²
            diff = test_light[inner] - ref_light[inner]
            linear_sse += np.square(diff).sum()
            linear_max = max(linear_max, float(np.abs(diff).max()))
        else:
            test_light = display.light(test[lo:hi], white)
        a, p = display.appearance(ref_light)
        b, q = display.appearance(test_light)
        error[start:end] = b[inner] - a[inner]
        first, last = max(start, 5), min(end, h - 5)
        if windows and first < last:
            ssim_sum += ssim_map(a, b)[first - lo : last - lo, 5:-5].sum(dtype=np.float64)
        if display.hdr:
            delta[start:end] = 720 * np.linalg.norm(p[inner] - q[inner], axis=-1)
        elif sdr_delta_e00:
            lab_a = xyz2lab(ref_light[inner] @ SRGB_TO_XYZ.T)
            lab_b = xyz2lab(test_light[inner] @ SRGB_TO_XYZ.T)
            delta[start:end] = deltaE_ciede2000(lab_a, lab_b)
    stats = {"ssim": float(ssim_sum / windows) if windows else None}
    if capture:
        stats.update(linear_rgb_mse=float(linear_sse / (3 * w * h)), linear_rgb_max=linear_max)
    if delta is not None:
        stats.update(
            de_mean=float(delta.mean(dtype=np.float64)),
            de_p95=float(np.percentile(delta, 95)),
            de_max=float(delta.max()),
            de_over_one=int(np.count_nonzero(delta > 1)),
        )
    return stats, error


def raw_stats(a, b, hdr):
    rgb_sse = rgb_max = alpha_max = 0
    for start in range(0, a.shape[0], 128):
        r, alpha = channels(a[start : start + 128], hdr)
        t, beta = channels(b[start : start + 128], hdr)
        d = r.astype(np.int16) - t.astype(np.int16)
        rgb_sse += int(np.square(d, dtype=np.int32).sum(dtype=np.int64))
        rgb_max = max(rgb_max, int(np.abs(d).max()))
        alpha_max = max(alpha_max, int(np.abs(alpha.astype(np.int16) - beta.astype(np.int16)).max()))
    return rgb_sse, rgb_max, alpha_max


class View:
    def __init__(self):
        self.frames = []
        self.previous = None
        self.previous_slot = -2
        self.transitions = []

    def add(self, slot, result, pixels):
        row, error = result
        self.frames.append((slot, row))
        if slot == self.previous_slot + 1:
            delta = (
                self.previous
                if error is None
                else error
                if self.previous is None
                else error - self.previous
            )
            mse = np.square(delta, dtype=np.float64).sum() / pixels if delta is not None else 0.0
            self.transitions.append((slot, float(mse)))
        self.previous_slot = slot
        self.previous = error

    def summary(self, pixels, hdr):
        valid = [(i, row["ssim"]) for i, row in self.frames if row["ssim"] is not None]
        values = [v for _, v in valid]
        worst = min(valid, key=lambda p: p[1]) if valid else (None, None)
        worst_t = max(self.transitions, key=lambda p: p[1]) if self.transitions else (None, None)
        out = {
            "ssim_mean": float(np.mean(values)) if valid else None,
            "ssim_frame_p05": float(np.percentile(values, 5)) if valid else None,
            "ssim_worst": worst[1],
            "ssim_worst_slot": worst[0],
            "temporal_error_rms": math.sqrt(np.mean([m for _, m in self.transitions]))
            if self.transitions
            else None,
            "temporal_worst_rms": math.sqrt(worst_t[1]) if self.transitions else None,
            "temporal_worst_slot": worst_t[0],
            "transitions": len(self.transitions),
        }
        if "de_mean" in self.frames[0][1]:
            rows = [r for _, r in self.frames]
            i95, r95 = max(self.frames, key=lambda p: p[1]["de_p95"])
            prefix = "delta_e_itp" if hdr else "delta_e_00"
            out.update({
                f"{prefix}_mean": float(np.mean([r["de_mean"] for r in rows])),
                f"{prefix}_worst_frame_p95": r95["de_p95"],
                f"{prefix}_worst_p95_slot": i95,
                f"{prefix}_max": max(r["de_max"] for r in rows),
                f"{prefix}_fraction_above_1": sum(r["de_over_one"] for r in rows) / (pixels * len(rows)),
            })
        if "linear_rgb_mse" in self.frames[0][1]:
            out.update(
                linear_rgb_rmse=math.sqrt(np.mean([r["linear_rgb_mse"] for _, r in self.frames])),
                linear_rgb_peak_error=max(r["linear_rgb_max"] for _, r in self.frames),
            )
        return out
