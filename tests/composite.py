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

from desktop import NAV, file_chooser, has_logo, wait_for, xdo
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
        with file_chooser(Path(env["HOME"])) as import_file, process([str(args.client.resolve())], env) as gui:
            wid = xdo("search", "--onlyvisible", "--sync", "--name", "^RayKoi$").splitlines()[0]
            window = dpy.create_resource_object("window", int(wid))
            print("Composite active, window depth", window.get_geometry().depth, flush=True)

            def check(label, selected=False, min_width=0, min_row=20000):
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
                    # The drag area ends before GitHub and starts after the preview badge.
                    title = client.crop((176, 5, geom.width - 184, 44))
                    clear = sum(title.convert("L").histogram()[230:250])
                    logo = has_logo(client)
                    white, row, leaked = [colors.get(c, 0) for c in
                                          ((255, 255, 255), (239, 244, 253), (240, 0, 176))]
                    visible = (geom.width >= min_width and clear > title.width * title.height * 0.99 and
                               logo and white > 75000 and leaked < 50 and
                               (row > min_row if selected else row < 1000) and
                               image.getpixel((10, 10)) == (240, 0, 176))
                    if visible or time.monotonic() >= end:
                        if args.output:
                            image.save(args.output / f"{label}.png")
                        print(label, geom.width, geom.height, "logo/white/selected/leaked",
                              (logo, white, row, leaked), "background", image.getpixel((10, 10)), flush=True)
                        if not visible:
                            raise RuntimeError(f"{label}: expected UI colors absent on screen")
                        return geom.width, row
                    time.sleep(0.2)

            # No focus, mouse, clipboard or resize event before the first check.
            check("first")
            # Openbox may leave a resize border but must not add a second title bar.
            frame = window.get_full_property(dpy.intern_atom("_NET_FRAME_EXTENTS"), X.AnyPropertyType)
            if frame is None or len(frame.value) != 4 or frame.value[2] > 8:
                raise RuntimeError("Expected a RayKoi window without an Openbox title bar")
            xdo("windowfocus", wid)
            xdo("mousemove", "--window", wid, *map(str, NAV["nodes"]))
            time.sleep(0.15)
            xdo("click", "1")
            time.sleep(0.4)
            import_file(wid, "vless://00112233-4455-4677-8899-aabbccddeeff@host.invalid:443"
                             "?type=ws&security=tls&path=%2Fdemo#Composite")
            width, row = check("imported", selected=True)
            # The sidebar has fixed width. The selected row should grow with the window.
            xdo("windowsize", wid, str(width + 64), "720")
            check("resized", selected=True, min_width=width + 50, min_row=row + 2000)
            print("PASS visible initial frame, file import redraw and resize under X11 Composite")

            def dimensions():
                geom = window.get_geometry()
                return geom.width, geom.height

            def click_caption(right):
                xdo("mousemove", "--window", wid, str(dimensions()[0] - right), "17")
                time.sleep(0.2)
                xdo("click", "1")

            restored = dimensions()
            click_caption(69)
            wait_for(lambda: all(abs(s - w) <= 16 for s, w in zip(size, dimensions())),
                     "Layout button did not maximize RayKoi")
            click_caption(69)
            wait_for(lambda: dimensions() == restored, "Layout button did not restore RayKoi")
            click_caption(115)
            wait_for(lambda: window.get_attributes().map_state == X.IsUnmapped,
                     "Minimize button did not hide RayKoi")
            xdo("windowmap", wid)
            wait_for(lambda: window.get_attributes().map_state == X.IsViewable,
                     "RayKoi did not reopen after minimize")
            click_caption(23)
            if gui.wait(timeout=6) != 0:
                raise RuntimeError("Title bar close failed")
            print("PASS custom title bar, maximize, restore, minimize and normal close")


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
