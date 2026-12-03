// Tra cứu bạn bè theo số điện thoại (RALO-TRIEN-KHAI-1-12):
// 1. phoneLookupProfile trích uid/tên/avatar từ đủ hình dạng hồ sơ trả về.
// 2. lookupPhoneByNumber gọi đúng /api/svc/get_user_by_phone, nhận 429 giới hạn 312/313,
//    không gọi mạng khi thiếu số.
// 3. Trang Bạn bè hiện thẻ tra cứu (trang Nhóm thì không); bấm Tra cứu hiện hồ sơ,
//    gặp 429 hiện thông báo giới hạn + nút tắt nhắc giới hạn.
// Khung mock DOM/sandbox sao theo tests/p0_webui_test.cjs (cùng app.js thật chạy trong VM).
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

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
  const fetchImpl = opts.fetch || (async () => ({ ok: true, status: 200, json: async () => ({}), text: async () => "{}" }));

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
    innerWidth: 1280,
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
  return { sandbox, elements, getEl, eventSources };
}

function loadApp(fetchImpl) {
  const sseSrc = read("static/zalo/sse.js");
  const appSrc = read("static/zalo/app.js");
  const env = makeSandbox({ fetch: fetchImpl });
  vm.runInContext(sseSrc, env.sandbox);
  let hook = null;
  env.sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, env.sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");
  return { ...env, hook };
}

const flush = () => new Promise((resolve) => setImmediate(resolve));
// Đưa object từ VM về realm của host để deepStrictEqual so được (khác Object.prototype).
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

const PROFILE_BODY = { ok: true, action: "get_user_by_phone", data: { userId: "123", displayName: "Bạn Mẫu", avatar: "https://example.invalid/av.jpg" } };

test("1. phoneLookupProfile trích uid/tên/avatar từ đủ hình dạng hồ sơ", () => {
  const { hook } = loadApp();
  assert.deepEqual(plain(hook.phoneLookupProfile({ userId: "123", displayName: "Bạn Mẫu", avatar: "https://example.invalid/av.jpg" })),
    { uid: "123", name: "Bạn Mẫu", avatar: "https://example.invalid/av.jpg" });
  assert.deepEqual(plain(hook.phoneLookupProfile({ uid: 456, zaloName: "Tên Zalo" })),
    { uid: "456", name: "Tên Zalo", avatar: "" });
  assert.deepEqual(plain(hook.phoneLookupProfile({ username: "chi_user" })),
    { uid: "", name: "chi_user", avatar: "" });
  assert.equal(hook.phoneLookupProfile(null), null);
  assert.equal(hook.phoneLookupProfile([]), null);
  assert.equal(hook.phoneLookupProfile({}), null);
  assert.equal(hook.phoneLookupProfile({ userId: "" }), null);
});

test("2. lookupPhoneByNumber gọi đúng action, nhận 429 giới hạn, không gọi mạng khi thiếu số", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const { hook } = loadApp(router.fetchImpl);

  const ok = await hook.lookupPhoneByNumber(" 090 123 4567 ");
  assert.equal(ok.ok, true);
  assert.deepEqual(plain(ok.profile), { uid: "123", name: "Bạn Mẫu", avatar: "https://example.invalid/av.jpg" });
  const phoneCalls = () => router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone"));
  assert.equal(phoneCalls().length, 1);
  assert.equal(JSON.parse(phoneCalls()[0].body).phone, "0901234567");

  const empty = await hook.lookupPhoneByNumber("   ");
  assert.deepEqual(plain(empty), { ok: false, error: "thieu_so_dien_thoai" });
  assert.equal(phoneCalls().length, 1, "thiếu số thì không gọi mạng");

  const limited = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 429, body: { error: "tim_kiem_sdt_bi_gioi_han", retry_after_seconds: 60 } }],
  ]);
  const limitedApp = loadApp(limited.fetchImpl);
  const r429 = await limitedApp.hook.lookupPhoneByNumber("0901234567");
  assert.deepEqual(plain(r429), { ok: false, error: "tim_kiem_sdt_bi_gioi_han", retryAfter: 60 });

  const errApp = loadApp(makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 502, body: { error: "outer error_code=114" } }],
  ]).fetchImpl);
  const r502 = await errApp.hook.lookupPhoneByNumber("0901234567");
  assert.equal(r502.ok, false);
  assert.equal(r502.error, "outer error_code=114");
});

async function renderFriendsPage(fetchImpl, friends = []) {
  const env = loadApp(fetchImpl);
  env.hook.S.cmenu = "friends";
  env.hook.S.friends = friends;
  env.hook.S.groups = [];
  env.hook.S.q = "";
  env.hook.S.csort = "az";
  env.hook.S.contactsErr = "";
  await env.hook.renderContactsPage();
  await flushAll();
  return env;
}

test("3. Trang Bạn bè hiện thẻ tra cứu; bấm Tra cứu hiện hồ sơ + Sao chép UID", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const { hook, getEl } = await renderFriendsPage(router.fetchImpl);
  const box = getEl("contacts-page");
  const card = findIn(box, (n) => n.id === "phone-lookup-card");
  assert.ok(card, "trang Bạn bè phải có thẻ tra cứu theo SĐT");
  assert.ok(collectText(card).includes("Tra cứu theo số điện thoại"));
  const input = findIn(card, (n) => n.tagName === "INPUT" && String(n.placeholder || "").includes("Số điện thoại"));
  assert.ok(input, "thẻ phải có ô nhập số điện thoại");
  const btn = findButton(card, "Tra cứu");
  assert.ok(btn, "thẻ phải có nút Tra cứu");

  input.value = "0901234567";
  btn.click();
  await flushAll();
  const text = collectText(card);
  assert.ok(text.includes("Bạn Mẫu"), text);
  assert.ok(text.includes("123"), text);
  assert.ok(findButton(card, "Sao chép UID"), "phải có nút Sao chép UID");
  assert.equal(findButton(card, "Nhắn tin"), null, "số chưa phải bạn thì chưa có nút Nhắn tin");
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 1);
});

test("4. Số đã là bạn thì có nút Nhắn tin; trang Nhóm không có thẻ tra cứu", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const friend = { id: "123", type: "user", name: "Bạn Mẫu", avatar: "" };
  const env = await renderFriendsPage(router.fetchImpl, [friend]);
  const card = findIn(env.getEl("contacts-page"), (n) => n.id === "phone-lookup-card");
  assert.ok(card);
  const input = findIn(card, (n) => n.tagName === "INPUT" && String(n.placeholder || "").includes("Số điện thoại"));
  input.value = "0901234567";
  findButton(card, "Tra cứu").click();
  await flushAll();
  assert.ok(findButton(card, "Nhắn tin"), "số đã là bạn thì có nút Nhắn tin");

  const groupsEnv = loadApp(router.fetchImpl);
  groupsEnv.hook.S.cmenu = "groups";
  groupsEnv.hook.S.friends = [friend];
  groupsEnv.hook.S.groups = [];
  groupsEnv.hook.S.q = "";
  groupsEnv.hook.S.csort = "az";
  groupsEnv.hook.S.contactsErr = "";
  await groupsEnv.hook.renderContactsPage();
  await flushAll();
  assert.equal(findIn(groupsEnv.getEl("contacts-page"), (n) => n.id === "phone-lookup-card"), null, "trang Nhóm không có thẻ tra cứu");
});

test("5. Gặp 429 thì hiện thông báo giới hạn + nút tắt nhắc giới hạn", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 429, body: { error: "tim_kiem_sdt_bi_gioi_han", retry_after_seconds: 60 } }],
    ["/api/svc/disable_limit_search_phone_reminder", { status: 200, body: { ok: true, action: "disable_limit_search_phone_reminder", data: {} } }],
  ]);
  const { hook, getEl } = await renderFriendsPage(router.fetchImpl);
  const card = findIn(getEl("contacts-page"), (n) => n.id === "phone-lookup-card");
  assert.ok(card);
  const input = findIn(card, (n) => n.tagName === "INPUT" && String(n.placeholder || "").includes("Số điện thoại"));
  input.value = "0901234567";
  findButton(card, "Tra cứu").click();
  await flushAll();
  const text = collectText(card);
  assert.ok(text.includes("vượt giới hạn tra cứu"), text);
  assert.ok(text.includes("1 phút"), text);
  const offBtn = findButton(card, "Tắt nhắc giới hạn tìm kiếm");
  assert.ok(offBtn, "phải có nút tắt nhắc giới hạn khi gặp 429");
  offBtn.click();
  await flushAll();
  const offCall = router.calls.find((c) => c.url.includes("/api/svc/disable_limit_search_phone_reminder"));
  assert.ok(offCall, "bấm nút phải gọi disable_limit_search_phone_reminder");
  assert.equal(JSON.parse(offCall.body).confirm, true);
});
