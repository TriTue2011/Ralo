// Regression tests for animated stickers (sprite sheet & animated WebP),
// bubbleless sticker layout, long-press / contextmenu actions,
// prefers-reduced-motion, sticker picker animated preview, and URL/fallback safety.

"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const appCssPath = path.join(ROOT, "static", "zalo", "app.css");

const appSrc = fs.readFileSync(appJsPath, "utf8");
const cssSrc = fs.readFileSync(appCssPath, "utf8");

function toCamel(k) {
  if (!k || k.startsWith("--")) return k;
  return k.replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
}

function toKebab(k) {
  if (!k || k.startsWith("--")) return k;
  return k.replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
}

function createStyleObj() {
  const store = Object.create(null);

  function setProp(k, v) {
    const key = String(k).trim();
    if (!key) return;
    const val = String(v ?? "");
    store[key] = val;
    if (!key.startsWith("--")) {
      store[toCamel(key)] = val;
      store[toKebab(key)] = val;
    }
  }

  function removeProp(k) {
    const key = String(k).trim();
    delete store[key];
    if (!key.startsWith("--")) {
      delete store[toCamel(key)];
      delete store[toKebab(key)];
    }
  }

  function getProp(k) {
    const key = String(k).trim();
    if (Object.prototype.hasOwnProperty.call(store, key)) return store[key];
    if (!key.startsWith("--")) {
      const camel = toCamel(key);
      if (Object.prototype.hasOwnProperty.call(store, camel)) return store[camel];
      const kebab = toKebab(key);
      if (Object.prototype.hasOwnProperty.call(store, kebab)) return store[kebab];
    }
    return "";
  }

  const api = {
    setProperty(k, v) {
      setProp(k, v);
    },
    getPropertyValue(k) {
      return getProp(k);
    },
    removeProperty(k) {
      const prev = getProp(k);
      removeProp(k);
      return prev;
    },
  };

  return new Proxy(store, {
    get(target, prop) {
      if (prop === "setProperty") return api.setProperty;
      if (prop === "getPropertyValue") return api.getPropertyValue;
      if (prop === "removeProperty") return api.removeProperty;
      if (prop === "cssText") {
        const seen = new Set();
        const parts = [];
        for (const k of Object.keys(target)) {
          const canon = k.startsWith("--") ? k : toKebab(k);
          if (seen.has(canon)) continue;
          seen.add(canon);
          parts.push(`${canon}: ${target[k]}`);
        }
        return parts.join("; ");
      }
      if (typeof prop === "symbol") return target[prop];
      if (Object.prototype.hasOwnProperty.call(target, prop)) return target[prop];
      const camel = toCamel(prop);
      if (Object.prototype.hasOwnProperty.call(target, camel)) return target[camel];
      return "";
    },
    set(target, prop, value) {
      if (prop === "cssText") {
        for (const k of Object.keys(target)) delete target[k];
        for (const decl of String(value || "").split(";")) {
          const idx = decl.indexOf(":");
          if (idx < 0) continue;
          setProp(decl.slice(0, idx), decl.slice(idx + 1));
        }
        return true;
      }
      if (typeof prop === "string") {
        if (value === null || value === undefined || value === "") {
          removeProp(prop);
        } else {
          setProp(prop, value);
        }
        return true;
      }
      target[prop] = value;
      return true;
    },
  });
}

function splitSelectorParts(sel) {
  const tokens = [];
  let cur = "";
  let inBracket = false;
  let quote = "";
  for (let i = 0; i < sel.length; i++) {
    const ch = sel[i];
    if (quote) {
      cur += ch;
      if (ch === quote) quote = "";
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      cur += ch;
      continue;
    }
    if (ch === "[") inBracket = true;
    else if (ch === "]") inBracket = false;
    if (!inBracket && ch === ">") {
      if (cur.trim()) tokens.push({ type: "sel", val: cur.trim() });
      tokens.push({ type: "comb", val: ">" });
      cur = "";
    } else if (!inBracket && /\s/.test(ch)) {
      if (cur.trim()) {
        tokens.push({ type: "sel", val: cur.trim() });
        tokens.push({ type: "comb", val: " " });
      }
      cur = "";
    } else {
      cur += ch;
    }
  }
  if (cur.trim()) tokens.push({ type: "sel", val: cur.trim() });
  while (tokens.length && tokens[tokens.length - 1].type === "comb") tokens.pop();
  return tokens;
}

function matchesSimple(el, simple) {
  if (!el || el.nodeType !== 1) return false;
  let rest = simple.trim();
  if (!rest) return false;

  const attrRe = /\[([^\]]+)\]/g;
  const attrConds = [];
  rest = rest.replace(attrRe, (_, inner) => {
    attrConds.push(inner);
    return "";
  });

  const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
  if (tagMatch) {
    if (el.tagName !== tagMatch[0].toUpperCase()) return false;
    rest = rest.slice(tagMatch[0].length);
  }

  for (const m of rest.matchAll(/#([a-zA-Z0-9_-]+)/g)) {
    if (el.id !== m[1]) return false;
  }
  for (const m of rest.matchAll(/\.([a-zA-Z0-9_-]+)/g)) {
    if (!el.classList || !el.classList.contains(m[1])) return false;
  }

  for (const cond of attrConds) {
    const eqIdx = cond.indexOf("=");
    if (eqIdx < 0) {
      if (!el.hasAttribute(cond.trim())) return false;
    } else {
      let attrName = cond.slice(0, eqIdx).trim();
      let op = "=";
      if (attrName.endsWith("*") || attrName.endsWith("^") || attrName.endsWith("$")) {
        op = attrName.slice(-1) + "=";
        attrName = attrName.slice(0, -1).trim();
      }
      let expected = cond.slice(eqIdx + 1).trim();
      if ((expected.startsWith('"') && expected.endsWith('"')) || (expected.startsWith("'") && expected.endsWith("'"))) {
        expected = expected.slice(1, -1);
      }
      const actual = el.getAttribute(attrName);
      if (actual === null) return false;
      if (op === "=" && actual !== expected) return false;
      if (op === "*=" && !actual.includes(expected)) return false;
      if (op === "^=" && !actual.startsWith(expected)) return false;
      if (op === "$=" && !actual.endsWith(expected)) return false;
    }
  }
  return true;
}

function matchesSingleSelector(el, sel) {
  const tokens = splitSelectorParts(sel);
  if (!tokens.length) return false;
  const last = tokens[tokens.length - 1];
  if (last.type !== "sel" || !matchesSimple(el, last.val)) return false;

  let cur = el;
  for (let i = tokens.length - 2; i >= 0; i -= 2) {
    const comb = tokens[i].val;
    const prevSel = tokens[i - 1].val;
    if (comb === ">") {
      cur = cur.parentElement;
      if (!cur || !matchesSimple(cur, prevSel)) return false;
    } else {
      let anc = cur.parentElement;
      let matched = false;
      while (anc) {
        if (matchesSimple(anc, prevSel)) {
          cur = anc;
          matched = true;
          break;
        }
        anc = anc.parentElement;
      }
      if (!matched) return false;
    }
  }
  return true;
}

function matchesSelector(el, selList) {
  return String(selList)
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean)
    .some((s) => matchesSingleSelector(el, s));
}

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  function detachNode(node) {
    if (!node || !node.parentNode || !Array.isArray(node.parentNode.children)) return;
    const idx = node.parentNode.children.indexOf(node);
    if (idx >= 0) node.parentNode.children.splice(idx, 1);
    node.parentNode = null;
    node.parentElement = null;
  }

  function expandNodes(nodes) {
    const out = [];
    for (const n of nodes) {
      if (n == null || n === false) continue;
      if (typeof n === "object" && n.nodeType === 11) {
        const fragKids = [...n.children];
        n.children = [];
        for (const fk of fragKids) {
          fk.parentNode = null;
          fk.parentElement = null;
          out.push(fk);
        }
      } else if (typeof n === "object" && n.nodeType) {
        detachNode(n);
        out.push(n);
      } else {
        out.push({ nodeType: 3, textContent: String(n), parentNode: null, parentElement: null });
      }
    }
    return out;
  }

  function makeEl(id, tag = "div", depth = 99) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const dataTarget = Object.create(null);
    const style = createStyleObj();
    let text = "";

    const dataset = new Proxy(dataTarget, {
      get(target, prop) {
        if (typeof prop === "symbol") return target[prop];
        const attrKey = "data-" + toKebab(String(prop));
        if (Object.prototype.hasOwnProperty.call(attrs, attrKey)) return attrs[attrKey];
        return target[prop];
      },
      set(target, prop, value) {
        const s = String(value);
        target[prop] = s;
        attrs["data-" + toKebab(String(prop))] = s;
        return true;
      },
      deleteProperty(target, prop) {
        delete target[prop];
        delete attrs["data-" + toKebab(String(prop))];
        return true;
      },
      has(target, prop) {
        return Object.prototype.hasOwnProperty.call(attrs, "data-" + toKebab(String(prop))) || prop in target;
      },
    });

    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style,
      dataset,
      children,
      listeners,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: null,
      value: "",
      checked: false,
      disabled: false,
      offsetWidth: 180,
      offsetHeight: 200,
      classList: {
        add(...xs) {
          for (const x of xs) if (x) classes.add(x);
          attrs.class = Array.from(classes).join(" ");
        },
        remove(...xs) {
          for (const x of xs) classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
        },
        toggle(x, f) {
          if (f === undefined) {
            if (classes.has(x)) classes.delete(x);
            else classes.add(x);
          } else if (f) {
            classes.add(x);
          } else {
            classes.delete(x);
          }
          attrs.class = Array.from(classes).join(" ");
        },
        contains(x) {
          return classes.has(x);
        },
        forEach(fn) {
          classes.forEach((c) => fn(c));
        },
      },
      get className() {
        return Array.from(classes).join(" ");
      },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() {
        return "hidden" in attrs && attrs.hidden !== "false";
      },
      set hidden(v) {
        if (v) attrs.hidden = "";
        else delete attrs.hidden;
      },
      get isConnected() {
        let cur = el;
        while (cur) {
          if (cur === document.body || cur === document.documentElement) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") el.id = s;
        if (k === "class") el.className = s;
        if (k.startsWith("data-")) dataTarget[toCamel(k.slice(5))] = s;
      },
      getAttribute(k) {
        return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
      },
      hasAttribute(k) {
        return Object.prototype.hasOwnProperty.call(attrs, k);
      },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k.startsWith("data-")) delete dataTarget[toCamel(k.slice(5))];
      },
      addEventListener(t, fn, opts) {
        const capture = opts === true || Boolean(opts && opts.capture);
        (listeners[t] = listeners[t] || []).push({ fn, once: Boolean(opts && opts.once), capture });
      },
      removeEventListener(t, fn, opts) {
        const capture = opts === true || Boolean(opts && opts.capture);
        listeners[t] = (listeners[t] || []).filter((entry) => entry.fn !== fn || entry.capture !== capture);
      },
      dispatchEvent(e) {
        const ev = e && typeof e === "object" ? e : { type: String(e) };
        if (!ev.target) ev.target = el;
        ev.currentTarget = el;
        ev._stopped = false;
        ev._stopImmediate = false;
        if (typeof ev.preventDefault !== "function") ev.preventDefault = () => {};
        if (typeof ev.stopPropagation !== "function") ev.stopPropagation = () => { ev._stopped = true; };
        if (typeof ev.stopImmediatePropagation !== "function") ev.stopImmediatePropagation = () => { ev._stopped = true; ev._stopImmediate = true; };
        const all = [...(listeners[ev.type] || [])];
        const ordered = [...all.filter((x) => x.capture), ...all.filter((x) => !x.capture)];
        for (const entry of ordered) {
          if (entry.once) el.removeEventListener(ev.type, entry.fn, entry.capture);
          entry.fn.call(el, ev);
          if (ev._stopImmediate) break;
        }
        if (ev.bubbles !== false && !ev._stopped) {
          if (el.parentNode && typeof el.parentNode.dispatchEvent === "function") {
            el.parentNode.dispatchEvent(ev);
          } else if (docListeners.has(ev.type)) {
            for (const entry of [...docListeners.get(ev.type)]) {
              if (entry.once) document.removeEventListener(ev.type, entry.fn);
              entry.fn.call(document, ev);
            }
          }
        }
        return true;
      },
      appendChild(c) {
        if (!c) return c;
        const expanded = expandNodes([c]);
        for (const node of expanded) {
          node.parentNode = el;
          node.parentElement = el.nodeType === 1 ? el : null;
          children.push(node);
        }
        return c;
      },
      insertBefore(c, refNode) {
        if (!c) return c;
        const expanded = expandNodes([c]);
        let idx = refNode ? children.indexOf(refNode) : 0;
        if (idx < 0) idx = children.length;
        for (const node of expanded) {
          node.parentNode = el;
          node.parentElement = el.nodeType === 1 ? el : null;
        }
        children.splice(idx, 0, ...expanded);
        return c;
      },
      get firstChild() {
        return children[0] || null;
      },
      append(...cs) {
        for (const node of expandNodes(cs)) {
          node.parentNode = el;
          node.parentElement = el.nodeType === 1 ? el : null;
          children.push(node);
        }
      },
      prepend(...cs) {
        const expanded = expandNodes(cs);
        for (const node of expanded) {
          node.parentNode = el;
          node.parentElement = el.nodeType === 1 ? el : null;
        }
        children.unshift(...expanded);
      },
      replaceChildren(...cs) {
        for (const prev of children) {
          prev.parentNode = null;
          prev.parentElement = null;
        }
        children.length = 0;
        text = "";
        el.append(...cs);
      },
      after(...cs) {
        if (!el.parentNode || !Array.isArray(el.parentNode.children)) return;
        const idx = el.parentNode.children.indexOf(el);
        if (idx < 0) return;
        const expanded = expandNodes(cs);
        for (const node of expanded) {
          node.parentNode = el.parentNode;
          node.parentElement = el.parentNode.nodeType === 1 ? el.parentNode : null;
        }
        el.parentNode.children.splice(idx + 1, 0, ...expanded);
      },
      replaceWith(...cs) {
        const parent = el.parentNode;
        if (!parent || !Array.isArray(parent.children)) return;
        const idx = parent.children.indexOf(el);
        if (idx < 0) return;
        const expanded = expandNodes(cs);
        for (const node of expanded) {
          node.parentNode = parent;
          node.parentElement = parent.nodeType === 1 ? parent : null;
        }
        parent.children.splice(idx, 1, ...expanded);
        el.parentNode = null;
        el.parentElement = null;
      },
      remove() {
        detachNode(el);
      },
      focus() {},
      blur() {},
      scrollIntoView() {},
      getBoundingClientRect() {
        return { left: 100, top: 100, right: 230, bottom: 230, width: 130, height: 130, x: 100, y: 100 };
      },
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.nodeType === 1 && c.contains && c.contains(target));
      },
      querySelector(sel) {
        return el.querySelectorAll(sel)[0] || null;
      },
      querySelectorAll(sel) {
        const out = [];
        const seen = new Set();
        function walk(node) {
          for (const c of node.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (!seen.has(c) && matchesSelector(c, sel)) {
              seen.add(c);
              out.push(c);
            }
            walk(c);
          }
        }
        walk(el);
        return out;
      },
      get textContent() {
        return text || children.map((c) => c.textContent || "").join("");
      },
      set textContent(v) {
        for (const prev of children) {
          prev.parentNode = null;
          prev.parentElement = null;
        }
        text = String(v ?? "");
        children.length = 0;
      },
      get innerHTML() {
        return "";
      },
      set innerHTML(_) {},
      get scrollHeight() {
        return 0;
      },
      get scrollTop() {
        return 0;
      },
      set scrollTop(_) {},
      get clientHeight() {
        return 0;
      },
      _attrs: attrs,
    };
    el.parentNode = el.parentElement;

    for (const k of ["src", "href", "poster", "preload", "alt", "loading", "download", "target", "rel", "type", "name", "referrerpolicy"]) {
      Object.defineProperty(el, k, {
        get() {
          return attrs[k];
        },
        set(v) {
          attrs[k] = String(v);
        },
        enumerable: true,
        configurable: true,
      });
    }
    for (const k of ["controls", "playsinline"]) {
      Object.defineProperty(el, k, {
        get() {
          return Object.prototype.hasOwnProperty.call(attrs, k) ? true : undefined;
        },
        set(v) {
          if (v) attrs[k] = "";
          else delete attrs[k];
        },
        enumerable: true,
        configurable: true,
      });
    }
    return el;
  }

  const getEl = (id) => {
    const key = String(id);
    if (!elements.has(key)) elements.set(key, makeEl(key, "div", 0));
    return elements.get(key);
  };

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  documentElement.append(body);

  // Pre-seed static shell nodes queried unconditionally at app.js top-level
  const paneChat = makeEl("pane-chat", "section");
  const chatHead = makeEl("", "div");
  chatHead.className = "head";
  paneChat.append(chatHead);

  const paneSettings = makeEl("pane-settings", "section");
  const settingsHeadName = makeEl("", "div");
  settingsHeadName.className = "head-name";
  paneSettings.append(settingsHeadName);

  const cinput = makeEl("", "div");
  cinput.className = "cinput";
  body.append(paneChat, paneSettings, cinput);

  const document = {
    getElementById: getEl,
    querySelector: (sel) => document.querySelectorAll(sel)[0] || null,
    querySelectorAll: (sel) => {
      const out = [];
      const seen = new Set();
      function scanTree(root) {
        if (!root || root.nodeType !== 1) return;
        for (const hit of root.querySelectorAll(sel)) {
          if (!seen.has(hit)) {
            seen.add(hit);
            out.push(hit);
          }
        }
      }
      scanTree(documentElement);
      for (const el of elements.values()) {
        if (!seen.has(el) && matchesSelector(el, sel)) {
          seen.add(el);
          out.push(el);
        }
        scanTree(el);
      }
      return out;
    },
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? ""), parentNode: null, parentElement: null }),
    addEventListener(type, fn, opts) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push({ fn, once: Boolean(opts && opts.once) });
    },
    removeEventListener(type, fn) {
      if (!docListeners.has(type)) return;
      docListeners.set(type, docListeners.get(type).filter((entry) => entry.fn !== fn));
    },
    body,
    activeElement: { tagName: "BODY" },
    documentElement,
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl, docListeners };
}

function createFakeClock() {
  let now = 0;
  let nextId = 1;
  const timers = new Map();

  function setTimeoutFn(fn, delay = 0, ...args) {
    const id = nextId++;
    const ms = Math.max(0, Number(delay) || 0);
    timers.set(id, { id, fn, args, runAt: now + ms });
    return id;
  }

  function clearTimeoutFn(id) {
    timers.delete(id);
  }

  function advanceBy(ms) {
    const target = now + Math.max(0, Number(ms) || 0);
    while (true) {
      let next = null;
      for (const entry of timers.values()) {
        if (entry.runAt <= target && (!next || entry.runAt < next.runAt || (entry.runAt === next.runAt && entry.id < next.id))) {
          next = entry;
        }
      }
      if (!next) break;
      timers.delete(next.id);
      now = next.runAt;
      if (typeof next.fn === "function") next.fn(...next.args);
    }
    now = target;
  }

  return { setTimeout: setTimeoutFn, clearTimeout: clearTimeoutFn, advanceBy, now: () => now };
}

function createSandbox(opts = {}) {
  const { document, getEl, docListeners } = createMockDom();
  const clock = createFakeClock();
  let hookData = null;
  const stickerFetches = [];
  const imageProbes = [];

  class FakeImage {
    constructor() {
      this._src = "";
      this._onload = null;
      this._onerror = null;
      this._listeners = { load: [], error: [] };
      this.naturalWidth = 640;
      this.naturalHeight = 480;
      imageProbes.push(this);
    }

    get src() {
      return this._src;
    }

    set src(val) {
      this._src = String(val ?? "");
      if (typeof opts.imageSizes === "function") {
        const sz = opts.imageSizes(this._src);
        if (sz) {
          if (sz.naturalWidth != null) this.naturalWidth = sz.naturalWidth;
          if (sz.naturalHeight != null) this.naturalHeight = sz.naturalHeight;
        }
      } else if (opts.imageSizes && Object.prototype.hasOwnProperty.call(opts.imageSizes, this._src)) {
        const sz = opts.imageSizes[this._src];
        if (sz.naturalWidth != null) this.naturalWidth = sz.naturalWidth;
        if (sz.naturalHeight != null) this.naturalHeight = sz.naturalHeight;
      }
    }

    addEventListener(type, fn, listenerOpts) {
      if (!this._listeners[type]) this._listeners[type] = [];
      this._listeners[type].push({ fn, once: Boolean(listenerOpts && listenerOpts.once) });
    }

    removeEventListener(type, fn) {
      if (!this._listeners[type]) return;
      this._listeners[type] = this._listeners[type].filter((entry) => entry.fn !== fn);
    }

    _fire(type, propHandler) {
      const ev = { type, target: this, currentTarget: this };
      if (typeof propHandler === "function") propHandler.call(this, ev);
      const list = [...(this._listeners[type] || [])];
      for (const entry of list) {
        if (entry.once) this.removeEventListener(type, entry.fn);
        entry.fn.call(this, ev);
      }
    }

    get onload() {
      if (typeof this._onload !== "function" && (!this._listeners.load || !this._listeners.load.length)) return null;
      return () => this._fire("load", this._onload);
    }

    set onload(fn) {
      this._onload = fn;
    }

    get onerror() {
      if (typeof this._onerror !== "function" && (!this._listeners.error || !this._listeners.error.length)) return null;
      return () => this._fire("error", this._onerror);
    }

    set onerror(fn) {
      this._onerror = fn;
    }
  }

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    RegExp,
    Number,
    String,
    Boolean,
    Promise,
    Error,
    TypeError,
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
    CSS: { escape: (s) => String(s).replace(/([^\w-])/g, "\\$1") },
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() {
      return true;
    },
    matchMedia: (query) => {
      let matches = false;
      if (/prefers-reduced-motion\s*:\s*reduce/i.test(String(query))) {
        matches = Boolean(opts.reducedMotion);
      } else if (typeof opts.matchMedia === "function") {
        matches = Boolean(opts.matchMedia(query));
      }
      return {
        matches,
        media: String(query),
        addEventListener() {},
        removeEventListener() {},
        addListener() {},
        removeListener() {},
      };
    },
    document,
    window: null,
    Image: FakeImage,
    AbortController,
    MutationObserver: class {
      observe() {}
      disconnect() {}
      takeRecords() {
        return [];
      }
    },
    ResizeObserver: class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
    IntersectionObserver: class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
    Audio: class {
      play() {
        return Promise.resolve();
      }
      pause() {}
    },
    EventSource: class {
      addEventListener() {}
      removeEventListener() {}
      close() {}
    },
    FormData: class {
      append() {}
    },
    File: class {},
    Blob: class {},
    URL: Object.assign(
      function FakeURL(u, b) {
        return new URL(u, b || "http://localhost:8095");
      },
      {
        createObjectURL: () => "blob:mock",
        revokeObjectURL: () => {},
      }
    ),
    fetch: async (url, init) => {
      const sUrl = String(url);
      if (sUrl.startsWith("/api/stickers/")) {
        stickerFetches.push(sUrl);
        if (opts.onStickerFetch) {
          const payload = await opts.onStickerFetch(sUrl, init);
          return {
            ok: true,
            status: 200,
            json: async () => payload,
            text: async () => JSON.stringify(payload),
          };
        }
      }
      return {
        ok: true,
        status: 200,
        json: async () => ({ ok: true }),
        text: async () => "{}",
      };
    },
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {},
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => {
      hookData = data;
    },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(appSrc, sandbox, { filename: appJsPath });

  return { sandbox, hook: hookData, document, getEl, docListeners, stickerFetches, imageProbes, clock };
}

async function flushAsync() {
  for (let i = 0; i < 6; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
}

function walkElements(root, fn) {
  if (!root) return;
  for (const c of root.children || []) {
    if (!c || c.nodeType !== 1) continue;
    fn(c);
    walkElements(c, fn);
  }
}

// =============================================================================
// CSS parsing helpers (for Test 4)
// =============================================================================

function extractCssBlock(src, selectorRegex) {
  const m = selectorRegex.exec(src);
  assert.ok(m, `missing CSS block matching ${selectorRegex}`);
  let idx = m.index + m[0].length;
  let depth = 1;
  while (idx < src.length && depth > 0) {
    if (src[idx] === "{") depth++;
    else if (src[idx] === "}") depth--;
    idx++;
  }
  assert.equal(depth, 0, `unclosed CSS block for ${selectorRegex}`);
  return src.slice(m.index + m[0].length, idx - 1);
}

function declMap(body) {
  const map = new Map();
  for (const part of body.split(";")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const colon = trimmed.indexOf(":");
    if (colon < 0) continue;
    map.set(trimmed.slice(0, colon).trim(), trimmed.slice(colon + 1).trim());
  }
  return map;
}

// =============================================================================
// 1. Sprite sticker with explicit total_frames & duration (+ static_url)
// =============================================================================

test("1. Sticker sprite with sprite_url + total_frames=12 + duration=80 (per-frame -> 960ms total) renders <div class='sticker-sprite'> with exact CSS animation vars", async () => {
  const spriteUrl = "https://zalo-api.zadn.vn/stickers/sprite-12.png";
  const staticUrl = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=101&size=130";

  const { hook, getEl } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/10") || url.startsWith("/api/stickers/detail/101")) {
        const item = {
          id: "101",
          cate_id: "10",
          type: 7,
          text: "Vui vẻ",
          sprite_url: spriteUrl,
          total_frames: 12,
          // Zalo PC treats duration as per-frame interval in ms (80ms * 12 frames = 960ms)
          duration: 80,
          static_url: staticUrl,
          url: staticUrl,
        };
        return url.includes("/detail/") ? { ok: true, item } : { ok: true, items: [item] };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-sprite-1",
      kind: "sticker",
      direction: "in",
      sender_id: "6115500000758",
      time: 1795753500,
      sticker: {
        id: "101",
        cat_id: "10",
        type: 7,
        sprite_url: spriteUrl,
        total_frames: 12,
        duration: 80,
        static_url: staticUrl,
        url: staticUrl,
      },
      raw: { msgType: "chat.sticker", content: { id: 101, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const msgsBox = getEl("msgs");
  const sprites = msgsBox.querySelectorAll("div.sticker-sprite");
  assert.equal(sprites.length, 1, "must render <div class='sticker-sprite'>");
  assert.equal(msgsBox.querySelectorAll("img").length, 0, "sprite sticker must NOT render <img>");

  const sp = sprites[0];
  assert.ok(String(sp.style.backgroundImage || "").includes(spriteUrl), `backgroundImage must include sprite_url, got: ${sp.style.backgroundImage}`);
  assert.equal(sp.style.backgroundSize, "1200% 100%");
  assert.equal(sp.style["--sprite-end"], "109.0909%");
  assert.ok(sp.style.animation.includes("sticker-sprite-play"), `animation must include sticker-sprite-play, got: ${sp.style.animation}`);
  assert.ok(sp.style.animation.includes("960ms"), `animation must include 960ms, got: ${sp.style.animation}`);
  assert.ok(sp.style.animation.includes("steps(12, end)"), `animation must include steps(12, end), got: ${sp.style.animation}`);
  assert.ok(sp.style.animation.includes("infinite"), `animation must include infinite, got: ${sp.style.animation}`);
  assert.equal(sp.dataset.frames, "12");
});

// =============================================================================
// 2. Sprite without total_frames infers frame count via Image probe & caches in S.stickerSpriteMeta
// =============================================================================

test("2. Sprite without total_frames probes naturalWidth=1560/naturalHeight=130 -> 12 frames, caches in S.stickerSpriteMeta, and skips probe on 2nd render", async () => {
  const spriteUrl = "https://zalo-api.zadn.vn/stickers/sprite-probe-12.png";
  const staticUrl = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=102&size=130";

  const { hook, getEl, imageProbes } = createSandbox({
    imageSizes: {
      [spriteUrl]: { naturalWidth: 1560, naturalHeight: 130 },
    },
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/10") || url.startsWith("/api/stickers/detail/102")) {
        const item = {
          id: "102",
          cate_id: "10",
          type: 7,
          sprite_url: spriteUrl,
          static_url: staticUrl,
          url: staticUrl,
        };
        return url.includes("/detail/") ? { ok: true, item } : { ok: true, items: [item] };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-probe-1",
      kind: "sticker",
      direction: "in",
      sender_id: "6115500000758",
      time: 1795753510,
      sticker: {
        id: "102",
        cat_id: "10",
        type: 7,
        sprite_url: spriteUrl,
        static_url: staticUrl,
        url: staticUrl,
      },
      raw: { msgType: "chat.sticker", content: { id: 102, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const probe = imageProbes.find((p) => p.src === spriteUrl);
  assert.ok(probe, "must create Image probe for sprite_url without total_frames");
  assert.equal(typeof probe.onload, "function", "probe must attach onload handler");

  probe.onload();
  await flushAsync();

  const msgsBox = getEl("msgs");
  const sprites = msgsBox.querySelectorAll("div.sticker-sprite");
  assert.equal(sprites.length, 1);
  assert.equal(sprites[0].style.backgroundSize, "1200% 100%");
  assert.ok(sprites[0].style.animation.includes("steps(12, end)"), `expected steps(12, end), got: ${sprites[0].style.animation}`);
  assert.ok(sprites[0].style.animation.includes("infinite"), `expected infinite, got: ${sprites[0].style.animation}`);
  assert.equal(sprites[0].dataset.frames, "12");

  const metaStore = hook.S.stickerSpriteMeta;
  assert.ok(metaStore, "S.stickerSpriteMeta must exist");
  const cached = metaStore instanceof Map ? metaStore.get(spriteUrl) : metaStore[spriteUrl];
  assert.ok(cached, "sprite_url metadata must be cached in S.stickerSpriteMeta");
  assert.equal(cached.frames ?? cached.totalFrames ?? cached.total_frames, 12);
  if (cached.frameWidth !== undefined) assert.equal(cached.frameWidth, 130);
  if (cached.frameHeight !== undefined) assert.equal(cached.frameHeight, 130);

  const probesBeforeSecondRender = imageProbes.length;
  hook.renderMsgs();
  await flushAsync();

  assert.equal(imageProbes.length, probesBeforeSecondRender, "2nd render must use S.stickerSpriteMeta cache without probing again");
  const sprites2 = msgsBox.querySelectorAll("div.sticker-sprite");
  assert.equal(sprites2.length, 1);
  assert.equal(sprites2[0].style.backgroundSize, "1200% 100%");
  assert.ok(sprites2[0].style.animation.includes("steps(12, end)"));
  assert.ok(sprites2[0].style.animation.includes("infinite"));
});

// =============================================================================
// 3. Animated WebP vs static webpc + sprite_url priority
// =============================================================================

test("3a. Animated WebP renders <img class='sticker-img'> with src=webp_url and data-sticker-mode='webp'", async () => {
  const webpUrl = "https://zalo-api.zadn.vn/stickers/anim-99.webp";
  const staticUrl = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=99&size=130";

  const { hook, getEl } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/10") || url.startsWith("/api/stickers/detail/99")) {
        const item = { id: "99", cate_id: "10", type: 7, webp_url: webpUrl, static_url: staticUrl, url: webpUrl };
        return url.includes("/detail/") ? { ok: true, item } : { ok: true, items: [item] };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-webp-1",
      kind: "sticker",
      direction: "in",
      sender_id: "6115500000758",
      time: 1795753520,
      sticker: { id: "99", cat_id: "10", type: 7, webp_url: webpUrl, static_url: staticUrl, url: webpUrl },
      raw: { msgType: "chat.sticker", content: { id: 99, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const msgsBox = getEl("msgs");
  assert.equal(msgsBox.querySelectorAll(".sticker-sprite").length, 0);
  const imgs = msgsBox.querySelectorAll("img.sticker-img");
  assert.equal(imgs.length, 1);
  assert.equal(imgs[0].getAttribute("src"), webpUrl);
  assert.equal(imgs[0].getAttribute("data-sticker-mode"), "webp");
});

test("3b. Static /api/emoticon/sticker/webpc webp_url + sprite_url selects sprite_url as <div class='sticker-sprite'>", async () => {
  const staticWebpc = "/api/emoticon/sticker/webpc?eid=42&size=130";
  const spriteUrl = "https://zalo-api.zadn.vn/stickers/sprite-42.png";

  const { hook, getEl } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/10") || url.startsWith("/api/stickers/detail/42")) {
        const item = {
          id: "42",
          cate_id: "10",
          type: 7,
          webp_url: staticWebpc,
          sprite_url: spriteUrl,
          total_frames: 10,
          duration: 800,
          static_url: staticWebpc,
          url: staticWebpc,
        };
        return url.includes("/detail/") ? { ok: true, item } : { ok: true, items: [item] };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-webpc-sprite",
      kind: "sticker",
      direction: "out",
      sender_id: "9100000000000002936",
      time: 1795753525,
      sticker: {
        id: "42",
        cat_id: "10",
        type: 7,
        webp_url: staticWebpc,
        sprite_url: spriteUrl,
        total_frames: 10,
        duration: 800,
        static_url: staticWebpc,
      },
      raw: { msgType: "chat.sticker", content: { id: 42, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const msgsBox = getEl("msgs");
  assert.equal(msgsBox.querySelectorAll("img").length, 0, "must prefer sprite_url over static webpc URL");
  const sprites = msgsBox.querySelectorAll("div.sticker-sprite");
  assert.equal(sprites.length, 1);
  assert.ok(String(sprites[0].style.backgroundImage || "").includes(spriteUrl));
});

// =============================================================================
// 4. Bubbleless .msg.sticker-row + .sticker-bare + .sticker-time + contextmenu/long-press + CSS
// =============================================================================

test("4a. .msg.sticker-row has no .bub, wraps .sticker-msg and .sticker-time in .sticker-bare, opens .msgmenu on contextmenu and 500ms long-press", async () => {
  const spriteUrl = "https://zalo-api.zadn.vn/stickers/sprite-menu.png";
  const { hook, getEl, document, clock } = createSandbox();

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-bare-1",
      kind: "sticker",
      direction: "in",
      sender_id: "6115500000758",
      time: 1795753500,
      sticker: {
        id: "201",
        cat_id: "10",
        type: 7,
        sprite_url: spriteUrl,
        total_frames: 12,
        duration: 960,
      },
      raw: { msgType: "chat.sticker", content: { id: 201, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const msgsBox = getEl("msgs");
  const rows = msgsBox.querySelectorAll(".msg.sticker-row");
  assert.equal(rows.length, 1, "sticker message must render as .msg.sticker-row");
  const row = rows[0];

  assert.equal(row.querySelectorAll(".bub").length, 0, ".msg.sticker-row must NOT contain .bub");
  walkElements(row, (node) => {
    assert.ok(!/bub/i.test(node.className), `descendant inside .msg.sticker-row must not have bub/bubble class, found: ${node.className}`);
  });

  const bares = row.querySelectorAll(".sticker-bare");
  assert.equal(bares.length, 1, "must contain .sticker-bare");
  const bare = bares[0];

  assert.equal(bare.querySelectorAll(".sticker-msg").length, 1, ".sticker-bare must contain .sticker-msg");
  const times = bare.querySelectorAll("span.bt.sticker-time");
  assert.equal(times.length, 1, ".sticker-bare must contain <span class='bt sticker-time'>");
  assert.ok(times[0].textContent.trim().length > 0, ".sticker-time must display formatted time");

  // Context menu opens .msgmenu in document.body
  bare.dispatchEvent({ type: "contextmenu", clientX: 160, clientY: 180 });
  assert.equal(document.body.querySelectorAll(".msgmenu").length, 1, "contextmenu on .sticker-bare must open .msgmenu in document.body");

  // Close menu before testing long-press
  for (const mm of document.body.querySelectorAll(".mm")) mm.remove();
  assert.equal(document.body.querySelectorAll(".msgmenu").length, 0);

  // Touchmove > 10px before 500ms cancels long-press
  bare.dispatchEvent({
    type: "touchstart",
    touches: [{ clientX: 120, clientY: 140 }],
    changedTouches: [{ clientX: 120, clientY: 140 }],
  });
  clock.advanceBy(200);
  bare.dispatchEvent({
    type: "touchmove",
    touches: [{ clientX: 135, clientY: 140 }],
    changedTouches: [{ clientX: 135, clientY: 140 }],
  });
  clock.advanceBy(400);
  assert.equal(document.body.querySelectorAll(".msgmenu").length, 0, "touchmove > 10px before 500ms must cancel long-press menu");

  // Early touchend before 500ms cancels long-press
  bare.dispatchEvent({
    type: "touchstart",
    touches: [{ clientX: 120, clientY: 140 }],
    changedTouches: [{ clientX: 120, clientY: 140 }],
  });
  clock.advanceBy(200);
  bare.dispatchEvent({
    type: "touchend",
    touches: [],
    changedTouches: [{ clientX: 120, clientY: 140 }],
  });
  clock.advanceBy(400);
  assert.equal(document.body.querySelectorAll(".msgmenu").length, 0, "touchend before 500ms must cancel long-press menu");

  // Long-press >= 500ms opens .msgmenu
  bare.dispatchEvent({
    type: "touchstart",
    touches: [{ clientX: 120, clientY: 140 }],
    changedTouches: [{ clientX: 120, clientY: 140 }],
  });
  clock.advanceBy(490);
  assert.equal(document.body.querySelectorAll(".msgmenu").length, 0, "must not open menu before 500ms");
  clock.advanceBy(20);
  assert.equal(document.body.querySelectorAll(".msgmenu").length, 1, "touchstart held >= 500ms must open .msgmenu in document.body");

  // Synthetic click right after touchend of long-press must NOT close .msgmenu
  bare.dispatchEvent({ type: "touchend", touches: [], changedTouches: [{ clientX: 120, clientY: 140 }] });
  bare.dispatchEvent({ type: "click", target: bare, bubbles: true });
  assert.equal(document.body.querySelectorAll(".msgmenu").length, 1, "synthetic click right after long-press must not auto-close .msgmenu");
});

test("4b. static/zalo/app.css defines transparent .sticker-bare, @keyframes sticker-sprite-play, and reduced-motion does NOT stop stickers", () => {
  const bareBody = extractCssBlock(cssSrc, /(?:^|\n|\})\s*\.sticker-bare\s*\{/);
  const bareDecls = declMap(bareBody);
  assert.equal(bareDecls.get("background"), "transparent", ".sticker-bare must set background: transparent");
  assert.equal(bareDecls.get("border"), "0", ".sticker-bare must set border: 0");

  assert.match(cssSrc, /@keyframes\s+sticker-sprite-play\s*\{/, "app.css must define @keyframes sticker-sprite-play");

  const rmOuter = extractCssBlock(cssSrc, /@media\s*\(\s*prefers-reduced-motion:\s*reduce\s*\)\s*\{/);
  // Sticker luôn chạy như Zalo PC: khối reduced-motion KHÔNG được dừng .sticker-sprite, và quy tắc chung phải loại trừ nó.
  assert.doesNotMatch(rmOuter, /(^|[\s,}])\.sticker-sprite\s*\{/, "prefers-reduced-motion không được dừng .sticker-sprite");
  assert.match(rmOuter, /\*:not\(\.sticker-sprite\)/, "quy tắc animation:none chung phải loại trừ .sticker-sprite");
});

// =============================================================================
// 5. prefers-reduced-motion: reduce
// =============================================================================

test("5. prefers-reduced-motion: reduce — .sticker-sprite VẪN chạy như Zalo PC", async () => {
  const spriteUrl = "https://zalo-api.zadn.vn/stickers/sprite-rm.png";
  const { hook, getEl } = createSandbox({ reducedMotion: true });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-rm-1",
      kind: "sticker",
      direction: "in",
      sender_id: "6115500000758",
      time: 1795753530,
      sticker: {
        id: "301",
        cat_id: "10",
        type: 7,
        sprite_url: spriteUrl,
        total_frames: 12,
        duration: 960,
      },
      raw: { msgType: "chat.sticker", content: { id: 301, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const sprites = getEl("msgs").querySelectorAll("div.sticker-sprite");
  assert.equal(sprites.length, 1);
  const sp = sprites[0];
  assert.match(sp.style.animation, /^sticker-sprite-play \d+ms steps\(12, end\) infinite$/);
  assert.equal(sp.style.backgroundPosition, "0% 0");
  assert.equal(sp.dataset.reducedMotion, undefined);
  assert.equal(sp.style.backgroundSize, "1200% 100%");
});

// =============================================================================
// 6. Sticker picker animated preview via hook.loadStickers
// =============================================================================

test("6. loadStickers renders animated sprite preview and animated webp preview in sticker picker grid", async () => {
  const spriteUrl = "https://zalo-api.zadn.vn/stickers/picker-sprite-8.png";
  const staticUrl1 = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=501&size=130";
  const webpUrl = "https://zalo-api.zadn.vn/stickers/picker-anim-502.webp";
  const staticUrl2 = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=502&size=130";

  const { hook, document } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/recommended")) {
        return {
          ok: true,
          items: [
            {
              id: "501",
              cate_id: "11",
              type: 7,
              text: "Nhảy",
              sprite_url: spriteUrl,
              total_frames: 8,
              duration: 640,
              static_url: staticUrl1,
              url: staticUrl1,
            },
            {
              id: "502",
              cate_id: "11",
              type: 7,
              text: "Cười",
              webp_url: webpUrl,
              static_url: staticUrl2,
              url: webpUrl,
            },
          ],
        };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  assert.equal(typeof hook.loadStickers, "function", "__ZALO_TEST_HOOK__ must export loadStickers");

  const grid = document.createElement("div");
  grid.className = "sgrid";
  await hook.loadStickers(grid, "/api/stickers/recommended");
  await flushAsync();

  const btns = grid.querySelectorAll("button");
  assert.equal(btns.length, 2, "grid must contain 2 sticker buttons");

  const sp = btns[0].querySelector("div.sticker-sprite");
  assert.ok(sp, "button 1 must contain <div class='sticker-sprite'>");
  assert.ok(sp.style.animation.includes("steps(8, end)"), `expected steps(8, end), got: ${sp.style.animation}`);
  assert.ok(sp.style.animation.includes("infinite"), `expected infinite, got: ${sp.style.animation}`);

  const img = btns[1].querySelector("img.sticker-img");
  assert.ok(img, "button 2 must contain <img class='sticker-img'>");
  assert.equal(img.getAttribute("src"), webpUrl);
});

// =============================================================================
// 7. Security & fallback
// =============================================================================

test("7a. Blocks unsafe javascript: sprite_url without putting javascript: into backgroundImage", async () => {
  const staticUrl = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=601&size=130";
  const { hook, getEl, imageProbes } = createSandbox();

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-xss-1",
      kind: "sticker",
      direction: "in",
      sender_id: "6115500000758",
      time: 1795753540,
      sticker: {
        id: "601",
        cat_id: "10",
        type: 7,
        sprite_url: "javascript:alert(1)",
        total_frames: 12,
        duration: 960,
        static_url: staticUrl,
        url: staticUrl,
      },
      raw: { msgType: "chat.sticker", content: { id: 601, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const msgsBox = getEl("msgs");
  walkElements(msgsBox, (node) => {
    const bg = String(node.style.backgroundImage || "");
    assert.ok(!/javascript:/i.test(bg), `backgroundImage must never contain javascript:, got: ${bg}`);
    const src = String(node.getAttribute("src") || "");
    assert.ok(!/javascript:/i.test(src), `src must never contain javascript:, got: ${src}`);
  });
  assert.ok(!imageProbes.some((p) => /javascript:/i.test(p.src)), "must not probe javascript: URL");

  // Direct createStickerVisual call with unsafe spriteUrl falls back to safe staticUrl
  const direct = hook.createStickerVisual({ mode: "sprite", spriteUrl: "javascript:alert(1)", staticUrl });
  assert.equal(direct.tagName, "IMG");
  assert.equal(direct.getAttribute("src"), staticUrl);
});

test("7b. Sprite probe.onerror() falls back to <img class='sticker-img'> with static_url", async () => {
  const spriteUrl = "https://zalo-api.zadn.vn/stickers/broken-sprite.png";
  const staticUrl = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=602&size=130";
  const { hook, getEl, imageProbes } = createSandbox();

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  hook.mergeMsgs([
    {
      id: "stk-err-1",
      kind: "sticker",
      direction: "in",
      sender_id: "6115500000758",
      time: 1795753550,
      sticker: {
        id: "602",
        cat_id: "10",
        type: 7,
        sprite_url: spriteUrl,
        static_url: staticUrl,
        url: staticUrl,
      },
      raw: { msgType: "chat.sticker", content: { id: 602, catId: 10, type: 7 } },
    },
  ]);
  hook.renderMsgs();
  await flushAsync();

  const probe = imageProbes.find((p) => p.src === spriteUrl);
  assert.ok(probe, "must create Image probe for sprite_url");
  assert.equal(typeof probe.onerror, "function", "probe must attach onerror handler");

  probe.onerror();
  await flushAsync();

  const msgsBox = getEl("msgs");
  assert.equal(msgsBox.querySelectorAll(".sticker-sprite").length, 0, "broken sprite must be replaced by static img fallback");
  const imgs = msgsBox.querySelectorAll("img.sticker-img");
  assert.equal(imgs.length, 1, "must fall back to <img class='sticker-img'>");
  assert.equal(imgs[0].getAttribute("src"), staticUrl);
});
