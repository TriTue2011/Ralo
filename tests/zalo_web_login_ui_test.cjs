const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

function createMockDom() {
  const elements = new Map();
  const makeEl = (id, tag = "div", depth = 0) => {
    let text = "";
    let html = "";
    const el = {
      id,
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children: [],
      listeners: {},
      firstChild: null,
      isConnected: true,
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
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => this._set.add(x)); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); },
        toggle(x, f) { if (f === undefined) { if (this._set.has(x)) this._set.delete(x); else this._set.add(x); } else if (f) this._set.add(x); else this._set.delete(x); },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      appendChild(c) {
        if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; return c; }
        this.children.push(c); return c;
      },
      insertBefore(c) { this.children.unshift(c); return c; },
      append(...cs) {
        for (const c of cs) {
          if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; }
          else this.children.push(c);
        }
      },
      replaceChildren(...cs) { this.children = []; this.append(...cs); },
      replaceWith() {},
      remove() {},
      focus() {},
      blur() {},
      click() { for (const fn of this.listeners.click || []) fn({ currentTarget: this, target: this, preventDefault() {} }); },
      scrollIntoView() {},
      setAttribute(k, v) { this[k] = v; },
      getAttribute(k) { return this[k] ?? null; },
      removeAttribute(k) { delete this[k]; },
      closest() { return null; },
      querySelector() { return makeEl("", "div"); },
      querySelectorAll() { return []; },
      getElementsByTagName() { return []; },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); },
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
  };
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };
  const document = {
    getElementById: (id) => getEl(String(id)),
    querySelector: () => makeEl("", "div"),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
    body: makeEl("body", "body"),
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document };
}

function makeSandbox(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  const storage = new Map();
  const intervals = new Map();
  let nextIntervalId = 1;
  const fetchImpl = opts.fetch || (async () => ({ ok: true, status: 200, json: async () => ({}), text: async () => "{}" }));

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.closed = false;
    }
    addEventListener(name, fn) {
      (this.listeners[name] = this.listeners[name] || []).push(fn);
    }
    open() { if (this.onopen) this.onopen(); }
    close() { this.closed = true; }
  }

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
    setInterval: (fn, ms) => {
      const id = nextIntervalId++;
      intervals.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearInterval: (id) => {
      const entry = intervals.get(id);
      if (entry) entry.cleared = true;
    },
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
      mediaDevices: { getUserMedia: async () => ({ getTracks: () => [] }) },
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
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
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
  return { sandbox, elements, getEl, intervals };
}

function loadZaloApp(opts = {}) {
  const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
  const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
  const env = makeSandbox(opts);
  vm.runInContext(sseSrc, env.sandbox);
  let hook = null;
  env.sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, env.sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");
  return { ...env, hook };
}

function flushMicrotasks(n = 10) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function collectText(node) {
  if (!node) return "";
  if (typeof node === "string") return node;
  if (node.nodeType === 3) return node.textContent || "";
  return [node.textContent || "", ...(node.children || []).map(collectText)].filter(Boolean).join(" ");
}

function findById(node, id) {
  if (!node || typeof node !== "object") return null;
  if (node.id === id) return node;
  for (const ch of node.children || []) {
    const found = findById(ch, id);
    if (found) return found;
  }
  return null;
}

describe("Zalo Web/PC QR login UI clarifications and client flows", () => {
  it("static/zalo/index.html describes #qr-web and #qr-pc accurately", () => {
    const html = fs.readFileSync(path.join(ROOT, "static/zalo/index.html"), "utf8");
    const webMatch = html.match(/<button\b[^>]*id="qr-web"[^>]*>([\s\S]*?)<\/button>/);
    const pcMatch = html.match(/<button\b[^>]*id="qr-pc"[^>]*>([\s\S]*?)<\/button>/);
    assert.ok(webMatch, "expected #qr-web button in static/zalo/index.html");
    assert.ok(pcMatch, "expected #qr-pc button in static/zalo/index.html");
    assert.match(webMatch[0], /data-client="web"/);
    assert.match(pcMatch[0], /data-client="pc"/);

    const webDescMatch = webMatch[1].match(/<span class="kd">([\s\S]*?)<\/span>/);
    const pcDescMatch = pcMatch[1].match(/<span class="kd">([\s\S]*?)<\/span>/);
    assert.ok(webDescMatch, "expected .kd span inside #qr-web");
    assert.ok(pcDescMatch, "expected .kd span inside #qr-pc");

    const webDesc = webDescMatch[1];
    assert.match(webDesc, /song song với Zalo PC/);
    assert.match(webDesc, /Không hỗ trợ gọi thoại\/video/);
    assert.match(webDesc, /Mở Zalo Web nơi khác sẽ đá phiên này/);

    const pcDesc = pcDescMatch[1];
    assert.match(pcDesc, /gọi thoại\/video/);
    assert.match(pcDesc, /Mở Zalo PC cùng tài khoản ở máy khác sẽ đá phiên này/);
  });

  it("static/zalo/app.js sends client in /api/qr/new, renders client kind in setAccount, and clears qrClient on done", async () => {
    const qrPosts = [];
    let statusPayload = {
      login: false,
      uid: "",
      phonenum: "",
      client: "",
      sync: "stopped",
      ctrl: "stopped",
      ws: { state: "idle", active: false },
      engine: { ready: true, attached: false, detail: "Sẵn sàng" },
    };
    let qrStatusPayload = { state: "waiting", countdown: 90 };

    const { hook, getEl, intervals } = loadZaloApp({
      fetch: async (url, init = {}) => {
        const u = String(url);
        if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
        if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => statusPayload };
        if (u.startsWith("/api/accounts")) return { ok: true, status: 200, json: async () => ({ accounts: [] }) };
        if (u.startsWith("/api/qr/new")) {
          qrPosts.push({ url: u, method: init.method || "GET", body: init.body });
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (u.startsWith("/api/qr/status")) return { ok: true, status: 200, json: async () => qrStatusPayload };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    await hook.boot();
    await flushMicrotasks(20);
    assert.equal(qrPosts.length, 0, "initial boot with login=false must not auto-create QR");
    qrPosts.length = 0;

    // 1. startQr("web") -> POST /api/qr/new {"client":"web"}
    qrStatusPayload = { state: "waiting", countdown: 90 };
    hook.startQr("web");
    await flushMicrotasks();
    assert.equal(qrPosts.length, 1);
    assert.equal(qrPosts[0].method, "POST");
    assert.equal(qrPosts[0].body, JSON.stringify({ client: "web" }));
    assert.equal(hook.S.qrClient, "web");
    const webTimerId = hook.S.qrT;
    assert.ok(intervals.has(webTimerId), "expected pollQr interval to be registered");

    // 2. When pollQr sees state: "done", S.qrClient is reset to null
    qrStatusPayload = { state: "done" };
    statusPayload = { ...statusPayload, login: true, uid: "111", phonenum: "0900000001", client: "web" };
    await intervals.get(webTimerId).fn();
    await flushMicrotasks();
    assert.equal(hook.S.qrClient, null, "pollQr must reset S.qrClient to null on done");
    assert.equal(getEl("qr").hidden, true);
    assert.equal(intervals.get(webTimerId).cleared, true);

    // 3. startQr("pc") -> POST /api/qr/new {"client":"pc"}
    qrPosts.length = 0;
    qrStatusPayload = { state: "waiting", countdown: 90 };
    hook.startQr("pc");
    await flushMicrotasks();
    assert.equal(qrPosts.length, 1);
    assert.equal(qrPosts[0].method, "POST");
    assert.equal(qrPosts[0].body, JSON.stringify({ client: "pc" }));
    assert.equal(hook.S.qrClient, "pc");
    if (hook.S.qrT && intervals.has(hook.S.qrT)) intervals.get(hook.S.qrT).cleared = true;

    // 4. Clicking #acc-add-web in setAccounts() -> POST /api/qr/new {"client":"web","add":true}
    qrPosts.length = 0;
    const accsEl = await hook.setAccounts();
    const accsText = collectText(accsEl);
    assert.match(accsText, /Kiểu Web:.*song song với Zalo PC/);
    assert.match(accsText, /Kiểu PC:.*gọi thoại\/video/);
    const addWebBtn = findById(accsEl, "acc-add-web");
    assert.ok(addWebBtn, "expected #acc-add-web button in setAccounts()");
    addWebBtn.click();
    await flushMicrotasks();
    assert.equal(qrPosts.length, 1);
    assert.equal(qrPosts[0].method, "POST");
    assert.equal(qrPosts[0].body, JSON.stringify({ client: "web", add: true }));

    // 5. setAccount() shows Web when st.client === "web" and PC when st.client === "pc"
    statusPayload = { ...statusPayload, login: true, uid: "111", phonenum: "0900000001", client: "web" };
    const accWebEl = await hook.setAccount();
    assert.ok(collectText(accWebEl).includes("0900000001 · 111 · Web"), "expected Web client label in setAccount()");

    statusPayload = { ...statusPayload, login: true, uid: "222", phonenum: "0900000002", client: "pc" };
    const accPcEl = await hook.setAccount();
    assert.ok(collectText(accPcEl).includes("0900000002 · 222 · PC"), "expected PC client label in setAccount()");
  });
});
