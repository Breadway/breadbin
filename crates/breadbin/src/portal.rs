//! Chooses files for other programs, as the backend of xdg-desktop-portal.
//! Each request gets a window in a process of its own.

use std::{
    ffi::OsString,
    io::{Read, Write},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex, PoisonError},
    thread,
};

use breadbin_core::names;
use zbus::{
    connection, interface,
    object_server::ObjectServer,
    zvariant::{DeserializeDict, OwnedObjectPath, SerializeDict, Type},
};

use crate::pick::{Extra, Filter, Kind, Pick, Picked, Rule};

const NAME: &str = "org.freedesktop.impl.portal.desktop.breadbin";
const PATH: &str = "/org/freedesktop/portal/desktop";
const DONE: u32 = 0;
const CANCELLED: u32 = 1;
const FAILED: u32 = 2;

type WireFilter = (String, Vec<Rule>);
type WireExtra = (String, String, Vec<(String, String)>, String);

#[derive(Debug, Default, DeserializeDict, Type)]
#[zvariant(signature = "dict")]
struct Options {
    accept_label: Option<String>,
    multiple: Option<bool>,
    directory: Option<bool>,
    filters: Option<Vec<WireFilter>>,
    current_filter: Option<WireFilter>,
    choices: Option<Vec<WireExtra>>,
    current_name: Option<String>,
    current_folder: Option<Vec<u8>>,
    current_file: Option<Vec<u8>>,
    files: Option<Vec<Vec<u8>>>,
}

#[derive(Debug, Default, SerializeDict, Type)]
#[zvariant(signature = "dict")]
struct Results {
    uris: Option<Vec<String>>,
    choices: Option<Vec<(String, String)>>,
    current_filter: Option<WireFilter>,
    writable: Option<bool>,
}

/// Sent with a zero at the end.
fn path(mut bytes: Vec<u8>) -> Option<PathBuf> {
    bytes.truncate(bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len()));
    (!bytes.is_empty()).then(|| OsString::from_vec(bytes).into())
}

impl Options {
    fn pick(self, kind: Kind, title: String) -> Pick {
        let mut filters = self.filters.unwrap_or_default();
        let filter = self.current_filter.map(|now| {
            filters.iter().position(|f| *f == now).unwrap_or_else(|| {
                filters.insert(0, now);
                0
            })
        });
        let filter = filter.or_else(|| (!filters.is_empty()).then_some(0));
        let file = self.current_file.and_then(path);
        let folder = self.current_folder.and_then(path);
        let folder = file
            .as_deref()
            .and_then(|f| f.parent().map(Into::into))
            .or(folder);
        let name = file.and_then(|f| Some(f.file_name()?.to_string_lossy().into_owned()));
        let files = self.files.unwrap_or_default().into_iter();
        let files =
            files.filter_map(|f| Some(path(f)?.file_name()?.to_string_lossy().into_owned()));
        let extras = self.choices.unwrap_or_default().into_iter();
        let extras = extras.map(|(id, label, options, chosen)| {
            let first = options.first().map_or("false", |(id, _)| id).to_owned();
            Extra {
                chosen: if chosen.is_empty() { first } else { chosen },
                id,
                label,
                options,
            }
        });
        let usual = match kind {
            Kind::Open => "Open",
            Kind::Folder => "Choose",
            Kind::Save | Kind::SaveAll => "Save",
        };
        // An underline marks the letter for a key.
        let accept = self.accept_label.unwrap_or_default().replace('_', "");
        Pick {
            title: if title.is_empty() {
                usual.into()
            } else {
                title
            },
            accept: if accept.is_empty() {
                usual.into()
            } else {
                accept
            },
            many: self.multiple == Some(true) && !matches!(kind, Kind::Save | Kind::SaveAll),
            folder: folder.map(|f| names::to_uri(&f)),
            name: name.or(self.current_name).unwrap_or_default(),
            names: files.collect(),
            filters: (filters.into_iter())
                .map(|(name, rules)| Filter { name, rules })
                .collect(),
            filter,
            extras: extras.collect(),
            kind,
        }
    }
}

type Shared = Arc<Mutex<Child>>;

/// Lets the portal end a request, such as when the program has gone.
struct Request(Shared);

#[interface(name = "org.freedesktop.impl.portal.Request")]
impl Request {
    fn close(&self) {
        let _ = self.0.lock().unwrap_or_else(PoisonError::into_inner).kill();
    }
}

struct Chooser;

async fn choose(server: &ObjectServer, handle: OwnedObjectPath, pick: Pick) -> (u32, Results) {
    let start = || -> std::io::Result<(Shared, ChildStdout)> {
        let mut child = Command::new(crate::program::current_exe()?)
            .arg("--pick")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let setup = (|| -> std::io::Result<ChildStdout> {
            if let Some(mut to) = child.stdin.take() {
                to.write_all(&serde_json::to_vec(&pick)?)?;
            }
            child
                .stdout
                .take()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        })();
        match setup {
            Ok(from) => Ok((Arc::new(Mutex::new(child)), from)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    };
    let (child, mut from) = match start() {
        Ok(started) => started,
        Err(error) => {
            eprintln!("breadbin: {error}");
            return (FAILED, Results::default());
        }
    };
    let served = server.at(&handle, Request(child.clone())).await;
    let (tell, told) = async_channel::bounded(1);
    thread::spawn(move || {
        let mut text = Vec::new();
        let _ = from.read_to_end(&mut text);
        let ended = child.lock().unwrap_or_else(PoisonError::into_inner).wait();
        let good = ended.is_ok_and(|s| s.success());
        let _ = tell.send_blocking((text, good));
    });
    let (text, good) = told.recv().await.unwrap_or_default();
    if served.is_ok() {
        let _ = server.remove::<Request, _>(&handle).await;
    }
    let Ok(picked) = serde_json::from_slice::<Picked>(&text) else {
        // Nothing is said when the user cancels.
        let how = if good || text.is_empty() {
            CANCELLED
        } else {
            FAILED
        };
        return (how, Results::default());
    };
    let filter = picked.filter.and_then(|n| pick.filters.get(n));
    let results = Results {
        uris: Some(picked.uris),
        choices: Some(picked.extras),
        current_filter: filter.map(|f| (f.name.clone(), f.rules.clone())),
        writable: (pick.kind == Kind::Open).then_some(true),
    };
    (DONE, results)
}

#[interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl Chooser {
    async fn open_file(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
    ) -> (u32, Results) {
        let kind = if options.directory == Some(true) {
            Kind::Folder
        } else {
            Kind::Open
        };
        choose(server, handle, options.pick(kind, title)).await
    }

    async fn save_file(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
    ) -> (u32, Results) {
        choose(server, handle, options.pick(Kind::Save, title)).await
    }

    async fn save_files(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
    ) -> (u32, Results) {
        choose(server, handle, options.pick(Kind::SaveAll, title)).await
    }
}

/// Answer requests until the session ends.
pub fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let connection = connection::Builder::session()?
        .name(NAME)?
        .serve_at(PATH, Chooser)?;
    let connection = zbus::block_on(connection.build())?;
    // Ends with the bus, which ends with the session.
    let mut all =
        zbus::blocking::MessageIterator::from(zbus::blocking::Connection::from(connection));
    while let Some(Ok(_)) = all.next() {}
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_understood() {
        let png = ("Pictures".to_owned(), vec![(0, "*.png".to_owned())]);
        let all = ("All".to_owned(), vec![(0, "*".to_owned())]);
        let options = Options {
            accept_label: Some("_Export".into()),
            multiple: Some(true),
            filters: Some(vec![all.clone(), png.clone()]),
            current_filter: Some(png),
            current_folder: Some(b"/a b\0".to_vec()),
            current_file: Some(b"/c/d.png\0".to_vec()),
            choices: Some(vec![
                ("bg".into(), "Background".into(), vec![], String::new()),
                (
                    "q".into(),
                    "Quality".into(),
                    vec![("hi".into(), "High".into())],
                    String::new(),
                ),
            ]),
            files: Some(vec![b"../x\0".to_vec(), b"y".to_vec()]),
            ..Options::default()
        };
        let pick = options.pick(Kind::Save, String::new());
        assert_eq!(
            (pick.accept.as_str(), pick.title.as_str()),
            ("Export", "Save")
        );
        assert_eq!((pick.many, pick.filter), (false, Some(1)));
        assert_eq!(pick.folder.as_deref(), Some("file:///c"));
        assert_eq!(pick.name, "d.png");
        let chosen: Vec<_> = pick.extras.iter().map(|e| e.chosen.as_str()).collect();
        assert_eq!(chosen, ["false", "hi"]);
        // Only a name, so that nothing gets out of the chosen folder.
        assert_eq!(pick.names, ["x", "y"]);
    }
}
