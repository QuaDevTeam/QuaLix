"""Check desktop runtime dependencies and exercise an import with an empty PATH."""

import binascii
import os
import re
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path


def system_links(binary, target):
    if target.endswith("darwin"):
        lines = subprocess.check_output(
            ["otool", "-L", binary], text=True
        ).splitlines()[1:]
        deps = [line.strip().split(" (", 1)[0] for line in lines]
        unexpected = [
            p for p in deps if not p.startswith(("/usr/lib/", "/System/Library/"))
        ]
    elif target.endswith("windows-gnu"):
        data = subprocess.check_output(
            ["x86_64-w64-mingw32-objdump", "-p", binary], text=True
        )
        deps = re.findall(r"DLL Name:\s*(\S+)", data)
        windows = {
            "advapi32",
            "bcrypt",
            "bcryptprimitives",
            "crypt32",
            "gdi32",
            "kernel32",
            "msvcrt",
            "ntdll",
            "ole32",
            "oleaut32",
            "psapi",
            "rpcrt4",
            "secur32",
            "shell32",
            "shlwapi",
            "ucrtbase",
            "user32",
            "userenv",
            "winmm",
            "ws2_32",
        }
        unexpected = [
            p
            for p in deps
            if Path(p.lower()).stem not in windows
            and not p.lower().startswith(("api-ms-win-", "ext-ms-win-"))
        ]
    else:
        lines = subprocess.check_output(["ldd", binary], text=True).splitlines()
        if any("not found" in line for line in lines):
            raise ValueError(f"unresolved dependency in {binary.name}: {lines}")
        deps = [Path(line.split()[0]).name for line in lines if line.strip()]
        system = re.compile(
            r"(?:linux-(?:gate|vdso).*|ld-linux.*|lib(?:c|m|dl|pthread|rt|gcc_s|resolv)\.so\..*)"
        )
        unexpected = [p for p in deps if not system.fullmatch(p)]
    if not deps or unexpected:
        raise ValueError(
            f"unexpected runtime dependencies for {binary.name}: {unexpected or deps}"
        )
    return sorted(deps)


def png_fixture():
    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", binascii.crc32(kind + data))
        )

    pixels = bytes([17, 45, 160, 255, 230, 70, 11, 128]) * 8
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">2I5B", 4, 4, 8, 6, 0, 0, 0))
        + chunk(
            b"IDAT",
            zlib.compress(
                b"".join(b"\0" + pixels[i : i + 16] for i in range(0, 64, 16))
            ),
        )
        + chunk(b"IEND", b"")
    )
    return png, pixels


def smoke(directory, version):
    suffix = ".exe" if os.name == "nt" else ""
    cli = directory / ("qualix" + suffix)
    with tempfile.TemporaryDirectory(prefix="qualix test ") as tmp:
        root = Path(tmp)
        env = {
            k: v for k, v in os.environ.items() if not k.startswith(("DYLD_", "LD_"))
        }
        env["PATH"] = str(root)

        def run(*args):
            return subprocess.run(
                args, cwd=root, env=env, check=True, stdout=subprocess.PIPE
            ).stdout

        for name in ("ffmpeg", "ffprobe"):
            tool = directory / "media-tools" / (name + suffix)
            if not run(tool, "-version").startswith(
                f"{name} version {version} ".encode()
            ):
                raise ValueError(f"unexpected {name} version")
        png, expected = png_fixture()
        src = root / "overlay test.png"
        dest = root / "overlay test.qlx"
        src.write_bytes(png)
        run(cli, "encode", src, dest)
        if run(cli, "decode", dest, "-") != expected:
            raise ValueError("bundled importer failed the RGBA round trip")
        raw = root / "premultiplied.rgba"
        raw.write_bytes(bytes([128, 0, 0, 128]) * 16)
        dest = root / "straight.qlx"
        run(
            cli,
            "encode",
            raw,
            dest,
            "--raw",
            "rgba",
            "4x4",
            "24",
            "--input-alpha",
            "premultiplied",
        )
        if run(cli, "decode", dest, "-") != bytes([255, 0, 0, 128]) * 16:
            raise ValueError(
                "bundled importer failed the premultiplied-alpha conversion"
            )
