// Regression tests for animated type-7 stickers (e.g. {catId:11190, id:34838}, {catId:50, id:1111}):
// - sprite_url with ext=0 and total_frames=0 must NOT downgrade to static /webpc
// - category stub with ext=0 and total_frames=0 must upgrade via /api/stickers/detail/{id}
// - sprite_url with &ext=2 or .webp (even when ext=0/null) or square 130x130 probe must play as animated WebP <img>
// - non-webpc webp_url with ext=0 and total_frames=0 plays as WebP while total_frames=1 and type=1 stay static
// - preserves anti-scroll-jump (keepMsgsBottomIfSticking, .sticker-loading 8rem) & resource caps

"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const appCssPath = path.join(ROOT, "static", "zalo", "app.css");
const stickerRsPath = path.join(ROOT, "src", "rest", "sticker.rs");
const ingressRsPath = path.join(ROOT, "src", "ingress.rs");

const appSrc = fs.readFileSync(appJsPath, "utf8");
const cssSrc = fs.readFileSync(appCssPath, "utf8");
const stickerRsSrc = fs.readFileSync(stickerRsPath, "utf8");
const ingressRsSrc = fs.readFileSync(ingressRsPath, "utf8");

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
        if (value === null || value === undefined || value === "") removeProp(prop);
        else setProp(prop, value);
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

  const attrConds = [];
  rest = rest.replace(/\[([^\]]+)\]/g, (_, inner) => {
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
    let scrollHeightVal = 800;
    let scrollTopVal = 0;
    let clientHeightVal = 400;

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
          } else if (f) classes.add(x);
          else classes.delete(x);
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
        for (const entry of [...all.filter((x) => x.capture), ...all.filter((x) => !x.capture)]) {
          if (entry.once) el.removeEventListener(ev.type, entry.fn, entry.capture);
          entry.fn.call(el, ev);
          if (ev._stopImmediate) break;
        }
        return true;
      },
      appendChild(c) {
        if (!c) return c;
        for (const node of expandNodes([c])) {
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
      removeChild(c) {
        detachNode(c);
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
      get scrollHeight() {
        return scrollHeightVal;
      },
      set scrollHeight(v) {
        scrollHeightVal = Number(v) || 0;
      },
      get scrollTop() {
        return scrollTopVal;
      },
      set scrollTop(v) {
        scrollTopVal = Number(v) || 0;
      },
      get clientHeight() {
        return clientHeightVal;
      },
      set clientHeight(v) {
        clientHeightVal = Number(v) || 0;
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
    hasFocus: () => true,
    body,
    activeElement: { tagName: "BODY" },
    documentElement,
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl, docListeners };
}

function createSandbox(opts = {}) {
  const { document, getEl, docListeners } = createMockDom();
  let hookData = null;
  const stickerFetches = [];
  const imageProbes = [];

  class FakeImage {
    constructor() {
      this._src = "";
      this._onload = null;
      this._onerror = null;
      this.naturalWidth = 640;
      this.naturalHeight = 480;
      imageProbes.push(this);
    }

    get src() {
      return this._src;
    }

    set src(val) {
      this._src = String(val ?? "");
      if (opts.imageSizes && Object.prototype.hasOwnProperty.call(opts.imageSizes, this._src)) {
        const sz = opts.imageSizes[this._src];
        if (sz.naturalWidth != null) this.naturalWidth = sz.naturalWidth;
        if (sz.naturalHeight != null) this.naturalHeight = sz.naturalHeight;
      }
    }

    get onload() {
      return this._onload;
    }
    set onload(fn) {
      this._onload = fn;
    }
    get onerror() {
      return this._onerror;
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
    WeakSet,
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
    setTimeout,
    clearTimeout,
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
    matchMedia: (query) => ({
      matches: /prefers-reduced-motion\s*:\s*reduce/i.test(String(query)) ? Boolean(opts.reducedMotion) : false,
      media: String(query),
      addEventListener() {},
      removeEventListener() {},
      addListener() {},
      removeListener() {},
    }),
    document,
    window: null,
    Image: FakeImage,
    AbortController,
    MutationObserver: class {
      observe() {}
      disconnect() {}
      takeRecords() { return []; }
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
      play() { return Promise.resolve(); }
      pause() {}
    },
    EventSource: class {
      addEventListener() {}
      removeEventListener() {}
      close() {}
    },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(
      function FakeURL(u, b) {
        return new URL(u, b || "http://localhost:8095");
      },
      { createObjectURL: () => "blob:mock", revokeObjectURL: () => {} }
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
      return { ok: true, status: 200, json: async () => ({ ok: true }), text: async () => "{}" };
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
  vm.runInContext(opts.srcOverride || appSrc, sandbox, { filename: appJsPath });

  return { sandbox, hook: hookData, document, getEl, docListeners, stickerFetches, imageProbes };
}

async function flushAsync() {
  for (let i = 0; i < 8; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
}

function assertStickerAnimates(rowEl, label) {
  assert.ok(rowEl, `${label}: row must exist`);
  const sprite = rowEl.querySelector("div.sticker-sprite");
  const img = rowEl.querySelector("img.sticker-img");
  if (sprite) {
    assert.ok(
      String(sprite.style.animation || "").includes("sticker-sprite-play"),
      `${label}: sprite style.animation must include sticker-sprite-play, got: ${sprite.style.animation}`
    );
    const frames = Number(sprite.style.getPropertyValue("--sprite-frames") || sprite.dataset.frames || 0);
    assert.ok(frames > 1, `${label}: --sprite-frames must be > 1, got: ${frames}`);
    return { kind: "sprite", el: sprite, frames };
  }
  assert.ok(img, `${label}: must render animated sprite or animated img`);
  const mode = img.getAttribute("data-sticker-mode");
  assert.ok(mode === "webp" || mode === "gif", `${label}: img must be animated webp/gif, got mode=${mode}, src=${img.getAttribute("src")}`);
  return { kind: mode, el: img };
}

test("1a. Sticker type 7 với ext=0, total_frames=0 và sprite_url + /webpc phải dựng sprite động + probe khung", async () => {
  const sprite1111 = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130";
  const static1111 = "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=1111&size=130";
  const sprite34838 = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130";
  const static34838 = "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=34838&size=130";

  const { hook, getEl, imageProbes } = createSandbox({
    imageSizes: {
      [sprite1111]: { naturalWidth: 1560, naturalHeight: 130 },
      [sprite34838]: { naturalWidth: 1300, naturalHeight: 130 },
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "9000000000000000001", type: "group", name: "Smarthome" };

  hook.mergeMsgs([
    {
      id: "msg-1111-ext0",
      kind: "sticker",
      direction: "in",
      sender_id: "peer-1",
      time: 1796004840,
      sticker: {
        id: "1111",
        cat_id: "50",
        type: 7,
        ext: 0,
        total_frames: 0,
        sprite_url: sprite1111,
        webp_url: static1111,
        url: static1111,
      },
      raw: { msgType: "chat.sticker", content: { catId: 50, id: 1111, type: 7 } },
    },
    {
      id: "msg-34838-ext0",
      kind: "sticker",
      direction: "out",
      sender_id: "me",
      time: 1796004900,
      sticker: {
        id: "34838",
        cat_id: "11190",
        type: 7,
        ext: 0,
        total_frames: 0,
        sprite_url: sprite34838,
        webp_url: static34838,
        url: static34838,
      },
      raw: { msgType: "chat.sticker", content: { catId: 11190, id: 34838, type: 7 } },
    },
  ], hook.S.cur);
  hook.renderMsgs();
  await flushAsync();

  for (const p of imageProbes) {
    if (typeof p.onload === "function") p.onload();
  }
  await flushAsync();

  const msgsBox = getEl("msgs");
  const r1 = assertStickerAnimates(msgsBox.querySelector('[data-msg-id="msg-1111-ext0"]'), "1111");
  assert.equal(r1.frames, 12);
  const r2 = assertStickerAnimates(msgsBox.querySelector('[data-msg-id="msg-34838-ext0"]'), "34838");
  assert.equal(r2.frames, 10);
});

test("1b. Category stub /webpc kèm ext=0, total_frames=0 phải gọi /api/stickers/detail/{id} nâng cấp thành động và tái dùng cache", async () => {
  const static1111 = "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=1111&size=130";
  const sprite1111 = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130";
  const static34838 = "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=34838&size=130";
  const sprite34838 = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130&ext=2";

  const { hook, getEl, stickerFetches } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/50")) {
        return { ok: true, items: [{ id: "1111", cate_id: "50", type: 7, ext: 0, url: static1111 }] };
      }
      if (url.startsWith("/api/stickers/detail/1111")) {
        return {
          ok: true,
          item: {
            id: "1111",
            cate_id: "50",
            type: 7,
            ext: 0,
            total_frames: 16,
            duration: 100,
            sprite_url: sprite1111,
            webp_url: static1111,
            url: sprite1111,
          },
        };
      }
      if (url.startsWith("/api/stickers/category/11190")) {
        return { ok: true, items: [{ id: "34838", cate_id: "11190", type: 7, ext: 0, url: static34838 }] };
      }
      if (url.startsWith("/api/stickers/detail/34838")) {
        return {
          ok: true,
          item: {
            id: "34838",
            cate_id: "11190",
            type: 7,
            ext: 2,
            sprite_url: sprite34838,
            webp_url: static34838,
            checksum: "cs34838",
            url: sprite34838,
          },
        };
      }
      return { error: "unexpected" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "9000000000000000001", type: "group", name: "Smarthome" };

  hook.mergeMsgs([
    {
      id: "msg-cat-1111",
      kind: "sticker",
      direction: "in",
      sender_id: "peer-1",
      time: 1796004840,
      sticker: { id: "1111", cat_id: "50", type: 7 },
      raw: { msgType: "chat.sticker", content: { catId: 50, id: 1111, type: 7 } },
    },
    {
      id: "msg-cat-34838",
      kind: "sticker",
      direction: "out",
      sender_id: "me",
      time: 1796004900,
      sticker: { id: "34838", cat_id: "11190", type: 7 },
      raw: { msgType: "chat.sticker", content: { catId: 11190, id: 34838, type: 7 } },
    },
  ], hook.S.cur);

  hook.renderMsgs();
  await flushAsync();

  assert.ok(stickerFetches.some((u) => u.startsWith("/api/stickers/detail/1111")), "must fetch detail/1111 despite ext=0");
  assert.ok(stickerFetches.some((u) => u.startsWith("/api/stickers/detail/34838")), "must fetch detail/34838 despite ext=0");

  const msgsBox = getEl("msgs");
  const r1 = assertStickerAnimates(msgsBox.querySelector('[data-msg-id="msg-cat-1111"]'), "detail-1111");
  assert.equal(r1.kind, "sprite");
  assert.equal(r1.frames, 16);
  assert.ok(r1.el.style.animation.includes("1600ms steps(16, end) infinite"));

  const r2 = assertStickerAnimates(msgsBox.querySelector('[data-msg-id="msg-cat-34838"]'), "detail-34838");
  assert.equal(r2.kind, "webp");
  assert.equal(r2.el.getAttribute("src"), sprite34838 + "&checksum=cs34838");

  const fetchCountBefore = stickerFetches.length;
  hook.renderMsgs();
  await flushAsync();
  assert.equal(stickerFetches.length, fetchCountBefore, "2nd render must reuse cache without extra /api/stickers/* fetches");
});

test("2. sprite_url chứa &ext=2 hoặc đuôi .webp (kể cả ext=0 / thiếu ext) phải dựng <img data-sticker-mode='webp'>", () => {
  const { hook } = createSandbox();

  const specExt2Url = hook.stickerSpecFromObj({
    id: 34838,
    catId: 11190,
    type: 7,
    ext: 0,
    totalFrames: 0,
    stickerSpriteUrl: "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130&ext=2",
    stickerWebpUrl: "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=34838&size=130",
    checksum: "abc",
  });
  assert.equal(specExt2Url.mode, "webp");
  assert.equal(specExt2Url.url, "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130&ext=2&checksum=abc");
  const vis1 = hook.createStickerVisual(specExt2Url);
  assert.equal(vis1.tagName, "IMG");
  assert.equal(vis1.getAttribute("data-sticker-mode"), "webp");

  const specDotWebp = hook.stickerSpecFromObj({
    id: 34839,
    catId: 11190,
    type: 7,
    stickerSpriteUrl: "https://zalo-api.zadn.vn/stickers/anim-34839.webp",
    stickerWebpUrl: "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=34839&size=130",
  });
  assert.equal(specDotWebp.mode, "webp");
  const vis2 = hook.createStickerVisual(specDotWebp);
  assert.equal(vis2.tagName, "IMG");
  assert.equal(vis2.getAttribute("data-sticker-mode"), "webp");
});

test("3. sprite_url không ghi ext=2 và probe trả khung vuông 130x130 (WebP động trên /sprite) phải chuyển thành <img data-sticker-mode='webp'> và cache singleImage", async () => {
  const spriteSquare = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=34838&size=130";
  const staticThumb = "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=34838&size=130";
  const { hook, getEl, imageProbes } = createSandbox({
    imageSizes: {
      [spriteSquare]: { naturalWidth: 130, naturalHeight: 130 },
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "9000000000000000001", type: "group", name: "Smarthome" };

  hook.mergeMsgs([
    {
      id: "msg-square-sprite",
      kind: "sticker",
      direction: "out",
      sender_id: "me",
      time: 1796004900,
      sticker: {
        id: "34838",
        cat_id: "11190",
        type: 7,
        ext: 0,
        total_frames: 0,
        sprite_url: spriteSquare,
        webp_url: staticThumb,
        url: spriteSquare,
      },
      raw: { msgType: "chat.sticker", content: { catId: 11190, id: 34838, type: 7 } },
    },
  ], hook.S.cur);
  hook.renderMsgs();
  await flushAsync();

  const probe = imageProbes.find((p) => p.src === spriteSquare);
  assert.ok(probe, "must probe square sprite_url when totalFrames=0");
  probe.onload();
  await flushAsync();

  const msgsBox = getEl("msgs");
  const row = msgsBox.querySelector('[data-msg-id="msg-square-sprite"]');
  assert.equal(row.querySelectorAll("div.sticker-sprite").length, 0, "square sprite must replace div.sticker-sprite");
  const res = assertStickerAnimates(row, "square-webp");
  assert.equal(res.kind, "webp");
  assert.equal(res.el.getAttribute("src"), spriteSquare);

  const metaCached = hook.S.stickerSpriteMeta.get(spriteSquare);
  assert.ok(metaCached && metaCached.singleImage === true, "must cache singleImage: true in S.stickerSpriteMeta");

  const probesBefore = imageProbes.length;
  hook.renderMsgs();
  await flushAsync();
  assert.equal(imageProbes.length, probesBefore, "2nd render must use cached singleImage without new Image probe");
  const res2 = assertStickerAnimates(msgsBox.querySelector('[data-msg-id="msg-square-sprite"]'), "square-webp-cached");
  assert.equal(res2.kind, "webp");
});

test("4. webp_url (không phải /webpc) + ext=0, totalFrames=0 chạy WebP động; totalFrames=1 hoặc type=1 vẫn giữ tĩnh và không gọi detail thừa", async () => {
  const { hook, stickerFetches } = createSandbox({
    onStickerFetch: (url) => {
      if (url.startsWith("/api/stickers/category/50")) {
        return {
          ok: true,
          items: [{ id: "1110", cate_id: "50", type: 1, ext: 0, url: "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=1110&size=130" }],
        };
      }
      return { error: "unexpected" };
    },
  });

  const nonWebpcSpec = hook.stickerSpecFromObj({
    id: 7001,
    type: 7,
    ext: 0,
    totalFrames: 0,
    checksum: "ck7001",
    stickerWebpUrl: "https://zalo-api.zadn.vn/stickers/anim-7001.webp",
  });
  assert.equal(nonWebpcSpec.mode, "webp");
  assert.equal(nonWebpcSpec.url, "https://zalo-api.zadn.vn/stickers/anim-7001.webp?checksum=ck7001");

  const explicitOneFrame = hook.stickerSpecFromObj({
    id: 7002,
    type: 3,
    ext: 0,
    totalFrames: 1,
    stickerSpriteUrl: "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=7002&size=130",
    stickerWebpUrl: "https://zalo-api.zadn.vn/stickers/thumb-7002.webp",
  });
  assert.equal(explicitOneFrame.mode, "static");

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "9000000000000000001", type: "group", name: "Smarthome" };
  const resolvedStatic = await hook.resolveStickerUrl({
    id: "1110",
    catId: "50",
    type: "1",
    ext: 0,
    totalFrames: 0,
    mode: "static",
    url: "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid=1110&size=130",
  });
  assert.equal(resolvedStatic.mode, "static");
  assert.equal(stickerFetches.some((u) => u.includes("/detail/")), false, "type=1 static sticker must not call /detail/");
});

test("5. Giữ nguyên chống cuộn nhảy, CSS 0% 0, reset inline backgroundPosition/reducedMotion, trần tài nguyên và hợp đồng Rust", async () => {
  // CSS contracts
  assert.match(cssSrc, /\.sticker-msg\.sticker-loading\s*\{[^}]*min-width:\s*8rem;\s*min-height:\s*8rem;/, "must keep 8rem sticker-loading placeholder");
  assert.match(cssSrc, /@keyframes\s+sticker-sprite-play\s*\{\s*from\s*\{\s*background-position:\s*0%\s+0;\s*\}\s*to\s*\{\s*background-position:\s*var\(--sprite-end,\s*100%\)\s+0;\s*\}\s*\}/);

  // applySpriteFrames reset when reduced motion is false
  const { hook, getEl } = createSandbox({ reducedMotion: false });
  const div = hook.createStickerVisual({
    mode: "sprite",
    spriteUrl: "https://zalo-api.zadn.vn/stickers/s-reset.png",
    totalFrames: 8,
    duration: 100,
  });
  assert.equal(div.style.backgroundPosition, "0% 0");
  assert.equal(div.dataset.reducedMotion, undefined);

  // keepMsgsBottomIfSticking still works when detail upgrade replaces sticker-loading slot
  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "9000000000000000001", type: "group", name: "Smarthome" };
  const box = getEl("msgs");
  box.scrollHeight = 1200;
  box.clientHeight = 400;
  box.scrollTop = 800;
  hook.setStickBottom(true, { force: true, reset: true });

  const body = hook.bubbleBody({
    id: "m-stick",
    kind: "sticker",
    direction: "in",
    sender_id: "peer-1",
    time: 1796004900,
    raw: { msgType: "chat.sticker", content: { catId: 50, id: 1111, type: 7 } },
  });
  assert.ok(body.classList.contains("sticker-loading"));
  box.appendChild(body);
  box.scrollHeight = 1350;
  assert.equal(hook.keepMsgsBottomIfSticking(box), true, "keepMsgsBottomIfSticking must stay active");
  assert.equal(box.scrollTop, 1350);

  // Rust contracts: balanced braces (ignoring comments/strings) & new helper in both sticker.rs and ingress.rs
  function rustBraceDepth(src) {
    let depth = 0;
    let i = 0;
    while (i < src.length) {
      if (src[i] === "/" && src[i + 1] === "/") {
        while (i < src.length && src[i] !== "\n") i += 1;
        continue;
      }
      if (src[i] === "/" && src[i + 1] === "*") {
        i += 2;
        while (i < src.length && !(src[i] === "*" && src[i + 1] === "/")) i += 1;
        i += 2;
        continue;
      }
      if (src[i] === "r" && (src[i + 1] === '"' || src[i + 1] === "#")) {
        let hashes = 0;
        let j = i + 1;
        while (src[j] === "#") { hashes += 1; j += 1; }
        if (src[j] === '"') {
          i = j + 1;
          const endSeq = '"' + "#".repeat(hashes);
          const endIdx = src.indexOf(endSeq, i);
          i = endIdx >= 0 ? endIdx + endSeq.length : src.length;
          continue;
        }
      }
      if (src[i] === '"') {
        i += 1;
        while (i < src.length) {
          if (src[i] === "\\") i += 2;
          else if (src[i] === '"') { i += 1; break; }
          else i += 1;
        }
        continue;
      }
      if (src[i] === "'" && src[i + 2] === "'" && src[i + 1] !== "\\") {
        i += 3;
        continue;
      }
      if (src[i] === "'" && src[i + 1] === "\\" && src[i + 3] === "'") {
        i += 4;
        continue;
      }
      if (src[i] === "{") depth += 1;
      else if (src[i] === "}") depth -= 1;
      assert.ok(depth >= 0, `unexpected '}' in Rust source at index ${i}`);
      i += 1;
    }
    return depth;
  }

  for (const [name, src] of [["src/rest/sticker.rs", stickerRsSrc], ["src/ingress.rs", ingressRsSrc]]) {
    assert.match(src, /fn is_animated_webp_sprite_url\(url:\s*&str\)\s*->\s*bool/, `${name} must define is_animated_webp_sprite_url`);
    assert.match(src, /stype_num\s*!=\s*Some\(1_u64\)/, `${name} must exclude static type 1 instead of requiring ext.is_none()`);
    assert.equal(rustBraceDepth(src), 0, `${name} must have balanced braces`);
  }
});
