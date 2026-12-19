"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.join(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "sse.js"), "utf8");
const emojiDataSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "emoji-data.js"), "utf8");
const emojiSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "emoji.js"), "utf8");

function splitSelectors(sel) {
  const out = [];
  let cur = "", bracket = 0;
  for (const ch of String(sel || "")) {
    if (ch === "[") bracket++;
    else if (ch === "]") bracket = Math.max(0, bracket - 1);
    if (ch === "," && bracket === 0) {
      if (cur.trim()) out.push(cur.trim());
      cur = "";
    } else cur += ch;
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}

function matchSingleSelector(el, token) {
  if (!el || el.nodeType !== 1) return false;
  let rest = token.trim();
  if (!rest || rest === "*") return true;
  const tagM = /^[a-zA-Z0-9_-]+/.exec(rest);
  if (tagM) {
    if (el.tagName.toLowerCase() !== tagM[0].toLowerCase()) return false;
    rest = rest.slice(tagM[0].length);
  }
  while (rest.length) {
    if (rest[0] === ".") {
      const m = /^[a-zA-Z0-9_-]+/.exec(rest.slice(1));
      if (!m || !el.classList.contains(m[0])) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === "#") {
      const m = /^[a-zA-Z0-9_-]+/.exec(rest.slice(1));
      if (!m || el.id !== m[0]) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === "[") {
      const end = rest.indexOf("]");
      if (end < 0) return false;
      const inner = rest.slice(1, end);
      const eq = inner.indexOf("=");
      if (eq < 0) {
        if (el.getAttribute(inner.trim()) === null) return false;
      } else {
        const attr = inner.slice(0, eq).trim();
        let val = inner.slice(eq + 1).trim();
        if ((val.startsWith('"') && val.endsWith('"')) || (val.startsWith("'") && val.endsWith("'"))) {
          val = val.slice(1, -1);
        }
        val = val.replace(/\\(["\\])/g, "$1");
        if (el.getAttribute(attr) !== val) return false;
      }
      rest = rest.slice(end + 1);
    } else {
      return false;
    }
  }
  return true;
}

function matchesComplexSelector(el, rootEl, selector) {
  for (const partSel of splitSelectors(selector)) {
    const raw = partSel.trim();
    const scopeDirect = raw.startsWith(":scope >");
    if (scopeDirect) {
      const targetToken = raw.slice(":scope >".length).trim();
      if (el.parentNode === rootEl && matchSingleSelector(el, targetToken)) return true;
      continue;
    }
    const tokens = raw.replace(/:scope\s*/g, "").split(/\s+/).filter(Boolean);
    if (!tokens.length || !matchSingleSelector(el, tokens[tokens.length - 1])) continue;
    let cur = el.parentNode;
    let ok = true;
    for (let i = tokens.length - 2; i >= 0; i--) {
      while (cur && !matchSingleSelector(cur, tokens[i])) cur = cur.parentNode;
      if (!cur) { ok = false; break; }
      cur = cur.parentNode;
    }
    if (ok) return true;
  }
  return false;
}

function createRealLikeDom() {
  const byId = new Map();
  const docListeners = new Map();

  function detachNode(node) {
    if (!node || !node.parentNode) return;
    const p = node.parentNode;
    const idx = p.childNodes.indexOf(node);
    if (idx >= 0) p.childNodes.splice(idx, 1);
    node.parentNode = null;
  }

  function makeNode(tag, id = "") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const childNodes = [];
    const scrollToCalls = [];
    let _scrollHeight = 0;
    let _scrollTop = 0;
    let _clientHeight = 500;
    let _replaceCount = 0;

    const datasetProxy = new Proxy({}, {
      get(_, prop) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        return Object.prototype.hasOwnProperty.call(attrs, attr) ? attrs[attr] : undefined;
      },
      set(_, prop, val) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        if (val === undefined) delete attrs[attr];
        else attrs[attr] = String(val);
        return true;
      },
      deleteProperty(_, prop) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        delete attrs[attr];
        return true;
      },
    });

    let _id = id || "";
    const el = {
      get id() { return _id; },
      set id(v) {
        if (_id && byId.get(_id) === el) byId.delete(_id);
        _id = String(v || "");
        if (_id) byId.set(_id, el);
      },
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "", setProperty() {}, removeProperty() {} },
      dataset: datasetProxy,
      childNodes,
      listeners,
      parentNode: null,
      get parentElement() { return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null; },
      value: "",
      checked: false,
      disabled: false,
      isContentEditable: false,
      get children() { return childNodes.filter((n) => n && n.nodeType === 1); },
      get firstChild() { return childNodes[0] || null; },
      get nextSibling() {
        if (!this.parentNode) return null;
        const siblings = this.parentNode.childNodes;
        const idx = siblings.indexOf(this);
        return idx >= 0 ? (siblings[idx + 1] || null) : null;
      },
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          const on = f === undefined ? !classes.has(x) : Boolean(f);
          if (on) classes.add(x); else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
          return on;
        },
        contains(x) { return classes.has(x); },
        forEach(cb) { classes.forEach((c) => cb(c)); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return Object.prototype.hasOwnProperty.call(attrs, "hidden") && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      setAttribute(k, v) {
        if (k === "hidden") { el.hidden = v !== false && v !== null && v !== undefined; return; }
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
      },
      getAttribute(k) {
        if (k === "id") return el.id || null;
        if (k === "class") return el.className;
        return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
      },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const evt = { target: el, currentTarget: el, preventDefault() {}, stopPropagation() {}, ...e };
        for (const fn of [...(listeners[evt.type] || [])]) fn.call(el, evt);
        return evt;
      },
      click() { el.dispatchEvent({ type: "click" }); },
      insertBefore(node, ref) {
        if (!node) return node;
        if (node.nodeType === 11) {
          const items = [...node.childNodes];
          for (const item of items) el.insertBefore(item, ref);
          return node;
        }
        detachNode(node);
        node.parentNode = el;
        if (!ref) {
          childNodes.push(node);
        } else {
          const idx = childNodes.indexOf(ref);
          if (idx < 0) childNodes.push(node);
          else childNodes.splice(idx, 0, node);
        }
        return node;
      },
      appendChild(node) { return el.insertBefore(node, null); },
      removeChild(node) {
        const idx = childNodes.indexOf(node);
        if (idx >= 0) { childNodes.splice(idx, 1); node.parentNode = null; }
        return node;
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : document.createTextNode(String(c));
          el.insertBefore(node, null);
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : document.createTextNode(String(c));
          el.insertBefore(node, childNodes[0] || null);
        }
      },
      replaceChildren(...cs) {
        _replaceCount += 1;
        for (const c of [...childNodes]) el.removeChild(c);
        el.append(...cs);
      },
      after(...cs) {
        if (!el.parentNode) return;
        const ref = el.nextSibling;
        for (const c of cs) {
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : document.createTextNode(String(c));
          el.parentNode.insertBefore(node, ref);
        }
      },
      replaceWith(...cs) {
        if (!el.parentNode) return;
        const p = el.parentNode;
        const ref = el.nextSibling;
        p.removeChild(el);
        for (const c of cs) {
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : document.createTextNode(String(c));
          p.insertBefore(node, ref);
        }
      },
      remove() { detachNode(el); },
      focus() { document.activeElement = el; },
      blur() { if (document.activeElement === el) document.activeElement = document.body; },
      select() {},
      scrollIntoView() {},
      scrollTo(arg, y) {
        const opts = (typeof arg === "object" && arg) ? arg : { top: y ?? arg ?? 0 };
        scrollToCalls.push(opts);
        if (typeof opts.top === "number") _scrollTop = opts.top;
      },
      closest(sel) {
        let cur = el;
        while (cur) {
          if (matchSingleSelector(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
      contains(target) {
        let cur = target;
        while (cur) { if (cur === el) return true; cur = cur.parentNode; }
        return false;
      },
      querySelectorAll(sel) {
        const out = [];
        function walk(node) {
          for (const c of node.children || []) {
            if (matchesComplexSelector(c, el, sel)) out.push(c);
            walk(c);
          }
        }
        walk(el);
        return out;
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      get textContent() { return childNodes.map((c) => c.textContent || "").join(""); },
      set textContent(v) {
        for (const c of [...childNodes]) c.parentNode = null;
        childNodes.length = 0;
        const s = String(v ?? "");
        if (s !== "") {
          const tn = document.createTextNode(s);
          tn.parentNode = el;
          childNodes.push(tn);
        }
      },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      get scrollHeight() { return _scrollHeight; },
      set scrollHeight(v) { _scrollHeight = v; },
      get scrollTop() { return _scrollTop; },
      set scrollTop(v) { _scrollTop = v; },
      get clientHeight() { return _clientHeight; },
      set clientHeight(v) { _clientHeight = v; },
      get _replaceCount() { return _replaceCount; },
      get _scrollToCalls() { return scrollToCalls; },
    };
    if (tag === "video" || tag === "audio") {
      el._loadCalls = 0;
      el.pause = () => {};
      el.load = () => { el._loadCalls += 1; };
    }
    if (id) byId.set(id, el);
    return el;
  }

  const getEl = (id) => {
    const key = String(id);
    if (!byId.has(key)) {
      const tag = key === "q" || key === "chat-search-in" ? "input"
        : (key === "btn-scroll-bottom" ? "button" : (key === "list" ? "ul" : "div"));
      const el = makeNode(tag, key);
      if (key === "btn-scroll-bottom" || key === "scroll-down-badge") el.hidden = true;
      byId.set(key, el);
    }
    return byId.get(key);
  };

  let focused = true;
  const document = {
    getElementById: getEl,
    querySelector: (sel) => {
      if (sel.startsWith("#") && !sel.includes(" ")) return getEl(sel.slice(1));
      return document.body.querySelector(sel);
    },
    querySelectorAll: (sel) => document.body.querySelectorAll(sel),
    createElement: (tag) => makeNode(tag),
    createDocumentFragment: () => makeNode("#fragment"),
    createElementNS: (_ns, tag) => makeNode(tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? ""), parentNode: null }),
    addEventListener(type, fn, opts) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push({ fn, once: Boolean(opts && opts.once) });
    },
    removeEventListener(type, fn) {
      if (!docListeners.has(type)) return;
      docListeners.set(type, docListeners.get(type).filter((entry) => entry.fn !== fn));
    },
    dispatchDocEvent(type, evt = {}) {
      const ev = { type, target: document.body, preventDefault() {}, ...evt };
      for (const entry of [...(docListeners.get(type) || [])]) {
        if (entry.once) docListeners.set(type, (docListeners.get(type) || []).filter((x) => x !== entry));
        entry.fn(ev);
      }
      return ev;
    },
    hasFocus: () => focused,
    setFocused: (v) => { focused = Boolean(v); },
    body: makeNode("body", "body"),
    activeElement: null,
    documentElement: makeNode("html", "html"),
    title: "Ralo",
    cookie: "",
    hidden: false,
    visibilityState: "visible",
  };
  document.activeElement = document.body;

  const app = getEl("app");
  app.className = "app";
  const listcol = getEl("listcol");
  listcol.append(getEl("q").parentNode || (() => {
    const sb = makeNode("div"); const sr = makeNode("div"); sr.append(getEl("q")); sb.append(sr); return sb;
  })(), getEl("chips"), getEl("list"), getEl("list-foot"));
  const paneChat = getEl("pane-chat");
  paneChat.className = "pane";
  const chatHead = makeNode("header");
  chatHead.className = "head";
  const chatAv = getEl("chat-av");
  chatAv.className = "av";
  const headMain = makeNode("div");
  headMain.className = "head-main";
  headMain.append(getEl("chat-name"), getEl("chat-sub"));
  chatHead.append(getEl("chat-back"), chatAv, headMain, getEl("btn-chat-search"), getEl("btn-call"), getEl("btn-video"), getEl("btn-info"));
  const msgsStage = getEl("msgs-stage");
  msgsStage.className = "msgs-stage";
  msgsStage.append(getEl("msgs"), getEl("btn-scroll-bottom"));
  getEl("btn-scroll-bottom").append(getEl("scroll-down-badge"));
  const comp = getEl("composer");
  const cinput = makeNode("div");
  cinput.className = "cinput";
  const msgIn = getEl("msg-in");
  msgIn.isContentEditable = true;
  cinput.append(msgIn);
  comp.append(cinput);
  paneChat.append(chatHead, getEl("chat-search"), getEl("chat-notice"), msgsStage, getEl("selbar"), comp);
  const mainpane = getEl("mainpane");
  mainpane.append(getEl("pane-empty"), paneChat, getEl("pane-contacts"), getEl("pane-calls"), getEl("pane-watch"), getEl("pane-services"), getEl("pane-settings"));
  app.append(getEl("rail"), listcol, mainpane, getEl("info"), getEl("vidwin"), getEl("callcard"));
  getEl("rail").append(getEl("me-btn"), getEl("dot-chats"), getEl("dot-calls"), getEl("dot-watch"), getEl("btn-cog"));
  document.body.append(app, getEl("qr"), getEl("toast"));

  return { document, getEl };
}

function createSandbox(fetchHandler) {
  const { document, getEl } = createRealLikeDom();
  let hookData = null;
  const winListeners = new Map();
  const seenCalls = [];
  const apiCalls = [];
  const intervals = [];
  const sources = [];
  const revokedUrls = [];
  let nowMs = 1_700_000_000_000;

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; this.closed = false; this.readyState = 1; sources.push(this); }
    addEventListener(name, fn) { this.listeners[name] = fn; }
    emit(name, data = "") { this.listeners[name]?.({ data }); }
    open() { this.onopen?.(); }
    error() { this.onerror?.(); }
    close() { this.closed = true; this.readyState = 2; }
  }

  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }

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
    RegExp,
    Number,
    String,
    Boolean,
    Promise,
    Error,
    TypeError,
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
    URLSearchParams,
    CSS: { escape: (s) => String(s) },
    setTimeout: (fn, ms) => { const t = setTimeout(fn, ms); if (t.unref) t.unref(); return t; },
    clearTimeout: (id) => clearTimeout(id),
    setInterval: (fn, ms) => { const id = intervals.length + 1; intervals.push({ id, fn, ms, cleared: false }); return id; },
    clearInterval: (id) => { const it = intervals.find((x) => x.id === id); if (it) it.cleared = true; },
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener(type, fn) {
      if (!winListeners.has(type)) winListeners.set(type, []);
      winListeners.get(type).push(fn);
    },
    removeEventListener(type, fn) {
      if (!winListeners.has(type)) return;
      winListeners.set(type, winListeners.get(type).filter((f) => f !== fn));
    },
    dispatchWinEvent(type, evt = {}) {
      const ev = { type, ...evt };
      for (const fn of [...(winListeners.get(type) || [])]) fn(ev);
      return true;
    },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document,
    window: null,
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: FakeEventSource,
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: (u) => { revokedUrls.push(u); },
    }),
    fetch: async (url, init) => {
      const u = String(url);
      const method = (init && init.method) || "GET";
      let body = null;
      try { body = init && init.body ? JSON.parse(init.body) : null; } catch (_) { body = init && init.body; }
      apiCalls.push({ url: u, method, body });
      if (u.includes("/seen")) {
        seenCalls.push({ url: u, method, body });
        return { ok: true, status: 200, json: async () => ({ ok: true }) };
      }
      if (fetchHandler) {
        const out = await fetchHandler(u, init, { method, body });
        if (out !== undefined) {
          if (out && typeof out.json === "function") return out;
          return { ok: true, status: 200, json: async () => out };
        }
      }
      if (u.startsWith("/api/app/status")) {
        return { ok: true, status: 200, json: async () => ({ ok: true, logged_in: true, desktop: "" }) };
      }
      if (u.startsWith("/api/status")) {
        return { ok: true, status: 200, json: async () => ({ ok: true, login: false, uid: "me-1" }) };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true, messages: [], files: [], reactions: {}, threads: [], active: null, calls: [] }) };
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", hash: "" },
    history: { replaceState() {}, pushState() {} },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => nowMs },
    open() {},
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.runInNewContext(emojiDataSrc, sandbox, { filename: "static/zalo/emoji-data.js" });
  vm.runInNewContext(emojiSrc, sandbox, { filename: "static/zalo/emoji.js" });
  const sseMod = { exports: {} };
  vm.runInNewContext(sseSrc, { module: sseMod, setTimeout: sandbox.setTimeout, clearTimeout: sandbox.clearTimeout, window: sandbox });
  sandbox.ZaloSse = sseMod.exports;
  vm.runInNewContext(appSrc, sandbox, { filename: "static/zalo/app.js" });
  return {
    sandbox,
    hook: hookData,
    document,
    getEl,
    seenCalls,
    apiCalls,
    intervals,
    sources,
    revokedUrls,
    advanceMs: (ms) => { nowMs += ms; },
  };
}

function flushMicrotasks() {
  return new Promise((r) => setImmediate(r));
}

function seedTwoGroupsAndUser(sb) {
  const { hook } = sb;
  const { S } = hook;
  S.uid = "me-1";
  S.me = { id: "me-1", name: "Tôi", avatar: "https://cdn.example.com/me.jpg" };
  S.tab = "chats";
  S.friends = [
    { id: "u1", type: "user", name: "Lan", avatar: "https://cdn.example.com/u1.jpg" },
    { id: "u2", type: "user", name: "Minh", avatar: "https://cdn.example.com/u2.jpg" },
  ];
  S.groups = [
    { id: "g1", type: "group", name: "Nhóm A", avatar: "https://cdn.example.com/g1.jpg", member_count: 3, top_members: S.friends },
    { id: "g2", type: "group", name: "Nhóm B", avatar: "https://cdn.example.com/g2.jpg", member_count: 2, top_members: S.friends },
  ];
  S.conv = {
    "group|g1": { thread_type: "group", thread_id: "g1", name: "Nhóm A", avatar: "https://cdn.example.com/g1.jpg", count: 2, unread: 0, last_ts: 1010, last_text: "Chào B" },
    "group|g2": { thread_type: "group", thread_id: "g2", name: "Nhóm B", avatar: "https://cdn.example.com/g2.jpg", count: 1, unread: 0, last_ts: 1020, last_text: "Nhóm B" },
    "user|u1": { thread_type: "user", thread_id: "u1", name: "Lan", avatar: "https://cdn.example.com/u1.jpg", count: 1, unread: 0, last_ts: 1005, last_text: "Alo" },
  };
  hook.refreshPeople();
  return { groupA: S.groups[0], groupB: S.groups[1], userU1: S.friends[0] };
}

function parseUrl(u) {
  return new URL(u, "http://localhost:8095");
}

function deferred() {
  let resolve, reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

test("1. Mở hội thoại A (g1) lần đầu gọi full GET /api/thread/g1/history?type=group&count=50 (không có after=)", async () => {
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      return {
        messages: [
          { id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin 1" },
          { id: "m2", time: 1010, sender_id: "u2", sender_name: "Minh", kind: "text", text: "Tin 2" },
        ],
        has_more: false,
        next_offset: 2,
      };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  const histCalls = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history");
  assert.equal(histCalls.length, 1);
  assert.equal(histCalls[0].method, "GET");
  const u = parseUrl(histCalls[0].url);
  assert.equal(u.searchParams.get("type"), "group");
  assert.equal(u.searchParams.get("count"), "50");
  assert.equal(u.searchParams.get("after"), null, "lần đầu mở không được có query param after=");

  const box = getEl("msgs");
  assert.ok(box.querySelector('[data-msg-id="m1"]'));
  assert.ok(box.querySelector('[data-msg-id="m2"]'));
});

test("2. Chuyển A -> B -> A dựng ngay tin đã lưu đệm đồng bộ (không lóe .empty) và gọi history với &after=", async () => {
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      if (p.searchParams.has("after")) {
        return { messages: [], has_more: false };
      }
      return {
        messages: [
          { id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin A1" },
          { id: "m2", time: 1010, sender_id: "u2", sender_name: "Minh", kind: "text", text: "Tin A2" },
        ],
        has_more: false,
        next_offset: 2,
      };
    }
    if (p.pathname === "/api/thread/g2/history") {
      return {
        messages: [{ id: "b1", time: 1020, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin B1" }],
        has_more: false,
        next_offset: 1,
      };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  hook.openThread(groupB);
  await flushMicrotasks();
  await flushMicrotasks();
  assert.ok(box.querySelector('[data-msg-id="b1"]'), "B phải hiển thị tin B1");

  const g1HistCountBefore = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history").length;
  assert.equal(g1HistCountBefore, 1);

  // Chuyển lại A: kiểm tra ĐỒNG BỘ ngay trước khi promise mạng nào hoàn tất
  hook.openThread(groupA);
  assert.equal(box.querySelector(".empty"), null, "không được lóe khung trống .empty khi mở lại thread đã cache");
  assert.ok(box.querySelector('[data-msg-id="m1"]'), "m1 phải dựng đồng bộ ngay từ threadCache");
  assert.ok(box.querySelector('[data-msg-id="m2"]'), "m2 phải dựng đồng bộ ngay từ threadCache");

  await flushMicrotasks();
  await flushMicrotasks();

  const g1HistCalls = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history");
  assert.equal(g1HistCalls.length, 2);
  const secondUrl = parseUrl(g1HistCalls[1].url);
  assert.equal(secondUrl.searchParams.get("after"), "1009", "mở lại từ cache phải gọi incremental với after=lastTime-1");
});

test("3. Mở lại / phản hồi incremental có 0 tin mới: giữ nguyên tham chiếu DOM từng tin nhắn (===, không dựng lại toàn #msgs)", async () => {
  let g1IncrementalCalls = 0;
  const baseMsgs = [
    { id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin 1" },
    { id: "m2", time: 1010, sender_id: "u2", sender_name: "Minh", kind: "photo", file_name: "anh.jpg", file_url: "https://cdn.example.com/p.jpg", thumb_url: "https://cdn.example.com/pt.jpg" },
  ];
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      if (p.searchParams.has("after")) {
        g1IncrementalCalls += 1;
        return g1IncrementalCalls === 1 ? { messages: [], has_more: false } : { messages: baseMsgs, has_more: false };
      }
      return { messages: baseMsgs, has_more: false, next_offset: 2 };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  const m1Before = box.querySelector('[data-msg-id="m1"]');
  const m2Before = box.querySelector('[data-msg-id="m2"]');
  const imgBefore = m2Before.querySelector("img.photo");
  const replaceBefore = box._replaceCount;
  assert.ok(m1Before && m2Before && imgBefore);

  // Mở lại cùng thread A -> sameDom incremental sync + phản hồi 0 tin mới
  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  assert.equal(g1IncrementalCalls, 1);
  assert.equal(box.querySelector('[data-msg-id="m1"]'), m1Before, "m1 DOM node phải giữ nguyên ===");
  assert.equal(box.querySelector('[data-msg-id="m2"]'), m2Before, "m2 DOM node phải giữ nguyên ===");
  assert.equal(m2Before.querySelector("img.photo"), imgBefore, "ảnh tin m2 phải giữ nguyên ===");
  assert.equal(box._replaceCount, replaceBefore, "không được replaceChildren toàn #msgs");

  // Gọi loadHistory incremental khi server trả lại đúng 2 tin cũ không đổi -> vẫn giữ nguyên ===
  await hook.loadHistory({ incremental: true });
  await flushMicrotasks();
  assert.equal(g1IncrementalCalls, 2);
  assert.equal(box.querySelector('[data-msg-id="m1"]'), m1Before);
  assert.equal(box.querySelector('[data-msg-id="m2"]'), m2Before);
  assert.equal(box._replaceCount, replaceBefore);
});

test("4. Phản hồi incremental có 1 tin mới: nối thêm node mới, giữ nguyên tham chiếu DOM tin cũ (===)", async () => {
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      if (p.searchParams.has("after")) {
        return {
          messages: [
            { id: "m3", time: 1020, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin mới 3" },
          ],
          has_more: false,
        };
      }
      return {
        messages: [
          { id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin 1" },
          { id: "m2", time: 1010, sender_id: "u2", sender_name: "Minh", kind: "text", text: "Tin 2" },
        ],
        has_more: false,
        next_offset: 2,
      };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  const m1Before = box.querySelector('[data-msg-id="m1"]');
  const m2Before = box.querySelector('[data-msg-id="m2"]');
  const replaceBefore = box._replaceCount;

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  assert.ok(box.querySelector('[data-msg-id="m3"]'), "tin mới m3 phải được chèn vào #msgs");
  assert.equal(box.querySelector('[data-msg-id="m1"]'), m1Before, "m1 cũ phải giữ nguyên DOM node ===");
  assert.equal(box.querySelector('[data-msg-id="m2"]'), m2Before, "m2 cũ phải giữ nguyên DOM node ===");
  assert.equal(box._replaceCount, replaceBefore, "chỉ cập nhật từng phần, không replaceChildren toàn #msgs");
});

test("5. Phản hồi incremental có has_more: true phân trang gia tăng cùng after= và giữ nguyên dữ liệu cũ nếu trang 2 lỗi", async () => {
  let stage = "init";
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      if (p.searchParams.has("after")) {
        const off = Number(p.searchParams.get("offset") || "0");
        if (off === 0) {
          return {
            messages: [{ id: "m11", time: 1011, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Trang 1" }],
            has_more: true,
            next_offset: 50,
          };
        }
        if (stage === "page2_error") {
          return { error: "network" };
        }
        return {
          messages: [
            { id: "m11", time: 1011, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Trang 1" },
            { id: "m12", time: 1012, sender_id: "u2", sender_name: "Minh", kind: "text", text: "Trang 2" },
          ],
          has_more: false,
          next_offset: 52,
        };
      }
      return {
        messages: [
          { id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Cũ 1" },
          { id: "m2", time: 1010, sender_id: "u2", sender_name: "Minh", kind: "text", text: "Cũ 2" },
        ],
        has_more: false,
        next_offset: 2,
      };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  hook.openThread(groupB);
  await flushMicrotasks();
  await flushMicrotasks();

  // Ca A: trang 2 lỗi mạng -> giữ nguyên m1/m2, S.lastTime = 1010 và DOM #msgs cũ
  stage = "page2_error";
  const callsBeforeErr = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history").length;
  hook.openThread(groupA);
  const m1CachedNode = box.querySelector('[data-msg-id="m1"]');
  await flushMicrotasks();
  await flushMicrotasks();
  await flushMicrotasks();

  const errCalls = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history").slice(callsBeforeErr);
  assert.ok(errCalls.every((c) => parseUrl(c.url).searchParams.has("after")), "trang 2 lỗi không được fallback full /history");
  assert.deepEqual([...hook.S.msgs.map((m) => m.id)], ["m1", "m2"], "trang 2 lỗi phải giữ nguyên S.msgs cũ");
  assert.equal(hook.S.lastTime, 1010, "trang 2 lỗi phải giữ nguyên S.lastTime = 1010");
  assert.equal(box.querySelector('[data-msg-id="m1"]'), m1CachedNode, "DOM m1 cũ phải được giữ nguyên");
  assert.ok(box.querySelector('[data-msg-id="m2"]'));
  assert.equal(box.querySelector('[data-msg-id="m11"]'), null);

  // Ca B: phân trang gia tăng thành công với cùng after=1009, offset=50 ở trang 2, khử trùng m11 và giữ m1/m2
  hook.openThread(groupB);
  await flushMicrotasks();
  await flushMicrotasks();

  stage = "paginate_ok";
  const callsBeforeReopen = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history").length;
  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();
  await flushMicrotasks();

  const afterCalls = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history").slice(callsBeforeReopen);
  assert.equal(afterCalls.length, 2, "phải gọi đúng 2 trang gia tăng");
  assert.equal(parseUrl(afterCalls[0].url).searchParams.get("after"), "1009");
  assert.equal(parseUrl(afterCalls[1].url).searchParams.get("after"), "1009");
  assert.equal(parseUrl(afterCalls[1].url).searchParams.get("offset"), "50");

  assert.deepEqual([...hook.S.msgs.map((m) => m.id)], ["m1", "m2", "m11", "m12"], "phải gộp đủ m1, m2, m11 (không trùng), m12");
  assert.ok(box.querySelector('[data-msg-id="m1"]'), "m1 cũ phải được giữ nguyên");
  assert.ok(box.querySelector('[data-msg-id="m2"]'), "m2 cũ phải được giữ nguyên");
  assert.equal(box.querySelectorAll('[data-msg-id="m11"]').length, 1, "m11 trùng ID phải được khử trùng");
  assert.ok(box.querySelector('[data-msg-id="m12"]'), "phải vẽ m12 từ trang 2");
});

test("6. loadFiles() và loadReactions() đang treo KHÔNG chặn loadHistory() vẽ tin nhắn ra #msgs", async () => {
  const filesDef = deferred();
  const reactsDef = deferred();
  let filesSettled = false;
  let reactsSettled = false;

  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      return {
        messages: [
          { id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Hiện ngay đi" },
        ],
        has_more: false,
        next_offset: 1,
      };
    }
    if (p.pathname === "/api/file/list") return filesDef.promise;
    if (p.pathname === "/api/reaction/list") return reactsDef.promise;
    return { ok: true, items: [] };
  });
  const { groupA } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  hook.S.cur = groupA;
  hook.S.msgs = [];
  hook.S.lastTime = 0;

  filesDef.promise.then(() => { filesSettled = true; });
  reactsDef.promise.then(() => { reactsSettled = true; });

  await hook.loadHistory();

  assert.equal(filesSettled, false, "loadFiles vẫn đang pending");
  assert.equal(reactsSettled, false, "loadReactions vẫn đang pending");
  assert.ok(box.querySelector('[data-msg-id="m1"]'), "tin nhắn phải đã vẽ vào #msgs trước khi loadFiles/loadReactions xong");

  filesDef.resolve({ files: [] });
  reactsDef.resolve({ reactions: { m1: { u2: "/-heart" } } });
  await flushMicrotasks();
  await flushMicrotasks();

  assert.equal(filesSettled, true);
  assert.equal(reactsSettled, true);
  assert.ok(box.querySelector('[data-msg-id="m1"] .rpill'), "sau khi loadReactions xong thì biểu cảm vẫn được vá vào tin");
});

test('7. Thuộc tính loading="lazy" được gắn trên ảnh đã tải (5856), ảnh thu nhỏ thanh ghim (3954), và emoji nội tuyến (5100)', () => {
  const sb = createSandbox();
  const { groupA } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  hook.S.cur = groupA;

  // a) Ảnh đã tải về trên máy chủ -> bubbleBody nhánh app.js:5856 (downloadUrl)
  hook.S.files = {
    mPhoto: { msg_id: "mPhoto", thread_type: "group", thread_id: "g1", status: "downloaded" },
  };
  const normPhoto = hook.normMsg({
    id: "mPhoto",
    time: 1000,
    sender_id: "u1",
    sender_name: "Lan",
    kind: "photo",
    file_name: "pic.jpg",
    file_url: "https://cdn.example.com/pic.jpg",
    thumb_url: "https://cdn.example.com/pic_t.jpg",
  }, groupA);
  const photoBody = hook.bubbleBody(normPhoto);
  const photoImg = photoBody.querySelector("img.photo");
  assert.ok(photoImg, "phải tạo img.photo cho ảnh đã tải");
  assert.ok(String(photoImg.getAttribute("src") || "").includes("/api/file/download"), "phải đi qua nhánh ảnh đã tải (5856)");
  assert.equal(photoImg.getAttribute("loading"), "lazy", 'img.photo phải có loading="lazy"');

  // b) Ảnh thu nhỏ thanh ghim khi mở rộng -> renderPinBar nhánh app.js:3954
  hook.S.pinExpanded = true;
  hook.S.groupPins = [
    {
      id: "pin-1",
      type: 2,
      emoji: "🔗",
      createTime: 1000,
      parsed: {
        msg_type: 38,
        href: "https://example.com/bai-viet",
        title: "Bài viết ghim",
        senderName: "Lan",
        thumb: "https://cdn.example.com/pinthumb.jpg",
      },
    },
  ];
  hook.renderPinBar();
  const pinThumb = getEl("chat-pin-bar").querySelector("img.pin-item-thumb");
  assert.ok(pinThumb, "thanh ghim mở rộng phải vẽ img.pin-item-thumb");
  assert.equal(pinThumb.getAttribute("loading"), "lazy", 'pin-item-thumb phải có loading="lazy"');

  // c) Emoji nội tuyến trong văn bản -> linkify nhánh app.js:5100
  const frag = hook.linkify("Chào bạn :)", []);
  const wrap = sb.document.createElement("div");
  wrap.append(frag);
  const emojiImg = wrap.querySelector("img.msg-emoji");
  assert.ok(emojiImg, "linkify phải tạo img.msg-emoji cho mã :)");
  assert.equal(emojiImg.getAttribute("loading"), "lazy", 'img.msg-emoji phải có loading="lazy"');
});

test("8. Cache get_auto_delete_chat khi chuyển hội thoại nhanh (chỉ 1 POST) và renderPollCard gộp/cache gọi song song cùng nhóm", async () => {
  const autoDelDef = deferred();
  const pollsDef = deferred();

  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/svc/get_auto_delete_chat") return autoDelDef.promise;
    if (p.pathname === "/api/group/g1/polls") return pollsDef.promise;
    return { ok: true, messages: [], files: [], reactions: {}, items: [] };
  });
  const { groupA, groupB, userU1 } = seedTwoGroupsAndUser(sb);
  const { hook, document } = sb;

  // openThread chỉ gọi get_auto_delete_chat khi S.status.login === true
  hook.S.status = { ok: true, login: true, uid: "me-1" };

  // Chuyển nhanh A -> B trong lúc POST đầu tiên vẫn inflight
  hook.openThread(groupA);
  hook.openThread(groupB);

  let autoDelPosts = sb.apiCalls.filter((c) => c.method === "POST" && parseUrl(c.url).pathname === "/api/svc/get_auto_delete_chat");
  assert.equal(autoDelPosts.length, 1, "A -> B nhanh khi đang inflight chỉ được gửi đúng 1 POST get_auto_delete_chat");

  autoDelDef.resolve({ data: { group: {}, oneone: {} } });
  await flushMicrotasks();

  // Chuyển tiếp sang userU1 ngay sau đó (trong cửa sổ cache 60s)
  hook.openThread(userU1);
  await flushMicrotasks();
  autoDelPosts = sb.apiCalls.filter((c) => c.method === "POST" && parseUrl(c.url).pathname === "/api/svc/get_auto_delete_chat");
  assert.equal(autoDelPosts.length, 1, "chuyển tiếp trong TTL cache vẫn chỉ có 1 POST get_auto_delete_chat");

  // Phần 2: renderPollCard gộp gọi đồng thời cho cùng nhóm g1 (qua renderMsgs với 2 sự kiện poll khác nhau)
  hook.S.cur = groupA;
  hook.S.msgs = [];
  hook.mergeMsgs([
    { id: "sys-p1", time: 2000, sender_id: "u1", kind: "system", text: "Lan tạo bình chọn 1", poll_id: "poll-1" },
    { id: "sys-p2", time: 2001, sender_id: "u2", kind: "system", text: "Minh tạo bình chọn 2", poll_id: "poll-2" },
  ], groupA);
  hook.renderMsgs();

  let pollGets = sb.apiCalls.filter((c) => c.method === "GET" && parseUrl(c.url).pathname === "/api/group/g1/polls");
  assert.equal(pollGets.length, 1, "hai renderPollCard song song cùng nhóm chỉ gửi 1 GET /polls");

  pollsDef.resolve({
    polls: [
      { poll_id: "poll-1", question: "Trưa ăn gì?", options: [{ option_id: "1", content: "Phở", votes: 3 }], num_vote: 3 },
      { poll_id: "poll-2", question: "Chiều uống gì?", options: [{ option_id: "1", content: "Trà đá", votes: 2 }], num_vote: 2 },
    ],
  });
  await flushMicrotasks();
  await flushMicrotasks();

  const pollCards = sb.getEl("msgs").querySelectorAll(".poll-card");
  assert.equal(pollCards.length, 2);
  assert.ok(pollCards[0].textContent.includes("Trưa ăn gì?"));
  assert.ok(pollCards[1].textContent.includes("Chiều uống gì?"));

  // Lần render lại tiếp theo trong cửa sổ cache 15s dùng cache, không gọi mạng thêm
  hook.renderMsgs();
  await flushMicrotasks();
  pollGets = sb.apiCalls.filter((c) => c.method === "GET" && parseUrl(c.url).pathname === "/api/group/g1/polls");
  assert.equal(pollGets.length, 1, "lần renderPollCard tiếp theo dùng cache, không gọi thêm GET /polls");
  const pollCardsAfter = sb.getEl("msgs").querySelectorAll(".poll-card");
  assert.ok(pollCardsAfter[0].textContent.includes("Trưa ăn gì?"));
  assert.ok(pollCardsAfter[1].textContent.includes("Chiều uống gì?"));
});

test("9. Đổi tài khoản qua boot() xoá sạch S.threadCache và gọi URL.revokeObjectURL cho các blob localUrl trong cache lẫn hiện tại", async () => {
  let serverStatus = { ok: true, login: false, uid: "acc-1" };
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/app/status") return { ok: true, logged_in: true, desktop: "" };
    if (p.pathname === "/api/status") return serverStatus;
    if (p.pathname === "/api/thread/g1/history") {
      return {
        messages: [{ id: "m1", time: 1000, sender_id: "me-1", kind: "photo", localUrl: "blob:cached-a-1" }],
        has_more: false,
      };
    }
    if (p.pathname === "/api/thread/g2/history") {
      return {
        messages: [{ id: "m2", time: 1010, sender_id: "me-1", kind: "photo", localUrl: "blob:cur-b-2" }],
        has_more: false,
      };
    }
    return { ok: true, messages: [], files: [], reactions: {}, threads: [], friends: [], groups: [], items: [], calls: [], active: null };
  });

  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook } = sb;
  hook.S.uid = "acc-1";

  // Mở A (có blob:cached-a-1) -> chuyển sang B (A được đưa vào S.threadCache; B giữ blob:cur-b-2)
  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();
  assert.ok(hook.S.msgs.some((m) => m.localUrl === "blob:cached-a-1"));

  hook.openThread(groupB);
  await flushMicrotasks();
  await flushMicrotasks();
  assert.equal(hook.S.threadCache.size, 2, "cả nhóm A và nhóm B phải nằm trong S.threadCache trước khi đổi tài khoản");
  assert.ok(hook.S.threadCache.has("acc-1|group|g1"), "nhóm A phải nằm trong S.threadCache");
  assert.ok(hook.S.msgs.some((m) => m.localUrl === "blob:cur-b-2"));

  // Xoá lịch sử revoke trước thời điểm đổi tài khoản để kiểm chứng chính xác
  sb.revokedUrls.length = 0;

  // Server báo đã đổi sang tài khoản acc-2 -> boot() dọn session cũ
  serverStatus = { ok: true, login: false, uid: "acc-2" };
  await hook.boot();

  assert.equal(hook.S.uid, "acc-2");
  assert.equal(hook.S.threadCache.size, 0, "đổi tài khoản phải xoá sạch S.threadCache");
  assert.ok(sb.revokedUrls.includes("blob:cached-a-1"), "phải thu hồi blob localUrl trong S.threadCache");
  assert.ok(sb.revokedUrls.includes("blob:cur-b-2"), "phải thu hồi blob localUrl của hội thoại đang mở");
});

test("10. toList() và saveThreadCache(>200 tin) không thu hồi sớm blob localUrl đang dùng, nhưng thu hồi khi rời hội thoại", async () => {
  const manyMsgs = Array.from({ length: 205 }, (_, i) => ({
    id: "m" + i,
    time: 1000 + i,
    sender_id: "me-1",
    kind: "photo",
    localUrl: "blob:m-" + i,
  }));
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      return { messages: manyMsgs, has_more: false };
    }
    return { ok: true, messages: [], files: [], reactions: {}, threads: [] };
  });
  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook } = sb;

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();
  assert.equal(hook.S.msgs.length, 205);
  assert.equal(sb.revokedUrls.length, 0, "khi đang mở hội thoại >200 tin không được thu hồi sớm blob đang dùng");

  hook.toList();
  assert.equal(sb.revokedUrls.length, 5, "toList() chỉ thu hồi 5 tin vượt ngưỡng 200 ngoài cache");
  assert.ok(sb.revokedUrls.includes("blob:m-0"));
  assert.ok(!sb.revokedUrls.includes("blob:m-204"), "tin trong cache phải giữ nguyên blob localUrl qua toList()");

  hook.openThread(groupA);
  assert.equal(hook.S.msgs.length, 200);
  assert.equal(hook.S.msgs[hook.S.msgs.length - 1].localUrl, "blob:m-204");

  hook.openThread(groupB);
  assert.equal(sb.revokedUrls.length, 5, "chuyển sang B vẫn giữ blob trong cache của A");
});

test("11. SSE message cho hội thoại nền tự động ghép vào threadCache (không trùng, mở lại vẽ ngay + gọi after=); reaction SSE vẫn xoá cache", async () => {
  let g1Loads = 0;
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      g1Loads++;
      if (p.searchParams.has("after")) {
        return { messages: [], has_more: false };
      }
      return {
        messages: [{ id: "m1", time: 1000, sender_id: "u1", text: "Tin ban đầu" }],
        has_more: false,
      };
    }
    if (p.pathname === "/api/thread/g2/history") {
      return {
        messages: [{ id: "b1", time: 1010, sender_id: "u2", text: "Bên B" }],
        has_more: false,
      };
    }
    return { ok: true, messages: [], files: [], reactions: {}, threads: [] };
  });
  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  hook.openThread(groupA);
  await flushMicrotasks();
  hook.openThread(groupB);
  await flushMicrotasks();
  assert.ok(hook.S.threadCache.has("me-1|group|g1"));

  const sseMsg = { id: "m2", time: 1020, sender_id: "u1", text: "Tin mới khi đang ở B" };
  hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: sseMsg });
  assert.equal(hook.S.threadCache.has("me-1|group|g1"), true, "SSE message cho hội thoại nền phải giữ lại threadCache");
  const entryAfterFirst = hook.S.threadCache.get("me-1|group|g1");
  assert.deepEqual([...entryAfterFirst.msgs.map((m) => m.id)], ["m1", "m2"], "cache phải chứa cả m1 và m2");

  // Gửi trùng SSE m2 không tạo bản trùng
  hook.onMessageEvent({ thread_type: "group", thread_id: "g1", msg: sseMsg });
  assert.deepEqual([...hook.S.threadCache.get("me-1|group|g1").msgs.map((m) => m.id)], ["m1", "m2"], "gửi trùng SSE m2 không được tạo trùng trong cache");

  // Mở lại g1 vẽ ngay m1 và m2 đồng bộ trước khi /history xong và gọi /history với after=
  hook.openThread(groupA);
  assert.ok(box.querySelector('[data-msg-id="m1"]'), "m1 phải vẽ đồng bộ ngay khi mở lại A");
  assert.ok(box.querySelector('[data-msg-id="m2"]'), "m2 từ SSE nền phải vẽ đồng bộ ngay trước khi /history xong");
  const g1HistCalls = sb.apiCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/history");
  assert.ok(parseUrl(g1HistCalls[g1HistCalls.length - 1].url).searchParams.has("after"), "mở lại g1 phải gọi /history với after=");
  await flushMicrotasks();
  assert.equal(g1Loads, 2);

  // Kiểm tra reaction SSE ở nền vẫn làm mất hiệu lực cache cũ
  hook.openThread(groupB);
  await flushMicrotasks();
  assert.ok(hook.S.threadCache.has("me-1|group|g1"));

  hook.applyReactionEvent({
    thread_type: "group",
    thread_id: "g1",
    message_id: "m1",
    sender_id: "u1",
    icon: "👍",
  });
  assert.equal(hook.S.threadCache.has("me-1|group|g1"), false, "SSE reaction cho hội thoại nền phải xoá cache cũ");
});

test("12. loadHistory luôn dùng mark_read=0, chỉ gọi /seen sau khi vẽ xong và không gọi /seen nếu đã chuyển hội thoại", async () => {
  let g1Def = deferred();
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") return g1Def.promise;
    if (p.pathname === "/api/thread/g2/history") {
      return { messages: [{ id: "b1", time: 2000, sender_id: "u2", text: "Bên B" }], has_more: false };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  // Ca A: tab đang hoạt động, mở hội thoại A chưa có cache
  hook.openThread(groupA);
  const g1Call = sb.apiCalls.find((c) => parseUrl(c.url).pathname === "/api/thread/g1/history");
  assert.ok(g1Call);
  assert.equal(parseUrl(g1Call.url).searchParams.get("mark_read"), "0", "/history phải luôn truyền mark_read=0");
  assert.equal(sb.seenCalls.length, 0, "khi /history đang pending chưa được gọi /seen");

  g1Def.resolve({
    messages: [{ id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Chào" }],
    has_more: false,
  });
  await flushMicrotasks();
  await flushMicrotasks();

  assert.ok(box.querySelector('[data-msg-id="m1"]'), "tin nhắn phải được vẽ vào #msgs");
  assert.equal(sb.seenCalls.length, 1, "sau khi vẽ xong mới gọi /seen đúng 1 lần");
  assert.equal(parseUrl(sb.seenCalls[0].url).pathname, "/api/thread/g1/seen");

  // Ca B: mở lại A (hoặc reset về A chưa cache) rồi chuyển sang B trước khi /history của A xong -> KHÔNG gọi /seen cho A
  sb.seenCalls.length = 0;
  hook.S.threadCache.clear();
  hook.S.cur = null;
  hook.S.msgs = [];
  hook.S.lastTime = 0;
  g1Def = deferred();

  hook.openThread(groupA);
  hook.openThread(groupB);
  await flushMicrotasks();
  const seenBeforeResolve = sb.seenCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/seen").length;
  assert.equal(seenBeforeResolve, 0);

  g1Def.resolve({
    messages: [{ id: "m2", time: 1010, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Trễ" }],
    has_more: false,
  });
  await flushMicrotasks();
  await flushMicrotasks();

  const seenForG1 = sb.seenCalls.filter((c) => parseUrl(c.url).pathname === "/api/thread/g1/seen");
  assert.equal(seenForG1.length, 0, "đã chuyển sang B trước khi /history của A xong thì KHÔNG được gọi /seen cho A");
});

test("13. releaseMsgMedia lưu src khi rời hội thoại và restoreMsgMedia khôi phục src cho video/audio khi mở lại", async () => {
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      if (p.searchParams.has("after")) return { messages: [], has_more: false };
      return {
        messages: [
          { id: "mv1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "video", file_name: "clip.mp4", file_url: "https://cdn.example.com/clip.mp4" },
          { id: "ma1", time: 1010, sender_id: "u1", sender_name: "Lan", kind: "voice", file_name: "voice.m4a", file_url: "https://cdn.example.com/voice.m4a" },
        ],
        has_more: false,
      };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA } = seedTwoGroupsAndUser(sb);
  const { hook, getEl } = sb;
  const box = getEl("msgs");

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  const vid = box.querySelector("video");
  const aud = box.querySelector("audio");
  assert.ok(vid, "phải dựng phần tử <video>");
  assert.ok(aud, "phải dựng phần tử <audio>");
  const vidSrc = vid.getAttribute("src");
  const audSrc = aud.getAttribute("src");
  assert.ok(vidSrc, "video ban đầu phải có src");
  assert.ok(audSrc, "audio ban đầu phải có src");

  hook.toList();
  assert.equal(vid.getAttribute("src"), null, "toList() phải gỡ src khỏi <video>");
  assert.equal(aud.getAttribute("src"), null, "toList() phải gỡ src khỏi <audio>");

  const audLoadsBefore = aud._loadCalls;
  hook.openThread(groupA);
  await flushMicrotasks();
  assert.equal(vid.getAttribute("src"), vidSrc, "mở lại groupA phải khôi phục src cho <video>");
  assert.equal(aud.getAttribute("src"), audSrc, "mở lại groupA phải khôi phục src cho <audio>");
  assert.equal(aud._loadCalls, audLoadsBefore + 1, "restoreMsgMedia không được gọi thêm load() trên audio");

  // Gọi lại openThread(groupA) khi đang ở groupA vẫn giữ nguyên src
  hook.openThread(groupA);
  await flushMicrotasks();
  assert.equal(vid.getAttribute("src"), vidSrc, "mở lại khi đang ở A vẫn phải giữ src <video>");
  assert.equal(aud.getAttribute("src"), audSrc, "mở lại khi đang ở A vẫn phải giữ src <audio>");
});

test("14. Incremental >1000 tin mới (cắt tại MAX_INC_PAGES=20): coi như tải mới, không tiếp offset giữa hai lần mở (tin hết hạn ở giữa không làm sót tin)", async () => {
  const newMsgs = [];
  for (let i = 1; i <= 1001; i++) {
    newMsgs.push({
      id: `n${i}`,
      time: 2000 + i,
      sender_id: i % 2 === 0 ? "u1" : "u2",
      sender_name: i % 2 === 0 ? "Lan" : "Minh",
      kind: "text",
      text: `Tin mới ${i}`,
    });
  }
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      if (!p.searchParams.has("after")) {
        return {
          messages: [
            { id: "m1", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin 1" },
            { id: "m2", time: 1010, sender_id: "u2", sender_name: "Minh", kind: "text", text: "Tin 2" },
          ],
          has_more: false,
          next_offset: 2,
        };
      }
      const after = Number(p.searchParams.get("after"));
      const pool = newMsgs.filter((m) => m.time >= after);
      const offset = Number(p.searchParams.get("offset") || 0);
      const end = Math.max(0, pool.length - offset);
      const start = Math.max(0, end - 50);
      return {
        messages: pool.slice(start, end),
        has_more: start > 0,
        next_offset: start > 0 ? offset + 50 : null,
      };
    }
    if (p.pathname === "/api/thread/g2/history") {
      return {
        messages: [{ id: "b1", time: 1020, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin B1" }],
        has_more: false,
        next_offset: 1,
      };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook } = sb;

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  hook.openThread(groupB);
  await flushMicrotasks();
  await flushMicrotasks();

  hook.openThread(groupA);
  for (let i = 0; i < 120; i++) await flushMicrotasks();

  const incCalls1 = sb.apiCalls
    .map((c) => parseUrl(c.url))
    .filter((u) => u.pathname === "/api/thread/g1/history" && u.searchParams.has("after"));
  assert.equal(incCalls1.length, 20, "phải dừng ở 20 trang incremental (MAX_INC_PAGES)");
  for (const u of incCalls1) assert.equal(u.searchParams.get("after"), "1009");
  assert.equal(hook.S.incNextOffset, 0, "không lưu offset tiếp trang giữa hai lần mở");
  assert.equal(hook.S.threadCache.get("me-1|group|g1").incNextOffset, 0);
  assert.equal(hook.S.lastTime, 3001, "các trang mới nhất đã có ⇒ lastTime là tin mới nhất");
  assert.equal(hook.S.hasMore, true, "phần cũ hơn còn tải tiếp bằng «tải tin cũ»");
  assert.equal(hook.S.nextOffset, 1000, "tải tin cũ tiếp từ sau 1000 tin mới nhất trên toàn lịch sử");
  assert.ok(!hook.S.msgs.some((m) => m.id === "m1"), "bản đệm cũ bị thay, không để lỗ hổng giữa m2 và các tin mới");
  assert.ok(hook.S.msgs.some((m) => m.id === "n1001"));

  // Tin n500 hết hạn giữa hai lần mở: lần mở sau KHÔNG dùng offset cũ ⇒ không lệch hàng, không sót tin nào
  const idx500 = newMsgs.findIndex((m) => m.id === "n500");
  newMsgs.splice(idx500, 1);
  newMsgs.push({ id: "n1002", time: 3002, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin mới 1002" });
  hook.openThread(groupB);
  await flushMicrotasks();
  await flushMicrotasks();
  const callsBeforePhase2 = sb.apiCalls.length;
  hook.openThread(groupA);
  for (let i = 0; i < 40; i++) await flushMicrotasks();
  const incCalls2 = sb.apiCalls
    .slice(callsBeforePhase2)
    .map((c) => parseUrl(c.url))
    .filter((u) => u.pathname === "/api/thread/g1/history" && u.searchParams.has("after"));
  assert.equal(incCalls2.length, 1);
  assert.equal(incCalls2[0].searchParams.get("after"), "3000");
  assert.equal(incCalls2[0].searchParams.get("offset"), null, "không mang offset cũ");
  assert.ok(hook.S.msgs.some((m) => m.id === "n1002"), "tin mới sau đó phải có");
  assert.equal(hook.S.lastTime, 3002);
});

test("15. /seen chỉ gửi tối đa 200 msg_ids mới nhất và khử trùng lặp khi incremental trả về 201 tin", async () => {
  const newMsgs = [];
  for (let i = 1; i <= 201; i++) {
    newMsgs.push({
      id: `n${i}`,
      time: 1000 + i,
      sender_id: i % 2 === 0 ? "u1" : "u2",
      sender_name: i % 2 === 0 ? "Lan" : "Minh",
      kind: "text",
      text: `Tin ${i}`,
    });
  }
  const sb = createSandbox(async (url) => {
    const p = parseUrl(url);
    if (p.pathname === "/api/thread/g1/history") {
      if (!p.searchParams.has("after")) {
        return {
          messages: [{ id: "m0", time: 1000, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin 0" }],
          has_more: false,
          next_offset: 1,
        };
      }
      const offset = Number(p.searchParams.get("offset") || 0);
      if (offset === 0) return { messages: newMsgs.slice(151, 201), has_more: true, next_offset: 50 };
      if (offset === 50) return { messages: [...newMsgs.slice(101, 151), newMsgs[200]], has_more: true, next_offset: 100 };
      if (offset === 100) return { messages: newMsgs.slice(51, 101), has_more: true, next_offset: 150 };
      if (offset === 150) return { messages: newMsgs.slice(1, 51), has_more: true, next_offset: 200 };
      return { messages: newMsgs.slice(0, 1), has_more: false, next_offset: 201 };
    }
    if (p.pathname === "/api/thread/g2/history") {
      return {
        messages: [{ id: "b1", time: 1020, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin B1" }],
        has_more: false,
        next_offset: 1,
      };
    }
    return { ok: true, files: [], reactions: {}, items: [] };
  });
  const { groupA, groupB } = seedTwoGroupsAndUser(sb);
  const { hook } = sb;

  hook.openThread(groupA);
  await flushMicrotasks();
  await flushMicrotasks();

  hook.openThread(groupB);
  await flushMicrotasks();
  await flushMicrotasks();

  sb.seenCalls.length = 0;

  hook.openThread(groupA);
  for (let i = 0; i < 40; i++) await flushMicrotasks();

  assert.equal(sb.seenCalls.length, 1);
  const msgIds = sb.seenCalls[0].body.msg_ids;
  assert.equal(msgIds.length, 200, "msg_ids gửi lên /seen phải bị giới hạn tối đa 200");
  assert.equal(new Set(msgIds).size, 200, "msg_ids gửi lên /seen phải được khử trùng lặp");
  assert.ok(msgIds.includes("n201"), "phải giữ lại tin mới nhất n201");
  assert.ok(msgIds.includes("n2"), "phải giữ đến n2");
  assert.ok(!msgIds.includes("n1"), "tin cũ thứ 201 (n1) phải bị cắt khỏi /seen");
});
