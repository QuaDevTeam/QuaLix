#!/bin/sh
# Linux SDR timing witness on a software compositor. Writes player JSON to stdout.
set -eu
if [ "$#" -ne 2 ]; then
    echo "usage: sh tools/smoke/wayland-presentation.sh libqualix_decoder.a opaque.qlx" >&2
    exit 2
fi
root=$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)
work=$(mktemp -d)
pid=''
cleanup() {
    if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; fi
    rm -rf -- "$work"
}
trap cleanup EXIT
protocols=$(pkg-config --variable=pkgdatadir wayland-protocols)
generate() {
    wayland-scanner client-header "$1" "$work/$2.h"
    wayland-scanner private-code "$1" "$work/$2.c"
}
generate "$protocols/stable/presentation-time/presentation-time.xml" presentation
generate "$protocols/unstable/fullscreen-shell/fullscreen-shell-unstable-v1.xml" fullscreen-shell
cc -std=c11 -O2 -Wall -Wextra -Werror -I"$root/include" -I"$work" \
    "$root/tools/smoke/wayland-presentation.c" "$work/presentation.c" "$work/fullscreen-shell.c" \
    "$1" $(pkg-config --cflags --libs wayland-client) -lm -lpthread -ldl -o "$work/probe"
export XDG_RUNTIME_DIR="$work" WAYLAND_DISPLAY="qualix-test"
weston --no-config --backend=headless-backend.so --use-pixman --shell=fullscreen-shell.so \
    --socket="$WAYLAND_DISPLAY" --width=640 --height=360 --idle-time=0 --log="$work/weston.log" >&2 &
pid=$!
for _ in $(seq 1 100); do
    if [ -S "$work/$WAYLAND_DISPLAY" ]; then break; fi
    if ! kill -0 "$pid" 2>/dev/null; then cat "$work/weston.log" >&2; exit 2; fi
    sleep .05
done
weston --version >&2
timeout 60 "$work/probe" "$2" > "$work/feedback.json"
python3 - "$work/feedback.json" "$2" <<'PY'
import hashlib, json, sys
with open(sys.argv[1]) as f:
    report = json.load(f)
with open(sys.argv[2], "rb") as f:
    report["presentation_trace"]["encoded_sha256"] = hashlib.file_digest(f, "sha256").hexdigest()
print(json.dumps(report))
PY
