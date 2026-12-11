# Claude Buddy

A desktop companion for Claude Code on Windows. A small animated character sits on top of your screen and
shows what your Claude Code sessions are doing: working, waiting for you, done or failed. Agent Console
(Assistant-Agent) reports its tasks through the same channel, such as plans waiting for approval or builds in progress.

Version 3.0 is a native Windows app written in Rust (Win32 + tiny-skia), with no WebView:

| | 2.x (Tauri / WebView2) | 3.0 (native) |
|---|---|---|
| CPU while the character animates | ~85% of one core | ~0.2% |
| Private memory | ~300 MB | ~4 MB |
| Disk cache | ~8 MB (WebView2) | none besides prepared animations |

## Install

On Windows 10 or 11, open PowerShell (no admin rights needed) and run:

```powershell
irm https://raw.githubusercontent.com/AnhHong2316/Noti-Buddy/master/setup.ps1 | iex
```

This downloads the latest release, installs it to `%LOCALAPPDATA%\Claude Buddy`, connects it to Claude Code
(your `~/.claude/settings.json` is backed up first; other tools' hooks are kept), adds a Start menu shortcut,
starts it with Windows and starts it now. Run the same line again to update; your settings and characters stay.

Claude Code sessions that were already open before the install start reporting after you restart them.

To uninstall: right-click the character, choose **Thoát**, then delete `%LOCALAPPDATA%\Claude Buddy`, the
`ClaudeBuddy` value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, and the Start menu shortcut.
Turn off **Kết nối Claude Code** in Settings first to remove its hooks.

## Features

- **Session status at a glance.** The character reacts to every Claude Code session. A bubble lists the sessions
  that need you, and a red badge counts them (`2 chờ bạn · 1 lỗi`).
- **Session panel.** Click the character to list the sessions that are running, waiting or failed. Idle sessions
  are left out. Click a row to open its terminal window or, for Agent Console tasks, its dashboard page. Clicking
  never clears a status: a waiting session stays flagged until you answer it. The ✕ on the hovered row puts a
  waiting or failed session away by hand, except an Agent Console task waiting on you (the agent clears it).
- **Notifications.** Windows notifications and sounds when a session finishes, needs you or fails. Clicking a
  notification opens that session. Nothing pops up during presentations, full-screen apps or Focus Assist.
- **To-do list.** Right-click the character, then choose **To Do list**, to note what you need to do today. Tick a
  line to cross it out, or remove it with ✕.
- **Characters.** Seven characters ship with the app. You can add your own from images, GIFs or videos, one per
  state. Double-click the character to open the character window.
- **Looks.** Default (pastel yellow) and Christmas (snow, string lights and a festive picture behind the
  character card). Switch from the right-click menu, Settings, or the **Đổi theme** button.
- **Usage.** Token usage for today, this week and this month, read from Claude Code's local transcripts.

## Repository layout

| Path | Contents |
|---|---|
| `native/src` | The app: window, tray and menus (`window.rs`), session store (`store.rs`), HTTP server (`server.rs`), Claude Code hook command (`hook.rs`, `hooks_config.rs`), character window (`picker.rs`, `host_win.rs`), drawing (`render.rs`, `fx.rs`, `theme.rs`, `hero_bg.rs`), media and animations (`media.rs`, `webm.rs`, `mf.rs`, `anim.rs`, `motion.rs`, `sheet.rs`), to-do list (`todo.rs`), usage (`usage.rs`) |
| `native/assets` | App icon and the pictures behind the character card, one per look |
| `native/install.ps1` | Installs or updates the app for the current user |
| `characters/` | Characters bundled with the app (read-only in the app) |
| `setup.ps1` | One-line install of the latest release (see [Install](#install)) |
| `.github/workflows/release.yml` | Builds the app and publishes a release zip when a `v*` tag is pushed |
| `LICENSE` | MIT License |

## Build and install

Requirements: Windows 10 or 11 and the stable Rust toolchain (MSVC).

```powershell
cd native
cargo test --release
cargo build --release
powershell -NoProfile -ExecutionPolicy Bypass -File install.ps1
```

`install.ps1` does the following:

- stops a running Buddy;
- installs `claude-buddy.exe` and the bundled characters to `%LOCALAPPDATA%\Claude Buddy`;
- points Claude Code's hooks at `claude-buddy.exe hook 47321`, after backing up `~/.claude/settings.json`
  (other tools' hooks are kept);
- registers Buddy to start with Windows when `launchAtLogin` is on;
- starts the app.

Pass `-NoStart` to install without starting it.

To try a build without touching your installed copy, run it with its own data folder and port:

```powershell
$env:CLAUDE_BUDDY_HOME = "$env:TEMP\buddy-test"
$env:CLAUDE_BUDDY_BUILTIN = "$PWD\..\characters"
.\target\release\claude-buddy.exe
```

Then set `port` in `$env:TEMP\buddy-test\config.json` to a free port, such as 47400, and restart the test copy.

## Data

Everything is stored in `%APPDATA%\claude-buddy`:

| File | Contents |
|---|---|
| `config.json` | Port, character, position, size, look and switches. Unknown keys are preserved on save. |
| `todos.json` | The to-do list |
| `sessions.json` | Sessions restored after a restart |
| `usage.bin` | Token usage index |
| `characters\` | Characters you added |
| `cache\` | Prepared animations, rebuilt when missing |

## Local API

Buddy listens on `127.0.0.1:47321` and only accepts requests from the same machine.

| Endpoint | Purpose |
|---|---|
| `POST /hook` | A Claude Code hook payload. Optional headers: `X-Buddy-Source`, `X-Buddy-Label`, `X-Buddy-Url`, `X-Buddy-Pid`. |
| `POST /event` | A status from another tool. JSON fields: `session_id`, `state`, `event`, `message`, `activity`, `step`, `task`, `label`, `source`, `url`, `silent`. |
| `GET /sessions` | Current sessions as JSON |
| `GET /health` | `{"ok":true}` |

Agent Console reports each task as `session_id: "task:<key>"` with `source: "agent-console"`. Hooks from its
`claude -p` runs that carry the same `label` are merged into that task row. Set `silent: true` to change a state
without a notification or sound, for example to resync after Buddy restarts.

## License

MIT License. Copyright (c) 2026 Anh Hongg. See [LICENSE](LICENSE).

The song "Jingle Bells" (J. Pierpont, 1857) is in the public domain.
