// Kiểm thử cỡ chữ toàn cục (fsize) + co giãn tự động theo màn hình + lưu bền theo tài khoản:
// Chạy mã thật static/zalo/look.js + wallpaper.js + app.js trong VM với DOM giả, localStorage bền,
// matchMedia/innerWidth động, sự kiện resize/pagehide và máy chủ giả chuẩn store.rs + receive.rs.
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
const callCssPath = path.join(ROOT, "static", "zalo", "call.css");
const storeRsPath = path.join(ROOT, "src", "store.rs");

const lookSrc = fs.readFileSync(lookPath, "utf8");
const wallpaperSrc = fs.readFileSync(wallpaperPath, "utf8");
const appSrc = fs.readFileSync(appPath, "utf8");
const appCssSrc = fs.readFileSync(appCssPath, "utf8");
const callCssSrc = fs.readFileSync(callCssPath, "utf8");
const storeRsSrc = fs.readFileSync(storeRsPath, "utf8");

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

function createMockServer(opts = {}) {
  const accounts = {};
  for (const [uid, info] of Object.entries(opts.accounts || {
    "root-111": { login: true, name: "Tài khoản chính" },
    "sub-222": { login: true, name: "Tài khoản phụ" },
  })) {
    accounts[uid] = { uid, login: true, name: uid, ...info };
  }
  const state = {
    defaultUid: opts.defaultUid || "root-111",
    accounts,
    appearanceByAccount: Object.assign(
      { "root-111": {}, "sub-222": {} },
      structuredClone(opts.appearanceByAccount || {}),
    ),
    wallpapersByAccount: Object.assign(
      { "root-111": { chats: {}, default: null }, "sub-222": { chats: {}, default: null } },
      structuredClone(opts.wallpapersByAccount || {}),
    ),
    fetchCalls: [],
    inFlight: 0,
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
    state.fetchCalls.push({ method, url: urlStr, body: parsedBody, keepalive });
    state.inFlight++;

    try {
      const urlObj = new URL(urlStr, "http://localhost");
      const pathname = urlObj.pathname;

      if (state.onRequest) {
        const custom = await state.onRequest({ method, pathname, url: urlStr, urlObj, body: parsedBody, keepalive, state, jsonRes });
        if (custom) return custom;
      }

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
            delete clean.account;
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
            return jsonRes(200, { ok: true, settings: state.wallpapersByAccount[uid] || { chats: {}, default: null } });
          }
        }
        if (pathname === "/api/settings/wallpapers/pack") return jsonRes(200, { ok: true, files: [] });
        if (pathname === "/api/settings/wallpapers/tele") return jsonRes(200, { ok: true, items: [] });
        if (pathname === "/api/settings/theme_sync") return jsonRes(200, { ok: true, enabled: true });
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

function createPageVm({
  storage,
  server,
  innerWidth = 1440,
  coarse = false,
  isCallPage = false,
  lookCode = lookSrc,
  appCode = appSrc,
} = {}) {
  const byId = new Map();
  const winListeners = new Map();
  const docListeners = new Map();
  let viewportWidth = innerWidth;
  let coarsePointer = Boolean(coarse);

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
  if (isCallPage) bodyEl.classList.add("callpage");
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
    get innerWidth() { return viewportWidth; },
    set innerWidth(w) { viewportWidth = Number(w); },
    innerHeight: 900,
    location: { pathname: "/", href: "http://localhost/", host: "localhost", search: "", hash: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: (q) => ({
      matches: String(q).includes("pointer: coarse") ? coarsePointer : false,
      addEventListener() {},
      removeEventListener() {},
    }),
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
  vm.runInContext(lookCode, ctx, { filename: lookPath });
  vm.runInContext(wallpaperSrc, ctx, { filename: wallpaperPath });
  vm.runInContext(appCode, ctx, { filename: appPath });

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
    hooks,
    rootEl,
    bodyEl,
    document: docObj,
    byId,
    ready,
    setViewport({ width, coarse: c } = {}) {
      if (typeof width === "number") viewportWidth = width;
      if (typeof c === "boolean") coarsePointer = c;
    },
    fireResize() {
      ctx.dispatchEvent({ type: "resize" });
    },
    firePageHide() {
      ctx.dispatchEvent({ type: "pagehide" });
    },
  };
}

// =========================================================================
// a) Mức đặt tay (sm / md / lg / xl) + aria-pressed + data-bp + chuẩn hoá
// =========================================================================
test("a) Đặt tay sm/md/lg/xl qua nút #set-fsize & Look.set() đổi ngay fontSize, data-fsize, aria-pressed và tính lại data-bp", async () => {
  const storage = {};
  const server = createMockServer({ defaultUid: "root-111" });
  const page = createPageVm({ storage, server, innerWidth: 1100, coarse: false });
  await page.ready();

  const expected = [
    ["sm", "14px", "mid"],   // eff = 1100 / (14/16) = 1257.14 -> mid
    ["md", "16px", "mid"],   // eff = 1100 / 1 = 1100 -> mid
    ["lg", "18px", "mid"],   // eff = 1100 / 1.125 = 977.78 -> mid
    ["xl", "20px", "phone"], // eff = 1100 / 1.25 = 880 <= 900 -> phone
  ];

  // Mở trang cài đặt Giao diện để bấm trực tiếp các nút trong #set-fsize
  page.hooks.S.tab = "settings";
  page.hooks.S.setSec = "ui";
  page.hooks.S.setOpen = true;

  for (const [id, px, bp] of expected) {
    const uiSection = await page.hooks.setUi();
    const fsizeGroup = uiSection.querySelector("#set-fsize");
    assert.ok(fsizeGroup, "#set-fsize phải tồn tại trong setUi()");
    const btn = fsizeGroup.querySelector(`button[data-fsize="${id}"]`);
    assert.ok(btn, `phải có nút button[data-fsize="${id}"]`);
    btn.click();

    assert.equal(page.Look.get().fsize, id);
    assert.equal(page.rootEl.dataset.fsize, id);
    assert.equal(page.rootEl.style.fontSize, px);
    assert.equal(page.rootEl.style.getPropertyValue("font-size"), px);
    assert.equal(page.rootEl.dataset.bp, bp);

    // Sau khi click, renderSettings("set-ui") chạy bất đồng bộ để cập nhật aria-pressed trên #set-page
    await sleep(20);
    const rerendered = page.byId.get("set-page").querySelector("#set-fsize");
    assert.ok(rerendered, "#set-fsize phải được vẽ lại trong #set-page");
    for (const b of rerendered.querySelectorAll("button[data-fsize]")) {
      const bid = b.getAttribute("data-fsize");
      assert.equal(b.getAttribute("aria-pressed"), String(bid === id), `aria-pressed của nút ${bid}`);
    }
  }

  // Gọi Look.set({ fsize }) trực tiếp và kiểm tra chuẩn hoá giá trị lạ về "auto"
  page.Look.set({ fsize: "sm" });
  page.hooks.applyScale();
  assert.equal(page.rootEl.dataset.fsize, "sm");
  assert.equal(page.rootEl.style.fontSize, "14px");

  page.Look.set({ fsize: "huge" });
  assert.equal(page.Look.get().fsize, "auto", "giá trị fsize lạ phải chuẩn hoá an toàn về 'auto'");
  const normObj = page.Look.normalize({ fsize: 18 });
  assert.equal(normObj.fsize, "auto", "fsize kiểu số phải chuẩn hoá về 'auto'");
});

// =========================================================================
// b) Chế độ Tự động (fsize: "auto") theo độ rộng màn hình + resize + reset
// =========================================================================
test("b) Chế độ auto tính đúng cỡ chữ cho phone/coarse/laptop/FHD/2K, cập nhật khi resize và Look.reset() về auto", async () => {
  const storage = {};
  const server = createMockServer({ defaultUid: "root-111" });
  const page = createPageVm({ storage, server, innerWidth: 360, coarse: false });
  await page.ready();

  // Phone 360px (không coarse) -> 15.04px, data-bp="phone"
  assert.equal(page.Look.get().fsize, "auto");
  assert.equal(page.rootEl.style.fontSize, "15.04px");
  assert.equal(page.rootEl.dataset.bp, "phone");

  // Phone 390px (không coarse) -> 16.00px, data-bp="phone"
  page.setViewport({ width: 390, coarse: false });
  page.hooks.applyScale();
  assert.equal(page.rootEl.style.fontSize, "16.00px");
  assert.equal(page.rootEl.dataset.bp, "phone");

  // Phone 390px với (pointer: coarse) -> 16.96px, data-bp="phone"
  page.setViewport({ width: 390, coarse: true });
  page.hooks.applyScale();
  assert.equal(page.rootEl.style.fontSize, "16.96px");
  assert.equal(page.rootEl.dataset.bp, "phone");
  assert.equal(page.rootEl.dataset.dev, "touch");

  // Laptop 1366px -> 16.30px, data-bp="wide"
  page.setViewport({ width: 1366, coarse: false });
  page.hooks.applyScale();
  assert.equal(page.rootEl.style.fontSize, "16.30px");
  assert.equal(page.rootEl.dataset.bp, "wide");
  assert.equal(page.rootEl.dataset.dev, "pointer");

  // Desktop FHD 1920px -> 17.96px, data-bp="wide"
  page.setViewport({ width: 1920, coarse: false });
  page.hooks.applyScale();
  assert.equal(page.rootEl.style.fontSize, "17.96px");
  assert.equal(page.rootEl.dataset.bp, "wide");

  // Wide/2K 2560px -> kẹp tối đa 18.00px, data-bp="wide"
  page.setViewport({ width: 2560, coarse: false });
  page.hooks.applyScale();
  assert.equal(page.rootEl.style.fontSize, "18.00px");
  assert.equal(page.rootEl.dataset.bp, "wide");

  // Thay đổi innerWidth và bắn sự kiện resize (>130ms debounce) -> tự cập nhật động
  page.ctx.innerWidth = 360;
  page.fireResize();
  await sleep(160);
  assert.equal(page.rootEl.style.fontSize, "15.04px");
  assert.equal(page.rootEl.dataset.bp, "phone");

  // Đặt tay sang "xl" rồi gọi Look.reset() -> quay về "auto"
  page.Look.set({ fsize: "xl" });
  page.hooks.applyScale();
  assert.equal(page.rootEl.dataset.fsize, "xl");
  assert.equal(page.rootEl.style.fontSize, "20px");

  page.Look.reset();
  page.hooks.applyScale();
  assert.equal(page.Look.get().fsize, "auto");
  assert.equal(page.rootEl.dataset.fsize, "auto");
  assert.equal(page.rootEl.style.fontSize, "15.04px");
});

// =========================================================================
// c) Lưu bền & tải lại trang (localStorage + /api/settings/appearance + pagehide)
// =========================================================================
test("c) Chọn 'lg' ghi localStorage, flush pagehide keepalive, F5 khôi phục 'lg' (18px), trình duyệt mới nhận 'xl' (20px) từ server", async () => {
  const storage = {};
  const server = createMockServer({ defaultUid: "root-111" });
  const vm1 = createPageVm({ storage, server, innerWidth: 1366 });
  await vm1.ready();

  // Chọn "lg" trong setUi()
  const ui1 = await vm1.hooks.setUi();
  const btnLg = ui1.querySelector('#set-fsize button[data-fsize="lg"]');
  assert.ok(btnLg);
  btnLg.click();

  // Kiểm tra localStorage ghi ngay
  const savedLocal = JSON.parse(storage["zalo-look"]);
  assert.equal(savedLocal.fsize, "lg");

  // Bắn pagehide ngay để flush keepalive: true trước khi timer 150ms kịp chạy
  vm1.firePageHide();
  await sleep(20);
  const keepalivePost = server.state.fetchCalls.find(
    (c) => c.method === "POST" && c.url === "/api/settings/appearance?account=root-111" && c.keepalive === true,
  );
  assert.ok(keepalivePost, "pagehide phải flush ngay POST /api/settings/appearance với keepalive: true");
  assert.equal(keepalivePost.body.fsize, "lg");
  assert.equal(server.state.appearanceByAccount["root-111"].fsize, "lg");

  // F5: VM mới dùng chung localStorage + mock server -> khôi phục "lg" / "18px"
  const vmReload = createPageVm({ storage, server, innerWidth: 1366 });
  // Ngay trước khi boot() hoàn tất, Look đã vẽ từ localStorage
  assert.equal(vmReload.Look.get().fsize, "lg");
  assert.equal(vmReload.rootEl.dataset.fsize, "lg");
  assert.equal(vmReload.rootEl.style.fontSize, "18px");

  await vmReload.ready();
  assert.equal(vmReload.Look.get().fsize, "lg");
  assert.equal(vmReload.rootEl.dataset.fsize, "lg");
  assert.equal(vmReload.rootEl.style.fontSize, "18px");

  // Trình duyệt khác (localStorage trống) với máy chủ đang lưu "xl" -> GET khôi phục "xl" (20px) và cập nhật data-bp
  // Tại innerWidth = 1100: eff = 1100 / (20/16) = 880 <= 900 -> data-bp phải chuyển thành "phone"
  server.state.appearanceByAccount["root-111"].fsize = "xl";
  const otherBrowserStorage = {};
  const vmOther = createPageVm({ storage: otherBrowserStorage, server, innerWidth: 1100 });
  await vmOther.ready();
  assert.equal(vmOther.Look.get().fsize, "xl");
  assert.equal(vmOther.rootEl.dataset.fsize, "xl");
  assert.equal(vmOther.rootEl.style.fontSize, "20px");
  assert.equal(vmOther.rootEl.dataset.bp, "phone");
});

// =========================================================================
// d) Kiểm tra hợp đồng tĩnh CSS & Rust (app.css, call.css, store.rs)
// =========================================================================
test("d) Hợp đồng tĩnh app.css, call.css và src/store.rs khớp với Look.OPTS.fsize", () => {
  // app.css
  assert.match(appCssSrc, /html\s*\{\s*font-size:\s*clamp\(16px,\s*calc\(12\.2px\s*\+\s*0\.3vw\),\s*18px\);\s*\}/);
  assert.match(appCssSrc, /html\[data-bp="phone"\]\s*\{\s*font-size:\s*16px;\s*\}/);
  for (const [k, px] of [["sm", "14px"], ["md", "16px"], ["lg", "18px"], ["xl", "20px"]]) {
    const re = new RegExp(`:root\\[data-fsize="${k}"\\]\\s*\\{\\s*font-size:\\s*${px};\\s*\\}`);
    assert.match(appCssSrc, re, `app.css phải có :root[data-fsize="${k}"] { font-size: ${px}; }`);
  }
  assert.match(appCssSrc, /\.bub\s*\{[^}]*font-size:\s*var\(--chat-fs,\s*0\.9375rem\);/);

  // Bảo vệ chống tràn cho .seg, .emoji, .ep-tabs, .stickers, .rxpop, .pop
  assert.match(appCssSrc, /\.seg\s*\{[^}]*flex-wrap:\s*wrap;[^}]*max-width:\s*100%/);
  assert.match(appCssSrc, /\.emoji\s*\{[^}]*max-width:\s*calc\(100vw\s*-\s*1\.5rem\)/);
  assert.match(appCssSrc, /\.ep-tabs\s*\{[^}]*overflow-x:\s*auto/);
  assert.match(appCssSrc, /\.stickers\s*\{[^}]*max-width:\s*calc\(100vw\s*-\s*1\.5rem\)/);
  assert.match(appCssSrc, /\.rxpop\s*\{[^}]*max-width:\s*calc\(100vw\s*-\s*1rem\)/);
  assert.match(appCssSrc, /\.pop\s*\{[^}]*max-width:\s*calc\(100vw\s*-\s*1rem\)/);

  // call.css: giữ nguyên 16px cho cửa sổ cuộc gọi tách rời
  assert.match(callCssSrc, /html:has\(body\.callpage\)\s*\{\s*font-size:\s*16px;\s*\}/);

  // src/store.rs: CHOICES có đúng 8 phần tử và fsize khớp Look.OPTS.fsize
  const choicesM = /const\s+CHOICES:\s*\[\(&str,\s*&\[&str\]\);\s*8\]\s*=\s*\[([\s\S]*?)\];/.exec(storeRsSrc);
  assert.ok(choicesM, "src/store.rs phải khai báo const CHOICES: [(&str, &[&str]); 8]");
  const tupleMatches = [...choicesM[1].matchAll(/\("([^"]+)",\s*&\[([^\]]+)\]\)/g)];
  assert.equal(tupleMatches.length, 8, "CHOICES phải có đúng 8 tuple");
  const fsizeTuple = tupleMatches.find((m) => m[1] === "fsize");
  assert.ok(fsizeTuple, "CHOICES phải chứa tuple fsize");
  const rustFsize = fsizeTuple[2].split(",").map((s) => s.trim().replace(/^"|"$/g, ""));

  // Lấy Look.OPTS.fsize từ look.js (chuyển sang Array của realm hiện tại để deepEqual)
  const probeVm = createPageVm({ storage: {}, server: createMockServer() });
  const jsFsize = Array.from(probeVm.Look.OPTS.fsize, (pair) => String(pair[0]));
  assert.deepEqual(rustFsize, jsFsize, "Danh sách fsize trong store.rs phải khớp Look.OPTS.fsize");
});

// =========================================================================
// e) Mutation tests: đột biến app.js làm gãy setScale hoặc applyScale phải fail
// =========================================================================
test("e) Mutation test: xoá Look.set({ fsize: next }) hoặc root.style.fontSize = pxStr trong app.js phải bị phát hiện", async () => {
  // Đột biến 1: bỏ Look.set({ fsize: next }) trong setScale
  const mut1 = appSrc.replace(
    /if\s*\(window\.Look\s*&&\s*typeof\s+Look\.set\s*===\s*"function"\)\s*\{\s*Look\.set\(\{\s*fsize:\s*next\s*\}\);\s*\}/,
    "/* mutated: Look.set removed */",
  );
  assert.notEqual(mut1, appSrc, "phải tìm thấy đoạn Look.set({ fsize: next }) trong app.js để đột biến");

  const storage1 = {};
  const server1 = createMockServer({ defaultUid: "root-111" });
  const vmMut1 = createPageVm({ storage: storage1, server: server1, appCode: mut1 });
  await vmMut1.ready();
  vmMut1.hooks.setScale("lg");
  assert.notEqual(vmMut1.Look.get().fsize, "lg", "Khi mất Look.set({ fsize: next }), Look.get().fsize không được cập nhật thành 'lg'");
  assert.notEqual(vmMut1.rootEl.style.fontSize, "18px", "Khi mất Look.set({ fsize: next }), cỡ chữ không đổi sang 18px");

  // Đột biến 2: bỏ root.style.fontSize = pxStr (và setProperty) trong applyScale
  const mut2 = appSrc
    .replace(
      /if\s*\(root\.style\s*&&\s*typeof\s+root\.style\.setProperty\s*===\s*"function"\)\s*root\.style\.setProperty\("font-size",\s*pxStr\);/,
      "/* mutated: setProperty removed */",
    )
    .replace(
      /root\.style\.fontSize\s*=\s*pxStr;/,
      "/* mutated: fontSize removed */",
    );
  assert.notEqual(mut2, appSrc, "phải tìm thấy đoạn gán root.style.fontSize trong app.js để đột biến");

  const storage2 = {};
  const server2 = createMockServer({ defaultUid: "root-111" });
  const vmMut2 = createPageVm({ storage: storage2, server: server2, innerWidth: 360, appCode: mut2 });
  await vmMut2.ready();
  vmMut2.ctx.innerWidth = 1920;
  vmMut2.hooks.applyScale();
  assert.notEqual(vmMut2.rootEl.style.fontSize, "17.96px", "Khi mất gán fontSize trong applyScale, resize 1920px không cập nhật root.style.fontSize");
});
