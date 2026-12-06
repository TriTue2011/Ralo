"use strict";

// Bộ test cho tính năng Bảng phím tắt & Quick Switcher (Ctrl/Cmd+K):
// - Mở/đóng/toggle #quick-switcher (#qs-input, #qs-list) bằng Ctrl/Cmd+K và Esc, trả focus
// - Không mở khi #qr đang hiện (hidden === false) hoặc #privacy-lock đang tồn tại
// - Tìm bỏ dấu bằng plain / matchesQuery qua cả S.conv và danh bạ (S.friends / S.groups)
// - Điều hướng ArrowDown / ArrowUp (vòng đầu/cuối) + Enter gọi openThread và đóng hộp thoại
// - Không chiếm phím khi đang gõ trong #msg-in (contenteditable) hoặc <input>; chỉ Ctrl/Cmd+K, Ctrl/Cmd+F (khi có S.cur), Esc
// - Bảng dữ liệu dùng chung hook.SHORTCUTS: setShortcuts(), renderSettings("set-shortcuts"), cogMenu(), SET_GROUPS, dispatchShortcut
// - Không rò rỉ listener keydown trên document khi mở/đóng Quick Switcher 30 lần

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const SSE_JS_PATH = path.join(__dirname, "..", "static", "zalo", "sse.js");
const APP_JS_PATH = path.join(__dirname, "..", "static", "zalo", "app.js");

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    const s = String(sel || "").trim();
    if (!s) return false;
    if (s.startsWith("#")) return node.id === s.slice(1);
    const clsAttr = /^\.([\w-]+)\[([^\]]+)\]$/.exec(s);
    if (clsAttr) {
      const hasCls = String(node.className || "").split(/\s+/).includes(clsAttr[1]);
      const attrName = clsAttr[2].split("=")[0];
      return hasCls && (node.getAttribute(attrName) !== null || node[attrName] !== undefined);
    }
    if (s.startsWith(".")) return String(node.className || "").split(/\s+/).includes(s.slice(1));
    if (s === 'input[type="search"]' || s === "input[type=search]") {
      return node.tagName === "INPUT" && node.type === "search";
    }
    const m = /^(\w+)\[([^\]]+)\]$/.exec(s);
    if (m) {
      const attrName = m[2].split("=")[0];
      return node.tagName.toLowerCase() === m[1].toLowerCase() &&
        (node.getAttribute(attrName) !== null || node[attrName] !== undefined);
    }
    return String(node.tagName || "").toLowerCase() === s.toLowerCase();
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

  let body;
  let documentElement;

  const makeText = (v) => ({
    nodeType: 3,
    nodeValue: String(v ?? ""),
    parentNode: null,
    get textContent() { return this.nodeValue; },
    set textContent(val) { this.nodeValue = String(val ?? ""); },
    splitText(offset) {
      if (offset < 0 || offset > this.nodeValue.length) throw new Error("IndexSizeError");
      const rest = makeText(this.nodeValue.slice(offset));
      this.nodeValue = this.nodeValue.slice(0, offset);
      if (this.parentNode) {
        const idx = this.parentNode.children.indexOf(this);
        rest.parentNode = this.parentNode;
        this.parentNode.children.splice(idx + 1, 0, rest);
      }
      return rest;
    },
    remove() {
      if (this.parentNode) this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
      this.parentNode = null;
    },
    cloneNode() { return makeText(this.nodeValue); },
  });

  const makeEl = (id, tag = "div") => {
    let text = "";
    let html = "";
    let selectionRange = [0, 0];
    const attrs = Object.create(null);
    const cssVars = Object.create(null);
    const classes = new Set();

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
      selected: false,
      open: false,
      isContentEditable: id === "msg-in",
      src: "",
      href: "",
      type: "",
      title: "",
      placeholder: "",
      muted: false,
      get hidden() { return Boolean(attrs.hidden !== undefined && attrs.hidden !== "false"); },
      set hidden(v) {
        if (v) attrs.hidden = "";
        else delete attrs.hidden;
      },
      get className() { return [...classes].join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = [...classes].join(" ");
      },
      get childNodes() { return this.children; },
      get isConnected() {
        let cur = this;
        while (cur) {
          if (cur === body || cur === documentElement) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      classList: {
        add(...xs) { xs.forEach((x) => x && classes.add(x)); attrs.class = [...classes].join(" "); },
        remove(...xs) { xs.forEach((x) => x && classes.delete(x)); attrs.class = [...classes].join(" "); },
        toggle(x, f) {
          if (f === undefined) {
            if (classes.has(x)) classes.delete(x);
            else classes.add(x);
          } else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = [...classes].join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const event = Object.assign({
          target: el,
          currentTarget: el,
          defaultPrevented: false,
          _stopped: false,
          preventDefault() { event.defaultPrevented = true; },
          stopPropagation() { event._stopped = true; },
        }, ev);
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
        if (c.parentNode && Array.isArray(c.parentNode.children)) {
          c.parentNode.children = c.parentNode.children.filter((x) => x !== c);
          c.parentNode.firstChild = c.parentNode.children[0] || null;
        }
        if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        this.children.push(c);
        this.firstChild = this.children[0] || null;
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          const list = [...c.children];
          c.children = [];
          for (const ch of list) this.insertBefore(ch, ref);
          return c;
        }
        if (c.parentNode && Array.isArray(c.parentNode.children)) {
          c.parentNode.children = c.parentNode.children.filter((x) => x !== c);
        }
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
      after(...cs) {
        if (!this.parentNode) return;
        const idx = this.parentNode.children.indexOf(this);
        if (idx < 0) return;
        const nodes = cs.flat().filter((x) => x !== null && x !== undefined && x !== false).map((x) => (typeof x === "object" ? x : document.createTextNode(x)));
        nodes.forEach((n) => { n.parentNode = this.parentNode; n.parentElement = this.parentNode; });
        this.parentNode.children.splice(idx + 1, 0, ...nodes);
      },
      prepend(...cs) {
        const nodes = cs.flat().filter((x) => x !== null && x !== undefined && x !== false).map((x) => (typeof x === "object" ? x : document.createTextNode(x)));
        nodes.forEach((n) => { n.parentNode = this; n.parentElement = this; });
        this.children.unshift(...nodes);
        this.firstChild = this.children[0] || null;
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
      removeChild(c) {
        this.children = this.children.filter((x) => x !== c);
        this.firstChild = this.children[0] || null;
        if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
        return c;
      },
      cloneNode(deep) {
        const cp = makeEl("", this.tagName.toLowerCase());
        cp.className = this.className;
        if (deep) for (const c of this.children) cp.appendChild(c.cloneNode ? c.cloneNode(true) : { ...c });
        return cp;
      },
      contains(other) {
        if (other === this) return true;
        for (const c of this.children) {
          if (c === other) return true;
          if (c && c.contains && c.contains(other)) return true;
        }
        return false;
      },
      focus() { document.activeElement = el; },
      blur() { if (document.activeElement === el) document.activeElement = body; },
      select() { selectionRange = [0, String(el.value || "").length]; },
      setSelectionRange(a, b) { selectionRange = [a, b]; el.selectionStart = a; el.selectionEnd = b; },
      get selectionStart() { return selectionRange[0]; },
      set selectionStart(v) { selectionRange[0] = v; },
      get selectionEnd() { return selectionRange[1]; },
      set selectionEnd(v) { selectionRange[1] = v; },
      click() {
        const ev = { currentTarget: this, target: this, preventDefault() { ev.defaultPrevented = true; }, stopPropagation() {} };
        for (const fn of [...(this.listeners.click || [])]) fn.call(this, ev);
        return ev;
      },
      scrollIntoView() {},
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        if (k === "id") {
          this.id = s;
          elements.set(s, this);
        } else if (k === "class") {
          this.className = s;
        } else if (k === "src") {
          this.src = s;
        } else if (k === "selected") {
          this.selected = v !== false && v !== null;
        } else if (k === "open") {
          this.open = v !== false && v !== null;
        } else if (k === "hidden") {
          this.hidden = v !== false && v !== "false" && v !== null;
        }
        attrs[k] = s;
      },
      getAttribute(k) {
        if (k in attrs) return attrs[k];
        return this[k] !== undefined && typeof this[k] !== "function" && typeof this[k] !== "object" ? String(this[k]) : null;
      },
      hasAttribute(k) { return k in attrs; },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "src") this.src = "";
        if (k === "class") classes.clear();
        if (k === "hidden") this.hidden = false;
      },
      closest(sel) {
        let cur = this;
        while (cur) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
      querySelector(sel) { return findOne(this, sel); },
      querySelectorAll(sel) { return findAll(this, sel); },
      getElementsByTagName() { return []; },
      getBoundingClientRect() { return { left: 10, right: 100, top: 10, bottom: 40, width: 90, height: 30 }; },
      get textContent() {
        if (this.children.length) return this.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
        return text;
      },
      set textContent(v) {
        const s = String(v ?? "");
        text = s;
        this.children = s ? [makeText(s)] : [];
        if (this.children[0]) this.children[0].parentNode = this;
        this.firstChild = this.children[0] || null;
      },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
      get innerText() { return this.textContent; },
      set innerText(v) { this.textContent = v; },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
      get offsetWidth() { return 100; },
      get offsetHeight() { return 40; },
    };
    return el;
  };

  body = makeEl("body", "body");
  documentElement = makeEl("html", "html");
  documentElement.appendChild(body);

  const ensureEl = (id, tag = "div") => {
    const existing = findOne(body, "#" + String(id));
    if (existing) return existing;
    const el = makeEl(id, tag);
    if (id === "msg-in") el.isContentEditable = true;
    elements.set(id, el);
    return el;
  };

  const getEl = (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null;

  const paneIds = new Set([
    "pane-empty", "pane-chat", "pane-contacts", "pane-calls",
    "pane-feed", "pane-watch", "pane-services", "pane-cloud", "pane-settings",
  ]);
  const shellIds = [
    "app", "mainpane", "pane-empty", "pane-chat", "msgs", "msg-in", "q", "list", "list-foot",
    "chips", "info", "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video",
    "btn-send", "btn-like", "btn-cog", "btn-attach", "btn-img", "btn-sticker", "btn-emoji",
    "btn-quickmsg", "btn-thread-svc", "btn-more", "btn-reload", "btn-chat-search",
    "btn-scroll-bottom", "scroll-down-badge", "chat-back", "me-btn",
    "chat-search", "chat-search-in", "chat-search-count", "chat-search-more",
    "chat-search-prev", "chat-search-next", "chat-search-close",
    "qr", "qr-choose", "qr-scan", "qr-status", "qr-slot", "qr-again", "qr-back", "qr-switch",
    "stickers", "emoji", "callcard", "vidwin", "dot-chats", "dot-watch", "dot-calls", "toast",
    "chat-notice", "chat-av", "chat-name", "chat-sub", "selbar", "file-in", "img-in",
    "contacts-page", "contacts-title", "pane-contacts", "calls-page", "calls-sub", "pane-calls",
    "feed-page", "pane-feed", "watch-page", "watch-sub", "pane-watch",
    "svc-page", "svc-sub", "pane-services", "cloud-page", "pane-cloud",
    "set-page", "pane-settings",
  ];
  for (const id of shellIds) {
    const tag = (id === "q" || id === "chat-search-in" || id === "file-in" || id === "img-in") ? "input" : "div";
    const el = ensureEl(id, tag);
    if (paneIds.has(id)) el.className = "pane";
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
    body.append(el);
  }
  getEl("q").type = "search";
  getEl("chat-search").hidden = true;
  const qWrap1 = makeEl("", "div");
  const qWrap2 = makeEl("", "div");
  qWrap2.append(getEl("q"));
  qWrap1.append(qWrap2);
  body.append(qWrap1);

  const document = {
    activeElement: body,
    getElementById: getEl,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: makeText,
    createTreeWalker() { return { nextNode: () => null }; },
    createRange() {
      return {
        startContainer: null, startOffset: 0, endContainer: null, endOffset: 0, collapsed: true,
        setStart() {}, setEnd() {}, collapse() {}, selectNodeContents() {},
        cloneRange() { return this; },
        extractContents() { return makeEl("", "#fragment"); },
      };
    },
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
      const event = Object.assign({
        target: document.activeElement || body,
        currentTarget: document,
        defaultPrevented: false,
        _stopped: false,
        preventDefault() { event.defaultPrevented = true; },
        stopPropagation() { event._stopped = true; },
      }, ev);
      for (const x of [...(docListeners.get(event.type) || [])]) {
        x.fn.call(document, event);
      }
      return event;
    },
    execCommand() {},
    body,
    documentElement,
    title: "",
    cookie: "",
    hidden: false,
  };

  return { elements, getEl, document, docListeners, makeEl, findAll, findOne };
}

function walk(node, visit) {
  if (!node || typeof node !== "object") return;
  visit(node);
  for (const c of node.children || []) walk(c, visit);
}
function findNode(root, pred) {
  let found = null;
  walk(root, (n) => { if (!found && pred(n)) found = n; });
  return found;
}
function findNodes(root, pred) {
  const out = [];
  walk(root, (n) => { if (pred(n)) out.push(n); });
  return out;
}
function flushMicrotasks(n = 30) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

// Phát sự kiện keydown theo thứ tự capture (document) -> target -> ancestors -> bubble (document)
function pressKey(env, targetOrDoc, props = {}) {
  const { document, docListeners } = env;
  const isDoc = targetOrDoc === document || !targetOrDoc;
  const target = isDoc ? (document.activeElement || document.body) : targetOrDoc;
  const event = Object.assign({
    type: "keydown",
    key: "",
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    shiftKey: false,
    target,
    currentTarget: target,
    defaultPrevented: false,
    _stopped: false,
    preventDefault() { event.defaultPrevented = true; },
    stopPropagation() { event._stopped = true; },
  }, props);

  const docList = [...(docListeners.get("keydown") || [])];
  for (const x of docList) {
    if (x.cap && !event._stopped) {
      event.currentTarget = document;
      x.fn.call(document, event);
    }
  }
  if (!isDoc && !event._stopped) {
    let cur = target;
    while (cur && !event._stopped) {
      event.currentTarget = cur;
      for (const fn of [...((cur.listeners && cur.listeners.keydown) || [])]) {
        fn.call(cur, event);
        if (event._stopped) break;
      }
      cur = cur.parentNode;
    }
  }
  if (!event._stopped) {
    for (const x of docList) {
      if (!x.cap && !event._stopped) {
        event.currentTarget = document;
        x.fn.call(document, event);
      }
    }
  }
  return event;
}

function loadApp(opts = {}) {
  const dom = createMockDom();
  const { elements, getEl, document, docListeners } = dom;
  const storage = new Map(Object.entries(opts.initialStorage || {}));
  const fetchCalls = [];
  const timers = [];
  const intervals = [];
  const eventSources = [];

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; this.closed = false; eventSources.push(this); }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    open() { this.onopen?.(); }
    close() { this.closed = true; }
  }

  const defaultFetch = async (url, init) => {
    const u = String(url);
    fetchCalls.push({ url: u, method: (init && init.method) || "GET", body: init && init.body });
    const base = u.split("?")[0];
    if (opts.fetchHandler) {
      const handled = await opts.fetchHandler(u, base, init);
      if (handled !== undefined) return handled;
    }
    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => (opts.appStatus || { logged_in: true }) };
    if (base === "/api/status") return { ok: true, status: 200, json: async () => (opts.status || { login: true, uid: "1001" }) };
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ threads: [] }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    if (base === "/api/settings/ha_devices") return { ok: true, status: 200, json: async () => ({ devices: { mic: [], speaker: [], camera: [] } }) };
    if (base === "/api/settings/devices") return { ok: true, status: 200, json: async () => ({ client: "pc", active: "pc", devices: { video: {} } }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    Int16Array, Float32Array, Uint8Array, ArrayBuffer, URLSearchParams, Intl,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    setTimeout: (fn, ms) => { const id = timers.length + 1; timers.push({ id, fn, ms, cleared: false }); return id; },
    clearTimeout: (id) => { const t = timers.find((x) => x.id === id); if (t) t.cleared = true; },
    setInterval: (fn, ms) => { const id = intervals.length + 1; intervals.push({ id, fn, ms, cleared: false }); return id; },
    clearInterval: (id) => { const t = intervals.find((x) => x.id === id); if (t) t.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: true,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    document,
    getSelection: () => ({ rangeCount: 0, removeAllRanges() {}, addRange() {} }),
    CSS: { escape: (s) => String(s) },
    navigator: {
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }) },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:", host: "127.0.0.1:8080", reload() {} },
    history: { replaceState() {}, pushState() {} },
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, {
      createObjectURL: () => "blob:mock-1",
      revokeObjectURL: () => {},
    }),
    Blob: class { constructor(parts, o) { this.parts = parts; this.type = o?.type || ""; } },
    File: class { constructor(parts, name, o) { this.parts = parts; this.name = name; this.type = o?.type || ""; } },
    FormData: class { constructor() { this.items = []; } append(k, v) { this.items.push([k, v]); } },
    Image: class { set src(_) {} },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => Date.now() },
    open: () => ({ closed: false, close() {}, focus() {} }),
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "ok",
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: defaultFetch,
  };

  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  const sseSrc = fs.readFileSync(SSE_JS_PATH, "utf8");
  const appSrc = fs.readFileSync(APP_JS_PATH, "utf8");
  vm.runInContext(sseSrc, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");

  return { hook, sandbox, document, docListeners, elements, getEl, makeEl: dom.makeEl, fetchCalls, timers };
}

function isQuickSwitcherOpen(getEl) {
  const qs = getEl("quick-switcher");
  return Boolean(qs && qs.isConnected && !qs.hidden);
}

function seedContactsAndConvs(hook) {
  hook.S.conv = {
    "user|101": { thread_type: "user", thread_id: "101", name: "Nguyễn Văn Ánh", last_text: "Hẹn mai họp", last_ts: 3000, count: 1 },
    "user|102": { thread_type: "user", thread_id: "102", name: "Trần Bình", last_text: "Ok", last_ts: 2000, count: 1 },
  };
  hook.S.friends = [
    { id: "101", name: "Nguyễn Văn Ánh", type: "user" },
    { id: "201", name: "Nguyễn Thị Lan", type: "user" },
  ];
  hook.S.groups = [
    { id: "301", name: "Nhóm Dự Án", type: "group" },
  ];
  if (typeof hook.refreshPeople === "function") hook.refreshPeople();
}

describe("Quick Switcher (#quick-switcher)", () => {
  it("Ctrl+K and Cmd+K open #quick-switcher (#qs-input, #qs-list) and focus #qs-input; Ctrl/Cmd+K or Esc closes and restores focus", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook, document, getEl } = env;

    assert.equal(getEl("qr").hidden, true, "#qr must be hidden after boot when logged in");
    assert.equal(typeof hook.openQuickSwitcher, "function");
    assert.equal(typeof hook.closeQuickSwitcher, "function");
    assert.equal(typeof hook.toggleQuickSwitcher, "function");

    const triggerBtn = getEl("btn-info");
    triggerBtn.focus();
    assert.equal(document.activeElement, triggerBtn);

    // Mở bằng Ctrl+K
    const evOpenCtrl = pressKey(env, triggerBtn, { key: "k", ctrlKey: true });
    assert.equal(evOpenCtrl.defaultPrevented, true, "Ctrl+K must call preventDefault");
    assert.equal(isQuickSwitcherOpen(getEl), true, "Ctrl+K must open #quick-switcher");
    assert.ok(getEl("qs-input"), "#qs-input must exist");
    assert.ok(getEl("qs-list"), "#qs-list must exist");
    assert.equal(document.activeElement, getEl("qs-input"), "#qs-input must be focused when opened");

    // Bấm lại Ctrl+K để đóng và trả focus về nút trước đó
    const evToggleCtrl = pressKey(env, getEl("qs-input"), { key: "k", ctrlKey: true });
    assert.equal(evToggleCtrl.defaultPrevented, true, "Ctrl+K toggle close must call preventDefault");
    assert.equal(isQuickSwitcherOpen(getEl), false, "Ctrl+K again must close #quick-switcher");
    assert.equal(document.activeElement, triggerBtn, "closing via Ctrl+K must restore focus");

    // Mở bằng Cmd+K từ ô soạn tin #msg-in
    const msgIn = getEl("msg-in");
    msgIn.focus();
    const evOpenCmd = pressKey(env, msgIn, { key: "k", metaKey: true });
    assert.equal(evOpenCmd.defaultPrevented, true, "Cmd+K must call preventDefault");
    assert.equal(isQuickSwitcherOpen(getEl), true, "Cmd+K must open #quick-switcher");
    assert.equal(document.activeElement, getEl("qs-input"));

    // Đóng bằng Esc và trả focus về #msg-in
    const evEsc = pressKey(env, getEl("qs-input"), { key: "Escape" });
    assert.equal(evEsc.defaultPrevented, true, "Escape must call preventDefault when closing Quick Switcher");
    assert.equal(isQuickSwitcherOpen(getEl), false, "Escape must close #quick-switcher");
    assert.equal(document.activeElement, msgIn, "closing via Escape must restore focus to #msg-in");

    // Kiểm tra thêm Cmd+K toggle đóng + các hook trực tiếp
    hook.openQuickSwitcher();
    assert.equal(isQuickSwitcherOpen(getEl), true);
    const evToggleCmd = pressKey(env, getEl("qs-input"), { key: "k", metaKey: true });
    assert.equal(evToggleCmd.defaultPrevented, true);
    assert.equal(isQuickSwitcherOpen(getEl), false);

    hook.toggleQuickSwitcher();
    assert.equal(isQuickSwitcherOpen(getEl), true);
    hook.closeQuickSwitcher();
    assert.equal(isQuickSwitcherOpen(getEl), false);
  });

  it("does not open Quick Switcher when #qr is visible (hidden === false) or #privacy-lock exists", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { document, getEl, makeEl } = env;
    const msgIn = getEl("msg-in");

    // Khi #qr đang hiện
    getEl("qr").hidden = false;
    document.activeElement = document.body;
    pressKey(env, document.body, { key: "k", ctrlKey: true });
    assert.equal(isQuickSwitcherOpen(getEl), false, "Ctrl+K must NOT open when #qr.hidden === false");
    pressKey(env, document.body, { key: "k", metaKey: true });
    assert.equal(isQuickSwitcherOpen(getEl), false, "Cmd+K must NOT open when #qr.hidden === false");

    // Khi #qr ẩn nhưng #privacy-lock đang tồn tại
    getEl("qr").hidden = true;
    const lockEl = makeEl("privacy-lock", "div");
    document.body.appendChild(lockEl);
    msgIn.focus();
    pressKey(env, msgIn, { key: "k", ctrlKey: true });
    assert.equal(isQuickSwitcherOpen(getEl), false, "Ctrl+K must NOT open when #privacy-lock exists");
    pressKey(env, msgIn, { key: "k", metaKey: true });
    assert.equal(isQuickSwitcherOpen(getEl), false, "Cmd+K must NOT open when #privacy-lock exists");
    assert.equal(document.activeElement, msgIn);

    // Gỡ #privacy-lock thì mở bình thường
    lockEl.remove();
    pressKey(env, msgIn, { key: "k", ctrlKey: true });
    assert.equal(isQuickSwitcherOpen(getEl), true);
  });

  it("reuses plain/matchesQuery for accent-insensitive search across both S.conv and S.friends/S.groups", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook, getEl } = env;

    seedContactsAndConvs(hook);
    assert.equal(typeof hook.quickSwitcherItems, "function");

    const nguyenItems = hook.quickSwitcherItems("nguyen");
    const nguyenIds = nguyenItems.map((it) => String(it.id || it.thread_id));
    assert.ok(nguyenIds.includes("101"), "must match 'Nguyễn Văn Ánh' in S.conv");
    assert.ok(nguyenIds.includes("201"), "must match 'Nguyễn Thị Lan' in S.friends");
    assert.equal(nguyenIds.filter((id) => id === "101").length, 1, "must deduplicate entries present in both S.conv and S.friends");
    assert.ok(!nguyenIds.includes("102"), "must not match unrelated 'Trần Bình'");

    const nhomItems = hook.quickSwitcherItems("nhom du an");
    const nhomIds = nhomItems.map((it) => String(it.id || it.thread_id));
    assert.ok(nhomIds.includes("301"), "must match 'Nhóm Dự Án' in S.groups");

    // Kiểm tra tương tác qua DOM #qs-input -> #qs-list
    pressKey(env, env.document.body, { key: "k", ctrlKey: true });
    const qsInput = getEl("qs-input");
    const qsList = getEl("qs-list");
    assert.ok(qsInput && qsList);

    qsInput.value = "nguyen";
    qsInput.dispatchEvent({ type: "input" });
    assert.ok(qsList.textContent.includes("Nguyễn Văn Ánh"));
    assert.ok(qsList.textContent.includes("Nguyễn Thị Lan"));
    assert.ok(!qsList.textContent.includes("Trần Bình"));

    qsInput.value = "nhom du an";
    qsInput.dispatchEvent({ type: "input" });
    assert.ok(qsList.textContent.includes("Nhóm Dự Án"));
    assert.ok(!qsList.textContent.includes("Nguyễn Thị Lan"));
  });

  it("navigates with ArrowDown/ArrowUp (wrapping at start/end) and Enter opens the selected thread and closes #quick-switcher", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook, getEl } = env;

    seedContactsAndConvs(hook);
    const items = hook.quickSwitcherItems("");
    assert.ok(items.length >= 3, "expected at least 3 items from S.conv + S.friends + S.groups");
    const lastIdx = items.length - 1;

    pressKey(env, env.document.body, { key: "k", ctrlKey: true });
    const qsInput = getEl("qs-input");
    assert.equal(isQuickSwitcherOpen(getEl), true);

    const activeRowLabel = () => {
      const active = findNode(
        getEl("qs-list"),
        (n) => n.getAttribute && (n.getAttribute("aria-selected") === "true" || String(n.className).includes("active") || String(n.className).includes("on") || String(n.className).includes("sel")),
      );
      return active ? active.textContent : "";
    };
    const nameOf = (it) => String(it.name || (it.row && it.row.name) || "");

    // Ban đầu chọn phần tử 0; bấm ArrowUp phải vòng xuống phần tử cuối
    const evUpWrap = pressKey(env, qsInput, { key: "ArrowUp" });
    assert.equal(evUpWrap.defaultPrevented, true);
    const upLabel = activeRowLabel();
    assert.ok(upLabel, "active item in #qs-list must be marked active/selected");
    assert.ok(upLabel.includes(nameOf(items[lastIdx])), "ArrowUp at start must wrap to last item");

    // Đang ở phần tử cuối; bấm ArrowDown phải vòng lên phần tử đầu (0)
    const evDownWrap = pressKey(env, qsInput, { key: "ArrowDown" });
    assert.equal(evDownWrap.defaultPrevented, true);
    const downLabel = activeRowLabel();
    assert.ok(downLabel, "active item in #qs-list must be marked active/selected");
    assert.ok(downLabel.includes(nameOf(items[0])), "ArrowDown at end must wrap to first item");

    // IME guard: isComposing: true không kích hoạt Enter mở hội thoại
    const evIme = pressKey(env, qsInput, { key: "Enter", isComposing: true });
    assert.notEqual(evIme.defaultPrevented, true, "Enter during IME composition must not confirm Quick Switcher");
    assert.equal(isQuickSwitcherOpen(getEl), true);

    // Bấm ArrowDown lần nữa để chọn phần tử thứ 2 (index 1) rồi bấm Enter
    pressKey(env, qsInput, { key: "ArrowDown" });
    const expected = items[1];
    const expectedId = String(expected.id || expected.thread_id || (expected.row && expected.row.id));
    const expectedType = String(expected.type || expected.thread_type || (expected.row && expected.row.type));

    const evEnter = pressKey(env, qsInput, { key: "Enter" });
    assert.equal(evEnter.defaultPrevented, true);
    assert.equal(isQuickSwitcherOpen(getEl), false, "Enter must close #quick-switcher");
    assert.ok(hook.S.cur, "Enter must open a thread in S.cur");
    assert.equal(String(hook.S.cur.id), expectedId, "opened thread id must match selected item");
    assert.equal(String(hook.S.cur.type), expectedType, "opened thread type must match selected item");
    assert.ok(getEl("chat-name").textContent.includes(nameOf(expected)), "openThread must update #chat-name");
  });

  it("opening and closing Quick Switcher 30 times does not leak document keydown listeners", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { getEl, docListeners } = env;

    const beforeCount = (docListeners.get("keydown") || []).length;
    for (let i = 0; i < 30; i++) {
      pressKey(env, env.document.body, { key: "k", ctrlKey: true });
      assert.equal(isQuickSwitcherOpen(getEl), true);
      if (i % 2 === 0) pressKey(env, getEl("qs-input"), { key: "Escape" });
      else pressKey(env, getEl("qs-input"), { key: "k", metaKey: true });
      assert.equal(isQuickSwitcherOpen(getEl), false);
    }
    const afterCount = (docListeners.get("keydown") || []).length;
    assert.equal(afterCount, beforeCount, "document keydown listener count must remain stable across 30 open/close cycles");
  });
});

describe("Typing isolation & context shortcuts", () => {
  it("never hijacks '/', '?' or Arrow/Enter in #msg-in or <input> when Quick Switcher is closed; allows Ctrl/Cmd+K, Ctrl/Cmd+F (with S.cur), and Esc", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook, document, getEl } = env;

    hook.S.tab = "chats";
    hook.openThread({ id: "u1", type: "user", name: "Bạn A" });
    const msgIn = getEl("msg-in");
    const q = getEl("q");

    // 1. Đang gõ trong #msg-in (isContentEditable: true)
    assert.equal(msgIn.isContentEditable, true);
    msgIn.focus();

    const evSlash = pressKey(env, msgIn, { key: "/" });
    assert.notEqual(document.activeElement, q, "'/' in #msg-in must NOT focus #q");
    assert.notEqual(evSlash.defaultPrevented, true);

    const evQuestion = pressKey(env, msgIn, { key: "?" });
    assert.equal(hook.S.tab, "chats", "'?' in #msg-in must NOT open settings");
    assert.notEqual(evQuestion.defaultPrevented, true);

    const evDown = pressKey(env, msgIn, { key: "ArrowDown" });
    const evUp = pressKey(env, msgIn, { key: "ArrowUp" });
    assert.notEqual(evDown.defaultPrevented, true, "ArrowDown in #msg-in when Quick Switcher closed must not be blocked");
    assert.notEqual(evUp.defaultPrevented, true, "ArrowUp in #msg-in when Quick Switcher closed must not be blocked");
    assert.equal(isQuickSwitcherOpen(getEl), false);

    // Ctrl/Cmd+F trong #msg-in khi có S.cur mở #chat-search; Esc đóng lại
    const evCtrlF = pressKey(env, msgIn, { key: "f", ctrlKey: true });
    assert.equal(evCtrlF.defaultPrevented, true, "Ctrl+F in #msg-in with S.cur must open chat search");
    assert.equal(hook.S.chatSearch.open, true);
    assert.equal(getEl("chat-search").hidden, false);
    assert.equal(document.activeElement, getEl("chat-search-in"));

    pressKey(env, getEl("chat-search-in"), { key: "Escape" });
    assert.equal(hook.S.chatSearch.open, false, "Escape must close chat search");

    // Ctrl/Cmd+K trong #msg-in mở Quick Switcher; Esc đóng và trả focus
    msgIn.focus();
    const evCtrlK = pressKey(env, msgIn, { key: "k", ctrlKey: true });
    assert.equal(evCtrlK.defaultPrevented, true);
    assert.equal(isQuickSwitcherOpen(getEl), true);
    pressKey(env, getEl("qs-input"), { key: "Escape" });
    assert.equal(isQuickSwitcherOpen(getEl), false);
    assert.equal(document.activeElement, msgIn);

    // 2. Đang gõ trong thẻ <input> thường
    const extraInput = document.createElement("input");
    extraInput.type = "text";
    document.body.appendChild(extraInput);
    extraInput.focus();

    const evInpSlash = pressKey(env, extraInput, { key: "/" });
    assert.equal(document.activeElement, extraInput, "'/' in <input> must NOT hijack focus");
    assert.notEqual(evInpSlash.defaultPrevented, true);

    const evInpQ = pressKey(env, extraInput, { key: "?" });
    assert.equal(hook.S.tab, "chats", "'?' in <input> must NOT open settings");
    assert.notEqual(evInpQ.defaultPrevented, true);

    const evInpDown = pressKey(env, extraInput, { key: "ArrowDown" });
    const evInpUp = pressKey(env, extraInput, { key: "ArrowUp" });
    const evInpEnter = pressKey(env, extraInput, { key: "Enter" });
    assert.notEqual(evInpDown.defaultPrevented, true);
    assert.notEqual(evInpUp.defaultPrevented, true);
    assert.notEqual(evInpEnter.defaultPrevented, true, "Enter in <input> when Quick Switcher closed must not be blocked");

    // Cmd+K trong <input> vẫn mở Quick Switcher
    const evInpCmdK = pressKey(env, extraInput, { key: "k", metaKey: true });
    assert.equal(evInpCmdK.defaultPrevented, true);
    assert.equal(isQuickSwitcherOpen(getEl), true);
    pressKey(env, getEl("qs-input"), { key: "Escape" });
    assert.equal(isQuickSwitcherOpen(getEl), false);
    assert.equal(document.activeElement, extraInput);

    // 3. Khi không gõ (activeElement là body): '/' focus #q, '?' mở bảng Phím tắt
    document.activeElement = document.body;
    const evBodySlash = pressKey(env, document.body, { key: "/" });
    assert.equal(evBodySlash.defaultPrevented, true);
    assert.equal(document.activeElement, q);

    document.activeElement = document.body;
    const evBodyQuestion = pressKey(env, document.body, { key: "?" });
    assert.equal(evBodyQuestion.defaultPrevented, true, "'?' outside inputs must open Shortcuts");
    assert.equal(hook.S.tab, "settings");
    assert.equal(hook.S.setSec, "shortcuts");

    // Tab không phải LIST_TABS (ví dụ settings): '/' không focus #q; Ctrl+F khi S.cur === null không mở chat-search
    hook.S.cur = null;
    const evNoCurCtrlF = pressKey(env, document.body, { key: "f", ctrlKey: true });
    assert.notEqual(evNoCurCtrlF.defaultPrevented, true, "Ctrl+F without S.cur must not open chat search");
    assert.equal(hook.S.chatSearch.open, false);
    const evSettingsSlash = pressKey(env, document.body, { key: "/" });
    assert.notEqual(evSettingsSlash.defaultPrevented, true, "'/' outside LIST_TABS must not hijack focus");
  });
});

describe("Single source of truth: hook.SHORTCUTS & Settings", () => {
  it("SET_GROUPS, renderSettings(), cogMenu() include 'Phím tắt' and setShortcuts() renders all existing shortcuts", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook, document, getEl } = env;

    assert.ok(Array.isArray(hook.SET_GROUPS), "hook.SET_GROUPS must be exposed");
    const flatGroups = hook.SET_GROUPS.flatMap(([, items]) => items);
    const scGroupItem = flatGroups.find(([id, label]) => id === "shortcuts" || String(label).includes("Phím tắt"));
    assert.ok(scGroupItem, "SET_GROUPS must include 'Phím tắt'");

    // renderSettings() danh sách mục bên trái có «Phím tắt»
    await hook.renderSettings();
    const setPage = getEl("set-page");
    const scNavBtn = findNode(setPage, (n) => n.tagName === "BUTTON" && n.textContent.includes("Phím tắt"));
    assert.ok(scNavBtn, "renderSettings() menu must include 'Phím tắt'");

    // cogMenu() có «Phím tắt»
    hook.cogMenu();
    const pop = findNode(document.body, (n) => String(n.className).includes("pop"));
    assert.ok(pop, "cogMenu() must open popup");
    assert.ok(findNode(pop, (n) => n.textContent.includes("Phím tắt")), "cogMenu() must include 'Phím tắt'");
    pressKey(env, document.body, { key: "Escape" });

    // Bảng dữ liệu dùng chung hook.SHORTCUTS & trang setShortcuts()
    assert.ok(Array.isArray(hook.SHORTCUTS), "hook.SHORTCUTS must be an array");
    assert.equal(typeof hook.setShortcuts, "function");

    await hook.renderSettings("set-shortcuts");
    assert.equal(hook.S.setSec, "shortcuts");
    const scView = await hook.setShortcuts();
    const pageText = setPage.textContent;
    const viewText = scView ? scView.textContent : "";
    assert.ok(pageText.length > 0 && viewText.length > 0);

    // Mọi mục trong hook.SHORTCUTS đều được dựng trong setShortcuts()
    for (const item of hook.SHORTCUTS) {
      const label = item.label || item.desc || item.title || "";
      if (label) {
        assert.ok(viewText.includes(label), `setShortcuts() must render shortcut label: ${label}`);
      }
    }

    // Kiểm tra đủ mọi phím tắt hiện có được yêu cầu:
    // /, Ctrl/Cmd+F, Ctrl/Cmd+K, ?, Esc, Ctrl/Cmd+B/I/U, Enter, Shift+Enter, #chat-search-in, lightbox
    const kbdTexts = findNodes(scView, (n) => n.tagName === "KBD").map((n) => n.textContent.trim());
    const kbdLower = kbdTexts.map((t) => t.toLowerCase());
    for (const tk of ["/", "f", "k", "?", "esc", "b", "i", "u", "enter", "shift", "0", "+", "-", "←", "→"]) {
      assert.ok(kbdLower.some((t) => t === tk || t.includes(tk)), `setShortcuts() must render <kbd> for '${tk}'`);
    }
    assert.ok(kbdLower.some((t) => t.includes("ctrl")), "setShortcuts() must render <kbd> for 'Ctrl/Cmd'");
    assert.ok(/tìm tin|trong hội thoại|chat-search/i.test(viewText), "setShortcuts() must document #chat-search-in shortcuts");
    assert.ok(/ảnh|lightbox/i.test(viewText), "setShortcuts() must document lightbox shortcuts");
  });

  it("adding a mock shortcut to hook.SHORTCUTS automatically appears in setShortcuts() DOM and runs via dispatchShortcut / document keydown", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook, document, getEl } = env;

    assert.ok(Array.isArray(hook.SHORTCUTS), "hook.SHORTCUTS must be exposed");
    assert.equal(typeof hook.dispatchShortcut, "function", "hook.dispatchShortcut must be exposed");
    assert.equal(typeof hook.setShortcuts, "function", "hook.setShortcuts must be exposed");

    let triggered = 0;
    const runMock = (e) => {
      triggered += 1;
      if (e && typeof e.preventDefault === "function") e.preventDefault();
    };
    const mockEntry = {
      id: "__test_custom_ctrl_j__",
      scope: "global",
      group: "Điều hướng",
      keys: ["Ctrl/Cmd", "J"],
      label: "Mục giả thử nghiệm Ctrl+J",
      desc: "Mục giả thử nghiệm Ctrl+J",
      key: "j",
      ctrlOrMeta: true,
      run: runMock,
      action: runMock,
    };

    hook.SHORTCUTS.push(mockEntry);
    try {
      const scEl = await hook.setShortcuts();
      assert.ok(scEl.textContent.includes("Mục giả thử nghiệm Ctrl+J"), "setShortcuts() must automatically render newly added hook.SHORTCUTS item");
      assert.ok(scEl.textContent.includes("J"), "setShortcuts() must render keys of newly added item");

      await hook.renderSettings("set-shortcuts");
      assert.ok(getEl("set-page").textContent.includes("Mục giả thử nghiệm Ctrl+J"));

      document.activeElement = document.body;
      let preventedDirect = false;
      hook.dispatchShortcut({
        type: "keydown",
        key: "j",
        ctrlKey: true,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        target: document.body,
        preventDefault() { preventedDirect = true; },
      });
      assert.equal(triggered, 1, "hook.dispatchShortcut must execute newly added SHORTCUTS entry");
      assert.equal(preventedDirect, true);

      const evDoc = pressKey(env, document.body, { key: "j", metaKey: true });
      assert.equal(triggered, 2, "document keydown must dispatch through shared hook.SHORTCUTS table");
      assert.equal(evDoc.defaultPrevented, true);
    } finally {
      const idx = hook.SHORTCUTS.indexOf(mockEntry);
      if (idx >= 0) hook.SHORTCUTS.splice(idx, 1);
    }

    // Xác nhận sau khi xóa mục giả không còn trong DOM và không còn chạy
    const afterEl = await hook.setShortcuts();
    assert.ok(!afterEl.textContent.includes("Mục giả thử nghiệm Ctrl+J"));
    pressKey(env, document.body, { key: "j", ctrlKey: true });
    assert.equal(triggered, 2);
  });
});
