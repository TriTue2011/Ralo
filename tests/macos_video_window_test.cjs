"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");
const CALL_VIDEO_HTML_PATH = path.join(ROOT, "static/zalo/call-video.html");
const CALL_VIDEO_CSS_PATH = path.join(ROOT, "static/zalo/call-video.css");
const CALL_VIDEO_JS_PATH = path.join(ROOT, "static/zalo/call-video.js");

function flushMicrotasks(n = 12) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function makeMockElementFactory() {
  const makeEl = (id, tag = "div") => {
    let text = "";
    const attrs = Object.create(null);
    const cssVars = Object.create(null);
    const styleObj = {
      setProperty(k, v) { cssVars[k] = String(v); },
      getPropertyValue(k) { return cssVars[k] || ""; },
      removeProperty(k) { delete cssVars[k]; },
    };
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: styleObj,
      _cssVars: cssVars,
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
        if (ev && ev._isMockEvent) {
          ev.currentTarget = el;
          for (const fn of [...(this.listeners[ev.type] || [])]) fn.call(el, ev);
          if (!ev._stopped && el.parentNode && typeof el.parentNode.dispatchEvent === "function") {
            el.parentNode.dispatchEvent(ev);
          }
          return ev;
        }
        let prevented = !!(ev && ev.defaultPrevented);
        const event = Object.assign({
          target: el,
          currentTarget: el,
          _isMockEvent: true,
          _stopped: false,
          preventDefault() { prevented = true; },
          stopPropagation() { this._stopped = true; },
          get defaultPrevented() { return prevented; },
        }, ev);
        for (const fn of [...(this.listeners[event.type] || [])]) fn.call(el, event);
        if (!event._stopped && el.parentNode && typeof el.parentNode.dispatchEvent === "function") {
          el.parentNode.dispatchEvent(event);
        }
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
  const docListeners = new Map();
  const ipcMessages = [];
  const fetchCalls = [];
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
    "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog",
    "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload",
    "chat-back", "me-btn", "qr", "qr-choose", "qr-scan", "qr-status",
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
    addEventListener(type, fn) { (docListeners.get(type) || docListeners.set(type, []).get(type)).push(fn); },
    removeEventListener(type, fn) {
      const arr = docListeners.get(type) || [];
      docListeners.set(type, arr.filter((f) => f !== fn));
    },
  };

  let openedWindows = [];
  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    fetchCalls.push({ url: u, method: init.method || "GET", body: init.body || null });
    if (u.startsWith("/api/app/status")) {
      return { ok: true, status: 200, json: async () => ({ desktop: opts.desktop ?? "macos", logged_in: true }) };
    }
    if (u.startsWith("/api/status")) {
      return { ok: true, status: 200, json: async () => ({ uid: opts.uid ?? "acc1", login: true, sync: "running", client: "pc" }) };
    }
    if (u.startsWith("/api/call/media")) {
      return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false } }) };
    }
    if (u.startsWith("/api/calls")) {
      const active = typeof opts.getActive === "function" ? opts.getActive() : null;
      return { ok: true, status: 200, json: async () => ({ active, calls: [] }) };
    }
    if (u.startsWith("/api/contacts")) {
      return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    }
    if (u.startsWith("/api/conversations")) {
      return { ok: true, status: 200, json: async () => ({ conversations: [] }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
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
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => { throw new Error("unexpected getUserMedia"); },
      },
    },
    addEventListener() {},
    removeEventListener() {},
    Image: class MockImg { constructor() { this.src = ""; } },
    EventSource: class MockES { addEventListener() {} close() {} },
    fetch: fetchImpl,
    open: (url, name) => {
      const w = { url, name, closed: false, focus() {}, close() { this.closed = true; } };
      openedWindows.push(w);
      return w;
    },
    document,
    __ZALO_TEST_HOOK__: (h) => { hook = h; },
  };
  if (opts.withIpc !== false) {
    sandbox.ipc = {
      postMessage(msg) { ipcMessages.push(JSON.parse(String(msg))); },
    };
  }
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(APP_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to be registered");

  return {
    sandbox,
    hook,
    getEl: (id) => elements.get(id),
    findAll,
    findOne,
    ipcMessages,
    fetchCalls,
    openedWindows,
  };
}

function createCallVideoHarness(opts = {}) {
  const { makeEl, findAll, findOne } = makeMockElementFactory();
  const elements = new Map();
  const docListeners = new Map();
  const ipcMessages = [];
  const fetchCalls = [];
  const timers = new Map();
  const intervals = [];
  const images = [];
  const replaceStateCalls = [];
  let nextTimerId = 1;
  let closeCalls = 0;
  let getGumCalls = 0;
  let fullscreenEl = null;
  let fsExitCalls = 0;

  const documentElement = makeEl("html", "html");
  const body = makeEl("body", "body");
  const stage = makeEl("cv-stage", "main");
  const box = makeEl("cv-box", "div");
  box.className = "vvbox cv-box";
  const remoteImg = makeEl("cv-remote", "img");
  remoteImg.className = "vview";
  const waitEl = makeEl("cv-wait", "div");
  waitEl.className = "vv-wait";
  waitEl.textContent = "Đang chờ hình…";
  const selfBox = makeEl("cv-self", "div");
  selfBox.className = "vv-self cam-off";
  const selfImg = makeEl("cv-self-img", "img");
  selfImg.className = "vv-self-vid";
  selfImg.hidden = true;
  const selfOff = makeEl("cv-self-off", "div");
  selfOff.className = "vv-self-off";
  const selfAv = makeEl("cv-self-av", "span");
  selfAv.className = "av sm";
  const selfLbl = makeEl("cv-self-lbl", "span");
  selfLbl.className = "vv-self-off-lbl";
  selfLbl.textContent = "Camera tắt";
  const selfTag = makeEl("", "span");
  selfTag.className = "vv-self-tag";
  selfTag.textContent = "Bạn";
  const bar = makeEl("cv-bar", "header");
  bar.className = "cv-bar";
  const nmEl = makeEl("cv-nm", "span");
  nmEl.className = "cv-nm";
  nmEl.textContent = "Cuộc gọi video";
  const tmEl = makeEl("cv-tm", "span");
  tmEl.className = "cv-tm";
  const btnFit = makeEl("cv-fit", "button");
  btnFit.className = "cv-btn";
  const btnSwap = makeEl("cv-swap", "button");
  btnSwap.className = "cv-btn";
  const btnFs = makeEl("cv-fs", "button");
  btnFs.className = "cv-btn";
  const btnDock = makeEl("cv-dock", "button");
  btnDock.className = "cv-btn cv-dock";

  selfOff.append(selfAv, selfLbl);
  selfBox.append(selfImg, selfOff, selfTag);
  bar.append(nmEl, tmEl, btnFit, btnSwap, btnFs, btnDock);
  box.append(remoteImg, waitEl, selfBox, bar);
  stage.append(box);
  body.append(stage);

  for (const el of [stage, box, remoteImg, waitEl, selfBox, selfImg, selfOff, selfAv, selfLbl, bar, nmEl, tmEl, btnFit, btnSwap, btnFs, btnDock]) {
    elements.set(el.id, el);
  }

  const document = {
    documentElement,
    body,
    title: "Cuộc gọi video — Ralo",
    fullscreenEnabled: opts.fullscreenEnabled ?? true,
    webkitFullscreenEnabled: opts.fullscreenEnabled ?? true,
    get fullscreenElement() { return fullscreenEl; },
    get webkitFullscreenElement() { return fullscreenEl; },
    exitFullscreen() {
      fsExitCalls++;
      fullscreenEl = null;
      dispatchDocEvent("fullscreenchange", {});
      return Promise.resolve();
    },
    webkitExitFullscreen() {
      fsExitCalls++;
      fullscreenEl = null;
      dispatchDocEvent("webkitfullscreenchange", {});
    },
    getElementById: (id) => elements.get(id) || null,
    createElement: (tag) => makeEl("", tag),
    addEventListener(type, fn) { (docListeners.get(type) || docListeners.set(type, []).get(type)).push(fn); },
    removeEventListener(type, fn) {
      const arr = docListeners.get(type) || [];
      docListeners.set(type, arr.filter((f) => f !== fn));
    },
  };

  function dispatchDocEvent(type, ev = {}) {
    let prevented = false;
    const event = Object.assign({
      type,
      target: document,
      preventDefault() { prevented = true; },
      stopPropagation() {},
      get defaultPrevented() { return prevented; },
    }, ev);
    for (const fn of [...(docListeners.get(type) || [])]) fn(event);
    return event;
  }

  class FakeImage {
    constructor() {
      this.src = "";
      this.onload = null;
      this.onerror = null;
      images.push(this);
    }
  }

  const locObj = {
    pathname: "/call-video",
    search: opts.search ?? "?call_id=501&account=acc9",
    hash: "",
  };

  let hook = null;
  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat, URLSearchParams,
    Image: FakeImage,
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearTimeout: (id) => {
      if (id !== undefined && id !== null && timers.has(id)) {
        timers.get(id).cleared = true;
        timers.delete(id);
      }
    },
    setInterval: (fn, ms) => {
      const item = { fn, ms };
      intervals.push(item);
      return intervals.length;
    },
    clearInterval: () => {},
    location: locObj,
    history: {
      replaceState(state, title, url) {
        replaceStateCalls.push({ state, title, url });
        const qIdx = String(url).indexOf("?");
        locObj.search = qIdx >= 0 ? String(url).slice(qIdx) : "";
      },
    },
    navigator: {
      mediaDevices: {
        getUserMedia: async () => {
          getGumCalls++;
          throw new Error("getUserMedia must never be called in call-video.js");
        },
      },
    },
    close: () => { closeCalls++; },
    fetch: async (url, init = {}) => {
      const u = String(url);
      fetchCalls.push({ url: u, method: init.method || "GET" });
      if (typeof opts.fetch === "function") return opts.fetch(u, init);
      return { ok: true, status: 200, json: async () => ({}) };
    },
    document,
    __CALL_VIDEO_TEST_HOOK__: (h) => { hook = h; },
  };
  if (opts.withIpc !== false) {
    sandbox.ipc = {
      postMessage(msg) { ipcMessages.push(JSON.parse(String(msg))); },
    };
  }
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(CALL_VIDEO_JS_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __CALL_VIDEO_TEST_HOOK__ to be registered");

  return {
    sandbox,
    hook,
    getEl: (id) => elements.get(id),
    findAll,
    findOne,
    ipcMessages,
    fetchCalls,
    timers,
    intervals,
    images,
    replaceStateCalls,
    dispatchDocEvent,
    setFullscreenEl: (el) => {
      fullscreenEl = el;
      dispatchDocEvent("fullscreenchange", {});
    },
    getFsExitCalls: () => fsExitCalls,
    getCloseCalls: () => closeCalls,
    getGumCalls: () => getGumCalls,
    fireTimersByDelay: (ms) => {
      const matching = [...timers.values()].filter((t) => t.ms === ms && !t.cleared);
      for (const t of matching) {
        timers.delete(t.id);
        t.fn();
      }
      return matching.length;
    },
  };
}

describe("macOS standalone video window (app.js + call-video.*)", () => {
  it("1. macOS video call sends open_video_window + update_video_window IPC, hides inline #vidwin, and preserves #callcard controls", async () => {
    let activeCall = {
      call_id: "1001",
      thread_id: "peer-1",
      peer: "Khách A",
      type: "video",
      status: "answered",
      answered_at: 1000,
      media: { settling: false, counters: { rtp_tx: 10, rtp_rx: 12, video_rx: 5 } },
    };
    const env = createMainAppHarness({ desktop: "macos", uid: "acc-mac-1", getActive: () => activeCall });
    await flushMicrotasks();
    env.ipcMessages.length = 0; // Bỏ qua IPC khởi động (set_notification_badge) trước khi kiểm IPC cuộc gọi

    env.hook.S.desktop = "macos";
    env.hook.S.uid = "acc-mac-1";
    env.hook.S.calls.active = activeCall;
    env.hook.S.cm.id = "1001";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();

    assert.equal(env.ipcMessages.length, 1);
    assert.deepEqual(env.ipcMessages[0], {
      type: "open_video_window",
      call_id: "1001",
      title: "Khách A",
      account: "acc-mac-1",
    });

    const vidwin = env.getEl("vidwin");
    assert.equal(vidwin.hidden, true, "inline #vidwin must remain hidden on macOS when video window is open");
    assert.equal(vidwin.children.length, 0);
    assert.equal(env.hook.S.vv, null);

    const card = env.getEl("callcard");
    assert.equal(card.hidden, false);
    assert.equal(card.dataset.video, "0");
    assert.ok(env.findOne(card, ".zcall-bar"), "media toggles (.zcall-bar) must remain in #callcard");
    assert.ok(env.findOne(card, ".zcall-vol"), "gain controls (.zcall-vol) must remain in #callcard");
    assert.ok(env.findOne(card, ".end"), "end call button must remain in #callcard");
    const ctrlBtns = env.findAll(card, "button");
    for (const ctrl of ["mic", "cam", "spk", "swap", "fs", "hang"]) {
      assert.ok(
        ctrlBtns.some((b) => b.getAttribute("data-ctrl") === ctrl),
        `expected [data-ctrl="${ctrl}"] button in #callcard`
      );
    }

    const bar = env.findOne(card, ".mac-vwin-bar");
    assert.ok(bar, "mac-vwin-bar must be shown in #callcard");
    assert.match(bar.textContent, /Video đang ở cửa sổ riêng/);
    const btns = env.findAll(bar, "button");
    const focusBtn = btns.find((b) => /Hiện cửa sổ/.test(b.textContent));
    assert.ok(focusBtn, "expected 'Hiện cửa sổ' button");
    focusBtn.click();
    assert.deepEqual(env.ipcMessages[1], { type: "focus_video_window" });

    // Peer name updates -> sends update_video_window without re-opening
    activeCall = { ...activeCall, peer: "Nguyễn Văn A" };
    env.hook.S.calls.active = activeCall;
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.length, 3);
    assert.deepEqual(env.ipcMessages[2], {
      type: "update_video_window",
      call_id: "1001",
      title: "Nguyễn Văn A",
    });
  });

  it("2. macOS voice call sends NO video window IPC and hides mac-vwin-bar", async () => {
    const env = createMainAppHarness({ desktop: "macos", uid: "acc-mac-2" });
    await flushMicrotasks();
    env.ipcMessages.length = 0; // Bỏ qua IPC khởi động (set_notification_badge) trước khi kiểm IPC cuộc gọi

    env.hook.S.desktop = "macos";
    env.hook.S.calls.active = {
      call_id: "2001",
      thread_id: "peer-2",
      peer: "Bạn Thoại",
      type: "user",
      status: "answered",
      answered_at: 1000,
      media: { settling: false, counters: { rtp_tx: 5, rtp_rx: 5, video_rx: 0 } },
    };
    env.hook.S.cm.id = "2001";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();

    assert.equal(env.ipcMessages.length, 0, "voice call must not emit any video window IPC");
    assert.equal(env.getEl("vidwin").hidden, true);
    assert.equal(env.findOne(env.getEl("callcard"), ".mac-vwin-bar"), null);
    assert.ok(env.findOne(env.getEl("callcard"), ".zcall-bar"), "voice call controls must render .zcall-bar on macOS");
    assert.equal(env.findAll(env.getEl("callcard"), "button").some((b) => b.getAttribute("data-ctrl") === "cam"), false, "voice call must not render camera button");
  });

  it("3. voice -> video upgrade opens video window and video -> voice downgrade closes it", async () => {
    const env = createMainAppHarness({ desktop: "macos", uid: "acc-mac-3" });
    await flushMicrotasks();
    env.ipcMessages.length = 0; // Bỏ qua IPC khởi động (set_notification_badge) trước khi kiểm IPC cuộc gọi

    env.hook.S.desktop = "macos";
    env.hook.S.uid = "acc-mac-3";
    const call = {
      call_id: "3001",
      thread_id: "peer-3",
      peer: "Bạn Nâng Cấp",
      type: "user",
      status: "answered",
      answered_at: 1000,
      media: { settling: false, counters: { video_rx: 0 } },
    };
    env.hook.S.calls.active = call;
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.length, 0);

    // Upgrade via video_rx > 0 (or type === 'video')
    env.hook.S.calls.active = { ...call, type: "video", media: { settling: false, counters: { video_rx: 3 } } };
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.length, 1);
    assert.equal(env.ipcMessages[0].type, "open_video_window");
    assert.equal(env.hook.macVideoWinOpen(), true);

    // Downgrade back to voice
    env.hook.S.calls.active = { ...call, type: "user", media: { settling: false, counters: { video_rx: 0 } } };
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.length, 2);
    assert.deepEqual(env.ipcMessages[1], { type: "close_video_window" });
    assert.equal(env.hook.macVideoWinOpen(), false);
  });

  it("4. call end closes video window and resets dockedCallId so next call opens cleanly", async () => {
    const env = createMainAppHarness({ desktop: "macos", uid: "acc-mac-4" });
    await flushMicrotasks();

    env.hook.S.desktop = "macos";
    env.hook.S.uid = "acc-mac-4";
    env.hook.S.calls.active = {
      call_id: "4001",
      thread_id: "peer-4",
      peer: "Bạn 4",
      type: "video",
      status: "answered",
      answered_at: 1000,
      media: { settling: false, counters: { video_rx: 1 } },
    };
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.at(-1).type, "open_video_window");

    // User docks, setting dockedCallId
    env.hook.dockMacVideoWindow();
    assert.equal(env.hook.S.macVideoWin.dockedCallId, "4001");
    assert.equal(env.ipcMessages.at(-1).type, "close_video_window");

    // Call ends -> dockedCallId must reset
    env.hook.S.calls.active = null;
    env.hook.renderCallCard();
    assert.equal(env.hook.S.macVideoWin.dockedCallId, "");
    assert.equal(env.getEl("vidwin").hidden, true);
    assert.equal(env.hook.S.vv, null);

    // Next video call opens normally again
    env.hook.S.calls.active = {
      call_id: "4002",
      thread_id: "peer-4",
      peer: "Bạn 4",
      type: "video",
      status: "answered",
      answered_at: 2000,
      media: { settling: false, counters: { video_rx: 1 } },
    };
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.at(-1).type, "open_video_window");
    assert.equal(env.ipcMessages.at(-1).call_id, "4002");
  });

  it("5. user close / dock restores inline #vidwin without calling /api/call/end and does not auto-reopen until user clicks 'Mở cửa sổ video'", async () => {
    const env = createMainAppHarness({ desktop: "macos", uid: "acc-mac-5" });
    await flushMicrotasks();

    env.hook.S.desktop = "macos";
    env.hook.S.uid = "acc-mac-5";
    env.hook.S.calls.active = {
      call_id: "5001",
      thread_id: "peer-5",
      peer: "Bạn 5",
      type: "video",
      status: "answered",
      answered_at: 1000,
      media: { settling: false, counters: { video_rx: 1 } },
    };
    env.hook.renderCallCard();
    assert.equal(env.getEl("vidwin").hidden, true);

    env.fetchCalls.length = 0;
    const ipcBefore = env.ipcMessages.length;

    // Native window closed by user
    env.sandbox.__raloMacVideoWindowClosed("user");
    assert.equal(env.hook.macVideoWinOpen(), false);
    assert.equal(env.hook.S.macVideoWin.dockedCallId, "5001");
    assert.equal(env.getEl("vidwin").hidden, false, "inline #vidwin must be restored when user closes native window");
    assert.ok(env.findOne(env.getEl("vidwin"), ".vvbox"), "inline .vvbox must be rendered");

    // Re-rendering (poll tick) must NOT auto-reopen
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.length, ipcBefore, "must not auto-reopen after manual close/dock");

    // Never called /api/call/end
    assert.equal(env.fetchCalls.some((c) => c.url.includes("/api/call/end")), false);

    // Card shows 'Mở cửa sổ video' button; clicking it re-opens and cleans up inline #vidwin
    const reopenBtn = env.findAll(env.getEl("callcard"), ".mac-vwin-bar button").find((b) => /Mở cửa sổ video/.test(b.textContent));
    assert.ok(reopenBtn, "expected 'Mở cửa sổ video' button after dock/close");
    const vvImg = env.hook.S.vv.img;
    reopenBtn.click();
    assert.equal(env.ipcMessages.at(-1).type, "open_video_window");
    assert.equal(env.hook.macVideoWinOpen(), true);
    assert.equal(env.getEl("vidwin").hidden, true);
    assert.equal(env.hook.S.vv, null);
    assert.equal(vvImg.src, "", "cleanupVideoView must clear vv.img src on detach");
  });

  it("6. non-macOS / Windows / browser keeps existing inline #vidwin and 'Tách cửa sổ' behavior", async () => {
    const env = createMainAppHarness({ desktop: "", withIpc: false });
    await flushMicrotasks();

    env.hook.S.desktop = "";
    env.hook.S.calls.active = {
      call_id: "6001",
      thread_id: "peer-6",
      peer: "Bạn Browser",
      type: "video",
      status: "answered",
      answered_at: 1000,
      media: { settling: false, counters: { video_rx: 1 } },
    };
    env.hook.renderCallCard();

    assert.equal(env.ipcMessages.length, 0);
    assert.equal(env.hook.macVideoWinSupported(), false);
    assert.equal(env.getEl("vidwin").hidden, false);
    assert.equal(env.findOne(env.getEl("callcard"), ".mac-vwin-bar"), null);
    const popoutRow = env.findOne(env.getEl("callcard"), ".popout-row");
    assert.ok(popoutRow, "non-macOS keeps popout-row");
    assert.match(popoutRow.textContent, /Tách cửa sổ/);
  });

  it("7. standalone call-video.html/css/js: strict CSP, token strip, no getUserMedia, self-cam preview, dual-screen drag/swap/fs, dock & end close", async () => {
    const htmlSrc = fs.readFileSync(CALL_VIDEO_HTML_PATH, "utf8");
    const cssSrc = fs.readFileSync(CALL_VIDEO_CSS_PATH, "utf8");

    assert.match(htmlSrc, /<html\b[^>]*class="[^"]*\bcv-root\b[^"]*"/i);
    assert.equal(/<script(?![^>]*\bsrc=)[^>]*>/i.test(htmlSrc), false, "call-video.html must have no inline <script>");
    assert.match(htmlSrc, /href="\/ui\/app\.css"/);
    assert.match(htmlSrc, /href="\/ui\/call-video\.css"/);
    assert.match(htmlSrc, /src="\/ui\/look\.js"/);
    assert.match(htmlSrc, /src="\/ui\/call-video\.js"/);
    assert.equal(/color-mix\s*\(/i.test(cssSrc), false, "call-video.css must not use color-mix()");

    let activeCall = {
      call_id: "501",
      thread_id: "peer-501",
      peer: "Người dùng Ralo",
      type: "video",
      status: "answered",
      answered_at: Math.floor(Date.now() / 1000) - 5,
      media: { video: false, counters: { video_rx: 2 } },
    };

    const env = createCallVideoHarness({
      search: "?call_id=501&account=acc9&token=secret123&t=888",
      fetch: async (url) => {
        if (url.startsWith("/api/status")) {
          return { ok: true, status: 200, json: async () => ({ uid: "acc9", name: "Nguyễn An", avatar: "https://example.com/me.png" }) };
        }
        if (url.startsWith("/api/contacts")) {
          return { ok: true, status: 200, json: async () => ({ friends: { rows: [{ id: "peer-501", name: "Chị Lan" }] }, groups: { rows: [] } }) };
        }
        if (url.startsWith("/api/calls")) {
          return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: [] }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    await flushMicrotasks();

    // Token stripped from URL while preserving call_id and account
    assert.equal(env.replaceStateCalls.length, 1);
    assert.equal(env.replaceStateCalls[0].url, "/call-video?call_id=501&account=acc9");
    assert.equal(env.sandbox.location.search, "?call_id=501&account=acc9");

    // Never calls getUserMedia
    assert.equal(env.getGumCalls(), 0);

    // Peer name from contacts + self avatar from /api/status
    assert.equal(env.getEl("cv-nm").textContent, "Chị Lan");
    const avImg = env.findOne(env.getEl("cv-self-av"), "img");
    assert.ok(avImg, "self avatar img must render");
    assert.equal(avImg.src, "https://example.com/me.png");

    // Remote MJPEG -> fallback to snapshot after 2 errors
    const remoteImg = env.getEl("cv-remote");
    assert.match(remoteImg.src, /^\/api\/call\/video\/view\?call_id=501&t=\d+&account=acc9$/);
    remoteImg.onerror();
    env.fireTimersByDelay(3000);
    remoteImg.onerror();
    assert.equal(env.hook.S.remote.mode, "snap");
    const remoteSnap = env.images.find((im) => /^\/api\/call\/video\/snapshot\?call_id=501&t=\d+&account=acc9$/.test(im.src));
    assert.ok(remoteSnap, "remote snapshot loop must start on fallback");
    remoteSnap.onload();
    assert.equal(env.getEl("cv-box").classList.contains("on"), true);

    // Self-cam MJPEG starts off, turns on when image loads, turns off on error, and retries immediately when a.media.video becomes truthy
    const selfImg = env.getEl("cv-self-img");
    const selfBox = env.getEl("cv-self");
    const selfOff = env.getEl("cv-self-off");
    assert.match(selfImg.src, /^\/api\/call\/video\/self\/view\?call_id=501&t=\d+&account=acc9$/);
    assert.equal(selfBox.classList.contains("cam-off"), true);
    assert.equal(selfBox.dataset.cam, "off");
    assert.equal(selfImg.hidden, true);
    assert.equal(selfOff.hidden, false);

    selfImg.onload();
    assert.equal(selfBox.classList.contains("cam-on"), true);
    assert.equal(selfBox.dataset.cam, "on");
    assert.equal(selfImg.hidden, false);
    assert.equal(selfOff.hidden, true);

    // Error twice -> enters snap mode and shows cam-off
    selfImg.onerror();
    assert.equal(selfBox.classList.contains("cam-off"), true);
    assert.equal(selfBox.dataset.cam, "off");
    assert.equal(selfImg.hidden, true);
    assert.equal(selfOff.hidden, false);
    env.fireTimersByDelay(1200);
    selfImg.onerror();
    assert.equal(env.hook.S.self.mode, "snap");
    const firstSelfSnap = env.images.find((im) => /^\/api\/call\/video\/self\/snapshot\?call_id=501&t=\d+&account=acc9$/.test(im.src));
    assert.ok(firstSelfSnap, "self snapshot fallback must start");
    firstSelfSnap.onerror();
    assert.equal([...env.timers.values()].some((t) => t.ms === 1200), true, "self snapshot error must schedule 1200ms retry");

    // Transition a.media.video ({ alive: true } backend shape) while cam is off -> immediate retry without duplicate snapLoop timers!
    const imgCountBefore = env.images.length;
    activeCall = { ...activeCall, media: { video: { alive: true }, counters: { video_rx: 2 } } };
    await env.hook.loadCalls();
    assert.ok(env.images.length > imgCountBefore, "a.media.video becoming truthy must trigger immediate self-cam retry");
    // Late onload from superseded firstSelfSnap must NOT schedule a second polling loop or overwrite newer stream
    firstSelfSnap.onerror();
    env.images.at(-1).onload();
    assert.equal(selfBox.classList.contains("cam-on"), true);
    assert.equal(selfImg.hidden, false);

    // Dual-screen swap does NOT reload image src
    const remoteSrcBeforeSwap = remoteImg.src;
    const selfSrcBeforeSwap = selfImg.src;
    selfBox.click();
    assert.equal(env.getEl("cv-box").classList.contains("swapped"), true);
    assert.equal(env.getEl("cv-box").dataset.swap, "1");
    assert.equal(remoteImg.src, remoteSrcBeforeSwap);
    assert.equal(selfImg.src, selfSrcBeforeSwap);
    env.getEl("cv-swap").click();
    assert.equal(env.getEl("cv-box").classList.contains("swapped"), false);
    assert.equal(env.getEl("cv-box").dataset.swap, "0");

    // 4-corner drag + post-drag click suppression
    const box = env.getEl("cv-box");
    box.getBoundingClientRect = () => ({ left: 0, top: 0, right: 800, bottom: 600, width: 800, height: 600 });
    const cornerRects = {
      br: { left: 600, top: 440, right: 780, bottom: 580, width: 180, height: 140 },
      tl: { left: 20, top: 70, right: 200, bottom: 210, width: 180, height: 140 },
      tr: { left: 600, top: 70, right: 780, bottom: 210, width: 180, height: 140 },
      bl: { left: 20, top: 440, right: 200, bottom: 580, width: 180, height: 140 },
    };
    let curCorner = "br";
    selfBox.getBoundingClientRect = () => cornerRects[curCorner];
    const drag = (from, to) => {
      selfBox.dispatchEvent({ type: "pointerdown", button: 0, clientX: from.x, clientY: from.y });
      env.dispatchDocEvent("pointermove", { clientX: (from.x + to.x) / 2, clientY: (from.y + to.y) / 2 });
      assert.equal(box.classList.contains("vv-dragging"), true);
      env.dispatchDocEvent("pointerup", { clientX: to.x, clientY: to.y });
      assert.equal(box.classList.contains("vv-dragging"), false);
    };
    drag({ x: 680, y: 500 }, { x: 100, y: 120 });
    assert.equal(box.dataset.corner, "tl");
    selfBox.click();
    assert.equal(box.classList.contains("swapped"), false, "post-drag click must not swap");
    curCorner = "tl";
    drag({ x: 100, y: 120 }, { x: 680, y: 120 });
    assert.equal(box.dataset.corner, "tr");
    curCorner = "tr";
    drag({ x: 680, y: 120 }, { x: 100, y: 500 });
    assert.equal(box.dataset.corner, "bl");
    curCorner = "bl";
    drag({ x: 100, y: 500 }, { x: 680, y: 500 });
    assert.equal(box.dataset.corner, "br");

    // Releasing drag outside PiP over #cv-box must also suppress post-drag fit toggle
    box.click();
    assert.equal(box.classList.contains("fill"), false, "post-drag click on #cv-box must not toggle fit");

    // Fit/fill & fullscreen + Esc
    box.click();
    assert.equal(box.classList.contains("fill"), true);
    env.getEl("cv-fit").click();
    assert.equal(box.classList.contains("fill"), false);
    box.requestFullscreen = async () => { env.setFullscreenEl(box); };
    env.getEl("cv-fs").click();
    await flushMicrotasks();
    assert.equal(box.classList.contains("vv-fullscreen"), true);
    env.dispatchDocEvent("keydown", { key: "Escape" });
    assert.equal(env.getFsExitCalls(), 1);

    // Call end stops streams, updates #cv-wait, posts close_video_window
    activeCall = null;
    await env.hook.loadCalls();
    assert.equal(env.getEl("cv-wait").textContent, "Cuộc gọi đã kết thúc");
    assert.equal(env.getEl("cv-stage").dataset.state, "end");
    assert.deepEqual(env.ipcMessages.at(-1), { type: "close_video_window" });

    // Dock button posts dock_video_window, stops streams, prevents late loadCalls() from restarting, never calls /api/call/end
    let dockCall = { call_id: "601", thread_id: "peer-601", type: "video", status: "answered", answered_at: 200, media: { counters: { video_rx: 1 } } };
    const envDock = createCallVideoHarness({
      search: "?call_id=601&account=acc9",
      fetch: async (url) => {
        if (url.startsWith("/api/svc/get_my_profile")) {
          return { ok: true, status: 200, json: async () => ({ profile: { displayName: "Minh Tú", avatar: "https://example.com/tu.png" } }) };
        }
        if (url.startsWith("/api/status")) {
          return { ok: true, status: 200, json: async () => ({ uid: "acc9" }) };
        }
        if (url.startsWith("/api/calls")) {
          return { ok: true, status: 200, json: async () => ({ active: dockCall, calls: [] }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    await flushMicrotasks();
    const profAvImg = envDock.findOne(envDock.getEl("cv-self-av"), "img");
    assert.ok(profAvImg, "avatar from get_my_profile must render when /api/status lacks profile fields");
    assert.equal(profAvImg.src, "https://example.com/tu.png");
    envDock.getEl("cv-dock").click();
    assert.deepEqual(envDock.ipcMessages.at(-1), { type: "dock_video_window" });
    assert.equal(envDock.getEl("cv-remote").src, "");
    assert.equal(envDock.getEl("cv-self-img").src, "");
    assert.equal(envDock.fetchCalls.some((c) => c.url.includes("/api/call/end")), false);
    await envDock.hook.loadCalls();
    assert.equal(envDock.getEl("cv-remote").src, "", "late loadCalls() after dock must not restart streams");

    // Wrong target call_id or voice downgrade auto-closes video window
    let mismatchCall = { call_id: "702", thread_id: "peer-702", type: "video", status: "answered", answered_at: 300, media: { counters: { video_rx: 1 } } };
    const envMismatch = createCallVideoHarness({
      search: "?call_id=701",
      fetch: async (url) => {
        if (url.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: mismatchCall, calls: [] }) };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    await flushMicrotasks();
    assert.deepEqual(envMismatch.ipcMessages.at(-1), { type: "close_video_window" });

    // Without IPC: call end schedules 1500ms window.close()
    const envNoIpc = createCallVideoHarness({
      search: "?call_id=701",
      withIpc: false,
      fetch: async (url) => {
        if (url.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    await flushMicrotasks();
    assert.equal(envNoIpc.getCloseCalls(), 0);
    envNoIpc.fireTimersByDelay(1500);
    assert.equal(envNoIpc.getCloseCalls(), 1);
  });

  it("8. handles direct call switch (1001 -> 1002), incoming reset, and postMessage failure safely in app.js", async () => {
    const env = createMainAppHarness({ desktop: "macos", uid: "acc-mac-1" });
    await flushMicrotasks();
    env.hook.S.desktop = "macos";
    env.hook.S.uid = "acc-mac-1";

    // Answered video call 1001 opens
    env.hook.S.calls.active = { call_id: "1001", thread_id: "u1", peer: "An", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    env.hook.S.cm.id = "1001";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.at(-1).call_id, "1001");
    assert.equal(env.hook.macVideoWinOpen(), true);

    // Direct switch to call 1002 without null gap
    env.hook.S.calls.active = { call_id: "1002", thread_id: "u2", peer: "Bình", type: "video", status: "answered", answered_at: 110, media: { settling: false } };
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.at(-1).type, "open_video_window");
    assert.equal(env.ipcMessages.at(-1).call_id, "1002");

    // Incoming unanswered call closes previous macVideoWin
    env.hook.S.calls.active = { call_id: "1003", thread_id: "u3", peer: "Cường", type: "video", direction: "in", status: "incoming", started_at: 120 };
    env.hook.renderCallCard();
    assert.equal(env.ipcMessages.at(-1).type, "close_video_window");
    assert.equal(env.hook.macVideoWinOpen(), false);

    // If postMessage throws, S.macVideoWin.open must stay false and inline #vidwin stays visible
    env.sandbox.window.ipc.postMessage = () => { throw new Error("IPC unavailable"); };
    env.hook.S.calls.active = { call_id: "1004", thread_id: "u4", peer: "Dũng", type: "video", status: "answered", answered_at: 130, media: { settling: false } };
    env.hook.S.cm.id = "1004";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();
    assert.equal(env.hook.macVideoWinOpen(), false);
    assert.equal(env.getEl("vidwin").hidden, false);
  });
});
