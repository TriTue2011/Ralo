// Kiểm thử ô tin kính mờ / trong suốt, bóng chữ và màu riêng độc lập chủ đề:
// Chạy mã thật static/zalo/look.js + wallpaper.js + app.js trong VM với DOM giả,
// kiểm tra chuẩn hoá, chống chèn CSS, biến CSS --u-*, tương tác setUi() và hợp đồng tĩnh store.rs / app.css.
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
const appCssPath = path.join(ROOT, "static", "zalo", "app.css");
const storeRsPath = path.join(ROOT, "src", "store.rs");

const lookSrc = fs.readFileSync(lookPath, "utf8");
const wallpaperSrc = fs.readFileSync(wallpaperPath, "utf8");
const appSrc = fs.readFileSync(appPath, "utf8");
const appCssSrc = fs.readFileSync(appCssPath, "utf8");
const storeRsSrc = fs.readFileSync(storeRsPath, "utf8");

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const COLOR_KEYS = [
  "c_text", "c_text_out", "c_mention", "c_link", "c_quote", "c_meta", "c_bubble_in", "c_bubble_out",
];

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
const APPEARANCE_COLOR_KEYS = new Set(COLOR_KEYS);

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

function createLookOnlyVm(initialStorage = {}) {
  const storage = Object.assign({}, initialStorage);
  const props = new Map();
  const setHistory = [];
  const rootEl = {
    dataset: {},
    style: {
      setProperty(k, v) {
        const s = String(v);
        props.set(k, s);
        setHistory.push([k, s]);
      },
      removeProperty(k) {
        props.delete(k);
      },
      getPropertyValue(k) {
        return props.get(k) || "";
      },
    },
  };
  const ctx = {
    window: null,
    self: null,
    globalThis: null,
    document: {
      readyState: "loading",
      documentElement: rootEl,
      addEventListener() {},
    },
    localStorage: {
      getItem(k) { return Object.prototype.hasOwnProperty.call(storage, k) ? storage[k] : null; },
      setItem(k, v) { storage[k] = String(v); },
    },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    setTimeout,
    clearTimeout,
    Promise,
    JSON,
    Object,
    Number,
    Math,
    String,
    Array,
    Boolean,
    RegExp,
    isFinite,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(lookSrc, ctx, { filename: lookPath });
  return { Look: ctx.Look, rootEl, storage, props, setHistory };
}

function createMockServer(opts = {}) {
  const accounts = {};
  for (const [uid, info] of Object.entries(opts.accounts || {
    "root-111": { login: true, name: "Tài khoản chính" },
  })) {
    accounts[uid] = { uid, login: true, name: uid, ...info };
  }
  const state = {
    defaultUid: opts.defaultUid || "root-111",
    accounts,
    appearanceByAccount: Object.assign({ "root-111": {} }, structuredClone(opts.appearanceByAccount || {})),
    wallpapersByAccount: Object.assign({ "root-111": { chats: {}, default: null } }, structuredClone(opts.wallpapersByAccount || {})),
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

  async function handleFetch(rawUrl, init = {}) {
    const urlStr = String(rawUrl);
    const method = String(init.method || "GET").toUpperCase();
    let parsedBody = null;
    if (typeof init.body === "string") {
      try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
    } else if (init.body !== undefined) {
      parsedBody = init.body;
    }
    state.fetchCalls.push({ method, url: urlStr, body: parsedBody });
    state.inFlight++;
    try {
      const urlObj = new URL(urlStr, "http://localhost");
      const pathname = urlObj.pathname;
      const uid = urlObj.searchParams.get("account") || state.defaultUid;
      if (pathname === "/api/app/status") return jsonRes(200, { logged_in: true, desktop: "" });
      if (pathname === "/api/privacy/status") return jsonRes(200, { enabled: false, unlocked: true });
      if (pathname === "/api/accounts") {
        return jsonRes(200, {
          accounts: Object.values(state.accounts).map((a) => ({
            uid: a.uid, name: a.name, login: Boolean(a.login), default: a.uid === state.defaultUid,
          })),
        });
      }
      if (pathname === "/api/status") return jsonRes(200, { login: true, uid, state: "ready" });
      if (pathname === "/api/settings/appearance") {
        if (method === "GET") return jsonRes(200, { settings: state.appearanceByAccount[uid] || {} });
        if (method === "POST") {
          const clean = Object.assign({}, parsedBody);
          delete clean.account;
          const check = validateAppearance(clean);
          if (!check.ok) return jsonRes(400, { error: check.error });
          state.appearanceByAccount[uid] = check.value;
          return jsonRes(200, { ok: true, settings: check.value });
        }
      }
      if (pathname === "/api/settings/wallpapers") return jsonRes(200, { settings: state.wallpapersByAccount[uid], presets: [] });
      if (pathname === "/api/settings/wallpapers/pack") return jsonRes(200, { ok: true, files: [] });
      if (pathname === "/api/settings/wallpapers/tele") return jsonRes(200, { ok: true, items: [] });
      if (pathname === "/api/settings/theme_sync") return jsonRes(200, { ok: true, enabled: true });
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

function createPageVm({ storage = {}, server = createMockServer() } = {}) {
  const byId = new Map();
  const winListeners = new Map();
  const docListeners = new Map();
  let bodyEl = null;
  let rootEl = null;

  function makeStyle() {
    const props = new Map();
    let fontSizeVal = "";
    return {
      cssText: "",
      get fontSize() { return fontSizeVal; },
      set fontSize(v) {
        fontSizeVal = String(v || "");
        if (fontSizeVal) props.set("font-size", fontSizeVal);
        else props.delete("font-size");
      },
      left: "", top: "", right: "", width: "", height: "",
      background: "", filter: "", transform: "", fontFamily: "", color: "",
      setProperty(k, v) {
        const s = String(v);
        props.set(k, s);
        if (k === "font-size") fontSizeVal = s;
      },
      removeProperty(k) {
        props.delete(k);
        if (k === "font-size") fontSizeVal = "";
      },
      getPropertyValue(k) { return props.get(k) || ""; },
    };
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const dataset = {};
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: makeStyle(),
      dataset,
      children,
      listeners,
      scrollTop: 0, scrollHeight: 100, clientHeight: 100,
      scrollWidth: 100, clientWidth: 100, scrollLeft: 0,
      offsetWidth: 100, offsetHeight: 30,
      value: "",
      checked: false,
      disabled: false,
      tabIndex: 0,
      title: "",
      parentNode: null,
      get firstChild() { return children[0] || null; },
      get lastChild() { return children[children.length - 1] || null; },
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
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          dataset[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          delete dataset[camel];
        }
      },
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
  const setHeadName = makeEl("", "div");
  setHeadName.className = "head-name";
  const paneSettings = byId.get("pane-settings");
  const setHead = makeEl("", "header");
  setHead.className = "head";
  setHead.append(setHeadName);
  paneSettings.append(setHead, byId.get("set-page"));

  paneChat.append(chatHead, byId.get("msgs"), byId.get("composer"));
  byId.get("composer").append(cinputEl);
  byId.get("mainpane").append(byId.get("pane-empty"), paneChat, paneSettings);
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
      if (sel === "#pane-settings .head-name") return setHeadName;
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
    innerWidth: 1280,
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

  return { ctx, Look: ctx.Look, hooks, rootEl, bodyEl, document: docObj, byId, ready };
}

// =========================================================================
// 1. Look defaults, normalization, strictHex & CSS injection blocking
// =========================================================================
test("1) Look defaults, normalize và chặn CSS injection qua strictHex", () => {
  const { Look, rootEl, setHistory } = createLookOnlyVm();
  const def = Look.get();
  assert.equal(def.bubble_style, "solid");
  assert.equal(def.bubble_alpha, 55);
  assert.equal(def.text_shadow, false);
  for (const k of COLOR_KEYS) {
    assert.equal(def[k], "", `mặc định ${k} phải là chuỗi rỗng`);
  }
  assert.equal(rootEl.dataset.bstyle, "solid");
  assert.equal(rootEl.dataset.tshadow, "0");

  // Các giá trị độc hại / sai định dạng phải bị chặn hoàn toàn
  const badColors = [
    "url(https://evil.example/x)",
    "#112233;background:red",
    "red",
    "#fff",
    "#12345g",
    "rgb(1,2,3)",
    123456,
    null,
    undefined,
  ];
  for (const bad of badColors) {
    assert.equal(Look.strictHex(bad), "", `strictHex phải từ chối ${String(bad)}`);
    const rawIn = { bubble_style: "invalid_style", bubble_alpha: 150, text_shadow: "yes" };
    for (const k of COLOR_KEYS) rawIn[k] = bad;
    const norm = Look.normalize(rawIn);
    assert.equal(norm.bubble_style, "solid");
    assert.equal(norm.bubble_alpha, 55);
    assert.equal(norm.text_shadow, false);
    for (const k of COLOR_KEYS) assert.equal(norm[k], "");
  }

  // Gọi Look.set / Look.apply với giá trị độc hại không bao giờ truyền vào style.setProperty
  setHistory.length = 0;
  const patch = {};
  for (const k of COLOR_KEYS) patch[k] = "#112233;background:red";
  Look.set(patch);
  Look.apply({ theme: "light", accent: "ralo", c_text: "url(javascript:alert(1))", c_quote: "expression(1)" }, rootEl);
  for (const [prop, val] of setHistory) {
    assert.ok(!val.includes("background:red") && !val.includes("url(") && !val.includes("expression("), `không được chèn ${prop}: ${val}`);
  }
  for (const vName of Object.values(Look.COLOR_VARS)) {
    assert.equal(rootEl.style.getPropertyValue(vName), "");
  }
  assert.equal(rootEl.style.getPropertyValue("--u-quote-rgb"), "");

  // Biên số nguyên cho bubble_alpha
  assert.equal(Look.normalize({ bubble_alpha: 0 }).bubble_alpha, 0);
  assert.equal(Look.normalize({ bubble_alpha: 100 }).bubble_alpha, 100);
  assert.equal(Look.normalize({ bubble_alpha: -1 }).bubble_alpha, 55);
  assert.equal(Look.normalize({ bubble_alpha: 55.5 }).bubble_alpha, 55);
  assert.equal(Look.normalize({ bubble_alpha: "55" }).bubble_alpha, 55);
  assert.equal(Look.normalize({ bubble_alpha: NaN }).bubble_alpha, 55);
});

// =========================================================================
// 2. Applying & removing all 8 custom color CSS properties
// =========================================================================
test("2) Đặt và xoá cả 8 biến màu --u-* cùng --u-quote-rgb", () => {
  const { Look, rootEl } = createLookOnlyVm();
  const sample = {
    c_text: "#112233",
    c_text_out: "#445566",
    c_mention: "#aa11bb",
    c_link: "#0077cc",
    c_quote: "#1a2b3c",
    c_meta: "#778899",
    c_bubble_in: "#fefefe",
    c_bubble_out: "#eeddcc",
  };
  Look.set(sample);

  assert.equal(rootEl.style.getPropertyValue("--u-text"), "#112233");
  assert.equal(rootEl.style.getPropertyValue("--u-text-out"), "#445566");
  assert.equal(rootEl.style.getPropertyValue("--u-mention"), "#aa11bb");
  assert.equal(rootEl.style.getPropertyValue("--u-link"), "#0077cc");
  assert.equal(rootEl.style.getPropertyValue("--u-quote"), "#1a2b3c");
  assert.equal(rootEl.style.getPropertyValue("--u-quote-rgb"), "26, 43, 60");
  assert.equal(rootEl.style.getPropertyValue("--u-meta"), "#778899");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-in"), "#fefefe");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-out"), "#eeddcc");

  // Xoá từng biến khi đặt lại ""
  const clearPatch = {};
  for (const k of COLOR_KEYS) clearPatch[k] = "";
  Look.set(clearPatch);
  for (const vName of Object.values(Look.COLOR_VARS)) {
    assert.equal(rootEl.style.getPropertyValue(vName), "", `${vName} phải được removeProperty`);
  }
  assert.equal(rootEl.style.getPropertyValue("--u-quote-rgb"), "");
});

// =========================================================================
// 3. All 3 bubble styles (solid, glass, clear) + text_shadow behavior
// =========================================================================
test("3) Cả 3 kiểu ô tin (solid, glass, clear), dataset và --u-bubble-* / --u-tshadow*", () => {
  const { Look, rootEl } = createLookOnlyVm();

  // solid (mặc định)
  assert.equal(rootEl.dataset.bstyle, "solid");
  assert.equal(rootEl.dataset.tshadow, "0");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-alpha"), "");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-in-rgb"), "");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-out-rgb"), "");

  // glass
  Look.set({ theme: "dark", bubble_style: "glass", bubble_alpha: 65 });
  assert.equal(rootEl.dataset.bstyle, "glass");
  assert.equal(rootEl.dataset.tshadow, "0");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-alpha"), "0.65");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-in-rgb"), "28, 37, 50"); // #1c2532 của dark
  assert.ok(/^\d+, \d+, \d+$/.test(rootEl.style.getPropertyValue("--u-bubble-out-rgb")));

  // clear tự bật text_shadow = true mặc định
  Look.set({ bubble_style: "clear" });
  assert.equal(Look.get().bubble_style, "clear");
  assert.equal(Look.get().text_shadow, true);
  assert.equal(rootEl.dataset.bstyle, "clear");
  assert.equal(rootEl.dataset.tshadow, "1");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-alpha"), "");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-in-rgb"), "");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-out-rgb"), "");

  // Cho phép tắt rõ ràng text_shadow trong clear
  Look.set({ text_shadow: false });
  assert.equal(Look.get().text_shadow, false);
  assert.equal(rootEl.dataset.tshadow, "0");
  // Normalize cũng tôn trọng text_shadow: false tường minh trên clear, và true khi vắng mặt
  assert.equal(Look.normalize({ bubble_style: "clear" }).text_shadow, true);
  assert.equal(Look.normalize({ bubble_style: "clear", text_shadow: false }).text_shadow, false);

  // Chữ sáng -> bóng tối; chữ tối -> bóng sáng
  Look.set({ bubble_style: "clear", text_shadow: true, c_text: "#f8fafc", c_text_out: "#111827" });
  assert.match(rootEl.style.getPropertyValue("--u-tshadow"), /rgba\(0, 0, 0/);
  assert.match(rootEl.style.getPropertyValue("--u-tshadow-out"), /rgba\(255, 255, 255/);

  // Rời clear sang solid khi không chỉ định text_shadow -> tự tắt text_shadow
  Look.set({ bubble_style: "solid" });
  assert.equal(Look.get().text_shadow, false);
  assert.equal(rootEl.dataset.bstyle, "solid");
  assert.equal(rootEl.dataset.tshadow, "0");
  assert.equal(rootEl.style.getPropertyValue("--u-tshadow"), "");
  assert.equal(rootEl.style.getPropertyValue("--u-tshadow-out"), "");
});

// =========================================================================
// 4. Theme switching independence
// =========================================================================
test("4) Đổi chủ đề giữ nguyên màu riêng, bubble_style và bubble_alpha; tự cập nhật RGB glass khi chưa đặt màu riêng", () => {
  const { Look, rootEl } = createLookOnlyVm();
  Look.set({
    theme: "light",
    bubble_style: "glass",
    bubble_alpha: 42,
    c_text: "#223344",
    c_quote: "#cc5500",
    c_link: "#0055aa",
  });

  const expectedInRgb = {
    light: "255, 255, 255",
    dark: "28, 37, 50",
    midnight: "18, 25, 37",
    sepia: "255, 250, 240",
    ocean: "255, 255, 255",
  };
  let prevOutRgb = "";
  for (const th of ["light", "dark", "midnight", "sepia", "ocean"]) {
    Look.set({ theme: th });
    const cur = Look.get();
    assert.equal(cur.c_text, "#223344", `đổi sang ${th} phải giữ c_text`);
    assert.equal(cur.c_quote, "#cc5500", `đổi sang ${th} phải giữ c_quote`);
    assert.equal(cur.c_link, "#0055aa", `đổi sang ${th} phải giữ c_link`);
    assert.equal(cur.bubble_style, "glass");
    assert.equal(cur.bubble_alpha, 42);
    assert.equal(rootEl.style.getPropertyValue("--u-text"), "#223344");
    assert.equal(rootEl.style.getPropertyValue("--u-bubble-in-rgb"), expectedInRgb[th]);
    const outRgb = rootEl.style.getPropertyValue("--u-bubble-out-rgb");
    assert.ok(/^\d+, \d+, \d+$/.test(outRgb));
    if (th === "dark") assert.notEqual(outRgb, prevOutRgb);
    prevOutRgb = outRgb;
  }

  // Khi người dùng tự đặt c_bubble_in / c_bubble_out, glass dùng đúng màu đó qua các chủ đề
  Look.set({ c_bubble_in: "#123456", c_bubble_out: "#654321", theme: "midnight" });
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-in-rgb"), "18, 52, 86");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-out-rgb"), "101, 67, 33");
  Look.set({ theme: "ocean" });
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-in-rgb"), "18, 52, 86");
  assert.equal(rootEl.style.getPropertyValue("--u-bubble-out-rgb"), "101, 67, 33");
});

// =========================================================================
// 5. Real setUi() UI interaction test in VM
// =========================================================================
test("5) Tương tác thật trên setUi() trong app.js: live preview, Ô tin nhắn, Màu riêng và Đặt lại", async () => {
  const storage = {};
  const server = createMockServer();
  const page = createPageVm({ storage, server });
  await page.ready();

  page.hooks.S.tab = "settings";
  page.hooks.S.setSec = "ui";
  page.hooks.S.setOpen = true;

  const uiSec = await page.hooks.setUi();
  const textAll = uiSec.textContent;
  assert.ok(textAll.includes("Ô tin nhắn"), "phải có mục Ô tin nhắn");
  assert.ok(textAll.includes("Màu riêng"), "phải có mục Màu riêng");

  // Live preview
  const preview = uiSec.querySelector("#look-preview");
  assert.ok(preview, "phải có #look-preview");
  assert.ok(preview.classList.contains("look-preview"));
  assert.ok(preview.querySelector(".msg.in .bub .quote"), "preview phải có .msg.in .bub .quote");
  assert.ok(preview.querySelector(".msg.in .bub .mention"), "preview phải có .mention");
  assert.ok(preview.querySelector(".msg.in .rchips .rpill.mine"), "preview phải có .rpill.mine");
  assert.ok(preview.querySelector(".msg.in .rchips .rquick"), "preview phải có .rquick");
  assert.ok(preview.querySelector(".msg.out .bub"), "preview phải có .msg.out .bub");
  const prevLink = preview.querySelector(".msg.in .bub a");
  assert.ok(prevLink, "preview phải có thẻ a");
  assert.ok(!/^https?:/i.test(prevLink.getAttribute("href") || ""), "link preview không dùng http/https cứng");

  // Segmented controls & slider & checkbox
  const bstyleSeg = uiSec.querySelector("#look-bstyle");
  const alphaWrap = uiSec.querySelector("#look-balpha-wrap");
  const alphaIn = uiSec.querySelector("#look-balpha");
  const alphaVal = uiSec.querySelector("#look-balpha-val");
  const tsIn = uiSec.querySelector("#look-tshadow");
  assert.ok(bstyleSeg && alphaWrap && alphaIn && alphaVal && tsIn);
  assert.equal(alphaWrap.hidden, true, "mặc định solid phải ẩn thanh độ đục");
  assert.equal(tsIn.checked, false);

  // Bấm Kính mờ
  const btnGlass = bstyleSeg.querySelector('button[data-bstyle="glass"]');
  btnGlass.click();
  assert.equal(page.Look.get().bubble_style, "glass");
  assert.equal(page.rootEl.dataset.bstyle, "glass");
  assert.equal(btnGlass.getAttribute("aria-pressed"), "true");
  assert.equal(bstyleSeg.querySelector('button[data-bstyle="solid"]').getAttribute("aria-pressed"), "false");
  assert.equal(alphaWrap.hidden, false, "chọn Kính mờ phải hiện thanh độ đục");

  // Kéo slider độ đục
  alphaIn.value = "72";
  alphaIn.dispatchEvent({ type: "input", target: alphaIn });
  assert.equal(page.Look.get().bubble_alpha, 72);
  assert.equal(alphaVal.textContent, "72%");
  assert.equal(page.rootEl.style.getPropertyValue("--u-bubble-alpha"), "0.72");

  // Bấm Trong suốt -> tự bật bóng chữ & ẩn độ đục
  const btnClear = bstyleSeg.querySelector('button[data-bstyle="clear"]');
  btnClear.click();
  assert.equal(page.Look.get().bubble_style, "clear");
  assert.equal(page.Look.get().text_shadow, true);
  assert.equal(page.rootEl.dataset.bstyle, "clear");
  assert.equal(page.rootEl.dataset.tshadow, "1");
  assert.equal(alphaWrap.hidden, true);
  assert.equal(tsIn.checked, true);

  // Tắt bóng chữ bằng checkbox
  tsIn.checked = false;
  tsIn.dispatchEvent({ type: "change", target: tsIn });
  assert.equal(page.Look.get().text_shadow, false);
  assert.equal(page.rootEl.dataset.tshadow, "0");

  // Chọn và đặt lại màu riêng
  for (const k of COLOR_KEYS) {
    const inp = uiSec.querySelector(`#look-${k}`);
    const valSpan = uiSec.querySelector(`#look-${k}-val`);
    const resetBtn = uiSec.querySelector(`#look-${k}-reset`);
    assert.ok(inp && valSpan && resetBtn, `phải có đủ bộ điều khiển cho ${k}`);
    assert.equal(valSpan.textContent, "Theo chủ đề");
    assert.equal(resetBtn.disabled, true);
  }

  const cTextIn = uiSec.querySelector("#look-c_text");
  const cTextVal = uiSec.querySelector("#look-c_text-val");
  const cTextReset = uiSec.querySelector("#look-c_text-reset");
  cTextIn.value = "#12ab34";
  cTextIn.dispatchEvent({ type: "input", target: cTextIn });
  assert.equal(page.Look.get().c_text, "#12ab34");
  assert.equal(page.rootEl.style.getPropertyValue("--u-text"), "#12ab34");
  assert.equal(cTextVal.textContent, "#12ab34");
  assert.equal(cTextReset.disabled, false);

  cTextReset.click();
  assert.equal(page.Look.get().c_text, "");
  assert.equal(page.rootEl.style.getPropertyValue("--u-text"), "");
  assert.equal(cTextVal.textContent, "Theo chủ đề");
  assert.equal(cTextReset.disabled, true);
  assert.equal(cTextIn.value, "#141824");

  // Đổi màu một khoá rồi bấm #look-reset ("Đặt lại giao diện")
  cTextIn.value = "#abcdef";
  cTextIn.dispatchEvent({ type: "input", target: cTextIn });
  const resetAllBtn = uiSec.querySelector("#look-reset");
  assert.ok(resetAllBtn);
  resetAllBtn.click();
  assert.equal(page.Look.get().bubble_style, "solid");
  assert.equal(page.Look.get().bubble_alpha, 55);
  assert.equal(page.Look.get().text_shadow, false);
  assert.equal(page.Look.get().c_text, "");
  assert.equal(page.rootEl.dataset.bstyle, "solid");
  assert.equal(page.rootEl.dataset.tshadow, "0");
  assert.equal(page.rootEl.style.getPropertyValue("--u-text"), "");
});

// =========================================================================
// 6. Static parity contract check: store.rs, look.js, app.css
// =========================================================================
test("6) Hợp đồng tĩnh src/store.rs, static/zalo/look.js và static/zalo/app.css", () => {
  // look.js không dùng color-mix(
  assert.ok(!lookSrc.includes("color-mix("), "look.js không được chứa color-mix(");

  // look.js DEFAULT & COLOR_KEYS khớp
  const { Look } = createLookOnlyVm();
  assert.equal(Look.DEFAULT.bubble_style, "solid");
  assert.equal(Look.DEFAULT.bubble_alpha, 55);
  assert.equal(Look.DEFAULT.text_shadow, false);
  assert.deepEqual(Array.from(Look.COLOR_KEYS), COLOR_KEYS);
  assert.deepEqual(Array.from(Look.OPTS.bubble_style, (p) => p[0]), ["solid", "glass", "clear"]);

  // store.rs kiểm tra đủ 11 khoá mới
  for (const key of ["bubble_style", "bubble_alpha", "text_shadow", ...COLOR_KEYS]) {
    assert.ok(storeRsSrc.includes(`"${key}"`), `src/store.rs phải kiểm tra hợp lệ cho ${key}`);
  }
  assert.match(storeRsSrc, /"solid"\s*\|\s*"glass"\s*\|\s*"clear"/);

  // app.css có các biến --u-* dự phòng, quy tắc data-bstyle / data-tshadow và -webkit-backdrop-filter trước backdrop-filter
  for (const cssVar of [
    "--u-text", "--u-text-out", "--u-mention", "--u-link", "--u-quote", "--u-quote-rgb",
    "--u-meta", "--u-bubble-in", "--u-bubble-out", "--u-bubble-alpha", "--u-bubble-in-rgb", "--u-bubble-out-rgb",
    "--u-tshadow", "--u-tshadow-out",
  ]) {
    assert.ok(appCssSrc.includes(cssVar), `app.css phải dùng ${cssVar}`);
  }
  assert.match(appCssSrc, /:root\[data-bstyle="glass"\]/);
  assert.match(appCssSrc, /:root\[data-bstyle="clear"\]/);
  assert.match(appCssSrc, /:root\[data-tshadow="1"\]/);
  assert.ok(appCssSrc.includes(".look-preview") && appCssSrc.includes(".look-colors") && appCssSrc.includes(".look-crow"));

  // Mọi backdrop-filter trong khối bstyle (glass/clear) đều có -webkit-backdrop-filter đứng ngay trước
  const bstyleSectionStart = appCssSrc.indexOf(':root[data-bstyle="glass"]');
  assert.ok(bstyleSectionStart >= 0);
  const bstyleSection = appCssSrc.slice(bstyleSectionStart);
  const stdRe = /(^|[^-])backdrop-filter\s*:/g;
  let m;
  let checkedCount = 0;
  while ((m = stdRe.exec(bstyleSection)) !== null) {
    checkedCount++;
    const before = bstyleSection.slice(Math.max(0, m.index - 120), m.index);
    assert.match(before, /-webkit-backdrop-filter\s*:[^;]+;\s*$/, "app.css phải đặt -webkit-backdrop-filter ngay trước backdrop-filter");
  }
  assert.ok(checkedCount >= 3, "phải có các quy tắc backdrop-filter trong khối bstyle của app.css");
});

// =========================================================================
// 7. Search highlight (search-hit & search-cur) across solid, glass, clear
// =========================================================================
test("7) Trạng thái tìm kiếm search-hit và search-cur hoạt động trên cả 3 kiểu ô tin (solid, glass, clear)", () => {
  // 1. solid: dùng --u-bubble-in / --u-bubble-out với màu chủ đề dự phòng
  assert.match(
    appCssSrc,
    /\.msg\.search-hit\s+\.bub\s*\{[^}]*background:\s*linear-gradient\([^;}]+?\),\s*var\(--u-bubble-in,\s*var\(--bubble-in\)\)/
  );
  assert.match(
    appCssSrc,
    /\.msg\.out\.search-hit\s+\.bub\s*\{[^}]*background:\s*linear-gradient\([^;}]+?\),\s*var\(--u-bubble-out,\s*var\(--bubble-out\)\)/
  );

  // 2. glass: nằm sau :root[data-bstyle="glass"] .msg.out .bub và trước :root[data-bstyle="clear"]
  const glassStart = appCssSrc.indexOf(':root[data-bstyle="glass"] .bub');
  const clearStart = appCssSrc.indexOf(':root[data-bstyle="clear"] .bub');
  assert.ok(glassStart >= 0 && clearStart > glassStart);
  const glassBlock = appCssSrc.slice(glassStart, clearStart);
  const glassOutIdx = glassBlock.indexOf(':root[data-bstyle="glass"] .msg.out .bub');
  assert.ok(glassOutIdx >= 0);
  const glassTail = glassBlock.slice(glassOutIdx);

  assert.match(
    glassTail,
    /:root\[data-bstyle="glass"\]\s+\.msg\.search-hit\s+\.bub\s*\{[^}]*background:\s*linear-gradient\([^;}]+?\),\s*rgba\(var\(--u-bubble-in-rgb,\s*var\(--surface-rgb\)\),\s*var\(--u-bubble-alpha,\s*\.55\)\)/
  );
  assert.match(
    glassTail,
    /:root\[data-bstyle="glass"\]\s+\.msg\.out\.search-hit\s+\.bub\s*\{[^}]*background:\s*linear-gradient\([^;}]+?\),\s*rgba\(var\(--u-bubble-out-rgb,\s*var\(--accent-rgb\)\),\s*var\(--u-bubble-alpha,\s*\.55\)\)/
  );
  assert.match(
    glassTail,
    /:root\[data-bstyle="glass"\]\s+\.msg\.search-cur\s+\.bub,\s*:root\[data-bstyle="glass"\]\s+\.msg\.out\.search-cur\s+\.bub\s*\{[^}]*outline:\s*2px\s+solid\s+var\(--accent\)[^}]*box-shadow:\s*0\s+0\s+0\s+0\.1875rem\s+rgba\(var\(--accent-rgb\),\s*\.28\)/
  );

  // 3. clear: nằm sau :root[data-bstyle="clear"] .bub và khôi phục outline + box-shadow cho search-cur
  const tshadowStart = appCssSrc.indexOf(':root[data-tshadow="1"]');
  assert.ok(tshadowStart > clearStart);
  const clearBlock = appCssSrc.slice(clearStart, tshadowStart);

  assert.match(
    clearBlock,
    /:root\[data-bstyle="clear"\]\s+\.msg\.search-hit\s+\.bub\s*\{[^}]*background:\s*rgba\(var\(--accent-rgb\),\s*\.18\)/
  );
  assert.match(
    clearBlock,
    /:root\[data-bstyle="clear"\]\s+\.msg\.out\.search-hit\s+\.bub\s*\{[^}]*background:\s*rgba\(var\(--accent-rgb\),\s*\.22\)/
  );
  assert.match(
    clearBlock,
    /:root\[data-bstyle="clear"\]\s+\.msg\.search-cur\s+\.bub,\s*:root\[data-bstyle="clear"\]\s+\.msg\.out\.search-cur\s+\.bub\s*\{[^}]*outline:\s*2px\s+solid\s+var\(--accent\)[^}]*box-shadow:\s*0\s+0\s+0\s+0\.1875rem\s+rgba\(var\(--accent-rgb\),\s*\.28\)/
  );
});
