#!/usr/bin/env python3
"""Measure a macOS QuaLix Metal playback process and device-wide AGX samples."""
import hashlib
import json
import os
import plistlib
import subprocess
import sys
import threading
import time


def sample_gpu(stop, samples):
    while not stop.is_set():
        r = subprocess.run(["ioreg", "-a", "-r", "-c", "AGXAccelerator", "-d", "1"],
                           capture_output=True, check=False)
        if r.returncode == 0:
            for device in plistlib.loads(r.stdout):
                value = device.get("PerformanceStatistics", {}).get("Device Utilization %")
                if isinstance(value, (float, int)):
                    samples.append(value)
                    break
        stop.wait(.2)


def main():
    external = sys.argv[1:2] == ["--external"]
    argv = sys.argv[2:] if external else sys.argv[1:]
    if sys.platform != "darwin" or len(argv) < 2:
        sys.exit("usage on macOS: python3 tools/measure-player.py [--external] PLAYER CLIP [PLAYER-ARGS...]")
    stop = threading.Event()
    samples = []
    start = time.perf_counter()
    child = subprocess.Popen(argv, stdout=subprocess.PIPE)
    sampler = threading.Thread(target=sample_gpu, args=(stop, samples))
    sampler.start()
    try:
        output = child.stdout.read()
        _, status, usage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
        wall = time.perf_counter() - start
    finally:
        stop.set()
        sampler.join()
    if child.returncode:
        sys.exit(child.returncode)
    data = {"player_exited_successfully": True} if external else json.loads(output)
    if "presentation_trace" in data:
        with open(argv[1], "rb") as clip:
            data["presentation_trace"]["encoded_sha256"] = hashlib.file_digest(clip, "sha256").hexdigest()
    data.update({"process_wall_s": wall, "process_peak_rss_bytes": usage.ru_maxrss,
                 "process_cpu_pct_one_core": 100 * (usage.ru_utime + usage.ru_stime) / wall,
                 "agx_device_pct_samples": samples or None,
                 "agx_device_pct_mean": sum(samples) / len(samples) if samples else None})
    print(json.dumps(data, indent=2))


if __name__ == "__main__":
    main()
