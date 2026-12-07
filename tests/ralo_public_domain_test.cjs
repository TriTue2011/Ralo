// Kiểm thử ô cài đặt «Tên miền công khai» (ten_mien_cong_khai) cho Ralo qua Cloudflare Tunnel:
// - Chuẩn hoá & validate tên miền (normalizePublicDomain)
// - Tách cửa sổ gọi (openCallWindow / buildCallWindowUrl / signalCallWinClose / postMessage)
// - Xuất hội thoại (buildExportUrl) & gợi ý HTTPS cho thông báo (setNotifyPref)
// - Giao diện setUi() + lưu bền qua /api/settings/appearance + giữ qua Look.set() + đổi tài khoản
// - Hợp đồng tĩnh Rust (store.rs, receive.rs, export_api.rs, account_tests.rs) & tương thích Safari 15
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const lookPath = path.join(ROOT, "static", "zalo", "look.js");
const wallpaperPath = path.join(ROOT, "static", "zalo", "wallpaper.js");
const appPath = path.join(ROOT, "static", "zalo", "app.js");
const storeRsPath = path.join(ROOT, "src", "store.rs");
const receiveRsPath = path.join(ROOT, "src", "rest", "receive.rs");
const exportRsPath = path.join(ROOT, "src", "rest", "export_api.rs");
const accountTestsRsPath = path.join(ROOT, "src", "rest", "account_tests.rs");

const lookSrc = fs.readFileSync(lookPath, "utf8");
const wallpaperSrc = fs.readFileSync(wallpaperPath, "utf8");
const appSrc = fs.readFileSync(appPath, "utf8");

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function normalizeDomainRef(raw) {
  if (typeof raw !== "string") return null;
  const s = raw.trim().toLowerCase();
  if (!s || s.length > 253) return null;
  if (!/^[a-z0-9.-]+$/.test(s)) return null;
  const labels = s.split(".");
  if (labels.length < 2) return null;
  for (const lab of labels) {
    if (!lab || lab.length > 63) return null;
    if (lab[0] === "-" || lab[lab.length - 1] === "-") return null;
  }
  const tld = labels[labels.length - 1];
  const tldOk = /^[a-z]{2,63}$/.test(tld) || (tld.startsWith("xn--") && tld.length >= 6);
  return tldOk ? s : null;
}

function createMockServer(opts = {}) {
  const accounts = {};
  for (const [uid, info] of Object.entries(opts.accounts || {
    "root-111": { login: true, name: "Tài khoản chính" },
    "9100000000000002936": { login: true, name: "Tài khoản phụ" },
  })) {
    accounts[uid] = { uid, login: true, name: uid, ...info };
  }
  const state = {
    defaultUid: opts.defaultUid || "root-111",
    isAdmin: opts.isAdmin !== undefined ? Boolean(opts.isAdmin) : true,
    accounts,
    appearanceByAccount: Object.assign(
      { "root-111": {}, "9100000000000002936": {} },
      structuredClone(opts.appearanceByAccount || {}),
    ),
    fetchCalls: [],
    inFlight: 0,
  };

  function jsonRes(status, data) {
    return {
      ok: status >= 200 && status < 300,
      status,
      json: async () => structuredClone(data),
      text: async () => JSON.stringify(data),
    };
  }

  function resolveScopedAccount(urlObj, method, bodyObj) {
    let selector = urlObj.searchParams.has("account") ? urlObj.searchParams.get("account") : null;
    if (method === "POST" && bodyObj && typeof bodyObj === "object" && !Array.isArray(bodyObj) && "account" in bodyObj) {
      selector = bodyObj.account;
    }
    const uid = selector !== null ? selector : state.defaultUid;
    if (!uid || !Object.prototype.hasOwnProperty.call(state.accounts, uid)) {
      return { err: jsonRes(404, { error: "khong_ro_tai_khoan" }) };
    }
    return { uid, acc: state.accounts[uid] };
  }

  async function handleFetch(rawUrl, init = {}) {
    const urlStr = String(rawUrl);
    const method = String(init.method || "GET").toUpperCase();
    let parsedBody = null;
    if (typeof init.body === "string") {
      try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
    }
    state.fetchCalls.push({ method, url: urlStr, body: parsedBody, keepalive: Boolean(init.keepalive) });
    state.inFlight++;
    try {
      const urlObj = new URL(urlStr, "https://172.16.10.200:8095");
      const pathname = urlObj.pathname;
      if (pathname === "/api/app/status") return jsonRes(200, { logged_in: true, desktop: "" });
      if (pathname === "/api/privacy/status") return jsonRes(200, { enabled: false, unlocked: true });
      if (pathname === "/api/accounts") {
        return jsonRes(200, {
          accounts: Object.values(state.accounts).map((a) => ({
            uid: a.uid, name: a.name, login: Boolean(a.login), default: a.uid === state.defaultUid,
          })),
        });
      }
      const scoped = resolveScopedAccount(urlObj, method, parsedBody);
      if (scoped.err) return scoped.err;
      const { uid, acc } = scoped;
      if (pathname === "/api/status") {
        return jsonRes(200, { login: Boolean(acc.login), uid: acc.uid, state: acc.login ? "ready" : "need_qr" });
      }
      if (!acc.login) return jsonRes(401, { error: "chua_dang_nhap" });
      if (pathname === "/api/settings/appearance") {
        if (method === "GET") {
          return jsonRes(200, { settings: state.appearanceByAccount[uid] || {} });
        }
        if (method === "POST") {
          if (!parsedBody || typeof parsedBody !== "object" || Array.isArray(parsedBody)) {
            return jsonRes(400, { error: "giao_dien_phai_la_object" });
          }
          const clean = Object.assign({}, parsedBody);
          delete clean.account;
          if ("ten_mien_cong_khai" in clean) {
            if (!state.isAdmin) return jsonRes(403, { error: "chi_quan_tri" });
            if (typeof clean.ten_mien_cong_khai !== "string") return jsonRes(400, { error: "ten_mien_khong_hop_le" });
            const trimmed = clean.ten_mien_cong_khai.trim();
            if (!trimmed) {
              clean.ten_mien_cong_khai = "";
            } else {
              const norm = normalizeDomainRef(trimmed);
              if (!norm) return jsonRes(400, { error: "ten_mien_khong_hop_le" });
              clean.ten_mien_cong_khai = norm;
            }
          } else if (state.appearanceByAccount[uid] && state.appearanceByAccount[uid].ten_mien_cong_khai) {
            clean.ten_mien_cong_khai = state.appearanceByAccount[uid].ten_mien_cong_khai;
          }
          state.appearanceByAccount[uid] = clean;
          return jsonRes(200, { ok: true, settings: clean });
        }
      }
      if (pathname === "/api/settings/wallpapers") return jsonRes(200, { settings: { chats: {}, default: null } });
      if (pathname === "/api/settings/theme_sync") return jsonRes(200, { ok: true, enabled: true });
      if (pathname === "/api/contacts") return jsonRes(200, { friends: { rows: [] }, groups: { rows: [] } });
      if (pathname === "/api/calls") return jsonRes(200, { active: null, calls: [] });
      if (pathname === "/api/conversations") return jsonRes(200, { threads: [] });
      if (pathname.startsWith("/api/svc/")) return jsonRes(200, { ok: true, data: {} });
      return jsonRes(404, { error: "khong_tim_thay" });
    } finally {
      state.inFlight--;
    }
  }

  return { state, fetch: handleFetch };
}

function matchSingleSelector(el, sel) {
  if (!el || el.nodeType !== 1) return false;
  let rest = sel.trim();
  if (!rest) return false;
  const tagM = /^[a-zA-Z][a-zA-Z0-9-]*/.exec(rest);
  if (tagM) {
    if (el.tagName !== tagM[0].toUpperCase()) return false;
    rest = rest.slice(tagM[0].length);
  }
  while (rest.length) {
    if (rest[0] === "#") {
      const m = /^#([A-Za-z0-9_-]+)/.exec(rest);
      if (!m || el.id !== m[1]) return false;
      rest = rest.slice(m[0].length);
    } else if (rest[0] === ".") {
      const m = /^\.([A-Za-z0-9_-]+)/.exec(rest);
      if (!m || !el.classList.contains(m[1])) return false;
      rest = rest.slice(m[0].length);
    } else {
      return false;
    }
  }
  return true;
}

function queryIn(root, selector) {
  const parts = selector.trim().split(/\s+/);
  let pool = [root];
  for (const part of parts) {
    const next = [];
    const seen = new Set();
    const walk = (node) => {
      for (const c of node.children || []) {
        if (!c || c.nodeType !== 1) continue;
        if (matchSingleSelector(c, part) && !seen.has(c)) {
          seen.add(c);
          next.push(c);
        }
        walk(c);
      }
    };
    for (const p of pool) walk(p);
    pool = next;
  }
  return pool;
}

function createPageVm({ storage = {}, server, location = {}, isSecureContext = true } = {}) {
  const byId = new Map();
  const winListeners = new Map();
  const docListeners = new Map();
  const openCalls = [];
  let bodyEl = null;
  let rootEl = null;

  function makeStyle() {
    const props = new Map();
    return {
      cssText: "", fontSize: "", left: "", top: "", right: "", width: "", height: "",
      background: "", filter: "", transform: "", fontFamily: "", color: "",
      setProperty(k, v) { props.set(k, String(v)); },
      removeProperty(k) { props.delete(k); },
      getPropertyValue(k) { return props.get(k) || ""; },
    };
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: makeStyle(),
      dataset: {},
      children,
      listeners,
      scrollTop: 0, scrollHeight: 100, clientHeight: 100, scrollWidth: 100, clientWidth: 100,
      scrollLeft: 0, offsetWidth: 100, offsetHeight: 30,
      value: "", checked: false, disabled: false, tabIndex: 0, title: "", parentNode: null,
      get parentElement() { return this.parentNode; },
      get isConnected() {
        let cur = this;
        while (cur) { if (cur === bodyEl || cur === rootEl) return true; cur = cur.parentNode; }
        return false;
      },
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
        forEach(fn) { classes.forEach((c) => fn(c)); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      get innerHTML() { return el._innerHTML || ""; },
      set innerHTML(v) { el._innerHTML = String(v); },
      get textContent() { return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join(""); },
      set textContent(v) { children.length = 0; children.push({ nodeType: 3, textContent: String(v) }); },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; if (s) byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "value") el.value = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) { for (const fn of listeners[e.type] || []) fn.call(el, e); },
      click() { el.dispatchEvent({ type: "click", target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }); },
      _detach(c) {
        if (!c || !c.parentNode) return;
        const idx = c.parentNode.children.indexOf(c);
        if (idx >= 0) c.parentNode.children.splice(idx, 1);
        c.parentNode = null;
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            const items = c.children.splice(0, c.children.length);
            for (const sub of items) { el._detach(sub); sub.parentNode = el; children.push(sub); }
          } else if (c.nodeType) {
            el._detach(c); c.parentNode = el; children.push(c);
          } else {
            children.push({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          if (c.nodeType) { el._detach(c); c.parentNode = el; children.unshift(c); }
          else children.unshift({ nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(newNode, refNode) {
        el._detach(newNode); newNode.parentNode = el;
        const idx = refNode ? children.indexOf(refNode) : -1;
        if (idx >= 0) children.splice(idx, 0, newNode); else children.push(newNode);
        return newNode;
      },
      replaceChildren(...cs) {
        for (const c of children) if (c && c.parentNode === el) c.parentNode = null;
        children.length = 0; el.append(...cs);
      },
      replaceWith(next) {
        if (!el.parentNode) return;
        const p = el.parentNode; const idx = p.children.indexOf(el);
        if (idx >= 0 && next && next.nodeType) { p._detach(next); next.parentNode = p; p.children.splice(idx, 1, next); el.parentNode = null; }
      },
      after() {},
      remove() { el._detach(el); if (el.id && byId.get(el.id) === el) byId.delete(el.id); },
      focus() {}, blur() {},
      closest(sel) { let cur = el; while (cur) { if (matchSingleSelector(cur, sel)) return cur; cur = cur.parentNode; } return null; },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
      getContext() { return { measureText: () => ({ width: 10 }) }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) { return queryIn(el, sel); },
    };
    if (id) byId.set(id, el);
    return el;
  }

  rootEl = makeEl("", "html");
  bodyEl = makeEl("", "body");
  rootEl.append(bodyEl);
  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    makeEl(id, "div");
  }

  const appEl = byId.get("app");
  appEl.className = "app";
  const paneChat = byId.get("pane-chat");
  paneChat.className = "pane";
  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const cinputEl = makeEl("", "div");
  cinputEl.className = "cinput";
  paneChat.append(chatHead, byId.get("msgs"), byId.get("composer"));
  byId.get("composer").append(cinputEl);
  byId.get("mainpane").append(byId.get("pane-empty"), paneChat);
  const qWrap = makeEl("", "div");
  qWrap.append(byId.get("q"));
  byId.get("listcol").append(qWrap, byId.get("chips"), byId.get("list"), byId.get("list-foot"));
  appEl.append(byId.get("rail"), byId.get("listcol"), byId.get("mainpane"), byId.get("info"), byId.get("qr"));
  bodyEl.append(appEl);

  let hooks = null;
  const docObj = {
    readyState: "complete", visibilityState: "visible", hidden: false,
    documentElement: rootEl, body: bodyEl, activeElement: { tagName: "BODY" }, title: "Ralo",
    getElementById: (id) => byId.get(id) || queryIn(bodyEl, "#" + id)[0] || null,
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
    createDocumentFragment: () => makeEl("", "#fragment"),
    querySelector(sel) {
      if (sel === "#pane-chat .head") return chatHead;
      if (sel === ".cinput") return cinputEl;
      if (sel === "#pane-settings .head-name") return makeEl("", "div");
      return queryIn(rootEl, sel)[0] || null;
    },
    querySelectorAll(sel) { return queryIn(rootEl, sel); },
    addEventListener(t, fn) { docListeners.set(t, [...(docListeners.get(t) || []), fn]); },
    removeEventListener(t, fn) { docListeners.set(t, (docListeners.get(t) || []).filter((f) => f !== fn)); },
    dispatchEvent(e) { for (const fn of docListeners.get(e.type) || []) fn.call(docObj, e); },
  };

  const loc = Object.assign({
    origin: "https://172.16.10.200:8095",
    host: "172.16.10.200:8095",
    pathname: "/",
    href: "https://172.16.10.200:8095/",
    search: "",
    hash: "",
  }, location);

  const ctx = {
    window: null, self: null, globalThis: null,
    innerWidth: 1440, innerHeight: 900,
    isSecureContext,
    location: loc,
    history: { replaceState() {} },
    navigator: {},
    Notification: { permission: "default", requestPermission: async () => "granted" },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    getComputedStyle: () => ({ display: "block" }),
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    localStorage: {
      getItem(k) { return Object.prototype.hasOwnProperty.call(storage, k) ? storage[k] : null; },
      setItem(k, v) { storage[k] = String(v); },
      removeItem(k) { delete storage[k]; },
    },
    fetch: server.fetch,
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: class { constructor() { this.fields = []; } append(k, v, n) { this.fields.push([k, v, n]); } },
    URLSearchParams,
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || loc.origin || "http://127.0.0.1:8080"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL() {},
    }),
    CSS: { escape: (x) => String(x) },
    setTimeout, clearTimeout, setInterval: () => 1, clearInterval() {},
    open: (url, name, features) => {
      const sent = [];
      const popup = {
        url, name, features, closed: false, focusCount: 0, sent,
        focus() { this.focusCount += 1; },
        close() { this.closed = true; },
        postMessage(payload, targetOrigin) { sent.push({ payload, targetOrigin }); },
      };
      openCalls.push({ url, name, features, popup });
      return popup;
    },
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: docObj,
    addEventListener(t, fn) { winListeners.set(t, [...(winListeners.get(t) || []), fn]); },
    removeEventListener(t, fn) { winListeners.set(t, (winListeners.get(t) || []).filter((f) => f !== fn)); },
    dispatchEvent(e) { for (const fn of winListeners.get(e.type) || []) fn.call(ctx, e); },
    console, Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx; ctx.self = ctx; ctx.globalThis = ctx;

  vm.createContext(ctx);
  vm.runInContext(lookSrc, ctx, { filename: lookPath });
  vm.runInContext(wallpaperSrc, ctx, { filename: wallpaperPath });
  vm.runInContext(appSrc, ctx, { filename: appPath });

  async function ready() {
    for (let i = 0; i < 60; i++) {
      await sleep(5);
      if (server.state.inFlight === 0) {
        await sleep(5);
        if (server.state.inFlight === 0) return;
      }
    }
  }

  return { ctx, Look: ctx.Look, hooks, openCalls, byId, document: docObj, ready };
}

test("1. normalizePublicDomain chấp nhận miền hợp lệ, chuẩn hoá chữ thường/trim, và chặn đầu vào lạ", async () => {
  const server = createMockServer();
  const page = createPageVm({ server });
  await page.ready();
  const { normalizePublicDomain } = page.hooks;

  assert.equal(normalizePublicDomain("  Ralo.Home-Labs.IO.VN "), "ralo.home-labs.io.vn");
  assert.equal(normalizePublicDomain("sub.domain.co.uk"), "sub.domain.co.uk");
  assert.equal(normalizePublicDomain("xn--bcher-kva.example"), "xn--bcher-kva.example");
  assert.equal(normalizePublicDomain("a1-b2.my-host.vn"), "a1-b2.my-host.vn");
  assert.equal(normalizePublicDomain(""), "");
  assert.equal(normalizePublicDomain("   "), "");

  const badInputs = [
    "http://ralo.home-labs.io.vn",
    "https://ralo.home-labs.io.vn",
    "javascript:alert(1)",
    "ralo.home-labs.io.vn/call",
    "ralo.home-labs.io.vn:8095",
    "ralo.home-labs.io.vn?a=1",
    "ralo.home-labs.io.vn#frag",
    "user@ralo.home-labs.io.vn",
    "172.16.10.200",
    "127.0.0.1",
    "localhost",
    "-bad.example.com",
    "bad-.example.com",
    "a..b.com",
    "a b.com",
    "<script>.com",
    "a".repeat(250) + ".com",
    "a".repeat(64) + ".com",
    null,
    123,
    {},
  ];
  for (const bad of badInputs) {
    assert.equal(normalizePublicDomain(bad), "", `phải từ chối đầu vào: ${String(bad)}`);
  }
});

test("2. openCallWindow & buildCallWindowUrl: có ten_mien_cong_khai dùng https://<miền>/call; rỗng giữ đường tương đối; giữ nguyên Ingress & macOS", async () => {
  const server = createMockServer({
    appearanceByAccount: { "root-111": { ten_mien_cong_khai: "ralo.home-labs.io.vn" } },
  });
  const page = createPageVm({ server });
  await page.ready();

  assert.equal(page.hooks.getPublicDomain(), "ralo.home-labs.io.vn");
  assert.equal(page.hooks.publicOrigin(), "https://ralo.home-labs.io.vn");

  const win1 = page.hooks.openCallWindow("root-111");
  assert.equal(page.openCalls.length, 1);
  assert.equal(page.openCalls[0].url, "https://ralo.home-labs.io.vn/call?account=root-111");

  // Đóng cửa sổ gọi: gửi postMessage tới cả callWinOrigin() và publicOrigin(), không dùng "*"
  page.hooks.closeCallWindow();
  assert.equal(win1.sent.length, 2);
  assert.deepEqual(
    win1.sent.map((m) => m.targetOrigin),
    ["https://172.16.10.200:8095", "https://ralo.home-labs.io.vn"],
  );
  for (const m of win1.sent) assert.notEqual(m.targetOrigin, "*");

  // Nhận postMessage từ publicOrigin được chấp nhận; từ origin lạ bị bỏ qua
  const win2 = page.hooks.openCallWindow("root-111");
  assert.ok(page.hooks.callWinOpen());
  page.ctx.dispatchEvent({ type: "message", origin: "https://evil.example", data: { type: "ralo_callwin_closed", account: "root-111" } });
  assert.equal(page.hooks.callWinOpen(), true, "origin lạ không được đóng trạng thái callWin");
  page.ctx.dispatchEvent({ type: "message", origin: "https://ralo.home-labs.io.vn", data: { type: "ralo_callwin_closed", account: "root-111" } });
  assert.equal(page.hooks.callWinOpen(), false, "origin công khai hợp lệ phải đồng bộ đóng callWin");
  assert.ok(win2);

  // Không có account => không gắn ?account=
  page.hooks.S.uid = "";
  page.hooks.S.calls.active = null;
  assert.equal(page.hooks.buildCallWindowUrl(), "https://ralo.home-labs.io.vn/call");
  page.hooks.S.uid = "root-111";

  // HA Ingress: luôn giữ prefix ingress, không chèn domain công khai
  page.ctx.__zIng = "/api/hassio_ingress/tok12345";
  assert.equal(page.hooks.buildCallWindowUrl("root-111"), "/api/hassio_ingress/tok12345/call?account=root-111");
  page.ctx.__zIng = "";

  // macOS desktop: giữ đường tương đối nội bộ
  page.hooks.S.desktop = "macos";
  assert.equal(page.hooks.buildCallWindowUrl("root-111"), "/call?account=root-111");
  page.hooks.S.desktop = "";

  // Khi để trống ten_mien_cong_khai => giữ nguyên URL tương đối như cũ
  page.hooks.S.publicDomain = "";
  page.hooks.S.callWin = null;
  page.hooks.openCallWindow("root-111");
  assert.equal(page.openCalls[page.openCalls.length - 1].url, "/call?account=root-111");
});

test("3. buildExportUrl & setNotifyPref ưu tiên https://<ten_mien_cong_khai> và fallback về origin/host đang mở khi rỗng", async () => {
  const server = createMockServer({
    appearanceByAccount: { "root-111": { ten_mien_cong_khai: "ralo.home-labs.io.vn" } },
  });
  const page = createPageVm({
    server,
    isSecureContext: false,
    location: {
      origin: "http://172.16.10.200:8095",
      host: "172.16.10.200:8095",
      pathname: "/",
      search: "?account=root-111",
      hash: "#/user/peer1",
      href: "http://172.16.10.200:8095/?account=root-111#/user/peer1",
    },
  });
  await page.ready();

  // buildExportUrl khi có tên miền công khai
  const exportWithPub = page.hooks.buildExportUrl({ type: "user", id: "peer1" }, { format: "html" });
  const parsedPub = new URL(exportWithPub, "http://172.16.10.200:8095");
  assert.equal(parsedPub.searchParams.get("origin"), "https://ralo.home-labs.io.vn");

  // setNotifyPref khi isSecureContext=false và có tên miền công khai
  const okWithPub = await page.hooks.setNotifyPref(true);
  assert.equal(okWithPub, false);
  const toastWithPub = page.byId.get("toast").textContent;
  assert.ok(toastWithPub.includes("https://ralo.home-labs.io.vn/?account=root-111#/user/peer1"), toastWithPub);
  assert.ok(!toastWithPub.includes("172.16.10.200"), toastWithPub);

  // Xoá tên miền công khai => giữ origin/host đang mở như cũ
  page.hooks.S.publicDomain = "";
  const exportFallback = page.hooks.buildExportUrl({ type: "user", id: "peer1" }, { format: "html" });
  const parsedFallback = new URL(exportFallback, "http://172.16.10.200:8095");
  assert.equal(parsedFallback.searchParams.get("origin"), "http://172.16.10.200:8095");

  await page.hooks.setNotifyPref(true);
  const toastFallback = page.byId.get("toast").textContent;
  assert.ok(toastFallback.includes("https://172.16.10.200:8095/?account=root-111#/user/peer1"), toastFallback);
});

test("4. Giao diện setUi(), validate, lưu bền qua tải lại trang, giữ qua Look.set(), xoá rỗng, chặn non-admin và đổi tài khoản", async () => {
  const storage = {};
  const server = createMockServer({ defaultUid: "root-111" });
  const vm1 = createPageVm({ storage, server });
  await vm1.ready();

  const uiSec = await vm1.hooks.setUi();
  const domIn = uiSec.querySelector("#set-public-domain");
  const domSave = uiSec.querySelector("#set-public-domain-save");
  const domErr = uiSec.querySelector("#set-public-domain-err");
  assert.ok(domIn && domSave && domErr, "setUi() phải hiển thị đủ input, nút Lưu và vùng lỗi");
  assert.equal(domIn.getAttribute("placeholder"), "ralo.home-labs.io.vn");
  assert.ok(uiSec.textContent.includes("dùng khi truy cập qua tên miền/Tunnel; để trống = dùng địa chỉ đang mở") || uiSec.textContent.includes("Dùng khi truy cập qua tên miền/Tunnel; để trống = dùng địa chỉ đang mở"));

  // Nhập sai định dạng => hiện lỗi ngay, không gửi POST
  server.state.fetchCalls.length = 0;
  domIn.value = "https://ralo.home-labs.io.vn/bad";
  domSave.click();
  await sleep(20);
  assert.equal(domErr.hidden, false);
  assert.ok(domErr.textContent.includes("Tên miền không hợp lệ"));
  assert.equal(server.state.fetchCalls.filter((c) => c.method === "POST").length, 0);

  // Nhập hợp lệ (kèm khoảng trắng + chữ hoa) => POST và chuẩn hoá
  domIn.value = "  Ralo.Home-Labs.IO.VN ";
  domSave.click();
  await vm1.ready();
  assert.equal(domErr.hidden, true);
  assert.equal(domIn.value, "ralo.home-labs.io.vn");
  assert.equal(vm1.hooks.getPublicDomain(), "ralo.home-labs.io.vn");
  assert.equal(server.state.appearanceByAccount["root-111"].ten_mien_cong_khai, "ralo.home-labs.io.vn");

  // Đổi theme qua Look.set() => ten_mien_cong_khai vẫn được giữ
  vm1.Look.set({ theme: "dark" });
  await sleep(250);
  await vm1.ready();
  assert.equal(server.state.appearanceByAccount["root-111"].theme, "dark");
  assert.equal(server.state.appearanceByAccount["root-111"].ten_mien_cong_khai, "ralo.home-labs.io.vn");

  // Tải lại trang (VM mới) => nạp lại ten_mien_cong_khai từ /api/settings/appearance
  const vm2 = createPageVm({ storage, server });
  await vm2.ready();
  assert.equal(vm2.hooks.getPublicDomain(), "ralo.home-labs.io.vn");
  const uiSec2 = await vm2.hooks.setUi();
  assert.equal(uiSec2.querySelector("#set-public-domain").value, "ralo.home-labs.io.vn");

  // Non-admin bị server trả 403 chi_quan_tri => không làm đổi S.publicDomain hiện tại
  server.state.isAdmin = false;
  const uiErrRes = await vm2.hooks.savePublicDomain("other.example.com");
  assert.equal(uiErrRes.ok, false);
  assert.equal(uiErrRes.error, "chi_quan_tri");
  assert.equal(vm2.hooks.getPublicDomain(), "ralo.home-labs.io.vn");
  server.state.isAdmin = true;

  // Xoá rỗng => lưu "" và trả openCallWindow về URL tương đối
  const uiSec3 = await vm2.hooks.setUi();
  const domIn3 = uiSec3.querySelector("#set-public-domain");
  const domSave3 = uiSec3.querySelector("#set-public-domain-save");
  domIn3.value = "   ";
  domSave3.click();
  await vm2.ready();
  assert.equal(domIn3.value, "");
  assert.equal(vm2.hooks.getPublicDomain(), "");
  assert.equal(server.state.appearanceByAccount["root-111"].ten_mien_cong_khai, "");
  assert.equal(vm2.hooks.buildCallWindowUrl("root-111"), "/call?account=root-111");

  // Đổi tài khoản sang tài khoản phụ chưa cấu hình => reset S.publicDomain về ""
  await vm2.hooks.savePublicDomain("ralo.home-labs.io.vn");
  assert.equal(vm2.hooks.getPublicDomain(), "ralo.home-labs.io.vn");
  server.state.defaultUid = "9100000000000002936";
  vm2.hooks.S.uid = "";
  await vm2.hooks.boot();
  await vm2.ready();
  assert.equal(vm2.hooks.getPublicDomain(), "");
});

test("5. Hợp đồng tĩnh Rust và tương thích Safari 15 cho mã mới", () => {
  const storeRs = fs.readFileSync(storeRsPath, "utf8");
  const receiveRs = fs.readFileSync(receiveRsPath, "utf8");
  const exportRs = fs.readFileSync(exportRsPath, "utf8");
  const accountTestsRs = fs.readFileSync(accountTestsRsPath, "utf8");

  assert.match(storeRs, /pub fn normalize_public_domain\(/);
  assert.match(storeRs, /pub fn public_domain\(/);
  assert.match(storeRs, /"ten_mien_cong_khai"/);
  assert.match(storeRs, /"ten_mien_khong_hop_le"/);

  assert.match(receiveRs, /"ten_mien_cong_khai"/);
  assert.match(receiveRs, /"chi_quan_tri"/);
  assert.match(receiveRs, /remove\s*\(\s*"account"\s*\)/);

  assert.match(exportRs, /fn download_base_with_public_domain\(/);
  assert.match(exportRs, /public_domain_overrides_lan_host_and_ingress_in_export/);

  assert.match(accountTestsRs, /public_domain_saved_validated_cleared_and_requires_auth/);

  // Kiểm tra không dùng API hậu Safari 15 trong các hàm mới thêm ở app.js
  const startIdx = appSrc.indexOf("function normalizePublicDomain(");
  const endIdx = appSrc.indexOf("function syncAppearance(");
  assert.ok(startIdx > 0 && endIdx > startIdx);
  const newHelpers = appSrc.slice(startIdx, endIdx);
  for (const forbidden of [".at(", "Object.hasOwn", "structuredClone", "findLast", "toSorted", "crypto.randomUUID"]) {
    assert.equal(newHelpers.includes(forbidden), false, `Không được dùng API hậu Safari 15: ${forbidden}`);
  }
});
