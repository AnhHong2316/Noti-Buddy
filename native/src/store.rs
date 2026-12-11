//! Session state machine: turns hook events into per-session states and picks what the buddy shows.

use crate::i18n::t;
use serde_json::{json, Value};
use std::collections::HashMap;

const MAX_STEPS: usize = 6;
const MAX_TEXT: usize = 120;
const DONE_DECAY_MS: u64 = 5 * 60_000;
const WORKING_STALE_MS: u64 = 15 * 60_000;
const STALE_MS: u64 = 30 * 60_000;
/// A session whose Claude process is still there stays listed however quiet it is. This only bounds
/// the case of its process id having gone to some other program.
const LIVE_STALE_MS: u64 = 24 * 60 * 60_000;
#[cfg(any(windows, target_os = "macos"))]
const SESSIONS_FILE: &str = "sessions.json";
/// Turns shorter than this finish silently: a sound for every one-liner would be noise.
const MIN_WORK_MS_FOR_NOTIFY: u64 = 10_000;
/// Source Agent Console puts on everything it sends: its own task rows and the hooks of its `claude -p` runs.
const AGENT_CONSOLE: &str = "agent-console";

/// Whether a row offers ✕ to put its alert away by hand. Only "needs you" and errors: "done" fades on its
/// own, and an agent task waiting on you is cleared by the agent (it knows when the plan was approved).
/// Errors always can: a failed run, or a task the agent no longer reports, would otherwise stay up.
pub fn dismissable(s: &Session) -> bool {
    match s.state {
        State::Error => true,
        State::Waiting => !(s.source == AGENT_CONSOLE && s.id.starts_with(TASK_PREFIX)),
        _ => false,
    }
}
/// The row Agent Console reports for one task: `task:<key>`.
const TASK_PREFIX: &str = "task:";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Idle,
    Working,
    Waiting,
    Done,
    Error,
}

impl State {
    pub fn parse(s: &str) -> Option<State> {
        Some(match s {
            "idle" => State::Idle,
            "working" => State::Working,
            "waiting" => State::Waiting,
            "done" => State::Done,
            "error" => State::Error,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Working => "working",
            State::Waiting => "waiting",
            State::Done => "done",
            State::Error => "error",
        }
    }

    /// Higher wins when several sessions compete for the character.
    fn priority(self) -> u8 {
        match self {
            State::Idle => 0,
            State::Done => 1,
            State::Working => 2,
            State::Error => 3,
            State::Waiting => 4,
        }
    }

    pub fn needs_attention(self) -> bool {
        matches!(self, State::Done | State::Waiting | State::Error)
    }
}

#[derive(Default, Clone, Debug)]
pub struct Event {
    pub session_id: String,
    pub event: String,
    pub state: Option<String>,
    pub cwd: Option<String>,
    pub notification_type: Option<String>,
    pub message: Option<String>,
    pub transcript: Option<String>,
    pub title: Option<String>,
    pub task: Option<String>,
    pub activity: Option<String>,
    pub summary: Option<String>,
    pub step: Option<String>,
    pub source: Option<String>,
    pub label: Option<String>,
    pub url: Option<String>,
    pub pid: Option<u32>,
    /// A resync (Agent Console re-sending what a restarted Buddy lost): change state, but no toast or sound.
    pub silent: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Step {
    pub name: String,
    pub status: StepStatus,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StepStatus {
    Running,
    Done,
    Fail,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub label: String,
    pub source: String,
    pub state: State,
    pub updated_at: u64,
    pub cwd: Option<String>,
    pub pid: Option<u32>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub task: Option<String>,
    pub summary: Option<String>,
    pub message: Option<String>,
    pub activity: Option<String>,
    pub step: Option<String>,
    pub steps: Vec<Step>,
    pub ended: bool,
    pub work_started_at: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Transition {
    pub session: Session,
    pub to: State,
    pub notify: bool,
}

enum Target {
    Ignore,
    End,
    To(State),
}

fn target_for(ev: &Event) -> Result<Target, String> {
    if let Some(s) = &ev.state {
        return State::parse(s).map(Target::To).ok_or_else(|| format!("unknown state: {s}"));
    }
    Ok(match ev.event.as_str() {
        "SessionStart" => Target::To(State::Idle),
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => Target::To(State::Working),
        "Notification" => match ev.notification_type.as_deref() {
            None | Some("permission_prompt") | Some("elicitation_dialog") => Target::To(State::Waiting),
            _ => Target::Ignore,
        },
        "Stop" => Target::To(State::Done),
        "StopFailure" => Target::To(State::Error),
        "SessionEnd" => Target::End,
        other => return Err(format!("unknown event: {other}")),
    })
}

fn label_for(ev: &Event) -> String {
    if let Some(l) = &ev.label {
        return l.clone();
    }
    if let Some(last) = ev.cwd.as_deref().and_then(|c| c.split(['\\', '/']).filter(|p| !p.is_empty()).last()) {
        return last.to_string();
    }
    ev.session_id.chars().take(8).collect()
}

/// Collapses whitespace and cuts to `max` characters; None when nothing is left.
pub fn text(v: Option<&str>, max: usize) -> Option<String> {
    let t = v?.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return None;
    }
    if t.chars().count() > max {
        let cut: String = t.chars().take(max.saturating_sub(1)).collect();
        return Some(cut + "…");
    }
    Some(t)
}

/// A new step closes the previous one, so the history reads implement → test → fix.
fn update_steps(s: &mut Session, target: State, step: Option<String>) {
    let name = step.clone().or_else(|| s.step.clone());
    if target == State::Working {
        if let Some(step) = step {
            if let Some(last) = s.steps.last_mut() {
                if last.status == StepStatus::Running && last.name != step {
                    last.status = StepStatus::Done;
                }
            }
            let same_running = s.steps.last().is_some_and(|l| l.status == StepStatus::Running && l.name == step);
            if !same_running {
                s.steps.push(Step { name: step.clone(), status: StepStatus::Running });
            }
            s.step = Some(step);
        }
    } else if matches!(target, State::Done | State::Error) {
        if let Some(name) = name {
            let status = if target == State::Done { StepStatus::Done } else { StepStatus::Fail };
            match s.steps.last_mut() {
                Some(last) if last.name == name => last.status = status,
                _ => s.steps.push(Step { name: name.clone(), status }),
            }
            s.step = Some(name);
        }
    }
    if s.steps.len() > MAX_STEPS {
        let extra = s.steps.len() - MAX_STEPS;
        s.steps.drain(..extra);
    }
}

#[derive(Default)]
pub struct Store {
    sessions: HashMap<String, Session>,
}

impl Store {
    pub fn apply(&mut self, ev: &Event, now: u64) -> Result<Option<Transition>, String> {
        if ev.session_id.is_empty() {
            return Err("session_id is required".into());
        }
        let target = target_for(ev)?;
        // Agent Console: the hooks of a `claude -p` run for a task fold into the task row the agent reports,
        // so each task is ONE row instead of a task row plus a session row. (Claude Buddy V2 behaviour.)
        if let Some(task_id) = self.agent_task_for(ev) {
            return Ok(self.fold_into_task(&task_id, ev, now));
        }
        if matches!(target, Target::To(State::Working | State::Waiting)) {
            self.drop_folded_runs(ev);
        }
        if let Target::End = target {
            let Some(existing) = self.sessions.get_mut(&ev.session_id) else { return Ok(None) };
            match existing.state {
                // Closed or killed while Claude was still at it: that is worth knowing.
                State::Working => return Ok(self.fail(&ev.session_id, t("Phiên kết thúc khi Claude đang chạy", "The session ended while Claude was working"), now)),
                // Headless runs send Stop and SessionEnd back to back; keep the result visible.
                State::Done | State::Waiting | State::Error => existing.ended = true,
                State::Idle => {
                    self.sessions.remove(&ev.session_id);
                }
            }
            return Ok(None);
        }

        let from = self.sessions.get(&ev.session_id).map(|s| s.state);
        let s = self.sessions.entry(ev.session_id.clone()).or_insert_with(|| Session {
            id: ev.session_id.clone(),
            label: label_for(ev),
            source: ev.source.clone().filter(|x| !x.is_empty()).unwrap_or_else(|| "cli".into()),
            state: State::Idle,
            updated_at: now,
            cwd: None,
            pid: None,
            url: None,
            title: None,
            task: None,
            summary: None,
            message: None,
            activity: None,
            step: None,
            steps: Vec::new(),
            ended: false,
            work_started_at: None,
        });
        if let Some(l) = &ev.label {
            s.label = l.clone();
        }
        if let Some(src) = ev.source.as_ref().filter(|x| !x.is_empty()) {
            s.source = src.clone();
        }
        if let Some(c) = ev.cwd.as_ref().filter(|x| !x.is_empty()) {
            s.cwd = Some(c.clone());
        }
        if let Some(p) = ev.pid.filter(|p| *p > 0) {
            s.pid = Some(p);
        }
        if let Some(u) = &ev.url {
            let lower = u.to_ascii_lowercase();
            if u.len() <= 2000 && (lower.starts_with("http://") || lower.starts_with("https://")) {
                s.url = Some(u.clone());
            }
        }
        if let Some(t) = text(ev.title.as_deref(), 80) {
            s.title = Some(t);
        }
        if let Some(t) = text(ev.task.as_deref(), MAX_TEXT) {
            s.task = Some(t);
            s.summary = None;
        }
        s.updated_at = now;

        let Target::To(target) = target else { return Ok(None) };
        s.ended = false;
        if target == State::Working && s.state != State::Working && s.state != State::Waiting {
            s.work_started_at = Some(now);
        }
        s.state = target;
        s.message = text(ev.message.as_deref(), 300);
        update_steps(s, target, text(ev.step.as_deref(), 60));
        s.activity = if target == State::Working {
            text(ev.activity.as_deref(), 80).or_else(|| if from == Some(State::Working) { s.activity.clone() } else { None })
        } else {
            None
        };
        if target == State::Done {
            s.summary = text(ev.summary.as_deref(), MAX_TEXT);
        }
        let notify = should_notify(ev, s, from, target, now);
        Ok(Some(Transition { session: s.clone(), to: target, notify }))
    }

    /// The `task:<key>` row a hook event of Agent Console belongs to, while the agent reports that task.
    /// Only hook events (no `state`) carrying a task label fold; the agent's own events never do.
    fn agent_task_for(&self, ev: &Event) -> Option<String> {
        if ev.state.is_some() || ev.source.as_deref() != Some(AGENT_CONSOLE) {
            return None;
        }
        let label = ev.label.as_deref().filter(|l| !l.is_empty())?;
        let id = format!("{TASK_PREFIX}{label}");
        (id != ev.session_id && self.sessions.get(&id).is_some_and(|s| !s.ended)).then_some(id)
    }

    /// A hook of a run inside a task only updates what the task row is doing, and only while the task runs:
    /// waiting / done / error are the agent's call, so a run's Stop and SessionEnd change nothing. A failed run
    /// (quota, rate limit, API error) does show on the row, unless the task is waiting on you.
    fn fold_into_task(&mut self, task_id: &str, ev: &Event, now: u64) -> Option<Transition> {
        if ev.event == "StopFailure" && self.sessions.get(task_id).is_some_and(|s| s.state == State::Working) {
            let message = ev.message.clone().unwrap_or_else(|| t("Lượt Claude bị lỗi", "The Claude run failed").into());
            return self.fail(task_id, &format!("{} {message}", t("Claude lỗi:", "Claude error:")), now);
        }
        let s = self.sessions.get_mut(task_id)?;
        if s.state != State::Working {
            return None;
        }
        // Not the run's pid: the run ends while the task keeps going.
        if let Some(a) = text(ev.activity.as_deref(), 80) {
            s.activity = Some(a);
        }
        s.updated_at = now;
        None
    }

    /// The agent starts reporting `task:<key>`: drop the separate rows of runs of that task (folded from now on).
    fn drop_folded_runs(&mut self, ev: &Event) {
        let Some(label) = ev.session_id.strip_prefix(TASK_PREFIX).filter(|l| !l.is_empty()) else { return };
        if ev.source.as_deref() != Some(AGENT_CONSOLE) {
            return;
        }
        let task_id = ev.session_id.clone();
        self.sessions.retain(|id, s| *id == task_id || s.source != AGENT_CONSOLE || s.label != label);
    }

    /// Marks a running session as failed (e.g. its Claude process disappeared).
    pub fn fail(&mut self, id: &str, message: &str, now: u64) -> Option<Transition> {
        let s = self.sessions.get_mut(id)?;
        if s.state != State::Working && s.state != State::Waiting {
            return None;
        }
        s.state = State::Error;
        s.message = Some(message.to_string());
        s.activity = None;
        s.ended = true; // nothing will report on it any more
        s.updated_at = now;
        update_steps(s, State::Error, None);
        Some(Transition { session: s.clone(), to: State::Error, notify: true })
    }

    /// Puts a done/waiting/error session's alert away (the ✕ on its row). Returns true if anything changed.
    pub fn acknowledge(&mut self, id: &str) -> bool {
        let Some(s) = self.sessions.get_mut(id) else { return false };
        if !s.state.needs_attention() {
            return false;
        }
        if s.ended {
            self.sessions.remove(id);
            return true;
        }
        s.state = State::Idle;
        s.message = None;
        true
    }

    /// Time-based housekeeping. Returns true if anything changed.
    pub fn tick(&mut self, now: u64) -> bool {
        let mut changed = false;
        self.sessions.retain(|_, s| {
            let age = now.saturating_sub(s.updated_at);
            let limit = if s.pid.is_some() && s.state != State::Error { LIVE_STALE_MS } else { STALE_MS };
            if age > limit || (s.ended && age > DONE_DECAY_MS && s.state != State::Error) {
                changed = true;
                return false;
            }
            if s.state == State::Done && age > DONE_DECAY_MS {
                s.state = State::Idle;
                s.message = None;
                changed = true;
            } else if s.state == State::Working && age > WORKING_STALE_MS {
                // An interrupted turn (Esc) never sends Stop; don't spin forever.
                s.state = State::Idle;
                s.activity = None;
                changed = true;
            }
            true
        });
        changed
    }

    /// Takes away quiet sessions whose Claude has exited, like a terminal closed without a word. A
    /// session that was busy gets `fail` instead, so the loss shows. Returns true if any went.
    pub fn forget_closed(&mut self, alive: impl Fn(u32) -> bool) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|_, s| !matches!(s.state, State::Idle | State::Done) || s.pid.is_none_or(&alive));
        self.sessions.len() != before
    }

    fn to_json(&self) -> String {
        let all: Vec<Value> = self.sessions.values().map(|s| json!({
            "id": s.id, "label": s.label, "source": s.source, "state": s.state.name(), "updatedAt": s.updated_at,
            "cwd": s.cwd, "pid": s.pid, "url": s.url, "title": s.title, "task": s.task, "summary": s.summary,
            "message": s.message, "activity": s.activity, "step": s.step, "ended": s.ended, "workStartedAt": s.work_started_at,
        })).collect();
        Value::Array(all).to_string()
    }

    /// Sessions from a saved list that are still worth showing. Nothing is announced for them: this
    /// is only the app finding its place again after a restart or an update.
    fn load_json(&mut self, text: &str, now: u64, alive: impl Fn(u32) -> bool) {
        let Ok(Value::Array(all)) = serde_json::from_str::<Value>(text) else { return };
        for v in &all {
            let string = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
            let (Some(id), Some(state)) = (string("id"), string("state").as_deref().and_then(State::parse)) else { continue };
            let pid = v.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok());
            let updated_at = v.get("updatedAt").and_then(Value::as_u64).unwrap_or(0);
            let ended = v.get("ended").and_then(Value::as_bool).unwrap_or(false);
            let gone = pid.is_some_and(|p| !alive(p)) || (pid.is_none() && now.saturating_sub(updated_at) > STALE_MS);
            if gone || ended {
                continue;
            }
            let session = Session {
                label: string("label").unwrap_or_else(|| id.clone()),
                source: string("source").unwrap_or_else(|| "cli".into()),
                state,
                updated_at,
                cwd: string("cwd"),
                pid,
                url: string("url"),
                title: string("title"),
                task: string("task"),
                summary: string("summary"),
                message: string("message"),
                activity: string("activity"),
                step: string("step"),
                steps: Vec::new(),
                ended,
                work_started_at: v.get("workStartedAt").and_then(Value::as_u64),
                id: id.clone(),
            };
            self.sessions.insert(id, session);
        }
    }

    /// Keeps the list on disk, so a restart doesn't empty it. Written only when it changed.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn persist(&self) {
        static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        let text = self.to_json();
        let mut last = LAST.lock().unwrap();
        if *last == text {
            return;
        }
        let dir = crate::config::dir();
        let tmp = dir.join("sessions.json.tmp");
        if std::fs::write(&tmp, &text).is_ok() && std::fs::rename(&tmp, dir.join(SESSIONS_FILE)).is_ok() {
            *last = text;
        }
    }

    /// Picks up what `persist` left.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn restore(&mut self, now: u64, alive: impl Fn(u32) -> bool) {
        if let Ok(text) = std::fs::read_to_string(crate::config::dir().join(SESSIONS_FILE)) {
            self.load_json(&text, now, alive);
        }
    }

    pub fn list(&self) -> Vec<Session> {
        let mut v: Vec<Session> = self.sessions.values().cloned().collect();
        v.sort_by(|a, b| b.state.priority().cmp(&a.state.priority()).then(b.updated_at.cmp(&a.updated_at)));
        v
    }

    pub fn get(&self, id: &str) -> Option<&Session> {
        self.sessions.get(id)
    }

    /// Sessions a live process should still be behind: (id, pid).
    pub fn running_pids(&self) -> Vec<(String, u32)> {
        self.sessions
            .values()
            .filter(|s| matches!(s.state, State::Working | State::Waiting))
            .filter_map(|s| s.pid.map(|p| (s.id.clone(), p)))
            .collect()
    }
}

fn should_notify(ev: &Event, s: &Session, from: Option<State>, to: State, now: u64) -> bool {
    if ev.silent {
        return false;
    }
    if from == Some(to) && !(ev.step.is_some() && ev.state.is_some()) {
        return false;
    }
    // Agent Console fires many short headless runs: only its explicit signals deserve attention.
    if to != State::Error && s.source == AGENT_CONSOLE && ev.state.is_none() {
        return false;
    }
    match to {
        State::Error => true,
        State::Done | State::Waiting => {
            let short_turn = s.work_started_at.is_some_and(|w| now.saturating_sub(w) < MIN_WORK_MS_FOR_NOTIFY);
            !(to == State::Done && ev.state.is_none() && short_turn)
        }
        _ => false,
    }
}

pub fn overall(sessions: &[Session]) -> State {
    sessions.first().map_or(State::Idle, |s| s.state)
}

pub fn status_of(s: &Session) -> String {
    let step = s.step.as_deref();
    match s.state {
        State::Working => match (step, s.activity.as_deref()) {
            (Some(st), _) => format!("{st}…"),
            (None, Some(a)) => format!("{a}…"),
            _ => t("đang chạy…", "working…").into(),
        },
        State::Waiting => step.map_or(t("cần bạn", "needs you").into(), |st| crate::tf!("{st} · cần bạn", "{st} · needs you")),
        State::Done => step.map_or(t("xong ✓", "done ✓").into(), |st| crate::tf!("{st} xong ✓", "{st} done ✓")),
        State::Error => step.map_or(t("lỗi ✗", "failed ✗").into(), |st| crate::tf!("{st} lỗi ✗", "{st} failed ✗")),
        State::Idle => t("rảnh", "idle").into(),
    }
}

/// Label plus the session name, so sessions of the same project can be told apart.
pub fn name_of(s: &Session) -> String {
    const TITLE_IN_LINE: usize = 24;
    match &s.title {
        Some(t) if *t != s.label => {
            if t.chars().count() > TITLE_IN_LINE {
                let cut: String = t.chars().take(TITLE_IN_LINE - 1).collect();
                format!("{} · {}…", s.label, cut.trim_end())
            } else {
                format!("{} · {t}", s.label)
            }
        }
        _ => s.label.clone(),
    }
}

pub fn detail_of(s: &Session) -> Option<String> {
    match s.state {
        State::Waiting => Some(s.message.clone().unwrap_or_else(|| t("Claude đang chờ bạn phản hồi", "Claude is waiting for your reply").into())),
        State::Error => Some(s.message.clone().unwrap_or_else(|| t("Phiên gặp lỗi hoặc bị dừng", "The session failed or was stopped").into())),
        State::Done => Some(s.summary.clone().or_else(|| s.message.clone()).unwrap_or_else(|| t("Claude đã hoàn thành lượt làm việc", "Claude finished its turn").into())),
        State::Working => {
            if s.step.is_some() && s.activity.is_some() {
                s.activity.clone()
            } else {
                s.task.clone().or_else(|| s.message.clone())
            }
        }
        State::Idle => None,
    }
}

/// Finished steps before the current one: "✓ implement · ✗ test".
pub fn history_of(s: &Session) -> Option<String> {
    let n = s.steps.len();
    let past: Vec<String> = s
        .steps
        .iter()
        .enumerate()
        .filter(|(i, x)| !(*i + 1 == n && (x.status == StepStatus::Running || matches!(s.state, State::Done | State::Error))))
        .map(|(_, x)| {
            let mark = match x.status {
                StepStatus::Fail => "✗",
                StepStatus::Done => "✓",
                StepStatus::Running => "…",
            };
            format!("{mark} {}", x.name)
        })
        .collect();
    (!past.is_empty()).then(|| past.join(" · "))
}

pub fn sessions_json(sessions: &[Session]) -> Value {
    Value::Array(
        sessions
            .iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "label": s.label,
                    "title": s.title,
                    "source": s.source,
                    "state": s.state.name(),
                    "status": status_of(s),
                    "detail": detail_of(s),
                    "history": history_of(s),
                    "cwd": s.cwd,
                    "pid": s.pid,
                    "updatedAt": s.updated_at,
                })
            })
            .collect(),
    )
}

pub fn toast_text(s: &Session, to: State) -> (String, String) {
    let title = match to {
        State::Waiting => t("Claude cần bạn", "Claude needs you"),
        State::Done => t("Claude đã xong", "Claude is done"),
        State::Error => t("Claude gặp lỗi", "Claude hit an error"),
        _ => "Claude Buddy",
    };
    let name = name_of(s);
    let body = match detail_of(s) {
        Some(d) if !d.is_empty() => format!("{name}\n{d}"),
        _ => name,
    };
    (title.to_string(), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: &str, event: &str) -> Event {
        Event { session_id: id.into(), event: event.into(), ..Default::default() }
    }

    fn agent_hook(id: &str, event: &str, label: &str) -> Event {
        Event { source: Some("agent-console".into()), label: Some(label.into()), ..ev(id, event) }
    }

    fn agent_task(key: &str, state: &str) -> Event {
        Event { session_id: format!("task:{key}"), state: Some(state.into()), source: Some("agent-console".into()), label: Some(key.into()), ..Default::default() }
    }

    fn ids(st: &Store) -> Vec<String> {
        st.list().into_iter().map(|s| s.id).collect()
    }

    #[test]
    fn agent_console_runs_fold_into_their_task_row() {
        let mut st = Store::default();
        // A run that started before the agent reported the task is replaced by the task row.
        st.apply(&agent_hook("run1", "UserPromptSubmit", "MDP-1"), 0).unwrap();
        st.apply(&agent_task("MDP-1", "working"), 1).unwrap();
        assert_eq!(ids(&st), ["task:MDP-1"]);

        // Later runs only feed the activity; their Stop / SessionEnd do not end the task row.
        let mut tool = agent_hook("run2", "PreToolUse", "MDP-1");
        tool.activity = Some("sửa wip.const.ts".into());
        assert!(st.apply(&tool, 2).unwrap().is_none());
        st.apply(&agent_hook("run2", "Stop", "MDP-1"), 3).unwrap();
        st.apply(&agent_hook("run2", "SessionEnd", "MDP-1"), 4).unwrap();
        let row = st.get("task:MDP-1").unwrap();
        assert_eq!((row.state, row.activity.as_deref(), st.list().len()), (State::Working, Some("sửa wip.const.ts"), 1));

        // While the task waits on you, a run (QC, chat) does not flip it back to working.
        st.apply(&agent_task("MDP-1", "waiting"), 5).unwrap();
        st.apply(&agent_hook("run3", "PreToolUse", "MDP-1"), 6).unwrap();
        assert_eq!((ids(&st), st.get("task:MDP-1").unwrap().state), (vec!["task:MDP-1".to_string()], State::Waiting));

        // Other tasks and plain CLI sessions are untouched.
        st.apply(&agent_hook("run4", "PreToolUse", "MDP-2"), 7).unwrap();
        st.apply(&ev("cli", "PreToolUse"), 8).unwrap();
        assert_eq!(st.list().len(), 3);

        // Once the agent ends the task row, runs show up on their own again.
        st.apply(&agent_task("MDP-1", "idle"), 9).unwrap();
        st.apply(&Event { source: Some("agent-console".into()), ..ev("task:MDP-1", "SessionEnd") }, 10).unwrap();
        st.apply(&agent_hook("run5", "PreToolUse", "MDP-1"), 11).unwrap();
        assert!(st.get("run5").is_some());
    }

    #[test]
    fn a_failed_run_inside_a_task_shows_on_the_task_row() {
        let mut st = Store::default();
        st.apply(&agent_task("MDP-1", "working"), 0).unwrap();
        let mut fail = agent_hook("run1", "StopFailure", "MDP-1");
        fail.message = Some("Hết quota".into());
        let t = st.apply(&fail, 1).unwrap().unwrap();
        assert_eq!((t.to, t.notify, t.session.id.as_str()), (State::Error, true, "task:MDP-1"));
        assert!(t.session.message.as_deref().unwrap().ends_with("Hết quota"));

        // A side run failing while the task waits on you does not hide the wait.
        st.apply(&agent_task("MDP-2", "waiting"), 2).unwrap();
        assert!(st.apply(&agent_hook("run2", "StopFailure", "MDP-2"), 3).unwrap().is_none());
        assert_eq!(st.get("task:MDP-2").unwrap().state, State::Waiting);
    }

    #[test]
    fn silent_events_change_state_without_notifying() {
        let mut st = Store::default();
        let t = st.apply(&Event { silent: true, ..agent_task("MDP-1", "waiting") }, 0).unwrap().unwrap();
        assert_eq!((t.to, t.notify), (State::Waiting, false));
        assert!(st.apply(&agent_task("MDP-2", "waiting"), 1).unwrap().unwrap().notify);
    }

    #[test]
    fn agent_console_hooks_alone_never_toast_done_or_waiting() {
        let mut st = Store::default();
        st.apply(&agent_hook("run", "UserPromptSubmit", "MDP-9"), 0).unwrap();
        let done = st.apply(&agent_hook("run", "Stop", "MDP-9"), 60_000).unwrap().unwrap();
        assert!(!done.notify);
    }

    #[test]
    fn maps_hook_events_to_states() {
        let mut st = Store::default();
        st.apply(&ev("a", "SessionStart"), 0).unwrap();
        assert_eq!(st.get("a").unwrap().state, State::Idle);
        st.apply(&ev("a", "PreToolUse"), 1).unwrap();
        assert_eq!(st.get("a").unwrap().state, State::Working);
        st.apply(&ev("a", "Stop"), 2).unwrap();
        assert_eq!(st.get("a").unwrap().state, State::Done);
        st.apply(&ev("a", "StopFailure"), 3).unwrap();
        assert_eq!(st.get("a").unwrap().state, State::Error);
    }

    #[test]
    fn rejects_bad_events() {
        let mut st = Store::default();
        assert!(st.apply(&ev("", "Stop"), 0).is_err());
        assert!(st.apply(&ev("a", "Nope"), 0).is_err());
        let mut bad = ev("a", "Stop");
        bad.state = Some("sleeping".into());
        assert!(st.apply(&bad, 0).is_err());
    }

    #[test]
    fn only_blocking_notifications_mean_waiting() {
        let mut st = Store::default();
        st.apply(&ev("a", "PreToolUse"), 0).unwrap();
        let mut idle_prompt = ev("a", "Notification");
        idle_prompt.notification_type = Some("idle_prompt".into());
        assert!(st.apply(&idle_prompt, 1).unwrap().is_none());
        assert_eq!(st.get("a").unwrap().state, State::Working);
        let mut perm = ev("a", "Notification");
        perm.notification_type = Some("permission_prompt".into());
        assert_eq!(st.apply(&perm, 2).unwrap().unwrap().to, State::Waiting);
    }

    #[test]
    fn session_end_while_working_is_an_error() {
        let mut st = Store::default();
        st.apply(&ev("a", "PreToolUse"), 0).unwrap();
        let t = st.apply(&ev("a", "SessionEnd"), 1).unwrap().unwrap();
        assert_eq!(t.to, State::Error);
        assert!(t.notify);
        assert!(st.get("a").unwrap().ended);
    }

    #[test]
    fn session_end_keeps_done_until_acknowledged_and_drops_idle() {
        let mut st = Store::default();
        st.apply(&ev("a", "Stop"), 0).unwrap();
        st.apply(&ev("a", "SessionEnd"), 1).unwrap();
        assert!(st.get("a").is_some());
        assert!(st.acknowledge("a"));
        assert!(st.get("a").is_none());

        st.apply(&ev("b", "SessionStart"), 0).unwrap();
        st.apply(&ev("b", "SessionEnd"), 1).unwrap();
        assert!(st.get("b").is_none());
    }

    #[test]
    fn waiting_or_failed_sessions_can_be_dismissed_but_not_a_waiting_agent_task() {
        let mut st = Store::default();
        st.apply(&ev("w", "Notification"), 0).unwrap();
        st.apply(&ev("d", "Stop"), 0).unwrap();
        st.apply(&agent_task("MDP-1", "waiting"), 0).unwrap();
        assert!(dismissable(st.get("w").unwrap()));
        assert!(!dismissable(st.get("d").unwrap()), "done fades by itself");
        assert!(!dismissable(st.get("task:MDP-1").unwrap()), "the agent decides when its task stops waiting");

        // A run of an agent task that failed outside any task row, and a failed task row: both can go.
        st.apply(&agent_hook("run", "UserPromptSubmit", "MDP-2"), 0).unwrap();
        st.apply(&agent_hook("run", "SessionEnd", "MDP-2"), 1).unwrap();
        assert_eq!(st.get("run").unwrap().state, State::Error);
        assert!(dismissable(st.get("run").unwrap()));
        assert!(st.acknowledge("run"));
        assert!(st.get("run").is_none());
        st.apply(&agent_task("MDP-3", "error"), 0).unwrap();
        assert!(dismissable(st.get("task:MDP-3").unwrap()));
    }

    #[test]
    fn short_turns_finish_silently() {
        let mut st = Store::default();
        st.apply(&ev("a", "UserPromptSubmit"), 0).unwrap();
        assert!(!st.apply(&ev("a", "Stop"), 2_000).unwrap().unwrap().notify);
        st.apply(&ev("a", "UserPromptSubmit"), 10_000).unwrap();
        assert!(st.apply(&ev("a", "Stop"), 30_000).unwrap().unwrap().notify);
    }

    #[test]
    fn tick_decays_and_expires() {
        let mut st = Store::default();
        st.apply(&ev("done", "Stop"), 0).unwrap();
        st.apply(&ev("work", "PreToolUse"), 0).unwrap();
        assert!(!st.tick(1_000));
        assert!(st.tick(DONE_DECAY_MS + 1));
        assert_eq!(st.get("done").unwrap().state, State::Idle);
        assert_eq!(st.get("work").unwrap().state, State::Working);
        assert!(st.tick(WORKING_STALE_MS + 1));
        assert_eq!(st.get("work").unwrap().state, State::Idle);
        assert!(st.tick(STALE_MS + 1));
        assert!(st.list().is_empty());
    }

    fn with_pid(id: &str, event: &str, pid: u32) -> Event {
        Event { pid: Some(pid), ..ev(id, event) }
    }

    #[test]
    fn a_quiet_session_stays_while_its_claude_runs() {
        let mut st = Store::default();
        st.apply(&with_pid("live", "SessionStart", 7), 0).unwrap();
        st.apply(&ev("unknown", "SessionStart"), 0).unwrap();
        st.tick(STALE_MS + 1);
        assert!(st.get("live").is_some());
        assert!(st.get("unknown").is_none());
        st.tick(LIVE_STALE_MS + 1);
        assert!(st.get("live").is_none());
    }

    #[test]
    fn a_closed_terminal_takes_its_quiet_session_along() {
        let mut st = Store::default();
        st.apply(&with_pid("closed", "SessionStart", 7), 0).unwrap();
        st.apply(&with_pid("open", "SessionStart", 8), 0).unwrap();
        st.apply(&with_pid("busy", "PreToolUse", 9), 0).unwrap();
        st.apply(&ev("no-pid", "SessionStart"), 0).unwrap();
        assert!(st.forget_closed(|p| p == 8));
        assert!(st.get("closed").is_none());
        assert!(st.get("open").is_some());
        assert!(st.get("busy").is_some(), "a busy one is reported as failed instead");
        assert!(st.get("no-pid").is_some());
        assert!(!st.forget_closed(|p| p == 8));
    }

    #[test]
    fn the_list_survives_a_restart() {
        let mut st = Store::default();
        let start = Event { cwd: Some("C:/shop".into()), ..with_pid("alive", "PreToolUse", 7) };
        st.apply(&start, 100).unwrap();
        st.apply(&with_pid("exited", "SessionStart", 8), 100).unwrap();
        st.apply(&ev("recent", "SessionStart"), 100).unwrap();
        st.apply(&ev("old", "SessionStart"), 0).unwrap();
        st.apply(&ev("ended", "Stop"), 100).unwrap();
        st.apply(&ev("ended", "SessionEnd"), 100).unwrap();
        let text = st.to_json();
        let mut back = Store::default();
        back.load_json(&text, STALE_MS + 50, |p| p == 7);
        let alive = back.get("alive").unwrap();
        assert_eq!((alive.state, alive.pid, alive.cwd.as_deref(), alive.updated_at), (State::Working, Some(7), Some("C:/shop"), 100));
        assert!(back.get("recent").is_some());
        for gone in ["exited", "old", "ended"] {
            assert!(back.get(gone).is_none(), "{gone}");
        }
    }

    #[test]
    fn a_damaged_list_is_ignored() {
        let mut st = Store::default();
        st.load_json("not json", 0, |_| true);
        st.load_json(r#"[{"state":"idle"},{"id":"a","state":"nonsense"},5]"#, 0, |_| true);
        assert!(st.list().is_empty());
    }

    #[test]
    fn waiting_outranks_everything() {
        let mut st = Store::default();
        st.apply(&ev("w", "PreToolUse"), 5).unwrap();
        st.apply(&ev("d", "Stop"), 6).unwrap();
        let mut n = ev("n", "Notification");
        n.notification_type = Some("permission_prompt".into());
        st.apply(&n, 1).unwrap();
        let l = st.list();
        assert_eq!(l[0].id, "n");
        assert_eq!(overall(&l), State::Waiting);
        assert_eq!(l[1].id, "w");
    }

    #[test]
    fn steps_build_a_history() {
        let mut st = Store::default();
        let step = |name: &str, state: &str| {
            let mut e = ev("a", "x");
            e.step = Some(name.into());
            e.state = Some(state.into());
            e
        };
        st.apply(&step("implement", "working"), 0).unwrap();
        st.apply(&step("test", "working"), 1).unwrap();
        st.apply(&step("test", "error"), 2).unwrap();
        let s = st.get("a").unwrap();
        assert_eq!(status_of(s), "test lỗi ✗");
        assert_eq!(history_of(s).unwrap(), "✓ implement");
    }

    #[test]
    fn text_truncates_on_char_boundaries() {
        assert_eq!(text(Some("  a \n b "), 10).unwrap(), "a b");
        assert_eq!(text(Some("   "), 10), None);
        assert_eq!(text(Some("đang chạy rất lâu"), 5).unwrap(), "đang…");
    }

    #[test]
    fn labels_come_from_the_working_folder() {
        let mut st = Store::default();
        let mut e = ev("abcdefghijkl", "SessionStart");
        e.cwd = Some("C:\\Users\\me\\proj-x\\".into());
        st.apply(&e, 0).unwrap();
        assert_eq!(st.get("abcdefghijkl").unwrap().label, "proj-x");
        st.apply(&ev("zzzzzzzzzzzz", "SessionStart"), 0).unwrap();
        assert_eq!(st.get("zzzzzzzzzzzz").unwrap().label, "zzzzzzzz");
    }
}
