//! Finds this program's own path so it can start another copy of itself.

use std::{
    env, io,
    path::{Path, PathBuf},
};

/// The path of the running program, also after an update replaced its file.
///
/// On Linux, replacing an executable leaves `/proc/self/exe` pointing at the
/// old file with " (deleted)" added to its path. Starting a child from that
/// path fails with ENOENT. The replacement at the same path is the installed
/// program and is what should run; if it is not there, keep the path as it is
/// so the failed start is still reported.
pub fn current_exe() -> io::Result<PathBuf> {
    let exe = env::current_exe()?;
    if exe.exists() {
        return Ok(exe);
    }
    Ok(replaced(&exe).filter(|path| path.is_file()).unwrap_or(exe))
}

#[cfg(unix)]
fn replaced(exe: &Path) -> Option<PathBuf> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let stem = exe.as_os_str().as_bytes().strip_suffix(b" (deleted)")?;
    Some(PathBuf::from(OsStr::from_bytes(stem)))
}

#[cfg(not(unix))]
fn replaced(_exe: &Path) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_mark_is_only_removed_from_a_path_with_it() {
        assert_eq!(
            replaced(Path::new("/opt/breadbin (deleted)")),
            Some(PathBuf::from("/opt/breadbin"))
        );
        assert_eq!(replaced(Path::new("/opt/breadbin")), None);
        assert_eq!(
            replaced(Path::new("/opt/breadbin (deleted) (deleted)")),
            Some(PathBuf::from("/opt/breadbin (deleted)"))
        );
    }
}
