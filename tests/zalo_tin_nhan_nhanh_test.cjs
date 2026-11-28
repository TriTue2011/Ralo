// Kiểm thử Chức năng 2: Tin nhắn nhanh (/ Quick Messages + CRUD đồng bộ Zalo)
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
    let focusCount = 0;

    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children,
      get childNodes() { return children; },
      listeners,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: null,
      value: "",
      checked: false,
      disabled: false,
      isContentEditable: id === "msg-in",
      isConnected: true,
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
        if (k === "id") { el.id = s; elements.set(s, el); }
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
        let defaultPrevented = false;
        const evt = {
          target: el,
          currentTarget: el,
          preventDefault() { defaultPrevented = true; },
          stopPropagation() {},
          get defaultPrevented() { return defaultPrevented; },
          ...e,
        };
        for (const fn of listeners[evt.type] || []) fn.call(el, evt);
        return evt;
      },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) { for (const x of c.children) { x.parentNode = el; children.push(x); } c.children = []; return c; }
        c.parentNode = el;
        children.push(c);
        return c;
      },
      insertBefore(c) {
        if (!c) return c;
        if (c.nodeType === 11) { for (let i = c.children.length - 1; i >= 0; i--) { c.children[i].parentNode = el; children.unshift(c.children[i]); } c.children = []; return c; }
        c.parentNode = el;
        children.unshift(c);
        return c;
      },
      get firstChild() { return children[0] || null; },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { for (const x of c.children) { x.parentNode = el; children.push(x); } c.children = []; }
          else if (c.nodeType) { c.parentNode = el; children.push(c); }
          else children.push({ nodeType: 3, textContent: String(c), nodeValue: String(c), parentNode: el });
        }
      },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith() {},
      remove() {
        el.isConnected = false;
        if (el.id && elements.get(el.id) === el) elements.delete(el.id);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const i = el.parentNode.children.indexOf(el);
          if (i >= 0) el.parentNode.children.splice(i, 1);
        }
      },
      focus() { focusCount++; document.activeElement = el; },
      blur() {},
      click() { return el.dispatchEvent({ type: "click" }); },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c === target || (typeof c.contains === "function" && c.contains(target)));
      },
      closest(sel) {
        if (sel.startsWith("#") && el.id === sel.slice(1)) return el;
        if (sel.startsWith(".") && classes.has(sel.slice(1))) return el;
        return null;
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const match = (n) => {
          if (!n || n.nodeType !== 1) return false;
          if (sel.startsWith("#")) return n.id === sel.slice(1);
          if (sel.startsWith(".")) return n.classList && n.classList.contains(sel.slice(1));
          return n.tagName.toLowerCase() === sel.toLowerCase();
        };
        const walk = (n) => {
          for (const c of n.children || []) {
            if (match(c)) out.push(c);
            if (c.children) walk(c);
          }
        };
        walk(el);
        return out;
      },
      get textContent() {
        if (children.length) return children.map((c) => c.textContent || "").join("");
        return text;
      },
      set textContent(v) {
        text = String(v ?? "");
        children.length = 0;
        if (text) children.push({ nodeType: 3, textContent: text, nodeValue: text, parentNode: el });
      },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      get _focusCount() { return focusCount; },
    };
    if (id) elements.set(id, el);
    return el;
  }

  const body = makeEl("body", "body");
  const cinput = makeEl("cinput-wrap", "div");
  cinput.className = "cinput";
  body.append(cinput);

  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id, id === "msg-in" ? "div" : "div"));
    return elements.get(id);
  };

  const document = {
    body,
    documentElement: makeEl("html", "html"),
    activeElement: null,
    hidden: false,
    title: "",
    getElementById: (id) => elements.get(String(id)) || null,
    querySelector: (sel) => {
      if (sel === ".cinput") return cinput;
      if (sel.startsWith("#")) return getEl(sel.slice(1));
      return body.querySelector(sel) || makeEl("", "div");
    },
    querySelectorAll: (sel) => body.querySelectorAll(sel),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? ""), nodeValue: String(t ?? "") }),
    addEventListener(t, fn) { (docListeners.get(t) || docListeners.set(t, []).get(t)).push(fn); },
    removeEventListener(t, fn) { if (docListeners.has(t)) docListeners.set(t, docListeners.get(t).filter((f) => f !== fn)); },
    dispatchDocEvent(t, extra) {
      let defaultPrevented = false;
      const evt = { type: t, target: body, preventDefault() { defaultPrevented = true; }, get defaultPrevented() { return defaultPrevented; }, ...extra };
      for (const fn of docListeners.get(t) || []) fn(evt);
      return evt;
    },
  };
  document.activeElement = body;

  // Khởi tạo trước các phần tử cần thiết mà app.js gọi $()
  for (const id of [
    "msg-in", "btn-send", "btn-like", "btn-quickmsg", "btn-more", "btn-rec",
    "btn-sticker", "btn-emoji", "btn-attach", "btn-img", "btn-thread-svc",
    "btn-font", "btn-cog", "me-btn", "acc-quick", "acc-quick-row",
    "composer", "msgs", "q", "btn-reload", "btn-call", "btn-video",
    "btn-info", "chat-back", "qr", "qr-again", "qr-back", "mainpane",
    "file-in", "img-in", "stickers", "emoji", "toast", "pane-chat",
  ]) {
    getEl(id);
  }
  getEl("stickers").hidden = true;
  getEl("emoji").hidden = true;

  return { document, getEl, elements };
}

function createSandbox(fetchHandler, extraWin = {}) {
  const { document, getEl, elements } = createMockDom();
  let hookData = null;

  const origGetById = document.getElementById;
  document.getElementById = (id) => origGetById(id) || getEl(String(id));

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
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", hash: "" },
    history: { replaceState() {} },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {},
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
    ...extraWin,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.runInNewContext(appSrc, sandbox, { filename: "static/zalo/app.js" });
  return { sandbox, hook: hookData, document, getEl, elements };
}

test("index.html, app.css và app.js có đầy đủ nút, style, icon và giữ nguyên comment mốc pin", () => {
  const recIdx = htmlSrc.indexOf('id="btn-rec"');
  const qmIdx = htmlSrc.indexOf('id="btn-quickmsg"');
  const svcIdx = htmlSrc.indexOf('id="btn-thread-svc"');
  assert.ok(recIdx > 0 && qmIdx > recIdx && svcIdx > qmIdx, "#btn-quickmsg phải nằm sau #btn-rec và trước #btn-thread-svc");
  assert.ok(htmlSrc.includes('id="btn-quickmsg"') && htmlSrc.includes('data-i="bolt"'));

  for (const cls of [".quick-msgs", ".qm-item", ".qm-kw", ".qm-txt", ".qm-foot", ".qm-empty", ".qm-box", ".qm-form", ".qm-list", ".qm-row"]) {
    assert.ok(cssSrc.includes(cls), `Thiếu ${cls} trong app.css`);
  }

  const pinsS = appSrc.indexOf("// ---- Thanh tin ghim trên cùng khung chat nhóm");
  const pinsE = appSrc.indexOf("// Ảnh nhiều tấm gửi một lúc (album)");
  assert.ok(pinsS > 0 && pinsE > pinsS, "Phải giữ nguyên 2 dòng comment mốc cho zalo_tin_ghim_test.cjs");

  const { hook, getEl } = createSandbox();
  assert.ok(hook.ICONS.bolt, "ICONS.bolt phải tồn tại");
  assert.ok(getEl("quick-msgs"), "Popover #quick-msgs phải được gắn vào DOM khi khởi tạo");
  assert.equal(getEl("quick-msgs").hidden, true);
});

test("normalizeQuickMessages xử lý đa dạng payload, bỏ '/' thừa và lọc phần tử thiếu dữ liệu", () => {
  const { hook } = createSandbox();
  const { normalizeQuickMessages } = hook;
  const plainList = (x) => JSON.parse(JSON.stringify(normalizeQuickMessages(x)));

  assert.deepEqual(plainList(null), []);
  assert.deepEqual(plainList([
    null,
    "invalid",
    ["arr"],
    { id: 1, keyword: "/stk", message: { title: "1900123456 Techcombank" } },
    { id: 2, keyword: "  //chao  ", message: "  Xin chào anh/chị  " },
    { id: 3, keyword: "empty_title", message: "   " },
    { id: 4, keyword: "///", message: "Thiếu keyword" },
  ]), [
    { id: "1", keyword: "stk", title: "1900123456 Techcombank" },
    { id: "2", keyword: "chao", title: "Xin chào anh/chị" },
  ]);

  assert.deepEqual(plainList({
    items: [{ itemId: "it-9", keyword: "dc", message: { text: "123 Lê Lợi" } }],
  }), [{ id: "it-9", keyword: "dc", title: "123 Lê Lợi" }]);

  assert.deepEqual(plainList({
    data: { items: [{ item_id: "it-10", keyword: "giolam", title: "8h - 17h30" }] },
  }), [{ id: "it-10", keyword: "giolam", title: "8h - 17h30" }]);

  assert.deepEqual(plainList({
    list: [{ id: "it-11", keyword: "camon", title: "Cảm ơn quý khách!" }],
  }), [{ id: "it-11", keyword: "camon", title: "Cảm ơn quý khách!" }]);
});

test("updateQuickMsgSuggest khớp /st -> stk, bỏ qua URL https://a/b, chọn bằng pickQuickMessage và phím tắt", () => {
  const { hook, getEl, document } = createSandbox();
  const { S, updateQuickMsgSuggest, pickQuickMessage } = hook;

  S.uid = "u1";
  S.quickMsgsUid = "u1";
  S.quickMsgs = [
    { id: "1", keyword: "stk", title: "STK: 0123456789 Vietcombank" },
    { id: "2", keyword: "chao", title: "Chào bạn, shop có thể giúp gì ạ?" },
    { id: "3", keyword: "diachi", title: "Số 1 Đại Cồ Việt" },
  ];

  const msgIn = getEl("msg-in");
  const box = getEl("quick-msgs");

  // Chưa mở hội thoại -> ẩn
  msgIn.textContent = "/st";
  updateQuickMsgSuggest();
  assert.equal(box.hidden, true);

  // Đã mở hội thoại, gõ /st -> hiện gợi ý khớp stk
  S.cur = { id: "t1", type: "user", name: "Lan" };
  msgIn.textContent = "/st";
  updateQuickMsgSuggest();
  assert.equal(box.hidden, false);
  const items = box.querySelectorAll(".qm-item");
  assert.equal(items.length, 1);
  assert.equal(items[0].querySelector(".qm-kw").textContent, "/stk");
  assert.equal(items[0].querySelector(".qm-txt").textContent, "STK: 0123456789 Vietcombank");
  assert.ok(box.querySelector(".qm-foot"), "Luôn có nút Quản lý tin nhắn nhanh…");

  // URL giữa câu không được kích hoạt popover
  msgIn.textContent = "xem https://a/b";
  updateQuickMsgSuggest();
  assert.equal(box.hidden, true);

  // Gõ "/" -> hiện tất cả (3 mục), điều hướng ArrowDown và chọn bằng Enter
  msgIn.textContent = "/";
  updateQuickMsgSuggest();
  assert.equal(box.hidden, false);
  assert.equal(box.querySelectorAll(".qm-item").length, 3);
  assert.equal(S.qmIdx, 0);

  const downEvt = msgIn.dispatchEvent({ type: "keydown", key: "ArrowDown" });
  assert.equal(downEvt.defaultPrevented, true);
  assert.equal(S.qmIdx, 1);

  const enterEvt = msgIn.dispatchEvent({ type: "keydown", key: "Enter" });
  assert.equal(enterEvt.defaultPrevented, true);
  assert.equal(msgIn.textContent, "Chào bạn, shop có thể giúp gì ạ?");
  assert.equal(box.hidden, true);

  // Esc đóng popover
  msgIn.textContent = "/dia";
  updateQuickMsgSuggest();
  assert.equal(box.hidden, false);
  const escEvt = msgIn.dispatchEvent({ type: "keydown", key: "Escape" });
  assert.equal(escEvt.defaultPrevented, true);
  assert.equal(box.hidden, true);

  // Click ngoài đóng popover
  msgIn.textContent = "/st";
  updateQuickMsgSuggest();
  assert.equal(box.hidden, false);
  document.dispatchDocEvent("click", { target: document.body });
  assert.equal(box.hidden, true);

  // Fallback pickQuickMessage trực tiếp
  msgIn.textContent = "/st";
  pickQuickMessage(S.quickMsgs[0], 3);
  assert.equal(msgIn.textContent, "STK: 0123456789 Vietcombank");
});

test("pickQuickMessage dùng window.getSelection + sel.modify + execCommand khi có sẵn Selection API", () => {
  const calls = [];
  let currentText = "/st";
  const fakeSel = {
    rangeCount: 1,
    getRangeAt: () => ({
      commonAncestorContainer: null,
      endContainer: null,
      endOffset: currentText.length,
    }),
    removeAllRanges() {},
    addRange() {},
    modify(dir, gran, unit) { calls.push(["modify", dir, gran, unit]); },
  };
  const { hook, getEl, document } = createSandbox(null, {
    getSelection: () => {
      const msgIn = getEl("msg-in");
      const tn = msgIn.firstChild;
      return {
        ...fakeSel,
        getRangeAt: () => ({
          commonAncestorContainer: tn || msgIn,
          startContainer: tn || msgIn,
          startOffset: currentText.length,
          endContainer: tn || msgIn,
          endOffset: currentText.length,
          collapsed: true,
          cloneRange() { return this; },
        }),
      };
    },
  });
  document.createRange = () => ({
    selectNodeContents() {},
    setEnd() {},
    collapse() {},
    cloneRange() { return this; },
    toString: () => currentText,
  });
  document.execCommand = (cmd, _ui, val) => {
    calls.push(["execCommand", cmd, val]);
    currentText = val;
    getEl("msg-in").textContent = val;
    return true;
  };

  const { S, updateQuickMsgSuggest, pickQuickMessage } = hook;
  S.cur = { id: "t1", type: "user", name: "Lan" };
  S.uid = "u1";
  S.quickMsgsUid = "u1";
  S.quickMsgs = [{ id: "1", keyword: "stk", title: "0123456" }];

  getEl("msg-in").textContent = "/st";
  updateQuickMsgSuggest();
  assert.equal(getEl("quick-msgs").hidden, false);

  pickQuickMessage(S.quickMsgs[0], 3);
  assert.equal(calls.filter((c) => c[0] === "modify").length, 3);
  assert.deepEqual(calls.find((c) => c[0] === "execCommand"), ["execCommand", "insertText", "0123456"]);
  assert.equal(getEl("msg-in").textContent, "0123456");
});

test("saveQuickMessage (add & update) và deleteQuickMessage gọi đúng API endpoint và schema tham số", async () => {
  const apiCalls = [];
  let serverItems = [
    { id: "10", keyword: "cu", title: "Nội dung cũ" },
  ];

  const { hook } = createSandbox(async (url, init) => {
    const u = String(url);
    const body = init && init.body ? JSON.parse(init.body) : {};
    apiCalls.push({ url: u, method: init && init.method, body });

    if (u.includes("/api/svc/get_quick_message")) {
      return { ok: true, status: 200, json: async () => ({ data: { items: serverItems } }) };
    }
    if (u.includes("/api/svc/add_quick_message")) {
      serverItems = [...serverItems, { id: "11", keyword: body.keyword, message: { title: body.title } }];
      return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
    }
    if (u.includes("/api/svc/update_quick_message")) {
      serverItems = serverItems.map((it) => (String(it.id) === String(body.item_id)
        ? { id: it.id, keyword: body.keyword, message: { title: body.title } }
        : it));
      return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
    }
    if (u.includes("/api/svc/remove_quick_message")) {
      serverItems = serverItems.filter((it) => String(it.id) !== String(body.item_ids));
      return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  });

  const { S, saveQuickMessage, deleteQuickMessage } = hook;
  S.uid = "acc1";

  // Thiếu dữ liệu -> throw lỗi
  await assert.rejects(() => saveQuickMessage({ keyword: "", title: "abc" }), /Cần nhập cả từ khóa và nội dung/);
  await assert.rejects(() => saveQuickMessage({ keyword: "stk", title: "   " }), /Cần nhập cả từ khóa và nội dung/);

  // Add
  const afterAdd = await saveQuickMessage({ keyword: "/moi", title: "Xin chào mới" });
  const addCall = apiCalls.find((c) => c.url.includes("/api/svc/add_quick_message"));
  assert.ok(addCall, "Phải gọi /api/svc/add_quick_message");
  assert.equal(addCall.method, "POST");
  assert.deepEqual(addCall.body, { keyword: "moi", title: "Xin chào mới" });
  assert.equal("confirm" in addCall.body, false, "Không cần confirm: true");
  assert.equal(afterAdd.length, 2);

  // Update
  const afterUpd = await saveQuickMessage({ id: "10", keyword: "/sua", title: "Đã cập nhật" });
  const updCall = apiCalls.find((c) => c.url.includes("/api/svc/update_quick_message"));
  assert.ok(updCall, "Phải gọi /api/svc/update_quick_message");
  assert.deepEqual(updCall.body, { item_id: "10", keyword: "sua", title: "Đã cập nhật" });
  assert.equal(afterUpd.find((x) => x.id === "10").title, "Đã cập nhật");

  // Delete
  const afterDel = await deleteQuickMessage("10");
  const delCall = apiCalls.find((c) => c.url.includes("/api/svc/remove_quick_message"));
  assert.ok(delCall, "Phải gọi /api/svc/remove_quick_message");
  assert.deepEqual(delCall.body, { item_ids: "10" });
  assert.equal(afterDel.length, 1);
  assert.equal(afterDel[0].id, "11");
});

test("openQuickMsgModal hiển thị danh sách, hỗ trợ Chèn/Sửa/Xóa và kiểm tra loadQuickMessages chống gọi trùng", async () => {
  let getCalls = 0;
  let resolveList;
  const { hook, document, getEl } = createSandbox(async (url) => {
    const u = String(url);
    if (u.includes("/api/svc/get_quick_message")) {
      getCalls++;
      return new Promise((res) => {
        resolveList = () => res({
          ok: true,
          status: 200,
          json: async () => ({ data: { items: [{ id: "5", keyword: "hi", title: "Xin chào!" }] } }),
        });
      });
    }
    return { ok: true, status: 200, json: async () => ({ data: {} }) };
  });

  const { S, loadQuickMessages, openQuickMsgModal } = hook;
  S.uid = "u99";
  S.cur = { id: "t1", type: "user", name: "An" };

  // Gọi song song không force -> chỉ 1 request get_quick_message
  const p1 = loadQuickMessages(false);
  const p2 = loadQuickMessages(false);
  assert.equal(getCalls, 1);
  resolveList();
  const [r1, r2] = await Promise.all([p1, p2]);
  assert.equal(r1.length, 1);
  assert.equal(r2.length, 1);

  // Mở modal (force=true -> gọi thêm 1 lần)
  const modalPromise = openQuickMsgModal();
  const dlg = document.getElementById("qm-dlg");
  assert.ok(dlg, "Phải tạo dialog #qm-dlg");
  assert.ok(dlg.classList.contains("fwd-dlg"));
  assert.equal(dlg.getAttribute("role"), "dialog");
  assert.equal(getCalls, 2);
  resolveList();
  await modalPromise;

  const rows = dlg.querySelectorAll(".qm-row");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].querySelector(".qm-kw").textContent, "/hi");

  // Bấm "Chèn" trong modal -> chèn vào #msg-in
  const insertBtn = rows[0].querySelectorAll("button").find((b) => b.textContent === "Chèn");
  assert.ok(insertBtn);
  insertBtn.click();
  assert.equal(getEl("msg-in").textContent, "Xin chào!");
});

test("Đổi uid trong boot() xoá cache S.quickMsgs, S.quickMsgsUid, S.quickMsgsErr", async () => {
  let currentUid = "uid-A";
  const { hook } = createSandbox(async (url) => {
    const u = String(url);
    if (u.includes("/api/app/status")) return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
    if (u.includes("/api/status")) return { ok: true, status: 200, json: async () => ({ uid: currentUid, login: false }) };
    return { ok: true, status: 200, json: async () => ({ accounts: [] }) };
  });

  const { S, boot } = hook;
  await boot();
  assert.equal(S.uid, "uid-A");

  S.quickMsgs = [{ id: "1", keyword: "a", title: "b" }];
  S.quickMsgsUid = "uid-A";
  S.quickMsgsErr = "lỗi cũ";

  // Đổi sang uid-B -> cache phải bị xóa sạch
  currentUid = "uid-B";
  await boot();
  assert.equal(S.uid, "uid-B");
  assert.equal(S.quickMsgs, null);
  assert.equal(S.quickMsgsUid, "");
  assert.equal(S.quickMsgsErr, "");
});
