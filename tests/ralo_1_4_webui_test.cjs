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
function flushMicrotasks(n = 30) {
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
    constructor(url) { this.url = url; this.listeners = {}; this.closed = false; eventSources.push(this); }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    open() { this.onopen?.(); }
    close() { this.closed = true; }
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
    createdUrls, revokedUrls, timers, intervals, eventSources, confirmCalls, promptCalls,
    windowOpens, lowLatCalls, selection,
  };
}


const fetchBody = (c) => { try { return JSON.parse(c.body || "{}"); } catch { return {}; } };
const lastCall = (env, prefix) => env.fetchCalls.filter((c) => c.url.startsWith(prefix)).at(-1);

describe("ralo 1-4 webui (P1-5/P1-6)", () => {
  // P1-5: dialog chọn liên hệ rồi gửi danh thiếp tới hội thoại đang mở
  it("contact dialog: pick a friend sends contact to the open thread", async () => {
    const env = loadApp({ appStatus: { logged_in: true } });
    await flushMicrotasks();
    env.hook.S.uid = "1001";
    env.hook.S.cur = { id: "u2", type: "user" };
    env.hook.S.friends = [
      { id: "u1", name: "An", avatar: "https://img.ex/an.jpg" },
      { id: "u3", name: "Bình", avatar: "" },
    ];
    env.hook.openContactDialog();
    const dlg = findNode(env.document.body, (n) => n.id === "contact-dlg");
    assert.ok(dlg, "contact dialog must open");
    const row = findNode(dlg, (n) => n.tagName === "BUTTON" && n.textContent.includes("An"));
    assert.ok(row, "friend row must list An");
    row.click();
    await flushMicrotasks();
    const call = lastCall(env, "/api/thread/u2/sendcontact");
    assert.ok(call, "must POST /api/thread/u2/sendcontact");
    assert.equal(call.method, "POST");
    const b = fetchBody(call);
    assert.equal(b.type, "user");
    assert.equal(b.contact_id, "u1");
    assert.equal(b.name, "An");
    assert.equal(b.avatar, "https://img.ex/an.jpg");
    assert.equal(findNode(env.document.body, (n) => n.id === "contact-dlg"), null, "dialog closes after send");
  });

  // P1-5: thẻ danh thiếp hiển thị tên + nhãn "Danh thiếp Zalo"
  it("contact bubble renders a contact card", () => {
    const env = loadApp({ appStatus: { logged_in: true } });
    const m = { _id: "m9", kind: "contact", text: "An", raw: { content: { action: "recommened.user", title: "An", thumb: "", params: "u1" } } };
    const el = env.hook.bubbleBody(m);
    assert.ok(findNode(el, (n) => n.textContent.includes("An")));
    assert.ok(findNode(el, (n) => n.textContent.includes("Danh thiếp")));
    assert.equal(el.textContent.includes("Zalo"), false);
  });

  // P1-6: nút "Thu hồi" mở hộp thoại thống nhất ở tab "Thu hồi ngay", chỉ gửi tin thỏa canUndo, bỏ tin nhận; xong thoát chế độ chọn
  it("undoMulti sends only undoable selected messages and exits selection", async () => {
    const env = loadApp({ appStatus: { logged_in: true } });
    await flushMicrotasks();
    env.hook.S.uid = "1001";
    env.hook.S.cur = { id: "g1", type: "group" };
    const m1 = { _id: "m1", _out: true, kind: "text", text: "a", raw: { msgId: "11", cliMsgId: "101" } };
    const m2 = { _id: "m2", _out: true, kind: "text", text: "b", raw: { msgId: "22", cliMsgId: "202" } };
    const m3 = { _id: "m3", _out: false, kind: "text", text: "c", raw: { msgId: "33", cliMsgId: "303" } };
    env.hook.S.msgs = [m1, m2, m3];
    env.hook.S.sel = new Set(["m1", "m2", "m3"]);
    env.hook.renderSelBar();
    const btn = findNode(env.getEl("selbar"), (n) => n.tagName === "BUTTON" && n.textContent === "Thu hồi");
    assert.ok(btn, "sel bar must have a Thu hồi button");
    assert.equal(btn.disabled, false);
    btn.click();
    await flushMicrotasks();
    const dlg = findNode(env.document.body, (n) => n.id === "ad-dlg");
    assert.ok(dlg, "clicking Thu hồi must open #ad-dlg");
    const tabNow = findNode(dlg, (n) => n.id === "ad-tab-now");
    assert.ok(tabNow && tabNow.textContent === "Thu hồi ngay");
    assert.ok(tabNow.className.split(/\s+/).includes("on"), "ad-tab-now must be active");
    const submitBtn = findNode(dlg, (n) => n.id === "ad-sched-submit");
    assert.ok(submitBtn);
    submitBtn.click();
    await flushMicrotasks();
    const call = lastCall(env, "/api/svc/undo_multi_message");
    assert.ok(call, "must POST /api/svc/undo_multi_message");
    const b = fetchBody(call);
    assert.equal(b.thread_id, "g1");
    assert.equal(b.type, "group");
    assert.deepEqual(b.msgs, [{ msg_id: "11", cli_msg_id: "101" }, { msg_id: "22", cli_msg_id: "202" }]);
    assert.equal(env.hook.S.sel, null, "selection exits after undo");
    assert.ok(env.hook.S.recalled.has("m1") && env.hook.S.recalled.has("m2"));
    assert.ok(!env.hook.S.recalled.has("m3"), "incoming message must not be recalled");
  });

  // P1-6: nút "Thu hồi" bị khóa khi không có tin nào thu hồi được
  it("undo button is disabled when no selected message can be undone", async () => {
    const env = loadApp({ appStatus: { logged_in: true } });
    await flushMicrotasks();
    env.hook.S.cur = { id: "g1", type: "group" };
    const m3 = { _id: "m3", _out: false, kind: "text", text: "c", raw: { msgId: "33", cliMsgId: "303" } };
    env.hook.S.msgs = [m3];
    env.hook.S.sel = new Set(["m3"]);
    env.hook.renderSelBar();
    const btn = findNode(env.getEl("selbar"), (n) => n.tagName === "BUTTON" && n.textContent === "Thu hồi");
    assert.ok(btn);
    assert.equal(btn.hasAttribute("disabled"), true, "undo button must be disabled with no undoable message");
  });
});
