// Kiểm thử đồng bộ giao diện (Look) & hình nền (Wallpaper) bền qua tải lại trang / đa tài khoản:
// Chạy mã thật static/zalo/look.js + wallpaper.js + app.js trong VM với DOM giả, localStorage bền,
// sự kiện pagehide/visibilitychange và máy chủ giả đa tài khoản chuẩn account_registry.rs + receive.rs + store.rs.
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
const receiveRsPath = path.join(ROOT, "src", "rest", "receive.rs");
const registryRsPath = path.join(ROOT, "src", "rest", "account_registry.rs");

const lookSrc = fs.readFileSync(lookPath, "utf8");
const wallpaperSrc = fs.readFileSync(wallpaperPath, "utf8");
const appSrc = fs.readFileSync(appPath, "utf8");
const receiveRsSrc = fs.readFileSync(receiveRsPath, "utf8");
const registryRsSrc = fs.readFileSync(registryRsPath, "utf8");

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const APPEARANCE_ENUMS = {
  theme: new Set(["auto", "light", "dark", "midnight", "contrast", "sepia", "forest", "amoled", "rose", "ocean", "workspace"]),
  font: new Set([
    "zalo", "system", "sans", "serif", "mono", "arial", "times", "georgia", "verdana", "tahoma", "trebuchet",
    "segoe", "roboto", "calibri", "cambria", "palatino", "garamond", "couriernew", "consolas", "comic",
    "dejavu", "noto", "liberation",
  ]),
  fscope: new Set(["chat", "all"]),
  fsize: new Set(["auto", "sm", "md", "lg", "xl"]),
  accent: new Set(["ralo", "blue", "green", "purple", "orange", "pink", "teal"]),
  bubble: new Set(["classic", "rounded", "compact"]),
  lh: new Set(["compact", "normal", "relaxed"]),
  bg: new Set(["plain", "pattern", "gradient"]),
  bubble_style: new Set(["solid", "glass", "clear"]),
};
const APPEARANCE_COLOR_KEYS = new Set([
  "c_text", "c_text_out", "c_mention", "c_link", "c_quote", "c_meta", "c_bubble_in", "c_bubble_out",
]);

function validateAppearance(raw) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return { error: "giao_dien_phai_la_object" };
  }
  const out = {};
  for (const [k, v] of Object.entries(raw)) {
    if (k in APPEARANCE_ENUMS) {
      if (typeof v !== "string" || !APPEARANCE_ENUMS[k].has(v)) return { error: "giao_dien_khong_hop_le" };
      out[k] = v;
    } else if (k === "rv") {
      if (typeof v !== "number" || !Number.isInteger(v) || v !== 1) return { error: "giao_dien_khong_hop_le" };
      out[k] = v;
    } else if (k === "size") {
      if (typeof v !== "number" || !Number.isInteger(v) || !(v === 0 || (v >= 12 && v <= 22))) {
        return { error: "giao_dien_khong_hop_le" };
      }
      out[k] = v;
    } else if (k === "bubble_alpha") {
      if (typeof v !== "number" || !Number.isInteger(v) || v < 0 || v > 100) {
        return { error: "giao_dien_khong_hop_le" };
      }
      out[k] = v;
    } else if (k === "text_shadow") {
      if (typeof v !== "boolean") return { error: "giao_dien_khong_hop_le" };
      out[k] = v;
    } else if (APPEARANCE_COLOR_KEYS.has(k)) {
      if (typeof v !== "string" || (v !== "" && !/^#[0-9a-fA-F]{6}$/.test(v))) {
        return { error: "giao_dien_khong_hop_le" };
      }
      out[k] = v;
    } else {
      return { error: "giao_dien_khong_hop_le" };
    }
  }
  return { ok: true, value: out };
}

function createGate() {
  let resolveFn = null;
  const promise = new Promise((r) => { resolveFn = r; });
  return { promise, open: () => resolveFn && resolveFn() };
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
    accounts,
    appearanceByAccount: Object.assign(
      { "root-111": {}, "9100000000000002936": {} },
      structuredClone(opts.appearanceByAccount || {}),
    ),
    wallpapersByAccount: Object.assign(
      { "root-111": { chats: {}, default: null }, "9100000000000002936": { chats: {}, default: null } },
      structuredClone(opts.wallpapersByAccount || {}),
    ),
    fetchCalls: [],
    inFlight: 0,
    // Hook tuỳ chọn để giả lập lỗi 503 hoặc trì hoãn phản hồi kiểm tra đua bất đồng bộ:
    onRequest: opts.onRequest || null,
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
      if (typeof bodyObj.account !== "string") return { err: jsonRes(400, { error: "account_phai_la_chuoi" }) };
      if (selector !== null && selector !== bodyObj.account) {
        return { err: jsonRes(400, { error: "account_khong_khop" }) };
      }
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
    const keepalive = Boolean(init.keepalive);
    let parsedBody = null;
    if (typeof init.body === "string") {
      try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
    } else if (init.body !== undefined) {
      parsedBody = init.body;
    }
    const callRec = { method, url: urlStr, body: parsedBody, keepalive };
    state.fetchCalls.push(callRec);
    state.inFlight++;

    try {
      const urlObj = new URL(urlStr, "http://localhost");
      const pathname = urlObj.pathname;

      if (state.onRequest) {
        const custom = await state.onRequest({ method, pathname, url: urlStr, urlObj, body: parsedBody, keepalive, state, jsonRes });
        if (custom) return custom;
      }

      if (pathname === "/api/app/status") {
        return jsonRes(200, { logged_in: true, desktop: "" });
      }
      if (pathname === "/api/privacy/status") {
        return jsonRes(200, { enabled: false, unlocked: true });
      }
      if (pathname === "/api/accounts") {
        return jsonRes(200, {
          accounts: Object.values(state.accounts).map((a) => ({
            uid: a.uid,
            name: a.name,
            login: Boolean(a.login),
            default: a.uid === state.defaultUid,
          })),
        });
      }

      const scoped = resolveScopedAccount(urlObj, method, parsedBody);
      if (scoped.err) return scoped.err;
      const { uid, acc } = scoped;

      if (pathname === "/api/status") {
        return jsonRes(200, { login: Boolean(acc.login), uid: acc.uid, state: acc.login ? "ready" : "need_qr" });
      }

      // Mọi route /api/settings/* và các route nhận dữ liệu đều yêu cầu Zalo của tài khoản đã login:
      if (pathname.startsWith("/api/settings/")) {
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
            delete clean.account; // Giống receive.rs::save_appearance loại "account" trước khi đưa vào store.rs
            const check = validateAppearance(clean);
            if (!check.ok) return jsonRes(400, { error: check.error });
            state.appearanceByAccount[uid] = check.value;
            return jsonRes(200, { ok: true, settings: check.value });
          }
        }

        if (pathname === "/api/settings/wallpapers") {
          if (method === "GET") {
            return jsonRes(200, {
              settings: state.wallpapersByAccount[uid] || { chats: {}, default: null },
              presets: [],
              max_image_bytes: 3 * 1024 * 1024,
            });
          }
          if (method === "POST") {
            if (!parsedBody || typeof parsedBody !== "object" || typeof parsedBody.chat !== "string") {
              return jsonRes(400, { error: "thieu_chat" });
            }
            const cur = state.wallpapersByAccount[uid] || { chats: {}, default: null };
            const entry = parsedBody.wallpaper == null ? null : structuredClone(parsedBody.wallpaper);
            if (parsedBody.chat === "default") cur.default = entry;
            else if (entry === null) delete cur.chats[parsedBody.chat];
            else cur.chats[parsedBody.chat] = entry;
            state.wallpapersByAccount[uid] = cur;
            return jsonRes(200, { ok: true, settings: cur });
          }
        }

        if (pathname === "/api/settings/wallpapers/pack") {
          return jsonRes(200, { ok: true, files: [] });
        }
        if (pathname === "/api/settings/wallpapers/tele") {
          return jsonRes(200, { ok: true, items: [] });
        }
        if (pathname === "/api/settings/theme_sync") {
          return jsonRes(200, { ok: true, enabled: true });
        }
      }

      if (!acc.login) return jsonRes(401, { error: "chua_dang_nhap" });
      if (pathname === "/api/contacts") return jsonRes(200, { friends: { rows: [] }, groups: { rows: [] } });
      if (pathname === "/api/calls") return jsonRes(200, { active: null, calls: [] });
      if (pathname === "/api/conversations") return jsonRes(200, { threads: [] });
      if (pathname.startsWith("/api/svc/")) return jsonRes(200, { ok: true, data: {} });
      if (pathname === "/api/events") return jsonRes(200, {});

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
    } else if (rest[0] === "[") {
      const m = /^\[([A-Za-z0-9_-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/.exec(rest);
      if (!m) return false;
      const val = el.getAttribute(m[1]);
      if (m[2] !== undefined || m[3] !== undefined || m[4] !== undefined) {
        const exp = m[2] ?? m[3] ?? m[4];
        if (val !== exp) return false;
      } else if (val === null) {
        return false;
      }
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
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i];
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

function createPageVm({ storage, server }) {
  const byId = new Map();
  const winListeners = new Map();
  const docListeners = new Map();

  let bodyEl = null;
  let rootEl = null;

  function makeStyle() {
    const props = new Map();
    return {
      cssText: "",
      fontSize: "",
      left: "",
      top: "",
      right: "",
      width: "",
      height: "",
      background: "",
      filter: "",
      transform: "",
      fontFamily: "",
      color: "",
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
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      scrollWidth: 100,
      clientWidth: 100,
      scrollLeft: 0,
      offsetWidth: 100,
      offsetHeight: 30,
      value: "",
      checked: false,
      disabled: false,
      tabIndex: 0,
      title: "",
      parentNode: null,
      get parentElement() { return this.parentNode; },
      get isConnected() {
        let cur = this;
        while (cur) {
          if (cur === bodyEl || cur === rootEl) return true;
          cur = cur.parentNode;
        }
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
      set innerHTML(v) { el._innerHTML = String(v); },
      get innerHTML() { return el._innerHTML || ""; },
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
        if (k === "id") { el.id = s; if (s) byId.set(s, el); }
        if (k === "class") el.className = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) { for (const fn of listeners[e.type] || []) fn.call(el, e); },
      click() { el.dispatchEvent({ type: "click", target: el, preventDefault() {}, stopPropagation() {} }); },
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
            el._detach(c);
            c.parentNode = el;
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
          if (c.nodeType) { el._detach(c); c.parentNode = el; children.unshift(c); }
          else children.unshift({ nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(newNode, refNode) {
        el._detach(newNode);
        newNode.parentNode = el;
        const idx = refNode ? children.indexOf(refNode) : -1;
        if (idx >= 0) children.splice(idx, 0, newNode);
        else children.push(newNode);
        return newNode;
      },
      replaceChildren(...cs) {
        for (const c of children) if (c && c.parentNode === el) c.parentNode = null;
        children.length = 0;
        el.append(...cs);
      },
      replaceWith(next) {
        if (!el.parentNode) return;
        const p = el.parentNode;
        const idx = p.children.indexOf(el);
        if (idx >= 0 && next && next.nodeType) {
          p._detach(next);
          next.parentNode = p;
          p.children.splice(idx, 1, next);
          el.parentNode = null;
        }
      },
      after() {},
      remove() {
        el._detach(el);
        if (el.id && byId.get(el.id) === el) byId.delete(el.id);
      },
      focus() {},
      blur() {},
      closest(sel) {
        let cur = el;
        while (cur) {
          if (matchSingleSelector(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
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
    readyState: "complete",
    visibilityState: "visible",
    hidden: false,
    documentElement: rootEl,
    body: bodyEl,
    activeElement: { tagName: "BODY" },
    title: "Ralo",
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

  const ctx = {
    window: null,
    self: null,
    globalThis: null,
    innerWidth: 1440,
    innerHeight: 900,
    location: { pathname: "/", href: "http://localhost/", host: "localhost", search: "", hash: "" },
    history: { replaceState() {} },
    navigator: {},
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
    URL: { createObjectURL: () => "blob:mock", revokeObjectURL() {} },
    CSS: { escape: (x) => String(x) },
    setTimeout,
    clearTimeout,
    setInterval: () => 1,
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: docObj,
    addEventListener(t, fn) { winListeners.set(t, [...(winListeners.get(t) || []), fn]); },
    removeEventListener(t, fn) { winListeners.set(t, (winListeners.get(t) || []).filter((f) => f !== fn)); },
    dispatchEvent(e) { for (const fn of winListeners.get(e.type) || []) fn.call(ctx, e); },
    console,
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  ctx.globalThis = ctx;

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

  return {
    ctx,
    Look: ctx.Look,
    Wallpaper: ctx.Wallpaper,
    hooks,
    rootEl,
    document: docObj,
    byId,
    ready,
    firePageHide() {
      ctx.dispatchEvent({ type: "pagehide" });
    },
    fireVisibilityHidden() {
      docObj.visibilityState = "hidden";
      docObj.hidden = true;
      docObj.dispatchEvent({ type: "visibilitychange" });
    },
  };
}

test("1. Đổi màu → POST lưu → tải lại trang → GET → màu còn cho cả tài khoản chính và phụ (tách biệt theo ?account=)", async () => {
  const storage = {};
  const server = createMockServer({ defaultUid: "root-111" });

  // Tài khoản chính: root-111
  const vm1 = createPageVm({ storage, server });
  await vm1.ready();
  assert.ok(
    server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/appearance?account=root-111"),
    "boot() phải GET /api/settings/appearance?account=root-111",
  );

  vm1.Look.set({ accent: "green", theme: "dark" });
  await sleep(500);
  const postRoot = server.state.fetchCalls.find((c) => c.method === "POST" && c.url === "/api/settings/appearance?account=root-111");
  assert.ok(postRoot, "đổi màu phải POST /api/settings/appearance?account=root-111");
  assert.equal(postRoot.body.accent, "green");
  assert.equal(postRoot.body.theme, "dark");
  assert.equal(server.state.appearanceByAccount["root-111"].accent, "green");

  // Tải lại trang ở tài khoản chính (VM mới, cùng localStorage & máy chủ giả)
  server.state.fetchCalls.length = 0;
  const vm2 = createPageVm({ storage, server });
  await vm2.ready();
  assert.ok(
    server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/appearance?account=root-111"),
  );
  assert.equal(vm2.Look.get().accent, "green");
  assert.equal(vm2.Look.get().theme, "dark");
  assert.deepEqual(server.state.appearanceByAccount["9100000000000002936"], {});

  // Tài khoản phụ: chuyển defaultUid sang 9100000000000002936
  server.state.defaultUid = "9100000000000002936";
  server.state.fetchCalls.length = 0;
  const vm3 = createPageVm({ storage, server });
  await vm3.ready();
  assert.ok(
    server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/appearance?account=9100000000000002936"),
    "boot() ở tài khoản phụ phải GET ?account=9100000000000002936",
  );
  assert.equal(vm3.Look.get().accent, "ralo", "tài khoản phụ chưa lưu phải về mặc định, không dính màu của tài khoản chính");

  // Kể cả khi defaultUid trên máy chủ đổi lại về root-111, tab đang ở tài khoản phụ vẫn phải POST vào ?account=9100000000000002936
  server.state.defaultUid = "root-111";
  server.state.fetchCalls.length = 0;
  vm3.Look.set({ accent: "purple", theme: "midnight" });
  await sleep(500);
  const postSub = server.state.fetchCalls.find((c) => c.method === "POST" && c.url === "/api/settings/appearance?account=9100000000000002936");
  assert.ok(postSub, "khi defaultUid vẫn là root-111, tài khoản phụ vẫn POST với ?account=9100000000000002936");
  assert.equal(server.state.appearanceByAccount["9100000000000002936"].accent, "purple");
  assert.equal(server.state.appearanceByAccount["root-111"].accent, "green", "kho tài khoản chính không bị ghi đè");

  // Gọi lại boot() ở tab tài khoản phụ khi defaultUid vẫn là root-111 vẫn nạp đúng tài khoản phụ
  server.state.fetchCalls.length = 0;
  await vm3.hooks.boot();
  assert.ok(
    server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/appearance?account=9100000000000002936"),
  );
  assert.equal(vm3.Look.get().accent, "purple");
  assert.equal(vm3.Look.get().theme, "midnight");

  // Tải lại trang ở tài khoản phụ (khi defaultUid = 9100000000000002936) vẫn giữ màu đã lưu
  server.state.defaultUid = "9100000000000002936";
  server.state.fetchCalls.length = 0;
  const vm4 = createPageVm({ storage, server });
  await vm4.ready();
  assert.ok(
    server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/appearance?account=9100000000000002936"),
  );
  assert.equal(vm4.Look.get().accent, "purple");
  assert.equal(vm4.Look.get().theme, "midnight");
  assert.equal(server.state.appearanceByAccount["root-111"].accent, "green");
});

test("2. Tái hiện sự cố 06:59:14: trước boot() vẽ nhanh từ localStorage; máy chủ {} thắng về mặc định và KHÔNG POST khi khởi động", async () => {
  const storage = {
    "zalo-look": JSON.stringify({
      accent: "purple",
      font: "times",
      fscope: "chat",
      lh: "normal",
      bg: "plain",
      bubble: "classic",
      size: 18,
      theme: "auto",
      rv: 1,
    }),
  };
  const gate = createGate();
  const server = createMockServer({
    defaultUid: "root-111",
    appearanceByAccount: { "root-111": {} },
    async onRequest({ pathname }) {
      if (pathname === "/api/settings/appearance") await gate.promise;
    },
  });

  const page = createPageVm({ storage, server });

  // Trước khi boot() hoàn tất: giao diện vẽ nhanh từ localStorage
  assert.equal(page.Look.get().accent, "purple");
  assert.equal(page.Look.get().font, "times");
  assert.equal(page.Look.get().size, 18);
  assert.equal(page.rootEl.style.getPropertyValue("--accent"), "#6d3fd1");

  // Cho phép GET /api/settings/appearance trả về {}
  gate.open();
  await page.ready();

  // Máy chủ thắng => về mặc định
  assert.equal(page.Look.get().accent, "ralo");
  assert.equal(page.Look.get().font, "zalo");
  assert.equal(page.Look.get().size, 0);

  // Chờ 600ms: TUYỆT ĐỐI không tự POST đẩy localStorage cũ lên máy chủ
  await sleep(600);
  const posts = server.state.fetchCalls.filter((c) => c.method === "POST" && c.url.includes("/api/settings/appearance"));
  assert.equal(posts.length, 0, "không được POST /api/settings/appearance khi khởi động");
  assert.deepEqual(server.state.appearanceByAccount["root-111"], {});
});

test("3. Chưa đăng nhập (st.login=false) không gọi /api/settings/*; sau QR gọi boot() nạp đủ; lỗi 503 giữ localStorage và không POST", async () => {
  const storage = {};
  const server = createMockServer({
    defaultUid: "root-111",
    accounts: { "root-111": { login: false, name: "Chính" } },
    appearanceByAccount: { "root-111": { accent: "teal", theme: "forest", rv: 1 } },
    wallpapersByAccount: { "root-111": { chats: {}, default: { kind: "color", color: "#ffffff" } } },
  });

  const page = createPageVm({ storage, server });
  await page.ready();

  assert.equal(
    server.state.fetchCalls.filter((c) => c.url.includes("/api/settings/appearance")).length,
    0,
    "khi st.login=false không được gọi /api/settings/appearance",
  );
  assert.equal(
    server.state.fetchCalls.filter((c) => c.url.includes("/api/settings/wallpapers")).length,
    0,
    "khi st.login=false không được gọi /api/settings/wallpapers",
  );

  // Mô phỏng quét QR xong (login = true) rồi boot()
  server.state.accounts["root-111"].login = true;
  server.state.fetchCalls.length = 0;
  await page.hooks.boot();
  await page.ready();

  assert.ok(server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/appearance?account=root-111"));
  assert.ok(server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/wallpapers?account=root-111"));
  assert.equal(page.Look.get().accent, "teal");
  assert.equal(page.Look.get().theme, "forest");
  assert.deepEqual(page.hooks.S.wp, { chats: {}, default: { kind: "color", color: "#ffffff" } });

  // Kịch bản lỗi 503 kho_nhan_tin_chua_san_sang
  const storage503 = {
    "zalo-look": JSON.stringify({
      accent: "orange",
      font: "mono",
      fscope: "chat",
      lh: "normal",
      bg: "plain",
      bubble: "classic",
      size: 16,
      theme: "dark",
      rv: 1,
    }),
  };
  const server503 = createMockServer({
    defaultUid: "root-111",
    onRequest({ method, pathname, jsonRes }) {
      if (method === "GET" && pathname === "/api/settings/appearance") {
        return jsonRes(503, { error: "kho_nhan_tin_chua_san_sang" });
      }
    },
  });
  const page503 = createPageVm({ storage: storage503, server: server503 });
  await page503.ready();
  await sleep(600);

  assert.equal(page503.Look.get().accent, "orange");
  assert.equal(page503.Look.get().font, "mono");
  assert.equal(page503.Look.get().size, 16);
  assert.equal(page503.Look.get().theme, "dark");
  assert.equal(
    server503.state.fetchCalls.filter((c) => c.method === "POST" && c.url.includes("/api/settings/appearance")).length,
    0,
    "khi GET 503 phải giữ bản localStorage và không phát sinh POST",
  );
});

test("4. F5 / rời trang ngay (<150ms) sau khi đổi màu: pagehide và visibilitychange=hidden đẩy POST ngay với keepalive:true", async () => {
  const storage = {};
  const server = createMockServer({ defaultUid: "root-111" });

  // Ca 4a: pagehide
  const vm1 = createPageVm({ storage, server });
  await vm1.ready();
  assert.equal(typeof vm1.Look.flush, "function", "Look phải có phương thức flush()");

  server.state.fetchCalls.length = 0;
  vm1.Look.set({ accent: "pink", theme: "ocean" });
  vm1.firePageHide();

  const postHide = server.state.fetchCalls.find((c) => c.method === "POST" && c.url === "/api/settings/appearance?account=root-111");
  assert.ok(postHide, "pagehide phải gửi POST /api/settings/appearance?account=root-111 ngay lập tức");
  assert.equal(postHide.keepalive, true, "POST khi pagehide phải đặt keepalive: true");
  assert.equal(postHide.body.accent, "pink");
  assert.equal(postHide.body.theme, "ocean");

  await vm1.ready();
  const vm2 = createPageVm({ storage, server });
  await vm2.ready();
  assert.equal(vm2.Look.get().accent, "pink");
  assert.equal(vm2.Look.get().theme, "ocean");

  // Ca 4b: visibilitychange với document.visibilityState = "hidden"
  server.state.fetchCalls.length = 0;
  vm2.Look.set({ accent: "teal", theme: "rose" });
  vm2.fireVisibilityHidden();

  const postVis = server.state.fetchCalls.find((c) => c.method === "POST" && c.url === "/api/settings/appearance?account=root-111");
  assert.ok(postVis, "visibilitychange=hidden phải gửi POST /api/settings/appearance?account=root-111 ngay lập tức");
  assert.equal(postVis.keepalive, true, "POST khi visibilitychange=hidden phải đặt keepalive: true");
  assert.equal(postVis.body.accent, "teal");
  assert.equal(postVis.body.theme, "rose");

  await vm2.ready();
  const vm3 = createPageVm({ storage, server });
  await vm3.ready();
  assert.equal(vm3.Look.get().accent, "teal");
  assert.equal(vm3.Look.get().theme, "rose");
});

test("5. Di trú rv / blue → ralo không POST lúc khởi động, chọn lại blue ghi rv=1 và giữ; khoá cũ zalo-theme không đè theme:auto", async () => {
  // 5a: máy chủ trả { accent: "blue" } chưa có rv
  const storage1 = {};
  const server1 = createMockServer({
    defaultUid: "root-111",
    appearanceByAccount: { "root-111": { accent: "blue" } },
  });
  const vm1 = createPageVm({ storage: storage1, server: server1 });
  await vm1.ready();
  await sleep(500);

  assert.equal(vm1.Look.get().accent, "ralo");
  assert.equal(
    server1.state.fetchCalls.filter((c) => c.method === "POST" && c.url.includes("/api/settings/appearance")).length,
    0,
    "di trú blue → ralo khi khởi động không được phát sinh POST",
  );

  vm1.Look.set({ accent: "blue" });
  await sleep(500);
  const postBlue = server1.state.fetchCalls.find((c) => c.method === "POST" && c.url === "/api/settings/appearance?account=root-111");
  assert.ok(postBlue, "khi người dùng chọn lại blue phải POST lưu");
  assert.equal(postBlue.body.rv, 1);
  assert.equal(postBlue.body.accent, "blue");

  const vm2 = createPageVm({ storage: storage1, server: server1 });
  await vm2.ready();
  assert.equal(vm2.Look.get().accent, "blue");

  // 5b: có localStorage["zalo-theme"] = "dark" nhưng zalo-look và máy chủ đều là theme: "auto"
  const storage2 = {
    "zalo-theme": "dark",
    "zalo-look": JSON.stringify({
      theme: "auto",
      accent: "ralo",
      font: "zalo",
      fscope: "chat",
      size: 0,
      bubble: "classic",
      lh: "normal",
      bg: "plain",
      rv: 1,
    }),
  };
  const server2 = createMockServer({
    defaultUid: "root-111",
    appearanceByAccount: { "root-111": { theme: "auto", rv: 1 } },
  });
  const vm3 = createPageVm({ storage: storage2, server: server2 });
  await vm3.ready();
  await sleep(500);

  assert.equal(vm3.Look.get().theme, "auto");
  assert.equal(vm3.rootEl.dataset.theme, "auto");
  assert.equal(
    server2.state.fetchCalls.filter((c) => c.method === "POST" && c.url.includes("/api/settings/appearance")).length,
    0,
    "khoá cũ zalo-theme không được đè lại thành dark hay phát sinh POST",
  );
});

test("6. Đua bất đồng bộ: Look.set trong khi GET đang chờ không bị GET cũ đè; đổi uid giữa hai lần boot() không bị GET uid cũ đè", async () => {
  // 6a: Look.set({ accent: "green" }) trong lúc GET /api/settings/appearance đang chờ resolve
  const gate6a = createGate();
  let getStarted = false;
  const server6a = createMockServer({
    defaultUid: "root-111",
    appearanceByAccount: { "root-111": { accent: "purple", rv: 1 } },
    async onRequest({ method, pathname }) {
      if (method === "GET" && pathname === "/api/settings/appearance") {
        getStarted = true;
        await gate6a.promise;
      }
    },
  });
  const vm6a = createPageVm({ storage: {}, server: server6a });
  for (let i = 0; i < 40 && !getStarted; i++) await sleep(5);
  assert.equal(getStarted, true, "GET /api/settings/appearance đang bay");

  vm6a.Look.set({ accent: "green" });
  gate6a.open();
  await vm6a.ready();
  assert.equal(vm6a.Look.get().accent, "green", "GET cũ trả về không được ghi đè lựa chọn mới của người dùng");

  // 6b: đổi uid giữa chừng khi gọi boot() nối tiếp
  const gateRoot = createGate();
  let rootGetStarted = false;
  const server6b = createMockServer({
    defaultUid: "root-111",
    appearanceByAccount: {
      "root-111": { accent: "purple", rv: 1 },
      "9100000000000002936": { accent: "teal", rv: 1 },
    },
    async onRequest({ method, pathname, urlObj }) {
      if (method === "GET" && pathname === "/api/settings/appearance" && urlObj.searchParams.get("account") === "root-111") {
        rootGetStarted = true;
        await gateRoot.promise;
      }
    },
  });
  const vm6b = createPageVm({ storage: {}, server: server6b });
  for (let i = 0; i < 40 && !rootGetStarted; i++) await sleep(5);
  assert.equal(rootGetStarted, true, "GET của uid cũ (root-111) đang chờ");

  server6b.state.defaultUid = "9100000000000002936";
  vm6b.hooks.S.uid = "";
  const p2 = vm6b.hooks.boot();
  await p2;
  assert.equal(vm6b.hooks.S.uid, "9100000000000002936");
  assert.equal(vm6b.Look.get().accent, "teal");

  gateRoot.open();
  await vm6b.ready();
  assert.equal(vm6b.Look.get().accent, "teal", "phản hồi GET của uid cũ không được đè lên uid mới");
});

test("7. Hình nền (/api/settings/wallpapers): chưa boot / !login không gọi; đổi và lưu đúng ?account=; chuyển tài khoản xoá S.wp cũ", async () => {
  const statusGate = createGate();
  let statusGateUsed = false;
  let wpRootGate = null;
  let wpRootStarted = false;

  const server = createMockServer({
    defaultUid: "root-111",
    accounts: {
      "root-111": { login: false, name: "Chính" },
      "9100000000000002936": { login: true, name: "Phụ" },
    },
    wallpapersByAccount: {
      "root-111": { chats: {}, default: { kind: "color", color: "#abcdef" } },
      "9100000000000002936": { chats: {}, default: null },
    },
    async onRequest({ method, pathname, urlObj }) {
      if (pathname === "/api/status" && !statusGateUsed) {
        statusGateUsed = true;
        await statusGate.promise;
      }
      if (wpRootGate && method === "GET" && pathname === "/api/settings/wallpapers" && urlObj.searchParams.get("account") === "root-111") {
        wpRootStarted = true;
        await wpRootGate.promise;
      }
    },
  });

  // Khi boot() chưa hoàn tất /api/status và khi st.login=false: 0 request tới /api/settings/wallpapers
  const storage = {};
  const vm1 = createPageVm({ storage, server });
  await sleep(15);
  assert.equal(
    server.state.fetchCalls.filter((c) => c.url.includes("/api/settings/wallpapers")).length,
    0,
    "trước khi boot() nhận login=true không được gọi /api/settings/wallpapers",
  );
  statusGate.open();
  await vm1.ready();
  assert.equal(
    server.state.fetchCalls.filter((c) => c.url.includes("/api/settings/wallpapers")).length,
    0,
    "khi st.login=false không được gọi /api/settings/wallpapers",
  );

  // Boot cho tài khoản phụ 9100000000000002936
  server.state.defaultUid = "9100000000000002936";
  server.state.fetchCalls.length = 0;
  const vm2 = createPageVm({ storage, server });
  await vm2.ready();
  assert.ok(
    server.state.fetchCalls.some((c) => c.method === "GET" && c.url === "/api/settings/wallpapers?account=9100000000000002936"),
    "sau boot() tài khoản phụ phải GET /api/settings/wallpapers?account=9100000000000002936",
  );

  // Mở bộ chọn hình nền và lưu
  if (typeof vm2.hooks.openWallpaperPicker === "function") {
    await vm2.hooks.openWallpaperPicker("default");
  } else {
    const uiSection = await vm2.hooks.setUi();
    const wpBtn = uiSection.querySelector("#wp-default");
    assert.ok(wpBtn, "tìm thấy nút #wp-default trong setUi()");
    wpBtn.click();
  }
  let dlg = null;
  for (let i = 0; i < 40 && !(dlg = vm2.document.getElementById("wp-dlg")); i++) await sleep(5);
  assert.ok(dlg, "mở được hộp thoại chọn hình nền #wp-dlg");
  const presetBtn = dlg.querySelector(".wp-pr.pat");
  assert.ok(presetBtn, "có nút mẫu hình nền .wp-pr.pat");
  presetBtn.click();
  const saveBtn = dlg.querySelector("#wp-save");
  assert.ok(saveBtn, "có nút lưu #wp-save");
  saveBtn.click();
  await vm2.ready();

  const postWp = server.state.fetchCalls.find((c) => c.method === "POST" && c.url === "/api/settings/wallpapers?account=9100000000000002936");
  assert.ok(postWp, "lưu hình nền phải POST /api/settings/wallpapers?account=9100000000000002936");
  assert.equal(postWp.body.chat, "default");
  assert.equal(postWp.body.wallpaper.kind, "preset");
  assert.deepEqual(server.state.wallpapersByAccount["root-111"], { chats: {}, default: { kind: "color", color: "#abcdef" } });

  // Tải lại trang ở tài khoản phụ vẫn còn hình nền đã lưu
  const vm3 = createPageVm({ storage, server });
  await vm3.ready();
  assert.equal(vm3.hooks.S.wp.default.kind, "preset");
  assert.equal(vm3.hooks.S.wp.default.id, postWp.body.wallpaper.id);

  // Chuyển tài khoản trong boot(): xoá S.wp cũ trước/khi nạp S.wp mới
  server.state.accounts["root-111"].login = true;
  server.state.defaultUid = "root-111";
  wpRootGate = createGate();
  vm3.hooks.S.uid = "";
  const pSwitch = vm3.hooks.boot();
  for (let i = 0; i < 40 && !wpRootStarted; i++) await sleep(5);
  assert.equal(wpRootStarted, true, "đang nạp wallpapers cho tài khoản mới root-111");
  assert.deepEqual(JSON.parse(JSON.stringify(vm3.hooks.S.wp)), { chats: {}, default: null }, "chuyển tài khoản trong boot() phải xoá S.wp cũ trước khi nạp S.wp mới");
  wpRootGate.open();
  await pSwitch;
  await vm3.ready();
  assert.deepEqual(JSON.parse(JSON.stringify(vm3.hooks.S.wp)), { chats: {}, default: { kind: "color", color: "#abcdef" } });
});

test("8. Hợp đồng Rust tĩnh: receive.rs loại 'account' ở save_appearance, đặt Cache-Control no-store; account_registry.rs scoped /api/settings/", () => {
  const appStart = receiveRsSrc.indexOf("pub(super) async fn appearance(");
  const saveAppStart = receiveRsSrc.indexOf("pub(super) async fn save_appearance(");
  const wpStart = receiveRsSrc.indexOf("pub(super) async fn wallpapers(");
  const saveWpStart = receiveRsSrc.indexOf("pub(super) async fn save_wallpaper(");
  assert.ok(appStart > 0 && saveAppStart > appStart && wpStart > saveAppStart && saveWpStart > wpStart);

  const appearanceFn = receiveRsSrc.slice(appStart, saveAppStart);
  const saveAppearanceFn = receiveRsSrc.slice(saveAppStart, wpStart);
  const wallpapersFn = receiveRsSrc.slice(wpStart, saveWpStart);

  assert.match(saveAppearanceFn, /remove\s*\(\s*"account"\s*\)/, "save_appearance phải loại bỏ trường 'account' khỏi body trước khi kiểm tra");
  assert.match(appearanceFn, /CACHE_CONTROL[\s\S]*"no-store"/, "appearance() phải đặt Cache-Control: no-store");
  assert.match(wallpapersFn, /CACHE_CONTROL[\s\S]*"no-store"/, "wallpapers() phải đặt Cache-Control: no-store");

  assert.match(
    registryRsSrc,
    /let\s+scoped\s*=[\s\S]*path\.starts_with\(\s*"\/api\/settings\/"\s*\)/,
    "account_registry.rs phải đưa /api/settings/ vào danh sách scoped",
  );
});
