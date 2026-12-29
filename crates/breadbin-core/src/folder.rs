//! Reading a folder, and putting what is in it in order.

use std::{
    cmp::Ordering, ffi::OsString, fs, io, os::unix::fs::MetadataExt, path::Path, time::SystemTime,
};

use crate::config::{Column, Sort};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: OsString,
    /// A folder, or a link to one.
    pub folder: bool,
    pub link: bool,
    /// A link to nothing.
    pub broken: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub mode: u32,
    pub owner: u32,
}

impl Entry {
    /// `name` is what it is shown as.
    pub fn read(path: &Path, name: OsString) -> io::Result<Self> {
        let own = path.symlink_metadata()?;
        let link = own.is_symlink();
        let there = if link { fs::metadata(path).ok() } else { None };
        let broken = link && there.is_none();
        let found = there.unwrap_or(own);
        Ok(Self {
            folder: found.is_dir(),
            hidden: name.as_encoded_bytes().starts_with(b"."),
            link,
            broken,
            size: if found.is_dir() { 0 } else { found.size() },
            modified: found.modified().ok(),
            created: found.created().ok(),
            mode: found.mode(),
            owner: found.uid(),
            name,
        })
    }

    /// The ending of its name, in small letters.
    pub fn ending(&self) -> String {
        let ending = Path::new(&self.name).extension().filter(|_| !self.folder);
        ending.unwrap_or_default().to_string_lossy().to_lowercase()
    }
}

/// Everything in a folder. What goes away meanwhile is left out.
pub fn read(folder: &Path) -> io::Result<Vec<Entry>> {
    let mut all = Vec::new();
    for entry in fs::read_dir(folder)? {
        match entry.and_then(|e| Entry::read(&e.path(), e.file_name())) {
            Ok(entry) => all.push(entry),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(all)
}

/// How many files are somewhere in a folder, and their size. Links are not
/// followed.
pub fn measure(folder: &Path) -> (u64, u64) {
    let (mut files, mut bytes) = (0, 0);
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.metadata() {
                Ok(found) if found.is_dir() => folders.push(entry.path()),
                Ok(found) => {
                    files += 1;
                    bytes += found.size();
                }
                Err(_) => {}
            }
        }
    }
    (files, bytes)
}

/// Everything below a folder with all these words in its name, in small
/// letters. `found` is told of each, and says whether to go on. Links are not
/// followed.
pub fn search(folder: &Path, words: &[String], hidden: bool, found: &mut dyn FnMut(&Path) -> bool) {
    // Near ones first.
    let mut folders = std::collections::VecDeque::from([folder.to_owned()]);
    while let Some(folder) = folders.pop_front() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if name.starts_with('.') && !hidden {
                continue;
            }
            let path = entry.path();
            if words.iter().all(|w| name.contains(w.as_str())) && !found(&path) {
                return;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                folders.push_back(path);
            }
        }
    }
}

/// Folders in a folder whose names start with this, in any case, in order.
/// Hidden ones only if it starts with a dot. `go_on` says whether anyone still
/// wants to know.
pub fn complete(folder: &Path, start: &str, go_on: &dyn Fn() -> bool) -> Vec<String> {
    let small = start.to_lowercase();
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if !go_on() {
            return Vec::new();
        }
        // One that is not text could not be written either.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let fits = name.to_lowercase().starts_with(&small)
            && (start.starts_with('.') || !name.starts_with('.'));
        let is_folder = || match entry.file_type() {
            Ok(kind) if kind.is_symlink() => entry.path().is_dir(),
            kind => kind.is_ok_and(|k| k.is_dir()),
        };
        if fits && is_folder() {
            found.push(name);
        }
    }
    found.sort_by(|a, b| compare(a, b));
    found
}

/// What all of these start with, in any case, written as in the first.
pub fn common(names: &[String]) -> &str {
    let Some((first, rest)) = names.split_first() else {
        return "";
    };
    let same = |a: char, b: char| a.to_lowercase().eq(b.to_lowercase());
    let mut end = first.len();
    for name in rest {
        let differs = first
            .char_indices()
            .zip(name.chars().map(Some).chain(std::iter::repeat(None)))
            .find(|((_, a), b)| !b.is_some_and(|b| same(*a, b)));
        end = end.min(differs.map_or(first.len(), |((at, _), _)| at));
    }
    &first[..end]
}

/// Compare names as people do: `2` before `10`, and `b` between `A` and `C`.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a, b);
    loop {
        let (Some(p), Some(q)) = (x.chars().next(), y.chars().next()) else {
            // Names that only differ in case or zeros still have an order.
            return x.len().cmp(&y.len()).then_with(|| a.cmp(b));
        };
        let order = if p.is_ascii_digit() && q.is_ascii_digit() {
            let (m, n) = (number(&mut x), number(&mut y));
            m.len().cmp(&n.len()).then_with(|| m.cmp(n))
        } else {
            x = &x[p.len_utf8()..];
            y = &y[q.len_utf8()..];
            p.to_lowercase().cmp(q.to_lowercase())
        };
        if order.is_ne() {
            return order;
        }
    }
}

/// Take the digits off the front, without zeros before them.
fn number<'a>(text: &mut &'a str) -> &'a str {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, rest) = text.split_at(end);
    *text = rest;
    digits.trim_start_matches('0')
}

pub fn sort(entries: &mut [Entry], by: &Sort) {
    let mut keyed: Vec<_> = entries
        .iter()
        .map(|e| (e.name.to_string_lossy().into_owned(), e.ending(), e.clone()))
        .collect();
    keyed.sort_by(|(a_name, a_ending, a), (b_name, b_ending, b)| {
        let order = match by.by {
            Column::Name => Ordering::Equal,
            Column::Size => a.size.cmp(&b.size),
            Column::Kind => a_ending.cmp(b_ending),
            Column::Modified => a.modified.cmp(&b.modified),
            Column::Created => a.created.cmp(&b.created),
            Column::Owner => a.owner.cmp(&b.owner),
            Column::Permissions => (a.mode & 0o7777).cmp(&(b.mode & 0o7777)),
        };
        let names = || compare(a_name, b_name);
        // Equal ones stay from A to Z either way round.
        let order = match (by.by, by.descending) {
            (Column::Name, true) => names().reverse(),
            (_, true) => order.reverse().then_with(names),
            (_, false) => order.then_with(names),
        };
        let folders = b.folder.cmp(&a.folder);
        if by.folders_first {
            folders.then(order)
        } else {
            order
        }
    });
    for (to, (_, _, entry)) in entries.iter_mut().zip(keyed) {
        *to = entry;
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::{ffi::OsStringExt, fs::symlink};

    use super::*;

    #[test]
    fn names_are_in_the_order_people_expect() {
        let wanted = ["a1", "a02", "a2", "a10", "A10b", "B", "c", "\u{e9}"];
        let mut names = wanted;
        names.reverse();
        names.sort_by(|a, b| compare(a, b));
        assert_eq!(names, wanted);
        let long = "9".repeat(60);
        assert_eq!(compare(&long, &format!("1{long}")), Ordering::Less);
        assert_eq!(compare("a", "a"), Ordering::Equal);
        assert_eq!(compare("", "a"), Ordering::Less);
    }

    #[test]
    fn a_folder_is_read_whatever_is_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir(at("folder")).unwrap();
        fs::write(at("b.TXT"), "12345").unwrap();
        fs::write(at(".hidden"), "").unwrap();
        fs::write(dir.path().join(OsString::from_vec(vec![b'x', 0xff])), "1").unwrap();
        symlink("folder", at("to-folder")).unwrap();
        symlink("nothing", at("to-nothing")).unwrap();
        symlink("circle", at("circle")).unwrap();
        let mut all = read(dir.path()).unwrap();
        assert_eq!(all.len(), 7);
        sort(&mut all, &Sort::default());
        let names: Vec<_> = all.iter().map(|e| e.name.to_string_lossy()).collect();
        assert_eq!(names[..4], ["folder", "to-folder", ".hidden", "b.TXT"]);
        let find = |name: &str| all.iter().find(|e| e.name == name).unwrap();
        assert!(find("to-folder").folder && find("to-folder").link);
        assert!(find("to-nothing").broken && find("circle").broken);
        assert!(find(".hidden").hidden);
        assert_eq!(
            (find("b.TXT").size, find("b.TXT").ending()),
            (5, "txt".into())
        );
        assert!(read(&at("missing")).is_err());
    }

    #[test]
    fn searching_goes_below_and_not_in_circles() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir_all(at("a/Summer trip/deep")).unwrap();
        fs::create_dir_all(at(".git/summer trip")).unwrap();
        fs::write(at("a/Summer trip/deep/trip SUMMER.jpg"), "").unwrap();
        symlink("..", at("a/up")).unwrap();
        let find = |hidden, most: usize| {
            let mut all = Vec::new();
            let words = ["trip", "summer"].map(String::from);
            search(dir.path(), &words, hidden, &mut |p| {
                all.push(p.to_owned());
                all.len() < most
            });
            all
        };
        let near = [
            at("a/Summer trip"),
            at("a/Summer trip/deep/trip SUMMER.jpg"),
        ];
        assert_eq!(find(false, 99), near);
        assert_eq!(find(true, 99).len(), 3);
        assert_eq!(find(false, 1).len(), 1);
    }

    #[test]
    fn sorting_backwards_keeps_equal_ones_by_name() {
        let dir = tempfile::tempdir().unwrap();
        for (name, size) in [("a", 1), ("b", 1), ("c", 9)] {
            fs::write(dir.path().join(name), vec![0; size]).unwrap();
        }
        let mut all = read(dir.path()).unwrap();
        let by = Sort {
            by: Column::Size,
            descending: true,
            ..Sort::default()
        };
        sort(&mut all, &by);
        let names: Vec<_> = all.iter().map(|e| e.name.to_str().unwrap()).collect();
        assert_eq!(names, ["c", "a", "b"]);
    }

    #[test]
    fn folders_are_completed() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in [
            "Music",
            "music 10",
            "music 2",
            "Mail",
            ".mine",
            "\u{e9}t\u{e9}",
        ] {
            fs::create_dir(at(name)).unwrap();
        }
        fs::write(at("music.txt"), "").unwrap();
        symlink("Mail", at("mus-link")).unwrap();
        symlink("music.txt", at("mus-file")).unwrap();
        let find = |start| complete(dir.path(), start, &|| true);
        assert_eq!(find("mus"), ["mus-link", "Music", "music 2", "music 10"]);
        assert_eq!(find("MUSIC "), ["music 2", "music 10"]);
        assert_eq!(find("."), [".mine"]);
        assert_eq!(find("\u{c9}"), ["\u{e9}t\u{e9}"]);
        assert!(!find("").contains(&".mine".to_owned()));
        assert!(find("x").is_empty() && complete(&at("none"), "", &|| true).is_empty());
        assert!(complete(dir.path(), "", &|| false).is_empty());
    }

    #[test]
    fn names_have_a_common_start() {
        let start = |names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| (*n).into()).collect();
            common(&names).to_owned()
        };
        assert_eq!(start(&["Documents", "docs"]), "Doc");
        assert_eq!(start(&["a", "abc"]), "a");
        assert_eq!(start(&["abc", "a"]), "a");
        assert_eq!(start(&["\u{e9}t\u{e9}", "\u{c9}tage"]), "\u{e9}t");
        assert_eq!(start(&["only"]), "only");
        assert_eq!(start(&["a", "b"]), "");
        assert_eq!(start(&[]), "");
    }
}
