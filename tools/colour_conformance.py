#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["numpy>=1.26", "scipy>=1.11"]
# ///
"""Test independent colour anchors, full-code transport and optional actual Metal/SDK output."""

import argparse
import csv
import json
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from playback.display import COLORS, Display
from studies.common import QLX, ROOT, digest, run

VECTORS = ROOT / "tools/tests/colour-vectors.csv"


def anchors(color):
    with VECTORS.open() as f:
        return [row for row in csv.DictReader(f) if row["profile"] == color]


def pack(rgb, alpha, color):
    if color == "srgb8":
        return np.concatenate((rgb, alpha[..., None]), axis=-1).astype(np.uint8)
    r, g, b = np.moveaxis(rgb.astype(np.uint32), -1, 0)
    words = r | g << 10 | b << 20 | alpha.astype(np.uint32) << 30
    return words.astype("<u4").view(np.uint8).reshape(*alpha.shape, 4)


def pictures(color):
    maximum, opaque = (255, 255) if color == "srgb8" else (1023, 3)
    t, y, x = np.indices((3, 8, maximum + 1))
    # Odd multipliers permute every code. Include neutral and unrelated primaries,
    # partially transparent ramps and explicit standard patches at one known row.
    rgb = np.stack(
        [
            (x + 13 * t) % (maximum + 1),
            (7 * x + 3 * y + 47 * t) % (maximum + 1),
            (13 * x + 11 * y + 23 * t) % (maximum + 1),
        ],
        axis=-1,
    )
    rgb[:, 1] = rgb[:, 1, :, :1]
    alpha = np.where(y < 2, opaque, (x + y + t) % (opaque + 1))
    for i, row in enumerate(anchors(color)[::2]):
        rgb[:, -1, i] = [int(row[c]) for c in "rgb"]
        alpha[:, -1, i] = int(row["a"])
    return rgb, alpha, pack(rgb, alpha, color)


def check_anchors(color):
    rows = anchors(color)
    display = Display(color, 1000, 203)
    for row in rows:
        rgb = np.array([int(row[c]) for c in "rgb"])
        packed = pack(rgb[None, :], np.array([int(row["a"])]), color)
        expected = np.array([float(row["linear_" + c]) for c in "rgb"])
        white = row["white"] == "1"
        light = display.light(packed, white)[0]
        np.testing.assert_allclose(light, expected, rtol=2e-7, atol=1e-9, err_msg=str(row))
        if color != "srgb8":
            _, itp = display.appearance(light)
            expected = [float(row["axis" + str(n)]) for n in (1, 2, 3)]
            np.testing.assert_allclose(itp * 720, expected, atol=1e-4, rtol=0, err_msg=str(row))
    return len(rows)


def rejected(cmd, output):
    result = subprocess.run(list(map(str, cmd)), capture_output=True, check=False)
    if result.returncode == 0 or output.exists():
        raise ValueError(f"expected rejection with no published output: {cmd[1]}")


def planar_test(cli, folder, rgb, alpha):
    w, h = rgb.shape[2], rgb.shape[1]
    # Include every possible imported 10-bit alpha value and both sides of 170/171,
    # 511/512 and 852/853 in one frame. Packed alpha precision is two bits.
    _, _, x = np.indices(alpha.shape)
    for coverage in (False, True):
        form = "gbrap10le" if coverage else "gbrp10le"
        lanes = [rgb[..., i] for i in (1, 2, 0)]
        if coverage:
            lanes.append(x)
        planar = folder / (form + ".planes")
        np.stack(lanes, axis=1).astype("<u2").tofile(planar)
        packed = folder / (form + ".raw")
        run([cli, "pack10", planar, packed, w, h, form])
        a = (x + 170) // 341 if coverage else np.full_like(x, 3)
        expected = pack(rgb, a, "pq10")
        if packed.read_bytes() != expected.tobytes():
            raise ValueError("planar channel order, alpha thresholds or byte order differs")
        restored = folder / (form + ".restored")
        run([cli, "unpack10", packed, restored, w, h, form])
        if coverage:
            lanes[-1] = a * 341
        if restored.read_bytes() != np.stack(lanes, axis=1).astype("<u2").tobytes():
            raise ValueError("restored planar samples differ")
    bad = folder / "invalid.planes"
    # First frame good, out-of-range word in a later frame exercises partial cleanup.
    values = np.fromfile(planar, dtype="<u2")
    values[-1] = 1024
    values.tofile(bad)
    dest = folder / "invalid.raw"
    rejected([cli, "pack10", bad, dest, w, h, form], dest)


def check_pixels(actual, reference, color):
    # RGBA16Float output before the window compositor. PQ is in layer units
    # of 100 cd/m², SDR in reference whites and HLG in scene-relative light.
    atol = 0.0012 if color == "srgb8" else 2e-6
    rtol = 0 if color == "srgb8" else 0.0025
    if actual.shape != reference.shape or not np.all(np.isfinite(actual)):
        raise ValueError("invalid readback shape or values")
    np.testing.assert_allclose(actual, reference, atol=atol, rtol=rtol)
    return float(np.abs(actual - reference).max())


def layer_units(display, packed, white):
    linear = display.light(packed, white)
    return linear / 100 if display.color == "pq10" else linear


def negative_controls(color):
    rgb, alpha, packed = pictures(color)
    display = Display(color, 1000, 203)
    reference = layer_units(display, packed, False)
    top = 255 if color == "srgb8" else 1023
    low, high = (16, 235) if color == "srgb8" else (64, 940)
    narrow = np.rint((rgb - low) * (top / (high - low))).clip(0, top).astype(int)
    coverage = alpha[..., None] / (255 if color == "srgb8" else 3)
    errors = {
        "red_blue_swap": reference[..., ::-1],
        "video_range_expansion": layer_units(display, pack(narrow, alpha, color), False),
        "skipped_transfer": rgb / top * coverage,
        "alpha_in_signal_space": layer_units(
            display,
            pack(np.rint(rgb * coverage).astype(int), np.full_like(alpha, int(alpha.max())), color),
            False,
        ),
    }
    if color != "srgb8":
        other = Display("hlg10" if color == "pq10" else "pq10", 1000, 203)
        errors["wrong_hdr_transfer"] = layer_units(other, packed, False)
    for name, wrong in errors.items():
        try:
            check_pixels(wrong, reference, color)
        except AssertionError:
            continue
        raise ValueError(f"undetected control: {color} {name}")
    return list(errors)


def check_profile(color, folder, args):
    rgb, alpha, packed = pictures(color)
    frames, h, w, _ = packed.shape
    raw, clip = folder / "source.raw", folder / "dense.qlx"
    packed.tofile(raw)
    run([args.cli, "encode-raw", raw, clip, w, h, 24, color, 2, 0, "dense"])
    if clip.read_bytes()[6:8] != bytes([COLORS[color], 0]):
        raise ValueError("incorrect QLX color or quantization tag")
    if run([args.cli, "decode", clip, "-"], capture_output=True).stdout != packed.tobytes():
        raise ValueError("packed values differ from input")
    if color == "pq10":
        planar_test(args.cli, folder, rgb, alpha)
        altered = bytearray(clip.read_bytes())
        altered[6] = 4
        bad = folder / "bad-tag.qlx"
        bad.write_bytes(altered)
        dest = folder / "bad.raw"
        rejected([args.cli, "decode", bad, dest], dest)
    if color != "srgb8":
        planes = run([args.cli, "decode", clip, "-", "gbrap10le"], capture_output=True).stdout
        expected = np.stack([rgb[..., 1], rgb[..., 2], rgb[..., 0], alpha * 341], axis=1).astype("<u2")
        if planes != expected.tobytes():
            raise ValueError("decoder planar export differs")
    result = {
        "profile": color,
        "vectors": check_anchors(color),
        "source_sha256": digest(raw),
        "frames": frames,
        "pixels": frames * h * w,
        "codes_per_rgb_channel": w,
        "alpha_levels": int(np.unique(alpha).size),
        "detected_controls": negative_controls(color),
    }
    if args.wasm:
        run(["node", ROOT / "tools/smoke/colour-wasm.mjs", args.wasm, clip, raw, COLORS[color]])
        result["wasm_packed_and_seek"] = True
    if args.player:
        display = Display(color, 1000, 203)
        for matte in ("black", "white"):
            dest = folder / (matte + ".rgba16f")
            run([args.player, "--capture-linear", clip, dest, matte])
            readback = np.fromfile(dest, dtype="<f2").reshape(packed.shape)
            np.testing.assert_array_equal(readback[..., 3], 1)
            result[f"metal_{matte}_max_abs_layer_units"] = check_pixels(
                readback[..., :3].astype(float), layer_units(display, packed, matte == "white"), color
            )
        if args.layer:
            metrics = json.loads(run([args.player, clip, 1], capture_output=True, timeout=30).stdout)
            hdr = color != "srgb8"
            expected_space = (
                "kCGColorSpaceExtendedLinearITUR_2020" if hdr else "kCGColorSpaceExtendedLinearSRGB"
            )
            if (
                metrics["layer_color_space"] != expected_space
                or metrics["layer_wants_edr"] != hdr
                or metrics["layer_has_edr_metadata"] != hdr
            ):
                raise ValueError(f"layer color/EDR metadata mismatch: {metrics}")
            result["metal_layer"] = {
                key: metrics[key]
                for key in (
                    "device",
                    "layer_color_space",
                    "layer_wants_edr",
                    "layer_has_edr_metadata",
                    "screen_edr_headroom",
                    "present_callbacks",
                    "source_texture_bytes",
                    "device_allocated_bytes_peak_sample",
                )
            }
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--cli", type=Path, default=Path(QLX))
    p.add_argument("--wasm", type=Path)
    p.add_argument("--player", type=Path)
    p.add_argument(
        "--layer", action="store_true", help="open an actual macOS window and check layer configuration"
    )
    p.add_argument("--report", type=Path)
    args = p.parse_args()
    if args.layer and not args.player:
        p.error("--layer requires --player")
    with tempfile.TemporaryDirectory() as tmp:
        rows = []
        for color in COLORS:
            folder = Path(tmp) / color
            folder.mkdir()
            rows.append(check_profile(color, folder, args))
    report = {
        "suite": "QuaLix colour conformance",
        "goldens_sha256": digest(VECTORS),
        "decoder_wasm_sha256": digest(args.wasm) if args.wasm else None,
        "profiles": rows,
    }
    data = json.dumps(report, indent=2, allow_nan=False)
    if args.report:
        with args.report.open("x") as out:
            out.write(data + "\n")
    else:
        print(data)


if __name__ == "__main__":
    main()
