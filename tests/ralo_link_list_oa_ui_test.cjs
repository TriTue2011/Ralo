"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const errorsJs = read("static/zalo/errors.js");
const appJs = read("static/zalo/app.js");
const appCss = read("static/zalo/app.css");

const MOBILE_STATUS = {
  session_mode: "mobile",
  uid: "100",
  login: true,
  sessions: {
    pc_web: { logged_in: false },
    phone: { logged_in: true, connected: true, uid: 100 },
  },
};

const flush = async (ticks = 12) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function createMobileAppVm(options = {}) {
  const byId = new Map();
  const railButtons = [];
  const fetchCalls = [];

  function matchesCompound(el, comp, scopeRoot = null) {
    if (!el || el.nodeType !== 1 || !comp) return false;
    if (comp === ":scope") return Boolean(scopeRoot && el === scopeRoot);
    let rest = comp;
    if (rest.startsWith(":scope")) {
      if (!scopeRoot || el !== scopeRoot) return false;
      rest = rest.slice(6);
      if (!rest) return true;
    }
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

  function matchesSelector(el, sel, scopeRoot = null) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    const groups = String(sel).split(",").map((s) => s.trim()).filter(Boolean);
    for (const grp of groups) {
      const tokens = grp.replace(/\s*>\s*/g, " > ").trim().split(/\s+/).filter(Boolean);
      if (!tokens.length) continue;
      if (!matchesCompound(el, tokens[tokens.length - 1], scopeRoot)) continue;
      let idx = tokens.length - 2;
      let cur = el;
      let ok = true;
      while (idx >= 0) {
        if (tokens[idx] === ">") {
          idx--;
          if (idx < 0) { ok = false; break; }
          cur = cur.parentElement;
          if (!cur || !matchesCompound(cur, tokens[idx], scopeRoot)) { ok = false; break; }
          idx--;
        } else {
          cur = cur.parentElement;
          while (cur && !matchesCompound(cur, tokens[idx], scopeRoot)) {
            cur = cur.parentElement;
          }
          if (!cur) { ok = false; break; }
          idx--;
        }
      }
      if (ok && idx < 0) return true;
    }
    return false;
  }

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const parent = depth < 2 ? makeEl("", "div", depth + 1) : null;
    const dataset = new Proxy({}, {
      get(_, prop) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        return Object.prototype.hasOwnProperty.call(attrs, attr) ? attrs[attr] : undefined;
      },
      set(_, prop, val) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        attrs[attr] = String(val);
        return true;
      },
    });
    const el = {
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "" },
      dataset,
      children,
      listeners,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      value: "",
      type: "",
      files: [],
      checked: false,
      disabled: false,
      parentElement: parent,
      parentNode: parent,
      get id() { return attrs.id || ""; },
      set id(v) {
        const s = String(v || "");
        if (s) { attrs.id = s; byId.set(s, el); }
        else { delete attrs.id; }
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
        forEach(fn) { classes.forEach((c) => fn(c)); },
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
        return children.map((c) => (c && c.textContent !== null && c.textContent !== undefined ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        if (v !== "" && v !== null && v !== undefined) {
          children.push({ nodeType: 3, textContent: String(v) });
        }
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; }
        if (k === "class") el.className = s;
        if (k === "value") el.value = s;
        if (k === "type") el.type = s;
        if (k === "checked") el.checked = true;
        if (k === "disabled") el.disabled = true;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "checked") el.checked = false;
        if (k === "disabled") el.disabled = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({
          target: el,
          currentTarget: el,
          preventDefault() {},
          stopPropagation() {},
        }, e);
        for (const fn of [...(listeners[ev.type] || [])]) fn.call(el, ev);
      },
      click() {
        el.dispatchEvent({ type: "click" });
      },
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
        if (newNode.parentNode === el) {
          const oldIdx = children.indexOf(newNode);
          if (oldIdx >= 0) children.splice(oldIdx, 1);
        }
        newNode.parentElement = el;
        newNode.parentNode = el;
        if (newNode.id) byId.set(newNode.id, newNode);
        if (!refNode) {
          children.push(newNode);
        } else {
          const idx = children.indexOf(refNode);
          if (idx >= 0) children.splice(idx, 0, newNode);
          else children.push(newNode);
        }
        return newNode;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) {
          children.splice(idx, 1);
          c.parentElement = null;
          c.parentNode = null;
        }
        return c;
      },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith(next) {
        if (next && next.id) byId.set(next.id, next);
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          if (next) {
            next.parentNode = p;
            next.parentElement = p;
            p.children[idx] = next;
          } else {
            p.children.splice(idx, 1);
          }
        }
      },
      after() {},
      remove() {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) p.children.splice(idx, 1);
        el.parentElement = null;
        el.parentNode = null;
      },
      focus() {},
      blur() {},
      setSelectionRange() {},
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel, null)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchesSelector(c, sel, el)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    for (const prop of ["src", "href", "target", "rel", "alt", "title"]) {
      Object.defineProperty(el, prop, {
        get() { return attrs[prop] || ""; },
        set(v) {
          if (v === null || v === undefined || v === false) delete attrs[prop];
          else attrs[prop] = String(v);
        },
        enumerable: true,
        configurable: true,
      });
    }
    if (id) {
      attrs.id = id;
      byId.set(id, el);
    }
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "dot-discover", "dot-notifications",
    "dot-timeline", "dot-timeline-bell", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "session-badges", "session-badge-pc", "session-badge-phone",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "btn-chat-search", "btn-auto-delete", "btn-ttl",
    "chat-search", "chat-search-in", "chat-search-count", "chat-search-prev", "chat-search-next", "chat-search-more", "chat-search-close",
    "chat-notice", "msgs-stage", "msgs", "scroll-down-badge", "btn-scroll-bottom", "selbar", "composer",
    "mentions", "replybar", "tray", "ttl-chip", "ttl-pop", "ttl-apply", "ttl-close", "tu-xoa-sau",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec", "btn-quickmsg",
    "btn-thread-svc", "btn-font", "btn-ai-assist", "btn-features", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-feed", "feed-sub", "feed-page", "pane-notifications", "notif-sub", "notif-page",
    "pane-discover", "discover-page", "pane-timeline", "timeline-sub", "timeline-page",
    "pane-cloud", "cloud-sub", "cloud-page", "empty-note",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const node = makeEl(id);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("toast").hidden = true;
  byId.get("dot-calls").hidden = true;
  byId.get("dot-notifications").hidden = true;
  byId.get("dot-discover").hidden = true;
  byId.get("callcard").hidden = true;
  byId.get("vidwin").hidden = true;
  byId.get("mentions").hidden = true;

  const railSpecs = [
    { tab: "chats", icon: "chat" },
    { tab: "contacts", icon: "contact" },
    { tab: "calls", icon: "phone" },
    { tab: "watch", icon: "eye" },
    { tab: "services", icon: "grid", ariaLabel: "Dịch vụ", title: "Dịch vụ" },
    { id: "btn-cog", icon: "cog" },
  ];
  const initialIcons = [];
  for (const spec of railSpecs) {
    const btn = spec.id ? byId.get(spec.id) : makeEl("", "button");
    btn.tagName = "BUTTON";
    btn.className = "rail-btn";
    if (spec.tab) btn.setAttribute("data-tab", spec.tab);
    if (spec.ariaLabel) btn.setAttribute("aria-label", spec.ariaLabel);
    if (spec.title) btn.setAttribute("title", spec.title);
    const ico = makeEl("", "span");
    ico.className = "rail-ico";
    const ph = makeEl("", "span");
    ph.setAttribute("data-i", spec.icon);
    ico.append(ph);
    btn.append(ico);
    byId.get("rail").append(btn);
    if (spec.tab) railButtons.push(btn);
    initialIcons.push(ph);
  }

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const settingsHeadName = makeEl("", "div");
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");

  function docQueryAll(sel) {
    if (sel === "[data-i]") return initialIcons;
    if (sel === ".rail-btn[data-tab]") return railButtons;
    const seen = new Set();
    const out = [];
    const visit = (n) => {
      if (!n || n.nodeType !== 1 || seen.has(n)) return;
      seen.add(n);
      if (matchesSelector(n, sel, null)) out.push(n);
      for (const c of n.children || []) visit(c);
    };
    visit(bodyEl);
    for (const n of byId.values()) visit(n);
    return out;
  }

  const safeSetTimeout = (fn, ms) => {
    const t = setTimeout(fn, ms);
    if (t && typeof t.unref === "function") t.unref();
    return t;
  };

  let hooks = null;
  const ctx = {
    window: null,
    self: null,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    localStorage: { getItem: () => null, setItem() {} },
    performance: { now: () => Date.now() },
    confirm: () => true,
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      const cleanUrl = urlStr.split("?")[0];
      const bodyStr = init && init.body != null ? String(init.body) : "";
      fetchCalls.push({ url: urlStr, cleanUrl, method: (init && init.method) || "GET", body: bodyStr });
      if (typeof options.fetchHandler === "function") {
        const custom = await options.fetchHandler(cleanUrl, init, urlStr, bodyStr);
        if (custom !== undefined) {
          return {
            ok: true,
            status: 200,
            headers: { get: () => "application/json" },
            json: async () => custom,
            text: async () => JSON.stringify(custom),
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
        json: async () => ({ ok: true, data: { ok: true } }),
        text: async () => '{"ok":true}',
      };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    CSS: { escape: (x) => String(x) },
    URL,
    setTimeout: safeSetTimeout,
    clearTimeout,
    setInterval: () => 1,
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: {
      documentElement: rootEl,
      body: bodyEl,
      activeElement: { tagName: "BODY" },
      title: "Ralo",
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      createDocumentFragment: () => makeEl("", "#fragment"),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return chatHead;
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return settingsHeadName;
        if (sel === "#pane-services .head-name") return byId.get("svc-title");
        return docQueryAll(sel)[0] || null;
      },
      querySelectorAll: docQueryAll,
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    console,
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsJs, ctx, { filename: "static/zalo/errors.js" });
  vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });

  hooks.S.uid = "100";
  hooks.S.status = JSON.parse(JSON.stringify(MOBILE_STATUS));

  return { hooks, byId, fetchCalls, makeEl };
}

function stripCssComments(src) {
  let out = "";
  let i = 0;
  let quote = null;
  while (i < src.length) {
    const ch = src[i];
    if (quote) {
      out += ch;
      if (ch === "\\" && i + 1 < src.length) {
        out += src[i + 1];
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i++;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      out += ch;
      i++;
      continue;
    }
    if (ch === "/" && src[i + 1] === "*") {
      out += "  ";
      i += 2;
      while (i < src.length && !(src[i] === "*" && src[i + 1] === "/")) {
        out += src[i] === "\n" ? "\n" : " ";
        i++;
      }
      if (i < src.length) {
        out += "  ";
        i += 2;
      }
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

function extractCssRules(cssText) {
  const clean = stripCssComments(cssText);
  const rules = [];
  function walk(text, atContext) {
    let i = 0;
    let buf = "";
    let quote = null;
    while (i < text.length) {
      const ch = text[i];
      if (quote) {
        buf += ch;
        if (ch === "\\" && i + 1 < text.length) {
          buf += text[i + 1];
          i += 2;
          continue;
        }
        if (ch === quote) quote = null;
        i++;
        continue;
      }
      if (ch === "'" || ch === '"') {
        quote = ch;
        buf += ch;
        i++;
        continue;
      }
      if (ch === "{") {
        const header = buf.replace(/\s+/g, " ").trim();
        buf = "";
        let depth = 1;
        let j = i + 1;
        let bQuote = null;
        while (j < text.length && depth > 0) {
          const c = text[j];
          if (bQuote) {
            if (c === "\\" && j + 1 < text.length) { j += 2; continue; }
            if (c === bQuote) bQuote = null;
            j++;
            continue;
          }
          if (c === "'" || c === '"') { bQuote = c; j++; continue; }
          if (c === "{") depth++;
          else if (c === "}") depth--;
          j++;
        }
        const body = text.slice(i + 1, j - 1);
        if (header.startsWith("@")) {
          walk(body, header);
        } else {
          rules.push({ selector: header, body, at: atContext });
        }
        i = j;
        continue;
      }
      buf += ch;
      i++;
    }
  }
  walk(clean, "");
  return rules;
}

function sampleLinkListMessage(overrides = {}) {
  return Object.assign({
    id: "ll-msg-1",
    sender_id: "376669503",
    sender_name: "",
    sender_avatar: "",
    time: 1700000400,
    kind: "link_list",
    text: "Tổng hợp tin tối 14/12",
    is_oa: true,
    items: [
      {
        role: "header",
        title: "Bản tin thời sự tối 14/12",
        description: "Điểm tin nhanh các sự kiện nổi bật trong ngày.",
        href: "https://zalo.me/v/video/123",
        thumb: "https://zchannel-photo-resize.zadn.vn/w480/hero.jpg",
      },
      {
        role: "child",
        title: "Tin phụ 1: Giao thông đô thị",
        href: "https://zalo.me/v/video/456",
        thumb: "https://zchannel-photo-resize.zadn.vn/w120/c1.jpg",
      },
      {
        role: "child",
        title: "Tin phụ 2: Thời tiết cuối tuần",
        href: "https://zalo.me/v/video/789",
      },
    ],
  }, overrides);
}

test("1. kind='link_list' (chat.list.action tu 376669503) render .link-list-card trong .bub.bub-link-list, fallback anh loi 2 buoc va ho tro convLastText/msgPreview/msgContentSig", () => {
  const { hooks, byId } = createMobileAppVm();
  const thread = { id: "376669503", type: "user", name: "", avatar: "", is_oa: true };
  const msg = sampleLinkListMessage();

  hooks.openThread(thread);
  hooks.S.msgs = [hooks.normMsg(msg, thread)];
  hooks.renderMsgs();

  const msgsEl = byId.get("msgs");
  const bub = msgsEl.querySelector(".bub.bub-link-list");
  assert.ok(bub, "Phai render .bub.bub-link-list");
  const card = bub.querySelector(".link-list-card");
  assert.ok(card, "Phai render .link-list-card ben trong .bub.bub-link-list");
  assert.equal(bub.textContent.includes("[Loại tin chưa hỗ trợ]"), false);

  const headerEl = card.querySelector(".ll-header");
  assert.ok(headerEl, "Phai co .ll-header");
  assert.equal(headerEl.tagName, "A");
  assert.equal(headerEl.getAttribute("href"), "https://zalo.me/v/video/123");
  assert.equal(headerEl.getAttribute("target"), "_blank");
  assert.equal(headerEl.getAttribute("rel"), "noopener noreferrer");

  const heroImg = headerEl.querySelector(".ll-hero-img");
  assert.ok(heroImg, "Header phai co .ll-hero-img");
  const heroSrc = heroImg.getAttribute("src") || "";
  assert.ok(heroSrc.includes("/api/feed/image?url="), "Anh header phai di qua proxy /api/feed/image?url=: " + heroSrc);
  assert.ok(heroSrc.includes(encodeURIComponent("zchannel-photo-resize.zadn.vn")), "Src proxy phai encode domain anh: " + heroSrc);
  assert.equal(headerEl.querySelector(".ll-title").textContent, "Bản tin thời sự tối 14/12");
  assert.equal(headerEl.querySelector(".ll-desc").textContent, "Điểm tin nhanh các sự kiện nổi bật trong ngày.");

  const childrenEls = card.querySelectorAll(".ll-child");
  assert.equal(childrenEls.length, 2);

  assert.equal(childrenEls[0].tagName, "A");
  assert.equal(childrenEls[0].getAttribute("href"), "https://zalo.me/v/video/456");
  assert.equal(childrenEls[0].querySelector(".ll-child-title").textContent, "Tin phụ 1: Giao thông đô thị");
  const childThumb = childrenEls[0].querySelector(".ll-child-thumb");
  assert.ok(childThumb, "Child co thumb phai render .ll-child-thumb");
  const childThumbSrc = childThumb.getAttribute("src") || "";
  assert.ok(childThumbSrc.includes("/api/feed/image?url="), "Thumb child phai proxy qua /api/feed/image?url=: " + childThumbSrc);
  assert.ok(childThumbSrc.includes(encodeURIComponent("zchannel-photo-resize.zadn.vn")), childThumbSrc);

  assert.equal(childrenEls[1].tagName, "A");
  assert.equal(childrenEls[1].getAttribute("href"), "https://zalo.me/v/video/789");
  assert.equal(childrenEls[1].querySelector(".ll-child-title").textContent, "Tin phụ 2: Thời tiết cuối tuần");
  assert.equal(childrenEls[1].querySelectorAll("img").length, 0, "Child khong co thumb khong duoc tao <img>");

  // Error lan 1 -> chuyen ve URL HTTPS truc tiep; error lan 2 -> xoa gon .ll-hero
  heroImg.dispatchEvent({ type: "error" });
  assert.equal(heroImg.getAttribute("src"), "https://zchannel-photo-resize.zadn.vn/w480/hero.jpg");
  assert.ok(card.querySelector(".ll-hero"), "Sau error lan 1 .ll-hero van con");

  heroImg.dispatchEvent({ type: "error" });
  assert.equal(card.querySelector(".ll-hero"), null, "Sau error lan 2 phai xoa gon .ll-hero");
  assert.equal(card.querySelector(".ll-hero-img"), null);

  // convLastText, msgPreview, touchConv, msgContentSig
  const conv = hooks.touchConv("user", "376669503", msg);
  assert.equal(conv.last_text, "Tổng hợp tin tối 14/12");
  assert.equal(hooks.msgPreview(msg), "Tổng hợp tin tối 14/12");

  const noTextMsg = sampleLinkListMessage({ text: "" });
  assert.equal(hooks.touchConv("user", "376669503", noTextMsg).last_text, "Bản tin thời sự tối 14/12");
  assert.equal(hooks.msgPreview(noTextMsg), "Bản tin thời sự tối 14/12");

  const sig1 = hooks.msgContentSig(msg, true);
  const sig2 = hooks.msgContentSig(sampleLinkListMessage({
    items: [
      { ...msg.items[0], title: "Tiêu đề mới" },
      ...msg.items.slice(1),
    ],
  }), true);
  assert.notEqual(sig1, sig2);
});

test("2. Bao mat safeUrl / safeLinkListHref loc javascript:, data:, vbscript:, va /api/secret khi render link_list", () => {
  const { hooks } = createMobileAppVm();
  const unsafeUrls = [
    "javascript:alert(1)",
    "data:text/html,<script>",
    "vbscript:foo",
    "/api/secret",
  ];

  for (const u of unsafeUrls) {
    assert.equal(hooks.safeLinkListHref(u), "", "safeLinkListHref phai loai bo " + u);
  }
  assert.equal(hooks.safeUrl("javascript:alert(1)"), "");
  assert.equal(hooks.safeUrl("data:text/html,<script>"), "");
  assert.equal(hooks.safeUrl("vbscript:foo"), "");

  for (const bad of unsafeUrls) {
    const unsafeMsg = sampleLinkListMessage({
      items: [
        {
          role: "header",
          title: "Bài header <script>alert(1)</script>",
          description: "Mô tả an toàn",
          href: bad,
          thumb: bad,
        },
        {
          role: "child",
          title: "Bài con unsafe",
          href: bad,
          thumb: bad,
        },
      ],
    });

    const card = hooks.bubbleBody(unsafeMsg);
    assert.ok(card.classList.contains("link-list-card"));
    assert.equal(card.querySelectorAll("a").length, 0, "Khong duoc tao <a> cho href khong an toan: " + bad);
    assert.equal(card.querySelectorAll("img").length, 0, "Khong duoc tao <img> cho thumb khong an toan: " + bad);
    assert.equal(card.querySelectorAll("script").length, 0);

    const headerEl = card.querySelector(".ll-header");
    const childEl = card.querySelector(".ll-child");
    assert.equal(headerEl.tagName, "DIV");
    assert.equal(headerEl.getAttribute("href"), null);
    assert.equal(childEl.tagName, "DIV");
    assert.equal(childEl.getAttribute("href"), null);
  }
});

test("3A. OA 376669503 chua co ten/avatar hien .av.av-oa 'OA' + .vbadge, nhan 'Tài khoản OA · 376669503' va xep hang /api/contacts/profiles", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/contacts/profiles") {
        return { rows: [], retry_after_seconds: 0 };
      }
      return undefined;
    },
  });
  const { hooks, byId, fetchCalls } = vmEnv;

  const oaId = "376669503";
  hooks.S.conv["user|" + oaId] = {
    thread_type: "user",
    thread_id: oaId,
    count: 1,
    incoming_count: 1,
    unread: 1,
    name: "",
    avatar: "",
    is_oa: true,
    last_text: "Tổng hợp tin tối 14/12",
    last_ts: 1700000500,
  };
  const oaThread = { id: oaId, type: "user", name: "", avatar: "", is_oa: true };
  const oaMsg = sampleLinkListMessage();

  hooks.openThread(oaThread);
  hooks.S.msgs = [hooks.normMsg(oaMsg, oaThread)];
  hooks.renderMsgs();

  const listEl = byId.get("list");
  const convRowName = listEl.querySelector(".row-name");
  assert.ok(convRowName);
  assert.equal(convRowName.textContent, "Tài khoản OA · 376669503");
  assert.equal(byId.get("chat-name").textContent, "Tài khoản OA · 376669503");

  const msgsEl = byId.get("msgs");
  const whoEl = msgsEl.querySelector(".who");
  assert.ok(whoEl, "Phai render .who cho OA chua ro ten");
  assert.equal(whoEl.textContent, "Tài khoản OA · 376669503");

  for (const avEl of [
    msgsEl.querySelector(".msg.in > .av"),
    byId.get("chat-av"),
    listEl.querySelector(".av"),
  ]) {
    assert.ok(avEl, "Phai co avatar");
    assert.equal(avEl.classList.contains("av-oa"), true, "Avatar OA chua co anh phai mang class .av-oa");
    assert.equal(avEl.textContent, "OA");
    assert.equal(avEl.textContent.includes("?"), false, "Khong bao gio fallback ve '?'");
    assert.ok(avEl.querySelector(".vbadge"), "OA avatar phai co .vbadge");
  }

  await hooks.drainProfiles();
  await flush();

  const profileCall = fetchCalls.find((c) => c.cleanUrl === "/api/contacts/profiles" && c.method === "POST");
  assert.ok(profileCall, "Phai xep hang POST /api/contacts/profiles khi mo thread/render tin OA");
  const payload = JSON.parse(profileCall.body || "{}");
  assert.ok(Array.isArray(payload.ids) && payload.ids.includes(oaId), "Payload /api/contacts/profiles phai chua '376669503'");
});

test("3B. drainProfiles() giai quyet OA 376669503 thanh 'Báo Thanh Niên', cap nhat list/#chat-name/bubble avatar va fallback anh loi ve 'BN'", async () => {
  const oaAvatarUrl = "https://s120-ava-talk.zadn.vn/oa.jpg";
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/contacts/profiles") {
        return {
          rows: [
            {
              id: "376669503",
              name: "Báo Thanh Niên",
              avatar: oaAvatarUrl,
              is_oa: true,
              verified: true,
            },
          ],
          retry_after_seconds: 0,
        };
      }
      return undefined;
    },
  });
  const { hooks, byId, fetchCalls } = vmEnv;

  const oaId = "376669503";
  hooks.S.conv["user|" + oaId] = {
    thread_type: "user",
    thread_id: oaId,
    count: 1,
    incoming_count: 1,
    unread: 1,
    name: "",
    avatar: "",
    is_oa: true,
    last_text: "Tổng hợp tin tối 14/12",
    last_ts: 1700000500,
  };
  const oaThread = { id: oaId, type: "user", name: "", avatar: "", is_oa: true };
  hooks.openThread(oaThread);
  hooks.S.msgs = [hooks.normMsg(sampleLinkListMessage(), oaThread)];
  hooks.renderMsgs();

  assert.equal(byId.get("chat-name").textContent, "Tài khoản OA · 376669503");

  await hooks.drainProfiles();
  await flush();

  const profileCall = fetchCalls.find((c) => c.cleanUrl === "/api/contacts/profiles" && c.method === "POST");
  assert.ok(profileCall);
  assert.deepEqual(JSON.parse(profileCall.body).ids, [oaId]);

  assert.equal(byId.get("chat-name").textContent, "Báo Thanh Niên");
  assert.equal(byId.get("list").querySelector(".row-name").textContent, "Báo Thanh Niên");

  const msgsEl = byId.get("msgs");
  const msgAv = msgsEl.querySelector(".msg.in > .av");
  assert.ok(msgAv);
  const avImg = msgAv.querySelector("img");
  assert.ok(avImg, "Bubble avatar phai cap nhat sang <img> sau drainProfiles()");
  assert.equal(avImg.getAttribute("src"), oaAvatarUrl);
  assert.ok(msgAv.querySelector(".vbadge"), "Bubble avatar van phai giu .vbadge");

  // Neu anh dai dien bi loi -> fallback ve 'BN', khong bao gio '?'
  avImg.dispatchEvent({ type: "error" });
  assert.equal(msgAv.querySelectorAll("img").length, 0);
  assert.equal(msgAv.textContent, "BN");
  assert.equal(msgAv.textContent.includes("?"), false);
  assert.ok(msgAv.querySelector(".vbadge"));
});

test("4. Kiem tra tinh CSS cho khung 348px / 18.8px va tuong thich Safari 15", () => {
  const rules = extractCssRules(appCss);

  const requiredSelectors = [
    ".bub.bub-link-list",
    ".link-list-card",
    ".ll-header",
    ".ll-hero-img",
    ".ll-child",
    ".ll-child-title",
    ".ll-child-thumb",
    ".av.av-oa",
  ];
  for (const req of requiredSelectors) {
    const matched = rules.some((r) =>
      r.selector.split(",").map((s) => s.trim()).includes(req)
    );
    assert.ok(matched, "app.css phai dinh nghia rule cho " + req);
  }

  // .bub co max-width: 100% va min-width: 0
  const bubBodies = rules
    .filter((r) => r.selector.split(",").map((s) => s.trim()).includes(".bub"))
    .map((r) => r.body)
    .join(";");
  assert.match(bubBodies, /max-width\s*:\s*100%/i, ".bub phai co max-width: 100%");
  assert.match(bubBodies, /min-width\s*:\s*0\b/i, ".bub phai co min-width: 0");

  // .ll-title, .ll-desc, .ll-child-title co overflow-wrap: break-word + overflow-wrap: anywhere va word-break: normal (khong break-all)
  for (const cls of [".ll-title", ".ll-desc", ".ll-child-title"]) {
    const body = rules
      .filter((r) => r.selector.split(",").map((s) => s.trim()).includes(cls))
      .map((r) => r.body)
      .join(";");
    assert.match(body, /overflow-wrap\s*:\s*break-word/i, cls + " phai co overflow-wrap: break-word");
    assert.match(body, /overflow-wrap\s*:\s*anywhere/i, cls + " phai co overflow-wrap: anywhere");
    assert.match(body, /word-break\s*:\s*normal/i, cls + " phai co word-break: normal");
    assert.doesNotMatch(body, /word-break\s*:\s*break-all/i, cls + " khong duoc dung word-break: break-all");
  }

  // Khong rule moi nao cua .ll-* / .link-list-card / .bub-link-list dung :has( hoac gop dau phay voi :focus-visible
  const linkListRules = rules.filter((r) =>
    /\.ll-|\.link-list-card|\.bub-link-list/.test(r.selector)
  );
  assert.ok(linkListRules.length > 0);
  for (const r of linkListRules) {
    assert.equal(/:has\s*\(/i.test(r.selector), false, "Khong duoc dung :has() trong rule Safari 15: " + r.selector);
    const hasCommaFocusVisible = r.selector.includes(",") && /:focus-visible\b/i.test(r.selector);
    assert.equal(hasCommaFocusVisible, false, "Khong duoc gop dau phay voi :focus-visible: " + r.selector);
  }
});

test("5. Issue 1: 'Official Account' va 'Tài khoản OA' trong /api/contacts la placeholder, khong chan S.people hay oaFallbackName", async () => {
  const oaId = "376669503";
  for (const placeholderName of ["Tài khoản OA", "Official Account"]) {
    const vmEnv = createMobileAppVm({
      fetchHandler: async (cleanUrl) => {
        if (cleanUrl === "/api/contacts") {
          return {
            friends: {
              rows: [
                {
                  id: oaId,
                  name: placeholderName,
                  avatar: "",
                  is_oa: true,
                  account_kind: "oa",
                  verified: true,
                },
              ],
            },
            groups: { rows: [] },
          };
        }
        if (cleanUrl === "/api/contacts/profiles") {
          return { rows: [], retry_after_seconds: 0 };
        }
        return undefined;
      },
    });
    const { hooks, byId } = vmEnv;

    hooks.S.conv["user|" + oaId] = {
      thread_type: "user",
      thread_id: oaId,
      count: 1,
      incoming_count: 1,
      unread: 1,
      name: "",
      avatar: "",
      is_oa: true,
      account_kind: "oa",
      verified: true,
      last_text: "Tổng hợp tin tối 14/12",
      last_ts: 1700000500,
    };

    await hooks.loadContacts();
    hooks.openThread({ id: oaId, type: "user", name: "", avatar: "", is_oa: true });
    hooks.renderList();

    const rowNameBefore = byId.get("list").querySelector(".row-name");
    assert.ok(rowNameBefore, "Phai render .row-name cho conv OA (" + placeholderName + ")");
    assert.equal(rowNameBefore.textContent, "Tài khoản OA · 376669503");
    assert.notEqual(rowNameBefore.textContent, "Official Account");
    assert.equal(byId.get("chat-name").textContent, "Tài khoản OA · 376669503");

    hooks.S.people.set(oaId, {
      id: oaId,
      name: "Báo Thanh Niên",
      avatar: "https://s120-ava-talk.zadn.vn/oa.jpg",
      is_oa: true,
    });
    await hooks.loadContacts();
    hooks.refreshPeople();

    assert.equal(byId.get("list").querySelector(".row-name").textContent, "Báo Thanh Niên");
    assert.equal(byId.get("chat-name").textContent, "Báo Thanh Niên");
  }
});

test("6. Issue 2: Tin nhan SSE dau tien cua OA la (chua co trong S.conv/S.friends/S.people) gan is_oa/account_kind/verified, xoa stranger, va khong lay is_oa sang thread group", () => {
  const { hooks, byId } = createMobileAppVm();
  const oaId = "376669503";

  hooks.S.conv = {};
  hooks.S.friends = [];
  hooks.S.people.clear();

  hooks.onMessageEvent({
    thread_type: "user",
    thread_id: oaId,
    stranger: true,
    msg: sampleLinkListMessage({
      account_kind: "oa",
      is_oa: true,
      verified: true,
    }),
  });

  const conv = hooks.S.conv["user|" + oaId];
  assert.ok(conv, "Phai tao conv user|376669503 trong S.conv");
  assert.equal(conv.is_oa, true);
  assert.equal(conv.account_kind, "oa");
  assert.equal(conv.verified, true);
  assert.equal(conv.stranger, false);

  const listEl = byId.get("list");
  const rowName = listEl.querySelector(".row-name");
  assert.ok(rowName, "Phai render .row-name trong danh sach hoi thoai");
  assert.equal(rowName.textContent, "Tài khoản OA · 376669503");
  assert.notEqual(rowName.textContent, "Người dùng Ralo");

  const listAv = listEl.querySelector(".av");
  assert.ok(listAv, "Phai render avatar trong danh sach");
  assert.equal(listAv.classList.contains("av-oa"), true);
  assert.equal(listAv.textContent, "OA");
  assert.equal(listAv.textContent.includes("?"), false);
  assert.ok(listAv.querySelector(".vbadge"), "Avatar OA trong list phai co .vbadge");

  // Khong lay OA metadata sang hoi thoai group khi co tin nhan OA trong group
  const groupId = "999888777";
  hooks.onMessageEvent({
    thread_type: "group",
    thread_id: groupId,
    msg: sampleLinkListMessage({
      sender_id: oaId,
      sender_name: "Báo Thanh Niên",
      account_kind: "oa",
      is_oa: true,
      verified: true,
    }),
  });

  const groupConv = hooks.S.conv["group|" + groupId];
  assert.ok(groupConv, "Phai tao conv group|999888777 trong S.conv");
  assert.equal(Boolean(groupConv.is_oa), false);
  assert.equal(groupConv.account_kind, undefined);
  assert.equal(Boolean(groupConv.verified), false);
});
