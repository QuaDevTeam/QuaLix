from media_fixtures import FF, MediaCase, call


class TimingImport(MediaCase):
    def test_pal_and_ntsc_preserve_both_fields_in_time_order(self):
        values = [16, 41, 65, 89, 113, 137, 161, 185, 209, 235]
        width = 720
        for mode, height, rate, num, den in [
            ("interleave_top", 576, "50", 50, 1),
            ("interleave_bottom", 480, "60000/1001", 60000, 1001),
        ]:
            raw = b"".join(bytes([v]) * width * height for v in values)
            src = self.source(
                mode + ".mkv",
                raw,
                "gray",
                f"{width}x{height}",
                "-vf",
                "tinterlace=mode=" + mode,
                "-c:v",
                "ffv1",
                rate=rate,
            )
            h, pixels, _, _ = self.transcode(
                src, "--input-transfer", "srgb", "--input-primaries", "bt709", name=mode
            )
            self.assertEqual((h.count, h.num, h.den), (10, num, den))
            self.assertEqual((h.width, h.height), (width, height))
            self.assertEqual(
                list(pixels[4 * (width * 24 + 16) :: 4 * width * height]), values
            )

    def test_vfr_preserves_gap_and_last_frame(self):
        values = [0, 64, 128, 192]
        raw = b"".join(bytes([v, v, v, 255]) * 64 for v in values)
        src = self.source(
            "vfr.mov",
            raw,
            "rgba",
            "8x8",
            "-vf",
            "setpts='if(lt(N,2),N,N+2)'",
            "-fps_mode",
            "vfr",
            "-c:v",
            "png",
            rate="10",
        )
        h, pixels, _, _ = self.transcode(src, "--fps", "10")
        self.assertEqual((h.num, h.den, h.count), (10, 1, 6))
        self.assertEqual(list(pixels[:: 4 * 64]), [0, 64, 64, 64, 128, 192])
        h, _, _, _ = self.transcode(src, name="automatic-rate")
        self.assertLessEqual(abs(h.count * h.den / h.num - 0.6), h.den / h.num)

    def test_rotation_and_nonsquare_pixels(self):
        pixels = b"".join(bytes([i * 40] * 3 + [255]) for i in range(6))
        base = self.source(
            "base.mov",
            pixels,
            "rgba",
            "3x2",
            "-vf",
            "setsar=2/1",
            "-c:v",
            "png",
            rate="30000/1001",
        )
        oriented = self.root / "oriented.mov"
        call(*FF, "-display_rotation", "90", "-i", base, "-c", "copy", oriented)
        h, out, _, _ = self.transcode(oriented)
        self.assertEqual(
            (h.width, h.height, h.num, h.den, h.count), (2, 6, 30000, 1001, 1)
        )
        # Opposite corners verify the sign of the display rotation after resampling.
        for actual, expected in [
            (out[0], 80),
            (out[4], 200),
            (out[-8], 0),
            (out[-4], 120),
        ]:
            self.assertLessEqual(abs(actual - expected), 6)

    def test_default_track_and_explicit_global_index(self):
        rgba = lambda value: bytes([value, value, value, 255]) * 64
        a = self.source("a.mov", rgba(42), "rgba", "8x8", "-c:v", "png")
        b = self.source("b.mov", rgba(172), "rgba", "8x8", "-c:v", "png")
        src = self.root / "tracks.mkv"
        call(
            *FF,
            "-i",
            a,
            "-i",
            b,
            "-map",
            "0:v",
            "-map",
            "1:v",
            "-disposition:v:0",
            "0",
            "-disposition:v:1",
            "default",
            "-c",
            "copy",
            src,
        )
        for wanted, flags in [(172, []), (42, ["--stream", "0"])]:
            _, pixels, _, _ = self.transcode(src, *flags, name=str(wanted))
            self.assertEqual(pixels, rgba(wanted))
        self.assertIn("no matching video", self.rejects(src, "--stream", "9"))

    def test_high_fractional_rate_with_fine_and_rounded_container_clocks(self):
        raw = b"".join(bytes([i * 30, 0, 0, 255]) * 64 for i in range(6))
        for ext, options in [
            ("nut", []),
            ("mov", []),
            ("mkv", ["--fps", "120000/1001"]),
        ]:
            with self.subTest(container=ext):
                src = self.source(
                    "high." + ext,
                    raw,
                    "rgba",
                    "8x8",
                    "-r",
                    "120000/1001",
                    "-c:v",
                    "png",
                    rate="120000/1001",
                )
                head, decoded, _, _ = self.transcode(src, *options, name=ext)
                self.assertEqual((head.num, head.den, head.count), (120000, 1001, 6))
                self.assertEqual(decoded, raw)

    def test_off_grid_vfr_uses_the_picture_already_presented(self):
        values = [24, 76, 128, 192]
        raw = b"".join(bytes([v, v, v, 255]) * 64 for v in values)
        src = self.source(
            "off-grid.mov",
            raw,
            "rgba",
            "8x8",
            "-vf",
            "setpts='if(lt(N,2),N*3,N*3+1)'",
            "-fps_mode",
            "vfr",
            "-c:v",
            "png",
            rate="25",
        )
        h, decoded, _, _ = self.transcode(src, "--fps", "10")
        # Input PTS 0, .12, .28, .40. Sample at 0, .1, .2, .3, .4.
        self.assertEqual((h.count, list(decoded[::256])), (5, [24, 24, 76, 128, 192]))
