use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

/// The port Claude Buddy has always used; Agent Console and the hooks post here.
pub const DEFAULT_PORT: u16 = 47321;
/// Themes the menu and the picker offer: (id, name shown).
pub const THEMES: [(&str, &str); 2] = [("default", "Mặc định"), ("christmas", "Giáng sinh")];

/// A known theme id, or "default" for anything else.
pub fn theme_id(raw: &str) -> &'static str {
    THEMES.iter().map(|(id, _)| *id).find(|id| *id == raw).unwrap_or("default")
}

/// The theme after this one.
#[cfg_attr(not(test), allow(dead_code))]
pub fn next_theme(current: &str) -> &'static str {
    let i = THEMES.iter().position(|(id, _)| *id == theme_id(current)).unwrap_or(0);
    THEMES[(i + 1) % THEMES.len()].0
}
const OLD_CHARACTERS: [&str; 3] = ["mochi", "meo-muop", "gau-bo"];
/// What the small, normal and large sizes scale the character by.
pub const SIZE_FACTORS: [f32; 3] = [0.75, 1.0, 1.25];
/// Wheel zoom never goes below this; the top is wherever the character fills the screen.
pub const MIN_ZOOM: f32 = 0.5;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub port: u16,
    pub position: Option<(i32, i32)>,
    pub muted: bool,
    pub toasts: bool,
    pub character: String,
    /// How far the character sits from its usual spot inside the window, in logical pixels: past a screen
    /// edge the window stops and the character keeps going, so it can reach every edge.
    pub shift: f32,
    pub lift: f32,
    /// Character size: 0 small, 1 normal, 2 large.
    pub size: u8,
    /// What the character is actually scaled by: one of the sizes above, or wherever the wheel left it.
    pub zoom: f32,
    /// Get out of the way of full-screen apps and presentations.
    pub auto_hide: bool,
    /// See-through window backgrounds, where Windows offers them.
    pub translucent: bool,
    /// The first-run "connect to Claude Code?" question has been asked.
    pub asked_hooks: bool,
    /// "vi", "en", or "auto" to follow Windows.
    pub language: String,
    /// Skills going off by themselves as the sessions' state changes. None follows the character.
    pub auto_skills: Option<bool>,
    /// How long the sessions work before shadow clones come out to help.
    pub auto_clone_secs: u32,
    /// Install new releases by itself.
    pub auto_update: bool,
    /// Look of the windows: "default" or "christmas".
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            port: DEFAULT_PORT,
            position: None,
            muted: false,
            toasts: true,
            character: "default".into(),
            shift: 0.0,
            lift: 0.0,
            size: 1,
            zoom: 1.0,
            auto_hide: true,
            translucent: true,
            asked_hooks: false,
            language: "vi".into(), // Claude Buddy V2 was Vietnamese throughout
            auto_skills: None,
            auto_clone_secs: 20,
            // Updates come from this repo's own builds, not the upstream release feed.
            auto_update: false,
            theme: "default".into(),
        }
    }
}

/// What the settings page can change.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Setting {
    Hooks,
    Sound,
    Toasts,
    Autostart,
    AutoHide,
    Translucent,
    /// Index into `THEMES`.
    Theme(u8),
    Size(u8),
    /// 0 follows the system, 1 Vietnamese, 2 English.
    Language(u8),
    ResetPosition,
    Folder,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub struct SettingsView {
    pub hooks: bool,
    pub sound: bool,
    pub toasts: bool,
    pub autostart: bool,
    pub auto_hide: bool,
    pub translucent: bool,
    /// Index into `THEMES`.
    pub theme: u8,
    pub size: u8,
    pub language: u8,
}

pub fn dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CLAUDE_BUDDY_HOME").or_else(|| std::env::var_os("CLAUDE_BUDDY_RS_HOME")) {
        return PathBuf::from(d);
    }
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default())
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home().join(".config"), PathBuf::from)
    };
    base.join("claude-buddy")
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default())
}

pub fn user_root() -> PathBuf {
    dir().join("characters")
}

/// Characters installed with the app (`<exe folder>\characters`), read-only. CLAUDE_BUDDY_BUILTIN points elsewhere,
/// e.g. at the repo's `characters` folder while developing.
pub fn builtin_root() -> PathBuf {
    if let Some(d) = std::env::var_os("CLAUDE_BUDDY_BUILTIN") {
        return PathBuf::from(d);
    }
    std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.join("characters"))).unwrap_or_default()
}

fn parse(text: &str) -> Config {
    let d = Config::default();
    let Ok(j) = serde_json::from_str::<Value>(text) else { return d };
    let flag = |k: &str, def| j.get(k).and_then(Value::as_bool).unwrap_or(def);
    let int = |k: &str| j.get(k).and_then(Value::as_i64).and_then(|v| i32::try_from(v).ok());
    let size = j.get("size").and_then(Value::as_u64).map_or(d.size, |v| v.min(2) as u8);
    Config {
        port: j.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0).unwrap_or(d.port),
        // V2 wrote {"position":{"x":..,"y":..}} (floats); older files had top-level x / y.
        position: j
            .get("position")
            .and_then(|p| Some((p.get("x")?.as_f64()?.round() as i32, p.get("y")?.as_f64()?.round() as i32)))
            .or_else(|| int("x").zip(int("y"))),
        muted: flag("muted", d.muted),
        toasts: flag("toasts", d.toasts),
        character: match j.get("character") {
            Some(Value::String(id)) if !id.is_empty() => id.clone(),
            // Before custom characters this was an index into the built-in list.
            Some(Value::Number(n)) => OLD_CHARACTERS.get(n.as_u64().unwrap_or(0) as usize).unwrap_or(&OLD_CHARACTERS[0]).to_string(),
            _ => d.character,
        },
        shift: j.get("shift").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        lift: j.get("lift").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        size,
        // Files from before wheel zoom only have the size.
        zoom: j.get("zoom").and_then(Value::as_f64).map(|z| z as f32).filter(|z| z.is_finite() && *z >= MIN_ZOOM).unwrap_or(SIZE_FACTORS[size as usize]),
        auto_hide: flag("autoHide", d.auto_hide),
        translucent: flag("translucent", d.translucent),
        asked_hooks: flag("askedHooks", flag("hooksAsked", d.asked_hooks)),
        language: j.get("language").and_then(Value::as_str).unwrap_or(&d.language).to_string(),
        auto_skills: j.get("autoSkills").and_then(Value::as_bool),
        auto_clone_secs: j.get("autoCloneSeconds").and_then(Value::as_u64).map_or(d.auto_clone_secs, |s| s.clamp(1, 3600) as u32),
        auto_update: flag("autoUpdate", d.auto_update),
        theme: theme_id(j.get("theme").and_then(Value::as_str).unwrap_or("default")).to_string(),
    }
}

fn serialize(c: &Config) -> String {
    let mut j = json!({
        "port": c.port,
        "muted": c.muted,
        "toasts": c.toasts,
        "character": c.character,
        "shift": c.shift,
        "lift": c.lift,
        "size": c.size,
        "zoom": c.zoom,
        "autoHide": c.auto_hide,
        "translucent": c.translucent,
        "askedHooks": c.asked_hooks,
        "language": c.language,
        "autoCloneSeconds": c.auto_clone_secs,
        "autoUpdate": c.auto_update,
        "theme": c.theme,
    });
    if let Some(on) = c.auto_skills {
        j["autoSkills"] = json!(on);
    }
    if let Some((x, y)) = c.position {
        j["position"] = json!({ "x": x, "y": y });
    }
    serde_json::to_string_pretty(&j).unwrap_or_default()
}

/// Our keys written over the file's existing ones, so keys another version wrote (V1/V2 extras) survive a save.
fn merge(existing: &str, ours: &str) -> String {
    let mut base = serde_json::from_str::<Value>(existing.trim_start_matches('\u{feff}')).ok().filter(Value::is_object).unwrap_or_else(|| json!({}));
    if let (Some(b), Ok(Value::Object(o))) = (base.as_object_mut(), serde_json::from_str::<Value>(ours)) {
        // Old top-level x / y give way to "position"; optional keys we left out are really unset.
        for k in ["x", "y", "position", "autoSkills"] {
            if !o.contains_key(k) {
                b.shift_remove(k);
            }
        }
        for (k, v) in o {
            b.insert(k, v);
        }
    }
    serde_json::to_string_pretty(&base).unwrap_or_default()
}

impl Config {
    pub fn load() -> Config {
        fs::read_to_string(dir().join("config.json")).map_or_else(|_| Config::default(), |t| parse(t.trim_start_matches('\u{feff}')))
    }

    /// Losing a setting is not worth interrupting the user for.
    pub fn save(&self) {
        let d = dir();
        let _ = fs::create_dir_all(&d);
        let tmp = d.join("config.json.tmp");
        let existing = fs::read_to_string(d.join("config.json")).unwrap_or_default();
        if fs::write(&tmp, merge(&existing, &serialize(self))).is_ok() {
            let _ = fs::rename(&tmp, d.join("config.json"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let c = Config { port: 5000, position: Some((-20, 300)), muted: true, toasts: false, character: "bear".into(), shift: -12.0, lift: 40.0, size: 2, zoom: 3.5, auto_hide: false, translucent: false, asked_hooks: true, language: "en".into(), auto_skills: Some(false), auto_clone_secs: 45, auto_update: false, theme: "christmas".into() };
        assert_eq!(parse(&serialize(&c)), c);
        let c = Config { auto_skills: None, ..c };
        assert_eq!(parse(&serialize(&c)), c);
    }

    #[test]
    fn zoom_falls_back_to_the_size() {
        assert_eq!(parse(r#"{"size":2}"#).zoom, 1.25);
        assert_eq!(parse(r#"{"size":0,"zoom":0.1}"#).zoom, 0.75);
        assert_eq!(parse(r#"{"size":0,"zoom":4}"#).zoom, 4.0);
    }

    #[test]
    fn broken_or_partial_files_fall_back_to_defaults() {
        assert_eq!(parse("not json"), Config::default());
        let c = parse(r#"{"muted":true,"port":0}"#);
        assert!(c.muted);
        assert_eq!(c.port, DEFAULT_PORT);
    }

    #[test]
    fn old_numeric_characters_keep_working() {
        assert_eq!(parse(r#"{"character":2}"#).character, "gau-bo");
        assert_eq!(parse(r#"{"character":99}"#).character, "mochi");
    }

    #[test]
    fn reads_the_v2_file_and_keeps_its_other_keys() {
        let v2 = r#"{"port":47321,"character":"cappo-dog","muted":false,"toasts":true,"launchAtLogin":true,"autoHide":true,"position":{"x":3320.0,"y":594.0},"shift":28.0,"lift":0.0,"theme":"christmas","hooksAsked":true}"#;
        let c = parse(v2);
        assert_eq!((c.port, c.character.as_str(), c.position, c.theme.as_str(), c.asked_hooks), (47321, "cappo-dog", Some((3320, 594)), "christmas", true));
        let merged: Value = serde_json::from_str(&merge(v2, &serialize(&c))).unwrap();
        assert_eq!(merged["launchAtLogin"], true);
        assert_eq!(merged["position"], json!({ "x": 3320, "y": 594 }));
        assert_eq!(parse(&merge(v2, &serialize(&c))), c);
    }

    #[test]
    fn themes_cycle_and_unknown_ones_fall_back() {
        assert_eq!(parse(r#"{"theme":"halloween"}"#).theme, "default");
        assert_eq!(next_theme("default"), "christmas");
        assert_eq!(next_theme("christmas"), "default");
    }
}
