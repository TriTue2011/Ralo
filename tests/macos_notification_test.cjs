"use strict";

// P3-5 (RALO-TRIEN-KHAI-1-14): thông báo hệ thống + badge Dock + tự khởi động.
// Kiểm hành vi webui: notifyIncoming gửi IPC notify_message trên app macOS
// (thay vì Notification trình duyệt), renderBadges đẩy badge Dock khi số
// chưa đọc đổi, setNotifyPref xin quyền native, Cài đặt có checkbox tự khởi
// động chỉ trên macOS.

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");

function makeEl(id, tag = "div") {
  let text = "";
  const attrs = Object.create(null);
  const cssVars = Object.create(null);
  const el = {
    id: id || "",
    nodeType: tag === "#fragment" ? 11 : 1,
    tagName: tag.toUpperCase(),
    style: {
      cssText: "",
      setProperty(k, v) { cssVars[k] = String(v); },
      getPropertyValue(k) { return cssVars[k] || ""; },
      removeProperty(k) { delete cssVars[k]; },
    },
    dataset: {},
    children: [],
    listeners: {},
    firstChild: null,
    parentElement: null,
    parentNode: null,
    value: "",
    checked: false,
    disabled: false,
    hidden: false,
    selected: false,
    open: false,
    _classSet: new Set(),
    get className() { return [...this._classSet].join(" "); },
    set className(v) { this._classSet = new Set(String(v || "").split(/\s+/).filter(Boolean)); },
    src: "",
    href: "",
    type: "",
    title: "",
    muted: false,
    classList: {
      add(...xs) { xs.forEach((x) => x && el._classSet.add(x)); },
      remove(...xs) { xs.forEach((x) => x && el._classSet.delete(x)); },
      toggle(x, f) {
        if (f === undefined) { if (el._classSet.has(x)) el._classSet.delete(x); else el._classSet.add(x); }
        else if (f) el._classSet.add(x);
        else el._classSet.delete(x);
        return el._classSet.has(x);
      },
      contains(x) { return el._classSet.has(x); },
    },
    addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
    removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
    dispatchEvent(ev) {
      const event = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, ev);
      for (const fn of [...(this.listeners[event.type] || [])]) fn.call(el, event);
      return event;
    },
    appendChild(c) {
      if (!c) return c;
      if (c.nodeType === 11) {
        for (const ch of c.children) { ch.parentNode = this; ch.parentElement = this; }
        this.children.push(...c.children);
        c.children = [];
        this.firstChild = this.children[0] || null;
        return c;
      }
      if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
      this.children.push(c);
      this.firstChild = this.children[0] || null;
      return c;
    },
    insertBefore(c, ref) {
      if (!c) return c;
      if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
      if (ref) {
        const idx = this.children.indexOf(ref);
        if (idx >= 0) this.children.splice(idx, 0, c);
        else this.children.push(c);
      } else {
        this.children.unshift(c);
      }
      this.firstChild = this.children[0] || null;
      return c;
    },
    append(...cs) {
      for (const c of cs.flat()) {
        if (c === null || c === undefined || c === false) continue;
        this.appendChild(typeof c === "object" ? c : document.createTextNode(c));
      }
    },
    replaceChildren(...cs) {
      for (const ch of this.children) { if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; } }
      this.children = [];
      this.firstChild = null;
      this.append(...cs);
    },
    remove() {
      if (this.parentNode && Array.isArray(this.parentNode.children)) {
        this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
        this.parentNode.firstChild = this.parentNode.children[0] || null;
      }
      this.parentNode = null;
      this.parentElement = null;
    },
    removeChild(c) {
      this.children = this.children.filter((x) => x !== c);
      this.firstChild = this.children[0] || null;
      if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
      return c;
    },
    focus() {},
    blur() {},
    click() { this.dispatchEvent({ type: "click" }); },
    setAttribute(k, v) {
      if (k === "id") this.id = String(v);
      else if (k === "class") this.className = String(v);
      else if (k === "src") this.src = String(v);
      attrs[k] = String(v);
    },
    getAttribute(k) { return k in attrs ? attrs[k] : null; },
    hasAttribute(k) { return k in attrs; },
    removeAttribute(k) {
      delete attrs[k];
      if (k === "src") this.src = "";
    },
    querySelector() { return null; },
    querySelectorAll() { return []; },
    get textContent() {
      if (this.children.length) return this.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
      return text;
    },
    set textContent(v) {
      const s = String(v ?? "");
      text = s;
      this.children = s ? [{ nodeType: 3, nodeValue: s, textContent: s }] : [];
      this.firstChild = this.children[0] || null;
    },
  };
  return el;
}

function createNotifyHarness(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  const timers = [];
  const intervals = [];
  const fetchCalls = [];
  const ipcMessages = [];
  const notifications = [];
  let nowMs = opts.startNowMs ?? 1_700_000_000_000;

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const ensureEl = (id, tag = "div") => {
    const el = makeEl(id, tag);
    elements.set(id, el);
    body.appendChild(el);
    return el;
  };
  for (const id of [
    "app", "mainpane", "pane-chat", "msgs", "msg-in", "q", "list", "list-foot", "chips", "info",
    "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog",
    "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload",
    "chat-back", "me-btn", "qr", "qr-choose", "qr-scan", "qr-status",
    "qr-slot", "qr-again", "qr-back", "qr-switch", "stickers", "emoji", "callcard", "vidwin",
    "dot-chats", "dot-watch", "dot-calls", "toast", "chat-notice", "chat-av", "chat-name", "chat-sub",
    "selbar", "file-in", "img-in", "contacts-page", "contacts-title", "set-page", "pane-settings",
    "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub",
  ]) {
    const el = ensureEl(id);
    if (id === "pane-chat") {
      const head = makeEl("", "div");
      head.className = "head";
      head.append(makeEl("", "div"));
      el.append(head);
    }
    if (id === "pane-settings") {
      const hn = makeEl("", "div");
      hn.className = "head-name";
      el.append(hn);
    }
    if (id === "mainpane") {
      const comp = makeEl("composer", "div");
      const ci = makeEl("", "div");
      ci.className = "cinput";
      comp.append(ci);
      el.append(comp);
    }
  }
  const qWrap1 = makeEl("", "div");
  const qWrap2 = makeEl("", "div");
  qWrap2.appendChild(elements.get("q"));
  qWrap1.appendChild(qWrap2);
  body.appendChild(qWrap1);

  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return String(node.className || "").split(/\s+/).includes(sel.slice(1));
    return String(node.tagName || "").toLowerCase() === sel.toLowerCase();
  };
  const findAll = (root, sel, out = []) => {
    const parts = String(sel || "").trim().split(/\s+/);
    if (parts.length > 1) {
      const firstMatches = findAll(root, parts[0]);
      const rest = parts.slice(1).join(" ");
      for (const m of firstMatches) findAll(m, rest, out);
      return out;
    }
    for (const c of root?.children || []) {
      if (matchesSelector(c, sel)) out.push(c);
      findAll(c, sel, out);
    }
    return out;
  };
  const findOne = (root, sel) => findAll(root, sel)[0] || null;

  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    title: "Ralo",
    getElementById: (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createElement(tag) { return makeEl("", tag); },
    addEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      list.push({ fn, cap: !!cap });
      docListeners.set(t, list);
    },
    removeEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      docListeners.set(t, list.filter((x) => x.fn !== fn || x.cap !== !!cap));
    },
    dispatchEvent(ev) {
      const event = Object.assign({ target: body, preventDefault() {}, stopPropagation() {} }, ev);
      for (const x of [...(docListeners.get(event.type) || [])]) x.fn.call(document, event);
      return event;
    },
  };

  class FakeBlob {
    constructor(parts = [], options = {}) {
      const bufs = parts.map((p) => (p instanceof Uint8Array ? Buffer.from(p) : Buffer.from(String(p))));
      this._buf = Buffer.concat(bufs);
      this.size = this._buf.length;
      this.type = options.type || "";
    }
    async arrayBuffer() {
      return this._buf.buffer.slice(this._buf.byteOffset, this._buf.byteOffset + this._buf.byteLength);
    }
  }

  class FakeDate extends Date {
    constructor(...args) {
      super(...(args.length ? args : [nowMs]));
    }
    static now() { return nowMs; }
  }

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; }
    addEventListener() {}
    close() {}
  }

  class FakeAudioContext {
    constructor() { this.sampleRate = 16000; this.state = "running"; this.destination = {}; }
    async resume() {}
    async close() {}
    createGain() { return { connect() {}, gain: { value: 0 } }; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
  }

  const storage = new Map();
  let hook = null;

  const fetch = async (url, init = {}) => {
    const u = String(url);
    const base = u.split("?")[0];
    fetchCalls.push({ url: u, base, method: init.method || "GET", headers: init.headers || {}, body: init.body });
    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => (opts.appStatus || { logged_in: true, desktop: "macos" }) };
    if (base === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true, uid: "1001" }) };
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ threads: [] }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    if (base === "/api/desktop/devices") return { ok: true, status: 200, json: async () => ({ ok: true, devices: { mic: [], cam: [], spk: [] } }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  class FakeNotification {
    static permission = opts.notificationPermission ?? "granted";
    static async requestPermission() { return FakeNotification.permission; }
    constructor(title, options) {
      this.title = title;
      this.options = options || {};
      this.onclick = null;
      notifications.push(this);
    }
    close() {}
  }

  const sandbox = {
    console: { ...console, warn() {}, debug() {}, log() {} },
    Math, Date: FakeDate, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    Int16Array, Float32Array, Uint8Array, ArrayBuffer, URLSearchParams, Intl, Buffer,
    Blob: FakeBlob,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    atob: (b64) => Buffer.from(b64, "base64").toString("binary"),
    btoa: (bin) => Buffer.from(bin, "binary").toString("base64"),
    AbortController: class { constructor() { this.signal = {}; this.aborted = false; } abort() { this.aborted = true; } },
    setTimeout: (fn, ms) => { const item = { id: timers.length + 1, fn, ms, cleared: false }; timers.push(item); return item.id; },
    clearTimeout: (id) => { const item = timers.find((x) => x.id === id); if (item) item.cleared = true; },
    setInterval: (fn, ms) => { const item = { id: intervals.length + 1, fn, ms, cleared: false }; intervals.push(item); return item.id; },
    clearInterval: (id) => { const item = intervals.find((x) => x.id === id); if (item) item.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: opts.isSecureContext ?? true,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
    document,
    navigator: {
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => { throw new Error("no media in harness"); },
      },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    ipc: opts.ipc === null ? null : {
      postMessage(msg) { ipcMessages.push(JSON.parse(String(msg))); },
    },
    Notification: FakeNotification,
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:", host: "127.0.0.1:8080", reload() {} },
    history: { replaceState() {}, pushState() {} },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    Image: class { set src(v) { this._src = v; } get src() { return this._src || ""; } },
    fetch,
    performance: { now: () => nowMs },
    window: null,
    self: null,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };

  const code = fs.readFileSync(APP_JS_PATH, "utf8");
  vm.runInNewContext(code, sandbox, { filename: "static/zalo/app.js" });

  return {
    hook,
    sandbox,
    document,
    ipcMessages,
    notifications,
    fetchCalls,
    localStorage: sandbox.localStorage,
  };
}

function findById(root, id) {
  if (!root || typeof root !== "object") return null;
  if (root.id === id) return root;
  for (const c of root.children || []) {
    const found = findById(c, id);
    if (found) return found;
  }
  return null;
}

const TEST_CONV = { thread_id: "1", thread_type: "user", name: "An" };

describe("macOS notifications / badge / autostart (P3-5)", () => {
  it("1. notifyIncoming trên app macOS gửi IPC notify_message, không dùng Notification trình duyệt", () => {
    const env = createNotifyHarness();
    const { hook } = env;
    hook.S.desktop = "macos";
    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = true;
    hook.notifyIncoming(TEST_CONV, { text: "Chào bạn" }, "message", "m1");
    assert.equal(env.ipcMessages.length, 1);
    assert.deepEqual(env.ipcMessages[0], {
      type: "notify_message",
      title: "An",
      body: "Chào bạn",
      tag: "message|m1",
    });
    assert.equal(env.notifications.length, 0, "app macOS không được tạo Notification trình duyệt");
  });

  it("2. notifyIncoming không gửi gì khi tab đang xem hoặc khi chưa bật thông báo", () => {
    const env = createNotifyHarness();
    const { hook } = env;
    hook.S.desktop = "macos";
    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = false;
    hook.notifyIncoming(TEST_CONV, { text: "Chào" }, "message", "m1");
    assert.equal(env.ipcMessages.length, 0, "tab đang xem thì không thông báo");

    env.document.hidden = true;
    env.localStorage.setItem("zalo-notify", "0");
    hook.notifyIncoming(TEST_CONV, { text: "Chào" }, "message", "m1");
    assert.equal(env.ipcMessages.length, 0, "chưa bật thông báo thì không gửi");
    assert.equal(env.notifications.length, 0);
  });

  it("3. notifyIncoming trên trình duyệt vẫn dùng Notification, không gửi IPC", () => {
    const env = createNotifyHarness({ ipc: null });
    const { hook } = env;
    hook.S.desktop = "";
    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = true;
    hook.notifyIncoming(TEST_CONV, { text: "Chào bạn" }, "message", "m2");
    assert.equal(env.ipcMessages.length, 0);
    assert.equal(env.notifications.length, 1);
    assert.equal(env.notifications[0].title, "An");
    assert.equal(env.notifications[0].options.body, "Chào bạn");
    assert.equal(env.notifications[0].options.tag, "message|m2");
  });

  it("4. renderBadges trên app macOS đẩy badge Dock khi số chưa đọc đổi, không gửi lặp", () => {
    const env = createNotifyHarness();
    const { hook } = env;
    hook.S.desktop = "macos";
    hook.S.conv = { a: { unread: 2 }, b: { unread: 1 } };
    hook.renderBadges();
    assert.equal(env.document.title, "(3) Ralo");
    assert.deepEqual(env.ipcMessages, [{ type: "set_notification_badge", count: 3 }]);

    hook.renderBadges();
    assert.equal(env.ipcMessages.length, 1, "cùng số chưa đọc thì không gửi lại IPC");

    hook.S.conv = { a: { unread: 0 }, b: { unread: 0 } };
    hook.renderBadges();
    assert.equal(env.document.title, "Ralo");
    assert.deepEqual(env.ipcMessages[1], { type: "set_notification_badge", count: 0 });
  });

  it("5. renderBadges trên trình duyệt không gửi IPC badge", () => {
    const env = createNotifyHarness({ ipc: null });
    const { hook } = env;
    hook.S.desktop = "";
    hook.S.conv = { a: { unread: 5 } };
    hook.renderBadges();
    assert.equal(env.ipcMessages.length, 0);
    assert.equal(env.document.title, "(5) Ralo");
  });

  it("6. setNotifyPref trên app macOS lưu cờ + xin quyền native, không hỏi Notification trình duyệt", async () => {
    const env = createNotifyHarness();
    const { hook } = env;
    hook.S.desktop = "macos";
    const ok = await hook.setNotifyPref(true);
    assert.equal(ok, true);
    assert.equal(env.localStorage.getItem("zalo-notify"), "1");
    assert.deepEqual(env.ipcMessages, [{ type: "request_notification_permission" }]);

    const off = await hook.setNotifyPref(false);
    assert.equal(off, false);
    assert.equal(env.localStorage.getItem("zalo-notify"), "0");
    assert.equal(env.ipcMessages.length, 1, "tắt thì không gửi thêm IPC");
  });

  it("7. setNotifyPref trên trình duyệt vẫn dùng Notification.requestPermission, không gửi IPC", async () => {
    const env = createNotifyHarness({ ipc: null });
    const { hook } = env;
    hook.S.desktop = "";
    const ok = await hook.setNotifyPref(true);
    assert.equal(ok, true);
    assert.equal(env.localStorage.getItem("zalo-notify"), "1");
    assert.equal(env.ipcMessages.length, 0);
  });

  it("8. Cài đặt trên app macOS có checkbox tự khởi động; bật lên gửi IPC set_autostart", async () => {
    const env = createNotifyHarness();
    const { hook } = env;
    hook.S.desktop = "macos";
    const ui = await hook.setUi();
    const box = findById(ui, "set-autostart");
    assert.ok(box, "thiếu checkbox #set-autostart trên app macOS");
    assert.equal(box.checked, false, "mặc định chưa bật tự khởi động");
    const notifyBox = findById(ui, "set-notify");
    assert.ok(notifyBox, "thiếu checkbox #set-notify trên app macOS");

    box.checked = true;
    box.dispatchEvent({ type: "change" });
    assert.equal(env.localStorage.getItem("zalo-autostart"), "1");
    assert.deepEqual(env.ipcMessages, [{ type: "set_autostart", enabled: true }]);
  });

  it("9. Cài đặt trên trình duyệt không có checkbox tự khởi động", async () => {
    const env = createNotifyHarness({ ipc: null });
    const { hook } = env;
    hook.S.desktop = "";
    const ui = await hook.setUi();
    assert.equal(findById(ui, "set-autostart"), null, "trình duyệt không được có #set-autostart");
    assert.ok(findById(ui, "set-notify"), "trình duyệt vẫn có #set-notify");
  });
});
