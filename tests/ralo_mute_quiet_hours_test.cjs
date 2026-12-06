"use strict";

// Kiểm thử TDD: Tắt tiếng hội thoại (per-conversation mute) + Giờ yên tĩnh (Quiet Hours).
// Bao gồm ca tái hiện ĐỎ trên app.js chưa sửa và bộ kiểm thử đầy đủ cho hành vi đúng.

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const APP_JS_PATH = path.join(__dirname, "..", "static", "zalo", "app.js");

function parseSimpleSelector(part) {
  const tokens = [];
  const s = String(part || "").trim();
  const re = /(#[A-Za-z0-9_-]+|\.[A-Za-z0-9_-]+|\[[A-Za-z0-9_-]+(?:="[^"]*"|='[^']*')?\]|[A-Za-z0-9_-]+)/g;
  let m;
  while ((m = re.exec(s))) tokens.push(m[1]);
  return tokens;
}

function matchesSimple(node, part) {
  if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
  const tokens = parseSimpleSelector(part);
  if (!tokens.length) return false;
  for (const tok of tokens) {
    if (tok.startsWith("#")) {
      if (node.id !== tok.slice(1)) return false;
    } else if (tok.startsWith(".")) {
      const cls = tok.slice(1);
      if (!String(node.className || "").split(/\s+/).includes(cls)) return false;
    } else if (tok.startsWith("[")) {
      const inner = tok.slice(1, -1);
      const eq = inner.indexOf("=");
      if (eq < 0) {
        if (!node.hasAttribute || !node.hasAttribute(inner)) return false;
      } else {
        const attr = inner.slice(0, eq);
        const rawVal = inner.slice(eq + 1).replace(/^['"]|['"]$/g, "");
        if (!node.getAttribute || node.getAttribute(attr) !== rawVal) return false;
      }
    } else {
      if (String(node.tagName || "").toLowerCase() !== tok.toLowerCase()) return false;
    }
  }
  return true;
}

function queryInRoot(root, selector) {
  const out = [];
  const seen = new Set();
  for (const branch of String(selector || "").split(",")) {
    const sel = branch.trim();
    if (!sel) continue;
    if (sel.startsWith(":scope >")) {
      const sub = sel.slice(":scope >".length).trim();
      for (const c of root?.children || []) {
        if (matchesSimple(c, sub) && !seen.has(c)) {
          seen.add(c);
          out.push(c);
        }
      }
      continue;
    }
    const parts = sel.split(/\s+/).filter(Boolean);
    const collect = (node, idx) => {
      for (const c of node?.children || []) {
        if (matchesSimple(c, parts[idx])) {
          if (idx === parts.length - 1) {
            if (!seen.has(c)) { seen.add(c); out.push(c); }
          } else {
            collect(c, idx + 1);
          }
        }
        collect(c, idx);
      }
    };
    if (parts.length) collect(root, 0);
  }
  return out;
}

function makeEl(id, tag = "div") {
  let text = "";
  let html = "";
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
        if (f === undefined) {
          if (el._classSet.has(x)) el._classSet.delete(x);
          else el._classSet.add(x);
        } else if (f) el._classSet.add(x);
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
        this.appendChild(typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) });
      }
    },
    replaceChildren(...cs) {
      for (const ch of this.children) {
        if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; }
      }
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
    contains(other) {
      if (!other) return false;
      if (other === this) return true;
      for (const c of this.children || []) {
        if (c === other || (c.contains && c.contains(other))) return true;
      }
      return false;
    },
    closest(sel) {
      let cur = this;
      while (cur) {
        if (matchesSimple(cur, sel)) return cur;
        cur = cur.parentElement || cur.parentNode || null;
      }
      return null;
    },
    setAttribute(k, v) {
      const sv = String(v);
      if (k === "id") this.id = sv;
      else if (k === "class") this.className = sv;
      else if (k === "src") this.src = sv;
      else if (k === "type") this.type = sv;
      else if (k === "value") this.value = sv;
      else if (k === "checked") this.checked = true;
      else if (k === "disabled") this.disabled = true;
      else if (k === "hidden") this.hidden = true;
      else if (k === "title") this.title = sv;
      if (k.startsWith("data-")) {
        const dk = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        this.dataset[dk] = sv;
      }
      attrs[k] = sv;
    },
    getAttribute(k) { return k in attrs ? attrs[k] : null; },
    hasAttribute(k) { return k in attrs; },
    removeAttribute(k) {
      delete attrs[k];
      if (k === "src") this.src = "";
      else if (k === "checked") this.checked = false;
      else if (k === "disabled") this.disabled = false;
      else if (k === "hidden") this.hidden = false;
    },
    querySelector(sel) { return queryInRoot(this, sel)[0] || null; },
    querySelectorAll(sel) { return queryInRoot(this, sel); },
    get innerHTML() { return html; },
    set innerHTML(v) {
      html = String(v ?? "");
      if (html === "") { this.children = []; this.firstChild = null; }
    },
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

function findNode(root, predicate) {
  if (!root || typeof root !== "object") return null;
  if (predicate(root)) return root;
  for (const c of root.children || []) {
    const hit = findNode(c, predicate);
    if (hit) return hit;
  }
  return null;
}

function findById(root, id) {
  return findNode(root, (n) => n.id === id);
}

function mutesCount(mutes) {
  if (!mutes) return 0;
  if (mutes instanceof Map || mutes instanceof Set) return mutes.size;
  if (typeof mutes === "object") return Object.keys(mutes).length;
  return 0;
}

function flushAsync() {
  return new Promise((resolve) => setImmediate(resolve));
}

function createHarness(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  const timers = [];
  const intervals = [];
  const fetchCalls = [];
  const svcCalls = [];
  const ipcMessages = [];
  const notifications = [];
  const oscillators = [];
  let nowMs = opts.startNowMs ?? 1_700_000_000_000;
  let currentUid = String(opts.uid ?? "1001");
  let currentDesktop = opts.desktop ?? "";
  let muteResponse = opts.muteData ?? { chatEntries: [], groupChatEntries: [] };
  let callsResponse = opts.callsData ?? { calls: [], active: null };

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const ensureEl = (id, tag = "div") => {
    const el = makeEl(id, tag);
    elements.set(id, el);
    body.appendChild(el);
    return el;
  };
  for (const id of [
    "app", "mainpane", "pane-chat", "pane-empty", "msgs", "msg-in", "q", "list", "list-foot", "chips", "info",
    "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog",
    "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload",
    "chat-back", "me-btn", "qr", "qr-choose", "qr-scan", "qr-status",
    "qr-slot", "qr-again", "qr-back", "qr-switch", "stickers", "emoji", "mentions", "callcard", "vidwin",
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

  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    title: "Ralo",
    getElementById: (id) => findById(body, String(id)) || elements.get(String(id)) || null,
    querySelector: (sel) => queryInRoot(body, sel)[0] || null,
    querySelectorAll: (sel) => queryInRoot(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createElement: (tag) => makeEl("", tag),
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
    constructor() {
      this.sampleRate = 16000;
      this.currentTime = 0;
      this.state = "running";
      this.destination = {};
    }
    async resume() {}
    async close() {}
    createGain() { return { connect() {}, gain: { value: 0 } }; }
    createOscillator() {
      const osc = {
        frequency: { value: 0 },
        started: false,
        stoppedAt: null,
        connect() {},
        start() { this.started = true; oscillators.push(this); },
        stop(t) { this.stoppedAt = t; },
      };
      return osc;
    }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
  }

  const storage = new Map();
  if (opts.storage) {
    for (const [k, v] of Object.entries(opts.storage)) storage.set(k, String(v));
  }
  let hook = null;

  const fetch = async (url, init = {}) => {
    const u = String(url);
    const base = u.split("?")[0];
    const parsedBody = typeof init.body === "string" ? (() => { try { return JSON.parse(init.body); } catch { return init.body; } })() : init.body;
    fetchCalls.push({ url: u, base, method: init.method || "GET", headers: init.headers || {}, body: parsedBody });
    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => (opts.appStatus || { logged_in: true, desktop: currentDesktop }) };
    if (base === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true, uid: currentUid }) };
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ threads: opts.threads || [] }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => callsResponse };
    if (base === "/api/desktop/devices") return { ok: true, status: 200, json: async () => ({ ok: true, devices: { mic: [], cam: [], spk: [] } }) };
    if (base === "/api/settings/theme_sync") return { ok: true, status: 200, json: async () => ({ ok: true, enabled: true }) };
    if (base === "/api/settings/appearance") return { ok: true, status: 200, json: async () => ({ ok: true, settings: {} }) };
    if (base === "/api/settings/wallpapers") return { ok: true, status: 200, json: async () => ({ ok: true, settings: {} }) };
    if (base.startsWith("/api/svc/")) {
      const action = base.slice("/api/svc/".length);
      svcCalls.push({ action, body: parsedBody || {} });
      if (action === "get_mute") return { ok: true, status: 200, json: async () => ({ ok: true, data: muteResponse }) };
      if (action === "set_mute") return { ok: true, status: 200, json: async () => ({ ok: true, data: { ok: true } }) };
      if (action === "get_group_info") return { ok: true, status: 200, json: async () => ({ ok: true, data: { gridInfoMap: {} } }) };
      if (action === "get_hidden_conversations") return { ok: true, status: 200, json: async () => ({ ok: true, data: { threads: [] } }) };
      if (action === "get_block_list") return { ok: true, status: 200, json: async () => ({ ok: true, data: { profiles: [] } }) };
      if (action === "get_pin_conversations") return { ok: true, status: 200, json: async () => ({ ok: true, data: { conversations: [] } }) };
      if (action === "get_list_board") return { ok: true, status: 200, json: async () => ({ ok: true, data: { items: [] } }) };
      if (action === "get_group_link") return { ok: true, status: 200, json: async () => ({ ok: true, data: { enabled: 0 } }) };
      if (action === "get_my_profile") return { ok: true, status: 200, json: async () => ({ ok: true, data: { profile: { displayName: "Tôi" } } }) };
      return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
    }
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
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:", host: "127.0.0.1:8080", reload() {}, hash: "" },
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

  // Mặc định kích hoạt thao tác người dùng để beep() hoạt động thật nếu không bị chặn.
  if (opts.userGesture !== false) document.dispatchEvent({ type: "click" });
  hook.S.uid = currentUid;
  hook.S.desktop = currentDesktop;

  return {
    hook,
    sandbox,
    document,
    ipcMessages,
    notifications,
    oscillators,
    fetchCalls,
    svcCalls,
    localStorage: sandbox.localStorage,
    getNowMs: () => nowMs,
    getNowSec: () => Math.floor(nowMs / 1000),
    setNowMs: (ms) => { nowMs = ms; },
    setLocalClock: (hh, mm, baseDate = [2026, 11, 5]) => {
      nowMs = new Date(baseDate[0], baseDate[1], baseDate[2], hh, mm, 0, 0).getTime();
    },
    setStatusUid: (uid) => { currentUid = String(uid); },
    setDesktop: (d) => { currentDesktop = d; hook.S.desktop = d; },
    setMuteResponse: (d) => { muteResponse = d; },
    setCallsResponse: (d) => { callsResponse = d; },
    resetCounters: () => {
      notifications.length = 0;
      ipcMessages.length = 0;
      oscillators.length = 0;
      svcCalls.length = 0;
      fetchCalls.length = 0;
    },
    notifyIpcMessages: () => ipcMessages.filter((x) => x.type === "notify_message"),
    badgeIpcMessages: () => ipcMessages.filter((x) => x.type === "set_notification_badge"),
    beepCount: () => oscillators.length,
  };
}

describe("Tắt tiếng hội thoại & Giờ yên tĩnh (Mute + Quiet Hours)", () => {
  it("0. Xuất đủ các hàm hook đã thống nhất trong __ZALO_TEST_HOOK__", () => {
    const { hook } = createHarness();
    const expectedHooks = [
      "muteEntry", "applyMuteData", "loadMutes", "setLocalMute",
      "isConvMuted", "isMentionOfMe", "unreadTotal",
      "parseHmMinutes", "normalizeQuietHours", "getQuietHours", "setQuietHours",
      "isQuietHoursActive", "QUIET_HOURS_KEY",
    ];
    const missing = expectedHooks.filter((k) => hook[k] === undefined);
    assert.deepEqual(missing, [], "thiếu các hàm/hằng hook: " + missing.join(", "));
  });

  it("1. Ca TDD: hội thoại tắt tiếng (get_mute) không gửi Notification/IPC, không beep, không cộng unreadTotal", async () => {
    const env = createHarness({ ipc: null });
    const { hook } = env;
    const nowSec = env.getNowSec();
    env.setMuteResponse({
      chatEntries: [{ id: "u1", duration: -1, startTime: nowSec - 100, currentTime: nowSec }],
      groupChatEntries: [],
    });
    if (typeof hook.loadMutes === "function") await hook.loadMutes();

    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = true;
    hook.S.sound = true;

    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "m1", sender_id: "u1", sender_name: "An", text: "Tin tắt tiếng", time: nowSec, direction: "in" },
    });

    const calcUnread = () => (typeof hook.unreadTotal === "function"
      ? hook.unreadTotal()
      : Object.values(hook.S.conv).reduce((n, c) => n + (c.unread || 0), 0));

    assert.deepEqual(
      {
        notifications: env.notifications.length,
        beepCount: env.beepCount(),
        unreadTotal: calcUnread(),
      },
      { notifications: 0, beepCount: 0, unreadTotal: 0 },
      "hội thoại tắt tiếng (trình duyệt) không được gửi Notification, kêu beep hay cộng unreadTotal"
    );

    const macEnv = createHarness({ desktop: "macos", ipc: {} });
    macEnv.setMuteResponse({
      chatEntries: [{ id: "u1", duration: -1, startTime: nowSec - 100, currentTime: nowSec }],
      groupChatEntries: [],
    });
    if (typeof macEnv.hook.loadMutes === "function") await macEnv.hook.loadMutes();
    macEnv.localStorage.setItem("zalo-notify", "1");
    macEnv.document.hidden = true;
    macEnv.hook.S.sound = true;

    macEnv.hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "m2", sender_id: "u1", sender_name: "An", text: "Tin tắt tiếng macOS", time: nowSec + 1, direction: "in" },
    });

    const calcMacUnread = () => (typeof macEnv.hook.unreadTotal === "function"
      ? macEnv.hook.unreadTotal()
      : Object.values(macEnv.hook.S.conv).reduce((n, c) => n + (c.unread || 0), 0));

    assert.deepEqual(
      {
        ipcNotify: macEnv.notifyIpcMessages().length,
        beepCount: macEnv.beepCount(),
        unreadTotal: calcMacUnread(),
      },
      { ipcNotify: 0, beepCount: 0, unreadTotal: 0 },
      "hội thoại tắt tiếng (macOS) không được gửi IPC notify_message, kêu beep hay cộng unreadTotal"
    );
  });

  it("2a. Tắt tiếng vĩnh viễn (-1) & có thời hạn chưa hết hạn: chặn thông báo/beep/unreadTotal, nhưng vẫn hiện badge .muted trên dòng hội thoại", () => {
    const env = createHarness({ ipc: {} });
    const { hook } = env;
    const nowSec = env.getNowSec();
    hook.S.desktop = "macos";
    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = true;
    hook.S.sound = true;
    hook.S.friends = [
      { id: "u1", type: "user", name: "An" },
      { id: "u3", type: "user", name: "Bình" },
    ];
    hook.S.groups = [{ id: "g1", type: "group", name: "Nhóm A" }];

    hook.applyMuteData({
      chatEntries: [{ id: "u1", duration: -1, startTime: nowSec - 60, currentTime: nowSec }],
      groupChatEntries: [{ id: "g1", duration: 3600, startTime: nowSec, currentTime: nowSec }],
    });

    // Hội thoại không tắt tiếng có 2 tin chưa đọc làm đối chứng.
    hook.S.conv["user|u3"] = { thread_type: "user", thread_id: "u3", name: "Bình", unread: 2, count: 2 };
    hook.renderBadges();
    env.resetCounters();

    // Tin thường đến vào 1-1 tắt vĩnh viễn và nhóm tắt có thời hạn còn hạn.
    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "m1", sender_id: "u1", sender_name: "An", text: "Ping 1-1", time: nowSec + 1, direction: "in" },
    });
    hook.onMessageEvent({
      thread_type: "group",
      thread_id: "g1",
      msg: { id: "m2", sender_id: "u9", sender_name: "Lan", text: "Ping nhóm", time: nowSec + 2, direction: "in" },
    });

    assert.equal(env.notifications.length, 0, "không tạo Notification trình duyệt");
    assert.equal(env.notifyIpcMessages().length, 0, "không gửi macOS IPC notify_message");
    assert.equal(env.beepCount(), 0, "không kêu beep()");
    assert.equal(hook.unreadTotal(), 2, "unreadTotal chỉ đếm hội thoại không tắt tiếng");
    assert.equal(env.document.getElementById("dot-chats").textContent, "2");
    assert.equal(env.document.getElementById("dot-chats").hidden, false);
    assert.equal(env.document.title, "(2) Ralo");
    assert.equal(env.badgeIpcMessages().length, 0, "macOS Dock badge giữ ở 2, không tăng thêm");

    // Khi chỉ có hội thoại tắt tiếng có tin chưa đọc => tổng là 0, #dot-chats ẩn, title không có số.
    delete hook.S.conv["user|u3"];
    hook.renderBadges();
    assert.equal(hook.unreadTotal(), 0);
    assert.equal(env.document.getElementById("dot-chats").hidden, true);
    assert.equal(env.document.title, "Ralo");
    assert.deepEqual(env.badgeIpcMessages().at(-1), { type: "set_notification_badge", count: 0 });

    // Nhưng c.unread và huy hiệu trên từng dòng hội thoại (buildConvLi / patchConvLi) VẪN hiện số kèm class muted.
    assert.equal(hook.S.conv["user|u1"].unread, 1);
    assert.equal(hook.S.conv["group|g1"].unread, 1);

    hook.renderList();
    const listEl = env.document.getElementById("list");
    const liU1 = findNode(listEl, (n) => n.getAttribute && n.getAttribute("data-conv-key") === "user|u1");
    const liG1 = findNode(listEl, (n) => n.getAttribute && n.getAttribute("data-conv-key") === "group|g1");
    assert.ok(liU1, "buildConvLi phải dựng dòng user|u1");
    assert.ok(liG1, "buildConvLi phải dựng dòng group|g1");

    for (const li of [liU1, liG1]) {
      const btn = li.firstChild;
      const badge = btn.querySelector(".badge");
      assert.ok(badge, "dòng tắt tiếng vẫn phải hiện .badge");
      assert.equal(badge.textContent, "1");
      assert.ok(badge.classList.contains("muted") || btn.classList.contains("muted"), "dòng hoặc huy hiệu phải có class muted");
    }

    // Kiểm tra patchConvLi khi tăng unread lên 2 và khi bỏ tắt tiếng.
    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "m3", sender_id: "u1", sender_name: "An", text: "Ping lần 2", time: nowSec + 3, direction: "in" },
    });
    const badgeAfterPatch = liU1.firstChild.querySelector(".badge");
    assert.equal(badgeAfterPatch.textContent, "2");
    assert.ok(badgeAfterPatch.classList.contains("muted") || liU1.firstChild.classList.contains("muted"));

    hook.setLocalMute({ type: "user", id: "u1" }, 0);
    hook.renderList();
    const badgeAfterUnmute = liU1.firstChild.querySelector(".badge");
    assert.ok(badgeAfterUnmute);
    assert.equal(badgeAfterUnmute.classList.contains("muted"), false, "bỏ tắt tiếng thì badge phải bỏ class muted");
    assert.equal(liU1.firstChild.classList.contains("muted"), false, "bỏ tắt tiếng thì row phải bỏ class muted");
  });

  it("2b. Tắt tiếng có thời hạn ĐÃ hết hạn (currentTime hoặc đồng hồ vượt hạn): thông báo, kêu và cộng unreadTotal bình thường", () => {
    const env = createHarness({ ipc: null });
    const { hook } = env;
    const nowSec = env.getNowSec();
    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = true;
    hook.S.sound = true;

    // 1) Hết hạn sẵn theo currentTime (startTime + duration <= currentTime).
    const expiredEntry = { id: "u2", duration: 3600, startTime: nowSec - 3600, currentTime: nowSec };
    assert.equal(hook.muteEntry({ chatEntries: [expiredEntry] }, { type: "user", id: "u2" }), null);

    hook.applyMuteData({
      chatEntries: [
        expiredEntry,
        { id: "u1", duration: 3600, startTime: nowSec, currentTime: nowSec },
      ],
      groupChatEntries: [],
    });

    assert.equal(hook.isConvMuted({ type: "user", id: "u2" }), false);
    assert.equal(hook.isConvMuted({ type: "user", id: "u1" }), true);

    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u2",
      msg: { id: "m-exp-1", sender_id: "u2", sender_name: "Chi", text: "Đã hết hạn", time: nowSec + 1, direction: "in" },
    });
    assert.equal(env.notifications.length, 1);
    assert.equal(env.beepCount(), 1);
    assert.equal(hook.unreadTotal(), 1);

    // 2) u1 ban đầu còn hạn => im lặng; khi đồng hồ vượt quá startTime + duration => hết hạn, hoạt động lại bình thường.
    env.resetCounters();
    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "m-u1-1", sender_id: "u1", sender_name: "An", text: "Lúc còn hạn", time: nowSec + 2, direction: "in" },
    });
    assert.equal(env.notifications.length, 0);
    assert.equal(env.beepCount(), 0);
    assert.equal(hook.unreadTotal(), 1);

    env.setNowMs((nowSec + 3601) * 1000);
    assert.equal(hook.isConvMuted({ type: "user", id: "u1" }), false, "thời gian vượt quá hạn phải hết tắt tiếng");

    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "m-u1-2", sender_id: "u1", sender_name: "An", text: "Sau khi hết hạn", time: nowSec + 3602, direction: "in" },
    });
    assert.equal(env.notifications.length, 1, "hết hạn mute phải gửi Notification lại");
    assert.equal(env.beepCount(), 1, "hết hạn mute phải kêu beep lại");
    assert.equal(hook.unreadTotal(), 3, "hết hạn mute phải tính lại cả unread của u1 vào unreadTotal");

    // 2b bổ sung: startTime/currentTime bằng ms (> 1e12) + duration bằng giây (3600) và startTime = null không tính sai đơn vị.
    hook.applyMuteData({
      chatEntries: [
        { id: "u-ms", duration: 3600, startTime: (nowSec - 1800) * 1000, currentTime: nowSec * 1000 },
        { id: "u-nost", duration: 3600, startTime: null, currentTime: nowSec },
      ],
      groupChatEntries: [],
    }, nowSec * 1000);
    assert.equal(hook.isConvMuted({ type: "user", id: "u-ms" }, nowSec * 1000), true, "startTime/currentTime ms + duration giây vẫn còn 1800s");
    assert.equal(hook.isConvMuted({ type: "user", id: "u-ms" }, (nowSec + 1801) * 1000), false, "sau 1801s phải hết hạn đúng");
    assert.equal(hook.isConvMuted({ type: "user", id: "u-nost" }, nowSec * 1000), true, "thiếu startTime phải rơi về now + duration");
  });

  it("2c. Ngoại lệ @tag chính mình trong nhóm tắt tiếng: @me báo + kêu; tag người khác / @All (-1) / 1-1 không báo", () => {
    const env = createHarness({ ipc: null, uid: "5001" });
    const { hook } = env;
    const nowSec = env.getNowSec();
    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = true;
    hook.S.sound = true;

    hook.applyMuteData({
      chatEntries: [{ id: "u1", duration: -1, startTime: nowSec, currentTime: nowSec }],
      groupChatEntries: [{ id: "g1", duration: -1, startTime: nowSec, currentTime: nowSec }],
    });

    // 1) Nhóm tắt tiếng + mentions trực tiếp tới S.uid => VẪN thông báo + kêu.
    const msgDirectMention = { id: "gm1", sender_id: "9001", sender_name: "Nam", text: "@5001 xem giúp", mentions: [{ uid: "5001", pos: 0, len: 5, type: 0 }], time: nowSec + 1, direction: "in" };
    assert.equal(hook.isMentionOfMe(msgDirectMention), true);
    hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: msgDirectMention });
    assert.equal(env.notifications.length, 1, "nhóm tắt tiếng có @me (mentions) phải thông báo");
    assert.equal(env.beepCount(), 1, "nhóm tắt tiếng có @me (mentions) phải kêu beep");

    // 2) Nhóm tắt tiếng + raw.mentions => VẪN thông báo + kêu.
    env.resetCounters();
    const msgRawMentions = { id: "gm2", sender_id: "9001", sender_name: "Nam", text: "@5001 ơi", raw: { mentions: [{ uid: "5001", pos: 0, len: 5, type: 0 }] }, time: nowSec + 2, direction: "in" };
    assert.equal(hook.isMentionOfMe(msgRawMentions), true);
    hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: msgRawMentions });
    assert.equal(env.notifications.length, 1, "nhóm tắt tiếng có @me (raw.mentions) phải thông báo");
    assert.equal(env.beepCount(), 1);

    // 3) Nhóm tắt tiếng + raw.mentionInfo (JSON string) => VẪN thông báo + kêu.
    env.resetCounters();
    const msgRawInfo = { id: "gm3", sender_id: "9001", sender_name: "Nam", text: "@5001 nhé", raw: { mentionInfo: JSON.stringify([{ uid: "5001", pos: 0, len: 5, type: 0 }]) }, time: nowSec + 3, direction: "in" };
    assert.equal(hook.isMentionOfMe(msgRawInfo), true);
    hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: msgRawInfo });
    assert.equal(env.notifications.length, 1, "nhóm tắt tiếng có @me (raw.mentionInfo) phải thông báo");
    assert.equal(env.beepCount(), 1);

    // 3b) msg.mentions: [] rỗng vẫn phải rơi xuống kiểm tra raw.mentionInfo.
    env.resetCounters();
    const msgEmptyArrWithRaw = { id: "gm3b", sender_id: "9001", sender_name: "Nam", text: "@5001 gấp", mentions: [], raw: { mentionInfo: JSON.stringify([{ uid: "5001", pos: 0, len: 5, type: 0 }]) }, time: nowSec + 3, direction: "in" };
    assert.equal(hook.isMentionOfMe(msgEmptyArrWithRaw), true);
    hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: msgEmptyArrWithRaw });
    assert.equal(env.notifications.length, 1);
    assert.equal(env.beepCount(), 1);

    // 4) Nhóm tắt tiếng + tag người khác => KHÔNG báo.
    env.resetCounters();
    const msgOther = { id: "gm4", sender_id: "9001", sender_name: "Nam", text: "@9999 ơi", mentions: [{ uid: "9999", pos: 0, len: 5, type: 0 }], time: nowSec + 4, direction: "in" };
    assert.equal(hook.isMentionOfMe(msgOther), false);
    hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: msgOther });
    assert.equal(env.notifications.length, 0, "tag người khác trong nhóm tắt tiếng không được báo");
    assert.equal(env.beepCount(), 0);

    // 5) Nhóm tắt tiếng + @All (uid: "-1") => KHÔNG báo.
    env.resetCounters();
    const msgAll = { id: "gm5", sender_id: "9001", sender_name: "Nam", text: "@All họp", mentions: [{ uid: "-1", pos: 0, len: 4, type: 1 }], time: nowSec + 5, direction: "in" };
    assert.equal(hook.isMentionOfMe(msgAll), false);
    hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: msgAll });
    assert.equal(env.notifications.length, 0, "@All trong nhóm tắt tiếng không được báo");
    assert.equal(env.beepCount(), 0);

    // 6) Tin 1-1 tắt tiếng => KHÔNG báo (kể cả khi có mentions uid của mình).
    env.resetCounters();
    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "dm1", sender_id: "u1", sender_name: "An", text: "@5001", mentions: [{ uid: "5001", pos: 0, len: 5, type: 0 }], time: nowSec + 6, direction: "in" },
    });
    assert.equal(env.notifications.length, 0, "tin 1-1 tắt tiếng không được báo");
    assert.equal(env.beepCount(), 0);
  });

  it("2d. Đồng bộ set_mute từ muteRow / infoExtras quick button / setLocalMute và xóa S.mutes khi đổi tài khoản", async () => {
    const env = createHarness({ uid: "1001", desktop: "macos" });
    await flushAsync();
    const { hook } = env;
    const row = { id: "u1", type: "user", name: "An" };
    hook.S.friends = [row];
    hook.S.conv["user|u1"] = { thread_type: "user", thread_id: "u1", name: "An", unread: 3, count: 3 };
    hook.renderBadges();
    assert.equal(hook.unreadTotal(), 3);
    assert.equal(env.document.getElementById("dot-chats").textContent, "3");

    // 1) setLocalMute cập nhật ngay S.mutes + renderBadges.
    hook.setLocalMute(row, -1);
    assert.equal(hook.isConvMuted(row), true);
    assert.ok(mutesCount(hook.S.mutes) > 0, "S.mutes phải có mục sau setLocalMute(-1)");
    assert.equal(hook.unreadTotal(), 0);
    assert.equal(env.document.getElementById("dot-chats").hidden, true);

    hook.setLocalMute(row, 0);
    assert.equal(hook.isConvMuted(row), false);
    assert.equal(hook.unreadTotal(), 3);
    assert.equal(env.document.getElementById("dot-chats").textContent, "3");

    // 2) infoExtras -> select[aria-label="Thông báo"] (muteRow) gọi set_mute & đồng bộ ngay S.mutes + renderBadges().
    env.resetCounters();
    hook.S.xi = null;
    const extras = hook.infoExtras(row);
    await flushAsync();
    await flushAsync();

    const sel = findNode(extras.rest, (n) => n.tagName === "SELECT" && n.getAttribute && n.getAttribute("aria-label") === "Thông báo");
    assert.ok(sel, "infoExtras phải có muteRow select Thông báo");
    sel.value = "3600";
    sel.dispatchEvent({ type: "change" });
    await flushAsync();
    await flushAsync();

    const muteCall = env.svcCalls.find((c) => c.action === "set_mute");
    assert.ok(muteCall, "đổi muteRow phải gọi /api/svc/set_mute");
    assert.equal(muteCall.body.duration, 3600);
    assert.equal(hook.isConvMuted(row), true, "muteRow phải đồng bộ ngay S.mutes");
    assert.equal(hook.unreadTotal(), 0);
    assert.equal(env.document.getElementById("dot-chats").hidden, true, "muteRow phải kích hoạt renderBadges()");

    // 3) infoExtras -> nút nhanh "Bật thông báo" / "Tắt thông báo" trong x.top đồng bộ ngay S.mutes + renderBadges().
    env.resetCounters();
    env.setMuteResponse({
      chatEntries: [{ id: "u1", duration: 3600, startTime: env.getNowSec(), currentTime: env.getNowSec() }],
      groupChatEntries: [],
    });
    hook.S.xi = null;
    const extras2 = hook.infoExtras(row);
    await flushAsync();
    await flushAsync();

    const quickBtn = findNode(extras2.top, (n) => n.tagName === "BUTTON" && (n.textContent || "").includes("thông báo"));
    assert.ok(quickBtn, "infoExtras.top phải có nút nhanh Bật/Tắt thông báo");
    quickBtn.click();
    await flushAsync();
    await flushAsync();

    const unmuteCall = env.svcCalls.find((c) => c.action === "set_mute");
    assert.ok(unmuteCall, "bấm nút nhanh phải gọi /api/svc/set_mute");
    assert.equal(unmuteCall.body.duration, 0);
    assert.equal(hook.isConvMuted(row), false, "nút nhanh phải đồng bộ ngay S.mutes");
    assert.equal(hook.unreadTotal(), 3);
    assert.equal(env.document.getElementById("dot-chats").textContent, "3");

    // 4) Đổi tài khoản (S.uid) xóa sạch S.mutes; boot() đồng bộ mute với loadConversations() (race test).
    hook.setLocalMute(row, -1);
    assert.equal(hook.isConvMuted(row), true);
    env.setStatusUid("1002");
    env.setMuteResponse({ chatEntries: [], groupChatEntries: [] });
    await hook.boot();
    assert.equal(hook.S.uid, "1002");
    assert.equal(mutesCount(hook.S.mutes), 0, "đổi tài khoản S.uid phải xóa sạch S.mutes");
    assert.equal(hook.isConvMuted(row), false);

    // Race test: boot() với get_mute trả chậm hơn conversations không làm lọt badge hội thoại tắt tiếng.
    const envRace = createHarness({
      uid: "1003",
      threads: [{ thread_type: "user", thread_id: "u1", name: "An", unread: 4, count: 4 }],
      muteData: { chatEntries: [{ id: "u1", duration: -1, startTime: env.getNowSec(), currentTime: env.getNowSec() }], groupChatEntries: [] },
    });
    await envRace.hook.boot();
    assert.equal(envRace.hook.isConvMuted({ type: "user", id: "u1" }), true);
    assert.equal(envRace.hook.unreadTotal(), 0, "sau boot() xong, unreadTotal phải loại trừ hội thoại tắt tiếng");
    assert.equal(envRace.document.getElementById("dot-chats").hidden, true);
  });

  it("3a. Giờ yên tĩnh: parseHmMinutes, normalizeQuietHours, getQuietHours, setQuietHours & khung giờ trong ngày / qua nửa đêm", () => {
    const env = createHarness();
    const { hook } = env;

    assert.equal(hook.QUIET_HOURS_KEY, "zalo-quiet-hours");
    assert.equal(hook.parseHmMinutes("00:00"), 0);
    assert.equal(hook.parseHmMinutes("13:00"), 780);
    assert.equal(hook.parseHmMinutes("14:30"), 870);
    assert.equal(hook.parseHmMinutes("23:59"), 1439);
    for (const bad of ["", "24:00", "12:60", "abc", null, undefined]) {
      const parsed = hook.parseHmMinutes(bad);
      assert.ok(parsed === null || Number.isNaN(parsed), `parseHmMinutes(${String(bad)}) phải trả null/NaN`);
    }

    // Chuẩn hóa dữ liệu hỏng.
    const cleanValid = hook.normalizeQuietHours({ enabled: true, from: "13:00", to: "14:30" });
    assert.deepEqual({ ...cleanValid }, { enabled: true, from: "13:00", to: "14:30" });

    const cleanBad = hook.normalizeQuietHours({ enabled: "bad", from: "99:99", to: "xx" });
    assert.equal(typeof cleanBad.enabled, "boolean");
    assert.match(cleanBad.from, /^\d{2}:\d{2}$/);
    assert.match(cleanBad.to, /^\d{2}:\d{2}$/);

    env.localStorage.setItem("zalo-quiet-hours", "{json-hong");
    const fromCorrupt = hook.getQuietHours();
    assert.equal(fromCorrupt.enabled, false);
    assert.match(fromCorrupt.from, /^\d{2}:\d{2}$/);
    assert.match(fromCorrupt.to, /^\d{2}:\d{2}$/);

    // Khung giờ trong ngày 13:00–14:30.
    hook.setQuietHours({ enabled: true, from: "13:00", to: "14:30" });
    assert.equal(JSON.parse(env.localStorage.getItem("zalo-quiet-hours")).from, "13:00");
    for (const [hh, mm, expected] of [
      [12, 59, false],
      [13, 0, true],
      [14, 29, true],
      [14, 30, false],
    ]) {
      env.setLocalClock(hh, mm);
      assert.equal(hook.isQuietHoursActive(), expected, `13:00-14:30 tại ${hh}:${String(mm).padStart(2, "0")}`);
    }

    // Khung giờ qua nửa đêm 22:00–07:00.
    hook.setQuietHours({ enabled: true, from: "22:00", to: "07:00" });
    for (const [hh, mm, expected] of [
      [21, 59, false],
      [22, 0, true],
      [23, 59, true],
      [0, 0, true],
      [6, 59, true],
      [7, 0, false],
    ]) {
      env.setLocalClock(hh, mm);
      assert.equal(hook.isQuietHoursActive(), expected, `22:00-07:00 tại ${hh}:${String(mm).padStart(2, "0")}`);
    }

    // Tắt enabled => luôn false dù đang trong khung giờ; from === to => luôn false.
    hook.setQuietHours({ enabled: false, from: "22:00", to: "07:00" });
    env.setLocalClock(23, 0);
    assert.equal(hook.isQuietHoursActive(), false);
    hook.setQuietHours({ enabled: true, from: "22:00", to: "22:00" });
    assert.equal(hook.isQuietHoursActive(), false);
  });

  it("3b. Giờ yên tĩnh khi đang bật: chặn Notification trình duyệt, macOS IPC và beep (tin thường, @me, cuộc gọi) nhưng vẫn cập nhật unreadTotal & renderBadges", async () => {
    const env = createHarness({ ipc: null, uid: "5001" });
    const { hook } = env;
    env.localStorage.setItem("zalo-notify", "1");
    env.document.hidden = true;
    hook.S.sound = true;

    hook.setQuietHours({ enabled: true, from: "22:00", to: "07:00" });
    env.setLocalClock(23, 15);
    assert.equal(hook.isQuietHoursActive(), true);

    // 1) Trình duyệt: tin thường ở hội thoại không tắt tiếng => KHÔNG Notification, KHÔNG beep, CÓ cộng unreadTotal & renderBadges.
    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "q1", sender_id: "u1", sender_name: "An", text: "Đêm khuya", time: env.getNowSec(), direction: "in" },
    });
    assert.equal(env.notifications.length, 0, "giờ yên tĩnh không được tạo Notification trình duyệt");
    assert.equal(env.beepCount(), 0, "giờ yên tĩnh không được kêu beep cho tin thường");
    assert.equal(hook.S.conv["user|u1"].unread, 1);
    assert.equal(hook.unreadTotal(), 1, "giờ yên tĩnh vẫn phải cộng unreadTotal cho hội thoại không tắt tiếng");
    assert.equal(env.document.getElementById("dot-chats").textContent, "1");
    assert.equal(env.document.title, "(1) Ralo");

    // 2) Tin @me trong nhóm (kể cả không tắt tiếng hoặc tắt tiếng) => KHÔNG Notification, KHÔNG beep, vẫn tăng unread.
    hook.onMessageEvent({
      thread_type: "group",
      thread_id: "g1",
      msg: { id: "q2", sender_id: "u9", sender_name: "Lan", text: "@5001 gấp", mentions: [{ uid: "5001", pos: 0, len: 5, type: 0 }], time: env.getNowSec() + 1, direction: "in" },
    });
    assert.equal(env.notifications.length, 0, "giờ yên tĩnh không được thông báo kể cả @me");
    assert.equal(env.beepCount(), 0, "giờ yên tĩnh không được kêu beep kể cả @me");
    assert.equal(hook.unreadTotal(), 2);

    // 3) Cuộc gọi đến trong giờ yên tĩnh => KHÔNG beep.
    env.setCallsResponse({
      active: { call_id: "call-quiet-1", direction: "in", status: "incoming", type: "audio", thread_id: "u1", started_at: env.getNowSec() },
      calls: [],
    });
    await hook.loadCalls();
    assert.equal(env.beepCount(), 0, "giờ yên tĩnh không được đổ chuông beep cho cuộc gọi đến");

    // Đối chứng ngoài giờ yên tĩnh (10:00): cuộc gọi mới vẫn beep bình thường.
    env.setLocalClock(10, 0);
    env.setCallsResponse({
      active: { call_id: "call-day-2", direction: "in", status: "incoming", type: "audio", thread_id: "u1", started_at: env.getNowSec() },
      calls: [],
    });
    await hook.loadCalls();
    assert.equal(env.beepCount(), 1, "ngoài giờ yên tĩnh cuộc gọi đến phải kêu beep");

    // 4) Trên app macOS trong giờ yên tĩnh: KHÔNG gửi notify_message IPC, KHÔNG beep, NHƯNG vẫn gửi set_notification_badge IPC.
    const macEnv = createHarness({ desktop: "macos", ipc: {} });
    macEnv.localStorage.setItem("zalo-notify", "1");
    macEnv.document.hidden = true;
    macEnv.hook.S.sound = true;
    macEnv.hook.setQuietHours({ enabled: true, from: "22:00", to: "07:00" });
    macEnv.setLocalClock(23, 30);

    macEnv.hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u1",
      msg: { id: "qm1", sender_id: "u1", sender_name: "An", text: "Khuya macOS", time: macEnv.getNowSec(), direction: "in" },
    });
    assert.equal(macEnv.notifyIpcMessages().length, 0, "giờ yên tĩnh không được gửi macOS notify_message");
    assert.equal(macEnv.beepCount(), 0, "giờ yên tĩnh không được kêu beep trên macOS");
    assert.deepEqual(macEnv.badgeIpcMessages(), [{ type: "set_notification_badge", count: 1 }]);
  });

  it("3c. UI setUi() hiển thị #set-quiet-enabled, #set-quiet-from, #set-quiet-to, lưu localStorage và xử lý dữ liệu hỏng", async () => {
    const env = createHarness({
      storage: { "zalo-quiet-hours": JSON.stringify({ enabled: true, from: "13:00", to: "14:30" }) },
    });
    const { hook } = env;

    const ui = await hook.setUi();
    const enabledEl = findById(ui, "set-quiet-enabled");
    const fromEl = findById(ui, "set-quiet-from");
    const toEl = findById(ui, "set-quiet-to");

    assert.ok(enabledEl, "setUi() phải có #set-quiet-enabled");
    assert.ok(fromEl, "setUi() phải có #set-quiet-from");
    assert.ok(toEl, "setUi() phải có #set-quiet-to");
    assert.equal(enabledEl.checked, true);
    assert.equal(fromEl.value, "13:00");
    assert.equal(toEl.value, "14:30");

    fromEl.value = "22:15";
    fromEl.dispatchEvent({ type: "change" });
    toEl.value = "06:45";
    toEl.dispatchEvent({ type: "change" });
    enabledEl.checked = false;
    enabledEl.dispatchEvent({ type: "change" });

    const saved = JSON.parse(env.localStorage.getItem("zalo-quiet-hours"));
    assert.deepEqual(saved, { enabled: false, from: "22:15", to: "06:45" });

    // Nhập giờ hỏng trên UI không được lưu giá trị sai chuẩn.
    fromEl.value = "99:99";
    fromEl.dispatchEvent({ type: "change" });
    const afterInvalid = hook.getQuietHours();
    assert.match(afterInvalid.from, /^\d{2}:\d{2}$/);
    assert.notEqual(afterInvalid.from, "99:99");

    // localStorage bị hỏng trước khi mở Cài đặt => setUi() không văng lỗi và chuẩn hóa về mặc định an toàn.
    env.localStorage.setItem("zalo-quiet-hours", "{not-valid-json");
    const uiCorrupt = await hook.setUi();
    const en2 = findById(uiCorrupt, "set-quiet-enabled");
    const fr2 = findById(uiCorrupt, "set-quiet-from");
    const to2 = findById(uiCorrupt, "set-quiet-to");
    assert.equal(en2.checked, false);
    assert.match(fr2.value, /^\d{2}:\d{2}$/);
    assert.match(to2.value, /^\d{2}:\d{2}$/);
  });
});
