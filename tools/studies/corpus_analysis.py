"""Rate differences use measured complete files and the common finite quality interval."""

import math
import statistics

import numpy as np
from scipy.interpolate import PchipInterpolator


def frontier(rows, metric):
    pairs = []
    for r in rows:
        q = (
            r["psnr_db"]
            if metric == "psnr_db"
            else (-10 * math.log10(1 - r["ssim"]) if r["ssim"] < 1 else None)
        )
        pairs.append((r["actual_bps"], math.inf if q is None else q))
    result = []
    for rate, quality in sorted(pairs, key=lambda p: (p[0], -p[1])):
        if not math.isfinite(quality):
            break
        if not result or (rate > result[-1][0] and quality > result[-1][1]):
            result.append((rate, quality))
    return result


def compare(test, anchor, metric):
    a, b = frontier(test, metric), frontier(anchor, metric)
    result = {"qlx_points": len(a), "peer_points": len(b), "delta_percent": None}
    if min(len(a), len(b)) < 4:
        return dict(result, reason="fewer than four finite nondominated points")
    ra, qa = np.array(a).T
    rb, qb = np.array(b).T
    lo, hi = float(max(qa[0], qb[0])), float(min(qa[-1], qb[-1]))
    result["common_quality"] = [lo, hi] if lo < hi else []
    if hi - lo < 1:
        return dict(result, reason="less than 1 dB of common quality")
    ca = PchipInterpolator(qa, np.log(ra), extrapolate=False)
    cb = PchipInterpolator(qb, np.log(rb), extrapolate=False)
    delta = float(ca.integrate(lo, hi) - cb.integrate(lo, hi)) / (hi - lo)
    result.update(
        delta_percent=100 * math.expm1(delta),
        coverage_of_union=(hi - lo) / (max(qa[-1], qb[-1]) - min(qa[0], qb[0])),
    )
    if metric == "psnr_db":
        result["equal_psnr_bps"] = {
            str(q): {"qlx": math.exp(float(ca(q))), "peer": math.exp(float(cb(q)))}
            for q in (25, 30, 35, 38, 40, 45, 50)
            if lo <= q <= hi
        }
    return result


def summarize(values):
    valid = [v for v in values if v is not None]
    if not valid:
        return {
            "eligible": 0,
            "total": len(values),
            "qlx_smaller": 0,
            "geomean_percent": None,
        }
    return {
        "eligible": len(valid),
        "total": len(values),
        "qlx_smaller": sum(v < 0 for v in valid),
        "geomean_percent": 100
        * math.expm1(statistics.fmean(math.log1p(v / 100) for v in valid)),
        "median_percent": statistics.median(valid),
        "min_percent": min(valid),
        "max_percent": max(valid),
    }
