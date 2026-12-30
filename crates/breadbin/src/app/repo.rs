//! What git says about the files that are shown.

use std::{
    path::{Path, PathBuf},
    sync::{PoisonError, atomic::Ordering::Relaxed},
    thread,
};

use breadbin_core::git::{self, Mark, Status};
use serde_json::{Map, Value, json};

use super::{App, Location, Shown, later};

fn word(mark: Mark) -> &'static str {
    match mark {
        Mark::Ignored => "ignored",
        Mark::New => "new",
        Mark::Staged => "staged",
        Mark::Changed => "changed",
        Mark::Clash => "clash",
    }
}

impl App {
    pub(super) fn forget_git(&mut self) {
        self.git = None;
        if let Some(watch) = &mut self.watch {
            watch.follow_git(self.window.get_on_right(), None, &self.always);
        }
    }

    /// Ask again, away from the window, after the folder was read.
    pub(super) fn ask_git(&mut self) {
        let at = match &self.at {
            Location::Folder(at) if self.config.git && self.pick.is_none() => at.clone(),
            _ => return self.forget_git(),
        };
        let (busy, newest, turn) = (self.git_busy.clone(), self.looking.clone(), self.turn);
        thread::spawn(move || {
            // One at a time, and none for what was read again since.
            let _one = busy.lock().unwrap_or_else(PoisonError::into_inner);
            if newest.load(Relaxed) == turn {
                let found = git::status(&at);
                later(move |app| app.on_both(|app| app.take_git(&at, found.as_ref())));
            }
        });
    }

    fn take_git(&mut self, at: &PathBuf, found: Option<&Status>) {
        if !matches!(&self.at, Location::Folder(now) if now == at) || self.git.as_ref() == found {
            return;
        }
        // A commit changes nothing in the folder itself.
        if let Some(watch) = &mut self.watch {
            let own = found.map(|f| f.git_dir.as_path());
            watch.follow_git(self.window.get_on_right(), own, &self.always);
        }
        self.git = found.cloned();
        self.fill();
    }

    pub(super) fn git_word(&self, shown: &Shown) -> &'static str {
        let mark = self.git.as_ref().and_then(|g| g.mark(&shown.entry.name));
        mark.map_or("", word)
    }

    pub(super) fn branch(&self) -> String {
        let Some(git) = &self.git else {
            return String::new();
        };
        let mut text = git.branch.clone();
        if git.ahead > 0 {
            text += &format!("  \u{2191}{}", git.ahead);
        }
        if git.behind > 0 {
            text += &format!("  \u{2193}{}", git.behind);
        }
        text
    }

    /// For scripts.
    pub(super) fn git_state(&self) -> Option<Value> {
        let git = self.git.as_ref()?;
        let marks = self.seen.iter().map(|i| &self.all[*i]);
        let marks = marks.map(|s| (s.path.as_path(), self.git_word(s)));
        let name = |p: &Path| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let marks: Map<String, Value> = marks
            .filter(|(_, word)| !word.is_empty())
            .map(|(path, word)| (name(path), word.into()))
            .collect();
        Some(
            json!({ "branch": git.branch, "ahead": git.ahead, "behind": git.behind,
            "files": marks }),
        )
    }
}
