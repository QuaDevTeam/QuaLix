"""Build the CLI and collect license notices for its resolved Rust dependencies."""

import json
import shutil
import subprocess
from pathlib import Path


def build(root, target, stage, offline, env):
    flags = ["--locked", "--offline"] if offline else ["--locked"]
    command = [
        "cargo",
        "build",
        "-p",
        "qualix-cli",
        "--release",
        "--target",
        target,
        "--message-format=json-render-diagnostics",
        *flags,
    ]
    output = subprocess.check_output(command, cwd=root, env=env, text=True)
    binary = next(
        Path(v["executable"])
        for line in output.splitlines()
        if (v := json.loads(line)).get("executable") and v["target"]["name"] == "qualix"
    )
    shutil.copy2(binary, stage / binary.name)

    data = json.loads(
        subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--format-version",
                "1",
                "--filter-platform",
                target,
                *flags,
            ],
            cwd=root,
            env=env,
        )
    )
    packages = {p["id"]: p for p in data["packages"]}
    edges = {p["id"]: p["dependencies"] for p in data["resolve"]["nodes"]}
    queue = [p["id"] for p in packages.values() if p["name"] == "qualix-cli"]
    seen = set()
    while queue:
        key = queue.pop()
        if key in seen:
            continue
        seen.add(key)
        queue.extend(edges[key])
        p = packages[key]
        if not p["source"]:
            continue
        source = Path(p["manifest_path"]).parent
        notices = [
            f
            for f in source.iterdir()
            if f.is_file()
            and f.name.lower().startswith(
                ("license", "copying", "copyright", "notice", "unlicense")
            )
        ]
        if not notices:
            raise ValueError(f"missing license text for {key}")
        dest = stage / "notices" / "rust" / f"{p['name']}-{p['version']}"
        dest.mkdir(parents=True)
        for file in notices:
            shutil.copyfile(file, dest / file.name)
    return stage / binary.name
