from studies.common import GOP


def peers(opaque, hdr):
    # family, setting, extension, target pixels, additional encoder arguments, exact contract.
    yield "FFV1", "level3", "mkv", "gbrap10le" if hdr else "bgra", ["-c:v", "ffv1", "-level", 3], True
    if not hdr:
        yield "UtVideo", "intra", "avi", "gbrp" if opaque else "gbrap", ["-c:v", "utvideo"], True
        yield "Animation", "rle", "mov", "argb", ["-c:v", "qtrle"], True
    if opaque and not hdr:
        for q in (0, 8, 16, 24):
            yield (
                "AVC",
                f"rgb-crf{q}",
                "mkv",
                "rgb24",
                [
                    "-c:v",
                    "libx264rgb",
                    "-preset",
                    "medium",
                    "-crf",
                    q,
                    "-bf",
                    0,
                    "-x264-params",
                    f"scenecut=0:keyint={GOP}:min-keyint={GOP}",
                ],
                q == 0,
            )
        for q in (0, 9, 18, 27):
            yield (
                "HEVC",
                f"rgb-{'lossless' if not q else 'crf' + str(q)}",
                "mkv",
                "gbrp",
                [
                    "-c:v",
                    "libx265",
                    "-preset",
                    "medium",
                    "-crf",
                    q,
                    "-x265-params",
                    f"log-level=error:pools=none:frame-threads=1:bframes=0:open-gop=0:scenecut=0:keyint={GOP}:lossless={int(q == 0)}",
                ],
                q == 0,
            )
        for q in (0, 4, 10, 22, 34):
            yield (
                "VP9",
                f"rgb-{'lossless' if not q else 'cq' + str(q)}",
                "mkv",
                "gbrp",
                [
                    "-c:v",
                    "libvpx-vp9",
                    "-lossless",
                    int(q == 0),
                    "-crf",
                    q,
                    "-b:v",
                    0,
                    "-deadline",
                    "good",
                    "-cpu-used",
                    3,
                    "-lag-in-frames",
                    0,
                    "-auto-alt-ref",
                    0,
                ],
                q == 0,
            )
        for q in (8, 20, 32):
            yield (
                "AV1",
                f"420-10-crf{q}",
                "mkv",
                "yuv420p10le",
                ["-c:v", "libsvtav1", "-preset", 8, "-crf", q, "-svtav1-params", "lp=1:pred-struct=1"],
                False,
            )
        for q in (8, 18, 28):
            yield (
                "AVC",
                f"420-crf{q}",
                "mkv",
                "yuv420p",
                [
                    "-c:v",
                    "libx264",
                    "-crf",
                    q,
                    "-preset",
                    "medium",
                    "-bf",
                    0,
                    "-x264-params",
                    f"scenecut=0:keyint={GOP}",
                ],
                False,
            )
            yield (
                "HEVC",
                f"420-10-crf{q}",
                "mkv",
                "yuv420p10le",
                [
                    "-c:v",
                    "libx265",
                    "-crf",
                    q,
                    "-preset",
                    "medium",
                    "-x265-params",
                    f"log-level=error:pools=none:frame-threads=1:bframes=0:open-gop=0:scenecut=0:keyint={GOP}",
                ],
                False,
            )
    if not opaque:
        for q in (0, 16, 32):
            yield (
                "VP9",
                f"rgba-{'lossless' if not q else 'cq' + str(q)}",
                "mkv",
                "gbrap10le" if hdr else "gbrap",
                [
                    "-c:v",
                    "libvpx-vp9",
                    "-strict",
                    "experimental",
                    "-lossless",
                    int(q == 0),
                    "-crf",
                    q,
                    "-b:v",
                    0,
                    "-deadline",
                    "good",
                    "-cpu-used",
                    3,
                    "-lag-in-frames",
                    0,
                    "-auto-alt-ref",
                    0,
                ],
                q == 0,
            )
    # Single, widely used intraframe mezzanine operating point, with an alpha plane.
    yield (
        "ProRes",
        "4444",
        "mov",
        "yuva444p10le",
        ["-c:v", "prores_ks", "-profile:v", "4444", "-alpha_bits", 16],
        False,
    )
