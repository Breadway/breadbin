//! Shows every animation, one after another, on made-up files in a home folder
//! of its own. Nothing of the user's is read or changed.

use std::{
    cell::RefCell,
    env, fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    time::{Duration, Instant},
};

use breadbin_core::config::{Act as Do, Config};
use slint::{
    Color, ComponentHandle, LogicalPosition, SharedString, Timer, TimerMode,
    platform::{Key, PointerEventButton, WindowEvent},
};

use super::{App, Asked, Job, Location, alarm, choice, with};
use crate::{Act, Files, Motion, Theme, look};

/// What the window ends with to be started once more.
const AGAIN: i32 = 10;
const NAME: &str = "breadbin-preview-";

/// Make a home folder, show the window in it, and clean up.
pub fn show(motion: Option<&str>) -> Result<(), String> {
    let config = motion.map(|m| format!("motion = \"{m}\"\n"));
    let config = config.unwrap_or_default();
    Config::parse(&config)?;
    loop {
        let home = env::temp_dir().join(format!("{NAME}{}", std::process::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .map_err(|e| format!("{}: {e}", home.display()))?;
        let ended = fill(&home, &config).and_then(|()| {
            Command::new(crate::program::current_exe()?)
                .arg("--previewing")
                .env("HOME", &home)
                .env("XDG_CONFIG_HOME", home.join(".config"))
                .env("XDG_CACHE_HOME", home.join(".cache"))
                .env("XDG_DATA_HOME", home.join(".local/share"))
                // No real disks.
                .env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/nowhere")
                .status()
        });
        let cleaned = fs::remove_dir_all(&home);
        let ended = ended.map_err(|e| e.to_string())?;
        cleaned.map_err(|e| format!("{}: {e}", home.display()))?;
        match ended.code() {
            Some(AGAIN) => {}
            Some(0) => return Ok(()),
            _ => return Err(format!("the preview stopped: {ended}")),
        }
    }
}

/// Only what `show` started may run the steps, since they delete things.
pub fn is_safe() -> bool {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let name = home.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with(NAME) && home.parent() == Some(&env::temp_dir())
}

fn fill(home: &Path, config: &str) -> io::Result<()> {
    let write = |name: &str, text: &str| {
        let path = home.join(name);
        fs::create_dir_all(path.parent().unwrap_or(home))?;
        fs::write(path, text)
    };
    write(".config/breadbin/config.toml", config)?;
    for name in ["Bread", "Letters", "Recipes"] {
        for n in 1..=6 {
            write(&format!("Documents/{name}/{name} {n}.txt"), name)?;
        }
    }
    fs::create_dir_all(home.join("Documents/Empty"))?;
    for name in [
        "baguette",
        "brioche",
        "ciabatta",
        "focaccia",
        "rye",
        "sourdough",
    ] {
        write(
            &format!("Documents/{name}.txt"),
            &name.repeat(name.len() * 90),
        )?;
    }
    for n in 1..=200 {
        write(&format!("Downloads/loaf {n}.txt"), "")?;
    }
    fs::create_dir_all(home.join("Pictures"))?;
    for n in 0..8u8 {
        let picture = image::RgbImage::from_fn(480, 360, |x, y| {
            let (x, y) = ((x / 3) as u8, (y / 3) as u8);
            image::Rgb([90 + n * 20, 60 + x, 230 - n * 18 - y / 2])
        });
        let path = home.join(format!("Pictures/picture {}.png", n + 1));
        picture.save(path).map_err(io::Error::other)?;
    }
    // Look as usual: the same colours and fonts.
    if let Some(real) = look::palette().filter(|p| p.is_file()) {
        fs::create_dir_all(home.join(".cache/bread"))?;
        fs::copy(real, home.join(".cache/bread/palette.json"))?;
    }
    let real = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    fs::create_dir_all(home.join(".local/share"))?;
    for name in [".local/share/fonts", ".config/fontconfig", ".fonts"] {
        if real.join(name).is_dir() {
            std::os::unix::fs::symlink(real.join(name), home.join(name))?;
        }
    }
    Ok(())
}

type Spot = fn(&Files) -> (f32, f32);

#[derive(Clone, Copy)]
enum Beat {
    /// Leave it to be looked at, in milliseconds.
    Wait(u64),
    Run(fn(&mut App)),
    /// Move the mouse from one place to another.
    Glide(Spot, Spot, u64),
    Press,
    Release,
    /// The mouse leaves the window.
    Leave,
    Type(char),
    Escape,
    /// The bar of work that is going on, filling up.
    Work(u64),
}

use Beat::{Escape, Glide, Leave, Press, Release, Run, Type, Wait, Work};

// Places in the window, which has the usual settings here.

fn row(w: &Files, n: f32) -> (f32, f32) {
    (w.get_sidebar_width() + 160.0, 80.0 + 34.0 * (n + 0.5))
}

fn tile(w: &Files, n: f32) -> (f32, f32) {
    let size = w.window().size().to_logical(w.window().scale_factor());
    let each = (size.width - w.get_sidebar_width()) / w.get_across() as f32;
    (w.get_sidebar_width() + each * (n + 0.5), 50.0 + 45.0)
}

fn place(w: &Files, n: f32) -> (f32, f32) {
    let theme = w.global::<Theme>();
    let each = theme.get_size_button() + theme.get_space_adjacent();
    (60.0, 50.0 + theme.get_space_base() + each * (n + 0.5))
}

fn entry(_: &Files, n: f32) -> (f32, f32) {
    (MENU.0 + 60.0, MENU.1 + 6.0 + 32.0 * (n + 0.5))
}

const MENU: (f32, f32) = (380.0, 150.0);

fn go(app: &mut App, name: &str) {
    let to = app.home.join(name);
    app.go(Location::Folder(to), true);
}

fn select(app: &mut App, name: &str) -> bool {
    let at = (0..app.seen.len()).find(|n| app.get(*n).is_some_and(|s| s.entry.name == name));
    if let Some(at) = at {
        app.pick(at, false, false);
    }
    at.is_some()
}

fn select_and(app: &mut App, name: &str, act: Do) {
    if select(app, name) {
        app.act(act);
    }
}

fn undo(app: &mut App) {
    app.act(Do::Undo);
}

fn next_hint(app: &mut App) {
    app.path_key(&SharedString::from(Key::DownArrow));
}

fn drop_key(app: &mut App, key: Key) {
    app.palette_key(&char::from(key).to_string());
}

fn close_menu(app: &mut App) {
    app.window.set_menu_open(false);
}

fn grid(app: &mut App, on: bool) {
    if app.window.get_grid() != on {
        app.act(Do::View);
    }
}

fn close_tab(app: &mut App) {
    if app.tabs.len() > 1 {
        app.close_tab(app.tab);
    }
}

type Colours = [Color; 4];

thread_local! {
    static COLOURS: RefCell<Option<Colours>> = const { RefCell::new(None) };
}

fn paint(app: &mut App, [bg, accent, raise, raise2]: Colours) {
    let theme = app.window.global::<Theme>();
    theme.set_bg(bg);
    theme.set_accent(accent);
    theme.set_raise(raise);
    theme.set_raise2(raise2);
}

fn other_colours(app: &mut App) {
    let theme = app.window.global::<Theme>();
    let old = [
        theme.get_bg(),
        theme.get_accent(),
        theme.get_raise(),
        theme.get_raise2(),
    ];
    COLOURS.set(Some(old));
    let new = [0x2a1533, 0xffb35c, 0x3b2145, 0x523060];
    paint(app, new.map(|c| Color::from_argb_encoded(0xff00_0000 | c)));
}

fn own_colours(app: &mut App) {
    if let Some(old) = COLOURS.take() {
        paint(app, old);
    }
}

const STEPS: &[(&str, &[Beat])] = &[
    ("The window opens: places and files come in", &[Wait(1800)]),
    (
        "Files lean in under the mouse, and their icons grow",
        &[
            Glide(|w| row(w, 0.0), |w| row(w, 8.0), 1800),
            Glide(|w| row(w, 8.0), |w| row(w, 2.0), 1200),
            Leave,
            Wait(500),
        ],
    ),
    (
        "A file is pressed: its icon shrinks, and it is selected",
        &[
            Glide(|w| row(w, 6.0), |w| row(w, 5.0), 300),
            Press,
            Wait(500),
            Release,
            Wait(700),
            Leave,
            Wait(300),
        ],
    ),
    (
        "The ring goes from file to file with the arrow keys",
        &[
            Run(|a| a.step(-1, false)),
            Wait(350),
            Run(|a| a.step(-1, false)),
            Wait(350),
            Run(|a| a.step(-1, false)),
            Wait(350),
            Run(|a| a.step(5, false)),
            Wait(900),
        ],
    ),
    (
        "Deeper folders come in from the right",
        &[Run(|a| go(a, "Documents/Bread")), Wait(1500)],
    ),
    (
        "Going up, they come from the left",
        &[Run(|a| go(a, "Documents")), Wait(1500)],
    ),
    (
        "An empty folder says so",
        &[
            Run(|a| go(a, "Documents/Empty")),
            Wait(1500),
            Run(|a| go(a, "Documents")),
            Wait(1000),
        ],
    ),
    (
        "Places in the sidebar react to the mouse",
        &[
            Glide(|w| place(w, 0.0), |w| place(w, 4.0), 1500),
            Leave,
            Wait(400),
        ],
    ),
    (
        "The highlight in the sidebar goes from place to place",
        &[
            Run(|a| go(a, "")),
            Wait(1100),
            Run(|a| go(a, "Downloads")),
            Wait(1300),
        ],
    ),
    (
        "A long list scrolls smoothly to what is chosen",
        &[
            Run(|a| a.step(30, false)),
            Wait(900),
            Run(|a| a.step(25, false)),
            Wait(900),
            Run(|a| a.step(-50, false)),
            Wait(1100),
        ],
    ),
    (
        "Buttons react to the mouse, and to being pressed",
        &[
            Run(|a| go(a, "Documents")),
            Wait(900),
            Glide(|_| (26.0, 25.0), |_| (110.0, 25.0), 900),
            Glide(|_| (110.0, 25.0), |_| (26.0, 25.0), 400),
            Press,
            Wait(450),
            // Let go elsewhere, so that it does nothing.
            Leave,
            Wait(500),
        ],
    ),
    (
        "A deleted file fades, and the others close the gap",
        &[Run(|a| select_and(a, "brioche.txt", Do::Trash)), Wait(1800)],
    ),
    (
        "Undo: they make room, and it glows for a moment",
        &[Run(undo), Wait(2200)],
    ),
    (
        "A new file glows as well",
        &[
            Run(|a| drop(fs::write(a.home.join("Documents/crumpet.txt"), "new"))),
            Wait(2200),
        ],
    ),
    (
        "Sorting: every file goes to its new place",
        &[
            Run(|a| a.sort_by("size")),
            Wait(1400),
            Run(|a| a.sort_by("size")),
            Wait(1400),
            Run(|a| a.sort_by("name")),
            Wait(1000),
        ],
    ),
    (
        "Searching: the field fades in, and what does not fit goes",
        &[
            Run(|a| a.act(Do::Search)),
            Wait(700),
            Type('c'),
            Wait(900),
            Type('i'),
            Wait(1200),
            Escape,
            Wait(1200),
        ],
    ),
    (
        "Only some kinds: a bar slides in, and the others go",
        &[
            Run(|a| a.act(Do::Filter)),
            Wait(800),
            Run(|a| a.choose_filter("kind", "0")),
            Wait(1200),
            Run(App::turn_filter),
            Wait(1200),
        ],
    ),
    (
        "Folders that fit are listed while the path is written",
        &[
            Run(|a| {
                a.act(Do::Path);
                a.window.set_typing("".into());
                a.complete("");
            }),
            Wait(1200),
            Run(next_hint),
            Wait(400),
            Run(next_hint),
            Wait(400),
            Run(next_hint),
            Wait(700),
            Type('R'),
            Wait(900),
            Escape,
            Wait(500),
        ],
    ),
    (
        "A file that is cut fades",
        &[
            Run(|a| {
                select(a, "rye.txt");
                let cut = a.chosen_paths();
                a.fade_cut(cut);
            }),
            Wait(1000),
            Run(|a| a.fade_cut(Vec::new())),
            Wait(700),
        ],
    ),
    (
        "A menu grows, with its entries one after another",
        &[
            Run(|a| a.menu(4, MENU.0, MENU.1)),
            Wait(900),
            Glide(|w| entry(w, 0.0), |w| entry(w, 6.0), 1300),
            Leave,
            Wait(300),
            Run(close_menu),
            Wait(700),
        ],
    ),
    (
        "A quick look comes up, and follows the keys",
        &[
            Run(|a| select_and(a, "ciabatta.txt", Do::Look)),
            Wait(1400),
            Run(|a| a.step(1, false)),
            Wait(1100),
            Run(App::stop_looking),
            Wait(700),
        ],
    ),
    (
        "The shelf slides in for files that are collected",
        &[
            Run(|a| select_and(a, "rye.txt", Do::Shelve)),
            Wait(900),
            Run(|a| select_and(a, "ciabatta.txt", Do::Shelve)),
            Wait(1100),
            Run(App::clear_shelf),
            Wait(700),
        ],
    ),
    (
        "A question comes up, and goes",
        &[
            Run(|a| select_and(a, "rye.txt", Do::Rename)),
            Wait(1500),
            Run(App::close_question),
            Wait(700),
        ],
    ),
    (
        "Many names at once, seen before they are given",
        &[
            Run(|a| {
                a.act(Do::SelectAll);
                a.act(Do::Rename);
            }),
            Wait(1300),
            Run(|a| {
                a.window.set_naming_pattern("loaf {nn}".into());
                a.name_on();
            }),
            Wait(1600),
            Run(App::stop_naming),
            Wait(700),
        ],
    ),
    (
        "Anything that can be done, found by its name",
        &[
            Run(|a| a.act(Do::Palette)),
            Wait(1200),
            Run(|a| {
                a.window.set_palette_text("new".into());
                a.search_palette();
            }),
            Wait(900),
            Run(|a| drop_key(a, Key::DownArrow)),
            Wait(600),
            Run(App::hide_palette),
            Wait(700),
        ],
    ),
    (
        "What takes up space: the bars grow while it counts",
        &[
            Run(|a| {
                a.clear();
                a.act(Do::Sizes);
            }),
            Wait(1500),
            Run(|a| a.look_into(0)),
            Wait(1000),
            Run(App::hide_sizes),
            Wait(700),
        ],
    ),
    (
        "What was done, and what can still be undone",
        &[
            Run(|a| a.act(Do::History)),
            Wait(1500),
            Run(App::hide_history),
            Wait(700),
        ],
    ),
    (
        "One about deleting for good shakes",
        &[
            Run(|a| {
                let choices = vec![choice("", "Keep"), alarm("ok", "Delete for good")];
                let title = "Delete \u{201c}rye.txt\u{201d} for good?";
                let nothing = Asked::Erase(Job::Erase(Vec::new()));
                a.ask(
                    nothing,
                    title,
                    "This cannot be undone.",
                    None,
                    false,
                    choices,
                );
            }),
            Wait(1700),
            Run(App::close_question),
            Wait(700),
        ],
    ),
    (
        "What went wrong shakes, at the bottom",
        &[
            Run(|a| a.fail("This is only a made-up problem")),
            Wait(1600),
            Run(|a| a.fail("")),
            Wait(500),
        ],
    ),
    (
        "Work: the bar slides in, fills, and light runs along it",
        &[
            Run(|a| a.window.set_job("Copying: made up".into())),
            Work(3200),
            Wait(400),
            Run(|a| a.window.set_job("".into())),
            Wait(700),
        ],
    ),
    (
        "Tabs slide open and make room, and the highlight follows",
        &[
            Run(|a| a.open_tab(Location::Folder(a.home.join("Documents/Bread")))),
            Wait(1200),
            Run(|a| a.open_tab(Location::Folder(a.home.join("Documents/Recipes")))),
            Wait(1200),
            Run(|a| a.show_tab(0)),
            Wait(1200),
            Run(|a| a.show_tab(a.tabs.len() - 1)),
            Wait(1200),
        ],
    ),
    (
        "And they close",
        &[Run(close_tab), Wait(1000), Run(close_tab), Wait(1000)],
    ),
    (
        "Two sides: the second slides in, and the ring follows",
        &[
            Run(|a| a.act(Do::Split)),
            Wait(1300),
            Run(|a| {
                a.act(Do::OtherSide);
                go(a, "Pictures");
            }),
            Wait(1300),
            Run(|a| a.step(1, false)),
            Wait(600),
            Run(|a| a.act(Do::OtherSide)),
            Wait(700),
            Run(|a| a.act(Do::Split)),
            Wait(1000),
        ],
    ),
    (
        "The grid: files rise one after another",
        &[
            Run(|a| go(a, "Documents")),
            Wait(800),
            Run(|a| grid(a, true)),
            Wait(1500),
        ],
    ),
    (
        "Icons grow under the mouse, and shrink when pressed",
        &[
            Glide(|w| tile(w, 0.0), |w| tile(w, 3.0), 1600),
            Press,
            Wait(500),
            Release,
            Wait(500),
            Leave,
            Wait(300),
        ],
    ),
    (
        "In the grid, files make room in both directions",
        &[
            Run(|a| select_and(a, "baguette.txt", Do::Trash)),
            Wait(1500),
            Run(undo),
            Wait(1700),
        ],
    ),
    (
        "Small pictures fade in over their icons",
        &[Run(|a| go(a, "Pictures")), Wait(2300)],
    ),
    ("Back to the list", &[Run(|a| grid(a, false)), Wait(1300)]),
    (
        "The trash, like any other place",
        &[
            Run(|a| a.go(Location::Trash, true)),
            Wait(1200),
            Run(|a| go(a, "Documents")),
            Wait(1000),
        ],
    ),
    (
        "Other colours, from a theme or wallpaper, fade in",
        &[Run(other_colours), Wait(1500), Run(own_colours), Wait(1300)],
    ),
];

struct Show {
    window: Files,
    step: usize,
    beat: usize,
    since: Instant,
    /// How long this beat had been going on when it was paused.
    paused: Option<Duration>,
    mouse: (f32, f32),
}

impl Show {
    fn begin(&mut self) {
        self.beat = 0;
        self.since = Instant::now();
        let w = &self.window;
        let Some((title, beats)) = STEPS.get(self.step) else {
            w.set_preview("That was all of it".into());
            w.set_preview_count("".into());
            w.set_preview_over(true);
            w.set_guarded(true);
            return;
        };
        let count = format!("{}/{}", self.step + 1, STEPS.len());
        println!("{count}  {title}");
        w.set_preview((*title).into());
        w.set_preview_count(count.into());
        // The real mouse only gets through where one is being shown.
        w.set_guarded(!beats.iter().any(|b| matches!(b, Glide(..))));
    }

    fn send(&self, event: WindowEvent) {
        if let Err(error) = self.window.window().dispatch_event_with_result(event) {
            eprintln!("breadbin: {error}");
        }
    }

    fn point(&mut self, to: (f32, f32)) {
        self.mouse = to;
        let position = LogicalPosition::new(to.0, to.1);
        self.send(WindowEvent::PointerMoved { position });
    }

    /// Do what a beat does after this long, and say whether it is over.
    fn play(&mut self, beat: Beat, after: Duration) -> bool {
        let part = |ms: u64| (after.as_secs_f32() * 1000.0 / ms as f32).min(1.0);
        let position = LogicalPosition::new(self.mouse.0, self.mouse.1);
        let button = PointerEventButton::Left;
        match beat {
            Wait(ms) => return part(ms) >= 1.0,
            Run(work) => with(work),
            Glide(from, to, ms) => {
                let ((ax, ay), (bx, by)) = (from(&self.window), to(&self.window));
                let part = part(ms);
                self.point((ax + (bx - ax) * part, ay + (by - ay) * part));
                return part >= 1.0;
            }
            Press => self.send(WindowEvent::PointerPressed { position, button }),
            Release => self.send(WindowEvent::PointerReleased { position, button }),
            Leave => self.send(WindowEvent::PointerExited),
            Type(letter) => self.type_in(letter.into()),
            // Not as a key, which would close the preview if no field has it.
            Escape => self.window.global::<Act>().invoke_cancel(),
            Work(ms) => {
                self.window.set_part(part(ms));
                return part(ms) >= 1.0;
            }
        }
        true
    }

    fn type_in(&self, text: SharedString) {
        self.send(WindowEvent::KeyPressed { text: text.clone() });
        self.send(WindowEvent::KeyReleased { text });
    }

    fn tick(&mut self) {
        if self.paused.is_some() {
            return;
        }
        while let Some(beat) = STEPS.get(self.step).and_then(|(_, b)| b.get(self.beat)) {
            if !self.play(*beat, self.since.elapsed()) {
                return;
            }
            self.beat += 1;
            self.since = Instant::now();
        }
        if self.step < STEPS.len() {
            self.step += 1;
            self.begin();
        }
    }

    /// On to the next one. The rest of this one is still done, since what
    /// comes later counts on it.
    fn skip(&mut self) {
        let Some((_, beats)) = STEPS.get(self.step) else {
            return;
        };
        for beat in &beats[self.beat..] {
            self.play(*beat, Duration::from_secs(60));
        }
        self.step += 1;
        self.begin();
        if self.paused.is_some() {
            self.pause();
        }
    }

    fn pause(&mut self) {
        match self.paused.take() {
            Some(before) => self.since = Instant::now() - before,
            None => self.paused = Some(self.since.elapsed()),
        }
        self.window.set_preview_paused(self.paused.is_some());
    }
}

/// Goes on for as long as the timer is kept.
pub fn start(window: &Files) -> Timer {
    let mut show = Show {
        window: window.clone_strong(),
        step: 0,
        beat: 0,
        since: Instant::now(),
        paused: None,
        mouse: (0.0, 0.0),
    };
    show.begin();
    let show = Rc::new(RefCell::new(show));
    let asked: Rc<RefCell<Vec<&str>>> = Rc::default();
    let act = window.global::<Act>();
    // Done with the next tick, and not in the middle of an event.
    let ask = asked.clone();
    act.on_preview(move |what| {
        let known = ["pause", "next", "again", "quit"];
        ask.borrow_mut()
            .extend(known.into_iter().find(|k| what == **k));
    });
    let ask = asked.clone();
    act.on_key(move |text, _, _, _| {
        let is = |key: Key| text == SharedString::from(key);
        let what = match () {
            () if text == " " => "pause",
            () if is(Key::RightArrow) => "next",
            () if is(Key::Return) => "again",
            () if is(Key::Escape) => "quit",
            () => return false,
        };
        ask.borrow_mut().push(what);
        true
    });
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let mut show = show.borrow_mut();
        if !show.window.global::<Motion>().get_moves() && show.step == 0 && show.beat == 0 {
            show.window
                .set_preview("Motion is off, so try: breadbin --preview usual".into());
        }
        let asked = std::mem::take(&mut *asked.borrow_mut());
        for what in asked {
            match what {
                "pause" => show.pause(),
                "next" => show.skip(),
                "again" if show.step >= STEPS.len() => std::process::exit(AGAIN),
                "quit" => drop(slint::quit_event_loop()),
                _ => {}
            }
        }
        show.tick();
    });
    timer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_home_of_its_own_is_safe() {
        // The one that runs the tests is not.
        assert!(!is_safe());
    }
}
