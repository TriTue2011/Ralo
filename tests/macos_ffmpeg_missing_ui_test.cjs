"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");
const CALL_VIDEO_JS_PATH = path.join(ROOT, "static/zalo/call-video.js");
const CALL_JS_PATH = path.join(ROOT, "static/zalo/call.js");

const FFMPEG_MISSING_MSG = "Thiếu ffmpeg — không gửi/nhận được hình";

function flushMicrotasks(n = 10) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function makeMockElementFactory() {
  const makeEl = (id, tag = "div") => {
    let text = "";
    const attrs = Object.create(null);
    const cssVars = Object.create(null);
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {
        setProperty(k, v) { cssVars[k] = String(v); },
        getPropertyValue(k) { return cssVars[k] || ""; },
        removeProperty(k) { delete cssVars[k]; },
      },
      dataset: {},
      children: [],
      listeners: {},
      firstChild: null,
      parentElement: null,
      parentNode: null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      selected: false,
      open: false,
      _classSet: new Set(),
      get className() { return [...this._classSet].join(" "); },
      set className(v) { this._classSet = new Set(String(v || "").split(/\s+/).filter(Boolean)); },
      src: "",
      href: "",
      type: "",
      title: "",
      muted: false,
      autoplay: false,
      playsInline: false,
      srcObject: null,
      naturalWidth: 720,
      naturalHeight: 1280,
      onload: null,
      onerror: null,
      classList: {
        add(...xs) { xs.forEach((x) => x && el._classSet.add(x)); },
        remove(...xs) { xs.forEach((x) => x && el._classSet.delete(x)); },
        toggle(x, f) {
          if (f === undefined) { if (el._classSet.has(x)) el._classSet.delete(x); else el._classSet.add(x); }
          else if (f) el._classSet.add(x);
          else el._classSet.delete(x);
          return el._classSet.has(x);
        },
        contains(x) { return el._classSet.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const event = Object.assign({
          target: el,
          currentTarget: el,
          preventDefault() {},
          stopPropagation() {},
        }, ev);
        for (const fn of [...(this.listeners[event.type] || [])]) fn.call(el, event);
        return event;
      },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const ch of c.children) { ch.parentNode = this; ch.parentElement = this; }
          this.children.push(...c.children);
          c.children = [];
          this.firstChild = this.children[0] || null;
          return c;
        }
        if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        this.children.push(c);
        this.firstChild = this.children[0] || null;
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        if (ref) {
          const idx = this.children.indexOf(ref);
          if (idx >= 0) this.children.splice(idx, 0, c);
          else this.children.push(c);
        } else {
          this.children.unshift(c);
        }
        this.firstChild = this.children[0] || null;
        return c;
      },
      prepend(...cs) {
        for (const c of cs.flat().reverse()) {
          if (c === null || c === undefined || c === false) continue;
          this.insertBefore(typeof c === "object" ? c : { nodeType: 3, textContent: String(c) }, this.firstChild);
        }
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c === null || c === undefined || c === false) continue;
          this.appendChild(typeof c === "object" ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      replaceChildren(...cs) {
        for (const ch of this.children) { if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; } }
        this.children = [];
        this.firstChild = null;
        this.append(...cs);
      },
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
          this.parentNode.firstChild = this.parentNode.children[0] || null;
        }
        this.parentNode = null;
        this.parentElement = null;
      },
      focus() {},
      blur() {},
      click() { this.dispatchEvent({ type: "click" }); },
      closest() { return null; },
      getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; },
      setAttribute(k, v) {
        if (k === "id") this.id = String(v);
        else if (k === "class") this.className = String(v);
        else if (k === "src") this.src = String(v);
        attrs[k] = String(v);
      },
      getAttribute(k) { return k in attrs ? attrs[k] : null; },
      hasAttribute(k) { return k in attrs; },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "src") this.src = "";
      },
      querySelector(sel) { return findOne(this, sel); },
      querySelectorAll(sel) { return findAll(this, sel); },
      get textContent() {
        if (this.children.length) return this.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
        return text;
      },
      set textContent(v) {
        const s = String(v ?? "");
        text = s;
        this.children = s ? [{ nodeType: 3, nodeValue: s, textContent: s }] : [];
        this.firstChild = this.children[0] || null;
      },
    };
    return el;
  };

  function matchesSel(node, sel) {
    if (!node || node.nodeType !== 1) return false;
    if (sel.startsWith(".")) return node.classList.contains(sel.slice(1));
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    return node.tagName === sel.toUpperCase();
  }
  function findAll(root, sel, out = []) {
    const parts = String(sel || "").trim().split(/\s+/).filter(Boolean);
    if (parts.length > 1) {
      let cur = [root];
      for (const part of parts) {
        const next = [];
        for (const n of cur) findAll(n, part, next);
        cur = next;
      }
      out.push(...cur);
      return out;
    }
    const single = parts[0] || "";
    for (const c of root.children || []) {
      if (c && c.nodeType === 1) {
        if (matchesSel(c, single)) out.push(c);
        findAll(c, single, out);
      }
    }
    return out;
  }
  function findOne(root, sel) {
    return findAll(root, sel)[0] || null;
  }

  return { makeEl, findAll, findOne };
}

function createMainAppHarness(opts = {}) {
  const { makeEl, findAll, findOne } = makeMockElementFactory();
  const elements = new Map();
  const storage = new Map();

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const ensureEl = (id, tag = "div") => {
    const el = makeEl(id, tag);
    elements.set(id, el);
    body.appendChild(el);
    return el;
  };

  for (const id of [
    "app", "mainpane", "pane-chat", "msgs", "msg-in", "q", "list", "list-foot", "chips", "info",
    "btn-info", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog",
    "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload",
    "chat-back", "me-btn", "acc-quick", "acc-quick-row", "qr", "qr-choose", "qr-scan", "qr-status",
    "qr-slot", "qr-again", "qr-back", "qr-switch", "stickers", "emoji", "callcard", "vidwin",
    "dot-chats", "dot-watch", "dot-calls", "toast", "chat-notice", "chat-av", "chat-name", "chat-sub",
    "selbar", "file-in", "img-in", "contacts-page", "contacts-title", "set-page", "pane-settings",
    "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub",
  ]) {
    const el = ensureEl(id);
    if (id === "pane-chat") {
      const head = makeEl("", "div");
      head.className = "head";
      head.append(makeEl("", "div"));
      el.append(head);
    }
    if (id === "pane-settings") {
      const hn = makeEl("", "div");
      hn.className = "head-name";
      el.append(hn);
    }
    if (id === "mainpane") {
      const comp = makeEl("composer", "div");
      elements.set("composer", comp);
      const ci = makeEl("", "div");
      ci.className = "cinput";
      comp.append(ci);
      el.append(comp);
    }
  }
  const qWrap1 = makeEl("", "div");
  const qWrap2 = makeEl("", "div");
  qWrap2.appendChild(elements.get("q"));
  qWrap1.appendChild(qWrap2);
  body.appendChild(qWrap1);

  const document = {
    documentElement,
    body,
    title: "Ralo",
    hidden: false,
    visibilityState: "visible",
    activeElement: null,
    fullscreenEnabled: false,
    webkitFullscreenEnabled: false,
    fullscreenElement: null,
    webkitFullscreenElement: null,
    getElementById: (id) => elements.get(id) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, nodeValue: String(t ?? ""), textContent: String(t ?? "") }),
    createDocumentFragment: () => makeEl("", "#fragment"),
    addEventListener() {},
    removeEventListener() {},
  };

  let hook = null;
  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat, URLSearchParams,
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    requestAnimationFrame: (fn) => { fn(); return 1; },
    cancelAnimationFrame: () => {},
    performance: { now: () => 1000 },
    matchMedia: () => ({ matches: false, addEventListener() {}, addListener() {} }),
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    location: { protocol: "http:", hostname: "127.0.0.1", href: "http://127.0.0.1:8080/", origin: "http://127.0.0.1:8080" },
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: true,
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    navigator: {
      userAgent: "Mozilla/5.0 (Macintosh)",
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => { throw new Error("unexpected"); } },
    },
    addEventListener() {},
    removeEventListener() {},
    Image: class MockImg { constructor() { this.src = ""; } },
    EventSource: class MockES { addEventListener() {} close() {} },
    fetch: async (url) => {
      const u = String(url);
      if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ desktop: opts.desktop ?? "web", logged_in: true }) };
      if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ uid: "acc1", login: true, sync: "running", client: "pc" }) };
      if (u.startsWith("/api/call/media")) return { ok: true, status: 200, json: async () => opts.mediaStatus ?? { ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false } } };
      if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
      return { ok: true, status: 200, json: async () => ({ ok: true, friends: { rows: [] }, groups: { rows: [] }, conversations: [] }) };
    },
    document,
    __ZALO_TEST_HOOK__: (h) => { hook = h; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(APP_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__");
  return { sandbox, hook, getEl: (id) => elements.get(id), findAll, findOne };
}

function createCallVideoHarness() {
  const { makeEl, findAll } = makeMockElementFactory();
  const elements = new Map();
  const documentElement = makeEl("html", "html");
  const body = makeEl("body", "body");
  const stage = makeEl("cv-stage", "main");
  const box = makeEl("cv-box", "div");
  box.className = "vvbox cv-box";
  const remoteImg = makeEl("cv-remote", "img");
  const waitEl = makeEl("cv-wait", "div");
  waitEl.className = "vv-wait";
  waitEl.textContent = "Đang chờ hình…";
  const selfBox = makeEl("cv-self", "div");
  selfBox.className = "vv-self cam-off";
  const selfImg = makeEl("cv-self-img", "img");
  const selfOff = makeEl("cv-self-off", "div");
  const selfAv = makeEl("cv-self-av", "span");
  const selfLbl = makeEl("cv-self-lbl", "span");
  const nmEl = makeEl("cv-nm", "span");
  const tmEl = makeEl("cv-tm", "span");
  const btnFit = makeEl("cv-fit", "button");
  const btnSwap = makeEl("cv-swap", "button");
  const btnFs = makeEl("cv-fs", "button");
  const btnDock = makeEl("cv-dock", "button");

  selfOff.append(selfAv, selfLbl);
  selfBox.append(selfImg, selfOff);
  box.append(remoteImg, waitEl, selfBox);
  stage.append(box);
  body.append(stage);

  for (const el of [stage, box, remoteImg, waitEl, selfBox, selfImg, selfOff, selfAv, selfLbl, nmEl, tmEl, btnFit, btnSwap, btnFs, btnDock]) {
    elements.set(el.id, el);
  }

  const document = {
    documentElement,
    body,
    title: "Cuộc gọi video — Ralo",
    fullscreenEnabled: false,
    webkitFullscreenEnabled: false,
    fullscreenElement: null,
    webkitFullscreenElement: null,
    getElementById: (id) => elements.get(id) || null,
    createElement: (tag) => makeEl("", tag),
    addEventListener() {},
    removeEventListener() {},
  };

  let hook = null;
  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat, URLSearchParams,
    Image: class MockImg { constructor() { this.src = ""; } },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    location: { pathname: "/call-video", search: "?call_id=501", hash: "" },
    history: { replaceState() {} },
    navigator: { mediaDevices: { getUserMedia: async () => { throw new Error("unexpected"); } } },
    close: () => {},
    fetch: async () => ({ ok: true, status: 200, json: async () => ({}) }),
    document,
    __CALL_VIDEO_TEST_HOOK__: (h) => { hook = h; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(CALL_VIDEO_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __CALL_VIDEO_TEST_HOOK__");
  return { sandbox, hook, getEl: (id) => elements.get(id), findAll };
}

function createCallHarness() {
  const { makeEl } = makeMockElementFactory();
  const elements = new Map();
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };
  const storage = new Map();
  const document = {
    getElementById: (id) => getEl(String(id)),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, nodeValue: String(t ?? ""), textContent: String(t ?? "") }),
    documentElement: makeEl("html", "html"),
    body: makeEl("body", "body"),
    title: "",
  };

  let hook = null;
  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    Image: class MockImg { constructor() { this.src = ""; } },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    document,
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    location: { href: "http://127.0.0.1:8080/call" },
    performance: { now: () => 1000 },
    close: () => {},
    fetch: async () => ({ ok: true, status: 200, json: async () => ({}) }),
    __CALL_TEST_HOOK__: (h) => { hook = h; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(CALL_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __CALL_TEST_HOOK__");
  return { sandbox, hook, getEl };
}

function makeCallVariants() {
  return [
    {
      label: "media.ffmpeg_missing === true",
      build: (base) => ({ ...base, media: { ...(base.media || {}), ffmpeg_missing: true } }),
    },
    {
      label: "media.video_error === 'video_ffmpeg_missing'",
      build: (base) => ({ ...base, media: { ...(base.media || {}), video_error: "video_ffmpeg_missing" } }),
    },
    {
      label: "media.video.error === 'video_ffmpeg_missing'",
      build: (base) => ({ ...base, media: { ...(base.media || {}), video: { error: "video_ffmpeg_missing" } } }),
    },
    {
      label: "diag.video_ffmpeg_missing === true",
      build: (base) => ({ ...base, diag: { ...(base.diag || {}), video_ffmpeg_missing: true } }),
    },
  ];
}

describe("macOS missing ffmpeg UI warnings", () => {
  it("normal state keeps default wait text without ffmpeg warning across app.js, call-video.js, and call.js", async () => {
    const app = createMainAppHarness();
    await flushMicrotasks();

    const normalCall = {
      call_id: "100",
      thread_id: "t1",
      peer: "Anh A",
      type: "video",
      status: "answered",
      answered_at: Math.floor(Date.now() / 1000),
      media: { settling: false, counters: { rtp_rx: 5, video_rx: 1 } },
    };
    app.hook.S.calls.active = normalCall;
    app.hook.renderCallCard();

    const card = app.getEl("callcard");
    const alerts = app.findAll(card, ".warn").map((el) => el.textContent);
    assert.equal(alerts.includes(FFMPEG_MISSING_MSG), false, "renderCallCard must not show ffmpeg missing warning in normal state");

    const vvEl = app.hook.videoView(normalCall, normalCall.media.counters);
    const vvWait = app.findOne(vvEl, ".vv-wait");
    assert.ok(vvWait, "expected .vv-wait inside videoView");
    assert.equal(vvWait.textContent, "Đang chờ hình từ điện thoại…");
    assert.equal(vvWait.classList.contains("warn"), false);

    const cv = createCallVideoHarness();
    await flushMicrotasks();
    cv.hook.S.call = { ...normalCall, call_id: "501" };
    cv.hook.render();
    assert.equal(cv.getEl("cv-wait").textContent, "Đang chờ hình…");
    assert.equal(cv.getEl("cv-wait").classList.contains("warn"), false);

    const cw = createCallHarness();
    await flushMicrotasks();
    cw.hook.S.call = { ...normalCall };
    cw.hook.render();
    assert.equal(cw.getEl("cw-wait").textContent, "Đang chờ hình…");
    assert.equal(cw.getEl("cw-wait").classList.contains("warn"), false);
  });

  for (const variant of makeCallVariants()) {
    it(`shows missing ffmpeg warning on all 3 UIs when ${variant.label}`, async () => {
      const base = {
        call_id: "200",
        thread_id: "t2",
        peer: "Chi B",
        type: "video",
        status: "answered",
        answered_at: Math.floor(Date.now() / 1000),
        media: { settling: false, counters: { rtp_rx: 5, video_rx: 1 } },
      };
      const callMissing = variant.build(base);

      // 1. app.js: renderCallCard() + videoView()
      const app = createMainAppHarness();
      await flushMicrotasks();
      app.hook.S.calls.active = callMissing;
      app.hook.renderCallCard();

      const card = app.getEl("callcard");
      const warnEls = app.findAll(card, ".warn");
      const alertEl = warnEls.find((el) => el.textContent === FFMPEG_MISSING_MSG);
      assert.ok(alertEl, `app.js renderCallCard missing warning for ${variant.label}`);
      assert.equal(alertEl.getAttribute("role"), "alert");

      const vvEl = app.hook.videoView(callMissing, callMissing.media.counters);
      const vvWait = app.findOne(vvEl, ".vv-wait");
      assert.equal(vvWait.textContent, FFMPEG_MISSING_MSG);
      assert.equal(vvWait.classList.contains("warn"), true);

      // Updating existing videoView from normal -> missing -> normal updates text and warn class
      app.hook.S.calls.active = base;
      app.hook.videoView(base, base.media.counters);
      assert.equal(vvWait.textContent, "Đang chờ hình từ điện thoại…");
      assert.equal(vvWait.classList.contains("warn"), false);
      app.hook.videoView(callMissing, callMissing.media.counters);
      assert.equal(vvWait.textContent, FFMPEG_MISSING_MSG);
      assert.equal(vvWait.classList.contains("warn"), true);

      // 2. call-video.js: #cv-wait
      const cv = createCallVideoHarness();
      await flushMicrotasks();
      cv.hook.S.call = { ...callMissing, call_id: "501" };
      cv.hook.render();
      assert.equal(cv.getEl("cv-wait").textContent, FFMPEG_MISSING_MSG);
      assert.equal(cv.getEl("cv-wait").classList.contains("warn"), true);

      // 3. call.js: #cw-wait
      const cw = createCallHarness();
      await flushMicrotasks();
      cw.hook.S.call = callMissing;
      cw.hook.render();
      assert.equal(cw.getEl("cw-wait").textContent, FFMPEG_MISSING_MSG);
      assert.equal(cw.getEl("cw-wait").classList.contains("warn"), true);
    });
  }

  it("app.js applyCm(id, { ffmpeg_missing: true }) updates card & videoView, preserves flag on {}, and resets on call end/switch", async () => {
    const app = createMainAppHarness();
    await flushMicrotasks();

    const callA = {
      call_id: "301",
      thread_id: "t3",
      peer: "Ban C",
      type: "video",
      status: "answered",
      answered_at: Math.floor(Date.now() / 1000),
      media: { settling: false, counters: { rtp_rx: 5, video_rx: 1 } },
    };
    app.hook.S.calls.active = callA;
    app.hook.renderCallCard();

    app.hook.applyCm("301", { ffmpeg_missing: true });
    assert.equal(app.hook.S.cm.ffmpegMissing, true);

    const card = app.getEl("callcard");
    assert.ok(app.findAll(card, ".warn").some((el) => el.textContent === FFMPEG_MISSING_MSG));
    const vvEl = app.hook.videoView(callA, callA.media.counters);
    const vvWait = app.findOne(vvEl, ".vv-wait");
    assert.equal(vvWait.textContent, FFMPEG_MISSING_MSG);
    assert.equal(vvWait.classList.contains("warn"), true);

    // toggleMedia error passes {} -> must NOT clear ffmpegMissing
    app.hook.applyCm("301", {});
    assert.equal(app.hook.S.cm.ffmpegMissing, true);
    assert.ok(app.findAll(card, ".warn").some((el) => el.textContent === FFMPEG_MISSING_MSG));

    // Ending call resets S.cm.ffmpegMissing
    app.hook.S.calls.active = null;
    app.hook.renderCallCard();
    assert.equal(app.hook.S.cm.ffmpegMissing, false);

    // Switching directly from call 301 (ffmpegMissing=true) to call 302 resets S.cm.ffmpegMissing
    app.hook.S.calls.active = callA;
    app.hook.renderCallCard();
    app.hook.applyCm("301", { ffmpeg_missing: true });
    assert.equal(app.hook.S.cm.ffmpegMissing, true);

    const callB = { ...callA, call_id: "302", peer: "Ban D" };
    app.hook.S.calls.active = callB;
    app.hook.renderCallCard();
    assert.equal(app.hook.S.cm.ffmpegMissing, false);
    assert.equal(app.findAll(card, ".warn").some((el) => el.textContent === FFMPEG_MISSING_MSG), false);
  });

  it("app.js and call.js MEDIA_ERR map video_ffmpeg_missing and khong_tim_thay_ffmpeg", async () => {
    const app = createMainAppHarness();
    const cw = createCallHarness();
    await flushMicrotasks();

    assert.equal(app.hook.MEDIA_ERR.video_ffmpeg_missing, FFMPEG_MISSING_MSG);
    assert.equal(app.hook.MEDIA_ERR.khong_tim_thay_ffmpeg, FFMPEG_MISSING_MSG);
    assert.equal(cw.hook.MEDIA_ERR.video_ffmpeg_missing, FFMPEG_MISSING_MSG);
    assert.equal(cw.hook.MEDIA_ERR.khong_tim_thay_ffmpeg, FFMPEG_MISSING_MSG);
  });
});
