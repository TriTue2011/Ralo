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

  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");
  rootEl.append(bodyEl);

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
  const qrOpenTimelineBtn = makeEl("qr-open-timeline", "button");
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
      body: bodyEl,
      hidden: false,
      activeElement: bodyEl,
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return makeEl("", "div");
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return bodyEl.querySelector(sel);
      },
      querySelectorAll(sel) {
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
        else if (url.startsWith("/api/status")) data = { login: true, uid: "1001" };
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
  vm.runInContext(timelineJs, ctx, { filename: "static/zalo/timeline.js" });
  if (withAppJs) {
    vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });
    if (appHooks && appHooks.S) {
      appHooks.S.uid = "1001";
      appHooks.S.desktop = "macos";
    }
  }
  return { ctx, appHooks, byId, panes, railButtons, apiCalls, formCalls, toasts, confirms, sseSources, makeEl, activeIntervals, intervals, docListeners };
}

test("HTML & CSS: giữ nguyên #pane-feed, thêm tab Tường nhà (#pane-timeline), nạp timeline.js và không dùng CSS :has()", () => {
  // Bảo toàn tab Thay đổi hồ sơ cũ
  assert.match(indexHtml, /data-tab="feed"[^>]*>[\s\S]*Thay đổi hồ sơ/);
  assert.match(indexHtml, /<div class="pane" id="pane-feed">/);

  // Thêm tab Tường nhà ngay sau feed
  assert.match(
    indexHtml,
    /data-tab="feed"[\s\S]*?<\/button>\s*<button[^>]*data-tab="timeline"[^>]*>[\s\S]*Tường nhà[\s\S]*id="dot-timeline"/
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
    warn.textContent.includes("Đăng nhập kiểu điện thoại có thể đăng xuất Zalo trên điện thoại đang dùng tài khoản này; có rủi ro bị Zalo khoá"),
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
        return { ok: true, like_count: body.like ? 2 : 1 };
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
      if (url.startsWith("/api/timeline/post_photo")) {
        return { ok: true, fid: 201 };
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

  // Chỉ bài của mình (author_uid === 1001) mới có nút Xoá
  assert.ok(cards[0].querySelector(".tl-delete-btn"));
  assert.equal(cards[1].querySelector(".tl-delete-btn"), null);

  // Thích bài 101
  cards[0].querySelector(".tl-react-btn").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(apiCalls.some((c) => c.url.includes("/api/timeline/post/101/react") && c.body && c.body.like === true));

  // Mở modal bình luận, kiểm tra người đã thích + gửi bình luận mới
  page.querySelectorAll(".tl-card")[0].querySelector(".tl-comment-btn").click();
  await new Promise((r) => setTimeout(r, 25));
  const modal = byId.get("tl-modal");
  assert.ok(modal);
  assert.ok(byId.get("tl-modal-likers").textContent.includes("Bạn bè A"));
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

  // Đăng bài kèm ảnh -> FormData tới /api/timeline/post_photo
  const fileIn = byId.get("tl-compose-file");
  fileIn.files = [{ name: "anh.jpg", type: "image/jpeg" }];
  fileIn.dispatchEvent({ type: "change", target: fileIn });
  byId.get("tl-compose-text").value = "Ảnh mới";
  byId.get("tl-compose-text").dispatchEvent({ type: "input", target: byId.get("tl-compose-text") });
  page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 25));
  assert.ok(formCalls.some((c) => c.url.includes("/api/timeline/post_photo") && c.fields.some(([k, v]) => k === "privacy" && v === "only_me")));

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

test("Issue 6: boot() tự vào Tường nhà khi chỉ đăng nhập điện thoại, hoặc mở QR có nút vào Tường nhà", async () => {
  // Case 1: Web/PC logged out, mobile logged in -> auto open timeline, hide #qr, no /api/conversations
  const mobileOnlyVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "" };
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
  assert.equal(mobileOnlyVm.appHooks.S.tab, "timeline");
  assert.ok(mobileOnlyVm.byId.get("timeline-page").textContent.includes("Bài mobile-only"));
  assert.equal(
    mobileOnlyVm.apiCalls.some((c) => c.url.startsWith("/api/conversations")),
    false,
    "mobile-only mode không được gọi /api/conversations khi Web/PC chưa đăng nhập"
  );

  // Case 2: Both Web/PC and mobile logged out -> show #qr and #qr-open-timeline inside #qr-choose, clicking enters timeline
  const loggedOutVm = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "" };
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      return undefined;
    },
  });
  await loggedOutVm.appHooks.boot();
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(loggedOutVm.byId.get("qr").hidden, false);
  const qrChoose = loggedOutVm.byId.get("qr-choose");
  const openTlBtn = qrChoose.querySelector("#qr-open-timeline");
  assert.ok(openTlBtn, "phải có #qr-open-timeline bên trong #qr-choose");
  openTlBtn.click();
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(loggedOutVm.byId.get("qr").hidden, true);
  assert.equal(loggedOutVm.appHooks.S.tab, "timeline");
  assert.ok(loggedOutVm.byId.get("timeline-page").querySelector(".tl-warn"));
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
  assert.ok(modal.querySelector(".tl-modal-title").textContent.includes("Bài viết của Tác giả gốc"));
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
  assert.equal(errModal.querySelector(".tl-modal-title").textContent, "Chi tiết bài viết");
  assert.ok(errModal.querySelector(".tl-modal-post").textContent.includes("khong_tim_thay_bai_viet"));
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
      if (url.startsWith("/api/status")) return { login: false, uid: "" };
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
    0,
    "khi S.status.login === false (mobile-only), không được gọi /api/conversations"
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
      if (url.startsWith("/api/status")) return { login: false, uid: "" };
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
      if (url.startsWith("/api/status")) return { login: false, uid: "" };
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

test("Finding 5: Bấm #qr-open-timeline khi chưa đăng nhập không mở bare /api/events; mở ?account=1001 sau login và đóng khi logout", async () => {
  let mobileAuthed = false;
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/app/status")) return { logged_in: true, desktop: "macos" };
      if (url.startsWith("/api/status")) return { login: false, uid: "" };
      if (url.startsWith("/api/mobile/status")) {
        return mobileAuthed
          ? { logged_in: true, connected: true, uid: 1001, display_name: "Tester 1001" }
          : { logged_in: false, connected: false };
      }
      if (url.startsWith("/api/mobile/login")) {
        return { status: "otp_required", otp_length: 6, sms_content_hint: "OTP" };
      }
      if (url.startsWith("/api/mobile/otp/verify")) {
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

  // Bấm #qr-open-timeline khi chưa đăng nhập mobile -> KHÔNG được mở bare /api/events
  vmEnv.byId.get("qr-choose").querySelector("#qr-open-timeline").click();
  await new Promise((r) => setTimeout(r, 25));
  assert.equal(vmEnv.appHooks.S.tab, "timeline");
  assert.equal(vmEnv.sseSources.length, 0, "vào Tường nhà khi chưa đăng nhập không được mở bare /api/events");

  // Đăng nhập mobile qua OTP
  const riskBox = vmEnv.byId.get("tl-risk-ack");
  riskBox.checked = true;
  riskBox.dispatchEvent({ type: "change", target: riskBox });
  vmEnv.byId.get("tl-phone").value = "0900001001";
  vmEnv.byId.get("tl-phone").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-phone") });
  vmEnv.byId.get("tl-password").value = "pw";
  vmEnv.byId.get("tl-password").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-password") });
  vmEnv.byId.get("timeline-page").querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
  await new Promise((r) => setTimeout(r, 25));

  vmEnv.byId.get("tl-otp-code").value = "123456";
  vmEnv.byId.get("tl-otp-code").dispatchEvent({ type: "input", target: vmEnv.byId.get("tl-otp-code") });
  vmEnv.byId.get("timeline-page").querySelector(".tl-login-form").dispatchEvent({ type: "submit", preventDefault() {} });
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
        return { status: "secure_verification", secure_url: "https://verify.zalo.me/qr-2048" };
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
  assert.ok(page.textContent.includes("Nhờ một người bạn quét mã QR này bằng Zalo"));
  assert.ok(page.textContent.includes("mở Zalo → biểu tượng quét QR"));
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
      if (url.startsWith("/api/mobile/login")) return { status: "secure_verification", secure_url: "https://verify.zalo.me/qr-2048" };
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
        return { status: "secure_verification", secure_url: "https://verify.zalo.me/qr-seq" };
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

  // -1002 exhausted -> hiện gợi ý SMS / cuộc gọi
  answerMode = "exhausted";
  vmEnv.byId.get("tl-seq-submit").click();
  await new Promise((r) => setTimeout(r, 20));
  assert.ok(vmEnv.byId.get("tl-seq-err").textContent.includes("SMS"));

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

test("Verify QR 2048: Mục 2 nhận OTP khi 2048 giữ màn hình khi lỗi và chuyển sang OTP khi sent: true", async () => {
  let otpSent = false;
  const vmEnv = createTimelineDomAndVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: false, connected: false };
      if (url.startsWith("/api/mobile/login")) {
        return { status: "secure_verification", secure_url: "https://verify.zalo.me/qr-otp" };
      }
      if (url.startsWith("/api/mobile/secure/qr")) {
        return { qr_image: "data:image/png;base64,AAAA", remain_secs: 60 };
      }
      if (url.startsWith("/api/mobile/otp/request")) {
        if (!otpSent) {
          return {
            sent: false,
            error_code: 2048,
            error_message: "Zalo tu choi gui ma o phien nay",
          };
        }
        return { sent: true, method: "sms", delivery_message: "Da gui ma OTP qua SMS" };
      }
      return undefined;
    },
  });

  await enterSecureVerificationInVm(vmEnv);
  const page = vmEnv.byId.get("timeline-page");
  const smsBtn = page.querySelectorAll("button").find((b) => b.dataset.secureOtpMethod === "sms");
  assert.ok(smsBtn);
  smsBtn.click();
  await new Promise((r) => setTimeout(r, 20));

  assert.equal(vmEnv.appHooks.RaloTimeline.getState().loginStep, "secure_verification");
  assert.equal(vmEnv.byId.get("tl-secure-otp-err").textContent, "Zalo tu choi gui ma o phien nay");
  assert.equal(vmEnv.byId.get("tl-seq-load").disabled, false, "Mục 1 vẫn bấm được sau khi mục 2 báo lỗi");
  assert.ok(vmEnv.byId.get("tl-secure-qr-img"), "Mục 3 QR vẫn giữ nguyên sau khi mục 2 báo lỗi");
  assert.equal(getQrTimers(vmEnv).length, 2, "polling QR vẫn chạy khi mục 2 từ chối");

  // Khi sent: true -> dừng polling và chuyển sang màn hình nhập OTP
  otpSent = true;
  const smsBtn2 = page.querySelectorAll("button").find((b) => b.dataset.secureOtpMethod === "sms");
  smsBtn2.click();
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(vmEnv.appHooks.RaloTimeline.getState().loginStep, "otp");
  assert.equal(getQrTimers(vmEnv).length, 0, "chuyển sang màn hình OTP phải dừng polling QR");
  assert.ok(vmEnv.byId.get("tl-otp-code"));
});
