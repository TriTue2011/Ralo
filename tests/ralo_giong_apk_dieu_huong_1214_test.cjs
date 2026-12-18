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
const indexHtml = read("static/zalo/index.html");
const appCss = read("static/zalo/app.css");

const flush = async (ticks = 16) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function createVm(options = {}) {
  const byId = new Map();
  const railButtons = [];
  const fetchCalls = [];
  const clipboardWrites = [];
  const openedUrls = [];
  const promptResponses = Array.isArray(options.promptResponses) ? [...options.promptResponses] : [];
  const confirmResponses = Array.isArray(options.confirmResponses) ? [...options.confirmResponses] : [];

  let nowMs = 1765704600000;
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
      style: { cssText: "", setProperty(k, v) { this[k] = v; } },
      dataset: datasetProxy,
      children,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      offsetWidth: 200,
      offsetHeight: 200,
      type: "",
      disabled: false,
      checked: false,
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

        const path = [];
        let cur = el;
        while (cur) {
          path.push(cur);
          cur = cur.parentNode;
        }
        // Capture phase: root -> target
        for (let i = path.length - 1; i >= 0 && !stopped; i--) {
          const node = path[i];
          const list = node._captureListeners && node._captureListeners[evType];
          if (!list || !list.length) continue;
          ev.currentTarget = node;
          for (const fn of [...list]) {
            fn.call(node, ev);
            if (immediateStopped) break;
          }
        }
        // Bubble phase: target -> root
        for (let i = 0; i < path.length && !stopped; i++) {
          if (i > 0 && ev.bubbles === false) break;
          const node = path[i];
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
          if (c.nodeType === 11) {
            for (let j = c.children.length - 1; j >= 0; j--) {
              const fc = c.children[j];
              if (fc && fc.nodeType) { fc.parentElement = el; fc.parentNode = el; }
              children.unshift(fc);
            }
            c.children = [];
            continue;
          }
          if (c.nodeType) {
            if (c.parentNode && Array.isArray(c.parentNode.children)) {
              const oldIdx = c.parentNode.children.indexOf(c);
              if (oldIdx >= 0) c.parentNode.children.splice(oldIdx, 1);
            }
            c.parentElement = el; c.parentNode = el;
          }
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(newNode, refNode) {
        if (!newNode) return newNode;
        if (newNode.nodeType === 11) {
          const frags = [...newNode.children];
          newNode.children = [];
          for (const fc of frags) el.insertBefore(fc, refNode);
          return newNode;
        }
        if (newNode === refNode) return newNode;
        if (newNode.parentNode && Array.isArray(newNode.parentNode.children)) {
          const oldIdx = newNode.parentNode.children.indexOf(newNode);
          if (oldIdx >= 0) newNode.parentNode.children.splice(oldIdx, 1);
        }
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
          children.splice(idx, 1);
          if (c && c.nodeType) { c.parentElement = null; c.parentNode = null; }
        }
        return c;
      },
      replaceChildren(...cs) {
        for (const old of children) {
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
          if (next && next.parentNode && Array.isArray(next.parentNode.children)) {
            const oldIdx = next.parentNode.children.indexOf(next);
            if (oldIdx >= 0) next.parentNode.children.splice(oldIdx, 1);
          }
          const insertIdx = Math.min(idx, p.children.length);
          if (next && next.nodeType) { next.parentNode = p; next.parentElement = p; }
          p.children.splice(insertIdx, 0, next);
        }
      },
      after(next) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children) || !next) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          if (next.nodeType) { next.parentNode = p; next.parentElement = p; }
          p.children.splice(idx + 1, 0, next);
        }
      },
      remove() {
        const p = el.parentNode;
        if (p && Array.isArray(p.children)) {
          const idx = p.children.indexOf(el);
          if (idx >= 0) p.children.splice(idx, 1);
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      focus() { doc.activeElement = el; },
      blur() { if (doc.activeElement === el) doc.activeElement = bodyEl; },
      select() {},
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
    querySelector(sel) { return rootEl.querySelector(sel); },
    querySelectorAll(sel) {
      if (sel === "[data-i]") return [];
      return rootEl.querySelectorAll(sel);
    },
    addEventListener(t, fn, opts) { bodyEl.addEventListener(t, fn, opts); },
    removeEventListener(t, fn, opts) { bodyEl.removeEventListener(t, fn, opts); },
    dispatchEvent(e) { return bodyEl.dispatchEvent(e); },
  };

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "dot-discover", "dot-timeline",
    "btn-me-tab", "btn-features", "dot-notifications", "btn-cog",
    "listcol", "q", "btn-reload", "btn-list-plus", "chips", "list", "list-foot",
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
  searchbar.append(byId.get("q"), byId.get("btn-reload"), byId.get("btn-list-plus"));
  byId.get("listcol").append(searchbar, byId.get("chips"), byId.get("list"), byId.get("list-foot"));
  byId.get("list-foot").append(byId.get("session-badges"));
  byId.get("session-badges").append(byId.get("session-badge-pc"), byId.get("session-badge-phone"));

  for (const tab of ["chats", "contacts", "calls", "discover", "timeline", "settings"]) {
    const btn = makeEl("", "button");
    btn.className = "rail-btn";
    btn.setAttribute("data-tab", tab);
    byId.get("rail").append(btn);
    railButtons.push(btn);
  }
  byId.get("rail").append(byId.get("me-btn"), byId.get("dot-chats"), byId.get("dot-calls"), byId.get("dot-discover"), byId.get("dot-timeline"), byId.get("btn-me-tab"), byId.get("btn-features"), byId.get("dot-notifications"), byId.get("btn-cog"));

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
  byId.get("chat-search").hidden = true;
  byId.get("dot-calls").hidden = true;
  byId.get("dot-notifications").hidden = true;
  byId.get("dot-discover").hidden = true;
  byId.get("callcard").hidden = true;
  byId.get("vidwin").hidden = true;

  let hooks = null;
  const winListeners = {};
  const historyStack = [{ state: null, url: "/" }];
  let historyIdx = 0;
  const syncHashFromUrl = (u) => {
    const s = String(u || "");
    const idx = s.indexOf("#");
    ctx.location.hash = idx >= 0 ? s.slice(idx) : "";
    ctx.location.href = "http://localhost" + (s.startsWith("/") ? s : "/" + s);
  };
  const ctx = {
    window: null,
    self: null,
    innerWidth: options.innerWidth || 348,
    innerHeight: options.innerHeight || 780,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: {
      get state() { return historyStack[historyIdx] ? historyStack[historyIdx].state : null; },
      replaceState(state, _title, url) {
        const u = url == null ? "/" : String(url);
        historyStack[historyIdx] = { state, url: u };
        syncHashFromUrl(u);
      },
      pushState(state, _title, url) {
        const u = url == null ? "/" : String(url);
        historyStack.splice(historyIdx + 1);
        historyStack.push({ state, url: u });
        historyIdx = historyStack.length - 1;
        syncHashFromUrl(u);
      },
      back() {
        if (historyIdx <= 0) return false;
        historyIdx -= 1;
        const entry = historyStack[historyIdx];
        syncHashFromUrl(entry.url);
        const listeners = winListeners.popstate || [];
        const ev = { type: "popstate", state: entry.state };
        for (const fn of [...listeners]) fn(ev);
        return true;
      },
    },
    navigator: {
      platform: "Linux",
      userAgent: "Mozilla/5.0",
      clipboard: {
        writeText: async (txt) => { clipboardWrites.push(String(txt)); },
      },
    },
    open: (url, target, feat) => { openedUrls.push({ url, target, feat }); return null; },
    matchMedia: (q) => ({ matches: q === "(pointer: coarse)" ? Boolean(options.coarse) : false }),
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    localStorage: {
      _map: new Map(),
      getItem(k) { return this._map.has(k) ? this._map.get(k) : null; },
      setItem(k, v) { this._map.set(k, String(v)); },
    },
    performance: { now: () => nowMs },
    confirm: () => (confirmResponses.length ? confirmResponses.shift() : true),
    prompt: () => (promptResponses.length ? promptResponses.shift() : null),
    Blob: class MockBlob {
      constructor(parts, opts) { this.parts = parts; this.type = (opts && opts.type) || ""; }
    },
    URL: Object.assign(function MockURL(u) { return new URL(u); }, {
      createObjectURL: () => "blob:mock-1",
      revokeObjectURL: () => {},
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

  hooks.S.uid = "100";
  hooks.S.status = {
    session_mode: "pc",
    uid: "100",
    login: true,
    sessions: { pc_web: { logged_in: true, connected: true, uid: 100 }, phone: { logged_in: false } },
  };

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
    bodyEl,
    rootEl,
    fetchCalls,
    clipboardWrites,
    openedUrls,
    advanceTimers,
    ctx,
    historyStack,
    getHistoryIndex: () => historyIdx,
  };
}

function findButtonByText(root, label) {
  return root.querySelectorAll("button").find((b) => b.textContent.includes(label)) || null;
}

function makeGroupFixtures() {
  const members = [
    { id: "100", name: "Tôi (Chủ nhóm)" },
    { id: "201", name: "Nguyễn Thử" },
  ];
  const groupRow = {
    type: "group",
    id: "9001",
    name: "Nhóm Ralo APK",
    member_count: 2,
    members,
  };
  return { members, groupRow };
}

test("1a. Thông tin nhóm (APK V2 y34.java): header, menu sửa, avatar mosaic, dải 4 nút & kho ảnh/file/link", async () => {
  let mutedState = false;
  const { groupRow, members } = makeGroupFixtures();
  const env = createVm({
    fetchHandler: async (cleanUrl, _init, body) => {
      if (cleanUrl === "/api/svc/get_group_info") {
        return {
          gridInfoMap: {
            "9001": {
              groupId: "9001",
              name: "Nhóm Ralo APK",
              creatorId: "100",
              adminIds: ["201"],
              memberIds: ["100", "201"],
              setting: {},
            },
          },
        };
      }
      if (cleanUrl === "/api/svc/get_mute") {
        return {
          groupChatEntries: mutedState ? [{ id: "9001", duration: -1, startTime: 1, currentTime: 1 }] : [],
          chatEntries: [],
        };
      }
      if (cleanUrl === "/api/svc/set_mute") {
        mutedState = Number(body && body.duration) !== 0;
        return { ok: true };
      }
      if (cleanUrl === "/api/svc/get_hidden_conversations") return { threads: [] };
      if (cleanUrl === "/api/svc/get_group_link") return { enabled: 0, link: "" };
      if (cleanUrl === "/api/svc/get_list_board") return { items: [{ boardType: 1, id: "t1", title: "Ghi chú mẫu" }] };
      if (cleanUrl === "/api/svc/get_auto_delete_chat") return { convers: [] };
      if (cleanUrl === "/api/svc/send_friend_request") {
        return { ok: true };
      }
      return undefined;
    },
  });

  env.hooks.S.people.set("100", members[0]);
  env.hooks.S.people.set("201", members[1]);
  env.hooks.S.conv["group|9001"] = { thread_type: "group", thread_id: "9001", name: "Nhóm Ralo APK", members };
  env.hooks.openThread(groupRow);
  await flush();

  env.hooks.S.msgs = [
    env.hooks.normMsg({ id: "m1", kind: "photo", file_url: "/media/p1.jpg", file_name: "p1.jpg", ts: 1765704600 }, groupRow),
    env.hooks.normMsg({ id: "m2", kind: "file", file_url: "/media/doc.pdf", file_name: "doc.pdf", file_size: 2048, ts: 1765704610 }, groupRow),
    env.hooks.normMsg({ id: "m3", kind: "text", text: "Xem https://zalo.me", ts: 1765704620 }, groupRow),
  ];

  env.byId.get("btn-info").click();
  await flush();

  const infoBox = env.byId.get("info");
  const infoHead = infoBox.querySelector(".info-h");
  assert.ok(infoHead);
  assert.equal(infoHead.querySelector(".info-h-title").textContent, "Thông tin");
  const editBtn = infoBox.querySelector("#btn-info-edit");
  assert.ok(editBtn);

  // Mở menu #btn-info-edit: Đổi tên nhóm, Đổi ảnh nhóm, Mô tả nhóm, Đổi hình nền
  editBtn.click();
  const editPop = env.doc.querySelector(".pop");
  assert.ok(editPop);
  const editLabels = editPop.querySelectorAll("button").map((b) => b.textContent);
  assert.deepEqual(editLabels, ["Đổi tên nhóm", "Đổi ảnh nhóm", "Mô tả nhóm", "Đổi hình nền"]);
  findButtonByText(editPop, "Mô tả nhóm").click();
  assert.equal(env.byId.get("toast").hidden, false);
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  // Avatar nhóm không có URL nhưng có members -> .av.xl.mosaic
  const topAv = infoBox.querySelector(".info-top .av.xl");
  assert.ok(topAv);
  assert.equal(topAv.classList.contains("mosaic"), true);
  assert.equal(topAv.getAttribute("data-count"), "2");

  // Dải 4 nút APK: Tìm tin nhắn, Thêm thành viên, Quản lý nhóm, Tắt thông báo
  const strip = infoBox.querySelector(".info-acts.apk-strip.cols-4");
  assert.ok(strip);
  const stripBtns = strip.querySelectorAll(".iact");
  assert.deepEqual(stripBtns.map((b) => b.textContent), ["Tìm tin nhắn", "Thêm thành viên", "Quản lý nhóm", "Tắt thông báo"]);

  // Bấm Tắt thông báo -> đổi thành Bật thông báo
  stripBtns[3].click();
  await flush();
  const muteCall = env.fetchCalls.find((c) => c.cleanUrl === "/api/svc/set_mute");
  assert.ok(muteCall);
  assert.equal(muteCall.body.duration, -1);
  assert.equal(infoBox.querySelectorAll(".info-acts.apk-strip.cols-4 .iact")[3].textContent, "Bật thông báo");

  // renderInfoArchive: Ảnh, file, link + 3 tab + nút mũi tên
  const archSec = infoBox.querySelector(".info-arch");
  assert.ok(archSec);
  assert.equal(archSec.querySelector(".apk-arch-title").textContent, "Ảnh, file, link");
  const mtabs = archSec.querySelectorAll(".info-mtab");
  assert.deepEqual(mtabs.map((b) => b.textContent), ["Ảnh/Video (1)", "Tệp (1)", "Link (1)"]);
  mtabs[1].click();
  assert.equal(env.hooks.S.infoMediaTab, "files");
  assert.ok(infoBox.querySelector(".info-arch").textContent.includes("doc.pdf"));
  mtabs[2].click();
  assert.equal(env.hooks.S.infoMediaTab, "links");
  assert.ok(infoBox.querySelector(".info-arch").textContent.includes("https://zalo.me"));
  const goBtn = infoBox.querySelector(".info-arch .apk-arch-go");
  assert.ok(goBtn);
  goBtn.click();
  assert.equal(env.hooks.S.infoSub, "archive");
  const archSubHead = infoBox.querySelector(".info-h.sub");
  assert.ok(archSubHead && archSubHead.textContent.includes("Ảnh, file, link"));
  archSubHead.querySelector("button.back").click();
  assert.equal(env.hooks.S.infoSub, null);
  assert.ok(infoBox.textContent.includes("Đang tắt"));
});

test("1b. Thông tin nhóm (APK V2 y34.java): buildExtras đầy đủ mục nhóm, Sắp xếp & phân loại, Tiện ích Ralo, nguy hiểm & quyền trưởng nhóm", async () => {
  const { groupRow, members } = makeGroupFixtures();
  const makeGroupEnv = (creatorId) => createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_group_info") {
        return {
          gridInfoMap: {
            "9001": {
              groupId: "9001",
              name: "Nhóm Ralo APK",
              creatorId,
              adminIds: [],
              memberIds: ["100", "201"],
              pendingApprove: { uids: ["301"] },
              setting: {},
            },
          },
        };
      }
      if (cleanUrl === "/api/svc/get_mute") return { groupChatEntries: [], chatEntries: [] };
      if (cleanUrl === "/api/svc/get_hidden_conversations") return { threads: [] };
      if (cleanUrl === "/api/svc/get_group_link") return { enabled: 1, link: "https://zalo.me/g/abc123" };
      if (cleanUrl === "/api/svc/get_list_board") return { items: [{ boardType: 1, id: "t1", title: "Nội quy nhóm" }] };
      if (cleanUrl === "/api/svc/get_auto_delete_chat") return { convers: [] };
      if (cleanUrl === "/api/svc/send_friend_request") {
        return { ok: true };
      }
      return undefined;
    },
  });

  const env = makeGroupEnv("100");
  env.hooks.S.people.set("100", members[0]);
  env.hooks.S.people.set("201", members[1]);
  env.hooks.openThread(groupRow);
  await flush();
  env.byId.get("btn-info").click();
  await flush();

  const infoBox = env.byId.get("info");
  const infoText = infoBox.textContent;
  for (const expected of [
    "Thành viên (2)",
    "Link nhóm",
    "Đang bật",
    "Đổi ảnh nhóm",
    "Nâng cấp thành Cộng đồng",
    "Bảng tin nhóm",
    "Thông báo",
    "Sắp xếp và phân loại",
    "Dịch trò chuyện",
    "Ẩn trò chuyện",
    "Tin nhắn tự xoá (máy chủ)",
    "Bảo vệ trò chuyện",
    "Hiện tin đã tự huỷ",
    "Hình nền cuộc trò chuyện",
    "Tự xoá của Ralo (lịch hẹn & quy tắc)",
    "Báo xấu",
    "Dung lượng trò chuyện",
    "Xóa lịch sử trò chuyện",
    "Rời nhóm",
    "Giải tán nhóm",
  ]) {
    assert.ok(infoText.includes(expected), "Thiếu mục thông tin nhóm: " + expected);
  }
  assert.ok(infoBox.querySelector("#btn-change-group-avatar"));
  const badgeNew = infoBox.querySelector(".apk-badge-new");
  assert.ok(badgeNew);
  assert.equal(badgeNew.textContent, "Mới");

  // Kiểm tra các mục chưa hỗ trợ hiện toast "chưa hỗ trợ"
  findButtonByText(infoBox, "Nâng cấp thành Cộng đồng").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  findButtonByText(infoBox, "Dịch trò chuyện").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  findButtonByText(infoBox, "Bảo vệ trò chuyện").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  // Phần Tiện ích Ralo (.apk-ralo-sec)
  const raloSec = infoBox.querySelector(".apk-ralo-sec");
  assert.ok(raloSec);
  for (const raloLabel of [
    "AI tự trả lời",
    "Trợ lý AI",
    "Xuất hội thoại",
    "Home Assistant & Webhook",
    "Sao lưu & Google Drive",
    "Thông báo Ralo",
    "Gọi video nhóm",
  ]) {
    assert.ok(raloSec.textContent.includes(raloLabel), "Thiếu mục Tiện ích Ralo: " + raloLabel);
  }
  assert.ok(raloSec.querySelector("#btn-info-export"));
  assert.ok(raloSec.querySelector('[data-svc-shortcut="info"]'));

  // Bấm Sắp xếp và phân loại -> mở trang phụ S.infoSub === "organize"
  findButtonByText(infoBox, "Sắp xếp và phân loại").click();
  assert.equal(env.hooks.S.infoSub, "organize");
  const orgText = infoBox.textContent;
  assert.equal(orgText.includes("Ghim hội thoại"), false);
  assert.ok(orgText.includes("Phân loại hội thoại"));
  const prioBtn = findButtonByText(infoBox, "Phân loại hội thoại");
  assert.equal(prioBtn.querySelector(".apk-row-val").textContent, "Chưa hỗ trợ");
  assert.ok(orgText.includes("Thẻ phân loại"));
  prioBtn.click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  // Thành viên thường (không phải trưởng nhóm) không thấy "Nâng cấp thành Cộng đồng" và "Giải tán nhóm"
  const memberEnv = makeGroupEnv("201");
  memberEnv.hooks.S.people.set("100", members[0]);
  memberEnv.hooks.S.people.set("201", members[1]);
  memberEnv.hooks.openThread(groupRow);
  await flush();
  memberEnv.byId.get("btn-info").click();
  await flush();
  const memberInfoText = memberEnv.byId.get("info").textContent;
  assert.equal(memberInfoText.includes("Nâng cấp thành Cộng đồng"), false);
  assert.equal(memberInfoText.includes("Giải tán nhóm"), false);
});

test("2. Thông tin người (APK V2 r24.java): menu sửa 2 mục, dải 3 nút, đầy đủ mục cá nhân & Tiện ích Ralo", async () => {
  const peerRow = { type: "user", id: "201", name: "Minh Anh" };
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_mute") return { groupChatEntries: [], chatEntries: [] };
      if (cleanUrl === "/api/svc/get_hidden_conversations") return { threads: [] };
      if (cleanUrl === "/api/svc/get_block_list") return { profiles: [] };
      if (cleanUrl === "/api/svc/get_auto_delete_chat") return { convers: [] };
      if (cleanUrl === "/api/svc/get_group_info") return { gridInfoMap: { "9001": { creatorId: "100", adminIds: [] } } };
      if (cleanUrl === "/api/svc/send_friend_request") {
        return { ok: true };
      }
      return undefined;
    },
  });

  env.hooks.S.groups = [
    { type: "group", id: "9001", name: "Nhóm Chung 1", member_ids: ["100", "201"] },
  ];
  env.hooks.openThread(peerRow);
  await flush();
  env.byId.get("btn-info").click();
  await flush();

  const infoBox = env.byId.get("info");
  const editBtn = infoBox.querySelector("#btn-info-edit");
  assert.ok(editBtn);
  editBtn.click();
  const editPop = env.doc.querySelector(".pop");
  assert.ok(editPop);
  assert.deepEqual(editPop.querySelectorAll("button").map((b) => b.textContent), ["Đổi tên gợi nhớ", "Đổi hình nền"]);

  // Dải nút trên cùng: 3 nút (không có cols-4)
  const strip = infoBox.querySelector(".info-acts.apk-strip");
  assert.ok(strip);
  assert.equal(strip.classList.contains("cols-4"), false);
  assert.deepEqual(strip.querySelectorAll(".iact").map((b) => b.textContent), ["Tìm tin nhắn", "Xem trang cá nhân", "Tắt thông báo"]);

  const infoText = infoBox.textContent;
  for (const expected of [
    "Nhóm chung (1)",
    "Thêm Minh Anh vào nhóm",
    "Tạo nhóm với Minh Anh",
    "Đổi tên gợi nhớ",
    "Đánh dấu bạn thân",
    "Nhật ký chung",
    "Thông báo",
    "Sắp xếp và phân loại",
    "Dịch trò chuyện",
    "Mã hóa đầu cuối",
    "Ẩn trò chuyện",
    "Tin nhắn tự xoá (máy chủ)",
    "Bảo vệ trò chuyện",
    "Hiện tin đã tự huỷ",
    "Hình nền cuộc trò chuyện",
    "Tự xoá của Ralo",
    "Tiện ích Ralo",
    "Gọi thoại",
    "Gọi video",
    "Báo xấu",
    "Chặn người này",
    "Dung lượng trò chuyện",
    "Xóa lịch sử trò chuyện",
  ]) {
    assert.ok(infoText.includes(expected), "Thiếu mục thông tin người: " + expected);
  }
  const badgeNew = infoBox.querySelector(".apk-badge-new");
  assert.ok(badgeNew);
  assert.equal(badgeNew.textContent, "Mới");
  assert.equal(infoText.includes("Rời nhóm"), false);
  assert.equal(infoText.includes("Giải tán nhóm"), false);

  findButtonByText(infoBox, "Đánh dấu bạn thân").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);
  findButtonByText(infoBox, "Nhật ký chung").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);
  const e2eeBtn = findButtonByText(infoBox, "Mã hóa đầu cuối");
  assert.equal(e2eeBtn.querySelector(".apk-row-val").textContent, "Chưa hỗ trợ");
  e2eeBtn.click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);
});

test("3. Menu bấm giữ tin (MessageContextMenuView.java, bz3.java): long-press 500ms, lưới 4 cột, Chi tiết, Tin nhắn nhanh, Đọc văn bản & đóng", async () => {
  const peerRow = { type: "user", id: "201", name: "Minh Anh" };
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_quick_messages") return { items: [] };
      if (cleanUrl === "/api/svc/send_friend_request") {
        return { ok: true };
      }
      return undefined;
    },
  });

  env.hooks.openThread(peerRow);
  await flush();

  const msgObj = env.hooks.normMsg({
    id: "m-text-1",
    raw: { msgId: "99887766", cliMsgId: "cli-554433", uidFrom: "201" },
    sender_id: "201",
    sender_name: "Minh Anh",
    kind: "text",
    text: "Chiều nay họp lúc 15h nhé",
    ts: 1765704600,
    out: false,
  }, peerRow);
  env.hooks.S.msgs = [msgObj];
  env.hooks.renderMsgs();

  const bub = env.byId.get("msgs").querySelector(".bub");
  assert.ok(bub);

  // Chưa đủ 500ms không mở menu
  bub.dispatchEvent({ type: "touchstart", touches: [{ clientX: 40, clientY: 80 }], bubbles: true });
  env.advanceTimers(490);
  assert.equal(env.doc.querySelector(".mm-wrap"), null);

  // Đủ 500ms mở menu bấm giữ tin
  env.advanceTimers(15);
  const wrap = env.doc.querySelector(".mm-wrap");
  assert.ok(wrap);
  assert.ok(wrap.querySelector(".mm-backdrop"));
  assert.ok(wrap.querySelector(".mm.apk-cm"));
  assert.ok(wrap.querySelector(".mm-preview"));
  assert.ok(wrap.querySelector(".mm-preview-body").textContent.includes("Chiều nay họp lúc 15h nhé"));

  // Viên thuốc cảm xúc: 6 cảm xúc + nút "+"
  const rxpill = wrap.querySelector(".rxpill");
  assert.ok(rxpill);
  assert.equal(rxpill.querySelectorAll(".rx-row .rx-b").length, 6);
  assert.ok(rxpill.querySelector(".rx-row .rx-more"));

  // Lưới .pop.msgmenu.tg.apk-grid > .mm-grid với data-tone và nhãn "Mới" ở Dịch & Đọc văn bản
  const gridMenu = wrap.querySelector(".pop.msgmenu.tg.apk-grid");
  assert.ok(gridMenu);
  const cells = gridMenu.querySelectorAll(".mm-grid .mm-cell");
  assert.equal(cells.length, 12);
  const saveDocCell = cells.find((c) => c.querySelector(".mm-lbl") && c.querySelector(".mm-lbl").textContent === "Lưu My Documents");
  assert.ok(saveDocCell, "Phải giữ ô Lưu My Documents dù chưa tải Cloud");
  for (const cell of cells) {
    assert.ok(cell.getAttribute("data-tone"), "Ô menu thiếu data-tone: " + cell.textContent);
  }
  const dichCell = cells.find((c) => c.querySelector(".mm-lbl") && c.querySelector(".mm-lbl").textContent === "Dịch");
  const ttsCell = cells.find((c) => c.querySelector(".mm-lbl") && c.querySelector(".mm-lbl").textContent === "Đọc văn bản");
  assert.ok(dichCell);
  assert.ok(ttsCell);
  assert.equal(dichCell.querySelector(".mm-new").textContent, "Mới");
  assert.equal(ttsCell.querySelector(".mm-new").textContent, "Mới");

  // Khối .mm-extra ("Ralo & AI")
  const extra = gridMenu.querySelector(".mm-extra");
  assert.ok(extra);
  assert.equal(extra.querySelector(".mm-extra-sep").textContent, "Ralo & AI");
  assert.ok(extra.textContent.includes("Gợi ý trả lời (AI)"));

  // Bấm "Lưu My Documents" khi chưa có hội thoại Cloud -> báo toast lý do rõ ràng
  saveDocCell.click();
  assert.match(env.byId.get("toast").textContent, /Chưa tìm thấy hội thoại Cloud của tôi/);

  // Bấm "Chi tiết" -> mở #msg-detail-dlg
  bub.dispatchEvent({ type: "touchstart", touches: [{ clientX: 40, clientY: 80 }], bubbles: true });
  env.advanceTimers(500);
  const detailBtn = env.doc.querySelectorAll(".mm-grid .mm-cell").find((c) => c.querySelector(".mm-lbl").textContent === "Chi tiết");
  assert.ok(detailBtn);
  detailBtn.click();
  assert.equal(env.doc.querySelector(".mm-wrap"), null);
  const detailDlg = env.doc.getElementById("msg-detail-dlg");
  assert.ok(detailDlg);
  assert.ok(detailDlg.textContent.includes("Minh Anh"));
  assert.ok(detailDlg.textContent.includes("Thời gian"));
  assert.ok(detailDlg.textContent.includes("99887766"));
  assert.ok(detailDlg.textContent.includes("cli-554433"));
  assert.ok(detailDlg.textContent.includes("Chiều nay họp lúc 15h nhé"));
  findButtonByText(detailDlg, "Đóng").click();
  assert.equal(env.doc.getElementById("msg-detail-dlg"), null);

  // Mở lại menu -> bấm "Tạo tin nhắn nhanh" -> mở #qm-dlg điền sẵn nội dung tin
  bub.dispatchEvent({ type: "touchstart", touches: [{ clientX: 40, clientY: 80 }], bubbles: true });
  env.advanceTimers(500);
  const qmCell = env.doc.querySelectorAll(".mm-grid .mm-cell").find((c) => c.querySelector(".mm-lbl").textContent === "Tạo tin nhắn nhanh");
  assert.ok(qmCell);
  qmCell.click();
  await flush();
  const qmDlg = env.doc.getElementById("qm-dlg");
  assert.ok(qmDlg);
  const qmTextarea = qmDlg.querySelector("textarea");
  assert.ok(qmTextarea);
  assert.equal(qmTextarea.value, "Chiều nay họp lúc 15h nhé");
  qmDlg.remove();

  // Bấm "Nhắc hẹn" và "Đọc văn bản" -> hiện toast "chưa hỗ trợ"
  bub.dispatchEvent({ type: "touchstart", touches: [{ clientX: 40, clientY: 80 }], bubbles: true });
  env.advanceTimers(500);
  env.doc.querySelectorAll(".mm-grid .mm-cell").find((c) => c.querySelector(".mm-lbl").textContent === "Nhắc hẹn").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  bub.dispatchEvent({ type: "touchstart", touches: [{ clientX: 40, clientY: 80 }], bubbles: true });
  env.advanceTimers(500);
  env.doc.querySelectorAll(".mm-grid .mm-cell").find((c) => c.querySelector(".mm-lbl").textContent === "Đọc văn bản").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  // Bấm .mm-backdrop đóng menu sạch sẽ
  bub.dispatchEvent({ type: "touchstart", touches: [{ clientX: 40, clientY: 80 }], bubbles: true });
  env.advanceTimers(500);
  assert.ok(env.doc.querySelector(".mm-wrap"));
  env.doc.querySelector(".mm-backdrop").click();
  assert.equal(env.doc.querySelector(".mm-wrap"), null);

  // Mở lại và nhấn Escape đóng menu sạch sẽ
  bub.dispatchEvent({ type: "touchstart", touches: [{ clientX: 40, clientY: 80 }], bubbles: true });
  env.advanceTimers(500);
  assert.ok(env.doc.querySelector(".mm-wrap"));
  env.doc.dispatchEvent({ type: "keydown", key: "Escape", bubbles: true });
  assert.equal(env.doc.querySelector(".mm-wrap"), null);
});

test("4. Bấm giữ / chạm số điện thoại, chuỗi số, email & liên kết (w6e.java + ChatDialogView.java)", async () => {
  const peerRow = { type: "user", id: "201", name: "Minh Anh" };
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_user_by_phone") {
        return {
          data: {
            userId: "777888",
            displayName: "Trần Quang",
            avatar: "https://ava.zadn.vn/777.jpg",
          },
        };
      }
      if (cleanUrl === "/api/svc/send_friend_request") {
        return { ok: true };
      }
      return undefined;
    },
  });

  // Kiểm tra linkify phân tách số/chuỗi số/email/link và không bắt nhầm giờ HH:MM
  const frag = env.hooks.linkify("Giá 17.920 – 18.270 đ/l, gọi 0912 345 678 hoặc +84 912-345-678, mail a@b.vn, xem https://zalo.me");
  const container = env.doc.createElement("div");
  container.append(frag);
  const phones = container.querySelectorAll(".msg-phone").map((a) => a.textContent);
  const emails = container.querySelectorAll(".msg-email").map((a) => a.textContent);
  const links = container.querySelectorAll(".msg-link").map((a) => a.textContent);
  assert.deepEqual(phones, ["17.920 – 18.270", "0912 345 678", "+84 912-345-678"]);
  assert.deepEqual(emails, ["a@b.vn"]);
  assert.deepEqual(links, ["https://zalo.me"]);

  const timeFrag = env.hooks.linkify("06:36, 07:29, 15:38");
  const timeBox = env.doc.createElement("div");
  timeBox.append(timeFrag);
  assert.equal(timeBox.querySelectorAll(".msg-phone").length, 0);

  // Dựng bong bóng tin nhắn thật trong #msgs
  env.hooks.openThread(peerRow);
  await flush();
  env.hooks.S.msgs = [
    env.hooks.normMsg({
      id: "m-span-1",
      msgId: "12345",
      cliMsgId: "cli-12345",
      sender_id: "201",
      sender_name: "Minh Anh",
      kind: "text",
      text: "Giá 17.920 – 18.270 đ/l, gọi 0912 345 678 hoặc +84 912-345-678, mail a@b.vn, xem https://zalo.me",
      ts: 1765704600,
      out: false,
    }, peerRow),
  ];
  env.hooks.renderMsgs();

  const msgBub = env.byId.get("msgs").querySelector(".bub");
  const firstPhone = msgBub.querySelector(".msg-phone");
  const linkEl = msgBub.querySelector(".msg-link");
  assert.equal(firstPhone.textContent, "17.920 – 18.270");

  // Chạm .msg-phone mở #span-action-dlg với 4 nút & Tìm bạn từ số này
  firstPhone.click();
  let dlg = env.doc.getElementById("span-action-dlg");
  assert.ok(dlg);
  assert.equal(dlg.querySelector(".span-dlg-title").textContent, "17.920 – 18.270");
  assert.deepEqual(
    dlg.querySelectorAll(".span-dlg-item").map((b) => b.textContent),
    ["Sao chép", "Gọi điện", "Tìm bạn từ số này", "Lưu vào danh bạ máy"]
  );

  findButtonByText(dlg, "Tìm bạn từ số này").click();
  await flush();
  const lookupCall = env.fetchCalls.find((c) => c.cleanUrl === "/api/svc/get_user_by_phone");
  assert.ok(lookupCall);
  assert.equal(lookupCall.method, "POST");
  assert.equal(lookupCall.body.phone, "1792018270");
  dlg = env.doc.getElementById("span-action-dlg");
  assert.ok(dlg);
  assert.ok(dlg.textContent.includes("Trần Quang"));
  assert.ok(findButtonByText(dlg, "Nhắn tin"));
  const addFriendBtn = findButtonByText(dlg, "Kết bạn");
  assert.ok(addFriendBtn);
  // Bảo đảm nút Kết bạn trong modal độc lập với trạng thái S.phoneLookup.reqSent trước đó ở tab Danh bạ
  env.hooks.S.phoneLookup.reqSent = true;
  addFriendBtn.click();
  await flush();
  assert.ok(env.fetchCalls.some((c) => c.cleanUrl === "/api/svc/send_friend_request" && c.body.user_id === "777888"));
  assert.equal(addFriendBtn.textContent, "Đã gửi lời mời");
  assert.equal(addFriendBtn.disabled, true);
  assert.ok(dlg.textContent.includes("Trần Quang"));
  findButtonByText(dlg, "Đóng").click();
  assert.equal(env.doc.getElementById("span-action-dlg"), null);

  // Chạm thường trên .msg-link cũng mở #span-action-dlg (không mở thẳng tab mới)
  const tapEvt = { type: "click", bubbles: true };
  linkEl.dispatchEvent(tapEvt);
  assert.equal(env.openedUrls.length, 0);
  dlg = env.doc.getElementById("span-action-dlg");
  assert.ok(dlg);
  assert.deepEqual(
    dlg.querySelectorAll(".span-dlg-item").map((b) => b.textContent),
    ["Sao chép liên kết", "Mở liên kết", "Mở trong ứng dụng"]
  );
  findButtonByText(dlg, "Mở liên kết").click();
  assert.equal(env.openedUrls.length, 1);
  assert.equal(env.openedUrls[0].url, "https://zalo.me");

  // contextmenu trên .msg-link mở #span-action-dlg với 3 nút
  linkEl.dispatchEvent({ type: "contextmenu", bubbles: true });
  dlg = env.doc.getElementById("span-action-dlg");
  assert.ok(dlg);
  assert.deepEqual(
    dlg.querySelectorAll(".span-dlg-item").map((b) => b.textContent),
    ["Sao chép liên kết", "Mở liên kết", "Mở trong ứng dụng"]
  );
  findButtonByText(dlg, "Mở trong ứng dụng").click();
  assert.equal(env.doc.getElementById("span-action-dlg"), null);
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  // Nhấn giữ 500ms trên .msg-link cũng mở #span-action-dlg và không mở .mm-wrap
  linkEl.dispatchEvent({ type: "touchstart", touches: [{ clientX: 20, clientY: 20 }], bubbles: true });
  env.advanceTimers(500);
  dlg = env.doc.getElementById("span-action-dlg");
  assert.ok(dlg);
  assert.equal(env.doc.querySelector(".mm-wrap"), null);
  dlg._close();

  // Nhấn giữ 500ms trên .msg-phone bên trong .bub KHÔNG kích hoạt openMsgMenu (.mm-wrap), chỉ mở #span-action-dlg
  firstPhone.dispatchEvent({ type: "touchstart", touches: [{ clientX: 25, clientY: 25 }], bubbles: true });
  env.advanceTimers(500);
  assert.equal(env.doc.querySelector(".mm-wrap"), null);
  dlg = env.doc.getElementById("span-action-dlg");
  assert.ok(dlg);
  assert.equal(dlg.querySelector(".span-dlg-title").textContent, "17.920 – 18.270");
  dlg._close();
});

test("5. Thanh trên khung chat & Nút + trên máy tính", async () => {
  const env = createVm({ innerWidth: 1440 });
  const groupRow = { type: "group", id: "9002", name: "Nhóm Đầu Khung Chat" };
  const userRow = { type: "user", id: "301", name: "Bạn Chat" };

  env.hooks.openThread(groupRow);
  await flush();
  assert.equal(env.byId.get("pane-chat").dataset.threadType, "group");

  env.hooks.openThread(userRow);
  await flush();
  assert.equal(env.byId.get("pane-chat").dataset.threadType, "user");

  // Bấm #btn-list-plus mở menu .pop đủ 7 mục
  const plusBtn = env.byId.get("btn-list-plus");
  plusBtn.click();
  let pop = env.doc.querySelector(".pop");
  assert.ok(pop);
  assert.deepEqual(
    pop.querySelectorAll("button").map((b) => b.textContent),
    [
      "Thêm bạn",
      "Tạo nhóm",
      "Cloud của tôi",
      "Quét mã QR",
      "Lịch",
      "Trợ lý AI & Tự trả lời",
      "Tài khoản & Thiết bị",
    ]
  );

  findButtonByText(pop, "Quét mã QR").click();
  const qrDlg = env.doc.getElementById("qr-scan-dlg");
  assert.ok(qrDlg);
  assert.equal(typeof qrDlg._close, "function");
  qrDlg._close(false);
  assert.equal(env.doc.getElementById("qr-scan-dlg"), null);

  plusBtn.click();
  pop = env.doc.querySelector(".pop");
  findButtonByText(pop, "Lịch").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);
});

test("6. CSS static checks (348px / 18.8px + Safari 15)", () => {
  assert.match(indexHtml, /id="btn-list-plus"/);
  assert.match(appCss, /\.mm-grid\s*\{[^}]*grid-template-columns:\s*repeat\(4,\s*minmax\(0,\s*1fr\)\)/);
  assert.match(appCss, /\.info-acts\.apk-strip\.cols-4\s*\{[^}]*grid-template-columns:\s*repeat\(4,\s*minmax\(0,\s*1fr\)\)/);
  assert.match(appCss, /html\[data-bp="phone"\]\s+#pane-chat\[data-thread-type="group"\]\s+#btn-chat-search\s*\{[^}]*display:\s*inline-grid/);
  assert.match(appCss, /\.span-dlg-box\s*\{/);

  const apkIdx = appCss.indexOf("/* 1. Đầu trang Thông tin hội thoại");
  assert.ok(apkIdx > 0, "Không thấy phần CSS APK trong app.css");
  const apkCss = appCss.slice(apkIdx);
  const apkLines = apkCss.split("\n");

  // Không có color-mix( ngoài @supports
  assert.equal(apkCss.includes("color-mix("), false);

  // Không gộp :focus-visible với bộ chọn khác bằng dấu phẩy
  for (const line of apkLines) {
    if (line.includes(":focus-visible")) {
      const selectorPart = line.split("{")[0];
      assert.equal(selectorPart.includes(","), false, "Không được gộp :focus-visible với bộ chọn khác: " + line);
    }
  }

  // Mỗi overflow-wrap: anywhere phải đi sau overflow-wrap: break-word
  for (const line of apkLines) {
    if (/overflow-wrap:\s*anywhere/.test(line)) {
      assert.match(line, /overflow-wrap:\s*break-word\s*;\s*overflow-wrap:\s*anywhere/, line);
    }
  }

  // Mỗi backdrop-filter phải có -webkit-backdrop-filter đứng ngay trước
  for (const line of apkLines) {
    if (/(^|[\s;{])backdrop-filter\s*:/.test(line)) {
      assert.match(line, /-webkit-backdrop-filter\s*:[^;]+;\s*backdrop-filter\s*:/, line);
    }
  }
});

test("7. Khung chat cá nhân & nhóm giống APK (tiêu đề, tên trong nhóm, mốc giờ 30p, hệ thống tự xóa/phó nhóm, thẻ GỌI LẠI, tim góc bóng, cuộn xuống, placeholder, bảng ⋯)", async () => {
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/update_auto_delete_chat") return { ok: true };
      if (cleanUrl === "/api/svc/get_quick_messages") return { items: [] };
      if (cleanUrl === "/api/svc/send_friend_request") {
        return { ok: true };
      }
      return undefined;
    },
  });

  // 1. Đầu khung chat nhóm & cá nhân
  const groupRow = { type: "group", id: "9005", name: "AI học hỏi", member_count: 2 };
  env.hooks.openThread(groupRow);
  await flush();
  assert.equal(env.byId.get("chat-sub").querySelector(".chat-sub-main").textContent, "2 thành viên");
  const grpIdSpan = env.byId.get("chat-sub").querySelector(".chat-sub-id");
  assert.ok(grpIdSpan);
  assert.ok(grpIdSpan.querySelector("button"));
  assert.equal(grpIdSpan.querySelector("button").textContent, "9005");

  const peerRow = { type: "user", id: "305", name: "Bot Thử" };
  env.hooks.openThread(peerRow);
  await flush();
  assert.equal(env.byId.get("chat-sub").querySelector(".chat-sub-main").textContent, "Bạn bè");
  assert.equal(env.byId.get("btn-call").hidden, false);
  assert.equal(env.byId.get("btn-video").hidden, false);

  // 2. Tên người gửi trong bong bóng (.who.who-in) vs sticker trơn (.sticker-row) trong nhóm
  env.hooks.openThread(groupRow);
  await flush();
  const noon = new Date();
  noon.setHours(12, 0, 0, 0);
  const baseTs = Math.floor(noon.getTime() / 1000);
  const m1 = env.hooks.normMsg({
    id: "m1",
    kind: "text",
    sender_id: "305",
    sender_name: "Bot Thử",
    text: "Chào cả nhóm",
    ts: baseTs,
    out: false,
  }, groupRow);
  const m2 = env.hooks.normMsg({
    id: "m2",
    kind: "sticker",
    sender_id: "306",
    sender_name: "Linh",
    sticker: { id: "1001", catId: "1", url: "https://zalo.me/st/1001.webp" },
    ts: baseTs + 10,
    out: false,
  }, groupRow);
  env.hooks.S.msgs = [m1, m2];
  env.hooks.renderMsgs();

  const msgsBox = env.byId.get("msgs");
  const m1Row = msgsBox.querySelector('[data-msg-id="m1"]');
  const m2Row = msgsBox.querySelector('[data-msg-id="m2"]');
  assert.ok(m1Row);
  assert.ok(m2Row);
  const whoIn = m1Row.querySelector(".bub .who.who-in");
  assert.ok(whoIn);
  assert.equal(whoIn.textContent, "Bot Thử");
  assert.equal(m1Row.querySelector(".mcol > .who"), null);

  assert.equal(m2Row.classList.contains("sticker-row"), true);
  assert.ok(m2Row.querySelector(".sticker-bare"));
  const stickerWho = m2Row.querySelector(".mcol > .who");
  assert.ok(stickerWho);
  assert.equal(stickerWho.textContent, "Linh");
  assert.equal(m2Row.querySelector(".sticker-bare .who.who-in"), null);

  // 3. Mốc thời gian fmtChatTimePill & tách mốc > 30 phút (1900 giây)
  const todaySec = Math.floor(Date.now() / 1000);
  const yesterdaySec = todaySec - 86400;
  const oldDate = new Date(2025, 0, 15, 9, 5, 0);
  const oldSec = Math.floor(oldDate.getTime() / 1000);
  assert.match(env.hooks.fmtChatTimePill(todaySec), /^\d{2}:\d{2} Hôm nay$/);
  assert.match(env.hooks.fmtChatTimePill(yesterdaySec), /^\d{2}:\d{2} Hôm qua$/);
  assert.equal(env.hooks.fmtChatTimePill(oldSec), "09:05 15/01/2025");

  env.hooks.S.msgs = [
    env.hooks.normMsg({ id: "gap-1", kind: "text", sender_id: "305", text: "Tin 1", ts: baseTs, out: false }, groupRow),
    env.hooks.normMsg({ id: "gap-2", kind: "text", sender_id: "305", text: "Tin 2", ts: baseTs + 1900, out: false }, groupRow),
  ];
  const gapItems = env.hooks.collectMsgRenderItems();
  const dayItems = gapItems.filter((it) => it.kind === "day");
  assert.equal(dayItems.length, 2);
  assert.ok(dayItems[0].key.startsWith("day:"));
  assert.ok(dayItems[1].key.startsWith("ts:"));

  // 4. Tin nhắn hệ thống: TIN NHẮN TỰ XÓA + "Thay đổi" (#zalo-ttl-dlg) + phó nhóm (.sys-key)
  env.hooks.openThread(peerRow);
  await flush();
  env.hooks.S.msgs = [
    env.hooks.normMsg({ id: "sys-ttl-1", kind: "system", text: "Bạn đặt thời gian tự xóa là 1 ngày.", ts: baseTs }, peerRow),
    env.hooks.normMsg({ id: "sys-key-1", kind: "system", text: "Bạn đã bổ nhiệm Bot Thử làm phó nhóm", ts: baseTs + 10 }, peerRow),
    // 5. Thẻ cuộc gọi nhỡ (GỌI LẠI)
    env.hooks.normMsg({ id: "call-cb-1", kind: "system", text: "Cuộc gọi nhỡ", call_record: { missed: true, is_video: false }, ts: baseTs + 20, sender_id: "me" }, peerRow),
  ];
  env.hooks.renderMsgs();

  const sysKids = [...msgsBox.children];
  const secDivIdx = sysKids.findIndex((c) => c.classList && c.classList.contains("sec-div"));
  const sysTtlIdx = sysKids.findIndex((c) => c.classList && c.classList.contains("sys-ttl"));
  assert.ok(secDivIdx >= 0);
  assert.equal(sysTtlIdx, secDivIdx + 1);
  assert.ok(sysKids[secDivIdx].textContent.includes("TIN NHẮN TỰ XÓA"));
  const sysTtlEl = sysKids[sysTtlIdx];
  assert.equal(sysTtlEl.classList.contains("sysmsg"), true);
  assert.equal(sysTtlEl.classList.contains("sys-pill"), true);
  const changeBtn = sysTtlEl.querySelector(".sys-act-link");
  assert.ok(changeBtn);
  assert.equal(changeBtn.textContent, "Thay đổi");

  changeBtn.click();
  const ttlDlg = env.doc.getElementById("zalo-ttl-dlg");
  assert.ok(ttlDlg);
  findButtonByText(ttlDlg, "7 ngày").click();
  await flush();
  const ttlCall = env.fetchCalls.find((c) => c.cleanUrl === "/api/svc/update_auto_delete_chat");
  assert.ok(ttlCall);
  assert.deepEqual(ttlCall.body, { thread_id: "305", type: "user", ttl: 7 * 86400000 });
  assert.equal(env.doc.getElementById("zalo-ttl-dlg"), null);

  const sysKeyEl = msgsBox.querySelector(".sysmsg.sys-pill.sys-key");
  assert.ok(sysKeyEl);
  assert.ok(sysKeyEl.querySelector('.sysico-key svg[data-i="key"]'));

  const callCard = msgsBox.querySelector(".sysmsg.call-card.missed");
  assert.ok(callCard);
  const cbBtn = callCard.querySelector(".call-card-cb");
  assert.ok(cbBtn);
  assert.equal(cbBtn.textContent, "GỌI LẠI");

  // 6. Nút tim góc bóng (.bub-qrx) & không làm hỏng reactChips(m)
  const rxMsg = env.hooks.normMsg({
    id: "rx-1",
    raw: { msgId: "rx-m1", cliMsgId: "rx-c1", uidFrom: "305" },
    sender_id: "305",
    sender_name: "Bot Thử",
    kind: "text",
    text: "Thử nút tim góc bóng",
    ts: baseTs + 30,
    out: false,
  }, peerRow);
  env.hooks.S.msgs = [rxMsg];
  env.hooks.S.reacts = {};
  env.hooks.renderMsgs();

  let rxRow = msgsBox.querySelector('[data-msg-id="rx-1"]');
  assert.ok(rxRow);
  assert.ok(rxRow.querySelector(".bub .bub-qrx"));
  assert.equal(rxRow.classList.contains("has-rx"), false);
  assert.equal(rxRow.querySelector(".rchips"), null);
  assert.equal(env.hooks.reactChips(rxMsg), null);

  env.hooks.applyReactionEvent({
    thread_type: "user",
    thread_id: "305",
    message_id: "rx-m1",
    cli_msg_id: "rx-c1",
    sender_id: "305",
    icon: "/-heart",
  });
  env.hooks.renderMsgs();
  rxRow = msgsBox.querySelector('[data-msg-id="rx-1"]');
  assert.equal(rxRow.classList.contains("has-rx"), true);
  assert.ok(rxRow.querySelector(".rchips"));

  // Ảnh không chú thích (.bub-media có overflow: hidden) không chèn .bub-qrx gây cắt/đè giờ
  env.hooks.S.msgs = [env.hooks.normMsg({
    id: "rx-img-1",
    raw: { msgId: "rx-img-m1", cliMsgId: "rx-img-c1", uidFrom: "305" },
    sender_id: "305",
    sender_name: "Bot Thử",
    kind: "photo",
    file_url: "https://example.com/a.jpg",
    thumb_url: "https://example.com/a.jpg",
    ts: baseTs + 40,
    out: false,
  }, peerRow)];
  env.hooks.S.reacts = {};
  env.hooks.renderMsgs();
  const imgRow = msgsBox.querySelector('[data-msg-id="rx-img-1"]');
  assert.ok(imgRow && imgRow.querySelector(".bub.bub-media"));
  assert.equal(imgRow.querySelector(".bub-qrx"), null);

  // 7. Placeholder động "Tin nhắn" <-> "Tin nhắn tự xóa" (bao gồm khi lịch sử còn tin bật TTL nhưng vừa tắt về 0)
  const msgIn = env.byId.get("msg-in");
  env.hooks.S.msgs = [env.hooks.normMsg({ id: "sys-ttl-1", kind: "system", text: "Bạn đặt thời gian tự xóa là 1 ngày.", ts: baseTs }, peerRow)];
  env.hooks.S.zaloTtlByThread = { "user|305": 0 };
  env.hooks.S.threadAd = null;
  env.hooks.syncComposerPlaceholder();
  assert.equal(msgIn.getAttribute("data-placeholder"), "Tin nhắn");
  assert.equal(msgIn.classList.contains("is-ttl-mode"), false);

  env.hooks.S.zaloTtlByThread["user|305"] = 1;
  env.hooks.syncComposerPlaceholder();
  assert.equal(msgIn.getAttribute("data-placeholder"), "Tin nhắn tự xóa");
  assert.equal(msgIn.classList.contains("is-ttl-mode"), true);

  // 8. Bảng đính kèm 4 cột (#btn-more -> .pop.apk-more-grid)
  const moreBtn = env.byId.get("btn-more");
  moreBtn.click();
  let morePop = env.doc.querySelector(".pop.apk-more-grid");
  assert.ok(morePop);
  const moreCells = morePop.querySelectorAll(".more-cell");
  assert.equal(moreCells.length, 12);
  const cellLabels = moreCells.map((c) => c.querySelector(".mm-lbl").textContent);
  for (const lbl of [
    "Tài liệu", "Vị trí", "Danh thiếp", "Bình chọn", "Nhắc hẹn", "Tin nhắn nhanh",
    "Kiểu chữ", "Vẽ hình", "Nhãn dán", "Chuyển tiền", "Tự xoá sau…", "Gửi 👍",
  ]) {
    assert.ok(cellLabels.includes(lbl), "Thiếu ô trong bảng đính kèm: " + lbl);
  }
  const raloSec = morePop.querySelector(".more-ralo-sec");
  assert.ok(raloSec);
  assert.ok(raloSec.textContent.includes("Lịch hẹn tự xoá"));
  assert.ok(raloSec.textContent.includes("Dịch vụ hội thoại"));

  findButtonByText(morePop, "Vị trí").click();
  assert.match(env.byId.get("toast").textContent, /chưa hỗ trợ/i);

  moreBtn.click();
  morePop = env.doc.querySelector(".pop.apk-more-grid");
  findButtonByText(morePop, "Tự xoá sau…").click();
  assert.equal(env.byId.get("ttl-pop").hidden, false);
});

test("8. Kiểm tra tĩnh khung chat APK trong index.html và app.css (Safari 15 + 348px + màn rộng)", () => {
  assert.match(indexHtml, /id="btn-scroll-bottom"[\s\S]*?<span data-i="arrow_down"><\/span>/);
  assert.match(appJs, /arrow_down:\s*'<path d="M7 7l5 5 5-5"\/><path d="M7 13l5 5 5-5"\/>'/);
  assert.match(indexHtml, /id="msg-in"[^>]*data-placeholder="Tin nhắn"/);

  for (const selectorRe of [
    /\.sec-div\s*\{/,
    /\.sysmsg\.sys-pill\s*\{/,
    /\.sysmsg\.call-card\s*\{/,
    /\.bub-qrx\s*\{/,
    /\.pop\.apk-more-grid\s*\{/,
    /\.more-grid\s*\{/,
    /\.who\.who-in\s*\{/,
    /html\[data-bp="phone"\]\s+#chat-sub\s+\.chat-sub-id\s*\{/,
    /html\[data-bp="phone"\]\s+#pane-chat\[data-thread-type="group"\]\s+#chat-sub\s*\{/,
  ]) {
    assert.match(appCss, selectorRe, "Thiếu rule CSS mục 5: " + selectorRe);
  }

  const sec5Idx = appCss.search(/\/\*\s*5\.\s*Khung chat/i);
  const apkIdx = appCss.indexOf("/* 1. Đầu trang Thông tin hội thoại");
  const checkSlice = sec5Idx >= 0 ? appCss.slice(sec5Idx) : appCss.slice(apkIdx);
  const lines = checkSlice.split("\n");

  assert.equal(checkSlice.includes("color-mix("), false);
  assert.equal(checkSlice.includes(":has("), false);
  for (const line of lines) {
    if (line.includes(":focus-visible")) {
      const selectorPart = line.split("{")[0];
      assert.equal(selectorPart.includes(","), false, "Không được gộp :focus-visible với bộ chọn khác: " + line);
    }
    if (/overflow-wrap:\s*anywhere/.test(line)) {
      assert.match(line, /overflow-wrap:\s*break-word\s*;\s*overflow-wrap:\s*anywhere/, line);
    }
    if (/(^|[\s;{])backdrop-filter\s*:/.test(line)) {
      assert.match(line, /-webkit-backdrop-filter\s*:[^;]+;\s*backdrop-filter\s*:/, line);
    }
  }
});

test("9. Codex 2 #1: Lịch sử điều hướng & Back trên Chrome đi qua từng bước danh sách ↔ chat nhóm ↔ Thông tin ↔ Quản lý nhóm", async () => {
  const env = createVm({
    innerWidth: 348,
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_group_info") {
        return { gridInfoMap: { "9005": { groupId: "9005", name: "Nhóm Back", creatorId: "100", adminIds: [], memberIds: ["100", "201"], setting: {} } } };
      }
      if (cleanUrl === "/api/svc/get_group_blocked_members") return { blocked_members: [] };
      if (cleanUrl === "/api/svc/get_mute") return { groupChatEntries: [], chatEntries: [] };
      if (cleanUrl === "/api/svc/get_hidden_conversations") return { threads: [] };
      if (cleanUrl === "/api/svc/get_group_link") return { enabled: 0, link: "" };
      if (cleanUrl === "/api/svc/get_list_board") return { items: [] };
      if (cleanUrl === "/api/svc/get_auto_delete_chat") return { convers: [] };
      return undefined;
    },
  });
  const groupRow = { type: "group", id: "9005", name: "Nhóm Back", member_count: 2 };
  env.hooks.S.groups = [groupRow];
  env.hooks.S.conv["group|9005"] = { thread_type: "group", thread_id: "9005", name: "Nhóm Back" };

  // 1. Mở chat nhóm -> hash #/group/9005
  env.hooks.openThread(groupRow);
  await flush();
  assert.equal(env.ctx.location.hash, "#/group/9005");
  assert.equal(env.byId.get("app").dataset.pane, "main");

  // 2. Mở Thông tin -> hash #/group/9005/info
  env.byId.get("btn-info").click();
  await flush();
  assert.equal(env.hooks.S.infoPage, true);
  assert.equal(env.ctx.location.hash, "#/group/9005/info");

  // 3. Mở Quản lý nhóm -> hash #/group/9005/info/gsettings
  findButtonByText(env.byId.get("info"), "Quản lý nhóm").click();
  await flush();
  assert.equal(env.hooks.S.infoSub, "gsettings");
  assert.equal(env.ctx.location.hash, "#/group/9005/info/gsettings");

  // Back 1: Quản lý nhóm -> Thông tin
  assert.equal(env.ctx.history.back(), true);
  assert.equal(env.hooks.S.infoPage, true);
  assert.equal(env.hooks.S.infoSub, null);
  assert.equal(env.ctx.location.hash, "#/group/9005/info");

  // Back 2: Thông tin -> Chat nhóm
  assert.equal(env.ctx.history.back(), true);
  assert.equal(env.hooks.S.infoPage, false);
  assert.equal(env.hooks.S.cur.id, "9005");
  assert.equal(env.byId.get("app").dataset.pane, "main");
  assert.equal(env.ctx.location.hash, "#/group/9005");

  // Back 3: Chat nhóm -> Danh sách (không thoát WebUI)
  assert.equal(env.ctx.history.back(), true);
  assert.equal(env.hooks.S.cur, null);
  assert.equal(env.byId.get("app").dataset.pane, "list");
  assert.equal(env.ctx.location.hash, "");
});

test("10. Codex 2 #2: Nút + -> Cloud của tôi chuyển qua convRow() để không bị #/undefined/undefined", async () => {
  const env = createVm();
  env.hooks.S.friends = [
    { id: "990001", type: "user", name: "Cloud của tôi", is_cloud: true },
  ];
  env.hooks.S.conv["user|990001"] = {
    thread_id: "990001",
    thread_type: "user",
    name: "Cloud của tôi",
    is_cloud: true,
  };

  env.byId.get("btn-list-plus").click();
  const pop = env.doc.querySelector(".pop");
  assert.ok(pop);
  findButtonByText(pop, "Cloud của tôi").click();
  await flush();

  assert.ok(env.hooks.S.cur);
  assert.equal(env.hooks.S.cur.id, "990001");
  assert.equal(env.hooks.S.cur.type, "user");
  assert.equal(env.ctx.location.hash, "#/user/990001");
  assert.ok(env.fetchCalls.some((c) => c.cleanUrl === "/api/thread/990001/history"));
});

test("11. Codex 2 #3: Bấm tên và ảnh người gửi trong nhóm mở trang cá nhân theo sender.id", async () => {
  const env = createVm({
    fetchHandler: async (cleanUrl, _init, body) => {
      if (cleanUrl === "/api/svc/get_user_info") {
        return {
          changed_profiles: {
            [body.user_id]: {
              userId: body.user_id,
              displayName: "Nguyễn Thử",
              phoneNumber: "84901234567",
              status: "Xin chào Ralo",
            },
          },
        };
      }
      return undefined;
    },
  });
  const groupRow = { type: "group", id: "9005", name: "Nhóm Test", member_count: 2 };
  env.hooks.openThread(groupRow);
  await flush();

  const mText = env.hooks.normMsg({
    id: "g-m1",
    kind: "text",
    sender_id: "305",
    sender_name: "Nguyễn Thử",
    text: "Chào nhóm",
    ts: 1765704600,
    out: false,
  }, groupRow);
  const mSticker = env.hooks.normMsg({
    id: "g-m2",
    kind: "sticker",
    sender_id: "306",
    sender_name: "Linh",
    sticker: { id: "1001", catId: "1", url: "https://zalo.me/st/1001.webp" },
    ts: 1765704900,
    out: false,
  }, groupRow);
  env.hooks.S.msgs = [mText, mSticker];
  env.hooks.renderMsgs();

  const msgsBox = env.byId.get("msgs");
  const row1 = msgsBox.querySelector('[data-msg-id="g-m1"]');
  const row2 = msgsBox.querySelector('[data-msg-id="g-m2"]');

  // Bấm tên trong bong bóng (.who.who-in)
  row1.querySelector(".who.who-in").click();
  await flush();
  let dlg = env.doc.getElementById("user-profile-dlg");
  assert.ok(dlg);
  assert.ok(dlg.textContent.includes("Nguyễn Thử"));
  assert.ok(dlg.textContent.includes("+84901234567"));
  assert.ok(env.fetchCalls.some((c) => c.cleanUrl === "/api/svc/get_user_info" && c.body.user_id === "305"));
  findButtonByText(dlg, "Đóng").click();
  assert.equal(env.doc.getElementById("user-profile-dlg"), null);

  // Bấm ảnh đại diện (.msg > .av)
  row1.querySelector(":scope > .av").click();
  await flush();
  dlg = env.doc.getElementById("user-profile-dlg");
  assert.ok(dlg);
  assert.ok(dlg.textContent.includes("305"));
  findButtonByText(dlg, "Đóng").click();

  // Bấm tên ngoài bong bóng (.mcol > .who của sticker) -> bấm Nhắn tin mở chat 1-1
  row2.querySelector(".mcol > .who").click();
  await flush();
  dlg = env.doc.getElementById("user-profile-dlg");
  assert.ok(dlg);
  assert.ok(env.fetchCalls.some((c) => c.cleanUrl === "/api/svc/get_user_info" && c.body.user_id === "306"));
  findButtonByText(dlg, "Nhắn tin").click();
  await flush();
  assert.equal(env.hooks.S.cur.id, "306");
  assert.equal(env.hooks.S.cur.type, "user");
});

test("12. Codex 2 #4: Ảnh, file, link / Link nhóm / Bảng tin nhóm / Nhóm chung mở đúng màn con và quay lại Thông tin", async () => {
  const { groupRow, members } = makeGroupFixtures();
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_group_info") {
        return { gridInfoMap: { "9001": { groupId: "9001", name: "Nhóm Ralo APK", creatorId: "100", adminIds: [], memberIds: ["100", "201"], setting: {} } } };
      }
      if (cleanUrl === "/api/svc/get_mute") return { groupChatEntries: [], chatEntries: [] };
      if (cleanUrl === "/api/svc/get_hidden_conversations") return { threads: [] };
      if (cleanUrl === "/api/svc/get_block_list") return { profiles: [] };
      if (cleanUrl === "/api/svc/get_group_link") return { enabled: 1, link: "https://zalo.me/g/sub9001" };
      if (cleanUrl === "/api/svc/get_list_board") return { items: [{ boardType: 1, id: "b1", title: "Thông báo họp" }] };
      if (cleanUrl === "/api/svc/get_auto_delete_chat") return { convers: [] };
      return undefined;
    },
  });
  env.hooks.S.people.set("100", members[0]);
  env.hooks.S.people.set("201", members[1]);
  env.hooks.S.groups = [groupRow];
  env.hooks.openThread(groupRow);
  await flush();
  env.hooks.S.msgs = [];
  for (let i = 1; i <= 10; i++) {
    env.hooks.S.msgs.push(env.hooks.normMsg({ id: "p-" + i, kind: "photo", file_name: i + ".jpg", file_url: "https://cdn/" + i + ".jpg", ts: 1765704600 + i }, groupRow));
  }
  env.byId.get("btn-info").click();
  await flush();

  const infoBox = env.byId.get("info");
  // 1. Ảnh, file, link -> mở màn con archive hiện đủ 10 ảnh & quay lại Thông tin
  infoBox.querySelector(".apk-arch-go").click();
  assert.equal(env.hooks.S.infoSub, "archive");
  assert.equal(infoBox.querySelectorAll(".igrid a").length, 10);
  infoBox.querySelector(".info-h.sub button.back").click();
  assert.equal(env.hooks.S.infoSub, null);

  // 2. Link nhóm -> mở màn con glink chứa link nhóm & quay lại Thông tin
  findButtonByText(infoBox, "Link nhóm").click();
  assert.equal(env.hooks.S.infoSub, "glink");
  assert.ok(infoBox.textContent.includes("https://zalo.me/g/sub9001"));
  infoBox.querySelector(".info-h.sub button.back").click();
  assert.equal(env.hooks.S.infoSub, null);

  // 3. Bảng tin nhóm -> mở màn con gboard chứa mục bảng tin & quay lại Thông tin
  findButtonByText(infoBox, "Bảng tin nhóm").click();
  assert.equal(env.hooks.S.infoSub, "gboard");
  assert.ok(infoBox.textContent.includes("Thông báo họp"));
  infoBox.querySelector(".info-h.sub button.back").click();
  assert.equal(env.hooks.S.infoSub, null);

  // 4. Thông tin người -> Nhóm chung -> mở màn con common_groups & quay lại Thông tin
  const peerRow = { type: "user", id: "201", name: "Nguyễn Thử" };
  env.hooks.openThread(peerRow);
  await flush();
  env.byId.get("btn-info").click();
  await flush();
  findButtonByText(infoBox, "Nhóm chung (1)").click();
  assert.equal(env.hooks.S.infoSub, "common_groups");
  assert.ok(infoBox.textContent.includes("Nhóm Ralo APK"));
  infoBox.querySelector(".info-h.sub button.back").click();
  assert.equal(env.hooks.S.infoSub, null);
});

test("13. Codex 2 #6: Chạm video mở trình xem toàn màn hình và cho vuốt giữa ảnh và video", async () => {
  const env = createVm();
  const peerRow = { type: "user", id: "201", name: "Minh Anh" };
  env.hooks.openThread(peerRow);
  await flush();

  const imgMsg = env.hooks.normMsg({
    id: "m-img-1",
    kind: "photo",
    file_name: "a.jpg",
    file_url: "https://cdn.example.com/a.jpg",
    ts: 1765704600,
    out: false,
  }, peerRow);
  const vidMsg = env.hooks.normMsg({
    id: "m-vid-1",
    kind: "video",
    file_name: "clip.mp4",
    file_url: "https://cdn.example.com/clip.mp4",
    thumb_url: "https://cdn.example.com/clip.jpg",
    ts: 1765704610,
    out: false,
  }, peerRow);
  env.hooks.S.msgs = [imgMsg, vidMsg];
  env.hooks.renderMsgs();

  const mediaList = env.hooks.collectThreadPhotos(env.hooks.S.msgs);
  assert.equal(mediaList.length, 2);
  assert.equal(mediaList[0].kind, "photo");
  assert.equal(mediaList[1].kind, "video");

  // Chạm video trong bong bóng -> mở #lightbox ở mục 2 / 2 với thẻ <video class="lb-vid">
  const vidPlayBtn = env.byId.get("msgs").querySelector(".vid-play");
  assert.ok(vidPlayBtn);
  vidPlayBtn.click();
  const lb = env.doc.getElementById("lightbox");
  assert.ok(lb);
  assert.equal(lb.querySelector(".lb-count").textContent, "2 / 2");
  const lbVid = lb.querySelector("video.lb-vid");
  const lbImg = lb.querySelector("img.lb-img");
  assert.ok(lbVid);
  assert.equal(lbVid.hidden, false);
  assert.equal(lbImg.hidden, true);
  assert.match(lbVid.src, /\/api\/file\/view\?.*msg_id=m-vid-1/);

  // Vuốt phải -> sang mục 1 / 2 (ảnh)
  const stage = lb.querySelector(".lb-stage");
  stage.dispatchEvent({ type: "touchstart", touches: [{ clientX: 60, clientY: 200 }] });
  stage.dispatchEvent({ type: "touchend", changedTouches: [{ clientX: 180, clientY: 205 }] });
  assert.equal(lb.querySelector(".lb-count").textContent, "1 / 2");
  assert.equal(lbVid.hidden, true);
  assert.equal(lbImg.hidden, false);

  // Vuốt trái -> quay lại mục 2 / 2 (video)
  stage.dispatchEvent({ type: "touchstart", touches: [{ clientX: 200, clientY: 200 }] });
  stage.dispatchEvent({ type: "touchend", changedTouches: [{ clientX: 80, clientY: 204 }] });
  assert.equal(lb.querySelector(".lb-count").textContent, "2 / 2");
  assert.equal(lbVid.hidden, false);
  assert.equal(lbImg.hidden, true);

  env.hooks.closeLightbox();
  assert.equal(env.doc.getElementById("lightbox"), null);
});

test("14. Codex 2 #8: refreshPeople() giữ phụ đề nhóm '2 thành viên' trên điện thoại, không làm lộ threadId", async () => {
  const env = createVm({ innerWidth: 348 });
  const groupRow = { type: "group", id: "9005", name: "AI học hỏi", member_count: 2 };
  env.hooks.S.conv["group|9005"] = { thread_type: "group", thread_id: "9005", name: "AI học hỏi", member_count: 2 };
  env.hooks.openThread(groupRow);
  await flush();

  assert.equal(env.byId.get("chat-sub").querySelector(".chat-sub-main").textContent, "2 thành viên");
  env.hooks.refreshPeople();
  const subMain = env.byId.get("chat-sub").querySelector(".chat-sub-main");
  const subId = env.byId.get("chat-sub").querySelector(".chat-sub-id");
  assert.ok(subMain, "Phải giữ .chat-sub-main sau refreshPeople");
  assert.equal(subMain.textContent, "2 thành viên");
  assert.ok(subId, "threadId phải nằm trong .chat-sub-id để CSS phone ẩn đi");
  assert.equal(subId.querySelector("button").textContent, "9005");
});
