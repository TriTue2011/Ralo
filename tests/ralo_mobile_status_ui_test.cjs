"use strict";

const { describe, it } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const errorsJs = read("static/zalo/errors.js");
const aiSettingsJs = read("static/zalo/ai-settings.js");
const appJs = read("static/zalo/app.js");
const legacyAppJs = read("static/app.js");

const flush = async (ticks = 12) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function collectText(node) {
  if (!node) return "";
  if (node.nodeType === 3) return String(node.textContent || "");
  if (typeof node.textContent === "string" && (!node.children || node.children.length === 0)) {
    return node.textContent;
  }
  return (node.children || []).map(collectText).join("");
}

function createZaloVm(options = {}) {
  const byId = new Map();
  const railButtons = [];
  const intervals = [];
  const fetchCalls = [];

  function matchesCompound(el, comp) {
    if (!el || el.nodeType !== 1 || !comp) return false;
    let rest = comp;
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    while (rest.length > 0) {
      if (rest[0] === "#") {
        const m = rest.match(/^#([a-zA-Z0-9_-]+)/);
        if (!m || el.id !== m[1]) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === ".") {
        const m = rest.match(/^\.([a-zA-Z0-9_-]+)/);
        if (!m || !el.classList.contains(m[1])) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === "[") {
        const m = rest.match(/^\[([a-zA-Z0-9_-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/);
        if (!m) return false;
        const attr = m[1];
        const expected = m[2] !== undefined ? m[2] : (m[3] !== undefined ? m[3] : m[4]);
        if (expected !== undefined) {
          if (el.getAttribute(attr) !== expected) return false;
        } else if (!el.hasAttribute(attr)) {
          return false;
        }
        rest = rest.slice(m[0].length);
      } else {
        return false;
      }
    }
    return true;
  }

  function matchesSelector(el, sel) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    const groups = String(sel).split(",").map((s) => s.trim()).filter(Boolean);
    for (const grp of groups) {
      const parts = grp.split(/\s+/).filter(Boolean);
      if (!parts.length) continue;
      if (!matchesCompound(el, parts[parts.length - 1])) continue;
      let idx = parts.length - 2;
      let cur = el.parentElement;
      while (idx >= 0 && cur) {
        if (matchesCompound(cur, parts[idx])) idx--;
        cur = cur.parentElement;
      }
      if (idx < 0) return true;
    }
    return false;
  }

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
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
      title: "",
      value: "",
      type: "",
      files: [],
      checked: false,
      disabled: false,
      isConnected: true,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
          return classes.has(x);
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
      set innerHTML(v) { el._innerHTML = String(v); },
      get innerHTML() { return el._innerHTML || ""; },
      get firstChild() { return children[0] || null; },
      get textContent() {
        return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        children.push({ nodeType: 3, textContent: String(v) });
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "value") el.value = s;
        if (k === "type") el.type = s;
        if (k === "title") el.title = s;
        if (k === "data-tab") el.dataset.tab = s;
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
        const ev = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, e);
        if (ev.type === "click" && typeof el.onclick === "function") el.onclick(ev);
        for (const fn of listeners[ev.type] || []) fn.call(el, ev);
      },
      click() { el.dispatchEvent({ type: "click" }); },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            for (const fc of c.children) {
              if (fc && fc.nodeType) { fc.parentElement = el; fc.parentNode = el; }
              if (fc && fc.id) byId.set(fc.id, fc);
              children.push(fc);
            }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            if (c.id) byId.set(c.id, c);
            children.push(c);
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
          if (c.nodeType) { c.parentElement = el; c.parentNode = el; }
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      remove() {
        if (el.id && byId.get(el.id) === el) byId.delete(el.id);
        const p = el.parentNode;
        if (p && Array.isArray(p.children)) {
          const idx = p.children.indexOf(el);
          if (idx >= 0) p.children.splice(idx, 1);
        }
      },
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchesSelector(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (id) attrs.id = id;
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "session-badge-pc", "session-badge-phone",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const node = makeEl(id);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("toast").hidden = true;

  for (const tab of ["chats", "contacts", "calls", "watch", "services", "timeline"]) {
    const btn = makeEl("", "button");
    btn.className = "rail-btn";
    btn.setAttribute("data-tab", tab);
    byId.get("rail").append(btn);
    railButtons.push(btn);
  }

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const settingsHeadName = makeEl("", "div");
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");

  function docQueryAll(sel) {
    if (sel === ".rail-btn[data-tab]") return railButtons;
    const seen = new Set();
    const out = [];
    const visit = (n) => {
      if (!n || n.nodeType !== 1 || seen.has(n)) return;
      seen.add(n);
      if (matchesSelector(n, sel)) out.push(n);
      for (const c of n.children || []) visit(c);
    };
    visit(bodyEl);
    for (const n of byId.values()) visit(n);
    return out;
  }

  const safeSetTimeout = (fn, ms) => {
    const t = setTimeout(fn, ms);
    if (t && typeof t.unref === "function") t.unref();
    return t;
  };

  let hooks = null;
  const ctx = {
    window: null,
    self: null,
    location: { pathname: "/", href: "http://localhost/", hash: "", search: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    localStorage: { getItem: () => null, setItem() {} },
    confirm: () => true,
    ZaloSse: options.ZaloSse || {
      createSseRecovery: () => ({ start() {}, stop() {} }),
      bindResumeEvents() {},
    },
    RaloTimeline: options.RaloTimeline || {
      createLogin: () => ({ render() {}, onLeave() {} }),
      reset() {},
    },
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      const cleanUrl = urlStr.split("?")[0];
      fetchCalls.push({ url: urlStr, cleanUrl, method: (init && init.method) || "GET" });
      if (typeof options.fetchHandler === "function") {
        const custom = await options.fetchHandler(cleanUrl, init, urlStr);
        if (custom !== undefined) {
          return {
            ok: true,
            status: 200,
            headers: { get: () => "application/json" },
            json: async () => custom,
            text: async () => JSON.stringify(custom),
          };
        }
      }
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ ok: true }),
        text: async () => '{"ok":true}',
      };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    URL,
    URLSearchParams,
    setTimeout: safeSetTimeout,
    clearTimeout,
    setInterval: (fn, ms) => { intervals.push({ fn, ms }); return intervals.length; },
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: {
      hidden: false,
      documentElement: rootEl,
      body: bodyEl,
      activeElement: { tagName: "BODY" },
      title: "Ralo",
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      createDocumentFragment: () => makeEl("", "#fragment"),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return chatHead;
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return settingsHeadName;
        if (sel === "#pane-services .head-name") return byId.get("svc-title");
        return docQueryAll(sel)[0] || null;
      },
      querySelectorAll: docQueryAll,
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    console,
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsJs, ctx, { filename: "static/zalo/errors.js" });
  vm.runInContext(aiSettingsJs, ctx, { filename: "static/zalo/ai-settings.js" });
  vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });

  return { hooks, byId, bodyEl, intervals, fetchCalls, ctx, collectText };
}

function createLegacyVm(statusPayload) {
  const byId = new Map();
  const makeEl = (id, tag = "div") => ({
    id,
    tagName: tag.toUpperCase(),
    textContent: "",
    innerHTML: "",
    hidden: false,
    disabled: false,
    value: "",
    className: "",
    style: {},
    dataset: {},
    children: [],
    classList: { add() {}, remove() {}, toggle() {}, contains: () => false },
    setAttribute() {},
    getAttribute: () => null,
    addEventListener() {},
    replaceChildren() {},
    append() {},
    querySelector: () => null,
    querySelectorAll: () => [],
  });
  for (const id of [
    "view-loading", "view-login", "view-main", "loading-text",
    "who", "sync-note", "app-version", "engine-note", "qr-status",
    "contacts-error", "contacts-error-text", "contacts-list", "contacts-meta",
    "btn-reload", "q", "chat-panel", "btn-call", "btn-video",
  ]) {
    byId.set(id, makeEl(id));
  }
  byId.get("view-main").style.display = "none";
  byId.get("view-loading").style.display = "";

  const ctx = {
    window: null,
    self: null,
    location: { pathname: "/", href: "http://localhost/", search: "", hash: "" },
    navigator: {},
    localStorage: { getItem: () => null, setItem() {} },
    fetch: async (url) => {
      const u = String(url).split("?")[0];
      if (u === "/api/status") return { ok: true, status: 200, json: async () => statusPayload };
      if (u === "/api/app/status") return { ok: true, status: 200, json: async () => ({ desktop: "" }) };
      if (u === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: [], groups: [] }) };
      return { ok: true, status: 200, json: async () => ({}) };
    },
    setTimeout: (fn, ms) => { const t = setTimeout(fn, ms); if (t.unref) t.unref(); return t; },
    clearTimeout,
    setInterval: () => 1,
    clearInterval() {},
    document: {
      hidden: false,
      getElementById: (id) => {
        if (!byId.has(id)) byId.set(id, makeEl(id));
        return byId.get(id);
      },
      createElement: (tag) => makeEl("", tag),
      querySelector: () => makeEl(""),
      querySelectorAll: () => [],
      addEventListener() {},
    },
    addEventListener() {},
    console,
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(legacyAppJs, ctx, { filename: "static/app.js" });
  return { ctx, byId };
}

describe("Mobile status UI (static/zalo/app.js, ai-settings.js, static/app.js)", () => {
  it("renderSessionBadges shows 'Điện thoại: Đã kết nối' when connected, 'Đã đăng nhập' when disconnected, and preserves PC/Web badges", () => {
    const env = createZaloVm();
    const { hooks, byId } = env;

    // Mobile connected: true -> "Điện thoại: Đã kết nối", PC badge hidden
    hooks.renderSessionBadges({
      session_mode: "mobile",
      login: true,
      sessions: {
        pc_web: { logged_in: false, client: "pc" },
        phone: { logged_in: true, connected: true, uid: "100" },
      },
    });
    assert.equal(byId.get("session-badge-pc").hidden, true);
    assert.equal(byId.get("session-badge-phone").hidden, false);
    assert.equal(byId.get("session-badge-phone").textContent, "Điện thoại: Đã kết nối");
    assert.equal(byId.get("session-badge-phone").title, "Phiên Điện thoại đã kết nối");
    assert.equal(byId.get("session-badge-phone").className, "sbadge ok");

    // Mobile connected: false -> "Điện thoại: Đã đăng nhập"
    hooks.renderSessionBadges({
      session_mode: "mobile",
      login: true,
      sessions: {
        pc_web: { logged_in: false },
        phone: { logged_in: true, connected: false, uid: "100" },
      },
    });
    assert.equal(byId.get("session-badge-phone").textContent, "Điện thoại: Đã đăng nhập");
    assert.equal(byId.get("session-badge-phone").title, "Phiên Điện thoại đã đăng nhập");

    // PC mode still shows "PC: Đang nối" and hides phone badge
    hooks.renderSessionBadges({
      session_mode: "pc",
      login: true,
      client: "pc",
      sync: "running",
      ws: { active: true, state: "connected" },
      sessions: {
        pc_web: { logged_in: true, client: "pc" },
        phone: { logged_in: false },
      },
    });
    assert.equal(byId.get("session-badge-pc").hidden, false);
    assert.equal(byId.get("session-badge-pc").textContent, "PC: Đang nối");
    assert.equal(byId.get("session-badge-phone").hidden, true);

    // Web mode still shows "Web: Đang nối" and hides phone badge
    hooks.renderSessionBadges({
      session_mode: "web",
      login: true,
      client: "web",
      sync: "running",
      ws: { active: true, state: "connected" },
      sessions: {
        pc_web: { logged_in: true, client: "web" },
        phone: { logged_in: false },
      },
    });
    assert.equal(byId.get("session-badge-pc").textContent, "Web: Đang nối");
    assert.equal(byId.get("session-badge-phone").hidden, true);
  });

  it("sessionEndText never returns PC session_rejected/3003 text in mobile mode, and returns phone error when expired", () => {
    const { hooks } = createZaloVm();

    // Mobile mode active with historical PC 3003 / auth_failed -> returns ""
    assert.equal(hooks.sessionEndText({
      session_mode: "mobile",
      login: true,
      sync: "auth_failed",
      ctrl: "kicked_out",
      ws: { kicked: true, last_close: { code: 3003 } },
      health: {
        last_session_end: { detail: "session_rejected" },
        last_transport_end: { t: 100, detail: "3003 KICKOUT" },
      },
      sessions: {
        pc_web: { logged_in: false, client: "pc", session_end_notice: "Phiên PC đã hết hạn." },
        phone: { logged_in: true, connected: true, uid: "100" },
      },
    }), "");

    // Mobile mode with session_notice -> returns session_notice
    assert.equal(hooks.sessionEndText({
      session_mode: "mobile",
      session_notice: "Thông báo phiên Điện thoại",
      sessions: { phone: { logged_in: true } },
    }), "Thông báo phiên Điện thoại");

    // Mobile mode expired -> returns phone error text
    const expText = hooks.sessionEndText({
      session_mode: "mobile",
      login: false,
      sessions: {
        pc_web: { logged_in: false, client: "pc" },
        phone: { logged_in: true, expired_code: 2048, last_error: "session_rejected" },
      },
    });
    assert.match(expText, /Phiên Điện thoại bị Zalo từ chối/);
    assert.equal(expText.includes("Phiên PC/Web"), false);
  });

  it("setAccount in mobile mode shows 'Đã kết nối' pill, hides 'Phiên PC/Web' row, shows 'Socket Điện thoại', and omits PC notice", async () => {
    const mobileStatus = {
      session_mode: "mobile",
      uid: "100",
      login: true,
      sync: "stopped",
      ctrl: "stopped",
      ws: { active: true, state: "connected" },
      health: { last_session_end: { detail: "session_rejected" } },
      sessions: {
        pc_web: { logged_in: false, client: "pc", sync_error: "session_rejected" },
        phone: { logged_in: true, connected: true, uid: "100" },
      },
    };
    const env = createZaloVm({
      fetchHandler: async (cleanUrl) => (cleanUrl === "/api/status" ? mobileStatus : undefined),
    });
    const accEl = await env.hooks.setAccount();
    const txt = collectText(accEl);

    assert.ok(txt.includes("Đã kết nối"), "expected 'Đã kết nối' pill in mobile setAccount");
    assert.equal(txt.includes("Phiên PC/Web"), false, "must hide Phiên PC/Web row in mobile mode");
    assert.ok(txt.includes("Phiên Điện thoại"), "expected Phiên Điện thoại row");
    assert.ok(txt.includes("Socket Điện thoại"), "expected 'Socket Điện thoại' label");
    assert.equal(txt.includes("WebSocket"), false, "must use 'Socket Điện thoại' instead of 'WebSocket'");
    assert.equal(txt.includes("Thử nối lại kênh"), false, "must not show retry button in mobile mode");
    assert.equal(accEl.querySelector(".notice.bad"), null, "must not show PC session end notice in mobile mode");

    // PC mode preserves Phiên PC/Web and WebSocket labels
    const pcStatus = {
      session_mode: "pc",
      uid: "200",
      phonenum: "0900000002",
      client: "pc",
      login: true,
      sync: "backoff",
      ctrl: "running",
      ws: { active: true, state: "connected" },
      sessions: {
        pc_web: { logged_in: true, client: "pc", uid: "200", phonenum: "0900000002" },
        phone: { logged_in: false },
      },
    };
    const pcEnv = createZaloVm({
      fetchHandler: async (cleanUrl) => (cleanUrl === "/api/status" ? pcStatus : undefined),
    });
    const pcEl = await pcEnv.hooks.setAccount();
    const pcTxt = collectText(pcEl);
    assert.ok(pcTxt.includes("Phiên PC/Web"));
    assert.ok(pcTxt.includes("WebSocket"));
    assert.ok(pcTxt.includes("Thử nối lại kênh"));
  });

  it("boot() sets S.mobileAccountUid when already logged in mobile mode, and 30s poll avoids /api/mobile/status roundtrip when phone.logged_in is boolean", async () => {
    let pollStep = 0;
    const env = createZaloVm({
      fetchHandler: async (cleanUrl) => {
        if (cleanUrl === "/api/app/status") return { logged_in: true, desktop: "" };
        if (cleanUrl === "/api/status") {
          if (pollStep === 0 || pollStep === 1) {
            return {
              session_mode: "mobile",
              uid: "100",
              login: true,
              sessions: {
                pc_web: { logged_in: false },
                phone: { logged_in: true, connected: true, account_uid: "100" },
              },
            };
          }
          return {
            session_mode: "mobile",
            uid: "100",
            login: true,
            sessions: {
              pc_web: { logged_in: false },
              phone: { logged_in: false, expired_code: 2048, last_error: "expired" },
            },
          };
        }
        if (cleanUrl === "/api/contacts") return { friends: [], groups: [] };
        if (cleanUrl === "/api/calls") return { calls: [] };
        if (cleanUrl === "/api/conversations") return { items: [] };
        if (cleanUrl === "/api/mutes") return { mutes: [] };
        if (cleanUrl === "/api/notifications") return { items: [], unread: 0 };
        if (cleanUrl === "/api/accounts") return { accounts: [] };
        if (cleanUrl === "/api/wallpapers") return { chats: {}, default: null };
        if (cleanUrl === "/api/svc/get_my_profile") return { ok: true, data: {} };
        return { ok: true };
      },
    });

    await env.hooks.boot();
    await flush();

    assert.equal(env.hooks.S.mobileAccountUid, "100");
    assert.equal(env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/status").length, 0);

    // 30s status poll while still logged in: avoids /api/mobile/status roundtrip
    pollStep = 1;
    const statusPoll = env.intervals.filter((i) => i.ms === 30000).pop();
    assert.ok(statusPoll, "expected 30s status poll interval");
    await statusPoll.fn();
    await flush();
    assert.equal(env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/status").length, 0);
    assert.equal(env.hooks.S.status.login, true);

    // 30s status poll when phone logs out: computes login=false and shows mobile end toast
    pollStep = 2;
    await statusPoll.fn();
    await flush();

    assert.equal(env.hooks.S.status.login, false);
    assert.match(env.byId.get("toast").textContent, /Phiên Điện thoại/);
  });

  it("openAboutDialog in ai-settings.js shows 'Đã kết nối' and 'Đã kết nối (Socket Điện thoại)' in mobile mode", () => {
    const env = createZaloVm();
    const { ctx, byId } = env;
    const h = (tag, props, ...kids) => {
      const el = ctx.document.createElement(tag);
      for (const [k, v] of Object.entries(props || {})) {
        if (v == null || v === false) continue;
        if (k === "class") el.className = v;
        else if (k === "text") el.textContent = v;
        else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
        else el.setAttribute(k, v === true ? "" : v);
      }
      for (const c of kids.flat()) {
        if (c == null || c === false) continue;
        el.append(c.nodeType ? c : ctx.document.createTextNode(String(c)));
      }
      return el;
    };

    ctx.window.RaloAiSettings.openAboutDialog({
      h,
      S: {
        status: {
          version: "1.2.3",
          session_mode: "mobile",
          login: true,
          ws: { active: true, state: "connected" },
          sessions: {
            pc_web: { logged_in: false, client: "pc" },
            phone: { logged_in: true, connected: true },
          },
        },
      },
    });
    const dlg = byId.get("about-ralo-dlg");
    assert.ok(dlg, "expected #about-ralo-dlg");
    const txt = collectText(dlg);
    assert.ok(txt.includes("Phiên Điện thoại"));
    assert.ok(txt.includes("Đã kết nối"));
    assert.ok(txt.includes("Đã kết nối (Socket Điện thoại)"));
    assert.equal(txt.includes("Phiên PC"), false, "must omit PC/Web row in mobile About dialog");

    // Disconnected phone -> "Đã đăng nhập"
    ctx.window.RaloAiSettings.openAboutDialog({
      h,
      S: {
        status: {
          version: "1.2.3",
          session_mode: "mobile",
          login: true,
          ws: { active: false, state: "backoff" },
          sessions: {
            phone: { logged_in: true, connected: false },
          },
        },
      },
    });
    const txtDisc = collectText(byId.get("about-ralo-dlg"));
    assert.ok(txtDisc.includes("Đã đăng nhập"));

    // PC mode preserves Phiên PC and WebSocket wording
    ctx.window.RaloAiSettings.openAboutDialog({
      h,
      S: {
        status: {
          version: "1.2.3",
          session_mode: "pc",
          client: "pc",
          login: true,
          ws: { active: true, state: "connected" },
          sessions: {
            pc_web: { logged_in: true, client: "pc" },
          },
        },
      },
    });
    const txtPc = collectText(byId.get("about-ralo-dlg"));
    assert.ok(txtPc.includes("Phiên PC"));
    assert.ok(txtPc.includes("Đang kết nối (WebSocket)"));
  });

  it("static/app.js (legacy UI) displays mobile login label and suppresses PC QR notices in mobile mode", async () => {
    const loggedInVm = createLegacyVm({
      login: true,
      session_mode: "mobile",
      client: "mobile",
      uid: "100",
      phonenum: "0901234567",
      sync: "running",
      version: "1.0",
    });
    await loggedInVm.ctx.loadMain(false, false);
    assert.equal(loggedInVm.byId.get("who").textContent, "Đã đăng nhập kiểu Điện thoại: 0901234567");

    const loggedOutVm = createLegacyVm({
      login: false,
      session_mode: "mobile",
      sync: "kicked_out",
      ws: { kicked: true, last_close: { code: 3003 } },
      health: { last_session_end: { detail: "session_rejected" } },
      sessions: { pc_web: { logged_in: false, client: "pc", session_end_notice: "Phiên PC đã kết thúc." } },
    });
    await loggedOutVm.ctx.loadMain(false, false);
    assert.equal(loggedOutVm.byId.get("qr-status").textContent, "");
  });
});
