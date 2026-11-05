//! The real HTTP server on a real socket, driven the way the hook scripts drive it (raw HTTP over TCP).
//! Together with tests/hook-script.test.mjs (the scripts against a fake Buddy) this pins the V1 wire protocol.

use claude_buddy_lib::server::{start, GetSessions, OnEvent, RunningServer};
use claude_buddy_lib::session_store::{SessionStore, State};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};

struct Fixture {
    server: RunningServer,
    store: Arc<Mutex<SessionStore>>,
}

fn fixture() -> Fixture {
    let store = Arc::new(Mutex::new(SessionStore::default()));
    let (a, b) = (store.clone(), store.clone());
    let on_event: OnEvent = Arc::new(move |ev| a.lock().unwrap().apply(&ev).map(|_| ()));
    let sessions: GetSessions = Arc::new(move || serde_json::to_value(b.lock().unwrap().list()).unwrap());
    let server = start("127.0.0.1:0", on_event, sessions).expect("server starts");
    Fixture { server, store }
}

/// (status, body) of one request; None when the connection was reset (a server that answers and hangs up on an
/// oversized body can do that to a client that is still sending).
fn request(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect(addr).ok()?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    let status = out.split_whitespace().nth(1)?.parse().ok()?;
    let body = out.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
    Some((status, body))
}

#[test]
fn health_and_unknown_routes() {
    let f = fixture();
    assert_eq!(request(f.server.addr, "GET", "/health", &[], ""), Some((200, r#"{"ok":true}"#.into())));
    assert_eq!(request(f.server.addr, "GET", "/nope", &[], "").unwrap().0, 404);
    assert_eq!(request(f.server.addr, "POST", "/health", &[], "{}").unwrap().0, 404);
    f.server.stop();
}

#[test]
fn event_endpoint_updates_the_sessions() {
    let f = fixture();
    let post = |body: &str| request(f.server.addr, "POST", "/event", &[("Content-Type", "application/json")], body);

    assert_eq!(post(r#"{"session_id":"s","event":"UserPromptSubmit","cwd":"C:\\SRC\\MDP-BE"}"#).unwrap().0, 200);
    assert_eq!(f.store.lock().unwrap().overall().0, State::Working);

    let (status, body) = request(f.server.addr, "GET", "/sessions", &[], "").unwrap();
    assert_eq!(status, 200);
    let list: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!((list[0]["id"].as_str(), list[0]["state"].as_str(), list[0]["label"].as_str()), (Some("s"), Some("working"), Some("MDP-BE")));
    assert!(list[0]["updatedAt"].is_number()); // camelCase, as V1 served it

    assert_eq!(post("{nope").unwrap().0, 400);
    assert_eq!(post(r#"{"event":"Stop"}"#).unwrap().0, 400);
    assert_eq!(post(r#"{"session_id":"s","event":"Nope"}"#).unwrap().0, 400);
    let big = format!(r#"{{"session_id":"s","message":"{}"}}"#, "x".repeat(20_000));
    assert!(matches!(post(&big), None | Some((413, _))));
    f.server.stop();
}

#[test]
fn hook_endpoint_takes_raw_hook_input_and_always_answers_empty_200() {
    let f = fixture();
    let hook = |body: &str, headers: &[(&str, &str)]| request(f.server.addr, "POST", "/hook", headers, body).unwrap();

    let input = r#"{"session_id":"h1","hook_event_name":"UserPromptSubmit","cwd":"C:\\p","prompt":"Fix the login"}"#;
    assert_eq!(hook(input, &[("X-Buddy-Source", "agent-console"), ("X-Buddy-Label", "MDP-9"), ("X-Buddy-Url", "https://portal/x")]), (200, String::new()));
    {
        let store = f.store.lock().unwrap();
        let s = &store.list()[0];
        assert_eq!((s.label.as_str(), s.source.as_str(), s.task.as_deref(), s.url.as_deref()), ("MDP-9", "agent-console", Some("Fix the login"), Some("https://portal/x")));
    }

    // garbage, unknown events and unset-variable headers never produce an error status
    assert_eq!(hook("garbage", &[]), (200, String::new()));
    assert_eq!(hook(r#"{"session_id":"h1","hook_event_name":"Nope"}"#, &[]), (200, String::new()));
    assert_eq!(hook(r#"{"session_id":"h2","hook_event_name":"Stop"}"#, &[("X-Buddy-Label", "%CLAUDE_BUDDY_LABEL%")]), (200, String::new()));
    let h2 = f.store.lock().unwrap().list().into_iter().find(|s| s.id == "h2").unwrap();
    assert_eq!(h2.label, "h2"); // the literal %VAR% was ignored
    f.server.stop();
}
