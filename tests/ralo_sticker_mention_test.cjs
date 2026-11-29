// Regression tests for:
// 1. Bug 2 (Stickers in JS via real static/zalo/app.js + __ZALO_TEST_HOOK__):
//    - renderMsgs() renders chat.sticker inside a .msg bubble (not .sysmsg), fetches /api/stickers/category/{catId},
//      caches the URL, updates DOM with <img class="sticker-img">, and reuses cache on second render without refetch.
//    - Fallback to /api/stickers/detail/{id} when category lacks sticker or cat_id is empty.
//    - Fallback text "[Sticker]" and no <img> when sticker has no id/url.
//    - Legacy stored row (kind: "system", raw.msgType: "chat.sticker") renders as sticker bubble with <img>, not .sysmsg.
// 2. Bug 3 (Outgoing mention contrast in static/zalo/app.css + static/zalo/look.js):
//    - .mention keeps color: var(--accent-fg).
//    - .msg.out .bub .mention exists, does not use bare color: inherit, and uses color-mix(in srgb, var(--accent-fg) var(--mention-out-mix, ...), var(--bubble-out-ink)).
//    - Parses --mention-out-mix from :root and all 5 dark theme blocks (dark, auto inside prefers-color-scheme: dark, midnight, forest, amoled)
//      and verifies WCAG AA contrast >= 4.5:1 across ALL 10 themes (both dynamic look.js and fixed theme bubble-out) x ALL 7 accents.

"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const appCssPath = path.join(ROOT, "static", "zalo", "app.css");
const lookJsPath = path.join(ROOT, "static", "zalo", "look.js");

const appSrc = fs.readFileSync(appJsPath, "utf8");
const cssSrc = fs.readFileSync(appCssPath, "utf8");
const lookSrc = fs.readFileSync(lookJsPath, "utf8");

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let text = "";
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children,
      listeners,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      value: "",
      checked: false,
      disabled: false,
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
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") el.id = s;
        if (k === "class") el.className = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) { for (const fn of listeners[e.type] || []) fn.call(el, e); },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) { children.push(...c.children); c.children = []; return c; }
        children.push(c);
        return c;
      },
      insertBefore(c) {
        if (!c) return c;
        if (c.nodeType === 11) { children.unshift(...c.children); c.children = []; return c; }
        children.unshift(c);
        return c;
      },
      get firstChild() { return children[0] || null; },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { children.push(...c.children); c.children = []; }
          else if (c.nodeType) children.push(c);
          else children.push({ nodeType: 3, textContent: String(c) });
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      after() {},
      replaceWith() {},
      remove() {},
      focus() {},
      blur() {},
      scrollIntoView() {},
      closest(sel) { return sel === ".msg" || sel === "div" ? el : null; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.nodeType === 1 && c.contains && c.contains(target));
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const parts = sel.split(".");
        const tagFilter = parts[0] ? parts[0].toUpperCase() : "";
        const clsFilter = parts.slice(1).filter(Boolean);
        function walk(node) {
          for (const c of node.children || []) {
            if (!c || c.nodeType !== 1) continue;
            const okTag = !tagFilter || c.tagName === tagFilter;
            const okCls = clsFilter.every((cls) => c.classList && c.classList.contains(cls));
            if (okTag && okCls) out.push(c);
            walk(c);
          }
        }
        walk(el);
        return out;
      },
      get textContent() { return text || children.map((c) => c.textContent || "").join(""); },
      set textContent(v) { text = String(v ?? ""); children.length = 0; },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
      _attrs: attrs,
    };
    for (const k of ["src", "href", "poster", "preload", "alt", "loading", "download", "target", "rel", "type", "name", "referrerpolicy"]) {
      Object.defineProperty(el, k, {
        get() { return attrs[k]; },
        set(v) { attrs[k] = String(v); },
        enumerable: true,
        configurable: true,
      });
    }
    for (const k of ["controls", "playsinline"]) {
      Object.defineProperty(el, k, {
        get() { return Object.prototype.hasOwnProperty.call(attrs, k) ? true : undefined; },
        set(v) { if (v) attrs[k] = ""; else delete attrs[k]; },
        enumerable: true,
        configurable: true,
      });
    }
    return el;
  }

  const getEl = (id) => {
    const key = String(id);
    if (!elements.has(key)) elements.set(key, makeEl(key));
    return elements.get(key);
  };

  const document = {
    getElementById: getEl,
    querySelector: (sel) => getEl(sel.replace(/^[#.]/, "")),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(type, fn, opts) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push({ fn, once: Boolean(opts && opts.once) });
    },
    removeEventListener(type, fn) {
      if (!docListeners.has(type)) return;
      docListeners.set(type, docListeners.get(type).filter((entry) => entry.fn !== fn));
    },
    body: makeEl("body", "body"),
    activeElement: { tagName: "BODY" },
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl, docListeners };
}

function createSandbox(opts = {}) {
  const { document, getEl, docListeners } = createMockDom();
  let hookData = null;
  const stickerFetches = [];

  class FakeImage {
    constructor() {
      this.naturalWidth = 640;
      this.naturalHeight = 480;
    }
  }

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    RegExp,
    Number,
    String,
    Boolean,
    Promise,
    Error,
    TypeError,
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document,
    window: null,
    Image: FakeImage,
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async (url, init) => {
      const sUrl = String(url);
      if (sUrl.startsWith("/api/stickers/")) {
        stickerFetches.push(sUrl);
        if (opts.onStickerFetch) {
          const payload = await opts.onStickerFetch(sUrl, init);
          return {
            ok: true,
            status: 200,
            json: async () => payload,
            text: async () => JSON.stringify(payload),
          };
        }
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({ ok: true }),
        text: async () => "{}",
      };
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {},
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(appSrc, sandbox, { filename: appJsPath });

  return { sandbox, hook: hookData, document, getEl, docListeners, stickerFetches };
}

async function flushAsync() {
  for (let i = 0; i < 6; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
}

// =============================================================================
// 1. Bug 2: Stickers in static/zalo/app.js via __ZALO_TEST_HOOK__
// =============================================================================

test("Bug 2.1: sticker message renders in .msg bubble, fetches /api/stickers/category/100, caches URL, and reuses cache on 2nd render", async () => {
  const stickerUrl = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=54321&size=130";
  const { hook, getEl, stickerFetches } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/100")) {
        return {
          ok: true,
          items: [
            { id: "54321", cate_id: "100", type: 1, url: stickerUrl, text: "Vẫy tay" },
          ],
        };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  const stickerMsg = {
    id: "stk-1",
    kind: "sticker",
    direction: "in",
    is_self: false,
    sender_id: "6115500000758",
    time: 1795753500,
    text: "",
    sticker: { id: "54321", cat_id: "100", type: 1 },
    raw: { msgType: "chat.sticker", content: { catId: 100, id: 54321, type: 1 } },
  };

  hook.mergeMsgs([stickerMsg]);
  hook.renderMsgs();

  const msgsBox = getEl("msgs");
  assert.equal(msgsBox.querySelectorAll("div.sysmsg").length, 0, "sticker must NOT render as .sysmsg");
  const bubbles = msgsBox.querySelectorAll("div.msg");
  assert.equal(bubbles.length, 1, "sticker must render inside a .msg bubble");

  await flushAsync();

  assert.equal(stickerFetches.length, 1, "should call /api/stickers/category/100 once");
  assert.match(stickerFetches[0], /^\/api\/stickers\/category\/100(\?|$)/);
  assert.equal(hook.S.stickerUrls.get("54321")?.url, stickerUrl, "sticker URL must be cached in S.stickerUrls");

  const imgs = msgsBox.querySelectorAll("img.sticker-img");
  assert.equal(imgs.length, 1, "DOM must update with <img class='sticker-img'>");
  assert.equal(imgs[0].getAttribute("src"), stickerUrl);
  assert.equal(imgs[0].getAttribute("alt"), "Vẫy tay");

  // Second render should reuse S.stickerUrls cache without extra API fetch
  hook.renderMsgs();
  await flushAsync();

  assert.equal(stickerFetches.length, 1, "second render must use cache without extra API fetch");
  const imgsAfter = msgsBox.querySelectorAll("img.sticker-img");
  assert.equal(imgsAfter.length, 1);
  assert.equal(imgsAfter[0].getAttribute("src"), stickerUrl);
});

test("Bug 2.2: falls back to /api/stickers/detail/{id} when category lacks sticker or cat_id is empty", async () => {
  const detailUrlA = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=77701&size=130";
  const detailUrlB = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=77702&size=130";
  const { hook, getEl, stickerFetches } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/200")) {
        return { ok: true, items: [{ id: "99999", url: "https://zalo-api.zadn.vn/other.webp" }] };
      }
      if (url.startsWith("/api/stickers/detail/77701")) {
        return { ok: true, item: { id: "77701", url: detailUrlA, text: "Cười" } };
      }
      if (url.startsWith("/api/stickers/detail/77702")) {
        return { ok: true, item: { id: "77702", url: detailUrlB, text: "Tim" } };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  const msgMissingInCat = {
    id: "stk-cat-miss",
    kind: "sticker",
    direction: "in",
    sender_id: "6115500000758",
    time: 1795753510,
    sticker: { id: "77701", cat_id: "200", type: 1 },
    raw: { msgType: "chat.sticker", content: { catId: 200, id: 77701, type: 1 } },
  };
  const msgEmptyCat = {
    id: "stk-no-cat",
    kind: "sticker",
    direction: "in",
    sender_id: "6115500000758",
    time: 1795753520,
    sticker: { id: "77702", cat_id: "", type: 1 },
    raw: { msgType: "chat.sticker", content: { id: 77702, type: 1 } },
  };

  hook.mergeMsgs([msgMissingInCat, msgEmptyCat]);
  hook.renderMsgs();
  await flushAsync();

  assert.equal(stickerFetches.filter((u) => u.startsWith("/api/stickers/category/200")).length, 1);
  assert.equal(stickerFetches.filter((u) => u.startsWith("/api/stickers/detail/77701")).length, 1);
  assert.equal(stickerFetches.filter((u) => u.startsWith("/api/stickers/detail/77702")).length, 1);

  const imgs = getEl("msgs").querySelectorAll("img.sticker-img");
  assert.equal(imgs.length, 2, "both fallback paths must render <img class='sticker-img'>");
  assert.deepEqual(imgs.map((img) => img.getAttribute("src")), [detailUrlA, detailUrlB]);
});

test("Bug 2.3: chat.sticker without id renders .filecard.media-unavail.sticker-unavail with sticker icon and NO <img>", async () => {
  const { hook, getEl, stickerFetches } = createSandbox();
  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  const noIdMsg = {
    id: "stk-noid",
    kind: "sticker",
    direction: "in",
    sender_id: "6115500000758",
    time: 1795753530,
    text: "",
    sticker: null,
    raw: { msgType: "chat.sticker", content: "[Sticker]" },
  };

  hook.mergeMsgs([noIdMsg]);
  hook.renderMsgs();
  await flushAsync();

  assert.equal(stickerFetches.length, 0, "must not call sticker APIs when id is missing");
  const msgsBox = getEl("msgs");
  assert.equal(msgsBox.querySelectorAll("div.sysmsg").length, 0);
  assert.equal(msgsBox.querySelectorAll("div.msg").length, 1);
  assert.equal(msgsBox.querySelectorAll("img").length, 0, "must NOT render any <img>");
  const bub = msgsBox.querySelector("div.bub");
  assert.ok(bub, "unavailable sticker should render inside div.bub");
  const card = bub.querySelector(".filecard.media-unavail.sticker-unavail");
  assert.ok(card, "must render .filecard.media-unavail.sticker-unavail");
  const iconSvg = card.querySelector("svg");
  assert.ok(iconSvg, "must render sticker SVG icon");
  assert.equal(iconSvg.getAttribute("data-i"), "sticker");
  assert.ok(card.textContent.includes("Sticker"));
  assert.ok(card.textContent.includes("Sticker chỉ có trên điện thoại"));
  assert.equal(bub.textContent.includes("[Sticker]"), false, `bubble text must NOT contain raw [Sticker], got: ${bub.textContent}`);
});

test("Bug 2.4: legacy stored row (kind: 'system' + raw.msgType: 'chat.sticker') renders as sticker bubble with <img>, not .sysmsg", async () => {
  const stickerUrl = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=54321&size=130";
  const { hook, getEl, stickerFetches } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/100")) {
        return { ok: true, items: [{ id: "54321", cate_id: "100", type: 1, url: stickerUrl }] };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  const legacyRow = {
    id: "stk-legacy",
    kind: "system",
    direction: "in",
    sender_id: "6115500000758",
    time: 1795753540,
    text: "[Sticker]",
    raw: { msgType: "chat.sticker", content: { catId: 100, id: 54321, type: 1 } },
  };

  hook.mergeMsgs([legacyRow]);
  hook.renderMsgs();
  await flushAsync();

  const msgsBox = getEl("msgs");
  assert.equal(msgsBox.querySelectorAll("div.sysmsg").length, 0, "legacy chat.sticker row must NOT render as .sysmsg");
  assert.equal(msgsBox.querySelectorAll("div.msg").length, 1, "legacy chat.sticker row must render as .msg bubble");
  assert.equal(stickerFetches.length, 1);
  const imgs = msgsBox.querySelectorAll("img.sticker-img");
  assert.equal(imgs.length, 1);
  assert.equal(imgs[0].getAttribute("src"), stickerUrl);
});

// =============================================================================
// 2. Bug 3: Outgoing mention contrast in static/zalo/app.css + static/zalo/look.js
// =============================================================================

function parseCssDecls(body) {
  const decls = [];
  for (const part of body.split(";")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    if (colon < 0) continue;
    decls.push([trimmed.slice(0, colon).trim(), trimmed.slice(colon + 1).trim()]);
  }
  return decls;
}

function declMap(body) {
  const map = new Map();
  for (const [k, v] of parseCssDecls(body)) map.set(k, v);
  return map;
}

function extractCssBlock(src, selectorRegex) {
  const m = selectorRegex.exec(src);
  assert.ok(m, `missing CSS block matching ${selectorRegex}`);
  let idx = m.index + m[0].length;
  let depth = 1;
  while (idx < src.length && depth > 0) {
    if (src[idx] === "{") depth++;
    else if (src[idx] === "}") depth--;
    idx++;
  }
  assert.equal(depth, 0, `unclosed CSS block for ${selectorRegex}`);
  return src.slice(m.index + m[0].length, idx - 1);
}

function tryExtractCssBlock(src, selectorRegex) {
  const m = selectorRegex.exec(src);
  if (!m) return null;
  let idx = m.index + m[0].length;
  let depth = 1;
  while (idx < src.length && depth > 0) {
    if (src[idx] === "{") depth++;
    else if (src[idx] === "}") depth--;
    idx++;
  }
  assert.equal(depth, 0, `unclosed CSS block for ${selectorRegex}`);
  return src.slice(m.index + m[0].length, idx - 1);
}

function extractAllCssBlocks(src, selectorRegex) {
  const out = [];
  const flags = selectorRegex.flags.includes("g") ? selectorRegex.flags : selectorRegex.flags + "g";
  const re = new RegExp(selectorRegex.source, flags);
  let m;
  while ((m = re.exec(src)) !== null) {
    let idx = m.index + m[0].length;
    let depth = 1;
    while (idx < src.length && depth > 0) {
      if (src[idx] === "{") depth++;
      else if (src[idx] === "}") depth--;
      idx++;
    }
    assert.equal(depth, 0, `unclosed CSS block for ${selectorRegex}`);
    out.push(src.slice(m.index + m[0].length, idx - 1));
  }
  return out;
}

function parseHexRgb(hex) {
  const h = hex.trim().toLowerCase();
  if (/^#[0-9a-f]{6}$/.test(h)) {
    return [parseInt(h.slice(1, 3), 16), parseInt(h.slice(3, 5), 16), parseInt(h.slice(5, 7), 16)];
  }
  if (/^#[0-9a-f]{3}$/.test(h)) {
    return [
      parseInt(h[1] + h[1], 16),
      parseInt(h[2] + h[2], 16),
      parseInt(h[3] + h[3], 16),
    ];
  }
  throw new Error(`Unsupported color literal: ${hex}`);
}

function splitTopLevelArgs(str) {
  const out = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < str.length; i++) {
    const ch = str[i];
    if (ch === "(") depth++;
    else if (ch === ")") depth--;
    else if (ch === "," && depth === 0) {
      out.push(str.slice(start, i).trim());
      start = i + 1;
    }
  }
  out.push(str.slice(start).trim());
  return out;
}

function splitTopLevelSpace(str) {
  let depth = 0;
  let splitIdx = -1;
  for (let i = 0; i < str.length; i++) {
    const ch = str[i];
    if (ch === "(") depth++;
    else if (ch === ")") depth--;
    else if (/\s/.test(ch) && depth === 0) splitIdx = i;
  }
  assert.ok(splitIdx > 0, `Expected top-level space in color-mix arg: ${str}`);
  return [str.slice(0, splitIdx).trim(), str.slice(splitIdx + 1).trim()];
}

function evalCssColor(expr, vars) {
  const s = expr.trim();
  if (s.startsWith("#")) return parseHexRgb(s);
  if (s.startsWith("var(") && s.endsWith(")")) {
    const args = splitTopLevelArgs(s.slice(4, -1));
    const key = args[0];
    if (vars.has(key)) return evalCssColor(vars.get(key), vars);
    if (args.length > 1) return evalCssColor(args[1], vars);
    throw new Error(`Unresolved CSS variable: ${key}`);
  }
  if (s.startsWith("color-mix(") && s.endsWith(")")) {
    const args = splitTopLevelArgs(s.slice("color-mix(".length, -1));
    assert.equal(args[0], "in srgb", `Expected color-mix(in srgb, ...), got: ${s}`);
    assert.equal(args.length, 3, `Expected 3 args in color-mix, got: ${s}`);
    const [c1Expr, pctExpr] = splitTopLevelSpace(args[1]);
    const p1 = evalCssPercent(pctExpr, vars) / 100;
    const p2 = 1 - p1;
    const rgb1 = evalCssColor(c1Expr, vars);
    const rgb2 = evalCssColor(args[2], vars);
    return [
      rgb1[0] * p1 + rgb2[0] * p2,
      rgb1[1] * p1 + rgb2[1] * p2,
      rgb1[2] * p1 + rgb2[2] * p2,
    ];
  }
  throw new Error(`Unsupported CSS color expression: ${s}`);
}

function evalCssPercent(expr, vars) {
  const s = expr.trim();
  if (s.endsWith("%")) return parseFloat(s.slice(0, -1));
  if (s.startsWith("var(") && s.endsWith(")")) {
    const args = splitTopLevelArgs(s.slice(4, -1));
    const key = args[0];
    if (vars.has(key)) return evalCssPercent(vars.get(key), vars);
    if (args.length > 1) return evalCssPercent(args[1], vars);
  }
  throw new Error(`Unsupported CSS percentage expression: ${s}`);
}

function relLum([r8, g8, b8]) {
  const [r, g, b] = [r8, g8, b8].map((v) => {
    const c = v / 255;
    return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(rgbA, rgbB) {
  const [l1, l2] = [relLum(rgbA), relLum(rgbB)].sort((a, b) => b - a);
  return (l1 + 0.05) / (l2 + 0.05);
}

function loadLookModule({ isDark = false } = {}) {
  let darkMode = Boolean(isDark);
  const props = new Map();
  const rootEl = {
    dataset: {},
    style: {
      setProperty(k, v) { props.set(k, String(v)); },
      removeProperty(k) { props.delete(k); },
      getPropertyValue(k) { return props.get(k) || ""; },
    },
  };
  const ctx = {
    window: null,
    document: { readyState: "loading", documentElement: rootEl, addEventListener() {} },
    localStorage: { getItem: () => null, setItem() {} },
    matchMedia: (q) => ({ matches: String(q).includes("prefers-color-scheme: dark") ? darkMode : false }),
    setTimeout,
    clearTimeout,
    Promise,
    JSON,
    Object,
    Number,
    Math,
  };
  ctx.window = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(lookSrc, ctx, { filename: lookJsPath });
  return {
    Look: ctx.Look,
    rootEl,
    props,
    setDark(v) { darkMode = Boolean(v); },
  };
}

test("Bug 3.1: .mention keeps var(--accent-fg), .msg.out .bub .mention has Safari 15 fallback (not inherit) and @supports color-mix with --mention-out-mix", () => {
  const mentionBody = extractCssBlock(cssSrc, /(?:^|\n)\.mention\s*\{/);
  const mentionDecls = declMap(mentionBody);
  assert.equal(mentionDecls.get("color"), "var(--accent-fg)", "incoming .mention must keep color: var(--accent-fg)");

  const outMentionBaseBody = extractCssBlock(cssSrc, /(?:^|\n)\.msg\.out\s+\.bub\s+\.mention\s*\{/);
  const baseColorDecls = parseCssDecls(outMentionBaseBody).filter(([k]) => k === "color").map(([, v]) => v);
  assert.ok(baseColorDecls.length >= 1, ".msg.out .bub .mention base rule must declare color");
  assert.ok(
    !baseColorDecls.some((v) => v === "inherit"),
    `.msg.out .bub .mention base rule must NOT use bare color: inherit (found: ${baseColorDecls.join(", ")})`
  );
  const baseColor = baseColorDecls[baseColorDecls.length - 1];
  assert.equal(
    baseColor,
    "var(--mention-out-fg, var(--bubble-out-ink))",
    `unexpected Safari 15 base .msg.out .bub .mention color: ${baseColor}`
  );

  const supportsBody = extractAllCssBlocks(
    cssSrc,
    /@supports\s*\(\s*color:\s*color-mix\(in srgb,\s*red 50%,\s*blue\)\s*\)\s*\{/
  ).join("\n");
  assert.ok(supportsBody.length > 0, "app.css must contain @supports (color: color-mix(in srgb, red 50%, blue))");

  const outMentionSupBody = extractCssBlock(supportsBody, /\.msg\.out\s+\.bub\s+\.mention\s*\{/);
  const supColorDecls = parseCssDecls(outMentionSupBody).filter(([k]) => k === "color").map(([, v]) => v);
  assert.ok(supColorDecls.length >= 1, "@supports .msg.out .bub .mention must declare color");
  assert.ok(
    !supColorDecls.some((v) => v === "inherit"),
    `@supports .msg.out .bub .mention must NOT use bare color: inherit (found: ${supColorDecls.join(", ")})`
  );
  const modernColor = supColorDecls[supColorDecls.length - 1];
  assert.match(
    modernColor,
    /^color-mix\(\s*in srgb\s*,\s*var\(--accent-fg\)\s+var\(--mention-out-mix,\s*\d+%\)\s*,\s*var\(--bubble-out-ink\)\s*\)$/,
    `unexpected @supports .msg.out .bub .mention color: ${modernColor}`
  );
});

test("Bug 3.2: --mention-out-mix & --mention-out-fg are defined, and WCAG AA >= 4.5:1 holds in both Safari 15 & @supports color-mix across all 10 themes x 7 accents (dynamic & fixed)", () => {
  const rootBlock = extractCssBlock(cssSrc, /(?:^|\n):root\s*\{/);
  const darkBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="dark"\]\s*\{/);
  const autoDarkOuter = extractCssBlock(cssSrc, /@media\s*\(\s*prefers-color-scheme:\s*dark\s*\)\s*\{/);
  const autoDarkBlock = extractCssBlock(autoDarkOuter, /:root\[data-theme="auto"\]\s*\{/);
  const midnightBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="midnight"\]\s*\{/);
  const contrastBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="contrast"\]\s*\{/);
  const sepiaBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="sepia"\]\s*\{/);
  const forestBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="forest"\]\s*\{/);
  const amoledBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="amoled"\]\s*\{/);
  const roseBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="rose"\]\s*\{/);
  const oceanBlock = extractCssBlock(cssSrc, /(?:^|\n):root\[data-theme="ocean"\]\s*\{/);

  const supportsBody = extractAllCssBlocks(
    cssSrc,
    /@supports\s*\(\s*color:\s*color-mix\(in srgb,\s*red 50%,\s*blue\)\s*\)\s*\{/
  ).join("\n");
  const rootSupportsBlock = extractCssBlock(supportsBody, /:root\s*\{/);
  const autoDarkSupportsOuter = tryExtractCssBlock(supportsBody, /@media\s*\(\s*prefers-color-scheme:\s*dark\s*\)\s*\{/);

  const rootVars = declMap(rootBlock);
  const rootSupportsVars = declMap(rootSupportsBlock);
  assert.ok(rootVars.get("--mention-out-mix"), ":root must define --mention-out-mix");
  assert.ok(rootVars.get("--mention-out-fg"), ":root must define --mention-out-fg");

  const darkThemes = [
    ["dark", darkBlock],
    ["auto-dark", autoDarkBlock],
    ["midnight", midnightBlock],
    ["forest", forestBlock],
    ["amoled", amoledBlock],
  ];
  for (const [name, blk] of darkThemes) {
    const vars = declMap(blk);
    assert.ok(vars.get("--mention-out-mix"), `${name} dark theme block must define --mention-out-mix`);
    assert.ok(vars.get("--mention-out-fg"), `${name} dark theme block must define --mention-out-fg`);
  }

  const outMentionBaseBody = extractCssBlock(cssSrc, /(?:^|\n)\.msg\.out\s+\.bub\s+\.mention\s*\{/);
  const baseColorDecls = parseCssDecls(outMentionBaseBody).filter(([k]) => k === "color").map(([, v]) => v);
  const baseMentionColorExpr = baseColorDecls[baseColorDecls.length - 1];

  const outMentionSupBody = extractCssBlock(supportsBody, /\.msg\.out\s+\.bub\s+\.mention\s*\{/);
  const supColorDecls = parseCssDecls(outMentionSupBody).filter(([k]) => k === "color").map(([, v]) => v);
  const modernMentionColorExpr = supColorDecls[supColorDecls.length - 1];

  // Parse ACCENTS from static/zalo/look.js and verify Look.apply()
  const accentsMatch = lookSrc.match(/var\s+ACCENTS\s*=\s*\{([^}]*)\}/);
  assert.ok(accentsMatch, "could not find ACCENTS in look.js");
  const accents = [...accentsMatch[1].matchAll(/([a-z]+)\s*:\s*"(#[0-9a-fA-F]{6})"/g)].map((m) => ({
    key: m[1],
    hex: m[2],
  }));
  assert.equal(accents.length, 7, `expected 7 accents in look.js, got ${accents.length}`);

  const themes = [
    ["light", rootBlock, rootSupportsBlock],
    ["dark", darkBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="dark"\]\s*\{/)],
    ["auto-dark", autoDarkBlock, autoDarkSupportsOuter ? tryExtractCssBlock(autoDarkSupportsOuter, /:root\[data-theme="auto"\]\s*\{/) : null],
    ["midnight", midnightBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="midnight"\]\s*\{/)],
    ["contrast", contrastBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="contrast"\]\s*\{/)],
    ["sepia", sepiaBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="sepia"\]\s*\{/)],
    ["forest", forestBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="forest"\]\s*\{/)],
    ["amoled", amoledBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="amoled"\]\s*\{/)],
    ["rose", roseBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="rose"\]\s*\{/)],
    ["ocean", oceanBlock, tryExtractCssBlock(supportsBody, /:root\[data-theme="ocean"\]\s*\{/)],
  ];

  const { Look, props, setDark } = loadLookModule();

  for (const [themeName, themeBlock, themeSupportsBlock] of themes) {
    const themeVars = declMap(themeBlock);
    const themeSupportsVars = themeSupportsBlock ? declMap(themeSupportsBlock) : new Map();

    for (const acc of accents) {
      setDark(themeName === "auto-dark");
      Look.set({ theme: themeName === "auto-dark" ? "auto" : themeName, accent: acc.key });

      // 1) Safari 15 fallback — Dynamic look.js
      const safariDynVars = new Map([...rootVars, ...themeVars, ...props]);
      const safariDynRatio = contrastRatio(
        evalCssColor(baseMentionColorExpr, safariDynVars),
        evalCssColor(safariDynVars.get("--bubble-out"), safariDynVars)
      );
      assert.ok(
        safariDynRatio >= 4.5,
        `Safari 15 Dynamic look.js contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${safariDynRatio.toFixed(2)}:1`
      );

      // 2) Safari 15 fallback — Fixed theme CSS
      const safariFixedVars = new Map([...rootVars, ...themeVars]);
      safariFixedVars.set("--accent", acc.hex);
      const safariFixedRatio = contrastRatio(
        evalCssColor(baseMentionColorExpr, safariFixedVars),
        evalCssColor(safariFixedVars.get("--bubble-out"), safariFixedVars)
      );
      assert.ok(
        safariFixedRatio >= 4.5,
        `Safari 15 Fixed theme contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${safariFixedRatio.toFixed(2)}:1`
      );

      // 3) Modern @supports (color: color-mix(...)) — Dynamic look.js
      const modernDynVars = new Map([...rootVars, ...rootSupportsVars, ...themeVars, ...themeSupportsVars, ...props]);
      const modernDynRatio = contrastRatio(
        evalCssColor(modernMentionColorExpr, modernDynVars),
        evalCssColor(modernDynVars.get("--bubble-out"), modernDynVars)
      );
      assert.ok(
        modernDynRatio >= 4.5,
        `Modern @supports Dynamic look.js contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${modernDynRatio.toFixed(2)}:1`
      );

      // 4) Modern @supports (color: color-mix(...)) — Fixed theme CSS
      const modernFixedVars = new Map([...rootVars, ...rootSupportsVars, ...themeVars, ...themeSupportsVars]);
      modernFixedVars.set("--accent", acc.hex);
      const modernFixedRatio = contrastRatio(
        evalCssColor(modernMentionColorExpr, modernFixedVars),
        evalCssColor(modernFixedVars.get("--bubble-out"), modernFixedVars)
      );
      assert.ok(
        modernFixedRatio >= 4.5,
        `Modern @supports Fixed theme contrast < 4.5 for theme=${themeName}, accent=${acc.key} (${acc.hex}): ${modernFixedRatio.toFixed(2)}:1`
      );
    }
  }
});
