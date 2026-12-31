#!/usr/bin/env bash
# Exercise the installed desktop entry on a fresh X server and private D-Bus.
set -euo pipefail
cd "$(dirname "$0")"
unset DISPLAY XAUTHORITY WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
unset RAYKOI_RENDERER RAYKOI_TEST_FAIL_HARDWARE
export LIBGL_ALWAYS_SOFTWARE=1
dbus-run-session -- xvfb-run -a -s '-screen 0 1200x820x24 +extension Composite -nolisten tcp' \
    /usr/bin/python3 -u - <<'PY'
import os
from pathlib import Path
import subprocess
import tempfile
import time

from PIL import Image
from Xlib import X, display, protocol
from desktop import has_logo

with tempfile.TemporaryDirectory(prefix="raykoi-launcher-") as home:
    os.environ.update(HOME=home, XDG_RUNTIME_DIR=home, XDG_CONFIG_HOME=home + "/config",
                      XDG_CACHE_HOME=home + "/cache", XDG_CURRENT_DESKTOP="GNOME",
                      GSETTINGS_BACKEND="keyfile")
    # Ubuntu 20.04 supports Gio.DesktopAppInfo but lacks the gio launch CLI.
    from gi.repository import Gio
    wm = subprocess.Popen(["openbox", "--sm-disable"], stdout=subprocess.DEVNULL)
    try:
        dpy = display.Display()
        root = dpy.screen().root
        time.sleep(1)
        entry = Gio.DesktopAppInfo.new_from_filename("/usr/share/applications/raykoi.desktop")
        if not entry.launch([], None):
            raise RuntimeError("GIO launch failed")
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            time.sleep(0.25)
            found = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^RayKoi$"],
                                   capture_output=True, text=True)
            if found.returncode != 0:
                continue
            wid = found.stdout.splitlines()[0]
            window = dpy.create_resource_object("window", int(wid))
            pos = root.translate_coords(window, 0, 0)
            frame = root.get_image(0, 0, 1200, 820, X.ZPixmap, 0xffffffff)
            image = Image.frombytes("RGB", (1200, 820), frame.data, "raw", "BGRX")
            colors = {rgb: n for n, rgb in image.getcolors(1200 * 820)}
            # Require the main panel and the embedded title bar icon.
            if colors.get((255, 255, 255), 0) > 80000 and has_logo(image, pos.x, pos.y):
                break
        else:
            raise RuntimeError("No visible RayKoi content after desktop launch")
        pid = int(subprocess.check_output(["xdotool", "getwindowpid", wid]))
        exe = Path(f"/proc/{pid}/exe")
        if exe.resolve() != Path("/usr/lib/raykoi/raykoi"):
            raise RuntimeError("Unexpected application path")
        print("Visible RayKoi window from desktop entry", exe.resolve())
        event = protocol.event.ClientMessage(window=window, client_type=dpy.intern_atom("WM_PROTOCOLS"),
            data=(32, [dpy.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]))
        window.send_event(event)
        dpy.sync()
        for _ in range(60):
            if not exe.exists():
                break
            time.sleep(0.2)
        else:
            raise RuntimeError("Window did not close")
        print("PASS desktop entry, rendered first frame and normal window close")
    finally:
        wm.terminate()
        wm.wait(timeout=5)
PY
