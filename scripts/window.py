#!/usr/bin/env python3
"""Uses breadbin with real key and mouse events. Run test-window.sh."""

import json
import os
import socket
import subprocess
import sys
import threading
import time

HOME = os.environ["HOME"]
# The files below are moved and deleted, so this must never be a real home.
assert HOME.startswith("/tmp/kn."), HOME
sys.path.insert(0, os.environ["KNEAD_REPO"] + "/scripts")
import smoke
from smoke import CTRL, LEFT, RIGHT, SHIFT, ask, check, shot, until, windows

KEYS = dict(zip("qwertyuiop", range(16, 26))) | dict(zip("asdfghjkl", range(30, 39)))
KEYS |= dict(zip("zxcvbnm", range(44, 51))) | dict(zip("1234567890", range(2, 12)))
KEYS |= {" ": 57, "\n": 28, "esc": 1, "down": 108, "up": 103, "f2": 60, "del": 111, ".": 52, "end": 107, "tab": 15, "/": 53, "back": 14, "right": 106, "f3": 61, "home": 102}
smoke.KEYS = KEYS
TOP = HOME + "/files"
CONFIG = HOME + "/.config/breadbin/config.toml"
STICK = HOME + "/run/Stick"
there = lambda name: os.path.lexists(f"{TOP}/{name}")
names = lambda folder="": sorted(os.listdir(f"{TOP}/{folder}"))


def write(name, text=""):
    os.makedirs(os.path.dirname(f"{TOP}/{name}"), exist_ok=True)
    with open(f"{TOP}/{name}", "w") as f:
        f.write(text)


def read(name):
    with open(f"{TOP}/{name}") as f:
        return f.read()


def title():
    return next((w["title"] for w in ask({"request": "state"})["data"]["windows"].values()), None)


HEARD = []


def breadd():
    """Stands in for breadd, and remembers what it is told."""
    folder = os.environ["XDG_RUNTIME_DIR"] + "/bread"
    os.makedirs(folder, exist_ok=True)
    with socket.socket(socket.AF_UNIX) as s:
        s.bind(folder + "/breadd.sock")
        s.listen(50)
        while True:
            client = s.accept()[0]
            line = client.makefile().readline()
            if line:
                HEARD.append(json.loads(line)["params"])
                client.sendall(b'{"id":"1","result":{}}\n')
            client.close()


def msg(request, *more, **values):
    said = subprocess.run([os.environ["BREADBIN"], "msg", *more, json.dumps({"request": request, **values})], capture_output=True, text=True, timeout=15)
    try:
        return json.loads(said.stdout)
    except ValueError:
        return {"ok": False, "error": said.stderr}


def control(keys, app):
    """Tabs, searching below, the socket and events."""
    pause = time.sleep
    state = lambda: msg("state")["data"]
    at = lambda: state()["at"].get("path")
    with open(CONFIG, "w") as f:
        f.write('[[action]]\nname = "Tell"\ntell = "mine"\n[menu]\nentries = ["open"]\n')
    pause(1)

    # The socket
    now = state()
    check("a script can ask what is shown", now["at"] == {"path": TOP} and now["tabs"] == 1, now)
    folder = os.environ["XDG_RUNTIME_DIR"] + "/breadbin"
    check("the socket is private", os.stat(folder).st_mode & 0o777 == 0o700 and [os.stat(f"{folder}/{n}").st_mode & 0o777 for n in os.listdir(folder)] == [0o600])
    check("and a window can be named", msg("state", "--window", str(app.pid))["ok"] and not msg("state", "--window", "1")["ok"])
    listed = [os.path.basename(f["path"]) for f in msg("list")["data"]]
    check("it lists files", listed == [n for n in listed if there(n)] and "alpha.txt" in listed, listed)
    listener = subprocess.Popen([os.environ["BREADBIN"], "msg", '{"request":"subscribe"}'], stdout=subprocess.PIPE, text=True)
    pause(0.5)
    HEARD.clear()
    check("it copies", msg("copy", **{"from": [TOP + "/alpha.txt"], "into": TOP + "/made"})["ok"])
    until("the copy is there", lambda: there("made/alpha.txt"), 3)
    pause(0.5)
    wanted = {"paths": [TOP + "/alpha.txt"], "into": TOP + "/made", "problems": 0}
    told = [h for h in HEARD if h["kind"] == "bread.bin.copied"]
    check("breadd is told", told == [{"source": "bin", "kind": "bread.bin.copied", "data": wanted}], HEARD)
    heard = json.loads(listener.stdout.readline())
    check("and so is who listens", heard == {"event": "bread.bin.copied", "data": wanted}, heard)
    listener.kill()
    msg("copy", **{"from": [TOP + "/alpha.txt"], "into": TOP + "/made"})
    until("a script sees a question", lambda: (state()["question"] or {}).get("answers") == ["both", "replace", "skip", ""], 3)
    check("cannot do other things meanwhile", not msg("do", action="undo")["ok"])
    check("or give another answer", not msg("answer", answer="burn")["ok"])
    check("and can answer it", msg("answer", answer="both")["ok"])
    until("as asked", lambda: there("made/alpha (2).txt"), 3)
    for bad, why in (({"request": "burn"}, "burn"), ({"request": "go", "path": "nowhere"}, "whole path"), ({"request": "go", "path": "/nowhere"}, "no such folder"), ({"request": "trash", "paths": "x"}, "list"), ({"request": "select", "paths": ["/x"]}, "shown")):
        said = msg(**bad)
        check(f"a mistake is explained: {why}", not said["ok"] and why in said["error"], said)
    pause(0.4)

    # Tabs
    msg("select", paths=[TOP + "/inner"])
    keys.tap("t", CTRL)
    pause(0.7)
    now = state()
    check("Ctrl+T opens the folder in a tab", now["tabs"] == 2 and now["at"] == {"path": TOP + "/inner"}, now)
    shot("tabs")
    keys.click(300, 71)
    pause(0.6)
    check("a click goes to the other", at() == TOP, at())
    msg("go", path=TOP + "/other", tab=True)
    pause(0.6)
    check("a script opens tabs too", state()["tabs"] == 3 and at() == TOP + "/other", state())
    keys.tap("w", CTRL)
    pause(0.4)
    keys.tap("w", CTRL)
    pause(0.6)
    check("Ctrl+W closes them", state()["tabs"] == 1 and app.poll() is None, state())

    # Undo history
    import shutil
    for name in ("one", "two", "three"):
        write("past/" + name, name)
    msg("go", path=TOP + "/past")
    pause(0.6)
    msg("rename", path=TOP + "/past/one", name="uno")
    msg("rename", path=TOP + "/past/two", name="dos")
    msg("rename", path=TOP + "/past/dos", name="deux")
    msg("trash", paths=[TOP + "/past/three"])
    until("four things are done", lambda: names("past") == ["deux", "uno"], 3)
    pause(0.5)
    past = lambda: msg("history")["data"][:4]
    check("each is remembered", [p["title"] for p in past()] == ["Moved three to the trash", "Renamed dos to deux", "Renamed two to dos", "Renamed one to uno"], past())
    check("one that a later one needs says so", [p["why_not"] for p in past()] == [None, None, "Something later needs it: Renamed dos to deux", None], past())
    keys.tap("z", CTRL, SHIFT)
    pause(0.8)
    shot("history")
    msg("undo", id=past()[2]["id"])
    pause(0.5)
    check("and stays", names("past") == ["deux", "uno"], names("past"))
    for _ in range(3):
        keys.tap("down")
    keys.tap("\n")
    until("an older one is undone by itself", lambda: names("past") == ["deux", "one"], 3)
    pause(0.6)
    write("past/two", "in the way")
    write("past/dos", "in the way")
    check("what is in the way is said", past()[1]["why_not"] == "Something else has the old name now", past())
    os.remove(TOP + "/past/dos")
    keys.tap("esc")
    pause(0.5)
    keys.tap("z", CTRL)
    until("Ctrl+Z still takes back the last", lambda: names("past") == ["deux", "one", "three", "two"], 3)
    pause(0.6)
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/past")
    pause(0.6)

    # Related files, with a stand-in for breadsearch
    for name in ("bread.txt", "dough.txt", "deep/oven.txt", "tax.txt"):
        write("like/" + name, "about " + name)
    msg("go", path=TOP + "/like")
    pause(0.6)
    entries = lambda: [e["entry"] for e in state()["menu"] or []]
    menu_before = open(CONFIG).read()
    with open(CONFIG, "w") as f:
        f.write('[menu]\nentries = ["open", "related"]\n')
    pause(1)

    def file_menu():
        msg("select", paths=[TOP + "/like/bread.txt"])
        keys.move(400, 130)
        keys.button(RIGHT, 1)
        keys.button(RIGHT, 0)
        pause(0.5)
        found = entries()
        keys.tap("esc")
        pause(0.4)
        return found

    offered = file_menu()
    check("without breadsearch it is not offered", "open" in offered and "related" not in offered, offered)
    questions, answers = [], []

    def breadsearch():
        with socket.socket(socket.AF_UNIX) as s:
            s.bind(os.environ["XDG_RUNTIME_DIR"] + "/breadmill.sock")
            s.listen(20)
            while True:
                client = s.accept()[0]
                line = client.makefile().readline()
                if line:
                    questions.append(json.loads(line))
                    client.sendall(answers[0].encode())
                client.close()

    hit = lambda name, score: {"title": name, "path": f"{TOP}/like/{name}", "snippet": "", "score": score}
    answers.append(json.dumps({"type": "hits", "hits": [hit("bread.txt", 0.98), hit("deep/oven.txt", 0.8), hit("dough.txt", 0.7), hit("deep/oven.txt", 0.69), hit("gone.txt", 0.68), hit("tax.txt", 0.41)]}) + "\n")
    threading.Thread(target=breadsearch, daemon=True).start()
    until("breadsearch is there", lambda: os.path.exists(os.environ["XDG_RUNTIME_DIR"] + "/breadmill.sock"), 3)
    offered = file_menu()
    check("with it the menu has related files", "related" in offered, offered)
    with open(CONFIG, "w") as f:
        f.write(menu_before)
    pause(1)
    msg("select", paths=[TOP + "/like/bread.txt"])
    msg("do", action="related")
    files = lambda: [os.path.relpath(f["path"], TOP + "/like") for f in msg("list")["data"]]
    until("they are listed, best first, each once", lambda: files() == ["deep/oven.txt", "dough.txt"], 4)
    check("it asked with the text of the file", questions and questions[-1]["query"] == "about bread.txt", questions[-1:])
    shot("related")
    keys.click(116, 36)
    until("and up goes back to the file", lambda: at() == TOP + "/like" and state()["selected"] == [TOP + "/like/bread.txt"], 3)
    answers[0] = json.dumps({"type": "error", "message": "model loading, retry shortly"}) + "\n"
    msg("related", path=TOP + "/like/bread.txt")
    until("what is wrong is said", lambda: "model loading" in state()["status"], 4)
    answers[0] = ""
    msg("do", action="refresh")
    until("also when an old one says nothing", lambda: "too old" in state()["status"], 4)
    msg("go", path=TOP)
    os.remove(os.environ["XDG_RUNTIME_DIR"] + "/breadmill.sock")
    shutil.rmtree(TOP + "/like")
    pause(0.6)

    # The shelf
    for name in ("one/a.txt", "one/b.txt", "two/c.txt", "two/a.txt", "to/there.txt"):
        write("shelf/" + name, name)
    msg("go", path=TOP + "/shelf/one")
    pause(0.6)
    shelf = lambda: [os.path.relpath(s["path"], TOP + "/shelf") + (" gone" if s["gone"] else "") for s in state()["shelf"]]
    check("the shelf is empty at first", shelf() == [], shelf())
    msg("select", paths=[TOP + "/shelf/one/a.txt"])
    keys.tap("s", CTRL, SHIFT)
    until("Ctrl+Shift+S puts a file on it", lambda: shelf() == ["one/a.txt"], 3)
    pause(0.6)
    # b.txt is the second row, and the shelf is above the line at the bottom.
    keys.move(400, 130)
    keys.button(LEFT, 1)
    keys.glide((400, 130), (700, 1147), 30)
    pause(0.4)
    keys.button(LEFT, 0)
    until("one can be dropped on it", lambda: shelf() == ["one/a.txt", "one/b.txt"], 3)
    check("and stays where it is", names("shelf/one") == ["a.txt", "b.txt"] and state()["menu"] is None, state()["menu"])
    msg("shelve", paths=[TOP + "/shelf/two/c.txt"])
    msg("rename", path=TOP + "/shelf/one/b.txt", name="bee.txt")
    until("a new name is followed", lambda: shelf() == ["one/a.txt", "one/bee.txt", "two/c.txt"], 3)
    os.remove(TOP + "/shelf/one/bee.txt")
    until("what has gone says so", lambda: shelf() == ["one/a.txt", "one/bee.txt gone", "two/c.txt"], 3)
    msg("go", path=TOP + "/shelf/to")
    pause(0.7)
    shot("shelf")
    msg("shelf", do="copy")
    until("the rest is copied here", lambda: names("shelf/to") == ["a.txt", "c.txt", "there.txt"], 3)
    check("and stays on the shelf", len(shelf()) == 3 and there("shelf/one/a.txt"), shelf())
    pause(0.6)
    keys.tap("z", CTRL)
    until("undone", lambda: names("shelf/to") == ["there.txt"], 3)
    pause(0.6)
    msg("shelf", do="compress")
    until("compressing asks for a name", lambda: state()["question"], 3)
    msg("answer", answer="ok", text="all.zip")
    until("and takes them from both folders", lambda: there("shelf/to/all.zip"), 5)
    inside = subprocess.check_output(["bsdtar", "-tf", TOP + "/shelf/to/all.zip"], text=True).split()
    check("by their names only", sorted(i.removeprefix("./") for i in inside) == ["a.txt", "c.txt"], inside)
    pause(0.6)
    msg("shelf", do="move")
    until("moving takes them off the shelf", lambda: names("shelf/to") == ["a.txt", "all.zip", "c.txt", "there.txt"] and shelf() == ["one/bee.txt gone"], 3)
    pause(0.6)
    msg("shelf", do="clear")
    pause(0.3)
    check("and it can be cleared", shelf() == [], shelf())
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/shelf")
    pause(0.6)

    # Git
    repo = TOP + "/repo"
    git_env = {**os.environ, **{f"GIT_{who}_{what}": "test@example.org" for who in ("AUTHOR", "COMMITTER") for what in ("NAME", "EMAIL")}}

    def git(*args):
        subprocess.run(["git", "-C", repo, *args], env=git_env, check=True, capture_output=True)

    write("repo/same.txt", "same")
    write("repo/other.txt", "other")
    write("repo/sub/in.txt", "in")
    write("repo/.gitignore", "*.log\n")
    git("init", "-q", "-b", "main")
    git("add", ".")
    git("commit", "-qm", "first")
    write("repo/other.txt", "different")
    write("repo/new.txt", "new")
    write("repo/x.log", "x")
    check("elsewhere git says nothing", state()["git"] is None, state()["git"])
    msg("go", path=repo)
    said = lambda: (state()["git"] or {}).get("files")
    until("files in a repository are marked", lambda: said() == {"other.txt": "changed", "new.txt": "new", "x.log": "ignored"}, 5)
    check("and the branch is known", state()["git"]["branch"] == "main", state()["git"])
    pause(0.4)
    shot("git")
    git("add", "other.txt")
    until("adding one is noticed", lambda: said()["other.txt"] == "staged", 5)
    git("commit", "-qm", "second")
    until("and so is a commit", lambda: said() == {"new.txt": "new", "x.log": "ignored"}, 5)
    pause(0.8)
    spent = lambda: sum(int(n) for n in open(f"/proc/{app.pid}/stat").read().rsplit(")", 1)[1].split()[11:13])
    before = spent()
    pause(2)
    check("looking at it does not go in circles", spent() - before <= 1, spent() - before)
    before = open(CONFIG).read()
    with open(CONFIG, "w") as f:
        f.write("git = false\n" + before)
    until("it can be turned off", lambda: state()["git"] is None, 4)
    with open(CONFIG, "w") as f:
        f.write(before)
    until("and on", lambda: state()["git"], 4)
    msg("go", path=TOP)
    shutil.rmtree(repo)
    pause(0.6)

    # Only some files
    os.makedirs(TOP + "/some/folder")
    for name in ("a.txt", "b.png", "c.zip"):
        write("some/" + name, name)
    write("some/old.png", "old")
    os.utime(TOP + "/some/old.png", (1, 1))
    msg("go", path=TOP + "/some")
    pause(0.6)
    listed = lambda: [os.path.basename(f["path"]) for f in msg("list")["data"]]
    keys.tap("f", CTRL, SHIFT)
    pause(0.5)
    check("Ctrl+Shift+F shows the bar, and all files still", state()["filter"] == {"kind": None, "size": None, "changed": None} and len(listed()) == 5, state()["filter"])
    keys.click(240, 70)
    until("a click offers kinds", lambda: [e["text"] for e in state()["menu"] or []][:3] == ["Any", "Folders", "Pictures"], 3)
    msg("choose", entry="filter_kind:1")
    until("only pictures are left", lambda: listed() == ["b.png", "old.png"], 3)
    msg("filter", kind="pictures", changed="week")
    until("and only new ones", lambda: listed() == ["b.png"], 3)
    pause(0.5)
    shot("filter")
    check("a mistake in one is said", not msg("filter", kind="nonsense")["ok"] and listed() == ["b.png"])
    msg("do", action="refresh")
    write("some/new.png", "new")
    until("new files that fit show up", lambda: listed() == ["b.png", "new.png"], 3)
    msg("do", action="filter")
    until("without it all are back", lambda: len(listed()) == 6 and state()["filter"] is None, 3)
    msg("filter", kind="pictures", changed="week")
    pause(0.3)
    said = open(CONFIG).read()
    keys.click(1826, 70)
    until("Keep asks for a name", lambda: (state()["question"] or {}).get("title") == "Keep this filter", 3)
    pause(0.3)
    keys.tap("a", CTRL)
    for c in "mine":
        keys.tap(c)
    keys.tap("\n")
    until("and puts it in the sidebar", lambda: "filter:mine" in state()["sidebar"] and 'name = "mine"' in open(CONFIG).read(), 3)
    pause(0.3)
    shot("filter-kept")
    with open(CONFIG, "w") as f:
        f.write(said + '\n[[filter]]\nname = "New pics"\nfolder = "~/files/some"\nkind = "pictures"\nchanged = "week"\n[sidebar]\nitems = ["home", "filter:New pics", "disks", "trash"]\n')
    pause(1)
    msg("go", path=TOP)
    pause(0.6)
    check("it does not last elsewhere", state()["filter"] is None, state()["filter"])
    keys.click(100, 111)
    until("one in the sidebar goes to its folder and filters", lambda: at() == TOP + "/some" and listed() == ["b.png", "new.png"], 3)
    keys.move(100, 111)
    keys.button(RIGHT, 1)
    keys.button(RIGHT, 0)
    pause(0.5)
    msg("choose", entry="place_off:filter:New pics")
    pause(0.5)
    check("removing it forgets it", "[[filter]]" not in open(CONFIG).read() and state()["sidebar"] == ["home", "disks", "trash"], open(CONFIG).read())
    with open(CONFIG, "w") as f:
        f.write(said)
    pause(1)
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/some")
    pause(0.6)

    # What takes up space
    os.makedirs(TOP + "/room/large/inside")
    os.makedirs(TOP + "/room/small")
    for name, size in (("large/inside/a", 3 << 20), ("large/b", 1 << 20), ("small/c", 1 << 20), ("alone", 2 << 20)):
        with open(f"{TOP}/room/{name}", "wb") as f:
            f.write(b"x" * size)
    msg("go", path=TOP + "/room")
    pause(0.6)
    sizes = lambda: state()["sizes"]
    parts = lambda: [p["name"] for p in sizes()["parts"]]
    keys.tap("u", CTRL)
    until("Ctrl+U counts, largest first", lambda: sizes() and not sizes()["counting"] and parts() == ["large", "alone", "small"], 5)
    check("with all that is in it", 4 << 20 <= sizes()["parts"][0]["bytes"] < 5 << 20 and sizes()["parts"][0]["files"] == 2, sizes())
    pause(0.4)
    shot("sizes")
    keys.tap("\n")
    until("Enter looks into one", lambda: parts() == ["inside", "b"] and not sizes()["counting"], 3)
    keys.tap("down")
    keys.tap("back")
    pause(0.3)
    check("Backspace goes back out, to where it was", parts() == ["large", "alone", "small"] and sizes()["at"] == 0, sizes())
    keys.tap("back")
    pause(0.2)
    check("but not further than where it started", sizes()["path"] == TOP + "/room", sizes())
    keys.tap("down")
    keys.tap(" ")
    until("Space shows it among the files", lambda: sizes() is None and state()["selected"] == [TOP + "/room/alone"], 3)
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/room")
    pause(0.6)

    # Finding anything
    write("find/one.txt", "one")
    os.makedirs(TOP + "/find/nested")
    msg("go", path=TOP + "/find")
    pause(0.7)
    found = lambda: [f[0] for f in state()["palette"]["found"]]
    keys.tap("p", CTRL)
    until("Ctrl+P lists what can be done", lambda: state()["palette"] and ["New folder", "Ctrl+Shift+N"] in state()["palette"]["found"], 3)
    check("and not what cannot", "Rename" not in found() and "nested" not in found(), found())
    pause(0.4)
    shot("palette")
    for c in "new f":
        keys.tap(c)
    pause(0.3)
    check("words narrow it", found() == ["New folder", "New file"] or found() == ["New file", "New folder"], found())
    keys.tap("esc")
    pause(0.4)
    check("Escape closes it", state()["palette"] is None and at() == TOP + "/find", state())
    msg("select", paths=[TOP + "/find/one.txt"])
    keys.tap("p", CTRL)
    pause(0.4)
    for c in "rename":
        keys.tap(c)
    pause(0.3)
    check("with a file selected there is more", found()[0] == "Rename", found())
    keys.tap("\n")
    until("Enter does it", lambda: state()["question"] and state()["palette"] is None, 3)
    pause(0.3)
    for c in "uno":
        keys.tap(c)
    keys.tap("\n")
    until("and what comes next has the keys", lambda: there("find/uno.txt"), 3)
    pause(0.6)
    keys.tap("p", CTRL)
    pause(0.4)
    for c in "nest":
        keys.tap(c)
    pause(0.3)
    keys.tap("\n")
    until("a folder can be gone to", lambda: at() == TOP + "/find/nested", 3)
    pause(0.5)
    keys.tap("p", CTRL)
    pause(0.4)
    for c in "zzz":
        keys.tap(c)
    keys.tap("\n")
    pause(0.3)
    check("nothing found does nothing", found() == [] and at() == TOP + "/find/nested", state())
    keys.tap("esc")
    pause(0.4)
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/find")
    pause(0.6)

    # The sidebar: Home, Stick and Trash, each 36 high
    os.makedirs(TOP + "/pins/left")
    os.makedirs(TOP + "/pins/right")
    write("pins/some.txt", "some")
    msg("go", path=TOP + "/pins")
    pause(0.7)
    side = lambda: state()["sidebar"]
    usual = ["home", "documents", "downloads", "pictures", "disks", "trash"]
    left, right = "~/files/pins/left", "~/files/pins/right"

    def drag_to(start, end, name=None):
        keys.move(*start)
        keys.button(LEFT, 1)
        keys.glide(start, end, 25)
        pause(0.4)
        if name:
            shot(name)
        keys.button(LEFT, 0)
        pause(0.7)

    check("the sidebar is as usual", side() == usual, side())
    drag_to((400, 96), (100, 93), "pin")
    check("a folder dropped between places is added there", side() == usual[:4] + [left] + usual[4:], side())
    check("and nothing was moved", names("pins") == ["left", "right", "some.txt"] and state()["menu"] is None, state()["menu"])
    drag_to((100, 111), (100, 62), "pin-move")
    check("a place can be moved", side() == [left] + usual, side())
    check("without going there", at() == TOP + "/pins", at())
    keys.click(100, 75)
    pause(0.6)
    check("a click still goes there", at() == TOP + "/pins/left", at())
    msg("go", path=TOP + "/pins")
    pause(0.6)
    drag_to((400, 164), (100, 75))
    check("a file dropped on a place still asks", [e["entry"] for e in state()["menu"] or []] == ["drop:move", "drop:copy", "drop:"], state()["menu"])
    keys.tap("esc")
    pause(0.3)
    drag_to((400, 164), (100, 93))
    check("and one between places is not added", side() == [left] + usual, side())
    keys.tap("esc")
    pause(0.3)
    keys.move(100, 75)
    keys.button(RIGHT, 1)
    keys.button(RIGHT, 0)
    pause(0.5)
    shot("pin-menu")
    msg("choose", entry="place_off:" + left)
    pause(0.5)
    check("a right click removes it", side() == usual and there("pins/left"), side())
    msg("select", paths=[TOP + "/pins/right"])
    msg("do", action="pin")
    pause(0.4)
    check("the menu adds one after the other folders", side() == usual[:4] + [right] + usual[4:], side())
    msg("do", action="pin")
    pause(0.4)
    check("and removes it", side() == usual, side())
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/pins")
    pause(0.6)

    # New files, copies, doing again, permissions and the trash
    os.makedirs(HOME + "/Templates")
    with open(HOME + "/Templates/letter.txt", "w") as f:
        f.write("Dear")
    write("daily/one.txt", "one")
    write("daily/two.sh", "two")
    os.chmod(TOP + "/daily/one.txt", 0o644)
    os.chmod(TOP + "/daily/two.sh", 0o755)
    msg("go", path=TOP + "/daily")
    pause(0.6)
    mode = lambda name: os.stat(f"{TOP}/daily/{name}").st_mode & 0o777
    msg("do", action="new_file")
    until("templates are offered", lambda: [e["text"] for e in state()["menu"] or []] == ["Empty file", "letter.txt"], 3)
    msg("choose", entry="template:0")
    pause(0.5)
    msg("answer", answer="ok", text="mum.txt")
    until("a new file is like the template", lambda: there("daily/mum.txt") and read("daily/mum.txt") == "Dear", 3)
    msg("do", action="new_file")
    pause(0.3)
    msg("choose", entry="template:")
    pause(0.5)
    msg("answer", answer="ok", text="one.txt")
    pause(0.4)
    check("one that is there is not written over", read("daily/one.txt") == "one" and "already" in state()["status"], state()["status"])
    msg("select", paths=[TOP + "/daily/one.txt"])
    keys.tap("d", CTRL, SHIFT)
    until("a copy is made beside it", lambda: there("daily/one (2).txt") and read("daily/one (2).txt") == "one", 3)
    pause(0.6)
    keys.tap("z", CTRL)
    until("undone", lambda: not there("daily/one (2).txt"), 3)
    pause(0.6)
    keys.tap("y", CTRL)
    until("and done again", lambda: there("daily/one (2).txt"), 3)
    pause(0.6)
    check("which can be undone again", state()["redo"] == 0 and msg("history")["data"][0]["title"] == "Copied one.txt to daily", msg("history")["data"][:2])
    both = [TOP + "/daily/one.txt", TOP + "/daily/two.sh"]
    msg("select", paths=both)
    msg("do", action="properties")
    until("many have properties too", lambda: state()["rights"] == [True, True, None, True, False, None, True, False, None], 3)
    pause(0.5)
    shot("rights")
    keys.tap("esc")
    pause(0.4)
    msg("allow", paths=both, mode="600")
    until("a script changes permissions", lambda: (mode("one.txt"), mode("two.sh")) == (0o600, 0o600), 3)
    pause(0.6)
    keys.tap("z", CTRL)
    until("which can be undone too", lambda: (mode("one.txt"), mode("two.sh")) == (0o644, 0o755), 3)
    pause(0.6)
    msg("trash", paths=[TOP + "/daily/mum.txt"])
    until("something is in the trash", lambda: not there("daily/mum.txt"), 3)
    pause(0.4)
    bin_files = HOME + "/.local/share/Trash/files"
    msg("do", action="empty_trash")
    until("emptying it asks", lambda: (state()["question"] or {}).get("answers") == ["", "ok"], 3)
    check("and does nothing yet", len(os.listdir(bin_files)) > 0)
    shot("empty-trash")
    msg("answer", answer="ok")
    until("then it is empty", lambda: os.listdir(bin_files) == [], 3)
    pause(0.6)
    check("and history knows", msg("history")["data"][0]["why_not"] == "It is not there any more", msg("history")["data"][0])
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/daily")
    pause(0.6)

    # Two sides
    for name in ("a/one.txt", "a/two.txt", "b/three.txt", "b/deep/x.txt"):
        write("sides/" + name, name)
    msg("go", path=TOP + "/sides/a")
    pause(0.7)
    split = lambda: state()["split"]
    keys.tap("tab")
    check("with one side Tab does nothing", split() is None and at() == TOP + "/sides/a", state())
    keys.tap("f3")
    until("F3 shows the folder twice", lambda: split() and split()["other"] == {"path": TOP + "/sides/a"} and split()["items"] == 2 and not split()["right"], 3)
    pause(0.5)
    keys.tap("tab")
    pause(0.3)
    check("Tab goes to the other side", split()["right"], split())
    msg("go", path=TOP + "/sides/b")
    until("which goes elsewhere by itself", lambda: at() == TOP + "/sides/b" and state()["items"] == 2 and split()["other"] == {"path": TOP + "/sides/a"}, 3)
    pause(0.5)
    shot("sides")
    msg("select", paths=[TOP + "/sides/b/three.txt"])
    keys.tap("c", CTRL, SHIFT)
    until("a file is copied across", lambda: there("sides/a/three.txt") and there("sides/b/three.txt"), 3)
    until("and shows there", lambda: split()["items"] == 3, 3)
    keys.click(400, 700)
    pause(0.4)
    check("a click goes to the left side", not split()["right"] and at() == TOP + "/sides/a", state())
    check("the right one keeps its selection", split()["selected"] == [TOP + "/sides/b/three.txt"], split())
    msg("select", paths=[TOP + "/sides/a/one.txt"])
    keys.tap("x", CTRL, SHIFT)
    until("and moved", lambda: there("sides/b/one.txt") and not there("sides/a/one.txt"), 3)
    pause(0.6)
    keys.tap("z", CTRL)
    until("which can be undone", lambda: there("sides/a/one.txt") and not there("sides/b/one.txt"), 3)
    pause(0.6)
    write("sides/b/new.txt", "new")
    until("the side that is not used sees changes too", lambda: split()["items"] == 3, 3)
    # one, three, two on the left; deep, new, three on the right
    keys.move(400, 135)
    keys.button(LEFT, 1)
    keys.glide((400, 135), (1400, 700), 30)
    pause(0.5)
    shot("sides-drag")
    keys.button(LEFT, 0)
    until("a drop on the other side asks", lambda: state()["menu"], 3)
    msg("choose", entry="drop:move")
    until("and moves there", lambda: there("sides/b/one.txt") and not there("sides/a/one.txt"), 3)
    pause(0.8)
    keys.move(400, 169)
    keys.button(LEFT, 1)
    keys.glide((400, 169), (1400, 135), 30)
    pause(0.5)
    keys.button(LEFT, 0)
    until("also on a folder there", lambda: state()["menu"], 3)
    msg("choose", entry="drop:copy")
    until("into which it goes", lambda: there("sides/b/deep/two.txt"), 3)
    pause(0.8)
    keys.click(1400, 700)
    pause(0.4)
    keys.tap("f3")
    pause(0.8)
    check("F3 leaves the side that was used", split() is None and at() == TOP + "/sides/b", state())
    write("sides/b/later.txt", "later")
    until("which still sees changes", lambda: state()["items"] == 5, 3)
    keys.click(400, 135)
    pause(0.4)
    check("and the mouse still works", len(state()["selected"]) == 1, state())
    shot("sides-one")
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/sides")
    pause(0.6)

    # Many names
    for name in ("one.txt", "two.txt", "three.txt", "taken.md"):
        write("many/" + name, name)
    msg("go", path=TOP + "/many")
    pause(0.7)
    naming = lambda: state()["naming"]
    three = [f"{TOP}/many/{n}.txt" for n in ("one", "three", "two")]
    msg("select", paths=three)
    keys.tap("f2")
    until("F2 with many shows their names", lambda: naming() and len(naming()["names"]) == 3 and not naming()["ready"], 3)
    pause(0.4)
    keys.tap("o")
    keys.tap("tab")
    keys.tap("a")
    until("names are seen before they are given", lambda: naming()["names"] == [["one.txt", "ane.txt", True], ["three.txt", "three.txt", True], ["two.txt", "twa.txt", True]] and naming()["ready"], 3)
    check("and not given yet", names("many") == ["one.txt", "taken.md", "three.txt", "two.txt"], names("many"))
    shot("naming")
    keys.tap("tab")
    keys.tap("a", CTRL)
    keys.tap("x")
    until("clashes are said", lambda: not naming()["ready"] and not any(n[2] for n in naming()["names"]), 3)
    shot("naming-wrong")
    keys.tap("\n")
    pause(0.4)
    check("and stop it", naming() is not None and "x.txt" not in names("many"), names("many"))
    keys.tap("esc")
    pause(0.4)
    check("Escape changes nothing", naming() is None and names("many") == ["one.txt", "taken.md", "three.txt", "two.txt"], names("many"))
    HEARD.clear()
    said = msg("rename_all", paths=three, pattern="{nn} {name}", first=9)
    until("a script can do it too", lambda: names("many") == ["09 one.txt", "10 three.txt", "11 two.txt", "taken.md"], 3)
    pause(0.6)
    check("and breadd hears of it", [h["kind"] for h in HEARD] == ["bread.bin.renamed"], HEARD)
    keys.tap("z", CTRL)
    until("one undo takes all of it back", lambda: names("many") == ["one.txt", "taken.md", "three.txt", "two.txt"], 3)
    pause(0.6)
    msg("select", paths=three)
    keys.tap("f2")
    until("again", lambda: naming() and len(naming()["names"]) == 3, 3)
    pause(0.4)
    keys.tap("o")
    pause(0.3)
    keys.tap("\n")
    until("Enter gives them", lambda: names("many") == ["ne.txt", "taken.md", "three.txt", "tw.txt"], 3)
    pause(0.6)
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/many")
    pause(0.6)

    # A quick look
    from PIL import Image

    os.makedirs(TOP + "/looks/a folder")
    Image.new("RGB", (900, 500), (255, 0, 200)).save(TOP + "/looks/b.png")
    write("looks/c d.txt", "first\n" + "line\n" * 3000)
    write("looks/e.bin", "a\0b")
    write("looks/f.png", "no picture")
    os.mkfifo(TOP + "/looks/g pipe")
    msg("go", path=TOP + "/looks")
    pause(0.8)
    look = lambda: state()["look"]
    seen = lambda: (os.path.basename(look()["path"]), look()["kind"], look()["note"])
    keys.tap("end")
    pause(0.3)
    check("End goes to the last file, also at first", state()["selected"] == [TOP + "/looks/g pipe"], state())
    msg("go", path=TOP)
    pause(0.5)
    msg("go", path=TOP + "/looks")
    pause(0.8)
    keys.tap("home")
    pause(0.3)
    check("and Home to the first", state()["selected"] == [TOP + "/looks/a folder"], state())
    keys.tap(" ")
    until("Space looks at a folder", lambda: look() and seen() == ("a folder", "icon", "0 items"), 3)
    keys.tap("down")
    until("the arrows go on to a picture", lambda: seen()[:2] == ("b.png", "picture"), 3)
    pause(0.5)
    shot("look-picture")
    check("which is shown", any(p == (255, 0, 200) for row in smoke.pixels(900, 550, 100, 100) for p in row))
    keys.tap("right")
    until("and to a text", lambda: seen() == ("c d.txt", "text", "Only the start is shown"), 3)
    pause(0.5)
    shot("look-text")
    for name in ("e.bin", "f.png", "g pipe"):
        keys.tap("down")
        until(f"{name} is not read", lambda: seen() == (name, "icon", "There is no preview of this"), 3)
    keys.tap("esc")
    pause(0.4)
    check("Escape closes it, and leaves the rest", look() is None and at() == TOP + "/looks" and len(state()["selected"]) == 1, state())
    pause(0.8)
    for c in "c d":
        keys.tap(c)
    pause(0.3)
    check("a typed name can have a space", look() is None and state()["selected"] == [TOP + "/looks/c d.txt"], state())
    pause(0.8)
    keys.tap(" ")
    pause(0.5)
    write("looks/c d.txt", "short")
    os.utime(TOP + "/looks/c d.txt", (1, 1))
    until("a file that changes is read again", lambda: seen() == ("c d.txt", "text", ""), 3)
    os.remove(TOP + "/looks/c d.txt")
    until("one that goes closes it", lambda: look() is None, 3)
    msg("go", path=TOP)
    shutil.rmtree(TOP + "/looks")
    pause(0.6)

    # Writing a path
    os.makedirs(TOP + "/inside/deep")
    os.makedirs(TOP + "/.hid")
    msg("go", path=TOP)
    pause(0.6)
    typing = lambda: state()["typing"]

    def write_path(text):
        keys.tap("l", CTRL)
        pause(0.4)
        for c in text:
            keys.tap(c)
        pause(0.4)

    write_path("in")
    check("folders that fit are listed", typing() == {"text": "in", "folders": ["inner", "inside"], "chosen": None}, typing())
    shot("path")
    keys.tap("tab")
    pause(0.3)
    check("Tab chooses if there is nothing to complete", typing()["chosen"] == 0 and typing()["text"] == "in", typing())
    keys.tap("down")
    pause(0.3)
    check("the arrows choose", typing()["chosen"] == 1, typing())
    keys.tap("tab")
    pause(0.4)
    check("Tab goes on into it", typing() == {"text": "inside/", "folders": ["deep"], "chosen": None}, typing())
    keys.tap("d")
    pause(0.3)
    check("and more can be written after it", typing()["text"] == "inside/d", typing())
    keys.tap("tab")
    keys.tap("\n")
    pause(0.6)
    check("Enter goes there", at() == TOP + "/inside/deep" and typing() is None, state())
    msg("go", path=TOP)
    pause(0.6)
    write_path("ins")
    # Before anything can have been looked up.
    keys.tap("i")
    keys.tap("tab")
    pause(0.4)
    check("Tab waits for what is looked up", typing()["text"] == "inside/", typing())
    keys.tap("esc")
    pause(0.3)
    check("Escape closes the list first", typing() is not None and typing()["folders"] == [], typing())
    keys.tap("esc")
    pause(0.3)
    check("and then the field", typing() is None and at() == TOP, state())
    write_path(".")
    check("a dot shows hidden ones", typing()["folders"] == [".hid"], typing())
    keys.tap("esc")
    keys.tap("esc")
    pause(0.3)
    write_path("in")
    keys.click(500, 50 + 32 + 16)
    pause(0.4)
    check("a click goes on into one", typing() is not None and typing()["text"] == "inside/", typing())
    keys.tap("down")
    keys.tap("\n")
    pause(0.6)
    check("and the keys still work", at() == TOP + "/inside/deep", state())
    msg("go", path=TOP)
    os.removedirs(TOP + "/inside/deep")
    os.rmdir(TOP + "/.hid")
    pause(0.6)

    # Searching below
    msg("go", path=TOP)
    pause(0.5)
    keys.tap("f", CTRL)
    pause(0.4)
    for c in "deep":
        keys.tap(c)
    pause(0.3)
    keys.tap("\n")
    until("Enter searches below", lambda: [os.path.basename(f["path"]) for f in msg("list")["data"]] == ["deep.txt"], 4)
    pause(0.4)
    shot("found")
    keys.tap("down")
    pause(0.3)
    check("what is found can be chosen", state()["selected"] == [TOP + "/inner/deep.txt"], state()["selected"])
    keys.click(116, 36)
    pause(0.6)
    check("and up goes back to the folder", state()["at"] == {"path": TOP}, state()["at"])

    # An action for Lua
    HEARD.clear()
    msg("select", paths=[TOP + "/file2"])
    keys.move(400, 900)
    keys.tap("esc")
    msg("select", paths=[TOP + "/file2"])
    y = 107 + 34 * [os.path.basename(f["path"]) for f in msg("list")["data"]].index("file2")
    keys.move(400, y)
    keys.button(RIGHT, 1)
    keys.button(RIGHT, 0)
    pause(0.5)
    keys.click(430, y + 22 + 32)
    pause(0.6)
    mine = [h for h in HEARD if h["kind"] == "bread.bin.action.mine"]
    check("a menu entry can tell Lua", [h["data"] for h in mine] == [{"paths": [TOP + "/file2"]}], HEARD)


def disk_bus():
    """A system bus with a made-up USB disk, so that real ones stay out of this."""
    os.makedirs(STICK)
    with open(STICK + "/on stick.txt", "w") as f:
        f.write("x")
    conf = HOME + "/system.conf"
    with open(conf, "w") as f:
        f.write(f"""<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path={HOME}/system-bus</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>""")
    smoke.apps.append(subprocess.Popen(["dbus-daemon", "--nofork", f"--config-file={conf}"]))
    address = f"unix:path={HOME}/system-bus"
    until("the made-up system bus is there", lambda: os.path.exists(HOME + "/system-bus"), 3)
    fake = os.path.dirname(os.path.abspath(__file__)) + "/fake-udisks.py"
    smoke.apps.append(subprocess.Popen([sys.executable, fake, STICK, HOME + "/udisks.log"], env=os.environ | {"DBUS_SESSION_BUS_ADDRESS": address}))
    os.environ["DBUS_SYSTEM_BUS_ADDRESS"] = address
    time.sleep(0.6)


def rest(keys):
    """Disks, columns, settings for one folder, and the usual program."""
    pause = time.sleep
    state = lambda: msg("state")["data"]
    config = lambda: open(CONFIG).read()

    def right_click(x, y):
        keys.move(x, y)
        keys.button(RIGHT, 1)
        keys.button(RIGHT, 0)
        pause(0.5)

    # Disks
    msg("go", path=TOP)
    known = msg("disks").get("data")
    check("only the USB disk is offered", [(d["name"], d["at"]) for d in known] == [("Stick", None)], known)
    disk = known[0]["disk"]
    msg("mount", disk=disk)
    until("choosing it mounts it and goes there", lambda: state()["at"] == {"path": STICK}, 4)
    pause(0.4)
    shot("disk")
    open(STICK + "/busy", "w").close()
    msg("eject", disk=disk)
    until("a busy disk is not let go", lambda: "still uses" in state()["status"], 4)
    os.remove(STICK + "/busy")
    HEARD.clear()
    msg("eject", disk=disk)
    until("a free one is", lambda: "can be taken out" in state()["status"], 4)
    check("and it was left first", state()["at"] == {"path": HOME}, state()["at"])
    did = open(HOME + "/udisks.log").read().split("\n")
    check("it is unmounted, ejected and switched off", [d.split()[0] for d in did if d] == ["Mount", "Unmount", "Unmount", "Eject", "PowerOff"], did)
    pause(0.3)
    check("breadd hears of it", [h["data"] for h in HEARD if h["kind"] == "bread.bin.ejected"] == [{"name": "Stick"}], HEARD)

    # Columns
    with open(CONFIG, "w") as f:
        f.write("# mine\n")
    msg("go", path=TOP)
    pause(1)
    right_click(700, 65)
    shot("columns")
    keys.click(740, 65 + 22 + 32)
    pause(0.5)
    check("a right click on a title chooses columns", 'columns = ["name", "size", "modified", "kind"]' in config() and "# mine" in config(), config())
    keys.click(1800, 1100)
    pause(0.3)

    # One folder
    msg("do", action="only_here")
    pause(0.5)
    check("a folder can have settings of its own", '[folder."~/files"]' in config(), config())
    msg("do", action="view")
    pause(0.4)
    check("and changes go there", 'view = "grid"' in config().split("[folder")[1], config())
    msg("go", path=TOP + "/inner")
    pause(0.5)
    shot("other-folder")
    msg("go", path=TOP)
    pause(0.4)
    msg("do", action="only_here")
    pause(0.4)
    check("and be like the others again", "[folder" not in config() and "# mine" in config(), config())

    # The usual program for a kind of file
    programs = HOME + "/.local/share/applications"
    os.makedirs(programs, exist_ok=True)
    for name in ("one", "two"):
        with open(f"{programs}/{name}.desktop", "w") as f:
            f.write(f"[Desktop Entry]\nType=Application\nName={name}\nExec=sh -c 'echo {name} >> {HOME}/opened-with' %f\nMimeType=application/x-made-up;\n")
    os.makedirs(HOME + "/.local/share/mime", exist_ok=True)
    with open(programs + "/mimeinfo.cache", "w") as f:
        f.write("[MIME Cache]\ntext/plain=one.desktop;two.desktop;\n")
    with open(HOME + "/.config/mimeapps.list", "w") as f:
        f.write("[Default Applications]\ntext/plain=one.desktop\n")
    msg("select", paths=[TOP + "/alpha.txt"])
    msg("do", action="open_with")
    pause(0.4)
    shot("open-with")
    msg("choose", entry="usual:")
    msg("choose", entry="usual:1")
    until("a program can become the usual one", lambda: "text/plain=two.desktop" in open(HOME + "/.config/mimeapps.list").read(), 4)
    until("and it opens the file", lambda: os.path.exists(HOME + "/opened-with") and open(HOME + "/opened-with").read() == "two\n", 4)


def dragging(keys):
    """Files to a folder here, to another program, and from it."""
    pause = time.sleep
    with open(CONFIG, "w") as f:
        f.write("")
    pause(1)
    row = lambda name: 107 + 34 * (order().index(name))
    folders = lambda: [n for n in names() if os.path.isdir(f"{TOP}/{n}")]
    order = lambda: folders() + ["alpha.txt", "appears", "beta.png", "file2", "file10", "gamma.tar.gz"]

    def drag(start, end, name):
        keys.move(*start)
        keys.button(LEFT, 1)
        keys.glide(start, end, 30)
        pause(0.5)
        shot(name)
        keys.button(LEFT, 0)
        pause(0.8)

    drag((400, row("beta.png")), (400, row("inner")), "drag-inside")
    check("a drop on a folder asks", there("beta.png") and not there("inner/beta.png"))
    shot("drop-menu")
    keys.click(430, row("inner") + 22)
    until("and moves", lambda: there("inner/beta.png") and not there("beta.png"), 3)
    pause(0.6)
    keys.tap("z", CTRL)
    until("which can be undone", lambda: there("beta.png") and not there("inner/beta.png"), 3)
    pause(0.6)
    drag((400, row("beta.png")), (100, 118), "drag-disk")
    pause(0.5)
    check("a disk that is not open takes no files", there("beta.png") and "Open that disk" in msg("state")["data"]["status"], msg("state"))
    drag((400, row("beta.png")), (100, 152), "drag-trash")
    until("a drop on the trash puts it there", lambda: not there("beta.png"), 3)
    pause(0.6)
    keys.tap("z", CTRL)
    until("and back", lambda: there("beta.png"), 3)
    pause(0.6)

    # Another program, beside it.
    write("../outside/their own.txt", "theirs")
    log = HOME + "/drops"
    env = {**os.environ, "GDK_BACKEND": "wayland", "NO_AT_BRIDGE": "1"}
    before = len(windows())
    app = subprocess.Popen([os.environ["KNEAD_REPO"] + "/scripts/dragapp.py", HOME + "/outside/their own.txt", log], env=env, stderr=subprocess.DEVNULL)
    smoke.apps.append(app)
    until("another program opens", lambda: len(windows()) == before + 1, 10)
    pause(1.2)
    all_windows = windows()
    ours = min(all_windows.values(), key=lambda w: w["rect"]["x"])["rect"]
    theirs = max(all_windows.values(), key=lambda w: w["rect"]["x"])["rect"]
    middle = (round(theirs["x"] + theirs["w"] / 2), round(theirs["y"] + theirs["h"] / 2))
    drag((300, row("alpha.txt")), middle, "drag-out")
    until("a file can be dragged to another program", lambda: os.path.exists(log), 3)
    said = open(log).read().split() if os.path.exists(log) else None
    check("as the right one, once", said == ["file://" + TOP + "/alpha.txt"], said)
    check("and it stays here", there("alpha.txt"))
    empty = (round(ours["x"] + ours["w"] - 60), round(ours["y"] + ours["h"] - 200))
    drag(middle, empty, "drag-in")
    until("a file of another program is copied here", lambda: there("their own.txt"), 3)
    check("and stays there", os.path.exists(HOME + "/outside/their own.txt"))
    drag(middle, (300, row("other")), "drag-in-folder")
    until("or to the folder it is dropped on", lambda: there("other/their own.txt"), 3)
    app.kill()
    app.wait()
    smoke.apps.remove(app)
    until("it leaves", lambda: len(windows()) == before)
    pause(0.8)
    keys.click(700, 900)
    pause(0.3)
    check("the window still works", title() == "files" and smoke.focused() is not None)


def more(keys):
    """Pictures, archives, open with and properties."""
    pause = time.sleep
    from PIL import Image

    os.makedirs(TOP + "/pics")
    Image.new("RGB", (900, 500), (255, 0, 200)).save(TOP + "/pics/pink.png")
    write("pics/broken.png", "no picture")
    write("pics/words.txt", "words")
    pause(1)

    def typed(text):
        for c in text:
            keys.tap(c)

    def right_click(x, y):
        keys.move(x, y)
        keys.button(RIGHT, 1)
        keys.button(RIGHT, 0)
        pause(0.6)

    typed("pic")
    keys.tap("\n")
    pause(0.8)
    with open(CONFIG, "w") as f:
        f.write('view = "grid"\nicon_size = 128\n[menu]\nentries = ["open_with", "extract", "compress", "properties"]\n')
    pink = (255, 0, 200)
    has_pink = lambda: any(p == pink for row in smoke.pixels(220, 60, 700, 200) for p in row)
    until("pictures are shown small", has_pink, 5)
    shot("pictures")
    made = os.listdir(HOME + "/.cache/thumbnails/large")
    check("and shared with other programs", len(made) == 1 and made[0].endswith(".png"), made)

    typed("wor")
    keys.tap("a", CTRL)
    pause(0.3)
    right_click(310, 120)
    shot("menu-files")
    keys.click(340, 120 + 16 + 6 + 32)
    pause(0.6)
    shot("compress")
    typed("packed")
    keys.tap("\n")
    until("files are compressed", lambda: there("pics/packed.zip"), 5)
    pause(0.8)
    check("all of them", subprocess.check_output(["bsdtar", "-tf", TOP + "/pics/packed.zip"], text=True).count("\n") == 3)
    typed("pac")
    pause(0.5)
    right_click(490, 120)
    keys.click(520, 120 + 16 + 6 + 32)
    until("and extracted, in a folder of their own", lambda: there("pics/packed") and names("pics/packed") == ["broken.png", "pink.png", "words.txt"], 5)
    pause(0.8)
    typed("wor")
    keys.tap("esc")
    typed("wor")
    pause(0.4)
    shot("grid-files")
    keys.click(116, 36)
    pause(0.6)


def main():
    keys = smoke.Input()
    for name in ("alpha.txt", "beta.png", "gamma.tar.gz", "file10", "file2", ".secret"):
        write(name, name)
    write("inner/deep.txt", "deep")
    write("other/alpha.txt", "older")
    env = {**os.environ, "PATH": HOME + "/bin:" + os.environ["PATH"]}
    os.makedirs(HOME + "/bin")
    with open(HOME + "/bin/xdg-open", "w") as f:
        f.write(f'#!/bin/sh\necho "$1" >> {HOME}/opened\n')
    os.chmod(HOME + "/bin/xdg-open", 0o755)
    err = open("/tmp/opencode/breadbin.err", "w") if os.path.isdir("/tmp/opencode") else None
    threading.Thread(target=breadd, daemon=True).start()
    disk_bus()
    time.sleep(0.2)
    begun = time.monotonic()
    env["DBUS_SYSTEM_BUS_ADDRESS"] = os.environ["DBUS_SYSTEM_BUS_ADDRESS"]
    app = subprocess.Popen([os.environ["BREADBIN"], TOP], env=env, stderr=err)
    smoke.apps.append(app)
    until("the window opens", lambda: len(windows()) == 1, 15)
    print(f"      after {time.monotonic() - begun:.2f} s")
    time.sleep(1.5)
    shot("list")
    check("it is named after the folder", title() == "files", title())

    def typed(text):
        for c in text:
            keys.tap(c)

    def pause(seconds=0.6):
        time.sleep(seconds)

    def up():
        # Not Alt+Up: a Knead in a window takes Alt for itself.
        keys.click(116, 36)
        pause()

    # Sorted: inner, other, alpha.txt, beta.png, file2, file10, gamma.tar.gz
    typed("alp")
    pause()
    keys.tap("f2")
    pause()
    shot("rename")
    typed("new")
    keys.tap("\n")
    until("F2 renames, and keeps the ending", lambda: there("new.txt") and not there("alpha.txt"), 3)
    pause()
    keys.tap("z", CTRL)
    until("undo gives the old name back", lambda: there("alpha.txt") and not there("new.txt"), 3)
    pause()

    typed("alp")
    keys.tap("c", CTRL)
    pause()
    typed("oth")
    keys.tap("\n")
    pause(1)
    check("Enter opens a folder", title() == "other", title())
    keys.tap("v", CTRL)
    pause(1)
    shot("clash")
    check("a taken name asks first", read("other/alpha.txt") == "older" and names("other") == ["alpha.txt"], names("other"))
    keys.tap("esc")
    pause()
    check("Escape changes nothing", read("other/alpha.txt") == "older" and names("other") == ["alpha.txt"], names("other"))
    up()
    check("the arrow goes up", title() == "files", title())

    typed("bet")
    keys.tap("x", CTRL)
    pause()
    typed("inn")
    keys.tap("\n")
    pause()
    keys.tap("v", CTRL)
    until("cut and paste moves", lambda: there("inner/beta.png") and not there("beta.png"), 4)
    pause()
    keys.tap("z", CTRL)
    until("and can be undone", lambda: there("beta.png") and not there("inner/beta.png"), 4)
    up()

    typed("gam")
    keys.tap("del")
    until("Delete puts in the trash", lambda: not there("gamma.tar.gz"), 3)
    trash = HOME + "/.local/share/Trash/files"
    check("and it is there", os.listdir(trash) == ["gamma.tar.gz"], os.listdir(trash))
    pause()
    keys.tap("z", CTRL)
    until("undo brings it back", lambda: there("gamma.tar.gz") and read("gamma.tar.gz") == "gamma.tar.gz", 3)
    pause()

    typed("gam")
    keys.tap("del", SHIFT)
    pause()
    shot("erase")
    check("deleting for good asks", there("gamma.tar.gz"))
    keys.tap("\n")
    pause()
    check("Enter does not delete by itself", there("gamma.tar.gz"))
    keys.tap("esc")
    pause()

    keys.tap("n", CTRL, SHIFT)
    pause()
    typed("made")
    keys.tap("\n")
    until("a new folder", lambda: os.path.isdir(TOP + "/made"), 3)

    write("appears")
    pause(1)
    typed("appe")
    keys.tap("\n")
    until("new files show by themselves, and open", lambda: os.path.exists(HOME + "/opened") and open(HOME + "/opened").read().strip() == TOP + "/appears", 3)

    print("      opened", open(HOME + "/opened").read().split() if os.path.exists(HOME + "/opened") else None, title(), len(windows()))
    keys.move(900, 700)
    keys.button(RIGHT, 1)
    keys.button(RIGHT, 0)
    pause()
    shot("menu")
    keys.tap("esc")
    keys.tap("f", CTRL)
    pause()
    typed("file")
    pause()
    shot("search")
    keys.tap("esc")
    pause()

    # The config file
    keys.tap("h", CTRL)
    until("a choice is kept in the config file", lambda: os.path.exists(CONFIG) and "hidden = true" in open(CONFIG).read(), 3)
    pause()
    shot("hidden")
    with open(CONFIG, "w") as f:
        f.write('# mine\nview = "grid"\n[sidebar]\nplace = "right"\n[toolbar]\nplace = "bottom"\n')
    pause(1)
    shot("grid")
    keys.tap("h", CTRL)
    pause()
    check("comments stay", open(CONFIG).read().startswith("# mine\n"), open(CONFIG).read()[:40])
    with open(CONFIG, "w") as f:
        f.write('veiw = "grid"\n')
    pause(1)
    shot("mistake")
    with open(CONFIG, "w") as f:
        f.write('columns = ["name", "kind", "size", "permissions", "owner"]\n')
    pause(1)
    shot("columns")

    dragging(keys)
    more(keys)
    control(keys, app)
    rest(keys)

    # A very full folder
    os.makedirs(TOP + "/full")
    for n in range(20000):
        open(f"{TOP}/full/picture {n}.jpg", "w").close()
    def threads():
        """The CPU time of each thread, by its number and name."""
        all_threads = {}
        for number in os.listdir(f"/proc/{app.pid}/task"):
            try:
                with open(f"/proc/{app.pid}/task/{number}/stat") as f:
                    name, rest = f.read().split("(", 1)[1].rsplit(")", 1)
            except OSError:
                continue
            all_threads[f"{number} {name}"] = sum(int(n) for n in rest.split()[11:13])
        return all_threads

    ticks = lambda: sum(int(n) for n in open(f"/proc/{app.pid}/stat").read().rsplit(")", 1)[1].split()[11:13])
    pause(1)
    before = ticks()
    typed("ful")
    keys.tap("\n")
    until("a folder with 20000 files opens", lambda: title() == "full", 5)
    pause(1.5)
    print(f"      in {(ticks() - before) * 10} ms of CPU")
    before = ticks()
    for _ in range(20):
        keys.tap("down")
    pause()
    print(f"      20 steps in it take {(ticks() - before) * 10} ms of CPU")
    keys.tap("end")
    pause()
    shot("full")
    pause(1)
    before, by_thread = ticks(), threads()
    time.sleep(4)
    used = ticks() - before
    busy = {k: n - by_thread.get(k, 0) for k, n in threads().items() if n > by_thread.get(k, 0)}
    check("no CPU while idle", used <= 1, busy if used > 1 else used)
    pss = next(l for l in open(f"/proc/{app.pid}/smaps_rollup") if l.startswith("Pss:"))
    print(f"      memory {int(pss.split()[1]) / 1024:.0f} MB")
    smoke.do("close")
    until("it closes", lambda: app.poll() is not None, 4)
    check("and takes its socket along", os.listdir(os.environ["XDG_RUNTIME_DIR"] + "/breadbin") == [])
    check("without a mistake", app.returncode == 0, app.returncode)


try:
    main()
finally:
    for app in smoke.apps:
        app.kill()
sys.exit(bool(smoke.failures))
