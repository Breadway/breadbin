//! One field to find anything that can be done now, or a folder to go to.

use std::{collections::HashSet, path::Path};

use breadbin_core::{
    archive,
    config::{Act as Do, View},
};
use serde_json::{Value, json};
use slint::{Model, platform::Key};

use super::{ALL, App, Location, list};
use crate::{Found, show, talk};

/// Nobody reads on after this many.
const MOST: usize = 60;

#[derive(Default)]
pub struct Palette {
    /// What each row that is shown does, as for the menu.
    ids: Vec<String>,
    at: usize,
}

/// How well a name fits what was written, less is better. All words have to
/// be in it.
fn fit(name: &str, words: &[String]) -> Option<usize> {
    let name = name.to_lowercase();
    if !words.iter().all(|w| name.contains(w.as_str())) {
        return None;
    }
    let Some(first) = words.first() else {
        return Some(0);
    };
    let starts = |part: &str| part.starts_with(first.as_str());
    Some(if starts(&name) {
        0
    } else if name.split(|c: char| !c.is_alphanumeric()).any(starts) {
        1
    } else {
        2
    })
}

impl App {
    /// Whether it would do something now. Unlike in the menu, it does not
    /// matter whether it is about what is selected.
    fn can(&self, act: Do) -> bool {
        let chosen = self.chosen();
        let some = !chosen.is_empty();
        let trash = self.at == Location::Trash;
        let folder = matches!(self.at, Location::Folder(_));
        self.may(act)
            && match act {
                Do::Palette => false,
                Do::Back => !self.back.is_empty(),
                Do::Forward => !self.forward.is_empty(),
                Do::Up => !trash,
                Do::Open | Do::Cut | Do::Copy | Do::Rename | Do::Shelve => some && !trash,
                Do::Trash | Do::Erase => some,
                Do::OpenWith => some && !trash && chosen.iter().all(|s| !s.entry.folder),
                Do::Look => self.current.is_some(),
                Do::CopyAcross | Do::MoveAcross => some && !trash && self.other.is_some(),
                Do::OtherSide => self.other.is_some(),
                Do::NextTab => self.tabs.len() > 1,
                Do::Compress | Do::Duplicate => some && folder,
                Do::Related => {
                    let file = chosen.len() == 1 && !chosen[0].entry.folder;
                    file && !trash && talk::has_breadsearch()
                }
                Do::Extract => {
                    some && folder && chosen.iter().all(|s| archive::is_archive(&s.path))
                }
                Do::Paste | Do::NewFolder | Do::NewFile | Do::OnlyHere => folder,
                Do::Undo => !self.done.is_empty(),
                Do::Redo => self.can_redo() > 0,
                Do::Pin => !self.to_pin().is_empty(),
                Do::Columns => self.here().view == View::List,
                Do::Path | Do::Properties | Do::CopyPath | Do::Sizes => !trash,
                _ => true,
            }
    }

    pub(super) fn show_palette(&mut self) {
        self.stop_looking();
        self.window.set_palette_text("".into());
        self.window.set_palette_open(true);
        self.search_palette();
    }

    pub(super) fn hide_palette(&mut self) {
        self.window.set_palette_open(false);
        self.window.invoke_take_keys();
    }

    /// Something else was written.
    pub(super) fn search_palette(&mut self) {
        let text = self.window.get_palette_text().to_lowercase();
        let words: Vec<String> = text.split_whitespace().map(Into::into).collect();
        let mut all: Vec<(usize, String, Found)> = Vec::new();
        let mut add = |id: String, icon: &str, title: &str, note: &str, alarm: bool| {
            if let Some(fit) = fit(title, &words) {
                let found = Found {
                    icon: icon.into(),
                    title: title.into(),
                    note: note.into(),
                    alarm,
                };
                all.push((fit, id, found));
            }
        };
        let keys = self.config.all_keys();
        for act in ALL.iter().filter(|a| self.can(**a)) {
            let (id, icon, mut title) = show::act(*act);
            if *act == Do::Pin && self.all_pinned() {
                title = "Remove from the sidebar";
            }
            let key = keys.iter().find(|(a, _)| a == act);
            let key = key.map(|(_, k)| k.as_str()).unwrap_or_default();
            add(
                id.into(),
                icon,
                title,
                key,
                *act == Do::Erase || *act == Do::EmptyTrash,
            );
        }
        if self.pick.is_none() {
            let chosen = self.chosen();
            for (n, own) in self.config.actions.iter().enumerate() {
                let is = |ending: &str| own.endings.iter().any(|e| e.to_lowercase() == ending);
                let fits = own.endings.is_empty() || chosen.iter().all(|s| is(&s.entry.ending()));
                if !chosen.is_empty() && fits {
                    add(format!("own:{n}"), "bolt", &own.name, "Your own", false);
                }
            }
        }
        // Folders: in the sidebar, where the user has been, and in this one.
        let mut known = HashSet::new();
        for place in self.window.get_places().iter() {
            if !place.here && known.insert(place.path.to_string()) {
                add(
                    format!("goto:{}", place.path),
                    &place.icon,
                    &place.title,
                    "Go to",
                    false,
                );
            }
        }
        let been = self.back.iter().rev().chain(&self.forward);
        let been = been.filter(|at| **at != self.at).filter_map(|at| match at {
            Location::Folder(path) => Some(path.as_path()),
            _ => None,
        });
        // All that are here would only be in the way before anything is written.
        let here = self.seen.iter().map(|i| &self.all[*i]);
        let here = here.filter(|s| !words.is_empty() && s.entry.folder && s.item.is_none());
        for path in been.chain(here.map(|s| s.path.as_path())) {
            // Only names that can be handed on as text.
            let Some(text) = path.to_str().filter(|t| !known.contains(*t)) else {
                continue;
            };
            known.insert(text.to_owned());
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            let parent = path.parent().unwrap_or(Path::new("/")).to_string_lossy();
            add(format!("goto:{text}"), "folder", &name, &parent, false);
        }
        // Those that fit equally well stay in this order.
        all.sort_by_key(|(fit, ..)| *fit);
        all.truncate(MOST);
        let (ids, rows): (Vec<_>, Vec<_>) = all.into_iter().map(|(_, id, f)| (id, f)).unzip();
        self.palette = Palette { ids, at: 0 };
        self.window.set_palette_rows(list(rows));
        self.window.set_palette_at(0);
    }

    /// Up, down and Escape. False if the field should have the key.
    pub(super) fn palette_key(&mut self, text: &str) -> bool {
        let is = |key: Key| text == char::from(key).to_string();
        let count = self.palette.ids.len();
        match () {
            () if is(Key::Escape) => self.hide_palette(),
            () if is(Key::DownArrow) || is(Key::Tab) => {
                self.palette.at = (self.palette.at + 1) % count.max(1);
            }
            () if is(Key::UpArrow) || is(Key::Backtab) => {
                self.palette.at = (self.palette.at + count.max(1) - 1) % count.max(1);
            }
            () => return false,
        }
        self.window.set_palette_at(self.palette.at as i32);
        true
    }

    /// Do this one, or the one that has the keys if it is below 0.
    pub(super) fn run_palette(&mut self, n: i32) {
        let n = usize::try_from(n).unwrap_or(self.palette.at);
        if let Some(id) = self.palette.ids.get(n).cloned() {
            self.hide_palette();
            self.run(&id);
        }
    }

    /// For scripts.
    pub(super) fn palette_state(&self) -> Option<Value> {
        self.window.get_palette_open().then(|| {
            let rows = self.window.get_palette_rows();
            let rows = rows
                .iter()
                .map(|r| json!([r.title.as_str(), r.note.as_str()]));
            json!({ "found": rows.collect::<Vec<_>>(), "at": self.palette.at })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn the_start_fits_best() {
        let fit = |name: &str, text: &str| {
            let words: Vec<String> = text.split_whitespace().map(Into::into).collect();
            fit(name, &words)
        };
        assert_eq!(fit("New folder", "new"), Some(0));
        assert_eq!(fit("New folder", "fold"), Some(1));
        assert_eq!(fit("New folder", "older"), Some(2));
        assert_eq!(fit("New folder", "fo ne"), Some(1));
        assert_eq!(fit("New folder", "new file"), None);
        assert_eq!(fit("\u{c9}t\u{e9}", "\u{e9}t"), Some(0));
        assert_eq!(fit("anything", ""), Some(0));
    }
}
