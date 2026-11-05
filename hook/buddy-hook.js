#!/usr/bin/env node
// Claude Code hook → Claude Buddy. Reads the hook JSON on stdin and forwards a compact
// event to the local Buddy app. Must never slow down or break Claude Code: it prints
// nothing, always exits 0, and gives up after a short timeout when Buddy isn't running.
"use strict";
const http = require("node:http");

const PORT = Number(process.env.CLAUDE_BUDDY_PORT) || 47321;
const TIMEOUT_MS = 300;

function done() {
  process.exit(0);
}
// Hard ceiling regardless of what stdin or the network do.
setTimeout(done, 1500).unref();

function toEvent(input) {
  const ev = {
    session_id: input.session_id,
    event: input.hook_event_name,
    cwd: input.cwd,
  };
  if (input.notification_type) ev.notification_type = input.notification_type;
  if (input.hook_event_name === "Notification" && input.message) ev.message = String(input.message).slice(0, 300);
  // Lets Buddy find the session window later; only meaningful when Claude runs this hook directly (exec form).
  if (input.hook_event_name === "SessionStart") ev.pid = process.ppid;
  if (process.env.CLAUDE_BUDDY_SOURCE) ev.source = process.env.CLAUDE_BUDDY_SOURCE;
  if (process.env.CLAUDE_BUDDY_LABEL) ev.label = process.env.CLAUDE_BUDDY_LABEL;
  return ev;
}

function send(ev) {
  const body = JSON.stringify(ev);
  const req = http.request(
    {
      host: "127.0.0.1",
      port: PORT,
      path: "/event",
      method: "POST",
      headers: { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body) },
      timeout: TIMEOUT_MS,
    },
    (res) => {
      res.resume();
      res.on("end", done);
    },
  );
  req.on("timeout", () => req.destroy());
  req.on("error", done);
  req.end(body);
}

let raw = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (c) => (raw += c));
process.stdin.on("end", () => {
  try {
    const input = JSON.parse(raw);
    if (!input || !input.session_id || !input.hook_event_name) return done();
    send(toEvent(input));
  } catch {
    done();
  }
});
process.stdin.on("error", done);
