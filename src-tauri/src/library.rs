//! Adding, editing, removing and importing characters from the picker (port of library.ts).

use crate::characters::{ext_of, load_character_dir, slugify, Character, CharacterError, Kind, Motion};
use crate::media_kind::{sniff, MediaKind};
use crate::migrate::{migrate_character_root, unique_id};
use crate::session_store::{State, STATES};
use crate::util::copy_dir;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Refuse anything bigger: a desktop buddy has no business loading such files.
pub const MAX_MEDIA_BYTES: u64 = 50 * 1024 * 1024;

type Res<T> = Result<T, CharacterError>;
/// Returns PNG bytes of the file with its white background removed.
pub type WhiteBg<'a> = Option<&'a dyn Fn(&Path) -> Option<Vec<u8>>>;

fn err<T>(msg: impl Into<String>) -> Res<T> {
    Err(CharacterError(msg.into()))
}

pub struct MediaInfo {
    pub name: String,
    /// Extension of the real format (from magic bytes), e.g. ".webm".
    pub ext: &'static str,
    pub kind: MediaKind,
    pub size: u64,
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn inspect_file(p: &Path) -> Res<MediaInfo> {
    let meta = fs::metadata(p)?;
    if !meta.is_file() {
        return err(format!("{} không phải là file.", file_name(p)));
    }
    if meta.len() > MAX_MEDIA_BYTES {
        return Ok(MediaInfo { name: file_name(p), ext: "", kind: MediaKind::Unknown, size: meta.len() });
    }
    let (kind, ext) = sniff(&fs::read(p)?);
    Ok(MediaInfo { name: file_name(p), ext, kind, size: meta.len() })
}

#[derive(Debug, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
pub struct NewFile {
    pub path: String,
    #[serde(default)]
    pub motion: Option<String>,
    #[serde(default)]
    pub remove_white_bg: bool,
}

#[derive(Debug, Deserialize)]
pub struct NewCharacter {
    pub name: String,
    pub scale: f64,
    /// Completed sessions needed to unlock (0 or missing = always available).
    #[serde(default)]
    pub unlock: Option<f64>,
    #[serde(default)]
    pub states: HashMap<String, Option<NewFile>>,
}

/// Per state when editing: keep the current file (optionally with another motion), a new file, or nothing (shows idle).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum EditState {
    Keep {
        #[allow(dead_code)]
        keep: bool,
        #[serde(default)]
        motion: Option<String>,
    },
    New(NewFile),
}

#[derive(Debug, Deserialize)]
pub struct CharacterEdit {
    pub name: String,
    pub scale: f64,
    /// Completed sessions needed to unlock; None leaves it unchanged, 0 removes it.
    #[serde(default)]
    pub unlock: Option<f64>,
    #[serde(default)]
    pub states: HashMap<String, Option<EditState>>,
}

struct PlannedFile {
    state: State,
    src: PathBuf,
    ext: String,
    kind: Kind,
    motion: Option<Motion>,
    png: Option<Vec<u8>>,
}

fn clean_name(name: &str) -> Res<String> {
    let n = name.trim();
    if n.is_empty() {
        return err("Tên không được để trống.");
    }
    Ok(n.to_owned())
}

fn clamp_scale(v: f64) -> f64 {
    let v = if v.is_finite() && v != 0.0 { v } else { 1.0 };
    v.clamp(0.5, 1.5)
}

/// Manifest field for an unlock threshold, or nothing when the character is always available.
fn unlock_field(v: Option<f64>) -> Option<Value> {
    let n = v?.floor();
    if n.is_finite() && n > 0.0 {
        Some(json!({ "sessions": n.min(100_000.0) as u64 }))
    } else {
        None
    }
}

fn motion_of(m: &Option<String>) -> Option<Motion> {
    m.as_deref().and_then(Motion::parse)
}

/// Validates a picked file (sniffed kind, size) and plans how it is stored.
fn plan_new_file(state: State, st: &NewFile, white_bg: WhiteBg) -> Res<PlannedFile> {
    let path = PathBuf::from(&st.path);
    let info = inspect_file(&path)?;
    let Some(kind) = Kind::from_media(info.kind) else {
        return err(if info.size > MAX_MEDIA_BYTES {
            format!("{} quá lớn (giới hạn 50 MB).", info.name)
        } else {
            format!("{} không phải ảnh hay video được hỗ trợ.", info.name)
        });
    };
    let png = if st.remove_white_bg && kind == Kind::Static { white_bg.and_then(|f| f(&path)) } else { None };
    Ok(PlannedFile {
        state,
        src: path,
        ext: if png.is_some() { ".png".into() } else { info.ext.to_owned() },
        kind,
        // Manual motion only applies to still images; everything else moves by itself.
        motion: if kind == Kind::Static { motion_of(&st.motion) } else { None },
        png,
    })
}

/// Writes the planned files as `<state><ext>` plus character.json into `staging`, then checks it loads back.
fn write_character(staging: &Path, files: &[PlannedFile], manifest: Map<String, Value>) -> Res<()> {
    let mut states = Map::new();
    for f in files {
        let file = format!("{}{}", f.state.as_str(), f.ext);
        match &f.png {
            Some(png) => fs::write(staging.join(&file), png)?,
            None => {
                fs::copy(&f.src, staging.join(&file))?;
            }
        }
        let mut entry = Map::new();
        entry.insert("file".into(), json!(file));
        entry.insert("kind".into(), json!(f.kind.as_str()));
        if let Some(m) = f.motion {
            entry.insert("motion".into(), json!(m.as_str()));
        }
        states.insert(f.state.as_str().into(), Value::Object(entry));
    }
    let mut manifest = manifest;
    manifest.insert("states".into(), Value::Object(states));
    let text = serde_json::to_string_pretty(&Value::Object(manifest)).map_err(|e| CharacterError(e.to_string()))? + "\n";
    fs::write(staging.join("character.json"), text)?;
    load_character_dir(staging)?; // must load back before it becomes visible
    Ok(())
}

fn fresh_staging(user_root: &Path, name: &str) -> Res<PathBuf> {
    fs::create_dir_all(user_root)?;
    let staging = user_root.join(name);
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir(&staging)?;
    Ok(staging)
}

fn manifest_of(pairs: Vec<(&str, Value)>) -> Map<String, Value> {
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

/// Creates `<user_root>/<id>/` from files picked in the "add character" dialog: validates, copies each
/// file as `<state><real ext>`, writes character.json (with the sniffed kind; motion only when set by
/// hand for a still image). Returns the new id; errors carry a message for the user.
pub fn create_character(input: &NewCharacter, user_root: &Path, is_taken: &dyn Fn(&str) -> bool, white_bg: WhiteBg) -> Res<String> {
    let name = clean_name(&input.name)?;
    let id = slugify(&name);
    if id.is_empty() {
        return err("Tên cần có ít nhất một chữ cái hoặc chữ số.");
    }
    let idle_ok = input.states.get("idle").and_then(|s| s.as_ref()).map_or(false, |s| !s.path.is_empty());
    if !idle_ok {
        return err("Cần ít nhất file cho trạng thái idle.");
    }
    if is_taken(&id) || user_root.join(&id).exists() {
        return err(format!("Đã có nhân vật với id \"{id}\". Hãy đổi tên khác."));
    }

    let mut files = vec![];
    for s in STATES {
        if let Some(Some(st)) = input.states.get(s.as_str()) {
            if !st.path.is_empty() {
                files.push(plan_new_file(s, st, white_bg)?);
            }
        }
    }
    let staging = fresh_staging(user_root, &format!(".creating-{id}"))?;
    let mut pairs = vec![("schema", json!(1)), ("id", json!(id)), ("name", json!(name)), ("author", json!("")), ("scale", json!(clamp_scale(input.scale)))];
    if let Some(u) = unlock_field(input.unlock) {
        pairs.push(("unlock", u));
    }
    let result = write_character(&staging, &files, manifest_of(pairs)).and_then(|_| fs::rename(&staging, user_root.join(&id)).map_err(Into::into));
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok(id)
}

/// Applies an edit: name, scale, and per-state files (keep / replace / drop). The id never changes.
/// A user character is rebuilt in place (swapped in only once complete); a built-in one is written
/// to `<user_root>/<id>/` as the user's copy, leaving the app's files untouched.
pub fn update_character(c: &Character, input: &CharacterEdit, user_root: &Path, white_bg: WhiteBg) -> Res<()> {
    let name = clean_name(&input.name)?;
    let target = user_root.join(&c.id);
    let in_user_root = same_path(&c.dir, &target);
    if !in_user_root && target.exists() {
        return err(format!("Thư mục {} đã tồn tại.", target.display()));
    }

    let mut files = vec![];
    for s in STATES {
        let Some(Some(st)) = input.states.get(s.as_str()) else { continue };
        match st {
            EditState::Keep { motion, .. } => {
                let cur = c.state(s);
                if cur.fallback {
                    continue; // nothing of its own to keep
                }
                // Keeping a file keeps its motion choice (videos may carry an explicit "none" from migration).
                files.push(PlannedFile {
                    state: s,
                    src: c.dir.join(&cur.file),
                    ext: ext_of(&cur.file),
                    kind: cur.kind,
                    motion: motion_of(motion),
                    png: None,
                });
            }
            EditState::New(f) if !f.path.is_empty() => files.push(plan_new_file(s, f, white_bg)?),
            EditState::New(_) => {}
        }
    }
    if !files.iter().any(|f| f.state == State::Idle) {
        return err("Cần ít nhất file cho trạng thái idle.");
    }

    // Keep fields the dialog does not edit (author, description…); drop the legacy motion map.
    let mut raw: Map<String, Value> = fs::read_to_string(c.dir.join("character.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok())
        .and_then(|v| if let Value::Object(o) = v { Some(o) } else { None })
        .unwrap_or_default();
    raw.shift_remove("motion");
    if input.unlock.is_some() {
        raw.shift_remove("unlock");
        if let Some(u) = unlock_field(input.unlock) {
            raw.insert("unlock".into(), u);
        }
    }
    raw.insert("schema".into(), json!(1));
    raw.insert("id".into(), json!(c.id));
    raw.insert("name".into(), json!(name));
    raw.insert("scale".into(), json!(clamp_scale(input.scale)));

    let staging = fresh_staging(user_root, &format!(".editing-{}", c.id))?;
    let trash = user_root.join(format!(".trash-{}-{}", c.id, crate::util::now_ms()));
    let swap = || -> Res<()> {
        write_character(&staging, &files, raw.clone())?;
        let sounds = c.dir.join("sounds");
        if sounds.exists() {
            copy_dir(&sounds, &staging.join("sounds"), &|_| true)?;
        }
        if in_user_root {
            fs::rename(&target, &trash)?;
        }
        if let Err(e) = fs::rename(&staging, &target) {
            if in_user_root {
                let _ = fs::rename(&trash, &target); // put the original back
            }
            return Err(e.into());
        }
        Ok(())
    };
    if let Err(e) = swap() {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    let _ = fs::remove_dir_all(&trash);
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    norm(a) == norm(b)
}

/// Why a character cannot be removed (or, for an edited built-in, restored) from the picker; None when it can.
pub fn remove_blocker(c: Option<&Character>, current_id: &str) -> Option<&'static str> {
    let Some(c) = c else { return Some("Không tìm thấy nhân vật.") };
    if c.over_ride {
        return None; // removing the user's copy restores the original
    }
    if c.builtin {
        return Some("Nhân vật có sẵn kèm app không xoá được.");
    }
    if c.id == current_id {
        return Some("Đang dùng nhân vật này. Hãy chọn nhân vật khác trước khi xoá.");
    }
    None
}

/// Deletes a user character folder; refuses anything that is not directly inside `user_root`.
pub fn remove_character_dir(c: &Character, user_root: &Path) -> Res<()> {
    let parent = c.dir.parent().map(Path::to_path_buf).unwrap_or_default();
    if !same_path(&parent, user_root) {
        return err(format!("{} is not a user character", c.dir.display()));
    }
    fs::remove_dir_all(&c.dir)?;
    Ok(())
}

/// Copies an existing character folder into `user_root` under a free id (validated first; symlinks are
/// skipped so nothing outside the folder comes along). Legacy folders are migrated after the copy.
/// Returns the new id.
pub fn import_character_dir(src: &Path, user_root: &Path, is_taken: &dyn Fn(&str) -> bool) -> Res<String> {
    let c = load_character_dir(src)?; // errors when unusable
    let id = unique_id(user_root, &c.id, is_taken);
    let target = user_root.join(&id);
    fs::create_dir_all(user_root)?;
    copy_dir(src, &target, &|p| p.file_name().map_or(true, |n| n != "thumb.png"))?;
    let manifest = target.join("character.json");
    if let Some(Value::Object(mut raw)) = fs::read_to_string(&manifest).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok()) {
        if raw.get("schema").map_or(false, Value::is_number) {
            raw.insert("id".into(), json!(id));
            fs::write(&manifest, serde_json::to_string_pretty(&Value::Object(raw)).unwrap_or_default() + "\n")?;
            return Ok(id);
        }
    }
    // no/legacy manifest: the migration writes one
    migrate_character_root(user_root, &|_| {});
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::characters::{load_characters, tests::touch, CharacterRoot};

    /// A tiny but sniffable PNG: signature + IDAT chunk.
    fn write_png(path: &Path) {
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        for t in [b"IHDR", b"IDAT"] {
            v.extend_from_slice(&0u32.to_be_bytes());
            v.extend_from_slice(t);
            v.extend_from_slice(&[0; 4]);
        }
        fs::write(path, v).unwrap();
    }

    fn input(name: &str, files: &[(&str, &Path)]) -> NewCharacter {
        let mut states = HashMap::new();
        for (s, p) in files {
            states.insert((*s).to_owned(), Some(NewFile { path: p.display().to_string(), motion: Some("hop".into()), remove_white_bg: false }));
        }
        NewCharacter { name: name.into(), scale: 9.0, unlock: Some(3.0), states }
    }

    #[test]
    fn create_writes_a_loadable_character_and_clamps_scale() {
        let d = tempfile::tempdir().unwrap();
        let (png, root) = (d.path().join("a.png"), d.path().join("user"));
        write_png(&png);
        let id = create_character(&input("Mèo Mướp", &[("idle", &png), ("done", &png)]), &root, &|_| false, None).unwrap();
        assert_eq!(id, "meo-muop");
        let c = load_character_dir(&root.join(&id)).unwrap();
        assert_eq!((c.scale, c.unlock, c.name.as_str()), (1.5, 3, "Mèo Mướp"));
        assert_eq!(c.state(State::Done).motion, Motion::Hop);
        assert!(c.state(State::Waiting).fallback);
        // no staging leftovers
        assert!(fs::read_dir(&root).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with('.')));
    }

    #[test]
    fn create_rejects_bad_input_with_a_user_message() {
        let d = tempfile::tempdir().unwrap();
        let (png, txt, root) = (d.path().join("a.png"), d.path().join("a.txt"), d.path().join("user"));
        write_png(&png);
        fs::write(&txt, "hello there, not media").unwrap();
        let e = |n: &str, f: &[(&str, &Path)]| create_character(&input(n, f), &root, &|id| id == "taken", None).unwrap_err().0;
        assert!(e("  ", &[("idle", &png)]).contains("Tên"));
        assert!(e("Hi", &[("working", &png)]).contains("idle"));
        assert!(e("Hi", &[("idle", &txt)]).contains("không phải ảnh hay video"));
        assert!(e("Taken", &[("idle", &png)]).contains("Đã có nhân vật"));
        assert!(!root.join("hi").exists());
    }

    #[test]
    fn update_swaps_in_place_and_copies_a_builtin_to_the_user_folder() {
        let d = tempfile::tempdir().unwrap();
        let (png, builtin, user) = (d.path().join("a.png"), d.path().join("b"), d.path().join("u"));
        write_png(&png);
        touch(&builtin.join("bear"), "idle.png");
        let list = load_characters(&[CharacterRoot { dir: builtin, builtin: true }], &|_| {});
        let edit: CharacterEdit = serde_json::from_value(json!({
            "name": "Big Bear", "scale": 1.2, "states": { "idle": {"keep": true, "motion": "bob"}, "done": {"path": png.display().to_string()} }
        }))
        .unwrap();
        update_character(&list[0], &edit, &user, None).unwrap();
        let c = load_character_dir(&user.join("bear")).unwrap();
        assert_eq!((c.id.as_str(), c.name.as_str()), ("bear", "Big Bear"));
        assert!(!c.state(State::Done).fallback);

        // editing the user's copy again rebuilds it in place
        let edit2: CharacterEdit = serde_json::from_value(json!({ "name": "Bear 2", "scale": 1.0, "states": { "idle": {"keep": true} } })).unwrap();
        update_character(&c, &edit2, &user, None).unwrap();
        assert_eq!(load_character_dir(&user.join("bear")).unwrap().name, "Bear 2");
        assert!(fs::read_dir(&user).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with('.')));
    }

    #[test]
    fn update_without_idle_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let user = d.path().join("u");
        touch(&user.join("cat"), "idle.png");
        let c = load_character_dir(&user.join("cat")).unwrap();
        let edit: CharacterEdit = serde_json::from_value(json!({ "name": "Cat", "scale": 1, "states": { "idle": null } })).unwrap();
        assert!(update_character(&c, &edit, &user, None).is_err());
        assert!(user.join("cat").join("idle.png").exists());
    }

    #[test]
    fn remove_rules() {
        let d = tempfile::tempdir().unwrap();
        let (b, u) = (d.path().join("b"), d.path().join("u"));
        touch(&b.join("bear"), "idle.png");
        touch(&u.join("cat"), "idle.png");
        touch(&u.join("bear"), "idle.png");
        let list = load_characters(&[CharacterRoot { dir: b, builtin: true }, CharacterRoot { dir: u.clone(), builtin: false }], &|_| {});
        let by = |id: &str| list.iter().find(|c| c.id == id).unwrap();
        assert!(remove_blocker(Some(by("bear")), "x").is_none()); // restore original
        assert!(remove_blocker(Some(by("cat")), "cat").is_some()); // in use
        assert!(remove_blocker(None, "x").is_some());
        remove_character_dir(by("cat"), &u).unwrap();
        assert!(!u.join("cat").exists());
        assert!(remove_character_dir(by("cat"), &d.path().join("elsewhere")).is_err());
    }

    #[test]
    fn import_copies_under_a_free_id_without_thumbnails() {
        let d = tempfile::tempdir().unwrap();
        let (src, user) = (d.path().join("src"), d.path().join("u"));
        touch(&src, "idle.png");
        touch(&src, "thumb.png");
        fs::write(src.join("character.json"), r#"{"schema":1,"id":"cat","name":"Cat"}"#).unwrap();
        touch(&user.join("cat"), "idle.png");
        let id = import_character_dir(&src, &user, &|_| false).unwrap();
        assert_eq!(id, "cat-2");
        assert!(!user.join("cat-2").join("thumb.png").exists());
        assert_eq!(load_character_dir(&user.join("cat-2")).unwrap().id, "cat-2");
    }
}
