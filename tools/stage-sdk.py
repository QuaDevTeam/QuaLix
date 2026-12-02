#!/usr/bin/env python3
"""Stage prebuilt QuaLix runtime artifacts for one QuaEngine host."""
import argparse
import hashlib
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("host", choices=["web", "native", "cocos", "godot", "unity"])
    p.add_argument("out", type=Path)
    p.add_argument("--lib", type=Path, help="compiled native library for the destination OS and architecture")
    p.add_argument("--triple", help="native artifact's Rust target (defaults to its Cargo target directory or local rustc host)")
    p.add_argument("--wasm", type=Path, help="qualix_decoder.wasm for Web or Creator Web")
    args = p.parse_args()
    host, lib, wasm = args.host, args.lib, args.wasm
    if args.out.exists():
        p.error("destination must be new")
    if host == "web" and (not wasm or lib):
        p.error("web needs --wasm")
    if host in ("native", "godot", "unity") and (not lib or wasm):
        p.error(f"{host} needs --lib")
    if host == "cocos" and not (lib or wasm):
        p.error("cocos needs --lib, --wasm or both")
    if wasm and wasm.read_bytes()[:8] != b"\0asm\x01\0\0\0":
        p.error("invalid WebAssembly module")
    if lib and ("qualix_godot" if host == "godot" else "qualix_decoder") not in lib.name:
        p.error("library name does not match the requested binding")
    triple = args.triple
    if lib and not triple:
        directory = lib.resolve().parent.parent.name
        if "-" in directory:
            triple = directory
        else:
            rust = subprocess.check_output(["rustc", "-vV"], text=True)
            triple = next(line.split()[1] for line in rust.splitlines() if line.startswith("host:"))

    args.out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.out.parent) as tmp:
        stage = Path(tmp) / "sdk"
        stage.mkdir()

        def put(src, name):
            dst = stage / name
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dst)

        if wasm:
            put(wasm, "qualix_decoder.wasm")
            put(ROOT / "bindings/web/qualix.mjs", "qualix.mjs")
        if lib:
            folder = {"native": "lib", "cocos": "lib", "godot": "addons/qualix",
                      "unity": "Plugins"}[host]
            put(lib, Path(folder) / lib.name)
        if host in ("native", "cocos") and lib:
            put(ROOT / "include/qualix.h", "include/qualix.h")
        if host == "cocos":
            if lib:
                put(ROOT / "bindings/cocos/qualix_texture.hpp", "include/qualix_texture.hpp")
            if wasm:
                put(ROOT / "bindings/cocos/qualix-texture.ts", "qualix-texture.ts")
        if host == "godot":
            os_name = next((name for token, name in [("apple-darwin", "macos"),
                            ("windows", "windows"), ("unknown-linux", "linux")] if token in triple), None)
            arch = {"x86_64": "x86_64", "aarch64": "arm64"}.get(triple.split("-")[0])
            if not os_name or not arch or lib.suffix not in (".dll", ".so", ".dylib"):
                p.error("Godot addon staging supports desktop shared libraries")
            config = (ROOT / "bindings/godot/qualix.gdextension").read_text().split("[libraries]")[0]
            (stage / "addons/qualix/qualix.gdextension").write_text(
                config + f'[libraries]\n{os_name}.{arch} = "{lib.name}"\n')
        if host == "unity":
            put(ROOT / "bindings/unity/QuaLixClip.cs", "QuaLixClip.cs")
            put(ROOT / "bindings/unity/QuaLixTexture.cs", "QuaLixTexture.cs")
        put(ROOT / "THIRD_PARTY/lz4_flex-MIT.txt", "notices/lz4_flex-MIT.txt")
        if host == "godot":
            put(ROOT / "THIRD_PARTY/godot-bindings.txt", "notices/godot-bindings.txt")
        (stage / "qualix-sdk.json").write_text(json.dumps({
            "codec": "QLX", "host": host, "native_target": triple,
            "artifacts": {f.relative_to(stage).as_posix(): hashlib.sha256(f.read_bytes()).hexdigest()
                          for f in sorted(stage.rglob("*")) if f.is_file()}
        }, indent=2) + "\n")
        stage.rename(args.out)


if __name__ == "__main__":
    main()
