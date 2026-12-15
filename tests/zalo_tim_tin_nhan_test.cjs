// Kiểm thử Chức năng 1: Tìm tin nhắn trong hội thoại + Tải thêm lịch sử cũ + Sửa lỗi phím '/'
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const htmlSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "index.html"), "utf8");
const cssSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.css"), "utf8");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let text = "";
    let _scrollHeight = 0;
    let _scrollTop = 0;
    let _clientHeight = 400;
    let focusCount = 0;
    let selectCount = 0;
    let scrollIntoViewCalls = [];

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
      isContentEditable: false,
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
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const evt = { target: el, currentTarget: el, preventDefault() {}, ...e };
        for (const fn of listeners[evt.type] || []) fn.call(el, evt);
        return evt;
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
      focus() { focusCount++; document.activeElement = el; },
      blur() { if (document.activeElement === el) document.activeElement = document.body; },
      select() { selectCount++; },
      scrollIntoView(arg) { scrollIntoViewCalls.push(arg); },
      closest(sel) { return sel === ".msg" || sel === "div" ? el : null; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.nodeType === 1 && c.contains && c.contains(target));
      },
      querySelector(sel) {
        const m = /^\[data-msg-id="(.+)"\]$/.exec(sel);
        if (m) {
          const targetId = m[1].replace(/\\(["\\])/g, "$1");
          return children.find((c) => c && c.getAttribute && c.getAttribute("data-msg-id") === targetId) || null;
        }
        return el.querySelectorAll(sel)[0] || null;
      },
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
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      get scrollHeight() { return _scrollHeight; },
      set scrollHeight(v) { _scrollHeight = v; },
      get scrollTop() { return _scrollTop; },
      set scrollTop(v) { _scrollTop = v; },
      get clientHeight() { return _clientHeight; },
      set clientHeight(v) { _clientHeight = v; },
      get _focusCount() { return focusCount; },
      get _selectCount() { return selectCount; },
      get _scrollIntoViewCalls() { return scrollIntoViewCalls; },
      _attrs: attrs,
    };
    return el;
  }

  const DYNAMIC_OVERLAY_IDS = new Set(["privacy-lock", "ui-modal-dlg", "acc-add-dlg", "report-dlg", "rx-sheet", "zalo-ttl-policy-dlg", "zalo-ttl-delete-confirm-dlg", "edit-pin-dlg", "conv-ctx-dlg"]);
  const getEl = (id) => {
    const key = String(id);
    if (DYNAMIC_OVERLAY_IDS.has(key)) return null;
    if (!elements.has(key)) {
      const tag = key === "q" || key === "chat-search-in" ? "input" : "div";
      elements.set(key, makeEl(key, tag));
    }
    return elements.get(key);
  };
  getEl("msg-in").isContentEditable = true;
  getEl("qr").hidden = true;

  const document = {
    getElementById: getEl,
    querySelector: (sel) => getEl(sel.replace(/^[#.]/, "")),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(type, fn, opts) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push({ fn, once: Boolean(opts && opts.once) });
    },
    removeEventListener(type, fn) {
      if (!docListeners.has(type)) return;
      docListeners.set(type, docListeners.get(type).filter((entry) => entry.fn !== fn));
    },
    dispatchDocEvent(type, evt = {}) {
      let defaultPrevented = false;
      const ev = {
        type,
        target: document.body,
        key: "",
        ctrlKey: false,
        metaKey: false,
        altKey: false,
        shiftKey: false,
        preventDefault() { defaultPrevented = true; },
        ...evt,
      };
      const list = [...(docListeners.get(type) || [])];
      for (const entry of list) {
        if (entry.once) {
          docListeners.set(type, (docListeners.get(type) || []).filter((x) => x !== entry));
        }
        entry.fn(ev);
      }
      return { ev, defaultPrevented };
    },
    body: makeEl("body", "body"),
    activeElement: null,
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };
  document.activeElement = document.body;

  return { document, getEl };
}

function createSandbox(fetchHandler) {
  const { document, getEl } = createMockDom();
  let hookData = null;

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
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
    CSS: { escape: (s) => String(s) },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document,
    window: null,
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
    fetch: async (url, init) => {
      if (fetchHandler) return fetchHandler(url, init);
      return { ok: true, status: 200, json: async () => ({ ok: true }), text: async () => "{}" };
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/" },
    history: { replaceState() {} },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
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
  vm.runInNewContext(appSrc, sandbox, { filename: "static/zalo/app.js" });
  return { sandbox, hook: hookData, document, getEl };
}

test("index.html và app.css có đầy đủ phần tử và style tìm kiếm / tải thêm tin cũ", () => {
  for (const id of [
    "btn-chat-search",
    "chat-search",
    "chat-search-in",
    "chat-search-count",
    "chat-search-more",
    "chat-search-prev",
    "chat-search-next",
    "chat-search-close",
  ]) {
    assert.ok(htmlSrc.includes(`id="${id}"`), `Thiếu #${id} trong index.html`);
  }
  for (const cls of [".chat-search", ".cs-count", ".load-more-wrap", ".load-more-btn", ".msg.search-hit .bub", ".msg.search-cur .bub"]) {
    assert.ok(cssSrc.includes(cls), `Thiếu ${cls} trong app.css`);
  }
});

test("matchChatMessages: khớp tiếng Việt không dấu, file_name, sender_name, reply_to và bỏ qua deleted/recalled/system", () => {
  const { hook } = createSandbox();
  const { S, matchChatMessages } = hook;
  S.deleted.add("m-del");
  S.recalled.add("m-rec");

  const msgs = [
    { _id: "m1", kind: "text", text: "Báo cáo công việc tuần này", sender_name: "An" },
    { _id: "m2", kind: "file", file_name: "Tài liệu đồ án.pdf", text: "", sender_name: "Bình" },
    { _id: "m3", kind: "text", text: "Ok nhé", sender_name: "Nguyễn Văn Cường" },
    { _id: "m4", kind: "text", text: "Đồng ý", sender_name: "Dũng", reply_to: { text: "Họp dự án lúc 9h" } },
    { _id: "m-del", kind: "text", text: "công việc đã xoá", sender_name: "An" },
    { _id: "m-rec", kind: "text", text: "công việc đã thu hồi", sender_name: "An" },
    { _id: "m-sys", kind: "system", text: "công việc hệ thống", sender_name: "Hệ thống" },
  ];

  assert.deepEqual([...matchChatMessages(msgs, "")], []);
  assert.deepEqual([...matchChatMessages(msgs, "   ")], []);
  assert.deepEqual([...matchChatMessages(msgs, "cong viec")], ["m1"]);
  assert.deepEqual([...matchChatMessages(msgs, "ĐỒ ÁN")], ["m2"]);
  assert.deepEqual([...matchChatMessages(msgs, "cuong")], ["m3"]);
  assert.deepEqual([...matchChatMessages(msgs, "du an")], ["m4"]);
});

test("openChatSearch, runChatSearch, stepChatSearch (-1/+1), closeChatSearch và highlight DOM", () => {
  const { hook, getEl } = createSandbox();
  const { S, mergeMsgs, openChatSearch, runChatSearch, stepChatSearch, closeChatSearch } = hook;
  S.cur = { id: "u1", type: "user", name: "Lan" };
  S.hasMore = true;

  mergeMsgs([
    { id: "m1", time: 100, sender_id: "u1", sender_name: "Lan", text: "Hẹn gặp chiều nay" },
    { id: "m2", time: 200, sender_id: "me", text: "Tin khác" },
    { id: "m3", time: 300, sender_id: "u1", sender_name: "Lan", text: "Chiều nay nhớ mang tài liệu" },
  ], S.cur);

  openChatSearch();
  assert.equal(S.chatSearch.open, true);
  assert.equal(getEl("chat-search").hidden, false);
  assert.equal(getEl("btn-chat-search").getAttribute("aria-pressed"), "true");
  assert.ok(getEl("chat-search-in")._focusCount >= 1);

  S.chatSearch.q = "chieu nay";
  runChatSearch();
  assert.deepEqual([...S.chatSearch.matches], ["m1", "m3"]);
  assert.equal(S.chatSearch.idx, 1);
  assert.equal(getEl("chat-search-count").textContent, "2 / 2");
  assert.equal(getEl("chat-search-more").hidden, true);
  assert.equal(getEl("chat-search-prev").disabled, false);
  assert.equal(getEl("chat-search-next").disabled, false);

  const box = getEl("msgs");
  const msgEls = box.children.filter((c) => c.getAttribute && c.getAttribute("data-msg-id"));
  assert.equal(msgEls.length, 3);
  assert.ok(msgEls[0].classList.contains("search-hit"));
  assert.ok(!msgEls[0].classList.contains("search-cur"));
  assert.ok(msgEls[2].classList.contains("search-hit"));
  assert.ok(msgEls[2].classList.contains("search-cur"));
  assert.equal(msgEls[2]._scrollIntoViewCalls.length, 1);
  assert.ok(msgEls[2].classList.contains("pin-flash"));

  stepChatSearch(-1);
  assert.equal(S.chatSearch.idx, 0);
  assert.equal(getEl("chat-search-count").textContent, "1 / 2");
  assert.ok(getEl("msgs").children.find((c) => c.getAttribute && c.getAttribute("data-msg-id") === "m1").classList.contains("search-cur"));

  stepChatSearch(-1);
  assert.equal(S.chatSearch.idx, 1);
  assert.equal(getEl("chat-search-count").textContent, "2 / 2");

  stepChatSearch(1);
  assert.equal(S.chatSearch.idx, 0);
  assert.equal(getEl("chat-search-count").textContent, "1 / 2");

  // Không có kết quả khi đang có lịch sử cũ hơn -> hiện nút Tìm tin cũ hơn
  S.chatSearch.q = "khong-ton-tai";
  runChatSearch();
  assert.deepEqual([...S.chatSearch.matches], []);
  assert.equal(getEl("chat-search-count").textContent, "0 kết quả");
  assert.equal(getEl("chat-search-more").hidden, false);
  assert.equal(getEl("chat-search-prev").disabled, true);
  assert.equal(getEl("chat-search-next").disabled, true);

  closeChatSearch();
  assert.equal(S.chatSearch.open, false);
  assert.equal(getEl("chat-search").hidden, true);
  assert.equal(getEl("chat-search-in").value, "");
  assert.equal(getEl("btn-chat-search").getAttribute("aria-pressed"), "false");
  assert.equal(getEl("msgs").querySelectorAll(".search-hit").length, 0);
});

test("loadHistory + loadMoreHistory: gọi đúng offset=50, chống trùng, giữ scrollTop và cập nhật search", async () => {
  const apiCalls = [];
  const { hook, getEl } = createSandbox(async (url) => {
    apiCalls.push(String(url));
    if (String(url).includes("/history") && !String(url).includes("offset=")) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          messages: [
            { id: "m50", time: 500, sender_id: "u1", text: "Tin mới 50" },
            { id: "m51", time: 510, sender_id: "me", text: "Tin mới 51" },
          ],
          has_more: true,
          next_offset: 50,
        }),
      };
    }
    if (String(url).includes("/history") && String(url).includes("offset=50")) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          messages: [
            { id: "m10", time: 100, sender_id: "u1", text: "Hợp đồng cũ năm ngoái" },
            { id: "m50", time: 500, sender_id: "u1", text: "Tin mới 50" },
          ],
          has_more: false,
          next_offset: 52,
        }),
      };
    }
    return { ok: true, status: 200, json: async () => ({ files: [], reactions: {} }) };
  });

  const { S, loadHistory, loadMoreHistory, openChatSearch, runChatSearch, openThread } = hook;
  S.cur = { id: "u1", type: "user", name: "Lan" };
  await loadHistory();

  assert.equal(S.hasMore, true);
  assert.equal(S.nextOffset, 50);
  const box = getEl("msgs");
  assert.ok(box.querySelector(".load-more-wrap"), "Phải có nút Tải thêm tin nhắn cũ hơn khi hasMore=true");

  // Mở search từ khoá chưa có ở 50 tin mới
  openChatSearch();
  S.chatSearch.q = "hop dong";
  runChatSearch();
  assert.equal(getEl("chat-search-more").hidden, false);

  // Giả lập vị trí cuộn trước khi tải thêm
  box.scrollHeight = 1000;
  box.scrollTop = 20;
  // Khi renderMsgs chạy sau khi ghép tin cũ, tăng scrollHeight để kiểm tra khôi phục scrollTop
  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    if (S.msgs.length >= 3) box.scrollHeight = 1600;
  };

  await loadMoreHistory();

  assert.ok(apiCalls.some((u) => u.includes("/api/thread/u1/history?type=user&count=50&offset=50")));
  assert.equal(S.msgs.length, 3, "Tin m50 trùng phải được gộp, tổng còn 3 tin");
  assert.deepEqual([...S.msgs.map((m) => m._id)], ["m10", "m50", "m51"]);
  assert.equal(S.hasMore, false);
  assert.equal(S.nextOffset, 52);
  assert.equal(S.loadingMore, false);
  assert.equal(box.scrollTop, 620, "scrollTop phải được giữ nguyên theo phần cao thêm (1600 - 1000 + 20)");
  assert.deepEqual([...S.chatSearch.matches], ["m10"]);
  assert.equal(getEl("chat-search-count").textContent, "1 / 1");
  assert.equal(getEl("chat-search-more").hidden, true);
  assert.equal(box.querySelector(".load-more-wrap"), null, "Khi hasMore=false không còn nút tải thêm");

  // openThread phải reset phân trang và đóng search
  S.hasMore = true;
  S.nextOffset = 100;
  openThread({ id: "u2", type: "user", name: "Minh" });
  assert.equal(S.hasMore, false);
  assert.equal(S.nextOffset, 0);
  assert.equal(S.loadingMore, false);
  assert.equal(S.chatSearch.open, false);
});

test("Phím '/' không cướp focus khi đang gõ trong contenteditable/INPUT; Ctrl+F và Esc hoạt động đúng", () => {
  const { hook, document, getEl } = createSandbox();
  const { S } = hook;
  S.tab = "chats";
  S.cur = { id: "u1", type: "user", name: "Lan" };

  // 1. Đang gõ trong #msg-in (contenteditable) -> '/' không cướp focus
  const msgIn = getEl("msg-in");
  const qEl = getEl("q");
  const beforeFocusQ = qEl._focusCount;
  document.activeElement = msgIn;
  const r1 = document.dispatchDocEvent("keydown", { key: "/" });
  assert.equal(r1.defaultPrevented, false);
  assert.equal(qEl._focusCount, beforeFocusQ);

  // 2. Đang gõ trong input -> '/' không cướp focus
  document.activeElement = getEl("chat-search-in");
  const r2 = document.dispatchDocEvent("keydown", { key: "/" });
  assert.equal(r2.defaultPrevented, false);
  assert.equal(qEl._focusCount, beforeFocusQ);

  // 3. Không gõ trong ô nhập (BODY) -> '/' focus vào #q
  document.activeElement = document.body;
  const r3 = document.dispatchDocEvent("keydown", { key: "/" });
  assert.equal(r3.defaultPrevented, true);
  assert.equal(qEl._focusCount, beforeFocusQ + 1);

  // 4. Ctrl+F mở tìm kiếm trong hội thoại, Esc đóng lại
  const r4 = document.dispatchDocEvent("keydown", { key: "f", ctrlKey: true });
  assert.equal(r4.defaultPrevented, true);
  assert.equal(S.chatSearch.open, true);

  document.dispatchDocEvent("keydown", { key: "Escape" });
  assert.equal(S.chatSearch.open, false);
});
