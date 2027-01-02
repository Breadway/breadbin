//! What the window shows, and what happens when it is used.

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap, VecDeque},
    env,
    ffi::{OsStr, OsString},
    fs, io,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::atomic::Ordering::Relaxed,
    thread,
};

use breadbin_core::{
    Answer, Item, Kind, Step, Trash, Trouble, archive,
    config::{self, Act as Do, Click, Column as Col, Config, Dropping, Place as Side, View},
    disk,
    filter::Filter,
    folder::{self, Entry},
    git, make_file, make_folder, make_from, names,
    programs::{Program, Programs},
    rename,
};
use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slint::{
    CloseRequestResponse, ComponentHandle, LogicalPosition, Model, ModelRc, SharedString, VecModel,
    platform::{Key, PointerEventButton, WindowEvent},
};

use crate::{
    Act, Choice, Column, Files, Gone, Motion, Place, Row, Theme,
    disks::{self, Disk},
    drag::{Drags, Moved},
    keys::{self, Press},
    look,
    pick::{self, Pick},
    show, talk,
    thumbs::{self, Thumbs},
    watch::Watch,
    work::{self, Job, Question, Reply, Running, Said},
};

mod complete;
mod face;
mod filters;
mod looking;
mod naming;
mod palette;
mod past;
mod pins;
pub mod preview;
mod repo;
mod rights;
mod shelf;
mod sides;
mod sizes;

use face::Face;
use filters::FILTER;
use rights::Rights;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Do something with the app, on the window's own thread.
fn with(work: impl FnOnce(&mut App)) {
    APP.with(|app| {
        if let Some(app) = app.borrow_mut().as_mut() {
            work(app);
        }
    });
}

/// The same, from any thread.
fn later(work: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || with(work));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Location {
    Folder(PathBuf),
    /// What was found below a folder.
    Found(PathBuf, String),
    /// Files about the same as this one.
    Like(PathBuf),
    Trash,
}

impl Location {
    /// The folder that things are done in from here.
    fn folder(&self) -> Option<&Path> {
        match self {
            Self::Folder(at) | Self::Found(at, _) => Some(at),
            Self::Like(path) => path.parent(),
            Self::Trash => None,
        }
    }
}

/// A tab that is not shown now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Tab {
    at: Location,
    back: Vec<Location>,
    forward: Vec<Location>,
    current: Option<OsString>,
}

/// The tabs and places kept for crash recovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Session {
    tabs: Vec<Tab>,
    tab: usize,
}

/// How the sidebar and history name the trash.
const TRASH: &str = "trash:";
/// Before what udisks calls a disk that is not mounted yet.
const DISK: &str = "disk:";

struct Shown {
    entry: Entry,
    path: PathBuf,
    /// If it is in the trash.
    item: Option<Item>,
}

/// What the open question is about.
enum Asked {
    Rename(PathBuf),
    NewFolder(PathBuf),
    KeepFilter,
    /// Empty, or like this one.
    NewFile(PathBuf, Option<PathBuf>),
    /// Properties, with permissions that can be changed.
    Rights,
    /// Save over this, for another program.
    Over(PathBuf),
    Compress(Vec<PathBuf>, PathBuf),
    Erase(Job),
    Work(bool),
    Close,
}

struct App {
    window: Files,
    rows: Rc<VecModel<Row>>,
    /// The folder on the other side, if there are two.
    other: Option<sides::Half>,
    /// The other side is being worked on for a moment, and not the used one.
    aside: bool,
    home: PathBuf,
    config: Config,
    config_text: String,
    keys: Vec<(Press, Do)>,
    people: HashMap<u32, String>,
    at: Location,
    back: Vec<Location>,
    forward: Vec<Location>,
    /// Every tab. The one that is shown is only brought up to date when left.
    tabs: Vec<Tab>,
    tab: usize,
    /// Stops a search that is still going on.
    looking: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// What could be written next in the path, and which look for it counts.
    hints: complete::Hints,
    looks: looking::Looking,
    names: naming::Names,
    completing: std::sync::Arc<std::sync::atomic::AtomicU64>,
    all: Vec<Shown>,
    /// The ones that are not hidden or filtered out, by their place in `all`.
    seen: Vec<usize>,
    selected: BTreeSet<OsString>,
    current: Option<usize>,
    /// What the rows are, in the order they were last drawn in.
    placed: Vec<PathBuf>,
    /// The rows that were drawn as selected.
    marked: BTreeSet<usize>,
    anchor: usize,
    find: String,
    filter: Filter,
    /// What git says about this folder, asked for one at a time.
    git: Option<git::Status>,
    git_busy: std::sync::Arc<std::sync::Mutex<()>>,
    /// Letters typed to jump to a name, and when.
    jump: (String, Option<std::time::Instant>),
    /// Grows with every read, so that a slow one cannot replace a newer.
    turn: u64,
    reading: bool,
    /// Other files than before are about to be shown, from this side.
    fresh: Option<f32>,
    /// The side that is, where the folders do not tell.
    toward: Option<f32>,
    /// Select this once it is there.
    wanted: Option<OsString>,
    problem: String,
    /// Good news, until something else is done.
    said: String,
    config_problem: String,
    trash: Option<Trash>,
    cut: Vec<PathBuf>,
    jobs: VecDeque<Job>,
    running: Option<(Running, &'static str)>,
    /// What the work is, for those who listen.
    about: (&'static str, serde_json::Value),
    asked: Option<Asked>,
    closing: bool,
    done: Vec<past::Past>,
    history: past::History,
    palette: palette::Palette,
    sizes: sizes::Sizes,
    shelf: shelf::Shelf,
    rights: rights::Rights,
    /// The templates in the menu.
    templates: Vec<PathBuf>,
    watch: Option<Watch>,
    always: Vec<Option<i32>>,
    /// Knead tells the colours, so the wallpaper's are not needed.
    knead: bool,
    drags: Option<Drags>,
    tries: u32,
    /// What is being dragged from here.
    dragged: Vec<PathBuf>,
    /// The folder under it, by its row or path, and where the mouse is.
    over: (Option<usize>, String, bool),
    mouse: (f32, f32),
    thumbs: Thumbs,
    /// Small pictures of what is in this folder, and when it had changed.
    pictures: HashMap<PathBuf, (u64, slint::Image)>,
    programs: std::sync::Arc<std::sync::OnceLock<Programs>>,
    /// The programs in the menu, and what they would open.
    openers: (Vec<Program>, Vec<PathBuf>),
    disks: Vec<Disk>,
    /// Things are chosen with a finger, so touching another adds it.
    touching: bool,
    /// What another program waits for, if this window is for that.
    pick: Option<Pick>,
    /// Dropped, while the menu asks what to do with it.
    dropped: Option<(Vec<PathBuf>, PathBuf)>,
    /// False for a picker or the animation preview.
    keep_session: bool,
}

fn config_path() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base = absolute("XDG_CONFIG_HOME").or_else(|| Some(absolute("HOME")?.join(".config")))?;
    Some(base.join("breadbin/config.toml"))
}

fn resumed() -> bool {
    env::var_os("KNEAD_RESUME").is_some_and(|value| value == "1")
}

fn session_path() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let base =
        absolute("XDG_STATE_HOME").or_else(|| Some(absolute("HOME")?.join(".local/state")))?;
    Some(base.join("breadbin/session.json"))
}

/// A saved session is usable only if it has a tab and a position that fits.
fn usable_session(mut session: Session) -> Option<Session> {
    session
        .tabs
        .retain(|tab| !matches!(&tab.at, Location::Folder(path) if path.as_os_str().is_empty()));
    if session.tabs.is_empty() {
        return None;
    }
    session.tab = session.tab.min(session.tabs.len() - 1);
    Some(session)
}

fn load_session() -> Option<Session> {
    let text = fs::read_to_string(session_path()?).ok()?;
    let session: Session = serde_json::from_str(&text).ok()?;
    usable_session(session)
}

fn write_session(session: &Session) -> io::Result<()> {
    let path = session_path().ok_or(io::ErrorKind::NotFound)?;
    let parent = path.parent().ok_or(io::ErrorKind::NotFound)?;
    fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec(session).map_err(io::Error::other)?;
    if fs::read(&path).is_ok_and(|had| had == bytes) {
        return Ok(());
    }
    let temporary = parent.join(format!("session-{}.tmp", std::process::id()));
    fs::write(&temporary, bytes)?;
    if let Err(error) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

fn list<T: Clone + 'static>(all: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(all))
}

fn as_image(made: &image::RgbaImage) -> slint::Image {
    let (w, h) = made.dimensions();
    let pixels = slint::SharedPixelBuffer::clone_from_slice(made.as_raw(), w, h);
    slint::Image::from_rgba8(pixels)
}

/// How often a folder has been read, on any side.
static TURNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Steps to the first or last file, however many there are.
const FAR: isize = isize::MAX / 2;

/// Whether they look the same. Lists are only equal if they are the same one.
fn is_same(a: &Row, b: &Row) -> bool {
    a.cells.iter().eq(b.cells.iter())
        && *a
            == Row {
                cells: a.cells.clone(),
                ..b.clone()
            }
}

/// Letters typed after each other are one name.
fn is_soon(last: std::time::Instant) -> bool {
    last.elapsed().as_millis() < 800
}

fn choice(id: &str, text: &str) -> Choice {
    Choice {
        id: id.into(),
        text: text.into(),
        enabled: true,
        ..Choice::default()
    }
}

fn primary(id: &str, text: &str) -> Choice {
    Choice {
        primary: true,
        ..choice(id, text)
    }
}

fn alarm(id: &str, text: &str) -> Choice {
    Choice {
        alarm: true,
        ..choice(id, text)
    }
}

/// Start a program that outlives us.
fn launch(program: &OsStr, args: &[OsString], folder: &Path) -> io::Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}

fn put_on_clipboard(kind: &str, text: &str) -> io::Result<()> {
    let mut child = Command::new("wl-copy")
        .args(["--type", kind])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut to) = child.stdin.take() {
        to.write_all(text.as_bytes())?;
    }
    thread::spawn(move || child.wait());
    Ok(())
}

fn files_on_clipboard() -> Vec<PathBuf> {
    let out = Command::new("timeout")
        .args(["5", "wl-paste", "--no-newline", "--type", "text/uri-list"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let text = out.ok().filter(|o| o.status.success()).map(|o| o.stdout);
    let text = String::from_utf8(text.unwrap_or_default()).unwrap_or_default();
    text.lines().filter_map(names::from_uri).collect()
}

/// The most that a search shows.
const FOUND: usize = 2000;

/// Look below a folder, by name and then by what files are about.
fn find(at: &Path, words: &str, hidden: bool, go_on: &dyn Fn() -> bool) -> Vec<Shown> {
    let mut paths = Vec::new();
    let small: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    folder::search(at, &small, hidden, &mut |path| {
        paths.push(path.to_owned());
        paths.len() < FOUND && go_on()
    });
    for path in talk::by_meaning(words, at) {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths.into_iter().filter_map(|p| found(p, at)).collect()
}

/// Something that was found, unless it has gone.
fn found(path: PathBuf, below: &Path) -> Option<Shown> {
    // Where it is says more than its name alone.
    let name = path.strip_prefix(below).unwrap_or(&path).as_os_str();
    Some(Shown {
        entry: Entry::read(&path, name.to_owned()).ok()?,
        path,
        item: None,
    })
}

/// What a window for another program can do. It is no place to delete things.
const PICKING: [Do; 13] = [
    Do::Look,
    Do::Back,
    Do::Forward,
    Do::Up,
    Do::Refresh,
    Do::Open,
    Do::NewFolder,
    Do::SelectAll,
    Do::Search,
    Do::Path,
    Do::View,
    Do::Hidden,
    Do::Properties,
];

/// Open a window, or one that chooses something for another program, or one
/// that shows every animation.
pub fn run(
    folder: Option<OsString>,
    pick: Option<Pick>,
    preview: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/".into());
    let start = match folder {
        Some(folder) if preview => home.join(folder),
        Some(folder) => {
            let uri = folder.to_str().and_then(names::from_uri);
            let path = uri.unwrap_or_else(|| PathBuf::from(&folder));
            std::path::absolute(&path)?
        }
        None if pick.is_some() => {
            let asked = pick
                .as_ref()
                .and_then(|p| names::from_uri(p.folder.as_ref()?));
            let known = asked.into_iter().chain(pick::last_folder());
            known
                .into_iter()
                .find(|f| f.is_dir())
                .unwrap_or_else(|| home.clone())
        }
        None => home.clone(),
    };
    let window = Files::new()?;
    if preview {
        talk::be_quiet();
    }
    let keep_session = pick.is_none() && !preview;
    let saved_session = (keep_session && resumed()).then(load_session).flatten();
    let id = if pick.is_some() {
        "breadbin-picker"
    } else {
        "breadbin"
    };
    let _ = slint::set_xdg_app_id(id);
    let rows = Rc::new(VecModel::default());
    window.set_rows(ModelRc::from(rows.clone()));
    let watch = Watch::new(|| later(App::changed));
    let mut app = App {
        window: window.clone_strong(),
        rows,
        other: None,
        aside: false,
        placed: Vec::new(),
        config: Config::default(),
        config_text: String::new(),
        keys: keys::all(&Config::default())?,
        people: show::people(),
        at: Location::Folder(home.clone()),
        home,
        back: Vec::new(),
        forward: Vec::new(),
        tabs: Vec::new(),
        tab: 0,
        looking: std::sync::Arc::default(),
        hints: complete::Hints::default(),
        looks: looking::Looking::default(),
        names: naming::Names::default(),
        completing: std::sync::Arc::default(),
        all: Vec::new(),
        seen: Vec::new(),
        selected: BTreeSet::new(),
        current: None,
        marked: BTreeSet::new(),
        anchor: 0,
        find: String::new(),
        filter: Filter::default(),
        git: None,
        git_busy: std::sync::Arc::default(),
        jump: (String::new(), None),
        turn: 0,
        reading: false,
        fresh: None,
        toward: None,
        wanted: None,
        problem: String::new(),
        said: String::new(),
        config_problem: String::new(),
        trash: Trash::new().ok(),
        cut: Vec::new(),
        jobs: VecDeque::new(),
        running: None,
        about: ("", serde_json::Value::Null),
        asked: None,
        closing: false,
        done: Vec::new(),
        history: past::History::default(),
        palette: palette::Palette::default(),
        sizes: sizes::Sizes::default(),
        shelf: shelf::Shelf::default(),
        rights: rights::Rights::default(),
        templates: Vec::new(),
        watch,
        always: Vec::new(),
        knead: false,
        drags: None,
        tries: 0,
        dragged: Vec::new(),
        over: (None, String::new(), false),
        mouse: (0.0, 0.0),
        disks: Vec::new(),
        touching: false,
        pick,
        dropped: None,
        keep_session,
        thumbs: Thumbs::new(|path, made| {
            // Made into a picture for the window there, since that is not shared.
            later(move |app| {
                let twice = made.clone().filter(|_| app.other.is_some());
                app.on_other(|app| app.pictured(path.clone(), twice));
                app.pictured(path, made);
            });
        }),
        pictures: HashMap::new(),
        programs: std::sync::Arc::default(),
        openers: Default::default(),
    };
    let programs = app.programs.clone();
    thread::spawn(move || drop(programs.set(Programs::new())));
    app.knead = look::follow(|all| later(move |app| look::from_knead(&app.window, &all)));
    if !app.knead {
        look::from_wallpaper(&app.window);
    }
    if app.pick.is_none() && !preview {
        let answer =
            |request| talk::reply_to(|to| later(move |app| drop(to.send(app.asked_for(&request)))));
        if let Err(error) = talk::listen(answer) {
            eprintln!("breadbin: no socket for scripts: {error}");
        }
    }
    disks::follow(|all| {
        later(move |app| {
            app.disks = all;
            app.fill_places();
        });
    });
    app.tabs.push(app.as_tab());
    // Watched even before there is a file in it.
    let config = config_path();
    let folders = [
        config.as_deref().and_then(Path::parent),
        look::palette().as_deref().and_then(Path::parent),
    ]
    .map(|p| p.map(Path::to_owned));
    if let (Some(watch), [config, palette]) = (&app.watch, &folders) {
        if let Some(config) = config {
            let _ = fs::create_dir_all(config);
            app.always.push(watch.always(config));
        }
        if let Some(palette) = palette.as_ref().filter(|_| !app.knead) {
            app.always.push(watch.always(palette));
        }
    }
    app.read_config();
    app.dress();
    app.fill_pick(true);
    if let Some(session) = saved_session {
        app.restore_session(session);
    } else if start.is_dir() || !start.exists() {
        // A file opens the folder it is in.
        app.go(Location::Folder(start), false);
    } else {
        app.wanted = start.file_name().map(Into::into);
        app.go(
            Location::Folder(start.parent().unwrap_or(&start).into()),
            false,
        );
    }
    APP.with(|slot| *slot.borrow_mut() = Some(app));
    connect(&window);
    // What comes in first would be over before the window is there to see.
    let mut drawn = false;
    let _ = window.window().set_rendering_notifier(move |state, _| {
        if matches!(state, slint::RenderingState::AfterRendering) && !drawn {
            drawn = true;
            later(|app| app.window.set_waiting(false));
        }
    });
    window.show()?;
    let _steps = preview.then(|| preview::start(&window));
    let timer = slint::Timer::default();
    // The window has no place on the screen before the first turn of the loop.
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(50),
        || {
            with(|app| {
                if app.drags.is_none() && app.tries < 40 {
                    app.tries += 1;
                    let tell = |moved| later(move |app| app.moved(moved));
                    app.drags = Drags::new(app.window.window(), tell);
                }
            });
        },
    );
    let stop = slint::Timer::default();
    stop.start(
        slint::TimerMode::SingleShot,
        std::time::Duration::from_millis(2200),
        move || timer.stop(),
    );
    slint::run_event_loop()?;
    talk::hang_up();
    // Without closing the display, which another thread is still reading.
    std::process::exit(0);
}

fn connect(window: &Files) {
    let act = window.global::<Act>();
    act.on_run(|id| with(|app| app.run(&id)));
    act.on_choose(|id| {
        with(|app| {
            app.window.set_menu_open(false);
            app.run(&id);
        });
    });
    act.on_go(|path| {
        with(|app| app.go_to_place(&path));
    });
    act.on_pick(|index, ctrl, shift| {
        with(|app| {
            app.window.set_menu_open(false);
            app.window.invoke_take_keys();
            match usize::try_from(index) {
                Ok(index) => app.pick(index, ctrl, shift),
                Err(_) if !ctrl && !shift => app.clear(),
                Err(_) => {}
            }
        });
    });
    act.on_open(|index| {
        with(|app| {
            if let Ok(index) = usize::try_from(index) {
                app.pick(index, false, false);
                app.open();
            }
        });
    });
    act.on_columns(|x, y| {
        with(|app| {
            app.window.set_menu_x(x);
            app.window.set_menu_y(y);
            app.choose_columns(None);
        });
    });
    act.on_tap(|index| with(|app| app.tap(index as usize)));
    act.on_hold(|index, x, y| {
        with(|app| {
            app.touching = true;
            app.menu(index, x, y);
        });
    });
    act.on_use_side(|right| with(|app| app.use_side(right)));
    act.on_need(|index, right| {
        with(|app| {
            app.on_side(right, |app| app.need(index));
        })
    });
    act.on_drag(|index| with(|app| app.drag(index)));
    act.on_over(|row, path, right, there| {
        with(|app| {
            let one = (usize::try_from(row).ok(), path.into(), right);
            // Another one may already be known when this one is left.
            if there {
                app.over = one;
            } else if app.over == one {
                app.over = (None, String::new(), right);
            }
        });
    });
    act.on_menu(|index, x, y| with(|app| app.menu(index, x, y)));
    act.on_menu_at(|x, y| {
        with(|app| {
            app.window.set_menu_x(x);
            app.window.set_menu_y(y);
        });
    });
    act.on_accept(|| with(App::accept));
    act.on_named(|_| with(|app| app.fill_pick(false)));
    act.on_key(|text, ctrl, alt, shift| {
        let mut used = false;
        with(|app| used = app.key(&text, ctrl, alt, shift));
        used
    });
    act.on_sort(|id| with(|app| app.sort_by(&id)));
    act.on_width(|id, width| with(|app| app.widen(&id, width)));
    act.on_find(|text| {
        with(|app| {
            app.find = text.to_lowercase();
            app.fill();
        });
    });
    act.on_deeper(|text| with(|app| app.search(&text)));
    act.on_tab(|n| with(|app| app.show_tab(n as usize)));
    act.on_close_tab(|n| with(|app| app.close_tab(n as usize)));
    act.on_path_edited(|text| with(|app| app.complete(&text)));
    act.on_path_key(|text| {
        let mut done = false;
        with(|app| done = app.path_key(&text));
        done
    });
    act.on_turn_right(|n| with(|app| app.turn_right(n as usize)));
    act.on_move_place(|n, gap| with(|app| app.move_place(n as usize, gap as usize)));
    act.on_place_menu(|n, x, y| with(|app| app.place_menu(n as usize, x, y)));
    act.on_palette_edited(|| with(App::search_palette));
    act.on_palette_key(|text| {
        let mut used = false;
        with(|app| used = app.palette_key(&text));
        used
    });
    act.on_palette_run(|n| with(|app| app.run_palette(n)));
    act.on_hide_palette(|| with(App::hide_palette));
    act.on_into_size(|n| with(|app| app.look_into(n as usize)));
    act.on_out_of_size(|| with(App::out_of_size));
    act.on_go_to_size(|n| with(|app| app.go_to_size(n as usize)));
    act.on_hide_sizes(|| with(App::hide_sizes));
    act.on_undo_one(|id| with(|app| app.undo_one(id as u64)));
    act.on_hide_history(|| with(App::hide_history));
    act.on_name_on(|| with(App::name_on));
    act.on_give_names(|| with(App::give_names));
    act.on_stop_naming(|| with(App::stop_naming));
    act.on_stop_looking(|| with(App::stop_looking));
    act.on_take_hint(|n| with(|app| app.take_hint(n as usize)));
    act.on_typed(|text| with(|app| app.typed(&text)));
    act.on_answer(|id, text, all| with(|app| app.answer(&id, &text, all)));
    act.on_cancel(|| with(App::stop_typing));
    window.window().on_close_requested(|| {
        let mut busy = false;
        with(|app| {
            busy = app.running.is_some();
            if busy {
                app.ask(
                    Asked::Close,
                    "Files is still working",
                    "What is done so far stays, and nothing is lost.",
                    None,
                    false,
                    vec![
                        primary("stay", "Keep going"),
                        alarm("stop", "Stop and close"),
                    ],
                );
            }
        });
        if busy {
            return CloseRequestResponse::KeepWindowShown;
        }
        let _ = slint::quit_event_loop();
        CloseRequestResponse::HideWindow
    });
}

impl App {
    /// The side of the window that is being used.
    fn face(&self) -> Face<'_> {
        Face {
            window: &self.window,
            right: self.window.get_on_right(),
        }
    }

    // Settings

    fn read_config(&mut self) {
        let text = config_path().map(fs::read_to_string);
        let text = match text {
            Some(Ok(text)) => text,
            Some(Err(e)) if e.kind() != io::ErrorKind::NotFound => {
                self.config_problem = format!("config.toml: {}", work::reason(&e));
                return;
            }
            _ => String::new(),
        };
        let read = Config::parse(&text).and_then(|c| Ok((keys::all(&c)?, c)));
        match read {
            Ok((keys, config)) => {
                (self.keys, self.config) = (keys, config);
                self.config_problem.clear();
            }
            // The last good one stays.
            Err(why) => {
                let why = why.split_whitespace().collect::<Vec<_>>().join(" ");
                self.config_problem = format!("config.toml: {why}");
            }
        }
        self.config_text = text;
    }

    /// The settings for the folder that is shown.
    fn here(&self) -> Config {
        match &self.at {
            Location::Folder(path) => self.config.in_folder(path, &self.home),
            Location::Found(..) | Location::Like(_) | Location::Trash => self.config.clone(),
        }
    }

    /// Keep something that was changed in the window. It goes to the folder's
    /// own settings if it has this one.
    fn keep(&mut self, path: &[&str], value: impl Into<config::Value>) {
        let has = |special: &config::Special| match path[0] {
            "sort" => special.sort.is_some(),
            "view" => special.view.is_some(),
            "hidden" => special.hidden.is_some(),
            "columns" => special.columns.is_some(),
            _ => false,
        };
        let own = self.own_name().filter(|n| has(&self.config.folders[*n]));
        let own = own.cloned();
        let mut whole: Vec<&str> = own.iter().flat_map(|n| ["folder", n.as_str()]).collect();
        whole.extend(path);
        // Not over a file that is being worked on.
        let text = config_path().and_then(|p| fs::read_to_string(p).ok());
        let new = config::change(&text.unwrap_or_default(), &whole, value);
        self.save_config(new);
    }

    fn save_config(&mut self, new: Result<String, String>) {
        let saved = new.and_then(|text| {
            let path = config_path().ok_or("there is no home folder")?;
            config::save(&path, &text).map_err(|e| work::reason(&e))
        });
        match saved {
            Ok(()) => {
                self.read_config();
                self.on_both(Self::dress);
            }
            Err(why) => self.config_problem = format!("config.toml: {why}"),
        }
        self.on_both(Self::fill);
    }

    /// Everything that comes from the settings.
    fn dress(&mut self) {
        let here = self.here();
        let w = &self.window;
        let side = |side: Side| match side {
            Side::Top => "top",
            Side::Bottom => "bottom",
            Side::Left => "left",
            Side::Right => "right",
            Side::Hidden => "hidden",
        };
        w.set_toolbar(side(here.toolbar.place).into());
        w.set_sidebar(side(here.sidebar.place).into());
        w.set_sidebar_width(here.sidebar.width as f32);
        let grid = here.view == View::Grid;
        let turned = self.face().get_grid() != grid;
        self.face().set_grid(grid);
        let moves = w.global::<Motion>();
        moves.set_own(here.motion.map_or(-1.0, look::pace));
        moves.set_own_bounces(here.motion == Some(config::Motion::Bouncy));
        if turned {
            self.come_in(0.0);
        }
        w.set_single(here.click == Click::Single);
        w.set_icon_size(here.icon_size as f32);
        w.set_row_height(here.row_height as f32);
        let mut fixed = 0.0;
        let columns = here.columns.iter().map(|c| {
            let width = here.widths.get(c).copied().filter(|_| *c != Col::Name);
            let width = width.unwrap_or(show::usual_width(*c)) as f32;
            fixed += width;
            Column {
                id: show::id(*c).into(),
                title: show::title(*c).into(),
                width,
                sorted: match (here.sort.by == *c, here.sort.descending) {
                    (true, false) => "up",
                    (true, true) => "down",
                    _ => "",
                }
                .into(),
            }
        });
        self.face().set_columns(list(columns.collect()));
        self.face().set_fixed(fixed);
        if !self.aside {
            self.fill_places();
            self.fill_tools();
        }
    }

    /// Let the files that are shown now come in, in place of others: from the
    /// right with 1, from the left with -1, or from below with 0.
    fn come_in(&self, side: f32) {
        self.set_side(side);
        self.face().set_entering(true);
        // It only moves from there if it was asked for there.
        self.face().get_entered();
        self.face().set_entering(false);
    }

    fn set_side(&self, side: f32) {
        self.face().set_enter_x(side * 90.0);
        let below = if side == 0.0 { 48.0 } else { 0.0 };
        self.face().set_enter_y(below);
    }

    fn fill_tools(&self) {
        let choices = |acts: &[Do]| {
            // The path is always in the middle.
            let acts = acts.iter().filter(|a| **a != Do::Path && self.may(**a));
            let choices = acts.map(|act| {
                let (id, icon, text) = show::act(*act);
                let enabled = match act {
                    Do::Back => !self.back.is_empty(),
                    Do::Forward => !self.forward.is_empty(),
                    Do::Up => match &self.at {
                        Location::Folder(at) => at.parent().is_some(),
                        at => matches!(at, Location::Found(..) | Location::Like(_)),
                    },
                    _ => true,
                };
                Choice {
                    icon: icon.into(),
                    enabled,
                    ..choice(id, text)
                }
            });
            list(choices.collect())
        };
        self.window.set_left(choices(&self.config.toolbar.left));
        self.window.set_right(choices(&self.config.toolbar.right));
    }

    fn fill_places(&self) {
        let dirs = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let dirs = dirs.unwrap_or_else(|| self.home.join(".config"));
        let dirs = fs::read_to_string(dirs.join("user-dirs.dirs")).unwrap_or_default();
        let known = |name: &str| -> PathBuf {
            let key = format!(
                "XDG_{}_DIR=",
                name.to_uppercase().replace("DOWNLOADS", "DOWNLOAD")
            );
            let line = dirs.lines().find_map(|l| l.strip_prefix(&key));
            let path = line.map(|l| l.trim_matches('"').to_owned());
            match path.as_deref().map(|p| (p.strip_prefix("$HOME"), p)) {
                Some((Some(rest), _)) => self.home.join(rest.trim_start_matches('/')),
                Some((None, path)) => path.into(),
                None => {
                    let mut letters = name.chars();
                    let first = letters.next().map(|c| c.to_uppercase().to_string());
                    self.home.join(first.unwrap_or_default() + letters.as_str())
                }
            }
        };
        let mut all = Vec::new();
        // Which one of the config file it is for.
        let item_now = std::cell::Cell::new(0);
        let mut add = |title: String, icon: &str, path: &Path| {
            let here = matches!(&self.at, Location::Folder(at) if at == path);
            all.push(Place {
                title: title.into(),
                icon: icon.into(),
                path: path.to_string_lossy().as_ref().into(),
                here,
                eject: SharedString::new(),
                item: item_now.get(),
            });
        };
        let last = |p: &Path| {
            let name = p.file_name().unwrap_or(p.as_os_str());
            name.to_string_lossy().into_owned()
        };
        for (n, item) in self.config.sidebar.items.iter().enumerate() {
            item_now.set(n as i32);
            match item.as_str() {
                "home" => add("Home".into(), "folder", &self.home),
                "trash" if self.pick.is_some() => {}
                "trash" => add("Trash".into(), "x", Path::new(TRASH)),
                "disks" => {
                    for disk in &self.disks {
                        let id = PathBuf::from(format!("{DISK}{}", disk.id));
                        add(disk.name.clone(), "shelf", disk.at.as_ref().unwrap_or(&id));
                    }
                    let known: Vec<_> = self.disks.iter().filter_map(|d| d.at.as_ref()).collect();
                    let away = ["/run/media", "/media", "/mnt"];
                    let mounts = disk::mounts();
                    for m in mounts
                        .iter()
                        .filter(|m| away.iter().any(|a| m.starts_with(a)) && !known.contains(m))
                    {
                        add(last(m), "shelf", m);
                    }
                }
                filter if filter.starts_with(FILTER) => {
                    if let Some(saved) = self.saved_filter(filter) {
                        add(saved.name.clone(), "mark", Path::new(filter));
                    }
                }
                path if path.starts_with(['/', '~']) => {
                    let path = match path.strip_prefix('~') {
                        Some(rest) => self.home.join(rest.trim_start_matches('/')),
                        None => path.into(),
                    };
                    add(last(&path), "folder", &path);
                }
                name => {
                    let path = known(name);
                    if path.is_dir() && path != self.home {
                        add(last(&path), "folder", &path);
                    }
                }
            }
        }
        for place in &mut all {
            place.here |= self.at == Location::Trash && place.path == TRASH;
            let path = Path::new(place.path.as_str());
            let disk = self.disks.iter().find(|d| d.at.as_deref() == Some(path));
            if let Some(disk) = disk {
                place.eject = format!("eject:{}", disk.id).into();
            }
        }
        // A filter that is on says more than its folder.
        if let Some(n) = all.iter().position(|p| self.is_filter_here(&p.path)) {
            for (m, place) in all.iter_mut().enumerate() {
                place.here = m == n;
            }
        }
        let here = all.iter().position(|p| p.here);
        self.window.set_here(here.map_or(-1, |n| n as i32));
        let old = self.window.get_places();
        if old.row_count() != all.len() {
            return self.window.set_places(list(all));
        }
        // Made anew, they would forget that the mouse is pressed on them.
        for (n, place) in all.into_iter().enumerate() {
            if old.row_data(n).as_ref() != Some(&place) {
                old.set_row_data(n, place);
            }
        }
    }

    /// A watched folder changed.
    fn changed(&mut self) {
        let text = config_path().and_then(|p| fs::read_to_string(p).ok());
        if text.unwrap_or_default() != self.config_text {
            self.read_config();
            self.on_both(Self::dress);
        }
        if !self.knead {
            look::from_wallpaper(&self.window);
        }
        self.on_both(Self::read);
        self.look_back();
        self.check_shelf();
    }

    // Folders

    /// Go to a folder, the trash or a disk, as the sidebar names them.
    fn go_to_place(&mut self, path: &str) {
        let to = match path {
            TRASH => Location::Trash,
            filter if filter.starts_with(FILTER) => return self.go_to_filter(filter),
            path => match path.strip_prefix(DISK) {
                Some(id) => return self.mount(id),
                None => Location::Folder(path.into()),
            },
        };
        self.go(to, true);
    }

    fn go(&mut self, to: Location, remember: bool) {
        if remember && to != self.at {
            self.back.push(self.at.clone());
            self.forward.clear();
        }
        let moved = to != self.at || self.turn == 0;
        let side = match (&self.at, &to) {
            (Location::Folder(old), Location::Folder(new)) if old == new => 0.0,
            (Location::Folder(old), Location::Folder(new)) if new.starts_with(old) => 1.0,
            (Location::Folder(old), Location::Folder(new)) if old.starts_with(new) => -1.0,
            _ => 0.0,
        };
        let side = self.toward.take().unwrap_or(side);
        if moved {
            self.go_out(side);
        }
        self.at = to;
        if moved {
            self.selected.clear();
            self.current = None;
            self.find.clear();
            self.filter = Filter::default();
            self.forget_git();
            if !self.aside {
                self.window.set_filter_open(false);
            }
            self.problem.clear();
            if !self.aside {
                self.said.clear();
            }
            self.all.clear();
            if self.other.is_none() {
                self.thumbs.forget();
            }
            self.pictures.clear();
            if !self.aside {
                self.window.set_writing(false);
                self.window.set_finding(false);
                self.window.set_found("".into());
            }
            self.face().invoke_to_top();
            self.fresh = Some(side);
        }
        if let (Location::Folder(path), Some(watch)) = (&self.at, &mut self.watch) {
            watch.follow(self.window.get_on_right(), path, &self.always);
        }
        self.show_place();
        self.dress();
        self.read();
        if moved && self.pick.is_none() {
            talk::tell("opened", self.place());
        }
        self.save_session();
    }

    /// Say where this is.
    fn show_place(&mut self) {
        let (title, path) = match &self.at {
            Location::Trash => ("Trash".into(), "Trash".into()),
            Location::Found(at, words) => {
                let title = format!("\u{201c}{words}\u{201d}");
                (title.into(), at.to_string_lossy())
            }
            Location::Like(path) => {
                let name = path.file_name().unwrap_or(path.as_os_str());
                let title = format!("Like {}", name.to_string_lossy());
                (title.into(), path.to_string_lossy())
            }
            Location::Folder(path) => {
                let name = path.file_name().unwrap_or(path.as_os_str());
                (name.to_string_lossy(), path.to_string_lossy())
            }
        };
        self.face().set_title_left(title.as_ref().into());
        let title = self.pick.as_ref().map_or(title.as_ref(), |p| &p.title);
        if !self.aside {
            self.window.set_folder_title(title.into());
            self.window.set_path(path.as_ref().into());
            self.fill_places();
            self.fill_tools();
            self.show_filter();
        }
        self.fill_tabs();
    }

    /// Read the folder away from the window, which may take a while.
    fn read(&mut self) {
        self.turn = TURNS.fetch_add(1, Relaxed) + 1;
        self.reading = true;
        let (turn, at) = (self.turn, self.at.clone());
        let here = self.here();
        let (trash, sort, hidden) = (self.trash.clone(), here.sort, here.hidden);
        // Any search before this one stops.
        self.looking.store(turn, Relaxed);
        let looking = self.looking.clone();
        let home = self.home.clone();
        thread::spawn(move || {
            let all = match &at {
                Location::Folder(path) => folder::read(path).map(|mut all| {
                    folder::sort(&mut all, &sort);
                    let shown = |entry: Entry| Shown {
                        path: path.join(&entry.name),
                        entry,
                        item: None,
                    };
                    all.into_iter().map(shown).collect::<Vec<_>>()
                }),
                Location::Found(at, words) => {
                    let go_on = || looking.load(Relaxed) == turn;
                    Ok(find(at, words, hidden, &go_on))
                }
                Location::Like(path) => match talk::related(path) {
                    Ok(all) => Ok(all.into_iter().filter_map(|p| found(p, &home)).collect()),
                    Err(why) => Err(io::Error::other(why)),
                },
                Location::Trash => {
                    let items = trash.map(|t| t.list()).unwrap_or_default().into_iter();
                    let shown = |item: Item| {
                        let name = item.from.file_name().unwrap_or_default().to_owned();
                        Some(Shown {
                            entry: Entry::read(&item.file, name).ok()?,
                            path: item.file.clone(),
                            item: Some(item),
                        })
                    };
                    Ok(items.filter_map(shown).collect())
                }
            };
            later(move |app| app.arrived(turn, all));
        });
        if self.all.is_empty() {
            self.fill();
        }
    }

    fn arrived(&mut self, turn: u64, found: io::Result<Vec<Shown>>) {
        if self.other.as_ref().is_some_and(|o| o.turn == turn) {
            return self.on_other(|app| app.arrived(turn, found));
        }
        if turn != self.turn {
            return;
        }
        self.reading = false;
        let current = self.current.and_then(|i| Some(self.get(i)?.path.clone()));
        match found {
            Ok(all) => {
                self.all = all;
                self.problem.clear();
            }
            Err(error) => {
                self.all.clear();
                self.problem = work::reason(&error);
            }
        }
        self.sift();
        let wanted = self.wanted.take_if(|_| true);
        if let Some(name) = wanted {
            let at = self
                .seen
                .iter()
                .position(|i| self.all[*i].entry.name == name);
            if let Some(at) = at {
                self.pick(at, false, false);
            } else {
                // It may only come with the next change.
                self.wanted = Some(name);
            }
        } else if let Some(path) = current {
            self.current = self.seen.iter().position(|i| self.all[*i].path == path);
        }
        let there: BTreeSet<_> = self.all.iter().map(|s| s.path.as_os_str()).collect();
        self.selected.retain(|p| there.contains(p.as_os_str()));
        self.fill();
        if let Some(side) = self.fresh.take() {
            self.come_in(side);
        }
        self.ask_git();
    }

    fn get(&self, index: usize) -> Option<&Shown> {
        self.all.get(*self.seen.get(index)?)
    }

    /// Leave out what is hidden or does not have what was searched for.
    fn sift(&mut self) {
        let hidden = self.here().hidden || self.at == Location::Trash;
        let now = std::time::SystemTime::now();
        let fits = |s: &Shown| {
            let name = || s.entry.name.to_string_lossy().to_lowercase();
            let wanted = self.pick.as_ref().is_none_or(|p| {
                let all = || self.programs.get_or_init(Programs::new);
                s.entry.folder || !p.folders_only() && p.wants(Path::new(&s.entry.name), all())
            });
            (hidden || !s.entry.hidden)
                && wanted
                && self.filter.fits(&s.entry, now)
                && (self.find.is_empty() || name().contains(&self.find))
        };
        let all = self.all.iter().enumerate();
        self.seen = all.filter(|(_, s)| fits(s)).map(|(i, _)| i).collect();
    }

    fn cell(&self, shown: &Shown, column: Col) -> SharedString {
        let (e, now) = (&shown.entry, Local::now());
        let time = |t: Option<_>| t.map(|t| show::time(t, now)).unwrap_or_default();
        match column {
            Col::Name => e.name.to_string_lossy().into_owned(),
            Col::Size if e.folder => String::new(),
            Col::Size => show::size(e.size),
            Col::Kind => show::kind(e),
            Col::Modified => time(e.modified),
            Col::Created => time(e.created),
            Col::Owner => {
                let name = self.people.get(&e.owner).cloned();
                name.unwrap_or_else(|| e.owner.to_string())
            }
            Col::Permissions => show::permissions(e.mode),
        }
        .into()
    }

    fn fill(&mut self) {
        self.sift();
        self.current = self.current.filter(|i| *i < self.seen.len());
        let columns = self.here().columns;
        let now: Vec<PathBuf> = self
            .seen
            .iter()
            .map(|i| self.all[*i].path.clone())
            .collect();
        let old = std::mem::replace(&mut self.placed, now);
        let slides = self.fresh.is_none() && old != self.placed;
        let was: HashMap<&Path, usize> = if slides {
            old.iter()
                .enumerate()
                .map(|(n, p)| (p.as_path(), n))
                .collect()
        } else {
            HashMap::new()
        };
        if slides {
            self.leave(&old);
        }
        let rows = self.seen.iter().enumerate().map(|(n, i)| {
            let shown = &self.all[*i];
            let was = if slides {
                was.get(shown.path.as_path()).map_or(-1, |n| *n as i32)
            } else {
                // It may still be on its way from there.
                self.rows.row_data(n).map_or(n as i32, |row| row.was)
            };
            Row {
                name: shown.entry.name.to_string_lossy().as_ref().into(),
                icon: show::icon(&shown.entry).into(),
                cells: list(columns.iter().map(|c| self.cell(shown, *c)).collect()),
                selected: self.selected.contains(shown.path.as_os_str()),
                faint: shown.entry.hidden || self.cut.contains(&shown.path),
                picture: self.picture_of(shown).unwrap_or_default(),
                mark: self.git_word(shown).into(),
                was,
            }
        });
        let rows: Vec<Row> = rows.collect();
        if !slides && self.fresh.is_none() && rows.len() == self.rows.row_count() {
            // Made anew, they would forget that the mouse is pressed on them.
            for (n, row) in rows.into_iter().enumerate() {
                if !self.rows.row_data(n).is_some_and(|old| is_same(&old, &row)) {
                    self.rows.set_row_data(n, row);
                }
            }
        } else {
            self.rows.set_vec(rows);
        }
        if slides {
            // Not for what was only left out by a search.
            self.face()
                .set_glows(self.find.is_empty() && self.filter.is_empty() && !old.is_empty());
            self.face().set_sliding(true);
            // As in `come_in`.
            self.face().get_settled();
            self.face().get_glow();
            self.face().set_sliding(false);
        }
        self.marked = self.lit();
        self.tell();
        self.look_on();
    }

    /// Keep those in view that are not there any more, to see them go.
    fn leave(&self, old: &[PathBuf]) {
        let there: BTreeSet<&Path> = self.placed.iter().map(PathBuf::as_path).collect();
        let mut gone = self.in_view();
        gone.retain(|g| {
            let path = old.get(g.index as usize);
            path.is_some_and(|p| !there.contains(p.as_path()))
        });
        self.face().set_gone(list(gone));
    }

    /// The rows that can be seen, as they were last drawn.
    fn in_view(&self) -> Vec<Gone> {
        let first = self.face().get_first().max(0);
        let rows = (first..first + self.face().get_seen()).map_while(|index| {
            let row = self.rows.row_data(index as usize)?;
            Some(Gone { row, index })
        });
        rows.collect()
    }

    /// Let the files that are shown now go, to make way for another folder.
    fn go_out(&self, side: f32) {
        self.face().set_gone(ModelRc::default());
        self.face().set_before(list(self.in_view()));
        self.face().invoke_remember();
        self.set_side(side);
        self.face().set_leaving(true);
        // As in `come_in`.
        self.face().get_stays();
        self.face().set_leaving(false);
    }

    fn picture_of(&self, shown: &Shown) -> Option<slint::Image> {
        let (changed, picture) = self.pictures.get(&shown.path)?;
        let current = *changed == thumbs::seconds(shown.entry.modified);
        current.then(|| picture.clone())
    }

    /// A file has come into view.
    fn need(&mut self, index: i32) {
        let shown = usize::try_from(index).ok().and_then(|i| self.get(i));
        let Some(shown) = shown.filter(|s| !s.entry.folder && thumbs::can(&s.entry.ending()))
        else {
            return;
        };
        let (path, changed) = (shown.path.clone(), thumbs::seconds(shown.entry.modified));
        if self
            .pictures
            .get(&path)
            .is_none_or(|(known, _)| *known != changed)
        {
            // Empty until it is made, and if it cannot be.
            self.pictures
                .insert(path.clone(), (changed, slint::Image::default()));
            self.thumbs.ask(path, changed);
        }
    }

    fn pictured(&mut self, path: PathBuf, made: Option<image::RgbaImage>) {
        let (Some(made), Some(known)) = (made, self.pictures.get_mut(&path)) else {
            return;
        };
        known.1 = as_image(&made);
        let picture = known.1.clone();
        let at = self.seen.iter().position(|i| self.all[*i].path == path);
        if let Some((at, mut row)) = at.and_then(|at| Some((at, self.rows.row_data(at)?))) {
            row.picture = picture;
            self.rows.set_row_data(at, row);
        }
    }

    /// The rows that are selected.
    fn lit(&self) -> BTreeSet<usize> {
        let chosen = |n: &usize| {
            let shown = self.get(*n);
            shown.is_some_and(|s| self.selected.contains(s.path.as_os_str()))
        };
        // Mostly it is only the current one, and a folder can be very full.
        match (self.selected.len(), self.current.filter(chosen)) {
            (0, _) => BTreeSet::new(),
            (1, Some(one)) => [one].into(),
            _ => (0..self.seen.len()).filter(chosen).collect(),
        }
    }

    /// Only what is selected is different, so only those rows are touched.
    fn mark(&mut self) {
        let now = self.lit();
        for n in now.union(&self.marked) {
            let (Some(mut row), Some(i)) = (self.rows.row_data(*n), self.seen.get(*n)) else {
                continue;
            };
            let selected = self.selected.contains(self.all[*i].path.as_os_str());
            if row.selected != selected {
                row.selected = selected;
                self.rows.set_row_data(*n, row);
            }
        }
        self.marked = now;
        self.tell();
        self.look_on();
    }

    fn tell(&self) {
        let w = &self.window;
        self.face()
            .set_current(self.current.map_or(-1, |n| n as i32));
        if !self.aside {
            w.set_ready(self.is_ready());
        }
        let empty = match (&self.at, self.find.is_empty()) {
            (Location::Found(..) | Location::Like(_), _) if self.reading => "Searching\u{2026}",
            _ if self.reading => "",
            _ if !self.problem.is_empty() => &self.problem,
            (_, false) => "Nothing here has that in its name.",
            _ if !self.filter.is_empty() && !self.all.is_empty() => "Nothing here fits the filter.",
            (Location::Trash, _) => "The trash is empty.",
            (Location::Found(..) | Location::Like(_), _) => "Nothing was found.",
            _ if !self.all.is_empty() && self.pick.is_some() => "Nothing here is of that kind.",
            _ if !self.all.is_empty() => "Everything in here is hidden.",
            _ => "This folder is empty.",
        };
        self.face().set_empty(empty.into());
        if self.aside {
            return;
        }
        let count = |n: usize| match n {
            1 => "1 item".to_owned(),
            n => format!("{n} items"),
        };
        let chosen = self.chosen();
        let status = if !self.config_problem.is_empty() {
            self.config_problem.clone()
        } else if !self.problem.is_empty() {
            self.problem.clone()
        } else if chosen.is_empty() && !self.said.is_empty() {
            self.said.clone()
        } else if chosen.is_empty() {
            count(self.seen.len())
        } else {
            let bytes: u64 = chosen.iter().map(|s| s.entry.size).sum();
            let folders = chosen.iter().any(|s| s.entry.folder);
            let size = if folders {
                String::new()
            } else {
                format!(", {}", show::size(bytes))
            };
            format!("{} selected{size}", count(chosen.len()))
        };
        w.set_status(status.into());
        w.set_branch(self.branch().into());
        w.set_warn(!self.config_problem.is_empty() || !self.problem.is_empty());
    }

    // Tabs

    /// Bring back the tabs, places and history saved before a crash.
    fn restore_session(&mut self, session: Session) {
        self.tabs = session.tabs;
        self.tab = session.tab.min(self.tabs.len() - 1);
        let tab = self.tabs[self.tab].clone();
        self.back = tab.back;
        self.forward = tab.forward;
        self.wanted = tab.current;
        self.turn = 0;
        self.go(tab.at, false);
    }

    fn save_session(&self) {
        if !self.keep_session {
            return;
        }
        let mut tabs = self.tabs.clone();
        if let Some(tab) = tabs.get_mut(self.tab) {
            let mut now = self.as_tab();
            if now.current.is_none() {
                now.current = self.wanted.clone();
            }
            *tab = now;
        }
        let session = Session {
            tabs,
            tab: self.tab,
        };
        if let Err(error) = write_session(&session) {
            eprintln!("breadbin: could not save the session: {error}");
        }
    }

    fn as_tab(&self) -> Tab {
        Tab {
            at: self.at.clone(),
            back: self.back.clone(),
            forward: self.forward.clone(),
            current: self
                .current
                .and_then(|i| Some(self.get(i)?.entry.name.clone())),
        }
    }

    fn fill_tabs(&mut self) {
        let now = self.as_tab();
        if let Some(tab) = self.tabs.get_mut(self.tab) {
            *tab = now;
        }
        let title = |tab: &Tab| match &tab.at {
            Location::Folder(at) => at
                .file_name()
                .unwrap_or(at.as_os_str())
                .to_string_lossy()
                .into_owned(),
            Location::Found(_, words) => format!("\u{201c}{words}\u{201d}"),
            Location::Like(path) => {
                let name = path.file_name().unwrap_or(path.as_os_str());
                format!("Like {}", name.to_string_lossy())
            }
            Location::Trash => "Trash".into(),
        };
        if self.aside {
            return;
        }
        let titles = self.tabs.iter().map(|t| title(t).into());
        self.window
            .set_tabs(list(titles.collect::<Vec<SharedString>>()));
        self.window.set_tab(self.tab as i32);
    }

    /// The chosen folder in a new tab, or this one again.
    fn new_tab(&mut self) {
        let chosen = self.chosen();
        let at = match chosen.as_slice() {
            [one] if one.entry.folder && one.item.is_none() => Location::Folder(one.path.clone()),
            _ => self.at.clone(),
        };
        self.open_tab(at);
    }

    fn open_tab(&mut self, at: Location) {
        let tab = Tab {
            at,
            back: Vec::new(),
            forward: Vec::new(),
            current: None,
        };
        self.tabs.insert(self.tab + 1, tab);
        self.show_tab(self.tab + 1);
    }

    fn show_tab(&mut self, n: usize) {
        if n >= self.tabs.len() || n == self.tab {
            return;
        }
        self.tabs[self.tab] = self.as_tab();
        self.come_to(n);
    }

    fn come_to(&mut self, n: usize) {
        let tab = self.tabs[n].clone();
        self.toward = Some(if n > self.tab { 1.0 } else { -1.0 });
        self.tab = n;
        (self.back, self.forward) = (tab.back, tab.forward);
        // Read again even if it is the same folder.
        self.turn = 0;
        self.wanted = tab.current;
        self.go(tab.at, false);
        self.window.invoke_take_keys();
    }

    /// The last one closes the window.
    fn close_tab(&mut self, n: usize) {
        if self.tabs.len() < 2 {
            self.window
                .window()
                .dispatch_event(WindowEvent::CloseRequested);
            return;
        }
        if n >= self.tabs.len() {
            return;
        }
        self.tabs.remove(n);
        if n == self.tab {
            self.come_to(n.min(self.tabs.len() - 1));
        } else {
            self.tab -= usize::from(n < self.tab);
            self.fill_tabs();
            self.save_session();
        }
    }

    fn search(&mut self, text: &str) {
        let words = text.trim();
        let Some(at) = self.at.folder().map(Path::to_owned) else {
            return;
        };
        if !words.is_empty() {
            self.go(Location::Found(at, words.to_owned()), true);
        }
    }

    // Scripts

    fn place(&self) -> Value {
        self.place_of(&self.at)
    }

    fn place_of(&self, at: &Location) -> Value {
        match at {
            Location::Folder(at) => json!({ "path": at }),
            Location::Found(at, words) => json!({ "path": at, "search": words }),
            Location::Like(path) => json!({ "like": path }),
            Location::Trash => json!({ "trash": true }),
        }
    }

    fn state(&self) -> Value {
        let names = |all: &[&Shown]| -> Vec<String> {
            all.iter()
                .map(|s| s.path.to_string_lossy().into_owned())
                .collect()
        };
        let question = self.asked.is_some().then(|| {
            let choices = self.window.get_ask_choices();
            let ids: Vec<String> = choices.iter().map(|c| c.id.to_string()).collect();
            json!({ "title": self.window.get_ask_title().as_str(),
                "text": self.window.get_ask_text().as_str(), "answers": ids })
        });
        let job = self
            .running
            .as_ref()
            .map(|(_, title)| json!({ "title": title, "done": self.window.get_part() }));
        let menu = self.window.get_menu_open().then(|| {
            let menu = self.window.get_menu();
            let entries = menu
                .iter()
                .map(|c| json!({ "entry": c.id.as_str(), "text": c.text.as_str() }));
            entries.collect::<Vec<_>>()
        });
        json!({ "menu": menu, "window": std::process::id(), "at": self.place(), "tab": self.tab,
            "tabs": self.tabs.len(), "reading": self.reading, "items": self.seen.len(),
            "selected": names(&self.chosen()), "status": self.window.get_status().as_str(),
            "job": job, "typing": self.writing(), "look": self.peeking(), "naming": self.naming(), "split": self.sides(), "question": question, "undo": self.done.len(), "redo": self.can_redo(), "rights": self.rights(), "palette": self.palette_state(), "sizes": self.sizes_state(), "filter": self.filter_state(), "git": self.git_state(), "shelf": self.shelf_state(), "sidebar": self.config.sidebar.items })
    }

    /// Answer a script.
    fn asked_for(&mut self, request: &Value) -> Value {
        match self.carry_out(request) {
            Ok(Value::Null) => json!({ "ok": true }),
            Ok(data) => json!({ "ok": true, "data": data }),
            Err(why) => json!({ "ok": false, "error": why }),
        }
    }

    fn carry_out(&mut self, request: &Value) -> Result<Value, String> {
        let text = |key: &str| {
            let text = request[key].as_str();
            text.ok_or_else(|| format!("{key} is missing, or is not text"))
        };
        let path = |text: &str| {
            let path = match text.strip_prefix('~') {
                Some(rest) => self.home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(text),
            };
            if path.is_absolute() {
                Ok(path)
            } else {
                Err(format!("{text} has to be a whole path"))
            }
        };
        let paths = |key: &str| -> Result<Vec<PathBuf>, String> {
            let all = request[key].as_array();
            let all = all.ok_or_else(|| format!("{key} must be a list of paths"))?;
            let all = all
                .iter()
                .map(|p| path(p.as_str().ok_or("a path must be text")?));
            all.collect()
        };
        match text("request")? {
            "state" => return Ok(self.state()),
            "list" => {
                let all = self.seen.iter().map(|i| &self.all[*i]).map(|s| {
                    json!({ "path": s.path, "folder": s.entry.folder, "size": s.entry.size,
                        "modified": thumbs::seconds(s.entry.modified) })
                });
                return Ok(all.collect());
            }
            "disks" => {
                let all = self
                    .disks
                    .iter()
                    .map(|d| json!({ "disk": d.id, "name": d.name, "at": d.at }));
                return Ok(all.collect());
            }
            kind @ ("mount" | "eject") => {
                let id = text("disk")?.to_owned();
                if !self.disks.iter().any(|d| d.id == id) {
                    return Err("there is no such disk".into());
                }
                if kind == "mount" {
                    self.mount(&id);
                } else {
                    self.eject(&id);
                }
            }
            // One of the entries of the menu that is open.
            "choose" => {
                let id = text("entry")?;
                let menu = self.window.get_menu();
                if !self.window.get_menu_open() || !menu.iter().any(|c| c.id == id) {
                    return Err("the menu has no such entry".into());
                }
                self.window.set_menu_open(false);
                self.run(id);
            }
            "do" => {
                let id = text("action")?;
                let act = ALL.iter().find(|a| show::act(**a).0 == id);
                let act = *act.ok_or_else(|| format!("there is no action called {id}"))?;
                if self.asked.is_some() {
                    return Err("there is a question to answer first".into());
                }
                self.act(act);
            }
            "go" => {
                let to = match text("path")? {
                    TRASH => Location::Trash,
                    text => Location::Folder(path(text)?),
                };
                if matches!(&to, Location::Folder(at) if !at.is_dir()) {
                    return Err("there is no such folder".into());
                }
                if request["tab"] == true {
                    self.open_tab(to);
                } else {
                    self.go(to, true);
                }
            }
            "search" => self.search(text("text")?),
            "related" => {
                let path = path(text("path")?)?;
                self.go(Location::Like(path), true);
            }
            "select" => {
                let wanted = paths("paths")?;
                let seen = self.seen.iter().map(|i| &self.all[*i].path);
                let known: BTreeSet<OsString> = seen
                    .filter(|p| wanted.contains(p))
                    .map(|p| p.clone().into())
                    .collect();
                if known.len() != wanted.len() {
                    return Err("not all of them are shown here".into());
                }
                self.selected = known;
                self.mark();
            }
            kind @ ("copy" | "move") => {
                let (from, into) = (paths("from")?, path(text("into")?)?);
                let kind = if kind == "copy" {
                    Kind::Copy
                } else {
                    Kind::Move
                };
                self.queue(Job::Transfer { kind, from, into });
            }
            "trash" => {
                let all = paths("paths")?;
                self.queue(Job::Trash(all));
            }
            "extract" => {
                let (all, into) = (paths("paths")?, path(text("into")?)?);
                self.queue(Job::Extract(all, into));
            }
            "compress" => {
                let (all, to) = (paths("paths")?, path(text("to")?)?);
                self.queue(Job::Compress(all, to));
            }
            "rename_all" => self.name_all(&paths("paths")?, request)?,
            "rename" => {
                let (from, name) = (path(text("path")?)?, text("name")?);
                let step = rename(&from, OsStr::new(name)).map_err(|e| work::reason(&e))?;
                let about = json!({ "paths": [from], "to": name });
                self.shelf_after("renamed", &about, std::slice::from_ref(&step));
                self.keep_done("renamed", &about, vec![step]);
                self.on_both(Self::read);
            }
            "new_folder" => {
                let at = path(text("path")?)?;
                let step = make_folder(&at).map_err(|e| work::reason(&e))?;
                self.keep_done("made", &json!({ "paths": [at] }), vec![step]);
                self.on_both(Self::read);
            }
            "new_file" => {
                let at = path(text("path")?)?;
                let step = make_file(&at).map_err(|e| work::reason(&e))?;
                self.keep_done("made", &json!({ "paths": [at] }), vec![step]);
                self.on_both(Self::read);
            }
            "allow" => {
                let mode = u32::from_str_radix(text("mode")?, 8).ok();
                let mode = mode.filter(|m| *m <= 0o777);
                let mode = mode.ok_or("mode has to be like 644")?;
                let all = paths("paths")?.into_iter().map(|p| (p, mode));
                self.queue(Job::Allow(all.collect()));
            }
            "pin" => self.pin(&paths("paths")?),
            "unpin" => self.unpin(&paths("paths")?),
            "filter" => self.filter_from(request)?,
            "shelve" => self.shelve(paths("paths")?),
            "unshelve" => self.unshelve_paths(&paths("paths")?),
            "shelf" => self.use_shelf(text("do")?)?,
            "history" => return Ok(self.history_list()),
            "undo" => {
                let id = request["id"].as_u64();
                self.undo_one(id.ok_or("id has to be a number from history")?);
            }
            "answer" => {
                let id = text("answer")?.to_owned();
                let choices = self.window.get_ask_choices();
                if self.asked.is_none() {
                    return Err("there is no question".into());
                }
                if !choices.iter().any(|c| c.id == id.as_str()) {
                    return Err(format!("{id:?} is not one of the answers"));
                }
                let name = self.window.get_ask_name();
                let written = request["text"].as_str().unwrap_or(&name).to_owned();
                self.answer(&id, &written, request["all"] == true);
            }
            other => return Err(format!("there is no request called {other}")),
        }
        Ok(Value::Null)
    }

    // Selecting

    fn chosen(&self) -> Vec<&Shown> {
        self.lit().into_iter().filter_map(|n| self.get(n)).collect()
    }

    fn chosen_paths(&self) -> Vec<PathBuf> {
        self.chosen().into_iter().map(|s| s.path.clone()).collect()
    }

    fn pick(&mut self, index: usize, add: bool, range: bool) {
        let one = self.pick.as_ref().is_some_and(|p| !p.many);
        let (add, range) = (add && !one, range && !one);
        let Some(path) = self.get(index).map(|s| s.path.clone().into_os_string()) else {
            return;
        };
        if !add {
            self.selected.clear();
        }
        if range {
            let (a, b) = (self.anchor.min(index), self.anchor.max(index));
            let paths = (a..=b).filter_map(|i| Some(self.get(i)?.path.clone().into_os_string()));
            let paths: Vec<_> = paths.collect();
            self.selected.extend(paths);
        } else {
            if !add || !self.selected.remove(&path) {
                self.selected.insert(path);
            }
            self.anchor = index;
        }
        self.current = Some(index);
        self.mark();
        self.save_session();
        let name = self.get(index).filter(|s| !s.entry.folder);
        let name = name.map(|s| s.entry.name.to_string_lossy().into_owned());
        if let (true, Some(name)) = (self.window.get_saving(), name) {
            self.window.set_save_name(name.into());
            self.tell();
        }
    }

    fn clear(&mut self) {
        self.selected.clear();
        self.mark();
    }

    fn step(&mut self, by: isize, range: bool) {
        let last = self.seen.len().saturating_sub(1);
        let to = match self.current {
            Some(now) => now.saturating_add_signed(by).min(last),
            // Without one, up starts at the bottom and down at the top.
            None if by == FAR || by < 0 && by != -FAR => last,
            None => 0,
        };
        if !self.seen.is_empty() {
            self.pick(to, false, range);
            self.face().invoke_reveal(to as i32);
        }
    }

    // Keys and the menu

    fn key(&mut self, text: &str, ctrl: bool, alt: bool, shift: bool) -> bool {
        if self.window.get_asking() {
            if text == char::from(Key::Escape).to_string() {
                self.answer("", "", false);
            }
            return true;
        }
        if self.window.get_palette_open() {
            self.palette_key(text);
            return true;
        }
        if self.window.get_sizes_open() {
            self.sizes_key(text);
            return true;
        }
        if self.window.get_past_open() {
            self.history_key(text);
            return true;
        }
        if self.window.get_naming_open() {
            if text == char::from(Key::Escape).to_string() {
                self.stop_naming();
            }
            return true;
        }
        let press = Press {
            text: text.to_lowercase(),
            ctrl,
            alt,
            shift,
        };
        // A name that is being typed can have a space in it.
        let naming = text == " " && !self.jump.0.is_empty() && self.jump.1.is_some_and(is_soon);
        let act = self.keys.iter().find(|(p, _)| *p == press);
        let act = act.filter(|(_, act)| *act != Do::OtherSide || self.other.is_some());
        if let Some((_, act)) = act.filter(|_| !naming) {
            let act = *act;
            self.jump.0.clear();
            self.window.set_menu_open(false);
            self.act(act);
            return true;
        }
        let is = |key: Key| text == char::from(key).to_string();
        let grid = self.face().get_grid();
        let looking = self.window.get_peek_open();
        let across = if grid {
            self.face().get_across() as isize
        } else {
            1
        };
        let page = self.face().get_page() as isize * across;
        if ctrl || alt {
            return false;
        }
        match () {
            () if is(Key::Escape) => {
                if self.window.get_menu_open() {
                    self.window.set_menu_open(false);
                } else if self.window.get_peek_open() {
                    self.stop_looking();
                } else if self.window.get_finding() {
                    self.stop_typing();
                } else if self.window.get_filter_open() {
                    self.turn_filter();
                } else if self.pick.is_some() && self.selected.is_empty() {
                    self.dismiss();
                } else {
                    self.clear();
                }
            }
            () if is(Key::DownArrow) => self.step(across, shift),
            () if is(Key::UpArrow) => self.step(-across, shift),
            () if is(Key::RightArrow) && (grid || looking) => self.step(1, shift),
            () if is(Key::LeftArrow) && (grid || looking) => self.step(-1, shift),
            () if is(Key::PageDown) => self.step(page, shift),
            () if is(Key::PageUp) => self.step(-page, shift),
            () if is(Key::Home) => self.step(-FAR, shift),
            () if is(Key::End) => self.step(FAR, shift),
            () if is(Key::Menu) => self.menu(-1, 240.0, 90.0),
            () => return self.jump_to(text),
        }
        true
    }

    /// Go to the first name that starts with what is being typed.
    fn jump_to(&mut self, text: &str) -> bool {
        let written = |c: char| !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(&c);
        if text.is_empty() || !text.chars().all(written) {
            return false;
        }
        if !self.jump.1.is_some_and(is_soon) {
            self.jump.0.clear();
        }
        self.jump.0.push_str(&text.to_lowercase());
        self.jump.1 = Some(std::time::Instant::now());
        let starts = |i: &usize| {
            let name = self.all[*i].entry.name.to_string_lossy();
            name.to_lowercase().starts_with(&self.jump.0)
        };
        if let Some(at) = self.seen.iter().position(starts) {
            self.pick(at, false, false);
            self.face().invoke_reveal(at as i32);
        }
        true
    }

    fn menu(&mut self, index: i32, x: f32, y: f32) {
        if let Ok(index) = usize::try_from(index) {
            let chosen = self
                .get(index)
                .is_some_and(|s| self.selected.contains(s.path.as_os_str()));
            if !chosen {
                self.pick(index, false, false);
            }
        }
        let chosen = self.chosen();
        let some = !chosen.is_empty();
        let mut entries = Vec::new();
        if self.at == Location::Trash {
            if some {
                entries.push(Choice {
                    icon: "undo".into(),
                    ..choice("restore", "Put back")
                });
                entries.push(Choice {
                    icon: "x".into(),
                    ..alarm("erase", "Delete for good")
                });
            } else if !self.all.is_empty() {
                entries.push(Choice {
                    icon: "x".into(),
                    ..alarm("empty_trash", "Empty the trash")
                });
            }
        } else {
            let fits = |act: &Do| match act {
                Do::Open | Do::Cut | Do::Copy | Do::Trash | Do::Erase => some,
                Do::Rename => some,
                Do::Look => chosen.len() == 1,
                Do::CopyAcross | Do::MoveAcross => some && self.other.is_some(),
                Do::OpenWith => some && chosen.iter().all(|s| !s.entry.folder),
                Do::Compress => some && matches!(self.at, Location::Folder(_)),
                Do::NewTab => chosen.len() == 1 && chosen[0].entry.folder,
                Do::Extract => some && chosen.iter().all(|s| archive::is_archive(&s.path)),
                Do::Duplicate => some && matches!(self.at, Location::Folder(_)),
                Do::NewFile => !some && matches!(self.at, Location::Folder(_)),
                Do::Redo => !some && self.can_redo() > 0,
                Do::EmptyTrash => false,
                Do::NewFolder | Do::Paste | Do::SelectAll | Do::Undo => !some,
                Do::Pin => !self.to_pin().is_empty(),
                Do::Filter => !some,
                Do::Shelve => some,
                Do::Related => {
                    chosen.len() == 1 && !chosen[0].entry.folder && talk::has_breadsearch()
                }
                Do::Sizes => !some || chosen.len() == 1 && chosen[0].entry.folder,
                Do::OnlyHere => !some && matches!(self.at, Location::Folder(_)),
                Do::Columns => !some && self.here().view == View::List,
                _ => true,
            };
            let usual = self
                .config
                .menu
                .entries
                .iter()
                .filter(|a| fits(a) && self.may(**a));
            entries.extend(usual.map(|act| {
                let (id, icon, mut text) = show::act(*act);
                if *act == Do::OnlyHere && self.own_name().is_some() {
                    text = "Look like other folders";
                }
                if *act == Do::Pin && self.all_pinned() {
                    text = "Remove from the sidebar";
                }
                Choice {
                    icon: icon.into(),
                    alarm: *act == Do::Erase,
                    ..choice(id, text)
                }
            }));
            for (n, own) in self.config.actions.iter().enumerate() {
                let is = |s: &&Shown| {
                    own.endings
                        .iter()
                        .any(|e| e.to_lowercase() == s.entry.ending())
                };
                if some && self.pick.is_none() && (own.endings.is_empty() || chosen.iter().all(is))
                {
                    entries.push(Choice {
                        icon: "bolt".into(),
                        ..choice(&format!("own:{n}"), &own.name)
                    });
                }
            }
        }
        entries.push(Choice {
            icon: "note".into(),
            ..choice("about", "About breadbin")
        });
        let most = self.config.menu.most.max(1);
        if entries.len() > most + 1 {
            let rest = entries.split_off(most);
            MORE.with(|more| *more.borrow_mut() = rest);
            entries.push(Choice {
                icon: "next".into(),
                ..choice("more", "More")
            });
        }
        self.window.set_menu(list(entries));
        self.window.set_menu_x(x);
        self.window.set_menu_y(y);
        self.window.set_menu_open(true);
    }

    // Doing things

    fn run(&mut self, id: &str) {
        let known = |act: &Do| show::act(*act).0 == id;
        if let Some(act) = ALL.iter().find(|a| known(a)) {
            return self.act(*act);
        }
        match id.split_once(':').unwrap_or((id, "")) {
            ("about", _) => self.window.set_about_open(true),
            ("more", _) => {
                let rest = MORE.with(|more| more.take());
                self.window.set_menu(list(rest));
                self.window.set_menu_open(true);
            }
            ("with", n) => {
                let (programs, files) = std::mem::take(&mut self.openers);
                if let Some(program) = n.parse().ok().and_then(|n: usize| programs.get(n)) {
                    let mut args = vec!["launch".into(), program.file.clone().into_os_string()];
                    args.extend(files.into_iter().map(PathBuf::into_os_string));
                    self.launch(OsStr::new("gio"), &args);
                }
            }
            ("usual", "") => self.offer_programs("usual"),
            ("usual", n) => {
                let program = n.parse().ok().and_then(|n: usize| self.openers.0.get(n));
                let first = self.openers.1.first();
                if let (Some(program), Some(first)) = (program, first) {
                    let kind = self.programs.get_or_init(Programs::new).kind(first);
                    let args = ["mime".into(), kind.into(), program.id.clone().into()];
                    self.launch(OsStr::new("gio"), &args);
                    self.run(&format!("with:{n}"));
                }
            }
            ("template", "") => self.name_file(None),
            ("template", n) => {
                let chosen = n.parse().ok().and_then(|n: usize| self.templates.get(n));
                if let Some(template) = chosen.cloned() {
                    self.name_file(Some(template));
                }
            }
            ("goto", path) => self.go_to_place(path),
            ("filter_kind", "") => self.offer_filter("kind"),
            ("filter_size", "") => self.offer_filter("size"),
            ("filter_age", "") => self.offer_filter("age"),
            ("filter_kind", n) => self.choose_filter("kind", n),
            ("filter_size", n) => self.choose_filter("size", n),
            ("filter_age", n) => self.choose_filter("age", n),
            ("filter_keep", _) => self.ask_filter_name(),
            ("shelf", what) => {
                if let Err(why) = self.use_shelf(what) {
                    self.fail(&why);
                }
            }
            ("shelf_off", n) => self.unshelve(n.parse().unwrap_or(usize::MAX)),
            ("place_tab", path) => self.open_tab(Location::Folder(path.into())),
            ("place_off", item) => self.drop_item(item),
            ("columns", id) => self.choose_columns(Some(id)),
            ("eject", id) => self.eject(id),
            ("restore", _) => {
                let items = self.chosen().into_iter().filter_map(|s| s.item.clone());
                self.queue(Job::Restore(items.collect()));
            }
            ("drop", what) => {
                let kind = match what {
                    "move" => Kind::Move,
                    "copy" => Kind::Copy,
                    _ => return self.dropped = None,
                };
                if let Some((from, into)) = self.dropped.take() {
                    self.queue(Job::Transfer { kind, from, into });
                }
            }
            ("own", n) => self.run_own(n.parse().unwrap_or(usize::MAX)),
            ("dismiss", _) => self.dismiss(),
            ("extra", n) => self.choose_extra(n),
            ("stop", _) => {
                if let Some((running, _)) = &self.running {
                    running.cancel();
                }
            }
            _ => {}
        }
    }

    fn may(&self, act: Do) -> bool {
        self.pick.is_none() || PICKING.contains(&act)
    }

    fn act(&mut self, act: Do) {
        if !self.may(act) {
            return;
        }
        match act {
            Do::Back => {
                if let Some(to) = self.back.pop() {
                    self.forward.push(self.at.clone());
                    self.toward = Some(-1.0);
                    self.go(to, false);
                }
            }
            Do::Forward => {
                if let Some(to) = self.forward.pop() {
                    self.back.push(self.at.clone());
                    self.toward = Some(1.0);
                    self.go(to, false);
                }
            }
            Do::Up => {
                if let Location::Found(..) | Location::Like(_) = &self.at {
                    if let Location::Like(path) = &self.at {
                        self.wanted = path.file_name().map(Into::into);
                    }
                    let at = self.at.folder().map(Path::to_owned);
                    let wanted = self.wanted.take();
                    if let Some(at) = at {
                        self.go(Location::Folder(at), true);
                        self.wanted = wanted;
                    }
                } else if let Location::Folder(at) = &self.at
                    && let Some(up) = at.parent()
                {
                    self.wanted = at.file_name().map(Into::into);
                    self.go(Location::Folder(up.to_owned()), true);
                }
            }
            Do::Refresh => self.on_both(Self::read),
            Do::Split => self.split(),
            Do::OtherSide => self.use_side(!self.window.get_on_right()),
            Do::CopyAcross => self.send_across(Kind::Copy),
            Do::MoveAcross => self.send_across(Kind::Move),
            Do::Look => self.look(),
            Do::Open => {
                self.stop_looking();
                self.open();
            }
            Do::NewFolder => {
                if let Location::Folder(at) = self.at.clone() {
                    let choices = vec![primary("ok", "Make it"), choice("", "Cancel")];
                    let name = Some(("New folder".into(), 10));
                    self.ask(Asked::NewFolder(at), "New folder", "", name, false, choices);
                }
            }
            Do::Cut | Do::Copy => self.take(act == Do::Cut),
            Do::Paste => self.paste(),
            Do::Rename if self.at != Location::Trash && self.selected.len() > 1 => {
                self.start_naming();
            }
            Do::Rename => {
                let chosen = self.chosen_paths();
                let (Some(path), true) = (chosen.first(), self.at != Location::Trash) else {
                    return;
                };
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let stem = path.file_stem().filter(|_| !path.is_dir());
                let stem = stem.map_or(name.len(), |s| s.to_string_lossy().len());
                let choices = vec![primary("ok", "Rename"), choice("", "Cancel")];
                let name = Some((name.into_owned(), stem as i32));
                self.ask(
                    Asked::Rename(path.clone()),
                    "Rename",
                    "",
                    name,
                    false,
                    choices,
                );
            }
            Do::Trash if self.at == Location::Trash => self.act(Do::Erase),
            Do::Trash => self.queue(Job::Trash(self.chosen_paths())),
            Do::Erase => {
                let chosen = self.chosen();
                let what = match chosen.as_slice() {
                    [] => return,
                    [one] => format!("\u{201c}{}\u{201d}", one.entry.name.to_string_lossy()),
                    many => format!("{} things", many.len()),
                };
                let job = if self.at == Location::Trash {
                    let items = chosen.iter().filter_map(|s| s.item.clone());
                    Job::EraseItems(items.collect())
                } else {
                    Job::Erase(self.chosen_paths())
                };
                let choices = vec![choice("", "Keep"), alarm("ok", "Delete for good")];
                self.ask(
                    Asked::Erase(job),
                    &format!("Delete {what} for good?"),
                    "This cannot be undone.",
                    None,
                    false,
                    choices,
                );
            }
            Do::OpenWith => self.open_with(),
            Do::Extract => {
                if let Location::Folder(at) = self.at.clone() {
                    let mut all = self.chosen_paths();
                    all.retain(|p| archive::is_archive(p));
                    self.queue(Job::Extract(all, at));
                }
            }
            Do::Compress => {
                let (chosen, Location::Folder(at)) = (self.chosen_paths(), self.at.clone()) else {
                    return;
                };
                let stem = match chosen.as_slice() {
                    [] => return,
                    [one] => one.file_name(),
                    _ => at.file_name(),
                };
                let stem = stem.unwrap_or(OsStr::new("Archive")).to_string_lossy();
                let name = Some((format!("{stem}.zip"), stem.len() as i32));
                let choices = vec![primary("ok", "Compress"), choice("", "Cancel")];
                let text = "The ending says which kind: .zip, .7z, .tar.zst or .tar.gz.";
                self.ask(
                    Asked::Compress(chosen, at),
                    "Compress",
                    text,
                    name,
                    false,
                    choices,
                );
            }
            Do::Properties => self.properties(),
            Do::Columns => self.choose_columns(None),
            Do::OnlyHere => self.only_here(),
            Do::Pin => self.turn_pin(),
            Do::Palette => self.show_palette(),
            Do::Sizes => self.show_sizes(),
            Do::Filter => self.turn_filter(),
            Do::Related => {
                if let [one] = self.chosen_paths().as_slice() {
                    self.go(Location::Like(one.clone()), true);
                }
            }
            Do::Shelve if self.at != Location::Trash => self.shelve(self.chosen_paths()),
            Do::NewTab => self.new_tab(),
            Do::CloseTab => self.close_tab(self.tab),
            Do::NextTab => self.show_tab((self.tab + 1) % self.tabs.len()),
            Do::Undo => {
                self.undo_last();
            }
            Do::Redo => self.redo(),
            Do::History => self.show_history(),
            Do::NewFile => self.new_file(),
            Do::Duplicate => {
                if let Location::Folder(into) = self.at.clone() {
                    let (kind, from) = (Kind::Copy, self.chosen_paths());
                    self.queue(Job::Transfer { kind, from, into });
                }
            }
            Do::EmptyTrash => self.empty_trash(),
            Do::SelectAll if self.pick.as_ref().is_some_and(|p| !p.many) => {}
            Do::SelectAll => {
                let all = self.seen.iter().map(|i| self.all[*i].path.clone().into());
                self.selected = all.collect();
                self.mark();
            }
            Do::Search => {
                self.window.set_finding(true);
                self.window.invoke_take_search();
            }
            Do::Path if self.at != Location::Trash => self.start_writing(),
            Do::View => {
                let grid = self.here().view == View::Grid;
                self.keep(&["view"], if grid { "list" } else { "grid" });
            }
            Do::Hidden => {
                let hidden = self.here().hidden;
                self.keep(&["hidden"], !hidden);
            }
            Do::Terminal => {
                let program = env::var_os("TERMINAL").unwrap_or_else(|| "kitty".into());
                self.launch(&program, &[]);
            }
            Do::CopyPath => {
                let mut paths = self.chosen_paths();
                if let (true, Location::Folder(at)) = (paths.is_empty(), &self.at) {
                    paths.push(at.clone());
                }
                let lines: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
                if let Err(e) = put_on_clipboard("text/plain;charset=utf-8", &lines.join("\n")) {
                    self.fail(&format!("wl-copy: {}", work::reason(&e)));
                }
            }
            _ => {}
        }
    }

    fn fail(&mut self, why: &str) {
        self.problem = why.to_owned();
        self.tell();
    }

    fn launch(&mut self, program: &OsStr, args: &[OsString]) {
        let folder = self.at.folder().unwrap_or(&self.home).to_owned();
        if let Err(error) = launch(program, args, &folder) {
            let name = program.to_string_lossy();
            self.fail(&format!("{name}: {}", work::reason(&error)));
        }
    }

    fn open(&mut self) {
        if self.at == Location::Trash {
            return;
        }
        let chosen = self.chosen();
        if let [one] = chosen.as_slice()
            && one.entry.folder
        {
            let to = Location::Folder(one.path.clone());
            return self.go(to, true);
        }
        if self.pick.is_some() {
            return self.accept();
        }
        let files = chosen.iter().filter(|s| !s.entry.folder);
        let files: Vec<OsString> = files.map(|s| s.path.clone().into()).collect();
        for file in files {
            self.launch(OsStr::new("xdg-open"), &[file]);
        }
    }

    fn open_with(&mut self) {
        let files = self.chosen_paths();
        let Some(first) = files.first() else {
            return;
        };
        let programs = self.programs.get_or_init(Programs::new);
        let all = programs.openers(&programs.kind(first));
        if all.is_empty() {
            return self.fail("No program here is known to open that");
        }
        self.openers = (all, files);
        self.offer_programs("with");
    }

    /// Those that open what was chosen, once or from now on.
    fn offer_programs(&mut self, what: &str) {
        let all = self.openers.0.iter().take(12).enumerate();
        let mut entries: Vec<_> = all
            .map(|(n, p)| Choice {
                icon: if what == "with" { "bolt" } else { "mark" }.into(),
                ..choice(&format!("{what}:{n}"), &p.name)
            })
            .collect();
        if what == "with" && entries.len() > 1 {
            entries.push(Choice {
                icon: "next".into(),
                ..choice("usual:", "Always open with")
            });
        }
        self.window.set_menu(list(entries));
        self.window.set_menu_open(true);
    }

    /// Show or hide a column, and offer them all.
    fn choose_columns(&mut self, id: Option<&str>) {
        const COLUMNS: [Col; 6] = [
            Col::Size,
            Col::Kind,
            Col::Modified,
            Col::Created,
            Col::Owner,
            Col::Permissions,
        ];
        let mut now = self.here().columns;
        if let Some(column) = COLUMNS.iter().find(|c| Some(show::id(**c)) == id) {
            if now.contains(column) {
                now.retain(|c| c != column);
            } else {
                now.push(*column);
            }
            let ids: config::Array = now.iter().map(|c| show::id(*c)).collect();
            self.keep(&["columns"], ids);
        }
        let entries = COLUMNS.iter().map(|c| Choice {
            icon: if now.contains(c) { "check" } else { "" }.into(),
            ..choice(&format!("columns:{}", show::id(*c)), show::title(*c))
        });
        self.window.set_menu(list(entries.collect()));
        self.window.set_menu_open(true);
    }

    /// The name that the settings of the shown folder have in the config file.
    fn own_name(&self) -> Option<&String> {
        let Location::Folder(at) = &self.at else {
            return None;
        };
        let is = |name: &str| match name.strip_prefix('~') {
            Some(rest) => self.home.join(rest.trim_start_matches('/')) == *at,
            None => Path::new(name) == at,
        };
        self.config.folders.keys().find(|name| is(name))
    }

    /// Give this folder settings of its own, as they are now, or take them away.
    fn only_here(&mut self) {
        let Location::Folder(at) = &self.at else {
            return;
        };
        let text = config_path().and_then(|p| fs::read_to_string(p).ok());
        let text = text.unwrap_or_default();
        let new = if let Some(name) = self.own_name() {
            config::forget(&text, name)
        } else {
            let name = match at.strip_prefix(&self.home) {
                Ok(rest) if rest.as_os_str().is_empty() => Some("~".to_owned()),
                Ok(rest) => rest.to_str().map(|r| format!("~/{r}")),
                Err(_) => at.to_str().map(Into::into),
            };
            let Some(name) = name else {
                return self.fail("The config file cannot hold the name of this folder");
            };
            let here = self.here();
            let ids: config::Array = here.columns.iter().map(|c| show::id(*c)).collect();
            let mut sort = config::InlineTable::new();
            sort.insert("by", show::id(here.sort.by).into());
            sort.insert("descending", here.sort.descending.into());
            sort.insert("folders_first", here.sort.folders_first.into());
            let view = if here.view == View::Grid {
                "grid"
            } else {
                "list"
            };
            let own = |text: &str, key: &str, value: config::Value| {
                config::change(text, &["folder", &name, key], value)
            };
            own(&text, "view", view.into())
                .and_then(|t| own(&t, "columns", ids.into()))
                .and_then(|t| own(&t, "sort", sort.into()))
                .and_then(|t| own(&t, "hidden", here.hidden.into()))
        };
        self.save_config(new);
    }

    /// Disks that udisks knows.
    fn mount(&mut self, id: &str) {
        let id = id.to_owned();
        self.problem.clear();
        self.said.clear();
        thread::spawn(move || {
            let done = disks::mount(&id);
            later(move |app| match done {
                Ok(at) => app.go(Location::Folder(at), true),
                Err(why) => app.fail(&why),
            });
        });
    }

    fn eject(&mut self, id: &str) {
        let Some(disk) = self.disks.iter().find(|d| d.id == id).cloned() else {
            return;
        };
        if self.running.is_some() {
            return self.fail("Files are still being worked on");
        }
        // Nothing here may keep it busy.
        self.on_both(|app| {
            if app.at.folder().is_some_and(|at| disks::is_in(&disk, at)) {
                app.go(Location::Folder(app.home.clone()), true);
            }
        });
        let all = self.disks.clone();
        thread::spawn(move || {
            let done = disks::eject(&disk, &all);
            later(move |app| match done {
                Ok(()) => {
                    talk::tell("ejected", json!({ "name": disk.name }));
                    app.said = format!("{} can be taken out now", disk.name);
                    app.tell();
                }
                Err(why) => app.fail(&why),
            });
        });
    }

    /// With a finger: open, or add to what was chosen by touching for longer.
    fn tap(&mut self, index: usize) {
        self.window.set_menu_open(false);
        self.window.invoke_take_keys();
        self.touching &= !self.selected.is_empty();
        if self.touching {
            return self.pick(index, true, false);
        }
        self.pick(index, false, false);
        self.open();
    }

    fn properties(&mut self) {
        let mut paths = self.chosen_paths();
        if let (true, Location::Folder(at)) = (paths.is_empty(), &self.at) {
            paths.push(at.clone());
        }
        // Not in the trash, or while choosing for another program.
        let may = self.at != Location::Trash && self.pick.is_none();
        let path = match paths.as_slice() {
            [] => return,
            [path] => path,
            _ => return self.properties_of_many(may),
        };
        let path = path.clone();
        let name = path.file_name().unwrap_or(path.as_os_str()).to_owned();
        let entry = match Entry::read(&path, name.clone()) {
            Ok(entry) => entry,
            Err(error) => return self.fail(&work::reason(&error)),
        };
        let mut lines = vec![format!("In: {}", path.parent().unwrap_or(&path).display())];
        if let Ok(to) = fs::read_link(&path) {
            lines.push(format!("Link to: {}", to.display()));
        }
        lines.push(format!(
            "Kind: {}",
            self.programs.get_or_init(Programs::new).kind(&path)
        ));
        for column in [
            Col::Size,
            Col::Modified,
            Col::Created,
            Col::Owner,
            Col::Permissions,
        ] {
            let shown = Shown {
                entry: entry.clone(),
                path: path.clone(),
                item: None,
            };
            let cell = self.cell(&shown, column);
            if !cell.is_empty() {
                lines.push(format!("{}: {cell}", show::title(column)));
            }
        }
        let title = name.to_string_lossy().into_owned();
        let choices = vec![primary("stay", "Close")];
        self.ask(
            Asked::Close,
            &title,
            &lines.join("\n"),
            None,
            false,
            choices,
        );
        if may {
            self.offer_rights(Rights::of([(&path, &entry)]));
        }
        if entry.folder {
            // Counted meanwhile, which can take a while.
            thread::spawn(move || {
                let (files, bytes) = folder::measure(&path);
                later(move |app| {
                    let same = app.window.get_ask_title() == title;
                    if same && matches!(app.asked, Some(Asked::Close | Asked::Rights)) {
                        let inside = format!("Inside: {files} files, {}", show::size(bytes));
                        let text = format!("{}\n{inside}", app.window.get_ask_text());
                        app.window.set_ask_text(text.into());
                    }
                });
            });
        }
    }

    fn properties_of_many(&mut self, may: bool) {
        let chosen = self.chosen();
        let folders = chosen.iter().filter(|s| s.entry.folder).count();
        let bytes = chosen.iter().map(|s| s.entry.size).sum();
        let title = format!("{} things", chosen.len());
        let text = match (folders, chosen.len() - folders) {
            (0, _) => format!("Size: {}", show::size(bytes)),
            (n, 0) => format!("Folders: {n}"),
            (n, files) => format!("Folders: {n}\nFiles: {files}, {}", show::size(bytes)),
        };
        let rights = Rights::of(chosen.iter().map(|s| (&s.path, &s.entry)));
        let choices = vec![primary("stay", "Close")];
        self.ask(Asked::Close, &title, &text, None, false, choices);
        if may {
            self.offer_rights(rights);
        }
    }

    /// Empty, or like one of the templates if there are any.
    fn new_file(&mut self) {
        let folder = self.templates_folder();
        let read = folder.and_then(|f| Some((folder::read(&f).ok()?, f)));
        let (mut all, at) = read.unwrap_or_default();
        all.retain(|e| !e.folder && !e.hidden && !e.broken);
        folder::sort(&mut all, &config::Sort::default());
        // A menu has only so much room.
        all.truncate(20);
        if all.is_empty() || !matches!(self.at, Location::Folder(_)) {
            return self.name_file(None);
        }
        let mut entries = vec![Choice {
            icon: "note".into(),
            ..choice("template:", "Empty file")
        }];
        entries.extend(all.iter().enumerate().map(|(n, e)| Choice {
            icon: show::icon(e).into(),
            ..choice(&format!("template:{n}"), &e.name.to_string_lossy())
        }));
        self.templates = all.into_iter().map(|e| at.join(e.name)).collect();
        self.window.set_menu(list(entries));
        self.window.set_menu_open(true);
    }

    fn templates_folder(&self) -> Option<PathBuf> {
        let base = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let base = base.unwrap_or_else(|| self.home.join(".config"));
        let dirs = fs::read_to_string(base.join("user-dirs.dirs")).unwrap_or_default();
        let line = dirs
            .lines()
            .find_map(|l| l.strip_prefix("XDG_TEMPLATES_DIR="));
        let path = match line.map(|l| l.trim_matches('"')) {
            Some(path) => match path.strip_prefix("$HOME") {
                Some(rest) => self.home.join(rest.trim_start_matches('/')),
                None => path.into(),
            },
            None => self.home.join("Templates"),
        };
        // Set to the home folder, it means that there is none.
        Some(path).filter(|p| p.components().ne(self.home.components()))
    }

    fn name_file(&mut self, template: Option<PathBuf>) {
        let Location::Folder(at) = self.at.clone() else {
            return;
        };
        let name = template.as_deref().and_then(Path::file_name);
        let name = name.map_or("New file".into(), |n| n.to_string_lossy().into_owned());
        let stem = Path::new(&name).file_stem().map_or(0, OsStr::len) as i32;
        let choices = vec![primary("ok", "Make it"), choice("", "Cancel")];
        let about = Asked::NewFile(at, template);
        self.ask(about, "New file", "", Some((name, stem)), false, choices);
    }

    /// Ask first, about exactly what is in it now.
    fn empty_trash(&mut self) {
        let Some(trash) = self.trash.clone().filter(|_| self.pick.is_none()) else {
            return;
        };
        thread::spawn(move || {
            let items = trash.list();
            later(move |app| {
                if items.is_empty() {
                    return app.fail("The trash is empty");
                }
                let what = match items.len() {
                    1 => "1 thing in the trash".to_owned(),
                    n => format!("all {n} things in the trash"),
                };
                app.ask(
                    Asked::Erase(Job::EraseItems(items)),
                    &format!("Delete {what} for good?"),
                    "This cannot be undone.",
                    None,
                    false,
                    vec![choice("", "Keep"), alarm("ok", "Delete for good")],
                );
            });
        });
    }

    fn run_own(&mut self, n: usize) {
        let Some(own) = self.config.actions.get(n).cloned() else {
            return;
        };
        let chosen = self.chosen_paths();
        if let Some(tell) = &own.tell {
            return talk::tell(&format!("action.{tell}"), json!({ "paths": chosen }));
        }
        let mut args = Vec::new();
        for word in &own.run[1..] {
            if word == "{}" {
                args.extend(chosen.iter().map(|p| p.clone().into_os_string()));
            } else {
                args.push(word.into());
            }
        }
        self.launch(OsStr::new(&own.run[0]), &args);
    }

    fn take(&mut self, cut: bool) {
        let chosen = self.chosen_paths();
        if chosen.is_empty() || self.at == Location::Trash {
            return;
        }
        let uris: String = chosen.iter().map(|p| names::to_uri(p) + "\r\n").collect();
        if let Err(e) = put_on_clipboard("text/uri-list", &uris) {
            return self.fail(&format!("wl-copy: {}", work::reason(&e)));
        }
        self.fade_cut(if cut { chosen } else { Vec::new() });
    }

    /// Only those rows are touched, or they would be made anew and not fade.
    fn fade_cut(&mut self, cut: Vec<PathBuf>) {
        let old = std::mem::replace(&mut self.cut, cut);
        self.on_both(|app| app.fade(&old));
    }

    fn fade(&mut self, old: &[PathBuf]) {
        for (n, i) in self.seen.iter().enumerate() {
            let shown = &self.all[*i];
            if !old.contains(&shown.path) && !self.cut.contains(&shown.path) {
                continue;
            }
            if let Some(mut row) = self.rows.row_data(n) {
                row.faint = shown.entry.hidden || self.cut.contains(&shown.path);
                self.rows.set_row_data(n, row);
            }
        }
    }

    fn paste(&mut self) {
        let Location::Folder(into) = self.at.clone() else {
            return;
        };
        thread::spawn(move || {
            let from = files_on_clipboard();
            later(move |app| {
                if from.is_empty() {
                    return app.fail("There are no files to paste");
                }
                // Only what was cut here, and is still what is there.
                let kind = if from == app.cut {
                    app.cut.clear();
                    Kind::Move
                } else {
                    Kind::Copy
                };
                app.queue(Job::Transfer { kind, from, into });
            });
        });
    }

    fn sort_by(&mut self, id: &str) {
        let now = self.here().sort;
        if show::id(now.by) == id {
            self.keep(&["sort", "descending"], !now.descending);
        } else {
            self.keep(&["sort", "by"], id.to_owned());
        }
        self.on_both(Self::read);
    }

    /// Another width while dragging, or below 0 once it is let go.
    fn widen(&mut self, id: &str, width: f32) {
        let columns = self.face().get_columns();
        let at = columns.iter().position(|c| c.id == id);
        let Some((at, mut column)) = at.and_then(|at| Some((at, columns.row_data(at)?))) else {
            return;
        };
        if width < 0.0 {
            let width = column.width.round() as i64;
            return self.keep(&["widths", id], width);
        }
        let width = width.clamp(50.0, 600.0);
        self.face()
            .set_fixed(self.face().get_fixed() + width - column.width);
        column.width = width;
        columns.set_row_data(at, column);
    }

    fn stop_typing(&mut self) {
        self.window.set_writing(false);
        self.window.set_finding(false);
        self.window.set_found("".into());
        self.window.invoke_take_keys();
        self.find.clear();
        self.fill();
    }

    // For another program

    /// What the buttons below the list say.
    fn fill_pick(&mut self, first: bool) {
        let Some(pick) = &self.pick else {
            return;
        };
        let w = &self.window;
        if first {
            w.set_picking(true);
            w.set_accept_text(pick.accept.as_str().into());
            w.set_saving(pick.kind == pick::Kind::Save);
            let stem = Path::new(&pick.name).file_stem().map_or(0, OsStr::len);
            w.set_save_stem(stem as i32);
            w.set_save_name(pick.name.as_str().into());
        }
        let mut all = Vec::new();
        if let Some(filter) = pick.filter.and_then(|n| pick.filters.get(n)) {
            all.push(Choice {
                icon: "tray".into(),
                ..choice("extra:filter", &filter.name)
            });
        }
        for (n, extra) in pick.extras.iter().enumerate() {
            let (icon, text) = if extra.options.is_empty() {
                let icon = if extra.chosen == "true" {
                    "check"
                } else {
                    "box"
                };
                (icon, extra.label.clone())
            } else {
                let chosen = extra.options.iter().find(|(id, _)| *id == extra.chosen);
                let chosen = chosen.map_or("", |(_, label)| label);
                ("panel", format!("{}: {chosen}", extra.label))
            };
            all.push(Choice {
                icon: icon.into(),
                ..choice(&format!("extra:{n}"), &text)
            });
        }
        w.set_extras(list(all));
        self.tell();
    }

    /// `filter`, `filter.2`, `0` or `0.1`: show what there is, or take one.
    fn choose_extra(&mut self, what: &str) {
        let (which, option) = what
            .split_once('.')
            .map_or((what, None), |(a, b)| (a, b.parse::<usize>().ok()));
        let Some(pick) = &mut self.pick else {
            return;
        };
        let options: Vec<String> = if which == "filter" {
            if let Some(n) = option {
                pick.filter = Some(n);
            }
            pick.filters.iter().map(|f| f.name.clone()).collect()
        } else {
            let extra = which
                .parse()
                .ok()
                .and_then(|n: usize| pick.extras.get_mut(n));
            let Some(extra) = extra else {
                return;
            };
            if extra.options.is_empty() {
                let on = extra.chosen == "true";
                extra.chosen = (!on).to_string();
                return self.fill_pick(false);
            }
            if let Some((id, _)) = option.and_then(|n| extra.options.get(n)) {
                extra.chosen.clone_from(id);
            }
            extra
                .options
                .iter()
                .map(|(_, label)| label.clone())
                .collect()
        };
        if option.is_some() {
            self.fill_pick(false);
            return self.fill();
        }
        let entries = options
            .iter()
            .enumerate()
            .map(|(n, text)| choice(&format!("extra:{which}.{n}"), text));
        self.window.set_menu(list(entries.collect()));
        self.window.set_menu_open(true);
    }

    fn is_ready(&self) -> bool {
        let Some(pick) = &self.pick else {
            return false;
        };
        match pick.kind {
            pick::Kind::Save => !self.window.get_save_name().is_empty(),
            pick::Kind::Open => !self.selected.is_empty(),
            pick::Kind::Folder | pick::Kind::SaveAll => true,
        }
    }

    fn accept(&mut self) {
        let Some(pick) = &self.pick else {
            return;
        };
        let (kind, names) = (pick.kind, pick.names.clone());
        let chosen: Vec<_> = self
            .chosen()
            .iter()
            .map(|s| (s.path.clone(), s.entry.folder))
            .collect();
        let Some(here) = self.at.folder().map(Path::to_owned) else {
            return;
        };
        match kind {
            pick::Kind::Open => match chosen.as_slice() {
                [] => {}
                [(folder, true)] => self.go(Location::Folder(folder.clone()), true),
                all => {
                    let files = all.iter().filter(|(_, folder)| !folder);
                    let files: Vec<_> = files.map(|(p, _)| p.clone()).collect();
                    self.chosen_for(&files);
                }
            },
            pick::Kind::Folder if chosen.is_empty() => self.chosen_for(&[here]),
            pick::Kind::Folder => {
                let all: Vec<_> = chosen.into_iter().map(|(p, _)| p).collect();
                self.chosen_for(&all);
            }
            pick::Kind::SaveAll => {
                let into = chosen.first().map_or(here, |(p, _)| p.clone());
                if !self.can_write(&into) {
                    return;
                }
                let mut all: Vec<PathBuf> = Vec::new();
                for name in names {
                    let mut to = into.join(name);
                    if to.symlink_metadata().is_ok() || all.contains(&to) {
                        to = match names::free_beside(&to, false, &all) {
                            Ok(free) => free,
                            Err(error) => return self.fail(&work::reason(&error)),
                        };
                    }
                    all.push(to);
                }
                self.chosen_for(&all);
            }
            pick::Kind::Save => self.save_as(&here),
        }
    }

    fn can_write(&mut self, folder: &Path) -> bool {
        let can = rustix::fs::access(folder, rustix::fs::Access::WRITE_OK);
        if let Err(error) = can {
            self.fail(&work::reason(&error.into()));
        }
        can.is_ok()
    }

    fn save_as(&mut self, here: &Path) {
        let written = self.window.get_save_name();
        // A path is fine too, and a folder is gone to.
        let to = match written.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => here.join(written.as_str()),
        };
        if written.is_empty() {
            return;
        }
        if to.is_dir() {
            self.window.set_save_name("".into());
            return self.go(Location::Folder(to), true);
        }
        let name = to.file_name().unwrap_or_default().to_owned();
        if let Err(error) = names::check(&name) {
            return self.fail(&work::reason(&error));
        }
        let folder = to.parent().unwrap_or(here).to_owned();
        if !folder.is_dir() {
            return self.fail("There is no such folder");
        }
        if to.symlink_metadata().is_ok() {
            let title = format!(
                "\u{201c}{}\u{201d} is already there",
                name.to_string_lossy()
            );
            let text = "Saving will write over it. The program does that itself, so it does not go to the trash.";
            let choices = vec![primary("", "Keep it"), alarm("ok", "Write over it")];
            return self.ask(Asked::Over(to), &title, text, None, false, choices);
        }
        if self.can_write(&folder) {
            self.chosen_for(&[to]);
        }
    }

    /// Say what was chosen, and close.
    fn chosen_for(&mut self, paths: &[PathBuf]) {
        let (Some(pick), Some(first)) = (&self.pick, paths.first()) else {
            return;
        };
        let folder = match pick.kind {
            pick::Kind::Folder => first,
            _ => first.parent().unwrap_or(first),
        };
        let _ = pick::remember(folder);
        let answer = pick.answer(paths.iter().map(|p| names::to_uri(p)).collect());
        if let Ok(text) = serde_json::to_string(&answer) {
            println!("{text}");
        }
        self.dismiss();
    }

    fn dismiss(&self) {
        let _ = slint::quit_event_loop();
    }

    // Dragging

    fn drag(&mut self, index: i32) {
        if self.pick.is_some() {
            return;
        }
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        let chosen = |s: &Shown| self.selected.contains(s.path.as_os_str());
        if !self.get(index).is_some_and(chosen) {
            self.pick(index, false, false);
        }
        let paths = self.chosen_paths();
        let accent = self.window.global::<Theme>().get_accent();
        let colour = [accent.red(), accent.green(), accent.blue()];
        let uris: String = paths.iter().map(|p| names::to_uri(p) + "\r\n").collect();
        let started = |d: &Drags| d.start(uris, paths.len() > 1, colour);
        if self.at != Location::Trash && self.drags.as_ref().is_some_and(started) {
            self.dragged = paths;
        }
        // The mouse belongs to the drag now, so the release is not seen here.
        let window = self.window.clone_strong();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            window
                .window()
                .dispatch_event(WindowEvent::PointerReleased {
                    position: LogicalPosition::new(-9.0, -9.0),
                    button: PointerEventButton::Left,
                });
            window.window().dispatch_event(WindowEvent::PointerExited);
        });
    }

    fn moved(&mut self, moved: Moved) {
        // Slint finds what is under the mouse, once it is told where that is.
        let window = self.window.clone_strong();
        let point = |event| {
            slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                window.window().dispatch_event(event);
            });
        };
        match moved {
            Moved::Over(x, y) => {
                self.mouse = (x, y);
                self.window
                    .set_pin_at(self.gap_under_mouse().map_or(-1, |n| n as i32));
                self.window.set_shelf_over(self.over_shelf());
                point(WindowEvent::PointerMoved {
                    position: LogicalPosition::new(x, y),
                });
            }
            Moved::Left => {
                self.window.set_shelf_over(false);
                self.window.set_pin_at(-1);
                point(WindowEvent::PointerExited);
            }
            Moved::Ended => {
                self.window.set_shelf_over(false);
                self.window.set_pin_at(-1);
                self.dragged.clear();
            }
            Moved::Dropped(uris) => {
                let from: Vec<_> = uris.lines().filter_map(names::from_uri).collect();
                self.window.set_pin_at(-1);
                self.window.set_shelf_over(false);
                if self.over_shelf() {
                    self.dragged.clear();
                    point(WindowEvent::PointerExited);
                    return self.shelve(from);
                }
                if let Some(gap) = self.gap_under_mouse().filter(|_| from == self.dragged) {
                    self.dragged.clear();
                    point(WindowEvent::PointerExited);
                    return self.pin_at(&from, gap);
                }
                // Between files nothing says which side it is, but the place does.
                let right = self.other.is_some() && self.mouse.0 >= self.window.get_b_from();
                if self.over.2 != right {
                    self.over.0 = None;
                }
                let mut into = self.at.clone();
                self.on_side(right, |app| into = app.under_mouse());
                point(WindowEvent::PointerExited);
                self.dropped_on(from, into);
            }
        }
    }

    /// The folder that something is let go of over.
    fn under_mouse(&self) -> Location {
        match &self.over {
            (_, path, _) if path == TRASH => Location::Trash,
            (_, path, _) if !path.is_empty() => Location::Folder(path.into()),
            (Some(row), ..) => match self.get(*row) {
                Some(shown) if shown.entry.folder && !self.dragged.contains(&shown.path) => {
                    Location::Folder(shown.path.clone())
                }
                _ => self.at.clone(),
            },
            _ => self.at.clone(),
        }
    }

    fn dropped_on(&mut self, from: Vec<PathBuf>, into: Location) {
        if self.pick.is_some() {
            // The quickest way to say which one.
            if let Some(first) = from.first().filter(|p| p.exists()) {
                self.wanted = first.file_name().map(Into::into);
                let folder = first.parent().unwrap_or(first).to_owned();
                self.go(Location::Folder(folder), true);
            }
            return;
        }
        let ours = !from.is_empty() && from == self.dragged;
        self.dragged.clear();
        if matches!(&into, Location::Folder(at) if at.starts_with(DISK)) {
            return self.fail("Open that disk first, then drop files on it");
        }
        if matches!(&into, Location::Folder(at) if at.to_string_lossy().starts_with(FILTER)) {
            return self.fail("That is a filter, and not a folder");
        }
        let into = match into {
            // Something of another program's is not taken away from it.
            Location::Trash if ours => return self.queue(Job::Trash(from)),
            Location::Trash | Location::Found(..) | Location::Like(_) => return,
            Location::Folder(into) => into,
        };
        if from.is_empty() || ours && from.iter().all(|p| p.parent() == Some(&into)) {
            return;
        }
        let transfer = |kind| Job::Transfer {
            kind,
            from: from.clone(),
            into: into.clone(),
        };
        match self.config.drop {
            _ if !ours => self.queue(transfer(Kind::Copy)),
            Dropping::Copy => self.queue(transfer(Kind::Copy)),
            Dropping::Move => self.queue(transfer(Kind::Move)),
            Dropping::Ask => {
                self.dropped = Some((from, into));
                let entry = |id: &str, icon: &str, text: &str| Choice {
                    icon: icon.into(),
                    ..choice(id, text)
                };
                self.window.set_menu(list(vec![
                    entry("drop:move", "arrow", "Move here"),
                    entry("drop:copy", "note", "Copy here"),
                    entry("drop:", "x", "Cancel"),
                ]));
                self.window.set_menu_x(self.mouse.0);
                self.window.set_menu_y(self.mouse.1);
                self.window.set_menu_open(true);
            }
        }
    }

    // Work on files

    fn queue(&mut self, job: Job) {
        let nothing = match &job {
            Job::Transfer { from: all, .. } | Job::Trash(all) | Job::Erase(all) => all.is_empty(),
            Job::Extract(all, _) | Job::Compress(all, _) => all.is_empty(),
            Job::Restore(all) | Job::EraseItems(all) => all.is_empty(),
            Job::Rename(all) => all.is_empty(),
            Job::Allow(all) => all.is_empty(),
            Job::Undo(_) | Job::Redo(_) => false,
        };
        if !nothing {
            self.jobs.push_back(job);
            self.next_job();
        }
    }

    fn next_job(&mut self) {
        if self.running.is_some() {
            return;
        }
        let Some(job) = self.jobs.pop_front() else {
            return;
        };
        let Some(trash) = self.trash.clone() else {
            return self.fail("There is no home folder for the trash");
        };
        let title = job.title();
        let about = job.about();
        let running = work::start(job, trash, |said| later(move |app| app.hear(said)));
        self.running = Some((running, title));
        self.about = about;
    }

    fn hear(&mut self, said: Said) {
        match said {
            Said::Progress(now) => {
                let Some((_, title)) = &self.running else {
                    return;
                };
                let (text, part) = if now.all_bytes > 0 {
                    let (done, all) = (show::size(now.bytes), show::size(now.all_bytes));
                    let part = now.bytes as f32 / now.all_bytes as f32;
                    (format!("{title}: {done} of {all}"), part)
                } else {
                    let part = now.files as f32 / now.all_files.max(1) as f32;
                    ((*title).to_owned(), part)
                };
                self.window.set_job(text.into());
                self.window.set_part(part);
            }
            Said::Asks(question) if self.closing => self.reply_stop(&question),
            Said::Asks(question) => self.ask_about(question),
            Said::Done {
                steps,
                problems,
                undone,
            } => {
                self.running = None;
                self.window.set_job("".into());
                let (event, mut data) = std::mem::take(&mut self.about);
                data["problems"] = json!(problems.len());
                self.shelf_after(event, &data, &steps);
                if undone {
                    self.turned(steps);
                } else {
                    self.keep_done(event, &data, steps);
                }
                talk::tell(event, data);
                if self.closing {
                    let _ = slint::quit_event_loop();
                    return;
                }
                if matches!(self.asked, Some(Asked::Close)) {
                    self.close_question();
                }
                self.look_back();
                self.on_both(Self::read);
                self.next_job();
                if let Some(first) = problems.first() {
                    let name = first.path.file_name().unwrap_or(first.path.as_os_str());
                    let more = match problems.len() {
                        1 => String::new(),
                        n => format!(", and {} more", n - 1),
                    };
                    let why = work::reason(&first.error);
                    let text = format!("{}: {why}{more}", name.to_string_lossy());
                    self.ask(
                        Asked::Close,
                        "Not everything worked",
                        &text,
                        None,
                        false,
                        vec![primary("stay", "Close")],
                    );
                }
            }
        }
    }

    fn reply_stop(&self, question: &Question) {
        if let Some((running, _)) = &self.running {
            let reply = match question {
                Question::Clash(_) => Reply::Clash(Answer::Stop),
                Question::Trouble(..) => Reply::Trouble(Trouble::Stop),
            };
            running.reply(reply, false);
        }
    }

    fn ask_about(&mut self, question: Question) {
        let name = |p: &Path| {
            let name = p.file_name().unwrap_or(p.as_os_str());
            name.to_string_lossy().into_owned()
        };
        match question {
            Question::Clash(clash) => {
                let folder = clash.to.parent().map(name).unwrap_or_default();
                let title = format!("\u{201c}{}\u{201d} is already in {folder}", name(&clash.to));
                let about = |p: &Path| {
                    let found = p.symlink_metadata().ok()?;
                    let when = found.modified().ok().map(|t| show::time(t, Local::now()));
                    let size = if found.is_dir() {
                        "folder".into()
                    } else {
                        show::size(found.len())
                    };
                    Some(format!("{size}, {}", when.unwrap_or_default()))
                };
                let text = format!(
                    "There: {}\nNew: {}\nWhat is replaced goes to the trash.",
                    about(&clash.to).unwrap_or_default(),
                    about(&clash.from).unwrap_or_default()
                );
                let mut choices = vec![
                    primary("both", "Keep both"),
                    choice("replace", "Replace"),
                    choice("skip", "Skip"),
                    choice("", "Stop"),
                ];
                if clash.folders {
                    choices[0].primary = false;
                    choices.insert(0, primary("merge", "Merge"));
                }
                self.ask(Asked::Work(true), &title, &text, None, true, choices);
            }
            Question::Trouble(path, why) => {
                let title = format!("Trouble with \u{201c}{}\u{201d}", name(&path));
                let choices = vec![
                    primary("retry", "Try again"),
                    choice("skip", "Skip"),
                    choice("", "Stop"),
                ];
                self.ask(Asked::Work(false), &title, &why, None, true, choices);
            }
        }
    }

    // Questions

    fn ask(
        &mut self,
        about: Asked,
        title: &str,
        text: &str,
        field: Option<(String, i32)>,
        many: bool,
        choices: Vec<Choice>,
    ) {
        // Work that waits for an answer goes on once this one has been given.
        if let Some(Asked::Work(clash)) = self.asked {
            self.reply("", clash, false);
        }
        self.asked = Some(about);
        let w = &self.window;
        // Made anew, or it would keep what was written in the last one.
        w.set_asking(false);
        w.set_menu_open(false);
        w.set_ask_title(title.into());
        w.set_ask_text(text.into());
        w.set_ask_field(field.is_some());
        let (name, stem) = field.unwrap_or_default();
        w.set_ask_written(name.as_str().into());
        w.set_ask_all(false);
        w.set_ask_name(name.into());
        w.set_ask_stem(stem);
        w.set_ask_many(many);
        w.set_ask_rights(ModelRc::default());
        w.set_ask_choices(list(choices));
        w.set_asking(true);
        if !w.get_ask_field() {
            w.invoke_take_keys();
        }
    }

    fn close_question(&mut self) {
        self.asked = None;
        self.window.set_asking(false);
        self.window.invoke_take_keys();
    }

    fn reply(&self, id: &str, clash: bool, all: bool) {
        let Some((running, _)) = &self.running else {
            return;
        };
        let reply = if clash {
            Reply::Clash(match id {
                "both" => Answer::KeepBoth,
                "replace" => Answer::Replace,
                "skip" => Answer::Skip,
                "merge" => Answer::Merge,
                _ => Answer::Stop,
            })
        } else {
            Reply::Trouble(match id {
                "retry" => Trouble::Retry,
                "skip" => Trouble::Skip,
                _ => Trouble::Stop,
            })
        };
        running.reply(reply, all);
    }

    fn answer(&mut self, id: &str, text: &str, all: bool) {
        let Some(asked) = self.asked.take() else {
            return;
        };
        self.close_question();
        let made = match asked {
            Asked::Work(clash) => return self.reply(id, clash, all),
            Asked::Close if id == "stop" => {
                self.closing = true;
                self.jobs.clear();
                return self.run("stop");
            }
            _ if id != "ok" => return,
            Asked::Close => return,
            Asked::Over(path) => return self.chosen_for(&[path]),
            Asked::Erase(job) => return self.queue(job),
            Asked::Rename(path) => {
                // Unchanged, or it had letters that cannot be shown.
                let old = path.file_name().unwrap_or_default().to_string_lossy();
                if text == old {
                    return;
                }
                rename(&path, OsStr::from_bytes(text.as_bytes()))
            }
            Asked::Compress(all, at) => {
                if let Err(error) = names::check(OsStr::new(text)) {
                    return self.fail(&work::reason(&error));
                }
                self.wanted = Some(text.into());
                return self.queue(Job::Compress(all, at.join(text)));
            }
            Asked::Rights => return self.give_rights(),
            Asked::KeepFilter => return self.keep_filter(text),
            Asked::NewFile(at, None) => match names::check(OsStr::new(text)) {
                Ok(()) => make_file(&at.join(text)),
                Err(e) => Err(e),
            },
            Asked::NewFile(at, Some(template)) => {
                if let Err(error) = names::check(OsStr::new(text)) {
                    return self.fail(&work::reason(&error));
                }
                let text = text.to_owned();
                // It could be a big one.
                thread::spawn(move || {
                    let made = make_from(&template, &at.join(&text));
                    later(move |app| match made {
                        Ok(step) => {
                            app.wanted = Some(OsString::from(&text));
                            app.keep_done("made", &json!({ "paths": [text] }), vec![step]);
                            app.on_both(Self::read);
                        }
                        Err(error) => app.fail(&work::reason(&error)),
                    });
                });
                return;
            }
            Asked::NewFolder(at) => match names::check(OsStr::new(text)) {
                Ok(()) => make_folder(&at.join(text)),
                Err(e) => Err(e),
            },
        };
        match made {
            Ok(step) => {
                self.wanted = Some(text.into());
                let (event, about) = match &step {
                    Step::Moved { from, .. } => ("renamed", json!({ "paths": [from], "to": text })),
                    _ => ("made", json!({ "paths": [text] })),
                };
                self.shelf_after(event, &about, std::slice::from_ref(&step));
                self.keep_done(event, &about, vec![step]);
                self.on_both(Self::read);
            }
            Err(error) => self.fail(&work::reason(&error)),
        }
    }
}

thread_local! {
    /// What is behind More in the menu.
    static MORE: RefCell<Vec<Choice>> = const { RefCell::new(Vec::new()) };
}

const ALL: [Do; 45] = [
    Do::Related,
    Do::Shelve,
    Do::Filter,
    Do::Sizes,
    Do::Palette,
    Do::Pin,
    Do::Redo,
    Do::NewFile,
    Do::Duplicate,
    Do::EmptyTrash,
    Do::History,
    Do::Split,
    Do::OtherSide,
    Do::CopyAcross,
    Do::MoveAcross,
    Do::Look,
    Do::Columns,
    Do::OnlyHere,
    Do::NewTab,
    Do::CloseTab,
    Do::NextTab,
    Do::OpenWith,
    Do::Extract,
    Do::Compress,
    Do::Properties,
    Do::Back,
    Do::Forward,
    Do::Up,
    Do::Refresh,
    Do::Open,
    Do::NewFolder,
    Do::Cut,
    Do::Copy,
    Do::Paste,
    Do::Rename,
    Do::Trash,
    Do::Erase,
    Do::Undo,
    Do::SelectAll,
    Do::Search,
    Do::Path,
    Do::View,
    Do::Hidden,
    Do::Terminal,
    Do::CopyPath,
];

#[cfg(test)]
mod session_tests {
    use super::*;

    fn tab(at: Location, back: Vec<Location>) -> Tab {
        Tab {
            at,
            back,
            forward: Vec::new(),
            current: Some("note.txt".into()),
        }
    }

    #[test]
    fn a_session_keeps_tabs_places_and_history() {
        let session = Session {
            tabs: vec![
                tab(
                    Location::Folder("/home/me/Notes".into()),
                    vec![Location::Folder("/home/me".into())],
                ),
                tab(Location::Trash, Vec::new()),
                tab(
                    Location::Found("/home/me".into(), "note".into()),
                    Vec::new(),
                ),
                tab(Location::Like("/home/me/note.txt".into()), Vec::new()),
            ],
            tab: 2,
        };
        let text = serde_json::to_string(&session).unwrap();
        let back: Session = serde_json::from_str(&text).unwrap();
        assert_eq!(back, session);
        assert_eq!(usable_session(back), Some(session));
    }

    #[test]
    fn a_session_needs_a_tab_and_a_place_that_fits() {
        assert_eq!(
            usable_session(Session {
                tabs: Vec::new(),
                tab: 0,
            }),
            None
        );
        let empty_folder = Session {
            tabs: vec![tab(Location::Folder(PathBuf::new()), Vec::new())],
            tab: 0,
        };
        assert_eq!(usable_session(empty_folder), None);
        let kept = usable_session(Session {
            tabs: vec![tab(Location::Trash, Vec::new())],
            tab: 9,
        })
        .unwrap();
        assert_eq!(kept.tab, 0);
    }
}
