// Tra cứu bạn bè theo số điện thoại (RALO-TRIEN-KHAI-1-12):
// 1. phoneLookupProfile trích uid/tên/avatar từ đủ hình dạng hồ sơ trả về.
// 2. lookupPhoneByNumber gọi đúng /api/svc/get_user_by_phone, nhận 429 giới hạn 312/313,
//    không gọi mạng khi thiếu số hoặc số không hợp lệ.
// 3. Trang Bạn bè dùng chung một ô tìm (#contacts-search-input), hiện thẻ tra cứu
//    (#phone-lookup-card) và nút #phone-lookup-trigger khi nhập SĐT hợp lệ (trang Nhóm thì không);
//    bấm nút mới gọi tra cứu, gặp 429 hiện thông báo giới hạn + nút tắt nhắc giới hạn.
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
      click() { for (const fn of this.listeners.click || []) fn({ currentTarget: this, target: this, preventDefault() {}, stopPropagation() {} }); },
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

  const invalid = await hook.lookupPhoneByNumber("Nguyễn Thử");
  assert.deepEqual(plain(invalid), { ok: false, error: "so_dien_thoai_khong_hop_le" });
  assert.equal(phoneCalls().length, 1, "nhập tên không phải SĐT thì không gọi mạng");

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

async function typeContactQuery(box, val) {
  const input = findIn(box, (n) => n.tagName === "INPUT" && (n.id === "contacts-search-input" || n.type === "search"));
  assert.ok(input, "phải có ô tìm duy nhất #contacts-search-input (type=search)");
  input.value = val;
  for (const fn of input.listeners.input || []) fn({ target: input });
  await flushAll();
  return findIn(box, (n) => n.tagName === "INPUT" && (n.id === "contacts-search-input" || n.type === "search"));
}

test("3. Trang Bạn bè gõ SĐT vào ô tìm hiện thẻ tra cứu; bấm Tìm theo số hiện hồ sơ + Sao chép UID", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const { getEl } = await renderFriendsPage(router.fetchImpl);
  const box = getEl("contacts-page");
  assert.equal(findIn(box, (n) => n.id === "phone-lookup-card"), null, "chưa nhập SĐT thì chưa hiện thẻ tra cứu");
  assert.equal(findIn(box, (n) => n.id === "phone-lookup-input"), null, "không còn ô nhập SĐT riêng");
  assert.equal(collectText(box).includes("Tra cứu theo số điện thoại"), false, "không còn tiêu đề Tra cứu theo số điện thoại");
  assert.equal(findButton(box, "Thêm bạn bằng số điện thoại"), null, "không còn nút Thêm bạn bằng số điện thoại");

  await typeContactQuery(box, "0901234567");
  const card = findIn(box, (n) => n.id === "phone-lookup-card");
  assert.ok(card, "trang Bạn bè khi nhập SĐT hợp lệ phải có #phone-lookup-card");
  const trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.ok(trigger, "thẻ phải có nút #phone-lookup-trigger");
  assert.ok(collectText(trigger).includes("Tìm theo số 0901234567"), collectText(trigger));
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 0, "chưa bấm nút thì chưa gọi mạng");

  trigger.click();
  await flushAll();
  const text = collectText(card);
  assert.ok(text.includes("Bạn Mẫu"), text);
  assert.ok(text.includes("123"), text);
  assert.ok(findButton(card, "Sao chép UID"), "phải có nút Sao chép UID");
  assert.equal(findButton(card, "Nhắn tin"), null, "số chưa phải bạn thì chưa có nút Nhắn tin");
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 1);
});

test("4. Số đã là bạn thì có nút Nhắn tin; trang Nhóm không có thẻ tra cứu dù có SĐT", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
  ]);
  const friend = { id: "123", type: "user", name: "Bạn Mẫu", avatar: "" };
  const env = await renderFriendsPage(router.fetchImpl, [friend]);
  const box = env.getEl("contacts-page");
  await typeContactQuery(box, "0901234567");
  const card = findIn(box, (n) => n.id === "phone-lookup-card");
  assert.ok(card);
  const trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0901234567"));
  trigger.click();
  await flushAll();
  assert.ok(findButton(card, "Nhắn tin"), "số đã là bạn thì có nút Nhắn tin");

  const groupsEnv = loadApp(router.fetchImpl);
  groupsEnv.hook.S.cmenu = "groups";
  groupsEnv.hook.S.friends = [friend];
  groupsEnv.hook.S.groups = [];
  groupsEnv.hook.S.q = "0901234567";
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
  const { getEl } = await renderFriendsPage(router.fetchImpl);
  const box = getEl("contacts-page");
  await typeContactQuery(box, "0901234567");
  const card = findIn(box, (n) => n.id === "phone-lookup-card");
  assert.ok(card);
  const trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0901234567"));
  trigger.click();
  await flushAll();
  const text = collectText(card);
  assert.ok(text.includes("Đã vượt giới hạn tra cứu theo số điện thoại (máy chủ giới hạn 312/313)"), text);
  assert.equal(/zalo/i.test(text), false, text);
  assert.ok(text.includes("1 phút"), text);
  const offBtn = findButton(card, "Tắt nhắc giới hạn tìm kiếm");
  assert.ok(offBtn, "phải có nút tắt nhắc giới hạn khi gặp 429");
  offBtn.click();
  await flushAll();
  const offCall = router.calls.find((c) => c.url.includes("/api/svc/disable_limit_search_phone_reminder"));
  assert.ok(offCall, "bấm nút phải gọi disable_limit_search_phone_reminder");
  assert.equal(JSON.parse(offCall.body).confirm, true);
});

test("6. phoneLookupProfile hỗ trợ khóa snake_case, lọc bizPkg rỗng và chặn URL ảnh không phải http(s)", async () => {
  const { hook } = loadApp();
  assert.deepEqual(
    plain(hook.phoneLookupProfile({
      uid: "987",
      display_name: "Tên Snake",
      avatar: "https://example.invalid/a.jpg",
      cover: "https://example.invalid/c.jpg",
      isEnterpriseAccount: true,
    })),
    {
      uid: "987",
      name: "Tên Snake",
      avatar: "https://example.invalid/a.jpg",
      cover: "https://example.invalid/c.jpg",
      isBusiness: true,
    }
  );
  assert.deepEqual(
    plain(hook.phoneLookupProfile({
      uid: "654",
      zalo_name: "Zalo Snake",
      bizPkg: { label: "Business", pkgId: 2 },
    })),
    { uid: "654", name: "Zalo Snake", avatar: "", isBusiness: true }
  );
  assert.deepEqual(
    plain(hook.phoneLookupProfile({
      uid: "321",
      display_name: "Không Biz",
      isEnterpriseAccount: false,
      bizPkg: { label: null, pkgId: 0 },
    })),
    { uid: "321", name: "Không Biz", avatar: "" }
  );

  for (const [badAvatar, badCover] of [
    ["javascript:alert(1)", "/local.png"],
    ["/local.png", "javascript:alert(1)"],
  ]) {
    const router = makeFetchRouter([
      ["/api/svc/get_user_by_phone", {
        status: 200,
        body: {
          ok: true,
          data: {
            uid: "777",
            display_name: "Ảnh Không Hợp Lệ",
            avatar: badAvatar,
            cover: badCover,
          },
        },
      }],
    ]);
    const { getEl } = await renderFriendsPage(router.fetchImpl);
    const box = getEl("contacts-page");
    await typeContactQuery(box, "0901234567");
    const card = findIn(box, (n) => n.id === "phone-lookup-card");
    const trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
    assert.ok(trigger);
    trigger.click();
    await flushAll();
    const toggle = findIn(card, (n) => n.role === "button" && String(n.className || "").includes("cname"));
    assert.ok(toggle, "phải có dòng kết quả để mở rộng");
    toggle.click();
    await flushAll();
    const profileCard = findIn(card, (n) => n.id === "phone-lookup-profile");
    assert.ok(profileCard, "phải mở thẻ hồ sơ");
    const imgWithSrc = findIn(card, (n) => n.tagName === "IMG" && Boolean(n.src));
    assert.equal(imgWithSrc, null, `không được render <img> có src với ${badAvatar} / ${badCover}`);
  }
});

test("7. Kết quả tra cứu và ô tìm giữ nguyên qua renderContactsPage/refreshPeople, chỉ xóa khi xóa input hoặc tra số khác", async () => {
  let reqIdx = 0;
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", () => {
      reqIdx += 1;
      if (reqIdx === 1) {
        return { status: 200, body: PROFILE_BODY };
      }
      return {
        status: 200,
        body: { ok: true, data: { uid: "999", display_name: "Người Khác", avatar: "" } },
      };
    }],
  ]);
  const env = await renderFriendsPage(router.fetchImpl);
  env.hook.S.tab = "contacts";

  const box = env.getEl("contacts-page");
  await typeContactQuery(box, "0901234567");
  let card = findIn(box, (n) => n.id === "phone-lookup-card");
  let trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0901234567"));
  trigger.click();
  await flushAll();
  assert.ok(collectText(card).includes("Bạn Mẫu"));

  await env.hook.renderContactsPage();
  await env.hook.renderContactsPage();
  env.hook.refreshPeople();
  env.hook.refreshPeople();
  await flushAll();

  card = findIn(box, (n) => n.id === "phone-lookup-card");
  let input = findIn(box, (n) => n.tagName === "INPUT" && n.type === "search");
  assert.equal(input.value, "0901234567", "ô tìm không được bị xóa khi render lại");
  assert.ok(collectText(card).includes("Bạn Mẫu"), "kết quả tra cứu không được biến mất khi render lại");

  // Gõ số mới nhưng chưa bấm Tìm theo số -> giữ kết quả cũ + resultPhone, chưa gọi lại mạng
  input = await typeContactQuery(box, "0912345678");
  card = findIn(box, (n) => n.id === "phone-lookup-card");
  trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.equal(input.value, "0912345678");
  assert.equal(env.hook.S.phoneLookup.resultPhone, "0901234567");
  assert.ok(collectText(card).includes("Bạn Mẫu"), "gõ số mới chưa bấm nút vẫn giữ kết quả cũ");
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 1);
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0912345678"));

  // Bấm Tìm theo số mới -> thay thế kết quả cũ
  trigger.click();
  await flushAll();
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 2);
  assert.ok(collectText(card).includes("Người Khác"));
  assert.equal(collectText(card).includes("Bạn Mẫu"), false);

  // Người dùng xóa rỗng ô tìm -> xóa sạch profile, phone, resultPhone và ẩn #phone-lookup-card
  await typeContactQuery(box, "");
  assert.equal(env.hook.S.phoneLookup.profile, null);
  assert.equal(env.hook.S.phoneLookup.phone, "");
  assert.equal(env.hook.S.phoneLookup.resultPhone, "");
  assert.equal(findIn(box, (n) => n.id === "phone-lookup-card"), null);
});

test("8. Bấm dòng kết quả mở thẻ hồ sơ trong trang, hỗ trợ Kết bạn (hủy/xác nhận) và Nhắn tin", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", {
      status: 200,
      body: {
        ok: true,
        data: {
          uid: "555",
          display_name: "Người Lạ Biz",
          avatar: "https://example.invalid/av555.jpg",
          cover: "https://example.invalid/cov555.jpg",
          isEnterpriseAccount: true,
          bizPkg: { label: "Biz", pkgId: 1 },
        },
      },
    }],
    ["/api/svc/send_friend_request", { status: 200, body: { ok: true, action: "send_friend_request", data: {} } }],
  ]);
  const env = await renderFriendsPage(router.fetchImpl);
  env.hook.S.tab = "contacts";

  const box = env.getEl("contacts-page");
  await typeContactQuery(box, "0900000001");
  let card = findIn(box, (n) => n.id === "phone-lookup-card");
  const trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0900000001"));
  trigger.click();
  await flushAll();

  assert.equal(findIn(card, (n) => n.id === "phone-lookup-profile"), null, "chưa bấm dòng thì chưa mở thẻ hồ sơ");
  const rowToggle = findIn(card, (n) => n.role === "button" && String(n.className || "").includes("cname"));
  assert.ok(rowToggle, "phải có vùng bấm mở rộng trên dòng kết quả");
  rowToggle.click();
  await flushAll();

  assert.equal(env.hook.S.tab, "contacts", "mở thẻ hồ sơ vẫn ở nguyên trang Danh bạ");
  let profileCard = findIn(card, (n) => n.id === "phone-lookup-profile");
  assert.ok(profileCard, "phải hiện #phone-lookup-profile");

  const coverImg = findIn(profileCard, (n) => n.tagName === "IMG" && String(n.className || "").includes("phone-profile-cover-img"));
  assert.ok(coverImg, "phải có ảnh bìa <img>");
  assert.equal(coverImg.src, "https://example.invalid/cov555.jpg");

  const avWrap = findIn(profileCard, (n) => String(n.className || "").includes("phone-profile-av"));
  assert.ok(avWrap, "phải có vùng ảnh đại diện lớn");
  const avLarge = findIn(avWrap, (n) => String(n.className || "").includes("xl"));
  assert.ok(avLarge, "ảnh đại diện phải có kích thước lớn (xl)");
  const avImg = findIn(avLarge, (n) => n.tagName === "IMG");
  assert.ok(avImg && avImg.src === "https://example.invalid/av555.jpg");

  assert.ok(collectText(profileCard).includes("Người Lạ Biz"));
  const bizBadge = findIn(profileCard, (n) => String(n.className || "").includes("phone-biz-badge"));
  assert.ok(bizBadge && collectText(bizBadge).includes("Business"), "phải có nhãn Business");

  assert.ok(findButton(profileCard, "Nhắn tin"), "thẻ hồ sơ phải có nút Nhắn tin");
  const addBtn = findButton(profileCard, "Kết bạn");
  assert.ok(addBtn, "thẻ hồ sơ phải có nút Kết bạn");

  // Hủy confirm -> không gọi send_friend_request
  env.sandbox.confirm = () => false;
  addBtn.click();
  await flushAll();
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/send_friend_request")).length, 0);
  assert.ok(findButton(profileCard, "Kết bạn"), "khi hủy xác nhận nút vẫn là Kết bạn");

  // Đồng ý confirm -> gọi send_friend_request, toast thành công, đổi thành Đã gửi lời mời và giữ qua renderContactsPage
  env.sandbox.confirm = () => true;
  findButton(profileCard, "Kết bạn").click();
  await flushAll();
  const reqCalls = router.calls.filter((c) => c.url.includes("/api/svc/send_friend_request"));
  assert.equal(reqCalls.length, 1);
  assert.deepEqual(JSON.parse(reqCalls[0].body), { user_id: "555" });
  const toastEl = env.getEl("toast");
  assert.equal(toastEl.hidden, false);
  assert.ok(toastEl.textContent.includes("Đã gửi lời mời kết bạn"), toastEl.textContent);
  profileCard = findIn(card, (n) => n.id === "phone-lookup-profile");
  assert.ok(profileCard, "thẻ hồ sơ vẫn hiển thị sau khi gửi lời mời");
  assert.ok(findButton(profileCard, "Đã gửi lời mời"), "nút phải đổi thành Đã gửi lời mời");

  await env.hook.renderContactsPage();
  await flushAll();
  card = findIn(env.getEl("contacts-page"), (n) => n.id === "phone-lookup-card");
  profileCard = findIn(card, (n) => n.id === "phone-lookup-profile");
  assert.ok(profileCard, "thẻ hồ sơ vẫn mở sau renderContactsPage");
  assert.ok(findButton(profileCard, "Đã gửi lời mời"), "trạng thái Đã gửi lời mời phải giữ sau renderContactsPage");

  // Bấm Nhắn tin -> mở cuộc trò chuyện với uid và chuyển sang tab chats
  findButton(profileCard, "Nhắn tin").click();
  await flushAll();
  assert.equal(env.hook.S.cur && env.hook.S.cur.id, "555");
  assert.equal(env.hook.S.tab, "chats");
});

test("9. formatPhoneDisplay và giao diện hiển thị +84 900 000 001 cho các biến thể số VN", async () => {
  const variants = ["0900000001", "+84900000001", "84900000001", "090 000 0001"];
  const { hook } = loadApp();
  for (const v of variants) {
    assert.equal(hook.formatPhoneDisplay(v), "+84 900 000 001", `formatPhoneDisplay(${v})`);
  }

  for (const v of variants) {
    const router = makeFetchRouter([
      ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
    ]);
    const { getEl } = await renderFriendsPage(router.fetchImpl);
    const box = getEl("contacts-page");
    await typeContactQuery(box, v);
    const card = findIn(box, (n) => n.id === "phone-lookup-card");
    const trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
    assert.ok(trigger && collectText(trigger).includes("Tìm theo số " + v));
    trigger.click();
    await flushAll();

    const row = findIn(card, (n) => String(n.className || "").includes("phone-lookup-row"));
    assert.ok(row && collectText(row).includes("+84 900 000 001"), `dòng kết quả cho ${v}`);
    const rowToggle = findIn(row, (n) => n.role === "button" && String(n.className || "").includes("cname"));
    rowToggle.click();
    await flushAll();
    const profileCard = findIn(card, (n) => n.id === "phone-lookup-profile");
    assert.ok(profileCard && collectText(profileCard).includes("+84 900 000 001"), `thẻ hồ sơ cho ${v}`);
  }
});

test("10. Gõ số mới nhưng chưa bấm Tìm theo số rồi vẽ lại không gắn nhầm SĐT mới vào hồ sơ cũ", async () => {
  let reqIdx = 0;
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", () => {
      reqIdx += 1;
      if (reqIdx === 1) {
        return { status: 200, body: PROFILE_BODY };
      }
      return {
        status: 200,
        body: { ok: true, data: { uid: "999", display_name: "Chủ Số Mới", avatar: "" } },
      };
    }],
  ]);
  const env = await renderFriendsPage(router.fetchImpl);
  env.hook.S.tab = "contacts";

  const box = env.getEl("contacts-page");
  await typeContactQuery(box, "0901234567");
  let card = findIn(box, (n) => n.id === "phone-lookup-card");
  let trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0901234567"));
  trigger.click();
  await flushAll();

  const rowToggle = findIn(card, (n) => n.role === "button" && String(n.className || "").includes("cname"));
  assert.ok(rowToggle, "phải có vùng bấm mở rộng trên dòng kết quả");
  rowToggle.click();
  await flushAll();

  let row = findIn(card, (n) => String(n.className || "").includes("phone-lookup-row"));
  let profileCard = findIn(card, (n) => n.id === "phone-lookup-profile");
  assert.ok(row && collectText(row).includes("+84 901 234 567"));
  assert.ok(profileCard && collectText(profileCard).includes("+84 901 234 567"));

  // Gõ số mới nhưng chưa bấm Tìm theo số
  await typeContactQuery(box, "0900000001");

  // Vẽ lại trang danh bạ trước khi tra số mới
  env.hook.refreshPeople();
  await env.hook.renderContactsPage();
  await flushAll();

  card = findIn(box, (n) => n.id === "phone-lookup-card");
  const input = findIn(box, (n) => n.tagName === "INPUT" && n.type === "search");
  row = findIn(card, (n) => String(n.className || "").includes("phone-lookup-row"));
  profileCard = findIn(card, (n) => n.id === "phone-lookup-profile");

  assert.equal(input.value, "0900000001", "ô tìm phải giữ số đang gõ");
  assert.equal(router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone")).length, 1, "chưa bấm nút thì không gọi mạng lại");
  assert.equal(env.hook.S.phoneLookup.phone, "0900000001");
  assert.equal(env.hook.S.phoneLookup.resultPhone, "0901234567");
  assert.ok(row && collectText(row).includes("Bạn Mẫu"));
  assert.ok(collectText(row).includes("+84 901 234 567"));
  assert.equal(collectText(row).includes("+84 900 000 001"), false, "dòng kết quả cũ không được hiện SĐT mới");
  assert.ok(profileCard && collectText(profileCard).includes("Bạn Mẫu"));
  assert.ok(collectText(profileCard).includes("+84 901 234 567"));
  assert.equal(collectText(profileCard).includes("+84 900 000 001"), false, "thẻ hồ sơ cũ không được hiện SĐT mới");

  // Bấm Tìm theo số cho số mới
  trigger = findIn(card, (n) => n.id === "phone-lookup-trigger");
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0900000001"));
  trigger.click();
  await flushAll();

  const phoneCalls = router.calls.filter((c) => c.url.includes("/api/svc/get_user_by_phone"));
  assert.equal(phoneCalls.length, 2);
  assert.equal(JSON.parse(phoneCalls[1].body).phone, "0900000001");
  assert.equal(env.hook.S.phoneLookup.resultPhone, "0900000001");
  assert.ok(collectText(card).includes("Chủ Số Mới"));
  assert.ok(collectText(card).includes("+84 900 000 001"));
  assert.equal(collectText(card).includes("+84 901 234 567"), false);

  // Xóa rỗng ô tìm -> xóa sạch profile, phone, resultPhone và ẩn #phone-lookup-card
  await typeContactQuery(box, "");
  assert.equal(env.hook.S.phoneLookup.profile, null);
  assert.equal(env.hook.S.phoneLookup.phone, "");
  assert.equal(env.hook.S.phoneLookup.resultPhone, "");
  assert.equal(findIn(box, (n) => n.id === "phone-lookup-card"), null);
});


test("11. Business phải hiện tên ngành từ cấu hình đăng nhập, không lấy API riêng tư", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: { data: { userId: "biz-fake", displayName: "Cửa hàng giả", bizPkg: { pkgId: 0 }, isEnterpriseAccount: 0 } } }],
    ["/api/svc/get_user_info", { status: 200, body: { data: { changed_profiles: { "biz-fake": { bizPkg: { pkgId: 2, label: { vi: "Business" } } } } } } }],
    ["/api/svc/get_biz_account", { status: 200, body: { data: { biz: { cate: 42 } } } }],
    // Gateway chỉ công bố cate_shop đã chọn từ features.ba_config.extra của getLoginInfo.
    ["/api/status", { status: 200, body: { login: true, uid: "owner-fake", business_categories: [{ id: 42, vi: "Mua sắm & Bán lẻ" }] } }],
    ["/api/svc/get_settings", { status: 200, body: { data: { show_online_status: 1, display_seen_status: 1 } } }],
  ]);
  const env = await renderFriendsPage(router.fetchImpl);
  const box = env.getEl("contacts-page");
  await typeContactQuery(box, "0900000001");
  const card = findIn(box, n => n.id === "phone-lookup-card");
  const trigger = findIn(card, n => n.id === "phone-lookup-trigger");
  assert.ok(trigger && collectText(trigger).includes("Tìm theo số 0900000001"));
  trigger.click(); await flushAll(20);
  assert.equal(router.calls.some(c => c.url.includes("/api/svc/get_settings")), false, "get_settings chỉ trả cài đặt riêng tư");
  assert.ok(router.calls.some(c => c.url === "/api/status"), "lấy danh mục từ cấu hình đăng nhập đã lọc của gateway");
  assert.ok(collectText(card).includes("Business · Mua sắm & Bán lẻ"));
  const calls = router.calls.filter(c => /get_user_info|get_biz_account/.test(c.url));
  assert.equal(JSON.parse(calls[0].body).user_id, "biz-fake");
  assert.equal(JSON.parse(calls[1].body).friendId, "biz-fake");
});

test("12. Thiếu dữ liệu Business hoặc lỗi bổ sung không mất hồ sơ, không đoán ngành", async () => {
  const router = makeFetchRouter([
    ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
    ["/api/svc/get_user_info", { status: 502, body: { error: "unavailable" } }],
    ["/api/svc/get_biz_account", { status: 502, body: { error: "unavailable" } }],
  ]);
  const { hook } = loadApp(router.fetchImpl);
  const r = await hook.lookupPhoneByNumber("0900000001");
  assert.equal(r.ok, true); assert.equal(r.profile.name, "Bạn Mẫu");
  assert.equal(r.profile.isBusiness, undefined); assert.equal(r.profile.businessCategory, undefined);
});

test("13. Thẻ hồ sơ giới hạn 28rem, canh giữa, bìa 16/9 trên mọi bề rộng", () => {
  const css = read("static/zalo/app.css");
  assert.match(css, /\.phone-profile-card\s*\{[^}]*max-width:\s*28rem/);
  assert.match(css, /\.phone-profile-card\s*\{[^}]*margin:\s*0\.5rem auto 0/);
  assert.match(css, /\.phone-profile-cover\s*\{[^}]*aspect-ratio:\s*16\s*\/\s*9/);
  assert.doesNotMatch(css, /\.phone-profile-cover\s*\{[^}]*height:\s*7rem/);
});


test("14. cate chưa có tên không đoán ngành; biz rỗng không thành Business", async () => {
  for (const [cate, pkgId] of [[0, 0], [42, 0], [42, 2]]) {
    const router = makeFetchRouter([
      ["/api/svc/get_user_by_phone", { status: 200, body: PROFILE_BODY }],
      ["/api/svc/get_biz_account", { status: 200, body: { data: { pkgId, biz: { cate, desc: "" } } } }],
    ]);
    const { hook } = loadApp(router.fetchImpl);
    const r = await hook.lookupPhoneByNumber("0900000001");
    assert.equal(r.profile.isBusiness, undefined, "pkgId thiếu label không đủ bằng chứng Business");
    assert.equal(r.profile.businessCategory, undefined);
  }
});


test("15. Gói Business cần cả pkgId dương và label; nhãn rỗng không đủ", async () => {
  for (const [pkg, expected] of [[{ pkgId: 2 }, undefined], [{ pkgId: 0, label: "Business" }, undefined], [{ pkgId: 2, label: "" }, undefined], [{ pkgId: 2, label: "Business" }, true], [{ pkgId: 2, label: { vi: "Business" } }, true]]) {
    const router = makeFetchRouter([
      ["/api/svc/get_user_by_phone", { status: 200, body: { data: { userId: "biz-fake", displayName: "Cửa hàng giả", bizPkg: pkg } } }],
      ["/api/svc/get_biz_account", { status: 200, body: { data: {} } }],
    ]);
    const r = await loadApp(router.fetchImpl).hook.lookupPhoneByNumber("0900000001");
    assert.equal(r.profile.isBusiness, expected, JSON.stringify(pkg));
  }
});


test("16. Danh mục đăng nhập thiếu/lỗi/lạ không đoán ngành; mã chuỗi khớp mã số", async () => {
  for (const [reply, expected] of [
    [{ status: 502, body: { error: "unavailable" } }, undefined],
    [{ status: 200, body: {} }, undefined],
    [{ status: 200, body: { business_categories: {} } }, undefined],
    [{ status: 200, body: { business_categories: [{ id: 99, vi: "Sai ngành" }] } }, undefined],
    [{ status: 200, body: { business_categories: [{ id: 42, vi: " STR_UNKNOWN " }] } }, undefined],
    [{ status: 200, body: { business_categories: [{ id: 42, vi: " " }] } }, undefined],
    [{ status: 200, body: { business_categories: [{ id: "42", vi: " Mua sắm & Bán lẻ " }] } }, "Mua sắm & Bán lẻ"],
  ]) {
    const router = makeFetchRouter([
      ["/api/svc/get_user_by_phone", { status: 200, body: { data: { userId: "biz-fake", displayName: "Cửa hàng giả", bizPkg: { pkgId: 2, label: "Business" } } } }],
      ["/api/svc/get_biz_account", { status: 200, body: { data: { biz: { cate: 42 } } } }],
      ["/api/status", reply],
    ]);
    const r = await loadApp(router.fetchImpl).hook.lookupPhoneByNumber("0900000001");
    assert.equal(r.ok, true);
    assert.equal(r.profile.isBusiness, true);
    assert.equal(r.profile.businessCategory, expected);
  }
});
