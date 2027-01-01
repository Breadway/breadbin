//! The files app for Bread OS.

mod app;
mod disks;
mod drag;
mod keys;
mod look;
mod peek;
mod pick;
mod portal;
mod program;
mod show;
mod switch;
mod talk;
mod thumbs;
mod watch;
mod work;

slint::include_modules!();

const USAGE: &str = "Usage:
  breadbin [FOLDER]                     open a window
  breadbin msg [--window PID] REQUEST   ask an open window, in JSON
  breadbin picker [on|off]              let other programs choose files with it
  breadbin --preview [MOTION]           show every animation, on made-up files
See the README for requests, such as {\"request\":\"state\"}.";

/// Let breadd know of a panic, so that the user can report it. The message stays
/// out of it, since it can quote what the user has open.
fn report_panics() {
    use bread_utils::bug::panic::{Config, configure};
    configure(Config {
        app: "bin".into(),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        socket: bread_shared::resolve_socket_path(),
        include_message: false,
    });
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if thumbs::is_trying() {
            eprintln!("breadbin: {info}");
        } else {
            report(info);
        }
    }));
}

fn main() {
    report_panics();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let text: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    let words: Vec<&str> = text.iter().map(AsRef::as_ref).collect();
    let result = match words.as_slice() {
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["--portal"] => portal::serve().map_err(|e| e.to_string()),
        ["--pick"] => choose(),
        ["--preview"] => app::preview::show(None),
        ["--preview", motion] => app::preview::show(Some(motion)),
        // Only started by the one above.
        ["--previewing"] if app::preview::is_safe() => {
            app::run(Some("Documents".into()), None, true).map_err(|e| e.to_string())
        }
        ["--previewing"] => Err(USAGE.into()),
        ["picker", "on" | "off"] => switch::set(words[1] == "on").map_err(|e| e.to_string()),
        ["picker"] if !std::path::Path::new("picker").is_dir() => switch::is_on()
            .map(|on| println!("{}", if on { "on" } else { "off" }))
            .map_err(|e| e.to_string()),
        ["msg", request] => message(request, None),
        ["msg", "--window", window, request] => message(request, Some(window)),
        // A folder can be called msg as well.
        ["msg", ..] if args.len() > 1 => Err(USAGE.into()),
        [] | [_] => app::run(args.into_iter().next(), None, false).map_err(|e| e.to_string()),
        _ => Err(USAGE.into()),
    };
    if let Err(error) = result {
        eprintln!("breadbin: {error}");
        std::process::exit(1);
    }
}

/// Only started by the portal. What was chosen is printed, or nothing.
fn choose() -> Result<(), String> {
    let pick = serde_json::from_reader(std::io::stdin()).map_err(|e| e.to_string())?;
    app::run(None, Some(pick), false).map_err(|e| e.to_string())
}

fn message(request: &str, window: Option<&str>) -> Result<(), String> {
    let reply = talk::ask(request, window)?;
    println!("{reply}");
    if reply["ok"] == true {
        Ok(())
    } else {
        Err(reply["error"].as_str().unwrap_or("it did not work").into())
    }
}
