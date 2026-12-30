//! Showing only some kinds, sizes or ages, and keeping that in the sidebar.

use std::path::PathBuf;

use breadbin_core::{
    config::{self, Arrange, Saved},
    filter::{Age, Filter, Size, Sort},
};
use serde_json::{Value, json};

use super::{App, Asked, Choice, Location, choice, config_path, list, primary};

/// Before the name of a filter in the sidebar.
pub const FILTER: &str = "filter:";

const KINDS: [(Sort, &str, &str); 7] = [
    (Sort::Folders, "folder", "Folders"),
    (Sort::Pictures, "cam", "Pictures"),
    (Sort::Videos, "play", "Videos"),
    (Sort::Music, "music", "Music"),
    (Sort::Documents, "note", "Documents"),
    (Sort::Archives, "box", "Archives"),
    (Sort::Code, "term", "Code"),
];
const SIZES: [(Size, &str); 3] = [
    (Size::Small, "Up to 1 MB"),
    (Size::Medium, "1 to 100 MB"),
    (Size::Large, "More than 100 MB"),
];
const AGES: [(Age, &str); 5] = [
    (Age::Day, "In the last day"),
    (Age::Week, "In the last week"),
    (Age::Month, "In the last month"),
    (Age::Year, "In the last year"),
    (Age::Older, "More than a year ago"),
];

impl App {
    pub(super) fn turn_filter(&mut self) {
        if self.window.get_filter_open() {
            self.set_filter(Filter::default());
            self.window.set_filter_open(false);
        } else {
            self.window.set_filter_open(true);
        }
    }

    pub(super) fn set_filter(&mut self, filter: Filter) {
        self.filter = filter;
        self.fill();
        self.show_filter();
        self.fill_places();
    }

    /// What the bar says. It is there for as long as something is left out.
    pub(super) fn show_filter(&self) {
        let (w, f) = (&self.window, self.filter);
        let kind = KINDS.iter().find(|k| Some(k.0) == f.kind);
        w.set_filter_kind(kind.map_or("", |k| k.2).into());
        let size = SIZES.iter().find(|s| Some(s.0) == f.size);
        w.set_filter_size(size.map_or("", |s| s.1).into());
        let age = AGES.iter().find(|a| Some(a.0) == f.changed);
        w.set_filter_age(age.map_or("", |a| a.1).into());
        if !f.is_empty() {
            w.set_filter_open(true);
        }
    }

    /// Offer what can be chosen for one part of the filter.
    pub(super) fn offer_filter(&mut self, part: &str) {
        let f = self.filter;
        let entry = |n: String, icon: &str, text: &str, on: bool| Choice {
            icon: if on { "check" } else { icon }.into(),
            ..choice(&format!("filter_{part}:{n}"), text)
        };
        let mut all = vec![entry("any".into(), "", "Any", false)];
        let numbered = |n: usize| n.to_string();
        match part {
            "kind" => all.extend(
                (KINDS.iter().enumerate())
                    .map(|(n, k)| entry(numbered(n), k.1, k.2, f.kind == Some(k.0))),
            ),
            "size" => all.extend(
                (SIZES.iter().enumerate())
                    .map(|(n, s)| entry(numbered(n), "", s.1, f.size == Some(s.0))),
            ),
            _ => all.extend(
                (AGES.iter().enumerate())
                    .map(|(n, a)| entry(numbered(n), "", a.1, f.changed == Some(a.0))),
            ),
        }
        self.window.set_menu(list(all));
        self.window.set_menu_open(true);
    }

    pub(super) fn choose_filter(&mut self, part: &str, n: &str) {
        let n = n.parse::<usize>().ok();
        let mut filter = self.filter;
        match part {
            "kind" => filter.kind = n.and_then(|n| Some(KINDS.get(n)?.0)),
            "size" => filter.size = n.and_then(|n| Some(SIZES.get(n)?.0)),
            _ => filter.changed = n.and_then(|n| Some(AGES.get(n)?.0)),
        }
        self.set_filter(filter);
    }

    pub(super) fn ask_filter_name(&mut self) {
        if self.filter.is_empty() || !matches!(self.at, Location::Folder(_)) {
            return self.fail("Choose what to show first");
        }
        let (kind, folder) = (
            self.window.get_filter_kind(),
            self.window.get_folder_title(),
        );
        let name = match kind.as_str() {
            "" => format!("Some of {folder}"),
            kind => format!("{kind} in {folder}"),
        };
        let end = name.len() as i32;
        let choices = vec![primary("ok", "Keep it"), choice("", "Cancel")];
        let text = "It goes in the sidebar, for this folder.";
        let name = Some((name, end));
        self.ask(
            Asked::KeepFilter,
            "Keep this filter",
            text,
            name,
            false,
            choices,
        );
    }

    pub(super) fn keep_filter(&mut self, name: &str) {
        let name = name.trim();
        let Location::Folder(at) = &self.at else {
            return;
        };
        let Some(folder) = self.as_item(at) else {
            return self.fail("The config file cannot hold the name of this folder");
        };
        let saved = Saved {
            name: name.into(),
            folder: if folder == "home" { "~".into() } else { folder },
            kind: self.filter.kind,
            size: self.filter.size,
            changed: self.filter.changed,
        };
        let items = &self.config.sidebar.items;
        let other = |i: &String| i != "disks" && i != "trash";
        let at = items.iter().rposition(other).map_or(0, |n| n + 1);
        let text = config_path().and_then(|p| std::fs::read_to_string(p).ok());
        let new = config::add_filter(&text.unwrap_or_default(), &saved)
            .and_then(|t| config::arrange(&t, Arrange::Add(at, format!("{FILTER}{name}"))));
        match new {
            Ok(text) => self.save_config(Ok(text)),
            // What was typed is wrong, and not the file.
            Err(why) => self.fail(&why),
        }
    }

    fn saved_folder(&self, saved: &Saved) -> PathBuf {
        match saved.folder.strip_prefix('~') {
            Some(rest) => self.home.join(rest.trim_start_matches('/')),
            None => PathBuf::from(&saved.folder),
        }
    }

    /// By its item in the sidebar.
    pub(super) fn saved_filter(&self, item: &str) -> Option<&Saved> {
        let name = item.strip_prefix(FILTER)?;
        self.config.filters.iter().find(|f| f.name == name)
    }

    pub(super) fn is_filter_here(&self, item: &str) -> bool {
        self.saved_filter(item).is_some_and(|saved| {
            let folder = self.saved_folder(saved);
            saved.filter() == self.filter
                && matches!(&self.at, Location::Folder(at) if *at == folder)
        })
    }

    pub(super) fn go_to_filter(&mut self, item: &str) {
        if let Some(saved) = self.saved_filter(item).cloned() {
            self.go(Location::Folder(self.saved_folder(&saved)), true);
            self.set_filter(saved.filter());
        }
    }

    /// For scripts.
    pub(super) fn filter_state(&self) -> Option<Value> {
        let f = self.filter;
        self.window.get_filter_open().then(|| {
            json!({ "kind": f.kind.map(Sort::id), "size": f.size.map(Size::id),
                "changed": f.changed.map(Age::id) })
        })
    }

    pub(super) fn filter_from(&mut self, request: &Value) -> Result<(), String> {
        let mut wanted = request.clone();
        if let Some(all) = wanted.as_object_mut() {
            all.remove("request");
        }
        self.set_filter(serde_json::from_value(wanted).map_err(|e| e.to_string())?);
        Ok(())
    }
}
