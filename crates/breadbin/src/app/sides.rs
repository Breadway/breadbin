//! Two folders beside each other. The one that is used is in `App` itself,
//! and the other one waits here. They change places when the other is used.

use std::{
    collections::{BTreeSet, HashMap},
    ffi::OsString,
    mem::swap,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::AtomicU64},
};

use breadbin_core::{Kind, filter::Filter, git::Status};
use serde_json::{Value, json};
use slint::{ModelRc, VecModel};

use super::{App, Job, Location, Shown, Tab};
use crate::Row;

/// Everything that belongs to one side.
pub struct Half {
    pub rows: Rc<VecModel<Row>>,
    pub at: Location,
    back: Vec<Location>,
    forward: Vec<Location>,
    tabs: Vec<Tab>,
    tab: usize,
    looking: Arc<AtomicU64>,
    all: Vec<Shown>,
    seen: Vec<usize>,
    selected: BTreeSet<OsString>,
    current: Option<usize>,
    placed: Vec<PathBuf>,
    marked: BTreeSet<usize>,
    anchor: usize,
    find: String,
    filter: Filter,
    git: Option<Status>,
    pub turn: u64,
    reading: bool,
    fresh: Option<f32>,
    toward: Option<f32>,
    wanted: Option<OsString>,
    problem: String,
    pub pictures: HashMap<PathBuf, (u64, slint::Image)>,
}

impl Half {
    fn new(tab: Tab) -> Self {
        Self {
            rows: Rc::default(),
            at: tab.at.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            tabs: vec![tab],
            tab: 0,
            looking: Arc::default(),
            all: Vec::new(),
            seen: Vec::new(),
            selected: BTreeSet::new(),
            current: None,
            placed: Vec::new(),
            marked: BTreeSet::new(),
            anchor: 0,
            find: String::new(),
            filter: Filter::default(),
            git: None,
            turn: 0,
            reading: false,
            fresh: None,
            toward: None,
            wanted: None,
            problem: String::new(),
            pictures: HashMap::new(),
        }
    }
}

macro_rules! change_places {
    ($app:ident, $half:ident, $($field:ident)*) => {
        $(swap(&mut $app.$field, &mut $half.$field);)*
    };
}

impl App {
    fn change_places(&mut self) {
        let Some(mut half) = self.other.take() else {
            return;
        };
        change_places!(self, half,
            rows at back forward tabs tab looking all seen selected current placed marked
            anchor find filter git turn reading fresh toward wanted problem pictures);
        self.other = Some(half);
        self.window.set_on_right(!self.window.get_on_right());
    }

    /// Do something with the side that is not used, if there is one. What
    /// belongs to the whole window stays as it is.
    pub(super) fn on_other(&mut self, work: impl FnOnce(&mut Self)) {
        if self.other.is_none() || self.aside {
            return;
        }
        self.change_places();
        self.aside = true;
        work(self);
        self.aside = false;
        self.change_places();
    }

    /// Do it with this side and then the other.
    pub(super) fn on_both(&mut self, work: impl Fn(&mut Self)) {
        work(self);
        self.on_other(work);
    }

    /// Do it with the left or right side. False if it is not there.
    pub(super) fn on_side(&mut self, right: bool, work: impl FnOnce(&mut Self)) -> bool {
        if right == self.window.get_on_right() {
            work(self);
        } else if self.other.is_some() {
            self.on_other(work);
        } else {
            return false;
        }
        true
    }

    /// From now on, this side is the one that keys and buttons are for.
    pub(super) fn use_side(&mut self, right: bool) {
        if self.other.is_none() || right == self.window.get_on_right() {
            return;
        }
        if self.window.get_writing() || self.window.get_finding() {
            self.stop_typing();
        }
        self.stop_looking();
        self.said.clear();
        self.jump.0.clear();
        self.window.set_menu_open(false);
        self.change_places();
        self.window.set_filter_open(false);
        self.show_place();
        self.tell();
    }

    pub(super) fn split(&mut self) {
        if self.other.is_some() {
            return self.join();
        }
        let at = match &self.at {
            Location::Folder(_) | Location::Trash => self.at.clone(),
            at => Location::Folder(at.folder().unwrap_or(&self.home).to_owned()),
        };
        let half = Half::new(Tab {
            at: at.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            current: None,
        });
        self.window.set_b_rows(ModelRc::from(half.rows.clone()));
        self.other = Some(half);
        self.window.set_split(true);
        self.on_other(|app| app.go(at, false));
    }

    /// Only the side that is used stays, on the left.
    fn join(&mut self) {
        self.stop_looking();
        self.other = None;
        self.window.set_split(false);
        if let Some(watch) = &mut self.watch {
            watch.only(self.window.get_on_right(), &self.always);
        }
        if self.window.get_on_right() {
            self.window.set_on_right(false);
            self.window.set_rows(ModelRc::from(self.rows.clone()));
            self.face().set_gone(ModelRc::default());
            self.face().set_before(ModelRc::default());
            self.show_place();
            self.dress();
            self.fill();
            if let Some(current) = self.current {
                self.face().invoke_reveal(current as i32);
            }
        }
    }

    /// Put what is selected in the folder on the other side.
    pub(super) fn send_across(&mut self, kind: Kind) {
        let Some(other) = &self.other else {
            return self.fail("There is no other side to put it in");
        };
        let Location::Folder(into) = other.at.clone() else {
            return self.fail("The other side does not show a folder");
        };
        if self.at == Location::Trash {
            return self.fail("Put it back first");
        }
        let from = self.chosen_paths();
        if kind == Kind::Move && from.iter().all(|p| p.parent() == Some(&into)) {
            return self.fail("Both sides show the same folder");
        }
        self.queue(Job::Transfer { kind, from, into });
    }

    /// For scripts.
    pub(super) fn sides(&self) -> Option<Value> {
        let other = self.other.as_ref()?;
        let selected: Vec<_> = other.selected.iter().map(|p| p.to_string_lossy()).collect();
        Some(
            json!({ "right": self.window.get_on_right(), "other": self.place_of(&other.at),
            "items": other.seen.len(), "selected": selected }),
        )
    }
}
