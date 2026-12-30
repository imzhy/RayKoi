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

from desktop import (
    NAV, PREFS, SWITCH_FIRST, SYSTEM_PROXY, THEME_OPTIONS, open_ui, settings_palette, wait_for, xdo,
)
from e2e import fixture, listening, process, timeout_handler


def run(args, lab):
    env = lab.client_env()
    root = lab.directory / "settings"
    env.update(XDG_CONFIG_HOME=str(root), HOME=str(lab.directory), LANGUAGE="zh_CN", LC_ALL="C.UTF-8",
               XDG_CURRENT_DESKTOP="GNOME", GSETTINGS_BACKEND="keyfile")
    env.pop("WAYLAND_DISPLAY", None)
    profile = root / "raykoi/profiles.v1"
    settings = profile.with_name("settings.json")

    def preferences():
        return json.loads(settings.read_text())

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
        # Park in the sidebar gutter to clear hover styles without opening a tooltip.
        xdo("mousemove", "--window", win, "5", "340")
        time.sleep(0.4)

    def wait_running(message):
        wait_for(lambda: listening(lab.http_port) and listening(lab.socks_port), message)

    def proxy_mode():
        return sp.check_output(["gsettings", "get", "org.gnome.system.proxy", "mode"],
                               env=env, timeout=4).strip()

    def wait_window(test, message):
        dpy = display.Display()
        try:
            window = dpy.create_resource_object("window", int(win))
            wait_for(lambda: test(window), message)
        finally:
            dpy.close()

    def wait_indicator(x, y):
        def active(window):
            bar = window.get_image(x, y - 8, 3, 16, X.ZPixmap, 0xffffffff)
            # X11 stores BGR. Allow for antialiasing at the rounded ends.
            return any(bar.data.count(bytes.fromhex(color)) > 24 for color in ("c06700", "ffc24c"))

        wait_window(active, f"Missing navigation indicator at {x}, {y}")

    def select(x, y):
        # The tab click can be queued behind a redraw on software Vulkan.
        click(x, y)
        wait_indicator(10, y)

    def select_route(x, y):
        click(x, y)

        def selected(window):
            tile = window.get_image(x - 12, y - 8, 24, 16, X.ZPixmap, 0xffffffff)
            return any(tile.data.count(bytes.fromhex(color)) > 12 for color in ("faebe3", "5b3d29"))

        wait_window(selected, f"Missing route selection at {x}, {y}")

    def switch_on(window, x, y):
        patch = window.get_image(x - 12, y - 4, 12, 8, X.ZPixmap, 0xffffffff)
        return patch.data.count(bytes.fromhex("af5928")) > 50

    def switch_off(window, x, y):
        # An inactive settings switch has a gray knob at its left end.
        patch = window.get_image(x - 18, y - 6, 16, 12, X.ZPixmap, 0xffffffff)
        return patch.data.count(bytes.fromhex("796b62")) > 50

    def expect_theme(theme):
        wait_for(lambda: preferences()["theme"] == theme, f"Did not save {theme} theme")
        if theme != "system":
            wait_window(lambda window: settings_palette(window, theme == "dark"),
                        f"Missing {theme} settings palette")

    def shot(label):
        if args.output:
            sp.run(["import", "-window", win, str(args.output / (label + ".png"))], check=True)

    argv = [str(args.client.resolve()), "--socks-port", str(lab.socks_port),
            "--http-port", str(lab.http_port)]
    with process(argv, env) as gui:
        win = open_ui(gui)
        select(*NAV["routes"])
        shot("routes")
        select_route(434, 194)
        click(773, 145)
        wait_for(lambda: profile.exists() and read()["rules"]["mode"] == "Direct",
                 "Direct mode was not saved")
        wait_running("Saving Direct without a node did not start the proxy")
        lab.check()
        assert proxy_mode() == b"'none'"
        print("PASS direct routing without any nodes")
        select(*NAV["nodes"])
        paste(lab.link() + "\ntrojan://pass@localhost:443?security=tls#other")
        assert len(read()["nodes"]) == 2
        selected = read()["nodes"][0]["id"]
        assert read()["selected"] == selected
        wait_running("Batch import stopped the local proxy")
        select(*NAV["tools"])
        shot("tools")
        click(400, 229)
        xdo("type", "--delay", "50", "stable")
        click(777, 229)
        shot("group")
        assert read()["groups"] == {"1": "stable"}
        select(*NAV["nodes"])
        click(375, 143)
        xdo("type", "--delay", "50", "stable")
        time.sleep(0.5)
        shot("filter")
        xdo("key", "ctrl+a", "BackSpace", "Escape")
        time.sleep(0.5)
        click(135, 606)
        assert proxy_mode() == b"'none'", "The former sidebar switch still changes system proxy"
        click(*SYSTEM_PROXY)
        wait_for(lambda: proxy_mode() == b"'manual'", "Connection header did not enable system proxy")
        select(*NAV["routes"])
        select_route(745, 194)
        click(400, 339)
        xdo("type", "home.example")
        click(400, 427)
        xdo("type", "127.0.0.1/32")
        click(400, 587)
        xdo("type", "127.0.0.1")
        click(773, 145)
        wait_for(lambda: read()["rules"]["internal_dns"] == "127.0.0.1",
                 "Direct DNS was not saved")
        assert read()["rules"]["mode"] == "China"
        wait_running("Geo/DNS config rejected")
        time.sleep(1.0)
        select(*NAV["nodes"])
        shot("china")
        lab.check(allowed=False)
        assert proxy_mode() == b"'manual'", "Applying China mode lost system proxy"
        print("PASS direct DNS, geodata and block before LAN")
        select(*NAV["routes"])
        select_route(279, 194)
        click(773, 145)
        wait_for(lambda: read()["rules"]["mode"] == "Proxy", "Proxy mode was not saved")
        wait_running("Applying Proxy mode did not restart the local proxy")
        lab.check()
        assert proxy_mode() == b"'manual'", "Applying Proxy mode lost system proxy"
        assert read()["selected"] == selected
        select(*NAV["prefs"])
        wait_indicator(187, PREFS["appearance"][1])
        shot("settings")
        assert preferences()["language"] == "system"
        assert preferences()["theme"] == "system" and "dark" not in preferences()
        assert "nodes" not in preferences() and "feeds" not in preferences()
        assert "auto_proxy" not in preferences()
        wait_window(lambda w: switch_on(w, *PREFS["proxy"]), "Settings lost system proxy state")
        click(*PREFS["proxy"])
        wait_window(lambda w: switch_off(w, *PREFS["proxy"]), "System proxy switch stayed on")
        wait_for(lambda: proxy_mode() == b"'none'", "Settings did not restore system proxy")
        assert "auto_proxy" not in preferences()
        wait_running("Turning off system proxy also stopped the local proxy")
        xdo("key", "ctrl+f")
        xdo("type", "tun")
        time.sleep(0.4)
        # Verify search visually without requesting elevation or enabling TUN.
        first = (PREFS["tun"][0], PREFS["theme"][1])
        wait_window(lambda w: switch_off(w, *first), "TUN search did not show the switch")
        shot("settings-search")
        xdo("key", "Escape")
        wait_window(lambda w: switch_off(w, *PREFS["tun"]), "Escape did not clear settings search")
        # With no query left, Escape must keep the settings page open.
        xdo("key", "Escape")
        time.sleep(0.3)
        wait_indicator(10, NAV["prefs"][1])
        click(*PREFS["appearance"])
        click(*PREFS["language"])
        shot("languages")
        xdo("key", "Escape")
        time.sleep(0.3)
        for code, y in [("ja", 383), ("ko", 410), ("zh", 329), ("system", 302)]:
            click(*PREFS["language"])
            click(PREFS["language"][0], y)
            wait_for(lambda: preferences()["language"] == code, f"Did not save {code}")
            shot("settings-" + code)
        for theme in ("dark", "system", "light"):
            click(*PREFS["theme"])
            if theme == "dark":
                shot("themes")
            click(*THEME_OPTIONS[theme])
            expect_theme(theme)
        wait_indicator(10, NAV["prefs"][1])
        click(*SYSTEM_PROXY)
        wait_for(lambda: proxy_mode() == b"'manual'", "Header switch did not work on Settings")
        wait_window(lambda w: switch_on(w, *PREFS["proxy"]), "Settings did not mirror the header switch")
        # A file edit must survive a conflicting UI change until explicitly reloaded.
        edited = dict(preferences(), language="ko", theme="dark")
        edited["rules"]["mode"] = "China"
        settings.write_text(json.dumps(edited))
        click(*PREFS["theme"])
        click(*THEME_OPTIONS["system"])
        assert preferences() == edited
        wait_window(lambda window: settings_palette(window, False), "Conflict changed the palette")
        click(*PREFS["configuration"])
        wait_indicator(187, PREFS["configuration"][1])
        wait_indicator(10, NAV["prefs"][1])
        shot("settings-config")
        click(*PREFS["reload"])
        click(*PREFS["appearance"])
        expect_theme("dark")
        wait_indicator(187, PREFS["appearance"][1])
        wait_running("Reloading routes stopped the local proxy")
        lab.check(allowed=False)
        assert proxy_mode() == b"'manual'", "Reloading settings lost system proxy"
        shot("reloaded")
        click(*PREFS["theme"])
        xdo("key", "Up", "Return")  # Reload selected Dark, so Up must select Light.
        expect_theme("light")
        assert preferences()["language"] == "ko"
        click(*PREFS["theme"])
        click(*THEME_OPTIONS["dark"])
        expect_theme("dark")
        # Move from Korean to English without using the mouse to select the item.
        click(*PREFS["language"])
        xdo("key", "Up", "Up", "Return")
        wait_for(lambda: preferences()["language"] == "en", "Keyboard language selection failed")
        time.sleep(0.3)
        shot("dark")
        select(*NAV["routes"])
        select_route(279, 194)
        click(773, 145)
        wait_for(lambda: preferences()["rules"]["mode"] == "Proxy", "Could not restore Proxy mode")
        wait_running("Restoring Proxy mode stopped the local proxy")
        assert proxy_mode() == b"'manual'"
        click(*SYSTEM_PROXY)
        wait_for(lambda: proxy_mode() == b"'none'", "Connection header did not disable system proxy")
        select(*NAV["nodes"])
        print("PASS settings navigation, theme and language dropdowns, config conflicts and reload")
        shot("en")
        wait_running("System proxy toggle interrupted the selected node")
        time.sleep(1)
        shot("running")
        lab.check()
        peer = socket.create_connection(("127.0.0.1", lab.socks_port), timeout=3)
        peer.sendall(b"\x05\x01\x00")
        assert peer.recv(2) == b"\x05\x00"
        time.sleep(1.4)
        select(*NAV["traffic"])
        shot("traffic")
        click(791, 368)
        assert not peer.recv(1)
        select(*NAV["logs"])
        shot("events")
        assert preferences()["theme"] == "dark" and preferences()["language"] == "en"
        peer.close()
        select(*NAV["nodes"])

        def traffic_saved():
            path = profile.with_name("traffic.v1.json")
            stats = json.loads(path.read_text()) if path.exists() else []
            return stats and stats[0]["up"] and stats[0]["down"]

        wait_for(traffic_saved, "Running proxy did not persist traffic totals", 20)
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
                assert read()["selected"] == selected, "QR import replaced the active node"
                lab.check()
            print("PASS node import from clipboard QR")
        # Use distinct endpoints and reversed names to detect a stale index.
        before = len(read()["nodes"])
        paste("\n".join(f"trojan://test@node-{i}.example:443?security=tls#Test-{i:02}"
                        for i in range(12, 0, -1)))
        wait_for(lambda: len(read()["nodes"]) == before + 12, "Batch paste failed")
        assert read()["selected"] == selected, "Batch paste replaced the active node"
        lab.check()
        nodes = read()["nodes"]

        def expect_selection(index):
            click(*SWITCH_FIRST)
            wait_for(lambda: read()["selected"] == nodes[index]["id"],
                     f"Wrong selection, expected node {index}")
            wait_running(f"Switching to node {index} stopped the proxy")

            def highlighted(window):
                row = window.get_image(181, 208, 640, 36, X.ZPixmap, 0xffffffff)
                return row.data.count(bytes.fromhex("4a3223")) > 16000

            wait_window(highlighted, "Running node is not highlighted in the dark theme")

        # Fewer than two viewports. Scrolling to the end keeps the last
        # nine rows visible, including rows from the original viewport.
        xdo("key", "Page_Down")
        time.sleep(0.4)
        expect_selection(-9)
        xdo("key", "Page_Up")
        time.sleep(0.4)
        expect_selection(0)
        xdo("key", "ctrl+f")
        xdo("type", "--delay", "60", "Test-")
        xdo("key", "Escape")
        time.sleep(0.4)
        click(217, 189)
        expect_selection(-1)
        click(217, 189)
        expect_selection(before)
        print("PASS continuous keyboard scrolling, search, sorting and restoring default order")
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
    signal.alarm(120)
    with fixture(args.xray) as lab:
        run(args, lab)
