"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const zaloAppSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");
const legacyAppSrc = fs.readFileSync(path.join(ROOT, "static", "app.js"), "utf8");

function createMockDom() {
  const elements = new Map();
  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let text = "";
    let html = "";
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children,
      listeners,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      value: "",
      checked: false,
      disabled: false,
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
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) { children.push(...c.children); c.children = []; return c; }
        children.push(c);
        return c;
      },
      insertBefore(c) {
        if (!c) return c;
        if (c.nodeType === 11) { children.unshift(...c.children); c.children = []; return c; }
        children.unshift(c);
        return c;
      },
      get firstChild() { return children[0] || null; },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { children.push(...c.children); c.children = []; }
          else if (c.nodeType) children.push(c);
          else children.push({ nodeType: 3, textContent: String(c) });
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      after() {},
      replaceWith() {},
      remove() {},
      focus() {},
      blur() {},
      scrollIntoView() {},
      closest() { return null; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const parts = sel.split(".");
        const tagFilter = parts[0] ? parts[0].toUpperCase() : "";
        const clsFilter = parts.slice(1).filter(Boolean);
        function walk(node) {
          for (const c of node.children || []) {
            if (!c || c.nodeType !== 1) continue;
            const okTag = !tagFilter || c.tagName === tagFilter;
            const okCls = clsFilter.every((cls) => c.classList && c.classList.contains(cls));
            if (okTag && okCls) out.push(c);
            walk(c);
          }
        }
        walk(el);
        return out;
      },
      get textContent() { return text || children.map((c) => c.textContent || "").join(""); },
      set textContent(v) { text = String(v ?? ""); children.length = 0; },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); if (!html) children.length = 0; },
      get innerText() { return el.textContent; },
      set innerText(v) { el.textContent = v; },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };
    for (const k of ["src", "href", "poster", "preload", "alt", "loading", "download", "target", "rel", "type", "name"]) {
      Object.defineProperty(el, k, {
        get() { return attrs[k]; },
        set(v) { attrs[k] = String(v); },
        enumerable: true,
        configurable: true,
      });
    }
    return el;
  }
  const getEl = (id) => {
    const key = String(id);
    if (!elements.has(key)) elements.set(key, makeEl(key));
    return elements.get(key);
  };
  const document = {
    getElementById: getEl,
    querySelector: (sel) => getEl(sel.replace(/^[#.]/, "")),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
    body: makeEl("body", "body"),
    activeElement: { tagName: "BODY" },
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };
  return { document, getEl, elements };
}

function makeSandboxBase(dom) {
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
    RegExp,
    Number,
    String,
    Boolean,
    Promise,
    Error,
    TypeError,
    Intl,
    URLSearchParams,
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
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
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document: dom.document,
    window: null,
    Image: class { constructor() { this.naturalWidth = 640; this.naturalHeight = 480; } },
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async () => ({ ok: true, status: 200, json: async () => ({ ok: true }), text: async () => "{}" }),
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {},
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  return sandbox;
}

function loadZaloApp() {
  const dom = createMockDom();
  const sandbox = makeSandboxBase(dom);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.createContext(sandbox);
  vm.runInContext(zaloAppSrc, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ in static/zalo/app.js");
  return { ...dom, sandbox, hook };
}

function loadLegacyApp() {
  const dom = createMockDom();
  const sandbox = makeSandboxBase(dom);
  vm.createContext(sandbox);
  const wrapped = `${legacyAppSrc}
;globalThis.__LEGACY_HOOK__ = {
  msgRichness,
  dedupMessages,
  displayName,
  renderMessages,
  chatRenderedMessages,
  setContacts: (c) => { contacts = c; },
  setCurrentThread: (t) => { currentThread = t; },
};`;
  vm.runInContext(wrapped, sandbox);
  return { ...dom, sandbox, api: sandbox.__LEGACY_HOOK__ };
}

test("static/zalo/app.js mergeMsgs: bản live có file_url + thumb_url trước, bản sao lưu thiếu file_url sau -> giữ bản giàu media", () => {
  const { hook } = loadZaloApp();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm thử" };

  const liveMsg = {
    id: "m-media-1",
    kind: "photo",
    sender_id: "200",
    time: 1000,
    file_name: "anh.jpg",
    file_url: "https://photo.zdn.vn/full.jpg",
    thumb_url: "https://photo.zdn.vn/thumb.jpg",
    raw: { content: { href: "https://photo.zdn.vn/full.jpg", thumb: "https://photo.zdn.vn/thumb.jpg" } },
  };
  const backupPoorMsg = {
    id: "m-media-1",
    kind: "photo",
    sender_id: "200",
    time: 1000,
    file_name: "anh.jpg",
    text: "[Hình ảnh]",
    file_url: "",
    thumb_url: "",
  };

  assert.equal(hook.mergeMsgs([liveMsg], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([backupPoorMsg], hook.S.cur), false);
  assert.equal(hook.S.msgs.length, 1);
  assert.equal(hook.S.msgs[0].file_url, "https://photo.zdn.vn/full.jpg");
  assert.equal(hook.S.msgs[0].thumb_url, "https://photo.zdn.vn/thumb.jpg");
});

test("static/zalo/app.js mergeMsgs: bản kém trước, bản có file_url sau -> thay thế bằng bản giàu media và báo changed=true", () => {
  const { hook } = loadZaloApp();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm thử" };

  const poorFirst = {
    id: "m-media-2",
    kind: "photo",
    sender_id: "200",
    time: 2000,
    file_name: "anh2.jpg",
    file_url: "",
    thumb_url: "",
  };
  const richSecond = {
    id: "m-media-2",
    kind: "photo",
    sender_id: "200",
    time: 2000,
    file_name: "anh2.jpg",
    file_url: "https://photo.zdn.vn/full2.jpg",
    thumb_url: "https://photo.zdn.vn/thumb2.jpg",
  };

  assert.equal(hook.mergeMsgs([poorFirst], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([richSecond], hook.S.cur), true);
  assert.equal(hook.S.msgs.length, 1);
  assert.equal(hook.S.msgs[0].file_url, "https://photo.zdn.vn/full2.jpg");
  assert.equal(hook.S.msgs[0].thumb_url, "https://photo.zdn.vn/thumb2.jpg");

  // Thu hồi phải thắng bản media thường, và bản thường đến sau không được ghi đè bản đã thu hồi
  assert.equal(hook.mergeMsgs([{ id: "m-media-2", kind: "system", recalled: true, text: "Tin nhắn đã thu hồi", time: 2000 }], hook.S.cur), true);
  assert.equal(hook.S.msgs[0].recalled, true);
  assert.equal(hook.mergeMsgs([richSecond], hook.S.cur), false);
  assert.equal(hook.S.msgs[0].recalled, true);
});

test("static/zalo/app.js displayName: trong nhóm ưu tiên groupRow.top_members, không thấy trả 'Thành viên nhóm'; 1-1 người lạ trả 'Người lạ'", () => {
  const { hook, getEl } = loadZaloApp();
  hook.S.uid = "100";
  hook.S.contactsMeta = { friends: { rows: [] }, groups: { rows: [] } };
  const groupRow = {
    id: "g-9",
    type: "group",
    name: "Nhóm Dự Án",
    top_members: [
      { id: "201", name: "Minh Thành Viên" },
      { id: "202", name: "Thành viên nhóm" },
    ],
  };
  hook.S.cur = groupRow;

  // Tìm thấy trong groupRow.top_members
  assert.equal(
    hook.displayName({ id: "201", name: "Thành viên nhóm" }, { type: "user", id: "201", inGroup: true, groupRow }),
    "Minh Thành Viên"
  );
  // Không có tên thật -> trả "Thành viên nhóm", tuyệt đối không trả "Người lạ"
  assert.equal(
    hook.displayName({ id: "202", name: "Thành viên nhóm" }, { type: "user", id: "202", inGroup: true, groupRow }),
    "Thành viên nhóm"
  );
  assert.equal(
    hook.displayName({ id: "203" }, { type: "user", id: "203", inGroup: true, groupRow }),
    "Thành viên nhóm"
  );
  // 1-1 người lạ vẫn trả "Người lạ"
  assert.equal(
    hook.displayName({ id: "999", stranger: true }, { type: "user", id: "999" }),
    "Người lạ"
  );

  // Kiểm tra renderMsgs & collectThreadPhotos dùng đúng top_members và "Thành viên nhóm"
  hook.mergeMsgs([
    { id: "m1", kind: "photo", sender_id: "201", time: 10, file_url: "https://x/1.jpg" },
    { id: "m2", kind: "text", sender_id: "203", time: 20, text: "Chào nhóm" },
  ], groupRow);
  hook.renderMsgs();
  const whoEls = getEl("msgs").querySelectorAll("div.who").map((e) => e.textContent);
  assert.deepEqual(whoEls, ["Minh Thành Viên", "Thành viên nhóm"]);
  const photos = hook.collectThreadPhotos(hook.S.msgs);
  assert.equal(photos.length, 1);
  assert.equal(photos[0].sender, "Minh Thành Viên");
});

test("static/app.js dedupMessages & displayName: giữ bản có file_url, ưu tiên top_members và trả 'Thành viên nhóm' trong nhóm", () => {
  const { api } = loadLegacyApp();
  api.setContacts({ friends: { rows: [] }, groups: { rows: [] } });

  const rich = { id: "d1", kind: "photo", file_url: "https://x/img.jpg", thumb_url: "https://x/t.jpg", time: 1 };
  const poor = { id: "d1", kind: "photo", file_url: "", thumb_url: "", text: "[Ảnh]", time: 1 };
  const noId1 = { kind: "system", text: "Thông báo 1" };
  const noId2 = { kind: "system", text: "Thông báo 2" };

  const outRichFirst = api.dedupMessages([noId1, rich, poor, noId2]);
  assert.equal(outRichFirst.length, 3);
  assert.equal(outRichFirst[0].text, "Thông báo 1");
  assert.equal(outRichFirst[1].file_url, "https://x/img.jpg");
  assert.equal(outRichFirst[2].text, "Thông báo 2");

  const outPoorFirst = api.dedupMessages([poor, rich]);
  assert.equal(outPoorFirst.length, 1);
  assert.equal(outPoorFirst[0].file_url, "https://x/img.jpg");
  assert.equal(outPoorFirst[0].thumb_url, "https://x/t.jpg");

  // displayName trong nhóm và ngoài nhóm
  api.setCurrentThread({
    id: "g-legacy",
    type: "group",
    top_members: [{ id: "301", name: "Lan Anh" }],
  });
  assert.equal(api.displayName({ id: "301", name: "Thành viên nhóm", type: "user", inGroup: true }), "Lan Anh");
  assert.equal(api.displayName({ id: "302", name: "", type: "user", inGroup: true }), "Thành viên nhóm");
  assert.equal(api.displayName({ id: "999", type: "user", stranger: true }), "Người lạ");
});
