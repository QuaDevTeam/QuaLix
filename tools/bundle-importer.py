#!/usr/bin/env python3
"""Build a relocatable desktop QuaLix importer with its own FFmpeg tools."""

import argparse
import json
import os
import shutil
import stat
import subprocess
import tempfile
import zipfile
from pathlib import Path

from importer import cargo
from importer.sources import HERE, LOCK, digest, prepare
from importer.verify import smoke, system_links

ROOT = HERE.parents[1]
HOSTS = {
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
}
WINDOWS = "x86_64-pc-windows-gnu"


def pack(stage, out):
    out.mkdir(parents=True, exist_ok=True)
    name = stage.name + ".zip"
    with tempfile.NamedTemporaryFile(dir=out, prefix="." + name, delete=False) as file:
        temp = Path(file.name)
    try:
        with zipfile.ZipFile(temp, "w") as archive:
            for file in sorted(p for p in stage.rglob("*") if p.is_file()):
                info = zipfile.ZipInfo(file.relative_to(stage.parent).as_posix())
                info.create_system = 3
                mode = (
                    0o755
                    if file.parent.name == "media-tools"
                    or file.name in ("qualix", "qualix.exe")
                    else 0o644
                )
                info.external_attr = (stat.S_IFREG | mode) << 16
                if file.suffix not in (".xz", ".gz", ".bz2"):
                    info.compress_type = zipfile.ZIP_DEFLATED
                with file.open("rb") as source, archive.open(info, "w") as dest:
                    shutil.copyfileobj(source, dest)
        temp.chmod(0o644)
        os.replace(temp, out / name)
    finally:
        temp.unlink(missing_ok=True)
    return out / name


def main():
    rust = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(
        line.split()[1] for line in rust.splitlines() if line.startswith("host:")
    )
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--target",
        default=host,
        help="native macOS/Linux host or x86_64-pc-windows-gnu",
    )
    parser.add_argument("--out-dir", type=Path, default=ROOT / "target/dist")
    parser.add_argument("--cache", type=Path, default=ROOT / "target/importer-sources")
    parser.add_argument(
        "--offline", action="store_true", help="use only cached media and Cargo sources"
    )
    parser.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    args = parser.parse_args()
    target = args.target
    if host not in HOSTS or target not in (host, WINDOWS) or args.jobs < 1:
        parser.error(
            "build on native macOS/Linux for the current host or Windows x64, with positive --jobs"
        )
    env = dict(os.environ)
    if target.endswith("darwin"):
        env.setdefault("MACOSX_DEPLOYMENT_TARGET", "11.0")
    with tempfile.TemporaryDirectory(prefix="qualix-importer-") as tmp:
        work = Path(tmp).resolve()
        stage = work / ("qualix-importer-" + target)
        trees = work / "trees"
        prepare(args.cache.resolve(), trees, stage, args.offline)
        cli = cargo.build(ROOT, target, stage, args.offline, env)
        build = work / "build"
        build.mkdir()
        media = stage / "media-tools"
        subprocess.run(
            [
                "bash",
                stage / "sources/build-ffmpeg.sh",
                trees,
                media,
                target,
                str(args.jobs),
            ],
            cwd=build,
            env=env,
            check=True,
        )
        links = {
            p.name: system_links(p, target) for p in (cli, *sorted(media.iterdir()))
        }
        shutil.copyfile(ROOT / "tools/importer/README.md", stage / "README.md")
        shutil.copyfile(ROOT / "docs/content/docs/import.md", stage / "import.md")
        files = {
            p.relative_to(stage).as_posix(): digest(p)
            for p in sorted(stage.rglob("*"))
            if p.is_file()
        }
        (stage / "qualix-importer.json").write_text(
            json.dumps(
                {
                    "target": target,
                    "media_versions": {n: v["version"] for n, v in LOCK.items()},
                    "system_dependencies": links,
                    "sha256": files,
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )
        if target == host:
            smoke(stage, LOCK["ffmpeg"]["version"])
        path = pack(stage, args.out_dir)
        print(f"{path}  SHA-256 {digest(path)}")


if __name__ == "__main__":
    main()
