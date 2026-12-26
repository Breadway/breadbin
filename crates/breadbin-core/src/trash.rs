//! The trash that every desktop shares, as freedesktop.org describes it.

use std::{
    env,
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write as _},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

use chrono::{Local, NaiveDateTime};

use crate::{
    disk::{self, look, refuse, rename_new},
    erase, names,
};

const WHEN: &str = "%Y-%m-%dT%H:%M:%S";

#[derive(Debug, Clone)]
pub struct Trash {
    /// The one in the home folder.
    home: PathBuf,
    /// Folders that count as the top of a disk, though none is attached there.
    tops: Vec<PathBuf>,
}

/// Something in the trash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Where it is now.
    pub file: PathBuf,
    info: PathBuf,
    /// Where it was.
    pub from: PathBuf,
    pub when: Option<NaiveDateTime>,
}

pub(crate) fn encode(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub(crate) fn decode(text: &str) -> PathBuf {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        let code = after.get(..2).filter(|_| b == b'%');
        let code = code.and_then(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok());
        out.push(code.unwrap_or(b));
        rest = if code.is_some() { &after[2..] } else { after };
    }
    PathBuf::from(OsString::from_vec(out))
}

fn private(folder: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

impl Trash {
    /// The user's own.
    pub fn new() -> io::Result<Self> {
        let absolute = |name| {
            env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let data = absolute("XDG_DATA_HOME");
        let data = data.or_else(|| Some(absolute("HOME")?.join(".local/share")));
        let data = data.ok_or_else(|| refuse("there is no home folder"))?;
        Ok(Self::at(data.join("Trash")))
    }

    pub fn at(home: PathBuf) -> Self {
        Self {
            home,
            tops: Vec::new(),
        }
    }

    /// Keep a trash in this folder too, for what is below it.
    pub fn with_top(mut self, top: PathBuf) -> Self {
        self.tops.push(top);
        self
    }

    /// The trash for something, and the folder its paths are measured from.
    /// It has to be on the same disk, or trashing would mean copying.
    fn for_path(&self, path: &Path) -> io::Result<(PathBuf, Option<PathBuf>)> {
        private(&self.home)?;
        let folder = disk::parent(path)?.canonicalize()?;
        let dev = folder.metadata()?.dev();
        if dev == self.home.metadata()?.dev() {
            return Ok((self.home.clone(), None));
        }
        let chosen = self.tops.iter().find(|t| folder.starts_with(t));
        let top = match chosen {
            Some(top) => top.clone(),
            None => top_of(&folder, dev)?,
        };
        let user = rustix::process::getuid().as_raw();
        let shared = top.join(".Trash");
        // Only as the rules want it, or others could put a trap there.
        let sound = |m: fs::Metadata| m.is_dir() && m.mode() & 0o1000 != 0;
        if look(&shared)?.is_some_and(sound) {
            let mine = shared.join(user.to_string());
            if private(&mine).is_ok() && is_mine(&mine) {
                return Ok((mine, Some(top)));
            }
        }
        let mine = top.join(format!(".Trash-{user}"));
        private(&mine)?;
        if !is_mine(&mine) {
            return Err(refuse("the trash on this disk belongs to someone else"));
        }
        Ok((mine, Some(top)))
    }

    /// Put something in the trash. It stays where it is if that fails.
    pub fn put(&self, path: &Path) -> io::Result<Item> {
        let name = path
            .file_name()
            .ok_or_else(|| refuse("that is the whole disk"))?;
        let from = disk::parent(path)?.canonicalize()?.join(name);
        erase::check_harmless(&from)?;
        let (trash, top) = self.for_path(&from)?;
        if disk::is_within(&trash, &from)? || from.starts_with(&trash) {
            return Err(refuse("that is the trash"));
        }
        let (files, infos) = (trash.join("files"), trash.join("info"));
        private(&files)?;
        private(&infos)?;
        let kept = match &top {
            Some(top) => from.strip_prefix(top).unwrap_or(&from),
            None => &from,
        };
        let now = Local::now().naive_local();
        let text = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode(kept),
            now.format(WHEN)
        );
        let folder = from.symlink_metadata()?.is_dir();
        let mut wanted = files.join(shorter(name));
        loop {
            let name = wanted.file_name().unwrap_or_default().to_owned();
            let info = infos.join(with_info(&name));
            // Making this first is what claims the name.
            let mut new = OpenOptions::new();
            match new.write(true).create_new(true).mode(0o600).open(&info) {
                Ok(mut out) => {
                    let done = out
                        .write_all(text.as_bytes())
                        .and_then(|()| rename_new(&from, &wanted));
                    match done {
                        Ok(()) => {
                            return Ok(Item {
                                file: wanted,
                                info,
                                from,
                                when: Some(now),
                            });
                        }
                        Err(e) => {
                            let _ = fs::remove_file(&info);
                            if e.kind() != io::ErrorKind::AlreadyExists {
                                return Err(e);
                            }
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            wanted = next_free(&files, &infos, &wanted, folder)?;
        }
    }

    /// Put something back where it was, or at `to`. Fails if that is taken.
    pub fn restore(&self, item: &Item, to: Option<&Path>) -> io::Result<PathBuf> {
        let to = to.unwrap_or(&item.from);
        fs::create_dir_all(disk::parent(to)?)?;
        rename_new(&item.file, to)?;
        let _ = fs::remove_file(&item.info);
        Ok(to.to_owned())
    }

    /// Everything in the trash, on every disk, newest first.
    pub fn list(&self) -> Vec<Item> {
        let user = rustix::process::getuid().as_raw();
        let mut places = vec![(self.home.clone(), None)];
        for top in disk::mounts().into_iter().chain(self.tops.clone()) {
            for mine in [format!(".Trash/{user}"), format!(".Trash-{user}")] {
                places.push((top.join(mine), Some(top.clone())));
            }
        }
        let mut all = Vec::new();
        for (trash, top) in places {
            for entry in fs::read_dir(trash.join("info"))
                .into_iter()
                .flatten()
                .flatten()
            {
                all.extend(read(&trash, top.as_deref(), &entry.path()));
            }
        }
        all.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| a.file.cmp(&b.file)));
        all.dedup_by(|a, b| a.file == b.file);
        all
    }

    /// Remove something in the trash for good.
    pub fn erase(&self, item: &Item) -> io::Result<()> {
        erase::erase(&item.file)?;
        fs::remove_file(&item.info)
    }
}

/// Where the disk that has this folder is attached.
fn top_of(folder: &Path, dev: u64) -> io::Result<PathBuf> {
    let mut top = folder;
    while let Some(up) = top.parent() {
        if up.metadata()?.dev() != dev {
            break;
        }
        top = up;
    }
    // Nobody would look for a trash anywhere else.
    if !disk::mounts().iter().any(|m| m == top) {
        return Err(refuse("there is no trash for this place"));
    }
    Ok(top.to_owned())
}

fn is_mine(folder: &Path) -> bool {
    let user = rustix::process::getuid().as_raw();
    matches!(look(folder), Ok(Some(m)) if m.is_dir() && m.uid() == user)
}

fn with_info(name: &OsStr) -> OsString {
    let mut name = name.to_owned();
    name.push(".trashinfo");
    name
}

/// Room for the ending of the info file.
fn shorter(name: &OsStr) -> OsString {
    let mut end = 230.min(name.len());
    while end > 0 && end < name.len() && name.as_bytes()[end] & 0xC0 == 0x80 {
        end -= 1;
    }
    OsString::from_vec(name.as_bytes()[..end].to_vec())
}

fn next_free(files: &Path, infos: &Path, now: &Path, folder: bool) -> io::Result<PathBuf> {
    let mut path = names::free(now, folder)?;
    while look(&infos.join(with_info(path.file_name().unwrap_or_default())))?.is_some() {
        path = names::free(&path, folder)?;
    }
    Ok(files.join(path.file_name().unwrap_or_default()))
}

fn read(trash: &Path, top: Option<&Path>, info: &Path) -> Option<Item> {
    let name = info.file_name()?.as_bytes().strip_suffix(b".trashinfo")?;
    let file = trash.join("files").join(OsStr::from_bytes(name));
    look(&file).ok()??;
    let text = fs::read_to_string(info).ok()?;
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
    };
    let path = decode(value("Path")?);
    // Another program's file must not lead out of the disk it is on.
    let up = path
        .components()
        .any(|c| c == std::path::Component::ParentDir);
    let from = match top {
        Some(top) if !up => top.join(path),
        None if path.is_absolute() && !up => path,
        _ => return None,
    };
    let when = value("DeletionDate").and_then(|d| NaiveDateTime::parse_from_str(d, WHEN).ok());
    Some(Item {
        file,
        info: info.to_owned(),
        from,
        when,
    })
}
