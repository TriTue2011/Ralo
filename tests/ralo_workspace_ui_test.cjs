// Kiểm thử giao diện Workspace + cài đặt 2 cột + trường bí mật có nút mắt:
// 1. Chủ đề `workspace` được chấp nhận trong Rust store, look.js và áp dụng đầy đủ biến màu hex.
// 2. Độ tương phản WCAG AA >= 4.5:1 cho chủ đề `workspace` (tĩnh trong app.css và động qua Look.apply × 8 màu nhấn).
// 3. Cài đặt 2 cột có nhóm mục và thu về 1 cột khi hẹp (app.css + renderSettings() thật trong VM).
// 4. Ô nhập trường bí mật có nút mắt: secretInput(), showPrivacyLock(), setAccount(), setPrivacy(), svcBody().
// 5. Không còn mã màu hex cứng mới trong các rule CSS mới/tinh chỉnh ngoài khối biến chủ đề.
// 6. Chuyển động 0.15–0.25s + prefers-reduced-motion + docs/HE-THONG-GIAO-DIEN.md <= 120 dòng.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const storeRs = read("src/store.rs");
const lookPath = path.join(ROOT, "static", "zalo", "look.js");
const cssPath = path.join(ROOT, "static", "zalo", "app.css");
const appPath = path.join(ROOT, "static", "zalo", "app.js");
const docPath = path.join(ROOT, "docs", "HE-THONG-GIAO-DIEN.md");

const lookSrc = fs.readFileSync(lookPath, "utf8");
const cssSrc = fs.readFileSync(cssPath, "utf8");
const appSrc = fs.readFileSync(appPath, "utf8");

function parseHexRgb(hex) {
  const m = /^#([0-9a-fA-F]{6})$/.exec(String(hex || "").trim());
  assert.ok(m, `Không phải hex #rrggbb hợp lệ: ${hex}`);
  return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16));
}

function lum(hex) {
  const [r, g, b] = parseHexRgb(hex)
    .map((v) => v / 255)
    .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function ratio(a, b) {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

function blendOver(fgHex, alpha, bgHex) {
  const [fr, fg, fb] = parseHexRgb(fgHex);
  const [br, bg, bb] = parseHexRgb(bgHex);
  const toHex = (n) => Math.round(n).toString(16).padStart(2, "0");
  return (
    "#" +
    toHex(fr * alpha + br * (1 - alpha)) +
    toHex(fg * alpha + bg * (1 - alpha)) +
    toHex(fb * alpha + bb * (1 - alpha))
  );
}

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
    assert.equal(depth, 0, `Khối CSS chưa đóng cho ${selectorRegex}`);
    out.push(src.slice(m.index + m[0].length, idx - 1));
  }
  return out;
}

function parseCssVars(block) {
  const vars = {};
  for (const m of block.matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
    vars[m[1]] = m[2].trim();
  }
  return vars;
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
    matchMedia: () => ({ matches: false }),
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

function createAppVm(options = {}) {
  const byId = new Map();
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

  function makeEl(id, tag = "div") {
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
      files: [],
      checked: false,
      disabled: false,
      parentElement: null,
      parentNode: null,
      get type() { return attrs.type || ""; },
      set type(v) { attrs.type = String(v); },
      get firstChild() { return children[0] || null; },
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
        if (k === "checked") el.checked = true;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, e);
        for (const fn of listeners[ev.type] || []) fn.call(el, ev);
      },
      click() { el.dispatchEvent({ type: "click" }); },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            const fragKids = c.children.splice(0);
            for (const fc of fragKids) el.append(fc);
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            children.push(c);
          } else {
            children.push({ nodeType: 3, textContent: String(c), parentElement: el, parentNode: el });
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : { nodeType: 3, textContent: String(c) };
          node.parentElement = el;
          node.parentNode = el;
          children.unshift(node);
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith() {},
      after() {},
      remove() {
        if (el.parentElement) {
          const idx = el.parentElement.children.indexOf(el);
          if (idx >= 0) el.parentElement.children.splice(idx, 1);
        }
        if (el.id && byId.get(el.id) === el) byId.delete(el.id);
      },
      focus() {},
      blur() {},
      closest(sel) {
        let cur = el;
        while (cur) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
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
    if (id) byId.set(id, el);
    return el;
  }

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
    makeEl(id);
  }
  const qWrap = makeEl("", "div");
  const qHead = makeEl("", "div");
  qHead.append(qWrap);
  qWrap.append(byId.get("q"));

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const settingsHeadName = makeEl("", "div");
  settingsHeadName.className = "head-name";
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");

  const defaultFetch = async (url, init) => {
    const cleanUrl = String(url).split("?")[0];
    fetchCalls.push({ url: String(url), cleanUrl });
    if (typeof options.fetchHandler === "function") {
      return await options.fetchHandler(cleanUrl, url, init);
    }
    if (cleanUrl === "/api/status") {
      return { ok: true, status: 200, json: async () => ({ login: true, uid: "u-me", phonenum: "84900000001", client: "web", sync: "running", ctrl: "running", ws: { active: true } }) };
    }
    if (cleanUrl === "/api/svc/get_settings") {
      return { ok: true, status: 200, json: async () => ({ data: { show_online_status: 1 } }) };
    }
    return { ok: true, status: 200, json: async () => ({}) };
  };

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
    fetch: defaultFetch,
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
        if (sel === "#pane-settings .head-name") return settingsHeadName;
        return bodyEl.querySelector(sel);
      },
      querySelectorAll: (sel) => bodyEl.querySelectorAll(sel),
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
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
  vm.runInContext(appSrc, ctx, { filename: appPath });
  return { hooks, byId, rootEl, bodyEl, settingsHeadName, fetchCalls, createElement: ctx.document.createElement };
}

test("1. Chủ đề workspace được chấp nhận trong store.rs, look.js và áp dụng đầy đủ biến màu", () => {
  const choicesMatch = storeRs.match(/const CHOICES:[\s\S]*?=\s*\[([\s\S]*?)\];/);
  assert.ok(choicesMatch, "Tìm thấy CHOICES trong src/store.rs");
  const themeTuple = choicesMatch[1].match(/\("theme",\s*&\[([^\]]+)\]\)/);
  assert.ok(themeTuple, "Tìm thấy danh sách theme trong CHOICES");
  const rustThemes = [...themeTuple[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]);
  const oldThemes = ["auto", "light", "dark", "midnight", "contrast", "sepia", "forest", "amoled", "rose", "ocean"];
  for (const t of oldThemes) {
    assert.ok(rustThemes.includes(t), `store.rs phải giữ chủ đề cũ: ${t}`);
  }
  assert.ok(rustThemes.includes("workspace"), "store.rs phải chứa chủ đề workspace");

  const { Look, rootEl, props } = loadLookVm();
  const lookThemes = Look.OPTS.theme.map((pair) => [pair[0], pair[1]]);
  for (const t of oldThemes) {
    assert.ok(lookThemes.some(([id]) => id === t), `look.js OPTS.theme phải giữ chủ đề cũ: ${t}`);
  }
  assert.ok(
    lookThemes.some(([id, label]) => id === "workspace" && label === "Workspace"),
    "look.js OPTS.theme phải chứa ['workspace', 'Workspace']",
  );
  const expectedAccents = ["ralo", "blue", "green", "purple", "orange", "pink", "teal", "indigo"];
  assert.deepEqual(
    Array.from(Look.OPTS.accent, (pair) => pair[0]),
    expectedAccents,
    "look.js OPTS.accent phải giữ nguyên 7 màu nhấn cũ và thêm chàm",
  );

  const applied = Look.set({ theme: "workspace" });
  assert.equal(applied.theme, "workspace");
  assert.equal(rootEl.dataset.theme, "workspace");
  assert.equal(Look.normalize({ theme: "workspace" }).theme, "workspace");

  const requiredHexVars = [
    "--accent", "--accent-fg", "--accent-soft",
    "--rail-bg", "--rail-pill-bg", "--rail-pill-ink",
    "--hdr-a", "--hdr-b", "--bubble-out",
    "--mention-out-fg", "--mention-tag-fg",
  ];
  for (const k of requiredHexVars) {
    const val = props.get(k);
    assert.ok(val, `Look.set({ theme: 'workspace' }) phải đặt ${k}`);
    assert.equal(val.includes("color-mix("), false, `${k} không được chứa color-mix(): ${val}`);
    assert.match(val, /^#[0-9a-f]{6}$/i, `${k} phải là hex #rrggbb hợp lệ, nhận được: ${val}`);
  }
});

test("Workspace áp dụng chàm mặc định, lưu lại và vẫn chọn được mọi màu cũ", () => {
  const { Look, props, store } = loadLookVm();
  Look.set({ theme: "workspace" });
  assert.equal(props.get("--accent"), "#4a5ae8");
  assert.equal(props.get("--accent-rgb"), "74, 90, 232");
  assert.equal(Look.normalize({ theme: "workspace" }).accent, "indigo");
  const restored = loadLookVm(store);
  restored.Look.apply(restored.Look.get());
  assert.equal(restored.props.get("--accent"), "#4a5ae8");
  const old = { ralo: "#CE422B", blue: "#0068ff", green: "#0f7b3f", purple: "#6d3fd1", orange: "#b24f00", pink: "#c2255c", teal: "#0b6b66" };
  for (const [accent, hex] of Object.entries(old)) {
    Look.set({ accent });
    assert.equal(props.get("--accent"), hex, accent);
    Look.set({ theme: "workspace" });
    assert.equal(props.get("--accent"), hex, "Không đổi lựa chọn khi đã ở Workspace");
  }
  Look.set({ theme: "light", accent: "ralo" });
  assert.equal(props.get("--accent"), old.ralo);
  Look.set({ theme: "workspace", accent: "ralo" });
  assert.equal(props.get("--accent"), old.ralo, "Ưu tiên màu chọn rõ trong cùng patch");
  Look.set({ theme: "dark", accent: "teal" });
  Look.set({ theme: "workspace" });
  assert.equal(props.get("--accent"), old.teal, "Giữ màu đã tùy chọn");
  const choices = storeRs.match(/\("accent",\s*&\[([^\]]+)\]\)/)[1];
  assert.ok(choices.includes('"indigo"'), "Máy chủ phải nhận màu chàm để đồng bộ");
});

test("2. Độ tương phản WCAG AA >= 4.5:1 cho chủ đề workspace (tĩnh app.css + động 8 màu nhấn)", () => {
  const wsBlocks = extractBlocks(cssSrc, /(?:^|\n):root\[data-theme="workspace"\]\s*\{/);
  assert.ok(wsBlocks.length >= 1, "app.css phải có khối :root[data-theme='workspace']");
  const ws = parseCssVars(wsBlocks[0]);

  const staticPairs = [
    ["text/bg", ws["--text"], ws["--bg"]],
    ["text/surface", ws["--text"], ws["--surface"]],
    ["text/surface-2", ws["--text"], ws["--surface-2"]],
    ["text/bubble-in", ws["--text"], ws["--bubble-in"]],
    ["bubble-out-ink/bubble-out", ws["--bubble-out-ink"], ws["--bubble-out"]],
    ["accent-ink/accent", ws["--accent-ink"], ws["--accent"]],
    ["muted/surface", ws["--muted"], ws["--surface"]],
    ["muted/surface-2", ws["--muted"], ws["--surface-2"]],
    ["accent-fg/surface", ws["--accent-fg"], ws["--surface"]],
    ["mention-out-fg/bubble-out", ws["--mention-out-fg"], ws["--bubble-out"]],
    ["mention-out-fg/surface", ws["--mention-out-fg"], ws["--surface"]],
    ["mention-tag-fg/accent-soft", ws["--mention-tag-fg"], ws["--accent-soft"]],
    ["rail-pill-ink/rail-pill-bg", ws["--rail-pill-ink"], ws["--rail-pill-bg"]],
    ["#ffffff/rail-bg", "#ffffff", ws["--rail-bg"]],
  ];
  for (const [name, fg, bg] of staticPairs) {
    const r = ratio(fg, bg);
    assert.ok(r >= 4.5, `Tĩnh workspace ${name} (${fg} trên ${bg}) chỉ đạt ${r.toFixed(2)}:1 (< 4.5:1)`);
  }
  const railIconStatic = ratio(blendOver("#ffffff", 0.92, ws["--rail-bg"]), ws["--rail-bg"]);
  assert.ok(railIconStatic >= 3.0, `Tĩnh icon rail đạt ${railIconStatic.toFixed(2)}:1 (< 3:1)`);

  const { Look, props } = loadLookVm();
  for (const [accentId] of Look.OPTS.accent) {
    Look.set({ theme: "workspace", accent: accentId });
    const g = (k) => props.get(k);
    const dynPairs = [
      ["accent-ink/accent", ws["--accent-ink"], g("--accent")],
      ["bubble-out-ink/bubble-out", ws["--bubble-out-ink"], g("--bubble-out")],
      ["accent-fg/surface", g("--accent-fg"), ws["--surface"]],
      ["mention-out-fg/bubble-out", g("--mention-out-fg"), g("--bubble-out")],
      ["mention-out-fg/surface", g("--mention-out-fg"), ws["--surface"]],
      ["mention-tag-fg/accent-soft", g("--mention-tag-fg"), g("--accent-soft")],
      ["rail-pill-ink/rail-pill-bg", g("--rail-pill-ink"), g("--rail-pill-bg")],
      ["#ffffff/rail-bg", "#ffffff", g("--rail-bg")],
    ];
    for (const [name, fg, bg] of dynPairs) {
      const r = ratio(fg, bg);
      assert.ok(r >= 4.5, `Động workspace×${accentId} ${name} (${fg} trên ${bg}) chỉ đạt ${r.toFixed(2)}:1 (< 4.5:1)`);
    }
    const railIconDyn = ratio(blendOver("#ffffff", 0.92, g("--rail-bg")), g("--rail-bg"));
    assert.ok(railIconDyn >= 3.0, `Động workspace×${accentId} icon rail chỉ đạt ${railIconDyn.toFixed(2)}:1 (< 3:1)`);
  }
});

test("3. Cài đặt hai cột có nhóm mục và thu về một cột khi hẹp (CSS + renderSettings VM)", async () => {
  assert.match(cssSrc, /\.setwrap\s*\{[^}]*display:\s*grid;[^}]*grid-template-columns:\s*[^;]*minmax\(0,\s*1fr\)/);
  assert.match(cssSrc, /\.setgrp-t\s*\{/);
  const mediaBodies = extractBlocks(cssSrc, /@media\s*\(\s*max-width:\s*[^)]+\)\s*\{/);
  assert.ok(
    mediaBodies.some((body) => /\.setwrap\s*\{[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)/.test(body)),
    "app.css phải có @media (max-width: ...) co .setwrap về 1 cột minmax(0, 1fr)",
  );
  assert.match(cssSrc, /html\[data-bp="phone"\]\s+\.setwrap\s*\{\s*display:\s*block;\s*\}/);

  const { hooks, byId, rootEl } = createAppVm();
  const setPage = byId.get("set-page");

  // Desktop: 2 cột, mở sẵn trang mục
  rootEl.dataset.bp = "wide";
  hooks.S.setSec = "account";
  await hooks.renderSettings();
  const wrapDesktop = setPage.querySelector(".setwrap");
  assert.ok(wrapDesktop, "renderSettings() phải dựng .setwrap");
  assert.equal(wrapDesktop.getAttribute("data-open"), "1");
  const menu = wrapDesktop.querySelector(".setmenu");
  const body = wrapDesktop.querySelector(".setbody");
  assert.ok(menu && body, ".setwrap phải gồm .setmenu và .setbody");
  assert.ok(menu.querySelectorAll(".setgrp").length >= 5, ".setmenu phải có nhiều nhóm .setgrp");
  assert.ok(menu.querySelectorAll(".setgrp-t").length >= 5, ".setmenu phải có nhãn nhóm .setgrp-t");
  assert.ok(menu.querySelectorAll(".setitem").length >= 10, ".setmenu phải có các nút .setitem");
  assert.ok(body.querySelector("#set-account"), "Desktop phải dựng nội dung mục trong .setbody");

  // Phone khi chưa chọn mục: thu về danh sách (data-open="0")
  rootEl.dataset.bp = "phone";
  hooks.S.setOpen = false;
  await hooks.renderSettings();
  const wrapPhoneList = setPage.querySelector(".setwrap");
  assert.equal(wrapPhoneList.getAttribute("data-open"), "0");
  assert.equal(wrapPhoneList.querySelector(".setbody").children.length, 0, "Phone chưa chọn mục thì .setbody rỗng");

  // Phone khi chọn mục: mở trang mục (data-open="1")
  await hooks.renderSettings("set-account");
  const wrapPhoneDetail = setPage.querySelector(".setwrap");
  assert.equal(wrapPhoneDetail.getAttribute("data-open"), "1");
  assert.ok(wrapPhoneDetail.querySelector(".setbody #set-account"), "Phone chọn mục phải mở chi tiết mục");
});

test("4. Ô nhập trường bí mật có nút mắt: secretInput(), showPrivacyLock(), setAccount(), setPrivacy(), svcBody()", async () => {
  const vmEnv = createAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/locked") {
        return { ok: false, status: 423, json: async () => ({ error: "privacy_locked" }) };
      }
      if (cleanUrl === "/api/status") {
        return { ok: true, status: 200, json: async () => ({ login: true, uid: "u-me", client: "web", sync: "running", ctrl: "running", ws: { active: true } }) };
      }
      if (cleanUrl === "/api/svc/get_settings") {
        return { ok: true, status: 200, json: async () => ({ data: { show_online_status: 1 } }) };
      }
      return { ok: true, status: 200, json: async () => ({}) };
    },
  });
  const { hooks, byId, bodyEl, createElement } = vmEnv;

  // 4a) secretInput(inp) trực tiếp: giữ nguyên input gốc (id, value, listener)
  const { secretInput } = hooks;
  assert.equal(typeof secretInput, "function", "window.__ZALO_TEST_HOOK__ phải xuất secretInput");

  const directInp = createElement("input");
  directInp.type = "password";
  directInp.id = "custom-secret";
  directInp.value = "s3cr3t";
  let inputFired = 0;
  directInp.addEventListener("input", () => { inputFired++; });
  const directWrap = secretInput(directInp);
  assert.ok(directWrap.classList.contains("secret-wrap"));
  assert.equal(directWrap.querySelector("#custom-secret"), directInp, "secretInput phải bọc chính input được truyền vào");
  const directBtn = directWrap.querySelector(".secret-eye");
  assert.ok(directBtn, "secretInput phải tạo nút .secret-eye");
  assert.equal(directBtn.getAttribute("aria-pressed"), "false");
  assert.equal(directBtn.querySelector("svg").getAttribute("data-i"), "eye");
  directBtn.click();
  assert.equal(directInp.type, "text");
  assert.equal(directBtn.getAttribute("aria-pressed"), "true");
  assert.equal(directBtn.querySelector("svg").getAttribute("data-i"), "eye_off");
  directBtn.click();
  assert.equal(directInp.type, "password");
  assert.equal(directBtn.getAttribute("aria-pressed"), "false");
  assert.equal(directBtn.querySelector("svg").getAttribute("data-i"), "eye");
  directInp.dispatchEvent({ type: "input" });
  assert.equal(directInp.value, "s3cr3t");
  assert.equal(inputFired, 1, "Event listener trên input cũ phải giữ nguyên");

  // 4b) setAccount() bọc #acc-old, #acc-new, #acc-new2
  const accView = await hooks.setAccount();
  for (const id of ["acc-old", "acc-new", "acc-new2"]) {
    const inp = accView.querySelector("#" + id);
    assert.ok(inp, `setAccount() phải giữ nguyên input #${id}`);
    assert.equal(inp.type, "password", `#${id} ban đầu phải là type="password"`);
    const wrap = inp.closest(".secret-wrap");
    assert.ok(wrap, `#${id} phải nằm trong .secret-wrap`);
    const eyeBtn = wrap.querySelector(".secret-eye");
    assert.ok(eyeBtn, `#${id} phải có nút .secret-eye`);
    assert.equal(eyeBtn.getAttribute("aria-pressed"), "false");
    assert.equal(eyeBtn.querySelector("svg").getAttribute("data-i"), "eye");

    eyeBtn.click();
    assert.equal(inp.type, "text", `Bấm mắt #${id} phải đổi sang text`);
    assert.equal(eyeBtn.getAttribute("aria-pressed"), "true");
    assert.equal(eyeBtn.querySelector("svg").getAttribute("data-i"), "eye_off");

    eyeBtn.click();
    assert.equal(inp.type, "password", `Bấm lại mắt #${id} phải trở về password`);
    assert.equal(eyeBtn.getAttribute("aria-pressed"), "false");
    assert.equal(eyeBtn.querySelector("svg").getAttribute("data-i"), "eye");
  }

  // 4c) setPrivacy() (qua renderSettings('set-privacy')) bọc #pv-hidden-pin và #pv-hidden-pin2
  await hooks.renderSettings("set-privacy");
  const pvView = byId.get("set-page");
  for (const id of ["pv-hidden-pin", "pv-hidden-pin2"]) {
    const inp = pvView.querySelector("#" + id);
    assert.ok(inp, `setPrivacy() phải giữ nguyên #${id}`);
    assert.equal(inp.type, "password");
    const wrap = inp.closest(".secret-wrap");
    assert.ok(wrap && wrap.querySelector(".secret-eye"), `#${id} phải có .secret-wrap + .secret-eye`);
  }

  // 4d) svcBody() bọc trường pin và secret
  const pinSvcEl = hooks.svcBody({
    action: "update_hidden_convers_pin",
    status: "supported",
    label: "Đặt PIN",
    fields: [{ key: "pin", label: "Mã PIN", required: true }],
  });
  const svcPinInp = pinSvcEl.querySelector("#svc-update_hidden_convers_pin-pin");
  assert.ok(svcPinInp && svcPinInp.type === "password");
  assert.ok(svcPinInp.closest(".secret-wrap").querySelector(".secret-eye"), "svcBody pin phải có .secret-wrap + .secret-eye");

  const secretSvcEl = hooks.svcBody({
    action: "custom_secret_test",
    status: "supported",
    label: "Secret",
    fields: [{ key: "token", label: "Token", secret: true }],
  });
  const svcSecretInp = secretSvcEl.querySelector("#svc-custom_secret_test-token");
  assert.ok(svcSecretInp && svcSecretInp.type === "password");
  assert.ok(svcSecretInp.closest(".secret-wrap").querySelector(".secret-eye"), "svcBody secret phải có .secret-wrap + .secret-eye");

  // 4e) showPrivacyLock() khi gặp HTTP 423 dùng class CSS + bọc secretInput
  await assert.rejects(() => hooks.api("/api/locked"), /privacy_locked/);
  const lockOverlay = byId.get("privacy-lock");
  assert.ok(lockOverlay && bodyEl.contains(lockOverlay), "423 phải mở #privacy-lock");
  assert.ok(lockOverlay.classList.contains("privacy-lock"));
  assert.ok(lockOverlay.querySelector(".privacy-lock-box"));
  assert.ok(lockOverlay.querySelector(".privacy-lock-msg"));
  const lockPin = lockOverlay.querySelector(".privacy-lock-in");
  assert.ok(lockPin && lockPin.type === "password");
  assert.ok(lockPin.closest(".secret-wrap").querySelector(".secret-eye"), "Màn hình khoá PIN phải bọc secretInput");
  assert.equal(/#[0-9a-f]{3,8}/i.test(lockOverlay.style.cssText), false, "#privacy-lock không được có màu hex inline");
});

for (const key of ["pin", "token"]) {
  for (const revealed of [false, true]) {
    for (const failed of [false, true]) {
      test(`Dịch vụ xóa ${key} sau gửi: hiện=${revealed}, lỗi=${failed}`, async () => {
        let sent;
        const { hooks } = createAppVm({ fetchHandler: async (url, _raw, init) => {
          if (url === "/api/svc/get_secret_test") {
            sent = JSON.parse(init.body);
            return { ok: !failed, status: failed ? 500 : 200,
              json: async () => failed ? { error: "test_failure" } : { data: "test_success" } };
          }
          return { ok: true, status: 200, json: async () => ({}) };
        } });
        const body = hooks.svcBody({ action: "get_secret_test", status: "supported", label: "Test",
          fields: [{ key, label: key, secret: key === "token" }, { key: "note", label: "Note" }] });
        const input = body.querySelector("#svc-get_secret_test-" + key);
        const note = body.querySelector("#svc-get_secret_test-note");
        input.value = key === "pin" ? "1234" : "test-token";
        note.value = "keep";
        const expected = input.value;
        if (revealed) input.closest(".secret-wrap").querySelector(".secret-eye").click();
        assert.equal(input.type, revealed ? "text" : "password");
        const run = body.querySelector("button.primary");
        await run.listeners.click[0]();
        assert.equal(sent[key], expected, "Gửi đủ giá trị bí mật");
        assert.ok(body.querySelector(".svc-res").textContent.includes(failed ? "test_failure" : "test_success"));
        assert.equal(input.value, "", "Phải xóa bí mật cả khi đang hiện");
        assert.equal(note.value, "keep", "Giữ trường thường");
        assert.equal(run.disabled, false);
      });
    }
  }
}

test("5. Không còn mã màu hex cứng mới trong các rule CSS mới/tinh chỉnh ngoài khối biến chủ đề", () => {
  const rulesToCheck = [
    ".secret-wrap",
    ".secret-eye",
    ".privacy-lock",
    ".privacy-lock-box",
    ".privacy-lock-msg",
    ".privacy-lock-in",
    ".setwrap",
    ".setmenu",
    ".setgrp",
    ".setgrp-t",
    ".setitem",
    ".setbody",
    ".ui-modal-msg",
  ];
  for (const sel of rulesToCheck) {
    const escaped = sel.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const blocks = extractBlocks(cssSrc, new RegExp(`(?:^|\\n|})\\s*${escaped}(?::[a-z-]+|\\[[^\\]]+\\]|\\s*>\\s*\\*|\\s+[^\\{]+)?\\s*\\{`, "g"));
    assert.ok(blocks.length > 0, `app.css phải có rule cho ${sel}`);
    for (const block of blocks) {
      assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(block), false, `Rule ${sel} không được chứa mã màu hex cứng: ${block}`);
    }
  }
  const kfBlocks = extractBlocks(cssSrc, /(?:^|\n)@keyframes\s+ui-[a-z-]+\s*\{/g);
  assert.ok(kfBlocks.length >= 3, "app.css phải có các @keyframes ui-*");
  for (const block of kfBlocks) {
    assert.equal(/#[0-9a-fA-F]{3,8}\b/.test(block), false, `@keyframes ui-* không được chứa hex cứng: ${block}`);
  }
});

test("6. Chuyển động 0.15–0.25s + prefers-reduced-motion + docs/HE-THONG-GIAO-DIEN.md tồn tại và <= 120 dòng", () => {
  const rootBlock = extractBlocks(cssSrc, /(?:^|\n):root\s*\{/)[0];
  assert.ok(rootBlock, "Tìm thấy khối :root");
  const rootVars = parseCssVars(rootBlock);
  for (const tok of ["--dur-fast", "--dur-base", "--dur-slow"]) {
    const val = rootVars[tok];
    assert.ok(val, `:root phải khai báo ${tok}`);
    const m = /^([0-9.]+)s$/.exec(val);
    assert.ok(m, `${tok} phải tính theo giây, nhận được: ${val}`);
    const sec = Number(m[1]);
    assert.ok(sec >= 0.15 && sec <= 0.25, `${tok} (${sec}s) phải nằm trong 0.15s–0.25s`);
  }

  const reducedBlocks = extractBlocks(cssSrc, /@media\s*\(\s*prefers-reduced-motion:\s*reduce\s*\)\s*\{/g);
  assert.ok(reducedBlocks.length > 0, "app.css phải có @media (prefers-reduced-motion: reduce)");
  const reducedJoined = reducedBlocks.join("\n");
  assert.match(reducedJoined, /\*:not\(\.sticker-sprite\)/, "prefers-reduced-motion phải giữ nguyên .sticker-sprite");
  assert.match(reducedJoined, /animation:\s*none\s*!important/, "prefers-reduced-motion phải tắt animation");
  assert.match(reducedJoined, /transition:\s*none\s*!important/, "prefers-reduced-motion phải tắt transition");

  assert.equal(fs.existsSync(docPath), true, "Tài liệu docs/HE-THONG-GIAO-DIEN.md phải tồn tại");
  const docContent = fs.readFileSync(docPath, "utf8");
  const lines = docContent.trimEnd().split(/\r?\n/);
  assert.ok(lines.length > 0 && lines.length <= 120, `docs/HE-THONG-GIAO-DIEN.md phải <= 120 dòng (hiện có ${lines.length} dòng)`);
});
