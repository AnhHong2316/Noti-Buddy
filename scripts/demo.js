// Sends a scripted sequence of fake events so you can see every Buddy state.
"use strict";
const PORT = Number(process.env.CLAUDE_BUDDY_PORT) || 47321;

const steps = [
  [{ session_id: "demo-a", event: "SessionStart", cwd: "C:\\SRC\\MDP-BE" }, 500],
  [{ session_id: "demo-a", event: "UserPromptSubmit" }, 3000],
  [{ session_id: "demo-b", event: "UserPromptSubmit", cwd: "C:\\SRC\\MDP-FE" }, 3000],
  [{ session_id: "demo-a", event: "Notification", notification_type: "permission_prompt", message: "Claude needs your permission to use Bash" }, 5000],
  [{ session_id: "demo-a", event: "PostToolUse" }, 3000],
  [{ session_id: "task:MDP-8091", state: "waiting", source: "agent-console", label: "MDP-8091", message: "Có comment PR" }, 5000],
  [{ session_id: "task:MDP-8091", state: "idle", source: "agent-console", label: "MDP-8091" }, 1000],
  [{ session_id: "demo-b", event: "Stop" }, 3000],
  [{ session_id: "demo-a", event: "Stop" }, 5000],
  [{ session_id: "demo-a", event: "SessionEnd" }, 0],
  [{ session_id: "demo-b", event: "SessionEnd" }, 0],
  [{ session_id: "task:MDP-8091", event: "SessionEnd" }, 0],
];

(async () => {
  for (const [ev, wait] of steps) {
    const res = await fetch(`http://127.0.0.1:${PORT}/event`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(ev),
    }).catch((e) => ({ status: `lỗi: ${e.message} — Buddy đã chạy chưa?` }));
    console.log(res.status, ev.session_id, ev.event || ev.state);
    await new Promise((r) => setTimeout(r, wait));
  }
})();
