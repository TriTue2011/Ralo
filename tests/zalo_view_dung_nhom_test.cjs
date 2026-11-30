"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");

function createMockDom() {
  const elements = new Map();

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let text = "";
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
      addEventListener(t, fn, opts) {
        (listeners[t] = listeners[t] || []).push({ fn, once: Boolean(opts && opts.once) });
      },
      removeEventListener(t, fn) {
        listeners[t] = (listeners[t] || []).filter((x) => x.fn !== fn);
      },
      dispatchEvent(e) {
        const list = [...(listeners[e.type] || [])];
        for (const entry of list) {
          if (entry.once) listeners[e.type] = (listeners[e.type] || []).filter((x) => x !== entry);
          entry.fn.call(el, e);
        }
      },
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
      closest(sel) { return sel === ".msg" || sel === "div" ? el : null; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.nodeType === 1 && c.contains && c.contains(target));
      },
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
    for (const k of ["controls", "playsinline"]) {
      Object.defineProperty(el, k, {
        get() { return Object.prototype.hasOwnProperty.call(attrs, k) ? true : undefined; },
        set(v) { if (v) attrs[k] = ""; else delete attrs[k]; },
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

  return { document, getEl };
}

function createSandbox(opts = {}) {
  const { document, getEl } = createMockDom();
  let hookData = null;

  class FakeImage {
    constructor() { this.naturalWidth = 640; this.naturalHeight = 480; }
  }

  const fetchHandler = opts.fetch || (async () => ({
    ok: true,
    status: 200,
    json: async () => ({ ok: true }),
    text: async () => "{}",
  }));

  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, WeakMap, RegExp, Number, String, Boolean,
    Promise, Error, TypeError, parseInt, parseFloat, isNaN, isFinite, encodeURIComponent, decodeURIComponent,
    setTimeout: () => 1, clearTimeout: () => {}, setInterval: () => 1, clearInterval: () => {},
    innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
    addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document, window: null, Image: FakeImage, AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} }, File: class {}, Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock", revokeObjectURL: () => {},
    }),
    history: { replaceState() {} },
    fetch: fetchHandler,
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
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
  vm.runInContext(opts.src || appSrc, sandbox);
  return { sandbox, hook: hookData, document, getEl };
}

const GROUP_A = { id: "7953696368991176113", type: "group", name: "Nhóm A" };
const GROUP_B = { id: "1226188476715737044", type: "group", name: "Nhóm B" };
const ACCOUNT = "9100000000000002936";

test("1. Mở nhóm A có ảnh/album/video/tệp rồi chuyển sang nhóm B -> URL tin nhóm A vẫn mang thread_id nhóm A", () => {
  const { hook } = createSandbox();
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const GID = "1795753504835";
  const photo = {
    id: "8534955602185",
    kind: "photo",
    direction: "in",
    sender_id: "u1",
    time: 100,
    file_url: "https://photo.zdn.vn/a.jpg",
    thumb_url: "https://photo.zdn.vn/a_thumb.jpg",
  };
  const alb1 = {
    id: "8534329628475",
    kind: "photo",
    direction: "in",
    sender_id: "u1",
    time: 101,
    file_url: "https://photo.zdn.vn/alb1.jpg",
    thumb_url: "https://photo.zdn.vn/alb1_t.jpg",
    raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 0, total_item_in_group: 2, is_group_layout: 1 }) } },
  };
  const alb2 = {
    id: "8534329632134",
    kind: "photo",
    direction: "in",
    sender_id: "u1",
    time: 102,
    file_url: "https://photo.zdn.vn/alb2.jpg",
    thumb_url: "https://photo.zdn.vn/alb2_t.jpg",
    raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 1, total_item_in_group: 2, is_group_layout: 1 }) } },
  };
  const video = {
    id: "8533300531212",
    kind: "video",
    direction: "in",
    sender_id: "u1",
    time: 103,
    file_url: "https://video-stal-40.dlmd.me/clip.mp4",
    thumb_url: "https://photo.zdn.vn/clip_t.jpg",
  };
  const doc = {
    id: "8525926446307",
    kind: "file",
    direction: "in",
    sender_id: "u1",
    time: 104,
    file_name: "bao-cao.pdf",
    file_url: "https://f40.zdn.vn/bao-cao.pdf",
  };

  hook.mergeMsgs([photo, alb1, alb2, video, doc], GROUP_A);
  hook.S.files = {
    [doc.id]: { msg_id: doc.id, thread_type: "group", thread_id: GROUP_A.id, status: "downloaded", file_name: "bao-cao.pdf" },
  };

  // Chuyển sang nhóm B (nhóm đang mở mới)
  const msgsA = [...hook.S.msgs];
  hook.S.cur = GROUP_B;
  hook.S.files = {
    // Giả lập file cùng msg_id nhưng thuộc nhóm B không được khớp nhầm cho tin nhóm A
    [doc.id]: { msg_id: doc.id, thread_type: "group", thread_id: GROUP_B.id, status: "downloaded", file_name: "khac.pdf" },
  };

  const [mPhoto, mAlb1, mAlb2, mVideo, mDoc] = msgsA;
  assert.equal(mPhoto._tid, GROUP_A.id);
  assert.equal(mPhoto._tt, "group");

  for (const url of [
    hook.viewUrl(mPhoto),
    hook.viewUrl(mPhoto, true),
    hook.downloadUrl(mPhoto),
    hook.photoSrc(mPhoto),
    hook.mediaSrc(mVideo),
    hook.viewUrl(mVideo, true),
  ]) {
    assert.match(url, new RegExp(`thread_type=group&thread_id=${GROUP_A.id}&`), url);
    assert.doesNotMatch(url, new RegExp(GROUP_B.id), url);
  }

  // Kiểm tra bubbleBody / albumBody của tin nhóm A sau khi đã đổi sang S.cur = GROUP_B
  const photoDom = hook.bubbleBody(mPhoto);
  assert.match(photoDom.querySelector("img").getAttribute("src"), new RegExp(`thread_id=${GROUP_A.id}&msg_id=${photo.id}&thumb=1`));
  assert.match(photoDom.getAttribute("href"), new RegExp(`thread_id=${GROUP_A.id}&msg_id=${photo.id}&account=${ACCOUNT}`));

  const videoDom = hook.bubbleBody(mVideo).querySelector("video");
  assert.match(videoDom.getAttribute("src"), new RegExp(`thread_id=${GROUP_A.id}&msg_id=${video.id}`));
  assert.match(videoDom.getAttribute("poster"), new RegExp(`thread_id=${GROUP_A.id}&msg_id=${video.id}&thumb=1`));

  // Tệp nhóm A không đọc nhầm bản tải về của nhóm B và khi tải dùng thread_id nhóm A
  assert.equal(hook.localSrc(mDoc), "");
  assert.match(hook.downloadUrl(mDoc), new RegExp(`thread_id=${GROUP_A.id}&msg_id=${doc.id}`));

  // Album body (với S.msgs vẫn giữ tin album nhóm A)
  hook.S.msgs = [mAlb1, mAlb2];
  const albImgs = hook.albumBody(mAlb1).querySelectorAll("img.photo");
  assert.equal(albImgs.length, 2);
  for (const img of albImgs) {
    assert.match(img.getAttribute("src"), new RegExp(`thread_id=${GROUP_A.id}&`), "ảnh album giữ thread_id nhóm A");
  }

  // Tin không có _tid/_tt mới rơi về S.cur (nhóm B)
  const bare = { _id: "bare-1", file_url: "https://photo.zdn.vn/b.jpg" };
  assert.match(hook.viewUrl(bare), new RegExp(`thread_id=${GROUP_B.id}&msg_id=bare-1`));
});

test("2. Ảnh lazy của nhóm A bắn sự kiện error sau khi đã chuyển sang nhóm B bị huỷ (không đổi sang URL nhóm B)", () => {
  const { hook } = createSandbox();
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const m = hook.normMsg({
    id: "8534955602186",
    kind: "photo",
    file_url: "https://photo.zdn.vn/full.jpg",
    thumb_url: "https://photo.zdn.vn/thumb.jpg",
  }, GROUP_A);
  const imgSwitched = hook.bubbleBody(m).querySelector("img");
  const initialSrc = imgSwitched.getAttribute("src");
  assert.match(initialSrc, new RegExp(`thread_id=${GROUP_A.id}`));

  // Đổi sang nhóm B trước khi img bắn error -> listener {once:true} bị huỷ, không đổi src
  hook.S.cur = GROUP_B;
  imgSwitched.dispatchEvent({ type: "error" });
  assert.equal(imgSwitched.getAttribute("src"), initialSrc, "error bắn sau khi đổi nhóm phải bị huỷ");

  // Nếu vẫn ở nhóm A thì error lần 1 tự thử lại /api/file/view (_r=1, vẫn giữ thread_id nhóm A); lần 2 mới fallback về thumb_url của tin
  hook.S.cur = GROUP_A;
  const imgSameThread = hook.bubbleBody(m).querySelector("img");
  imgSameThread.dispatchEvent({ type: "error" });
  assert.match(imgSameThread.getAttribute("src"), new RegExp(`/api/file/view\\?.*thread_id=${GROUP_A.id}.*&_r=1`));
  imgSameThread.dispatchEvent({ type: "error" });
  assert.equal(imgSameThread.getAttribute("src"), "https://photo.zdn.vn/thumb.jpg");
});

test("3. Đua bất đồng bộ loadHistory(): chuyển từ nhóm A sang nhóm B khi đang tải A không trộn tin A vào nhóm B", async () => {
  let resolveHistA;
  const histAPromise = new Promise((res) => { resolveHistA = res; });

  const { hook } = createSandbox({
    fetch: async (url) => {
      if (url.includes(GROUP_A.id) && url.includes("/history")) {
        return histAPromise;
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({
          messages: [{ id: "b-msg-1", kind: "text", text: "tin nhóm B", time: 200 }],
          files: [],
          reactions: {},
        }),
      };
    },
  });

  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;
  const pA = hook.loadHistory();

  // Người dùng chuyển ngay sang nhóm B trước khi nhóm A tải xong
  hook.S.cur = GROUP_B;
  hook.S.msgs = [];
  await hook.loadHistory();
  assert.equal(hook.S.msgs.length, 1);
  assert.equal(hook.S.msgs[0]._id, "b-msg-1");
  assert.equal(hook.S.msgs[0]._tid, GROUP_B.id);

  // Phản hồi chậm của nhóm A về sau -> phải bị bỏ qua, không ghi đè/trộn vào S.msgs của nhóm B
  resolveHistA({
    ok: true,
    status: 200,
    json: async () => ({
      messages: [{ id: "a-msg-1", kind: "photo", file_url: "https://photo.zdn.vn/a.jpg", time: 100 }],
    }),
  });
  await pA;

  assert.equal(hook.S.msgs.length, 1);
  assert.equal(hook.S.msgs[0]._id, "b-msg-1");
  assert.equal(hook.S.msgs[0]._tid, GROUP_B.id);
});

test("4. Đột biến trả viewUrl/downloadUrl về chỉ dùng S.cur -> tin nhóm A ra thread_id nhóm B (đỏ)", () => {
  const curDownload = 'const downloadUrl = (m) => withAcct("/api/file/download?thread_type=" + ((m && m._tt) || typeParam()) + "&thread_id=" + encodeURIComponent((m && m._tid) || (S.cur && S.cur.id) || "") + "&msg_id=" + encodeURIComponent((m && m._id) || ""));';
  const oldDownload = 'const downloadUrl = (m) => withAcct("/api/file/download?thread_type=" + typeParam() + "&thread_id=" + encodeURIComponent((S.cur && S.cur.id) || "") + "&msg_id=" + encodeURIComponent((m && m._id) || ""));';
  const curView = 'const viewUrl = (m, thumb) => withAcct("/api/file/view?thread_type=" + ((m && m._tt) || typeParam()) + "&thread_id=" + encodeURIComponent((m && m._tid) || (S.cur && S.cur.id) || "") + "&msg_id=" + encodeURIComponent((m && m._id) || "") + (thumb ? "&thumb=1" : ""));';
  const oldView = 'const viewUrl = (m, thumb) => withAcct("/api/file/view?thread_type=" + typeParam() + "&thread_id=" + encodeURIComponent((S.cur && S.cur.id) || "") + "&msg_id=" + encodeURIComponent((m && m._id) || "") + (thumb ? "&thumb=1" : ""));';

  let mutatedSrc = appSrc.replace(curDownload, oldDownload).replace(curView, oldView);
  assert.notEqual(mutatedSrc, appSrc, "phải tạo được bản đột biến viewUrl/downloadUrl");

  const { hook } = createSandbox({ src: mutatedSrc });
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;
  const mA = hook.normMsg({ id: "8534955602185", kind: "photo", file_url: "https://photo.zdn.vn/a.jpg" }, GROUP_A);
  hook.S.cur = GROUP_B;

  assert.match(hook.viewUrl(mA), new RegExp(`thread_id=${GROUP_B.id}`), "bản đột biến sinh URL sai sang nhóm B");
  assert.match(hook.downloadUrl(mA), new RegExp(`thread_id=${GROUP_B.id}`), "bản đột biến sinh downloadUrl sai sang nhóm B");
});

test("2. Tệp thường (.xlsx) chưa tải về: KHÔNG dựng /api/file/view (máy chủ trả 415) — Lưu về máy nhờ Ralo tải về rồi lưu từ /api/file/download", async () => {
  const calls = [];
  const { hook, sandbox } = createSandbox({ fetch: async (url, opt) => { calls.push([url, opt && opt.method]);
    return { ok: true, status: 200, json: async () => ({ ok: true, file_name: "Bien_ban.xlsx", status: "downloaded" }), text: async () => "{}" }; } });
  hook.S.uid = ACCOUNT;
  hook.S.cur = { id: "8254684272981370001", type: "user", name: "Bạn" };
  hook.S.files = {};
  const xlsx = { id: "8545118076001", kind: "file", direction: "in", sender_id: "u1", time: 200,
    file_name: "Bien_ban.xlsx", file_url: "https://f21-zpc.zdn.vn/Bien_ban.xlsx" };
  const audio = { id: "8545118076002", kind: "file", direction: "in", sender_id: "u1", time: 201,
    file_name: "ghi-am.m4a", file_url: "https://f21-zpc.zdn.vn/ghi-am.m4a" };
  const photo = { id: "8545118076003", kind: "photo", direction: "in", sender_id: "u1", time: 202, file_url: "https://photo.zdn.vn/a.jpg" };
  hook.mergeMsgs([xlsx, audio, photo], hook.S.cur);
  const [mX, mA, mP] = hook.S.msgs;
  assert.equal(hook.mediaSrc(mX), "", "tệp xlsx không được trỏ vào /api/file/view");
  assert.match(hook.mediaSrc(mA), /\/api\/file\/view\?/, "âm thanh vẫn xem qua Ralo");
  assert.match(hook.mediaSrc(mP), /\/api\/file\/view\?/, "ảnh vẫn xem qua Ralo");
  const clicked = [];
  const origH = sandbox.document.createElement;
  sandbox.document.createElement = (tag) => { const el = origH.call(sandbox.document, tag); if (tag === "a") el.click = () => clicked.push({ href: el.getAttribute("href"), target: el.getAttribute("target"), download: el.getAttribute("download") }); return el; };
  calls.length = 0;
  await hook.saveToDevice(mX);
  assert.ok(calls.some(([u, m]) => u.startsWith("/api/file/redownload") && m === "POST"), "phải nhờ Ralo tải tệp về trước");
  assert.equal(clicked.length, 1, "Lưu về máy phải kích hoạt đúng một liên kết");
  assert.match(clicked[0].href, new RegExp("^/api/file/download\\?thread_type=user&thread_id=8254684272981370001&msg_id=" + xlsx.id));
  assert.equal(clicked[0].download, "Bien_ban.xlsx");
  assert.equal(clicked[0].target, null);
});
