"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

function createDualScreenHarness(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  const timers = [];
  const intervals = [];
  const fetchCalls = [];
  const createdVideos = [];
  let fullscreenEl = null;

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
      videoWidth: 640,
      videoHeight: 480,
      naturalWidth: opts.naturalWidth ?? 720,
      naturalHeight: opts.naturalHeight ?? 1280,
      readyState: 4,
      width: 0,
      height: 0,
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
          this.insertBefore(typeof c === "object" ? c : document.createTextNode(c), this.firstChild);
        }
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c === null || c === undefined || c === false) continue;
          this.appendChild(typeof c === "object" ? c : document.createTextNode(c));
        }
      },
      replaceChildren(...cs) {
        for (const ch of this.children) { if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; } }
        this.children = [];
        this.firstChild = null;
        this.append(...cs);
      },
      replaceWith(next) {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          const idx = this.parentNode.children.indexOf(this);
          if (idx >= 0) {
            next.parentNode = this.parentNode;
            next.parentElement = this.parentNode;
            this.parentNode.children.splice(idx, 1, next);
            this.parentNode.firstChild = this.parentNode.children[0] || null;
          }
          this.parentNode = null;
          this.parentElement = null;
        }
      },
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
          this.parentNode.firstChild = this.parentNode.children[0] || null;
        }
        this.parentNode = null;
        this.parentElement = null;
      },
      removeChild(c) {
        this.children = this.children.filter((x) => x !== c);
        this.firstChild = this.children[0] || null;
        if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
        return c;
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

  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return String(node.className || "").split(/\s+/).includes(sel.slice(1));
    return String(node.tagName || "").toLowerCase() === sel.toLowerCase();
  };
  const findAll = (root, sel, out = []) => {
    const parts = String(sel || "").trim().split(/\s+/);
    if (parts.length > 1) {
      const firstMatches = findAll(root, parts[0]);
      const rest = parts.slice(1).join(" ");
      for (const m of firstMatches) findAll(m, rest, out);
      return out;
    }
    for (const c of root?.children || []) {
      if (matchesSelector(c, sel)) out.push(c);
      findAll(c, sel, out);
    }
    return out;
  };
  const findOne = (root, sel) => findAll(root, sel)[0] || null;

  const dispatchDocEvent = (type, ev = {}) => {
    let prevented = false;
    const event = Object.assign({
      type,
      target: body,
      preventDefault() { prevented = true; },
      stopPropagation() {},
      get defaultPrevented() { return prevented; },
    }, ev);
    for (const entry of [...(docListeners.get(type) || [])]) {
      entry.fn.call(document, event);
    }
    return event;
  };

  let fsExitCalls = 0;
  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    fullscreenEnabled: opts.fullscreenEnabled ?? true,
    get fullscreenElement() { return fullscreenEl; },
    set fullscreenElement(v) { fullscreenEl = v; },
    exitFullscreen: opts.exitFullscreen === null ? undefined : async () => {
      fsExitCalls++;
      fullscreenEl = null;
      dispatchDocEvent("fullscreenchange");
    },
    getElementById: (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createElement(tag) {
      const el = makeEl("", tag);
      if (tag === "video") {
        el.playCalls = 0;
        el.play = async () => { el.playCalls++; };
        createdVideos.push(el);
      }
      if (tag === "canvas") {
        el.getContext = () => ({ drawImage() {} });
        el.toBlob = (cb) => cb({ size: 8, type: "image/jpeg" });
      }
      return el;
    },
    addEventListener(type, fn, capture) {
      const list = docListeners.get(type) || [];
      list.push({ fn, capture: !!capture });
      docListeners.set(type, list);
    },
    removeEventListener(type, fn, capture) {
      const list = docListeners.get(type) || [];
      docListeners.set(type, list.filter((x) => !(x.fn === fn && x.capture === !!capture)));
    },
    dispatchEvent(ev) { return dispatchDocEvent(ev.type, ev); },
  };

  const fetch = async (url, init = {}) => {
    const u = String(url);
    const base = u.split("?")[0];
    fetchCalls.push({ url: u, base, method: init.method || "GET", body: init.body });
    if (base === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true, uid: "u-me", desktop: opts.desktop || "" }) };
    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => ({ login: true, desktop: opts.desktop || "" }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ conversations: [] }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
    if (base === "/api/me/profile") return { ok: true, status: 200, json: async () => ({ displayName: "Me", avatar: "" }) };
    if (base === "/api/call/video") return { ok: true, status: 200, json: async () => ({ ok: true }) };
    if (base === "/api/call/media") return { ok: true, status: 200, json: async () => ({ ok: true, mic: false, speaker: false, video: false }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  let hook = null;
  let gumCallCount = 0;
  const mockStream = opts.stream || makeMockStream();
  const storage = new Map();
  class FakeAudioContext {
    constructor() { this.sampleRate = 48000; this.destination = {}; this.state = "running"; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { connect() {}, disconnect() {} }; }
    close() { return Promise.resolve(); }
    resume() { return Promise.resolve(); }
  }
  class FakeEventSource { close() {} addEventListener() {} }

  const sandbox = {
    console: { ...console, warn() {}, debug() {}, log() {} },
    Math, Date, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    Int16Array, Float32Array, Uint8Array, ArrayBuffer, URLSearchParams, Intl, Buffer,
    Blob: class { constructor(parts, o = {}) { this.parts = parts; this.type = o.type || ""; this.size = 10; } },
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    atob: (b64) => Buffer.from(b64, "base64").toString("binary"),
    btoa: (bin) => Buffer.from(bin, "binary").toString("base64"),
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    setTimeout: (fn, ms) => { const item = { id: timers.length + 1, fn, ms, cleared: false }; timers.push(item); return item.id; },
    clearTimeout: (id) => { const item = timers.find((x) => x.id === id); if (item) item.cleared = true; },
    setInterval: (fn, ms) => { const item = { id: intervals.length + 1, fn, ms, cleared: false }; intervals.push(item); return item.id; },
    clearInterval: (id) => { const item = intervals.find((x) => x.id === id); if (item) item.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: true,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
    document,
    navigator: {
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => {
          gumCallCount++;
          return mockStream;
        },
      },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:", host: "127.0.0.1:8080", reload() {} },
    history: { replaceState() {}, pushState() {} },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    Image: class { set src(v) { this._src = v; } get src() { return this._src || ""; } },
    fetch,
    performance: { now: () => 1000 },
    window: null,
    self: null,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };

  const code = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
  vm.runInNewContext(code, sandbox, { filename: "static/zalo/app.js" });

  return {
    hook,
    document,
    getEl: (id) => elements.get(id),
    createdVideos,
    mockStream,
    getGumCallCount: () => gumCallCount,
    getFsExitCalls: () => fsExitCalls,
    setFullscreenEl: (el) => { fullscreenEl = el; dispatchDocEvent("fullscreenchange"); },
    dispatchDocEvent,
    findOne: (root, sel) => findOne(root, sel),
    findAll: (root, sel) => findAll(root, sel),
  };
}

function makeMockStream(label = "FaceTime HD Camera") {
  const listeners = {};
  let stopped = false;
  const track = {
    label,
    readyState: "live",
    get stopped() { return stopped; },
    stop() { stopped = true; this.readyState = "ended"; },
    addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
    removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
    emit(t) { for (const fn of [...(listeners[t] || [])]) fn({ type: t }); },
  };
  return {
    track,
    getTracks: () => [track],
    getVideoTracks: () => [track],
  };
}

async function flushMicrotasks(n = 25) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

describe("Ralo dual-screen video call (remote + local PiP)", () => {
  it("1. shows dual screens when webcam is active, mirrors self video, and never calls getUserMedia a second time", async () => {
    const env = createDualScreenHarness();
    await flushMicrotasks();

    env.hook.S.calls.active = { call_id: "901", thread_id: "u1", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    env.hook.S.cm.id = "901";
    env.hook.S.cm.loaded = true;

    await env.hook.startBrowserCam();
    assert.equal(env.getGumCallCount(), 1, "startBrowserCam opens webcam once");

    env.hook.renderCallCard();
    const vidwin = env.getEl("vidwin");
    assert.equal(vidwin.hidden, false);

    const box = env.findOne(vidwin, ".vvbox");
    assert.ok(box, ".vvbox must render inside #vidwin");
    assert.equal(box.children[0].tagName, "IMG");
    assert.ok(box.children[0].classList.contains("vview"));
    assert.match(box.children[0].src, /\/api\/call\/video\/view\?call_id=901/);
    assert.ok(box.children[1].classList.contains("vv-wait"));

    const selfBox = env.findOne(box, ".vv-self");
    const selfVid = env.findOne(box, ".vv-self-vid");
    assert.ok(selfBox && selfVid, "self PiP box and <video> must exist");
    assert.equal(selfBox.classList.contains("cam-on"), true);
    assert.equal(selfBox.dataset.cam, "on");
    assert.equal(selfVid.muted, true);
    assert.equal(selfVid.playsInline, true);
    assert.equal(selfVid.getAttribute("playsinline"), "");
    assert.equal(selfVid.srcObject, env.mockStream, "self <video> must reuse existing bcam stream");
    assert.equal(box.dataset.corner, "br");

    // Re-rendering, swapping, dragging, and zooming must not call getUserMedia again
    env.hook.renderCallCard();
    env.hook.videoView(env.hook.S.calls.active, {});
    selfBox.click();
    env.hook.setPipCorner(env.hook.S.vv, "tl");
    env.hook.toggleVideoFullscreen(env.hook.S.vv);
    env.hook.exitVideoZoom(env.hook.S.vv);
    assert.equal(env.getGumCallCount(), 1, "must NEVER call getUserMedia more than once");

    const css = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
    assert.match(css, /\.vv-self\s*\{[^}]*width:\s*25%/, "PiP width must be within 22-28%");
    assert.match(css, /\.vv-self\s*\{[^}]*border-radius:/, "PiP must have rounded corners");
    assert.match(css, /\.vv-self\s*\{[^}]*border:/, "PiP must have border");
    assert.match(css, /\.vv-self-vid\s*\{[^}]*transform:\s*scaleX\(-1\)/, "Self video must be mirrored horizontally");
    for (const c of ["br", "bl", "tr", "tl"]) {
      assert.ok(css.includes(`[data-corner="${c}"]`), `CSS must style corner ${c}`);
    }
  });

  it("2. clicking the small PiP window swaps remote and self views without reloading remote stream", async () => {
    const env = createDualScreenHarness();
    await flushMicrotasks();

    env.hook.S.calls.active = { call_id: "902", thread_id: "u1", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    env.hook.renderCallCard();
    const box = env.findOne(env.getEl("vidwin"), ".vvbox");
    const remoteImg = env.findOne(box, ".vview");
    const remoteWait = env.findOne(box, ".vv-wait");
    const selfBox = env.findOne(box, ".vv-self");
    const initialSrc = remoteImg.src;

    assert.equal(box.classList.contains("swapped"), false);
    assert.equal(box.dataset.swap, "0");

    // Click self PiP -> swapped
    selfBox.click();
    assert.equal(box.classList.contains("swapped"), true);
    assert.equal(box.dataset.swap, "1");
    assert.equal(box.classList.contains("fill"), false, "clicking PiP must NOT toggle fill");
    assert.equal(remoteImg.src, initialSrc, "remote stream src must remain intact on swap");

    // Click remote PiP placeholder (before video loads) -> swaps back
    remoteWait.click();
    assert.equal(box.classList.contains("swapped"), false);
    assert.equal(box.dataset.swap, "0");

    // Keyboard Enter on self PiP -> swaps again; click loaded remote <img> -> swaps back
    selfBox.dispatchEvent({ type: "keydown", key: "Enter" });
    assert.equal(box.classList.contains("swapped"), true);
    box.classList.add("on");
    remoteImg.click();
    assert.equal(box.classList.contains("swapped"), false);
    assert.equal(box.dataset.swap, "0");
    assert.equal(env.findOne(box, ".vview"), remoteImg, "remote <img> element identity must stay unchanged");
  });

  it("3. dragging PiP snaps to all 4 corners (tl, tr, bl, br) and suppresses post-drag swap click", async () => {
    const env = createDualScreenHarness();
    await flushMicrotasks();

    env.hook.S.calls.active = { call_id: "903", thread_id: "u1", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    env.hook.renderCallCard();
    const box = env.findOne(env.getEl("vidwin"), ".vvbox");
    const selfBox = env.findOne(box, ".vv-self");
    const remoteImg = env.findOne(box, ".vview");

    box.getBoundingClientRect = () => ({ left: 100, top: 100, right: 700, bottom: 500, width: 600, height: 400 });
    const cornerRects = {
      br: { left: 540, top: 380, right: 690, bottom: 490, width: 150, height: 110 },
      tl: { left: 110, top: 110, right: 260, bottom: 220, width: 150, height: 110 },
      tr: { left: 540, top: 140, right: 690, bottom: 250, width: 150, height: 110 },
      bl: { left: 110, top: 380, right: 260, bottom: 490, width: 150, height: 110 },
    };
    let curCorner = "br";
    selfBox.getBoundingClientRect = () => cornerRects[curCorner];
    remoteImg.getBoundingClientRect = () => cornerRects[curCorner];

    const dragPip = (el, from, to) => {
      el.dispatchEvent({ type: "pointerdown", button: 0, clientX: from.x, clientY: from.y });
      env.dispatchDocEvent("pointermove", { clientX: (from.x + to.x) / 2, clientY: (from.y + to.y) / 2 });
      assert.equal(box.classList.contains("vv-dragging"), true);
      env.dispatchDocEvent("pointerup", { clientX: to.x, clientY: to.y });
      assert.equal(box.classList.contains("vv-dragging"), false);
      assert.equal(box.style.getPropertyValue("--pip-dx"), "0px");
      assert.equal(box.style.getPropertyValue("--pip-dy"), "0px");
    };

    // br -> tl
    dragPip(selfBox, { x: 600, y: 430 }, { x: 180, y: 160 });
    assert.equal(box.dataset.corner, "tl");
    assert.equal(selfBox.dataset.corner, "tl");
    curCorner = "tl";

    // Immediate synthetic click after drag must NOT swap
    selfBox.click();
    assert.equal(box.classList.contains("swapped"), false);

    // tl -> tr
    dragPip(selfBox, { x: 180, y: 160 }, { x: 600, y: 160 });
    assert.equal(box.dataset.corner, "tr");
    curCorner = "tr";

    // tr -> bl
    dragPip(selfBox, { x: 600, y: 160 }, { x: 180, y: 430 });
    assert.equal(box.dataset.corner, "bl");
    curCorner = "bl";

    // Swap and drag remote PiP from bl -> br
    box.classList.add("on");
    env.hook.setVideoSwap(env.hook.S.vv, true);
    dragPip(remoteImg, { x: 180, y: 430 }, { x: 600, y: 430 });
    assert.equal(box.dataset.corner, "br");
  });

  it("4. supports native requestFullscreen, WebKit fallback expand, shrink, fit/fill, and Esc exit", async () => {
    // 4a: Native Fullscreen API
    const envNative = createDualScreenHarness({ fullscreenEnabled: true });
    await flushMicrotasks();
    envNative.hook.S.calls.active = { call_id: "904", thread_id: "u1", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    envNative.hook.renderCallCard();
    const winN = envNative.getEl("vidwin");
    const boxN = envNative.findOne(winN, ".vvbox");
    const btnFsN = envNative.findOne(boxN, ".vv-fs");
    const btnShrinkN = envNative.findOne(boxN, ".vv-shrink");
    const btnFitN = envNative.findOne(boxN, ".vv-fit");

    let reqFsCalls = 0;
    boxN.requestFullscreen = async () => {
      reqFsCalls++;
      envNative.setFullscreenEl(boxN);
    };

    btnFsN.click();
    await flushMicrotasks();
    assert.equal(reqFsCalls, 1, "fullscreen button must call requestFullscreen when supported");
    assert.equal(boxN.dataset.zoom, "fullscreen");
    assert.equal(boxN.classList.contains("vv-fullscreen"), true);
    assert.equal(btnFsN.getAttribute("aria-pressed"), "true");

    // Esc exits native fullscreen
    const escEv = envNative.dispatchDocEvent("keydown", { key: "Escape" });
    await flushMicrotasks();
    assert.equal(escEv.defaultPrevented, true);
    assert.equal(envNative.getFsExitCalls(), 1);
    assert.equal(boxN.dataset.zoom, "normal");

    // Shrink button toggles compact mode
    btnShrinkN.click();
    assert.equal(boxN.dataset.zoom, "compact");
    assert.equal(winN.classList.contains("vv-compact"), true);
    btnShrinkN.click();
    assert.equal(boxN.dataset.zoom, "normal");
    assert.equal(winN.classList.contains("vv-compact"), false);

    // Fit/fill button + clicking box toggles .fill
    assert.equal(boxN.classList.contains("fill"), false);
    btnFitN.click();
    assert.equal(boxN.classList.contains("fill"), true);
    assert.equal(btnFitN.getAttribute("aria-pressed"), "true");
    boxN.click();
    assert.equal(boxN.classList.contains("fill"), false);

    // 4b: WebKit without Fullscreen API -> in-window .vv-expanded fallback + Esc exit
    const envWebkit = createDualScreenHarness({ fullscreenEnabled: false });
    await flushMicrotasks();
    envWebkit.hook.S.calls.active = { call_id: "905", thread_id: "u1", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    envWebkit.hook.renderCallCard();
    const winW = envWebkit.getEl("vidwin");
    const boxW = envWebkit.findOne(winW, ".vvbox");
    boxW.requestFullscreen = undefined;
    boxW.webkitRequestFullscreen = undefined;

    envWebkit.findOne(boxW, ".vv-fs").click();
    assert.equal(boxW.dataset.zoom, "expanded");
    assert.equal(winW.classList.contains("vv-expanded"), true);
    assert.equal(boxW.classList.contains("vv-expanded"), true);

    envWebkit.dispatchDocEvent("keydown", { key: "Escape" });
    assert.equal(boxW.dataset.zoom, "normal");
    assert.equal(winW.classList.contains("vv-expanded"), false);

    // 4c: requestFullscreen rejects -> falls back to .vv-expanded; shrink exits expanded
    const envRej = createDualScreenHarness({ fullscreenEnabled: true });
    await flushMicrotasks();
    envRej.hook.S.calls.active = { call_id: "906", thread_id: "u1", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    envRej.hook.renderCallCard();
    const winR = envRej.getEl("vidwin");
    const boxR = envRej.findOne(winR, ".vvbox");
    boxR.requestFullscreen = () => Promise.reject(new Error("Fullscreen disallowed"));

    envRej.findOne(boxR, ".vv-fs").click();
    await flushMicrotasks();
    assert.equal(boxR.dataset.zoom, "expanded");
    assert.equal(winR.classList.contains("vv-expanded"), true);

    envRej.findOne(boxR, ".vv-shrink").click();
    assert.equal(boxR.dataset.zoom, "normal");
    assert.equal(winR.classList.contains("vv-expanded"), false);
  });

  it("5. shows user avatar and 'Camera tắt' when camera is off, then switches smoothly on/off", async () => {
    const env = createDualScreenHarness();
    await flushMicrotasks();

    env.hook.S.uid = "u-me";
    env.hook.S.me = { id: "u-me", name: "Nguyễn An", avatar: "https://example.com/me.jpg" };
    env.hook.S.calls.active = { call_id: "907", thread_id: "u2", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    env.hook.S.cm.id = "907";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();

    const box = env.findOne(env.getEl("vidwin"), ".vvbox");
    const selfBox = env.findOne(box, ".vv-self");
    const selfOff = env.findOne(box, ".vv-self-off");
    assert.equal(selfBox.classList.contains("cam-off"), true);
    assert.equal(selfOff.hidden, false);
    assert.match(selfOff.textContent, /Camera tắt/);
    const avImg = env.findOne(selfOff, "img");
    assert.ok(avImg, "avatar image must render when camera is off");
    assert.equal(avImg.getAttribute("src"), "https://example.com/me.jpg");
    assert.equal(env.findOne(box, ".vv-self-vid"), null, "must not create preview <video> before webcam is started");

    // Turn webcam ON
    await env.hook.startBrowserCam();
    const selfVid = env.findOne(box, ".vv-self-vid");
    assert.ok(selfVid);
    assert.equal(selfBox.classList.contains("cam-on"), true);
    assert.equal(selfOff.hidden, true);
    assert.equal(selfVid.srcObject, env.mockStream);

    // Turn webcam OFF
    env.hook.stopBrowserCam(true);
    assert.equal(selfBox.classList.contains("cam-off"), true);
    assert.equal(selfOff.hidden, false);
    assert.equal(selfVid.srcObject, null);
    assert.equal(env.getGumCallCount(), 1);
  });

  it("6. cleans up zoom state and hides #vidwin when call ends", async () => {
    const env = createDualScreenHarness({ fullscreenEnabled: false });
    await flushMicrotasks();

    env.hook.S.calls.active = { call_id: "908", thread_id: "u2", type: "video", status: "answered", answered_at: 100, media: { settling: false } };
    env.hook.renderCallCard();
    const win = env.getEl("vidwin");
    const box = env.findOne(win, ".vvbox");
    box.requestFullscreen = undefined;

    env.findOne(box, ".vv-fs").click();
    assert.equal(win.classList.contains("vv-expanded"), true);

    env.hook.S.calls.active = null;
    env.hook.renderCallCard();
    assert.equal(win.hidden, true);
    assert.equal(win.classList.contains("vv-expanded"), false);
    assert.equal(win.classList.contains("vv-compact"), false);
    assert.equal(win.classList.contains("vv-fullscreen"), false);
    assert.equal(env.hook.S.vv, null);
  });
});
