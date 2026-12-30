//! Opening and making archives, with libarchive's `bsdtar`.

use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, Permissions},
    io::{self, Read},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use crate::{
    disk::{self, discard, look, part_in, refuse, rename_new},
    names,
    undo::Step,
};

const ENDINGS: [&str; 17] = [
    "zip", "7z", "rar", "tar", "tar.gz", "tgz", "tar.xz", "txz", "tar.zst", "tar.bz2", "tbz2",
    "tar.lz4", "iso", "cab", "cpio", "deb", "jar",
];

/// The part of a name before an archive's ending.
fn stem(name: &str) -> Option<&str> {
    let low = name.to_ascii_lowercase();
    let fits = |end: &&&str| {
        let before = low.strip_suffix(**end).and_then(|n| n.strip_suffix('.'));
        before.is_some_and(|n| !n.is_empty())
    };
    let end = ENDINGS.iter().filter(fits).max_by_key(|e| e.len())?;
    name.get(..name.len() - end.len() - 1)
}

pub fn is_archive(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    stem(&name).is_some()
}

/// Run it to its end, unless `cancelled` says to stop.
fn run(args: &[OsString], folder: &Path, cancelled: &mut dyn FnMut() -> bool) -> io::Result<()> {
    let mut command = Command::new("bsdtar");
    command
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: setsid may be called between fork and exec. Without a terminal
    // it cannot wait there for a password.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => io::Error::new(e.kind(), "bsdtar is not installed"),
        _ => e,
    })?;
    let said = child.stderr.take().map(|mut from| {
        thread::spawn(move || {
            let mut said = Vec::new();
            let _ = from.by_ref().take(64 << 10).read_to_end(&mut said);
            // It would stop if nobody read the rest.
            let _ = io::copy(&mut from, &mut io::sink());
            String::from_utf8_lossy(&said).into_owned()
        })
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::Interrupted.into());
        }
        thread::sleep(Duration::from_millis(20));
    };
    if status.success() {
        return Ok(());
    }
    let said = said.and_then(|s| s.join().ok()).unwrap_or_default();
    if said.contains("No space left") {
        return Err(io::ErrorKind::StorageFull.into());
    }
    if said.to_lowercase().contains("passphrase") {
        return Err(refuse("it needs a password, which is not supported yet"));
    }
    let first = said.lines().find(|l| !l.trim().is_empty());
    Err(refuse(
        first
            .unwrap_or("it could not be read")
            .trim_start_matches("bsdtar: "),
    ))
}

/// Give what is ready its name, or a free one like it.
fn place(ready: &Path, wanted: &Path) -> io::Result<PathBuf> {
    let found = ready.symlink_metadata()?;
    let folder = found.is_dir();
    if folder {
        // It cannot leave its folder while it is closed to writing.
        let open = Permissions::from_mode(found.permissions().mode() | 0o700);
        fs::set_permissions(ready, open)?;
    }
    let mut to = wanted.to_owned();
    loop {
        match rename_new(ready, &to) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => to = names::free(&to, folder)?,
            Err(e) => return Err(e),
            Ok(()) => break,
        }
    }
    if folder {
        let _ = fs::set_permissions(&to, found.permissions());
    }
    Ok(to)
}

/// Take everything out of an archive into a folder. One thing keeps its name,
/// and several get a folder named after the archive. Nothing is there before
/// all of it is.
pub fn extract(
    archive: &Path,
    into: &Path,
    cancelled: &mut dyn FnMut() -> bool,
) -> io::Result<Step> {
    let archive = std::path::absolute(archive)?;
    let into = std::path::absolute(into)?;
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    let stem = stem(&name).ok_or_else(|| refuse("that is not an archive"))?;
    let part = part_in(&into);
    fs::DirBuilder::new().mode(0o700).create(&part)?;
    let done = (|| {
        let args = ["-x", "--no-same-owner", "-f"].map(OsString::from);
        let args = [&args[..], &[archive.clone().into_os_string()]].concat();
        run(&args, &part, cancelled)?;
        let mut inside = fs::read_dir(&part)?.collect::<io::Result<Vec<_>>>()?;
        match inside.as_slice() {
            [] => Err(refuse("there is nothing in it")),
            [_] => {
                let one = inside.remove(0);
                place(&one.path(), &into.join(one.file_name()))
            }
            _ => {
                let mode = into.metadata()?.permissions().mode() & 0o777;
                fs::set_permissions(&part, Permissions::from_mode(mode | 0o700))?;
                place(&part, &into.join(stem))
            }
        }
    })();
    discard(&part);
    let made = done?;
    disk::settle(&into)?;
    Ok(Step::Made(made))
}

/// Put things that are in one folder in a new archive there. The ending of
/// the name says which kind.
pub fn compress(
    sources: &[PathBuf],
    to: &Path,
    cancelled: &mut dyn FnMut() -> bool,
) -> io::Result<Step> {
    let name = to.file_name().unwrap_or_default();
    names::check(name)?;
    if stem(&name.to_string_lossy()).is_none() {
        return Err(refuse("the name has to end in .zip, .tar.zst or the like"));
    }
    if look(to)?.is_some() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let folder = std::path::absolute(disk::parent(to)?)?;
    let part = part_in(&folder);
    fs::DirBuilder::new().mode(0o700).create(&part)?;
    let ready = part.join(name);
    let done = (|| {
        let mut args: Vec<OsString> = ["-c", "-a", "-f"].map(Into::into).to_vec();
        args.push(ready.clone().into());
        let mut taken = HashSet::new();
        for source in sources {
            if !taken.insert(source.file_name()) {
                return Err(refuse("two of them have the same name"));
            }
            // Each from its own folder, so that only its name goes in.
            args.push("-C".into());
            args.push(disk::parent(source)?.canonicalize()?.into());
            // A name that begins with @ or - would mean something else.
            let mut inside = OsString::from("./");
            inside.push(source.file_name().unwrap_or_default());
            args.push(inside);
        }
        run(&args, &folder, cancelled)?;
        rename_new(&ready, to)
    })();
    discard(&part);
    done?;
    disk::settle(&folder)?;
    Ok(Step::Made(to.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> bool {
        false
    }

    fn list(folder: &Path) -> Vec<String> {
        let all = fs::read_dir(folder).unwrap();
        let mut all: Vec<_> = all
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn archives_are_known_by_name() {
        assert_eq!(stem("a.tar.GZ"), Some("a"));
        assert_eq!(stem("b.c.zip"), Some("b.c"));
        for name in ["zip", ".zip", "a.txt", "a.gz", "tar.gz"] {
            assert!(stem(name).is_none() || name == "tar.gz", "{name}");
        }
    }

    #[test]
    fn there_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path();
        fs::create_dir_all(top.join("folder/deep")).unwrap();
        fs::write(top.join("folder/deep/x"), "x").unwrap();
        fs::write(top.join("@odd"), "odd").unwrap();
        fs::write(top.join("-v"), "dash").unwrap();
        let before = list(top);
        for kind in ["zip", "tar.zst", "tar.gz", "7z"] {
            let to = top.join(format!("all.{kind}"));
            let sources = ["folder", "@odd", "-v"].map(|n| top.join(n));
            compress(&sources, &to, &mut never).unwrap();
            assert!(
                compress(&sources, &to, &mut never).is_err(),
                "never written over"
            );
            let Step::Made(made) = extract(&to, top, &mut never).unwrap() else {
                panic!()
            };
            assert_eq!(made, top.join("all"));
            assert_eq!(list(&made), before);
            assert_eq!(fs::read(made.join("folder/deep/x")).unwrap(), b"x");
            assert_eq!(fs::read(made.join("@odd")).unwrap(), b"odd");
            fs::remove_dir_all(made).unwrap();
            fs::remove_file(to).unwrap();
            assert_eq!(list(top), before);
        }
    }

    #[test]
    fn one_thing_keeps_its_name_and_takes_no_others() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path();
        let folder = top.join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("x"), "x").unwrap();
        fs::set_permissions(&folder, Permissions::from_mode(0o555)).unwrap();
        let archive = top.join("a.tar.gz");
        compress(std::slice::from_ref(&folder), &archive, &mut never).unwrap();
        let made = extract(&archive, top, &mut never).unwrap();
        let second = top.join("folder (2)");
        assert_eq!(made, Step::Made(second.clone()));
        assert_eq!(fs::read(second.join("x")).unwrap(), b"x");
        assert_eq!(
            second.metadata().unwrap().permissions().mode() & 0o777,
            0o555
        );
        for folder in [folder, second] {
            fs::set_permissions(folder, Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn a_bad_one_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path();
        let archive = top.join("a.zip");
        fs::write(&archive, "this is no archive").unwrap();
        assert!(extract(&archive, top, &mut never).is_err());
        fs::write(top.join("big"), vec![7; 30 << 20]).unwrap();
        let big = [top.join("big")];
        let stop = compress(&big, &top.join("b.tar.xz"), &mut || true);
        assert_eq!(stop.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(list(top), ["a.zip", "big"]);
    }

    #[test]
    fn nothing_gets_out_of_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let into = dir.path().join("a/into");
        fs::create_dir_all(&into).unwrap();
        // One file called ../../out, as only a trap would have.
        let mut tar = vec![0; 2048];
        tar[..9].copy_from_slice(b"../../out");
        tar[100..107].copy_from_slice(b"0000644");
        tar[124..135].copy_from_slice(b"00000000001");
        tar[136..147].copy_from_slice(b"00000000000");
        tar[156] = b'0';
        tar[257..265].copy_from_slice(b"ustar\x0000");
        tar[512] = b'x';
        let sum: u32 = tar[..512].iter().map(|b| u32::from(*b)).sum::<u32>() + 8 * 32;
        tar[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let archive = into.join("trap.tar");
        fs::write(&archive, tar).unwrap();
        assert!(extract(&archive, &into, &mut never).is_err());
        assert_eq!(list(dir.path()), ["a"]);
        assert_eq!(list(&dir.path().join("a")), ["into"]);
        assert_eq!(list(&into), ["trap.tar"]);
    }

    #[test]
    fn files_from_several_folders_go_in_one() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for folder in ["-a", "b/deep", "to"] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        fs::write(at("-a/one"), "1").unwrap();
        fs::write(at("-a/same"), "a").unwrap();
        fs::write(at("b/same"), "b").unwrap();
        fs::write(at("b/deep/two"), "2").unwrap();
        let mut never = || false;
        let zip = at("to/all.zip");
        compress(&[at("-a/one"), at("b/deep")], &zip, &mut never).unwrap();
        let Step::Made(made) = extract(&zip, &at("to"), &mut never).unwrap() else {
            panic!("nothing was made");
        };
        assert_eq!(fs::read(made.join("one")).unwrap(), b"1");
        assert_eq!(fs::read(made.join("deep/two")).unwrap(), b"2");
        let both = [at("-a/same"), at("b/same")];
        assert!(compress(&both, &at("to/both.zip"), &mut never).is_err());
        assert!(!at("to/both.zip").exists());
    }
}
