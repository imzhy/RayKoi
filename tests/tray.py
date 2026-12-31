#!/usr/bin/python3
"""dbus-run-session -- xvfb-run -a /usr/bin/python3 tests/tray.py CLIENT XRAY [--hide]"""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess as sp
import time

import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

from desktop import NAV, PREFS, SYSTEM_PROXY, open_ui, wait_for, xdo
from e2e import fixture, listening, process, timeout_handler

WATCHER = "org.kde.StatusNotifierWatcher"
ITEM = "org.kde.StatusNotifierItem"
PROPS = "org.freedesktop.DBus.Properties"
SHOW, QUIT = "打开 RayKoi", "退出 RayKoi"


class Watcher(dbus.service.Object):
    item = None

    def __init__(self, bus):
        name = dbus.service.BusName(WATCHER, bus=bus, do_not_queue=True)
        super().__init__(bus, "/StatusNotifierWatcher", bus_name=name)

    @dbus.service.method(WATCHER, in_signature="s", out_signature="", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, service, sender=None):
        # Both a D-Bus name and a sender-relative object path are valid.
        self.item = (sender, service) if service.startswith("/") else (service, "/StatusNotifierItem")

    @dbus.service.method(PROPS, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        items = ["".join(self.item)] if self.item else []
        return {"ProtocolVersion": 0, "IsStatusNotifierHostRegistered": True,
                "RegisteredStatusNotifierItems": dbus.Array(items, signature="s")}

    @dbus.service.method(PROPS, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        return self.GetAll(interface)[name]


def run(args, lab):
    DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    watcher = Watcher(bus)
    env = lab.client_env()
    env.pop("WAYLAND_DISPLAY", None)
    env.update(HOME=str(lab.directory), XDG_CONFIG_HOME=str(lab.directory / "config"),
               LANGUAGE="zh_CN", LC_ALL="C.UTF-8",
               XDG_RUNTIME_DIR=str(lab.directory), XDG_CURRENT_DESKTOP="GNOME", GSETTINGS_BACKEND="keyfile")
    argv = [str(args.client.resolve()), "--socks-port", str(lab.socks_port),
            "--http-port", str(lab.http_port)]
    with process(argv, env) as gui:
        def until(predicate, message):
            def poll():
                context = GLib.MainContext.default()
                while context.pending():
                    context.iteration(False)
                if gui.poll() is not None:
                    raise RuntimeError("RayKoi unexpectedly exited")
                return predicate()
            wait_for(poll, message)

        def visible():
            return sp.run(["xdotool", "search", "--onlyvisible", "--pid", str(gui.pid)],
                          stdout=sp.DEVNULL, timeout=3).returncode == 0

        until(lambda: watcher.item and visible(), "No tray registration or RayKoi window")
        name, path = watcher.item
        obj = dbus.Interface(bus.get_object(name, path), PROPS)
        if obj.Get(ITEM, "Id") != "raykoi" or not obj.Get(ITEM, "IconPixmap"):
            raise RuntimeError("Missing RayKoi tray identity or icon")
        menu = dbus.Interface(bus.get_object(name, obj.Get(ITEM, "Menu")), "com.canonical.dbusmenu")

        def entries():
            _, root = menu.GetLayout(0, -1, dbus.Array([], signature="s"), timeout=4)
            return {props["label"]: (number, bool(props.get("enabled", True)))
                    for number, props, _ in root[2] if props.get("label")}

        def click(label):
            number, enabled = entries()[label]
            if not enabled:
                raise RuntimeError(f"Disabled tray command {label}")
            menu.Event(number, "clicked", dbus.Int32(0, variant_level=1), dbus.UInt32(0), timeout=4)

        def state(running):
            layout = entries()
            return ("启动代理" not in layout and "停止代理" not in layout
                    and layout[SHOW][1] and layout[QUIT][1]
                    and listening(lab.http_port) == running and listening(lab.socks_port) == running)

        def window_click(x, y):
            xdo("mousemove", "--window", win, str(x), str(y))
            time.sleep(0.25)
            xdo("click", "1")
            time.sleep(0.4)

        def proxy_mode():
            return sp.check_output(["gsettings", "get", "org.gnome.system.proxy", "mode"],
                                   env=env, timeout=4).strip()

        until(lambda: state(False), "Unexpected initial tray state")
        win = open_ui(gui)
        with process(["xclip", "-quiet", "-selection", "clipboard"], env) as clipboard:
            clipboard.stdin.write(lab.link().encode())
            clipboard.stdin.close()
            time.sleep(0.6)
            xdo("key", "ctrl+v")
            profile = Path(env["XDG_CONFIG_HOME"]) / "raykoi" / "profiles.v1"
            until(lambda: profile.exists() and json.loads(profile.read_text())["nodes"],
                  "No pasted node before testing tray actions")
        until(lambda: state(True), "Tray did not reflect automatic startup")
        assert proxy_mode() == b"'none'"
        # Private keyfile backend only. Quit while connected must also restore it.
        window_click(*NAV["home"])
        window_click(*SYSTEM_PROXY)
        until(lambda: proxy_mode() == b"'manual'", "Could not turn on system proxy")
        if args.minimize:
            for x, y in [NAV["prefs"], PREFS["minimize"]]:
                window_click(x, y)
            xdo("windowminimize", win)
            until(lambda: not visible(), "Minimize failed")
            time.sleep(0.7)
            click(SHOW)
            until(visible, "Show after minimize failed")
            restored = xdo("search", "--onlyvisible", "--pid", str(gui.pid)).splitlines()[0]
            assert win != restored, "Window only minimized, not moved to tray"
            win = restored
            print("PASS native X11 minimize to tray")
        if args.hide:
            window_click(834, 688)
            until(lambda: not visible(), "Tray button did not hide RayKoi")
        lab.check()
        click(SHOW)
        until(visible, "Tray Show did not restore RayKoi")
        win = open_ui(gui)
        assert state(True) and proxy_mode() == b"'manual'"
        window_click(*NAV["home"])
        window_click(*SYSTEM_PROXY)
        until(lambda: proxy_mode() == b"'none'", "Could not disable system proxy")
        lab.check()
        window_click(*SYSTEM_PROXY)
        until(lambda: proxy_mode() == b"'manual'", "Could not re-enable system proxy")
        click(QUIT)
        if gui.wait(timeout=6) != 0:
            raise RuntimeError("Tray quit failed")
        if proxy_mode() != b"'none'":
            raise RuntimeError("Tray quit did not restore proxy settings")
        lab.assert_stopped()
        print("PASS tray menu, hide/show, continuous local forwarding, quit and restoration")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("xray", type=Path)
    parser.add_argument("--minimize", action="store_true", help="Requires a private X11 window manager")
    parser.add_argument("--hide", action="store_true")
    args = parser.parse_args()
    private = ("unix:path=/tmp/dbus-", "unix:abstract=/tmp/dbus-")
    if (not os.environ.get("XAUTHORITY", "").startswith("/tmp/xvfb-run.")
            or not os.environ.get("DBUS_SESSION_BUS_ADDRESS", "").startswith(private)):
        parser.error("Run on a private dbus-run-session and xvfb-run display")
    signal.signal(signal.SIGALRM, timeout_handler)
    signal.alarm(75)
    with fixture(args.xray) as lab:
        run(args, lab)
