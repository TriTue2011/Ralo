const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

function makeJpegBytes(tag = 0x42) {
  return new Uint8Array([0xff, 0xd8, 0xff, 0xe0, tag, 0x00, 0x10, 0xff, 0xd9]);
}

function makeJpegDataUrl(tag = 0x42) {
  return "data:image/jpeg;base64," + Buffer.from(makeJpegBytes(tag)).toString("base64");
}

function createCamHarness(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  const timers = [];
  const intervals = [];
  const fetchCalls = [];
  let nowMs = opts.startNowMs ?? 1_700_000_000_000;

  const makeEl = (id, tag = "div") => {
    let text = "";
    const attrs = Object.create(null);
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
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
      className: "",
      src: "",
      href: "",
      type: "",
      muted: false,
      autoplay: false,
      playsInline: false,
      srcObject: null,
      videoWidth: 0,
      videoHeight: 0,
      readyState: 0,
      width: 0,
      height: 0,
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => x && this._set.add(x)); el.className = [...this._set].join(" "); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); el.className = [...this._set].join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (this._set.has(x)) this._set.delete(x); else this._set.add(x); }
          else if (f) this._set.add(x);
          else this._set.delete(x);
          el.className = [...this._set].join(" ");
        },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const event = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, ev);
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
      querySelector() { return null; },
      querySelectorAll() { return []; },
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

  const createdVideos = [];
  const createdCanvases = [];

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

  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    getElementById: (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createElement(tag) {
      const el = makeEl("", tag);
      if (tag === "video") {
        el.videoWidth = opts.videoWidth ?? 640;
        el.videoHeight = opts.videoHeight ?? 480;
        el.readyState = opts.readyState ?? 4;
        el.playCalls = 0;
        el.play = async () => {
          el.playCalls++;
          if (opts.onVideoPlay) return opts.onVideoPlay(el);
        };
        createdVideos.push(el);
      } else if (tag === "canvas") {
        el.drawCalls = [];
        const ctx = opts.noCanvas2d ? null : {
          drawImage(...args) {
            if (opts.onDrawImage) return opts.onDrawImage(el, ...args);
            el.drawCalls.push(args);
          },
        };
        el.getContext = (kind) => (kind === "2d" ? ctx : null);
        if (opts.toBlobMode !== "missing") {
          el.toBlob = (cb, mime, quality) => {
            if (opts.onToBlob) return opts.onToBlob(cb, mime, quality, el);
            if (opts.toBlobMode === "null") return cb(null);
            if (opts.toBlobMode === "throw") throw new Error("toBlob failed");
            cb(new FakeBlob([makeJpegBytes()], { type: mime || "image/jpeg" }));
          };
        }
        if (opts.toDataUrlMode !== "missing") {
          el.toDataURL = (mime, quality) => {
            if (opts.onToDataURL) return opts.onToDataURL(mime, quality, el);
            if (opts.toDataUrlMode === "png") return "data:image/png;base64,AAAA";
            if (opts.toDataUrlMode === "throw") throw new Error("toDataURL failed");
            return makeJpegDataUrl(0x55);
          };
        }
        createdCanvases.push(el);
      }
      return el;
    },
    addEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      list.push({ fn, cap: !!cap });
      docListeners.set(t, list);
    },
    removeEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      docListeners.set(t, list.filter((x) => x.fn !== fn || x.cap !== !!cap));
    },
    dispatchEvent(ev) {
      const event = Object.assign({ target: body, preventDefault() {}, stopPropagation() {} }, ev);
      for (const x of [...(docListeners.get(event.type) || [])]) x.fn.call(document, event);
      return event;
    },
  };

  class FakeBlob {
    constructor(parts = [], options = {}) {
      const bufs = parts.map((p) => (p instanceof Uint8Array ? Buffer.from(p) : Buffer.from(String(p))));
      this._buf = Buffer.concat(bufs);
      this.size = this._buf.length;
      this.type = options.type || "";
    }
    async arrayBuffer() {
      return this._buf.buffer.slice(this._buf.byteOffset, this._buf.byteOffset + this._buf.byteLength);
    }
  }

  class FakeDate extends Date {
    constructor(...args) {
      super(...(args.length ? args : [nowMs]));
    }
    static now() { return nowMs; }
  }

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; }
    addEventListener() {}
    close() {}
  }

  class FakeAudioContext {
    constructor() { this.sampleRate = 16000; this.state = "running"; this.destination = {}; }
    async resume() {}
    async close() {}
    createGain() { return { connect() {}, gain: { value: 0 } }; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
  }

  const storage = new Map();
  let hook = null;
  const warned = [];

  const fetch = async (url, init = {}) => {
    const u = String(url);
    const base = u.split("?")[0];
    fetchCalls.push({ url: u, base, method: init.method || "GET", headers: init.headers || {}, body: init.body });
    if (opts.fetchHandler) {
      const res = await opts.fetchHandler(u, base, init);
      if (res !== undefined) return res;
    }
    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => (opts.appStatus || { logged_in: true, desktop: "macos" }) };
    if (base === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true, uid: "1001" }) };
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ threads: [] }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    if (base === "/api/desktop/devices") return { ok: true, status: 200, json: async () => ({ ok: true, devices: opts.desktopDevices || { mic: [], cam: [], spk: [] } }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  const sandbox = {
    console: { ...console, warn: (...a) => warned.push(a), debug() {}, log() {} },
    Math, Date: FakeDate, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    Int16Array, Float32Array, Uint8Array, ArrayBuffer, URLSearchParams, Intl, Buffer,
    Blob: FakeBlob,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    atob: (b64) => Buffer.from(b64, "base64").toString("binary"),
    btoa: (bin) => Buffer.from(bin, "binary").toString("base64"),
    AbortController: class { constructor() { this.signal = {}; this.aborted = false; } abort() { this.aborted = true; } },
    setTimeout: (fn, ms) => { const item = { id: timers.length + 1, fn, ms, cleared: false }; timers.push(item); return item.id; },
    clearTimeout: (id) => { const item = timers.find((x) => x.id === id); if (item) item.cleared = true; },
    setInterval: (fn, ms) => { const item = { id: intervals.length + 1, fn, ms, cleared: false }; intervals.push(item); return item.id; },
    clearInterval: (id) => { const item = intervals.find((x) => x.id === id); if (item) item.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: opts.isSecureContext ?? true,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
    document,
    navigator: {
      mediaDevices: opts.mediaDevices !== undefined ? opts.mediaDevices : {
        enumerateDevices: async () => opts.devices || [],
        getUserMedia: async () => makeMockStream(),
      },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    ipc: opts.ipc !== undefined ? opts.ipc : null,
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:", host: "127.0.0.1:8080", reload() {} },
    history: { replaceState() {}, pushState() {} },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    Image: class { set src(v) { this._src = v; } get src() { return this._src || ""; } },
    fetch,
    performance: { now: () => nowMs },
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
    window: sandbox,
    document,
    body,
    docListeners,
    getEl: (id) => elements.get(id),
    fetchCalls,
    timers,
    intervals,
    createdVideos,
    createdCanvases,
    warned,
    advanceNow: (ms) => { nowMs += ms; },
    getCamDiagText: () => {
      const card = elements.get("callcard");
      const diag = findNode(card, (n) => String(n.className || "").split(/\s+/).includes("cam-diag"));
      return diag ? diag.textContent : "";
    },
    getTraces: () => fetchCalls
      .filter((c) => c.base === "/api/call/client_trace")
      .map((c) => JSON.parse(c.body)),
  };
}

function makeMockStream(label = "FaceTime HD Camera") {
  const listeners = {};
  let stopped = false;
  const track = {
    label,
    get stopped() { return stopped; },
    stop() { stopped = true; },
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

function findNode(root, pred) {
  if (!root || typeof root !== "object") return null;
  if (pred(root)) return root;
  for (const ch of root.children || []) {
    const found = findNode(ch, pred);
    if (found) return found;
  }
  return null;
}

async function flushMicrotasks(n = 30) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

describe("macOS WebKit/WKWebView camera pipeline & diagnostics", () => {
  it("1. mounts hidden offscreen <video> in document.body with WebKit attributes and detaches on stop", async () => {
    const stream = makeMockStream();
    const env = createCamHarness({
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => stream,
      },
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "501", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    env.hook.S.cm.id = "501";
    env.hook.S.cm.loaded = true;

    await env.hook.startBrowserCam();
    const captureVideos = env.createdVideos.filter((el) => !String(el.className || "").split(/\s+/).includes("vv-self-vid"));
    assert.equal(captureVideos.length, 1);
    const v = captureVideos[0];
    assert.equal(v.parentNode, env.body, "<video> must be mounted in document.body for WebKit frame decoding");
    assert.equal(v.muted, true);
    assert.equal(v.autoplay, true);
    assert.equal(v.playsInline, true);
    assert.equal(v.getAttribute("playsinline"), "");
    assert.equal(v.getAttribute("autoplay"), "");
    assert.equal(v.getAttribute("muted"), "");
    assert.notEqual(v.style.display, "none", "must NOT use display:none which pauses WebKit video decoding");
    assert.notEqual(v.style.visibility, "hidden", "must NOT use visibility:hidden");
    assert.equal(env.hook.S.cm.bcam, true);

    env.hook.stopBrowserCam(true);
    assert.equal(v.parentNode, null, "<video> must be detached on stopBrowserCam");
    assert.equal(v.srcObject, null);
    assert.equal(stream.track.stopped, true);
    assert.equal(env.hook.S.cm.bcam, false);
  });

  it("2. falls back to canvas.toDataURL when canvas.toBlob is missing or returns null, and surfaces encode errors", async () => {
    // 2a: Missing canvas.toBlob -> toDataURL fallback -> POSTs valid JPEG bytes
    const streamA = makeMockStream();
    const envA = createCamHarness({
      toBlobMode: "missing",
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => streamA },
    });
    await flushMicrotasks();
    envA.hook.S.calls.active = { call_id: "502", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envA.hook.S.cm.id = "502";
    envA.hook.S.cm.loaded = true;
    await envA.hook.startBrowserCam();

    const tickA = envA.intervals.find((i) => !i.cleared && Math.round(i.ms) === Math.round(1000 / 24));
    assert.ok(tickA, "camera capture interval must be active");
    tickA.fn();
    await flushMicrotasks();

    const postA = envA.fetchCalls.find((c) => c.base === "/api/call/video/in/502");
    assert.ok(postA, "must POST JPEG frame via toDataURL fallback when toBlob is absent");
    assert.equal(postA.headers["Content-Type"], "image/jpeg");
    const bufA = Buffer.from(await postA.body.arrayBuffer());
    assert.equal(bufA[0], 0xff);
    assert.equal(bufA[1], 0xd8);
    assert.equal(bufA[bufA.length - 2], 0xff);
    assert.equal(bufA[bufA.length - 1], 0xd9);
    const tracesA = envA.getTraces();
    assert.ok(tracesA.some((t) => t.stage === "canvas_fallback_dataurl"), "must trace toDataURL fallback");
    assert.ok(tracesA.some((t) => t.stage === "first_frame_ok" && t.encode_mode === "dataurl"));
    envA.hook.stopBrowserCam(false);

    // 2b: toBlob returns null -> falls back to toDataURL cleanly
    const streamB = makeMockStream();
    const envB = createCamHarness({
      toBlobMode: "null",
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => streamB },
    });
    await flushMicrotasks();
    envB.hook.S.calls.active = { call_id: "503", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envB.hook.S.cm.id = "503";
    envB.hook.S.cm.loaded = true;
    await envB.hook.startBrowserCam();
    envB.intervals.find((i) => !i.cleared && Math.round(i.ms) === Math.round(1000 / 24)).fn();
    await flushMicrotasks();
    assert.ok(envB.fetchCalls.some((c) => c.base === "/api/call/video/in/503"), "must recover via toDataURL when toBlob returns null");
    envB.hook.stopBrowserCam(false);

    // 2c: Both toBlob (null) and toDataURL (non-JPEG) fail -> inline diagnostic + trace + stops at 10 errors
    const streamC = makeMockStream();
    const envC = createCamHarness({
      toBlobMode: "null",
      toDataUrlMode: "png",
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => streamC },
    });
    await flushMicrotasks();
    envC.hook.S.calls.active = { call_id: "504", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envC.hook.S.cm.id = "504";
    envC.hook.S.cm.loaded = true;
    await envC.hook.startBrowserCam();
    const tickC = envC.intervals.find((i) => !i.cleared && Math.round(i.ms) === Math.round(1000 / 24));
    for (let i = 0; i < 10; i++) {
      tickC.fn();
      await flushMicrotasks();
    }
    assert.match(envC.getCamDiagText(), /\[(NullBlob|InvalidDataUrl)\]/);
    assert.ok(envC.getTraces().some((t) => t.stage === "canvas_encode_err" && (t.error_name === "NullBlob" || t.error_name === "InvalidDataUrl")));
    assert.equal(envC.hook.S.cm.bcam, false, "must stop camera after 10 encode errors");
  });

  it("3. surfaces video.play() NotAllowedError (with gesture retry) and NoVideoFrame when videoWidth stays 0", async () => {
    let shouldRejectPlay = true;
    const stream = makeMockStream();
    const env = createCamHarness({
      videoWidth: 0,
      videoHeight: 0,
      readyState: 0,
      onVideoPlay: async () => {
        if (shouldRejectPlay) {
          const e = new Error("play() failed because user didn't interact");
          e.name = "NotAllowedError";
          throw e;
        }
      },
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => stream },
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "505", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    env.hook.S.cm.id = "505";
    env.hook.S.cm.loaded = true;

    await env.hook.startBrowserCam();
    assert.match(env.getCamDiagText(), /\[NotAllowedError\]/);
    assert.ok(env.getTraces().some((t) => t.stage === "video_play_err" && t.error_name === "NotAllowedError"));

    // Pointer gesture retries video.play()
    shouldRejectPlay = false;
    env.document.dispatchEvent({ type: "pointerdown" });
    await flushMicrotasks();
    assert.equal(env.createdVideos[0].playCalls, 2);

    // Advance 4.1s while videoWidth is still 0 -> surfaces [NoVideoFrame]
    const tick = env.intervals.find((i) => !i.cleared && Math.round(i.ms) === Math.round(1000 / 24));
    env.advanceNow(4100);
    tick.fn();
    await flushMicrotasks();
    assert.match(env.getCamDiagText(), /\[NoVideoFrame\]/);
    assert.ok(env.getTraces().some((t) => t.stage === "video_no_frame" && t.error_name === "NoVideoFrame"));
    env.hook.stopBrowserCam(false);
  });

  it("4. reports getUserMedia DOMExceptions (NotAllowedError/NotReadableError) and falls back on macOS/OverconstrainedError", async () => {
    // 4a: NotAllowedError surfaces inline in #callcard and posts trace
    const envErr = createCamHarness({
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => {
          const e = new Error("Permission denied");
          e.name = "NotAllowedError";
          throw e;
        },
      },
    });
    await flushMicrotasks();
    envErr.hook.S.calls.active = { call_id: "506", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envErr.hook.S.cm.id = "506";
    envErr.hook.S.cm.loaded = true;
    await envErr.hook.startBrowserCam();
    assert.match(envErr.getCamDiagText(), /\[NotAllowedError\]/);
    assert.ok(envErr.getTraces().some((t) => t.stage === "get_media_err" && t.error_name === "NotAllowedError"));

    // 4b: macOS NotReadableError on exact deviceId falls back to secondary device; OverconstrainedError falls back to { video: true }
    const gumCalls = [];
    const fallbackStream = makeMockStream("External USB Cam");
    const envFb = createCamHarness({
      devices: [
        { kind: "videoinput", deviceId: "cam-1", label: "FaceTime HD Camera" },
        { kind: "videoinput", deviceId: "cam-2", label: "USB Webcam" },
      ],
      desktopDevices: {
        mic: [],
        spk: [],
        cam: [
          { name: "FaceTime HD Camera", transport: "builtin" },
          { name: "USB Webcam", transport: "usb" },
        ],
      },
      mediaDevices: {
        enumerateDevices: async () => [
          { kind: "videoinput", deviceId: "cam-1", label: "FaceTime HD Camera" },
          { kind: "videoinput", deviceId: "cam-2", label: "USB Webcam" },
        ],
        getUserMedia: async (c) => {
          gumCalls.push(c);
          if (c.video && c.video.deviceId && c.video.deviceId.exact === "cam-1") {
            const e = new Error("Busy");
            e.name = "NotReadableError";
            throw e;
          }
          if (c.video && c.video.deviceId && c.video.deviceId.exact === "cam-2") {
            const e = new Error("Bad constraint");
            e.name = "OverconstrainedError";
            throw e;
          }
          if (c.video && typeof c.video === "object" && c.video.frameRate) {
            const e = new Error("Unsupported fps");
            e.name = "OverconstrainedError";
            throw e;
          }
          return fallbackStream;
        },
      },
    });
    await flushMicrotasks();
    const got = await envFb.hook.getMedia("cam", { video: { width: { ideal: 640 }, height: { ideal: 480 }, frameRate: { ideal: 15 } }, audio: false });
    assert.equal(got, fallbackStream);
    assert.equal(gumCalls.length, 4);
    assert.deepEqual(JSON.parse(JSON.stringify(gumCalls[3])), { video: true, audio: false });
    assert.ok(envFb.getTraces().some((t) => t.stage === "get_media_fallback" && t.error_name === "OverconstrainedError"));
  });

  it("5. exposes HTTP 409/401 POST errors and track ended events in #callcard and client_trace", async () => {
    let videoInStatus = 409;
    let videoInBody = { ok: false, error: "chua_co_media" };
    const stream = makeMockStream("FaceTime HD Camera");
    const env = createCamHarness({
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => stream },
      fetchHandler: async (_u, base) => {
        if (base === "/api/call/video/in/507") {
          return { ok: false, status: videoInStatus, json: async () => videoInBody };
        }
        return undefined;
      },
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "507", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    env.hook.S.cm.id = "507";
    env.hook.S.cm.loaded = true;

    await env.hook.startBrowserCam();
    const tick = env.intervals.find((i) => !i.cleared && Math.round(i.ms) === Math.round(1000 / 24));
    tick.fn();
    await flushMicrotasks();

    assert.match(env.getCamDiagText(), /\[HTTP 409\]/);
    assert.ok(env.getTraces().some((t) => t.stage === "post_err" && t.http_status === 409 && t.detail === "chua_co_media"));
    assert.equal(env.hook.S.cm.bcam, true, "single 409 does not immediately kill camera");

    // Track ended stops camera and surfaces [TrackEnded]
    stream.track.emit("ended");
    await flushMicrotasks();
    assert.match(env.getCamDiagText(), /\[TrackEnded\]/);
    assert.ok(env.getTraces().some((t) => t.stage === "track_ended" && t.error_name === "TrackEnded"));
    assert.equal(env.hook.S.cm.bcam, false);
  });

  it("6. hides broken remote video <img> before load and clears src on fallback", () => {
    const env = createCamHarness();
    const box = env.hook.videoView({ call_id: "508", type: "video" }, {});
    const img = box.children[0];
    assert.ok(img.src.includes("/api/call/video/view"));
    env.hook.S.vv.fallback();
    assert.equal(img.hasAttribute("src"), false, "vv.fallback() must remove broken src attribute");
    const css = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
    assert.match(css, /\.vvbox:not\(\.on\)\s+\.vview\s*\{\s*opacity:\s*0;\s*\}/);
  });

  it("7. backend Rust & macOS workflow contracts are syntax-safe and enforce trace/ffmpeg/entitlements guards", () => {
    const rustFiles = [
      "src/calls/video.rs",
      "src/calls/source.rs",
      "src/calls/audio.rs",
      "src/calls/trace.rs",
      "src/rest/call_api.rs",
      "src/rest.rs",
    ];
    for (const rel of rustFiles) {
      const src = fs.readFileSync(path.join(ROOT, rel), "utf8");
      assert.equal(src.includes("std::env::set_var"), false, `${rel} must not use unsafe Rust 2024 set_var`);
      assert.equal(/\.map_err\([^)]*\)\.filter\(/.test(src), false, `${rel} must not call .filter on Result`);
    }

    const restSrc = fs.readFileSync(path.join(ROOT, "src/rest.rs"), "utf8");
    assert.match(restSrc, /\.route\("\/api\/call\/client_trace",\s*post\(call_api::client_trace\)\)/);

    const callApiSrc = fs.readFileSync(path.join(ROOT, "src/rest/call_api.rs"), "utf8");
    assert.match(callApiSrc, /pub\(super\) async fn client_trace/);
    assert.match(callApiSrc, /existing_call_id(?:_calls)?\(&\w+,\s*parsed_call_id\)/, "client_trace must guard call_id against existing_call_id");
    assert.match(callApiSrc, /app\.zalo\.trace\.should_log_video_in\(id\)/);

    const videoSrc = fs.readFileSync(path.join(ROOT, "src/calls/video.rs"), "utf8");
    assert.match(videoSrc, /pub\(crate\) fn ffmpeg_bin\(/);
    assert.match(videoSrc, /\/opt\/homebrew\/bin\/ffmpeg/);
    assert.match(videoSrc, /\/usr\/local\/bin\/ffmpeg/);

    const ymlSrc = fs.readFileSync(path.join(ROOT, ".github/workflows/macos.yml"), "utf8");
    assert.match(ymlSrc, /codesign --force --entitlements deploy\/macos\/entitlements\.plist --sign - "\$APP_BUNDLE\/Contents\/MacOS\/zalo-rs-macos"(?!\s*\|\|\s*true)/);
    assert.match(ymlSrc, /codesign --force --entitlements deploy\/macos\/entitlements\.plist --sign - "\$APP_BUNDLE"(?!\s*\|\|\s*true)/);
  });

  it("8. recovers camDiag after transient post_err, prevents busy deadlock on sync throw, guards cancel race, and clears diag on manual stop", async () => {
    let mode = "ok";
    let videoPosts = 0;
    const stream = makeMockStream("FaceTime HD Camera");
    const env = createCamHarness({
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => stream },
      fetchHandler: async (_u, base) => {
        if (base === "/api/call/video/in/509") {
          videoPosts++;
          if (mode === "syncThrow") throw new TypeError("sync fetch failure");
          if (mode === "http409") return { ok: false, status: 409, json: async () => ({ ok: false, error: "chua_co_media" }) };
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        return undefined;
      },
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "509", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    env.hook.S.cm.id = "509";
    env.hook.S.cm.loaded = true;
    await env.hook.startBrowserCam();

    const tick = env.intervals.find((i) => !i.cleared && Math.round(i.ms) === Math.round(1000 / 24));
    // First frame OK
    tick.fn();
    await flushMicrotasks();
    assert.equal(env.getCamDiagText(), "");

    // Transient 409 after framesSent >= 1 sets camDiag, then next 200 OK clears it
    mode = "http409";
    tick.fn();
    await flushMicrotasks();
    assert.match(env.getCamDiagText(), /\[HTTP 409\]/);
    mode = "ok";
    tick.fn();
    await flushMicrotasks();
    assert.equal(env.getCamDiagText(), "", "transient post_err must clear on subsequent 200 OK even after framesSent >= 1");

    // Sync/rejected throw in fetch must NOT deadlock busy
    mode = "syncThrow";
    tick.fn();
    await flushMicrotasks();
    assert.match(env.getCamDiagText(), /\[TypeError\]/);
    const postsBefore = videoPosts;
    mode = "ok";
    tick.fn();
    await flushMicrotasks();
    assert.equal(videoPosts, postsBefore + 1, "busy flag must reset after fetch error so next tick runs");

    // Manual toggle off clears camDiag
    mode = "http409";
    tick.fn();
    await flushMicrotasks();
    assert.match(env.getCamDiagText(), /\[HTTP 409\]/);
    const card = env.getEl("callcard");
    const camBtn = findNode(card, (n) => n.tagName === "BUTTON" && /Camera máy này bật/.test(n.textContent));
    assert.ok(camBtn, "Camera toggle button must render");
    camBtn.click();
    await flushMicrotasks();
    assert.equal(env.getCamDiagText(), "", "manual toggle off must clear camDiag");

    // Cancellation race during pending getUserMedia rejection must not write stale camDiag
    let rejectGum = null;
    const envRace = createCamHarness({
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: () => new Promise((_res, rej) => { rejectGum = rej; }),
      },
    });
    await flushMicrotasks();
    envRace.hook.S.calls.active = { call_id: "510", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envRace.hook.S.cm.id = "510";
    envRace.hook.S.cm.loaded = true;
    const pending = envRace.hook.startBrowserCam();
    await flushMicrotasks();
    envRace.hook.stopBrowserCam(false);
    envRace.hook.S.calls.active = null;
    const err = new Error("Aborted");
    err.name = "AbortError";
    rejectGum(err);
    await pending;
    assert.equal(envRace.hook.S.cm.camDiag, null, "cancelled startBrowserCam must not write stale camDiag");
  });

  it("9. reports WKWebView permission denial to Rust via mac_permission_denied IPC (P3-2)", async () => {
    // Từ chối ở tầng WKWebView (người dùng bấm Không cho phép ở hộp thoại native)
    // thì webui phải báo rõ cho Rust qua IPC — không tự cấp lại, không im lặng.
    const ipcCalls = [];
    const env = createCamHarness({
      ipc: { postMessage: (msg) => ipcCalls.push(msg) },
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => {
          const e = new Error("Permission denied");
          e.name = "NotAllowedError";
          throw e;
        },
      },
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "511", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    env.hook.S.cm.id = "511";
    env.hook.S.cm.loaded = true;
    await env.hook.startBrowserCam();
    assert.match(env.getCamDiagText(), /\[NotAllowedError\]/);
    const denied = ipcCalls
      .map((m) => { try { return JSON.parse(m); } catch { return null; } })
      .filter(Boolean);
    assert.ok(
      denied.some((m) => m.type === "mac_permission_denied" && m.kind === "cam"),
      "expected mac_permission_denied IPC for cam, got: " + JSON.stringify(denied)
    );
  });

  it("10. exposes __raloMacOpenChatSearch on window for the native Find menu (P3-4)", async () => {
    // Menu bar Find (Cmd+F) gọi từ Rust qua evaluate_script — hàm phải nằm
    // trên window (nằm trong IIFE thì Rust không gọi được).
    const env = createCamHarness();
    await flushMicrotasks();
    assert.equal(
      typeof env.window.__raloMacOpenChatSearch,
      "function",
      "window.__raloMacOpenChatSearch phải là hàm để menu Find gọi được"
    );
    assert.equal(env.window.__raloMacOpenChatSearch, env.hook.openChatSearch);
    env.hook.S.cur = { id: "u1", type: "user", name: "Người Thử" };
    env.window.__raloMacOpenChatSearch();
    assert.equal(env.hook.S.chatSearch.open, true);
  });

  it("11. captures 1280x720@24fps without upscaling 640x480 and drops JPEG quality to 0.55 when >240KB", async () => {
    // 11a & 11b: 1920x1080 source requests 1280x720@24 (max 30), paces at 1000/24, scales down to 1280x720 at q=0.78
    const gumConstraints = [];
    const blobCalls = [];
    const stream1080 = makeMockStream();
    const env1080 = createCamHarness({
      videoWidth: 1920,
      videoHeight: 1080,
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async (c) => {
          gumConstraints.push(JSON.parse(JSON.stringify(c)));
          return stream1080;
        },
      },
      onToBlob: (cb, mime, quality, canvas) => {
        blobCalls.push({ width: canvas.width, height: canvas.height, mime, quality });
        cb(new env1080.window.Blob([makeJpegBytes(0x78)], { type: mime || "image/jpeg" }));
      },
    });
    await flushMicrotasks();
    env1080.hook.S.calls.active = { call_id: "512", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    env1080.hook.S.cm.id = "512";
    env1080.hook.S.cm.loaded = true;
    await env1080.hook.startBrowserCam();

    assert.deepEqual(gumConstraints, [
      { video: { width: { ideal: 1280 }, height: { ideal: 720 }, frameRate: { ideal: 24, max: 30 } }, audio: false },
    ]);
    const tick1080 = env1080.intervals.find((i) => !i.cleared && Math.abs(i.ms - 1000 / 24) < 0.01);
    assert.ok(tick1080, "capture interval must be paced at 1000 / 24");
    tick1080.fn();
    await flushMicrotasks();

    assert.equal(blobCalls.length, 1);
    assert.equal(blobCalls[0].width, 1280);
    assert.equal(blobCalls[0].height, 720);
    assert.equal(blobCalls[0].quality, 0.78);
    env1080.hook.stopBrowserCam(false);

    // 11c: 640x480 smaller source must NOT be upscaled
    const smallBlobCalls = [];
    const stream480 = makeMockStream();
    const env480 = createCamHarness({
      videoWidth: 640,
      videoHeight: 480,
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => stream480 },
      onToBlob: (cb, mime, quality, canvas) => {
        smallBlobCalls.push({ width: canvas.width, height: canvas.height, quality });
        cb(new env480.window.Blob([makeJpegBytes(0x48)], { type: mime || "image/jpeg" }));
      },
    });
    await flushMicrotasks();
    env480.hook.S.calls.active = { call_id: "513", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    env480.hook.S.cm.id = "513";
    env480.hook.S.cm.loaded = true;
    await env480.hook.startBrowserCam();

    const tick480 = env480.intervals.find((i) => !i.cleared && Math.abs(i.ms - 1000 / 24) < 0.01);
    tick480.fn();
    await flushMicrotasks();

    assert.equal(smallBlobCalls.length, 1);
    assert.equal(smallBlobCalls[0].width, 640);
    assert.equal(smallBlobCalls[0].height, 480);
    assert.equal(smallBlobCalls[0].quality, 0.78);
    env480.hook.stopBrowserCam(false);

    // 11d: first JPEG > 240 * 1024 bytes falls back to quality 0.55 before POSTing
    const oversizeCalls = [];
    const streamBig = makeMockStream();
    const oversizeBytes = new Uint8Array(240 * 1024 + 10);
    oversizeBytes.set(makeJpegBytes(0x99), 0);
    const fallbackBytes = makeJpegBytes(0x55);
    const envBig = createCamHarness({
      videoWidth: 1280,
      videoHeight: 720,
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => streamBig },
      onToBlob: (cb, mime, quality, canvas) => {
        oversizeCalls.push({ width: canvas.width, height: canvas.height, quality });
        const payload = quality > 0.6 ? oversizeBytes : fallbackBytes;
        cb(new envBig.window.Blob([payload], { type: mime || "image/jpeg" }));
      },
    });
    await flushMicrotasks();
    envBig.hook.S.calls.active = { call_id: "514", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envBig.hook.S.cm.id = "514";
    envBig.hook.S.cm.loaded = true;
    await envBig.hook.startBrowserCam();

    const tickBig = envBig.intervals.find((i) => !i.cleared && Math.abs(i.ms - 1000 / 24) < 0.01);
    tickBig.fn();
    await flushMicrotasks();

    assert.deepEqual(oversizeCalls.map((c) => c.quality), [0.78, 0.55]);
    const postBig = envBig.fetchCalls.find((c) => c.base === "/api/call/video/in/514");
    assert.ok(postBig, "must POST fallback frame after re-encoding at quality 0.55");
    assert.equal(postBig.body.size, fallbackBytes.length);
    envBig.hook.stopBrowserCam(false);
  });

  it("11e & 11f. keeps stepping down JPEG quality/canvas size to <=256KiB and drops frame locally without stopping camera when still >256KiB", async () => {
    // 11e: 0.78, 0.55, and 0.4 all return 260 * 1024 bytes (> 256 KiB); stepping down further to 0.28 returns <= 256 KiB
    const hardOversizeBytes = new Uint8Array(260 * 1024);
    hardOversizeBytes.set(makeJpegBytes(0x9a), 0);
    const smallFallbackBytes = makeJpegBytes(0x28);

    const stepDownCalls = [];
    const streamStepDown = makeMockStream();
    const envStepDown = createCamHarness({
      videoWidth: 1280,
      videoHeight: 720,
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => streamStepDown },
      onToBlob: (cb, mime, quality, canvas) => {
        stepDownCalls.push({ width: canvas.width, height: canvas.height, quality });
        const payload = quality > 0.3 && canvas.width >= 1280 ? hardOversizeBytes : smallFallbackBytes;
        cb(new envStepDown.window.Blob([payload], { type: mime || "image/jpeg" }));
      },
    });
    await flushMicrotasks();
    envStepDown.hook.S.calls.active = { call_id: "515", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envStepDown.hook.S.cm.id = "515";
    envStepDown.hook.S.cm.loaded = true;
    await envStepDown.hook.startBrowserCam();

    const tickStepDown = envStepDown.intervals.find((i) => !i.cleared && Math.abs(i.ms - 1000 / 24) < 0.01);
    tickStepDown.fn();
    await flushMicrotasks(80);

    assert.deepEqual(stepDownCalls.map((c) => c.quality), [0.78, 0.55, 0.4, 0.28]);
    const postStepDown = envStepDown.fetchCalls.find((c) => c.base === "/api/call/video/in/515");
    assert.ok(postStepDown, "must POST frame once quality step-down produces <= 256 KiB");
    assert.ok(postStepDown.body.size <= 256 * 1024);
    assert.equal(postStepDown.body.size, smallFallbackBytes.length);
    envStepDown.hook.stopBrowserCam(false);

    // 11e (canvas downscale branch): all qualities at 1280x720 stay > 256 KiB, resized canvas (< 1280) succeeds <= 256 KiB
    const resizeCalls = [];
    const streamResize = makeMockStream();
    const envResize = createCamHarness({
      videoWidth: 1280,
      videoHeight: 720,
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => streamResize },
      onToBlob: (cb, mime, quality, canvas) => {
        resizeCalls.push({ width: canvas.width, height: canvas.height, quality });
        const payload = canvas.width < 1280 ? smallFallbackBytes : hardOversizeBytes;
        cb(new envResize.window.Blob([payload], { type: mime || "image/jpeg" }));
      },
    });
    await flushMicrotasks();
    envResize.hook.S.calls.active = { call_id: "516", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envResize.hook.S.cm.id = "516";
    envResize.hook.S.cm.loaded = true;
    await envResize.hook.startBrowserCam();

    const tickResize = envResize.intervals.find((i) => !i.cleared && Math.abs(i.ms - 1000 / 24) < 0.01);
    tickResize.fn();
    await flushMicrotasks(80);

    assert.ok(resizeCalls.some((c) => c.width < 1280 && c.height < 720), "must downscale canvas when all full-res qualities exceed 256 KiB");
    const postResize = envResize.fetchCalls.find((c) => c.base === "/api/call/video/in/516");
    assert.ok(postResize, "must POST frame once downscaled canvas produces <= 256 KiB");
    assert.ok(postResize.body.size <= 256 * 1024);
    assert.equal(postResize.body.size, smallFallbackBytes.length);
    envResize.hook.stopBrowserCam(false);

    // 11f: every encode attempt (including lowest quality and downscaled canvas) returns 260 * 1024 bytes -> skip POST, keep camera active
    const dropCalls = [];
    const streamDrop = makeMockStream();
    const envDrop = createCamHarness({
      videoWidth: 1280,
      videoHeight: 720,
      mediaDevices: { enumerateDevices: async () => [], getUserMedia: async () => streamDrop },
      onToBlob: (cb, mime, quality, canvas) => {
        dropCalls.push({ width: canvas.width, height: canvas.height, quality });
        cb(new envDrop.window.Blob([hardOversizeBytes], { type: mime || "image/jpeg" }));
      },
    });
    await flushMicrotasks();
    envDrop.hook.S.calls.active = { call_id: "517", thread_id: "u1", type: "video", status: "answered", answered_at: 10, media: { settling: false } };
    envDrop.hook.S.cm.id = "517";
    envDrop.hook.S.cm.loaded = true;
    await envDrop.hook.startBrowserCam();

    const tickDrop = envDrop.intervals.find((i) => !i.cleared && Math.abs(i.ms - 1000 / 24) < 0.01);
    tickDrop.fn();
    await flushMicrotasks(80);

    assert.ok(dropCalls.length >= 9, "must exhaust quality and downscale retries before dropping frame");
    const videoPosts = envDrop.fetchCalls.filter((c) => c.base.startsWith("/api/call/video/in/"));
    assert.equal(videoPosts.length, 0, "must NOT POST frame to /api/call/video/in/... when still > 256 KiB");
    assert.equal(envDrop.hook.S.cm.bcam, true, "must keep browser camera running after skipping oversize frame");
    envDrop.hook.stopBrowserCam(false);
  });
});
