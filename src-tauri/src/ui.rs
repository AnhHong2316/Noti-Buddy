//! Windows, tray and menus. Two kinds of window only:
//! - the pet: the one persistent WebView (character, bubble, session panel), transparent and always on top;
//! - the character picker: created on demand and destroyed when closed, so its memory is returned.
//!
//! Click-through (V1 bug 2): Electron's `setIgnoreMouseEvents(true, {forward: true})` let the page see mouse moves
//! and flip click-through itself from mouseenter/mouseleave; that is flaky on Windows layered windows and lost
//! the pointer whenever the layout moved under it. Tauri has no "forward" mode at all, so the decision lives in
//! Rust: the renderer reports the rectangles of what is visible (`set_hit_rects`) and the hit-test thread below
//! compares the real cursor position with them. Layout changes can no longer strand the window in the wrong mode.

use crate::app::{apply_login_item, current_hook_status, push_shift, push_state, quit, set_character, set_hooks, with_core, HitState, PET, PICKER};
use crate::asset_protocol::{file_reply, resolve_asset, resolve_local};
use crate::geometry::{clamp_to_area, default_position, pick_area, Rect, WIN_H, WIN_W};
use crate::hooks_config::HookStatus;
use crate::proc;
use std::borrow::Cow;
use std::time::Duration;
use tauri::http::{Request, Response};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, ContextMenu, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};

pub const TRAY_ID: &str = "main";

/// Every window of the app must use the same WebView2 arguments: they share one browser process, and a
/// mismatch makes the second window fail to start. Fewer background features = less memory.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints,MediaRouter,IsolateOrigins,site-per-process --disable-background-networking --disable-component-update --disable-sync --no-first-run --disable-extensions";

// ---- monitors ----

#[derive(Clone, Copy)]
struct Area {
    rect: Rect,
    scale: f64,
}

fn area_of(m: &tauri::Monitor) -> Area {
    let wa = m.work_area();
    let s = m.scale_factor();
    Area {
        rect: Rect { x: wa.position.x as f64 / s, y: wa.position.y as f64 / s, w: wa.size.width as f64 / s, h: wa.size.height as f64 / s },
        scale: s,
    }
}

fn primary_area(app: &AppHandle) -> Option<Area> {
    app.primary_monitor().ok().flatten().map(|m| area_of(&m))
}

/// Work area (logical) of the display a window at logical `p` mostly sits on.
fn area_for_window(app: &AppHandle, p: (f64, f64)) -> Option<Area> {
    let areas: Vec<Area> = app.available_monitors().unwrap_or_default().iter().map(area_of).collect();
    let rects: Vec<Rect> = areas.iter().map(|a| a.rect).collect();
    pick_area(&rects, p).and_then(|i| areas.get(i).copied()).or_else(|| primary_area(app))
}

fn area_at_cursor(app: &AppHandle) -> Option<Area> {
    let c = app.cursor_position().ok()?;
    app.monitor_from_point(c.x, c.y).ok().flatten().map(|m| area_of(&m)).or_else(|| primary_area(app))
}

fn pos_logical(win: &WebviewWindow) -> Option<(f64, f64)> {
    let p = win.outer_position().ok()?;
    let s = win.scale_factor().ok()?;
    Some((p.x as f64 / s, p.y as f64 / s))
}

fn set_pos(win: &WebviewWindow, p: (f64, f64), scale: f64) {
    let _ = win.set_position(PhysicalPosition::new((p.0 * scale).round() as i32, (p.1 * scale).round() as i32));
}

pub fn default_pos(app: &AppHandle) -> (f64, f64) {
    primary_area(app).map(|a| default_position(a.rect)).unwrap_or((100.0, 100.0))
}

// ---- the pet window ----

pub fn create_pet(app: &AppHandle) -> tauri::Result<()> {
    let saved = with_core(app, |c| c.config.position);
    let pos = match saved {
        Some(p) => {
            let p = (p.x, p.y);
            area_for_window(app, p).map(|a| clamp_to_area(p, a.rect)).unwrap_or(p)
        }
        None => default_pos(app),
    };
    let win = WebviewWindowBuilder::new(app, PET, WebviewUrl::App("index.html".into()))
        .title("Claude Buddy")
        .inner_size(WIN_W, WIN_H)
        .position(pos.0, pos.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .visible(false) // shown by pet_ready, once the page is listening
        .additional_browser_args(BROWSER_ARGS)
        .build()?;
    // Transparent pixels must not swallow clicks meant for windows below; the hit-test thread turns clicks on
    // while the cursor is over the character, bubble or panel.
    if let Err(e) = set_click_through(&win, true) {
        warn!("cannot make the pet click-through: {e}");
    }
    info!("pet window created at {:.0},{:.0}", pos.0, pos.1);
    Ok(())
}

/// Click-through on/off for the pet window.
///
/// Not `set_ignore_cursor_events`: tao implements it by adding `WS_EX_LAYERED | WS_EX_TRANSPARENT` and, when turned
/// off, *removing* `WS_EX_LAYERED`. A layered window whose attributes were never set is not drawn at all (the pet was
/// invisible at start-up, then vanished again as soon as the pointer reached it). So the window is kept layered for good,
/// with `SetLayeredWindowAttributes(alpha 255)` so it is drawn normally, and only `WS_EX_TRANSPARENT` is toggled.
#[cfg(windows)]
fn set_click_through(win: &WebviewWindow, on: bool) -> Result<(), String> {
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE, LWA_ALPHA, WS_EX_LAYERED, WS_EX_TRANSPARENT};
    let hwnd = HWND(win.hwnd().map_err(|e| e.to_string())?.0 as _);
    unsafe {
        let current = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut wanted = current | WS_EX_LAYERED.0;
        if on {
            wanted |= WS_EX_TRANSPARENT.0;
        } else {
            wanted &= !WS_EX_TRANSPARENT.0;
        }
        if wanted != current {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted as isize);
        }
        // Idempotent; makes sure a layered window is actually painted.
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).map_err(|e| e.to_string())
    }
}

#[cfg(not(windows))]
fn set_click_through(win: &WebviewWindow, on: bool) -> Result<(), String> {
    win.set_ignore_cursor_events(on).map_err(|e| e.to_string())
}

/// Shows the pet without taking keyboard focus from whatever the user is typing in.
pub fn show_pet(app: &AppHandle) {
    let Some(win) = app.get_webview_window(PET) else { return };
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        match win.hwnd() {
            Ok(h) => unsafe {
                let _ = ShowWindow(HWND(h.0 as _), SW_SHOWNOACTIVATE);
            },
            Err(_) => {
                let _ = win.show();
            }
        }
    }
    #[cfg(not(windows))]
    let _ = win.show();
    let _ = win.set_always_on_top(true);
}

fn pet_visible(app: &AppHandle) -> bool {
    app.get_webview_window(PET).and_then(|w| w.is_visible().ok()).unwrap_or(false)
}

pub fn toggle_pet(app: &AppHandle) {
    if pet_visible(app) {
        if let Some(w) = app.get_webview_window(PET) {
            let _ = w.hide();
        }
    } else {
        show_pet(app);
    }
    refresh_menus(app);
}

/// Puts the pet back on top of every other topmost window (taskbar thumbnails and jump lists, other "always on top"
/// apps). Being topmost is not enough: the newest topmost window wins, so this is repeated while the pet is visible.
#[cfg(windows)]
fn raise_pet(win: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};
    if let Ok(h) = win.hwnd() {
        unsafe {
            let _ = SetWindowPos(HWND(h.0 as _), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

#[cfg(not(windows))]
fn raise_pet(win: &WebviewWindow) {
    let _ = win.set_always_on_top(true);
}

/// Cursor vs. the reported rectangles, every 30 ms while the pet is visible.
pub fn spawn_hit_test(app: AppHandle) {
    let _ = std::thread::Builder::new().name("hit-test".into()).spawn(move || {
        let mut interactive: Option<bool> = None;
        let mut tick = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(30));
            let Some(win) = app.get_webview_window(PET) else { continue };
            if !win.is_visible().unwrap_or(false) {
                interactive = None; // re-decide when it comes back
                continue;
            }
            tick = tick.wrapping_add(1);
            if tick % 5 == 0 {
                raise_pet(&win); // ~every 150 ms
            }
            let hit = app.state::<HitState>();
            let want = if hit.dragging.load(std::sync::atomic::Ordering::SeqCst) {
                true
            } else {
                match (app.cursor_position(), win.outer_position(), win.scale_factor()) {
                    (Ok(c), Ok(p), Ok(s)) => {
                        let (lx, ly) = ((c.x - p.x as f64) / s, (c.y - p.y as f64) / s);
                        hit.rects.lock().map(|r| r.iter().any(|r| r.contains(lx, ly))).unwrap_or(false)
                    }
                    _ => false,
                }
            };
            if interactive != Some(want) {
                match set_click_through(&win, !want) {
                    Ok(()) => {
                        debug!("pet interactive: {want}");
                        interactive = Some(want);
                    }
                    Err(e) => warn!("click-through switch failed: {e}"),
                }
            }
        }
    });
}

// ---- dragging (called by the move_by / move_end commands) ----

pub fn drag(app: &AppHandle, dx: f64, dy: f64, char_w: f64, char_h: f64) {
    let Some(win) = app.get_webview_window(PET) else { return };
    app.state::<HitState>().dragging.store(true, std::sync::atomic::Ordering::SeqCst);
    let (Some(pos), Some(area)) = (pos_logical(&win), area_at_cursor(app)) else { return };
    let (step, changed) = with_core(app, |c| {
        let shift = c.config.shift.unwrap_or(0.0);
        let lift = c.config.lift.unwrap_or(0.0);
        let start = *c.drag.get_or_insert((pos.0 + shift, pos.1 - lift));
        let step = crate::geometry::drag_step(start, dx, dy, area.rect, char_w, char_h);
        c.drag = Some(step.drag);
        let changed = step.shift != shift || step.lift != lift;
        if changed {
            c.config.shift = Some(step.shift);
            c.config.lift = Some(step.lift);
        }
        (step, changed)
    });
    set_pos(&win, step.window, area.scale);
    if changed {
        push_shift(app);
    }
}

pub fn drag_end(app: &AppHandle) {
    app.state::<HitState>().dragging.store(false, std::sync::atomic::Ordering::SeqCst);
    let Some(win) = app.get_webview_window(PET) else { return };
    with_core(app, |c| c.drag = None);
    let Some(pos) = pos_logical(&win) else { return };
    let (p, scale) = match area_for_window(app, pos) {
        Some(a) => (clamp_to_area(pos, a.rect), a.scale),
        None => (pos, win.scale_factor().unwrap_or(1.0)),
    };
    if p != pos {
        set_pos(&win, p, scale);
    }
    with_core(app, |c| c.persist_position(p.0, p.1));
}

fn reset_position(app: &AppHandle) {
    let p = default_pos(app);
    if let Some(win) = app.get_webview_window(PET) {
        let scale = primary_area(app).map_or(1.0, |a| a.scale);
        set_pos(&win, p, scale);
    }
    with_core(app, |c| {
        c.config.shift = Some(0.0);
        c.config.lift = Some(0.0);
        c.persist_position(p.0, p.1);
    });
    push_shift(app);
}

// ---- the picker window ----

/// Opens the character picker, or brings the open one forward. Window creation must not run on the thread that
/// handles UI events (it can deadlock on Windows), so it goes through a worker thread.
pub fn open_picker(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(PICKER) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        // No `.parent(...)`: the picker must never be tied to the pet's life (V1 bug 3).
        let built = WebviewWindowBuilder::new(&app, PICKER, WebviewUrl::App("picker.html".into()))
            .title("Chọn nhân vật — Claude Buddy")
            .inner_size(900.0, 720.0)
            .min_inner_size(640.0, 520.0)
            .background_color(tauri::window::Color(251, 233, 243, 255))
            .visible(false) // shown by picker_ready
            .additional_browser_args(BROWSER_ARGS)
            .build();
        match built {
            Ok(_) => info!("picker window created"),
            Err(e) => warn!("cannot open the picker: {e}"),
        }
    });
}

// ---- tray and menus ----

pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let icon = Image::from_bytes(include_bytes!("../../assets/tray.png"))?;
    let menu = build_menu(app)?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("Claude Buddy")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            match event {
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => toggle_pet(tray.app_handle()),
                // A double click is two single clicks (hide, show) plus this: make sure the pet ends up visible.
                TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => show_pet(tray.app_handle()),
                _ => {}
            }
        })
        .build(app)?;
    Ok(())
}

pub fn refresh_menus(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        match build_menu(app) {
            Ok(m) => {
                let _ = tray.set_menu(Some(m));
            }
            Err(e) => warn!("cannot rebuild the menu: {e}"),
        }
    }
}

/// Right-click menu on the pet: the same menu as the tray.
pub fn popup_menu(app: &AppHandle) {
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        if let (Ok(menu), Some(win)) = (build_menu(&app), app.get_webview_window(PET)) {
            let _ = menu.popup(AsRef::<tauri::Webview>::as_ref(&win).window());
        }
    });
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let (muted, toasts, launch, current, chars) = with_core(app, |c| {
        let chars: Vec<(String, String, bool, u32)> = c.characters.iter().map(|x| (x.id.clone(), x.name.clone(), c.is_locked(x), x.unlock)).collect();
        (c.config.muted, c.config.toasts, c.config.launch_at_login, c.current.clone(), chars)
    });
    let hooks_on = current_hook_status(app).map_or(false, |s| s == HookStatus::Installed);

    let toggle = MenuItem::with_id(app, "toggle", if pet_visible(app) { "Ẩn Buddy" } else { "Hiện Buddy" }, true, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let mute = CheckMenuItem::with_id(app, "mute", "Tắt tiếng", true, muted, None::<&str>)?;
    let toast = CheckMenuItem::with_id(app, "toasts", "Thông báo Windows", true, toasts, None::<&str>)?;
    let picker = MenuItem::with_id(app, "picker", "Chọn nhân vật…", true, None::<&str>)?;
    let char_items = chars
        .iter()
        .map(|(id, name, locked, unlock)| {
            let label = if *locked { format!("🔒 {name} ({unlock} phiên)") } else { name.clone() };
            CheckMenuItem::with_id(app, format!("char:{id}"), label, !*locked, *id == current, None::<&str>)
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let char_refs: Vec<&dyn IsMenuItem<Wry>> = char_items.iter().map(|i| i as &dyn IsMenuItem<Wry>).collect();
    let switch = Submenu::with_id_and_items(app, "switch", "Đổi nhân vật", true, &char_refs)?;
    let open_user = MenuItem::with_id(app, "open-user", "Mở thư mục nhân vật của bạn", true, None::<&str>)?;
    let open_builtin = MenuItem::with_id(app, "open-builtin", "Mở thư mục nhân vật kèm app", true, None::<&str>)?;
    let hooks = CheckMenuItem::with_id(app, "hooks", "Kết nối Claude Code", true, hooks_on, None::<&str>)?;
    let autostart = CheckMenuItem::with_id(app, "autostart", "Khởi động cùng Windows", true, launch, None::<&str>)?;
    let reset = MenuItem::with_id(app, "reset", "Về vị trí mặc định", true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let exit = MenuItem::with_id(app, "quit", "Thoát", true, None::<&str>)?;

    let mut items: Vec<&dyn IsMenuItem<Wry>> = vec![&toggle, &sep1, &mute, &toast, &picker, &switch, &open_user];
    // Built-in characters live next to the installed exe; handy to open only when running from source.
    if cfg!(debug_assertions) {
        items.push(&open_builtin);
    }
    items.extend([&hooks as &dyn IsMenuItem<Wry>, &autostart, &reset, &sep2, &exit]);
    Menu::with_items(app, &items)
}

pub fn on_menu_event(app: &AppHandle, id: &str) {
    match id {
        "toggle" => toggle_pet(app),
        "mute" => {
            with_core(app, |c| {
                c.config.muted = !c.config.muted;
                c.persist();
            });
            push_state(app);
            refresh_menus(app);
        }
        "toasts" => {
            with_core(app, |c| {
                c.config.toasts = !c.config.toasts;
                c.persist();
            });
            refresh_menus(app);
        }
        "picker" => open_picker(app),
        "open-user" => {
            let dir = with_core(app, |c| c.paths.user_chars.clone());
            let _ = std::fs::create_dir_all(&dir);
            proc::open_folder(&dir);
        }
        "open-builtin" => {
            let dir = with_core(app, |c| c.paths.builtin_chars.clone());
            proc::open_folder(&dir);
        }
        "hooks" => {
            // Writes settings.json and may show a dialog: not on the UI thread.
            let app = app.clone();
            std::thread::spawn(move || {
                let on = !matches!(current_hook_status(&app), Ok(HookStatus::Installed));
                set_hooks(&app, on);
            });
        }
        "autostart" => {
            let on = with_core(app, |c| {
                c.config.launch_at_login = !c.config.launch_at_login;
                c.persist();
                c.config.launch_at_login
            });
            apply_login_item(on);
            refresh_menus(app);
        }
        "reset" => reset_position(app),
        "quit" => quit(app),
        other => {
            if let Some(character) = other.strip_prefix("char:") {
                let locked = with_core(app, |c| c.characters.iter().find(|x| x.id == character).map_or(true, |x| c.is_locked(x)));
                if !locked {
                    set_character(app, character);
                }
            }
        }
    }
}

// ---- buddy-asset:// ----

fn not_found() -> Response<Cow<'static, [u8]>> {
    Response::builder().status(404).header("Access-Control-Allow-Origin", "*").body(Cow::Borrowed(&b"Not found"[..])).expect("static response")
}

/// Character media and picked-file previews, with Range support (see asset_protocol.rs).
pub fn serve_asset(app: &AppHandle, req: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = req.uri().path().to_owned();
    let range = req.headers().get("range").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let file = resolve_local(&path).or_else(|| {
        with_core(app, |c| {
            resolve_asset(&path, &|id| c.asset_dir(id)).or_else(|| {
                // A thumbnail kept outside the (read-only) character folder.
                let (id, rest) = path.trim_start_matches('/').split_once('/')?;
                let ch = c.characters.iter().find(|x| x.id == id)?;
                if rest == "thumb.png" { c.thumb_file(ch) } else { None }
            })
        })
    });
    let Some(reply) = file.and_then(|f| file_reply(&f, range.as_deref()).ok()) else { return not_found() };
    let mut b = Response::builder().status(reply.status);
    for (k, v) in reply.headers {
        b = b.header(k, v);
    }
    b.body(Cow::Owned(reply.body)).unwrap_or_else(|_| not_found())
}

/// Tells the pet renderer which character, offsets and state to show (after its page is listening).
pub fn pet_ready(app: &AppHandle) {
    crate::app::push_character(app);
    push_shift(app);
    push_state(app);
    crate::app::request_thumbs(app);
    show_pet(app);
    refresh_menus(app);
}
