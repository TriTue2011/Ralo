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

function createMockDom(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  let activeElement = null;

  function matchesSimple(node, sel) {
    if (!node || typeof node !== "object") return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return node.classList ? node.classList.contains(sel.slice(1)) : false;
    const attrM = /^\[([^=\]]+)(?:=["']?([^"'\]]*)["']?)?\]$/.exec(sel);
    if (attrM) {
      const k = attrM[1];
      const expected = attrM[2];
      let actual = null;
      if (k.startsWith("data-")) {
        const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
        if (node.dataset && Object.prototype.hasOwnProperty.call(node.dataset, camel)) {
          actual = node.dataset[camel];
        } else if (node.getAttribute) {
          actual = node.getAttribute(k);
        }
      } else {
        actual = node.getAttribute ? node.getAttribute(k) : (k in node ? node[k] : null);
      }
      if (actual == null) return false;
      return expected === undefined ? true : String(actual) === expected;
    }
    return node.tagName === sel.toUpperCase();
  }

  function matchesSel(node, sel) {
    if (!node || typeof node !== "object" || !sel) return false;
    const parts = String(sel).trim().split(/\s+/);
    const leaf = parts[parts.length - 1];
    // Hỗ trợ selector ghép dạng tag.cls hoặc tag[attr]
    const tokens = leaf.match(/(?:[#.][A-Za-z0-9_-]+|\[[^\]]+\]|[A-Za-z0-9_-]+)/g) || [leaf];
    for (const tok of tokens) {
      if (!matchesSimple(node, tok)) return false;
    }
    if (parts.length > 1) {
      let cur = node.parentNode;
      for (let i = parts.length - 2; i >= 0; i--) {
        while (cur && !matchesSel(cur, parts[i])) cur = cur.parentNode;
        if (!cur) return false;
        cur = cur.parentNode;
      }
    }
    return true;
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
      after(...cs) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        const ref = idx >= 0 ? (p.children[idx + 1] || null) : null;
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
          p.insertBefore(typeof c === "object" ? c : document.createTextNode(c), ref);
        }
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
      replaceWith(newEl) {
        if (!newEl) return;
        const p = el.parentNode;
        if (p && Array.isArray(p.children)) {
          const idx = p.children.indexOf(el);
          if (idx >= 0) {
            if (typeof newEl === "object") { newEl.parentNode = p; newEl.parentElement = p; if (newEl.id) elements.set(newEl.id, newEl); }
            p.children.splice(idx, 1, newEl);
            el.parentNode = null;
            el.parentElement = null;
          }
        }
      },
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
      get childNodes() { return children; },
      cloneNode(deep) {
        const c = makeEl(el.id, tag);
        c.className = el.className;
        for (const [k, v] of Object.entries(attrs)) if (k !== "class" && k !== "id") c.setAttribute(k, v);
        if (deep) {
          if (text) c.textContent = text;
          for (const ch of children) c.appendChild(ch && typeof ch.cloneNode === "function" ? ch.cloneNode(true) : ch);
        }
        return c;
      },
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
    for (const v of ["", "10s", "1m", "5m", "1h", "1d", "7d", "30d"]) {
      const b = makeEl("", "button");
      b.dataset.ttl = v;
      b.textContent = v || "Tắt";
      pop.append(b);
    }
    if (opts.withIndexRaloPop !== false) {
      for (const d of ["0", "1", "7", "30"]) {
        const b = makeEl("", "button");
        b.dataset.zaloConvDays = d;
        b.textContent = d === "0" ? "Tắt" : (d + " ngày");
        pop.append(b);
      }
      const numIn = getEl("ralo-ttl-num");
      numIn.tagName = "INPUT";
      const unitSel = getEl("ralo-ttl-unit");
      unitSel.tagName = "SELECT";
      unitSel.value = "m";
      for (const [val, lbl] of [["s", "giây"], ["m", "phút"], ["h", "giờ"], ["d", "ngày"]]) {
        const o = makeEl("", "option");
        o.value = val;
        o.textContent = lbl;
        unitSel.append(o);
      }
      const modeSel = getEl("ralo-ttl-mode");
      modeSel.tagName = "SELECT";
      modeSel.value = "auto";
      for (const val of ["auto", "phia_toi", "thu_hoi", "hai_phia"]) {
        const o = makeEl("", "option");
        o.value = val;
        modeSel.append(o);
      }
      const sendBtn = getEl("ralo-ttl-send-btn");
      sendBtn.tagName = "BUTTON";
      const ruleBtn = getEl("ralo-ttl-rule-btn");
      ruleBtn.tagName = "BUTTON";
      const clearBtn = getEl("ralo-ttl-clear-btn");
      clearBtn.tagName = "BUTTON";
      pop.append(numIn, unitSel, modeSel, sendBtn, ruleBtn, clearBtn);
    }
    const foot = getEl("list-foot");
    const sb = getEl("session-badges");
    sb.append(getEl("session-badge-pc"), getEl("session-badge-phone"));
    foot.append(sb);
  }

  const msgIn = getEl("msg-in");
  msgIn.setAttribute("data-placeholder", "Nhập tin nhắn…");
  const cinput = makeEl("", "div");
  cinput.className = "cinput";
  cinput.append(msgIn);
  const paneChat = getEl("pane-chat");
  const head = makeEl("", "header");
  head.className = "head";
  const chatAv = getEl("chat-av");
  head.append(chatAv);
  paneChat.append(head, getEl("msgs"));
  const svcPanel = getEl("chat-svc-panel");
  svcPanel.hidden = true;
  const searchWrap = makeEl("", "div");
  const searchRow = makeEl("", "div");
  searchRow.append(getEl("q"));
  searchWrap.append(searchRow);
  const paneSettings = getEl("pane-settings");
  const setHeadName = makeEl("", "div");
  setHeadName.className = "head-name";
  paneSettings.append(setHeadName);
  body.append(searchWrap, cinput, paneChat, paneSettings, svcPanel, getEl("info"), getEl("list"), getEl("list-foot"), getEl("set-page"));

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
    createTextNode: (t) => {
      const s = String(t ?? "");
      return {
        nodeType: 3,
        nodeValue: s,
        textContent: s,
        cloneNode() { return document.createTextNode(this.nodeValue); },
      };
    },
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
    TextEncoder: typeof TextEncoder !== "undefined" ? TextEncoder : undefined,
    URLSearchParams, Intl, AbortController, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    setTimeout: opts.setTimeout || (() => 1),
    clearTimeout: opts.clearTimeout || (() => {}),
    setInterval: (fn, ms) => { const id = nextIntervalId++; intervals.set(id, { id, fn, ms, cleared: false }); return id; },
    clearInterval: (id) => { const e = intervals.get(id); if (e) e.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: opts.innerWidth || 1280,
    innerHeight: opts.innerHeight || 800,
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
  return { sandbox, elements, getEl, document, intervals, fetchCalls, hook, FakeFormData };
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

describe("Feature 1: Ghim tin từ menu tin + Thanh ghim (Nhóm & 1-1)", () => {
  it("msgMenuItems shows 'Ghim tin nhắn' when unpinned and calls POST /api/thread/{id}/pin for group and 1-1 without opening #chat-svc-panel", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/pins?type=user")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              boardVersion: 1,
              items: [{
                id: "top_u1",
                type: 2,
                createTime: 1700000005,
                params: JSON.stringify({ global_msg_id: "um1", client_msg_id: "uc1", title: "Hẹn 8h tối", senderName: "Bình" }),
              }],
            }),
          };
        }
        if (/\/pin(?:$|\?)/.test(url) && !url.includes("unpin")) {
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.includes("/api/svc/get_list_pin_topics")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              data: {
                boardVersion: 2,
                items: [{
                  id: "top_g1",
                  type: 2,
                  createTime: 1700000000,
                  params: JSON.stringify({ global_msg_id: "gm1", client_msg_id: "cm1", title: "Tin nhóm quan trọng", senderName: "An" }),
                }],
              },
            }),
          };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, fetchCalls, getEl } = env;
    hook.S.uid = "me1";
    hook.S.status = { login: true, uid: "me1" };
    const svcPanel = getEl("chat-svc-panel");
    assert.equal(svcPanel.hidden, true);

    // 1. Nhóm
    hook.S.cur = { id: "g100", type: "group", name: "Nhóm thử" };
    hook.S.groupPins = [];
    const groupMsg = { _id: "m_g1", global_msg_id: "gm1", client_id: "cm1", kind: "text", text: "Tin nhóm quan trọng", sender_id: "u2", sender_name: "An", raw: { msgId: "gm1", cliMsgId: "cm1", uidFrom: "u2" } };
    const gMenu = hook.msgMenuItems(groupMsg);
    const gPinItem = gMenu.find((x) => x && x.label === "Ghim tin nhắn");
    assert.ok(gPinItem, "expected 'Ghim tin nhắn' in group msgMenuItems");
    assert.equal(gMenu.some((x) => x && x.label === "Bỏ ghim tin nhắn"), false);

    fetchCalls.length = 0;
    await gPinItem.run();
    await flush();
    const gPinCall = fetchCalls.find((c) => c.url.includes("/api/thread/g100/pin") && c.method === "POST");
    assert.ok(gPinCall, "expected POST /api/thread/g100/pin");
    assert.equal(gPinCall.body.type, "group");
    assert.equal(gPinCall.body.msg_id, "gm1");
    assert.equal(svcPanel.hidden, true, "#chat-svc-panel must stay closed when pinning group message");
    assert.equal(getEl("chat-pin-bar").hidden, false, "group pin bar should render after pinning");

    // 2. 1-1 bạn bè
    hook.S.cur = { id: "u200", type: "user", name: "Bình" };
    hook.S.groupPins = [];
    const userMsg = { _id: "m_u1", global_msg_id: "um1", client_id: "uc1", kind: "text", text: "Hẹn 8h tối", sender_id: "u200", sender_name: "Bình", raw: { msgId: "um1", cliMsgId: "uc1", uidFrom: "u200" } };
    const uMenu = hook.msgMenuItems(userMsg);
    const uPinItem = uMenu.find((x) => x && x.label === "Ghim tin nhắn");
    assert.ok(uPinItem, "expected 'Ghim tin nhắn' in 1-1 msgMenuItems");

    fetchCalls.length = 0;
    await uPinItem.run();
    await flush();
    const uPinCall = fetchCalls.find((c) => c.url.includes("/api/thread/u200/pin") && c.method === "POST");
    assert.ok(uPinCall, "expected POST /api/thread/u200/pin");
    assert.equal(uPinCall.body.type, "user");
    assert.equal(uPinCall.body.msg_id, "um1");
    assert.equal(svcPanel.hidden, true, "#chat-svc-panel must stay closed when pinning 1-1 message");
    assert.equal(getEl("chat-pin-bar").hidden, false, "1-1 pin bar should render after pinning");
  });

  it("msgMenuItems shows 'Bỏ ghim tin nhắn' when message matches S.groupPins and calls unpin endpoints for 1-1 and group", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/unpin") || url.includes("unpin_board_topic")) {
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (url.includes("get_list_pin_topics") || url.includes("/pins?type=user")) {
          return { ok: true, status: 200, json: async () => ({ data: { items: [] }, items: [] }) };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, fetchCalls } = env;
    hook.S.uid = "me1";

    // 1-1 unpin -> POST /api/thread/{id}/unpin
    hook.S.cur = { id: "u300", type: "user", name: "Chi" };
    hook.S.pinBoardVersion = 4;
    hook.S.groupPins = [{
      id: "topic_u1",
      type: 2,
      createTime: 100,
      parsed: { global_msg_id: "g_99", client_msg_id: "c_99", title: "Ghi nhớ" },
    }];
    const mUser = { _id: "m99", global_msg_id: "g_99", client_id: "c_99", kind: "text", text: "Ghi nhớ", raw: { msgId: "g_99", cliMsgId: "c_99" } };
    const uItems = hook.msgMenuItems(mUser);
    const uUnpin = uItems.find((x) => x && x.label === "Bỏ ghim tin nhắn");
    assert.ok(uUnpin, "expected 'Bỏ ghim tin nhắn' for pinned 1-1 message");
    assert.equal(uItems.some((x) => x && x.label === "Ghim tin nhắn"), false);

    fetchCalls.length = 0;
    await uUnpin.run();
    const uUnpinCall = fetchCalls.find((c) => c.url.includes("/api/thread/u300/unpin") && c.method === "POST");
    assert.ok(uUnpinCall, "expected POST /api/thread/u300/unpin");
    assert.equal(uUnpinCall.body.topic_id, "topic_u1");
    assert.equal(uUnpinCall.body.type, "user");

    // Nhóm unpin -> /api/svc/unpin_board_topic
    hook.S.cur = { id: "g400", type: "group", name: "Nhóm 400" };
    hook.S.pinBoardVersion = 9;
    hook.S.groupPins = [{
      id: "topic_g1",
      type: 2,
      createTime: 200,
      parsed: { global_msg_id: "gg_55", client_msg_id: "cg_55", title: "Thông báo" },
    }];
    const mGroup = { _id: "mg55", global_msg_id: "gg_55", client_id: "cg_55", kind: "text", text: "Thông báo", raw: { msgId: "gg_55", cliMsgId: "cg_55" } };
    const gItems = hook.msgMenuItems(mGroup);
    const gUnpin = gItems.find((x) => x && x.label === "Bỏ ghim tin nhắn");
    assert.ok(gUnpin, "expected 'Bỏ ghim tin nhắn' for pinned group message");

    fetchCalls.length = 0;
    await gUnpin.run();
    const gUnpinCall = fetchCalls.find((c) => c.url.includes("/api/svc/unpin_board_topic") && c.method === "POST");
    assert.ok(gUnpinCall, "expected POST /api/svc/unpin_board_topic");
    assert.equal(gUnpinCall.body.groupId, "g400");
    assert.equal(gUnpinCall.body.topic.topicId, "topic_g1");
  });

  it("loadThreadPins loads group pins and 1-1 friend pins and renders #chat-pin-bar for both; SET_GROUPS has no pin option", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/get_list_pin_topics")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              data: {
                boardVersion: 3,
                items: [{
                  id: "gp1",
                  type: 2,
                  createTime: 1000,
                  params: JSON.stringify({ global_msg_id: "111", title: "Nội quy nhóm", senderName: "Trưởng nhóm" }),
                }],
              },
            }),
          };
        }
        if (url.includes("/api/thread/u500/pins?type=user")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              boardVersion: 2,
              items: [{
                id: "up1",
                type: 2,
                createTime: 2000,
                params: JSON.stringify({ global_msg_id: "222", title: "Địa chỉ giao hàng", senderName: "Lan" }),
              }],
            }),
          };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, fetchCalls, getEl } = env;
    hook.S.uid = "me1";

    const gRow = { id: "g500", type: "group", name: "Nhóm 500" };
    hook.S.cur = gRow;
    fetchCalls.length = 0;
    await hook.loadThreadPins(gRow, true);
    assert.ok(fetchCalls.some((c) => c.url.includes("/api/svc/get_list_pin_topics")));
    const bar = getEl("chat-pin-bar");
    assert.equal(bar.hidden, false);
    assert.match(collectText(bar), /Nội quy nhóm/);

    const uRow = { id: "u500", type: "user", name: "Lan" };
    hook.S.cur = uRow;
    fetchCalls.length = 0;
    await hook.loadThreadPins(uRow, true);
    assert.ok(fetchCalls.some((c) => c.url.includes("/api/thread/u500/pins?type=user")));
    assert.equal(bar.hidden, false);
    assert.match(collectText(bar), /Địa chỉ giao hàng/);

    const flatSettings = hook.SET_GROUPS.flatMap(([, items]) => items);
    for (const [id, label] of flatSettings) {
      assert.equal(/ghim|pin/i.test(id) || /ghim|pin/i.test(label), false, `SET_GROUPS must not contain pin setting (${id}: ${label})`);
    }
  });

  it("msgPinPayload checks video (44) and file (46) before isLink (38) when content.href is present", async () => {
    const env = loadApp();
    await flush();
    const { hook } = env;

    const videoPayload = hook.msgPinPayload({
      id: "mv1",
      kind: "video",
      text: "Clip du lịch",
      raw: { msgId: "mv1", cliMsgId: "cv1", content: { href: "https://cdn.example/video.mp4" } },
    });
    assert.equal(videoPayload.msg_type, 44);

    const filePayload = hook.msgPinPayload({
      id: "mf1",
      kind: "file",
      file_name: "bao-cao.pdf",
      raw: { msgId: "mf1", cliMsgId: "cf1", content: { href: "https://cdn.example/bao-cao.pdf" } },
    });
    assert.equal(filePayload.msg_type, 46);

    const linkPayload = hook.msgPinPayload({
      id: "ml1",
      kind: "link",
      text: "https://example.com",
      raw: { msgId: "ml1", cliMsgId: "cl1", content: { href: "https://example.com" } },
    });
    assert.equal(linkPayload.msg_type, 38);
  });
});

describe("Feature 2: Ẩn trò chuyện kèm mã PIN + Tìm kiếm bằng mã PIN", () => {
  it("loadHiddenState() hides hidden threads from renderList(), unreadTotal(), and quickSwitcherItems()", async () => {
    const pin = "2580";
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/get_hidden_conversations")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              has_pin: true,
              pin_hash: undefined,
              threads: [{ thread_id: "u_hid", thread_type: "user" }],
            }),
          };
        }
        if (url.includes("/api/hidden")) {
          return { ok: true, status: 200, json: async () => ({ has_pin: true, pin: env.hook.md5Hex(pin), threads: [{ thread_id: "u_hid", type: "user" }] }) };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl } = env;
    hook.S.tab = "chats";
    hook.S.friends = [
      { id: "u_vis", type: "user", name: "Minh Công Khai" },
      { id: "u_hid", type: "user", name: "Ngọc Bí Mật" },
    ];
    hook.S.conv = {
      "user|u_vis": { thread_id: "u_vis", thread_type: "user", name: "Minh Công Khai", unread: 2, count: 5, last_ts: 100 },
      "user|u_hid": { thread_id: "u_hid", thread_type: "user", name: "Ngọc Bí Mật", unread: 7, count: 8, last_ts: 200 },
    };

    await hook.loadHiddenState(true);
    assert.equal(hook.S.hiddenPinHash, hook.md5Hex(pin));
    assert.equal(hook.isThreadHidden({ id: "u_hid", type: "user" }), true);
    assert.equal(hook.isThreadHidden({ id: "u_vis", type: "user" }), false);

    hook.renderList();
    const listText = collectText(getEl("list"));
    assert.match(listText, /Minh Công Khai/);
    assert.doesNotMatch(listText, /Ngọc Bí Mật/);

    assert.equal(hook.unreadTotal(), 2, "unreadTotal must exclude hidden threads");

    const qs = hook.quickSwitcherItems("");
    assert.equal(qs.some((x) => x.id === "u_hid"), false);
    assert.equal(qs.some((x) => x.id === "u_vis"), true);
  });

  it("toggling 'Ẩn trò chuyện' ON in #info without PIN opens setup modal, validates matching PIN, calls update_hidden_convers_pin + set_hidden_conversations, and hides from #list", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/get_hidden_conversations")) return { ok: true, status: 200, json: async () => ({ has_pin: false, threads: [] }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        if (url.includes("/api/svc/get_block_list")) return { ok: true, status: 200, json: async () => ({}) };
        if (url.includes("/api/svc/update_hidden_convers_pin")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        if (url.includes("/api/svc/set_hidden_conversations")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, fetchCalls } = env;
    const row = { id: "u11", type: "user", name: "Hà Nội" };
    hook.S.tab = "chats";
    hook.S.cur = row;
    hook.S.info = true;
    hook.S.hiddenPinHash = "";
    hook.S.hiddenThreads = new Set();
    hook.S.friends = [row];
    hook.S.conv = { "user|u11": { thread_id: "u11", thread_type: "user", name: "Hà Nội", count: 3, last_ts: 100 } };

    hook.renderInfo(row);
    await flush(30);

    const infoBox = getEl("info");
    const hideLabel = findNode(infoBox, (n) => n.tagName === "LABEL" && collectText(n).includes("Ẩn trò chuyện"));
    assert.ok(hideLabel, "expected 'Ẩn trò chuyện' switch row in #info");
    const sw = hideLabel.querySelector("input");
    assert.ok(sw);
    sw.checked = true;
    sw.dispatchEvent({ type: "change" });
    await flush(5);

    const dlg = getEl("hidden-pin-dlg");
    assert.ok(dlg.isConnected, "#hidden-pin-dlg should open in setup mode");
    const pinIn = getEl("hidden-pin-in");
    const pinIn2 = getEl("hidden-pin-in2");
    const submitBtn = getEl("hidden-pin-submit");
    assert.ok(pinIn && pinIn2, "setup mode must show 2 PIN inputs");
    assert.equal(submitBtn.textContent, "Đặt PIN & Ẩn");

    // Kiểm tra lệch PIN bị từ chối
    pinIn.value = "1234";
    pinIn2.value = "9999";
    submitBtn.click();
    await flush(5);
    assert.equal(fetchCalls.some((c) => c.url.includes("update_hidden_convers_pin")), false);

    // Nhập khớp 4 chữ số
    pinIn.value = "1357";
    pinIn2.value = "1357";
    fetchCalls.length = 0;
    submitBtn.click();
    await flush(30);

    const pinCall = fetchCalls.find((c) => c.url.includes("/api/svc/update_hidden_convers_pin"));
    const hideCall = fetchCalls.find((c) => c.url.includes("/api/svc/set_hidden_conversations"));
    assert.ok(pinCall, "expected update_hidden_convers_pin call");
    assert.equal(pinCall.body.pin, "1357");
    assert.ok(hideCall, "expected set_hidden_conversations call");
    assert.equal(hideCall.body.hidden, true);
    assert.equal(hideCall.body.thread_id, "u11");
    assert.equal(hook.S.hiddenPinHash, hook.md5Hex("1357"));
    assert.equal(hook.isThreadHidden(row), true);
    assert.doesNotMatch(collectText(getEl("list")), /Hà Nội/);
  });

  it("toggling 'Ẩn trò chuyện' ON when PIN exists opens verify_hide modal and rejects wrong PIN before calling set_hidden_conversations", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/get_hidden_conversations")) return { ok: true, status: 200, json: async () => ({ has_pin: true, pin_hash: env.hook.md5Hex("4321"), threads: [] }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        if (url.includes("/api/svc/get_block_list")) return { ok: true, status: 200, json: async () => ({}) };
        if (url.includes("/api/hidden/verify")) return { ok: true, status: 200, json: async () => ({ valid: false }) };
        if (url.includes("/api/svc/set_hidden_conversations")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, fetchCalls } = env;
    const row = { id: "u22", type: "user", name: "Sài Gòn" };
    hook.S.tab = "chats";
    hook.S.cur = row;
    hook.S.info = true;
    hook.S.hiddenPinHash = hook.md5Hex("4321");
    hook.S.hiddenThreads = new Set();

    hook.renderInfo(row);
    await flush(30);

    const hideLabel = findNode(getEl("info"), (n) => n.tagName === "LABEL" && collectText(n).includes("Ẩn trò chuyện"));
    const sw = hideLabel.querySelector("input");
    sw.checked = true;
    sw.dispatchEvent({ type: "change" });
    await flush(5);

    const dlg = getEl("hidden-pin-dlg");
    assert.ok(dlg.isConnected);
    assert.equal(findNode(dlg, (n) => n.id === "hidden-pin-in2"), null, "verify_hide must have single PIN field");
    const submitBtn = getEl("hidden-pin-submit");
    assert.equal(submitBtn.textContent, "Xác nhận ẩn");

    fetchCalls.length = 0;
    getEl("hidden-pin-in").value = "0000";
    submitBtn.click();
    await flush(15);
    assert.equal(fetchCalls.some((c) => c.url.includes("set_hidden_conversations")), false, "wrong PIN must NOT call set_hidden_conversations");
    assert.equal(hook.isThreadHidden(row), false);

    getEl("hidden-pin-in").value = "4321";
    submitBtn.click();
    await flush(20);
    const hideCall = fetchCalls.find((c) => c.url.includes("/api/svc/set_hidden_conversations"));
    assert.ok(hideCall && hideCall.body.hidden === true);
    assert.equal(hook.isThreadHidden(row), true);
  });

  it("openThread(hiddenRow) opens unlock modal; valid PIN unlocks and opens thread; #q PIN search reveals .hidden-section-head; resetting PIN clears state", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/reset_hidden_convers_pin")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        if (url.includes("/api/svc/get_settings")) return { ok: true, status: 200, json: async () => ({}) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, fetchCalls } = env;
    const pin = "6789";
    const hiddenRow = { id: "u_sec", type: "user", name: "Kho Bí Mật" };
    hook.S.tab = "chats";
    hook.S.hiddenPinHash = hook.md5Hex(pin);
    hook.S.hiddenThreads = new Set([hook.hiddenKey("user", "u_sec")]);
    hook.S.hiddenUnlocked = new Set();
    hook.S.friends = [hiddenRow, { id: "u_pub", type: "user", name: "Bạn Chung" }];
    hook.S.conv = {
      "user|u_sec": { thread_id: "u_sec", thread_type: "user", name: "Kho Bí Mật", count: 4, last_ts: 300 },
      "user|u_pub": { thread_id: "u_pub", thread_type: "user", name: "Bạn Chung", count: 2, last_ts: 100 },
    };

    // 1. openThread khi đang khoá -> mở modal unlock, chưa đổi S.cur
    hook.S.cur = null;
    hook.openThread(hiddenRow);
    assert.equal(hook.S.cur, null);
    const dlg = getEl("hidden-pin-dlg");
    assert.ok(dlg.isConnected);
    assert.ok(dlg.classList.contains("hidden-pin-dlg"), "openHiddenPinModal must render .hidden-pin-dlg");
    assert.ok(dlg.querySelector(".hidden-pin-box"), "openHiddenPinModal must render .hidden-pin-box");
    assert.ok(dlg.querySelector(".hidden-pin-title"));
    assert.ok(dlg.querySelector(".hidden-pin-sub"));
    assert.ok(dlg.querySelector(".hidden-pin-err"));
    assert.ok(dlg.querySelector(".hidden-pin-actions"));
    assert.equal(getEl("hidden-pin-submit").textContent, "Mở khoá");

    getEl("hidden-pin-in").value = pin;
    getEl("hidden-pin-submit").click();
    await flush(20);
    assert.equal(hook.S.cur && hook.S.cur.id, "u_sec", "valid PIN must unlock and open hidden thread");

    // 2. Tìm kiếm bằng mã PIN trong #q và bấm vào hội thoại ẩn vừa hiện ra -> mở thẳng, KHÔNG bật #hidden-pin-dlg
    hook.S.hiddenUnlocked.clear();
    hook.S.cur = null;
    const qIn = getEl("q");
    const ul = getEl("list");
    qIn.value = "0000";
    qIn.dispatchEvent({ type: "input" });
    assert.equal(ul.querySelector(".hidden-section-head"), null, "wrong 4 digits must NOT reveal hidden threads");
    assert.doesNotMatch(collectText(ul), /Kho Bí Mật/);

    qIn.value = pin;
    qIn.dispatchEvent({ type: "input" });
    const head = ul.querySelector(".hidden-section-head");
    assert.ok(head, "matching PIN in #q must reveal .hidden-section-head");
    assert.match(collectText(head), /Hội thoại ẩn/);
    assert.match(collectText(ul), /Kho Bí Mật/);

    const revealedBtn = ul.querySelector("button.row");
    assert.ok(revealedBtn, "expected revealed hidden row button in #list");
    revealedBtn.click();
    await flush(20);
    assert.equal(hook.S.cur && hook.S.cur.id, "u_sec", "clicking revealed hidden row must open thread");
    assert.equal(env.elements.has("hidden-pin-dlg"), false, "clicking revealed hidden row must NOT open #hidden-pin-dlg");

    // 3. Gỡ PIN trong Cài đặt quyền riêng tư -> xoá S.hiddenPinHash và S.hiddenThreads
    hook.S.setSec = "privacy";
    hook.S.tab = "settings";
    await hook.renderSettings();
    await flush(20);
    const resetBtn = getEl("pv-hidden-pin-reset");
    assert.ok(resetBtn);
    fetchCalls.length = 0;
    resetBtn.click();
    await flush(20);
    assert.ok(fetchCalls.some((c) => c.url.includes("/api/svc/reset_hidden_convers_pin")));
    assert.equal(hook.S.hiddenPinHash, "");
    assert.equal(hook.S.hiddenThreads.size, 0);
  });

  it("loadConversations waits for current account hidden state before first render when /api/conversations resolves before /api/svc/get_hidden_conversations", async () => {
    let resolveHidden;
    const hiddenPromise = new Promise((r) => { resolveHidden = r; });
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/conversations")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              threads: [
                { thread_id: "u_hid", thread_type: "user", name: "Bí Mật", last_text: "Tin nhạy cảm", last_ts: 200, count: 3 },
                { thread_id: "u_vis", thread_type: "user", name: "Công Khai", last_text: "Tin bình thường", last_ts: 100, count: 2 },
              ],
            }),
          };
        }
        if (url.includes("/api/svc/get_hidden_conversations")) {
          return { ok: true, status: 200, json: async () => hiddenPromise };
        }
        if (url.includes("/api/pins")) return { ok: true, status: 200, json: async () => ({ pins: [] }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl } = env;
    const seenTexts = [];
    const listEl = getEl("list");
    const origReplace = listEl.replaceChildren.bind(listEl);
    listEl.replaceChildren = (...args) => {
      origReplace(...args);
      seenTexts.push(collectText(listEl));
    };

    hook.S.uid = "acc_wait";
    hook.S.status = { login: true, uid: "acc_wait" };
    hook.S.tab = "chats";

    const loadP = hook.loadConversations();
    await flush(15);

    assert.equal(hook.S.convReady, false, "S.convReady must remain false until hidden state resolves");
    assert.doesNotMatch(collectText(listEl), /Bí Mật/);
    assert.doesNotMatch(collectText(listEl), /Tin nhạy cảm/);

    resolveHidden({
      has_pin: true,
      pin_hash: hook.md5Hex("1234"),
      threads: [{ thread_id: "u_hid", thread_type: "user" }],
    });
    await loadP;
    await flush(15);

    assert.equal(hook.S.convReady, true);
    const finalText = collectText(listEl);
    assert.match(finalText, /Công Khai/);
    assert.doesNotMatch(finalText, /Bí Mật/);
    assert.doesNotMatch(finalText, /Tin nhạy cảm/);
    for (const snap of seenTexts) {
      assert.doesNotMatch(snap, /Bí Mật/);
      assert.doesNotMatch(snap, /Tin nhạy cảm/);
    }
  });

  it("loadHiddenState ignores stale out-of-order response after account switch", async () => {
    let resolveA;
    let resolveB;
    const pA = new Promise((r) => { resolveA = r; });
    const pB = new Promise((r) => { resolveB = r; });
    let callIdx = 0;
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/get_hidden_conversations")) {
          callIdx++;
          const p = callIdx === 1 ? pA : pB;
          return { ok: true, status: 200, json: async () => p };
        }
        return undefined;
      },
    });
    await flush();
    const { hook } = env;

    hook.S.uid = "acc_a";
    const loadA = hook.loadHiddenState(true);
    hook.S.uid = "acc_b";
    const loadB = hook.loadHiddenState(true);

    resolveB({
      has_pin: true,
      pin_hash: hook.md5Hex("2222"),
      threads: [{ thread_id: "b_hid", thread_type: "user" }],
    });
    await loadB;

    assert.equal(hook.S.hiddenThreads.has(hook.hiddenKey("user", "b_hid")), true);
    assert.equal(hook.S.hiddenPinHash, hook.md5Hex("2222"));

    resolveA({
      has_pin: true,
      pin_hash: hook.md5Hex("1111"),
      threads: [{ thread_id: "a_hid", thread_type: "user" }],
    });
    await loadA;

    assert.equal(hook.S.hiddenThreads.has(hook.hiddenKey("user", "b_hid")), true);
    assert.equal(hook.S.hiddenThreads.has(hook.hiddenKey("user", "a_hid")), false);
    assert.equal(hook.S.hiddenPinHash, hook.md5Hex("2222"));
  });

  it("loadConversations fail-closed when both /api/svc/get_hidden_conversations and /api/hidden return 503, then recovers on 200", async () => {
    let hiddenHealthy = false;
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/conversations")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              threads: [
                { thread_id: "u_hid", thread_type: "user", name: "Bí Mật 503", last_text: "Tin mật 503", last_ts: 200, count: 2 },
                { thread_id: "u_vis", thread_type: "user", name: "Bình Thường", last_text: "Tin bình thường", last_ts: 100, count: 1 },
              ],
            }),
          };
        }
        if (url.includes("/api/svc/get_hidden_conversations") || url.includes("/api/hidden")) {
          if (!hiddenHealthy) {
            return { ok: false, status: 503, json: async () => ({ error: "upstream_503" }) };
          }
          return {
            ok: true,
            status: 200,
            json: async () => ({
              has_pin: true,
              pin_hash: "81dc9bdb52d04dc20036dbd8313ed055",
              threads: [{ thread_id: "u_hid", thread_type: "user" }],
            }),
          };
        }
        if (url.includes("/api/pins")) return { ok: true, status: 200, json: async () => ({ pins: [] }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl } = env;
    hook.S.uid = "acc_err1";
    hook.S.status = { login: true, uid: "acc_err1" };
    hook.S.tab = "chats";

    await hook.loadConversations();
    await flush(15);

    assert.equal(hook.S.convReady, false, "S.convReady must remain false when hidden state failed with 503");
    const listEl = getEl("list");
    assert.doesNotMatch(collectText(listEl), /Bí Mật 503/);
    assert.doesNotMatch(collectText(listEl), /Tin mật 503/);

    hiddenHealthy = true;
    await hook.loadConversations();
    await flush(15);

    assert.equal(hook.S.convReady, true, "S.convReady must become true after hidden API recovers");
    const recoveredText = collectText(listEl);
    assert.match(recoveredText, /Bình Thường/);
    assert.doesNotMatch(recoveredText, /Bí Mật 503/);
    assert.doesNotMatch(recoveredText, /Tin mật 503/);
  });

  it("boot clears previous account S.conv and #list immediately on UID switch before new conversations/hidden state resolve", async () => {
    let statusUid = "";
    let resolveConvB;
    let resolveHiddenB;
    const convBPromise = new Promise((r) => { resolveConvB = r; });
    const hiddenBPromise = new Promise((r) => { resolveHiddenB = r; });

    const env = loadApp({
      fetch: async (url) => {
        if (url.startsWith("/api/app/status")) {
          return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
        }
        if (url.startsWith("/api/status")) {
          return {
            ok: true,
            status: 200,
            json: async () => (statusUid ? { login: true, uid: statusUid } : { login: false, uid: "" }),
          };
        }
        if (url.includes("/api/conversations")) {
          if (statusUid === "acc_b") {
            return { ok: true, status: 200, json: async () => convBPromise };
          }
          return { ok: true, status: 200, json: async () => ({ threads: [] }) };
        }
        if (url.includes("/api/svc/get_hidden_conversations") || url.includes("/api/hidden")) {
          if (statusUid === "acc_b") {
            return { ok: true, status: 200, json: async () => hiddenBPromise };
          }
          return { ok: true, status: 200, json: async () => ({ has_pin: false, threads: [] }) };
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, getEl } = env;

    hook.S.uid = "acc_a";
    hook.S.status = { login: true, uid: "acc_a" };
    hook.S.tab = "chats";
    hook.S.conv = {
      "user|u_hid_a": { thread_id: "u_hid_a", thread_type: "user", name: "Tên Ẩn A", last_text: "Tin mật A", last_ts: 100, count: 1 },
    };
    hook.S.convReady = true;
    hook.S.hiddenThreads = new Set([hook.hiddenKey("user", "u_hid_a")]);

    statusUid = "acc_b";
    const bootP = hook.boot();
    await flush(15);

    assert.equal(Object.keys(hook.S.conv).length, 0, "S.conv must be cleared immediately when switching to acc_b");
    assert.equal(hook.S.convReady, false, "S.convReady must be reset to false immediately on UID switch");
    const listEl = getEl("list");
    assert.doesNotMatch(collectText(listEl), /Tên Ẩn A/);
    assert.doesNotMatch(collectText(listEl), /Tin mật A/);

    hook.renderList();
    assert.doesNotMatch(collectText(listEl), /Tên Ẩn A/);
    assert.doesNotMatch(collectText(listEl), /Tin mật A/);

    resolveHiddenB({ has_pin: false, threads: [] });
    resolveConvB({
      threads: [
        { thread_id: "u_b1", thread_type: "user", name: "Bạn B", last_text: "Tin của B", last_ts: 200, count: 1 },
      ],
    });
    await bootP;
    await flush(15);

    assert.equal(hook.S.convReady, true);
    assert.match(collectText(listEl), /Bạn B/);
    assert.doesNotMatch(collectText(listEl), /Tên Ẩn A/);
  });

  it("Issue 1: loadHiddenState/loadConversations stays fail-closed when primary returns 200 {ok:true,data:{}} without array and fallback returns 503, then accepts empty array []", async () => {
    let mode = "empty_obj";
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/conversations")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              threads: [
                { thread_id: "u_hid", thread_type: "user", name: "Ẩn 200 Rỗng", last_text: "Tin mật 200 empty", last_ts: 200, count: 2 },
                { thread_id: "u_vis", thread_type: "user", name: "Công Khai 1", last_text: "Tin thường 1", last_ts: 100, count: 1 },
              ],
            }),
          };
        }
        if (url.includes("/api/svc/get_hidden_conversations")) {
          if (mode === "empty_obj") return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
          if (mode === "synced_false") return { ok: true, status: 200, json: async () => ({ ok: true, synced: false, threads: [] }) };
          return { ok: true, status: 200, json: async () => ({ ok: true, threads: [] }) };
        }
        if (url.includes("/api/hidden")) {
          if (mode === "empty_obj" || mode === "synced_false") {
            return { ok: false, status: 503, json: async () => ({ error: "upstream_503" }) };
          }
          return { ok: true, status: 200, json: async () => ({ ok: true, threads: [] }) };
        }
        if (url.includes("/api/pins")) return { ok: true, status: 200, json: async () => ({ pins: [] }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl } = env;
    hook.S.uid = "acc_issue1";
    hook.S.status = { login: true, uid: "acc_issue1" };
    hook.S.tab = "chats";

    await hook.loadConversations();
    await flush(15);

    assert.equal(hook.S.convReady, false, "S.convReady must stay false when primary returns {ok:true,data:{}} without array and fallback returns 503");
    const listEl = getEl("list");
    assert.doesNotMatch(collectText(listEl), /Ẩn 200 Rỗng/);
    assert.doesNotMatch(collectText(listEl), /Tin mật 200 empty/);

    mode = "synced_false";
    await hook.loadConversations();
    await flush(15);
    assert.equal(hook.S.convReady, false, "S.convReady must stay false when response has synced:false");

    mode = "empty_array";
    await hook.loadConversations();
    await flush(15);
    assert.equal(hook.S.convReady, true, "S.convReady must become true when API returns an explicit empty array []");
    assert.match(collectText(listEl), /Công Khai 1/);
  });

  it("Issue 3: onMessageEvent defers SSE incoming messages & notifications while hidden state is unavailable (503), then replays after hidden list loads", async () => {
    let hiddenHealthy = false;
    const notifications = [];
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/conversations")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              threads: [
                { thread_id: "u_vis", thread_type: "user", name: "Bạn Công Khai", last_text: "Chào", last_ts: 100, count: 1 },
              ],
            }),
          };
        }
        if (url.includes("/api/svc/get_hidden_conversations") || url.includes("/api/hidden")) {
          if (!hiddenHealthy) return { ok: false, status: 503, json: async () => ({ error: "upstream_503" }) };
          return {
            ok: true,
            status: 200,
            json: async () => ({
              has_pin: true,
              pin_hash: "81dc9bdb52d04dc20036dbd8313ed055",
              threads: [{ thread_id: "u_hid", thread_type: "user" }],
            }),
          };
        }
        if (url.includes("/api/pins")) return { ok: true, status: 200, json: async () => ({ pins: [] }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, sandbox, document } = env;
    sandbox.localStorage = { getItem: (k) => (k === "zalo-notify" ? "1" : null), setItem() {}, removeItem() {} };
    sandbox.Notification = class FakeNotification {
      constructor(title, opts) { notifications.push({ title, opts }); }
    };
    sandbox.Notification.permission = "granted";
    document.hidden = true;

    hook.S.uid = "acc_issue3";
    hook.S.status = { login: true, uid: "acc_issue3" };
    hook.S.tab = "chats";

    await hook.loadConversations();
    await flush(15);
    assert.equal(hook.S.convReady, false);

    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u_hid",
      msg: { id: "m_hid_sse", sender_id: "u_hid", sender_name: "Bí Mật SSE", text: "Tin mật SSE 503", time: 300 },
    });
    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "u_vis2",
      msg: { id: "m_vis_sse", sender_id: "u_vis2", sender_name: "Khách Mới", text: "Tin thường SSE", time: 310 },
    });

    const listEl = getEl("list");
    assert.equal(hook.S.conv["user|u_hid"], undefined, "hidden thread must not be added to S.conv before hidden state loads");
    assert.equal(hook.S.conv["user|u_vis2"], undefined, "SSE events must be deferred until hidden state loads");
    assert.doesNotMatch(collectText(listEl), /Bí Mật SSE/);
    assert.doesNotMatch(collectText(listEl), /Tin mật SSE 503/);
    assert.equal(notifications.length, 0, "must not fire Notification before hidden state is verified");

    hiddenHealthy = true;
    await hook.loadConversations();
    await flush(15);

    assert.equal(hook.S.convReady, true);
    const listText = collectText(listEl);
    assert.doesNotMatch(listText, /Bí Mật SSE/);
    assert.doesNotMatch(listText, /Tin mật SSE 503/);
    assert.match(listText, /Khách Mới/);
    assert.match(listText, /Tin thường SSE/);
    assert.equal(notifications.some((n) => /Tin mật SSE 503|Bí Mật SSE/.test(n.title + " " + n.opts.body)), false, "must never notify for hidden thread");
    assert.equal(notifications.some((n) => /Tin thường SSE/.test(n.opts.body)), true, "deferred visible thread notification should fire after hidden state loads");
  });

  it("Issue 4: boot closes open chat, clears #msgs/#chat-name/#info, and stops/invalidates account A SSE immediately on switch to B", async () => {
    let statusUid = "acc_a";
    let resolveConvB;
    let resolveHiddenB;
    const convBPromise = new Promise((r) => { resolveConvB = r; });
    const hiddenBPromise = new Promise((r) => { resolveHiddenB = r; });
    const sseInstances = [];

    const env = loadApp({
      ZaloSse: {
        createSseRecovery(cfg) {
          const inst = {
            url: cfg.url,
            listeners: cfg.listeners,
            stopped: false,
            start() {},
            stop() { this.stopped = true; },
            resume() {},
          };
          sseInstances.push(inst);
          return inst;
        },
        bindResumeEvents() {},
      },
      fetch: async (url) => {
        if (url.startsWith("/api/app/status")) {
          return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
        }
        if (url.startsWith("/api/status")) {
          return { ok: true, status: 200, json: async () => ({ login: true, uid: statusUid }) };
        }
        if (url.includes("/api/conversations")) {
          if (statusUid === "acc_b") return { ok: true, status: 200, json: async () => convBPromise };
          return {
            ok: true,
            status: 200,
            json: async () => ({ threads: [{ thread_id: "u_a1", thread_type: "user", name: "Bạn Của A", last_text: "Tin cũ A", last_ts: 100, count: 1 }] }),
          };
        }
        if (url.includes("/api/svc/get_hidden_conversations") || url.includes("/api/hidden")) {
          if (statusUid === "acc_b") return { ok: true, status: 200, json: async () => hiddenBPromise };
          return { ok: true, status: 200, json: async () => ({ has_pin: false, threads: [{ thread_id: "u_a_hid", thread_type: "user" }] }) };
        }
        if (url.includes("/api/pins")) return { ok: true, status: 200, json: async () => ({ pins: [] }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        return undefined;
      },
    });
    await flush(30);
    const { hook, getEl, document } = env;

    assert.equal(hook.S.uid, "acc_a");
    assert.equal(sseInstances.length >= 1, true);
    const sseA = sseInstances[sseInstances.length - 1];
    assert.match(sseA.url, /account=acc_a/);

    hook.S.cur = { id: "u_a1", type: "user", name: "Bạn Của A" };
    hook.S.msgs = [{ _id: "ma1", id: "ma1", kind: "text", text: "Nội dung riêng tư của A", sender_id: "u_a1", _t: 100 }];
    getEl("msgs").replaceChildren(document.createTextNode("Nội dung riêng tư của A"));
    getEl("chat-name").textContent = "Bạn Của A";
    getEl("chat-sub").textContent = "Đang hoạt động";
    getEl("info").replaceChildren(document.createTextNode("Thông tin của A"));
    getEl("app").dataset.pane = "chat";
    hook.S.info = true;

    statusUid = "acc_b";
    const bootBP = hook.boot();
    await flush(15);

    assert.equal(hook.S.cur, null, "S.cur must be cleared immediately on UID switch");
    assert.equal(hook.S.msgs.length, 0, "S.msgs must be cleared immediately on UID switch");
    assert.equal(getEl("msgs").children.length, 0, "#msgs must be cleared immediately on UID switch");
    assert.equal(collectText(getEl("msgs")), "", "#msgs text must be empty immediately on UID switch");
    assert.equal(getEl("chat-name").textContent, "", "#chat-name must be cleared immediately");
    assert.equal(getEl("chat-sub").textContent, "", "#chat-sub must be cleared immediately");
    assert.equal(getEl("info").children.length, 0, "#info must be cleared immediately");
    assert.equal(getEl("app").dataset.pane, "list", "#app.dataset.pane must switch back to list");
    assert.equal(sseA.stopped, true, "Account A SSE must be stopped immediately on UID switch");

    sseA.listeners.message({
      data: JSON.stringify({
        thread_type: "user",
        thread_id: "u_a_hid",
        msg: { id: "ma_hid_1", sender_id: "u_a_hid", sender_name: "Ẩn Của A", text: "Tin ẩn của A lọt sang B", time: 500 },
      }),
    });
    assert.equal(hook.S.conv["user|u_a_hid"], undefined, "A's stale SSE listener must NOT add A's hidden thread to B");

    resolveHiddenB({ has_pin: false, threads: [] });
    resolveConvB({ threads: [{ thread_id: "u_b1", thread_type: "user", name: "Bạn Của B", last_text: "Chào B", last_ts: 600, count: 1 }] });
    await bootBP;
    await flush(15);

    const listText = collectText(getEl("list"));
    assert.match(listText, /Bạn Của B/);
    assert.doesNotMatch(listText, /Ẩn Của A/);
    assert.doesNotMatch(listText, /Tin ẩn của A lọt sang B/);
    assert.equal(hook.S.conv["user|u_a_hid"], undefined);
  });
});

describe("Feature 3: Tự xoá của Ralo đặt thời gian bất kỳ + Dải TIN NHẮN TỰ XÓA", () => {
  it("#ttl-pop in index.html & app.js contains both Zalo levels/presets and 'Ralo: tự đặt' controls", async () => {
    // Kiểm tra HTML tĩnh trong index.html
    for (const d of ["0", "1", "7", "30"]) {
      assert.ok(indexHtml.includes(`data-zalo-conv-days="${d}"`), `index.html missing data-zalo-conv-days="${d}"`);
    }
    for (const preset of ["", "10s", "1m", "5m", "1h", "1d", "7d", "30d"]) {
      assert.ok(indexHtml.includes(`data-ttl="${preset}"`), `index.html missing data-ttl="${preset}"`);
    }
    for (const id of ["ralo-ttl-num", "ralo-ttl-unit", "ralo-ttl-mode", "ralo-ttl-send-btn", "ralo-ttl-rule-btn"]) {
      assert.ok(indexHtml.includes(`id="${id}"`), `index.html missing #${id}`);
    }
    for (const u of ["s", "m", "h", "d"]) {
      assert.match(indexHtml, new RegExp(`<option\\s+value="${u}"[^>]*>`), `index.html missing unit option ${u}`);
    }

    // Kiểm tra fallback tạo DOM của app.js khi #ttl-pop chưa có các nút Ralo
    const envFallback = loadApp({ withIndexRaloPop: false });
    await flush();
    const pop = envFallback.getEl("ttl-pop");
    assert.ok(pop.querySelector("[data-zalo-conv-days]"));
    assert.ok(pop.querySelector("[data-ttl]"));
    assert.ok(pop.querySelector(".ttl-group"));
    assert.ok(pop.querySelector(".ttl-group-title"));
    assert.ok(pop.querySelector(".ttl-zalo-days"));
    assert.ok(pop.querySelector(".ttl-ralo-row"));
    assert.ok(pop.querySelector(".ttl-ralo-actions"));
    assert.ok(envFallback.getEl("ralo-ttl-num"));
    assert.ok(envFallback.getEl("ralo-ttl-unit"));
    assert.ok(envFallback.getEl("ralo-ttl-mode"));
    assert.ok(envFallback.getEl("ralo-ttl-send-btn"));
    assert.ok(envFallback.getEl("ralo-ttl-rule-btn"));
    assert.equal(envFallback.getEl("ralo-ttl-clear-btn").hidden, true);
  });

  it("clicking #ralo-ttl-send-btn with 45s updates #ttl-chip, unhides #ralo-ttl-clear-btn, updates #msg-in placeholder, and attaches ralo_tu_xoa_sau & ralo_che_do to /send and /sendfile", async () => {
    const env = loadApp();
    await flush();
    const { hook, getEl, fetchCalls, FakeFormData } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "An" };

    assert.equal(getEl("ralo-ttl-clear-btn").hidden, true);
    getEl("ralo-ttl-num").value = "45";
    getEl("ralo-ttl-unit").value = "s";
    getEl("ralo-ttl-mode").value = "phia_toi";
    getEl("ralo-ttl-send-btn").click();
    await flush();

    assert.equal(getEl("ralo-ttl-clear-btn").hidden, false, "#ralo-ttl-clear-btn must unhide when S.composerRaloTtl is set");
    assert.equal(getEl("ttl-chip").hidden, false);
    assert.equal(getEl("ttl-chip").textContent, "Ralo: 45s");
    assert.equal(getEl("msg-in").getAttribute("data-placeholder"), "Tin nhắn tự xóa");

    fetchCalls.length = 0;
    await hook.api("/api/thread/u1/send", "POST", { type: "user", text: "Chào 45s" });
    const sendCall = fetchCalls.find((c) => c.url.includes("/api/thread/u1/send"));
    assert.ok(sendCall);
    assert.equal(sendCall.body.ralo_tu_xoa_sau, "45s");
    assert.equal(sendCall.body.ralo_che_do, "phia_toi");

    fetchCalls.length = 0;
    const form = new FakeFormData();
    form.append("type", "user");
    await hook.apiForm("/api/thread/u1/sendfile", form);
    const fileCall = fetchCalls.find((c) => c.url.includes("/api/thread/u1/sendfile"));
    assert.ok(fileCall);
    assert.equal(form.get("ralo_tu_xoa_sau"), "45s");
    assert.equal(form.get("ralo_che_do"), "phia_toi");

    getEl("ralo-ttl-clear-btn").click();
    await flush();
    assert.equal(hook.S.composerRaloTtl, null);
    assert.equal(getEl("ralo-ttl-clear-btn").hidden, true, "#ralo-ttl-clear-btn must hide again when clicked");
    assert.equal(getEl("ttl-chip").hidden, true);
  });

  it("Trang con tự xoá máy chủ có [0, 1, 7, 14, 30] ngày và trang con Ralo gửi thời gian bất kỳ tới /api/auto-delete/quy_tac", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/get_auto_delete_chat")) return { ok: true, status: 200, json: async () => ({ convers: [{ destId: "u9", ttl: 7 * 86400000 }] }) };
        if (url.includes("/api/auto-delete/quy_tac")) return { ok: true, status: 200, json: async () => ({ ok: true }) };
        if (url.includes("/api/auto-delete")) return { ok: true, status: 200, json: async () => ({ jobs: [], rule: null }) };
        if (url.includes("/api/svc/get_mute")) return { ok: true, status: 200, json: async () => ({ chatEntries: [], groupChatEntries: [] }) };
        if (url.includes("/api/svc/get_hidden_conversations")) return { ok: true, status: 200, json: async () => ({ threads: [] }) };
        if (url.includes("/api/svc/get_block_list")) return { ok: true, status: 200, json: async () => ({}) };
        if (url.includes("/pins?type=user")) return { ok: true, status: 200, json: async () => ({ items: [] }) };
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, fetchCalls } = env;
    const row = { id: "u9", type: "user", name: "Dũng" };
    hook.S.cur = row;
    hook.S.info = true;
    hook.renderInfo(row);
    await flush(30);

    getEl("info-server-ttl").click();
    const zaloSel = getEl("info-zalo-ttl");
    assert.ok(zaloSel, "expected #info-zalo-ttl");
    const dayVals = zaloSel.children.map((o) => Number(o.value));
    assert.deepEqual(dayVals, [0, 1, 7, 14, 30]);

    getEl("info").querySelector(".info-h.sub .back").click();
    getEl("info-ralo-ttl").click();
    const numIn = getEl("info-ralo-num");
    const unitSel = getEl("info-ralo-unit");
    const applyBtn = getEl("info-ralo-apply");
    assert.ok(numIn && unitSel && applyBtn);
    assert.ok(getEl("info").querySelector(".info-ralo-custom"), "raloAutoDeleteQuickRow must render .info-ralo-custom");
    assert.equal(numIn.style.cssText, "", "#info-ralo-num must not have hardcoded inline width");

    fetchCalls.length = 0;
    numIn.value = "120";
    unitSel.value = "s";
    applyBtn.click();
    await flush(20);
    let ruleCall = fetchCalls.find((c) => c.url.includes("/api/auto-delete/quy_tac"));
    assert.ok(ruleCall);
    assert.equal(ruleCall.body.giu_toi_da, "120s");
    assert.equal(ruleCall.body.thread_id, "u9");

    fetchCalls.length = 0;
    numIn.value = "3";
    unitSel.value = "h";
    applyBtn.click();
    await flush(20);
    ruleCall = fetchCalls.find((c) => c.url.includes("/api/auto-delete/quy_tac"));
    assert.ok(ruleCall);
    assert.equal(ruleCall.body.giu_toi_da, "3h");
  });

  it("buildCountdownBadge(m) renders Ralo vs Zalo kind pills and exact countdown strings", async () => {
    const fixedNow = 1700000000000;
    class FixedDate extends Date {
      constructor(...args) { super(...(args.length ? args : [fixedNow])); }
      static now() { return fixedNow; }
    }
    const env = loadApp({ Date: FixedDate });
    await flush();
    const { hook } = env;
    const row = { id: "u1", type: "user", name: "An" };
    hook.S.cur = row;
    const nowSec = fixedNow / 1000;

    // 1. ralo_job -> .is-ralo + <span class="msg-ttl-k">Ralo</span> + "02:00"
    hook.S.threadAd = {
      key: "user|u1",
      byMsgId: new Map([["m_job", { id: 11, at: nowSec + 120, mode: "phia_toi" }]]),
      rule: null,
    };
    const rJob = hook.buildMsgRowEl({ _id: "m_job", _t: nowSec - 10, kind: "text", text: "hi", sender_id: "u1" }, true, false, false);
    const bJob = rJob.querySelector(".msg-ttl");
    assert.ok(bJob && bJob.classList.contains("is-ralo"));
    assert.equal(bJob.querySelector(".msg-ttl-k").textContent, "Ralo");
    assert.equal(bJob.querySelector(".msg-ttl-t").textContent, "02:00");

    // 2. ralo_rule -> .is-ralo + <span class="msg-ttl-k">Ralo</span> + "02:00"
    hook.S.threadAd = {
      key: "user|u1",
      byMsgId: new Map(),
      rule: { seconds: 180, mode: "auto" },
    };
    const rRule = hook.buildMsgRowEl({ _id: "m_rule", _t: nowSec - 60, kind: "text", text: "hi", sender_id: "u1" }, true, false, false);
    const bRule = rRule.querySelector(".msg-ttl");
    assert.ok(bRule && bRule.classList.contains("is-ralo"));
    assert.equal(bRule.querySelector(".msg-ttl-k").textContent, "Ralo");
    assert.equal(bRule.querySelector(".msg-ttl-t").textContent, "02:00");

    // 3. zalo_ttl -> .is-zalo + <span class="msg-ttl-k">Zalo</span> + "02:00"
    hook.S.threadAd = null;
    const rZalo = hook.buildMsgRowEl({ _id: "m_zalo", _t: nowSec - 30, ttl: 150000, kind: "text", text: "hi", sender_id: "u1" }, true, false, false);
    const bZalo = rZalo.querySelector(".msg-ttl");
    assert.ok(bZalo && bZalo.classList.contains("is-zalo"));
    assert.equal(bZalo.querySelector(".msg-ttl-k").textContent, "Máy chủ");
    assert.equal(bZalo.querySelector(".msg-ttl-t").textContent, "02:00");
  });

  it("buildSysMsgEl renders .sysmsg-autodelete with .ad-divider ('TIN NHẮN TỰ XÓA'), .ad-notice-pill, and 'Thay đổi' button", async () => {
    const env = loadApp();
    await flush();
    const { hook, getEl } = env;
    const m = {
      _id: "sys_ad_1",
      _t: 1700000000,
      kind: "system",
      auto_delete_notice: true,
      text: "Bạn đặt thời gian tự xóa là 1 ngày.",
    };
    const el = hook.buildRenderItemEl({ kind: "sys", key: "sys:sys_ad_1", sig: "sig1", m });
    assert.ok(el.classList.contains("sysmsg-autodelete"));
    const divider = el.querySelector(".ad-divider");
    assert.ok(divider);
    assert.equal(divider.textContent.trim(), "TIN NHẮN TỰ XÓA");
    const pill = el.querySelector(".ad-notice-pill");
    assert.ok(pill);
    assert.match(collectText(pill), /Bạn đặt thời gian tự xóa là 1 ngày\./);
    const changeBtn = pill.querySelector("button.ad-change-btn");
    assert.ok(changeBtn, "buildSysMsgEl must render button.ad-change-btn");
    assert.equal(changeBtn.textContent, "Thay đổi");

    assert.equal(getEl("ttl-pop").hidden, true);
    changeBtn.click();
    assert.equal(getEl("ttl-pop").hidden, false, "clicking 'Thay đổi' should open #ttl-pop");
  });

  it("sendRaw treats da_gui_nhung_chua_dat_duoc_lich (HTTP 503, sent:true) as sent without resend, and sticker/quote attach ralo_tu_xoa_sau & ralo_che_do", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/thread/u1/send")) {
          return {
            ok: false,
            status: 503,
            json: async () => ({
              ok: false,
              sent: true,
              status: "da_gui_nhung_chua_dat_duoc_lich",
              error: "da_gui_nhung_chua_dat_duoc_lich",
              warning: "Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo: disk full",
              message: { id: "m-sent-1", sender_id: "me1", text: "Tin đã gửi", time: 1700000000 },
            }),
          };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, fetchCalls } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "An" };

    const ok = await hook.sendRaw("Tin đã gửi");
    assert.equal(ok, true, "sendRaw must return true when sent:true even on 503 schedule error");
    assert.ok(hook.S.msgs.some((m) => m.id === "m-sent-1" || m._id === "m-sent-1"), "sent message must be rendered into S.msgs");
    assert.match(getEl("chat-notice").textContent, /Đã gửi tin, nhưng chưa đặt được lịch/);
    assert.match(getEl("toast").textContent, /Đã gửi tin, nhưng chưa đặt được lịch/);

    hook.S.composerRaloTtl = { sau: "45s", che_do: "phia_toi" };
    fetchCalls.length = 0;
    await hook.api("/api/svc/send_sticker", "POST", { thread_id: "u1", type: "user", sticker_id: 1, cate_id: 1, sticker_type: 1 });
    await hook.api("/api/svc/quote_message", "POST", { thread_id: "u1", type: "user", text: "trích dẫn" });
    const stickerCall = fetchCalls.find((c) => c.url.includes("/api/svc/send_sticker"));
    const quoteCall = fetchCalls.find((c) => c.url.includes("/api/svc/quote_message"));
    assert.ok(stickerCall);
    assert.equal(stickerCall.body.ralo_tu_xoa_sau, "45s");
    assert.equal(stickerCall.body.ralo_che_do, "phia_toi");
    assert.ok(quoteCall);
    assert.equal(quoteCall.body.ralo_tu_xoa_sau, "45s");
    assert.equal(quoteCall.body.ralo_che_do, "phia_toi");
  });

  it("SSE auto_delete_ttl handles sub-day TTL (3600000ms) and ttl=0 reset accurately", async () => {
    let sseListeners = null;
    const env = loadApp({
      ZaloSse: {
        createSseRecovery(cfg) {
          sseListeners = cfg.listeners;
          return { start() {}, stop() {}, resume() {} };
        },
        bindResumeEvents() {},
      },
    });
    await flush();
    const { hook, getEl } = env;
    hook.S.uid = "me1";
    hook.S.status = { login: true, uid: "me1" };
    hook.S.cur = { id: "u_sse", type: "user", name: "SSE User" };
    hook.S.conv = { "user|u_sse": { thread_id: "u_sse", thread_type: "user", name: "SSE User" } };
    hook.connectSse();
    assert.ok(sseListeners && typeof sseListeners.auto_delete_ttl === "function");

    sseListeners.auto_delete_ttl({ data: JSON.stringify({ thread_id: "u_sse", thread_type: "user", ttl: 3600000 }) });
    assert.equal(hook.S.cur.auto_delete_ttl, 3600000);
    assert.equal(hook.S.zaloTtlByThread["user|u_sse"], 1);
    assert.equal(getEl("msg-in").getAttribute("data-placeholder"), "Tin nhắn tự xóa");
    assert.equal(getEl("msg-in").classList.contains("is-ttl-mode"), true);
    assert.equal(hook.isThreadAutoDeleteActive(hook.S.cur), true);

    sseListeners.auto_delete_ttl({ data: JSON.stringify({ thread_id: "u_sse", thread_type: "user", ttl: 0 }) });
    assert.equal(hook.S.cur.auto_delete_ttl, 0);
    assert.equal(hook.S.zaloTtlByThread["user|u_sse"], 0);
    assert.notEqual(getEl("msg-in").getAttribute("data-placeholder"), "Tin nhắn tự xóa");
    assert.equal(getEl("msg-in").classList.contains("is-ttl-mode"), false);
    assert.equal(hook.isThreadAutoDeleteActive(hook.S.cur), false);
  });

  it("sendText on partial multi-part failure with ralo_auto_delete_error shows both send error and schedule warning and restores only remaining text", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/thread/u1/send")) {
          return {
            ok: false,
            status: 502,
            json: async () => ({
              error: "zalo_http_status=503",
              partial: true,
              sent: [{ id: "m1", text: "Đoạn 1", time: 1700000000 }],
              sent_parts: 1,
              parts: 2,
              remaining: "Đoạn 2 chưa gửi",
              ralo_auto_delete_status: "failed",
              ralo_auto_delete_error: "disk full",
            }),
          };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl, document } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "An" };
    const msgIn = getEl("msg-in");
    msgIn.replaceChildren(document.createTextNode("Đoạn 1\nĐoạn 2 chưa gửi"));

    await hook.sendText();

    const noticeText = getEl("chat-notice").textContent;
    const toastText = getEl("toast").textContent;
    assert.match(noticeText, /zalo_http_status=503/);
    assert.match(noticeText, /Chưa đặt được lịch tự xoá Ralo/);
    assert.match(noticeText, /disk full/);
    assert.match(toastText, /zalo_http_status=503/);
    assert.match(toastText, /Chưa đặt được lịch tự xoá Ralo/);
    assert.match(toastText, /disk full/);
    assert.equal(msgIn.textContent, "Đoạn 2 chưa gửi");
    assert.doesNotMatch(msgIn.textContent, /Đoạn 1/);
  });

  it("sendFiles keeps missing-schedule warning from separate caption when sendfile succeeds and /send returns 503 sent:true", async () => {
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/thread/u1/sendfile")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              ok: true,
              message: { id: "f1", kind: "file", file_name: "doc.pdf", time: 1700000000 },
            }),
          };
        }
        if (url.includes("/api/thread/u1/send")) {
          return {
            ok: false,
            status: 503,
            json: async () => ({
              ok: false,
              sent: true,
              status: "da_gui_nhung_chua_dat_duoc_lich",
              error: "da_gui_nhung_chua_dat_duoc_lich",
              ralo_auto_delete_error: "disk full",
              warning: "Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo: disk full",
            }),
          };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "An" };
    const pdfFile = { name: "doc.pdf", type: "application/pdf", size: 128 };

    const res = await hook.sendFiles([pdfFile], "Chú thích PDF");

    assert.equal(res.ok, 1);
    assert.equal(res.captionSent, true);
    const noticeEl = getEl("chat-notice");
    const toastEl = getEl("toast");
    assert.ok(noticeEl.textContent.trim().length > 0, "#chat-notice must not be cleared");
    assert.match(noticeEl.textContent, /Đã gửi 1 tệp\./);
    assert.match(noticeEl.textContent, /Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo: disk full/);
    assert.match(toastEl.textContent, /Đã gửi 1 tệp\./);
    assert.match(toastEl.textContent, /Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo: disk full/);
  });

  it("Issue 6: sendSticker treats HTTP 503 with sent:true, storage_status:'failed', ralo_auto_delete_status:'scheduled' as sent with server warning instead of retry error", async () => {
    let autoDeleteFetchCount = 0;
    const env = loadApp({
      fetch: async (url) => {
        if (url.includes("/api/svc/send_sticker")) {
          return {
            ok: false,
            status: 503,
            json: async () => ({
              ok: false,
              sent: true,
              storage_status: "failed",
              ralo_auto_delete_status: "scheduled",
              ralo_auto_delete: { id: 77, seconds: 60 },
              warning: "Đã gửi nhãn dán và đã đặt lịch tự xoá Ralo, nhưng chưa lưu được vào kho: disk full",
            }),
          };
        }
        if (url.includes("/api/auto-delete")) {
          autoDeleteFetchCount++;
          return { ok: true, status: 200, json: async () => ({ jobs: [], rule: null }) };
        }
        return undefined;
      },
    });
    await flush();
    const { hook, getEl } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "An" };

    await hook.sendSticker({ id: 101, cate_id: 2, type: 1, text: "Hi" });
    await flush(10);

    const noticeText = getEl("chat-notice").textContent;
    const toastText = getEl("toast").textContent;
    assert.doesNotMatch(noticeText, /Lỗi gửi nhãn dán/);
    assert.doesNotMatch(toastText, /Lỗi gửi nhãn dán/);
    assert.doesNotMatch(toastText, /thử gửi lại/i);
    assert.match(noticeText, /Đã gửi nhãn dán và đã đặt lịch tự xoá Ralo, nhưng chưa lưu được vào kho: disk full/);
    assert.match(toastText, /Đã gửi nhãn dán và đã đặt lịch tự xoá Ralo, nhưng chưa lưu được vào kho: disk full/);
    assert.ok(autoDeleteFetchCount >= 1, "must refresh thread auto-delete when ralo_auto_delete is returned");
  });
});

describe("Feature 4: Responsive Layout Contract (348px @ 18.8px & Wide Desktop) + Safari 15", () => {
  it("verifies responsive CSS rules in app.css and no :has( or color-mix( in added CSS", () => {
    // 1. .ttl-pop responsive width, max-height, overflow-y: auto, and phone breakpoint override
    assert.match(appCss, /\.ttl-pop\s*\{[^}]*width:\s*min\(23rem,\s*calc\(100vw - 1\.5rem\)\)/);
    assert.match(appCss, /\.ttl-pop\s*\{[^}]*max-height:\s*min\(75vh,\s*32rem\)/);
    assert.match(appCss, /\.ttl-pop\s*\{[^}]*overflow-y:\s*auto/);
    assert.match(appCss, /\.ttl-pop\s*\{[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /html\[data-bp="phone"\]\s+\.ttl-pop\s*\{[^}]*left:\s*0\.5rem[^}]*right:\s*0\.5rem[^}]*width:\s*auto/);

    // 2. .hidden-pin-box, .sysmsg-autodelete, .ad-notice-pill, .pin-bar, .pin-item-row, .ttl-ralo-row, .info-ralo-custom
    assert.match(appCss, /\.hidden-pin-box\s*\{[^}]*width:\s*min\(22rem,\s*calc\(100vw - 1\.5rem\)\)[^}]*max-width:\s*100%[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.sysmsg-autodelete\s*\{[^}]*max-width:\s*100%[^}]*width:\s*100%[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.ad-notice-pill\s*\{[^}]*flex-wrap:\s*wrap[^}]*max-width:\s*calc\(100% - 1rem\)[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.pin-bar\s*\{[^}]*min-width:\s*0[^}]*max-width:\s*100%[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.pin-item-row\s*\{[^}]*min-width:\s*0[^}]*max-width:\s*100%[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.ttl-ralo-row\s*\{[^}]*flex-wrap:\s*wrap[^}]*min-width:\s*0/);
    assert.match(appCss, /\.info-ralo-custom\s*\{[^}]*flex-wrap:\s*wrap[^}]*min-width:\s*0[^}]*max-width:\s*100%[^}]*box-sizing:\s*border-box/);

    // Đảm bảo không có chiều rộng cố định px vượt quá 348px trong các block mới
    const pinCssBlock = appCss.slice(appCss.indexOf(".pin-bar {"), appCss.indexOf("/* Tìm tin nhắn trong hội thoại"));
    const featureTailCss = appCss.slice(appCss.indexOf(".ttl-pop {"), appCss.indexOf("/* Điều hướng 5 tab như app Zalo"));
    for (const cssSlice of [pinCssBlock, featureTailCss]) {
      assert.ok(cssSlice.length > 50);
      assert.equal(cssSlice.includes(":has("), false, "added CSS must not use :has() (Safari 15)");
      assert.equal(cssSlice.includes("color-mix("), false, "added CSS must not use color-mix() (Safari 15)");
      const pxMatches = [...cssSlice.matchAll(/(?:^|[;\s{])(?:width|min-width|max-width):\s*(\d+(?:\.\d+)?)px/g)].map((m) => Number(m[1]));
      for (const px of pxMatches) {
        assert.ok(px <= 348, `fixed pixel value ${px}px exceeds 348px phone viewport`);
      }
      const remWidthMatches = [...cssSlice.matchAll(/(?:^|[;\s{])width:\s*(\d+(?:\.\d+)?)rem/g)].map((m) => Number(m[1]));
      for (const rem of remWidthMatches) {
        assert.ok(rem <= 18.5, `fixed rem width ${rem}rem exceeds ~18.5rem (348px @ 18.8px)`);
      }
    }
  });
});
