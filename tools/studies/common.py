import hashlib
import math
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
QLX = str(ROOT / "target/release/qualix")
FF = ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-filter_threads", "1"]
GOP = 24


def run(args, **kwargs):
    return subprocess.run([str(a) for a in args], check=True, **kwargs)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def pct(values, p):
    return sorted(values)[math.ceil(len(values) * p) - 1]


def process_cost(start, usage):
    wall = (time.perf_counter_ns() - start) / 1e9
    cpu = usage.ru_utime + usage.ru_stime
    return {
        "wall_s": wall, "cpu_s": cpu, "cpu_pct_one_core": 100 * cpu / wall,
        "peak_rss_bytes": usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
    }


def timed_encode(cmd, *, cwd=None):
    # Files also handle encoders whose diagnostic output exceeds a pipe buffer.
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        start = time.perf_counter_ns()
        child = subprocess.Popen([str(a) for a in cmd], stdout=out, stderr=err, cwd=cwd)
        _, status, usage = os.wait4(child.pid, 0)
        cost = process_cost(start, usage)
        child.returncode = os.waitstatus_to_exitcode(status)
        if child.returncode:
            err.seek(0)
            raise subprocess.CalledProcessError(child.returncode, cmd, stderr=err.read())
        out.seek(0)
        return cost, out.read()


def timed_decode(cmd, frame_bytes, count):
    # Each decoder delivers complete frames in the same format through this pipe.
    # Consumer time between reads is included. Hashes are checked separately.
    buf = bytearray(frame_bytes)
    intervals = []
    start = previous = time.perf_counter_ns()
    child = subprocess.Popen([str(a) for a in cmd], stdout=subprocess.PIPE)
    try:
        while (n := child.stdout.readinto(buf)):
            now = time.perf_counter_ns()
            if n != frame_bytes:
                raise ValueError("decoder returned a partial frame")
            intervals.append(now - previous)
            previous = now
    finally:
        child.stdout.close()
        _, status, usage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
    cost = process_cost(start, usage)
    if child.returncode or len(intervals) != count:
        raise ValueError(f"decode failed, exited {child.returncode}, delivered {len(intervals)}/{count}")
    steady = intervals[1:] or intervals
    return {
        **cost,
        "first_delivered_ms": intervals[0] / 1e6,
        "delivery_p95_ms": pct(steady, .95) / 1e6, "delivery_p99_ms": pct(steady, .99) / 1e6,
        "gpu_utilization_pct": None,
    }
