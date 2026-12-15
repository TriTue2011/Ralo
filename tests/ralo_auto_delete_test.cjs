"use strict";

const { describe, it } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const indexHtml = fs.readFileSync(path.join(ROOT, "static/zalo/index.html"), "utf8");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const errorsJs = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const aiSettingsJs = fs.readFileSync(path.join(ROOT, "static/zalo/ai-settings.js"), "utf8");
const classicJs = fs.readFileSync(path.join(ROOT, "static/app.js"), "utf8");

function createMockDom(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  let activeElement = null;

  function matchesSel(node, sel) {
    if (!node || typeof node !== "object") return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return node.classList ? node.classList.contains(sel.slice(1)) : false;
    const attrM = /^\[([^\]]+)\]$/.exec(sel);
    if (attrM) {
      const k = attrM[1];
      if (k === "data-ttl") return node.dataset && "ttl" in node.dataset;
      return k in node || (node.getAttribute && node.getAttribute(k) != null);
    }
    return node.tagName === sel.toUpperCase();
  }

  function makeEl(id, tag = "div", depth = 0) {
    let text = "";
    const classes = new Set();
    const attrs = {};
    const listeners = {};
    const children = [];
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "" },
      dataset: {},
      children,
      listeners,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      isConnected: true,
      files: [],
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = [...classes].join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = [...classes].join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = [...classes].join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
        forEach(fn) { classes.forEach(fn); },
      },
      get className() { return [...classes].join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = [...classes].join(" ");
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const e = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, ev);
        if (e.type === "click" && typeof el.onclick === "function") el.onclick(e);
        for (const fn of [...(listeners[e.type] || [])]) fn.call(el, e);
        return e;
      },
      click() { return el.dispatchEvent({ type: "click" }); },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const ch of c.children) { ch.parentNode = el; ch.parentElement = el; if (ch.id) elements.set(ch.id, ch); children.push(ch); }
          c.children = [];
          return c;
        }
        if (typeof c === "object") { c.parentNode = el; c.parentElement = el; if (c.id) elements.set(c.id, c); }
        children.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          const list = [...c.children];
          c.children = [];
          for (const ch of list) el.insertBefore(ch, ref);
          return c;
        }
        if (typeof c === "object") { c.parentNode = el; c.parentElement = el; if (c.id) elements.set(c.id, c); }
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, c);
        else children.unshift(c);
        return c;
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
          el.appendChild(typeof c === "object" ? c : document.createTextNode(c));
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          el.insertBefore(typeof c === "object" ? c : document.createTextNode(c), children[0] || null);
        }
      },
      replaceChildren(...cs) {
        for (const ch of children) if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; }
        children.length = 0;
        el.append(...cs);
      },
      remove() {
        el.isConnected = false;
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
        if (el.id && elements.get(el.id) === el) elements.delete(el.id);
      },
      replaceWith() {},
      focus() { activeElement = el; },
      blur() { if (activeElement === el) activeElement = null; },
      scrollIntoView() {},
      getBoundingClientRect() { return { left: 0, right: 40, top: 0, bottom: 40, width: 40, height: 40 }; },
      offsetWidth: 160,
      offsetHeight: 200,
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; elements.set(s, el); }
        else if (k === "class") el.className = s;
        else if (k === "value") el.value = s;
        else if (k === "hidden") el.hidden = (v !== false && v !== null);
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        } else {
          el[k] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : (el[k] ?? null); },
      removeAttribute(k) { delete attrs[k]; if (k === "hidden") el.hidden = false; else delete el[k]; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.contains && c.contains(target));
      },
      closest(sel) {
        let cur = el;
        while (cur) {
          if (matchesSel(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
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
      get firstChild() { return children[0] || null; },
      get textContent() { return text || children.map((c) => (c && c.textContent) || "").join(""); },
      set textContent(v) { text = String(v ?? ""); children.length = 0; },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
    };
    return el;
  }

  const body = makeEl("body", "body");
  const missingIds = new Set(opts.missingIds || []);
  const getEl = (id) => {
    const k = String(id);
    if (missingIds.has(k)) return null;
    if (!elements.has(k)) elements.set(k, makeEl(k));
    return elements.get(k);
  };

  if (!opts.minimal) {
    const pop = getEl("ttl-pop");
    pop.hidden = true;
    for (const v of ["", "10s", "1m", "5m", "1h", "1d", "7d"]) {
      const b = makeEl("", "button");
      b.dataset.ttl = v;
      b.textContent = v || "Tắt";
      pop.append(b);
    }
    const foot = getEl("list-foot");
    const sb = getEl("session-badges");
    sb.append(getEl("session-badge-pc"), getEl("session-badge-phone"));
    foot.append(sb);
  }
  const cinput = makeEl("", "div");
  cinput.className = "cinput";
  const paneChat = getEl("pane-chat");
  const head = makeEl("", "header");
  head.className = "head";
  paneChat.append(head);
  body.append(cinput, paneChat);

  const document = {
    getElementById: getEl,
    querySelector: (sel) => {
      if (sel === "#pane-chat .head") return head;
      if (sel && sel.startsWith("#") && !sel.includes(" ")) return getEl(sel.slice(1));
      if (sel && sel.startsWith("#") && sel.includes(" ")) {
        const parts = sel.trim().split(/\s+/);
        if (parts.length === 2) return getEl(parts[0].slice(1)).querySelector(parts[1]);
      }
      return body.querySelector(sel || "");
    },
    querySelectorAll: (sel) => body.querySelectorAll(sel || ""),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(t, fn) { (docListeners.get(t) || docListeners.set(t, []).get(t)).push(fn); },
    removeEventListener(t, fn) { if (docListeners.has(t)) docListeners.set(t, docListeners.get(t).filter((f) => f !== fn)); },
    dispatchDocEvent(t, ev = {}) {
      const e = Object.assign({ type: t, target: body, preventDefault() {}, stopPropagation() {} }, ev);
      for (const fn of [...(docListeners.get(t) || [])]) fn(e);
      return e;
    },
    body,
    documentElement: makeEl("html", "html"),
    get activeElement() { return activeElement; },
    set activeElement(v) { activeElement = v; },
    title: "Ralo",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document };
}

function loadApp(opts = {}) {
  const { elements, getEl, document } = createMockDom(opts);
  const intervals = new Map();
  let nextIntervalId = 1;
  const fetchCalls = [];
  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    const body = init.body && typeof init.body === "string" ? JSON.parse(init.body) : init.body;
    fetchCalls.push({ url: u, method: init.method || "GET", body, init });
    if (opts.fetch) {
      const res = await opts.fetch(u, init, body);
      if (res !== undefined) return res;
    }
    if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
    if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ login: false, uid: "" }) };
    return { ok: true, status: 200, json: async () => ({}) };
  };
  class FakeFormData {
    constructor() { this.map = new Map(); }
    append(k, v) { this.map.set(k, v); }
    has(k) { return this.map.has(k); }
    get(k) { return this.map.get(k); }
  }
  const sandbox = {
    console, Math, Date: opts.Date || Date, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    URL, URLSearchParams, Intl, AbortController, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    setTimeout: opts.setTimeout || (() => 1),
    clearTimeout: opts.clearTimeout || (() => {}),
    setInterval: (fn, ms) => { const id = nextIntervalId++; intervals.set(id, { id, fn, ms, cleared: false }); return id; },
    clearInterval: (id) => { const e = intervals.get(id); if (e) e.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    document,
    navigator: { mediaDevices: { getUserMedia: async () => ({ getTracks: () => [] }) }, clipboard: { writeText: async () => {} } },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    EventSource: class { constructor() {} addEventListener() {} close() {} },
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    FormData: FakeFormData,
    Blob: class { constructor(p, o) { this.p = p; this.type = o?.type || ""; } },
    URL: Object.assign(function (u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, { createObjectURL: () => "blob:x", revokeObjectURL() {} }),
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => Date.now() },
    confirm: () => true,
    alert() {},
    prompt: () => "",
    ZaloSse: opts.ZaloSse,
    fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  if (opts.withErrors !== false) vm.runInContext(errorsJs, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appJs, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__");
  return { sandbox, elements, getEl, document, intervals, fetchCalls, hook };
}

function collectText(node) {
  if (!node) return "";
  if (typeof node === "string") return node;
  if (node.nodeType === 3) return node.textContent || "";
  return [node.textContent || "", ...(node.children || []).map(collectText)].filter(Boolean).join(" ");
}

function findNode(root, pred) {
  if (!root || typeof root !== "object") return null;
  if (pred(root)) return root;
  for (const ch of root.children || []) {
    const hit = findNode(ch, pred);
    if (hit) return hit;
  }
  return null;
}

function findAll(root, pred, out = []) {
  if (!root || typeof root !== "object") return out;
  if (pred(root)) out.push(root);
  for (const ch of root.children || []) findAll(ch, pred, out);
  return out;
}

const flush = (n = 15) => {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
};

describe("2.1 Regressions & errors.js", () => {
  it("loads app.js without RaloErrors and without optional new DOM elements", async () => {
    const env = loadApp({
      withErrors: false,
      minimal: true,
      missingIds: ["btn-ttl", "ttl-chip", "ttl-pop", "ttl-close", "ttl-apply", "btn-auto-delete", "session-badge-pc", "session-badge-phone"],
      fetch: async (url) => (url.includes("/history") ? { ok: true, status: 200, json: async () => ({ error: "rate_limited" }) } : undefined),
    });
    await flush();
    assert.equal(env.hook.errText("chua_dang_nhap"), "chua_dang_nhap");
    const row = { id: "u1", type: "user", name: "Lan" };
    env.hook.S.cur = row;
    await env.hook.loadHistory(row);
    assert.match(env.getEl("chat-notice").textContent, /rate_limited/);
  });

  it("RaloErrors.text updates session_rejected/remote_revoked and never corrupts Vietnamese or error_code= strings", () => {
    const ctx = { window: {} };
    vm.createContext(ctx);
    vm.runInContext(errorsJs, ctx);
    const tr = ctx.window.RaloErrors.text;

    assert.equal(tr("session_rejected"), "Phiên PC/Web bị Zalo từ chối. Hãy đăng nhập lại.");
    assert.equal(tr("remote_revoked"), "Phiên PC/Web đã bị thu hồi hoặc đăng nhập ở nơi khác. Hãy đăng nhập lại.");
    assert.equal(tr("ma_loi_chua_biet"), "Chưa thực hiện được thao tác. Vui lòng thử lại.");
    assert.equal(tr("Lỗi: session_rejected"), "Lỗi: Phiên PC/Web bị Zalo từ chối. Hãy đăng nhập lại.");

    const detailed1 = "Zalo từ chối thời lượng tự xoá: error_code=114";
    assert.equal(tr(detailed1), detailed1);
    const detailed2 = "Phiên PC bị Zalo đăng xuất (remote_revoked) — không tự nối lại";
    assert.equal(tr(detailed2), detailed2);
    const detailed3 = "Lỗi thu hồi: Không xoá được (error_code=114)";
    assert.equal(tr(detailed3), detailed3);
  });
});

describe("2.2 Req 1: Composer TTL popover & strict api() whitelist", () => {
  it("index.html and app.css contain composer TTL popover, auto-delete modal, and session badge styles", () => {
    for (const id of ["btn-ttl", "ttl-chip", "btn-auto-delete", "ttl-pop", "ttl-close", "tu-xoa-sau", "ttl-apply", "session-badges", "session-badge-pc", "session-badge-phone"]) {
      assert.ok(indexHtml.includes(`id="${id}"`), `index.html missing #${id}`);
    }
    for (const preset of ["", "10s", "1m", "5m", "1h", "1d", "7d"]) {
      assert.ok(indexHtml.includes(`data-ttl="${preset}"`), `index.html missing preset ${preset}`);
    }
    for (const cls of [".ttl-btn.on", ".ttl-chip", ".ttl-pop", ".ttl-presets", ".ad-dlg", ".ad-badge-both", ".ad-badge-maybe", ".ad-badge-me", ".ad-badge-warn", ".sbadges", ".sbadge.ok", ".sbadge.bad"]) {
      assert.ok(appCss.includes(cls), `app.css missing ${cls}`);
    }
  });

  it("autoDeleteValue + popover controls sync #ttl-chip and .ttl-btn.on", () => {
    const env = loadApp();
    const { getEl, hook } = env;
    const inp = getEl("tu-xoa-sau");
    const chip = getEl("ttl-chip");
    const btn = getEl("btn-ttl");
    const pop = getEl("ttl-pop");

    assert.equal(hook.autoDeleteValue(), "");
    assert.equal(chip.hidden, true);
    assert.equal(btn.classList.contains("on"), false);

    btn.click();
    assert.equal(pop.hidden, false);

    // Click 5m preset
    const btn5m = pop.querySelectorAll("[data-ttl]").find((b) => b.dataset.ttl === "5m");
    btn5m.click();
    assert.equal(inp.value, "5m");
    assert.equal(hook.autoDeleteValue(), "5m");
    assert.equal(chip.textContent, "5m");
    assert.equal(chip.hidden, false);
    assert.equal(btn.classList.contains("on"), true);
    assert.equal(pop.hidden, true);

    // Click Tắt preset
    btn.click();
    const btnOff = pop.querySelectorAll("[data-ttl]").find((b) => b.dataset.ttl === "");
    btnOff.click();
    assert.equal(hook.autoDeleteValue(), "");
    assert.equal(chip.hidden, true);
    assert.equal(btn.classList.contains("on"), false);

    // "0" and "0s" are treated as disabled (off)
    inp.value = "0";
    inp.dispatchEvent({ type: "input" });
    assert.equal(hook.autoDeleteValue(), "");
    assert.equal(chip.hidden, true);
    assert.equal(btn.classList.contains("on"), false);

    inp.value = "0s";
    inp.dispatchEvent({ type: "input" });
    assert.equal(hook.autoDeleteValue(), "");
    assert.equal(chip.hidden, true);
    assert.equal(btn.classList.contains("on"), false);

    // Escape anywhere inside #ttl-pop closes it
    btn.click();
    assert.equal(pop.hidden, false);
    pop.dispatchEvent({ type: "keydown", key: "Escape" });
    assert.equal(pop.hidden, true);
  });

  it("opening #ttl-pop via #btn-more menu item ignores same-click bubbling document click", () => {
    const timers = [];
    const env = loadApp({
      setTimeout: (fn) => { timers.push(fn); return timers.length; },
    });
    const { getEl, document } = env;
    const pop = getEl("ttl-pop");
    const btnMore = getEl("btn-more");
    assert.equal(pop.hidden, true);

    btnMore.click();
    const menuPop = document.body.querySelectorAll(".pop")[0];
    assert.ok(menuPop, "expected popup menu from #btn-more");
    const ttlItem = findAll(menuPop, (n) => n.tagName === "BUTTON" && collectText(n).includes("Tự xoá sau")).shift();
    assert.ok(ttlItem, "expected 'Tự xoá sau…' menu item");

    ttlItem.click();
    assert.equal(pop.hidden, false, "#ttl-pop should open immediately");

    // Simulate bubbling click reaching document from detached menu item and from body in same click turn
    document.dispatchDocEvent("click", { target: ttlItem });
    assert.equal(pop.hidden, false, "same-click bubbling from menu item must not close #ttl-pop");
    document.dispatchDocEvent("click", { target: document.body });
    assert.equal(pop.hidden, false, "same-turn document click must not close #ttl-pop");

    // Once next tick runs, clicking outside #ttl-pop closes it
    for (const fn of timers.splice(0)) fn();
    document.dispatchDocEvent("click", { target: document.body });
    assert.equal(pop.hidden, true, "subsequent outside click should close #ttl-pop");
  });

  it("api() and apiForm() attach tu_xoa_sau ONLY to whitelisted send endpoints and never to forward/typing/report/friend_request", async () => {
    const env = loadApp();
    await flush();
    const { getEl, hook, fetchCalls, sandbox } = env;
    getEl("tu-xoa-sau").value = " 15m ";
    hook.S.uid = "acc1";

    await hook.api("/api/thread/u1/send", "POST", { type: "user", message: "hi" });
    await hook.api("/api/thread/u1/sendlink", "POST", { type: "user", link: "https://a.vn" });
    await hook.api("/api/thread/u1/sendcontact", "POST", { type: "user", contact_id: "u2" });
    await hook.api("/api/svc/send_sticker", "POST", { thread_id: "u1", type: "user", sticker_id: 1 });
    await hook.api("/api/svc/quote_message", "POST", { thread_id: "u1", type: "user", msg_id: "m1" });

    // Non-composer endpoints must NEVER receive tu_xoa_sau
    await hook.api("/api/thread/u1/send", "POST", { type: "user", message: "fwd" }, { skipAutoDelete: true });
    await hook.api("/api/svc/send_typing_event", "POST", { thread_id: "u1", type: "user" });
    await hook.api("/api/svc/send_report", "POST", { thread_id: "u1", type: "user", reason: 1 });
    await hook.api("/api/svc/send_friend_request", "POST", { user_id: "u2", msg: "hi" });

    const byPath = (p) => fetchCalls.filter((c) => c.url.startsWith(p));
    assert.equal(byPath("/api/thread/u1/send?")[0].body.tu_xoa_sau, "15m");
    assert.equal(byPath("/api/thread/u1/sendlink")[0].body.tu_xoa_sau, "15m");
    assert.equal(byPath("/api/thread/u1/sendcontact")[0].body.tu_xoa_sau, "15m");
    assert.equal(byPath("/api/svc/send_sticker")[0].body.tu_xoa_sau, "15m");
    assert.equal(byPath("/api/svc/quote_message")[0].body.tu_xoa_sau, "15m");

    assert.equal(byPath("/api/thread/u1/send?")[1].body.tu_xoa_sau, undefined);
    assert.equal(byPath("/api/svc/send_typing_event")[0].body.tu_xoa_sau, undefined);
    assert.equal(byPath("/api/svc/send_report")[0].body.tu_xoa_sau, undefined);
    assert.equal(byPath("/api/svc/send_friend_request")[0].body.tu_xoa_sau, undefined);

    const fdFile = new sandbox.FormData();
    await hook.apiForm("/api/thread/u1/sendfile", fdFile);
    assert.equal(fdFile.get("tu_xoa_sau"), "15m");

    const fdVoice = new sandbox.FormData();
    await hook.apiForm("/api/thread/u1/sendvoice", fdVoice);
    assert.equal(fdVoice.get("tu_xoa_sau"), "15m");

    const fdAvatar = new sandbox.FormData();
    await hook.apiForm("/api/svc/change_account_avatar", fdAvatar);
    assert.equal(fdAvatar.has("tu_xoa_sau"), false);
  });
});

describe("2.3 Req 2: Zalo Conversation Auto-Delete (0/1/7/14 days) in #info", () => {
  it("loads current TTL into #info-zalo-ttl, updates via update_auto_delete_chat, and reverts on error", async () => {
    let updateShouldFail = false;
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/get_auto_delete_chat")) {
          return { ok: true, status: 200, json: async () => ({ data: { convers: [{ destId: "u42", ttl: 604800000 }] } }) };
        }
        if (url.startsWith("/api/svc/update_auto_delete_chat")) {
          if (updateShouldFail) return { ok: false, status: 400, json: async () => ({ error: "Zalo từ chối" }) };
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        return undefined;
      },
    });
    const { hook, getEl, fetchCalls } = env;
    hook.S.uid = "me1";
    const x = hook.infoExtras({ id: "u42", type: "user", name: "Lan" });
    await flush(30);

    const sel = findNode(x.rest, (n) => n.id === "info-zalo-ttl");
    assert.ok(sel, "expected #info-zalo-ttl select in info panel");
    assert.equal(sel.value, "7");
    assert.equal(findNode(x.rest, (n) => n.tagName === "PRE"), null, "must not render raw <pre> JSON");
    assert.ok(collectText(x.rest).includes("Tự xoá của Ralo (lịch hẹn & quy tắc)"));

    // Change to 14 days (success)
    sel.value = "14";
    await sel.dispatchEvent({ type: "change" });
    await flush(15);
    const upd = fetchCalls.find((c) => c.url.startsWith("/api/svc/update_auto_delete_chat"));
    assert.deepEqual(upd.body, { thread_id: "u42", type: "user", ttl: 14 * 86400000 });
    assert.equal(sel.value, "14");
    assert.match(getEl("toast").textContent, /14 ngày/);

    // Change to 1 day (error -> reverts to 14)
    updateShouldFail = true;
    sel.value = "1";
    await sel.dispatchEvent({ type: "change" });
    await flush(15);
    assert.equal(sel.value, "14");
    assert.match(getEl("toast").textContent, /Zalo từ chối/);
  });

  it("zaloAutoDeleteRow ignores late initial get_auto_delete_chat response after user change", async () => {
    let resolveInitial;
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/get_auto_delete_chat")) {
          return new Promise((resolve) => { resolveInitial = resolve; });
        }
        if (url.startsWith("/api/svc/update_auto_delete_chat")) {
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        return undefined;
      },
    });
    const { hook } = env;
    hook.S.uid = "me1";
    const x = hook.infoExtras({ id: "u42", type: "user", name: "Lan" });
    await flush(30);
    const sel = findNode(x.rest, (n) => n.id === "info-zalo-ttl");
    assert.ok(sel);

    sel.value = "14";
    await sel.dispatchEvent({ type: "change" });
    await flush(15);
    assert.equal(sel.value, "14");

    resolveInitial({ ok: true, status: 200, json: async () => ({ data: { convers: [{ destId: "u42", ttl: 86400000 }] } }) });
    await flush(15);
    assert.equal(sel.value, "14", "late initial fetch must not clobber user selection");
  });

  it("zaloAutoDeleteRow shows inline error hint when get_auto_delete_chat fails", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/get_auto_delete_chat")) {
          return { ok: false, status: 500, json: async () => ({ error: "upstream_timeout" }) };
        }
        return undefined;
      },
    });
    const { hook } = env;
    hook.S.uid = "me1";
    const x = hook.infoExtras({ id: "u42", type: "user", name: "Lan" });
    await flush(30);

    const errEl = findNode(x.rest, (n) => n.id === "info-zalo-ttl-err");
    assert.ok(errEl, "expected inline error hint #info-zalo-ttl-err");
    assert.equal(errEl.hidden, false);
    assert.match(errEl.textContent, /Không tải được trạng thái hiện tại/);
  });
});

describe("2.4 Req 3: Ralo Auto-Delete UI (context menu, preview, schedule, rules, list/cancel)", () => {
  it("msgMenuItems removes 'Hẹn tự xoá…', exposes unified 'Xóa'/'Thu hồi' for normal messages, and omits for system messages", () => {
    const { hook } = loadApp();
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    const normalItems = hook.msgMenuItems({ _id: "m1", _out: true, kind: "text", text: "hi", raw: { msgId: "101", cliMsgId: "201" } });
    assert.equal(normalItems.some((it) => it && it.label === "Hẹn tự xoá…"), false);
    assert.ok(normalItems.some((it) => it && it.label === "Xóa"));
    assert.ok(normalItems.some((it) => it && it.label === "Thu hồi"));

    const inItems = hook.msgMenuItems({ _id: "m2", _out: false, kind: "text", text: "hi", raw: { msgId: "102", cliMsgId: "202" } });
    assert.equal(inItems.some((it) => it && it.label === "Hẹn tự xoá…"), false);
    assert.ok(inItems.some((it) => it && it.label === "Xóa"));
    assert.equal(inItems.some((it) => it && it.label === "Thu hồi"), false);

    const sysItems = hook.msgMenuItems({ _id: "s1", kind: "system", text: "joined", raw: {} });
    assert.equal(sysItems.some((it) => it && it.label === "Hẹn tự xoá…"), false);
    assert.equal(sysItems.some((it) => it && it.label === "Xóa"), false);
    assert.equal(sysItems.some((it) => it && it.label === "Thu hồi"), false);
  });

  it("computeLocalDeletionPreview predicts accurate strategy matrix across all 4 modes", () => {
    const { hook } = loadApp();
    hook.S.uid = "me1";
    const nowSec = Math.floor(Date.now() / 1000);
    const ownMsg = { _id: "m1", _out: true, sender_id: "me1", _t: nowSec - 60 };
    const peerMsg = { _id: "m2", _out: false, sender_id: "u2", _t: nowSec - 60 };

    // phia_toi -> Chỉ phía tôi
    for (const [m, kind] of [[ownMsg, "user"], [peerMsg, "user"], [ownMsg, "group"], [peerMsg, "group"]]) {
      const p = hook.computeLocalDeletionPreview(m, kind, "phia_toi", nowSec + 300);
      assert.equal(p.badge, "Chỉ phía tôi");
      assert.equal(p.badgeClass, "ad-badge-me");
    }

    // thu_hoi + isMine -> Thu hồi (ad-badge-both)
    const thuHoiOwn = hook.computeLocalDeletionPreview(ownMsg, "user", "thu_hoi", nowSec + 300);
    assert.equal(thuHoiOwn.badge, "Thu hồi");
    assert.equal(thuHoiOwn.badgeClass, "ad-badge-both");
    assert.ok(thuHoiOwn.text.includes('(trong hạn máy chủ cho phép; người khác sẽ thấy "Tin nhắn đã được thu hồi")'));

    // thu_hoi + !isMine -> Không thể thu hồi (ad-badge-warn)
    const thuHoiPeer = hook.computeLocalDeletionPreview(peerMsg, "group", "thu_hoi", nowSec + 300);
    assert.equal(thuHoiPeer.badge, "Không thể thu hồi");
    assert.equal(thuHoiPeer.badgeClass, "ad-badge-warn");
    assert.equal(thuHoiPeer.text, "Chỉ thu hồi được tin của bạn; tin của người khác sẽ được giữ nguyên.");

    // hai_phia + group (ownMsg & peerMsg) -> Có thể hai phía (ad-badge-maybe)
    for (const m of [ownMsg, peerMsg]) {
      const p = hook.computeLocalDeletionPreview(m, "group", "hai_phia", nowSec + 300);
      assert.equal(p.badge, "Có thể hai phía");
      assert.equal(p.badgeClass, "ad-badge-maybe");
      assert.equal(p.text, "Thử xoá hai phía cho mọi người trong nhóm (nếu máy chủ từ chối, tin sẽ được giữ nguyên).");
    }

    // hai_phia + user (ownMsg & peerMsg) -> Không thể hai phía (ad-badge-warn)
    for (const m of [ownMsg, peerMsg]) {
      const p = hook.computeLocalDeletionPreview(m, "user", "hai_phia", nowSec + 300);
      assert.equal(p.badge, "Không thể hai phía");
      assert.equal(p.badgeClass, "ad-badge-warn");
      assert.equal(p.text, "Chat riêng không xoá cho người kia được; dùng thu_hoi nếu muốn thu hồi.");
    }

    // auto + group (ownMsg & peerMsg) -> Có thể hai phía (ad-badge-maybe)
    for (const m of [ownMsg, peerMsg]) {
      const p = hook.computeLocalDeletionPreview(m, "group", "auto", nowSec + 300);
      assert.equal(p.badge, "Có thể hai phía");
      assert.equal(p.badgeClass, "ad-badge-maybe");
      assert.equal(p.text, "Thử xoá hai phía cho mọi người trong nhóm; nếu máy chủ từ chối sẽ chuyển sang chỉ phía tôi + kho Ralo.");
    }

    // auto + user (ownMsg & peerMsg) -> Chỉ phía tôi (ad-badge-me)
    for (const m of [ownMsg, peerMsg]) {
      const p = hook.computeLocalDeletionPreview(m, "user", "auto", nowSec + 300);
      assert.equal(p.badge, "Chỉ phía tôi");
      assert.equal(p.badgeClass, "ad-badge-me");
      assert.equal(p.text, "Chat riêng sẽ xoá phía bạn (máy chủ onlyMe + kho Ralo).");
    }
  });

  it("mapServerPreview unwraps nested preview object and prioritizes khong_the_hai_phia before two_sided === false", () => {
    const { hook } = loadApp();
    const local = { badge: "Hai phía", badgeClass: "ad-badge-both", text: "local fallback" };

    const nestedImpossible = hook.mapServerPreview({
      preview: {
        chien_luoc: "hai_phia",
        scope: "khong_the_hai_phia",
        two_sided: false,
        summary: "Không thể xoá hai phía vì đã quá hạn 24h.",
      },
    }, local);
    assert.equal(nestedImpossible.badge, "Không thể hai phía");
    assert.equal(nestedImpossible.badgeClass, "ad-badge-warn");
    assert.equal(nestedImpossible.text, "Không thể xoá hai phía vì đã quá hạn 24h.");
    assert.equal(nestedImpossible.text.includes("[object Object]"), false);

    const nestedUndo = hook.mapServerPreview({
      preview: {
        strategy: "undo",
        two_sided: true,
        summary: "Thu hồi hai phía ngay.",
      },
    }, local);
    assert.equal(nestedUndo.badge, "Hai phía");
    assert.equal(nestedUndo.badgeClass, "ad-badge-both");
    assert.equal(nestedUndo.text, "Thu hồi hai phía ngay.");
  });

  it("mapServerPreview handles khong_the_thu_hoi, thu_hoi, xoa_moi_nguoi, and legacy undo/group_admin", () => {
    const { hook } = loadApp();
    const local = { badge: "Hai phía", badgeClass: "ad-badge-both", text: "fallback" };
    for (const preview of [
      { strategy: "xoa_moi_nguoi", two_sided: true },
      { strategy: "group_admin", scope: "co_the_hai_phia", two_sided: true },
      { strategy: "group_admin", two_sided: true },
      { scope: "co_the_hai_phia", two_sided: true },
    ]) {
      const mapped = hook.mapServerPreview({ preview }, local);
      assert.equal(mapped.badge, "Có thể hai phía");
      assert.equal(mapped.badgeClass, "ad-badge-maybe");
    }

    const thuHoi = hook.mapServerPreview({ preview: { strategy: "thu_hoi", two_sided: true, summary: "Thu hồi tin nhắn." } }, local);
    assert.equal(thuHoi.badge, "Thu hồi");
    assert.equal(thuHoi.badgeClass, "ad-badge-both");

    const cantUndo = hook.mapServerPreview({ preview: { strategy: "khong_the_thu_hoi", two_sided: false, summary: "Tin người khác." } }, local);
    assert.equal(cantUndo.badge, "Không thể thu hồi");
    assert.equal(cantUndo.badgeClass, "ad-badge-warn");
  });

  it("openScheduleMessageModal calls xem_truoc for live preview, skips '0' msgId, debounces input, and submits /api/auto-delete/hen", async () => {
    const scheduledTimers = [];
    const clearedTimers = new Set();
    const env = loadApp({
      setTimeout: (fn, ms) => {
        const id = scheduledTimers.length + 1;
        scheduledTimers.push({ id, fn, ms });
        return id;
      },
      clearTimeout: (id) => { clearedTimers.add(id); },
      fetch: async (url) => {
        if (url.startsWith("/api/auto-delete/xem_truoc")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              preview: { strategy: "undo", badge: "Hai phía", summary: "Xem trước từ máy chủ: thu hồi hai phía." },
            }),
          };
        }
        if (url.startsWith("/api/auto-delete/hen")) {
          return { ok: true, status: 200, json: async () => ({ id: 99, status: "pending" }) };
        }
        return undefined;
      },
    });
    const { hook, getEl, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    const dlg = hook.openScheduleMessageModal({
      _id: "0",
      _out: true,
      sender_id: "me1",
      _t: Math.floor(Date.now() / 1000),
      kind: "text",
      text: "Tin cần hẹn xoá",
      raw: { msgId: "0", globalMsgId: "0", cliMsgId: "m100" },
    });
    await flush(15);

    const previewBox = findNode(dlg, (n) => n.id === "ad-preview-box");
    assert.match(collectText(previewBox), /Xem trước từ máy chủ: thu hồi hai phía/);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/xem_truoc")).length, 1);

    // Typing into #ad-after-in debounces xem_truoc (~180ms)
    const afterIn = findNode(dlg, (n) => n.id === "ad-after-in");
    afterIn.value = "10m";
    afterIn.dispatchEvent({ type: "input" });
    afterIn.value = "15m";
    afterIn.dispatchEvent({ type: "input" });
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/xem_truoc")).length, 1, "must debounce input fetch");
    const pendingInputTimer = scheduledTimers.filter((t) => t.ms >= 150 && !clearedTimers.has(t.id));
    assert.equal(pendingInputTimer.length, 1);
    pendingInputTimer[0].fn();
    await flush(15);
    const previewCalls = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/xem_truoc"));
    assert.equal(previewCalls.length, 2);
    assert.equal(previewCalls[1].body.sau, 900);
    assert.equal(previewCalls[1].body.message_id, "m100");

    // Closing modal cancels any pending debounce timer
    afterIn.value = "20m";
    afterIn.dispatchEvent({ type: "input" });
    const latestTimer = scheduledTimers[scheduledTimers.length - 1];
    assert.equal(clearedTimers.has(latestTimer.id), false);

    const submit = findNode(dlg, (n) => n.id === "ad-sched-submit");
    submit.click();
    await flush(15);
    assert.equal(clearedTimers.has(latestTimer.id), true, "closing modal must clear pending preview timer");

    const hen = fetchCalls.find((c) => c.url.startsWith("/api/auto-delete/hen"));
    assert.ok(hen, "expected POST /api/auto-delete/hen");
    assert.deepEqual(hen.body, { thread_id: "u1", type: "user", message_id: "m100", che_do: "auto", sau: 1200 });
    assert.match(getEl("toast").textContent, /Đã đặt lịch tự xoá/);
  });

  it("openAutoDeleteManagerModal saves/disables rule with che_do selector, prefers strategy_preview.summary, and cancels pending job with refresh", async () => {
    let serverState = {
      jobs: [
        { id: 10, type: "user", thread_id: "u1", at: 1800000000, mode: "auto", status: "pending", preview: "Cũ", strategy_preview: { summary: "Sẽ thử hai phía" }, message: { id: "m10", text: "Tin chờ xoá" } },
        { id: 9, type: "user", thread_id: "u1", at: 1700000000, mode: "auto", status: "done", result: "undo", message: { id: "m9", text: "Tin đã xoá" } },
      ],
      rules: [{ type: "user", thread_id: "u1", seconds: 604800, mode: "hai_phia" }],
    };
    const env = loadApp({
      fetch: async (url, _init, body) => {
        if (url.startsWith("/api/auto-delete/quy_tac_xem_truoc")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({ tong: 3, chac_hai_phia: 0, co_the_hai_phia: 0, chi_phia_toi: 3, giu_nguyen: 0 }),
          };
        }
        if (url.startsWith("/api/auto-delete/quy_tac")) {
          serverState = {
            ...serverState,
            rules: body.giu_toi_da === 0 ? [] : [{ type: "user", thread_id: "u1", seconds: 86400, mode: body.che_do || "phia_toi" }],
          };
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.startsWith("/api/auto-delete/huy")) {
          serverState = {
            ...serverState,
            jobs: serverState.jobs.map((j) => (j.id === body.id ? { ...j, status: "cancelled" } : j)),
          };
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.startsWith("/api/auto-delete")) {
          return { ok: true, status: 200, json: async () => serverState };
        }
        return undefined;
      },
    });
    const { hook, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    const dlg = hook.openAutoDeleteManagerModal();
    await flush(20);

    const txt1 = collectText(dlg);
    assert.match(txt1, /Đang bật: xoá mọi tin cũ hơn 7 ngày \(Hai phía\)/);
    assert.match(txt1, /Sẽ thử hai phía/);
    assert.match(txt1, /Đang chờ/);
    assert.match(txt1, /Đã xoá/);
    assert.match(txt1, /Thu hồi hai phía/);

    const modeSel = findNode(dlg, (n) => n.id === "ad-rule-mode");
    assert.ok(modeSel, "expected #ad-rule-mode selector");
    assert.equal(modeSel.value, "hai_phia");
    modeSel.value = "phia_toi";
    findNode(dlg, (n) => n.id === "ad-rule-input").value = "1d";
    findNode(dlg, (n) => n.id === "ad-rule-save").click();
    await flush(20);
    const confirmOk = findNode(dlg, (n) => n.id === "ad-rule-confirm-ok");
    assert.ok(confirmOk, "expected inline confirm OK button");
    confirmOk.click();
    await flush(20);
    const saveRuleCall = fetchCalls.find((c) => c.url.startsWith("/api/auto-delete/quy_tac") && !c.url.startsWith("/api/auto-delete/quy_tac_xem_truoc"));
    assert.equal(saveRuleCall.body.che_do, "phia_toi");
    assert.match(collectText(dlg), /Đang bật: xoá mọi tin cũ hơn 1 ngày \(Chỉ phía tôi\)/);

    // Cancel job #10
    const cancelBtn = findAll(dlg, (n) => n.tagName === "BUTTON" && n.textContent === "Huỷ")[0];
    assert.ok(cancelBtn);
    cancelBtn.click();
    await flush(20);
    const huyCall = fetchCalls.find((c) => c.url.startsWith("/api/auto-delete/huy"));
    assert.deepEqual(huyCall.body, { id: 10, type: "user", thread_id: "u1" });
    assert.match(collectText(dlg), /Đã huỷ/);

    // Disable rule
    findNode(dlg, (n) => n.id === "ad-rule-off").click();
    await flush(20);
    assert.match(collectText(dlg), /Chưa bật quy tắc/);
  });

  it("openAutoDeleteManagerModal ignores stale out-of-order refresh() responses", async () => {
    const pendingRefreshResolvers = [];
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/auto-delete/quy_tac_xem_truoc")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({ tong: 0, chac_hai_phia: 0, co_the_hai_phia: 0, chi_phia_toi: 0, giu_nguyen: 0 }),
          };
        }
        if (url.startsWith("/api/auto-delete/quy_tac")) {
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.startsWith("/api/auto-delete")) {
          return new Promise((resolve) => { pendingRefreshResolvers.push(resolve); });
        }
        return undefined;
      },
    });
    const { hook } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };

    const dlg = hook.openAutoDeleteManagerModal();
    await flush(10);
    assert.equal(pendingRefreshResolvers.length, 1, "expected initial refresh request");

    findNode(dlg, (n) => n.id === "ad-rule-input").value = "1d";
    findNode(dlg, (n) => n.id === "ad-rule-save").click();
    await flush(10);
    findNode(dlg, (n) => n.id === "ad-rule-confirm-ok").click();
    await flush(10);
    assert.equal(pendingRefreshResolvers.length, 2, "expected second refresh request after saveRule");

    // Resolve newer refresh (2nd) first
    pendingRefreshResolvers[1]({
      ok: true,
      status: 200,
      json: async () => ({
        jobs: [{ id: 20, type: "user", thread_id: "u1", at: 1800000000, mode: "auto", status: "pending", message: { id: "m20", text: "Tin mới nhất" } }],
        rules: [{ type: "user", thread_id: "u1", seconds: 86400 }],
      }),
    });
    await flush(15);
    assert.match(collectText(dlg), /Tin mới nhất/);
    assert.match(collectText(dlg), /1 ngày/);

    // Resolve stale refresh (1st) afterwards — must be ignored
    pendingRefreshResolvers[0]({
      ok: true,
      status: 200,
      json: async () => ({
        jobs: [{ id: 1, type: "user", thread_id: "u1", at: 1700000000, mode: "auto", status: "pending", message: { id: "m1", text: "Tin cũ bị trễ" } }],
        rules: [],
      }),
    });
    await flush(15);
    const txt = collectText(dlg);
    assert.match(txt, /Tin mới nhất/);
    assert.equal(txt.includes("Tin cũ bị trễ"), false);
  });

  it("formatCountVi and formatRuleConfirmText format counts, tom_tat, empty warehouse, hai_phia, and thu_hoi cases", () => {
    const { hook } = loadApp();
    assert.equal(hook.formatCountVi(0), "0");
    assert.equal(hook.formatCountVi(1234), "1.234");
    assert.equal(hook.formatCountVi(1234567), "1.234.567");
    assert.equal(hook.formatRuleConfirmText({ tom_tat: "  Tóm tắt từ máy chủ  ", tong: 99 }, "1d", "phia_toi"), "Tóm tắt từ máy chủ");
    assert.equal(
      hook.formatRuleConfirmText({ tong: 0 }, "7d", "phia_toi"),
      "Hiện chưa có tin nào cũ hơn 7 ngày trong kho Ralo. Quy tắc vẫn sẽ tự xoá các tin cũ dần về sau."
    );
    assert.equal(
      hook.formatRuleConfirmText({ tong: 5, giu_nguyen: 5 }, "1d", "hai_phia"),
      "Có 5 tin cũ hơn 1 ngày: 5 tin giữ nguyên (không thể xoá hai phía). Quy tắc vẫn áp dụng cho tin mới về sau."
    );
    assert.equal(
      hook.formatRuleConfirmText({ tong: 5, giu_nguyen: 5 }, "1d", "thu_hoi"),
      "Có 5 tin cũ hơn 1 ngày: 5 tin giữ nguyên (chỉ thu hồi được tin của bạn). Quy tắc vẫn áp dụng cho tin mới về sau."
    );
    assert.equal(
      hook.formatRuleConfirmText({ tong: 10, thu_hoi_duoc: 6, giu_nguyen: 4 }, "1d", "thu_hoi"),
      "Sẽ thu hồi 10 tin cũ hơn 1 ngày: 6 tin thu hồi được (trong hạn máy chủ cho phép), 4 tin giữ nguyên (chỉ thu hồi được tin của bạn). Không lấy lại được."
    );
    assert.equal(
      hook.formatRuleConfirmText({ tong: 1234, chac_hai_phia: 12, co_the_hai_phia: 800, chi_phia_toi: 422, giu_nguyen: 0 }, "1d", "auto"),
      "Sẽ xoá 1.234 tin cũ hơn 1 ngày: 12 tin xoá hai phía, tối đa 800 tin có thể xoá cho mọi người trong nhóm, 422 tin chỉ xoá phía bạn. Không lấy lại được."
    );
    assert.match(
      hook.formatRuleConfirmText({ tong: 10, co_the_hai_phia: 10 }, "1d", "hai_phia"),
      /thất bại sẽ giữ nguyên/
    );
  });

  it("all 3 mode selectors expose exact 4 options/labels with expected order and defaults", async () => {
    assert.ok(appCss.includes(".ad-confirm"), "app.css missing .ad-confirm");
    assert.ok(appCss.includes(".ad-confirm-text"), "app.css missing .ad-confirm-text");

    const EXPECTED_LABELS = {
      auto: "Tự động (xoá cho mọi người trong nhóm, không được thì chỉ phía tôi)",
      hai_phia: "Hai phía (không được thì giữ tin)",
      phia_toi: "Chỉ phía tôi",
      thu_hoi: 'Thu hồi (người khác thấy "đã thu hồi")',
    };

    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/auto-delete")) {
          return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        }
        return undefined;
      },
    });
    const { hook } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };

    // 1) Rule manager modal (#ad-rule-mode): phia_toi FIRST and default
    const mgrDlg = hook.openAutoDeleteManagerModal();
    await flush(15);
    const ruleModeSel = findNode(mgrDlg, (n) => n.id === "ad-rule-mode");
    assert.ok(ruleModeSel);
    assert.equal(ruleModeSel.value, "phia_toi");
    assert.deepEqual(
      ruleModeSel.children.map((o) => [o.value, o.textContent]),
      [
        ["phia_toi", EXPECTED_LABELS.phia_toi],
        ["auto", EXPECTED_LABELS.auto],
        ["hai_phia", EXPECTED_LABELS.hai_phia],
        ["thu_hoi", EXPECTED_LABELS.thu_hoi],
      ]
    );

    const sampleMsg = {
      _id: "m1",
      _out: true,
      sender_id: "me1",
      _t: Math.floor(Date.now() / 1000),
      kind: "text",
      text: "Tin",
      raw: { msgId: "101", cliMsgId: "201" },
    };

    // 2) Unified "Xóa" modal (openDeleteModal / action: "delete"): defaults to auto
    const delDlg = hook.openDeleteModal([sampleMsg], { action: "delete", initialTab: "now" });
    await flush(10);
    const delModeSel = findNode(delDlg, (n) => n.id === "ad-mode-sel");
    assert.ok(delModeSel);
    assert.equal(delModeSel.value, "auto");
    assert.deepEqual(
      delModeSel.children.map((o) => [o.value, o.textContent]),
      [
        ["auto", EXPECTED_LABELS.auto],
        ["hai_phia", EXPECTED_LABELS.hai_phia],
        ["phia_toi", EXPECTED_LABELS.phia_toi],
        ["thu_hoi", EXPECTED_LABELS.thu_hoi],
      ]
    );

    // 3) Schedule modal (openScheduleMessageModal default and action: "undo" -> defaults to thu_hoi)
    const schedDlg = hook.openScheduleMessageModal(sampleMsg);
    await flush(10);
    const schedModeSel = findNode(schedDlg, (n) => n.id === "ad-mode-sel");
    assert.ok(schedModeSel);
    assert.equal(schedModeSel.value, "auto");
    assert.deepEqual(
      schedModeSel.children.map((o) => [o.value, o.textContent]),
      [
        ["auto", EXPECTED_LABELS.auto],
        ["hai_phia", EXPECTED_LABELS.hai_phia],
        ["phia_toi", EXPECTED_LABELS.phia_toi],
        ["thu_hoi", EXPECTED_LABELS.thu_hoi],
      ]
    );

    const undoDlg = hook.openScheduleMessageModal([sampleMsg], { action: "undo", initialTab: "now" });
    await flush(10);
    const undoModeSel = findNode(undoDlg, (n) => n.id === "ad-mode-sel");
    assert.ok(undoModeSel);
    assert.equal(undoModeSel.value, "thu_hoi");
    assert.deepEqual(
      undoModeSel.children.map((o) => [o.value, o.textContent]),
      [
        ["auto", EXPECTED_LABELS.auto],
        ["hai_phia", EXPECTED_LABELS.hai_phia],
        ["phia_toi", EXPECTED_LABELS.phia_toi],
        ["thu_hoi", EXPECTED_LABELS.thu_hoi],
      ]
    );
  });

  it("autoDeleteResultLabel formats pending modes and finished results (new + legacy)", () => {
    const { hook } = loadApp();
    assert.equal(hook.autoDeleteResultLabel({ status: "pending", mode: "auto", preview: "Xem trước" }), "Tự động · Xem trước");
    assert.equal(hook.autoDeleteResultLabel({ status: "pending", mode: "hai_phia" }), "Hai phía");
    assert.equal(hook.autoDeleteResultLabel({ status: "pending", mode: "phia_toi" }), "Chỉ phía tôi");
    assert.equal(hook.autoDeleteResultLabel({ status: "pending", mode: "thu_hoi", strategy_preview: { summary: "Sẽ thu hồi" } }), "Thu hồi · Sẽ thu hồi");

    assert.equal(hook.autoDeleteResultLabel({ status: "done", result: "xoa_moi_nguoi" }), "Đã xoá cho mọi người");
    assert.equal(hook.autoDeleteResultLabel({ status: "done", result: "phia_toi" }), "Chỉ phía tôi + kho Ralo");
    assert.equal(hook.autoDeleteResultLabel({ status: "done", result: "thu_hoi" }), 'Đã thu hồi (người khác thấy "đã thu hồi")');
    assert.equal(hook.autoDeleteResultLabel({ status: "done", result: "undo" }), "Thu hồi hai phía");
    assert.equal(hook.autoDeleteResultLabel({ status: "done", result: "group_admin" }), "Quản trị nhóm hai phía");
  });

  it("openAutoDeleteManagerModal supports saving che_do='thu_hoi' via quy_tac_xem_truoc and quy_tac, and renders active thu_hoi rule", async () => {
    let activeRule = { type: "group", thread_id: "g1", seconds: 3600, mode: "thu_hoi" };
    const isPreviewUrl = (u) => u.startsWith("/api/auto-delete/quy_tac_xem_truoc");
    const isSaveRuleUrl = (u) => u.startsWith("/api/auto-delete/quy_tac") && !isPreviewUrl(u);

    const env = loadApp({
      fetch: async (url, _init, body) => {
        if (isPreviewUrl(url)) {
          return { ok: true, status: 200, json: async () => ({ tong: 4, thu_hoi_duoc: 3, giu_nguyen: 1 }) };
        }
        if (isSaveRuleUrl(url)) {
          activeRule = { type: "group", thread_id: "g1", seconds: 86400, mode: body.che_do };
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.startsWith("/api/auto-delete")) {
          return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [activeRule] }) };
        }
        return undefined;
      },
    });
    const { hook, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "g1", type: "group", name: "Nhóm A" };

    const dlg = hook.openAutoDeleteManagerModal();
    await flush(20);
    const ruleModeSel = findNode(dlg, (n) => n.id === "ad-rule-mode");
    assert.equal(ruleModeSel.value, "thu_hoi");
    assert.match(collectText(dlg), /Đang bật: xoá mọi tin cũ hơn 1 giờ \(Thu hồi\)/);

    findNode(dlg, (n) => n.id === "ad-rule-input").value = "1d";
    findNode(dlg, (n) => n.id === "ad-rule-save").click();
    await flush(20);

    const previewCall = fetchCalls.find((c) => isPreviewUrl(c.url));
    assert.deepEqual(previewCall.body, { thread_id: "g1", type: "group", giu_toi_da: "1d", che_do: "thu_hoi" });
    assert.match(collectText(findNode(dlg, (n) => n.id === "ad-rule-confirm-text")), /Sẽ thu hồi 4 tin cũ hơn 1 ngày: 3 tin thu hồi được \(trong hạn máy chủ cho phép\), 1 tin giữ nguyên \(chỉ thu hồi được tin của bạn\)/);

    findNode(dlg, (n) => n.id === "ad-rule-confirm-ok").click();
    await flush(20);
    const saveCall = fetchCalls.find((c) => isSaveRuleUrl(c.url));
    assert.deepEqual(saveCall.body, { thread_id: "g1", type: "group", giu_toi_da: "1d", che_do: "thu_hoi" });
  });

  it("saving a rule previews via quy_tac_xem_truoc, shows inline confirm focused on Cancel without calling window.confirm or quy_tac, supports Cancel/Escape, and submits once on OK", async () => {
    let winConfirmCalls = 0;
    const isPreviewUrl = (u) => u.startsWith("/api/auto-delete/quy_tac_xem_truoc");
    const isSaveRuleUrl = (u) => u.startsWith("/api/auto-delete/quy_tac") && !isPreviewUrl(u);

    const env = loadApp({
      fetch: async (url) => {
        if (isPreviewUrl(url)) {
          return {
            ok: true,
            status: 200,
            json: async () => ({ tong: 1234, chac_hai_phia: 12, co_the_hai_phia: 800, chi_phia_toi: 422, giu_nguyen: 0 }),
          };
        }
        if (isSaveRuleUrl(url)) {
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.startsWith("/api/auto-delete")) {
          return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        }
        return undefined;
      },
    });
    const { hook, fetchCalls, document, sandbox } = env;
    sandbox.confirm = () => { winConfirmCalls++; return true; };
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };

    const dlg = hook.openAutoDeleteManagerModal();
    await flush(15);

    const ruleIn = findNode(dlg, (n) => n.id === "ad-rule-input");
    const ruleModeSel = findNode(dlg, (n) => n.id === "ad-rule-mode");
    const ruleSaveBtn = findNode(dlg, (n) => n.id === "ad-rule-save");
    const ruleOffBtn = findNode(dlg, (n) => n.id === "ad-rule-off");
    ruleIn.value = "1d";
    ruleSaveBtn.click();
    await flush(15);

    const previewCalls = fetchCalls.filter((c) => isPreviewUrl(c.url));
    assert.equal(previewCalls.length, 1);
    assert.deepEqual(previewCalls[0].body, { thread_id: "u1", type: "user", giu_toi_da: "1d", che_do: "phia_toi" });
    assert.equal(fetchCalls.filter((c) => isSaveRuleUrl(c.url)).length, 0, "must not call quy_tac before confirm");
    assert.equal(winConfirmCalls, 0, "must never call window.confirm");

    const confirmBox = findNode(dlg, (n) => n.id === "ad-rule-confirm");
    assert.ok(confirmBox, "expected inline #ad-rule-confirm");
    assert.equal(confirmBox.getAttribute("role"), "alertdialog");
    const confirmText = collectText(findNode(confirmBox, (n) => n.id === "ad-rule-confirm-text"));
    for (const token of ["1.234", "12", "800", "422", "Không lấy lại được"]) {
      assert.ok(confirmText.includes(token), `expected confirm text to include ${token}`);
    }
    assert.ok(document.activeElement, "expected focused element");
    assert.equal(document.activeElement.id, "ad-rule-confirm-cancel");
    assert.equal(ruleIn.disabled, true);
    assert.equal(ruleModeSel.disabled, true);
    assert.equal(ruleSaveBtn.disabled, true);
    assert.equal(ruleOffBtn.disabled, true);

    // Click Cancel -> closes confirm, re-enables controls, does NOT call quy_tac
    findNode(confirmBox, (n) => n.id === "ad-rule-confirm-cancel").click();
    await flush(10);
    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-confirm"), null);
    assert.equal(dlg.isConnected, true);
    assert.equal(ruleIn.disabled, false);
    assert.equal(ruleSaveBtn.disabled, false);
    assert.equal(fetchCalls.filter((c) => isSaveRuleUrl(c.url)).length, 0);

    // Click Save again -> open confirm -> press Escape -> closes confirm ONLY, keeps #ad-dlg open
    ruleSaveBtn.click();
    await flush(15);
    assert.ok(findNode(dlg, (n) => n.id === "ad-rule-confirm"));
    document.dispatchDocEvent("keydown", { key: "Escape" });
    await flush(10);
    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-confirm"), null);
    assert.equal(dlg.isConnected, true, "Escape while confirm open must not close #ad-dlg");
    assert.equal(ruleSaveBtn.disabled, false);
    assert.equal(fetchCalls.filter((c) => isSaveRuleUrl(c.url)).length, 0);

    // Click Save -> click OK -> calls quy_tac exactly once and cleans up confirm
    ruleSaveBtn.click();
    await flush(15);
    findNode(dlg, (n) => n.id === "ad-rule-confirm-ok").click();
    await flush(20);
    const saveCalls = fetchCalls.filter((c) => isSaveRuleUrl(c.url));
    assert.equal(saveCalls.length, 1);
    assert.deepEqual(saveCalls[0].body, { thread_id: "u1", type: "user", giu_toi_da: "1d", che_do: "phia_toi" });
    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-confirm"), null);
    assert.equal(ruleSaveBtn.disabled, false);
  });

  it("preview error (HTTP 500 or { error }) reports error, skips confirm, and never calls quy_tac", async () => {
    let mode = "http500";
    const isPreviewUrl = (u) => u.startsWith("/api/auto-delete/quy_tac_xem_truoc");
    const isSaveRuleUrl = (u) => u.startsWith("/api/auto-delete/quy_tac") && !isPreviewUrl(u);
    const env = loadApp({
      fetch: async (url) => {
        if (isPreviewUrl(url)) {
          if (mode === "http500") return { ok: false, status: 500, json: async () => ({ detail: "Lỗi máy chủ xem trước" }) };
          return { ok: true, status: 200, json: async () => ({ error: "invalid_duration" }) };
        }
        if (url.startsWith("/api/auto-delete")) {
          return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        }
        return undefined;
      },
    });
    const { hook, fetchCalls, getEl } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };

    const dlg = hook.openAutoDeleteManagerModal();
    await flush(15);
    findNode(dlg, (n) => n.id === "ad-rule-input").value = "1d";
    findNode(dlg, (n) => n.id === "ad-rule-save").click();
    await flush(15);

    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-confirm"), null);
    assert.equal(fetchCalls.filter((c) => isSaveRuleUrl(c.url)).length, 0);
    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-save").disabled, false);
    assert.match(findNode(dlg, (n) => n.id === "ad-mgr-status").textContent, /Lỗi máy chủ xem trước/);
    assert.match(getEl("toast").textContent, /Không xem trước được quy tắc/);

    mode = "json_error";
    findNode(dlg, (n) => n.id === "ad-rule-save").click();
    await flush(15);
    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-confirm"), null);
    assert.equal(fetchCalls.filter((c) => isSaveRuleUrl(c.url)).length, 0);
    assert.match(getEl("toast").textContent, /Không xem trước được quy tắc/);
  });

  it("disabling rule via #ad-rule-off or input '0' skips preview and confirm and posts giu_toi_da: 0 directly", async () => {
    const isPreviewUrl = (u) => u.startsWith("/api/auto-delete/quy_tac_xem_truoc");
    const isSaveRuleUrl = (u) => u.startsWith("/api/auto-delete/quy_tac") && !isPreviewUrl(u);
    const env = loadApp({
      fetch: async (url) => {
        if (isSaveRuleUrl(url)) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        if (url.startsWith("/api/auto-delete")) return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        return undefined;
      },
    });
    const { hook, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };

    const dlg = hook.openAutoDeleteManagerModal();
    await flush(15);

    findNode(dlg, (n) => n.id === "ad-rule-off").click();
    await flush(15);
    assert.equal(fetchCalls.filter((c) => isPreviewUrl(c.url)).length, 0);
    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-confirm"), null);

    findNode(dlg, (n) => n.id === "ad-rule-input").value = "0";
    findNode(dlg, (n) => n.id === "ad-rule-save").click();
    await flush(15);
    assert.equal(fetchCalls.filter((c) => isPreviewUrl(c.url)).length, 0);
    assert.equal(findNode(dlg, (n) => n.id === "ad-rule-confirm"), null);

    const saveCalls = fetchCalls.filter((c) => isSaveRuleUrl(c.url));
    assert.equal(saveCalls.length, 2);
    assert.equal(saveCalls[0].body.giu_toi_da, 0);
    assert.equal(saveCalls[1].body.giu_toi_da, 0);
  });
});

describe("2.4b Unified Delete/Schedule Modal & Live Countdown Badges", () => {
  it("clicking 'Xóa' in msgMenuItems opens unified #ad-dlg with 3 tabs, 6 presets, and handles 'Xoá ngay' vs 'Hẹn xoá sau' 1h", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/delete_message")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        if (url.startsWith("/api/auto-delete/xem_truoc")) return { ok: true, status: 200, json: async () => ({ preview: { strategy: "undo", summary: "OK" } }) };
        if (url.startsWith("/api/auto-delete/hen")) return { ok: true, status: 200, json: async () => ({ id: 12, status: "pending" }) };
        if (url.startsWith("/api/auto-delete")) return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        return undefined;
      },
    });
    const { hook, document, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    const msg = { _id: "m1", _out: true, sender_id: "me1", _t: Math.floor(Date.now() / 1000), kind: "text", text: "Xin chào", raw: { msgId: "101", cliMsgId: "201" } };
    hook.S.msgs = [msg];

    const delItem = hook.msgMenuItems(msg).find((it) => it && it.label === "Xóa");
    assert.ok(delItem);
    delItem.run();
    await flush(10);

    let dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    assert.ok(dlg, "expected #ad-dlg");
    assert.equal(findNode(dlg, (n) => n.id === "ad-tab-now").textContent, "Xoá ngay");
    assert.equal(findNode(dlg, (n) => n.id === "ad-tab-after").textContent, "Hẹn xoá sau");
    assert.equal(findNode(dlg, (n) => n.id === "ad-tab-at").textContent, "Lúc");
    const presets = findAll(dlg, (n) => n.dataset && n.dataset.adDur != null).map((b) => b.dataset.adDur);
    assert.deepEqual(presets, ["10s", "1m", "5m", "1h", "1d", "7d"]);
    assert.equal(findNode(dlg, (n) => n.id === "ad-mode-sec").hidden, true, "modeSec must be hidden on 'now' tab");

    // Submit on 'Xoá ngay' -> calls delete_message, NEVER /api/auto-delete/hen
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(15);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/delete_message")).length, 1);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/hen")).length, 0);

    // Reopen -> switch to 'Hẹn xoá sau' -> click preset 1h -> calls /api/auto-delete/hen with sau: 3600, NEVER delete_message
    fetchCalls.length = 0;
    delItem.run();
    await flush(10);
    dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    findNode(dlg, (n) => n.id === "ad-tab-after").click();
    assert.equal(findNode(dlg, (n) => n.id === "ad-mode-sec").hidden, false);
    const btn1h = findAll(dlg, (n) => n.dataset && n.dataset.adDur === "1h")[0];
    btn1h.click();
    await flush(10);
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(15);

    const henCalls = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/hen"));
    assert.equal(henCalls.length, 1);
    assert.equal(henCalls[0].body.sau, 3600);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/delete_message")).length, 0);

    // Reopen -> switch to 'Lúc' (#ad-tab-at) -> submits numeric luc without sau or delete_message
    fetchCalls.length = 0;
    delItem.run();
    await flush(10);
    dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    findNode(dlg, (n) => n.id === "ad-tab-at").click();
    const atIn = findNode(dlg, (n) => n.id === "ad-at-in");
    atIn.value = "2030-01-01T12:00";
    atIn.dispatchEvent({ type: "change" });
    await flush(10);
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(15);

    const henAtCalls = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/hen"));
    assert.equal(henAtCalls.length, 1);
    assert.equal(typeof henAtCalls[0].body.luc, "number");
    assert.ok(henAtCalls[0].body.luc > 0);
    assert.equal(henAtCalls[0].body.sau, undefined);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/delete_message")).length, 0);
  });

  it("clicking 'Thu hồi' in msgMenuItems opens unified modal defaulting to thu_hoi, supporting 'Thu hồi ngay' and 'Hẹn xoá sau'", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/undo_message")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        if (url.startsWith("/api/auto-delete/xem_truoc")) return { ok: true, status: 200, json: async () => ({ preview: { strategy: "thu_hoi", summary: "OK" } }) };
        if (url.startsWith("/api/auto-delete/hen")) return { ok: true, status: 200, json: async () => ({ id: 15, status: "pending" }) };
        if (url.startsWith("/api/auto-delete")) return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        return undefined;
      },
    });
    const { hook, document, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    const msg = { _id: "m1", _out: true, sender_id: "me1", _t: Math.floor(Date.now() / 1000), kind: "text", text: "Tin thu hồi", raw: { msgId: "101", cliMsgId: "201" } };
    hook.S.msgs = [msg];

    const undoItem = hook.msgMenuItems(msg).find((it) => it && it.label === "Thu hồi");
    assert.ok(undoItem);
    undoItem.run();
    await flush(10);

    let dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    assert.equal(findNode(dlg, (n) => n.id === "ad-tab-now").textContent, "Thu hồi ngay");
    assert.equal(findNode(dlg, (n) => n.id === "ad-mode-sel").value, "thu_hoi");
    assert.match(collectText(findNode(dlg, (n) => n.id === "ad-now-sec")), /Thu hồi tin này ngay\? Người nhận sẽ thấy tin đã bị thu hồi\./);
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(15);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/undo_message")).length, 1);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/hen")).length, 0);

    // Switch to 'Hẹn xoá sau' -> previews and schedules with che_do: "thu_hoi" without calling undo_message
    fetchCalls.length = 0;
    undoItem.run();
    await flush(10);
    dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    findNode(dlg, (n) => n.id === "ad-tab-after").click();
    await flush(10);
    const previewCall = fetchCalls.find((c) => c.url.startsWith("/api/auto-delete/xem_truoc"));
    assert.ok(previewCall);
    assert.equal(previewCall.body.che_do, "thu_hoi");
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(15);
    const henCalls = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/hen"));
    assert.equal(henCalls.length, 1);
    assert.equal(henCalls[0].body.che_do, "thu_hoi");
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/undo_message")).length, 0);
  });

  it("multi-select '#selbar' Thu hồi opens #ad-dlg on 'Thu hồi ngay' with modeSel='thu_hoi', supports immediate undo_multi_message & scheduled che_do='thu_hoi', and exits selection", async () => {
    let undoMultiFails = false;
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/undo_multi_message")) {
          if (undoMultiFails) return { ok: false, status: 400, json: async () => ({ error: "undo_failed" }) };
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.startsWith("/api/auto-delete/xem_truoc")) return { ok: true, status: 200, json: async () => ({ preview: { strategy: "thu_hoi", summary: "OK" } }) };
        if (url.startsWith("/api/auto-delete/hen")) return { ok: true, status: 200, json: async () => ({ id: 31, status: "pending" }) };
        if (url.startsWith("/api/auto-delete")) return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        return undefined;
      },
    });
    const { hook, getEl, document, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };
    const m1 = { _id: "m1", _out: true, sender_id: "me1", _t: Math.floor(Date.now() / 1000), kind: "text", text: "Một", raw: { msgId: "11", cliMsgId: "21" } };
    const m2 = { _id: "m2", _out: true, sender_id: "me1", _t: Math.floor(Date.now() / 1000), kind: "text", text: "Hai", raw: { msgId: "12", cliMsgId: "22" } };
    const m3 = { _id: "m3", _out: false, sender_id: "u2", _t: Math.floor(Date.now() / 1000), kind: "text", text: "Ba", raw: { msgId: "13", cliMsgId: "23" } };
    hook.S.msgs = [m1, m2, m3];
    hook.S.sel = new Set(["m1", "m2", "m3"]);
    hook.renderSelBar();

    const recallBtn = findNode(getEl("selbar"), (n) => n.tagName === "BUTTON" && n.textContent === "Thu hồi");
    assert.ok(recallBtn);
    assert.equal(recallBtn.disabled, false);
    recallBtn.click();
    await flush(10);

    // Clicking #selbar Thu hồi must NOT call undo_multi_message before submit; opens #ad-dlg on 'Thu hồi ngay'
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/undo_multi_message")).length, 0);
    let dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    assert.ok(dlg);
    assert.equal(findNode(dlg, (n) => n.id === "ad-tab-now").classList.contains("on"), true);
    assert.equal(findNode(dlg, (n) => n.id === "ad-tab-now").textContent, "Thu hồi ngay");
    assert.equal(findNode(dlg, (n) => n.id === "ad-mode-sel").value, "thu_hoi");
    assert.match(collectText(findNode(dlg, (n) => n.id === "ad-now-sec")), /Thu hồi 2 tin đã chọn ngay\? Người nhận sẽ thấy tin đã bị thu hồi\./);

    // Schedule both undoable selected messages with che_do: "thu_hoi" -> exits selection
    findNode(dlg, (n) => n.id === "ad-tab-after").click();
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(20);

    const henCalls = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/hen"));
    assert.equal(henCalls.length, 2);
    assert.deepEqual(henCalls.map((c) => c.body.message_id), ["11", "12"]);
    assert.deepEqual(henCalls.map((c) => c.body.che_do), ["thu_hoi", "thu_hoi"]);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/undo_multi_message")).length, 0);
    assert.equal(hook.S.sel, null, "must exit selection after scheduling multi-undo");

    // Re-select -> immediate failure keeps selection intact
    fetchCalls.length = 0;
    undoMultiFails = true;
    hook.S.sel = new Set(["m1", "m2", "m3"]);
    hook.renderSelBar();
    findNode(getEl("selbar"), (n) => n.tagName === "BUTTON" && n.textContent === "Thu hồi").click();
    await flush(10);
    dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(20);
    assert.ok(hook.S.sel instanceof Set, "selection must stay active when undo_multi_message fails");

    // Immediate success recalls [m1, m2] and exits selection
    undoMultiFails = false;
    fetchCalls.length = 0;
    findNode(getEl("selbar"), (n) => n.tagName === "BUTTON" && n.textContent === "Thu hồi").click();
    await flush(10);
    dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(20);
    const undoCalls = fetchCalls.filter((c) => c.url.startsWith("/api/svc/undo_multi_message"));
    assert.equal(undoCalls.length, 1);
    assert.deepEqual(undoCalls[0].body.msgs, [{ msg_id: "11", cli_msg_id: "21" }, { msg_id: "12", cli_msg_id: "22" }]);
    assert.equal(hook.S.sel, null, "must exit selection after immediate undoMulti");
    assert.equal(hook.S.recalled.has("m1"), true);
    assert.equal(hook.S.recalled.has("m2"), true);
    assert.equal(hook.S.recalled.has("m3"), false);
  });

  it("undoMsg and undoMulti return true on success and false on error, cancel, empty, or missing S.cur", async () => {
    let confirmResult = false;
    let shouldFail = false;
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/undo_message") || url.startsWith("/api/svc/undo_multi_message")) {
          if (shouldFail) return { ok: false, status: 400, json: async () => ({ error: "err_undo" }) };
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        return undefined;
      },
    });
    const { hook, sandbox } = env;
    sandbox.confirm = () => confirmResult;
    const m1 = { _id: "m1", _out: true, kind: "text", text: "a", raw: { msgId: "11", cliMsgId: "21" } };
    const m2 = { _id: "m2", _out: true, kind: "text", text: "b", raw: { msgId: "12", cliMsgId: "22" } };
    const peer = { _id: "m3", _out: false, kind: "text", text: "c", raw: { msgId: "13", cliMsgId: "23" } };

    // Missing S.cur -> false
    hook.S.cur = null;
    assert.equal(await hook.undoMsg(m1, { skipConfirm: true }), false);
    assert.equal(await hook.undoMulti([m1, m2], { skipConfirm: true }), false);

    hook.S.cur = { id: "u1", type: "user" };
    // Empty undoable items -> false
    assert.equal(await hook.undoMulti([peer], { skipConfirm: true }), false);

    // Cancelled confirm -> false
    confirmResult = false;
    assert.equal(await hook.undoMsg(m1), false);
    assert.equal(await hook.undoMulti([m1, m2]), false);

    // Server error -> false
    confirmResult = true;
    shouldFail = true;
    assert.equal(await hook.undoMsg(m1, { skipConfirm: true }), false);
    assert.equal(await hook.undoMulti([m1, m2], { skipConfirm: true }), false);

    // Success -> true (and undoMulti preserves non-selection state when S.sel is null)
    shouldFail = false;
    assert.equal(await hook.undoMsg(m1, { skipConfirm: true }), true);
    assert.equal(await hook.undoMulti([m1, m2], { skipConfirm: true }), true);
    assert.equal(hook.S.sel, null);
  });

  it("multi-select '#selbar' Xóa phía tôi can either schedule all selected messages or delete all immediately and exit selection", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/svc/delete_message")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        if (url.startsWith("/api/auto-delete/xem_truoc")) return { ok: true, status: 200, json: async () => ({ preview: { strategy: "phia_toi", summary: "OK" } }) };
        if (url.startsWith("/api/auto-delete/hen")) return { ok: true, status: 200, json: async () => ({ id: 21, status: "pending" }) };
        if (url.startsWith("/api/auto-delete")) return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        return undefined;
      },
    });
    const { hook, getEl, document, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    const m1 = { _id: "m1", _out: true, sender_id: "me1", _t: Math.floor(Date.now() / 1000), kind: "text", text: "Một", raw: { msgId: "11", cliMsgId: "21" } };
    const m2 = { _id: "m2", _out: false, sender_id: "u1", _t: Math.floor(Date.now() / 1000), kind: "text", text: "Hai", raw: { msgId: "12", cliMsgId: "22" } };
    hook.S.msgs = [m1, m2];
    hook.S.sel = new Set(["m1", "m2"]);
    hook.renderSelBar();

    const delMineBtn = findNode(getEl("selbar"), (n) => n.tagName === "BUTTON" && n.textContent === "Xóa phía tôi");
    assert.ok(delMineBtn);
    delMineBtn.click();
    await flush(10);

    // Schedule both selected messages
    let dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    findNode(dlg, (n) => n.id === "ad-tab-after").click();
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(20);

    const henCalls = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete/hen"));
    assert.equal(henCalls.length, 2);
    assert.deepEqual(henCalls.map((c) => c.body.message_id), ["11", "12"]);
    assert.equal(fetchCalls.filter((c) => c.url.startsWith("/api/svc/delete_message")).length, 0);
    assert.equal(hook.S.sel, null, "must exit selection mode after scheduling");

    // Re-select both and delete immediately via 'Xoá ngay'
    fetchCalls.length = 0;
    hook.S.sel = new Set(["m1", "m2"]);
    hook.renderSelBar();
    findNode(getEl("selbar"), (n) => n.tagName === "BUTTON" && n.textContent === "Xóa phía tôi").click();
    await flush(10);
    dlg = findNode(document.body, (n) => n.id === "ad-dlg");
    findNode(dlg, (n) => n.id === "ad-sched-submit").click();
    await flush(20);

    const delCalls = fetchCalls.filter((c) => c.url.startsWith("/api/svc/delete_message"));
    assert.equal(delCalls.length, 2);
    assert.equal(hook.S.sel, null, "must exit selection mode after immediate delete");
  });

  it("formatCountdownVi formats >=1d, >=1h, <1h, and <=0 across all 4 levels", () => {
    const { hook } = loadApp();
    assert.equal(hook.formatCountdownVi(2 * 86400 + 300), "2 ngày");
    assert.equal(hook.formatCountdownVi(3 * 3600 + 5 * 60 + 12), "3 giờ 05 phút");
    assert.equal(hook.formatCountdownVi(59 * 60 + 12), "59:12");
    assert.equal(hook.formatCountdownVi(0.4), "00:01");
    assert.equal(hook.formatCountdownVi(0), "đang xoá…");
    assert.equal(hook.formatCountdownVi(-10), "đang xoá…");
  });

  it("renders countdown badges for Ralo job, Zalo TTL, and Ralo rule; earliest wins; omits system messages", () => {
    const nowMs = 1700000000000;
    const nowSec = nowMs / 1000;
    class FixedDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const env = loadApp({ Date: FixedDate });
    const { hook, getEl } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };

    const msgJob = { _id: "m1", _out: true, sender_id: "me1", _t: nowSec - 10, kind: "text", text: "Job", raw: { msgId: "101", cliMsgId: "c101" } };
    const msgTtl = { _id: "m2", _out: false, sender_id: "u1", _t: nowSec - 100, ttl: 600000, kind: "text", text: "TTL", raw: { msgId: "102", cliMsgId: "c102", ttl: 600000 } };
    const msgRule = { _id: "m3", _out: false, sender_id: "u1", _t: nowSec - 60, kind: "text", text: "Rule", raw: { msgId: "103", cliMsgId: "c103" } };
    const msgConflict = { _id: "m4", _out: true, sender_id: "me1", _t: nowSec - 60, ttl: 300000, kind: "text", text: "Both", raw: { msgId: "104", cliMsgId: "c104", ttl: 300000 } };
    const msgSys = { _id: "s1", _t: nowSec - 10, kind: "system", text: "Hệ thống", raw: {} };
    hook.S.msgs = [msgJob, msgTtl, msgRule, msgConflict, msgSys];

    hook.applyThreadAutoDeleteData("user|u1", "user", "u1", {
      jobs: [
        { id: 77, type: "user", thread_id: "u1", status: "pending", mode: "hai_phia", at: nowSec + 120, message: { id: "m1", raw: { msgId: "101" } } },
        { id: 88, type: "user", thread_id: "u1", status: "pending", mode: "phia_toi", at: nowSec + 60, message: { id: "m4", raw: { msgId: "104" } } },
      ],
      rules: [{ type: "user", thread_id: "u1", seconds: 3600, mode: "phia_toi" }],
    });
    hook.renderMsgs();

    const rowOfMsg = (id) => findNode(getEl("msgs"), (n) => n.dataset && n.dataset.msgId === id);
    const badgeJob = rowOfMsg("m1").querySelector(".msg-ttl");
    assert.ok(badgeJob);
    assert.equal(badgeJob.tagName, "BUTTON");
    assert.equal(badgeJob.title, "Ralo hẹn xoá — hai phía (không được thì giữ tin) — bấm để huỷ");
    assert.equal(badgeJob.querySelector(".msg-ttl-t").textContent, "02:00");

    const badgeTtl = rowOfMsg("m2").querySelector(".msg-ttl");
    assert.ok(badgeTtl);
    assert.equal(badgeTtl.tagName, "SPAN");
    assert.equal(badgeTtl.title, "Zalo tự huỷ");
    assert.equal(badgeTtl.querySelector(".msg-ttl-t").textContent, "08:20");

    const badgeRule = rowOfMsg("m3").querySelector(".msg-ttl");
    assert.ok(badgeRule);
    assert.equal(badgeRule.title, "Quy tắc hội thoại 1h");
    assert.equal(badgeRule.querySelector(".msg-ttl-t").textContent, "59:00");

    // msgConflict has rule (+59m), ttl (+4m), and job (+1m) -> earliest job (+1m) wins
    const badgeConflict = rowOfMsg("m4").querySelector(".msg-ttl");
    assert.ok(badgeConflict);
    assert.equal(badgeConflict.dataset.expSrc, "ralo_job");
    assert.equal(badgeConflict.title, "Ralo hẹn xoá — chỉ phía tôi — bấm để huỷ");
    assert.equal(badgeConflict.querySelector(".msg-ttl-t").textContent, "01:00");

    // System message never renders a countdown badge
    const sysRow = rowOfMsg("s1");
    assert.equal(sysRow.querySelector(".msg-ttl"), null);
  });

  it("resolveMsgExpiry formats tooltips for all 4 Ralo job modes including auto and thu_hoi", () => {
    const nowSec = 1700000000;
    const { hook } = loadApp();
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    const msg = { _id: "m1", _out: true, sender_id: "me1", _t: nowSec - 10, kind: "text", text: "Tin", raw: { msgId: "101", cliMsgId: "c101" } };

    const expected = {
      auto: "Ralo hẹn xoá — tự động (xoá cho mọi người trong nhóm, không được thì chỉ phía tôi)",
      hai_phia: "Ralo hẹn xoá — hai phía (không được thì giữ tin)",
      phia_toi: "Ralo hẹn xoá — chỉ phía tôi",
      thu_hoi: 'Ralo hẹn xoá — thu hồi (người khác thấy "đã thu hồi")',
    };
    for (const [mode, tip] of Object.entries(expected)) {
      hook.applyThreadAutoDeleteData("user|u1", "user", "u1", {
        jobs: [{ id: 1, type: "user", thread_id: "u1", status: "pending", mode, at: nowSec + 120, message: { id: "m1" } }],
        rules: [],
      });
      const exp = hook.resolveMsgExpiry(msg);
      assert.ok(exp, `expected expiry for mode ${mode}`);
      assert.equal(exp.tooltip, tip);
    }
  });

  it("clicking Ralo job countdown badge confirms 'Huỷ hẹn xoá?', calls /api/auto-delete/huy, and refreshes", async () => {
    const confirmMsgs = [];
    let cancelled = false;
    const nowSec = Math.floor(Date.now() / 1000);
    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/auto-delete/huy")) {
          cancelled = true;
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.startsWith("/api/auto-delete")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              jobs: cancelled ? [] : [{ id: 55, type: "user", thread_id: "u1", status: "pending", mode: "auto", at: nowSec + 300, message: { id: "m1" } }],
              rules: [],
            }),
          };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, fetchCalls, sandbox } = env;
    sandbox.confirm = (msg) => { confirmMsgs.push(msg); return true; };
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    hook.S.msgs = [{ _id: "m1", _out: true, sender_id: "me1", _t: nowSec - 10, kind: "text", text: "Tin hẹn", raw: { msgId: "101", cliMsgId: "201" } }];
    hook.applyThreadAutoDeleteData("user|u1", "user", "u1", {
      jobs: [{ id: 55, type: "user", thread_id: "u1", status: "pending", mode: "auto", at: nowSec + 300, message: { id: "m1" } }],
      rules: [],
    });
    hook.renderMsgs();

    const badge = findNode(getEl("msgs"), (n) => n.classList && n.classList.contains("msg-ttl"));
    assert.ok(badge);
    badge.click();
    await flush(20);

    assert.deepEqual(confirmMsgs, ["Huỷ hẹn xoá?"]);
    const huyCall = fetchCalls.find((c) => c.url.startsWith("/api/auto-delete/huy"));
    assert.deepEqual(huyCall.body, { id: 55, type: "user", thread_id: "u1" });
    assert.ok(fetchCalls.some((c) => c.url.startsWith("/api/auto-delete?type=user&thread_id=u1")));
    assert.equal(findNode(getEl("msgs"), (n) => n.classList && n.classList.contains("msg-ttl")), null);
  });

  it("uses ONE shared setInterval timer (1000ms for <1h, 60000ms for >=1h), removes expired Zalo TTL bubbles, keeps 'đang xoá…' for Ralo job, and stops on toList()", async () => {
    let nowMs = 1700000000000;
    class StepDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    let sseOpts = null;
    const env = loadApp({
      Date: StepDate,
      ZaloSse: {
        createSseRecovery: (o) => { sseOpts = o; return { start() {}, stop() {} }; },
        bindResumeEvents() {},
      },
    });
    await flush();
    const { hook, getEl, intervals } = env;
    hook.S.uid = "me1";
    hook.S.tab = "chats";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };

    const baseIntervalIds = new Set(intervals.keys());

    // 10 messages with < 1h Zalo TTL -> exactly 1 active 1000ms interval
    hook.S.msgs = Array.from({ length: 10 }, (_, i) => ({
      _id: "m" + i,
      _out: true,
      sender_id: "me1",
      _t: nowMs / 1000,
      ttl: 30000,
      kind: "text",
      text: "Tin " + i,
      raw: { msgId: String(100 + i), cliMsgId: String(200 + i) },
    }));
    hook.renderMsgs();

    const active1s = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 1000);
    assert.equal(active1s.length, 1, "10 messages must share a single 1000ms setInterval");

    // Advance past Zalo TTL expiry -> all 10 bubbles are immediately removed (0 .msg rows, 0 'đang xoá…' badges) and timer stops
    nowMs += 31000;
    active1s[0].fn();
    assert.equal(getEl("msgs").querySelectorAll(".msg").length, 0);
    assert.equal(getEl("msgs").querySelectorAll(".msg-ttl-t").length, 0);
    assert.equal(active1s[0].cleared, true, "timer stops once all countdowns reach <= 0");

    // Ralo auto-delete job (ralo_job) still updates to 'đang xoá…' when at <= now and stops timer
    hook.S.msgs = [{
      _id: "m-job",
      _out: true,
      sender_id: "me1",
      _t: nowMs / 1000,
      kind: "text",
      text: "Tin hẹn Ralo",
      raw: { msgId: "150", cliMsgId: "250" },
    }];
    hook.applyThreadAutoDeleteData("user|u1", "user", "u1", {
      jobs: [{ id: 199, type: "user", thread_id: "u1", status: "pending", mode: "auto", at: (nowMs / 1000) + 30, message: { id: "m-job" } }],
      rules: [],
    });
    hook.renderMsgs();
    const activeJob1s = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 1000);
    assert.equal(activeJob1s.length, 1, "Ralo job uses a single 1000ms interval");
    nowMs += 31000;
    activeJob1s[0].fn();
    const jobBadges = getEl("msgs").querySelectorAll(".msg-ttl-t");
    assert.equal(jobBadges.length, 1);
    assert.equal(jobBadges[0].textContent, "đang xoá…");
    assert.equal(activeJob1s[0].cleared, true, "timer stops once Ralo job reaches <= 0");

    // 10 messages with >= 1h TTL -> single 60000ms interval, paused on setTab('settings'), restored on setTab('chats'), cleared on toList()
    hook.S.msgs = Array.from({ length: 10 }, (_, i) => ({
      _id: "h" + i,
      _out: true,
      sender_id: "me1",
      _t: nowMs / 1000,
      ttl: 7200000,
      kind: "text",
      text: "Giờ " + i,
      raw: { msgId: String(300 + i), cliMsgId: String(400 + i) },
    }));
    hook.renderMsgs();
    const active60s = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 60000);
    assert.equal(active60s.length, 1, "expected single 60000ms interval when all >= 1h");

    const paneSettings = getEl("pane-settings");
    const settingsHeadName = env.document.createElement("span");
    settingsHeadName.className = "head-name";
    paneSettings.append(settingsHeadName);
    env.document.body.append(paneSettings);

    hook.setTab("settings");
    assert.equal(active60s[0].cleared, true, "leaving chats tab must pause shared countdown timer");
    hook.setTab("chats");
    const resumed60s = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 60000);
    assert.equal(resumed60s.length, 1, "returning to chats tab restores single 60000ms timer");

    hook.toList();
    assert.equal(resumed60s[0].cleared, true, "leaving thread via toList() must clear shared countdown timer");

    // SSE 'delete' event removes deleted message from S.threadAd.byMsgId and stops timer if none left
    hook.S.tab = "chats";
    hook.S.cur = { id: "u2", type: "user", name: "Bình" };
    hook.S.msgs = [{ _id: "m-sse", _out: true, sender_id: "me1", _t: nowMs / 1000, kind: "text", text: "Xóa qua SSE", raw: { msgId: "m-sse", cliMsgId: "c-sse" } }];
    hook.applyThreadAutoDeleteData("user|u2", "user", "u2", {
      jobs: [{ id: 91, type: "user", thread_id: "u2", status: "pending", mode: "auto", at: (nowMs / 1000) + 120, message_ids: ["m-sse", "c-sse"], message: { id: "m-sse" } }],
      rules: [],
    });
    hook.renderMsgs();
    const sseTimer = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 1000);
    assert.equal(sseTimer.length, 1);
    assert.equal(hook.S.threadAd.byMsgId.has("m-sse"), true);

    hook.connectSse();
    assert.ok(sseOpts && sseOpts.listeners && typeof sseOpts.listeners.delete === "function");
    sseOpts.listeners.delete({ data: JSON.stringify({ thread_type: "user", thread_id: "u2", msg_ids: ["m-sse", "c-sse"] }) });
    assert.equal(hook.S.threadAd.byMsgId.has("m-sse"), false);
    assert.equal(hook.S.threadAd.byMsgId.has("c-sse"), false);
    assert.equal(sseTimer[0].cleared, true, "SSE delete of last expiring message stops countdown timer");
    await flush(20);
  });

  it("openThread fetches GET /api/auto-delete and loadThreadAutoDelete avoids redundant polling within 30s unless forced", async () => {
    let nowMs = 1700000000000;
    class StepDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const env = loadApp({
      Date: StepDate,
      fetch: async (url) => {
        if (url.startsWith("/api/auto-delete")) return { ok: true, status: 200, json: async () => ({ jobs: [], rules: [] }) };
        return undefined;
      },
    });
    await flush();
    const { hook, fetchCalls } = env;
    hook.S.uid = "me1";
    const row = { id: "u9", type: "user", name: "Minh" };

    hook.openThread(row);
    await flush(15);
    const adCalls1 = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete?type=user&thread_id=u9"));
    assert.equal(adCalls1.length, 1);

    // Within 30s without force -> skipped
    nowMs += 10000;
    await hook.loadThreadAutoDelete(row);
    const adCalls2 = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete?type=user&thread_id=u9"));
    assert.equal(adCalls2.length, 1, "must not re-poll within 30s without force");

    // With force: true -> fetches again
    await hook.loadThreadAutoDelete(row, { force: true });
    const adCalls3 = fetchCalls.filter((c) => c.url.startsWith("/api/auto-delete?type=user&thread_id=u9"));
    assert.equal(adCalls3.length, 2);
  });
});

describe("2.5 Req 5: PC is PC, Phone is Phone", () => {
  it("sessionEndText handles client labels, 3003 with/without phone active, stale 3003 gating, and ignores phone-only errors", () => {
    const { hook } = loadApp();
    assert.match(hook.sessionEndText({ client: "web", sync: "auth_failed" }), /^Phiên Web/);
    assert.match(hook.sessionEndText({ client: "pc", sync: "auth_failed" }), /^Phiên PC/);
    assert.match(hook.sessionEndText({ sync: "auth_failed" }), /^Phiên PC\/Web/);
    assert.match(hook.sessionEndText({ client: "pc", ws: { kicked: true, last_close: { code: 3003 } } }), /3003 KICKOUT_BY_WORKER/);
    assert.match(
      hook.sessionEndText({ client: "pc", health: { last_transport_end: { detail: "3003 KICKOUT" } }, sessions: { phone: { logged_in: true } } }),
      /Phiên PC bị Zalo đăng xuất vì tài khoản vừa đăng nhập kiểu Điện thoại/
    );
    assert.equal(hook.sessionEndText({ sessions: { phone: { last_error: "expired" } } }), "");

    // Currently logged in -> always "" even with historical 3003
    assert.equal(hook.sessionEndText({
      login: true,
      client: "pc",
      ws: { last_close: { code: 3003 } },
      health: { last_transport_end: { t: 100, detail: "3003 KICKOUT" } },
      sessions: { pc_web: { logged_in: true, client: "pc" } },
    }), "");

    // Prefers server session_end_notice when non-empty
    assert.equal(hook.sessionEndText({
      login: false,
      client: "web",
      sessions: { pc_web: { logged_in: false, client: "web", session_end_notice: "Thông báo kết thúc từ máy chủ." } },
    }), "Thông báo kết thúc từ máy chủ.");

    // Gating stale 3003: local_logout, session_rejected, and last_login.t > last_transport_end.t
    assert.match(hook.sessionEndText({
      login: false,
      client: "pc",
      health: {
        last_session_end: { t: 200, detail: "local_logout" },
        last_transport_end: { t: 100, detail: "3003 KICKOUT" },
      },
    }), /^Bạn đã đăng xuất phiên pc trước đó/);
    assert.match(hook.sessionEndText({
      login: false,
      client: "web",
      health: {
        last_session_end: { t: 200, detail: "session_rejected" },
        last_transport_end: { t: 100, detail: "3003 KICKOUT" },
      },
    }), /^Phiên Web đã hết hạn hoặc bị Zalo từ chối/);
    assert.equal(hook.sessionEndText({
      login: false,
      client: "pc",
      health: {
        last_login: { t: 200 },
        last_transport_end: { t: 100, detail: "3003 KICKOUT" },
      },
    }), "");
  });

  it("renderSessionBadges, accountMobileStatusPill & setAccount prioritize expired/pending Phone, never leak Phiên PC/Web to Phone, and avoid duplicate text", async () => {
    const st = {
      login: true,
      uid: "u1",
      phonenum: "0900000001",
      client: "pc",
      sync: "running",
      ctrl: "running",
      ws: { state: "connected", active: true },
      sessions: {
        pc_web: { logged_in: true, client: "pc", uid: "u1", phonenum: "0900000001" },
        // Real backend shape keeps logged_in: true alongside expired_code: 2048
        phone: { logged_in: true, expired_code: 2048, last_error: "session_rejected" },
      },
    };
    const env = loadApp({
      fetch: async (url) => (url.startsWith("/api/status") ? { ok: true, status: 200, json: async () => st } : undefined),
    });
    const { hook, getEl } = env;
    hook.renderSessionBadges(st);
    assert.equal(getEl("session-badge-pc").textContent, "PC: Đang nối");
    assert.equal(getEl("session-badge-pc").className, "sbadge ok");
    assert.equal(getEl("session-badge-phone").textContent, "Điện thoại: Hết hạn");
    assert.equal(getEl("session-badge-phone").className, "sbadge bad");
    assert.equal(getEl("session-badge-phone").title, "Phiên Điện thoại bị Zalo từ chối. Hãy đăng nhập lại kiểu Điện thoại.");
    assert.equal(getEl("session-badge-phone").title.includes("Phiên PC/Web"), false);

    // accountMobileStatusPill prioritizes expired and pending_otp over logged_in
    const mobExpPill = hook.accountMobileStatusPill({ mode: "mobile", mobile: { logged_in: true, expired_code: 2048 } });
    assert.equal(mobExpPill.textContent, "Điện thoại: Hết hạn");
    assert.equal(mobExpPill.className, "pill bad");
    const mobOtpPill = hook.accountMobileStatusPill({ mode: "mobile", mobile: { logged_in: true, pending_otp: true } });
    assert.equal(mobOtpPill.textContent, "Điện thoại: Đang xác minh");
    assert.equal(mobOtpPill.className, "pill warn");

    // phoneErrText never leaks Phiên PC/Web for session_rejected / remote_revoked / expired_reason
    assert.equal(hook.phoneErrText({ last_error: "session_rejected" }), "Phiên Điện thoại bị Zalo từ chối. Hãy đăng nhập lại kiểu Điện thoại.");
    assert.equal(hook.phoneErrText({ last_error: "remote_revoked" }), "Phiên Điện thoại đã bị thu hồi hoặc đăng xuất. Hãy đăng nhập lại kiểu Điện thoại.");
    assert.equal(hook.phoneErrText({ expired_reason: "Phiên mobile hết hạn lúc 10:00", last_error: "session_rejected" }), "Phiên mobile hết hạn lúc 10:00");

    const accEl = await hook.setAccount();
    const accTxt = collectText(accEl);
    assert.ok(accTxt.includes("Phiên PC/Web"));
    assert.ok(accTxt.includes("Phiên Điện thoại"));
    assert.ok(accTxt.includes("Hết hạn"));
    assert.ok(accTxt.includes("Phiên Điện thoại bị Zalo từ chối"));
    assert.equal(accTxt.includes("Phiên PC/Web bị Zalo từ chối"), false);

    // Logged-out PC/Web in setAccount does NOT duplicate "Chưa đăng nhập" text next to pill and renders endNote as notice bad
    const loggedOutEnv = loadApp({
      fetch: async (url) => (url.startsWith("/api/status") ? {
        ok: true,
        status: 200,
        json: async () => ({
          login: false,
          client: "web",
          health: { last_session_end: { detail: "local_logout" }, last_transport_end: { t: 100, detail: "3003 KICKOUT" } },
          sessions: {
            pc_web: { logged_in: false, client: "web", sync_error: "session_rejected" },
            phone: { logged_in: false, last_error: "remote_revoked" },
          },
        }),
      } : undefined),
    });
    const outEl = await loggedOutEnv.hook.setAccount();
    const outTxt = collectText(outEl);
    const kv = findNode(outEl, (n) => n.tagName === "DL");
    const dds = findAll(kv, (n) => n.tagName === "DD");
    const pcDd = dds[0];
    assert.equal(pcDd.children.filter((c) => c.nodeType === 1 && c.classList && c.classList.contains("pill")).length, 1);
    assert.equal(pcDd.children.some((c) => c.nodeType === 3 && String(c.textContent).includes("Chưa đăng nhập")), false, "must not duplicate 'Chưa đăng nhập' text next to pill");
    const badNotice = findNode(outEl, (n) => n.tagName === "P" && n.classList && n.classList.contains("notice") && n.classList.contains("bad"));
    assert.ok(badNotice, "expected notice bad class whenever endNote is shown");
    assert.ok(outTxt.includes("Phiên Điện thoại đã bị thu hồi"));
    assert.equal(outTxt.includes("Phiên PC/Web đã bị thu hồi"), false);

    // renderSessionBadges ignores stale 3003 after local_logout
    loggedOutEnv.hook.renderSessionBadges({
      login: false,
      client: "pc",
      health: { last_session_end: { detail: "local_logout" }, last_transport_end: { t: 100, detail: "3003 KICKOUT" } },
      sessions: { pc_web: { logged_in: false, client: "pc" } },
    });
    assert.equal(loggedOutEnv.getEl("session-badge-pc").textContent, "PC: Chưa đăng nhập");

    hook.renderSessionBadges({
      login: false,
      client: "pc",
      sessions: { pc_web: { logged_in: false, client: "pc", last_error: "session_rejected" } },
    });
    assert.equal(getEl("session-badge-pc").title, "Phiên PC/Web bị Zalo từ chối. Hãy đăng nhập lại.");
  });

  it("30s poll keeps SSE running when PC/Web logs out while Phone session remains logged in, and stops when Phone is expired", async () => {
    let sseStarts = 0;
    let sseStops = 0;
    let st = {
      login: true,
      uid: "u1",
      client: "pc",
      sync: "running",
      ws: { active: true },
      sessions: { pc_web: { logged_in: true }, phone: { logged_in: true } },
    };
    const env = loadApp({
      ZaloSse: {
        createSseRecovery: () => ({ start() { sseStarts++; }, stop() { sseStops++; } }),
        bindResumeEvents() {},
      },
      fetch: async (url) => (url.startsWith("/api/status") ? { ok: true, status: 200, json: async () => st } : undefined),
    });
    const { hook, getEl, intervals } = env;

    await hook.boot();
    await flush(15);
    assert.equal(sseStarts, 1);
    assert.equal(sseStops, 0);

    st = {
      login: false,
      uid: "u1",
      client: "pc",
      ws: { kicked: true, last_close: { code: 3003 } },
      sessions: { pc_web: { logged_in: false }, phone: { logged_in: true } },
    };
    const poll30s = [...intervals.values()].find((it) => it.ms === 30000 && it.fn.constructor.name === "AsyncFunction");
    await poll30s.fn();
    assert.equal(sseStops, 0, "must keep SSE running while phone session is logged in");
    assert.equal(getEl("qr").hidden, true, "must not open #qr while phone session is logged in");

    // When phone session has expired_code (even with logged_in: true), 30s poll stops SSE and opens #qr
    hook.S.status.login = true;
    st = {
      login: false,
      uid: "u1",
      client: "pc",
      sessions: { pc_web: { logged_in: false }, phone: { logged_in: true, expired_code: 2048 } },
    };
    await poll30s.fn();
    assert.equal(sseStops, 1, "must stop SSE when phone session is expired");
    assert.equal(getEl("qr").hidden, false, "must open #qr when phone session is expired");
  });

  it("openQrMobileLogin hides #qr-reason and 30s poll avoids QR overlay when phone session is active", async () => {
    let st = { login: true, uid: "u1", client: "pc", sync: "running", ws: { active: true }, sessions: { pc_web: { logged_in: true }, phone: { logged_in: true } } };
    const env = loadApp({
      fetch: async (url) => (url.startsWith("/api/status") ? { ok: true, status: 200, json: async () => st } : undefined),
    });
    const { hook, getEl, intervals, sandbox } = env;
    sandbox.RaloTimeline = { createLogin: () => ({ render() {}, onLeave() {} }) };

    await hook.boot();
    await flush(15);
    assert.equal(getEl("qr").hidden, true);

    getEl("qr-reason").textContent = "PC kicked";
    getEl("qr-reason").hidden = false;
    hook.openQrMobileLogin();
    assert.equal(getEl("qr-reason").hidden, true);
    assert.equal(getEl("qr-reason").textContent, "");

    // Simulate PC/Web kicked while phone session remains logged in
    getEl("qr").hidden = true;
    st = {
      login: false,
      uid: "u1",
      client: "pc",
      ws: { kicked: true, last_close: { code: 3003 } },
      sessions: { pc_web: { logged_in: false }, phone: { logged_in: true } },
    };
    const poll30s = [...intervals.values()].find((it) => it.ms === 30000 && it.fn.constructor.name === "AsyncFunction");
    await poll30s.fn();
    assert.equal(getEl("qr").hidden, true, "must not pop QR overlay while phone session is logged in");
    assert.match(getEl("toast").textContent, /vừa đăng nhập kiểu Điện thoại/);
  });

  it("ai-settings.js and classic static/app.js avoid generic 'Phiên Ralo'/'Phiên Zalo' ambiguity and reflect sessions accurately", () => {
    assert.ok(aiSettingsJs.includes('"Phiên PC/Web"'));
    assert.equal(aiSettingsJs.includes('"Phiên Zalo"'), false);
    assert.equal(classicJs.includes("Phiên Ralo"), false);
    assert.ok(classicJs.includes("3003 KICKOUT_BY_WORKER"));
    assert.ok(classicJs.includes("local_logout"));
    assert.ok(classicJs.includes("last_login"));
    assert.ok(aiSettingsJs.includes('"Phiên Điện thoại"'));
  });
});
