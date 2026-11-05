# Build, run and measure

Windows 10/11 only. V2 has no runtime dependencies; everything below is for building it.

## 1. Toolchain (once)

| Need | How |
|---|---|
| Rust (MSVC) | `winget install --id Rustlang.Rustup -e`, then open a new shell and run `rustup default stable-x86_64-pc-windows-msvc` |
| MSVC C++ build tools + Windows SDK | Visual Studio Installer → *Modify* → workload **Desktop development with C++** (or `winget install Microsoft.VisualStudio.2022.BuildTools --override "--passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`) |
| WebView2 runtime | already part of Windows 10/11; the installer bootstraps it if missing |
| Tauri CLI | `cargo install tauri-cli --version "^2" --locked` |
| Node 18+ | only for the hook integration test and `scripts/demo.js` |

## 2. Test

```powershell
cargo test --manifest-path src-tauri/Cargo.toml    # logic: sessions, server, characters, library, migrate, hooks config, assets…
node --test tests/hook-script.test.mjs            # the hook scripts against a fake Buddy
# or both:
npm test
```

## 3. Run from source

```powershell
cargo tauri dev
```

In debug builds the characters and hook scripts are read straight from the repo (`characters/`, `hook/`), user data is
`%APPDATA%\claude-buddy` (the same folder V1 uses — your characters, stats and settings are picked up as they are).
Use `claude-buddy.exe --user-data-dir=C:\temp\buddy-test` to try it on a scratch copy.

Set `CLAUDE_BUDDY_DEBUG=1` for verbose logging (click-through transitions).

## 4. Build the installer

```powershell
cargo tauri build          # → src-tauri\target\release\bundle\nsis\Claude Buddy_2.0.0_x64-setup.exe
```

`src-tauri/icons/icon.ico` is generated from `assets/icon.png`; to regenerate every size run `cargo tauri icon assets/icon.png`.

## 5. Measure memory (target: < 100 MB in total)

1. Start Claude Buddy and let it sit for a minute (video characters are the heavy case; also try an image character).
2. Run:

```powershell
npm run ram                                   # one sample
powershell -File scripts/measure-ram.ps1 -Seconds 120   # sample for two minutes and report the peak
```

The script sums the **private working set** of `claude-buddy.exe` and every `msedgewebview2.exe` below it — the number
Task Manager shows as *Memory (private working set)* — and prints PASS/FAIL against 100 MB.
Do the same with V1 (`-Exe "Claude Buddy"`) for the comparison table in `CHECKLIST.md`. Also measure with the picker open,
then closed again: closing it must return the memory (the picker window is destroyed, not hidden).

If the total is over budget, the levers are, in order: (1) the pet preloads every state's video (`applyCharacter` in
`src/renderer.js`) — load only idle + the current state and the rest on demand; (2) WebView2 flags in `BROWSER_ARGS`
(`src-tauri/src/ui.rs`); (3) trimming the number of decoded frames used for the margin scan.

## 6. Diagnosing a machine

Everything goes to `%APPDATA%\claude-buddy\logs\buddy.log` (rotated at 1 MB, previous log in `buddy.log.1`): start-up
paths, each window's creation/close/destroy, every exit request and whether it was allowed, server errors, panics,
focus attempts. For a "the pet disappears" report, ask for this file: the last lines say who asked the app to exit.
