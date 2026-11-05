//! Tauri commands: the replacement for V1's `ipcMain` handlers. The renderers call them through
//! `src/tauri-shim.js`, which keeps the old `window.buddy` / `window.picker` API.
//!
//! Sync commands run on the UI thread, so anything slow or blocking (dialogs, file work, PowerShell) is `async`.

use crate::app::{after_library_change, notify_picker, push_state, set_character, with_core, HitState, PICKER};
use crate::characters::Character;
use crate::geometry::Rect;
use crate::library::{
    create_character, import_character_dir, inspect_file, remove_blocker, remove_character_dir, update_character, CharacterEdit, NewCharacter,
};
use crate::white_bg::{file_has_white_bg, file_without_white_bg};
use crate::{asset_protocol, focus, proc, ui};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

// ---- pet window ----

/// The pet page is listening: send it everything it needs to draw, and show the window.
#[tauri::command]
pub fn pet_ready(app: AppHandle) {
    ui::pet_ready(&app);
}

#[derive(Deserialize)]
pub struct RectIn {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Rectangles (window-relative CSS pixels) of what is visible; everything else is click-through.
#[tauri::command]
pub fn set_hit_rects(app: AppHandle, rects: Vec<RectIn>) {
    let hit = app.state::<HitState>();
    let rects: Vec<Rect> = rects.into_iter().map(|r| Rect { x: r.x, y: r.y, w: r.w, h: r.h }).collect();
    if let Ok(mut r) = hit.rects.lock() {
        *r = rects;
    };
}

#[tauri::command]
pub fn move_by(app: AppHandle, dx: f64, dy: f64, char_w: f64, char_h: f64) {
    ui::drag(&app, dx, dy, char_w, char_h);
}

#[tauri::command]
pub fn move_end(app: AppHandle) {
    ui::drag_end(&app);
}

/// Jumps to a session: its own link when it has one (Agent Console), else its terminal/IDE window.
#[tauri::command]
pub async fn focus_session(app: AppHandle, id: String) -> Value {
    let found = with_core(&app, |c| c.store.list().into_iter().find(|s| s.id == id).map(|s| (s, c.paths.hook_dir.clone())));
    let Some((session, hook_dir)) = found else { return json!({ "ok": false }) };
    if let Some(url) = &session.url {
        return json!({ "ok": proc::open_url(url) });
    }
    let result = tauri::async_runtime::spawn_blocking(move || focus::focus_session_window(&session, &hook_dir)).await;
    match result {
        Ok(r) => {
            info!("focus session {id}: {}", if r.ok { "found a window" } else { "no window" });
            json!({ "ok": r.ok, "title": r.title })
        }
        Err(e) => {
            warn!("focus task failed: {e}");
            json!({ "ok": false })
        }
    }
}

#[tauri::command]
pub fn ack_session(app: AppHandle, id: String) {
    if with_core(&app, |c| c.store.acknowledge(&id)) {
        push_state(&app);
    }
}

/// A thumbnail PNG drawn by the pet renderer: raw bytes in the body, the character id in the `id` header.
#[tauri::command]
pub fn save_thumb(app: AppHandle, request: Request<'_>) {
    let id = request.headers().get("id").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let (Some(id), InvokeBody::Raw(bytes)) = (id, request.body()) else { return };
    if with_core(&app, |c| c.save_thumb(&id, bytes)) {
        notify_picker(&app);
    }
}

#[tauri::command]
pub fn show_menu(app: AppHandle) {
    ui::popup_menu(&app);
}

#[tauri::command]
pub fn open_picker(app: AppHandle) {
    ui::open_picker(&app);
}

// ---- picker window ----

#[tauri::command]
pub fn picker_ready(app: AppHandle) {
    if let Some(w) = app.get_webview_window(PICKER) {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

#[tauri::command]
pub fn characters_list(app: AppHandle) -> Value {
    with_core(&app, |c| c.picker_list())
}

#[tauri::command]
pub fn characters_open_folder(app: AppHandle, id: String) -> bool {
    let dir = with_core(&app, |c| c.characters.iter().find(|x| x.id == id).map(|x| x.dir.clone()));
    dir.map_or(false, |d| proc::open_folder(&d))
}

#[tauri::command]
pub fn characters_select(app: AppHandle, id: String) -> bool {
    let allowed = with_core(&app, |c| c.characters.iter().find(|x| x.id == id).map_or(false, |x| !c.is_locked(x)));
    if allowed {
        set_character(&app, &id);
    }
    allowed
}

fn picker_dialog(app: &AppHandle) -> tauri_plugin_dialog::FileDialogBuilder<tauri::Wry> {
    let b = app.dialog().file();
    match app.get_webview_window(PICKER) {
        Some(w) => b.set_parent(&w),
        None => b,
    }
}

/// Adds an existing character folder (copied into the user folder). Returns the new id, or null when cancelled.
#[tauri::command]
pub async fn characters_add(app: AppHandle) -> Option<String> {
    let picked = picker_dialog(&app).set_title("Chọn thư mục nhân vật").blocking_pick_folder().and_then(|p| p.into_path().ok())?;
    let (user_root, taken) = with_core(&app, |c| (c.paths.user_chars.clone(), c.characters.iter().map(|x| x.id.clone()).collect::<Vec<_>>()));
    match import_character_dir(&picked, &user_root, &|id| taken.iter().any(|t| t == id)) {
        Ok(id) => {
            after_library_change(&app);
            Some(id)
        }
        Err(e) => {
            app.dialog().message(format!("Không thêm được nhân vật.\n{e}")).title("Thêm nhân vật").kind(MessageDialogKind::Error).blocking_show();
            None
        }
    }
}

/// Sniffs a picked file for the "add character" dialog.
#[tauri::command]
pub async fn characters_inspect(path: String) -> Value {
    let p = PathBuf::from(&path);
    match inspect_file(&p) {
        Ok(info) => {
            let white = info.kind == crate::media_kind::MediaKind::Static && file_has_white_bg(&p);
            json!({ "name": info.name, "ext": info.ext, "kind": info.kind.as_str(), "size": info.size, "whiteBg": white })
        }
        Err(e) => json!({
            "name": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            "ext": "", "kind": "unknown", "size": 0, "whiteBg": false, "error": e.0
        }),
    }
}

fn white_bg(p: &Path) -> Option<Vec<u8>> {
    file_without_white_bg(p)
}

#[tauri::command]
pub async fn characters_create(app: AppHandle, input: NewCharacter) -> Value {
    let (user_root, taken) = with_core(&app, |c| (c.paths.user_chars.clone(), c.characters.iter().map(|x| x.id.clone()).collect::<Vec<_>>()));
    match create_character(&input, &user_root, &|id| taken.iter().any(|t| t == id), Some(&white_bg)) {
        Ok(id) => {
            after_library_change(&app);
            json!({ "ok": true, "id": id })
        }
        Err(e) => json!({ "ok": false, "error": e.0 }),
    }
}

#[tauri::command]
pub async fn characters_update(app: AppHandle, id: String, input: CharacterEdit) -> Value {
    let found: Option<(Character, PathBuf, PathBuf, bool, bool)> = with_core(&app, |c| {
        c.characters.iter().find(|x| x.id == id).map(|x| (x.clone(), c.paths.user_chars.clone(), c.paths.thumbs.clone(), c.is_locked(x), c.current == id))
    });
    let Some((character, user_root, thumbs, locked, in_use)) = found else { return json!({ "ok": false, "error": "Không tìm thấy nhân vật." }) };
    if locked {
        return json!({ "ok": false, "error": "Nhân vật chưa mở khoá." });
    }
    match update_character(&character, &input, &user_root, Some(&white_bg)) {
        Ok(()) => {
            let _ = std::fs::remove_file(thumbs.join(format!("{id}.png"))); // redrawn from the new idle
            after_library_change(&app);
            if in_use {
                set_character(&app, &id); // the buddy shows the edit right away
            }
            json!({ "ok": true, "id": id })
        }
        Err(e) => json!({ "ok": false, "error": e.0 }),
    }
}

#[tauri::command]
pub async fn characters_remove(app: AppHandle, id: String) -> bool {
    let found = with_core(&app, |c| (c.characters.iter().find(|x| x.id == id).cloned(), c.current.clone(), c.paths.user_chars.clone(), c.paths.thumbs.clone()));
    let (character, current, user_root, thumbs) = found;
    let blocker = remove_blocker(character.as_ref(), &current);
    let info = |message: String| {
        app.dialog().message(message).title("Xoá nhân vật").kind(MessageDialogKind::Info).blocking_show();
    };
    let Some(c) = character else {
        info(blocker.unwrap_or("Không tìm thấy nhân vật.").to_owned());
        return false;
    };
    if let Some(b) = blocker {
        info(b.to_owned());
        return false;
    }
    let (title, message, ok_label) = if c.over_ride {
        ("Khôi phục bản gốc", format!("Khôi phục \"{}\" về bản gốc kèm app?\nBản bạn đã sửa ({}) sẽ bị xoá.", c.name, c.dir.display()), "Khôi phục")
    } else {
        ("Xoá nhân vật", format!("Xoá \"{}\"?\nThư mục {} sẽ bị xoá vĩnh viễn.", c.name, c.dir.display()), "Xoá")
    };
    let confirmed = app
        .dialog()
        .message(message)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(ok_label.into(), "Huỷ".into()))
        .blocking_show();
    if !confirmed {
        return false;
    }
    if let Err(e) = remove_character_dir(&c, &user_root) {
        warn!("cannot remove {}: {e}", c.dir.display());
        info(format!("Không xoá được: {e}"));
        return false;
    }
    let _ = std::fs::remove_file(thumbs.join(format!("{}.png", c.id)));
    after_library_change(&app);
    if c.id == current {
        set_character(&app, &c.id); // restored original of the character in use
    }
    true
}

// ---- file picking (a WebView2 <input type=file> gives no disk path, so the dialog is native) ----

#[tauri::command]
pub async fn pick_files(app: AppHandle, multiple: bool) -> Vec<String> {
    let b = picker_dialog(&app)
        .set_title("Chọn ảnh / video")
        .add_filter("Ảnh và video", &["webm", "mp4", "png", "apng", "gif", "webp", "svg", "jpg", "jpeg"]);
    let paths = if multiple { b.blocking_pick_files().unwrap_or_default() } else { b.blocking_pick_file().into_iter().collect() };
    paths.into_iter().filter_map(|p| p.into_path().ok()).map(|p| p.display().to_string()).collect()
}

/// URL under which the renderer can preview a picked file (media files only).
#[tauri::command]
pub fn local_preview_url(path: String) -> String {
    asset_protocol::local_url(Path::new(&path))
}
