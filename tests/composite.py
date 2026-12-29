#!/usr/bin/python3
"""Run under dbus-run-session -- xvfb-run -a -s "-screen 0 1200x820x24 +extension Composite"."""
import argparse
import os
from pathlib import Path
import signal
import subprocess as sp
import tempfile
import time

from PIL import Image
from Xlib import X, display

from desktop import wait_for, xdo
from e2e import process, timeout_handler


def run(args, env, dpy):
    screen = dpy.screen()
    root = screen.root
    size = screen.width_in_pixels, screen.height_in_pixels
    if screen.root_depth != 24 or size[0] < 1100 or size[1] < 800:
        raise RuntimeError("Use a dedicated 1200x820x24 Xvfb screen")
    # A server without an ARGB visual masks the original failure even if the
    # application still gives that visual precedence.
    if not any(depth.depth == 32 and depth.visuals for depth in screen.allowed_depths):
        raise RuntimeError("The test requires an available depth-32 visual (+extension Composite)")

    def owner(selection):
        window = dpy.get_selection_owner(dpy.intern_atom(selection))
        return bool(getattr(window, "id", window))

    wait_for(lambda: owner("WM_S0"), "Openbox did not acquire WM_S0")
    # Paint a conspicuous surface under RayKoi. An ARGB window can have correct
    # RGB pixels in its own pixmap yet show this color on the composited screen.
    backdrop = root.create_window(0, 0, *size, 0, X.CopyFromParent, X.InputOutput,
                                  X.CopyFromParent, background_pixel=0xf000b0, override_redirect=1)
    backdrop.map()
    backdrop.configure(stack_mode=X.Below)
    dpy.sync()
    with process(["xcompmgr", "-n"], env) as compositor:
        wait_for(lambda: owner("_NET_WM_CM_S0"), "No active X11 compositor")
        with process([str(args.client.resolve())], env) as gui:
            wid = xdo("search", "--onlyvisible", "--sync", "--name", "^RayKoi$").splitlines()[0]
            window = dpy.create_resource_object("window", int(wid))
            print("Composite active, window depth", window.get_geometry().depth, flush=True)

            def check(label, selected=False, min_width=0, min_banner=0):
                end = time.monotonic() + 8
                while True:
                    if gui.poll() is not None or compositor.poll() is not None:
                        raise RuntimeError(f"{label}: client or compositor exited")
                    geom = window.get_geometry()
                    pos = root.translate_coords(window, 0, 0)
                    raw = root.get_image(0, 0, *size, X.ZPixmap, 0xffffffff)
                    image = Image.frombytes("RGB", size, raw.data, "raw", "BGRX")
                    client = image.crop((pos.x, pos.y, pos.x + geom.width, pos.y + geom.height))
                    colors = {rgb: count for count, rgb in client.getcolors(geom.width * geom.height)}
                    counts = [colors.get(tuple(bytes.fromhex(c)), 0)
                              for c in ("102d3a", "007967", "ffffff", "effaf7", "f000b0")]
                    dark, teal, white, row, leaked = counts
                    visible = (geom.width >= min_width and dark > max(min_banner, geom.width * 60) and
                               teal > 1200 and white > 75000 and leaked < 50 and
                               (row > 20000 if selected else row < 1000) and
                               image.getpixel((10, 10)) == (240, 0, 176))
                    if visible or time.monotonic() >= end:
                        if args.output:
                            image.save(args.output / f"{label}.png")
                        print(label, geom.width, geom.height, "banner/logo/white/selected/leaked",
                              counts, "background", image.getpixel((10, 10)), flush=True)
                        if not visible:
                            raise RuntimeError(f"{label}: expected UI colors absent on screen")
                        return geom.width, dark
                    time.sleep(0.2)

            # No focus, mouse, clipboard or resize event before the first check.
            check("first")
            xdo("windowfocus", wid)
            with process(["xclip", "-quiet", "-selection", "clipboard"], env) as clip:
                clip.stdin.write(b"vless://00112233-4455-4677-8899-aabbccddeeff@host.invalid:443"
                                 b"?type=ws&security=tls&path=%2Fdemo#Composite")
                clip.stdin.close()
                time.sleep(0.2)
                xdo("key", "ctrl+v")
                width, banner = check("pasted", selected=True)
            xdo("windowsize", wid, str(width + 64), "720")
            check("resized", selected=True, min_width=width + 50, min_banner=banner + 4000)
            print("PASS visible initial frame, clipboard redraw and resize under X11 Composite")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if not os.environ.get("XAUTHORITY", "").startswith("/tmp/xvfb-run."):
        parser.error("Use an isolated xvfb-run display")
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
    signal.signal(signal.SIGALRM, timeout_handler)
    signal.alarm(55)
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, HOME=home, XDG_CONFIG_HOME=home + "/config",
                   XDG_CURRENT_DESKTOP="GNOME", GSETTINGS_BACKEND="keyfile", XDG_RUNTIME_DIR=home)
        env.pop("WAYLAND_DISPLAY", None)
        with process(["openbox", "--sm-disable"], env):
            dpy = display.Display()
            try:
                run(args, env, dpy)
            except Exception:
                sp.run(["xwininfo", "-root", "-tree"], timeout=3)
                raise
            finally:
                dpy.close()
