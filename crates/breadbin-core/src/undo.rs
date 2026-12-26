//! What was done, and taking it back. Undoing never removes anything for good.

use std::{
    ffi::OsStr,
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};

use crate::{
    disk::{look, parent, rename_new},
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
}

pub fn make_folder(path: &Path) -> io::Result<Step> {
    names::check(path.file_name().unwrap_or_default())?;
    fs::create_dir(path)?;
    Ok(Step::Made(path.to_owned()))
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

fn take_back(step: &Step, trash: &Trash, problems: &mut Vec<Problem>) -> io::Result<()> {
    match step {
        // It may have been worked on since.
        Step::Made(path) => trash.put(path).map(drop),
        Step::Moved { from, to } => {
            let back = put_at(Kind::Move, to, from, trash, &mut Gently(problems));
            problems.extend(back.problems);
            Ok(())
        }
        Step::Trashed(item) => trash.restore(item, None).map(drop),
        Step::Emptied { folder, mode } => match fs::DirBuilder::new().mode(*mode).create(folder) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => Ok(()),
            other => other,
        },
    }
}

/// Take steps back, the last one first. What cannot be taken back is returned
/// and the rest is still done.
pub fn undo(steps: &[Step], trash: &Trash) -> Vec<Problem> {
    let mut problems = Vec::new();
    for step in steps.iter().rev() {
        if let Err(error) = take_back(step, trash, &mut problems) {
            let path = match step {
                Step::Made(path) | Step::Moved { from: path, .. } => path,
                Step::Trashed(item) => &item.from,
                Step::Emptied { folder, .. } => folder,
            };
            problems.push(Problem::new(path, error));
        }
    }
    problems
}
