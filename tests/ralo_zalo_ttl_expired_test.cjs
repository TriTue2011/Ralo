"use strict";

const { describe, it } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const errorsJs = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");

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
        const curIdx = children.indexOf(c);
        if (curIdx >= 0) children.splice(curIdx, 1);
        if (typeof c === "object") { c.parentNode = el; c.parentElement = el; if (c.id) elements.set(c.id, c); }
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, c);
        else children.push(c);
        return c;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) children.splice(idx, 1);
        if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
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
      removeAttribute(k) {
        delete attrs[k];
        if (k === "hidden") el.hidden = false;
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          delete el.dataset[camel];
        } else delete el[k];
      },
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
  const getEl = (id) => {
    const k = String(id);
    if (!elements.has(k)) elements.set(k, makeEl(k));
    return elements.get(k);
  };

  const pop = getEl("ttl-pop");
  pop.hidden = true;
  const foot = getEl("list-foot");
  const sb = getEl("session-badges");
  sb.append(getEl("session-badge-pc"), getEl("session-badge-phone"));
  foot.append(sb);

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
  const storageMap = new Map(Object.entries(opts.initialStorage || {}));
  const localStorage = opts.localStorage || {
    getItem: (k) => (storageMap.has(String(k)) ? storageMap.get(String(k)) : null),
    setItem: (k, v) => { storageMap.set(String(k), String(v)); },
    removeItem: (k) => { storageMap.delete(String(k)); },
  };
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
    localStorage,
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    EventSource: class { constructor() {} addEventListener() {} close() {} },
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    FormData: class { constructor() { this.map = new Map(); } append(k, v) { this.map.set(k, v); } },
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
  vm.runInContext(errorsJs, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appJs, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__");
  return { sandbox, elements, getEl, document, intervals, fetchCalls, localStorage, storageMap, hook };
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

const flush = (n = 15) => {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
};

describe("Zalo TTL expired messages", () => {
  it("1. countdown reaching 0 removes expired Zalo TTL bubble immediately, keeps sibling, stops timer, updates conv preview & fetches /api/conversations", async () => {
    let nowMs = 1700000000000;
    class StepDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const env = loadApp({
      Date: StepDate,
      fetch: async (url) => {
        if (url.startsWith("/api/conversations")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              threads: [{
                thread_type: "user",
                thread_id: "u1",
                name: "Lan",
                count: 1,
                last_text: "Tin còn lại",
                last_ts: (nowMs / 1000) - 60,
                last_out: true,
                last_sender_name: "",
              }],
            }),
          };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, intervals, fetchCalls } = env;
    const nowSec = nowMs / 1000;
    hook.S.uid = "me1";
    hook.S.tab = "chats";
    hook.S.cur = { id: "u1", type: "user", name: "Lan" };
    hook.S.conv["user|u1"] = {
      thread_type: "user",
      thread_id: "u1",
      name: "Lan",
      count: 2,
      unread: 0,
      last_text: "Tin tự huỷ",
      last_ts: nowSec,
      last_out: true,
      last_sender_name: "",
    };

    const sibling = { _id: "m1", _out: true, sender_id: "me1", _t: nowSec - 60, kind: "text", text: "Tin còn lại", raw: { msgId: "101", cliMsgId: "201" } };
    const expiring = { _id: "m2", _out: true, sender_id: "me1", _t: nowSec, ttl: 30000, kind: "text", text: "Tin tự huỷ", raw: { msgId: "102", cliMsgId: "202", ttl: 30000 } };
    hook.S.msgs = [sibling, expiring];

    const baseIntervalIds = new Set(intervals.keys());
    hook.renderMsgs();
    hook.renderList();

    assert.equal(getEl("msgs").querySelectorAll(".msg").length, 2);
    assert.equal(getEl("list").querySelector(".row-sub").textContent, "Bạn: Tin tự huỷ");

    const active1s = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 1000);
    assert.equal(active1s.length, 1);

    fetchCalls.length = 0;
    nowMs += 31000;
    active1s[0].fn();

    const rowsAfter = getEl("msgs").querySelectorAll(".msg");
    assert.equal(rowsAfter.length, 1, "expired bubble must be removed immediately");
    assert.equal(rowsAfter[0].dataset.msgId, "m1");
    assert.equal(getEl("msgs").querySelectorAll(".msg-ttl-t").length, 0, "must never show 'đang xoá…'");
    assert.equal(active1s[0].cleared, true, "countdown timer stops when no active countdowns remain");

    await flush();
    assert.equal(hook.S.conv["user|u1"].last_text, "Tin còn lại");
    assert.equal(hook.S.conv["user|u1"].count, 1);
    assert.equal(getEl("list").querySelector(".row-sub").textContent, "Bạn: Tin còn lại");
    assert.ok(fetchCalls.some((c) => c.url.startsWith("/api/conversations")), "must refresh /api/conversations");

    // Also verify empty placeholder appears if the last remaining message expires
    hook.S.msgs = [{ _id: "m3", _out: true, sender_id: "me1", _t: nowMs / 1000, ttl: 5000, kind: "text", text: "Sắp hết", raw: { msgId: "103", cliMsgId: "203" } }];
    hook.renderMsgs();
    const t2 = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 1000);
    assert.equal(t2.length, 1);
    nowMs += 6000;
    t2[0].fn();
    assert.equal(getEl("msgs").querySelectorAll(".msg").length, 0);
    assert.ok(getEl("msgs").querySelector(".empty"), "empty placeholder shown when all messages expired");
  });

  it("2. #info-show-expired toggle persists per thread, passes include_expired=1 on history & files, styles .is-expired, and restricts actions", async () => {
    const nowMs = 1700000000000;
    const nowSec = nowMs / 1000;
    class FixedDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const env = loadApp({
      Date: FixedDate,
      fetch: async (url) => {
        if (url.startsWith("/api/thread/u1/history")) {
          const hasExp = url.includes("include_expired=1");
          const msgs = [
            { id: "m-act", sender_id: "u1", time: nowSec - 10, kind: "text", text: "Tin còn sống", raw: { msgId: "900", cliMsgId: "c900", uidFrom: "u1" } },
          ];
          if (hasExp) {
            msgs.unshift({ id: "m-exp", sender_id: "me1", direction: "out", time: nowSec - 120, ttl: 10000, expired: true, kind: "text", text: "Tin đã tự huỷ", raw: { msgId: "901", cliMsgId: "c901", uidFrom: "me1", ttl: 10000 } });
          }
          return { ok: true, status: 200, json: async () => ({ messages: msgs, has_more: false, next_offset: msgs.length }) };
        }
        if (url.startsWith("/api/file/list")) {
          return { ok: true, status: 200, json: async () => ({ files: [] }) };
        }
        if (url.startsWith("/api/reactions/list")) {
          return { ok: true, status: 200, json: async () => ({ reactions: {} }) };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, fetchCalls, storageMap } = env;
    hook.S.uid = "me1";
    hook.S.tab = "chats";
    const rowU1 = { id: "u1", type: "user", name: "Lan" };
    const rowG1 = { id: "g1", type: "group", name: "Nhóm thử" };
    hook.S.cur = rowU1;
    hook.S.info = true;

    hook.renderInfo(rowU1);
    await flush(20);

    const toggleEl = getEl("info-show-expired");
    assert.ok(toggleEl, "#info-show-expired checkbox must exist in info panel");
    assert.equal(toggleEl.checked, false);

    // Group threads also expose #info-show-expired
    hook.S.xi = null;
    hook.S.cur = rowG1;
    hook.renderInfo(rowG1);
    await flush(20);
    const groupToggleEl = getEl("info-show-expired");
    assert.ok(groupToggleEl, "#info-show-expired must also exist for group threads");
    assert.equal(groupToggleEl.checked, false);

    // Switch back to u1 and toggle ON
    hook.S.xi = null;
    hook.S.cur = rowU1;
    hook.renderInfo(rowU1);
    await flush(20);
    const u1Toggle = getEl("info-show-expired");
    fetchCalls.length = 0;
    u1Toggle.checked = true;
    u1Toggle.dispatchEvent({ type: "change" });
    await flush(25);

    const saved = JSON.parse(storageMap.get(hook.SHOW_EXPIRED_KEY) || "{}");
    assert.equal(saved["user|u1"], true);
    assert.equal(saved["group|g1"], undefined, "toggle must persist independently per thread");
    assert.ok(fetchCalls.some((c) => c.url.includes("/api/thread/u1/history") && c.url.includes("include_expired=1")));
    assert.ok(fetchCalls.some((c) => c.url.includes("/api/file/list") && c.url.includes("include_expired=1")));

    const expRow = findNode(getEl("msgs"), (n) => n.dataset && n.dataset.msgId === "m-exp");
    assert.ok(expRow, "expired message must render when toggle is ON");
    assert.equal(expRow.classList.contains("is-expired"), true);
    assert.equal(expRow.dataset.expired, "1");
    const badge = expRow.querySelector(".msg-ttl");
    assert.ok(badge);
    assert.equal(badge.classList.contains("is-expired-zalo"), true);
    assert.equal(badge.title, "Đã tự huỷ trên máy chủ (vẫn lưu trong kho Ralo)");
    assert.equal(badge.querySelector(".msg-ttl-t").textContent, "Đã tự huỷ (máy chủ)");

    // Hover .macts strips reply/recall/react, keeps copy
    const actLabels = expRow.querySelectorAll(".mact").map((b) => b.textContent || b.getAttribute("title"));
    assert.ok(actLabels.includes("Sao chép"), "copy remains on expired message");
    assert.equal(actLabels.includes("Trả lời"), false, "reply hidden on expired message");
    assert.equal(actLabels.includes("Thu hồi"), false, "recall hidden on expired message");
    assert.equal(actLabels.includes("Thả cảm xúc"), false, "react hidden on expired message");

    // msgMenuItems omits Ghim tin nhắn, Xóa, Thu hồi, Trả lời; keeps Chép
    const expMsg = hook.S.msgs.find((m) => m._id === "m-exp");
    const menuLabels = hook.msgMenuItems(expMsg).filter((it) => it && typeof it === "object").map((it) => it.label);
    assert.ok(menuLabels.includes("Chép"));
    assert.equal(menuLabels.includes("Trả lời"), false);
    assert.equal(menuLabels.includes("Ghim tin nhắn"), false);
    assert.equal(menuLabels.includes("Xóa"), false);
    assert.equal(menuLabels.includes("Thu hồi"), false);
    assert.equal(hook.canReply(expMsg), false);

    // Toggle OFF again -> removes from localStorage, reloads without include_expired=1, hides expired bubble
    fetchCalls.length = 0;
    const u1ToggleOff = getEl("info-show-expired");
    u1ToggleOff.checked = false;
    u1ToggleOff.dispatchEvent({ type: "change" });
    await flush(25);

    const savedAfter = JSON.parse(storageMap.get(hook.SHOW_EXPIRED_KEY) || "{}");
    assert.equal(savedAfter["user|u1"], undefined);
    const histCall = fetchCalls.find((c) => c.url.includes("/api/thread/u1/history"));
    assert.ok(histCall);
    assert.equal(histCall.url.includes("include_expired=1"), false);
    assert.equal(findNode(getEl("msgs"), (n) => n.dataset && n.dataset.msgId === "m-exp"), null);
  });

  it("3. live expiry while toggle is ON transitions bubble in-place to .is-expired + 'Đã tự huỷ (máy chủ)' and strips actions", async () => {
    let nowMs = 1700000000000;
    class StepDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const env = loadApp({ Date: StepDate });
    await flush();
    const { hook, getEl, intervals } = env;
    const cur = { id: "u1", type: "user", name: "Lan" };
    hook.S.uid = "me1";
    hook.S.tab = "chats";
    hook.S.cur = cur;
    hook.setShowExpiredEnabled(cur, true);

    const msg = {
      id: "m-live",
      _id: "m-live",
      _out: true,
      sender_id: "me1",
      _t: nowMs / 1000,
      ttl: 30000,
      kind: "text",
      text: "Tin sắp tự huỷ",
      raw: { msgId: "501", cliMsgId: "c501", uidFrom: "me1", ttl: 30000 },
    };
    hook.S.msgs = [msg];
    const baseIntervalIds = new Set(intervals.keys());
    hook.renderMsgs();

    let rowEl = findNode(getEl("msgs"), (n) => n.dataset && n.dataset.msgId === "m-live");
    assert.ok(rowEl);
    assert.equal(rowEl.classList.contains("is-expired"), false);
    assert.equal(rowEl.querySelector(".msg-ttl-t").textContent, "00:30");
    assert.ok(rowEl.querySelectorAll(".mact").some((b) => b.textContent === "Trả lời"));

    const active1s = [...intervals.values()].filter((it) => !baseIntervalIds.has(it.id) && !it.cleared && it.ms === 1000);
    assert.equal(active1s.length, 1);

    nowMs += 31000;
    active1s[0].fn();

    rowEl = findNode(getEl("msgs"), (n) => n.dataset && n.dataset.msgId === "m-live");
    assert.ok(rowEl, "bubble stays visible when toggle is ON");
    assert.equal(msg.expired, true);
    assert.equal(rowEl.classList.contains("is-expired"), true);
    assert.equal(rowEl.dataset.expired, "1");
    const badge = rowEl.querySelector(".msg-ttl");
    assert.ok(badge);
    assert.equal(badge.classList.contains("is-expired-zalo"), true);
    assert.equal(badge.querySelector(".msg-ttl-t").textContent, "Đã tự huỷ (máy chủ)");
    assert.equal(active1s[0].cleared, true);

    const actLabels = rowEl.querySelectorAll(".mact").map((b) => b.textContent || b.getAttribute("title"));
    assert.ok(actLabels.includes("Sao chép"));
    assert.equal(actLabels.includes("Trả lời"), false);
    assert.equal(actLabels.includes("Thu hồi"), false);
    assert.equal(actLabels.includes("Thả cảm xúc"), false);
  });

  it("4. matchChatMessages & collectThreadMedia exclude expired when toggle OFF and include when toggle ON", async () => {
    const nowMs = 1700000000000;
    const nowSec = nowMs / 1000;
    class FixedDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const env = loadApp({ Date: FixedDate });
    await flush();
    const { hook } = env;
    const cur = { id: "u1", type: "user", name: "Lan" };
    hook.S.cur = cur;
    const msgs = [
      { _id: "a1", _t: nowSec - 10, kind: "text", text: "Từ khoá bí mật còn sống" },
      { _id: "e1", _t: nowSec - 100, ttl: 10000, expired: true, kind: "text", text: "Từ khoá bí mật đã huỷ https://example.com/doc" },
      { _id: "e2", _t: nowSec - 100, ttl: 10000, kind: "file", file_name: "bi mat.pdf", file_url: "https://example.com/bi-mat.pdf" },
    ];

    hook.setShowExpiredEnabled(cur, false);
    assert.deepEqual([...hook.matchChatMessages(msgs, "bí mật")], ["a1"]);
    const mediaOff = hook.collectThreadMedia(msgs);
    assert.equal(mediaOff.files.length, 0);
    assert.equal(mediaOff.links.length, 0);

    hook.setShowExpiredEnabled(cur, true);
    assert.deepEqual([...hook.matchChatMessages(msgs, "bí mật")], ["a1", "e1", "e2"]);
    const mediaOn = hook.collectThreadMedia(msgs);
    assert.equal(mediaOn.files.length, 1);
    assert.equal(mediaOn.links.length, 1);
  });

  it("5. Ralo auto-delete jobs remain distinct from Zalo TTL expiry", async () => {
    let nowMs = 1700000000000;
    class StepDate extends Date {
      constructor(...args) { super(...(args.length ? args : [nowMs])); }
      static now() { return nowMs; }
    }
    const env = loadApp({ Date: StepDate });
    await flush();
    const { hook, getEl, intervals } = env;
    const nowSec = nowMs / 1000;
    const cur = { id: "u1", type: "user", name: "Lan" };
    hook.S.uid = "me1";
    hook.S.tab = "chats";
    hook.S.cur = cur;

    const baseIds = new Set(intervals.keys());
    const raloMsg = { _id: "r1", _out: true, sender_id: "me1", _t: nowSec - 10, kind: "text", text: "Tin Ralo", raw: { msgId: "701", cliMsgId: "c701" } };
    const expiredZaloWithJob = { _id: "z1", _out: true, sender_id: "me1", _t: nowSec - 100, ttl: 10000, expired: true, kind: "text", text: "Zalo đã huỷ", raw: { msgId: "702", cliMsgId: "c702" } };
    hook.S.msgs = [raloMsg];
    hook.applyThreadAutoDeleteData("user|u1", "user", "u1", {
      jobs: [
        { id: 301, type: "user", thread_id: "u1", status: "pending", mode: "auto", at: nowSec + 20, message: { id: "r1" } },
        { id: 302, type: "user", thread_id: "u1", status: "pending", mode: "auto", at: nowSec + 20, message: { id: "z1" } },
      ],
      rules: [],
    });

    assert.equal(hook.resolveMsgExpiry(expiredZaloWithJob), null, "expired Zalo TTL msg must not show Ralo countdown / 'đang xoá…'");
    assert.equal(hook.resolveMsgExpiry(raloMsg).source, "ralo_job");

    hook.renderMsgs();
    const active1s = [...intervals.values()].filter((it) => !baseIds.has(it.id) && !it.cleared && it.ms === 1000);
    assert.equal(active1s.length, 1);

    nowMs += 25000;
    active1s[0].fn();
    const row = findNode(getEl("msgs"), (n) => n.dataset && n.dataset.msgId === "r1");
    assert.ok(row, "Ralo job message stays visible with 'đang xoá…'");
    assert.equal(row.querySelector(".msg-ttl-t").textContent, "đang xoá…");
    assert.equal(active1s[0].cleared, true);
  });

  it("6. static CSS and Safari 15 / narrow layout contract checks", () => {
    assert.match(appCss, /\.msg\.is-expired\s+\.bub,\s*\.msg\.is-expired\s+\.sticker-bare\s*\{[^}]*opacity:\s*0\.62/);
    assert.match(appCss, /\.msg\.is-expired\s+\.bub\s*\{[^}]*border:\s*1px dashed rgba\(var\(--muted-rgb\),\s*\.38\)/);
    assert.match(appCss, /\.msg-ttl\s*\{[^}]*max-width:\s*100%[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.msg-ttl-t\s*\{[^}]*min-width:\s*0[^}]*overflow-wrap:\s*break-word/);
    assert.match(appCss, /\.msg-ttl\.is-expired-zalo\s*\{[^}]*font-style:\s*italic/);
    assert.match(appCss, /\.bub\.bub-media\s*>\s*\.bt\s*\{[^}]*max-width:\s*calc\(100% - 12px\)[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.bub\.bub-media\s*>\s*\.bt\s+\.msg-ttl\.is-expired-zalo\s*\{[^}]*color:\s*#fff/);
    assert.match(appCss, /\.irow\s*>\s*span\s*\{[^}]*flex:\s*1[^}]*min-width:\s*0[^}]*overflow-wrap:\s*break-word/);

    const cssTail = appCss.slice(appCss.indexOf(".msg-ttl {"));
    assert.equal(cssTail.includes(":has("), false, "new CSS rules must not use :has() (Safari 15)");
    assert.equal(cssTail.includes("color-mix("), false, "new CSS rules must not use color-mix() (Safari 15)");

    for (const forbidden of [".at(", "Object.hasOwn(", "structuredClone(", ".findLast(", ".toSorted(", "crypto.randomUUID("]) {
      assert.equal(appJs.includes(forbidden), false, `app.js must not use ${forbidden} (Safari 15)`);
    }
  });
});
