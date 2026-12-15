"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { describe, it } = require("node:test");

const ROOT_DIR = path.resolve(__dirname, "..");
const APP_JS_PATH = path.join(ROOT_DIR, "static", "zalo", "app.js");
const CALL_VIDEO_JS_PATH = path.join(ROOT_DIR, "static", "zalo", "call-video.js");
const CALL_VIDEO_HTML_PATH = path.join(ROOT_DIR, "static", "zalo", "call-video.html");

const flushMicrotasks = async (rounds = 8) => {
  for (let i = 0; i < rounds; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function toCamel(kebab) {
  return String(kebab).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
}

function splitTopLevelCommas(sel) {
  const out = [];
  let cur = "";
  let quote = "";
  let bracket = 0;
  for (let i = 0; i < sel.length; i++) {
    const ch = sel[i];
    if (quote) {
      cur += ch;
      if (ch === quote && sel[i - 1] !== "\\") quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; cur += ch; continue; }
    if (ch === "[") bracket++;
    else if (ch === "]" && bracket > 0) bracket--;
    if (ch === "," && bracket === 0) {
      if (cur.trim()) out.push(cur.trim());
      cur = "";
      continue;
    }
    cur += ch;
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}

function splitCombinatorParts(sel) {
  const out = [];
  let cur = "";
  let quote = "";
  let bracket = 0;
  for (let i = 0; i < sel.length; i++) {
    const ch = sel[i];
    if (quote) {
      cur += ch;
      if (ch === quote && sel[i - 1] !== "\\") quote = "";
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; cur += ch; continue; }
    if (ch === "[") bracket++;
    else if (ch === "]" && bracket > 0) bracket--;
    if (/\s/.test(ch) && bracket === 0) {
      if (cur) { out.push(cur); cur = ""; }
      continue;
    }
    cur += ch;
  }
  if (cur) out.push(cur);
  return out;
}

function matchesCompound(node, compound) {
  if (!node || node.nodeType !== 1 || !compound) return false;
  let rest = compound.trim();
  if (!rest) return false;

  const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
  if (tagMatch) {
    if (node.tagName !== tagMatch[0].toUpperCase()) return false;
    rest = rest.slice(tagMatch[0].length);
  }

  while (rest.length > 0) {
    if (rest[0] === "#") {
      const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
      if (!m || node.id !== m[0]) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === ".") {
      const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
      if (!m || !node.classList.contains(m[0])) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === "[") {
      const closeIdx = rest.indexOf("]");
      if (closeIdx < 0) return false;
      const expr = rest.slice(1, closeIdx).trim();
      rest = rest.slice(closeIdx + 1);
      const eqIdx = expr.indexOf("=");
      if (eqIdx < 0) {
        if (!node.hasAttribute(expr)) return false;
      } else {
        const attrName = expr.slice(0, eqIdx).trim();
        let attrVal = expr.slice(eqIdx + 1).trim();
        if (
          (attrVal.startsWith('"') && attrVal.endsWith('"')) ||
          (attrVal.startsWith("'") && attrVal.endsWith("'"))
        ) {
          attrVal = attrVal.slice(1, -1);
        }
        if (node.getAttribute(attrName) !== attrVal) return false;
      }
    } else {
      return false;
    }
  }
  return true;
}

function makeMockElementFactory(docEventDispatch) {
  function findAll(root, sel, out = []) {
    const groups = splitTopLevelCommas(String(sel || ""));
    if (groups.length > 1) {
      const seen = new Set();
      for (const g of groups) {
        for (const n of findAll(root, g, [])) {
          if (!seen.has(n)) { seen.add(n); out.push(n); }
        }
      }
      return out;
    }
    const parts = splitCombinatorParts(groups[0] || "");
    if (!parts.length) return out;
    if (parts.length > 1) {
      let cur = [root];
      for (const part of parts) {
        const next = [];
        for (const n of cur) findAll(n, part, next);
        cur = next;
      }
      const seen = new Set();
      for (const n of cur) {
        if (!seen.has(n)) { seen.add(n); out.push(n); }
      }
      return out;
    }
    const single = parts[0];
    for (const c of root.children || []) {
      if (c && c.nodeType === 1) {
        if (matchesCompound(c, single)) out.push(c);
        findAll(c, single, out);
      }
    }
    return out;
  }

  function findOne(root, sel) {
    return findAll(root, sel)[0] || null;
  }

  const makeEl = (id, tag = "div") => {
    let text = "";
    const attrs = Object.create(null);
    const cssVars = Object.create(null);
    const styleObj = {
      cssText: "",
      setProperty(k, v) { cssVars[k] = String(v); },
      getPropertyValue(k) { return cssVars[k] || ""; },
      removeProperty(k) { delete cssVars[k]; },
    };
    const classSet = new Set();
    const datasetBacking = Object.create(null);
    const datasetProxy = new Proxy(datasetBacking, {
      set(target, prop, val) {
        target[prop] = String(val);
        return true;
      },
    });
    const lowerTag = String(tag || "div").toLowerCase();

    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: String(tag || "div").toUpperCase(),
      style: styleObj,
      _cssVars: cssVars,
      dataset: datasetProxy,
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
      _classSet: classSet,
      get className() { return [...classSet].join(" "); },
      set className(v) {
        classSet.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classSet.add(c);
      },
      src: "",
      href: "",
      type: "",
      title: "",
      innerHTML: "",
      muted: false,
      autoplay: false,
      playsInline: false,
      srcObject: null,
      naturalWidth: 720,
      naturalHeight: 1280,
      videoWidth: lowerTag === "video" ? 640 : 0,
      videoHeight: lowerTag === "video" ? 480 : 0,
      readyState: lowerTag === "video" ? 4 : 0,
      width: 0,
      height: 0,
      onload: null,
      onerror: null,
      classList: {
        add(...xs) { xs.forEach((x) => x && classSet.add(x)); },
        remove(...xs) { xs.forEach((x) => x && classSet.delete(x)); },
        toggle(x, f) {
          if (f === undefined) { if (classSet.has(x)) classSet.delete(x); else classSet.add(x); }
          else if (f) classSet.add(x);
          else classSet.delete(x);
          return classSet.has(x);
        },
        contains(x) { return classSet.has(x); },
        forEach(fn) { classSet.forEach(fn); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const evType = ev && ev.type ? String(ev.type) : "";
        const defaultBubbles = evType !== "mouseenter" && evType !== "mouseleave";
        if (ev && ev._isMockEvent) {
          ev.currentTarget = el;
          for (const fn of [...(this.listeners[evType] || [])]) fn.call(el, ev);
          if (!ev._stopped && ev.bubbles !== false) {
            if (el.parentNode && typeof el.parentNode.dispatchEvent === "function") {
              el.parentNode.dispatchEvent(ev);
            } else if (el.tagName === "BODY" && typeof docEventDispatch === "function") {
              docEventDispatch(ev);
            }
          }
          return ev;
        }
        let prevented = !!(ev && ev.defaultPrevented);
        const event = Object.assign({
          target: el,
          currentTarget: el,
          bubbles: defaultBubbles,
          _isMockEvent: true,
          _stopped: false,
          preventDefault() { prevented = true; },
          stopPropagation() { this._stopped = true; },
          get defaultPrevented() { return prevented; },
        }, ev);
        for (const fn of [...(this.listeners[evType] || [])]) fn.call(el, event);
        if (!event._stopped && event.bubbles !== false) {
          if (el.parentNode && typeof el.parentNode.dispatchEvent === "function") {
            el.parentNode.dispatchEvent(event);
          } else if (el.tagName === "BODY" && typeof docEventDispatch === "function") {
            docEventDispatch(event);
          }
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
      removeChild(c) {
        this.children = this.children.filter((x) => x !== c);
        this.firstChild = this.children[0] || null;
        if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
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
      replaceWith(...cs) {
        if (!this.parentNode || !Array.isArray(this.parentNode.children)) return;
        const p = this.parentNode;
        const idx = p.children.indexOf(this);
        if (idx < 0) return;
        const nodes = cs.flat().filter((x) => x != null && x !== false).map((x) => (
          typeof x === "object" ? x : { nodeType: 3, textContent: String(x) }
        ));
        for (const n of nodes) {
          if (typeof n === "object") { n.parentNode = p; n.parentElement = p; }
        }
        p.children.splice(idx, 1, ...nodes);
        p.firstChild = p.children[0] || null;
        this.parentNode = null;
        this.parentElement = null;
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
      contains(other) {
        let cur = other;
        while (cur) {
          if (cur === this) return true;
          cur = cur.parentNode || cur.parentElement || null;
        }
        return false;
      },
      closest(sel) {
        const groups = splitTopLevelCommas(String(sel || ""));
        let cur = this;
        while (cur) {
          if (cur.nodeType === 1) {
            for (const g of groups) {
              if (matchesCompound(cur, g)) return cur;
            }
          }
          cur = cur.parentElement || cur.parentNode || null;
        }
        return null;
      },
      getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; },
      setAttribute(k, v) {
        const sv = String(v);
        if (k === "id") this.id = sv;
        else if (k === "class") this.className = sv;
        else if (k === "src") this.src = sv;
        else if (k === "type") this.type = sv;
        else if (k === "title") this.title = sv;
        else if (k === "value") this.value = sv;
        else if (k === "disabled") this.disabled = true;
        else if (k === "hidden") this.hidden = true;
        else if (k.startsWith("data-")) datasetBacking[toCamel(k.slice(5))] = sv;
        attrs[k] = sv;
      },
      getAttribute(k) {
        if (k in attrs) return attrs[k];
        if (k === "id" && this.id) return this.id;
        if (k === "class" && this.className) return this.className;
        if (k === "title" && this.title) return this.title;
        if (k.startsWith("data-")) {
          const dk = toCamel(k.slice(5));
          if (dk in datasetBacking) return datasetBacking[dk];
        }
        return null;
      },
      hasAttribute(k) {
        if (k in attrs) return true;
        if (k === "disabled") return !!this.disabled;
        if (k === "hidden") return !!this.hidden;
        if (k.startsWith("data-")) return toCamel(k.slice(5)) in datasetBacking;
        return false;
      },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "src") this.src = "";
        else if (k === "disabled") this.disabled = false;
        else if (k === "hidden") this.hidden = false;
        else if (k === "title") this.title = "";
        else if (k.startsWith("data-")) delete datasetBacking[toCamel(k.slice(5))];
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

    if (lowerTag === "video" || lowerTag === "audio") {
      el.play = async () => {};
      el.pause = () => {};
      el.load = () => {};
    }
    if (lowerTag === "canvas") {
      el.getContext = () => ({ drawImage() {} });
      el.toDataURL = () => "data:image/jpeg;base64,/9j/";
      el.toBlob = (cb) => { if (typeof cb === "function") cb({ size: 4, type: "image/jpeg" }); };
    }
    if (id) el.setAttribute("id", id);
    return el;
  };

  return { makeEl, findAll, findOne };
}

function makeFakeStream(kind, deviceId, stoppedLog) {
  const track = {
    kind,
    id: `${kind}-track-${deviceId || "default"}`,
    readyState: "live",
    stopped: false,
    listeners: {},
    addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
    removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
    stop() {
      this.stopped = true;
      this.readyState = "ended";
      stoppedLog.push({ kind, deviceId: deviceId || "" });
    },
  };
  return {
    _deviceId: deviceId || "",
    getTracks: () => [track],
    getAudioTracks: () => (kind === "audio" ? [track] : []),
    getVideoTracks: () => (kind === "video" ? [track] : []),
  };
}

function createMainAppHarness(opts = {}) {
  const docListeners = new Map();
  function dispatchDocEvent(typeOrEvent, ev = {}) {
    const isObj = typeOrEvent && typeof typeOrEvent === "object";
    const type = isObj ? typeOrEvent.type : String(typeOrEvent);
    let prevented = !!(isObj && typeOrEvent.defaultPrevented);
    const event = isObj ? typeOrEvent : Object.assign({
      type,
      target: document,
      preventDefault() { prevented = true; },
      stopPropagation() {},
      get defaultPrevented() { return prevented; },
    }, ev);
    for (const fn of [...(docListeners.get(type) || [])]) fn(event);
    return event;
  }

  const { makeEl, findAll, findOne } = makeMockElementFactory(dispatchDocEvent);
  const elements = new Map();
  const ipcMessages = [];
  const fetchCalls = [];
  const storage = new Map();
  const timers = new Map();
  const intervals = new Map();
  const gumCalls = [];
  const stoppedTracks = [];
  const lowLatCalls = [];
  const lowLatStopped = [];
  const audioPlayCalls = [];
  const audioStopped = [];
  let nextTimerId = 1;
  let nextIntervalId = 1;
  let fullscreenEl = null;
  let fsExitCalls = 0;

  const gainState = Object.assign({ mic: 100, speaker: 100 }, opts.initialGain || {});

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

  class MockAudioContext {
    constructor() {
      this.sampleRate = 48000;
      this.state = "running";
      this.destination = {};
      this.closed = false;
    }
    resume() { this.state = "running"; return Promise.resolve(); }
    close() { this.closed = true; return Promise.resolve(); }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { connect() {}, disconnect() {}, onaudioprocess: null }; }
  }
  if (opts.audioCtxSetSinkId) {
    MockAudioContext.prototype.setSinkId = async function () {};
  }

  class MockHTMLMediaElement {}
  if (opts.mediaSetSinkId) {
    MockHTMLMediaElement.prototype.setSinkId = async function () {};
  }

  class MockAudio extends MockHTMLMediaElement {
    constructor() {
      super();
      this.src = "";
      this._sinkId = "";
      if (opts.mediaSetSinkId) {
        this.setSinkId = async (id) => { this._sinkId = id; };
      }
    }
    play() {
      audioPlayCalls.push({ src: this.src, sinkId: this._sinkId });
      return Promise.resolve();
    }
    pause() { audioStopped.push({ src: this.src }); }
    removeAttribute(k) { if (k === "src") this.src = ""; }
    load() {}
  }

  const defaultEnumDevices = opts.devices || [
    { kind: "audioinput", deviceId: "mic-mac", label: "MacBook Pro Microphone" },
    { kind: "audioinput", deviceId: "mic-usb", label: "USB Audio Mic" },
    { kind: "videoinput", deviceId: "cam-mac", label: "FaceTime HD Camera" },
    { kind: "videoinput", deviceId: "cam-usb", label: "Logitech USB Webcam" },
    { kind: "audiooutput", deviceId: "spk-mac", label: "MacBook Pro Speakers" },
    { kind: "audiooutput", deviceId: "spk-usb", label: "USB DAC Speakers" },
  ];

  const defaultDesktopDevs = opts.desktopDevices || [
    { kind: "mic", name: "MacBook Pro Microphone", transport: "builtin" },
    { kind: "mic", name: "USB Audio Mic", transport: "usb" },
    { kind: "camera", name: "FaceTime HD Camera", transport: "builtin" },
    { kind: "camera", name: "Logitech USB Webcam", transport: "usb" },
    { kind: "speaker", name: "MacBook Pro Speakers", transport: "builtin" },
    { kind: "speaker", name: "USB DAC Speakers", transport: "usb" },
  ];

  let activeCallRef = opts.activeCall || null;
  const getActiveCall = () => (typeof opts.getActive === "function" ? opts.getActive() : activeCallRef);

  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    const bodyStr = init.body ? String(init.body) : null;
    let parsedBody = null;
    if (bodyStr) {
      try { parsedBody = JSON.parse(bodyStr); } catch { parsedBody = null; }
    }
    fetchCalls.push({ url: u, method: init.method || "GET", body: bodyStr, json: parsedBody });

    if (u.startsWith("/api/app/status")) {
      return { ok: true, status: 200, json: async () => ({ desktop: opts.desktop ?? "macos", logged_in: true }) };
    }
    if (u.startsWith("/api/status")) {
      return { ok: true, status: 200, json: async () => ({ uid: opts.uid ?? "acc1", login: true, sync: "running", client: "pc" }) };
    }
    if (u.startsWith("/api/desktop/devices")) {
      return { ok: true, status: 200, json: async () => ({ devices: defaultDesktopDevs }) };
    }
    if (u.startsWith("/api/call/media")) {
      if (parsedBody && parsedBody.action === "gain") {
        const target = parsedBody.target === "mic" ? "mic" : "speaker";
        const cur = Number(gainState[target] ?? 100);
        const rawNext = parsedBody.level !== undefined ? Number(parsedBody.level) : (cur + Number(parsedBody.step || 0));
        gainState[target] = Math.max(0, Math.min(300, Math.round(rawNext)));
        return { ok: true, status: 200, json: async () => ({ ok: true, gain: { ...gainState } }) };
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false }, gain: { ...gainState } }),
      };
    }
    if (u.startsWith("/api/call/video")) {
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    if (u.startsWith("/api/call/end")) {
      if (typeof opts.onEndCall === "function") opts.onEndCall(parsedBody);
      else activeCallRef = null;
      return { ok: true, status: 200, json: async () => ({ ok: true }) };
    }
    if (u.startsWith("/api/calls")) {
      return { ok: true, status: 200, json: async () => ({ active: getActiveCall(), calls: [] }) };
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
  let openedWindows = [];
  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat, URLSearchParams,
    Uint8Array, Int16Array, Float32Array,
    AbortController: typeof AbortController === "function" ? AbortController : class { constructor() { this.signal = {}; } abort() {} },
    Blob: typeof Blob === "function" ? Blob : class {},
    atob: typeof atob === "function" ? atob : (s) => Buffer.from(s, "base64").toString("binary"),
    btoa: typeof btoa === "function" ? btoa : (s) => Buffer.from(s, "binary").toString("base64"),
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearTimeout: (id) => {
      if (id && timers.has(id)) {
        timers.get(id).cleared = true;
        timers.delete(id);
      }
    },
    setInterval: (fn, ms = 0) => {
      const id = nextIntervalId++;
      intervals.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearInterval: (id) => {
      if (id && intervals.has(id)) {
        intervals.get(id).cleared = true;
        intervals.delete(id);
      }
    },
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
    AudioContext: MockAudioContext,
    HTMLMediaElement: MockHTMLMediaElement,
    Audio: MockAudio,
    navigator: {
      userAgent: "Mozilla/5.0 (Macintosh)",
      mediaDevices: {
        enumerateDevices: async () => defaultEnumDevices,
        getUserMedia: async (constraints) => {
          gumCalls.push(constraints);
          if (constraints && constraints.audio) {
            const devId = constraints.audio && constraints.audio.deviceId && constraints.audio.deviceId.exact;
            return makeFakeStream("audio", devId, stoppedTracks);
          }
          if (constraints && constraints.video) {
            const devId = constraints.video && constraints.video.deviceId && constraints.video.deviceId.exact;
            return makeFakeStream("video", devId, stoppedTracks);
          }
          return makeFakeStream("audio", "", stoppedTracks);
        },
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

  if (opts.lowLat !== false) {
    sandbox.LowLat = {
      supported: () => opts.lowLatSupported !== false,
      output: (url, cfg) => {
        const entry = { url, sinkId: (cfg && cfg.sinkId) || "" };
        lowLatCalls.push(entry);
        return {
          stop() { lowLatStopped.push(entry); },
          resume() {},
        };
      },
    };
  }

  if (opts.withIpc !== false) {
    sandbox.ipc = {
      postMessage(raw) {
        const msg = JSON.parse(String(raw));
        ipcMessages.push(msg);
        if (typeof opts.onIpc === "function") opts.onIpc(msg);
      },
    };
  }

  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(path.join(ROOT_DIR, "static/zalo/errors.js"), "utf8"), sandbox);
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
    gumCalls,
    stoppedTracks,
    lowLatCalls,
    lowLatStopped,
    audioPlayCalls,
    audioStopped,
    gainState,
    timers,
    openedWindows,
    dispatchDocEvent,
    setFullscreenEl: (el) => {
      fullscreenEl = el;
      dispatchDocEvent("fullscreenchange", {});
    },
    getFsExitCalls: () => fsExitCalls,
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

function createCallVideoHarness(opts = {}) {
  const docListeners = new Map();
  function dispatchDocEvent(typeOrEvent, ev = {}) {
    const isObj = typeOrEvent && typeof typeOrEvent === "object";
    const type = isObj ? typeOrEvent.type : String(typeOrEvent);
    let prevented = !!(isObj && typeOrEvent.defaultPrevented);
    const event = isObj ? typeOrEvent : Object.assign({
      type,
      target: document,
      preventDefault() { prevented = true; },
      stopPropagation() {},
      get defaultPrevented() { return prevented; },
    }, ev);
    for (const fn of [...(docListeners.get(type) || [])]) fn(event);
    return event;
  }

  const { makeEl, findAll, findOne } = makeMockElementFactory(dispatchDocEvent);
  const elements = new Map();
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

  const reg = (el) => { if (el && el.id) elements.set(el.id, el); return el; };

  const documentElement = makeEl("html", "html");
  const body = makeEl("body", "body");
  const stage = reg(makeEl("cv-stage", "main"));
  stage.className = "cv-stage";
  stage.dataset.state = "wait";

  const box = reg(makeEl("cv-box", "div"));
  box.className = "vvbox cv-box";
  const remoteImg = reg(makeEl("cv-remote", "img"));
  remoteImg.className = "vview";
  const waitEl = reg(makeEl("cv-wait", "div"));
  waitEl.className = "vv-wait";
  waitEl.textContent = "Đang chờ hình…";

  const selfBox = reg(makeEl("cv-self", "div"));
  selfBox.className = "vv-self cam-off";
  const selfImg = reg(makeEl("cv-self-img", "img"));
  selfImg.className = "vv-self-vid";
  selfImg.hidden = true;
  const selfOff = reg(makeEl("cv-self-off", "div"));
  selfOff.className = "vv-self-off";
  const selfAv = reg(makeEl("cv-self-av", "span"));
  selfAv.className = "av sm";
  const selfLbl = reg(makeEl("cv-self-lbl", "span"));
  selfLbl.className = "vv-self-off-lbl";
  selfLbl.textContent = "Camera tắt";
  const selfTag = makeEl("", "span");
  selfTag.className = "vv-self-tag";
  selfTag.textContent = "Bạn";
  selfOff.append(selfAv, selfLbl);
  selfBox.append(selfImg, selfOff, selfTag);

  const bar = reg(makeEl("cv-bar", "header"));
  bar.className = "cv-bar";
  const nmEl = reg(makeEl("cv-nm", "span"));
  nmEl.className = "cv-nm";
  nmEl.textContent = "Cuộc gọi video";
  const tmEl = reg(makeEl("cv-tm", "span"));
  tmEl.className = "cv-tm";
  const btnFit = reg(makeEl("cv-fit", "button"));
  btnFit.className = "cv-btn";
  const btnDock = reg(makeEl("cv-dock", "button"));
  btnDock.className = "cv-btn cv-dock";
  bar.append(nmEl, tmEl, btnFit, btnDock);

  const makeSvgIcon = (cls) => {
    const s = makeEl("", "svg");
    s.className = "i " + cls;
    return s;
  };
  const makeCtrlGroup = (kind, btnId, pickId, menuId, extra = {}) => {
    const grp = makeEl("", "div");
    grp.className = "zcall-grp" + (extra.grpClass ? " " + extra.grpClass : "");
    grp.setAttribute("data-kind", kind);
    const btn = reg(makeEl(btnId, "button"));
    btn.className = "zcall-btn off";
    btn.setAttribute("data-ctrl", kind);
    btn.setAttribute("data-state", "off");
    btn.setAttribute("aria-pressed", "false");
    btn.append(makeSvgIcon("ic-on"), makeSvgIcon("ic-off"));
    grp.append(btn);
    let vol = null;
    if (extra.withVol) {
      vol = reg(makeEl("cv-vol", "input"));
      vol.type = "range";
      vol.className = "zcall-vol";
      vol.value = "100";
      grp.append(vol);
    }
    const pick = reg(makeEl(pickId, "button"));
    pick.className = "zcall-caret";
    pick.setAttribute("data-pick", kind);
    pick.setAttribute("aria-expanded", "false");
    if (extra.pickHidden) pick.hidden = true;
    const menu = reg(makeEl(menuId, "div"));
    menu.className = "zcall-menu";
    menu.hidden = true;
    grp.append(pick, menu);
    return grp;
  };

  const dockBar = reg(makeEl("cv-dock-bar", "div"));
  dockBar.className = "cv-dock-bar zcall-bar";
  const micGrp = makeCtrlGroup("mic", "cv-mic", "cv-mic-pick", "cv-mic-menu");
  const camGrp = makeCtrlGroup("cam", "cv-cam", "cv-cam-pick", "cv-cam-menu");
  const spkGrp = makeCtrlGroup("spk", "cv-spk", "cv-spk-pick", "cv-spk-menu", { grpClass: "zcall-spk", withVol: true, pickHidden: true });

  const btnSwap = reg(makeEl("cv-swap", "button"));
  btnSwap.className = "zcall-btn";
  btnSwap.setAttribute("data-ctrl", "swap");
  btnSwap.setAttribute("aria-pressed", "false");

  const btnFs = reg(makeEl("cv-fs", "button"));
  btnFs.className = "zcall-btn";
  btnFs.setAttribute("data-ctrl", "fs");
  btnFs.setAttribute("aria-pressed", "false");
  btnFs.append(makeSvgIcon("ic-on"), makeSvgIcon("ic-off"));

  const btnHang = reg(makeEl("cv-hang", "button"));
  btnHang.className = "zcall-btn zcall-hang end";
  btnHang.setAttribute("data-ctrl", "hang");

  dockBar.append(micGrp, camGrp, spkGrp, btnSwap, btnFs, btnHang);
  box.append(remoteImg, waitEl, selfBox, bar, dockBar);
  stage.append(box);
  body.append(stage);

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
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    addEventListener(type, fn) { (docListeners.get(type) || docListeners.set(type, []).get(type)).push(fn); },
    removeEventListener(type, fn) {
      const arr = docListeners.get(type) || [];
      docListeners.set(type, arr.filter((f) => f !== fn));
    },
  };

  class FakeImage {
    constructor() {
      this.src = "";
      this.onload = null;
      this.onerror = null;
      images.push(this);
    }
  }

  class MockAudioContext {}
  if (opts.audioCtxSetSinkId) {
    MockAudioContext.prototype.setSinkId = async function () {};
  }
  class MockHTMLMediaElement {}
  if (opts.mediaSetSinkId) {
    MockHTMLMediaElement.prototype.setSinkId = async function () {};
  }
  class MockAudio extends MockHTMLMediaElement {}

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
    AudioContext: MockAudioContext,
    HTMLMediaElement: MockHTMLMediaElement,
    Audio: MockAudio,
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
      postMessage(raw) {
        const msg = JSON.parse(String(raw));
        ipcMessages.push(msg);
        if (typeof opts.onIpc === "function") opts.onIpc(msg);
      },
    };
  }
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(path.join(ROOT_DIR, "static/zalo/errors.js"), "utf8"), sandbox);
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

function makeActiveVideoCall(callId = "1001") {
  return {
    call_id: callId,
    thread_id: "peer-1",
    peer: "Khách Video",
    type: "video",
    status: "answered",
    answered_at: 1000,
    media: {
      settling: false,
      audio_token: "tok-" + callId,
      counters: { rtp_tx: 10, rtp_rx: 12, video_rx: 4 },
    },
  };
}

describe("macOS call controls (app.js + call-video.*)", () => {
  it("1. Main page macOS video call bar renders all 6 groups, on/off states, real media actions, swap/fs docked+native, hangup, and device dropdown restart", async () => {
    let activeCall = makeActiveVideoCall("1001");
    const env = createMainAppHarness({
      desktop: "macos",
      uid: "acc-1",
      audioCtxSetSinkId: true,
      getActive: () => activeCall,
      onEndCall: () => { activeCall = null; },
    });
    await flushMicrotasks();

    env.hook.S.desktop = "macos";
    env.hook.S.uid = "acc-1";
    env.hook.S.calls.active = activeCall;
    env.hook.S.cm.id = "1001";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();

    const card = env.getEl("callcard");
    const bar = env.findOne(card, ".zcall-bar");
    assert.ok(bar, "expected .zcall-bar on macOS");
    assert.equal(bar.getAttribute("data-mode"), "video");

    // All 6 groups present
    const micBtn = env.findOne(bar, '[data-ctrl="mic"]');
    const micPick = env.findOne(bar, '[data-pick="mic"]');
    const camBtn = env.findOne(bar, '[data-ctrl="cam"]');
    const camPick = env.findOne(bar, '[data-pick="cam"]');
    const spkBtn = env.findOne(bar, '[data-ctrl="spk"]');
    const spkPick = env.findOne(bar, '[data-pick="spk"]');
    const volSlider = env.findOne(bar, ".zcall-vol");
    const swapBtn = env.findOne(bar, '[data-ctrl="swap"]');
    const fsBtn = env.findOne(bar, '[data-ctrl="fs"]');
    const hangBtn = env.findOne(bar, '[data-ctrl="hang"].zcall-hang.end');

    assert.ok(micBtn && micPick, "expected mic button and picker");
    assert.ok(camBtn && camPick, "expected cam button and picker");
    assert.ok(spkBtn && volSlider && spkPick, "expected speaker button, slider, and picker when setSinkId exists");
    assert.ok(swapBtn, "expected swap button");
    assert.ok(fsBtn, "expected fullscreen button");
    assert.ok(hangBtn, "expected red hangup button");

    // Off state checks
    for (const [btn, iconOff] of [
      [micBtn, "mic_off"],
      [camBtn, "cam_off"],
      [spkBtn, "speaker_off"],
    ]) {
      assert.equal(btn.classList.contains("off"), true);
      assert.equal(btn.classList.contains("on"), false);
      assert.equal(btn.getAttribute("data-state"), "off");
      assert.equal(btn.getAttribute("aria-pressed"), "false");
      assert.ok(btn.getAttribute("title"), "expected non-empty tooltip title");
      assert.ok(env.findOne(btn, `[data-i="${iconOff}"]`), `expected slashed icon ${iconOff} when off`);
    }

    // Mic click -> calls getUserMedia with audio constraint; click again -> stops tracks & S.cm.bmic === false
    micBtn.click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.bmic, true);
    assert.equal(env.gumCalls.length, 1);
    assert.ok(env.gumCalls[0].audio, "expected audio constraint in getUserMedia");

    const micBtnOn = env.findOne(card, '[data-ctrl="mic"]');
    assert.equal(micBtnOn.classList.contains("on"), true);
    assert.equal(micBtnOn.getAttribute("data-state"), "on");
    assert.equal(micBtnOn.getAttribute("aria-pressed"), "true");
    assert.ok(env.findOne(micBtnOn, '[data-i="mic"]'), "expected active mic icon when on");

    micBtnOn.click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.bmic, false);
    assert.equal(env.stoppedTracks.some((t) => t.kind === "audio"), true);

    // Cam click -> calls getUserMedia with video constraint + POST /api/call/video action: start; click again -> stops & action: stop
    env.fetchCalls.length = 0;
    env.findOne(card, '[data-ctrl="cam"]').click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.bcam, true);
    const camGum = env.gumCalls.find((c) => c && c.video);
    assert.ok(camGum, "expected video constraint in getUserMedia");
    const startVidReq = env.fetchCalls.find((c) => c.url.startsWith("/api/call/video") && c.json && c.json.action === "start");
    assert.ok(startVidReq, "expected POST /api/call/video start");
    assert.equal(startVidReq.json.target, "video");

    const camBtnOn = env.findOne(card, '[data-ctrl="cam"]');
    assert.equal(camBtnOn.classList.contains("on"), true);
    assert.equal(camBtnOn.getAttribute("data-state"), "on");
    assert.equal(camBtnOn.getAttribute("aria-pressed"), "true");
    assert.ok(env.findOne(camBtnOn, '[data-i="cam"]'), "expected active cam icon when on");

    camBtnOn.click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.bcam, false);
    assert.equal(env.stoppedTracks.some((t) => t.kind === "video"), true);
    const stopVidReq = env.fetchCalls.find((c) => c.url.startsWith("/api/call/video") && c.json && c.json.action === "stop");
    assert.ok(stopVidReq, "expected POST /api/call/video stop");

    // Speaker click -> starts LowLat.output; click again -> stops listen
    env.findOne(card, '[data-ctrl="spk"]').click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.listen, true);
    assert.equal(env.lowLatCalls.length, 1);
    const spkBtnOn = env.findOne(card, '[data-ctrl="spk"]');
    assert.equal(spkBtnOn.classList.contains("on"), true);
    assert.equal(spkBtnOn.getAttribute("data-state"), "on");
    assert.ok(env.findOne(spkBtnOn, '[data-i="speaker"]'), "expected active speaker icon when on");

    spkBtnOn.click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.listen, false);
    assert.equal(env.lowLatStopped.length, 1);

    // Volume slider change -> 180 -> setCallGain -> POST /api/call/media { call_id, action: "gain", target: "speaker", level: 180 }
    env.fetchCalls.length = 0;
    const slider = env.findOne(card, ".zcall-vol");
    slider.value = "180";
    slider.dispatchEvent({ type: "change" });
    await flushMicrotasks();
    const gainReq = env.fetchCalls.find((c) => c.url.startsWith("/api/call/media") && c.json && c.json.action === "gain");
    assert.ok(gainReq, "expected POST /api/call/media gain");
    assert.deepEqual(gainReq.json, {
      call_id: "1001",
      action: "gain",
      target: "speaker",
      level: 180,
    });
    assert.equal(env.hook.S.cm.gain.speaker, 180);

    // Volume slider input (debounced 120ms) -> 210
    const sliderAfter = env.findOne(card, ".zcall-vol");
    sliderAfter.value = "210";
    sliderAfter.dispatchEvent({ type: "input" });
    assert.equal(sliderAfter.title, "Âm lượng loa: 210%");
    assert.ok(env.fireTimersByDelay(120) >= 1, "expected 120ms debounce timer on volume input");
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.gain.speaker, 210);

    // Speaker gain === 0 and muted -> clicking speaker turns listen on AND restores gain to 100
    env.hook.S.cm.gain.speaker = 0;
    env.gainState.speaker = 0;
    env.hook.renderCallCard();
    env.fetchCalls.length = 0;
    env.findOne(card, '[data-ctrl="spk"]').click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.listen, true);
    const restoreReq = env.fetchCalls.find((c) => c.url.startsWith("/api/call/media") && c.json && c.json.action === "gain");
    assert.ok(restoreReq, "expected gain restore request when speaker unmuted from 0");
    assert.deepEqual(restoreReq.json, {
      call_id: "1001",
      action: "gain",
      target: "speaker",
      level: 100,
    });
    assert.equal(env.hook.S.cm.gain.speaker, 100);

    // Swap & Fullscreen when native video window is open -> emits IPC video_window_action
    assert.equal(env.hook.macVideoWinOpen(), true);
    env.ipcMessages.length = 0;
    env.findOne(card, '[data-ctrl="swap"]').click();
    env.findOne(card, '[data-ctrl="fs"]').click();
    assert.deepEqual(env.ipcMessages, [
      { type: "video_window_action", action: "swap" },
      { type: "video_window_action", action: "fullscreen" },
    ]);

    // Dock video window -> S.vv exists -> Swap calls setVideoSwap, Fullscreen calls toggleVideoFullscreen
    env.hook.dockMacVideoWindow();
    assert.equal(env.hook.macVideoWinOpen(), false);
    assert.ok(env.hook.S.vv, "expected inline S.vv when docked");
    assert.equal(env.hook.S.vv.swapped, false);
    env.findOne(card, '[data-ctrl="swap"]').click();
    assert.equal(env.hook.S.vv.swapped, true);
    assert.equal(env.hook.S.vv.el.classList.contains("swapped"), true);
    assert.equal(env.hook.S.vv.el.dataset.swap, "1");

    const fsBefore = env.hook.S.vv.zoom;
    env.findOne(card, '[data-ctrl="fs"]').click();
    assert.notEqual(env.hook.S.vv.zoom, fsBefore);
    assert.equal(env.hook.S.vv.expanded, true);

    // Device dropdown: mic menu shows Auto + enumerated devices, selecting USB mic restarts active mic with exact deviceId
    env.findOne(card, '[data-ctrl="mic"]').click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.bmic, true);

    env.findOne(card, '[data-pick="mic"]').click();
    await flushMicrotasks();
    const micMenu = env.findOne(card, '[data-kind="mic"] .zcall-menu');
    assert.ok(micMenu, "expected mic .zcall-menu to open");
    const micItems = env.findAll(micMenu, ".zcall-menu-item");
    assert.equal(micItems.length, 3, "expected Auto + 2 mic devices");
    assert.match(micItems[0].textContent, /Tự động/);
    assert.match(micItems[1].textContent, /MacBook Pro Microphone \(tích hợp\)/);
    assert.match(micItems[2].textContent, /USB Audio Mic \(USB\)/);

    env.gumCalls.length = 0;
    micItems[2].click();
    await flushMicrotasks();
    assert.equal(env.hook.devPref("mic"), "mic-usb");
    assert.equal(env.gumCalls.length, 1);
    assert.equal(env.gumCalls[0].audio.deviceId.exact, "mic-usb");

    // Device dropdown: cam menu + selecting USB cam restarts active cam with exact deviceId
    env.findOne(card, '[data-ctrl="cam"]').click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.bcam, true);

    env.findOne(card, '[data-pick="cam"]').click();
    await flushMicrotasks();
    const camMenu = env.findOne(card, '[data-kind="cam"] .zcall-menu');
    assert.ok(camMenu, "expected cam .zcall-menu to open");
    const camItems = env.findAll(camMenu, ".zcall-menu-item");
    assert.equal(camItems.length, 3);
    assert.match(camItems[2].textContent, /Logitech USB Webcam \(USB\)/);

    env.gumCalls.length = 0;
    camItems[2].click();
    await flushMicrotasks();
    assert.equal(env.hook.devPref("cam"), "cam-usb");
    assert.equal(env.gumCalls.length, 1);
    assert.equal(env.gumCalls[0].video.deviceId.exact, "cam-usb");

    // Hangup click -> calls endCall() -> POST /api/call/end
    env.fetchCalls.length = 0;
    env.findOne(card, '[data-ctrl="hang"]').click();
    await flushMicrotasks();
    const endReq = env.fetchCalls.find((c) => c.url.startsWith("/api/call/end"));
    assert.ok(endReq, "expected POST /api/call/end on hangup");
    assert.deepEqual(endReq.json, { call_id: "1001" });
  });

  it("1b. Main page macOS speaker falls back to Audio() when LowLat is absent", async () => {
    const activeCall = makeActiveVideoCall("1002");
    const env = createMainAppHarness({
      desktop: "macos",
      uid: "acc-1b",
      lowLat: false,
      mediaSetSinkId: true,
      getActive: () => activeCall,
    });
    await flushMicrotasks();

    env.hook.S.desktop = "macos";
    env.hook.S.calls.active = activeCall;
    env.hook.S.cm.id = "1002";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();

    env.findOne(env.getEl("callcard"), '[data-ctrl="spk"]').click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.listen, true);
    assert.equal(env.audioPlayCalls.length, 1);
    assert.equal(env.audioPlayCalls[0].src, "/api/call/audio/out/tok-1002");
    assert.equal(env.audioPlayCalls[0].sinkId, "spk-mac");

    env.findOne(env.getEl("callcard"), '[data-ctrl="spk"]').click();
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.listen, false);
    assert.equal(env.audioStopped.length, 1);
  });

  it("2. Speaker picker visibility strictly follows setSinkId support across LowLat/AudioContext and HTMLMediaElement/Audio", async () => {
    // 2a: LowLat.supported() === true, AudioContext.prototype lacks setSinkId -> false
    {
      const activeCall = makeActiveVideoCall("2001");
      const env = createMainAppHarness({
        desktop: "macos",
        lowLatSupported: true,
        audioCtxSetSinkId: false,
        mediaSetSinkId: true,
        getActive: () => activeCall,
      });
      await flushMicrotasks();
      env.hook.S.desktop = "macos";
      env.hook.S.calls.active = activeCall;
      env.hook.S.cm.id = "2001";
      env.hook.S.cm.loaded = true;
      env.hook.renderCallCard();

      assert.equal(env.hook.supportsSpeakerSinkSelect(), false);
      assert.equal(env.findOne(env.getEl("callcard"), '[data-pick="spk"]'), null);
    }

    // 2b: LowLat absent, HTMLMediaElement/Audio lack setSinkId -> false, and call-video.js keeps #cv-spk-pick.hidden === true
    {
      const activeCall = makeActiveVideoCall("2002");
      const env = createMainAppHarness({
        desktop: "macos",
        lowLat: false,
        audioCtxSetSinkId: false,
        mediaSetSinkId: false,
        getActive: () => activeCall,
      });
      await flushMicrotasks();
      env.hook.S.desktop = "macos";
      env.hook.S.calls.active = activeCall;
      env.hook.S.cm.id = "2002";
      env.hook.S.cm.loaded = true;
      env.hook.renderCallCard();

      assert.equal(env.hook.supportsSpeakerSinkSelect(), false);
      assert.equal(env.findOne(env.getEl("callcard"), '[data-pick="spk"]'), null);

      const cv = createCallVideoHarness({ audioCtxSetSinkId: false, mediaSetSinkId: false });
      await flushMicrotasks();
      cv.hook.applyControlState({ can_select_speaker: true, devices: { mic: [], cam: [], spk: [{ id: "spk-1", label: "Speaker" }] } });
      assert.equal(cv.getEl("cv-spk-pick").hidden, true);
    }

    // 2c: LowLat.supported() === true, AudioContext.prototype.setSinkId present -> true; renders [data-pick="spk"] & opens speaker menu
    {
      const activeCall = makeActiveVideoCall("2003");
      const env = createMainAppHarness({
        desktop: "macos",
        lowLatSupported: true,
        audioCtxSetSinkId: true,
        getActive: () => activeCall,
      });
      await flushMicrotasks();
      env.hook.S.desktop = "macos";
      env.hook.S.calls.active = activeCall;
      env.hook.S.cm.id = "2003";
      env.hook.S.cm.loaded = true;
      env.hook.renderCallCard();

      assert.equal(env.hook.supportsSpeakerSinkSelect(), true);
      const spkPick = env.findOne(env.getEl("callcard"), '[data-pick="spk"]');
      assert.ok(spkPick, "expected [data-pick=\"spk\"] when AudioContext.prototype.setSinkId exists");
      spkPick.click();
      await flushMicrotasks();
      const spkMenu = env.findOne(env.getEl("callcard"), '[data-kind="spk"] .zcall-menu');
      assert.ok(spkMenu, "expected speaker menu to open");
      assert.equal(env.findAll(spkMenu, ".zcall-menu-item").length, 3);

      const cv = createCallVideoHarness({ audioCtxSetSinkId: true, mediaSetSinkId: false });
      await flushMicrotasks();
      cv.hook.applyControlState({ can_select_speaker: true });
      assert.equal(cv.getEl("cv-spk-pick").hidden, false);
    }

    // 2d: !LowLat.supported(), HTMLMediaElement.prototype.setSinkId present -> true; renders [data-pick="spk"] & call-video shows #cv-spk-pick
    {
      const activeCall = makeActiveVideoCall("2004");
      const env = createMainAppHarness({
        desktop: "macos",
        lowLatSupported: false,
        audioCtxSetSinkId: false,
        mediaSetSinkId: true,
        getActive: () => activeCall,
      });
      await flushMicrotasks();
      env.hook.S.desktop = "macos";
      env.hook.S.calls.active = activeCall;
      env.hook.S.cm.id = "2004";
      env.hook.S.cm.loaded = true;
      env.hook.renderCallCard();

      assert.equal(env.hook.supportsSpeakerSinkSelect(), true);
      const spkPick = env.findOne(env.getEl("callcard"), '[data-pick="spk"]');
      assert.ok(spkPick);
      spkPick.click();
      await flushMicrotasks();
      assert.ok(env.findOne(env.getEl("callcard"), '[data-kind="spk"] .zcall-menu'));

      const cv = createCallVideoHarness({ audioCtxSetSinkId: false, mediaSetSinkId: true });
      await flushMicrotasks();
      cv.hook.applyControlState({ can_select_speaker: true });
      assert.equal(cv.getEl("cv-spk-pick").hidden, false);
    }
  });

  it("3. Voice call on macOS (type: 'user', video_rx: 0) renders data-mode='voice' without cam/swap/fs controls", async () => {
    const voiceCall = {
      call_id: "3001",
      thread_id: "peer-voice",
      peer: "Bạn Thoại",
      type: "user",
      status: "answered",
      answered_at: 1000,
      media: { settling: false, audio_token: "tok-3001", counters: { rtp_tx: 5, rtp_rx: 5, video_rx: 0 } },
    };
    const env = createMainAppHarness({ desktop: "macos", audioCtxSetSinkId: true, getActive: () => voiceCall });
    await flushMicrotasks();

    env.hook.S.desktop = "macos";
    env.hook.S.calls.active = voiceCall;
    env.hook.S.cm.id = "3001";
    env.hook.S.cm.loaded = true;
    env.hook.renderCallCard();

    const card = env.getEl("callcard");
    const bar = env.findOne(card, ".zcall-bar");
    assert.ok(bar);
    assert.equal(bar.getAttribute("data-mode"), "voice");

    assert.equal(env.findOne(bar, '[data-ctrl="cam"]'), null);
    assert.equal(env.findOne(bar, '[data-pick="cam"]'), null);
    assert.equal(env.findOne(bar, '[data-ctrl="swap"]'), null);
    assert.equal(env.findOne(bar, '[data-ctrl="fs"]'), null);

    assert.ok(env.findOne(bar, '[data-ctrl="mic"]'));
    assert.ok(env.findOne(bar, '[data-pick="mic"]'));
    assert.ok(env.findOne(bar, '[data-ctrl="spk"]'));
    assert.ok(env.findOne(bar, ".zcall-vol"));
    assert.ok(env.findOne(bar, '[data-ctrl="hang"]'));
  });

  it("4. Non-macOS browser and Windows render unified .zcall-bar.zcall-web-bar without removed .tgs.own/.gns/.devbox/.mac-call-mt", async () => {
    for (const desktop of ["", "windows"]) {
      const activeCall = makeActiveVideoCall("4001");
      const env = createMainAppHarness({ desktop, withIpc: false, getActive: () => activeCall });
      await flushMicrotasks();

      env.hook.S.desktop = desktop;
      env.hook.S.calls.active = activeCall;
      env.hook.S.cm.id = "4001";
      env.hook.S.cm.loaded = true;
      env.hook.renderCallCard();

      const card = env.getEl("callcard");
      const bar = env.findOne(card, ".zcall-bar.zcall-web-bar");
      assert.ok(bar, `desktop=${desktop || "browser"} must render .zcall-bar.zcall-web-bar`);
      assert.equal(env.findOne(card, ".mac-call-mt"), null, `desktop=${desktop || "browser"} must not render macOS-only bar`);
      assert.equal(env.findOne(card, ".tgs.own"), null, "removed .tgs.own grid must not render");
      assert.equal(env.findOne(card, ".gns"), null, "removed .gns +/- boxes must not render");
      assert.equal(env.findOne(card, ".devbox"), null, "removed .devbox must not render");
      for (const sel of ['[data-ctrl="mic"]', '[data-ctrl="cam"]', '[data-ctrl="spk"]', '[data-pick="mic"]', '[data-pick="cam"]', '[data-pick="spk"]', '[data-ctrl="hang"]']) {
        assert.ok(env.findOne(bar, sel), `expected ${sel} in .zcall-web-bar`);
      }
    }
  });

  it("5. Standalone call-video.html structure, ~3s auto-hide with hover/menu lock, and zero getUserMedia calls", async () => {
    const htmlSrc = fs.readFileSync(CALL_VIDEO_HTML_PATH, "utf8");
    assert.equal(/<script(?![^>]*\bsrc=)[^>]*>/i.test(htmlSrc), false, "call-video.html must have no inline <script>");
    for (const id of [
      "cv-dock-bar", "cv-mic", "cv-mic-pick", "cv-cam", "cv-cam-pick",
      "cv-spk", "cv-vol", "cv-spk-pick", "cv-swap", "cv-fs", "cv-hang",
    ]) {
      assert.match(htmlSrc, new RegExp(`id="${id}"`), `expected #${id} in call-video.html`);
    }
    for (const btnId of ["cv-mic", "cv-cam", "cv-spk"]) {
      const m = htmlSrc.match(new RegExp(`<button[^>]*id="${btnId}"[\\s\\S]*?</button>`));
      assert.ok(m, `expected <button id="${btnId}">`);
      assert.match(m[0], /class="[^"]*\bic-on\b[^"]*"/, `expected .ic-on SVG inside #${btnId}`);
      assert.match(m[0], /class="[^"]*\bic-off\b[^"]*"/, `expected .ic-off SVG inside #${btnId}`);
    }

    const activeCall5 = makeActiveVideoCall("501");
    const cv = createCallVideoHarness({
      search: "?call_id=501&account=acc9",
      fetch: async (u) => {
        if (u.startsWith("/api/calls")) {
          return { ok: true, status: 200, json: async () => ({ active: activeCall5, calls: [] }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    await flushMicrotasks();

    const stage = cv.getEl("cv-stage");
    const dockBar = cv.getEl("cv-dock-bar");

    // Initially visible
    assert.equal(stage.dataset.controls, "visible");
    assert.equal(stage.classList.contains("cv-controls-hidden"), false);

    // After 3000ms timer -> hidden
    assert.ok(cv.fireTimersByDelay(3000) >= 1);
    assert.equal(stage.dataset.controls, "hidden");
    assert.equal(stage.classList.contains("cv-controls-hidden"), true);

    // mousemove -> visible again & schedules fresh 3000ms timer
    stage.dispatchEvent({ type: "mousemove" });
    assert.equal(stage.dataset.controls, "visible");
    assert.equal(stage.classList.contains("cv-controls-hidden"), false);
    assert.ok(cv.fireTimersByDelay(3000) >= 1);
    assert.equal(stage.dataset.controls, "hidden");

    // pointermove -> visible again
    stage.dispatchEvent({ type: "pointermove" });
    assert.equal(stage.dataset.controls, "visible");
    assert.equal(stage.classList.contains("cv-controls-hidden"), false);

    // Hovering #cv-dock-bar prevents hideControls() from hiding controls
    dockBar.dispatchEvent({ type: "mouseenter" });
    cv.hook.hideControls();
    assert.equal(stage.dataset.controls, "visible");
    assert.equal(stage.classList.contains("cv-controls-hidden"), false);

    // Leaving #cv-dock-bar restarts 3000ms timer and allows hiding
    dockBar.dispatchEvent({ type: "mouseleave" });
    assert.ok(cv.fireTimersByDelay(3000) >= 1);
    assert.equal(stage.dataset.controls, "hidden");
    assert.equal(stage.classList.contains("cv-controls-hidden"), true);

    // Show again, open device menu -> hideControls() cannot hide controls; closing menu restarts 3000ms timer
    stage.dispatchEvent({ type: "mousemove" });
    assert.equal(stage.dataset.controls, "visible");
    cv.hook.toggleDeviceMenu("mic");
    cv.hook.hideControls();
    assert.equal(stage.dataset.controls, "visible");
    assert.equal(stage.classList.contains("cv-controls-hidden"), false);

    cv.hook.toggleDeviceMenu("mic");
    assert.ok(cv.fireTimersByDelay(3000) >= 1);
    assert.equal(stage.dataset.controls, "hidden");

    // keydown on stage wakes controls; Escape closes open device menu and restarts 3000ms timer
    stage.dispatchEvent({ type: "keydown", key: "ArrowRight" });
    assert.equal(stage.dataset.controls, "visible");
    cv.hook.toggleDeviceMenu("mic");
    assert.equal(cv.hook.S.openMenu, "mic");
    stage.dispatchEvent({ type: "keydown", key: "Escape" });
    assert.equal(cv.hook.S.openMenu, "");
    assert.ok(cv.fireTimersByDelay(3000) >= 1);
    assert.equal(stage.dataset.controls, "hidden");

    assert.equal(cv.getGumCalls(), 0, "call-video.js must never call getUserMedia");
  });

  it("6. True bidirectional IPC sync between app.js and call-video.js", async () => {
    let activeCall = makeActiveVideoCall("9001");
    let cv = null;
    let app = null;

    app = createMainAppHarness({
      desktop: "macos",
      uid: "acc-ipc",
      audioCtxSetSinkId: true,
      getActive: () => activeCall,
      onEndCall: () => { activeCall = null; },
      onIpc: (msg) => {
        if (!cv) return;
        if (msg.type === "sync_video_state") {
          cv.sandbox.__raloMacVideoState(msg.state);
        } else if (msg.type === "video_window_action") {
          cv.sandbox.__raloMacVideoUiAction(msg.action);
        }
      },
    });
    await flushMicrotasks();

    app.hook.S.desktop = "macos";
    app.hook.S.uid = "acc-ipc";
    app.hook.S.calls.active = activeCall;
    app.hook.S.cm.id = "9001";
    app.hook.S.cm.loaded = true;
    app.hook.renderCallCard();
    const callIpc = app.ipcMessages.filter((m) => m.type !== "set_notification_badge");
    assert.equal(callIpc[0].type, "open_video_window");

    cv = createCallVideoHarness({
      search: "?call_id=9001&account=acc-ipc",
      audioCtxSetSinkId: true,
      fetch: async (u) => {
        if (u.startsWith("/api/calls")) {
          return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: [] }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
      onIpc: (msg) => {
        if (msg.type === "call_control") {
          const { type: _omit, ...payload } = msg;
          app.sandbox.__raloMacVideoControl(payload);
        }
      },
    });
    await flushMicrotasks();

    // Init request_state synced initial state from app.js -> call-video.js
    assert.equal(cv.ipcMessages[0].type, "call_control");
    assert.equal(cv.ipcMessages[0].action, "request_state");
    assert.equal(cv.hook.S.ctrl.synced, true);
    assert.equal(cv.getEl("cv-mic").dataset.state, "off");
    assert.equal(cv.getEl("cv-cam").dataset.state, "off");
    assert.equal(cv.getEl("cv-vol").value, "100");
    assert.equal(cv.getEl("cv-spk-pick").hidden, false);

    // 6a. Clicking #cv-mic in call-video.js -> toggleBrowserMic in app.js -> syncs mic: true back
    cv.getEl("cv-mic").click();
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.bmic, true);
    assert.equal(cv.getEl("cv-mic").classList.contains("on"), true);
    assert.equal(cv.getEl("cv-mic").dataset.state, "on");

    // 6b. Clicking #cv-cam in call-video.js -> toggleBrowserCam in app.js -> syncs cam: true back
    cv.getEl("cv-cam").click();
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.bcam, true);
    assert.equal(cv.getEl("cv-cam").classList.contains("on"), true);
    assert.equal(cv.getEl("cv-cam").dataset.state, "on");

    // 6c. Changing #cv-vol to 150 in call-video.js -> changeGain in app.js -> syncs volume: 150 back
    cv.getEl("cv-vol").value = "150";
    cv.getEl("cv-vol").dispatchEvent({ type: "change" });
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.gain.speaker, 150);
    assert.equal(cv.hook.S.ctrl.volume, 150);
    assert.equal(cv.getEl("cv-vol").value, "150");

    // 6d. Picking a device in #cv-mic-menu in call-video.js -> setDevPref + restarts mic with deviceId.exact -> syncs selected.mic back
    cv.getEl("cv-mic-pick").click();
    await flushMicrotasks();
    const cvMicItems = cv.findAll(cv.getEl("cv-mic-menu"), ".zcall-menu-item");
    const usbMicItem = cvMicItems.find((b) => /USB Audio Mic/.test(b.textContent));
    assert.ok(usbMicItem, "expected USB Audio Mic option in #cv-mic-menu");

    app.gumCalls.length = 0;
    usbMicItem.click();
    await flushMicrotasks();
    assert.equal(app.hook.devPref("mic"), "mic-usb");
    assert.equal(app.gumCalls.length, 1);
    assert.equal(app.gumCalls[0].audio.deviceId.exact, "mic-usb");
    assert.equal(cv.hook.S.ctrl.selected.mic, "mic-usb");

    // 6e. Reverse direction: toggling mic/cam/gain on app.js #callcard pushes sync_video_state immediately
    const card = app.getEl("callcard");
    app.findOne(card, '[data-ctrl="mic"]').click();
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.bmic, false);
    assert.equal(cv.getEl("cv-mic").classList.contains("off"), true);
    assert.equal(cv.getEl("cv-mic").dataset.state, "off");

    app.findOne(card, '[data-ctrl="cam"]').click();
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.bcam, false);
    assert.equal(cv.getEl("cv-cam").classList.contains("off"), true);
    assert.equal(cv.getEl("cv-cam").dataset.state, "off");

    const appSlider = app.findOne(card, ".zcall-vol");
    appSlider.value = "220";
    appSlider.dispatchEvent({ type: "change" });
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.gain.speaker, 220);
    assert.equal(cv.getEl("cv-vol").value, "220");

    // 6f. Reverse direction: clicking swap & fs on app.js #callcard triggers setVideoSwap & toggleFullscreen in call-video.js
    assert.equal(cv.hook.S.swapped, false);
    app.findOne(card, '[data-ctrl="swap"]').click();
    assert.equal(cv.hook.S.swapped, true);
    assert.equal(cv.getEl("cv-box").classList.contains("swapped"), true);

    assert.equal(cv.hook.S.expanded, false);
    app.findOne(card, '[data-ctrl="fs"]').click();
    assert.equal(cv.hook.S.expanded, true);

    // 6f2. Sliding #cv-vol to 0 while speaker is active marks both main & video buttons off; clicking #cv-spk unmutes back to 100 in one click
    cv.getEl("cv-spk").click();
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.listen, true);
    assert.equal(cv.getEl("cv-spk").dataset.state, "on");

    cv.getEl("cv-vol").value = "0";
    cv.getEl("cv-vol").dispatchEvent({ type: "change" });
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.gain.speaker, 0);
    assert.equal(app.findOne(card, '[data-ctrl="spk"]').dataset.state, "off");
    assert.equal(cv.getEl("cv-spk").dataset.state, "off");

    cv.getEl("cv-spk").click();
    await flushMicrotasks();
    assert.equal(app.hook.S.cm.listen, true);
    assert.equal(app.hook.S.cm.gain.speaker, 100);
    assert.equal(app.findOne(card, '[data-ctrl="spk"]').dataset.state, "on");
    assert.equal(cv.getEl("cv-spk").dataset.state, "on");

    // 6g. Clicking #cv-hang in call-video.js -> calls endCall() -> POST /api/call/end in app.js
    app.fetchCalls.length = 0;
    cv.getEl("cv-hang").click();
    await flushMicrotasks();
    const hangReq = app.fetchCalls.find((c) => c.url.startsWith("/api/call/end"));
    assert.ok(hangReq, "expected POST /api/call/end in app.js when #cv-hang clicked");
    assert.deepEqual(hangReq.json, { call_id: "9001" });
    assert.equal(cv.getGumCalls(), 0);
  });
});
