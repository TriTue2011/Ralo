"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const SSE_JS_PATH = path.join(ROOT, "static/zalo/sse.js");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");
const CALL_HTML_PATH = path.join(ROOT, "static/zalo/call.html");
const CALL_JS_PATH = path.join(ROOT, "static/zalo/call.js");
const CALL_VIDEO_HTML_PATH = path.join(ROOT, "static/zalo/call-video.html");
const CALL_VIDEO_JS_PATH = path.join(ROOT, "static/zalo/call-video.js");
const LEGACY_HTML_PATH = path.join(ROOT, "static/app.html");
const LEGACY_JS_PATH = path.join(ROOT, "static/app.js");

const flushMicrotasks = async (rounds = 10) => {
  for (let i = 0; i < rounds; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function toCamel(kebab) {
  return String(kebab).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
}

function splitTopLevelCommas(sel) {
  const out = [];
  let cur = "";
  let quote = "";
  let bracket = 0;
  for (let i = 0; i < sel.length; i++) {
    const ch = sel[i];
    if (quote) {
      cur += ch;
      if (ch === quote && sel[i - 1] !== "\\") quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; cur += ch; continue; }
    if (ch === "[") bracket++;
    else if (ch === "]" && bracket > 0) bracket--;
    if (ch === "," && bracket === 0) {
      if (cur.trim()) out.push(cur.trim());
      cur = "";
      continue;
    }
    cur += ch;
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}

function splitCombinatorParts(sel) {
  const out = [];
  let cur = "";
  let quote = "";
  let bracket = 0;
  for (let i = 0; i < sel.length; i++) {
    const ch = sel[i];
    if (quote) {
      cur += ch;
      if (ch === quote && sel[i - 1] !== "\\") quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; cur += ch; continue; }
    if (ch === "[") bracket++;
    else if (ch === "]" && bracket > 0) bracket--;
    if (/\s/.test(ch) && bracket === 0) {
      if (cur) { out.push(cur); cur = ""; }
      continue;
    }
    cur += ch;
  }
  if (cur) out.push(cur);
  return out;
}

function matchesCompound(node, compound) {
  if (!node || node.nodeType !== 1 || !compound) return false;
  let rest = compound.trim();
  if (!rest) return false;
  const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
  if (tagMatch) {
    if (node.tagName !== tagMatch[0].toUpperCase()) return false;
    rest = rest.slice(tagMatch[0].length);
  }
  while (rest.length > 0) {
    if (rest[0] === "#") {
      const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
      if (!m || node.id !== m[0]) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === ".") {
      const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
      if (!m || !node.classList.contains(m[0])) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === "[") {
      const closeIdx = rest.indexOf("]");
      if (closeIdx < 0) return false;
      const expr = rest.slice(1, closeIdx).trim();
      rest = rest.slice(closeIdx + 1);
      const eqIdx = expr.indexOf("=");
      if (eqIdx < 0) {
        if (!node.hasAttribute(expr)) return false;
      } else {
        const attrName = expr.slice(0, eqIdx).trim();
        let attrVal = expr.slice(eqIdx + 1).trim();
        if ((attrVal.startsWith('"') && attrVal.endsWith('"')) || (attrVal.startsWith("'") && attrVal.endsWith("'"))) {
          attrVal = attrVal.slice(1, -1);
        }
        if (node.getAttribute(attrName) !== attrVal) return false;
      }
    } else {
      return false;
    }
  }
  return true;
}

function makeMockDom(docEventDispatch) {
  function findAll(root, sel, out = []) {
    const groups = splitTopLevelCommas(String(sel || ""));
    if (groups.length > 1) {
      const seen = new Set();
      for (const g of groups) {
        for (const n of findAll(root, g, [])) {
          if (!seen.has(n)) { seen.add(n); out.push(n); }
        }
      }
      return out;
    }
    const parts = splitCombinatorParts(groups[0] || "");
    if (!parts.length) return out;
    if (parts.length > 1) {
      let cur = [root];
      for (const part of parts) {
        const next = [];
        for (const n of cur) findAll(n, part, next);
        cur = next;
      }
      const seen = new Set();
      for (const n of cur) {
        if (!seen.has(n)) { seen.add(n); out.push(n); }
      }
      return out;
    }
    const single = parts[0];
    for (const c of root.children || []) {
      if (c && c.nodeType === 1) {
        if (matchesCompound(c, single)) out.push(c);
        findAll(c, single, out);
      }
    }
    return out;
  }

  function findOne(root, sel) {
    return findAll(root, sel)[0] || null;
  }

  const makeEl = (id, tag = "div") => {
    let text = "";
    let html = "";
    const attrs = Object.create(null);
    const cssVars = Object.create(null);
    const classSet = new Set();
    const datasetBacking = Object.create(null);
    const dataset = new Proxy(datasetBacking, {
      set(t, p, v) { t[p] = String(v); attrs["data-" + String(p).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())] = String(v); return true; },
      deleteProperty(t, p) { delete t[p]; delete attrs["data-" + String(p).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())]; return true; },
    });
    const style = {
      setProperty(k, v) { cssVars[k] = String(v); },
      getPropertyValue(k) { return cssVars[k] || ""; },
      removeProperty(k) { delete cssVars[k]; },
    };
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style,
      dataset,
      children: [],
      listeners: {},
      firstChild: null,
      parentElement: null,
      parentNode: null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      src: "",
      href: "",
      type: "",
      title: "",
      onload: null,
      onerror: null,
      _onclick: null,
      get onclick() { return this._onclick; },
      set onclick(fn) {
        if (this._onclick) this.removeEventListener("click", this._onclick);
        this._onclick = typeof fn === "function" ? fn : null;
        if (this._onclick) this.addEventListener("click", this._onclick);
      },
      get className() { return [...classSet].join(" "); },
      set className(v) { classSet.clear(); for (const x of String(v || "").split(/\s+/).filter(Boolean)) classSet.add(x); },
      classList: {
        add(...xs) { xs.forEach((x) => x && classSet.add(x)); },
        remove(...xs) { xs.forEach((x) => classSet.delete(x)); },
        toggle(x, f) {
          if (f === undefined) { if (classSet.has(x)) classSet.delete(x); else classSet.add(x); }
          else if (f) classSet.add(x);
          else classSet.delete(x);
          return classSet.has(x);
        },
        contains(x) { return classSet.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        if (ev && ev._isMockEvent) {
          ev.currentTarget = el;
          for (const fn of [...(this.listeners[ev.type] || [])]) fn.call(el, ev);
          if (!ev._stopped && el.parentNode && typeof el.parentNode.dispatchEvent === "function") {
            el.parentNode.dispatchEvent(ev);
          }
          return ev;
        }
        let prevented = !!(ev && ev.defaultPrevented);
        const event = Object.assign({
          target: el,
          currentTarget: el,
          _isMockEvent: true,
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
          for (const ch of c.children) { if (typeof ch === "object") { ch.parentNode = this; ch.parentElement = this; } }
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
          if (c == null || c === false) continue;
          this.appendChild(typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) });
        }
      },
      replaceChildren(...cs) {
        for (const ch of this.children) { if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; } }
        this.children = [];
        this.firstChild = null;
        this.append(...cs);
      },
      replaceWith(n) {
        if (!this.parentNode) return;
        const idx = this.parentNode.children.indexOf(this);
        if (idx >= 0) {
          if (n && typeof n === "object") { n.parentNode = this.parentNode; n.parentElement = this.parentNode; }
          this.parentNode.children.splice(idx, 1, n);
        }
        this.parentNode = null;
      },
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
          this.parentNode.firstChild = this.parentNode.children[0] || null;
        }
        this.parentNode = null;
        this.parentElement = null;
      },
      focus() {},
      blur() {},
      click() { this.dispatchEvent({ type: "click" }); },
      closest(sel) {
        const groups = splitTopLevelCommas(String(sel || ""));
        let cur = this;
        while (cur) {
          if (cur.nodeType === 1) {
            for (const g of groups) {
              if (matchesCompound(cur, g)) return cur;
            }
          }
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
        else if (k === "title") this.title = sv;
        else if (k === "disabled") this.disabled = true;
        else if (k === "hidden") this.hidden = true;
        else if (k.startsWith("data-")) datasetBacking[toCamel(k.slice(5))] = sv;
        attrs[k] = sv;
      },
      getAttribute(k) {
        if (k in attrs) return attrs[k];
        if (k === "id" && this.id) return this.id;
        if (k === "class" && this.className) return this.className;
        if (k.startsWith("data-")) {
          const dk = toCamel(k.slice(5));
          if (dk in datasetBacking) return datasetBacking[dk];
        }
        return null;
      },
      hasAttribute(k) {
        if (k in attrs) return true;
        if (k === "disabled") return !!this.disabled;
        if (k === "hidden") return !!this.hidden;
        if (k.startsWith("data-")) return toCamel(k.slice(5)) in datasetBacking;
        return false;
      },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "src") this.src = "";
        else if (k === "disabled") this.disabled = false;
        else if (k === "hidden") this.hidden = false;
        else if (k.startsWith("data-")) delete datasetBacking[toCamel(k.slice(5))];
      },
      querySelector(sel) { return findOne(this, sel); },
      querySelectorAll(sel) { return findAll(this, sel); },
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
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); this.children = []; },
    };
    if (id) el.setAttribute("id", id);
    return el;
  };
  return { makeEl, findAll, findOne };
}

function createMainAppHarness(opts = {}) {
  const docListeners = new Map();
  let document;
  const dispatchDocEvent = (typeOrEvent, ev = {}) => {
    const type = typeof typeOrEvent === "object" ? typeOrEvent.type : String(typeOrEvent);
    const event = typeof typeOrEvent === "object" ? typeOrEvent : Object.assign({ type, target: document, preventDefault() {}, stopPropagation() {} }, ev);
    for (const fn of [...(docListeners.get(type) || [])]) fn(event);
    return event;
  };
  const { makeEl, findAll, findOne } = makeMockDom(dispatchDocEvent);
  const elements = new Map();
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
    if (id === "pane-chat") { const head = makeEl("", "div"); head.className = "head"; head.append(makeEl("", "div")); el.append(head); }
    if (id === "pane-settings") { const hn = makeEl("", "div"); hn.className = "head-name"; el.append(hn); }
    if (id === "mainpane") { const comp = makeEl("composer", "div"); elements.set("composer", comp); const ci = makeEl("", "div"); ci.className = "cinput"; comp.append(ci); el.append(comp); }
  }
  const qWrap1 = makeEl("", "div");
  const qWrap2 = makeEl("", "div");
  qWrap2.appendChild(elements.get("q"));
  qWrap1.appendChild(qWrap2);
  body.appendChild(qWrap1);

  document = {
    documentElement,
    body,
    title: "Ralo",
    hidden: false,
    visibilityState: "visible",
    activeElement: null,
    getElementById: (id) => elements.get(id) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, nodeValue: String(t ?? ""), textContent: String(t ?? "") }),
    createDocumentFragment: () => makeEl("", "#fragment"),
    addEventListener(type, fn) { (docListeners.get(type) || docListeners.set(type, []).get(type)).push(fn); },
    removeEventListener(type, fn) { docListeners.set(type, (docListeners.get(type) || []).filter((f) => f !== fn)); },
  };

  let nowMs = opts.nowMs ?? 1000000;
  const intervals = [];
  const timers = new Map();
  let nextTimerId = 1;
  const storage = new Map();
  const requests = [];
  const eventSources = [];
  const toastLog = [];

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.readyState = 1;
      this.closed = false;
      eventSources.push(this);
    }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    close() { this.closed = true; this.readyState = 2; }
    emit(name, payload) {
      const ev = { data: typeof payload === "string" ? payload : JSON.stringify(payload) };
      for (const fn of this.listeners[name] || []) fn(ev);
    }
  }

  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }

  class MockAudioContext {
    constructor() { this.sampleRate = 48000; this.state = "running"; this.destination = {}; }
    resume() { return Promise.resolve(); }
    close() { return Promise.resolve(); }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { connect() {}, disconnect() {}, onaudioprocess: null }; }
  }

  class MockImage {
    constructor() { this.src = ""; this.onload = null; this.onerror = null; }
  }

  let activeCallRef = opts.activeCall || null;
  const getActive = () => (typeof opts.getActive === "function" ? opts.getActive() : activeCallRef);

  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    const body = init.body ? JSON.parse(String(init.body)) : null;
    requests.push({ method: init.method || "GET", url: u, body });
    if (typeof opts.onFetch === "function") {
      const custom = await opts.onFetch(u, init, body);
      if (custom) return custom;
    }
    if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ desktop: opts.desktop || "", logged_in: true }) };
    if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ uid: opts.uid || "accA", login: true, sync: "running", client: "pc" }) };
    if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: getActive(), calls: [] }) };
    if (u.startsWith("/api/call/media")) return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false }, standby_camera: true, gain: { mic: 100, speaker: 100 } }) };
    if (u.startsWith("/api/call/upgrade_video")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
    if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (u.startsWith("/api/conversations")) return { ok: true, status: 200, json: async () => ({ rows: [] }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  // Intercept toast element textContent assignments to capture every toast message in sequence.
  const toastEl = elements.get("toast");
  const origToastDesc = Object.getOwnPropertyDescriptor(toastEl, "textContent");
  Object.defineProperty(toastEl, "textContent", {
    get() { return origToastDesc.get.call(this); },
    set(v) {
      toastLog.push(String(v ?? ""));
      origToastDesc.set.call(this, v);
    },
  });

  const sandbox = {
    console,
    Math,
    Date: FakeDate,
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
    URLSearchParams,
    Intl,
    encodeURIComponent,
    decodeURIComponent,
    isNaN,
    isFinite,
    parseInt,
    parseFloat,
    Image: MockImage,
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, ms });
      return id;
    },
    clearTimeout: (id) => { timers.delete(id); },
    setInterval: (fn, ms = 0) => {
      const id = nextTimerId++;
      intervals.push({ id, fn, ms });
      return id;
    },
    clearInterval: () => {},
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    document,
    navigator: {
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }),
      },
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
    AudioContext: MockAudioContext,
    webkitAudioContext: MockAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, { createObjectURL: () => "blob:mock", revokeObjectURL: () => {} }),
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    Blob: class { constructor(p, o) { this.parts = p; this.type = o?.type || ""; } },
    FormData: class { append() {} },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => nowMs },
    ipc: opts.withIpc ? { postMessage() {} } : undefined,
    open: () => null,
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  vm.runInContext(fs.readFileSync(SSE_JS_PATH, "utf8"), sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(fs.readFileSync(APP_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__");

  return {
    hook,
    sandbox,
    elements,
    getEl: (id) => elements.get(id),
    findOne,
    findAll,
    requests,
    eventSources,
    toastLog,
    intervals,
    setNowMs: (ms) => { nowMs = ms; },
    getNowMs: () => nowMs,
    setActiveCall: (c) => { activeCallRef = c; },
    tick1sIntervals: () => {
      for (const it of intervals) {
        if (it.ms === 1000) it.fn();
      }
    },
  };
}

function createCallHarness(opts = {}) {
  const { makeEl, findAll, findOne } = makeMockDom();
  const elements = new Map();
  const body = makeEl("body", "body");
  for (const id of ["cw", "cw-nm", "cw-st", "cw-tm", "cw-stage", "cw-vbox", "cw-vview", "cw-wait", "cw-panel", "cw-vup", "cw-toggles", "cw-gains", "cw-acts", "cw-toast"]) {
    const el = makeEl(id);
    if (id === "cw-vup" || id === "cw-toast" || id === "cw-vview") el.hidden = true;
    elements.set(id, el);
    body.appendChild(el);
  }
  const document = {
    documentElement: makeEl("html", "html"),
    body,
    title: "",
    getElementById: (id) => elements.get(id) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, nodeValue: String(t ?? ""), textContent: String(t ?? "") }),
  };

  let nowMs = opts.nowMs ?? 1000000;
  const intervals = [];
  const requests = [];
  const images = [];
  const toastLog = [];

  const toastEl = elements.get("cw-toast");
  const origToastDesc = Object.getOwnPropertyDescriptor(toastEl, "textContent");
  Object.defineProperty(toastEl, "textContent", {
    get() { return origToastDesc.get.call(this); },
    set(v) { toastLog.push(String(v ?? "")); origToastDesc.set.call(this, v); },
  });

  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }
  class FakeImage {
    constructor() { this.src = ""; this.onload = null; this.onerror = null; images.push(this); }
  }

  let activeCallRef = opts.activeCall || null;
  const getActive = () => (typeof opts.getActive === "function" ? opts.getActive() : activeCallRef);

  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    const bodyData = init.body ? JSON.parse(String(init.body)) : null;
    requests.push({ method: init.method || "GET", url: u, body: bodyData });
    if (typeof opts.onFetch === "function") {
      const custom = await opts.onFetch(u, init, bodyData);
      if (custom) return custom;
    }
    if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: getActive(), calls: [] }) };
    if (u.startsWith("/api/call/media")) return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false }, standby_camera: true, gain: { mic: 100, speaker: 100 } }) };
    if (u.startsWith("/api/call/upgrade_video")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  const sandbox = {
    console,
    Math,
    Date: FakeDate,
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
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: (fn, ms = 0) => { intervals.push({ fn, ms }); return intervals.length; },
    clearInterval: () => {},
    document,
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/call" + (opts.search || ""), search: opts.search || "", pathname: "/call", protocol: "http:" },
    performance: { now: () => nowMs },
    close: () => {},
    fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  let hook = null;
  sandbox.__CALL_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(fs.readFileSync(CALL_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __CALL_TEST_HOOK__");

  return {
    hook,
    getEl: (id) => elements.get(id),
    findOne,
    findAll,
    requests,
    images,
    toastLog,
    intervals,
    setNowMs: (ms) => { nowMs = ms; },
    setActiveCall: (c) => { activeCallRef = c; },
    tick1sIntervals: () => {
      for (const it of intervals) {
        if (it.ms === 1000) it.fn();
      }
    },
  };
}

function createCallVideoHarness(opts = {}) {
  const { makeEl, findAll, findOne } = makeMockDom();
  const elements = new Map();
  const body = makeEl("body", "body");
  for (const id of [
    "cv-stage", "cv-box", "cv-remote", "cv-wait", "cv-self", "cv-self-img", "cv-self-off",
    "cv-self-av", "cv-self-lbl", "cv-bar", "cv-nm", "cv-tm", "cv-fit", "cv-dock", "cv-vup",
    "cv-dock-bar", "cv-mic", "cv-mic-pick", "cv-mic-menu", "cv-cam", "cv-cam-pick", "cv-cam-menu",
    "cv-spk", "cv-vol", "cv-spk-pick", "cv-spk-menu", "cv-swap", "cv-fs", "cv-hang",
  ]) {
    const el = makeEl(id);
    if (id === "cv-vup" || id.endsWith("-menu")) el.hidden = true;
    elements.set(id, el);
    body.appendChild(el);
  }
  const document = {
    documentElement: makeEl("html", "html"),
    body,
    title: "",
    getElementById: (id) => elements.get(id) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, nodeValue: String(t ?? ""), textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
  };

  let nowMs = opts.nowMs ?? 1000000;
  const requests = [];
  const intervals = [];
  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }
  class FakeImage {
    constructor() { this.src = ""; this.onload = null; this.onerror = null; }
  }
  let activeCallRef = opts.activeCall || null;
  const getActive = () => (typeof opts.getActive === "function" ? opts.getActive() : activeCallRef);

  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    const bodyData = init.body ? JSON.parse(String(init.body)) : null;
    requests.push({ method: init.method || "GET", url: u, body: bodyData });
    if (typeof opts.onFetch === "function") {
      const custom = await opts.onFetch(u, init, bodyData);
      if (custom) return custom;
    }
    if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ uid: "accB", login: true }) };
    if (u.startsWith("/api/svc/get_my_profile")) return { ok: true, status: 200, json: async () => ({ data: { displayName: "Me" } }) };
    if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: getActive(), calls: [] }) };
    if (u.startsWith("/api/call/upgrade_video")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  const sandbox = {
    console,
    Math,
    Date: FakeDate,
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
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: (fn, ms = 0) => { intervals.push({ fn, ms }); return intervals.length; },
    clearInterval: () => {},
    document,
    navigator: {},
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/call-video" + (opts.search || ""), search: opts.search || "", pathname: "/call-video", protocol: "http:" },
    history: { replaceState() {} },
    performance: { now: () => nowMs },
    ipc: { postMessage() {} },
    close: () => {},
    fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  let hook = null;
  sandbox.__CALL_VIDEO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(fs.readFileSync(CALL_VIDEO_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __CALL_VIDEO_TEST_HOOK__");

  return {
    hook,
    getEl: (id) => elements.get(id),
    findOne,
    findAll,
    requests,
    setNowMs: (ms) => { nowMs = ms; },
    setActiveCall: (c) => { activeCallRef = c; },
    tick1sIntervals: () => {
      for (const it of intervals) {
        if (it.ms === 1000) it.fn();
      }
    },
  };
}

describe("ralo-chuyen-video WebUI (voice <-> video upgrade)", () => {
  it("1. app.js: SSE video_upgrade_request & diag.video_upgrade renders '<ten> muon bat video', accept/reject POST with ?account=, and 30s expiry auto-rejects once", async () => {
    const voiceCall = {
      call_id: "101",
      thread_id: "u-lan",
      peer: "Lan",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 4, rtp_rx: 4, video_rx: 0 } },
    };
    const env = createMainAppHarness({ uid: "accA", nowMs: 1000000, activeCall: voiceCall });
    await flushMicrotasks();

    env.hook.S.uid = "accA";
    env.hook.S.calls.active = voiceCall;
    env.hook.S.cm.id = "101";
    env.hook.S.cm.loaded = true;
    env.hook.S.cm.standbyCamera = true;
    env.hook.connectSse();
    assert.ok(env.eventSources.length >= 1, "expected EventSource created");
    const es = env.eventSources[env.eventSources.length - 1];
    assert.ok(es.listeners.video_upgrade_request, "expected video_upgrade_request SSE listener");
    assert.ok(es.listeners.video_upgrade_response, "expected video_upgrade_response SSE listener");

    // Incoming request via SSE
    es.emit("video_upgrade_request", {
      type: "video_upgrade_request",
      call_id: "101",
      thread_id: "u-lan",
      peer: "Lan",
      direction: "in",
      timeout_s: 30,
      requested_at: 1000,
      expires_at: 1030,
    });

    const card = env.getEl("callcard");
    const box = env.findOne(card, '.vup-box[data-vup="incoming"]');
    assert.ok(box, "expected incoming vup-box");
    assert.match(box.textContent, /Lan muốn bật video/);
    assert.match(box.textContent, /\(30s\)/);

    // Click Dong y -> POST /api/call/upgrade_video?account=accA { call_id: "101", action: "accept" } & transitions to video
    const okBtn = env.findOne(box, '[data-vup-act="accept"]');
    assert.ok(okBtn);
    voiceCall.type = "video";
    voiceCall.diag = { video_upgrade: { direction: "in", status: "accepted", requested_at: 1000 } };
    okBtn.click();
    await flushMicrotasks();

    const acceptReq = env.requests.find((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accA" && r.body && r.body.action === "accept");
    assert.ok(acceptReq, "expected accept POST with ?account=accA");
    assert.equal(acceptReq.body.call_id, "101");
    assert.equal(env.hook.S.calls.active.type, "video");
    assert.equal(env.findOne(card, '.vup-box[data-vup="incoming"]'), null, "prompt hides after accept");

    // New voice call with diag.video_upgrade pending -> Tu choi POSTs reject
    const voiceCall2 = {
      call_id: "102",
      thread_id: "u-minh",
      peer: "Minh",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 4, rtp_rx: 4, video_rx: 0 } },
      diag: { video_upgrade: { direction: "in", status: "pending", requested_at: 1000, expires_at: 1030 } },
    };
    env.setActiveCall(voiceCall2);
    env.hook.S.calls.active = voiceCall2;
    env.hook.S.cm.id = "102";
    env.hook.S.cm.loaded = true;
    env.hook.S.cm.standbyCamera = true;
    env.hook.renderCallCard();

    const box2 = env.findOne(card, '.vup-box[data-vup="incoming"]');
    assert.ok(box2);
    assert.match(box2.textContent, /Minh muốn bật video/);
    const noBtn = env.findOne(box2, '[data-vup-act="reject"]');
    assert.ok(noBtn);
    voiceCall2.diag.video_upgrade.status = "rejected";
    noBtn.click();
    await flushMicrotasks();

    const rejectReq = env.requests.find((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accA" && r.body && r.body.call_id === "102" && r.body.action === "reject");
    assert.ok(rejectReq, "expected reject POST with ?account=accA");

    // 30s expiry auto-rejects once
    const voiceCall3 = {
      call_id: "103",
      thread_id: "u-nam",
      peer: "Nam",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 4, rtp_rx: 4, video_rx: 0 } },
      diag: { video_upgrade: { direction: "in", status: "pending", requested_at: 1000, expires_at: 1030 } },
    };
    env.setNowMs(1000 * 1000);
    env.setActiveCall(voiceCall3);
    env.hook.S.calls.active = voiceCall3;
    env.hook.S.cm.id = "103";
    env.hook.S.cm.loaded = true;
    env.hook.S.cm.standbyCamera = true;
    env.hook.renderCallCard();

    env.setNowMs(1030 * 1000);
    env.tick1sIntervals();
    await flushMicrotasks();
    env.tick1sIntervals();
    await flushMicrotasks();

    const autoReqs = env.requests.filter((r) => r.method === "POST" && r.url.startsWith("/api/call/upgrade_video") && r.body && r.body.call_id === "103" && r.body.action === "reject");
    assert.equal(autoReqs.length, 1, "expected exactly 1 auto-reject POST on 30s expiry");
  });

  it("2. app.js: voice call shows Chuyen sang video (non-macOS & macOS data-ctrl='upgrade_video' without cam/swap/fs), outgoing timeout/rejected/accepted", async () => {
    // Non-macOS voice call
    const voiceNonMac = {
      call_id: "201",
      thread_id: "u-hoa",
      peer: "Hoa",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 4, rtp_rx: 4, video_rx: 0 } },
    };
    const env = createMainAppHarness({ desktop: "", uid: "accA", nowMs: 1000000, activeCall: voiceNonMac });
    await flushMicrotasks();
    env.hook.S.desktop = "";
    env.hook.S.uid = "accA";
    env.hook.S.calls.active = voiceNonMac;
    env.hook.S.cm.id = "201";
    env.hook.S.cm.loaded = true;
    env.hook.S.cm.standbyCamera = true;
    env.hook.renderCallCard();

    const card = env.getEl("callcard");
    const reqBtn = env.findOne(card, 'button.tg.vup-btn[data-vup-act="request"]');
    assert.ok(reqBtn, "expected Chuyen sang video button on non-macOS voice call");
    assert.match(reqBtn.textContent, /Chuyển sang video/);
    reqBtn.click();
    await flushMicrotasks();

    const reqCall = env.requests.find((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accA" && r.body && r.body.call_id === "201" && r.body.action === "request");
    assert.ok(reqCall, "expected action: 'request' POST on click");
    const waitBox = env.findOne(card, '.vup-box.vup-wait[data-vup="outgoing"]');
    assert.ok(waitBox, "expected outgoing pending box");
    assert.match(waitBox.textContent, /Đang chờ bên kia đồng ý bật video/);

    // Outgoing timeout toast once
    env.hook.applyVideoUpgradeEvent("video_upgrade_response", { call_id: "201", direction: "out", status: "timeout", requested_at: 1000 });
    env.hook.renderCallCard();
    assert.equal(env.toastLog.filter((m) => /Bên kia không phản hồi/.test(m)).length, 1);

    // Outgoing rejected toast once
    env.hook.applyVideoUpgradeEvent("video_upgrade_response", { call_id: "201", direction: "out", status: "rejected", requested_at: 1005 });
    env.hook.renderCallCard();
    assert.equal(env.toastLog.filter((m) => m === "Bên kia đã từ chối bật video").length, 1);

    // Outgoing accepted toast + transition to video
    env.hook.applyVideoUpgradeEvent("video_upgrade_response", { call_id: "201", direction: "out", status: "accepted", requested_at: 1010 });
    assert.equal(env.hook.S.calls.active.type, "video");
    assert.equal(env.toastLog.filter((m) => m === "Đã chuyển sang cuộc gọi video").length, 1);

    // macOS voice call: data-ctrl="upgrade_video", data-mode="voice", no cam/swap/fs
    const voiceMac = {
      call_id: "202",
      thread_id: "u-mac",
      peer: "Mac Peer",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 4, rtp_rx: 4, video_rx: 0 } },
    };
    const macEnv = createMainAppHarness({ desktop: "macos", uid: "accM", nowMs: 1000000, activeCall: voiceMac });
    await flushMicrotasks();
    macEnv.hook.S.desktop = "macos";
    macEnv.hook.S.uid = "accM";
    macEnv.hook.S.calls.active = voiceMac;
    macEnv.hook.S.cm.id = "202";
    macEnv.hook.S.cm.loaded = true;
    macEnv.hook.S.cm.standbyCamera = true;
    macEnv.hook.renderCallCard();

    const macCard = macEnv.getEl("callcard");
    const bar = macEnv.findOne(macCard, '.zcall-bar[data-mode="voice"]');
    assert.ok(bar, "expected data-mode='voice' bar on macOS");
    assert.equal(macEnv.findOne(bar, '[data-ctrl="cam"]'), null);
    assert.equal(macEnv.findOne(bar, '[data-pick="cam"]'), null);
    assert.equal(macEnv.findOne(bar, '[data-ctrl="swap"]'), null);
    assert.equal(macEnv.findOne(bar, '[data-ctrl="fs"]'), null);
    const macUpBtn = macEnv.findOne(bar, '[data-ctrl="upgrade_video"]');
    assert.ok(macUpBtn, "expected data-ctrl='upgrade_video' button on macOS voice call");
    macUpBtn.click();
    await flushMicrotasks();
    assert.ok(macEnv.requests.some((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accM" && r.body && r.body.call_id === "202" && r.body.action === "request"));
  });

  it("3. call.js: /call?account=accB renders prompt & Chuyen sang video, pins ?account=accB, and starts video on accept", async () => {
    const callHtml = fs.readFileSync(CALL_HTML_PATH, "utf8");
    assert.match(callHtml, /id="cw-vup"/, "call.html must include #cw-vup");

    const voiceCall = {
      call_id: "301",
      thread_id: "u-b",
      peer: "Khách B",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 2, rtp_rx: 2, video_rx: 0 } },
    };
    const env = createCallHarness({ search: "?account=accB", nowMs: 1000000, activeCall: voiceCall });
    await flushMicrotasks();

    env.hook.S.call = voiceCall;
    env.hook.S.cm.id = "301";
    env.hook.S.cm.loaded = true;
    env.hook.S.cm.standbyCamera = true;
    env.hook.render();

    const toggles = env.getEl("cw-toggles");
    const reqBtn = env.findOne(toggles, '[data-vup-act="request"]');
    assert.ok(reqBtn, "expected Chuyen sang video button in /call");
    assert.match(reqBtn.textContent, /Chuyển sang video/);
    reqBtn.click();
    await flushMicrotasks();

    const reqPost = env.requests.find((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.action === "request");
    assert.ok(reqPost, "expected ?account=accB on upgrade_video request");

    // Incoming prompt -> accept -> starts video
    voiceCall.diag = { video_upgrade: { direction: "in", status: "pending", requested_at: 1000, expires_at: 1030 } };
    env.hook.renderVideoUpgrade(voiceCall);

    const vupBox = env.getEl("cw-vup");
    assert.equal(vupBox.hidden, false);
    assert.match(vupBox.textContent, /Khách B muốn bật video/);

    const okBtn = env.findOne(vupBox, '[data-vup-act="accept"]');
    assert.ok(okBtn);
    voiceCall.type = "video";
    voiceCall.diag.video_upgrade.status = "accepted";
    okBtn.click();
    await flushMicrotasks();

    const accPost = env.requests.find((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.action === "accept");
    assert.ok(accPost, "expected accept POST with ?account=accB");
    assert.match(env.getEl("cw-vview").src, /\/api\/call\/video\/view\?.*account=accB/, "expected startVideo to open video view pinned to accB");

    // 30s expiry auto-rejects in call.js
    const voiceCall2 = {
      call_id: "302",
      thread_id: "u-c",
      peer: "Khách C",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 2, rtp_rx: 2, video_rx: 0 } },
      diag: { video_upgrade: { direction: "in", status: "pending", requested_at: 1000, expires_at: 1030 } },
    };
    env.setActiveCall(voiceCall2);
    env.hook.S.call = voiceCall2;
    env.hook.S.cm.id = "302";
    env.hook.S.cm.loaded = true;
    env.hook.S.cm.standbyCamera = true;
    env.hook.render();
    env.setNowMs(1030 * 1000);
    env.tick1sIntervals();
    await flushMicrotasks();
    assert.ok(env.requests.some((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.call_id === "302" && r.body.action === "reject"));
  });

  it("4. call-video.js: /call-video?account=accB renders #cv-vup prompt and sends accept/reject with ?account=accB", async () => {
    const cvHtml = fs.readFileSync(CALL_VIDEO_HTML_PATH, "utf8");
    assert.match(cvHtml, /id="cv-vup"/, "call-video.html must include #cv-vup");

    const videoCall = {
      call_id: "401",
      thread_id: "u-v",
      peer: "Video Peer",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 3, rtp_rx: 3, video_rx: 0 } },
      diag: { video_upgrade: { direction: "in", status: "pending", requested_at: 1000, expires_at: 1030 } },
    };
    const env = createCallVideoHarness({ search: "?call_id=401&account=accB", nowMs: 1000000, activeCall: videoCall });
    await flushMicrotasks();

    const vupBox = env.getEl("cv-vup");
    assert.equal(vupBox.hidden, false);
    assert.match(vupBox.textContent, /Video Peer muốn bật video/);

    const okBtn = env.findOne(vupBox, '[data-vup-act="accept"]');
    assert.ok(okBtn);
    videoCall.diag.video_upgrade.status = "accepted";
    okBtn.click();
    await flushMicrotasks();
    assert.ok(env.requests.some((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.call_id === "401" && r.body.action === "accept"));

    // Reject flow + endAndClose hides #cv-vup
    videoCall.diag.video_upgrade = { direction: "in", status: "pending", requested_at: 1010, expires_at: 1040 };
    env.hook.renderVideoUpgrade(videoCall);
    assert.equal(vupBox.hidden, false);
    const noBtn = env.findOne(vupBox, '[data-vup-act="reject"]');
    assert.ok(noBtn);
    videoCall.diag.video_upgrade.status = "rejected";
    noBtn.click();
    await flushMicrotasks();
    assert.ok(env.requests.some((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.call_id === "401" && r.body.action === "reject"));

    env.hook.endAndClose();
    assert.equal(vupBox.hidden, true);
  });

  it("5. static/app.html & static/app.js: #call-vup-box exists, #btn-upgrade-video hides on group/video, and renderCallMedia supports { direction, status, reason, at }", async () => {
    const legacyHtml = fs.readFileSync(LEGACY_HTML_PATH, "utf8");
    const legacyJs = fs.readFileSync(LEGACY_JS_PATH, "utf8");
    assert.match(legacyHtml, /id="call-vup-box"/);
    assert.match(legacyJs, /\$\("btn-upgrade-video"\)\.onclick\s*=\s*\(\)\s*=>\s*mediaCall\("\/api\/call\/upgrade_video",\s*\{\s*action:\s*"request"\s*\},\s*"Đang chờ bên kia đồng ý bật video…"\)/);

    for (const account of ["accA", "accB"]) {
    const requests = [];
    const { makeEl } = makeMockDom();
    const els = new Map();
    const getEl = (id) => {
      if (!els.has(id)) {
        const el = makeEl(id);
        el.reset = () => {};
        el.querySelector = () => makeEl("", "span");
        el.querySelectorAll = () => [];
        els.set(id, el);
      }
      return els.get(id);
    };
    let nowMs = 1010 * 1000;
    class FakeDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const sandbox = {
      console, Math, Date: FakeDate, JSON, Object, Array, Map, Set, Promise, Error, RegExp, Number, String, Boolean,
      URLSearchParams, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
      setTimeout: () => 1, clearTimeout: () => {}, setInterval: () => 1, clearInterval: () => {},
      document: {
        hidden: false,
        getElementById: getEl,
        createElement: (tag) => makeEl("", tag),
        createTextNode: (t) => ({ nodeType: 3, nodeValue: String(t ?? ""), textContent: String(t ?? "") }),
        addEventListener() {},
        removeEventListener() {},
      },
      localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
      location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/classic?account=" + account, search: "?account=" + account, pathname: "/classic", protocol: "http:" },
      addEventListener() {},
      removeEventListener() {},
      fetch: async (url, opts = {}) => {
        requests.push({ url, method: opts.method || "GET", body: opts.body && JSON.parse(opts.body) });
        const selected = new URLSearchParams(url.split("?")[1] || "").get("account");
        const id = selected === "accB" ? "502" : "501";
        return { ok: true, status: 200, json: async () => ({ ok: true, login: false,
          friends: { rows: [] }, groups: { rows: [] }, calls: [], active: {
            call_id: id, peer: selected || "default", type: "user", status: "answered",
            diag: { video_upgrade: { direction: "in", status: "pending", at: 1000 } },
          } }) };
      },
    };
    sandbox.window = sandbox;
    sandbox.self = sandbox;
    sandbox.globalThis = sandbox;
    vm.createContext(sandbox);
    vm.runInContext(legacyJs + "\nthis.__TEST_RENDER_CALL_MEDIA__ = renderCallMedia; this.__TEST_LOAD_CALLS__ = loadCalls; renderCalls = () => {}; renderCallDetail = () => {};", sandbox);

    const renderCallMedia = sandbox.__TEST_RENDER_CALL_MEDIA__;
    await sandbox.__TEST_LOAD_CALLS__();
    assert.ok(requests.some((r) => r.url === "/api/calls?account=" + account));
    vm.runInContext("renderCallMedia(callsData.active)", sandbox);
    assert.match(getEl("call-vup-box").textContent, new RegExp(account + " muốn bật video"));
    getEl("call-vup-box").children[1].click();
    await flushMicrotasks();
    assert.ok(requests.some((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=" + account
      && r.body.call_id === (account === "accB" ? "502" : "501") && r.body.action === "accept"));
    getEl("call-vup-box").children[2].click();
    await flushMicrotasks();
    assert.ok(requests.some((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=" + account
      && r.body.action === "reject"));
    // Incoming backend payload { direction, status, reason, at } without requested_at/expires_at/timeout_s -> 20s remaining
    renderCallMedia({
      call_id: "501",
      type: "user",
      peer: "Khách D",
      status: "answered",
      diag: { video_upgrade: { direction: "in", status: "pending", reason: "", at: 1000 } },
    });
    assert.equal(getEl("btn-upgrade-video").hidden, false);
    assert.equal(getEl("btn-upgrade-video").disabled, true);
    assert.equal(getEl("call-vup-box").hidden, false);
    assert.match(getEl("call-vup-box").textContent, /Khách D muốn bật video \(20s\)/);

    // Millisecond `at` timestamp also normalizes properly
    nowMs = 1700000015000;
    renderCallMedia({
      call_id: "502",
      type: "user",
      peer: "Khách E",
      status: "answered",
      diag: { video_upgrade: { direction: "in", status: "pending", reason: "", at: 1700000000000 } },
    });
    assert.match(getEl("call-vup-box").textContent, /Khách E muốn bật video \(15s\)/);

    // Group call & video call hide #btn-upgrade-video and #call-vup-box
    renderCallMedia({
      call_id: "503",
      type: "group",
      peer: "Nhóm F",
      status: "answered",
      diag: { video_upgrade: { direction: "in", status: "pending", reason: "", at: 1700000000 } },
    });
    assert.equal(getEl("btn-upgrade-video").hidden, true);
    assert.equal(getEl("call-vup-box").hidden, true);

    renderCallMedia({ call_id: "504", type: "video", peer: "Video G", status: "answered" });
    assert.equal(getEl("btn-upgrade-video").hidden, true);
    }
  });

  it("6. Backend { direction, status, reason, at } payload & repeat-request cycle (no optimistic shadowing or stale suppression)", async () => {
    // --- A. app.js: backend `at` payload + repeat-request cycle + toggleMedia delegation + call-switch guard ---
    let staleBackendCalls = true;
    const callA = {
      call_id: "601",
      thread_id: "u-a",
      peer: "Peer A",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 4, rtp_rx: 4, video_rx: 0 } },
      diag: { video_upgrade: { direction: "out", status: "rejected", reason: "rejected", at: 1000 } },
    };
    const appEnv = createMainAppHarness({
      uid: "accA",
      nowMs: 1005 * 1000,
      getActive: () => (staleBackendCalls ? callA : Object.assign({}, callA, { diag: { video_upgrade: { direction: "out", status: "pending", reason: "", at: 1010 } } })),
    });
    await flushMicrotasks();
    appEnv.hook.S.uid = "accA";
    appEnv.hook.S.calls.active = callA;
    appEnv.hook.S.cm.id = "601";
    appEnv.hook.S.cm.loaded = true;
    appEnv.hook.S.cm.standbyCamera = true;
    appEnv.hook.renderCallCard();
    assert.equal(appEnv.toastLog.filter((m) => m === "Bên kia đã từ chối bật video").length, 1);

    // 2nd request at t=1010 via Chuyển sang video button (toggleMedia("video") must stay decoupled on voice calls) while /api/calls still returns old rejected { at: 1000 }
    appEnv.setNowMs(1010 * 1000);
    await appEnv.hook.toggleMedia("video");
    await flushMicrotasks();
    assert.equal(appEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accA" && r.body && r.body.action === "request").length, 0, "toggleMedia('video') on voice call must NOT trigger upgrade_video");
    const camToggle = appEnv.findOne(appEnv.getEl("callcard"), 'button.tg.vup-btn[data-vup-act="request"]');
    assert.ok(camToggle, "expected Chuyển sang video button");
    camToggle.click();
    await flushMicrotasks();
    assert.equal(appEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accA" && r.body && r.body.action === "request").length, 1);
    const outBox = appEnv.findOne(appEnv.getEl("callcard"), '.vup-box.vup-wait[data-vup="outgoing"]');
    assert.ok(outBox, "optimistic outgoing pending box must NOT be shadowed by stale diag.video_upgrade at:1000");

    // Duplicate Chuyển sang video click while pending must be skipped
    const camToggle2 = appEnv.findOne(appEnv.getEl("callcard"), 'button.tg.vup-btn[data-vup-act="request"]');
    camToggle2.click();
    await flushMicrotasks();
    assert.equal(appEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accA" && r.body && r.body.action === "request").length, 1);

    // 2nd rejection with new `at: 1010` must notify again
    appEnv.hook.applyVideoUpgradeEvent("video_upgrade_response", { call_id: "601", direction: "out", status: "rejected", reason: "rejected", at: 1010 });
    assert.equal(appEnv.toastLog.filter((m) => m === "Bên kia đã từ chối bật video").length, 2);

    // Incoming `{ direction, status, reason, at }` SSE without requested_at/expires_at/timeout_s -> 30s countdown & auto-reject
    appEnv.hook.connectSse();
    const es = appEnv.eventSources[appEnv.eventSources.length - 1];
    appEnv.setNowMs(1020 * 1000);
    es.emit("video_upgrade_request", { type: "video_upgrade_request", call_id: "601", direction: "in", status: "pending", reason: "", at: 1020 });
    const inBox = appEnv.findOne(appEnv.getEl("callcard"), '.vup-box[data-vup="incoming"]');
    assert.ok(inBox);
    assert.match(inBox.textContent, /\(30s\)/);
    appEnv.setNowMs(1050 * 1000);
    appEnv.tick1sIntervals();
    await flushMicrotasks();
    assert.equal(appEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accA" && r.body && r.body.action === "reject").length, 1);

    // Medium #8: respondVideoUpgrade call-switch guard in app.js
    let resolveSlowApp;
    const callSwitch1 = { call_id: "602", thread_id: "u-1", peer: "One", type: "user", status: "answered", answered_at: 990, media: { settling: false, counters: {} }, diag: { video_upgrade: { direction: "in", status: "pending", at: 1060 } } };
    const callSwitch2 = { call_id: "603", thread_id: "u-2", peer: "Two", type: "user", status: "answered", answered_at: 1065, media: { settling: false, counters: {} } };
    const switchAppEnv = createMainAppHarness({
      uid: "accA",
      nowMs: 1060 * 1000,
      activeCall: callSwitch1,
      onFetch: (u) => (u.startsWith("/api/call/upgrade_video") ? new Promise((res) => { resolveSlowApp = () => res({ ok: true, status: 200, json: async () => ({ ok: true }) }); }) : null),
    });
    await flushMicrotasks();
    switchAppEnv.hook.S.uid = "accA";
    switchAppEnv.hook.S.calls.active = callSwitch1;
    switchAppEnv.hook.S.cm.id = "602";
    switchAppEnv.hook.S.cm.loaded = true;
    switchAppEnv.hook.S.cm.standbyCamera = true;
    switchAppEnv.hook.renderCallCard();
    const slowRespP = switchAppEnv.hook.respondVideoUpgrade(true);
    switchAppEnv.setActiveCall(callSwitch2);
    switchAppEnv.hook.S.calls.active = callSwitch2;
    switchAppEnv.hook.renderCallCard();
    resolveSlowApp();
    await slowRespP;
    assert.equal(switchAppEnv.hook.S.calls.active.call_id, "603");
    assert.equal(switchAppEnv.hook.S.calls.active.type, "user", "stale respondVideoUpgrade must not mutate new call type");

    // --- B. call.js: backend `at` payload, repeat-request cycle, toggleMedia delegation, call-switch guard ---
    const callWinCall = {
      call_id: "701",
      thread_id: "u-cw",
      peer: "CW Peer",
      type: "user",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_rx: 2 } },
      diag: { video_upgrade: { direction: "out", status: "rejected", reason: "rejected", at: 1000 } },
    };
    const callEnv = createCallHarness({ search: "?account=accB", nowMs: 1005 * 1000, activeCall: callWinCall });
    await flushMicrotasks();
    callEnv.hook.S.call = callWinCall;
    callEnv.hook.S.cm.id = "701";
    callEnv.hook.S.cm.loaded = true;
    callEnv.hook.S.cm.standbyCamera = true;
    callEnv.hook.render();
    assert.equal(callEnv.toastLog.filter((m) => m === "Bên kia đã từ chối bật video").length, 1);

    // 2nd request at t=1010 via toggleMedia("video") while /api/calls still returns old rejected { at: 1000 }
    callEnv.setNowMs(1010 * 1000);
    await callEnv.hook.toggleMedia("video");
    await flushMicrotasks();
    assert.equal(callEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.action === "request").length, 1);
    const cwOut = callEnv.findOne(callEnv.getEl("cw-vup"), '.vup-box.vup-wait[data-vup="outgoing"]');
    assert.ok(cwOut, "call.js optimistic pending box must NOT be shadowed by stale diag.video_upgrade at:1000");

    // Duplicate toggleMedia("video") while pending must be skipped
    await callEnv.hook.toggleMedia("video");
    await flushMicrotasks();
    assert.equal(callEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.action === "request").length, 1);

    // 2nd rejection with new `at: 1010` notifies again
    callWinCall.diag.video_upgrade = { direction: "out", status: "rejected", reason: "rejected", at: 1010 };
    callEnv.hook.render();
    assert.equal(callEnv.toastLog.filter((m) => m === "Bên kia đã từ chối bật video").length, 2);

    // Incoming `{ direction, status, reason, at }` -> 30s auto-reject
    callWinCall.diag.video_upgrade = { direction: "in", status: "pending", reason: "", at: 1020 };
    callEnv.setNowMs(1020 * 1000);
    callEnv.hook.render();
    assert.match(callEnv.getEl("cw-vup").textContent, /\(30s\)/);
    callEnv.setNowMs(1050 * 1000);
    callEnv.tick1sIntervals();
    await flushMicrotasks();
    assert.equal(callEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.action === "reject").length, 1);

    // High #6: respondVideoUpgrade(true) call-switch guard in call.js
    let resolveSlowCall;
    const cwSwitch1 = { call_id: "702", thread_id: "u-s1", peer: "S1", type: "user", status: "answered", answered_at: 990, media: { settling: false, counters: {} }, diag: { video_upgrade: { direction: "in", status: "pending", at: 1060 } } };
    const cwSwitch2 = { call_id: "703", thread_id: "u-s2", peer: "S2", type: "user", status: "answered", answered_at: 1065, media: { settling: false, counters: {} } };
    const switchCallEnv = createCallHarness({
      search: "?account=accB",
      nowMs: 1060 * 1000,
      activeCall: cwSwitch1,
      onFetch: (u) => (u.startsWith("/api/call/upgrade_video") ? new Promise((res) => { resolveSlowCall = () => res({ ok: true, status: 200, json: async () => ({ ok: true }) }); }) : null),
    });
    await flushMicrotasks();
    switchCallEnv.hook.S.call = cwSwitch1;
    switchCallEnv.hook.S.cm.id = "702";
    switchCallEnv.hook.S.cm.loaded = true;
    switchCallEnv.hook.S.cm.standbyCamera = true;
    switchCallEnv.hook.render();
    const cwSlowP = switchCallEnv.hook.respondVideoUpgrade(true);
    switchCallEnv.setActiveCall(cwSwitch2);
    switchCallEnv.hook.S.call = cwSwitch2;
    switchCallEnv.hook.render();
    resolveSlowCall();
    await cwSlowP;
    assert.equal(switchCallEnv.hook.S.call.call_id, "703");
    assert.equal(switchCallEnv.hook.S.call.type, "user", "stale respondVideoUpgrade must not mutate new call in call.js");
    assert.equal(switchCallEnv.getEl("cw-vview").src, "", "stale respondVideoUpgrade must not startVideo for switched call");

    // --- C. call-video.js: backend `at` payload, repeat incoming request not suppressed, error UI, DOM preservation ---
    let failNextCvUpgrade = true;
    const cvCall = {
      call_id: "801",
      thread_id: "u-cv",
      peer: "CV Peer",
      type: "video",
      status: "answered",
      answered_at: 990,
      media: { settling: false, counters: { rtp_tx: 3, rtp_rx: 3, video_rx: 1 } },
      diag: { video_upgrade: { direction: "in", status: "pending", reason: "", at: 1000 } },
    };
    const cvEnv = createCallVideoHarness({
      search: "?call_id=801&account=accB",
      nowMs: 1000 * 1000,
      activeCall: cvCall,
      onFetch: (u) => {
        if (u.startsWith("/api/call/upgrade_video") && failNextCvUpgrade) {
          return { ok: false, status: 409, json: async () => ({ ok: false, error: "upgrade_failed" }) };
        }
        return null;
      },
    });
    await flushMicrotasks();

    const cvBox = cvEnv.getEl("cv-vup");
    assert.equal(cvBox.hidden, false);
    assert.match(cvBox.textContent, /CV Peer muốn bật video \(30s\)/);

    // Low #14: polling with unchanged state preserves button node and only updates .vup-cd
    const okBtnBefore = cvEnv.findOne(cvBox, '[data-vup-act="accept"]');
    cvEnv.setNowMs(1005 * 1000);
    cvEnv.hook.renderVideoUpgrade(cvCall);
    const okBtnAfter = cvEnv.findOne(cvBox, '[data-vup-act="accept"]');
    assert.equal(okBtnAfter, okBtnBefore, "renderVideoUpgrade must not rebuild DOM when only countdown changes");
    assert.match(cvBox.textContent, /\(25s\)/);

    // Medium #10: error response shows .vup-err and keeps prompt visible (no S.vupLocalStatus suppression)
    okBtnAfter.click();
    await flushMicrotasks();
    const errEl = cvEnv.findOne(cvBox, ".vup-err");
    assert.ok(errEl, "expected visible .vup-err on upgrade_video failure");
    assert.match(errEl.textContent, /upgrade_failed/);
    assert.equal(cvBox.hidden, false);

    // Succeeding reject on 1st request (`at: 1000`) hides prompt, then 2nd incoming request (`at: 1010`) MUST show again!
    failNextCvUpgrade = false;
    const noBtn1 = cvEnv.findOne(cvBox, '[data-vup-act="reject"]');
    assert.ok(noBtn1);
    cvCall.diag.video_upgrade.status = "rejected";
    noBtn1.click();
    await flushMicrotasks();
    assert.equal(cvBox.hidden, true);

    cvCall.diag.video_upgrade = { direction: "in", status: "pending", reason: "", at: 1010 };
    cvEnv.setNowMs(1010 * 1000);
    cvEnv.hook.renderVideoUpgrade(cvCall);
    assert.equal(cvBox.hidden, false, "2nd incoming request with new `at` must NOT be hidden by 1st request S.vupLocalStatus");
    assert.match(cvBox.textContent, /\(30s\)/);

    // 30s expiry auto-rejects using `at`
    cvEnv.setNowMs(1040 * 1000);
    cvEnv.tick1sIntervals();
    await flushMicrotasks();
    assert.equal(cvEnv.requests.filter((r) => r.url === "/api/call/upgrade_video?account=accB" && r.body && r.body.action === "reject").length, 2);
  });
});
