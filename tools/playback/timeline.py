import math
from bisect import bisect_right
from fractions import Fraction
from itertools import pairwise

from playback.display import COLORS


def presentation_slots(trace, width, height, color, frames, fps):
    if (trace["kind"], trace["width"], trace["height"], trace["color"], trace["clip_frames"]) != (
        "presentation",
        width,
        height,
        COLORS[color],
        frames,
    ) or Fraction(trace["fps_num"], trace["fps_den"]) != fps:
        raise ValueError("trace does not match source geometry, color, frame count or frame rate")
    count = trace["timeline_frames"]
    if type(count) is not int or count < 1:
        raise ValueError("invalid presentation timeline length")
    events = sorted(trace["events"])
    if not events or any(
        not math.isfinite(t) or t < 0 or type(i) is not int or not 0 <= i < count for t, i in events
    ):
        raise ValueError("missing or invalid presentation events")
    times = [t for t, _ in events]
    if any(a >= b for a, b in pairwise(times)):
        raise ValueError("ambiguous presentation timestamps")
    period = float(1 / fps)
    origin = times[0] - events[0][1] * period
    indices = []
    for n in range(count):
        pos = bisect_right(times, origin + (n + 0.5) * period) - 1
        indices.append(events[pos][1] if pos >= 0 else None)
    return indices, {
        "slots": count,
        "callbacks": len(events),
        "unobserved_slots": indices.count(None),
        "wrong_frame_slots": sum(i is not None and i != n for n, i in enumerate(indices)),
        "held_slots": sum(a == b and b is not None for a, b in pairwise(indices)),
        "first_callback_s": times[0],
        "first_ordinal": events[0][1],
        "reference_origin_s": origin,
        "sample_phase": 0.5,
    }
