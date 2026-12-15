"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const INDEX_HTML = fs.readFileSync(path.join(ROOT, "static/zalo/index.html"), "utf8");
const APP_CSS = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const APP_JS = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const TIMELINE_JS = fs.readFileSync(path.join(ROOT, "static/zalo/timeline.js"), "utf8");
const ERRORS_JS = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");

function parseSimpleSelector(part) {
  const tokens = [];
  const s = String(part || "").trim();
  const re = /(#[A-Za-z0-9_-]+|\.[A-Za-z0-9_-]+|\[[A-Za-z0-9_-]+(?:\^?="[^"]*"|\^?='[^']*')?\]|[A-Za-z0-9_-]+)/g;
  let m;
  while ((m = re.exec(s))) tokens.push(m[1]);
  return tokens;
}

function matchesSimple(node, part) {
  if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
  const tokens = parseSimpleSelector(part);
  if (!tokens.length) return false;
  for (const tok of tokens) {
    if (tok.startsWith("#")) {
      if (node.id !== tok.slice(1)) return false;
    } else if (tok.startsWith(".")) {
      const cls = tok.slice(1);
      if (!String(node.className || "").split(/\s+/).includes(cls)) return false;
    } else if (tok.startsWith("[")) {
      const inner = tok.slice(1, -1);
      const peq = inner.indexOf("^=");
      const eq = inner.indexOf("=");
      if (peq >= 0) {
        const attr = inner.slice(0, peq);
        const rawVal = inner.slice(peq + 2).replace(/^['"]|['"]$/g, "");
        const actual = node.getAttribute ? node.getAttribute(attr) : null;
        if (!actual || !String(actual).startsWith(rawVal)) return false;
      } else if (eq < 0) {
        if (!node.hasAttribute || !node.hasAttribute(inner)) return false;
      } else {
        const attr = inner.slice(0, eq);
        const rawVal = inner.slice(eq + 1).replace(/^['"]|['"]$/g, "");
        if (!node.getAttribute || node.getAttribute(attr) !== rawVal) return false;
      }
    } else {
      if (String(node.tagName || "").toLowerCase() !== tok.toLowerCase()) return false;
    }
  }
  return true;
}

function queryInRoot(root, selector) {
  const out = [];
  const seen = new Set();
  for (const branch of String(selector || "").split(",")) {
    const sel = branch.trim();
    if (!sel) continue;
    const parts = sel.split(/\s+/).filter(Boolean);
    const collect = (node, idx) => {
      for (const c of node?.children || []) {
        if (matchesSimple(c, parts[idx])) {
          if (idx === parts.length - 1) {
            if (!seen.has(c)) { seen.add(c); out.push(c); }
          } else {
            collect(c, idx + 1);
          }
        }
        collect(c, idx);
      }
    };
    if (parts.length) collect(root, 0);
  }
  return out;
}

function makeEl(id, tag = "div") {
  let text = "";
  let html = "";
  const attrs = Object.create(null);
  const el = {
    id: id || "",
    nodeType: tag === "#fragment" ? 11 : 1,
    tagName: tag.toUpperCase(),
    style: { cssText: "", setProperty() {}, getPropertyValue() { return ""; }, removeProperty() {} },
    dataset: {},
    children: [],
    listeners: {},
    firstChild: null,
    parentElement: null,
    parentNode: null,
    isConnected: true,
    value: "",
    checked: false,
    disabled: false,
    hidden: false,
    offsetWidth: 180,
    offsetHeight: 160,
    scrollHeight: 0,
    clientHeight: 0,
    scrollTop: 0,
    _classSet: new Set(),
    get className() { return [...this._classSet].join(" "); },
    set className(v) { this._classSet = new Set(String(v || "").split(/\s+/).filter(Boolean)); },
    src: "",
    href: "",
    type: "",
    title: "",
    classList: {
      add(...xs) { xs.forEach((x) => x && el._classSet.add(x)); },
      remove(...xs) { xs.forEach((x) => x && el._classSet.delete(x)); },
      toggle(x, f) {
        if (f === undefined) {
          if (el._classSet.has(x)) el._classSet.delete(x);
          else el._classSet.add(x);
        } else if (f) el._classSet.add(x);
        else el._classSet.delete(x);
        return el._classSet.has(x);
      },
      contains(x) { return el._classSet.has(x); },
    },
    getBoundingClientRect() {
      return { left: 12, top: 12, right: 52, bottom: 52, width: 40, height: 40 };
    },
    addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
    removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
    dispatchEvent(ev) {
      const event = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, ev);
      for (const fn of [...(this.listeners[event.type] || [])]) fn.call(el, event);
      return event;
    },
    appendChild(c) {
      if (!c) return c;
      if (c.nodeType === 11) {
        for (const ch of c.children) { ch.parentNode = this; ch.parentElement = this; }
        this.children.push(...c.children);
        c.children = [];
        this.firstChild = this.children[0] || null;
        return c;
      }
      if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
      this.children.push(c);
      this.firstChild = this.children[0] || null;
      return c;
    },
    insertBefore(c, ref) {
      if (!c) return c;
      if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
      if (ref) {
        const idx = this.children.indexOf(ref);
        if (idx >= 0) this.children.splice(idx, 0, c);
        else this.children.push(c);
      } else {
        this.children.unshift(c);
      }
      this.firstChild = this.children[0] || null;
      return c;
    },
    append(...cs) {
      for (const c of cs.flat()) {
        if (c === null || c === undefined || c === false) continue;
        this.appendChild(typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) });
      }
    },
    replaceChildren(...cs) {
      for (const ch of this.children) {
        if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; }
      }
      this.children = [];
      this.firstChild = null;
      this.append(...cs);
    },
    remove() {
      if (this.parentNode && Array.isArray(this.parentNode.children)) {
        this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
        this.parentNode.firstChild = this.parentNode.children[0] || null;
      }
      this.parentNode = null;
      this.parentElement = null;
    },
    focus() {},
    blur() {},
    click() {
      if (this.disabled) return;
      this.dispatchEvent({ type: "click" });
    },
    contains(other) {
      if (!other) return false;
      if (other === this) return true;
      for (const c of this.children || []) {
        if (c === other || (c.contains && c.contains(other))) return true;
      }
      return false;
    },
    closest(sel) {
      const branches = String(sel || "").split(",").map((s) => s.trim()).filter(Boolean);
      let cur = this;
      while (cur) {
        if (branches.some((b) => matchesSimple(cur, b))) return cur;
        cur = cur.parentElement || cur.parentNode || null;
      }
      return null;
    },
    setAttribute(k, v) {
      const sv = String(v);
      if (k === "id") this.id = sv;
      else if (k === "class") this.className = sv;
      else if (k === "src") this.src = sv;
      else if (k === "href") this.href = sv;
      else if (k === "type") this.type = sv;
      else if (k === "value") this.value = sv;
      else if (k === "checked") this.checked = true;
      else if (k === "disabled") this.disabled = true;
      else if (k === "hidden") this.hidden = true;
      else if (k === "title") this.title = sv;
      if (k.startsWith("data-")) {
        const dk = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        this.dataset[dk] = sv;
      }
      attrs[k] = sv;
    },
    getAttribute(k) { return k in attrs ? attrs[k] : null; },
    hasAttribute(k) { return k in attrs; },
    removeAttribute(k) {
      delete attrs[k];
      if (k === "id") this.id = "";
      else if (k === "checked") this.checked = false;
      else if (k === "disabled") this.disabled = false;
      else if (k === "hidden") this.hidden = false;
    },
    querySelector(sel) { return queryInRoot(this, sel)[0] || null; },
    querySelectorAll(sel) { return queryInRoot(this, sel); },
    get innerHTML() { return html; },
    set innerHTML(v) { html = String(v ?? ""); },
    get textContent() {
      if (this.children.length) return this.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
      return text;
    },
    set textContent(v) {
      const s = String(v ?? "");
      text = s;
      this.children = s ? [{ nodeType: 3, nodeValue: s, textContent: s }] : [];
      this.firstChild = this.children[0] || null;
    },
  };
  return el;
}

function collectText(node) {
  if (!node) return "";
  if (typeof node === "string") return node;
  if (node.nodeType === 3) return node.textContent || "";
  return [node.textContent || "", ...(node.children || []).map(collectText)].filter(Boolean).join(" ");
}

function flushAsync() {
  return new Promise((resolve) => setImmediate(resolve));
}

function createHarness(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  const timers = [];
  const intervals = [];
  const fetchCalls = [];
  const confirmCalls = [];
  let confirmResult = opts.confirmResult ?? true;
  let reloadCalls = 0;

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const ensureEl = (id, tag = "div") => {
    const el = makeEl(id, tag);
    elements.set(id, el);
    body.appendChild(el);
    return el;
  };

  for (const id of [
    "app", "mainpane", "pane-chat", "pane-empty", "pane-notifications", "pane-settings",
    "pane-contacts", "pane-calls", "pane-watch", "pane-feed", "pane-cloud", "pane-services", "pane-timeline",
    "msgs", "msg-in", "q", "list", "list-foot", "chips", "info",
    "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog",
    "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload",
    "btn-notif-refresh", "btn-feed-refresh", "btn-timeline-refresh", "btn-timeline-bell", "btn-scroll-bottom",
    "chat-back", "me-btn", "qr", "qr-switch", "qr-choose", "qr-scan", "qr-add-host", "qr-status",
    "qr-slot", "qr-again", "qr-back", "qr-client-badge", "stickers", "emoji", "mentions", "callcard", "vidwin",
    "dot-chats", "dot-watch", "dot-calls", "dot-notifications", "dot-timeline-bell",
    "toast", "chat-notice", "chat-av", "chat-name", "chat-sub",
    "selbar", "file-in", "img-in", "contacts-page", "contacts-title", "set-page",
    "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub",
    "notif-page", "notif-sub", "timeline-page", "timeline-sub", "quick-msgs",
  ]) {
    const el = ensureEl(id);
    if (id === "pane-chat") {
      const head = makeEl("", "div");
      head.className = "head";
      head.append(makeEl("", "div"));
      el.appendChild(head);
    }
    if (id === "pane-settings") {
      const hn = makeEl("", "div");
      hn.className = "head-name";
      el.appendChild(hn);
    }
    if (id === "mainpane") {
      const comp = makeEl("composer", "div");
      const ci = makeEl("", "div");
      ci.className = "cinput";
      comp.appendChild(ci);
      el.appendChild(comp);
    }
  }
  const qWrap1 = makeEl("", "div");
  const qWrap2 = makeEl("", "div");
  qWrap2.appendChild(elements.get("q"));
  qWrap1.appendChild(qWrap2);
  body.appendChild(qWrap1);
  const qrChoose = elements.get("qr-choose");
  for (const client of ["web", "pc", "mobile"]) {
    const kb = makeEl("qr-" + client, "button");
    kb.className = "kind";
    kb.setAttribute("data-client", client);
    qrChoose.appendChild(kb);
  }

  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    title: "Ralo",
    getElementById: (id) => {
      const findIn = (node) => {
        if (!node || typeof node !== "object") return null;
        if (node.id === id) return node;
        for (const c of node.children || []) {
          const hit = findIn(c);
          if (hit) return hit;
        }
        return null;
      };
      return findIn(body) || elements.get(String(id)) || null;
    },
    querySelector: (sel) => queryInRoot(body, sel)[0] || null,
    querySelectorAll: (sel) => queryInRoot(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createElement: (tag) => makeEl("", tag),
    addEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      list.push({ fn, cap: !!cap });
      docListeners.set(t, list);
    },
    removeEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      docListeners.set(t, list.filter((x) => x.fn !== fn || x.cap !== !!cap));
    },
    dispatchEvent(ev) {
      const event = Object.assign({ target: body, preventDefault() {}, stopPropagation() {} }, ev);
      for (const x of [...(docListeners.get(event.type) || [])]) x.fn.call(document, event);
      return event;
    },
  };

  let fetchHandler = opts.fetchHandler || (async () => ({ ok: true, status: 200, json: async () => ({}) }));
  const fetch = async (url, init = {}) => {
    const rawUrl = String(url);
    const [base, query = ""] = rawUrl.split("?");
    const method = (init.method || "GET").toUpperCase();
    let bodyJson = null;
    if (typeof init.body === "string") {
      try { bodyJson = JSON.parse(init.body); } catch (e) { bodyJson = init.body; }
    }
    fetchCalls.push({ url: rawUrl, base, query, method, body: bodyJson });
    const res = await fetchHandler(base, method, bodyJson, rawUrl);
    return {
      ok: res && typeof res.ok === "boolean" ? res.ok : true,
      status: (res && res.status) || 200,
      json: async () => (res && res.body !== undefined ? res.body : res || {}),
    };
  };

  const sandbox = {
    console: { ...console, warn() {}, debug() {}, log() {} },
    Math, Date, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    URLSearchParams, Intl, URL, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    setTimeout: (fn, ms) => { const item = { id: timers.length + 1, fn, ms, cleared: false }; timers.push(item); return item.id; },
    clearTimeout: (id) => { const item = timers.find((x) => x.id === id); if (item) item.cleared = true; },
    setInterval: (fn, ms) => { const item = { id: intervals.length + 1, fn, ms, cleared: false }; intervals.push(item); return item.id; },
    clearInterval: (id) => { const item = intervals.find((x) => x.id === id); if (item) item.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 348,
    innerHeight: 800,
    devicePixelRatio: 1,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
    document,
    navigator: { mediaDevices: { getUserMedia: async () => ({ getTracks: () => [] }) }, clipboard: { writeText: async () => {} } },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    Notification: { permission: "denied" },
    EventSource: class { addEventListener() {} close() {} },
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    confirm: (msg) => { confirmCalls.push(String(msg)); return confirmResult; },
    prompt: (_msg, defVal) => defVal ?? "",
    location: {
      origin: "http://127.0.0.1:8080",
      href: "http://127.0.0.1:8080/",
      search: "",
      pathname: "/",
      protocol: "http:",
      host: "127.0.0.1:8080",
      reload() { reloadCalls++; },
      hash: "",
    },
    history: { replaceState() {}, pushState() {} },
    fetch,
    performance: { now: () => Date.now() },
    window: null,
    self: null,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };

  vm.runInNewContext(ERRORS_JS, sandbox, { filename: "static/zalo/errors.js" });
  vm.runInNewContext(TIMELINE_JS, sandbox, { filename: "static/zalo/timeline.js" });
  vm.runInNewContext(APP_JS, sandbox, { filename: "static/zalo/app.js" });
  assert.ok(hook, "expected __ZALO_TEST_HOOK__");

  return {
    hook,
    sandbox,
    document,
    elements,
    timers,
    intervals,
    fetchCalls,
    confirmCalls,
    getReloadCalls: () => reloadCalls,
    setConfirmResult: (v) => { confirmResult = !!v; },
    setFetchHandler: (fn) => { fetchHandler = fn; },
    flushTimers: (minMs = 0) => {
      for (const t of [...timers]) {
        if (!t.cleared && t.ms >= minMs) {
          t.cleared = true;
          t.fn();
        }
      }
    },
  };
}

test("loadQrSwitch() liệt kê đủ MỌI tài khoản (mobile sống, mobile legacy login:false, PC rớt) và chuyển sang tài khoản sống", async () => {
  const accounts = [
    { uid: "2299", phonenum: "0901", display_name: "Tài khoản PC", mode: "pc", login: false, session_ok: false, default: true },
    { uid: "710000000000001393", phonenum: "0902", display_name: "Bot Thử", mode: "mobile", login: true, session_ok: true, default: false, mobile: { logged_in: true, connected: true } },
    { uid: "555", phonenum: "0903", display_name: "Mobile Cũ", mode: "mobile", login: false, default: false, mobile: { logged_in: true, connected: true } },
    { uid: "666", phonenum: "0904", display_name: "Mobile Hết", mode: "mobile", login: false, session_ok: false, default: false, mobile: { logged_in: true, connected: false, expired_code: 102 } },
  ];
  const env = createHarness({
    fetchHandler: async (base) => {
      if (base === "/api/accounts") return { accounts };
      if (base === "/api/accounts/default") return { ok: true };
      return { ok: true };
    },
  });
  await flushAsync();
  env.fetchCalls.length = 0;

  await env.hook.loadQrSwitch();
  const box = env.document.getElementById("qr-switch");
  assert.equal(box.hidden, false);

  const items = box.querySelectorAll(".qr-acc-item");
  assert.equal(items.length, 4, "phải liệt kê đủ cả 4 tài khoản (sống và rớt)");
  assert.match(collectText(items[0]), /Tài khoản PC/);
  assert.match(collectText(items[0]), /PC/);
  assert.match(collectText(items[0]), /Hết phiên/);
  assert.match(collectText(items[0]), /Đăng nhập lại/);

  assert.match(collectText(items[1]), /Bot Thử/);
  assert.match(collectText(items[1]), /Điện thoại/);
  assert.match(collectText(items[1]), /Đang kết nối/);
  assert.match(collectText(items[1]), /Chuyển sang/);

  assert.match(collectText(items[2]), /Mobile Cũ/);
  assert.match(collectText(items[2]), /Đang kết nối/);

  assert.match(collectText(items[3]), /Mobile Hết/);
  assert.match(collectText(items[3]), /Hết phiên/);

  // Bấm vào Bot Thử ⇒ xác nhận + POST /api/accounts/default + reloadApp
  env.setConfirmResult(true);
  items[1].click();
  await flushAsync();
  const switchCall = env.fetchCalls.find((c) => c.base === "/api/accounts/default" && c.method === "POST");
  assert.ok(switchCall);
  assert.deepEqual(switchCall.body, { uid: "710000000000001393" });
  env.flushTimers(400);
  assert.equal(env.getReloadCalls(), 1);
});

test("loadQrSwitch() bấm tài khoản đã rớt mở đăng nhập lại ĐÚNG tài khoản đó (không gọi /api/accounts/default trước) và hỗ trợ Thêm tài khoản mới", async () => {
  const accounts = [
    { uid: "2299", display_name: "Tài khoản PC Rớt", mode: "pc", login: false, session_ok: false, default: true },
    { uid: "4757", display_name: "Mobile Rớt", mode: "mobile", login: false, session_ok: false, default: false, mobile: { logged_in: false } },
  ];
  let qrStatus = { state: "waiting", client: "pc", qr_image: "data:image/png;base64,AAA", countdown: 90 };
  const env = createHarness({
    fetchHandler: async (base, method) => {
      if (base === "/api/accounts") return { accounts };
      if (base === "/api/qr/new") return { ok: true };
      if (base === "/api/qr/status") return qrStatus;
      if (base === "/api/accounts/mobile/login") return { status: "authenticated", uid: "9001" };
      if (base === "/api/accounts/default") return { ok: true };
      if (base === "/api/status") return { login: true, uid: "2299", session_mode: "pc" };
      return { ok: true };
    },
  });
  await flushAsync();
  env.fetchCalls.length = 0;

  await env.hook.loadQrSwitch();
  const box = env.document.getElementById("qr-switch");
  const items = box.querySelectorAll(".qr-acc-item");

  // 1) Bấm vào tài khoản PC đã rớt ⇒ mở QR add:true, KHÔNG gọi /api/accounts/default khi chưa quét xong
  items[0].click();
  await flushAsync();
  assert.equal(env.document.getElementById("qr-add-host").hidden, false);
  assert.equal(env.document.getElementById("qr-choose").hidden, true);
  assert.match(collectText(env.document.getElementById("acc-qr-banner")), /Đăng nhập lại «Tài khoản PC Rớt» kiểu PC/);
  assert.equal(env.fetchCalls.filter((c) => c.base === "/api/accounts/default").length, 0);
  const qrNewCall = env.fetchCalls.find((c) => c.base === "/api/qr/new");
  assert.deepEqual(qrNewCall.body, { client: "pc", add: true });

  // Quét xong ⇒ mới gọi /api/accounts/default { uid: "2299" }
  qrStatus = { state: "done", client: "pc", uid: "2299" };
  const activePoll = env.intervals.filter((x) => !x.cleared).slice(-1)[0];
  assert.ok(activePoll);
  await activePoll.fn();
  await flushAsync();
  const postDefault = env.fetchCalls.find((c) => c.base === "/api/accounts/default");
  assert.deepEqual(postDefault.body, { uid: "2299" });

  // 2) Mở lại và bấm nút "+ Thêm tài khoản mới" ⇒ hiện 3 kiểu Web / PC / Điện thoại và chạy luồng thêm
  env.fetchCalls.length = 0;
  await env.hook.loadQrSwitch();
  const addBtn = env.document.getElementById("qr-add-btn");
  const picker = env.document.getElementById("qr-add-picker");
  assert.ok(addBtn && picker);
  assert.equal(picker.hidden, true);
  addBtn.click();
  assert.equal(picker.hidden, false);
  const mobAddBtn = picker.querySelector('[data-add-client="mobile"]');
  assert.ok(mobAddBtn);
  mobAddBtn.click();
  await flushAsync();
  assert.equal(env.document.getElementById("qr-add-host").hidden, false);
  assert.ok(env.document.getElementById("qr-add-host").querySelector(".tl-login-form"));

  // 3) qrBack() quay về #qr-choose mà không kẹt auto-scan khi S.status.session_mode đã có
  env.hook.S.status = { login: false, uid: "2299", session_mode: "pc" };
  env.fetchCalls.length = 0;
  env.hook.qrBack();
  await flushAsync();
  assert.equal(env.document.getElementById("qr-add-host").hidden, true);
  assert.equal(env.document.getElementById("qr-choose").hidden, false);
  assert.equal(env.fetchCalls.filter((c) => c.base === "/api/qr/new").length, 0);
});

test("avatarMenu(): 1 tài khoản gợi ý thêm mới, tài khoản hết phiên hiện «Hết phiên» và đăng nhập lại không đổi default trước, nút «Thêm tài khoản» chạy ngay tại chỗ", async () => {
  let accounts = [{ uid: "1001", display_name: "Chính", mode: "pc", login: true, session_ok: true, default: true }];
  const env = createHarness({
    fetchHandler: async (base) => {
      if (base === "/api/accounts") return { accounts };
      if (base === "/api/qr/new") return { ok: true };
      if (base === "/api/qr/status") return { state: "waiting", client: "web", countdown: 90 };
      if (base === "/api/accounts/default") return { ok: true };
      return { ok: true };
    },
  });
  await flushAsync();
  env.hook.S.uid = "1001";
  env.fetchCalls.length = 0;

  // 1) Chỉ có 1 tài khoản ⇒ KHÔNG ghi "Chưa có tài khoản khác để chuyển", gợi ý thêm tài khoản
  await env.hook.avatarMenu(env.document.getElementById("me-btn"));
  let pop = env.document.querySelector(".pop");
  assert.ok(pop);
  let popText = collectText(pop);
  assert.ok(!popText.includes("Chưa có tài khoản khác để chuyển"));
  assert.match(popText, /Thêm tài khoản mới/);
  const btns1 = pop.querySelectorAll("button");
  const addMenuBtn = btns1.find((b) => collectText(b).includes("Thêm tài khoản"));
  assert.ok(addMenuBtn);
  addMenuBtn.click();
  await flushAsync();
  const dlg = env.document.getElementById("acc-add-dlg");
  assert.ok(dlg, "phải mở hộp thoại thêm tài khoản ngay tại chỗ");
  const webBtn = dlg.querySelector('[data-add-client="web"]');
  assert.ok(webBtn);
  webBtn.click();
  await flushAsync();
  assert.deepEqual(env.fetchCalls.find((c) => c.base === "/api/qr/new").body, { client: "web", add: true });
  dlg._close();

  // 2) Nhiều tài khoản: có tài khoản hết phiên và tài khoản mobile sống
  env.fetchCalls.length = 0;
  accounts = [
    { uid: "710000000000001393", display_name: "Bot Thử", mode: "mobile", login: true, session_ok: true, default: false, mobile: { logged_in: true, connected: true } },
    { uid: "2299", display_name: "PC Chết", mode: "pc", login: false, session_ok: false, default: true },
  ];
  env.hook.S.uid = "710000000000001393";
  await env.hook.avatarMenu(env.document.getElementById("me-btn"));
  pop = env.document.querySelector(".pop");
  const popAccs = pop.querySelectorAll(".pop-acc");
  assert.equal(popAccs.length, 2);
  assert.ok(!collectText(popAccs[0]).includes("chưa đăng nhập"));
  assert.ok(!collectText(popAccs[0]).includes("Hết phiên"));
  assert.match(collectText(popAccs[1]), /Hết phiên/);

  // Bấm vào tài khoản hết phiên ⇒ mở modal đăng nhập lại, KHÔNG gọi /api/accounts/default
  popAccs[1].click();
  await flushAsync();
  const reloginDlg = env.document.getElementById("acc-add-dlg");
  assert.ok(reloginDlg);
  assert.match(collectText(reloginDlg), /Đăng nhập lại «PC Chết»/);
  assert.equal(env.fetchCalls.filter((c) => c.base === "/api/accounts/default").length, 0);
  reloginDlg._close();
});

test("CSS và tương thích Safari 15 cho màn 348px / 18.8px: không dùng :has(), ảnh avatar không bị phóng to, không tràn ngang", () => {
  const qrCssStart = APP_CSS.indexOf("#qr-switch");
  const qrCssEnd = APP_CSS.indexOf("@media (prefers-reduced-motion:", qrCssStart);
  const qrCssSlice = APP_CSS.slice(qrCssStart, qrCssEnd);
  assert.equal(/:has\s*\(/.test(qrCssSlice), false, "CSS mới của #qr-switch/.qrbox không được dùng :has()");
  assert.match(APP_CSS, /\.qrbox \.av img\s*\{/);
  assert.match(APP_CSS, /#qr-slot img/);
  assert.match(APP_CSS, /\.qr-acc-name\s*\{[^}]*overflow-wrap:\s*anywhere/);
  assert.match(APP_CSS, /@media\s*\(max-width:\s*480px\)\s*\{[\s\S]*?\.qrbox\s*\{[^}]*overflow-x:\s*hidden/);
  assert.equal((INDEX_HTML.match(/class="kind"/g) || []).length, 3);
  assert.ok(INDEX_HTML.includes('id="qr-add-host"'));

  const env = createHarness();
  const helperNames = [
    "accountModeOf", "accountModeLabel", "accountSessionState", "switchAccountDefault",
    "createAccountLoginController", "openAddAccountModal", "openQrAddFlow", "closeQrAddFlow",
    "loadQrSwitch", "avatarMenu", "accountSubtitle", "setAccounts", "startQr", "qrBack",
  ];
  const forbidden = [
    { name: ".at(", re: /\.at\s*\(/ },
    { name: "Object.hasOwn(", re: /\bObject\.hasOwn\s*\(/ },
    { name: "structuredClone(", re: /\bstructuredClone\s*\(/ },
    { name: "findLast(", re: /\.findLast\s*\(/ },
    { name: "toSorted(", re: /\.toSorted\s*\(/ },
    { name: "crypto.randomUUID(", re: /\bcrypto\.randomUUID\s*\(/ },
  ];
  for (const name of helperNames) {
    const fn = env.hook[name];
    assert.equal(typeof fn, "function", "thiếu hook " + name);
    const src = fn.toString();
    for (const rule of forbidden) {
      assert.equal(rule.re.test(src), false, name + " không được dùng " + rule.name);
    }
  }
});

test("sửa lỗi OCR: Huỷ trong modal đăng nhập lại tự đóng, relogin tài khoản đang dùng gọi boot(), chặn XSS qr_image, khử trùng #tl-* và chống race loadQrSwitch", async () => {
  let qrStatus = { state: "done", client: "pc", uid: "1001" };
  let rejectAccounts = false;
  let resolveSlowAccounts = null;
  const env = createHarness({
    fetchHandler: async (base) => {
      if (base === "/api/accounts") {
        if (rejectAccounts) return { ok: false, status: 500, body: { error: "loi_may_chu" } };
        if (resolveSlowAccounts) return await new Promise((res) => { resolveSlowAccounts = res; });
        return { accounts: [{ uid: "1001", display_name: "Đang Dùng", mode: "pc", login: false, session_ok: false, default: true }] };
      }
      if (base === "/api/qr/new") return { ok: true };
      if (base === "/api/qr/status") return qrStatus;
      if (base === "/api/status") return { login: true, uid: "1001", session_mode: "pc" };
      if (base === "/api/app/status") return { logged_in: true, desktop: "" };
      return { ok: true };
    },
  });
  await flushAsync();
  env.hook.S.uid = "1001";

  // 1) Mở modal đăng nhập lại rồi bấm "Huỷ" ⇒ tự đóng #acc-add-dlg, isBlockingModalOpen() chuyển false
  const dlgCancel = env.hook.openAddAccountModal({ reloginAcc: { uid: "1001", display_name: "Đang Dùng", mode: "pc" } });
  assert.equal(env.hook.isBlockingModalOpen(), true);
  const cancelBtn = dlgCancel.querySelectorAll("button").find((b) => b.textContent === "Huỷ");
  assert.ok(cancelBtn);
  cancelBtn.click();
  assert.equal(env.document.getElementById("acc-add-dlg"), null);
  assert.equal(env.hook.isBlockingModalOpen(), false);

  // 2) Relogin chính tài khoản hiện tại (S.uid === "1001") ⇒ gọi /api/status (qua boot()) để làm mới trạng thái
  env.fetchCalls.length = 0;
  env.hook.openAddAccountModal({ reloginAcc: { uid: "1001", display_name: "Đang Dùng", mode: "pc" } });
  await flushAsync();
  const poll = env.intervals.filter((x) => !x.cleared).slice(-1)[0];
  await poll.fn();
  await flushAsync();
  assert.ok(env.fetchCalls.some((c) => c.base === "/api/status"), "relogin tài khoản đang dùng phải gọi boot() -> /api/status");

  // 3) safeQrImageSrc chặn svg/javascript
  assert.equal(env.hook.safeQrImageSrc("data:image/svg+xml;base64,PHN2Zz4="), "");
  assert.equal(env.hook.safeQrImageSrc("javascript:alert(1)"), "");
  assert.match(env.hook.safeQrImageSrc("data:image/png;base64,AAAA"), /^data:image\/png;base64,/);

  // 4) Tránh trùng #tl-phone với #timeline-page khi mở Mobile login trong modal
  const fakeTlPhone = env.document.createElement("input");
  fakeTlPhone.setAttribute("id", "tl-phone");
  env.document.getElementById("timeline-page").appendChild(fakeTlPhone);
  const mobDlg = env.hook.openAddAccountModal();
  mobDlg.querySelector('[data-add-client="mobile"]').click();
  await flushAsync();
  assert.equal(fakeTlPhone.getAttribute("data-orig-tl-id"), "tl-phone");
  assert.equal(fakeTlPhone.id, "");
  assert.ok(mobDlg.querySelector("#tl-phone"));
  mobDlg._close();
  assert.equal(fakeTlPhone.id, "tl-phone");

  // 5) loadQrSwitch() báo lỗi khi /api/accounts thất bại và bỏ qua kết quả trễ nếu openQrAddFlow đã mở
  rejectAccounts = true;
  await env.hook.loadQrSwitch();
  assert.match(collectText(env.document.getElementById("qr-switch")), /Không tải được danh sách tài khoản/);
  rejectAccounts = false;

  resolveSlowAccounts = () => {};
  const slowP = env.hook.loadQrSwitch();
  env.hook.openQrAddFlow("web");
  resolveSlowAccounts({ accounts: [{ uid: "999", display_name: "Trễ", mode: "pc", login: true }] });
  await slowP;
  assert.equal(env.document.getElementById("qr-switch").hidden, true, "kết quả loadQrSwitch trễ không được hiện đè lên qr-add-host");
  env.hook.closeQrAddFlow();
});

test("bối cảnh 8095: tài khoản mặc định PC (2299) đã có session_mode='pc' bị hết phiên vẫn hiện #qr-switch gồm Bot Thử và nút + Thêm tài khoản mới", async () => {
  const accounts = [
    { uid: "2299", phonenum: "0901", display_name: "PC 2299", mode: "pc", login: false, session_ok: false, default: true },
    { uid: "710000000000001393", phonenum: "0902", display_name: "Bot Thử", mode: "mobile", login: true, session_ok: true, default: false, mobile: { logged_in: true, connected: true } },
  ];
  const env = createHarness({
    fetchHandler: async (base) => {
      if (base === "/api/accounts") return { accounts };
      if (base === "/api/qr/new") return { ok: true };
      if (base === "/api/qr/status") return { state: "waiting", client: "pc", countdown: 90 };
      return { ok: true };
    },
  });
  await flushAsync();
  env.fetchCalls.length = 0;

  env.hook.S.status = {
    login: false,
    uid: "2299",
    session_mode: "pc",
    session_notice: "Phiên PC đã hết hạn (session_rejected).",
  };
  env.hook.startQr();
  await flushAsync();

  assert.equal(env.hook.S.qrClient, "pc");
  const swBox = env.document.getElementById("qr-switch");
  assert.equal(swBox.hidden, false, "#qr-switch phải hiện ngay cả khi S.qrClient='pc'");
  const items = swBox.querySelectorAll(".qr-acc-item");
  assert.equal(items.length, 2);
  assert.match(collectText(items[0]), /PC 2299/);
  assert.match(collectText(items[0]), /Hết phiên/);
  assert.match(collectText(items[1]), /Bot Thử/);
  assert.match(collectText(items[1]), /Điện thoại/);
  assert.match(collectText(items[1]), /Đang kết nối/);
  assert.match(collectText(items[1]), /Chuyển sang/);
  const addBtn = env.document.getElementById("qr-add-btn");
  assert.ok(addBtn);
  assert.match(collectText(addBtn), /\+ Thêm tài khoản mới/);
});

