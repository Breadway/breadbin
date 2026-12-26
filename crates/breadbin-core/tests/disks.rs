//! Needs small disks of its own. Run it with scripts/test-disks.sh.

use std::{env, fs, io, path::PathBuf};

use breadbin_core::{Answer, Clash, Kind, Trash, Watcher, erase::erase, transfer, undo};

struct Replace;

impl Watcher for Replace {
    fn clash(&mut self, _: &Clash) -> Answer {
        Answer::Replace
    }
}

fn disks() -> (PathBuf, PathBuf, Trash) {
    let top = PathBuf::from(env::var_os("BREADBIN_DISKS").expect("run scripts/test-disks.sh"));
    (
        top.join("big"),
        top.join("small"),
        Trash::at(top.join("big/Trash")),
    )
}

fn names(folder: &std::path::Path) -> Vec<String> {
    let all = fs::read_dir(folder).unwrap();
    let mut all: Vec<_> = all
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    all.sort();
    all
}

#[test]
#[ignore = "needs scripts/test-disks.sh"]
fn a_full_disk_loses_nothing() {
    let (big, small, trash) = disks();
    // Known not to fit from the start.
    let large = big.join("large");
    fs::write(&large, vec![1; 6 << 20]).unwrap();
    fs::write(small.join("large"), "there first").unwrap();
    for kind in [Kind::Copy, Kind::Move] {
        let out = transfer(
            kind,
            std::slice::from_ref(&large),
            &small,
            &trash,
            &mut Replace,
        );
        assert_eq!(out.problems[0].error.kind(), io::ErrorKind::StorageFull);
        assert!(out.steps.is_empty());
        assert_eq!(large.metadata().unwrap().len(), 6 << 20);
        assert_eq!(fs::read(small.join("large")).unwrap(), b"there first");
        assert_eq!(names(&small), ["large"]);
    }

    // Found out half way, since something else fills the disk meanwhile.
    struct Fill(PathBuf);
    impl Watcher for Fill {
        fn progress(&mut self, now: breadbin_core::Progress) {
            if now.files == 1 {
                let _ = fs::write(&self.0, vec![0; 4 << 20]);
            }
        }
        fn clash(&mut self, _: &Clash) -> Answer {
            Answer::Replace
        }
    }
    let folder = big.join("folder");
    fs::create_dir(&folder).unwrap();
    for n in 0..3 {
        fs::write(folder.join(n.to_string()), vec![n; 1 << 20]).unwrap();
    }
    for kind in [Kind::Copy, Kind::Move] {
        let mut by = Fill(small.join("filler"));
        let out = transfer(kind, std::slice::from_ref(&folder), &small, &trash, &mut by);
        assert!(out.stopped && out.steps.is_empty(), "{out:?}");
        assert_eq!(out.problems[0].error.kind(), io::ErrorKind::StorageFull);
        assert_eq!(names(&folder), ["0", "1", "2"]);
        assert_eq!(names(&small), ["filler", "large"]);
        fs::remove_file(small.join("filler")).unwrap();
    }
}

#[test]
#[ignore = "needs scripts/test-disks.sh"]
fn each_disk_has_its_own_trash() {
    let (big, _, trash) = disks();
    let other = big.with_file_name("other");
    fs::create_dir_all(other.join("deep")).unwrap();
    let path = other.join("deep/x");
    fs::write(&path, "x").unwrap();
    let item = trash.put(&path).unwrap();
    assert!(item.file.starts_with(&other), "{item:?}");
    let found = trash.list().into_iter().find(|i| i.from == path);
    assert_eq!(found.as_ref().map(|i| &i.file), Some(&item.file));
    trash.restore(&found.unwrap(), None).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"x");

    // A folder with a disk in it is not taken away as a whole.
    let around = big.with_file_name("around");
    assert!(erase(&around).is_err());
    assert_eq!(fs::read(around.join("disk/keep")).unwrap(), b"keep");
    assert!(erase(&around.join("disk")).is_err());
    assert_eq!(fs::read(around.join("disk/keep")).unwrap(), b"keep");
}

#[test]
#[ignore = "needs scripts/test-disks.sh"]
fn a_disk_that_cannot_be_written_to() {
    let (big, _, trash) = disks();
    let fixed = big.with_file_name("fixed");
    let into = big.join("from-fixed");
    fs::create_dir(&into).unwrap();
    let out = transfer(Kind::Move, &[fixed.join("cd")], &into, &trash, &mut Replace);
    assert_eq!(out.problems.len(), 1, "{out:?}");
    assert_eq!(fs::read(fixed.join("cd")).unwrap(), b"cd");
    assert_eq!(fs::read(into.join("cd")).unwrap(), b"cd");
    // Both are there, so taking it back changes neither.
    assert_eq!(undo(&out.steps, &trash).len(), 1);
    assert_eq!(fs::read(into.join("cd")).unwrap(), b"cd");
}
