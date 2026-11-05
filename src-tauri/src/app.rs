//! The Tauri side: shared state, the event pipeline (hook → session store → bubble/toast/sound) and `run()`.
//!
//! Lifetime rules that fix V1's "closing an image closes the pet" (bug 3):
//! - the app only exits through the tray's "Thoát" item (QUIT flag); every other exit request is refused and logged;
//! - the pet window is hidden, never destroyed, when it is asked to close;
//! - the picker has no parent window, so closing it (or anything else) cannot take the pet with it;
//! - programs we start (Explorer, browser) are fully detached (see proc.rs).

use crate::model::{Core, Paths};
use crate::geometry::Rect;
use crate::hooks_config::{apply_hooks, hook_status, read_settings, Action, HookStatus};
use crate::server::{self, GetSessions, OnEvent};
use crate::session_store::{BuddyEvent, InvalidEvent, State, Transition};
use crate::stats::newly_unlocked;
use crate::status_text::toast_of;
use crate::{ipc, proc, ui};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_notification::NotificationExt;

pub const PET: &str = "pet";
pub const PICKER: &str = "picker";

/// Set only by the tray's "Thoát"; see the module comment.
static QUIT: AtomicBool = AtomicBool::new(false);

pub struct Shared(pub Arc<Mutex<Core>>);

/// Click-through bookkeeping, kept apart from `Core` so the hit-test thread never waits for session work.
#[derive(Default)]
pub struct HitState {
    /// Visible pieces (character, bubble, panel) in window-relative logical pixels.
    pub rects: Mutex<Vec<Rect>>,
    pub dragging: AtomicBool,
}

pub fn with_core<R>(app: &AppHandle, f: impl FnOnce(&mut Core) -> R) -> R {
    let shared = app.state::<Shared>();
    let mut guard = shared.0.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut guard)
}

pub fn quitting() -> bool {
    QUIT.load(Ordering::SeqCst)
}

/// Exits for real (tray "Thoát").
pub fn quit(app: &AppHandle) {
    info!("quit requested from the tray menu");
    QUIT.store(true, Ordering::SeqCst);
    app.exit(0);
}

// ---- events to the renderers ----

pub fn emit_to<S: Serialize + Clone>(app: &AppHandle, label: &str, event: &str, payload: S) {
    if let Err(e) = app.emit_to(label, event, payload) {
        warn!("emit {event} to {label} failed: {e}");
    }
}

pub fn push_state(app: &AppHandle) {
    let (payload, tooltip) = with_core(app, |c| (c.state_payload(), c.tray_tooltip()));
    emit_to(app, PET, "buddy:state", payload);
    if let Some(tray) = app.tray_by_id(ui::TRAY_ID) {
        let _ = tray.set_tooltip(Some(&tooltip));
    }
}

pub fn push_character(app: &AppHandle) {
    let payload = with_core(app, |c| c.character_payload());
    emit_to(app, PET, "buddy:character", payload);
}

pub fn push_shift(app: &AppHandle) {
    let (shift, lift) = with_core(app, |c| (c.config.shift.unwrap_or(0.0), c.config.lift.unwrap_or(0.0)));
    emit_to(app, PET, "buddy:shift", [shift, lift]);
}

/// Asks the pet renderer to draw a thumbnail (first idle frame) for every character that has none yet.
pub fn request_thumbs(app: &AppHandle) {
    for req in with_core(app, |c| c.thumb_requests()) {
        emit_to(app, PET, "buddy:thumb-request", req);
    }
}

pub fn notify_picker(app: &AppHandle) {
    if app.get_webview_window(PICKER).is_some() {
        emit_to(app, PICKER, "characters:changed", ());
    }
}

/// Re-scans the character folders after a change on disk and refreshes everything that lists them.
pub fn after_library_change(app: &AppHandle) {
    with_core(app, |c| c.reload_characters());
    ui::refresh_menus(app);
    request_thumbs(app);
    notify_picker(app);
}

pub fn set_character(app: &AppHandle, id: &str) {
    let changed = with_core(app, |c| {
        c.reload_characters();
        let Some(next) = c.find_character(id).map(|x| x.id.clone()) else { return false };
        c.current = next.clone();
        c.config.character = next;
        c.persist();
        true
    });
    if changed {
        push_character(app);
        ui::refresh_menus(app);
        notify_picker(app);
    }
}

// ---- toasts ----

fn toast(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        warn!("toast failed: {e}");
    }
}

fn notify(app: &AppHandle, t: &Transition) {
    if !t.notify {
        return;
    }
    let (muted, toasts) = with_core(app, |c| (c.config.muted, c.config.toasts));
    if !muted {
        emit_to(app, PET, "buddy:sound", t.to.as_str());
    }
    if toasts {
        let (title, body) = toast_of(&t.session);
        toast(app, &title, &body);
    }
}

/// A session counts once, when it first completes a turn: +1 total (unlocks) and +1 point for the character in use.
fn count_session(app: &AppHandle, session_id: &str) {
    let unlocked = with_core(app, |c| {
        let before = c.stats.sessions();
        if !c.stats.record(session_id) {
            return None;
        }
        let unlocks: Vec<u32> = c.characters.iter().map(|x| x.unlock).collect();
        let names: Vec<(String, u32)> = newly_unlocked(&unlocks, before, c.stats.sessions()).into_iter().map(|i| (c.characters[i].name.clone(), c.characters[i].unlock)).collect();
        Some((names, c.config.toasts))
    });
    let Some((names, toasts)) = unlocked else { return };
    if toasts {
        for (name, sessions) in names {
            toast(app, "🎉 Mở khoá nhân vật mới", &format!("{name}: đã hoàn thành {sessions} phiên"));
        }
    }
    ui::refresh_menus(app);
    notify_picker(app);
}

/// One event from a hook or a local tool.
fn on_event(app: &AppHandle, mut ev: BuddyEvent) -> Result<(), InvalidEvent> {
    if ev.title.is_none() {
        if let Some(path) = ev.transcript.clone() {
            ev.title = with_core(app, |c| c.titles.read(&ev.session_id, &path));
        }
    }
    let t = with_core(app, |c| c.store.apply(&ev))?;
    if let Some(t) = &t {
        notify(app, t);
        if t.to == State::Done && t.from != Some(State::Done) {
            count_session(app, &t.session.id);
        }
    }
    push_state(app);
    Ok(())
}

fn start_server(app: &AppHandle) {
    let port = with_core(app, |c| c.config.port);
    let (a, b) = (app.clone(), app.clone());
    let on_ev: OnEvent = Arc::new(move |ev| on_event(&a, ev));
    let sessions: GetSessions = Arc::new(move || with_core(&b, |c| serde_json::to_value(c.store.list()).unwrap_or_default()));
    match server::start(&format!("127.0.0.1:{port}"), on_ev, sessions) {
        Ok(s) => info!("[server] listening on {}", s.addr),
        Err(e) => {
            error!("[server] cannot listen on port {port}: {e}");
            let (app, config_file) = (app.clone(), with_core(app, |c| c.paths.config_file.display().to_string()));
            std::thread::spawn(move || {
                app.dialog()
                    .message(format!("Cổng {port} đang bị dùng hoặc không mở được ({e}). Đổi \"port\" trong {config_file} và đặt biến CLAUDE_BUDDY_PORT tương ứng."))
                    .title("Claude Buddy")
                    .kind(MessageDialogKind::Error)
                    .blocking_show();
                quit(&app);
            });
        }
    }
}

/// Housekeeping every 15 seconds: decay old sessions; a running session whose Claude process is gone
/// (terminal closed, crash, killed) will never report again.
fn spawn_tick(app: AppHandle) {
    let _ = std::thread::Builder::new().name("tick".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_secs(15));
        let mut changed = with_core(&app, |c| c.store.tick());
        let running: Vec<(String, i64)> = with_core(&app, |c| {
            c.store.list().into_iter().filter(|s| matches!(s.state, State::Working | State::Waiting)).filter_map(|s| s.pid.map(|p| (s.id, p))).collect()
        });
        for (id, pid) in running {
            if pid > 0 && !proc::is_alive(pid as u32) {
                if let Some(t) = with_core(&app, |c| c.store.fail(&id, "Phiên bị dừng đột ngột (tiến trình Claude đã thoát)")) {
                    info!("session {id}: Claude process {pid} is gone");
                    notify(&app, &t);
                    changed = true;
                }
            }
        }
        if changed {
            push_state(&app);
        }
    });
}

// ---- Claude Code hooks (~/.claude/settings.json) ----

pub fn current_hook_status(app: &AppHandle) -> Result<HookStatus, String> {
    let (settings_file, hook_dir, port) = with_core(app, |c| (c.paths.claude_settings.clone(), c.paths.hook_dir.display().to_string(), c.config.port));
    Ok(hook_status(&read_settings(&settings_file)?, &hook_dir, port))
}

/// Installs or removes the hooks; tells the user when settings.json cannot be updated (it is then left untouched).
pub fn set_hooks(app: &AppHandle, on: bool) {
    let (file, hook_dir, port) = with_core(app, |c| (c.paths.claude_settings.clone(), c.paths.hook_dir.display().to_string(), c.config.port));
    match apply_hooks(&file, if on { Action::Install } else { Action::Uninstall }, &hook_dir, port) {
        Ok(backup) => info!("hooks {} (backup: {backup:?})", if on { "installed" } else { "removed" }),
        Err(e) => {
            error!("cannot update {}: {e}", file.display());
            app.dialog()
                .message(format!("Không cập nhật được {}: {e}\nFile không bị thay đổi.", file.display()))
                .title("Claude Buddy")
                .kind(MessageDialogKind::Error)
                .blocking_show();
        }
    }
    ui::refresh_menus(app);
}

/// Keeps the hooks pointing at this install: refreshes outdated ones silently (moved install folder,
/// changed port, the old Node hook) and asks once on the first run when there are none.
/// Blocks on a dialog: call from a worker thread.
fn ensure_hooks(app: &AppHandle) {
    match current_hook_status(app) {
        Err(e) => warn!("settings.json is not readable ({e}); hooks left alone"),
        Ok(HookStatus::Outdated) => set_hooks(app, true),
        Ok(HookStatus::Installed) => {}
        Ok(HookStatus::Missing) => {
            let (asked, file) = with_core(app, |c| (c.config.hooks_asked == Some(true), c.paths.claude_settings.display().to_string()));
            if asked {
                return;
            }
            with_core(app, |c| {
                c.config.hooks_asked = Some(true);
                c.persist();
            });
            let yes = app
                .dialog()
                .message(format!(
                    "Buddy sẽ thêm hook vào {file} (có backup) để biết khi nào Claude đang chạy, đã xong hoặc cần bạn. \
                     Áp dụng cho mọi phiên Claude Code trên máy, ở bất kỳ thư mục nào. Không tốn token. Bật/tắt lại bất cứ lúc nào ở menu khay."
                ))
                .title("Kết nối Claude Buddy với Claude Code?")
                .kind(MessageDialogKind::Info)
                .buttons(MessageDialogButtons::OkCancelCustom("Kết nối".into(), "Để sau".into()))
                .blocking_show();
            if yes {
                set_hooks(app, true);
            }
        }
    }
}

// ---- launch at login ----

#[cfg(windows)]
pub fn apply_login_item(enabled: bool) {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    // Same registry value Electron wrote for V1, so enabling/disabling carries over.
    let run = RegKey::predef(HKEY_CURRENT_USER).create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run");
    match run {
        Ok((key, _)) => {
            if enabled {
                let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
                if let Err(e) = key.set_value("Claude Buddy", &format!("\"{exe}\"")) {
                    warn!("cannot enable launch at login: {e}");
                }
            } else {
                let _ = key.delete_value("Claude Buddy");
            }
        }
        Err(e) => warn!("cannot open the Run key: {e}"),
    }
}

#[cfg(not(windows))]
pub fn apply_login_item(_enabled: bool) {}

// ---- start up ----

/// Windows APIs hand back verbatim paths (`\\?\C:\…`); cmd.exe cannot run a hook stored that way, so drop the prefix.
pub fn plain_path(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy().into_owned();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with(r"UNC\") => PathBuf::from(rest),
        _ => p,
    }
}

#[cfg(test)]
mod tests {
    use super::plain_path;
    use std::path::PathBuf;

    #[test]
    fn verbatim_prefix_is_dropped() {
        assert_eq!(plain_path(PathBuf::from(r"\\?\C:\Apps\Buddy")), PathBuf::from(r"C:\Apps\Buddy"));
        assert_eq!(plain_path(PathBuf::from(r"C:\Apps\Buddy")), PathBuf::from(r"C:\Apps\Buddy"));
        assert_eq!(plain_path(PathBuf::from(r"\\?\UNC\srv\share")), PathBuf::from(r"\\?\UNC\srv\share"));
    }
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().find_map(|a| a.strip_prefix(&format!("{name}=")).map(str::to_owned))
}

fn default_user_data() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("claude-buddy")
}

fn claude_settings_path() -> PathBuf {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_default().join(".claude"));
    dir.join("settings.json")
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let user_data = arg_value(&args, "--user-data-dir").map(PathBuf::from).unwrap_or_else(default_user_data);
    crate::logging::init(user_data.join("logs"));
    let claude_settings = claude_settings_path();

    // The uninstaller runs `claude-buddy.exe --remove-hooks` so Claude Code stops calling a removed app.
    if args.iter().any(|a| a == "--remove-hooks") {
        if let Err(e) = apply_hooks(&claude_settings, Action::Uninstall, "", 0) {
            error!("[hooks] cannot remove: {e}");
        }
        std::process::exit(0);
    }

    let app = tauri::Builder::default()
        // Must be first: a second launch just brings the first one forward.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            info!("second instance started; showing the pet");
            ui::show_pet(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .register_uri_scheme_protocol(crate::asset_protocol::ASSET_SCHEME, |ctx, request| ui::serve_asset(ctx.app_handle(), &request))
        .on_menu_event(|app, event| ui::on_menu_event(app, event.id().as_ref()))
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                info!("window '{}' close requested", window.label());
                // The pet never goes away by closing it; the tray's "Thoát" is the only way out.
                if window.label() == PET {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
            WindowEvent::Destroyed => info!("window '{}' destroyed", window.label()),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            ipc::pet_ready,
            ipc::set_hit_rects,
            ipc::move_by,
            ipc::move_end,
            ipc::focus_session,
            ipc::ack_session,
            ipc::save_thumb,
            ipc::show_menu,
            ipc::open_picker,
            ipc::picker_ready,
            ipc::characters_list,
            ipc::characters_select,
            ipc::characters_open_folder,
            ipc::characters_add,
            ipc::characters_inspect,
            ipc::characters_create,
            ipc::characters_update,
            ipc::characters_remove,
            ipc::pick_files,
            ipc::local_preview_url,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let resources = plain_path(handle.path().resource_dir().unwrap_or_default());
            // From source the characters and hook scripts sit in the repo; installed, next to the exe.
            let (builtin, hook_dir) = if cfg!(debug_assertions) {
                (PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../characters")), PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../hook")))
            } else {
                (resources.join("characters"), resources.join("hook"))
            };
            info!("user data: {} | characters: {} | hooks: {}", user_data.display(), builtin.display(), hook_dir.display());
            let paths = Paths::new(user_data.clone(), builtin.clone(), hook_dir, claude_settings.clone());
            let core = Core::new(paths).ok_or_else(|| format!("Không có nhân vật nào dùng được trong {}", builtin.display()))?;
            handle.manage(Shared(Arc::new(Mutex::new(core))));
            handle.manage(HitState::default());

            ui::create_pet(&handle)?;
            ui::create_tray(&handle)?;
            ui::spawn_hit_test(handle.clone());
            start_server(&handle);
            spawn_tick(handle.clone());
            let h = handle.clone();
            std::thread::spawn(move || ensure_hooks(&h));
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("cannot build the app");

    app.run(|_app, event| match event {
        RunEvent::ExitRequested { api, code, .. } => {
            // Closing the last window, an image viewer, anything: not a reason to quit. Only the tray quits.
            if quitting() {
                info!("exit allowed (code {code:?})");
            } else {
                info!("exit request refused (code {code:?})");
                api.prevent_exit();
            }
        }
        RunEvent::Exit => info!("---- exiting ----"),
        _ => {}
    });
}
