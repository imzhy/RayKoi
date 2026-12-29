#!/usr/bin/python3
"""Isolated X11 exercise of the advanced dashboard with only loopback traffic."""
import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess as sp
import time

from Xlib import X, display

from desktop import open_ui, xdo, wait_for
from e2e import fixture, listening, process, timeout_handler


def run(args, lab):
    env = lab.client_env()
    root = lab.directory / "settings"
    env.update(XDG_CONFIG_HOME=str(root), HOME=str(lab.directory),
               XDG_CURRENT_DESKTOP="GNOME", GSETTINGS_BACKEND="keyfile")
    env.pop("WAYLAND_DISPLAY", None)
    profile = root / "raykoi/profiles.v1"

    def read():
        return json.loads(profile.read_text())

    def paste(content):
        with process(["xclip", "-quiet", "-selection", "clipboard"], env) as clip:
            clip.stdin.write(content.encode())
            clip.stdin.close()
            time.sleep(0.2)
            xdo("key", "ctrl+v")
            time.sleep(0.6)

    def click(x, y):
        xdo("mousemove", "--window", win, str(x), str(y))
        time.sleep(0.15)
        xdo("click", "1")
        # Keep the pointer inside the window so GPUI clears the hover style.
        xdo("mousemove", "--window", win, "230", "60")
        time.sleep(0.4)

    def select(x, y):
        # The tab click can be queued behind a redraw on software Vulkan.
        # Wait for the selected pill before interacting with its controls.
        click(x, y)
        dpy = display.Display()
        try:
            window = dpy.create_resource_object("window", int(win))

            def selected():
                tile = window.get_image(x - 8, y - 6, 16, 12, X.ZPixmap, 0xffffffff)
                return any(tile.data.count(bgr) > 12 for bgr in
                           (bytes.fromhex("eaf4d6"), bytes.fromhex("423f18")))

            wait_for(selected, f"Control at {x}, {y} did not become selected")
        finally:
            dpy.close()

    def shot(label):
        if args.output:
            sp.run(["import", "-window", win, str(args.output / (label + ".png"))], check=True)

    argv = [str(args.client.resolve()), "--socks-port", str(lab.socks_port),
            "--http-port", str(lab.http_port)]
    with process(argv, env) as gui:
        win = open_ui(gui)
        select(430, 38)
        shot("routes")
        select(595, 107)
        click(758, 470)
        wait_for(lambda: profile.exists() and read()["rules"]["mode"] == "Direct",
                 "Direct mode was not saved")
        select(320, 38)
        click(735, 140)
        wait_for(lambda: listening(lab.http_port), "Direct without a node failed")
        lab.check()
        click(735, 140)
        wait_for(lambda: not listening(lab.http_port), "Direct proxy did not stop")
        print("PASS direct routing without any nodes")
        paste(lab.link() + "\ntrojan://pass@localhost:443?security=tls#other")
        assert len(read()["nodes"]) == 2
        select(375, 38)
        shot("tools")
        click(115, 161)
        xdo("type", "--delay", "50", "stable")
        click(757, 161)
        shot("group")
        assert read()["groups"] == {"1": "stable"}
        select(320, 38)
        click(85, 539)
        xdo("type", "--delay", "50", "stable")
        time.sleep(0.5)
        shot("filter")
        xdo("key", "ctrl+a", "BackSpace", "Escape")
        time.sleep(0.5)
        select(430, 38)
        select(773, 107)
        click(331, 218)
        xdo("type", "home.example")
        click(330, 305)
        xdo("type", "127.0.0.1/32")
        click(330, 395)
        xdo("type", "127.0.0.1")
        click(759, 470)
        wait_for(lambda: read()["rules"]["internal_dns"] == "127.0.0.1",
                 "Direct DNS was not saved")
        assert read()["rules"]["mode"] == "China"
        select(320, 38)
        click(740, 140)
        wait_for(lambda: listening(lab.http_port), "Geo/DNS config rejected")
        time.sleep(1.0)
        shot("china")
        lab.check(allowed=False)
        click(740, 140)
        wait_for(lambda: not listening(lab.http_port), "Not stopped")
        print("PASS direct DNS, geodata and block before LAN")
        select(430, 38)
        select(498, 109)
        click(765, 470)
        wait_for(lambda: read()["rules"]["mode"] == "Proxy", "Proxy mode was not saved")
        select(590, 38)
        shot("settings")
        click(767, 157)
        click(767, 230)
        shot("dark")
        select(300, 38)
        shot("en")
        click(766, 148)
        time.sleep(1)
        shot("running")
        lab.check()
        peer = socket.create_connection(("127.0.0.1", lab.socks_port), timeout=3)
        peer.sendall(b"\x05\x01\x00")
        assert peer.recv(2) == b"\x05\x00"
        time.sleep(1.4)
        select(480, 38)
        shot("traffic")
        click(769, 245)
        assert not peer.recv(1)
        select(548, 38)
        shot("events")
        assert read()["dark"] and read()["english"]
        peer.close()
        select(285, 38)
        click(740, 140)
        wait_for(lambda: not listening(lab.http_port), "Not stopped")
        stats = json.loads(profile.with_name("traffic.v1.json").read_text())
        assert stats[0]["up"] and stats[0]["down"]
        print("PASS group, appearance, language, traffic and persistence")
        if args.qr:
            with process(["xclip", "-quiet", "-selection", "clipboard", "-t", "image/png"], env) as clip:
                clip.stdin.write(args.qr.read_bytes())
                clip.stdin.close()
                time.sleep(0.4)
                xdo("key", "ctrl+v")
                time.sleep(1.0)
                shot("qr")
                wait_for(lambda: len(read()["nodes"]) == 3, "Clipboard QR failed")
            print("PASS node import from clipboard QR")
        assert gui.poll() is None


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("client", type=Path)
    parser.add_argument("xray", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--qr", type=Path)
    args = parser.parse_args()
    if not os.environ.get("XAUTHORITY", "").startswith("/tmp/xvfb-run."):
        parser.error("Use private xvfb-run")
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
    signal.signal(signal.SIGALRM, timeout_handler)
    signal.alarm(100)
    with fixture(args.xray) as lab:
        run(args, lab)
