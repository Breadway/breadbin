//! The one file with every setting. What is left out has a good default.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;
pub use toml_edit::{Array, InlineTable, Value};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use crate::{
    disk::{self, discard, part_in},
    filter::{self, Filter},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    List,
    Grid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Click {
    Single,
    Double,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Name,
    Size,
    Kind,
    Modified,
    Created,
    Owner,
    Permissions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Top,
    Bottom,
    Left,
    Right,
    Hidden,
}

/// What happens to files that are dropped on a folder here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dropping {
    Ask,
    Move,
    Copy,
}

/// How things move, by the names that Knead has for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    Usual,
    Calm,
    Quick,
    Bouncy,
    None,
}

/// Everything the window can do, for buttons, the menu and keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Back,
    Forward,
    Up,
    Refresh,
    Open,
    OpenWith,
    /// What is in it, without opening it.
    Look,
    NewTab,
    CloseTab,
    NextTab,
    /// Two folders beside each other, or one again.
    Split,
    OtherSide,
    /// To the folder on the other side.
    CopyAcross,
    MoveAcross,
    NewFolder,
    NewFile,
    /// A copy beside it.
    Duplicate,
    EmptyTrash,
    Cut,
    Copy,
    Paste,
    Rename,
    Trash,
    Erase,
    Undo,
    Redo,
    /// Everything that was done, to undo any of it.
    History,
    SelectAll,
    Search,
    Path,
    View,
    Hidden,
    Extract,
    Compress,
    Terminal,
    CopyPath,
    Properties,
    /// Which columns show.
    Columns,
    /// View, columns and sorting for this folder alone, or not any more.
    OnlyHere,
    /// In the sidebar, or not any more.
    Pin,
    /// Find anything that can be done.
    Palette,
    /// What takes up the room.
    Sizes,
    /// Only some kinds, sizes or ages.
    Filter,
    /// Collect it with others, to copy or move them together.
    Shelve,
    /// Files about the same, which breadsearch finds.
    Related,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sort {
    pub by: Column,
    pub descending: bool,
    pub folders_first: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bar {
    pub place: Place,
    pub left: Vec<Act>,
    pub right: Vec<Act>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sidebar {
    pub place: Place,
    pub width: u32,
    /// `home`, `trash`, `disks`, a folder such as `downloads`, or a path.
    pub items: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Menu {
    pub entries: Vec<Act>,
    /// How many show before More.
    pub most: usize,
}

/// A menu entry of the user's own.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Own {
    pub name: String,
    /// The program and its arguments. `{}` is each thing that is selected.
    #[serde(default)]
    pub run: Vec<String>,
    /// Or an event for breadd, `bread.bin.action.` and this, with the paths.
    pub tell: Option<String>,
    /// Endings it is for, such as `png`. All of them if there are none.
    #[serde(default)]
    pub endings: Vec<String>,
}

/// A filter that is kept, for the sidebar as `filter:` and its name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    pub name: String,
    pub folder: String,
    pub kind: Option<filter::Sort>,
    pub size: Option<filter::Size>,
    pub changed: Option<filter::Age>,
}

impl Saved {
    pub fn filter(&self) -> Filter {
        Filter {
            kind: self.kind,
            size: self.size,
            changed: self.changed,
        }
    }
}

/// What is different in one folder.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Special {
    pub view: Option<View>,
    pub columns: Option<Vec<Column>>,
    pub sort: Option<Sort>,
    pub hidden: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub view: View,
    pub click: Click,
    /// For files from this window. Those from other programs are copied.
    pub drop: Dropping,
    /// As in the rest of the desktop if it is left out.
    pub motion: Option<Motion>,
    pub hidden: bool,
    /// Mark files that git says something about.
    pub git: bool,
    pub icon_size: u32,
    pub row_height: u32,
    pub columns: Vec<Column>,
    pub widths: BTreeMap<Column, u32>,
    pub sort: Sort,
    pub toolbar: Bar,
    pub sidebar: Sidebar,
    pub menu: Menu,
    #[serde(rename = "action")]
    pub actions: Vec<Own>,
    #[serde(rename = "filter")]
    pub filters: Vec<Saved>,
    /// On top of the usual ones. An empty list leaves an action without a key.
    pub keys: BTreeMap<Act, Vec<String>>,
    #[serde(rename = "folder")]
    pub folders: BTreeMap<String, Special>,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            by: Column::Name,
            descending: false,
            folders_first: true,
        }
    }
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            place: Place::Top,
            left: vec![Act::Back, Act::Forward, Act::Up, Act::Path],
            right: vec![Act::Search, Act::View, Act::NewFolder],
        }
    }
}

impl Default for Sidebar {
    fn default() -> Self {
        let items = [
            "home",
            "documents",
            "downloads",
            "pictures",
            "disks",
            "trash",
        ];
        Self {
            place: Place::Left,
            width: 200,
            items: items.map(Into::into).to_vec(),
        }
    }
}

impl Default for Menu {
    fn default() -> Self {
        use Act::*;
        Self {
            entries: vec![
                Open, NewTab, OpenWith, Look, Cut, Copy, Paste, Duplicate, Shelve, Related,
                CopyAcross, MoveAcross, NewFolder, NewFile, Rename, Trash, Extract, Compress,
                Terminal, CopyPath, Filter, Sizes, Properties, Columns, OnlyHere, Pin,
            ],
            most: 8,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            view: View::List,
            click: Click::Double,
            drop: Dropping::Ask,
            motion: None,
            hidden: false,
            git: true,
            icon_size: 64,
            row_height: 34,
            columns: vec![Column::Name, Column::Size, Column::Modified],
            widths: BTreeMap::new(),
            sort: Sort::default(),
            toolbar: Bar::default(),
            sidebar: Sidebar::default(),
            menu: Menu::default(),
            actions: Vec::new(),
            filters: Vec::new(),
            keys: BTreeMap::new(),
            folders: BTreeMap::new(),
        }
    }
}

const KEYS: [(Act, &str); 32] = [
    (Act::Shelve, "Ctrl+Shift+S"),
    (Act::Filter, "Ctrl+Shift+F"),
    (Act::Sizes, "Ctrl+U"),
    (Act::Palette, "Ctrl+P"),
    (Act::Redo, "Ctrl+Y"),
    (Act::Duplicate, "Ctrl+Shift+D"),
    (Act::History, "Ctrl+Shift+Z"),
    (Act::Split, "F3"),
    (Act::OtherSide, "Tab"),
    (Act::CopyAcross, "Ctrl+Shift+C"),
    (Act::MoveAcross, "Ctrl+Shift+X"),
    (Act::Look, "Space"),
    (Act::Back, "Alt+Left"),
    (Act::Forward, "Alt+Right"),
    (Act::Up, "Alt+Up"),
    (Act::Refresh, "F5"),
    (Act::Open, "Return"),
    (Act::NewTab, "Ctrl+T"),
    (Act::CloseTab, "Ctrl+W"),
    (Act::NextTab, "Ctrl+Tab"),
    (Act::NewFolder, "Ctrl+Shift+N"),
    (Act::Cut, "Ctrl+X"),
    (Act::Copy, "Ctrl+C"),
    (Act::Paste, "Ctrl+V"),
    (Act::Rename, "F2"),
    (Act::Trash, "Delete"),
    (Act::Erase, "Shift+Delete"),
    (Act::Undo, "Ctrl+Z"),
    (Act::SelectAll, "Ctrl+A"),
    (Act::Search, "Ctrl+F"),
    (Act::Path, "Ctrl+L"),
    (Act::Hidden, "Ctrl+H"),
];

/// In one line, and without every other word it could have been.
fn explain(text: &str, error: &toml::de::Error) -> String {
    let why = error
        .message()
        .split(", expected")
        .next()
        .unwrap_or_default();
    let why = why.replace('\n', " ").replace('`', "\"");
    let before = error.span().and_then(|span| text.get(..span.start));
    before.map_or(why.clone(), |before| {
        format!("line {}: {why}", before.matches('\n').count() + 1)
    })
}

impl Config {
    /// Read settings, or say what is wrong with them and where.
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| explain(text, &e))?;
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), String> {
        let folders = self.folders.values().filter_map(|f| f.columns.as_ref());
        for columns in folders.chain([&self.columns]) {
            if !columns.contains(&Column::Name) {
                return Err("columns: name has to be one of them".into());
            }
        }
        if !(16..=512).contains(&self.icon_size) {
            return Err("icon_size must be from 16 to 512".into());
        }
        if !(18..=200).contains(&self.row_height) {
            return Err("row_height must be from 18 to 200".into());
        }
        if matches!(self.toolbar.place, Place::Left | Place::Right) {
            return Err("toolbar: place must be top, bottom or hidden".into());
        }
        if matches!(self.sidebar.place, Place::Top | Place::Bottom) {
            return Err("sidebar: place must be left, right or hidden".into());
        }
        for own in &self.actions {
            let plain = |t: &String| {
                let letter = |c: char| c.is_ascii_alphanumeric() || c == '_';
                !t.is_empty() && t.chars().all(letter)
            };
            match (&own.tell, own.run.is_empty()) {
                (None, true) => return Err(format!("action {:?}: run has no program", own.name)),
                (Some(_), false) => {
                    return Err(format!("action {:?}: use run or tell, not both", own.name));
                }
                (Some(tell), true) if !plain(tell) => {
                    return Err(format!(
                        "action {:?}: tell must be one plain word",
                        own.name
                    ));
                }
                _ => {}
            }
        }
        for (n, saved) in self.filters.iter().enumerate() {
            if saved.name.trim().is_empty() {
                return Err("filter: a name cannot be empty".into());
            }
            if self.filters[..n].iter().any(|f| f.name == saved.name) {
                return Err(format!("filter: there are two called {:?}", saved.name));
            }
        }
        let mut taken = BTreeMap::new();
        for (act, key) in self.all_keys() {
            if let Some(other) = taken.insert(key.to_lowercase(), act) {
                return Err(format!("keys: {key} is for both {other:?} and {act:?}"));
            }
        }
        Ok(())
    }

    /// Every key, with the user's in place of the usual ones.
    pub fn all_keys(&self) -> Vec<(Act, String)> {
        let usual = KEYS.iter().filter(|(act, _)| !self.keys.contains_key(act));
        let usual = usual.map(|(act, key)| (*act, (*key).to_owned()));
        let own = self.keys.iter();
        let own = own.flat_map(|(act, keys)| keys.iter().map(|k| (*act, k.clone())));
        usual.chain(own).collect()
    }

    /// The settings as they are in one folder. `~` is the home folder.
    pub fn in_folder(&self, folder: &Path, home: &Path) -> Self {
        let mut here = self.clone();
        let is = |name: &str| match name.strip_prefix('~') {
            Some(rest) => home.join(rest.trim_start_matches('/')) == folder,
            None => Path::new(name) == folder,
        };
        let special = self.folders.iter().find(|(name, _)| is(name));
        if let Some((_, special)) = special {
            let special = special.clone();
            here.view = special.view.unwrap_or(here.view);
            here.columns = special.columns.unwrap_or(here.columns);
            here.sort = special.sort.unwrap_or(here.sort);
            here.hidden = special.hidden.unwrap_or(here.hidden);
        }
        here
    }
}

/// Change one setting in the text of the file. Everything else stays as it
/// was written, comments too. Fails if the result would be wrong.
pub fn change(text: &str, path: &[&str], value: impl Into<Value>) -> Result<String, String> {
    let mut file: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    let (last, tables) = path.split_last().ok_or("there is no setting to change")?;
    let mut at: &mut dyn toml_edit::TableLike = file.as_table_mut();
    for name in tables {
        let next = at.entry(name).or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        });
        at = next
            .as_table_like_mut()
            .ok_or_else(|| format!("{name} is not a table"))?;
    }
    let mut value = value.into();
    match at.get_mut(last).and_then(Item::as_value_mut) {
        // In its place, so that comments before and after it stay.
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            at.insert(last, Item::Value(value));
        }
    }
    let text = file.to_string();
    Config::parse(&text)?;
    Ok(text)
}

/// Keep a filter, after the others.
pub fn add_filter(text: &str, saved: &Saved) -> Result<String, String> {
    let mut file: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    let mut new = Table::new();
    let parts = [
        ("name", Some(saved.name.as_str())),
        ("folder", Some(saved.folder.as_str())),
        ("kind", saved.kind.map(filter::Sort::id)),
        ("size", saved.size.map(filter::Size::id)),
        ("changed", saved.changed.map(filter::Age::id)),
    ];
    for (key, part) in parts {
        if let Some(part) = part {
            new.insert(key, Item::Value(part.into()));
        }
    }
    let all = file
        .entry("filter")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()));
    all.as_array_of_tables_mut()
        .ok_or("filter has to be written as [[filter]]")?
        .push(new);
    let text = file.to_string();
    Config::parse(&text)?;
    Ok(text)
}

pub fn drop_filter(text: &str, name: &str) -> Result<String, String> {
    let mut file: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    if let Some(all) = file
        .get_mut("filter")
        .and_then(Item::as_array_of_tables_mut)
    {
        all.retain(|t| t.get("name").and_then(Item::as_str) != Some(name));
        if all.is_empty() {
            file.remove("filter");
        }
    }
    Ok(file.to_string())
}

/// What to do with the items of the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arrange {
    /// Before the one with this number.
    Add(usize, String),
    Remove(usize),
    /// This one, to before that one.
    Move(usize, usize),
}

/// Change the items of the sidebar. Comments between them stay.
pub fn arrange(text: &str, how: Arrange) -> Result<String, String> {
    let mut items = Config::parse(text)?.sidebar.items;
    let mut file: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    let written = file
        .get_mut("sidebar")
        .and_then(Item::as_table_like_mut)
        .and_then(|t| t.get_mut("items"))
        .and_then(Item::as_array_mut);
    let Some(array) = written else {
        // Only now do the usual ones have to be written down.
        arrange_list(&mut items, how);
        let all: Array = items.into_iter().collect();
        return change(text, &["sidebar", "items"], all);
    };
    let take = |array: &mut Array, at: usize| {
        let gone = array.remove(at);
        let before = gone.decor().prefix().and_then(|p| p.as_str());
        // A comment before it may be about its neighbours.
        if let Some(comment) = before.filter(|b| b.contains('#')).map(str::to_owned) {
            if let Some(next) = array.get_mut(at) {
                let old = next.decor().prefix().and_then(|p| p.as_str());
                let new = comment + old.unwrap_or_default();
                next.decor_mut().set_prefix(new);
            } else {
                let new = comment + array.trailing().as_str().unwrap_or_default();
                array.set_trailing(new);
            }
        }
        gone.as_str().unwrap_or_default().to_owned()
    };
    match how {
        Arrange::Add(at, item) => array.insert(at.min(array.len()), item),
        Arrange::Remove(at) if at < array.len() => drop(take(array, at)),
        Arrange::Move(from, to) if from < array.len() => {
            let item = take(array, from);
            let to = to - usize::from(to > from);
            array.insert(to.min(array.len()), item);
        }
        _ => {}
    }
    let text = file.to_string();
    Config::parse(&text)?;
    Ok(text)
}

fn arrange_list(items: &mut Vec<String>, how: Arrange) {
    match how {
        Arrange::Add(at, item) => items.insert(at.min(items.len()), item),
        Arrange::Remove(at) if at < items.len() => drop(items.remove(at)),
        Arrange::Move(from, to) if from < items.len() => {
            let item = items.remove(from);
            let to = to - usize::from(to > from);
            items.insert(to.min(items.len()), item);
        }
        _ => {}
    }
}

/// Leave a folder without settings of its own.
pub fn forget(text: &str, folder: &str) -> Result<String, String> {
    let mut file: DocumentMut = text.parse().map_err(|e| format!("{e}"))?;
    if let Some(all) = file.get_mut("folder").and_then(Item::as_table_like_mut) {
        all.remove(folder);
    }
    Ok(file.to_string())
}

/// Write the file whole, or not at all. A link to it stays a link.
pub fn save(path: &Path, text: &str) -> io::Result<()> {
    let path: PathBuf = match path.canonicalize() {
        Ok(real) => real,
        Err(e) if e.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(e) => return Err(e),
    };
    let folder = disk::parent(&path)?;
    fs::create_dir_all(folder)?;
    let part = part_in(folder);
    let written = fs::write(&part, text).and_then(|()| {
        if let Ok(old) = path.metadata() {
            fs::set_permissions(&part, old.permissions())?;
        }
        fs::File::open(&part)?.sync_all()?;
        fs::rename(&part, &path)
    });
    if written.is_err() {
        discard(&part);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"# mine
view = "grid" # I like pictures
columns = ["name", "kind"]

[sort]
by = "modified"
descending = true

[keys]
trash = ["Ctrl+D"]
undo = []

[[action]]
name = "Make smaller"
run = ["mogrify", "-resize", "50%", "{}"]
endings = ["png", "jpg"]

[folder."~/Downloads"]
view = "list"
sort = { by = "size" }
"#;

    #[test]
    fn an_empty_file_is_fine() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn a_file_is_read() {
        let config = Config::parse(FILE).unwrap();
        assert_eq!(
            (config.view, config.sort.by),
            (View::Grid, Column::Modified)
        );
        assert!(
            config.sort.folders_first,
            "what is left out keeps its default"
        );
        let keys = config.all_keys();
        assert!(keys.contains(&(Act::Trash, "Ctrl+D".into())));
        assert!(!keys.iter().any(|(act, _)| *act == Act::Undo));
        assert!(keys.contains(&(Act::Copy, "Ctrl+C".into())));
        let home = Path::new("/home/me");
        let here = config.in_folder(Path::new("/home/me/Downloads"), home);
        assert_eq!((here.view, here.sort.by), (View::List, Column::Size));
        assert_eq!(here.columns, config.columns);
        assert_eq!(config.in_folder(home, home), config);
    }

    #[test]
    fn mistakes_are_named() {
        for (text, why) in [
            ("veiw = \"grid\"", "veiw"),
            ("view = \"tree\"", "tree"),
            ("motion = \"wild\"", "wild"),
            ("\n\nview = 3", "line 3"),
            ("columns = [\"size\"]", "name"),
            ("icon_size = 5", "icon_size"),
            ("[toolbar]\nplace = \"left\"", "toolbar"),
            ("[menu]\nentries = [\"explode\"]", "explode"),
            ("[keys]\nup = [\"ctrl+c\"]", "ctrl+c"),
            ("[[action]]\nname = \"x\"\nrun = []", "\"x\""),
            ("[[action]]\nname = \"x\"\ntell = \"a.b\"", "plain"),
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(error.contains(why), "{text}: {error}");
        }
    }

    #[test]
    fn a_change_leaves_the_rest_alone() {
        let new = change(FILE, &["view"], "list").unwrap();
        assert_eq!(new, FILE.replacen("\"grid\" #", "\"list\" #", 1));
        let new = change(FILE, &["sort", "by"], "size").unwrap();
        assert_eq!(new, FILE.replacen("\"modified\"", "\"size\"", 1));
        let new = change(FILE, &["widths", "size"], 90).unwrap();
        assert!(new.starts_with(FILE.lines().next().unwrap()));
        assert_eq!(Config::parse(&new).unwrap().widths[&Column::Size], 90);
        let new = change(FILE, &["folder", "/srv/a b", "hidden"], true).unwrap();
        let there = Config::parse(&new).unwrap();
        assert!(
            there
                .in_folder(Path::new("/srv/a b"), Path::new("/"))
                .hidden
        );
        assert!(change(FILE, &["view"], "tree").is_err());
        assert!(change(FILE, &["view", "deeper"], 1).is_err());
        assert!(change("view = ", &["view"], "list").is_err());
    }

    #[test]
    fn filters_are_kept() {
        let saved = Saved {
            name: "Big ones".into(),
            folder: "~/Videos".into(),
            kind: Some(filter::Sort::Videos),
            size: Some(filter::Size::Large),
            changed: None,
        };
        let new = add_filter(FILE, &saved).unwrap();
        assert!(new.starts_with(FILE.lines().next().unwrap()));
        assert_eq!(Config::parse(&new).unwrap().filters.first(), Some(&saved));
        assert!(add_filter(&new, &saved).is_err(), "the name is taken");
        let other = Saved {
            name: "Other".into(),
            ..saved
        };
        let two = add_filter(&new, &other).unwrap();
        let one = Config::parse(&drop_filter(&two, "Big ones").unwrap()).unwrap();
        assert_eq!(one.filters, [other]);
        let none = drop_filter(&new, "Big ones").unwrap();
        assert_eq!(Config::parse(&none), Config::parse(FILE));
        assert!(Config::parse("[[filter]]\nname = \"a\"\nfolder = \"~\"\nkind = \"x\"").is_err());
    }

    #[test]
    fn the_sidebar_is_arranged() {
        use Arrange::{Add, Move, Remove};
        let items = |text: &str| Config::parse(text).unwrap().sidebar.items;
        let mine = "[sidebar]\n# places\nitems = [\n  \"home\", # first\n  # work\n  \"~/a\",\n  \"trash\",\n] # end\n";
        for (how, wanted) in [
            (Add(1, "~/b".into()), vec!["home", "~/b", "~/a", "trash"]),
            (Add(9, "~/b".into()), vec!["home", "~/a", "trash", "~/b"]),
            (Remove(1), vec!["home", "trash"]),
            (Remove(2), vec!["home", "~/a"]),
            (Remove(7), vec!["home", "~/a", "trash"]),
            (Move(0, 3), vec!["~/a", "trash", "home"]),
            (Move(2, 0), vec!["trash", "home", "~/a"]),
            (Move(1, 1), vec!["home", "~/a", "trash"]),
            (Move(1, 2), vec!["home", "~/a", "trash"]),
        ] {
            let new = arrange(mine, how.clone()).unwrap();
            assert_eq!(items(&new), wanted, "{how:?}\n{new}");
            for comment in ["# places", "# first", "# work", "# end"] {
                assert!(new.contains(comment), "{how:?}\n{new}");
            }
        }
        let new = arrange("# mine\n", Remove(0)).unwrap();
        assert!(new.contains("# mine\n") && !items(&new).contains(&"home".into()));
        assert_eq!(items(&new).len(), Config::default().sidebar.items.len() - 1);
        assert!(arrange("view = ", Remove(0)).is_err());
    }

    #[test]
    fn saving_keeps_links_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("deep/link"));
        save(&real, "a").unwrap();
        fs::create_dir(dir.path().join("deep")).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        save(&link, "b").unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"b");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
