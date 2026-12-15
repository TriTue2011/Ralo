"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const appCss = read("static/zalo/app.css");
const callCss = read("static/zalo/call.css");
const callHtml = read("static/zalo/call.html");
const callJs = read("static/zalo/call.js");
const lookJs = read("static/zalo/look.js");
const emojiJs = read("static/zalo/emoji.js");
const wallpaperJs = read("static/zalo/wallpaper.js");

function makeDomEnv() {
  const byId = new Map();
  const docListeners = new Map();

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const props = new Map();
    const style = {
      setProperty(k, v) { props.set(k, String(v)); },
      removeProperty(k) { props.delete(k); },
      getPropertyValue(k) { return props.get(k) || ""; },
    };
    const el = {
      id: id || "",
      nodeType: 1,
      tagName: tag.toUpperCase(),
      style,
      _styleProps: props,
      dataset: {},
      children,
      parentNode: null,
      parentElement: null,
      scrollTop: 0,
      offsetWidth: 320,
      offsetHeight: 360,
      tabIndex: 0,
      title: "",
      value: "",
      checked: false,
      disabled: false,
      get isConnected() {
        let cur = el;
        while (cur) {
          if (cur === doc.body || cur === doc.documentElement) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
        },
        contains(x) { return classes.has(x); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      set innerHTML(v) { el._innerHTML = String(v); },
      get innerHTML() { return el._innerHTML || ""; },
      get textContent() {
        return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        children.push({ nodeType: 3, textContent: String(v) });
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        for (const fn of [...(listeners[e.type] || [])]) fn.call(el, e);
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType) {
            c.parentNode = el;
            c.parentElement = el;
            if (c.id) byId.set(c.id, c);
            children.push(c);
          } else {
            children.push({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      remove() {
        if (el.id && byId.get(el.id) === el) byId.delete(el.id);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const i = el.parentNode.children.indexOf(el);
          if (i >= 0) el.parentNode.children.splice(i, 1);
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      focus() { doc.activeElement = el; },
      scrollIntoView() {},
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() {
        return el._rect || { left: 0, right: 260, top: 0, bottom: 500, width: 260, height: 500 };
      },
      setPointerCapture() {},
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const cls = sel.startsWith(".") ? sel.slice(1) : "";
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (cls && c.classList.contains(cls)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    return el;
  }

  const rootEl = makeEl("", "html");
  const bodyEl = makeEl("", "body");
  rootEl.append(bodyEl);

  const doc = {
    readyState: "complete",
    documentElement: rootEl,
    body: bodyEl,
    activeElement: bodyEl,
    title: "",
    getElementById: (id) => byId.get(id) || null,
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
    querySelector: (sel) => {
      if (sel.startsWith(".")) return rootEl.querySelector(sel);
      return null;
    },
    querySelectorAll: () => [],
    addEventListener(type, fn, capture) {
      const key = `${type}:${Boolean(capture)}`;
      (docListeners.get(key) || docListeners.set(key, []).get(key)).push(fn);
    },
    removeEventListener(type, fn, capture) {
      const key = `${type}:${Boolean(capture)}`;
      docListeners.set(key, (docListeners.get(key) || []).filter((f) => f !== fn));
    },
  };

  return { doc, rootEl, bodyEl, byId, makeEl, docListeners };
}

test("app.css: token hợp lệ (--surface, --bad), 100vh fallback, mid drawer #btn-info, macOS overscroll/user-select/scrollbar/search", () => {
  assert.equal(/var\(--panel\b/.test(appCss), false, ".poll-card không được dùng biến --panel không tồn tại");
  assert.match(appCss, /\.poll-card\s*\{[^}]*background:\s*var\(--surface,\s*#fff\)/);

  assert.equal(/var\(--danger\b/.test(appCss), false, ".callcard .gn.mute .gv không được dùng --danger không tồn tại");
  assert.match(appCss, /\.callcard\s+\.gn\.mute\s+\.gv\s*\{[^}]*color:\s*var\(--bad,\s*#d33\)/);

  assert.match(appCss, /\.app\s*\{[^}]*height:\s*100vh;\s*height:\s*100dvh;/);

  assert.equal(/html\[data-bp="mid"\]\s*#btn-info/.test(appCss), false, "không ẩn #btn-info ở breakpoint mid");
  assert.match(appCss, /html\[data-bp="mid"\]\s+\.app\[data-info="on"\]\s+\.info\s*\{[^}]*display:\s*block[^}]*position:\s*fixed[^}]*top:\s*0[^}]*right:\s*0[^}]*bottom:\s*0[^}]*width:\s*var\(--infow\)[^}]*z-index:\s*40[^}]*box-shadow:\s*var\(--elev-3\)/);
  assert.match(appCss, /html\[data-bp="mid"\]\s+\.info-h\s+\.back\s*\{\s*display:\s*grid;\s*\}/);
  assert.match(appCss, /html\[data-bp="phone"\]\s+\.resz\s*\{\s*display:\s*none;\s*\}/);

  assert.match(appCss, /html,\s*body\s*\{[^}]*overscroll-behavior:\s*none;/);
  assert.match(appCss, /\.rail,\s*\.resz,\s*\.head\s*\{[^}]*-webkit-user-select:\s*none;\s*user-select:\s*none;/);
  assert.match(appCss, /::-webkit-scrollbar-track,\s*::-webkit-scrollbar-corner\s*\{\s*background:\s*transparent;\s*\}/);
  assert.match(appCss, /input\[type="search"\]\s*\{[^}]*-webkit-appearance:\s*none;\s*appearance:\s*none;/);
});

test("call.html & call.css: nạp look.js trước call.js, overscroll-behavior, --accent-fg, --bad/--ok, .ops-wait span full grid", () => {
  assert.match(callHtml, /<script\s+src="\/ui\/look\.js"><\/script>\s*(?:<script\s+src="\/ui\/video-ws\.js"><\/script>\s*)?<script\s+src="\/ui\/call\.js"><\/script>/);

  assert.match(callCss, /html,\s*body\.callpage\s*\{[^}]*overscroll-behavior:\s*none;/);
  assert.match(callCss, /\.cw-tg\.on\s*\{[^}]*color:\s*var\(--accent-fg,\s*var\(--accent\)\);/);
  assert.match(callCss, /\.cw-btn\.end\s*\{[^}]*background:\s*var\(--bad,\s*#d93025\);/);
  assert.match(callCss, /\.cw-btn\.ok\s*\{[^}]*background:\s*var\(--ok,\s*#188038\);/);
  assert.match(callCss, /\.ops-wait\s*\{[^}]*grid-column:\s*1\s*\/\s*-1/);
});

test("call.js: đọc zalo-look khi thiếu window.Look, huỷ S.closeT khi có cuộc gọi mới và dọn pollT/waitT khi kết thúc", () => {
  function runCallVm({ hasLook = false, storage = {} } = {}) {
    const { doc, rootEl, makeEl } = makeDomEnv();
    for (const id of ["cw", "cw-nm", "cw-st", "cw-tm", "cw-vbox", "cw-vview", "cw-wait", "cw-toggles", "cw-gains", "cw-acts", "cw-toast"]) {
      const el = makeEl(id);
      el.setAttribute("id", id);
      doc.body.append(el);
    }
    let nextId = 1;
    const timers = new Map();
    const cleared = [];
    let closeCount = 0;
    let hook = null;
    const ctx = {
      window: null,
      location: { href: "http://localhost/call" },
      document: doc,
      localStorage: {
        getItem: (k) => (Object.prototype.hasOwnProperty.call(storage, k) ? storage[k] : null),
        setItem: (k, v) => { storage[k] = String(v); },
      },
      fetch: async () => ({ status: 200, json: async () => ({}) }),
      performance: { now: () => 1000 },
      Image: class {},
      setTimeout(fn, ms) { const id = nextId++; timers.set(id, { fn, ms }); return id; },
      clearTimeout(id) { if (id) { cleared.push(id); timers.delete(id); } },
      setInterval() { return 999; },
      clearInterval() {},
      close() { closeCount++; },
      __CALL_TEST_HOOK__(h) { hook = h; },
      console, JSON, Object, Array, Set, Map, Number, String, Math, Promise, encodeURIComponent,
    };
    if (hasLook) ctx.Look = { get: () => ({ theme: "ocean" }) };
    ctx.window = ctx;
    vm.createContext(ctx);
    vm.runInContext(callJs, ctx, { filename: "static/zalo/call.js" });
    return { hook, rootEl, timers, cleared, getCloseCount: () => closeCount };
  }

  // 1. Khi không có window.Look, ưu tiên zalo-look.theme trước zalo-theme
  const vm1 = runCallVm({
    hasLook: false,
    storage: { "zalo-look": JSON.stringify({ theme: "midnight" }), "zalo-theme": "light" },
  });
  assert.equal(vm1.rootEl.dataset.theme, "midnight");

  // Fallback sang zalo-theme nếu zalo-look không có theme
  const vm2 = runCallVm({
    hasLook: false,
    storage: { "zalo-theme": "dark" },
  });
  assert.equal(vm2.rootEl.dataset.theme, "dark");

  // 2. Kết thúc cuộc gọi đặt closeT & dọn pollT/waitT; có cuộc gọi mới trước 2500ms phải clearTimeout(S.closeT)
  const vm3 = runCallVm({ hasLook: true });
  vm3.hook.S.cm.pollT = 701;
  vm3.hook.S.cm.waitT = 702;
  vm3.hook.S.call = null;
  vm3.hook.render();
  assert.ok(vm3.cleared.includes(701), "dọn S.cm.pollT khi !a");
  assert.ok(vm3.cleared.includes(702), "dọn S.cm.waitT khi !a");
  assert.ok(vm3.hook.S.closeT, "lưu S.closeT vào state");
  const savedCloseId = vm3.hook.S.closeT;

  // Cuộc gọi mới đến trước khi hết 2500ms
  vm3.hook.S.call = { call_id: "c2", direction: "out", status: "ringing", type: "voice", peer: "An" };
  vm3.hook.render();
  assert.equal(vm3.hook.S.closeT, null, "clear S.closeT khi cuộc gọi mới bắt đầu");
  assert.ok(vm3.cleared.includes(savedCloseId), "đã clearTimeout(S.closeT)");
  assert.equal(vm3.timers.has(savedCloseId), false);
  assert.equal(vm3.getCloseCount(), 0);
});

test("look.js: kéo đổi --infow không ghi đè mất --listw (và ngược lại) trong zalo-cols", () => {
  const { doc, rootEl, makeEl } = makeDomEnv();
  const app = makeEl("app");
  app.setAttribute("id", "app");
  app.className = "app";
  const list = makeEl("listcol");
  list.setAttribute("id", "listcol");
  list._rect = { left: 72, right: 416, top: 0, bottom: 800, width: 344, height: 800 };
  const info = makeEl("info");
  info.setAttribute("id", "info");
  info._rect = { left: 920, right: 1280, top: 0, bottom: 800, width: 360, height: 800 };
  app.append(list, info);
  doc.body.append(app);

  const storage = {};
  const ctx = {
    window: null,
    document: doc,
    localStorage: {
      getItem: (k) => (Object.prototype.hasOwnProperty.call(storage, k) ? storage[k] : null),
      setItem: (k, v) => { storage[k] = String(v); },
    },
    getComputedStyle: () => ({ display: "block" }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    addEventListener() {},
    setTimeout, clearTimeout, Promise, JSON, Object, Number, Math,
  };
  ctx.window = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(lookJs, ctx, { filename: "static/zalo/look.js" });

  const handles = app.querySelectorAll(".resz");
  const listHandle = handles.find((h) => h.dataset.var === "--listw");
  const infoHandle = handles.find((h) => h.dataset.var === "--infow");
  assert.ok(listHandle && infoHandle, "tạo đủ 2 tay kéo --listw và --infow");

  // Kéo --listw bằng phím mũi tên (344 + 16 = 360)
  listHandle.dispatchEvent({ type: "keydown", key: "ArrowRight", preventDefault() {} });
  assert.equal(JSON.parse(storage["zalo-cols"])["--listw"], 360);

  // Kéo --infow bằng phím mũi tên (360 + 16 = 376): KHÔNG được làm mất --listw = 360!
  infoHandle.dispatchEvent({ type: "keydown", key: "ArrowLeft", preventDefault() {} });
  const afterBoth = JSON.parse(storage["zalo-cols"]);
  assert.equal(afterBoth["--infow"], 376);
  assert.equal(afterBoth["--listw"], 360, "đổi --infow phải giữ nguyên --listw đã lưu");

  // Nhấp đúp reset --infow cũng phải giữ nguyên --listw = 360
  infoHandle.dispatchEvent({ type: "dblclick" });
  const afterDbl = JSON.parse(storage["zalo-cols"]);
  assert.equal(afterDbl["--infow"], undefined);
  assert.equal(afterDbl["--listw"], 360, "reset --infow không được xoá --listw");
  assert.equal(rootEl.style.getPropertyValue("--infow"), "");
});

test("emoji.js: đóng đồng bộ ngay sau open() không rò rỉ listener mousedown trên document", () => {
  const { doc, docListeners } = makeDomEnv();
  const queued = [];
  const cleared = new Set();
  let tid = 1;
  const ctx = {
    window: null,
    document: doc,
    localStorage: { getItem: () => null, setItem() {} },
    EmojiData: { categories: [{ id: "smile", icon: "😀", label: "Mặt cười", items: [["😀", "grinning", "cuoi"]] }] },
    setTimeout(fn) { const id = tid++; queued.push({ id, fn }); return id; },
    clearTimeout(id) { cleared.add(id); },
    JSON, Object, Array, String, Math,
  };
  ctx.window = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(emojiJs, ctx, { filename: "static/zalo/emoji.js" });

  const inst = ctx.Emoji.open({});
  inst.close();

  // Giả lập event loop chạy các timer chưa bị clearTimeout
  for (const t of queued) {
    if (!cleared.has(t.id)) t.fn();
  }

  assert.equal((docListeners.get("mousedown:true") || []).length, 0, "không còn listener mousedown rò rỉ sau khi đóng đồng bộ");
  assert.equal((docListeners.get("keydown:true") || []).length, 0, "không còn listener keydown rò rỉ");
});

test("wallpaper.js: mở lại openPicker() không rò rỉ listener keydown capture trên document", () => {
  const { doc, docListeners } = makeDomEnv();
  const ctx = {
    window: null,
    document: doc,
    URL: { createObjectURL: () => "blob:1", revokeObjectURL() {} },
    JSON, Object, Array, String, Number, Math, Promise, Error, encodeURIComponent,
  };
  ctx.window = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(wallpaperJs, ctx, { filename: "static/zalo/wallpaper.js" });

  let closedFirst = 0;
  ctx.Wallpaper.openPicker({
    current: null,
    imageUrl: (f) => f,
    upload: async () => ({}),
    save: async () => ({ ok: true }),
    onClose: () => { closedFirst++; },
  });
  assert.equal((docListeners.get("keydown:true") || []).length, 1);

  const second = ctx.Wallpaper.openPicker({
    current: null,
    imageUrl: (f) => f,
    upload: async () => ({}),
    save: async () => ({ ok: true }),
  });
  assert.equal(closedFirst, 1, "mở picker lần 2 phải gọi __close() của hộp thoại cũ");
  assert.equal((docListeners.get("keydown:true") || []).length, 1, "chỉ còn đúng 1 listener keydown đang hoạt động");

  second.close();
  assert.equal((docListeners.get("keydown:true") || []).length, 0, "đóng picker thứ 2 phải gỡ sạch listener keydown");
});
