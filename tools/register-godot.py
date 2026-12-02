#!/usr/bin/env python3
"""Register the staged QuaLix GDExtension before launching a generated project."""
import argparse
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    root = parser.parse_args().project
    entry = "res://addons/qualix/qualix.gdextension"
    if not (root / "project.godot").is_file() or not (root / entry[6:]).is_file():
        parser.error("expected a Godot project with the QuaLix addon already staged")
    cache = root / ".godot/extension_list.cfg"
    cache.parent.mkdir(exist_ok=True)
    with cache.open("a+", encoding="utf-8") as f:
        f.seek(0)
        existing = f.read()
        if entry not in existing.splitlines():
            if existing and not existing.endswith("\n"):
                f.write("\n")
            f.write(entry + "\n")


if __name__ == "__main__":
    main()
