#!/usr/bin/env python3
"""Exercise the GUI in a dedicated Xvfb session, with a private GSettings file."""
import argparse
import base64
import fcntl
import http.server
import json
import os
from pathlib import Path
import signal
import socket
import subprocess as sp
import threading
import time

from desktop import NAV, PREFS, SWITCH_FIRST, SYSTEM_PROXY, open_ui, switch_off, wait_for, xdo
from e2e import fixture, listening, process, timeout_handler


class Feed(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.hits += 1
        data = self.server.body
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


def run(args, lab, server):
    env = lab.client_env()
    root = lab.directory / "settings"
    env.update(XDG_CONFIG_HOME=str(root), HOME=str(lab.directory),
               XDG_CURRENT_DESKTOP="GNOME", GSETTINGS_BACKEND="keyfile")
    env.pop("WAYLAND_DISPLAY", None)
    profile = root / "raykoi/profiles.v1"
    settings = profile.with_name("settings.json")
    journal = profile.with_name("system-proxy.json")
    settings.parent.mkdir(parents=True, exist_ok=True)
    settings.write_text(json.dumps({"language": "zh", "theme": "light", "auto_check_updates": False}))

    def pref(schema, key, value=None):
        action = ["get"] if value is None else ["set"]
        return sp.check_output(["gsettings", *action, "org.gnome.system.proxy" + schema, key,
                                *([] if value is None else [value])], env=env, text=True).strip()

    def manual():
        return (pref("", "mode") == "'manual'" and pref(".http", "host") == "'127.0.0.1'"
                and pref(".http", "port") == str(lab.http_port)
                and pref(".https", "port") == str(lab.http_port)
                and pref(".socks", "port") == str(lab.socks_port))

    def restored():
        return (not journal.exists() and pref("", "mode") == "'auto'"
                and pref(".http", "host") == "'prior.test.invalid'"
                and pref(".http", "port") == "9210")

    def read():
        return json.loads(profile.read_text())

    def local_only():
        wait_for(lambda: listening(lab.http_port) and listening(lab.socks_port),
                 "Selected node did not start the local proxy")
        lab.check()
        assert restored(), "The local proxy changed the system proxy without a manual request"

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
        xdo("mousemove", "--window", win, "5", "340")
        time.sleep(0.4)

    def shot(label):
        if args.output:
            sp.run(["import", "-window", win, str(args.output / (label + ".png"))], check=True)

    def check_switches_off():
        # Inspect the two switches without ever clicking TUN or requesting elevation.
        from Xlib import display
        click(*NAV["prefs"])
        dpy = display.Display()
        try:
            window = dpy.create_resource_object("window", int(win))
            wait_for(lambda: all(switch_off(window, *PREFS[k]) for k in ("proxy", "tun")),
                     "Expected both system proxy and TUN to be off")
        finally:
            dpy.close()

    def exit_client(child, *, crash=False):
        if crash:
            child.kill()
            child.wait(timeout=5)
        else:
            # The real close button runs the same shutdown path as a tray quit.
            xdo("mousemove", "--window", win, "837", "17")
            time.sleep(0.2)
            xdo("click", "1")
            if child.wait(timeout=8) != 0:
                raise RuntimeError("Title bar close failed")
        wait_for(lambda: not listening(lab.http_port) and not listening(lab.socks_port)
                 and restored(), "Proxy settings or local ports not restored on exit")
        lab.assert_stopped()

    pref("", "mode", "auto")
    pref(".http", "host", "prior.test.invalid")
    pref(".http", "port", "9210")
    assert restored()
    link = lab.link().split("#")[0]
    feed = f"http://127.0.0.1:{server.server_port}/subscription?token=private"
    server.body = base64.b64encode((link + "#订阅节点一\n" + link + "&alpn=http%2F1.1#订阅节点二").encode())
    argv = [str(args.client.resolve())]
    if args.default_ports:
        lab.socks_port, lab.http_port = 10808, 10809
        if listening(lab.socks_port) or listening(lab.http_port):
            raise RuntimeError("Default ports are already in use")
    else:
        argv.extend(["--socks-port", str(lab.socks_port), "--http-port", str(lab.http_port)])
    with process(argv, env) as gui:
        win = open_ui(gui)
        # An invalid request with no node must not arm the next import.
        click(*SYSTEM_PROXY)
        lab.assert_stopped()
        assert restored()
        paste(link + "#本地联调\n" + link + "&alpn=http%2F1.1#备用线路")
        wait_for(profile.exists, "No saved nodes")
        assert len(read()["nodes"]) == 2 and profile.stat().st_mode & 0o077 == 0
        assert set(read()) == {"next", "selected", "nodes", "feeds"}
        local_only()
        click(*NAV["feeds"])
        paste(feed)
        wait_for(lambda: len(read()["nodes"]) == 4, "Missing subscription nodes")
        click(565, 79)
        shot("feeds")
        assert json.loads(settings.read_text())["auto_refresh"] is True
        before = profile.read_bytes()
        server.body = b"bad"
        click(*SWITCH_FIRST)
        wait_for(lambda: server.hits == 2, "No refresh attempt")
        time.sleep(0.4)
        assert before == profile.read_bytes()
        print("PASS manual bulk import, Base64 subscription, failed update retained old nodes")
        click(*NAV["home"])
        # Simulate a failed desktop settings request without touching the host.
        with profile.with_name("proxy.lock").open("r+b") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            click(*SYSTEM_PROXY)
            local_only()
        print("PASS local forwarding survives a failed system proxy request")
        preferences = settings.read_bytes()
        click(*SYSTEM_PROXY)
        wait_for(manual, "Did not apply system proxy")
        assert settings.read_bytes() == preferences
        lab.check()
        click(*NAV["nodes"])
        click(245, 210)
        assert read()["selected"] == read()["nodes"][0]["id"], "Live name click switched nodes"
        click(732, 210)
        wait_for(lambda: read()["selected"] == read()["nodes"][1]["id"], "Selection not saved")
        wait_for(lambda: listening(lab.http_port) and manual(), "Switch lost the system proxy")
        lab.check()
        shot("profiles")
        click(*NAV["home"])
        # Finish a SOCKS greeting across the toggle to catch even a fast restart.
        with socket.create_connection(("127.0.0.1", lab.socks_port), timeout=3) as peer:
            peer.sendall(b"\x05\x01")
            click(*SYSTEM_PROXY)
            wait_for(restored, "Did not restore original settings")
            peer.sendall(b"\x00")
            assert peer.recv(2, socket.MSG_WAITALL) == b"\x05\x00"
        local_only()
        click(*SYSTEM_PROXY)
        wait_for(manual, "Could not re-enable system proxy")
        lab.check()
        exit_client(gui)
        print("PASS manual system proxy, hot switch and clean exit restoration")

    # A clean exit hands the active mode to the next process only. Kill that
    # process without toggling anything to catch a stale resume request.
    with process(argv, env) as gui:
        win = open_ui(gui)
        wait_for(manual, "Relaunch did not resume the system proxy")
        lab.check()
        exit_client(gui, crash=True)

    with process(argv, env) as gui:
        win = open_ui(gui)
        local_only()
        check_switches_off()
        click(*NAV["home"])
        click(*SYSTEM_PROXY)
        wait_for(manual, "Cold launch did not start in local mode after a crash")
        exit_client(gui)
        print("PASS clean relaunch restores system proxy, forced exit resets to local")

    with process(argv, env) as gui:
        win = open_ui(gui)
        wait_for(manual, "Second clean relaunch did not resume the system proxy")
        click(*SYSTEM_PROXY)
        wait_for(restored, "Could not disable the resumed system proxy")
        local_only()
        exit_client(gui)

    with process(argv, env) as gui:
        win = open_ui(gui)
        local_only()
        check_switches_off()
        exit_client(gui)
        print("PASS disabling the resumed system proxy keeps the next launch local")

    with process(argv, dict(env, XDG_CURRENT_DESKTOP="XFCE")) as gui:
        win = open_ui(gui)
        local_only()
        click(*SYSTEM_PROXY)
        local_only()
        exit_client(gui, crash=True)
        print("PASS local proxy on an unsupported desktop")

    data = read()
    data["feeds"][0]["updated"] = 1
    profile.write_text(json.dumps(data))
    server.body = (link + "#刷新后的节点").encode()
    with process(argv, env) as gui:
        win = open_ui(gui)
        local_only()
        wait_for(lambda: len(read()["nodes"]) == 3, "Stale subscription not refreshed")
        assert read()["nodes"][2]["link"].endswith("刷新后的节点")
        assert read()["selected"] == data["selected"] and restored()
        click(*NAV["nodes"])
        click(798, 164)
        click(798, 164)
        assert len(read()["nodes"]) == 2
        click(*NAV["feeds"])
        click(798, 164)
        click(798, 164)
        assert len(read()["nodes"]) == 1 and not read()["feeds"]
        click(*NAV["home"])
        click(*SYSTEM_PROXY)
        wait_for(manual, "Could not enable system proxy after relaunch")
        lab.check()
        print("PASS saved selection, due refresh, delete node/feed, live system proxy toggle")

        # A mismatched TLS name makes it possible to verify that deletion
        # actually restores the first node's forwarding, not just its row.
        click(*NAV["nodes"])
        paste(lab.link(sni="wrong.test.invalid"))
        wait_for(lambda: len(read()["nodes"]) == 2, "Missing alternate node")
        assert read()["selected"] == data["selected"]
        click(732, 210)
        wait_for(lambda: read()["selected"] == read()["nodes"][1]["id"], "Switch failed")
        wait_for(lambda: listening(lab.http_port) and manual(), "Switch lost the system proxy")
        lab.check(allowed=False)
        click(798, 210)
        click(798, 210)
        wait_for(lambda: len(read()["nodes"]) == 1 and read()["selected"] == data["selected"],
                 "Deleting the active node did not select the remaining node")
        wait_for(lambda: listening(lab.http_port) and manual(), "Fallback lost the system proxy")
        lab.check()
        click(798, 164)
        click(798, 164)
        wait_for(lambda: not read()["nodes"] and read()["selected"] is None,
                 "Deleting the last node left a selection")
        wait_for(lambda: not listening(lab.http_port) and not listening(lab.socks_port) and restored(),
                 "Deleting the last node did not release both ports and restore the system proxy")
        lab.assert_stopped()
        paste(link + "#重新导入")
        local_only()
        exit_client(gui, crash=True)
        print("PASS active node fallback, last node cleanup and local-only restart on import")

    # A first subscription on a clean profile selects a node without a row click.
    env["XDG_CONFIG_HOME"] = str(lab.directory / "feed-only")
    profile = Path(env["XDG_CONFIG_HOME"]) / "raykoi/profiles.v1"
    profile.parent.mkdir(parents=True, exist_ok=True)
    profile.with_name("settings.json").write_text(json.dumps({"auto_check_updates": False}))
    with process(argv, env) as gui:
        win = open_ui(gui)
        click(*NAV["feeds"])
        paste(feed)
        wait_for(lambda: listening(lab.http_port), "First subscription did not start the proxy")
        lab.check()
        assert pref("", "mode") == "'none'"
        print("PASS automatic startup from first subscription")

        # Give each loopback subscription a distinct URL and scroll to the end.
        for count in range(2, 13):
            paste(f"{feed}&n={count}")
            wait_for(lambda: len(read()["feeds"]) == count, "Missing loopback subscription")
        feeds = read()["feeds"]
        xdo("mousemove", "--window", win, "390", "374")
        xdo("click", "--repeat", "12", "5")
        time.sleep(0.4)
        click(798, 600)
        click(798, 600)
        wait_for(lambda: read()["feeds"] == feeds[:-1], "Wheel scroll did not reach the last feed")
        lab.check()
        print("PASS mouse wheel scrolling and deleting the last subscription")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("xray", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--default-ports", action="store_true")
    args = parser.parse_args()
    if not os.environ.get("XAUTHORITY", "").startswith("/tmp/xvfb-run."):
        parser.error("Use private xvfb-run")
    if args.output:
        args.output.mkdir(parents=True, exist_ok=True)
    signal.signal(signal.SIGALRM, timeout_handler)
    signal.alarm(130)
    with fixture(args.xray) as lab, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Feed) as server:
        server.hits = 0
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            run(args, lab, server)
        finally:
            server.shutdown()
            thread.join(timeout=2)
