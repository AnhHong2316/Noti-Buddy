// Integration tests of the hook scripts that Claude Code runs (kept from V1, plus the curl-based .cmd that is
// actually installed). They talk to a throwaway HTTP server standing in for Buddy, so they prove the wire
// protocol V2's Rust server must keep speaking. Run with: node --test tests/
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it } from "node:test";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const HOOK_JS = path.join(root, "hook", "buddy-hook.js");
const HOOK_CMD = path.join(root, "hook", "buddy-hook.cmd");

const input = JSON.stringify({
  session_id: "abc",
  hook_event_name: "Notification",
  notification_type: "permission_prompt",
  message: "Claude needs your permission to use Bash",
  cwd: "C:\\SRC\\MDP-BE",
  transcript_path: "x",
});

/** Starts a server that records the first request it gets. */
async function fakeBuddy() {
  const got = { requests: [] };
  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", (c) => (body += c));
    req.on("end", () => {
      got.requests.push({ method: req.method, url: req.url, headers: req.headers, body });
      res.end("{}");
    });
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  return { got, port: server.address().port, close: () => new Promise((r) => server.close(r)) };
}

const run = (cmd, args, opts) =>
  new Promise((resolve) => {
    const child = spawn(cmd, args, opts);
    child.on("exit", resolve);
    child.stdin.end(opts.input);
  });

describe("buddy-hook.js (legacy Node hook, POST /event)", () => {
  it("forwards a compact event with env source/label", async () => {
    const buddy = await fakeBuddy();
    const code = await run(process.execPath, [HOOK_JS], {
      env: { ...process.env, CLAUDE_BUDDY_PORT: String(buddy.port), CLAUDE_BUDDY_SOURCE: "agent-console", CLAUDE_BUDDY_LABEL: "MDP-1" },
      input,
    });
    await buddy.close();
    assert.equal(code, 0);
    assert.equal(buddy.got.requests[0].url, "/event");
    assert.deepEqual(JSON.parse(buddy.got.requests[0].body), {
      session_id: "abc",
      event: "Notification",
      cwd: "C:\\SRC\\MDP-BE",
      notification_type: "permission_prompt",
      message: "Claude needs your permission to use Bash",
      source: "agent-console",
      label: "MDP-1",
    });
  });

  it("exits 0 quickly and silently when Buddy is not running or input is garbage", () => {
    for (const stdin of [input, "not json"]) {
      const t0 = Date.now();
      const r = spawnSync(process.execPath, [HOOK_JS], { input: stdin, env: { ...process.env, CLAUDE_BUDDY_PORT: "1" } });
      assert.equal(r.status, 0);
      assert.equal(r.stdout.toString(), "");
      assert.ok(Date.now() - t0 < 1500);
    }
  });
});

// The installed hook: cmd.exe -> buddy-hook.cmd <port> -> curl.exe POST /hook with the raw hook JSON.
describe("buddy-hook.cmd (installed hook, POST /hook)", { skip: process.platform !== "win32" }, () => {
  it("posts the raw hook input and the X-Buddy-* headers from the environment", async () => {
    const buddy = await fakeBuddy();
    const code = await run("cmd.exe", ["/d", "/c", HOOK_CMD, String(buddy.port)], {
      env: { ...process.env, CLAUDE_BUDDY_SOURCE: "agent-console", CLAUDE_BUDDY_LABEL: "MDP-2", CLAUDE_BUDDY_URL: "https://portal.example/task/2" },
      input,
    });
    await buddy.close();
    assert.equal(code, 0);
    const [req] = buddy.got.requests;
    assert.equal(req.method, "POST");
    assert.equal(req.url, "/hook");
    assert.equal(req.body, input);
    assert.equal(req.headers["x-buddy-source"], "agent-console");
    assert.equal(req.headers["x-buddy-label"], "MDP-2");
    assert.equal(req.headers["x-buddy-url"], "https://portal.example/task/2");
  });

  it("sends unset variables as the raw %NAME% text, which the server must ignore", async () => {
    const buddy = await fakeBuddy();
    const env = { ...process.env };
    for (const k of ["CLAUDE_BUDDY_SOURCE", "CLAUDE_BUDDY_LABEL", "CLAUDE_BUDDY_URL"]) delete env[k];
    await run("cmd.exe", ["/d", "/c", HOOK_CMD, String(buddy.port)], { env, input });
    await buddy.close();
    const h = buddy.got.requests[0].headers;
    // curl drops empty headers; an unexpanded %VAR% is passed through literally. Either way the server ignores them.
    for (const k of ["x-buddy-source", "x-buddy-label", "x-buddy-url"]) {
      assert.ok(h[k] === undefined || /^%.*%$/.test(h[k]), `${k}: ${h[k]}`);
    }
  });

  it("exits 0 silently and quickly when Buddy is not running", () => {
    const t0 = Date.now();
    const r = spawnSync("cmd.exe", ["/d", "/c", HOOK_CMD, "1"], { input, env: process.env });
    assert.equal(r.status, 0);
    assert.equal(r.stdout.toString(), "");
    assert.equal(r.stderr.toString(), "");
    assert.ok(Date.now() - t0 < 4000);
  });
});
