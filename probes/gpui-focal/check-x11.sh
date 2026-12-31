#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
bin=${PROBE_BIN:-./target/debug/gpui-focal-probe}
mkdir -p results
if [[ "${1:-}" != --inside-xvfb ]]; then
    . /etc/os-release
    echo "$PRETTY_NAME / $(uname -m) / $(getconf GNU_LIBC_VERSION)"
    ldd "$bin" | tee results/ldd.txt
    if grep -q 'not found' results/ldd.txt; then exit 1; fi
    readelf --version-info "$bin" | grep -oE 'GLIBC_[0-9.]+' | sort -Vu >results/glibc.txt
    echo "Highest required glibc symbol version: $(tail -1 results/glibc.txt)"
    unset WAYLAND_DISPLAY
    export LIBGL_ALWAYS_SOFTWARE=1
    exec dbus-run-session -- xvfb-run -a -s '-screen 0 960x600x24 -extension Composite' \
        bash ./check-x11.sh --inside-xvfb
fi

# Only operate on this probe in our private virtual display.
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
RUST_BACKTRACE=1 "$bin" >results/probe.log 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; rmdir "$XDG_RUNTIME_DIR" 2>/dev/null || true' EXIT
fail() {
    cat results/probe.log >&2
    xwininfo -root -tree >&2
    exit 1
}
for _ in {1..100}; do
    kill -0 "$pid" || fail
    wid=$(xdotool search --onlyvisible --pid "$pid" 2>/dev/null | head -1 || true)
    if [[ -n "$wid" ]]; then break; fi
    sleep 0.2
done
[[ -n "$wid" ]] || fail
xdotool getwindowgeometry "$wid"
xdotool windowfocus "$wid"
capture_state() {
    for _ in {1..35}; do
        sleep 0.3
        import -window "$wid" "$1"
        if convert "$1" -format %c histogram:info:- | grep -i "$2" >/dev/null; then
            return 0
        fi
        kill -0 "$pid" || fail
    done
    fail
}
capture_state results/before.png '#2442A0'
xdotool mousemove --window "$wid" 270 160
sleep 0.3
xdotool click 1
xdotool mousemove 2 2
capture_state results/after.png '#09735A'
grep -q '^PROBE_CLICKED=true$' results/probe.log || fail
changed=$(compare -metric AE results/before.png results/after.png null: 2>&1 || true)
echo "Changed pixels: $changed"
[[ "$changed" =~ ^[0-9]+$ ]] && (( changed > 100 )) || fail
echo 'PASS: X11 mapping, click handler and visible redraw'
