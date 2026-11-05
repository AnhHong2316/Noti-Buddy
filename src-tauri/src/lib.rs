//! Claude Buddy V2: the same desktop pet for Claude Code, rewritten in Rust + Tauri 2.
//!
//! Everything up to `core` is plain logic with no window in sight (and is what `cargo test` covers);
//! `app`, `ui` and `ipc` are the thin Tauri layer on top.

#[macro_use]
pub mod logging;

pub mod asset_protocol;
pub mod characters;
pub mod config;
pub mod model;
pub mod focus;
pub mod geometry;
pub mod hooks_config;
pub mod library;
pub mod media_kind;
pub mod migrate;
pub mod proc;
pub mod server;
pub mod session_store;
pub mod session_title;
pub mod stats;
pub mod status_text;
pub mod util;
pub mod white_bg;

#[cfg(feature = "app")]
mod app;
#[cfg(feature = "app")]
mod ipc;
#[cfg(feature = "app")]
mod ui;

#[cfg(feature = "app")]
pub fn run() {
    app::run();
}
