//! Claude Buddy's entries in Claude Code's settings.json (`~/.claude/settings.json`); port of hooksConfig.ts.
//!
//! No Node.js needed on the user's machine:
//! - SessionStart runs hook/session-start.ps1 (PowerShell), which also reports the claude process id.
//! - every other event runs hook/buddy-hook.cmd, i.e. curl.exe posting the hook JSON to Buddy; it always
//!   exits 0 silently, so Claude Code never reports a hook error while Buddy is closed.
//!
//! Both run in exec form (command + args), so paths with spaces need no quoting. The written JSON is
//! identical to V1's, so a V1 install is recognised as "installed" (same folder) or "outdated" (moved).

use crate::util::{atomic_write, file_stamp};
use serde_json::{json, Map, Value};
use std::fs;
use std::io;
use std::path::Path;

/// Event → matcher (None = no matcher), in the order V1 writes them.
pub const EVENTS: [(&str, Option<&str>); 8] = [
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("PreToolUse", Some("*")),
    ("PostToolUse", Some("*")),
    ("Notification", Some("permission_prompt|elicitation_dialog")),
    ("Stop", None),
    ("StopFailure", None),
    ("SessionEnd", None),
];

/// buddy-hook.js = the old Node hook.
const MARKERS: [&str; 3] = ["buddy-hook.cmd", "session-start.ps1", "buddy-hook.js"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookStatus {
    Installed,
    Outdated,
    Missing,
}

fn is_buddy_hook(h: &Value) -> bool {
    let mut text = h.get("command").and_then(Value::as_str).unwrap_or("").to_owned();
    if let Some(args) = h.get("args").and_then(Value::as_array) {
        for a in args {
            text.push(' ');
            text.push_str(a.as_str().unwrap_or(""));
        }
    }
    MARKERS.iter().any(|m| text.contains(m))
}

fn join_dir(dir: &str, file: &str) -> String {
    format!("{}\\{}", dir.replace('/', "\\").trim_end_matches('\\'), file)
}

pub fn remove_buddy_hooks(settings: &Value) -> Value {
    let mut out = if settings.is_object() { settings.clone() } else { json!({}) };
    if !out.get("hooks").map_or(false, Value::is_object) {
        return out;
    }
    let hooks = out.get_mut("hooks").and_then(Value::as_object_mut).expect("checked above");
    let events: Vec<String> = hooks.keys().cloned().collect();
    for event in events {
        let groups = hooks.get(&event).and_then(Value::as_array).cloned().unwrap_or_default();
        let kept: Vec<Value> = groups
            .into_iter()
            .filter_map(|mut g| {
                let remaining: Vec<Value> =
                    g.get("hooks").and_then(Value::as_array).map(|a| a.iter().filter(|h| !is_buddy_hook(h)).cloned().collect()).unwrap_or_default();
                if remaining.is_empty() {
                    return None;
                }
                g.as_object_mut()?.insert("hooks".into(), Value::Array(remaining));
                Some(g)
            })
            .collect();
        if kept.is_empty() {
            hooks.shift_remove(&event); // keeps the order of the user's other events
        } else {
            hooks.insert(event, Value::Array(kept));
        }
    }
    let empty = hooks.is_empty();
    if empty {
        if let Some(o) = out.as_object_mut() {
            o.shift_remove("hooks");
        }
    }
    out
}

fn hook_for(event: &str, hook_dir: &str, port: u16) -> Value {
    if event == "SessionStart" {
        return json!({
            "type": "command",
            "command": "powershell.exe",
            "args": ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", join_dir(hook_dir, "session-start.ps1"), port.to_string()],
            "timeout": 10
        });
    }
    json!({
        "type": "command",
        "command": "C:\\Windows\\System32\\cmd.exe",
        "args": ["/d", "/c", join_dir(hook_dir, "buddy-hook.cmd"), port.to_string()],
        "timeout": 5
    })
}

pub fn add_buddy_hooks(settings: &Value, hook_dir: &str, port: u16) -> Value {
    let mut out = remove_buddy_hooks(settings);
    let obj = out.as_object_mut().expect("settings is an object");
    let hooks = obj.entry("hooks").or_insert_with(|| Value::Object(Map::new()));
    if !hooks.is_object() {
        *hooks = Value::Object(Map::new());
    }
    let hooks = hooks.as_object_mut().expect("hooks is an object");
    for (event, matcher) in EVENTS {
        let mut group = Map::new();
        if let Some(m) = matcher {
            group.insert("matcher".into(), json!(m));
        }
        group.insert("hooks".into(), json!([hook_for(event, hook_dir, port)]));
        let list = hooks.entry(event).or_insert_with(|| json!([]));
        if let Some(arr) = list.as_array_mut() {
            arr.push(Value::Object(group));
        }
    }
    out
}

/// Whether settings hold exactly the hooks this install would write (same folder, port, events).
pub fn hook_status(settings: &Value, hook_dir: &str, port: u16) -> HookStatus {
    let mut ours: Vec<(String, Option<Value>, Value)> = vec![];
    if let Some(hooks) = settings.get("hooks").and_then(Value::as_object) {
        for (event, groups) in hooks {
            for g in groups.as_array().into_iter().flatten() {
                for h in g.get("hooks").and_then(Value::as_array).into_iter().flatten().filter(|h| is_buddy_hook(h)) {
                    ours.push((event.clone(), g.get("matcher").cloned(), h.clone()));
                }
            }
        }
    }
    if ours.is_empty() {
        return HookStatus::Missing;
    }
    let want = add_buddy_hooks(&json!({}), hook_dir, port);
    let same = ours.len() == EVENTS.len()
        && ours.iter().all(|(event, matcher, h)| {
            let first = want.get("hooks").and_then(|w| w.get(event)).and_then(|g| g.get(0));
            first.map(|g| g.get("matcher").cloned()) == Some(matcher.clone()) && first.and_then(|g| g.get("hooks")).and_then(|a| a.get(0)) == Some(h)
        });
    if same {
        HookStatus::Installed
    } else {
        HookStatus::Outdated
    }
}

/// Parses the settings file. Broken JSON is an error: a file we cannot read is never overwritten.
pub fn read_settings(file: &Path) -> Result<Value, String> {
    if !file.exists() {
        return Ok(json!({}));
    }
    let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
    let text = text.trim().trim_start_matches('\u{feff}');
    if text.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Install,
    Uninstall,
}

/// Installs or removes Buddy's hooks in a settings file. Backs the file up first and writes atomically.
/// Returns the backup path (or the file itself when it was new), or None when nothing had to change.
pub fn apply_hooks(file: &Path, action: Action, hook_dir: &str, port: u16) -> Result<Option<String>, String> {
    let original = if file.exists() { fs::read_to_string(file).map_err(|e| e.to_string())? } else { String::new() };
    let settings = read_settings(file)?;
    let next = match action {
        Action::Install => add_buddy_hooks(&settings, hook_dir, port),
        Action::Uninstall => remove_buddy_hooks(&settings),
    };
    let serialized = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())? + "\n";
    if serialized == original || (original.is_empty() && action == Action::Uninstall) {
        return Ok(None);
    }
    let io = |e: io::Error| e.to_string();
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir).map_err(io)?;
    }
    let mut backup = file.as_os_str().to_owned();
    backup.push(format!(".buddy-backup-{}", file_stamp()));
    let backup = std::path::PathBuf::from(backup);
    if !original.is_empty() {
        fs::copy(file, &backup).map_err(io)?;
    }
    atomic_write(file, serialized.as_bytes()).map_err(io)?;
    Ok(Some(if original.is_empty() { file.display().to_string() } else { backup.display().to_string() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "C:\\Program Files\\Claude Buddy\\hook";

    #[test]
    fn install_writes_every_event_and_keeps_foreign_hooks() {
        let foreign = json!({"theme": "dark", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo hi"}]}]}});
        let out = add_buddy_hooks(&foreign, DIR, 47321);
        assert_eq!(out["theme"], "dark");
        let hooks = out["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), EVENTS.len());
        assert_eq!(hooks["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(hooks["PreToolUse"][0]["matcher"], "*");
        assert_eq!(hooks["SessionStart"][0]["hooks"][0]["args"][5], "C:\\Program Files\\Claude Buddy\\hook\\session-start.ps1");
        assert_eq!(hooks["Stop"][1]["hooks"][0]["args"][2], "C:\\Program Files\\Claude Buddy\\hook\\buddy-hook.cmd");
    }

    #[test]
    fn uninstall_removes_only_buddy_hooks() {
        let installed = add_buddy_hooks(&json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo hi"}]}]}}), DIR, 47321);
        let out = remove_buddy_hooks(&installed);
        assert_eq!(out["hooks"].as_object().unwrap().len(), 1);
        assert_eq!(out["hooks"]["Stop"][0]["hooks"][0]["command"], "echo hi");
        assert_eq!(remove_buddy_hooks(&add_buddy_hooks(&json!({}), DIR, 1)), json!({}));
    }

    #[test]
    fn status_tracks_folder_and_port() {
        let s = add_buddy_hooks(&json!({}), DIR, 47321);
        assert_eq!(hook_status(&json!({}), DIR, 47321), HookStatus::Missing);
        assert_eq!(hook_status(&s, DIR, 47321), HookStatus::Installed);
        assert_eq!(hook_status(&s, "D:\\other", 47321), HookStatus::Outdated);
        assert_eq!(hook_status(&s, DIR, 5000), HookStatus::Outdated);
        // the old Node hook counts as ours but outdated
        let old = json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "node C:/x/hook/buddy-hook.js"}]}]}});
        assert_eq!(hook_status(&old, DIR, 47321), HookStatus::Outdated);
    }

    #[test]
    fn apply_backs_up_writes_atomically_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, "{\n  \"theme\": \"dark\"\n}\n").unwrap();
        let backup = apply_hooks(&file, Action::Install, DIR, 47321).unwrap().unwrap();
        assert!(Path::new(&backup).exists());
        assert!(fs::read_to_string(&file).unwrap().contains("buddy-hook.cmd"));
        assert_eq!(apply_hooks(&file, Action::Install, DIR, 47321).unwrap(), None);
        apply_hooks(&file, Action::Uninstall, DIR, 47321).unwrap();
        assert_eq!(read_settings(&file).unwrap(), json!({"theme": "dark"}));
    }

    #[test]
    fn broken_settings_are_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, "{ not json").unwrap();
        assert!(apply_hooks(&file, Action::Install, DIR, 47321).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ not json");
    }
}
