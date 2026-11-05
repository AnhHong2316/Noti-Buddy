//! Completed-session counter that drives character unlocks (port of stats.ts). Same stats.json format.

use crate::util::atomic_write;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

/// Session ids remembered so a session is never counted twice (also across restarts).
const MAX_REMEMBERED: usize = 1000;

/// A character with `unlock` > 0 stays locked until that many sessions are completed.
pub fn is_locked(unlock: u32, sessions: u64) -> bool {
    u64::from(unlock) > sessions
}

/// Indexes of characters (by their `unlock` values) that became available when the total went from `before` to `after`.
pub fn newly_unlocked(unlocks: &[u32], before: u64, after: u64) -> Vec<usize> {
    unlocks.iter().enumerate().filter(|(_, u)| u64::from(**u) > before && u64::from(**u) <= after).map(|(i, _)| i).collect()
}

pub struct Stats {
    file: PathBuf,
    sessions: u64,
    counted: Vec<String>,
    max_remembered: usize,
}

impl Stats {
    pub fn new(file: &Path) -> Self {
        Self::with_limit(file, MAX_REMEMBERED)
    }

    pub fn with_limit(file: &Path, max_remembered: usize) -> Self {
        let (sessions, counted) = Self::read(file);
        Stats { file: file.to_path_buf(), sessions, counted, max_remembered }
    }

    fn read(file: &Path) -> (u64, Vec<String>) {
        let Ok(text) = fs::read_to_string(file) else { return (0, vec![]) };
        let Ok(v) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { return (0, vec![]) };
        let sessions = v.get("sessions").and_then(Value::as_f64).filter(|n| n.is_finite() && *n > 0.0).map_or(0, |n| n.floor() as u64);
        let counted = v
            .get("counted")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        (sessions, counted)
    }

    pub fn sessions(&self) -> u64 {
        self.sessions
    }

    /// Counts a session once (the first time it completes a turn). Returns false when it was already counted.
    pub fn record(&mut self, session_id: &str) -> bool {
        if self.counted.iter().any(|x| x == session_id) {
            return false;
        }
        self.counted.push(session_id.to_owned());
        if self.counted.len() > self.max_remembered {
            let extra = self.counted.len() - self.max_remembered;
            self.counted.drain(0..extra);
        }
        self.sessions += 1;
        self.save();
        true
    }

    fn save(&self) {
        let body = serde_json::to_string_pretty(&json!({ "sessions": self.sessions, "counted": self.counted })).unwrap_or_default();
        if let Err(e) = atomic_write(&self.file, body.as_bytes()) {
            crate::error!("[stats] cannot save: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_each_session_once_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stats.json");
        let mut s = Stats::new(&file);
        assert!(s.record("a"));
        assert!(!s.record("a"));
        assert!(s.record("b"));
        assert_eq!(s.sessions(), 2);
        let again = Stats::new(&file);
        assert_eq!(again.sessions(), 2);
    }

    #[test]
    fn remembers_a_bounded_number_of_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Stats::with_limit(&dir.path().join("stats.json"), 2);
        for id in ["a", "b", "c"] {
            s.record(id);
        }
        assert!(s.record("a")); // "a" was forgotten
    }

    #[test]
    fn broken_file_starts_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stats.json");
        fs::write(&file, "{nope").unwrap();
        assert_eq!(Stats::new(&file).sessions(), 0);
    }

    #[test]
    fn unlock_thresholds() {
        assert!(is_locked(5, 4));
        assert!(!is_locked(5, 5));
        assert!(!is_locked(0, 0));
        assert_eq!(newly_unlocked(&[0, 3, 5, 9], 2, 5), vec![1, 2]);
    }
}
