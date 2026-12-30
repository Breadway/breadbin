//! What takes up the room in a folder.

use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, Metadata},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Something in the folder, with everything below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: OsString,
    pub folder: bool,
    /// The room it takes on the disk, which is not the length of its files.
    pub bytes: u64,
    pub files: u64,
    /// Folders in it that could not be read, so that there may be more.
    pub unread: u64,
    /// Another disk is attached there, which takes no room on this one.
    pub other_disk: bool,
}

/// Files with several names, which only take their room once.
type Known = HashSet<(u64, u64)>;

fn room(found: &Metadata, known: &mut Known) -> u64 {
    let again = !found.is_dir() && found.nlink() > 1 && !known.insert((found.dev(), found.ino()));
    if again { 0 } else { found.blocks() * 512 }
}

/// Count everything in a folder. `tell` hears of each part as it grows, and
/// whether it is done, and says whether to go on. Links are not followed.
pub fn count(folder: &Path, tell: &mut dyn FnMut(&Part, bool) -> bool) -> io::Result<()> {
    let disk = folder.metadata()?.dev();
    let mut known = Known::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        // It can have gone meanwhile.
        let Ok(found) = entry.metadata() else {
            continue;
        };
        let mut part = Part {
            name: entry.file_name(),
            folder: found.is_dir(),
            bytes: 0,
            files: u64::from(!found.is_dir()),
            unread: 0,
            other_disk: found.dev() != disk,
        };
        if !part.other_disk {
            part.bytes = room(&found, &mut known);
            if part.folder && !below(&entry.path(), disk, &mut part, &mut known, tell) {
                return Ok(());
            }
        }
        if !tell(&part, true) {
            return Ok(());
        }
    }
    Ok(())
}

/// False if nobody wants to know any more.
fn below(
    folder: &Path,
    disk: u64,
    part: &mut Part,
    known: &mut Known,
    tell: &mut dyn FnMut(&Part, bool) -> bool,
) -> bool {
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        if !tell(part, false) {
            return false;
        }
        let Ok(all) = fs::read_dir(&folder) else {
            part.unread += 1;
            continue;
        };
        for entry in all.flatten() {
            let Ok(found) = entry.metadata() else {
                continue;
            };
            if found.dev() != disk {
                continue;
            }
            part.bytes += room(&found, known);
            if found.is_dir() {
                folders.push(entry.path());
            } else {
                part.files += 1;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, os::unix::fs::symlink};

    use super::*;

    fn all(folder: &Path) -> BTreeMap<String, Part> {
        let mut all = BTreeMap::new();
        count(folder, &mut |part, done| {
            if done {
                all.insert(part.name.to_string_lossy().into_owned(), part.clone());
            }
            true
        })
        .unwrap();
        all
    }

    #[test]
    fn room_is_counted_once_and_links_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir_all(at("big/deep")).unwrap();
        fs::create_dir(at("same")).unwrap();
        fs::write(at("big/deep/file"), vec![1; 1 << 20]).unwrap();
        fs::hard_link(at("big/deep/file"), at("same/file")).unwrap();
        fs::hard_link(at("big/deep/file"), at("big/again")).unwrap();
        symlink(at("big"), at("link")).unwrap();
        symlink("..", at("big/deep/up")).unwrap();
        let found = all(dir.path());
        assert_eq!(found.len(), 3);
        // Whichever of the two is read first has it.
        let both = found["big"].bytes + found["same"].bytes;
        assert!(((1 << 20)..(1 << 20) + (1 << 17)).contains(&both), "{both}");
        assert_eq!((found["big"].files, found["same"].files), (3, 1));
        assert!(!found["link"].folder && found["link"].bytes < 1 << 16);
    }

    #[test]
    fn holes_take_no_room() {
        let dir = tempfile::tempdir().unwrap();
        let file = fs::File::create(dir.path().join("holes")).unwrap();
        file.set_len(1 << 30).unwrap();
        assert!(all(dir.path())["holes"].bytes < 1 << 20);
    }

    #[test]
    fn it_can_be_stopped() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..5 {
            fs::create_dir_all(dir.path().join(format!("{n}/in"))).unwrap();
        }
        let mut told = 0;
        count(dir.path(), &mut |_, _| {
            told += 1;
            told < 3
        })
        .unwrap();
        assert_eq!(told, 3);
        assert!(count(&dir.path().join("none"), &mut |_, _| true).is_err());
    }
}
