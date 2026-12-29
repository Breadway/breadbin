//! Colours and sizes: Knead's when it is there, or the wallpaper's.

use std::{
    env,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
};

use serde_json::Value;
use slint::{Color, ComponentHandle, SharedString};

use breadbin_core::config;

use crate::{Files, Motion, Theme};

fn colour(value: &Value) -> Option<Color> {
    let text = value.as_str()?;
    if let Some(hex) = text.strip_prefix("rgba(").and_then(|t| t.strip_suffix(')')) {
        let [r, g, b, a] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        return Some(Color::from_argb_u8(a, r, g, b));
    }
    let hex = text.strip_prefix('#').filter(|h| h.len() == 6)?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    Some(Color::from_rgb_u8(r, g, b))
}

fn is_light(c: Color) -> bool {
    0.3 * f32::from(c.red()) + 0.59 * f32::from(c.green()) + 0.11 * f32::from(c.blue()) > 115.0
}

/// How long things take to move, next to the usual time.
pub fn pace(motion: config::Motion) -> f32 {
    match motion {
        config::Motion::Usual | config::Motion::Bouncy => 1.0,
        config::Motion::Calm => 1.6,
        config::Motion::Quick => 0.6,
        config::Motion::None => 0.0,
    }
}

/// Use what Knead says about itself.
pub fn from_knead(window: &Files, all: &Value) {
    let theme = window.global::<Theme>();
    macro_rules! take {
        ($read:expr; $($name:literal $set:ident,)*) => {
            $(if let Some(value) = $read(&all[$name]) { theme.$set(value); })*
        };
    }
    take! { colour;
        "panel_colour" set_bg, "text_colour" set_fg, "active_border" set_accent,
        "on_accent" set_on, "raise" set_raise, "raise2" set_raise2, "mute" set_mute,
        "red" set_red, "amber" set_amber, "on_red" set_on_red, "shade" set_shade,
        "line_rest" set_line_rest, "line_hover" set_line_hover,
    }
    take! { |v: &Value| v.as_f64().map(|n| n as f32);
        "text_note" set_text_note, "text_body" set_text_body, "text_heading" set_text_heading,
        "radius_bar" set_radius_bar, "radius_tile" set_radius_tile,
        "radius_control" set_radius_control, "radius_card" set_radius_card,
        "radius_panel" set_radius_panel, "space_adjacent" set_space_adjacent,
        "space_tight" set_space_tight, "space_snug" set_space_snug,
        "space_small" set_space_small, "space_base" set_space_base,
        "space_large" set_space_large, "space_wider" set_space_wider,
        "space_wide" set_space_wide, "space_gutter" set_space_gutter,
        "border_none" set_border_none, "border_thin" set_border_thin,
        "size_button" set_size_button, "icon_line" set_icon_line,
    }
    let still = all["spring"]["instant"] == true;
    let motion = serde_json::from_value(all["motion"].clone());
    let motion = motion.unwrap_or(config::Motion::Usual);
    let motion = if still { config::Motion::None } else { motion };
    let moves = window.global::<Motion>();
    moves.set_shell(pace(motion));
    moves.set_shell_bounces(motion == config::Motion::Bouncy);
    if let Some(font) = all["font"].as_str() {
        theme.set_font(font.into());
    }
    let own = all["glyphs"].as_object().cloned().unwrap_or_default();
    let turn = if own.is_empty() {
        0
    } else {
        theme.get_glyphs() + 1
    };
    theme.on_glyph(move |name, _| {
        let drawing = own.get(name.as_str()).and_then(Value::as_str);
        SharedString::from(drawing.unwrap_or_default())
    });
    theme.set_glyphs(turn);
}

/// Where the colours of the wallpaper are kept.
pub fn palette() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let cache = absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(".cache")))?;
    Some(cache.join("bread/palette.json"))
}

pub fn from_wallpaper(window: &Files) {
    let text = palette().and_then(|p| std::fs::read(p).ok());
    let Some(all) = text.and_then(|t| serde_json::from_slice::<Value>(&t).ok()) else {
        return;
    };
    let theme = window.global::<Theme>();
    if let (Some(bg), Some(fg)) = (
        colour(&all["special"]["background"]),
        colour(&all["special"]["foreground"]),
    ) {
        theme.set_bg(bg);
        theme.set_fg(fg);
        theme.set_day(is_light(bg));
    }
    if let Some(accent) = colour(&all["colors"]["color4"]) {
        theme.set_accent(accent);
        let ink = if is_light(accent) { 0x10 } else { 0xff };
        theme.set_on(Color::from_rgb_u8(ink, ink, ink));
    }
}

/// Follow Knead for as long as it runs. Returns false if it is not there.
pub fn follow(tell: impl Fn(Value) + Send + 'static) -> bool {
    // Not every program is started by Knead, but all know its display.
    let guess = || {
        let folder = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
        let display = env::var_os("WAYLAND_DISPLAY")?;
        let mut name = std::ffi::OsString::from("knead-");
        name.push(display);
        name.push(".sock");
        Some(folder.join(name))
    };
    let known = env::var_os("KNEAD_SOCKET").map(PathBuf::from);
    let Some(path) = known.or_else(guess) else {
        return false;
    };
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    // The answer to the first is the settings, and later ones come by themselves.
    let asked = stream.write_all(b"{\"request\":\"settings\"}\n{\"request\":\"subscribe\"}\n");
    if asked.is_err() {
        return false;
    }
    std::thread::spawn(move || {
        for (n, line) in BufReader::new(stream).lines().enumerate() {
            let Some(mut said) = line
                .ok()
                .and_then(|l| serde_json::from_str::<Value>(&l).ok())
            else {
                return;
            };
            if n == 0 || said["event"] == "settings" {
                tell(said["data"].take());
            }
        }
    });
    true
}
