#!/usr/bin/env python3
"""Request a picker from a running portal after replacing its binary."""

import json
import os
import shutil
import signal
import subprocess
import sys
import time

import gi

gi.require_version("GLib", "2.0")
from gi.repository import Gio, GLib

PORTAL_NAME = "org.freedesktop.impl.portal.desktop.breadbin"


def wait_for(check, timeout, what):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(0.05)
    raise SystemExit(f"timed out waiting for {what}")


def read_link(path):
    try:
        return os.readlink(path)
    except OSError:
        return ""


def name_has_owner(bus, name):
    try:
        reply = bus.call_sync(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            GLib.Variant("(s)", (name,)),
            None,
            Gio.DBusCallFlags.NONE,
            1000,
            None,
        )
        return reply.unpack()[0]
    except GLib.Error:
        return False


def children(pid):
    found = []
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        try:
            stat = open(f"/proc/{name}/stat").read().split()
            if int(stat[3]) == pid:
                cmdline = open(f"/proc/{name}/cmdline", "rb").read()
                found.append((int(name), cmdline.replace(b"\0", b" ").decode().strip()))
        except (OSError, ValueError):
            pass
    return found


def picker_child(pid):
    for child, cmdline in children(pid):
        if "--pick" in cmdline:
            return child, cmdline
    return None


def request_picker(bus, token, title):
    me = bus.get_unique_name()[1:].replace(".", "_")
    path = f"/org/freedesktop/portal/desktop/request/{me}/{token}"
    answer = []

    def heard(*args):
        answer.append(args[5].unpack())

    subscription = bus.signal_subscribe(
        None,
        "org.freedesktop.portal.Request",
        "Response",
        path,
        None,
        Gio.DBusSignalFlags.NONE,
        heard,
    )
    started = time.monotonic()
    bus.call_sync(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser",
        "OpenFile",
        GLib.Variant(
            "(ssa{sv})",
            ("", title, {"handle_token": GLib.Variant("s", token)}),
        ),
        None,
        Gio.DBusCallFlags.NONE,
        10000,
        None,
    )
    return subscription, answer, started


def wait_response(bus, subscription, answer, timeout, what):
    end = time.monotonic() + timeout
    context = GLib.MainContext.default()
    while time.monotonic() < end and not answer:
        context.iteration(False)
        time.sleep(0.02)
    bus.signal_unsubscribe(subscription)
    if not answer:
        raise SystemExit(f"timed out waiting for {what}")
    code, results = answer[0]
    return code, results


def picker_windows():
    try:
        output = subprocess.run(
            ["swaymsg", "-t", "get_tree", "-r"],
            check=True,
            capture_output=True,
            text=True,
            timeout=5,
        ).stdout
    except (OSError, subprocess.SubprocessError):
        return []
    nodes = []

    def walk(node):
        if isinstance(node, dict):
            if node.get("app_id") or node.get("name"):
                nodes.append(node)
            for child in node.get("nodes", []):
                walk(child)
            for child in node.get("floating_nodes", []):
                walk(child)

    walk(json.loads(output))
    return nodes


def main():
    install = sys.argv[1]
    replacement = sys.argv[2]
    portal_log = sys.argv[3]
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)

    old_inode = os.stat(install).st_ino
    log = open(portal_log, "w")
    portal = subprocess.Popen(
        [install, "--portal"], stdout=log, stderr=subprocess.STDOUT
    )
    try:
        wait_for(
            lambda: name_has_owner(bus, PORTAL_NAME),
            10,
            "the portal to own its bus name",
        )
        wait_for(
            lambda: read_link(f"/proc/{portal.pid}/exe") == install,
            5,
            "the portal to run the installed binary",
        )

        temporary = install + ".new"
        shutil.copy2(replacement, temporary)
        os.replace(temporary, install)
        new_inode = os.stat(install).st_ino
        if new_inode == old_inode:
            raise SystemExit("replacing the binary did not change its inode")
        wait_for(
            lambda: read_link(f"/proc/{portal.pid}/exe") == install + " (deleted)",
            5,
            "the portal exe to be marked deleted",
        )

        subscription, answer, started = request_picker(bus, "replaced", "Test picker")
        child = wait_for(
            lambda: picker_child(portal.pid),
            10,
            "a picker process after replacing the binary",
        )
        child_pid, cmdline = child
        child_inode = os.stat(f"/proc/{child_pid}/exe").st_ino
        if child_inode != new_inode:
            raise SystemExit("the picker did not run the replacement binary")
        wait_for(
            lambda: [
                node
                for node in picker_windows()
                if node.get("app_id") == "breadbin-picker"
                or "Test picker" in node.get("name", "")
            ],
            5,
            "a picker window on the headless display",
        )
        print(f"picker opened as pid {child_pid}: {cmdline}")

        os.kill(child_pid, signal.SIGTERM)
        code, results = wait_response(
            bus, subscription, answer, 5, "the cancelled picker response"
        )
        if code != 1:
            raise SystemExit(f"cancelled picker returned code {code}, not 1")
        print(f"cancelled picker returned code {code}: {results}")

        os.unlink(install)
        subscription, answer, started = request_picker(bus, "missing", "Missing picker")
        code, results = wait_response(
            bus, subscription, answer, 5, "the failed picker response"
        )
        if code != 2:
            raise SystemExit(f"failed picker returned code {code}, not 2")
        if portal.poll() is not None:
            raise SystemExit("the portal exited after a failed spawn")
        print(f"failed spawn returned code {code} in {time.monotonic() - started:.2f}s")
    finally:
        if portal.poll() is None:
            portal.terminate()
            try:
                portal.wait(timeout=5)
            except subprocess.TimeoutExpired:
                portal.kill()
                portal.wait()
        log.close()


if __name__ == "__main__":
    main()
