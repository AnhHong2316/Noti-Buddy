//! Character folders (`character.json` schema 1 + media named after their state); port of characters.ts.

use crate::media_kind::MediaKind;
use crate::session_store::{State, STATES};
use serde_json::Value;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// Use VP9 WebM with an alpha channel for transparent motion; MP4 has no transparency.
const VIDEO_EXTS: [&str; 2] = [".webm", ".mp4"];
pub const MEDIA_EXTS: [&str; 9] = [".gif", ".png", ".webp", ".apng", ".svg", ".jpg", ".jpeg", ".webm", ".mp4"];
const ANIMATED_EXTS: [&str; 3] = [".gif", ".webp", ".apng"];
const SOUND_EXTS: [&str; 3] = [".wav", ".mp3", ".ogg"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    None,
    Bob,
    Hop,
    Nudge,
    Type,
    Look,
}

impl Motion {
    pub fn as_str(self) -> &'static str {
        match self {
            Motion::None => "none",
            Motion::Bob => "bob",
            Motion::Hop => "hop",
            Motion::Nudge => "nudge",
            Motion::Type => "type",
            Motion::Look => "look",
        }
    }

    pub fn parse(s: &str) -> Option<Motion> {
        [Motion::None, Motion::Bob, Motion::Hop, Motion::Nudge, Motion::Type, Motion::Look].into_iter().find(|m| m.as_str() == s)
    }

    fn from_value(v: Option<&Value>) -> Option<Motion> {
        v.and_then(Value::as_str).and_then(Motion::parse)
    }
}

/// Kind of a stored media file (a sniffed file is never "unknown" once it is part of a character).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Animated,
    Static,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Video => "video",
            Kind::Animated => "animated",
            Kind::Static => "static",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        [Kind::Video, Kind::Animated, Kind::Static].into_iter().find(|k| k.as_str() == s)
    }

    pub fn from_media(k: MediaKind) -> Option<Kind> {
        match k {
            MediaKind::Video => Some(Kind::Video),
            MediaKind::Animated => Some(Kind::Animated),
            MediaKind::Static => Some(Kind::Static),
            MediaKind::Unknown => None,
        }
    }
}

/// Motion for still images that the state does not set explicitly.
fn static_motion(state: State) -> Motion {
    match state {
        State::Idle => Motion::Bob,
        State::Working => Motion::Type,
        State::Waiting => Motion::Nudge,
        State::Done => Motion::Hop,
        State::Error => Motion::Nudge,
    }
}

#[derive(Clone, Debug)]
pub struct StateMedia {
    /// File name inside the character folder.
    pub file: String,
    pub is_video: bool,
    pub kind: Kind,
    pub motion: Motion,
    /// True when the state has no media of its own and shows idle; the renderer overlays a state badge.
    pub fallback: bool,
    /// True when character.json sets the motion (otherwise it is the automatic one).
    pub manual: bool,
}

#[derive(Clone, Debug)]
pub struct Character {
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub scale: f64,
    /// Completed sessions needed before it can be used (0 = always available).
    pub unlock: u32,
    /// Absolute folder of the character.
    pub dir: PathBuf,
    /// Shipped with the app (cannot be removed from the picker).
    pub builtin: bool,
    /// A built-in character replaced by the user's edited copy (same id, in the user folder).
    pub over_ride: bool,
    pub states: [StateMedia; 5],
    /// Optional custom sounds, relative to `dir`: ("done" | "waiting", "sounds/done.mp3").
    pub sounds: Vec<(&'static str, String)>,
}

impl Character {
    pub fn state(&self, s: State) -> &StateMedia {
        &self.states[s.index()]
    }
}

#[derive(Debug, Clone)]
pub struct CharacterError(pub String);

impl fmt::Display for CharacterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CharacterError {}

impl From<std::io::Error> for CharacterError {
    fn from(e: std::io::Error) -> Self {
        CharacterError(e.to_string())
    }
}

/// ASCII slug; drops Vietnamese diacritics ("Mèo Đen" → "meo-den").
pub fn slugify(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.nfd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)) {
        let c = if c == 'đ' || c == 'Đ' { 'd' } else { c };
        for l in c.to_lowercase() {
            if l.is_ascii_alphanumeric() {
                if dash && !out.is_empty() {
                    out.push('-');
                }
                dash = false;
                out.push(l);
            } else {
                dash = true;
            }
        }
    }
    out
}

/// Explicit motion wins; videos and animated images move by themselves; still images get a per-state default.
pub fn resolve_motion(state: State, kind: Kind, explicit: Option<Motion>) -> Motion {
    if let Some(m) = explicit {
        return m;
    }
    if kind == Kind::Static {
        static_motion(state)
    } else {
        Motion::None
    }
}

pub fn ext_of(file: &str) -> String {
    Path::new(file).extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default()
}

pub fn is_video_file(file: &str) -> bool {
    VIDEO_EXTS.contains(&ext_of(file).as_str())
}

pub fn is_media_file(file: &str) -> bool {
    MEDIA_EXTS.contains(&ext_of(file).as_str())
}

fn kind_from_ext(file: &str) -> Kind {
    let ext = ext_of(file);
    if VIDEO_EXTS.contains(&ext.as_str()) {
        Kind::Video
    } else if ANIMATED_EXTS.contains(&ext.as_str()) {
        Kind::Animated
    } else {
        Kind::Static
    }
}

/// True for a plain media file name inside the folder; config must never point elsewhere on disk.
fn is_safe_file(dir: &Path, name: &str) -> bool {
    let plain = Path::new(name).file_name().map_or(false, |f| f.to_string_lossy() == name);
    if name.is_empty() || !plain || name == "." || name == ".." || name.contains(':') {
        return false;
    }
    is_media_file(name) && dir.join(name).is_file()
}

fn find_file(dir: &Path, base: &str, exts: &[&str]) -> Option<String> {
    exts.iter().map(|e| format!("{base}{e}")).find(|f| dir.join(f).exists())
}

/// Validates a character.json (current schema or the old flat one with a top-level "motion" map)
/// against the files in `dir`. Errors when the character is unusable (no idle media).
pub fn normalize(raw: &Value, dir: &Path) -> Result<Character, CharacterError> {
    let r = raw.as_object().ok_or_else(|| CharacterError("character.json is not an object".into()))?;
    let raw_states = r.get("states").and_then(Value::as_object);
    let legacy_motion = r.get("motion").and_then(Value::as_object);

    let mut own: [Option<(String, Kind)>; 5] = Default::default();
    let mut explicit: [Option<Motion>; 5] = [None; 5];
    for s in STATES {
        let v = raw_states.and_then(|m| m.get(s.as_str()));
        // A state may be a bare file name or an object.
        let (file_field, kind_field, motion_field): (Option<&str>, Option<&str>, Option<&Value>) = match v {
            Some(Value::String(f)) => (Some(f.as_str()), None, None),
            Some(Value::Object(o)) => (o.get("file").and_then(Value::as_str), o.get("kind").and_then(Value::as_str), o.get("motion")),
            _ => (None, None, None),
        };
        explicit[s.index()] = Motion::from_value(motion_field).or_else(|| Motion::from_value(legacy_motion.and_then(|m| m.get(s.as_str()))));
        let file = file_field
            .filter(|f| is_safe_file(dir, f))
            .map(str::to_owned)
            .or_else(|| find_file(dir, s.as_str(), &MEDIA_EXTS));
        let Some(file) = file else { continue };
        let kind = kind_field.and_then(Kind::parse).unwrap_or_else(|| kind_from_ext(&file));
        own[s.index()] = Some((file, kind));
    }
    let idle = own[State::Idle.index()].clone().ok_or_else(|| CharacterError(format!("no idle media in {}", dir.display())))?;

    let states: [StateMedia; 5] = std::array::from_fn(|i| {
        let s = STATES[i];
        // A missing state shows idle; its own explicit motion (if any) still applies.
        let (file, kind) = own[i].clone().unwrap_or_else(|| idle.clone());
        StateMedia {
            is_video: is_video_file(&file),
            motion: resolve_motion(s, kind, explicit[i]),
            fallback: own[i].is_none(),
            manual: explicit[i].is_some(),
            file,
            kind,
        }
    });

    let text = |k: &str| r.get(k).and_then(Value::as_str).map(|s| s.trim().to_owned()).unwrap_or_default();
    let name = text("name");
    let dir_name = dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let id = [slugify(&text("id")), slugify(&name), slugify(&dir_name)]
        .into_iter()
        .find(|s| !s.is_empty())
        .ok_or_else(|| CharacterError(format!("cannot derive an id for {}", dir.display())))?;

    let mut sounds = vec![];
    for s in ["done", "waiting"] {
        if let Some(f) = find_file(&dir.join("sounds"), s, &SOUND_EXTS) {
            sounds.push((s, format!("sounds/{f}")));
        }
    }

    Ok(Character {
        name: if name.is_empty() { id.clone() } else { name },
        id,
        author: text("author"),
        description: text("description"),
        scale: r.get("scale").and_then(Value::as_f64).filter(|s| *s > 0.0 && *s <= 5.0).unwrap_or(1.0),
        unlock: unlock_of(r.get("unlock")),
        dir: dir.to_path_buf(),
        builtin: false,
        over_ride: false,
        states,
        sounds,
    })
}

/// `"unlock": { "sessions": N }` → N (whole, non-negative); anything else → 0 (always available).
fn unlock_of(v: Option<&Value>) -> u32 {
    v.and_then(|u| u.get("sessions")).and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0).map_or(0, |n| n.floor().min(u32::MAX as f64) as u32)
}

/// Reads and normalizes one character folder. A missing character.json is allowed (files named by state).
pub fn load_character_dir(dir: &Path) -> Result<Character, CharacterError> {
    let file = dir.join("character.json");
    let raw = if file.exists() {
        let text = fs::read_to_string(&file)?;
        serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| CharacterError(format!("invalid character.json in {}: {e}", dir.display())))?
    } else {
        Value::Object(Default::default())
    };
    normalize(&raw, dir)
}

#[derive(Clone, Debug)]
pub struct CharacterRoot {
    pub dir: PathBuf,
    pub builtin: bool,
}

/// Loads every character under the roots, in order (built-in first). A user character with the id of a
/// built-in one is the user's edited copy and replaces it. Broken characters and other duplicate ids
/// are skipped and logged instead of failing the whole list.
pub fn load_characters(roots: &[CharacterRoot], log: &dyn Fn(String)) -> Vec<Character> {
    let mut out: Vec<Character> = vec![];
    let mut seen: Vec<String> = vec![];
    for root in roots {
        let Ok(entries) = fs::read_dir(&root.dir) else { continue }; // root does not exist yet
        let mut dirs: Vec<(String, PathBuf)> = entries
            .filter_map(Result::ok)
            .filter(|d| d.file_type().map_or(false, |t| t.is_dir()))
            .map(|d| (d.file_name().to_string_lossy().into_owned(), d.path()))
            // Dot folders hold migration staging/backups.
            .filter(|(n, _)| !n.starts_with('.'))
            .collect();
        dirs.sort_by_key(|(n, _)| n.to_lowercase());
        for (_, path) in dirs {
            match load_character_dir(&path) {
                Ok(c) => {
                    if !root.builtin {
                        if let Some(prev) = out.iter().position(|x| x.id == c.id) {
                            if out[prev].builtin && !out[prev].over_ride {
                                out[prev] = Character { builtin: true, over_ride: true, ..c };
                                continue;
                            }
                        }
                    }
                    if seen.contains(&c.id) {
                        log(format!("[characters] skipped {}: id \"{}\" already used", c.dir.display(), c.id));
                        continue;
                    }
                    seen.push(c.id.clone());
                    out.push(Character { builtin: root.builtin, ..c });
                }
                Err(e) => log(format!("[characters] skipped {}: {e}", path.display())),
            }
        }
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    pub fn touch(dir: &Path, name: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), b"x").unwrap();
    }

    #[test]
    fn slugify_drops_diacritics() {
        assert_eq!(slugify("Mèo Đen"), "meo-den");
        assert_eq!(slugify("  --Hello, World!-- "), "hello-world");
        assert_eq!(slugify("!!!"), "");
    }

    #[test]
    fn files_named_after_states_work_without_manifest() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("Cho Con");
        touch(&dir, "idle.png");
        touch(&dir, "done.webm");
        let c = load_character_dir(&dir).unwrap();
        assert_eq!(c.id, "cho-con");
        assert_eq!(c.state(State::Idle).file, "idle.png");
        assert!(!c.state(State::Done).fallback && c.state(State::Done).is_video);
        let working = c.state(State::Working);
        assert!(working.fallback && working.file == "idle.png");
        // still images move by themselves per state; videos do not
        assert_eq!((working.motion, c.state(State::Done).motion), (Motion::Type, Motion::None));
    }

    #[test]
    fn manifest_sets_motion_scale_unlock_and_ignores_unsafe_files() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), "idle.png");
        touch(d.path(), "w.gif");
        let raw = json!({
            "schema": 1, "id": "Bear", "name": "Sociu Bear", "scale": 0.6, "unlock": {"sessions": 5.7},
            "states": {
                "idle": {"file": "idle.png", "motion": "hop"},
                "working": {"file": "w.gif"},
                "done": {"file": "..\\evil.png"},
                "error": "w.gif"
            }
        });
        let c = normalize(&raw, d.path()).unwrap();
        assert_eq!((c.id.as_str(), c.name.as_str(), c.scale, c.unlock), ("bear", "Sociu Bear", 0.6, 5));
        assert_eq!((c.state(State::Idle).motion, c.state(State::Idle).manual), (Motion::Hop, true));
        assert_eq!(c.state(State::Working).kind, Kind::Animated);
        assert!(c.state(State::Done).fallback); // unsafe file name → shows idle
        assert_eq!(c.state(State::Error).file, "w.gif");
    }

    #[test]
    fn legacy_flat_motion_map_is_honoured() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), "idle.png");
        let c = normalize(&json!({"motion": {"idle": "look"}}), d.path()).unwrap();
        assert_eq!(c.state(State::Idle).motion, Motion::Look);
    }

    #[test]
    fn unusable_without_idle() {
        let d = tempfile::tempdir().unwrap();
        touch(d.path(), "done.png");
        assert!(load_character_dir(d.path()).is_err());
    }

    #[test]
    fn user_copy_overrides_builtin_and_duplicates_are_skipped() {
        let d = tempfile::tempdir().unwrap();
        let (builtin, user) = (d.path().join("b"), d.path().join("u"));
        touch(&builtin.join("bear"), "idle.png");
        touch(&builtin.join("cat"), "idle.png");
        touch(&user.join("bear"), "idle.png");
        touch(&user.join("cat2"), "idle.png");
        fs::write(user.join("cat2").join("character.json"), r#"{"id":"cat"}"#).unwrap();
        touch(&user.join("broken"), "readme.txt");
        touch(&user.join(".trash-x"), "idle.png");
        let msgs = std::cell::RefCell::new(vec![]);
        let list = load_characters(
            &[CharacterRoot { dir: builtin, builtin: true }, CharacterRoot { dir: user.clone(), builtin: false }],
            &|m| msgs.borrow_mut().push(m),
        );
        let ids: Vec<_> = list.iter().map(|c| (c.id.as_str(), c.builtin, c.over_ride)).collect();
        assert_eq!(ids, vec![("bear", true, true), ("cat", true, true)]);
        assert_eq!(list[0].dir, user.join("bear"));
        assert!(msgs.borrow().iter().any(|m| m.contains("broken")));
    }
}
