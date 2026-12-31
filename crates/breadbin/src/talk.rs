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
/// This is the cosine cutoff used by breadsearch 0.3.x, which did not send
/// score_kind.
const ALIKE: f64 = 0.55;

/// Common words carry no topic in a keyword query and make every file match.
const STOP_WORDS: &str = "about above after again against all also and any are as at \
be because been before being below between both but by can could did do does doing down \
during each few for from further had has have having he her here hers herself him himself \
his how i if in into is it its itself just me more most my myself no nor not now of off \
on once only or other our ours ourselves out over own same she should so some such than \
that the their theirs them themselves then there these they this those through to too \
under until up very was we were what when where which while who whom why will with \
would you your yours yourself yourselves";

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

#[derive(Debug)]
struct Found {
    hits: Vec<(PathBuf, f64)>,
    /// breadsearch 0.4.0 fuses its keyword and semantic lists with RRF.
    rrf: bool,
}

/// Files that breadsearch finds by what they are about, the best first, with
/// how well each fits. It can name a file several times.
fn hits(query: &str) -> Result<Found, String> {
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
    parse_hits(&reply)
}

fn parse_hits(reply: &Value) -> Result<Found, String> {
    let Some(all) = reply["hits"].as_array() else {
        let why = reply["message"].as_str().unwrap_or("it did not work");
        return Err(format!("breadsearch: {why}"));
    };
    let hit = |hit: &Value| {
        let path = PathBuf::from(hit["path"].as_str()?);
        Some((path, hit["score"].as_f64().unwrap_or_default()))
    };
    Ok(Found {
        hits: all.iter().filter_map(hit).collect(),
        rrf: reply["score_kind"] == "rrf",
    })
}

pub fn by_meaning(query: &str, below: &Path) -> Vec<PathBuf> {
    let all = hits(query)
        .map(|found| found.hits)
        .unwrap_or_default()
        .into_iter();
    all.map(|(path, _)| path)
        .filter(|p| p.starts_with(below))
        .collect()
}

/// Topic-bearing terms for breadsearch. Its lexical side matches any term,
/// so common words make every file in the corpus match.
fn search_terms(text: &str) -> String {
    let mut terms = Vec::new();
    for word in text.split_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        if word.len() < 3 {
            continue;
        }
        let lower = word.to_ascii_lowercase();
        if STOP_WORDS.split_whitespace().any(|stop| stop == lower) {
            continue;
        }
        terms.push(word);
        if terms.len() == 16 {
            break;
        }
    }
    if terms.is_empty() {
        return text
            .split_whitespace()
            .take(16)
            .collect::<Vec<_>>()
            .join(" ");
    }
    terms.join(" ")
}

fn related_within(found: &Found, path: &Path) -> Vec<PathBuf> {
    // RRF adds 1/(k+rank) for each list a hit appears in. In hybrid mode a
    // single list gives at most 1/k, while appearing in both the keyword and
    // semantic lists gives more. The queried file itself is first in both and
    // scores 2/k, so half its score is the single-list ceiling. Require a
    // margin above that for rounding, accepting both-list hits up to about
    // rank 50 (61/(61+50) = 0.55).
    let cutoff = if found.rrf {
        found
            .hits
            .iter()
            .map(|(_, score)| *score)
            .fold(0.0, f64::max)
            * 0.55
    } else {
        ALIKE
    };
    let mut found_paths = Vec::new();
    for (other, score) in &found.hits {
        let alike = if found.rrf {
            *score > cutoff
        } else {
            *score >= cutoff
        };
        if alike && other != path && !found_paths.contains(other) {
            found_paths.push(other.clone());
        }
    }
    found_paths
}

/// Files that are about the same as this one.
pub fn related(path: &Path) -> Result<Vec<PathBuf>, String> {
    let text = crate::peek::words(path).ok_or("There is no text in it to compare")?;
    let query = search_terms(&text);
    let found = hits(&query)?;
    Ok(related_within(&found, path))
}

/// Answer something that is asked on another thread.
pub fn reply_to(work: impl FnOnce(std::sync::mpsc::Sender<Value>)) -> Receiver<Value> {
    let (to, from) = channel();
    work(to);
    from
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rrf_needs_both_lists() {
        let reply = json!({
            "type": "hits",
            "mode": "hybrid",
            "score_kind": "rrf",
            "hits": [
                {"path": "/notes/tomatoes.md", "score": 0.03278688},
                {"path": "/notes/basil.md", "score": 0.03225806},
                {"path": "/notes/soil.md", "score": 0.03174603},
                {"path": "/notes/chess.md", "score": 0.015625},
                {"path": "/notes/quantum.md", "score": 0.01639344262295082}
            ]
        });
        let found = parse_hits(&reply).unwrap();
        assert!(found.rrf);
        assert_eq!(
            related_within(&found, Path::new("/notes/tomatoes.md")),
            vec![
                PathBuf::from("/notes/basil.md"),
                PathBuf::from("/notes/soil.md"),
            ]
        );
    }

    #[test]
    fn old_cosine_keeps_the_threshold() {
        let reply = json!({
            "type": "hits",
            "hits": [
                {"path": "/notes/tomatoes.md", "score": 0.99},
                {"path": "/notes/basil.md", "score": 0.72},
                {"path": "/notes/edge.md", "score": 0.55},
                {"path": "/notes/chess.md", "score": 0.54}
            ]
        });
        let found = parse_hits(&reply).unwrap();
        assert!(!found.rrf);
        assert_eq!(
            related_within(&found, Path::new("/notes/tomatoes.md")),
            vec![
                PathBuf::from("/notes/basil.md"),
                PathBuf::from("/notes/edge.md"),
            ]
        );
    }

    #[test]
    fn query_skips_common_words() {
        let text = "The tomatoes are in the garden and the basil is also in the garden.";
        assert_eq!(search_terms(text), "tomatoes garden basil garden");
        assert_eq!(search_terms("in and of the"), "in and of the");
    }
}
