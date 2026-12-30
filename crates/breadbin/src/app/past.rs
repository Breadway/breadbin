//! What was done in this window, and taking one of it back.

use std::{
    path::Path,
    sync::{Arc, atomic::AtomicU64, atomic::Ordering::Relaxed},
    thread,
};

use breadbin_core::{
    Step,
    history::{Done, Why},
};
use chrono::Local;
use serde_json::{Value, json};
use slint::platform::Key;

use super::{App, Job, later, list};
use crate::{Past as Row, show};

/// One thing that was done, and how it is called.
#[derive(Clone)]
pub struct Past {
    done: Arc<Done>,
    icon: &'static str,
    title: String,
}

#[derive(Default)]
pub struct History {
    last: u64,
    turn: Arc<AtomicU64>,
    /// Newest first, each with why it cannot be taken back, if so.
    known: Vec<(u64, Option<String>)>,
    /// What was undone, the last one at the end, until something else is done.
    undone: Vec<Past>,
    /// What is being undone, or done again.
    turning: Option<(Past, bool)>,
    at: usize,
}

fn title(event: &str, data: &Value) -> (&'static str, String) {
    let name = |path: &str| {
        let name = Path::new(path).file_name();
        name.map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned())
    };
    let all = data["paths"].as_array();
    let first = all.and_then(|a| a.first()?.as_str());
    let first = first.map(name).unwrap_or_default();
    let what = match all.map_or(0, Vec::len) {
        0 | 1 => first,
        n => format!("{first} and {} more", n - 1),
    };
    let into = data["into"].as_str().map(name).unwrap_or_default();
    let to = data["to"].as_str().map(name);
    match (event, to) {
        ("copied", _) => ("note", format!("Copied {what} to {into}")),
        ("moved", _) => ("arrow", format!("Moved {what} to {into}")),
        ("trashed", _) => ("x", format!("Moved {what} to the trash")),
        ("extracted", _) => ("box", format!("Extracted {what}")),
        ("compressed", Some(to)) => ("box", format!("Compressed {what} as {to}")),
        ("renamed", Some(to)) => ("pen", format!("Renamed {what} to {to}")),
        ("renamed", None) => ("pen", format!("Renamed {what}")),
        ("allowed", _) => ("gear", format!("Changed permissions of {what}")),
        ("made", _) => ("folder", format!("Made {what}")),
        _ => ("undo", what),
    }
}

/// Look at each of them, which can take a while.
fn look(all: &[Past]) -> Vec<(u64, Option<String>)> {
    let reason = |n: usize| {
        let later = || all[n + 1..].iter().map(|p| &*p.done);
        Some(match all[n].done.check(later()).err()? {
            Why::Later(id) => {
                let other = all.iter().find(|p| p.done.id == id);
                let other = other.map(|p| p.title.as_str()).unwrap_or_default();
                format!("Something later needs it: {other}")
            }
            Why::Gone => "It is not there any more".into(),
            Why::Replaced => "Something else is there now".into(),
            Why::Changed => "It was changed since".into(),
            Why::Taken => "Something else has the old name now".into(),
            Why::Unknown => "It cannot be looked at now".into(),
        })
    };
    let newest = (0..all.len()).rev();
    newest.map(|n| (all[n].done.id, reason(n))).collect()
}

impl App {
    /// Remember what was done, to take it back later.
    pub(super) fn keep_done(&mut self, event: &str, data: &Value, steps: Vec<Step>) {
        if steps.is_empty() {
            return;
        }
        let (icon, title) = title(event, data);
        self.history.undone.clear();
        let past = self.past(icon, title, steps);
        self.done.push(past);
        self.look_back();
    }

    fn past(&mut self, icon: &'static str, title: String, steps: Vec<Step>) -> Past {
        self.history.last += 1;
        Past {
            done: Arc::new(Done::new(self.history.last, steps)),
            icon,
            title,
        }
    }

    /// Something was undone or done again, by these steps.
    pub(super) fn turned(&mut self, steps: Vec<Step>) {
        let Some((past, again)) = self.history.turning.take() else {
            return;
        };
        if !steps.is_empty() {
            let past = self.past(past.icon, past.title, steps);
            if again {
                self.done.push(past);
            } else {
                self.history.undone.push(past);
            }
        }
        self.look_back();
    }

    fn turn(&mut self, past: Past, again: bool) {
        let steps = past.done.steps.clone();
        self.history.turning = Some((past, again));
        self.queue(if again {
            Job::Redo(steps)
        } else {
            Job::Undo(steps)
        });
        self.look_back();
    }

    pub(super) fn can_redo(&self) -> usize {
        self.history.undone.len()
    }

    pub(super) fn redo(&mut self) {
        let Some(last) = self.history.undone.last().cloned() else {
            return;
        };
        thread::spawn(move || {
            let why = look(std::slice::from_ref(&last)).pop().and_then(|(_, w)| w);
            later(move |app| {
                let now = app.history.undone.last().map(|p| p.done.id);
                if app.running.is_some() || now != Some(last.done.id) {
                    return;
                }
                if let Some(why) = why {
                    return app.fail(&why);
                }
                app.history.undone.pop();
                app.turn(last, true);
            });
        });
    }

    pub(super) fn undo_last(&mut self) {
        if self.running.is_none()
            && let Some(last) = self.done.pop()
        {
            self.turn(last, false);
        }
    }

    pub(super) fn show_history(&mut self) {
        self.stop_looking();
        self.history.at = 0;
        self.window.set_past_open(true);
        self.look_back();
    }

    pub(super) fn hide_history(&mut self) {
        self.history.turn.fetch_add(1, Relaxed);
        self.window.set_past_open(false);
        self.window.invoke_take_keys();
    }

    /// See again which can be taken back, if anyone is looking.
    pub(super) fn look_back(&mut self) {
        if !self.window.get_past_open() {
            return;
        }
        let turn = self.history.turn.fetch_add(1, Relaxed) + 1;
        let all = self.done.clone();
        thread::spawn(move || {
            let known = look(&all);
            later(move |app| app.looked_back(turn, known));
        });
    }

    fn looked_back(&mut self, turn: u64, known: Vec<(u64, Option<String>)>) {
        if turn != self.history.turn.load(Relaxed) {
            return;
        }
        let now = Local::now();
        let rows = known.iter().filter_map(|(id, why)| {
            let past = self.done.iter().find(|p| p.done.id == *id)?;
            Some(Row {
                id: *id as i32,
                icon: past.icon.into(),
                title: past.title.as_str().into(),
                when: show::time(past.done.when, now).into(),
                why: why.as_deref().unwrap_or_default().into(),
            })
        });
        self.window.set_past_rows(list(rows.collect()));
        self.history.known = known;
        self.history.at = self.history.at.min(self.done.len().saturating_sub(1));
        self.window.set_past_at(self.history.at as i32);
    }

    /// Take this one back, if it still can be by then.
    pub(super) fn undo_one(&mut self, id: u64) {
        if self.running.is_some() {
            return self.fail("Files are still being worked on");
        }
        let all = self.done.clone();
        thread::spawn(move || {
            let known = look(&all);
            later(move |app| {
                let same = app.done.iter().map(|p| p.done.id);
                if app.running.is_some() || !same.eq(all.iter().map(|p| p.done.id)) {
                    return app.fail("Something else was done meanwhile");
                }
                let Some((_, why)) = known.into_iter().find(|(n, _)| *n == id) else {
                    return;
                };
                if let Some(why) = why {
                    app.look_back();
                    return app.fail(&why);
                }
                if let Some(at) = app.done.iter().position(|p| p.done.id == id) {
                    let past = app.done.remove(at);
                    app.turn(past, false);
                }
            });
        });
    }

    pub(super) fn history_key(&mut self, text: &str) {
        let is = |key: Key| text == char::from(key).to_string();
        let last = self.history.known.len().saturating_sub(1);
        if is(Key::Escape) {
            return self.hide_history();
        } else if is(Key::DownArrow) {
            self.history.at = (self.history.at + 1).min(last);
        } else if is(Key::UpArrow) {
            self.history.at = self.history.at.saturating_sub(1);
        } else if is(Key::Return)
            && let Some((id, _)) = self.history.known.get(self.history.at)
        {
            self.undo_one(*id);
        }
        self.window.set_past_at(self.history.at as i32);
    }

    /// For scripts, newest first.
    pub(super) fn history_list(&self) -> Value {
        let known = look(&self.done);
        let rows = known.iter().filter_map(|(id, why)| {
            let past = self.done.iter().find(|p| p.done.id == *id)?;
            Some(json!({ "id": id, "title": past.title, "why_not": why }))
        });
        rows.collect()
    }
}
