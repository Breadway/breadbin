//! Kills breadbin while it moves files, and looks at what is left.

use std::{
    env, fs,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use breadbin_core::{Answer, Clash, Kind, Trash, Watcher, transfer};

const FILES: usize = 40;

struct Replace;

impl Watcher for Replace {
    fn clash(&mut self, clash: &Clash) -> Answer {
        if clash.folders {
            Answer::Merge
        } else {
            Answer::Replace
        }
    }
}

fn contents(n: usize) -> Vec<u8> {
    vec![n as u8; 200_000 + n]
}

/// Not a test of its own: this is the one that gets killed.
#[test]
#[ignore = "only started by the test below"]
fn victim() {
    let Some(top) = env::var_os("BREADBIN_VICTIM").map(PathBuf::from) else {
        return;
    };
    let into = PathBuf::from(env::var_os("BREADBIN_INTO").unwrap());
    let trash = Trash::at(top.join("Trash")).with_top(into.clone());
    fs::write(top.join("started"), "").unwrap();
    transfer(Kind::Move, &[top.join("from")], &into, &trash, &mut Replace);
}

/// Whether a file with exactly this in it is somewhere in a folder, under a
/// name that is not of an unfinished one.
fn holds(folder: &Path, wanted: &[u8]) -> bool {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let path = entry.path();
            let part = entry
                .file_name()
                .to_string_lossy()
                .starts_with(".breadbin-");
            !part
                && if path.is_dir() {
                    holds(&path, wanted)
                } else {
                    fs::read(&path).is_ok_and(|found| found == wanted)
                }
        })
}

/// Files to move, some of which are there already, and the folder they go to.
fn prepare(dir: &Path, far: &Path, to_far: bool) -> PathBuf {
    // To another disk, and within one, where it replaces files as well.
    let into = if to_far {
        far.to_owned()
    } else {
        dir.join("into")
    };
    let from = dir.join("from");
    fs::create_dir(&from).unwrap();
    fs::create_dir_all(into.join("from")).unwrap();
    for n in 0..FILES {
        fs::write(from.join(n.to_string()), contents(n)).unwrap();
    }
    for n in 0..FILES / 2 {
        fs::write(into.join("from").join(n.to_string()), format!("old {n}")).unwrap();
    }
    into
}

/// Start moving in another process, and return once it is about to.
fn start(dir: &Path, into: &Path) -> Child {
    let mut child = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "victim"])
        .env("BREADBIN_VICTIM", dir)
        .env("BREADBIN_INTO", into)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    while !dir.join("started").exists() {
        assert!(child.try_wait().unwrap().is_none(), "it did not start");
        sleep(Duration::from_micros(50));
    }
    child
}

/// How long it takes on this computer when nobody disturbs it.
fn undisturbed(to_far: bool) -> Duration {
    let dir = tempfile::tempdir().unwrap();
    let far = tempfile::tempdir_in("/dev/shm").unwrap();
    let into = prepare(dir.path(), far.path(), to_far);
    let mut child = start(dir.path(), &into);
    let begun = Instant::now();
    assert!(child.wait().unwrap().success());
    begun.elapsed()
}

#[test]
fn being_killed_loses_nothing() {
    let mut killed = 0;
    let whole = [undisturbed(false), undisturbed(true)];
    for round in 0..40 {
        let dir = tempfile::tempdir().unwrap();
        let far = tempfile::tempdir_in("/dev/shm").unwrap();
        let to_far = round % 2 == 0;
        let into = prepare(dir.path(), far.path(), to_far);
        let mut child = start(dir.path(), &into);
        sleep(whole[usize::from(to_far)] * (round / 2) / 20);
        let _ = child.kill();
        killed += u32::from(child.wait().unwrap().signal() == Some(9));
        for n in 0..FILES {
            let new = contents(n);
            assert!(
                holds(dir.path(), &new) || holds(far.path(), &new),
                "file {n} is gone in round {round}"
            );
        }
        for n in 0..FILES / 2 {
            let old = format!("old {n}");
            let old = old.as_bytes();
            assert!(
                holds(dir.path(), old) || holds(far.path(), old),
                "old file {n} is gone in round {round}"
            );
        }
        // Under its name a file is either the old or the new one, whole.
        for entry in fs::read_dir(into.join("from")).unwrap().flatten() {
            let name = entry.file_name().into_string().unwrap();
            if let Ok(n) = name.parse::<usize>() {
                let found = fs::read(entry.path()).unwrap();
                assert!(found == contents(n) || found == format!("old {n}").as_bytes());
            }
        }
    }
    println!("{killed} were killed in time");
    assert!(killed > 5, "only {killed} were killed in time");
}
