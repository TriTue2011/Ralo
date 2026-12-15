"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const APP_CSS_PATH = path.join(ROOT, "static/zalo/app.css");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");
const SSE_JS_PATH = path.join(ROOT, "static/zalo/sse.js");
const ERRORS_JS_PATH = path.join(ROOT, "static/zalo/errors.js");
const CALL_HTML_PATH = path.join(ROOT, "static/zalo/call.html");
const CALL_CSS_PATH = path.join(ROOT, "static/zalo/call.css");
const CALL_JS_PATH = path.join(ROOT, "static/zalo/call.js");

const flush = async (rounds = 14) => {
  for (let i = 0; i < rounds; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function makeDom() {
  const byId = new Map();
  const docListeners = new Map();

  function matchesCompound(el, comp) {
    if (!el || el.nodeType !== 1 || !comp) return false;
    let rest = comp.trim();
    if (!rest) return false;
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    while (rest.length > 0) {
      if (rest[0] === "#") {
        const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
        if (!m || el.id !== m[0]) return false;
        rest = rest.slice(1 + m[0].length);
      } else if (rest[0] === ".") {
        const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
        if (!m || !el.classList.contains(m[0])) return false;
        rest = rest.slice(1 + m[0].length);
      } else if (rest[0] === "[") {
        const closeIdx = rest.indexOf("]");
        if (closeIdx < 0) return false;
        const expr = rest.slice(1, closeIdx).trim();
        rest = rest.slice(closeIdx + 1);
        const eqIdx = expr.indexOf("=");
        if (eqIdx < 0) {
          if (!el.hasAttribute(expr)) return false;
        } else {
          const attrName = expr.slice(0, eqIdx).trim();
          let attrVal = expr.slice(eqIdx + 1).trim();
          if ((attrVal.startsWith('"') && attrVal.endsWith('"')) || (attrVal.startsWith("'") && attrVal.endsWith("'"))) {
            attrVal = attrVal.slice(1, -1);
          }
          if (el.getAttribute(attrName) !== attrVal) return false;
        }
      } else {
        return false;
      }
    }
    return true;
  }

  function findAll(root, sel, out = []) {
    for (const grp of String(sel || "").split(",").map((s) => s.trim()).filter(Boolean)) {
      const parts = grp.split(/\s+/).filter(Boolean);
      if (!parts.length) continue;
      if (parts.length > 1) {
        let cur = [root];
        for (const p of parts) {
          const next = [];
          for (const node of cur) findAll(node, p, next);
          cur = next;
        }
        for (const n of cur) if (!out.includes(n)) out.push(n);
      } else {
        for (const c of root?.children || []) {
          if (c && c.nodeType === 1) {
            if (matchesCompound(c, parts[0]) && !out.includes(c)) out.push(c);
            findAll(c, parts[0], out);
          }
        }
      }
    }
    return out;
  }

  function findOne(root, sel) {
    return findAll(root, sel)[0] || null;
  }

  function makeEl(id, tag = "div") {
    let text = "";
    const attrs = Object.create(null);
    const classSet = new Set();
    const datasetBacking = Object.create(null);
    const dataset = new Proxy(datasetBacking, {
      set(t, p, v) {
        t[p] = String(v);
        attrs["data-" + String(p).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())] = String(v);
        return true;
      },
      deleteProperty(t, p) {
        delete t[p];
        delete attrs["data-" + String(p).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())];
        return true;
      },
    });
    const style = {
      setProperty(k, v) { this[k] = String(v); },
      getPropertyValue(k) { return this[k] || ""; },
      removeProperty(k) { delete this[k]; },
    };
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style,
      dataset,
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
      srcObject: null,
      href: "",
      type: "",
      title: "",
      videoWidth: 640,
      videoHeight: 480,
      readyState: 4,
      onload: null,
      onerror: null,
      play: async () => {},
      getContext: (kind) => (kind === "2d" ? { drawImage() {} } : null),
      toBlob: (cb, mime) => cb(new Uint8Array([0xff, 0xd8, 0x11, 0xff, 0xd9])),
      get className() { return [...classSet].join(" "); },
      set className(v) {
        classSet.clear();
        for (const x of String(v || "").split(/\s+/).filter(Boolean)) classSet.add(x);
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
          for (const ch of c.children) { if (typeof ch === "object") { ch.parentNode = el; ch.parentElement = el; } }
          el.children.push(...c.children);
          c.children = [];
          el.firstChild = el.children[0] || null;
          return c;
        }
        if (typeof c === "object") { c.parentNode = el; c.parentElement = el; }
        el.children.push(c);
        el.firstChild = el.children[0] || null;
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (typeof c === "object") { c.parentNode = el; c.parentElement = el; }
        const idx = ref ? el.children.indexOf(ref) : 0;
        if (idx >= 0) el.children.splice(idx, 0, c);
        else el.children.push(c);
        el.firstChild = el.children[0] || null;
        return c;
      },
      prepend(...cs) {
        for (const c of cs.flat().reverse()) {
          if (c === null || c === undefined || c === false) continue;
          el.insertBefore(typeof c === "object" ? c : { nodeType: 3, textContent: String(c) }, el.firstChild);
        }
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c === null || c === undefined || c === false) continue;
          el.appendChild(typeof c === "object" ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      replaceChildren(...cs) {
        for (const ch of el.children) { if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; } }
        el.children = [];
        el.firstChild = null;
        el.append(...cs);
      },
      replaceWith(next) {
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) {
            next.parentNode = el.parentNode;
            next.parentElement = el.parentNode;
            el.parentNode.children.splice(idx, 1, next);
            el.parentNode.firstChild = el.parentNode.children[0] || null;
          }
          el.parentNode = null;
          el.parentElement = null;
        }
      },
      remove() {
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          el.parentNode.children = el.parentNode.children.filter((x) => x !== el);
          el.parentNode.firstChild = el.parentNode.children[0] || null;
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      removeChild(c) {
        el.children = el.children.filter((x) => x !== c);
        el.firstChild = el.children[0] || null;
        if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
        return c;
      },
      focus() {},
      blur() {},
      click() { el.dispatchEvent({ type: "click" }); },
      closest() { return null; },
      querySelector: (sel) => findOne(el, sel),
      querySelectorAll: (sel) => findAll(el, sel),
      setAttribute(k, v) {
        const s = String(v);
        if (k === "id") { el.id = s; byId.set(s, el); }
        else if (k === "class") el.className = s;
        else if (k === "src") el.src = s;
        else if (k === "value") el.value = s;
        else if (k === "checked") el.checked = true;
        attrs[k] = s;
      },
      getAttribute(k) { return k in attrs ? attrs[k] : (k === "data-ctrl" || k === "data-pick" ? attrs[k] : null); },
      hasAttribute(k) { return k in attrs; },
      removeAttribute(k) { delete attrs[k]; if (k === "src") el.src = ""; },
      get textContent() {
        if (el.children.length) return el.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
        return text;
      },
      set textContent(v) {
        const s = String(v ?? "");
        text = s;
        el.children = s ? [{ nodeType: 3, nodeValue: s, textContent: s }] : [];
        el.firstChild = el.children[0] || null;
      },
    };
    if (id) byId.set(id, el);
    return el;
  }

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const document = {
    documentElement,
    body,
    hidden: false,
    title: "",
    activeElement: body,
    getElementById: (id) => findOne(body, "#" + String(id)) || byId.get(String(id)) || null,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    addEventListener(t, fn) { (docListeners.get(t) || docListeners.set(t, []).get(t)).push(fn); },
    removeEventListener(t, fn) { if (docListeners.has(t)) docListeners.set(t, docListeners.get(t).filter((f) => f !== fn)); },
    dispatchEvent(ev) {
      const event = Object.assign({ target: body, preventDefault() {}, stopPropagation() {} }, ev);
      for (const fn of [...(docListeners.get(event.type) || [])]) fn.call(document, event);
      return event;
    },
  };

  return { body, documentElement, document, byId, makeEl, findOne, findAll };
}

function createBus() {
  const channels = new Map();
  class SharedBroadcastChannel {
    constructor(name) {
      this.name = name;
      this.onmessage = null;
      this.listeners = new Set();
      if (!channels.has(name)) channels.set(name, new Set());
      channels.get(name).add(this);
    }
    addEventListener(t, fn) { if (t === "message") this.listeners.add(fn); }
    removeEventListener(t, fn) { if (t === "message") this.listeners.delete(fn); }
    postMessage(data) {
      for (const peer of channels.get(this.name) || []) {
        if (peer === this) continue;
        const ev = { data };
        if (typeof peer.onmessage === "function") peer.onmessage(ev);
        for (const fn of peer.listeners) fn(ev);
      }
    }
    close() { channels.get(this.name)?.delete(this); }
  }
  return SharedBroadcastChannel;
}

function createSharedHarness(opts = {}) {
  const dom = makeDom();
  const storage = new Map(Object.entries(opts.storage || {}));
  const mainOrigin = opts.origin || "http://127.0.0.1:8080";
  const busByOrigin = new Map();
  const getBus = (originKey) => {
    const key = opts.isolatedBcByOrigin ? String(originKey || mainOrigin) : "__shared__";
    if (!busByOrigin.has(key)) busByOrigin.set(key, createBus());
    return busByOrigin.get(key);
  };
  const SharedBroadcastChannel = getBus(mainOrigin);
  const requests = [];
  const gumCalls = [];
  const stoppedTracks = [];
  const toastLog = [];
  const winListeners = new Map();
  const eventSources = [];
  let nextTimerId = 1;
  const timeouts = new Map();
  const intervals = new Map();
  let nowMs = opts.nowMs ?? 1000000;
  let activeCall = opts.activeCall || null;
  let callsList = opts.calls || [];
  let haDevices = opts.haDevices || {
    mic: [{ id: "ha-mic-1", name: "Mic phòng khách" }],
    speaker: [{ id: "ha-spk-1", name: "Loa phòng khách" }],
    camera: [{ id: "ha-cam-1", name: "Camera sân" }],
  };
  const browserDevices = opts.browserDevices || [
    { kind: "audioinput", deviceId: "bm-1", label: "Mic USB" },
    { kind: "audiooutput", deviceId: "bs-1", label: "Loa ngoài" },
    { kind: "videoinput", deviceId: "bc-1", label: "Webcam HD" },
    { kind: "videoinput", deviceId: "bc-2", label: "Webcam Phụ" },
  ];

  for (const id of [
    "app", "mainpane", "pane-chat", "msgs", "msg-in", "q", "list", "list-foot", "chips", "info",
    "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog",
    "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload",
    "chat-back", "me-btn", "qr", "qr-choose", "qr-scan", "qr-status", "qr-slot", "qr-again", "qr-back", "qr-switch",
    "stickers", "emoji", "callcard", "vidwin", "dot-chats", "dot-watch", "dot-calls", "toast", "chat-notice",
    "chat-av", "chat-name", "chat-sub", "selbar", "file-in", "img-in", "contacts-page", "contacts-title",
    "set-page", "pane-settings", "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub",
  ]) {
    const el = dom.makeEl(id);
    if (id === "callcard" || id === "vidwin") el.hidden = true;
    if (id === "pane-chat") {
      const head = dom.makeEl("", "div");
      head.className = "head";
      head.append(dom.makeEl("", "div"));
      el.append(head);
    }
    if (id === "pane-settings") {
      const hn = dom.makeEl("", "div");
      hn.className = "head-name";
      el.append(hn);
    }
    if (id === "mainpane") {
      const comp = dom.makeEl("composer", "div");
      const ci = dom.makeEl("", "div");
      ci.className = "cinput";
      comp.append(ci);
      el.append(comp);
    }
    dom.body.appendChild(el);
  }
  const qWrap = dom.makeEl("", "div");
  const qWrap2 = dom.makeEl("", "div");
  qWrap2.appendChild(dom.byId.get("q"));
  qWrap.appendChild(qWrap2);
  dom.body.appendChild(qWrap);

  const toastEl = dom.byId.get("toast");
  const origToast = Object.getOwnPropertyDescriptor(toastEl, "textContent");
  Object.defineProperty(toastEl, "textContent", {
    get() { return origToast.get.call(this); },
    set(v) { toastLog.push(String(v ?? "")); origToast.set.call(this, v); },
  });

  const serverState = { mic: false, speaker: false, video: false, gain: { mic: 100, speaker: 100 }, standbyCamera: opts.standbyCamera ?? null };
  let popups = [];

  class FakeDate extends Date {
    constructor(...args) { super(...(args.length ? args : [nowMs])); }
    static now() { return nowMs; }
  }
  class FakeAudioContext {
    constructor() { this.sampleRate = 16000; this.state = "running"; this.destination = {}; }
    async resume() {}
    async close() {}
    createGain() { return { connect() {}, gain: { value: 0 } }; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
    async setSinkId() {}
  }
  FakeAudioContext.prototype.setSinkId = async () => {};
  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; eventSources.push(this); }
    addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); }
    emit(t, d) { for (const fn of this.listeners[t] || []) fn({ data: JSON.stringify(d) }); }
    close() {}
  }

  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    let body = null;
    if (typeof init.body === "string") {
      try { body = JSON.parse(init.body); } catch { body = init.body; }
    } else if (init.body) {
      body = init.body;
    }
    requests.push({ who: "main", method: init.method || "GET", url: u, body });
    if (typeof opts.onFetch === "function") {
      const custom = await opts.onFetch(u, init, body, serverState);
      if (custom) return custom;
    }
    if (u.startsWith("/api/app/status")) {
      return { ok: true, status: 200, json: async () => ({ desktop: opts.desktop || "", logged_in: true, session_mode: opts.sessionMode || "mobile" }) };
    }
    if (u.startsWith("/api/status")) {
      return {
        ok: true,
        status: 200,
        json: async () => ({
          uid: opts.uid || "acc1",
          login: true,
          sync: "running",
          session_mode: opts.sessionMode || "mobile",
          client: opts.client || (opts.sessionMode === "pc" ? "web" : "mobile"),
        }),
      };
    }
    if (u.startsWith("/api/settings/ha_devices")) {
      return { ok: true, status: 200, json: async () => ({ ok: true, devices: haDevices }) };
    }
    if (u.startsWith("/api/calls")) {
      return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: callsList }) };
    }
    if (u.startsWith("/api/call/request")) {
      activeCall = {
        call_id: "9001",
        thread_id: body.callee_id,
        peer: body.peer_name || "Bot Thử",
        type: body.video ? "video" : "user",
        direction: "out",
        status: "sent",
        request_sent: true,
        started_at: nowMs / 1000,
        media: { settling: false, counters: { rtp_tx: 0, rtp_rx: 0, video_rx: 0 } },
      };
      return { ok: true, status: 200, json: async () => ({ ok: true, call_id: "9001", request_sent: true }) };
    }
    if (u.startsWith("/api/call/answer")) {
      if (activeCall) {
        activeCall.status = "answered";
        activeCall.answered_at = nowMs / 1000;
      }
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    if (u.startsWith("/api/call/reject") || u.startsWith("/api/call/end")) {
      activeCall = null;
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    if (u.startsWith("/api/call/media") || u.startsWith("/api/call/video")) {
      if (body && body.action === "start") {
        if (body.target === "mic") serverState.mic = true;
        if (body.target === "speaker") serverState.speaker = true;
        if (body.target === "video") serverState.video = true;
      } else if (body && body.action === "stop") {
        if (body.target === "mic") serverState.mic = false;
        if (body.target === "speaker") serverState.speaker = false;
        if (body.target === "video") serverState.video = false;
      } else if (body && body.action === "gain") {
        const cur = serverState.gain[body.target] ?? 100;
        const next = body.level !== undefined ? body.level : cur + (body.step || 0);
        serverState.gain[body.target] = Math.max(0, Math.min(300, next));
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({
          ok: true,
          mic: { alive: serverState.mic },
          speaker: { alive: serverState.speaker },
          video: { alive: serverState.video },
          gain: Object.assign({}, serverState.gain),
          ...(serverState.standbyCamera !== null ? { standby_camera: serverState.standbyCamera } : {}),
        }),
      };
    }
    if (u.startsWith("/api/call/upgrade_video")) {
      if (body && body.action === "accept" && activeCall) activeCall.type = "video";
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true, rows: [] }) };
  };

  const sandbox = {
    console, Math, Date: FakeDate, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp,
    Number, String, Boolean, URLSearchParams, Intl, encodeURIComponent, decodeURIComponent, isNaN, isFinite,
    parseInt, parseFloat, BroadcastChannel: SharedBroadcastChannel,
    Image: class { constructor() { this.src = ""; this.onload = null; this.onerror = null; } },
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timeouts.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearTimeout: (id) => {
      if (timeouts.has(id)) { timeouts.get(id).cleared = true; timeouts.delete(id); }
    },
    setInterval: (fn, ms = 0) => {
      const id = nextTimerId++;
      intervals.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearInterval: (id) => {
      if (intervals.has(id)) { intervals.get(id).cleared = true; intervals.delete(id); }
    },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener(t, fn) { (winListeners.get(t) || winListeners.set(t, []).get(t)).push(fn); },
    removeEventListener(t, fn) { if (winListeners.has(t)) winListeners.set(t, winListeners.get(t).filter((f) => f !== fn)); },
    dispatchEvent(ev) { for (const fn of winListeners.get(ev.type) || []) fn(ev); return true; },
    document: dom.document,
    navigator: {
      mediaDevices: {
        enumerateDevices: async () => browserDevices,
        getUserMedia: async (constraints) => {
          gumCalls.push({ who: "main", constraints });
          const kind = constraints && constraints.video ? "video" : "audio";
          const track = { kind, readyState: "live", stop() { this.readyState = "ended"; stoppedTracks.push({ kind }); }, addEventListener() {}, removeEventListener() {} };
          const defaultStream = {
            getTracks: () => [track],
            getVideoTracks: () => (kind === "video" ? [track] : []),
            getAudioTracks: () => (kind === "audio" ? [track] : []),
          };
          if (typeof opts.onGetUserMedia === "function") {
            return opts.onGetUserMedia(constraints, defaultStream, track);
          }
          return defaultStream;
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
    location: opts.location || { origin: mainOrigin, href: mainOrigin + "/", search: "", pathname: "/", protocol: mainOrigin.startsWith("https") ? "https:" : "http:" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || mainOrigin); }, { createObjectURL: () => "blob:mock", revokeObjectURL: () => {} }),
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    Blob: class { constructor(p, o) { this.parts = p; this.type = o?.type || ""; } },
    FormData: class { append() {} },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => nowMs },
    LowLat: { supported: () => true, output: () => ({ stop() {}, setGain() {} }) },
    open: (url) => {
      const p = {
        closed: false,
        url,
        posted: [],
        focus() {},
        close() { this.closed = true; },
        postMessage(msg, targetOrigin) {
          this.posted.push({ msg, targetOrigin });
          for (const pop of popups) {
            if (pop.enforceTargetOrigin && targetOrigin && targetOrigin !== "*" && targetOrigin !== pop.origin) continue;
            pop.deliverMessage({ origin: mainOrigin, data: msg, source: pop.openerProxy });
          }
        },
      };
      return p;
    },
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(ERRORS_JS_PATH, "utf8"), sandbox);
  vm.runInContext(fs.readFileSync(SSE_JS_PATH, "utf8"), sandbox);
  let mainHook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { mainHook = h; };
  vm.runInContext(fs.readFileSync(APP_JS_PATH, "utf8"), sandbox);
  assert.ok(mainHook, "expected __ZALO_TEST_HOOK__");

  function openPopout(search = "?account=acc1", popOpts = {}) {
    const popOrigin = popOpts.origin || mainOrigin;
    const popStorage = popOpts.isolatedStorage ? new Map() : storage;
    const cwDom = makeDom();
    if (popOpts.referrer !== undefined) cwDom.document.referrer = popOpts.referrer;
    const cwListeners = new Map();
    const cwToastLog = [];
    const cwTimeouts = new Map();
    let cwNextTimerId = 1;
    const openerPosted = [];
    for (const id of [
      "cw", "cw-nm", "cw-st", "cw-tm", "cw-stage", "cw-vbox", "cw-vview", "cw-wait",
      "cw-self", "cw-self-img", "cw-self-off", "cw-self-off-lbl",
      "cw-panel", "cw-vup", "cw-toggles", "cw-gains", "cw-acts", "cw-toast",
    ]) {
      const el = cwDom.makeEl(id);
      if (["cw-vup", "cw-toast", "cw-vview", "cw-self", "cw-self-img"].includes(id)) el.hidden = true;
      cwDom.body.appendChild(el);
    }
    const cwToast = cwDom.byId.get("cw-toast");
    const origCwToast = Object.getOwnPropertyDescriptor(cwToast, "textContent");
    Object.defineProperty(cwToast, "textContent", {
      get() { return origCwToast.get.call(this); },
      set(v) { cwToastLog.push(String(v ?? "")); origCwToast.set.call(this, v); },
    });

    const openerProxy = {
      closed: false,
      postMessage(msg, targetOrigin) {
        openerPosted.push({ msg, targetOrigin });
        if (popOpts.enforceTargetOrigin && targetOrigin && targetOrigin !== "*" && targetOrigin !== mainOrigin) return;
        for (const fn of winListeners.get("message") || []) {
          fn({ origin: popOrigin, data: msg, source: popOpts.winRef || mainHook.S.callWin || undefined });
        }
      },
    };
    const PopBroadcastChannel = getBus(popOrigin);

    const cwSandbox = {
      console, Math, Date: FakeDate, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp,
      Number, String, Boolean, URL, URLSearchParams, encodeURIComponent, decodeURIComponent, isNaN, isFinite,
      parseInt, parseFloat, BroadcastChannel: PopBroadcastChannel,
      Image: class { constructor() { this.src = ""; this.onload = null; this.onerror = null; } },
      setTimeout: (fn, ms = 0) => {
        const id = cwNextTimerId++;
        cwTimeouts.set(id, { id, fn, ms, cleared: false });
        return id;
      },
      clearTimeout: (id) => {
        if (cwTimeouts.has(id)) { cwTimeouts.get(id).cleared = true; cwTimeouts.delete(id); }
      },
      setInterval: () => 1,
      clearInterval: () => {},
      addEventListener(t, fn) { (cwListeners.get(t) || cwListeners.set(t, []).get(t)).push(fn); },
      removeEventListener(t, fn) { if (cwListeners.has(t)) cwListeners.set(t, cwListeners.get(t).filter((f) => f !== fn)); },
      document: cwDom.document,
      navigator: {
        mediaDevices: {
          enumerateDevices: async () => [],
          getUserMedia: async (c) => {
            gumCalls.push({ who: "popout", constraints: c });
            throw new Error("popout must never call getUserMedia");
          },
        },
      },
      localStorage: {
        getItem: (k) => (popStorage.has(k) ? popStorage.get(k) : null),
        setItem: (k, v) => popStorage.set(k, String(v)),
        removeItem: (k) => popStorage.delete(k),
      },
      location: { origin: popOrigin, href: popOrigin + "/call" + search, search, pathname: "/call", protocol: popOrigin.startsWith("https") ? "https:" : "http:" },
      performance: { now: () => nowMs },
      opener: popOpts.opener === null ? null : openerProxy,
      close: () => {},
      fetch: async (url, init = {}) => {
        const u = String(url);
        let body = null;
        if (typeof init.body === "string") { try { body = JSON.parse(init.body); } catch { body = init.body; } }
        requests.push({ who: "popout", method: init.method || "GET", url: u, body });
        return fetchImpl(url, init);
      },
    };
    cwSandbox.window = cwSandbox;
    cwSandbox.self = cwSandbox;
    cwSandbox.globalThis = cwSandbox;
    vm.createContext(cwSandbox);
    vm.runInContext(fs.readFileSync(ERRORS_JS_PATH, "utf8"), cwSandbox);
    let callHook = null;
    cwSandbox.__CALL_TEST_HOOK__ = (h) => { callHook = h; };
    vm.runInContext(fs.readFileSync(CALL_JS_PATH, "utf8"), cwSandbox);
    assert.ok(callHook, "expected __CALL_TEST_HOOK__");

    const popApi = {
      origin: popOrigin,
      enforceTargetOrigin: !!popOpts.enforceTargetOrigin,
      openerProxy,
      openerPosted,
      dom: cwDom,
      hook: callHook,
      toastLog: cwToastLog,
      fireTimeouts(ms) {
        const hit = [...cwTimeouts.values()].filter((t) => (ms === undefined || t.ms === ms) && !t.cleared);
        for (const t of hit) { cwTimeouts.delete(t.id); t.fn(); }
        return hit.length;
      },
      deliverMessage(ev) {
        for (const fn of cwListeners.get("message") || []) fn(ev);
      },
    };
    popups.push(popApi);
    return popApi;
  }

  return {
    dom,
    mainHook,
    sandbox,
    storage,
    requests,
    gumCalls,
    stoppedTracks,
    toastLog,
    eventSources,
    serverState,
    openPopout,
    fireTimeouts: (ms) => {
      const hit = [...timeouts.values()].filter((t) => (ms === undefined || t.ms === ms) && !t.cleared);
      for (const t of hit) { timeouts.delete(t.id); t.fn(); }
      return hit.length;
    },
    fireIntervals: (ms) => {
      const hit = [...intervals.values()].filter((t) => (ms === undefined || t.ms === ms) && !t.cleared);
      for (const t of hit) t.fn();
      return hit.length;
    },
    setActiveCall: (c) => { activeCall = c; },
    getActiveCall: () => activeCall,
    setCallsList: (xs) => { callsList = xs; },
    setStandbyCamera: (v) => { serverState.standbyCamera = v; },
    advanceMs: (ms) => { nowMs += ms; },
  };
}

describe("ralo-giao-dien-cuoc-goi-1214 comprehensive call flows", () => {
  it("1. Outgoing voice call stays strictly decoupled from video upgrade in both Phone and PC/Web modes, and supports outgoing video", async () => {
    for (const mode of [{ sessionMode: "mobile", client: "mobile" }, { sessionMode: "pc", client: "web" }]) {
      const env = createSharedHarness({ sessionMode: mode.sessionMode, client: mode.client, storage: { "zalo-calldev": JSON.stringify({ skip: true, mic: { mode: "auto" }, speaker: { mode: "auto" }, camera: { mode: "auto" } }) } });
      await flush();
      env.mainHook.S.cur = { id: "u-cuong", type: "user", name: "Bot Thử" };
      await env.mainHook.startCall(false);
      await flush();

      const reqVoice = env.requests.find((r) => r.url.startsWith("/api/call/request"));
      assert.ok(reqVoice, `${mode.sessionMode}: expected POST /api/call/request`);
      assert.equal(reqVoice.body.type, "user");
      assert.equal(reqVoice.body.video, false);

      // Answered voice call: renders .zcall-web-bar[data-mode="voice"], NO camera toggle, NO .gns boxes
      env.getActiveCall().status = "answered";
      env.getActiveCall().answered_at = 1000;
      env.getActiveCall().media = { settling: false, counters: { rtp_tx: 2, rtp_rx: 2, video_rx: 0 } };
      await env.mainHook.loadCalls();
      env.mainHook.S.cm.loaded = true;
      env.mainHook.renderCallCard();

      const card = env.dom.byId.get("callcard");
      const bar = env.dom.findOne(card, '.zcall-web-bar[data-mode="voice"]');
      assert.ok(bar, `${mode.sessionMode}: expected .zcall-web-bar[data-mode='voice']`);
      assert.equal(env.dom.findOne(bar, '[data-ctrl="cam"]'), null, "voice call must not render camera toggle");
      assert.equal(env.dom.findOne(card, ".gns"), null, "must NOT render old - Mic % + / - Loa % + boxes");
      assert.ok(env.dom.findOne(bar, '[data-vup-act="request"]'), "voice call must render explicit upgrade button");

      // Calling toggleMedia("video") or startBrowserCam() during voice call MUST NOT fire upgrade_video or open cam
      await env.mainHook.toggleMedia("video");
      await env.mainHook.startBrowserCam();
      await flush();
      assert.equal(env.requests.filter((r) => r.url.startsWith("/api/call/upgrade_video")).length, 0);
      assert.equal(env.mainHook.S.cm.bcam, false);
      assert.equal(env.gumCalls.length, 0);

      // End call & test outgoing video call
      env.dom.findOne(bar, '[data-ctrl="hang"]').click();
      await flush();
      env.requests.length = 0;
      await env.mainHook.startCall(true);
      await flush();
      const reqVideo = env.requests.find((r) => r.url.startsWith("/api/call/request"));
      assert.equal(reqVideo.body.type, "video");
      assert.equal(reqVideo.body.video, true);
    }
  });

  it("2. Incoming voice call (HA auto-answered vs manual Nghe) & incoming video call", async () => {
    // 2a. HA auto-answered incoming voice call (status already answered)
    const haVoice = {
      call_id: "301", thread_id: "u1", peer: "Lê Văn Thử", type: "user", direction: "in",
      status: "answered", answered_at: 999, media: { settling: false, counters: { rtp_rx: 4, rtp_tx: 4 } },
    };
    const envHa = createSharedHarness({ activeCall: haVoice });
    await flush();
    await envHa.mainHook.loadCalls();
    envHa.mainHook.S.cm.loaded = true;
    envHa.mainHook.renderCallCard();
    assert.ok(envHa.dom.findOne(envHa.dom.byId.get("callcard"), '.zcall-web-bar[data-mode="voice"]'));
    assert.equal(envHa.mainHook.S.cm.initialAuto, true);

    // 2b. Manual Nghe on Ralo (incoming voice -> modal -> Nghe -> sets initialAuto = false)
    const inVoice = { call_id: "302", thread_id: "u1", peer: "Lê Văn Thử", type: "user", direction: "in", status: "incoming", started_at: 995 };
    const envMan = createSharedHarness({ activeCall: inVoice });
    await flush();
    await envMan.mainHook.loadCalls();
    envMan.mainHook.renderCallCard();
    const ansBtn = envMan.dom.findOne(envMan.dom.byId.get("callcard"), "button.ok");
    assert.ok(ansBtn, "expected Nghe button on incoming call");
    ansBtn.click();
    await flush();
    const dlg = envMan.dom.findOne(envMan.dom.body, "#calldev-dlg");
    assert.ok(dlg, "manual Nghe must open device picker modal");
    envMan.dom.findOne(dlg, "#cd-go").click();
    await flush();
    assert.ok(envMan.requests.some((r) => r.url.startsWith("/api/call/answer")));
    assert.equal(envMan.mainHook.S.cm.initialAuto, false);

    // 2c. Incoming video call
    const inVideo = {
      call_id: "303", thread_id: "u2", peer: "Video Peer", type: "video", direction: "in",
      status: "answered", answered_at: 999, media: { settling: false, counters: { rtp_rx: 4, video_rx: 2 } },
    };
    const envVid = createSharedHarness({ activeCall: inVideo });
    await flush();
    await envVid.mainHook.loadCalls();
    envVid.mainHook.S.cm.loaded = true;
    envVid.mainHook.renderCallCard();
    assert.equal(envVid.dom.byId.get("vidwin").hidden, false);
    assert.ok(envVid.dom.findOne(envVid.dom.byId.get("callcard"), '.zcall-web-bar[data-mode="video"]'));
  });

  it("3. Video upgrade shows Camera Picker (browser deviceId / HA / URL / off), remembers last pick, skips when initialAuto+HA cam, and starts browser cam only after accept", async () => {
    // 3a. Manual call (initialAuto=false) -> incoming video upgrade shows #vup-cam-dlg, saves to zalo-vup-cam, starts browser cam on accept
    const voiceIn = {
      call_id: "401", thread_id: "u1", peer: "Lê Văn Thử", type: "user", direction: "in",
      status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 3 } },
      diag: { video_upgrade: { direction: "in", status: "pending", at: 1000 } },
    };
    const env = createSharedHarness({ activeCall: voiceIn, standbyCamera: false });
    await flush();
    await env.mainHook.loadCalls();
    env.mainHook.S.cm.loaded = true;
    env.mainHook.S.cm.initialAuto = false;
    env.mainHook.renderCallCard();

    const okBtn = env.dom.findOne(env.dom.byId.get("callcard"), '[data-vup-act="accept"]');
    okBtn.click();
    await flush();

    const camDlg = env.dom.findOne(env.dom.body, "#vup-cam-dlg");
    assert.ok(camDlg, "expected #vup-cam-dlg camera picker when accepting video upgrade");
    assert.match(camDlg.textContent, /Webcam HD/, "expected enumerated browser camera option");
    assert.match(camDlg.textContent, /Camera sân/, "expected HA camera option");
    const radioBc2 = env.dom.findOne(camDlg, 'input[type="radio"][value="browser:bc-2"]');
    assert.ok(radioBc2, "expected radio option for browser:bc-2");
    radioBc2.checked = true;
    radioBc2.dispatchEvent({ type: "change" });
    env.dom.findOne(camDlg, "#vup-cam-ok").click();
    await flush();

    const accReq = env.requests.find((r) => r.url.startsWith("/api/call/upgrade_video") && r.body.action === "accept");
    assert.ok(accReq);
    assert.equal(accReq.body.camera_url, "browser");
    assert.ok(JSON.parse(env.storage.get("zalo-vup-cam")).deviceId === "bc-2", "must remember selected camera in localStorage");
    assert.equal(env.mainHook.S.cm.bcam, true, "must start browser cam immediately upon accepting with browser camera");

    // 3b. Initial auto (HA) with standby_camera=true -> skips #vup-cam-dlg and uses HA directly
    const voiceAuto = {
      call_id: "402", thread_id: "u2", peer: "Auto Peer", type: "user", direction: "out",
      status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 3 } },
    };
    const envAuto = createSharedHarness({ activeCall: voiceAuto, standbyCamera: true });
    await flush();
    await envAuto.mainHook.loadCalls();
    envAuto.mainHook.S.cm.loaded = true;
    envAuto.mainHook.S.cm.initialAuto = true;
    envAuto.mainHook.S.cm.standbyCamera = true;
    envAuto.mainHook.renderCallCard();
    envAuto.dom.findOne(envAuto.dom.byId.get("callcard"), '[data-vup-act="request"]').click();
    await flush();
    assert.equal(envAuto.dom.findOne(envAuto.dom.body, "#vup-cam-dlg"), null, "initial auto+HA cam must skip camera picker");
    assert.ok(envAuto.requests.some((r) => r.url.startsWith("/api/call/upgrade_video") && r.body.action === "request"));

    // 3c. Outgoing video upgrade from Ralo with browser cam -> does NOT start browser cam until peer accepts!
    const voiceOut = {
      call_id: "403", thread_id: "u3", peer: "Out Peer", type: "user", direction: "out",
      status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 3 } },
    };
    const envOut = createSharedHarness({ activeCall: voiceOut, standbyCamera: false });
    await flush();
    await envOut.mainHook.loadCalls();
    envOut.mainHook.S.cm.loaded = true;
    envOut.mainHook.S.cm.initialAuto = false;
    envOut.mainHook.renderCallCard();
    envOut.dom.findOne(envOut.dom.byId.get("callcard"), '[data-vup-act="request"]').click();
    await flush();
    const dlgOut = envOut.dom.findOne(envOut.dom.body, "#vup-cam-dlg");
    assert.ok(dlgOut);
    const radioBc1 = envOut.dom.findOne(dlgOut, 'input[type="radio"][value="browser:bc-1"]');
    assert.ok(radioBc1);
    radioBc1.checked = true;
    radioBc1.dispatchEvent({ type: "change" });
    envOut.dom.findOne(dlgOut, "#vup-cam-ok").click();
    await flush();
    assert.equal(envOut.mainHook.S.cm.bcam, false, "must NOT start browser cam before peer accepts (prevents 409 burst)");

    // Peer accepts -> starts browser cam now
    envOut.mainHook.applyVideoUpgradeEvent("video_upgrade_response", { call_id: "403", direction: "out", status: "accepted", at: 1005 });
    await flush();
    assert.equal(envOut.mainHook.S.cm.bcam, true, "must start browser cam once peer accepts video upgrade");

    // 3d. Reopening picker remembers previous browser:bc-1 selection, plus supports cancel, HA, URL, and off
    envOut.getActiveCall().type = "user";
    envOut.getActiveCall().diag = { video_upgrade: { direction: "in", status: "pending", at: 1010 } };
    envOut.mainHook.S.vup = { id: "403", data: envOut.getActiveCall().diag.video_upgrade, busy: false, notedKey: "" };
    envOut.mainHook.stopBrowserCam(false);
    envOut.mainHook.renderCallCard();
    envOut.requests.length = 0;

    // Cancel leaves upgrade unanswered
    envOut.dom.findOne(envOut.dom.byId.get("callcard"), '[data-vup-act="accept"]').click();
    await flush();
    const dlgPre = envOut.dom.findOne(envOut.dom.body, "#vup-cam-dlg");
    assert.ok(dlgPre);
    assert.equal(envOut.dom.findOne(dlgPre, 'input[type="radio"][value="browser:bc-1"]').checked, true, "must pre-select remembered camera");
    envOut.dom.findOne(dlgPre, "#vup-cam-cancel").click();
    await flush();
    assert.equal(envOut.requests.filter((r) => r.url.startsWith("/api/call/upgrade_video")).length, 0);

    // Pick URL camera in #vup-cam-dlg
    envOut.dom.findOne(envOut.dom.byId.get("callcard"), '[data-vup-act="accept"]').click();
    await flush();
    const dlgUrl = envOut.dom.findOne(envOut.dom.body, "#vup-cam-dlg");
    const radioUrl = envOut.dom.findOne(dlgUrl, 'input[type="radio"][value="url:"]');
    radioUrl.checked = true;
    radioUrl.dispatchEvent({ type: "change" });
    envOut.dom.findOne(dlgUrl, "#vup-cam-url").value = "rtsp://cam.local/sub";
    envOut.dom.findOne(dlgUrl, "#vup-cam-ok").click();
    await flush();
    const urlReq = envOut.requests.find((r) => r.url.startsWith("/api/call/upgrade_video") && r.body.action === "accept");
    assert.equal(urlReq.body.source, "rtsp://cam.local/sub");

    // Pick HA camera and off via pickUpgradeCamera
    envOut.getActiveCall().type = "user";
    envOut.requests.length = 0;
    const reqHaP = envOut.mainHook.requestVideoUpgrade();
    await flush();
    const dlgHa = envOut.dom.findOne(envOut.dom.body, "#vup-cam-dlg");
    const radioHa = envOut.dom.findOne(dlgHa, 'input[type="radio"][value="ha:ha-cam-1"]');
    radioHa.checked = true;
    radioHa.dispatchEvent({ type: "change" });
    envOut.dom.findOne(dlgHa, "#vup-cam-ok").click();
    await reqHaP;
    assert.equal(envOut.requests.find((r) => r.url.startsWith("/api/call/upgrade_video")).body.ha_device, "ha-cam-1");
  });

  it("4. Mic/Loa click opens volume slider (not mute toggle), Camera toggles ON/OFF, and source arrows enforce single active source", async () => {
    const vidCall = {
      call_id: "501", thread_id: "u1", peer: "Bot Thử", type: "video", direction: "out",
      status: "answered", answered_at: 990, media: { settling: false, audio_token: "tok-501", counters: { rtp_rx: 3, video_rx: 2 } },
    };
    const env = createSharedHarness({ activeCall: vidCall });
    await flush();
    await env.mainHook.loadCalls();
    env.mainHook.S.cm.loaded = true;
    env.mainHook.renderCallCard();

    const card = env.dom.byId.get("callcard");
    // Mic click opens volume slider (0-300%) and does NOT toggle mic on/off
    env.dom.findOne(card, '[data-ctrl="mic"]').click();
    const micPop = env.dom.findOne(card, '[data-vol-kind="mic"]');
    assert.ok(micPop, "clicking Mic icon must open volume slider popover");
    const rng = env.dom.findOne(micPop, ".zcall-vol-range");
    rng.value = "0";
    rng.dispatchEvent({ type: "change" });
    await flush();
    assert.equal(env.mainHook.S.cm.gain.mic, 0);
    assert.equal(env.mainHook.S.cm.bmic, false, "clicking Mic icon/slider must NOT toggle browser mic on");

    // Speaker click opens speaker volume slider
    env.dom.findOne(card, '[data-ctrl="spk"]').click();
    const spkPop = env.dom.findOne(card, '[data-vol-kind="spk"]');
    assert.ok(spkPop, "clicking Speaker icon must open volume slider popover");
    const spkRng = env.dom.findOne(spkPop, ".zcall-vol-range");
    spkRng.value = "140";
    spkRng.dispatchEvent({ type: "change" });
    await flush();
    assert.equal(env.mainHook.S.cm.gain.speaker, 140);

    // Camera source arrow -> pick browser camera -> starts bcam; then pick HA camera -> stops bcam and starts HA video (mutual exclusion!)
    env.dom.findOne(card, '[data-pick="cam"]').click();
    await flush();
    const camMenu = env.dom.findOne(card, '[data-src-kind="cam"].zcall-src-menu');
    assert.ok(camMenu, "camera corner arrow must open source menu");
    const browserCamItem = env.dom.findAll(camMenu, ".zcall-menu-item").find((b) => /Webcam HD/.test(b.textContent));
    assert.ok(browserCamItem);
    browserCamItem.click();
    await flush();
    assert.equal(env.mainHook.S.cm.bcam, true);
    assert.equal(env.mainHook.S.cm.src.camera.mode, "browser");

    // Clicking Camera icon toggles camera OFF, then ON
    env.dom.findOne(card, '[data-ctrl="cam"]').click();
    await flush();
    assert.equal(env.mainHook.S.cm.bcam, false);
    assert.equal(env.mainHook.S.cm.video, false);
    env.dom.findOne(card, '[data-ctrl="cam"]').click();
    await flush();
    assert.equal(env.mainHook.S.cm.bcam, true);

    // Now switch camera source to HA camera -> browser cam tracks MUST stop!
    env.dom.findOne(card, '[data-pick="cam"]').click();
    await flush();
    const camMenu2 = env.dom.findOne(card, '[data-src-kind="cam"].zcall-src-menu');
    const haCamItem = env.dom.findAll(camMenu2, ".zcall-menu-item").find((b) => /Camera sân/.test(b.textContent));
    assert.ok(haCamItem);
    haCamItem.click();
    await flush();
    assert.equal(env.mainHook.S.cm.bcam, false, "switching to HA camera must stop browser camera (mutual exclusion)");
    assert.equal(env.mainHook.S.cm.video, true, "HA camera must be active");
    assert.equal(env.stoppedTracks.some((t) => t.kind === "video"), true);

    // syncSelfVideo must show HA self-video <img> (not 'Camera tắt') when S.cm.video === true and bcam is off
    const selfImg = env.dom.findOne(env.dom.byId.get("vidwin"), ".vv-self-img");
    assert.ok(selfImg && selfImg.src.includes("/api/call/video/self/view"), "expected HA camera preview img in self PiP");
    assert.equal(env.mainHook.S.vv.selfBox.classList.contains("cam-on"), true);
    assert.equal(env.mainHook.S.vv.selfOff.hidden, true);

    // Mic & Speaker source menus enforce single-source mutual exclusion (browser <-> HA)
    env.dom.findOne(card, '[data-pick="mic"]').click();
    await flush();
    const micMenu = env.dom.findOne(card, '[data-src-kind="mic"].zcall-src-menu');
    assert.ok(micMenu);
    env.dom.findAll(micMenu, ".zcall-menu-item").find((b) => /Mic USB/.test(b.textContent)).click();
    await flush();
    assert.equal(env.mainHook.S.cm.bmic, true);
    env.dom.findOne(card, '[data-pick="mic"]').click();
    await flush();
    const micMenu2 = env.dom.findOne(card, '[data-src-kind="mic"].zcall-src-menu');
    env.dom.findAll(micMenu2, ".zcall-menu-item").find((b) => /Mic phòng khách/.test(b.textContent)).click();
    await flush();
    assert.equal(env.mainHook.S.cm.bmic, false, "switching Mic to HA must stop browser mic");
    assert.equal(env.mainHook.S.cm.mic, true);

    env.dom.findOne(card, '[data-pick="spk"]').click();
    await flush();
    const spkMenu = env.dom.findOne(card, '[data-src-kind="spk"].zcall-src-menu');
    assert.ok(spkMenu);
    env.dom.findAll(spkMenu, ".zcall-menu-item").find((b) => /Loa ngoài/.test(b.textContent)).click();
    await flush();
    assert.equal(env.mainHook.S.cm.listen, true);
    env.dom.findOne(card, '[data-pick="spk"]').click();
    await flush();
    const spkMenu2 = env.dom.findOne(card, '[data-src-kind="spk"].zcall-src-menu');
    env.dom.findAll(spkMenu2, ".zcall-menu-item").find((b) => /Loa phòng khách/.test(b.textContent)).click();
    await flush();
    assert.equal(env.mainHook.S.cm.listen, false, "switching Speaker to HA must stop browser speaker");
    assert.equal(env.mainHook.S.cm.speaker, true);
  });

  it("5. Detached popout window owns the single control bar, relays commands to main window without second getUserMedia, renders #cw-self PiP, and docks cleanly", async () => {
    const vidCall = {
      call_id: "601", thread_id: "u1", peer: "Bot Thử", type: "video", direction: "out",
      status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 5, video_rx: 4 } },
    };
    const env = createSharedHarness({ activeCall: vidCall });
    await flush();
    await env.mainHook.loadCalls();
    env.mainHook.S.cm.loaded = true;

    const popupWin = env.mainHook.openCallWindow("acc1");
    assert.ok(popupWin);
    const pop = env.openPopout("?account=acc1");
    await flush(30);

    // Main card MUST collapse (NO .zcall-web-bar duplicate controls in main window!)
    const mainCard = env.dom.byId.get("callcard");
    assert.equal(env.dom.findOne(mainCard, ".zcall-web-bar"), null, "main card must NOT show duplicate control bar when detached");
    assert.match(mainCard.textContent, /Đang mở ở cửa sổ riêng/);
    assert.ok(env.dom.findOne(mainCard, '[data-call-act="dock"]'));
    assert.equal(env.dom.byId.get("vidwin").hidden, true);

    // Popout received bridge state, renders .zcall-cw-bar, and has zero getUserMedia calls
    assert.equal(pop.hook.S.cm.hasBridge, true);
    const cwBar = env.dom.findOne(pop.dom.byId.get("cw-toggles"), ".zcall-cw-bar");
    assert.ok(cwBar, "popout must render unified .zcall-cw-bar");
    assert.equal(env.dom.findOne(pop.dom.byId.get("cw-gains"), ".cw-gn"), null, "popout must NOT render old +/- gain boxes");
    assert.equal(env.gumCalls.filter((g) => g.who === "popout").length, 0);

    // Select browser mic from popout -> relayed over bridge to main window -> starts main window browser mic!
    const cwToggles = pop.dom.byId.get("cw-toggles");
    env.dom.findOne(cwToggles, '[data-pick="mic"]').click();
    await flush();
    const cwMicMenu = env.dom.findOne(cwToggles, '[data-kind="mic"] .zcall-src-menu');
    assert.ok(cwMicMenu);
    const cwBrowserMic = env.dom.findAll(cwMicMenu, ".zcall-menu-item").find((b) => /Mic USB/.test(b.textContent));
    assert.ok(cwBrowserMic);
    cwBrowserMic.click();
    await flush();
    assert.equal(env.mainHook.S.cm.bmic, true, "selecting browser mic in popout must start browser mic in main window");
    assert.equal(pop.hook.S.cm.bmic, true, "popout must receive synced bmic=true state");

    // Select browser camera from popout -> main starts browser cam -> popout #cw-self shows self preview!
    env.dom.findOne(cwToggles, '[data-pick="cam"]').click();
    await flush();
    const cwCamMenu = env.dom.findOne(cwToggles, '[data-kind="cam"] .zcall-src-menu');
    const cwBrowserCam = env.dom.findAll(cwCamMenu, ".zcall-menu-item").find((b) => /Webcam HD/.test(b.textContent));
    cwBrowserCam.click();
    await flush();
    assert.equal(env.mainHook.S.cm.bcam, true);
    assert.equal(env.gumCalls.filter((g) => g.who === "popout").length, 0, "popout must NEVER call getUserMedia");
    assert.equal(pop.dom.byId.get("cw-self").hidden, false);
    assert.match(pop.dom.byId.get("cw-self-img").src, /\/api\/call\/video\/self\/view/);

    // Dock back to main window -> popout closes, main restores .zcall-web-bar & #vidwin
    env.dom.findOne(mainCard, '[data-call-act="dock"]').click();
    await flush();
    assert.equal(popupWin.closed, true);
    assert.ok(env.dom.findOne(mainCard, ".zcall-web-bar"), "docking must restore .zcall-web-bar in main card");
    assert.equal(env.dom.byId.get("vidwin").hidden, false);

    // 5b. Popout video upgrade (requestVideoUpgrade & respondVideoUpgrade) with browser camera relays { choice, accepted } to main window
    const upVoice = {
      call_id: "602", thread_id: "u2", peer: "Upgrade Pop", type: "user", direction: "out",
      status: "answered", answered_at: 995, media: { settling: false, counters: { rtp_rx: 3 } },
    };
    const envUp = createSharedHarness({ activeCall: upVoice, standbyCamera: false });
    await flush();
    await envUp.mainHook.loadCalls();
    envUp.mainHook.S.cm.loaded = true;
    envUp.mainHook.S.cm.initialAuto = false;
    envUp.mainHook.openCallWindow("acc1");
    const popUp = envUp.openPopout("?account=acc1");
    await flush(30);

    // Popout requests video upgrade with browser cam -> sets pendingUpgradeCam in main window without premature start
    const cwUpP = popUp.hook.requestVideoUpgrade();
    await flush();
    const cwDlg = popUp.dom.findOne(popUp.dom.body, "#cw-vup-cam-dlg");
    assert.ok(cwDlg, "popout must open #cw-vup-cam-dlg");
    popUp.dom.findOne(cwDlg, "#cw-vup-cam-sel").value = "dev:bc-1";
    popUp.dom.findOne(cwDlg, "#cw-vup-cam-ok").click();
    await cwUpP;
    await flush();
    assert.equal(envUp.mainHook.S.cm.bcam, false, "browser cam must NOT start before peer accepts");
    assert.equal(envUp.mainHook.S.cm.pendingUpgradeCam?.deviceId, "bc-1");

    // Popout accepts incoming video upgrade with browser cam -> main window starts browser cam immediately even if main active.type lags
    envUp.mainHook.S.cm.pendingUpgradeCam = null;
    upVoice.diag = { video_upgrade: { direction: "in", status: "pending", at: 1005 } };
    popUp.hook.S.call = Object.assign({}, upVoice);
    const cwAccP = popUp.hook.respondVideoUpgrade(true);
    await flush();
    const cwDlg2 = popUp.dom.findOne(popUp.dom.body, "#cw-vup-cam-dlg");
    assert.ok(cwDlg2);
    popUp.dom.findOne(cwDlg2, "#cw-vup-cam-sel").value = "dev:bc-2";
    popUp.dom.findOne(cwDlg2, "#cw-vup-cam-ok").click();
    await cwAccP;
    await flush();
    assert.equal(envUp.mainHook.S.cm.bcam, true, "popout accept with browser cam must start main browser cam via bridge");
  });

  it("6. Handles call end (remote/missed/rejected), second incoming call arriving WHILE call A is active, and 348px @ 18.8px + wide CSS checks", async () => {
    const call1 = { call_id: "701", thread_id: "u1", peer: "A", type: "user", direction: "out", status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 2 } } };
    const call2Busy = { call_id: "702", thread_id: "u2", peer: "B", type: "user", direction: "in", status: "ended", detail: "busy_rejected", started_at: 1000 };
    const env = createSharedHarness({ activeCall: call1, calls: [call1] });
    await flush();
    env.mainHook.connectSse();
    await env.mainHook.loadCalls();
    env.mainHook.S.cm.loaded = true;
    await env.mainHook.startBrowserMic();
    assert.equal(env.mainHook.S.cm.bmic, true);
    assert.equal(env.dom.byId.get("callcard").hidden, false);

    // Second incoming call B arrives WHILE answered call A is still active -> A stays active & live, B recorded as busy_rejected
    env.setCallsList([call2Busy, call1]);
    env.eventSources[0].emit("call", { call_id: "702", status: "ended", detail: "busy_rejected" });
    await flush();
    assert.equal(env.mainHook.S.calls.active?.call_id, "701", "call A must remain active when call B arrives during active call");
    assert.equal(env.mainHook.S.calls.active?.status, "answered");
    assert.equal(env.mainHook.S.cm.bmic, true, "call A media must stay live");
    assert.equal(env.dom.byId.get("callcard").hidden, false);
    const recordedB = env.mainHook.S.calls.calls.find((c) => c.call_id === "702");
    assert.equal(recordedB?.status, "ended");
    assert.equal(recordedB?.detail, "busy_rejected");

    // Ringing call A2 superseded directly by incoming call B2 WITHOUT setActiveCall(null) in between
    const ringA2 = { call_id: "703", thread_id: "u3", peer: "A2", type: "user", direction: "in", status: "incoming", started_at: 1005 };
    const ringB2 = { call_id: "704", thread_id: "u4", peer: "B2", type: "user", direction: "in", status: "incoming", started_at: 1010 };
    const ringA2Sup = { ...ringA2, status: "ended", detail: "superseded_by_new_call" };
    env.setActiveCall(ringA2);
    env.setCallsList([ringA2]);
    await env.mainHook.loadCalls();
    assert.equal(env.dom.byId.get("callcard").dataset.state, "incoming");
    assert.match(env.dom.byId.get("callcard").textContent, /A2/);

    env.setActiveCall(ringB2);
    env.setCallsList([ringB2, ringA2Sup]);
    env.eventSources[0].emit("call", { call_id: "704", status: "incoming" });
    await flush();
    assert.equal(env.dom.byId.get("callcard").hidden, false);
    assert.equal(env.dom.byId.get("callcard").dataset.state, "incoming");
    assert.match(env.dom.byId.get("callcard").textContent, /B2/);
    assert.equal(env.mainHook.S.calls.calls.find((c) => c.call_id === "703")?.detail, "superseded_by_new_call");
    env.dom.findOne(env.dom.byId.get("callcard"), "button.end").click();
    await flush();
    assert.ok(env.requests.some((r) => r.url.startsWith("/api/call/reject")));

    // Peer ends call / missed / rejected -> active becomes null -> card hides
    env.setActiveCall(null);
    await env.mainHook.loadCalls();
    assert.equal(env.dom.byId.get("callcard").hidden, true);

    // CSS assertions: no 'Bạn' / 'Camera tắt' overlap, 348px @ 18.8px safety, wide layout
    const appCss = fs.readFileSync(APP_CSS_PATH, "utf8");
    const callCss = fs.readFileSync(CALL_CSS_PATH, "utf8");
    assert.match(appCss, /\.vv-self-tag\s*\{[^}]*top:\s*0\.375rem;[^}]*bottom:\s*auto;/);
    assert.match(appCss, /\.vv-self-off\s*\{[^}]*padding:\s*1\.5rem\s+0\.375rem\s+0\.375rem;/);
    assert.match(callCss, /\.cw-vbox\s+\.vv-self-tag\s*\{[^}]*top:\s*0\.375rem;/);
    assert.match(appCss, /html\[data-bp="phone"\]\s+\.callcard\s+\.zcall-web-bar\b/);
    assert.match(appCss, /\.zcall-src-menu\s*\{[^}]*max-width:\s*100%/);
    assert.match(appCss, /\.zcall-src-menu\s+\.zcall-menu-item\b[^}]*overflow-wrap:\s*break-word/);
    assert.match(callCss, /@media\s*\(min-aspect-ratio:\s*5\/4\)\s*and\s*\(min-width:\s*40rem\)/);
    assert.match(callCss, /@media\s*\(max-width:\s*24rem\)/);
    assert.match(fs.readFileSync(CALL_HTML_PATH, "utf8"), /id="cw-self"/);
  });

  it("7. Cancels pending getUserMedia mic/camera acquisition when switching source to HA", async () => {
    const call = { call_id: "801", thread_id: "u1", peer: "P", type: "video", direction: "out", status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 2 } } };
    let resolveMicGum, resolveCamGum;
    const env = createSharedHarness({
      activeCall: call,
      onGetUserMedia: (constraints, defaultStream) => new Promise((res) => {
        if (constraints.video) resolveCamGum = () => res(defaultStream);
        else resolveMicGum = () => res(defaultStream);
      }),
    });
    await flush();
    await env.mainHook.loadCalls();
    env.mainHook.S.cm.loaded = true;

    // Start browser mic (permission dialog pending), then switch to HA mic BEFORE permission resolves
    const micP = env.mainHook.applySingleSource("mic", { mode: "browser", deviceId: "bm-1", label: "Mic USB" });
    await flush();
    await env.mainHook.applySingleSource("mic", { mode: "ha", value: "ha-mic-1", label: "Mic phòng khách" });
    await flush();
    resolveMicGum();
    await micP;
    await flush();
    assert.equal(env.mainHook.S.cm.bmic, false, "late browser mic permission grant must NOT activate bmic");
    assert.equal(env.mainHook.S.cm.mic, true, "HA mic must stay active");
    assert.equal(env.stoppedTracks.filter((t) => t.kind === "audio").length, 1, "late audio track must be stopped immediately");

    // Start browser cam (pending), then switch to HA cam BEFORE permission resolves
    const camP = env.mainHook.applySingleSource("camera", { mode: "browser", deviceId: "bc-1", label: "Webcam HD" });
    await flush();
    await env.mainHook.applySingleSource("camera", { mode: "ha", value: "ha-cam-1", label: "Camera sân" });
    await flush();
    resolveCamGum();
    await camP;
    await flush();
    assert.equal(env.mainHook.S.cm.bcam, false, "late browser cam permission grant must NOT activate bcam");
    assert.equal(env.mainHook.S.cm.video, true, "HA camera must stay active");
    assert.equal(env.stoppedTracks.filter((t) => t.kind === "video").length, 1, "late video track must be stopped immediately");
  });

  it("8. Switching from webcam to Auto (HA) sends explicit mode:'auto' in app.js and call.js", async () => {
    const call = { call_id: "802", thread_id: "u1", peer: "P", type: "video", direction: "out", status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 2 } } };
    const env = createSharedHarness({ activeCall: call, standbyCamera: true });
    await flush();
    await env.mainHook.loadCalls();
    env.mainHook.S.cm.loaded = true;

    await env.mainHook.applySingleSource("camera", { mode: "browser", deviceId: "bc-1", label: "Webcam HD" });
    assert.equal(env.mainHook.S.cm.bcam, true);
    env.requests.length = 0;

    await env.mainHook.applySingleSource("camera", { mode: "auto", value: "", label: "Tự động (Home Assistant)" });
    assert.equal(env.mainHook.S.cm.bcam, false);
    const autoReq = env.requests.find((r) => r.url.startsWith("/api/call/video") && r.body && r.body.action === "start");
    assert.ok(autoReq, "expected /api/call/video start request");
    assert.equal(autoReq.body.mode, "auto", "must send explicit mode: 'auto' so server re-resolves HA camera instead of reusing browser");

    // Standalone call.js selectSource("cam", { mode: "auto" }) also sends mode: "auto"
    const pop = env.openPopout("?account=acc1", { opener: null });
    pop.hook.S.call = call;
    pop.hook.S.cm.id = "802";
    pop.hook.S.cm.hasBridge = false;
    env.requests.length = 0;
    await pop.hook.selectSource("cam", { mode: "auto", value: "", deviceId: "", label: "" });
    const cwAutoReq = env.requests.find((r) => r.who === "popout" && r.url.startsWith("/api/call/video") && r.body && r.body.action === "start");
    assert.ok(cwAutoReq);
    assert.equal(cwAutoReq.body.mode, "auto");
  });

  it("9. Popout bridge delivers each command ONCE (same-origin dedup + cross-origin opener handshake with strict origin checks)", async () => {
    const vidCall = { call_id: "803", thread_id: "u1", peer: "P", type: "video", direction: "out", status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 2 } } };

    // 9a. Same-origin popout -> selecting HA camera produces EXACTLY ONE /api/call/video start (no duplicate BC+postMessage)
    const envSame = createSharedHarness({ activeCall: vidCall });
    await flush();
    await envSame.mainHook.loadCalls();
    envSame.mainHook.S.cm.loaded = true;
    envSame.mainHook.openCallWindow("acc1");
    const popSame = envSame.openPopout("?account=acc1", { enforceTargetOrigin: true });
    await flush(30);
    envSame.requests.length = 0;
    await popSame.hook.selectSource("cam", { mode: "ha", value: "ha-cam-1", label: "Camera sân" });
    await flush();
    const startsSame = envSame.requests.filter((r) => r.url.startsWith("/api/call/video") && r.body && r.body.action === "start");
    assert.equal(startsSame.length, 1, "same-origin popout must execute select_source ONCE (not twice via postMessage + BroadcastChannel)");

    // 9b. Cross-origin: main on LAN http://192.168.1.10:8090, /call on https://ralo.example.net, isolated BC, stripped referrer
    const envCross = createSharedHarness({
      activeCall: vidCall,
      origin: "http://192.168.1.10:8090",
      isolatedBcByOrigin: true,
    });
    await flush();
    envCross.mainHook.S.publicDomain = "ralo.example.net";
    await envCross.mainHook.loadCalls();
    envCross.mainHook.S.cm.loaded = true;
    const winCross = envCross.mainHook.openCallWindow("acc1");
    assert.equal(winCross.url, "https://ralo.example.net/call?account=acc1");

    const popCross = envCross.openPopout("?account=acc1", {
      origin: "https://ralo.example.net",
      referrer: "",
      enforceTargetOrigin: true,
      winRef: winCross,
    });
    assert.equal(popCross.hook.S.cm.hasBridge, false, "before handshake without referrer, bridge not yet linked");

    // Main handshake interval sends ralo_callwin_hello -> popout locks LAN opener origin & replies ralo_callwin_ready
    envCross.fireIntervals(200);
    await flush();
    assert.equal(popCross.hook.S.cm.hasBridge, true, "cross-origin popout must receive state via hello handshake");

    // Popout command reaches main window EXACTLY ONCE across origins
    envCross.requests.length = 0;
    await popCross.hook.selectSource("cam", { mode: "ha", value: "ha-cam-1", label: "Camera sân" });
    await flush();
    const startsCross = envCross.requests.filter((r) => r.url.startsWith("/api/call/video") && r.body && r.body.action === "start");
    assert.equal(startsCross.length, 1, "cross-origin popout command must reach LAN main window exactly once");

    // Evil external origin message to popout is ignored
    const prevMic = popCross.hook.S.cm.mic;
    popCross.deliverMessage({
      origin: "https://evil.example",
      source: popCross.openerProxy,
      data: { type: "ralo_callwin_state", account: "acc1", cm: { mic: !prevMic } },
    });
    assert.equal(popCross.hook.S.cm.mic, prevMic, "must reject messages from untrusted public origins");
  });

  it("10. Video upgrade picker only skips when initialAuto AND server confirmed standby_camera===true (even on macOS)", async () => {
    const voiceCall = { call_id: "804", thread_id: "u1", peer: "P", type: "user", direction: "out", status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 2 } } };

    // 10a. standbyCamera = null -> MUST NOT skip picker in app.js or call.js
    const envNull = createSharedHarness({ activeCall: voiceCall, standbyCamera: null });
    await flush();
    await envNull.mainHook.loadCalls();
    envNull.mainHook.S.cm.loaded = true;
    envNull.mainHook.S.cm.initialAuto = true;
    assert.equal(envNull.mainHook.S.cm.standbyCamera, null);

    const pNull = envNull.mainHook.requestVideoUpgrade();
    await flush();
    const dlgNull = envNull.dom.findOne(envNull.dom.body, "#vup-cam-dlg");
    assert.ok(dlgNull, "standbyCamera=null must open #vup-cam-dlg instead of skipping");
    envNull.dom.findOne(dlgNull, "#vup-cam-cancel").click();
    await pNull;

    const popNull = envNull.openPopout("?account=acc1");
    popNull.hook.S.call = Object.assign({}, voiceCall);
    popNull.hook.S.cm.id = "804";
    popNull.hook.S.cm.initialAuto = true;
    popNull.hook.S.cm.standbyCamera = null;
    const pCwNull = popNull.hook.requestVideoUpgrade();
    await flush();
    const cwDlgNull = popNull.dom.findOne(popNull.dom.body, "#cw-vup-cam-dlg");
    assert.ok(cwDlgNull, "call.js with standbyCamera=null must open #cw-vup-cam-dlg");
    popNull.dom.findOne(cwDlgNull, "#cw-vup-cam-cancel").click();
    await pCwNull;

    // 10b. macOS with standbyCamera = false -> MUST open #vup-cam-dlg (no unconditional macOS bypass)
    const envMac = createSharedHarness({ activeCall: voiceCall, desktop: "macos", standbyCamera: false });
    await flush();
    await envMac.mainHook.loadCalls();
    envMac.mainHook.S.cm.loaded = true;
    envMac.mainHook.S.cm.initialAuto = true;
    const pMac = envMac.mainHook.requestVideoUpgrade();
    await flush();
    const dlgMac = envMac.dom.findOne(envMac.dom.body, "#vup-cam-dlg");
    assert.ok(dlgMac, "macOS with standbyCamera=false must open #vup-cam-dlg");
    envMac.dom.findOne(dlgMac, "#vup-cam-cancel").click();
    await pMac;
  });

  it("11. Rapid gain drags (100 -> 90 -> 80) send absolute level and preserve latest value (80%, not 70%)", async () => {
    const call = { call_id: "805", thread_id: "u1", peer: "P", type: "user", direction: "out", status: "answered", answered_at: 990, media: { settling: false, counters: { rtp_rx: 2 } } };
    const gainResolvers = [];
    const env = createSharedHarness({
      activeCall: call,
      onFetch: (u, _init, body, serverState) => {
        if (u.startsWith("/api/call/media") && body && body.action === "gain") {
          return new Promise((resolve) => {
            gainResolvers.push(() => {
              const next = body.level !== undefined ? body.level : (serverState.gain[body.target] ?? 100) + (body.step || 0);
              serverState.gain[body.target] = Math.max(0, Math.min(300, next));
              resolve({ ok: true, status: 200, json: async () => ({ ok: true, gain: { ...serverState.gain } }) });
            });
          });
        }
        return null;
      },
    });
    await flush();
    await env.mainHook.loadCalls();
    env.mainHook.S.cm.loaded = true;
    env.requests.length = 0;

    // Drag Mic 100 -> 90 -> 80 before first response returns
    const p1 = env.mainHook.setCallGain("mic", 90);
    const p2 = env.mainHook.setCallGain("mic", 80);
    await flush();
    assert.equal(gainResolvers.length, 1, "second drag must wait for first in-flight gain request");
    gainResolvers.shift()();
    await flush();
    assert.equal(gainResolvers.length, 1, "queued latest value (80) must send after first finishes");
    gainResolvers.shift()();
    await Promise.all([p1, p2]);
    await flush();

    const gainReqs = env.requests.filter((r) => r.url.startsWith("/api/call/media") && r.body && r.body.action === "gain");
    assert.deepEqual(gainReqs.map((r) => r.body.level), [90, 80]);
    assert.equal(gainReqs.some((r) => "step" in r.body), false, "setCallGain must send absolute level, not relative step");
    assert.equal(env.serverState.gain.mic, 80);
    assert.equal(env.mainHook.S.cm.gain.mic, 80);

    // Same rapid drag in standalone call.js: 80 -> 60 -> 50 -> ends at 50
    const pop = env.openPopout("?account=acc1", { opener: null });
    pop.hook.S.call = call;
    pop.hook.S.cm.id = "805";
    pop.hook.S.cm.hasBridge = false;
    pop.hook.S.cm.gain = { mic: 80, speaker: 100 };
    env.requests.length = 0;
    const cp1 = pop.hook.setGain("mic", 60);
    const cp2 = pop.hook.setGain("mic", 50);
    await flush();
    gainResolvers.shift()();
    await flush();
    gainResolvers.shift()();
    await Promise.all([cp1, cp2]);
    await flush();
    const cwGainReqs = env.requests.filter((r) => r.who === "popout" && r.url.startsWith("/api/call/media") && r.body && r.body.action === "gain");
    assert.deepEqual(cwGainReqs.map((r) => r.body.level), [60, 50]);
    assert.equal(env.serverState.gain.mic, 50);
    assert.equal(pop.hook.S.cm.gain.mic, 50);
  });
});
