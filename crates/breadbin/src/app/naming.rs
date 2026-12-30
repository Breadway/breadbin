//! Other names for everything that is selected, seen before they are given.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicU64, atomic::Ordering::Relaxed},
    thread,
};

use breadbin_core::bulk::{self, Old, Rule};
use chrono::{DateTime, Local};
use serde_json::{Value, json};

use super::{App, Job, Shown, later, list};
use crate::Naming;

#[derive(Default)]
pub struct Names {
    old: Vec<Old>,
    /// Only the names for what was written last count.
    turn: Arc<AtomicU64>,
    /// What to do, once it is known and nothing is wrong with it.
    pairs: Vec<(PathBuf, PathBuf)>,
}

/// A new path for each, and what is wrong with it.
type Planned = Vec<(PathBuf, Result<PathBuf, String>)>;

fn plan(old: &[Old], rule: &Rule) -> Planned {
    let paths = old.iter().zip(rule.names(old));
    let mut all: Planned = paths
        .map(|(old, name)| (old.path.clone(), name.map(|n| old.path.with_file_name(n))))
        .collect();
    // Those without a new name keep the old one, which can be in the way.
    let pairs: Vec<_> = all
        .iter()
        .map(|(from, to)| (from.clone(), to.clone().unwrap_or_else(|_| from.clone())))
        .collect();
    for ((_, to), clash) in all.iter_mut().zip(bulk::clashes(&pairs)) {
        if let (Ok(_), Some(why)) = (&to, clash) {
            *to = Err(why.into());
        }
    }
    all
}

fn as_old(shown: &Shown) -> Old {
    let date = shown.entry.modified.map(DateTime::<Local>::from);
    Old {
        path: shown.path.clone(),
        folder: shown.entry.folder,
        date: date.map_or_else(String::new, |d| d.format("%Y-%m-%d").to_string()),
    }
}

impl App {
    pub(super) fn start_naming(&mut self) {
        self.stop_looking();
        self.names.old = self.chosen().into_iter().map(as_old).collect();
        let w = &self.window;
        let usual = Rule::default();
        w.set_naming_find("".into());
        w.set_naming_with("".into());
        w.set_naming_pattern(usual.pattern.into());
        w.set_naming_first("1".into());
        w.set_naming_rows(list(Vec::new()));
        w.set_naming_open(true);
        self.name_on();
    }

    pub(super) fn stop_naming(&mut self) {
        self.names.turn.fetch_add(1, Relaxed);
        self.names.pairs.clear();
        self.window.set_naming_open(false);
        self.window.invoke_take_keys();
    }

    /// Something else was written.
    pub(super) fn name_on(&mut self) {
        let w = &self.window;
        self.names.pairs.clear();
        w.set_naming_ready(false);
        let turn = self.names.turn.fetch_add(1, Relaxed) + 1;
        let first = w.get_naming_first();
        let Ok(first) = first.trim().parse() else {
            w.set_naming_note("The first number has to be a whole number".into());
            return;
        };
        let rule = Rule {
            find: w.get_naming_find().into(),
            with: w.get_naming_with().into(),
            pattern: w.get_naming_pattern().into(),
            first,
        };
        let old = self.names.old.clone();
        // Looking at what is there already can take a while.
        thread::spawn(move || {
            let all = plan(&old, &rule);
            later(move |app| app.planned(turn, all));
        });
    }

    fn planned(&mut self, turn: u64, all: Planned) {
        if turn != self.names.turn.load(Relaxed) {
            return;
        }
        let name = |path: &PathBuf| {
            let name = path.file_name().unwrap_or_default();
            name.to_string_lossy().into_owned()
        };
        let rows = all.iter().map(|(from, to)| Naming {
            old: name(from).into(),
            new: to.as_ref().map_or_else(Clone::clone, name).into(),
            wrong: to.is_err(),
            same: to.as_ref() == Ok(from),
        });
        let rows: Vec<_> = rows.collect();
        let wrong = rows.iter().filter(|r| r.wrong).count();
        let changed = rows.iter().filter(|r| !r.wrong && !r.same).count();
        let note = match (wrong, changed) {
            (0, 0) => "Nothing changes yet".into(),
            (0, 1) => "1 gets another name".into(),
            (0, n) => format!("{n} get another name"),
            (1, _) => "1 cannot have that name".into(),
            (n, _) => format!("{n} cannot have that name"),
        };
        let w = &self.window;
        w.set_naming_rows(list(rows));
        w.set_naming_note(note.into());
        w.set_naming_wrong(wrong > 0);
        w.set_naming_ready(wrong == 0 && changed > 0);
        if wrong == 0 {
            let pairs = all
                .into_iter()
                .filter_map(|(from, to)| Some((from, to.ok()?)));
            self.names.pairs = pairs.filter(|(from, to)| from != to).collect();
        }
    }

    pub(super) fn give_names(&mut self) {
        if !self.window.get_naming_ready() {
            return;
        }
        let pairs = std::mem::take(&mut self.names.pairs);
        self.stop_naming();
        self.queue(Job::Rename(pairs));
    }

    /// For scripts: the same without a window.
    pub(super) fn name_all(&mut self, paths: &[PathBuf], request: &Value) -> Result<(), String> {
        let usual = Rule::default();
        let text = |key: &str, usual: String| match &request[key] {
            Value::Null => Ok(usual),
            Value::String(text) => Ok(text.clone()),
            _ => Err(format!("{key} has to be text")),
        };
        let rule = Rule {
            find: text("find", usual.find)?,
            with: text("with", usual.with)?,
            pattern: text("pattern", usual.pattern)?,
            first: match &request["first"] {
                Value::Null => usual.first,
                n => n.as_u64().ok_or("first has to be a whole number")?,
            },
        };
        let old = paths.iter().map(|path| {
            let name = path.file_name().unwrap_or_default().to_owned();
            let entry = breadbin_core::folder::Entry::read(path, name);
            let entry = entry.map_err(|e| format!("{}: {e}", path.display()))?;
            Ok(as_old(&Shown {
                path: path.clone(),
                entry,
                item: None,
            }))
        });
        let old = old.collect::<Result<Vec<_>, String>>()?;
        let pairs = plan(&old, &rule).into_iter().map(|(from, to)| match to {
            Ok(to) => Ok((from, to)),
            Err(why) => Err(format!("{}: {why}", from.display())),
        });
        let pairs = pairs.collect::<Result<Vec<_>, String>>()?;
        let changed = pairs.into_iter().filter(|(from, to)| from != to);
        self.queue(Job::Rename(changed.collect()));
        Ok(())
    }

    pub(super) fn naming(&self) -> Option<Value> {
        use slint::Model;
        let w = &self.window;
        w.get_naming_open().then(|| {
            let rows = w.get_naming_rows();
            let rows = rows.iter().take(200);
            let rows = rows.map(|r| json!([r.old.as_str(), r.new.as_str(), !r.wrong]));
            json!({ "names": rows.collect::<Vec<_>>(), "ready": w.get_naming_ready(),
                "note": w.get_naming_note().as_str() })
        })
    }
}
