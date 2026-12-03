//! The to-do list: a few things to remember today, kept in `todos.json` beside the config.

use serde_json::{json, Value};
use std::fs;
use std::path::Path;

/// Long enough for a sentence; the text box stops there too.
pub const MAX_TEXT: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub struct Todo {
    pub text: String,
    pub done: bool,
}

pub fn load() -> Vec<Todo> {
    load_from(&crate::config::dir().join("todos.json"))
}

/// Losing a line is not worth interrupting the user for, as with the config.
pub fn save(items: &[Todo]) {
    save_to(&crate::config::dir(), items);
}

fn load_from(path: &Path) -> Vec<Todo> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    parse(text.trim_start_matches('\u{feff}'))
}

fn save_to(dir: &Path, items: &[Todo]) {
    let _ = fs::create_dir_all(dir);
    let tmp = dir.join("todos.json.tmp");
    if fs::write(&tmp, serialize(items)).is_ok() {
        let _ = fs::rename(&tmp, dir.join("todos.json"));
    }
}

fn parse(text: &str) -> Vec<Todo> {
    let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    rows.iter()
        .filter_map(|r| {
            let text = r.get("text")?.as_str()?.trim();
            (!text.is_empty()).then(|| Todo { text: text.to_string(), done: r.get("done").and_then(Value::as_bool).unwrap_or(false) })
        })
        .collect()
}

fn serialize(items: &[Todo]) -> String {
    let rows: Vec<Value> = items.iter().map(|t| json!({ "text": t.text, "done": t.done })).collect();
    serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into())
}

/// The text a new line gets from what was typed: one line, trimmed, at most `MAX_TEXT` characters.
pub fn clean(typed: &str) -> Option<String> {
    let one_line = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = one_line.chars().take(MAX_TEXT).collect();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_skips_blank_or_broken_rows() {
        let items = vec![Todo { text: "Duyệt plan MDP-10147".into(), done: false }, Todo { text: "Gửi PR".into(), done: true }];
        assert_eq!(parse(&serialize(&items)), items);
        assert_eq!(parse(r#"[{"text":"  "},{"done":true},{"text":"a"}]"#), vec![Todo { text: "a".into(), done: false }]);
        assert!(parse("not json").is_empty());
    }

    #[test]
    fn saves_and_loads_from_a_folder() {
        let dir = std::env::temp_dir().join(format!("buddy-todo-{}", std::process::id()));
        let items = vec![Todo { text: "x".into(), done: true }];
        save_to(&dir, &items);
        assert_eq!(load_from(&dir.join("todos.json")), items);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn typed_text_becomes_one_trimmed_line() {
        assert_eq!(clean("  a\r\n b  "), Some("a b".into()));
        assert_eq!(clean("   "), None);
        assert_eq!(clean(&"x".repeat(300)).unwrap().chars().count(), MAX_TEXT);
    }
}
