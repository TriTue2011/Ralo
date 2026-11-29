const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

function createMockDom() {
  const elements = new Map();
  const docListeners = {};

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
      options: [],
      selectedIndex: 0,
      selectedOptions: [{ textContent: "" }],
      files: [],
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => this._set.add(x)); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); },
        toggle(x, f) {
          if (f === undefined) {
            if (this._set.has(x)) this._set.delete(x);
            else this._set.add(x);
          } else if (f) this._set.add(x);
          else this._set.delete(x);
        },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      appendChild(c) {
        if (c && c.nodeType === 11) {
          for (const ch of c.children) { ch.parentNode = this; ch.parentElement = this; this.children.push(ch); }
          c.children = [];
          return c;
        }
        if (c && typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        this.children.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (c && typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        const idx = ref ? this.children.indexOf(ref) : -1;
        if (idx >= 0) this.children.splice(idx, 0, c);
        else this.children.unshift(c);
        return c;
      },
      append(...cs) { for (const c of cs) this.appendChild(c); },
      replaceChildren(...cs) { this.children = []; this.append(...cs); },
      replaceWith() {},
      remove() {},
      focus() {},
      blur() {},
      click() {
        const ev = { currentTarget: this, target: this, preventDefault() {} };
        if (typeof this.onclick === "function") this.onclick(ev);
        for (const fn of this.listeners.click || []) fn(ev);
        return ev;
      },
      scrollIntoView() {},
      setAttribute(k, v) { this[k] = v; },
      getAttribute(k) { return this[k] ?? null; },
      removeAttribute(k) { delete this[k]; },
      closest() { return null; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (matchesSel(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
      getElementsByTagName(tagName) { return el.querySelectorAll(tagName); },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); if (html === "") el.children = []; },
      get innerText() { return text; },
      set innerText(v) { text = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };
    return el;
  };

  function matchesSel(node, sel) {
    if (!node || typeof node !== "object") return false;
    if (sel.startsWith(".")) {
      const cls = sel.slice(1).split(".")[0];
      return String(node.className || "").split(/\s+/).includes(cls);
    }
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    const attrMatch = /^\[([^=\]]+)=["']?([^"'\]]+)["']?\]$/.exec(sel);
    if (attrMatch) return String(node[attrMatch[1]] ?? "") === attrMatch[2];
    return node.tagName === sel.toUpperCase();
  }

  const findById = (node, id) => {
    if (!node || typeof node !== "object") return null;
    if (node.id === id) return node;
    for (const ch of node.children || []) {
      const hit = findById(ch, id);
      if (hit) return hit;
    }
    return null;
  };

  const getEl = (id) => {
    const key = String(id);
    if (elements.has(key)) return elements.get(key);
    const inDom = findById(body, key);
    if (inDom) return inDom;
    const el = makeEl(key);
    elements.set(key, el);
    return el;
  };

  const body = makeEl("body", "body");
  const document = {
    getElementById: (id) => getEl(String(id)),
    querySelector: (sel) => {
      if (sel && sel.startsWith("#")) return getEl(sel.slice(1).split(/\s/)[0]);
      return body.querySelector(sel || "") || makeEl("", "div");
    },
    querySelectorAll: (sel) => body.querySelectorAll(sel || ""),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(t, fn) { (docListeners[t] = docListeners[t] || []).push(fn); },
    removeEventListener(t, fn) { docListeners[t] = (docListeners[t] || []).filter((f) => f !== fn); },
    body,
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
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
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
    AbortController,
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
    isSecureContext: true,
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  return { sandbox, elements, getEl, document, intervals };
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

function loadLegacyApp(opts = {}) {
  const src = fs.readFileSync(path.join(ROOT, "static/app.js"), "utf8");
  const env = makeSandbox(opts);
  const wrapped = `${src}
;globalThis.__CLASSIC__ = {
  startQr: typeof startQr === "function" ? startQr : null,
  pollQr: typeof pollQr === "function" ? pollQr : null,
  loadMain: typeof loadMain === "function" ? loadMain : null,
  getPollTimer: () => pollTimer,
};`;
  vm.runInContext(wrapped, env.sandbox);
  return { ...env, api: env.sandbox.__CLASSIC__ };
}

function flushMicrotasks(n = 30) {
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

function findAll(node, pred, out = []) {
  if (!node || typeof node !== "object") return out;
  if (pred(node)) out.push(node);
  for (const ch of node.children || []) findAll(ch, pred, out);
  return out;
}

describe("Ralo chon PC thanh Web UI & flows", () => {
  it("Test 1 (static/zalo/app.js): PC QR expire -> #qr-again retries PC -> done toast & setAccount/setAccounts show 'Đã đăng nhập kiểu PC'", async () => {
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
    let accountsPayload = [];
    let qrStatusPayload = { state: "waiting", client: "pc", countdown: 90 };

    const { hook, getEl, intervals } = loadZaloApp({
      fetch: async (url, init = {}) => {
        const u = String(url);
        if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
        if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => statusPayload };
        if (u.startsWith("/api/accounts")) return { ok: true, status: 200, json: async () => ({ accounts: accountsPayload }) };
        if (u.startsWith("/api/qr/new")) {
          qrPosts.push(JSON.parse(init.body || "{}"));
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (u.startsWith("/api/qr/status")) return { ok: true, status: 200, json: async () => qrStatusPayload };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    await hook.boot();
    await flushMicrotasks();
    assert.equal(qrPosts.length, 0);

    // Select PC
    qrStatusPayload = { state: "waiting", client: "pc", qr_image: "data:image/png;base64,PC1", countdown: 90 };
    hook.startQr("pc");
    await flushMicrotasks();
    assert.deepEqual(qrPosts, [{ client: "pc" }]);
    assert.equal(getEl("qr-client-badge").textContent, "Mã QR kiểu PC");
    const firstTimerId = hook.S.qrT;
    assert.ok(intervals.has(firstTimerId));

    // QR expires -> #qr-again shown, S.qrClient preserved
    qrStatusPayload = { state: "expired", client: "pc" };
    await intervals.get(firstTimerId).fn();
    await flushMicrotasks();
    assert.equal(getEl("qr-again").hidden, false);
    assert.equal(intervals.get(firstTimerId).cleared, true);
    assert.equal(hook.S.qrClient, "pc");

    // Click #qr-again -> retries POST /api/qr/new {"client":"pc"}
    qrStatusPayload = { state: "waiting", client: "pc", qr_image: "data:image/png;base64,PC2", countdown: 90 };
    getEl("qr-again").click();
    await flushMicrotasks();
    assert.deepEqual(qrPosts, [{ client: "pc" }, { client: "pc" }]);
    const secondTimerId = hook.S.qrT;
    assert.ok(intervals.has(secondTimerId));
    assert.notEqual(secondTimerId, firstTimerId);

    // QR done with client: "pc"
    qrStatusPayload = { state: "done", client: "pc" };
    statusPayload = { ...statusPayload, login: true, uid: "222", phonenum: "0900000002", client: "pc", sync: "running", ctrl: "running" };
    accountsPayload = [{ uid: "222", phonenum: "0900000002", login: true, client: "pc", default: true }];
    await intervals.get(secondTimerId).fn();
    await flushMicrotasks();

    assert.equal(hook.S.qrClient, null);
    assert.equal(getEl("qr").hidden, true);
    assert.match(getEl("toast").textContent, /Đã đăng nhập kiểu PC/);

    const accEl = await hook.setAccount();
    const accText = collectText(accEl);
    assert.ok(accText.includes("0900000002 · 222 · PC"), `expected phone · uid · PC, got ${accText}`);
    assert.ok(accText.includes("Đã đăng nhập kiểu PC"), `expected 'Đã đăng nhập kiểu PC' in setAccount, got ${accText}`);

    await flushMicrotasks();
    const accsEl = await hook.setAccounts();
    const accsText = collectText(accsEl);
    assert.ok(accsText.includes("Đã đăng nhập kiểu PC"), `expected 'Đã đăng nhập kiểu PC' in setAccounts, got ${accsText}`);
  });

  it("Test 2 (static/zalo/app.js): race & error protection (late Web response, /api/qr/new error, mismatched s.client)", async () => {
    let resolveWebNew;
    let nextNewMode = "defer_web";
    let qrStatusPayload = { state: "waiting", client: "pc", countdown: 90 };

    const { hook, getEl, intervals } = loadZaloApp({
      fetch: async (url, init = {}) => {
        const u = String(url);
        if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
        if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ login: false, uid: "", client: "", engine: {} }) };
        if (u.startsWith("/api/accounts")) return { ok: true, status: 200, json: async () => ({ accounts: [] }) };
        if (u.startsWith("/api/qr/new")) {
          const body = JSON.parse(init.body || "{}");
          if (nextNewMode === "defer_web" && body.client === "web") {
            return new Promise((res) => { resolveWebNew = res; });
          }
          if (nextNewMode === "err") {
            return { ok: true, status: 200, json: async () => ({ error: "client_khong_hop_le" }) };
          }
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (u.startsWith("/api/qr/status")) return { ok: true, status: 200, json: async () => qrStatusPayload };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    // 1. Web -> qrBack() -> PC -> late Web /api/qr/new resolves: must be ignored
    await flushMicrotasks();
    hook.startQr("web");
    assert.equal(hook.S.qrClient, "web");
    hook.qrBack();
    assert.equal(hook.S.qrClient, null);
    hook.startQr("pc");
    await flushMicrotasks();
    assert.equal(hook.S.qrClient, "pc");
    const pcTimerId = hook.S.qrT;
    assert.ok(intervals.has(pcTimerId));

    resolveWebNew({ ok: true, status: 200, json: async () => ({ ok: true }) });
    await flushMicrotasks();
    assert.equal(hook.S.qrClient, "pc", "late Web /api/qr/new must not overwrite S.qrClient");
    assert.equal(hook.S.qrT, pcTimerId, "late Web /api/qr/new must not replace PC poll interval");

    // 2. Mismatched s.client === "web" while S.qrClient === "pc" is ignored
    qrStatusPayload = { state: "done", client: "web", qr_image: "data:image/png;base64,WEB" };
    await intervals.get(pcTimerId).fn();
    await flushMicrotasks();
    assert.equal(hook.S.qrClient, "pc", "mismatched web status must not complete PC login");
    assert.equal(intervals.get(pcTimerId).cleared, false, "mismatched status must not clear PC poll timer");
    assert.equal(getEl("qr").hidden, false);

    // 3. /api/qr/new error does not start pollQr
    hook.qrBack();
    const intervalCountBeforeErr = intervals.size;
    nextNewMode = "err";
    hook.startQr("web");
    await flushMicrotasks();
    assert.equal(intervals.size, intervalCountBeforeErr, "/api/qr/new error must not start pollQr interval");
    assert.equal(hook.S.qrT, null);
    assert.match(getEl("qr-status").textContent, /client_khong_hop_le/);
    assert.equal(getEl("qr-again").hidden, false);
  });

  it("Test 3 (static/zalo/app.js): secondary account re-login in setAccounts() uses explicit PC/Web buttons, retries, and updates card", async () => {
    const qrPosts = [];
    let accountsList = [
      { uid: "111", phonenum: "0900000001", login: true, client: "web", label: "Chính", default: true },
      { uid: "222", phonenum: "0900000002", login: false, client: "pc", label: "Phụ", default: false },
    ];
    let qrStatusPayload = { state: "waiting", client: "pc", qr_image: "data:image/png;base64,RELOG1", countdown: 90 };

    const { hook, document, intervals } = loadZaloApp({
      fetch: async (url, init = {}) => {
        const u = String(url);
        if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
        if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ login: true, uid: "111", client: "web", engine: {} }) };
        if (u.startsWith("/api/accounts")) return { ok: true, status: 200, json: async () => ({ accounts: accountsList }) };
        if (u.startsWith("/api/qr/new")) {
          qrPosts.push(JSON.parse(init.body || "{}"));
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (u.startsWith("/api/qr/status")) return { ok: true, status: 200, json: async () => qrStatusPayload };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    await flushMicrotasks();
    const accsEl = await hook.setAccounts();
    document.body.replaceChildren(accsEl);

    const rows = findAll(accsEl, (n) => String(n.className || "").split(/\s+/).includes("acc-row"));
    assert.equal(rows.length, 2);
    assert.equal(rows[0].querySelectorAll('[data-relogin="pc"]').length, 0, "logged-in row must not render relogin button");
    const reloginPcBtn = rows[1].querySelector('[data-relogin="pc"]');
    const reloginWebBtn = rows[1].querySelector('[data-relogin="web"]');
    assert.ok(reloginPcBtn, "expected 'Đăng nhập lại (PC)' button on logged-out row");
    assert.ok(reloginWebBtn, "expected 'Đăng nhập lại (Web)' button on logged-out row");
    assert.equal(collectText(reloginPcBtn), "Đăng nhập lại (PC)");
    assert.equal(collectText(reloginWebBtn), "Đăng nhập lại (Web)");

    // Click Đăng nhập lại (PC)
    reloginPcBtn.click();
    await flushMicrotasks();
    assert.deepEqual(qrPosts, [{ client: "pc", add: true }]);
    assert.match(collectText(findById(accsEl, "acc-qr-banner")), /Đăng nhập lại «Phụ» kiểu PC/);
    const t1 = Array.from(intervals.values()).filter((x) => x.ms === 3000 && !x.cleared).at(-1);
    assert.ok(t1 && !t1.cleared);

    // Expire -> #acc-qr-again shown -> click retries PC + add:true
    qrStatusPayload = { state: "expired", client: "pc" };
    await t1.fn();
    await flushMicrotasks();
    assert.equal(t1.cleared, true);
    const againBtn = findById(accsEl, "acc-qr-again");
    assert.ok(againBtn);
    assert.equal(againBtn.hidden, false);

    qrStatusPayload = { state: "waiting", client: "pc", qr_image: "data:image/png;base64,RELOG2", countdown: 90 };
    againBtn.click();
    await flushMicrotasks();
    assert.deepEqual(qrPosts, [{ client: "pc", add: true }, { client: "pc", add: true }]);

    // Done -> note shows 'Đã đăng nhập kiểu PC', account #2 shows PC and account #1 stays Web
    accountsList = [
      { uid: "111", phonenum: "0900000001", login: true, client: "web", label: "Chính", default: true },
      { uid: "222", phonenum: "0900000002", login: true, client: "pc", label: "Phụ", default: false },
    ];
    qrStatusPayload = { state: "done", client: "pc", phonenum: "0900000002" };
    const t2 = Array.from(intervals.values()).filter((x) => x.ms === 3000 && !x.cleared).at(-1);
    await t2.fn();
    await flushMicrotasks();

    assert.match(collectText(accsEl), /Đã đăng nhập kiểu PC/);
    const updatedRows = findAll(accsEl, (n) => String(n.className || "").split(/\s+/).includes("acc-row"));
    assert.match(collectText(updatedRows[0]), /Đã đăng nhập kiểu Web/);
    assert.match(collectText(updatedRows[1]), /Đã đăng nhập kiểu PC/);
  });

  it("Test 4 (static/app.js classic): requires client, startQr('pc') sends client, #btn-qr-again retries PC, loadMain renders #who", async () => {
    const html = fs.readFileSync(path.join(ROOT, "static/app.html"), "utf8");
    assert.match(html, /id="btn-qr-web"[^>]*data-client="web"/);
    assert.match(html, /id="btn-qr-pc"[^>]*data-client="pc"/);

    const qrPosts = [];
    let statusPayload = { login: false };
    let qrStatusPayload = { state: "waiting", client: "pc", countdown: 90 };

    const { api, getEl, intervals } = loadLegacyApp({
      fetch: async (url, init = {}) => {
        const u = String(url);
        if (u === "/api/app/status") return { ok: true, status: 200, json: async () => ({ desktop: "" }) };
        if (u === "/api/status") return { ok: true, status: 200, json: async () => statusPayload };
        if (u === "/api/qr/new") {
          qrPosts.push(JSON.parse(init.body || "{}"));
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (u === "/api/qr/status") return { ok: true, status: 200, json: async () => qrStatusPayload };
        if (u === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
        if (u === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    await flushMicrotasks();

    // 1. startQr() without client refuses to call /api/qr/new
    api.startQr();
    await flushMicrotasks();
    assert.equal(qrPosts.length, 0);
    assert.match(getEl("qr-status").textContent, /Web hoặc PC/);

    // 2. startQr("pc") sends {"client":"pc"}
    api.startQr("pc");
    await flushMicrotasks();
    assert.deepEqual(qrPosts, [{ client: "pc" }]);
    const firstInt = Array.from(intervals.values()).at(-1);
    assert.ok(firstInt && !firstInt.cleared);

    // 3. Expired + #btn-qr-again retries {"client":"pc"}
    qrStatusPayload = { state: "expired", client: "pc" };
    await firstInt.fn();
    await flushMicrotasks();
    assert.equal(firstInt.cleared, true);
    assert.equal(getEl("btn-qr-again").style.display, "");

    qrStatusPayload = { state: "waiting", client: "pc" };
    getEl("btn-qr-again").click();
    await flushMicrotasks();
    assert.deepEqual(qrPosts, [{ client: "pc" }, { client: "pc" }]);
    const secondInt = Array.from(intervals.values()).at(-1);
    if (secondInt) secondInt.cleared = true;

    // 4. loadMain renders "Đã đăng nhập kiểu PC" in #who
    statusPayload = { login: true, client: "pc", phonenum: "0900000002", sync: "running", engine: { detail: "Sẵn sàng" } };
    await api.loadMain();
    await flushMicrotasks();
    assert.equal(getEl("who").textContent, "Đã đăng nhập kiểu PC: 0900000002");
  });
});
