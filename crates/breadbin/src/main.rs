//! The files app for Bread OS.

mod app;
mod drag;
mod keys;
mod look;
mod show;
mod thumbs;
mod watch;
mod work;

slint::include_modules!();

fn main() {
    let folder = std::env::args_os().nth(1);
    if folder.as_ref().is_some_and(|f| f == "--help" || f == "-h") {
        println!("Usage: breadbin [FOLDER]");
        return;
    }
    if let Err(error) = app::run(folder) {
        eprintln!("breadbin: {error}");
        std::process::exit(1);
    }
}
