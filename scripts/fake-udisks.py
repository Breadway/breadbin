#!/usr/bin/env python3
"""Stands in for udisks on a bus of its own, with one USB disk that is a folder.

Usage: fake-udisks.py FOLDER LOG
"""

import os
import sys

from gi.repository import Gio, GLib

FOLDER, LOG = sys.argv[1:]
PATH = "/org/freedesktop/UDisks2"
STICK, DRIVE = PATH + "/block_devices/sdx1", PATH + "/drives/Stick"
SYSTEM = PATH + "/block_devices/sda1"
XML = """<node>
<interface name="org.freedesktop.DBus.ObjectManager">
 <method name="GetManagedObjects"><arg direction="out" type="a{oa{sa{sv}}}"/></method>
</interface>
<interface name="org.freedesktop.UDisks2.Filesystem">
 <method name="Mount"><arg direction="in" type="a{sv}"/><arg direction="out" type="s"/></method>
 <method name="Unmount"><arg direction="in" type="a{sv}"/></method>
</interface>
<interface name="org.freedesktop.UDisks2.Drive">
 <method name="Eject"><arg direction="in" type="a{sv}"/></method>
 <method name="PowerOff"><arg direction="in" type="a{sv}"/></method>
</interface>
</node>"""
mounted = False
V = GLib.Variant


def objects():
    def disk(label, system, at, drive):
        block = {"HintSystem": V("b", system), "HintIgnore": V("b", False), "IdLabel": V("s", label), "Size": V("t", 8_000_000_000), "Drive": V("o", drive)}
        points = [at.encode() + b"\0"] if at else []
        return {"org.freedesktop.UDisks2.Block": block, "org.freedesktop.UDisks2.Filesystem": {"MountPoints": V("aay", points)}}

    about = {"Ejectable": V("b", True), "CanPowerOff": V("b", True)}
    return {
        SYSTEM: disk("Inside", True, "/", "/"),
        STICK: disk("Stick", False, FOLDER if mounted else "", DRIVE),
        DRIVE: {"org.freedesktop.UDisks2.Drive": about},
    }


def call(bus, _sender, path, _interface, method, _values, reply):
    global mounted
    if method == "GetManagedObjects":
        return reply.return_value(V("(a{oa{sa{sv}}})", (objects(),)))
    with open(LOG, "a") as f:
        f.write(f"{method} {path}\n")
    if method == "Unmount" and os.path.exists(FOLDER + "/busy"):
        return reply.return_dbus_error("org.freedesktop.UDisks2.Error.DeviceBusy", "target is busy")
    if method in ("Mount", "Unmount"):
        mounted = method == "Mount"
        changed = V("(sa{sv}as)", ("org.freedesktop.UDisks2.Filesystem", {}, ["MountPoints"]))
        bus.emit_signal(None, STICK, "org.freedesktop.DBus.Properties", "PropertiesChanged", changed)
    reply.return_value(V("(s)", (FOLDER,)) if method == "Mount" else None)


def ready(bus, _name):
    manager, files, drive = Gio.DBusNodeInfo.new_for_xml(XML).interfaces
    for path, what in ((PATH, manager), (STICK, files), (DRIVE, drive)):
        bus.register_object(path, what, call, None, None)


Gio.bus_own_name(Gio.BusType.SESSION, "org.freedesktop.UDisks2", 0, ready, None, None)
GLib.MainLoop().run()
