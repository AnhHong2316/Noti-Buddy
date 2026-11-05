//! One-time upgrade of the old layouts to self-describing character folders
//! (`<id>/character.json` with `"schema": 1` + media named after their state); port of migrate.ts.
//!
//! Nothing is renamed in place: files are copied into a staging folder, the old folder is moved
//! to `<root>/.backup/` and only then the staging folder takes its name. Migrated folders carry
//! `"schema"`, so running again is a no-op. V1 data therefore upgrades to V2 untouched.

use crate::characters::{is_media_file, slugify, Motion, MEDIA_EXTS};
use crate::media_kind::{detect_kind, MediaKind};
use crate::session_store::State;
use crate::util::{copy_dir, file_stamp};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// States that existed before the "error" state; legacy layouts only describe these.
const LEGACY_STATES: [State; 4] = [State::Idle, State::Working, State::Waiting, State::Done];
const OLD_STATIC_EXTS: [&str; 3] = [".png", ".jpg", ".jpeg"];
/// Legacy per-character keys that lived in the shared app config.
const LEGACY_CONFIG_KEYS: [&str; 4] = ["states", "motion", "name", "scale"];

type Log<'a> = &'a dyn Fn(String);
type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// What the old renderer did for states without an explicit motion; written out explicitly so nothing changes.
fn old_auto_motion(s: State) -> Motion {
    match s {
        State::Working => Motion::Bob,
        State::Waiting => Motion::Nudge,
        State::Done => Motion::Hop,
        _ => Motion::None,
    }
}

fn read_json(file: &Path) -> Res<Option<Map<String, Value>>> {
    let text = fs::read_to_string(file)?;
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
    Ok(match v {
        Value::Object(o) => Some(o),
        _ => None,
    })
}

fn has_schema(dir: &Path) -> bool {
    read_json(&dir.join("character.json")).ok().flatten().map_or(false, |o| o.get("schema").map_or(false, Value::is_number))
}

fn sniff_kind(file: &Path) -> &'static str {
    let ext = crate::characters::ext_of(&file.to_string_lossy());
    match fs::read(file).map(|b| detect_kind(&b)) {
        Ok(MediaKind::Video) => "video",
        Ok(MediaKind::Animated) => "animated",
        Ok(MediaKind::Static) => "static",
        _ => {
            if ext == ".webm" || ext == ".mp4" {
                "video"
            } else if [".gif", ".webp", ".apng"].contains(&ext.as_str()) {
                "animated"
            } else {
                "static"
            }
        }
    }
}

/// Old resolution: explicit mapping (a file name, or an absolute path for the shared config), else `<state>.<ext>`.
fn legacy_source(dirs: &[PathBuf], mapped: Option<&Value>, state: State) -> Option<PathBuf> {
    if let Some(m) = mapped.and_then(Value::as_str).filter(|m| is_media_file(m)) {
        let p = Path::new(m);
        let candidates: Vec<PathBuf> = if p.is_absolute() {
            vec![p.to_path_buf()]
        } else {
            let base = p.file_name().map(PathBuf::from).unwrap_or_default();
            dirs.iter().map(|d| d.join(&base)).collect()
        };
        if let Some(hit) = candidates.into_iter().find(|c| c.is_file()) {
            return Some(hit);
        }
    }
    for d in dirs {
        for ext in MEDIA_EXTS {
            let p = d.join(format!("{}{}", state.as_str(), ext));
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Builds `<root>/<id>` from a legacy description: copies each state's source to `<state><ext>`,
/// keeps the old effective motion explicit, writes character.json. `old_dir` (if any) is moved to `.backup`.
fn build_character(root: &Path, id: &str, legacy: &Map<String, Value>, source_dirs: &[PathBuf], old_dir: Option<&Path>, log: Log) -> Res<bool> {
    let mapping = legacy.get("states").and_then(Value::as_object);
    let motion = legacy.get("motion").and_then(Value::as_object);
    let sources: Vec<(State, Option<PathBuf>)> =
        LEGACY_STATES.iter().map(|s| (*s, legacy_source(source_dirs, mapping.and_then(|m| m.get(s.as_str())), *s))).collect();
    if sources[0].1.is_none() {
        log(format!("[migrate] {id}: no idle media, left untouched"));
        return Ok(false);
    }

    let staging = root.join(format!(".migrating-{id}"));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let result = (|| -> Res<bool> {
        let name = legacy.get("name").and_then(Value::as_str).map(str::trim).filter(|n| !n.is_empty()).unwrap_or(id).to_owned();
        let scale = legacy.get("scale").and_then(Value::as_f64).filter(|s| *s > 0.0).unwrap_or(1.0);
        let mut states = Map::new();
        for (s, src) in &sources {
            let explicit = motion.and_then(|m| m.get(s.as_str())).and_then(Value::as_str).and_then(Motion::parse);
            let Some(src) = src else {
                // Borrowed idle: the old renderer still moved it (unless told otherwise).
                states.insert(s.as_str().into(), json!({ "motion": explicit.unwrap_or_else(|| old_auto_motion(*s)).as_str() }));
                continue;
            };
            let ext = crate::characters::ext_of(&src.to_string_lossy());
            let file = format!("{}{}", s.as_str(), ext);
            fs::copy(src, staging.join(&file))?;
            let old = if *s != State::Idle && OLD_STATIC_EXTS.contains(&ext.as_str()) { old_auto_motion(*s) } else { Motion::None };
            states.insert(s.as_str().into(), json!({ "file": file, "kind": sniff_kind(src), "motion": explicit.unwrap_or(old).as_str() }));
        }
        if let Some(sounds) = source_dirs.iter().map(|d| d.join("sounds")).find(|d| d.exists()) {
            copy_dir(&sounds, &staging.join("sounds"), &|_| true)?;
        }
        let manifest = json!({ "schema": 1, "id": id, "name": name, "scale": scale, "states": states });
        fs::write(staging.join("character.json"), serde_json::to_string_pretty(&manifest)? + "\n")?;

        let target = root.join(id);
        let mut backup: Option<PathBuf> = None;
        if let Some(old_dir) = old_dir {
            let b = root.join(".backup").join(format!("{}-{}", old_dir.file_name().unwrap_or_default().to_string_lossy(), file_stamp()));
            fs::create_dir_all(b.parent().unwrap_or(root))?;
            fs::rename(old_dir, &b)?;
            log(format!("[migrate] {id}: old folder backed up to {}", b.display()));
            backup = Some(b);
        }
        if let Err(e) = fs::rename(&staging, &target) {
            if let (Some(b), Some(old)) = (&backup, old_dir) {
                let _ = fs::rename(b, old); // put the original back
            }
            return Err(e.into());
        }
        log(format!("[migrate] {id}: migrated to {}", target.display()));
        Ok(true)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Free folder name under `root`, suffixing -2, -3… so two characters never overwrite each other.
pub fn unique_id(root: &Path, base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let mut id = base.to_owned();
    let mut n = 2;
    while root.join(&id).exists() || taken(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

/// Migrates every legacy folder (no `"schema"` in character.json) under `root`.
/// Returns (old folder name, new id) for folders whose name was not a valid id.
pub fn migrate_character_root(root: &Path, log: Log) -> Vec<(String, String)> {
    let mut renamed = vec![];
    let Ok(entries) = fs::read_dir(root) else { return renamed };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|d| d.file_type().map_or(false, |t| t.is_dir()))
        .map(|d| (d.file_name().to_string_lossy().into_owned(), d.path()))
        .filter(|(n, _)| !n.starts_with('.'))
        .collect();
    dirs.sort();
    for (name, dir) in dirs {
        if has_schema(&dir) {
            continue;
        }
        let mut one = || -> Res<()> {
            let file = dir.join("character.json");
            let legacy = if file.exists() { read_json(&file)? } else { Some(Map::new()) };
            let legacy = legacy.ok_or("character.json is not an object")?;
            let legacy_name = legacy.get("name").and_then(Value::as_str).unwrap_or("");
            let base = [slugify(&name), slugify(legacy_name)].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "character".into());
            // Keep the folder name when it already is a valid id (the backup frees it right before the rename).
            let id = if base == name { base } else { unique_id(root, &base, &|_| false) };
            if build_character(root, &id, &legacy, &[dir.clone()], Some(&dir), log)? && id != name {
                renamed.push((name.clone(), id));
            }
            Ok(())
        };
        if let Err(e) = one() {
            log(format!("[migrate] skipped {}: {e}", dir.display()));
        }
    }
    renamed
}

/// Moves a character described inside the shared config ("states"/"motion"/"name"/"scale") into
/// `<user_root>/<id>/`, backs the config up to `config.json.bak`, then strips those keys.
/// Relative file names are looked up in the built-in folder of the configured character, then next to the config.
pub fn migrate_config(config_file: &Path, user_root: &Path, builtin_root: &Path, log: Log) -> bool {
    let Ok(Some(mut cfg)) = read_json(config_file) else { return false };
    if !cfg.contains_key("states") {
        return false;
    }

    let prev = cfg.get("character").and_then(Value::as_str).unwrap_or("").to_owned();
    let cfg_name = cfg.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
    let base = [slugify(&prev), slugify(&cfg_name)].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "my-character".into());
    let mut id = base.clone();
    if !has_schema(&user_root.join(&base)) && !has_schema(&builtin_root.join(&base)) {
        id = unique_id(user_root, &base, &|x| builtin_root.join(x).exists());
        let _ = fs::create_dir_all(user_root);
        let config_dir = config_file.parent().map(Path::to_path_buf).unwrap_or_default();
        let dirs: Vec<PathBuf> = if prev.is_empty() {
            vec![config_dir]
        } else {
            vec![builtin_root.join(Path::new(&prev).file_name().unwrap_or_default()), config_dir]
        };
        match build_character(user_root, &id, &cfg, &dirs, None, log) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                log(format!("[migrate] config: {e}"));
                return false;
            }
        }
    }

    let bak = {
        let plain = PathBuf::from(format!("{}.bak", config_file.display()));
        if plain.exists() {
            PathBuf::from(format!("{}.bak-{}", config_file.display(), file_stamp()))
        } else {
            plain
        }
    };
    if fs::copy(config_file, &bak).is_err() {
        return false;
    }
    for k in LEGACY_CONFIG_KEYS {
        cfg.shift_remove(k);
    }
    cfg.insert("character".into(), json!(id));
    if fs::write(config_file, serde_json::to_string_pretty(&Value::Object(cfg)).unwrap_or_default()).is_err() {
        return false;
    }
    log(format!("[migrate] config: character \"{id}\" moved out of {} (backup {})", config_file.display(), bak.display()));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::characters::{load_character_dir, tests::touch};

    fn no_log(_: String) {}

    #[test]
    fn legacy_folder_becomes_schema_1_with_backup_and_keeps_old_motion() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let old = root.join("Mèo Đen");
        touch(&old, "idle.png");
        touch(&old, "working.png");
        fs::write(old.join("character.json"), r#"{"name":"Mèo Đen","scale":0.8}"#).unwrap();

        let renamed = migrate_character_root(root, &no_log);
        assert_eq!(renamed, vec![("Mèo Đen".to_string(), "meo-den".to_string())]);
        let c = load_character_dir(&root.join("meo-den")).unwrap();
        assert_eq!((c.name.as_str(), c.scale), ("Mèo Đen", 0.8));
        // the old renderer bobbed a still "working" image and left idle alone
        assert_eq!(c.state(State::Working).motion, Motion::Bob);
        assert_eq!(c.state(State::Idle).motion, Motion::None);
        assert!(c.state(State::Done).fallback);
        assert!(root.join(".backup").read_dir().unwrap().next().is_some());
        assert!(!old.exists());
        // running again changes nothing
        assert!(migrate_character_root(root, &no_log).is_empty());
    }

    #[test]
    fn folders_without_idle_are_left_alone() {
        let d = tempfile::tempdir().unwrap();
        touch(&d.path().join("x"), "done.png");
        migrate_character_root(d.path(), &no_log);
        assert!(d.path().join("x").join("done.png").exists());
    }

    #[test]
    fn character_inside_the_config_moves_to_the_user_folder() {
        let d = tempfile::tempdir().unwrap();
        let (user, builtin, cfg_dir) = (d.path().join("user"), d.path().join("builtin"), d.path().join("cfg"));
        touch(&cfg_dir, "me.png");
        fs::write(
            cfg_dir.join("config.json"),
            r#"{"port":4000,"character":"My Pet","name":"My Pet","scale":1.2,"states":{"idle":"me.png"},"motion":{"idle":"hop"}}"#,
        )
        .unwrap();
        assert!(migrate_config(&cfg_dir.join("config.json"), &user, &builtin, &no_log));
        let c = load_character_dir(&user.join("my-pet")).unwrap();
        assert_eq!(c.state(State::Idle).motion, Motion::Hop);
        let cfg: Value = serde_json::from_str(&fs::read_to_string(cfg_dir.join("config.json")).unwrap()).unwrap();
        assert_eq!(cfg["character"], "my-pet");
        assert_eq!(cfg["port"], 4000);
        assert!(cfg.get("states").is_none() && cfg.get("scale").is_none());
        assert!(cfg_dir.join("config.json.bak").exists());
        assert!(!migrate_config(&cfg_dir.join("config.json"), &user, &builtin, &no_log));
    }

    #[test]
    fn unique_id_suffixes() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("cat")).unwrap();
        assert_eq!(unique_id(d.path(), "cat", &|_| false), "cat-2");
        assert_eq!(unique_id(d.path(), "cat", &|x| x == "cat-2"), "cat-3");
        assert_eq!(unique_id(d.path(), "dog", &|_| false), "dog");
    }
}
