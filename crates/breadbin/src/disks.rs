//! USB disks and the like, through udisks. It asks for a password itself if
//! one is needed.

use std::{
    collections::HashMap,
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    sync::mpsc::channel,
    thread,
    time::Duration,
};

use zbus::{
    MatchRule,
    blocking::{Connection, MessageIterator},
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

use crate::show;

const NAME: &str = "org.freedesktop.UDisks2";
const FILES: &str = "org.freedesktop.UDisks2.Filesystem";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";

type Properties = HashMap<String, OwnedValue>;
type Objects = HashMap<OwnedObjectPath, HashMap<String, Properties>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    /// What udisks calls it.
    pub id: String,
    pub name: String,
    pub at: Option<PathBuf>,
    drive: String,
    ejectable: bool,
    can_power_off: bool,
}

fn get<T: TryFrom<OwnedValue>>(all: &Properties, key: &str) -> Option<T> {
    T::try_from(all.get(key)?.try_clone().ok()?).ok()
}

fn disks(all: &Objects) -> Vec<Disk> {
    let disk = |(id, parts): (&OwnedObjectPath, &HashMap<String, Properties>)| {
        let (files, block) = (parts.get(FILES)?, parts.get(BLOCK)?);
        let yes = |all: &Properties, key: &str| get::<bool>(all, key) == Some(true);
        // Those that are part of this computer have their places already.
        if yes(block, "HintSystem") || yes(block, "HintIgnore") {
            return None;
        }
        let points: Vec<Vec<u8>> = get(files, "MountPoints").unwrap_or_default();
        let at = points.into_iter().next().map(|mut bytes| {
            bytes.pop_if(|b| *b == 0);
            PathBuf::from(OsString::from_vec(bytes))
        });
        let label: String = get(block, "IdLabel").unwrap_or_default();
        let name = if label.is_empty() {
            format!("{} disk", show::size(get(block, "Size").unwrap_or(0)))
        } else {
            label
        };
        let drive: Option<OwnedObjectPath> = get(block, "Drive");
        let about = drive.as_ref().and_then(|d| all.get(d)?.get(DRIVE));
        Some(Disk {
            id: id.to_string(),
            name,
            at,
            ejectable: about.is_some_and(|d| yes(d, "Ejectable")),
            can_power_off: about.is_some_and(|d| yes(d, "CanPowerOff")),
            drive: drive.map(|d| d.to_string()).unwrap_or_default(),
        })
    };
    let mut disks: Vec<Disk> = all.iter().filter_map(disk).collect();
    disks.sort_by(|a, b| a.id.cmp(&b.id));
    disks
}

fn read(bus: &Connection) -> zbus::Result<Vec<Disk>> {
    let path = "/org/freedesktop/UDisks2";
    let manager = Some("org.freedesktop.DBus.ObjectManager");
    let reply = bus.call_method(Some(NAME), path, manager, "GetManagedObjects", &())?;
    Ok(disks(&reply.body().deserialize()?))
}

/// Tell which disks there are, now and whenever that changes. Without udisks
/// it tells nothing.
pub fn follow(tell: impl Fn(Vec<Disk>) + Send + 'static) {
    let listen = move || -> zbus::Result<()> {
        let bus = Connection::system()?;
        let rule = MatchRule::builder().msg_type(Type::Signal).sender(NAME)?;
        let signals = MessageIterator::for_match_rule(rule.build(), &bus, None)?;
        let (changed, changes) = channel();
        thread::spawn(move || {
            for _ in signals {
                if changed.send(()).is_err() {
                    return;
                }
            }
        });
        let mut last = Vec::new();
        loop {
            let now = read(&bus)?;
            if now != last {
                last.clone_from(&now);
                tell(now);
            }
            if changes.recv().is_err() {
                return Ok(());
            }
            // One disk makes many signals.
            thread::sleep(Duration::from_millis(150));
            while changes.try_recv().is_ok() {}
        }
    };
    thread::spawn(move || {
        if let Err(error) = listen() {
            eprintln!("breadbin: no USB disks: {error}");
        }
    });
}

fn call(id: &str, interface: &str, method: &str) -> Result<zbus::Message, String> {
    let options: HashMap<&str, Value<'_>> = HashMap::new();
    let ask =
        || Connection::system()?.call_method(Some(NAME), id, Some(interface), method, &options);
    ask().map_err(|error| match error {
        zbus::Error::MethodError(name, _, _) if name.ends_with("DeviceBusy") => {
            "A program still uses that disk".into()
        }
        zbus::Error::MethodError(name, _, _) if name.contains("NotAuthorized") => {
            "That disk needs a password, and none was given".into()
        }
        zbus::Error::MethodError(_, Some(why), _) => why,
        other => other.to_string(),
    })
}

/// Make its files reachable, and say where. This can wait for a password.
pub fn mount(id: &str) -> Result<PathBuf, String> {
    let reply = call(id, FILES, "Mount")?;
    let at: String = reply.body().deserialize().map_err(|e| e.to_string())?;
    Ok(at.into())
}

/// Write everything out and let go of it, so that it can be pulled out.
pub fn eject(disk: &Disk, all: &[Disk]) -> Result<(), String> {
    if disk.at.is_some() {
        call(&disk.id, FILES, "Unmount")?;
    }
    // Another part of the same disk may still be in use.
    let shared = |d: &Disk| d.id != disk.id && d.drive == disk.drive && d.at.is_some();
    if disk.drive.len() < 2 || all.iter().any(shared) {
        return Ok(());
    }
    // It is safe by now, so this is only for the disk itself to notice.
    if disk.ejectable {
        let _ = call(&disk.drive, DRIVE, "Eject");
    }
    if disk.can_power_off {
        let _ = call(&disk.drive, DRIVE, "PowerOff");
    }
    Ok(())
}

pub fn is_in(disk: &Disk, folder: &Path) -> bool {
    disk.at.as_ref().is_some_and(|at| folder.starts_with(at))
}
