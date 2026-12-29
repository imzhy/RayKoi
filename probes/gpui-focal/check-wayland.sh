#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p results
if [[ "${1:-}" != --inside-xvfb ]]; then
    unset WAYLAND_DISPLAY
    export LIBGL_ALWAYS_SOFTWARE=1
    exec dbus-run-session -- xvfb-run -a -s '-screen 0 1280x900x24 -extension Composite' \
        bash ./check-wayland.sh --inside-xvfb
fi

export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
weston --no-config --backend=x11-backend.so --use-pixman --width=1024 --height=768 \
    --idle-time=0 --socket=wayland-probe >results/weston.log 2>&1 &
compositor=$!
cleanup() {
    if [[ -n "${app:-}" ]]; then kill "$app" 2>/dev/null || true; fi
    kill "$compositor" 2>/dev/null || true
    wait "$compositor" 2>/dev/null || true
    rmdir "$XDG_RUNTIME_DIR" 2>/dev/null || true
}
trap cleanup EXIT
for _ in {1..50}; do
    if [[ -S "$XDG_RUNTIME_DIR/wayland-probe" ]]; then break; fi
    sleep 0.1
done
[[ -S "$XDG_RUNTIME_DIR/wayland-probe" ]] || { cat results/weston.log; exit 1; }
sleep 1
# Only Weston can see DISPLAY. The GPUI process cannot silently fall back to X11.
env -u DISPLAY WAYLAND_DISPLAY=wayland-probe RUST_BACKTRACE=1 \
    "${PROBE_BIN:-./target/debug/gpui-focal-probe}" >results/wayland.log 2>&1 &
app=$!
capture_state() {
    for _ in {1..35}; do
        sleep 0.3
        kill -0 "$app" || { cat results/wayland.log; exit 1; }
        import -window root "$1"
        if convert "$1" -format %c histogram:info:- | grep -i "$2" >/dev/null; then
            return 0
        fi
    done
    cat results/wayland.log
    exit 1
}
capture_state results/wayland-before.png '#2442A0'
# Locate the probe's light blue background within the nested desktop.
read -r w h x y < <(convert results/wayland-before.png -alpha off -fuzz 1% \
    -fill black +opaque '#f2f5fb' -trim -format '%w %h %X %Y\n' info:)
echo "Surface: ${w}x${h} at $x $y"
(( w >= 480 && w <= 560 && h >= 260 && h <= 340 )) || exit 1
# Enter Weston from the surrounding Xvfb desktop so the seat gets pointer focus.
win=$(sed -n 's/.*window id //p' results/weston.log | head -1)
xdotool windowfocus "$win"
xdotool mousemove 1140 840
sleep 0.4
xdotool mousemove "$((x+w/2))" "$((y+h/2))"
sleep 0.2
xdotool mousemove_relative -- 1 1
sleep 0.3
xdotool click 1
xdotool mousemove 2 2
capture_state results/wayland-after.png '#09735A'
grep -q '^PROBE_CLICKED=true$' results/wayland.log || { cat results/wayland.log; exit 1; }
# Compare only the app content, excluding Weston's clock and pointer.
for frame in before after; do
    convert "results/wayland-$frame.png" -crop "${w}x${h}${x}${y}" +repage "results/content-$frame.png"
done
changed=$(compare -metric AE results/content-before.png results/content-after.png null: 2>&1 || true)
echo "Changed pixels: $changed"
[[ "$changed" =~ ^[0-9]+$ ]] && (( changed > 100 )) || exit 1
echo 'PASS: Wayland surface, click handler and visible redraw'
