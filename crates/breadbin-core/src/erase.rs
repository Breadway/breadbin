//! Removing things for good.

use std::{env, fs, io, os::unix::fs::MetadataExt, path::Path};

use crate::disk::{self, refuse};

/// Refuses the home folder and whatever it is in, which nobody means.
pub fn check_harmless(path: &Path) -> io::Result<()> {
    let home = env::var_os("HOME").unwrap_or_default();
    let home = Path::new(&home);
    if path.parent().is_none()
        || (home.is_absolute() && disk::is_within(home, path).unwrap_or(false))
    {
        return Err(refuse("your home folder is in there"));
    }
    Ok(())
}

/// Refuses a folder that another disk is attached in.
fn check_one_disk(folder: &Path, dev: u64) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let found = path.symlink_metadata()?;
        if found.dev() != dev {
            return Err(refuse("another disk is attached in there"));
        }
        if found.is_dir() {
            check_one_disk(&path, dev)?;
        }
    }
    Ok(())
}

/// Remove something for good. Links are removed, never followed. This cannot
/// be undone, so ask first.
pub fn erase(path: &Path) -> io::Result<()> {
    check_harmless(path)?;
    let found = path.symlink_metadata()?;
    if !found.is_dir() {
        return fs::remove_file(path);
    }
    let around = disk::parent(path)?.metadata()?;
    if around.dev() != found.dev() {
        return Err(refuse("that is a disk of its own"));
    }
    check_one_disk(path, found.dev())?;
    fs::remove_dir_all(path)
}
