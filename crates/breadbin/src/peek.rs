//! What is in a file, for a quick look without opening it.

use std::{
    fs::{self, File},
    io::Read,
    path::Path,
    process::{Command, Stdio},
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

/// Enough of the text in a file to know what it is about.
pub fn words(path: &Path) -> Option<String> {
    const ENOUGH: usize = 2000;
    if !path.metadata().ok()?.is_file() {
        return None;
    }
    let ending = path.extension().unwrap_or_default().to_string_lossy();
    let inside = |name: &str| {
        let mut unpack = thumbs::limited("bsdtar");
        // Not a pattern, and never the name of a program.
        unpack.args(["-xOf"]).arg(std::path::absolute(path).ok()?);
        unpack.arg(name);
        Some(without_tags(&from_program(&mut unpack)?))
    };
    let text = match ending.to_lowercase().as_str() {
        "pdf" => {
            let mut pdf = thumbs::limited("pdftotext");
            pdf.args(["-l", "5"]).arg(std::path::absolute(path).ok()?);
            from_program(pdf.arg("-"))?
        }
        "docx" => inside("word/document.xml")?,
        "odt" => inside("content.xml")?,
        _ => match text(path)? {
            Peek::Text(text, _) => text,
            _ => return None,
        },
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    let text: String = words.join(" ").chars().take(ENOUGH).collect();
    (!text.is_empty()).then_some(text)
}

fn from_program(command: &mut Command) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = Vec::new();
    let read = child.stdout.take()?.take(MOST * 16).read_to_end(&mut out);
    // It may have more to say, which nobody wants.
    let _ = child.kill();
    let _ = child.wait();
    read.ok()?;
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn without_tags(xml: &str) -> String {
    let (mut out, mut inside) = (String::new(), false);
    for letter in xml.chars() {
        match letter {
            '<' => {
                inside = true;
                out.push(' ');
            }
            '>' => inside = false,
            _ if !inside => out.push(letter),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_what_a_file_is_about() {
        assert_eq!(without_tags("<a>one</a><b c=\"d\">two").trim(), "one  two");
        let dir = std::env::temp_dir().join(format!("breadbin-words-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("a.txt"),
            format!("a\n\n b {}", "c\n".repeat(900) + &"d ".repeat(400)),
        )
        .unwrap();
        let words_in = words(&dir.join("a.txt")).unwrap();
        assert!(
            words_in.starts_with("a b c c") && words_in.chars().count() == 2000,
            "{words_in}"
        );
        fs::write(dir.join("b.txt"), " \n").unwrap();
        fs::write(dir.join("c.pdf"), "no pdf").unwrap();
        for none in ["b.txt", "c.pdf", "none"] {
            assert_eq!(words(&dir.join(none)), None, "{none}");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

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
