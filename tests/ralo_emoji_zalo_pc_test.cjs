"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const emojiDataPath = path.join(ROOT, "static", "zalo", "emoji-data.js");
const emojiJsPath = path.join(ROOT, "static", "zalo", "emoji.js");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const emojiJsonPath = path.join(ROOT, "static", "zalo", "zalo-pc", "emoji-data.json");
const zaloPcAssetsRsPath = path.join(ROOT, "src", "rest", "zalo_pc_assets.rs");
const webuiRsPath = path.join(ROOT, "src", "rest", "webui.rs");

const emojiDataSrc = fs.readFileSync(emojiDataPath, "utf8");
const emojiJsSrc = fs.readFileSync(emojiJsPath, "utf8");
const appSrc = fs.readFileSync(appJsPath, "utf8");

const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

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

function createMockDom(opts = {}) {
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
      offsetTop: 0,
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
      click() {
        return el.dispatchEvent({ type: "click", target: el, bubbles: true });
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
      focus() {
        document.activeElement = el;
      },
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
    getElementById: (id) => {
      const key = String(id);
      const stack = [documentElement];
      while (stack.length) {
        const cur = stack.shift();
        if (cur && cur.nodeType === 1) {
          if (cur.id === key) return cur;
          for (const c of cur.children || []) stack.push(c);
        }
      }
      if (opts.strictGetElementById) return null;
      return getEl(key);
    },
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

function createEmojiSandbox() {
  const { document, getEl } = createMockDom({ strictGetElementById: true });
  const storage = new Map();
  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    RegExp,
    Number,
    String,
    Boolean,
    Error,
    TypeError,
    encodeURIComponent,
    decodeURIComponent,
    setTimeout,
    clearTimeout,
    innerWidth: 1280,
    innerHeight: 800,
    document,
    window: null,
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(emojiDataSrc, sandbox, { filename: emojiDataPath });
  vm.runInContext(emojiJsSrc, sandbox, { filename: emojiJsPath });

  return { sandbox, document, getEl, EmojiData: sandbox.EmojiData, Emoji: sandbox.Emoji };
}

function createFullSandbox(opts = {}) {
  const { document, getEl, docListeners } = createMockDom();
  let hookData = null;
  const stickerFetches = [];
  const imageProbes = [];
  const storage = new Map();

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
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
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
  vm.runInContext(emojiDataSrc, sandbox, { filename: emojiDataPath });
  vm.runInContext(emojiJsSrc, sandbox, { filename: emojiJsPath });
  vm.runInContext(appSrc, sandbox, { filename: appJsPath });

  return {
    sandbox,
    hook: hookData,
    EmojiData: sandbox.EmojiData,
    Emoji: sandbox.Emoji,
    document,
    getEl,
    docListeners,
    stickerFetches,
    imageProbes,
  };
}

async function flushAsync() {
  for (let i = 0; i < 8; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
}

function assertPngFile(filePath, ctx) {
  assert.ok(fs.existsSync(filePath), `${ctx}: missing PNG file ${filePath}`);
  const fd = fs.openSync(filePath, "r");
  try {
    const header = Buffer.alloc(8);
    const bytesRead = fs.readSync(fd, header, 0, 8, 0);
    assert.equal(bytesRead, 8, `${ctx}: short read on ${filePath}`);
    assert.ok(header.equals(PNG_MAGIC), `${ctx}: invalid PNG magic bytes in ${filePath}`);
  } finally {
    fs.closeSync(fd);
  }
}

// =============================================================================
// 1. Emoji picker & Zalo PC 64px PNG mapping
// =============================================================================

test("1a. EmojiData has exact 9 Zalo PC categories (1,381 items) and every item maps to a valid emoji-64 PNG on disk", () => {
  const { EmojiData, Emoji } = createEmojiSandbox();
  const expectedOrder = ["zalo", "people", "nature", "food", "activity", "travel", "objects", "symbols", "flags"];
  const cats = EmojiData.categories;
  assert.deepEqual(
    Array.from(cats, (c) => c.id),
    expectedOrder,
    "EmojiData.categories must match exact 9 Zalo PC category IDs in order"
  );

  let total = 0;
  const emoji64Dir = path.join(ROOT, "static", "zalo", "zalo-pc", "emoji-64");
  const verifiedFiles = new Map();

  for (const cat of cats) {
    assert.ok(Array.isArray(cat.items) && cat.items.length > 0, `category ${cat.id} must have items`);
    for (const item of cat.items) {
      total++;
      const [ch, , , tile, code] = item;
      const fromTile = Emoji.tileUrl(tile);
      const fromCode = Emoji.emojiUrl(code);
      const expectedMatch = /^\/ui\/zalo-pc\/emoji-64\/row-(\d+)-column-(\d+)\.png$/.exec(fromTile);
      assert.ok(expectedMatch, `tileUrl(${tile}) must match /ui/zalo-pc/emoji-64/row-R-column-C.png, got ${fromTile}`);
      assert.equal(fromCode, fromTile, `emojiUrl(${code}) must equal tileUrl(${tile}) for ${ch}`);

      const relName = `row-${expectedMatch[1]}-column-${expectedMatch[2]}.png`;
      if (!verifiedFiles.has(relName)) {
        assertPngFile(path.join(emoji64Dir, relName), `${cat.id}:${ch}`);
        verifiedFiles.set(relName, true);
      }
    }
  }

  assert.equal(total, 1381, "total items across all 9 categories must be 1,381");
});

test("1b. Emoji.open renders .ep-img PNGs, .ep-t-img category tabs + recent SVG, handles Zalo shortcodes & Unicode picks, and searches Vietnamese/English", () => {
  const { Emoji, document } = createEmojiSandbox();
  const emojiJson = JSON.parse(fs.readFileSync(emojiJsonPath, "utf8"));

  // Seed one recent item first so the 'recent' tab + clock SVG render immediately on open,
  // and also exercise clicking items with keepOpen: true.
  Emoji.remember(":)");

  const picked = [];
  const handle = Emoji.open({
    keepOpen: true,
    onPick: (val) => picked.push(val),
  });

  const panel = document.getElementById("emoji-panel");
  assert.ok(panel && panel.isConnected, "#emoji-panel must be attached to document.body");

  const cells = panel.querySelectorAll(".ep-e");
  assert.ok(cells.length >= 1381, `expected >= 1381 .ep-e buttons (1381 + recent), got ${cells.length}`);
  for (const btn of cells) {
    const img = btn.querySelector("img.ep-img");
    assert.ok(img, `button ${btn.getAttribute("data-ch")} must render <img class="ep-img"> instead of plain text emoji`);
    const src = img.getAttribute("src") || "";
    assert.match(src, /^\/ui\/zalo-pc\/emoji-64\/row-\d+-column-\d+\.png$/, `unexpected ep-img src: ${src}`);
    assert.equal(
      btn.children.length,
      1,
      `button ${btn.getAttribute("data-ch")} must only contain <img> (no raw text emoji node)`
    );
  }

  const tabs = panel.querySelectorAll(".ep-t");
  assert.equal(tabs.length, 10, "expected 1 recent tab + 9 category tabs");
  assert.equal(tabs[0].getAttribute("data-cat"), "recent");
  assert.ok(tabs[0].querySelector("svg"), "recent tab must render clock SVG");
  for (let i = 1; i < tabs.length; i++) {
    const tImg = tabs[i].querySelector("img.ep-t-img");
    assert.ok(tImg, `category tab ${tabs[i].getAttribute("data-cat")} must render .ep-t-img`);
    assert.match(tImg.getAttribute("src") || "", /^\/ui\/zalo-pc\/emoji-64\/row-\d+-column-\d+\.png$/);
  }

  // Click Zalo emojis ':)' and '/-heart' -> exact Zalo shortcode matching emoji-data.json
  const smileBtn = panel.querySelector('.ep-e[data-ch=":)"]');
  const heartBtn = panel.querySelector('.ep-e[data-ch="/-heart"]');
  const grinningBtn = panel.querySelector('.ep-e[data-ch="😀"]');
  const vnFlagBtn = panel.querySelector('.ep-e[data-ch="🇻🇳"]');
  assert.ok(smileBtn && heartBtn && grinningBtn && vnFlagBtn, "sample emoji buttons must exist in DOM");

  smileBtn.click();
  heartBtn.click();
  grinningBtn.click();
  vnFlagBtn.click();

  assert.deepEqual(picked, [emojiJson[":)"], emojiJson["/-heart"], "😀", "🇻🇳"]);
  assert.equal(picked[0], ":)");
  assert.equal(picked[1], "/-heart");

  // Search Vietnamese & English
  const resNgot = Emoji.search("ngot");
  assert.ok(resNgot.some((e) => e.ch === "😋"), 'Emoji.search("ngot") must find 😋');
  const resTim = Emoji.search("tim");
  assert.ok(resTim.some((e) => e.ch === "/-heart"), 'Emoji.search("tim") must find /-heart');
  const resGrinning = Emoji.search("grinning");
  assert.ok(resGrinning.some((e) => e.ch === "😀"), 'Emoji.search("grinning") must find 😀');

  // Verify panel search input also renders <img class="ep-img"> results
  const searchInput = panel.querySelector("input.ep-q");
  assert.ok(searchInput);
  searchInput.value = "ngot";
  searchInput.dispatchEvent({ type: "input", target: searchInput });
  const searchImgs = panel.querySelectorAll(".ep-e img.ep-img");
  assert.ok(searchImgs.length > 0, "search results in DOM must render .ep-img");

  handle.close();
  assert.ok(!panel.isConnected, "Emoji.open().close() must remove panel from DOM");
});

// =============================================================================
// 2. Reactions (6 main SVGs + 48 emoji-64 PNGs)
// =============================================================================

test("2a. 6 main reactions (by key and Zalo code) resolve to valid SVGs and 48 other reactions resolve to valid emoji-64 PNGs", () => {
  const { hook, Emoji } = createFullSandbox();
  const reactionsDir = path.join(ROOT, "static", "zalo", "zalo-pc", "reactions");
  const emoji64Dir = path.join(ROOT, "static", "zalo", "zalo-pc", "emoji-64");

  const mainCases = [
    ["heart", "/-heart", "heart.svg"],
    ["like", "/-strong", "like.svg"],
    ["haha", ":>", "smile.svg"],
    ["wow", ":o", "surprised.svg"],
    ["cry", ":-((" , "cry.svg"],
    ["angry", ":-h", "rage.svg"],
  ];

  for (const [key, code, svgFile] of mainCases) {
    const expectedUrl = "/ui/zalo-pc/reactions/" + svgFile;
    assert.equal(Emoji.reactionIconUrl(key), expectedUrl, `Emoji.reactionIconUrl(${key})`);
    assert.equal(Emoji.reactionIconUrl(code), expectedUrl, `Emoji.reactionIconUrl(${code})`);
    assert.equal(hook.reactionIconUrl({ key, code }), expectedUrl, `app.js reactionIconUrl({key:${key}, code:${code}})`);

    const svgPath = path.join(reactionsDir, svgFile);
    assert.ok(fs.existsSync(svgPath), `reaction SVG must exist: ${svgPath}`);
    const svgContent = fs.readFileSync(svgPath, "utf8");
    assert.ok(svgContent.includes("<svg"), `reaction SVG ${svgFile} must contain <svg`);
  }

  assert.equal(hook.REACTIONS.length, 54, "REACTIONS must contain 6 main + 48 other = 54 reactions");
  const mainKeySet = new Set(mainCases.map((c) => c[0]));
  const others = hook.REACTIONS.filter((r) => !mainKeySet.has(r.key));
  assert.equal(others.length, 48, "expected exactly 48 non-main reactions");

  for (const r of others) {
    const urlFromApp = hook.reactionIconUrl(r);
    const urlFromEmoji = Emoji.reactionIconUrl(r);
    const m = /^\/ui\/zalo-pc\/emoji-64\/(row-\d+-column-\d+\.png)$/.exec(urlFromApp);
    assert.ok(m, `reaction ${r.key} (${r.code}) must resolve to emoji-64 PNG, got: ${urlFromApp}`);
    assert.equal(urlFromEmoji, urlFromApp, `Emoji.reactionIconUrl and app reactionIconUrl must agree for ${r.key}`);
    assertPngFile(path.join(emoji64Dir, m[1]), `reaction:${r.key}`);
  }
});

test("2b. Emoji.reactionBar, reactChips, and openReactionSheet render <img class='rx-img'> with exact URLs and no raw text-emoji fallback", () => {
  const { hook, Emoji, document } = createFullSandbox();

  // 1) Emoji.reactionBar
  const quick = hook.QUICK_KEYS.map((k) => hook.REACTIONS.find((r) => r.key === k));
  const bar = Emoji.reactionBar({
    quick,
    all: hook.REACTIONS,
    mine: "heart",
    moreIcon: "plus",
    onPick: () => {},
  });
  const barBtns = bar.querySelectorAll("button.rx-b");
  assert.equal(barBtns.length, 6 + 54, "reactionBar must render 6 quick + 54 full buttons");
  for (const btn of barBtns) {
    const key = btn.getAttribute("data-key");
    const rx = hook.REACTIONS.find((r) => r.key === key);
    const img = btn.querySelector("img.rx-img");
    assert.ok(img, `reactionBar button ${key} must render <img class="rx-img">`);
    assert.equal(img.getAttribute("src"), hook.reactionIconUrl(rx));
    const span = btn.querySelector(".rx-e");
    assert.equal(span.children.length, 1, `reactionBar ${key} must not contain raw text emoji fallback`);
  }

  // 2) reactChips + 3) openReactionSheet
  hook.S.uid = "1001";
  hook.S.cur = { id: "2002", type: "user", name: "Peer" };
  const msg = {
    _id: "m-rx-1",
    id: "m-rx-1",
    kind: "text",
    text: "Xin chào",
    sender_id: "2002",
    raw: { msgId: "90001", cliMsgId: "90002", uidFrom: "2002" },
  };
  hook.S.msgs = [msg];
  hook.S.reacts = {
    "90001": {
      "1001": { icon: "/-heart", count: 1 },
      "2002": { icon: "/-beer", count: 2 },
      "3003": { icon: ":>", count: 1 },
    },
  };

  const chips = hook.reactChips(msg);
  assert.ok(chips, "reactChips must render for message with reactions");
  const chipImgs = chips.querySelectorAll(".rpill-icons img.rx-img");
  assert.equal(chipImgs.length, 3, "reactChips must render 3 <img class='rx-img'> icons");
  assert.deepEqual(
    chipImgs.map((el) => el.getAttribute("src")),
    [
      "/ui/zalo-pc/reactions/smile.svg", // ":>" from 3003 vs "/-heart" vs "/-beer" sorted by count/quickRank: beer(2), heart(1, quickRank 0), haha(1, quickRank 2)
      "/ui/zalo-pc/reactions/heart.svg",
      "/ui/zalo-pc/emoji-64/row-23-column-43.png",
    ].sort(), // verify exact URLs regardless of order, then check sorted order below
  );
  // Exact order in summarizeReactions: count desc (beer=2), then quickRank asc (heart=0, haha=2)
  assert.deepEqual(
    chipImgs.map((el) => el.getAttribute("src")),
    [
      "/ui/zalo-pc/emoji-64/row-23-column-43.png",
      "/ui/zalo-pc/reactions/heart.svg",
      "/ui/zalo-pc/reactions/smile.svg",
    ]
  );
  for (const sp of chips.querySelectorAll(".rpill-icons .rx-e")) {
    assert.equal(sp.children.length, 1);
    assert.ok(sp.querySelector("img.rx-img"));
  }

  hook.openReactionSheet(msg);
  const sheetBg = document.getElementById("rx-sheet");
  assert.ok(sheetBg && sheetBg.isConnected, "#rx-sheet must be mounted in document.body");

  const tabImgs = sheetBg.querySelectorAll(".rxsheet-tabs img.rx-img");
  assert.equal(tabImgs.length, 3, "reaction sheet filter tabs must render 3 <img class='rx-img'>");
  assert.deepEqual(
    tabImgs.map((el) => el.getAttribute("src")),
    [
      "/ui/zalo-pc/emoji-64/row-23-column-43.png",
      "/ui/zalo-pc/reactions/heart.svg",
      "/ui/zalo-pc/reactions/smile.svg",
    ]
  );

  const rowImgs = sheetBg.querySelectorAll(".rxsheet-list .rxrow-react img.rx-img");
  assert.equal(rowImgs.length, 3, "reaction sheet rows must render 3 <img class='rx-img'>");
  for (const sp of sheetBg.querySelectorAll(".rxsheet-list .rxrow-react .rx-e")) {
    assert.equal(sp.children.length, 1);
    assert.ok(sp.querySelector("img.rx-img"));
  }

  hook.closeReactionSheet();
});

// =============================================================================
// 3. Animated stickers (Zalo PC parity & 3 real sample payloads)
// =============================================================================

test("3a. ext=2 (WEBP) + stickerSpriteUrl + static stickerWebpUrl + totalFrames=0 + checksum -> mode='webp' with ?checksum= & <img data-sticker-mode='webp'>", () => {
  const { hook } = createFullSandbox();
  const spriteWebp = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=43550&size=130";
  const staticThumb = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=43550&size=130";

  const spec = hook.stickerSpecFromObj({
    id: 43550,
    catId: 11788,
    type: 3,
    ext: hook.STICKER_EXT.WEBP,
    stickerSpriteUrl: spriteWebp,
    stickerWebpUrl: staticThumb,
    totalFrames: 0,
    checksum: "abc123",
  });

  assert.equal(spec.mode, "webp");
  assert.equal(spec.url, spriteWebp + "&checksum=abc123");

  const visual = hook.createStickerVisual(spec);
  assert.equal(visual.tagName, "IMG");
  assert.equal(visual.className, "sticker-img");
  assert.equal(visual.getAttribute("data-sticker-mode"), "webp");
  assert.equal(visual.getAttribute("src"), spriteWebp + "&checksum=abc123");
});

test("3b. ext=0 + totalFrames=16 + duration=100 + stickerSpriteUrl + CDN stickerWebpUrl -> mode='sprite', 1600ms, steps(16, end), and 0 Image probes", () => {
  const { hook, imageProbes } = createFullSandbox();
  const spriteUrl = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130";
  const cdnThumb = "https://zalo-api.zadn.vn/stickers/thumb-1111.webp";

  const spec = hook.stickerSpecFromObj({
    id: 1111,
    catId: 50,
    type: 7,
    ext: 0,
    totalFrames: 16,
    duration: 100,
    stickerSpriteUrl: spriteUrl,
    stickerWebpUrl: cdnThumb,
  });

  assert.equal(spec.mode, "sprite", "must prefer sprite over static thumb when ext=0 and totalFrames=16");
  assert.equal(spec.url, spriteUrl);

  const probesBefore = imageProbes.length;
  const visual = hook.createStickerVisual(spec);
  assert.equal(imageProbes.length, probesBefore, "must create 0 redundant Image probes when totalFrames is known");
  assert.equal(visual.tagName, "DIV");
  assert.ok(visual.classList.contains("sticker-sprite"));
  assert.ok(visual.style.animation.includes("1600ms"), `expected 1600ms, got: ${visual.style.animation}`);
  assert.ok(visual.style.animation.includes("steps(16, end)"), `expected steps(16, end), got: ${visual.style.animation}`);
  assert.equal(visual.dataset.frames, "16");
});

test("3c. stickerDurationMs & sprite animation timing: duration=0, frames=10 -> 2500ms; duration=40, frames=12 -> 480ms", () => {
  const { hook } = createFullSandbox();
  assert.equal(hook.stickerDurationMs(0, 10), 2500);
  assert.equal(hook.stickerDurationMs(40, 12), 480);

  const vis10 = hook.createStickerVisual({
    mode: "sprite",
    spriteUrl: "https://zalo-api.zadn.vn/stickers/s10.png",
    totalFrames: 10,
    duration: 0,
  });
  assert.ok(vis10.style.animation.includes("2500ms"), `got: ${vis10.style.animation}`);
  assert.ok(vis10.style.animation.includes("steps(10, end)"));

  const vis12 = hook.createStickerVisual({
    mode: "sprite",
    spriteUrl: "https://zalo-api.zadn.vn/stickers/s12.png",
    totalFrames: 12,
    duration: 40,
  });
  assert.ok(vis12.style.animation.includes("480ms"), `got: ${vis12.style.animation}`);
  assert.ok(vis12.style.animation.includes("steps(12, end)"));
});

test("3d. ext=0 + totalFrames=1 + stickerSpriteUrl + stickerWebpUrl -> mode='static' (<img> with thumb, no sprite animation)", () => {
  const { hook } = createFullSandbox();
  const spriteUrl = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=2222&size=130";
  const thumbUrl = "https://zalo-api.zadn.vn/stickers/thumb-2222.webp";

  const spec = hook.stickerSpecFromObj({
    id: 2222,
    ext: 0,
    totalFrames: 1,
    stickerSpriteUrl: spriteUrl,
    stickerWebpUrl: thumbUrl,
  });

  assert.equal(spec.mode, "static");
  assert.equal(spec.url, thumbUrl);

  const visual = hook.createStickerVisual(spec);
  assert.equal(visual.tagName, "IMG");
  assert.equal(visual.className, "sticker-img");
  assert.equal(visual.getAttribute("src"), thumbUrl);
  assert.equal(visual.getAttribute("data-sticker-mode"), null);
  assert.equal(visual.style.animation, "");
});

test("3e. Real sample payloads (catId=11788/id=43550/type=3, catId=50/id=1111/type=7, catId=50/id=1111/type=3) upgrade static category stub via /api/stickers/detail/{id}", async () => {
  const fetchedUrls = [];
  const static43550 = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=43550&size=130";
  const webp43550 = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=43550&size=130";
  const static1111 = "https://zalo-api.zadn.vn/api/emoticon/sticker/webpc?eid=1111&size=130";
  const sprite1111 = "https://zalo-api.zadn.vn/api/emoticon/sprite?eid=1111&size=130";

  const { hook, getEl } = createFullSandbox({
    onStickerFetch: (url) => {
      fetchedUrls.push(url);
      if (url.startsWith("/api/stickers/category/11788")) {
        return {
          ok: true,
          items: [{ id: 43550, cate_id: 11788, type: 3, url: static43550 }],
        };
      }
      if (url.startsWith("/api/stickers/detail/43550")) {
        return {
          ok: true,
          item: {
            id: 43550,
            cate_id: 11788,
            type: 3,
            ext: 2,
            stickerSpriteUrl: webp43550,
            stickerWebpUrl: static43550,
            totalFrames: 0,
            checksum: "cs43550",
          },
        };
      }
      if (url.startsWith("/api/stickers/category/50")) {
        return {
          ok: true,
          items: [{ id: 1111, cate_id: 50, type: 7, url: static1111 }],
        };
      }
      if (url.startsWith("/api/stickers/detail/1111")) {
        return {
          ok: true,
          item: {
            id: 1111,
            cate_id: 50,
            type: 7,
            ext: 0,
            stickerSpriteUrl: sprite1111,
            stickerWebpUrl: static1111,
            totalFrames: 16,
            duration: 100,
          },
        };
      }
      return { error: "unexpected_fetch" };
    },
  });

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };

  // Render first two real payloads: (11788, 43550, type 3) and (50, 1111, type 7)
  hook.mergeMsgs(
    [
      {
        id: "msg-43550",
        kind: "sticker",
        direction: "in",
        sender_id: "6115500000758",
        time: 1795753600,
        raw: { msgType: "chat.sticker", content: { catId: 11788, id: 43550, type: 3 } },
      },
      {
        id: "msg-1111-t7",
        kind: "sticker",
        direction: "in",
        sender_id: "6115500000758",
        time: 1795753610,
        raw: { msgType: "chat.sticker", content: { catId: 50, id: 1111, type: 7 } },
      },
    ],
    hook.S.cur
  );
  hook.renderMsgs();
  await flushAsync();

  assert.ok(fetchedUrls.some((u) => u.startsWith("/api/stickers/category/11788")));
  assert.ok(fetchedUrls.some((u) => u.startsWith("/api/stickers/detail/43550")));
  assert.ok(fetchedUrls.some((u) => u.startsWith("/api/stickers/category/50")));
  assert.ok(fetchedUrls.some((u) => u.startsWith("/api/stickers/detail/1111")));

  const msgsBox = getEl("msgs");
  const row43550 = msgsBox.querySelector('[data-msg-id="msg-43550"]');
  assert.ok(row43550);
  const img43550 = row43550.querySelector("img.sticker-img");
  assert.ok(img43550, "43550 must upgrade to animated <img class='sticker-img'>");
  assert.equal(img43550.getAttribute("data-sticker-mode"), "webp");
  assert.equal(img43550.getAttribute("src"), webp43550 + "&checksum=cs43550");

  const row1111t7 = msgsBox.querySelector('[data-msg-id="msg-1111-t7"]');
  assert.ok(row1111t7);
  const spriteEl7 = row1111t7.querySelector("div.sticker-sprite");
  assert.ok(spriteEl7, "1111 (type 7) must upgrade to <div class='sticker-sprite'>");
  assert.ok(spriteEl7.style.animation.includes("1600ms"));
  assert.ok(spriteEl7.style.animation.includes("steps(16, end)"));

  // Now verify payload 3: {"catId":50,"id":1111,"type":3} starting from a fresh sandbox with static-only category stub
  const fetched3 = [];
  const sb3 = createFullSandbox({
    onStickerFetch: (url) => {
      fetched3.push(url);
      if (url.startsWith("/api/stickers/category/50")) {
        return { ok: true, items: [{ id: 1111, cate_id: 50, type: 3, url: static1111 }] };
      }
      if (url.startsWith("/api/stickers/detail/1111")) {
        return {
          ok: true,
          item: {
            id: 1111,
            cate_id: 50,
            type: 3,
            ext: 0,
            stickerSpriteUrl: sprite1111,
            stickerWebpUrl: static1111,
            totalFrames: 16,
            duration: 100,
          },
        };
      }
      return { error: "unexpected_fetch" };
    },
  });
  sb3.hook.S.uid = "9100000000000002936";
  sb3.hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };
  sb3.hook.mergeMsgs(
    [
      {
        id: "msg-1111-t3",
        kind: "sticker",
        direction: "in",
        sender_id: "6115500000758",
        time: 1795753620,
        raw: { msgType: "chat.sticker", content: { catId: 50, id: 1111, type: 3 } },
      },
    ],
    sb3.hook.S.cur
  );
  sb3.hook.renderMsgs();
  await flushAsync();

  assert.ok(fetched3.some((u) => u.startsWith("/api/stickers/category/50")));
  assert.ok(fetched3.some((u) => u.startsWith("/api/stickers/detail/1111")));
  const spriteEl3 = sb3.getEl("msgs").querySelector('[data-msg-id="msg-1111-t3"] div.sticker-sprite');
  assert.ok(spriteEl3, "1111 (type 3) must upgrade static stub via /api/stickers/detail/1111 to <div class='sticker-sprite'>");
  assert.ok(spriteEl3.style.animation.includes("1600ms"));
  assert.ok(spriteEl3.style.animation.includes("steps(16, end)"));
});

test("3f. Built-in {catId:0, id:5, type:7} resolves locally without network fetch to mode='gif'", async () => {
  const { hook, getEl, stickerFetches } = createFullSandbox();
  const expectedGif = "https://stc-chat.zdn.vn/images/stickers/default/5.gif";

  const builtIn = hook.builtInStickerSpec("0", "5");
  assert.ok(builtIn);
  assert.equal(builtIn.mode, "gif");
  assert.equal(builtIn.url, expectedGif);

  const meta = hook.stickerMeta({
    kind: "sticker",
    raw: { msgType: "chat.sticker", content: { catId: 0, id: 5, type: 7 } },
  });
  assert.ok(meta);
  assert.equal(meta.mode, "gif");
  assert.equal(meta.url, expectedGif);

  const resolved = await hook.resolveStickerUrl(meta);
  assert.ok(resolved);
  assert.equal(resolved.mode, "gif");
  assert.equal(resolved.url, expectedGif);

  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "6115500000758", type: "user", name: "Peer" };
  hook.mergeMsgs(
    [
      {
        id: "msg-builtin-5",
        kind: "sticker",
        direction: "in",
        sender_id: "6115500000758",
        time: 1795753630,
        raw: { msgType: "chat.sticker", content: { catId: 0, id: 5, type: 7 } },
      },
    ],
    hook.S.cur
  );
  hook.renderMsgs();
  await flushAsync();

  assert.equal(stickerFetches.length, 0, "built-in sticker must NOT make any /api/stickers/* network fetch");
  const img = getEl("msgs").querySelector('[data-msg-id="msg-builtin-5"] img.sticker-img');
  assert.ok(img);
  assert.equal(img.getAttribute("data-sticker-mode"), "gif");
  assert.equal(img.getAttribute("src"), expectedGif);
});

// =============================================================================
// 4. Rust asset table & webui.rs contract
// =============================================================================

test("4. ZALO_PC_ASSETS paths are strictly sorted ascending, all include_bytes! targets exist on disk, and webui.rs calls super::zalo_pc_assets::lookup(path)", () => {
  const assetsSrc = fs.readFileSync(zaloPcAssetsRsPath, "utf8");
  const webuiSrc = fs.readFileSync(webuiRsPath, "utf8");

  const entryRe = /\("([^"]+)",\s*"([^"]+)",\s*include_bytes!\("([^"]+)"\)\)/g;
  const entries = [];
  let m;
  while ((m = entryRe.exec(assetsSrc)) !== null) {
    entries.push({ urlPath: m[1], mime: m[2], includeRel: m[3] });
  }

  assert.ok(entries.length >= 1380, `expected >= 1380 entries in ZALO_PC_ASSETS, got ${entries.length}`);

  const restDir = path.dirname(zaloPcAssetsRsPath);
  for (let i = 0; i < entries.length; i++) {
    if (i > 0) {
      assert.ok(
        entries[i - 1].urlPath < entries[i].urlPath,
        `ZALO_PC_ASSETS not strictly sorted ascending at index ${i}: ${entries[i - 1].urlPath} >= ${entries[i].urlPath}`
      );
    }
    const targetPath = path.resolve(restDir, entries[i].includeRel);
    assert.ok(fs.existsSync(targetPath), `include_bytes! target missing on disk: ${targetPath}`);
  }

  assert.match(
    webuiSrc,
    /super::zalo_pc_assets::lookup\(\s*path\s*\)/,
    "webui.rs must call super::zalo_pc_assets::lookup(path)"
  );
});
