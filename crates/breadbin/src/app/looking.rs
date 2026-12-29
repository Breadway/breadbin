//! A quick look at the file that has the keys.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicU64, atomic::Ordering::Relaxed},
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use slint::SharedString;

use super::{App, later, list};
use crate::{
    peek::{self, Peek},
    show, thumbs,
};

/// With an arrow key held down, most files are passed in less than this.
const SETTLE: Duration = Duration::from_millis(50);

#[derive(Default)]
pub struct Looking {
    /// What is shown, and when it had changed.
    at: Option<(PathBuf, u64)>,
    /// Only the newest look counts, and only one is made at a time.
    turn: Arc<AtomicU64>,
    busy: Arc<Mutex<()>>,
}

impl App {
    pub(super) fn look(&mut self) {
        if self.window.get_peek_open() {
            return self.stop_looking();
        }
        if self.current.is_none() && !self.seen.is_empty() {
            self.pick(0, false, false);
        }
        if self.current.is_some() {
            self.window.set_peek_open(true);
            self.look_on();
        }
    }

    pub(super) fn stop_looking(&mut self) {
        self.looks.turn.fetch_add(1, Relaxed);
        self.looks.at = None;
        self.window.set_peek_open(false);
    }

    /// Follow the keys to another file, or see what changed in this one.
    pub(super) fn look_on(&mut self) {
        if self.aside || !self.window.get_peek_open() || self.reading && self.all.is_empty() {
            return;
        }
        let Some(shown) = self.current.and_then(|n| self.get(n)) else {
            return self.stop_looking();
        };
        let now = (shown.path.clone(), thumbs::seconds(shown.entry.modified));
        if self.looks.at.as_ref() == Some(&now) {
            return;
        }
        let entry = &shown.entry;
        let mut about = vec![show::kind(entry)];
        if !entry.folder {
            about.push(show::size(entry.size));
        }
        about.extend(entry.modified.map(|t| show::time(t, chrono::Local::now())));
        let w = &self.window;
        w.set_peek_title(entry.name.to_string_lossy().as_ref().into());
        w.set_peek_about(about.join("  \u{b7}  ").into());
        w.set_peek_icon(show::icon(entry).into());
        w.set_peek_kind("".into());
        let path = now.0.clone();
        self.looks.at = Some(now);
        let turn = self.looks.turn.fetch_add(1, Relaxed) + 1;
        let (newest, busy) = (self.looks.turn.clone(), self.looks.busy.clone());
        thread::spawn(move || {
            thread::sleep(SETTLE);
            let _one = busy.lock().unwrap_or_else(PoisonError::into_inner);
            if newest.load(Relaxed) == turn {
                let found = peek::read(&path);
                later(move |app| app.looked(turn, found));
            }
        });
    }

    fn looked(&mut self, turn: u64, found: Peek) {
        if turn != self.looks.turn.load(Relaxed) {
            return;
        }
        let w = &self.window;
        let mut note = String::new();
        let kind = match found {
            Peek::Picture(made) => {
                w.set_peek_picture(super::as_image(&made));
                "picture"
            }
            Peek::Text(text, more) => {
                if more {
                    note = "Only the start is shown".into();
                } else if text.is_empty() {
                    note = "This file is empty".into();
                }
                let lines = text.lines().map(SharedString::from);
                w.set_peek_lines(list(lines.collect()));
                "text"
            }
            Peek::Folder(1) => {
                note = "1 item".into();
                "icon"
            }
            Peek::Folder(n) => {
                note = format!("{n} items");
                "icon"
            }
            Peek::Other => {
                note = "There is no preview of this".into();
                "icon"
            }
        };
        w.set_peek_note(note.into());
        w.set_peek_kind(kind.into());
    }

    /// For scripts.
    pub(super) fn peeking(&self) -> Option<Value> {
        let w = &self.window;
        let (path, _) = self.looks.at.as_ref()?;
        Some(
            json!({ "path": path.to_string_lossy(), "kind": w.get_peek_kind().as_str(),
            "note": w.get_peek_note().as_str() }),
        )
    }
}
