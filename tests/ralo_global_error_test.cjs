"use strict";

// Kiểm thử bộ bắt lỗi giao diện toàn cục (error / unhandledrejection):
// - Đăng ký window.addEventListener("error") và ("unhandledrejection") khi khởi chạy
// - Hiển thị #global-err-bar không chặn, chứa "Có lỗi giao diện", nút "Tải lại" và nút đóng
// - Ghi console.error một lần, không rò rỉ err.stack / err.message / thông tin nhạy cảm ra UI
// - Giới hạn tần suất (tối đa 5 console.error / 10s, tối đa 1 #global-err-bar, cooldown 10s sau khi đóng)
// - Bỏ qua lỗi tài nguyên (ev.target !== window && ev.target.tagName) và "ResizeObserver loop"
// - Bấm "Tải lại" gọi location.reload / reloadApp

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const APP_JS_PATH = path.join(__dirname, "..", "static", "zalo", "app.js");

function makeEl(id, tag = "div", findHelpers = null) {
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
        this.appendChild(typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) });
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
      else if (k === "hidden") this.hidden = true;
      else if (k === "type") this.type = String(v);
      else if (k === "title") this.title = String(v);
      attrs[k] = String(v);
    },
    getAttribute(k) { return k in attrs ? attrs[k] : null; },
    hasAttribute(k) { return k in attrs; },
    removeAttribute(k) {
      delete attrs[k];
      if (k === "src") this.src = "";
      else if (k === "hidden") this.hidden = false;
    },
    querySelector(sel) { return findHelpers ? findHelpers.findOne(this, sel) : null; },
    querySelectorAll(sel) { return findHelpers ? findHelpers.findAll(this, sel) : []; },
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

function createGlobalErrorHarness(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  const winListeners = new Map();
  const winListenerCalls = [];
  const timers = [];
  const intervals = [];
  const consoleErrors = [];
  let reloadCalls = 0;
  let nowMs = opts.startNowMs ?? 1_700_000_000_000;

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
  const findHelpers = { findOne, findAll };

  const body = makeEl("body", "body", findHelpers);
  const documentElement = makeEl("html", "html", findHelpers);
  const ensureEl = (id, tag = "div") => {
    const el = makeEl(id, tag, findHelpers);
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
      const head = makeEl("", "div", findHelpers);
      head.className = "head";
      head.append(makeEl("", "div", findHelpers));
      el.append(head);
    }
    if (id === "pane-settings") {
      const hn = makeEl("", "div", findHelpers);
      hn.className = "head-name";
      el.append(hn);
    }
    if (id === "mainpane") {
      const comp = makeEl("composer", "div", findHelpers);
      const ci = makeEl("", "div", findHelpers);
      ci.className = "cinput";
      comp.append(ci);
      el.append(comp);
    }
  }
  const qWrap1 = makeEl("", "div", findHelpers);
  const qWrap2 = makeEl("", "div", findHelpers);
  qWrap2.appendChild(elements.get("q"));
  qWrap1.appendChild(qWrap2);
  body.appendChild(qWrap1);

  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    title: "Ralo",
    getElementById: (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment", findHelpers),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    createElementNS: (_ns, tag) => makeEl("", tag, findHelpers),
    createElement: (tag) => makeEl("", tag, findHelpers),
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

  const fetch = async (url) => {
    const base = String(url).split("?")[0];
    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => ({ logged_in: true }) };
    if (base === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true, uid: "1001" }) };
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ threads: [] }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  class FakeNotification {
    static permission = "granted";
    static async requestPermission() { return "granted"; }
    constructor(title, options) { this.title = title; this.options = options || {}; }
    close() {}
  }

  const sandbox = {
    console: {
      ...console,
      error: (...args) => { consoleErrors.push(args); },
      warn() {},
      debug() {},
      log() {},
    },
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
    isSecureContext: true,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    addEventListener(t, fn, cap) {
      const list = winListeners.get(t) || [];
      list.push({ fn, cap: !!cap });
      winListeners.set(t, list);
      winListenerCalls.push({ type: t, fn, cap: !!cap });
    },
    removeEventListener(t, fn, cap) {
      const list = winListeners.get(t) || [];
      winListeners.set(t, list.filter((x) => x.fn !== fn || x.cap !== !!cap));
    },
    dispatchEvent(ev) {
      const event = Object.assign({
        target: sandbox.window,
        currentTarget: sandbox.window,
        preventDefault() {},
        stopPropagation() {},
      }, ev);
      for (const x of [...(winListeners.get(event.type) || [])]) {
        x.fn.call(sandbox.window, event);
      }
      return event;
    },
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
    Notification: FakeNotification,
    location: {
      origin: "http://127.0.0.1:8080",
      href: "http://127.0.0.1:8080/",
      search: "",
      pathname: "/",
      protocol: "http:",
      host: "127.0.0.1:8080",
      reload() { reloadCalls += 1; },
    },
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
    window: sandbox.window,
    document,
    winListeners,
    winListenerCalls,
    consoleErrors,
    get reloadCalls() { return reloadCalls; },
    now: () => nowMs,
    setNow: (ms) => { nowMs = ms; },
    advanceNow: (deltaMs) => { nowMs += deltaMs; },
  };
}

function getGlobalErrorBars(env) {
  return env.document.querySelectorAll("#global-err-bar");
}

function getBannerButtons(bar) {
  const buttons = bar.querySelectorAll("button");
  const reloadBtn = buttons.find((b) => /tải lại/i.test(b.textContent || "")) || null;
  const closeBtn =
    buttons.find(
      (b) =>
        b !== reloadBtn &&
        (/đóng|close|×|✕|✖|^x$/i.test((b.textContent || "").trim()) ||
          /đóng|close/i.test((b.getAttribute("aria-label") || b.title || "").trim()))
    ) ||
    buttons.find((b) => b !== reloadBtn) ||
    null;
  return { buttons, reloadBtn, closeBtn };
}

describe("Global UI error boundary & non-blocking banner", () => {
  it("1. window.addEventListener đăng ký cả error và unhandledrejection khi app.js khởi chạy", () => {
    const env = createGlobalErrorHarness();
    assert.ok((env.winListeners.get("error") || []).length >= 1, "phải đăng ký listener error trên window");
    assert.ok((env.winListeners.get("unhandledrejection") || []).length >= 1, "phải đăng ký listener unhandledrejection trên window");

    for (const name of ["reportGlobalUiError", "hideGlobalErrorBanner", "resetGlobalErrorState", "onGlobalError", "onGlobalRejection"]) {
      assert.equal(typeof env.hook[name], "function", `thiếu hook ${name}`);
    }
  });

  it("2. Phát sự kiện error: hiện #global-err-bar không chặn, ghi console.error 1 lần, không lộ stack/message nhạy cảm", () => {
    const env = createGlobalErrorHarness();
    const sensitive = "secret_token=abc123\n at foo.js:42";
    const err = new Error(sensitive);
    err.stack = "Error: secret_token=abc123\n    at secretFn (foo.js:42:9)";

    env.window.dispatchEvent({
      type: "error",
      message: sensitive,
      filename: "foo.js",
      lineno: 42,
      colno: 9,
      error: err,
    });

    const bars = getGlobalErrorBars(env);
    assert.equal(bars.length, 1, "phải có đúng 1 #global-err-bar trong document.body");
    const bar = bars[0];
    assert.equal(bar.hidden, false, "#global-err-bar phải hiển thị (hidden = false)");
    assert.ok(env.document.getElementById("app"), "banner không được chặn/xoá #app");

    const text = bar.textContent || "";
    assert.ok(text.includes("Có lỗi giao diện"), "banner phải chứa chữ 'Có lỗi giao diện'");
    assert.ok(!text.includes("secret_token"), "không được hiển thị thông tin nhạy cảm trong banner");
    assert.ok(!text.includes("abc123"), "không được hiển thị token trong banner");
    assert.ok(!text.includes("foo.js:42"), "không được hiển thị stack/vị trí tệp trong banner");
    assert.ok(!text.includes("secretFn"), "không được hiển thị err.stack trong banner");

    const { reloadBtn, closeBtn } = getBannerButtons(bar);
    assert.ok(reloadBtn, "banner phải có nút 'Tải lại'");
    assert.ok(closeBtn, "banner phải có nút đóng");

    assert.equal(env.consoleErrors.length, 1, "phải ghi console.error đúng 1 lần");
  });

  it("3. Phát sự kiện unhandledrejection: hiện #global-err-bar, ghi console.error 1 lần, không lộ reason/stack", () => {
    const env = createGlobalErrorHarness();
    const err = new Error("secret_token=abc123\n at foo.js:42");
    err.stack = "Error: secret_token=abc123\n    at rejectHandler (foo.js:42:1)";

    env.window.dispatchEvent({
      type: "unhandledrejection",
      reason: err,
    });

    const bars = getGlobalErrorBars(env);
    assert.equal(bars.length, 1);
    const bar = bars[0];
    assert.equal(bar.hidden, false);

    const text = bar.textContent || "";
    assert.ok(text.includes("Có lỗi giao diện"));
    assert.ok(!text.includes("secret_token"));
    assert.ok(!text.includes("abc123"));
    assert.ok(!text.includes("foo.js:42"));
    assert.ok(!text.includes("rejectHandler"));

    const { reloadBtn, closeBtn } = getBannerButtons(bar);
    assert.ok(reloadBtn, "banner phải có nút 'Tải lại'");
    assert.ok(closeBtn, "banner phải có nút đóng");

    assert.equal(env.consoleErrors.length, 1);
  });

  it("4. Chống spam: phát 50 lỗi liên tiếp trong 1 giây => chỉ 1 #global-err-bar và tối đa 5 console.error trong cửa sổ 10 giây", () => {
    const env = createGlobalErrorHarness({ startNowMs: 1_700_000_000_000 });
    for (let i = 0; i < 50; i += 1) {
      env.advanceNow(10); // tổng 500ms (< 1 giây)
      env.window.dispatchEvent({
        type: "error",
        message: `Burst error #${i}`,
        error: new Error(`Burst error #${i}`),
      });
    }

    const bars = getGlobalErrorBars(env);
    assert.equal(bars.length, 1, "50 lỗi liên tiếp chỉ được tạo đúng 1 #global-err-bar");
    assert.equal(bars[0].hidden, false);
    assert.ok(env.consoleErrors.length >= 1 && env.consoleErrors.length <= 5, `console.error trong 10s phải bị chặn tối đa 5 lần (nhận được ${env.consoleErrors.length})`);
  });

  it("5. Cooldown 10 giây sau khi bấm đóng hoặc gọi hideGlobalErrorBanner(t)", () => {
    const t0 = 1_700_000_000_000;
    const env = createGlobalErrorHarness({ startNowMs: t0 });

    env.window.dispatchEvent({ type: "error", message: "Err 1", error: new Error("Err 1") });
    const bar = getGlobalErrorBars(env)[0];
    assert.ok(bar && bar.hidden === false);

    const { closeBtn } = getBannerButtons(bar);
    assert.ok(closeBtn, "phải có nút đóng để bấm");
    closeBtn.click();
    assert.equal(bar.hidden, true, "bấm đóng phải ẩn #global-err-bar");

    env.advanceNow(3_000);
    env.window.dispatchEvent({ type: "error", message: "Err trong cooldown", error: new Error("Err trong cooldown") });
    assert.equal(bar.hidden, true, "lỗi trong vòng 10 giây sau khi đóng không được làm hiện lại banner");

    env.advanceNow(8_000); // tổng t0 + 11_000 (> 10s)
    env.window.dispatchEvent({ type: "error", message: "Err sau cooldown", error: new Error("Err sau cooldown") });
    assert.equal(bar.hidden, false, "sau quá 10 giây, lỗi mới phải hiện lại #global-err-bar");

    // Kiểm tra gọi trực tiếp hideGlobalErrorBanner(t) + resetGlobalErrorState()
    const tHide = env.now();
    env.hook.hideGlobalErrorBanner(tHide);
    assert.equal(bar.hidden, true);
    env.setNow(tHide + 5_000);
    env.hook.reportGlobalUiError(new Error("Within hook cooldown"));
    assert.equal(bar.hidden, true, "trong cooldown 10s của hideGlobalErrorBanner(t), banner vẫn ẩn");

    env.setNow(tHide + 11_000);
    env.hook.reportGlobalUiError(new Error("After hook cooldown"));
    assert.equal(bar.hidden, false, "sau t + 11000, reportGlobalUiError phải hiện lại banner");

    env.hook.hideGlobalErrorBanner(env.now());
    env.hook.resetGlobalErrorState();
    env.hook.reportGlobalUiError(new Error("After reset"));
    assert.equal(bar.hidden, false, "resetGlobalErrorState phải xoá cooldown để lỗi mới hiện lại ngay");
  });

  it("6. Bỏ qua lỗi tài nguyên (ev.target !== window && ev.target.tagName) và nhiễu ResizeObserver loop", () => {
    const env = createGlobalErrorHarness();

    env.window.dispatchEvent({
      type: "error",
      target: { tagName: "IMG", src: "https://example.com/a.png" },
      message: "Failed to load resource",
    });
    env.window.dispatchEvent({
      type: "error",
      target: { tagName: "SCRIPT", src: "https://example.com/a.js" },
    });
    env.window.dispatchEvent({
      type: "error",
      message: "ResizeObserver loop completed with undelivered notifications.",
    });
    env.window.dispatchEvent({
      type: "error",
      message: "ResizeObserver loop limit exceeded",
    });

    const bars = getGlobalErrorBars(env);
    assert.ok(bars.length === 0 || bars[0].hidden === true, "không được hiện #global-err-bar cho lỗi tài nguyên hoặc ResizeObserver loop");
    assert.equal(env.consoleErrors.length, 0, "không được ghi console.error cho lỗi tài nguyên hoặc ResizeObserver loop");
  });

  it("7. Bấm nút 'Tải lại' trên #global-err-bar gọi reload", () => {
    const env = createGlobalErrorHarness();
    env.window.dispatchEvent({ type: "error", message: "Crash", error: new Error("Crash") });

    const bar = getGlobalErrorBars(env)[0];
    assert.ok(bar && bar.hidden === false);
    const { reloadBtn } = getBannerButtons(bar);
    assert.ok(reloadBtn, "phải có nút 'Tải lại'");

    assert.equal(env.reloadCalls, 0);
    reloadBtn.click();
    assert.equal(env.reloadCalls, 1, "bấm nút 'Tải lại' phải gọi location.reload / reloadApp");
  });
});
