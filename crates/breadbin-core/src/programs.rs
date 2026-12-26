//! What kind a file is, and which programs open it.

use std::{
    collections::{BTreeSet, HashMap},
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The name of its file, such as `org.gnome.Loupe.desktop`.
    pub id: String,
    pub name: String,
    pub file: PathBuf,
}

/// What is known about kinds of files, read once.
#[derive(Debug, Default)]
pub struct Programs {
    /// By ending, in small letters. The first is the best.
    endings: HashMap<String, String>,
    /// Whole names, such as `Makefile`.
    names: HashMap<String, String>,
    dirs: Vec<PathBuf>,
    configs: Vec<PathBuf>,
}

fn folders(own: &str, usual: &str, all: &str, fallback: &str) -> Vec<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let absolute = |p: &PathBuf| p.is_absolute();
    let own = env::var_os(own).map(PathBuf::from).filter(absolute);
    let more = env::var(all).ok().filter(|d| !d.is_empty());
    let more = more.unwrap_or_else(|| fallback.to_owned());
    let mut dirs = vec![own.unwrap_or_else(|| home.join(usual))];
    dirs.extend(more.split(':').map(PathBuf::from).filter(absolute));
    dirs
}

impl Programs {
    pub fn new() -> Self {
        let mut dirs = folders(
            "XDG_DATA_HOME",
            ".local/share",
            "XDG_DATA_DIRS",
            "/usr/local/share:/usr/share",
        );
        for more in ["/var/lib/flatpak/exports/share"] {
            if !dirs.iter().any(|d| d == Path::new(more)) {
                dirs.push(more.into());
            }
        }
        let configs = folders("XDG_CONFIG_HOME", ".config", "XDG_CONFIG_DIRS", "/etc/xdg");
        Self::from(dirs, configs)
    }

    pub fn from(dirs: Vec<PathBuf>, configs: Vec<PathBuf>) -> Self {
        let mut all = Self {
            dirs,
            configs,
            ..Self::default()
        };
        for dir in &all.dirs {
            let text = fs::read_to_string(dir.join("mime/globs2")).unwrap_or_default();
            // Sorted, with the ones that count most first.
            for line in text.lines().filter(|l| !l.starts_with('#')) {
                let mut parts = line.split(':').skip(1);
                let (Some(kind), Some(glob)) = (parts.next(), parts.next()) else {
                    continue;
                };
                let odd = |g: &str| g.contains(['*', '?', '[']);
                match glob.strip_prefix("*.") {
                    Some(end) if !odd(end) => {
                        let end = end.to_lowercase();
                        all.endings.entry(end).or_insert_with(|| kind.into());
                    }
                    None if !odd(glob) => {
                        all.names.entry(glob.into()).or_insert_with(|| kind.into());
                    }
                    _ => {}
                }
            }
        }
        all
    }

    /// The kind that a name says, without looking at the file.
    pub fn kind_by_name(&self, name: &str) -> Option<&str> {
        if let Some(kind) = self.names.get(name) {
            return Some(kind);
        }
        // The longest ending that is known.
        let low = name.to_lowercase();
        let dots = low.match_indices('.').filter(|(at, _)| *at > 0);
        let mut ends = dots.filter_map(|(at, _)| self.endings.get(&low[at + 1..]));
        ends.next().map(String::as_str)
    }

    /// The kind of a file, such as `image/png`, by its name.
    pub fn kind(&self, path: &Path) -> String {
        if path.is_dir() {
            return "inode/directory".into();
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if let Some(kind) = self.kind_by_name(&name) {
            return kind.to_owned();
        }
        let start = fs::File::open(path).ok().filter(|_| path.is_file());
        let mut start_of = Vec::new();
        if let Some(file) = start {
            let _ = std::io::Read::read_to_end(&mut std::io::Read::take(file, 512), &mut start_of);
        }
        if start_of.contains(&0) {
            "application/octet-stream".into()
        } else {
            "text/plain".into()
        }
    }

    fn program(&self, id: &str) -> Option<Program> {
        // `kde-a.desktop` can be `kde/a.desktop`.
        let nested = id.replacen('-', "/", 1);
        let paths = self
            .dirs
            .iter()
            .flat_map(|d| [id, nested.as_str()].map(|n| d.join("applications").join(n)));
        let file = paths.into_iter().find(|p| p.is_file())?;
        let text = fs::read_to_string(&file).ok()?;
        let mut lines = text.lines().skip_while(|l| l.trim() != "[Desktop Entry]");
        lines.next();
        let entry: Vec<&str> = lines.take_while(|l| !l.starts_with('[')).collect();
        let value = |key: &str| {
            let mut all = entry.iter().filter_map(|l| l.split_once('='));
            all.find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim())
        };
        if value("Hidden") == Some("true") || value("Exec").is_none() {
            return None;
        }
        Some(Program {
            id: id.into(),
            name: value("Name")?.into(),
            file,
        })
    }

    /// The ids listed for a kind, in one part of one file.
    fn listed(path: &Path, part: &str, kind: &str) -> Vec<String> {
        let text = fs::read_to_string(path).unwrap_or_default();
        let mut lines = text.lines().skip_while(|l| l.trim() != part);
        lines.next();
        let lines = lines.take_while(|l| !l.starts_with('['));
        let ids = lines
            .filter_map(|l| l.split_once('='))
            .filter(|(k, _)| k.trim() == kind);
        let ids = ids.flat_map(|(_, v)| v.split(';'));
        ids.map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect()
    }

    /// The programs that open a kind of file, the usual one first.
    pub fn openers(&self, kind: &str) -> Vec<Program> {
        let lists: Vec<PathBuf> = (self.configs.iter().map(|d| d.join("mimeapps.list")))
            .chain(
                self.dirs
                    .iter()
                    .map(|d| d.join("applications/mimeapps.list")),
            )
            .collect();
        let mut kinds = vec![kind];
        // Nearly everything with words in it can be edited as text.
        let words = ["json", "xml", "javascript", "toml", "yaml", "x-shellscript"];
        if kind != "text/plain"
            && (kind.starts_with("text/") || words.iter().any(|w| kind.ends_with(w)))
        {
            kinds.push("text/plain");
        }
        let (mut seen, mut all) = (BTreeSet::new(), Vec::new());
        for kind in kinds {
            let from = |part: &str| -> Vec<String> {
                lists
                    .iter()
                    .flat_map(|l| Self::listed(l, part, kind))
                    .collect()
            };
            let removed = from("[Removed Associations]");
            let caches = self
                .dirs
                .iter()
                .map(|d| d.join("applications/mimeinfo.cache"));
            let known = caches.flat_map(|c| Self::listed(&c, "[MIME Cache]", kind));
            let ids = from("[Default Applications]").into_iter();
            let ids = ids.chain(from("[Added Associations]"));
            for id in ids.chain(known.filter(|id| !removed.contains(id))) {
                if seen.insert(id.clone()) {
                    all.extend(self.program(&id));
                }
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_their_programs() {
        let dir = tempfile::tempdir().unwrap();
        let (data, config) = (dir.path().join("data"), dir.path().join("config"));
        let write = |path: PathBuf, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        write(
            data.join("mime/globs2"),
            "# c\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n\
             50:image/png:*.png\n50:text/x-makefile:Makefile\n",
        );
        let app = |name: &str, more: &str| {
            let text = format!(
                "[Desktop Entry]\nName={name}\nExec=x %U\n{more}[Desktop Action a]\nName=No\n"
            );
            write(data.join(format!("applications/{name}.desktop")), &text);
        };
        app("one", "");
        app("two", "");
        app("gone", "Hidden=true\n");
        app("text", "");
        write(
            data.join("applications/mimeinfo.cache"),
            "[MIME Cache]\nimage/png=one.desktop;gone.desktop;bad.desktop;two.desktop;missing.desktop;\ntext/plain=text.desktop;\n",
        );
        write(
            config.join("mimeapps.list"),
            "[Default Applications]\nimage/png=two.desktop\n[Removed Associations]\nimage/png=bad.desktop;\n",
        );
        let all = Programs::from(vec![data], vec![config]);
        assert_eq!(all.kind(Path::new("/x/A.PNG")), "image/png");
        assert_eq!(
            all.kind(Path::new("/x/a.b.tar.gz")),
            "application/x-compressed-tar"
        );
        assert_eq!(all.kind(Path::new("/x/Makefile")), "text/x-makefile");
        assert_eq!(all.kind(dir.path()), "inode/directory");
        let names =
            |kind: &str| -> Vec<String> { all.openers(kind).into_iter().map(|p| p.name).collect() };
        assert_eq!(names("image/png"), ["two", "one"]);
        assert_eq!(names("text/x-makefile"), ["text"]);
        assert!(names("video/mp4").is_empty());
        fs::write(dir.path().join("words"), "words").unwrap();
        fs::write(dir.path().join("bytes"), [1, 0, 2]).unwrap();
        assert_eq!(all.kind(&dir.path().join("words")), "text/plain");
        assert_eq!(
            all.kind(&dir.path().join("bytes")),
            "application/octet-stream"
        );
    }
}
