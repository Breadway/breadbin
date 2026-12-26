//! What another program wants the user to choose.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use breadbin_core::{pattern, programs::Programs};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Open,
    Folder,
    /// One file, under a name.
    Save,
    /// Several files with known names, in a folder.
    SaveAll,
}

/// `(0, "*.png")` or `(1, "image/png")`, as the portal has them.
pub type Rule = (u32, String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub name: String,
    pub rules: Vec<Rule>,
}

/// Something else to choose, such as an encoding. A switch if it has no
/// options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Extra {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub chosen: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub kind: Kind,
    pub title: String,
    pub accept: String,
    pub many: bool,
    /// As a URI, since not every path can be written as text.
    pub folder: Option<String>,
    pub name: String,
    /// The names for [`Kind::SaveAll`].
    pub names: Vec<String>,
    pub filters: Vec<Filter>,
    pub filter: Option<usize>,
    pub extras: Vec<Extra>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Picked {
    pub uris: Vec<String>,
    pub filter: Option<usize>,
    pub extras: Vec<(String, String)>,
}

impl Pick {
    pub fn folders_only(&self) -> bool {
        matches!(self.kind, Kind::Folder | Kind::SaveAll)
    }

    /// Whether a file is one of those asked for, by its name alone.
    pub fn wants(&self, name: &Path, programs: &Programs) -> bool {
        let filter = self.filter.and_then(|n| self.filters.get(n));
        let Some(filter) = filter else {
            return true;
        };
        let text = name.to_string_lossy();
        let kind = programs.kind_by_name(&text);
        filter.rules.iter().any(|(sort, rule)| {
            if *sort == 0 {
                return pattern::fits(rule, &text);
            }
            let start = rule.strip_suffix('*');
            match (kind, start) {
                (_, Some("*/" | "")) => true,
                (Some(kind), Some(start)) => kind.starts_with(start),
                (Some(kind), None) => {
                    kind == rule || rule == "text/plain" && kind.starts_with("text/")
                }
                // Better too many than the wanted one missing.
                (None, _) => ["application/octet-stream", "text/plain", "text/"]
                    .contains(&start.unwrap_or(rule)),
            }
        })
    }

    pub fn answer(&self, uris: Vec<String>) -> Picked {
        let extras = self.extras.iter();
        Picked {
            uris,
            filter: self.filter,
            extras: extras.map(|e| (e.id.clone(), e.chosen.clone())).collect(),
        }
    }
}

fn last() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let state = absolute("XDG_STATE_HOME").or_else(|| Some(absolute("HOME")?.join(".local/state")));
    Some(state?.join("breadbin/last-folder"))
}

/// Where something was chosen the last time.
pub fn last_folder() -> Option<PathBuf> {
    breadbin_core::names::from_uri(&fs::read_to_string(last()?).ok()?)
}

pub fn remember(folder: &Path) -> io::Result<()> {
    let path = last().ok_or(io::ErrorKind::NotFound)?;
    fs::create_dir_all(path.parent().unwrap_or(&path))?;
    fs::write(path, breadbin_core::names::to_uri(folder))
}
