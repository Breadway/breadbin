//! Everything that was done, so that one older thing can be taken back by
//! itself, or it can be said why not.

use std::{
    collections::HashMap, fs::Metadata, os::unix::fs::MetadataExt, path::Path, time::SystemTime,
};

use crate::{disk::look, undo::Step};

/// What a file was like right after it was made or moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mark {
    file: (u64, u64),
    size: u64,
    changed: Option<SystemTime>,
    folder: bool,
}

impl Mark {
    fn of(found: &Metadata) -> Self {
        Self {
            file: (found.dev(), found.ino()),
            size: found.size(),
            changed: found.modified().ok(),
            folder: found.is_dir(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Done {
    /// Never used again for another one.
    pub id: u64,
    pub when: SystemTime,
    pub steps: Vec<Step>,
    marks: Vec<Option<Mark>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Something that was done after it, with this number, needs it.
    Later(u64),
    Gone,
    Replaced,
    Changed,
    Taken,
    /// It cannot be looked at.
    Unknown,
}

fn results(step: &Step) -> Option<&Path> {
    match step {
        Step::Made(path) | Step::Moved { to: path, .. } | Step::Allowed { path, .. } => Some(path),
        Step::Trashed(item) => Some(&item.file),
        Step::Emptied { .. } => None,
    }
}

fn touched(step: &Step) -> Vec<&Path> {
    match step {
        Step::Made(path) | Step::Allowed { path, .. } => vec![path],
        Step::Moved { from, to } => vec![from, to],
        Step::Trashed(item) => vec![&item.from, &item.file],
        Step::Emptied { folder, .. } => vec![folder],
    }
}

/// One is the other, or is somewhere in it.
fn meet(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl Done {
    /// To be made right after the steps, to know what they left behind.
    pub fn new(id: u64, steps: Vec<Step>) -> Self {
        let mark = |step: &Step| Some(Mark::of(&look(results(step)?).ok()??));
        Self {
            id,
            when: SystemTime::now(),
            marks: steps.iter().map(mark).collect(),
            steps,
        }
    }

    fn needs(&self, earlier: &Self) -> bool {
        let old: Vec<_> = earlier.steps.iter().flat_map(touched).collect();
        let mut new = self.steps.iter().flat_map(touched);
        new.any(|new| old.iter().any(|old| meet(old, new)))
    }

    /// Whether it can be taken back by itself. `later` is what was done after
    /// it and still stands. Things can change until it is, so taking it back
    /// must still never write over anything.
    pub fn check<'a>(&self, later: impl IntoIterator<Item = &'a Self>) -> Result<(), Why> {
        if let Some(other) = later.into_iter().find(|l| l.needs(self)) {
            return Err(Why::Later(other.id));
        }
        // What will be there by then, where that is not as it is now.
        let mut then: HashMap<&Path, bool> = HashMap::new();
        for (step, mark) in self.steps.iter().zip(&self.marks).rev() {
            if let Some(path) = results(step) {
                match then.get(path) {
                    Some(true) => {}
                    Some(false) => return Err(Why::Gone),
                    None => check_mark(step, path, *mark)?,
                }
                if matches!(step, Step::Allowed { .. }) {
                    continue;
                }
                then.insert(path, false);
            }
            let back = match step {
                Step::Made(_) | Step::Allowed { .. } => continue,
                Step::Moved { from, .. } => from,
                Step::Trashed(item) => &item.from,
                Step::Emptied { folder, .. } => folder,
            };
            let there = match then.get(back.as_path()) {
                Some(there) => *there,
                None => match look(back) {
                    Ok(None) => false,
                    // A folder that is back already is as good.
                    Ok(Some(now)) => !(matches!(step, Step::Emptied { .. }) && now.is_dir()),
                    Err(_) => return Err(Why::Unknown),
                },
            };
            if there {
                return Err(Why::Taken);
            }
            then.insert(back, true);
        }
        Ok(())
    }
}

fn check_mark(step: &Step, path: &Path, mark: Option<Mark>) -> Result<(), Why> {
    let now = look(path).map_err(|_| Why::Unknown)?.ok_or(Why::Gone)?;
    let (Some(old), now) = (mark, Mark::of(&now)) else {
        return Ok(());
    };
    if (old.file, old.folder) != (now.file, now.folder) {
        return Err(Why::Replaced);
    }
    // Moving something back keeps what was written in it, but something that
    // was made would go to the trash with it.
    if matches!(step, Step::Made(_)) && old != now {
        return Err(Why::Changed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;
    use crate::{
        bulk::rename_all,
        trash::Trash,
        undo::{make_folder, rename, undo},
    };

    struct Place(tempfile::TempDir);

    impl Place {
        fn with(names: &[&str]) -> Self {
            let place = Self(tempfile::tempdir().unwrap());
            for name in names {
                place.write(name, name);
            }
            place
        }

        fn at(&self, name: &str) -> PathBuf {
            self.0.path().join(name)
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.at(name), text).unwrap();
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.at(name)).unwrap()
        }

        fn trash(&self) -> Trash {
            Trash::at(self.at("Trash"))
        }

        fn renamed(&self, id: u64, from: &str, to: &str) -> Done {
            Done::new(id, vec![rename(&self.at(from), to.as_ref()).unwrap()])
        }
    }

    #[test]
    fn an_older_one_can_be_taken_back_by_itself() {
        let place = Place::with(&["a", "b"]);
        let first = place.renamed(1, "a", "x");
        let second = place.renamed(2, "b", "y");
        assert_eq!(first.check([&second]), Ok(()));
        assert!(undo(&first.steps, &place.trash()).is_empty());
        assert_eq!((place.read("a"), place.read("y")), ("a".into(), "b".into()));
        assert_eq!(first.check([&second]), Err(Why::Gone));
    }

    #[test]
    fn what_later_ones_need_stays() {
        let place = Place::with(&["a"]);
        let first = place.renamed(1, "a", "b");
        let second = place.renamed(2, "b", "c");
        assert_eq!(first.check([&second]), Err(Why::Later(2)));
        assert_eq!(second.check([]), Ok(()));
        let folder = Done::new(3, vec![make_folder(&place.at("new")).unwrap()]);
        place.write("new/in", "in");
        let inside = place.renamed(4, "new/in", "inside");
        assert_eq!(folder.check([&inside]), Err(Why::Later(4)));
    }

    #[test]
    fn what_changed_since_is_said() {
        let place = Place::with(&["a", "made"]);
        let moved = place.renamed(1, "a", "b");
        // It would keep this.
        place.write("b", "more in it");
        assert_eq!(moved.check([]), Ok(()));
        place.write("a", "another");
        assert_eq!(moved.check([]), Err(Why::Taken));
        fs::remove_file(place.at("a")).unwrap();
        place.write("other", "another");
        fs::rename(place.at("other"), place.at("b")).unwrap();
        assert_eq!(moved.check([]), Err(Why::Replaced));
        fs::remove_file(place.at("b")).unwrap();
        assert_eq!(moved.check([]), Err(Why::Gone));

        let made = Done::new(2, vec![Step::Made(place.at("made"))]);
        assert_eq!(made.check([]), Ok(()));
        place.write("made", "worked on since");
        assert_eq!(made.check([]), Err(Why::Changed));
    }

    #[test]
    fn the_trash_can_be_emptied_meanwhile() {
        let place = Place::with(&["a"]);
        let trash = place.trash();
        let item = trash.put(&place.at("a")).unwrap();
        let done = Done::new(1, vec![Step::Trashed(item.clone())]);
        assert_eq!(done.check([]), Ok(()));
        trash.erase(&item).unwrap();
        assert_eq!(done.check([]), Err(Why::Gone));
    }

    #[test]
    fn swaps_and_replacing_are_no_clash_with_themselves() {
        let place = Place::with(&["a", "b", "new", "old"]);
        let trash = place.trash();
        let swap = [("a", "b"), ("b", "a")].map(|(x, y)| (place.at(x), place.at(y)));
        let swap = Done::new(1, rename_all(&swap).unwrap());
        assert_eq!(swap.check([]), Ok(()));
        assert!(undo(&swap.steps, &trash).is_empty());
        assert_eq!((place.read("a"), place.read("b")), ("a".into(), "b".into()));

        let old = trash.put(&place.at("old")).unwrap();
        let step = rename(&place.at("new"), "old".as_ref()).unwrap();
        let replaced = Done::new(2, vec![Step::Trashed(old), step]);
        assert_eq!(replaced.check([]), Ok(()));
        assert!(undo(&replaced.steps, &trash).is_empty());
        assert_eq!(
            (place.read("new"), place.read("old")),
            ("new".into(), "old".into())
        );
    }
}
