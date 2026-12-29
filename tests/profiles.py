#!/usr/bin/env python3
"""Exercise the GUI in a dedicated Xvfb session, with a private GSettings file."""
import argparse
import base64
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess as sp
import threading
import time

from desktop import open_ui, xdo, wait_for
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
    journal = profile.with_name("system-proxy.json")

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
        xdo("mousemove", "1", "1")
        time.sleep(0.4)

    def shot(label):
        if args.output:
            sp.run(["import", "-window", win, str(args.output / (label + ".png"))], check=True)

    def stop(child):
        child.kill()
        child.wait(timeout=5)
        wait_for(lambda: not listening(lab.http_port) and restored(), "Proxy settings not restored")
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
        paste(link + "#本地联调\n" + link + "&alpn=http%2F1.1#备用线路")
        wait_for(profile.exists, "No saved nodes")
        assert len(read()["nodes"]) == 2 and profile.stat().st_mode & 0o077 == 0
        click(135, 235)
        paste(feed)
        wait_for(lambda: len(read()["nodes"]) == 4, "Missing subscription nodes")
        click(565, 237)
        shot("feeds")
        assert read()["auto_refresh"]
        before = profile.read_bytes()
        server.body = b"bad"
        click(697, 295)
        wait_for(lambda: server.hits == 2, "No refresh attempt")
        time.sleep(0.4)
        assert before == profile.read_bytes()
        print("PASS manual bulk import, Base64 subscription, failed update retained old nodes")
        click(55, 235)
        click(795, 604)
        assert read()["auto_proxy"] and restored()
        click(735, 139)
        wait_for(manual, "Did not apply system proxy")
        lab.check()
        click(699, 358)
        wait_for(lambda: read()["selected"] == read()["nodes"][1]["id"], "Selection not saved")
        wait_for(lambda: listening(lab.http_port), "Switch failed")
        lab.check()
        assert manual()
        shot("profiles")
        click(735, 139)
        wait_for(restored, "Did not restore original settings")
        lab.assert_stopped()
        click(735, 139)
        wait_for(manual, "Did not apply system proxy on restart")
        stop(gui)
        print("PASS system proxy, hot switch and normal + forced-exit restoration")

    # The same profile may move between desktop sessions. Keep the GNOME
    # preference but do not switch GSettings or block local forwarding on Xfce.
    with process(argv, dict(env, XDG_CURRENT_DESKTOP="XFCE")) as gui:
        win = open_ui(gui)
        click(735, 139)
        wait_for(lambda: listening(lab.http_port), "Local proxy did not start on Xfce")
        lab.check()
        assert restored() and read()["auto_proxy"]
        click(795, 604)
        assert restored() and read()["auto_proxy"]
        stop(gui)
        print("PASS manual proxy in an unrecognized desktop with saved GNOME preference")

    data = read()
    data["feeds"][0]["updated"] = 1
    profile.write_text(json.dumps(data))
    server.body = (link + "#刷新后的节点").encode()
    with process(argv, env) as gui:
        win = open_ui(gui)
        wait_for(lambda: len(read()["nodes"]) == 3, "Stale subscription not refreshed")
        assert read()["nodes"][2]["link"].endswith("刷新后的节点")
        assert read()["selected"] == data["selected"] and restored()
        click(780, 295)
        click(780, 295)
        assert len(read()["nodes"]) == 2
        click(135, 235)
        click(780, 295)
        click(780, 295)
        assert len(read()["nodes"]) == 1 and not read()["feeds"]
        click(735, 139)
        wait_for(manual, "Proxy preference not persisted")
        lab.check()
        click(795, 604)
        wait_for(restored, "Live proxy toggle did not restore settings")
        lab.check()
        stop(gui)
        print("PASS saved selection, due refresh, delete node/feed, live system proxy toggle")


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
    signal.alarm(100)
    with fixture(args.xray) as lab, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Feed) as server:
        server.hits = 0
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            run(args, lab, server)
        finally:
            server.shutdown()
            thread.join(timeout=2)
