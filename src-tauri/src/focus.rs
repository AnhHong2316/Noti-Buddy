//! Brings the terminal / IDE window of a session to the front (port of focus.ts; the work is done by
//! hook/focus-window.ps1, which V1 already ships).

use crate::session_store::Session;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Folder names too generic to identify a window by title.
const GENERIC: [&str; 11] = ["src", "source", "repos", "code", "projects", "users", "home", "documents", "desktop", "dev", "work"];

/// Words to look for in window titles, best first: an explicit label for non-CLI sources, then the
/// last folders of the working directory (editors title their windows with the workspace folder).
pub fn title_hints(cwd: Option<&str>, label: &str, source: &str) -> Vec<String> {
    let mut hints: Vec<String> = vec![];
    if !source.is_empty() && source != "cli" && !label.is_empty() {
        hints.push(label.to_owned());
    }
    let is_drive = |p: &str| p.len() == 2 && p.as_bytes()[1] == b':' && p.as_bytes()[0].is_ascii_alphabetic();
    let parts: Vec<&str> = cwd.unwrap_or("").split(['\\', '/']).filter(|p| !p.is_empty() && !is_drive(p)).collect();
    for p in parts.iter().rev().take(3) {
        if p.chars().count() > 2 && !GENERIC.contains(&p.to_lowercase().as_str()) && !hints.iter().any(|h| h == p) {
            hints.push((*p).to_owned());
        }
    }
    hints.retain(|h| !h.contains('|'));
    hints
}

#[derive(Debug, Clone, Default)]
pub struct FocusResult {
    pub ok: bool,
    pub title: Option<String>,
}

/// Runs the helper script and parses `ok<TAB>title` (anything else = no window found). Windows only.
pub fn focus_session_window(s: &Session, hook_dir: &Path) -> FocusResult {
    if !cfg!(windows) {
        return FocusResult::default();
    }
    let script = hook_dir.join("focus-window.ps1");
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .env("BUDDY_PID", s.pid.map(|p| p.to_string()).unwrap_or_default())
        .env("BUDDY_HINTS", title_hints(s.cwd.as_deref(), &s.label, &s.source).join("|"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::proc::hide_window(&mut cmd);
    let Ok(mut child) = cmd.spawn() else { return FocusResult::default() };
    let Some(mut out) = child.stdout.take() else { return FocusResult::default() };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
    });
    match rx.recv_timeout(Duration::from_secs(15)) {
        Ok(text) => {
            let _ = child.wait();
            parse_output(&text)
        }
        Err(_) => {
            let _ = child.kill();
            FocusResult::default()
        }
    }
}

fn parse_output(text: &str) -> FocusResult {
    let t = text.trim();
    if !t.starts_with("ok") {
        return FocusResult::default();
    }
    FocusResult { ok: true, title: t.split('\t').nth(1).map(str::to_owned) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_are_the_last_specific_folders() {
        assert_eq!(title_hints(Some("C:\\SRC\\MDP-BE\\api"), "x", "cli"), vec!["api", "MDP-BE"]);
        assert_eq!(title_hints(Some("C:\\Users\\Anna\\Documents"), "x", "cli"), vec!["Anna"]);
        assert!(title_hints(Some("C:\\Users\\Me"), "x", "cli").is_empty()); // too short to identify a window
        assert_eq!(title_hints(None, "MDP-1", "agent-console"), vec!["MDP-1"]);
        assert!(title_hints(Some("D:\\a|b\\proj"), "x", "cli").iter().all(|h| !h.contains('|')));
    }

    #[test]
    fn parses_script_output() {
        let r = parse_output("ok\tclaude - Windows Terminal\r\n");
        assert!(r.ok);
        assert_eq!(r.title.as_deref(), Some("claude - Windows Terminal"));
        assert!(!parse_output("none").ok);
        assert!(!parse_output("").ok);
    }
}
