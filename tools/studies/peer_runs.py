import subprocess
from fractions import Fraction

from studies.common import FF, GOP, timed_encode
from studies.peers import peers


def measure_peers(record, name, folder, src, dims, fmt, opaque, apple_encoders=False):
    w, h, fps, color = dims
    hdr = color != "srgb8"
    points = list(peers(opaque, hdr))
    if apple_encoders and opaque and not hdr:
        for family, codec, pixels in (("AVC-VT", "h264", "yuv420p"), ("HEVC-VT", "hevc", "yuv420p10le")):
            # Same requested rate per source pixel for both hardware encoders.
            rate = round(w * h * Fraction(fps) / 2)
            opts = ["-c:v", codec + "_videotoolbox", "-allow_sw", 0, "-b:v", rate, "-bf", 0]
            points.append((family, "420-target-0.5bpp", "mkv", pixels, opts, False))
    for family, setting, ext, pixels, opts, exact in points:
        clip = folder / f"{family}-{setting}.{ext}"
        yuv = pixels.startswith("yuv")
        matrix = "bt2020" if hdr else "bt709"
        trc = {"srgb8": "iec61966-2-1", "pq10": "smpte2084", "hlg10": "arib-std-b67"}[color]
        # Specify matrix and range on both sides of each RGB/YUV interchange.
        convert = (
            [
                "-vf",
                f"scale=in_range=pc:out_range=tv:out_color_matrix={matrix}:flags=accurate_rnd+full_chroma_int,format={pixels}",
            ]
            if yuv
            else []
        )
        restore = (
            [
                "-vf",
                f"scale=in_range=tv:out_range=pc:in_color_matrix={matrix}:flags=accurate_rnd+full_chroma_int,format={fmt}",
            ]
            if yuv
            else []
        )
        enc = FF + [
            "-f",
            "rawvideo",
            "-pixel_format",
            fmt,
            "-video_size",
            f"{w}x{h}",
            "-framerate",
            fps,
            "-i",
            src,
            "-an",
            *convert,
            *opts,
            "-pix_fmt",
            pixels,
            "-g",
            GOP,
            "-force_key_frames",
            f"expr:gte(n,n_forced*{GOP})",
            "-color_range",
            "tv" if yuv else "pc",
            "-colorspace",
            ("bt2020nc" if hdr else "bt709") if yuv else "rgb",
            "-color_primaries",
            "bt2020" if hdr else "bt709",
            "-color_trc",
            trc,
            "-threads:v",
            1,
            clip,
        ]
        decoder = ["-c:v", "libvpx-vp9"] if family == "VP9" and not opaque else []
        dec = FF + [
            "-hwaccel",
            "none",
            "-threads:v",
            1,
            *decoder,
            "-i",
            clip,
            "-an",
            *restore,
            "-pix_fmt",
            fmt,
            "-threads:v",
            1,
            "-f",
            "rawvideo",
            "-",
        ]
        try:
            record(family, setting, clip, enc, dec, exact, colors=pixels)
        except subprocess.CalledProcessError as e:
            raise RuntimeError(
                f"{name} {family} {setting}: {(e.stderr or b'').decode(errors='replace')[-2000:]}"
            ) from e


def measure_aom(record, folder, raw, dims, fmt):
    w, h, fps, _ = dims
    planes = folder / "source.gbr"
    preparation, _ = timed_encode(
        FF
        + [
            "-f",
            "rawvideo",
            "-pixel_format",
            "rgba",
            "-video_size",
            f"{w}x{h}",
            "-framerate",
            fps,
            "-i",
            raw,
            "-pix_fmt",
            "gbrp",
            "-threads:v",
            1,
            "-f",
            "rawvideo",
            planes,
        ]
    )
    for q in (0, 5, 12, 24, 36):
        clip = folder / f"AV1-rgb-{q}.ivf"
        enc = [
            "aomenc",
            "--codec=av1",
            "--i444",
            "--profile=1",
            f"--width={w}",
            f"--height={h}",
            f"--fps={fps}/1",
            "--bit-depth=8",
            "--input-bit-depth=8",
            "--color-primaries=bt709",
            "--transfer-characteristics=srgb",
            "--matrix-coefficients=identity",
            "--passes=1",
            "--end-usage=q",
            f"--cq-level={q}",
            f"--lossless={int(q == 0)}",
            f"--kf-min-dist={GOP}",
            f"--kf-max-dist={GOP}",
            "--lag-in-frames=0",
            "--threads=1",
            "--cpu-used=6",
            "--ivf",
            "--quiet",
            "-o",
            clip,
            planes,
        ]
        dec = FF + [
            "-hwaccel",
            "none",
            "-threads:v",
            1,
            "-i",
            clip,
            "-pix_fmt",
            fmt,
            "-threads:v",
            1,
            "-f",
            "rawvideo",
            "-",
        ]
        record("AV1", "rgb-lossless" if q == 0 else f"rgb-cq{q}", clip, enc, dec, q == 0,
               colors="gbrp", preparation=preparation)
