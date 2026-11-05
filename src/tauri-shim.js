"use strict";
// Gives the renderers the same `window.buddy` / `window.picker` API they had under Electron (preload.ts and
// pickerPreload.ts), implemented with Tauri commands and events. renderer.js and picker.js stay as they were,
// apart from the click-through part of renderer.js.
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;

  // listen() is async: remember the pending registrations so "ready" is only sent once every listener is live.
  const pending = [];
  const on = (event, cb) => {
    pending.push(listen(event, (e) => cb(e.payload)));
  };
  const ready = (command) => Promise.all(pending).then(() => invoke(command));

  window.buddy = {
    onState: (cb) => on("buddy:state", cb),
    onCharacter: (cb) => on("buddy:character", cb),
    onSound: (cb) => on("buddy:sound", cb),
    onThumbRequest: (cb) => on("buddy:thumb-request", cb),
    onShift: (cb) => on("buddy:shift", ([x, lift]) => cb(x, lift)),
    sendThumb: (id, png) => invoke("save_thumb", new Uint8Array(png), { headers: { id } }),
    // Rectangles of what is visible (character, bubble, panel). Rust decides click-through from the real cursor.
    setHitRects: (rects) => invoke("set_hit_rects", { rects }),
    move: (dx, dy, charW, charH) => invoke("move_by", { dx, dy, charW, charH }),
    moveEnd: () => invoke("move_end"),
    ack: (id) => invoke("ack_session", { id }),
    focus: (id) => invoke("focus_session", { id }),
    menu: () => invoke("show_menu"),
    openPicker: () => invoke("open_picker"),
    /** Call once every on...() listener is registered: Rust then sends the character, offsets and state. */
    ready: () => ready("pet_ready"),
  };

  // ---- picker: a WebView2 File carries no disk path, so files are picked/dropped as paths ----
  const pseudoFile = (path) => ({ name: path.split(/[\\/]/).pop(), path, size: 0 });

  window.picker = {
    list: () => invoke("characters_list"),
    select: (id) => invoke("characters_select", { id }),
    add: () => invoke("characters_add"),
    remove: (id) => invoke("characters_remove", { id }),
    openFolder: (id) => invoke("characters_open_folder", { id }),
    inspect: (path) => invoke("characters_inspect", { path }),
    create: (input) => invoke("characters_create", { input }),
    update: (id, input) => invoke("characters_update", { id, input }),
    pathFor: (file) => file.path || "",
    /** Same URL local_preview_url builds in Rust, but synchronous (a media file picked from disk, previewed in place). */
    previewUrl: (file) => `http://buddy-asset.localhost/_file/${encodeURIComponent(file.path)}`,
    onChanged: (cb) => on("characters:changed", () => cb()),
    ready: () => ready("picker_ready"),
  };

  if (!/picker\.html$/.test(location.pathname)) return;

  // <input type=file> opens the native dialog instead (the paths are what the app needs). Listening for the click
  // itself covers a click on the <label> around the input as well as input.click().
  document.addEventListener(
    "click",
    (e) => {
      const input = e.target;
      if (!(input instanceof HTMLInputElement) || input.type !== "file") return;
      e.preventDefault();
      invoke("pick_files", { multiple: input.multiple }).then((paths) => {
        if (!paths.length) return;
        Object.defineProperty(input, "files", { value: paths.map(pseudoFile), configurable: true });
        input.dispatchEvent(new Event("change", { bubbles: true }));
      });
    },
    true,
  );

  // Files dropped on the window arrive as Tauri events with disk paths. They are replayed as ordinary DOM
  // drag events on the element under the cursor, so picker.js / add-dialog.js handle them unchanged.
  const at = (pos) => document.elementFromPoint(pos.x / window.devicePixelRatio, pos.y / window.devicePixelRatio);
  const replay = (type, target, files) => {
    if (!target) return;
    const ev = new Event(type, { bubbles: true, cancelable: true });
    Object.defineProperty(ev, "dataTransfer", { value: { files, types: ["Files"] } });
    target.dispatchEvent(ev);
  };
  let over = null;
  const move = (pos) => {
    const t = at(pos);
    if (t === over) return;
    if (over) replay("dragleave", over, []);
    over = t;
    if (over) replay("dragenter", over, []);
  };
  listen("tauri://drag-enter", (e) => move(e.payload.position));
  listen("tauri://drag-over", (e) => move(e.payload.position));
  listen("tauri://drag-leave", () => {
    if (over) replay("dragleave", over, []);
    over = null;
  });
  listen("tauri://drag-drop", (e) => {
    const target = at(e.payload.position);
    over = null;
    replay("drop", target, e.payload.paths.map(pseudoFile));
  });
})();
