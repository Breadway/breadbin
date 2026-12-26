#!/usr/bin/env python3
"""Asks for files as programs do, and answers with real keys. Run test-picker.sh."""

import os
import subprocess
import sys
import time
from urllib.parse import unquote

import gi
from gi.repository import Gio, GLib

HOME = os.environ["HOME"]
assert HOME.startswith("/tmp/kn."), HOME
sys.path.insert(0, os.environ["KNEAD_REPO"] + "/scripts")
import smoke
from smoke import CTRL, check, shot, until

KEYS = dict(zip("qwertyuiop", range(16, 26))) | dict(zip("asdfghjkl", range(30, 39)))
KEYS |= dict(zip("zxcvbnm", range(44, 51))) | dict(zip("1234567890", range(2, 12)))
KEYS |= {" ": 57, "\n": 28, "esc": 1, "down": 108, "up": 103, ".": 52, "tab": 15, "del": 111, "f2": 60}
smoke.KEYS = KEYS
TOP = HOME + "/files"
uri = lambda name: f"file://{TOP}/{name}".rstrip("/")
pause = time.sleep


def windows():
    """With titles and programs, which the list of workspaces leaves out."""
    return smoke.ask({"request": "state"})["data"]["windows"]


def write(name, text=""):
    os.makedirs(os.path.dirname(f"{TOP}/{name}"), exist_ok=True)
    with open(f"{TOP}/{name}", "w") as f:
        f.write(text)


class Asked:
    """One request to the portal, by the bus itself."""

    count = 0

    def __init__(self, bus, method, title, **options):
        Asked.count += 1
        token = f"t{Asked.count}"
        self.bus, self.answer = bus, None
        me = bus.get_unique_name()[1:].replace(".", "_")
        self.path = f"/org/freedesktop/portal/desktop/request/{me}/{token}"
        bus.signal_subscribe(None, "org.freedesktop.portal.Request", "Response", self.path, None, 0, self.heard)
        options["handle_token"] = GLib.Variant("s", token)
        options.setdefault("current_folder", GLib.Variant("ay", TOP.encode() + b"\0"))
        bus.call_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.FileChooser", method, GLib.Variant("(ssa{sv})", ("", title, options)), None, 0, 20000, None)
        until(f"a window opens for {title}", lambda: any(w["title"] == title for w in windows().values()))
        pause(0.6)

    def heard(self, _bus, _sender, _path, _interface, _signal, values):
        self.answer = values.unpack()

    def wait(self):
        end = time.monotonic() + 5
        while self.answer is None and time.monotonic() < end:
            GLib.MainContext.default().iteration(False)
            pause(0.02)
        return self.answer or (None, {})

    def close(self):
        self.bus.call_sync("org.freedesktop.portal.Desktop", self.path, "org.freedesktop.portal.Request", "Close", None, None, 0, 5000, None)


def typed(keys, text):
    for c in text:
        keys.tap(c)
    pause(0.2)


def main():
    for name in ("a.txt", "b.png", "c.PNG", "d e.txt", ".hidden.png", "inner/deep.png"):
        write(name, "old")
    keys = smoke.Input()
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    text = lambda s: GLib.Variant("s", s)
    pictures = ("Pictures", [(0, "*.png")])
    everything = ("Everything", [(0, "*")])

    # Open one file, with a filter
    ask = Asked(bus, "OpenFile", "Pick a picture", accept_label=text("_Use it"), filters=GLib.Variant("a(sa(us))", [pictures, everything]))
    shot("pick-open")
    window = next(iter(smoke.windows().values()))
    check("the window floats", window.get("floating"), window)
    # The folder comes first, then b.png.
    keys.tap("down")
    keys.tap("down")
    keys.tap("\n")
    how, got = ask.wait()
    check("a file is given to the program", (how, got.get("uris")) == (0, [uri("b.png")]), (how, got))
    check("with the filter that was used", got.get("current_filter") == pictures, got.get("current_filter"))
    until("the window closes", lambda: not windows())

    # Going into a folder, and several files
    ask = Asked(bus, "OpenFile", "Pick many", multiple=GLib.Variant("b", True))
    keys.tap("down")
    keys.tap("\n")
    pause(0.6)
    keys.tap("down")
    keys.tap("\n")
    how, got = ask.wait()
    check("a folder is gone into", got.get("uris") == [uri("inner/deep.png")], got)
    ask = Asked(bus, "OpenFile", "Pick all", multiple=GLib.Variant("b", True))
    keys.tap("a", CTRL)
    keys.tap("\n")
    how, got = ask.wait()
    check("several files can be chosen, and no folders", got.get("uris") == [uri(n) for n in ("a.txt", "b.png", "c.PNG", "d%20e.txt")], got)
    ask = Asked(bus, "OpenFile", "Pick only one")
    keys.tap("a", CTRL)
    keys.tap("del")
    keys.tap("f2")
    pause(0.3)
    shot("pick-one")
    keys.tap("esc")
    how, got = ask.wait()
    check("Escape cancels", how == 1 and not got.get("uris"), (how, got))
    check("and nothing can be deleted there", sorted(os.listdir(TOP)) == [".hidden.png", "a.txt", "b.png", "c.PNG", "d e.txt", "inner"])

    # A folder
    ask = Asked(bus, "OpenFile", "Pick a folder", directory=GLib.Variant("b", True))
    shot("pick-folder")
    # The first goes into it, the second takes it.
    keys.tap("down")
    keys.tap("\n")
    pause(0.6)
    keys.tap("\n")
    how, got = ask.wait()
    check("a folder can be chosen", got.get("uris") == [uri("inner")], got)

    # Saving
    choices = GLib.Variant("a(ssa(ss)s)", [("bg", "Background", [], "true"), ("q", "Quality", [("lo", "Low"), ("hi", "High")], "hi")])
    ask = Asked(bus, "SaveFile", "Save it", current_name=text("new.png"), choices=choices)
    shot("save")
    # Only the part before the ending is selected.
    typed(keys, "mine")
    keys.tap("\n")
    how, got = ask.wait()
    check("a name can be typed over", got.get("uris") == [uri("mine.png")], got)
    check("other choices come back", got.get("choices") == [("bg", "true"), ("q", "hi")], got.get("choices"))
    check("saving leaves writing to the program", not os.path.exists(TOP + "/mine.png"))
    ask = Asked(bus, "SaveFile", "Save over", current_name=text("a.txt"))
    keys.tap("\n")
    pause(0.4)
    shot("save-over")
    check("saving over a file asks", ask.answer is None and windows())
    keys.tap("esc")
    pause(0.4)
    check("and Escape goes back", len(windows()) == 1)
    keys.tap("esc")
    how, got = ask.wait()
    check("so nothing was chosen", how == 1, (how, got))

    # Several at once
    files = GLib.Variant("aay", [b"a.txt\0", b"n.txt\0", b"n.txt\0"])
    ask = Asked(bus, "SaveFiles", "Save all", files=files)
    keys.tap("\n")
    how, got = ask.wait()
    check("files with taken names get new ones", [unquote(u) for u in got.get("uris", [])] == [uri(n) for n in ("a (2).txt", "n.txt", "n (2).txt")], got)

    # The program goes away
    ask = Asked(bus, "OpenFile", "Never mind")
    ask.close()
    until("a program can take it back", lambda: not windows(), 4)
    # Closed with the window's own key
    ask = Asked(bus, "OpenFile", "Close me")
    smoke.do("close")
    how, got = ask.wait()
    check("closing the window cancels", how == 1, (how, got))

    # A program made with GTK
    app = subprocess.Popen(["zenity", "--file-selection", f"--filename={TOP}/"], env=os.environ | {"GDK_DEBUG": "portals", "GTK_USE_PORTAL": "1"}, stdout=subprocess.PIPE, text=True)
    until("GTK opens it", lambda: len(windows()) >= 1)
    pause(1)
    shot("pick-gtk")
    check("and it is breadbin", any("breadbin-picker" in w.values() for w in windows().values()), windows())
    keys.tap("down")
    keys.tap("down")
    keys.tap("\n")
    try:
        said = app.communicate(timeout=5)[0].strip()
    except subprocess.TimeoutExpired:
        app.kill()
        said = None
    check("GTK gets the file", said == TOP + "/a.txt", said)
    sys.exit(bool(smoke.failures))


main()
