"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");

const flushMicrotasks = () => new Promise((resolve) => setImmediate(resolve));

function createMockDom() {
  const elements = new Map();

  function makeText(v) {
    return {
      nodeType: 3,
      nodeValue: String(v ?? ""),
      parentNode: null,
      parentElement: null,
      get textContent() { return this.nodeValue; },
      set textContent(val) { this.nodeValue = String(val ?? ""); },
      cloneNode() { return makeText(this.nodeValue); },
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
        }
        this.parentNode = null;
        this.parentElement = null;
      },
    };
  }

  function attachChild(parent, child) {
    if (!child) return;
    if (child.nodeType === 11) {
      const items = [...child.children];
      child.children.length = 0;
      for (const gc of items) attachChild(parent, gc);
      return;
    }
    if (child.parentNode && Array.isArray(child.parentNode.children)) {
      const idx = child.parentNode.children.indexOf(child);
      if (idx >= 0) child.parentNode.children.splice(idx, 1);
    }
    if (typeof child === "object") {
      child.parentNode = parent;
      child.parentElement = parent;
    }
    parent.children.push(child);
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    if (id) attrs.id = id;
    const classes = new Set();
    const listeners = {};
    const children = [];

    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children,
      listeners,
      parentElement: null,
      parentNode: null,
      isContentEditable: id === "msg-in",
      value: "",
      checked: false,
      disabled: false,
      selected: false,
      open: false,
      get childNodes() { return children; },
      get firstChild() { return children[0] || null; },
      classList: {
        add(...xs) {
          for (const x of xs) if (x) classes.add(x);
          attrs.class = Array.from(classes).join(" ");
        },
        remove(...xs) {
          for (const x of xs) classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
        },
        toggle(x, f) {
          if (f === undefined) {
            if (classes.has(x)) classes.delete(x);
            else classes.add(x);
          } else if (f) {
            classes.add(x);
          } else {
            classes.delete(x);
          }
          attrs.class = Array.from(classes).join(" ");
        },
        contains(x) { return classes.has(x); },
        forEach(fn) { classes.forEach((c) => fn(c)); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) {
        if (v) attrs.hidden = "";
        else delete attrs.hidden;
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") el.id = s;
        else if (k === "class") el.className = s;
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
      },
      addEventListener(t, fn, opts) {
        (listeners[t] = listeners[t] || []).push({ fn, once: Boolean(opts && opts.once) });
      },
      removeEventListener(t, fn) {
        listeners[t] = (listeners[t] || []).filter((x) => x.fn !== fn);
      },
      dispatchEvent(e) {
        const evt = {
          type: e.type,
          target: e.target || el,
          currentTarget: el,
          defaultPrevented: false,
          propagationStopped: false,
          preventDefault() { evt.defaultPrevented = true; },
          stopPropagation() { evt.propagationStopped = true; },
          ...e,
        };
        const list = [...(listeners[evt.type] || [])];
        for (const entry of list) {
          if (entry.once) listeners[evt.type] = (listeners[evt.type] || []).filter((x) => x !== entry);
          entry.fn.call(el, evt);
        }
        return evt;
      },
      click(extra = {}) {
        return el.dispatchEvent({ type: "click", target: el, ...extra });
      },
      appendChild(c) { attachChild(el, c); return c; },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          const items = [...c.children];
          c.children.length = 0;
          for (const gc of items) el.insertBefore(gc, ref);
          return c;
        }
        if (c.parentNode && Array.isArray(c.parentNode.children)) {
          const oldIdx = c.parentNode.children.indexOf(c);
          if (oldIdx >= 0) c.parentNode.children.splice(oldIdx, 1);
        }
        if (typeof c === "object") {
          c.parentNode = el;
          c.parentElement = el;
        }
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, c);
        else children.push(c);
        return c;
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
          attachChild(el, c.nodeType ? c : makeText(c));
        }
      },
      prepend(...cs) {
        const items = cs.flat().filter((c) => c != null && c !== false);
        for (let i = items.length - 1; i >= 0; i--) {
          const c = items[i];
          const node = c.nodeType ? c : makeText(c);
          if (node.nodeType === 11) {
            const fragKids = [...node.children];
            node.children.length = 0;
            for (let j = fragKids.length - 1; j >= 0; j--) {
              const fk = fragKids[j];
              fk.parentNode = el;
              fk.parentElement = el;
              children.unshift(fk);
            }
          } else {
            node.parentNode = el;
            node.parentElement = el;
            children.unshift(node);
          }
        }
      },
      replaceChildren(...cs) {
        for (const ch of children) {
          if (ch && typeof ch === "object") {
            ch.parentNode = null;
            ch.parentElement = null;
          }
        }
        children.length = 0;
        el.append(...cs);
      },
      cloneNode(deep) {
        const cp = makeEl("", tag);
        for (const [k, v] of Object.entries(attrs)) cp.setAttribute(k, v);
        Object.assign(cp.dataset, el.dataset);
        Object.assign(cp.style, el.style);
        if (deep) {
          for (const c of children) {
            cp.appendChild(c.cloneNode ? c.cloneNode(true) : makeText(c.textContent || ""));
          }
        }
        return cp;
      },
      after() {},
      replaceWith() {},
      remove() {
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      focus() {},
      blur() {},
      scrollIntoView() {},
      closest(sel) { return sel === ".msg" || sel === "div" ? el : null; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && (c === target || (c.contains && c.contains(target))));
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const parts = String(sel || "").trim().split(/\s+/).filter(Boolean);
        if (!parts.length) return [];
        function matchSimple(node, simple) {
          if (simple.startsWith("#")) return node.id === simple.slice(1);
          const segs = simple.split(".");
          const tagFilter = segs[0] ? segs[0].toUpperCase() : "";
          const clsFilter = segs.slice(1).filter(Boolean);
          return (!tagFilter || node.tagName === tagFilter) && clsFilter.every((cls) => node.classList && node.classList.contains(cls));
        }
        function collect(rootNode, simple) {
          const out = [];
          function walk(node) {
            for (const c of node.children || []) {
              if (!c || c.nodeType !== 1) continue;
              if (matchSimple(c, simple)) out.push(c);
              walk(c);
            }
          }
          walk(rootNode);
          return out;
        }
        let current = [el];
        for (const p of parts) {
          const next = [];
          for (const node of current) {
            for (const m of collect(node, p)) {
              if (!next.includes(m)) next.push(m);
            }
          }
          current = next;
        }
        return current;
      },
      get textContent() { return children.map((c) => c.textContent || "").join(""); },
      set textContent(v) {
        for (const ch of children) {
          if (ch && typeof ch === "object") {
            ch.parentNode = null;
            ch.parentElement = null;
          }
        }
        children.length = 0;
        const s = String(v ?? "");
        if (s !== "") {
          const tn = makeText(s);
          tn.parentNode = el;
          tn.parentElement = el;
          children.push(tn);
        }
      },
      get innerHTML() { return attrs._innerHTML || ""; },
      set innerHTML(v) { attrs._innerHTML = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };

    for (const k of ["src", "href", "poster", "preload", "alt", "loading", "download", "target", "rel", "type", "name", "color"]) {
      Object.defineProperty(el, k, {
        get() { return attrs[k]; },
        set(v) { attrs[k] = String(v); },
        enumerable: true,
        configurable: true,
      });
    }
    for (const k of ["controls", "playsinline", "muted"]) {
      Object.defineProperty(el, k, {
        get() { return Object.prototype.hasOwnProperty.call(attrs, k) ? true : undefined; },
        set(v) { if (v) attrs[k] = ""; else delete attrs[k]; },
        enumerable: true,
        configurable: true,
      });
    }
    return el;
  }

  const body = makeEl("body", "body");
  const getEl = (id) => {
    const key = String(id);
    if (!elements.has(key)) {
      const el = makeEl(key);
      const p1 = makeEl("", "div");
      const p2 = makeEl("", "div");
      p2.parentNode = body;
      p2.parentElement = body;
      p1.parentNode = p2;
      p1.parentElement = p2;
      el.parentNode = p1;
      el.parentElement = p1;
      elements.set(key, el);
    }
    return elements.get(key);
  };

  const document = {
    getElementById: (id) => getEl(String(id)),
    querySelector: (sel) => getEl(sel.replace(/^[#.]/, "")),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => makeText(t),
    addEventListener() {},
    removeEventListener() {},
    body,
    activeElement: { tagName: "BODY" },
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl };
}

function createSandbox(t, opts = {}) {
  const { document, getEl } = createMockDom();
  let hookData = null;

  const activeTimers = new Map();
  let nextTimerId = 1;
  function wrappedSetTimeout(fn, delay, ...args) {
    const id = nextTimerId++;
    const handle = setTimeout(() => {
      activeTimers.delete(id);
      fn(...args);
    }, delay);
    if (handle && typeof handle.unref === "function") handle.unref();
    activeTimers.set(id, handle);
    return id;
  }
  function wrappedClearTimeout(id) {
    const handle = activeTimers.get(id);
    if (handle !== undefined) {
      clearTimeout(handle);
      activeTimers.delete(id);
    }
  }
  function cleanup() {
    for (const handle of activeTimers.values()) clearTimeout(handle);
    activeTimers.clear();
  }
  if (t && typeof t.after === "function") t.after(cleanup);

  class FakeFormData {
    constructor() { this.entries = []; }
    append(key, val, filename) { this.entries.push({ key, val, filename }); }
    get(key) {
      const item = this.entries.find((e) => e.key === key);
      return item ? item.val : null;
    }
    getAll(key) {
      return this.entries.filter((e) => e.key === key).map((e) => e.val);
    }
  }

  class FakeFile {
    constructor(bits, name, fileOpts = {}) {
      this.bits = bits;
      this.name = name;
      this.type = fileOpts.type || "";
    }
  }

  class FakeImage {
    constructor() {
      this.naturalWidth = 320;
      this.naturalHeight = 240;
      this._src = "";
      this.onload = null;
      this.onerror = null;
    }
    get src() { return this._src; }
    set src(v) {
      this._src = v;
      queueMicrotask(() => { if (this.onload) this.onload(); });
    }
  }

  const lsStore = new Map();
  const localStorage = {
    getItem: (k) => (lsStore.has(String(k)) ? lsStore.get(String(k)) : null),
    setItem: (k, v) => { lsStore.set(String(k), String(v)); },
    removeItem: (k) => { lsStore.delete(String(k)); },
    clear: () => { lsStore.clear(); },
  };

  const userFetch = opts.fetch;
  const fetchHandler = async (url, init) => {
    const u = String(url);
    if (u.includes("/api/app/status") || u.includes("/api/status") || u.includes("/api/privacy/status")) {
      return Promise.reject(new Error("skip boot status"));
    }
    if (userFetch) return userFetch(url, init);
    return { ok: true, status: 200, json: async () => ({ ok: true }), text: async () => "{}" };
  };

  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, WeakMap, RegExp, Number, String, Boolean,
    Promise, Error, TypeError, parseInt, parseFloat, isNaN, isFinite, encodeURIComponent, decodeURIComponent,
    setTimeout: wrappedSetTimeout,
    clearTimeout: wrappedClearTimeout,
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
    addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document, window: null, Image: FakeImage, AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: FakeFormData, File: FakeFile, Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: (f) => "blob:mock-" + (f && f.name ? f.name : "obj"),
      revokeObjectURL: () => {},
    }),
    history: { replaceState() {} },
    fetch: fetchHandler,
    localStorage,
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", hash: "" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {}, close() {}, confirm: () => true, alert() {}, prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(appSrc, sandbox);
  return { sandbox, hook: hookData, document, getEl, cleanup };
}

test("1. Text send network failure preserves composer text, S.mentions, #btn-send, shows #chat-notice and #toast, and succeeds on retry", async (t) => {
  let sendCalls = 0;
  let failNetwork = true;
  const { hook, document, getEl } = createSandbox(t, {
    fetch: async (url) => {
      if (/\/api\/thread\/[^/]+\/send(\?|$)/.test(String(url))) {
        sendCalls += 1;
        if (failNetwork) throw new TypeError("Failed to fetch");
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-text-ok", text: "Hello @An!", ts: 1000, sender_id: "u1" } }),
        };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm W1" };

  const msgIn = getEl("msg-in");
  msgIn.replaceChildren(
    document.createTextNode("Hello "),
    hook.createMentionTag("u2", "An"),
    document.createTextNode("!")
  );
  hook.S.mentions = [{ uid: "u2", name: "An" }];
  msgIn.dispatchEvent({ type: "input" });
  assert.equal(getEl("btn-send").hidden, false);

  await assert.doesNotReject(() => hook.sendText());

  assert.equal(sendCalls, 1);
  assert.equal(msgIn.textContent, "Hello @An!");
  assert.equal(hook.S.mentions.length, 1);
  assert.equal(hook.S.mentions[0].uid, "u2");
  assert.equal(hook.S.mentions[0].name, "An");
  assert.equal(getEl("btn-send").hidden, false);

  const notice = getEl("chat-notice");
  assert.equal(notice.hidden, false);
  assert.ok(notice.textContent.trim().length > 0, "#chat-notice must show error text");

  const toast = getEl("toast");
  assert.equal(toast.hidden, false);
  assert.ok(toast.textContent.trim().length > 0, "#toast must show error text");

  // Network recovers -> retry succeeds and clears composer
  failNetwork = false;
  await hook.sendText();

  assert.equal(sendCalls, 2);
  assert.equal(msgIn.textContent, "");
  assert.equal(hook.S.mentions.length, 0);
  assert.equal(notice.hidden, true);
});

test("2. Text send HTTP 502 with empty JSON {} preserves composer, shows #toast and #chat-notice, and succeeds on retry", async (t) => {
  let sendCalls = 0;
  let fail502 = true;
  const { hook, getEl } = createSandbox(t, {
    fetch: async (url) => {
      if (/\/api\/thread\/[^/]+\/send(\?|$)/.test(String(url))) {
        sendCalls += 1;
        if (fail502) {
          return {
            ok: false,
            status: 502,
            json: async () => ({}),
          };
        }
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-502-ok", text: "Tin nhắn thử 502", ts: 1001, sender_id: "u1" } }),
        };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const msgIn = getEl("msg-in");
  msgIn.textContent = "Tin nhắn thử 502";
  msgIn.dispatchEvent({ type: "input" });

  await assert.doesNotReject(() => hook.sendText());

  assert.equal(sendCalls, 1);
  assert.equal(msgIn.textContent, "Tin nhắn thử 502");
  assert.equal(getEl("btn-send").hidden, false);

  const notice = getEl("chat-notice");
  assert.equal(notice.hidden, false);
  assert.ok(notice.textContent.trim().length > 0, "#chat-notice must show error text");

  const toast = getEl("toast");
  assert.equal(toast.hidden, false);
  assert.ok(toast.textContent.trim().length > 0, "#toast must show error text");

  fail502 = false;
  await hook.sendText();

  assert.equal(sendCalls, 2);
  assert.equal(msgIn.textContent, "");
  assert.equal(notice.hidden, true);
});

test("3. Reply send (S.replyTo set) network failure preserves composer text and S.replyTo, shows #toast + #chat-notice, and succeeds on retry", async (t) => {
  let quoteCalls = 0;
  let failNetwork = true;
  const { hook, getEl } = createSandbox(t, {
    fetch: async (url) => {
      const u = String(url);
      if (u.includes("/api/svc/quote_message")) {
        quoteCalls += 1;
        if (failNetwork) throw new TypeError("Failed to fetch");
        return { ok: true, status: 200, json: async () => ({ ok: true }) };
      }
      if (u.includes("/history") || u.includes("/files") || u.includes("/reactions")) {
        return { ok: true, status: 200, json: async () => ({ messages: [], files: [], reactions: {} }) };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const replyMsg = {
    id: "m-orig",
    sender_id: "u2",
    sender_name: "Bình",
    text: "Câu hỏi gốc",
    raw: { msgId: "m-orig", uidFrom: "u2", cliMsgId: "cli-orig", ts: 1000, msgType: "webchat", content: "Câu hỏi gốc" },
  };
  hook.setReply(replyMsg);
  const msgIn = getEl("msg-in");
  msgIn.textContent = "Trả lời khi mất mạng";
  msgIn.dispatchEvent({ type: "input" });

  await assert.doesNotReject(() => hook.sendText());

  assert.equal(quoteCalls, 1);
  assert.equal(msgIn.textContent, "Trả lời khi mất mạng");
  assert.equal(hook.S.replyTo, replyMsg);
  assert.equal(getEl("reply-bar").hidden, false);

  const notice = getEl("chat-notice");
  assert.equal(notice.hidden, false);
  assert.ok(notice.textContent.trim().length > 0);

  const toast = getEl("toast");
  assert.equal(toast.hidden, false);
  assert.ok(toast.textContent.trim().length > 0);

  failNetwork = false;
  await hook.sendText();

  assert.equal(quoteCalls, 2);
  assert.equal(msgIn.textContent, "");
  assert.equal(hook.S.replyTo, null);
  assert.equal(getEl("reply-bar").hidden, true);
  assert.equal(notice.hidden, true);
});

test("4. Single photo + caption network failure keeps file in S.pending, keeps caption in #msg-in, replaces 'Đang gửi...' toast with error, shows #chat-notice, and succeeds on retry", async (t) => {
  let sendfileCalls = 0;
  let failNetwork = true;
  const { sandbox, hook, getEl } = createSandbox(t, {
    fetch: async (url) => {
      if (/\/api\/thread\/[^/]+\/sendfile(\?|$)/.test(String(url))) {
        sendfileCalls += 1;
        if (failNetwork) throw new TypeError("Failed to fetch");
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-photo-1", kind: "photo", file_name: "anh.png" } }),
        };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const photo = new sandbox.File(["png-bytes"], "anh.png", { type: "image/png" });
  hook.S.pending = [photo];
  hook.renderTray();

  const msgIn = getEl("msg-in");
  msgIn.textContent = "Chú thích ảnh đơn";
  msgIn.dispatchEvent({ type: "input" });

  await assert.doesNotReject(() => hook.sendText());

  assert.equal(sendfileCalls, 1);
  assert.equal(hook.S.pending.length, 1);
  assert.equal(hook.S.pending[0], photo);
  assert.equal(msgIn.textContent, "Chú thích ảnh đơn");

  const toast = getEl("toast");
  assert.equal(toast.hidden, false, "#toast must be visible with error");
  assert.equal(toast.textContent.includes("Đang gửi"), false, "#toast must not stay stuck on 'Đang gửi...'");
  assert.ok(toast.textContent.trim().length > 0);

  const notice = getEl("chat-notice");
  assert.equal(notice.hidden, false, "#chat-notice must be visible with error");
  assert.ok(notice.textContent.trim().length > 0);

  failNetwork = false;
  await hook.sendText();

  assert.equal(sendfileCalls, 2);
  assert.equal(hook.S.pending.length, 0);
  assert.equal(msgIn.textContent, "");
  assert.equal(notice.hidden, true);
});

test("5. Multi-file [a.png, b.png] + caption network drop on file 1 preserves both files in order + caption, breaks early (1 fetch), replaces progress toast with error, and retries both + caption", async (t) => {
  const sendfileAttempts = [];
  const textSendPayloads = [];
  let failNetwork = true;
  const { sandbox, hook, getEl } = createSandbox(t, {
    fetch: async (url, init) => {
      const u = String(url);
      if (/\/api\/thread\/[^/]+\/sendfile(\?|$)/.test(u)) {
        const fileEntry = init && init.body && init.body.entries ? init.body.entries.find((e) => e.key === "file") : null;
        sendfileAttempts.push(fileEntry ? (fileEntry.filename || (fileEntry.val && fileEntry.val.name)) : "unknown");
        if (failNetwork) throw new TypeError("Failed to fetch");
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-f-" + sendfileAttempts.length, kind: "photo" } }),
        };
      }
      if (/\/api\/thread\/[^/]+\/send(\?|$)/.test(u)) {
        textSendPayloads.push(init && init.body ? JSON.parse(init.body) : null);
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-cap-ok", text: "Album hai ảnh" } }),
        };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const fileA = new sandbox.File(["a"], "a.png", { type: "image/png" });
  const fileB = new sandbox.File(["b"], "b.png", { type: "image/png" });
  hook.S.pending = [fileA, fileB];
  hook.renderTray();

  const msgIn = getEl("msg-in");
  msgIn.textContent = "Album hai ảnh";
  msgIn.dispatchEvent({ type: "input" });

  await assert.doesNotReject(() => hook.sendText());

  assert.deepEqual(sendfileAttempts, ["a.png"], "must break early on network drop after 1st /sendfile attempt");
  assert.equal(hook.S.pending.length, 2);
  assert.equal(hook.S.pending[0], fileA);
  assert.equal(hook.S.pending[1], fileB);
  assert.equal(msgIn.textContent, "Album hai ảnh");

  const toast = getEl("toast");
  assert.equal(toast.hidden, false);
  assert.equal(toast.textContent.includes("Đang gửi"), false, "#toast must replace 'Đang gửi 1/2: a.png' with error");
  assert.ok(toast.textContent.trim().length > 0);

  const notice = getEl("chat-notice");
  assert.equal(notice.hidden, false);
  assert.ok(notice.textContent.trim().length > 0);

  // Retry sends both files + caption
  failNetwork = false;
  await hook.sendText();

  assert.deepEqual(sendfileAttempts, ["a.png", "a.png", "b.png"]);
  assert.equal(textSendPayloads.length, 1);
  assert.equal(textSendPayloads[0].message, "Album hai ảnh");
  assert.equal(hook.S.pending.length, 0);
  assert.equal(msgIn.textContent, "");
  assert.equal(notice.hidden, true);
});

test("6. Multi-file [a.png, b.png] partial HTTP failure (a.png 200 ok, b.png 500) keeps only b.png in S.pending, reports 1/2 in #toast and #chat-notice, and retry sends only b.png", async (t) => {
  const sendfileAttempts = [];
  let failSecondFile = true;
  const { sandbox, hook, getEl } = createSandbox(t, {
    fetch: async (url, init) => {
      if (/\/api\/thread\/[^/]+\/sendfile(\?|$)/.test(String(url))) {
        const fileEntry = init && init.body && init.body.entries ? init.body.entries.find((e) => e.key === "file") : null;
        const fname = fileEntry ? (fileEntry.filename || (fileEntry.val && fileEntry.val.name)) : "unknown";
        sendfileAttempts.push(fname);
        if (fname === "b.png" && failSecondFile) {
          return {
            ok: false,
            status: 500,
            json: async () => ({ error: "server_err" }),
          };
        }
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-" + fname, kind: "photo", file_name: fname } }),
        };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const fileA = new sandbox.File(["a"], "a.png", { type: "image/png" });
  const fileB = new sandbox.File(["b"], "b.png", { type: "image/png" });
  hook.S.pending = [fileA, fileB];
  hook.renderTray();
  getEl("msg-in").dispatchEvent({ type: "input" });

  await assert.doesNotReject(() => hook.sendText());

  assert.deepEqual(sendfileAttempts, ["a.png", "b.png"]);
  assert.equal(hook.S.pending.length, 1, "only failed file b.png should remain in S.pending");
  assert.equal(hook.S.pending[0], fileB);

  const toast = getEl("toast");
  assert.equal(toast.hidden, false);
  assert.match(toast.textContent, /1\s*\/\s*2/);

  const notice = getEl("chat-notice");
  assert.equal(notice.hidden, false);
  assert.match(notice.textContent, /1\s*\/\s*2/);

  // Retry sends only b.png
  failSecondFile = false;
  await hook.sendText();

  assert.deepEqual(sendfileAttempts, ["a.png", "b.png", "b.png"]);
  assert.equal(hook.S.pending.length, 0);
  assert.equal(notice.hidden, true);
});

test("7. Text send failure while typing new text merges draft before newly typed content and keeps both mentions", async (t) => {
  let sendCalls = 0;
  let rejectPending = null;
  let holdFirst = true;

  const { hook, document, getEl } = createSandbox(t, {
    fetch: async (url) => {
      if (/\/api\/thread\/[^/]+\/send(\?|$)/.test(String(url))) {
        sendCalls += 1;
        if (holdFirst) {
          holdFirst = false;
          return new Promise((_resolve, reject) => {
            rejectPending = reject;
          });
        }
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-merged-ok", text: "Tin cũ @An\nTin mới @Bình", ts: 1002, sender_id: "u1" } }),
        };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm W1" };

  const msgIn = getEl("msg-in");
  msgIn.replaceChildren(
    document.createTextNode("Tin cũ "),
    hook.createMentionTag("u2", "An")
  );
  hook.S.mentions = [{ uid: "u2", name: "An" }];
  msgIn.dispatchEvent({ type: "input" });

  const sendPromise = hook.sendText();
  await flushMicrotasks();

  assert.equal(msgIn.textContent, "");
  assert.equal(typeof rejectPending, "function");

  // User types a follow-up message while network request is in flight
  msgIn.replaceChildren(
    document.createTextNode("Tin mới "),
    hook.createMentionTag("u3", "Bình")
  );
  hook.S.mentions = [{ uid: "u3", name: "Bình" }];
  msgIn.dispatchEvent({ type: "input" });

  rejectPending(new TypeError("Failed to fetch"));
  await assert.doesNotReject(() => sendPromise);

  assert.equal(sendCalls, 1);
  assert.equal(msgIn.textContent, "Tin cũ @An\nTin mới @Bình");
  const uids = Array.from(hook.S.mentions, (m) => m.uid).sort();
  assert.deepEqual(uids, ["u2", "u3"]);
  assert.equal(getEl("btn-send").hidden, false);
  assert.equal(getEl("chat-notice").hidden, false);
  assert.equal(getEl("toast").hidden, false);

  await hook.sendText();
  assert.equal(sendCalls, 2);
  assert.equal(msgIn.textContent, "");
  assert.equal(hook.S.mentions.length, 0);
});

test("8. File + caption send failure while typing new text and attaching another file keeps old caption, new text, and pending order", async (t) => {
  let sendfileCalls = 0;
  let rejectPending = null;

  const { sandbox, hook, getEl } = createSandbox(t, {
    fetch: async (url) => {
      if (/\/api\/thread\/[^/]+\/sendfile(\?|$)/.test(String(url))) {
        sendfileCalls += 1;
        return new Promise((_resolve, reject) => {
          rejectPending = reject;
        });
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const photoA = new sandbox.File(["a"], "a.png", { type: "image/png" });
  const photoB = new sandbox.File(["b"], "b.png", { type: "image/png" });
  hook.S.pending = [photoA];
  hook.renderTray();

  const msgIn = getEl("msg-in");
  msgIn.textContent = "Chú thích cũ";
  msgIn.dispatchEvent({ type: "input" });

  const sendPromise = hook.sendText();
  await flushMicrotasks();

  assert.equal(msgIn.textContent, "");
  assert.equal(typeof rejectPending, "function");

  // User types new text and adds another file while waiting for network
  msgIn.textContent = "Nội dung mới";
  msgIn.dispatchEvent({ type: "input" });
  hook.S.pending.push(photoB);

  rejectPending(new TypeError("Failed to fetch"));
  await assert.doesNotReject(() => sendPromise);

  assert.equal(sendfileCalls, 1);
  assert.equal(hook.S.pending.length, 2);
  assert.equal(hook.S.pending[0], photoA);
  assert.equal(hook.S.pending[1], photoB);
  assert.equal(msgIn.textContent, "Chú thích cũ\nNội dung mới");
  assert.equal(getEl("btn-send").hidden, false);
  assert.equal(getEl("toast").textContent.includes("Đang gửi"), false);
  assert.equal(getEl("chat-notice").hidden, false);
});

test("9. Multi-file upload succeeds but separate caption send fails while typing new text merges old caption with newly typed text", async (t) => {
  let rejectCaption = null;

  const { sandbox, hook, getEl } = createSandbox(t, {
    fetch: async (url, init) => {
      const u = String(url);
      if (/\/api\/thread\/[^/]+\/sendfile(\?|$)/.test(u)) {
        const fileEntry = init && init.body && init.body.entries ? init.body.entries.find((e) => e.key === "file") : null;
        const fname = fileEntry ? (fileEntry.filename || (fileEntry.val && fileEntry.val.name)) : "f";
        return {
          ok: true,
          status: 200,
          json: async () => ({ message: { id: "m-" + fname, kind: "photo", file_name: fname } }),
        };
      }
      if (/\/api\/thread\/[^/]+\/send(\?|$)/.test(u)) {
        return new Promise((_resolve, reject) => {
          rejectCaption = reject;
        });
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const fileA = new sandbox.File(["a"], "a.png", { type: "image/png" });
  const fileB = new sandbox.File(["b"], "b.png", { type: "image/png" });
  hook.S.pending = [fileA, fileB];
  hook.renderTray();

  const msgIn = getEl("msg-in");
  msgIn.textContent = "Chú thích album";
  msgIn.dispatchEvent({ type: "input" });

  const sendPromise = hook.sendText();
  // Wait for both /sendfile requests to resolve and /send for caption to start
  for (let i = 0; i < 6 && typeof rejectCaption !== "function"; i++) {
    await flushMicrotasks();
  }
  assert.equal(typeof rejectCaption, "function");

  msgIn.textContent = "Đang gõ tiếp";
  msgIn.dispatchEvent({ type: "input" });

  rejectCaption(new TypeError("Failed to fetch"));
  await assert.doesNotReject(() => sendPromise);

  assert.equal(msgIn.textContent, "Chú thích album\nĐang gõ tiếp");
  assert.equal(getEl("toast").hidden, false);
  assert.equal(getEl("chat-notice").hidden, false);
});

test("10. Text partial remaining failure while typing new text merges remaining before newly typed text", async (t) => {
  let resolvePartial = null;

  const { hook, getEl } = createSandbox(t, {
    fetch: async (url) => {
      if (/\/api\/thread\/[^/]+\/send(\?|$)/.test(String(url))) {
        return new Promise((resolve) => {
          resolvePartial = resolve;
        });
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  const msgIn = getEl("msg-in");
  msgIn.textContent = "Đoạn 1 Đoạn 2";
  msgIn.dispatchEvent({ type: "input" });

  const sendPromise = hook.sendText();
  await flushMicrotasks();
  assert.equal(typeof resolvePartial, "function");

  msgIn.textContent = "Đoạn mới";
  msgIn.dispatchEvent({ type: "input" });

  resolvePartial({
    ok: false,
    status: 502,
    json: async () => ({
      error: "timeout",
      partial: true,
      sent: [{ id: "m1", text: "Đoạn 1 " }],
      sent_parts: 1,
      parts: 2,
      remaining: "Đoạn 2",
    }),
  });
  await assert.doesNotReject(() => sendPromise);

  assert.equal(msgIn.textContent, "Đoạn 2\nĐoạn mới");
});

test("11. Shared api/apiForm still reject on network failure while sendText catches network errors and propagates chua_dang_nhap_app", async (t) => {
  let mode = "network";
  const { sandbox, hook, getEl } = createSandbox(t, {
    fetch: async (url) => {
      const u = String(url);
      if (mode === "401" && /\/api\/thread\/[^/]+\/send(\?|$)/.test(u)) {
        return {
          ok: false,
          status: 401,
          json: async () => ({ error: "chua_dang_nhap_app" }),
        };
      }
      throw new TypeError("Failed to fetch");
    },
  });

  await flushMicrotasks();
  hook.S.uid = "u1";
  hook.S.cur = { id: "u2", type: "user", name: "Bình" };

  await assert.rejects(() => hook.api("/api/ping"), /Failed to fetch/);
  await assert.rejects(() => hook.apiForm("/api/upload", new sandbox.FormData()), /Failed to fetch/);

  const msgIn = getEl("msg-in");
  msgIn.textContent = "Tin kiểm tra W1";
  msgIn.dispatchEvent({ type: "input" });

  await assert.doesNotReject(() => hook.sendText());
  assert.equal(msgIn.textContent, "Tin kiểm tra W1");
  assert.equal(getEl("chat-notice").hidden, false);
  assert.ok(getEl("chat-notice").textContent.trim().length > 0);
  assert.equal(getEl("toast").hidden, false);
  assert.ok(getEl("toast").textContent.trim().length > 0);

  mode = "401";
  await assert.rejects(() => hook.sendText(), /chua_dang_nhap_app/);
});
