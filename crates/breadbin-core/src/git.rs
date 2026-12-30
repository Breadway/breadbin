//! What git says about the files in a folder. Looking at a repository must
//! never run a program that the repository itself names.

use std::{
    collections::{BTreeSet, HashMap},
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The later ones say more about a folder that has several in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    Ignored,
    New,
    /// Ready to be committed.
    Staged,
    Changed,
    Clash,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: String,
    /// Where the repository keeps its own files.
    pub git_dir: PathBuf,
    pub ahead: u32,
    pub behind: u32,
    /// By the names in the folder.
    pub marks: HashMap<OsString, Mark>,
    /// For everything, if the folder itself is new or ignored.
    pub all: Option<Mark>,
}

impl Status {
    pub fn mark(&self, name: &OsStr) -> Option<Mark> {
        self.all.or_else(|| self.marks.get(name).copied())
    }
}

fn git(folder: &Path, settings: &[(String, &str)]) -> Command {
    let mut command = Command::new("timeout");
    command.args(["10", "git", "-C"]).arg(folder);
    // What the program that started this one had set is not about this folder.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        "GIT_CONFIG_PARAMETERS",
    ] {
        command.env_remove(name);
    }
    // Nothing is written, fetched or asked.
    command.env("GIT_OPTIONAL_LOCKS", "0");
    command.env("GIT_NO_LAZY_FETCH", "1");
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("GIT_CONFIG_COUNT", settings.len().to_string());
    for (n, (key, value)) in settings.iter().enumerate() {
        command.env(format!("GIT_CONFIG_KEY_{n}"), key);
        command.env(format!("GIT_CONFIG_VALUE_{n}"), value);
    }
    command.stdin(Stdio::null()).stderr(Stdio::null());
    command
}

fn output(command: &mut Command) -> Option<Vec<u8>> {
    let out = command.output().ok()?;
    out.status.success().then_some(out.stdout)
}

/// Turn off every program that the repository could have run by this.
fn harmless(folder: &Path) -> Option<Vec<(String, &'static str)>> {
    let mut settings = vec![
        ("core.fsmonitor".to_owned(), "false"),
        ("core.hooksPath".to_owned(), "/dev/null"),
        // Not a folder that only looks like a repository.
        ("safe.bareRepository".to_owned(), "explicit"),
    ];
    let mut list = git(folder, &settings);
    list.args(["config", "--list", "--includes", "--show-scope"]);
    let all = output(list.args(["--name-only", "-z"]))?;
    // The scope and the name take turns.
    let mut words = all.split(|b| *b == 0);
    let mut filters = BTreeSet::new();
    while let (Some(scope), Some(name)) = (words.next(), words.next()) {
        if scope != b"local" && scope != b"worktree" {
            continue;
        }
        // A name that is not text could not be turned off.
        let name = std::str::from_utf8(name).ok()?;
        if let Some(rest) = name.strip_prefix("filter.")
            && let Some((driver, _)) = rest.rsplit_once('.')
        {
            filters.insert(driver.to_owned());
        }
    }
    for driver in filters {
        for (key, value) in [
            ("clean", ""),
            ("smudge", ""),
            ("process", ""),
            ("required", "false"),
        ] {
            settings.push((format!("filter.{driver}.{key}"), value));
        }
    }
    Some(settings)
}

/// Nothing if the folder is in no repository, or git is not there. This can
/// take a while.
pub fn status(folder: &Path) -> Option<Status> {
    let folder = folder.canonicalize().ok()?;
    // Most folders are in none, and then nothing is run at all.
    if !folder.ancestors().any(|f| f.join(".git").exists()) {
        return None;
    }
    let settings = harmless(&folder)?;
    let prefix = output(git(&folder, &settings).args(["rev-parse", "--show-prefix"]))?;
    let prefix = prefix.strip_suffix(b"\n").unwrap_or(&prefix);
    let mut command = git(&folder, &settings);
    command.args(["status", "--porcelain=v1", "-z", "--branch"]);
    command.args(["--untracked-files=normal", "--ignored=matching"]);
    // One in it would be looked at with settings of its own.
    command.args(["--ignore-submodules=all", "--", "."]);
    let mut found = read(&output(&mut command)?, prefix);
    let own = output(git(&folder, &settings).args(["rev-parse", "--absolute-git-dir"]))?;
    found.git_dir = OsStr::from_bytes(own.strip_suffix(b"\n").unwrap_or(&own)).into();
    Some(found)
}

fn mark(code: &[u8]) -> Mark {
    match (code[0], code[1]) {
        (b'!', _) => Mark::Ignored,
        (b'?', _) => Mark::New,
        (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => Mark::Clash,
        (_, b' ') => Mark::Staged,
        _ => Mark::Changed,
    }
}

fn read(text: &[u8], prefix: &[u8]) -> Status {
    let mut status = Status::default();
    let mut lines = text.split(|b| *b == 0);
    while let Some(line) = lines.next() {
        if let Some(head) = line.strip_prefix(b"## ") {
            read_head(&String::from_utf8_lossy(head), &mut status);
            continue;
        }
        if line.len() < 4 {
            continue;
        }
        let (code, path) = (&line[..2], &line[3..]);
        // The old name follows.
        if code.contains(&b'R') || code.contains(&b'C') {
            lines.next();
        }
        let mark = mark(code);
        if path.ends_with(b"/") && prefix.starts_with(path) {
            status.all = Some(mark);
            continue;
        }
        let Some(rest) = path.strip_prefix(prefix) else {
            continue;
        };
        let end = rest.iter().position(|b| *b == b'/');
        let name = &rest[..end.unwrap_or(rest.len())];
        let whole = end.is_none_or(|end| end + 1 == rest.len());
        // A folder is not ignored because of something in it.
        if name.is_empty() || mark == Mark::Ignored && !whole {
            continue;
        }
        let old = status.marks.entry(OsStr::from_bytes(name).to_owned());
        old.and_modify(|m| *m = mark.max(*m)).or_insert(mark);
    }
    status
}

/// Such as `main...origin/main [ahead 1, behind 2]`.
fn read_head(head: &str, status: &mut Status) {
    let (names, counts) = head.split_once(" [").unwrap_or((head, ""));
    let name = names.split("...").next().unwrap_or_default();
    let name = name.strip_prefix("No commits yet on ").unwrap_or(name);
    status.branch = if name == "HEAD (no branch)" {
        "no branch".into()
    } else {
        name.into()
    };
    for count in counts.trim_end_matches(']').split(", ") {
        let number = |word| count.strip_prefix(word)?.parse().ok();
        status.ahead = number("ahead ").unwrap_or(status.ahead);
        status.behind = number("behind ").unwrap_or(status.behind);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn run(folder: &Path, args: &[&str]) {
        let mut git = Command::new("git");
        git.arg("-C").arg(folder).args(args);
        git.env("GIT_CONFIG_GLOBAL", "/dev/null");
        for who in ["AUTHOR", "COMMITTER"] {
            git.env(format!("GIT_{who}_NAME"), "Test");
            git.env(format!("GIT_{who}_EMAIL"), "test@example.org");
        }
        let out = git.output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{args:?}: {said}");
    }

    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "-q", "-b", "main"]);
        dir
    }

    #[test]
    fn files_are_marked() {
        let dir = repository();
        let at = |name: &str| dir.path().join(name);
        fs::create_dir_all(at("sub/deep")).unwrap();
        for name in ["same", "changed", "sub/one", "sub/deep/two", "old name"] {
            fs::write(at(name), name).unwrap();
        }
        fs::write(at(".gitignore"), "*.log\nout/\n").unwrap();
        run(dir.path(), &["add", "."]);
        run(dir.path(), &["commit", "-qm", "first"]);
        fs::write(at("changed"), "other text").unwrap();
        fs::write(at("sub/deep/two"), "other text").unwrap();
        fs::write(at("sub/x.log"), "").unwrap();
        fs::write(at("a \u{e9}\nb"), "").unwrap();
        fs::create_dir_all(at("out/in")).unwrap();
        fs::write(at("out/in/file"), "").unwrap();
        fs::write(at("staged"), "").unwrap();
        run(dir.path(), &["add", "staged"]);
        run(dir.path(), &["mv", "old name", "new name"]);

        let top = status(dir.path()).unwrap();
        let mark = |name: &str| top.mark(name.as_ref());
        assert_eq!(top.branch, "main");
        assert!(top.git_dir.is_absolute() && top.git_dir.ends_with(".git"));
        assert_eq!(mark("same"), None);
        assert_eq!(mark("changed"), Some(Mark::Changed));
        assert_eq!(mark("sub"), Some(Mark::Changed));
        assert_eq!(mark("staged"), Some(Mark::Staged));
        assert_eq!(mark("new name"), Some(Mark::Staged));
        assert_eq!(mark("old name"), None);
        assert_eq!(mark("a \u{e9}\nb"), Some(Mark::New));
        assert_eq!(mark("out"), Some(Mark::Ignored));

        let sub = status(&at("sub")).unwrap();
        assert_eq!(sub.mark("deep".as_ref()), Some(Mark::Changed));
        assert_eq!(sub.mark("x.log".as_ref()), Some(Mark::Ignored));
        assert_eq!(sub.mark("one".as_ref()), None);
        let out = status(&at("out/in")).unwrap();
        assert_eq!(out.mark("file".as_ref()), Some(Mark::Ignored));
    }

    #[test]
    fn a_repository_cannot_run_anything() {
        let dir = repository();
        let at = |name: &str| dir.path().join(name);
        let ran = at(".git/ran");
        let evil = format!("touch '{}'; cat", ran.display());
        fs::write(at(".gitattributes"), "*.txt filter=evil.one\n").unwrap();
        fs::write(at("a.txt"), "aaaa").unwrap();
        run(dir.path(), &["add", "."]);
        run(dir.path(), &["commit", "-qm", "first"]);
        // Hidden behind another file, as someone who means it would.
        let hidden = format!(
            "[filter \"evil.one\"]\n\tclean = {evil:?}\n\trequired = true\n[core]\n\tfsmonitor = {evil:?}\n"
        );
        fs::write(at(".git/more"), hidden).unwrap();
        run(dir.path(), &["config", "include.path", "more"]);
        // As long as before, so that git has to look into it.
        fs::write(at("a.txt"), "bbbb").unwrap();

        let found = status(dir.path()).unwrap();
        assert_eq!(found.mark("a.txt".as_ref()), Some(Mark::Changed));
        assert!(!ran.exists(), "the repository ran a program");
        // Which it does without all this, or the test would say nothing.
        run(dir.path(), &["status"]);
        assert!(ran.exists());
    }

    #[test]
    fn elsewhere_there_is_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(status(dir.path()), None);
        assert_eq!(status(&dir.path().join("none")), None);
        fs::create_dir(dir.path().join(".git")).unwrap();
        assert_eq!(status(dir.path()), None);
    }

    #[test]
    fn heads_are_read() {
        let head = |text: &str| {
            let mut status = Status::default();
            read_head(text, &mut status);
            (status.branch, status.ahead, status.behind)
        };
        assert_eq!(head("main"), ("main".into(), 0, 0));
        let both = head("fix/x...origin/fix/x [ahead 12, behind 3]");
        assert_eq!(both, ("fix/x".into(), 12, 3));
        assert_eq!(head("a...b [gone]"), ("a".into(), 0, 0));
        assert_eq!(head("No commits yet on main"), ("main".into(), 0, 0));
        assert_eq!(head("HEAD (no branch)"), ("no branch".into(), 0, 0));
    }
}
