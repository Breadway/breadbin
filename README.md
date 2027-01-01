# breadbin

The files app for Bread OS. In menus it is simply called Files.

**Status: an early version.** It lists folders, copies, moves, renames, trashes
and undoes. BOS ships Nautilus, and keeps it until breadbin can be trusted with
real files. Archives need `bsdtar`, and pictures
of videos and PDFs need `ffmpeg` and `pdftoppm`.

## Why

Nautilus and Dolphin cannot be themed to match BOS, and cannot be controlled the
way a program of our own can.

## Every animation

```sh
breadbin --preview            # or with calm, quick or bouncy after it
```

This shows them one after another, on made-up files in a folder that is removed
afterwards. Space pauses, the right arrow goes on, and Escape closes.

## Design

This is a proposal, and can still change.

- Rust and Slint. It works in Hyprland and in Knead.
- It uses the shell's theme files, and colours that follow the wallpaper.
- Everything the window can do, a command and a socket can do too.
- breadd hears what happens, and Lua can add actions.

### Configuration

One readable file, used as soon as it is saved. A mistake in it is reported, and
the last working version stays in use. Changes made in the window, such as
dragging a column, go to the same file and leave comments alone. The defaults
are good enough that nobody has to open it.

- Columns: which ones, their order and width
- Controls: which buttons, their order, and where they sit, if anywhere
- Right-click menu: which entries, their order, how many show before More, and
  entries of your own
- Sidebar and path bar: what is in them, and on which side, or hidden
- View, sorting, spacing, icon size, and what a click does
- Every key

Columns and view options can be set for everything, or for one folder.
The menu has an entry for that. A right click on the title of a column chooses
which ones show.

The file is `~/.config/breadbin/config.toml`. All of it is optional:

```toml
view = "list"        # or "grid"
click = "double"     # or "single"
drop = "ask"         # or "move" or "copy", for files dragged to a folder here
motion = "usual"     # calm, quick, bouncy or none; as in Knead if left out
columns = ["name", "size", "modified"]   # also kind, created, owner, permissions

[toolbar]
place = "top"        # bottom or hidden
right = ["search", "view", "new_folder"]

[sidebar]
place = "left"       # right or hidden
items = ["home", "downloads", "~/Projects", "disks", "trash"]

[menu]
entries = ["open", "cut", "copy", "paste", "rename", "trash"]
most = 8             # the rest is behind More

[keys]
trash = ["Delete", "Ctrl+D"]

[[action]]           # a menu entry of your own
name = "Make smaller"
run = ["mogrify", "-resize", "50%", "{}"]
endings = ["png", "jpg"]

[folder."~/Downloads"]
sort = { by = "modified", descending = true }
```

A menu entry can have `tell = "word"` in place of `run`. breadd then gets the
event `bread.bin.action.word` with the `paths`, for a Lua module to act on.

### A quick look

Space shows what is in a file: pictures, PDFs, a still picture of a video, or
the start of a text. The arrow keys go on to other files meanwhile, Enter opens
the file, and Space or Escape closes the look. In the config file it is `look`.

### Undo history

Ctrl+Shift+Z lists what was done in this window, newest first. Any of it can be
undone by itself, unless something later needs it or its files have changed, and
then it says so. In the config file it is `history`.

### Related files

When breadsearch runs, the menu of a file can find others that are about the
same, best first, from everything breadsearch has indexed. It compares the
start of the text, also in PDF, docx and odt files. In the config file it is
`related`.

### The shelf

Ctrl+Shift+S puts what is selected on a shelf at the bottom, and once it is
there files can be dragged onto it. Collect them from any folder, then copy,
move or compress all of them into the one that is shown. The files stay where
they are until then. What has gone meanwhile says so and is left out. The shelf
belongs to the window and is empty when it closes. In the config file it is
`shelve`.

### Git

In a repository, files say whether they are new, changed, staged or in a clash,
ignored ones are dimmer, and the branch is at the bottom. A folder says what is
in it. Nothing is written or fetched, and no program is run that the repository
itself names, so files that such a program would change can be marked although
git would not. `git = false` in the config file turns it off.

### Only some files

Ctrl+Shift+F shows a bar to choose a kind, a size and an age. It lasts until you
go elsewhere, and folders stay unless you choose a kind. Keep puts it in the
sidebar for that folder, which the config file has as:

```toml
[[filter]]
name = "Large videos"
folder = "~/Videos"
kind = "videos"      # folders, pictures, music, documents, archives or code
size = "large"       # over 100 MB; medium is 1 to 100 MB, small up to 1 MB
changed = "month"    # day, week, year or older
```

### What takes up space

Ctrl+U counts the selected folder, or the one that is shown, and lists what is
in it, largest first. Enter or a click looks into a folder, Backspace goes back
out, and Space shows it among the files. What counts is the room on the disk: a
file with several names counts once, and links and other disks do not count. In
the config file it is `sizes`.

### Find anything

Ctrl+P finds what can be done now by its name, with the key for it, and also
your own actions and folders: those in the sidebar, where you have been in this
tab, and the ones in the folder that is shown. In the config file it is
`palette`.

### The sidebar

Drag a folder between two places to add it there, or use `pin` in the menu. A
folder dropped on a place still moves or copies. Drag a place up or down to move
it, and right click it to remove it. This only changes `items` under
`[sidebar]` in the config file, never the folder.

### New files, copies and permissions

`new_file` makes an empty file, or one like those in your Templates folder.
Ctrl+Shift+D makes a copy beside a file. Ctrl+Y does again what was undone.
Properties shows who may read, write and run something, also for many at once,
and only what you touch there changes. A right click in the trash empties it.
The names in the config file are `new_file`, `duplicate`, `redo` and
`empty_trash`.

### Two sides

F3 shows a second folder beside the first, and one again. Each side has its own
tabs, selection and history. Tab or a click goes to the other side. Ctrl+Shift+C
copies what is selected to it, and Ctrl+Shift+X moves it. In the config file
these are `split`, `other_side`, `copy_across` and `move_across`.

### Many names at once

Rename, with more than one thing selected, shows every new name before it is
given. Find and replace leaves endings alone. The new name can have `{name}`,
`{date}` for when it last changed, and `{n}` for a number, or `{nnn}` for one
like 007. Either all of them get their name or none does, nothing is written
over, and one undo takes it back.

### Writing a path

`Ctrl+L`, or a click on the path, lets you write where to go. Folders that fit
are listed meanwhile. Tab completes, the up and down arrows choose, Enter goes
there, and Escape closes the list and then the field. `~` is the home folder,
and hidden folders show after a dot.

### Scripts

`breadbin msg` asks the newest open window, or `--window PID`, in JSON:

```sh
breadbin msg '{"request":"state"}'
breadbin msg '{"request":"go","path":"~/Downloads","tab":true}'
breadbin msg '{"request":"copy","from":["/a/file"],"into":"/b"}'
```

| Request | With |
|---|---|
| `state`, `list`, `disks` | |
| `mount`, `eject` | `disk`, from `disks` |
| `go` | `path`, or `trash:`, and `tab` |
| `related` | `path`, of a file |
| `search` | `text`, looks in the folders below too |
| `select` | `paths` |
| `do` | `action`, by its name in the config file |
| `choose` | `entry`, one of the open menu in `state` |
| `copy`, `move` | `from`, `into` |
| `trash` | `paths` |
| `extract` | `paths`, `into` |
| `compress` | `paths`, `to` |
| `rename` | `path`, `name` |
| `new_file` | `path` |
| `allow` | `paths`, `mode`, such as `644` |
| `pin`, `unpin` | `paths`, folders for the sidebar |
| `filter` | any of `kind`, `size`, `changed`, or none for everything |
| `shelve`, `unshelve` | `paths` |
| `shelf` | `do`: `copy`, `move`, `compress` or `clear`, into the folder that is shown |
| `history` | |
| `undo` | `id`, from `history` |
| `rename_all` | `paths`, and any of `find`, `with`, `pattern`, `first` |
| `new_folder` | `path` |
| `answer` | `answer`, one of those in `state`, and `text` or `all` |
| `subscribe` | prints events as they happen |

There is no request to delete for good, other than the one that asks. The
socket is in `$XDG_RUNTIME_DIR/breadbin/`, for its owner only.

The events are `bread.bin.` and `opened`, `copied`, `moved`, `trashed`,
`erased`, `renamed`, `restored`, `extracted`, `compressed`, `undone`, `ejected` or `action.<word>`.
breadd gets them too, once it knows breadbin.

### Choosing files for other programs

breadbin can be the window that programs open and save files with, through
`xdg-desktop-portal`. It follows the same config file and theme.

```sh
breadbin picker on    # and off
```

This is for your user, in Knead and Hyprland. The picker you had before is the
second choice, so it is used again if breadbin is removed. It restarts the
portal, which ends a screen share that is going on.

For a whole system, the files in `data/` go to
`/usr/share/xdg-desktop-portal/portals/`, `/usr/share/dbus-1/services/` and
`/usr/share/applications/`, and `*-portals.conf` has to say
`org.freedesktop.impl.portal.FileChooser=breadbin;gtk`.

Programs that draw their own window for this do not ask the portal, and keep it.
`scripts/test-picker.sh` tests all of this in a hidden Knead.

### First version

- List and grid, thumbnails, tabs, places and USB drives
- Copy, move, rename and new folder, with progress and undo
- Trash, and a clear question before anything is deleted for good
- A choice when names clash
- Drag and drop with other apps, and the clipboard
- Open with, and default apps
- Search by name, and by meaning through breadsearch
- Open and extract archives

Later: network places, breadcloud, and the open and save windows of other apps.

### Safety

Files are never lost:

- A file only appears under its name once it is whole.
- Nothing is written over. What is replaced goes to the trash.
- When something moves to another disk, the original goes only after its copy is
  safely there, and stays if it changed meanwhile.
- Undo puts things back, and never removes anything for good.

This is tested on made-up files, against full, separate and read-only disks,
missing permissions, links, stopping at any moment, and being killed half way.

```sh
cargo test --workspace
scripts/test-disks.sh   # small disks in memory, only seen by the test
KNEAD_REPO=../knead scripts/test-window.sh   # real keys, in a hidden session
```

## License

The source code in this repository is licensed under the MIT License; see
[LICENSE](LICENSE).

Third-party components and their licences are listed in
[THIRD_PARTY.md](THIRD_PARTY.md).
