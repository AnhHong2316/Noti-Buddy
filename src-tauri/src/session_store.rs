//! Session state machine (port of sessionStore.ts). Pure logic: the clock is injected, nothing touches the UI.

use crate::util::now_ms;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Hash)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Working,
    Waiting,
    Done,
    Error,
}

pub const STATES: [State; 5] = [State::Idle, State::Working, State::Waiting, State::Done, State::Error];

impl State {
    /// Higher number wins when several sessions compete for the character.
    pub fn priority(self) -> u8 {
        match self {
            State::Idle => 0,
            State::Done => 1,
            State::Working => 2,
            State::Error => 3,
            State::Waiting => 4,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Working => "working",
            State::Waiting => "waiting",
            State::Done => "done",
            State::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<State> {
        STATES.iter().copied().find(|x| x.as_str() == s)
    }

    pub fn index(self) -> usize {
        STATES.iter().position(|x| *x == self).unwrap_or(0)
    }
}

/// Notification types that mean "Claude is blocked on you". Others (idle_prompt, auth_success…) are ignored.
const WAITING_NOTIFICATIONS: [&str; 2] = ["permission_prompt", "elicitation_dialog"];
/// Explicit steps kept per session (e.g. implement → test → fix).
const MAX_STEPS: usize = 6;
const MAX_TEXT: usize = 120;

#[derive(Debug, Clone, PartialEq)]
pub struct InvalidEvent(pub String);

impl fmt::Display for InvalidEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidEvent {}

#[derive(Debug, Clone, Default)]
pub struct BuddyEvent {
    pub session_id: String,
    pub event: Option<String>,
    pub state: Option<String>,
    pub notification_type: Option<String>,
    pub cwd: Option<String>,
    pub source: Option<String>,
    pub label: Option<String>,
    pub message: Option<String>,
    /// Claude process id (sent by the SessionStart hook); used to find the session's window.
    pub pid: Option<i64>,
    /// Optional http(s) link that opens the session (e.g. an Agent Console task page).
    pub url: Option<String>,
    /// Explicit step name from a tool such as Agent Console ("implement", "test"…).
    pub step: Option<String>,
    /// What Claude is doing right now, derived from hooks.
    pub activity: Option<String>,
    /// The request being worked on (first line of the prompt).
    pub task: Option<String>,
    /// Short outcome when a turn ends.
    pub summary: Option<String>,
    /// Session name (Claude Code: set with /rename or generated).
    pub title: Option<String>,
    /// Claude Code transcript file; the session name is read from it.
    pub transcript: Option<String>,
}

impl BuddyEvent {
    pub fn new(session_id: &str, event: &str) -> Self {
        BuddyEvent { session_id: session_id.into(), event: Some(event.into()), ..Default::default() }
    }

    /// Lenient like V1: fields of the wrong type are ignored; only a missing session_id is an error.
    pub fn from_value(v: &Value) -> Result<BuddyEvent, InvalidEvent> {
        let o = v.as_object().ok_or_else(|| InvalidEvent("session_id is required".into()))?;
        let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
        let session_id = s("session_id").filter(|x| !x.is_empty()).ok_or_else(|| InvalidEvent("session_id is required".into()))?;
        let pid = o.get("pid").and_then(|p| p.as_i64().or_else(|| p.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)));
        Ok(BuddyEvent {
            session_id,
            event: s("event"),
            state: s("state"),
            notification_type: s("notification_type"),
            cwd: s("cwd"),
            source: s("source"),
            label: s("label"),
            message: s("message"),
            pid,
            url: s("url"),
            step: s("step"),
            activity: s("activity"),
            task: s("task"),
            summary: s("summary"),
            title: s("title"),
            transcript: s("transcript"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepStatus {
    Running,
    Done,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    pub name: String,
    pub status: StepStatus,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub label: String,
    pub source: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub updated_at: i64,
    /// When the current working stretch began; used to skip toasts for trivially short runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_started_at: Option<i64>,
    /// SessionEnd arrived while the result still needed attention; drop it once seen or decayed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Current explicit step and the recent ones, oldest first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<Vec<Step>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Transition {
    pub session: Session,
    pub from: Option<State>,
    pub to: State,
    /// True when this transition deserves a toast + sound.
    pub notify: bool,
}

pub struct StoreOptions {
    pub now: Box<dyn Fn() -> i64 + Send>,
    pub done_decay_ms: i64,
    pub working_stale_ms: i64,
    pub stale_ms: i64,
    pub min_work_ms_for_notify: i64,
}

impl Default for StoreOptions {
    fn default() -> Self {
        StoreOptions {
            now: Box::new(now_ms),
            done_decay_ms: 5 * 60_000,
            working_stale_ms: 15 * 60_000,
            stale_ms: 30 * 60_000,
            min_work_ms_for_notify: 10_000,
        }
    }
}

enum Target {
    State(State),
    End,
    None,
}

/// Maps a hook event to the state it implies; `Target::None` = no state change.
fn state_for_event(ev: &BuddyEvent) -> Result<Target, InvalidEvent> {
    if let Some(s) = &ev.state {
        return State::parse(s).map(Target::State).ok_or_else(|| InvalidEvent(format!("unknown state: {s}")));
    }
    match ev.event.as_deref() {
        Some("SessionStart") => Ok(Target::State(State::Idle)),
        Some("UserPromptSubmit") | Some("PreToolUse") | Some("PostToolUse") => Ok(Target::State(State::Working)),
        Some("Notification") => Ok(match ev.notification_type.as_deref() {
            None => Target::State(State::Waiting),
            Some(t) if WAITING_NOTIFICATIONS.contains(&t) => Target::State(State::Waiting),
            Some(_) => Target::None,
        }),
        Some("Stop") => Ok(Target::State(State::Done)),
        Some("StopFailure") => Ok(Target::State(State::Error)),
        Some("SessionEnd") => Ok(Target::End),
        other => Err(InvalidEvent(format!("unknown event: {}", other.unwrap_or("undefined")))),
    }
}

fn label_for(ev: &BuddyEvent) -> String {
    if let Some(l) = ev.label.as_deref().filter(|l| !l.is_empty()) {
        return l.to_owned();
    }
    if let Some(cwd) = &ev.cwd {
        if let Some(last) = cwd.split(['\\', '/']).filter(|p| !p.is_empty()).last() {
            return last.to_owned();
        }
    }
    ev.session_id.chars().take(8).collect()
}

/// Collapses whitespace and caps the length ("…" marks a cut), like V1's `text()`.
fn text(v: &Option<String>, max: usize) -> Option<String> {
    let t = v.as_deref()?.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.is_empty() {
        return None;
    }
    if t.chars().count() > max {
        let cut: String = t.chars().take(max - 1).collect();
        return Some(format!("{cut}…"));
    }
    Some(t)
}

/// Keeps the step history in line with a state change: a new step closes the previous one.
fn update_steps(s: &mut Session, target: State, step: Option<String>) {
    let mut steps = s.steps.take().unwrap_or_default();
    let name = step.clone().or_else(|| s.step.clone());
    if target == State::Working {
        if let Some(step) = step {
            if let Some(last) = steps.last_mut() {
                if last.status == StepStatus::Running && last.name != step {
                    last.status = StepStatus::Done;
                }
            }
            let running_same = steps.last().map_or(false, |l| l.status == StepStatus::Running && l.name == step);
            if !running_same {
                steps.push(Step { name: step.clone(), status: StepStatus::Running });
            }
            s.step = Some(step);
        }
    } else if target == State::Done || target == State::Error {
        if let Some(name) = name {
            let status = if target == State::Done { StepStatus::Done } else { StepStatus::Fail };
            match steps.last_mut() {
                Some(last) if last.name == name => last.status = status,
                _ => steps.push(Step { name: name.clone(), status }),
            }
            s.step = Some(name);
        }
    }
    if steps.len() > MAX_STEPS {
        let extra = steps.len() - MAX_STEPS;
        steps.drain(0..extra);
    }
    s.steps = if steps.is_empty() { None } else { Some(steps) };
}

pub struct SessionStore {
    sessions: HashMap<String, Session>,
    opts: StoreOptions,
}

impl Default for SessionStore {
    fn default() -> Self {
        SessionStore::new(StoreOptions::default())
    }
}

impl SessionStore {
    pub fn new(opts: StoreOptions) -> Self {
        SessionStore { sessions: HashMap::new(), opts }
    }

    fn now(&self) -> i64 {
        (self.opts.now)()
    }

    pub fn apply(&mut self, ev: &BuddyEvent) -> Result<Option<Transition>, InvalidEvent> {
        if ev.session_id.is_empty() {
            return Err(InvalidEvent("session_id is required".into()));
        }
        let target = state_for_event(ev)?;
        let now = self.now();

        let target = match target {
            Target::End => {
                let Some(existing) = self.sessions.get_mut(&ev.session_id) else { return Ok(None) };
                // Ended while Claude was still at it (closed, Ctrl+C, killed): that is worth knowing.
                if existing.state == State::Working {
                    let id = existing.id.clone();
                    return Ok(self.fail(&id, "Phiên kết thúc khi Claude đang chạy"));
                }
                // Headless runs (`claude -p`) send Stop and SessionEnd back to back; keep the
                // result visible until it decays or the user acknowledges it.
                if matches!(existing.state, State::Done | State::Waiting | State::Error) {
                    existing.ended = Some(true);
                } else {
                    self.sessions.remove(&ev.session_id);
                }
                return Ok(None);
            }
            Target::State(s) => Some(s),
            Target::None => None,
        };

        let existed = self.sessions.contains_key(&ev.session_id);
        let session = self.sessions.entry(ev.session_id.clone()).or_insert_with(|| Session {
            id: ev.session_id.clone(),
            label: label_for(ev),
            source: ev.source.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "cli".into()),
            state: State::Idle,
            message: None,
            updated_at: now,
            work_started_at: None,
            ended: None,
            cwd: None,
            pid: None,
            url: None,
            step: None,
            steps: None,
            activity: None,
            task: None,
            summary: None,
            title: None,
        });
        if let Some(l) = ev.label.as_deref().filter(|l| !l.is_empty()) {
            session.label = l.to_owned();
        }
        if let Some(s) = ev.source.as_deref().filter(|s| !s.is_empty()) {
            session.source = s.to_owned();
        }
        if let Some(c) = ev.cwd.as_deref().filter(|c| !c.is_empty()) {
            session.cwd = Some(c.to_owned());
        }
        if let Some(p) = ev.pid.filter(|p| *p > 0) {
            session.pid = Some(p);
        }
        if let Some(u) = &ev.url {
            let l = u.to_ascii_lowercase();
            if u.chars().count() <= 2000 && (l.starts_with("http://") || l.starts_with("https://")) {
                session.url = Some(u.clone());
            }
        }
        if let Some(t) = text(&ev.title, 80) {
            session.title = Some(t);
        }
        if let Some(t) = text(&ev.task, MAX_TEXT) {
            session.task = Some(t);
            session.summary = None;
        }
        session.updated_at = now;

        let Some(target) = target else { return Ok(None) };
        session.ended = None;

        let from = if existed { Some(session.state) } else { None };
        if target == State::Working && session.state != State::Working && session.state != State::Waiting {
            session.work_started_at = Some(now);
        }
        session.state = target;
        session.message = text(&ev.message, 300);
        update_steps(session, target, text(&ev.step, 60));
        session.activity = if target == State::Working {
            text(&ev.activity, 80).or_else(|| if from == Some(State::Working) { session.activity.clone() } else { None })
        } else {
            None
        };
        if target == State::Done {
            session.summary = text(&ev.summary, MAX_TEXT);
        }

        let snapshot = session.clone();
        let notify = self.should_notify(ev, &snapshot, from, target, now);
        Ok(Some(Transition { session: snapshot, from, to: target, notify }))
    }

    /// Marks a running session as failed (e.g. its Claude process disappeared). Returns the transition, if any.
    pub fn fail(&mut self, id: &str, message: &str) -> Option<Transition> {
        let now = self.now();
        let s = self.sessions.get_mut(id)?;
        if s.state != State::Working && s.state != State::Waiting {
            return None;
        }
        let from = s.state;
        s.state = State::Error;
        s.message = Some(message.to_owned());
        s.activity = None;
        s.ended = Some(true); // nothing will report on it any more
        s.updated_at = now;
        update_steps(s, State::Error, None);
        Some(Transition { session: s.clone(), from: Some(from), to: State::Error, notify: true })
    }

    fn should_notify(&self, ev: &BuddyEvent, s: &Session, from: Option<State>, to: State, now: i64) -> bool {
        if from == Some(to) && !(ev.step.as_deref().map_or(false, |x| !x.is_empty()) && ev.state.is_some()) {
            return false;
        }
        if to == State::Error {
            return true; // always worth knowing, Agent Console included
        }
        if to != State::Done && to != State::Waiting {
            return false;
        }
        // Agent Console fires many short headless runs: only its explicit signals deserve attention.
        if s.source == "agent-console" && ev.state.is_none() {
            return false;
        }
        if to == State::Done && ev.state.is_none() {
            if let Some(started) = s.work_started_at {
                if now - started < self.opts.min_work_ms_for_notify {
                    return false;
                }
            }
        }
        true
    }

    /// Marks a done/waiting/error session as seen. Returns true if anything changed.
    pub fn acknowledge(&mut self, id: &str) -> bool {
        let Some(s) = self.sessions.get_mut(id) else { return false };
        if !matches!(s.state, State::Done | State::Waiting | State::Error) {
            return false;
        }
        if s.ended == Some(true) {
            self.sessions.remove(id);
            return true;
        }
        s.state = State::Idle;
        s.message = None;
        true
    }

    /// Time-based housekeeping. Returns true if anything changed.
    pub fn tick(&mut self) -> bool {
        let now = self.now();
        let (done_decay, working_stale, stale) = (self.opts.done_decay_ms, self.opts.working_stale_ms, self.opts.stale_ms);
        let mut changed = false;
        self.sessions.retain(|_, s| {
            let age = now - s.updated_at;
            let ended = s.ended == Some(true);
            if age > stale || (ended && age > done_decay && s.state != State::Error) {
                changed = true;
                return false;
            }
            if s.state == State::Done && age > done_decay {
                s.state = State::Idle;
                s.message = None;
                changed = true;
            } else if s.state == State::Working && age > working_stale {
                // An interrupted turn (Esc) never sends Stop; don't spin forever.
                s.state = State::Idle;
                s.activity = None;
                changed = true;
            }
            true
        });
        changed
    }

    pub fn list(&self) -> Vec<Session> {
        let mut v: Vec<Session> = self.sessions.values().cloned().collect();
        v.sort_by(|a, b| b.state.priority().cmp(&a.state.priority()).then(b.updated_at.cmp(&a.updated_at)));
        v
    }

    pub fn overall(&self) -> (State, Option<Session>) {
        match self.list().into_iter().next() {
            Some(top) => (top.state, Some(top)),
            None => (State::Idle, None),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    /// A store whose clock the test moves by hand.
    pub fn store_with_clock() -> (SessionStore, Arc<AtomicI64>) {
        let t = Arc::new(AtomicI64::new(1_000_000));
        let c = t.clone();
        let store = SessionStore::new(StoreOptions { now: Box::new(move || c.load(Ordering::SeqCst)), ..Default::default() });
        (store, t)
    }

    fn ev(id: &str, name: &str) -> BuddyEvent {
        BuddyEvent::new(id, name)
    }

    #[test]
    fn hook_events_drive_the_state() {
        let (mut s, _) = store_with_clock();
        assert_eq!(s.apply(&ev("a", "UserPromptSubmit")).unwrap().unwrap().to, State::Working);
        assert_eq!(s.overall().0, State::Working);
        let t = s.apply(&ev("a", "Stop")).unwrap().unwrap();
        assert_eq!((t.from, t.to), (Some(State::Working), State::Done));
        assert_eq!(s.overall().0, State::Done);
    }

    #[test]
    fn waiting_beats_everything_and_other_notifications_are_ignored() {
        let (mut s, _) = store_with_clock();
        s.apply(&ev("a", "UserPromptSubmit")).unwrap();
        s.apply(&ev("b", "UserPromptSubmit")).unwrap();
        let mut n = ev("b", "Notification");
        n.notification_type = Some("permission_prompt".into());
        s.apply(&n).unwrap();
        assert_eq!(s.overall().0, State::Waiting);
        let mut idle = ev("a", "Notification");
        idle.notification_type = Some("idle_prompt".into());
        assert!(s.apply(&idle).unwrap().is_none());
    }

    #[test]
    fn rejects_unknown_events_and_states() {
        let (mut s, _) = store_with_clock();
        assert!(s.apply(&ev("a", "Nope")).is_err());
        let mut bad = BuddyEvent::new("a", "Stop");
        bad.state = Some("sleeping".into());
        assert!(s.apply(&bad).is_err());
        assert!(s.apply(&BuddyEvent::default()).is_err());
    }

    #[test]
    fn short_runs_do_not_notify_but_long_ones_do() {
        let (mut s, clock) = store_with_clock();
        s.apply(&ev("a", "UserPromptSubmit")).unwrap();
        clock.fetch_add(2_000, Ordering::SeqCst);
        assert!(!s.apply(&ev("a", "Stop")).unwrap().unwrap().notify);
        s.apply(&ev("a", "UserPromptSubmit")).unwrap();
        clock.fetch_add(60_000, Ordering::SeqCst);
        assert!(s.apply(&ev("a", "Stop")).unwrap().unwrap().notify);
    }

    #[test]
    fn session_end_while_working_is_an_error_and_after_done_waits_for_ack() {
        let (mut s, _) = store_with_clock();
        s.apply(&ev("a", "UserPromptSubmit")).unwrap();
        let t = s.apply(&ev("a", "SessionEnd")).unwrap().unwrap();
        assert_eq!(t.to, State::Error);

        s.apply(&ev("b", "UserPromptSubmit")).unwrap();
        s.apply(&ev("b", "Stop")).unwrap();
        assert!(s.apply(&ev("b", "SessionEnd")).unwrap().is_none());
        assert!(s.list().iter().any(|x| x.id == "b" && x.ended == Some(true)));
        assert!(s.acknowledge("b"));
        assert!(!s.list().iter().any(|x| x.id == "b"));
    }

    #[test]
    fn label_comes_from_label_cwd_or_id() {
        let (mut s, _) = store_with_clock();
        let mut e = ev("abcdefghij", "SessionStart");
        e.cwd = Some("C:\\SRC\\MDP-BE\\".into());
        s.apply(&e).unwrap();
        assert_eq!(s.list()[0].label, "MDP-BE");
        s.apply(&ev("zzzzzzzzzz", "SessionStart")).unwrap();
        assert!(s.list().iter().any(|x| x.label == "zzzzzzzz"));
    }

    #[test]
    fn explicit_steps_are_tracked_and_closed() {
        let (mut s, _) = store_with_clock();
        let mut e = BuddyEvent::new("t", "x");
        e.event = None;
        e.state = Some("working".into());
        e.step = Some("implement".into());
        s.apply(&e).unwrap();
        e.step = Some("test".into());
        s.apply(&e).unwrap();
        e.state = Some("done".into());
        s.apply(&e).unwrap();
        let steps = s.list()[0].steps.clone().unwrap();
        assert_eq!(steps.iter().map(|x| (x.name.as_str(), x.status)).collect::<Vec<_>>(), vec![("implement", StepStatus::Done), ("test", StepStatus::Done)]);
    }

    #[test]
    fn tick_decays_done_and_stale_working() {
        let (mut s, clock) = store_with_clock();
        s.apply(&ev("a", "UserPromptSubmit")).unwrap();
        s.apply(&ev("b", "UserPromptSubmit")).unwrap();
        s.apply(&ev("b", "Stop")).unwrap();
        clock.fetch_add(6 * 60_000, Ordering::SeqCst);
        assert!(s.tick());
        assert_eq!(s.list().iter().find(|x| x.id == "b").unwrap().state, State::Idle);
        clock.fetch_add(10 * 60_000, Ordering::SeqCst);
        s.tick();
        assert_eq!(s.list().iter().find(|x| x.id == "a").unwrap().state, State::Idle);
        clock.fetch_add(31 * 60_000, Ordering::SeqCst);
        s.tick();
        assert!(s.list().is_empty());
    }

    #[test]
    fn fail_only_affects_running_sessions() {
        let (mut s, _) = store_with_clock();
        s.apply(&ev("a", "SessionStart")).unwrap();
        assert!(s.fail("a", "x").is_none());
        s.apply(&ev("a", "UserPromptSubmit")).unwrap();
        let t = s.fail("a", "Phiên bị dừng").unwrap();
        assert_eq!((t.from, t.to, t.notify), (Some(State::Working), State::Error, true));
    }

    #[test]
    fn event_from_json_is_lenient_about_types() {
        let v: Value = serde_json::json!({"session_id": "s", "event": "Stop", "pid": 12.0, "task": 5});
        let e = BuddyEvent::from_value(&v).unwrap();
        assert_eq!(e.pid, Some(12));
        assert!(e.task.is_none());
        assert!(BuddyEvent::from_value(&serde_json::json!({"event": "Stop"})).is_err());
    }
}
