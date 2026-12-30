//! What takes up the room in a folder, and in the folders in it.

use std::{
    collections::HashMap,
    ffi::OsString,
    path::PathBuf,
    sync::{Arc, atomic::AtomicU64, atomic::Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

use breadbin_core::{
    disk,
    usage::{self, Part},
};
use serde_json::{Value, json};
use slint::{Model, platform::Key};

use super::{App, Location, later, list};
use crate::{Sized, show, work};

/// So often it is told how far it is.
const PAUSE: Duration = Duration::from_millis(150);
/// The rest are too small to matter.
const MOST: usize = 500;

#[derive(Default)]
pub struct Sizes {
    folder: PathBuf,
    /// The folder that it started with, which up does not leave.
    top: PathBuf,
    /// Only the newest count goes on.
    turn: Arc<AtomicU64>,
    parts: HashMap<OsString, Part>,
    /// The names in the rows.
    names: Vec<OsString>,
    /// The one with the keys, by its name, since the rows change places.
    at: Option<OsString>,
    /// Counted before, for going back up.
    known: HashMap<PathBuf, HashMap<OsString, Part>>,
}

impl App {
    pub(super) fn show_sizes(&mut self) {
        let chosen = self.chosen();
        let folder = match (chosen.as_slice(), &self.at) {
            ([one], _) if one.entry.folder && one.item.is_none() => one.path.clone(),
            (_, at) => match at.folder() {
                Some(at) => at.to_owned(),
                None => return,
            },
        };
        self.stop_looking();
        self.sizes.known.clear();
        self.sizes.top.clone_from(&folder);
        self.window.set_sizes_open(true);
        self.count_in(folder, None);
    }

    pub(super) fn hide_sizes(&mut self) {
        self.sizes.turn.fetch_add(1, Relaxed);
        self.window.set_sizes_open(false);
        self.window.invoke_take_keys();
    }

    fn count_in(&mut self, folder: PathBuf, at: Option<OsString>) {
        let turn = self.sizes.turn.fetch_add(1, Relaxed) + 1;
        let known = self.sizes.known.get(&folder).cloned();
        self.sizes.at = at;
        self.sizes.folder.clone_from(&folder);
        self.window.set_sizes_busy(known.is_none());
        self.window.set_sizes_problem("".into());
        let there = known.is_some();
        self.sizes.parts = known.unwrap_or_default();
        self.show_parts();
        if there {
            return;
        }
        let newest = self.sizes.turn.clone();
        thread::spawn(move || {
            let mut parts: HashMap<OsString, Part> = HashMap::new();
            let mut told = Instant::now();
            let counted = usage::count(&folder, &mut |part, _| {
                // Told of often, so only what is new is kept until it is time.
                parts.insert(part.name.clone(), part.clone());
                if told.elapsed() >= PAUSE {
                    told = Instant::now();
                    let new = std::mem::take(&mut parts);
                    later(move |app| app.counted(turn, new, None));
                }
                newest.load(Relaxed) == turn
            });
            let problem = counted.err().map(|e| work::reason(&e));
            later(move |app| app.counted(turn, parts, Some(problem)));
        });
    }

    /// Some parts have grown, and `end` is there once it is over.
    fn counted(&mut self, turn: u64, new: HashMap<OsString, Part>, end: Option<Option<String>>) {
        if turn != self.sizes.turn.load(Relaxed) {
            return;
        }
        self.sizes.parts.extend(new);
        if let Some(problem) = end {
            self.window.set_sizes_busy(false);
            match problem {
                Some(why) => self.window.set_sizes_problem(why.into()),
                None => {
                    let (folder, parts) = (self.sizes.folder.clone(), self.sizes.parts.clone());
                    self.sizes.known.insert(folder, parts);
                }
            }
        }
        self.show_parts();
    }

    fn show_parts(&mut self) {
        let mut all: Vec<&Part> = self.sizes.parts.values().collect();
        all.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        let total: u64 = all.iter().map(|p| p.bytes).sum();
        let unread: u64 = all.iter().map(|p| p.unread).sum();
        let most = all.first().map_or(0, |p| p.bytes).max(1);
        all.truncate(MOST);
        let rows = all.iter().map(|part| {
            let files = match part.files {
                _ if part.other_disk => "Another disk".to_owned(),
                1 => "1 file".into(),
                n => format!("{n} files"),
            };
            Sized {
                title: part.name.to_string_lossy().as_ref().into(),
                folder: part.folder,
                size: show::size(part.bytes).into(),
                note: if part.folder { files } else { String::new() }.into(),
                part: part.bytes as f32 / most as f32,
            }
        });
        let rows: Vec<_> = rows.collect();
        self.sizes.names = all.iter().map(|p| p.name.clone()).collect();
        let w = &self.window;
        // Changed in place, so that the bars can grow.
        let old = w.get_sizes_rows();
        if old.row_count() == rows.len() {
            for (n, row) in rows.into_iter().enumerate() {
                if old.row_data(n).as_ref() != Some(&row) {
                    old.set_row_data(n, row);
                }
            }
        } else {
            w.set_sizes_rows(list(rows));
        }
        let mut note = show::size(total);
        if let Ok(free) = disk::room(&self.sizes.folder) {
            note += &format!(" here, {} free on this disk", show::size(free));
        }
        match unread {
            0 => {}
            1 => note += ". 1 folder could not be read",
            n => note += &format!(". {n} folders could not be read"),
        }
        w.set_sizes_note(note.into());
        w.set_sizes_path(self.sizes.folder.to_string_lossy().as_ref().into());
        w.set_sizes_deeper(self.sizes.folder != self.sizes.top);
        self.show_size_at();
    }

    fn size_at(&self) -> usize {
        let at = self.sizes.at.as_ref();
        let place = at.and_then(|at| self.sizes.names.iter().position(|n| n == at));
        place.unwrap_or(0)
    }

    fn show_size_at(&self) {
        self.window.set_sizes_at(self.size_at() as i32);
    }

    /// Look into this folder.
    pub(super) fn look_into(&mut self, n: usize) {
        let part = self
            .sizes
            .names
            .get(n)
            .and_then(|n| self.sizes.parts.get(n));
        if let Some(part) = part.filter(|p| p.folder && !p.other_disk) {
            let folder = self.sizes.folder.join(&part.name);
            self.count_in(folder, None);
        }
    }

    pub(super) fn out_of_size(&mut self) {
        if self.sizes.folder == self.sizes.top {
            return;
        }
        let from = self.sizes.folder.file_name().map(Into::into);
        if let Some(up) = self.sizes.folder.parent() {
            self.count_in(up.to_owned(), from);
        }
    }

    /// Show it among the files, where something can be done about it.
    pub(super) fn go_to_size(&mut self, n: usize) {
        let folder = self.sizes.folder.clone();
        let name = self.sizes.names.get(n).cloned();
        self.hide_sizes();
        self.go(Location::Folder(folder), true);
        self.wanted = name;
    }

    pub(super) fn sizes_key(&mut self, text: &str) {
        let is = |key: Key| text == char::from(key).to_string();
        let (at, last) = (self.size_at(), self.sizes.names.len().saturating_sub(1));
        let to = match () {
            () if is(Key::Escape) => return self.hide_sizes(),
            () if is(Key::Return) || is(Key::RightArrow) => return self.look_into(at),
            () if is(Key::Backspace) || is(Key::LeftArrow) => return self.out_of_size(),
            () if text == " " => return self.go_to_size(at),
            () if is(Key::DownArrow) => (at + 1).min(last),
            () if is(Key::UpArrow) => at.saturating_sub(1),
            () if is(Key::Home) => 0,
            () if is(Key::End) => last,
            () => return,
        };
        self.sizes.at = self.sizes.names.get(to).cloned();
        self.show_size_at();
    }

    /// For scripts.
    pub(super) fn sizes_state(&self) -> Option<Value> {
        let w = &self.window;
        w.get_sizes_open().then(|| {
            let parts = self.sizes.names.iter().filter_map(|n| {
                let part = self.sizes.parts.get(n)?;
                Some(json!({ "name": n.to_string_lossy(), "bytes": part.bytes, "files": part.files }))
            });
            json!({ "path": self.sizes.folder.to_string_lossy(), "counting": w.get_sizes_busy(),
                "at": self.size_at(), "parts": parts.collect::<Vec<_>>() })
        })
    }
}
