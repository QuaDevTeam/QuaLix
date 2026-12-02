import json
import math
import struct

from media_fixtures import CLI, MediaCase, call


class ColorImport(MediaCase):
    def test_bt709_transfer_and_saturated_chroma(self):
        def srgb(encoded):
            e = min(1, max(0, encoded))
            linear = e / 4.5 if e < 0.081 else ((e + 0.099) / 1.099) ** (1 / 0.45)
            out = (
                12.92 * linear
                if linear <= 0.0031308
                else 1.055 * linear ** (1 / 2.4) - 0.055
            )
            return round(out * 255)

        tags = ["--input-primaries", "bt709", "--input-transfer", "bt709"]
        raw = self.root / "ramp.raw"
        ramp = [(v, 255 - v, 255, v) for v in range(256)]
        raw.write_bytes(bytes(c for pixel in ramp for c in pixel))
        _, pixels, _, _ = self.transcode(raw, "--raw", "rgba", "16x16", "24", *tags)
        expected = bytes(
            c
            for r, g, b, a in ramp
            for c in (srgb(r / 255), srgb(g / 255), srgb(b / 255), a)
        )
        self.assertEqual(pixels, expected)

        # Limited BT.709 YUV with blue beyond the gamut boundary and green close to black.
        raw.write_bytes(bytes([32]) * 16 + bytes([241]) * 16 + bytes([111]) * 16)
        _, pixels, _, _ = self.transcode(
            raw,
            "--raw",
            "yuv444p",
            "4x4",
            "24",
            *tags,
            "--input-matrix",
            "bt709",
            "--input-range",
            "limited",
            name="blue",
        )
        y, u, v = 16 / 219, 113 / 224, -17 / 224
        r, b = y + 1.5748 * v, y + 1.8556 * u
        g = (y - 0.2126 * r - 0.0722 * b) / 0.7152
        for found, wanted in zip(
            pixels[:4], (srgb(r), srgb(g), srgb(b), 255), strict=True
        ):
            self.assertLessEqual(abs(found - wanted), 1)

    def test_exact_rgba_and_native_remaster_use_same_encoder(self):
        rgba = bytes(i % 256 for i in range(3 * 64 * 32 * 4))
        src = self.source(
            "overlay.mkv", rgba, "rgba", "64x32", "-c:v", "ffv1", "-pix_fmt", "bgra"
        )
        h, pixels, clip, _ = self.transcode(src, "--key-interval", "2")
        self.assertEqual((h.color, h.gop, h.count, pixels), (1, 2, 3, rgba))
        raw = self.root / "master.raw"
        raw.write_bytes(rgba)
        exact = self.root / "raw.qlx"
        call(CLI, "encode-raw", raw, exact, "64", "32", "24", "srgb8", "2")
        self.assertEqual(exact.read_bytes(), clip.read_bytes())
        _, restored, _, _ = self.transcode(clip, "--quality", "0", name="again")
        self.assertEqual(restored, rgba)
        p, mastered, _, report = self.transcode(
            src, "--quality", "perceptual", name="auto"
        )
        self.assertEqual(json.loads(report)["selected_q"], p.q)
        self.assertEqual(mastered[3::4], rgba[3::4])

    def test_limited_range_and_matrix_601_709(self):
        plane = 16 * 16
        yuv = b"".join(bytes([v]) * plane for v in (81, 90, 240))
        src = self.source("broadcast.nut", yuv, "yuv444p", "16x16", "-c:v", "rawvideo")
        for name, kr, kb in [("smpte170m", 0.299, 0.114), ("bt709", 0.2126, 0.0722)]:
            _, pixels, _, _ = self.transcode(
                src,
                "--input-range",
                "limited",
                "--input-matrix",
                name,
                "--input-primaries",
                "bt709",
                "--input-transfer",
                "srgb",
                name=name,
            )
            y, cb, cr = (81 - 16) / 219, (90 - 128) / 224, (240 - 128) / 224
            r, b = y + 2 * (1 - kr) * cr, y + 2 * (1 - kb) * cb
            g = (y - kr * r - kb * b) / (1 - kr - kb)
            for found, unit in zip(pixels[:3], (r, g, b), strict=True):
                self.assertLessEqual(abs(found - round(255 * max(0, min(1, unit)))), 2)

    def test_linear_display_p3_to_srgb(self):
        # D65 linear Display P3 -> linear Rec.709, then the sRGB signal curve.
        rgba = bytes((128, 64, 32, 255)) * 64
        src = self.source("p3.mov", rgba, "rgba", "8x8", "-c:v", "png")
        _, pixels, _, _ = self.transcode(
            src, "--input-primaries", "smpte432", "--input-transfer", "linear"
        )
        linear = [128 / 255, 64 / 255, 32 / 255]
        for value, row in zip(
            pixels[:3],
            (
                (1.22494, -0.22494, 0),
                (-0.04206, 1.04206, 0),
                (-0.01964, -0.07864, 1.09828),
            ),
            strict=True,
        ):
            x = sum(a * b for a, b in zip(linear, row, strict=True))
            self.assertLessEqual(
                abs(value - round(255 * (1.055 * math.pow(x, 1 / 2.4) - 0.055))), 2
            )

    def test_hdr_all_ten_bit_codes_and_alpha(self):
        rgb = [(i, 1023 - i, (359 * i) % 1024) for i in range(1024)]
        a = [(i % 4) * 341 for i in range(1024)]
        packed = b"".join(
            struct.pack("<I", r | (g << 10) | (b << 20) | ((v // 341) << 30))
            for (r, g, b), v in zip(rgb, a, strict=True)
        )
        planes = [list(c) for c in zip(*rgb, strict=True)]
        planar = b"".join(
            struct.pack("<1024H", *p) for p in (planes[1], planes[2], planes[0], a)
        )
        for transfer, profile in [("smpte2084", 2), ("arib-std-b67", 3)]:
            src = self.source(
                transfer + ".mkv",
                planar,
                "gbrap10le",
                "32x32",
                "-c:v",
                "ffv1",
                "-vf",
                f"setparams=colorspace=gbr:range=pc:color_primaries=bt2020:color_trc={transfer}",
            )
            h, pixels, _, _ = self.transcode(src, name=transfer)
            self.assertEqual(h.color, profile)
            self.assertEqual(pixels, packed)

    def test_limited_yuv_hdr_black_midpoint_white(self):
        width, height = 48, 16
        y = [64] * 16 + [502] * 16 + [940] * 16
        planar = struct.pack(f"<{width * height}H", *(y * height)) + struct.pack(
            "<H", 512
        ) * (width * height // 2)
        for transfer, profile in [("smpte2084", 2), ("arib-std-b67", 3)]:
            src = self.source(
                transfer + ".mkv",
                planar,
                "yuv420p10le",
                "48x16",
                "-c:v",
                "ffv1",
                "-vf",
                f"setparams=colorspace=bt2020nc:range=tv:color_primaries=bt2020:color_trc={transfer}",
            )
            h, pixels, _, _ = self.transcode(src, name=transfer)
            self.assertEqual(h.color, profile)
            for x, expected in ((8, 0), (24, 512), (40, 1023)):
                word = struct.unpack_from("<I", pixels, 4 * (width * 8 + x))[0]
                for shift in (0, 10, 20):
                    self.assertLessEqual(abs(((word >> shift) & 1023) - expected), 2)
                self.assertEqual(word >> 30, 3)

    def test_premultiplied_input_becomes_straight_alpha(self):
        src = self.source(
            "premul.mov", bytes([32, 64, 16, 128]) * 64, "rgba", "8x8", "-c:v", "png"
        )
        _, out, _, _ = self.transcode(src, "--input-alpha", "premultiplied")
        for value, expected in zip(out[:4], (64, 128, 32, 128), strict=True):
            self.assertLessEqual(abs(value - expected), 1)

    def test_headerless_p010_and_nv12(self):
        w, h = 48, 16
        for fmt, max_y, mid_y, black_y, uv, transfer, color in [
            ("p010le", 940, 502, 64, 512, "smpte2084", 2),
            ("nv12", 235, 126, 16, 128, "srgb", 1),
        ]:
            codes = ([black_y] * 16 + [mid_y] * 16 + [max_y] * 16) * h + [uv] * (
                w * h // 2
            )
            frame = (
                b"".join(struct.pack("<H", v << 6) for v in codes)
                if fmt == "p010le"
                else bytes(codes)
            )
            src = self.root / (fmt + ".raw")
            src.write_bytes(frame * 3)
            options = [
                "--raw",
                fmt,
                "48x16",
                "60000/1001",
                "--input-transfer",
                transfer,
                "--input-matrix",
                "bt2020nc" if color == 2 else "bt709",
                "--input-range",
                "limited",
            ]
            head, pixels, _, _ = self.transcode(src, *options, name=fmt)
            self.assertEqual(
                (head.color, head.num, head.den, head.count), (color, 60000, 1001, 3)
            )
            for col, target in (
                (8, 0),
                (24, 512 if color == 2 else 128),
                (40, 1023 if color == 2 else 255),
            ):
                word = struct.unpack_from("<I", pixels, 4 * (w * 8 + col))[0]
                self.assertLessEqual(
                    abs((word & (1023 if color == 2 else 255)) - target), 1
                )
            src.write_bytes(frame + b"truncated")
            self.rejects(src, *options)
