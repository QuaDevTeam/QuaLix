import struct
import subprocess

from media_fixtures import CLI, FF, MediaCase, call


class FormatImport(MediaCase):
    def test_real_containers_and_codecs(self):
        configs = [
            ("libx264", "mp4", ["-pix_fmt", "yuv420p"]),
            (
                "libx265",
                "mov",
                ["-x265-params", "log-level=error:pools=1", "-pix_fmt", "yuv420p10le"],
            ),
            ("libvpx", "webm", ["-deadline", "realtime"]),
            ("libvpx-vp9", "webm", ["-deadline", "realtime", "-cpu-used", "8"]),
            ("libsvtav1", "mkv", ["-preset", "12"]),
            ("mpeg2video", "ts", []),
            ("mpeg4", "avi", []),
            ("mjpeg", "avi", []),
            ("ffv1", "mkv", []),
            ("prores_ks", "mov", ["-profile:v", "4", "-pix_fmt", "yuva444p10le"]),
            ("wrapped_avframe", "y4m", []),
        ]
        encoders = call(*FF, "-encoders").decode()
        for codec, ext, opts in configs:
            with self.subTest(codec=codec):
                if not any(
                    line.split()[1:2] == [codec] for line in encoders.splitlines()
                ):
                    self.skipTest(f"local FFmpeg lacks test encoder {codec}")
                src = self.root / (codec + "." + ext)
                call(
                    *FF,
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=s=64x64:r=24000/1001",
                    "-frames:v",
                    "6",
                    "-c:v",
                    codec,
                    *opts,
                    src,
                )
                h, pixels, _, _ = self.transcode(src, name=codec)
                self.assertEqual(
                    (h.width, h.height, h.count, h.num, h.den), (64, 64, 6, 24000, 1001)
                )
                self.assertNotEqual(pixels[:16384], pixels[-16384:])

    def test_webm_vp9_alpha(self):
        w, h = 32, 16
        raw = (
            bytes([80]) * (w * h)
            + bytes([128]) * (w * h // 2)
            + bytes([0, 85, 170, 255]) * (w * h // 4)
        )
        src = self.source(
            "ui.webm", raw, "yuva420p", "32x16", "-c:v", "libvpx-vp9", "-lossless", "1"
        )
        _, pixels, _, _ = self.transcode(src)
        self.assertEqual(pixels[3::4], raw[-w * h :])

    def test_audio_only_corrupt_and_existing_outputs(self):
        src = self.root / "audio.mka"
        call(*FF, "-f", "lavfi", "-i", "anullsrc", "-t", "0.2", "-c:a", "flac", src)
        self.assertIn("no matching video", self.rejects(src))
        bad = self.root / "damaged.mov"
        bad.write_bytes(b"unreadable movie")
        self.rejects(bad)
        dest = self.root / "existing.qlx"
        dest.write_bytes(b"existing asset")
        p = subprocess.run([CLI, "encode", bad, dest], capture_output=True, check=False)
        self.assertNotEqual(p.returncode, 0)
        self.assertEqual(dest.read_bytes(), b"existing asset")

    def test_decoder_failure_after_first_key_discards_partial_output(self):
        raw = b"".join(bytes([v, v, v, 255]) * 64 for v in (0, 96, 192))
        source = self.source("frames.mov", raw, "rgba", "8x8", "-c:v", "png")
        _, _, clip, _ = self.transcode(source, "--key-interval", "1", name="keys")
        data = bytearray(clip.read_bytes())
        second_key = struct.unpack_from("<Q", data, len(data) - 16)[0]
        data[second_key + 6] = 0xFF
        damaged = self.root / "damaged.qlx"
        damaged.write_bytes(data)
        self.rejects(damaged)

    def test_concurrent_no_clobber(self):
        rgba = bytes([24, 48, 72, 255]) * 64 * 4
        src = self.source("clip.mov", rgba, "rgba", "8x8", "-c:v", "png")
        dest = self.root / "shared.qlx"
        argv = [CLI, "encode", src, dest]
        with (
            subprocess.Popen(
                argv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE
            ) as a,
            subprocess.Popen(
                argv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE
            ) as b,
        ):
            a.communicate()
            b.communicate()
        self.assertEqual(sorted([a.returncode, b.returncode]), [0, 1])
        self.assertEqual(call(CLI, "decode", dest, "-"), rgba)
        self.assertFalse(list(self.root.glob("*.partial")))

    def test_attached_cover_is_not_selected_as_video(self):
        cover = self.source(
            "cover.png",
            bytes([12, 48, 144, 255]) * 64,
            "rgba",
            "8x8",
            "-frames:v",
            "1",
            "-c:v",
            "png",
        )
        src = self.root / "album.m4a"
        call(
            *FF,
            "-f",
            "lavfi",
            "-i",
            "anullsrc",
            "-i",
            cover,
            "-t",
            "0.25",
            "-map",
            "0:a:0",
            "-map",
            "1:v:0",
            "-c:a",
            "aac",
            "-c:v",
            "png",
            "-disposition:v:0",
            "attached_pic",
            src,
        )
        self.assertIn("no matching video", self.rejects(src))
