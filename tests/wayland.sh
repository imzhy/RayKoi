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
cd "$(dirname "$0")"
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
from desktop import NAV, has_logo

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


def nav_selected(image, bounds, logical_y):
    # The sidebar stays fixed as the panel grows. Allow antialiasing at the
    # rounded ends of the 3 x 16 marker on the test compositor's 1x output.
    left, top, _, _ = bounds
    y = top + logical_y
    marker = image.crop((left + 10, y - 8, left + 13, y + 8))
    return any(mask(marker, color).histogram()[255] > 24 for color in ("#0067c0", "#4cc2ff"))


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
        # Locate the white panel inside the gradient and exclude Weston's
        # isolated white pixels and the client-side shadow.
        panel = mask(image, "#ffffff")
        if panel.histogram()[255] < 80000:
            return None
        columns = panel.resize((image.width, 1), Image.BOX).point(lambda n: 255 if n >= 60 else 0)
        rows = panel.resize((1, image.height), Image.BOX).point(lambda n: 255 if n >= 55 else 0)
        if not columns.getbbox() or not rows.getbbox():
            return None
        x0, _, x1, _ = columns.getbbox()
        _, y0, _, y1 = rows.getbbox()
        left, top, right, bottom = x0 - 177, y0 - 49, x1 + 13, y1 + 33
        if not (740 <= right - left <= 900 and 620 <= bottom - top <= 720):
            return None
        # Check the short ready message, excluding its icon and the endpoints.
        footer = image.crop((left + 31, bottom - 30, left + 160, bottom - 2))
        if sum(footer.convert("L").histogram()[:185]) < 35:
            return None
        bounds = (left, top, right, bottom)
        if nav_selected(image, bounds, NAV["home"][1]) and has_logo(image, left, top):
            return bounds

    bounds = capture("home", home_view)
    left, top, right, bottom = bounds
    traffic_x, traffic_y = NAV["traffic"]
    x, y = left + traffic_x, top + traffic_y
    body = (left + 177, top + 49, right - 13, bottom - 33)
    print("Native Wayland content", body, "Traffic tab", x, y)
    with Image.open(out / "home.png") as screen:
        home_body = screen.crop(body)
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
    # Send a motion inside Weston to reset the hover color on Traffic.
    xdo("mousemove", x, y + 100)

    def traffic_view(image):
        traffic_body = image.crop(body)
        changed = ImageChops.difference(home_body, traffic_body).convert("L").histogram()
        return (nav_selected(image, bounds, traffic_y) and not nav_selected(image, bounds, NAV["home"][1])
                and sum(changed[32:]) > 2000
                and mask(traffic_body, "#ffffff").histogram()[255] > 45000)

    capture("traffic", traffic_view)
    # Weston delegates title controls to the application. Closing the window
    # must end RayKoi without simulating a process kill.
    xdo("mousemove", right - 23, top + 17)
    time.sleep(0.2)
    xdo("click", 1)
    if app.wait(timeout=6) != 0:
        raise RuntimeError("Wayland close failed")
    print("PASS native Wayland launch, navigation, visible redraw and close")
PY
