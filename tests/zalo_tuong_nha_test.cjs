// Kiểm thử tính năng Thay đổi hồ sơ (static/zalo/index.html, app.css, app.js):
// 1. HTML & CSS: nút rail Thay đổi hồ sơ, #pane-feed, #btn-feed-refresh, ẩn .listcol khi tab=feed.
// 2. app.js thật trong VM: ICONS.feed/feed_fill, setTab("feed"), loadFeed(force), feedImgUrl().
// 3. Render dữ liệu giả từ GET /api/feed: mọi <img> trong #feed-page qua proxy /api/feed/image?url=...
// 4. Chip lọc (Tất cả / Hoạt động bạn bè / Kho ảnh của tôi) và nút Làm mới (/api/feed?force=1).
// 5. Nút «Ẩn nhật ký của tôi với người này» / «Cho xem lại nhật ký của tôi» gọi POST /api/svc/block_view_feed; thẻ bản thân không có nút này.
// 6. Chống XSS (<img src=x onerror=...>, javascript:..., data:...) + kiểm tra đột biến bỏ proxy trong feedImgUrl.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const indexHtml = fs.readFileSync(path.join(ROOT, "static/zalo/index.html"), "utf8");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");

function createFeedVm(customSrc, fetchHandler) {
  const byId = new Map();
  const railButtons = [];
  const panes = [];
  const allElements = [];

  function matchSel(el, sel) {
    if (!el || el.nodeType !== 1) return false;
    if (sel === "img") return el.tagName === "IMG";
    if (sel === "svg.i") return el.tagName === "SVG" && el.classList.contains("i");
    if (sel === "svg") return el.tagName === "SVG";
    if (sel === "button") return el.tagName === "BUTTON";
    if (sel === ".feed-card") return el.classList.contains("feed-card");
    if (sel === ".feed-album-thumb") return el.classList.contains("feed-album-thumb");
    if (sel === ".feed-actions button") {
      return el.tagName === "BUTTON" && el.parentElement && el.parentElement.classList.contains("feed-actions");
    }
    if (sel.startsWith(".")) return el.classList.contains(sel.slice(1));
    if (sel.startsWith("#")) return el.id === sel.slice(1);
    return el.tagName === sel.toUpperCase();
  }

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
      click() {
        for (const fn of listeners.click || []) fn.call(el, { type: "click", target: el, preventDefault() {}, stopPropagation() {} });
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            for (const sub of c.children) { sub.parentElement = el; sub.parentNode = el; children.push(sub); }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el; c.parentNode = el; children.push(c);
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
            if (matchSel(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (id) byId.set(id, el);
    allElements.push(el);
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "acc-quick-row", "acc-quick", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-feed", "feed-sub", "btn-feed-refresh", "feed-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const el = makeEl(id);
    if (id.startsWith("pane-")) {
      el.classList.add("pane");
      panes.push(el);
    }
  }

  const railSpecs = [
    { tab: "chats", icon: "chat" },
    { tab: "contacts", icon: "contact" },
    { tab: "calls", icon: "phone" },
    { tab: "feed", icon: "feed" },
    { tab: "watch", icon: "eye" },
    { tab: "services", icon: "grid" },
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
  const calls = [];
  const defaultFetch = async (url, init) => {
    calls.push({ url, method: (init && init.method) || "GET", body: init && init.body ? JSON.parse(init.body) : null });
    if (fetchHandler) {
      const res = await fetchHandler(url, init);
      if (res) return res;
    }
    return { ok: true, status: 200, json: async () => ({}) };
  };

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
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return null;
      },
      querySelectorAll(sel) {
        if (sel === "[data-i]") return initialIcons;
        if (sel === ".rail-btn[data-tab]") return railButtons;
        if (sel === ".pane") return panes;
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
  return { hooks, byId, railButtons, panes, calls };
}

function sampleFeedPayload() {
  return {
    note: "Chỉ hiển thị hồ sơ bạn bè và kho ảnh đại diện của bạn (Ralo PC không có Nhật ký đầy đủ).",
    my_avatars: [
      { url: "https://s120-ava-talk.zadn.vn/my-av-1.jpg" },
      { url: "/api/feed/image?url=https%3A%2F%2Fs120-ava-talk.zadn.vn%2Fmy-av-2.jpg" },
      { url: "javascript:alert(1)" },
    ],
    items: [
      {
        id: "f-1",
        kind: "cover",
        badge: "Đổi ảnh bìa",
        ts: 1732700000,
        author: {
          uid: "2001",
          display_name: "Nguyễn Văn An",
          avatar_url: "https://s120-ava-talk.zadn.vn/an-av.jpg",
        },
        text: "Chào cuối tuần!",
        cover_url: "https://cover-talk.zadn.vn/an-cover.jpg",
        media: [
          "/api/feed/image?url=https%3A%2F%2Fcover-talk.zadn.vn%2Fan-extra.jpg",
          "https://cover-talk.zadn.vn/an-cover.jpg",
        ],
      },
      {
        id: "f-2",
        kind: "status",
        ts: 1732690000,
        author: {
          uid: "2002",
          display_name: "Trần Thị Bình",
          avatar_url: "/api/feed/image?url=https%3A%2F%2Fs120-ava-talk.zadn.vn%2Fbinh-av.jpg",
        },
        text: "Đang uống cà phê sáng",
      },
      {
        id: "self-1",
        is_self: true,
        kind: "avatar",
        badge: "Ảnh đại diện của tôi",
        ts: 1732680000,
        author: {
          uid: "1000",
          display_name: "Tài khoản của tôi",
          avatar_url: "https://s120-ava-talk.zadn.vn/me.jpg",
        },
        text: "Cập nhật ảnh đại diện mới",
        image_url: "https://s120-ava-talk.zadn.vn/me-full.jpg",
      },
    ],
  };
}

test("HTML & CSS: nút rail Thay đổi hồ sơ, #pane-feed, #btn-feed-refresh và ẩn .listcol khi tab=feed", () => {
  assert.ok(
    indexHtml.includes('<button class="rail-btn rail-old" data-tab="feed" data-label="Thay đổi hồ sơ" aria-label="Thay đổi hồ sơ" title="Thay đổi hồ sơ"><span class="rail-ico"><span data-i="feed"></span></span><span class="rail-lbl" aria-hidden="true">Thay đổi hồ sơ</span></button>'),
    "index.html thiếu nút rail Thay đổi hồ sơ đúng định dạng",
  );
  assert.ok(
    indexHtml.includes('<div class="pane" id="pane-feed"><header class="head"><button class="icon-btn back" data-back aria-label="Quay lại"><span data-i="back"></span></button><div class="head-main"><div class="head-name">Thay đổi hồ sơ</div><div class="head-sub" id="feed-sub"></div></div><button class="icon-btn" id="btn-feed-refresh" type="button" aria-label="Làm mới thay đổi hồ sơ" title="Làm mới thay đổi hồ sơ"><span data-i="refresh"></span></button></header><div class="page" id="feed-page"></div></div>'),
    "index.html thiếu #pane-feed đúng cấu trúc",
  );
  assert.match(appCss, /\.app\[data-tab="feed"\][^{]*\{[^}]*grid-template-columns:\s*var\(--rail\)\s+minmax\(0,\s*1fr\)/);
  assert.match(appCss, /\.app\[data-tab="feed"\]\s*\.listcol[^{]*\{[^}]*display:\s*none/);
  assert.match(appCss, /\.feed-wrap\b/);
  assert.match(appCss, /\.feed-card\b/);
  assert.match(appCss, /\.feed-album-grid\b/);
});

test("FEED JS: ICONS.feed/feed_fill, setTab('feed'), proxy ảnh /api/feed/image?url= cho MỌI <img>", async () => {
  const payload = sampleFeedPayload();
  const { hooks, byId, railButtons, calls } = createFeedVm(null, async (url) => {
    if (url.startsWith("/api/feed")) {
      return { ok: true, status: 200, json: async () => payload };
    }
    return { ok: true, status: 200, json: async () => ({}) };
  });

  assert.ok(hooks.ICONS.feed.includes('class="duo"'), "ICONS.feed thiếu class='duo'");
  assert.ok(hooks.ICONS.feed_fill.includes('class="fill"'), "ICONS.feed_fill thiếu class='fill'");

  hooks.S.uid = "1000";
  hooks.setTab("feed");
  await new Promise((r) => setTimeout(r, 20));

  assert.equal(byId.get("app").dataset.tab, "feed");
  assert.equal(byId.get("app").dataset.pane, "main");
  assert.equal(byId.get("pane-feed").classList.contains("on"), true);

  // Điều hướng 5 tab (13/12): Thay đổi hồ sơ mở từ «Khám phá» ⇒ nút Khám phá sáng, nút feed cũ (ẩn) không sáng.
  const discBtn = railButtons.find((b) => b.dataset.tab === "discover");
  assert.equal(discBtn.getAttribute("aria-current"), "page");
  assert.equal(discBtn.classList.contains("is-active"), true);
  assert.equal(railButtons.find((b) => b.dataset.tab === "feed").hasAttribute("aria-current"), false);

  assert.ok(calls.some((c) => c.method === "GET" && c.url.startsWith("/api/feed?account=1000")), "setTab('feed') phải gọi GET /api/feed");

  const feedPage = byId.get("feed-page");
  const imgs = feedPage.querySelectorAll("img");
  assert.ok(imgs.length >= 6, `Kỳ vọng >= 6 thẻ <img> (avatar + bìa + album), thực tế: ${imgs.length}`);
  for (const img of imgs) {
    const src = img.getAttribute("src") || "";
    assert.ok(
      src.startsWith("/api/feed/image?url="),
      `Mọi <img> trong #feed-page phải đi qua proxy /api/feed/image?url=..., phát hiện: ${src}`,
    );
    assert.equal(/^https?:\/\//i.test(src), false, `Không được gọi thẳng domain ngoài: ${src}`);
  }
  assert.equal(byId.get("feed-sub").textContent, "3 cập nhật · 3 ảnh đại diện");
});

test("FILTER & REFRESH: chip lọc và nút làm mới gọi /api/feed?force=1", async () => {
  const payload = sampleFeedPayload();
  const { hooks, byId, calls } = createFeedVm(null, async (url) => {
    if (url.startsWith("/api/feed")) {
      return { ok: true, status: 200, json: async () => payload };
    }
    return { ok: true, status: 200, json: async () => ({}) };
  });

  hooks.S.uid = "1000";
  hooks.S.feed = payload;
  hooks.setTab("feed");

  const feedPage = byId.get("feed-page");
  assert.equal(feedPage.querySelectorAll(".feed-card").length, 3);
  assert.equal(feedPage.querySelectorAll(".feed-album-thumb").length, 2);

  // Lọc "Hoạt động bạn bè"
  const findChip = (filterId) => feedPage.querySelectorAll("button").find((b) => b.getAttribute("data-feed-filter") === filterId);
  findChip("friends").click();
  assert.equal(hooks.S.feedFilter, "friends");
  assert.equal(feedPage.querySelectorAll(".feed-card").length, 2, "Hoạt động bạn bè chỉ còn 2 thẻ bạn bè");
  assert.equal(feedPage.querySelectorAll(".feed-album-thumb").length, 0, "Hoạt động bạn bè không hiện kho ảnh cá nhân");

  // Lọc "Kho ảnh của tôi"
  findChip("my_album").click();
  assert.equal(hooks.S.feedFilter, "my_album");
  assert.equal(feedPage.querySelectorAll(".feed-card").length, 1, "Kho ảnh của tôi chỉ còn thẻ của chính mình");
  assert.equal(feedPage.querySelectorAll(".feed-album-thumb").length, 2);

  // Làm mới từ nút header #btn-feed-refresh
  calls.length = 0;
  byId.get("btn-feed-refresh").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(
    calls.some((c) => c.method === "GET" && c.url.includes("/api/feed?force=1")),
    "Bấm #btn-feed-refresh phải gọi GET /api/feed?force=1",
  );
});

test("BLOCK VIEW FEED: bấm 'Ẩn nhật ký của tôi với người này' gửi POST /api/svc/block_view_feed, thẻ của mình không có nút", async () => {
  const payload = sampleFeedPayload();
  const { hooks, byId, calls } = createFeedVm(null, async (url) => {
    if (url.startsWith("/api/svc/block_view_feed")) {
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    return { ok: true, status: 200, json: async () => payload };
  });

  hooks.S.uid = "1000";
  hooks.S.feed = payload;
  hooks.setTab("feed");

  const feedPage = byId.get("feed-page");
  const cards = feedPage.querySelectorAll(".feed-card");
  assert.equal(cards.length, 3);

  // Thẻ của chính mình (uid 1000, is_self: true) không được có nút ẩn nhật ký hay nhắn tin
  const selfCard = cards.find((c) => c.getAttribute("data-uid") === "1000");
  assert.ok(selfCard, "Phải có thẻ của bản thân");
  assert.equal(selfCard.querySelectorAll("button").length, 0, "Thẻ của chính mình không được có nút thao tác");

  // Thẻ bạn bè 2001 có nút "Ẩn nhật ký của tôi với người này" và "Nhắn tin"
  const getFriendBtn = () => {
    const c = feedPage.querySelectorAll(".feed-card").find((el) => el.getAttribute("data-uid") === "2001");
    return c.querySelectorAll("button").find((b) => b.textContent.includes("nhật ký"));
  };
  assert.equal(feedPage.textContent.includes("Không xem nhật ký người này"), false, "Không được bịa nút không tồn tại trong API");

  const btn1 = getFriendBtn();
  assert.equal(btn1.textContent, "Ẩn nhật ký của tôi với người này");
  await new Promise((r) => setTimeout(r, 20));
  calls.length = 0;
  btn1.click();
  await new Promise((r) => setTimeout(r, 20));

  const svcCalls1 = calls.filter((c) => c.url.startsWith("/api/svc/"));
  assert.equal(svcCalls1.length, 1);
  assert.equal(svcCalls1[0].method, "POST");
  assert.ok(svcCalls1[0].url.startsWith("/api/svc/block_view_feed"));
  assert.deepEqual(svcCalls1[0].body, { user_id: "2001", is_block_feed: true });
  assert.equal(hooks.S.feedBlocked.has("2001"), true);

  // Bấm lần nữa -> is_block_feed: false
  const btn2 = getFriendBtn();
  assert.equal(btn2.textContent, "Cho xem lại nhật ký của tôi");
  calls.length = 0;
  btn2.click();
  await new Promise((r) => setTimeout(r, 20));

  const svcCalls2 = calls.filter((c) => c.url.startsWith("/api/svc/"));
  assert.equal(svcCalls2.length, 1);
  assert.equal(svcCalls2[0].method, "POST");
  assert.ok(svcCalls2[0].url.startsWith("/api/svc/block_view_feed"));
  assert.deepEqual(svcCalls2[0].body, { user_id: "2001", is_block_feed: false });
  assert.equal(hooks.S.feedBlocked.has("2001"), false);
  assert.equal(getFriendBtn().textContent, "Ẩn nhật ký của tôi với người này");
});

test("XSS & URL SANITIZE + ĐỘT BIẾN: chặn <img onerror>, javascript:, và phát hiện lỗi nếu bỏ proxy", () => {
  const xssText = '<img src=x onerror="alert(1)">';
  const payload = {
    note: xssText,
    my_avatars: ["javascript:alert(1)", "data:image/png;base64,AAAA", "//evil.com/x.png"],
    items: [
      {
        id: "xss-1",
        kind: "status",
        badge: xssText,
        author: {
          uid: "3001",
          display_name: xssText,
          avatar_url: "javascript:alert(2)",
        },
        text: xssText,
        media: ["javascript:alert(3)", "data:text/html,<script>alert(1)</script>"],
      },
    ],
  };

  const { hooks, byId } = createFeedVm();
  hooks.S.uid = "1000";
  assert.equal(hooks.feedImgUrl("javascript:alert(1)"), "");
  assert.equal(hooks.feedImgUrl("data:image/png;base64,AAA"), "");
  assert.equal(hooks.feedImgUrl("//evil.com/x.png"), "");
  assert.equal(hooks.feedImgUrl(""), "");
  assert.equal(
    hooks.feedImgUrl("https://cdn.example.com/a.jpg"),
    "/api/feed/image?url=https%3A%2F%2Fcdn.example.com%2Fa.jpg&account=1000",
  );

  hooks.S.feed = payload;
  hooks.setTab("feed");
  const feedPage = byId.get("feed-page");
  assert.equal(feedPage.querySelectorAll("img").length, 0, "XSS & URL độc hại không được tạo bất kỳ thẻ <img> nào");
  assert.ok(feedPage.textContent.includes(xssText), "Chữ độc hại phải được render an toàn dưới dạng text thuần");

  // Đột biến: bỏ bọc proxy trong feedImgUrl => kiểm tra phải phát hiện URL ngoài không qua /api/feed/image?url=
  const targetLine = 'if (/^https?:\\/\\//i.test(s)) return withAcct("/api/feed/image?url=" + encodeURIComponent(s));';
  const mutSrc = appJs.replace(
    targetLine,
    'if (/^https?:\\/\\//i.test(s)) return s;',
  );
  assert.notEqual(mutSrc, appJs, "Phải thay thế được nhánh proxy trong feedImgUrl để kiểm tra đột biến");
  const mutVm = createFeedVm(mutSrc);
  mutVm.hooks.S.uid = "1000";
  mutVm.hooks.S.feed = sampleFeedPayload();
  mutVm.hooks.setTab("feed");
  const mutImgs = mutVm.byId.get("feed-page").querySelectorAll("img");
  assert.ok(
    mutImgs.some((img) => !(img.getAttribute("src") || "").startsWith("/api/feed/image?url=")),
    "Đột biến bỏ proxy phải làm xuất hiện <img> không đi qua /api/feed/image?url=",
  );
});

test("RUST CONTRACT: khớp đúng định dạng JSON từ GET /api/feed (media_list, status_badge, date_str, timestamp_ms)", async () => {
  const rustPayload = {
    ok: true,
    cached: true,
    stale: false,
    fetched_at: 1762958439,
    age_seconds: 12,
    cache_ttl_seconds: 300,
    note: "Tổng hợp hoạt động hồ sơ mạng xã hội bạn bè và kho ảnh đại diện.",
    my_uid: "999999",
    my_avatars: [
      {
        photo_id: "p1",
        media_type: "image",
        url: "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Falbum1.jpg",
        thumbnail: "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Falbum1_thumb.jpg",
        width: 640,
        height: 640,
      },
    ],
    items: [
      {
        feed_id: "profile_activity_435550501",
        kind: "profile_activity",
        is_self: false,
        author: {
          uid: "435550501",
          display_name: "Nguyễn Thành",
          avatar_url: "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Fa.jpg",
        },
        date_str: "12/11/2025 lúc 21:40:39",
        timestamp_ms: 1762958439000,
        content: "Zalo Rust",
        status_badge: "Tiểu sử & Ảnh bìa",
        media_list: [
          {
            photo_id: "cover_435550501",
            media_type: "image",
            url: "/api/feed/image?url=https%3A%2F%2Fcover-talk.zadn.vn%2Fc.jpg",
            thumbnail: "/api/feed/image?url=https%3A%2F%2Fcover-talk.zadn.vn%2Fc.jpg",
            width: 0,
            height: 0,
          },
        ],
      },
      {
        feed_id: "change_435550501_avatar_1762958439000",
        kind: "profile_change",
        is_self: false,
        author: {
          uid: "435550501",
          display_name: "Nguyễn Thành",
          avatar_url: "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Fa.jpg",
        },
        date_str: "12/11/2025 lúc 21:40:39",
        timestamp_ms: 1762958439000,
        content: "",
        status_badge: "Đổi ảnh đại diện",
        media_list: [
          {
            photo_id: "change_avatar_435550501",
            media_type: "image",
            url: "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Fa.jpg",
            thumbnail: "/api/feed/image?url=https%3A%2F%2Fs120.ava.talk.zdn.vn%2Fa.jpg",
            width: 0,
            height: 0,
          },
        ],
      },
    ],
    profiles_count: 1,
  };

  const { hooks, byId } = createFeedVm(null, async (url) => {
    if (url.startsWith("/api/feed")) {
      return { ok: true, status: 200, json: async () => rustPayload };
    }
    return { ok: true, status: 200, json: async () => ({}) };
  });

  hooks.S.uid = "999999";
  hooks.setTab("feed");
  await new Promise((r) => setTimeout(r, 20));

  const feedPage = byId.get("feed-page");
  assert.equal(byId.get("feed-sub").textContent, "2 cập nhật · 1 ảnh đại diện · đệm");
  assert.ok(feedPage.textContent.includes("Nguyễn Thành"));
  assert.ok(feedPage.textContent.includes("Tiểu sử & Ảnh bìa"));
  assert.ok(feedPage.textContent.includes("12/11/2025 lúc 21:40:39"));
  assert.ok(feedPage.textContent.includes("Zalo Rust"));
  assert.ok(feedPage.textContent.includes("Đổi ảnh đại diện"));
  const imgs = feedPage.querySelectorAll("img");
  assert.equal(imgs.length, 5);
  for (const img of imgs) {
    assert.ok((img.getAttribute("src") || "").startsWith("/api/feed/image?url="));
  }
});

test("NHÃN THỜI GIAN RÕ RÀNG: phân biệt time_source account_last_action/observed và giữ nhãn trung tính cho payload legacy", async () => {
  const payload = {
    ok: true,
    cached: false,
    stale: false,
    fetched_at: 1762958439,
    age_seconds: 0,
    cache_ttl_seconds: 300,
    note: "Tổng hợp hoạt động hồ sơ mạng xã hội bạn bè.",
    my_uid: "999999",
    my_avatars: [],
    items: [
      {
        feed_id: "profile_activity_1",
        kind: "profile_activity",
        is_self: false,
        author: { uid: "2001", display_name: "Bạn Có LastAction", avatar_url: "" },
        date_str: "12/11/2025 lúc 21:40:39",
        timestamp_ms: 1762958439000,
        time_source: "account_last_action",
        time_label: "Hoạt động tài khoản gần nhất: 12/11/2025 lúc 21:40:39",
        content: "Trạng thái từ backend",
        status_badge: "Trạng thái",
        media_list: [],
      },
      {
        feed_id: "my_album_999999",
        kind: "my_album",
        is_self: true,
        author: { uid: "999999", display_name: "Tôi", avatar_url: "" },
        date_str: "12/11/2025 lúc 21:40:00",
        timestamp_ms: 1762958400000,
        content: "Album của tôi (legacy không time_source)",
        status_badge: "Album ảnh",
        media_list: [],
      },
      {
        feed_id: "my_album_last_action_fallback",
        kind: "my_album",
        is_self: true,
        author: { uid: "999999", display_name: "Tôi", avatar_url: "" },
        date_str: "12/11/2025 lúc 21:45:00",
        timestamp_ms: 1762958700000,
        time_source: "account_last_action",
        content: "Album của tôi (fallback account_last_action)",
        status_badge: "Album ảnh",
        media_list: [],
      },
      {
        feed_id: "profile_activity_2",
        kind: "profile_activity",
        is_self: false,
        author: { uid: "2002", display_name: "Bạn Observed Backend", avatar_url: "" },
        date_str: "Hoạt động gần đây",
        timestamp_ms: 0,
        time_source: "observed",
        time_label: "Quan sát lúc: 13/11/2025 lúc 08:00:00",
        content: "Chỉ có trạng thái",
        status_badge: "Trạng thái",
        media_list: [],
      },
      {
        feed_id: "my_album_observed_fallback",
        kind: "my_album",
        is_self: true,
        author: { uid: "999999", display_name: "Tôi", avatar_url: "" },
        date_str: "13/11/2025 lúc 09:30:00",
        timestamp_ms: 1763001000000,
        time_source: "observed",
        content: "Album quan sát fallback",
        status_badge: "Album ảnh",
        media_list: [],
      },
      {
        feed_id: "profile_activity_legacy",
        kind: "profile_activity",
        is_self: false,
        author: { uid: "2003", display_name: "Bạn Legacy Không Source", avatar_url: "" },
        date_str: "13/11/2025 lúc 10:00:00",
        timestamp_ms: 1763002800000,
        content: "Hoạt động legacy không time_source",
        status_badge: "Trạng thái",
        media_list: [],
      },
      {
        feed_id: "profile_change_legacy",
        kind: "profile_change",
        is_self: false,
        author: { uid: "2004", display_name: "Bạn Legacy Change", avatar_url: "" },
        date_str: "13/11/2025 lúc 11:00:00",
        timestamp_ms: 1763006400000,
        time_label: "Mốc thời gian đã lưu: 13/11/2025 lúc 11:00:00",
        content: "Đổi tiểu sử legacy",
        status_badge: "Hồ sơ",
        media_list: [],
      },
    ],
  };

  const { hooks, byId } = createFeedVm(null, async (url) => {
    if (url.startsWith("/api/feed")) {
      return { ok: true, status: 200, json: async () => payload };
    }
    return { ok: true, status: 200, json: async () => ({}) };
  });

  hooks.S.uid = "999999";
  hooks.setTab("feed");
  await new Promise((r) => setTimeout(r, 20));

  const feedPage = byId.get("feed-page");
  const times = feedPage.querySelectorAll(".feed-author-time").map((el) => el.textContent);
  assert.deepEqual(times, [
    "Hoạt động tài khoản gần nhất: 12/11/2025 lúc 21:40:39",
    "12/11/2025 lúc 21:40:00",
    "Hoạt động tài khoản gần nhất: 12/11/2025 lúc 21:45:00",
    "Quan sát lúc: 13/11/2025 lúc 08:00:00",
    "Quan sát lúc: 13/11/2025 lúc 09:30:00",
    "13/11/2025 lúc 10:00:00",
    "Mốc thời gian đã lưu: 13/11/2025 lúc 11:00:00",
  ]);
});
