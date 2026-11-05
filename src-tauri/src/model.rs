//! Everything the app knows, with no window or tray in sight: config, characters, sessions, stats and the JSON
//! payloads the renderers display. The Tauri layer (app.rs) only moves these between Rust and the webviews.

use crate::asset_protocol::asset_url;
use crate::characters::{load_characters, Character, CharacterRoot};
use crate::config::{load_config, save_config, BuddyConfig};
use crate::migrate::{migrate_character_root, migrate_config};
use crate::session_store::{Session, SessionStore, State, STATES};
use crate::session_title::SessionTitles;
use crate::stats::{is_locked, Stats};
use crate::status_text::{detail_of, history_of, line_of, name_of, status_of};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// Where everything lives. `user_data` is `%APPDATA%\claude-buddy`, the same folder V1 used.
#[derive(Clone, Debug)]
pub struct Paths {
    pub user_data: PathBuf,
    pub config_file: PathBuf,
    pub stats_file: PathBuf,
    pub user_chars: PathBuf,
    /// Characters shipped with the app.
    pub builtin_chars: PathBuf,
    /// Thumbnails of characters whose folder is read-only (e.g. installed under Program Files).
    pub thumbs: PathBuf,
    pub log_dir: PathBuf,
    /// Hook and helper scripts.
    pub hook_dir: PathBuf,
    /// `~/.claude/settings.json` (or `$CLAUDE_CONFIG_DIR/settings.json`).
    pub claude_settings: PathBuf,
}

impl Paths {
    pub fn new(user_data: PathBuf, builtin_chars: PathBuf, hook_dir: PathBuf, claude_settings: PathBuf) -> Paths {
        Paths {
            config_file: user_data.join("config.json"),
            stats_file: user_data.join("stats.json"),
            user_chars: user_data.join("characters"),
            thumbs: user_data.join("thumbs"),
            log_dir: user_data.join("logs"),
            user_data,
            builtin_chars,
            hook_dir,
            claude_settings,
        }
    }

    pub fn roots(&self) -> Vec<CharacterRoot> {
        vec![CharacterRoot { dir: self.builtin_chars.clone(), builtin: true }, CharacterRoot { dir: self.user_chars.clone(), builtin: false }]
    }
}

/// One-time upgrade of legacy character folders and of a character kept inside the shared config.
pub fn run_migrations(paths: &Paths) {
    let log = |m: String| crate::info!("{m}");
    // Config first: its mapping describes the files of a legacy folder better than the folder alone.
    migrate_config(&paths.config_file, &paths.user_chars, &paths.builtin_chars, &log);
    let mut renamed = migrate_character_root(&paths.builtin_chars, &log);
    renamed.extend(migrate_character_root(&paths.user_chars, &log));
    let mut cfg = load_config(&paths.config_file);
    if let Some((_, new_id)) = renamed.iter().find(|(old, _)| *old == cfg.character) {
        cfg.character = new_id.clone();
        save_config(&paths.config_file, &cfg);
    }
}

pub struct Core {
    pub paths: Paths,
    pub config: BuddyConfig,
    pub characters: Vec<Character>,
    /// Id of the character in use.
    pub current: String,
    pub store: SessionStore,
    pub titles: SessionTitles,
    pub stats: Stats,
    /// While the pet is dragged: where the window would be with the character in its usual spot.
    pub drag: Option<(f64, f64)>,
}

fn mtime_ms(p: &Path) -> Option<f64> {
    let t = fs::metadata(p).ok()?.modified().ok()?;
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as f64)
}

impl Core {
    /// Loads config and characters; None when no usable character exists at all.
    pub fn new(paths: Paths) -> Option<Core> {
        run_migrations(&paths);
        let config = load_config(&paths.config_file);
        let characters = load_characters(&paths.roots(), &|m| crate::warn!("{m}"));
        let stats = Stats::new(&paths.stats_file);
        let mut core = Core {
            paths,
            current: String::new(),
            config,
            characters,
            store: SessionStore::default(),
            titles: SessionTitles::default(),
            stats,
            drag: None,
        };
        core.current = core.find_character(&core.config.character.clone())?.id.clone();
        Some(core)
    }

    pub fn reload_characters(&mut self) {
        self.characters = load_characters(&self.paths.roots(), &|m| crate::warn!("{m}"));
    }

    /// The chosen character, else the built-in default, else anything usable.
    pub fn find_character(&self, id: &str) -> Option<&Character> {
        self.characters.iter().find(|c| c.id == id).or_else(|| self.characters.iter().find(|c| c.id == "default")).or_else(|| self.characters.first())
    }

    pub fn character(&self) -> &Character {
        self.find_character(&self.current).expect("a character is always loaded")
    }

    pub fn persist(&self) {
        save_config(&self.paths.config_file, &self.config);
    }

    pub fn is_locked(&self, c: &Character) -> bool {
        is_locked(c.unlock, self.stats.sessions()) && c.id != self.current
    }

    pub fn persist_position(&mut self, x: f64, y: f64) {
        self.config.position = Some(crate::config::Position { x: x.round(), y: y.round() });
        self.persist();
    }

    // ---- assets ----

    pub fn thumb_file(&self, c: &Character) -> Option<PathBuf> {
        [c.dir.join("thumb.png"), self.paths.thumbs.join(format!("{}.png", c.id))].into_iter().find(|p| p.exists())
    }

    pub fn asset_dir(&self, id: &str) -> Option<PathBuf> {
        self.characters.iter().find(|c| c.id == id).map(|c| c.dir.clone())
    }

    fn url_of(&self, c: &Character, file: &str) -> String {
        asset_url(&c.id, file, mtime_ms(&c.dir.join(file)))
    }

    fn thumb_url(&self, c: &Character) -> Value {
        match self.thumb_file(c) {
            Some(f) => json!(asset_url(&c.id, "thumb.png", mtime_ms(&f))),
            None => Value::Null,
        }
    }

    /// Stores a thumbnail the renderer drew; only PNGs of a sane size, for characters we know.
    pub fn save_thumb(&self, id: &str, png: &[u8]) -> bool {
        let Some(c) = self.characters.iter().find(|x| x.id == id) else { return false };
        if png.len() > 2_000_000 || png.len() < 8 || png[..4] != [0x89, b'P', b'N', b'G'] {
            return false;
        }
        if fs::write(c.dir.join("thumb.png"), png).is_ok() {
            return true;
        }
        let _ = fs::create_dir_all(&self.paths.thumbs);
        fs::write(self.paths.thumbs.join(format!("{id}.png")), png).is_ok()
    }

    // ---- payloads for the renderers ----

    pub fn character_payload(&self) -> Value {
        let c = self.character();
        let states: serde_json::Map<String, Value> = STATES
            .iter()
            .map(|s| {
                let m = c.state(*s);
                (
                    s.as_str().to_owned(),
                    json!({ "url": self.url_of(c, &m.file), "type": if m.is_video { "video" } else { "image" }, "kind": m.kind.as_str(), "motion": m.motion.as_str(), "fallback": m.fallback }),
                )
            })
            .collect();
        let sounds: serde_json::Map<String, Value> = c.sounds.iter().map(|(k, f)| ((*k).to_owned(), json!(self.url_of(c, f)))).collect();
        json!({ "id": c.id, "name": c.name, "scale": c.scale, "states": states, "sounds": sounds })
    }

    /// Characters that have no thumbnail yet; the pet renderer draws one (first idle frame) for each.
    pub fn thumb_requests(&self) -> Vec<Value> {
        self.characters
            .iter()
            .filter(|c| self.thumb_file(c).is_none())
            .map(|c| {
                let idle = c.state(State::Idle);
                json!({ "id": c.id, "url": self.url_of(c, &idle.file), "type": if idle.is_video { "video" } else { "image" }, "kind": idle.kind.as_str() })
            })
            .collect()
    }

    fn with_text(s: &Session) -> Value {
        let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            // Display text is composed here (status_text.rs) so toasts, bubble and panel say the same thing.
            o.insert("line".into(), json!(line_of(s)));
            o.insert("name".into(), json!(name_of(s)));
            o.insert("status".into(), json!(status_of(s)));
            if let Some(d) = detail_of(s) {
                o.insert("detail".into(), json!(d));
            }
            if let Some(h) = history_of(s) {
                o.insert("history".into(), json!(h));
            }
        }
        v
    }

    pub fn state_payload(&self) -> Value {
        let (state, top) = self.store.overall();
        json!({
            "overall": { "state": state.as_str(), "top": top.as_ref().map(Self::with_text) },
            "sessions": self.store.list().iter().map(Self::with_text).collect::<Vec<_>>(),
            "muted": self.config.muted,
        })
    }

    pub fn tray_tooltip(&self) -> String {
        let (state, top) = self.store.overall();
        let label = match state {
            State::Idle => "Rảnh",
            State::Working => "Đang chạy",
            State::Waiting => "Cần bạn",
            State::Done => "Đã xong",
            State::Error => "Lỗi",
        };
        match top {
            Some(t) => format!("Claude Buddy — {label} ({})", t.label),
            None => format!("Claude Buddy — {label}"),
        }
    }

    pub fn picker_list(&self) -> Value {
        let sessions = self.stats.sessions();
        let characters: Vec<Value> = self
            .characters
            .iter()
            .map(|c| {
                let states: serde_json::Map<String, Value> = STATES
                    .iter()
                    .map(|s| {
                        let m = c.state(*s);
                        (
                            s.as_str().to_owned(),
                            json!({ "url": self.url_of(c, &m.file), "file": m.file, "type": if m.is_video { "video" } else { "image" },
                                    "kind": m.kind.as_str(), "motion": m.motion.as_str(), "manual": m.manual, "fallback": m.fallback }),
                        )
                    })
                    .collect();
                json!({
                    "id": c.id, "name": c.name, "author": c.author, "description": c.description, "scale": c.scale,
                    "builtin": c.builtin, "override": c.over_ride, "dir": c.dir.display().to_string(), "canOpen": true,
                    "unlock": c.unlock, "locked": self.is_locked(c), "thumb": self.thumb_url(c), "states": states,
                })
            })
            .collect();
        json!({ "current": self.current, "sessions": sessions, "characters": characters })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::characters::tests::touch;
    use crate::session_store::BuddyEvent;

    /// A Core over temp folders with one built-in "default" and one user character.
    pub fn core_in(dir: &Path) -> Core {
        // Current-schema manifests, so the legacy migration leaves the folders alone.
        for (root, id, media) in [(dir.join("builtin"), "default", "idle.png"), (dir.join("user").join("characters"), "bear", "idle.webm")] {
            touch(&root.join(id), media);
            fs::write(root.join(id).join("character.json"), format!(r#"{{"schema":1,"id":"{id}"}}"#)).unwrap();
        }
        let paths = Paths::new(dir.join("user"), dir.join("builtin"), dir.join("hook"), dir.join("claude").join("settings.json"));
        Core::new(paths).expect("core")
    }

    #[test]
    fn falls_back_to_default_for_an_unknown_character() {
        let d = tempfile::tempdir().unwrap();
        let mut core = core_in(d.path());
        assert_eq!(core.character().id, "default");
        core.config.character = "ghost".into();
        assert_eq!(core.find_character("ghost").unwrap().id, "default");
        assert_eq!(core.find_character("bear").unwrap().id, "bear");
    }

    #[test]
    fn character_payload_has_the_shape_the_renderer_expects() {
        let d = tempfile::tempdir().unwrap();
        let core = core_in(d.path());
        let p = core.character_payload();
        assert_eq!(p["id"], "default");
        let idle = &p["states"]["idle"];
        assert_eq!((idle["type"].as_str(), idle["kind"].as_str(), idle["motion"].as_str()), (Some("image"), Some("static"), Some("bob")));
        assert!(idle["url"].as_str().unwrap().starts_with("http://buddy-asset.localhost/default/idle.png?v="));
        assert_eq!(p["states"]["done"]["fallback"], true);
    }

    #[test]
    fn state_payload_carries_display_text() {
        let d = tempfile::tempdir().unwrap();
        let mut core = core_in(d.path());
        assert_eq!(core.state_payload()["overall"]["state"], "idle");
        let mut ev = BuddyEvent::new("s", "UserPromptSubmit");
        ev.label = Some("MDP-1".into());
        ev.task = Some("Fix login".into());
        core.store.apply(&ev).unwrap();
        let p = core.state_payload();
        assert_eq!(p["overall"]["top"]["name"], "MDP-1");
        assert_eq!(p["sessions"][0]["status"], "đang chạy…");
        assert_eq!(p["sessions"][0]["detail"], "Fix login");
        assert_eq!(p["sessions"][0]["updatedAt"].is_number(), true);
        assert_eq!(core.tray_tooltip(), "Claude Buddy — Đang chạy (MDP-1)");
    }

    #[test]
    fn picker_list_locks_characters_until_enough_sessions() {
        let d = tempfile::tempdir().unwrap();
        let mut core = core_in(d.path());
        fs::write(core.paths.user_chars.join("bear").join("character.json"), r#"{"schema":1,"id":"bear","unlock":{"sessions":2}}"#).unwrap();
        core.reload_characters();
        let locked = |core: &Core| core.picker_list()["characters"].as_array().unwrap().iter().find(|c| c["id"] == "bear").unwrap()["locked"].clone();
        assert_eq!(locked(&core), true);
        core.stats.record("a");
        core.stats.record("b");
        assert_eq!(locked(&core), false);
    }

    #[test]
    fn thumbnails_are_requested_until_saved_and_only_valid_pngs_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let core = core_in(d.path());
        assert_eq!(core.thumb_requests().len(), 2);
        assert!(!core.save_thumb("default", b"not a png at all"));
        assert!(!core.save_thumb("ghost", b"\x89PNG\r\n\x1a\nxxxx"));
        assert!(core.save_thumb("default", b"\x89PNG\r\n\x1a\nxxxx"));
        assert_eq!(core.thumb_requests().len(), 1);
        assert!(core.picker_list()["characters"][0]["thumb"].as_str().unwrap().contains("/default/thumb.png"));
    }
}
