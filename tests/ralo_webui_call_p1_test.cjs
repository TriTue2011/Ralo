"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const VIDEO_WS_PATH = path.join(ROOT, "static/zalo/video-ws.js");
const MIC_WORKLET_PATH = path.join(ROOT, "static/zalo/mic-worklet.js");
const LOWLAT_PATH = path.join(ROOT, "static/zalo/lowlat.js");
const ERRORS_PATH = path.join(ROOT, "static/zalo/errors.js");
const SSE_PATH = path.join(ROOT, "static/zalo/sse.js");
const CALL_PATH = path.join(ROOT, "static/zalo/call.js");
const CALL_VIDEO_PATH = path.join(ROOT, "static/zalo/call-video.js");
const APP_PATH = path.join(ROOT, "static/zalo/app.js");

const VideoWs = require(VIDEO_WS_PATH);
const MicWorklet = require(MIC_WORKLET_PATH);
const LowLat = require(LOWLAT_PATH);

function flushMicrotasks(n = 15) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function makePacket({ key = false, codec = 1, ts90k = 90000, seq = 1, payload = new Uint8Array([0x00, 0x00, 0x01, 0x41]) } = {}) {
  const buf = new ArrayBuffer(10 + payload.length);
  const bytes = new Uint8Array(buf);
  const view = new DataView(buf);
  bytes[0] = 0x52; // 'R'
  bytes[1] = (key ? 1 : 0) | ((codec & 7) << 1);
  view.setUint32(2, ts90k >>> 0, false);
  view.setUint32(6, seq >>> 0, false);
  bytes.set(payload, 10);
  return buf;
}

function makeMockEl(id = "", tag = "div") {
  const classSet = new Set();
  const attrs = Object.create(null);
  const el = {
    id,
    tagName: tag.toUpperCase(),
    nodeType: tag === "#fragment" ? 11 : 1,
    style: {},
    dataset: {},
    children: [],
    listeners: {},
    parentNode: null,
    parentElement: null,
    firstChild: null,
    hidden: false,
    disabled: false,
    value: "",
    src: "",
    width: 0,
    height: 0,
    naturalWidth: 0,
    naturalHeight: 0,
    onload: null,
    onerror: null,
    _text: "",
    _ctx2d: {
      draws: [],
      drawImage(frame, x, y, w, h) {
        this.draws.push({ frame, x, y, w, h });
      },
    },
    getContext(kind) {
      return kind === "2d" ? this._ctx2d : null;
    },
    get className() { return [...classSet].join(" "); },
    set className(v) {
      classSet.clear();
      for (const c of String(v || "").split(/\s+/).filter(Boolean)) classSet.add(c);
    },
    classList: {
      add(...xs) { xs.forEach((x) => x && classSet.add(x)); },
      remove(...xs) { xs.forEach((x) => classSet.delete(x)); },
      toggle(x, f) {
        if (f === undefined) { if (classSet.has(x)) classSet.delete(x); else classSet.add(x); }
        else if (f) classSet.add(x);
        else classSet.delete(x);
        return classSet.has(x);
      },
      contains(x) { return classSet.has(x); },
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
        for (const ch of c.children) { if (typeof ch === "object") { ch.parentNode = this; ch.parentElement = this; } }
        this.children.push(...c.children);
        c.children = [];
      } else {
        if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        this.children.push(c);
      }
      this.firstChild = this.children[0] || null;
      return c;
    },
    insertBefore(c, ref) {
      if (!c) return c;
      if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
      const idx = ref ? this.children.indexOf(ref) : -1;
      if (idx >= 0) this.children.splice(idx, 0, c);
      else this.children.push(c);
      this.firstChild = this.children[0] || null;
      return c;
    },
    append(...cs) {
      for (const c of cs.flat()) {
        if (c === null || c === undefined || c === false) continue;
        this.appendChild(typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) });
      }
    },
    replaceChildren(...cs) {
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
    querySelector(sel) {
      const parts = String(sel || "").trim().split(/\s+/).filter(Boolean);
      const matchPart = (node, part) => {
        if (!node || node.nodeType !== 1) return false;
        if (part.startsWith("#")) return node.id === part.slice(1);
        if (part.startsWith(".")) return !!(node.classList && node.classList.contains(part.slice(1)));
        return node.tagName === part.toUpperCase();
      };
      const findDesc = (root, part) => {
        for (const c of root.children || []) {
          if (matchPart(c, part)) return c;
          if (c && typeof c.querySelector === "function") {
            const hit = findDesc(c, part);
            if (hit) return hit;
          }
        }
        return null;
      };
      let cur = this;
      for (const p of parts) {
        cur = findDesc(cur, p);
        if (!cur) return null;
      }
      return cur;
    },
    querySelectorAll() { return []; },
    setAttribute(k, v) {
      const sv = String(v);
      attrs[k] = sv;
      if (k === "id") this.id = sv;
      else if (k === "class") this.className = sv;
      else if (k === "src") this.src = sv;
      else if (k === "hidden") this.hidden = true;
    },
    getAttribute(k) { return k in attrs ? attrs[k] : null; },
    removeAttribute(k) {
      delete attrs[k];
      if (k === "src") this.src = "";
      else if (k === "hidden") this.hidden = false;
    },
    get textContent() {
      if (this.children.length) return this.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
      return this._text;
    },
    set textContent(v) {
      this._text = String(v ?? "");
      this.children = this._text ? [{ nodeType: 3, textContent: this._text }] : [];
    },
  };
  return el;
}

function makeVideoWsSandbox(opts = {}) {
  const wsInstances = [];
  const decoders = [];
  const chunks = [];
  const timers = new Map();
  let nextTimerId = 1;

  class MockWebSocket {
    constructor(url) {
      this.url = url;
      this.binaryType = "";
      this.readyState = 1;
      this.closed = false;
      this.onopen = null;
      this.onmessage = null;
      this.onerror = null;
      this.onclose = null;
      wsInstances.push(this);
    }
    close() {
      this.closed = true;
      this.readyState = 3;
    }
  }

  class MockVideoDecoder {
    constructor({ output, error }) {
      this.output = output;
      this.error = error;
      this.state = "unconfigured";
      this.configs = [];
      this.decoded = [];
      this.closed = false;
      decoders.push(this);
    }
    configure(cfg) {
      this.configs.push(cfg);
      this.state = "configured";
    }
    decode(chunk) {
      this.decoded.push(chunk);
    }
    close() {
      this.closed = true;
      this.state = "closed";
    }
  }

  class MockEncodedVideoChunk {
    constructor(init) {
      Object.assign(this, init);
      chunks.push(this);
    }
  }

  const createdCanvases = [];
  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp,
    Number, String, Boolean, URL, URLSearchParams, Uint8Array, ArrayBuffer, DataView,
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, ms });
      return id;
    },
    clearTimeout: (id) => { timers.delete(id); },
    location: opts.location || { protocol: "https:", host: "ralo.example.com", origin: "https://ralo.example.com", href: "https://ralo.example.com/" },
    document: {
      createElement(tag) {
        const el = makeMockEl("", tag);
        if (tag === "canvas") createdCanvases.push(el);
        return el;
      },
    },
    __zIng: opts.__zIng || "",
  };
  if (opts.withWebCodecs !== false) {
    sandbox.WebSocket = MockWebSocket;
    sandbox.VideoDecoder = MockVideoDecoder;
    sandbox.EncodedVideoChunk = MockEncodedVideoChunk;
  }
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(VIDEO_WS_PATH, "utf8"), sandbox);
  return {
    VideoWs: sandbox.VideoWs,
    wsInstances,
    decoders,
    chunks,
    createdCanvases,
    timers,
    fireTimersByDelay(ms) {
      const matching = [...timers.values()].filter((t) => t.ms === ms);
      for (const t of matching) {
        timers.delete(t.id);
        t.fn();
      }
      return matching.length;
    },
  };
}

describe("VideoWs (static/zalo/video-ws.js)", () => {
  it("parses 10-byte RALO binary packets and extracts SPS codec avc1.XXYYZZ", () => {
    const spsPayload = new Uint8Array([
      0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xe0, 0x1f, 0x8d, 0x68,
      0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80,
      0x00, 0x00, 0x01, 0x65, 0x88, 0x84,
    ]);
    const buf = makePacket({ key: true, codec: 1, ts90k: 0x00112233, seq: 42, payload: spsPayload });
    const pkt = VideoWs.parsePacket(buf);
    assert.ok(pkt);
    assert.equal(pkt.key, true);
    assert.equal(pkt.codec, 1);
    assert.equal(pkt.ts90k, 0x00112233);
    assert.equal(pkt.seq, 42);
    assert.equal(pkt.payload.length, spsPayload.length);

    const hevcPkt = VideoWs.parsePacket(makePacket({ key: false, codec: 2, ts90k: 123, seq: 9 }));
    assert.equal(hevcPkt.key, false);
    assert.equal(hevcPkt.codec, 2);

    assert.equal(VideoWs.parsePacket(new ArrayBuffer(5)), null);
    assert.equal(VideoWs.parsePacket(new Uint8Array([0x51, 0, 0, 0, 0, 0, 0, 0, 0, 0])), null);

    const sps = VideoWs.extractSps(pkt.payload);
    assert.ok(sps);
    assert.equal(sps[0] & 0x1f, 7);
    assert.equal(VideoWs.codecFromSps(sps), "avc1.42e01f");
    assert.equal(VideoWs.codecFromSps(null), "avc1.42e01f");

    // 3-byte start code SPS (e.g. High profile 100/00/28 = 640028)
    const highSps = VideoWs.extractSps(new Uint8Array([0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x28]));
    assert.equal(VideoWs.codecFromSps(highSps), "avc1.640028");
  });

  it("builds wsUrl with protocol upgrade and HA Ingress prefix", () => {
    const envHttps = makeVideoWsSandbox({
      location: { protocol: "https:", host: "ha.example.com", origin: "https://ha.example.com", href: "https://ha.example.com/" },
      __zIng: "/api/hassio_ingress/abcdefgh",
    });
    assert.equal(envHttps.VideoWs.wsUrl("/api/call/video/ws?call_id=1"), "wss://ha.example.com/api/hassio_ingress/abcdefgh/api/call/video/ws?call_id=1");

    const envHttp = makeVideoWsSandbox({
      location: { protocol: "http:", host: "127.0.0.1:8080", origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/" },
    });
    assert.equal(envHttp.VideoWs.wsUrl("/api/call/video/ws?call_id=2"), "ws://127.0.0.1:8080/api/call/video/ws?call_id=2");
  });

  it("waits for keyframe, recovers after seq gap, calls frame.close() in finally, and falls back on HEVC / 4s timeout", () => {
    const env = makeVideoWsSandbox();
    assert.equal(env.VideoWs.supported(), true);
    const container = makeMockEl("box", "div");
    const img = makeMockEl("img", "img");
    container.appendChild(img);

    const events = [];
    const handle = env.VideoWs.attach({
      container,
      img,
      urlPath: "/api/call/video/ws?call_id=c1",
      onLive: () => events.push(["live"]),
      onResize: (w, h) => events.push(["resize", w, h]),
      onFallback: (reason) => events.push(["fallback", reason]),
    });
    assert.ok(handle);
    assert.equal(env.wsInstances.length, 1);
    const ws = env.wsInstances[0];
    assert.equal(ws.binaryType, "arraybuffer");
    assert.equal(env.timers.size, 1);

    // Delta before first keyframe -> ignored
    ws.onmessage({ data: makePacket({ key: false, codec: 1, ts90k: 90, seq: 1 }) });
    assert.equal(env.decoders.length, 0);

    // Keyframe arrives with SPS -> configures decoder and decodes
    const keyPayload = new Uint8Array([0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xe0, 0x1f, 0x00, 0x00, 0x01, 0x65, 0x88]);
    ws.onmessage({ data: makePacket({ key: true, codec: 1, ts90k: 90, seq: 2, payload: keyPayload }) });
    assert.equal(env.decoders.length, 1);
    assert.equal(env.decoders[0].configs[0].codec, "avc1.42e01f");
    assert.equal(env.decoders[0].configs[0].optimizeForLatency, true);
    assert.equal(env.decoders[0].decoded.length, 1);
    assert.equal(env.decoders[0].decoded[0].type, "key");
    assert.equal(env.decoders[0].decoded[0].timestamp, 1000);

    // Simulate decoded VideoFrame output
    let closedCount = 0;
    env.decoders[0].output({
      displayWidth: 640,
      displayHeight: 360,
      close() { closedCount++; },
    });
    assert.equal(closedCount, 1);
    assert.equal(handle.canvas.width, 640);
    assert.equal(handle.canvas.height, 360);
    assert.equal(handle.canvas.classList.contains("on"), true);
    assert.equal(img.style.display, "none");
    assert.equal(env.timers.size, 0, "4s timeout must be cleared once live");
    assert.deepEqual(events, [["live"], ["resize", 640, 360]]);

    // Normal sequential delta -> decoded
    ws.onmessage({ data: makePacket({ key: false, codec: 1, ts90k: 180, seq: 3 }) });
    assert.equal(env.decoders[0].decoded.length, 2);

    // Sequence gap (seq jumps 3 -> 5) -> delta ignored until next keyframe
    ws.onmessage({ data: makePacket({ key: false, codec: 1, ts90k: 270, seq: 5 }) });
    assert.equal(env.decoders[0].decoded.length, 2);
    ws.onmessage({ data: makePacket({ key: false, codec: 1, ts90k: 360, seq: 6 }) });
    assert.equal(env.decoders[0].decoded.length, 2);

    // Next keyframe recovers
    ws.onmessage({ data: makePacket({ key: true, codec: 1, ts90k: 450, seq: 7, payload: keyPayload }) });
    assert.equal(env.decoders[0].decoded.length, 3);

    // frame.close() must still run even if onLive throws
    let throwClosed = 0;
    const errEnv = makeVideoWsSandbox();
    const errContainer = makeMockEl("box2", "div");
    const errImg = makeMockEl("img2", "img");
    errContainer.appendChild(errImg);
    errEnv.VideoWs.attach({
      container: errContainer,
      img: errImg,
      urlPath: "/api/call/video/ws?call_id=c2",
      onLive: () => { throw new Error("boom"); },
      onFallback: () => {},
    });
    errEnv.wsInstances[0].onmessage({ data: makePacket({ key: true, codec: 1, ts90k: 90, seq: 1, payload: keyPayload }) });
    assert.throws(() => {
      errEnv.decoders[0].output({ displayWidth: 320, displayHeight: 240, close() { throwClosed++; } });
    }, /boom/);
    assert.equal(throwClosed, 1, "frame.close() must run in finally even on throw");

    // HEVC packet triggers fallback("codec") and clean teardown
    ws.onmessage({ data: makePacket({ key: true, codec: 2, ts90k: 540, seq: 8 }) });
    assert.deepEqual(events.at(-1), ["fallback", "codec"]);
    assert.equal(ws.closed, true);
    assert.equal(env.decoders[0].closed, true);
    assert.equal(img.style.display, "");

    // 4s decode timeout when no frame renders
    const toEnv = makeVideoWsSandbox();
    const toBox = makeMockEl("box3", "div");
    const toImg = makeMockEl("img3", "img");
    toBox.appendChild(toImg);
    const toReasons = [];
    const toHandle = toEnv.VideoWs.attach({
      container: toBox,
      img: toImg,
      urlPath: "/api/call/video/ws?call_id=c3",
      onFallback: (r) => toReasons.push(r),
    });
    // pause cancels timeout; resume re-arms it
    toHandle.pause();
    assert.equal(toEnv.timers.size, 0);
    toHandle.resume();
    assert.equal(toEnv.timers.size, 1);
    assert.equal(toEnv.fireTimersByDelay(4000), 1);
    assert.deepEqual(toReasons, ["timeout"]);
    assert.equal(toEnv.wsInstances[0].closed, true);
  });
});

describe("Safari 15 / no-WebCodecs fallback & call.js integration", () => {
  it("reports VideoWs.supported() === false without WebCodecs and call.js falls back cleanly to /api/call/video/view", async () => {
    const noWcEnv = makeVideoWsSandbox({ withWebCodecs: false });
    assert.equal(noWcEnv.VideoWs.supported(), false);

    // Load call.js alongside VideoWs without WebCodecs -> uses MJPEG /api/call/video/view
    const els = new Map();
    const body = makeMockEl("body", "body");
    for (const id of ["cw", "cw-nm", "cw-st", "cw-tm", "cw-stage", "cw-vbox", "cw-vview", "cw-wait", "cw-panel", "cw-vup", "cw-toggles", "cw-gains", "cw-acts", "cw-toast"]) {
      const el = makeMockEl(id, id === "cw-vview" ? "img" : "div");
      if (id === "cw-vup" || id === "cw-toast" || id === "cw-vview") el.hidden = true;
      els.set(id, el);
      body.appendChild(el);
    }
    const sandbox = {
      console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp,
      Number, String, Boolean, URL, URLSearchParams, Uint8Array, ArrayBuffer, DataView,
      encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
      Image: class { constructor() { this.src = ""; this.onload = null; this.onerror = null; } },
      setTimeout: () => 1, clearTimeout: () => {},
      setInterval: () => 1, clearInterval: () => {},
      document: {
        documentElement: makeMockEl("html", "html"),
        body,
        title: "",
        getElementById: (id) => els.get(id) || null,
        createElement: (tag) => makeMockEl("", tag),
        createElementNS: (_ns, tag) => makeMockEl("", tag),
        createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
      },
      localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
      location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/call", protocol: "http:", host: "127.0.0.1:8080", search: "" },
      performance: { now: () => 1000 },
      close: () => {},
      fetch: async (url) => {
        const u = String(url);
        if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
        return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
      },
    };
    sandbox.window = sandbox;
    sandbox.self = sandbox;
    sandbox.globalThis = sandbox;
    let hook = null;
    sandbox.__CALL_TEST_HOOK__ = (h) => { hook = h; };
    vm.createContext(sandbox);
    vm.runInContext(fs.readFileSync(ERRORS_PATH, "utf8"), sandbox);
    vm.runInContext(fs.readFileSync(VIDEO_WS_PATH, "utf8"), sandbox);
    vm.runInContext(fs.readFileSync(CALL_PATH, "utf8"), sandbox);
    await flushMicrotasks();

    assert.equal(sandbox.VideoWs.supported(), false);
    hook.S.call = { call_id: "sf-1", thread_id: "u1", peer: "Khach", type: "video", status: "answered", answered_at: 100 };
    hook.render();
    assert.equal(hook.S.vid.mode, "stream");
    assert.ok(els.get("cw-vview").src.includes("/api/call/video/view?call_id=sf-1"));
  });

  it("call.js uses VideoWs when supported and falls back to /api/call/video/view on WS failure", async () => {
    const els = new Map();
    const body = makeMockEl("body", "body");
    for (const id of ["cw", "cw-nm", "cw-st", "cw-tm", "cw-stage", "cw-vbox", "cw-vview", "cw-wait", "cw-panel", "cw-vup", "cw-toggles", "cw-gains", "cw-acts", "cw-toast"]) {
      const el = makeMockEl(id, id === "cw-vview" ? "img" : "div");
      if (id === "cw-vup" || id === "cw-toast" || id === "cw-vview") el.hidden = true;
      els.set(id, el);
      body.appendChild(el);
    }
    els.get("cw-vbox").appendChild(els.get("cw-vview"));
    const wsList = [];
    const decoders = [];
    class MockWS {
      constructor(url) { this.url = url; this.readyState = 1; wsList.push(this); }
      close() { this.readyState = 3; }
    }
    class MockDec {
      constructor({ output, error }) { this.output = output; this.error = error; this.state = "unconfigured"; decoders.push(this); }
      configure() { this.state = "configured"; }
      decode() {}
      close() { this.state = "closed"; }
    }
    class MockChunk { constructor(i) { Object.assign(this, i); } }

    const sandbox = {
      console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp,
      Number, String, Boolean, URL, URLSearchParams, Uint8Array, ArrayBuffer, DataView,
      encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
      Image: class { constructor() { this.src = ""; this.onload = null; this.onerror = null; } },
      WebSocket: MockWS, VideoDecoder: MockDec, EncodedVideoChunk: MockChunk,
      setTimeout: () => 1, clearTimeout: () => {},
      setInterval: () => 1, clearInterval: () => {},
      document: {
        documentElement: makeMockEl("html", "html"),
        body,
        title: "",
        getElementById: (id) => els.get(id) || null,
        createElement: (tag) => makeMockEl("", tag),
        createElementNS: (_ns, tag) => makeMockEl("", tag),
        createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
      },
      localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
      location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/call", protocol: "http:", host: "127.0.0.1:8080", search: "" },
      performance: { now: () => 1000 },
      close: () => {},
      fetch: async (url) => {
        const u = String(url);
        if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
        return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
      },
    };
    sandbox.window = sandbox;
    sandbox.self = sandbox;
    sandbox.globalThis = sandbox;
    let hook = null;
    sandbox.__CALL_TEST_HOOK__ = (h) => { hook = h; };
    vm.createContext(sandbox);
    vm.runInContext(fs.readFileSync(ERRORS_PATH, "utf8"), sandbox);
    vm.runInContext(fs.readFileSync(VIDEO_WS_PATH, "utf8"), sandbox);
    vm.runInContext(fs.readFileSync(CALL_PATH, "utf8"), sandbox);
    await flushMicrotasks();

    hook.S.call = { call_id: "ws-1", thread_id: "u1", peer: "Khach", type: "video", status: "answered", answered_at: 100 };
    hook.render();
    assert.equal(hook.S.vid.mode, "ws");
    assert.equal(wsList.length, 1);
    assert.equal(wsList[0].url, "ws://127.0.0.1:8080/api/call/video/ws?call_id=ws-1");

    // Simulate WS failure -> falls back seamlessly to MJPEG view
    wsList[0].onerror();
    assert.equal(hook.S.vid.mode, "stream");
    assert.ok(els.get("cw-vview").src.includes("/api/call/video/view?call_id=ws-1"));
  });
});

describe("mic-worklet.js & app.js AudioWorklet/ScriptProcessor integration", () => {
  it("resamples 48kHz and 44.1kHz audio to 640-sample 16kHz Int16Array chunks", () => {
    assert.equal(MicWorklet.MIC_CHUNK, 640);

    // 48kHz: 1 second = 48000 samples -> 16000 output samples = 25 chunks of 640
    const st48 = {};
    const in48 = new Float32Array(48000);
    for (let i = 0; i < in48.length; i++) in48[i] = Math.sin((2 * Math.PI * 440 * i) / 48000) * 0.8;
    const chunks48 = MicWorklet.resampleTo16kInt16(in48, 48000, st48);
    assert.equal(chunks48.length, 25);
    assert.ok(chunks48.every((c) => c instanceof Int16Array && c.length === 640));

    // Streaming 128-sample blocks at 48kHz (15 blocks = 1920 samples = 40ms -> 1 chunk of 640)
    const stStream48 = {};
    let total48 = 0;
    for (let b = 0; b < 15; b++) {
      const blk = new Float32Array(128).fill(0.5);
      const out = MicWorklet.resampleTo16kInt16(blk, 48000, stStream48);
      for (const c of out) {
        assert.equal(c.length, 640);
        assert.ok(Math.abs(c[0] - Math.floor(0.5 * 0x7fff)) <= 1);
        total48++;
      }
    }
    assert.equal(total48, 1);

    // 44.1kHz: 1 second = 44100 samples -> 16000 output samples = 25 chunks of 640
    const st44 = {};
    const in44 = new Float32Array(44100);
    for (let i = 0; i < in44.length; i++) in44[i] = i / 44100 - 0.5;
    const chunks44 = MicWorklet.resampleTo16kInt16(in44, 44100, st44);
    assert.equal(chunks44.length, 25);
    assert.ok(chunks44.every((c) => c instanceof Int16Array && c.length === 640));
    // First sample ~ -0.5 * 32768 = -16384, last sample ~ +0.5 * 32767 = +16383
    assert.ok(chunks44[0][0] <= -16000);
    assert.ok(chunks44[24][639] >= 16000);

    // AudioWorkletProcessor registration inside AudioWorkletGlobalScope
    let registeredName = "";
    let RegisteredCls = null;
    const awSandbox = {
      Float32Array, Int16Array, Math, Number,
      sampleRate: 48000,
      AudioWorkletProcessor: class { constructor() { this.port = { posted: [], postMessage(d, t) { this.posted.push({ d, t }); } }; } },
      registerProcessor(name, cls) { registeredName = name; RegisteredCls = cls; },
    };
    vm.createContext(awSandbox);
    vm.runInContext(fs.readFileSync(MIC_WORKLET_PATH, "utf8"), awSandbox);
    assert.equal(registeredName, "ralo-mic-processor");
    const proc = new RegisteredCls();
    const keepAlive = proc.process([[new Float32Array(1920).fill(0.25)]]);
    assert.equal(keepAlive, true);
    assert.equal(proc.port.posted.length, 1);
    assert.equal(proc.port.posted[0].d.byteLength, 1280);
  });

  function runAppMicTest(mode) {
    const els = new Map();
    const body = makeMockEl("body", "body");
    const ensureEl = (id, tag = "div") => {
      const el = makeMockEl(id, tag);
      els.set(id, el);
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
      if (id === "pane-chat") { const head = makeMockEl("", "div"); head.className = "head"; head.append(makeMockEl("", "div")); el.append(head); }
      if (id === "pane-settings") { const hn = makeMockEl("", "div"); hn.className = "head-name"; el.append(hn); }
      if (id === "mainpane") { const comp = makeMockEl("composer", "div"); els.set("composer", comp); const ci = makeMockEl("", "div"); ci.className = "cinput"; comp.append(ci); el.append(comp); }
    }
    const qWrap1 = makeMockEl("", "div");
    const qWrap2 = makeMockEl("", "div");
    qWrap2.appendChild(els.get("q"));
    qWrap1.appendChild(qWrap2);
    body.appendChild(qWrap1);

    const addedModules = [];
    const createdWorklets = [];
    const createdScriptProcs = [];
    const postedAudio = [];
    const gainValues = [];

    class MockAudioContext {
      constructor() {
        this.sampleRate = 48000;
        this.state = "running";
        this.destination = { kind: "dest" };
        if (mode !== "no-worklet") {
          this.audioWorklet = {
            addModule: async (url) => {
              addedModules.push(url);
              if (mode === "reject-worklet") throw new Error("worklet_load_failed");
            },
          };
        }
      }
      resume() { return Promise.resolve(); }
      close() { return Promise.resolve(); }
      createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
      createGain() {
        const g = { gain: { value: 1 }, connect() {}, disconnect() {} };
        gainValues.push(g);
        return g;
      }
      createScriptProcessor(size, ins, outs) {
        const p = { size, ins, outs, onaudioprocess: null, connect() {}, disconnect() {} };
        createdScriptProcs.push(p);
        return p;
      }
    }

    class MockWorkletNode {
      constructor(ctx, name) {
        this.ctx = ctx;
        this.name = name;
        this.port = { onmessage: null };
        this.connected = [];
        createdWorklets.push(this);
      }
      connect(dest) { this.connected.push(dest); }
      disconnect() {}
    }

    let activeCall = null;
    const fetchImpl = async (url, init) => {
      const u = String(url);
      if (u.includes("/api/call/audio/in/")) {
        postedAudio.push({ url: u, body: init && init.body });
        return { ok: true, status: 200, json: async () => ({ ok: true }) };
      }
      if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ desktop: "", logged_in: true }) };
      if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ uid: "accA", login: true, sync: "running", client: "pc" }) };
      if (u.startsWith("/api/calls")) return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: activeCall ? [activeCall] : [] }) };
      if (u.startsWith("/api/contacts")) return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
      if (u.startsWith("/api/conversations")) return { ok: true, status: 200, json: async () => ({ rows: [] }) };
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    };

    const sandbox = {
      console, Math, Date, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp,
      Number, String, Boolean, URL, URLSearchParams, Intl, Uint8Array, Int16Array, Float32Array, ArrayBuffer, DataView,
      encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
      Image: class { constructor() { this.src = ""; } },
      setTimeout: () => 1, clearTimeout: () => {},
      setInterval: () => 1, clearInterval: () => {},
      requestAnimationFrame: () => 1, cancelAnimationFrame: () => {},
      innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
      addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; },
      document: {
        documentElement: makeMockEl("html", "html"),
        body,
        title: "Ralo",
        hidden: false,
        visibilityState: "visible",
        activeElement: null,
        getElementById: (id) => els.get(id) || null,
        querySelector: (sel) => body.querySelector(sel),
        querySelectorAll: () => [],
        createElement: (tag) => makeMockEl("", tag),
        createElementNS: (_ns, tag) => makeMockEl("", tag),
        createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
        createDocumentFragment: () => makeMockEl("", "#fragment"),
        addEventListener() {}, removeEventListener() {},
      },
      navigator: {
        mediaDevices: {
          enumerateDevices: async () => [],
          getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }),
        },
        clipboard: { writeText: async () => {} },
      },
      localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
      sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
      location: { origin: "https://ha.example.com", href: "https://ha.example.com/", search: "", pathname: "/", protocol: "https:", host: "ha.example.com" },
      __zIng: mode === "worklet" ? "/api/hassio_ingress/tok12345" : "",
      isSecureContext: true,
      history: { replaceState() {}, pushState() {} },
      Notification: { permission: "denied" },
      AudioContext: MockAudioContext, webkitAudioContext: MockAudioContext,
      EventSource: class { constructor(u) { this.url = u; } addEventListener() {} close() {} },
      MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
      ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
      IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
      Audio: class { play() { return Promise.resolve(); } pause() {} },
      Blob: class { constructor(p, o) { this.parts = p; this.type = o?.type || ""; } },
      FormData: class { append() {} },
      matchMedia: () => ({ matches: false, addEventListener() {} }),
      performance: { now: () => 1000 },
      open: () => null, close: () => {}, confirm: () => true, alert: () => {}, prompt: () => "",
      fetch: fetchImpl,
    };
    if (mode !== "no-worklet") sandbox.AudioWorkletNode = MockWorkletNode;
    sandbox.window = sandbox;
    sandbox.self = sandbox;
    sandbox.globalThis = sandbox;
    let hook = null;
    sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
    vm.createContext(sandbox);
    vm.runInContext(fs.readFileSync(SSE_PATH, "utf8"), sandbox);
    vm.runInContext(fs.readFileSync(APP_PATH, "utf8"), sandbox);

    return { hook, addedModules, createdWorklets, createdScriptProcs, postedAudio, gainValues, setActiveCall: (c) => { activeCall = c; hook.S.calls.active = c; } };
  }

  it("app.js uses AudioWorkletNode with __zIng prefix + GainNode(0) when supported and falls back to ScriptProcessorNode otherwise", async () => {
    const aw = runAppMicTest("worklet");
    await flushMicrotasks(40);
    aw.setActiveCall({ call_id: "mic-1", thread_id: "u1", peer: "A", type: "user", status: "answered", answered_at: 100 });
    aw.hook.renderCallCard();
    await aw.hook.startBrowserMic();
    assert.deepEqual(aw.addedModules, ["/api/hassio_ingress/tok12345/ui/mic-worklet.js"]);
    assert.equal(aw.createdWorklets.length, 1);
    assert.equal(aw.createdWorklets[0].name, "ralo-mic-processor");
    assert.equal(aw.createdScriptProcs.length, 0);
    assert.equal(aw.gainValues.length, 1);
    assert.equal(aw.gainValues[0].gain.value, 0, "worklet sink GainNode must be muted (0)");

    const pcm = new Int16Array(640).fill(1234);
    aw.createdWorklets[0].port.onmessage({ data: pcm.buffer });
    await flushMicrotasks();
    assert.equal(aw.postedAudio.length, 1);
    assert.equal(aw.postedAudio[0].body.byteLength, 1280);
    aw.hook.stopBrowserMic();

    // Missing AudioWorklet -> ScriptProcessorNode fallback
    const noAw = runAppMicTest("no-worklet");
    await flushMicrotasks(40);
    noAw.setActiveCall({ call_id: "mic-2", thread_id: "u1", peer: "A", type: "user", status: "answered", answered_at: 100 });
    noAw.hook.renderCallCard();
    await noAw.hook.startBrowserMic();
    assert.equal(noAw.createdWorklets.length, 0);
    assert.equal(noAw.createdScriptProcs.length, 1);
    noAw.hook.stopBrowserMic();

    // Rejected addModule -> ScriptProcessorNode fallback
    const rejAw = runAppMicTest("reject-worklet");
    await flushMicrotasks(40);
    rejAw.setActiveCall({ call_id: "mic-3", thread_id: "u1", peer: "A", type: "user", status: "answered", answered_at: 100 });
    rejAw.hook.renderCallCard();
    await rejAw.hook.startBrowserMic();
    assert.equal(rejAw.addedModules.length, 1);
    assert.equal(rejAw.createdWorklets.length, 0);
    assert.equal(rejAw.createdScriptProcs.length, 1);
    rejAw.hook.stopBrowserMic();
  });
});

describe("lowlat.js clock drift compensation (static/zalo/lowlat.js)", () => {
  it("keeps rate 1.0 in deadband [0.035, 0.085], speeds up on high lead, slows down on low lead, and clamps [0.96, 1.04]", () => {
    assert.equal(LowLat.LEAD, 0.06);
    assert.equal(LowLat.driftRate(0.035), 1.0);
    assert.equal(LowLat.driftRate(0.06), 1.0);
    assert.equal(LowLat.driftRate(0.085), 1.0);

    const high = LowLat.driftRate(0.14);
    assert.ok(high > 1.0 && high < 1.04, `expected smooth > 1.0, got ${high}`);
    assert.equal(LowLat.driftRate(0.5), 1.04);

    const low = LowLat.driftRate(0.01);
    assert.ok(low < 1.0 && low > 0.96, `expected smooth < 1.0, got ${low}`);
    assert.equal(LowLat.driftRate(-0.5), 0.96);
  });

  it("schedulePcm updates avgLead, rate, node.playbackRate.value, out.next, underruns, and dropped", () => {
    const nodes = [];
    const ctx = {
      currentTime: 10.0,
      destination: {},
      createBuffer(channels, frames, rate) {
        const chans = Array.from({ length: channels }, () => new Float32Array(frames));
        return { duration: frames / rate, getChannelData: (c) => chans[c] };
      },
      createBufferSource() {
        const n = { buffer: null, playbackRate: { value: 1 }, startedAt: 0, connect() {}, start(t) { this.startedAt = t; } };
        nodes.push(n);
        return n;
      },
    };
    const out = { ctx, next: 0, scheduled: 0, stopped: false, avgLead: LowLat.LEAD, rate: 1.0, underruns: 0, dropped: 0 };
    const info = { channels: 1, rate: 16000, dataAt: 44 };
    const pcm60ms = new Uint8Array(960 * 2); // 60ms @ 16kHz

    // Initial start: not counted as underrun, rate === 1.0
    LowLat.schedulePcm(out, pcm60ms, info);
    assert.equal(out.scheduled, 1);
    assert.equal(out.underruns, 0);
    assert.equal(out.dropped, 0);
    assert.equal(out.rate, 1.0);
    assert.equal(nodes[0].playbackRate.value, 1.0);
    assert.ok(Math.abs(out.next - 10.12) < 1e-6);

    // High queue lead (> 0.085) -> rate > 1.0, next advances by duration / rate
    out.next = 10.25;
    out.avgLead = 0.25;
    LowLat.schedulePcm(out, pcm60ms, info);
    assert.ok(out.rate > 1.0, `expected out.rate > 1.0, got ${out.rate}`);
    assert.equal(nodes[1].playbackRate.value, out.rate);
    assert.ok(Math.abs(out.next - (10.25 + 0.06 / out.rate)) < 1e-6);

    // Queue exceeds MAX_QUEUE (0.35) -> dropped++
    out.next = 10.5;
    LowLat.schedulePcm(out, pcm60ms, info);
    assert.equal(out.dropped, 1);
    assert.equal(out.scheduled, 2);

    // Queue underrun after scheduling -> underruns++
    out.next = 10.005;
    LowLat.schedulePcm(out, pcm60ms, info);
    assert.equal(out.underruns, 1);
    assert.equal(out.scheduled, 3);
  });
});
