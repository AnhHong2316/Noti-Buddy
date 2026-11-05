//! File log for diagnosing a machine we cannot see (`%APPDATA%\claude-buddy\logs\buddy.log`).
//! Every window event, exit request, server error and panic ends up here.

use crate::util::{iso_utc, now_ms};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const MAX_BYTES: u64 = 1024 * 1024;

static FILE: OnceLock<Mutex<PathBuf>> = OnceLock::new();

pub fn init(dir: PathBuf) {
    let _ = fs::create_dir_all(&dir);
    let file = dir.join("buddy.log");
    // Keep one previous log: buddy.log.1
    if fs::metadata(&file).map(|m| m.len() > MAX_BYTES).unwrap_or(false) {
        let _ = fs::rename(&file, dir.join("buddy.log.1"));
    }
    let _ = FILE.set(Mutex::new(file));
    std::panic::set_hook(Box::new(|info| {
        write("PANIC", format!("{info}"));
    }));
    write("INFO", format!("---- Claude Buddy {} started (pid {}) ----", env!("CARGO_PKG_VERSION"), std::process::id()));
}

pub fn write(level: &str, msg: String) {
    let line = format!("{} {level:<5} {msg}\n", iso_utc(now_ms()));
    eprint!("{line}");
    if let Some(m) = FILE.get() {
        if let Ok(path) = m.lock() {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&*path) {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }
}

/// Verbose tracing (hit-test transitions…) only when CLAUDE_BUDDY_DEBUG is set, so the log stays small.
pub fn debug_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CLAUDE_BUDDY_DEBUG").is_some())
}

#[macro_export]
macro_rules! debug {
    ($($a:tt)*) => { if $crate::logging::debug_enabled() { $crate::logging::write("DEBUG", format!($($a)*)) } };
}
#[macro_export]
macro_rules! info {
    ($($a:tt)*) => { $crate::logging::write("INFO", format!($($a)*)) };
}
#[macro_export]
macro_rules! warn {
    ($($a:tt)*) => { $crate::logging::write("WARN", format!($($a)*)) };
}
#[macro_export]
macro_rules! error {
    ($($a:tt)*) => { $crate::logging::write("ERROR", format!($($a)*)) };
}
