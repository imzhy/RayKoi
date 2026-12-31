#!/usr/bin/env bash
# Test the portable Linux archive, the unpacked DEB, or a matching DEB installation.
set -euo pipefail
usage() {
    echo "usage: bash tests/linux-package.sh [--smoke] [--installed] /path/to/package.{tar.gz,deb}" >&2
    exit 2
}

installed=false
smoke=false
while [[ $# -gt 0 ]]; do
    case "$1" in
        --installed) installed=true ;;
        --smoke) smoke=true ;;
        *) break ;;
    esac
    shift
done
[[ $# == 1 && -f "$1" ]] || usage
archive=$(realpath -- "$1")
cd "$(dirname "$0")"
sha256sum "$archive"

# Keep all test data private, even when testing an installed application.
tmp=$(mktemp -d /tmp/raykoi-linux.XXXXXXXX)
trap 'rm -rf -- "$tmp"' EXIT
case "$archive" in
    *.tar.gz)
        if "$installed"; then
            echo "--installed requires a DEB" >&2
            exit 2
        fi
        tar --no-same-owner -xzf "$archive" -C "$tmp"
        roots=("$tmp"/RayKoi-*-linux-x64)
        [[ ${#roots[@]} == 1 && -d ${roots[0]} && ! -L ${roots[0]} ]]
        bin=${roots[0]}
        ;;
    *.deb)
        [[ $(dpkg-deb -f "$archive" Package) == raykoi ]]
        [[ $(dpkg-deb -f "$archive" Architecture) == amd64 ]]
        dpkg-deb -x "$archive" "$tmp"
        bin=$tmp/usr/lib/raykoi
        [[ $(realpath "$tmp/usr/bin/raykoi") == "$bin/raykoi" ]]
        launcher=$tmp/usr/share/applications/raykoi.desktop
        for field in Name=RayKoi Exec=raykoi Icon=raykoi; do
            grep -Fxq "$field" "$launcher"
        done
        ;;
    *) usage ;;
esac
data=(geoip.dat geosite.dat geoip-cn.json geosite-cn.json LICENSE LICENSE-Xray.txt LICENSE-sing-box.txt THIRD-PARTY-NOTICES.txt)
if "$installed"; then
    [[ $(dpkg-query -W -f='${Status}' raykoi) == "install ok installed" ]]
    [[ $(dpkg-query -W -f='${Version}' raykoi) == "$(dpkg-deb -f "$archive" Version)" ]]
    [[ $(realpath /usr/bin/raykoi) == /usr/lib/raykoi/raykoi ]]
    for file in raykoi xray sing-box "${data[@]}"; do
        cmp "$bin/$file" "/usr/lib/raykoi/$file"
    done
    diff -qr "$bin/runtime" /usr/lib/raykoi/runtime
    cmp "$launcher" /usr/share/applications/raykoi.desktop
    bin=/usr/lib/raykoi
    echo "Verified installed client, cores, rules and launcher against DEB"
fi
[[ -x "$bin/raykoi" && -x "$bin/xray" && -x "$bin/sing-box" ]]
for file in "${data[@]}"; do
    [[ -s "$bin/$file" ]] || { echo "Missing or empty $file" >&2; exit 1; }
done
python3 -B - "$bin" <<'PY'
from pathlib import Path
import sys

sys.path.insert(0, str(Path("../scripts").resolve()))
from bundle_linux import verify_runtime
from package import check_linux_binaries

root = Path(sys.argv[1])
libs = verify_runtime(root / "runtime")
check_linux_binaries(root / "raykoi", root / "xray", root / "sing-box", *libs)
print("PASS Linux x64 binaries, glibc baseline and bundled runtime")
PY
sha256sum "$bin/raykoi"
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET XAUTHORITY DBUS_SESSION_BUS_ADDRESS XRAY_PATH
unset RAYKOI_RENDERER RAYKOI_TEST_FAIL_HARDWARE
export HOME=$tmp/home XDG_RUNTIME_DIR=$tmp/run XDG_CONFIG_HOME=$tmp/config
export XDG_CACHE_HOME=$tmp/cache XDG_DATA_HOME=$tmp/data XDG_STATE_HOME=$tmp/state
export XDG_CURRENT_DESKTOP=GNOME GSETTINGS_BACKEND=keyfile LIBGL_ALWAYS_SOFTWARE=1
mkdir -m700 "$HOME" "$XDG_RUNTIME_DIR"
help_text=$("$bin/raykoi" --help)
printf '%s\n' "$help_text"
[[ $help_text == 'raykoi '* ]]
"$bin/xray" version
"$bin/sing-box" version
if "$smoke"; then
    echo "PASS Linux package smoke test"
    exit 0
fi

# Save screenshots and diagnostics outside the temporary package tree.
out=$(mktemp -d /tmp/raykoi-results.XXXXXXXX)
echo "Test artifacts: $out"
bash wayland.sh "$bin/raykoi" "$out/wayland"
RAYKOI_EXPECT_BUNDLED=1 RAYKOI_TEST_FAIL_HARDWARE=1 \
    bash wayland.sh "$bin/raykoi" "$out/wayland-fallback"
RAYKOI_EXPECT_BUNDLED=1 RAYKOI_RENDERER=software \
    bash wayland.sh "$bin/raykoi" "$out/wayland-software"
/usr/bin/python3 e2e.py "$bin/raykoi" "$bin/xray"
/usr/bin/python3 protocols.py "$bin/raykoi" "$bin/xray"

run_x11() {
    local composite=$1
    shift
    dbus-run-session -- xvfb-run -a -s "-screen 0 1200x820x24 ${composite}extension Composite -nolisten tcp" \
        /usr/bin/python3 "$@"
}
run_x11 + composite.py "$bin/raykoi" --output "$out/composite"
run_x11 - desktop.py "$bin/raykoi" "$bin/xray" --output "$out/desktop"
run_x11 - profiles.py "$bin/raykoi" "$bin/xray"
run_x11 - dashboard.py "$bin/raykoi" "$bin/xray" --output "$out/dashboard"
run_x11 - tray.py "$bin/raykoi" "$bin/xray" --hide
