//! A socket for scripts, and events for breadd.

use std::{
    env, fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, channel},
    },
    thread,
    time::Duration,
};

use serde_json::{Value, json};

/// A longer request is not read to its end.
const MOST: u64 = 4 << 20;

/// Files about something else entirely are at about 0.5.
const ALIKE: f64 = 0.55;

/// Whoever listens for events.
static LISTENERS: Mutex<Vec<UnixStream>> = Mutex::new(Vec::new());

fn folder() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?).join("breadbin"))
}

fn own() -> Option<PathBuf> {
    Some(folder()?.join(format!("{}.sock", std::process::id())))
}

/// Listen on this window's own socket. `answer` is asked on another thread.
pub fn listen(
    answer: impl Fn(Value) -> Receiver<Value> + Clone + Send + 'static,
) -> io::Result<()> {
    let none = || io::Error::from(io::ErrorKind::NotFound);
    let (folder, path) = (folder().ok_or_else(none)?, own().ok_or_else(none)?);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    // From a window that crashed and had this number before.
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let answer = answer.clone();
            thread::spawn(move || serve(stream, answer));
        }
    });
    Ok(())
}

pub fn hang_up() {
    if let Some(path) = own() {
        let _ = fs::remove_file(path);
    }
}

fn serve(stream: UnixStream, answer: impl Fn(Value) -> Receiver<Value>) -> Option<()> {
    let mut lines = BufReader::new(stream.try_clone().ok()?);
    loop {
        let mut line = String::new();
        if lines.by_ref().take(MOST).read_line(&mut line).ok()? == 0 {
            return None;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Err(error) => json!({ "ok": false, "error": format!("not understood: {error}") }),
            Ok(request) if request["request"] == "subscribe" => {
                let copy = stream.try_clone().ok()?;
                // One that never reads is dropped, not waited for.
                copy.set_write_timeout(Some(Duration::from_millis(200)))
                    .ok()?;
                let mut all = LISTENERS.lock().unwrap_or_else(PoisonError::into_inner);
                writeln!(&stream, "{}", json!({ "ok": true })).ok()?;
                all.push(copy);
                continue;
            }
            Ok(request) => {
                let reply = answer(request).recv_timeout(Duration::from_secs(10));
                reply.unwrap_or_else(
                    |_| json!({ "ok": false, "error": "the window does not answer" }),
                )
            }
        };
        writeln!(&stream, "{reply}").ok()?;
    }
}

/// `breadbin msg`: ask the newest window, or the one with this number.
pub fn ask(request: &str, window: Option<&str>) -> Result<Value, String> {
    let none = "no breadbin window is open";
    let folder = folder().ok_or("XDG_RUNTIME_DIR is not set")?;
    let mut all: Vec<PathBuf> = match window {
        Some(window) => vec![folder.join(format!("{window}.sock"))],
        None => {
            let all = fs::read_dir(&folder).into_iter().flatten().flatten();
            all.map(|e| e.path()).collect()
        }
    };
    all.sort_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
    while let Some(path) = all.pop() {
        let Ok(mut stream) = UnixStream::connect(&path) else {
            // Its window crashed.
            if window.is_none() {
                let _ = fs::remove_file(&path);
            }
            continue;
        };
        writeln!(stream, "{}", request.replace('\n', " ")).map_err(|e| e.to_string())?;
        let mut lines = BufReader::new(stream).lines();
        let first = lines.next().ok_or(none)?.map_err(|e| e.to_string())?;
        let first: Value = serde_json::from_str(&first).map_err(|e| e.to_string())?;
        if first["ok"] == true && request.contains("\"subscribe\"") {
            for line in lines.map_while(Result::ok) {
                println!("{line}");
            }
        }
        return Ok(first);
    }
    Err(none.into())
}

fn breadd() -> PathBuf {
    let absolute = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let home = absolute("HOME").unwrap_or_default();
    let config = absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
    let set = || {
        let text = fs::read_to_string(config.join("bread/breadd.toml")).ok()?;
        let all: toml::Table = text.parse().ok()?;
        let path = all.get("daemon")?.get("socket_path")?.as_str()?;
        Some(match path.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(path),
        })
    };
    let usual = || {
        absolute("XDG_RUNTIME_DIR")
            .unwrap_or("/tmp".into())
            .join("bread/breadd.sock")
    };
    set()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(usual)
}

static QUIET: AtomicBool = AtomicBool::new(false);

/// From now on, tell nobody what happens.
pub fn be_quiet() {
    QUIET.store(true, Relaxed);
}

/// Say what happened, to whoever listens here and to breadd. Never waits, and
/// nothing is lost if breadd is not there.
pub fn tell(event: &str, data: Value) {
    if QUIET.load(Relaxed) {
        return;
    }
    let event = format!("bread.bin.{event}");
    thread::spawn(move || {
        let line = json!({ "event": event, "data": data }).to_string();
        let mut all = LISTENERS.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|stream| writeln!(&*stream, "{line}").is_ok());
        drop(all);
        let say = || -> io::Result<()> {
            let mut stream = UnixStream::connect(breadd())?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let params = json!({ "source": "bin", "kind": event, "data": data });
            writeln!(
                stream,
                "{}",
                json!({ "id": "1", "method": "emit", "params": params })
            )?;
            BufReader::new(stream)
                .read_line(&mut String::new())
                .map(drop)
        };
        let _ = say();
    });
}

fn breadsearch() -> io::Result<UnixStream> {
    let folder = env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
    UnixStream::connect(PathBuf::from(folder).join("breadmill.sock"))
}

pub fn has_breadsearch() -> bool {
    breadsearch().is_ok()
}

/// Files that breadsearch finds by what they are about, the best first, with
/// how well each fits. It can name a file several times.
fn hits(query: &str) -> Result<Vec<(PathBuf, f64)>, String> {
    let ask = || -> io::Result<String> {
        let mut stream = breadsearch()?;
        stream.set_read_timeout(Some(Duration::from_secs(8)))?;
        let query = json!({ "type": "query", "query": query, "limit": 30 });
        writeln!(stream, "{query}")?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        Ok(line)
    };
    let reply = ask().map_err(|_| "breadsearch does not answer")?;
    let reply: Value = serde_json::from_str(&reply)
        .map_err(|_| "breadsearch gave no answer, it may be too old")?;
    let Some(all) = reply["hits"].as_array() else {
        let why = reply["message"].as_str().unwrap_or("it did not work");
        return Err(format!("breadsearch: {why}"));
    };
    let hit = |hit: &Value| {
        let path = PathBuf::from(hit["path"].as_str()?);
        Some((path, hit["score"].as_f64().unwrap_or_default()))
    };
    Ok(all.iter().filter_map(hit).collect())
}

pub fn by_meaning(query: &str, below: &Path) -> Vec<PathBuf> {
    let all = hits(query).unwrap_or_default().into_iter();
    all.map(|(path, _)| path)
        .filter(|p| p.starts_with(below))
        .collect()
}

/// Files that are about the same as this one.
pub fn related(path: &Path) -> Result<Vec<PathBuf>, String> {
    let text = crate::peek::words(path).ok_or("There is no text in it to compare")?;
    let mut found = Vec::new();
    for (other, score) in hits(&text)? {
        if score >= ALIKE && other != path && !found.contains(&other) {
            found.push(other);
        }
    }
    Ok(found)
}

/// Answer something that is asked on another thread.
pub fn reply_to(work: impl FnOnce(std::sync::mpsc::Sender<Value>)) -> Receiver<Value> {
    let (to, from) = channel();
    work(to);
    from
}
