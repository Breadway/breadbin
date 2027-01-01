//! Makes breadbin the window that other programs choose files with, or not.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
};

const PORTAL: &str = include_str!("../../../data/breadbin.portal");
const SERVICE: &str =
    include_str!("../../../data/org.freedesktop.impl.portal.desktop.breadbin.service");
const KEY: &str = "org.freedesktop.impl.portal.FileChooser";
const DESKTOPS: [&str; 2] = ["knead", "hyprland"];

struct Places {
    config: PathBuf,
    data: PathBuf,
}

impl Places {
    fn new() -> io::Result<Self> {
        let absolute = |name| {
            env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = absolute("HOME").ok_or(io::ErrorKind::NotFound)?;
        Ok(Self {
            config: absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            data: absolute("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")),
        })
    }

    fn portal(&self) -> PathBuf {
        self.data.join("xdg-desktop-portal/portals/breadbin.portal")
    }

    fn service(&self) -> PathBuf {
        self.data
            .join("dbus-1/services/org.freedesktop.impl.portal.desktop.breadbin.service")
    }

    fn choice(&self, desktop: &str) -> PathBuf {
        self.config
            .join(format!("xdg-desktop-portal/{desktop}-portals.conf"))
    }
}

/// Only the first file that is found counts, so one for the user has to say
/// what the one of the system says too.
fn known(own: &Path, desktop: &str) -> io::Result<String> {
    let name = format!("xdg-desktop-portal/{desktop}-portals.conf");
    let system = ["/etc/xdg", "/etc", "/usr/local/share", "/usr/share"];
    let system = system.iter().map(|folder| Path::new(folder).join(&name));
    for path in std::iter::once(own.to_owned()).chain(system) {
        match fs::read_to_string(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            read => return read,
        }
    }
    Ok("[preferred]\ndefault=gtk\n".into())
}

fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (name, value) = line.split_once('=')?;
    (name.trim() == key).then_some(value.trim())
}

/// Put breadbin before what was there, or take it out again.
fn changed(text: &str, on: bool) -> String {
    let without = |list: &str| -> String {
        let others = list
            .split(';')
            .map(str::trim)
            .filter(|p| !p.is_empty() && !["breadbin", "none"].contains(p));
        others.collect::<Vec<_>>().join(";")
    };
    let line = |others: &str| {
        let mut all = without(others);
        if on {
            all = format!("breadbin;{all}");
        }
        // The portal takes "none" anywhere in the list as no picker at all.
        let all = all.trim_end_matches(';');
        format!("{KEY}={}", if all.is_empty() { "none" } else { all })
    };
    let usual = text
        .lines()
        .find_map(|l| value(l, "default"))
        .unwrap_or("gtk");
    let set = text.lines().any(|l| value(l, KEY).is_some());
    let mut lines = Vec::new();
    for old in text.lines() {
        match value(old, KEY) {
            Some(others) if without(others).is_empty() => lines.push(line(usual)),
            Some(others) => lines.push(line(others)),
            None => lines.push(old.to_owned()),
        }
        if !set && on && old.trim() == "[preferred]" {
            lines.push(line(usual));
        }
    }
    if on && !set && !text.lines().any(|l| l.trim() == "[preferred]") {
        lines.extend(["[preferred]".into(), line(usual)]);
    }
    lines.join("\n") + "\n"
}

/// Whole or not at all.
fn write(path: &Path, text: &str) -> io::Result<()> {
    // A link to a file kept elsewhere stays one.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    fs::create_dir_all(path.parent().unwrap_or(&path))?;
    let new = path.with_extension(format!("new-{}", std::process::id()));
    fs::write(&new, text)?;
    fs::rename(new, path)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub fn is_on() -> io::Result<bool> {
    let places = Places::new()?;
    let chosen = |desktop: &&str| {
        let text = known(&places.choice(desktop), desktop).unwrap_or_default();
        let mut lines = text.lines().filter_map(|l| value(l, KEY));
        lines.any(|l| l.split(';').next().map(str::trim) == Some("breadbin"))
    };
    Ok(DESKTOPS.iter().any(chosen))
}

pub fn set(on: bool) -> io::Result<()> {
    let places = Places::new()?;
    if on {
        // Its files first, so that it is never chosen without being there.
        let program = crate::program::current_exe()?;
        let program = program
            .to_str()
            .filter(|p| !p.contains([' ', '"', '\'', '\\']));
        let program = program
            .ok_or_else(|| io::Error::other("breadbin is in a folder with an unusual name"))?;
        write(
            &places.service(),
            &SERVICE.replace("/usr/bin/env breadbin", program),
        )?;
        write(&places.portal(), PORTAL)?;
    }
    for desktop in DESKTOPS {
        let path = places.choice(desktop);
        if on || path.exists() {
            let old = known(&path, desktop)?;
            let new = changed(&old, on);
            if new != old {
                write(&path, &new)?;
            }
        }
    }
    if !on {
        remove(&places.portal())?;
        remove(&places.service())?;
    }
    // Both read their files only when they start.
    let reload = || -> zbus::Result<()> {
        let bus = zbus::blocking::Connection::session()?;
        let name = Some("org.freedesktop.DBus");
        bus.call_method(name, "/org/freedesktop/DBus", name, "ReloadConfig", &())
            .map(drop)
    };
    let restart = ["--user", "try-restart", "xdg-desktop-portal.service"];
    let restarted = Command::new("systemctl").args(restart).status();
    if reload().is_err() || !restarted.is_ok_and(|s| s.success()) {
        eprintln!("breadbin: this counts from the next time you log in");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_old_picker_stays_as_the_second_choice() {
        let old = "# mine\n[preferred]\ndefault=hyprland;gtk\norg.freedesktop.impl.portal.FileChooser=kde\n";
        let on = changed(old, true);
        assert_eq!(on, old.replace("=kde", "=breadbin;kde"));
        assert_eq!(changed(&on, true), on);
        assert_eq!(changed(&on, false), old);

        let old = "[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.Secret=gnome-keyring\n";
        let on = changed(old, true);
        assert!(
            on.contains(&format!("[preferred]\n{KEY}=breadbin;gtk\ndefault=gtk\n")),
            "{on}"
        );
        assert!(changed(&on, false).contains(&format!("{KEY}=gtk\n")));
        assert_eq!(changed(old, false), old);
        let on = changed("[preferred]\ndefault=none\n", true);
        assert_eq!(on, format!("[preferred]\n{KEY}=breadbin\ndefault=none\n"));
        assert!(changed(&on, false).contains(&format!("{KEY}=none\n")));
        assert_eq!(
            changed("", true),
            format!("[preferred]\n{KEY}=breadbin;gtk\n")
        );
        assert_eq!(
            changed(&format!("[preferred]\n{KEY}=breadbin\n"), false),
            format!("[preferred]\n{KEY}=gtk\n")
        );
    }
}
