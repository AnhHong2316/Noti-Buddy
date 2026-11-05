"use strict";

const STATE_TEXT = { idle: "Rảnh", working: "Đang chạy", waiting: "Cần bạn", done: "Đã xong", error: "Lỗi" };
const MOTION_TEXT = { none: "đứng yên", bob: "nhún", hop: "nhảy", nudge: "lắc", type: "gõ phím", look: "nhìn quanh" };

const $ = (id) => document.getElementById(id);
const gridEl = $("grid");
const pvEl = $("pv");
const pvBadge = $("pv-badge");

let data = { current: "", characters: [] };
let selectedId = "";
let previewState = "idle";
let sortMode = "default";

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

let toastTimer = 0;
function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.className = "on";
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => (t.className = ""), 2600);
}

// Dropping a file anywhere else must not navigate the window to it.
document.addEventListener("dragover", (e) => e.preventDefault());
document.addEventListener("drop", (e) => e.preventDefault());

// ---- preview: real media + motion of the selected character, swapped only once the new one is ready ----
let previewToken = 0;

function mediaEl(m) {
  const e = m.type === "video" ? document.createElement("video") : new Image();
  if (m.type === "video") Object.assign(e, { muted: true, loop: true, playsInline: true, autoplay: true });
  e.src = m.url;
  return e;
}

function whenReady(e) {
  if (e instanceof HTMLVideoElement) {
    return new Promise((resolve, reject) => {
      if (e.readyState >= 3) return resolve();
      e.addEventListener("canplay", resolve, { once: true });
      e.addEventListener("error", reject, { once: true });
    });
  }
  return e.decode();
}

function release(e) {
  if (e instanceof HTMLVideoElement) {
    e.pause();
    e.removeAttribute("src");
    e.load();
  }
  e.remove();
}

// Pixel height of a thumbnail (0 if it cannot be read), measured once per URL.
const thumbHeights = new Map();
function thumbHeight(url) {
  if (!thumbHeights.has(url)) {
    const img = new Image();
    img.src = url;
    thumbHeights.set(url, img.decode().then(() => img.naturalHeight, () => 0));
  }
  return thumbHeights.get(url);
}

async function showPreview() {
  const c = selected();
  if (!c) return;
  const token = ++previewToken;
  const height = Math.min(300, Math.round(420 * Math.max(0.5, c.scale || 1)));
  let m = c.states[previewState] || c.states.idle;
  // Idle: a thumbnail big enough for the stage is sharper than a small video, so show it instead.
  if (previewState === "idle" && c.thumb && (await thumbHeight(c.thumb)) >= height * devicePixelRatio) {
    m = { ...m, type: "image", url: c.thumb };
  }
  const next = mediaEl(m);
  try {
    await whenReady(next);
  } catch {
    if (token === previewToken) $("stage-empty").hidden = false;
    release(next);
    return;
  }
  if (token !== previewToken) return release(next);
  $("stage-empty").hidden = true;
  for (const old of pvEl.querySelectorAll("img, video")) release(old);
  pvEl.insertBefore(next, pvBadge);
  if (next instanceof HTMLVideoElement) next.play().catch(() => {});
  pvEl.style.height = `${height}px`;
  pvEl.dataset.motion = m.motion;
  const badge = m.fallback && previewState !== "idle" ? previewState : "";
  pvBadge.dataset.state = badge;
  pvBadge.hidden = !badge;
}

// ---- header + info ----
function selected() {
  return data.characters.find((c) => c.id === selectedId);
}

function thumbNode(c) {
  // No thumbnail yet (the app draws it shortly): a still idle image works as is, otherwise the initial.
  const src = c.thumb || (c.states.idle.type === "image" ? c.states.idle.url : "");
  if (src) {
    const img = new Image();
    img.src = src;
    img.alt = "";
    return img;
  }
  return el("span", "initial", (c.name[0] || "?").toUpperCase());
}

function renderUsing() {
  const c = data.characters.find((x) => x.id === data.current);
  $("using-name").textContent = c ? c.name : "—";
  $("using-thumb").replaceChildren(...(c ? [thumbNode(c)] : []));
}

function renderInfo() {
  const c = selected();
  $("info").hidden = !c;
  if (!c) return;
  $("i-name").textContent = c.name;
  $("i-author").textContent = c.author || "—";
  $("i-source").textContent = c.override ? "có sẵn, bạn đã sửa" : c.builtin ? "có sẵn" : "của bạn";
  $("i-scale").textContent = String(c.scale);
  $("i-desc").textContent = c.description;
  $("i-states").replaceChildren(
    ...Object.keys(STATE_TEXT).map((s) => {
      const m = c.states[s];
      const li = el("li");
      li.append(el("span", `dot ${s}`), el("b", "", STATE_TEXT[s]), ` · ${m.fallback ? "dùng ảnh Rảnh" : MOTION_TEXT[m.motion] || m.motion}`);
      return li;
    }),
  );
  // Unlock progress, only while locked.
  $("i-xp").hidden = !c.locked;
  if (c.locked) {
    const left = c.unlock - data.sessions;
    $("i-xp-text").textContent = `🔒 Mở khoá khi hoàn thành ${c.unlock} phiên (còn ${left} phiên)`;
    $("i-xp-bar").style.width = `${Math.min(100, (100 * data.sessions) / c.unlock)}%`;
  }
  $("stage").classList.toggle("locked", c.locked);

  const inUse = c.id === data.current;
  $("i-inuse").hidden = !inUse;
  const use = $("use");
  use.disabled = inUse || c.locked;
  use.textContent = c.locked ? "Chưa mở khoá" : inUse ? "Đang dùng" : "Dùng nhân vật";
  // A locked character cannot be edited until it is unlocked. Editing a built-in saves your own copy.
  $("edit").hidden = c.locked;
  $("open-folder").hidden = !c.canOpen;
  $("open-folder").title = c.dir;
  // An edited built-in can always go back to the original; other built-ins and the one in use cannot be removed.
  const remove = $("remove");
  remove.textContent = c.override ? "Khôi phục bản gốc" : "Xoá nhân vật";
  remove.hidden = !c.override && (c.builtin || inUse);
}

// ---- grid ----
function sorted() {
  const list = data.characters.slice();
  const byName = (a, b) => a.name.localeCompare(b.name, "vi", { sensitivity: "base" });
  // Default: as loaded, but locked characters last, nearest unlock first.
  if (sortMode === "default") list.sort((a, b) => Number(a.locked) - Number(b.locked) || (a.locked ? a.unlock - b.unlock : 0));
  else if (sortMode === "name") list.sort(byName);
  return list;
}

function addCard() {
  const add = el("button", "card add");
  add.title = "Thêm nhân vật";
  add.append(el("b", "", "+"), el("span", "", "Thêm nhân vật"), el("span", "muted", "kéo thả ảnh vào đây"));
  add.addEventListener("click", () => window.addDialog.open());
  add.addEventListener("dragenter", () => add.classList.add("drag"));
  add.addEventListener("dragleave", () => add.classList.remove("drag"));
  add.addEventListener("drop", (e) => {
    add.classList.remove("drag");
    if (e.dataTransfer.files.length) window.addDialog.open(e.dataTransfer.files);
  });
  return add;
}

function renderGrid() {
  $("count").textContent = `${data.characters.filter((c) => !c.locked).length}/${data.characters.length}`;
  $("sessions-done").textContent = String(data.sessions);
  const cards = sorted().map((c) => {
    const b = el("button", c.locked ? "card locked" : "card");
    b.dataset.id = c.id;
    b.setAttribute("aria-pressed", String(c.id === selectedId));
    b.title = c.locked ? `${c.name} · mở khoá khi hoàn thành ${c.unlock} phiên` : c.name;
    const thumb = el("span", "thumb");
    thumb.append(thumbNode(c));
    // Tag under the name: in use, or sessions needed to unlock; blank otherwise (kept so cards stay the same height).
    const inUse = c.id === data.current;
    const tag = inUse ? el("span", "tag inuse", "Đang dùng") : c.locked ? el("span", "tag", `🔒 ${c.unlock} phiên`) : el("span", "tag blank", "–");
    b.append(thumb, el("span", "name", c.name), tag);
    b.addEventListener("click", () => select(c.id));
    b.addEventListener("dblclick", () => !c.locked && use(c.id));
    return b;
  });
  gridEl.replaceChildren(...cards, addCard());
}

// ---- actions ----
function select(id) {
  if (id === selectedId) return;
  selectedId = id;
  for (const card of gridEl.querySelectorAll(".card[data-id]")) card.setAttribute("aria-pressed", String(card.dataset.id === id));
  renderInfo();
  showPreview();
}

async function use(id) {
  if (!(await window.picker.select(id))) return;
  data.current = id;
  renderUsing();
  renderInfo();
  renderGrid();
  const c = data.characters.find((x) => x.id === id);
  if (c) toast(`Đã đổi sang ${c.name}`);
}

async function refresh(focusId) {
  const prev = selectedId;
  data = await window.picker.list();
  const ids = new Set(data.characters.map((c) => c.id));
  selectedId = [focusId, prev, data.current].find((id) => id && ids.has(id)) || (data.characters[0] && data.characters[0].id) || "";
  renderUsing();
  renderGrid();
  renderInfo();
  if (selectedId !== prev || focusId) showPreview();
}

$("use").addEventListener("click", () => selectedId && use(selectedId));
$("open-folder").addEventListener("click", () => selectedId && window.picker.openFolder(selectedId));
$("edit").addEventListener("click", () => {
  const c = selected();
  if (c && !c.locked) window.addDialog.open(null, c);
});
$("remove").addEventListener("click", async () => {
  // Restoring an edited built-in keeps the id, so focus it again to reload the preview with the original media.
  if (selectedId && (await window.picker.remove(selectedId))) await refresh(selectedId);
});

for (const tab of document.querySelectorAll(".tabs button")) {
  tab.addEventListener("click", () => {
    previewState = tab.dataset.state;
    for (const t of document.querySelectorAll(".tabs button")) t.setAttribute("aria-selected", String(t === tab));
    showPreview();
  });
}

for (const btn of document.querySelectorAll(".chips button")) {
  btn.addEventListener("click", () => {
    sortMode = btn.dataset.sort;
    for (const b of document.querySelectorAll(".chips button")) b.setAttribute("aria-checked", String(b === btn));
    renderGrid();
  });
}

window.pickerUI = { refresh, toast };
window.picker.onChanged(() => refresh());
refresh();
// The page is listening and has asked for its first list: the app shows the (hidden until now) window.
window.picker.ready();
