//! Session name read from the end of a Claude Code transcript (port of sessionTitle.ts).

use crate::util::now_ms;
use serde_json::Value;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

/// Claude Code appends title entries again and again, so the end of the transcript holds the current ones.
const TAIL_BYTES: u64 = 256 * 1024;
const MIN_INTERVAL_MS: i64 = 15_000;

/// The latest name set with /rename or --name (`custom-title`) wins over the latest generated one (`ai-title`).
pub fn title_from_transcript_tail(text: &str) -> Option<String> {
    let (mut custom, mut ai): (Option<String>, Option<String>) = (None, None);
    for line in text.split('\n') {
        if !line.contains("-title\"") {
            continue;
        }
        // The first line of the tail is usually cut off: it just fails to parse.
        let Ok(j) = serde_json::from_str::<Value>(line.trim()) else { continue };
        match j.get("type").and_then(Value::as_str) {
            Some("custom-title") => {
                if let Some(t) = j.get("customTitle").and_then(Value::as_str) {
                    custom = Some(t.to_owned());
                }
            }
            Some("ai-title") => {
                if let Some(t) = j.get("aiTitle").and_then(Value::as_str) {
                    ai = Some(t.to_owned());
                }
            }
            _ => {}
        }
    }
    let t = [custom, ai].into_iter().flatten().find(|t| !t.is_empty())?;
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

fn read_tail(path: &str) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let len = size.min(TAIL_BYTES);
    f.seek(SeekFrom::Start(size - len))?;
    let mut buf = Vec::with_capacity(len as usize);
    f.take(len).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Reads session names from transcripts, at most once per session every 15 seconds.
#[derive(Default)]
pub struct SessionTitles {
    checked: HashMap<String, i64>,
}

impl SessionTitles {
    pub fn read(&mut self, session_id: &str, transcript: &str) -> Option<String> {
        self.read_at(session_id, transcript, now_ms())
    }

    pub fn read_at(&mut self, session_id: &str, transcript: &str, now: i64) -> Option<String> {
        if let Some(prev) = self.checked.get(session_id) {
            if now - prev < MIN_INTERVAL_MS {
                return None;
            }
        }
        self.checked.insert(session_id.to_owned(), now);
        if self.checked.len() > 500 {
            if let Some(oldest) = self.checked.iter().min_by_key(|(_, t)| **t).map(|(k, _)| k.clone()) {
                self.checked.remove(&oldest);
            }
        }
        if !transcript.to_ascii_lowercase().ends_with(".jsonl") {
            return None;
        }
        read_tail(transcript).ok().and_then(|t| title_from_transcript_tail(&t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_title_beats_ai_title_and_latest_wins() {
        let text = [
            "cut off garbage",
            r#"{"type":"ai-title","aiTitle":"First"}"#,
            r#"{"type":"custom-title","customTitle":"Mine"}"#,
            r#"{"type":"ai-title","aiTitle":"Second"}"#,
        ]
        .join("\n");
        assert_eq!(title_from_transcript_tail(&text).as_deref(), Some("Mine"));
        assert_eq!(title_from_transcript_tail(r#"{"type":"ai-title","aiTitle":"  A   b "}"#).as_deref(), Some("A b"));
        assert_eq!(title_from_transcript_tail("{}"), None);
    }

    #[test]
    fn reads_a_file_at_most_every_15_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("t.jsonl");
        std::fs::write(&f, r#"{"type":"ai-title","aiTitle":"Hello"}"#).unwrap();
        let p = f.to_str().unwrap();
        let mut t = SessionTitles::default();
        assert_eq!(t.read_at("s", p, 1_000).as_deref(), Some("Hello"));
        assert_eq!(t.read_at("s", p, 5_000), None);
        assert_eq!(t.read_at("s", p, 20_000).as_deref(), Some("Hello"));
        assert_eq!(t.read_at("x", "notes.txt", 1_000), None);
    }
}
