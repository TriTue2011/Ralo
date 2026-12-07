"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const SSE_JS_PATH = path.join(ROOT, "static/zalo/sse.js");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");
const CALL_JS_PATH = path.join(ROOT, "static/zalo/call.js");
const CALL_VIDEO_JS_PATH = path.join(ROOT, "static/zalo/call-video.js");

const flushMicrotasks = async (rounds = 15) => {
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

function makeMockDom() {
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
    let imgSrc = "";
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
      get src() { return imgSrc; },
      set src(v) {
        imgSrc = String(v ?? "");
        if (!imgSrc || imgSrc.startsWith("data:image/gif")) {
          this.naturalWidth = 0;
          this.naturalHeight = 0;
        }
      },
      href: "",
      type: "",
      title: "",
      naturalWidth: 0,
      naturalHeight: 0,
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
      replaceWith(n) {
        if (!this.parentNode) return;
        const idx = this.parentNode.children.indexOf(this);
        if (idx >= 0) {
          if (n && typeof n === "object") { n.parentNode = this.parentNode; n.parentElement = this.parentNode; }
          this.parentNode.children.splice(idx, 1, n);
        }
        this.parentNode = null;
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
      click() { this.dispatchEvent({ type: "click" }); },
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

function makeTimerRegistry() {
  let nextTimerId = 1;
  let nextIntervalId = 1;
  const timers = new Map();
  const intervals = new Map();
  return {
    timers,
    intervals,
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, ms });
      return id;
    },
    clearTimeout: (id) => {
      if (id !== undefined && id !== null) timers.delete(id);
    },
    setInterval: (fn, ms = 0) => {
      const id = nextIntervalId++;
      intervals.set(id, { id, fn, ms });
      return id;
    },
    clearInterval: (id) => {
      if (id !== undefined && id !== null) intervals.delete(id);
    },
    fireTimersByDelay: (ms) => {
      const list = [...timers.values()].filter((t) => t.ms === ms);
      for (const t of list) {
        timers.delete(t.id);
        t.fn();
      }
      return list.length;
    },
    fireIntervalsByDelay: (ms) => {
      const list = [...intervals.values()].filter((it) => it.ms === ms);
      for (const it of list) it.fn();
      return list.length;
    },
    countTimers: (ms) => [...timers.values()].filter((t) => t.ms === ms).length,
    countIntervals: (ms) => [...intervals.values()].filter((it) => it.ms === ms).length,
  };
}

function createCallHarness(opts = {}) {
  const { makeEl, findAll, findOne } = makeMockDom();
  const elements = new Map();
  const body = makeEl("body", "body");
  for (const id of ["cw", "cw-nm", "cw-st", "cw-tm", "cw-stage", "cw-vbox", "cw-vview", "cw-wait", "cw-panel", "cw-vup", "cw-toggles", "cw-gains", "cw-acts", "cw-toast"]) {
    const el = makeEl(id, id === "cw-vview" ? "img" : "div");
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
  const reg = makeTimerRegistry();
  const images = [];
  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }
  class FakeImage {
    constructor() { this.src = ""; this.onload = null; this.onerror = null; this.naturalWidth = 0; this.naturalHeight = 0; images.push(this); }
  }
  let activeCall = opts.activeCall || null;
  const fetchImpl = async (url) => {
    const u = String(url);
    if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: [] }) };
    if (u.startsWith("/api/call/media")) return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false }, gain: { mic: 100, speaker: 100 } }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };
  const sandbox = {
    console, Math, Date: FakeDate, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp,
    Number, String, Boolean, URLSearchParams, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    Image: FakeImage,
    setTimeout: reg.setTimeout, clearTimeout: reg.clearTimeout,
    setInterval: reg.setInterval, clearInterval: reg.clearInterval,
    document,
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/call", search: "", pathname: "/call", protocol: "http:" },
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
  assert.ok(hook);
  return {
    hook,
    getEl: (id) => elements.get(id),
    images,
    setActiveCall: (c) => { activeCall = c; },
    ...reg,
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
    const tag = (id === "cv-remote" || id === "cv-self-img") ? "img" : "div";
    const el = makeEl(id, tag);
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
  const reg = makeTimerRegistry();
  const images = [];
  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }
  class FakeImage {
    constructor() { this.src = ""; this.onload = null; this.onerror = null; this.naturalWidth = 0; this.naturalHeight = 0; images.push(this); }
  }
  let activeCall = opts.activeCall || null;
  const fetchImpl = async (url) => {
    const u = String(url);
    if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ uid: "accB", login: true }) };
    if (u.startsWith("/api/svc/get_my_profile")) return { ok: true, status: 200, json: async () => ({ data: { displayName: "Me" } }) };
    if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: [] }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };
  const sandbox = {
    console, Math, Date: FakeDate, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp,
    Number, String, Boolean, URLSearchParams, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    Image: FakeImage,
    setTimeout: reg.setTimeout, clearTimeout: reg.clearTimeout,
    setInterval: reg.setInterval, clearInterval: reg.clearInterval,
    document,
    navigator: {},
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/call-video", search: "", pathname: "/call-video", protocol: "http:" },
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
  assert.ok(hook);
  return {
    hook,
    getEl: (id) => elements.get(id),
    images,
    setActiveCall: (c) => { activeCall = c; },
    ...reg,
  };
}

function createMainAppHarness(opts = {}) {
  const { makeEl, findAll, findOne } = makeMockDom();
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

  const document = {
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
    addEventListener() {},
    removeEventListener() {},
  };

  let nowMs = opts.nowMs ?? 1000000;
  const reg = makeTimerRegistry();
  const images = [];
  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }
  class FakeImage {
    constructor() { this.src = ""; this.onload = null; this.onerror = null; this.naturalWidth = 0; this.naturalHeight = 0; images.push(this); }
  }
  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; this.readyState = 1; }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    close() { this.readyState = 2; }
  }
  class MockAudioContext {
    constructor() { this.sampleRate = 48000; this.state = "running"; this.destination = {}; }
    resume() { return Promise.resolve(); }
    close() { return Promise.resolve(); }
  }

  let activeCall = opts.activeCall || null;
  const fetchImpl = async (url) => {
    const u = String(url);
    if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ desktop: opts.desktop || "", logged_in: true }) };
    if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ uid: "accA", login: true, sync: "running", client: "pc" }) };
    if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: [] }) };
    if (u.startsWith("/api/call/media")) return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false }, gain: { mic: 100, speaker: 100 } }) };
    if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (u.startsWith("/api/conversations")) return { ok: true, status: 200, json: async () => ({ rows: [] }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  const sandbox = {
    console, Math, Date: FakeDate, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp,
    Number, String, Boolean, URLSearchParams, Intl, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    Image: FakeImage,
    setTimeout: reg.setTimeout, clearTimeout: reg.clearTimeout,
    setInterval: reg.setInterval, clearInterval: reg.clearInterval,
    requestAnimationFrame: () => 1, cancelAnimationFrame: () => {},
    innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
    addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; },
    document,
    navigator: { mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }) }, clipboard: { writeText: async () => {} } },
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
    AudioContext: MockAudioContext, webkitAudioContext: MockAudioContext,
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
    open: () => null, close: () => {}, confirm: () => true, alert: () => {}, prompt: () => "",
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
  assert.ok(hook);
  return {
    hook,
    getEl: (id) => elements.get(id),
    findOne,
    images,
    setActiveCall: (c) => { activeCall = c; },
    ...reg,
  };
}

describe("ralo-cam-den video waiting, Safari 15 probe, upgrade, and peer camera off", () => {
  it("1. call.js: stays waiting when peer sends no video, turns .on on onload or 250ms Safari 15 naturalWidth probe, upgrades on peer_video.on, and removes .on on peer_video.on true -> false", async () => {
    const env = createCallHarness();
    await flushMicrotasks();

    // (a) Peer NOT sending video (naturalWidth === 0, no onload, snapshot fails)
    const box = env.getEl("cw-vbox");
    const img = env.getEl("cw-vview");
    const waitEl = env.getEl("cw-wait");

    env.hook.S.call = {
      call_id: "c-wait-1",
      thread_id: "u1",
      peer: "Khach 1",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 1, video_rx: 0 } },
    };
    env.hook.render();

    assert.equal(box.classList.contains("on"), false, "cw-vbox must not have .on before frame arrives");
    assert.equal(waitEl.textContent, "Đang chờ hình…");
    assert.equal(env.countIntervals(250), 1, "250ms probeTimer must start");
    assert.equal(env.countTimers(6000), 1, "6000ms fallback timer must be armed");

    // 250ms probe with naturalWidth === 0 keeps waiting
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), false);
    assert.equal(waitEl.textContent, "Đang chờ hình…");

    // 6000ms fallback triggers snap mode; snapshot errors keep waiting
    assert.equal(env.fireTimersByDelay(6000), 1);
    assert.equal(env.hook.S.vid.mode, "snap");
    assert.equal(env.countIntervals(250), 0, "probeTimer must stop on fallback");
    assert.ok(env.images.length >= 1, "snapshot Image must be created");
    env.images.at(-1).onerror();
    assert.equal(box.classList.contains("on"), false);
    assert.equal(waitEl.textContent, "Đang chờ hình…");

    // (b1) Peer sending video via onload
    env.hook.S.call = {
      call_id: "c-load-2",
      thread_id: "u1",
      peer: "Khach 2",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 1, video_rx: 1 } },
    };
    env.hook.render();
    assert.equal(box.classList.contains("on"), false);
    assert.equal(env.countIntervals(250), 1);
    assert.equal(env.countTimers(6000), 1);

    img.onload();
    assert.equal(box.classList.contains("on"), true, "onload must add .on");
    assert.equal(env.countTimers(6000), 0, "onload must clear 6s fallback timer");
    assert.equal(env.countIntervals(250), 0, "onload must stop 250ms probeTimer");

    // (b2) Safari 15 painted frame (naturalWidth > 0 without onload), including after 3000ms error retry
    img.naturalWidth = 0;
    img.naturalHeight = 0;
    env.hook.S.call = {
      call_id: "c-safari-3",
      thread_id: "u1",
      peer: "Khach 3",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 1, video_rx: 1 } },
    };
    env.hook.render();
    assert.equal(box.classList.contains("on"), false);

    // Simulate first stream error -> stops probe, schedules 3000ms retry
    img.onerror();
    assert.equal(env.countIntervals(250), 0, "onerror must stop probeTimer");
    assert.equal(env.countTimers(3000), 1, "onerror must schedule 3000ms retry");
    env.fireTimersByDelay(3000);
    assert.equal(env.countIntervals(250), 1, "3000ms retry must restart probeTimer");
    assert.equal(env.countTimers(6000), 1, "3000ms retry must re-arm 6000ms fallback");

    // Safari 15 paints frame without firing onload
    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true, "250ms probe must add .on when naturalWidth/Height > 0");
    assert.equal(env.countTimers(6000), 0, "probe markReady must clear 6s fallback timer");
    assert.equal(env.countIntervals(250), 0, "probe markReady must clear probeTimer");

    // (c) Voice -> video upgrade via media.peer_video.on: true (type still "user", video_rx: 0)
    env.hook.S.call = null;
    env.hook.render();
    img.naturalWidth = 0;
    img.naturalHeight = 0;
    const upCall = {
      call_id: "c-up-4",
      thread_id: "u1",
      peer: "Khach 4",
      type: "user",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 5, video_rx: 0 }, peer_video: { on: false } },
    };
    env.hook.S.call = upCall;
    env.hook.render();
    assert.equal(env.hook.S.vid, null, "voice call without peer_video.on must not startVideo");

    upCall.media.peer_video.on = true;
    env.hook.render();
    assert.ok(env.hook.S.vid && env.hook.S.vid.id === "c-up-4", "peer_video.on: true must open remote video view");
    assert.equal(box.classList.contains("on"), false, "remains waiting until frame arrives");
    assert.equal(waitEl.textContent, "Đang chờ hình…");

    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true, "adds .on once frame arrives after upgrade");

    // (d) Peer camera off (peer_video.on: true -> false) removes .on, stops probe/timers, clears src; false -> true recovers via Safari 15 250ms probe without onload
    upCall.media.peer_video.on = false;
    upCall.type = "video";
    env.hook.render();
    assert.equal(box.classList.contains("on"), false, "peer_video.on true -> false must remove .on");
    assert.equal(env.hook.S.vid.peerVideoOn, false);
    assert.equal(img.src, "", "peer_video.on true -> false must clear stale src");
    assert.equal(img.naturalWidth, 0);
    assert.equal(env.countIntervals(250), 0, "peer_video.on false must stop probeTimer");
    assert.equal(waitEl.textContent, "Đang chờ hình…");

    upCall.media.peer_video.on = true;
    env.hook.render();
    assert.equal(env.countIntervals(250), 1, "peer_video.on false -> true must restart 250ms probeTimer");
    assert.equal(env.countTimers(6000), 1, "peer_video.on false -> true must re-arm 6000ms fallback");
    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true, "Safari 15 250ms probe must re-add .on after false -> true without onload");
    assert.equal(env.countTimers(6000), 0);
    assert.equal(env.countIntervals(250), 0);

    // (e) Direct answered video -> answered voice call switch stops S.vid cleanly
    env.hook.S.call = {
      call_id: "c-voice-5",
      thread_id: "u2",
      peer: "Khach 5",
      type: "user",
      status: "answered",
      answered_at: 200,
      media: { settling: false, counters: { rtp_rx: 5, video_rx: 0 } },
    };
    env.hook.render();
    assert.equal(env.hook.S.vid, null, "switching to answered voice call must stop S.vid");
    assert.equal(img.hidden, true);
    assert.equal(box.classList.contains("on"), false);
    assert.equal(env.countIntervals(250), 0);
  });

  it("2. call-video.js: stays waiting without frame, marks live on onload or Safari 15 probe, upgrades via peer_video.on, and removes .on on peer_video.on true -> false", async () => {
    const env = createCallVideoHarness();
    await flushMicrotasks();

    const stage = env.getEl("cv-stage");
    const box = env.getEl("cv-box");
    const img = env.getEl("cv-remote");
    const waitEl = env.getEl("cv-wait");

    // (a) Peer NOT sending video
    env.hook.S.call = {
      call_id: "cv-1",
      thread_id: "u1",
      peer: "Lan",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { counters: { rtp_rx: 2, video_rx: 0 } },
    };
    env.hook.render();
    assert.equal(box.classList.contains("on"), false);
    assert.equal(stage.dataset.state, "wait");
    assert.equal(waitEl.textContent, "Đang chờ hình…");

    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), false);
    assert.equal(stage.dataset.state, "wait");

    assert.equal(env.fireTimersByDelay(6000), 2, "remote + self 6s fallback timers fire");
    assert.equal(env.hook.S.remote.mode, "snap");
    const remoteSnap = env.images.find((im) => im.src.includes("/api/call/video/snapshot"));
    assert.ok(remoteSnap);
    remoteSnap.onerror();
    assert.equal(box.classList.contains("on"), false);
    assert.equal(stage.dataset.state, "wait");

    // (b1) onload marks live and clears remote probe + 6s timer
    env.hook.S.call = {
      call_id: "cv-2",
      thread_id: "u1",
      peer: "Lan",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { counters: { rtp_rx: 2, video_rx: 1 } },
    };
    env.hook.render();
    assert.equal(box.classList.contains("on"), false);
    assert.equal(env.countIntervals(250), 1);
    const timersBeforeOnload = env.countTimers(6000);
    assert.ok(timersBeforeOnload >= 1);
    assert.equal(env.timers.has(env.hook.S.remote.timer), true);

    img.onload();
    assert.equal(box.classList.contains("on"), true);
    assert.equal(stage.dataset.state, "live");
    assert.equal(env.timers.has(env.hook.S.remote.timer), false, "onload must clear remote 6s fallback timer");
    assert.equal(env.countTimers(6000), timersBeforeOnload - 1);
    assert.equal(env.countIntervals(250), 0);

    // (b2) Safari 15 painted frame without onload (after error retry too)
    img.naturalWidth = 0;
    img.naturalHeight = 0;
    env.hook.S.call = {
      call_id: "cv-3",
      thread_id: "u1",
      peer: "Lan",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { counters: { rtp_rx: 2, video_rx: 1 } },
    };
    env.hook.render();
    img.onerror();
    assert.equal(stage.dataset.state, "wait", "onerror must reset stage.dataset.state to wait");
    assert.equal(env.countIntervals(250), 0);
    env.fireTimersByDelay(3000);
    assert.equal(env.countIntervals(250), 1);
    const timersBeforeProbe = env.countTimers(6000);
    assert.equal(env.timers.has(env.hook.S.remote.timer), true);

    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true);
    assert.equal(stage.dataset.state, "live");
    assert.equal(env.timers.has(env.hook.S.remote.timer), false, "probe markReady must clear remote 6s fallback timer");
    assert.equal(env.countTimers(6000), timersBeforeProbe - 1);
    assert.equal(env.countIntervals(250), 0);

    // (c) Voice -> video upgrade via peer_video.on: true keeps call-video active without closing
    img.naturalWidth = 0;
    img.naturalHeight = 0;
    const upCall = {
      call_id: "cv-4",
      thread_id: "u1",
      peer: "Lan",
      type: "user",
      status: "answered",
      answered_at: 100,
      media: { counters: { rtp_rx: 5, video_rx: 0 }, peer_video: { on: true } },
    };
    assert.equal(env.hook.isVideoCallActive(upCall), true);
    env.hook.S.call = upCall;
    env.hook.render();
    assert.equal(env.hook.S.ended, false);
    assert.ok(env.hook.S.remote && env.hook.S.remote.id === "cv-4");
    assert.equal(box.classList.contains("on"), false);
    assert.equal(stage.dataset.state, "wait");

    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true);
    assert.equal(stage.dataset.state, "live");

    // (d) Peer camera off (peer_video.on: true -> false) removes .on, restores wait state, clears src; false -> true recovers via Safari 15 250ms probe without onload
    upCall.media.peer_video.on = false;
    upCall.type = "video";
    env.hook.render();
    assert.equal(box.classList.contains("on"), false, "peer_video.on true -> false must remove .on on #cv-box");
    assert.equal(stage.dataset.state, "wait");
    assert.equal(env.hook.S.remote.peerVideoOn, false);
    assert.equal(img.src, "");
    assert.equal(img.naturalWidth, 0);
    assert.equal(env.countIntervals(250), 0);

    upCall.media.peer_video.on = true;
    env.hook.render();
    assert.equal(env.countIntervals(250), 1, "peer_video.on false -> true must restart 250ms probeTimer");
    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true, "Safari 15 250ms probe must restore .on without onload");
    assert.equal(stage.dataset.state, "live");
    assert.equal(env.countIntervals(250), 0);
  });

  it("3. app.js: .vvbox waits when no frame, turns .on via load or 250ms Safari 15 probe or fit(), upgrades on type/peer_video.on, and removes .on on peer_video.on true -> false", async () => {
    const env = createMainAppHarness();
    await flushMicrotasks();

    // (a) Peer NOT sending video
    env.hook.S.calls.active = {
      call_id: "app-1",
      thread_id: "u1",
      peer: "Minh",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 3, video_rx: 0 } },
    };
    env.hook.renderCallCard();

    const vidwin = env.getEl("vidwin");
    let box = env.findOne(vidwin, ".vvbox");
    let img = env.findOne(box, ".vview");
    let waitEl = env.findOne(box, ".vv-wait");
    assert.ok(box && img && waitEl);
    assert.equal(box.classList.contains("on"), false);
    assert.equal(waitEl.textContent, "Đang chờ hình từ điện thoại…");
    assert.equal(env.countIntervals(250), 1);
    assert.equal(env.countTimers(6000), 1);

    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), false);

    assert.equal(env.fireTimersByDelay(6000), 1);
    assert.equal(env.hook.S.vv.mode, "snap");
    assert.equal(env.countIntervals(250), 0, "probeTimer must stop on fallback");
    assert.ok(env.images.length >= 1);
    env.images.at(-1).onerror();
    assert.equal(box.classList.contains("on"), false);
    assert.equal(waitEl.textContent, "Đang chờ hình từ điện thoại…");

    // (b1) load event marks ready
    env.hook.S.calls.active = {
      call_id: "app-2",
      thread_id: "u1",
      peer: "Minh",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 3, video_rx: 1 } },
    };
    env.hook.renderCallCard();
    box = env.findOne(vidwin, ".vvbox");
    img = env.findOne(box, ".vview");
    assert.equal(box.classList.contains("on"), false);
    assert.equal(env.countIntervals(250), 1);
    assert.equal(env.countTimers(6000), 1);

    img.naturalWidth = 640;
    img.naturalHeight = 360;
    img.dispatchEvent({ type: "load" });
    assert.equal(box.classList.contains("on"), true);
    assert.equal(env.countTimers(6000), 0);
    assert.equal(env.countIntervals(250), 0);

    // (b2) Safari 15 painted frame without load event (after error retry too)
    env.hook.S.calls.active = {
      call_id: "app-3",
      thread_id: "u1",
      peer: "Minh",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 3, video_rx: 1 } },
    };
    env.hook.renderCallCard();
    box = env.findOne(vidwin, ".vvbox");
    img = env.findOne(box, ".vview");

    img.dispatchEvent({ type: "error" });
    assert.equal(env.countIntervals(250), 0);
    assert.equal(env.countTimers(3000), 1);
    env.fireTimersByDelay(3000);
    assert.equal(env.countIntervals(250), 1, "3000ms retry must restart probeTimer");
    assert.equal(env.countTimers(6000), 1, "3000ms retry must re-arm 6000ms fallback");

    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true, "250ms probe must add .on in Safari 15");
    assert.equal(env.countTimers(6000), 0);
    assert.equal(env.countIntervals(250), 0);

    // (c) Voice -> video upgrade via type: "user" -> "video" or media.peer_video.on: true
    const upCall = {
      call_id: "app-4",
      thread_id: "u1",
      peer: "Minh",
      type: "user",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 5, video_rx: 0 }, peer_video: { on: false } },
    };
    env.hook.S.calls.active = upCall;
    env.hook.renderCallCard();
    assert.equal(env.hook.S.vv, null);
    assert.equal(vidwin.hidden, true);

    upCall.media.peer_video.on = true;
    assert.equal(env.hook.isVideoCallActive(upCall), true);
    env.hook.renderCallCard();
    assert.ok(env.hook.S.vv && env.hook.S.vv.id === "app-4");
    assert.equal(vidwin.hidden, false);
    box = env.findOne(vidwin, ".vvbox");
    img = env.findOne(box, ".vview");
    waitEl = env.findOne(box, ".vv-wait");
    assert.equal(box.classList.contains("on"), false);
    assert.equal(waitEl.textContent, "Đang chờ hình từ điện thoại…");

    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true);

    // (d) Peer camera off (peer_video.on: true -> false) removes .on, ignores fitTimer while off, and false -> true recovers via Safari 15 250ms probe without load
    upCall.media.peer_video.on = false;
    upCall.type = "video";
    env.hook.renderCallCard();
    assert.equal(box.classList.contains("on"), false, "peer_video.on true -> false must remove .on on .vvbox");
    assert.equal(env.hook.S.vv.peerVideoOn, false);
    assert.equal(img.src, "");
    assert.equal(img.naturalWidth, 0);
    assert.equal(env.countIntervals(250), 0);
    assert.equal(waitEl.textContent, "Đang chờ hình từ điện thoại…");

    // fitTimer firing while peer_video.on === false must NOT re-add .on even if dimensions appear
    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(1000);
    assert.equal(box.classList.contains("on"), false, "fitTimer must NOT re-add .on while peer_video.on === false");

    img.naturalWidth = 0;
    img.naturalHeight = 0;
    upCall.media.peer_video.on = true;
    env.hook.renderCallCard();
    assert.equal(env.countIntervals(250), 1, "peer_video.on false -> true must restart 250ms probeTimer");
    assert.equal(env.countTimers(6000), 1, "peer_video.on false -> true must re-arm 6000ms fallback");
    img.naturalWidth = 640;
    img.naturalHeight = 360;
    env.fireIntervalsByDelay(250);
    assert.equal(box.classList.contains("on"), true, "Safari 15 250ms probe must re-add .on after false -> true without load event");
    assert.equal(env.countTimers(6000), 0);
    assert.equal(env.countIntervals(250), 0);

    // Cleanup stops probeTimer, fitTimer, and detaches load/error listeners
    const fitIntervalsBeforeCleanup = env.countIntervals(1000);
    const vvFitTimer = env.hook.S.vv.fitTimer;
    env.hook.S.calls.active = null;
    env.hook.renderCallCard();
    assert.equal(env.hook.S.vv, null);
    assert.equal(env.countIntervals(250), 0);
    assert.equal(env.intervals.has(vvFitTimer), false, "cleanupVideoView must clear vv.fitTimer");
    assert.equal(env.countIntervals(1000), fitIntervalsBeforeCleanup - 1);
    assert.equal((img.listeners.load || []).length, 0, "cleanupVideoView must detach load listener");
    assert.equal((img.listeners.error || []).length, 0, "cleanupVideoView must detach error listener");
  });

  it("4. snapLoop mode across call.js, call-video.js, and app.js blocks stale snapshot onload when peer_video.on is false and resumes on false -> true", async () => {
    // (a) call.js snap mode
    const cEnv = createCallHarness();
    await flushMicrotasks();
    const cCall = {
      call_id: "snap-1",
      thread_id: "u1",
      peer: "Khach",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 1, video_rx: 1 }, peer_video: { on: true } },
    };
    cEnv.hook.S.call = cCall;
    cEnv.hook.render();
    assert.equal(cEnv.fireTimersByDelay(6000), 1);
    assert.equal(cEnv.hook.S.vid.mode, "snap");
    const cBox = cEnv.getEl("cw-vbox");
    const staleSnap1 = cEnv.images.at(-1);
    cCall.media.peer_video.on = false;
    cEnv.hook.render();
    assert.equal(cBox.classList.contains("on"), false);
    staleSnap1.onload();
    assert.equal(cBox.classList.contains("on"), false, "call.js stale snapshot onload must not add .on when peer_video.on === false");
    assert.equal(cEnv.countTimers(250), 0);

    const cImgsBefore = cEnv.images.length;
    cCall.media.peer_video.on = true;
    cEnv.hook.render();
    assert.equal(cEnv.images.length, cImgsBefore + 1, "call.js snapLoop must resume on false -> true");
    cEnv.images.at(-1).onload();
    assert.equal(cBox.classList.contains("on"), true);

    // (b) call-video.js snap mode
    const cvEnv = createCallVideoHarness();
    await flushMicrotasks();
    const cvCall = {
      call_id: "snap-2",
      thread_id: "u1",
      peer: "Lan",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { counters: { rtp_rx: 1, video_rx: 1 }, peer_video: { on: true } },
    };
    cvEnv.hook.S.call = cvCall;
    cvEnv.hook.render();
    assert.equal(cvEnv.fireTimersByDelay(6000), 2);
    assert.equal(cvEnv.hook.S.remote.mode, "snap");
    const cvBox = cvEnv.getEl("cv-box");
    const cvStage = cvEnv.getEl("cv-stage");
    const staleSnap2 = cvEnv.images.filter((im) => im.src.includes("/api/call/video/snapshot")).at(-1);
    cvCall.media.peer_video.on = false;
    cvEnv.hook.render();
    assert.equal(cvBox.classList.contains("on"), false);
    assert.equal(cvStage.dataset.state, "wait");
    staleSnap2.onload();
    assert.equal(cvBox.classList.contains("on"), false, "call-video.js stale snapshot onload must not add .on when peer_video.on === false");

    const cvImgsBefore = cvEnv.images.length;
    cvCall.media.peer_video.on = true;
    cvEnv.hook.render();
    assert.ok(cvEnv.images.length > cvImgsBefore, "call-video.js snapLoop must resume on false -> true");
    cvEnv.images.filter((im) => im.src.includes("/api/call/video/snapshot")).at(-1).onload();
    assert.equal(cvBox.classList.contains("on"), true);
    assert.equal(cvStage.dataset.state, "live");

    // (c) app.js snap mode
    const aEnv = createMainAppHarness();
    await flushMicrotasks();
    const aCall = {
      call_id: "snap-3",
      thread_id: "u1",
      peer: "Minh",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 1, video_rx: 1 }, peer_video: { on: true } },
    };
    aEnv.hook.S.calls.active = aCall;
    aEnv.hook.renderCallCard();
    assert.equal(aEnv.fireTimersByDelay(6000), 1);
    assert.equal(aEnv.hook.S.vv.mode, "snap");
    const aBox = aEnv.findOne(aEnv.getEl("vidwin"), ".vvbox");
    const staleSnap3 = aEnv.images.at(-1);
    aCall.media.peer_video.on = false;
    aEnv.hook.renderCallCard();
    assert.equal(aBox.classList.contains("on"), false);
    staleSnap3.onload();
    assert.equal(aBox.classList.contains("on"), false, "app.js stale snapshot onload must not add .on when peer_video.on === false");
    assert.equal(aEnv.countTimers(250), 0);

    const aImgsBefore = aEnv.images.length;
    aCall.media.peer_video.on = true;
    aEnv.hook.renderCallCard();
    assert.equal(aEnv.images.length, aImgsBefore + 1, "app.js snapLoop must resume on false -> true");
    aEnv.images.at(-1).onload();
    assert.equal(aBox.classList.contains("on"), true);
  });
});
