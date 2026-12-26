//! Keys as they are written in the config file, such as `Ctrl+Shift+N`.

use breadbin_core::config::{Act, Config};
use slint::platform::Key;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    pub text: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

const NAMED: [(&str, Key); 14] = [
    ("return", Key::Return),
    ("escape", Key::Escape),
    ("tab", Key::Tab),
    ("backspace", Key::Backspace),
    ("delete", Key::Delete),
    ("insert", Key::Insert),
    ("space", Key::Space),
    ("left", Key::LeftArrow),
    ("right", Key::RightArrow),
    ("up", Key::UpArrow),
    ("down", Key::DownArrow),
    ("home", Key::Home),
    ("end", Key::End),
    ("menu", Key::Menu),
];

pub fn parse(written: &str) -> Result<Press, String> {
    let mut press = Press {
        text: String::new(),
        ctrl: false,
        alt: false,
        shift: false,
    };
    // The last + can be the key itself.
    let (before, last) = match written.strip_suffix("++") {
        Some(before) => (before, "+"),
        None => written.rsplit_once('+').unwrap_or(("", written)),
    };
    for part in before.split('+').filter(|p| !p.is_empty()) {
        match part.trim().to_lowercase().as_str() {
            "ctrl" => press.ctrl = true,
            "alt" => press.alt = true,
            "shift" => press.shift = true,
            other => {
                return Err(format!(
                    "keys: {other} in {written} is not Ctrl, Alt or Shift"
                ));
            }
        }
    }
    let last = last.trim().to_lowercase();
    let number = last.strip_prefix('f').and_then(|n| n.parse::<u32>().ok());
    press.text = if let Some((_, key)) = NAMED.iter().find(|(name, _)| *name == last) {
        char::from(*key).to_string()
    } else if let Some(n) = number.filter(|n| (1..=24).contains(n)) {
        let first = u32::from(char::from(Key::F1));
        char::from_u32(first + n - 1)
            .unwrap_or_default()
            .to_string()
    } else if last.chars().count() == 1 {
        last
    } else {
        return Err(format!("keys: there is no key called {last}"));
    };
    Ok(press)
}

pub fn all(config: &Config) -> Result<Vec<(Press, Act)>, String> {
    let keys = config.all_keys().into_iter();
    keys.map(|(act, key)| Ok((parse(&key)?, act))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read() {
        let press = parse("Ctrl+Shift+N").unwrap();
        assert!(press.ctrl && press.shift && !press.alt && press.text == "n");
        assert_eq!(parse("Ctrl++").unwrap().text, "+");
        assert_eq!(parse("F5").unwrap().text, char::from(Key::F5).to_string());
        assert_eq!(parse("f").unwrap().text, "f");
        assert!(parse("Super+A").is_err() && parse("Ctrl+Nothing").is_err());
        assert!(all(&Config::default()).is_ok());
    }
}
