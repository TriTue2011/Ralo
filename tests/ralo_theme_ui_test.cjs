// Kiểm thử giao diện Ralo WebUI:
// 1. Look (look.js): mặc định accent "ralo" => --accent = #CE422B, đổi accent => đổi màu phái sinh, giá trị lạ => về mặc định, tương phản WCAG AA >= 4.5:1.
// 2. CSS (app.css): không còn #0068ff / #005ae0 / 0, 104, 255 cứng; có --accent #CE422B, --elev-1/2/3, --r, --accent-fg, color-mix(), .head.scrolled, .rail-btn::before, attr(data-label), prefers-reduced-motion.
// 3. Chip danh mục + cuộn đầu khung chat + đột biến (app.js thật chạy trong vm qua __ZALO_TEST_HOOK__).
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const lookPath = path.join(ROOT, "static", "zalo", "look.js");
const cssPath = path.join(ROOT, "static", "zalo", "app.css");
const appPath = path.join(ROOT, "static", "zalo", "app.js");

const lookSrc = fs.readFileSync(lookPath, "utf8");
const cssSrc = fs.readFileSync(cssPath, "utf8");
const appSrc = fs.readFileSync(appPath, "utf8");

function lum(hex) {
  const [r, g, b] = [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function ratio(a, b) {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

function loadLookVm(initialStorage = {}) {
  const store = Object.assign({}, initialStorage);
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
    document: {
      readyState: "loading",
      documentElement: rootEl,
      addEventListener() {},
    },
    localStorage: {
      getItem(k) { return Object.prototype.hasOwnProperty.call(store, k) ? store[k] : null; },
      setItem(k, v) { store[k] = String(v); },
    },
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
  vm.runInContext(lookSrc, ctx, { filename: lookPath });
  return { Look: ctx.Look, rootEl, store, props };
}

function createAppVm(customSrc) {
  const byId = new Map();
  const docListeners = new Map();
  const winListeners = new Map();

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
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      scrollWidth: 100,
      clientWidth: 100,
      scrollLeft: 0,
      value: "",
      checked: false,
      disabled: false,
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
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) { for (const fn of listeners[e.type] || []) fn.call(el, e); },
      click() { el.dispatchEvent({ type: "click", target: el, preventDefault() {} }); },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { children.push(...c.children); c.children = []; }
          else if (c.nodeType) children.push(c);
          else children.push({ nodeType: 3, textContent: String(c) });
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith() {},
      after() {},
      remove() {},
      focus() {},
      blur() {},
      closest() { return null; },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (sel === "button" && c.tagName === "BUTTON") out.push(c);
            else if (sel === "select" && c.tagName === "SELECT") out.push(c);
            else if (sel === "svg" && c.tagName === "SVG") out.push(c);
            else if (sel === ".chip" && c.classList.contains("chip")) out.push(c);
            else if (sel.startsWith("[data-cat=") && c.getAttribute("data-cat") === sel.slice(10, -1).replace(/['"]/g, "")) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "acc-quick-row", "acc-quick", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    byId.set(id, makeEl(id));
  }

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");

  let hooks = null;
  const ctx = {
    window: null,
    self: null,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    localStorage: { getItem: () => null, setItem() {} },
    fetch: async () => ({ ok: true, status: 200, json: async () => ({}) }),
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: class {},
    CSS: { escape: (x) => String(x) },
    setTimeout,
    clearTimeout,
    setInterval: () => 1,
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: {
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
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return null;
      },
      querySelectorAll: () => [],
      addEventListener: (t, fn) => (docListeners.set(t, [...(docListeners.get(t) || []), fn])),
    },
    addEventListener: (t, fn) => (winListeners.set(t, [...(winListeners.get(t) || []), fn])),
    console,
    Map,
    Set,
    Date,
    Math,
    Number,
    String,
    Array,
    Object,
    JSON,
    Promise,
    Error,
    RegExp,
    encodeURIComponent,
    decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(customSrc || appSrc, ctx, { filename: appPath });
  return { hooks, byId, chatHead };
}

test("LOOK: mặc định accent 'ralo' = #CE422B, Look.apply() đặt hex thực + --accent-rgb, đổi accent đổi biến phái sinh, giá trị lạ về mặc định", () => {
  const { Look, props, store } = loadLookVm();
  const DERIVED = ["--rail-bg", "--bubble-out", "--accent-soft", "--hdr-a", "--hdr-b", "--accent-fg", "--rail-pill-ink"];
  const assertRealHexPalette = (label) => {
    const out = {};
    for (const k of DERIVED) {
      const val = props.get(k);
      assert.ok(val && !val.includes("color-mix("), `${label}: ${k} không được chứa color-mix(): ${val}`);
      assert.match(val, /^#[0-9a-f]{6}$/i, `${label}: ${k} phải là hex #rrggbb thực, nhận được: ${val}`);
      out[k] = val;
    }
    return out;
  };

  assert.deepEqual(Array.from(Look.OPTS.accent[0]), ["ralo", "Ralo (cam gỉ)"]);
  assert.equal(Look.DEFAULT.accent, "ralo");
  assert.equal(Look.get().accent, "ralo");

  assert.equal(props.get("--accent"), "#CE422B");
  assert.equal(props.get("--accent-rgb"), "206, 66, 43");
  assert.equal(props.get("--accent-ink"), "#ffffff");
  const raloPalette = assertRealHexPalette("ralo");

  const green = Look.set({ accent: "green" });
  assert.equal(green.accent, "green");
  assert.equal(props.get("--accent"), "#0f7b3f");
  assert.equal(props.get("--accent-rgb"), "15, 123, 63");
  const greenPalette = assertRealHexPalette("green");
  for (const k of DERIVED) {
    assert.notEqual(greenPalette[k], raloPalette[k], `đổi sang green phải làm đổi ${k}`);
  }
  assert.equal(JSON.parse(store["zalo-look"]).accent, "green", "giữ nguyên khóa localStorage zalo-look");

  const blue = Look.set({ accent: "blue" });
  assert.equal(blue.accent, "blue");
  assert.equal(props.get("--accent"), "#0068ff");
  assert.equal(props.get("--accent-rgb"), "0, 104, 255");
  const bluePalette = assertRealHexPalette("blue");
  for (const k of DERIVED) {
    assert.notEqual(bluePalette[k], raloPalette[k], `đổi sang blue phải làm đổi ${k} so với ralo`);
    assert.notEqual(bluePalette[k], greenPalette[k], `đổi sang blue phải làm đổi ${k} so với green`);
  }

  Look.reset();
  assert.equal(Look.get().accent, "ralo");
  assert.equal(props.get("--accent"), "#CE422B");
  assert.equal(props.get("--accent-rgb"), "206, 66, 43");
  assert.deepEqual(assertRealHexPalette("reset"), raloPalette);

  const bad = Look.set({ accent: "mau-la-khong-ton-tai" });
  assert.equal(bad.accent, "ralo");
  assert.equal(props.get("--accent"), "#CE422B");
  assert.equal(props.get("--accent-rgb"), "206, 66, 43");
  assert.deepEqual(assertRealHexPalette("invalid"), raloPalette);
  assert.equal(Look.normalize({ accent: "khong-hop-le" }).accent, "ralo");
});

test("LOOK: mọi màu nhấn trong OPTS.accent đạt tương phản WCAG AA >= 4.5:1 với chữ trắng", () => {
  const accMatch = lookSrc.match(/var ACCENTS = \{([\s\S]*?)\};/);
  assert.ok(accMatch, "tìm thấy bảng ACCENTS trong look.js");
  const entries = [...accMatch[1].matchAll(/([a-z]+):\s*"(#[0-9a-fA-F]{6})"/g)];
  assert.ok(entries.length >= 7, "đủ các màu nhấn trong ACCENTS");
  for (const [, key, hex] of entries) {
    const r = ratio("#ffffff", hex);
    assert.ok(r >= 4.5, `màu nhấn ${key} (${hex}) tương phản với trắng chỉ ${r.toFixed(2)}:1 (< 4.5:1)`);
  }
});

function extractBlocks(src, selectorRegex) {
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
    assert.equal(depth, 0, `khối CSS chưa đóng cho ${selectorRegex}`);
    out.push(src.slice(m.index + m[0].length, idx - 1));
  }
  return out;
}

test("CSS: không còn #0068ff / #005ae0 / 0,104,255 cứng; có hex Safari 15 + @supports color-mix(), bóng phân tầng, thanh trái, chip & reduced-motion", () => {
  assert.equal(/#0068ff|#005ae0|#0054d1|#004bb5|0,\s*104,\s*255|0,\s*90,\s*224/i.test(cssSrc), false, "app.css không được còn màu xanh Zalo cứng");

  const rootBlock = extractBlocks(cssSrc, /(?:^|\n):root\s*\{/)[0];
  assert.ok(rootBlock, "tìm thấy khối :root nền");
  assert.match(rootBlock, /--accent:\s*#CE422B/i);
  assert.match(rootBlock, /--accent-rgb:\s*206,\s*66,\s*43/);
  for (const prop of ["--accent-soft", "--rail-bg", "--hdr-a", "--hdr-b", "--bubble-out"]) {
    assert.match(rootBlock, new RegExp(`${prop}:\\s*#[0-9a-fA-F]{6}\\b`), `:root nền phải có hex dự phòng cho ${prop}`);
  }
  assert.match(rootBlock, /--elev-1:/);
  assert.match(rootBlock, /--elev-2:/);
  assert.match(rootBlock, /--elev-3:/);
  assert.match(rootBlock, /--r:/);
  assert.match(rootBlock, /--accent-fg:/);

  const supportsBody = extractBlocks(
    cssSrc,
    /@supports\s*\(\s*color:\s*color-mix\(in srgb,\s*red 50%,\s*blue\)\s*\)\s*\{/
  ).join("\n");
  assert.ok(supportsBody.length > 0, "app.css phải có khối @supports (color: color-mix(in srgb, red 50%, blue))");

  const rootSupports = extractBlocks(supportsBody, /:root\s*\{/)[0];
  assert.ok(rootSupports, "@supports phải có khối :root");
  for (const prop of ["--accent-soft", "--rail-bg", "--hdr-a", "--hdr-b", "--bubble-out"]) {
    assert.match(rootSupports, new RegExp(`${prop}:\\s*color-mix\\(`), `@supports :root phải nâng cấp ${prop} bằng color-mix()`);
  }

  for (const theme of ["dark", "midnight", "amoled", "forest"]) {
    const baseMatch = extractBlocks(cssSrc, new RegExp(`(?:^|\\n):root\\[data-theme="${theme}"\\]\\s*\\{`))[0];
    assert.ok(baseMatch, `có khối chủ đề tối nền ${theme}`);
    const baseAccentFg = baseMatch.match(/--accent-fg:\s*(#[0-9a-fA-F]{6})\b/);
    assert.ok(baseAccentFg, `${theme} ở rule nền phải có --accent-fg hex cho Safari 15`);
    const baseAccent = baseMatch.match(/--accent:\s*(#[0-9a-fA-F]{6})\b/);
    assert.ok(
      lum(baseAccentFg[1]) > lum(baseAccent ? baseAccent[1] : "#CE422B"),
      `${theme} --accent-fg (${baseAccentFg[1]}) ở rule nền phải sáng hơn --accent cho Safari 15`
    );

    const supMatch = extractBlocks(supportsBody, new RegExp(`:root\\[data-theme="${theme}"\\]\\s*\\{`))[0];
    assert.ok(supMatch, `@supports có khối chủ đề tối ${theme}`);
    assert.match(supMatch, /--accent-fg:\s*color-mix\(/, `@supports ${theme} có --accent-fg sáng hơn bằng color-mix()`);
  }

  assert.match(cssSrc, /\.rail-btn::before\s*\{/);
  assert.match(cssSrc, /attr\(data-label\)/);
  assert.match(cssSrc, /\.head\.scrolled\s*\{/);
  assert.match(cssSrc, /@media\s*\(prefers-reduced-motion:\s*reduce\)/);
});

test("CHIP DANH MỤC + ĐẦU KHUNG CHAT + ĐỘT BIẾN: bấm «Nhóm» lọc đúng S.kind='group', bỏ gán S.kind làm test đỏ", () => {
  const { hooks, byId, chatHead } = createAppVm();
  assert.ok(hooks, "trích xuất được __ZALO_TEST_HOOK__ từ app.js");

  hooks.S.uid = "100";
  hooks.S.pins = new Set();
  hooks.S.friends = [
    { id: "u1", type: "user", name: "An", avatar: "" },
    { id: "u2", type: "user", name: "Bình", avatar: "" },
  ];
  hooks.S.groups = [
    { id: "g1", type: "group", name: "Nhóm Rust", avatar: "" },
  ];
  hooks.S.conv = {
    "user|u1": { thread_type: "user", thread_id: "u1", name: "An", last_text: "Chào", last_ts: 100, unread: 0, stranger: false, count: 2 },
    "user|u2": { thread_type: "user", thread_id: "u2", name: "Bình", last_text: "Tin mới", last_ts: 200, unread: 3, stranger: false, count: 4 },
    "group|g1": { thread_type: "group", thread_id: "g1", name: "Nhóm Rust", last_text: "Họp nhóm", last_ts: 300, unread: 0, stranger: false, count: 5 },
    "user|s1": { thread_type: "user", thread_id: "s1", name: "Khách lạ", last_text: "Xin chào", last_ts: 400, unread: 1, stranger: true, count: 1 },
  };

  hooks.S.tab = "chats";
  hooks.S.filter.chats = "all";
  hooks.S.kind = "all";
  hooks.renderChips();
  hooks.renderList();

  const chipsBox = byId.get("chips");
  assert.equal(chipsBox.querySelectorAll("select").length, 0, "không còn <select> Phân loại");
  const chips = chipsBox.querySelectorAll(".chip");
  assert.equal(chips.length, 5, "có đủ 5 chip danh mục");
  assert.deepEqual(
    chips.map((c) => [c.getAttribute("data-cat"), c.querySelector("svg").getAttribute("data-i")]),
    [["all", "chat"], ["unread", "bell"], ["user", "user"], ["group", "users"], ["stranger", "userplus"]],
  );
  assert.equal(byId.get("list").children.length, 4, "ban đầu hiện đủ 4 hội thoại");

  // Bấm chip «Nhóm»
  chips.find((c) => c.getAttribute("data-cat") === "group").click();
  assert.equal(hooks.S.kind, "group");
  assert.equal(hooks.S.filter.chats, "all");
  assert.equal(
    chipsBox.querySelectorAll(".chip").find((c) => c.getAttribute("data-cat") === "group").getAttribute("aria-pressed"),
    "true",
  );
  assert.equal(byId.get("list").children.length, 1, "chỉ còn đúng 1 hội thoại nhóm");
  assert.ok(byId.get("list").children[0].textContent.includes("Nhóm Rust"));

  // Bấm chip «Chưa đọc»
  chipsBox.querySelectorAll(".chip").find((c) => c.getAttribute("data-cat") === "unread").click();
  assert.equal(hooks.S.filter.chats, "unread");
  assert.equal(byId.get("list").children.length, 2, "chỉ còn 2 hội thoại chưa đọc");

  // Bấm chip «Cá nhân»
  chipsBox.querySelectorAll(".chip").find((c) => c.getAttribute("data-cat") === "user").click();
  assert.equal(hooks.S.kind, "user");
  assert.equal(byId.get("list").children.length, 3, "gồm 3 hội thoại thread_type === 'user'");

  // Bấm chip «Người lạ»
  chipsBox.querySelectorAll(".chip").find((c) => c.getAttribute("data-cat") === "stranger").click();
  assert.equal(hooks.S.kind, "stranger");
  assert.equal(byId.get("list").children.length, 1, "chỉ còn 1 người lạ");

  // Kiểm chứng bóng mờ đầu khung chat khi cuộn
  const msgs = byId.get("msgs");
  msgs.scrollTop = 0;
  hooks.syncChatHeadShadow();
  assert.equal(chatHead.classList.contains("scrolled"), false);
  msgs.scrollTop = 40;
  hooks.syncChatHeadShadow();
  assert.equal(chatHead.classList.contains("scrolled"), true);

  // Đột biến: bỏ gán S.kind = id trong renderChips()
  const mutatedSrc = appSrc.replace('else { S.filter.chats = "all"; S.kind = id; }', 'else { S.filter.chats = "all"; }');
  assert.notEqual(mutatedSrc, appSrc, "tạo được bản đột biến bỏ gán S.kind");
  const mut = createAppVm(mutatedSrc);
  mut.hooks.S.pins = new Set();
  mut.hooks.S.conv = hooks.S.conv;
  mut.hooks.S.tab = "chats";
  mut.hooks.renderChips();
  mut.hooks.renderList();
  mut.byId.get("chips").querySelectorAll(".chip").find((c) => c.getAttribute("data-cat") === "group").click();
  assert.notEqual(mut.hooks.S.kind, "group", "đột biến khiến S.kind không đổi sang 'group'");
  assert.equal(mut.byId.get("list").children.length, 4, "đột biến khiến danh sách không được lọc còn riêng nhóm (test sẽ đỏ)");
});

test("Look: accent «blue» lưu từ trước (không có rv) chuyển sang «ralo» MỘT lần; blue chọn lại sau khi có rv=1 thì giữ", () => {
  const fs = require("node:fs"), vm = require("node:vm"), path = require("node:path");
  const src = fs.readFileSync(path.join(__dirname, "..", "static", "zalo", "look.js"), "utf8");
  const store = {};
  const ctx = { window: {}, document: { readyState: "loading", documentElement: { dataset: {}, style: { setProperty() {}, removeProperty() {} } }, addEventListener() {}, querySelector() { return null; }, querySelectorAll() { return []; } },
    localStorage: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = v; } }, matchMedia: () => ({ matches: false, addEventListener() {} }) };
  ctx.window = ctx; ctx.globalThis = ctx;
  vm.createContext(ctx); vm.runInContext(src, ctx);
  const L = ctx.Look;
  assert.equal(L.normalize({ accent: "blue" }).accent, "ralo");
  assert.equal(L.normalize({ accent: "blue", rv: 1 }).accent, "blue");
  assert.equal(L.normalize({ accent: "green" }).accent, "green");
  assert.equal(L.normalize(null).rv, 1);
});
