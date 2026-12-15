"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

function matchesSimpleSelector(el, sel) {
  if (!el || el.nodeType !== 1) return false;
  const s = String(sel || "").trim();
  if (!s) return false;
  if (s.includes(",")) {
    return s.split(",").some((part) => matchesSimpleSelector(el, part));
  }
  let rest = s;
  const tagMatch = rest.match(/^([a-zA-Z0-9_-]+)/);
  if (tagMatch) {
    if (el.tagName !== tagMatch[1].toUpperCase()) return false;
    rest = rest.slice(tagMatch[0].length);
  }
  while (rest.length > 0) {
    if (rest[0] === "#") {
      const m = rest.match(/^#([a-zA-Z0-9_-]+)/);
      if (!m || el.id !== m[1]) return false;
      rest = rest.slice(m[0].length);
    } else if (rest[0] === ".") {
      const m = rest.match(/^\.([a-zA-Z0-9_-]+)/);
      if (!m) return false;
      const cls = String(el.className || "").split(/\s+/).filter(Boolean);
      if (!cls.includes(m[1]) && !el.classList.contains(m[1])) return false;
      rest = rest.slice(m[0].length);
    } else if (rest[0] === "[") {
      const m = rest.match(/^\[([a-zA-Z0-9_-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/);
      if (!m) return false;
      const attr = m[1];
      const expected = m[2] ?? m[3] ?? m[4];
      const actual = el.getAttribute(attr);
      if (expected === undefined) {
        if (actual == null) return false;
      } else if (String(actual ?? "") !== expected) {
        return false;
      }
      rest = rest.slice(m[0].length);
    } else {
      return false;
    }
  }
  return true;
}

function collectMatchingDescendants(root, selector, out = []) {
  for (const ch of root.children || []) {
    if (ch && ch.nodeType === 1) {
      if (matchesSimpleSelector(ch, selector)) out.push(ch);
      collectMatchingDescendants(ch, selector, out);
    }
  }
  return out;
}

function findElementByIdInTree(node, id) {
  if (!node || typeof node !== "object") return null;
  if (node.nodeType === 1 && node.id === id) return node;
  for (const ch of node.children || []) {
    const found = findElementByIdInTree(ch, id);
    if (found) return found;
  }
  return null;
}

function createMockDom() {
  const elements = new Map();
  const docListeners = {};
  const document = {
    activeElement: null,
    listeners: docListeners,
    getElementById(id) {
      const sid = String(id);
      const inBody = findElementByIdInTree(document.body, sid);
      if (inBody) return inBody;
      for (const rootEl of elements.values()) {
        const found = findElementByIdInTree(rootEl, sid);
        if (found) return found;
      }
      return getEl(sid);
    },
    querySelector(sel) {
      return document.querySelectorAll(sel)[0] || makeEl("", "div");
    },
    querySelectorAll(sel) {
      const out = [];
      collectMatchingDescendants(document.documentElement, sel, out);
      collectMatchingDescendants(document.body, sel, out);
      return out;
    },
    createElement: (tag) => makeEl("", tag, 2),
    createDocumentFragment: () => makeEl("", "#fragment", 2),
    createElementNS: (_ns, tag) => makeEl("", tag, 2),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? ""), parentNode: null }),
    addEventListener(t, fn) { (docListeners[t] = docListeners[t] || []).push(fn); },
    removeEventListener(t, fn) { docListeners[t] = (docListeners[t] || []).filter((f) => f !== fn); },
    dispatchEvent(ev) {
      const evt = typeof ev === "string" ? { type: ev } : { ...ev };
      const type = String(evt.type || "");
      if (!evt.target) evt.target = document;
      if (!evt.currentTarget) evt.currentTarget = document;
      if (typeof evt.preventDefault !== "function") evt.preventDefault = () => {};
      if (typeof evt.stopPropagation !== "function") evt.stopPropagation = () => {};
      if (typeof evt.stopImmediatePropagation !== "function") evt.stopImmediatePropagation = () => {};
      for (const fn of [...(docListeners[type] || [])]) fn.call(document, evt);
      return true;
    },
    body: null,
    documentElement: null,
    title: "",
    cookie: "",
    hidden: false,
  };

  function attachChild(parent, child, prepend = false) {
    if (!child) return child;
    if (child.nodeType === 11) {
      const moved = [...child.children];
      child.children = [];
      if (prepend) {
        for (let i = moved.length - 1; i >= 0; i--) attachChild(parent, moved[i], true);
      } else {
        for (const m of moved) attachChild(parent, m, false);
      }
      return child;
    }
    child.parentNode = parent;
    child.parentElement = parent;
    if (prepend) parent.children.unshift(child);
    else parent.children.push(child);
    return child;
  }

  function makeEl(id, tag = "div", depth = 0) {
    let text = "";
    let html = "";
    const styleObj = {
      _props: Object.create(null),
      setProperty(k, v) { this._props[k] = String(v); },
      getPropertyValue(k) { return this._props[k] || ""; },
    };
    const el = {
      id,
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: styleObj,
      dataset: {},
      children: [],
      listeners: {},
      get firstChild() { return this.children[0] || null; },
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      className: "",
      src: "",
      href: "",
      type: "",
      placeholder: "",
      selectionStart: 0,
      selectionEnd: 0,
      isConnected: true,
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => this._set.add(x)); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); },
        toggle(x, f) {
          if (f === undefined) {
            if (this._set.has(x)) this._set.delete(x);
            else this._set.add(x);
          } else if (f) {
            this._set.add(x);
          } else {
            this._set.delete(x);
          }
        },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const evt = typeof ev === "string" ? { type: ev } : { ...ev };
        const type = String(evt.type || "");
        if (!evt.target) evt.target = this;
        if (!evt.currentTarget) evt.currentTarget = this;
        if (typeof evt.preventDefault !== "function") evt.preventDefault = () => {};
        if (typeof evt.stopPropagation !== "function") evt.stopPropagation = () => {};
        if (typeof evt.stopImmediatePropagation !== "function") evt.stopImmediatePropagation = () => {};
        for (const fn of [...(this.listeners[type] || [])]) fn.call(this, evt);
        return true;
      },
      appendChild(c) { return attachChild(this, c, false); },
      insertBefore(c) { return attachChild(this, c, true); },
      append(...cs) { for (const c of cs) attachChild(this, c, false); },
      replaceChildren(...cs) {
        for (const old of this.children) {
          if (old && typeof old === "object") {
            old.parentNode = null;
            old.parentElement = null;
          }
        }
        this.children = [];
        this.append(...cs);
      },
      replaceWith(newNode) {
        if (!this.parentNode) return;
        const idx = this.parentNode.children.indexOf(this);
        if (idx >= 0 && newNode) {
          newNode.parentNode = this.parentNode;
          newNode.parentElement = this.parentNode;
          this.parentNode.children[idx] = newNode;
          this.parentNode = null;
          this.parentElement = null;
        }
      },
      removeChild(c) {
        const idx = this.children.indexOf(c);
        if (idx >= 0) {
          this.children.splice(idx, 1);
          c.parentNode = null;
          c.parentElement = null;
        }
        return c;
      },
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          const idx = this.parentNode.children.indexOf(this);
          if (idx >= 0) this.parentNode.children.splice(idx, 1);
          this.parentNode = null;
          this.parentElement = null;
        }
      },
      focus() { document.activeElement = this; },
      blur() { if (document.activeElement === this) document.activeElement = document.body; },
      setSelectionRange(s, e) { this.selectionStart = s; this.selectionEnd = e; },
      select() {},
      click() {
        if (this.disabled) return;
        this.dispatchEvent({ type: "click" });
      },
      scrollIntoView() {},
      setAttribute(k, v) {
        this[k] = v;
        if (String(k).startsWith("data-")) {
          const camel = String(k).slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          this.dataset[camel] = String(v);
        }
      },
      getAttribute(k) {
        if (this[k] !== undefined) return this[k];
        if (String(k).startsWith("data-")) {
          const camel = String(k).slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          if (this.dataset[camel] !== undefined) return this.dataset[camel];
        }
        return null;
      },
      removeAttribute(k) { delete this[k]; },
      closest() { return null; },
      querySelector(sel) { return this.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) { return collectMatchingDescendants(this, sel, []); },
      getElementsByTagName(tagName) {
        return this.querySelectorAll(String(tagName || "").toLowerCase());
      },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); this.children = []; },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
      get innerText() { return text; },
      set innerText(v) { text = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };
    return el;
  }

  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };

  document.body = makeEl("body", "body", 2);
  document.documentElement = makeEl("html", "html", 2);
  document.activeElement = document.body;
  elements.set("body", document.body);
  elements.set("html", document.documentElement);

  return { elements, getEl, document };
}

function makeSandbox(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  const storage = new Map();
  const fetchImpl = opts.fetch || (async () => ({ ok: true, status: 200, json: async () => ({}), text: async () => "{}" }));
  const innerWidth = opts.innerWidth ?? 1280;

  class FakeAudioContext {
    constructor() {
      this.sampleRate = 16000;
      this.state = "running";
      this.destination = {};
      this.closed = false;
      this.resumed = false;
      this.processor = null;
    }
    async resume() { this.resumed = true; this.state = "running"; }
    async close() { this.closed = true; this.state = "closed"; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() {
      this.processor = { onaudioprocess: null, connect() {}, disconnect() {} };
      return this.processor;
    }
  }

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.closed = false;
      eventSources.push(this);
    }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    emit(name, data = "{}") { for (const fn of this.listeners[name] || []) fn({ data }); }
    open() { if (this.onopen) this.onopen(); }
    close() { this.closed = true; }
  }
  const eventSources = [];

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
    innerWidth,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    document,
    navigator: {
      mediaDevices: {
        getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }),
      },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: {
      getItem: () => null,
      setItem: () => {},
      removeItem: () => {},
    },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: opts.search || "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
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
    performance: { now: () => Date.now() },
    open: () => ({ closed: false, close() {}, focus() {}, document: createMockDom().document }),
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  return { sandbox, document, elements, getEl, eventSources };
}

function setViewportWidth(env, width) {
  env.sandbox.innerWidth = width;
  if (width <= 560) {
    env.hook.setScale("auto");
    env.document.documentElement.dataset.bp = "phone";
  } else if (width >= 1280) {
    env.hook.setScale("md");
    env.document.documentElement.dataset.bp = "wide";
  } else {
    env.hook.applyScale();
  }
}

function loadApp(fetchImpl, opts = {}) {
  const errorsSrc = read("static/zalo/errors.js");
  const sseSrc = read("static/zalo/sse.js");
  const appSrc = read("static/zalo/app.js");
  const width = opts.innerWidth ?? 1280;
  const env = makeSandbox({ fetch: fetchImpl, innerWidth: width });
  vm.runInContext(errorsSrc, env.sandbox);
  vm.runInContext(sseSrc, env.sandbox);
  let hook = null;
  env.sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, env.sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");
  const fullEnv = { ...env, hook };
  setViewportWidth(fullEnv, width);
  return fullEnv;
}

const flush = () => new Promise((resolve) => setImmediate(resolve));
const plain = (v) => JSON.parse(JSON.stringify(v));
async function flushAll(n = 12) { for (let i = 0; i < n; i++) await flush(); }

function collectText(node) {
  if (!node) return "";
  if (typeof node === "string") return node;
  if (node.nodeType === 3) return node.textContent || "";
  return [node.textContent || "", ...(node.children || []).map(collectText)].filter(Boolean).join(" ");
}

function findIn(node, pred) {
  if (!node || typeof node !== "object") return null;
  if (pred(node)) return node;
  for (const ch of node.children || []) {
    const found = findIn(ch, pred);
    if (found) return found;
  }
  return null;
}

function findAllIn(node, pred, out = []) {
  if (!node || typeof node !== "object") return out;
  if (pred(node)) out.push(node);
  for (const ch of node.children || []) findAllIn(ch, pred, out);
  return out;
}

function findButton(node, needle) {
  if (!node || typeof node !== "object") return null;
  if (node.tagName === "BUTTON" && collectText(node).includes(needle)) return node;
  for (const ch of node.children || []) {
    const found = findButton(ch, needle);
    if (found) return found;
  }
  return null;
}

function makeFetchRouter(routes) {
  const calls = [];
  const fetchImpl = async (url, opts = {}) => {
    const u = String(url);
    calls.push({ url: u, method: opts.method || "GET", body: opts.body || "" });
    for (const [match, reply] of routes) {
      if (u.includes(match)) {
        const r = typeof reply === "function" ? reply(u, opts) : reply;
        return {
          ok: r.status >= 200 && r.status < 300,
          status: r.status,
          json: async () => r.body,
          text: async () => JSON.stringify(r.body),
          clone() { return this; },
        };
      }
    }
    return { ok: true, status: 200, json: async () => ({}), text: async () => "{}", clone() { return this; } };
  };
  return { calls, fetchImpl };
}

async function openFriendsTab(env, { width = 1280, friends = [], groups = [], hiddenThreads = [] } = {}) {
  setViewportWidth(env, width);
  env.hook.S.contactsLoaded = true;
  env.hook.S.contactsLoading = false;
  env.hook.S.contactsErr = "";
  env.hook.S.friends = friends;
  env.hook.S.groups = groups;
  env.hook.S.hiddenThreads = new Set(hiddenThreads);
  env.hook.S.hiddenUnlocked = new Set();
  env.hook.S.cmenu = "friends";
  env.hook.S.csort = "az";
  env.hook.S.q = "";
  env.hook.setTab("contacts");
  await flushAll();
}

function typeInContactsSearch(env, val) {
  const box = env.getEl("contacts-page");
  const input = findIn(box, (n) => n.id === "contacts-search-input");
  assert.ok(input, "phải có #contacts-search-input trong #contacts-page");
  input.focus();
  input.value = val;
  input.dispatchEvent({ type: "input", target: input });
  return findIn(env.getEl("contacts-page"), (n) => n.id === "contacts-search-input");
}

function pressEnterInContactsSearch(env) {
  const box = env.getEl("contacts-page");
  const input = findIn(box, (n) => n.id === "contacts-search-input");
  assert.ok(input, "phải có #contacts-search-input trong #contacts-page");
  input.dispatchEvent({ type: "keydown", key: "Enter", target: input });
}

const PROFILE_BODY = {
  ok: true,
  action: "get_user_by_phone",
  data: { userId: "123", displayName: "Bạn Mẫu", avatar: "https://example.invalid/av.jpg" },
};

test("1. Một ô tìm duy nhất trên cả khổ 348px (phone) và PC/Web (1280px)", async () => {
  for (const [width, expectedBp] of [[348, "phone"], [1280, "wide"]]) {
    const router = makeFetchRouter([]);
    const env = loadApp(router.fetchImpl, { innerWidth: width });
    await openFriendsTab(env, {
      width,
      friends: [{ id: "u1", type: "user", name: "Nguyễn Thử", avatar: "" }],
    });

    assert.equal(env.document.documentElement.dataset.bp, expectedBp, `innerWidth=${width} -> data-bp=${expectedBp}`);
    const box = env.getEl("contacts-page");
    const inputs = findAllIn(box, (n) => n.tagName === "INPUT");
    assert.equal(inputs.length, 1, `khổ ${width}px chỉ được có đúng 1 thẻ <input>`);
    assert.equal(inputs[0].id, "contacts-search-input");
    assert.equal(findIn(box, (n) => n.id === "phone-lookup-input"), null, `khổ ${width}px không được có #phone-lookup-input`);

    const text = collectText(box);
    assert.equal(text.includes("Tra cứu theo số điện thoại"), false, `khổ ${width}px không được có chuỗi cũ`);
    assert.equal(text.includes("Thêm bạn bằng số điện thoại"), false, `khổ ${width}px không được có chuỗi cũ`);
  }
});

test("2. Gõ chữ lọc bạn bè theo tên (bỏ dấu, không hoa thường), KỂ CẢ người có hội thoại đang ẩn", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const env = loadApp(router.fetchImpl, { innerWidth: 1280 });
  const friends = [
    { id: "u1", type: "user", name: "Nguyễn Thử", avatar: "" },
    { id: "u2", type: "user", name: "Trần Bình", avatar: "" },
    { id: "u3", type: "user", name: "Đỗ Ánh", avatar: "" },
  ];
  await openFriendsTab(env, { width: 1280, friends, hiddenThreads: ["user|u1"] });
  router.calls.length = 0;

  for (const [query, expectedName, hiddenNames] of [
    ["nguyen thu", "Nguyễn Thử", ["Trần Bình", "Đỗ Ánh"]],
    ["NGUYỄN THỬ", "Nguyễn Thử", ["Trần Bình", "Đỗ Ánh"]],
    ["do anh", "Đỗ Ánh", ["Nguyễn Thử", "Trần Bình"]],
    ["  thu  ", "Nguyễn Thử", ["Trần Bình", "Đỗ Ánh"]],
  ]) {
    typeInContactsSearch(env, query);
    await flushAll();
    const box = env.getEl("contacts-page");
    const text = collectText(box);
    assert.ok(text.includes(expectedName), `gõ "${query}" phải lọc thấy "${expectedName}"`);
    for (const other of hiddenNames) {
      assert.equal(text.includes(other), false, `gõ "${query}" không được hiện "${other}"`);
    }
    assert.equal(findIn(box, (n) => n.id === "phone-lookup-card"), null, `gõ "${query}" không được hiện #phone-lookup-card`);
    assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 0);
  }
});

test("3. Chữ không phải số vào ô/đường tra số KHÔNG gọi API, báo rõ 'Hãy nhập số điện thoại.'", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const env = loadApp(router.fetchImpl, { innerWidth: 1280 });
  await openFriendsTab(env, {
    width: 1280,
    friends: [{ id: "u1", type: "user", name: "Nguyễn Thử", avatar: "" }],
  });
  await flushAll();
  router.calls.length = 0;

  assert.equal(env.sandbox.RaloErrors.text("so_dien_thoai_khong_hop_le"), "Hãy nhập số điện thoại.");
  assert.equal(env.sandbox.RaloErrors.text("thieu_so_dien_thoai"), "Hãy nhập số điện thoại.");

  typeInContactsSearch(env, "Nguyễn Thử");
  pressEnterInContactsSearch(env);
  await flushAll();
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 0, "nhấn Enter với tên không được gọi API");

  for (const invalid of ["Nguyễn Thử", "abc123", "1234"]) {
    const res = await env.hook.lookupPhoneByNumber(invalid);
    assert.deepEqual(plain(res), { ok: false, error: "so_dien_thoai_khong_hop_le" }, `lookupPhoneByNumber("${invalid}")`);
  }
  assert.equal(router.calls.length, 0, "lookupPhoneByNumber với chữ/4 số phải có 0 call mạng");

  const directResultBox = env.document.createElement("div");
  await env.hook.runPhoneLookup("Nguyễn Thử", directResultBox);
  await flushAll();
  assert.equal(router.calls.length, 0, "runPhoneLookup với tên phải có 0 call mạng");
  const directText = collectText(directResultBox);
  assert.ok(directText.includes("Hãy nhập số điện thoại."), directText);
  assert.equal(directText.includes("Chưa thực hiện được thao tác"), false, directText);

  const legacyCard = env.hook.renderPhoneLookupCard();
  const legacyInput = findIn(legacyCard, (n) => n.id === "phone-lookup-input");
  const legacyBtn = findButton(legacyCard, "Tra cứu");
  assert.ok(legacyInput && legacyBtn);
  legacyInput.value = "Nguyễn Thử";
  legacyBtn.click();
  await flushAll();
  assert.equal(router.calls.length, 0, "renderPhoneLookupCard gõ tên bấm Tra cứu phải có 0 call mạng");
  const legacyText = collectText(legacyCard);
  assert.ok(legacyText.includes("Hãy nhập số điện thoại."), legacyText);
  assert.equal(legacyText.includes("Chưa thực hiện được thao tác"), false, legacyText);
});

test("4. Gõ số điện thoại hợp lệ hiện 'Tìm theo số …', bấm/Enter gọi API trên cả 348px và 1280px; PIN 4 số không kích hoạt tra số", async () => {
  for (const width of [348, 1280]) {
    for (const [idx, [variant, expectedWire, triggerMode]] of [
      ["0901234567", "0901234567", "click"],
      ["+84 901 234 567", "+84901234567", "enter"],
      ["090.123.4567", "0901234567", "click"],
    ].entries()) {
      const router = makeFetchRouter([
        ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
      ]);
      const env = loadApp(router.fetchImpl, { innerWidth: width });
      await openFriendsTab(env, { width });
      await flushAll();
      router.calls.length = 0;

      typeInContactsSearch(env, variant);
      await flushAll();

      const box = env.getEl("contacts-page");
      const trigger = findIn(box, (n) => n.id === "phone-lookup-trigger");
      assert.ok(trigger, `khổ ${width}px biến thể "${variant}" phải hiện #phone-lookup-trigger`);
      assert.ok(collectText(trigger).includes("Tìm theo số "), collectText(trigger));
      assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 0, "mới gõ chưa được gọi API");

      if (triggerMode === "click") trigger.click();
      else pressEnterInContactsSearch(env);
      await flushAll();

      const phoneCalls = router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone"));
      assert.equal(phoneCalls.length, 1, `khổ ${width}px (${idx}) phải gọi 1 lần /api/svc/get_user_by_phone`);
      assert.equal(JSON.parse(phoneCalls[0].body).phone, expectedWire);
      const card = findIn(env.getEl("contacts-page"), (n) => n.id === "phone-lookup-card");
      assert.ok(card && collectText(card).includes("Bạn Mẫu"), "phải hiển thị hồ sơ trả về");
      assert.ok(collectText(card).includes("+84 901 234 567"), "phải hiển thị SĐT đã định dạng");
    }
  }

  // Mã PIN 4 số khớp S.hiddenPinHash: không hiện "Tìm theo số …", vẫn hiện "Hội thoại ẩn"
  const pinRouter = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const pinEnv = loadApp(pinRouter.fetchImpl, { innerWidth: 1280 });
  await openFriendsTab(pinEnv, {
    width: 1280,
    friends: [{ id: "u1", type: "user", name: "Bạn Ẩn", avatar: "" }],
    hiddenThreads: ["user|u1"],
  });
  pinEnv.hook.S.hiddenPinHash = pinEnv.hook.md5Hex("1234");
  pinRouter.calls.length = 0;

  typeInContactsSearch(pinEnv, "1234");
  await flushAll();
  const box = pinEnv.getEl("contacts-page");
  assert.equal(findIn(box, (n) => n.id === "phone-lookup-trigger"), null, "gõ PIN 4 số không được hiện Tìm theo số");
  assert.equal(findIn(box, (n) => n.id === "phone-lookup-card"), null, "gõ PIN 4 số không được hiện #phone-lookup-card");
  const text = collectText(box);
  assert.ok(text.includes("Hội thoại ẩn"), "gõ PIN 4 số phải hiện mục Hội thoại ẩn");
  assert.ok(text.includes("Bạn Ẩn"), "gõ PIN 4 số phải hiện hội thoại đang ẩn");
  assert.equal(pinRouter.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 0);
});

test("5. Lỗi máy chủ hiển thị đúng nguyên nhân/mã, KHÔNG nuốt thành câu chung chung", async () => {
  const cases = [
    {
      name: "server error 216",
      reply: { status: 502, body: { error: "server error (216): Not found", code: 216 } },
      assertText: (txt) => assert.ok(txt.includes("216"), txt),
    },
    {
      name: "outer error_code=1010",
      reply: { status: 502, body: { error: "outer error_code=1010" } },
      assertText: (txt) => assert.ok(txt.includes("1010"), txt),
    },
    {
      name: "outer error_code=1011",
      reply: { status: 502, body: { error: "outer error_code=1011" } },
      assertText: (txt) => {
        assert.ok(txt.includes("tắt tính năng tìm kiếm"), txt);
        assert.ok(txt.includes("1011"), txt);
      },
    },
    {
      name: "outer error_code=1012",
      reply: { status: 502, body: { error: "outer error_code=1012" } },
      assertText: (txt) => {
        assert.ok(txt.includes("tắt tính năng tìm kiếm"), txt);
        assert.ok(txt.includes("1012"), txt);
      },
    },
    {
      name: "outer error_code=114",
      reply: { status: 502, body: { error: "outer error_code=114" } },
      assertText: (txt) => assert.ok(txt.includes("114"), txt),
    },
    {
      name: "outer error_code=801",
      reply: { status: 502, body: { error: "outer error_code=801" } },
      assertText: (txt) => assert.ok(txt.includes("801"), txt),
    },
    {
      name: "HTTP 503",
      reply: { status: 503, body: {} },
      assertText: (txt) => assert.ok(txt.includes("HTTP 503"), txt),
    },
    {
      name: "loi_may_chu_rieng không bị nuốt bởi errors.js",
      reply: { status: 502, body: { error: "loi_may_chu_rieng" } },
      assertText: (txt) => {
        assert.ok(txt.includes("loi_may_chu_rieng"), txt);
        assert.equal(txt.includes("Chưa thực hiện được thao tác"), false, txt);
      },
    },
    {
      name: "429 tim_kiem_sdt_bi_gioi_han",
      reply: { status: 429, body: { error: "tim_kiem_sdt_bi_gioi_han", retry_after_seconds: 60 } },
      assertText: (txt) => {
        assert.ok(txt.includes("vượt giới hạn tra cứu"), txt);
        assert.ok(txt.includes("1 phút"), txt);
      },
    },
    {
      name: "502 code 2027 vượt giới hạn",
      reply: { status: 502, body: { error: "server error (2027): limit", code: 2027 } },
      assertText: (txt) => {
        assert.ok(txt.includes("vượt giới hạn tra cứu"), txt);
        assert.ok(txt.includes("2027"), txt);
      },
    },
  ];

  for (const tc of cases) {
    const router = makeFetchRouter([
      ["/api/svc/get_user_by_phone", tc.reply],
    ]);
    const env = loadApp(router.fetchImpl, { innerWidth: 1280 });
    await openFriendsTab(env, { width: 1280 });
    typeInContactsSearch(env, "0901234567");
    await flushAll();
    const trigger = findIn(env.getEl("contacts-page"), (n) => n.id === "phone-lookup-trigger");
    assert.ok(trigger, `${tc.name}: phải có #phone-lookup-trigger`);
    trigger.click();
    await flushAll();

    const resultEl = findIn(env.getEl("contacts-page"), (n) => n.id === "phone-lookup-result");
    assert.ok(resultEl, `${tc.name}: phải có #phone-lookup-result`);
    const txt = collectText(resultEl);
    tc.assertText(txt);
    assert.equal(txt.includes("Chưa thực hiện được thao tác"), false, `${tc.name}: không được nuốt thành câu chung`);
  }
});

test("6. LUAT-BO-TEN.md trên màn Danh bạ & tra số", async () => {
  const assertNeutralText = (txt, where) => {
    assert.equal(/zalo/i.test(txt), false, `${where} không được chứa "zalo": ${txt}`);
    assert.equal(txt.includes("PC/web không có endpoint đó"), false, `${where} không được chứa "PC/web không có endpoint đó": ${txt}`);
  };

  for (const width of [348, 1280]) {
    const router = makeFetchRouter([
      ["/api/svc/get_user_by_phone", { status: 200, body: { ok: true, data: { userId: "888", displayName: "" } } }],
    ]);
    const env = loadApp(router.fetchImpl, { innerWidth: width });
    await openFriendsTab(env, {
      width,
      friends: [{ id: "u1", type: "user", name: "Nguyễn Thử", avatar: "" }],
      groups: [{ id: "g1", type: "group", name: "Nhóm Thử", avatar: "" }],
    });

    assertNeutralText(collectText(env.getEl("contacts-page")), `Danh bạ Bạn bè (${width}px)`);
    assertNeutralText(collectText(env.getEl("contacts-title")), `Tiêu đề Danh bạ (${width}px)`);

    typeInContactsSearch(env, "0901234567");
    await flushAll();
    assertNeutralText(collectText(env.getEl("contacts-page")), `Gợi ý tra số (${width}px)`);

    findIn(env.getEl("contacts-page"), (n) => n.id === "phone-lookup-trigger").click();
    await flushAll();
    assertNeutralText(collectText(env.getEl("contacts-page")), `Hồ sơ thiếu tên (${width}px)`);

    const rowToggle = findIn(env.getEl("contacts-page"), (n) => n.role === "button" && String(n.className || "").includes("cname"));
    assert.ok(rowToggle);
    rowToggle.click();
    await flushAll();
    assertNeutralText(collectText(env.getEl("contacts-page")), `Thẻ hồ sơ mở rộng thiếu tên (${width}px)`);
  }

  // Lỗi 429 + confirm tắt nhắc + renderPhoneLookupCard
  const confirmMsgs = [];
  const errRouter = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 429, body: { error: "tim_kiem_sdt_bi_gioi_han", retry_after_seconds: 60 } }],
    ["/api/svc/disable_limit_search_phone_reminder", { status: 200, body: { ok: true, data: {} } }],
  ]);
  const errEnv = loadApp(errRouter.fetchImpl, { innerWidth: 1280 });
  errEnv.sandbox.confirm = (msg) => { confirmMsgs.push(String(msg || "")); return true; };
  await openFriendsTab(errEnv, { width: 1280 });
  typeInContactsSearch(errEnv, "0901234567");
  await flushAll();
  findIn(errEnv.getEl("contacts-page"), (n) => n.id === "phone-lookup-trigger").click();
  await flushAll();
  assertNeutralText(collectText(errEnv.getEl("contacts-page")), "Lỗi 429 tra số");

  const offBtn = findButton(errEnv.getEl("contacts-page"), "Tắt nhắc giới hạn tìm kiếm");
  assert.ok(offBtn);
  offBtn.click();
  await flushAll();
  assert.equal(confirmMsgs.length, 1);
  assertNeutralText(confirmMsgs[0], "Confirm tắt nhắc giới hạn");
  assertNeutralText(collectText(errEnv.getEl("toast")), "Toast tắt nhắc giới hạn");

  const legacyCard = errEnv.hook.renderPhoneLookupCard();
  assertNeutralText(collectText(legacyCard), "renderPhoneLookupCard()");
  const legacyInput = findIn(legacyCard, (n) => n.id === "phone-lookup-input");
  assertNeutralText(String(legacyInput.placeholder || ""), "placeholder renderPhoneLookupCard()");
  assertNeutralText(String(legacyInput.getAttribute("aria-label") || ""), "aria-label renderPhoneLookupCard()");

  // openPhoneDialog -> bấm "Tìm bạn từ số này" (thiếu tên)
  const dlgRouter = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: { ok: true, data: { userId: "888", displayName: "" } } }],
  ]);
  const dlgEnv = loadApp(dlgRouter.fetchImpl, { innerWidth: 1280 });
  dlgEnv.hook.openPhoneDialog("0901234567", "0901234567");
  await flushAll();
  assertNeutralText(collectText(dlgEnv.document.body), "openPhoneDialog");
  const findFriendBtn = findButton(dlgEnv.document.body, "Tìm bạn từ số này");
  assert.ok(findFriendBtn);
  findFriendBtn.click();
  await flushAll();
  assertNeutralText(collectText(dlgEnv.document.body), "openPhoneLookupModal thiếu tên");
});

test("7. CSS khổ 348px @ 18.8px + Safari 15 + ES2021", () => {
  const css = read("static/zalo/app.css");
  assert.match(css, /\.phone-lookup-action\s*\{/, "app.css phải có .phone-lookup-action");
  assert.match(css, /\.phone-lookup-row\s*\{/, "app.css phải có .phone-lookup-row");
  assert.match(css, /html\[data-bp="phone"\]\s+\.cbar\s+\.search\s*\{/, 'app.css phải có html[data-bp="phone"] .cbar .search');

  const startIdx = css.indexOf("/* ---- tra cuu SDT & the ho so ---- */");
  const newLookupEndIdx = css.indexOf(".phone-lookup-row {", startIdx);
  assert.ok(startIdx >= 0 && newLookupEndIdx > startIdx, "phải tìm thấy block mới tra cuu SDT trong app.css");
  const phoneLookupBlock = css.slice(startIdx, newLookupEndIdx);

  const phoneStartIdx = css.indexOf('html[data-bp="phone"] .cbar { flex-wrap: wrap; gap: 0.5rem;');
  const phoneEndIdx = css.indexOf("html[data-bp=\"phone\"] .list-foot-main", phoneStartIdx);
  assert.ok(phoneStartIdx >= 0 && phoneEndIdx > phoneStartIdx, "phải tìm thấy block phone .cbar/.phone-lookup trong app.css");
  const phoneResponsiveBlock = css.slice(phoneStartIdx, phoneEndIdx);

  for (const [label, block] of [
    ["phoneLookupBlock", phoneLookupBlock],
    ["phoneResponsiveBlock", phoneResponsiveBlock],
  ]) {
    assert.equal(/:has\(/.test(block), false, `${label} không được dùng :has( (Safari 15)`);
    assert.equal(/\b\d+(?:\.\d+)?[ds]vh\b/i.test(block), false, `${label} không được dùng dvh/svh (Safari 15)`);

    for (const m of block.matchAll(/(\d+(?:\.\d+)?)px/gi)) {
      const px = Number(m[1]);
      assert.ok(px <= 348, `${label} có giá trị cố định ${px}px > 348px`);
    }
    for (const m of block.matchAll(/(\d+(?:\.\d+)?)rem/gi)) {
      const rem = Number(m[1]);
      assert.ok(rem <= 18.5, `${label} có giá trị cố định ${rem}rem > 18.5rem`);
    }
  }

  const errorsJs = read("static/zalo/errors.js");
  const appJs = read("static/zalo/app.js");
  const appPhoneStart = appJs.indexOf("// ---- Tra cứu bạn bè theo số điện thoại");
  const appPhoneEnd = appJs.indexOf("// ---- Màn hình P2", appPhoneStart);
  assert.ok(appPhoneStart >= 0 && appPhoneEnd > appPhoneStart, "phải tìm thấy phần tra cứu SĐT + Danh bạ trong app.js");
  const appContactsSection = appJs.slice(appPhoneStart, appPhoneEnd);

  const forbiddenEs2022 = [
    ["at(", /\.at\(/],
    ["Object.hasOwn", /\bObject\.hasOwn\b/],
    ["findLast", /\.findLast\(/],
    ["findLastIndex", /\.findLastIndex\(/],
  ];
  for (const [fname, src] of [
    ["static/zalo/errors.js", errorsJs],
    ["static/zalo/app.js (danh bạ & tra số)", appContactsSection],
  ]) {
    for (const [feat, re] of forbiddenEs2022) {
      assert.equal(re.test(src), false, `${fname} không được dùng ${feat} (ES2022+, giữ ES2021)`);
    }
  }
});
