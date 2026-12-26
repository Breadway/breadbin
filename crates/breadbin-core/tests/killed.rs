//! Kills breadbin while it moves files, and looks at what is left.

use std::{
    env, fs,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::Duration,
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

#[test]
fn being_killed_loses_nothing() {
    let mut killed = 0;
    for round in 0..40 {
        let dir = tempfile::tempdir().unwrap();
        let far = tempfile::tempdir_in("/dev/shm").unwrap();
        // To another disk, and within one, where it replaces files as well.
        let into = if round % 2 == 0 {
            far.path().to_owned()
        } else {
            dir.path().join("into")
        };
        let from = dir.path().join("from");
        fs::create_dir(&from).unwrap();
        fs::create_dir_all(into.join("from")).unwrap();
        for n in 0..FILES {
            fs::write(from.join(n.to_string()), contents(n)).unwrap();
        }
        for n in 0..FILES / 2 {
            fs::write(into.join("from").join(n.to_string()), format!("old {n}")).unwrap();
        }
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--ignored", "--exact", "victim"])
            .env("BREADBIN_VICTIM", dir.path())
            .env("BREADBIN_INTO", &into)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        sleep(Duration::from_micros(1500 + 900 * round));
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
    assert!(killed > 5, "only {killed} were killed in time");
}
