#!/usr/bin/env bash
# Run in an existing desktop session. No package installation or system changes.
set -eu
cd "$(dirname "$0")"
if [[ -x ./gpui-focal-probe ]]; then
    bin=./gpui-focal-probe
else
    bin=./target/debug/gpui-focal-probe
fi
if [[ ! -x "$bin" ]]; then
    echo 'Cannot find the probe executable. Run bash build-compat.sh in the probe directory or extract the probe archive.' >&2
    exit 1
fi
. /etc/os-release
echo "$PRETTY_NAME / $(uname -mr) / $(getconf GNU_LIBC_VERSION)"
case "${1:-auto}" in
    x11) unset WAYLAND_DISPLAY ;;
    wayland) unset DISPLAY ;;
    auto) ;;
    *) echo 'Usage: bash desktop-check.sh [auto|x11|wayland]' >&2; exit 2 ;;
esac
if [[ -n "${WAYLAND_DISPLAY:-}" ]]; then
    echo 'Desktop connection: Wayland'
elif [[ -n "${DISPLAY:-}" ]]; then
    echo 'Desktop connection: X11 or XWayland'
else
    echo 'No matching graphical session. Run from a terminal on the desktop.' >&2
    exit 1
fi
missing=$(ldd "$bin" | grep 'not found' || true)
if [[ -n "$missing" ]]; then
    echo "$missing" >&2
    exit 1
fi
echo '点击窗口中的按钮，检查中文和英文是否清晰，状态文字是否随点击改变。'
exec "$bin"
