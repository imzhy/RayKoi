#!/usr/bin/python3
"""Isolated X11 exercise of the advanced dashboard with only loopback traffic."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import subprocess as sp
import time

from Xlib import X, display

from desktop import (
    NAV, PREFS, SWITCH_X, SYSTEM_PROXY, THEME_OPTIONS, add_action, file_chooser, library_row,
    node_highlighted, open_ui, settings_palette, switch_off, wait_for, xdo,
)
from e2e import fixture, listening, process, timeout_handler


def check_speed_scroll(win):
    # Let the final loopback burst pass the right edge. With no more traffic
    # the shape is fixed, so any movement must come from scrolling history.
    time.sleep(3)
    dpy = display.Display()
    try:
        window = dpy.create_resource_object("window", int(win))
        points = []
        start = time.monotonic()
        while time.monotonic() - start < 2.2:
            # Weight green pixels by coverage to measure fractional positions
            # even when a single frame moves the line by much less than 1 px.
            width = 150
            data = window.get_image(680, 315, width, 190, X.ZPixmap, 0xffffffff).data
            stamp = time.monotonic()
            moment = weight = 0
            for i in range(0, len(data), 4):
                b, g, r = data[i:i + 3]
                if g > b + 5 and g > r + 15:
                    weight += g - r
                    moment += (i // 4 % width) * (g - r)
            assert weight, "Loopback download peak disappeared from speed history"
            points.append((stamp, moment / weight))
            time.sleep(0.05)
    finally:
        dpy.close()

    # The default plot spans ~550 pixels in 180 s. Check both speed and
    # intermediate positions so one large jump per sample cannot pass.
    elapsed = points[-1][0] - points[0][0]
    advance = points[0][1] - points[-1][1]
    positions = len({round(x * 4) for _, x in points})
    assert positions >= 8 and 2.3 * elapsed <= advance <= 3.8 * elapsed, (
        f"Expected continuous 3-minute scrolling, got {advance:.2f}px in "
        f"{elapsed:.2f}s at {positions} distinct quarter-pixel positions")
    print(f"PASS speed history moved {advance:.2f}px in {elapsed:.2f}s at {positions} positions")


def run(args, lab):
    env = lab.client_env()
    root = lab.directory / "settings"
    env.update(XDG_CONFIG_HOME=str(root), HOME=str(lab.directory), LANGUAGE="zh_CN", LC_ALL="C.UTF-8",
               XDG_CURRENT_DESKTOP="GNOME", GSETTINGS_BACKEND="keyfile")
    env.pop("WAYLAND_DISPLAY", None)
    # Capture external links without launching a browser or contacting the projects.
    opened = lab.directory / "opened-url"
    opener = lab.directory / "xdg-open"
    opener.write_text('#!/bin/sh\necho "$1" > "$HOME/opened-url"\n')
    opener.chmod(0o700)
    # On WSL the URL opener tries Windows PowerShell before xdg-open.
    # Keep it inside the private Linux test session.
    env["PATH"] = str(lab.directory) + os.pathsep + os.defpath
    profile = root / "raykoi/profiles.v1"
    settings = profile.with_name("settings.json")
    # Keep the loopback fixture independent of GitHub and of future releases.
    settings.parent.mkdir(parents=True, exist_ok=True)
    settings.write_text(json.dumps({"auto_check_updates": False}))
    traffic_dir = profile.with_name("traffic.v3")

    def preferences():
        return json.loads(settings.read_text())

    def read():
        return json.loads(profile.read_text())

    def selected_history():
        catalog = read()
        node = next(n for n in catalog["nodes"] if n["id"] == catalog["selected"])
        identity = node["id"].to_bytes(8, "big") + node["link"].partition("#")[0].encode()
        return traffic_dir / (hashlib.sha256(identity).hexdigest() + ".json")

    def assert_unmetered():
        assert not list(traffic_dir.glob("*.json")), "Counted direct or blocked traffic"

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

    def wait_selected(x, y):
        def selected(window):
            tile = window.get_image(x - 12, y - 8, 24, 16, X.ZPixmap, 0xffffffff)
            return any(tile.data.count(bytes.fromhex(color)) > 12 for color in ("faebe3", "5b3d29"))

        wait_window(selected, f"Missing selection at {x}, {y}")

    def select_route(x, y):
        click(x, y)
        wait_selected(x, y)

    def switch_on(window, x, y):
        patch = window.get_image(x - 12, y - 4, 12, 8, X.ZPixmap, 0xffffffff)
        return patch.data.count(bytes.fromhex("af5928")) > 50

    def speed_curves(window):
        # The 1 px strokes blend with the background. Check the hue of both
        # traces inside the plot, clear of legends, axes and the zero baseline.
        plot = window.get_image(300, 300, 530, 229, X.ZPixmap, 0xffffffff)
        blue = green = 0
        for i in range(0, len(plot.data), 4):
            b, g, r = plot.data[i:i + 3]
            blue += b > g + 20 and g > r + 10
            green += g > b + 10 and b > r + 20
            if min(blue, green) >= 5:
                return True
        return False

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
    with file_chooser(lab.directory) as import_file, process(argv, env) as gui:
        win = open_ui(gui)
        wait_indicator(10, NAV["home"][1])
        shot("home")
        click(512, 392)  # The empty home page opens the node library.
        wait_indicator(10, NAV["nodes"][1])
        select(*NAV["home"])
        print("PASS select a node from the empty home page")
        click(699, 17)  # GitHub, immediately left of the three window controls.
        wait_for(lambda: opened.exists() and opened.read_text().strip() ==
                 "https://github.com/imzhy/RayKoi", "Title bar did not open the RayKoi repository")
        select(*NAV["routes"])
        shot("routes")
        select_route(434, 130)
        click(773, 81)
        wait_for(lambda: preferences().get("rules", {}).get("mode") == "Direct",
                 "Direct mode was not saved")
        wait_running("Saving Direct without a node did not start the proxy")
        lab.check()
        assert proxy_mode() == b"'none'"
        print("PASS direct routing without any nodes")
        select(*NAV["nodes"])
        import_file(win, lab.link() + "\ntrojan://pass@localhost:443?security=tls#other")
        wait_for(lambda: len(read()["nodes"]) == 2, "Initial batch import failed")
        selected = read()["nodes"][0]["id"]
        assert read()["selected"] == selected
        wait_running("Batch import stopped the local proxy")
        click(375, 79)
        xdo("type", "--delay", "50", "other")
        time.sleep(0.5)
        shot("filter")
        xdo("key", "ctrl+a", "BackSpace", "Escape")
        time.sleep(0.5)
        click(135, 606)
        assert proxy_mode() == b"'none'", "The former sidebar switch still changes system proxy"
        lab.check()
        select(*NAV["home"])
        assert_unmetered()
        click(*SYSTEM_PROXY)
        wait_for(lambda: proxy_mode() == b"'manual'", "Home did not enable system proxy")
        select(*NAV["routes"])
        select_route(745, 130)
        click(400, 275)
        xdo("type", "home.example")
        click(400, 363)
        xdo("type", "127.0.0.1/32")
        click(400, 523)
        xdo("type", "127.0.0.1")
        click(773, 81)
        wait_for(lambda: preferences()["rules"]["internal_dns"] == "127.0.0.1",
                 "Direct DNS was not saved")
        assert preferences()["rules"]["mode"] == "China"
        wait_running("Geo/DNS config rejected")
        time.sleep(1.0)
        select(*NAV["nodes"])
        shot("china")
        lab.check(allowed=False)
        assert proxy_mode() == b"'manual'", "Applying China mode lost system proxy"
        print("PASS direct DNS, geodata and block before LAN")
        select(*NAV["routes"])
        select_route(279, 130)
        click(773, 81)
        wait_for(lambda: preferences()["rules"]["mode"] == "Proxy", "Proxy mode was not saved")
        wait_running("Applying Proxy mode did not restart the local proxy")
        select(*NAV["home"])
        # Start the graph at rest and let the previous session flush.
        time.sleep(1.2)
        assert_unmetered()
        lab.check()
        assert proxy_mode() == b"'manual'", "Applying Proxy mode lost system proxy"
        assert read()["selected"] == selected
        wait_window(speed_curves, "Missing upload/download curves after a proxied request")
        shot("speed")
        if args.check_motion:
            check_speed_scroll(win)
        select(*NAV["prefs"])
        wait_indicator(187, PREFS["appearance"][1])
        shot("settings")
        saved = preferences()
        assert saved["language"] == "system" and saved["theme"] == "system"
        assert saved["auto_check_updates"] is False and saved["update_channel"] == "stable"
        assert "nodes" not in saved and "feeds" not in saved
        wait_window(lambda w: switch_on(w, *PREFS["proxy"]), "Settings lost system proxy state")
        click(*PREFS["proxy"])
        wait_window(lambda w: switch_off(w, *PREFS["proxy"]), "System proxy switch stayed on")
        wait_for(lambda: proxy_mode() == b"'none'", "Settings did not restore system proxy")
        assert preferences() == saved, "Toggling the system proxy rewrote preferences"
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
        click(*PREFS["software"])
        wait_indicator(187, PREFS["software"][1])
        shot("settings-software")
        click(*PREFS["open_source"])
        wait_indicator(187, PREFS["open_source"][1])
        shot("settings-open-source")
        click(525, PREFS["theme"][1])
        wait_for(lambda: opened.exists() and opened.read_text().strip() ==
                 "https://github.com/zed-industries/gpui", "GPUI project link did not open")
        xdo("key", "ctrl+f")
        xdo("type", "xtls")
        time.sleep(0.4)
        click(525, PREFS["theme"][1])
        wait_for(lambda: opened.read_text().strip() == "https://github.com/XTLS/Xray-core",
                 "Searching by repository did not open Xray-core")
        click(*PREFS["appearance"])
        click(*PREFS["language"])
        shot("languages")
        xdo("key", "Escape")
        time.sleep(0.3)
        for code, y in [("ja", 319), ("ko", 346), ("zh", 265), ("system", 238)]:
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
        select(*NAV["home"])
        click(*SYSTEM_PROXY)
        wait_for(lambda: proxy_mode() == b"'manual'", "Home did not re-enable system proxy")
        select(*NAV["prefs"])
        wait_window(lambda w: switch_on(w, *PREFS["proxy"]), "Settings did not mirror Home")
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
        select_route(279, 130)
        click(773, 81)
        wait_for(lambda: preferences()["rules"]["mode"] == "Proxy", "Could not restore Proxy mode")
        wait_running("Restoring Proxy mode stopped the local proxy")
        assert proxy_mode() == b"'manual'"
        select(*NAV["home"])
        click(*SYSTEM_PROXY)
        wait_for(lambda: proxy_mode() == b"'none'", "Home did not disable system proxy")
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
        # Negotiation alone does not reach an outbound. Keep a routed TCP
        # request open at the origin so the active tab can disconnect it.
        peer.sendall(b"\x05\x01\x00\x01\x7f\x00\x00\x01" + lab.target.server_port.to_bytes(2, "big"))
        with peer.makefile("rb") as response:
            assert response.read(10)[:4] == b"\x05\x00\x00\x01"
        peer.sendall(b" " * 32)
        time.sleep(1.4)
        select(*NAV["traffic"])
        wait_selected(246, 219)
        shot("traffic-daily")
        click(273, 304)
        wait_selected(330, 219)
        shot("traffic-apps")
        click(412, 219)
        wait_selected(412, 219)
        shot("traffic-sites")
        click(784, 81)  # Clear the day filter.
        click(498, 219)
        wait_selected(498, 219)
        shot("traffic")
        click(791, 304)
        assert not peer.recv(1)
        select(*NAV["logs"])
        shot("events")
        assert preferences()["theme"] == "dark" and preferences()["language"] == "en"
        peer.close()
        select(*NAV["nodes"])

        selected_path = selected_history()

        def traffic_saved():
            stats = json.loads(selected_path.read_text()) if selected_path.exists() else []
            if not stats or "127.0.0.1" not in stats[0]["usage"]["sites"]:
                return False
            for day in stats:
                for group in ("apps", "sites"):
                    pairs = day["usage"][group].values()
                    assert sum(n[0] for n in pairs) == day["up"]
                    assert sum(n[1] for n in pairs) == day["down"]
            return stats[0]["up"] and stats[0]["down"]

        wait_for(traffic_saved, "Running proxy did not persist traffic totals", 20)
        assert list(traffic_dir.glob("*.json")) == [selected_path]
        print("PASS appearance, language, traffic and persistence")
        if args.qr:
            import_file(win, args.qr.read_bytes())
            wait_for(lambda: len(read()["nodes"]) == 3, "QR image import failed")
            shot("qr")
            assert "batch" not in read()["nodes"][2]
            assert read()["selected"] == selected, "QR import replaced the active node"
            lab.check()
            print("PASS node import from QR image file")
        # Use distinct endpoints and reversed names to detect a stale index.
        before = len(read()["nodes"])
        import_file(win, "\n".join(f"trojan://test@node-{i}.example:443?security=tls#Test-{i:02}"
                                   for i in range(12, 0, -1)))
        wait_for(lambda: len(read()["nodes"]) == before + 12, "Batch import failed")
        assert read()["selected"] == selected, "Batch import replaced the active node"
        lab.check()
        nodes = read()["nodes"]

        def expect_selection(index, y=library_row(1)):
            click(SWITCH_X, y)
            wait_for(lambda: read()["selected"] == nodes[index]["id"],
                     f"Wrong selection, expected node {index}")
            wait_running(f"Switching to node {index} stopped the proxy")
            wait_window(lambda w: node_highlighted(w, y, dark=True),
                        "Running node is not highlighted in the dark theme")

        # At the end the 482 px viewport holds ten 46 px rows and a partial row.
        xdo("key", "Page_Down")
        time.sleep(0.4)
        expect_selection(-10, y=library_row(0) + 22)
        assert selected_history() != selected_path and not selected_history().exists()
        select(*NAV["traffic"])
        click(246, 219)
        wait_selected(246, 219)
        click(273, 304)  # An old node's daily row would open the Apps tab.
        wait_selected(246, 219)
        select(*NAV["nodes"])
        xdo("key", "Page_Up")
        time.sleep(0.4)
        expect_selection(0)
        assert selected_history() == selected_path and traffic_saved()
        click(225, library_row(0))
        wait_window(lambda w: not node_highlighted(w, library_row(1), dark=True),
                    "Group did not collapse")
        assert read()["selected"] == selected
        click(225, library_row(0))
        wait_window(lambda w: node_highlighted(w, library_row(1), dark=True),
                    "Group did not expand")
        print("PASS collapsing and expanding the active group preserves selection")
        select(*NAV["home"])
        xdo("key", "ctrl+f")
        wait_indicator(10, NAV["nodes"][1])
        xdo("type", "--delay", "60", "Test-")
        xdo("key", "Escape")
        time.sleep(0.4)
        click(217, 125)
        expect_selection(-1)
        click(217, 125)
        expect_selection(before)
        # A search with just one match still has its original batch header.
        xdo("key", "ctrl+f", "ctrl+a")
        xdo("type", "--delay", "60", "Test-01")
        xdo("key", "Escape")
        time.sleep(0.4)
        expect_selection(-1)
        print("PASS continuous keyboard scrolling, search, sorting and restoring default order")
        # Submitting the default VLESS form and switching to a password-based
        # protocol must each produce one independent node, even with a search active.
        for index, protocol in enumerate(("vless", "trojan"), start=1):
            add_action(win, "node")
            if protocol == "trojan":
                click(263, 249)
                click(272, 350)
                click(240, 343)
            else:
                click(240, 312)
            paste(f"{protocol}.example")
            if protocol == "vless":
                click(245, 375)
                paste("00112233-4455-4677-8899-aabbccddeeff")
            else:
                click(245, 406)
                paste("test@pass")
            xdo("key", "Return")
            wait_for(lambda: len(read()["nodes"]) == len(nodes) + index,
                     f"Could not add {protocol} from the node form")
            added = read()["nodes"][-1]
            assert added["link"].startswith(protocol + "://") and "batch" not in added
            assert read()["selected"] == nodes[-1]["id"]
        print("PASS manual VLESS and Trojan entry, protocol switching and input paste")

        # Opening the form focuses the link textarea. Pasting changes the draft only.
        before = len(read()["nodes"])
        link = "trojan://demo@link.example:8443?type=ws&path=%2Fchat#Link"
        add_action(win, "node")
        paste(link + "\n")
        shot("node-link")
        assert len(read()["nodes"]) == before
        click(660, 611)
        wait_for(lambda: len(read()["nodes"]) == before + 1, "Link was not saved")
        assert read()["nodes"][-1]["link"] == link

        add_action(win, "node")
        paste("trojan://demo@old.example:443#Old")
        paste(link + "\n" + link)
        click(660, 580)
        assert len(read()["nodes"]) == before + 1, "Invalid paste submitted the previous node"
        click(245, 187)
        paste("ss://aes-128-gcm:demo@new.example:8388#New")
        click(510, 312)
        xdo("key", "ctrl+a")
        paste("Edited")
        xdo("key", "Return")
        wait_for(lambda: len(read()["nodes"]) == before + 2, "Edited link was not saved")
        assert read()["nodes"][-1]["link"] == "ss://aes-128-gcm%3Ademo@new.example:8388#Edited"
        assert read()["selected"] == nodes[-1]["id"]
        print("PASS node link autofill, invalid paste, protocol replacement and edits")

        # The sing-box shortcut must initialize TUIC's UUID and password fields
        # before the user interacts with the protocol selector.
        xdo("mousemove", "--window", win, "807", "79")
        time.sleep(0.4)
        shot("add-menu")
        click(752, 432)
        shot("add-tuic")
        click(240, 305)
        paste("tuic.example")
        click(240, 368)
        paste("00112233-4455-4677-8899-aabbccddeeff")
        click(240, 431)
        paste("demo")
        xdo("key", "Return")
        wait_for(lambda: len(read()["nodes"]) == before + 3, "TUIC menu shortcut failed")
        assert read()["nodes"][-1]["link"].startswith(
            "tuic://00112233-4455-4677-8899-aabbccddeeff:demo@tuic.example:443?")
        assert read()["selected"] == nodes[-1]["id"]
        print("PASS grouped protocol shortcut and TUIC form submission")
        assert gui.poll() is None


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("client", type=Path)
    parser.add_argument("xray", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--qr", type=Path)
    parser.add_argument("--check-motion", action="store_true",
                        help="Check the scrolling speed graph with reduced motion disabled")
    args = parser.parse_args()
    if not os.environ.get("XAUTHORITY", "").startswith("/tmp/xvfb-run."):
        parser.error("Use private xvfb-run")
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
    signal.signal(signal.SIGALRM, timeout_handler)
    # Allow for the extra protocol and clipboard interactions on software rendering.
    signal.alarm(150)
    with fixture(args.xray) as lab:
        run(args, lab)
