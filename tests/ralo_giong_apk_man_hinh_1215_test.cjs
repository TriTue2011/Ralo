"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const errorsJs = read("static/zalo/errors.js");
const emojiDataJs = read("static/zalo/emoji-data.js");
const emojiJs = read("static/zalo/emoji.js");
const aiChatJs = read("static/zalo/ai-chat.js");
const appJs = read("static/zalo/app.js");
const appCss = read("static/zalo/app.css");

const flush = async (ticks = 16) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function createVm(options = {}) {
  const byId = new Map();
  const fetchCalls = [];
  const timers = new Map();
  let nextTimerId = 1;
  let nowMs = 1765704600000;
  let rootEl = null;
  let bodyEl = null;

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
        const expected = m[2] ?? m[3] ?? m[4];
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
      const tokens = grp.replace(/\s*>\s*/g, " > ").split(/\s+/).filter(Boolean);
      if (!tokens.length) continue;
      if (!matchesCompound(el, tokens[tokens.length - 1])) continue;
      let idx = tokens.length - 2;
      let cur = el.parentElement;
      let ok = true;
      while (idx >= 0) {
        if (tokens[idx] === ">") {
          idx--;
          if (idx < 0 || !cur || !matchesCompound(cur, tokens[idx])) { ok = false; break; }
          cur = cur.parentElement;
          idx--;
        } else {
          while (cur && !matchesCompound(cur, tokens[idx])) cur = cur.parentElement;
          if (!cur) { ok = false; break; }
          cur = cur.parentElement;
          idx--;
        }
      }
      if (ok) return true;
    }
    return false;
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const captureListeners = {};
    const bubbleListeners = {};
    const children = [];
    let elId = id || "";
    let val = "";
    const datasetStore = {};
    const datasetProxy = new Proxy(datasetStore, {
      set(target, prop, value) {
        const s = String(value);
        target[prop] = s;
        attrs["data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())] = s;
        return true;
      },
      deleteProperty(target, prop) {
        delete target[prop];
        delete attrs["data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())];
        return true;
      },
    });
    const el = {
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "", setProperty(k, v) { this[k] = v; } },
      dataset: datasetProxy,
      children,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      hidden: false,
      checked: false,
      disabled: false,
      isConnected: true,
      parentElement: null,
      parentNode: null,
      get id() { return elId; },
      set id(v) {
        if (elId && byId.get(elId) === el) byId.delete(elId);
        elId = String(v || "");
        if (elId) byId.set(elId, el);
      },
      get value() { return val; },
      set value(v) { val = String(v == null ? "" : v); },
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
      },
      get className() { return [...classes].join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = [...classes].join(" ");
      },
      setAttribute(k, v) {
        const s = String(v);
        attrs[k] = s;
        if (k === "id") el.id = s;
        if (k === "class") el.className = s;
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          datasetStore[camel] = s;
        }
      },
      getAttribute(k) {
        if (k === "id") return elId || null;
        if (k === "class") return el.className || null;
        return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
      },
      hasAttribute(k) { return el.getAttribute(k) !== null; },
      removeAttribute(k) {
        delete attrs[k];
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          delete datasetStore[camel];
        }
      },
      addEventListener(type, fn, cap) {
        const isCap = typeof cap === "object" ? Boolean(cap && cap.capture) : Boolean(cap);
        const map = isCap ? captureListeners : bubbleListeners;
        (map[type] = map[type] || []).push(fn);
      },
      removeEventListener(type, fn, cap) {
        const isCap = typeof cap === "object" ? Boolean(cap && cap.capture) : Boolean(cap);
        const map = isCap ? captureListeners : bubbleListeners;
        map[type] = (map[type] || []).filter((f) => f !== fn);
      },
      dispatchEvent(ev) {
        const e = Object.assign({ type: "", target: el, currentTarget: el, bubbles: true, defaultPrevented: false, cancelBubble: false }, ev);
        e.preventDefault = () => { e.defaultPrevented = true; };
        e.stopPropagation = () => { e.cancelBubble = true; };
        e.stopImmediatePropagation = () => { e.cancelBubble = true; };
        for (const fn of [...(captureListeners[e.type] || [])]) { if (e.cancelBubble) break; fn.call(el, e); }
        if (e.type === "click" && typeof el.onclick === "function") el.onclick(e);
        if (e.type === "input" && typeof el.oninput === "function") el.oninput(e);
        if (e.type === "change" && typeof el.onchange === "function") el.onchange(e);
        if (e.type === "contextmenu" && typeof el.oncontextmenu === "function") el.oncontextmenu(e);
        if (e.type === "keydown" && typeof el.onkeydown === "function") el.onkeydown(e);
        if (e.type === "pointerdown" && typeof el.onpointerdown === "function") el.onpointerdown(e);
        if (e.type === "dragstart" && typeof el.ondragstart === "function") el.ondragstart(e);
        if (e.type === "dragover" && typeof el.ondragover === "function") el.ondragover(e);
        if (e.type === "drop" && typeof el.ondrop === "function") el.ondrop(e);
        for (const fn of [...(bubbleListeners[e.type] || [])]) { if (e.cancelBubble) break; fn.call(el, e); }
        return !e.defaultPrevented;
      },
      click() { return el.dispatchEvent({ type: "click" }); },
      focus() { doc.activeElement = el; },
      blur() {},
      scrollIntoView() {},
      getBoundingClientRect() {
        const idx = el.parentElement && Array.isArray(el.parentElement.children) ? el.parentElement.children.indexOf(el) : 0;
        const top = idx * 48;
        return { top, bottom: top + 48, left: 0, right: 320, width: 320, height: 48 };
      },
      closest(sel) {
        let cur = el;
        while (cur) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      querySelectorAll(sel) {
        const out = [];
        const walk = (node) => {
          for (const ch of node.children || []) {
            if (ch && ch.nodeType === 1) {
              if (matchesSelector(ch, sel)) out.push(ch);
              walk(ch);
            }
          }
        };
        walk(el);
        return out;
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const ch of [...c.children]) el.appendChild(ch);
          c.children.length = 0;
          return c;
        }
        if (c.parentElement && c.parentElement !== el) c.parentElement.removeChild(c);
        if (typeof c === "object") {
          c.parentElement = el;
          c.parentNode = el;
          c.isConnected = el.isConnected;
          if (c.id) byId.set(c.id, c);
        }
        children.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const ch of [...c.children]) el.insertBefore(ch, ref);
          c.children.length = 0;
          return c;
        }
        const curIdx = children.indexOf(c);
        if (curIdx >= 0) children.splice(curIdx, 1);
        if (typeof c === "object") {
          c.parentElement = el;
          c.parentNode = el;
          c.isConnected = el.isConnected;
          if (c.id) byId.set(c.id, c);
        }
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, c);
        else children.push(c);
        return c;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) children.splice(idx, 1);
        if (c && typeof c === "object") {
          c.parentElement = null;
          c.parentNode = null;
        }
        return c;
      },
      append(...xs) {
        for (const x of xs.flat()) {
          if (x == null || x === false) continue;
          el.appendChild(typeof x === "object" ? x : { nodeType: 3, textContent: String(x) });
        }
      },
      prepend(...xs) {
        for (let i = xs.length - 1; i >= 0; i--) {
          const x = xs[i];
          if (x == null || x === false) continue;
          el.insertBefore(typeof x === "object" ? x : { nodeType: 3, textContent: String(x) }, children[0] || null);
        }
      },
      replaceChildren(...xs) {
        for (const c of children) if (c && typeof c === "object") { c.parentElement = null; c.parentNode = null; }
        children.length = 0;
        el.append(...xs);
      },
      remove() {
        const unregisterIds = (node) => {
          if (!node || typeof node !== "object") return;
          node.isConnected = false;
          if (node.id && byId.get(node.id) === node) byId.delete(node.id);
          for (const ch of node.children || []) unregisterIds(ch);
        };
        unregisterIds(el);
        if (el.parentElement) el.parentElement.removeChild(el);
      },
      replaceWith(...xs) {
        const p = el.parentElement;
        if (!p) return;
        for (const x of xs.flat()) {
          if (x == null || x === false) continue;
          p.insertBefore(typeof x === "object" ? x : { nodeType: 3, textContent: String(x) }, el);
        }
        el.remove();
      },
      get firstChild() { return children[0] || null; },
      get textContent() {
        return children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
      },
      set textContent(s) {
        children.length = 0;
        if (s != null && s !== "") children.push({ nodeType: 3, textContent: String(s) });
      },
      get innerHTML() { return el.textContent; },
      set innerHTML(s) {
        children.length = 0;
        if (s != null && s !== "") children.push({ nodeType: 3, textContent: String(s) });
      },
    };
    if (elId) byId.set(elId, el);
    return el;
  }

  rootEl = makeEl("", "html");
  rootEl.dataset.bp = options.bp || "phone";
  rootEl.dataset.dev = "touch";
  bodyEl = makeEl("", "body");
  rootEl.appendChild(bodyEl);

  const neededIds = [
    "app", "rail", "me-btn", "listcol", "q", "btn-reload", "btn-list-plus", "chips", "list",
    "list-foot", "session-badges", "session-badge-pc", "session-badge-phone",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-chat-search", "btn-call", "btn-video", "btn-info", "btn-report",
    "chat-search", "chat-search-in", "chat-search-count", "chat-search-more", "chat-search-prev", "chat-search-next", "chat-search-close",
    "chat-notice", "msgs-stage", "msgs", "btn-scroll-bottom", "scroll-down-badge", "selbar",
    "composer", "file-in", "img-in", "btn-ttl", "ttl-chip", "btn-auto-delete", "btn-more",
    "btn-img", "btn-attach", "btn-sticker", "btn-rec", "btn-quickmsg", "btn-thread-svc", "btn-ai-assist",
    "ttl-pop", "ttl-close", "tu-xoa-sau", "ttl-apply", "ralo-ttl-num", "ralo-ttl-unit", "ralo-ttl-mode",
    "ralo-ttl-send-btn", "ralo-ttl-rule-btn", "ralo-ttl-clear-btn",
    "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-page", "contacts-title", "pane-calls", "calls-page", "calls-sub",
    "pane-feed", "feed-page", "feed-sub", "btn-feed-refresh",
    "pane-discover", "discover-page", "pane-timeline", "timeline-page", "timeline-sub", "btn-timeline-bell", "dot-timeline-bell", "btn-timeline-refresh",
    "pane-services", "svc-page", "svc-title", "svc-sub",
    "pane-cloud", "cloud-page", "cloud-sub",
    "pane-notifications", "notif-page", "notif-sub", "btn-notif-refresh",
    "pane-settings", "set-page",
    "info", "vidwin", "callcard", "qr", "qr-switch", "qr-choose", "qr-web", "qr-pc", "qr-mobile",
    "qr-scan", "qr-client-badge", "qr-slot", "qr-status", "qr-back", "qr-again", "qr-add-host", "toast",
    "dot-chats", "dot-calls", "dot-discover", "dot-timeline", "dot-notifications", "btn-me-tab", "btn-features", "btn-cog",
  ];
  for (const id of neededIds) bodyEl.appendChild(makeEl(id, id === "q" ? "input" : id === "list" ? "ul" : "div"));
  const paneChat = byId.get("pane-chat");
  const chatHead = makeEl("", "header");
  chatHead.classList.add("head");
  const headMain = makeEl("", "div");
  headMain.classList.add("head-main");
  headMain.append(byId.get("chat-name"), byId.get("chat-sub"));
  chatHead.append(byId.get("chat-back"), byId.get("chat-av"), headMain, byId.get("btn-chat-search"), byId.get("btn-call"), byId.get("btn-video"), byId.get("btn-info"), byId.get("btn-report"));
  const composerEl = byId.get("composer");
  const cinputEl = makeEl("", "div");
  cinputEl.classList.add("cinput");
  cinputEl.append(byId.get("btn-font"), byId.get("msg-in"), byId.get("btn-emoji"), byId.get("btn-send"), byId.get("btn-like"));
  composerEl.append(cinputEl, byId.get("ttl-pop"));
  paneChat.append(chatHead, byId.get("chat-search"), byId.get("chat-notice"), byId.get("msgs-stage"), byId.get("selbar"), composerEl);
  byId.get("msgs-stage").append(byId.get("msgs"), byId.get("btn-scroll-bottom"));
  const searchWrap = makeEl("", "div");
  searchWrap.classList.add("search");
  searchWrap.append(byId.get("q"));
  const searchBar = makeEl("", "div");
  searchBar.classList.add("searchbar");
  searchBar.append(searchWrap, byId.get("btn-reload"), byId.get("btn-list-plus"));
  const listHead = makeEl("", "div");
  listHead.classList.add("list-head");
  listHead.append(searchBar, byId.get("chips"));
  byId.get("listcol").append(listHead, byId.get("list"), byId.get("list-foot"));
  const appEl = byId.get("app");
  appEl.dataset.tab = "chats";
  appEl.dataset.pane = "list";
  appEl.dataset.info = "off";
  byId.get("pane-chat").classList.add("pane");
  byId.get("pane-empty").classList.add("pane", "on");

  const docCapture = {};
  const docBubble = {};
  const doc = {
    documentElement: rootEl,
    body: bodyEl,
    activeElement: null,
    hidden: false,
    getElementById(id) { return byId.get(id) || null; },
    createElement(tag) { return makeEl("", tag); },
    createElementNS(_ns, tag) { return makeEl("", tag); },
    createDocumentFragment() { return makeEl("", "#fragment"); },
    createTextNode(t) { return { nodeType: 3, textContent: String(t == null ? "" : t) }; },
    querySelectorAll(sel) { return bodyEl.querySelectorAll(sel); },
    querySelector(sel) { return bodyEl.querySelector(sel); },
    addEventListener(type, fn, cap) {
      const map = cap ? docCapture : docBubble;
      (map[type] = map[type] || []).push(fn);
    },
    removeEventListener(type, fn, cap) {
      const map = cap ? docCapture : docBubble;
      map[type] = (map[type] || []).filter((f) => f !== fn);
    },
    dispatchEvent(ev) {
      const e = Object.assign({ type: "", target: doc.body, defaultPrevented: false, cancelBubble: false }, ev);
      e.preventDefault = () => { e.defaultPrevented = true; };
      e.stopPropagation = () => { e.cancelBubble = true; };
      e.stopImmediatePropagation = () => { e.cancelBubble = true; };
      for (const fn of [...(docCapture[e.type] || [])]) { if (e.cancelBubble) break; fn(e); }
      for (const fn of [...(docBubble[e.type] || [])]) { if (e.cancelBubble) break; fn(e); }
      return !e.defaultPrevented;
    },
  };

  const winListeners = {};
  const historyStack = [{ state: null, hash: "" }];
  let historyIdx = 0;

  const sandbox = {
    window: null,
    document: doc,
    navigator: { userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)", clipboard: { writeText: async () => {} }, mediaDevices: null },
    location: { href: "http://127.0.0.1:8095/", origin: "http://127.0.0.1:8095", pathname: "/", hash: "" },
    history: {
      get state() { return historyStack[historyIdx].state; },
      pushState(st, _t, url) {
        historyStack.splice(historyIdx + 1);
        const h = typeof url === "string" && url.includes("#") ? url.slice(url.indexOf("#")) : "";
        historyStack.push({ state: st, hash: h });
        historyIdx = historyStack.length - 1;
        sandbox.location.hash = h;
      },
      replaceState(st, _t, url) {
        const h = typeof url === "string" && url.includes("#") ? url.slice(url.indexOf("#")) : "";
        historyStack[historyIdx] = { state: st, hash: h };
        sandbox.location.hash = h;
      },
      back() {
        if (historyIdx <= 0) return;
        historyIdx--;
        sandbox.location.hash = historyStack[historyIdx].hash;
        for (const fn of [...(winListeners.popstate || [])]) fn({ state: historyStack[historyIdx].state });
      },
    },
    localStorage: { _m: new Map(), getItem(k) { return this._m.has(k) ? this._m.get(k) : null; }, setItem(k, v) { this._m.set(k, String(v)); }, removeItem(k) { this._m.delete(k); } },
    sessionStorage: { _m: new Map(), getItem(k) { return this._m.has(k) ? this._m.get(k) : null; }, setItem(k, v) { this._m.set(k, String(v)); }, removeItem(k) { this._m.delete(k); } },
    EventSource: class { constructor() {} addEventListener() {} close() {} },
    MutationObserver: class { observe() {} disconnect() {} },
    Notification: { permission: "default" },
    URL,
    URLSearchParams,
    Date: class extends Date {
      constructor(...a) { super(...(a.length ? a : [nowMs])); }
      static now() { return nowMs; }
    },
    Math, JSON, Object, Array, Map, Set, String, Number, Boolean, RegExp, Error, Promise,
    parseInt, parseFloat, isNaN, isFinite, encodeURIComponent, decodeURIComponent,
    setTimeout(fn, delay) { const id = nextTimerId++; timers.set(id, { fn, delay: Number(delay) || 0 }); return id; },
    clearTimeout(id) { timers.delete(id); },
    setInterval() { return nextTimerId++; },
    clearInterval() {},
    requestAnimationFrame(fn) { return sandbox.setTimeout(fn, 0); },
    cancelAnimationFrame(id) { sandbox.clearTimeout(id); },
    fetch: async (url, init = {}) => {
      const cleanUrl = String(url).split("?")[0];
      const bodyObj = init.body && typeof init.body === "string" ? JSON.parse(init.body) : null;
      fetchCalls.push({ url: String(url), cleanUrl, method: init.method || "GET", body: bodyObj });
      if (options.fetchHandler) {
        const res = await options.fetchHandler(cleanUrl, init, bodyObj, String(url));
        if (res !== undefined) return { ok: true, status: 200, json: async () => res, text: async () => JSON.stringify(res) };
      }
      if (cleanUrl === "/api/status") {
        const stRes = { ok: true, uid: "100", login: true, session_mode: options.accountMode || "mobile" };
        return { ok: true, status: 200, json: async () => stRes, text: async () => JSON.stringify(stRes) };
      }
      if (cleanUrl === "/api/app/status") {
        const appRes = { ok: true, logged_in: true };
        return { ok: true, status: 200, json: async () => appRes, text: async () => JSON.stringify(appRes) };
      }
      if (cleanUrl === "/api/privacy/status") {
        const privRes = { ok: true, locked: false };
        return { ok: true, status: 200, json: async () => privRes, text: async () => JSON.stringify(privRes) };
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }), text: async () => '{"ok":true}' };
    },
    addEventListener(t, fn) { (winListeners[t] = winListeners[t] || []).push(fn); },
    removeEventListener(t, fn) { winListeners[t] = (winListeners[t] || []).filter((f) => f !== fn); },
    innerWidth: 348,
    innerHeight: 780,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
  };
  sandbox.window = sandbox;
  let hooks = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hooks = h; };

  vm.createContext(sandbox);
  for (const [name, src] of [
    ["errors.js", errorsJs],
    ["emoji-data.js", emojiDataJs],
    ["emoji.js", emojiJs],
    ["ai-chat.js", aiChatJs],
    ["app.js", appJs],
  ]) {
    vm.runInContext(src, sandbox, { filename: name });
  }
  hooks.S.uid = "100";
  hooks.S.me = { id: "100", name: "Tôi" };
  hooks.S.accountMode = options.accountMode || "mobile";
  hooks.S.ready = true;
  return {
    hooks, byId, doc, rootEl, bodyEl, fetchCalls, timers, historyStack, sandbox,
    runTimersMinDelay(minDelay = 0) {
      for (const [id, t] of [...timers.entries()]) {
        if (t.delay >= minDelay) {
          timers.delete(id);
          t.fn();
        }
      }
    },
  };
}

test("1. Trang thông tin (1-1 & nhóm): công tắc .tog, bỏ Ghim hội thoại, giữ đủ Tiện ích Ralo & CSS đúng cột", async () => {
  const env = createVm({
    fetchHandler: async (url) => {
      if (url === "/api/svc/get_group_info") {
        return { gridInfoMap: { g9001: { groupId: "g9001", name: "AI Camera", creatorId: "100", adminIds: [], memberIds: ["100", "201"] } } };
      }
      if (url === "/api/svc/get_mute") return { groupChatEntries: [], chatEntries: [] };
      if (url === "/api/svc/get_hidden_conversations") return { threads: [] };
      if (url === "/api/svc/get_group_link") return { enabled: 0, link: "" };
      if (url === "/api/svc/get_list_board") return { items: [] };
      if (url === "/api/svc/get_auto_delete_chat") return { convers: [] };
      return undefined;
    },
  });
  const peer = { type: "user", id: "201", name: "Bot Thử" };
  env.hooks.S.people.set("201", peer);
  env.hooks.openThread(peer);
  await flush();
  env.byId.get("btn-info").click();
  await flush();

  const infoBox = env.byId.get("info");
  assert.equal(infoBox.textContent.includes("Ghim hội thoại"), false, "Không còn Ghim hội thoại trong trang Thông tin 1-1");
  const switches = infoBox.querySelectorAll('input[type="checkbox"][role="switch"]');
  assert.ok(switches.length >= 2);
  for (const sw of switches) {
    assert.ok(sw.classList.contains("tog"), "Công tắc phải có class .tog kiểu APK");
  }
  assert.ok(infoBox.querySelector(".apk-ralo-sec"));
  for (const label of ["AI tự trả lời", "Trợ lý AI", "Xuất hội thoại", "Home Assistant & Webhook", "Sao lưu & Google Drive", "Tự xoá của Ralo"]) {
    assert.ok(infoBox.textContent.includes(label), "Phải giữ tính năng riêng Ralo: " + label);
  }

  // Kiểm tra trang con Sắp xếp và phân loại cũng không còn Ghim hội thoại
  const orgBtn = infoBox.querySelectorAll("button").find((b) => b.textContent.includes("Sắp xếp và phân loại"));
  assert.ok(orgBtn);
  orgBtn.click();
  assert.equal(env.hooks.S.infoSub, "organize");
  assert.equal(infoBox.textContent.includes("Ghim hội thoại"), false, "Sắp xếp và phân loại không còn Ghim hội thoại");

  // Kiểm tra nhóm cũng không còn Ghim hội thoại
  const grp = { type: "group", id: "g9001", name: "AI Camera", member_count: 2 };
  env.hooks.openThread(grp);
  await flush();
  env.byId.get("btn-info").click();
  await flush();
  assert.equal(infoBox.textContent.includes("Ghim hội thoại"), false, "Thông tin nhóm không còn Ghim hội thoại");

  // CSS specificity & không cắt "Chưa hỗ trợ" / "Chưa nâng cấp" ở khổ 348px chữ 18.8px
  assert.match(appCss, /\.irow\s*>\s*\.apk-row-ic,\s*\.apk-row\s*>\s*\.apk-row-ic\s*\{[^}]*flex:\s*0 0 1\.5rem;/);
  assert.match(appCss, /\.irow\s*>\s*\.apk-row-main,\s*\.apk-row\s*>\s*\.apk-row-main\s*\{[^}]*flex:\s*1 1 auto;/);
  assert.match(appCss, /\.irow\s*>\s*\.apk-row-val,\s*\.apk-row\s*>\s*\.apk-row-val\s*\{[^}]*max-width:\s*none;[^}]*white-space:\s*nowrap;[^}]*margin-left:\s*0;/);
  assert.match(appCss, /html\[data-bp="phone"\]\s*\.apk-row\s*\{\s*gap:\s*0\.375rem;\s*\}/);
  assert.match(appCss, /@media\s*\(max-width:\s*480px\)\s*\{[\s\S]*\.apk-row-lbl\s*\{\s*font-size:\s*0\.875rem;\s*\}[\s\S]*\.apk-row-val\s*\{\s*font-size:\s*0\.75rem;\s*margin-left:\s*0;\s*\}/);
  assert.match(appCss, /\.irow input\[type=checkbox\]:not\(\.tog\)/);
  assert.match(appCss, /\.irow input\.tog\s*\{/);
});

test("2. Menu nhấn giữ / chuột phải hàng danh sách chat: Ghim & Bỏ ghim hội thoại", async () => {
  let pinnedSetPayload = null;
  let pinList = [];
  const env = createVm({
    fetchHandler: async (url, _init, body) => {
      if (url === "/api/svc/set_pinned_conversation") {
        pinnedSetPayload = body;
        pinList = body && body.pinned ? ["u201"] : [];
        return { ok: true };
      }
      if (url === "/api/svc/get_pin_conversations") return { conversations: pinList };
      return undefined;
    },
  });
  const peer = { type: "user", id: "201", name: "Bot Thử" };
  env.hooks.S.people.set("201", peer);
  env.hooks.S.conv["user|201"] = { thread_type: "user", thread_id: "201", name: "Bot Thử", unread: 2, count: 1, last_ts: 1765704600 };
  env.hooks.renderList();

  const rowBtn = env.byId.get("list").querySelector("button.row");
  assert.ok(rowBtn);
  // Mô phỏng nhấn giữ 500ms trên mobile
  rowBtn.dispatchEvent({ type: "touchstart", touches: [{ clientX: 50, clientY: 100 }] });
  env.runTimersMinDelay(450);

  let dlg = env.doc.getElementById("conv-ctx-dlg");
  assert.ok(dlg, "Nhấn giữ phải mở #conv-ctx-dlg");
  assert.ok(dlg.classList.contains("conv-ctx-dlg"));
  assert.ok(dlg.querySelector(".conv-ctx-sheet"));
  const pinItem = dlg.querySelectorAll(".conv-ctx-item").find((b) => b.textContent.includes("Ghim hội thoại"));
  assert.ok(pinItem, "Phải có mục Ghim hội thoại trong menu nhấn giữ");
  pinItem.click();
  await flush();

  assert.equal(pinnedSetPayload.pinned, true);
  assert.equal(env.hooks.S.pins.has("user|201"), true);

  // Mở bằng contextmenu -> hiện "Bỏ ghim hội thoại"
  rowBtn.dispatchEvent({ type: "contextmenu" });
  dlg = env.doc.getElementById("conv-ctx-dlg");
  assert.ok(dlg);
  const unpinItem = dlg.querySelectorAll(".conv-ctx-item").find((b) => b.textContent.includes("Bỏ ghim hội thoại"));
  assert.ok(unpinItem);
  unpinItem.click();
  await flush();
  assert.equal(pinnedSetPayload.pinned, false);
  assert.equal(env.hooks.S.pins.has("user|201"), false);
});

test("3. Ghim tin: 1 tin vẫn có nút mở rộng, giữ thứ tự server, Chỉnh sửa danh sách ghim (đổi thứ tự + ⊖ + XONG), tin hệ thống có Xem", async () => {
  const unpinCalls = [];
  const reorderCalls = [];
  let pinItems = [
    { id: "p1", createTime: 100, type: 2, emoji: "📌", params: JSON.stringify({ title: "Tin ghim đầu", senderName: "Bot Thử", global_msg_id: "g1", client_msg_id: "c1" }) },
    { id: "p2", createTime: 200, type: 2, emoji: "📌", params: JSON.stringify({ title: "Tin ghim hai", senderName: "Nguyễn Thử", global_msg_id: "g2", client_msg_id: "c2" }) },
  ];
  const env = createVm({
    fetchHandler: async (url, _init, body) => {
      if (url === "/api/svc/get_list_pin_topics") return { ok: true, data: { boardVersion: 55, items: pinItems } };
      if (url === "/api/thread/g9001/unpin") {
        unpinCalls.push(body);
        pinItems = pinItems.filter((x) => String(x.id) !== String(body.topic_id));
        return { ok: true };
      }
      if (url === "/api/thread/g9001/pins/reorder") {
        reorderCalls.push(body);
        return { ok: true };
      }
      return undefined;
    },
  });

  const grp = { type: "group", id: "g9001", name: "AI Camera" };
  env.hooks.openThread(grp);
  await flush();

  // Kiểm tra giữ thứ tự server (p1 createTime 100 đứng trước p2 createTime 200)
  assert.equal(env.hooks.S.groupPins[0].id, "p1", "Không được sort đè thứ tự từ server");
  assert.equal(env.hooks.S.groupPins[1].id, "p2");

  // Bấm mở rộng -> Chỉnh sửa -> mở #edit-pin-dlg
  const bar = env.hooks.getPinBar();
  bar.querySelector(".pin-btn-more").click();
  const editBtn = bar.querySelector(".pin-btn-edit");
  assert.ok(editBtn, "Danh sách ghim phải có nút Chỉnh sửa");
  editBtn.click();

  const editDlg = env.doc.getElementById("edit-pin-dlg");
  assert.ok(editDlg);
  assert.ok(editDlg.querySelector(".edit-pin-badge"), "Phải có huy hiệu ghim tròn cam");
  assert.ok(editDlg.textContent.includes("Chỉnh sửa danh sách ghim"));
  assert.ok(editDlg.textContent.includes("Kéo thả để sắp xếp thứ tự ghim."));

  // Đổi chỗ p1 xuống dưới p2 bằng phím ArrowDown trên .edit-pin-drag
  const firstDrag = editDlg.querySelectorAll(".edit-pin-drag")[0];
  firstDrag.dispatchEvent({ type: "keydown", key: "ArrowDown" });
  const reorderedTitles = editDlg.querySelectorAll(".edit-pin-txt").map((n) => n.textContent);
  assert.deepEqual(reorderedTitles, ["Tin ghim hai", "Tin ghim đầu"]);

  // Bấm XONG -> gọi /api/thread/g9001/pins/reorder
  editDlg.querySelector(".edit-pin-done").click();
  await flush();
  assert.equal(reorderCalls.length, 1);
  assert.equal(reorderCalls[0].board_version, 55);
  assert.deepEqual(reorderCalls[0].topics.map((t) => t.topic_id), ["p2", "p1"]);

  // Kiểm tra xoá ghim bằng ⊖ và khi chỉ còn 1 tin ghim vẫn có nút mở rộng .pin-btn-more
  bar.querySelector(".pin-btn-edit").click();
  const dlg2 = env.doc.getElementById("edit-pin-dlg");
  dlg2.querySelectorAll(".edit-pin-rm")[0].click();
  dlg2.querySelector(".edit-pin-done").click();
  await flush();
  assert.equal(unpinCalls.length, 1);
  assert.equal(unpinCalls[0].topic_id, "p1");
  assert.equal(env.hooks.S.groupPins.length, 1);
  bar.querySelector(".pin-btn-collapse").click();
  assert.ok(bar.querySelector(".pin-btn-more"), "Khi chỉ có 1 tin ghim vẫn phải hiện nút mở rộng ⌄");

  // Tin hệ thống ghim tin nhắn có icon is-pin và nút "Xem" mở danh sách ghim
  env.hooks.S.pinExpanded = false;
  const sysEl = env.hooks.buildSysMsgEl({
    _id: "sys-pin-1",
    kind: "system",
    text: "Bot Thử đã ghim tin nhắn Hệ thống đang trục trặc",
    system_event: {
      icon: "pin",
      text: "Bot Thử đã ghim tin nhắn Hệ thống đang trục trặc",
      action: { type: "open_pin_list", label: "Xem" },
    },
  }, "sig-pin-1", "k-pin-1");
  assert.ok(sysEl.classList.contains("sys-pill"));
  assert.ok(sysEl.querySelector(".sysico.is-pin"));
  const xemBtn = sysEl.querySelector(".sys-act-link");
  assert.ok(xemBtn && xemBtn.textContent === "Xem");
  xemBtn.click();
  assert.equal(env.hooks.S.pinExpanded, true);

  // Lỗi 4: get_list_pin_topics hỗn hợp (tin nhắn type 2 xen kẽ bình chọn type 3) -> reorder giữ nguyên poll9 đúng vị trí
  const mixedReorderCalls = [];
  const mixedPinItems = [
    { id: "p1", createTime: 100, type: 2, emoji: "📌", params: JSON.stringify({ title: "Tin A", senderName: "A", global_msg_id: "g1", client_msg_id: "c1" }) },
    { id: "poll9", createTime: 150, type: 3, emoji: "📊", params: JSON.stringify({ title: "Bình chọn P" }) },
    { id: "p2", createTime: 200, type: 2, emoji: "📌", params: JSON.stringify({ title: "Tin B", senderName: "B", global_msg_id: "g2", client_msg_id: "c2" }) },
  ];
  const mixedEnv = createVm({
    fetchHandler: async (url, _init, body) => {
      if (url === "/api/svc/get_list_pin_topics") return { ok: true, data: { boardVersion: 77, items: mixedPinItems } };
      if (url === "/api/thread/g9001/pins/reorder") {
        mixedReorderCalls.push(body);
        return { ok: true };
      }
      return undefined;
    },
  });
  mixedEnv.hooks.openThread({ type: "group", id: "g9001", name: "AI Camera" });
  await flush();
  const mixedBar = mixedEnv.hooks.getPinBar();
  mixedBar.querySelector(".pin-btn-more").click();
  mixedBar.querySelector(".pin-btn-edit").click();
  const mixedDlg = mixedEnv.doc.getElementById("edit-pin-dlg");
  assert.ok(mixedDlg);
  mixedDlg.querySelectorAll(".edit-pin-drag")[0].dispatchEvent({ type: "keydown", key: "ArrowDown" });
  mixedDlg.querySelector(".edit-pin-done").click();
  await flush();
  assert.equal(mixedReorderCalls.length, 1);
  assert.deepEqual(mixedReorderCalls[0].topics, [
    { topic_id: "p2", topic_type: 2 },
    { topic_id: "poll9", topic_type: 3 },
    { topic_id: "p1", topic_type: 2 },
  ]);
});

test("4. Tìm kiếm bằng mã PIN 4 số: verify qua /api/hidden/verify khi S.hiddenPinHash trống, hiện hội thoại ẩn & nút Bỏ ẩn, sửa Ctrl+K", async () => {
  let hiddenThreadsFromServer = [{ thread_id: "301", type: "user" }];
  const env = createVm({
    fetchHandler: async (url, _init, body) => {
      if (url === "/api/hidden/verify") return { ok: true, valid: body && body.pin === "2580", has_pin: true };
      if (url === "/api/svc/get_hidden_conversations") return { has_pin: true, hidden_items: hiddenThreadsFromServer };
      if (url === "/api/svc/set_hidden_conversations") {
        if (body && body.hidden === false) hiddenThreadsFromServer = [];
        return { ok: true, hidden_items: hiddenThreadsFromServer };
      }
      return undefined;
    },
  });
  const secretPeer = { type: "user", id: "301", name: "Người Bí Mật" };
  env.hooks.S.people.set("301", secretPeer);
  env.hooks.S.conv["user|301"] = { thread_type: "user", thread_id: "301", name: "Người Bí Mật", count: 0, last_ts: 1765704600 };
  env.hooks.S.hiddenPinHash = ""; // giả lập trường hợp chưa có hash cục bộ
  env.hooks.S.hiddenThreads = new Set(["user|301"]);

  // Quick Switcher (Ctrl+K) không lọc mất hội thoại ẩn khi nhập đúng PIN
  env.hooks.S.hiddenPinHash = env.hooks.md5Hex("2580");
  const qs = env.hooks.quickSwitcherItems("2580");
  assert.ok(qs.some((x) => x.id === "301"), "quickSwitcherItems phải giữ hội thoại ẩn khi nhập đúng PIN");

  // Bây giờ reset S.hiddenPinHash về "" để kiểm tra luồng verify qua /api/hidden/verify trên #q
  env.hooks.S.hiddenPinHash = "";
  const qIn = env.byId.get("q");
  qIn.value = "2580";
  qIn.dispatchEvent({ type: "input" });
  await flush(24);

  const listEl = env.byId.get("list");
  assert.ok(listEl.querySelector(".hidden-section-head"), "Phải hiện mục Hội thoại ẩn sau khi xác thực PIN");
  assert.ok(listEl.textContent.includes("Người Bí Mật"), "Phải hiện hội thoại ẩn kể cả khi count === 0");

  // Gõ TÊN người ẩn & TÊN nhóm ẩn vào #q (BO-SUNG-CHU-MAY-0720.md):
  // vẫn hiện trong kết quả tìm kiếm (không lộ nội dung tin nhắn cuối), bấm vào phải nhập PIN mới mở khoá
  const nameSearchEnv = createVm({
    fetchHandler: async (url, _init, body) => {
      if (url === "/api/hidden/verify") return { ok: true, valid: body && body.pin === "2580", has_pin: true };
      return undefined;
    },
  });
  await flush();
  const hPeer = { type: "user", id: "301", name: "Người Bí Mật" };
  const hGroup = { type: "group", id: "g999", name: "Nhóm Bí Mật", member_count: 3 };
  nameSearchEnv.hooks.S.people.set("301", hPeer);
  nameSearchEnv.hooks.S.groups = [hGroup];
  nameSearchEnv.hooks.S.conv["user|301"] = { thread_type: "user", thread_id: "301", name: "Người Bí Mật", last_text: "Nội dung tuyệt mật", count: 1, last_ts: 1765704600 };
  nameSearchEnv.hooks.S.conv["group|g999"] = { thread_type: "group", thread_id: "g999", name: "Nhóm Bí Mật", last_text: "Tin nhóm kín", count: 1, last_ts: 1765704610 };
  nameSearchEnv.hooks.S.hiddenThreads = new Set(["user|301", "group|g999"]);
  nameSearchEnv.hooks.S.hiddenPinHash = nameSearchEnv.hooks.md5Hex("2580");

  // Quick Switcher tìm theo tên nhóm ẩn -> hiện với isHiddenUnlock = false
  const qsByName = nameSearchEnv.hooks.quickSwitcherItems("Nhóm Bí Mật");
  assert.equal(qsByName.some((x) => x.id === "g999" && x.isHiddenUnlock === false), true);

  const qNameIn = nameSearchEnv.byId.get("q");
  const listNameEl = nameSearchEnv.byId.get("list");
  // Gõ tên người ẩn -> hiện tên, không lộ last_text, bấm vào -> bật #hidden-pin-dlg
  qNameIn.value = "Người Bí Mật";
  qNameIn.dispatchEvent({ type: "input" });
  assert.ok(listNameEl.textContent.includes("Người Bí Mật"), "Gõ tên người ẩn phải hiện trong kết quả tìm kiếm");
  assert.equal(listNameEl.textContent.includes("Nội dung tuyệt mật"), false, "Không lộ tin nhắn cuối của hội thoại ẩn chưa mở khoá");
  listNameEl.querySelector("button.row").click();
  assert.equal(nameSearchEnv.hooks.S.cur, null, "Chưa nhập PIN không được vào thẳng hội thoại ẩn");
  const pinDlg = nameSearchEnv.doc.getElementById("hidden-pin-dlg");
  assert.ok(pinDlg, "Bấm vào kết quả người ẩn phải mở #hidden-pin-dlg nhập PIN");
  // Nhập sai PIN -> vẫn khoá
  pinDlg.querySelector("#hidden-pin-in").value = "0000";
  pinDlg.querySelector("#hidden-pin-submit").click();
  await flush();
  assert.equal(nameSearchEnv.hooks.S.cur, null);
  // Nhập đúng PIN -> mở khoá vào chat
  pinDlg.querySelector("#hidden-pin-in").value = "2580";
  pinDlg.querySelector("#hidden-pin-submit").click();
  await flush();
  assert.equal(nameSearchEnv.hooks.S.cur && nameSearchEnv.hooks.S.cur.id, "301");

  // Rời chat về danh sách bằng toList() -> phải khoá lại hội thoại ẩn
  nameSearchEnv.hooks.toList();
  assert.equal(nameSearchEnv.hooks.S.cur, null);
  assert.equal(nameSearchEnv.hooks.S.hiddenUnlocked.size, 0, "Rời chat về danh sách phải xoá S.hiddenUnlocked");

  // Tìm lại "Người Bí Mật" trong #q và bấm vào hàng kết quả -> phải hỏi lại PIN
  qNameIn.value = "Người Bí Mật";
  qNameIn.dispatchEvent({ type: "input" });
  listNameEl.querySelector("button.row").click();
  assert.equal(nameSearchEnv.hooks.S.cur, null, "Sau toList(), bấm lại hội thoại ẩn không được mở thẳng");
  const pinDlgRe = nameSearchEnv.doc.getElementById("hidden-pin-dlg");
  assert.ok(pinDlgRe, "Sau toList(), phải hiện lại #hidden-pin-dlg");
  pinDlgRe.querySelector("#hidden-pin-in").value = "2580";
  pinDlgRe.querySelector("#hidden-pin-submit").click();
  await flush();
  assert.equal(nameSearchEnv.hooks.S.cur && nameSearchEnv.hooks.S.cur.id, "301");

  // Khi đang mở 301, chuyển sang hội thoại thường 202 bằng openThread -> 301 bị khoá lại
  const normalPeer = { type: "user", id: "202", name: "Bạn Bình Thường" };
  nameSearchEnv.hooks.S.people.set("202", normalPeer);
  nameSearchEnv.hooks.openThread(normalPeer);
  await flush();
  assert.equal(nameSearchEnv.hooks.S.cur && nameSearchEnv.hooks.S.cur.id, "202");
  assert.equal(nameSearchEnv.hooks.S.hiddenUnlocked.size, 0, "Chuyển sang hội thoại khác phải khoá lại hội thoại ẩn trước đó");
  nameSearchEnv.hooks.openThread(hPeer);
  assert.equal(nameSearchEnv.hooks.S.cur && nameSearchEnv.hooks.S.cur.id, "202", "Mở lại 301 khi đã bị khoá phải bị chặn");
  const pinDlgAfterSwitch = nameSearchEnv.doc.getElementById("hidden-pin-dlg");
  assert.ok(pinDlgAfterSwitch, "Mở lại 301 sau khi chuyển chat phải hỏi PIN");
  if (pinDlgAfterSwitch._cancel) pinDlgAfterSwitch._cancel();
  else pinDlgAfterSwitch.remove();

  // Gõ tên nhóm ẩn -> hiện tên nhóm ẩn, bấm vào -> hỏi PIN -> nhập đúng PIN mở nhóm
  nameSearchEnv.hooks.S.cur = null;
  qNameIn.value = "Nhóm Bí Mật";
  qNameIn.dispatchEvent({ type: "input" });
  assert.ok(listNameEl.textContent.includes("Nhóm Bí Mật"), "Gõ tên nhóm ẩn phải hiện trong kết quả tìm kiếm");
  assert.equal(listNameEl.textContent.includes("Tin nhóm kín"), false, "Không lộ tin nhắn cuối của nhóm ẩn");
  listNameEl.querySelector("button.row").click();
  const pinDlgGroup = nameSearchEnv.doc.getElementById("hidden-pin-dlg");
  assert.ok(pinDlgGroup, "Bấm vào nhóm ẩn phải mở #hidden-pin-dlg nhập PIN");
  pinDlgGroup.querySelector("#hidden-pin-in").value = "2580";
  pinDlgGroup.querySelector("#hidden-pin-submit").click();
  await flush();
  assert.equal(nameSearchEnv.hooks.S.cur && nameSearchEnv.hooks.S.cur.id, "g999");

  // Kiểm tra lỗi /seen hoàn tác unread và "Thông tin hội thoại" trên hội thoại ẩn đang khoá không mở Info phía sau modal PIN
  const ctxLockEnv = createVm({
    fetchHandler: async (url) => {
      if (url === "/api/thread/202/seen") return { error: "timeout" };
      return undefined;
    },
  });
  await flush();
  ctxLockEnv.hooks.S.conv["user|202"] = { thread_type: "user", thread_id: "202", name: "Hải", unread: 3, count: 1, last_ts: 1765704600 };
  ctxLockEnv.hooks.S.conv["user|201"] = { thread_type: "user", thread_id: "201", name: "Minh", unread: 0, count: 1, last_ts: 1765704500 };
  ctxLockEnv.hooks.S.hiddenThreads = new Set(["user|201"]);
  ctxLockEnv.hooks.S.hiddenPinHash = ctxLockEnv.hooks.md5Hex("1234");
  ctxLockEnv.hooks.renderList();
  const row202 = ctxLockEnv.byId.get("list").querySelector("button.row");
  assert.ok(row202);
  row202.dispatchEvent({ type: "contextmenu" });
  const ctxDlg = ctxLockEnv.doc.getElementById("conv-ctx-dlg");
  ctxDlg.querySelectorAll(".conv-ctx-item").find((b) => b.textContent.includes("Đánh dấu đã đọc")).click();
  await flush();
  assert.equal(ctxLockEnv.hooks.S.conv["user|202"].unread, 3, "Lỗi /seen phải hoàn tác unread");
  ctxLockEnv.hooks.openConvContextMenu({ type: "user", id: "201", name: "Minh" });
  ctxLockEnv.doc.getElementById("conv-ctx-dlg").querySelectorAll(".conv-ctx-item").find((b) => b.textContent.includes("Thông tin hội thoại")).click();
  assert.equal(ctxLockEnv.hooks.S.infoPage, false, "Không mở Info khi thread ẩn chưa mở khoá");

  const unhideBtn = listEl.querySelector(".hidden-unhide-btn");
  assert.ok(unhideBtn, "Phải có nút Bỏ ẩn");
  unhideBtn.click();
  await flush();
  assert.equal(env.hooks.isThreadHidden(secretPeer), false);
});

test("5. Khung chat & Tên nhóm chưa ghép: call-card, sys-pill, media-retry không đè giờ, phông var(--font), fallback Nhóm (chưa có tên)", async () => {
  const env = createVm();
  // Thẻ cuộc gọi đến (trái) & đi (phải)
  const callIn = env.hooks.buildSysMsgEl({
    _id: "c-in",
    kind: "system",
    call_record: { is_video: true, call_type: "video", missed: false, duration: 42 },
  }, "sig-c-in", "c-in");
  assert.ok(callIn.classList.contains("call-card"));
  assert.ok(callIn.classList.contains("call-in"));
  assert.equal(callIn.querySelector(".call-card-title").textContent, "Cuộc gọi video đến");
  assert.ok(callIn.querySelector(".call-card-sub").textContent.includes("0 phút 42 giây"));
  assert.equal(callIn.querySelector(".call-card-cb").textContent, "GỌI LẠI");

  // Lỗi 6: Bản ghi ĐT có text kèm duration không được hiển thị thô text; dựng tiêu đề theo loại & chiều gọi
  const phoneVidIn = env.hooks.buildSysMsgEl({
    _id: "c-pv-in",
    kind: "system",
    _out: false,
    text: "Cuộc gọi video · 1:02",
    call_record: { is_video: true, call_type: "video", missed: false, duration: 62 },
  }, "sig-pv-in", "c-pv-in");
  assert.equal(phoneVidIn.querySelector(".call-card-title").textContent, "Cuộc gọi video đến");
  assert.ok(phoneVidIn.querySelector(".call-card-sub").textContent.includes("1 phút 2 giây"));

  const phoneVidOut = env.hooks.buildSysMsgEl({
    _id: "c-pv-out",
    kind: "system",
    _out: true,
    text: "Cuộc gọi video · 1:02",
    call_record: { is_video: true, call_type: "video", missed: false, duration: 62 },
  }, "sig-pv-out", "c-pv-out");
  assert.equal(phoneVidOut.querySelector(".call-card-title").textContent, "Cuộc gọi video đi");
  assert.ok(phoneVidOut.querySelector(".call-card-sub").textContent.includes("1 phút 2 giây"));

  const phoneVoiceOut = env.hooks.buildSysMsgEl({
    _id: "c-pa-out",
    kind: "system",
    _out: true,
    text: "Cuộc gọi · 0:42",
    call_record: { is_video: false, call_type: "user", missed: false, duration: 42 },
  }, "sig-pa-out", "c-pa-out");
  assert.equal(phoneVoiceOut.querySelector(".call-card-title").textContent, "Cuộc gọi đi");
  assert.ok(phoneVoiceOut.querySelector(".call-card-sub").textContent.includes("0 phút 42 giây"));

  const phoneGroupVid = env.hooks.buildSysMsgEl({
    _id: "c-pg-vid",
    kind: "system",
    text: "Cuộc gọi video nhóm · 2:05",
    call_record: { is_video: true, call_type: "group", missed: false, duration: 125 },
  }, "sig-pg-vid", "c-pg-vid");
  assert.equal(phoneGroupVid.querySelector(".call-card-title").textContent, "Cuộc gọi video nhóm");
  assert.ok(phoneGroupVid.querySelector(".call-card-sub").textContent.includes("2 phút 5 giây"));

  // Nhóm chưa ghép có 1 người gửi "Nguyễn Thử" KHÔNG bao giờ lấy tên người gửi làm tên nhóm
  const unmappedGroup = {
    thread_type: "group",
    thread_id: "7300000000000005728",
    name: "",
    unmapped_pc_group: true,
    recent_senders: ["Nguyễn Thử"],
  };
  assert.equal(env.hooks.unmappedGroupDisplayName(unmappedGroup, { type: "group", id: "7300000000000005728" }), "Nhóm (chưa có tên)");
  assert.equal(env.hooks.displayName({ type: "group", id: "7300000000000005728", sender_name: "Nguyễn Thử" }), "Nhóm (chưa có tên)");

  // Kiểm tra CSS quan trọng cho khung chat 348px & Safari 15
  assert.match(appCss, /\.msgs\s*>\s*\.msg,\s*\.msgs\s*>\s*\.sysmsg[\s\S]*flex-shrink:\s*0;/);
  assert.match(appCss, /\.sysmsg\.call-card\s*\{[^}]*flex:\s*none;[^}]*flex-wrap:\s*nowrap;/);
  assert.match(appCss, /\.sysmsg\.sys-pill\s*\{[^}]*width:\s*fit-content;[^}]*max-width:\s*min\(86%,\s*22rem\);/);
  assert.match(appCss, /\.cinput\s+\.msg-in\.is-empty::before\s*\{[^}]*white-space:\s*nowrap;[^}]*text-overflow:\s*ellipsis;/);
  assert.match(appCss, /\.bub\.bub-media\.has-media-retry\s*>\s*\.bt\s*\{[^}]*position:\s*static;/);
  assert.match(appCss, /\.msgs\s+\.photo-cap,\s*\.msgs\s+\.media-retry[^}]*font-family:\s*var\(--font\);/);

  // Phần CSS mới thêm (sau dòng 5470) không dùng :has( hoặc color-mix(
  const tailCss = appCss.slice(appCss.indexOf("/* 6. Bảng «Chỉnh sửa danh sách ghim»"));
  assert.equal(/:has\(|color-mix\(/.test(tailCss), false, "CSS mới thêm không được dùng :has( hoặc color-mix(");
});

test("6. Điều hướng APK: nút Back .info-h.sub, openZaloTtlSettings pushNavState, Escape & Back đóng #edit-pin-dlg và #conv-ctx-dlg", async () => {
  const env = createVm();
  const grp = { type: "group", id: "g9001", name: "AI Camera" };
  env.hooks.openThread(grp);
  await flush();
  env.hooks.openZaloTtlSettings();
  assert.equal(env.hooks.S.infoPage, true);
  assert.equal(env.sandbox.location.hash, "#/group/g9001/info/server_ttl");
  env.byId.get("info").querySelector(".info-h.sub button.back").click();
  assert.equal(env.sandbox.location.hash, "#/group/g9001/info");

  env.hooks.openInfoSub(grp, "organize");
  const subBack = env.byId.get("info").querySelector(".info-h.sub button.back");
  assert.ok(subBack, "Trang con thông tin phải dùng nút icon .back kiểu APK");
  subBack.click();
  assert.equal(env.hooks.S.infoSub, null);

  // Mở #edit-pin-dlg rồi bấm Back (popstate) -> phải tự đóng
  env.hooks.openEditPinBoardSheet(grp, [{ id: "p1", type: 2, parsed: { title: "Ghim 1" } }], 1);
  assert.ok(env.doc.getElementById("edit-pin-dlg"));
  env.hooks.applyNavState({ raloNav: true, view: "info", type: "group", id: "g9001" });
  assert.equal(env.doc.getElementById("edit-pin-dlg"), null);

  // Escape đóng tuần tự: #conv-ctx-dlg -> infoPage
  env.hooks.openConvContextMenu(grp);
  assert.ok(env.doc.getElementById("conv-ctx-dlg"));
  env.hooks.handleGlobalEscape({ preventDefault() {}, stopPropagation() {} });
  assert.equal(env.doc.getElementById("conv-ctx-dlg"), null);
  assert.equal(env.hooks.S.infoPage, true);
  env.hooks.handleGlobalEscape({ preventDefault() {}, stopPropagation() {} });
  assert.equal(env.hooks.S.infoPage, false);

  // Lỗi 2: Lịch sử riêng cho Danh sách ghim (#/group/.../pins) và Chỉnh sửa ghim (#/group/.../pins/edit) với history.back()
  const pinNavEnv = createVm({
    fetchHandler: async (url) => {
      if (url === "/api/svc/get_list_pin_topics") {
        return {
          ok: true,
          data: {
            boardVersion: 12,
            items: [
              { id: "p1", createTime: 100, type: 2, emoji: "📌", params: JSON.stringify({ title: "Tin ghim 1", senderName: "An", global_msg_id: "g1", client_msg_id: "c1" }) },
              { id: "p2", createTime: 200, type: 2, emoji: "📌", params: JSON.stringify({ title: "Tin ghim 2", senderName: "Bình", global_msg_id: "g2", client_msg_id: "c2" }) },
            ],
          },
        };
      }
      return undefined;
    },
  });
  const navGrp = { type: "group", id: "g9001", name: "AI Camera" };
  pinNavEnv.hooks.openThread(navGrp);
  await flush();
  assert.equal(pinNavEnv.sandbox.location.hash, "#/group/g9001");

  const pinBar = pinNavEnv.hooks.getPinBar();
  pinBar.querySelector(".pin-btn-more").click();
  assert.equal(pinNavEnv.hooks.S.pinExpanded, true);
  assert.equal(pinNavEnv.sandbox.location.hash, "#/group/g9001/pins");

  pinBar.querySelector(".pin-btn-edit").click();
  assert.ok(pinNavEnv.doc.getElementById("edit-pin-dlg"));
  assert.equal(pinNavEnv.sandbox.location.hash, "#/group/g9001/pins/edit");

  // history.back() lần 1 -> đóng #edit-pin-dlg, giữ danh sách ghim mở
  pinNavEnv.sandbox.history.back();
  assert.equal(pinNavEnv.doc.getElementById("edit-pin-dlg"), null);
  assert.equal(pinNavEnv.hooks.S.pinExpanded, true);
  assert.equal(pinNavEnv.hooks.S.cur && pinNavEnv.hooks.S.cur.id, "g9001");
  assert.equal(pinNavEnv.sandbox.location.hash, "#/group/g9001/pins");

  // history.back() lần 2 -> thu gọn danh sách ghim, vẫn ở trong chat g9001
  pinNavEnv.sandbox.history.back();
  assert.equal(pinNavEnv.hooks.S.pinExpanded, false);
  assert.equal(pinNavEnv.hooks.S.cur && pinNavEnv.hooks.S.cur.id, "g9001");
  assert.equal(pinNavEnv.sandbox.location.hash, "#/group/g9001");

  // history.back() lần 3 -> về danh sách chat
  pinNavEnv.sandbox.history.back();
  assert.equal(pinNavEnv.hooks.S.cur, null);
  assert.equal(pinNavEnv.byId.get("app").dataset.pane, "list");
  assert.equal(pinNavEnv.sandbox.location.hash, "");
});
