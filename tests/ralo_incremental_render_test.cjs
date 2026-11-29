// Kiểm thử cập nhật DOM từng phần cho sự kiện nền: giữ nguyên <img>/<video>, giữ scrollTop, không dựng lại toàn khung
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.join(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "sse.js"), "utf8");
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

  // Dựng cây DOM tối thiểu khớp index.html để parentNode tồn tại cho #chat-av, #msgs, #list, #info, #me-btn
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
      revokeObjectURL: () => {},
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
      if (u.startsWith("/api/app/status")) {
        return { ok: true, status: 200, json: async () => ({ ok: true, logged_in: true, desktop: "" }) };
      }
      if (u.startsWith("/api/status")) {
        return { ok: true, status: 200, json: async () => ({ ok: true, login: false, uid: "me-1" }) };
      }
      if (fetchHandler) {
        const out = await fetchHandler(u, init);
        if (out && typeof out.json === "function") return out;
        return { ok: true, status: 200, json: async () => out };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true, messages: [], files: [], reactions: {}, threads: [], active: null, calls: [] }) };
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", hash: "" },
    history: { replaceState() {} },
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
    advanceMs: (ms) => { nowMs += ms; },
  };
}

function seedGroupThread(sb, { scrolledUp = true } = {}) {
  const { hook, getEl } = sb;
  const { S } = hook;
  S.uid = "me-1";
  S.me = { id: "me-1", name: "Tôi", avatar: "https://cdn.example.com/me.jpg" };
  S.tab = "chats";
  S.friends = [
    { id: "u1", type: "user", name: "Lan", avatar: "https://cdn.example.com/u1.jpg" },
    { id: "u2", type: "user", name: "Minh", avatar: "https://cdn.example.com/u2.jpg" },
  ];
  S.groups = [
    {
      id: "720717",
      type: "group",
      name: "Nhóm Test",
      avatar: "https://cdn.example.com/g1.jpg",
      member_count: 3,
      top_members: S.friends,
    },
  ];
  S.conv = {
    "group|720717": { thread_type: "group", thread_id: "720717", name: "Nhóm Test", avatar: "https://cdn.example.com/g1.jpg", count: 10, incoming_count: 8, unread: 0, last_ts: 1_700_000_000 - 120, last_text: "Video" },
    "user|u1": { thread_type: "user", thread_id: "u1", name: "Lan", avatar: "https://cdn.example.com/u1.jpg", count: 5, incoming_count: 3, unread: 2, last_ts: 1_700_000_000 - 60, last_text: "Alo" },
  };
  S.cur = S.groups[0];
  S.msgs = [];
  S.files = {};
  S.reacts = {};
  S._reactsJson = "{}";
  hook.mergeMsgs([
    { id: "m1", time: 1_700_000_000 - 300, sender_id: "u1", sender_name: "Lan", sender_avatar: "https://cdn.example.com/u1.jpg", kind: "text", text: "Chào mọi người", raw: { msgId: "m1", cliMsgId: "c1" } },
    { id: "m2", time: 1_700_000_000 - 250, sender_id: "u2", sender_name: "Minh", sender_avatar: "https://cdn.example.com/u2.jpg", kind: "photo", file_name: "anh.jpg", file_url: "https://cdn.example.com/p1.jpg", thumb_url: "https://cdn.example.com/p1t.jpg", text: "Ảnh nè", raw: { msgId: "m2", cliMsgId: "c2" } },
    { id: "m3", time: 1_700_000_000 - 200, sender_id: "u1", sender_name: "Lan", sender_avatar: "https://cdn.example.com/u1.jpg", kind: "video", file_name: "clip.mp4", file_url: "https://cdn.example.com/v1.mp4", thumb_url: "https://cdn.example.com/v1t.jpg", text: "Video", raw: { msgId: "m3", cliMsgId: "c3" } },
    { id: "m4", time: 1_700_000_000 - 150, sender_id: "u1", sender_name: "Lan", kind: "photo", file_url: "https://cdn.example.com/a1.jpg", thumb_url: "https://cdn.example.com/a1t.jpg", raw: { msgId: "m4", cliMsgId: "c4", content: { params: JSON.stringify({ group_layout_id: "alb-1", id_in_group: 0, total_item_in_group: 3 }) } } },
    { id: "m5", time: 1_700_000_000 - 149, sender_id: "u2", sender_name: "Minh", kind: "photo", file_url: "https://cdn.example.com/a2.jpg", thumb_url: "https://cdn.example.com/a2t.jpg", raw: { msgId: "m5", cliMsgId: "c5", content: { params: JSON.stringify({ group_layout_id: "alb-1", id_in_group: 1, total_item_in_group: 3 }) } } },
    { id: "m6", time: 1_700_000_000 - 100, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Nhắc @Minh xem ảnh", mentions: [{ uid: "u2", pos: 5, len: 5 }], raw: { msgId: "m6", cliMsgId: "c6" } },
  ], S.cur);
  const box = getEl("msgs");
  box.clientHeight = 500;
  box.scrollHeight = 2000;
  box.scrollTop = scrolledUp ? 320 : 1500;
  hook.refreshPeople();
  hook.renderMsgs();
  if (typeof hook.renderBadges === "function") hook.renderBadges();
  if (scrolledUp) box.scrollTop = 320;
  else box.scrollTop = 1500;
  return box;
}

test("1. Đổi biểu cảm (loadReactions 4s poll & SSE reaction): chỉ cập nhật chip biểu cảm, giữ nguyên <img>/<video> và scrollTop", async () => {
  let serverReacts = { m1: { u2: "/-heart" } };
  const sb = createSandbox(async (url) => {
    if (url.startsWith("/api/reaction/list")) return { reactions: serverReacts };
    return { ok: true, messages: [], files: [], threads: [] };
  });
  const box = seedGroupThread(sb, { scrolledUp: true });
  const { hook } = sb;

  const imgsBefore = box.querySelectorAll("img");
  const videosBefore = box.querySelectorAll("video");
  assert.ok(imgsBefore.length >= 6, "phải có ảnh tin nhắn, album và avatar trong #msgs");
  assert.equal(videosBefore.length, 1, "phải có 1 video trong #msgs");
  const replaceBefore = box._replaceCount;

  // a) Poll loadReactions phát hiện cảm xúc mới trên m2
  serverReacts = { m1: { u2: "/-heart" }, m2: { u1: "/-strong", u2: ":>" } };
  await hook.loadReactions();

  const imgsAfterPoll = box.querySelectorAll("img");
  const videosAfterPoll = box.querySelectorAll("video");
  assert.equal(imgsAfterPoll.length >= imgsBefore.length, true);
  // Mọi <img> gốc (trước đó) của tin nhắn phải là CÙNG đối tượng DOM (note: reactionIconEl cũng dùng <img> nên lọc non-rx-img)
  const msgMediaImgsBefore = imgsBefore.filter((x) => !x.classList.contains("rx-img"));
  const msgMediaImgsAfterPoll = imgsAfterPoll.filter((x) => !x.classList.contains("rx-img"));
  assert.equal(msgMediaImgsAfterPoll.length, msgMediaImgsBefore.length);
  for (let i = 0; i < msgMediaImgsBefore.length; i++) {
    assert.ok(msgMediaImgsAfterPoll[i] === msgMediaImgsBefore[i], `ảnh/avatar #${i} phải là CÙNG DOM node sau loadReactions`);
  }
  assert.ok(videosAfterPoll[0] === videosBefore[0], "video phải là CÙNG DOM node sau loadReactions");
  assert.equal(box.scrollTop, 320, "scrollTop phải giữ nguyên khi đổi biểu cảm");
  assert.equal(box._replaceCount, replaceBefore, "#msgs.replaceChildren không được gọi khi đổi biểu cảm");

  const m2Row = box.querySelector('[data-msg-id="m2"]');
  assert.equal(m2Row.querySelector(".rpill").getAttribute("data-total"), "2");

  // b) SSE applyReactionEvent thay đổi & gỡ cảm xúc trên m1
  hook.applyReactionEvent({ thread_type: "group", thread_id: "720717", message_id: "m1", cli_msg_id: "c1", sender_id: "u2", icon: "" });
  const m1Row = box.querySelector('[data-msg-id="m1"]');
  assert.ok(m1Row.querySelector(".rchips") === null, "gỡ hết cảm xúc phải bỏ .rchips của m1");
  const msgMediaImgsAfterSse = box.querySelectorAll("img").filter((x) => !x.classList.contains("rx-img"));
  for (let i = 0; i < msgMediaImgsBefore.length; i++) {
    assert.ok(msgMediaImgsAfterSse[i] === msgMediaImgsBefore[i], `ảnh/avatar #${i} phải giữ nguyên sau SSE reaction`);
  }
  assert.equal(box.scrollTop, 320);
  assert.equal(box._replaceCount, replaceBefore);
});

test("2. Tin mới đến (SSE onMessageEvent + loadFiles + startPoll + onRecover catchUpThread): chèn thêm, giữ nguyên <img>/<video> cũ và scrollTop", async () => {
  let pollMsgs = [];
  const sb = createSandbox(async (url) => {
    if (url.startsWith("/api/file/list")) return { files: [] };
    if (url.includes("/updates")) return { messages: pollMsgs };
    if (url.startsWith("/api/reaction/list")) return { reactions: {} };
    if (url.startsWith("/api/conversations")) return { threads: Object.values(sb.hook.S.conv) };
    return { ok: true, calls: [], active: null };
  });
  const box = seedGroupThread(sb, { scrolledUp: true });
  const { hook } = sb;

  const oldImgs = box.querySelectorAll("img").filter((x) => !x.classList.contains("rx-img"));
  const oldVideo = box.querySelectorAll("video")[0];
  const replaceBefore = box._replaceCount;

  // a) Tin văn bản có @Minh đến khi đang cuộn lên
  hook.onMessageEvent({
    thread_type: "group",
    thread_id: "720717",
    msg: {
      id: "m7",
      time: 1_700_000_000 - 50,
      sender_id: "u2",
      sender_name: "Minh",
      kind: "text",
      text: "Chào @Lan nhé",
      mentions: [{ uid: "u1", pos: 5, len: 4 }],
      raw: { msgId: "m7", cliMsgId: "c7" },
    },
  });
  await new Promise((r) => setImmediate(r));

  assert.equal(box.scrollTop, 320, "đang cuộn lên thì tin mới đến KHÔNG đổi scrollTop");
  assert.equal(sb.seenCalls.length, 0, "đang cuộn lên không gọi /seen");
  assert.equal(box._replaceCount, replaceBefore, "chèn tin mới không được replaceChildren toàn #msgs");
  const imgsAfterM7 = box.querySelectorAll("img").filter((x) => !x.classList.contains("rx-img"));
  for (let i = 0; i < oldImgs.length; i++) {
    assert.ok(imgsAfterM7[i] === oldImgs[i], `ảnh cũ #${i} phải giữ nguyên DOM node khi nhận tin mới`);
  }
  assert.ok(box.querySelectorAll("video")[0] === oldVideo, "video cũ phải giữ nguyên DOM node");
  const m7Row = box.querySelector('[data-msg-id="m7"]');
  assert.ok(m7Row && m7Row.querySelector(".mention"), "tin mới phải giữ tô màu @Tên (.mention)");

  // b) Ảnh thứ 3 của album alb-1 tới (khác sender_id) -> album nâng từ n2 lên n3, 2 ảnh album cũ giữ nguyên ===
  const a1ImgBefore = box.querySelector('[data-tile-id="m4"] img');
  const a2ImgBefore = box.querySelector('[data-tile-id="m5"] img');
  assert.ok(a1ImgBefore && a2ImgBefore);
  hook.onMessageEvent({
    thread_type: "group",
    thread_id: "720717",
    msg: {
      id: "m8",
      time: 1_700_000_000 - 40,
      sender_id: "me-1",
      kind: "photo",
      file_url: "https://cdn.example.com/a3.jpg",
      thumb_url: "https://cdn.example.com/a3t.jpg",
      raw: { msgId: "m8", cliMsgId: "c8", content: { params: JSON.stringify({ group_layout_id: "alb-1", id_in_group: 2, total_item_in_group: 3 }) } },
    },
  });
  await new Promise((r) => setImmediate(r));
  const albGrid = box.querySelector(".album");
  assert.ok(albGrid && albGrid.classList.contains("n3"), "album phải cập nhật thành .album.n3");
  assert.ok(box.querySelector('[data-tile-id="m4"] img') === a1ImgBefore, "ảnh 1 của album phải giữ nguyên DOM node");
  assert.ok(box.querySelector('[data-tile-id="m5"] img') === a2ImgBefore, "ảnh 2 của album phải giữ nguyên DOM node");
  assert.equal(box.scrollTop, 320);

  // c) SSE onRecover (catchUpThread) nhận thêm m9 -> vẫn giữ nguyên <img>/<video> cũ và scrollTop
  pollMsgs = [{ id: "m9", time: 1_700_000_000 - 30, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin bù SSE" }];
  hook.connectSse();
  sb.sources[0].open();
  await new Promise((r) => setImmediate(r));
  sb.sources[0].error();
  // kích hoạt onRecover khi stream mở lại
  sb.document.dispatchDocEvent("visibilitychange");
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));

  assert.ok(box.querySelector('[data-msg-id="m9"]'), "catchUpThread phải chèn m9");
  assert.ok(box.querySelectorAll("video")[0] === oldVideo, "video cũ vẫn là CÙNG node sau catchUpThread");
  assert.equal(box.scrollTop, 320);
  assert.equal(box._replaceCount, replaceBefore);
});

test("3. SSE recall / delete: cập nhật đúng tin bị đổi, giữ nguyên <img>/<video> tin khác và scrollTop", () => {
  const sb = createSandbox();
  const box = seedGroupThread(sb, { scrolledUp: true });
  const { hook } = sb;

  hook.connectSse();
  sb.sources[0].open();

  const photoImg = box.querySelector('[data-msg-id="m2"] img.photo');
  const videoEl = box.querySelector('[data-msg-id="m3"] video');
  const replaceBefore = box._replaceCount;

  // Thu hồi m1 và xoá m6
  sb.sources[0].emit("recall", JSON.stringify({ thread_type: "group", thread_id: "720717", msg_ids: ["m1"] }));
  sb.sources[0].emit("delete", JSON.stringify({ thread_type: "group", thread_id: "720717", msg_ids: ["m6"] }));

  assert.ok(box.querySelector('[data-msg-id="m6"]') === null, "tin bị xoá phải biến mất khỏi DOM");
  const sysMsgs = box.querySelectorAll(".sysmsg");
  assert.ok(sysMsgs.some((el) => el.textContent.includes("Tin nhắn đã được thu hồi")), "tin thu hồi phải đổi thành .sysmsg");
  assert.ok(box.querySelector('[data-msg-id="m2"] img.photo') === photoImg, "ảnh tin m2 giữ nguyên DOM node");
  assert.ok(box.querySelector('[data-msg-id="m3"] video') === videoEl, "video tin m3 giữ nguyên DOM node");
  assert.equal(box.scrollTop, 320);
  assert.equal(box._replaceCount, replaceBefore);
});

test("4. SSE mark_seen + loadConversations (20s) + refreshPeople + bộ đếm thời gian 30s + SSE onOpen/onClose: giữ nguyên DOM hội thoại, avatar <img> và #msgs", async () => {
  let serverThreads = null;
  const sb = createSandbox(async (url) => {
    if (url.startsWith("/api/conversations")) return { threads: serverThreads };
    if (url.startsWith("/api/svc/get_pin_conversations")) return { pins: [] };
    if (url.startsWith("/api/reaction/list")) return { reactions: {} };
    return { ok: true, calls: [], active: null };
  });
  const box = seedGroupThread(sb, { scrolledUp: true });
  const { hook, getEl } = sb;
  const listEl = getEl("list");
  const footEl = getEl("list-foot");

  serverThreads = [
    { thread_type: "group", thread_id: "720717", name: "Nhóm Test", avatar: "https://cdn.example.com/g1.jpg", count: 10, incoming_count: 8, unread: 0, last_ts: 1_700_000_000 - 120, last_text: "Video" },
    { thread_type: "user", thread_id: "u1", name: "Lan", avatar: "https://cdn.example.com/u1.jpg", count: 5, incoming_count: 3, unread: 0, last_ts: 1_700_000_000 - 60, last_text: "Alo" },
  ];

  const listImgsBefore = listEl.querySelectorAll("img");
  const chatAvImgBefore = getEl("chat-av").querySelector("img");
  const msgImgsBefore = box.querySelectorAll("img").filter((x) => !x.classList.contains("rx-img"));
  const listReplaceBefore = listEl._replaceCount;
  const msgsReplaceBefore = box._replaceCount;
  const rowsBefore = [...listEl.children];

  assert.equal(listImgsBefore.length, 2);
  assert.ok(chatAvImgBefore);

  hook.connectSse();
  sb.sources[0].open();
  await new Promise((r) => setImmediate(r));

  // SSE mark_seen từ thiết bị khác cho user|u1 -> bỏ badge unread, không dựng lại cả danh sách
  sb.sources[0].emit("mark_seen", JSON.stringify({ thread_type: "user", thread_id: "u1", unread: 0 }));
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));

  // Chạy chu kỳ loadConversations() 20s + patchListTimes() 30s + SSE onClose / resume onOpen
  sb.advanceMs(120_000);
  await hook.loadConversations();
  if (typeof hook.patchListTimes === "function") hook.patchListTimes();
  sb.sources[0].error();
  assert.ok(footEl.textContent.includes("đang nối…"), "khi mất SSE thì foot hiện đang nối…");
  sb.document.dispatchDocEvent("visibilitychange");
  sb.sources.at(-1).open();
  await new Promise((r) => setImmediate(r));

  const rowsAfter = [...listEl.children];
  assert.equal(rowsAfter.length, rowsBefore.length);
  for (let i = 0; i < rowsBefore.length; i++) {
    assert.ok(rowsAfter[i] === rowsBefore[i], `<li> hội thoại #${i} phải là CÙNG node DOM`);
  }
  const listImgsAfter = listEl.querySelectorAll("img");
  for (let i = 0; i < listImgsBefore.length; i++) {
    assert.ok(listImgsAfter[i] === listImgsBefore[i], `avatar hội thoại #${i} phải là CÙNG <img>`);
  }
  assert.ok(listEl.querySelector('[data-conv-key="user|u1"] .badge') === null, "badge chưa đọc của u1 phải bị gỡ");
  assert.equal(getEl("dot-chats").hidden, true, "dot-chats phải ẩn khi hết chưa đọc");
  assert.ok(getEl("chat-av").querySelector("img") === chatAvImgBefore, "#chat-av <img> không được tạo lại khi refreshPeople");
  const msgImgsAfter = box.querySelectorAll("img").filter((x) => !x.classList.contains("rx-img"));
  for (let i = 0; i < msgImgsBefore.length; i++) {
    assert.ok(msgImgsAfter[i] === msgImgsBefore[i], `ảnh/avatar #${i} trong #msgs không được tạo lại`);
  }
  assert.equal(box.scrollTop, 320);
  assert.equal(listEl._replaceCount, listReplaceBefore, "#list.replaceChildren không được gọi lại");
  assert.equal(box._replaceCount, msgsReplaceBefore, "#msgs.replaceChildren không được gọi lại");
  assert.ok(footEl.textContent.includes("tức thì"), "trạng thái SSE ở foot vẫn cập nhật");
});

test("5. loadCalls() định kỳ 2s khi không đổi cuộc gọi: không dựng lại bảng #info đang mở", async () => {
  const sb = createSandbox(async (url) => {
    if (url === "/api/calls") return { active: null, calls: [] };
    return { ok: true, data: {} };
  });
  seedGroupThread(sb, { scrolledUp: true });
  const { hook, getEl } = sb;
  hook.S.info = true;
  hook.syncInfo();

  const infoBox = getEl("info");
  const infoImgsBefore = infoBox.querySelectorAll("img");
  const infoChildrenBefore = [...infoBox.children];
  assert.ok(infoChildrenBefore.length > 0 && infoImgsBefore.length > 0);

  await hook.loadCalls();
  await hook.loadCalls();

  assert.equal(infoBox.children.length, infoChildrenBefore.length);
  for (let i = 0; i < infoChildrenBefore.length; i++) {
    assert.ok(infoBox.children[i] === infoChildrenBefore[i], `#info child #${i} không được dựng lại khi loadCalls không đổi`);
  }
  const infoImgsAfter = infoBox.querySelectorAll("img");
  for (let i = 0; i < infoImgsBefore.length; i++) {
    assert.ok(infoImgsAfter[i] === infoImgsBefore[i], `ảnh trong #info #${i} không được tạo lại`);
  }
});

test("6. Đang ở đáy + visible + focus + startPoll(): tin mới chèn thêm giữ nguyên <img> cũ, tự cuộn xuống đáy và gọi /seen", async () => {
  let pollMsgs = [];
  const sb = createSandbox(async (url) => {
    if (url.startsWith("/api/file/list")) return { files: [] };
    if (url.includes("/updates")) return { messages: pollMsgs };
    if (url.startsWith("/api/reaction/list")) return { reactions: {} };
    if (url.startsWith("/api/conversations")) return { threads: Object.values(sb.hook.S.conv) };
    return { ok: true, calls: [], active: null };
  });
  const box = seedGroupThread(sb, { scrolledUp: false });
  const { hook } = sb;

  const oldImgs = box.querySelectorAll("img").filter((x) => !x.classList.contains("rx-img"));
  const oldVideo = box.querySelectorAll("video")[0];
  const replaceBefore = box._replaceCount;

  // Giả lập chiều cao tăng khi chèn tin mới ở cuối
  const origAppend = box.append.bind(box);
  box.append = (...cs) => { origAppend(...cs); box.scrollHeight = 2200; };
  const origInsertBefore = box.insertBefore.bind(box);
  box.insertBefore = (node, ref) => { const r = origInsertBefore(node, ref); box.scrollHeight = 2200; return r; };

  // Tin mới qua SSE khi đang ở đáy
  hook.onMessageEvent({
    thread_type: "group",
    thread_id: "720717",
    msg: { id: "m10", time: 1_700_000_000 - 20, sender_id: "u1", sender_name: "Lan", kind: "text", text: "Tin ở đáy", raw: { msgId: "m10", cliMsgId: "c10" } },
  });
  await new Promise((r) => setImmediate(r));

  assert.equal(box.scrollTop, 2200, "đang ở đáy thì phải tự cuộn xuống cuối mới");
  assert.equal(sb.seenCalls.length, 1, "đang ở đáy + focus phải gọi /seen");
  assert.equal(box._replaceCount, replaceBefore);
  const imgsAfter = box.querySelectorAll("img").filter((x) => !x.classList.contains("rx-img"));
  for (let i = 0; i < oldImgs.length; i++) {
    assert.ok(imgsAfter[i] === oldImgs[i], `ảnh cũ #${i} phải giữ nguyên DOM node khi ở đáy`);
  }
  assert.ok(box.querySelectorAll("video")[0] === oldVideo);

  // Vòng bù startPoll() khi SSE im > 20s
  hook.S.sse = true;
  hook.S.sseSeen = sb.sandbox.Date.now() - 25_000;
  pollMsgs = [{ id: "m11", time: 1_700_000_000 - 10, sender_id: "u2", sender_name: "Minh", kind: "text", text: "Tin bù poll" }];
  hook.startPoll();
  const pollInt = sb.intervals.filter((it) => it.ms === 3000 && !it.cleared).at(-1);
  assert.ok(pollInt, "phải đăng ký interval 3000ms của startPoll");
  await pollInt.fn();

  assert.ok(box.querySelector('[data-msg-id="m11"]'), "startPoll phải chèn tin bù m11");
  assert.ok(box.querySelectorAll("video")[0] === oldVideo, "video cũ vẫn là CÙNG node sau startPoll");
  assert.equal(box._replaceCount, replaceBefore);
});
