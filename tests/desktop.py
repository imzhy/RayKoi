#!/usr/bin/env python3
"""Run under a private Xvfb display. Never reads or writes the desktop clipboard."""
import argparse
import os
from pathlib import Path
import signal
import subprocess as sp
import time
from e2e import fixture, listening, process, timeout_handler


def wait_for(test, message, deadline_seconds=10):
    end = time.monotonic() + deadline_seconds
    while time.monotonic() < end:
        if test():
            return
        time.sleep(0.1)
    raise RuntimeError(message)


def xdo(*args):
    return sp.check_output(["xdotool", *args], timeout=5, text=True).strip()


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
    with process(argv, env) as gui:
        win = open_ui(gui)

        def screenshot(label):
            if args.output:
                time.sleep(0.5)
                from PIL import Image
                path = args.output / (label + ".png")

                def rendered():
                    sp.run(["import", "-window", win, str(path)], check=True, timeout=6)
                    with Image.open(path) as image:
                        tile = image.crop((28, 20, 63, 55)).convert("RGB")
                        counts = {rgb: n for n, rgb in tile.getcolors(35 * 35)}
                        return (counts.get((0, 121, 103), 0) > 500 and
                                counts.get((255, 255, 255), 0) > 100)

                wait_for(rendered, f"{label}: missing RayKoi logo")

        def click(x, y):
            xdo("mousemove", "--window", win, str(x), str(y))
            time.sleep(0.15)
            xdo("click", "1")
            xdo("mousemove", "1", "1")
            time.sleep(0.3)

        def toggle():
            click(737, 137)

        def started():
            return listening(lab.socks_port) and listening(lab.http_port)

        screenshot("empty")
        with process(["xclip", "-quiet", "-selection", "clipboard"], env) as clipboard:
            clipboard.stdin.write((lab.link().split("#")[0]+"#本地联调").encode())
            clipboard.stdin.close()
            time.sleep(0.2)
            xdo("key", "ctrl+v")
            time.sleep(0.5)
            if started():
                raise RuntimeError("Import must not launch Xray")
            screenshot("node")
            toggle()
            wait_for(started, "GUI did not launch Xray")
            lab.check()
            screenshot("active")
            print("PASS clipboard import, GUI start and both proxy protocols")
            click(180, 600)
            copied = sp.check_output(["xclip", "-selection", "clipboard", "-o"], timeout=4)
            if copied != f"socks5h://127.0.0.1:{lab.socks_port}".encode():
                raise RuntimeError("Wrong clipboard result")
            toggle()
            wait_for(lambda: not started(), "Stop button left listeners open")
            lab.assert_stopped()
            toggle()
            wait_for(started, "GUI restart failed")
            lab.check()
            print("PASS copy, stop and restart")
            # Verify that only this test's Xray dies if its owning GUI disappears.
            gui.kill()
            gui.wait(timeout=4)
            wait_for(lambda: not started(), "Xray survived GUI termination")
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
