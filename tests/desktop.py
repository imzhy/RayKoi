#!/usr/bin/env python3
"""Run with dbus-run-session and a private Xvfb display."""
import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import select
import signal
import subprocess as sp
import sys
import time
from e2e import fixture, listening, process, timeout_handler

# Client coordinates at the default 860 × 704 X11 window size. Navigation
# stays in the same place when the app language or tray availability changes.
NAV = {
    "home": (76, 66), "nodes": (76, 104), "routes": (76, 142),
    "traffic": (76, 180), "logs": (76, 218), "prefs": (76, 644),
}
PREFS = {
    "search": (260, 79), "appearance": (255, 121), "configuration": (255, 235),
    "software": (255, 273), "open_source": (255, 311),
    "theme": (760, 127), "language": (760, 197), "minimize": (799, 383),
    "proxy": (799, 499), "tun": (799, 569), "reload": (780, 127),
}
THEME_OPTIONS = {"system": (760, 168), "light": (760, 199), "dark": (760, 229)}
SWITCH_X = 732
SYSTEM_PROXY = (807, 81)  # Right side of the connection header on Home.


def library_row(index):
    """Center Y of a fully visible row, counting group headers as rows."""
    return 164 + 46 * index


def node_highlighted(window, y, dark=False):
    from Xlib import X
    row = window.get_image(181, y - 18, 640, 36, X.ZPixmap, 0xffffffff)
    color = bytes.fromhex("4a3223" if dark else "fdf4ef")
    return row.data.count(color) > 16000


def has_logo(image, left=0, top=0):
    """Compare the title bar with the full-color launcher artwork at 1x."""
    from PIL import Image, ImageChops, ImageStat
    # Ignore the transparent rim, which blends with the current theme.
    inner = (2, 2, 30, 30)
    with Image.open(Path(__file__).resolve().parents[1] / "assets/raykoi-256.png") as icon:
        expected = icon.resize((32, 32)).convert("RGB").crop(inner)
    # Allow a pixel of compositor rounding and variation from GPU filtering.
    for dy in (0, -1, 1):
        for dx in (0, -1, 1):
            x, y = left + 14 + dx, top + 8 + dy
            tile = image.crop((x, y, x + 32, y + 32)).convert("RGB")
            diff = ImageChops.difference(tile.crop(inner), expected)
            if max(ImageStat.Stat(diff).mean) < 20:
                return True
    return False


def wait_for(test, message, deadline_seconds=10):
    end = time.monotonic() + deadline_seconds
    while time.monotonic() < end:
        if test():
            return
        time.sleep(0.1)
    raise RuntimeError(message)


def xdo(*args):
    return sp.check_output(["xdotool", *args], timeout=5, text=True).strip()


def add_action(win, action):
    y = {"node": "122", "import": "156", "subscribe": "190"}[action]
    xdo("mousemove", "--window", win, "807", "79")  # Hover over + without clicking.
    time.sleep(0.4)
    xdo("mousemove", "--window", win, "770", y)
    time.sleep(0.15)
    xdo("click", "1")
    xdo("mousemove", "--window", win, "5", "340")
    time.sleep(0.4)


@contextmanager
def file_chooser(directory):
    # Own the private bus name before the client starts. The portal runs
    # separately so waits in these scripts cannot block its D-Bus replies.
    path = directory / "node import.txt"
    cmd = [sys.executable, str(Path(__file__).with_name("file_chooser.py")), str(path)]
    with process(cmd, os.environ, sp.PIPE) as portal:
        if not select.select([portal.stdout], [], [], 5)[0] or portal.stdout.readline() != b"ready\n":
            raise RuntimeError("Cannot start the file chooser. Run inside dbus-run-session.")

        def import_file(win, content):
            path.write_bytes(content.encode() if isinstance(content, str) else content)
            add_action(win, "import")

        yield import_file


def settings_palette(window, dark):
    # The first settings card is translucent. Check each BGR channel, ignoring alpha.
    from Xlib import X
    data = window.get_image(570, PREFS["theme"][1], 12, 6, X.ZPixmap, 0xffffffff).data
    pixels = (data[i:i + 3] for i in range(0, len(data), 4))
    return sum(max(pixel) < 100 if dark else min(pixel) > 160 for pixel in pixels) > 50


def switch_off(window, x, y):
    # An inactive settings switch has a gray knob at its left end.
    from Xlib import X
    patch = window.get_image(x - 18, y - 6, 16, 12, X.ZPixmap, 0xffffffff)
    return patch.data.count(bytes.fromhex("796b62")) > 50


def open_ui(child):
    # Mapping the X11 window can precede the first software-rendered frame.
    from Xlib import X, display
    win = xdo("search", "--sync", "--onlyvisible", "--pid", str(child.pid)).splitlines()[0]
    wait_for(lambda: xdo("getwindowname", win) == "RayKoi", "Unexpected window title")
    xdo("windowfocus", win)
    dpy = display.Display()
    try:
        window = dpy.create_resource_object("window", int(win))

        def painted():
            if child.poll() is not None:
                raise RuntimeError("RayKoi exited before the first frame")
            # Look for a rendered header, not a uniform background.
            pixels = window.get_image(0, 0, 240, 64, X.ZPixmap, 0xffffffff)
            return len(set(pixels.data[::4])) > 12

        wait_for(painted, "No rendered RayKoi header", 20)
    finally:
        dpy.close()
    return win


def run(args, lab):
    # Force the bundled core path by default, independently of the CLI tests.
    env = lab.client_env()
    env.update(XDG_CONFIG_HOME=str(lab.directory / "config"), HOME=str(lab.directory),
               XDG_CURRENT_DESKTOP="GNOME", GSETTINGS_BACKEND="keyfile")
    if Path(args.client).resolve().with_name("xray") == Path(args.xray).resolve():
        env.pop("XRAY_PATH", None)
    argv = [str(args.client.resolve())]
    if args.default_ports:
        lab.socks_port, lab.http_port = 10808, 10809
        if listening(lab.socks_port) or listening(lab.http_port):
            raise RuntimeError("Default ports are already in use")
    else:
        argv.extend(["--http-port", str(lab.http_port), "--socks-port", str(lab.socks_port)])
    with file_chooser(lab.directory) as import_file, process(argv, env) as gui:
        win = open_ui(gui)

        def screenshot(label):
            if args.output:
                time.sleep(0.5)
                from PIL import Image
                path = args.output / (label + ".png")

                def rendered():
                    sp.run(["import", "-window", win, str(path)], check=True, timeout=6)
                    with Image.open(path) as image:
                        return has_logo(image)

                wait_for(rendered, f"{label}: missing RayKoi logo")

        def click(x, y):
            xdo("mousemove", "--window", win, str(x), str(y))
            time.sleep(0.15)
            xdo("click", "1")
            xdo("mousemove", "--window", win, "5", "340")
            time.sleep(0.3)

        def started():
            return listening(lab.socks_port) and listening(lab.http_port)

        screenshot("empty")
        link = lab.link().split("#")[0] + "#本地联调"
        with process(["xclip", "-quiet", "-selection", "clipboard"], env) as clipboard:
            clipboard.stdin.write(link.encode())
            clipboard.stdin.close()
            time.sleep(0.2)
            for page in ("home", "nodes"):
                click(*NAV[page])
                xdo("key", "ctrl+v")
                time.sleep(0.5)
                assert not started() and not (lab.directory / "config/raykoi/profiles.v1").exists(), (
                    f"Ctrl+V unexpectedly imported a node from {page}")
            print("PASS Ctrl+V outside an input leaves the node library empty")
            import_file(win, link)
            wait_for(started, "The first imported node did not launch Xray")
            lab.check()
            screenshot("active")
            print("PASS file import, automatic startup and both proxy protocols")
            click(580, 688)
            copied = sp.check_output(["xclip", "-selection", "clipboard", "-o"], timeout=4)
            if copied != f"socks5h://127.0.0.1:{lab.socks_port}".encode():
                raise RuntimeError("Wrong clipboard result")
            # Enter must leave local forwarding available.
            xdo("key", "Return")
            time.sleep(0.4)
            lab.check()
            screenshot("node")
            print("PASS copy and uninterrupted local forwarding after Enter")
            # Verify that only this test's Xray dies if its owning GUI disappears.
            gui.kill()
            gui.wait(timeout=4)
            wait_for(lambda: not listening(lab.socks_port) and not listening(lab.http_port),
                     "Xray survived GUI termination")
            lab.assert_stopped()
            print("PASS child cleanup after GUI termination")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("xray", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--default-ports", action="store_true", help="Test without port overrides")
    args = parser.parse_args()
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
    if not os.environ.get("XAUTHORITY", "").startswith("/tmp/xvfb-run."):
        parser.error("Please use xvfb-run on a dedicated test display")
    signal.signal(signal.SIGALRM, timeout_handler)
    signal.alarm(75)
    with fixture(args.xray) as lab:
        run(args, lab)
