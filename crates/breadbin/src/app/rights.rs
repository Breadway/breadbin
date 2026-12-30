//! Who may read, write and run what is selected.

use std::path::PathBuf;

use breadbin_core::folder::Entry;
use serde_json::{Value, json};

use super::{App, Asked, Job, list, primary};
use crate::Right;

/// The files of an open question, and what was changed in it.
#[derive(Default)]
pub struct Rights {
    old: Vec<(PathBuf, u32)>,
    /// The bits that were touched, and what they are to be.
    touched: u32,
    wanted: u32,
}

/// The bit of each switch: read, write and run for the owner, the group and
/// everyone else.
fn bit(n: usize) -> u32 {
    0o400 >> n
}

impl Rights {
    pub(super) fn of<'a>(all: impl IntoIterator<Item = (&'a PathBuf, &'a Entry)>) -> Self {
        // A link has none of its own.
        let own = all.into_iter().filter(|(_, e)| !e.link);
        Self {
            old: own.map(|(p, e)| (p.clone(), e.mode & 0o777)).collect(),
            ..Self::default()
        }
    }

    /// Whether it is on, or on for only some of them.
    fn switch(&self, n: usize) -> Right {
        let bit = bit(n);
        if self.touched & bit != 0 {
            return Right {
                on: self.wanted & bit != 0,
                mixed: false,
            };
        }
        let on = self.old.iter().filter(|(_, m)| m & bit != 0).count();
        Right {
            on: on > 0 && on == self.old.len(),
            mixed: on > 0 && on < self.old.len(),
        }
    }

    fn turn(&mut self, n: usize) {
        let on = self.switch(n).on;
        self.touched |= bit(n);
        if on {
            self.wanted &= !bit(n);
        } else {
            self.wanted |= bit(n);
        }
    }

    /// Only those that become different.
    fn changes(&self) -> Vec<(PathBuf, u32)> {
        let new = |old: u32| old & !self.touched | self.wanted & self.touched;
        let all = self.old.iter().map(|(p, old)| (p.clone(), *old, new(*old)));
        let all = all.filter(|(_, old, new)| old != new);
        all.map(|(path, _, new)| (path, new)).collect()
    }
}

impl App {
    /// Add the switches to the question that was just asked.
    pub(super) fn offer_rights(&mut self, rights: Rights) {
        if rights.old.is_empty() {
            return;
        }
        self.rights = rights;
        self.asked = Some(Asked::Rights);
        self.show_rights();
    }

    fn show_rights(&self) {
        let all = (0..9).map(|n| self.rights.switch(n));
        let w = &self.window;
        w.set_ask_rights(list(all.collect()));
        let mut choices = vec![super::choice("", "Close")];
        if !self.rights.changes().is_empty() {
            choices.push(primary("ok", "Change permissions"));
        }
        w.set_ask_choices(list(choices));
    }

    pub(super) fn turn_right(&mut self, n: usize) {
        if n < 9 && matches!(self.asked, Some(Asked::Rights)) {
            self.rights.turn(n);
            self.show_rights();
        }
    }

    pub(super) fn give_rights(&mut self) {
        let changes = std::mem::take(&mut self.rights).changes();
        self.queue(Job::Allow(changes));
    }

    /// For scripts.
    pub(super) fn rights(&self) -> Option<Value> {
        let shown = matches!(self.asked, Some(Asked::Rights));
        shown.then(|| {
            let one = |n| match self.rights.switch(n) {
                Right { mixed: true, .. } => Value::Null,
                Right { on, .. } => json!(on),
            };
            (0..9).map(one).collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_touched_changes() {
        let mut rights = Rights {
            old: vec![("a".into(), 0o644), ("b".into(), 0o755)],
            ..Rights::default()
        };
        // Run for the owner is on for only one of them.
        assert!(rights.switch(0).on && rights.switch(2).mixed && !rights.switch(4).on);
        assert!(rights.changes().is_empty());
        rights.turn(2);
        assert!(rights.switch(2).on && !rights.switch(2).mixed);
        assert_eq!(rights.changes(), [("a".into(), 0o744)]);
        rights.turn(8);
        rights.turn(6);
        assert_eq!(rights.changes(), [("a".into(), 0o741), ("b".into(), 0o751)]);
        rights.turn(2);
        assert_eq!(rights.changes(), [("a".into(), 0o641), ("b".into(), 0o651)]);
    }
}
