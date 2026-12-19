"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const errorsJs = read("static/zalo/errors.js");
const emojiDataJs = read("static/zalo/emoji-data.js");
const emojiJs = read("static/zalo/emoji.js");
const aiChatJs = read("static/zalo/ai-chat.js");
const appJs = read("static/zalo/app.js");

const flush = async (ticks = 16) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function createQrVm(options = {}) {
  const byId = new Map();
  const fetchCalls = [];
  const getUserMediaCalls = [];
  const stoppedTracks = [];
  const bitmapCloses = [];
  let nowMs = 1766000000000;
  let nextTimerId = 1;
  const timers = new Map();

  function matchesCompound(el, comp) {
    if (!el || el.nodeType !== 1 || !comp) return false;
    let rest = comp;
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    while (rest.length > 0) {
      if (rest[0] === "#") {
        const m = rest.match(/^#([a-zA-Z0-9_-]+)/);
        if (!m || el.id !== m[1]) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === ".") {
        const m = rest.match(/^\.([a-zA-Z0-9_-]+)/);
        if (!m || !el.classList.contains(m[1])) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === "[") {
        const m = rest.match(/^\[([a-zA-Z0-9_-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/);
        if (!m) return false;
        const attr = m[1];
        const expected = m[2] ?? m[3] ?? m[4];
        if (expected !== undefined) {
          if (el.getAttribute(attr) !== expected) return false;
        } else if (!el.hasAttribute(attr)) {
          return false;
        }
        rest = rest.slice(m[0].length);
      } else {
        return false;
      }
    }
    return true;
  }

  function matchesSelector(el, sel) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    const groups = String(sel).split(",").map((s) => s.trim()).filter(Boolean);
    for (const grp of groups) {
      const tokens = grp.replace(/\s*>\s*/g, " > ").split(/\s+/).filter(Boolean);
      if (!tokens.length) continue;
      if (!matchesCompound(el, tokens[tokens.length - 1])) continue;
      let idx = tokens.length - 2;
      let cur = el.parentElement;
      let ok = true;
      while (idx >= 0) {
        if (tokens[idx] === ">") {
          idx--;
          if (idx < 0 || !cur || !matchesCompound(cur, tokens[idx])) { ok = false; break; }
          cur = cur.parentElement;
          idx--;
        } else {
          while (cur && !matchesCompound(cur, tokens[idx])) cur = cur.parentElement;
          if (!cur) { ok = false; break; }
          cur = cur.parentElement;
          idx--;
        }
      }
      if (ok) return true;
    }
    return false;
  }

  let rootEl = null;
  let bodyEl = null;

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const captureListeners = {};
    const bubbleListeners = {};
    const children = [];
    let elId = id || "";
    let val = "";
    const datasetStore = {};
    let isDisabled = false;
    const datasetProxy = new Proxy(datasetStore, {
      set(target, prop, value) {
        const s = String(value);
        target[prop] = s;
        const kebab = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        attrs[kebab] = s;
        return true;
      },
      deleteProperty(target, prop) {
        delete target[prop];
        const kebab = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        delete attrs[kebab];
        return true;
      },
    });

    const el = {
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "" },
      dataset: datasetProxy,
      children,
      files: [],
      srcObject: null,
      offsetWidth: 160,
      offsetHeight: 160,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      checked: false,
      get disabled() { return isDisabled; },
      set disabled(v) {
        isDisabled = Boolean(v);
        if (isDisabled && typeof doc !== "undefined" && doc && (doc.activeElement === el || el.contains(doc.activeElement))) {
          doc.activeElement = bodyEl;
        }
      },
      parentElement: null,
      parentNode: null,
      get id() { return elId; },
      set id(v) {
        elId = String(v || "");
        if (elId) { attrs.id = elId; byId.set(elId, el); }
        else delete attrs.id;
      },
      get value() { return val; },
      set value(v) { val = v == null ? "" : String(v); },
      get isConnected() {
        let cur = el;
        while (cur) {
          if (cur === rootEl) return true;
          cur = cur.parentNode;
        }
        return false;
      },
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
      get firstChild() { return children[0] || null; },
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
        if (k === "id") { elId = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "disabled") el.disabled = true;
        if (k === "value") val = s;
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
      },
      addEventListener(t, fn, opts) {
        const cap = opts === true || (opts && typeof opts === "object" && opts.capture);
        const map = cap ? captureListeners : bubbleListeners;
        (map[t] = map[t] || []).push(fn);
      },
      removeEventListener(t, fn, opts) {
        const cap = opts === true || (opts && typeof opts === "object" && opts.capture);
        const map = cap ? captureListeners : bubbleListeners;
        map[t] = (map[t] || []).filter((f) => f !== fn);
      },
      dispatchEvent(e) {
        const evType = e && e.type;
        let stopped = false;
        let immediateStopped = false;
        let defaultPrevented = false;
        const ev = Object.assign({
          bubbles: true,
          target: el,
          currentTarget: el,
          get defaultPrevented() { return defaultPrevented; },
          preventDefault() { defaultPrevented = true; },
          stopPropagation() { stopped = true; },
          stopImmediatePropagation() { stopped = true; immediateStopped = true; },
        }, e || {});

        const nodePath = [];
        let cur = el;
        while (cur) {
          nodePath.push(cur);
          cur = cur.parentNode;
        }
        for (let i = nodePath.length - 1; i >= 0 && !stopped; i--) {
          const node = nodePath[i];
          const list = node._captureListeners && node._captureListeners[evType];
          if (!list || !list.length) continue;
          ev.currentTarget = node;
          for (const fn of [...list]) {
            fn.call(node, ev);
            if (immediateStopped) break;
          }
        }
        for (let i = 0; i < nodePath.length && !stopped; i++) {
          if (i > 0 && ev.bubbles === false) break;
          const node = nodePath[i];
          const list = node._bubbleListeners && node._bubbleListeners[evType];
          if (!list || !list.length) continue;
          ev.currentTarget = node;
          for (const fn of [...list]) {
            fn.call(node, ev);
            if (immediateStopped) break;
          }
        }
        return !defaultPrevented;
      },
      click() { el.dispatchEvent({ type: "click", bubbles: true }); },
      append(...cs) {
        for (const c of cs) {
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType === 11) {
            for (const fc of c.children) {
              if (fc && fc.nodeType) { fc.parentElement = el; fc.parentNode = el; }
              children.push(fc);
            }
            c.children = [];
          } else if (c.nodeType) {
            if (c.parentNode && c.parentNode !== el && Array.isArray(c.parentNode.children)) {
              const oldIdx = c.parentNode.children.indexOf(c);
              if (oldIdx >= 0) c.parentNode.children.splice(oldIdx, 1);
            }
            c.parentElement = el;
            c.parentNode = el;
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
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType) { c.parentElement = el; c.parentNode = el; }
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(newNode, refNode) {
        if (!newNode) return newNode;
        if (!refNode) { el.append(newNode); return newNode; }
        const idx = children.indexOf(refNode);
        if (idx < 0) { el.append(newNode); return newNode; }
        if (newNode.nodeType) { newNode.parentElement = el; newNode.parentNode = el; }
        children.splice(idx, 0, newNode);
        return newNode;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) {
          if (typeof doc !== "undefined" && doc && c && c.contains && c.contains(doc.activeElement)) {
            doc.activeElement = bodyEl;
          }
          children.splice(idx, 1);
          if (c && c.nodeType) { c.parentElement = null; c.parentNode = null; }
        }
        return c;
      },
      replaceChildren(...cs) {
        for (const old of children) {
          if (typeof doc !== "undefined" && doc && old && old.contains && old.contains(doc.activeElement)) {
            doc.activeElement = bodyEl;
          }
          if (old && old.nodeType) { old.parentElement = null; old.parentNode = null; }
        }
        children.length = 0;
        el.append(...cs);
      },
      replaceWith(next) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          el.parentNode = null;
          el.parentElement = null;
          if (next && next.nodeType) { next.parentNode = p; next.parentElement = p; }
          p.children.splice(idx, 0, next);
        }
      },
      after() {},
      remove() {
        if (typeof doc !== "undefined" && doc && el.contains(doc.activeElement)) {
          doc.activeElement = bodyEl;
        }
        const p = el.parentNode;
        if (p && Array.isArray(p.children)) {
          const idx = p.children.indexOf(el);
          if (idx >= 0) p.children.splice(idx, 1);
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      focus() { if (!isDisabled && typeof doc !== "undefined" && doc) doc.activeElement = el; },
      blur() { if (doc.activeElement === el) doc.activeElement = bodyEl; },
      play() { return Promise.resolve(); },
      setSelectionRange() {},
      scrollIntoView() {},
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 16, right: 116, top: 16, bottom: 46, width: 100, height: 30 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const directOnly = sel.startsWith(":scope > ");
        const cleanSel = directOnly ? sel.slice(":scope > ".length) : sel;
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchesSelector(c, cleanSel)) out.push(c);
            if (!directOnly) walk(c);
          }
        };
        walk(el);
        return out;
      },
      _captureListeners: captureListeners,
      _bubbleListeners: bubbleListeners,
    };
    if (id) { attrs.id = id; byId.set(id, el); }
    return el;
  }

  rootEl = makeEl("", "html");
  bodyEl = makeEl("", "body");
  rootEl.append(bodyEl);

  const doc = {
    documentElement: rootEl,
    body: bodyEl,
    activeElement: bodyEl,
    hidden: false,
    title: "Ralo",
    execCommand: () => true,
    getElementById(id) {
      if (!id) return null;
      const walk = (n) => {
        for (const c of n.children || []) {
          if (!c || c.nodeType !== 1) continue;
          if (c.id === id) return c;
          const hit = walk(c);
          if (hit) return hit;
        }
        return null;
      };
      return walk(rootEl);
    },
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
    createDocumentFragment: () => makeEl("", "#fragment"),
    querySelector: (sel) => rootEl.querySelector(sel),
    querySelectorAll: (sel) => (sel === "[data-i]" ? [] : rootEl.querySelectorAll(sel)),
    addEventListener: (t, fn, opts) => bodyEl.addEventListener(t, fn, opts),
    removeEventListener: (t, fn, opts) => bodyEl.removeEventListener(t, fn, opts),
    dispatchEvent: (e) => bodyEl.dispatchEvent(e),
  };

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "dot-discover", "dot-timeline",
    "btn-me-tab", "btn-features", "dot-notifications", "btn-cog",
    "listcol", "q", "btn-reload", "btn-list-qr", "btn-list-plus", "chips", "list", "list-foot",
    "session-badges", "session-badge-pc", "session-badge-phone",
    "mainpane", "pane-empty", "empty-note", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-chat-search", "btn-call", "btn-video", "btn-info", "btn-report",
    "chat-search", "chat-search-in", "chat-search-count", "chat-search-more", "chat-search-prev", "chat-search-next", "chat-search-close",
    "chat-notice", "msgs-stage", "msgs", "btn-scroll-bottom", "scroll-down-badge", "selbar", "composer",
    "file-in", "img-in", "btn-ttl", "ttl-chip", "btn-auto-delete", "btn-more", "btn-img", "btn-attach",
    "btn-sticker", "btn-rec", "btn-quickmsg", "btn-thread-svc", "btn-ai-assist",
    "ttl-pop", "ttl-close", "tu-xoa-sau", "ttl-apply", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like",
    "emoji", "stickers", "mentions",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-cloud", "cloud-sub", "cloud-page",
    "pane-feed", "feed-sub", "feed-page", "btn-feed-refresh",
    "pane-notifications", "notif-sub", "notif-page", "btn-notif-refresh",
    "pane-discover", "discover-page", "pane-timeline", "timeline-sub", "btn-timeline-bell", "dot-timeline-bell", "btn-timeline-refresh", "timeline-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-switch", "qr-choose", "qr-web", "qr-pc", "qr-mobile", "qr-scan",
    "qr-client-badge", "qr-slot", "qr-status", "qr-back", "qr-again", "qr-add-host", "toast",
  ]) {
    const tag = id.startsWith("btn-") ? "button" : "div";
    const node = makeEl(id, tag);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("btn-more").setAttribute("data-pop", "1");
  byId.get("btn-ai-assist").setAttribute("data-pop", "1");
  byId.get("btn-features").setAttribute("data-pop", "1");
  byId.get("msg-in").setAttribute("data-placeholder", "Tin nhắn");

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const headMain = makeEl("", "div");
  headMain.className = "head-main";
  headMain.append(byId.get("chat-name"), byId.get("chat-sub"));
  chatHead.append(byId.get("chat-back"), byId.get("chat-av"), headMain, byId.get("btn-chat-search"), byId.get("btn-call"), byId.get("btn-video"), byId.get("btn-info"), byId.get("btn-report"));

  const cinputEl = makeEl("", "div");
  cinputEl.className = "cinput";
  cinputEl.append(byId.get("btn-font"), byId.get("msg-in"), byId.get("btn-emoji"), byId.get("btn-send"), byId.get("btn-like"), byId.get("emoji"), byId.get("stickers"), byId.get("mentions"));

  const ctoolsEl = makeEl("", "div");
  ctoolsEl.className = "ctools";
  ctoolsEl.append(byId.get("btn-ttl"), byId.get("btn-auto-delete"), byId.get("btn-more"), byId.get("btn-img"), byId.get("btn-attach"), byId.get("btn-sticker"), byId.get("btn-rec"), byId.get("btn-quickmsg"), byId.get("btn-thread-svc"), byId.get("btn-ai-assist"));
  byId.get("btn-ttl").append(byId.get("ttl-chip"));
  byId.get("ttl-pop").append(byId.get("ttl-close"), byId.get("tu-xoa-sau"), byId.get("ttl-apply"));
  byId.get("composer").append(byId.get("file-in"), byId.get("img-in"), ctoolsEl, byId.get("ttl-pop"), cinputEl);

  byId.get("msgs-stage").append(byId.get("msgs"), byId.get("btn-scroll-bottom"));
  byId.get("btn-scroll-bottom").append(byId.get("scroll-down-badge"));
  byId.get("pane-chat").append(chatHead, byId.get("chat-search"), byId.get("chat-notice"), byId.get("msgs-stage"), byId.get("selbar"), byId.get("composer"));
  byId.get("chat-search").append(byId.get("chat-search-in"), byId.get("chat-search-count"), byId.get("chat-search-more"), byId.get("chat-search-prev"), byId.get("chat-search-next"), byId.get("chat-search-close"));

  const searchbar = makeEl("", "div");
  searchbar.className = "searchbar";
  searchbar.append(byId.get("q"), byId.get("btn-reload"), byId.get("btn-list-qr"), byId.get("btn-list-plus"));
  byId.get("listcol").append(searchbar, byId.get("chips"), byId.get("list"), byId.get("list-foot"));
  byId.get("list-foot").append(byId.get("session-badges"));
  byId.get("session-badges").append(byId.get("session-badge-pc"), byId.get("session-badge-phone"));

  byId.get("rail").append(byId.get("me-btn"), byId.get("dot-chats"), byId.get("dot-calls"), byId.get("dot-watch"), byId.get("dot-discover"), byId.get("dot-timeline"), byId.get("btn-me-tab"), byId.get("btn-features"), byId.get("dot-notifications"), byId.get("btn-cog"));

  byId.get("pane-contacts").append(byId.get("contacts-title"), byId.get("contacts-page"));
  byId.get("pane-calls").append(byId.get("calls-sub"), byId.get("calls-page"));
  byId.get("pane-watch").append(byId.get("watch-sub"), byId.get("watch-page"));
  byId.get("pane-services").append(byId.get("svc-title"), byId.get("svc-sub"), byId.get("svc-page"));
  byId.get("pane-cloud").append(byId.get("cloud-sub"), byId.get("cloud-page"));
  byId.get("pane-feed").append(byId.get("feed-sub"), byId.get("feed-page"), byId.get("btn-feed-refresh"));
  byId.get("pane-notifications").append(byId.get("notif-sub"), byId.get("notif-page"), byId.get("btn-notif-refresh"));
  byId.get("pane-discover").append(byId.get("discover-page"));
  byId.get("pane-timeline").append(byId.get("timeline-sub"), byId.get("btn-timeline-bell"), byId.get("dot-timeline-bell"), byId.get("btn-timeline-refresh"), byId.get("timeline-page"));
  byId.get("pane-settings").append(byId.get("set-page"));

  byId.get("qr-choose").append(byId.get("qr-web"), byId.get("qr-pc"), byId.get("qr-mobile"));
  byId.get("qr-scan").append(byId.get("qr-client-badge"), byId.get("qr-slot"), byId.get("qr-status"), byId.get("qr-back"), byId.get("qr-again"));
  byId.get("qr").append(byId.get("qr-switch"), byId.get("qr-choose"), byId.get("qr-scan"), byId.get("qr-add-host"));

  byId.get("mainpane").append(
    byId.get("pane-empty"), byId.get("pane-chat"), byId.get("pane-contacts"), byId.get("pane-calls"),
    byId.get("pane-watch"), byId.get("pane-services"), byId.get("pane-cloud"), byId.get("pane-feed"),
    byId.get("pane-notifications"), byId.get("pane-discover"), byId.get("pane-timeline"), byId.get("pane-settings")
  );
  byId.get("app").append(byId.get("rail"), byId.get("listcol"), byId.get("mainpane"), byId.get("info"), byId.get("vidwin"), byId.get("callcard"));
  bodyEl.append(byId.get("app"), byId.get("qr"), byId.get("toast"));
  byId.get("toast").hidden = true;
  byId.get("qr").hidden = true;

  let hooks = null;
  const winListeners = {};
  const ctx = {
    window: null,
    self: null,
    innerWidth: options.innerWidth || 1024,
    innerHeight: options.innerHeight || 768,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: {
      state: null,
      replaceState() {},
      pushState() {},
      back() {},
    },
    navigator: {
      platform: "Linux",
      userAgent: "Mozilla/5.0",
      clipboard: { writeText: async () => {} },
      mediaDevices: options.mediaDevices !== undefined ? options.mediaDevices : {
        async getUserMedia(constraints) {
          getUserMediaCalls.push(constraints);
          if (options.getUserMediaError) throw options.getUserMediaError;
          const track = {
            kind: "video",
            stop() { stoppedTracks.push(this); },
          };
          return {
            _tracks: [track],
            getTracks() { return this._tracks; },
          };
        },
      },
    },
    BarcodeDetector: options.BarcodeDetector,
    createImageBitmap: Object.prototype.hasOwnProperty.call(options, "createImageBitmap")
      ? options.createImageBitmap
      : (options.BarcodeDetector ? async (file) => ({
          _file: file,
          close() { bitmapCloses.push(file); },
        }) : undefined),
    Image: options.Image,
    open: () => null,
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    localStorage: {
      _map: new Map(),
      getItem(k) { return this._map.has(k) ? this._map.get(k) : null; },
      setItem(k, v) { this._map.set(k, String(v)); },
    },
    performance: { now: () => nowMs },
    confirm: () => true,
    prompt: () => null,
    Blob: class MockBlob {},
    URL: Object.assign(function MockURL(u) { return new URL(u); }, {
      createObjectURL: options.createObjectURL || (() => "blob:mock-1"),
      revokeObjectURL: options.revokeObjectURL || (() => {}),
    }),
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      const cleanUrl = urlStr.split("?")[0];
      let parsedBody = null;
      if (init && typeof init.body === "string") {
        try { parsedBody = JSON.parse(init.body); } catch (_) { parsedBody = init.body; }
      }
      fetchCalls.push({ url: urlStr, cleanUrl, method: (init && init.method) || "GET", body: parsedBody });
      if (typeof options.fetchHandler === "function") {
        const custom = await options.fetchHandler(cleanUrl, init, parsedBody, urlStr);
        if (custom !== undefined) {
          const status = custom && typeof custom._status === "number" ? custom._status : 200;
          const payload = custom && custom._body !== undefined ? custom._body : custom;
          return {
            ok: status >= 200 && status < 300,
            status,
            headers: { get: () => "application/json" },
            json: async () => payload,
            text: async () => JSON.stringify(payload),
          };
        }
      }
      if (cleanUrl === "/api/status") {
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => ({ error: "test_skip" }),
          text: async () => '{"error":"test_skip"}',
        };
      }
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ ok: true }),
        text: async () => '{"ok":true}',
      };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    CSS: { escape: (x) => String(x) },
    URLSearchParams,
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, fireAt: nowMs + Math.max(0, Number(ms) || 0) });
      return id;
    },
    clearTimeout: (id) => { timers.delete(id); },
    setInterval: () => 1,
    clearInterval() {},
    addEventListener(t, fn) { (winListeners[t] = winListeners[t] || []).push(fn); },
    removeEventListener(t, fn) { winListeners[t] = (winListeners[t] || []).filter((f) => f !== fn); },
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: doc,
    console,
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsJs, ctx, { filename: "static/zalo/errors.js" });
  vm.runInContext(emojiDataJs, ctx, { filename: "static/zalo/emoji-data.js" });
  vm.runInContext(emojiJs, ctx, { filename: "static/zalo/emoji.js" });
  vm.runInContext(aiChatJs, ctx, { filename: "static/zalo/ai-chat.js" });
  vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });

  const sessionMode = options.sessionMode || "mobile";
  hooks.S.uid = "100";
  hooks.S.status = sessionMode === "mobile"
    ? { session_mode: "mobile", uid: "100", login: true, sessions: { pc_web: { logged_in: false }, phone: { logged_in: true, connected: true, uid: 100 } } }
    : { session_mode: "pc", uid: "100", login: true, sessions: { pc_web: { logged_in: true, connected: true, uid: 100 }, phone: { logged_in: false } } };

  function advanceTimers(ms) {
    const target = nowMs + ms;
    while (true) {
      let next = null;
      for (const t of timers.values()) {
        if (t.fireAt <= target && (!next || t.fireAt < next.fireAt || (t.fireAt === next.fireAt && t.id < next.id))) {
          next = t;
        }
      }
      if (!next) break;
      timers.delete(next.id);
      nowMs = Math.max(nowMs, next.fireAt);
      next.fn();
    }
    nowMs = target;
  }

  return {
    hooks,
    byId,
    doc,
    ctx,
    fetchCalls,
    getUserMediaCalls,
    stoppedTracks,
    bitmapCloses,
    timers,
    advanceTimers,
  };
}

function findButtonByText(root, label) {
  return root.querySelectorAll("button").find((b) => b.textContent.includes(label)) || null;
}

test("1. classifyScannedQr phân loại đúng ztoken đăng nhập, URL /qr/l?tk=, URL, số điện thoại, vCard, văn bản và chuỗi rỗng", () => {
  const env = createQrVm();
  const { classifyScannedQr, parseQrLoginUrl } = env.hooks;

  assert.equal(typeof parseQrLoginUrl, "function");
  assert.deepEqual({ ...classifyScannedQr("   ") }, { kind: "empty", value: "" });
  assert.deepEqual({ ...classifyScannedQr("Z123456@Abc_def!") }, { kind: "qr_login", value: "Z123456@Abc_def!" });
  assert.deepEqual({ ...classifyScannedQr("  Z123456@Abc_def!  ") }, { kind: "text", value: "  Z123456@Abc_def!  " });
  assert.equal(classifyScannedQr(" ".repeat(4096) + "Z1@a").kind, "text");
  assert.equal(classifyScannedQr("Z1@" + "a".repeat(4096)).kind, "text");

  assert.deepEqual(
    { ...classifyScannedQr("https://zaloapp.com/qr/l?v=1&tk=abc123") },
    { kind: "qr_login", value: "https://zaloapp.com/qr/l?v=1&tk=abc123", tk: "abc123" }
  );
  assert.deepEqual(
    { ...classifyScannedQr("http://zalo.me/qr/l?tk=xyz") },
    { kind: "qr_login", value: "http://zalo.me/qr/l?tk=xyz", tk: "xyz" }
  );
  assert.deepEqual(
    { ...classifyScannedQr("https://qr.zalo.me/qr/l?tk=sub1") },
    { kind: "qr_login", value: "https://qr.zalo.me/qr/l?tk=sub1", tk: "sub1" }
  );
  assert.deepEqual(
    { ...classifyScannedQr("https://zaloapp.com/qr/l/?tk=sub1") },
    { kind: "qr_login", value: "https://zaloapp.com/qr/l/?tk=sub1", tk: "sub1" }
  );

  for (const rejectedUrl of [
    "https://evil.com/qr/l?tk=abc",
    "https://fakezaloapp.com/qr/l?tk=abc",
    "https://zaloapp.com.evil.com/qr/l?tk=abc",
    "https://zaloapp.com/qr/l?v=1",
    "https://zaloapp.com/qr/l?tk=",
    "https://zaloapp.com/qr/p/123?tk=abc",
    "https://zaloapp.com:443/qr/l?tk=abc",
    "https://zaloapp.com:8443/qr/l?tk=abc",
    "http://zalo.me:80/qr/l?tk=abc",
    "https://user@zaloapp.com/qr/l?tk=abc",
    "https://user:pass@zaloapp.com/qr/l?tk=abc",
    "https://@zaloapp.com/qr/l?tk=abc",
    "https://zaloapp.com/qr/l?tk=abc%20def",
    "https://zaloapp.com/qr/l?tk=" + "a".repeat(4100),
  ]) {
    assert.equal(parseQrLoginUrl(rejectedUrl), null, `parseQrLoginUrl phải từ chối: ${rejectedUrl}`);
    const classified = classifyScannedQr(rejectedUrl);
    assert.notEqual(classified.kind, "qr_login", `Không được coi là qr_login: ${rejectedUrl}`);
    assert.equal(classified.kind, "url", `URL bị từ chối phải rơi về url thường: ${rejectedUrl}`);
  }
  assert.deepEqual(
    { ...classifyScannedQr("  https://zaloapp.com/qr/l?tk=abc  ") },
    { kind: "text", value: "  https://zaloapp.com/qr/l?tk=abc  " }
  );
  assert.equal(parseQrLoginUrl("https://zaloapp.com/qr/l?tk=" + "a".repeat(1025)), null);

  assert.deepEqual({ ...classifyScannedQr("https://example.com/a?x=1") }, { kind: "url", value: "https://example.com/a?x=1" });
  assert.deepEqual({ ...classifyScannedQr("  https://example.com/a?x=1  ") }, { kind: "url", value: "https://example.com/a?x=1" });
  assert.deepEqual({ ...classifyScannedQr("tel:+84901234567") }, { kind: "phone", value: "+84901234567" });
  assert.deepEqual({ ...classifyScannedQr("  tel:+84901234567  ") }, { kind: "phone", value: "+84901234567" });
  assert.deepEqual({ ...classifyScannedQr("0901 234 567") }, { kind: "phone", value: "0901 234 567" });
  assert.deepEqual({ ...classifyScannedQr("  0901 234 567  ") }, { kind: "phone", value: "0901 234 567" });
  assert.deepEqual({ ...classifyScannedQr("BEGIN:VCARD\nFN:An\nEND:VCARD") }, { kind: "vcard", value: "BEGIN:VCARD\nFN:An\nEND:VCARD" });
  assert.deepEqual({ ...classifyScannedQr("  \nBEGIN:VCARD\nFN:An\nEND:VCARD\n  ") }, { kind: "vcard", value: "BEGIN:VCARD\nFN:An\nEND:VCARD" });
  assert.deepEqual({ ...classifyScannedQr("Xin chao Ralo") }, { kind: "text", value: "Xin chao Ralo" });
});

test("2. errors.js chứa đủ thông báo tiếng Việt cho mã lỗi quét và xác nhận QR đăng nhập", () => {
  const env = createQrVm();
  const codes = [
    "chi_ho_tro_phien_dien_thoai",
    "qr_khong_duoc_rong",
    "qr_phai_la_chuoi",
    "qr_qua_dai",
    "qr_khong_dung_dinh_dang",
    "qr_token_khong_duoc_rong",
    "qr_token_phai_la_chuoi",
    "qr_token_qua_dai",
    "qr_token_khong_hop_le",
    "dong_y_phai_la_bool",
    "chua_ho_tro_giai_ma_qr_dang_nhap",
    "chua_ho_tro_xac_nhan_qr_dang_nhap",
    "chua_ho_tro_tra_cuu_thiet_bi_qr_dang_nhap",
  ];
  for (const code of codes) {
    const msg = env.ctx.RaloErrors.text(code);
    assert.ok(msg && msg !== code, `Thiếu thông báo cho ${code}`);
    assert.notEqual(msg, "Chưa thực hiện được thao tác. Vui lòng thử lại.", `Mã ${code} bị rơi về thông báo mặc định`);
    assert.equal(/zalo/i.test(msg), false, `Thông báo ${code} không được chứa từ bị cấm`);
  }
});

test("3. Mở từ #btn-list-plus và #personal-qr gọi getUserMedia môi trường sau; đóng / Esc dừng camera và trả focus", async () => {
  const env = createQrVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_q_r") return { "100": "data:image/png;base64,AAAA" };
      return undefined;
    },
  });

  // Mở từ #btn-list-plus (cả chế độ thường và phoneChats)
  const plusBtn = env.byId.get("btn-list-plus");
  plusBtn.click();
  let pop = env.doc.querySelector(".pop");
  assert.ok(pop);
  findButtonByText(pop, "Quét mã QR").click();
  await flush();

  let dlg = env.doc.getElementById("qr-scan-dlg");
  assert.ok(dlg);
  assert.equal(env.getUserMediaCalls.length, 1);
  assert.deepEqual(JSON.parse(JSON.stringify(env.getUserMediaCalls[0])), { video: { facingMode: "environment" }, audio: false });
  const videoEl = dlg.querySelector("video.qr-scan-video");
  assert.ok(videoEl);
  assert.ok(videoEl.srcObject);

  // Bấm Escape đóng #qr-scan-dlg và dừng track camera
  const handled = env.hooks.handleGlobalEscape({ preventDefault() {} });
  assert.equal(handled, true);
  assert.equal(env.doc.getElementById("qr-scan-dlg"), null);
  assert.equal(env.stoppedTracks.length, 1);
  assert.equal(videoEl.srcObject, null);
  assert.equal(env.doc.activeElement, plusBtn);

  // Mở qua #personal-qr -> nút "Quét mã QR"
  const qrBtn = env.byId.get("btn-list-qr");
  qrBtn.click();
  await flush();
  const personalQr = env.doc.getElementById("personal-qr");
  assert.ok(personalQr);
  findButtonByText(personalQr, "Quét mã QR").click();
  await flush();

  assert.equal(env.doc.getElementById("personal-qr"), null);
  dlg = env.doc.getElementById("qr-scan-dlg");
  assert.ok(dlg);
  assert.equal(env.getUserMediaCalls.length, 2);

  dlg._close();
  assert.equal(env.doc.getElementById("qr-scan-dlg"), null);
  assert.equal(env.stoppedTracks.length, 2);
  assert.equal(env.doc.activeElement, qrBtn);

  // Chế độ phoneChats cũng có "Quét mã QR" trong menu +
  env.doc.documentElement.dataset.bp = "phone";
  env.hooks.S.tab = "chats";
  plusBtn.click();
  pop = env.doc.querySelector(".pop");
  assert.ok(findButtonByText(pop, "Quét mã QR"));
  findButtonByText(pop, "Quét mã QR").click();
  await flush();
  assert.ok(env.doc.getElementById("qr-scan-dlg"));
  env.doc.getElementById("qr-scan-dlg")._close(false);
});

test("4. Phiên Điện thoại + BarcodeDetector quét mã đăng nhập: gọi /decode, hiển thị thiết bị, xác nhận Đăng nhập / Từ chối và báo lỗi 501", async () => {
  let detectedPayload = "Z123456@Abc_def!";
  let decodeMode = "ok";
  class FakeBarcodeDetector {
    async detect() {
      return detectedPayload ? [{ rawValue: detectedPayload }] : [];
    }
  }

  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    fetchHandler: async (cleanUrl, _init, body) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        if (decodeMode === "501") {
          return {
            _status: 501,
            _body: { ok: false, error: "chua_ho_tro_giai_ma_qr_dang_nhap", message: "Máy chủ chưa bật giải mã QR đăng nhập." },
          };
        }
        return {
          ok: true,
          qr_token: "tok-999",
          thiet_bi: { ten: "Chrome trên Linux", loai: "Web", vi_tri: "Hà Nội" },
        };
      }
      if (cleanUrl === "/api/mobile/qr_login/confirm") {
        return {
          ok: true,
          message: body.dong_y ? "Đã đăng nhập thiết bị mới" : "Đã từ chối đăng nhập",
        };
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-qr"));
  await flush();
  env.advanceTimers(260);
  await flush();

  const decodeCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/decode");
  assert.equal(decodeCalls.length, 1);
  assert.deepEqual(decodeCalls[0].body, { account: "100", qr: "Z123456@Abc_def!" });
  assert.equal(env.stoppedTracks.length, 1);

  const dlg = env.doc.getElementById("qr-scan-dlg");
  assert.match(dlg.textContent, /Chrome trên Linux/);
  assert.match(dlg.textContent, /Web/);
  assert.match(dlg.textContent, /Hà Nội/);

  // Bấm "Đăng nhập" -> dong_y: true
  findButtonByText(dlg, "Đăng nhập").click();
  await flush();
  let confirmCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/confirm");
  assert.equal(confirmCalls.length, 1);
  assert.deepEqual(confirmCalls[0].body, { account: "100", qr_token: "tok-999", dong_y: true });
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /Đã đăng nhập/);

  // Quét lại và bấm "Từ chối" -> dong_y: false
  findButtonByText(dlg, "Quét lại").click();
  await flush();
  env.advanceTimers(260);
  await flush();
  findButtonByText(dlg, "Từ chối").click();
  await flush();
  confirmCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/confirm");
  assert.equal(confirmCalls.length, 2);
  assert.deepEqual(confirmCalls[1].body, { account: "100", qr_token: "tok-999", dong_y: false });
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /Đã từ chối/);

  // Trường hợp /decode trả về 501
  decodeMode = "501";
  findButtonByText(dlg, "Quét lại").click();
  await flush();
  env.advanceTimers(260);
  await flush();
  const statusEl = dlg.querySelector(".qr-scan-status");
  assert.ok(statusEl.classList.contains("is-err"));
  assert.match(statusEl.textContent, /Máy chủ chưa bật giải mã QR đăng nhập/);
  dlg._close(false);
});

test("5. Thiếu BarcodeDetector hiện thông báo rõ ràng + input ảnh, chọn ảnh báo chưa hỗ trợ không văng lỗi", async () => {
  const env = createQrVm({ sessionMode: "mobile", BarcodeDetector: undefined });

  env.hooks.openQrScanner(env.byId.get("btn-list-plus"));
  await flush();

  const dlg = env.doc.getElementById("qr-scan-dlg");
  assert.ok(dlg);
  const statusEl = dlg.querySelector(".qr-scan-status");
  assert.match(statusEl.textContent, /BarcodeDetector/);

  const fileInput = dlg.querySelector("input.qr-scan-file");
  assert.ok(fileInput);
  assert.equal(fileInput.getAttribute("type"), "file");
  assert.equal(fileInput.getAttribute("accept"), "image/*");

  fileInput.files = [{ name: "sample.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();

  assert.ok(statusEl.classList.contains("is-err"));
  assert.match(statusEl.textContent, /chưa hỗ trợ giải mã QR từ ảnh/i);
  dlg._close(false);
});

test("6. Mã QR không phải đăng nhập (URL, SĐT, vCard) hiển thị đúng loại & hành động, không gọi /decode", async () => {
  let payload = "https://example.com/path";
  class FakeBarcodeDetector {
    async detect() {
      return [{ rawValue: payload }];
    }
  }
  const env = createQrVm({ sessionMode: "mobile", BarcodeDetector: FakeBarcodeDetector });

  env.hooks.openQrScanner(env.byId.get("btn-list-plus"));
  await flush();
  env.advanceTimers(260);
  await flush();

  const dlg = env.doc.getElementById("qr-scan-dlg");
  assert.match(dlg.querySelector(".qr-scan-raw").textContent, /https:\/\/example\.com\/path/);
  assert.ok(findButtonByText(dlg, "Mở liên kết"));

  // SĐT
  payload = "tel:0901234567";
  findButtonByText(dlg, "Quét lại").click();
  await flush();
  env.advanceTimers(260);
  await flush();
  assert.match(dlg.querySelector(".qr-scan-raw").textContent, /0901234567/);
  assert.ok(findButtonByText(dlg, "Mở tuỳ chọn"));

  // vCard
  payload = "BEGIN:VCARD\nFN:An\nEND:VCARD";
  findButtonByText(dlg, "Quét lại").click();
  await flush();
  env.advanceTimers(260);
  await flush();
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /vCard/i);
  assert.match(dlg.textContent, /Chưa hỗ trợ nhập tự động/);

  assert.equal(env.fetchCalls.some((c) => c.cleanUrl === "/api/mobile/qr_login/decode"), false);
  dlg._close(false);
});

test("7. Chế độ PC/Web quét QR đăng nhập báo chỉ hỗ trợ phiên Điện thoại và không gọi /decode", async () => {
  class FakeBarcodeDetector {
    async detect() {
      return [{ rawValue: "Z123456@Abc_def!" }];
    }
  }
  const env = createQrVm({ sessionMode: "pc", BarcodeDetector: FakeBarcodeDetector });

  env.hooks.openQrScanner(env.byId.get("btn-list-plus"));
  await flush();

  const dlg = env.doc.getElementById("qr-scan-dlg");
  assert.match(dlg.textContent, /chế độ PC\/Web/i);

  env.advanceTimers(260);
  await flush();

  const statusEl = dlg.querySelector(".qr-scan-status");
  assert.ok(statusEl.classList.contains("is-err"));
  assert.match(statusEl.textContent, /chỉ hỗ trợ ở phiên Điện thoại/i);
  assert.equal(env.fetchCalls.some((c) => c.cleanUrl === "/api/mobile/qr_login/decode"), false);
  dlg._close(false);
});

test("8. Chọn ảnh QR khi có BarcodeDetector + createImageBitmap giải mã ảnh, đóng bitmap và không gửi account rỗng", async () => {
  class FakeBarcodeDetector {
    async detect(source) {
      return source && source._file && source._file.name === "qr.png" ? [{ rawValue: "Z777@FileQrToken!" }] : [];
    }
  }
  const env = createQrVm({
    sessionMode: "mobile",
    uid: "",
    BarcodeDetector: FakeBarcodeDetector,
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        return { _status: 501, _body: { ok: false, error: "chua_ho_tro_giai_ma_qr_dang_nhap", message: "Chưa hỗ trợ giải mã QR đăng nhập." } };
      }
      return undefined;
    },
  });
  env.hooks.S.uid = "";
  env.hooks.S.mobileAccountUid = "";

  env.hooks.openQrScanner(env.byId.get("btn-list-plus"));
  await flush();
  const dlg = env.doc.getElementById("qr-scan-dlg");
  const fileInput = dlg.querySelector("input.qr-scan-file");
  fileInput.files = [{ name: "qr.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();

  assert.equal(env.bitmapCloses.length, 1);
  const decodeCall = env.fetchCalls.find((c) => c.cleanUrl === "/api/mobile/qr_login/decode");
  assert.ok(decodeCall);
  assert.deepEqual(decodeCall.body, { qr: "Z777@FileQrToken!" });
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /Chưa hỗ trợ giải mã QR đăng nhập/);
  dlg._close(false);
});

test("9. Phản hồi /decode hoặc /confirm đến muộn/lỗi sau khi quét mới không được ghi đè UI", async () => {
  let cameraPayload = "Z1@tokenA";
  let filePayload = "Z2@tokenB";
  class FakeBarcodeDetector {
    async detect(source) {
      if (source && source._file) return filePayload ? [{ rawValue: filePayload }] : [];
      return cameraPayload ? [{ rawValue: cameraPayload }] : [];
    }
  }

  let resolveA = null;
  let rejectC = null;
  let resolveConfirm = null;
  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    fetchHandler: async (cleanUrl, _init, body) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        if (body.qr === "Z1@tokenA") {
          return await new Promise((resolve) => { resolveA = resolve; });
        }
        if (body.qr === "Z2@tokenB") {
          return { ok: true, qr_token: "tok-B", thiet_bi: { ten: "Máy B" } };
        }
        if (body.qr === "Z3@tokenC") {
          return await new Promise((_resolve, reject) => { rejectC = reject; });
        }
      }
      if (cleanUrl === "/api/mobile/qr_login/confirm") {
        return await new Promise((resolve) => { resolveConfirm = resolve; });
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-qr"));
  await flush();
  env.advanceTimers(260);
  await flush();
  assert.ok(resolveA, "/decode A phải đang chờ");

  const dlg = env.doc.getElementById("qr-scan-dlg");
  const fileInput = dlg.querySelector("input.qr-scan-file");
  fileInput.files = [{ name: "b.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();

  assert.match(dlg.textContent, /Máy B/);

  // /decode A trả về muộn sau khi đã có kết quả B -> không ghi đè UI
  resolveA({ ok: true, qr_token: "tok-A", thiet_bi: { ten: "Máy A" } });
  await flush();

  assert.match(dlg.textContent, /Máy B/);
  assert.doesNotMatch(dlg.textContent, /Máy A/);

  // Bấm "Đăng nhập" gửi đúng qr_token của B, và nếu người dùng chọn ảnh mới khi /confirm đang chờ thì kết quả /confirm muộn không ghi đè
  findButtonByText(dlg, "Đăng nhập").click();
  await flush();
  const confirmCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/confirm");
  assert.equal(confirmCalls.length, 1);
  assert.equal(confirmCalls[0].body.qr_token, "tok-B");
  assert.ok(resolveConfirm, "/confirm B phải đang chờ");

  filePayload = "https://example.com/new-scan";
  fileInput.files = [{ name: "url.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /Đã quét liên kết/);

  resolveConfirm({ ok: true, message: "Xác nhận cũ từ B" });
  await flush();
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /Đã quét liên kết/);
  assert.doesNotMatch(dlg.textContent, /Xác nhận cũ từ B/);

  // Quét C từ camera bị reject muộn sau khi chọn ảnh không có QR -> không ghi đè thông báo lỗi mới
  cameraPayload = "Z3@tokenC";
  findButtonByText(dlg, "Quét lại").click();
  await flush();
  env.advanceTimers(260);
  await flush();
  assert.ok(rejectC, "/decode C phải đang chờ");

  filePayload = "";
  fileInput.files = [{ name: "empty.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();
  const statusEl = dlg.querySelector(".qr-scan-status");
  assert.match(statusEl.textContent, /Không nhận diện được mã QR/);

  rejectC(new Error("loi_mang_cu"));
  await flush();
  assert.match(statusEl.textContent, /Không nhận diện được mã QR/);
  assert.doesNotMatch(statusEl.textContent, /loi_mang_cu/);

  dlg._close(false);
});

test("10. URL đăng nhập (/qr/l?tk=) gửi kèm qr và tk ở phiên Điện thoại, chặn tại chỗ ở PC/Web và giữ sai host là url thường", async () => {
  let payload = "https://zaloapp.com/qr/l?v=1&tk=abc123";
  class FakeBarcodeDetector {
    async detect() {
      return [{ rawValue: payload }];
    }
  }
  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    fetchHandler: async (cleanUrl, _init, body) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        return {
          ok: true,
          qr_token: "tok-url-1",
          thiet_bi: { ten: "Firefox trên macOS", loai: "Web", vi_tri: "TP.HCM" },
        };
      }
      if (cleanUrl === "/api/mobile/qr_login/confirm") {
        return { ok: true, message: body.dong_y ? "Đã đăng nhập thiết bị URL" : "Đã từ chối" };
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-plus"));
  await flush();
  env.advanceTimers(260);
  await flush();

  const decodeCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/decode");
  assert.equal(decodeCalls.length, 1);
  assert.deepEqual(decodeCalls[0].body, {
    account: "100",
    qr: "https://zaloapp.com/qr/l?v=1&tk=abc123",
    tk: "abc123",
  });
  const dlg = env.doc.getElementById("qr-scan-dlg");
  assert.match(dlg.textContent, /Firefox trên macOS/);
  assert.ok(findButtonByText(dlg, "Đăng nhập"));
  assert.ok(findButtonByText(dlg, "Từ chối"));
  assert.equal(findButtonByText(dlg, "Mở liên kết"), null);

  findButtonByText(dlg, "Đăng nhập").click();
  await flush();
  const confirmCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/confirm");
  assert.equal(confirmCalls.length, 1);
  assert.deepEqual(confirmCalls[0].body, { account: "100", qr_token: "tok-url-1", dong_y: true });
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /Đã đăng nhập thiết bị URL/);

  // Tên miền khác có đường dẫn /qr/l vẫn hiển thị như liên kết thông thường
  payload = "https://evil.com/qr/l?tk=abc123";
  findButtonByText(dlg, "Quét lại").click();
  await flush();
  env.advanceTimers(260);
  await flush();
  assert.ok(findButtonByText(dlg, "Mở liên kết"));
  dlg._close(false);

  // Phiên PC/Web chặn tại chỗ, không gọi /decode
  const pcEnv = createQrVm({ sessionMode: "pc", BarcodeDetector: FakeBarcodeDetector });
  payload = "https://zaloapp.com/qr/l?v=1&tk=abc123";
  pcEnv.hooks.openQrScanner(pcEnv.byId.get("btn-list-plus"));
  await flush();
  pcEnv.advanceTimers(260);
  await flush();
  const pcDlg = pcEnv.doc.getElementById("qr-scan-dlg");
  assert.equal(pcEnv.fetchCalls.some((c) => c.cleanUrl === "/api/mobile/qr_login/decode"), false);
  assert.ok(pcDlg.querySelector(".qr-scan-status").classList.contains("is-err"));
  assert.match(pcDlg.querySelector(".qr-scan-status").textContent, /chỉ hỗ trợ ở phiên Điện thoại/i);
  pcDlg._close(false);
});

test("11. Điều hướng Tab / Shift+Tab trong #qr-scan-dlg xoay vòng hợp lệ và bỏ qua input ẩn / nút disabled", async () => {
  let payload = "";
  class FakeBarcodeDetector {
    async detect() {
      return payload ? [{ rawValue: payload }] : [];
    }
  }
  let resolveConfirm = null;
  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        return { ok: true, qr_token: "tok-tab", thiet_bi: { ten: "Máy Tab" } };
      }
      if (cleanUrl === "/api/mobile/qr_login/confirm") {
        return await new Promise((resolve) => { resolveConfirm = resolve; });
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-qr"));
  await flush();

  const dlg = env.doc.getElementById("qr-scan-dlg");
  const fileInput = dlg.querySelector("input.qr-scan-file");
  const sendTab = (shiftKey = false) => {
    const target = env.doc.activeElement || dlg;
    const notPrevented = target.dispatchEvent({ type: "keydown", key: "Tab", shiftKey, bubbles: true });
    return !notPrevented;
  };

  assert.equal(env.doc.activeElement.textContent, "Đóng");

  assert.equal(sendTab(false), true);
  assert.equal(env.doc.activeElement.textContent, "Chọn ảnh QR");
  assert.notEqual(env.doc.activeElement, fileInput);

  assert.equal(sendTab(false), true);
  assert.equal(env.doc.activeElement.textContent, "Đóng");

  assert.equal(sendTab(true), true);
  assert.equal(env.doc.activeElement.textContent, "Chọn ảnh QR");

  assert.equal(sendTab(true), true);
  assert.equal(env.doc.activeElement.textContent, "Đóng");

  // Sau khi giải mã QR đăng nhập: xoay vòng qua 5 nút
  payload = "Z123456@Abc_def!";
  env.advanceTimers(260);
  await flush();

  findButtonByText(dlg, "Đăng nhập").focus();
  const expectedOrder = ["Đăng nhập", "Từ chối", "Quét lại", "Chọn ảnh QR", "Đóng"];
  assert.equal(env.doc.activeElement.textContent, expectedOrder[0]);
  for (let i = 1; i <= expectedOrder.length; i++) {
    assert.equal(sendTab(false), true);
    assert.equal(env.doc.activeElement.textContent, expectedOrder[i % expectedOrder.length]);
    assert.notEqual(env.doc.activeElement, fileInput);
  }

  // Shift+Tab từ "Đăng nhập" quay ngược về "Đóng" rồi đi lùi hết vòng
  for (let i = expectedOrder.length - 1; i >= 0; i--) {
    assert.equal(sendTab(true), true);
    assert.equal(env.doc.activeElement.textContent, expectedOrder[i]);
    assert.notEqual(env.doc.activeElement, fileInput);
  }

  // Khi đang gửi /confirm (3 nút trong card bị disabled), focus phải chuyển sang "Chọn ảnh QR" trước khi vô hiệu hóa
  findButtonByText(dlg, "Đăng nhập").click();
  assert.equal(findButtonByText(dlg, "Đăng nhập").disabled, true);
  assert.equal(findButtonByText(dlg, "Từ chối").disabled, true);
  assert.equal(findButtonByText(dlg, "Quét lại").disabled, true);
  assert.equal(env.doc.activeElement.textContent, "Chọn ảnh QR");

  assert.equal(sendTab(false), true);
  assert.equal(env.doc.activeElement.textContent, "Đóng");
  assert.equal(sendTab(false), true);
  assert.equal(env.doc.activeElement.textContent, "Chọn ảnh QR");
  assert.equal(sendTab(true), true);
  assert.equal(env.doc.activeElement.textContent, "Đóng");

  resolveConfirm({ ok: true, message: "Đã xác nhận" });
  await flush();

  // Khi bấm "Quét lại" đang có focus (khiến nút bị xóa khỏi resultEl), focus phải chuyển sang "Chọn ảnh QR" để Tab vẫn hoạt động
  const againBtn = findButtonByText(dlg, "Quét lại");
  againBtn.focus();
  assert.equal(env.doc.activeElement.textContent, "Quét lại");
  againBtn.click();
  await flush();
  assert.equal(env.doc.activeElement.textContent, "Chọn ảnh QR");
  assert.equal(sendTab(false), true);
  assert.equal(env.doc.activeElement.textContent, "Đóng");
  dlg._close(false);
});

test("12. Chọn ảnh B khi camera đang detect(video) A: dừng camera ngay và bỏ qua kết quả camera trả A về sau", async () => {
  let resolveCameraDetect = null;
  let resolveFileDetect = null;
  class FakeBarcodeDetector {
    detect(source) {
      if (source && source._file) {
        return new Promise((resolve) => { resolveFileDetect = resolve; });
      }
      return new Promise((resolve) => { resolveCameraDetect = resolve; });
    }
  }

  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    fetchHandler: async (cleanUrl, _init, body) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        if (body.qr === "Z1@tokenA") return { ok: true, qr_token: "tok-A", thiet_bi: { ten: "Máy A" } };
        if (body.qr === "Z2@tokenB") return { ok: true, qr_token: "tok-B", thiet_bi: { ten: "Máy B" } };
      }
      if (cleanUrl === "/api/mobile/qr_login/confirm") {
        return { ok: true, message: "Đã đăng nhập B" };
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-qr"));
  await flush();
  env.advanceTimers(260);
  await flush();
  assert.ok(resolveCameraDetect, "Camera detect phải đang chờ");

  const dlg = env.doc.getElementById("qr-scan-dlg");
  const fileInput = dlg.querySelector("input.qr-scan-file");
  fileInput.files = [{ name: "b.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();

  assert.equal(env.stoppedTracks.length, 1);
  assert.ok(resolveFileDetect, "File detect phải đang chờ");

  // Camera trả về A trước khi ảnh B đọc xong -> phải bị bỏ qua, không gọi /decode A
  resolveCameraDetect([{ rawValue: "Z1@tokenA" }]);
  await flush();
  assert.equal(env.fetchCalls.some((c) => c.cleanUrl === "/api/mobile/qr_login/decode"), false);
  assert.doesNotMatch(dlg.textContent, /Máy A/);

  // Ảnh B đọc xong -> giải mã B và gửi đúng token B
  resolveFileDetect([{ rawValue: "Z2@tokenB" }]);
  await flush();
  const decodeCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/decode");
  assert.equal(decodeCalls.length, 1);
  assert.deepEqual(decodeCalls[0].body, { account: "100", qr: "Z2@tokenB" });
  assert.match(dlg.textContent, /Máy B/);
  assert.doesNotMatch(dlg.textContent, /Máy A/);

  findButtonByText(dlg, "Đăng nhập").click();
  await flush();
  const confirmCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/confirm");
  assert.equal(confirmCalls.length, 1);
  assert.deepEqual(confirmCalls[0].body, { account: "100", qr_token: "tok-B", dong_y: true });
  dlg._close(false);
});

test("13. Đang hiện thẻ A mà chọn ảnh không có QR hoặc đọc lỗi: xóa thẻ cũ ngay và cho phép Quét lại", async () => {
  let fileMode = "empty";
  class FakeBarcodeDetector {
    async detect(source) {
      if (source && source._file) return [];
      return [{ rawValue: "Z1@tokenA" }];
    }
  }

  let resolveBitmap = null;
  let rejectBitmap = null;
  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    createImageBitmap: (file) => new Promise((resolve, reject) => {
      if (fileMode === "reject") {
        rejectBitmap = reject;
      } else {
        resolveBitmap = () => resolve({
          _file: file,
          close() { env.bitmapCloses.push(file); },
        });
      }
    }),
    fetchHandler: async (cleanUrl, _init, body) => {
      if (cleanUrl === "/api/mobile/qr_login/decode" && body.qr === "Z1@tokenA") {
        return { ok: true, qr_token: "tok-A", thiet_bi: { ten: "Máy A" } };
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-qr"));
  await flush();
  env.advanceTimers(260);
  await flush();

  const dlg = env.doc.getElementById("qr-scan-dlg");
  assert.match(dlg.textContent, /Máy A/);
  assert.ok(findButtonByText(dlg, "Đăng nhập"));

  // Bắt đầu đọc ảnh không có QR -> phải xóa ngay thẻ Máy A và nút Đăng nhập
  const fileInput = dlg.querySelector("input.qr-scan-file");
  fileInput.files = [{ name: "empty.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();

  assert.doesNotMatch(dlg.textContent, /Máy A/);
  assert.equal(findButtonByText(dlg, "Đăng nhập"), null);
  assert.ok(resolveBitmap);

  resolveBitmap();
  await flush();
  const statusEl = dlg.querySelector(".qr-scan-status");
  assert.ok(statusEl.classList.contains("is-err"));
  assert.match(statusEl.textContent, /Không nhận diện được mã QR/);
  assert.doesNotMatch(dlg.textContent, /Máy A/);
  assert.equal(findButtonByText(dlg, "Đăng nhập"), null);

  // Nút "Quét lại" phải xuất hiện và bật lại camera
  const rescanAfterEmpty = findButtonByText(dlg, "Quét lại");
  assert.ok(rescanAfterEmpty);
  rescanAfterEmpty.click();
  await flush();
  assert.equal(env.getUserMediaCalls.length, 2);

  // Quét lại ra Máy A, sau đó chọn ảnh bị lỗi đọc -> cũng xóa thẻ cũ và hiện "Quét lại"
  env.advanceTimers(260);
  await flush();
  assert.match(dlg.textContent, /Máy A/);

  fileMode = "reject";
  fileInput.files = [{ name: "broken.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();
  assert.doesNotMatch(dlg.textContent, /Máy A/);
  assert.equal(findButtonByText(dlg, "Đăng nhập"), null);

  rejectBitmap(new Error("decode_failed"));
  await flush();
  assert.ok(statusEl.classList.contains("is-err"));
  assert.match(statusEl.textContent, /Không nhận diện được mã QR/);
  const rescanAfterErr = findButtonByText(dlg, "Quét lại");
  assert.ok(rescanAfterErr);
  rescanAfterErr.click();
  await flush();
  assert.equal(env.getUserMediaCalls.length, 3);
  dlg._close(false);
});

test("14. Thẻ video có đủ thuộc tính autoplay/muted/playsinline/webkit-playsinline, DOM props và phát lại khi loadedmetadata lúc paused", async () => {
  const env = createQrVm({ sessionMode: "mobile" });
  env.hooks.openQrScanner(env.byId.get("btn-list-qr"));
  await flush();

  const dlg = env.doc.getElementById("qr-scan-dlg");
  const videoEl = dlg.querySelector("video.qr-scan-video");
  const fileInput = dlg.querySelector("input.qr-scan-file");
  assert.ok(videoEl);
  assert.equal(videoEl.hasAttribute("autoplay"), true);
  assert.equal(videoEl.hasAttribute("muted"), true);
  assert.equal(videoEl.hasAttribute("playsinline"), true);
  assert.equal(videoEl.hasAttribute("webkit-playsinline"), true);
  assert.equal(videoEl.hasAttribute("disablepictureinpicture"), true);
  assert.equal(videoEl.autoplay, true);
  assert.equal(videoEl.muted, true);
  assert.equal(videoEl.defaultMuted, true);
  assert.equal(videoEl.playsInline, true);

  assert.ok(fileInput);
  assert.equal(fileInput.hasAttribute("capture"), false);
  assert.equal(fileInput.getAttribute("tabindex"), "-1");
  assert.equal(fileInput.getAttribute("aria-hidden"), "true");

  // Theo dõi số lần gọi play() kể từ lúc mở mới
  let playCalls = 0;
  const env2 = createQrVm({
    sessionMode: "mobile",
    mediaDevices: {
      async getUserMedia() {
        return { getTracks: () => [{ stop() {} }] };
      },
    },
  });
  const origCreateElement = env2.doc.createElement.bind(env2.doc);
  let capturedVideo = null;
  env2.doc.createElement = (tag) => {
    const el = origCreateElement(tag);
    if (String(tag).toLowerCase() === "video") {
      el.paused = true;
      el.play = () => {
        playCalls++;
        return Promise.resolve();
      };
      capturedVideo = el;
    }
    return el;
  };
  dlg._close(false);

  env2.hooks.openQrScanner(env2.byId.get("btn-list-qr"));
  await flush();
  assert.ok(capturedVideo);
  assert.ok(capturedVideo.srcObject);
  assert.equal(playCalls, 1);

  capturedVideo.paused = true;
  capturedVideo.dispatchEvent({ type: "loadedmetadata", bubbles: false });
  assert.equal(playCalls, 2);

  capturedVideo.paused = false;
  capturedVideo.dispatchEvent({ type: "loadedmetadata", bubbles: false });
  assert.equal(playCalls, 2);

  env2.doc.getElementById("qr-scan-dlg")._close(false);
  // Sau khi đóng dialog, listener loadedmetadata đã bị gỡ
  capturedVideo.paused = true;
  capturedVideo.dispatchEvent({ type: "loadedmetadata", bubbles: false });
  assert.equal(playCalls, 2);
});

test("15. getUserMedia ném NotAllowedError báo từ chối quyền kèm nút Quét lại; OverconstrainedError fallback sang { video: true, audio: false }", async () => {
  const deniedEnv = createQrVm({
    sessionMode: "mobile",
    getUserMediaError: Object.assign(new Error("Permission denied"), { name: "NotAllowedError" }),
  });
  deniedEnv.hooks.openQrScanner(deniedEnv.byId.get("btn-list-plus"));
  await flush();

  const deniedDlg = deniedEnv.doc.getElementById("qr-scan-dlg");
  const statusEl = deniedDlg.querySelector(".qr-scan-status");
  assert.ok(statusEl.classList.contains("is-err"));
  assert.match(statusEl.textContent, /từ chối quyền truy cập camera/i);
  assert.ok(findButtonByText(deniedDlg, "Quét lại"));
  deniedDlg._close(false);

  const calls = [];
  const stopped = [];
  const fallbackEnv = createQrVm({
    sessionMode: "mobile",
    mediaDevices: {
      async getUserMedia(constraints) {
        calls.push(JSON.parse(JSON.stringify(constraints)));
        if (calls.length === 1) {
          throw Object.assign(new Error("Overconstrained"), { name: "OverconstrainedError" });
        }
        return {
          getTracks: () => [{ stop() { stopped.push(1); } }],
        };
      },
    },
  });
  fallbackEnv.hooks.openQrScanner(fallbackEnv.byId.get("btn-list-plus"));
  await flush();

  assert.deepEqual(calls, [
    { video: { facingMode: "environment" }, audio: false },
    { video: true, audio: false },
  ]);
  const fbDlg = fallbackEnv.doc.getElementById("qr-scan-dlg");
  assert.ok(fbDlg.querySelector("video.qr-scan-video").srcObject);
  fbDlg._close(false);
  assert.equal(stopped.length, 1);
});

test("16. Chọn ảnh QR chứa URL /qr/l?tk= giải mã và gọi /api/mobile/qr_login/decode kèm qr và tk", async () => {
  class FakeBarcodeDetector {
    async detect(source) {
      return source && source._file && source._file.name === "qr-url.png"
        ? [{ rawValue: "https://zaloapp.com/qr/l?v=2&tk=imgTok99" }]
        : [];
    }
  }
  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        return { _status: 501, _body: { ok: false, error: "chua_ho_tro_tra_cuu_thiet_bi_qr_dang_nhap" } };
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-plus"));
  await flush();
  const dlg = env.doc.getElementById("qr-scan-dlg");
  const fileInput = dlg.querySelector("input.qr-scan-file");
  fileInput.files = [{ name: "qr-url.png" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();

  const decodeCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/decode");
  assert.equal(decodeCalls.length, 1);
  assert.deepEqual(decodeCalls[0].body, {
    account: "100",
    qr: "https://zaloapp.com/qr/l?v=2&tk=imgTok99",
    tk: "imgTok99",
  });
  assert.equal(fileInput.value, "");
  assert.match(dlg.querySelector(".qr-scan-status").textContent, /\/qr\/l\?tk=/);
  dlg._close(false);
});

test("17. Chọn ảnh QR fallback qua Image + URL.createObjectURL khi thiếu createImageBitmap và thu hồi objectURL", async () => {
  const created = [];
  const revoked = [];
  const detectedSources = [];
  class FakeImage {
    constructor() {
      this._src = "";
      this.onload = null;
      this.onerror = null;
    }
    get src() { return this._src; }
    set src(v) {
      this._src = v;
      setImmediate(() => { if (typeof this.onload === "function") this.onload(); });
    }
  }
  class FakeBarcodeDetector {
    async detect(source) {
      detectedSources.push(source);
      return [{ rawValue: "https://zalo.me/qr/l?tk=fallbackImgTk" }];
    }
  }
  const env = createQrVm({
    sessionMode: "mobile",
    BarcodeDetector: FakeBarcodeDetector,
    createImageBitmap: null,
    Image: FakeImage,
    createObjectURL: (file) => {
      const url = `blob:mock-${file.name}`;
      created.push(url);
      return url;
    },
    revokeObjectURL: (url) => { revoked.push(url); },
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/mobile/qr_login/decode") {
        return { ok: true, qr_token: "tok-img", thiet_bi: { ten: "Ảnh Fallback" } };
      }
      return undefined;
    },
  });

  env.hooks.openQrScanner(env.byId.get("btn-list-plus"));
  await flush();
  const dlg = env.doc.getElementById("qr-scan-dlg");
  const fileInput = dlg.querySelector("input.qr-scan-file");
  fileInput.files = [{ name: "fallback.jpg" }];
  fileInput.dispatchEvent({ type: "change", bubbles: true });
  await flush();

  assert.deepEqual(created, ["blob:mock-fallback.jpg"]);
  assert.deepEqual(revoked, ["blob:mock-fallback.jpg"]);
  assert.equal(detectedSources.length, 1);
  assert.equal(detectedSources[0].src, "blob:mock-fallback.jpg");
  const decodeCalls = env.fetchCalls.filter((c) => c.cleanUrl === "/api/mobile/qr_login/decode");
  assert.equal(decodeCalls.length, 1);
  assert.deepEqual(decodeCalls[0].body, {
    account: "100",
    qr: "https://zalo.me/qr/l?tk=fallbackImgTk",
    tk: "fallbackImgTk",
  });
  assert.match(dlg.textContent, /Ảnh Fallback/);
  dlg._close(false);
});
