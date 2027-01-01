//! Colours, sizes and motion: Knead's when it is there, else the wallpaper's,
//! else the shared defaults in bread-ui.

use std::path::PathBuf;

use serde_json::Value;
use slint::ComponentHandle;

use breadbin_core::config;

use crate::{Files, Motion, Theme};

/// How fast breadbin moves, from its own config or the shell's pace.
pub fn pace(motion: config::Motion) -> f32 {
    match motion {
        config::Motion::None => 0.0,
        config::Motion::Quick => 0.5,
        config::Motion::Usual => 1.0,
        config::Motion::Calm => 2.0,
        config::Motion::Bouncy => 1.0,
    }
}

/// Use what Knead says about itself.
pub fn from_knead(window: &Files, all: &Value) {
    bread_ui::apply_knead!(window.global::<Theme>(), all);
    let still = all["spring"]["instant"] == true;
    let motion = serde_json::from_value(all["motion"].clone());
    let motion = motion.unwrap_or(config::Motion::Usual);
    let motion = if still { config::Motion::None } else { motion };
    let moves = window.global::<Motion>();
    moves.set_shell(pace(motion));
    moves.set_shell_bounces(motion == config::Motion::Bouncy);
    let theme = window.global::<Theme>();
    let pace = pace(motion);
    theme.set_motion((200.0 * pace) as i64);
    theme.set_fade((120.0 * pace) as i64);
    theme.set_bouncy(motion == config::Motion::Bouncy);
}

/// Where the colours of the wallpaper are kept.
pub fn palette() -> Option<PathBuf> {
    bread_ui::look::palette_path()
}

pub fn from_wallpaper(window: &Files) {
    let Some(all) = palette().and_then(|p| bread_ui::look::read_palette(&p)) else {
        return;
    };
    bread_ui::apply_wallpaper!(window.global::<Theme>(), all);
}

/// Follow Knead for as long as it runs. Returns false if it is not there.
pub fn follow(tell: impl Fn(Value) + Send + 'static) -> bool {
    bread_ui::look::listen_knead(tell)
}
