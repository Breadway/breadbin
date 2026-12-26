//! Small careful steps on the file system.

use std::{
    fs::{self, File, Metadata},
    io,
    os::unix::{
        ffi::OsStringExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use rustix::{
    fs::{CWD, RenameFlags, renameat_with},
    io::Errno,
};

pub fn refuse(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

/// `None` if there is nothing, and a link is never followed.
pub fn look(path: &Path) -> io::Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn parent(path: &Path) -> io::Result<&Path> {
    match path.parent() {
        Some(p) if p.as_os_str().is_empty() => Ok(Path::new(".")),
        Some(p) => Ok(p),
        None => Err(refuse("that is the whole disk")),
    }
}

/// Rename, and fail if the new name is taken.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // Some network and phone file systems cannot do both in one step.
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
            if look(to)?.is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        Err(e) => Err(e.into()),
    }
}

/// Whether two paths lead to the same place, by the names in them.
pub fn same_place(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(
        a.file_name() == b.file_name()
            && parent(a)?.canonicalize()? == parent(b)?.canonicalize()?,
    )
}

/// Whether `path` is `folder`, or somewhere in it.
pub fn is_within(path: &Path, folder: &Path) -> io::Result<bool> {
    let Some(folder) = look(folder)?.filter(Metadata::is_dir) else {
        return Ok(false);
    };
    let same = |m: Metadata| (m.dev(), m.ino()) == (folder.dev(), folder.ino());
    let path = path.canonicalize()?;
    for part in path.ancestors() {
        if same(part.symlink_metadata()?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What a file was like, to tell whether it has changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    changed: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(m: &Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            size: m.size(),
            changed: (m.mtime(), m.mtime_nsec()),
        }
    }
}

/// A hidden name in a folder, for something that is not whole yet.
pub fn part_in(folder: &Path) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    folder.join(format!(".breadbin-{}-{n}.part", std::process::id()))
}

/// Remove an unfinished copy of ours.
pub fn discard(part: &Path) {
    fn open_up(folder: &Path) {
        let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                open_up(&entry.path());
            }
        }
    }
    match look(part) {
        Ok(Some(m)) if m.is_dir() => {
            // It may already be as closed as the folder it is a copy of.
            open_up(part);
            let _ = fs::remove_dir_all(part);
        }
        Ok(Some(_)) => {
            let _ = fs::remove_file(part);
        }
        _ => {}
    }
}

/// Wait until everything written near `path` is really on the disk.
pub fn settle(path: &Path) -> io::Result<()> {
    Ok(rustix::fs::syncfs(File::open(path)?)?)
}

/// How many bytes still fit where `path` is.
pub fn room(path: &Path) -> io::Result<u64> {
    let v = rustix::fs::statvfs(path)?;
    Ok(v.f_bavail.saturating_mul(v.f_frsize))
}

/// Every folder that another file system is attached to.
pub fn mounts() -> Vec<PathBuf> {
    let text = fs::read("/proc/self/mountinfo").unwrap_or_default();
    let lines = text.split(|b| *b == b'\n');
    let place = |line: &[u8]| {
        let field = line.split(|b| *b == b' ').nth(4)?;
        Some(PathBuf::from(std::ffi::OsString::from_vec(unescape(field))))
    };
    lines.filter_map(place).collect()
}

/// Spaces and the like are written as `\040` there.
fn unescape(field: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&byte, after)) = rest.split_first() {
        let code = after.get(..3).filter(|_| byte == b'\\');
        let code = code.and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 8).ok());
        out.push(code.unwrap_or(byte));
        rest = if code.is_some() { &after[3..] } else { after };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_names_are_read() {
        assert_eq!(unescape(br"/run/My\040disk\134"), br"/run/My disk\");
        assert_eq!(unescape(br"/a\9zz"), br"/a\9zz");
        assert!(mounts().contains(&PathBuf::from("/")));
    }

    #[test]
    fn a_taken_name_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let error = rename_new(&a, &b).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"b");
    }
}
