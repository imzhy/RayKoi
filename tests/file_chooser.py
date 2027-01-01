#!/usr/bin/python3
"""Return one fixture from the XDG file chooser on the package test's private bus."""
import os
from pathlib import Path
import sys

import dbus.lowlevel
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

DESKTOP = "/org/freedesktop/portal/desktop"


class FileChooser(dbus.service.Object):
    def __init__(self, path):
        self.uri = path.resolve().as_uri()
        self.bus = dbus.SessionBus()
        name = dbus.service.BusName("org.freedesktop.portal.Desktop", bus=self.bus, do_not_queue=True)
        super().__init__(self.bus, DESKTOP, bus_name=name)

    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, interface, key):
        return dbus.UInt32(4)

    @dbus.service.method("org.freedesktop.portal.FileChooser", in_signature="ssa{sv}",
                         out_signature="o", sender_keyword="sender")
    def OpenFile(self, window, title, options, sender=None):
        client = sender.lstrip(":").replace(".", "_")
        handle = f"{DESKTOP}/request/{client}/{options['handle_token']}"

        def complete():
            signal = dbus.lowlevel.SignalMessage(handle, "org.freedesktop.portal.Request", "Response")
            signal.set_destination(sender)
            signal.append(0, {"uris": dbus.Array([self.uri], signature="s")}, signature="ua{sv}")
            self.bus.send_message(signal)
            return False

        # As with a real dialog, return the request handle before sending its reply.
        GLib.timeout_add(100, complete)
        return handle


if __name__ == "__main__":
    private = ("unix:path=/tmp/dbus-", "unix:abstract=/tmp/dbus-")
    if not os.environ.get("DBUS_SESSION_BUS_ADDRESS", "").startswith(private):
        sys.exit("Use a private dbus-run-session")
    DBusGMainLoop(set_as_default=True)
    chooser = FileChooser(Path(sys.argv[1]))
    print("ready", flush=True)
    GLib.MainLoop().run()
