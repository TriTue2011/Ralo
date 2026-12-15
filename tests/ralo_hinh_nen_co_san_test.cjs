"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
const errorsSrc = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const wallpaperSrc = fs.readFileSync(path.join(ROOT, "static/zalo/wallpaper.js"), "utf8");
const wallpaperArtSrc = fs.readFileSync(path.join(ROOT, "static/zalo/wallpaper-art.js"), "utf8");
const cssSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");

function makeTestEnv({ fetchHandler, formHandler } = {}) {
  const byId = new Map();
  const requests = [];

  function makeTextNode(t) {
    const s = String(t);
    return { nodeType: 3, nodeValue: s, textContent: s, cloneNode: () => makeTextNode(s) };
  }

  function matchesSingleSelector(el, sel) {
    if (!el || el.nodeType !== 1) return false;
    const attrMatch = sel.match(/^([a-z0-9_-]+)?(?:\.([a-z0-9_.-]+))?\[data-theme-id="([^"]+)"\]$/i);
    if (attrMatch) {
      if (attrMatch[1] && el.tagName !== attrMatch[1].toUpperCase()) return false;
      if (attrMatch[2] && !attrMatch[2].split(".").every((c) => el.classList.contains(c))) return false;
      return el.getAttribute("data-theme-id") === attrMatch[3];
    }
    if (sel.startsWith(".")) {
      return sel.slice(1).split(".").every((cls) => el.classList.contains(cls));
    }
    if (sel.startsWith("#")) return el.id === sel.slice(1);
    if (sel === 'input[type="search"]') return el.tagName === "INPUT" && el.getAttribute("type") === "search";
    return el.tagName === sel.toUpperCase();
  }

  function matchesSelector(el, sel) {
    const parts = sel.trim().split(/\s+/);
    if (parts.length === 1) return matchesSingleSelector(el, parts[0]);
    if (!matchesSingleSelector(el, parts[parts.length - 1])) return false;
    let cur = el.parentElement;
    for (let i = parts.length - 2; i >= 0; i--) {
      while (cur && !matchesSingleSelector(cur, parts[i])) cur = cur.parentElement;
      if (!cur) return false;
      cur = cur.parentElement;
    }
    return true;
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
      style: { cssText: "", setProperty() {}, removeProperty() {} },
      dataset: {},
      children,
      childNodes: children,
      listeners,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      value: "",
      checked: false,
      disabled: false,
      parentElement: null,
      parentNode: null,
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
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      get isConnected() {
        let cur = el;
        while (cur) {
          if (cur === bodyEl || cur === rootEl) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      get textContent() {
        return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        if (v !== "" && v != null) children.push(makeTextNode(v));
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "checked") el.checked = true;
        if (k === "disabled") el.disabled = true;
        if (k === "type") el.type = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "disabled") el.disabled = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        if (e && !e.target) e.target = el;
        if (e && !e.currentTarget) e.currentTarget = el;
        for (const fn of listeners[e.type] || []) fn.call(el, e);
      },
      click() {
        if (el.disabled) return;
        if (el.tagName === "INPUT" && attrs.type === "checkbox") {
          el.checked = !el.checked;
          el.dispatchEvent({ type: "change", target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} });
        }
        el.dispatchEvent({ type: "click", target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} });
      },
      append(...cs) {
        for (const c of cs) {
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType === 11) {
            for (const sub of c.children) { if (sub.nodeType === 1) sub.parentNode = sub.parentElement = el; children.push(sub); }
            c.children.length = 0;
          } else if (c.nodeType) {
            if (c.nodeType === 1) c.parentNode = c.parentElement = el;
            children.push(c);
          } else {
            children.push(makeTextNode(c));
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c === null || c === undefined || c === false) continue;
          const node = c.nodeType ? c : makeTextNode(c);
          if (node.nodeType === 1) node.parentNode = node.parentElement = el;
          children.unshift(node);
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith(rep) {
        if (el.id && rep && rep.id === el.id) byId.set(el.id, rep);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1, rep);
        }
      },
      remove() {
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
          el.parentNode = el.parentElement = null;
        }
      },
      focus() {},
      blur() {},
      closest(sel) {
        let cur = el;
        while (cur) { if (matchesSelector(cur, sel)) return cur; cur = cur.parentElement; }
        return null;
      },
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
    if (tag === "input") el.type = "text";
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
  const paneMsgsWrap = makeEl("", "div");
  paneMsgsWrap.append(byId.get("msgs"));
  const qWrap = makeEl("", "div");
  const qBar = makeEl("", "div");
  qWrap.append(byId.get("q"));
  qBar.append(qWrap);

  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");
  let hooks = null;

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; }
    addEventListener(type, fn) { (this.listeners[type] = this.listeners[type] || []).push(fn); }
    close() {}
  }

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
    EventSource: FakeEventSource,
    Blob: class FakeBlob {
      constructor(parts, opts) { this.parts = parts; this.type = (opts && opts.type) || ""; this.size = 128; }
    },
    FormData: class FakeFormData {
      constructor() { this.fields = []; }
      append(k, v, name) { this.fields.push({ k, v, name }); }
    },
    fetch: async (url, opts = {}) => {
      const method = (opts && opts.method) || "GET";
      const isForm = opts && opts.body && Array.isArray(opts.body.fields);
      const body = isForm ? opts.body : (opts && opts.body ? JSON.parse(opts.body) : null);
      requests.push({ url: String(url), method, body, isForm });
      if (isForm && formHandler) {
        const data = await formHandler(String(url), body);
        return { ok: !data.error, status: data.error ? 400 : 200, json: async () => data };
      }
      if (String(url).startsWith("/api/status")) {
        return { ok: false, status: 400, json: async () => ({ error: "skip_boot" }) };
      }
      const data = fetchHandler ? await fetchHandler(String(url), method, body) : {};
      return { ok: !data.error, status: data.error ? 400 : 200, json: async () => data };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    CSS: { escape: (x) => String(x) },
    setTimeout: (fn, ms, ...args) => {
      const t = setTimeout(fn, ms, ...args);
      if (t && typeof t.unref === "function") t.unref();
      return t;
    },
    clearTimeout,
    setInterval: () => 1,
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: {
      documentElement: rootEl,
      body: bodyEl,
      activeElement: { tagName: "BODY" },
      title: "Ralo",
      getElementById: (id) => byId.get(id) || bodyEl.querySelector("#" + id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: makeTextNode,
      createDocumentFragment: () => makeEl("", "#fragment"),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return makeEl("", "header");
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return bodyEl.querySelector(sel);
      },
      querySelectorAll(sel) { return bodyEl.querySelectorAll(sel); },
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    confirm: () => true,
    prompt: (_m, d) => d || "",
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
    URL,
    URLSearchParams,
    encodeURIComponent,
    decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsSrc, ctx, { filename: "errors.js" });
  vm.runInContext(sseSrc, ctx, { filename: "sse.js" });
  vm.runInContext(wallpaperArtSrc, ctx, { filename: "wallpaper-art.js" });
  vm.runInContext(wallpaperSrc, ctx, { filename: "wallpaper.js" });
  vm.runInContext(appSrc, ctx, { filename: "app.js" });
  return { ctx, hooks, byId, bodyEl, rootEl, requests };
}

function flush() {
  return new Promise((r) => setTimeout(r, 15));
}

test("1. Wallpaper.normalize & Wallpaper.style cho kind:'zalo' (kiem tra hop le/tu choi URL/ID va proxy setZaloUrl)", () => {
  const { ctx } = makeTestEnv();
  const W = ctx.Wallpaper;

  const valid = W.normalize({
    kind: "zalo",
    id: "622",
    title: "Bầu trời đêm",
    background_url: "https://res-zalo.zadn.vn/theme/622/bg.jpg",
    thumb_url: "https://res-zalo.zadn.vn/theme/622/thumb.jpg",
    action_bar_color: -16777216,
  });
  assert.deepEqual(JSON.parse(JSON.stringify(valid)), {
    kind: "zalo",
    id: "622",
    title: "Bầu trời đêm",
    background_url: "https://res-zalo.zadn.vn/theme/622/bg.jpg",
    thumb_url: "https://res-zalo.zadn.vn/theme/622/thumb.jpg",
    action_bar_color: -16777216,
  });

  // Fallback thumb_url & action_bar_color mặc định
  const fallback = W.normalize({
    kind: "zalo",
    id: "700",
    background_url: "https://stc-zaloprofile.zdn.vn/bg.webp",
    thumb_url: "http://evil.com/x.jpg",
    action_bar_color: "invalid",
  });
  assert.equal(fallback.thumb_url, "https://stc-zaloprofile.zdn.vn/bg.webp");
  assert.equal(fallback.action_bar_color, 1073741824);

  // Từ chối id="0", http://, evil.com, userinfo, port lạ
  assert.equal(W.normalize({ kind: "zalo", id: "0", background_url: "https://res-zalo.zadn.vn/a.jpg" }), null);
  assert.equal(W.normalize({ kind: "zalo", id: "622", background_url: "http://res-zalo.zadn.vn/a.jpg" }), null);
  assert.equal(W.normalize({ kind: "zalo", id: "622", background_url: "https://evil.com/a.jpg" }), null);
  assert.equal(W.normalize({ kind: "zalo", id: "622", background_url: "https://u:p@res-zalo.zadn.vn/a.jpg" }), null);
  assert.equal(W.normalize({ kind: "zalo", id: "622", background_url: "https://res-zalo.zadn.vn:8443/a.jpg" }), null);
  assert.equal(W.normalize({ kind: "zalo", id: "../622", background_url: "https://res-zalo.zadn.vn/a.jpg" }), null);

  // style() dùng proxy setZaloUrl
  W.setZaloUrl((u) => "/api/settings/wallpapers/zalo/image?url=" + encodeURIComponent(u) + "&account=u1");
  const st = W.style(valid);
  assert.match(st.background, /center\/cover no-repeat url\("\/api\/settings\/wallpapers\/zalo\/image\?url=https%3A%2F%2Fres-zalo\.zadn\.vn%2Ftheme%2F622%2Fbg\.jpg&account=u1"\)/);
  assert.equal(st.dim, 0);
  assert.equal(st.filter, "");
});

test("2. openWallpaperPicker che do Dien thoai (nhom & 1-1): luoi 5 cot Zalo, proxy anh, chon #622 khong upload/rasterize", async () => {
  let renderCalls = 0;
  const themes = [
    { id: "622", title: "Mèo con", background_url: "https://res-zalo.zadn.vn/t/622.jpg", thumb_url: "https://res-zalo.zadn.vn/t/622_s.jpg", action_bar_color: -1 },
    { id: "623", title: "Hoa xuân", background_url: "https://res-zalo.zadn.vn/t/623.jpg", thumb_url: "https://res-zalo.zadn.vn/t/623_s.jpg", action_bar_color: 1073741824 },
  ];
  const { ctx, hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url, method) => {
      if (url.startsWith("/api/settings/wallpapers/pack")) return { ok: true, files: [] };
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [] };
      if (url.startsWith("/api/settings/wallpapers/zalo")) return { ok: true, items: themes };
      if (url.startsWith("/api/svc/get_group_info")) return { ok: true, gridInfoMap: {} };
      if (url.startsWith("/api/settings/wallpapers") && method === "POST") {
        return { ok: true, synced: true, settings: { v: 1, default: null, chats: {} } };
      }
      return {};
    },
    formHandler: async () => ({ ok: true, file: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jpg" }),
  });

  ctx.Wallpaper.renderEntryToBlob = async () => {
    renderCalls++;
    return new ctx.Blob(["x"], { type: "image/jpeg" });
  };

  hooks.S.uid = "u1";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "u1" };
  hooks.S.wp = { v: 1, default: null, chats: {} };
  hooks.S.cur = { id: "99", type: "group", name: "Nhóm Thử" };

  await hooks.openWallpaperPicker("chat");
  const zaloGet = requests.find((r) => r.url === "/api/settings/wallpapers/zalo?account=u1" && r.method === "GET");
  assert.ok(zaloGet, "tải danh sách chủ đề Zalo theo ?account=u1");

  let dlg = bodyEl.querySelector("#wp-dlg");
  assert.ok(dlg, "mở hộp thoại chọn hình nền");
  assert.ok(dlg.querySelector("#wp-head-close"), "có nút đóng đầu hộp");
  assert.ok(dlg.querySelector("#wp-head-done"), "có nút ✓ Xong đầu hộp");
  assert.match(dlg.querySelector(".wp-head-title").textContent, /Đổi hình nền/);

  const zaloGrid = dlg.querySelector(".wp-presets.wp-zalo-grid");
  assert.ok(zaloGrid, "hiện lưới 5 cột Zalo");
  const imgs = zaloGrid.querySelectorAll(".wp-zalo-img");
  assert.equal(imgs.length, 2);
  assert.equal(imgs[0].getAttribute("referrerpolicy"), "no-referrer");
  assert.equal(
    imgs[0].getAttribute("src"),
    "/api/settings/wallpapers/zalo/image?url=" + encodeURIComponent("https://res-zalo.zadn.vn/t/622_s.jpg") + "&account=u1"
  );

  let bothCb = dlg.querySelector("#wp-both");
  assert.ok(bothCb && bothCb.checked === true);
  assert.ok(bothCb.parentNode.textContent.includes("Đổi hình nền cho cả nhóm (tất cả thành viên)"));

  // Chọn chủ đề 622 và bấm ✓ Xong
  const tile622 = zaloGrid.querySelector('button[data-theme-id="622"]');
  assert.ok(tile622);
  tile622.click();
  dlg.querySelector("#wp-head-done").click();
  await flush();

  const uploadReqs = requests.filter((r) => r.url.includes("/api/settings/wallpapers/upload"));
  assert.equal(uploadReqs.length, 0, "chọn chủ đề Zalo KHÔNG gọi /upload");
  assert.equal(renderCalls, 0, "chọn chủ đề Zalo KHÔNG gọi renderEntryToBlob");

  const postGroup = requests.find((r) => r.url.startsWith("/api/settings/wallpapers?account=u1") && r.method === "POST");
  assert.ok(postGroup);
  assert.equal(postGroup.body.chat, "group|99");
  assert.equal(postGroup.body.both, true);
  assert.equal(postGroup.body.sync_file, undefined);
  assert.equal(postGroup.body.wallpaper.kind, "zalo");
  assert.equal(postGroup.body.wallpaper.id, "622");
  assert.equal(postGroup.body.wallpaper.background_url, "https://res-zalo.zadn.vn/t/622.jpg");
  assert.equal(bodyEl.querySelector("#wp-dlg"), null, "lưu xong đóng hộp");

  // 1-1: bỏ tích #wp-both -> payload không gửi both: true
  requests.length = 0;
  hooks.S.cur = { id: "88", type: "user", name: "Bạn A" };
  await hooks.openWallpaperPicker("chat");
  dlg = bodyEl.querySelector("#wp-dlg");
  bothCb = dlg.querySelector("#wp-both");
  assert.ok(bothCb.parentNode.textContent.includes("Đổi hình nền cho cả hai bên"));
  bothCb.click();
  assert.equal(bothCb.checked, false);
  dlg.querySelector('button[data-theme-id="622"]').click();
  dlg.querySelector("#wp-save").click();
  await flush();

  const post11 = requests.find((r) => r.url.startsWith("/api/settings/wallpapers?account=u1") && r.method === "POST");
  assert.ok(post11);
  assert.equal(post11.body.chat, "user|88");
  assert.equal(post11.body.both, undefined);
  assert.equal(post11.body.wallpaper.kind, "zalo");
});

test("3. Loi + Thu lai & Lam moi o che do Dien thoai", async () => {
  let zaloCalls = 0;
  let shouldFail = true;
  const themes = [
    { id: "625", title: "Biển xanh", background_url: "https://res-zalo.zadn.vn/t/625.jpg", thumb_url: "https://res-zalo.zadn.vn/t/625_s.jpg", action_bar_color: 1073741824 },
  ];
  const { hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/settings/wallpapers/pack")) return { ok: true, files: [] };
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [] };
      if (url.startsWith("/api/settings/wallpapers/zalo")) {
        zaloCalls++;
        if (shouldFail) return { ok: false, error: "khong_tai_duoc_hinh_nen_zalo" };
        return { ok: true, items: themes };
      }
      return {};
    },
  });

  hooks.S.uid = "u2";
  hooks.S.status = { login: true, session_mode: "mobile", uid: "u2" };
  hooks.S.wp = { v: 1, default: null, chats: {} };
  hooks.S.cur = { id: "10", type: "user", name: "An" };

  await hooks.openWallpaperPicker("chat");
  const dlg = bodyEl.querySelector("#wp-dlg");
  const errBox = dlg.querySelector(".wp-zalo-err");
  assert.ok(errBox, "hiện khối lỗi khi tải chủ đề Zalo thất bại");
  assert.match(errBox.textContent, /Không tải được bộ hình nền có sẵn từ máy chủ\./);
  const retryBtn = errBox.querySelector(".wp-zalo-refresh");
  assert.ok(retryBtn && retryBtn.textContent === "Thử lại");

  shouldFail = false;
  retryBtn.click();
  await flush();

  const refreshReq = requests.find((r) => r.url === "/api/settings/wallpapers/zalo?refresh=1&account=u2");
  assert.ok(refreshReq, "bấm Thử lại gọi ?refresh=1");
  assert.ok(dlg.querySelector(".wp-presets.wp-zalo-grid"), "sau khi Thử lại thành công hiện lưới Zalo");
  assert.equal(dlg.querySelector(".wp-zalo-err"), null);

  const refreshBtn = dlg.querySelector(".wp-h-row .wp-zalo-refresh");
  assert.ok(refreshBtn && refreshBtn.textContent === "Làm mới");
  refreshBtn.click();
  await flush();
  assert.equal(zaloCalls, 3, "bấm Làm mới gọi lại API refresh=1");
  dlg.querySelector("#wp-cancel").click();
});

test("4. Che do PC/Web: khong goi /zalo, khong hien #wp-both, giu du 6 tab", async () => {
  const { hooks, bodyEl, requests } = makeTestEnv({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/settings/wallpapers/pack")) return { ok: true, files: ["bg_01.png"] };
      if (url.startsWith("/api/settings/wallpapers/tele")) return { ok: true, items: [] };
      return {};
    },
  });

  hooks.S.uid = "u3";
  hooks.S.status = { login: true, session_mode: "pc", uid: "u3" };
  hooks.S.wp = { v: 1, default: null, chats: {} };
  hooks.S.cur = { id: "55", type: "user", name: "PC User" };

  await hooks.openWallpaperPicker("chat");
  assert.equal(requests.some((r) => r.url.includes("/api/settings/wallpapers/zalo")), false, "PC/Web không gọi endpoint zalo");
  const dlg = bodyEl.querySelector("#wp-dlg");
  assert.equal(dlg.querySelector("#wp-both"), null, "PC/Web không hiện #wp-both");
  assert.deepEqual(
    dlg.querySelectorAll(".wp-tab").map((b) => b.textContent),
    ["Bộ sưu tập", "Màu", "Chuyển màu", "Ảnh của tôi", "Biểu tượng", "Từ APK"]
  );
  assert.equal(dlg.querySelectorAll(".wp-pr").length, 2 + 30 + 16);
  dlg.querySelector("#wp-cancel").click();
});

test("5. Tuong thich nguoc Wallpaper.openPicker khong co zaloThemes", async () => {
  const { ctx, bodyEl } = makeTestEnv();
  const saved = [];
  ctx.Wallpaper.openPicker({
    title: "T",
    current: null,
    imageUrl: (f) => "/img/" + f,
    inheritLabel: "Dùng mặc định",
    mine: [],
    upload: async () => ({ error: "x" }),
    save: async (entry) => { saved.push(entry); return { ok: true }; },
  });

  const dlg = bodyEl.querySelector("#wp-dlg");
  assert.deepEqual(
    dlg.querySelectorAll(".wp-tab").map((b) => b.textContent),
    ["Bộ sưu tập", "Màu", "Chuyển màu", "Ảnh của tôi", "Biểu tượng", "Từ APK"]
  );
  assert.equal(dlg.querySelectorAll(".wp-pr").length, 48);
  assert.equal(dlg.querySelector(".wp-pr.cam").getAttribute("aria-label"), "Chọn ảnh của tôi");
  assert.equal(dlg.querySelector(".wp-pr.none").classList.contains("on"), true);

  dlg.querySelector("#wp-save").click();
  await flush();
  assert.match(dlg.querySelector(".wp-msg").textContent, /chọn một hình nền/);
  assert.equal(saved.length, 0);

  // Có hình nền ban đầu -> bấm ô Không có -> bấm Lưu sẽ lưu null
  dlg.querySelector("#wp-cancel").click();
  ctx.Wallpaper.openPicker({
    title: "T2",
    current: { kind: "color", color: "#ffffff" },
    imageUrl: (f) => "/img/" + f,
    upload: async () => ({ error: "x" }),
    save: async (entry) => { saved.push(entry); return { ok: true }; },
  });
  const dlg2 = bodyEl.querySelector("#wp-dlg");
  dlg2.querySelectorAll(".wp-tab")[0].click();
  dlg2.querySelector(".wp-pr.none").click();
  dlg2.querySelector("#wp-save").click();
  await flush();
  assert.deepEqual(saved, [null]);
});

test("6. CSS 348px @ 18.8px & wide viewports, Safari 15 compatibility", () => {
  assert.match(cssSrc, /\.wp-presets\.wp-zalo-grid\s*\{[^}]*grid-template-columns:\s*repeat\(5,\s*minmax\(0,\s*1fr\)\)/);
  assert.match(cssSrc, /\.wp-head\s*\{[^}]*min-width:\s*0/);
  assert.match(cssSrc, /\.wp-head-title\s*\{[^}]*text-overflow:\s*ellipsis/);
  assert.match(cssSrc, /\.wp-box\s*\{[^}]*max-width:\s*calc\(100vw - 1rem\)/);
  assert.match(cssSrc, /\.wp-both\s*\{[^}]*align-items:\s*flex-start/);
  assert.match(cssSrc, /@media\s*\(max-width:\s*420px\)\s*\{[^}]*\.wp-presets\s*\{\s*grid-template-columns:\s*repeat\(3,\s*1fr\)/);

  const wpCssStart = cssSrc.indexOf("/* ---- Hình nền khung chat theo hội thoại");
  const wpCssEnd = cssSrc.indexOf("/* ---- Bảng emoji + thanh cảm xúc");
  assert.ok(wpCssStart >= 0 && wpCssEnd > wpCssStart);
  const wpCss = cssSrc.slice(wpCssStart, wpCssEnd);
  assert.equal(wpCss.includes(":has("), false, "không dùng :has() để tương thích Safari 15");
  assert.equal(wpCss.includes("word-break: break-all"), false, "không dùng word-break: break-all");
});
