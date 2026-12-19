"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");
const vm = require("node:vm");

const ui = path.join(__dirname, "../static/zalo");
const read = (file) => fs.readFileSync(path.join(ui, file), "utf8");
const html = read("index.html");
const errorsJs = read("errors.js");
const app = read("app.js");
const peer = { type: "user", id: "201", name: "Minh <img src=x>" };
const group = {
  type: "group", id: "9001", name: "Nhóm mẫu", member_count: 2,
  members: [{ id: "100", name: "Lan", avatar: "/lan.jpg" }, { id: "201", name: "Minh", avatar: "/minh.jpg" }],
};
const flush = async (ticks = 8) => {
  for (let i = 0; i < ticks; i++) await new Promise((resolve) => setImmediate(resolve));
};

const HTML_IDS = new Set(Array.from(html.matchAll(/\bid="([^"]+)"/g), (m) => m[1]));

function createMockDom() {
  const detachedById = new Map();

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
      if (!tokens.length || !matchesCompound(el, tokens[tokens.length - 1])) continue;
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
  let headEl = null;
  let bodyEl = null;
  let doc = null;

  function collectOptions(node, out = []) {
    for (const c of node.children || []) {
      if (!c || c.nodeType !== 1) continue;
      if (c.tagName === "OPTION") out.push(c);
      else if (c.tagName === "OPTGROUP") collectOptions(c, out);
    }
    return out;
  }

  function makeEl(id, tag = "div") {
    const upperTag = tag.toUpperCase();
    const attrs = {};
    const classes = new Set();
    const captureListeners = {};
    const bubbleListeners = {};
    const children = [];
    let elId = id || "";
    let val = "";
    let hasVal = false;
    let checked = false;
    let selected = false;
    let selectCleared = false;

    const datasetStore = {};
    const datasetProxy = new Proxy(datasetStore, {
      set(target, prop, value) {
        const s = String(value);
        target[prop] = s;
        attrs["data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())] = s;
        return true;
      },
      deleteProperty(target, prop) {
        delete target[prop];
        delete attrs["data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase())];
        return true;
      },
    });

    const el = {
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "", setProperty(k, v) { this[k] = v; } },
      dataset: datasetProxy,
      children,
      childNodes: children,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      offsetWidth: 200,
      offsetHeight: 200,
      disabled: false,
      parentElement: null,
      parentNode: null,
      get id() { return elId; },
      set id(v) {
        elId = String(v || "");
        if (elId) attrs.id = elId;
        else delete attrs.id;
      },
      get checked() { return checked; },
      set checked(v) { checked = Boolean(v); },
      get selected() { return selected; },
      set selected(v) {
        const next = Boolean(v);
        selected = next;
        if (next && upperTag === "OPTION") {
          let p = el.parentNode;
          if (p && p.tagName === "OPTGROUP") p = p.parentNode;
          if (p && p.tagName === "SELECT") {
            for (const o of collectOptions(p)) {
              if (o !== el) o.selected = false;
            }
          }
        }
      },
      get options() { return upperTag === "SELECT" ? collectOptions(el) : undefined; },
      get selectedIndex() {
        if (upperTag !== "SELECT") return undefined;
        const opts = collectOptions(el);
        const idx = opts.findIndex((o) => o.selected);
        if (idx >= 0) return idx;
        return selectCleared || !opts.length ? -1 : 0;
      },
      get value() {
        if (upperTag === "SELECT") {
          const opts = collectOptions(el);
          const picked = opts.find((o) => o.selected);
          if (picked) return picked.value;
          return selectCleared || !opts.length ? "" : opts[0].value;
        }
        if (upperTag === "OPTION" && !hasVal) return el.textContent.trim();
        return val;
      },
      set value(v) {
        const s = v === null || v === undefined ? "" : String(v);
        if (upperTag === "SELECT") {
          const opts = collectOptions(el);
          const matched = opts.find((o) => o.value === s);
          for (const o of opts) o.selected = o === matched;
          selectCleared = !matched;
          return;
        }
        val = s;
        hasVal = true;
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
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
      set innerHTML(v) {
        children.length = 0;
        el._innerHTML = String(v);
      },
      get innerHTML() { return el._innerHTML || ""; },
      get firstChild() { return children[0] || null; },
      get textContent() {
        return children.map((c) => (c && c.textContent !== null && c.textContent !== undefined ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        children.push({ nodeType: 3, textContent: String(v) });
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") elId = s;
        else if (k === "class") el.className = s;
        else if (k === "disabled") el.disabled = true;
        else if (k === "checked") checked = true;
        else if (k === "selected") selected = true;
        else if (k === "value") { if (upperTag !== "SELECT") { val = s; hasVal = true; } }
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          datasetProxy[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "disabled") el.disabled = false;
        if (k === "checked") checked = false;
        if (k === "selected") selected = false;
        if (k === "value" && upperTag !== "SELECT") { val = ""; hasVal = false; }
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          delete datasetProxy[camel];
        }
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
        const eventPath = [];
        let cur = el;
        while (cur) {
          eventPath.push(cur);
          cur = cur.parentNode;
        }
        for (let i = eventPath.length - 1; i >= 0 && !stopped; i--) {
          const node = eventPath[i];
          const list = node._captureListeners && node._captureListeners[evType];
          if (!list || !list.length) continue;
          ev.currentTarget = node;
          for (const fn of [...list]) {
            fn.call(node, ev);
            if (immediateStopped) break;
          }
        }
        for (let i = 0; i < eventPath.length && !stopped; i++) {
          if (i > 0 && ev.bubbles === false) break;
          const node = eventPath[i];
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
      click() {
        if (el.disabled) return;
        if (el.tagName === "INPUT" && el.type === "checkbox") {
          checked = !checked;
          el.dispatchEvent({ type: "click", bubbles: true });
          el.dispatchEvent({ type: "change", bubbles: true });
          return;
        }
        el.dispatchEvent({ type: "click", bubbles: true });
      },
      append(...cs) {
        const wasEmptySelect = upperTag === "SELECT" && collectOptions(el).length === 0;
        for (const c of cs) {
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType === 11) {
            for (const fc of c.children) {
              if (fc && fc.nodeType) { fc.parentElement = el; fc.parentNode = el; }
              children.push(fc);
            }
            c.children.length = 0;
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
        if (wasEmptySelect && collectOptions(el).length > 0) selectCleared = false;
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
            c.children.length = 0;
            continue;
          }
          if (c.nodeType) {
            if (c.parentNode && Array.isArray(c.parentNode.children)) {
              const oldIdx = c.parentNode.children.indexOf(c);
              if (oldIdx >= 0) c.parentNode.children.splice(oldIdx, 1);
            }
            c.parentElement = el;
            c.parentNode = el;
          }
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(newNode, refNode) {
        if (!newNode) return newNode;
        if (newNode.nodeType === 11) {
          const frags = [...newNode.children];
          newNode.children.length = 0;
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
        selectCleared = false;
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
      remove() {
        const p = el.parentNode;
        if (p && Array.isArray(p.children)) {
          const idx = p.children.indexOf(el);
          if (idx >= 0) p.children.splice(idx, 1);
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      focus() { if (doc) doc.activeElement = el; },
      blur() { if (doc && doc.activeElement === el) doc.activeElement = bodyEl; },
      select() {},
      scrollIntoView() {},
      matches(sel) { return matchesSelector(el, sel); },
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
    for (const prop of ["type", "alt", "src", "href", "title"]) {
      Object.defineProperty(el, prop, {
        enumerable: true,
        get() { return attrs[prop] || ""; },
        set(v) { if (v === null || v === undefined) delete attrs[prop]; else attrs[prop] = String(v); },
      });
    }
    if (id) attrs.id = id;
    return el;
  }

  rootEl = makeEl("", "html");
  headEl = makeEl("", "head");
  bodyEl = makeEl("", "body");
  rootEl.append(headEl, bodyEl);

  const infoEl = makeEl("info", "aside");
  const toastEl = makeEl("toast", "div");
  toastEl.hidden = true;
  const msgInEl = makeEl("msg-in", "div");
  msgInEl.setAttribute("data-placeholder", "Tin nhắn");
  const composerEl = makeEl("composer", "div");
  const ctoolsEl = makeEl("", "div");
  ctoolsEl.className = "ctools";
  const btnTtlEl = makeEl("btn-ttl", "button");
  btnTtlEl.append(makeEl("ttl-chip", "span"));
  ctoolsEl.append(btnTtlEl, makeEl("btn-more", "button"), makeEl("btn-ai-assist", "button"));
  const cinputEl = makeEl("", "div");
  cinputEl.className = "cinput";
  cinputEl.append(msgInEl);
  composerEl.append(ctoolsEl, makeEl("ttl-pop", "div"), cinputEl);

  const listColEl = makeEl("listcol", "aside");
  const searchBarEl = makeEl("", "div");
  searchBarEl.className = "searchbar";
  searchBarEl.append(makeEl("q", "input"));
  listColEl.append(searchBarEl, makeEl("chips", "div"), makeEl("list", "div"), makeEl("list-foot", "div"));

  const paneChatEl = makeEl("pane-chat", "section");
  paneChatEl.className = "pane";
  const chatHeadEl = makeEl("", "header");
  chatHeadEl.className = "head";
  const headMainEl = makeEl("", "div");
  headMainEl.className = "head-main";
  headMainEl.append(makeEl("chat-name", "div"), makeEl("chat-sub", "div"));
  chatHeadEl.append(makeEl("chat-av", "div"), headMainEl, makeEl("btn-info", "button"));
  paneChatEl.append(chatHeadEl, makeEl("chat-search", "div"), makeEl("msgs", "div"), makeEl("selbar", "div"), composerEl);

  const paneSettingsEl = makeEl("pane-settings", "section");
  paneSettingsEl.className = "pane";
  const setHeadName = makeEl("", "div");
  setHeadName.className = "head-name";
  paneSettingsEl.append(setHeadName, makeEl("set-page", "div"));

  const qrEl = makeEl("qr", "div");
  const qrKindEl = makeEl("", "div");
  qrKindEl.className = "qrkind";
  qrEl.append(qrKindEl);

  const mainPaneEl = makeEl("mainpane", "main");
  mainPaneEl.append(makeEl("pane-empty", "section"), paneChatEl, paneSettingsEl);

  const appEl = makeEl("app", "div");
  appEl.append(makeEl("rail", "nav"), listColEl, mainPaneEl, infoEl);
  bodyEl.append(appEl, qrEl, toastEl);

  function findById(node, id) {
    for (const c of node.children || []) {
      if (!c || c.nodeType !== 1) continue;
      if (c.id === id) return c;
      const hit = findById(c, id);
      if (hit) return hit;
    }
    return null;
  }

  doc = {
    documentElement: rootEl,
    head: headEl,
    body: bodyEl,
    activeElement: bodyEl,
    hidden: false,
    title: "Ralo",
    execCommand: () => true,
    getElementById(id) {
      if (!id) return null;
      const live = findById(rootEl, id);
      if (live) return live;
      if (!HTML_IDS.has(id)) return null;
      if (!detachedById.has(id)) detachedById.set(id, makeEl(id, id.startsWith("btn-") ? "button" : "div"));
      return detachedById.get(id);
    },
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
    createDocumentFragment: () => makeEl("", "#fragment"),
    querySelector(sel) { return rootEl.querySelector(sel); },
    querySelectorAll(sel) { return sel === "[data-i]" ? [] : rootEl.querySelectorAll(sel); },
    addEventListener(t, fn, opts) { bodyEl.addEventListener(t, fn, opts); },
    removeEventListener(t, fn, opts) { bodyEl.removeEventListener(t, fn, opts); },
    dispatchEvent(e) { return bodyEl.dispatchEvent(e); },
  };
  return { doc };
}

async function fixture(t, row, bp, opts = {}) {
  const targetRow = { ...row };
  const { doc } = createMockDom();
  const calls = [];
  const clipboard = [];
  let duration = 0;
  let hooks;
  const activeTimers = new Set();
  const activeIntervals = new Set();
  t.after(() => {
    for (const id of activeTimers) clearTimeout(id);
    for (const id of activeIntervals) clearInterval(id);
  });

  const storage = () => {
    const map = new Map();
    return {
      getItem(k) { return map.has(k) ? map.get(k) : null; },
      setItem(k, v) { map.set(k, String(v)); },
      removeItem(k) { map.delete(k); },
    };
  };

  class MockEventSource {
    constructor() { this.readyState = 1; }
    addEventListener() {}
    close() { this.readyState = 2; }
  }

  const winListeners = {};
  const ctx = {
    document: doc,
    innerWidth: bp === "phone" ? 348 : 1280,
    innerHeight: 780,
    addEventListener(t, fn) { (winListeners[t] = winListeners[t] || []).push(fn); },
    removeEventListener(t, fn) { winListeners[t] = (winListeners[t] || []).filter((f) => f !== fn); },
    dispatchEvent(e) {
      for (const fn of [...(winListeners[e?.type] || [])]) fn(e);
      return true;
    },
    getComputedStyle: () => ({ getPropertyValue: () => "" }),
    location: new URL("https://example.test/"),
    history: {
      state: null,
      replaceState(s) { this.state = s; },
      pushState(s) { this.state = s; },
    },
    navigator: {
      platform: "Linux",
      userAgent: "Mozilla/5.0",
      clipboard: { async writeText(value) { clipboard.push(value); } },
    },
    localStorage: storage(),
    sessionStorage: storage(),
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    ResizeObserver: class { observe() {} disconnect() {} },
    MutationObserver: class { observe() {} disconnect() {} },
    EventSource: MockEventSource,
    confirm: () => true,
    URL,
    URLSearchParams,
    Response,
    Event: class { constructor(type, init) { Object.assign(this, { type, bubbles: Boolean(init?.bubbles) }); } },
    CustomEvent: class { constructor(type, init) { Object.assign(this, { type, detail: init?.detail, bubbles: Boolean(init?.bubbles) }); } },
    console,
    setTimeout(fn, ms, ...args) {
      const id = setTimeout(() => { activeTimers.delete(id); fn(...args); }, ms);
      activeTimers.add(id);
      return id;
    },
    clearTimeout(id) { activeTimers.delete(id); clearTimeout(id); },
    setInterval(fn, ms, ...args) {
      const id = setInterval(fn, ms, ...args);
      activeIntervals.add(id);
      return id;
    },
    clearInterval(id) { activeIntervals.delete(id); clearInterval(id); },
    requestAnimationFrame: (fn) => setTimeout(fn, 0),
    cancelAnimationFrame: (id) => clearTimeout(id),
    __ZALO_TEST_HOOK__: (value) => { hooks = value; },
    fetch: async (input, fetchOpts) => {
      const url = new URL(input, "https://example.test/");
      const body = fetchOpts?.body ? JSON.parse(fetchOpts.body) : null;
      calls.push({ pathname: url.pathname, body });
      if (typeof opts.onFetch === "function") {
        const custom = await opts.onFetch(url.pathname, body);
        if (custom !== undefined) return new Response(JSON.stringify(custom));
      }
      if (url.pathname === "/api/svc/set_mute") duration = body.duration;
      const entries = duration ? [{ id: targetRow.id, duration, startTime: 1, currentTime: 1 }] : [];
      const responses = Object.assign({
        "/api/status": { error: "fixture" },
        "/api/svc/get_group_info": { data: { groupId: group.id, creatorId: "100", memberIds: ["100", "201"], totalMember: 2 } },
        "/api/svc/get_group_link": { enabled: false },
        "/api/svc/get_list_board": { items: [] },
        "/api/svc/get_mute": { chatEntries: entries, groupChatEntries: entries },
        "/api/svc/get_auto_delete_chat": { convers: [{ destId: targetRow.id, ttl: 604800000 }] },
      }, opts.responses || {});
      return new Response(JSON.stringify(responses[url.pathname] || { ok: true }));
    },
  };
  ctx.window = ctx;
  ctx.self = ctx;
  ctx.globalThis = ctx;

  vm.runInNewContext(errorsJs, ctx, { filename: "errors.js" });
  vm.runInNewContext(app, ctx, { filename: "app.js" });
  await flush();

  doc.documentElement.dataset.bp = bp;
  hooks.S.cur = targetRow;
  hooks.S.uid = "100";
  hooks.S.groups = [group, { type: "group", id: "9002", name: "Nhóm khác", member_ids: ["100"] }];
  hooks.S.infoPage = bp === "phone";
  hooks.S.info = bp !== "phone";
  hooks.syncInfo();
  await flush();
  const pane = doc.querySelector("#info");
  const button = (name) => [...pane.querySelectorAll("button")].find((b) => b.querySelector(".apk-row-lbl")?.textContent === name);
  const back = () => pane.querySelector(".info-h.sub .back").click();
  return { document: doc, hooks, pane, calls, clipboard, button, back };
}

test("Trang cá nhân 348 px: ảnh mới nhất, thông tin tối giản và kho có ba thẻ", async (t) => {
  const { document, hooks, pane, clipboard, button, back } = await fixture(t, peer, "phone");
  assert.equal(pane.querySelector(".info-name").textContent, peer.name);
  assert.equal(pane.querySelector(".info-name img"), null);
  assert.doesNotMatch(pane.querySelector(".info-top").textContent, /Bạn bè|201/);
  assert.deepEqual([...pane.querySelectorAll(".iact-label")].map((el) => el.textContent),
    ["Tìm tin nhắn", "Xem trang cá nhân", "Tắt thông báo"]);
  assert.ok(button("Ảnh, file, link").querySelector(".apk-row-chev"));
  assert.equal(pane.querySelector(".info-archive-preview"), null);
  assert.doesNotMatch(pane.querySelector(".info-arch").textContent, /Chưa có/);

  pane.querySelector("#btn-info-edit").click();
  [...document.querySelectorAll(".pop button")].find((b) => b.textContent === "Chép ID").click();
  await flush();
  assert.deepEqual(clipboard, [peer.id]);

  hooks.S.msgs = Array.from({ length: 6 }, (_, i) => hooks.normMsg({
    id: "photo-" + i, kind: "photo", file_name: i + ".jpg", file_url: "https://cdn.example.test/" + i + ".jpg",
  }));
  hooks.S.hasMore = true;
  hooks.syncInfo();
  const preview = pane.querySelector(".info-archive-preview");
  assert.equal(preview.children.length, 5);
  assert.deepEqual([...preview.querySelectorAll("img")].map((img) => img.alt), ["5.jpg", "4.jpg", "3.jpg", "2.jpg"]);
  assert.equal(pane.querySelector(".info-mtabs, .info-more-btn, select"), null);
  preview.querySelector(".apk-arch-go").click();
  assert.equal(pane.querySelectorAll(".info-mtab").length, 3);
  assert.equal(pane.querySelectorAll(".igrid img").length, 6);
  assert.match(pane.querySelector(".info-more-btn").textContent, /Tải thêm tin cũ/);
  back();
  assert.equal(pane.querySelector(".info-mtabs"), null);
  assert.deepEqual([...pane.querySelectorAll(".info-arch .apk-row-lbl")].map((el) => el.textContent),
    ["Ảnh, file, link", "Nhóm chung (1)", "Thêm " + peer.name + " vào nhóm"]);
});

test("Nhóm trên Web: ảnh ghép, bốn nút và danh sách thành viên ở màn riêng", async (t) => {
  const { pane, button, back } = await fixture(t, group, "desktop");
  assert.deepEqual([...pane.querySelectorAll(".iact-label")].map((el) => el.textContent),
    ["Tìm tin nhắn", "Thêm thành viên", "Quản lý nhóm", "Tắt thông báo"]);
  const mosaic = pane.querySelector(".info-top .av.xl.mosaic");
  assert.equal(mosaic?.dataset.count, "2");
  assert.equal(mosaic.querySelectorAll("img").length, 2);
  assert.equal(pane.querySelector(".imember-row, .role-badge, select"), null);
  assert.deepEqual([...pane.querySelectorAll(".info-arch .apk-row-lbl")].map((el) => el.textContent),
    ["Ảnh, file, link", "Thành viên (2)", "Link nhóm", "Bảng tin nhóm"]);
  assert.equal(button("Link nhóm").querySelector(".apk-row-val").textContent, "Đang tắt");

  button("Thành viên (2)").click();
  await flush();
  assert.equal(pane.querySelectorAll(".imember-row").length, 2);
  assert.equal(pane.querySelector(".role-badge.owner").textContent, "Trưởng nhóm");
  assert.ok(pane.querySelector(".imember-more"));
  back();
  assert.equal(pane.querySelector(".imember-row"), null);
});

test("Bảng chọn thông báo, thêm nhóm, hai bộ tự xoá và tiện ích Ralo hoạt động", async (t) => {
  const { document, hooks, pane, calls, button, back } = await fixture(t, peer, "phone");
  button("Thông báo").click();
  button("Tắt 1 giờ").click();
  await flush();
  assert.equal(calls.find((c) => c.pathname === "/api/svc/set_mute")?.body.duration, 3600);
  back();
  assert.equal(button("Thông báo").querySelector(".apk-row-val").textContent, "Đang tắt");

  button("Thêm " + peer.name + " vào nhóm").click();
  assert.equal(button("Nhóm mẫu"), undefined);
  button("Nhóm khác").click();
  await flush();
  assert.deepEqual(calls.find((c) => c.pathname === "/api/svc/add_user_to_group")?.body,
    { thread_id: "9002", type: "group", member_id: peer.id });

  const serverTtl = button("Tin nhắn tự xoá (máy chủ)");
  assert.equal(serverTtl.querySelector(".apk-row-val").textContent, "7 ngày");
  serverTtl.click();
  assert.equal(pane.querySelector("#info-zalo-ttl").value, "7");
  back();
  hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 120 }] });
  const raloTtl = button("Tin nhắn tự xoá (Ralo)");
  assert.match(raloTtl.querySelector(".apk-row-val").textContent, /2 phút/);
  raloTtl.click();
  assert.equal(pane.querySelector("#info-ralo-num").value, "2");
  back();

  assert.ok(button("Mã hóa đầu cuối"));
  const hidden = [...pane.querySelectorAll("label")].find((el) => el.textContent === "Ẩn trò chuyện");
  assert.ok(hidden);
  hidden.querySelector("input").click();
  assert.ok(document.querySelector("#hidden-pin-dlg"));
  document.querySelector("#hidden-pin-cancel").click();
  button("Tự xoá của Ralo (lịch hẹn & quy tắc)").click();
  assert.ok(document.querySelector("#ad-rule-input"));
  button("AI tự trả lời").click();
  assert.equal(hooks.S.aiSubTab, "autoreply");
});

test("Tin nhắn tự xoá (máy chủ): hiện 'Chưa rõ' khi chưa biết và chỉ hiện 'Đang tắt' khi xác nhận 0", async (t) => {
  const f1 = await fixture(t, peer, "phone", {
    responses: {
      "/api/svc/get_auto_delete_chat": { error: "upstream_timeout" },
      "/api/svc/update_auto_delete_chat": { error: "denied" },
    },
  });
  assert.equal(f1.button("Tin nhắn tự xoá (máy chủ)").querySelector(".apk-row-val").textContent, "Chưa rõ");
  f1.button("Tin nhắn tự xoá (máy chủ)").click();
  const errEl = f1.pane.querySelector("#info-zalo-ttl-err");
  assert.equal(errEl.hidden, false);
  const sel = f1.pane.querySelector("#info-zalo-ttl");
  sel.value = "7";
  sel.dispatchEvent({ type: "change", bubbles: true });
  await flush();
  f1.back();
  assert.equal(f1.button("Tin nhắn tự xoá (máy chủ)").querySelector(".apk-row-val").textContent, "Chưa rõ");

  const f2 = await fixture(t, peer, "phone", {
    responses: { "/api/svc/get_auto_delete_chat": {} },
  });
  assert.equal(f2.button("Tin nhắn tự xoá (máy chủ)").querySelector(".apk-row-val").textContent, "Chưa rõ");

  const f3 = await fixture(t, peer, "phone", {
    responses: { "/api/svc/get_auto_delete_chat": { convers: [{ destId: peer.id, ttl: 0 }] } },
  });
  assert.equal(f3.button("Tin nhắn tự xoá (máy chủ)").querySelector(".apk-row-val").textContent, "Đang tắt");

  const f4 = await fixture(t, { ...peer, auto_delete_ttl: 0 }, "phone", {
    responses: { "/api/svc/get_auto_delete_chat": { error: "fail" } },
  });
  assert.equal(f4.button("Tin nhắn tự xoá (máy chủ)").querySelector(".apk-row-val").textContent, "Đang tắt");

  for (const invalidRes of [
    { convers: [{ destId: peer.id, ttl: null }] },
    { convers: [{ destId: peer.id, ttl: "" }] },
    { convers: [{ destId: peer.id, ttl: "abc" }] },
    { convers: [{ destId: peer.id, ttl: [] }] },
    { convers: [{ destId: peer.id, ttl: -1 }] },
    { convers: [{ destId: peer.id, ttl: "-1" }] },
    { convers: [{ destId: peer.id, ttl: [0] }] },
    { data: { oneone: { [peer.id]: { ttl: null } } } },
    { data: { oneone: { [peer.id]: null } } },
    { data: { oneone: { [peer.id]: { ttl: [] } } } },
    { data: { oneone: { [peer.id]: { ttl: -1 } } } },
    { data: { oneone: { [peer.id]: -1 } } },
  ]) {
    const fInv = await fixture(t, peer, "phone", {
      responses: { "/api/svc/get_auto_delete_chat": invalidRes },
    });
    assert.equal(fInv.button("Tin nhắn tự xoá (máy chủ)").querySelector(".apk-row-val").textContent, "Chưa rõ");
  }

  const fAbsent = await fixture(t, peer, "phone", {
    responses: { "/api/svc/get_auto_delete_chat": { convers: [{ destId: "999", ttl: 86400000 }] } },
  });
  assert.equal(fAbsent.button("Tin nhắn tự xoá (máy chủ)").querySelector(".apk-row-val").textContent, "Đang tắt");

  assert.equal(f1.hooks.parseAutoDeleteTtlForRow({ convers: [{ destId: "201", ttl: null }] }, peer, "user"), null);
  assert.equal(f1.hooks.parseAutoDeleteTtlForRow({ oneone: { "201": { ttl: null } } }, peer, "user"), null);
  assert.equal(
    f1.hooks.parseAutoDeleteTtlForRow({ data: { group: { g901: { ttl: null }, "901": { ttl: 86400000 } } } }, { id: "901", type: "group" }, "group"),
    86400000
  );
  assert.equal(f1.hooks.parseAutoDeleteTtlForRow({ convers: [{ destId: "201", ttl: [] }] }, peer, "user"), null);
  assert.equal(f1.hooks.parseAutoDeleteTtlForRow({ convers: [{ destId: "201", ttl: -1 }] }, peer, "user"), null);
  assert.equal(f1.hooks.parseAutoDeleteTtlForRow({ oneone: { "201": { ttl: " 86400000 " } } }, peer, "user"), 86400000);
  assert.equal(f1.hooks.parseAutoDeleteTtlForRow({ convers: [{ destId: "201", ttl: "0" }] }, peer, "user"), 0);
});

test("Tin nhắn tự xoá (Ralo): đồng bộ quy tắc tải trễ khi màn đang mở mà không đè ô đã sửa", async (t) => {
  const f1 = await fixture(t, peer, "phone");
  f1.button("Tin nhắn tự xoá (Ralo)").click();
  assert.equal(f1.pane.querySelector("#info-ralo-num").value, "30");
  assert.equal(f1.pane.querySelector("#info-ralo-unit").value, "m");
  assert.equal(f1.pane.querySelector("#info-ralo-mode").value, "phia_toi");
  f1.hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 120, mode: "thu_hoi" }] });
  assert.equal(f1.pane.querySelector("#info-ralo-num").value, "2");
  assert.equal(f1.pane.querySelector("#info-ralo-unit").value, "m");
  assert.equal(f1.pane.querySelector("#info-ralo-mode").value, "thu_hoi");
  f1.back();
  assert.match(f1.button("Tin nhắn tự xoá (Ralo)").querySelector(".apk-row-val").textContent, /2 phút/);

  const f2 = await fixture(t, peer, "phone");
  f2.button("Tin nhắn tự xoá (Ralo)").click();
  const numIn2 = f2.pane.querySelector("#info-ralo-num");
  numIn2.value = "5";
  numIn2.dispatchEvent({ type: "input", bubbles: true });
  f2.hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 7200, mode: "thu_hoi" }] });
  assert.equal(f2.pane.querySelector("#info-ralo-num").value, "5");
  assert.equal(f2.pane.querySelector("#info-ralo-unit").value, "m");
  assert.equal(f2.pane.querySelector("#info-ralo-mode").value, "thu_hoi");

  const f3 = await fixture(t, peer, "phone");
  f3.button("Tin nhắn tự xoá (Ralo)").click();
  const modeSel3 = f3.pane.querySelector("#info-ralo-mode");
  modeSel3.value = "hai_phia";
  modeSel3.dispatchEvent({ type: "change", bubbles: true });
  f3.hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 120, mode: "thu_hoi" }] });
  assert.equal(f3.pane.querySelector("#info-ralo-num").value, "2");
  assert.equal(f3.pane.querySelector("#info-ralo-unit").value, "m");
  assert.equal(f3.pane.querySelector("#info-ralo-mode").value, "hai_phia");
});

test("Tin nhắn tự xoá (Ralo): giữ giá trị đang sửa khi Áp dụng hoặc Tắt đang chờ phản hồi", async (t) => {
  const deferred = () => {
    let resolve;
    const promise = new Promise((r) => { resolve = r; });
    return { promise, resolve };
  };

  // Case A: Áp dụng ở 2 phút rồi sửa thành 5 phút & hai_phia trong lúc chờ -> không bị xoá dấu / đè về 2
  let pendingPostA = null;
  const fA = await fixture(t, peer, "phone", {
    onFetch: async (pathname) => {
      if (pathname === "/api/auto-delete/quy_tac") {
        pendingPostA = deferred();
        return pendingPostA.promise;
      }
      if (pathname === "/api/auto-delete") return { rules: [{ seconds: 120, mode: "phia_toi" }] };
      return undefined;
    },
  });
  fA.button("Tin nhắn tự xoá (Ralo)").click();
  const numA = fA.pane.querySelector("#info-ralo-num");
  const modeA = fA.pane.querySelector("#info-ralo-mode");
  numA.value = "2";
  numA.dispatchEvent({ type: "input", bubbles: true });
  fA.pane.querySelector("#info-ralo-apply").click();
  await flush(2);
  numA.value = "5";
  numA.dispatchEvent({ type: "input", bubbles: true });
  modeA.value = "hai_phia";
  modeA.dispatchEvent({ type: "change", bubbles: true });
  pendingPostA.resolve({ ok: true });
  await flush();
  assert.equal(numA.value, "5");
  assert.equal(fA.pane.querySelector("#info-ralo-unit").value, "m");
  assert.equal(modeA.value, "hai_phia");

  // Case B: Áp dụng không sửa thêm trong lúc chờ -> xoá dấu bẩn để đồng bộ tiếp hoạt động
  let pendingPostB = null;
  const fB = await fixture(t, peer, "phone", {
    onFetch: async (pathname) => {
      if (pathname === "/api/auto-delete/quy_tac") {
        pendingPostB = deferred();
        return pendingPostB.promise;
      }
      if (pathname === "/api/auto-delete") return { rules: [{ seconds: 120, mode: "phia_toi" }] };
      return undefined;
    },
  });
  fB.button("Tin nhắn tự xoá (Ralo)").click();
  const numB = fB.pane.querySelector("#info-ralo-num");
  numB.value = "2";
  numB.dispatchEvent({ type: "input", bubbles: true });
  fB.pane.querySelector("#info-ralo-apply").click();
  await flush(2);
  pendingPostB.resolve({ ok: true });
  await flush();
  fB.hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 300, mode: "thu_hoi" }] });
  assert.equal(numB.value, "5");
  assert.equal(fB.pane.querySelector("#info-ralo-mode").value, "thu_hoi");

  // Case C: Tắt rồi sửa trong lúc chờ -> giữ 5 và hai_phia (không bị reset về 30 / phia_toi)
  let pendingPostC = null;
  const fC = await fixture(t, peer, "phone", {
    onFetch: async (pathname) => {
      if (pathname === "/api/auto-delete/quy_tac") {
        pendingPostC = deferred();
        return pendingPostC.promise;
      }
      if (pathname === "/api/auto-delete") return { rules: [] };
      return undefined;
    },
  });
  fC.button("Tin nhắn tự xoá (Ralo)").click();
  fC.hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 120, mode: "thu_hoi" }] });
  const numC = fC.pane.querySelector("#info-ralo-num");
  const modeC = fC.pane.querySelector("#info-ralo-mode");
  fC.pane.querySelector("#info-ralo-off").click();
  await flush(2);
  numC.value = "5";
  numC.dispatchEvent({ type: "input", bubbles: true });
  modeC.value = "hai_phia";
  modeC.dispatchEvent({ type: "change", bubbles: true });
  pendingPostC.resolve({ ok: true });
  await flush();
  assert.equal(numC.value, "5");
  assert.equal(modeC.value, "hai_phia");

  // Case D: Tắt rồi sửa 2 -> 5 -> 2 trong lúc chờ -> durRev đã tăng nên vẫn giữ 2 (không reset về 30)
  let pendingPostD = null;
  const fD = await fixture(t, peer, "phone", {
    onFetch: async (pathname) => {
      if (pathname === "/api/auto-delete/quy_tac") {
        pendingPostD = deferred();
        return pendingPostD.promise;
      }
      if (pathname === "/api/auto-delete") return { rules: [] };
      return undefined;
    },
  });
  fD.button("Tin nhắn tự xoá (Ralo)").click();
  fD.hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 120, mode: "thu_hoi" }] });
  const numD = fD.pane.querySelector("#info-ralo-num");
  fD.pane.querySelector("#info-ralo-off").click();
  await flush(2);
  numD.value = "5";
  numD.dispatchEvent({ type: "input", bubbles: true });
  numD.value = "2";
  numD.dispatchEvent({ type: "input", bubbles: true });
  pendingPostD.resolve({ ok: true });
  await flush();
  assert.equal(numD.value, "2");

  // Case E: Tắt không sửa gì trong lúc chờ -> xoá dấu bẩn và đồng bộ về mặc định 30
  let pendingPostE = null;
  const fE = await fixture(t, peer, "phone", {
    onFetch: async (pathname) => {
      if (pathname === "/api/auto-delete/quy_tac") {
        pendingPostE = deferred();
        return pendingPostE.promise;
      }
      if (pathname === "/api/auto-delete") return { rules: [] };
      return undefined;
    },
  });
  fE.button("Tin nhắn tự xoá (Ralo)").click();
  fE.hooks.applyThreadAutoDeleteData("user|201", "user", "201", { rules: [{ seconds: 120, mode: "thu_hoi" }] });
  const numE = fE.pane.querySelector("#info-ralo-num");
  fE.pane.querySelector("#info-ralo-off").click();
  await flush(2);
  pendingPostE.resolve({ ok: true });
  await flush();
  assert.equal(numE.value, "30");
});

test("DOM giả <select>: chỉ nhận giá trị có <option> tương ứng", async (t) => {
  const f = await fixture(t, peer, "phone");
  f.button("Tin nhắn tự xoá (máy chủ)").click();
  const sel = f.pane.querySelector("#info-zalo-ttl");
  sel.value = "999";
  assert.equal(sel.value, "");
  assert.equal(sel.selectedIndex, -1);

  sel.value = "7";
  assert.equal(sel.value, "7");

  const opt7 = sel.querySelector('option[value="7"]');
  assert.ok(opt7);
  opt7.remove();
  sel.value = "7";
  assert.equal(sel.value, "");
});
