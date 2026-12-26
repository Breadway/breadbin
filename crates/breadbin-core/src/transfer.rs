//! Copying and moving.

use std::{
    fs::{self, File, FileTimes, Metadata, OpenOptions, Permissions},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::{
        DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink,
    },
    path::{Path, PathBuf},
};

use rustix::fs::{AtFlags, CWD, FileType, Mode, Timespec, Timestamps, XattrFlags};

use crate::{
    disk::{self, Stamp, discard, look, part_in, refuse, rename_new},
    names,
    trash::Trash,
    undo::Step,
};

/// How much is copied before looking up.
const CHUNK: u64 = 8 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Copy,
    Move,
}

/// Something with the wanted name is there already.
#[derive(Debug, Clone)]
pub struct Clash {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Both are folders, so they can be merged.
    pub folders: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Skip,
    /// The one that is there goes to the trash.
    Replace,
    /// The new one gets a number.
    KeepBoth,
    /// Put what is in one folder in the other.
    Merge,
    Stop,
}

/// What to do about something that went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    Retry,
    Skip,
    Stop,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub bytes: u64,
    pub all_bytes: u64,
    pub files: u64,
    pub all_files: u64,
}

/// Whoever is waiting for it. Everything has a careful default.
pub trait Watcher {
    fn progress(&mut self, _: Progress) {}

    fn cancelled(&mut self) -> bool {
        false
    }

    fn clash(&mut self, _: &Clash) -> Answer {
        Answer::Skip
    }

    fn trouble(&mut self, _: &Path, _: &io::Error) -> Trouble {
        Trouble::Stop
    }
}

#[derive(Debug)]
pub struct Problem {
    pub path: PathBuf,
    pub error: io::Error,
}

impl Problem {
    pub fn new(path: &Path, error: io::Error) -> Self {
        Self {
            path: path.to_owned(),
            error,
        }
    }
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// For [`crate::undo`].
    pub steps: Vec<Step>,
    pub problems: Vec<Problem>,
    /// It was cancelled, or gave up. What was done before that stays.
    pub stopped: bool,
}

enum Fault {
    Stopped,
    At(PathBuf, io::Error),
}

type Tried<T = ()> = Result<T, Fault>;

trait At<T> {
    fn at(self, path: &Path) -> Tried<T>;
}

impl<T, E: Into<io::Error>> At<T> for Result<T, E> {
    fn at(self, path: &Path) -> Tried<T> {
        self.map_err(|e| Fault::At(path.to_owned(), e.into()))
    }
}

struct Job<'a> {
    kind: Kind,
    trash: &'a Trash,
    watcher: &'a mut dyn Watcher,
    progress: Progress,
    out: Outcome,
}

/// Copy or move things into a folder.
pub fn transfer(
    kind: Kind,
    sources: &[PathBuf],
    into: &Path,
    trash: &Trash,
    watcher: &mut dyn Watcher,
) -> Outcome {
    let mut job = Job::new(kind, trash, watcher);
    if job.prepare(sources, into).is_ok() {
        for from in sources {
            let placed = match from.file_name() {
                Some(name) => job.place(from, &into.join(name)),
                None => job.patiently(|_| Err(refuse("that has no name of its own")).at(from)),
            };
            if placed.is_err() {
                break;
            }
        }
    }
    job.finish(into)
}

/// Copy or move one thing to exactly this path.
pub fn put_at(
    kind: Kind,
    from: &Path,
    to: &Path,
    trash: &Trash,
    watcher: &mut dyn Watcher,
) -> Outcome {
    let mut job = Job::new(kind, trash, watcher);
    let into = to.parent().unwrap_or(to);
    if job.prepare(&[from.to_owned()], into).is_ok() {
        let _ = job.place(from, to);
    }
    job.finish(into)
}

impl<'a> Job<'a> {
    fn new(kind: Kind, trash: &'a Trash, watcher: &'a mut dyn Watcher) -> Self {
        Self {
            kind,
            trash,
            watcher,
            progress: Progress::default(),
            out: Outcome::default(),
        }
    }

    fn finish(mut self, into: &Path) -> Outcome {
        // A stick may be pulled out as soon as this says it is done.
        if self.kind == Kind::Copy
            && !self.out.steps.is_empty()
            && let Err(error) = disk::settle(into)
        {
            self.out.problems.push(Problem::new(into, error));
        }
        self.out
    }

    /// Do something again, or leave it, as whoever is watching says.
    fn patiently(&mut self, mut work: impl FnMut(&mut Self) -> Tried) -> Tried {
        loop {
            let before = self.progress;
            let (path, error) = match work(self) {
                Err(Fault::At(path, error)) => (path, error),
                other => return other,
            };
            self.progress = before;
            let answer = self.watcher.trouble(&path, &error);
            if answer == Trouble::Retry {
                self.look_up()?;
                continue;
            }
            self.out.problems.push(Problem { path, error });
            if answer == Trouble::Skip {
                return Ok(());
            }
            self.out.stopped = true;
            return Err(Fault::Stopped);
        }
    }

    fn look_up(&mut self) -> Tried {
        self.watcher.progress(self.progress);
        if self.watcher.cancelled() {
            self.out.stopped = true;
            return Err(Fault::Stopped);
        }
        Ok(())
    }

    /// Count what there is to do, and see whether it fits.
    fn prepare(&mut self, sources: &[PathBuf], into: &Path) -> Tried {
        self.patiently(|job| {
            let there = into.metadata().at(into)?;
            if !there.is_dir() {
                return Err(refuse("that is not a folder")).at(into);
            }
            let (mut all, mut arriving) = (Progress::default(), 0);
            for from in sources {
                let Some(found) = look(from).at(from)? else {
                    continue;
                };
                let far = found.dev() != there.dev();
                if job.kind == Kind::Move && !far {
                    all.all_files += 1;
                    continue;
                }
                let before = all.all_bytes;
                job.count(from, &found, &mut all)?;
                if far {
                    arriving += all.all_bytes - before;
                }
            }
            job.progress = all;
            if arriving > disk::room(into).at(into)? {
                return Err(io::Error::from(io::ErrorKind::StorageFull)).at(into);
            }
            Ok(())
        })?;
        self.look_up()
    }

    fn count(&mut self, path: &Path, found: &Metadata, all: &mut Progress) -> Tried {
        all.all_files += 1;
        if found.is_file() {
            // What it takes up, since holes are left out.
            all.all_bytes += found
                .size()
                .min(found.blocks().saturating_mul(512).max(4096));
        } else if found.is_dir() {
            if self.watcher.cancelled() {
                self.out.stopped = true;
                return Err(Fault::Stopped);
            }
            // What cannot be read is reported when its turn comes.
            for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                if let Ok(found) = entry.metadata() {
                    self.count(&entry.path(), &found, all)?;
                }
            }
        }
        Ok(())
    }

    /// Bring one thing to a path, whatever is there.
    fn place(&mut self, from: &Path, to: &Path) -> Tried {
        self.look_up()?;
        self.patiently(|job| job.try_place(from, to))
    }

    fn try_place(&mut self, from: &Path, to: &Path) -> Tried {
        let found = from.symlink_metadata().at(from)?;
        let folder = disk::parent(to).at(to)?;
        if found.is_dir() && disk::is_within(folder, from).at(from)? {
            return Err(refuse("a folder cannot go inside itself")).at(from);
        }
        let Some(there) = look(to).at(to)? else {
            return self.bring(from, &found, to, false);
        };
        if disk::same_place(from, to).at(from)? {
            if self.kind == Kind::Move {
                return Ok(());
            }
            let free = names::free(to, found.is_dir()).at(to)?;
            return self.bring(from, &found, &free, false);
        }
        let clash = Clash {
            from: from.to_owned(),
            to: to.to_owned(),
            folders: found.is_dir() && there.is_dir(),
        };
        match self.watcher.clash(&clash) {
            Answer::Skip => Ok(()),
            Answer::KeepBoth => {
                let free = names::free(to, found.is_dir()).at(to)?;
                self.bring(from, &found, &free, false)
            }
            Answer::Replace => {
                if disk::is_within(disk::parent(from).at(from)?, to).at(to)? {
                    return Err(refuse("it is inside the folder it would replace")).at(from);
                }
                self.bring(from, &found, to, true)
            }
            Answer::Merge if clash.folders => self.merge(from, &found, to),
            Answer::Merge => Err(refuse("only two folders can be merged")).at(to),
            Answer::Stop => {
                self.out.stopped = true;
                Err(Fault::Stopped)
            }
        }
    }

    fn merge(&mut self, from: &Path, found: &Metadata, to: &Path) -> Tried {
        for (path, name) in children(from).at(from)? {
            self.place(&path, &to.join(name))?;
        }
        if self.kind == Kind::Move {
            // Whatever was left behind keeps its folder.
            match fs::remove_dir(from) {
                Ok(()) => self.out.steps.push(Step::Emptied {
                    folder: from.to_owned(),
                    mode: found.mode() & 0o7777,
                }),
                Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => {}
                Err(e) => return Err(e).at(from),
            }
        }
        Ok(())
    }

    /// Bring something to a path that is free, or that it may `replace`.
    fn bring(&mut self, from: &Path, found: &Metadata, to: &Path, replace: bool) -> Tried {
        let folder = disk::parent(to).at(to)?;
        if self.kind == Kind::Move && found.dev() == folder.metadata().at(folder)?.dev() {
            match self.put_in(from, to, replace) {
                // One disk, attached in two places.
                Err(Fault::At(_, e)) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => return Err(e),
                Ok(()) => {
                    self.progress.files += 1;
                    self.out.steps.push(Step::Moved {
                        from: from.to_owned(),
                        to: to.to_owned(),
                    });
                    return Ok(());
                }
            }
        }
        let part = part_in(folder);
        let mut copied = Vec::new();
        let ready = self
            .copy(from, &part, &mut copied)
            .and_then(|()| match self.kind {
                Kind::Move => disk::settle(folder).at(folder),
                Kind::Copy => Ok(()),
            })
            .and_then(|()| self.put_in(&part, to, replace));
        if let Err(fault) = ready {
            discard(&part);
            return Err(fault);
        }
        if self.kind == Kind::Copy {
            self.out.steps.push(Step::Made(to.to_owned()));
            return Ok(());
        }
        self.out.steps.push(Step::Moved {
            from: from.to_owned(),
            to: to.to_owned(),
        });
        // The new name has to last as well, before the old one goes.
        if let Err(error) = disk::settle(folder) {
            self.out.problems.push(Problem::new(from, error));
            return Ok(());
        }
        self.clear(&copied);
        Ok(())
    }

    /// Give something its name. What had it goes to the trash, and comes back
    /// if this fails.
    fn put_in(&mut self, ready: &Path, to: &Path, replace: bool) -> Tried {
        if !replace {
            return rename_new(ready, to).at(to);
        }
        let old = self.trash.put(to).at(to)?;
        if let Err(error) = rename_new(ready, to) {
            if let Err(lost) = self.trash.restore(&old, None) {
                self.out.problems.push(Problem::new(&old.file, lost));
                self.out.steps.push(Step::Trashed(old));
            }
            return Err(error).at(to);
        }
        self.out.steps.push(Step::Trashed(old));
        Ok(())
    }

    /// Remove originals that have been copied, and nothing else: not what was
    /// left out, and not what has changed or appeared since.
    fn clear(&mut self, copied: &[(PathBuf, Option<Stamp>)]) {
        for (path, stamp) in copied {
            let Some(stamp) = stamp else {
                match fs::remove_dir(path) {
                    Err(e) if e.kind() != io::ErrorKind::DirectoryNotEmpty => {
                        self.out.problems.push(Problem::new(path, e));
                    }
                    _ => {}
                }
                continue;
            };
            let gone = match path.symlink_metadata() {
                Ok(now) if Stamp::from(&now) == *stamp => fs::remove_file(path),
                Ok(_) => Err(refuse(
                    "it changed while it was moved, so the original is kept",
                )),
                Err(e) => Err(e),
            };
            if let Err(error) = gone {
                self.out.problems.push(Problem::new(path, error));
            }
        }
    }

    /// Copy a file, link or whole folder to a path that is free. Notes what
    /// was copied, folders after what is in them.
    fn copy(
        &mut self,
        from: &Path,
        to: &Path,
        copied: &mut Vec<(PathBuf, Option<Stamp>)>,
    ) -> Tried {
        self.look_up()?;
        let found = from.symlink_metadata().at(from)?;
        let kind = found.file_type();
        if kind.is_dir() {
            let inside = children(from).at(from)?;
            fs::DirBuilder::new().mode(0o700).create(to).at(to)?;
            for (path, name) in inside {
                let to = to.join(name);
                self.patiently(|job| job.copy(&path, &to, copied))?;
            }
            if let (Ok(old), Ok(new)) = (File::open(from), File::open(to)) {
                copy_extras(&old, &new);
            }
            let _ = keep_times(&found, to);
            // Not every disk knows about permissions.
            let _ = fs::set_permissions(to, Permissions::from_mode(found.mode() & 0o777));
            copied.push((from.to_owned(), None));
        } else {
            if kind.is_file() {
                self.copy_file(from, &found, to)?;
            } else if kind.is_symlink() {
                symlink(fs::read_link(from).at(from)?, to).at(to)?;
                let _ = keep_times(&found, to);
            } else if kind.is_fifo() {
                let mode = Mode::from_raw_mode(found.mode() & 0o777);
                rustix::fs::mknodat(CWD, to, FileType::Fifo, mode, 0).at(to)?;
            } else {
                return Err(refuse("this kind of file cannot be copied")).at(from);
            }
            copied.push((from.to_owned(), Some(Stamp::from(&found))));
        }
        self.progress.files += 1;
        Ok(())
    }

    fn copy_file(&mut self, from: &Path, found: &Metadata, to: &Path) -> Tried {
        let mut options = OpenOptions::new();
        let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
        let input = options.read(true).custom_flags(flags).open(from).at(from)?;
        let now = input.metadata().at(from)?;
        if Stamp::from(&now) != Stamp::from(found) {
            return Err(refuse("it changed just now")).at(from);
        }
        let mut options = OpenOptions::new();
        let output = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)
            .at(to)?;
        let filled = self.fill(&input, now.size(), &output, from, to);
        let done = filled.map(|()| {
            copy_extras(&input, &output);
            let _ = output.set_permissions(Permissions::from_mode(now.mode() & 0o777));
            if let (Ok(read), Ok(written)) = (now.accessed(), now.modified()) {
                let times = FileTimes::new().set_accessed(read).set_modified(written);
                let _ = output.set_times(times);
            }
        });
        if done.is_err() {
            drop(output);
            let _ = fs::remove_file(to);
        }
        done
    }

    fn fill(&mut self, input: &File, size: u64, output: &File, from: &Path, to: &Path) -> Tried {
        // Instant where the disk can share the contents.
        if rustix::fs::ioctl_ficlone(output, input).is_ok() {
            self.progress.bytes += size;
            return Ok(());
        }
        let (mut source, mut sink) = (input, output);
        let mut at = 0;
        while at < size {
            let (start, end) = data_from(input, at, size);
            if start >= size {
                break;
            }
            source.seek(SeekFrom::Start(start)).at(from)?;
            sink.seek(SeekFrom::Start(start)).at(to)?;
            at = start;
            while at < end {
                let chunk = CHUNK.min(end - at);
                let moved = io::copy(&mut source.take(chunk), &mut sink).at(to)?;
                if moved == 0 {
                    return Err(refuse("it became shorter while it was copied")).at(from);
                }
                at += moved;
                self.progress.bytes += moved;
                self.look_up()?;
            }
        }
        output.set_len(size).at(to)
    }
}

/// The next part of a file that is not a hole.
fn data_from(file: &File, at: u64, size: u64) -> (u64, u64) {
    use rustix::{
        fs::SeekFrom::{Data, Hole},
        io::Errno,
    };
    match rustix::fs::seek(file, Data(at)) {
        Ok(start) => {
            let end = rustix::fs::seek(file, Hole(start)).unwrap_or(size);
            (start, end.clamp(start, size))
        }
        Err(Errno::NXIO) => (size, size),
        Err(_) => (at, size),
    }
}

/// What is in a folder, read whole before any of it changes.
fn children(folder: &Path) -> io::Result<Vec<(PathBuf, std::ffi::OsString)>> {
    let all = fs::read_dir(folder)?.map(|e| e.map(|e| (e.path(), e.file_name())));
    let mut all = all.collect::<io::Result<Vec<_>>>()?;
    all.sort();
    Ok(all)
}

fn keep_times(found: &Metadata, to: &Path) -> io::Result<()> {
    let time = |s, n| Timespec {
        tv_sec: s,
        tv_nsec: n,
    };
    let times = Timestamps {
        last_access: time(found.atime(), found.atime_nsec()),
        last_modification: time(found.mtime(), found.mtime_nsec()),
    };
    Ok(rustix::fs::utimensat(
        CWD,
        to,
        &times,
        AtFlags::SYMLINK_NOFOLLOW,
    )?)
}

/// Tags and comments that programs keep with a file. Not every disk can.
fn copy_extras(from: &File, to: &File) {
    let mut names = vec![0; 64 << 10];
    let Ok(length) = rustix::fs::flistxattr(from, &mut names[..]) else {
        return;
    };
    let mut value = vec![0; 64 << 10];
    for name in names[..length].split(|b| *b == 0) {
        if name.starts_with(b"user.")
            && let Ok(length) = rustix::fs::fgetxattr(from, name, &mut value[..])
        {
            let _ = rustix::fs::fsetxattr(to, name, &value[..length], XattrFlags::empty());
        }
    }
}
