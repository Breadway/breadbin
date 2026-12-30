//! Says when something in a folder changes. The kernel tells, so this costs
//! nothing while nothing changes.

use std::{mem::MaybeUninit, os::fd::OwnedFd, path::Path, sync::Arc, thread, time::Duration};

use rustix::{
    fs::inotify::{self, CreateFlags, Reader, WatchFlags},
    io::Errno,
};

/// Changes often come many at a time.
const SETTLE: Duration = Duration::from_millis(80);

pub struct Watch {
    events: Arc<OwnedFd>,
    /// For the left and the right side, and then for the repository that
    /// each of them is in.
    now: [Option<i32>; 4],
}

impl Watch {
    pub fn new(tell: impl Fn() + Send + 'static) -> Option<Self> {
        let events = Arc::new(inotify::init(CreateFlags::CLOEXEC).ok()?);
        let watched = events.clone();
        thread::spawn(move || {
            let mut space = [MaybeUninit::uninit(); 8192];
            loop {
                match Reader::new(&*watched, &mut space).next() {
                    Ok(_) | Err(Errno::INTR) => {}
                    Err(_) => return,
                }
                tell();
                // What comes meanwhile waits for the next turn.
                thread::sleep(SETTLE);
            }
        });
        Some(Self {
            events,
            now: [None; 4],
        })
    }

    fn add(&self, folder: &Path) -> Option<i32> {
        let what = WatchFlags::CREATE
            | WatchFlags::DELETE
            | WatchFlags::MOVED_FROM
            | WatchFlags::MOVED_TO
            | WatchFlags::CLOSE_WRITE
            | WatchFlags::ATTRIB
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF;
        inotify::add_watch(&*self.events, folder, what).ok()
    }

    /// Always watch this one.
    pub fn always(&self, folder: &Path) -> Option<i32> {
        self.add(folder)
    }

    /// Watch this folder on one side instead of the one before.
    pub fn follow(&mut self, right: bool, folder: &Path, keep: &[Option<i32>]) {
        let new = self.add(folder);
        self.change(usize::from(right), new, keep);
    }

    /// Watch where the repository keeps its own files as well, or not any more.
    pub fn follow_git(&mut self, right: bool, folder: Option<&Path>, keep: &[Option<i32>]) {
        let new = folder.and_then(|f| self.add(f));
        self.change(2 + usize::from(right), new, keep);
    }

    fn change(&mut self, place: usize, new: Option<i32>, keep: &[Option<i32>]) {
        let old = std::mem::replace(&mut self.now[place], new);
        if old.is_some() && !self.now.contains(&old) && !keep.contains(&old) {
            let _ = inotify::remove_watch(&*self.events, old.unwrap_or_default());
        }
    }

    /// There is only one side from now on: this one, which is then the left.
    pub fn only(&mut self, right: bool, keep: &[Option<i32>]) {
        if right {
            self.now.swap(0, 1);
            self.now.swap(2, 3);
        }
        self.change(1, None, keep);
        self.change(3, None, keep);
    }
}
