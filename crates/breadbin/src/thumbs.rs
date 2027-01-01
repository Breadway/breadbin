//! Small pictures of files, shared with other programs as freedesktop.org
//! describes it.

use std::{
    cell::Cell,
    env,
    fs::{self, File},
    io::{BufReader, BufWriter},
    panic::{UnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use breadbin_core::{disk, names};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};

const SIZE: u32 = 256;
/// Bigger pictures are not worth the wait.
const MOST: u64 = 150 << 20;

type Waiting = Arc<(Mutex<Vec<(PathBuf, u64)>>, Condvar)>;

pub struct Thumbs {
    waiting: Waiting,
}

thread_local! {
    static TRYING: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is in [`attempt`], where a panic is not a crash.
pub fn is_trying() -> bool {
    TRYING.get()
}

/// Run something that a broken file may make panic.
pub fn attempt<T>(work: impl FnOnce() -> Option<T> + UnwindSafe) -> Option<T> {
    TRYING.set(true);
    let made = catch_unwind(work);
    TRYING.set(false);
    made.ok().flatten()
}

pub fn can(ending: &str) -> bool {
    kind(ending).is_some()
}

enum Kind {
    Picture,
    Video,
    Pdf,
}

fn kind(ending: &str) -> Option<Kind> {
    Some(match ending {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" => Kind::Picture,
        "mp4" | "mkv" | "webm" | "mov" | "avi" => Kind::Video,
        "pdf" => Kind::Pdf,
        _ => return None,
    })
}

pub fn seconds(time: Option<SystemTime>) -> u64 {
    let since = time.and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |d| d.as_secs())
}

impl Thumbs {
    pub fn new(tell: impl Fn(PathBuf, Option<RgbaImage>) + Clone + Send + 'static) -> Self {
        let waiting = Waiting::default();
        for _ in 0..3 {
            let (waiting, tell) = (waiting.clone(), tell.clone());
            thread::spawn(move || {
                loop {
                    let (path, changed) = {
                        let (all, more) = &*waiting;
                        let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
                        loop {
                            // What was asked for last is what is being looked at.
                            match all.pop() {
                                Some(one) => break one,
                                None => {
                                    all = more.wait(all).unwrap_or_else(PoisonError::into_inner)
                                }
                            }
                        }
                    };
                    // A broken picture must not end this for all others.
                    let made = attempt(|| thumb(&path, changed));
                    tell(path, made);
                }
            });
        }
        Self { waiting }
    }

    pub fn ask(&self, path: PathBuf, changed: u64) {
        let (all, more) = &*self.waiting;
        all.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((path, changed));
        more.notify_one();
    }

    pub fn forget(&self) {
        let all = self.waiting.0.lock();
        all.unwrap_or_else(PoisonError::into_inner).clear();
    }
}

fn cache() -> Option<PathBuf> {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let cache = absolute("XDG_CACHE_HOME").or_else(|| Some(absolute("HOME")?.join(".cache")))?;
    Some(cache.join("thumbnails"))
}

fn thumb(path: &Path, changed: u64) -> Option<RgbaImage> {
    let cache = cache()?;
    let uri = names::to_uri(path);
    let name = format!("{:x}.png", md5::compute(&uri));
    let known = ["large", "x-large", "xx-large"].map(|size| cache.join(size).join(&name));
    if let Some(known) = known.iter().find(|k| is_current(k, changed)) {
        return Some(shrink(image::open(known).ok()?, SIZE).into_rgba8());
    }
    let made = make(path, SIZE)?;
    if !path.starts_with(&cache) {
        let _ = keep(&made, &cache.join("large"), &name, &uri, changed);
    }
    Some(made)
}

/// Never bigger than it was.
fn shrink(picture: DynamicImage, size: u32) -> DynamicImage {
    if picture.width() <= size && picture.height() <= size {
        return picture;
    }
    picture.thumbnail(size, size)
}

/// A picture of a file, with sides of at most this.
pub fn make(path: &Path, size: u32) -> Option<RgbaImage> {
    let ending = path.extension()?.to_string_lossy().to_lowercase();
    let made = match kind(&ending)? {
        Kind::Picture => picture(path, size)?,
        Kind::Video => {
            // The first moment is often black, but a short one has no other.
            from_program(still(path, size, "1")).or_else(|| from_program(still(path, size, "0")))?
        }
        Kind::Pdf => {
            let mut pdf = limited("pdftoppm");
            pdf.args(["-png", "-singlefile", "-scale-to", &size.to_string()])
                .arg(path);
            from_program(pdf)?
        }
    };
    Some(shrink(made, size).into_rgba8())
}

fn is_current(path: &Path, changed: u64) -> bool {
    let read = || {
        let file = BufReader::new(File::open(path).ok()?);
        let reader = png::Decoder::new(file).read_info().ok()?;
        let texts = &reader.info().uncompressed_latin1_text;
        let time = texts.iter().find(|t| t.keyword == "Thumb::MTime")?;
        Some(time.text == changed.to_string())
    };
    read() == Some(true)
}

fn picture(path: &Path, size: u32) -> Option<DynamicImage> {
    if path.metadata().ok()?.len() > MOST {
        return None;
    }
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let turned = decoder.orientation().ok()?;
    let mut picture = shrink(DynamicImage::from_decoder(decoder).ok()?, size);
    picture.apply_orientation(turned);
    Some(picture)
}

/// The picture in a video at this second.
fn still(path: &Path, size: u32, second: &str) -> Command {
    // Said to be a file, so that a name cannot mean anything else.
    let mut name = std::ffi::OsString::from("file:");
    name.push(path);
    let size =
        format!("scale='min({size},iw)':'min({size},ih)':force_original_aspect_ratio=decrease");
    let mut ffmpeg = limited("ffmpeg");
    ffmpeg.args(["-v", "error", "-nostdin", "-ss", second, "-i"]);
    ffmpeg.arg(name).args(["-frames:v", "1", "-vf", &size]);
    ffmpeg.args(["-f", "image2pipe", "-c:v", "png", "-"]);
    ffmpeg
}

pub fn limited(program: &str) -> Command {
    let mut command = Command::new("timeout");
    command.args(["10", "nice", program]);
    command
}

fn from_program(mut command: Command) -> Option<DynamicImage> {
    let out = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    image::load_from_memory(&out.stdout).ok()
}

/// Share it with other programs, under its name only once it is whole.
fn keep(picture: &RgbaImage, folder: &Path, name: &str, uri: &str, changed: u64) -> Option<()> {
    fs::create_dir_all(folder).ok()?;
    let part = disk::part_in(folder);
    let written = (|| {
        use std::os::unix::fs::OpenOptionsExt;
        let mut new = fs::OpenOptions::new();
        let file = new
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part)
            .ok()?;
        let mut out = png::Encoder::new(BufWriter::new(file), picture.width(), picture.height());
        out.set_color(png::ColorType::Rgba);
        out.set_depth(png::BitDepth::Eight);
        out.add_text_chunk("Thumb::URI".into(), uri.into()).ok()?;
        out.add_text_chunk("Thumb::MTime".into(), changed.to_string())
            .ok()?;
        let mut out = out.write_header().ok()?;
        out.write_image_data(picture).ok()?;
        out.finish().ok()?;
        fs::rename(&part, folder.join(name)).ok()
    })();
    if written.is_none() {
        disk::discard(&part);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_ends_only_the_attempt() {
        assert_eq!(attempt(|| Some(is_trying())), Some(true));
        assert_eq!(attempt::<()>(|| panic!("broken")), None);
        assert!(!is_trying());
    }
}
