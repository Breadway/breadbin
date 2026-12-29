//! Names for files: which ones are allowed, and finding a free one.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// The most bytes a name can have on Linux.
const LONGEST: usize = 255;
/// Endings that belong together.
const DOUBLE: [&[u8]; 6] = [
    b".tar.gz",
    b".tar.xz",
    b".tar.zst",
    b".tar.bz2",
    b".tar.lz4",
    b".user.js",
];

pub fn check(name: &OsStr) -> io::Result<()> {
    let bytes = name.as_bytes();
    let why = if bytes.is_empty() {
        "a name cannot be empty"
    } else if bytes == b"." || bytes == b".." {
        "that name means a folder"
    } else if bytes.contains(&b'/') {
        "a name cannot have a / in it"
    } else if bytes.contains(&0) {
        "a name cannot have that character in it"
    } else if bytes.len() > LONGEST {
        "that name is too long"
    } else {
        return Ok(());
    };
    Err(io::Error::new(io::ErrorKind::InvalidInput, why))
}

/// A name in two: what a number goes after, and the ending. Folders have no
/// ending.
fn split(name: &[u8], folder: bool) -> (&[u8], &[u8]) {
    if folder {
        return (name, b"");
    }
    for end in DOUBLE {
        let at = name.len().saturating_sub(end.len());
        if at > 0 && name[at..].eq_ignore_ascii_case(end) {
            return name.split_at(at);
        }
    }
    match name.iter().rposition(|b| *b == b'.') {
        // A dot at the start only hides the file.
        Some(at) if at > 0 && at + 1 < name.len() => name.split_at(at),
        _ => (name, b""),
    }
}

/// The same for a name that is text.
pub fn parts(name: &str, folder: bool) -> (&str, &str) {
    // It is only ever split at a dot, which is never inside a letter.
    name.split_at(split(name.as_bytes(), folder).0.len())
}

/// `report.pdf` as `report (2).pdf`, kept short enough.
fn numbered(name: &OsStr, folder: bool, n: u32) -> OsString {
    let (stem, end) = split(name.as_bytes(), folder);
    let number = format!(" ({n})");
    let end = if end.len() + number.len() < LONGEST {
        end
    } else {
        b""
    };
    let mut room = LONGEST - end.len() - number.len();
    if room < stem.len() {
        // Not in the middle of a letter.
        while room > 0 && stem[room] & 0xC0 == 0x80 {
            room -= 1;
        }
    }
    let stem = &stem[..room.min(stem.len())];
    OsString::from_vec([stem, number.as_bytes(), end].concat())
}

/// A path like `wanted` that nothing has yet. It can be taken by the time it
/// is used, so using it must still fail if it is.
pub fn free(wanted: &Path, folder: bool) -> io::Result<PathBuf> {
    free_beside(wanted, folder, &[])
}

/// The same, and none of those that are about to be made.
pub fn free_beside(wanted: &Path, folder: bool, others: &[PathBuf]) -> io::Result<PathBuf> {
    let name = wanted.file_name().unwrap_or_default();
    for n in 2..100_000 {
        let path = wanted.with_file_name(numbered(name, folder, n));
        if others.contains(&path) {
            continue;
        }
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(e),
            Ok(_) => {}
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// A path as programs hand it to each other.
pub fn to_uri(path: &Path) -> String {
    format!("file://{}", crate::trash::encode(path))
}

pub fn from_uri(uri: &str) -> Option<PathBuf> {
    let path = crate::trash::decode(uri.trim().strip_prefix("file://")?);
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_go_before_the_ending() {
        for (name, folder, wanted) in [
            ("report.pdf", false, "report (2).pdf"),
            ("backup.tar.gz", false, "backup (2).tar.gz"),
            (".bashrc", false, ".bashrc (2)"),
            ("README", false, "README (2)"),
            ("odd.", false, "odd. (2)"),
            ("v1.2", true, "v1.2 (2)"),
        ] {
            assert_eq!(numbered(name.as_ref(), folder, 2), wanted);
        }
    }

    #[test]
    fn uris_go_both_ways() {
        let path = Path::new("/a b/50%\u{e9}\n#");
        assert_eq!(from_uri(&to_uri(path)).as_deref(), Some(path));
        assert_eq!(from_uri("https://bos.dev/a"), None);
        assert_eq!(from_uri("file://relative"), None);
    }

    #[test]
    fn long_names_stay_valid() {
        let long = format!("{}.txt", "é".repeat(125));
        let new = numbered(long.as_ref(), false, 12);
        assert!(new.len() <= LONGEST && check(&new).is_ok());
        assert!(new.to_str().is_some_and(|n| n.ends_with("é (12).txt")));
        let ending = format!("a.{}", "b".repeat(253));
        assert!(numbered(ending.as_ref(), false, 2).len() <= LONGEST);
    }

    #[test]
    fn names_that_mean_something_else_are_refused() {
        for bad in ["", ".", "..", "a/b", "a\0b", &"x".repeat(256)] {
            assert!(check(bad.as_ref()).is_err(), "{bad:?}");
        }
        for good in ["...", " ", "-rf", "a\nb"] {
            assert!(check(good.as_ref()).is_ok(), "{good:?}");
        }
    }
}
