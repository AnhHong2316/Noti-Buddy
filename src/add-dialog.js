"use strict";
// "Thêm nhân vật" dialog: name + scale, multi-file drop (state guessed from the file name), one slot per
// state with an instant preview. Kinds are sniffed by the main process from the file bytes; the files
// are copied and renamed by state only when the user saves.

(() => {
  const STATES = ["idle", "working", "waiting", "done", "error"];
  const STATE_TEXT = { idle: "Rảnh", working: "Đang chạy", waiting: "Cần bạn", done: "Đã xong", error: "Lỗi" };
  const KIND_TEXT = { video: "video", animated: "ảnh động", static: "ảnh tĩnh" };
  const STATIC_MOTION = { idle: "bob", working: "type", waiting: "nudge", done: "hop", error: "nudge" };
  const MOTIONS = ["none", "bob", "hop", "nudge", "type", "look"];
  const GUESS = [
    [/error|fail|sad|cry/, "error"],
    [/idle|stand|rest/, "idle"],
    [/work|run/, "working"],
    [/wait|ask/, "waiting"],
    [/done|finish/, "done"],
  ];
  const BIG_FILE = 3 * 1024 * 1024;

  const $ = (id) => document.getElementById(id);
  const dlg = $("add-dlg");
  const slotsEl = $("slots");
  const { toast, refresh } = window.pickerUI;

  /**
   * Draft: { name, scale, slots: { state: { path | keep, url, info, motion, removeWhiteBg } } }.
   * `editing` is the character being edited (null when adding): its current files start as `keep` slots.
   */
  let draft = { name: "", scale: 1, unlock: 0, slots: {} };
  let editing = null;

  function emptyDraft() {
    for (const k of STATES) clearSlot(k);
    draft = { name: "", scale: 1, unlock: 0, slots: {} };
  }

  function draftFrom(c) {
    const slots = {};
    for (const k of STATES) {
      const m = c.states[k];
      if (m.fallback) continue;
      const ext = (m.file.match(/\.[a-z0-9]+$/i) || [""])[0].toLowerCase();
      slots[k] = { keep: true, url: m.url, info: { name: m.file, ext, kind: m.kind, size: 0 }, motion: m.manual ? m.motion : null, removeWhiteBg: false };
    }
    return { name: c.name, scale: c.scale, unlock: c.unlock || 0, slots };
  }

  function el(tag, cls, text) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  // Same rule as resolveMotion() in the main process.
  function motionOf(state, s) {
    return s.motion || (s.info.kind === "static" ? STATIC_MOTION[state] : "none");
  }

  function slug(s) {
    return s
      .normalize("NFD")
      .replace(/[̀-ͯ]/g, "")
      .replace(/[đĐ]/g, "d")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "");
  }

  function manifest() {
    const states = {};
    for (const k of STATES) {
      const s = draft.slots[k];
      if (!s) continue;
      const ext = s.removeWhiteBg ? ".png" : s.info.ext;
      states[k] = { file: k + ext, kind: s.info.kind, ...(s.motion ? { motion: s.motion } : {}) };
    }
    const id = editing ? editing.id : slug(draft.name) || "…";
    return { schema: 1, id, name: draft.name.trim(), author: editing ? editing.author : "", scale: draft.scale, ...(draft.unlock > 0 ? { unlock: { sessions: draft.unlock } } : {}), states };
  }

  // ---- files ----
  function clearSlot(state) {
    const s = draft.slots[state];
    if (s && !s.keep) URL.revokeObjectURL(s.url); // kept files use buddy-asset: URLs
    delete draft.slots[state];
  }

  async function setFile(state, file) {
    const p = window.picker.pathFor(file);
    if (!p) return toast(`Không đọc được ${file.name}`);
    const info = await window.picker.inspect(p);
    if (info.kind === "unknown") {
      toast(info.size > 50 * 1024 * 1024 ? `${file.name} quá lớn` : `Không nhận diện được ${file.name}, file này không được thêm`);
      return;
    }
    clearSlot(state);
    draft.slots[state] = { path: p, url: window.picker.previewUrl ? window.picker.previewUrl(file) : URL.createObjectURL(file), info, motion: null, removeWhiteBg: !!info.whiteBg };
    render();
  }

  /** Assigns several files: by name first, otherwise the first empty slot. */
  async function addFiles(files) {
    const used = new Set();
    for (const f of Array.from(files)) {
      const n = f.name.toLowerCase();
      let state = (GUESS.find(([re]) => re.test(n)) || [])[1];
      if (!state || used.has(state)) state = STATES.find((s) => !draft.slots[s] && !used.has(s));
      if (!state) {
        toast("Đã đủ 4 trạng thái, các file còn lại bị bỏ qua");
        break;
      }
      used.add(state);
      await setFile(state, f);
    }
  }

  function warnings() {
    const out = [];
    for (const k of STATES) {
      const s = draft.slots[k];
      if (!s) continue;
      if (s.info.ext === ".mp4") out.push(`${k}: mp4 không có nền trong suốt, nên dùng webm`);
      if (s.info.ext === ".gif") out.push(`${k}: gif nặng, nên đổi sang webm hoặc webp`);
      if (s.info.size > BIG_FILE) out.push(`${k}: ${(s.info.size / 1024 / 1024).toFixed(1)} MB, hơi nặng`);
    }
    return out;
  }

  // ---- rendering ----
  function preview(state, s) {
    const media = s.info.kind === "video" ? document.createElement("video") : new Image();
    if (media instanceof HTMLVideoElement) Object.assign(media, { muted: true, loop: true, playsInline: true, autoplay: true });
    else media.alt = "";
    media.src = s.url;
    media.className = "motion";
    media.dataset.motion = motionOf(state, s);
    const sc = el("span", "sc");
    sc.style.transform = `scale(${draft.scale})`;
    sc.append(media);
    return sc;
  }

  function slotNode(state) {
    const s = draft.slots[state];
    const slot = el("div", "slot");
    slot.dataset.slot = state;
    const title = el("span", "slot-title", `${STATE_TEXT[state]} `);
    title.append(el("code", "", state + (state === "idle" ? " *" : "")));

    const box = el("label", "box");
    const input = el("input");
    Object.assign(input, { type: "file", hidden: true, accept: $("dm").accept });
    input.addEventListener("change", () => input.files[0] && setFile(state, input.files[0]));
    if (s) box.append(preview(state, s));
    else box.innerHTML = "<span>Thả file<br>hoặc bấm chọn</span>";
    box.append(input);
    slot.append(title, box);

    slot.addEventListener("dragenter", () => slot.classList.add("drag"));
    slot.addEventListener("dragleave", (e) => !slot.contains(e.relatedTarget) && slot.classList.remove("drag"));
    slot.addEventListener("drop", (e) => {
      e.preventDefault();
      e.stopPropagation();
      slot.classList.remove("drag");
      if (e.dataTransfer.files[0]) setFile(state, e.dataTransfer.files[0]);
    });

    if (!s) {
      slot.append(el("span", "muted", state === "idle" ? "Bắt buộc" : "Bỏ trống: dùng idle + dấu trạng thái của app"));
      return slot;
    }
    const ext = s.removeWhiteBg ? ".png" : s.info.ext;
    const fname = el("span", "fname", s.keep ? "" : `${s.info.name} → `);
    fname.append(el("b", "", state + ext));
    if (s.keep) fname.append(" (file hiện tại, thả file khác để thay)");
    const auto = el("span", "auto", "Tự nhận diện: ");
    auto.append(el("b", "", KIND_TEXT[s.info.kind]), ", motion: ", el("b", "", motionOf(state, s)), s.motion ? " (chỉnh tay)" : " (tự động)");
    slot.append(fname, auto);

    if (s.info.kind === "static") {
      if (s.info.whiteBg) {
        const chk = el("label", "chk");
        const box2 = el("input");
        Object.assign(box2, { type: "checkbox", checked: s.removeWhiteBg });
        box2.addEventListener("change", () => {
          s.removeWhiteBg = box2.checked;
          render();
        });
        chk.append(box2, "Tách nền trắng khi lưu");
        slot.append(chk);
      }
      const adv = el("details", "adv");
      adv.open = !!s.motion;
      const label = el("label", "f", "Motion");
      const sel = el("select");
      for (const m of ["auto", ...MOTIONS]) {
        const o = el("option", "", m === "auto" ? `tự động (${STATIC_MOTION[state]})` : m);
        o.value = m;
        o.selected = m === (s.motion || "auto");
        sel.append(o);
      }
      sel.addEventListener("change", () => {
        s.motion = sel.value === "auto" ? null : sel.value;
        render();
      });
      label.append(sel);
      adv.append(el("summary", "", "Nâng cao"), label);
      slot.append(adv);
    }
    const rm = el("button", "rm", "Bỏ file này");
    rm.type = "button";
    rm.addEventListener("click", () => {
      clearSlot(state);
      render();
    });
    slot.append(rm);
    return slot;
  }

  function render() {
    slotsEl.replaceChildren(...STATES.map(slotNode));
    $("warns").replaceChildren(...warnings().map((w) => el("p", "warn", `⚠ ${w}`)));
    $("dj").textContent = JSON.stringify(manifest(), null, 2);
  }

  function showError(msg) {
    $("derr").textContent = msg;
    $("derr").hidden = !msg;
  }

  // ---- wiring ----
  $("dn").addEventListener("input", (e) => {
    draft.name = e.target.value;
    showError("");
    $("dj").textContent = JSON.stringify(manifest(), null, 2);
  });
  $("ds").addEventListener("input", (e) => {
    draft.scale = Number(e.target.value);
    $("dsv").textContent = String(draft.scale);
    for (const sc of slotsEl.querySelectorAll(".sc")) sc.style.transform = `scale(${draft.scale})`;
    $("dj").textContent = JSON.stringify(manifest(), null, 2);
  });
  $("du").addEventListener("input", (e) => {
    const n = Math.floor(Number(e.target.value));
    draft.unlock = Number.isFinite(n) && n > 0 ? n : 0;
    $("dj").textContent = JSON.stringify(manifest(), null, 2);
  });
  const drop = $("drop");
  $("dm").addEventListener("change", (e) => {
    addFiles(e.target.files);
    e.target.value = "";
  });
  drop.addEventListener("dragenter", () => drop.classList.add("drag"));
  drop.addEventListener("dragleave", (e) => !drop.contains(e.relatedTarget) && drop.classList.remove("drag"));
  drop.addEventListener("drop", (e) => {
    drop.classList.remove("drag");
    if (e.dataTransfer.files.length) addFiles(e.dataTransfer.files);
  });

  $("add-close").addEventListener("click", () => dlg.close());
  $("import-dir").addEventListener("click", async () => {
    const id = await window.picker.add();
    if (!id) return;
    dlg.close();
    await refresh(id);
    toast("Đã thêm nhân vật từ thư mục");
  });

  $("save").addEventListener("click", async () => {
    const name = draft.name.trim();
    if (!name) return showError("Hãy đặt tên cho nhân vật.");
    if (!draft.slots.idle) return showError("Cần ít nhất file cho trạng thái idle.");
    const save = $("save");
    save.disabled = true;
    try {
      const states = {};
      for (const k of STATES) {
        const s = draft.slots[k];
        if (!s) states[k] = null; // dropped: the state shows idle
        else if (s.keep) states[k] = { keep: true, motion: s.motion };
        else states[k] = { path: s.path, motion: s.motion, removeWhiteBg: s.removeWhiteBg };
      }
      const input = { name, scale: draft.scale, unlock: draft.unlock, states };
      const res = editing ? await window.picker.update(editing.id, input) : await window.picker.create(input);
      if (!res.ok) return showError(res.error);
      const was = editing;
      emptyDraft();
      editing = null;
      dlg.close();
      await refresh(res.id);
      toast(was ? `Đã lưu thay đổi cho ${name}` : `Đã thêm ${name}`);
    } finally {
      save.disabled = false;
    }
  });

  window.addDialog = {
    /** Adds a character (optionally starting with dropped files), or edits `edit` when given. */
    open(files, edit) {
      if (edit) {
        emptyDraft();
        editing = edit;
        draft = draftFrom(edit);
      } else if (editing) {
        emptyDraft(); // leaving edit mode: never reuse the edited character's files as a new draft
        editing = null;
      }
      $("add-title").textContent = editing ? `Sửa nhân vật: ${editing.name}` : "Thêm nhân vật";
      $("save").textContent = editing ? "Lưu thay đổi" : "Lưu nhân vật";
      $("import-dir").hidden = !!editing;
      const note = $("edit-note");
      note.hidden = !editing;
      if (editing) {
        note.textContent = editing.builtin && !editing.override
          ? `id "${editing.id}" giữ nguyên. Đây là nhân vật kèm app: bản sửa được lưu riêng trong thư mục của bạn, bản gốc giữ nguyên (khôi phục được).`
          : `id "${editing.id}" giữ nguyên. Thả file mới vào ô để thay, "Bỏ file này" để trạng thái đó dùng ảnh Rảnh.`;
      }
      $("dn").value = draft.name;
      $("du").value = String(draft.unlock);
      $("ds").value = String(draft.scale);
      $("dsv").textContent = String(draft.scale);
      showError("");
      render();
      if (!dlg.open) dlg.showModal();
      if (files && files.length) addFiles(files);
      else $("dn").focus();
    },
  };
})();
