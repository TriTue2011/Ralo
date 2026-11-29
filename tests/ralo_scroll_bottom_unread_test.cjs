// Kiểm thử nút «xuống tin mới nhất» + tin mới đến lúc đang cuộn lên / tab ẩn / mất focus thì CHƯA ĐỌC
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.join(__dirname, "..");
const htmlSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "index.html"), "utf8");
const cssSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.css"), "utf8");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "sse.js"), "utf8");
const receiveRsSrc = fs.readFileSync(path.join(ROOT, "src", "rest", "receive.rs"), "utf8");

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
    let _clientHeight = 500;
    const scrollToCalls = [];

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
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const evt = { target: el, currentTarget: el, preventDefault() {}, ...e };
        for (const fn of [...(listeners[evt.type] || [])]) fn.call(el, evt);
        return evt;
      },
      click() { el.dispatchEvent({ type: "click" }); },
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
      focus() { document.activeElement = el; },
      blur() { if (document.activeElement === el) document.activeElement = document.body; },
      select() {},
      scrollIntoView() {},
      scrollTo(arg, y) {
        const opts = (typeof arg === "object" && arg) ? arg : { top: y ?? arg ?? 0 };
        scrollToCalls.push(opts);
        if (!el._deferScrollTo && typeof opts.top === "number") {
          _scrollTop = opts.top;
        }
      },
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
      get _scrollToCalls() { return scrollToCalls; },
      _deferScrollTo: false,
      _attrs: attrs,
    };
    return el;
  }

  const getEl = (id) => {
    const key = String(id);
    if (!elements.has(key)) {
      const tag = key === "q" || key === "chat-search-in" ? "input" : (key === "btn-scroll-bottom" ? "button" : "div");
      const el = makeEl(key, tag);
      if (key === "btn-scroll-bottom" || key === "scroll-down-badge") el.hidden = true;
      elements.set(key, el);
    }
    return elements.get(key);
  };
  getEl("msg-in").isContentEditable = true;
  getEl("btn-scroll-bottom");
  getEl("scroll-down-badge");
  getEl("msgs-stage");

  let focused = true;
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
      const ev = { type, target: document.body, preventDefault() {}, ...evt };
      for (const entry of [...(docListeners.get(type) || [])]) {
        if (entry.once) docListeners.set(type, (docListeners.get(type) || []).filter((x) => x !== entry));
        entry.fn(ev);
      }
      return ev;
    },
    hasFocus: () => focused,
    setFocused: (v) => { focused = Boolean(v); },
    body: makeEl("body", "body"),
    activeElement: null,
    documentElement: makeEl("html", "html"),
    title: "Ralo",
    cookie: "",
    hidden: false,
    visibilityState: "visible",
  };
  document.activeElement = document.body;

  return { document, getEl };
}

function createSandbox(fetchHandler) {
  const { document, getEl } = createMockDom();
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
    setTimeout: (fn, ms) => { const id = timers.length + 1; timers.push({ id, fn, ms, cleared: false }); return id; },
    clearTimeout: (id) => { const t = timers.find((x) => x.id === id); if (t) t.cleared = true; },
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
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
  const sseMod = { exports: {} };
  vm.runInNewContext(sseSrc, { module: sseMod, setTimeout: sandbox.setTimeout, clearTimeout: sandbox.clearTimeout, window: sandbox });
  sandbox.ZaloSse = sseMod.exports;
  vm.runInNewContext(appSrc, sandbox, { filename: "static/zalo/app.js" });
  return { sandbox, hook: hookData, document, getEl, seenCalls, apiCalls, timers };
}

function setupLongThread(box, hook, threadId = "u1", unread = 0) {
  const { S } = hook;
  S.uid = "me-1";
  S.tab = "chats";
  S.conv["user|" + threadId] = {
    thread_type: "user",
    thread_id: threadId,
    count: 50,
    incoming_count: 25,
    unread,
    name: "Lan",
    stranger: false,
  };
  S.cur = { id: threadId, type: "user", name: "Lan" };
  S.msgs = [];
  for (let i = 1; i <= 30; i++) {
    S.msgs.push({ _id: "m" + i, id: "m" + i, _t: 1000 + i, sender_id: i % 2 ? threadId : "me", _out: !(i % 2), text: "Tin " + i, kind: "text" });
  }
  box.scrollHeight = 2000;
  box.clientHeight = 500;
  box.scrollTop = 1500;
  hook.renderMsgs();
  box.scrollHeight = 2000;
  box.scrollTop = 1500;
}

test("1. Hợp đồng HTML/CSS/Rust: có đủ phần tử, style chủ đề không dùng color-mix mới, backend hỗ trợ mark_read", () => {
  assert.match(htmlSrc, /id="msgs-stage"/);
  assert.match(htmlSrc, /id="btn-scroll-bottom"/);
  assert.match(htmlSrc, /id="scroll-down-badge"/);
  assert.match(htmlSrc, /data-i="arrow_down"/);

  assert.match(cssSrc, /\.msgs-stage\b/);
  assert.match(cssSrc, /\.scroll-down-btn\b/);
  assert.match(cssSrc, /\.scroll-down-badge\b/);
  assert.match(cssSrc, /data-theme="amoled"[^\n]*\.scroll-down-btn/);
  assert.match(cssSrc, /data-theme="contrast"[^\n]*\.scroll-down-btn/);
  assert.match(cssSrc, /prefers-reduced-motion/);

  const cssSliceStart = cssSrc.indexOf(".msgs-stage");
  assert.ok(cssSliceStart > 0);
  const newCssSlice = cssSrc.slice(cssSliceStart);
  assert.equal(newCssSlice.includes("color-mix("), false, "CSS nút cuộn xuống không được dùng color-mix() trần không có dự phòng");

  assert.match(appSrc, /arrow_down:/);
  assert.match(receiveRsSrc, /params\.get\("mark_read"\)/);
});

test("2. Ngưỡng ~1 màn hình: ẩn ở đáy & < 1 màn hình, hiện khi cuộn lên > 1 màn hình", () => {
  const { hook, getEl } = createSandbox();
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  setupLongThread(box, hook);

  hook.syncScrollDownBtn();
  assert.equal(btn.hidden, true, "ở đáy phải ẩn nút");

  // Cuộn lên 300px (< clientHeight 500px) và chưa có tin mới -> vẫn ẩn
  box.scrollTop = 1200;
  box.dispatchEvent({ type: "scroll" });
  assert.equal(btn.hidden, true, "cuộn lên chưa quá 1 màn hình và không có tin mới -> vẫn ẩn");

  // Cuộn lên 600px (> clientHeight 500px) -> hiện nút, badge ẩn
  box.scrollTop = 900;
  box.dispatchEvent({ type: "scroll" });
  assert.equal(btn.hidden, false, "cuộn lên quá 1 màn hình -> hiện nút");
  assert.equal(badge.hidden, true, "không có tin mới -> ẩn badge");

  // Cuộn lại về đáy -> ẩn nút
  box.scrollTop = 1500;
  box.dispatchEvent({ type: "scroll" });
  assert.equal(btn.hidden, true, "về đáy -> ẩn nút");
});

test("3. Cuộn lên + tin mới đến: KHÔNG tự kéo xuống, KHÔNG gọi /seen, KHÔNG giảm unread, hiện badge số tin (và 99+)", async () => {
  const { hook, getEl, seenCalls } = createSandbox();
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  setupLongThread(box, hook);

  // Cuộn lên xem lịch sử
  box.scrollTop = 200;
  box.dispatchEvent({ type: "scroll" });
  assert.equal(btn.hidden, false);

  // Giả lập chiều cao tăng khi renderMsgs chạy
  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    box.scrollHeight = 2300;
  };

  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m101", sender_id: "u1", text: "Moi 1", time: 2001 } });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m102", sender_id: "u1", text: "Moi 2", time: 2002 } });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m102", sender_id: "u1", text: "Moi 2", time: 2002 } });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m103", sender_id: "u1", text: "Moi 3", time: 2003 } });

  await new Promise((r) => setImmediate(r));

  assert.equal(box.scrollTop, 200, "không được tự kéo scrollTop xuống khi đang đọc lịch sử");
  assert.equal(seenCalls.length, 0, "không được gọi /seen khi đang cuộn lên");
  assert.equal(hook.S.conv["user|u1"].unread, 3, "unread của hội thoại phải tăng thành 3");
  assert.equal(btn.hidden, false);
  assert.equal(btn.classList.contains("has-new"), true);
  assert.equal(badge.hidden, false);
  assert.equal(badge.textContent, "3", "badge phải đếm đúng 3 tin mới (chống trùng)");

  // Gửi thêm 98 tin khác nhau -> tổng 101 -> badge "99+"
  for (let i = 104; i <= 201; i++) {
    hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m" + i, sender_id: "u1", text: "Tin " + i, time: 2000 + i } });
  }
  assert.equal(badge.textContent, "99+");
});

test("4. Cuộn lên nhẹ (< 1 màn hình nhưng >= 90px) + tin mới -> vẫn hiện nút kèm badge và không đọc ngay", async () => {
  const { hook, getEl, seenCalls } = createSandbox();
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  setupLongThread(box, hook);

  box.scrollTop = 1300; // cách đáy 200px (< 500px, >= 90px)
  box.dispatchEvent({ type: "scroll" });
  assert.equal(btn.hidden, true);

  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m301", sender_id: "u1", text: "Moi nhe", time: 3001 } });
  await new Promise((r) => setImmediate(r));

  assert.equal(seenCalls.length, 0);
  assert.equal(btn.hidden, false, "có tin mới khi không ở đáy phải hiện nút dù cuộn lên < 1 màn hình");
  assert.equal(badge.hidden, false);
  assert.equal(badge.textContent, "1");
});

test("5. Bấm nút xuống tin mới nhất -> cuộn mượt tới đáy mới gọi /seen đúng 1 lần", async () => {
  const { hook, getEl, seenCalls } = createSandbox();
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  setupLongThread(box, hook);

  box.scrollTop = 200;
  box.dispatchEvent({ type: "scroll" });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m101", sender_id: "u1", text: "A", time: 2001 } });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m102", sender_id: "u1", text: "B", time: 2002 } });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m103", sender_id: "u1", text: "C", time: 2003 } });
  assert.equal(seenCalls.length, 0);

  // Mô phỏng cuộn mượt: scrollTo chưa chạm đáy ngay lập tức
  box._deferScrollTo = true;
  btn.click();
  assert.equal(box._scrollToCalls.length, 1);
  assert.equal(box._scrollToCalls[0].behavior, "smooth");
  assert.equal(seenCalls.length, 0, "chưa chạm đáy trong lúc cuộn mượt thì chưa được gọi /seen");

  // Hoàn tất cuộn xuống đáy
  box.scrollTop = box.scrollHeight - box.clientHeight;
  box.dispatchEvent({ type: "scroll" });
  await new Promise((r) => setImmediate(r));

  assert.equal(btn.hidden, true);
  assert.equal(badge.hidden, true);
  assert.equal(hook.S.conv["user|u1"].unread, 0);
  assert.equal(seenCalls.length, 1, "phải gọi /seen đúng 1 lần khi chạm đáy");
  assert.deepEqual([...seenCalls[0].body.msg_ids], ["m101", "m102", "m103"]);

  // Bắn lại scroll ở đáy -> không gửi trùng /seen
  box.dispatchEvent({ type: "scroll" });
  await new Promise((r) => setImmediate(r));
  assert.equal(seenCalls.length, 1);
});

test("6. Tự cuộn tay về đáy (không bấm nút) -> chỉ đọc khi chạm đáy", async () => {
  const { hook, getEl, seenCalls } = createSandbox();
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  setupLongThread(box, hook);

  box.scrollTop = 200;
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m401", sender_id: "u1", text: "1", time: 4001 } });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m402", sender_id: "u1", text: "2", time: 4002 } });

  // Cuộn xuống dở dang (cách đáy 300px)
  box.scrollTop = box.scrollHeight - box.clientHeight - 300;
  box.dispatchEvent({ type: "scroll" });
  assert.equal(seenCalls.length, 0);
  assert.equal(btn.hidden, false);
  assert.equal(badge.textContent, "2");

  // Cuộn chạm đáy
  box.scrollTop = box.scrollHeight - box.clientHeight;
  box.dispatchEvent({ type: "scroll" });
  await new Promise((r) => setImmediate(r));
  assert.equal(btn.hidden, true);
  assert.equal(badge.hidden, true);
  assert.equal(seenCalls.length, 1);
  assert.deepEqual([...seenCalls[0].body.msg_ids], ["m401", "m402"]);
  assert.equal(hook.S.conv["user|u1"].unread, 0);
});

test("7. Đang ở đáy + tab visible + có focus -> giữ hành vi tự cuộn và đọc ngay", async () => {
  const { hook, getEl, seenCalls } = createSandbox();
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  setupLongThread(box, hook);

  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    box.scrollHeight = 2120;
  };

  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m501", sender_id: "u1", text: "Ngay", time: 5001 } });
  await new Promise((r) => setImmediate(r));

  assert.equal(box.scrollTop, 2120, "đang ở đáy và đang nhìn -> tự cuộn xuống cuối");
  assert.equal(seenCalls.length, 1);
  assert.deepEqual([...seenCalls[0].body.msg_ids], ["m501"]);
  assert.equal(hook.S.conv["user|u1"].unread, 0);
  assert.equal(btn.hidden, true);
});

test("8. Tab ẩn hoặc mất focus -> không tự cuộn, không gọi /seen, tăng unread; chỉ đọc khi quay lại visible + focus ở đáy", async () => {
  const { sandbox, hook, document, getEl, seenCalls } = createSandbox();
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  setupLongThread(box, hook);

  // Ca A: tab đang ẩn ở đáy
  document.hidden = true;
  document.visibilityState = "hidden";
  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    box.scrollHeight = 2050; // tăng nhẹ 50px (< 90px)
  };

  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m601", sender_id: "u1", text: "An", time: 6001 } });
  await new Promise((r) => setImmediate(r));

  assert.equal(box.scrollTop, 1500, "tab ẩn không tự kéo scrollTop");
  assert.equal(seenCalls.length, 0, "tab ẩn không được gọi /seen");
  assert.equal(hook.S.conv["user|u1"].unread, 1);
  assert.match(document.title, /^\(1\)/);

  // Quay lại visible nhưng chưa focus -> vẫn chưa đọc
  document.hidden = false;
  document.visibilityState = "visible";
  document.setFocused(false);
  document.dispatchDocEvent("visibilitychange");
  await new Promise((r) => setImmediate(r));
  assert.equal(seenCalls.length, 0, "visible nhưng mất focus chưa được đánh dấu đã đọc");

  // Nhận thêm 1 tin khi mất focus -> không đọc ngay
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m602", sender_id: "u1", text: "Mat focus", time: 6002 } });
  assert.equal(seenCalls.length, 0);
  assert.equal(hook.S.conv["user|u1"].unread, 2);

  // Nếu chiều cao tin mới đẩy đáy xa hơn (> 1 màn hình) khi vừa quay lại focus -> chưa đọc ngay, phải hiện nút + badge
  box.scrollHeight = 2600; // dist = 2600 - 1500 - 500 = 600 > 500
  document.setFocused(true);
  sandbox.dispatchWinEvent("focus");
  await new Promise((r) => setImmediate(r));
  assert.equal(seenCalls.length, 0, "chưa nhìn thấy tin mới ở đáy thì focus lại vẫn không được đọc");
  assert.equal(btn.hidden, false);
  assert.equal(badge.textContent, "2");

  // Khi bấm nút về đáy -> mới đánh dấu đã đọc 1 lần
  btn.click();
  await new Promise((r) => setImmediate(r));
  assert.equal(seenCalls.length, 1);
  assert.deepEqual([...seenCalls[0].body.msg_ids], ["m601", "m602"]);
  assert.equal(hook.S.conv["user|u1"].unread, 0);
});

test("9. Đổi hội thoại và tải thêm lịch sử phía trên không nhảy nút / không đếm sai / không tự đọc", async () => {
  const { hook, getEl, seenCalls, apiCalls } = createSandbox(async (url) => {
    if (url.includes("offset=50")) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          messages: [{ id: "m0", time: 500, sender_id: "u1", text: "Tin cu" }],
          has_more: false,
          next_offset: 51,
        }),
      };
    }
    return { ok: true, status: 200, json: async () => ({ messages: [], files: [], reactions: {} }) };
  });
  const box = getEl("msgs");
  const btn = getEl("btn-scroll-bottom");
  const badge = getEl("scroll-down-badge");
  setupLongThread(box, hook, "u1", 0);
  hook.S.hasMore = true;
  hook.S.nextOffset = 50;

  box.scrollTop = 100;
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m701", sender_id: "u1", text: "Moi A1", time: 7001 } });
  hook.onMessageEvent({ thread_type: "user", thread_id: "u1", msg: { id: "m702", sender_id: "u1", text: "Moi A2", time: 7002 } });
  assert.equal(badge.textContent, "2");

  const origReplace = box.replaceChildren.bind(box);
  box.replaceChildren = (...cs) => {
    origReplace(...cs);
    if (hook.S.msgs.some((m) => m._id === "m0")) box.scrollHeight = 2600;
  };
  await hook.loadMoreHistory();

  assert.equal(box.scrollTop, 700, "phải giữ đúng vị trí cuộn khi tải thêm tin cũ");
  assert.equal(seenCalls.length, 0, "tải thêm tin cũ phía trên không được gọi /seen");
  assert.equal(btn.hidden, false);
  assert.equal(badge.textContent, "2", "số tin mới chưa đọc không bị reset khi tải tin cũ");
  assert.equal(hook.S.conv["user|u1"].unread, 2);

  // Đổi sang hội thoại B -> reset nút/badge của khung chat, giữ nguyên unread=2 của A
  apiCalls.length = 0;
  hook.openThread({ id: "u2", type: "user", name: "Minh" });
  assert.equal(btn.hidden, true);
  assert.equal(badge.hidden, true);
  assert.equal(hook.S.unreadNewIds.length, 0);
  assert.equal(hook.S.conv["user|u1"].unread, 2, "đổi sang hội thoại khác không làm mất số chưa đọc của A");
});
