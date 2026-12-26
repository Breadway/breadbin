//! Tries to make breadbin lose files. All of them are made here.

use std::{
    collections::BTreeMap,
    fs::{self, File, Permissions},
    io,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use breadbin_core::{
    Answer, Clash, Kind, Outcome, Progress, Step, Trash, Trouble, Watcher, erase::erase,
    make_folder, rename, transfer, undo,
};
use tempfile::TempDir;

/// Every path in a folder, with what is in it.
type Seen = BTreeMap<PathBuf, String>;

fn seen(folder: &Path) -> Seen {
    fn walk(folder: &Path, top: &Path, all: &mut Seen) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let found = path.symlink_metadata().unwrap();
            let what = if found.is_dir() {
                walk(&path, top, all);
                format!("folder {:o}", found.mode() & 0o777)
            } else if found.is_symlink() {
                format!("link {}", fs::read_link(&path).unwrap().display())
            } else if !found.is_file() {
                // Reading a pipe would wait for ever.
                "something else".to_owned()
            } else {
                let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                format!("file {:o} {text}", found.mode() & 0o777)
            };
            all.insert(path.strip_prefix(top).unwrap().to_owned(), what);
        }
    }
    let mut all = Seen::new();
    walk(folder, folder, &mut all);
    all
}

struct Desk {
    _dir: TempDir,
    /// On another disk, for moves that have to copy.
    _far: TempDir,
    a: PathBuf,
    b: PathBuf,
    far: PathBuf,
    trash: Trash,
}

fn desk() -> Desk {
    let dir = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir_in("/dev/shm").unwrap();
    let top = dir.path().canonicalize().unwrap();
    let (a, b) = (top.join("a"), top.join("b"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    fs::create_dir(far.path().join("into")).unwrap();
    assert_ne!(
        a.metadata().unwrap().dev(),
        far.path().metadata().unwrap().dev(),
        "these tests need /dev/shm to be another disk"
    );
    Desk {
        trash: Trash::at(top.join("Trash")).with_top(far.path().canonicalize().unwrap()),
        far: far.path().canonicalize().unwrap().join("into"),
        _far: far,
        _dir: dir,
        a,
        b,
    }
}

impl Desk {
    /// A folder with a bit of everything.
    fn tree(&self) -> PathBuf {
        let top = self.a.join("tree");
        fs::create_dir_all(top.join("deep/deeper")).unwrap();
        fs::create_dir(top.join("empty")).unwrap();
        fs::write(top.join("one.txt"), "one").unwrap();
        fs::write(top.join("deep/two"), "two").unwrap();
        fs::write(top.join("deep/deeper/three\n\u{e9}"), "three").unwrap();
        fs::write(top.join("run.sh"), "#!/bin/sh").unwrap();
        fs::set_permissions(top.join("run.sh"), Permissions::from_mode(0o750)).unwrap();
        fs::set_permissions(top.join("deep"), Permissions::from_mode(0o710)).unwrap();
        symlink("one.txt", top.join("link")).unwrap();
        symlink("/nowhere/at/all", top.join("broken")).unwrap();
        symlink("..", top.join("deep/up")).unwrap();
        top
    }

    fn run(&self, kind: Kind, from: &[&Path], into: &Path, by: &mut dyn Watcher) -> Outcome {
        let from: Vec<PathBuf> = from.iter().map(|p| p.to_path_buf()).collect();
        let out = transfer(kind, &from, into, &self.trash, by);
        self.no_leftovers();
        out
    }

    fn no_leftovers(&self) {
        for folder in [&self.a, &self.b, &self.far] {
            let left = seen(folder);
            let ours = |p: &&PathBuf| p.to_string_lossy().contains(".breadbin-");
            assert_eq!(left.keys().find(ours), None);
        }
    }
}

/// Gives the same answers every time.
#[derive(Default)]
struct Says {
    clash: Option<Answer>,
    trouble: Option<Trouble>,
    /// Cancel after it has looked up this often.
    patience: Option<usize>,
    looked: usize,
    troubles: Vec<(PathBuf, io::ErrorKind)>,
    last: Progress,
}

impl Watcher for Says {
    fn progress(&mut self, now: Progress) {
        self.last = now;
    }

    fn cancelled(&mut self) -> bool {
        self.looked += 1;
        self.patience.is_some_and(|p| self.looked > p)
    }

    fn clash(&mut self, _: &Clash) -> Answer {
        self.clash.unwrap_or(Answer::Skip)
    }

    fn trouble(&mut self, path: &Path, error: &io::Error) -> Trouble {
        self.troubles.push((path.to_owned(), error.kind()));
        self.trouble.unwrap_or(Trouble::Stop)
    }
}

fn answer(clash: Answer) -> Says {
    Says {
        clash: Some(clash),
        ..Says::default()
    }
}

fn clean(out: &Outcome) {
    assert!(out.problems.is_empty() && !out.stopped, "{out:?}");
}

#[test]
fn a_copy_is_the_same_on_any_disk() {
    let d = desk();
    let tree = d.tree();
    let before = seen(&tree);
    for into in [&d.b, &d.far] {
        let mut by = Says::default();
        clean(&d.run(Kind::Copy, &[&tree], into, &mut by));
        assert_eq!(seen(&into.join("tree")), before);
        let time = |p: &Path| p.join("one.txt").metadata().unwrap().modified().unwrap();
        assert_eq!(time(&into.join("tree")), time(&tree));
    }
    assert_eq!(seen(&tree), before, "the original is as it was");
}

#[test]
fn a_move_is_the_same_on_any_disk_and_can_be_undone() {
    let d = desk();
    let tree = d.tree();
    let before = seen(&tree);
    for into in [&d.b, &d.far] {
        let out = d.run(Kind::Move, &[&tree], into, &mut Says::default());
        clean(&out);
        assert_eq!(seen(&into.join("tree")), before);
        assert!(!tree.exists());
        assert!(undo(&out.steps, &d.trash).is_empty());
        assert_eq!(seen(&tree), before);
        assert_eq!(seen(into), Seen::new());
    }
}

#[test]
fn nothing_there_is_ever_lost() {
    let d = desk();
    fs::write(d.a.join("x.txt"), "new").unwrap();
    for (kind, far) in [
        (Kind::Copy, false),
        (Kind::Copy, true),
        (Kind::Move, false),
        (Kind::Move, true),
    ] {
        let into = if far { &d.far } else { &d.b };
        fs::write(into.join("x.txt"), "old").unwrap();
        let (from, there) = (seen(&d.a), seen(into));
        for say in [Answer::Skip, Answer::Stop, Answer::Merge] {
            let out = d.run(kind, &[&d.a.join("x.txt")], into, &mut answer(say));
            assert!(out.steps.is_empty());
            assert_eq!((seen(&d.a), seen(into)), (from.clone(), there.clone()));
        }
        let out = d.run(
            kind,
            &[&d.a.join("x.txt")],
            into,
            &mut answer(Answer::KeepBoth),
        );
        clean(&out);
        assert_eq!(fs::read(into.join("x.txt")).unwrap(), b"old");
        assert_eq!(fs::read(into.join("x (2).txt")).unwrap(), b"new");
        assert!(undo(&out.steps, &d.trash).is_empty());
        assert_eq!((seen(&d.a), seen(into)), (from.clone(), there.clone()));

        let out = d.run(
            kind,
            &[&d.a.join("x.txt")],
            into,
            &mut answer(Answer::Replace),
        );
        clean(&out);
        assert_eq!(fs::read(into.join("x.txt")).unwrap(), b"new");
        let old = |s: &Step| matches!(s, Step::Trashed(i) if fs::read(&i.file).unwrap() == b"old");
        assert!(out.steps.iter().any(old));
        assert!(undo(&out.steps, &d.trash).is_empty());
        assert_eq!((seen(&d.a), seen(into)), (from, there));
    }
}

#[test]
fn folders_merge_and_come_apart_again() {
    for kind in [Kind::Copy, Kind::Move] {
        for far in [false, true] {
            let d = desk();
            let tree = d.tree();
            let into = if far { &d.far } else { &d.b };
            fs::create_dir_all(into.join("tree/deep")).unwrap();
            fs::write(into.join("tree/one.txt"), "mine").unwrap();
            fs::write(into.join("tree/deep/own"), "own").unwrap();
            let (from, there) = (seen(&d.a), seen(into));

            struct MergeAll;
            impl Watcher for MergeAll {
                fn clash(&mut self, c: &Clash) -> Answer {
                    if c.folders {
                        Answer::Merge
                    } else {
                        Answer::Replace
                    }
                }
            }
            let out = d.run(kind, &[&tree], into, &mut MergeAll);
            clean(&out);
            let now = seen(&into.join("tree"));
            assert!(now[Path::new("one.txt")].ends_with(" one"));
            assert!(now[Path::new("deep/own")].ends_with(" own"));
            assert!(now[Path::new("deep/deeper/three\n\u{e9}")].ends_with(" three"));
            assert_eq!(tree.exists(), kind == Kind::Copy);
            assert!(undo(&out.steps, &d.trash).is_empty());
            assert_eq!((seen(&d.a), seen(into)), (from, there), "{kind:?} {far}");
        }
    }
}

#[test]
fn stopping_at_any_moment_loses_nothing() {
    for kind in [Kind::Copy, Kind::Move] {
        for far in [false, true] {
            let mut finished = false;
            for patience in 0..60 {
                let d = desk();
                let tree = d.tree();
                fs::write(d.a.join("second"), "second").unwrap();
                let into = if far { &d.far } else { &d.b };
                let before = seen(&d.a);
                let mut by = Says {
                    patience: Some(patience),
                    ..Says::default()
                };
                let out = d.run(kind, &[&tree, &d.a.join("second")], into, &mut by);
                // Everything is whole, in one place or the other.
                let (mut all, there) = (seen(&d.a), seen(into));
                for (path, what) in &there {
                    assert_eq!(before.get(path), Some(what));
                }
                all.extend(there);
                assert_eq!(all, before, "{kind:?} {far} {patience}");
                finished |= !out.stopped;
                assert!(undo(&out.steps, &d.trash).is_empty());
                assert_eq!(seen(&d.a), before);
            }
            assert!(finished, "it was given long enough to finish once");
        }
    }
}

#[test]
fn a_folder_cannot_go_inside_itself() {
    let d = desk();
    let tree = d.tree();
    let before = seen(&d.a);
    let deeper = tree.join("deep/deeper");
    let around = d.b.join("around");
    symlink(&deeper, &around).unwrap();
    for kind in [Kind::Copy, Kind::Move] {
        for into in [&tree, &deeper, &around] {
            let out = d.run(kind, &[&tree], into, &mut answer(Answer::Replace));
            assert_eq!((out.problems.len(), out.steps.len()), (1, 0));
            assert_eq!(seen(&d.a), before);
        }
    }
    // Nor take the place of the folder it is in.
    fs::create_dir(tree.join("deep/tree")).unwrap();
    let before = seen(&d.a);
    let inner = tree.join("deep/tree");
    let out = d.run(Kind::Move, &[&inner], &d.a, &mut answer(Answer::Replace));
    assert_eq!((out.problems.len(), out.steps.len()), (1, 0));
    assert_eq!(seen(&d.a), before);
}

#[test]
fn onto_itself() {
    let d = desk();
    let x = d.a.join("x.txt");
    fs::write(&x, "x").unwrap();
    symlink(&d.a, d.b.join("same")).unwrap();
    for into in [d.a.clone(), d.b.join("same")] {
        let out = d.run(Kind::Move, &[&x], &into, &mut answer(Answer::Replace));
        clean(&out);
        assert!(out.steps.is_empty());
        assert_eq!(fs::read(&x).unwrap(), b"x");
    }
    clean(&d.run(Kind::Copy, &[&x], &d.a, &mut answer(Answer::Replace)));
    assert_eq!(fs::read(d.a.join("x (2).txt")).unwrap(), b"x");
    assert_eq!(fs::read(&x).unwrap(), b"x");
    // The same contents under two names are still two files.
    fs::hard_link(&x, d.b.join("x.txt")).unwrap();
    clean(&d.run(Kind::Move, &[&x], &d.b, &mut answer(Answer::Replace)));
    assert_eq!(fs::read(d.b.join("x.txt")).unwrap(), b"x");
}

#[test]
fn what_cannot_be_read_is_left_alone() {
    if rustix::process::getuid().is_root() {
        return;
    }
    for far in [false, true] {
        let d = desk();
        let tree = d.tree();
        let into = if far { &d.far } else { &d.b };
        let (secret, closed) = (tree.join("deep/two"), tree.join("empty"));
        fs::write(closed.join("inside"), "inside").unwrap();
        fs::set_permissions(&secret, Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&closed, Permissions::from_mode(0o000)).unwrap();
        let open = |d: &Path| {
            fs::set_permissions(d.join("deep/two"), Permissions::from_mode(0o600)).unwrap();
            fs::set_permissions(d.join("empty"), Permissions::from_mode(0o700)).unwrap();
        };

        // Giving up leaves no half copy.
        let out = d_transfer(&d, Kind::Copy, &tree, into, Trouble::Stop);
        assert!(out.stopped && out.steps.is_empty());
        assert_eq!(seen(into), Seen::new());

        let out = d_transfer(&d, Kind::Move, &tree, into, Trouble::Skip);
        if far {
            assert_eq!(out.problems.len(), 2, "{out:?}");
            open(&tree);
            assert_eq!(fs::read(&secret).unwrap(), b"two");
            assert_eq!(fs::read(closed.join("inside")).unwrap(), b"inside");
            assert!(!tree.join("one.txt").exists() && into.join("tree/one.txt").exists());
        } else {
            clean(&out);
            open(&into.join("tree"));
            assert_eq!(fs::read(into.join("tree/empty/inside")).unwrap(), b"inside");
        }
    }
}

fn d_transfer(d: &Desk, kind: Kind, from: &Path, into: &Path, say: Trouble) -> Outcome {
    let mut by = Says {
        trouble: Some(say),
        ..Says::default()
    };
    transfer(kind, &[from.to_owned()], into, &d.trash, &mut by)
}

#[test]
fn a_folder_that_takes_nothing() {
    if rustix::process::getuid().is_root() {
        return;
    }
    let d = desk();
    let tree = d.tree();
    let before = seen(&d.a);
    fs::write(d.b.join("tree"), "in the way").unwrap();
    fs::set_permissions(&d.b, Permissions::from_mode(0o500)).unwrap();
    for kind in [Kind::Copy, Kind::Move] {
        let out = d.run(kind, &[&tree], &d.b, &mut answer(Answer::Replace));
        assert!(out.stopped && out.steps.is_empty());
        assert_eq!(
            out.problems[0].error.kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(seen(&d.a), before);
        assert_eq!(fs::read(d.b.join("tree")).unwrap(), b"in the way");
    }
    fs::set_permissions(&d.b, Permissions::from_mode(0o700)).unwrap();
    assert!(d.trash.list().iter().all(|i| !i.from.starts_with(&d.b)));
}

#[test]
fn trying_again_carries_on() {
    struct Mend(PathBuf);
    impl Watcher for Mend {
        fn trouble(&mut self, _: &Path, _: &io::Error) -> Trouble {
            fs::create_dir(&self.0).unwrap();
            Trouble::Retry
        }
    }
    let d = desk();
    let tree = d.tree();
    let into = d.b.join("later");
    let out = d.run(Kind::Copy, &[&tree], &into, &mut Mend(into.clone()));
    clean(&out);
    assert_eq!(seen(&into.join("tree")), seen(&tree));
}

#[test]
fn what_changes_during_a_move_is_kept() {
    struct Meddle(PathBuf);
    impl Watcher for Meddle {
        fn progress(&mut self, now: Progress) {
            // Copied, and not removed yet.
            if now.files == 2 {
                fs::write(self.0.join("1"), "changed since").unwrap();
                fs::write(self.0.join("late"), "late").unwrap();
            }
        }
    }
    let d = desk();
    let top = d.a.join("top");
    fs::create_dir(&top).unwrap();
    for n in ["1", "2", "3"] {
        fs::write(top.join(n), n).unwrap();
    }
    let out = d.run(Kind::Move, &[&top], &d.far, &mut Meddle(top.clone()));
    assert_eq!(out.problems.len(), 1);
    let left: Vec<_> = seen(&top).into_keys().collect();
    assert_eq!(left, [PathBuf::from("1"), PathBuf::from("late")]);
    assert_eq!(fs::read(top.join("1")).unwrap(), b"changed since");
    assert_eq!(seen(&d.far.join("top")).len(), 3);
}

#[test]
fn big_files_with_holes_stay_small_and_count_right() {
    use std::io::{Seek, SeekFrom, Write};
    let d = desk();
    let path = d.a.join("disk.img");
    let mut file = File::create(&path).unwrap();
    file.write_all(&[7; 5000]).unwrap();
    file.seek(SeekFrom::Start(300 << 20)).unwrap();
    file.write_all(&[9; 5000]).unwrap();
    file.set_len(400 << 20).unwrap();
    drop(file);
    clean(&d.run(Kind::Copy, &[&path], &d.far, &mut Says::default()));
    let new = d.far.join("disk.img").metadata().unwrap();
    assert_eq!(new.len(), 400 << 20);
    assert!(new.blocks() * 512 < 1 << 20, "{} blocks", new.blocks());
    let same = std::process::Command::new("cmp")
        .args([&path, &d.far.join("disk.img")])
        .status();
    assert!(same.unwrap().success());

    let solid = d.a.join("solid");
    fs::write(&solid, vec![5; 20 << 20]).unwrap();
    let mut by = Says::default();
    clean(&d.run(Kind::Copy, &[&solid], &d.far, &mut by));
    assert_eq!((by.last.bytes, by.last.all_bytes), (20 << 20, 20 << 20));
    assert_eq!(
        fs::read(&solid).unwrap(),
        fs::read(d.far.join("solid")).unwrap()
    );
}

#[test]
fn odd_files() {
    let d = desk();
    let pipe = d.a.join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    // Must not wait for someone to write to it.
    clean(&d.run(Kind::Move, &[&pipe], &d.far, &mut Says::default()));
    assert!(!pipe.exists() && d.far.join("pipe").exists());
    let socket = d.a.join("socket");
    let _open = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let out = d.run(Kind::Move, &[&socket], &d.far, &mut Says::default());
    assert_eq!(out.problems.len(), 1);
    assert!(socket.exists());
    let out = d.run(
        Kind::Copy,
        &[&d.a.join("nothing")],
        &d.b,
        &mut Says::default(),
    );
    assert_eq!(out.problems[0].error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn the_trash_gives_everything_back() {
    let d = desk();
    let tree = d.tree();
    let before = seen(&d.a);
    let first = d.trash.put(&tree).unwrap();
    assert!(!tree.exists());
    fs::write(&tree, "another one").unwrap();
    let second = d.trash.put(&tree).unwrap();
    assert_ne!(first.file, second.file);
    let listed = d.trash.list();
    let ours: Vec<_> = listed.iter().filter(|i| i.from == tree).collect();
    assert_eq!(ours.len(), 2);

    fs::write(&tree, "in the way").unwrap();
    let error = d.trash.restore(&first, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert!(first.file.exists());
    fs::remove_file(&tree).unwrap();
    d.trash.restore(&first, None).unwrap();
    assert_eq!(seen(&d.a), before);
    d.trash.erase(&second).unwrap();
    assert!(!d.trash.list().iter().any(|i| i.from == tree));
    assert!(d.trash.put(&d.a.join("../Trash")).is_err());
    assert!(d.trash.put(Path::new("/")).is_err());
}

#[test]
fn other_programs_can_read_our_trash() {
    let d = desk();
    let path = d.a.join("50% caf\u{e9}\n.txt");
    fs::write(&path, "x").unwrap();
    let item = d.trash.put(&path).unwrap();
    let info = item.file.parent().unwrap().parent().unwrap().join("info");
    let info = fs::read_dir(info).unwrap().next().unwrap().unwrap().path();
    let text = fs::read_to_string(info).unwrap();
    assert!(text.starts_with("[Trash Info]\nPath=/"), "{text}");
    assert!(
        text.contains("/50%25%20caf%C3%A9%0A.txt\nDeletionDate=2"),
        "{text}"
    );
    assert_eq!(d.trash.list().iter().filter(|i| i.from == path).count(), 1);
}

#[test]
fn erasing_does_not_follow_links() {
    let d = desk();
    let tree = d.tree();
    symlink(&d.b, tree.join("deep/out")).unwrap();
    fs::write(d.b.join("safe"), "safe").unwrap();
    erase(&tree.join("link")).unwrap();
    assert!(tree.join("one.txt").exists());
    erase(&tree).unwrap();
    assert!(!tree.exists());
    assert_eq!(fs::read(d.b.join("safe")).unwrap(), b"safe");
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    // Only asked about, never tried.
    for path in [home.as_path(), home.parent().unwrap(), Path::new("/")] {
        assert!(
            breadbin_core::erase::check_harmless(path).is_err(),
            "{path:?}"
        );
    }
}

#[test]
fn names_and_new_folders() {
    let d = desk();
    let (x, y) = (d.a.join("x"), d.a.join("y"));
    fs::write(&x, "x").unwrap();
    fs::write(&y, "y").unwrap();
    assert!(rename(&x, "y".as_ref()).is_err());
    assert!(rename(&x, "../b/x".as_ref()).is_err());
    assert_eq!(fs::read(&y).unwrap(), b"y");
    let mut steps = vec![rename(&x, "z".as_ref()).unwrap()];
    assert!(make_folder(&y).is_err());
    steps.push(make_folder(&d.a.join("new")).unwrap());
    fs::write(d.a.join("new/work"), "work").unwrap();
    assert!(undo(&steps, &d.trash).is_empty());
    assert!(x.exists() && !d.a.join("new").exists());
    let kept = d
        .trash
        .list()
        .into_iter()
        .find(|i| i.from == d.a.join("new"));
    assert_eq!(fs::read(kept.unwrap().file.join("work")).unwrap(), b"work");
}

#[test]
fn undo_does_not_write_over_what_came_since() {
    let d = desk();
    let x = d.a.join("x");
    fs::write(&x, "x").unwrap();
    let out = d.run(Kind::Move, &[&x], &d.b, &mut Says::default());
    fs::write(&x, "newer").unwrap();
    assert_eq!(undo(&out.steps, &d.trash).len(), 1);
    assert_eq!(fs::read(&x).unwrap(), b"newer");
    assert_eq!(fs::read(d.b.join("x")).unwrap(), b"x");
}
