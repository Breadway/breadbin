//! Files from several folders, collected to do something with all of them. The
//! shelf only knows where they are: putting one on it changes nothing.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicU64, atomic::Ordering::Relaxed},
    thread,
};

use breadbin_core::{Kind, Step, disk};
use serde_json::{Value, json};

use super::{App, Asked, Job, Location, choice, later, list, primary};
use crate::Shelved;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Thing {
    path: PathBuf,
    folder: bool,
    gone: bool,
}

#[derive(Default)]
pub struct Shelf {
    all: Vec<Thing>,
    turn: Arc<AtomicU64>,
}

fn look(path: PathBuf) -> Thing {
    // What cannot be looked at now may still be there.
    let found = disk::look(&path);
    Thing {
        folder: matches!(&found, Ok(Some(f)) if f.is_dir()),
        gone: matches!(found, Ok(None)),
        path,
    }
}

/// Add these. What is in a folder that is there as well would come twice.
fn add(all: &mut Vec<PathBuf>, new: Vec<PathBuf>) {
    for path in new {
        if all.iter().any(|old| path.starts_with(old)) {
            continue;
        }
        all.retain(|old| !old.starts_with(&path));
        all.push(path);
    }
}

/// Where something is after these steps.
fn follow(path: &Path, steps: &[Step]) -> PathBuf {
    let mut now = path.to_owned();
    for step in steps {
        if let Step::Moved { from, to } = step
            && let Ok(rest) = now.strip_prefix(from)
        {
            now = if rest.as_os_str().is_empty() {
                to.clone()
            } else {
                to.join(rest)
            };
        }
    }
    now
}

impl App {
    fn shelf_paths(&self) -> Vec<PathBuf> {
        self.shelf.all.iter().map(|t| t.path.clone()).collect()
    }

    pub(super) fn shelve(&mut self, new: Vec<PathBuf>) {
        let mut paths = self.shelf_paths();
        add(&mut paths, new);
        self.look_at_shelf(paths, |_| {});
    }

    pub(super) fn unshelve(&mut self, n: usize) {
        if n < self.shelf.all.len() {
            // A look that is still going on would bring it back.
            self.shelf.turn.fetch_add(1, Relaxed);
            self.shelf.all.remove(n);
            self.show_shelf();
        }
    }

    pub(super) fn clear_shelf(&mut self) {
        self.shelf.turn.fetch_add(1, Relaxed);
        self.shelf.all.clear();
        self.show_shelf();
    }

    /// See again what is still there.
    pub(super) fn check_shelf(&mut self) {
        if !self.shelf.all.is_empty() {
            self.look_at_shelf(self.shelf_paths(), |_| {});
        }
    }

    /// Have these on the shelf, and go on once it is known what is there.
    fn look_at_shelf(
        &mut self,
        paths: Vec<PathBuf>,
        then: impl FnOnce(&mut Self) + Send + 'static,
    ) {
        let turn = self.shelf.turn.fetch_add(1, Relaxed) + 1;
        // Shown at once, with what was known before.
        let old = std::mem::take(&mut self.shelf.all);
        let known = |path: &PathBuf| {
            let same = old.iter().find(|t| t.path == *path).cloned();
            same.unwrap_or_else(|| Thing {
                path: path.clone(),
                folder: false,
                gone: false,
            })
        };
        self.shelf.all = paths.iter().map(known).collect();
        self.show_shelf();
        thread::spawn(move || {
            let all: Vec<_> = paths.into_iter().map(look).collect();
            later(move |app| {
                if app.shelf.turn.load(Relaxed) == turn {
                    app.shelf.all = all;
                    app.show_shelf();
                    then(app);
                }
            });
        });
    }

    fn show_shelf(&self) {
        let rows = self.shelf.all.iter().map(|t| Shelved {
            title: t
                .path
                .file_name()
                .unwrap_or(t.path.as_os_str())
                .to_string_lossy()
                .as_ref()
                .into(),
            folder: t.folder,
            gone: t.gone,
        });
        let w = &self.window;
        // The old ones stay to be seen as the shelf goes.
        if !self.shelf.all.is_empty() {
            w.set_shelf(list(rows.collect()));
        }
        w.set_shelf_open(!self.shelf.all.is_empty());
    }

    pub(super) fn use_shelf(&mut self, what: &str) -> Result<(), String> {
        let what = match what {
            "clear" => {
                self.clear_shelf();
                return Ok(());
            }
            "copy" => Some(Kind::Copy),
            "move" => Some(Kind::Move),
            "compress" => None,
            _ => return Err("do has to be copy, move, compress or clear".into()),
        };
        let Location::Folder(into) = self.at.clone() else {
            return Err("This is not a folder to put them in".into());
        };
        if self.shelf.all.is_empty() {
            return Err("The shelf is empty".into());
        }
        self.look_at_shelf(self.shelf_paths(), move |app| app.shelf_into(what, into));
        Ok(())
    }

    fn shelf_into(&mut self, kind: Option<Kind>, into: PathBuf) {
        let there = self.shelf.all.iter().filter(|t| !t.gone);
        let mut from: Vec<_> = there.map(|t| t.path.clone()).collect();
        if from.is_empty() {
            return self.fail("Nothing on the shelf is there any more");
        }
        let Some(kind) = kind else {
            let choices = vec![primary("ok", "Compress"), choice("", "Cancel")];
            let text = "The ending says which kind: .zip, .7z, .tar.zst or .tar.gz.";
            let name = Some(("Shelf.zip".into(), 5));
            let about = Asked::Compress(from, into);
            return self.ask(about, "Compress the shelf", text, name, false, choices);
        };
        from.retain(|p| p.parent() != Some(&into));
        if from.is_empty() {
            return self.fail("They are in this folder already");
        }
        self.queue(Job::Transfer { kind, from, into });
    }

    /// Something was done, which may have been with what is on the shelf.
    pub(super) fn shelf_after(&mut self, event: &str, data: &Value, steps: &[Step]) {
        if self.shelf.all.is_empty() {
            return;
        }
        let mut paths = self.shelf_paths();
        if event == "moved" {
            // They are where they were wanted.
            let moved = data["paths"].as_array().into_iter().flatten();
            let moved: Vec<_> = moved.filter_map(|p| Some(Path::new(p.as_str()?))).collect();
            paths.retain(|p| {
                let here = moved.contains(&p.as_path());
                !(here && follow(p, steps) != *p)
            });
        } else {
            for path in &mut paths {
                *path = follow(path, steps);
            }
        }
        if paths.is_empty() {
            self.clear_shelf();
        } else {
            self.look_at_shelf(paths, |_| {});
        }
    }

    pub(super) fn over_shelf(&self) -> bool {
        let (w, y) = (&self.window, self.mouse.1);
        let top = w.get_shelf_top();
        w.get_shelf_open() && self.pick.is_none() && y >= top && y < top + w.get_shelf_height()
    }

    /// For scripts.
    pub(super) fn shelf_state(&self) -> Value {
        let all = self.shelf.all.iter();
        all.map(|t| json!({ "path": t.path.to_string_lossy(), "gone": t.gone }))
            .collect()
    }

    pub(super) fn unshelve_paths(&mut self, paths: &[PathBuf]) {
        for path in paths {
            if let Some(n) = self.shelf.all.iter().position(|t| t.path == *path) {
                self.unshelve(n);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(from: &str, to: &str) -> Step {
        Step::Moved {
            from: from.into(),
            to: to.into(),
        }
    }

    #[test]
    fn nothing_is_there_twice() {
        let mut all: Vec<PathBuf> = vec!["/a/x".into(), "/b".into()];
        add(&mut all, vec!["/b/in".into(), "/a/x".into(), "/bc".into()]);
        assert_eq!(all, [Path::new("/a/x"), Path::new("/b"), Path::new("/bc")]);
        add(&mut all, vec!["/a".into()]);
        assert_eq!(all, [Path::new("/b"), Path::new("/bc"), Path::new("/a")]);
    }

    #[test]
    fn renamed_ones_are_followed() {
        let swap = [moved("/a", "/t"), moved("/b", "/a"), moved("/t", "/b")];
        assert_eq!(follow(Path::new("/a"), &swap), Path::new("/b"));
        assert_eq!(follow(Path::new("/b"), &swap), Path::new("/a"));
        assert_eq!(follow(Path::new("/a/in"), &swap), Path::new("/b/in"));
        assert_eq!(follow(Path::new("/c"), &swap), Path::new("/c"));
    }
}
