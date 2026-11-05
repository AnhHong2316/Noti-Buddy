# Claude Buddy V2

A desktop pet that shows what your Claude Code sessions are doing — rewritten from Electron to **Rust + Tauri 2** to
fit in a fraction of the memory. Same look, same features, same hook protocol and data files as V1, so the old hooks
and your characters, stats and settings keep working.

> ⚠️ **Not launched yet.** Logic is covered by 83 passing tests and the Tauri layer type-checks, but the app has not been
> run or measured; see `docs/CHECKLIST.md` and `docs/BUILD.md`.

## Layout

```
src/                renderer (V1's HTML/CSS/JS) + tauri-shim.js, which keeps the window.buddy / window.picker API
src-tauri/src/      Rust
  session_store, status_text, session_title, stats          session logic
  server                                                     tiny_http: /hook /event /health /sessions
  hooks_config, config, characters, library, migrate,        files and formats shared with V1
  media_kind, white_bg, asset_protocol
  geometry, focus, proc, logging, util                       helpers
  model                                                      all state + the JSON the renderers display (no Tauri)
  app, ui, ipc                                               the thin Tauri layer: windows, tray/menus, commands
src-tauri/tests/    HTTP server over a real socket
tests/              hook script integration test (Node)
hook/ characters/ assets/    unchanged from V1
```

## Windows

Only one WebView is always alive: the pet (character, bubble and session panel). The character picker is created when
opened and destroyed when closed. Menus, dialogs and the tray are native.

## Why it can't repeat V1's two bugs

See `docs/CHECKLIST.md` (bug 2: hover / click-through; bug 3: exit handling and the log file).
