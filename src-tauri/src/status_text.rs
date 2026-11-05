//! Display text composed once in Rust so toasts, bubble and panel say the same thing (port of statusText.ts).

use crate::session_store::{Session, State, StepStatus};

const TITLE_IN_LINE: usize = 24;

/// Short status after the session label: "test…", "test done ✓", "test fail ✗".
pub fn status_of(s: &Session) -> String {
    match s.state {
        State::Working => match (&s.step, &s.activity) {
            (Some(step), _) => format!("{step}…"),
            (None, Some(a)) => format!("{a}…"),
            _ => "đang chạy…".into(),
        },
        State::Waiting => s.step.as_ref().map_or("cần bạn".into(), |x| format!("{x} · cần bạn")),
        State::Done => s.step.as_ref().map_or("xong ✓".into(), |x| format!("{x} done ✓")),
        State::Error => s.step.as_ref().map_or("lỗi ✗".into(), |x| format!("{x} fail ✗")),
        State::Idle => "rảnh".into(),
    }
}

/// Label plus the session name, so sessions of the same project can be told apart: "Backend · Sửa lỗi đăng nhập".
pub fn name_of(s: &Session) -> String {
    name_of_max(s, TITLE_IN_LINE)
}

pub fn name_of_max(s: &Session, max: usize) -> String {
    match &s.title {
        Some(t) if !t.is_empty() && *t != s.label => {
            let t = if t.chars().count() > max {
                let cut: String = t.chars().take(max - 1).collect();
                format!("{}…", cut.trim_end())
            } else {
                t.clone()
            };
            format!("{} · {}", s.label, t)
        }
        _ => s.label.clone(),
    }
}

pub fn line_of(s: &Session) -> String {
    format!("{}: {}", name_of(s), status_of(s))
}

fn default_detail(state: State) -> Option<&'static str> {
    match state {
        State::Waiting => Some("Claude đang chờ bạn phản hồi"),
        State::Done => Some("Claude đã hoàn thành lượt làm việc"),
        State::Error => Some("Phiên gặp lỗi hoặc bị dừng"),
        _ => None,
    }
}

fn non_empty(v: &Option<String>) -> Option<String> {
    v.clone().filter(|x| !x.is_empty())
}

/// Second line: what it needs / how it ended / what it is working on.
pub fn detail_of(s: &Session) -> Option<String> {
    match s.state {
        State::Waiting | State::Error => non_empty(&s.message).or_else(|| default_detail(s.state).map(str::to_owned)),
        State::Done => non_empty(&s.summary).or_else(|| non_empty(&s.message)).or_else(|| default_detail(State::Done).map(str::to_owned)),
        // With an explicit step the activity is the extra detail; otherwise the request being handled.
        State::Working => {
            let with_step = if s.step.is_some() { non_empty(&s.activity) } else { None };
            with_step.or_else(|| non_empty(&s.task)).or_else(|| non_empty(&s.message))
        }
        State::Idle => None,
    }
}

/// Finished steps before the current one: "✓ implement · ✗ test".
pub fn history_of(s: &Session) -> Option<String> {
    let steps = s.steps.as_deref().unwrap_or(&[]);
    let n = steps.len();
    let past: Vec<String> = steps
        .iter()
        .enumerate()
        .filter(|(i, x)| !(*i == n.saturating_sub(1) && (x.status == StepStatus::Running || s.state == State::Done || s.state == State::Error)))
        .map(|(_, x)| {
            let mark = match x.status {
                StepStatus::Fail => "✗",
                StepStatus::Done => "✓",
                StepStatus::Running => "…",
            };
            format!("{mark} {}", x.name)
        })
        .collect();
    if past.is_empty() {
        None
    } else {
        Some(past.join(" · "))
    }
}

pub fn toast_of(s: &Session) -> (String, String) {
    let icon = match s.state {
        State::Waiting => "⏳",
        State::Done => "✅",
        State::Error => "❌",
        _ => "",
    };
    (format!("{icon} {}", line_of(s)).trim().to_owned(), detail_of(s).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_store::{BuddyEvent, SessionStore, Step};

    fn session(state: &str, mutate: impl FnOnce(&mut BuddyEvent)) -> Session {
        let mut store = SessionStore::default();
        let mut e = BuddyEvent::new("s", "x");
        e.event = None;
        e.state = Some(state.into());
        e.label = Some("MDP-1".into());
        mutate(&mut e);
        store.apply(&e).unwrap();
        store.list().remove(0)
    }

    #[test]
    fn status_per_state() {
        assert_eq!(status_of(&session("working", |_| {})), "đang chạy…");
        assert_eq!(status_of(&session("working", |e| e.activity = Some("sửa a.ts".into()))), "sửa a.ts…");
        assert_eq!(status_of(&session("done", |e| e.step = Some("test".into()))), "test done ✓");
        assert_eq!(status_of(&session("error", |_| {})), "lỗi ✗");
        // a step is only recorded by working/done/error events; a waiting session keeps the one it had
        assert_eq!(status_of(&session("waiting", |e| e.step = Some("test".into()))), "cần bạn");
        let mut waiting = session("waiting", |_| {});
        waiting.step = Some("test".into());
        assert_eq!(status_of(&waiting), "test · cần bạn");
    }

    #[test]
    fn name_adds_a_clipped_title() {
        let s = session("working", |e| e.title = Some("Sửa lỗi đăng nhập cho người dùng mới rất dài".into()));
        assert_eq!(name_of(&s), "MDP-1 · Sửa lỗi đăng nhập cho n…");
        assert_eq!(name_of(&session("working", |e| e.title = Some("MDP-1".into()))), "MDP-1");
    }

    #[test]
    fn detail_and_toast() {
        let s = session("done", |e| e.summary = Some("Đã sửa xong".into()));
        assert_eq!(detail_of(&s).as_deref(), Some("Đã sửa xong"));
        let (title, body) = toast_of(&s);
        assert_eq!(title, "✅ MDP-1: xong ✓");
        assert_eq!(body, "Đã sửa xong");
        assert_eq!(detail_of(&session("waiting", |_| {})).as_deref(), Some("Claude đang chờ bạn phản hồi"));
        assert_eq!(detail_of(&session("idle", |_| {})), None);
    }

    #[test]
    fn history_lists_finished_steps_only() {
        let mut s = session("working", |_| {});
        s.steps = Some(vec![
            Step { name: "implement".into(), status: StepStatus::Done },
            Step { name: "test".into(), status: StepStatus::Fail },
            Step { name: "fix".into(), status: StepStatus::Running },
        ]);
        assert_eq!(history_of(&s).as_deref(), Some("✓ implement · ✗ test"));
    }
}
