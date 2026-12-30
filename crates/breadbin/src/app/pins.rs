//! Folders in the sidebar: adding, moving and taking them away.

use std::path::{Path, PathBuf};

use breadbin_core::config::{self, Arrange};
use slint::{ComponentHandle, Model};

use super::{App, Choice, Location, choice, config_path, filters::FILTER, list};
use crate::Theme;

/// So close to the edge of a place means between two of them.
const EDGE: f32 = 7.0;

impl App {
    /// As it is written in the config file.
    pub(super) fn as_item(&self, path: &Path) -> Option<String> {
        match path.strip_prefix(&self.home) {
            Ok(rest) if rest.as_os_str().is_empty() => Some("home".into()),
            Ok(rest) => rest.to_str().map(|r| format!("~/{r}")),
            Err(_) => path.to_str().map(Into::into),
        }
    }

    /// Where it is in the config file, if it is in the sidebar by itself.
    fn pinned(&self, path: &Path) -> Option<usize> {
        let places = self.window.get_places();
        let mut found = places.iter().filter(|p| Path::new(p.path.as_str()) == path);
        let items = &self.config.sidebar.items;
        found.find_map(|p| {
            let item = usize::try_from(p.item).ok()?;
            (items.get(item)? != "disks").then_some(item)
        })
    }

    fn arrange(&mut self, how: Arrange) {
        let text = config_path().and_then(|p| std::fs::read_to_string(p).ok());
        let new = config::arrange(&text.unwrap_or_default(), how);
        self.save_config(new);
    }

    /// The item that a gap between two places is before.
    fn item_at(&self, gap: usize) -> usize {
        let places = self.window.get_places();
        let item = |n: usize| places.row_data(n).map(|p| p.item as usize);
        item(gap).unwrap_or_else(|| {
            let last = places.row_count().checked_sub(1).and_then(item);
            last.map_or(0, |n| n + 1)
        })
    }

    pub(super) fn pin_at(&mut self, paths: &[PathBuf], gap: usize) {
        let mut at = self.item_at(gap);
        for path in paths {
            if let Some(from) = self.pinned(path) {
                self.arrange(Arrange::Move(from, at));
                at += usize::from(from >= at);
            } else if let Some(item) = self.as_item(path) {
                self.arrange(Arrange::Add(at, item));
                at += 1;
            } else {
                self.fail("The config file cannot hold that name");
            }
        }
    }

    pub(super) fn pin(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if self.pinned(path).is_some() {
                continue;
            }
            // After the other folders.
            let items = &self.config.sidebar.items;
            let folder = |i: &String| i != "disks" && i != "trash";
            let at = items.iter().rposition(folder).map_or(0, |n| n + 1);
            match self.as_item(path) {
                Some(item) => self.arrange(Arrange::Add(at, item)),
                None => self.fail("The config file cannot hold that name"),
            }
        }
    }

    pub(super) fn unpin(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if let Some(at) = self.pinned(path) {
                self.arrange(Arrange::Remove(at));
            }
        }
    }

    /// What pinning is about: the chosen folders, or the one that is shown.
    pub(super) fn to_pin(&self) -> Vec<PathBuf> {
        let chosen = self.chosen();
        match (&self.at, chosen.is_empty()) {
            (Location::Trash, _) => Vec::new(),
            (Location::Folder(at), true) => vec![at.clone()],
            _ if chosen.iter().all(|s| s.entry.folder) => self.chosen_paths(),
            _ => Vec::new(),
        }
    }

    pub(super) fn all_pinned(&self) -> bool {
        let all = self.to_pin();
        !all.is_empty() && all.iter().all(|p| self.pinned(p).is_some())
    }

    pub(super) fn turn_pin(&mut self) {
        let all = self.to_pin();
        if self.all_pinned() {
            self.unpin(&all);
        } else {
            self.pin(&all);
        }
    }

    /// The user moved a place to a gap.
    pub(super) fn move_place(&mut self, place: usize, gap: usize) {
        let from = self.window.get_places().row_data(place);
        if let (Some(from), true) = (from, self.pick.is_none()) {
            let to = self.item_at(gap);
            self.arrange(Arrange::Move(from.item as usize, to));
        }
    }

    pub(super) fn place_menu(&mut self, place: usize, x: f32, y: f32) {
        let Some(place) = self.window.get_places().row_data(place) else {
            return;
        };
        let item = self.config.sidebar.items.get(place.item as usize).cloned();
        let (Some(item), true) = (item, self.pick.is_none()) else {
            return;
        };
        let entry = |id: String, icon: &str, text: &str| Choice {
            icon: icon.into(),
            ..choice(&id, text)
        };
        let mut entries = Vec::new();
        if Path::new(place.path.as_str()).is_absolute() {
            entries.push(entry(
                format!("place_tab:{}", place.path),
                "pip",
                "Open in a new tab",
            ));
        }
        if !place.eject.is_empty() {
            entries.push(entry(place.eject.to_string(), "eject", "Eject"));
        }
        let text = if item == "disks" {
            "Hide disks"
        } else {
            "Remove from the sidebar"
        };
        entries.push(entry(format!("place_off:{item}"), "pin", text));
        self.window.set_menu(list(entries));
        self.window.set_menu_x(x);
        self.window.set_menu_y(y);
        self.window.set_menu_open(true);
    }

    pub(super) fn drop_item(&mut self, item: &str) {
        let items = &self.config.sidebar.items;
        let Some(at) = items.iter().position(|i| i == item) else {
            return;
        };
        let text = config_path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut new = config::arrange(&text.unwrap_or_default(), Arrange::Remove(at));
        // Nothing else would show a filter.
        if let Some(name) = item.strip_prefix(FILTER) {
            new = new.and_then(|t| config::drop_filter(&t, name));
        }
        self.save_config(new);
    }

    /// The gap in the sidebar that folders dragged from here would go to.
    pub(super) fn gap_under_mouse(&self) -> Option<usize> {
        let folders = !self.dragged.is_empty() && self.dragged.iter().all(|p| p.is_dir());
        if !folders || self.pick.is_some() {
            return None;
        }
        let (w, (x, y)) = (&self.window, self.mouse);
        let window = w.window().size().to_logical(w.window().scale_factor());
        let inside = match w.get_sidebar().as_str() {
            "left" => x < w.get_sidebar_width(),
            "right" => x >= window.width - w.get_sidebar_width(),
            _ => false,
        };
        let (top, bottom) = (w.get_sidebar_top(), w.get_sidebar_bottom());
        if !inside || y < top || y >= bottom {
            return None;
        }
        let theme = w.global::<Theme>();
        let each = theme.get_size_button() + theme.get_space_adjacent();
        gap(
            y - top - theme.get_space_base(),
            each,
            w.get_places().row_count(),
        )
    }
}

/// The gap at this height, or none if it is on a place.
fn gap(y: f32, each: f32, places: usize) -> Option<usize> {
    let end = each * places as f32;
    if y >= end {
        return Some(places);
    }
    let nearest = (y / each).round().max(0.0);
    ((y - nearest * each).abs() <= EDGE || y < 0.0).then_some(nearest as usize)
}

#[cfg(test)]
mod tests {
    use super::gap;

    #[test]
    fn a_gap_is_near_an_edge() {
        assert_eq!(gap(-5.0, 36.0, 3), Some(0));
        assert_eq!(gap(3.0, 36.0, 3), Some(0));
        assert_eq!(gap(18.0, 36.0, 3), None);
        assert_eq!(gap(33.0, 36.0, 3), Some(1));
        assert_eq!(gap(90.0, 36.0, 3), None);
        assert_eq!(gap(300.0, 36.0, 3), Some(3));
        assert_eq!(gap(5.0, 36.0, 0), Some(0));
    }
}
