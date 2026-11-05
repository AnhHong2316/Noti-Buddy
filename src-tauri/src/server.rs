//! Local-only HTTP endpoint, byte-for-byte the protocol V1 hooks speak (port of server.ts):
//! - `POST /event`: a BuddyEvent JSON body (Agent Console and other local tools; SessionStart hook)
//! - `POST /hook`: raw Claude Code hook input (hook/buddy-hook.cmd); always answers 200 with an empty
//!   body, so nothing ever reaches Claude's context and Claude Code never reports a hook error
//! - `GET /health` for probes; `GET /sessions` returns the current session list
//!
//! Plain blocking `tiny_http` on std threads: no async runtime needed for a handful of local requests.

use crate::session_store::{BuddyEvent, InvalidEvent};
use crate::util::{base_name, clip};
use serde_json::Value;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response, Server};

const MAX_BODY: usize = 16 * 1024;
/// Raw hook input can carry big tool inputs (e.g. a Write of a large file); only a few fields are kept.
const MAX_HOOK_BODY: usize = 8 * 1024 * 1024;

fn s(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

/// First meaningful line of a text: markdown/quote/list markers stripped.
fn first_line(v: Option<&Value>) -> String {
    s(v)
        .lines()
        .map(|l| l.trim_start_matches(|c: char| matches!(c, '#' | '>' | '*' | '-' | '`') || c.is_whitespace()).trim().to_owned())
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

/// Human-readable "what Claude is doing" for a tool call, e.g. "chạy npm test", "sửa main.ts".
pub fn activity_for(tool: Option<&Value>, input: Option<&Value>) -> Option<String> {
    let t = s(tool);
    let empty = Value::Null;
    let i = input.filter(|v| v.is_object()).unwrap_or(&empty);
    match t {
        "Bash" | "PowerShell" => {
            let d = first_line(i.get("description"));
            Some(format!("chạy {}", if d.is_empty() { first_line(i.get("command")) } else { d }))
        }
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
            let p = i.get("file_path").filter(|v| !v.is_null() && v.as_str() != Some("")).or(i.get("notebook_path"));
            Some(format!("sửa {}", base_name(s(p))))
        }
        "Read" => Some(format!("đọc {}", base_name(s(i.get("file_path"))))),
        "Grep" | "Glob" => Some(format!("tìm {}", s(i.get("pattern")))),
        "WebFetch" | "WebSearch" => Some("tra cứu web".into()),
        "Task" | "Agent" => Some(format!("giao việc: {}", first_line(i.get("description")))),
        "TodoWrite" => {
            // The todo in progress is the best "which part is it on" signal Claude gives.
            let todos = i.get("todos").and_then(Value::as_array).cloned().unwrap_or_default();
            let doing = todos.iter().find(|x| s(x.get("status")) == "in_progress")?;
            let done = todos.iter().filter(|x| s(x.get("status")) == "completed").count();
            let what = first_line(doing.get("activeForm"));
            let what = if what.is_empty() { first_line(doing.get("content")) } else { what };
            Some(format!("{what} ({done}/{})", todos.len()))
        }
        "" => None,
        other => Some(other.strip_prefix("mcp__").unwrap_or(other).replace("__", ": ")),
    }
}

/// Vietnamese text for StopFailure error types.
fn stop_error(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "rate_limit" => "Hết hạn mức sử dụng (rate limit)",
        "overloaded" => "Máy chủ Claude đang quá tải",
        "authentication_failed" => "Lỗi đăng nhập / xác thực",
        "billing_error" => "Lỗi thanh toán",
        "server_error" => "Lỗi máy chủ Claude",
        _ => return None,
    })
}

/// Header set by hook/buddy-hook.cmd from an env var; an unset var arrives empty or as the raw %NAME% / $NAME text.
fn header_value(header: &dyn Fn(&str) -> Option<String>, name: &str, max: usize) -> Option<String> {
    let v = header(name)?;
    let v = v.trim();
    if v.is_empty() || v.starts_with(['%', '$']) {
        None
    } else {
        Some(clip(v, max))
    }
}

/// Messages Claude Code injects as a prompt (`<task-notification>…`) are not the user's request.
fn is_injected(prompt: &str) -> bool {
    let mut it = prompt.trim_start().chars();
    if it.next() != Some('<') || !it.next().map_or(false, |c| c.is_ascii_alphabetic()) {
        return false;
    }
    for c in it {
        if c == '>' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return false;
        }
    }
    false
}

/// Compact BuddyEvent from a Claude Code hook input.
pub fn hook_to_event(input: &Value, header: &dyn Fn(&str) -> Option<String>) -> Option<BuddyEvent> {
    let session_id = input.get("session_id").and_then(Value::as_str).filter(|x| !x.is_empty())?;
    let name = input.get("hook_event_name").and_then(Value::as_str)?;
    let mut ev = BuddyEvent::new(session_id, name);
    let str_field = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_owned);
    ev.cwd = str_field("cwd");
    ev.notification_type = str_field("notification_type");
    if name == "Notification" {
        if let Some(m) = input.get("message").filter(|m| !m.is_null() && m.as_str() != Some("")) {
            ev.message = Some(clip(&m.as_str().map_or_else(|| m.to_string(), str::to_owned), 300));
        }
    }
    ev.transcript = str_field("transcript_path");
    ev.title = str_field("session_title");
    match name {
        "UserPromptSubmit" => {
            if !is_injected(s(input.get("prompt"))) {
                let t = clip(&first_line(input.get("prompt")), 120);
                ev.task = if t.is_empty() { None } else { Some(t) };
            }
            ev.activity = Some("đang suy nghĩ".into());
        }
        "PreToolUse" => ev.activity = activity_for(input.get("tool_name"), input.get("tool_input")).map(|a| clip(&a, 80)),
        "Stop" => {
            let t = clip(&first_line(input.get("last_assistant_message")), 120);
            ev.summary = if t.is_empty() { None } else { Some(t) };
        }
        "StopFailure" => {
            let kind = s(input.get("error"));
            let head = stop_error(kind).map(str::to_owned).unwrap_or_else(|| if kind.is_empty() { "Lượt chạy bị lỗi".into() } else { format!("Lỗi: {kind}") });
            let details = s(input.get("error_details"));
            let joined = if details.is_empty() { head } else { format!("{head} · {details}") };
            ev.message = Some(clip(&joined, 300));
        }
        _ => {}
    }
    // A web portal running `claude` sets CLAUDE_BUDDY_URL: clicking the session then opens that page.
    ev.source = header_value(header, "x-buddy-source", 100);
    ev.label = header_value(header, "x-buddy-label", 100);
    ev.url = header_value(header, "x-buddy-url", 2000);
    Some(ev)
}

pub type OnEvent = Arc<dyn Fn(BuddyEvent) -> Result<(), InvalidEvent> + Send + Sync>;
pub type GetSessions = Arc<dyn Fn() -> Value + Send + Sync>;

/// What to answer: status and an optional JSON body (None = empty body).
#[derive(Debug, PartialEq)]
pub struct Reply {
    pub status: u16,
    pub body: Option<String>,
}

fn json_reply(status: u16, body: Value) -> Reply {
    Reply { status, body: Some(body.to_string()) }
}

/// Which body limit applies to a request, or None when the route does not read a body.
fn body_limit(method: &str, url: &str) -> Option<usize> {
    match (method, url) {
        ("POST", "/hook") => Some(MAX_HOOK_BODY),
        ("POST", "/event") => Some(MAX_BODY),
        _ => None,
    }
}

/// Pure routing: everything the server does, minus the sockets (so it is testable without a network).
/// `body` is None when it exceeded the limit.
pub fn route(method: &str, url: &str, body: Option<&[u8]>, header: &dyn Fn(&str) -> Option<String>, on_event: &OnEvent, sessions: &GetSessions) -> Reply {
    match (method, url) {
        ("GET", "/health") => return json_reply(200, serde_json::json!({ "ok": true })),
        ("GET", "/sessions") => return json_reply(200, sessions()),
        _ => {}
    }
    let Some(_) = body_limit(method, url) else { return json_reply(404, serde_json::json!({ "error": "not found" })) };
    let is_hook = url == "/hook";
    let Some(body) = body else {
        return if is_hook { Reply { status: 200, body: None } } else { json_reply(413, serde_json::json!({ "error": "body too large" })) };
    };
    if is_hook {
        // Tolerate a BOM or stray bytes some shells put before the JSON; malformed input is ignored silently.
        let text = String::from_utf8_lossy(body);
        let start = text.find('{').unwrap_or(0);
        if let Ok(v) = serde_json::from_str::<Value>(&text[start..]) {
            if let Some(ev) = hook_to_event(&v, header) {
                let _ = on_event(ev);
            }
        }
        return Reply { status: 200, body: None };
    }
    let parsed = serde_json::from_slice::<Value>(body).map_err(|e| e.to_string());
    match parsed.and_then(|v| BuddyEvent::from_value(&v).map_err(|e| e.0)).and_then(|ev| on_event(ev).map_err(|e| e.0)) {
        Ok(()) => json_reply(200, serde_json::json!({ "ok": true })),
        Err(msg) => json_reply(400, serde_json::json!({ "error": msg })),
    }
}

fn handle(mut req: Request, on_event: &OnEvent, sessions: &GetSessions) {
    let method = match req.method() {
        Method::Get => "GET",
        Method::Post => "POST",
        _ => "OTHER",
    };
    let url = req.url().to_owned();
    let headers: Vec<(String, String)> = req.headers().iter().map(|h| (h.field.as_str().as_str().to_lowercase(), h.value.as_str().to_owned())).collect();
    let header = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());

    let body = match body_limit(method, &url) {
        Some(limit) => {
            let mut buf = Vec::new();
            let read = req.as_reader().take(limit as u64 + 1).read_to_end(&mut buf);
            if read.is_err() || buf.len() > limit {
                None
            } else {
                Some(buf)
            }
        }
        None => Some(Vec::new()),
    };
    let reply = route(method, &url, body.as_deref(), &header, on_event, sessions);

    let result = match reply.body {
        Some(b) => {
            let ct = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).expect("static header");
            req.respond(Response::from_string(b).with_status_code(reply.status).with_header(ct))
        }
        None => req.respond(Response::empty(reply.status)),
    };
    if let Err(e) = result {
        crate::warn!("[server] cannot answer {method} {url}: {e}");
    }
}

pub struct RunningServer {
    pub addr: SocketAddr,
    server: Arc<Server>,
}

impl RunningServer {
    pub fn stop(&self) {
        self.server.unblock();
    }
}

/// Binds `addr` (e.g. "127.0.0.1:47321"; port 0 picks a free one) and serves on background threads.
pub fn start(addr: &str, on_event: OnEvent, sessions: GetSessions) -> std::io::Result<RunningServer> {
    let server = Arc::new(Server::http(addr).map_err(|e| std::io::Error::new(std::io::ErrorKind::AddrInUse, e.to_string()))?);
    let bound = server.server_addr().to_ip().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::Other, "not an ip socket"))?;
    let worker = server.clone();
    std::thread::Builder::new().name("event-server".into()).spawn(move || {
        for req in worker.incoming_requests() {
            let (on_event, sessions) = (on_event.clone(), sessions.clone());
            // A slow client must not hold up the next hook.
            std::thread::spawn(move || handle(req, &on_event, &sessions));
        }
        crate::info!("[server] stopped");
    })?;
    Ok(RunningServer { addr: bound, server })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn no_headers(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn activity_texts() {
        let a = |tool: &str, input: Value| activity_for(Some(&json!(tool)), Some(&input));
        assert_eq!(a("Bash", json!({"command": "npm test\nmore", "description": ""})).as_deref(), Some("chạy npm test"));
        assert_eq!(a("Bash", json!({"description": "Run tests"})).as_deref(), Some("chạy Run tests"));
        assert_eq!(a("Edit", json!({"file_path": "C:\\src\\main.ts"})).as_deref(), Some("sửa main.ts"));
        assert_eq!(a("Read", json!({"file_path": "/a/b.rs"})).as_deref(), Some("đọc b.rs"));
        assert_eq!(a("Grep", json!({"pattern": "foo"})).as_deref(), Some("tìm foo"));
        assert_eq!(a("WebSearch", json!({})).as_deref(), Some("tra cứu web"));
        assert_eq!(a("Agent", json!({"description": "# Explore"})).as_deref(), Some("giao việc: Explore"));
        assert_eq!(a("mcp__azure-devops__wit_work_item", json!({})).as_deref(), Some("azure-devops: wit_work_item"));
        let todos = json!({"todos": [{"status": "completed"}, {"status": "in_progress", "activeForm": "Viết test"}, {"status": "pending"}]});
        assert_eq!(a("TodoWrite", todos).as_deref(), Some("Viết test (1/3)"));
        assert_eq!(a("TodoWrite", json!({"todos": []})), None);
        assert_eq!(activity_for(None, None), None);
    }

    #[test]
    fn hook_input_becomes_a_compact_event() {
        let h = |n: &str| match n {
            "x-buddy-source" => Some("agent-console".to_owned()),
            "x-buddy-label" => Some("%CLAUDE_BUDDY_LABEL%".to_owned()), // unset env var in the .cmd
            "x-buddy-url" => Some(" https://portal/x ".to_owned()),
            _ => None,
        };
        let ev = hook_to_event(&json!({"session_id": "s1", "hook_event_name": "UserPromptSubmit", "cwd": "C:\\p", "prompt": "# Fix the bug\nplease"}), &h).unwrap();
        assert_eq!((ev.task.as_deref(), ev.activity.as_deref()), (Some("Fix the bug"), Some("đang suy nghĩ")));
        assert_eq!((ev.source.as_deref(), ev.label.as_deref(), ev.url.as_deref()), (Some("agent-console"), None, Some("https://portal/x")));

        let injected = hook_to_event(&json!({"session_id": "s", "hook_event_name": "UserPromptSubmit", "prompt": "<task-notification>x</task-notification>"}), &no_headers).unwrap();
        assert_eq!(injected.task, None);

        let stop = hook_to_event(&json!({"session_id": "s", "hook_event_name": "Stop", "last_assistant_message": "\n\n**Done** the thing\nmore"}), &no_headers).unwrap();
        assert_eq!(stop.summary.as_deref(), Some("Done** the thing")); // leading markers only, like V1

        let fail = hook_to_event(&json!({"session_id": "s", "hook_event_name": "StopFailure", "error": "rate_limit", "error_details": "try later"}), &no_headers).unwrap();
        assert_eq!(fail.message.as_deref(), Some("Hết hạn mức sử dụng (rate limit) · try later"));

        let note = hook_to_event(&json!({"session_id": "s", "hook_event_name": "Notification", "notification_type": "permission_prompt", "message": "Claude needs permission"}), &no_headers).unwrap();
        assert_eq!((note.message.as_deref(), note.notification_type.as_deref()), (Some("Claude needs permission"), Some("permission_prompt")));

        assert!(hook_to_event(&json!({"hook_event_name": "Stop"}), &no_headers).is_none());
        assert!(hook_to_event(&json!({"session_id": "s"}), &no_headers).is_none());
    }

    fn harness() -> (OnEvent, GetSessions, Arc<Mutex<Vec<BuddyEvent>>>) {
        let seen = Arc::new(Mutex::new(vec![]));
        let sink = seen.clone();
        let on_event: OnEvent = Arc::new(move |ev: BuddyEvent| {
            if ev.event.as_deref() == Some("Nope") {
                return Err(InvalidEvent("unknown event: Nope".into()));
            }
            sink.lock().unwrap().push(ev);
            Ok(())
        });
        let sessions: GetSessions = Arc::new(|| json!([{"id": "s"}]));
        (on_event, sessions, seen)
    }

    #[test]
    fn routes_match_the_v1_protocol() {
        let (on_event, sessions, seen) = harness();
        let r = |m: &str, u: &str, b: Option<&[u8]>| route(m, u, b, &no_headers, &on_event, &sessions);
        assert_eq!(r("GET", "/health", Some(b"")), Reply { status: 200, body: Some(r#"{"ok":true}"#.into()) });
        assert_eq!(r("GET", "/sessions", Some(b"")).body.as_deref(), Some(r#"[{"id":"s"}]"#));
        assert_eq!(r("GET", "/nope", Some(b"")).status, 404);
        assert_eq!(r("POST", "/event?x=1", Some(b"{}")).status, 404);
        assert_eq!(r("DELETE", "/event", Some(b"")).status, 404);

        assert_eq!(r("POST", "/event", Some(br#"{"session_id":"s","event":"Stop"}"#)).status, 200);
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(r("POST", "/event", Some(b"{nope")).status, 400);
        assert_eq!(r("POST", "/event", Some(br#"{"event":"Stop"}"#)).status, 400);
        assert_eq!(r("POST", "/event", Some(br#"{"session_id":"s","event":"Nope"}"#)).status, 400);
        assert_eq!(r("POST", "/event", None).status, 413);
    }

    #[test]
    fn hook_route_always_answers_an_empty_200() {
        let (on_event, sessions, seen) = harness();
        let r = |b: Option<&[u8]>| route("POST", "/hook", b, &no_headers, &on_event, &sessions);
        let ok = r(Some(b"\xef\xbb\xbf{\"session_id\":\"s\",\"hook_event_name\":\"Stop\"}"));
        assert_eq!(ok, Reply { status: 200, body: None });
        assert_eq!(seen.lock().unwrap().len(), 1);
        for bad in [Some(&b"garbage"[..]), Some(&b""[..]), Some(&br#"{"session_id":"s","hook_event_name":"Nope"}"#[..]), Some(&b"{\"a\":1}"[..]), None] {
            assert_eq!(r(bad), Reply { status: 200, body: None });
        }
        assert_eq!(seen.lock().unwrap().len(), 1);
    }
}
