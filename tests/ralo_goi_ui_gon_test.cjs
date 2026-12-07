"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const APP_CSS_PATH = path.join(ROOT, "static/zalo/app.css");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");
const SSE_JS_PATH = path.join(ROOT, "static/zalo/sse.js");
const CALL_JS_PATH = path.join(ROOT, "static/zalo/call.js");

function extractCssBlock(css, selectorRegex) {
  const m = selectorRegex.exec(css);
  assert.ok(m, `expected CSS rule matching ${selectorRegex}`);
  const start = css.indexOf("{", m.index);
  assert.ok(start >= 0, "expected '{' after selector");
  const end = css.indexOf("}", start + 1);
  assert.ok(end > start, "expected '}' after rule body");
  return css.slice(start + 1, end);
}

function createAppHarness(opts = {}) {
  const elements = new Map();
  const winListeners = new Map();
  const docListeners = new Map();
  const openCalls = [];
  const bcPosted = [];
  let activeCall = opts.activeCall || null;
  let nowMs = 10000;

  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return String(node.className || "").split(/\s+/).includes(sel.slice(1));
    return String(node.tagName || "").toLowerCase() === sel.toLowerCase();
  };
  const findAll = (root, sel, out = []) => {
    const parts = String(sel || "").trim().split(/\s+/);
    if (parts.length > 1) {
      for (const m of findAll(root, parts[0])) findAll(m, parts.slice(1).join(" "), out);
      return out;
    }
    for (const c of root?.children || []) {
      if (matchesSelector(c, sel)) out.push(c);
      findAll(c, sel, out);
    }
    return out;
  };
  const findOne = (root, sel) => findAll(root, sel)[0] || null;

  const makeEl = (id, tag = "div") => {
    let text = "";
    const attrs = Object.create(null);
    const styleObj = {
      setProperty(k, v) { this[k] = String(v); },
      getPropertyValue(k) { return this[k] || ""; },
      removeProperty(k) { delete this[k]; },
    };
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: styleObj,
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
        let prevented = !!(ev && ev.defaultPrevented);
        const event = Object.assign({
          target: el,
          currentTarget: el,
          _stopped: false,
          preventDefault() { prevented = true; },
          stopPropagation() { this._stopped = true; },
          get defaultPrevented() { return prevented; },
        }, ev);
        for (const fn of [...(this.listeners[event.type] || [])]) fn.call(el, event);
        if (!event._stopped && el.parentNode && typeof el.parentNode.dispatchEvent === "function") {
          el.parentNode.dispatchEvent(event);
        }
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
        const idx = ref ? this.children.indexOf(ref) : 0;
        if (idx >= 0) this.children.splice(idx, 0, c);
        else this.children.push(c);
        this.firstChild = this.children[0] || null;
        return c;
      },
      prepend(...cs) {
        for (const c of cs.flat().reverse()) {
          if (c === null || c === undefined || c === false) continue;
          this.insertBefore(typeof c === "object" ? c : document.createTextNode(c), this.firstChild);
        }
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
      replaceWith(next) {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          const idx = this.parentNode.children.indexOf(this);
          if (idx >= 0) {
            next.parentNode = this.parentNode;
            next.parentElement = this.parentNode;
            this.parentNode.children.splice(idx, 1, next);
            this.parentNode.firstChild = this.parentNode.children[0] || null;
          }
          this.parentNode = null;
          this.parentElement = null;
        }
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
      closest() { return null; },
      querySelector(sel) { return findOne(this, sel); },
      querySelectorAll(sel) { return findAll(this, sel); },
      setAttribute(k, v) {
        if (k === "id") this.id = String(v);
        else if (k === "class") this.className = String(v);
        else if (k === "src") this.src = String(v);
        attrs[k] = String(v);
      },
      getAttribute(k) { return k in attrs ? attrs[k] : null; },
      hasAttribute(k) { return k in attrs; },
      removeAttribute(k) { delete attrs[k]; if (k === "src") this.src = ""; },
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
  };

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

  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    title: "",
    cookie: "",
    getElementById: (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    addEventListener(type, fn) {
      const list = docListeners.get(type) || [];
      list.push(fn);
      docListeners.set(type, list);
    },
    removeEventListener(type, fn) {
      docListeners.set(type, (docListeners.get(type) || []).filter((f) => f !== fn));
    },
  };

  const storage = new Map();
  class FakeAudioContext {
    constructor() { this.sampleRate = 16000; this.state = "running"; this.destination = {}; }
    async resume() {}
    async close() {}
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
  }
  class FakeEventSource { addEventListener() {} close() {} }
  class FakeBroadcastChannel {
    constructor(name) { this.name = name; this.listeners = []; }
    addEventListener(t, fn) { if (t === "message") this.listeners.push(fn); }
    postMessage(data) { bcPosted.push({ channel: this.name, data }); }
  }

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    Promise,
    Error,
    TypeError,
    RegExp,
    Number,
    String,
    Boolean,
    Int16Array,
    Float32Array,
    Uint8Array,
    ArrayBuffer,
    URLSearchParams,
    Intl,
    encodeURIComponent,
    decodeURIComponent,
    isNaN,
    isFinite,
    parseInt,
    parseFloat,
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener(type, fn) {
      const list = winListeners.get(type) || [];
      list.push(fn);
      winListeners.set(type, list);
    },
    removeEventListener(type, fn) {
      winListeners.set(type, (winListeners.get(type) || []).filter((f) => f !== fn));
    },
    dispatchEvent(ev) {
      for (const fn of [...(winListeners.get(ev.type) || [])]) fn(ev);
      return true;
    },
    document,
    navigator: {
      mediaDevices: { getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }) },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    BroadcastChannel: FakeBroadcastChannel,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    Blob: class { constructor(parts, o) { this.parts = parts; this.type = o?.type || ""; } },
    FormData: class { constructor() { this.items = []; } append(k, v) { this.items.push([k, v]); } },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => nowMs },
    open: (url, name, features) => {
      const posted = [];
      let closeCalls = 0;
      const popup = {
        url,
        name,
        features,
        closed: false,
        posted,
        get closeCalls() { return closeCalls; },
        focus() {},
        postMessage(msg, targetOrigin) { posted.push({ msg, targetOrigin }); },
        close() {
          closeCalls++;
          if (opts.blockClose === "throw") throw new Error("close blocked");
          if (opts.blockClose === "ignore") return;
          this.closed = true;
        },
        document: makeEl("doc", "div"),
      };
      openCalls.push({ url, name, features, popup });
      return popup;
    },
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    fetch: async (url) => {
      const u = String(url).split("?")[0];
      if (u === "/api/calls") return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: activeCall ? [activeCall] : [] }), text: async () => "{}" };
      if (u === "/api/call/media") return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: false }, speaker: { alive: false }, video: { alive: false }, gain: { mic: 100, speaker: 100 } }), text: async () => "{}" };
      return { ok: true, status: 200, json: async () => ({ ok: true, friends: { rows: [] }, groups: { rows: [] } }), text: async () => "{}" };
    },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  vm.runInContext(fs.readFileSync(SSE_JS_PATH, "utf8"), sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(fs.readFileSync(APP_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to be registered");

  return {
    sandbox,
    hook,
    storage,
    openCalls,
    bcPosted,
    getEl: (id) => elements.get(id),
    findOne,
    findAll,
    setActiveCall: (c) => { activeCall = c; },
    dispatchWinEvent: (type, ev = {}) => {
      for (const fn of [...(winListeners.get(type) || [])]) fn(Object.assign({ type }, ev));
    },
  };
}

function createCallWindowHarness(opts = {}) {
  const elements = new Map();
  const winListeners = new Map();
  const bcPosted = [];
  let closeCalls = 0;
  let nowMs = 10000;
  let nextTimerId = 1;
  const timers = new Map();

  const makeEl = (id, tag = "div") => {
    let text = "";
    const el = {
      id,
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children: [],
      listeners: {},
      disabled: false,
      hidden: false,
      className: "",
      src: "",
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => this._set.add(x)); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); },
        toggle(x, f) {
          if (f === undefined) { if (this._set.has(x)) this._set.delete(x); else this._set.add(x); }
          else if (f) this._set.add(x);
          else this._set.delete(x);
        },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      append(...cs) {
        for (const c of cs) {
          if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; }
          else this.children.push(c);
        }
      },
      replaceChildren(...cs) { this.children = []; this.append(...cs); },
      setAttribute(k, v) { this[k] = v; },
      getAttribute(k) { return this[k] ?? null; },
      removeAttribute(k) { delete this[k]; },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); },
    };
    return el;
  };
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };
  const document = {
    getElementById: (id) => getEl(String(id)),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    documentElement: makeEl("html", "html"),
    body: makeEl("body", "body"),
    title: "",
  };
  const storage = new Map();
  class FakeImage { constructor() { this.src = ""; this.onload = null; this.onerror = null; } }
  class FakeBroadcastChannel {
    constructor(name) { this.name = name; }
    addEventListener() {}
    postMessage(data) { bcPosted.push(data); }
  }

  let activeCall = opts.activeCall || null;
  const openerPosted = [];
  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    Promise,
    Error,
    TypeError,
    RegExp,
    Number,
    String,
    Boolean,
    URLSearchParams,
    encodeURIComponent,
    decodeURIComponent,
    isNaN,
    isFinite,
    parseInt,
    parseFloat,
    Image: FakeImage,
    BroadcastChannel: FakeBroadcastChannel,
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, ms });
      return id;
    },
    clearTimeout: (id) => { timers.delete(id); },
    setInterval: () => 1,
    clearInterval: () => {},
    addEventListener(t, fn) {
      const list = winListeners.get(t) || [];
      list.push(fn);
      winListeners.set(t, list);
    },
    removeEventListener(t, fn) {
      winListeners.set(t, (winListeners.get(t) || []).filter((f) => f !== fn));
    },
    document,
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    location: {
      origin: "http://127.0.0.1:8080",
      href: opts.href || "http://127.0.0.1:8080/call?account=accB",
      search: opts.search ?? "?account=accB",
    },
    opener: {
      closed: false,
      postMessage(msg, targetOrigin) { openerPosted.push({ msg, targetOrigin }); },
    },
    performance: { now: () => nowMs },
    close: () => { closeCalls++; },
    fetch: async (url) => {
      const u = String(url).split("?")[0];
      if (u === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
      if (u === "/api/calls") return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: activeCall ? [activeCall] : [] }) };
      return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: false }, speaker: { alive: false }, video: { alive: false }, gain: { mic: 100, speaker: 100 } }) };
    },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  let hook = null;
  sandbox.__CALL_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(fs.readFileSync(CALL_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __CALL_TEST_HOOK__ to be registered");

  return {
    hook,
    getEl,
    storage,
    bcPosted,
    openerPosted,
    getCloseCalls: () => closeCalls,
    setActiveCall: (c) => { activeCall = c; },
    dispatchWinEvent: (type, ev = {}) => {
      for (const fn of [...(winListeners.get(type) || [])]) fn(Object.assign({ type }, ev));
    },
  };
}

function flushMicrotasks(n = 8) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

describe("ralo-goi-ui-gon: CSS gọn + Đưa về đây tức thì", () => {
  it("1. app.css làm gọn bảng gọi với lưới 3 cột cân đối, vùng bấm >= 36px và chỉ dùng biến theme", () => {
    const css = fs.readFileSync(APP_CSS_PATH, "utf8");

    const callcardBody = extractCssBlock(css, /(?:^|\n)\.callcard\s*\{/);
    assert.match(callcardBody, /padding:\s*0\.6875rem\s+0\.75rem/);

    const metaBody = extractCssBlock(css, /(?:^|\n)\.callcard\s+\.call-meta\s*\{/);
    assert.match(metaBody, /display:\s*flex/);

    const ownTgsBody = extractCssBlock(css, /(?:^|\n)\.callcard\s+\.tgs\.own\s*\{/);
    assert.match(ownTgsBody, /grid-template-columns:\s*repeat\(3,\s*1fr\)/, ".tgs.own must use 3 equal columns so 3 buttons fit 1 row");

    const tgBody = extractCssBlock(css, /(?:^|\n)\.callcard\s+\.tg\s*\{/);
    assert.match(tgBody, /min-height:\s*2\.75rem/, "toggle buttons must stay >= 44px tall for touch");
    assert.match(tgBody, /background:\s*var\(--surface-2\)/);
    assert.match(tgBody, /border:\s*1px\s+solid\s+var\(--line\)/);
    assert.doesNotMatch(tgBody, /#[0-9a-fA-F]{3,8}|rgba?\(/, "no new hardcoded colors in .callcard .tg");

    const popRowBody = extractCssBlock(css, /(?:^|\n)\.callcard\s+\.popout-row\s*\{/);
    assert.match(popRowBody, /background:\s*var\(--surface-2\)/);
    assert.match(popRowBody, /border:\s*1px\s+solid\s+var\(--line\)/);

    const popLinkBody = extractCssBlock(css, /(?:^|\n)\.callcard\s+\.popout-row\s+\.link\s*\{/);
    assert.match(popLinkBody, /min-height:\s*2\.25rem/, "dock/popout button must be >= 36px touch target");
    assert.match(popLinkBody, /background:\s*var\(--accent-soft\)/);
    assert.match(popLinkBody, /color:\s*var\(--accent-fg\)/);

    const endBody = extractCssBlock(css, /(?:^|\n)\.callcard\s+\.end\s*\{/);
    assert.match(endBody, /height:\s*2\.25rem/, "hangup button must stay >= 36px");
  });

  it("2. bấm 'Đưa về đây' đóng cửa sổ riêng và đưa cuộc gọi về app ngay KHÔNG cần F5, đồng thời không bị poll ghi đè DOM", async () => {
    const activeCall = {
      call_id: "c-video-1",
      thread_id: "peer-1",
      peer: "Khách Video",
      type: "video",
      direction: "out",
      status: "answered",
      answered_at: 9900,
      account: "accB",
      media: { settling: false, counters: { rtp_rx: 12, rtp_tx: 8, video_rx: 4 } },
    };
    const env = createAppHarness({ activeCall });
    const { hook, getEl, findOne, openCalls, storage } = env;

    hook.S.uid = "accB";
    hook.S.calls.active = activeCall;
    hook.S.cm.id = "c-video-1";
    hook.S.cm.loaded = true;
    hook.S.cm.t0 = 1000;

    // Mở cửa sổ riêng /call
    const popup = hook.openCallWindow("accB");
    assert.equal(openCalls.length, 1);
    assert.equal(hook.callWinOpen(), true);

    const card = getEl("callcard");
    const vidwin = getEl("vidwin");
    assert.equal(vidwin.hidden, true, "#vidwin must stay hidden while detached");

    const dockBtnBeforePoll = findOne(card, "[data-call-act]") || findOne(card, ".link");
    assert.ok(dockBtnBeforePoll, "expected 'Đưa về đây' button");
    assert.match(card.textContent, /Đang mở ở cửa sổ riêng/);
    assert.match(dockBtnBeforePoll.textContent, /Đưa về đây/);

    // Lặp poll loadCalls() / renderCallCard() khi trạng thái không đổi: KHÔNG thay thế nút trong DOM
    await hook.loadCalls();
    hook.renderCallCard();
    const dockBtnAfterPoll = findOne(card, ".link");
    assert.equal(dockBtnAfterPoll, dockBtnBeforePoll, "polling must NOT recreate the 'Đưa về đây' button node mid-click");

    // Bấm trực tiếp nút 'Đưa về đây' (không reload)
    dockBtnAfterPoll.click();

    assert.equal(popup.closed, true, "popup window must be closed immediately");
    assert.equal(popup.closeCalls, 1);
    assert.equal(hook.S.callWin, null, "S.callWin must be cleared immediately");
    assert.equal(hook.callWinOpen(), false);
    assert.equal(storage.get("zalo-callwin"), "0", "zalo-callwin pref must be saved as 0");

    // Đã phát tín hiệu đóng sang cửa sổ /call qua postMessage + localStorage + BroadcastChannel
    assert.ok(popup.posted.some((p) => p.msg && p.msg.type === "ralo_callwin_close" && p.msg.account === "accB"));
    const cmdRaw = storage.get("zalo-callwin-cmd");
    assert.ok(cmdRaw, "expected zalo-callwin-cmd in localStorage");
    assert.equal(JSON.parse(cmdRaw).cmd, "close");
    assert.ok(env.bcPosted.some((b) => b.data && b.data.type === "ralo_callwin_close"));

    // Popover cập nhật ngay về trạng thái trong-app và #vidwin hiện lại ngay
    assert.match(card.textContent, /Tách cửa sổ/);
    assert.doesNotMatch(card.textContent, /Đưa về đây/);
    assert.equal(vidwin.hidden, false, "#vidwin must immediately restore inline video after docking");
    assert.ok(hook.S.vv && hook.S.vv.id === "c-video-1", "S.vv inline video view must start immediately");
  });

  it("3. ngay cả khi popup.close() bị trình duyệt chặn/lỗi, 'Đưa về đây' vẫn thu gọn trạng thái về app và phát tín hiệu đóng", () => {
    for (const blockMode of ["throw", "ignore"]) {
      const activeCall = {
        call_id: "c-block-" + blockMode,
        thread_id: "peer-2",
        peer: "Khách B",
        type: "video",
        direction: "out",
        status: "answered",
        answered_at: 9900,
        account: "accB",
        media: { settling: false, counters: { rtp_rx: 5, video_rx: 2 } },
      };
      const env = createAppHarness({ activeCall, blockClose: blockMode });
      const { hook, getEl, findOne, storage } = env;

      hook.S.uid = "accB";
      hook.S.calls.active = activeCall;
      hook.S.cm.id = activeCall.call_id;
      hook.S.cm.loaded = true;
      const popup = hook.openCallWindow("accB");
      assert.equal(hook.callWinOpen(), true);

      const dockBtn = findOne(getEl("callcard"), ".link");
      assert.match(dockBtn.textContent, /Đưa về đây/);
      dockBtn.click();

      assert.equal(popup.closeCalls, 1);
      assert.equal(hook.S.callWin, null);
      assert.equal(hook.callWinOpen(), false);
      assert.match(getEl("callcard").textContent, /Tách cửa sổ/);
      assert.equal(getEl("vidwin").hidden, false);
      assert.equal(JSON.parse(storage.get("zalo-callwin-cmd")).cmd, "close");
    }
  });

  it("4. khi người dùng tự đóng cửa sổ /call (focus / storage ralo_callwin_closed), app tự đồng bộ về trong-app ngay", () => {
    const activeCall = {
      call_id: "c-manual-close",
      thread_id: "peer-3",
      peer: "Khách C",
      type: "video",
      direction: "out",
      status: "answered",
      answered_at: 9900,
      account: "accB",
      media: { settling: false, counters: { rtp_rx: 7, video_rx: 3 } },
    };
    const env = createAppHarness({ activeCall });
    const { hook, getEl, dispatchWinEvent } = env;

    hook.S.uid = "accB";
    hook.S.calls.active = activeCall;
    hook.S.cm.id = activeCall.call_id;
    hook.S.cm.loaded = true;
    const popup = hook.openCallWindow("accB");
    assert.equal(getEl("vidwin").hidden, true);

    // Đóng từ phía cửa sổ phụ + focus lại cửa sổ chính
    popup.closed = true;
    dispatchWinEvent("focus");

    assert.equal(hook.S.callWin, null);
    assert.match(getEl("callcard").textContent, /Tách cửa sổ/);
    assert.equal(getEl("vidwin").hidden, false);
  });

  it("5. call.js nhận lệnh đóng từ 'Đưa về đây' -> dừng luồng hình, gọi window.close(), chặn poll bật lại và bỏ qua sai tài khoản/cuộc gọi", async () => {
    const callObj = {
      call_id: "c1",
      thread_id: "t1",
      peer: "Khách D",
      type: "video",
      status: "answered",
      answered_at: 9900,
      media: { settling: false, counters: { rtp_rx: 5, video_rx: 2 } },
    };
    const env = createCallWindowHarness({ activeCall: callObj });
    await flushMicrotasks();

    assert.ok(env.hook.S.vid && env.hook.S.vid.id === "c1", "video stream should start for active video call");

    // Sai account -> bỏ qua
    assert.equal(env.hook.handleDockClose({ cmd: "close", account: "accOTHER", call_id: "c1" }), false);
    assert.equal(env.hook.S.docked, false);
    assert.equal(env.getCloseCalls(), 0);
    assert.ok(env.hook.S.vid, "video must keep running for mismatched account");

    // Sai call_id -> bỏ qua
    assert.equal(env.hook.handleDockClose({ cmd: "close", account: "accB", call_id: "c-other" }), false);
    assert.equal(env.hook.S.docked, false);
    assert.equal(env.getCloseCalls(), 0);

    // Đúng account & call_id -> đóng ngay và dừng video
    assert.equal(env.hook.handleDockClose({ cmd: "close", account: "accB", call_id: "c1" }), true);
    assert.equal(env.hook.S.docked, true);
    assert.equal(env.hook.S.vid, null);
    assert.equal(env.getCloseCalls(), 1);
    assert.match(env.getEl("cw-st").textContent, /Đã đưa cuộc gọi về cửa sổ chính/);

    // Poll tiếp theo không được khởi động lại luồng hình sau khi đã dock
    await env.hook.loadCalls();
    assert.equal(env.hook.S.vid, null);
  });

  it("6. sự kiện storage đồng bộ đóng cửa sổ phụ (/call) và báo ngược về cửa sổ chính", async () => {
    const callObj = {
      call_id: "c2",
      thread_id: "t2",
      peer: "Khách E",
      type: "video",
      status: "answered",
      answered_at: 9900,
      media: { settling: false, counters: { rtp_rx: 5, video_rx: 2 } },
    };
    const callEnv = createCallWindowHarness({ activeCall: callObj });
    await flushMicrotasks();
    assert.ok(callEnv.hook.S.vid, "video stream should start");

    callEnv.dispatchWinEvent("storage", {
      key: "zalo-callwin-cmd",
      newValue: JSON.stringify({ cmd: "close", type: "ralo_callwin_close", account: "accB", call_id: "c2" }),
    });
    assert.equal(callEnv.hook.S.docked, true);
    assert.equal(callEnv.hook.S.vid, null);
    assert.equal(callEnv.getCloseCalls(), 1);

    // Khi cửa sổ /call unload, nó báo về opener + localStorage
    callEnv.dispatchWinEvent("pagehide");
    assert.ok(callEnv.openerPosted.some((p) => p.msg && p.msg.type === "ralo_callwin_closed" && p.msg.account === "accB"));
    assert.equal(JSON.parse(callEnv.storage.get("zalo-callwin-closed")).account, "accB");
  });
});
