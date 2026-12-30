//! How things are written in the window.

use std::{collections::HashMap, fs, time::SystemTime};

use breadbin_core::{config::Act, config::Column, folder::Entry};
use chrono::{DateTime, Datelike, Local};

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let (mut n, mut unit) = (bytes as f64, 0);
    // Counted as disks are sold, and rounded before choosing the unit.
    while n >= 999.5 && unit + 1 < UNITS.len() {
        n /= 1000.0;
        unit += 1;
    }
    let places = usize::from(unit > 0 && n < 9.95);
    format!("{n:.places$} {}", UNITS[unit])
}

pub fn time(when: SystemTime, now: DateTime<Local>) -> String {
    let when = DateTime::<Local>::from(when);
    let form = if when.date_naive() == now.date_naive() {
        "Today, %H:%M"
    } else if when.year() == now.year() {
        "%-d %b, %H:%M"
    } else {
        "%-d %b %Y"
    };
    when.format(form).to_string()
}

pub fn permissions(mode: u32) -> String {
    let letters = "rwxrwxrwx".chars().enumerate();
    let on = |i: usize| mode & (0o400 >> i) != 0;
    letters.map(|(i, c)| if on(i) { c } else { '-' }).collect()
}

/// The names of the people on this computer.
pub fn people() -> HashMap<u32, String> {
    let text = fs::read_to_string("/etc/passwd").unwrap_or_default();
    let person = |line: &str| {
        let mut parts = line.split(':');
        let name = parts.next()?.to_owned();
        Some((parts.nth(1)?.parse().ok()?, name))
    };
    text.lines().filter_map(person).collect()
}

pub fn kind(entry: &Entry) -> String {
    match entry.ending() {
        _ if entry.folder => "Folder".into(),
        _ if entry.broken => "Broken link".into(),
        ending if ending.is_empty() => "File".into(),
        ending => ending.to_uppercase(),
    }
}

pub fn icon(entry: &Entry) -> &'static str {
    if entry.folder {
        return "folder";
    }
    match entry.ending().as_str() {
        _ if entry.broken => "x",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "avif" | "heic" | "bmp" => "cam",
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" => "music",
        "mp4" | "mkv" | "webm" | "mov" | "avi" => "play",
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "bz2" | "iso" => "box",
        "sh" | "py" | "rs" | "lua" | "js" | "ts" | "c" | "h" | "cpp" | "go" | "toml" | "json" => {
            "term"
        }
        _ => "note",
    }
}

pub fn title(column: Column) -> &'static str {
    match column {
        Column::Name => "Name",
        Column::Size => "Size",
        Column::Kind => "Kind",
        Column::Modified => "Changed",
        Column::Created => "Made",
        Column::Owner => "Owner",
        Column::Permissions => "Permissions",
    }
}

/// As it is in the config file.
pub fn id(column: Column) -> &'static str {
    match column {
        Column::Name => "name",
        Column::Size => "size",
        Column::Kind => "kind",
        Column::Modified => "modified",
        Column::Created => "created",
        Column::Owner => "owner",
        Column::Permissions => "permissions",
    }
}

pub fn usual_width(column: Column) -> u32 {
    match column {
        Column::Name => 0,
        Column::Size | Column::Kind | Column::Owner => 100,
        Column::Modified | Column::Created => 140,
        Column::Permissions => 110,
    }
}

/// What an action is called in the config file, its icon and its words.
pub fn act(act: Act) -> (&'static str, &'static str, &'static str) {
    match act {
        Act::Back => ("back", "prev", "Back"),
        Act::Forward => ("forward", "next", "Forward"),
        Act::Up => ("up", "arrow", "Up"),
        Act::Refresh => ("refresh", "boot", "Read again"),
        Act::Look => ("look", "search", "Quick look"),
        Act::Open => ("open", "arrow", "Open"),
        Act::NewFolder => ("new_folder", "folder", "New folder"),
        Act::Cut => ("cut", "mark", "Cut"),
        Act::Copy => ("copy", "note", "Copy"),
        Act::Paste => ("paste", "tray", "Paste"),
        Act::Rename => ("rename", "pen", "Rename"),
        Act::Trash => ("trash", "x", "Move to trash"),
        Act::Erase => ("erase", "x", "Delete for good"),
        Act::Undo => ("undo", "undo", "Undo"),
        Act::Redo => ("redo", "next", "Do again"),
        Act::NewFile => ("new_file", "note", "New file"),
        Act::Duplicate => ("duplicate", "note", "Duplicate"),
        Act::EmptyTrash => ("empty_trash", "x", "Empty the trash"),
        Act::History => ("history", "undo", "Undo history"),
        Act::SelectAll => ("select_all", "check", "Select all"),
        Act::Search => ("search", "search", "Search"),
        Act::Path => ("path", "pen", "Type a path"),
        Act::View => ("view", "panel", "List or grid"),
        Act::Hidden => ("hidden", "hide", "Hidden files"),
        Act::Terminal => ("terminal", "term", "Open terminal here"),
        Act::CopyPath => ("copy_path", "text", "Copy path"),
        Act::OpenWith => ("open_with", "bolt", "Open with"),
        Act::Extract => ("extract", "box", "Extract here"),
        Act::Compress => ("compress", "box", "Compress"),
        Act::Properties => ("properties", "gear", "Properties"),
        Act::Columns => ("columns", "panel", "Columns"),
        Act::Related => ("related", "search", "Find related files"),
        Act::Shelve => ("shelve", "tray", "Put on the shelf"),
        Act::Filter => ("filter", "mark", "Show only some"),
        Act::Sizes => ("sizes", "shelf", "What takes up space"),
        Act::Palette => ("palette", "search", "Find an action"),
        Act::Pin => ("pin", "pin", "Add to the sidebar"),
        Act::OnlyHere => ("only_here", "pin", "Look different only here"),
        Act::NewTab => ("new_tab", "pip", "Open in a new tab"),
        Act::CloseTab => ("close_tab", "x", "Close the tab"),
        Act::Split => ("split", "panel", "Two sides, or one"),
        Act::OtherSide => ("other_side", "next", "Other side"),
        Act::CopyAcross => ("copy_across", "note", "Copy to the other side"),
        Act::MoveAcross => ("move_across", "arrow", "Move to the other side"),
        Act::NextTab => ("next_tab", "next", "Next tab"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_short() {
        for (bytes, wanted) in [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 kB"),
            (9_960, "10 kB"),
            (999_600, "1.0 MB"),
            (45_000_000, "45 MB"),
            (u64::MAX, "18446744 TB"),
        ] {
            assert_eq!(size(bytes), wanted);
        }
    }

    #[test]
    fn permissions_are_spelled_out() {
        assert_eq!(permissions(0o100_754), "rwxr-xr--");
    }
}
