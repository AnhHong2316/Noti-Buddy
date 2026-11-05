"use strict";

const charEl = document.getElementById("char");
const bubbleEl = document.getElementById("bubble");
const panelEl = document.getElementById("panel");
const listEl = document.getElementById("sessions");
const emptyEl = document.getElementById("empty");
const countEl = document.getElementById("count");

let character = null;
let latest = { overall: { state: "idle" }, sessions: [], muted: false };


// ---- mouse pass-through: only the visible pieces catch the pointer ----
// V1 flipped click-through from mouseenter/mouseleave on these elements, which broke whenever the layout moved
// under a stationary pointer (a second session changes the bubble on every hook event). V2 only *reports where the
// visible pieces are*; the app compares that with the real cursor position (src-tauri/src/ui.rs, spawn_hit_test).
let dragging = false;
let lastRects = "";
let rectsQueued = false;

/** Layout boxes (transforms such as the hop animation ignored) relative to the window, one per visible piece. */
function hitRects() {
  const pad = 3;
  return [...document.querySelectorAll(".hit")]
    .filter((el) => !el.hidden && el.offsetWidth > 0)
    .map((el) => ({ x: el.offsetLeft - pad, y: el.offsetTop - pad, w: el.offsetWidth + 2 * pad, h: el.offsetHeight + 2 * pad }));
}

function reportRects() {
  rectsQueued = false;
  const rects = hitRects();
  const key = JSON.stringify(rects);
  if (key === lastRects) return;
  lastRects = key;
  window.buddy.setHitRects(rects);
}

/** Coalesces any number of layout changes in one frame into a single report. */
function scheduleRects() {
  if (rectsQueued) return;
  rectsQueued = true;
  requestAnimationFrame(reportRects);
}

new ResizeObserver(scheduleRects).observe(document.getElementById("stage"));
for (const el of document.querySelectorAll(".hit")) new ResizeObserver(scheduleRects).observe(el);
new MutationObserver(scheduleRects).observe(document.getElementById("stage"), { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden", "class", "style"] });
setInterval(reportRects, 1000); // safety net: a missed notification heals itself within a second

// ---- drag the window by the character; a click without movement toggles the panel ----
charEl.addEventListener("pointerdown", (e) => {
  if (e.button !== 0) return;
  charEl.setPointerCapture(e.pointerId);
  let lastX = e.screenX;
  let lastY = e.screenY;
  let moved = 0;
  dragging = true;

  const onMove = (ev) => {
    const dx = ev.screenX - lastX;
    const dy = ev.screenY - lastY;
    moved += Math.abs(dx) + Math.abs(dy);
    lastX = ev.screenX;
    lastY = ev.screenY;
    if (moved > 4) {
      charEl.classList.add("dragging");
      window.buddy.move(dx, dy, charEl.offsetWidth, charEl.offsetHeight);
    }
  };
  const onUp = () => {
    charEl.removeEventListener("pointermove", onMove);
    charEl.removeEventListener("pointerup", onUp);
    charEl.classList.remove("dragging");
    dragging = false;
    if (moved > 4) window.buddy.moveEnd();
    else togglePanel();
  };
  charEl.addEventListener("pointermove", onMove);
  charEl.addEventListener("pointerup", onUp);
});

charEl.addEventListener("dblclick", () => window.buddy.openPicker());

// ---- offsets: at a screen edge the character slides inside the window, which itself stays on screen ----
const stageEl = document.getElementById("stage");
let shift = 0; // sideways, at the left/right edge
let lift = 0; // upwards, at the top edge
function applyShift() {
  // The character may reach the window edge itself; the bubble keeps the stage padding.
  const room = (w, pad) => Math.max(0, (document.documentElement.clientWidth - pad - w) / 2);
  const clamp = (v, r) => Math.min(r, Math.max(-r, v));
  const charX = clamp(shift, room(charEl.offsetWidth, 0));
  const bubbleX = bubbleEl.hidden ? 0 : clamp(charX, room(bubbleEl.offsetWidth, 16));
  charEl.style.left = `${charX}px`;
  bubbleEl.style.left = `${bubbleX}px`;
  bubbleEl.style.setProperty("--tail", `${charX - bubbleX}px`); // the tail keeps pointing at the character
  scheduleRects();

  // Raised (up to the window top, past the 6px stage padding): bubble and panel go below the character once there
  // is more room there than above.
  const free = Math.max(0, document.documentElement.clientHeight - 4 - charEl.offsetHeight);
  const up = Math.min(free, Math.max(0, lift));
  const below = up > free - up;
  stageEl.classList.toggle("below", below);
  charEl.style.marginTop = below ? `${free - up - 6}px` : "";
  charEl.style.marginBottom = below ? "" : `${up}px`;
}

document.addEventListener("contextmenu", (e) => {
  e.preventDefault();
  window.buddy.menu();
});

bubbleEl.addEventListener("click", () => {
  const top = latest.overall.top;
  if (top && top.state !== "idle") jumpTo(top);
});

// ---- jump to a session: mark it seen and bring its terminal/IDE window (or link) to the front ----
const noteEl = document.getElementById("panel-note");
let noteTimer = 0;
function note(text) {
  noteEl.textContent = text;
  noteEl.hidden = !text;
  clearTimeout(noteTimer);
  if (text) noteTimer = setTimeout(() => note(""), 3500);
}

async function jumpTo(s) {
  if (ATTENTION.has(s.state)) window.buddy.ack(s.id);
  note(`Đang mở ${s.name}…`);
  const r = await window.buddy.focus(s.id);
  note(r && r.ok ? "" : `Không tìm thấy cửa sổ của ${s.name}`);
}

function togglePanel() {
  panelEl.hidden = !panelEl.hidden;
}

// ---- character media: images or (transparent) videos, trimmed to their visible pixels ----
// Every state of a character is loaded up front. A swap (state or character) only hides the old
// element once the new one can render, so there is never a blank frame.
const badgeEl = document.getElementById("badge");
const BASE_HEIGHT = 190;
const MAX_WIDTH = 264;
/** url → { el, type, box } for the current character. */
let elements = new Map();
let shownUrl = "";
let loadToken = 0;
const boxCache = new Map();

function makeEl(type, url) {
  const el = type === "video" ? document.createElement("video") : new Image();
  // buddy-asset: responses carry CORS headers, so canvases stay readable (margin trim, thumbnails).
  el.crossOrigin = "anonymous";
  if (type === "video") Object.assign(el, { muted: true, loop: true, playsInline: true, preload: "auto" });
  else el.draggable = false;
  el.hidden = true;
  el.src = url;
  return el;
}

function untilEvent(el, ok, fail = "error") {
  return new Promise((resolve, reject) => {
    el.addEventListener(ok, resolve, { once: true });
    el.addEventListener(fail, reject, { once: true });
  });
}

async function ready(el, type) {
  if (type === "video") {
    if (el.readyState < 2) await untilEvent(el, "loadeddata");
  } else {
    await el.decode();
  }
}

function release(el) {
  if (el instanceof HTMLVideoElement) {
    el.pause();
    el.removeAttribute("src");
    el.load();
  } else {
    el.removeAttribute("src");
  }
  el.remove();
}

/** Bounding box of pixels with visible alpha, in source pixels. */
function alphaBox(ctx, w, h, box) {
  const d = ctx.getImageData(0, 0, w, h).data;
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      if (d[(y * w + x) * 4 + 3] > 8) {
        if (x < box.x0) box.x0 = x;
        if (x > box.x1) box.x1 = x;
        if (y < box.y0) box.y0 = y;
        if (y > box.y1) box.y1 = y;
      }
    }
  }
  return box;
}

async function seek(el, t) {
  el.currentTime = t;
  await untilEvent(el, "seeked");
}

/** Frames sampled across an animation for its visible area (videos, animated GIF/WebP/APNG). */
const SAMPLE_FRAMES = 24;

function scanCanvas(W, H) {
  // Scan a downscaled copy: plenty for a margin trim, and fast.
  const k = Math.min(1, 200 / Math.max(W, H));
  const cw = Math.max(1, Math.round(W * k));
  const ch = Math.max(1, Math.round(H * k));
  const ctx = Object.assign(document.createElement("canvas"), { width: cw, height: ch }).getContext("2d", { willReadFrequently: true });
  const box = { x0: cw, y0: ch, x1: -1, y1: -1 };
  const add = (source) => {
    ctx.clearRect(0, 0, cw, ch);
    ctx.drawImage(source, 0, 0, cw, ch);
    alphaBox(ctx, cw, ch, box);
  };
  return { k, box, add };
}

/**
 * Adds every sampled frame of an animated image: <img> only paints the first frame to a canvas, which
 * would trim away whatever moves outside it. Returns false when the decoder cannot read the file.
 */
async function addAnimatedFrames(url, add) {
  if (typeof ImageDecoder === "undefined") return false;
  const res = await fetch(url);
  const type = (res.headers.get("content-type") || "").split(";")[0];
  if (!type || !(await ImageDecoder.isTypeSupported(type))) return false;
  const decoder = new ImageDecoder({ data: await res.arrayBuffer(), type });
  try {
    await decoder.tracks.ready;
    const count = decoder.tracks.selectedTrack ? decoder.tracks.selectedTrack.frameCount : 1;
    const step = Math.max(1, Math.floor(count / SAMPLE_FRAMES));
    for (let i = 0; i < count; i += step) {
      const { image } = await decoder.decode({ frameIndex: i });
      add(image);
      image.close();
    }
    return true;
  } finally {
    decoder.close();
  }
}

/** Measures a loaded element once: natural size + union of visible pixels over the whole animation. */
async function measure(el, type, url, kind) {
  if (boxCache.has(url)) return boxCache.get(url);
  const W = type === "video" ? el.videoWidth : el.naturalWidth;
  const H = type === "video" ? el.videoHeight : el.naturalHeight;
  const { k, box, add } = scanCanvas(W, H);
  if (type === "video") {
    for (let i = 0; i < SAMPLE_FRAMES; i++) {
      await seek(el, (el.duration * i) / SAMPLE_FRAMES);
      add(el);
    }
    await seek(el, 0);
  } else if (!(kind === "animated" && (await addAnimatedFrames(url, add).catch(() => false)))) {
    add(el);
  }
  // One scan pixel of slack on each side: the scan is downscaled, so edges are approximate.
  const pad = 1 / k;
  const result =
    box.x1 < 0
      ? { W, H, x: 0, y: 0, w: W, h: H }
      : {
          W,
          H,
          x: Math.max(0, box.x0 / k - pad),
          y: Math.max(0, box.y0 / k - pad),
          w: Math.min(W, (box.x1 + 1) / k + pad) - Math.max(0, box.x0 / k - pad),
          h: Math.min(H, (box.y1 + 1) / k + pad) - Math.max(0, box.y0 / k - pad),
        };
  boxCache.set(url, result);
  return result;
}

/** Loads one media file; resolves to null when it cannot be decoded. */
async function loadMedia(url, type, kind) {
  const el = makeEl(type, url);
  try {
    await ready(el, type);
  } catch {
    release(el);
    return null;
  }
  let box = null;
  try {
    box = await measure(el, type, url, kind);
  } catch {
    box = null;
  }
  if (!box) {
    // Undecodable pixels: show the whole frame, keeping its aspect ratio.
    const W = (type === "video" ? el.videoWidth : el.naturalWidth) || 1;
    const H = (type === "video" ? el.videoHeight : el.naturalHeight) || 1;
    box = { W, H, x: 0, y: 0, w: W, h: H };
  }
  return { el, type, box };
}

/**
 * One fixed stage for the whole character, so switching states never resizes or jumps:
 * - all files share one canvas size (one artist's export): a single scale and offset from the union of
 *   their visible areas, keeping the framing exactly as drawn;
 * - otherwise each state is fitted into the same stage on its own, centered and standing on the bottom.
 * Returns { w, h, place: Map(url → { left, top, width, height }) }.
 */
function planStage(entries, scale) {
  const maxH = BASE_HEIGHT * scale;
  const list = [...entries];
  const place = new Map();
  const sameCanvas = list.every(([, e]) => e.box.W === list[0][1].box.W && e.box.H === list[0][1].box.H);
  if (sameCanvas) {
    const x0 = Math.min(...list.map(([, e]) => e.box.x));
    const y0 = Math.min(...list.map(([, e]) => e.box.y));
    const x1 = Math.max(...list.map(([, e]) => e.box.x + e.box.w));
    const y1 = Math.max(...list.map(([, e]) => e.box.y + e.box.h));
    const f = Math.min(maxH / (y1 - y0), MAX_WIDTH / (x1 - x0));
    for (const [url, e] of list) place.set(url, { left: -x0 * f, top: -y0 * f, width: e.box.W * f, height: e.box.H * f });
    return { w: (x1 - x0) * f, h: (y1 - y0) * f, place };
  }
  const fits = list.map(([url, e]) => {
    const f = Math.min(maxH / e.box.h, MAX_WIDTH / e.box.w);
    return { url, e, f, w: e.box.w * f, h: e.box.h * f };
  });
  const w = Math.max(...fits.map((x) => x.w));
  const h = Math.max(...fits.map((x) => x.h));
  for (const { url, e, f, w: cw, h: chh } of fits) {
    place.set(url, { left: (w - cw) / 2 - e.box.x * f, top: h - chh - e.box.y * f, width: e.box.W * f, height: e.box.H * f });
  }
  return { w, h, place };
}

let stage = { w: 0, h: 0, place: new Map() };

function layout(url, entry) {
  const p = stage.place.get(url);
  if (!p) return;
  charEl.style.width = `${stage.w}px`;
  charEl.style.height = `${stage.h}px`;
  Object.assign(entry.el.style, { left: `${p.left}px`, top: `${p.top}px`, width: `${p.width}px`, height: `${p.height}px` });
  applyShift();
}

async function showMedia(m) {
  if (!m || m.url === shownUrl) return;
  const next = elements.get(m.url);
  if (!next) return;
  shownUrl = m.url;
  if (!next.el) {
    // Released to save memory: decode it again. The old picture stays on screen until this one can render.
    const el = makeEl(next.type, m.url);
    try {
      await ready(el, next.type);
    } catch {
      release(el);
      if (shownUrl === m.url) shownUrl = "";
      return;
    }
    if (shownUrl !== m.url || elements.get(m.url) !== next) {
      release(el); // state changed while waiting
      return;
    }
    next.el = el;
    charEl.insertBefore(el, badgeEl);
  }
  if (next.type === "video") {
    next.el.play().catch(() => {});
    if (next.el.readyState < 3) await untilEvent(next.el, "canplay").catch(() => {});
    if (shownUrl !== m.url) return; // state changed while waiting
  }
  layout(m.url, next);
  next.el.hidden = false;
  const idleUrl = character.states.idle.url;
  for (const [url, e] of elements) {
    if (url === m.url || !e.el || e.el.hidden) continue;
    e.el.hidden = true;
    if (e.type === "video") e.el.pause();
    if (e.releasable && url !== idleUrl) {
      release(e.el); // frees its decoder; showMedia makes a new one if the state comes back
      e.el = null;
    }
  }
}

/** Preloads every state of the new character, then swaps it in at once and frees the old media. */
async function applyCharacter(c) {
  const token = ++loadToken;
  const media = new Map(Object.values(c.states).map((m) => [m.url, m]));
  const loaded = new Map();
  // One at a time: every file is decoded once to measure it, and decoding five videos together is the memory peak.
  for (const [url, m] of media) {
    if (token !== loadToken) break;
    const entry = await loadMedia(url, m.type, m.kind);
    if (entry) loaded.set(url, entry);
  }
  if (token !== loadToken || !loaded.has(c.states.idle.url)) {
    // A newer character won, or this one is unusable: keep showing the current one.
    for (const e of loaded.values()) release(e.el);
    if (token === loadToken) console.warn(`[buddy] cannot load idle media of ${c.id}`);
    return;
  }
  // A state whose own media failed to decode shows idle, with the state badge.
  const states = {};
  for (const [s, m] of Object.entries(c.states)) states[s] = loaded.has(m.url) ? m : { ...c.states.idle, motion: m.motion, fallback: true };

  // Measuring is done for every file (the stage must not jump between states), but a decoded video costs memory for
  // as long as its element lives: only idle and the state on screen keep one; the others are created when needed.
  const idleUrl = c.states.idle.url;
  const nowUrl = (states[latest.overall.state] || states.idle).url;
  for (const [url, e] of loaded) {
    e.releasable = e.type === "video";
    if (e.releasable && url !== idleUrl && url !== nowUrl) {
      release(e.el);
      e.el = null;
    } else {
      charEl.insertBefore(e.el, badgeEl);
    }
  }

  const old = elements;
  elements = loaded;
  character = { ...c, states };
  stage = planStage(loaded, c.scale || 1);
  shownUrl = "";
  await render();
  for (const e of old.values()) if (e.el) release(e.el);
}

/** Thumbnail for the picker: first idle frame, trimmed and centered on a 128px square. */
async function makeThumb({ id, url, type, kind }) {
  const entry = await loadMedia(url, type, kind);
  if (!entry) return;
  try {
    const S = 128;
    const el = entry.el;
    const box = entry.box || { x: 0, y: 0, w: el.videoWidth || el.naturalWidth || S, h: el.videoHeight || el.naturalHeight || S };
    const k = (S - 8) / Math.max(box.w, box.h);
    const canvas = Object.assign(document.createElement("canvas"), { width: S, height: S });
    canvas.getContext("2d").drawImage(el, box.x, box.y, box.w, box.h, (S - box.w * k) / 2, (S - box.h * k) / 2, box.w * k, box.h * k);
    const blob = await new Promise((r) => canvas.toBlob(r, "image/png"));
    if (blob) window.buddy.sendThumb(id, await blob.arrayBuffer());
  } finally {
    release(entry.el);
  }
}

// ---- rendering ----
function ago(ts) {
  const s = Math.max(0, Math.round((Date.now() - ts) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.round(s / 60)}p`;
  return `${Math.round(s / 3600)}h`;
}

const ATTENTION = new Set(["done", "waiting", "error"]);
const MAX_BUBBLE_LINES = 3;

/** One line per active session ("MDP-123: test…", "MDP-456: implement done ✓"), plus the top one's detail. */
function bubbleText(overall, sessions) {
  const active = sessions.filter((s) => s.state !== "idle");
  if (!active.length) return null;
  const lines = active.slice(0, MAX_BUBBLE_LINES).map((s) => ({ state: s.state, name: s.name, status: s.status }));
  const more = active.length - lines.length;
  return { lines, more, msg: active[0].detail };
}

function render() {
  const { overall, sessions } = latest;

  let shown = Promise.resolve();
  let motion = "none";
  let badge = "";
  if (character) {
    const m = character.states[overall.state] || character.states.idle;
    shown = showMedia(m);
    motion = m.motion;
    // A state without media of its own shows idle; the badge keeps it recognisable.
    if (m.fallback && overall.state !== "idle") badge = overall.state;
  }
  if (charEl.dataset.motion !== motion) charEl.dataset.motion = motion;
  setClass(charEl, `hit motion state-${overall.state}${dragging ? " dragging" : ""}`);
  if (badgeEl.dataset.state !== badge) badgeEl.dataset.state = badge;
  badgeEl.hidden = !badge;

  const b = bubbleText(overall, sessions);
  bubbleEl.hidden = !b;
  setClass(bubbleEl, `hit ${overall.state}`);
  // Rebuilt only when its content changed: every hook event of every session lands here.
  const bubbleSig = JSON.stringify(b);
  if (b && bubbleSig !== lastBubbleSig) {
    lastBubbleSig = bubbleSig;
    bubbleEl.replaceChildren(
      ...b.lines.map((l) => {
        // Name and status shrink separately, so a long session name never hides the status.
        const line = document.createElement("span");
        line.className = `line ${l.state}`;
        const name = document.createElement("span");
        name.className = "nm";
        name.textContent = `${l.name}:`;
        const status = document.createElement("span");
        status.className = "st";
        status.textContent = l.status;
        line.append(name, status);
        return line;
      }),
    );
    if (b.more > 0) {
      const more = document.createElement("span");
      more.className = "more";
      more.textContent = `+${b.more} phiên khác`;
      bubbleEl.appendChild(more);
    }
    if (b.msg) {
      const m = document.createElement("span");
      m.className = "msg";
      m.textContent = b.msg;
      bubbleEl.appendChild(m);
    }
  }
  applyShift();

  countEl.textContent = sessions.length ? String(sessions.length) : "";
  emptyEl.hidden = sessions.length > 0;
  renderSessions(sessions);
  return shown;
}

function setClass(el, value) {
  if (el.className !== value) el.className = value;
}

let lastBubbleSig = "";

// ---- session list: one <li> per session, updated in place ----
// V1 rebuilt the whole list on every event. With two sessions sending events, the row under the pointer was
// destroyed and recreated many times a second: its hover state and tooltip vanished ("content disappears when
// hovering the other tab"). Rows are now kept per session id and only touched when their content changes.
/** id -> { li, ageEl, sig } */
const rows = new Map();

function fillRow(li, s) {
  li.title = [s.title && `${s.label} · ${s.title}`, s.status, s.detail, s.history, "Bấm để mở cửa sổ của phiên này"].filter(Boolean).join("\n");
  const dot = document.createElement("span");
  dot.className = `dot ${s.state}`;
  const label = document.createElement("span");
  label.className = "label";
  // First line: project and session name (sessions of one project differ by name); then status and detail.
  const head = document.createElement("span");
  head.className = "head";
  const name = document.createElement("b");
  name.textContent = s.label;
  head.appendChild(name);
  if (s.title && s.title !== s.label) {
    const title = document.createElement("span");
    title.className = "ttl";
    title.textContent = ` · ${s.title}`;
    head.appendChild(title);
  }
  // Finished steps (explicit, e.g. from Agent Console) or what it is on right now.
  const sub = s.history || (s.state !== "idle" ? s.detail : "");
  const line = document.createElement("span");
  line.className = "sub";
  const small = document.createElement("small");
  small.textContent = s.source === "cli" ? s.status : `${s.status} · ${s.source}`;
  line.append(small, sub ? ` · ${sub}` : "");
  label.append(head, line);
  const age = document.createElement("span");
  age.className = "age";
  li.replaceChildren(dot, label, age);
  li.classList.toggle("ackable", ATTENTION.has(s.state));
  li.onclick = () => jumpTo(s);
  return age;
}

function renderSessions(sessions) {
  const seen = new Set();
  let prev = null;
  for (const s of sessions) {
    seen.add(s.id);
    let row = rows.get(s.id);
    if (!row) {
      row = { li: document.createElement("li"), ageEl: null, sig: "" };
      rows.set(s.id, row);
    }
    const sig = JSON.stringify([s.state, s.label, s.title, s.status, s.detail, s.history, s.source]);
    if (row.sig !== sig) {
      row.ageEl = fillRow(row.li, s);
      row.sig = sig;
    }
    const age = ago(s.updatedAt);
    if (row.ageEl.textContent !== age) row.ageEl.textContent = age;
    // Keep the order without moving rows that already sit where they should.
    const want = prev ? prev.nextElementSibling : listEl.firstElementChild;
    if (want !== row.li) listEl.insertBefore(row.li, want);
    prev = row.li;
  }
  for (const [id, row] of rows) {
    if (seen.has(id)) continue;
    row.li.remove();
    rows.delete(id);
  }
}

// ---- sounds: custom file per character, otherwise a small synthesized chime ----
let audioCtx = null;
function chime(notes) {
  audioCtx = audioCtx || new AudioContext();
  const t0 = audioCtx.currentTime;
  notes.forEach(([freq, at, dur]) => {
    const osc = audioCtx.createOscillator();
    const gain = audioCtx.createGain();
    osc.type = "sine";
    osc.frequency.value = freq;
    gain.gain.setValueAtTime(0.0001, t0 + at);
    gain.gain.exponentialRampToValueAtTime(0.18, t0 + at + 0.02);
    gain.gain.exponentialRampToValueAtTime(0.0001, t0 + at + dur);
    osc.connect(gain).connect(audioCtx.destination);
    osc.start(t0 + at);
    osc.stop(t0 + at + dur + 0.05);
  });
}

function playSound(state) {
  const file = character && character.sounds[state];
  if (file) {
    new Audio(file).play().catch(() => {});
    return;
  }
  if (state === "done") chime([[660, 0, 0.18], [880, 0.14, 0.3]]);
  else if (state === "waiting") chime([[880, 0, 0.12], [880, 0.18, 0.12], [1175, 0.36, 0.25]]);
  else if (state === "error") chime([[660, 0, 0.16], [520, 0.16, 0.16], [392, 0.32, 0.35]]);
}

// ---- wiring ----
window.buddy.onCharacter((c) => void applyCharacter(c));
window.buddy.onThumbRequest((req) => void makeThumb(req).catch(() => {}));
window.buddy.onState((s) => {
  latest = s;
  render();
});
window.buddy.onSound(playSound);
window.buddy.onShift((x, y) => {
  shift = Number(x) || 0;
  lift = Number(y) || 0;
  applyShift();
});
setInterval(render, 30_000);
// Every listener is registered: the app now sends the character, offsets and state, and shows the window.
window.buddy.ready();
