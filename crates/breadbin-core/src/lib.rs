//! Everything breadbin does to files, with no window.
//!
//! Three rules hold everywhere here:
//! - A file only appears under its name once it is whole.
//! - Nothing is ever written over. What is replaced goes to the trash.
//! - The original goes only after its copy is safely on the disk.

pub mod archive;
pub mod bulk;
pub mod config;
pub mod disk;
pub mod erase;
pub mod filter;
pub mod folder;
pub mod git;
pub mod history;
pub mod names;
pub mod pattern;
pub mod programs;
pub mod transfer;
pub mod trash;
pub mod undo;
pub mod usage;

pub use transfer::{Answer, Clash, Kind, Outcome, Problem, Progress, Trouble, Watcher, transfer};
pub use trash::{Item, Trash};
pub use undo::{Step, allow, make_file, make_folder, make_from, rename, reverse, undo};
