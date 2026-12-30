//! What was done, and taking it back. Undoing never removes anything for good.

use std::{
    ffi::OsStr,
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use crate::{
    disk::{discard, look, parent, part_in, refuse, rename_new},
    names,
    transfer::{Answer, Clash, Kind, Problem, Trouble, Watcher, put_at},
    trash::{Item, Trash},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Something is there that was not.
    Made(PathBuf),
    Moved {
        from: PathBuf,
        to: PathBuf,
    },
    Trashed(Item),
    /// A folder was removed after all in it had gone elsewhere.
    Emptied {
        folder: PathBuf,
        mode: u32,
    },
    /// Who may do what with it is different. This is how it was.
    Allowed {
        path: PathBuf,
        mode: u32,
    },
}

pub fn make_folder(path: &Path) -> io::Result<Step> {
    names::check(path.file_name().unwrap_or_default())?;
    fs::create_dir(path)?;
    Ok(Step::Made(path.to_owned()))
}

/// A new file with nothing in it.
pub fn make_file(path: &Path) -> io::Result<Step> {
    names::check(path.file_name().unwrap_or_default())?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    Ok(Step::Made(path.to_owned()))
}

/// A new file with what is in another one.
pub fn make_from(template: &Path, path: &Path) -> io::Result<Step> {
    names::check(path.file_name().unwrap_or_default())?;
    if !template.metadata()?.is_file() {
        return Err(refuse("only a file can be a template"));
    }
    let part = part_in(parent(path)?);
    let made = fs::copy(template, &part)
        .and_then(|_| fs::File::open(&part)?.sync_all())
        .and_then(|()| rename_new(&part, path));
    if let Err(error) = made {
        discard(&part);
        return Err(error);
    }
    Ok(Step::Made(path.to_owned()))
}

/// Change who may read, write and run something. The bits above those, such
/// as setuid, stay as they are.
pub fn allow(path: &Path, mode: u32) -> io::Result<Step> {
    let found = path.symlink_metadata()?;
    if found.is_symlink() {
        // It would change what the link goes to.
        return Err(refuse("a link has no permissions of its own"));
    }
    let old = found.mode() & 0o7777;
    let new = old & 0o7000 | mode & 0o777;
    fs::set_permissions(path, fs::Permissions::from_mode(new))?;
    Ok(Step::Allowed {
        path: path.to_owned(),
        mode: old,
    })
}

/// Give something another name in the same folder.
pub fn rename(path: &Path, name: &OsStr) -> io::Result<Step> {
    names::check(name)?;
    let to = parent(path)?.join(name);
    if let Err(error) = rename_new(path, &to) {
        // On disks where A and a are the same name, it is only in its own way.
        let (old, new) = (look(path)?, look(&to)?);
        let id = |m: &fs::Metadata| (m.dev(), m.ino(), m.nlink());
        let same = old
            .zip(new)
            .is_some_and(|(a, b)| id(&a) == id(&b) && (a.nlink() == 1 || a.is_dir()));
        if path.file_name() == Some(name) || !same {
            return Err(error);
        }
        fs::rename(path, &to)?;
    }
    Ok(Step::Moved {
        from: path.to_owned(),
        to,
    })
}

/// Puts things back beside whatever is there by now.
struct Gently<'a>(&'a mut Vec<Problem>);

impl Watcher for Gently<'_> {
    fn clash(&mut self, clash: &Clash) -> Answer {
        if clash.folders {
            return Answer::Merge;
        }
        let error = io::ErrorKind::AlreadyExists.into();
        self.0.push(Problem::new(&clash.to, error));
        Answer::Skip
    }

    fn trouble(&mut self, _: &Path, _: &io::Error) -> Trouble {
        Trouble::Skip
    }
}

/// Returns what was done for it, which can be taken back in the same way.
fn take_back(step: &Step, trash: &Trash, problems: &mut Vec<Problem>) -> io::Result<Vec<Step>> {
    match step {
        // It may have been worked on since.
        Step::Made(path) => Ok(vec![Step::Trashed(trash.put(path)?)]),
        Step::Moved { from, to } => {
            let back = put_at(Kind::Move, to, from, trash, &mut Gently(problems));
            problems.extend(back.problems);
            Ok(back.steps)
        }
        Step::Trashed(item) => Ok(vec![Step::Made(trash.restore(item, None)?)]),
        Step::Emptied { folder, mode } => match fs::DirBuilder::new().mode(*mode).create(folder) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => Ok(Vec::new()),
            other => other.map(|()| vec![Step::Made(folder.clone())]),
        },
        Step::Allowed { path, mode } => Ok(vec![allow(path, *mode)?]),
    }
}

/// Take steps back, the last one first. What cannot be taken back is returned
/// and the rest is still done.
pub fn undo(steps: &[Step], trash: &Trash) -> Vec<Problem> {
    reverse(steps, trash).1
}

/// The same, and what was done for it. Reversing that does it again.
pub fn reverse(steps: &[Step], trash: &Trash) -> (Vec<Step>, Vec<Problem>) {
    let (mut done, mut problems) = (Vec::new(), Vec::new());
    for step in steps.iter().rev() {
        match take_back(step, trash, &mut problems) {
            Ok(steps) => done.extend(steps),
            Err(error) => {
                let path = match step {
                    Step::Made(path)
                    | Step::Moved { from: path, .. }
                    | Step::Allowed { path, .. } => path,
                    Step::Trashed(item) => &item.from,
                    Step::Emptied { folder, .. } => folder,
                };
                problems.push(Problem::new(path, error));
            }
        }
    }
    (done, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(folder: &Path) -> Vec<(String, String)> {
        let mut all: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name() != Some("Trash".as_ref()))
            .map(|p| {
                let text = fs::read_to_string(&p).unwrap_or_else(|_| "folder".into());
                (p.file_name().unwrap().to_string_lossy().into_owned(), text)
            })
            .collect();
        all.sort();
        all
    }

    #[test]
    fn everything_can_be_done_again() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let trash = Trash::at(at("Trash"));
        for name in ["a", "b", "c"] {
            fs::write(at(name), name).unwrap();
        }
        let before = all(dir.path());
        let steps = vec![
            rename(&at("a"), "x".as_ref()).unwrap(),
            Step::Trashed(trash.put(&at("b")).unwrap()),
            make_folder(&at("new")).unwrap(),
            make_file(&at("empty")).unwrap(),
            allow(&at("c"), 0o600).unwrap(),
        ];
        let after = all(dir.path());
        let mode = || at("c").metadata().unwrap().mode() & 0o777;
        let mut steps = steps;
        // As often as anyone wants.
        for _ in 0..3 {
            let (back, problems) = reverse(&steps, &trash);
            assert!(problems.is_empty() && all(dir.path()) == before);
            assert_ne!(mode(), 0o600);
            let (again, problems) = reverse(&back, &trash);
            assert!(problems.is_empty() && all(dir.path()) == after);
            assert_eq!(mode(), 0o600);
            steps = again;
        }
    }

    #[test]
    fn new_files_and_permissions_harm_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::write(at("a"), "a").unwrap();
        assert!(make_file(&at("a")).is_err() && make_file(&at("..")).is_err());
        assert_eq!(fs::read_to_string(at("a")).unwrap(), "a");
        assert!(make_from(&at("a"), &at("a")).is_err() && make_from(dir.path(), &at("x")).is_err());
        make_from(&at("a"), &at("copy")).unwrap();
        assert_eq!(fs::read_to_string(at("copy")).unwrap(), "a");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        std::os::unix::fs::symlink("a", at("link")).unwrap();
        let before = at("a").metadata().unwrap().mode();
        assert!(allow(&at("link"), 0o777).is_err());
        assert_eq!(at("a").metadata().unwrap().mode(), before);
        fs::set_permissions(at("a"), fs::Permissions::from_mode(0o2644)).unwrap();
        allow(&at("a"), 0o7755).unwrap();
        assert_eq!(at("a").metadata().unwrap().mode() & 0o7777, 0o2755);
    }
}
