#!/usr/bin/python3
"""Exercise real GPUI appearance notifications on an isolated X11 desktop."""
import argparse
import json
import os
from pathlib import Path
import tempfile
import time

import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib
from Xlib import X, display

from desktop import NAV, PREFS, THEME_OPTIONS, open_ui, settings_palette, wait_for, xdo
from e2e import process

SETTINGS = "org.freedesktop.portal.Settings"
APPEARANCE = "org.freedesktop.appearance"


class Portal(dbus.service.Object):
    scheme = 1  # Start dark. The fallback without a portal would be light.

    def __init__(self, bus):
        name = dbus.service.BusName("org.freedesktop.portal.Desktop", bus=bus, do_not_queue=True)
        super().__init__(bus, "/org/freedesktop/portal/desktop", bus_name=name)

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, interface, key):
        return dbus.UInt32(2)

    @dbus.service.method(SETTINGS, in_signature="ss", out_signature="v")
    def Read(self, namespace, key):
        if (namespace, key) == (APPEARANCE, "color-scheme"):
            return dbus.UInt32(self.scheme, variant_level=2)
        raise dbus.DBusException("Not provided", name="org.freedesktop.portal.Error.NotFound")

    @dbus.service.signal(SETTINGS, signature="ssv")
    def SettingChanged(self, namespace, key, value):
        self.scheme = value


def run(client, root):
    DBusGMainLoop(set_as_default=True)
    portal = Portal(dbus.SessionBus())
    env = dict(os.environ, HOME=root, XDG_CONFIG_HOME=root, XDG_RUNTIME_DIR=root)
    env.pop("WAYLAND_DISPLAY", None)
    path = Path(root) / "raykoi/settings.json"
    with process([str(client.resolve())], env) as gui:
        win = open_ui(gui)
        dpy = display.Display()
        window = dpy.create_resource_object("window", int(win))
        in_settings = False

        def expect(mode, dark):
            def painted():
                context = GLib.MainContext.default()
                while context.pending():
                    context.iteration(False)
                assert gui.poll() is None
                if json.loads(path.read_text())["theme"] != mode:
                    return False
                if in_settings:
                    return settings_palette(window, dark)
                # Sample the flat content surface just inside the upper border.
                data = window.get_image(520, 54, 12, 6, X.ZPixmap, 0xffffffff).data
                color = bytes.fromhex("25201e" if dark else "ffffff")
                return data.count(color) > 50

            wait_for(painted, f"Expected {mode=} {dark=} with portal scheme {portal.scheme}")

        def signal(scheme):
            # The initial palette arrives before GPUI has finished reading the
            # other portal settings and subscribing to SettingChanged.
            context = GLib.MainContext.default()
            until = time.monotonic() + 0.5
            while time.monotonic() < until:
                while context.pending():
                    context.iteration(False)
                time.sleep(0.01)
            portal.SettingChanged(APPEARANCE, "color-scheme", dbus.UInt32(scheme))
            time.sleep(0.3)

        def click(x, y):
            xdo("mousemove", "--window", win, str(x), str(y))
            time.sleep(0.1)
            xdo("click", "1")
            time.sleep(0.3)

        try:
            initial = path.read_bytes()
            defaults = json.loads(initial)
            assert defaults["auto_check_updates"] is True and defaults["update_channel"] == "stable"
            expect("system", True)
            signal(2)
            expect("system", False)
            signal(1)
            expect("system", True)
            assert path.read_bytes() == initial
            click(*NAV["prefs"])
            in_settings = True
            click(*PREFS["theme"])
            click(*THEME_OPTIONS["light"])
            expect("light", False)
            for scheme in (2, 1):
                signal(scheme)
                expect("light", False)
            click(*PREFS["theme"])
            click(*THEME_OPTIONS["dark"])
            expect("dark", True)
            signal(2)
            expect("dark", True)
            click(*PREFS["theme"])
            click(*THEME_OPTIONS["system"])
            expect("system", False)
            signal(1)
            expect("system", True)
            signal(0)
            expect("system", False)
            assert json.loads(path.read_text()) == defaults
            print("PASS live portal changes, fixed light/dark and resuming system theme")
        finally:
            dpy.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("client", type=Path)
    args = parser.parse_args()
    if not os.environ.get("XAUTHORITY", "").startswith("/tmp/xvfb-run."):
        parser.error("Use dbus-run-session and a private xvfb-run")
    with tempfile.TemporaryDirectory() as root:
        run(args.client, root)
