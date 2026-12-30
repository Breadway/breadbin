//! Folder names while a path is being written.

use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering::Relaxed,
    thread,
};

use breadbin_core::folder;
use serde_json::{Value, json};
use slint::{SharedString, platform::Key};

use super::{App, Location, later, list};

/// More than this are not looked through by anyone.
const MOST: usize = 200;

#[derive(Default)]
pub struct Hints {
    /// Before the names: what was written up to the last slash.
    head: String,
    names: Vec<String>,
    chosen: Option<usize>,
    /// What to do as soon as the names are known.
    then: Option<Then>,
    /// They are for what is written now.
    ready: bool,
}

#[derive(Clone, Copy)]
enum Then {
    Complete,
    Choose(isize),
}

/// The folder that is written, and the start of a name in it.
fn split(text: &str) -> (&str, &str) {
    match text.rfind('/') {
        _ if text == "~" => ("~/", ""),
        Some(at) => text.split_at(at + 1),
        None => ("", text),
    }
}

impl App {
    /// The path that is written, from the folder that is shown.
    pub(super) fn written(&self, text: &str) -> PathBuf {
        let path = match text.trim().strip_prefix('~') {
            Some(rest) => self.home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(text.trim()),
        };
        let path = match &self.at {
            Location::Trash => path,
            at => at.folder().unwrap_or(Path::new("/")).join(path),
        };
        // Without a slash at the end.
        path.components().collect()
    }

    pub(super) fn start_writing(&mut self) {
        self.forget_hints();
        self.window.set_typing(self.window.get_path());
        self.window.set_writing(true);
    }

    fn forget_hints(&mut self) {
        // Whatever is still being looked for is not wanted.
        self.completing.fetch_add(1, Relaxed);
        self.hints = Hints::default();
        self.show_hints();
    }

    /// Something else is written now.
    pub(super) fn complete(&mut self, text: &str) {
        let (head, start) = split(text);
        // Those that still fit stay, so that the list does not flicker.
        let small = start.to_lowercase();
        if head == self.hints.head {
            let fits = |n: &String| n.to_lowercase().starts_with(&small);
            self.hints.names.retain(fits);
        } else {
            self.hints.names.clear();
        }
        self.hints.head = head.to_owned();
        self.hints.chosen = None;
        self.hints.then = None;
        self.hints.ready = false;
        self.show_hints();
        let turn = self.completing.fetch_add(1, Relaxed) + 1;
        let (completing, start) = (self.completing.clone(), start.to_owned());
        let folder = self.written(head);
        thread::spawn(move || {
            let names = folder::complete(&folder, &start, &|| completing.load(Relaxed) == turn);
            later(move |app| app.completed(turn, names));
        });
    }

    fn completed(&mut self, turn: u64, names: Vec<String>) {
        if turn != self.completing.load(Relaxed) || !self.window.get_writing() {
            return;
        }
        self.hints.names = names;
        self.hints.ready = true;
        match self.hints.then.take() {
            Some(Then::Complete) => self.complete_more(),
            Some(Then::Choose(by)) => self.choose_hint(by),
            None => self.show_hints(),
        }
    }

    fn show_hints(&self) {
        let (hints, w) = (&self.hints, &self.window);
        let open = !hints.names.is_empty();
        if open {
            // The old ones stay to be seen as the list goes.
            let names = hints.names.iter().take(MOST);
            w.set_hints(list(names.map(SharedString::from).collect()));
        }
        w.set_hint(hints.chosen.map_or(-1, |n| n as i32));
        w.set_hints_open(open);
    }

    /// Up, down, Tab and Escape while a path is written. False if the field
    /// should have the key.
    pub(super) fn path_key(&mut self, text: &str) -> bool {
        let is = |key: Key| text == SharedString::from(key).as_str();
        let then = match () {
            () if is(Key::Tab) => Then::Complete,
            () if is(Key::DownArrow) => Then::Choose(1),
            () if is(Key::UpArrow) | is(Key::Backtab) => Then::Choose(-1),
            () if is(Key::Escape) && self.window.get_hints_open() => {
                self.forget_hints();
                return true;
            }
            () => return false,
        };
        if !self.hints.ready {
            if self.hints.then.is_none() {
                self.complete(&self.window.get_typing());
            }
            self.hints.then = Some(then);
            return true;
        }
        match then {
            Then::Complete => self.complete_more(),
            Then::Choose(by) => self.choose_hint(by),
        }
        true
    }

    fn choose_hint(&mut self, by: isize) {
        let count = self.hints.names.len().min(MOST) as isize;
        if count > 0 {
            let next = match self.hints.chosen {
                Some(now) => now as isize + by,
                None if by < 0 => -1,
                None => 0,
            };
            self.hints.chosen = Some(next.rem_euclid(count) as usize);
        }
        self.show_hints();
    }

    /// Write the chosen one, or as much as all of them have in common.
    fn complete_more(&mut self) {
        if let Some(chosen) = self.hints.chosen {
            return self.take_hint(chosen);
        }
        if self.hints.names.len() == 1 {
            return self.take_hint(0);
        }
        let typed = self.window.get_typing();
        let common = folder::common(&self.hints.names);
        if common.chars().count() > split(&typed).1.chars().count() {
            let text = format!("{}{common}", self.hints.head);
            self.write(&text);
        } else {
            self.choose_hint(1);
        }
    }

    /// Write this one, and go on with what is in it.
    pub(super) fn take_hint(&mut self, n: usize) {
        if let Some(text) = self.hint_text(n) {
            self.write(&text);
        }
    }

    fn hint_text(&self, n: usize) -> Option<String> {
        let name = self.hints.names.get(n)?;
        Some(format!("{}{name}/", self.hints.head))
    }

    fn write(&mut self, text: &str) {
        self.window.set_typing(text.into());
        self.window.set_wrote(self.window.get_wrote() + 1);
        self.complete(text);
    }

    /// Go to the chosen one, or to what is written.
    pub(super) fn typed(&mut self, text: &str) {
        let chosen = self.hints.chosen.and_then(|n| self.hint_text(n));
        let path = self.written(chosen.as_deref().unwrap_or(text));
        self.forget_hints();
        self.window.set_writing(false);
        if path.is_dir() {
            self.go(Location::Folder(path), true);
        } else {
            self.fail("There is no such folder");
        }
    }

    /// For scripts: the path that is being written.
    pub(super) fn writing(&self) -> Option<Value> {
        let names = &self.hints.names[..self.hints.names.len().min(MOST)];
        self.window.get_writing().then(|| {
            json!({ "text": self.window.get_typing().as_str(), "folders": names,
                "chosen": self.hints.chosen })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn a_path_is_split_at_its_last_slash() {
        assert_eq!(split("/usr/sh"), ("/usr/", "sh"));
        assert_eq!(split("/usr/"), ("/usr/", ""));
        assert_eq!(split("in"), ("", "in"));
        assert_eq!(split("~"), ("~/", ""));
        assert_eq!(split("~/D"), ("~/", "D"));
        assert_eq!(split(""), ("", ""));
    }
}
