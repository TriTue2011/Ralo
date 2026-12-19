"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const LOWLAT_PATH = path.join(ROOT, "static/zalo/lowlat.js");
const MIC_WORKLET_PATH = path.join(ROOT, "static/zalo/mic-worklet.js");
const ERRORS_PATH = path.join(ROOT, "static/zalo/errors.js");
const SSE_PATH = path.join(ROOT, "static/zalo/sse.js");
const APP_PATH = path.join(ROOT, "static/zalo/app.js");

const LowLat = require(LOWLAT_PATH);
const MicWorklet = require(MIC_WORKLET_PATH);

const plain = (v) => JSON.parse(JSON.stringify(v));

function flushMicrotasks(n = 30) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function makeFakeTimers() {
  let nowMs = 10000;
  let nextId = 1;
  const timers = new Map();
  const setTimeoutFn = (fn, ms = 0) => {
    const delay = Math.max(0, Number(ms) || 0);
    const id = nextId++;
    timers.set(id, { id, fn, at: nowMs + delay, interval: 0, canceled: false });
    return id;
  };
  const clearTimeoutFn = (id) => {
    const t = timers.get(id);
    if (t) {
      t.canceled = true;
      timers.delete(id);
    }
  };
  const setIntervalFn = (fn, ms = 0) => {
    const delay = Math.max(1, Number(ms) || 1);
    const id = nextId++;
    timers.set(id, { id, fn, at: nowMs + delay, interval: delay, canceled: false });
    return id;
  };
  const clearIntervalFn = (id) => clearTimeoutFn(id);

  function advanceBy(ms) {
    const target = nowMs + Math.max(0, Number(ms) || 0);
    let guard = 0;
    while (guard++ < 500) {
      let due = null;
      for (const t of timers.values()) {
        if (!t.canceled && t.at <= target && (!due || t.at < due.at || (t.at === due.at && t.id < due.id))) {
          due = t;
        }
      }
      if (!due) break;
      nowMs = due.at;
      if (due.interval > 0) {
        due.at = nowMs + due.interval;
      } else {
        timers.delete(due.id);
      }
      if (!due.canceled) due.fn();
    }
    nowMs = target;
  }

  return {
    get now() { return nowMs; },
    setNow(v) { nowMs = Number(v); },
    setTimeout: setTimeoutFn,
    clearTimeout: clearTimeoutFn,
    setInterval: setIntervalFn,
    clearInterval: clearIntervalFn,
    advanceBy,
    pendingCount() { return timers.size; },
    timers,
  };
}

function createFakeAudioCtx(initialTime = 0) {
  const scheduledSources = [];
  const ctx = {
    currentTime: initialTime,
    sampleRate: 16000,
    state: "running",
    destination: { kind: "dest" },
    createBuffer(channels, frames, rate) {
      const chData = Array.from({ length: channels }, () => new Float32Array(frames));
      return {
        numberOfChannels: channels,
        length: frames,
        sampleRate: rate,
        duration: frames / rate,
        getChannelData(ch) { return chData[ch]; },
      };
    },
    createBufferSource() {
      const src = {
        buffer: null,
        playbackRate: { value: 1.0 },
        connectedTo: null,
        startedAt: null,
        connect(dest) { this.connectedTo = dest; },
        disconnect() {},
        start(when) {
          this.startedAt = when;
          scheduledSources.push(this);
        },
      };
      return src;
    },
    resume() { return Promise.resolve(); },
    close() { return Promise.resolve(); },
  };
  return { ctx, scheduledSources };
}

function makePcmBytes(samples) {
  const buf = new ArrayBuffer(samples.length * 2);
  const view = new DataView(buf);
  for (let i = 0; i < samples.length; i++) {
    const v = Math.max(-32768, Math.min(32767, Math.round(samples[i])));
    view.setInt16(i * 2, v, true);
  }
  return new Uint8Array(buf);
}

function makePcmChunk(frames, fn) {
  const samples = new Int16Array(frames);
  for (let i = 0; i < frames; i++) samples[i] = fn(i, frames);
  return makePcmBytes(samples);
}

function makeWavHeader(channels = 1, rate = 16000) {
  const h = new Uint8Array(44);
  const v = new DataView(h.buffer);
  h[0] = 0x52; h[1] = 0x49; h[2] = 0x46; h[3] = 0x46; // "RIFF"
  h[8] = 0x57; h[9] = 0x41; h[10] = 0x56; h[11] = 0x45; // "WAVE"
  h[12] = 0x66; h[13] = 0x6d; h[14] = 0x74; h[15] = 0x20; // "fmt "
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, channels, true);
  v.setUint32(24, rate, true);
  v.setUint32(28, rate * channels * 2, true);
  v.setUint16(32, channels * 2, true);
  v.setUint16(34, 16, true);
  h[36] = 0x64; h[37] = 0x61; h[38] = 0x74; h[39] = 0x61; // "data"
  return h;
}

function getHeaderCaseInsensitive(headers, name) {
  if (!headers) return undefined;
  const target = String(name).toLowerCase();
  if (typeof headers.get === "function") return headers.get(name) ?? headers.get(target) ?? undefined;
  for (const [k, v] of Object.entries(headers)) {
    if (String(k).toLowerCase() === target) return v;
  }
  return undefined;
}

let nextClientSeq = 0;

function makeLowLatOut(ctx) {
  return {
    ctx,
    next: 0,
    scheduled: 0,
    stopped: false,
    avgLead: LowLat.LEAD,
    rate: 1.0,
    underruns: 0,
    dropped: 0,
    targetLead: LowLat.LEAD,
    stableChunks: 0,
    silenceMs: 0,
    plcMs: 0,
    plcStreak: 0,
    plcActive: false,
    hasVoice: false,
    lastTail: null,
  };
}

function createMockDom() {
  const elements = new Map();
  const makeEl = (id, tag = "div", depth = 0) => {
    let text = "";
    let html = "";
    const attrs = Object.create(null);
    const classSet = new Set();
    const syncSelectValue = (sel) => {
      if (sel.tagName !== "SELECT") return;
      const opts = sel.children.filter((c) => c && c.tagName === "OPTION");
      if (!opts.length) return;
      const chosen = opts.find((o) => o.selected);
      sel.value = chosen ? String(chosen.value) : String(opts[0].value);
    };
    const el = {
      id,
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
      src: "",
      href: "",
      type: "",
      placeholder: "",
      get className() { return [...classSet].join(" "); },
      set className(v) {
        classSet.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classSet.add(c);
      },
      classList: {
        add(...xs) { xs.forEach((x) => x && classSet.add(x)); },
        remove(...xs) { xs.forEach((x) => classSet.delete(x)); },
        toggle(x, f) {
          if (f === undefined) {
            if (classSet.has(x)) classSet.delete(x);
            else classSet.add(x);
          } else if (f) classSet.add(x);
          else classSet.delete(x);
          return classSet.has(x);
        },
        contains(x) { return classSet.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const event = Object.assign({ target: this, currentTarget: this, preventDefault() {}, stopPropagation() {} }, ev);
        for (const fn of [...(this.listeners[event.type] || [])]) fn.call(this, event);
        return event;
      },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const ch of c.children) {
            if (ch && typeof ch === "object") { ch.parentNode = this; ch.parentElement = this; }
          }
          this.children.push(...c.children);
          c.children = [];
        } else {
          if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
          this.children.push(c);
        }
        this.firstChild = this.children[0] || null;
        if (this.tagName === "SELECT") syncSelectValue(this);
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
      replaceWith() {},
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
      click() {
        if (this.tagName === "INPUT" && this.type === "checkbox") {
          this.checked = !this.checked;
          for (const fn of this.listeners.change || []) fn({ currentTarget: this, target: this, preventDefault() {} });
        }
        for (const fn of this.listeners.click || []) fn({ currentTarget: this, target: this, preventDefault() {} });
      },
      scrollIntoView() {},
      setAttribute(k, v) {
        const sv = v === true ? "" : String(v);
        attrs[k] = sv;
        if (k === "id") this.id = sv;
        else if (k === "class") this.className = sv;
        else if (k === "type") this.type = sv;
        else if (k === "value") this.value = sv;
        else if (k === "placeholder") this.placeholder = sv;
        else if (k === "src") this.src = sv;
        else if (k === "href") this.href = sv;
        else if (k === "checked") this.checked = v !== false && v !== null;
        else if (k === "disabled") this.disabled = v !== false && v !== null;
        else if (k === "hidden") this.hidden = v !== false && v !== null;
        else if (k === "selected") this.selected = v !== false && v !== null;
        else if (k === "open") this.open = v !== false && v !== null;
        else this[k] = v;
      },
      getAttribute(k) { return k in attrs ? attrs[k] : (k in this ? this[k] ?? null : null); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "src") this.src = "";
        else if (k === "hidden") this.hidden = false;
        else if (k === "disabled") this.disabled = false;
        else if (k === "checked") this.checked = false;
        else delete this[k];
      },
      closest() { return null; },
      querySelector(sel) { return findOne(this, sel) || null; },
      querySelectorAll(sel) { return findAll(this, sel); },
      getElementsByTagName(t) { return findAll(this, t); },
      get textContent() { return text; },
      set textContent(v) {
        text = String(v ?? "");
        this.children = text ? [{ nodeType: 3, textContent: text }] : [];
      },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
      get innerText() { return text; },
      set innerText(v) { text = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };
    return el;
  };
  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    const s = String(sel || "").trim();
    if (s.startsWith("#")) return node.id === s.slice(1);
    if (s.startsWith(".")) return !!(node.classList && node.classList.contains(s.slice(1)));
    return String(node.tagName || "").toLowerCase() === s.toLowerCase();
  };
  const findAll = (root, sel, out = []) => {
    const parts = String(sel || "").trim().split(/\s+/).filter(Boolean);
    if (!parts.length) return out;
    const matchDesc = (node, idx) => {
      for (const c of node?.children || []) {
        if (matchesSelector(c, parts[idx])) {
          if (idx === parts.length - 1) out.push(c);
          else matchDesc(c, idx + 1);
        }
        matchDesc(c, idx);
      }
    };
    matchDesc(root, 0);
    return out;
  };
  const findOne = (root, sel) => findAll(root, sel)[0] || null;
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };
  const body = makeEl("body", "body");
  // Pre-attach elements app.js queries at startup so boot runs cleanly.
  const callcard = makeEl("callcard", "div");
  callcard.hidden = true;
  elements.set("callcard", callcard);
  body.appendChild(callcard);

  const paneChat = makeEl("pane-chat", "div");
  const paneChatHead = makeEl("", "div");
  paneChatHead.className = "head";
  paneChat.appendChild(paneChatHead);
  elements.set("pane-chat", paneChat);
  body.appendChild(paneChat);

  const paneSettings = makeEl("pane-settings", "div");
  const paneSettingsHeadName = makeEl("", "div");
  paneSettingsHeadName.className = "head-name";
  paneSettings.appendChild(paneSettingsHeadName);
  elements.set("pane-settings", paneSettings);
  body.appendChild(paneSettings);

  const mainpane = makeEl("mainpane", "div");
  const composer = makeEl("composer", "div");
  const cinput = makeEl("", "div");
  cinput.className = "cinput";
  composer.appendChild(cinput);
  mainpane.appendChild(composer);
  elements.set("mainpane", mainpane);
  elements.set("composer", composer);
  body.appendChild(mainpane);

  const qOuter = makeEl("", "div");
  const qInner = makeEl("", "div");
  const qEl = makeEl("q", "input");
  qInner.appendChild(qEl);
  qOuter.appendChild(qInner);
  elements.set("q", qEl);
  body.appendChild(qOuter);

  const document = {
    getElementById: (id) => findOne(body, "#" + String(id)) || getEl(String(id)),
    querySelector: (sel) => findOne(body, sel) || makeEl("", "div"),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
    body,
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document, findAll, findOne };
}

function walk(node, visit) {
  if (!node || typeof node !== "object") return;
  visit(node);
  for (const c of node.children || []) walk(c, visit);
}

function findNode(root, pred) {
  let found = null;
  walk(root, (n) => {
    if (!found && pred(n)) found = n;
  });
  return found;
}

function findNodes(root, pred) {
  const out = [];
  walk(root, (n) => {
    if (pred(n)) out.push(n);
  });
  return out;
}

function collectText(node) {
  if (!node) return "";
  if (typeof node === "string") return node;
  if (node.nodeType === 3) return node.textContent || "";
  return [node.textContent || "", ...(node.children || []).map(collectText)].filter(Boolean).join(" ");
}

function loadApp(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  const timers = opts.timers || makeFakeTimers();
  const storage = new Map(Object.entries(opts.initialStorage || {}));
  const fetchCalls = [];
  const traceCalls = [];
  const gumCalls = [];
  const audioCtxConfigs = [];
  const workletNodes = [];
  const createdTracks = [];
  const lowLatCalls = [];
  const androidCalls = [];

  class FakeDate extends Date {
    static now() { return timers.now; }
  }

  class FakeAudioContext {
    constructor(cfg) {
      audioCtxConfigs.push(cfg);
      this.sampleRate = 48000;
      this.state = "running";
      this.currentTime = 0;
      this.destination = { kind: "dest" };
      this.onstatechange = null;
      if (opts.withWorklet !== false) {
        this.audioWorklet = {
          addModule: async () => {},
        };
      }
    }
    resume() { return Promise.resolve(); }
    close() { return Promise.resolve(); }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createGain() { return { gain: { value: 1 }, connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
  }

  class FakeWorkletNode {
    constructor(ctx, name, nodeOpts) {
      this.ctx = ctx;
      this.name = name;
      this.options = nodeOpts;
      this.postedMessages = [];
      this.port = {
        onmessage: null,
        postMessage: (msg) => { this.postedMessages.push(msg); },
      };
      this.connected = [];
      workletNodes.push(this);
    }
    connect(dest) { this.connected.push(dest); }
    disconnect() {}
  }

  function createTrack() {
    const listeners = {};
    const track = {
      kind: "audio",
      muted: false,
      stopped: false,
      stop() { this.stopped = true; },
      addEventListener(type, fn) { (listeners[type] = listeners[type] || []).push(fn); },
      removeEventListener(type, fn) { listeners[type] = (listeners[type] || []).filter((f) => f !== fn); },
      emit(type) {
        if (type === "mute") this.muted = true;
        if (type === "unmute") this.muted = false;
        for (const fn of [...(listeners[type] || [])]) fn({ type, target: track });
      },
      listenerCount(type) { return (listeners[type] || []).length; },
    };
    createdTracks.push(track);
    return track;
  }

  class FakeAudio {
    constructor() { this.src = ""; }
    setSinkId() { return Promise.resolve(); }
    play() { return Promise.resolve(); }
    pause() {}
    removeAttribute() {}
    load() {}
  }

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    close() {}
  }

  const defaultFetch = async (url, init) => {
    const u = String(url);
    const method = (init && init.method) || "GET";
    const body = init && init.body;
    fetchCalls.push({ url: u, method, body, headers: init && init.headers });
    const base = u.split("?")[0];
    if (base === "/api/call/client_trace") {
      try { traceCalls.push(JSON.parse(body)); } catch (_) { traceCalls.push(body); }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    if (opts.fetchHandler) {
      const handled = await opts.fetchHandler(u, base, init);
      if (handled !== undefined) return handled;
    }
    if (base === "/api/app/status") {
      return { ok: true, status: 200, json: async () => (opts.appStatus || { logged_in: true }) };
    }
    if (base === "/api/status") {
      return { ok: true, status: 200, json: async () => (opts.status || { login: true, uid: "1001", client: "pc" }) };
    }
    if (base === "/api/desktop/devices") {
      return { ok: true, status: 200, json: async () => (opts.desktopDevices || []) };
    }
    if (base === "/api/settings/ha_devices") {
      return { ok: true, status: 200, json: async () => ({ devices: { mic: [], speaker: [], camera: [] } }) };
    }
    if (base === "/api/settings/devices") {
      if (method === "POST") {
        return { ok: true, status: 200, json: async () => ({ ok: true }) };
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({
          client: "pc",
          active: "pc",
          devices: Object.assign({ video: {} }, opts.initialDevices || {}),
        }),
      };
    }
    if (base === "/api/contacts") {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          friends: { rows: opts.friends || [] },
          groups: { rows: opts.groups || [] },
        }),
      };
    }
    if (base === "/api/calls") {
      return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    }
    if (base === "/api/call/media") {
      return { ok: true, status: 200, json: async () => ({ ok: true, mic: false, speaker: false, video: false, gain: { mic: 100, speaker: 100 } }) };
    }
    if (base.startsWith("/api/call/audio/in/")) {
      if (opts.audioInHandler) return opts.audioInHandler(u, init);
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  const sandbox = {
    console,
    Math,
    Date: FakeDate,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    Promise,
    Error,
    TypeError,
    RegExp,
    Number,
    String,
    Boolean,
    Int16Array,
    Float32Array,
    Uint8Array,
    ArrayBuffer,
    DataView,
    URLSearchParams,
    Intl,
    encodeURIComponent,
    decodeURIComponent,
    isNaN,
    isFinite,
    parseInt,
    parseFloat,
    setTimeout: timers.setTimeout,
    clearTimeout: timers.clearTimeout,
    setInterval: timers.setInterval,
    clearInterval: timers.clearInterval,
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: true,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    document,
    navigator: {
      userAgent: opts.userAgent || "Mozilla/5.0",
      mediaDevices: {
        enumerateDevices: async () => (opts.devices || []),
        getUserMedia: async (constraints) => {
          gumCalls.push(constraints);
          if (opts.getUserMedia) {
            const custom = await opts.getUserMedia(constraints, gumCalls.length, createTrack);
            if (custom !== undefined) return custom;
          }
          const track = createTrack();
          return {
            getTracks: () => [track],
            getAudioTracks: () => [track],
          };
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
    location: { origin: "https://ralo.example.com", href: "https://ralo.example.com/", search: "", pathname: "/", protocol: "https:", host: "ralo.example.com" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "https://ralo.example.com"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    Audio: FakeAudio,
    Blob: class { constructor(parts, o) { this.parts = parts; this.type = o?.type || ""; } },
    FormData: class { constructor() { this.items = []; } append(k, v) { this.items.push([k, v]); } },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => timers.now },
    crypto: { randomUUID: () => `test-client-${++nextClientSeq}` },
    open: () => null,
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    fetch: (...args) => defaultFetch(...args),
  };

  if (opts.withWorklet !== false) {
    sandbox.AudioWorkletNode = FakeWorkletNode;
  }

  if (opts.withRaloAndroid !== false) {
    sandbox.RaloAndroid = {
      setCallActive(active, isVideo) {
        androidCalls.push({ active, isVideo });
      },
    };
  }

  if (opts.lowLat !== false) {
    sandbox.LowLat = {
      supported: () => true,
      getStats: (out) => (opts.lowLatStats ? opts.lowLatStats(out) : LowLat.getStats(out)),
      output: (url, hooks) => {
        const entry = { url, hooks, stopped: false, out: makeLowLatOut(createFakeAudioCtx(0).ctx) };
        lowLatCalls.push(entry);
        return {
          out: entry.out,
          ctx: entry.out.ctx,
          resume() { return Promise.resolve(); },
          stop() { entry.stopped = true; entry.out.stopped = true; },
        };
      },
    };
  }

  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(ERRORS_PATH, "utf8"), sandbox);
  vm.runInContext(fs.readFileSync(SSE_PATH, "utf8"), sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(fs.readFileSync(APP_PATH, "utf8"), sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to be called");

  return {
    hook,
    sandbox,
    document,
    elements,
    getEl,
    timers,
    fetchCalls,
    traceCalls,
    gumCalls,
    audioCtxConfigs,
    workletNodes,
    createdTracks,
    lowLatCalls,
    androidCalls,
  };
}

// =================================================================================================
// 1. Adaptive speaker jitter buffer (static/zalo/lowlat.js)
// =================================================================================================
describe("1. Adaptive speaker jitter buffer (static/zalo/lowlat.js)", () => {
  it("exports expected jitter-buffer constants", () => {
    assert.equal(LowLat.LEAD, 0.06);
    assert.equal(LowLat.MIN_TARGET, 0.06);
    assert.equal(LowLat.MAX_TARGET, 0.12);
    assert.equal(LowLat.MAX_QUEUE, 0.35);
  });

  it("grows targetLead step-by-step on repeated underruns and caps strictly at MAX_TARGET (0.12s)", () => {
    const { ctx } = createFakeAudioCtx(0);
    const out = makeLowLatOut(ctx);
    const info = { channels: 1, rate: 16000 };
    const chunk20ms = makePcmChunk(320, () => 4000); // 0.02s

    // Initial packet primes out.next = 0.06 -> schedules 0.02s -> out.next = 0.08
    LowLat.schedulePcm(out, chunk20ms, info);
    assert.equal(out.underruns, 0);
    assert.equal(out.targetLead, 0.06);

    const expectedTargets = [0.08, 0.10, 0.12, 0.12, 0.12];
    for (let i = 0; i < expectedTargets.length; i++) {
      // Jump time past out.next so rawLead < 0 -> underrun with measurable silenceMs
      ctx.currentTime = out.next + 0.03;
      LowLat.schedulePcm(out, chunk20ms, info);
      assert.equal(out.underruns, i + 1);
      assert.equal(out.targetLead, expectedTargets[i], `step ${i} targetLead`);
      assert.ok(out.silenceMs > 0, "silenceMs must increase on underrun");
    }

    assert.equal(out.targetLead, LowLat.MAX_TARGET);
    assert.ok(out.silenceMs >= 150, `expected accumulated silenceMs >= 150, got ${out.silenceMs}`);
  });

  it("decays targetLead smoothly back down to MIN_TARGET (0.06s) over sustained stable arrivals and never drops below 0.06", () => {
    const { ctx } = createFakeAudioCtx(0);
    const out = makeLowLatOut(ctx);
    const info = { channels: 1, rate: 16000 };
    const chunk20ms = makePcmChunk(320, () => 2000);

    // Prime and induce underruns to raise targetLead to 0.12
    LowLat.schedulePcm(out, chunk20ms, info);
    for (let i = 0; i < 4; i++) {
      ctx.currentTime = out.next + 0.05;
      LowLat.schedulePcm(out, chunk20ms, info);
    }
    assert.equal(out.targetLead, 0.12);
    const underrunsBefore = out.underruns;

    // Feed 2500 stable chunks keeping queue lead right around targetLead (inside [0.02, MAX_QUEUE])
    // 12 decay steps * 150 chunks/step = 1800 chunks to go from 0.12 down to 0.06 (step = 0.005)
    for (let i = 0; i < 2500; i++) {
      ctx.currentTime = Math.max(0, out.next - out.targetLead);
      LowLat.schedulePcm(out, chunk20ms, info);
      assert.ok(out.targetLead >= LowLat.MIN_TARGET, `targetLead dropped below MIN_TARGET: ${out.targetLead}`);
      assert.ok(out.targetLead <= LowLat.MAX_TARGET, `targetLead exceeded MAX_TARGET: ${out.targetLead}`);
    }

    assert.equal(out.underruns, underrunsBefore, "no extra underruns during stable arrivals");
    assert.equal(out.targetLead, LowLat.MIN_TARGET, "targetLead should settle back at 0.06");
  });

  it("drops late/burst packets when queue exceeds MAX_QUEUE and keeps out.next - ctx.currentTime bounded", () => {
    const { ctx } = createFakeAudioCtx(0);
    const out = makeLowLatOut(ctx);
    const info = { channels: 1, rate: 16000 };
    const chunkDur = 0.04;
    const chunk40ms = makePcmChunk(640, () => 3000);

    // Burst 40 chunks at fixed currentTime = 0 (1.6 seconds of audio!)
    for (let i = 0; i < 40; i++) {
      LowLat.schedulePcm(out, chunk40ms, info);
      const queued = out.next - ctx.currentTime;
      assert.ok(queued <= LowLat.MAX_QUEUE + chunkDur + 1e-6, `queue overflowed: ${queued}`);
    }

    assert.ok(out.dropped > 0, "expected burst packets to be dropped");
    assert.ok(out.scheduled < 40, "expected fewer scheduled than arrived packets");
    assert.ok(out.next - ctx.currentTime <= LowLat.MAX_QUEUE + chunkDur + 1e-6);
  });

  it("synthesizePlc emits decaying 20ms reversed-tail frames up to 4 frames (80ms), respects silence, and schedulePcm resets/crossfades", () => {
    const { ctx, scheduledSources } = createFakeAudioCtx(0);
    const out = makeLowLatOut(ctx);
    const info = { channels: 1, rate: 16000 };

    // Before any audio -> false
    assert.equal(LowLat.synthesizePlc(out, info), false);

    // Feed silent chunk -> hasVoice is false -> PLC does not emit
    const silent = makePcmChunk(320, () => 0);
    LowLat.schedulePcm(out, silent, info);
    assert.equal(out.hasVoice, false);
    assert.equal(LowLat.synthesizePlc(out, info), false);
    assert.equal(out.plcMs, 0);

    // Feed voiced ramp chunk so reversing tail is clearly observable
    const voiced = makePcmChunk(320, (i) => Math.round((i + 1) * 50)); // 50 .. 16000
    ctx.currentTime = out.next - 0.03; // keep stable
    LowLat.schedulePcm(out, voiced, info);
    assert.equal(out.hasVoice, true);
    const tailExpectedLast = voiced.byteLength ? (320 * 50) / 32768 : 0;
    const sourcesBeforePlc = scheduledSources.length;

    // Emit up to 4 frames (80ms)
    for (let f = 0; f < 4; f++) {
      assert.equal(LowLat.synthesizePlc(out, info), true, `PLC frame ${f + 1} should emit`);
      assert.equal(out.plcStreak, f + 1);
      assert.equal(out.plcMs, (f + 1) * 20);
      assert.equal(out.plcActive, true);
    }

    // 5th PLC frame must be rejected (limit reached)
    assert.equal(LowLat.synthesizePlc(out, info), false);
    assert.equal(out.plcMs, 80);
    assert.equal(out.plcStreak, 4);

    // Inspect emitted PLC buffers: 20ms (320 samples), reversed tail, decaying gain 0.55^streak -> 0.55^(streak+1)
    const plcSrcs = scheduledSources.slice(sourcesBeforePlc);
    assert.equal(plcSrcs.length, 4);
    for (let f = 0; f < 4; f++) {
      const buf = plcSrcs[f].buffer;
      assert.equal(buf.length, 320);
      const data = buf.getChannelData(0);
      const g0 = Math.pow(0.55, f);
      assert.ok(Math.abs(data[0] - tailExpectedLast * g0) < 0.002, `frame ${f} reversed start sample mismatch`);
      assert.ok(Math.abs(data[319]) < Math.abs(data[0]), `frame ${f} must decay`);
    }

    // Subsequent schedulePcm resets plcStreak / plcActive and crossfades first 5ms (80 samples)
    const loud = makePcmChunk(320, () => 16384); // ~0.5
    LowLat.schedulePcm(out, loud, info);
    assert.equal(out.plcStreak, 0);
    assert.equal(out.plcActive, false);
    const recoveryBuf = scheduledSources.at(-1).buffer.getChannelData(0);
    assert.equal(recoveryBuf[0], 0, "fade-in must start at 0");
    assert.ok(recoveryBuf[40] > 0 && recoveryBuf[40] < recoveryBuf[79], "fade-in must ramp upward smoothly");
    assert.ok(Math.abs(recoveryBuf[100] - 0.5) < 0.001, "post-fade sample must reach full amplitude");
  });

  it("getStats returns all required numeric fields with accurate values", () => {
    const { ctx } = createFakeAudioCtx(0.1);
    const out = makeLowLatOut(ctx);
    const info = { channels: 1, rate: 16000 };
    LowLat.schedulePcm(out, makePcmChunk(320, () => 5000), info);
    LowLat.synthesizePlc(out, info);

    const stats = LowLat.getStats(out);
    assert.deepEqual(
      Object.keys(stats).sort(),
      ["bufMs", "dropped", "plcMs", "rateMilli", "scheduled", "silenceMs", "targetMs", "underruns"]
    );
    for (const [k, v] of Object.entries(stats)) {
      assert.equal(typeof v, "number", `${k} must be a number`);
      assert.ok(Number.isFinite(v), `${k} must be finite`);
    }
    assert.equal(stats.targetMs, 60);
    assert.equal(stats.plcMs, 20);
    assert.equal(stats.scheduled, 1);
    assert.ok(stats.bufMs > 0);
    assert.ok(stats.rateMilli >= 960 && stats.rateMilli <= 1040);
  });

  it("direct schedulePcm with 1s PCM bounds queue to MAX_QUEUE and drops excess slices", () => {
    const { ctx } = createFakeAudioCtx(0);
    const out = makeLowLatOut(ctx);
    const oneSecPcm = makePcmChunk(16000, () => 2500);

    LowLat.schedulePcm(out, oneSecPcm, { channels: 1, rate: 16000 });
    assert.ok(out.next - ctx.currentTime <= LowLat.MAX_QUEUE + 1e-6, `expected queue <= MAX_QUEUE, got ${out.next - ctx.currentTime}`);
    assert.ok(out.dropped > 0, "expected excess slices from 1s PCM burst to be dropped");
  });

  it("LowLat.output bounds queue to MAX_QUEUE when a single read delivers WAV header plus 1s PCM", async () => {
    const llTimers = makeFakeTimers();
    const { ctx } = createFakeAudioCtx(0);
    const wavHeader = makeWavHeader(1, 16000);
    const oneSecPcm = makePcmChunk(16000, () => 2500);
    const payload = new Uint8Array(wavHeader.length + oneSecPcm.length);
    payload.set(wavHeader, 0);
    payload.set(oneSecPcm, wavHeader.length);
    assert.equal(payload.length, 44 + 32000);

    let readCount = 0;
    const origWindow = globalThis.window;
    const origFetch = globalThis.fetch;
    const origReadableStream = globalThis.ReadableStream;
    const origSetInterval = globalThis.setInterval;
    const origClearInterval = globalThis.clearInterval;
    try {
      globalThis.window = { AudioContext: function () { return ctx; } };
      globalThis.ReadableStream = function () {};
      globalThis.setInterval = llTimers.setInterval;
      globalThis.clearInterval = llTimers.clearInterval;
      globalThis.fetch = async () => ({
        ok: true,
        status: 200,
        body: {
          getReader: () => ({
            read: async () => (readCount++ === 0 ? { value: payload, done: false } : { value: undefined, done: true }),
          }),
        },
      });

      const handle = LowLat.output("/api/call/audio/out/tok-burst", {});
      await flushMicrotasks();
      assert.ok(handle.out.next - handle.ctx.currentTime <= LowLat.MAX_QUEUE + 1e-6, `expected queue <= MAX_QUEUE, got ${handle.out.next - handle.ctx.currentTime}`);
      assert.ok(handle.out.dropped > 0, "expected dropped > 0 for single-read WAV+1s PCM");
      handle.stop();
    } finally {
      globalThis.window = origWindow;
      globalThis.fetch = origFetch;
      globalThis.ReadableStream = origReadableStream;
      globalThis.setInterval = origSetInterval;
      globalThis.clearInterval = origClearInterval;
    }
  });

  it("silenceMs equals actual gaps between consecutive scheduled buffer intervals across underrun, PLC, and recovery", () => {
    const { ctx, scheduledSources } = createFakeAudioCtx(0);
    const out = makeLowLatOut(ctx);
    const info = { channels: 1, rate: 16000 };
    const chunk20ms = makePcmChunk(320, () => 4000);

    // Chunk 1 primes at t=0 -> starts at 0.06, ends at 0.08
    LowLat.schedulePcm(out, chunk20ms, info);
    assert.equal(out.next, 0.08);
    assert.equal(out.silenceMs, 0);

    // Jump 40ms past out.next -> chunk 2 raises targetLead 0.06 -> 0.08 and starts at 0.12 + 0.08 = 0.20
    ctx.currentTime = 0.12;
    LowLat.schedulePcm(out, chunk20ms, info);
    assert.equal(out.targetLead, 0.08);
    assert.equal(out.silenceMs, 120);

    // Trigger PLC gap after chunk 2 ends (0.22): jump to 0.25 -> PLC starts at 0.254, ends at 0.274 (+34ms gap)
    ctx.currentTime = 0.25;
    assert.equal(LowLat.synthesizePlc(out, info), true);

    // Recovery chunk after PLC: jump to 0.30 -> targetLead 0.08 -> 0.10, starts at 0.40 (+126ms gap)
    ctx.currentTime = 0.30;
    LowLat.schedulePcm(out, chunk20ms, info);

    let actualGapMs = 0;
    for (let i = 1; i < scheduledSources.length; i++) {
      const prev = scheduledSources[i - 1];
      const curr = scheduledSources[i];
      const prevRate = (prev.playbackRate && prev.playbackRate.value) || 1;
      const prevEnd = prev.startedAt + prev.buffer.duration / prevRate;
      const gap = curr.startedAt - prevEnd;
      if (gap > 0) actualGapMs += Math.round(gap * 1000);
    }
    assert.equal(out.silenceMs, actualGapMs, `silenceMs (${out.silenceMs}) must equal actual scheduled gaps (${actualGapMs})`);
    assert.equal(actualGapMs, 280);
  });
});

// =================================================================================================
// 2. Mic capture (static/zalo/mic-worklet.js + static/zalo/app.js)
// =================================================================================================
describe("2. Mic capture (mic-worklet.js + app.js)", () => {
  it("mic-worklet exports MIC_CHUNK_20MS=320 (640B) and MIC_CHUNK_40MS=640 (1280B) and transitions mid-stream without losing samples", () => {
    assert.equal(MicWorklet.MIC_CHUNK_20MS, 320);
    assert.equal(MicWorklet.MIC_CHUNK_40MS, 640);

    // 16kHz input (1:1 step) makes verifying exact sample continuity trivial
    const state = { chunkSamples: MicWorklet.MIC_CHUNK_20MS };
    const makeRamp = (start, count) => {
      const arr = new Float32Array(count);
      for (let i = 0; i < count; i++) arr[i] = (start + i) / 2000;
      return arr;
    };

    const collected = [];
    // Push 500 samples @ chunk=320 -> emits 1x320 (640B), buffers 180
    const c1 = MicWorklet.resampleTo16kInt16(makeRamp(0, 500), 16000, state);
    assert.equal(c1.length, 1);
    assert.equal(c1[0].length, 320);
    assert.equal(c1[0].byteLength, 640);
    for (const c of c1) collected.push(...c);

    // Switch mid-stream 320 -> 640; push 600 samples (total buffered: 180+600=780) -> emits 1x640 (1280B), buffers 140
    state.chunkSamples = MicWorklet.MIC_CHUNK_40MS;
    const c2 = MicWorklet.resampleTo16kInt16(makeRamp(500, 600), 16000, state);
    assert.equal(c2.length, 1);
    assert.equal(c2[0].length, 640);
    assert.equal(c2[0].byteLength, 1280);
    for (const c of c2) collected.push(...c);

    // Switch mid-stream 640 -> 320; push 500 samples (total buffered: 140+500=640) -> emits 2x320 (640B each), buffers 0
    state.chunkSamples = MicWorklet.MIC_CHUNK_20MS;
    const c3 = MicWorklet.resampleTo16kInt16(makeRamp(1100, 500), 16000, state);
    assert.equal(c3.length, 2);
    assert.equal(c3[0].length, 320);
    assert.equal(c3[1].length, 320);
    for (const c of c3) collected.push(...c);

    assert.equal(collected.length, 1600, "zero samples lost across 320->640->320 switches");
    for (let i = 0; i < collected.length; i++) {
      const expected = Math.floor((i / 2000) * 0x7fff);
      assert.ok(Math.abs(collected[i] - expected) <= 1, `sample ${i} mismatch: got ${collected[i]}, expected ${expected}`);
    }

    // Switching 640 -> 320 when buffer already holds >= 320 samples flushes immediately without loss
    const sFlush = { chunkSamples: MicWorklet.MIC_CHUNK_40MS };
    assert.equal(MicWorklet.resampleTo16kInt16(makeRamp(0, 400), 16000, sFlush).length, 0);
    sFlush.chunkSamples = MicWorklet.MIC_CHUNK_20MS;
    const flushed = MicWorklet.resampleTo16kInt16(new Float32Array(0), 16000, sFlush);
    assert.equal(flushed.length, 1);
    assert.equal(flushed[0].length, 320);
    assert.equal(sFlush.bufLen, 80);
  });

  it("RaloMicProcessor dynamically switches chunk size via port.onmessage", () => {
    let RegisteredCls = null;
    const awSandbox = {
      Float32Array, Int16Array, Math, Number,
      sampleRate: 48000,
      AudioWorkletProcessor: class {
        constructor() {
          this.port = {
            onmessage: null,
            posted: [],
            postMessage(d, t) { this.posted.push({ d, t }); },
          };
        }
      },
      registerProcessor(_name, cls) { RegisteredCls = cls; },
    };
    vm.createContext(awSandbox);
    vm.runInContext(fs.readFileSync(MIC_WORKLET_PATH, "utf8"), awSandbox);
    assert.ok(RegisteredCls, "RaloMicProcessor must register");

    const proc = new RegisteredCls({ processorOptions: { chunkSamples: 320 } });
    // 960 samples @48kHz = 320 samples @16kHz = 20ms (640B)
    assert.equal(proc.process([[new Float32Array(960).fill(0.25)]]), true);
    assert.equal(proc.port.posted.length, 1);
    assert.equal(proc.port.posted[0].d.byteLength, 640);

    // Switch dynamically to 40ms (640 samples = 1280B)
    proc.port.onmessage({ data: { chunkSamples: 640 } });
    // Invalid message should be ignored
    proc.port.onmessage({ data: { chunkSamples: 999 } });

    assert.equal(proc.process([[new Float32Array(960).fill(0.25)]]), true);
    assert.equal(proc.port.posted.length, 1, "not yet a full 40ms chunk");
    assert.equal(proc.process([[new Float32Array(960).fill(0.25)]]), true);
    assert.equal(proc.port.posted.length, 2);
    assert.equal(proc.port.posted[1].d.byteLength, 1280);
  });

  it("startBrowserMic uses exact audio constraints, latencyHint interactive, and 320-sample worklet", async () => {
    const env = loadApp();
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "c-mic-1", status: "answered", answered_at: 100 };
    env.hook.S.cm.id = "c-mic-1";

    await env.hook.startBrowserMic();
    assert.deepEqual(plain(env.gumCalls), [{
      audio: {
        channelCount: 1,
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
      },
    }]);
    assert.deepEqual(plain(env.audioCtxConfigs), [{ latencyHint: "interactive" }]);
    assert.equal(env.workletNodes.length, 1);
    assert.equal(env.workletNodes[0].name, "ralo-mic-processor");
    assert.deepEqual(plain(env.workletNodes[0].options), { processorOptions: { chunkSamples: 320 } });
  });

  it("track 'ended' triggers automatic recovery and sends mic_track_ended + mic_recovered traces", async () => {
    const timers = makeFakeTimers();
    const env = loadApp({ timers });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "c-end-1", status: "answered", answered_at: 100 };
    env.hook.S.cm.id = "c-end-1";

    await env.hook.startBrowserMic();
    assert.equal(env.createdTracks.length, 1);

    // Simulate OS killing mic track
    env.createdTracks[0].emit("ended");
    assert.equal(env.traceCalls.some((t) => t.kind === "audio" && t.audio_stage === "mic_track_ended"), true);
    assert.equal(env.gumCalls.length, 1, "recovery must wait for backoff delay");

    // Advance past first recovery delay (300ms)
    timers.advanceBy(350);
    await flushMicrotasks();

    assert.equal(env.gumCalls.length, 2, "expected automatic getUserMedia retry");
    assert.equal(env.traceCalls.some((t) => t.kind === "audio" && t.audio_stage === "mic_recovered"), true);
  });

  it("track 'mute' > 1500ms triggers recovery, while 'unmute' before 1500ms cancels recovery timer", async () => {
    // Case A: unmute before 1500ms cancels recovery
    const timersCancel = makeFakeTimers();
    const envCancel = loadApp({ timers: timersCancel });
    await flushMicrotasks();
    envCancel.hook.S.calls.active = { call_id: "c-mute-cancel", status: "answered", answered_at: 100 };
    envCancel.hook.S.cm.id = "c-mute-cancel";
    await envCancel.hook.startBrowserMic();

    envCancel.createdTracks[0].emit("mute");
    timersCancel.advanceBy(1000);
    envCancel.createdTracks[0].emit("unmute");
    timersCancel.advanceBy(2000);
    await flushMicrotasks();

    assert.equal(envCancel.gumCalls.length, 1, "unmute < 1500ms must cancel recovery");
    assert.equal(envCancel.traceCalls.some((t) => t.audio_stage === "mic_track_muted"), true);
    assert.equal(envCancel.traceCalls.some((t) => t.audio_stage === "mic_track_unmuted"), true);

    // Case B: mute lasting > 1500ms triggers recovery
    const timersRec = makeFakeTimers();
    const envRec = loadApp({ timers: timersRec });
    await flushMicrotasks();
    envRec.hook.S.calls.active = { call_id: "c-mute-rec", status: "answered", answered_at: 100 };
    envRec.hook.S.cm.id = "c-mute-rec";
    await envRec.hook.startBrowserMic();

    envRec.createdTracks[0].emit("mute");
    timersRec.advanceBy(1500);
    assert.equal(envRec.gumCalls.length, 1, "at 1500ms recovery is scheduled with 300ms backoff");
    timersRec.advanceBy(350);
    await flushMicrotasks();

    assert.equal(envRec.gumCalls.length, 2, "mute > 1500ms must recover mic");
    assert.equal(envRec.traceCalls.some((t) => t.audio_stage === "mic_recovered"), true);
  });

  it("adaptively switches 20ms -> 40ms on high RTT (>60ms) and sends chunkSamples:640 + mic_chunk_switch trace", async () => {
    const timers = makeFakeTimers();
    const env = loadApp({
      timers,
      audioInHandler: async () => {
        // Simulate 90ms network RTT
        timers.advanceBy(90);
        return { ok: true, status: 200, json: async () => ({ ok: true }) };
      },
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "c-rtt-1", status: "answered", answered_at: 100 };
    env.hook.S.cm.id = "c-rtt-1";
    await env.hook.startBrowserMic();

    const wn = env.workletNodes[0];
    wn.port.onmessage({ data: new ArrayBuffer(640) });
    await flushMicrotasks();

    assert.deepEqual(plain(wn.postedMessages), [{ chunkSamples: 640 }]);
    const sw = env.traceCalls.find((t) => t.kind === "audio" && t.audio_stage === "mic_chunk_switch");
    assert.ok(sw, "expected mic_chunk_switch trace");
    assert.equal(sw.mic_chunk_ms, 40);
    assert.equal(sw.detail, "20to40");
  });

  it("adaptively switches 20ms -> 40ms on local queue drops (>=3) even when RTT is low", async () => {
    const timers = makeFakeTimers();
    const pendingResolvers = [];
    const env = loadApp({
      timers,
      audioInHandler: () => new Promise((resolve) => {
        pendingResolvers.push(() => resolve({ ok: true, status: 200, json: async () => ({ ok: true }) }));
      }),
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "c-drop-1", status: "answered", answered_at: 100 };
    env.hook.S.cm.id = "c-drop-1";
    await env.hook.startBrowserMic();

    const wn = env.workletNodes[0];
    // 1st chunk goes inflight; next 4 overwrite queued slot => 3 local drops (recentDrops === 3)
    for (let i = 0; i < 5; i++) wn.port.onmessage({ data: new ArrayBuffer(640) });

    // Resolve inflight + queued chunk with tiny RTT (10ms)
    timers.advanceBy(10);
    pendingResolvers.shift()();
    await flushMicrotasks();
    if (pendingResolvers.length) {
      timers.advanceBy(10);
      pendingResolvers.shift()();
      await flushMicrotasks();
    }

    assert.deepEqual(plain(wn.postedMessages), [{ chunkSamples: 640 }]);
    const sw = env.traceCalls.find((t) => t.kind === "audio" && t.audio_stage === "mic_chunk_switch");
    assert.ok(sw, "expected mic_chunk_switch trace on drops");
    assert.equal(sw.mic_chunk_ms, 40);
    assert.ok(sw.mic_dropped_local >= 3);
  });
});

// =================================================================================================
// 3. Speaker auto-reconnect & Android bridge (static/zalo/app.js)
// =================================================================================================
describe("3. Speaker auto-reconnect & Android bridge (app.js)", () => {
  it("renderCallCard calls window.RaloAndroid.setCallActive(true, isVideo) on answer and (false, false) on end", async () => {
    const env = loadApp();
    await flushMicrotasks();

    // Voice call answered
    env.hook.S.calls.active = { call_id: "a1", thread_id: "u1", peer: "An", type: "voice", status: "answered", answered_at: 100 };
    env.hook.renderCallCard();
    env.hook.renderCallCard(); // repeated render must not duplicate
    assert.deepEqual(env.androidCalls, [{ active: true, isVideo: false }]);

    // Call ends
    env.hook.S.calls.active = null;
    env.hook.renderCallCard();
    assert.deepEqual(env.androidCalls, [
      { active: true, isVideo: false },
      { active: false, isVideo: false },
    ]);

    // Video call answered
    env.hook.S.calls.active = { call_id: "a2", thread_id: "u2", peer: "Binh", type: "video", status: "answered", answered_at: 200 };
    env.hook.renderCallCard();
    assert.deepEqual(env.androidCalls.at(-1), { active: true, isVideo: true });
  });

  it("reportAudioTrace posts kind:'audio' with speaker and mic metrics to /api/call/client_trace", async () => {
    const env = loadApp({
      lowLatStats: () => ({
        bufMs: 72,
        targetMs: 80,
        underruns: 2,
        silenceMs: 45,
        plcMs: 40,
        dropped: 1,
        rateMilli: 1012,
        scheduled: 99,
      }),
    });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "tr-1", status: "answered", answered_at: 100, media: { audio_token: "tok-tr" } };
    env.hook.S.cm.id = "tr-1";
    env.hook.startListen();
    env.hook.reportAudioTrace("tr-1", { audio_stage: "periodic", detail: "test-check" });

    assert.ok(env.traceCalls.length >= 1);
    const p = env.traceCalls.at(-1);
    assert.equal(p.kind, "audio");
    assert.equal(p.call_id, "tr-1");
    assert.equal(p.audio_stage, "periodic");
    assert.equal(p.detail, "test-check");
    assert.equal(p.spk_buf_ms, 72);
    assert.equal(p.spk_target_ms, 80);
    assert.equal(p.spk_underruns, 2);
    assert.equal(p.spk_silence_ms, 45);
    assert.equal(p.spk_plc_ms, 40);
    assert.equal(p.spk_dropped_late, 1);
    assert.equal(p.spk_rate_milli, 1012);
    assert.equal(typeof p.mic_chunk_ms, "number");
    assert.equal(typeof p.mic_chunks_sent, "number");
    assert.equal(typeof p.mic_dropped_local, "number");
    assert.equal(typeof p.mic_recoveries, "number");
    assert.equal(typeof p.mic_rtt_ms, "number");
  });

  it("speaker auto-reconnects on stream end (up to 3 times) and emits spk_reconnected trace", async () => {
    const timers = makeFakeTimers();
    const env = loadApp({ timers });
    await flushMicrotasks();
    env.hook.S.calls.active = { call_id: "spk-1", status: "answered", answered_at: 100, media: { audio_token: "tok-1" } };
    env.hook.S.cm.id = "spk-1";

    env.hook.startListen();
    assert.equal(env.lowLatCalls.length, 1);

    // Trigger 3 consecutive stream ends -> 3 reconnects (total 4 starts)
    for (let i = 0; i < 3; i++) {
      env.lowLatCalls[i].hooks.onEnd();
      timers.advanceBy(550);
      assert.equal(env.lowLatCalls.length, i + 2, `reconnect attempt ${i + 1}`);
    }
    assert.equal(env.traceCalls.filter((t) => t.audio_stage === "spk_reconnected").length, 3);

    // 4th end exceeds limit (3) -> no further reconnect
    env.lowLatCalls[3].hooks.onEnd();
    timers.advanceBy(1000);
    assert.equal(env.lowLatCalls.length, 4);
  });
});

// =================================================================================================
// 4. Auto-answer WebUI & auto-attach (static/zalo/app.js)
// =================================================================================================
describe("4. Auto-answer WebUI & auto-attach (app.js)", () => {
  it("setCalls renders auto-answer controls with contact-only picker (no manual ID input), filters friends, manages chips, and persists allowlist", async () => {
    const env = loadApp({
      friends: [
        { id: "f1", name: "Nguyen Van A" },
        { id: "f2", name: "Tran Thi B" },
        { id: "f3", name: "Le Van C" },
      ],
    });
    await flushMicrotasks();

    const ui = await env.hook.setCalls();
    env.document.body.appendChild(ui);

    const chk = findNode(ui, (n) => n.id === "dev-auto-answer");
    const delay = findNode(ui, (n) => n.id === "dev-auto-answer-delay");
    const scope = findNode(ui, (n) => n.id === "dev-auto-answer-scope");
    const search = findNode(ui, (n) => n.id === "dev-aa-search");
    assert.ok(chk && delay && scope && search);
    assert.equal(chk.checked, false, "default auto_answer must be unchecked");
    assert.equal(delay.value, "2", "default delay must be 2");
    assert.equal(scope.value, "all", "default scope must be 'all'");
    assert.ok(collectText(ui).includes("Cuộc gọi nhóm không tự nghe máy"), "expected group-call unsupported note");

    // Ensure scope has exact options all / contacts / selected
    const optValues = scope.children.filter((c) => c.tagName === "OPTION").map((c) => c.value);
    assert.deepEqual(optValues, ["all", "contacts", "selected"]);

    // Inside #set-auto-answer there must be NO manual ID text input (only #dev-aa-search)
    const aaSec = findNode(ui, (n) => n.id === "set-auto-answer");
    assert.ok(aaSec);
    const textInputs = findNodes(aaSec, (n) => n.tagName === "INPUT" && (n.type === "text" || !n.type));
    assert.deepEqual(textInputs.map((n) => n.id), ["dev-aa-search"]);

    // Select scope='selected' -> triggers GET /api/contacts and shows picker
    scope.value = "selected";
    scope.dispatchEvent({ type: "change" });
    await flushMicrotasks();
    assert.equal(env.fetchCalls.some((c) => c.url.startsWith("/api/contacts")), true);

    const pickerList = findNode(aaSec, (n) => n.classList && n.classList.contains("aa-picker-list"));
    assert.equal(findNodes(pickerList, (n) => n.tagName === "LABEL").length, 3);

    // Filter with #dev-aa-search
    search.value = "tran";
    search.dispatchEvent({ type: "input" });
    const filteredRows = findNodes(pickerList, (n) => n.tagName === "LABEL");
    assert.equal(filteredRows.length, 1);
    assert.ok(collectText(filteredRows[0]).includes("Tran Thi B"));

    // Check Tran Thi B -> chip added
    const cbB = findNode(filteredRows[0], (n) => n.tagName === "INPUT" && n.type === "checkbox");
    cbB.click();
    const chipsEl = findNode(aaSec, (n) => n.classList && n.classList.contains("aa-chips"));
    assert.ok(collectText(chipsEl).includes("Tran Thi B"));

    // Clear filter and also check Nguyen Van A
    search.value = "";
    search.dispatchEvent({ type: "input" });
    const rowA = findNodes(pickerList, (n) => n.tagName === "LABEL").find((l) => collectText(l).includes("Nguyen Van A"));
    findNode(rowA, (n) => n.tagName === "INPUT" && n.type === "checkbox").click();

    // Enable auto-answer, adjust delay, save
    chk.checked = true;
    delay.value = "5";
    const saveBtn = findNodes(ui, (n) => n.tagName === "BUTTON").find((b) => collectText(b).includes("Lưu cài đặt cuộc gọi"));
    assert.ok(saveBtn);
    saveBtn.click();
    await flushMicrotasks();

    const saveCall = env.fetchCalls.find((c) => c.url.split("?")[0] === "/api/settings/devices" && c.method === "POST");
    assert.ok(saveCall, "expected POST /api/settings/devices");
    const savedBody = JSON.parse(saveCall.body);
    assert.equal(savedBody.auto_answer, true);
    assert.equal(savedBody.auto_answer_delay, 5);
    assert.equal(savedBody.auto_answer_scope, "selected");
    assert.deepEqual(savedBody.auto_answer_allowlist.sort(), ["f1", "f2"]);

    // Verify chip remove button updates allowlist
    const rmBtn = findNodes(chipsEl, (n) => n.classList && n.classList.contains("aa-chip-rm"))[0];
    rmBtn.click();
    saveBtn.click();
    await flushMicrotasks();
    const saveCall2 = env.fetchCalls.filter((c) => c.url.split("?")[0] === "/api/settings/devices" && c.method === "POST").at(-1);
    assert.equal(JSON.parse(saveCall2.body).auto_answer_allowlist.length, 1);
  });

  it("setMacCallDevices renders auto-answer section and saves without URL fields or HA automation text", async () => {
    const env = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      friends: [{ id: "m1", name: "Pham Minh D" }],
      initialDevices: { auto_mic: false, auto_answer: false, auto_answer_delay: 3, auto_answer_scope: "selected", auto_answer_allowlist: ["m1"] },
    });
    await flushMicrotasks();

    const ui = await env.hook.setMacCallDevices();
    env.document.body.appendChild(ui);
    await flushMicrotasks();

    const text = collectText(ui);
    assert.equal(findNode(ui, (n) => n.id === "dev-mic-url"), null);
    assert.equal(findNode(ui, (n) => n.id === "dev-speaker-url"), null);
    assert.equal(findNode(ui, (n) => n.id === "dev-camera-url"), null);
    assert.equal(text.includes("Theo automation Home Assistant"), false);

    const chk = findNode(ui, (n) => n.id === "dev-auto-answer");
    const delay = findNode(ui, (n) => n.id === "dev-auto-answer-delay");
    const scope = findNode(ui, (n) => n.id === "dev-auto-answer-scope");
    assert.ok(chk && delay && scope);
    assert.equal(delay.value, "3");
    assert.equal(scope.value, "selected");

    chk.checked = true;
    const saveBtn = findNodes(ui, (n) => n.tagName === "BUTTON").find((b) => collectText(b).includes("Lưu tự nghe máy"));
    assert.ok(saveBtn);
    saveBtn.click();
    await flushMicrotasks();

    const saveCall = env.fetchCalls.find((c) => c.url.split("?")[0] === "/api/settings/devices" && c.method === "POST");
    assert.ok(saveCall, "expected POST /api/settings/devices from setMacCallDevices");
    const body = JSON.parse(saveCall.body);
    assert.equal(body.auto_answer, true);
    assert.equal(body.auto_answer_delay, 3);
    assert.equal(body.auto_answer_scope, "selected");
    assert.deepEqual(body.auto_answer_allowlist, ["m1"]);
    assert.equal("auto_mic" in body, false);

    // Also verify saving when initialDevices.auto_mic === true omits auto_mic from POST body
    const envTrue = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      friends: [{ id: "m1", name: "Pham Minh D" }],
      initialDevices: { auto_mic: true, auto_answer: false, auto_answer_delay: 3, auto_answer_scope: "selected", auto_answer_allowlist: ["m1"] },
    });
    await flushMicrotasks();
    const uiTrue = await envTrue.hook.setMacCallDevices();
    envTrue.document.body.appendChild(uiTrue);
    await flushMicrotasks();
    const saveBtnTrue = findNodes(uiTrue, (n) => n.tagName === "BUTTON").find((b) => collectText(b).includes("Lưu tự nghe máy"));
    assert.ok(saveBtnTrue);
    saveBtnTrue.click();
    await flushMicrotasks();
    const saveCallTrue = envTrue.fetchCalls.find((c) => c.url.split("?")[0] === "/api/settings/devices" && c.method === "POST");
    assert.ok(saveCallTrue, "expected POST /api/settings/devices when auto_mic is true");
    assert.equal("auto_mic" in JSON.parse(saveCallTrue.body), false);
  });

  it("renderCallCard auto-attaches browser mic and speaker ONCE when call is auto_answered", async () => {
    const env = loadApp();
    await flushMicrotasks();

    env.hook.S.pendDev = null;
    env.hook.S.calls.active = {
      call_id: "aa-call-1",
      thread_id: "u1",
      peer: "Khach",
      type: "voice",
      status: "answered",
      answered_at: 100,
      media: { audio_token: "tok1" },
      diag: {
        auto_answered: true,
        auto_mic: true,
        auto_browser_mic: true,
        auto_browser_speaker: true,
      },
    };

    env.hook.renderCallCard();
    await flushMicrotasks();

    assert.equal(env.gumCalls.length, 1, "browser mic should auto-start once");
    assert.equal(env.lowLatCalls.length, 1, "browser speaker should auto-start once");
    assert.ok(env.lowLatCalls[0].url.includes("/api/call/audio/out/tok1"));

    // Subsequent renders must NOT re-attach mic or speaker
    env.hook.renderCallCard();
    env.hook.renderCallCard();
    await flushMicrotasks();
    assert.equal(env.gumCalls.length, 1);
    assert.equal(env.lowLatCalls.length, 1);
  });

  it("auto-answer attaches mic immediately and attaches speaker on a later render once media.audio_token arrives", async () => {
    const env = loadApp();
    await flushMicrotasks();

    env.hook.S.pendDev = null;
    env.hook.S.calls.active = {
      call_id: "aa-delayed-1",
      thread_id: "u1",
      peer: "Khach",
      type: "voice",
      status: "answered",
      answered_at: 100,
      media: {},
      diag: {
        auto_answered: true,
        auto_mic: true,
        auto_browser_mic: true,
        auto_browser_speaker: true,
      },
    };

    env.hook.renderCallCard();
    await flushMicrotasks();
    assert.equal(env.gumCalls.length, 1, "mic should attach immediately");
    assert.equal(env.lowLatCalls.length, 0, "speaker must wait for audio_token");

    // Token arrives on a later render
    env.hook.S.calls.active = Object.assign({}, env.hook.S.calls.active, {
      media: { audio_token: "tok-delayed" },
    });
    env.hook.renderCallCard();
    await flushMicrotasks();
    assert.equal(env.gumCalls.length, 1, "mic must not re-attach");
    assert.equal(env.lowLatCalls.length, 1, "speaker should attach once token arrives");
    assert.ok(env.lowLatCalls[0].url.includes("/api/call/audio/out/tok-delayed"));

    // Further renders do not duplicate either
    env.hook.renderCallCard();
    await flushMicrotasks();
    assert.equal(env.gumCalls.length, 1);
    assert.equal(env.lowLatCalls.length, 1);
  });

  it("final audio trace captures non-zero speaker stats before listenEl is nulled", async () => {
    const liveStats = {
      bufMs: 64,
      targetMs: 80,
      underruns: 3,
      silenceMs: 90,
      plcMs: 40,
      dropped: 2,
      rateMilli: 1015,
      scheduled: 120,
    };
    const env = loadApp({ lowLatStats: () => liveStats });
    await flushMicrotasks();

    env.hook.S.calls.active = {
      call_id: "final-spk-1",
      thread_id: "u1",
      peer: "Khach",
      type: "voice",
      status: "answered",
      answered_at: 100,
      media: { audio_token: "tok-final" },
    };
    env.hook.S.cm.id = "final-spk-1";
    env.hook.startListen();
    assert.equal(env.lowLatCalls.length, 1);

    // End the call via renderCallCard()
    env.hook.S.calls.active = null;
    env.hook.renderCallCard();

    const fin = env.traceCalls.find((t) => t.kind === "audio" && t.call_id === "final-spk-1" && t.audio_stage === "final");
    assert.ok(fin, "expected final audio trace");
    assert.equal(fin.spk_buf_ms, 64);
    assert.equal(fin.spk_target_ms, 80);
    assert.equal(fin.spk_underruns, 3);
    assert.equal(fin.spk_silence_ms, 90);
    assert.equal(fin.spk_plc_ms, 40);
    assert.equal(fin.spk_dropped_late, 2);
    assert.equal(fin.spk_rate_milli, 1015);
    assert.equal(env.lowLatCalls[0].stopped, true);
  });

  it("transient getMedia failure during recovery retries through MIC_RECOVER_DELAYS", async () => {
    const timers = makeFakeTimers();
    const attemptTimes = [];
    const activeCall = { call_id: "rec-retry-1", status: "answered", answered_at: 100 };
    const env = loadApp({
      timers,
      fetchHandler: (_u, base) => {
        if (base === "/api/calls") {
          return { ok: true, status: 200, json: async () => ({ calls: [activeCall], active: activeCall }) };
        }
      },
      getUserMedia: async (_constraints, callNum, createTrack) => {
        attemptTimes.push(timers.now);
        if (callNum === 1) {
          const track = createTrack();
          return { getTracks: () => [track], getAudioTracks: () => [track] };
        }
        const err = new Error("device busy");
        err.name = "NotReadableError";
        throw err;
      },
    });
    await flushMicrotasks();

    env.hook.S.calls.active = activeCall;
    env.hook.S.cm.id = "rec-retry-1";
    await env.hook.startBrowserMic();
    assert.equal(env.gumCalls.length, 1);

    const tEnded = timers.now;
    env.createdTracks[0].emit("ended");

    // Advance through all 5 backoff delays: 300, 800, 1500, 3000, 5000 (total 10600ms)
    const delays = [300, 800, 1500, 3000, 5000];
    let expectedElapsed = 0;
    for (let i = 0; i < delays.length; i++) {
      timers.advanceBy(delays[i]);
      await flushMicrotasks();
      expectedElapsed += delays[i];
      assert.equal(env.gumCalls.length, i + 2, `expected recovery attempt ${i + 1}`);
      assert.equal(attemptTimes[i + 1] - tEnded, expectedElapsed, `attempt ${i + 1} timing`);
    }

    const errTraces = env.traceCalls.filter((t) => t.kind === "audio" && t.audio_stage === "mic_recover_err");
    assert.equal(errTraces.length, 5, "expected 5 mic_recover_err traces");
    assert.ok(errTraces.every((t) => t.detail === "NotReadableError"));

    // Advancing further must not schedule a 6th recovery attempt
    timers.advanceBy(10000);
    await flushMicrotasks();
    assert.equal(env.gumCalls.length, 6, "must stop after exhausting MIC_RECOVER_DELAYS");
  });

  it("after 3 failed speaker reconnects, listenEl and S.cm.listen reset cleanly and LowLat clears plcTimer without invoking onError on onEnd throw", async () => {
    const timers = makeFakeTimers();
    const env = loadApp({ timers });
    await flushMicrotasks();

    env.hook.S.calls.active = {
      call_id: "spk-exhaust-1",
      status: "answered",
      answered_at: 100,
      media: { audio_token: "tok-ex" },
    };
    env.hook.S.cm.id = "spk-exhaust-1";
    env.hook.startListen();
    assert.equal(env.hook.S.cm.listen, true);

    for (let i = 0; i < 3; i++) {
      env.lowLatCalls[i].hooks.onEnd();
      timers.advanceBy(550);
    }
    assert.equal(env.lowLatCalls.length, 4);
    assert.equal(env.hook.S.cm.listen, true);

    // 4th end exhausts retries -> stops cleanly
    env.lowLatCalls[3].hooks.onEnd();
    assert.equal(env.lowLatCalls[3].stopped, true, "exhausted player must be stopped");
    assert.equal(env.hook.S.cm.listen, false, "S.cm.listen must reset to false");
    timers.advanceBy(2000);
    assert.equal(env.lowLatCalls.length, 4, "no further reconnect after exhaustion");

    // Verify real LowLat.output clears plcTimer on normal stream end and isolates onEnd errors from onError
    const llTimers = makeFakeTimers();
    let clearedIntervals = 0;
    let onEndCalled = 0;
    let onErrorCalled = 0;
    const origWindow = globalThis.window;
    const origFetch = globalThis.fetch;
    const origReadableStream = globalThis.ReadableStream;
    const origSetInterval = globalThis.setInterval;
    const origClearInterval = globalThis.clearInterval;
    const origRejListeners = process.listeners("unhandledRejection");
    const rejections = [];
    const onRej = (err) => rejections.push(err);
    process.removeAllListeners("unhandledRejection");
    process.on("unhandledRejection", onRej);
    try {
      globalThis.window = { AudioContext: function () { return createFakeAudioCtx(0).ctx; } };
      globalThis.ReadableStream = function () {};
      globalThis.setInterval = llTimers.setInterval;
      globalThis.clearInterval = (id) => { clearedIntervals++; llTimers.clearInterval(id); };
      globalThis.fetch = async () => ({
        ok: true,
        status: 200,
        body: {
          getReader: () => ({
            read: async () => ({ value: undefined, done: true }),
          }),
        },
      });

      const handle = LowLat.output("/api/call/audio/out/tok-plc", {
        onEnd: () => {
          onEndCalled++;
          throw new Error("boom in onEnd");
        },
        onError: () => {
          onErrorCalled++;
        },
      });
      await flushMicrotasks();
      await new Promise((r) => setImmediate(r));
      assert.equal(onEndCalled, 1, "onEnd must run once on stream completion");
      assert.equal(onErrorCalled, 0, "error thrown in onEnd must not trigger onError");
      assert.equal(rejections.length, 1, "onEnd error should surface outside fetch try/catch");
      assert.equal(rejections[0].message, "boom in onEnd");
      assert.equal(llTimers.pendingCount(), 0, "plcTimer must be cleared in finally");
      assert.ok(clearedIntervals >= 1, "clearInterval must have been called");
      handle.stop();
    } finally {
      process.removeListener("unhandledRejection", onRej);
      for (const fn of origRejListeners) process.on("unhandledRejection", fn);
      globalThis.window = origWindow;
      globalThis.fetch = origFetch;
      globalThis.ReadableStream = origReadableStream;
      globalThis.setInterval = origSetInterval;
      globalThis.clearInterval = origClearInterval;
    }
  });

  it("two clients sharing server mic-owner gate enforce auto non-takeover and manual takeover", async () => {
    let micOwner = null;
    const accepted = [];
    const rejected = [];
    const audioInHandler = async (_u, init) => {
      const client = getHeaderCaseInsensitive(init && init.headers, "X-Ralo-Mic-Client");
      const takeover = getHeaderCaseInsensitive(init && init.headers, "X-Ralo-Mic-Takeover");
      if (!micOwner || micOwner === client || takeover === "1") {
        micOwner = client;
        accepted.push({ client, takeover });
        return { ok: true, status: 200, json: async () => ({ ok: true }) };
      }
      rejected.push({ client, takeover });
      return { ok: false, status: 409, json: async () => ({ error: "mic_in_use" }) };
    };

    const phone = loadApp({ audioInHandler });
    const pc = loadApp({ audioInHandler });
    await flushMicrotasks();

    const makeCall = () => ({
      call_id: "mic-gate-1",
      thread_id: "u1",
      peer: "Khach",
      type: "voice",
      status: "answered",
      answered_at: 100,
      media: {},
      diag: {
        auto_answered: true,
        auto_mic: true,
        auto_browser_mic: true,
        auto_browser_speaker: false,
      },
    });

    phone.hook.S.pendDev = null;
    phone.hook.S.calls.active = makeCall();
    phone.hook.renderCallCard();

    pc.hook.S.pendDev = null;
    pc.hook.S.calls.active = makeCall();
    pc.hook.renderCallCard();
    await flushMicrotasks();

    assert.equal(phone.workletNodes.length, 1);
    assert.equal(pc.workletNodes.length, 1);

    const chunk = () => ({ data: new Int16Array(320).buffer });

    // Phone sends first auto chunk -> accepted (200), no takeover header
    phone.workletNodes[0].port.onmessage(chunk());
    await flushMicrotasks();
    assert.equal(accepted.length, 1);
    assert.ok(accepted[0].client, "phone must send X-Ralo-Mic-Client");
    assert.equal(accepted[0].takeover, undefined, "auto start must not send X-Ralo-Mic-Takeover");
    const phoneId = accepted[0].client;

    // PC sends auto chunk -> rejected (409 mic_in_use), yields cleanly
    const pcOldOnMessage = pc.workletNodes[0].port.onmessage;
    pcOldOnMessage(chunk());
    await flushMicrotasks();
    assert.equal(rejected.length, 1);
    assert.notEqual(rejected[0].client, phoneId, "clients must have distinct MIC_CLIENT_ID");
    assert.equal(rejected[0].takeover, undefined, "auto start must not send X-Ralo-Mic-Takeover");
    assert.equal(pc.hook.S.cm.bmic, false);
    assert.equal(pc.createdTracks[0].stopped, true);
    assert.equal(pc.traceCalls.some((t) => t.kind === "audio" && t.detail === "mic_in_use"), true);
    const pcId = rejected[0].client;

    // PC must stop sending further PCM while phone keeps streaming (200)
    const pcAudioPostsAfterYield = pc.fetchCalls.filter((c) => c.url.split("?")[0].startsWith("/api/call/audio/in/")).length;
    assert.equal(pc.workletNodes[0].port.onmessage, null);
    pcOldOnMessage(chunk());
    phone.workletNodes[0].port.onmessage(chunk());
    await flushMicrotasks();
    assert.equal(pc.fetchCalls.filter((c) => c.url.split("?")[0].startsWith("/api/call/audio/in/")).length, pcAudioPostsAfterYield);
    assert.equal(accepted.length, 2);
    assert.equal(phone.hook.S.cm.bmic, true);

    // Manual takeover by PC sends X-Ralo-Mic-Takeover: 1 and transfers ownership
    await pc.hook.startBrowserMic();
    assert.equal(pc.workletNodes.length, 2);
    pc.workletNodes[1].port.onmessage(chunk());
    await flushMicrotasks();
    assert.equal(accepted.length, 3);
    assert.equal(accepted[2].client, pcId);
    assert.equal(accepted[2].takeover, "1");
    assert.equal(micOwner, pcId);
    assert.equal(pc.hook.S.cm.bmic, true);

    // Next chunk from phone gets 409 mic_in_use -> phone yields
    phone.workletNodes[0].port.onmessage(chunk());
    await flushMicrotasks();
    assert.equal(rejected.length, 2);
    assert.equal(rejected[1].client, phoneId);
    assert.equal(phone.hook.S.cm.bmic, false);
    assert.equal(phone.createdTracks[0].stopped, true);
    assert.equal(phone.traceCalls.some((t) => t.kind === "audio" && t.detail === "mic_in_use"), true);
  });

  it("speaker transient onError reconnects with bounded retries and logs spk_reconnected", async () => {
    const timers = makeFakeTimers();
    const env = loadApp({ timers });
    await flushMicrotasks();

    env.hook.S.calls.active = {
      call_id: "spk-err-1",
      status: "answered",
      answered_at: 100,
      media: { audio_token: "tok-err" },
    };
    env.hook.S.cm.id = "spk-err-1";
    env.hook.startListen();
    assert.equal(env.hook.S.cm.listen, true);
    assert.equal(env.lowLatCalls.length, 1);

    for (let i = 0; i < 3; i++) {
      env.lowLatCalls[i].hooks.onError(new TypeError("network error"));
      assert.equal(env.lowLatCalls[i].stopped, true);
      assert.equal(env.lowLatCalls.length, i + 1, "reconnect must wait 500ms");
      timers.advanceBy(500);
      assert.equal(env.lowLatCalls.length, i + 2, `expected reconnect attempt ${i + 1}`);
      assert.equal(env.hook.S.cm.listen, true);
    }

    const reconTraces = env.traceCalls.filter((t) => t.kind === "audio" && t.audio_stage === "spk_reconnected");
    assert.equal(reconTraces.length, 3);
    assert.ok(reconTraces.every((t) => t.detail === "read_error"));

    // 4th transient error exhausts retries -> stops cleanly with no 5th reconnect
    env.lowLatCalls[3].hooks.onError(new TypeError("network error"));
    assert.equal(env.lowLatCalls[3].stopped, true);
    assert.equal(env.hook.S.cm.listen, false);
    timers.advanceBy(2000);
    assert.equal(env.lowLatCalls.length, 4);
  });

  it("speaker permanent HTTP 404 onError stops immediately without scheduling reconnect", async () => {
    const timers = makeFakeTimers();
    const env = loadApp({ timers });
    await flushMicrotasks();

    env.hook.S.calls.active = {
      call_id: "spk-404-1",
      status: "answered",
      answered_at: 100,
      media: { audio_token: "tok-404" },
    };
    env.hook.S.cm.id = "spk-404-1";
    env.hook.startListen();
    assert.equal(env.hook.S.cm.listen, true);

    env.lowLatCalls[0].hooks.onError(Object.assign(new Error("Luồng âm thanh lỗi 404"), { status: 404 }));
    assert.equal(env.lowLatCalls[0].stopped, true);
    assert.equal(env.hook.S.cm.listen, false);

    timers.advanceBy(2000);
    assert.equal(env.lowLatCalls.length, 1);
    assert.equal(env.traceCalls.some((t) => t.kind === "audio" && t.audio_stage === "spk_reconnected"), false);
  });

  it("final audio trace omits spk_* fields when listenEl is null while keeping mic_* fields", async () => {
    const env = loadApp();
    await flushMicrotasks();

    env.hook.S.calls.active = {
      call_id: "mic-only-1",
      thread_id: "u1",
      peer: "Khach",
      type: "voice",
      status: "answered",
      answered_at: 100,
      media: {},
    };
    env.hook.S.cm.id = "mic-only-1";
    await env.hook.startBrowserMic();
    assert.equal(env.lowLatCalls.length, 0);

    env.workletNodes[0].port.onmessage({ data: new Int16Array(320).buffer });
    await flushMicrotasks();

    env.hook.stopBrowserMic();

    const fin = env.traceCalls.find((t) => t.kind === "audio" && t.call_id === "mic-only-1" && t.audio_stage === "final");
    assert.ok(fin, "expected final audio trace");
    for (const k of [
      "spk_buf_ms",
      "spk_target_ms",
      "spk_underruns",
      "spk_silence_ms",
      "spk_plc_ms",
      "spk_dropped_late",
      "spk_rate_milli",
    ]) {
      assert.equal(fin[k], undefined, `${k} must be undefined when listenEl is null`);
    }
    assert.equal(fin.mic_chunks_sent, 1);
    assert.equal(typeof fin.mic_chunk_ms, "number");
    assert.equal(typeof fin.mic_dropped_local, "number");
    assert.equal(typeof fin.mic_recoveries, "number");
    assert.equal(typeof fin.mic_rtt_ms, "number");
  });
});
