"""Fetch pinned archives and stage the exact sources used for the media tools."""

import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
LOCK = json.loads((HERE / "sources.json").read_text())


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def archive(spec, cache, offline):
    path = cache / spec["archive"]
    if not path.exists():
        if offline:
            raise ValueError(f"missing cached source: {path}")
        cache.mkdir(parents=True, exist_ok=True)
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
            temp = Path(tmp.name)
        try:
            with (
                urllib.request.urlopen(spec["url"], timeout=90) as source,
                temp.open("wb") as dest,
            ):
                shutil.copyfileobj(source, dest)
            if digest(temp) != spec["sha256"]:
                raise ValueError(f"download checksum mismatch: {spec['url']}")
            os.replace(temp, path)
        finally:
            temp.unlink(missing_ok=True)
    if digest(path) != spec["sha256"]:
        raise ValueError(f"cached source checksum mismatch: {path}")
    return path


def prepare(cache, trees, stage, offline):
    sources = stage / "sources"
    sources.mkdir(parents=True)
    trees.mkdir()
    for name, spec in LOCK.items():
        path = archive(spec, cache, offline)
        shutil.copyfile(path, sources / path.name)
        tree = trees / name
        tree.mkdir()
        subprocess.run(
            ["tar", "-xf", sources / path.name, "-C", tree, "--strip-components=1"],
            check=True,
        )
        notices = stage / "notices" / name
        notices.mkdir(parents=True)
        for notice in spec["notices"]:
            shutil.copyfile(tree / notice, notices / notice)
    for file in ("sources.json", "build-ffmpeg.sh"):
        shutil.copyfile(HERE / file, sources / file)
