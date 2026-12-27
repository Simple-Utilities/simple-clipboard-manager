//! Makes Win + V work while a program running as administrator is in front.
//!
//! Started by a Task Scheduler entry under the system account:
//! - with `--start` it starts itself in each session that needs it, with its privileges
//!   removed, and ends;
//! - with `--run` it watches for Win + V in that session.
//!
//! It never reads the clipboard, opens files or stores keys. It pastes once per real
//! Win + V, only into the window that was in front at that moment.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod launch;
mod run;

fn main() {
    let result = match std::env::args().nth(1).as_deref() {
        Some("--start") => launch::start_where_needed(),
        Some("--run") => run::run(),
        _ => Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
    };
    if let Err(e) = result {
        std::process::exit(e.raw_os_error().unwrap_or(1));
    }
}
