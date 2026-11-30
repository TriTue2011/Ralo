// Kiểm thử tái hiện và xác minh sửa lỗi cuộn nhảy lên-xuống trên WebKit / macOS WKWebView
// Không dùng đường dẫn tuyệt đối; ROOT tính theo __dirname.
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.join(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");
const cssSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.css"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "sse.js"), "utf8");

function countDirectionReversals(values, eps = 1) {
  let lastDir = 0;
  let reversals = 0;
  for (let i = 1; i < values.length; i++) {
    const delta = values[i] - values[i - 1];
    if (Math.abs(delta) <= eps) continue;
    const dir = delta > 0 ? 1 : -1;
    if (lastDir !== 0 && dir !== lastDir) reversals += 1;
    lastDir = dir;
  }
  return reversals;
}

function createWebKitDom() {
  const byId = new Map();
  const docListeners = new Map();
  const resizeObservers = [];

  function detach(node) {
    if (!node || !node.parentNode) return;
    const arr = node.parentNode.childNodes;
    const idx = arr.indexOf(node);
    if (idx >= 0) arr.splice(idx, 1);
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
    let _clientHeight = 600;
    let _id = id || "";

    const dataset = new Proxy({}, {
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

    function clampScrollTop(v) {
      const maxTop = Math.max(0, _scrollHeight - _clientHeight);
      const n = Number(v);
      if (!Number.isFinite(n)) return _scrollTop;
      return Math.max(0, Math.min(maxTop, n));
    }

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
      dataset,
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
        const idx = this.parentNode.childNodes.indexOf(this);
        return idx >= 0 ? (this.parentNode.childNodes[idx + 1] || null) : null;
      },
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
        },
        contains(x) { return classes.has(x); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") el.id = s;
        if (k === "class") el.className = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn, opts) {
        const capture = typeof opts === "boolean" ? opts : Boolean(opts && opts.capture);
        const once = typeof opts === "object" && Boolean(opts && opts.once);
        (listeners[t] = listeners[t] || []).push({ fn, capture, once });
      },
      removeEventListener(t, fn, opts) {
        const capture = typeof opts === "boolean" ? opts : Boolean(opts && opts.capture);
        listeners[t] = (listeners[t] || []).filter((e) => !(e.fn === fn && e.capture === capture));
      },
      dispatchEvent(e) {
        const evt = {
          target: el,
          currentTarget: el,
          preventDefault() {},
          stopPropagation() {},
          stopImmediatePropagation() {},
          ...e,
        };
        const pathNodes = [];
        let cur = el;
        while (cur) { pathNodes.push(cur); cur = cur.parentNode; }
        // Capture phase (ancestor -> target)
        for (let i = pathNodes.length - 1; i >= 0; i--) {
          const n = pathNodes[i];
          const list = [...((n.listeners && n.listeners[evt.type]) || [])];
          for (const entry of list) {
            if (!entry.capture) continue;
            if (entry.once) n.removeEventListener(evt.type, entry.fn, true);
            evt.currentTarget = n;
            entry.fn.call(n, evt);
          }
        }
        // Bubble phase (target -> ancestor)
        for (let i = 0; i < pathNodes.length; i++) {
          const n = pathNodes[i];
          const list = [...((n.listeners && n.listeners[evt.type]) || [])];
          for (const entry of list) {
            if (entry.capture) continue;
            if (entry.once) n.removeEventListener(evt.type, entry.fn, false);
            evt.currentTarget = n;
            entry.fn.call(n, evt);
          }
          if (!evt.bubbles) break;
        }
        return evt;
      },
      click() { el.dispatchEvent({ type: "click" }); },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const k of [...c.childNodes]) el.appendChild(k);
          return c;
        }
        detach(c);
        c.parentNode = el;
        childNodes.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const k of [...c.childNodes]) el.insertBefore(k, ref);
          return c;
        }
        detach(c);
        c.parentNode = el;
        const idx = ref ? childNodes.indexOf(ref) : -1;
        if (idx >= 0) childNodes.splice(idx, 0, c);
        else childNodes.push(c);
        return c;
      },
      replaceChild(nextNode, oldNode) {
        const idx = childNodes.indexOf(oldNode);
        if (idx < 0) return oldNode;
        detach(nextNode);
        oldNode.parentNode = null;
        nextNode.parentNode = el;
        childNodes.splice(idx, 1, nextNode);
        return oldNode;
      },
      removeChild(oldNode) {
        const idx = childNodes.indexOf(oldNode);
        if (idx >= 0) {
          childNodes.splice(idx, 1);
          oldNode.parentNode = null;
        }
        return oldNode;
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { for (const k of [...c.childNodes]) el.appendChild(k); }
          else if (c.nodeType) el.appendChild(c);
          else el.appendChild({ nodeType: 3, textContent: String(c), parentNode: null });
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : { nodeType: 3, textContent: String(c), parentNode: null };
          el.insertBefore(node, childNodes[0] || null);
        }
      },
      replaceChildren(...cs) {
        for (const c of childNodes) if (c) c.parentNode = null;
        childNodes.length = 0;
        el.append(...cs);
      },
      after(...cs) {
        if (!el.parentNode) return;
        const next = el.nextSibling;
        for (const c of cs) {
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : { nodeType: 3, textContent: String(c), parentNode: null };
          el.parentNode.insertBefore(node, next);
        }
      },
      replaceWith(nextNode) {
        if (el.parentNode && nextNode) el.parentNode.replaceChild(nextNode, el);
      },
      remove() { detach(el); },
      focus() { document.activeElement = el; },
      blur() { if (document.activeElement === el) document.activeElement = document.body; },
      select() {},
      scrollIntoView(arg) {
        el._scrollIntoViewCalls = el._scrollIntoViewCalls || [];
        el._scrollIntoViewCalls.push(arg);
      },
      scrollTo(arg, y) {
        const opts = (typeof arg === "object" && arg) ? arg : { top: y ?? arg ?? 0 };
        scrollToCalls.push(opts);
        if (!el._deferScrollTo && typeof opts.top === "number") {
          _scrollTop = clampScrollTop(opts.top);
        }
      },
      closest(sel) { return sel === ".msg" || sel === "div" ? el : null; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return childNodes.some((c) => c === target || (c && c.nodeType === 1 && c.contains && c.contains(target)));
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const trimmed = String(sel || "").trim();
        const attrMatch = /^\[([a-zA-Z0-9_-]+)="(.+)"\]$/.exec(trimmed);
        function walk(node) {
          for (const c of node.children || []) {
            if (attrMatch) {
              const val = attrMatch[2].replace(/\\(["\\])/g, "$1");
              if (c.getAttribute(attrMatch[1]) === val) out.push(c);
            } else {
              const parts = trimmed.replace(/^:scope\s*>\s*/, "").split(".");
              const tagFilter = parts[0] ? parts[0].toUpperCase() : "";
              const clsFilter = parts.slice(1).filter(Boolean);
              const okTag = !tagFilter || c.tagName === tagFilter;
              const okCls = clsFilter.every((cls) => c.classList && c.classList.contains(cls));
              if (okTag && okCls) out.push(c);
            }
            walk(c);
          }
        }
        walk(el);
        return out;
      },
      get textContent() { return attrs._text || childNodes.map((c) => c.textContent || "").join(""); },
      set textContent(v) {
        attrs._text = String(v ?? "");
        for (const c of childNodes) if (c) c.parentNode = null;
        childNodes.length = 0;
      },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      // WebKit: tăng scrollHeight KHÔNG tự tăng scrollTop (không có overflow-anchor);
      // giảm scrollHeight thì kẹp scrollTop vào maxTop.
      get scrollHeight() { return _scrollHeight; },
      set scrollHeight(v) {
        _scrollHeight = Math.max(0, Number(v) || 0);
        _scrollTop = clampScrollTop(_scrollTop);
      },
      get scrollTop() { return _scrollTop; },
      set scrollTop(v) { _scrollTop = clampScrollTop(v); },
      get clientHeight() { return _clientHeight; },
      set clientHeight(v) {
        _clientHeight = Math.max(0, Number(v) || 0);
        _scrollTop = clampScrollTop(_scrollTop);
      },
      get _scrollToCalls() { return scrollToCalls; },
      _deferScrollTo: false,
      _attrs: attrs,
    };
    if (id) byId.set(id, el);
    return el;
  }

  const getEl = (id) => {
    const key = String(id);
    if (!byId.has(key)) {
      const tag = key === "q" || key === "chat-search-in" ? "input" : (key === "btn-scroll-bottom" ? "button" : "div");
      const el = makeNode(tag, key);
      if (key === "btn-scroll-bottom" || key === "scroll-down-badge" || key === "chat-pin-bar") el.hidden = true;
      byId.set(key, el);
    }
    return byId.get(key);
  };

  getEl("msg-in").isContentEditable = true;
  const searchWrap = makeNode("div");
  searchWrap.className = "search";
  searchWrap.appendChild(getEl("q"));
  const searchBar = makeNode("div");
  searchBar.className = "searchbar";
  searchBar.appendChild(searchWrap);
  const listHead = makeNode("div");
  listHead.className = "list-head";
  listHead.append(searchBar, getEl("chips"));
  getEl("listcol").append(listHead, getEl("list"), getEl("list-foot"));
  getEl("btn-scroll-bottom");
  getEl("scroll-down-badge");
  const msgs = getEl("msgs");
  const stage = getEl("msgs-stage");
  stage.appendChild(msgs);
  stage.appendChild(getEl("btn-scroll-bottom"));
  getEl("pane-chat").appendChild(getEl("head"));
  getEl("pane-chat").appendChild(stage);
  getEl("app").append(getEl("rail"), getEl("listcol"), getEl("mainpane"), getEl("info"));

  let focused = true;
  const document = {
    getElementById: getEl,
    querySelector: (sel) => {
      if (sel === "#pane-chat .head") return getEl("head");
      return getEl(sel.replace(/^[#.]/, ""));
    },
    querySelectorAll: () => [],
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
      docListeners.set(type, docListeners.get(type).filter((e) => e.fn !== fn));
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
    fonts: { ready: Promise.resolve() },
  };
  document.activeElement = document.body;
  document.body.appendChild(getEl("app"));

  class MockResizeObserver {
    constructor(cb) {
      this._cb = cb;
      this._targets = new Set();
      resizeObservers.push(this);
    }
    observe(target) { this._targets.add(target); }
    unobserve(target) { this._targets.delete(target); }
    disconnect() { this._targets.clear(); }
    triggerFor(target) {
      if (!target || this._targets.has(target)) {
        this._cb([{ target: target || null }]);
      }
    }
  }

  return {
    document,
    getEl,
    MockResizeObserver,
    triggerResize(target) {
      for (const ro of resizeObservers) ro.triggerFor(target);
    },
  };
}

function createWebKitSandbox(fetchHandler) {
  const { document, getEl, MockResizeObserver, triggerResize } = createWebKitDom();
  let hookData = null;
  const winListeners = new Map();
  const seenCalls = [];
  const apiCalls = [];
  const timers = [];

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
    WeakSet,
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
    setTimeout: (fn, ms) => {
      const id = timers.length + 1;
      timers.push({ id, fn, ms: Number(ms) || 0, cleared: false, ran: false });
      return id;
    },
    clearTimeout: (id) => {
      const t = timers.find((x) => x.id === id);
      if (t) t.cleared = true;
    },
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 2,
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
    ResizeObserver: MockResizeObserver,
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8095"); }, {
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
      if (fetchHandler) return fetchHandler(u, init);
      return { ok: true, status: 200, json: async () => ({ ok: true, messages: [], files: [], reactions: {} }) };
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://127.0.0.1:8095/", origin: "http://127.0.0.1:8095", search: "", pathname: "/" },
    history: { replaceState() {} },
    navigator: { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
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
  const sseMod = { exports: {} };
  vm.runInNewContext(sseSrc, { module: sseMod, setTimeout: sandbox.setTimeout, clearTimeout: sandbox.clearTimeout, window: sandbox });
  sandbox.ZaloSse = sseMod.exports;
  vm.runInNewContext(appSrc, sandbox, { filename: "static/zalo/app.js" });

  function runTimers(filterFn) {
    for (const t of [...timers]) {
      if (!t.cleared && !t.ran && (!filterFn || filterFn(t))) {
        t.ran = true;
        t.fn();
      }
    }
  }

  return { sandbox, hook: hookData, document, getEl, seenCalls, apiCalls, timers, triggerResize, runTimers };
}

function makeRichHistoryMessages(count = 20) {
  const msgs = [];
  for (let i = 1; i <= count; i++) {
    if (i % 5 === 0) {
      msgs.push({
        id: "m" + i,
        time: 1000 + i,
        sender_id: "g1",
        kind: "photo",
        file_name: `anh-${i}.jpg`,
        file_url: `https://cdn.example.com/p-${i}.jpg`,
        thumb_url: `https://cdn.example.com/pt-${i}.jpg`,
        text: `Ảnh ${i}`,
      });
    } else if (i === count - 1) {
      msgs.push({
        id: "m" + i,
        time: 1000 + i,
        sender_id: "u2",
        kind: "sticker",
        text: "[Sticker]",
        raw: { msgType: "chat.sticker", content: { id: "1234", catId: "56" } },
      });
    } else {
      msgs.push({
        id: "m" + i,
        time: 1000 + i,
        sender_id: i % 2 ? "u2" : "me",
        text: "Tin nhắn mẫu số " + i,
        kind: "text",
      });
    }
  }
  return msgs;
}

test("1. Mở hội thoại trên WebKit (không overflow-anchor, không scrollend): ảnh/sticker/pin nạp muộn KHÔNG được đẩy viewport lên-xuống", async () => {
  const historyMsgs = makeRichHistoryMessages(24);
  const filesList = [];
  const sb = createWebKitSandbox(async (url) => {
    if (url.includes("/history")) {
      return { ok: true, status: 200, json: async () => ({ messages: historyMsgs, has_more: true, next_offset: 24 }) };
    }
    if (url.startsWith("/api/file/list")) {
      return { ok: true, status: 200, json: async () => ({ files: filesList }) };
    }
    if (url.startsWith("/api/reaction/list")) {
      return { ok: true, status: 200, json: async () => ({ reactions: {} }) };
    }
    if (url.includes("get_list_pin_topics")) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          data: { items: [{ id: "pin1", createTime: 1000, emoji: "📌", parsed: { global_msg_id: "m1", title: "Nội quy nhóm", senderName: "Lan" } }] },
        }),
      };
    }
    if (url.includes("sticker")) {
      return { ok: true, status: 200, json: async () => ({ url: "https://cdn.example.com/st.webp", mode: "webp" }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true, messages: [], files: [], reactions: {} }) };
  });

  const { hook, getEl, triggerResize } = sb;
  hook.S.uid = "me-1";
  const box = getEl("msgs");
  box.clientHeight = 600;

  // Chiều cao đồng bộ ban đầu khi ảnh chưa nạp là 1800px
  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    if (hook.S.msgs.length > 0 && box.scrollHeight < 1800) {
      box.scrollHeight = 1800;
    }
  };

  const distTrace = [];
  const topTrace = [];
  const sample = () => {
    distTrace.push(hook.distanceFromBottom(box));
    topTrace.push(box.scrollTop);
  };

  hook.openThread({ id: "720717", type: "group", name: "Nhóm Ảnh" });
  // Chờ openThread -> loadHistory() + loadGroupPins() + resolveStickerUrl() hoàn tất
  for (let i = 0; i < 10; i++) await new Promise((r) => setImmediate(r));
  sample();

  const imgs = box.querySelectorAll("img.photo");
  assert.ok(imgs.length >= 3, "phải có nhiều ảnh trong khung tin để kiểm thử nạp muộn");

  // 1) Ảnh 1 nạp xong (+60px) -> WebKit KHÔNG có overflow-anchor nên scrollTop đứng yên nếu JS không giữ đáy
  box.scrollHeight += 60;
  imgs[0].dispatchEvent({ type: "load" });
  triggerResize(box);
  sample();

  // 2) Đồng bộ nền chạy (ví dụ loadFiles hoàn tất / SSE catchup nhẹ)
  hook.syncMsgsIncremental();
  sample();

  // 3) Ảnh 2 nạp xong (+260px)
  box.scrollHeight += 260;
  imgs[1].dispatchEvent({ type: "load" });
  triggerResize(box);
  sample();

  // 4) Ảnh 3 lazy nạp xong (+280px)
  box.scrollHeight += 280;
  imgs[2].dispatchEvent({ type: "load" });
  triggerResize(box);
  sample();

  // 5) Một lượt sync nền nữa (ví dụ reaction / poll)
  hook.syncMsgsIncremental();
  sample();

  // 6) Thanh pin bar hiện ra làm viewport #msgs co lại (600 -> 556)
  box.clientHeight = 556;
  triggerResize(box);
  sample();

  const distReversals = countDirectionReversals(distTrace, 1);
  const topReversals = countDirectionReversals(topTrace, 1);
  const btn = getEl("btn-scroll-bottom");

  assert.equal(
    distReversals,
    0,
    `Khoảng cách tới đáy không được đổi hướng lên-xuống (đã đổi hướng ${distReversals} lần: dist=[${distTrace.join(",")}], top=[${topTrace.join(",")}])`
  );
  assert.equal(topReversals, 0, `scrollTop phải tăng đơn điệu tới đáy mới, không giật ngược (top=[${topTrace.join(",")}])`);
  assert.equal(hook.distanceFromBottom(box), 0, `Cuối quá trình mở hội thoại phải bám sát đáy (dist=${hook.distanceFromBottom(box)})`);
  assert.equal(box._scrollToCalls.length, 0, "Bám cuối tự động không được gọi scrollTo({ behavior: 'smooth' })");
  assert.equal(btn.hidden, true, "Đang mở hội thoại bám cuối thì nút xuống cuối phải ẩn");
});

test("2. openThread lúc webview chưa focus (hasFocus()=false) vẫn không rơi trạng thái bám cuối khi renderMsgs rỗng chạy trước loadHistory", async () => {
  const historyMsgs = makeRichHistoryMessages(12);
  const sb = createWebKitSandbox(async (url) => {
    if (url.includes("/history")) {
      return { ok: true, status: 200, json: async () => ({ messages: historyMsgs, has_more: false, next_offset: 12 }) };
    }
    return { ok: true, status: 200, json: async () => ({ files: [], reactions: {} }) };
  });

  const { hook, document, getEl, triggerResize } = sb;
  hook.S.uid = "me-1";
  const box = getEl("msgs");
  box.clientHeight = 500;
  document.setFocused(false);

  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    if (hook.S.msgs.length > 0 && box.scrollHeight < 1400) box.scrollHeight = 1400;
  };

  hook.openThread({ id: "u1", type: "user", name: "Lan" });
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));

  assert.equal(hook.distanceFromBottom(box), 0, "loadHistory xong phải cuộn xuống đáy dù webview mất focus lúc mới mở");

  // Sau khi webview nhận focus, ảnh nạp thêm (+200px) vẫn phải bám cuối
  document.setFocused(true);
  box.scrollHeight = 1600;
  const img = box.querySelector("img.photo");
  if (img) img.dispatchEvent({ type: "load" });
  triggerResize(box);

  assert.equal(hook.distanceFromBottom(box), 0, "ảnh nạp thêm sau loadHistory phải tiếp tục bám đáy");
});

test("3. Người dùng cuộn lên -> lập tức thôi bám cuối; ảnh nạp muộn & tin mới KHÔNG kéo xuống đáy và vẫn giữ badge chưa đọc", async () => {
  const historyMsgs = makeRichHistoryMessages(16);
  const sb = createWebKitSandbox(async (url) => {
    if (url.includes("/history")) {
      return { ok: true, status: 200, json: async () => ({ messages: historyMsgs, has_more: true, next_offset: 16 }) };
    }
    return { ok: true, status: 200, json: async () => ({ files: [], reactions: {} }) };
  });

  const { hook, getEl, seenCalls, triggerResize } = sb;
  hook.S.uid = "me-1";
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  box.clientHeight = 500;

  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    if (hook.S.msgs.length > 0 && box.scrollHeight < 2000) box.scrollHeight = 2000;
  };

  hook.openThread({ id: "u1", type: "user", name: "Lan" });
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));
  assert.equal(box.scrollTop, 1500);

  // Người dùng chủ động cuộn lên xem tin cũ
  box.scrollTop = 400;
  box.dispatchEvent({ type: "scroll" });
  seenCalls.length = 0;

  // Ảnh nạp muộn làm tăng scrollHeight (+300px) + ResizeObserver
  box.scrollHeight = 2300;
  const img = box.querySelector("img.photo");
  if (img) img.dispatchEvent({ type: "load" });
  triggerResize(box);
  assert.equal(box.scrollTop, 400, "sau khi người dùng cuộn lên, ảnh nạp muộn không được kéo tụt xuống đáy");

  // Tin mới đến khi đang cuộn lên
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m901", sender_id: "u1", text: "Tin moi", time: 9001 } });
  await new Promise((r) => setImmediate(r));

  assert.equal(box.scrollTop, 400, "tin mới đến khi đang cuộn lên không được kéo xuống đáy");
  assert.equal(seenCalls.length, 0, "không được gọi /seen khi đang cuộn lên");
  assert.equal(btn.hidden, false);
  assert.equal(badge.textContent, "1");
});

test("4. Nút xuống cuối trên WebKit (không scrollend): ảnh nạp thêm trong lúc cuộn mượt 450ms -> settle đúng đáy mới và đọc tin", async () => {
  const historyMsgs = makeRichHistoryMessages(16);
  const sb = createWebKitSandbox(async (url) => {
    if (url.includes("/history")) {
      return { ok: true, status: 200, json: async () => ({ messages: historyMsgs, has_more: false, next_offset: 16 }) };
    }
    return { ok: true, status: 200, json: async () => ({ files: [], reactions: {} }) };
  });

  const { hook, getEl, seenCalls, runTimers } = sb;
  hook.S.uid = "me-1";
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  box.clientHeight = 500;

  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    if (hook.S.msgs.length > 0 && box.scrollHeight < 2000) box.scrollHeight = 2000;
  };

  hook.openThread({ id: "u1", type: "user", name: "Lan" });
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));

  box.scrollTop = 200;
  box.dispatchEvent({ type: "scroll" });
  seenCalls.length = 0;

  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m950", sender_id: "u1", text: "Moi", time: 9500 } });
  await new Promise((r) => setImmediate(r));

  // Bấm nút xuống cuối với cuộn mượt chưa chạm đáy ngay
  box._deferScrollTo = true;
  btn.click();
  assert.equal(box._scrollToCalls.length, 1);
  assert.equal(box._scrollToCalls[0].behavior, "smooth");

  // Trong lúc đang cuộn mượt tới 2000, ảnh nạp thêm nâng scrollHeight lên 2250
  box.scrollHeight = 2250;
  // Cuộn mượt tới được đáy cũ (1500), nhưng còn cách đáy mới 250px (> NEAR_BOTTOM_PX)
  box.scrollTop = 1500;
  box.dispatchEvent({ type: "scroll" });

  // Chạy timer 450ms settle (WebKit không có scrollend)
  runTimers((t) => t.ms === 450);
  await new Promise((r) => setImmediate(r));

  assert.equal(hook.distanceFromBottom(box), 0, "sau settle 450ms phải bám về đúng đáy mới (2250 - 500)");
  assert.equal(box._scrollToCalls.length, 1, "settle về đáy mới phải gán scrollTop tức thì, không gọi smooth lần 2");
  assert.equal(btn.hidden, true);
  assert.equal(seenCalls.length, 1, "chạm đáy mới xong phải gọi /seen đúng 1 lần");
});

test("5. Tải thêm tin cũ (loadMoreHistory) và nhảy tới tin ghim/tìm kiếm tắt bám cuối, giữ đúng vị trí", async () => {
  const historyMsgs = makeRichHistoryMessages(14);
  const sb = createWebKitSandbox(async (url) => {
    if (url.includes("offset=14")) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          messages: [{ id: "m0", time: 500, sender_id: "u1", text: "Tin rất cũ" }],
          has_more: false,
          next_offset: 15,
        }),
      };
    }
    if (url.includes("/history")) {
      return { ok: true, status: 200, json: async () => ({ messages: historyMsgs, has_more: true, next_offset: 14 }) };
    }
    return { ok: true, status: 200, json: async () => ({ files: [], reactions: {} }) };
  });

  const { hook, getEl, triggerResize } = sb;
  hook.S.uid = "me-1";
  const box = getEl("msgs");
  box.clientHeight = 500;

  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    if (hook.S.msgs.some((m) => m._id === "m0")) box.scrollHeight = 2600;
    else if (hook.S.msgs.length > 0 && box.scrollHeight < 2000) box.scrollHeight = 2000;
  };

  hook.openThread({ id: "u1", type: "user", name: "Lan" });
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));

  // Cuộn lên đỉnh để bấm tải thêm tin cũ
  box.scrollTop = 20;
  box.dispatchEvent({ type: "scroll" });
  await hook.loadMoreHistory();
  assert.equal(box.scrollTop, 620, "loadMoreHistory phải giữ đúng scrollTop = 2600 - 2000 + 20");

  // Ảnh ở vùng cũ nạp xong không được kéo xuống đáy
  box.scrollHeight = 2750;
  triggerResize(box);
  assert.equal(box.scrollTop, 620, "sau loadMoreHistory, ảnh nạp muộn không được kéo tụt về đáy");

  // Thử nhảy tới tin trích dẫn / tìm kiếm từ trạng thái đang bám cuối
  hook.scrollToBottom({ instant: true });
  assert.equal(hook.distanceFromBottom(box), 0);
  hook.openChatSearch();
  const sIn = getEl("chat-search-in");
  sIn.value = "Tin nhắn mẫu số 1";
  hook.S.chatSearch.q = "Tin nhắn mẫu số 1";
  hook.runChatSearch();

  // Nhảy xong rồi ảnh nạp thêm -> không được kéo giật lại xuống đáy
  box.scrollHeight = 2950;
  triggerResize(box);
  assert.notEqual(hook.distanceFromBottom(box), 0, "sau khi nhảy tới kết quả tìm kiếm, ảnh nạp muộn không được kéo lại xuống đáy");
});

test("6. Hợp đồng CSS trong static/zalo/app.css: đồng nhất overflow-anchor: none và giữ khung sticker-loading 8rem", () => {
  assert.match(cssSrc, /\.msgs\s*\{[^}]*overflow-anchor:\s*none;/);
  assert.match(cssSrc, /\.msgs\s*\{[^}]*overscroll-behavior-y:\s*contain;/);
  assert.match(cssSrc, /\.sticker-msg\.sticker-loading\s*\{[^}]*min-height:\s*8rem;/);
  assert.match(cssSrc, /\.bub\s+img\.photo\s*\{[^}]*height:\s*auto;/);
});

test("7. Ảnh chụp màn hình (1290x2796, convertible=jxl) lỗi giải mã + HEAD 200 lặp: KHÔNG được bật/tắt .media-retry vô hạn, giữ nguyên <img>", async () => {
  let probeCount = 0;
  const sb = createWebKitSandbox(async (url, init) => {
    if (String(url).includes("/api/file/view") && init && init.method === "HEAD") {
      probeCount += 1;
      return {
        ok: true,
        status: 200,
        headers: { get: (k) => (String(k).toLowerCase() === "content-type" ? "image/jpg" : "") },
        json: async () => ({}),
      };
    }
    return { ok: true, status: 200, headers: { get: () => "" }, json: async () => ({ files: [], reactions: {} }) };
  });

  const { hook, getEl } = sb;
  hook.S.uid = "me-1";
  hook.S.cur = { id: "g-demo", type: "group", name: "Nhóm Ảnh" };

  const m = hook.normMsg({
    id: "m-jxl-demo",
    kind: "photo",
    sender_id: "u2",
    sender_name: "Long",
    time: 2028,
    file_url: "https://photo-stal-16.zdn.vn/gr/jpg/demo/sample.jpg",
    thumb_url: "https://photo-stal-16.zdn.vn/gr/jpg/demo/sample.jpg",
    raw: {
      msgType: "chat.photo",
      content: {
        params: JSON.stringify({ width: 1290, height: 2796, convertible: "jxl" }),
      },
    },
  }, hook.S.cur);
  hook.S.msgs = [m];
  hook.renderMsgs();

  const box = getEl("msgs");
  const img = box.querySelector("img.photo");
  assert.ok(img, "phải dựng <img> cho tin ảnh");

  // Theo dõi số lần .media-retry đổi trạng thái có/không (dao động chiều cao ~36px)
  let noticeStateChanges = 0;
  let hadNotice = Boolean(box.querySelector("div.media-retry"));
  const trackNotice = () => {
    const hasNow = Boolean(box.querySelector("div.media-retry"));
    if (hasNow !== hadNotice) {
      noticeStateChanges += 1;
      hadNotice = hasNow;
    }
  };

  // Giả lập WebKit bắn error mỗi lần đổi src khi ảnh giải mã hỏng (8 vòng liên tiếp)
  for (let i = 0; i < 8; i++) {
    img.dispatchEvent({ type: "error", bubbles: false });
    trackNotice();
    await new Promise((r) => setImmediate(r));
    trackNotice();
  }

  assert.equal(box.querySelector("img.photo"), img, "phải giữ nguyên cùng một DOM node <img>, không dựng lại");
  assert.ok(
    probeCount <= 1,
    `HEAD probe không được lặp vô hạn khi ảnh vẫn lỗi giải mã (đã gọi ${probeCount} lần)`
  );
  assert.ok(
    noticeStateChanges <= 3,
    `.media-retry không được bật/tắt lặp lại gây giật chiều cao (đổi trạng thái ${noticeStateChanges} lần)`
  );
  assert.ok(box.querySelector("div.media-retry"), "sau khi hết lượt tự probe phải giữ thanh .media-retry ổn định");

  // Bấm nút 'Thử lại' thủ công -> cho phép probe/tải lại thêm đúng 1 lượt
  const beforeManualProbe = probeCount;
  const retryBtn = box.querySelector("button.media-retry-btn");
  assert.ok(retryBtn, "phải có nút Thử lại");
  retryBtn.click();
  img.dispatchEvent({ type: "error", bubbles: false });
  await new Promise((r) => setImmediate(r));
  assert.ok(probeCount <= beforeManualProbe + 1, "bấm Thử lại thủ công cũng không được mở lại vòng lặp vô hạn");
});

test("8. Giữ chỗ kích thước theo metadata params.width/height cho ảnh (1290x2796) và video (1920x1080)", () => {
  const sb = createWebKitSandbox();
  const { hook } = sb;
  hook.S.uid = "me-1";
  hook.S.cur = { id: "g-demo", type: "group", name: "Nhóm Media" };

  assert.equal(typeof hook.mediaBoxSize, "function", "phải xuất mediaBoxSize");

  const photoMsg = hook.normMsg({
    id: "m-photo-dim",
    kind: "photo",
    file_url: "https://photo-stal-16.zdn.vn/gr/jpg/demo/sample.jpg",
    thumb_url: "https://photo-stal-16.zdn.vn/gr/jpg/demo/sample.jpg",
    raw: {
      msgType: "chat.photo",
      content: {
        params: JSON.stringify({ width: 1290, height: 2796, convertible: "jxl" }),
      },
    },
  }, hook.S.cur);

  const sz = hook.mediaBoxSize(photoMsg, 340, 340);
  assert.deepEqual({ ...sz }, { width: 157, height: 340, naturalWidth: 1290, naturalHeight: 2796 });

  const photoEl = hook.bubbleBody(photoMsg);
  const img = photoEl.querySelector("img.photo");
  assert.ok(img, "bubbleBody phải tạo img.photo");
  assert.equal(img.getAttribute("width"), "157");
  assert.equal(img.getAttribute("height"), "340");
  assert.match(String(img.style.cssText || ""), /aspect-ratio:\s*157\s*\/\s*340/);

  const videoMsg = hook.normMsg({
    id: "m-vid-dim",
    kind: "video",
    file_url: "https://video-stal.dlmd.me/v.mp4",
    raw: {
      msgType: "chat.video.msg",
      content: {
        params: JSON.stringify({ width: 1920, height: 1080 }),
      },
    },
  }, hook.S.cur);

  const vidEl = hook.bubbleBody(videoMsg);
  const vid = vidEl.querySelector("video.vid");
  assert.ok(vid, "bubbleBody phải tạo video.vid");
  assert.match(String(vid.style.cssText || ""), /aspect-ratio:\s*416\s*\/\s*234/);
});

test("9. Hợp đồng Rust src/rest/file_inbox.rs: chuẩn hoá MIME image/jpg -> image/jpeg cho WebKit nosniff và cân bằng ngoặc", () => {
  const fileInboxRs = fs.readFileSync(path.join(ROOT, "src", "rest", "file_inbox.rs"), "utf8");
  assert.match(fileInboxRs, /fn\s+canonical_media_mime\b/);
  assert.match(fileInboxRs, /"image\/jpg"[\s\S]*?"image\/jpeg"/);
  assert.match(fileInboxRs, /image_size::format/);
  assert.match(fileInboxRs, /"image\/svg\+xml"/);

  // Phải gọi canonical_media_mime ở cả nhánh local và nhánh fetched trong view()
  const callMatches = fileInboxRs.match(/canonical_media_mime\s*\(/g) || [];
  assert.ok(callMatches.length >= 4, `expected >=4 occurrences (fn + 2 call sites + tests), got ${callMatches.length}`);
  assert.match(fileInboxRs, /fn\s+canonical_media_mime_normalizes_nonstandard_image_jpg_for_webkit\s*\(/);

  // Kiểm tra cân bằng ngoặc nhọn ngoài chuỗi & comment
  let depth = 0;
  let i = 0;
  while (i < fileInboxRs.length) {
    if (fileInboxRs[i] === "/" && fileInboxRs[i + 1] === "/") {
      while (i < fileInboxRs.length && fileInboxRs[i] !== "\n") i += 1;
      continue;
    }
    if (fileInboxRs[i] === '"') {
      i += 1;
      while (i < fileInboxRs.length) {
        if (fileInboxRs[i] === "\\") i += 2;
        else if (fileInboxRs[i] === '"') { i += 1; break; }
        else i += 1;
      }
      continue;
    }
    if (fileInboxRs[i] === "{") depth += 1;
    else if (fileInboxRs[i] === "}") depth -= 1;
    assert.ok(depth >= 0, "Dư dấu '}' trong src/rest/file_inbox.rs");
    i += 1;
  }
  assert.equal(depth, 0, `Thiếu dấu '}' trong src/rest/file_inbox.rs (depth=${depth})`);
});
