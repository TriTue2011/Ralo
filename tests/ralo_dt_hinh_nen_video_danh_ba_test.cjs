"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
const errorsSrc = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const wallpaperSrc = fs.readFileSync(path.join(ROOT, "static/zalo/wallpaper.js"), "utf8");
const wallpaperArtSrc = fs.readFileSync(path.join(ROOT, "static/zalo/wallpaper-art.js"), "utf8");
const timelineSrc = fs.readFileSync(path.join(ROOT, "static/zalo/timeline.js"), "utf8");
const cssSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");

function makeTestEnv({ fetchHandler, formHandler } = {}) {
  const byId = new Map();
  const requests = [];
  const sseSources = [];

  function makeTextNode(t) {
    const s = String(t);
    return { nodeType: 3, nodeValue: s, textContent: s, cloneNode: () => makeTextNode(s) };
  }

  function matchesSelector(el, sel) {
    if (!el || el.nodeType !== 1) return false;
    if (sel.startsWith(".")) {
      return sel.slice(1).split(".").every((cls) => el.classList.contains(cls));
    }
    if (sel.startsWith("#")) return el.id === sel.slice(1);
    if (sel === 'input[type="search"]') return el.tagName === "INPUT" && el.getAttribute("type") === "search";
    return el.tagName === sel.toUpperCase();
  }

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "", setProperty() {}, removeProperty() {} },
      dataset: {},
      children,
      childNodes: children,
      listeners,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      value: "",
      checked: false,
      disabled: false,
      parentElement: null,
      parentNode: null,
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
      get isConnected() {
        let cur = el;
        while (cur) {
          if (cur === bodyEl || cur === rootEl) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      get textContent() {
        return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        if (v !== "" && v != null) children.push(makeTextNode(v));
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "checked") el.checked = true;
        if (k === "disabled") el.disabled = true;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); if (k === "disabled") el.disabled = false; },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        if (e && !e.target) e.target = el;
        if (e && !e.currentTarget) e.currentTarget = el;
        for (const fn of listeners[e.type] || []) fn.call(el, e);
      },
      click() { el.dispatchEvent({ type: "click", target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }); },
      append(...cs) {
        for (const c of cs) {
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType === 11) {
            for (const sub of c.children) { if (sub.nodeType === 1) sub.parentNode = sub.parentElement = el; children.push(sub); }
            c.children.length = 0;
          } else if (c.nodeType) {
            if (c.nodeType === 1) c.parentNode = c.parentElement = el;
            children.push(c);
          } else {
            children.push(makeTextNode(c));
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c === null || c === undefined || c === false) continue;
          const node = c.nodeType ? c : makeTextNode(c);
          if (node.nodeType === 1) node.parentNode = node.parentElement = el;
          children.unshift(node);
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith(rep) {
        if (el.id && rep && rep.id === el.id) byId.set(el.id, rep);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1, rep);
        }
      },
      remove() {
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
          el.parentNode = el.parentElement = null;
        }
      },
      focus() {},
      blur() {},
      closest(sel) {
        let cur = el;
        while (cur) { if (matchesSelector(cur, sel)) return cur; cur = cur.parentElement; }
        return null;
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchesSelector(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (tag === "input") el.type = "text";
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    byId.set(id, makeEl(id));
  }
  const paneMsgsWrap = makeEl("", "div");
  paneMsgsWrap.append(byId.get("msgs"));
  const qWrap = makeEl("", "div");
  const qBar = makeEl("", "div");
  qWrap.append(byId.get("q"));
  qBar.append(qWrap);

  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");
  let hooks = null;

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      sseSources.push(this);
    }
    addEventListener(type, fn) {
      (this.listeners[type] = this.listeners[type] || []).push(fn);
    }
    emit(type, payload) {
      const ev = { data: JSON.stringify(payload || {}) };
      for (const fn of this.listeners[type] || []) fn(ev);
    }
    close() {}
  }

  const ctx = {
    window: null,
    self: null,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    localStorage: { getItem: () => null, setItem() {} },
    EventSource: FakeEventSource,
    Blob: class FakeBlob {
      constructor(parts, opts) { this.parts = parts; this.type = (opts && opts.type) || ""; this.size = 128; }
    },
    FormData: class FakeFormData {
      constructor() { this.fields = []; }
      append(k, v, name) { this.fields.push({ k, v, name }); }
    },
    fetch: async (url, opts = {}) => {
      const method = (opts && opts.method) || "GET";
      const isForm = opts && opts.body && Array.isArray(opts.body.fields);
      const body = isForm ? opts.body : (opts && opts.body ? JSON.parse(opts.body) : null);
      requests.push({ url: String(url), method, body, isForm });
      if (isForm && formHandler) {
        const data = await formHandler(String(url), body);
        return { ok: !data.error, status: data.error ? 400 : 200, json: async () => data };
      }
      const data = fetchHandler ? await fetchHandler(String(url), method, body) : {};
      return { ok: !data.error, status: data.error ? 400 : 200, json: async () => data };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    CSS: { escape: (x) => String(x) },
    setTimeout: (fn, ms, ...args) => {
      const t = setTimeout(fn, ms, ...args);
      if (t && typeof t.unref === "function") t.unref();
      return t;
    },
    clearTimeout,
    setInterval: () => 1,
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: {
      documentElement: rootEl,
      body: bodyEl,
      activeElement: { tagName: "BODY" },
      title: "Ralo",
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: makeTextNode,
      createDocumentFragment: () => makeEl("", "#fragment"),
      querySelector(sel) {
        if (sel === "#wp-dlg") return bodyEl.querySelector("#wp-dlg");
        if (sel === "#pane-chat .head") return makeEl("", "header");
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return bodyEl.querySelector(sel);
      },
      querySelectorAll(sel) { return bodyEl.querySelectorAll(sel); },
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    confirm: () => true,
    prompt: (_m, d) => d || "",
    console,
    Map,
    Set,
    Date,
    Math,
    Number,
    String,
    Array,
    Object,
    JSON,
    Promise,
    Error,
    RegExp,
    URL,
    URLSearchParams,
    encodeURIComponent,
    decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsSrc, ctx, { filename: "errors.js" });
  vm.runInContext(sseSrc, ctx, { filename: "sse.js" });
  vm.runInContext(wallpaperArtSrc, ctx, { filename: "wallpaper-art.js" });
  vm.runInContext(wallpaperSrc, ctx, { filename: "wallpaper.js" });
  vm.runInContext(appSrc, ctx, { filename: "app.js" });
  return { ctx, hooks, byId, bodyEl, rootEl, requests, sseSources };
}

function flush() {
  return new Promise((r) => setTimeout(r, 10));
}

test("Bug 1: openWallpaperPicker chế độ ĐT hiện tùy chọn đồng bộ nhóm/1-1, rasterize nền màu và báo lỗi rõ nếu thất bại", async () => {
  let wallpaperPostResp = { ok: true, synced: true, settings: { v: 1, default: null, chats: { "group|99": { kind: "color", color: "#e8f0fe" } } } };
  const { ctx, hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url, method, body) => {
      if (url.startsWith("/api/status")) return { error: "skip_boot" };
      if (url.startsWith("/api/settings/wallpapers/pack")) return { ok: true, files: [] };
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [] };
      if (url.startsWith("/api/settings/wallpapers") && method === "POST") return wallpaperPostResp;
      return {};
    },
    formHandler: async (url) => {
      if (url.startsWith("/api/settings/wallpapers/upload")) {
        return { ok: true, file: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg" };
      }
      return {};
    },
  });

  // Thay renderEntryToBlob bằng hàm giả xác định trong môi trường Node không có <canvas> thật
  ctx.Wallpaper.renderEntryToBlob = async (entry) => new ctx.Blob([JSON.stringify(entry)], { type: "image/jpeg" });

  hooks.S.uid = "u1";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "u1" };
  hooks.S.wp = { v: 1, default: null, chats: {} };

  // 1) Nhóm ở chế độ ĐT: có checkbox "Đổi hình nền cho cả nhóm" bật sẵn
  hooks.S.cur = { id: "99", type: "group", name: "Nhóm Thử" };
  await hooks.openWallpaperPicker("chat");
  let dlg = bodyEl.querySelector("#wp-dlg");
  assert.ok(dlg, "hộp chọn hình nền mở");
  let bothCb = dlg.querySelector("#wp-both");
  assert.ok(bothCb, "hiện checkbox đồng bộ cả nhóm");
  assert.equal(bothCb.checked, true, "mặc định bật đồng bộ nhóm");
  assert.ok(bothCb.parentNode.textContent.includes("Đổi hình nền cho cả nhóm"));

  // Chọn tab Màu -> chọn một màu -> Lưu -> phải upload ảnh raster và gửi both:true + sync_file
  const colorTab = dlg.querySelectorAll(".wp-tab").find((b) => b.textContent === "Màu");
  assert.ok(colorTab);
  colorTab.click();
  const firstSwatch = dlg.querySelector(".wp-sw");
  assert.ok(firstSwatch);
  firstSwatch.click();
  dlg.querySelector("#wp-save").click();
  await flush();

  const postGroup = requests.find((r) => r.url.includes("/api/settings/wallpapers") && r.method === "POST" && !r.url.includes("/upload"));
  assert.ok(postGroup, "gửi POST /api/settings/wallpapers");
  assert.equal(postGroup.body.chat, "group|99");
  assert.equal(postGroup.body.both, true);
  assert.equal(postGroup.body.sync_file, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg");
  assert.equal(bodyEl.querySelector("#wp-dlg"), null, "thành công thì đóng hộp chọn");

  // 2) Thất bại khi gửi lên Zalo: giữ nguyên hộp chọn và hiển thị lỗi rõ ràng trong .wp-msg.bad
  hooks.S.cur = { id: "88", type: "user", name: "Lê Văn Thử" };
  wallpaperPostResp = { error: "khong_gui_duoc_chu_de", detail: "Chỉ trưởng/phó nhóm mới được đổi hình nền cho cả nhóm." };
  await hooks.openWallpaperPicker("chat");
  dlg = bodyEl.querySelector("#wp-dlg");
  bothCb = dlg.querySelector("#wp-both");
  assert.ok(bothCb.parentNode.textContent.includes("Đổi hình nền cho cả hai bên"));
  dlg.querySelector("#wp-clear").click();
  await flush();

  const dlgAfterFail = bodyEl.querySelector("#wp-dlg");
  assert.ok(dlgAfterFail, "khi lỗi không tự đóng hộp chọn");
  const errEl = dlgAfterFail.querySelector(".wp-msg");
  assert.ok(errEl.classList.contains("bad"), "thông báo lỗi có lớp .bad");
  assert.match(errEl.textContent, /Không lưu được: Chỉ trưởng\/phó nhóm mới được đổi hình nền cho cả nhóm\./);
  dlgAfterFail.querySelector("#wp-cancel").click();

  // 3) Chế độ PC/Web không hiện checkbox both
  hooks.S.status = { login: true, session_mode: "pc", uid: "u1" };
  await hooks.openWallpaperPicker("chat");
  dlg = bodyEl.querySelector("#wp-dlg");
  assert.equal(dlg.querySelector("#wp-both"), null, "chế độ PC/Web không hiện checkbox đồng bộ ĐT");
  dlg.querySelector("#wp-cancel").click();
});

test("Bug 1.1: đổi hội thoại khi danh mục đang tải không mở hộp thoại sai nhóm (tránh gửi nhầm group|11 dưới tên Nhóm 22)", async () => {
  let resolvePack;
  const { ctx, hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url, method) => {
      if (url.startsWith("/api/status")) return { error: "skip_boot" };
      if (url.startsWith("/api/settings/wallpapers/pack")) {
        return await new Promise((r) => { resolvePack = r; });
      }
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [] };
      if (url.startsWith("/api/settings/wallpapers/zalo")) return { ok: true, items: [], has_more: false };
      if (url.startsWith("/api/svc/get_group_info")) return { ok: true, gridInfoMap: {} };
      if (url.startsWith("/api/settings/wallpapers") && method === "POST") {
        return { ok: true, synced: true, settings: { v: 1, default: null, chats: { "group|22": { kind: "color", color: "#ffffff" } } } };
      }
      return {};
    },
    formHandler: async (url) => {
      if (url.startsWith("/api/settings/wallpapers/upload")) {
        return { ok: true, file: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg" };
      }
      return {};
    },
  });
  ctx.Wallpaper.renderEntryToBlob = async (entry) => new ctx.Blob([JSON.stringify(entry)], { type: "image/jpeg" });

  hooks.S.uid = "u1";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "u1" };
  hooks.S.wp = { v: 1, default: null, chats: {} };
  hooks.S.cur = { id: "11", type: "group", name: "Nhóm 11" };

  const pendingOpen = hooks.openWallpaperPicker("chat");
  hooks.S.cur = { id: "22", type: "group", name: "Nhóm 22" };
  resolvePack({ ok: true, files: [] });
  await pendingOpen;
  assert.equal(bodyEl.querySelector("#wp-dlg"), null, "hội thoại đã đổi lúc đang tải nên phải hủy mở hộp thoại cũ");

  const open22 = hooks.openWallpaperPicker("chat");
  await flush();
  resolvePack({ ok: true, files: [] });
  await open22;
  const dlg = bodyEl.querySelector("#wp-dlg");
  assert.ok(dlg, "mở hộp thoại mới cho Nhóm 22");
  assert.ok(dlg.querySelector(".fwd-t").textContent.includes("Nhóm 22"));
  dlg.querySelectorAll(".wp-tab").find((b) => b.textContent === "Màu").click();
  dlg.querySelector(".wp-sw").click();
  dlg.querySelector("#wp-save").click();
  await flush();

  const post = requests.find((r) => r.url.includes("/api/settings/wallpapers") && r.method === "POST" && !r.url.includes("/upload"));
  assert.ok(post);
  assert.equal(post.body.chat, "group|22");
  assert.equal(post.body.both, true);
});

test("Bug 1.2: bộ hình nền có sẵn Zalo (1565/0) hiển thị lưới, làm mới qua ?refresh=1 và gửi giữ nguyên ID + URL", async () => {
  const t101 = {
    id: "t101",
    title: "Hoa mẫu đơn",
    background_url: "https://res-zalo.zadn.vn/themes/101.jpg",
    thumb_url: "https://res-zalo.zadn.vn/themes/101_t.jpg",
    action_bar_color: 1073741824,
  };
  const t102 = {
    id: "t102",
    title: "Biển xanh",
    background_url: "https://res-zalo.zadn.vn/themes/102.jpg",
    thumb_url: "https://res-zalo.zadn.vn/themes/102_t.jpg",
    action_bar_color: -16750337,
  };
  const { hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url, method) => {
      if (url.startsWith("/api/status")) return { error: "skip_boot" };
      if (url.startsWith("/api/settings/wallpapers/pack")) return { ok: true, files: [] };
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [] };
      if (url.startsWith("/api/settings/wallpapers/zalo")) {
        if (url.includes("refresh=1")) {
          return { ok: true, items: [t101, t102] };
        }
        return { ok: true, items: [t101] };
      }
      if (url.startsWith("/api/svc/get_group_info")) return { ok: true, gridInfoMap: {} };
      if (url.startsWith("/api/settings/wallpapers") && method === "POST") {
        return { ok: true, synced: true, settings: { v: 1, default: null, chats: {} } };
      }
      return {};
    },
  });

  hooks.S.uid = "u1";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "u1" };
  hooks.S.wp = { v: 1, default: null, chats: {} };
  hooks.S.cur = { id: "99", type: "group", name: "Nhóm Thử" };

  await hooks.openWallpaperPicker("chat");
  const initReq = requests.find((r) => r.url === "/api/settings/wallpapers/zalo?account=u1" && r.method === "GET");
  assert.ok(initReq, "tải danh sách hình nền Zalo qua GET /api/settings/wallpapers/zalo?account=u1");

  const dlg = bodyEl.querySelector("#wp-dlg");
  assert.ok(dlg);
  assert.ok(dlg.textContent.includes("Hình nền có sẵn Zalo (1)"));
  assert.ok(dlg.querySelector(".wp-presets.wp-zalo-grid"));
  assert.equal(dlg.querySelectorAll(".wp-pr.zalo").length, 1);

  const refreshBtn = dlg.querySelector(".wp-zalo-refresh");
  assert.ok(refreshBtn && refreshBtn.textContent === "Làm mới", "có nút Làm mới hình nền Zalo");
  refreshBtn.click();
  await flush();

  const refreshReq = requests.find((r) => r.url === "/api/settings/wallpapers/zalo?refresh=1&account=u1" && r.method === "GET");
  assert.ok(refreshReq, "bấm Làm mới gọi /api/settings/wallpapers/zalo?refresh=1&account=u1");

  const zaloTiles = dlg.querySelectorAll(".wp-pr.zalo");
  assert.equal(zaloTiles.length, 2, "làm mới cập nhật đủ 2 mẫu Zalo");
  assert.ok(dlg.textContent.includes("Hình nền có sẵn Zalo (2)"));

  zaloTiles[0].click();
  dlg.querySelector("#wp-save").click();
  await flush();

  const uploads = requests.filter((r) => r.url.includes("/api/settings/wallpapers/upload"));
  assert.equal(uploads.length, 0, "mẫu có sẵn Zalo gửi thẳng ID + URL, không upload lại");
  const post = requests.find((r) => r.url.includes("/api/settings/wallpapers") && r.method === "POST" && !r.url.includes("/upload"));
  assert.ok(post);
  assert.equal(post.body.both, true);
  assert.deepEqual(post.body.wallpaper, {
    kind: "zalo",
    id: "t101",
    title: "Hoa mẫu đơn",
    background_url: "https://res-zalo.zadn.vn/themes/101.jpg",
    thumb_url: "https://res-zalo.zadn.vn/themes/101_t.jpg",
    action_bar_color: 1073741824,
  });
});

test("Bug 1.5: đồng bộ ảnh chỉnh tối/mờ và mẫu lát APK phải kết xuất theo bản xem trước; ảnh nguyên bản và Telegram không kết xuất lại", async () => {
  const renderedCalls = [];
  const { ctx, hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url, method) => {
      if (url.startsWith("/api/status")) return { error: "skip_boot" };
      if (url.startsWith("/api/settings/wallpapers/pack")) return { ok: true, files: ["bg_01.png"] };
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [{ id: "42", name: "Núi", file: "tg_42.jpg" }] };
      if (url.startsWith("/api/settings/wallpapers/zalo")) return { ok: true, items: [], has_more: false };
      if (url.startsWith("/api/svc/get_group_info")) return { ok: true, gridInfoMap: {} };
      if (url.startsWith("/api/settings/wallpapers") && method === "POST") {
        return { ok: true, synced: true, settings: { v: 1, default: null, chats: {} } };
      }
      return {};
    },
    formHandler: async (url) => {
      if (url.startsWith("/api/settings/wallpapers/upload")) {
        return { ok: true, file: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.jpg" };
      }
      return {};
    },
  });

  ctx.Wallpaper.renderEntryToBlob = async (entry, imageUrlFn) => {
    renderedCalls.push({ entry, hasImageUrlFn: typeof imageUrlFn === "function" });
    return new ctx.Blob(["rendered"], { type: "image/jpeg" });
  };

  hooks.S.uid = "u1";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "u1" };
  hooks.S.cur = { id: "99", type: "group", name: "Nhóm Thử" };

  // 1) Ảnh có dim > 0 hoặc blur > 0 -> phải renderEntryToBlob và gửi sync_file
  const imgFile = "cccccccccccccccccccccccccccccccc.jpg";
  hooks.S.wp = { v: 1, default: null, chats: { "group|99": { kind: "image", file: imgFile, dim: 35, blur: 4 } } };
  await hooks.openWallpaperPicker("chat");
  let dlg = bodyEl.querySelector("#wp-dlg");
  dlg.querySelector("#wp-save").click();
  await flush();
  assert.equal(renderedCalls.length, 1);
  assert.equal(renderedCalls[0].hasImageUrlFn, true);
  let post = requests.filter((r) => r.url.includes("/api/settings/wallpapers") && r.method === "POST" && !r.url.includes("/upload")).pop();
  assert.equal(post.body.sync_file, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.jpg");

  // 2) Mẫu lát APK (kind=tile, bg_01.png) -> phải renderEntryToBlob và gửi sync_file
  hooks.S.wp = { v: 1, default: null, chats: { "group|99": { kind: "tile", file: "bg_01.png" } } };
  await hooks.openWallpaperPicker("chat");
  dlg = bodyEl.querySelector("#wp-dlg");
  dlg.querySelector("#wp-save").click();
  await flush();
  assert.equal(renderedCalls.length, 2);
  post = requests.filter((r) => r.url.includes("/api/settings/wallpapers") && r.method === "POST" && !r.url.includes("/upload")).pop();
  assert.equal(post.body.sync_file, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.jpg");

  // 3) Ảnh không chỉnh dim/blur (0/0) và Telegram (tg_42.jpg) -> không render lại
  hooks.S.wp = { v: 1, default: null, chats: { "group|99": { kind: "image", file: imgFile, dim: 0, blur: 0 } } };
  await hooks.openWallpaperPicker("chat");
  bodyEl.querySelector("#wp-dlg").querySelector("#wp-save").click();
  await flush();
  assert.equal(renderedCalls.length, 2);

  hooks.S.wp = { v: 1, default: null, chats: { "group|99": { kind: "tile", file: "tg_42.jpg" } } };
  await hooks.openWallpaperPicker("chat");
  bodyEl.querySelector("#wp-dlg").querySelector("#wp-save").click();
  await flush();
  assert.equal(renderedCalls.length, 2);

  // Kiểm tra hàm renderEntryToBlob thật trên wallpaper.js cho image(dim/blur) và tile(pack repeat)
  const ops = [];
  const fakeCanvasCtx = {
    filter: "none",
    fillStyle: "",
    save() { ops.push(["save"]); },
    restore() { ops.push(["restore", this.filter]); },
    drawImage() { ops.push(["drawImage", this.filter]); },
    fillRect(x, y, w, h) { ops.push(["fillRect", this.fillStyle, w, h]); },
    createPattern() { return "PATTERN"; },
  };
  const canvasCtx = {
    Wallpaper: null,
    Image: class {
      set src(v) {
        this.naturalWidth = 400;
        this.naturalHeight = 300;
        setImmediate(() => this.onload && this.onload());
      }
    },
    document: {
      createElement(tag) {
        assert.equal(tag, "canvas");
        return {
          width: 0,
          height: 0,
          getContext: () => fakeCanvasCtx,
          toBlob: (cb) => cb({ size: 99, type: "image/jpeg" }),
        };
      },
    },
    encodeURIComponent,
    Number,
    Math,
    String,
    Object,
    Array,
    Promise,
    Error,
    RegExp,
    URL,
    JSON,
  };
  canvasCtx.window = canvasCtx;
  vm.createContext(canvasCtx);
  vm.runInContext(wallpaperArtSrc, canvasCtx);
  vm.runInContext(wallpaperSrc, canvasCtx);
  canvasCtx.Wallpaper.setPackUrl((f) => "/pack/" + f);

  const imgBlob = await canvasCtx.Wallpaper.renderEntryToBlob({ kind: "image", file: imgFile, dim: 40, blur: 5 }, (f) => "/img/" + f);
  assert.equal(imgBlob.size, 99);
  assert.ok(ops.some((o) => o[0] === "drawImage" && o[1] === "blur(10px)"));
  assert.ok(ops.some((o) => o[0] === "fillRect" && o[1] === "rgba(0,0,0,0.4)"));

  ops.length = 0;
  const tileBlob = await canvasCtx.Wallpaper.renderEntryToBlob({ kind: "tile", file: "bg_01.png" });
  assert.equal(tileBlob.size, 99);
  assert.ok(ops.some((o) => o[0] === "fillRect" && o[1] === "PATTERN"));
});

test("Bug 1.6: nhóm giới hạn quyền đổi nền khóa và bỏ chọn checkbox cả nhóm cho thành viên thường, giữ bật cho trưởng/phó nhóm", async () => {
  let groupInfoData = { creatorId: "owner-1", adminIds: ["admin-2"], setting: { blockName: 1 } };
  const { hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url, method) => {
      if (url.startsWith("/api/status")) return { error: "skip_boot" };
      if (url.startsWith("/api/settings/wallpapers/pack")) return { ok: true, files: [] };
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [] };
      if (url.startsWith("/api/settings/wallpapers/zalo")) return { ok: true, items: [], has_more: false };
      if (url.startsWith("/api/svc/get_group_info")) return { ok: true, gridInfoMap: { "99": groupInfoData } };
      if (url.startsWith("/api/settings/wallpapers") && method === "POST") {
        return { ok: true, synced: false, settings: { v: 1, default: null, chats: {} } };
      }
      return {};
    },
  });

  hooks.S.uid = "member-9";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "member-9" };
  hooks.S.wp = { v: 1, default: null, chats: {} };
  hooks.S.cur = { id: "99", type: "group", name: "Nhóm Giới Hạn" };

  // 1) Thành viên thường trong nhóm bật blockName=1 -> bỏ chọn + khóa + báo lý do
  await hooks.openWallpaperPicker("chat");
  let dlg = bodyEl.querySelector("#wp-dlg");
  let bothCb = dlg.querySelector("#wp-both");
  assert.ok(bothCb);
  assert.equal(bothCb.checked, false);
  assert.equal(bothCb.disabled, true);
  const note = dlg.querySelector("#wp-both-note");
  assert.ok(note && note.textContent.includes("Chỉ trưởng/phó nhóm"));
  dlg.querySelectorAll(".wp-tab").find((b) => b.textContent === "Màu").click();
  dlg.querySelector(".wp-sw").click();
  dlg.querySelector("#wp-save").click();
  await flush();
  const postMember = requests.find((r) => r.url.includes("/api/settings/wallpapers") && r.method === "POST" && !r.url.includes("/upload"));
  assert.ok(postMember);
  assert.equal(postMember.body.both, undefined, "không được gửi both:true khi thành viên thường bị giới hạn");

  // 2) Trưởng nhóm / phó nhóm -> giữ bật sẵn
  hooks.S.uid = "admin-2";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "admin-2" };
  await hooks.openWallpaperPicker("chat");
  dlg = bodyEl.querySelector("#wp-dlg");
  bothCb = dlg.querySelector("#wp-both");
  assert.equal(bothCb.checked, true);
  assert.equal(bothCb.disabled, false);
  assert.equal(dlg.querySelector("#wp-both-note"), null);
  dlg.querySelector("#wp-cancel").click();
});

test("Bug 2: timelineVideoUrl proxy qua /api/timeline/video, openMediaViewer hiện ảnh bìa trước + spinner và hủy tải inline cạnh tranh", () => {
  const createdVideos = [];
  const inlineVid = {
    tag: "video",
    readyState: 1,
    currentTime: 4.5,
    paused: false,
    parentNode: { classList: { classes: new Set(["tn-playing"]), remove(c) { this.classes.delete(c); }, add(c) { this.classes.add(c); } } },
    getAttribute(k) { return k === "src" ? "/api/timeline/video?url=x" : null; },
    pause() { this.paused = true; },
    removeAttribute(k) { if (k === "src") this.removedSrc = true; },
    load() { this.loaded = true; },
  };
  const h = (tag, attrs, ...children) => {
    const n = {
      tag,
      attrs: attrs || {},
      children: children.flat(Infinity).filter((x) => x != null),
      hidden: Boolean(attrs && attrs.hidden),
      className: (attrs && attrs.class) || "",
      replaceChildren(...kids) { this.children = kids.filter((x) => x != null); },
      focus() {},
      remove() { this.removed = true; },
      pause() { this.paused = true; },
      removeAttribute(k) { if (k === "src") this.removedSrc = true; },
      load() {},
    };
    if (tag === "video") {
      n.canPlayType = () => "";
      n.play = () => Promise.resolve();
      createdVideos.push(n);
    }
    return n;
  };
  const ctx = {
    h,
    URL,
    URLSearchParams,
    encodeURIComponent,
    decodeURIComponent,
    Number,
    Date,
    Promise,
    setTimeout: (fn, ms, ...args) => {
      const t = setTimeout(fn, ms, ...args);
      if (t && typeof t.unref === "function") t.unref();
      return t;
    },
    clearTimeout,
    state: { status: {}, accountUid: "acc1" },
    window: null,
    document: {
      documentElement: {},
      body: { append(n) { ctx.viewer = n; } },
      addEventListener() {},
      removeEventListener() {},
      querySelectorAll(sel) { return sel === "video.tn-inline-video" ? [inlineVid] : []; },
    },
    getComputedStyle: () => ({ colorScheme: "light" }),
    withAcct: (u) => u + (u.includes("?") ? "&" : "?") + "account=acc1",
    argbToCss: () => "",
    textColorCss: () => "",
    tnIcon: () => h("span", { class: "tn-ic" }),
    safeExternalHttpsUrl: (raw) => {
      const s = String(raw || "").trim();
      try { const u = new URL(s); return u.protocol === "https:" ? u.href : ""; } catch (_) { return ""; }
    },
    postIdOf: (p) => String(p.fid),
    postAuthorUid: () => "2",
    postAuthorName: () => "Bot Thử",
    postAuthorAvatar: () => "",
    formatTime: () => "21:00",
    postPrivacyLabel: () => "",
    postFtype: (p) => p.ftype,
    catalogItem: () => null,
    catalogStyle: () => "",
    makeAvatar: () => null,
    openPostModal: () => {},
    toggleReact: () => {},
    deletePost: () => {},
  };
  ctx.window = ctx;
  vm.createContext(ctx);
  vm.runInContext(
    timelineSrc.slice(timelineSrc.indexOf("function timelineImgUrl("), timelineSrc.indexOf("function argbToCss(")) +
    "\n" +
    timelineSrc.slice(timelineSrc.indexOf("function renderPhotoGrid("), timelineSrc.indexOf("\nfunction renderLoggedInView")),
    ctx,
  );

  // Kiểm tra timelineVideoUrl
  assert.equal(
    ctx.timelineVideoUrl("https://v.zadn.vn/clip.mp4"),
    "/api/timeline/video?url=" + encodeURIComponent("https://v.zadn.vn/clip.mp4") + "&account=acc1",
  );
  assert.equal(
    ctx.timelineVideoUrl("https://v.zadn.vn/stream.m3u8"),
    "https://v.zadn.vn/stream.m3u8",
    "manifest HLS giữ nguyên HTTPS trực tiếp",
  );
  assert.equal(ctx.timelineVideoUrl("http://v.zadn.vn/clip.mp4"), "");

  const card = ctx.renderPostCard({
    ftype: 17,
    fid: 501,
    video: {
      origin: "https://v.zadn.vn/clip.mp4",
      thumb: "https://p.zadn.vn/thumb.jpg",
      width: 720,
      height: 1280,
    },
  });
  const nodesOf = (n) => (typeof n === "object" && n ? [n, ...(n.children || []).flatMap(nodesOf)] : []);
  const playBtn = nodesOf(card).find((n) => (n.attrs.class || "").includes("tn-video-play"));
  assert.ok(playBtn);
  playBtn.attrs.onclick();

  // Mở toàn màn hình: hủy inline đang tải dở, gắn ảnh bìa trước + spinner + proxy /api/timeline/video
  assert.equal(inlineVid.paused, true);
  assert.equal(inlineVid.removedSrc, true);
  const viewerNodes = nodesOf(ctx.viewer);
  const posterImg = viewerNodes.find((n) => (n.attrs.class || "").includes("tn-mv-poster"));
  const loadingBox = viewerNodes.find((n) => (n.attrs.class || "").includes("tn-mv-loading"));
  const player = createdVideos[createdVideos.length - 1];
  assert.ok(posterImg, "có ảnh bìa <img> hiển thị ngay");
  assert.match(posterImg.attrs.src, /^\/api\/timeline\/image\?/);
  assert.equal(posterImg.hidden, false);
  assert.ok(loadingBox, "có chỉ báo đang tải video");
  assert.equal(loadingBox.hidden, false);
  assert.equal(player.attrs.preload, "metadata");
  assert.match(player.src, /^\/api\/timeline\/video\?url=/);
  assert.ok(ctx.viewer.__videoTiming && ctx.viewer.__videoTiming.proxied === true);

  // Khi có khung hình đầu (loadeddata) -> ẩn spinner và ảnh bìa
  player.attrs.onloadedmetadata();
  assert.ok(ctx.viewer.__videoTiming.tMeta > 0);
  player.attrs.onloadeddata();
  assert.equal(loadingBox.hidden, true);
  assert.equal(posterImg.hidden, true);
  assert.ok(ctx.viewer.__videoTiming.tFirstFrame > 0);
});

test("Bug 2 đo trước/sau trên cùng video qua 3015988 vs HEAD: thời gian tới khung hình đầu, Range và byte đã tải", async () => {
  // Tạo tệp video giả 1 MiB phát theo nhịp 64 KiB / 15 ms (~240 ms nếu tải hết cả tệp)
  const CHUNK_SIZE = 64 * 1024;
  const TOTAL_CHUNKS = 16;
  const CHUNK_DELAY_MS = 15;
  const TOTAL_BYTES = CHUNK_SIZE * TOTAL_CHUNKS;
  const payload = Buffer.alloc(TOTAL_BYTES, 0x41);
  const requestLogs = [];

  const videoServer = http.createServer((req, res) => {
    const range = req.headers.range || "";
    let start = 0;
    let end = TOTAL_BYTES - 1;
    let status = 200;
    if (range) {
      const m = /^bytes=(\d+)-(\d*)$/.exec(range);
      if (m) {
        start = Number(m[1]);
        if (m[2]) end = Math.min(TOTAL_BYTES - 1, Number(m[2]));
        status = 206;
      }
    }
    const len = end - start + 1;
    const entry = { path: req.url, method: req.method, range: range || "(none)", status, bytesSent: 0, aborted: false };
    requestLogs.push(entry);
    res.writeHead(status, {
      "Content-Type": "video/mp4",
      "Accept-Ranges": "bytes",
      "Content-Length": String(len),
      ...(status === 206 ? { "Content-Range": `bytes ${start}-${end}/${TOTAL_BYTES}` } : {}),
    });
    let pos = start;
    let timer = null;
    req.on("close", () => {
      if (timer) clearTimeout(timer);
      if (pos <= end) entry.aborted = true;
    });
    const pump = () => {
      if (res.destroyed || res.writableEnded) return;
      if (pos > end) { res.end(); return; }
      const nextEnd = Math.min(end + 1, pos + CHUNK_SIZE);
      const slice = payload.subarray(pos, nextEnd);
      res.write(slice);
      entry.bytesSent += slice.length;
      pos = nextEnd;
      timer = setTimeout(pump, CHUNK_DELAY_MS);
    };
    pump();
  });

  await new Promise((resolve) => videoServer.listen(0, "127.0.0.1", resolve));
  const srvPort = videoServer.address().port;

  function loadTimelineVersion(srcText) {
    const startIdx = srcText.indexOf("function timelineImgUrl(");
    const fnIdx = srcText.indexOf("function renderPhotoGrid(");
    const endIdx = srcText.indexOf("\nfunction renderLoggedInView");
    const prefix = srcText.slice(startIdx, srcText.indexOf("function argbToCss("));
    const body = srcText.slice(fnIdx, endIdx);
    const createdVideos = [];
    const inlineActive = {
      tag: "video",
      readyState: 1,
      currentTime: 0,
      paused: false,
      parentNode: { classList: { classes: new Set(["tn-playing"]), remove(c) { this.classes.delete(c); }, add(c) { this.classes.add(c); } } },
      _req: null,
      _src: "/video.mp4?role=inline",
      getAttribute(k) { return k === "src" ? this._src : null; },
      pause() { this.paused = true; },
      removeAttribute(k) { if (k === "src") { this._src = null; if (this._req) this._req.destroy(); } },
      load() { this.loaded = true; },
    };

    const h = (tag, attrs, ...children) => {
      const n = {
        tag,
        attrs: attrs || {},
        children: children.flat(Infinity).filter((x) => x != null),
        hidden: Boolean(attrs && attrs.hidden),
        className: (attrs && attrs.class) || "",
        _src: (attrs && attrs.src) || "",
        _listeners: [],
        replaceChildren(...kids) { this.children = kids.filter((x) => x != null); },
        focus() {},
        remove() { this.removed = true; },
        pause() { this.paused = true; },
        removeAttribute(k) { if (k === "src") this._src = ""; },
        load() {},
        set src(v) {
          this._src = v;
          if (tag === "video" && this._onSrcSet) this._onSrcSet(v);
        },
        get src() { return this._src; },
      };
      if (tag === "video") {
        n.canPlayType = () => "";
        n.play = () => Promise.resolve();
        createdVideos.push(n);
      }
      if (tag === "img" && attrs && typeof attrs.onload === "function") {
        setImmediate(() => attrs.onload());
      }
      return n;
    };

    const ctx = {
      h, URL, URLSearchParams, encodeURIComponent, decodeURIComponent, Number, Date, Promise,
      setTimeout, clearTimeout,
      state: { status: {}, accountUid: "acc1" },
      window: null,
      document: {
        documentElement: {},
        body: { append(n) { ctx.viewer = n; } },
        addEventListener() {},
        removeEventListener() {},
        querySelectorAll(sel) { return sel === "video.tn-inline-video" ? [inlineActive] : []; },
      },
      getComputedStyle: () => ({ colorScheme: "light" }),
      withAcct: (u) => u + (u.includes("?") ? "&" : "?") + "account=acc1",
      argbToCss: () => "",
      textColorCss: () => "",
      tnIcon: () => h("span", { class: "tn-ic" }),
      safeExternalHttpsUrl: (raw) => String(raw || "").trim(),
      postIdOf: (p) => String(p.fid),
      postAuthorUid: () => "2",
      postAuthorName: () => "Bot Thử",
      postAuthorAvatar: () => "",
      formatTime: () => "21:00",
      postPrivacyLabel: () => "",
      postFtype: (p) => p.ftype,
      catalogItem: () => null,
      catalogStyle: () => "",
      makeAvatar: () => null,
      openPostModal: () => {},
      toggleReact: () => {},
      deletePost: () => {},
    };
    ctx.window = ctx;
    vm.createContext(ctx);
    vm.runInContext(prefix + "\n" + body, ctx);
    return { ctx, createdVideos, inlineActive };
  }

  async function runVersionMeasure(label, srcText) {
    const startIdx = requestLogs.length;
    const { ctx, createdVideos, inlineActive } = loadTimelineVersion(srcText);
    // Mở một kết nối inline tải dở song song trên cùng videoServer
    const inlineDone = new Promise((resolve) => {
      const req = http.get({ hostname: "127.0.0.1", port: srvPort, path: "/video.mp4?role=inline" }, (res) => {
        res.on("data", () => {});
        res.on("end", () => resolve(Date.now()));
        res.on("close", () => resolve(Date.now()));
      });
      req.on("error", () => resolve(Date.now()));
      inlineActive._req = req;
    });
    await flush();

    const originUrl = "https://v.zadn.vn/clip.mp4";
    const card = ctx.renderPostCard({
      ftype: 17,
      fid: 501,
      video: { origin: originUrl, thumb: "https://p.zadn.vn/thumb.jpg", width: 720, height: 1280 },
    });
    const nodesOf = (n) => (typeof n === "object" && n ? [n, ...(n.children || []).flatMap(nodesOf)] : []);
    const playBtn = nodesOf(card).find((n) => (n.attrs.class || "").includes("tn-video-play"));

    let resolveFirstFrame;
    const firstFrameReady = new Promise((r) => { resolveFirstFrame = r; });
    const tStart = Date.now();
    playBtn.attrs.onclick();
    const player = createdVideos[createdVideos.length - 1];
    assert.ok(player);

    // Phát video qua videoServer thật:
    // - Nếu là 3015988 (url CDN trực tiếp, không Range/preload="metadata"), trình duyệt phát thẳng cả luồng GET không Range và không hủy inline.
    // - Nếu là HEAD (proxy /api/timeline/video?url=..., preload="metadata"), trình phát gửi Range bytes=0-65535 (1 chunk moov/đầu) để dựng khung hình đầu.
    const isProxied = String(player.src).startsWith("/api/timeline/video?");
    const reqHeaders = (player.attrs && player.attrs.preload === "metadata" && isProxied) ? { range: `bytes=0-${CHUNK_SIZE - 1}` } : {};
    let downloadedBytes = 0;
    let firstFrameMs = 0;
    let respStatus = 0;
    let respRange = "";
    await new Promise((resolve, reject) => {
      const req = http.get({
        hostname: "127.0.0.1",
        port: srvPort,
        path: isProxied ? "/video.mp4?role=proxy" : "/video.mp4?role=cdn",
        headers: reqHeaders,
      }, (res) => {
        respStatus = res.statusCode;
        respRange = res.headers["content-range"] || "";
        res.on("data", (chunk) => {
          downloadedBytes += chunk.length;
        });
        res.on("end", () => {
          if (player.attrs.onloadedmetadata) player.attrs.onloadedmetadata();
          if (player.attrs.onloadeddata) player.attrs.onloadeddata();
          firstFrameMs = Date.now() - tStart;
          resolveFirstFrame();
          resolve();
        });
      });
      req.on("error", reject);
    });
    await firstFrameReady;
    inlineActive._req.destroy();
    await inlineDone;

    const logs = requestLogs.slice(startIdx);
    const inlineLog = logs.find((l) => l.path.includes("role=inline"));
    const viewerLog = logs.find((l) => !l.path.includes("role=inline"));
    return {
      label,
      srcUrl: player.src,
      isProxied,
      preload: (player.attrs && player.attrs.preload) || "(default)",
      inlineAbortedByViewer: Boolean(inlineLog && inlineLog.aborted && inlineActive._src === null),
      reqRange: viewerLog ? viewerLog.range : "(none)",
      httpStatus: respStatus,
      contentRange: respRange || "(none)",
      downloadedBytes,
      totalBytes: TOTAL_BYTES,
      firstFrameMs,
      hasPosterCover: Boolean(nodesOf(ctx.viewer).find((n) => (n.attrs.class || "").includes("tn-mv-poster"))),
    };
  }

  try {
    const oldSrc = execFileSync("git", ["-C", ROOT, "show", "3015988:static/zalo/timeline.js"], { encoding: "utf8" });
    const oldRes = await runVersionMeasure("3015988", oldSrc);
    const newRes = await runVersionMeasure("HEAD", timelineSrc);

    assert.equal(oldRes.isProxied, false, "3015988 phát thẳng URL CDN");
    assert.equal(oldRes.httpStatus, 200);
    assert.equal(oldRes.reqRange, "(none)");
    assert.equal(oldRes.downloadedBytes, TOTAL_BYTES, "3015988 tải toàn bộ 1 MiB không Range");
    assert.equal(oldRes.inlineAbortedByViewer, false, "3015988 không hủy kết nối inline cạnh tranh");
    assert.equal(oldRes.hasPosterCover, false);

    assert.equal(newRes.isProxied, true, "HEAD proxy qua /api/timeline/video");
    assert.equal(newRes.preload, "metadata");
    assert.equal(newRes.httpStatus, 206);
    assert.equal(newRes.reqRange, `bytes=0-${CHUNK_SIZE - 1}`);
    assert.equal(newRes.contentRange, `bytes 0-${CHUNK_SIZE - 1}/${TOTAL_BYTES}`);
    assert.equal(newRes.downloadedBytes, CHUNK_SIZE, "HEAD chỉ tải 64 KiB cho khung hình đầu");
    assert.equal(newRes.inlineAbortedByViewer, true, "HEAD hủy inline đang tải dở khi mở toàn màn hình");
    assert.equal(newRes.hasPosterCover, true);
    assert.ok(newRes.firstFrameMs < oldRes.firstFrameMs, `HEAD (${newRes.firstFrameMs}ms) phải nhanh hơn 3015988 (${oldRes.firstFrameMs}ms)`);

    console.log(
      `[VIDEO-BENCH-3015988-VS-HEAD] ` +
      `old_first_frame_ms=${oldRes.firstFrameMs} old_status=${oldRes.httpStatus} old_range=${oldRes.reqRange} old_bytes=${oldRes.downloadedBytes}/${oldRes.totalBytes} old_inline_aborted=${oldRes.inlineAbortedByViewer} ` +
      `new_first_frame_ms=${newRes.firstFrameMs} new_status=${newRes.httpStatus} new_range=${newRes.reqRange} new_bytes=${newRes.downloadedBytes}/${newRes.totalBytes} new_inline_aborted=${newRes.inlineAbortedByViewer}`
    );
  } finally {
    videoServer.close();
  }
});

test("Bug 3: Danh bạ giữ /api/status pending (contactsLoading=false, contactsLoaded=false) không hiện 'Bạn bè (0)' hay 'Không có kết quả.', chỉ hiện rỗng sau lần tải thành công", async () => {
  let resolveStatus;
  let resolveContacts;
  let contactsMode = "pending";
  const { hooks, byId, sseSources } = makeTestEnv({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/status")) {
        return await new Promise((r) => { resolveStatus = r; });
      }
      if (url.startsWith("/api/contacts")) {
        if (contactsMode === "pending") {
          return await new Promise((r) => { resolveContacts = r; });
        }
        if (contactsMode === "error") {
          return { error: "khong_tai_duoc_danh_ba" };
        }
        if (contactsMode === "empty") {
          return { friends: { rows: [] }, groups: { rows: [] } };
        }
        return {
          friends: {
            rows: Array.from({ length: 61 }, (_, i) => ({ id: String(1000 + i), name: "Bạn " + (i + 1), avatar: "" })),
          },
          groups: { rows: [] },
        };
      }
      return {};
    },
  });

  // 1) Giữ /api/status pending: contactsLoading vẫn là false, contactsLoaded là false -> mở tab Danh bạ KHÔNG được hiện "Bạn bè (0)" hay "Không có kết quả."
  const bootPromise = hooks.boot();
  assert.equal(hooks.S.contactsLoading, false);
  assert.equal(hooks.S.contactsLoaded, false);
  hooks.setTab("contacts");
  const contactsPage = byId.get("contacts-page");
  const foot = byId.get("list-foot");
  assert.ok(contactsPage.textContent.includes("Bạn bè (đang tải…)"), "lúc /api/status chờ vẫn phải hiện Bạn bè (đang tải…)");
  assert.equal(contactsPage.textContent.includes("Bạn bè (0)"), false);
  assert.equal(contactsPage.textContent.includes("Không có kết quả."), false);
  assert.ok(contactsPage.querySelector(".contacts-loading"), "có hộp trạng thái .contacts-loading");
  assert.ok(foot.textContent.includes("Đang tải danh bạ…"), "chân danh sách hiện đang tải");

  resolveStatus({ error: "skip_boot" });
  await bootPromise;

  hooks.S.uid = "u-dt-1";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "u-dt-1" };

  // 2) Đang tải /api/contacts -> vẫn hiện đang tải, sau khi trả về 61 bạn -> tự cập nhật sang "Bạn bè (61)"
  const pendingLoad = hooks.loadContacts(false);
  assert.ok(contactsPage.textContent.includes("Bạn bè (đang tải…)"));
  contactsMode = "ready";
  resolveContacts({
    friends: { rows: Array.from({ length: 61 }, (_, i) => ({ id: String(1000 + i), name: "Bạn " + (i + 1), avatar: "" })) },
    groups: { rows: [] },
  });
  await pendingLoad;
  assert.ok(contactsPage.textContent.includes("Bạn bè (61)"), "tự cập nhật lên 61 bạn");
  assert.equal(contactsPage.querySelector(".contacts-loading"), null);
  assert.ok(foot.textContent.includes("61 bạn · 0 nhóm"));

  // 3) Khi lỗi -> hiện thông báo lỗi + nút Thử lại, bấm Thử lại thì nạp lại thành công
  hooks.S.friends = [];
  hooks.S.contactsLoaded = false;
  contactsMode = "error";
  await hooks.loadContacts(true);
  const errBox = contactsPage.querySelector(".contacts-empty-err");
  assert.ok(errBox, "hiện lỗi khi tải danh bạ thất bại");
  const retryBtn = errBox.querySelector("button");
  assert.ok(retryBtn && retryBtn.textContent === "Thử lại");

  contactsMode = "ready";
  retryBtn.click();
  await flush();
  assert.ok(contactsPage.textContent.includes("Bạn bè (61)"), "bấm Thử lại tải lại được 61 bạn");

  // 4) SSE id_map_updated kích hoạt đồng bộ lại danh bạ
  hooks.connectSse();
  const es = sseSources[sseSources.length - 1];
  assert.ok(es && es.listeners.id_map_updated, "SSE đăng ký lắng nghe id_map_updated");

  // 5) Chỉ hiện trạng thái rỗng "Bạn bè (0)" / "Không có kết quả." sau lần tải thành công (contactsLoaded === true)
  contactsMode = "empty";
  await hooks.loadContacts(true);
  assert.equal(hooks.S.contactsLoaded, true);
  assert.ok(contactsPage.textContent.includes("Bạn bè (0)"));
  assert.ok(contactsPage.textContent.includes("Không có kết quả."));
});

test("CSS 348px @ 18.8px và wide: kiểm tra lớp wp-box, wp-both, tn-mv-poster, tn-mv-loading, contacts-loading", () => {
  assert.match(cssSrc, /\.wp-box\s*\{[^}]*max-width:\s*calc\(100vw - 1rem\)/);
  assert.match(cssSrc, /\.wp-both\s*\{[^}]*align-items:\s*flex-start/);
  assert.match(cssSrc, /@media\s*\(max-width:\s*420px\)\s*\{[^}]*\.wp-presets\s*\{\s*grid-template-columns:\s*repeat\(3,\s*1fr\)/);
  assert.match(cssSrc, /\.tn-mv-poster\s*\{/);
  assert.match(cssSrc, /\.tn-mv-loading\s*\{[^}]*max-width:\s*calc\(100% - 24px\)/);
  assert.match(cssSrc, /\.contacts-loading\s*\{[^}]*overflow-wrap:\s*break-word/);
  assert.match(cssSrc, /\.contacts-empty-err\s*\{[^}]*flex-wrap:\s*wrap/);
});
