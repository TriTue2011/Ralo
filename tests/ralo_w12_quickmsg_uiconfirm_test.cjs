// Kiểm thử W12: Xóa tin nhắn nhanh dùng uiConfirm (không gọi window.confirm trên macOS desktop)
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appPath = path.join(ROOT, "static", "zalo", "app.js");
const appSrc = fs.readFileSync(appPath, "utf8");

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
    if (!elements.has(id)) elements.set(id, makeEl(id, "div"));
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

  for (const id of [
    "msg-in", "btn-send", "btn-like", "btn-quickmsg", "btn-more", "btn-rec",
    "btn-sticker", "btn-emoji", "btn-attach", "btn-img", "btn-thread-svc",
    "btn-font", "btn-cog", "me-btn",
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
  return { sandbox, hook: hookData, document, getEl, findEl: origGetById, elements };
}

function stripJsCommentsPreserveLines(src) {
  let out = "";
  let i = 0;
  const n = src.length;
  let prevNonWs = "";
  let prevWord = "";

  const isWordChar = (c) => /[A-Za-z0-9_$]/.test(c);
  const regexAllowedAfterWord = new Set(["return", "throw", "case", "delete", "void", "typeof", "in", "of", "else", "yield", "await", "do"]);
  const regexAllowedAfterChar = new Set(["", "(", "[", "{", ",", ";", "=", ":", "!", "&", "|", "?", "+", "-", "*", "%", "^", "~", "<", ">", "\n"]);

  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];

    if (ch === "/" && next === "/") {
      out += "  ";
      i += 2;
      while (i < n && src[i] !== "\n") {
        out += " ";
        i++;
      }
      continue;
    }

    if (ch === "/" && next === "*") {
      out += "  ";
      i += 2;
      while (i < n && !(src[i] === "*" && src[i + 1] === "/")) {
        out += src[i] === "\n" ? "\n" : " ";
        if (src[i] === "\n") prevNonWs = "\n";
        i++;
      }
      if (i < n) {
        out += "  ";
        i += 2;
      }
      continue;
    }

    if (ch === "'" || ch === '"' || ch === "`") {
      const quote = ch;
      out += ch;
      i++;
      while (i < n) {
        const c = src[i];
        out += c;
        if (c === "\\") {
          i++;
          if (i < n) {
            out += src[i];
            i++;
          }
          continue;
        }
        i++;
        if (c === quote) break;
      }
      prevNonWs = quote;
      prevWord = "";
      continue;
    }

    if (ch === "/" && (regexAllowedAfterChar.has(prevNonWs) || regexAllowedAfterWord.has(prevWord))) {
      out += ch;
      i++;
      let inClass = false;
      while (i < n) {
        const c = src[i];
        out += c;
        if (c === "\\") {
          i++;
          if (i < n) {
            out += src[i];
            i++;
          }
          continue;
        }
        if (c === "[") inClass = true;
        else if (c === "]" && inClass) inClass = false;
        else if (c === "/" && !inClass) {
          i++;
          break;
        } else if (c === "\n") {
          i++;
          break;
        }
        i++;
      }
      prevNonWs = "/";
      prevWord = "";
      continue;
    }

    out += ch;
    if (ch === "\n") {
      prevNonWs = "\n";
      prevWord = "";
    } else if (!/\s/.test(ch)) {
      if (isWordChar(ch)) {
        let j = i;
        while (j < n && isWordChar(src[j])) j++;
        prevWord = src.slice(i, j);
        prevNonWs = src[j - 1];
        out += src.slice(i + 1, j);
        i = j;
        continue;
      }
      prevNonWs = ch;
      prevWord = "";
    }
    i++;
  }
  return out;
}

async function flushMicrotasks() {
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
}

test("Static check: static/zalo/app.js không có lệnh gọi confirm() trần ngoài uiConfirm()", () => {
  const stripped = stripJsCommentsPreserveLines(appSrc);
  const lines = stripped.split("\n");

  const uiConfirmMatch = /function\s+uiConfirm\s*\(/.exec(stripped);
  assert.ok(uiConfirmMatch, "Phải tồn tại định nghĩa function uiConfirm trong static/zalo/app.js");

  const uiConfirmStartLine = stripped.slice(0, uiConfirmMatch.index).split("\n").length;
  let uiConfirmEndLine = uiConfirmStartLine;
  let depth = 0;
  let seenBrace = false;
  for (let ln = uiConfirmStartLine; ln <= lines.length; ln++) {
    const line = lines[ln - 1];
    for (const c of line) {
      if (c === "{") { depth++; seenBrace = true; }
      else if (c === "}") { depth--; }
    }
    if (seenBrace && depth <= 0) {
      uiConfirmEndLine = ln;
      break;
    }
  }
  assert.ok(uiConfirmEndLine >= uiConfirmStartLine, "Phải xác định được phạm vi hàm uiConfirm");

  const bareConfirmRe = /(?<![A-Za-z0-9_$])(?:window\s*\.\s*)?confirm\s*\(/;
  const violations = [];
  for (let i = 0; i < lines.length; i++) {
    const lineNo = i + 1;
    if (lineNo >= uiConfirmStartLine && lineNo <= uiConfirmEndLine) continue;
    if (bareConfirmRe.test(lines[i])) {
      violations.push(`Dòng ${lineNo}: ${appSrc.split("\n")[i].trim()}`);
    }
  }

  assert.deepEqual(
    violations,
    [],
    `Phát hiện lời gọi confirm() trần ngoài uiConfirm():\n${violations.join("\n")}`
  );
});

test('macOS desktop (S.desktop = "macos"): bấm Xóa dùng #ui-modal-dlg thay window.confirm, hỗ trợ Huỷ và Đồng ý', async () => {
  let items = [{ id: "5", keyword: "hi", title: "Xin chào!" }];
  const removeCalls = [];

  const { hook, document, findEl } = createSandbox(
    async (url, init) => {
      const u = String(url);
      const body = init && init.body ? JSON.parse(init.body) : {};
      if (u.includes("/api/app/status")) {
        return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "macos" }) };
      }
      if (u.includes("/api/status")) {
        return { ok: true, status: 200, json: async () => ({ uid: "u99", login: false }) };
      }
      if (u.includes("/api/svc/get_quick_message")) {
        return { ok: true, status: 200, json: async () => ({ data: { items: items.slice() } }) };
      }
      if (u.includes("/api/svc/remove_quick_message") || u.includes("/api/svc/delete_quick_message")) {
        removeCalls.push({ url: u, body });
        items = items.filter((it) => String(it.id) !== String(body.item_ids ?? body.item_id ?? ""));
        return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
      }
      return { ok: true, status: 200, json: async () => ({ data: {} }) };
    },
    {
      confirm() {
        throw new Error("native confirm must not be called on macos");
      },
    }
  );

  await flushMicrotasks();
  const { S, openQuickMsgModal } = hook;
  S.desktop = "macos";
  S.uid = "u99";
  S.cur = { id: "t1", type: "user", name: "An" };

  await openQuickMsgModal();
  const qmDlg = findEl("qm-dlg");
  assert.ok(qmDlg, "Phải mở modal #qm-dlg");

  const getDelBtn = () => {
    const row = qmDlg.querySelectorAll(".qm-row")[0];
    assert.ok(row, "Phải có dòng tin nhắn nhanh trong #qm-dlg");
    const btn = row.querySelectorAll("button").find((b) => b.textContent === "Xóa");
    assert.ok(btn, 'Phải có nút "Xóa"');
    return btn;
  };

  // 1. Bấm "Xóa" -> hiện #ui-modal-dlg (không gọi native window.confirm)
  getDelBtn().click();
  let uiDlg = document.body.querySelector("#ui-modal-dlg");
  assert.ok(uiDlg, "Phải hiện #ui-modal-dlg khi bấm Xóa trên macOS");

  // 2. Bấm "Huỷ" -> đóng modal, không gọi API xóa
  const cancelBtn = uiDlg.querySelectorAll("button").find((b) => b.textContent === "Huỷ");
  assert.ok(cancelBtn, 'Phải có nút "Huỷ" trong #ui-modal-dlg');
  cancelBtn.click();
  await flushMicrotasks();

  assert.equal(document.body.querySelector("#ui-modal-dlg"), null, "#ui-modal-dlg phải đóng sau khi bấm Huỷ");
  assert.equal(findEl("ui-modal-dlg"), null);
  assert.equal(removeCalls.length, 0, "Không được gọi remove_quick_message khi bấm Huỷ");
  assert.equal(qmDlg.querySelectorAll(".qm-row").length, 1, "Tin nhắn nhanh vẫn còn trong danh sách");

  // 3. Bấm "Xóa" lại, rồi bấm "Đồng ý" -> gọi API xóa và xoá khỏi danh sách
  getDelBtn().click();
  uiDlg = document.body.querySelector("#ui-modal-dlg");
  assert.ok(uiDlg, "Phải hiện #ui-modal-dlg lần thứ hai");

  const okBtn = uiDlg.querySelectorAll("button").find((b) => b.textContent === "Đồng ý");
  assert.ok(okBtn, 'Phải có nút "Đồng ý" trong #ui-modal-dlg');
  okBtn.click();
  await flushMicrotasks();

  assert.equal(document.body.querySelector("#ui-modal-dlg"), null, "#ui-modal-dlg phải đóng sau khi bấm Đồng ý");
  assert.equal(removeCalls.length, 1, "Phải gọi remove_quick_message khi bấm Đồng ý");
  assert.deepEqual(removeCalls[0].body, { item_ids: "5" });
  assert.equal(qmDlg.querySelectorAll(".qm-row").length, 0, "Mục đã xóa phải biến mất khỏi danh sách");
});

test('Non-macOS (S.desktop = ""): bấm Xóa ủy quyền cho window.confirm như trước', async () => {
  let items = [{ id: "5", keyword: "hi", title: "Xin chào!" }];
  const removeCalls = [];
  const confirmCalls = [];
  let confirmResult = false;

  const { hook, document, findEl } = createSandbox(
    async (url, init) => {
      const u = String(url);
      const body = init && init.body ? JSON.parse(init.body) : {};
      if (u.includes("/api/app/status")) {
        return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
      }
      if (u.includes("/api/status")) {
        return { ok: true, status: 200, json: async () => ({ uid: "u99", login: false }) };
      }
      if (u.includes("/api/svc/get_quick_message")) {
        return { ok: true, status: 200, json: async () => ({ data: { items: items.slice() } }) };
      }
      if (u.includes("/api/svc/remove_quick_message") || u.includes("/api/svc/delete_quick_message")) {
        removeCalls.push({ url: u, body });
        items = items.filter((it) => String(it.id) !== String(body.item_ids ?? body.item_id ?? ""));
        return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
      }
      return { ok: true, status: 200, json: async () => ({ data: {} }) };
    },
    {
      confirm(msg) {
        confirmCalls.push(msg);
        return confirmResult;
      },
    }
  );

  await flushMicrotasks();
  const { S, openQuickMsgModal, uiConfirm } = hook;
  S.desktop = "";
  S.uid = "u99";
  S.cur = { id: "t1", type: "user", name: "An" };

  assert.equal(await uiConfirm("Thử?"), false);
  assert.equal(confirmCalls.length, 1);

  await openQuickMsgModal();
  const qmDlg = findEl("qm-dlg");
  assert.ok(qmDlg);

  const getDelBtn = () => qmDlg.querySelectorAll(".qm-row")[0].querySelectorAll("button").find((b) => b.textContent === "Xóa");

  // window.confirm trả về false -> không xóa
  confirmResult = false;
  getDelBtn().click();
  await flushMicrotasks();
  assert.equal(document.body.querySelector("#ui-modal-dlg"), null, "Không mở #ui-modal-dlg khi không phải macOS");
  assert.equal(confirmCalls.length, 2);
  assert.equal(removeCalls.length, 0);
  assert.equal(qmDlg.querySelectorAll(".qm-row").length, 1);

  // window.confirm trả về true -> gọi xóa và cập nhật danh sách
  confirmResult = true;
  getDelBtn().click();
  await flushMicrotasks();
  assert.equal(document.body.querySelector("#ui-modal-dlg"), null);
  assert.equal(confirmCalls.length, 3);
  assert.equal(removeCalls.length, 1);
  assert.deepEqual(removeCalls[0].body, { item_ids: "5" });
  assert.equal(qmDlg.querySelectorAll(".qm-row").length, 0);
});
