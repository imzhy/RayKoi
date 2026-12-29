#!/usr/bin/env bash
# Native Wayland smoke test for RayKoi. Only Weston and the test harness see Xvfb.
# Usage: bash tests/wayland.sh /path/to/raykoi [output-directory]
# Requires weston, xvfb, xauth, dbus-run-session, xdotool, python3-pil and python3-xlib.
set -euo pipefail
if (( $# < 1 || $# > 2 )) || [[ ! -f "$1" || ! -x "$1" ]]; then
    echo 'Usage: bash tests/wayland.sh /path/to/raykoi [output-directory]' >&2
    exit 2
fi
client=$(realpath -- "$1")
out=${2:-$(mktemp -d /tmp/raykoi-wayland-results.XXXXXXXX)}
mkdir -p -- "$out"
out=$(realpath -- "$out")
echo "Wayland test artifacts: $out"
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET XAUTHORITY DBUS_SESSION_BUS_ADDRESS XRAY_PATH
export LIBGL_ALWAYS_SOFTWARE=1 GSETTINGS_BACKEND=keyfile
dbus-run-session -- xvfb-run -a -s '-screen 0 1440x1000x24 -nolisten tcp' \
    /usr/bin/python3 -u - "$client" "$out" <<'PY'
from contextlib import ExitStack
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import time

from PIL import Image, ImageChops
from Xlib import X, display

client, out = sys.argv[1], Path(sys.argv[2])


def stop(child):
    if child.poll() is None:
        child.terminate()
        try:
            child.wait(timeout=4)
        except sp.TimeoutExpired:
            child.kill()
            child.wait()


def mask(image, color):
    # Allow small channel rounding differences between software renderers.
    diff = ImageChops.difference(image, Image.new("RGB", image.size, color))
    r, g, b = diff.split()
    largest = ImageChops.lighter(ImageChops.lighter(r, g), b)
    return largest.point([255] * 4 + [0] * 252)


def xdo(*args):
    sp.run(["xdotool", *map(str, args)], check=True, timeout=4)


with ExitStack() as stack:
    home = stack.enter_context(tempfile.TemporaryDirectory(prefix="raykoi-wayland-"))
    env = dict(os.environ, HOME=home, XDG_RUNTIME_DIR=home, XDG_CONFIG_HOME=home + "/config",
               XDG_CACHE_HOME=home + "/cache", XDG_DATA_HOME=home + "/data",
               XDG_STATE_HOME=home + "/state", XDG_CURRENT_DESKTOP="GNOME")

    def launch(argv, name, variables):
        log = stack.enter_context((out / name).open("wb"))
        child = sp.Popen(argv, cwd=home, stdin=sp.DEVNULL, stdout=log, stderr=sp.STDOUT,
                         env=variables)
        stack.callback(stop, child)
        return child

    dpy = display.Display()
    stack.callback(dpy.close)
    root = dpy.screen().root
    size = (dpy.screen().width_in_pixels, dpy.screen().height_in_pixels)
    xdo("mousemove", 1420, 980)
    help_text = sp.check_output(["weston", "--help"], env=env, stderr=sp.STDOUT, timeout=5)
    backend = (["--backend=x11", "--renderer=pixman"] if b"--renderer" in help_text
               else ["--backend=x11-backend.so", "--use-pixman"])
    weston = launch(["weston", "--no-config", *backend, "--width=1200", "--height=900",
                     "--idle-time=0", "--socket=wayland-raykoi"], "weston.log", env)
    until = time.monotonic() + 10
    while not (Path(home) / "wayland-raykoi").is_socket():
        if weston.poll() is not None or time.monotonic() >= until:
            raise RuntimeError("Weston did not start. See weston.log")
        time.sleep(0.1)

    native = dict(env, WAYLAND_DISPLAY="wayland-raykoi", XDG_SESSION_TYPE="wayland",
                  RUST_BACKTRACE="1")
    native.pop("DISPLAY")
    native.pop("XAUTHORITY", None)
    app = launch([client], "raykoi.log", native)

    def capture(label, check):
        until = time.monotonic() + 20
        while True:
            if app.poll() is not None or weston.poll() is not None:
                raise RuntimeError(f"{label}: Weston or RayKoi exited. See logs in {out}")
            data = root.get_image(0, 0, *size, X.ZPixmap, 0xffffffff)
            image = Image.frombytes("RGB", size, data.data, "raw", "BGRX")
            result = check(image)
            if result or time.monotonic() >= until:
                image.save(out / (label + ".png"))
                if not result:
                    raise RuntimeError(f"{label}: expected RayKoi content missing")
                return result
            time.sleep(0.25)

    def home_view(image):
        banner = mask(image, "#102d3a")
        if banner.histogram()[255] < 55000:
            return None
        left, top, right, bottom = banner.getbbox()
        if not (650 <= right - left <= 920 and 125 <= bottom - top <= 140):
            return None
        # The 20px client-side shadow is not usable space. Verify the
        # initially visible status line, below the endpoint tiles.
        footer = image.crop((left + 18, top + 566, right - 20, top + 597))
        if sum(footer.convert("L").histogram()[:160]) < 120:
            return None
        # Locate the selected Home tab so title bar decorations and window
        # placement do not influence the input coordinates.
        header = image.crop((left, top - 55, right, top - 12))
        active = mask(header, "#d6f4ea").getbbox()
        if active and 35 <= active[2] - active[0] <= 90:
            x1, y1, x2, y2 = active
            return ((left, top, right, bottom), left + (x1 + x2) // 2 + (x2 - x1) + 4,
                    top - 55 + (y1 + y2) // 2)

    bounds, x, y = capture("home", home_view)
    print("Native Wayland banner", bounds, "Tools tab", x, y)
    # The tile alone can be visible even if the embedded SVG is missing.
    left, top = bounds[:2]
    with Image.open(out / "home.png") as screen:
        logo = screen.crop((left + 5, top - 40, left + 29, top - 16))
        pixels = mask(logo, "#ffffff").histogram()[255]
        if pixels < 40:
            raise RuntimeError(f"Missing embedded Home SVG ({pixels} white pixels)")
        print("Embedded Home SVG pixels", pixels)
    if os.environ.get("RAYKOI_EXPECT_BUNDLED") == "1":
        maps = Path(f"/proc/{app.pid}/maps").read_text()
        runtime = Path(client).parent / "runtime"
        for lib in ["vulkan/libvulkan.so.1", "lavapipe/libvulkan_lvp.so", "lavapipe/libLLVM-12.so.1"]:
            if str(runtime / lib) not in maps:
                raise RuntimeError(f"Private library not loaded: {lib}")
        log = (out / "raykoi.log").read_text()
        retries = log.count("RAYKOI_RENDERER_FALLBACK=")
        forced = os.environ.get("RAYKOI_RENDERER") == "software"
        if retries != int(not forced) or "RAYKOI_RENDERER=software" not in log:
            raise RuntimeError("Unexpected renderer or retry count")
        print("Verified private Vulkan loader, Mesa and LLVM. Retries", retries)
    # Find the nested compositor by its output dimensions on our private X server.
    for window in root.query_tree().children:
        geom = window.get_geometry()
        if (geom.width, geom.height) == (1200, 900) and window.get_attributes().map_state == X.IsViewable:
            xdo("windowfocus", window.id)
            break
    else:
        raise RuntimeError("Weston X11 output not found")
    xdo("mousemove", x, y)
    time.sleep(0.25)
    xdo("mousemove_relative", "--", 1, 1)
    time.sleep(0.2)
    xdo("click", 1)
    # Send a motion inside Weston to reset the hover color on Tools.
    xdo("mousemove", x, y + 100)

    def tools_view(image):
        body = image.crop(bounds)
        tab = image.crop((x - 15, y - 12, x + 15, y + 12))
        return (mask(tab, "#d6f4ea").histogram()[255] > 250
                and mask(body, "#102d3a").histogram()[255] < 500
                and mask(body, "#ffffff").histogram()[255] > 45000)

    capture("tools", tools_view)
    # Weston delegates title controls to the application. Closing the window
    # must end RayKoi without simulating a process kill.
    xdo("mousemove", bounds[2] - 14, y)
    time.sleep(0.2)
    xdo("click", 1)
    if app.wait(timeout=6) != 0:
        raise RuntimeError("Wayland close failed")
    print("PASS native Wayland launch, navigation, visible redraw and close")
PY
