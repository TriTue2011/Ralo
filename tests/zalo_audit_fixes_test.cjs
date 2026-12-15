const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  const makeEl = (id, tag = "div", depth = 0) => {
    let text = "";
    let html = "";
    let selectionRange = [0, 0];
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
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
      isContentEditable: id === "msg-in",
      className: "",
      src: "",
      href: "",
      type: "",
      placeholder: "",
      get childNodes() { return this.children; },
      get isConnected() {
        let cur = this;
        while (cur) {
          if (cur === body || cur === document.documentElement) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => x && this._set.add(x)); el.className = [...this._set].join(" "); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); el.className = [...this._set].join(" "); },
        toggle(x, f) {
          if (f === undefined) {
            if (this._set.has(x)) this._set.delete(x);
            else this._set.add(x);
          } else if (f) this._set.add(x);
          else this._set.delete(x);
          el.className = [...this._set].join(" ");
        },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const event = Object.assign({ target: el, currentTarget: el, preventDefault() { event.defaultPrevented = true; }, stopPropagation() {} }, ev);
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
        const nodes = cs.flat().filter((x) => x != null && x !== false).map((x) => (typeof x === "object" ? x : document.createTextNode(x)));
        nodes.forEach((n) => { n.parentNode = this.parentNode; n.parentElement = this.parentNode; });
        this.parentNode.children.splice(idx + 1, 0, ...nodes);
      },
      prepend(...cs) {
        const nodes = cs.flat().filter((x) => x != null && x !== false).map((x) => (typeof x === "object" ? x : document.createTextNode(x)));
        nodes.forEach((n) => { n.parentNode = this; n.parentElement = this; });
        this.children.unshift(...nodes);
        this.firstChild = this.children[0] || null;
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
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
        if (k === "id") this.id = String(v);
        else if (k === "selected") this.selected = v !== false && v !== null;
        else if (k === "open") this.open = v !== false && v !== null;
        else if (k === "class") this.className = String(v);
        this[k] = v;
      },
      getAttribute(k) { return this[k] ?? null; },
      hasAttribute(k) { return this[k] !== undefined; },
      removeAttribute(k) { delete this[k]; },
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

  const makeText = (v) => {
    const t = {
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
    };
    return t;
  };

  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return String(node.className || "").split(/\s+/).includes(sel.slice(1));
    if (sel === 'input[type="search"]' || sel === "input[type=search]") return node.tagName === "INPUT" && node.type === "search";
    const m = /^(\w+)\[([^\]]+)\]$/.exec(sel);
    if (m) return node.tagName.toLowerCase() === m[1].toLowerCase() && node[m[2].split("=")[0]] !== undefined;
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
  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const ensureEl = (id, tag = "div") => {
    const existing = findOne(body, "#" + String(id));
    if (existing) return existing;
    const el = makeEl(id, tag);
    if (id === "msg-in") el.isContentEditable = true;
    elements.set(id, el);
    return el;
  };
  const getEl = (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null;
  // Mount standard shell nodes into body so isConnected works when needed
  for (const id of ["app", "mainpane", "pane-chat", "msgs", "msg-in", "q", "list", "list-foot", "chips", "info", "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog", "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload", "chat-back", "me-btn", "qr", "qr-choose", "qr-scan", "qr-status", "qr-slot", "qr-again", "qr-back", "qr-switch", "stickers", "emoji", "callcard", "vidwin", "dot-chats", "dot-watch", "dot-calls", "toast", "chat-notice", "chat-av", "chat-name", "chat-sub", "selbar", "file-in", "img-in", "contacts-page", "contacts-title", "set-page", "pane-settings", "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub"]) {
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
    body.append(el);
  }
  getEl("q").tagName = "INPUT";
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
    createTreeWalker(root, what) {
      const list = [];
      const walk = (n) => {
        for (const c of n.children || []) {
          if (what === 4 && c.nodeType === 3) list.push(c);
          if (c.children) walk(c);
        }
      };
      walk(root);
      let idx = 0;
      return { nextNode: () => (idx < list.length ? list[idx++] : null) };
    },
    createRange() {
      const r = {
        startContainer: null,
        startOffset: 0,
        endContainer: null,
        endOffset: 0,
        collapsed: true,
        commonAncestorContainer: null,
        setStart(n, o) {
          if (n.nodeType === 3 && (o < 0 || o > n.nodeValue.length)) throw new Error("IndexSizeError");
          r.startContainer = n; r.startOffset = o; r.commonAncestorContainer = n;
        },
        setEnd(n, o) {
          if (n.nodeType === 3 && (o < 0 || o > n.nodeValue.length)) throw new Error("IndexSizeError");
          r.endContainer = n; r.endOffset = o;
          r.collapsed = r.startContainer === r.endContainer && r.startOffset === r.endOffset;
        },
        setStartBefore(n) { r.setStart(n.parentNode, n.parentNode.children.indexOf(n)); },
        selectNodeContents(n) { r.setStart(n, 0); r.setEnd(n, n.children.length); },
        collapse(toStart) { if (toStart) r.setEnd(r.startContainer, r.startOffset); else r.setStart(r.endContainer, r.endOffset); },
        cloneRange() { return { ...r }; },
        extractContents() {
          const frag = makeEl("", "#fragment");
          if (r.startContainer === r.endContainer && r.startContainer && r.startContainer.children) {
            // Simple child-index extraction for format splitting
            const parent = r.startContainer;
            let endIdx = r.endOffset;
            if (r.endContainer !== parent && r.endContainer.parentNode === parent) {
              endIdx = parent.children.indexOf(r.endContainer);
            }
            const taken = parent.children.splice(r.startOffset, Math.max(0, endIdx - r.startOffset));
            for (const t of taken) frag.appendChild(t);
          } else if (r.startContainer && r.endContainer && r.endContainer.parentNode === r.startContainer) {
            const parent = r.startContainer;
            const endIdx = parent.children.indexOf(r.endContainer);
            if (endIdx > r.startOffset) {
              const taken = parent.children.splice(r.startOffset, endIdx - r.startOffset);
              for (const t of taken) frag.appendChild(t);
            }
          }
          return frag;
        },
      };
      return r;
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
      const event = Object.assign({ target: document.activeElement || body, preventDefault() { event.defaultPrevented = true; }, stopPropagation() {} }, ev);
      for (const x of [...(docListeners.get(event.type) || [])]) x.fn.call(document, event);
      return event;
    },
    execCommand() {},
    body,
    documentElement,
    title: "",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document, docListeners, findAll, findOne };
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
function flushMicrotasks(n = 60) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function loadApp(opts = {}) {
  const { elements, getEl, document, docListeners } = createMockDom();
  const storage = new Map(Object.entries(opts.initialStorage || {}));
  const fetchCalls = [];
  const createdUrls = [];
  const revokedUrls = [];
  const timers = [];
  const intervals = [];
  const eventSources = [];
  const esWaiters = [];
  const confirmCalls = [];
  const promptCalls = [];
  const windowOpens = [];
  const lowLatCalls = [];
  let urlSeq = 0;

  class FakeAudioContext {
    constructor() { this.sampleRate = 16000; this.state = "running"; this.destination = {}; }
    async resume() {}
    async close() {}
    createOscillator() { return { connect() {}, start() {}, stop() {}, frequency: { value: 0 } }; }
    createGain() { return { connect() {}, gain: { value: 0 } }; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
  }
  FakeAudioContext.prototype.setSinkId = async () => {};

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.closed = false;
      eventSources.push(this);
      while (esWaiters.length && eventSources.length >= esWaiters[0].count) {
        const w = esWaiters.shift();
        w.resolve(eventSources[w.count - 1]);
      }
    }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    open() { this.onopen?.(); }
    close() { this.closed = true; }
  }

  function waitForEventSource(count = 1, timeoutMs = 2000) {
    if (eventSources.length >= count) return Promise.resolve(eventSources[count - 1]);
    return new Promise((resolve, reject) => {
      const waiter = {
        count,
        resolve(es) {
          clearTimeout(timer);
          resolve(es);
        },
      };
      const timer = setTimeout(() => {
        const idx = esWaiters.indexOf(waiter);
        if (idx >= 0) esWaiters.splice(idx, 1);
        reject(new Error(`Timed out waiting for EventSource #${count} (got ${eventSources.length})`));
      }, timeoutMs);
      timer.unref?.();
      esWaiters.push(waiter);
      esWaiters.sort((a, b) => a.count - b.count);
    });
  }

  let selection = {
    rangeCount: 0,
    _ranges: [],
    getRangeAt(i) { return this._ranges[i]; },
    removeAllRanges() { this._ranges = []; this.rangeCount = 0; },
    addRange(r) { this._ranges = [r]; this.rangeCount = 1; },
  };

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
    if (base === "/api/svc/get_hidden_conversations") return { ok: true, status: 200, json: async () => ({ ok: true, data: { threads: [] } }) };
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
    getSelection: () => selection,
    CSS: { escape: (s) => String(s) },
    navigator: {
      mediaDevices: opts.mediaDevices || {
        enumerateDevices: async () => opts.devices || [],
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
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:", host: "127.0.0.1:8080", reload() {} },
    history: { replaceState() {}, pushState() {} },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, {
      createObjectURL: () => { const u = "blob:mock-" + (++urlSeq); createdUrls.push(u); return u; },
      revokeObjectURL: (u) => { revokedUrls.push(u); },
    }),
    Blob: class { constructor(parts, o) { this.parts = parts; this.type = o?.type || ""; } },
    File: class { constructor(parts, name, o) { this.parts = parts; this.name = name; this.type = o?.type || ""; } },
    FormData: class { constructor() { this.items = []; } append(k, v) { this.items.push([k, v]); } },
    Image: class { set src(_) {} },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => Date.now() },
    open: (...args) => { windowOpens.push(args); return { closed: false, close() {}, focus() {} }; },
    close: () => {},
    confirm: (msg) => { confirmCalls.push(msg); return opts.confirmResult ?? true; },
    alert: () => {},
    prompt: (msg, def) => { promptCalls.push([msg, def]); return opts.promptResult ?? "ok"; },
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: defaultFetch,
  };

  if (opts.hasNotification !== false) {
    sandbox.Notification = { permission: "denied" };
  }
  if (opts.useLook !== false) {
    sandbox.Look = {
      OPTS: { theme: [["auto", "Auto"], ["light", "Sáng"], ["dark", "Tối"]], font: [["sys", "Mặc định"]], fscope: [["chat", "Khung chat"]], lh: [["normal", "Vừa"]], bubble: [["std", "Chuẩn"]], bg: [["def", "Mặc định"]], accent: [["blue", "Xanh"]] },
      FONTS: { sys: "sans-serif" },
      SIZE_MIN: 12,
      SIZE_MAX: 22,
      get: () => ({ theme: "auto", font: "sys", fscope: "chat", size: 15, lh: "normal", bubble: "std", bg: "def", accent: "blue" }),
      set() {},
      reset() {},
      fontAvailable: () => true,
      attach() {},
    };
  }
  if (opts.useLowLat !== false) {
    sandbox.LowLat = {
      supported: () => true,
      output: (url, llOpts) => {
        const inst = { url, llOpts, resumed: false, resume() { this.resumed = true; }, stop() {} };
        lowLatCalls.push(inst);
        return inst;
      },
    };
  }
  if (opts.MediaRecorder) sandbox.MediaRecorder = opts.MediaRecorder;

  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
  const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
  vm.runInContext(sseSrc, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");

  return {
    hook, sandbox, document, docListeners, elements, getEl, storage, fetchCalls,
    createdUrls, revokedUrls, timers, intervals, eventSources, waitForEventSource, confirmCalls, promptCalls,
    windowOpens, lowLatCalls, selection,
  };
}

describe("zalo audit fixes", () => {
  it("(a) keydown '/' does not hijack focus in contenteditable #msg-in or crash when activeElement is null", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { document, getEl } = env;
    const msgIn = getEl("msg-in");
    const q = getEl("q");

    msgIn.focus();
    const ev1 = document.dispatchEvent({ type: "keydown", key: "/", ctrlKey: false, metaKey: false, altKey: false });
    assert.notEqual(document.activeElement, q, "typing '/' inside contenteditable #msg-in must NOT focus #q");
    assert.notEqual(ev1.defaultPrevented, true);

    document.activeElement = document.body;
    const ev2 = document.dispatchEvent({ type: "keydown", key: "/", ctrlKey: true, metaKey: false, altKey: false });
    assert.notEqual(document.activeElement, q, "Ctrl+/ must NOT trigger search shortcut");
    assert.notEqual(ev2.defaultPrevented, true);

    document.activeElement = null;
    const ev3 = document.dispatchEvent({ type: "keydown", key: "/", ctrlKey: false, metaKey: false, altKey: false });
    assert.equal(document.activeElement, q, "plain '/' with null activeElement must safely focus #q");
    assert.equal(ev3.defaultPrevented, true);
  });

  it("(b) macOS uiConfirm/uiPrompt render in-DOM modal instead of window.confirm/prompt, while Web preserves sync-mock compat", async () => {
    const mac = loadApp({ appStatus: { logged_in: true, desktop: "macos" } });
    await flushMicrotasks();
    assert.equal(typeof mac.hook.uiConfirm, "function");
    assert.equal(typeof mac.hook.uiPrompt, "function");

    // uiConfirm: OK via Enter, Cancel via Escape, listener cleaned up
    const p1 = mac.hook.uiConfirm("<img src=x> Xoá tin?");
    const dlg1 = findNode(mac.document.body, (n) => n.id === "ui-modal-dlg");
    assert.ok(dlg1, "macOS uiConfirm must render #ui-modal-dlg");
    assert.equal(dlg1.getAttribute("role"), "dialog");
    assert.equal(dlg1.getAttribute("aria-modal"), "true");
    assert.equal(findNode(dlg1, (n) => n.tagName === "IMG"), null, "message must be textContent, not HTML");
    const keyCountDuring = (mac.docListeners.get("keydown") || []).length;
    mac.document.dispatchEvent({ type: "keydown", key: "Enter" });
    assert.equal(await p1, true);
    assert.equal(findNode(mac.document.body, (n) => n.id === "ui-modal-dlg"), null);
    assert.equal((mac.docListeners.get("keydown") || []).length, keyCountDuring - 1, "keydown listener cleaned up");

    const p2 = mac.hook.uiConfirm("Hủy?");
    mac.document.dispatchEvent({ type: "keydown", key: "Escape" });
    assert.equal(await p2, false);
    assert.equal(mac.confirmCalls.length, 0, "macOS must never call window.confirm");

    // uiPrompt: defVal, Enter returns value, Escape returns null
    const p3 = mac.hook.uiPrompt("Tên nhóm:", "Nhóm A");
    const dlg3 = findNode(mac.document.body, (n) => n.id === "ui-modal-dlg");
    const inp = findNode(dlg3, (n) => n.tagName === "INPUT");
    assert.equal(inp.value, "Nhóm A");
    inp.value = "Nhóm B";
    mac.document.dispatchEvent({ type: "keydown", key: "Enter" });
    assert.equal(await p3, "Nhóm B");

    const p4 = mac.hook.uiPrompt("Tên:", "X");
    mac.document.dispatchEvent({ type: "keydown", key: "Escape" });
    assert.equal(await p4, null);
    assert.equal(mac.promptCalls.length, 0, "macOS must never call window.prompt");

    // undoMsg on macOS uses modal, not window.confirm
    mac.hook.S.cur = { id: "u1", type: "user" };
    const undoP = mac.hook.undoMsg({ _id: "m1", raw: { msgId: "1", cliMsgId: "2" } });
    const dlgUndo = findNode(mac.document.body, (n) => n.id === "ui-modal-dlg");
    assert.ok(dlgUndo, "undoMsg on macOS must open #ui-modal-dlg");
    mac.document.dispatchEvent({ type: "keydown", key: "Escape" });
    await undoP;
    assert.equal(mac.confirmCalls.length, 0);

    // Web mode preserves window.confirm / window.prompt sync-mock compatibility
    const web = loadApp({ appStatus: { logged_in: true }, confirmResult: false, promptResult: "WebVal" });
    await flushMicrotasks();
    assert.equal(await web.hook.uiConfirm("Web?"), false);
    assert.equal(web.confirmCalls.length, 1);
    assert.equal(await web.hook.uiPrompt("Web?", "d"), "WebVal");
    assert.equal(web.promptCalls.length, 1);
  });

  it("(c) Logout controls are hidden on macOS desktop even without status.native_app", async () => {
    const mac = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      status: { login: true, uid: "1001", native_app: false },
      fetchHandler: async (_u, base) => {
        if (base === "/api/security") return { ok: true, status: 200, json: async () => ({ app_user: "admin", sessions: 1 }) };
        return undefined;
      },
    });
    await flushMicrotasks();
    mac.hook.cogMenu();
    const pop = findNode(mac.document.body, (n) => String(n.className).includes("pop"));
    assert.equal(findNode(pop, (n) => n.textContent.includes("Đăng xuất")), null, "cogMenu must hide Đăng xuất on macOS");

    const secEl = await mac.hook.setSecurity();
    assert.equal(findNode(secEl, (n) => n.textContent.includes("Đăng xuất mọi thiết bị")), null, "setSecurity must hide Đăng xuất mọi thiết bị on macOS");
  });

  it("(d) safeUrl sanitizes URLs, withAcct ignores external/protocol-relative URLs, renderPinBar/bubbleBody reject javascript:", async () => {
    const env = loadApp({ appStatus: { logged_in: true } });
    await flushMicrotasks();
    const { hook } = env;
    hook.S.uid = "2299";
    hook.S.cur = { id: "g1", type: "group" };

    assert.equal(typeof hook.safeUrl, "function");
    assert.equal(hook.safeUrl(" /api/x "), "/api/x");
    assert.equal(hook.safeUrl("https://a.com/x"), "https://a.com/x");
    assert.equal(hook.safeUrl("http://a.com/x"), "http://a.com/x");
    assert.equal(hook.safeUrl("blob:http://localhost/1"), "blob:http://localhost/1");
    assert.equal(hook.safeUrl("//evil.com/x"), "");
    assert.equal(hook.safeUrl("javascript:alert(1)"), "");
    assert.equal(hook.safeUrl("data:text/html,<script>"), "");

    assert.equal(hook.withAcct("/api/x"), "/api/x?account=2299");
    assert.equal(hook.withAcct("https://cdn.example/a.jpg"), "https://cdn.example/a.jpg");
    assert.equal(hook.withAcct("//evil.com/a.jpg"), "//evil.com/a.jpg");

    // renderPinBar external p.thumb
    hook.S.pinExpanded = true;
    hook.S.groupPins = [
      { id: "1", emoji: "📌", parsed: { msg_type: 38, href: "https://ex.com", title: "L1", thumb: "https://cdn.ex/t.jpg", global_msg_id: "1" } },
      { id: "2", emoji: "📌", parsed: { msg_type: 38, href: "https://ex.com", title: "L2", thumb: "javascript:alert(1)", global_msg_id: "2" } },
    ];
    hook.renderPinBar();
    const imgs = findNodes(env.document.body, (n) => String(n.className).includes("pin-item-thumb"));
    assert.equal(imgs.length, 1, "unsafe javascript: thumb must be omitted");
    assert.equal(imgs[0].getAttribute("src"), "https://cdn.ex/t.jpg");
    assert.equal(imgs[0].getAttribute("referrerpolicy"), "no-referrer");

    // bubbleBody blocks javascript: file_url / thumb_url
    const badPhoto = hook.bubbleBody({ _id: "m1", kind: "photo", file_url: "javascript:alert(1)", thumb_url: "javascript:alert(2)", file_name: "evil.jpg" });
    assert.equal(findNode(badPhoto, (n) => n.tagName === "A"), null);
    assert.equal(findNode(badPhoto, (n) => n.tagName === "IMG"), null);

    const badFile = hook.bubbleBody({ _id: "m2", kind: "file", file_url: "javascript:alert(1)", file_name: "a.pdf" });
    assert.equal(findNode(badFile, (n) => n.tagName === "A"), null);
  });

  it("(e) macOS disables detached call window, opens in-DOM lightbox on photo click, and handles saveToDevice properly", async () => {
    const mac = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      fetchHandler: async (u) => {
        if (u.startsWith("/api/file/view")) return { ok: true, status: 200, blob: async () => new mac.sandbox.Blob(["data"], { type: "image/jpeg" }) };
        if (u.startsWith("/api/file/redownload")) return { ok: true, status: 200, json: async () => ({ ok: true, file_name: "f.pdf", status: "downloaded" }) };
        return undefined;
      },
    });
    await flushMicrotasks();
    mac.hook.S.uid = "u1";
    mac.hook.S.cur = { id: "c1", type: "user", name: "An" };

    assert.equal(mac.hook.callWinPref(), false, "macOS callWinPref must be false");
    mac.hook.S.calls.active = { call_id: 1, thread_id: "c1", status: "answered", answered_at: 100, started_at: 99, type: "video" };
    mac.hook.renderCallCard();
    assert.equal(findNode(mac.getEl("callcard"), (n) => n.textContent.includes("Tách cửa sổ")), null);

    // Bấm ảnh mở bộ xem ảnh trong app (bộ xem dùng chung web + macOS, gộp 28/11 với nhánh chức năng thiếu: #lightbox)
    mac.hook.S.msgs = [{ _id: "m1", kind: "photo", file_url: "https://img.ex/a.jpg", file_name: "a.jpg" }];
    const bub = mac.hook.bubbleBody(mac.hook.S.msgs[0]);
    const link = findNode(bub, (n) => n.tagName === "A");
    assert.ok(link);
    const ev = link.click();
    assert.equal(ev.defaultPrevented, true, "macOS photo click must preventDefault and open lightbox");
    assert.ok(findNode(mac.document.body, (n) => n.id === "lightbox"), "lightbox must open");
    mac.hook.closeLightbox();
    assert.equal(findNode(mac.document.body, (n) => n.id === "lightbox"), null);
    // link ảnh chỉ nhận giao thức an toàn (lọc javascript:)
    const evil = mac.hook.bubbleBody({ _id: "m2", kind: "photo", file_url: "javascript:alert(1)", file_name: "x.jpg" });
    assert.equal(findNode(evil, (n) => n.tagName === "A" && /^javascript:/i.test(n.getAttribute("href") || "")), null);

    // saveToDevice on macOS with undownloaded file fetches blob and revokes after 10s
    const clickedLinks = [];
    const origAppend = mac.document.body.append.bind(mac.document.body);
    mac.document.body.append = (...args) => {
      for (const a of args) if (a && a.tagName === "A") clickedLinks.push({ href: a.getAttribute("href"), target: a.getAttribute("target"), download: a.getAttribute("download") });
      return origAppend(...args);
    };
    // Ảnh/video/âm thanh chưa tải về: lấy qua /api/file/view thành blob (tệp thường thì /api/file/view trả 415 — xem dưới).
    await mac.hook.saveToDevice({ _id: "m9", kind: "file", file_url: "https://ex/f.mp4", file_name: "f.mp4" });
    assert.equal(clickedLinks.length, 1);
    assert.match(clickedLinks[0].href, /^blob:mock-/);
    assert.equal(clickedLinks[0].target, null, "macOS download must not use target=_blank");
    const revokeTimer = mac.timers.find((t) => t.ms === 10000);
    assert.ok(revokeTimer, "must schedule 10s revokeObjectURL");
    revokeTimer.fn();
    assert.ok(mac.revokedUrls.includes(clickedLinks[0].href));
    // Tệp thường (.pdf) chưa tải về: Ralo tải về trước (redownload) rồi lưu từ /api/file/download, không blob, không tab mới.
    clickedLinks.length = 0;
    await mac.hook.saveToDevice({ _id: "m10", kind: "file", file_url: "https://ex/f.pdf", file_name: "f.pdf" });
    assert.equal(clickedLinks.length, 1);
    assert.match(clickedLinks[0].href, /^\/api\/file\/download\?.*msg_id=m10/);
    assert.equal(clickedLinks[0].download, "f.pdf");
    assert.equal(clickedLinks[0].target, null);
  });

  it("(f) toggleRecord handles missing MediaRecorder, concurrent clicks, thread switch cancel, and MediaRecorder error", async () => {
    let gumCalls = 0;
    let resolveGum;
    const stoppedTracks = [];
    const instances = [];

    class FakeMR {
      constructor(stream, opt) {
        this.stream = stream;
        this.mimeType = (opt && opt.mimeType) || "";
        this.state = "inactive";
        instances.push(this);
      }
      start() { this.state = "recording"; }
      stop() {
        this.state = "inactive";
        if (this.ondataavailable) this.ondataavailable({ data: { size: 5 } });
        if (this.onstop) this.onstop();
      }
      static isTypeSupported(m) { return m === "audio/webm"; }
    }

    // Case 1: Missing MediaRecorder
    const noMr = loadApp({
      mediaDevices: { getUserMedia: async () => { gumCalls++; return { getTracks: () => [] }; } },
    });
    await flushMicrotasks();
    noMr.hook.S.cur = { id: "u1", type: "user" };
    await noMr.hook.toggleRecord();
    assert.equal(gumCalls, 0);
    assert.match(noMr.getEl("toast").textContent, /không hỗ trợ ghi âm/i);

    // Case 2: Concurrent clicks during getUserMedia + thread switch before stop
    const env = loadApp({
      MediaRecorder: FakeMR,
      mediaDevices: {
        getUserMedia: () => {
          gumCalls++;
          return new Promise((r) => { resolveGum = r; });
        },
      },
      fetchHandler: async (u) => {
        if (u.includes("/sendvoice")) return { ok: true, status: 200, json: async () => ({ ok: true, message: { id: "v1", kind: "voice", time: 100, sender_id: "me" } }) };
        return undefined;
      },
    });
    await flushMicrotasks();
    env.hook.S.uid = "1001";
    env.hook.S.cur = { id: "t1", type: "user" };
    const pA = env.hook.toggleRecord();
    const pB = env.hook.toggleRecord();
    assert.equal(gumCalls, 1, "concurrent toggleRecord must not call getUserMedia twice");
    resolveGum({ getTracks: () => [{ stop() { stoppedTracks.push("t1"); } }] });
    await Promise.all([pA, pB]);
    assert.equal(instances.length, 1);

    // openThread cancels active recording without sending voice
    env.fetchCalls.length = 0;
    env.hook.openThread({ id: "t2", type: "user", name: "B" });
    await flushMicrotasks();
    assert.equal(env.fetchCalls.some((c) => c.url.includes("/sendvoice")), false, "openThread must cancel recording without sending");
    assert.equal(stoppedTracks.length, 1);

    // Case 3: Switching thread while sendvoice in-flight posts to recCur and does not pollute new S.cur
    let resolveVoice;
    const env2 = loadApp({
      MediaRecorder: FakeMR,
      mediaDevices: { getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }) },
      fetchHandler: async (u) => {
        if (u.includes("/sendvoice")) return new Promise((r) => { resolveVoice = r; });
        return undefined;
      },
    });
    await flushMicrotasks();
    env2.hook.S.uid = "1001";
    env2.hook.S.cur = { id: "orig", type: "user" };
    await env2.hook.toggleRecord();
    // Stop via S.rec.stop() directly (simulating user clicking stop before switching)
    env2.hook.S.rec.stop();
    env2.hook.S.cur = { id: "other", type: "user" };
    env2.hook.S.msgs = [];
    resolveVoice({ ok: true, status: 200, json: async () => ({ ok: true, message: { id: "vm1", kind: "voice", time: 50, sender_id: "me" } }) });
    await flushMicrotasks();
    assert.ok(env2.fetchCalls.some((c) => c.url.includes("/api/thread/orig/sendvoice")), "voice must post to original recCur");
    assert.equal(env2.hook.S.msgs.length, 0, "must not push original voice msg into other thread's S.msgs");
  });

  it("(g) apiForm includes ?account= and handles 401; 4 call media/video URLs include ?account=", async () => {
    const env = loadApp({
      fetchHandler: async (u) => {
        if (u.startsWith("/api/form-401")) return { ok: false, status: 401, json: async () => ({ error: "chua_dang_nhap_app" }) };
        return undefined;
      },
    });
    await flushMicrotasks();
    env.hook.S.uid = "acct-77";
    await env.hook.apiForm("/api/upload", new env.sandbox.FormData());
    assert.ok(env.fetchCalls.some((c) => c.url === "/api/upload?account=acct-77"), "apiForm must call withAcct");

    await assert.rejects(() => env.hook.apiForm("/api/form-401", new env.sandbox.FormData()), /chua_dang_nhap_app/);
    assert.match(env.sandbox.location.href, /\/login$/);

    // 4 call URLs
    const vEl = env.hook.videoView({ call_id: "9", type: "video" }, {});
    const vImg = findNode(vEl, (n) => n.tagName === "IMG");
    assert.match(vImg.getAttribute("src"), /\/api\/call\/video\/view\?call_id=9&t=\d+&account=acct-77/);

    env.hook.S.calls.active = { call_id: "9", thread_id: "u2", type: "voice" };
    await env.hook.startBrowserMic();
    const ctx = env.sandbox.AudioContext;
    assert.ok(env.hook.S.cm.bmic);
    // Simulate audio chunk
    const micStop = env.fetchCalls.length;
    env.hook.stopBrowserMic();

    // Verify source contains withAcct on the 4 call URLs (plus runtime check on videoView above)
    const src = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
    assert.ok(src.includes('withAcct("/api/call/audio/in/"'));
    assert.ok(src.includes('withAcct("/api/call/video/in/"'));
    assert.ok(src.includes('withAcct("/api/call/video/view?'));
    assert.ok(src.includes('withAcct("/api/call/video/snapshot?'));
    void ctx; void micStop;
  });

  it("(h) applyComposerFormat does not throw IndexSizeError on mid-text splitText", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { document, getEl, selection, hook } = env;
    const ed = getEl("msg-in");
    const b = document.createElement("b");
    const tn = document.createTextNode("hello");
    b.appendChild(tn);
    ed.appendChild(b);

    const r = document.createRange();
    r.setStart(tn, 4);
    r.setEnd(tn, 4);
    selection.removeAllRanges();
    selection.addRange(r);

    assert.doesNotThrow(() => hook.applyComposerFormat("bold", ed));
  });

  it("(i) S.cur null-deref and cross-thread async races in renderMsgs, toList, deleteMine, undoMsg, sendReply, sendText", async () => {
    let resolveDel, resolveSend;
    const env = loadApp({
      fetchHandler: async (u) => {
        if (u.includes("delete_message")) return new Promise((r) => { resolveDel = r; });
        if (u.includes("/send")) return new Promise((r) => { resolveSend = r; });
        return undefined;
      },
    });
    await flushMicrotasks();
    const { hook, getEl } = env;

    // renderMsgs with S.cur = null
    hook.S.cur = null;
    hook.S.msgs = [{ _id: "1", text: "hi" }];
    assert.doesNotThrow(() => hook.renderMsgs());

    // toList revokes localUrl and clears S.msgs
    hook.S.tab = "chats";
    hook.S.cur = { id: "u1", type: "user" };
    hook.S.msgs = [{ _id: "1", localUrl: "blob:leak-1" }];
    hook.toList();
    assert.equal(hook.S.msgs.length, 0);
    assert.ok(env.revokedUrls.includes("blob:leak-1"));

    // deleteMine race across thread switch
    const tA = { id: "threadA", type: "user", name: "A" };
    const tB = { id: "threadB", type: "user", name: "B" };
    hook.S.cur = tA;
    hook.S.msgs = [{ _id: "mA", text: "old", raw: { msgId: "1", cliMsgId: "2" } }];
    const delP = hook.deleteMine(hook.S.msgs);
    await flushMicrotasks(2);
    hook.S.cur = tB;
    hook.S.msgs = [{ _id: "mB", text: "newB" }];
    resolveDel({ ok: true, status: 200, json: async () => ({ ok: true }) });
    await delP;
    assert.equal(getEl("msgs").children.length, 0, "deleteMine from threadA must not re-render threadB");

    // sendText race on error across thread switch
    hook.S.cur = tA;
    getEl("msg-in").textContent = "draftA";
    const sendP = hook.sendText();
    hook.S.cur = tB;
    getEl("msg-in").textContent = "draftB";
    resolveSend({ ok: true, status: 200, json: async () => ({ error: "fail" }) });
    await sendP;
    assert.equal(getEl("msg-in").textContent, "draftB", "failed sendText from threadA must not overwrite draft in threadB");
  });

  it("(j) URL.createObjectURL leaks are revoked in renderTray, openThread, mergeMsgs, and setDiag", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook } = env;
    hook.S.pending = [{ name: "a.png", type: "image/png" }];
    hook.renderTray();
    const firstUrl = env.createdUrls.at(-1);
    hook.S.pending = [];
    hook.renderTray();
    assert.ok(env.revokedUrls.includes(firstUrl), "renderTray must revoke old blob URLs");

    // mergeMsgs revokes echoed placeholder localUrl
    hook.S.cur = { id: "u1", type: "user" };
    hook.S.msgs = [{ _id: "p1", client_id: "c1", sender_id: "me", localUrl: "blob:ph-1", _t: 1 }];
    hook.mergeMsgs([{ id: "s1", sender_id: "me", time: 2, raw: { cliMsgId: "c1" } }], hook.S.cur);
    assert.ok(env.revokedUrls.includes("blob:ph-1"));

    // setDiag schedules 10s revoke
    const diagEl = await hook.setDiag();
    const dlBtn = findNode(diagEl, (n) => n.tagName === "BUTTON" && n.textContent === "Tải về");
    const before = env.createdUrls.length;
    dlBtn.click();
    assert.equal(env.createdUrls.length, before + 1);
    const diagUrl = env.createdUrls.at(-1);
    const t10 = env.timers.find((t) => !t.cleared && t.ms === 10000);
    assert.ok(t10, "setDiag must schedule revokeObjectURL");
    t10.fn();
    assert.ok(env.revokedUrls.includes(diagUrl));
  });

  it("(k) SSE reconnects after kickout + QR re-login, and transient 502 on /api/status does not kick out", async () => {
    let statusResp = { login: true, uid: "1001" };
    const env = loadApp({
      status: { login: true, uid: "1001" },
      fetchHandler: async (_u, base) => {
        if (base === "/api/status") return { ok: true, status: 200, json: async () => statusResp };
        return undefined;
      },
    });
    await env.waitForEventSource(1);
    assert.equal(env.eventSources.length, 1);

    // Transient 502 error on /api/status (no boolean login) must NOT trigger kickout
    const statusPoll = env.intervals.find((it) => it.ms === 30000 && it.fn.constructor.name === "AsyncFunction");
    assert.ok(statusPoll, "expected 30s status poll interval");
    statusResp = { error: "HTTP 502" };
    await statusPoll.fn();
    assert.equal(env.eventSources[0].closed, false, "transient 502 must not close SSE or kick out");

    // Real kickout -> stops SSE, then QR re-login -> boot() opens a NEW SSE
    statusResp = { login: false, uid: "1001" };
    await statusPoll.fn();
    assert.equal(env.eventSources[0].closed, true);
    statusResp = { login: true, uid: "1001" };
    await env.hook.boot();
    assert.equal(env.eventSources.length, 2, "QR re-login boot() must start new SSE connection");
  });

  it("(l) startBrowserMic/Cam prevent async races and startListenWithSink resumes suspended AudioContext on gesture", async () => {
    const micResolvers = [];
    const micTracksStopped = [];
    const env = loadApp({
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: () => new Promise((r) => { micResolvers.push(r); }),
      },
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "c1", thread_id: "u1", type: "voice" };
    const p1 = env.hook.startBrowserMic();
    const p2 = env.hook.startBrowserMic();
    // Kill call while getUserMedia is pending
    env.hook.S.calls.active = null;
    for (const r of micResolvers) r({ getTracks: () => [{ stop() { micTracksStopped.push(1); } }] });
    await Promise.all([p1, p2]);
    assert.equal(micResolvers.length, 1, "concurrent startBrowserMic must only call getUserMedia once");
    assert.equal(micTracksStopped.length, 1, "stale getUserMedia stream must be stopped");
    assert.equal(env.hook.S.cm.bmic, false);

    // startListenWithSink suspended AudioContext recovery
    env.hook.S.cm.id = "c2";
    env.hook.S.calls.active = { call_id: "c2", thread_id: "u1", type: "voice", status: "answered", answered_at: 100, started_at: 99, media: { audio_token: "tok-1" } };
    env.hook.startListenWithSink("tok-1", "");
    const ll = env.lowLatCalls.at(-1);
    assert.equal(typeof ll.llOpts.onState, "function");
    ll.llOpts.onState("suspended");
    env.document.dispatchEvent({ type: "pointerdown" });
    assert.equal(ll.resumed, true, "gesture must call ll.resume()");
  });

  it("(m) renderContactsPage preserves search focus and toggleFontPop cleans up document listeners", async () => {
    const env = loadApp();
    await flushMicrotasks();
    const { hook, document, getEl, docListeners } = env;
    hook.S.tab = "contacts";
    hook.S.cmenu = "friends";
    hook.S.friends = [{ id: "1", name: "An", type: "user" }];
    await hook.renderContactsPage();
    const inp1 = findNode(getEl("contacts-page"), (n) => n.tagName === "INPUT" && n.type === "search");
    inp1.focus();
    inp1.setSelectionRange(2, 2);
    hook.S.q = "zzz-nomatch";
    await hook.renderContactsPage();
    const inp2 = findNode(getEl("contacts-page"), (n) => n.tagName === "INPUT" && n.type === "search");
    assert.equal(document.activeElement, inp2, "search input must retain focus even with 0 matches");
    assert.equal(inp2.selectionStart, 2);

    // toggleFontPop listener cleanup (including synchronous close before mousedown timer fires)
    const kdBefore = (docListeners.get("keydown") || []).length;
    const mdBefore = (docListeners.get("mousedown") || []).length;
    hook.toggleFontPop();
    assert.equal((docListeners.get("keydown") || []).length, kdBefore + 1);
    hook.toggleFontPop();
    for (const t of env.timers) t.fn();
    assert.equal((docListeners.get("keydown") || []).length, kdBefore, "closing font-pop via toggleFontPop must remove keydown listener");
    assert.equal((docListeners.get("mousedown") || []).length, mdBefore, "synchronous close of font-pop must not leak mousedown listener");
  });

  it("(n) Medium fixes: syncInfo at mid, openThread resets, mediaSrc/photoSrc fallback, openForward lock, setData S.conv, onMessageEvent beep, setUi Notification guard, paste items, removeThreadLocal syncInfo, svcBody finally, setMacCallDevices fallback", async () => {
    const env = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      hasNotification: false,
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async (c) => {
          if (c.video) { const e = new Error("no cam"); e.name = "NotFoundError"; throw e; }
          return { getTracks: () => [{ stop() {} }] };
        },
      },
      fetchHandler: async (u) => {
        if (u.startsWith("/api/retention")) return { ok: true, status: 200, json: async () => ({ settings: { exceptions: [{ thread_type: "user", thread_id: "u1", days: 0 }] }, usage: {} }) };
        if (u.startsWith("/api/svc/boom")) throw new Error("net boom");
        return undefined;
      },
    });
    await flushMicrotasks();
    const { hook, document, getEl } = env;

    // syncInfo at mid breakpoint + closeInfoPage closes drawer
    document.documentElement.dataset.bp = "mid";
    hook.S.tab = "chats";
    hook.S.cur = { id: "u1", type: "user", name: "An" };
    hook.S.info = true;
    hook.syncInfo();
    assert.equal(getEl("app").dataset.info, "on");
    const backBtn = findNode(getEl("info"), (n) => String(n.className).includes("back"));
    assert.ok(backBtn, "mid drawer must render .info-h .back close button");
    backBtn.click();
    assert.equal(hook.S.info, false, "closeInfoPage must reset S.info so mid drawer closes");
    assert.equal(getEl("app").dataset.info, "off");

    // mediaSrc / photoSrc fallback when no thread/id
    hook.S.cur = null;
    assert.equal(hook.mediaSrc({ file_url: "https://ex/a.jpg" }), "");
    assert.equal(hook.photoSrc({ file_url: "https://ex/a.jpg" }), "");

    // setData uses S.conv[...]
    hook.S.conv["user|u1"] = { thread_type: "user", thread_id: "u1", name: "Anh An" };
    const dataEl = await hook.setData();
    assert.ok(findNode(dataEl, (n) => n.textContent.includes("Anh An")), "setData must resolve exception name from S.conv");

    // setUi: macOS hiện #set-notify dù không có Notification (thông báo đi
    // qua trung tâm native, P3-5) + #set-autostart; web vẫn ẩn khi không có
    // Notification.
    const uiEl = await hook.setUi();
    const notifyRow = findNode(uiEl, (n) => n.id === "set-notify");
    assert.ok(notifyRow, "macOS desktop must show #set-notify without Notification API");
    assert.ok(notifyRow.parentNode.textContent.includes("macOS"), "macOS label must say hệ thống macOS");
    assert.ok(findNode(uiEl, (n) => n.id === "set-autostart"), "macOS desktop must show #set-autostart");
    const webEnv = loadApp({ hasNotification: false });
    await flushMicrotasks();
    const webUi = await webEnv.hook.setUi();
    assert.equal(findNode(webUi, (n) => n.id === "set-notify"), null, "web must hide #set-notify when Notification is absent");
    assert.equal(findNode(webUi, (n) => n.id === "set-autostart"), null, "web must hide #set-autostart");

    // svcBody re-enables button on throw
    const sb = hook.svcBody({ addon: "boom", action: "boom", status: "supported", fields: [] });
    const runBtn = findNode(sb, (n) => n.tagName === "BUTTON");
    await runBtn.click();
    await flushMicrotasks();
    assert.equal(runBtn.disabled, false);

    // setMacCallDevices keeps #dev-spk and falls back to audio-only on NotFoundError
    const macDevEl = await hook.setMacCallDevices();
    assert.ok(findNode(macDevEl, (n) => n.id === "dev-spk"));
    const permBtn = findNode(macDevEl, (n) => n.tagName === "BUTTON" && n.textContent.includes("Cho phép"));
    await permBtn.click();
    await flushMicrotasks();
    assert.equal(getEl("toast").textContent.includes("Chưa được cấp quyền"), false, "NotFoundError must fall back to audio-only without error toast");

    // onMessageEvent beeps when hidden even on open thread
    let beeped = false;
    const envBeep = loadApp({ appStatus: { logged_in: true } });
    await flushMicrotasks();
    envBeep.document.dispatchEvent({ type: "click" }); // _markGesture
    envBeep.document.hidden = true;
    envBeep.hook.S.cur = { id: "u1", type: "user" };
    envBeep.sandbox.AudioContext = class {
      constructor() { beeped = true; this.state = "running"; this.destination = {}; this.currentTime = 0; }
      createOscillator() { return { connect() {}, start() {}, stop() {}, frequency: { value: 0 } }; }
      createGain() { return { connect() {}, gain: { value: 0 } }; }
    };
    envBeep.hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m1", sender_id: "u1", text: "ping", time: 10 } });
    assert.equal(beeped, true);

    // paste checks clipboardData.items
    hook.S.cur = { id: "u1", type: "user" };
    const msgIn = getEl("msg-in");
    msgIn.dispatchEvent({
      type: "paste",
      clipboardData: {
        files: [],
        items: [{ kind: "file", getAsFile: () => ({ name: "clip.png", type: "image/png" }) }],
        getData: () => "",
      },
    });
    assert.equal(hook.S.pending.length, 1);

    // openThread resets S.sel, #mentions, #stickers, #chat-pin-bar, S.reacts
    hook.S.sel = new Set(["m1"]);
    hook.S.reacts = { m1: { u1: ":>" } };
    getEl("mentions").hidden = false;
    getEl("stickers").hidden = false;
    hook.openThread({ id: "u2", type: "user", name: "B" });
    assert.equal(hook.S.sel, null);
    assert.equal(getEl("mentions").hidden, true);
    assert.equal(getEl("stickers").hidden, true);
    assert.deepEqual(Object.keys(hook.S.reacts), []);
  });
});
