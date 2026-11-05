//! Launching other programs without tying their life to ours (a closing image viewer or Explorer window must never be
//! able to take Buddy down with it, and Buddy must not show console windows).

use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

#[cfg(windows)]
fn flags(cmd: &mut Command, f: u32) {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(f);
}

#[cfg(not(windows))]
fn flags(_cmd: &mut Command, _f: u32) {}

/// Child runs without a console window.
pub fn hide_window(cmd: &mut Command) {
    flags(cmd, CREATE_NO_WINDOW);
}

/// Starts `program` fully detached: own process group, no console, outside our job object when allowed.
fn spawn_detached(program: &str, args: &[&str]) -> std::io::Result<()> {
    let build = |extra: u32| {
        let mut c = Command::new(program);
        c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        flags(&mut c, DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | extra);
        c
    };
    // Breaking away fails when the parent's job forbids it; then run without.
    match build(CREATE_BREAKAWAY_FROM_JOB).spawn() {
        Ok(_) => Ok(()),
        Err(_) => build(0).spawn().map(|_| ()),
    }
}

/// Opens a folder in Explorer.
pub fn open_folder(dir: &std::path::Path) -> bool {
    let d = dir.to_string_lossy().into_owned();
    let ok = spawn_detached("explorer.exe", &[d.as_str()]).is_ok();
    crate::info!("open folder {} -> {}", dir.display(), ok);
    ok
}

/// Opens a link in the default browser.
pub fn open_url(url: &str) -> bool {
    let ok = spawn_detached("rundll32.exe", &["url.dll,FileProtocolHandler", url]).is_ok();
    crate::info!("open url -> {ok}");
    ok
}

/// Whether a process still exists.
#[cfg(windows)]
pub fn is_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED};
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    const STILL_ACTIVE: u32 = 259;
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => {
                let mut code = 0u32;
                let alive = GetExitCodeProcess(h, &mut code).is_ok() && code == STILL_ACTIVE;
                let _ = CloseHandle(h);
                alive
            }
            // Exists but owned by someone else.
            Err(e) => e.code() == E_ACCESSDENIED,
        }
    }
}

#[cfg(not(windows))]
pub fn is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_process_is_alive() {
        assert!(super::is_alive(std::process::id()));
    }

    #[cfg(windows)]
    #[test]
    fn a_finished_child_is_not() {
        let mut child = std::process::Command::new("cmd").args(["/c", "exit 0"]).spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(!super::is_alive(pid));
    }
}
