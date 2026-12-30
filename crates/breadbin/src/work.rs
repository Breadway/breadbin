//! Work on files, away from the window so that it never waits.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
    time::{Duration, Instant},
};

use breadbin_core::{
    Answer, Clash, Item, Kind, Problem, Progress, Step, Trash, Trouble, Watcher, allow,
    archive::{compress, extract},
    bulk::rename_all,
    erase::erase,
    reverse, transfer,
};

use serde_json::{Value, json};

#[derive(Debug, Clone)]
pub enum Job {
    Transfer {
        kind: Kind,
        from: Vec<PathBuf>,
        into: PathBuf,
    },
    /// All of them, or none.
    Rename(Vec<(PathBuf, PathBuf)>),
    Trash(Vec<PathBuf>),
    Erase(Vec<PathBuf>),
    /// Out of the trash, where it was.
    Restore(Vec<Item>),
    EraseItems(Vec<Item>),
    Extract(Vec<PathBuf>, PathBuf),
    Compress(Vec<PathBuf>, PathBuf),
    /// Who may read, write and run each.
    Allow(Vec<(PathBuf, u32)>),
    Undo(Vec<Step>),
    /// What was done to undo something, to be undone in turn.
    Redo(Vec<Step>),
}

impl Job {
    /// The event for when it is done, and what is in it.
    pub fn about(&self) -> (&'static str, Value) {
        let from = |all: &[Item]| all.iter().map(|i| i.from.clone()).collect::<Vec<_>>();
        match self {
            Self::Transfer { kind, from, into } => {
                let event = if *kind == Kind::Copy {
                    "copied"
                } else {
                    "moved"
                };
                (event, json!({ "paths": from, "into": into }))
            }
            Self::Rename(all) => {
                let (from, to): (Vec<_>, Vec<_>) = all.iter().cloned().unzip();
                ("renamed", json!({ "paths": from, "to": to }))
            }
            Self::Trash(all) => ("trashed", json!({ "paths": all })),
            Self::Erase(all) => ("erased", json!({ "paths": all })),
            Self::EraseItems(all) => ("erased", json!({ "paths": from(all) })),
            Self::Restore(all) => ("restored", json!({ "paths": from(all) })),
            Self::Extract(all, into) => ("extracted", json!({ "paths": all, "into": into })),
            Self::Compress(all, to) => ("compressed", json!({ "paths": all, "to": to })),
            Self::Allow(all) => {
                let paths: Vec<_> = all.iter().map(|(p, _)| p).collect();
                ("allowed", json!({ "paths": paths }))
            }
            Self::Undo(_) => ("undone", json!({})),
            Self::Redo(_) => ("redone", json!({})),
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Self::Transfer {
                kind: Kind::Copy, ..
            } => "Copying",
            Self::Transfer { .. } => "Moving",
            Self::Rename(_) => "Renaming",
            Self::Trash(_) => "Moving to the trash",
            Self::Erase(_) | Self::EraseItems(_) => "Deleting",
            Self::Restore(_) => "Putting back",
            Self::Extract(..) => "Extracting",
            Self::Compress(..) => "Compressing",
            Self::Allow(_) => "Changing permissions",
            Self::Undo(_) => "Undoing",
            Self::Redo(_) => "Doing again",
        }
    }
}

#[derive(Debug)]
pub enum Question {
    Clash(Clash),
    Trouble(PathBuf, String),
}

#[derive(Debug, Clone, Copy)]
pub enum Reply {
    Clash(Answer),
    Trouble(Trouble),
}

pub enum Said {
    Progress(Progress),
    /// Waits for a [`Reply`].
    Asks(Question),
    Done {
        steps: Vec<Step>,
        problems: Vec<Problem>,
        undone: bool,
    },
}

/// Work that is going on.
pub struct Running {
    cancel: Arc<AtomicBool>,
    replies: Sender<(Reply, bool)>,
}

impl Running {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Answer the last question, or it and all like it.
    pub fn reply(&self, reply: Reply, all: bool) {
        let _ = self.replies.send((reply, all));
    }
}

struct Asker<'a> {
    tell: &'a dyn Fn(Said),
    cancel: Arc<AtomicBool>,
    replies: Receiver<(Reply, bool)>,
    told: Option<Instant>,
    for_files: Option<Answer>,
    for_folders: Option<Answer>,
    for_trouble: Option<Trouble>,
}

impl Asker<'_> {
    /// `None` if the window has gone.
    fn ask(&self, question: Question) -> Option<(Reply, bool)> {
        (self.tell)(Said::Asks(question));
        self.replies.recv().ok()
    }
}

impl Watcher for Asker<'_> {
    fn progress(&mut self, now: Progress) {
        let soon = |t: Instant| t.elapsed() < Duration::from_millis(60);
        if !self.told.is_some_and(soon) {
            self.told = Some(Instant::now());
            (self.tell)(Said::Progress(now));
        }
    }

    fn cancelled(&mut self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn clash(&mut self, clash: &Clash) -> Answer {
        let known = if clash.folders {
            self.for_folders
        } else {
            self.for_files
        };
        if let Some(answer) = known {
            return answer;
        }
        let Some((Reply::Clash(answer), all)) = self.ask(Question::Clash(clash.clone())) else {
            return Answer::Stop;
        };
        if all && clash.folders {
            self.for_folders = Some(answer);
        } else if all {
            self.for_files = Some(answer);
        }
        answer
    }

    fn trouble(&mut self, path: &Path, error: &io::Error) -> Trouble {
        if let Some(answer) = self.for_trouble {
            return answer;
        }
        let question = Question::Trouble(path.to_owned(), reason(error));
        let Some((Reply::Trouble(answer), all)) = self.ask(question) else {
            return Trouble::Stop;
        };
        // Trying again for ever would never end.
        self.for_trouble = Some(answer).filter(|a| all && *a != Trouble::Retry);
        answer
    }
}

/// What went wrong, without the number the system has for it.
pub fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => "You are not allowed to do that".into(),
        io::ErrorKind::StorageFull => "There is not enough room on that disk".into(),
        io::ErrorKind::NotFound => "It is not there any more".into(),
        io::ErrorKind::AlreadyExists => "Something with that name is already there".into(),
        io::ErrorKind::ReadOnlyFilesystem => "That disk cannot be written to".into(),
        _ => {
            let text = error.to_string();
            let text = text.split(" (os error").next().unwrap_or_default();
            let mut letters = text.chars();
            let first = letters.next().map(|c| c.to_uppercase().to_string());
            first.unwrap_or_default() + letters.as_str()
        }
    }
}

pub fn start(job: Job, trash: Trash, tell: impl Fn(Said) + Send + 'static) -> Running {
    let cancel = Arc::new(AtomicBool::new(false));
    let (replies, answers) = channel();
    let running = Running {
        cancel: cancel.clone(),
        replies,
    };
    thread::spawn(move || {
        let mut by = Asker {
            tell: &tell,
            cancel,
            replies: answers,
            told: None,
            for_files: None,
            for_folders: None,
            for_trouble: None,
        };
        let undone = matches!(job, Job::Undo(_) | Job::Redo(_));
        let (steps, problems) = run(job, &trash, &mut by);
        tell(Said::Done {
            steps,
            problems,
            undone,
        });
    });
    running
}

/// Do something with each, and go on after one that fails.
fn each<T>(
    all: Vec<T>,
    by: &mut Asker,
    path: impl Fn(&T) -> &Path,
    mut work: impl FnMut(&T) -> io::Result<Option<Step>>,
) -> (Vec<Step>, Vec<Problem>) {
    let (mut steps, mut problems) = (Vec::new(), Vec::new());
    let all_files = all.len() as u64;
    for (n, one) in all.iter().enumerate() {
        if by.cancelled() {
            break;
        }
        by.progress(Progress {
            files: n as u64,
            all_files,
            ..Progress::default()
        });
        match work(one) {
            Ok(step) => steps.extend(step),
            // The user stopped it, and knows.
            Err(error) if error.kind() == io::ErrorKind::Interrupted => break,
            Err(error) => problems.push(Problem::new(path(one), error)),
        }
    }
    (steps, problems)
}

fn run(job: Job, trash: &Trash, by: &mut Asker) -> (Vec<Step>, Vec<Problem>) {
    match job {
        Job::Transfer { kind, from, into } => {
            let out = transfer(kind, &from, &into, trash, by);
            (out.steps, out.problems)
        }
        Job::Rename(all) => {
            by.progress(Progress::default());
            match rename_all(&all) {
                Ok(steps) => (steps, Vec::new()),
                Err(problems) => (Vec::new(), problems),
            }
        }
        Job::Trash(all) => each(
            all,
            by,
            |p| p,
            |p| trash.put(p).map(Step::Trashed).map(Some),
        ),
        Job::Erase(all) => each(all, by, |p| p, |p| erase(p).map(|()| None)),
        Job::Restore(all) => each(
            all,
            by,
            |i| &i.from,
            |i| trash.restore(i, None).map(|_| None),
        ),
        Job::EraseItems(all) => each(all, by, |i| &i.from, |i| trash.erase(i).map(|()| None)),
        Job::Extract(all, into) => {
            let cancel = by.cancel.clone();
            let mut stop = || cancel.load(Ordering::Relaxed);
            each(all, by, |p| p, |p| extract(p, &into, &mut stop).map(Some))
        }
        Job::Compress(all, to) => {
            let cancel = by.cancel.clone();
            by.progress(Progress::default());
            match compress(&all, &to, &mut || cancel.load(Ordering::Relaxed)) {
                Ok(step) => (vec![step], Vec::new()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (Vec::new(), Vec::new()),
                Err(error) => (Vec::new(), vec![Problem::new(&to, error)]),
            }
        }
        Job::Allow(all) => each(all, by, |(p, _)| p, |(p, m)| allow(p, *m).map(Some)),
        Job::Undo(steps) | Job::Redo(steps) => reverse(&steps, trash),
    }
}
