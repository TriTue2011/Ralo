"use strict";

const test = require("node:test");
// Như APK: chọn nền xong bảng nền đóng lại ⇒ muốn chọn tiếp phải bấm «Aa» mở lại.
function moNen(page) {
  if (!page.querySelector(".tn-bg-tile") && !page.querySelector(".tn-typo-none")) { const aa = page.querySelector(".tn-aa"); if (aa) aa.click(); }
  return page;
}
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const indexHtml = fs.readFileSync(path.join(ROOT, "static/zalo/index.html"), "utf8");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const timelineJs = fs.readFileSync(path.join(ROOT, "static/zalo/timeline.js"), "utf8");

function createTimelineDomAndVm({ fetchHandler, confirmResult = true, withAppJs = true } = {}) {
  const byId = new Map();
  const railButtons = [];
  const panes = [];
  const apiCalls = [];
  const formCalls = [];
  const toasts = [];
  const confirms = [];
  const sseSources = [];

  function matchSel(el, sel) {
    if (!el || el.nodeType !== 1) return false;
    if (sel.startsWith("#")) return el.id === sel.slice(1);
    if (sel.startsWith(".")) return el.classList.contains(sel.slice(1));
    return el.tagName === sel.toUpperCase();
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
      value: "",
      checked: false,
      disabled: false,
      files: [],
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
        if (k === "disabled") el.disabled = true;
        if (k === "checked") el.checked = true;
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "disabled") el.disabled = false;
        if (k === "checked") el.checked = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        for (const fn of [...(listeners[e.type] || [])]) fn.call(el, e);
      },
      click() {
        el.dispatchEvent({ type: "click", target: el, preventDefault() {}, stopPropagation() {} });
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            for (const sub of c.children) {
              sub.parentElement = el;
              sub.parentNode = el;
              if (sub.id) byId.set(sub.id, sub);
              children.push(sub);
            }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            if (c.id) byId.set(c.id, c);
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
          if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            if (c.id) byId.set(c.id, c);
            children.unshift(c);
          } else {
            children.unshift({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) {
        children.length = 0;
        el.append(...cs);
      },
      replaceWith(next) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          next.parentNode = p;
          next.parentElement = p;
          p.children[idx] = next;
          if (next.id) byId.set(next.id, next);
        }
      },
      remove() {
        if (el.id && byId.get(el.id) === el) byId.delete(el.id);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
      },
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
    return el;
  }

  const headEl = makeEl("", "head");
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");
  rootEl.append(headEl, bodyEl);

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "dot-timeline", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page",
    "pane-calls", "calls-sub", "calls-page",
    "pane-feed", "feed-sub", "btn-feed-refresh", "feed-page",
    "pane-timeline", "timeline-sub", "btn-timeline-refresh", "timeline-page",
    "pane-notifications", "notif-page", "notif-sub",
    "pane-watch", "watch-sub", "watch-page",
    "pane-services", "svc-sub", "svc-page",
    "pane-cloud", "cloud-sub", "cloud-page",
    "pane-settings", "set-page",
    "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const el = makeEl(id);
    if (id.startsWith("pane-")) {
      el.classList.add("pane");
      panes.push(el);
    }
    bodyEl.append(el);
  }
  const qrTimelineBox = makeEl("qr-timeline-box");
  const qrOpenTimelineBtn = makeEl("qr-mobile", "button");
  qrOpenTimelineBtn.dataset.client = "mobile";
  qrTimelineBox.append(qrOpenTimelineBtn);
  byId.get("qr-choose").append(qrTimelineBox);

  const rail = byId.get("rail");
  for (const spec of [
    { tab: "chats", icon: "chat" },
    { tab: "contacts", icon: "contact" },
    { tab: "calls", icon: "phone" },
    { tab: "feed", icon: "feed" },
    { tab: "timeline", icon: "timeline" },
    { tab: "watch", icon: "eye" },
    { tab: "services", icon: "grid" },
    { tab: "cloud", icon: "cloud_folder" },
    { id: "btn-cog", icon: "cog" },
  ]) {
    const btn = spec.id ? byId.get(spec.id) : makeEl("", "button");
    btn.classList.add("rail-btn");
    if (spec.tab) btn.setAttribute("data-tab", spec.tab);
    const span = makeEl("", "span");
    span.setAttribute("data-i", spec.icon);
    btn.append(span);
    if (spec.tab) railButtons.push(btn);
    rail.append(btn);
  }

  class MockFormData {
    constructor() { this.fields = []; }
    append(k, v, name) { this.fields.push([k, v, name]); }
  }

  class MockEventSource {
    constructor(url) {
      this.url = url;
      this.handlers = {};
      this.closed = false;
      this.stopped = false;
      this.started = false;
      sseSources.push(this);
    }
    addEventListener(type, fn) {
      (this.handlers[type] = this.handlers[type] || []).push(fn);
    }
    emit(type, data) {
      if (this.closed || this.stopped) return;
      const ev = { type, data: typeof data === "string" ? data : JSON.stringify(data) };
      for (const fn of this.handlers[type] || []) fn(ev);
    }
    close() { this.closed = true; }
  }

  let appHooks = null;
  const storage = {};
  const docListeners = {};
  let nextIntervalId = 1;
  const activeIntervals = new Map();
  const intervals = [];
  const ctx = {
    window: null,
    self: null,
    document: {
      documentElement: rootEl,
      head: headEl,
      body: bodyEl,
      hidden: false,
      activeElement: bodyEl,
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createDocumentFragment: () => makeEl("", "#fragment"),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return makeEl("", "div");
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return bodyEl.querySelector(sel);
      },
      querySelectorAll(sel) {
        if (sel === "#qr [data-client]") return [byId.get("qr-mobile")];
        if (sel === ".pane") return panes;
        if (sel === ".rail-btn[data-tab]") return railButtons;
        if (sel === "[data-i]") return [];
        return bodyEl.querySelectorAll(sel);
      },
      addEventListener(t, fn) { (docListeners[t] = docListeners[t] || []).push(fn); },
      removeEventListener(t, fn) { docListeners[t] = (docListeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        for (const fn of [...(docListeners[e.type] || [])]) fn.call(ctx.document, e);
      },
    },
    location: { pathname: "/", hash: "", href: "http://localhost/" },
    history: { replaceState() {} },
    localStorage: {
      getItem: (k) => (Object.prototype.hasOwnProperty.call(storage, k) ? storage[k] : null),
      setItem: (k, v) => { storage[k] = String(v); },
    },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: MockFormData,
    EventSource: MockEventSource,
    URL,
    fetch: async (url, opts = {}) => {
      const method = opts.method || "GET";
      const body = opts.body && typeof opts.body === "string" ? JSON.parse(opts.body) : opts.body;
      if (opts.body instanceof MockFormData) formCalls.push({ url, fields: opts.body.fields });
      apiCalls.push({ url, method, body });
      let data = fetchHandler ? await fetchHandler(url, method, body, opts) : undefined;
      if (data === undefined) {
        if (url.startsWith("/api/app/status")) data = { logged_in: true, desktop: "macos" };
        else if (url.startsWith("/api/status")) data = { login: false, uid: "1001", session_mode: "mobile" };
        else data = {};
      }
      return {
        ok: !(data && data._status >= 400),
        status: (data && data._status) || 200,
        json: async () => data,
      };
    },
    confirm: () => {
      confirms.push("window.confirm");
      return Boolean(confirmResult);
    },
    setTimeout,
    clearTimeout,
    setInterval: (fn, ms) => {
      const id = nextIntervalId++;
      const entry = { id, fn, ms, cleared: false };
      activeIntervals.set(id, entry);
      intervals.push(entry);
      return id;
    },
    clearInterval(id) {
      const entry = activeIntervals.get(id);
      if (entry) entry.cleared = true;
      activeIntervals.delete(id);
    },
    addEventListener() {},
    removeEventListener() {},
    __ZALO_TEST_HOOK__(hooks) { appHooks = hooks; },
    ZaloSse: {
      createSseRecovery(cfg) {
        const es = new MockEventSource(cfg.url);
        for (const [k, fn] of Object.entries(cfg.listeners || {})) es.addEventListener(k, fn);
        es.triggerOpen = (reconnected = false) => { if (typeof cfg.onOpen === "function") cfg.onOpen(reconnected); };
        es.triggerRecover = () => { if (typeof cfg.onRecover === "function") cfg.onRecover(); };
        return {
          start() { es.started = true; },
          stop() { es.stopped = true; es.close(); },
        };
      },
      bindResumeEvents() {},
      catchUpThread: async () => {},
    },
    console, Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8"), ctx);
  vm.runInContext(timelineJs, ctx, { filename: "static/zalo/timeline.js" });
  if (withAppJs) {
    vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });
    if (appHooks && appHooks.S) {
      appHooks.S.uid = "1001";
      appHooks.S.desktop = "macos";
      appHooks.S.status = { login: false, session_mode: "mobile", uid: "1001" };
    }
  }
  return { ctx, appHooks, byId, panes, railButtons, apiCalls, formCalls, toasts, confirms, sseSources, makeEl, activeIntervals, intervals, docListeners };
}

test("HTML & CSS: giữ nguyên #pane-feed, thêm tab Tường nhà (#pane-timeline), nạp timeline.js và không dùng CSS :has()", () => {
  // Bảo toàn tab Thay đổi hồ sơ cũ
  assert.match(indexHtml, /data-tab="feed"[^>]*>[\s\S]*Thay đổi hồ sơ/);
  assert.match(indexHtml, /<div class="pane" id="pane-feed">/);

  // Điều hướng 5 tab như Zalo (13/12): Khám phá rồi Nhật ký (Tường nhà) rồi Cá nhân
  assert.match(
    indexHtml,
    /data-tab="discover"[\s\S]*?<\/button>\s*<button[^>]*data-tab="timeline"[^>]*>[\s\S]*?Nhật ký[\s\S]*?id="dot-timeline"[\s\S]*?<\/button>\s*<button[^>]*data-tab="settings"[^>]*>[\s\S]*?Cá nhân/
  );
  assert.match(indexHtml, /<div class="pane" id="pane-timeline">[\s\S]*id="timeline-sub"[\s\S]*id="btn-timeline-refresh"[\s\S]*id="timeline-page"/);
  assert.match(indexHtml, /<script src="\/ui\/timeline\.js" defer><\/script>\s*<script src="\/ui\/app\.js" defer><\/script>/);

  // CSS wide tab & Safari 15
  assert.match(appCss, /\.app\[data-tab="feed"\],\s*\.app\[data-tab="timeline"\]/);
  assert.match(appCss, /\.app\[data-tab="feed"\]\s+\.listcol,\s*\.app\[data-tab="timeline"\]\s+\.listcol/);
  assert.match(appCss, /html\[data-bp="phone"\]\s+\.app,\s*html\[data-bp="phone"\]\s+\.app\[data-tab="feed"\],\s*html\[data-bp="phone"\]\s+\.app\[data-tab="timeline"\]/);
  assert.match(appCss, /\.tl-warn\s*\{/);
  assert.match(appCss, /\.tl-card\s*\{/);
  const tlCssSlice = appCss.slice(appCss.indexOf("/* ---- Tường nhà"));
  assert.equal(/:has\(/.test(tlCssSlice), false, "CSS Tường nhà mới không được dùng :has() (không tương thích Safari 15)");
  assert.equal(/\(\?<[=!]/.test(timelineJs), false, "timeline.js không được dùng regex lookbehind");
  assert.equal(/\.innerHTML\s*=/.test(timelineJs), false, "timeline.js không được gán innerHTML");
  assert.equal(/window\.(confirm|prompt)\b/.test(timelineJs), false, "timeline.js không được gọi window.confirm/prompt");
});

test("app.js tích hợp RaloTimeline: ICONS.timeline, WIDE, setTab('timeline'), SSE mobile_notification, reset khi đổi tài khoản", async () => {
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      return undefined;
    },
  });
  const { appHooks, byId, sseSources } = vmEnv;
  assert.ok(appHooks.ICONS.timeline.includes('class="duo"'));
  assert.ok(appHooks.ICONS.timeline_fill.includes('class="fill"'));
  assert.ok(appHooks.RaloTimeline, "RaloTimeline được gắn vào __ZALO_TEST_HOOK__");

  appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(byId.get("app").dataset.tab, "timeline");
  assert.equal(byId.get("pane-timeline").classList.contains("on"), true);
  assert.ok(byId.get("timeline-page").querySelector(".tl-warn"), "vào tab timeline chưa đăng nhập phải hiện màn hình đăng nhập");

  // SSE mobile_notification đẩy thẳng vào strip
  appHooks.connectSse();
  assert.ok(sseSources.length >= 1);
  sseSources[0].emit("mobile_notification", {
    type: "mobile_notification",
    data: { id: "n1", feed_id: "99", actor_name: "Bạn A", message: "đã thích bài viết của bạn" },
  });
  assert.equal(appHooks.RaloTimeline.getState().notifications.length, 1);

  // Đổi tài khoản qua boot() phải reset timeline state
  appHooks.RaloTimeline.getState().riskAck = true;
  await vmEnv.ctx.fetch("/api/status"); // smoke
  const oldUid = appHooks.S.uid;
  assert.equal(oldUid, "1001");
  // Simulate boot() seeing new uid
  const bootVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "2002" };
      return {};
    },
  });
  bootVm.appHooks.RaloTimeline.getState().riskAck = true;
  await bootVm.appHooks.boot();
  assert.equal(bootVm.appHooks.RaloTimeline.getState().riskAck, false);
});

test("Login điện thoại: cảnh báo nguyên văn, checkbox khoá nút gửi, luồng OTP, và lọc URL xác minh bảo mật https:", async () => {
  let step = "logged_out";
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url, method, body) => {
      if (url.startsWith("/api/mobile/status")) {
        return step === "authed"
          ? { logged_in: true, connected: true, uid: 1001, uid_masked: "10***01", display_name: "Tester" }
          : { logged_in: false, connected: false };
      }
      if (url.startsWith("/api/mobile/login")) {
        assert.equal(method, "POST");
        if (body.phone === "0900000001") {
          return {
            status: "otp_required",
            otp_length: 6,
            sms_content_hint: "Soạn tin theo hướng dẫn trong ứng dụng",
          };
        }
        if (body.phone === "0900000002") {
          return { status: "secure_verification", secure_url: "javascript:alert(1)" };
        }
        if (body.phone === "0900000003") {
          return { status: "secure_verification", secure_url: "https://id.zalo.me/verify?k=1" };
        }
        return { status: "rejected", error_message: "Sai mật khẩu" };
      }
      if (url.startsWith("/api/mobile/otp/request")) {
        return { sent: true, method: body.method, delivery_message: "Đã gửi OTP qua " + body.method };
      }
      if (url.startsWith("/api/mobile/otp/verify")) {
        step = "authed";
        return { status: "authenticated", session: { uid: 1001 } };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });

  const { appHooks, byId, apiCalls } = vmEnv;
  appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 20));

  const page = byId.get("timeline-page");
  const warn = page.querySelector(".tl-warn");
  assert.ok(warn);
  assert.ok(
    warn.textContent.includes("Sẽ ĐĂNG XUẤT ứng dụng trên điện thoại VÀ phiên Web/PC của Ralo cùng tài khoản. Chỉ dùng tài khoản không cần dùng trên điện thoại."),
    "phải hiển thị nguyên văn cảnh báo rủi ro đăng nhập điện thoại"
  );

  // Nút đăng nhập bị khoá cho tới khi tick checkbox rủi ro
  const submitBtn = byId.get("tl-login-submit");
  const riskBox = byId.get("tl-risk-ack");
  assert.equal(submitBtn.disabled, true);
  riskBox.checked = true;
  riskBox.dispatchEvent({ type: "change", target: riskBox });
  assert.equal(submitBtn.disabled, false);

  // Test rejected URL javascript: -> không render thẻ <a>
  byId.get("tl-phone").value = "0900000002";
  byId.get("tl-phone").dispatchEvent({ type: "input", target: byId.get("tl-phone") });
  byId.get("tl-password").value = "secret-pass";
  byId.get("tl-password").dispatchEvent({ type: "input", target: byId.get("tl-password") });
  page.querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(byId.get("tl-secure-link"), undefined);
  assert.ok(page.textContent.includes("không phải HTTPS"));

  // Test valid https: URL -> render <a target="_blank" rel="noopener noreferrer">
  appHooks.RaloTimeline.getState().loginStep = "password";
  appHooks.RaloTimeline.getState().riskAck = true;
  await appHooks.RaloTimeline.render(false);
  byId.get("tl-phone").value = "0900000003";
  byId.get("tl-phone").dispatchEvent({ type: "input", target: byId.get("tl-phone") });
  byId.get("tl-password").value = "secret-pass";
  byId.get("tl-password").dispatchEvent({ type: "input", target: byId.get("tl-password") });
  page.querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 20));
  const secLink = byId.get("tl-secure-link");
  assert.ok(secLink);
  assert.equal(secLink.getAttribute("href"), "https://id.zalo.me/verify?k=1");
  assert.equal(secLink.getAttribute("target"), "_blank");
  assert.equal(secLink.getAttribute("rel"), "noopener noreferrer");

  // Test OTP flow
  appHooks.RaloTimeline.getState().loginStep = "password";
  appHooks.RaloTimeline.getState().riskAck = true;
  await appHooks.RaloTimeline.render(false);
  byId.get("tl-phone").value = "0900000001";
  byId.get("tl-phone").dispatchEvent({ type: "input", target: byId.get("tl-phone") });
  byId.get("tl-password").value = "secret-pass";
  byId.get("tl-password").dispatchEvent({ type: "input", target: byId.get("tl-password") });
  page.querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(byId.get("tl-otp-hint"));
  assert.ok(byId.get("tl-otp-hint").textContent.includes("Soạn tin"));

  const smsBtn = page.querySelectorAll("button").find((b) => b.dataset.otpMethod === "sms");
  smsBtn.click();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(apiCalls.some((c) => c.url.includes("/api/mobile/otp/request") && c.body.method === "sms"));

  byId.get("tl-otp-code").value = "123456";
  byId.get("tl-otp-code").dispatchEvent({ type: "input", target: byId.get("tl-otp-code") });
  page.querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 30));
  assert.equal(appHooks.RaloTimeline.getState().status.logged_in, true);
  assert.ok(byId.get("tl-compose-privacy"));
  assert.equal(byId.get("tl-compose-privacy").value, "only_me", "quyền riêng tư đăng bài phải mặc định là only_me");
});

test("Tường nhà đã đăng nhập: render đủ loại bài, proxy ảnh, chống XSS, react, bình luận, xoá bài và tải thêm", async () => {
  let feedCalls = 0;
  let postsPage1 = [
    {
      fid: 101,
      ftype: 0,
      author_uid: 1001,
      author_name: "Tài khoản thử <img src=x onerror=alert(1)>",
      author_avatar_url: "https://cdn.example.com/av1.jpg",
      created_at_ms: 1733450000000,
      privacy: "only_me",
      caption: "Bài chữ <script>alert(1)</script>",
      photos: [],
      like_count: 1,
      comment_count: 1,
      is_liked: false,
    },
    {
      fid: 102,
      ftype: 3,
      author_uid: 2002,
      author_name: "Bạn bè A",
      author_avatar_url: "javascript:alert(1)",
      created_at_ms: 1733451000000,
      privacy: "friends",
      caption: "Album ảnh",
      photos: [
        { url: "https://cdn.example.com/p1.jpg" },
        { url: "https://cdn.example.com/p2.jpg" },
        { url: "data:image/svg+xml,<svg onload=alert(1)>" },
      ],
      like_count: 3,
      comment_count: 0,
      is_liked: true,
    },
    {
      fid: 103,
      ftype: 7,
      author_uid: 2002,
      author_name: "Bạn bè A",
      created_at_ms: 1733452000000,
      caption: "Xem tin này",
      link_preview: {
        url: "https://example.org/news",
        title: "Tiêu đề link",
        desc: "Mô tả",
        thumb: "https://cdn.example.com/thumb.jpg",
      },
      like_count: 0,
      comment_count: 0,
      is_liked: false,
    },
    {
      fid: 104,
      ftype: 17,
      author_uid: 2002,
      author_name: "Bạn bè A",
      created_at_ms: 1733453000000,
      caption: "Video clip",
      has_video: true,
      like_count: 0,
      comment_count: 0,
      is_liked: false,
    },
    {
      fid: 105,
      ftype: 0,
      author_uid: 2002,
      author_name: "Bạn bè A",
      created_at_ms: 1733454000000,
      caption: "Typofeed màu",
      typofeed: true,
      bg_color: -14575885, // 0xFF2196F3
      text_color: -1,
      like_count: 0,
      comment_count: 0,
      is_liked: false,
    },
  ];

  let commentsList = [
    { id: 1, author_uid: 2002, author_name: "Bạn bè A", text: "Bình luận <b>XSS</b>", created_at_ms: 1733450100000 },
  ];

  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url, method, body) => {
      if (url.startsWith("/api/mobile/status")) {
        return { logged_in: true, connected: true, uid: 1001, uid_masked: "10***01", display_name: "Tôi" };
      }
      if (url.startsWith("/api/timeline/notifications")) {
        return { notifications: [{ id: "n1", feed_id: 101, actor_name: "Bạn bè A", message: "đã bình luận" }] };
      }
      if (url.startsWith("/api/timeline/feed")) {
        feedCalls++;
        if (url.includes("cursor=page2")) {
          return {
            posts: [{ fid: 106, ftype: 0, author_uid: 2002, author_name: "Bạn bè B", caption: "Trang 2", like_count: 0, comment_count: 0 }],
            next_cursor: null,
          };
        }
        return { posts: postsPage1, next_cursor: "page2" };
      }
      if (url.startsWith("/api/timeline/post/101/reactions")) {
        return { users: [{ uid: 2002, display_name: "Bạn bè A" }] };
      }
      if (url.startsWith("/api/timeline/post/101/react")) {
        return { ok: true, like_count: (body && body.new_reaction_id > 0) ? 2 : 1 };
      }
      if (url.startsWith("/api/timeline/post/101/comments")) {
        return { comments: commentsList, has_more: false };
      }
      if (url.startsWith("/api/timeline/post/101/comment")) {
        commentsList = commentsList.concat([{ id: 2, author_uid: 1001, author_name: "Tôi", text: body.text, created_at_ms: 1733450200000 }]);
        return { ok: true };
      }
      if (url.startsWith("/api/timeline/post/101/delete")) {
        return { ok: true };
      }
      if (url.startsWith("/api/timeline/post")) {
        return { ok: true, fid: 200 };
      }
      if (url.startsWith("/api/mobile/logout")) {
        return { ok: true };
      }
      return undefined;
    },
  });

  const { appHooks, byId, apiCalls, formCalls } = vmEnv;
  appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 30));

  const page = byId.get("timeline-page");
  // Kiểm tra mọi <img> đều qua proxy /api/timeline/image?url=... và có no-referrer + account=1001
  const imgs = page.querySelectorAll("img");
  assert.ok(imgs.length >= 4);
  for (const img of imgs) {
    const src = img.getAttribute("src") || "";
    assert.ok(src.startsWith("/api/timeline/image?url="), "mọi ảnh phải qua proxy: " + src);
    assert.ok(src.includes("account=1001"), "ảnh phải gắn ?account=1001: " + src);
    assert.equal(img.getAttribute("referrerpolicy"), "no-referrer");
    assert.equal(img.getAttribute("loading"), "lazy");
  }

  // Chống XSS: không chèn innerHTML, chỉ textContent
  const cards = page.querySelectorAll(".tl-card");
  assert.equal(cards.length, 5);
  assert.equal(cards[0].querySelector(".tl-caption").textContent, "Bài chữ <script>alert(1)</script>");
  assert.equal(cards[0].querySelector(".tl-author-name").textContent, "Tài khoản thử <img src=x onerror=alert(1)>");
  assert.equal(cards[0].innerHTML || "", "");

  // Typofeed ARGB -> rgba(...)
  const typo = cards[4].querySelector(".tl-typofeed");
  assert.ok(typo);
  assert.match(typo.style.cssText, /background:rgba\(33, 150, 243, 1\)/);
  // text_color -1 = ARGB 0xFFFFFFFF ⇒ chữ trắng (trước đây rơi về màu tối, khó đọc trên nền đậm).
  assert.match(typo.style.cssText, /color:(#ffffff|rgb\(255, 255, 255\))/);

  // Chỉ bài của mình (author_uid === 1001) mới có nút Xoá
  assert.ok(cards[0].querySelector(".tl-delete-btn"));
  assert.equal(cards[1].querySelector(".tl-delete-btn"), null);

  // Thích bài 101
  cards[0].querySelector(".tl-react-btn").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(apiCalls.some((c) => c.url.includes("/api/timeline/post/101/react") && c.body && c.body.new_reaction_id === 1 && c.body.react_context === 0));

  // Mở modal bình luận, kiểm tra người đã thích + gửi bình luận mới
  page.querySelectorAll(".tl-card")[0].querySelector(".tl-comment-btn").click();
  await new Promise((r) => setTimeout(r, 25));
  const modal = byId.get("tl-modal");
  assert.ok(modal);
  assert.equal(modal.querySelector(".tl-modal-title").textContent, "Bình luận");
  assert.ok(byId.get("tl-modal-comments").textContent.includes("Bình luận <b>XSS</b>"));
  byId.get("tl-comment-in").value = "Bình luận mới";
  byId.get("tl-comment-in").dispatchEvent({ type: "input", target: byId.get("tl-comment-in") });
  modal.querySelector(".tl-comment-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(apiCalls.some((c) => c.url.includes("/api/timeline/post/101/comment?") && c.body && c.body.text === "Bình luận mới"));
  assert.ok(byId.get("tl-modal-comments").textContent.includes("Bình luận mới"));
  byId.get("tl-modal-close").click();
  assert.equal(byId.get("tl-modal"), undefined);

  // Đăng bài chữ mặc định only_me
  byId.get("tl-compose-text").value = "Bài mới";
  byId.get("tl-compose-text").dispatchEvent({ type: "input", target: byId.get("tl-compose-text") });
  page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(apiCalls.some((c) => c.url.includes("/api/timeline/post?") && c.body && c.body.text === "Bài mới" && c.body.privacy === "only_me"));

  // Đăng bài kèm ảnh -> FormData tới /api/timeline/post
  const fileIn = byId.get("tl-compose-file");
  fileIn.files = [{ name: "anh.jpg", type: "image/jpeg" }];
  fileIn.dispatchEvent({ type: "change", target: fileIn });
  byId.get("tl-compose-text").value = "Ảnh mới";
  byId.get("tl-compose-text").dispatchEvent({ type: "input", target: byId.get("tl-compose-text") });
  page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(formCalls.some((c) => c.url.includes("/api/timeline/post") && c.fields.some(([k, v]) => k === "privacy" && v === "only_me")));

  // Tải thêm (cursor=page2)
  byId.get("tl-load-more").click();
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(page.querySelectorAll(".tl-card").length, 6);
  assert.ok(feedCalls >= 2);

  // Xoá bài viết của mình (qua uiConfirm)
  page.querySelectorAll(".tl-card")[0].querySelector(".tl-delete-btn").click();
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(byId.get("ui-modal-dlg"), "phải mở hộp thoại xác nhận uiConfirm khi xoá bài");
  byId.get("ui-modal-dlg").querySelector(".primary").click();
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(apiCalls.some((c) => c.url.includes("/api/timeline/post/101/delete")));
  assert.equal(page.querySelectorAll(".tl-card").length, 5);

  // SSE mobile_notification đẩy thông báo trực tiếp
  appHooks.RaloTimeline.onSseNotification({
    type: "mobile_notification",
    data: { id: "n2", feed_id: 102, actor_name: "Bạn C", message: "vừa thích ảnh của bạn" },
  });
  assert.ok(byId.get("tl-notif-strip").textContent.includes("Bạn C"));

  // Đăng xuất điện thoại (qua uiConfirm)
  byId.get("tl-logout-btn").click();
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(byId.get("ui-modal-dlg"), "phải mở hộp thoại xác nhận uiConfirm khi đăng xuất điện thoại");
  byId.get("ui-modal-dlg").querySelector(".primary").click();
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(apiCalls.some((c) => c.url.includes("/api/mobile/logout")));
  assert.equal(appHooks.RaloTimeline.getState().status.logged_in, false);
});

test("boot() mở chat khi Điện thoại đã đăng nhập, QR vẫn có nút Tường nhà", async () => {
  // Case 1: Web/PC logged out, mobile logged in -> auto open timeline, hide #qr, no /api/conversations
  const mobileOnlyVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "1001", session_mode: "mobile" };
      if (url.startsWith("/api/mobile/status")) {
        return { logged_in: true, connected: true, uid: 1001, display_name: "Tester" };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) {
        return {
          posts: [{ fid: 501, ftype: 0, author_uid: 1001, author_name: "Tester", caption: "Bài mobile-only" }],
          next_cursor: null,
        };
      }
      return undefined;
    },
  });
  await mobileOnlyVm.appHooks.boot();
  await new Promise((r) => setTimeout(r, 30));
  assert.equal(mobileOnlyVm.byId.get("qr").hidden, true);
  assert.equal(mobileOnlyVm.appHooks.S.tab, "chats");

  assert.equal(
    mobileOnlyVm.apiCalls.some((c) => c.url.startsWith("/api/conversations")),
    true,
    "mobile-only đã đăng nhập tải hội thoại từ kho chung"
  );

  // Case 2: Both Web/PC and mobile logged out -> show #qr and #qr-mobile inside #qr-choose, clicking enters timeline
  const loggedOutVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "", session_mode: "pc" };
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      return undefined;
    },
  });
  await loggedOutVm.appHooks.boot();
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(loggedOutVm.byId.get("qr").hidden, false);
  const qrChoose = loggedOutVm.byId.get("qr-choose");
  const openTlBtn = qrChoose.querySelector("#qr-mobile");
  assert.ok(openTlBtn, "phải có #qr-mobile bên trong #qr-choose");
  openTlBtn.click();
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(loggedOutVm.byId.get("qr").hidden, false);
  assert.ok(loggedOutVm.byId.get("qr-mobile-form").querySelector(".tl-warn"));
});

test("Issue 11: /api/mobile/otp/request trả về error_code 2048 + secure_url chuyển sang bước xác minh bảo mật", async () => {
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      if (url.startsWith("/api/mobile/login")) {
        return { status: "otp_required", otp_length: 6, sms_content_hint: "Nhập OTP" };
      }
      if (url.startsWith("/api/mobile/otp/request")) {
        return {
          sent: false,
          method: "sms",
          error_code: 2048,
          error_message: "Cần xác minh",
          secure_url: "https://verify.zalo.me/otp-2048",
        };
      }
      return undefined;
    },
  });
  const { appHooks, byId } = vmEnv;
  appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 20));
  const riskBox = byId.get("tl-risk-ack");
  riskBox.checked = true;
  riskBox.dispatchEvent({ type: "change", target: riskBox });
  byId.get("tl-phone").value = "0900000011";
  byId.get("tl-phone").dispatchEvent({ type: "input", target: byId.get("tl-phone") });
  byId.get("tl-password").value = "pw";
  byId.get("tl-password").dispatchEvent({ type: "input", target: byId.get("tl-password") });
  const page = byId.get("timeline-page");
  page.querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(appHooks.RaloTimeline.getState().loginStep, "otp");
  assert.ok(page.querySelector("#tl-otp-code"));

  const smsBtn = page.querySelectorAll("button").find((b) => b.dataset.otpMethod === "sms");
  smsBtn.click();
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(appHooks.RaloTimeline.getState().loginStep, "secure_verification");
  assert.equal(page.querySelector("#tl-otp-code"), null);
  const secLink = page.querySelector("#tl-secure-link");
  assert.ok(secLink);
  assert.equal(secLink.getAttribute("href"), "https://verify.zalo.me/otp-2048");
  assert.equal(secLink.getAttribute("target"), "_blank");
  assert.equal(secLink.getAttribute("rel"), "noopener noreferrer");
});

test("Helpers & edges: argbToCss, safeExternalHttpsUrl, rejected login, notification click & tải thêm bình luận", async () => {
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      if (url.startsWith("/api/mobile/login")) return { status: "rejected", error_message: "Tài khoản bị từ chối thử nghiệm" };
      if (url.startsWith("/api/timeline/post/303/reactions")) return { users: [] };
      if (url.startsWith("/api/timeline/post/303/comments")) {
        if (url.includes("cursor=c2")) return { comments: [{ id: 2, author_name: "C2", text: "Cũ hơn" }], has_more: false };
        return { comments: [{ id: 1, author_name: "C1", text: "Mới nhất" }], next_cursor: "c2", has_more: true };
      }
      if (url.startsWith("/api/timeline/post/303")) {
        return { fid: 303, author_name: "Tác giả gốc", caption: "Nội dung thật của bài 303", created_at_ms: 1700000000000 };
      }
      if (url.startsWith("/api/timeline/post/404/reactions")) return { users: [] };
      if (url.startsWith("/api/timeline/post/404/comments")) return { comments: [], has_more: false };
      if (url.startsWith("/api/timeline/post/404")) return { error: "khong_tim_thay_bai_viet" };
      return undefined;
    },
  });
  const tl = vmEnv.appHooks.RaloTimeline;
  assert.equal(tl.argbToCss(-1), "");
  assert.equal(tl.argbToCss(0), "");
  assert.equal(tl.argbToCss("#ff3366"), "#ff3366");
  assert.equal(tl.argbToCss(-16777216), "rgba(0, 0, 0, 1)");
  assert.equal(tl.safeExternalHttpsUrl("http://insecure.example/a"), "");
  assert.equal(tl.safeExternalHttpsUrl("javascript:alert(1)"), "");
  assert.equal(tl.safeExternalHttpsUrl("https://id.zalo.me/ok"), "https://id.zalo.me/ok");

  vmEnv.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 20));
  const riskBox = vmEnv.byId.get("tl-risk-ack");
  riskBox.checked = true;
  riskBox.dispatchEvent({ type: "change", target: riskBox });
  vmEnv.byId.get("tl-phone").value = "0900000099";
  vmEnv.byId.get("tl-phone").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-phone") });
  vmEnv.byId.get("tl-password").value = "pw";
  vmEnv.byId.get("tl-password").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-password") });
  vmEnv.byId.get("timeline-page").querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(vmEnv.byId.get("tl-login-err"));
  assert.ok(vmEnv.byId.get("tl-login-err").textContent.includes("Tài khoản bị từ chối thử nghiệm"));

  // Bấm vào thông báo bài chưa tải (303) phải fetch chi tiết bài viết thay vì giả mạo người tương tác làm tác giả
  tl.getState().status = { logged_in: true, connected: true, uid: 1001, display_name: "Tester" };
  tl.getState().statusLoaded = true;
  tl.getState().feedLoaded = true;
  await tl.render(false);
  tl.onSseNotification({ id: "n303", feed_id: 303, actor_name: "Bạn D", message: "đã bình luận" });
  const notifBtn = vmEnv.byId.get("tl-notif-strip").querySelector(".tl-notif-item");
  assert.ok(notifBtn);
  notifBtn.click();
  await new Promise((r) => setTimeout(r, 30));
  assert.ok(vmEnv.apiCalls.some((c) => c.url === "/api/timeline/post/303" || c.url.startsWith("/api/timeline/post/303?")));
  const modal = vmEnv.byId.get("tl-modal");
  assert.ok(modal);
  assert.equal(modal.querySelector(".tl-modal-title").textContent, "Bình luận");
  assert.ok(modal.querySelector(".tl-caption").textContent.includes("Nội dung thật của bài 303"));
  assert.equal(modal.querySelector(".tl-modal-title").textContent.includes("Bài viết của Bạn D"), false);
  assert.equal(modal.querySelector(".tl-modal-post").textContent.includes("đã bình luận"), false);
  assert.ok(vmEnv.byId.get("tl-modal-comments").textContent.includes("Mới nhất"));
  vmEnv.byId.get("tl-comments-more").click();
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(vmEnv.byId.get("tl-modal-comments").textContent.includes("Cũ hơn"));
  vmEnv.byId.get("tl-modal-close").click();

  // Trường hợp lỗi tải chi tiết bài viết (404) hiện thông báo lỗi, không giả mạo người tương tác làm tác giả
  tl.onSseNotification({ id: "n404", feed_id: 404, actor_name: "Bạn E", message: "đã thích" });
  const notif404 = vmEnv.byId.get("tl-notif-strip").querySelector(".tl-notif-item");
  notif404.click();
  await new Promise((r) => setTimeout(r, 30));
  const errModal = vmEnv.byId.get("tl-modal");
  assert.ok(errModal);
  assert.equal(errModal.querySelector(".tl-modal-title").textContent, "Bình luận");
  assert.ok(errModal.querySelector(".tl-modal-post").textContent.includes("Chưa thực hiện được thao tác"));
  assert.equal(errModal.querySelector(".tl-modal-title").textContent.includes("Bạn E"), false);
});

test("SSE onOpen/onRecover chỉ bỏ qua loadConversations khi biết chắc không có phiên web", async () => {
  // Subcase A: S.status là null/chưa gán -> phải gọi loadConversations ở onOpen(false) và onRecover(), không gọi lại ở onOpen(true)
  const unsetVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { error: "not_loaded" };
      if (url.startsWith("/api/conversations")) return { threads: [] };
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 25));
  unsetVm.appHooks.S.status = null;
  assert.equal(unsetVm.appHooks.S.status, null);
  unsetVm.apiCalls.length = 0;
  unsetVm.appHooks.connectSse();
  const unsetEs = unsetVm.sseSources.at(-1);
  assert.ok(unsetEs, "phải tạo EventSource khi gọi connectSse()");
  unsetEs.triggerOpen(false);
  await new Promise((r) => setTimeout(r, 15));
  unsetEs.triggerRecover();
  await new Promise((r) => setTimeout(r, 15));
  unsetEs.triggerOpen(true);
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(
    unsetVm.apiCalls.filter((c) => c.url.startsWith("/api/conversations")).length,
    2,
    "khi S.status chưa gán, phải gọi /api/conversations 1 lần ở onOpen(false) và 1 lần ở onRecover()"
  );

  // Subcase B: chỉ có phiên điện thoại (S.status = { login: false, uid: "" }) -> bỏ qua loadConversations
  const mobileOnlyVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "1001", session_mode: "mobile" };
      if (url.startsWith("/api/mobile/status")) {
        return { logged_in: true, connected: true, uid: 1001, display_name: "Tester" };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      if (url.startsWith("/api/conversations")) return { threads: [] };
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 30));
  assert.ok(mobileOnlyVm.sseSources.length >= 1, "mobile-only mode phải mở SSE");
  mobileOnlyVm.apiCalls.length = 0;
  const mobileEs = mobileOnlyVm.sseSources.at(-1);
  mobileEs.triggerOpen(false);
  await new Promise((r) => setTimeout(r, 15));
  mobileEs.triggerRecover();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(
    mobileOnlyVm.apiCalls.filter((c) => c.url.startsWith("/api/conversations")).length,
    2,
    "mobile-only đã đăng nhập nạp lại hội thoại khi SSE mở/khôi phục"
  );

  // Subcase C: đã đăng nhập web (S.status = { login: true, uid: "1001" }) -> vẫn gọi loadConversations
  const webVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: true, uid: "1001" };
      if (url.startsWith("/api/conversations")) return { threads: [] };
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 30));
  assert.ok(webVm.sseSources.length >= 1, "web logged-in mode phải mở SSE");
  webVm.apiCalls.length = 0;
  const webEs = webVm.sseSources.at(-1);
  webEs.triggerOpen(false);
  await new Promise((r) => setTimeout(r, 15));
  webEs.triggerRecover();
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(
    webVm.apiCalls.filter((c) => c.url.startsWith("/api/conversations")).length,
    2,
    "khi S.status.login === true, phải gọi /api/conversations ở onOpen(false) và onRecover()"
  );
});

test("Finding 5: Cô lập SSE theo tài khoản khi chỉ đăng nhập điện thoại (mobile-only UID 1001)", async () => {
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "1001", session_mode: "mobile" };
      if (url.startsWith("/api/mobile/status")) {
        return { logged_in: true, connected: true, uid: 1001, display_name: "Mobile 1001" };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 35));
  assert.equal(vmEnv.sseSources.length, 1);
  assert.equal(vmEnv.sseSources[0].url, "/api/events?account=1001");
  assert.equal(vmEnv.sseSources.some((s) => s.url === "/api/events"), false, "không được mở bare /api/events");

  // Bỏ qua thông báo của tài khoản khác (2002)
  vmEnv.sseSources[0].emit("mobile_notification", {
    type: "mobile_notification",
    account: "2002",
    data: { id: "n-other", feed_id: 201, actor_name: "Người lạ 2002", message: "nhầm tài khoản" },
  });
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().notifications.length, 0);

  // Chấp nhận thông báo đúng tài khoản (1001)
  vmEnv.sseSources[0].emit("mobile_notification", {
    type: "mobile_notification",
    account: "1001",
    data: { id: "n-mine", feed_id: 101, actor_name: "Bạn 1001", message: "đã thích bài" },
  });
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().notifications.length, 1);
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().notifications[0].id, "n-mine");

  // Guard trực tiếp trong RaloTimeline.onSseNotification cũng lọc chéo tài khoản
  vmEnv.appHooks.RaloTimeline.onSseNotification({
    account: "2002",
    data: { id: "n-direct-other", feed_id: 202, actor_name: "Sai", message: "chặn" },
  });
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().notifications.length, 1);
});

test("Finding 5: Ưu tiên account_uid định tuyến Ralo khi account_uid khác uid gốc", async () => {
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "ralo-acc-1", session_mode: "mobile" };
      if (url.startsWith("/api/mobile/status")) {
        return { logged_in: true, connected: true, account_uid: "ralo-acc-1", uid: 1001, display_name: "Acc 1" };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 35));
  assert.equal(vmEnv.sseSources.length, 1);
  assert.equal(vmEnv.sseSources[0].url, "/api/events?account=ralo-acc-1");
  assert.equal(vmEnv.appHooks.S.mobileAccountUid, "ralo-acc-1");

  vmEnv.sseSources[0].emit("mobile_notification", {
    account: "ralo-acc-2",
    data: { id: "n-acc2", feed_id: 1, actor_name: "Acc 2", message: "sai account_uid" },
  });
  vmEnv.sseSources[0].emit("mobile_notification", {
    account: "2002",
    data: { id: "n-2002", feed_id: 2, actor_name: "Uid 2002", message: "sai uid" },
  });
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().notifications.length, 0);

  vmEnv.sseSources[0].emit("mobile_notification", {
    account: "ralo-acc-1",
    data: { id: "n-acc1", feed_id: 3, actor_name: "Acc 1", message: "đúng account_uid" },
  });
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().notifications.length, 1);
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().notifications[0].id, "n-acc1");
});

test("Finding 5: Bấm #qr-mobile khi chưa đăng nhập không mở bare /api/events; mở ?account=1001 sau login và đóng khi logout", async () => {
  let mobileAuthed = false;
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "", session_mode: "pc" };
      if (url.startsWith("/api/mobile/status")) {
        return mobileAuthed
          ? { logged_in: true, connected: true, uid: 1001, display_name: "Tester 1001" }
          : { logged_in: false, connected: false };
      }
      if (url.startsWith("/api/accounts/mobile/login")) {
        return { status: "otp_required", login_id: "pending-test", otp_length: 6, sms_content_hint: "OTP" };
      }
      if (url.startsWith("/api/mobile/otp/verify")) {
        assert.ok(url.includes("login_id=pending-test"));
        assert.ok(!url.includes("account="));
        mobileAuthed = true;
        return { status: "authenticated", session: { uid: 1001 } };
      }
      if (url.startsWith("/api/mobile/logout")) {
        mobileAuthed = false;
        return { ok: true };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 30));
  assert.equal(vmEnv.byId.get("qr").hidden, false);
  assert.equal(vmEnv.sseSources.length, 0, "khi chưa đăng nhập cả web lẫn mobile, không được mở SSE");

  // Bấm #qr-mobile khi chưa đăng nhập mobile -> KHÔNG được mở bare /api/events
  vmEnv.byId.get("qr-choose").querySelector("#qr-mobile").click();
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(vmEnv.byId.get("qr-mobile-form"));
  assert.equal(vmEnv.sseSources.length, 0, "vào Tường nhà khi chưa đăng nhập không được mở bare /api/events");

  // Đăng nhập mobile qua OTP
  const riskBox = vmEnv.byId.get("tl-risk-ack");
  riskBox.checked = true;
  riskBox.dispatchEvent({ type: "change", target: riskBox });
  vmEnv.byId.get("tl-phone").value = "0900001001";
  vmEnv.byId.get("tl-phone").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-phone") });
  vmEnv.byId.get("tl-password").value = "pw";
  vmEnv.byId.get("tl-password").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-password") });
  vmEnv.byId.get("qr-mobile-form").querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 25));

  vmEnv.byId.get("tl-otp-code").value = "123456";
  vmEnv.byId.get("tl-otp-code").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-otp-code") });
  vmEnv.byId.get("qr-mobile-form").querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 35));

  assert.equal(vmEnv.sseSources.length, 1, "sau khi đăng nhập mobile phải mở SSE theo uid");
  assert.equal(vmEnv.sseSources[0].url, "/api/events?account=1001");
  assert.equal(vmEnv.sseSources[0].closed, false);

  // Đăng xuất mobile -> phải dừng và đóng EventSource
  vmEnv.byId.get("tl-logout-btn").click();
  await new Promise((r) => setTimeout(r, 15));
  vmEnv.byId.get("ui-modal-dlg").querySelector(".primary").click();
  await new Promise((r) => setTimeout(r, 30));

  assert.equal(vmEnv.appHooks.RaloTimeline.getState().status.logged_in, false);
  assert.equal(vmEnv.sseSources[0].stopped, true, "đăng xuất mobile phải gọi sseRecovery.stop()");
  assert.equal(vmEnv.sseSources[0].closed, true, "đăng xuất mobile phải đóng EventSource");
  assert.equal(vmEnv.appHooks.S.mobileAccountUid, "");
});

function getQrTimers(vmEnv) {
  return Array.from(vmEnv.activeIntervals.values()).filter((x) => {
    const src = String(x.fn || "");
    return src.includes("pollSecureQrOnce") || src.includes("qrRemainSecs");
  });
}

async function enterSecureVerificationInVm(vmEnv) {
  const { appHooks, byId } = vmEnv;
  appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 20));
  const riskBox = byId.get("tl-risk-ack");
  riskBox.checked = true;
  riskBox.dispatchEvent({ type: "change", target: riskBox });
  byId.get("tl-phone").value = "0900002048";
  byId.get("tl-phone").dispatchEvent({ type: "input", target: byId.get("tl-phone") });
  byId.get("tl-password").value = "pw-test-2048";
  byId.get("tl-password").dispatchEvent({ type: "input", target: byId.get("tl-password") });
  byId.get("timeline-page").querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 25));
}

test("Verify QR 2048: safeQrImageUrl, load QR, poll scanned/expired/rejected, và dừng polling khi Quay lại / đổi tab / visibilitychange", async () => {
  let qrStatusResp = { status: "waiting" };
  let authed = false;
  let qrCallCount = 0;

  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url, method, body) => {
      if (url.startsWith("/api/mobile/status")) {
        return authed
          ? { logged_in: true, connected: true, uid: 1001, display_name: "Tester" }
          : { logged_in: false, connected: false };
      }
      if (url.startsWith("/api/mobile/login")) {
        return { status: "secure_verification", secure_url: "https://accounts.zalo.me/qr-2048" };
      }
      if (url.startsWith("/api/mobile/secure/qr/status")) {
        return qrStatusResp;
      }
      if (url.startsWith("/api/mobile/secure/qr")) {
        qrCallCount++;
        assert.equal(method, "POST");
        return {
          qr_image: "data:image/png;base64,AAAA",
          remain_secs: 45,
          force_new_echo: Boolean(body && body.force_new),
        };
      }
      if (url.startsWith("/api/mobile/secure/complete")) {
        authed = true;
        return { status: "authenticated", session: { uid: 1001 } };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });

  const tl = vmEnv.appHooks.RaloTimeline;
  assert.equal(tl.safeQrImageUrl("https://verify.zalo.me/qr.png"), "https://verify.zalo.me/qr.png");
  assert.equal(tl.safeQrImageUrl("data:image/png;base64,iVBORw0KGgo="), "data:image/png;base64,iVBORw0KGgo=");
  assert.equal(tl.safeQrImageUrl("data:image/svg+xml;base64,PHN2Zz4="), "");
  assert.equal(tl.safeQrImageUrl("data:image/png;base64,AAA BBB"), "");
  assert.equal(tl.safeQrImageUrl("http://insecure.example/qr.png"), "");
  assert.equal(tl.safeQrImageUrl("javascript:alert(1)"), "");

  await enterSecureVerificationInVm(vmEnv);
  const page = vmEnv.byId.get("timeline-page");

  assert.equal(qrCallCount, 1);
  const qrImg = vmEnv.byId.get("tl-secure-qr-img");
  assert.ok(qrImg, "phải render #tl-secure-qr-img");
  assert.equal(qrImg.getAttribute("src"), "data:image/png;base64,AAAA");
  assert.ok(page.textContent.includes("Nhờ một người bạn quét mã QR này bằng app điện thoại"));
  assert.ok(page.textContent.includes("mở app điện thoại → biểu tượng quét QR"));
  assert.equal(page.querySelector(".tl-qr-conds").querySelectorAll("li").length, 3);
  assert.ok(vmEnv.byId.get("tl-qr-countdown").textContent.includes("45"));
  assert.equal(getQrTimers(vmEnv).length, 2, "phải bật interval poll (3s) và countdown (1s)");

  // Tick countdown 1s -> giảm còn 44s
  const cdEntry = getQrTimers(vmEnv).find((x) => x.ms === 1000);
  cdEntry.fn();
  assert.ok(vmEnv.byId.get("tl-qr-countdown").textContent.includes("44"));

  // visibilitychange hidden=true dừng polling; hidden=false bật lại khi waiting
  vmEnv.ctx.document.hidden = true;
  vmEnv.ctx.document.dispatchEvent({ type: "visibilitychange" });
  assert.equal(getQrTimers(vmEnv).length, 0, "ẩn tab phải dừng polling QR");

  vmEnv.ctx.document.hidden = false;
  vmEnv.ctx.document.dispatchEvent({ type: "visibilitychange" });
  assert.equal(getQrTimers(vmEnv).length, 2, "hiện lại tab khi đang waiting phải nối lại polling QR");

  // Polling status: expired -> dừng polling & hiện nút Lấy mã mới
  qrStatusResp = { status: "expired", error_message: "Mã QR đã hết hạn." };
  const pollEntryExpired = getQrTimers(vmEnv).find((x) => x.ms === 3000);
  await pollEntryExpired.fn();
  assert.equal(getQrTimers(vmEnv).length, 0, "khi expired phải dừng polling");
  assert.ok(vmEnv.byId.get("tl-qr-refresh"), "khi expired phải hiện nút #tl-qr-refresh");
  assert.equal(vmEnv.byId.get("tl-qr-refresh").textContent, "Lấy mã mới");

  // Bấm Lấy mã mới -> gọi POST /api/mobile/secure/qr với force_new: true
  vmEnv.byId.get("tl-qr-refresh").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(vmEnv.apiCalls.some((c) => c.url.startsWith("/api/mobile/secure/qr") && c.body && c.body.force_new === true));
  assert.equal(getQrTimers(vmEnv).length, 2);

  // Polling status: rejected -> dừng polling & hiện nút Lấy mã mới
  qrStatusResp = { status: "rejected", ten_ban: "Bạn B", error_message: "Bạn B đã từ chối." };
  const pollEntryRej = getQrTimers(vmEnv).find((x) => x.ms === 3000);
  await pollEntryRej.fn();
  assert.equal(getQrTimers(vmEnv).length, 0, "khi rejected phải dừng polling");
  assert.ok(vmEnv.byId.get("tl-qr-refresh"));
  assert.ok(vmEnv.byId.get("tl-qr-status").textContent.includes("từ chối"));

  // Quay lại & đổi tab đều dừng polling
  vmEnv.byId.get("tl-qr-refresh").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(getQrTimers(vmEnv).length, 2);
  const backBtn = page.querySelectorAll("button").find((b) => b.textContent === "Quay lại");
  backBtn.click();
  assert.equal(getQrTimers(vmEnv).length, 0, "bấm Quay lại phải dừng polling");

  // Vào lại secure_verification, test setTab("chats") dừng polling và visibilitychange khi đang ở tab khác không bật lại polling
  await enterSecureVerificationInVm(vmEnv);
  assert.equal(getQrTimers(vmEnv).length, 2);
  vmEnv.appHooks.setTab("chats");
  assert.equal(getQrTimers(vmEnv).length, 0, "đổi sang tab khác phải dừng polling qua onLeave");
  vmEnv.ctx.document.hidden = false;
  vmEnv.ctx.document.dispatchEvent({ type: "visibilitychange" });
  assert.equal(getQrTimers(vmEnv).length, 0, "visibilitychange khi không ở tab timeline không được bật lại polling");

  // Vào lại timeline -> nối lại polling, rồi poll scanned -> chỉ gọi /api/mobile/secure/complete đúng 1 lần & hiện tên bạn
  vmEnv.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(getQrTimers(vmEnv).length, 2, "quay lại tab timeline khi đang waiting phải nối lại polling QR");
  vmEnv.apiCalls.length = 0;
  qrStatusResp = { status: "scanned", ten_ban: "Minh Anh" };
  const pollEntryScan = getQrTimers(vmEnv).find((x) => x.ms === 3000);
  await pollEntryScan.fn();
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(getQrTimers(vmEnv).length, 0, "khi scanned phải dừng polling");
  assert.equal(
    vmEnv.apiCalls.filter((c) => c.url.startsWith("/api/mobile/secure/complete")).length,
    1,
    "scanned chỉ được gọi /api/mobile/secure/complete đúng 1 lần"
  );
  assert.equal(tl.getState().status.logged_in, true);
  assert.equal(tl.getState().qrFriendName, "", "sau khi đăng nhập thành công phải reset qrFriendName");

  // Kiểm tra render trạng thái scanned trực tiếp hiển thị "<tên bạn> đã xác nhận, đang đăng nhập…"
  const scannedVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      if (url.startsWith("/api/mobile/login")) return { status: "secure_verification", secure_url: "https://accounts.zalo.me/qr-2048" };
      if (url.startsWith("/api/mobile/secure/qr/status")) return { status: "scanned", ten_ban: "Minh Anh" };
      if (url.startsWith("/api/mobile/secure/qr")) return { qr_image: "data:image/png;base64,AAAA", remain_secs: 60 };
      if (url.startsWith("/api/mobile/secure/complete")) return new Promise(() => {}); // giữ trạng thái đang đăng nhập
      return undefined;
    },
  });
  await enterSecureVerificationInVm(scannedVm);
  const scanPoll = getQrTimers(scannedVm).find((x) => x.ms === 3000);
  await scanPoll.fn();
  assert.equal(scannedVm.appHooks.RaloTimeline.getState().qrFriendName, "Minh Anh");
  assert.equal(scannedVm.byId.get("tl-qr-status").textContent, "Minh Anh đã xác nhận, đang đăng nhập…");
});

test("Verify QR 2048: Câu hỏi bảo mật chọn 3 bạn bè (-1003, -1002, verified, safeExternalHttpsUrl thumb)", async () => {
  let answerMode = "wrong";
  let authed = false;
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url, _method, body) => {
      if (url.startsWith("/api/mobile/status")) {
        return authed
          ? { logged_in: true, connected: true, uid: 1001, display_name: "Tester" }
          : { logged_in: false, connected: false };
      }
      if (url.startsWith("/api/mobile/login")) {
        return { status: "secure_verification", secure_url: "https://accounts.zalo.me/qr-seq" };
      }
      if (url.startsWith("/api/mobile/secure/qr")) {
        return { qr_image: "data:image/png;base64,AAAA", remain_secs: 60 };
      }
      if (url.startsWith("/api/mobile/secure/question")) {
        return {
          status: "question",
          choices: [
            { value: "v1", title: "Bạn Một", thumb: "https://cdn.example.com/u1.jpg" },
            { value: "v2", title: "Bạn Hai", thumb: "https://cdn.example.com/u2.jpg" },
            { value: "v3", title: "Bạn Ba", thumb: "javascript:alert(1)" },
            { value: "v4", title: "Bạn Bốn", thumb: "https://cdn.example.com/u4.jpg" },
          ],
        };
      }
      if (url.startsWith("/api/mobile/secure/answer")) {
        assert.deepEqual(body.answers, ["v1", "v2", "v3"]);
        if (answerMode === "wrong") {
          return { status: "wrong_answer", error_code: -1003, error_message: "Bạn đã trả lời sai câu hỏi" };
        }
        if (answerMode === "exhausted") {
          return { status: "exhausted", error_code: -1002, error_message: "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập" };
        }
        return { status: "verified" };
      }
      if (url.startsWith("/api/mobile/secure/complete")) {
        authed = true;
        return { status: "authenticated", session: { uid: 1001 } };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });

  await enterSecureVerificationInVm(vmEnv);
  const page = vmEnv.byId.get("timeline-page");
  vmEnv.byId.get("tl-seq-load").click();
  await new Promise((r) => setTimeout(r, 20));

  // Kiểm tra thumb dùng safeExternalHttpsUrl trực tiếp, không qua /api/timeline/image, chặn javascript:
  const seqImgs = page.querySelectorAll(".tl-seq-thumb");
  const realImgs = seqImgs.filter((el) => el.tagName === "IMG");
  assert.equal(realImgs.length, 3, "thumb javascript: không được render thành <img>");
  for (const img of realImgs) {
    const src = img.getAttribute("src") || "";
    assert.ok(src.startsWith("https://cdn.example.com/"));
    assert.equal(src.includes("/api/timeline/image"), false);
    assert.equal(img.getAttribute("referrerpolicy"), "no-referrer");
    assert.equal(img.getAttribute("alt"), "");
  }

  // 0, 1, 2 lựa chọn -> #tl-seq-submit.disabled === true; click thứ 4 bị bỏ qua; 3 lựa chọn -> enabled
  assert.equal(vmEnv.byId.get("tl-seq-submit").disabled, true);
  page.querySelectorAll(".tl-seq-choice")[0].click();
  assert.equal(vmEnv.byId.get("tl-seq-submit").disabled, true);
  page.querySelectorAll(".tl-seq-choice")[1].click();
  assert.equal(vmEnv.byId.get("tl-seq-submit").disabled, true);
  page.querySelectorAll(".tl-seq-choice")[2].click();
  assert.equal(vmEnv.byId.get("tl-seq-submit").disabled, false);
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().seqSelected.length, 3);

  // Click lựa chọn thứ 4 không đổi lựa chọn (vẫn là 3)
  page.querySelectorAll(".tl-seq-choice")[3].click();
  assert.deepEqual(Array.from(vmEnv.appHooks.RaloTimeline.getState().seqSelected), ["v1", "v2", "v3"]);

  // -1003 wrong_answer
  vmEnv.byId.get("tl-seq-submit").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(vmEnv.byId.get("tl-seq-err").textContent.includes("trả lời sai"));

  // -1002 exhausted -> giữ nguyên văn thông báo Zalo
  answerMode = "exhausted";
  vmEnv.byId.get("tl-seq-submit").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(vmEnv.byId.get("tl-seq-err").textContent, "Hãy sử dụng mã kích hoạt để tiếp tục đăng nhập");

  // verified -> gọi /api/mobile/secure/complete đúng 1 lần
  answerMode = "verified";
  vmEnv.apiCalls.length = 0;
  vmEnv.byId.get("tl-seq-submit").click();
  await new Promise((r) => setTimeout(r, 30));
  assert.equal(
    vmEnv.apiCalls.filter((c) => c.url.startsWith("/api/mobile/secure/complete")).length,
    1,
    "verified chỉ được gọi /api/mobile/secure/complete đúng 1 lần"
  );
  assert.equal(getQrTimers(vmEnv).length, 0, "đăng nhập xong phải dừng mọi polling");
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().status.logged_in, true);
});

test("2FA host mới: phương thức động, lỗi nguyên văn, nhập mã và hoàn tất", async () => {
  let reject = true;
  let loggedIn = false;
  const vmEnv = createTimelineDomAndVm({ fetchHandler: async (url) => {
    if (url.startsWith("/api/mobile/status")) return { logged_in: loggedIn, connected: loggedIn };
    if (url.startsWith("/api/mobile/login")) return { status: "secure_verification", secure_url: "https://zm-verification-center.zaloapp.com/2fa?session=TEST" };
    if (url.split("?")[0].endsWith("/2fa/methods")) return { methods: [{ id: "btn_email", method: 37, label: "Nhận mã qua email" }, { id: "btn_manual_otp", method: 91, label: "Mã thủ công" }] };
    if (url.split("?")[0].endsWith("/2fa/select")) return reject ? { _status: 502, error_message: "Phương thức hiện không còn khả dụng (33)" } : { selected: true };
    if (url.split("?")[0].endsWith("/2fa/verify")) return reject ? { _status: 400, error_message: "Sai mã (45)" } : { verified: true };
    if (url.split("?")[0].endsWith("/secure/complete")) { loggedIn = true; return { status: "authenticated" }; }
  }});
  await enterSecureVerificationInVm(vmEnv);
  const page = vmEnv.byId.get("timeline-page");
  const methodButton = () => page.querySelectorAll("button").find(b => b.dataset.secureOtpMethod === "91");
  assert.ok(methodButton());
  assert.equal(page.querySelector("#tl-seq-load"), null);
  assert.equal(page.querySelector("#tl-secure-qr-img"), null);
  assert.equal(vmEnv.apiCalls.some(c => /secure\/(qr|question)/.test(c.url)), false);
  methodButton().click();
  await new Promise(r => setTimeout(r, 20));
  assert.equal(vmEnv.byId.get("tl-secure-otp-err").textContent, "Phương thức hiện không còn khả dụng (33)");
  reject = false;
  methodButton().click();
  await new Promise(r => setTimeout(r, 20));
  const input = vmEnv.byId.get("tl-2fa-code");
  assert.ok(input);
  input.value = "123456";
  input.dispatchEvent({ type: "input", target: input });
  reject = true;
  vmEnv.byId.get("tl-2fa-verify").click();
  await new Promise(r => setTimeout(r, 20));
  assert.equal(vmEnv.byId.get("tl-secure-otp-err").textContent, "Sai mã (45)");
  reject = false;
  vmEnv.byId.get("tl-2fa-verify").click();
  await new Promise(r => setTimeout(r, 30));
  assert.ok(vmEnv.apiCalls.some(c => c.url.split("?")[0].endsWith("/2fa/verify") && c.body.method === 91 && c.body.code === "123456"));
  assert.equal(vmEnv.apiCalls.filter(c => c.url.split("?")[0].endsWith("/secure/complete")).length, 1);
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().status.logged_in, true);
});

test("Nhật ký mới: soạn bài giữ nháp, chip ảnh/quyền, lưới +N và chi tiết giữ đầy đủ ảnh", async () => {
  const env = createTimelineDomAndVm({ fetchHandler: async (url) => {
    if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001, display_name: "Tôi" };
    if (url.includes("/comments")) return { comments: [] };
    if (url.includes("/reactions")) return { users: [] };
    if (url.startsWith("/api/timeline/feed")) return { posts: [] };
    if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
  } });
  env.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 20));
  const timeline = env.appHooks.RaloTimeline;
  const state = timeline.getState();
  const page = env.byId.get("timeline-page");
  assert.ok(page.querySelector(".tn-wall"));
  assert.equal(env.byId.get("tl-compose-privacy").value, "only_me");
  assert.equal(env.byId.get("tl-compose-submit").disabled, true);
  page.querySelector(".tn-compose-prompt").click();
  assert.ok(page.querySelector(".tn-expanded"));
  const text = env.byId.get("tl-compose-text");
  text.value = "Nháp vẫn còn";
  text.dispatchEvent({ type: "input", target: text });
  assert.equal(env.byId.get("tl-compose-submit").disabled, false);
  page.querySelector(".tn-back").click();
  assert.equal(page.querySelector(".tn-expanded"), null);
  page.querySelector(".tn-compose-prompt").click();
  assert.equal(env.byId.get("tl-compose-text").value, "Nháp vẫn còn");
  const privacy = env.byId.get("tl-compose-privacy");
  privacy.value = "friends";
  privacy.dispatchEvent({ type: "change", target: privacy });
  assert.equal(state.composePrivacy, "friends");
  const readers = [];
  env.ctx.FileReader = class {
    constructor() { readers.push(this); }
    readAsDataURL(file) { this.file = file; }
  };
  const file = env.byId.get("tl-compose-file");
  let opened = 0;
  file.click = () => { opened++; };
  page.querySelector(".tn-photo-chip").dispatchEvent({ type: "keydown", key: "Enter", preventDefault() {} });
  assert.equal(opened, 1);
  assert.equal(file.classList.contains("tn-file-input"), true);
  file.files = [{ name: "test.png", type: "image/png" }];
  file.dispatchEvent({ type: "change", target: file });
  readers[0].result = "data:image/png;base64,AA==";
  readers[0].onload();
  assert.ok(page.querySelector(".tn-selected-preview"));
  page.querySelectorAll("button").find((b) => b.textContent === "Xoá ảnh").click();
  assert.equal(state.selectedFile, null);
  assert.equal(page.querySelector(".tn-selected-preview"), null);
  // A late reader must not restore a removed selection.
  readers[0].onload();
  assert.equal(state.composePreview, "");

  for (const count of [1, 2, 3, 4, 7]) {
    state.posts = [{ fid: 22, author_uid: 2002, author_name: "Bạn A", caption: "Album", photos:
      Array.from({ length: count }, (_, i) => "https://example.com/" + i + ".jpg").concat(["javascript:alert(1)", "http://example.com/no.jpg"]) }];
    await timeline.render(false);
    const grid = page.querySelector(".tn-photos");
    assert.ok(grid.classList.contains("tn-photos-" + Math.min(count, 4)));
    assert.equal(grid.querySelectorAll("img").length, Math.min(count, 4));
    const extra = grid.querySelector(".tn-photo-more");
    assert.equal(extra && extra.textContent, count > 4 ? "+3" : null);
    for (const img of grid.querySelectorAll("img")) {
      assert.match(img.getAttribute("src"), /^\/api\/timeline\/image\?url=https/);
      assert.equal(img.getAttribute("loading"), "lazy");
    }
  }
  page.querySelector(".tl-comment-btn").click();
  await new Promise((r) => setTimeout(r, 20));
  const modal = env.byId.get("tl-modal");
  assert.ok(modal.classList.contains("tn-sheet"));
  assert.equal(modal.querySelector(".tn-photos-detail").querySelectorAll("img").length, 7);
  assert.equal(modal.querySelector(".tn-photo-more"), null);
  assert.ok(modal.querySelector(".tn-comments-empty"));
  assert.equal(env.byId.get("tl-comment-submit").disabled, true);
  const input = env.byId.get("tl-comment-in");
  input.value = "Đang viết";
  input.dispatchEvent({ type: "input", target: input });
  const requests = env.apiCalls.length;
  modal.querySelector(".tl-comment-btn").click();
  modal.querySelector(".tl-likers-btn").click();
  modal.querySelector("button").click();
  assert.equal(env.byId.get("tl-comment-in").value, "Đang viết");
  assert.equal(env.apiCalls.length, requests, "thao tác chi tiết không mở lại/reset bảng bình luận");
});


test("CSS Nhật ký nằm ở phạm vi gốc, không bị khối AI chưa đóng nuốt mất", () => {
  const css = appCss.replace(/\/\*[\s\S]*?\*\//g, "").replace(/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'/g, "");
  let depth = 0;
  for (const line of css.split("\n")) {
    if (line.startsWith(".tl-wrap {") || line.startsWith(".tl-notif-item {") || line.startsWith(".tn-wall, .tn-sheet")) {
      assert.equal(depth, 0, "CSS Tường nhà phải ở cấp gốc: " + line);
    }
    for (const ch of line) {
      if (ch === "{") depth++;
      if (ch === "}") depth--;
      assert.ok(depth >= 0, "không có dấu đóng thừa");
    }
  }
  assert.equal(depth, 0, "mọi khối CSS phải được đóng");
});


test("Composer loads observed presets, previews colors and submits selected ID", async () => {
  const env = createTimelineDomAndVm({ fetchHandler: async (url) => {
    if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
    if (url.startsWith("/api/timeline/feed")) return { posts: [] };
    if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [{id: "observed-id", sample: "Chữ mẫu", bg_color: -132877, text_color: -1}] };
    if (url.startsWith("/api/timeline/post")) return {ok: true, feed_id: 100};
  } });
  env.appHooks.setTab("timeline");
  await new Promise(r => setTimeout(r, 25));
  const page = env.byId.get("timeline-page");
  assert.equal(page.querySelector(".tl-preset"), null, "bảng nền đóng cho tới khi bấm Aa");
  page.querySelector(".tn-aa").click();
  assert.equal(env.appHooks.RaloTimeline.getState().composePreset, "", "mở bảng nền không tự chọn nền");
  const button = env.byId.get("timeline-page").querySelector(".tl-preset");
  assert.ok(button);
  button.click();
  assert.equal(env.appHooks.RaloTimeline.getState().composePreset, "observed-id");
  assert.ok(env.byId.get("tl-compose-text").style.cssText.includes("background:"));
  env.byId.get("tl-compose-text").value = "Bài có nền";
  page.querySelector(".tl-composer").dispatchEvent({type: "submit", preventDefault() {}});
  await new Promise(r => setTimeout(r, 25));
  assert.ok(env.apiCalls.some(c => c.body && c.body.typo_preset === "observed-id"));
});

test("Nền chữ: danh mục thật theo nhóm, mặc định không nền, gửi typofeed_id", async () => {
  const env = createTimelineDomAndVm({ fetchHandler: async (url) => {
    if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
    if (url.startsWith("/api/timeline/feed")) return { posts: [] };
    if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [{id: "observed-id", bg_color: -132877, text_color: -1}],
      typo_catalog: [{id: 204737, preview: "https://zalo-api.zadn.vn/rain.jpg", cate_title: "Mưa", cate_order: 2, color: -1},
        {id: 13600, preview: "https://zalo-api.zadn.vn/earth.jpg", cate_title: "Màu sắc", cate_order: 3, color: -1}] };
    if (url.startsWith("/api/timeline/post")) return {ok: true, feed_id: 100};
  } });
  env.appHooks.setTab("timeline");
  await new Promise(r => setTimeout(r, 25));
  let page = env.byId.get("timeline-page");
  page.querySelector(".tn-c-typo").click();
  const st = env.appHooks.RaloTimeline.getState();
  assert.equal(st.composePreset, "", "chip Nền chữ mở bảng nhưng không tự chọn nền");
  page = env.byId.get("timeline-page");
  assert.equal(env.byId.get("tl-compose-text").style.cssText.includes("background"), false);
  const titles = page.querySelectorAll(".tn-bg-cat-title").map(n => n.textContent);
  assert.deepEqual(titles, ["MƯA", "MÀU SẮC"]);
  const keys = page.querySelectorAll(".tn-bg-tile").map(n => n.getAttribute("data-preset"));
  assert.deepEqual(keys, ["c:204737", "c:13600"], "có danh mục thật thì không trộn mẫu nhặt từ feed");
  page.querySelectorAll(".tn-bg-tile")[0].click();
  assert.ok(env.byId.get("tl-compose-text").style.cssText.includes("url("));
  env.byId.get("tl-compose-text").value = "Trời mưa";
  env.byId.get("timeline-page").querySelector(".tl-composer").dispatchEvent({type: "submit", preventDefault() {}});
  await new Promise(r => setTimeout(r, 25));
  const call = env.apiCalls.find(c => c.body && c.body.text === "Trời mưa");
  assert.ok(call);
  assert.equal(call.body.typofeed_id, 204737);
  assert.equal(call.body.typo_preset, undefined);
});

test("Người thích: dòng gộp «N người khác» của máy chủ (uid 100617995) không bị cộng lặp, không có nút nhắn tin", async () => {
  const env=createTimelineDomAndVm({withAppJs:false});
  const tl=env.ctx.RaloTimeline;
  // Hình dạng đo thật 13/12 (bài 9 lượt thích): 1 bạn + dòng gộp «8 người khác».
  tl.init({api:async url=>url.endsWith('/reactions')?{total_like:9,list:[{uid:128,dpn:"Bạn A",reaction_id:1},{uid:100617995,dpn:"8 người khác",reaction_id:1}]}:{comments:[]}, S:{uid:'1001'}, openTimelineChat:()=>{}});
  tl.openPostModal({fid:5,like_count:9},'likers_only');
  await new Promise(r=>setTimeout(r,5));
  const modal=env.byId.get('tl-modal');
  assert.match(modal.textContent,/8 người khác/);
  assert.doesNotMatch(modal.textContent,/7 người khác/);
  const rows=modal.querySelectorAll('.tn-reactor');
  assert.equal(rows.length,2);
  assert.ok(rows[0].querySelector('button'));
  assert.equal(rows[1].querySelector('button'),null);
  tl.closePostModal();
});

test("G/H: JSON permission/empty reactions giữ tổng, unknown/session errors vẫn hiện, mở chat", async () => {
 for (const response of [{list:[]}, {error:"permission denied",code:403}, {error:"socket unavailable",code:900}, {error:"session expired",code:401}, {list:[{uid:22,display_name:"Bạn chung"}]}]) {
  const env=createTimelineDomAndVm({withAppJs:false});
  const tl=env.ctx.RaloTimeline; let messaged;
  tl.init({api:async url=>url.endsWith('/reactions')?response:(response.error?response:{comments:[]}), S:{uid:'1001'}, openTimelineChat:u=>{messaged=u.uid;}});
  tl.openPostModal({fid:123,like_count:13,comment_count:6},'likers_only');
  await new Promise(r=>setTimeout(r,5));
  const modal=env.byId.get('tl-modal');
  assert.match(modal.textContent,/13 người bày tỏ cảm xúc/);
  assert.match(modal.textContent,/Bạn chỉ xem được cảm xúc của bạn bè/);
  assert.match(modal.textContent,response.list?.length?/12 người khác/:/13 người khác/);
  if(response.code===900 || response.code===401) {assert.match(modal.querySelector('.notice').textContent,new RegExp(response.error));assert.match(modal.querySelector('.notice').textContent,new RegExp(String(response.code)));}
  else assert.equal(modal.querySelector('.notice'),null);
  if(response.list?.length) {modal.querySelector('.tn-reactor').querySelector('button').click();assert.equal(messaged,22);}
  else {modal.querySelector('button').click();assert.match(modal.textContent,/Có 6 bình luận. Bạn chỉ xem được bình luận của bạn bè./);}
  tl.closePostModal();
 }
});

test("G/H: HTTP 502 JSON giữ error/code qua API app; nút nhắn tin mở Ralo", async () => {
 let response={_status:502,error:'permission denied',code:403};
 const env=createTimelineDomAndVm({fetchHandler:async url=>url.includes('/reactions')?response:undefined});
 const tl=env.appHooks.RaloTimeline;
 tl.openPostModal({fid:991,like_count:6},'likers_only');
 await new Promise(r=>setTimeout(r,10));
 assert.match(env.byId.get('tl-modal').textContent,/6 người khác/);
 assert.equal(env.byId.get('tl-modal').querySelector('.notice'),null);
 response={_status:502,error:'Socket đã đóng',code:999};
 tl.openPostModal({fid:991,like_count:6},'likers_only'); await new Promise(r=>setTimeout(r,10));
 assert.match(env.byId.get('tl-modal').textContent,/Socket đã đóng \(999\)/);
 assert.doesNotMatch(env.byId.get('tl-modal').textContent,/HTTP 502/);
 response={list:[{uid:22,dpn:'Bạn chung',avt:''}]};
 tl.openPostModal({fid:991,like_count:6},'likers_only'); await new Promise(r=>setTimeout(r,10));
 env.byId.get('tl-modal').querySelector('.tn-reactor').querySelector('button').click();
 assert.equal(env.appHooks.S.tab,'chats');assert.equal(env.appHooks.S.cur.id,'22');
});

test("form đăng nhập dùng chung có trạng thái riêng và trả UID cho màn thêm tài khoản", async () => {
  const env = createTimelineDomAndVm({withAppJs:false});
  const host = env.makeEl("mobile-add-host");
  let completed = null;
  const calls = [];
  const view = env.ctx.RaloTimeline.createLogin({loginHost:host, S:{uid:""},
    api:async (...args) => {calls.push(args); return {status:"authenticated", uid:2002};},
    onAuthenticated:r => {completed=r;}});
  assert.ok(host.querySelector(".tl-login-form"));
  assert.ok(host.textContent.includes("Sẽ ĐĂNG XUẤT"));
  assert.equal(view.getState().riskAck, false);
  const otherHost = env.makeEl("other-mobile-host");
  const other = env.ctx.RaloTimeline.createLogin({loginHost:otherHost});
  const firstAck = host.querySelector("#tl-risk-ack");
  firstAck.checked = true;
  firstAck.dispatchEvent({type:"change", target:firstAck});
  assert.equal(host.querySelector("#tl-login-submit").disabled, false);
  assert.equal(otherHost.querySelector("#tl-login-submit").disabled, true);
  other.onLeave();
  Object.assign(view.getState(), {phone:"0900000002", password:"secret", riskAck:true});
  await view.render();
  host.querySelector(".tl-login-form").dispatchEvent({type:"submit", preventDefault(){}});
  await new Promise(r => setTimeout(r, 20));
  assert.equal(completed.uid, 2002);
  assert.equal(calls[0][2].risk_ack, true);
  assert.equal(env.ctx.RaloTimeline.getState().phone, "");
  assert.equal(view.getState().password, "");
  view.onLeave();
});

test("form dùng chung chuyển 2048 sang OTP rồi hoàn tất ngay tại màn thêm", async () => {
  const env = createTimelineDomAndVm({withAppJs:false});
  const host = env.makeEl("mobile-sequence-host");
  let done = null;
  const view = env.ctx.RaloTimeline.createLogin({loginHost:host, S:{uid:""},
    api:async path => {
      if (path === "/api/mobile/login") return {status:"secure_verification", secure_url:"https://accounts.zalo.me/verify", error_code:2048};
      if (path === "/api/mobile/secure/complete") return {status:"otp_required", otp_length:6};
      if (path === "/api/mobile/otp/verify") return {status:"authenticated", uid:2002};
      return {};
    }, onAuthenticated:r => {done=r;}});
  Object.assign(view.getState(), {phone:"0900000002", password:"secret", riskAck:true});
  await view.render();
  host.querySelector(".tl-login-form").dispatchEvent({type:"submit", preventDefault(){}});
  await new Promise(r => setTimeout(r, 20));
  assert.equal(view.getState().loginStep, "secure_verification");
  host.querySelectorAll("button").find(b => b.textContent.includes("Hoàn tất (đã duyệt")).dispatchEvent({type:"click"});
  await new Promise(r => setTimeout(r, 20));
  assert.equal(view.getState().loginStep, "otp");
  env.byId.get("tl-otp-code").value = "123456";
  host.querySelector(".tl-login-form").dispatchEvent({type:"submit", preventDefault(){}});
  await new Promise(r => setTimeout(r, 20));
  assert.equal(done.uid, 2002);
  view.onLeave();
});

test("Kiểu Điện thoại mở form ngay, không hỏi UID, gọi API tạo tài khoản", async () => {
  const env = createTimelineDomAndVm({fetchHandler:(url, method, body) => {
    if (url.startsWith("/api/accounts/mobile/login")) return {status:"authenticated", uid:2002, login_id:"new-login"};
    if (url.startsWith("/api/accounts")) return {accounts:[]};
    return {};
  }});
  await env.appHooks.setAccounts();
  env.byId.get("acc-add-mobile").dispatchEvent({type:"click"});
  const box = env.byId.get("acc-add");
  assert.ok(box.querySelector(".tl-login-form"));
  assert.ok(!box.textContent.includes("UID tài khoản"));
  const field = id => box.querySelector("#" + id);
  field("tl-phone").value = "0900000002";
  field("tl-password").value = "secret";
  field("tl-risk-ack").checked = true;
  field("tl-risk-ack").dispatchEvent({type:"change", target:field("tl-risk-ack")});
  box.querySelector(".tl-login-form").dispatchEvent({type:"submit", preventDefault(){}});
  await new Promise(r => setTimeout(r, 20));
  const call = env.apiCalls.find(c => c.url.startsWith("/api/accounts/mobile/login"));
  assert.ok(call);
  assert.equal(call.body.phone, "0900000002");
  assert.equal(call.body.risk_ack, true);
  assert.equal(call.body.uid, undefined);
});

test("ba thẻ ngang hàng, đúng nghĩa Zalo và bảng lỗi dùng chung", () => {
  assert.equal((indexHtml.match(/class="kind"/g) || []).length, 3);
  for (const client of ["web", "pc", "mobile"]) assert.ok(indexHtml.includes('data-client="' + client + '"'));
  assert.ok(!indexHtml.includes("qr-open-timeline"));
  assert.match(indexHtml, /VÀ phiên Web\/PC của Ralo cùng tài khoản/);
  assert.match(appJs, /bị máy chủ từ chối/);
  assert.match(appJs, /Máy chủ từ chối/);
  assert.ok(!indexHtml.includes("bằng Ralo trên điện thoại"));
  const ctx = { window: {} }; vm.createContext(ctx);
  vm.runInContext(fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8"), ctx);
  const tr = ctx.window.RaloErrors.text;
  assert.equal(tr("chua_dang_nhap"), "Phiên Web/PC của tài khoản này đã đăng xuất. Đăng nhập lại để xem thông báo, tin nhắn, cuộc gọi.");
  assert.equal(tr("ma_loi_chua_biet"), "Chưa thực hiện được thao tác. Vui lòng thử lại.");
  assert.equal(tr("Thông báo bình thường"), "Thông báo bình thường");
  assert.equal(tr("Đã gửi báo_cáo.pdf"), "Đã gửi báo_cáo.pdf");
  assert.equal(tr("Đã gửi report_2026.pdf"), "Đã gửi report_2026.pdf");
  for (const page of ["static/zalo/index.html", "static/app.html", "static/zalo/call.html", "static/zalo/call-video.html"]) {
    assert.match(fs.readFileSync(path.join(ROOT, page), "utf8"), /src="\/ui\/errors.js"/);
  }
  assert.match(fs.readFileSync(path.join(ROOT, "Dockerfile"), "utf8"), /COPY static \.\/static/);
  assert.match(fs.readFileSync(path.join(ROOT, "src/rest/webui.rs"), "utf8"), /asset!\("\/ui\/errors.js", "zalo\/errors.js"/);
});

test("thông báo hết phiên: dịch mã, đăng nhập lại ghim tài khoản; nút cũ không tác động tài khoản mới", async () => {
  const e = createTimelineDomAndVm({ fetchHandler: async url => url.startsWith("/api/notifications") ? {error:"chua_dang_nhap"} : undefined });
  await new Promise(r => setTimeout(r, 25));
  const hooks = e.appHooks;
  hooks.S.uid = "account-A";
  hooks.S.tab = "notifications";
  // Thông báo hết phiên Web/PC chỉ đúng với tài khoản chế độ PC/Web (môi trường test mặc định mobile).
  hooks.S.status = Object.assign({}, hooks.S.status, { session_mode: "pc" });
  await hooks.loadNotifications(false);
  const page = e.byId.get("notif-page");
  assert.ok(page.textContent.includes("Phiên Web/PC"));
  assert.ok(!page.textContent.includes("chua_dang_nhap"));
  const btn = page.querySelectorAll("button").find(b => b.textContent === "Đăng nhập lại");
  assert.ok(btn);
  e.byId.get("qr").hidden = true;
  hooks.S.uid = "account-B";
  btn.click();
  assert.equal(e.byId.get("qr").hidden, true);
  hooks.S.uid = "account-A";
  btn.click();
  assert.equal(e.byId.get("qr").hidden, false);
  assert.equal(hooks.S.uid, "account-A");
});

test("PC khóa Tường nhà kể cả khi trên đĩa còn phiên Điện thoại", () => {
  const env = createTimelineDomAndVm({ fetchHandler: async url => {
    if (url.startsWith("/api/status")) return { login: true, uid: "1001", session_mode: "pc" };
    return undefined;
  }});
  env.appHooks.S.status = { login: true, uid: "1001", session_mode: "pc" };
  env.appHooks.setTab("timeline");
  assert.match(env.byId.get("timeline-page").textContent, /Tường nhà chỉ có ở chế độ Điện thoại/);
  assert.equal(env.apiCalls.some(c => c.url.startsWith("/api/timeline/feed")), false);
});

test("Chọn Điện thoại khi máy chủ còn phiên Điện thoại hợp lệ ⇒ dùng lại phiên (đặt chế độ mobile), không mở form mật khẩu", async () => {
  // Sự cố 8095 12/12: phiên Web hết hạn, phiên ĐT còn trên máy chủ nhưng nút «Điện thoại» luôn bắt đăng nhập mật khẩu ⇒ Zalo báo 2046.
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true };
      if (url.startsWith("/api/status")) return { login: false, uid: "710000000000001393", session_mode: null };
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, has_key_set: true, connected: false, uid: 900005311 };
      if (url.startsWith("/api/account/710000000000001393/mode")) return { ok: true, mode: "mobile", login_required: false };
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 30));
  vmEnv.byId.get("qr-choose").querySelector("#qr-mobile").click();
  await new Promise((r) => setTimeout(r, 30));
  const form = vmEnv.byId.get("qr-mobile-form");
  assert.ok(form);
  assert.equal(vmEnv.byId.get("tl-phone"), undefined, "không được mở form mật khẩu khi có phiên dùng lại được");
  const buttons = form.querySelectorAll("button");
  const use = buttons.find((b) => /Dùng phiên Điện thoại/.test(b.textContent));
  assert.ok(use, "phải có nút dùng lại phiên");
  use.click();
  await new Promise((r) => setTimeout(r, 30));
  const modeCall = vmEnv.apiCalls.find((c) => c.url.startsWith("/api/account/710000000000001393/mode"));
  assert.ok(modeCall, "phải gọi đặt chế độ");
  assert.equal(modeCall.method, "POST");
  assert.deepEqual(modeCall.body, { mode: "mobile", risk_ack: true });
  assert.equal(vmEnv.apiCalls.some((c) => c.url.startsWith("/api/accounts/mobile/login")), false, "không được đăng nhập mật khẩu");
});

test("Chế độ Điện thoại: Hồ sơ/Thông báo gọi API thật; khi máy chủ trả lỗi không áp dụng thì hiện lý do máy chủ, không giả trống, không nhãn PC", async () => {
  const e = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/notifications")) {
        return { error: "khong_ap_dung_dien_thoai", message: "Thông báo đang tạm giới hạn từ máy chủ" };
      }
      if (url.startsWith("/api/feed")) {
        return { error: "chua_ho_tro_dien_thoai" };
      }
      return undefined;
    },
  });
  await new Promise((r) => setTimeout(r, 25));
  const hooks = e.appHooks;
  hooks.S.status = Object.assign({}, hooks.S.status, { session_mode: "mobile" });
  hooks.S.notif = { items: [], counts: null, unread: 0, filter: "all", loading: false, loaded: false, err: "", errCode: "" };
  hooks.S.feed = null;
  hooks.S.feedErr = "";
  hooks.S.feedErrCode = "";

  hooks.setTab("notifications");
  await new Promise((r) => setTimeout(r, 25));
  const notifPage = e.byId.get("notif-page");
  assert.ok(notifPage.textContent.includes("Thông báo đang tạm giới hạn từ máy chủ"), notifPage.textContent);
  assert.ok(!notifPage.textContent.includes("Phiên Web/PC"));
  assert.ok(!notifPage.textContent.includes("Chưa có thông báo nào"));
  assert.ok(!notifPage.textContent.includes("hiện mới dùng được Nhật ký"));

  hooks.setTab("feed");
  await new Promise((r) => setTimeout(r, 25));
  const feedPage = e.byId.get("feed-page");
  assert.ok(feedPage.textContent.includes("Chưa hỗ trợ ở chế độ Điện thoại"), feedPage.textContent);
  assert.ok(!feedPage.textContent.includes("Phiên Web/PC"));
  assert.ok(!feedPage.textContent.includes("hiện mới dùng được Nhật ký"));
});

test("mobile gửi chữ dùng API thread hiện có, lỗi chưa rõ không tự gửi lại", async () => {
  const calls=[];let unknown=false;let notice="";
  const ctx={S:{cur:{type:"user",id:"42"},status:{session_mode:"mobile"}},encodeURIComponent,
    api:async (url,method,body)=>{calls.push({url,method,body});return unknown?{error:"chua_ro_da_gui",delivery:"unknown",client_id:"123",message:"Chưa rõ đã gửi; hãy đối chiếu tin nhắn trước khi gửi lại"}:{ok:true};},
    setNotice:(s)=>{notice=s;},toast:()=>{},touchConv:()=>{},NETWORK_ERR_MSG:"network"};
  vm.createContext(ctx);
  const start = appJs.indexOf("function isSentWithoutSchedule(");
  const sendStart = appJs.indexOf("async function sendRaw(", start);
  const end = appJs.indexOf("\nfunction ", sendStart);
  assert.ok(start > 0 && sendStart > start && end > sendStart);
  vm.runInContext(appJs.slice(start, end), ctx);
  assert.equal(await ctx.sendRaw("hello"),true);
  assert.equal(calls[0].url,"/api/thread/42/send");assert.equal(calls[0].method,"POST");
  assert.equal(calls[0].body.message,"hello");assert.equal(calls[0].body.type,"user");
  unknown=true;calls.length=0;
  assert.equal(await ctx.sendRaw("hello"),false);assert.equal(calls.length,1);assert.match(notice,/Chưa rõ đã gửi/);
});

test("Nền chữ đầy đủ: tile dùng preview, composer dùng bg_url/ratio/color/color_hint/align/size, @font-face với account và __zIng", async () => {
  const catItem = {
    id: 15709,
    version: 3,
    name: "Mưa đêm",
    preview: "https://zalo-api.zadn.vn/preview_15709.jpg",
    bg_url: "https://zalo-api.zadn.vn/bg_15709.jpg",
    bg_holder_color: -15724528,
    font_url: "/api/timeline/typo_font/15709/3",
    cate_title: "Đặc biệt",
    cate_order: 1,
    color: -1,
    color_hint: -855638017,
    ratio: 0.8,
    align: 0,
    size: 18,
    line_height: 24,
    max_size: 28,
    max_line_height: 36,
  };
  const unsafeFontItem = {
    id: 15710,
    version: 1,
    preview: "https://zalo-api.zadn.vn/preview_15710.jpg",
    bg_url: "https://zalo-api.zadn.vn/bg_15710.jpg",
    font_url: "https://evil.example.com/bad.ttf",
    cate_title: "Đặc biệt",
    cate_order: 1,
    color: -1,
  };

  const env = createTimelineDomAndVm({ fetchHandler: async (url) => {
    if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
    if (url.startsWith("/api/timeline/feed")) return { posts: [] };
    if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [], typo_catalog: [catItem, unsafeFontItem] };
  } });
  env.appHooks.setTab("timeline");
  await new Promise(r => setTimeout(r, 25));

  let page = env.byId.get("timeline-page");
  page.querySelector(".tn-c-typo").click();
  page = env.byId.get("timeline-page");
  const tiles = page.querySelectorAll(".tn-bg-tile");
  assert.equal(tiles.length, 2);
  assert.ok(tiles[0].style.cssText.includes(encodeURIComponent("https://zalo-api.zadn.vn/preview_15709.jpg")));
  assert.equal(tiles[0].style.cssText.includes("bg_15709.jpg"), false, "tile chỉ dùng preview");

  tiles[0].click();
  let ta = env.byId.get("tl-compose-text");
  assert.ok(ta.style.cssText.includes(encodeURIComponent("https://zalo-api.zadn.vn/bg_15709.jpg")), "composer dùng bg_url");
  assert.equal(ta.style.cssText.includes("preview_15709.jpg"), false);
  assert.match(ta.style.cssText, /aspect-ratio:0\.8/);
  assert.match(ta.style.cssText, /color:#ffffff/);
  assert.match(ta.style.cssText, /--tn-typo-hint:rgba\(/);
  assert.match(ta.style.cssText, /--tn-typo-hint-op:1/);
  assert.match(ta.style.cssText, /text-align:left/);
  assert.match(ta.style.cssText, /justify-items:start/);
  assert.match(ta.style.cssText, /font-family:"ralo-typo-15709-v3",Roboto,system-ui,-apple-system,"Segoe UI",sans-serif/);
  assert.doesNotMatch(ta.style.cssText, /font-family:[^;]*\b(?:inherit|initial|unset|revert)\b/);
  assert.match(ta.style.cssText, /font-size:28px/);
  assert.match(ta.style.cssText, /line-height:36px/);

  const styleEl = env.ctx.document.getElementById("ralo-typo-fonts");
  assert.ok(styleEl, "phải tiêm <style id=ralo-typo-fonts>");
  assert.equal(styleEl.parentElement, env.ctx.document.head);
  assert.equal(
    styleEl.textContent,
    '@font-face{font-family:"ralo-typo-15709-v3";src:url("/api/timeline/typo_font/15709/3?account=1001");font-display:swap;}\n'
  );

  // Gõ > 100 ký tự => cập nhật live sang size / line_height, quay lại <= 100 => max_size / max_line_height.
  const longTxt = "a".repeat(101);
  ta.value = longTxt;
  ta.dispatchEvent({ type: "input", target: ta });
  assert.equal(ta.style.fontSize, "18px");
  assert.equal(ta.style.lineHeight, "24px");
  ta.value = "Ngắn";
  ta.dispatchEvent({ type: "input", target: ta });
  assert.equal(ta.style.fontSize, "28px");
  assert.equal(ta.style.lineHeight, "36px");

  // Chọn mẫu có font_url không hợp lệ => không tiêm @font-face hay font-family.
  moNen(env.byId.get("timeline-page")).querySelectorAll(".tn-bg-tile")[1].click();
  ta = env.byId.get("tl-compose-text");
  assert.doesNotMatch(ta.style.cssText, /font-family/);
  assert.equal(styleEl.textContent.match(/@font-face/g).length, 1);

  // Kiểm tra HA Ingress prefix (__zIng).
  const ingEnv = createTimelineDomAndVm({ fetchHandler: async (url) => {
    if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
    if (url.startsWith("/api/timeline/feed")) return { posts: [] };
    if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [], typo_catalog: [catItem] };
  } });
  ingEnv.ctx.__zIng = "/api/hassio_ingress/tok123";
  ingEnv.appHooks.setTab("timeline");
  await new Promise(r => setTimeout(r, 25));
  ingEnv.byId.get("timeline-page").querySelector(".tn-c-typo").click();
  moNen(ingEnv.byId.get("timeline-page")).querySelectorAll(".tn-bg-tile")[0].click();
  const ingTa = ingEnv.byId.get("tl-compose-text");
  assert.ok(ingTa.style.cssText.includes('url("/api/hassio_ingress/tok123/api/timeline/image?url='));
  const ingStyle = ingEnv.ctx.document.getElementById("ralo-typo-fonts");
  assert.ok(ingStyle.textContent.includes('url("/api/hassio_ingress/tok123/api/timeline/typo_font/15709/3?account=1001")'));
});

test("Feed bài viết ftype 1 với typofeed 15709 và typofeed_info null dựng bằng metadata danh mục", async () => {
  const catItem = {
    id: 15709,
    version: 2,
    preview: "https://zalo-api.zadn.vn/p15709.jpg",
    bg_url: "https://zalo-api.zadn.vn/b15709.jpg",
    font_url: "/api/timeline/typo_font/15709/2",
    cate_title: "Đặc biệt",
    cate_order: 1,
    color: -1,
    ratio: 0.85,
    align: 2,
    size: 20,
    line_height: 28,
    max_size: 30,
    max_line_height: 40,
  };
  const env = createTimelineDomAndVm({ fetchHandler: async (url) => {
    if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
    if (url.startsWith("/api/timeline/feed")) {
      return {
        posts: [
          { fid: 888, ftype: 1, caption: "Chào ngày mới", typofeed: 15709, typofeed_info: null },
          { fid: 889, ftype: 1, caption: "Mẫu lạ", typofeed: 99999, typofeed_info: { bg_color: -16557194, text_color: -1, ratio: 0.85, align: 1 } },
        ],
      };
    }
    if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [], typo_catalog: [catItem] };
  } });
  env.appHooks.setTab("timeline");
  await new Promise(r => setTimeout(r, 25));

  const typoCards = env.byId.get("timeline-page").querySelectorAll(".tl-typofeed");
  assert.equal(typoCards.length, 2);
  assert.ok(typoCards[0].classList.contains("tn-typo-img"));
  assert.ok(typoCards[0].style.cssText.includes(encodeURIComponent("https://zalo-api.zadn.vn/b15709.jpg")));
  assert.match(typoCards[0].style.cssText, /font-family:"ralo-typo-15709-v2",Roboto,system-ui,-apple-system,"Segoe UI",sans-serif/);
  assert.doesNotMatch(typoCards[0].style.cssText, /font-family:[^;]*\b(?:inherit|initial|unset|revert)\b/);
  assert.match(typoCards[0].style.cssText, /aspect-ratio:0\.85/);
  assert.match(typoCards[0].style.cssText, /color:#ffffff/);
  assert.match(typoCards[0].style.cssText, /text-align:right/);
  assert.match(typoCards[0].style.cssText, /justify-items:end/);
  assert.match(typoCards[0].style.cssText, /font-size:30px/);
  assert.match(typoCards[0].style.cssText, /line-height:40px/);
  assert.ok(env.ctx.document.getElementById("ralo-typo-fonts").textContent.includes("ralo-typo-15709-v2"));

  assert.equal(typoCards[1].classList.contains("tn-typo-img"), false);
  assert.doesNotMatch(typoCards[1].style.cssText, /font-family/);
});


test("Hồ sơ thiết bị đăng nhập điện thoại: mặc định iPhone không gửi device_profile; chọn iPad cập nhật ghi chú & gửi device_profile='ipad'", async () => {
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      if (url.startsWith("/api/mobile/login")) return { status: "rejected", error_message: "Sai mật khẩu" };
      return undefined;
    },
  });
  const { appHooks, byId, apiCalls } = vmEnv;
  appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 20));

  const page = byId.get("timeline-page");
  const iphoneRadio = byId.get("tl-profile-iphone");
  const ipadRadio = byId.get("tl-profile-ipad");
  const note = byId.get("tl-profile-note");
  assert.ok(iphoneRadio && ipadRadio && note, "phải render lựa chọn hồ sơ thiết bị và ghi chú");
  assert.equal(iphoneRadio.checked, true);
  assert.equal(ipadRadio.checked, false);
  assert.match(note.textContent, /điện thoại thật/);

  const riskBox = byId.get("tl-risk-ack");
  riskBox.checked = true;
  riskBox.dispatchEvent({ type: "change", target: riskBox });
  byId.get("tl-phone").value = "0900000011";
  byId.get("tl-phone").dispatchEvent({ type: "input", target: byId.get("tl-phone") });
  byId.get("tl-password").value = "pass-1";
  byId.get("tl-password").dispatchEvent({ type: "input", target: byId.get("tl-password") });
  page.querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 20));

  const defaultLoginCall = apiCalls.find((c) => c.url.startsWith("/api/mobile/login"));
  assert.ok(defaultLoginCall);
  assert.equal(Object.prototype.hasOwnProperty.call(defaultLoginCall.body, "device_profile"), false, "không gửi device_profile khi chưa đổi lựa chọn");

  apiCalls.length = 0;
  ipadRadio.checked = true;
  ipadRadio.dispatchEvent({ type: "change", target: ipadRadio });
  assert.match(note.textContent, /iPad16,3/);
  assert.match(note.textContent, /dev_type=tablet/);
  assert.match(note.textContent, /chưa được kiểm chứng/i);
  assert.match(note.textContent, /tài khoản thử/);

  page.querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 20));

  const ipadLoginCall = apiCalls.find((c) => c.url.startsWith("/api/mobile/login"));
  assert.ok(ipadLoginCall);
  assert.equal(ipadLoginCall.body.device_profile, "ipad");
});

test("Hồ sơ iPad từ /api/mobile/status: hiện · iPad ở subheader, chọn sẵn #tl-profile-ipad và giữ nguyên sau khi đăng xuất", async () => {
  const loggedOutEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false, device_profile: "ipad" };
      return undefined;
    },
  });
  loggedOutEnv.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(loggedOutEnv.byId.get("tl-profile-ipad").checked, true);
  assert.equal(loggedOutEnv.byId.get("tl-profile-iphone").checked, false);
  assert.match(loggedOutEnv.byId.get("tl-profile-note").textContent, /chưa được kiểm chứng/i);

  const authedEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) {
        return { logged_in: true, connected: true, uid: 1001, display_name: "Tester", device_profile: "ipad" };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      if (url.startsWith("/api/mobile/logout")) return { ok: true };
      return undefined;
    },
  });
  authedEnv.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(authedEnv.byId.get("timeline-sub").textContent, "Tester · Đã kết nối · iPad");

  authedEnv.byId.get("tl-logout-btn").click();
  await new Promise((r) => setTimeout(r, 10));
  authedEnv.byId.get("ui-modal-dlg").querySelector(".primary").click();
  await new Promise((r) => setTimeout(r, 25));

  assert.equal(authedEnv.appHooks.RaloTimeline.getState().status.logged_in, false);
  assert.equal(authedEnv.appHooks.RaloTimeline.getState().status.device_profile, "ipad");
  assert.equal(authedEnv.byId.get("tl-profile-ipad").checked, true);
  assert.equal(authedEnv.byId.get("tl-profile-iphone").checked, false);

  const iphoneEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) {
        return { logged_in: true, connected: true, uid: 1001, display_name: "Tester", device_profile: "iphone" };
      }
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      return undefined;
    },
  });
  iphoneEnv.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(iphoneEnv.byId.get("timeline-sub").textContent, "Tester · Đã kết nối");
});

test("CSS hồ sơ thiết bị & errors.js: có đủ selector radio, không dùng :has(), dịch device_profile_khong_hop_le", () => {
  assert.match(appCss, /\.tl-device-profile\s*\{/);
  assert.match(appCss, /\.tl-profile-opt\s*\{/);
  assert.match(appCss, /\.tl-profile-opt\s+input\[type="radio"\]\s*\{/);
  assert.match(appCss, /html\[data-dev="touch"\]\s+\.tl-profile-opt\s+input\[type="radio"\]\s*\{/);
  const tlCssSlice = appCss.slice(appCss.indexOf("/* ---- Tường nhà"));
  assert.equal(/:has\(/.test(tlCssSlice), false, "không được dùng :has() trong CSS Tường nhà");

  const ctx = { window: {} };
  vm.createContext(ctx);
  vm.runInContext(fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8"), ctx);
  assert.equal(
    ctx.window.RaloErrors.text("device_profile_khong_hop_le"),
    "Hồ sơ thiết bị không hợp lệ (chỉ hỗ trợ Điện thoại hoặc iPad)."
  );
});

test("Bộ soạn nền chữ: chọn mẫu có font_url áp phông hợp lệ & chờ font tải trước khi đo, mẫu không có giữ mặc định", async () => {
  function makeDeferred() {
    let resolve;
    const promise = new Promise((r) => { resolve = r; });
    return { promise, resolve };
  }
  const greenItem = {
    id: 15709,
    version: 1548125000,
    name: "Green",
    preview: "https://zalo-api.zadn.vn/preview_green.jpg",
    bg_url: "https://zalo-api.zadn.vn/bg_green.jpg",
    font_url: "/api/timeline/typo_font/15709/1548125000",
    cate_title: "Đặc biệt",
    cate_order: 1,
    color: -1,
    size: 18,
    line_height: 24,
    max_size: 30,
    max_line_height: 38,
  };
  const plainItem = {
    id: 15714,
    version: 1,
    name: "Không phông",
    preview: "https://zalo-api.zadn.vn/preview_15714.jpg",
    bg_url: "https://zalo-api.zadn.vn/bg_15714.jpg",
    cate_title: "Màu sắc",
    cate_order: 2,
    color: -1,
    size: 24,
    line_height: 32,
  };
  const secondFontItem = {
    id: 15720,
    version: 5,
    name: "Chờ chậm",
    preview: "https://zalo-api.zadn.vn/preview_15720.jpg",
    bg_url: "https://zalo-api.zadn.vn/bg_15720.jpg",
    font_url: "/api/timeline/typo_font/15720/5",
    cate_title: "Đặc biệt",
    cate_order: 1,
    color: -1,
    size: 16,
    line_height: 22,
    max_size: 28,
    max_line_height: 36,
  };

  const fontDeferred = {
    "ralo-typo-15709-v1548125000": makeDeferred(),
    "ralo-typo-15720-v5": makeDeferred(),
  };
  const fontLoadCalls = [];

  const env = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
      if (url.startsWith("/api/timeline/feed")) return { posts: [] };
      if (url.startsWith("/api/timeline/post_options")) {
        return { typo_presets: [], typo_catalog: [greenItem, secondFontItem, plainItem] };
      }
    },
  });
  env.ctx.document.fonts = {
    load(fontStr) {
      fontLoadCalls.push(fontStr);
      const m = String(fontStr).match(/"([^"]+)"/);
      const fam = m ? m[1] : "";
      return fontDeferred[fam] ? fontDeferred[fam].promise : Promise.resolve([]);
    },
  };

  env.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 25));

  env.byId.get("timeline-page").querySelector(".tn-c-typo").click();
  let tiles = moNen(env.byId.get("timeline-page")).querySelectorAll(".tn-bg-tile");
  assert.equal(tiles.length, 3);

  // 1) Chọn mẫu Green có font_url => áp font-family hợp lệ, không có keyword inherit, chờ font tải xong mới đo.
  tiles[0].click();
  let ta = env.byId.get("tl-compose-text");
  assert.match(
    ta.style.cssText,
    /font-family:"ralo-typo-15709-v1548125000",Roboto,system-ui,-apple-system,"Segoe UI",sans-serif/
  );
  assert.doesNotMatch(ta.style.cssText, /font-family:[^;]*\b(?:inherit|initial|unset|revert)\b/);
  assert.ok(fontLoadCalls.includes('1em "ralo-typo-15709-v1548125000"'));

  const styleEl = env.ctx.document.getElementById("ralo-typo-fonts");
  assert.ok(styleEl);
  assert.ok(
    styleEl.textContent.includes(
      '@font-face{font-family:"ralo-typo-15709-v1548125000";src:url("/api/timeline/typo_font/15709/1548125000?account=1001");font-display:swap;}'
    )
  );

  // Mô phỏng chữ tràn sau khi đặt chiều cao: trước khi font tải xong CHƯA hạ cỡ chữ xuống 18px.
  ta.clientHeight = 320;
  ta.scrollHeight = 420;
  await Promise.resolve();
  assert.notEqual(ta.style.fontSize, "18px");

  // Sau khi font tải xong => đo và hạ xuống size/line_height của mẫu.
  fontDeferred["ralo-typo-15709-v1548125000"].resolve([]);
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(ta.style.fontSize, "18px");
  assert.equal(ta.style.lineHeight, "24px");

  // 2) Chọn mẫu thứ hai rồi đổi ngay sang mẫu KHÔNG có font_url => giữ phông mặc định và bỏ qua callback cũ.
  moNen(env.byId.get("timeline-page")).querySelectorAll(".tn-bg-tile")[1].click();
  const taWaiting = env.byId.get("tl-compose-text");
  taWaiting.clientHeight = 320;
  taWaiting.scrollHeight = 420;

  moNen(env.byId.get("timeline-page")).querySelectorAll(".tn-bg-tile")[2].click();
  ta = env.byId.get("tl-compose-text");
  assert.doesNotMatch(ta.style.cssText, /font-family/);
  assert.match(ta.style.cssText, /font-size:24px/);

  fontDeferred["ralo-typo-15720-v5"].resolve([]);
  await Promise.resolve();
  await Promise.resolve();
  assert.doesNotMatch(ta.style.cssText, /font-family/);
  assert.notEqual(ta.style.fontSize, "16px");
  assert.equal(styleEl.textContent.match(/@font-face/g).length, 2);

  // 3) Chọn «Không nền» => xoá style, giữ phông mặc định.
  moNen(env.byId.get("timeline-page")).querySelector(".tn-typo-none").click();
  ta = env.byId.get("tl-compose-text");
  assert.equal(ta.style.cssText, "");

  // 4) HA Ingress __zIng có dấu / cuối => chuẩn hoá sạch, không sinh //api/timeline/typo_font/...
  const ingEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
      if (url.startsWith("/api/timeline/feed")) return { posts: [] };
      if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [], typo_catalog: [greenItem] };
    },
  });
  ingEnv.ctx.__zIng = "/api/hassio_ingress/tok123/";
  ingEnv.appHooks.setTab("timeline");
  await new Promise((r) => setTimeout(r, 25));
  ingEnv.byId.get("timeline-page").querySelector(".tn-c-typo").click();
  moNen(ingEnv.byId.get("timeline-page")).querySelectorAll(".tn-bg-tile")[0].click();
  const ingStyle = ingEnv.ctx.document.getElementById("ralo-typo-fonts");
  assert.ok(
    ingStyle.textContent.includes('url("/api/hassio_ingress/tok123/api/timeline/typo_font/15709/1548125000?account=1001")')
  );
  assert.equal(ingStyle.textContent.includes("//api/timeline/typo_font/"), false);
});
