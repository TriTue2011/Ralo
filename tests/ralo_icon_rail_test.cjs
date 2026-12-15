// Kiểm thử logo Ralo & thanh bên sinh động:
// 1. HTML (index.html, login.html, app.html, call.html): dùng /ui/img/ralo-192.png (không còn ô chữ «R»), đủ favicon + apple-touch-icon, hash script login khớp CSP webui.rs.
// 2. Rust (src/rest/webui.rs) & PNG: bảng ASSETS có /ui/img/ralo-{512,192,64}.png (image/png, Public), /favicon.ico trả PNG ralo-64.png, test Rust kiểm /ui/img/ralo-192.png và /favicon.ico không cần đăng nhập; tệp PNG hợp lệ.
// 3. app.js thật trong VM: ICONS có đủ 6 icon rail hai tông (.duo) + 6 biến thể tô đầy (*_fill); setTab() đổi biến thể tô đầy (.is-filled) + .is-active + aria-current="page" (+ đột biến).
// 4. app.css + style.css: logo giữ màu gốc (không nhuộm --accent), .rail gradient + hoạ tiết mờ, .me viền --accent, hover scale <= 1.06, prefers-reduced-motion, tương phản icon >= 3:1.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const indexHtml = read("static/zalo/index.html");
const loginHtml = read("static/login.html");
const appHtml = read("static/app.html");
const callHtml = read("static/zalo/call.html");
const webuiRs = read("src/rest/webui.rs");
const styleCss = read("static/style.css");
const appCss = read("static/zalo/app.css");
const appJs = read("static/zalo/app.js");
const lookJs = read("static/zalo/look.js");

function parseHex(hex) {
  return [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16));
}
function mixSrgb(hexA, pctA, hexB) {
  const a = parseHex(hexA);
  const b = parseHex(hexB);
  const t = pctA / 100;
  return a.map((v, i) => v * t + b[i] * (1 - t));
}
function lumRgb(rgb) {
  const [r, g, b] = rgb
    .map((c) => c / 255)
    .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrastRgb(a, b) {
  const [x, y] = [lumRgb(a), lumRgb(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

function createRailAppVm(customSrc) {
  const byId = new Map();
  const railButtons = [];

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
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) { for (const fn of listeners[e.type] || []) fn.call(el, e); },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { children.push(...c.children); c.children = []; }
          else if (c.nodeType) { c.parentElement = el; c.parentNode = el; children.push(c); }
          else children.push({ nodeType: 3, textContent: String(c) });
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
      replaceWith(next) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          next.parentNode = p;
          next.parentElement = p;
          p.children[idx] = next;
        }
      },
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
            if (sel === "svg.i" && c.tagName === "SVG" && c.classList.contains("i")) out.push(c);
            else if (sel === "svg" && c.tagName === "SVG") out.push(c);
            else if (sel === "button" && c.tagName === "BUTTON") out.push(c);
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
    byId.set(id, makeEl(id));
  }

  const railSpecs = [
    { tab: "chats", icon: "chat" },
    { tab: "contacts", icon: "contact" },
    { tab: "calls", icon: "phone" },
    { tab: "discover", icon: "grid" },
    { id: "btn-cog", icon: "cog" },
  ];
  const initialIcons = [];
  for (const spec of railSpecs) {
    const btn = spec.id ? byId.get(spec.id) : makeEl("", "button");
    btn.tagName = "BUTTON";
    btn.className = "rail-btn";
    if (spec.tab) btn.setAttribute("data-tab", spec.tab);
    const ico = makeEl("", "span");
    ico.className = "rail-ico";
    const ph = makeEl("", "span");
    ph.setAttribute("data-i", spec.icon);
    ico.append(ph);
    btn.append(ico);
    byId.get("rail").append(btn);
    if (spec.tab) railButtons.push(btn);
    initialIcons.push(ph);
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
      querySelectorAll(sel) {
        if (sel === "[data-i]") return initialIcons;
        if (sel === ".rail-btn[data-tab]") return railButtons;
        return [];
      },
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
  vm.runInContext(customSrc || appJs, ctx, { filename: "static/zalo/app.js" });
  return { hooks, byId, railButtons, cogBtn: byId.get("btn-cog") };
}

test("HTML: index.html, login.html, app.html dùng img ralo-192.png (không còn ô chữ «R»), đủ favicon & CSP hash", () => {
  const brandMatches = [...indexHtml.matchAll(/<div class="brand"[^>]*>([\s\S]*?)<\/div>/g)];
  assert.equal(brandMatches.length, 2, "index.html phải có đúng 2 khối .brand (màn chào + màn QR)");
  for (const [, inner] of brandMatches) {
    assert.match(inner, /<img\s+[^>]*src="\/ui\/img\/ralo-192\.png"[^>]*alt="Ralo"/);
    assert.equal(/>\s*R\s*</.test(inner), false, "không còn chữ R đơn lẻ trong .brand");
  }

  for (const [name, html] of [["login.html", loginHtml], ["app.html", appHtml]]) {
    const m = html.match(/<span class="mark"[^>]*>([\s\S]*?)<\/span>/);
    assert.ok(m, `${name} phải có .mark`);
    assert.match(m[1], /<img\s+[^>]*src="\/ui\/img\/ralo-192\.png"[^>]*alt="Ralo"/);
    assert.equal(/>\s*R\s*</.test(m[1]), false, `${name}: không còn chữ R đơn lẻ trong .mark`);
    assert.equal(/data:image\/png;base64/.test(html), false, `${name}: không còn favicon base64 cũ`);
  }

  for (const [name, html] of [
    ["index.html", indexHtml],
    ["login.html", loginHtml],
    ["app.html", appHtml],
    ["call.html", callHtml],
  ]) {
    assert.match(html, /<link\s+rel="icon"\s+type="image\/png"\s+sizes="64x64"\s+href="\/ui\/img\/ralo-64\.png">/, `${name} thiếu icon 64`);
    assert.match(html, /<link\s+rel="icon"\s+type="image\/png"\s+sizes="192x192"\s+href="\/ui\/img\/ralo-192\.png">/, `${name} thiếu icon 192`);
    assert.match(html, /<link\s+rel="apple-touch-icon"\s+href="\/ui\/img\/ralo-192\.png">/, `${name} thiếu apple-touch-icon`);
  }

  // Bảo toàn hash SHA-256 của script inline trong login.html để CSP trong webui.rs không bị gãy.
  const loginScript = loginHtml.match(/<script>([\s\S]*?)<\/script>/)[1];
  const digest = crypto.createHash("sha256").update(loginScript, "utf8").digest("base64");
  assert.ok(webuiRs.includes(`'sha256-${digest}'`), `hash script login.html (${digest}) phải khớp CSP trong src/rest/webui.rs`);

  // Thanh bên index.html: các mục cốt lõi với .rail-ico + .rail-lbl (Theo dõi đã bỏ; Dịch vụ/Cloud đưa vào Cài đặt)
  for (const [icon, label] of [
    ["chat", "Tin nhắn"],
    ["contact", "Danh bạ"],
    ["phone", "Cuộc gọi"],
    ["cog", "Cài đặt"],
  ]) {
    assert.ok(
      indexHtml.includes(`<span class="rail-ico"><span data-i="${icon}"></span></span><span class="rail-lbl" aria-hidden="true">${label}</span>`),
      `index.html thiếu .rail-ico + .rail-lbl cho ${icon}/${label}`,
    );
  }
});

test("RUST & PNG: webui.rs nhúng đủ /ui/img/ralo-*.png Public, /favicon.ico là PNG, có test Rust ralo-192.png", () => {
  for (const [urlPath, fileRel] of [
    ["/ui/img/ralo-512.png", "zalo/img/ralo-512.png"],
    ["/ui/img/ralo-192.png", "zalo/img/ralo-192.png"],
    ["/ui/img/ralo-64.png", "zalo/img/ralo-64.png"],
  ]) {
    assert.ok(
      webuiRs.includes(`asset!("${urlPath}", "${fileRel}", "image/png", Public)`),
      `webui.rs thiếu asset! Public cho ${urlPath}`,
    );
    const buf = fs.readFileSync(path.join(ROOT, "static", fileRel));
    assert.ok(buf.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])), `${fileRel} không phải PNG hợp lệ`);
  }

  const favBlock = webuiRs.match(/async fn favicon\(\) -> Response \{([\s\S]*?)\n\}/);
  assert.ok(favBlock, "tìm thấy fn favicon()");
  assert.ok(favBlock[1].includes("ralo-64.png") && favBlock[1].includes('"image/png"'));
  assert.equal(favBlock[1].includes("image/svg+xml"), false);

  assert.match(webuiRs, /async fn favicon_returns_png_without_login_and_when_pin_locked/);
  assert.match(webuiRs, /async fn ralo_icon_assets_return_png_without_login_and_when_pin_locked/);
  assert.ok(webuiRs.includes('fetch(&app, "/ui/img/ralo-192.png", "")'));
  assert.ok(webuiRs.includes("b\"\\x89PNG\\r\\n\\x1a\\n\""));
});

test("RAIL JS: 6 icon hai tông + biến thể tô đầy, setTab() bật tô đầy cho mục đang chọn (+ đột biến)", () => {
  const { hooks, railButtons, cogBtn } = createRailAppVm();
  const baseIcons = ["chat", "contact", "phone", "cog"];
  for (const name of baseIcons) {
    assert.ok(hooks.ICONS[name].includes('class="duo"'), `ICONS.${name} thiếu lớp hai tông .duo`);
    assert.ok(hooks.ICONS[name + "_fill"], `ICONS thiếu biến thể tô đầy ${name}_fill`);
    assert.ok(hooks.ICONS[name + "_fill"].includes('class="fill"'), `ICONS.${name}_fill thiếu lớp .fill`);
  }

  // Điều hướng 5 tab (13/12): Cuộc gọi mở từ «Khám phá» ⇒ setTab("calls") làm sáng nút Khám phá.
  const findBtn = (tab) => (tab === "settings" ? cogBtn : railButtons.find((b) => b.dataset.tab === ({ calls: "discover" }[tab] || tab)));

  // Khi khởi động: tab mặc định là "chats"
  const chatSvg = findBtn("chats").querySelector("svg.i");
  assert.equal(findBtn("chats").getAttribute("aria-current"), "page");
  assert.equal(findBtn("chats").classList.contains("is-active"), true);
  assert.equal(chatSvg.getAttribute("data-i"), "chat_fill");
  assert.equal(chatSvg.classList.contains("is-filled"), true);

  for (const [tab, icon] of [
    ["contacts", "contact"],
    ["calls", "grid"],
    ["settings", "cog"],
    ["chats", "chat"],
  ]) {
    hooks.setTab(tab);
    const activeBtn = findBtn(tab);
    const activeSvg = activeBtn.querySelector("svg.i");
    assert.equal(activeBtn.getAttribute("aria-current"), "page", `${tab} thiếu aria-current=page`);
    assert.equal(activeBtn.classList.contains("is-active"), true, `${tab} thiếu lớp .is-active`);
    assert.equal(activeSvg.getAttribute("data-i"), `${icon}_fill`, `${tab} phải dùng icon ${icon}_fill`);
    assert.equal(activeSvg.classList.contains("is-filled"), true, `${tab} thiếu lớp .is-filled`);

    for (const [otherTab, otherIcon] of [
      ["chats", "chat"],
      ["contacts", "contact"],
      ["calls", "grid"],
      ["settings", "cog"],
    ]) {
      if (otherTab === tab) continue;
      const ob = findBtn(otherTab);
      const os = ob.querySelector("svg.i");
      assert.equal(ob.hasAttribute("aria-current"), false, `${otherTab} không được giữ aria-current`);
      assert.equal(ob.classList.contains("is-active"), false, `${otherTab} không được giữ .is-active`);
      assert.equal(os.getAttribute("data-i"), otherIcon, `${otherTab} phải quay về icon nét + hai tông ${otherIcon}`);
      assert.equal(os.classList.contains("is-filled"), false, `${otherTab} không được giữ .is-filled`);
    }
  }

  // Đột biến: bỏ chọn biến thể _fill trong syncRailButtons => test phát hiện ngay
  const mutSrc = appJs.replace(
    'const target = active && ICONS[base + "_fill"] ? base + "_fill" : base;',
    'const target = base;',
  );
  assert.notEqual(mutSrc, appJs);
  const mut = createRailAppVm(mutSrc);
  const mutChatSvg = mut.railButtons[0].querySelector("svg.i");
  assert.notEqual(mutChatSvg.getAttribute("data-i"), "chat_fill");
  assert.equal(mutChatSvg.classList.contains("is-filled"), false);
});

test("CSS & TƯƠNG PHẢN: giữ màu gốc logo, rail gradient + viền avatar + reduced-motion + tương phản icon >= 3:1", () => {
  // Logo không bị nhuộm --accent
  const emptyBrand = appCss.match(/\.empty \.brand\s*\{([^}]*)\}/)[1];
  const qrBrand = appCss.match(/\.qrbox \.brand\s*\{([^}]*)\}/)[1];
  const markCss = styleCss.match(/\.mark\s*\{([^}]*)\}/)[1];
  assert.equal(emptyBrand.includes("--accent"), false);
  assert.equal(qrBrand.includes("--accent"), false);
  assert.equal(markCss.includes("--accent"), false);
  // Ảnh mã QR có khung trắng riêng; quy tắc đó không được chạm logo (.brand-img) trong .qrbox.
  assert.match(appCss, /#qr-slot img[^{]*\{[^}]*background:\s*#fff/);
  assert.doesNotMatch(appCss, /\.qrbox img\s*[,{]/);

  // Rail gradient + hoạ tiết + viền avatar + nhãn dưới icon đang chọn + hover scale <= 1.06
  assert.match(appCss, /\.rail\s*\{[^}]*linear-gradient\(/);
  assert.match(appCss, /\.me\s*\{[^}]*var\(--accent\)/);
  assert.match(appCss, /\.rail-btn:hover \.rail-ico\s*\{[^}]*scale\(1\.0[1-6]\)/);
  assert.match(appCss, /\.rail-btn\[aria-current="page"\] \.rail-ico,\s*\.rail-btn\.is-active \.rail-ico\s*\{/);
  assert.match(appCss, /\.rail-btn\[aria-current="page"\] \.rail-lbl,\s*\.rail-btn\.is-active \.rail-lbl\s*\{\s*display:\s*block;/);
  assert.match(appCss, /@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{[\s\S]*\.rail-btn:hover \.rail-ico,\s*\.me:hover\s*\{\s*transform:\s*none\s*!important;/);

  // Kiểm tương phản >= 3:1 (WCAG 1.4.11 đồ hoạ giao diện) cho mọi màu nhấn trong look.js
  const accMatch = lookJs.match(/var ACCENTS = \{([\s\S]*?)\};/);
  const entries = [...accMatch[1].matchAll(/([a-z]+):\s*"(#[0-9a-fA-F]{6})"/g)];
  const white = [255, 255, 255];
  const black = [0, 0, 0];
  for (const [, key, hex] of entries) {
    const railBg = mixSrgb(hex, 86, "#000000");
    const cUnselected = contrastRgb(white, railBg);
    assert.ok(cUnselected >= 3.0, `${key}: icon trắng trên nền rail chỉ ${cUnselected.toFixed(2)}:1 (< 3:1)`);

    const pillInk = mixSrgb(hex, 88, "#000000");
    const cSelectedLight = contrastRgb(pillInk, white);
    assert.ok(cSelectedLight >= 3.0, `${key}: icon đang chọn trên viên sáng chỉ ${cSelectedLight.toFixed(2)}:1 (< 3:1)`);

    const pillBgDark = mixSrgb(hex, 16, "#ffffff");
    const pillInkDark = mixSrgb(hex, 82, "#000000");
    const cSelectedDark = contrastRgb(pillInkDark, pillBgDark);
    assert.ok(cSelectedDark >= 3.0, `${key} (dark): icon đang chọn trên viên sáng chỉ ${cSelectedDark.toFixed(2)}:1 (< 3:1)`);
  }

  // Chủ đề đặc biệt forest & contrast
  assert.ok(contrastRgb(parseHex("#064e24"), parseHex("#dcfce7")) >= 3.0);
  assert.ok(contrastRgb(black, white) >= 3.0);
});
