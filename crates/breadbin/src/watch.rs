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
    now: Option<i32>,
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
        Some(Self { events, now: None })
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

    /// Watch this folder instead of the one before.
    pub fn follow(&mut self, folder: &Path, keep: &[Option<i32>]) {
        let new = self.add(folder);
        if let Some(old) = self
            .now
            .filter(|_| self.now != new && !keep.contains(&self.now))
        {
            let _ = inotify::remove_watch(&*self.events, old);
        }
        self.now = new;
    }
}
