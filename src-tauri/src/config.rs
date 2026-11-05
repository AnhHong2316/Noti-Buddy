//! `config.json` in the V1 format. Keys V2 does not know are kept, so V1 can still read the file back.

use crate::util::atomic_write;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BuddyConfig {
    pub port: u16,
    pub character: String,
    pub muted: bool,
    pub toasts: bool,
    #[serde(rename = "launchAtLogin")]
    pub launch_at_login: bool,
    /// The first-run "connect to Claude Code?" question was answered.
    #[serde(rename = "hooksAsked", skip_serializing_if = "Option::is_none")]
    pub hooks_asked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    /// Horizontal offset of the character inside the window (non-zero when pushed against a screen edge).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shift: Option<f64>,
    /// How far the character is raised inside the window (non-zero when pushed against the top edge).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lift: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for BuddyConfig {
    fn default() -> Self {
        BuddyConfig {
            port: 47321,
            character: "default".into(),
            muted: false,
            toasts: true,
            launch_at_login: false,
            hooks_asked: None,
            position: None,
            shift: None,
            lift: None,
            extra: Map::new(),
        }
    }
}

/// Missing or unreadable file → defaults, like V1.
pub fn load_config(file: &Path) -> BuddyConfig {
    let Ok(text) = fs::read_to_string(file) else { return BuddyConfig::default() };
    serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_else(|e| {
        crate::warn!("[config] {} is not usable ({e}); using defaults", file.display());
        BuddyConfig::default()
    })
}

pub fn save_config(file: &Path, cfg: &BuddyConfig) {
    let body = serde_json::to_string_pretty(cfg).unwrap_or_default();
    if let Err(e) = atomic_write(file, body.as_bytes()) {
        crate::error!("[config] cannot save {}: {e}", file.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_v1_file_and_keeps_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("config.json");
        fs::write(&f, r#"{"port":5000,"character":"bear","muted":true,"position":{"x":10,"y":20},"shift":3,"somethingNew":[1,2]}"#).unwrap();
        let c = load_config(&f);
        assert_eq!((c.port, c.character.as_str(), c.muted, c.toasts), (5000, "bear", true, true));
        assert_eq!(c.position, Some(Position { x: 10.0, y: 20.0 }));
        save_config(&f, &c);
        let back: Value = serde_json::from_str(&fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(back["somethingNew"], serde_json::json!([1, 2]));
        assert_eq!(back["launchAtLogin"], false);
    }

    #[test]
    fn missing_or_broken_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_config(&dir.path().join("nope.json")).port, 47321);
        let f = dir.path().join("bad.json");
        fs::write(&f, "{oops").unwrap();
        assert_eq!(load_config(&f).character, "default");
    }
}
