//! Other names for many files at once. All of them get theirs, or none does.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

use crate::{
    disk::{look, parent, refuse, rename_new},
    names,
    transfer::Problem,
    undo::{Step, rename},
};

/// How names are made. The ending of a file always stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// Every one of these becomes `with`. Nothing if it is empty.
    pub find: String,
    pub with: String,
    /// `{name}` is the name after that, `{n}` a number, with zeros before it
    /// if there are more, as in `{nnn}`, and `{date}` when it last changed.
    pub pattern: String,
    /// What the numbers start with.
    pub first: u64,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            find: String::new(),
            with: String::new(),
            pattern: "{name}".into(),
            first: 1,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Old {
    pub path: PathBuf,
    pub folder: bool,
    /// As it is to be written, such as `2026-12-30`.
    pub date: String,
}

impl Rule {
    /// The new name of each, or why it cannot have one.
    pub fn names(&self, all: &[Old]) -> Vec<Result<OsString, String>> {
        let one = |(n, old): (usize, &Old)| {
            let name = old.path.file_name().unwrap_or_default();
            // Letters that cannot be read would be lost.
            let name = name.to_str().ok_or("its name is not text")?;
            let (stem, end) = names::parts(name, old.folder);
            let stem = if self.find.is_empty() {
                stem.to_owned()
            } else {
                stem.replace(&self.find, &self.with)
            };
            let number = self.first.saturating_add(n as u64);
            let new = fill(&self.pattern, &stem, number, &old.date) + end;
            names::check(new.as_ref()).map_err(|e| e.to_string())?;
            Ok(new.into())
        };
        all.iter().enumerate().map(one).collect()
    }
}

/// Only what is in the pattern is looked at, so a name with braces is safe.
fn fill(pattern: &str, stem: &str, number: u64, date: &str) -> String {
    let (mut out, mut rest) = (String::new(), pattern);
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let word = rest.find('}').map(|end| &rest[1..end]);
        match word {
            Some("name") => out.push_str(stem),
            Some("date") => out.push_str(date),
            Some(n) if !n.is_empty() && n.len() < 20 && n.bytes().all(|b| b == b'n') => {
                out.push_str(&format!("{number:0width$}", width = n.len()));
            }
            _ => {
                out.push('{');
                rest = &rest[1..];
                continue;
            }
        }
        rest = &rest[word.map_or(1, |w| w.len() + 2)..];
    }
    out + rest
}

/// What is in the way of each new path, if anything is.
pub fn clashes(pairs: &[(PathBuf, PathBuf)]) -> Vec<Option<&'static str>> {
    let mut wanted: HashMap<&Path, usize> = HashMap::new();
    for (_, to) in pairs {
        *wanted.entry(to).or_default() += 1;
    }
    let leaving: HashSet<&Path> = pairs.iter().map(|(from, _)| from.as_path()).collect();
    let one = |(from, to): &(PathBuf, PathBuf)| {
        if wanted[to.as_path()] > 1 {
            Some("more than one would have that name")
        } else if from != to && !leaving.contains(to.as_path()) && is_taken(from, to) {
            Some("something with that name is already there")
        } else {
            None
        }
    };
    pairs.iter().map(one).collect()
}

fn is_taken(from: &Path, to: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |path| look(path).ok().flatten().map(|m| (m.dev(), m.ino()));
    // Where A and a are the same name, it is only in its own way.
    let same_name = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
    id(to).is_some_and(|there| !(same_name && id(from) == Some(there)))
}

/// Rename each to a new path in its own folder. After a mistake, those that
/// had their new name get the old one back.
pub fn rename_all(pairs: &[(PathBuf, PathBuf)]) -> Result<Vec<Step>, Vec<Problem>> {
    let fail = |path: &Path, error| Err(vec![Problem::new(path, error)]);
    for ((from, to), clash) in pairs.iter().zip(clashes(pairs)) {
        if let Some(why) = clash {
            return fail(from, refuse(why));
        }
        if from.parent() != to.parent() {
            return fail(from, refuse("that is in another folder"));
        }
        match look(from) {
            Ok(Some(_)) => {}
            Ok(None) => return fail(from, io::ErrorKind::NotFound.into()),
            Err(error) => return fail(from, error),
        }
    }
    let mut left: Vec<_> = pairs.iter().filter(|(a, b)| a != b).cloned().collect();
    let mut steps = Vec::new();
    while !left.is_empty() {
        let taken: HashSet<PathBuf> = left.iter().map(|(from, _)| from.clone()).collect();
        let (free, waiting): (Vec<_>, Vec<_>) =
            left.into_iter().partition(|(_, to)| !taken.contains(to));
        left = waiting;
        let done = if free.is_empty() {
            // They wait for each other, so one goes aside. If everything ends
            // here, it still has a name that can be seen.
            let from = left[0].0.clone();
            let aside = step_aside(&from);
            aside.map(|(step, to)| {
                left[0].0 = to;
                steps.push(step);
            })
        } else {
            free.iter().try_for_each(|(from, to)| {
                let name = to.file_name().unwrap_or_default();
                steps.push(rename(from, name).map_err(|e| (from.clone(), e))?);
                Ok(())
            })
        };
        if let Err((path, error)) = done {
            let mut problems = vec![Problem::new(&path, error)];
            problems.extend(go_back(&steps));
            return Err(problems);
        }
    }
    Ok(steps)
}

fn step_aside(from: &Path) -> Result<(Step, PathBuf), (PathBuf, io::Error)> {
    let work = || {
        parent(from)?;
        let to = names::free(from, from.is_dir())?;
        rename_new(from, &to)?;
        let step = Step::Moved {
            from: from.to_owned(),
            to: to.clone(),
        };
        Ok((step, to))
    };
    work().map_err(|e| (from.to_owned(), e))
}

fn go_back(steps: &[Step]) -> Vec<Problem> {
    let mut problems = Vec::new();
    for step in steps.iter().rev() {
        if let Step::Moved { from, to } = step
            && let Err(error) = rename(to, from.file_name().unwrap_or_default())
        {
            problems.push(Problem::new(to, error));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt};

    use super::*;

    fn old(name: &str) -> Old {
        Old {
            path: Path::new("/x").join(name),
            folder: false,
            date: "2026-12-30".into(),
        }
    }

    fn named(rule: &Rule, names: &[&str]) -> Vec<String> {
        let all: Vec<_> = names.iter().map(|n| old(n)).collect();
        let new = rule.names(&all).into_iter();
        new.map(|n| n.unwrap().into_string().unwrap()).collect()
    }

    fn rule(find: &str, with: &str, pattern: &str) -> Rule {
        Rule {
            find: find.into(),
            with: with.into(),
            pattern: pattern.into(),
            first: 9,
        }
    }

    #[test]
    fn names_are_made() {
        let all = ["IMG_1.jpg", "IMG_2.tar.gz"];
        assert_eq!(named(&Rule::default(), &all), all);
        let new = named(&rule("IMG_", "trip ", "{name}"), &all);
        assert_eq!(new, ["trip 1.jpg", "trip 2.tar.gz"]);
        let new = named(&rule("", "", "{date} {nnn}"), &all);
        assert_eq!(new, ["2026-12-30 009.jpg", "2026-12-30 010.tar.gz"]);
        // Only the name is searched, and what is put in is not a pattern.
        assert_eq!(named(&rule("jpg", "x", "{name}"), &["a.jpg"]), ["a.jpg"]);
        assert_eq!(named(&rule("a", "{n}", "{name}"), &["a.b"]), ["{n}.b"]);
        assert_eq!(named(&rule("", "", "{x} {n} {"), &["a"]), ["{x} 9 {"]);
        assert_eq!(named(&rule("", "", "\u{e9}{{n}}"), &["a"]), ["\u{e9}{9}"]);
    }

    #[test]
    fn names_that_cannot_be_are_said() {
        let bad = |rule: &Rule, old: Old| rule.names(&[old])[0].is_err();
        assert!(bad(&rule("a", "b/c", "{name}"), old("a")));
        assert!(bad(&rule("a", "", "{name}"), old("a")));
        let mut odd = old("a");
        odd.path = Path::new("/x").join(OsStr::from_bytes(b"\xff"));
        assert!(bad(&Rule::default(), odd));
    }

    struct Folder(tempfile::TempDir);

    impl Folder {
        fn with(names: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            for name in names {
                fs::write(dir.path().join(name), name).unwrap();
            }
            Self(dir)
        }

        fn pairs(&self, all: &[(&str, &str)]) -> Vec<(PathBuf, PathBuf)> {
            let at = |name: &str| self.0.path().join(name);
            all.iter().map(|(a, b)| (at(a), at(b))).collect()
        }

        /// Each name, and what it was called when it was made.
        fn now(&self) -> Vec<(String, String)> {
            let mut all: Vec<_> = fs::read_dir(self.0.path())
                .unwrap()
                .map(|e| e.unwrap())
                .map(|e| {
                    let name = e.file_name().into_string().unwrap();
                    (name, fs::read_to_string(e.path()).unwrap())
                })
                .collect();
            all.sort();
            all
        }
    }

    fn is(all: &[(&str, &str)]) -> Vec<(String, String)> {
        all.iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect()
    }

    #[test]
    fn chains_and_swaps_work_and_can_be_undone() {
        let dir = Folder::with(&["1", "2", "3", "a", "b", "c", "d", "e"]);
        let before = dir.now();
        let pairs = dir.pairs(&[
            ("1", "2"),
            ("2", "3"),
            ("3", "4"),
            ("a", "b"),
            ("b", "a"),
            ("c", "d"),
            ("d", "e"),
            ("e", "c"),
        ]);
        let steps = rename_all(&pairs).unwrap();
        let wanted = [
            ("2", "1"),
            ("3", "2"),
            ("4", "3"),
            ("a", "b"),
            ("b", "a"),
            ("c", "e"),
            ("d", "c"),
            ("e", "d"),
        ];
        assert_eq!(dir.now(), is(&wanted));
        assert!(go_back(&steps).is_empty());
        assert_eq!(dir.now(), before);
    }

    #[test]
    fn nothing_is_written_over() {
        let dir = Folder::with(&["a", "b", "c"]);
        let before = dir.now();
        for bad in [
            &[("a", "c")][..],
            &[("a", "x"), ("b", "x")],
            &[("a", "b"), ("b", "b")],
            &[("a", "x"), ("none", "y")],
            &[("a", "x"), ("b", "in/y")],
        ] {
            assert!(rename_all(&dir.pairs(bad)).is_err(), "{bad:?}");
            assert_eq!(dir.now(), before, "{bad:?}");
        }
        assert!(rename_all(&dir.pairs(&[("a", "a")])).unwrap().is_empty());
    }

    #[test]
    fn a_mistake_half_way_takes_the_rest_back() {
        let dir = Folder::with(&["a", "b", "c"]);
        let before = dir.now();
        let long = "x".repeat(300);
        let pairs = dir.pairs(&[("a", "b"), ("b", "y"), ("c", &long)]);
        assert!(rename_all(&pairs).is_err());
        assert_eq!(dir.now(), before);
    }
}
