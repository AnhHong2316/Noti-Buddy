# V1 → V2 checklist

Legend: ✅ checked here (test run) · 🟡 compiles and (where logic) unit-tested; needs a real build and a manual check · ⚠️ known difference.

> **Verified so far (GNU toolchain, no MSVC on the machine):** `cargo test --no-default-features` passes 83 tests (80 unit + 3 on a real
> socket); `cargo check` of the whole crate **including the Tauri layer** is clean (Tauri 2.12.5); the hook scripts pass
> `node --test` 5/5. **Not done:** no MSVC build, no installer, the app has never been launched, and memory has not
> been measured. Everything marked 🟡 below is still a manual check on a real build.

## Protocol and data (must not change)

| | V1 | V2 | |
|---|---|---|---|
| Port / bind | 47321, `127.0.0.1`, `CLAUDE_BUDDY_PORT` | same (`config.json` `port`) | 🟡 |
| `POST /hook` raw hook JSON, 8 MB, always empty 200, `X-Buddy-Source/Label/Url` | ✔ | `server.rs` `route()` | 🟡 unit + `tests/server_http.rs` |
| `POST /event` BuddyEvent, 16 KB, 200/400/413 | ✔ | same | 🟡 |
| `GET /health`, `GET /sessions` (camelCase) | ✔ | same | 🟡 |
| Hook scripts (`buddy-hook.cmd`, `.js`, `session-start.ps1`, `focus-window.ps1`) | ✔ | copied unchanged | ✅ `hook-script.test.mjs` 5/5 |
| `~/.claude/settings.json` entries | `hooksConfig.ts` | `hooks_config.rs`, byte-identical output, backup + atomic write | 🟡 |
| `config.json` (+ unknown keys kept) | ✔ | `config.rs` | 🟡 |
| `stats.json`, `characters/<id>/character.json` schema 1, `thumb.png`, `thumbs/` | ✔ | same formats | 🟡 |
| Legacy folder / config migration | `migrate.ts` | `migrate.rs` | 🟡 |
| Data folder | `%APPDATA%\claude-buddy` | same | 🟡 |
| Launch at login | Run key "Claude Buddy" | same value | 🟡 |

## Features

| Feature | V2 | |
|---|---|---|
| Transparent always-on-top pet, drag, edge sliding to every screen edge | `pet`/`geometry.rs` (drag math unit-tested) | 🟡 |
| 5 states, media svg/png/gif/webp/apng/webm/mp4, motions, scale, margin trim, fixed stage | renderer unchanged | 🟡 |
| Bubble, session panel, click session → terminal/IDE window or portal link | renderer + `focus.rs` | 🟡 |
| Sounds (custom per character, synthesized chime) | renderer unchanged | 🟡 |
| Windows toasts (waiting/done/error, unlock) | `tauri-plugin-notification` | ⚠️ clicking a toast no longer focuses the session (plugin has no click callback) |
| Tray icon + menu (hide/show, mute, toasts, picker, switch, folders, hooks, autostart, reset, quit) | `ui.rs` | 🟡 |
| Right-click menu on the pet | same menu via `popup` | 🟡 |
| Character picker: list, select, preview, locked characters | picker unchanged + `tauri-shim.js` | 🟡 |
| Add folder / create from files / edit / delete / restore original | `library.rs` | 🟡 |
| Drop files into the add dialog | Tauri drag-drop event replayed as DOM drop | 🟡 |
| White-background removal, thumbnails | `white_bg.rs` (`image` crate) / renderer canvas | 🟡 |
| Hook install/refresh, first-run question, `--remove-hooks` on uninstall | `app.rs`, `installer.nsh` | 🟡 |
| Single instance (second launch shows the pet) | `tauri-plugin-single-instance` | 🟡 |
| Dead-process detection, 15 s tick, decay rules | `app.rs` `spawn_tick`, `session_store.rs` | 🟡 |
| Unlock by completed sessions | `stats.rs` | 🟡 |
| Installer | NSIS (`cargo tauri build`) | ⚠️ English only; installs to `%LOCALAPPDATA%\Claude Buddy` (V1: `Programs\Claude Buddy`) |
| `scripts/hooks.js`, `make-icon.js`, `remove-white-bg.js` | not ported (hooks: tray menu / installer; white bg: add dialog) | ⚠️ |

## Look

The renderer HTML/CSS/JS is V1's, so the look is identical. Changes: CSP for the Tauri origins, `tauri-shim.js`, hit
rectangles instead of mouseenter/leave, in-place list updates, and three flex rules in `style.css` so the panel shrinks
instead of being clipped. 🟡 compare screenshots side by side (idle, working with 2 sessions + panel open, picker).

## Memory (target < 100 MB total including `msedgewebview2`)

| | V1 | V2 |
|---|---|---|
| Processes | _fill in_ | _fill in_ |
| Total private working set, idle, image character | _fill in_ | _fill in_ |
| … with video character | _fill in_ | _fill in_ |
| … with picker open / after closing it | _fill in_ | _fill in_ |

Measure with `scripts/measure-ram.ps1` (see `BUILD.md`). Not measured yet.

## Bug 2 — content disappears when hovering the other tab

Causes found in V1 (code reading, not reproduced):
1. `render()` rebuilt the whole session list and the bubble on every event; two active tabs = constant events, so the
   hovered row (and its tooltip) was destroyed and recreated under the pointer.
2. Click-through was toggled from `mouseenter`/`mouseleave` on `.hit` elements under `setIgnoreMouseEvents(true, {forward:true})`.
   Forwarded moves are unreliable on Windows layered windows; when the layout shifted under a still pointer the "enter" was
   missed and the window stayed click-through.
3. The stack (character 190 + bubble up to ~95 + panel 170 + gaps) exceeded the 440 px window, so the top was clipped.

V2: (1) rows kept per session id, bubble rebuilt only on change; (2) Rust compares the real cursor position with the
rectangles the renderer reports, every 30 ms — layout changes can't strand the mode; (3) the panel is the flexible part.
Verify: two Claude Code tabs working, open the panel, move across rows for a minute — rows and tooltips stay; the pet
stays clickable. 🟡

## Bug 3 — closing an image closes the pet (one machine)

V1 has no image-viewer window (the picker is a separate top-level window, `window-all-closed` is a no-op), so the cause
is not visible in code. Candidates: the OS viewer sharing a process/job with Buddy; `server.on("error") → app.quit()`;
an unlogged renderer/GPU crash; an unexpected `app.quit()` path.
V2 design: exit only through the tray (`QUIT` flag; every other `ExitRequested` is refused and logged); closing the pet
only hides it; picker has no parent; Explorer/browser are started detached (`proc.rs`); everything logged to
`%APPDATA%\claude-buddy\logs\buddy.log`. Verify on the affected machine: open any image, close it, pet must stay; if it
still disappears, the log's last lines show whether an exit was requested and by whom. 🟡
