//! What is in a file, for a quick look without opening it.

use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

use image::RgbaImage;

use crate::thumbs;

/// The longest side of a picture.
const SIZE: u32 = 1600;
/// Text after this is left out.
const MOST: u64 = 64 << 10;
const LINES: usize = 1000;
/// Longer lines, as in files made by programs, are cut.
const LONG: usize = 1000;

pub enum Peek {
    Picture(RgbaImage),
    /// The start of it, and whether there is more.
    Text(String, bool),
    /// How many things are in a folder.
    Folder(usize),
    /// Nothing that can be shown.
    Other,
}

/// This can take a while, so not on the window's thread.
pub fn read(path: &Path) -> Peek {
    let Ok(found) = path.metadata() else {
        return Peek::Other;
    };
    if found.is_dir() {
        return fs::read_dir(path).map_or(Peek::Other, |all| Peek::Folder(all.count()));
    }
    // Reading anything else, such as a pipe, could wait for ever.
    if !found.is_file() {
        return Peek::Other;
    }
    let ending = path.extension().unwrap_or_default();
    if thumbs::can(&ending.to_string_lossy().to_lowercase()) {
        // A broken picture must not end more than itself.
        let made = std::panic::catch_unwind(|| thumbs::make(path, SIZE));
        return made.ok().flatten().map_or(Peek::Other, Peek::Picture);
    }
    text(path).unwrap_or(Peek::Other)
}

fn text(path: &Path) -> Option<Peek> {
    let mut start = Vec::new();
    let mut file = File::open(path).ok()?.take(MOST + 1);
    file.read_to_end(&mut start).ok()?;
    let mut more = start.len() as u64 > MOST;
    start.truncate(MOST as usize);
    if start.contains(&0) {
        return None;
    }
    let text = match std::str::from_utf8(&start) {
        Ok(text) => text,
        // A letter that was cut in two at the end is no mistake.
        Err(e) if more && e.error_len().is_none() => {
            std::str::from_utf8(&start[..e.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    more |= text.lines().nth(LINES).is_some();
    let line = |line: &str| match line.char_indices().nth(LONG) {
        Some((end, _)) => format!("{}\u{2026}", &line[..end]),
        None => line.to_owned(),
    };
    let lines: Vec<String> = text.lines().take(LINES).map(line).collect();
    Some(Peek::Text(lines.join("\n").replace('\t', "    "), more))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_text_is_text() {
        let dir = std::env::temp_dir().join(format!("breadbin-peek-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let read_as = |bytes: &[u8]| {
            fs::write(dir.join("file"), bytes).unwrap();
            read(&dir.join("file"))
        };
        assert!(matches!(read_as(b"a\n\tb"), Peek::Text(t, false) if t == "a\n    b"));
        assert!(matches!(read_as(b""), Peek::Text(t, false) if t.is_empty()));
        assert!(matches!(read_as(b"a\0b"), Peek::Other));
        assert!(matches!(read_as(&[0xff, 0xfe, b'a']), Peek::Other));
        // Two bytes each, and one before them, so that the end cuts one in two.
        let long = format!("a{}", "\u{e9}".repeat(MOST as usize));
        assert!(
            matches!(read_as(long.as_bytes()), Peek::Text(t, true) if t.chars().count() == LONG + 1)
        );
        let many = "x\n".repeat(LINES + 5);
        assert!(
            matches!(read_as(many.as_bytes()), Peek::Text(t, true) if t.lines().count() == LINES)
        );
        assert!(matches!(read(&dir), Peek::Folder(1)));
        assert!(matches!(read(&dir.join("none")), Peek::Other));
        fs::remove_dir_all(&dir).unwrap();
    }
}
