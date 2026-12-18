"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const errorsJs = read("static/zalo/errors.js");
const sseJs = read("static/zalo/sse.js");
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

const flush = async (ticks = 14) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function createMobileAppVm(options = {}) {
  const byId = new Map();
  const railButtons = [];
  const fetchCalls = [];
  const eventSources = [];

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

  function matchesSelector(el, sel, scopeRoot) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    const groups = String(sel).split(",").map((s) => s.trim()).filter(Boolean);
    for (const grp of groups) {
      if (grp.startsWith(":scope >")) {
        const target = grp.slice(":scope >".length).trim();
        if (scopeRoot && el.parentElement === scopeRoot && matchesCompound(el, target)) return true;
        continue;
      }
      const parts = grp.replace(/:scope\s*/g, "").split(/\s+/).filter(Boolean);
      if (!parts.length) continue;
      if (!matchesCompound(el, parts[parts.length - 1])) continue;
      let idx = parts.length - 2;
      let cur = el.parentElement;
      while (idx >= 0 && cur) {
        if (matchesCompound(cur, parts[idx])) idx--;
        cur = cur.parentElement;
      }
      if (idx < 0) return true;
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
      id: id || "",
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
      focusedCount: 0,
      scrollIntoViewCalls: [],
      parentElement: parent,
      parentNode: parent,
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
        children.push({ nodeType: 3, textContent: String(v) });
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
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
        for (const fn of listeners[ev.type] || []) fn.call(el, ev);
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
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          next.parentNode = p;
          next.parentElement = p;
          p.children[idx] = next;
        }
      },
      after() {},
      remove() {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) p.children.splice(idx, 1);
      },
      focus() { el.focusedCount += 1; },
      blur() {},
      scrollIntoView(arg) { el.scrollIntoViewCalls.push(arg); },
      setSelectionRange() {},
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel, el)) return cur;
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
    if (id) attrs.id = id;
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "dot-discover", "dot-notifications", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers", "mentions",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-feed", "feed-sub", "feed-page", "pane-notifications", "notif-sub", "notif-page",
    "pane-discover", "discover-page", "pane-timeline", "timeline-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const node = makeEl(id);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("msg-in").setAttribute("data-placeholder", options.msgPlaceholder || "Nhập tin nhắn…");
  byId.get("toast").hidden = true;
  byId.get("dot-calls").hidden = true;
  byId.get("dot-notifications").hidden = true;
  byId.get("dot-discover").hidden = true;
  byId.get("callcard").hidden = true;
  byId.get("vidwin").hidden = true;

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
      if (matchesSelector(n, sel, bodyEl)) out.push(n);
      for (const c of n.children || []) visit(c);
    };
    visit(bodyEl);
    for (const n of byId.values()) visit(n);
    return out;
  }

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.closed = false;
      this.readyState = 1;
      eventSources.push(this);
    }
    addEventListener(name, fn) { this.listeners[name] = fn; }
    emit(name, data) {
      const payload = typeof data === "string" ? data : JSON.stringify(data);
      if (this.listeners[name]) this.listeners[name]({ data: payload });
    }
    open() { if (this.onopen) this.onopen(); }
    close() { this.closed = true; this.readyState = 2; }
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
    EventSource: FakeEventSource,
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      const cleanUrl = urlStr.split("?")[0];
      let body = null;
      if (init && typeof init.body === "string") {
        try { body = JSON.parse(init.body); } catch (e) { body = init.body; }
      }
      fetchCalls.push({ url: urlStr, cleanUrl, method: (init && init.method) || "GET", body });
      if (typeof options.fetchHandler === "function") {
        const custom = await options.fetchHandler(cleanUrl, init, urlStr);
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
      hidden: false,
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
  vm.runInContext(sseJs, ctx, { filename: "static/zalo/sse.js" });
  vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });

  hooks.S.uid = "100";
  hooks.S.status = JSON.parse(JSON.stringify(MOBILE_STATUS));

  return { hooks, byId, rootEl, fetchCalls, eventSources, makeEl };
}

test("1. Tin group.add.admin đã chuẩn hoá dựng .sysmsg giữa màn, icon .is-key, chữ <strong>Bot Thử</strong>, không bong bóng/fallback lỗi", () => {
  const { hooks, byId } = createMobileAppVm();
  const group = { id: "901", type: "group", name: "Nhóm Thử Nghiệm" };
  hooks.S.cur = group;
  hooks.S.msgs = [
    hooks.normMsg({
      id: "sys-admin-1",
      sender_id: "100",
      time: 1700000100,
      kind: "system",
      text: "Bot Thử đã trở thành phó nhóm",
      system_event: {
        kind: "group.add.admin",
        icon: "key",
        highlights: [{ text: "Bot Thử", bold: true }],
      },
    }, group),
  ];

  hooks.renderMsgs();
  const msgsEl = byId.get("msgs");
  const sysNodes = msgsEl.querySelectorAll(".sysmsg");
  assert.equal(sysNodes.length, 1);
  assert.equal(msgsEl.querySelectorAll(".msg.in").length, 0);

  const sysEl = sysNodes[0];
  const ico = sysEl.querySelector(".sysico");
  assert.ok(ico, "phải có .sysico");
  assert.equal(ico.classList.contains("is-key"), true);
  assert.equal(ico.querySelector("svg").getAttribute("data-i"), "key");

  const strongs = sysEl.querySelectorAll("strong");
  assert.equal(strongs.length, 1);
  assert.equal(strongs[0].textContent, "Bot Thử");

  assert.equal(sysEl.textContent.includes("?"), false);
  assert.equal(sysEl.textContent.includes("Người dùng Ralo"), false);
  assert.equal(sysEl.textContent.includes("[Loại tin chưa hỗ trợ"), false);

  // Kiểm tra XSS: highlight chứa thẻ HTML chỉ tạo text thuần, không tạo node HTML
  const xssNodes = hooks.renderSysTextNodes("Bạn đã thêm <img onerror=1> làm phó nhóm", [
    { text: "<img onerror=1>", bold: true },
  ]);
  assert.equal(xssNodes.length, 3);
  assert.equal(xssNodes[1].tagName, "STRONG");
  assert.equal(xssNodes[1].textContent, "<img onerror=1>");
  assert.equal(xssNodes[1].querySelectorAll("img").length, 0);
});

test("2. Tin đặt tự xoá dựng .syswrap với .sys-divider trước .sysmsg, nút .sysact 'Thay đổi' mở trang con tự xoá và focus #info-zalo-ttl", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_auto_delete_chat") {
        return { data: { group: { "901": 604800000 } } };
      }
      return undefined;
    },
  });
  const { hooks, byId, rootEl } = vmEnv;
  const group = { id: "901", type: "group", name: "Nhóm Tự Xoá" };
  hooks.S.cur = group;
  hooks.S.tab = "chats";
  hooks.S.msgs = [
    hooks.normMsg({
      id: "sys-ttl-1",
      time: 1700000200,
      kind: "system",
      text: "Bạn đã cài đặt tự động xóa tin nhắn sau 7 ngày",
      system_event: {
        kind: "auto_delete.set",
        icon: "timer",
        section_header: "TIN NHẮN TỰ XÓA",
        section_pos: "above",
        action: { type: "open_ttl_settings", label: "Thay đổi" },
        highlights: [
          { text: "Bạn", bold: true },
          { text: "7 ngày", bold: true },
        ],
      },
    }, group),
  ];

  hooks.renderMsgs();
  const msgsEl = byId.get("msgs");
  const wraps = msgsEl.querySelectorAll(".syswrap");
  assert.equal(wraps.length, 1);

  const wrap = wraps[0];
  assert.equal(wrap.getAttribute("data-dom-key"), "sys:sys-ttl-1");
  assert.equal(wrap.getAttribute("data-msg-id"), "sys-ttl-1");
  assert.ok(wrap.getAttribute("data-msg-sig"));
  assert.equal(wrap.children.length, 2);
  assert.equal(wrap.children[0].classList.contains("sys-divider"), true);
  assert.equal(wrap.children[1].classList.contains("sysmsg"), true);
  assert.equal(wrap.querySelector(".sys-divider-label").textContent, "TIN NHẮN TỰ XÓA");

  const ico = wrap.querySelector(".sysico");
  assert.ok(ico);
  assert.equal(ico.classList.contains("is-timer"), true);
  assert.equal(ico.querySelector("svg").getAttribute("data-i"), "timer");

  const strongTexts = wrap.querySelectorAll("strong").map((n) => n.textContent);
  assert.deepEqual(strongTexts, ["Bạn", "7 ngày"]);

  const actBtn = wrap.querySelector(".sysact");
  assert.ok(actBtn, "phải có nút .sysact");
  assert.equal(actBtn.textContent, "Thay đổi");

  // Lối tắt mở trang con tự xoá bên phải và focus ô thời gian.
  actBtn.click();
  assert.equal(hooks.S.info, true);
  assert.equal(hooks.S.infoSub, "server_ttl");
  assert.equal(byId.get("app").dataset.info, "on");
  await flush(20);
  const ttlSel = byId.get("info-zalo-ttl");
  assert.ok(ttlSel, "phải mount #info-zalo-ttl");
  assert.equal(ttlSel.value, "7");
  assert.ok(ttlSel.focusedCount >= 1);
  assert.ok(ttlSel.scrollIntoViewCalls.length >= 1);

  // Kiểm tra cập nhật tăng dần khi đổi section_pos sang 'below'
  hooks.S.msgs[0].system_event.section_pos = "below";
  hooks.syncMsgsIncremental();
  const updatedWrap = msgsEl.querySelectorAll(".syswrap")[0];
  assert.equal(updatedWrap.children[0].classList.contains("sysmsg"), true);
  assert.equal(updatedWrap.children[1].classList.contains("sys-divider"), true);

  // Kiểm tra trên khổ điện thoại (bp = phone): mở S.infoPage = true
  hooks.S.info = false;
  hooks.S.infoPage = false;
  rootEl.dataset.bp = "phone";
  actBtn.click();
  assert.equal(hooks.S.infoPage, true);
  assert.equal(byId.get("app").dataset.info, "page");
});

test("3. Tin kind='system' có ttl=604800000: KHÔNG vẽ .msg-ttl, ẩn tin thường quá hạn nhưng giữ thông báo đặt/tắt tự xoá", () => {
  const { hooks, byId } = createMobileAppVm();
  const group = { id: "901", type: "group", name: "Nhóm TTL" };
  hooks.S.cur = group;
  const nowSec = Math.floor(Date.now() / 1000);
  const freshTs = nowSec - 3600;
  const veryOldTs = nowSec - 30 * 86400;

  // 1) Tin hệ thống còn hạn (now - 3600, ttl: 604800000): isZaloTtlExpired === false,
  //    vẫn hiển thị nhưng KHÔNG vẽ .msg-ttl (APK ChatRow.java:3406, ry3.java:9148-9150 i4()).
  const freshSysMsg = hooks.normMsg({
    id: "sys-fresh-ttl",
    time: freshTs,
    kind: "system",
    ttl: 604800000,
    text: "Alice đã đổi tên nhóm",
    system_event: { icon: "info" },
  }, group);

  // 2) Tin hệ thống thường đã quá hạn (now - 30d, ttl: 604800000, ví dụ sự kiện nhóm/đổi chủ đề):
  //    isZaloTtlExpired === true, bị ẩn khi showExpired tắt (APK pzk.java:168, ry3.java:8793-8795, be7.java:116-230).
  const oldRegularSysMsg = hooks.normMsg({
    id: "sys-old-regular-ttl",
    time: veryOldTs,
    kind: "system",
    ttl: 604800000,
    text: "Bob đã đổi chủ đề nhóm",
    system_event: { icon: "info" },
  }, group);

  // 3) Thông báo đặt/tắt tự xoá cũ (now - 30d, ttl: 604800000, có system_event.ttl_ms + open_ttl_settings):
  //    isZaloTtlExpired === false, KHÔNG bị ẩn và KHÔNG vẽ .msg-ttl (APK g8n.java:158-179, ny3.java:32).
  const oldTtlNoticeMsg = hooks.normMsg({
    id: "sys-old-ad-notice",
    time: veryOldTs,
    kind: "system",
    ttl: 604800000,
    text: "Alice đã đặt thời gian tự xoá tin nhắn là 7 ngày",
    system_event: {
      icon: "timer",
      ttl_ms: 604800000,
      action: { type: "open_ttl_settings", label: "Cài đặt" },
    },
  }, group);

  hooks.S.msgs = [oldRegularSysMsg, oldTtlNoticeMsg, freshSysMsg];

  assert.equal(hooks.isZaloTtlExpired(freshSysMsg, nowSec), false);
  assert.equal(hooks.resolveMsgExpiry(freshSysMsg), null);
  assert.equal(hooks.isZaloTtlExpired(oldRegularSysMsg, nowSec), true);
  assert.equal(hooks.resolveMsgExpiry(oldRegularSysMsg), null);
  assert.equal(hooks.isZaloTtlExpired(oldTtlNoticeMsg, nowSec), false);
  assert.equal(hooks.resolveMsgExpiry(oldTtlNoticeMsg), null);

  const items = hooks.collectMsgRenderItems().filter((it) => it.kind === "sys");
  assert.equal(items.length, 2);
  assert.deepEqual(Array.from(items, (it) => it.m._id), ["sys-old-ad-notice", "sys-fresh-ttl"]);

  hooks.renderMsgs();
  const msgsEl = byId.get("msgs");
  const sysNodes = msgsEl.querySelectorAll(".sysmsg");
  assert.equal(sysNodes.length, 2);
  assert.equal(msgsEl.querySelectorAll(".msg-ttl").length, 0);
  const renderedText = sysNodes.map((n) => n.textContent).join("\n");
  assert.equal(renderedText.includes("Bob đã đổi chủ đề nhóm"), false);
  assert.equal(renderedText.includes("Alice đã đặt thời gian tự xoá tin nhắn là 7 ngày"), true);
  assert.equal(renderedText.includes("Alice đã đổi tên nhóm"), true);
  assert.equal(sysNodes[1].textContent.includes("6 ngày"), false);
  assert.equal(sysNodes[1].textContent.includes("7 ngày"), false);
});

test("4. refreshPeople() trong nhóm giữ nguyên 'Thành viên nhóm' ở .who, không ghi đè thành 'Người dùng Ralo'", () => {
  const { hooks, byId } = createMobileAppVm();
  const group = { id: "901", type: "group", name: "Nhóm Ẩn Tên" };
  hooks.S.cur = group;
  hooks.S.msgs = [
    hooks.normMsg({
      id: "m-in-1",
      sender_id: "888888",
      sender_name: "",
      time: 1700000300,
      kind: "text",
      text: "Chào cả nhóm",
    }, group),
  ];

  hooks.renderMsgs();
  const msgsEl = byId.get("msgs");
  const whoBefore = msgsEl.querySelector(".msg.in .who");
  assert.ok(whoBefore);
  assert.equal(whoBefore.textContent, "Thành viên nhóm");

  hooks.refreshPeople();
  const whoAfter = msgsEl.querySelector(".msg.in .who");
  assert.equal(whoAfter.textContent, "Thành viên nhóm");
  assert.notEqual(whoAfter.textContent, "Người dùng Ralo");
});

test("5. parseAutoDeleteTtlForRow() đọc cả ĐT lẫn PC, zaloAutoDeleteRow & SSE auto_delete_ttl đồng bộ S.conv, S.cur, select và placeholder", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_auto_delete_chat") {
        return { data: { group: { "901": 86400000 }, oneone: { "202": 604800000 } } };
      }
      if (cleanUrl === "/api/svc/update_auto_delete_chat") {
        return { ok: true };
      }
      return undefined;
    },
  });
  const { hooks, byId, eventSources } = vmEnv;

  const grpRow = { id: "901", type: "group", name: "Nhóm 901" };
  const dmRow = { id: "202", type: "user", name: "Bạn 202" };

  // Định dạng ĐT: data.group[id] / data.oneone[id] / top-level / object {ttl}
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: { "901": 86400000 } } }, grpRow, "group"), 86400000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { oneone: { "202": 604800000 } } }, dmRow, "user"), 604800000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ group: { "901": { ttl: 1209600000 } } }, grpRow, "group"), 1209600000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ oneone: { "202": 0 } }, dmRow, "user"), 0);

  // Định dạng PC: data.convers / convers / data array
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { convers: [{ destId: "901", ttl: 604800000 }] } }, grpRow, "group"), 604800000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ convers: [{ thread_id: "202", ttl: 86400000 }] }, dmRow, "user"), 86400000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: [{ id: "202", ttl: 1209600000 }] }, dmRow, "user"), 1209600000);

  // Định dạng ID nhóm PC 64-bit, tiền tố 'g', row.mobile_id và fallback res.data.data
  const pcGrpRow = { id: "8156436988918976359", mobile_id: "901", type: "group", name: "Nhóm PC 64-bit" };
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: { "8156436988918976359": 86400000 } } }, pcGrpRow, "group"), 86400000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: { "g8156436988918976359": 604800000 } } }, pcGrpRow, "group"), 604800000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: { "901": 1209600000 } } }, pcGrpRow, "group"), 1209600000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: { "g901": 86400000 } } }, pcGrpRow, "group"), 86400000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { data: { group: { "901": 604800000 } } } }, pcGrpRow, "group"), 604800000);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { data: { convers: [{ destId: "g901", ttl: 1209600000 }] } } }, pcGrpRow, "group"), 1209600000);
  const gPrefixedRow = { id: "g8156436988918976359", type: "group", name: "Nhóm g-prefix" };
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: { "8156436988918976359": 86400000 } } }, gPrefixedRow, "group"), 86400000);

  // Mở hội thoại & bảng thông tin, kiểm tra đổi #info-zalo-ttl cập nhật S.conv, S.cur và placeholder
  hooks.S.conv["group|901"] = { thread_type: "group", thread_id: "901", name: "Nhóm 901" };
  hooks.S.cur = grpRow;
  hooks.S.tab = "chats";
  hooks.S.info = true;
  hooks.syncInfo();
  await flush(20);

  byId.get("info-server-ttl").click();
  const ttlSel = byId.get("info-zalo-ttl");
  const msgIn = byId.get("msg-in");
  assert.ok(ttlSel);
  assert.equal(ttlSel.value, "1");
  assert.equal(msgIn.getAttribute("data-placeholder"), "Tin nhắn tự xóa");

  ttlSel.value = "14";
  await ttlSel.dispatchEvent({ type: "change" });
  await flush(15);
  assert.equal(grpRow.auto_delete_ttl, 14 * 86400000);
  assert.equal(hooks.S.conv["group|901"].auto_delete_ttl, 14 * 86400000);
  assert.equal(hooks.S.cur.auto_delete_ttl, 14 * 86400000);
  assert.equal(msgIn.getAttribute("data-placeholder"), "Tin nhắn tự xóa");

  // SSE auto_delete_ttl tắt tự xoá -> cập nhật S.conv, S.cur, select -> "0", placeholder -> mặc định
  hooks.connectSse();
  assert.equal(eventSources.length, 1);
  eventSources[0].emit("auto_delete_ttl", {
    thread_type: "group",
    thread_id: "901",
    ttl: 0,
  });
  assert.equal(hooks.S.conv["group|901"].auto_delete_ttl, 0);
  assert.equal(hooks.S.cur.auto_delete_ttl, 0);
  assert.equal(ttlSel.value, "0");
  assert.equal(msgIn.getAttribute("data-placeholder"), "Nhập tin nhắn…");

  // SSE cập nhật cả hàng tóm tắt và giá trị đang nằm trong trang con đã đóng.
  byId.get("info").querySelector(".info-h.sub .back").click();
  eventSources[0].emit("auto_delete_ttl", {
    thread_type: "group",
    thread_id: "901",
    ttl: 604800000,
  });
  assert.equal(hooks.S.conv["group|901"].auto_delete_ttl, 604800000);
  assert.equal(hooks.S.cur.auto_delete_ttl, 604800000);
  const ttlRow = byId.get("info-server-ttl");
  assert.equal(ttlRow.querySelector(".apk-row-val").textContent, "7 ngày");
  ttlRow.click();
  assert.equal(ttlSel.value, "7");
  assert.equal(msgIn.getAttribute("data-placeholder"), "Tin nhắn tự xóa");
});

test("6. Hợp đồng CSS cho khổ 348px chữ 18,8px + màn rộng + Safari 15", () => {
  // Kiểm tra các quy tắc CSS hệ thống mới có đủ chống tràn, xuống dòng tự nhiên, box-sizing
  assert.match(appCss, /\.syswrap\s*\{[^}]*width:\s*100%;[^}]*max-width:\s*100%;[^}]*box-sizing:\s*border-box;/);
  assert.match(appCss, /\.sys-divider\s*\{[^}]*display:\s*flex;[^}]*min-width:\s*0;[^}]*box-sizing:\s*border-box;/);
  assert.match(appCss, /\.sys-divider-line\s*\{[^}]*flex:\s*1 1 auto;[^}]*min-width:\s*1rem;/);
  assert.match(appCss, /\.sys-divider-label\s*\{[^}]*white-space:\s*normal;[^}]*overflow-wrap:\s*break-word;[^}]*word-break:\s*normal;/);
  assert.match(appCss, /\.sysmsg\s*\{[^}]*display:\s*inline-flex;[^}]*flex-wrap:\s*wrap;[^}]*max-width:\s*min\(92%, 100%\);[^}]*min-width:\s*0;[^}]*box-sizing:\s*border-box;[^}]*white-space:\s*normal;[^}]*overflow-wrap:\s*break-word;[^}]*word-break:\s*normal;/);
  assert.match(appCss, /\.sysmsg \.systxt\s*\{[^}]*min-width:\s*0;[^}]*white-space:\s*normal;[^}]*overflow-wrap:\s*break-word;[^}]*word-break:\s*normal;/);
  assert.match(appCss, /\.sysmsg \.sysico\.is-key\s*\{[^}]*color:\s*#34a853;/);
  assert.match(appCss, /\.sysmsg \.sysico\.is-key-off\s*\{/);
  assert.match(appCss, /\.sysmsg \.sysico\.is-timer\s*\{/);
  assert.match(appCss, /\.sysmsg \.sysact\s*\{/);

  // Responsive cho khổ 348px (html[data-bp="phone"] và @media (max-width: 30rem))
  assert.match(appCss, /html\[data-bp="phone"\] \.sysmsg:not\(\.call-card\):not\(\.sys-pill\)\s*\{[^}]*max-width:\s*100%;[^}]*padding:\s*0\.3125rem 0\.75rem;/);
  assert.match(appCss, /html\[data-bp="phone"\] \.sys-divider\s*\{[^}]*padding:\s*0\.125rem 0\.25rem;/);
  assert.match(appCss, /@media \(max-width: 30rem\)\s*\{[\s\S]*\.sysmsg:not\(\.call-card\):not\(\.sys-pill\)\s*\{\s*max-width:\s*100%;\s*padding:\s*0\.3125rem 0\.75rem;\s*\}[\s\S]*\.sys-divider\s*\{\s*padding:\s*0\.125rem 0\.25rem;\s*\}/);

  // Safari 15: các block CSS .syswrap / .sys-divider / .sysmsg mới (kể cả html[data-bp="phone"]) không dùng :has( hay color-mix(
  const sysCssBlocks = appCss.match(/(?:html\[data-bp="phone"\]\s*)?\.(?:syswrap|sys-divider|sysmsg)[^{]*\{[^}]*\}/g) || [];
  assert.ok(sysCssBlocks.length >= 12, "phải tìm thấy các block CSS cho .syswrap/.sys-divider/.sysmsg");
  for (const blk of sysCssBlocks) {
    assert.equal(/:has\(|color-mix\(/.test(blk), false, "không dùng :has( hoặc color-mix( trong CSS hệ thống: " + blk);
  }
  assert.match(appCss, /\.sysmsg \.sysmain\s*\{[^}]*display:\s*inline-flex;[^}]*min-width:\s*0;[^}]*max-width:\s*100%;/);

  // Safari 15: các đoạn JS mới thêm trong app.js không dùng API ES2022/ES2023 bị cấm
  const sysFnStart = appJs.indexOf("const SYS_ICON_MAP =");
  const sysFnEnd = appJs.indexOf("function isVideoCallRecord");
  const ttlFnStart = appJs.indexOf("const DEFAULT_MSG_PLACEHOLDER =");
  const ttlFnEnd = appJs.indexOf("function setInfoMute(");
  const sseIdx = appJs.indexOf("auto_delete_ttl: (e) =>");
  assert.ok(sysFnStart >= 0 && sysFnEnd > sysFnStart);
  assert.ok(ttlFnStart >= 0 && ttlFnEnd > ttlFnStart);
  assert.ok(sseIdx >= 0);
  const addedJsSlice = appJs.slice(sysFnStart, sysFnEnd) + "\n" + appJs.slice(ttlFnStart, ttlFnEnd) + "\n" + appJs.slice(sseIdx, sseIdx + 900);
  for (const forbidden of [".at(", "Object.hasOwn(", "structuredClone(", ".findLast(", ".toSorted(", "crypto.randomUUID("]) {
    assert.equal(addedJsSlice.includes(forbidden), false, "không dùng API không tương thích Safari 15: " + forbidden);
  }
});

test("7. parseAutoDeleteTtlForRow trả về 0 khi vắng mặt trong container hợp lệ, null khi rỗng/lỗi; openThread xoá auto_delete_ttl cũ và đặt lại placeholder 'Tin nhắn'", async () => {
  const vmEnv = createMobileAppVm({
    msgPlaceholder: "Tin nhắn",
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_auto_delete_chat") {
        return { data: { group: {}, oneone: {} } };
      }
      if (cleanUrl === "/api/messages") {
        return { messages: [], has_more: false };
      }
      return undefined;
    },
  });
  const { hooks, byId } = vmEnv;
  const grpRow = { id: "901", type: "group", name: "Nhóm Tắt Tự Xoá", auto_delete_ttl: 86400000 };
  const dmRow = { id: "202", type: "user", name: "Bạn 202", auto_delete_ttl: 604800000 };
  hooks.S.conv["group|901"] = { thread_type: "group", thread_id: "901", name: "Nhóm Tắt Tự Xoá", auto_delete_ttl: 86400000 };

  // Vắng mặt trong container hợp lệ -> 0
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: {}, oneone: {} } }, grpRow, "group"), 0);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { group: {}, oneone: {} } }, dmRow, "user"), 0);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { convers: [] } }, grpRow, "group"), 0);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ data: { convers: [] } }, dmRow, "user"), 0);

  // Rỗng hoặc phản hồi lỗi không có container -> null
  assert.equal(hooks.parseAutoDeleteTtlForRow({}, grpRow, "group"), null);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ error: "network_error" }, grpRow, "group"), null);
  assert.equal(hooks.parseAutoDeleteTtlForRow({ ok: true, data: { ok: true } }, grpRow, "group"), null);

  // openThread ban đầu hiện "Tin nhắn tự xóa" do auto_delete_ttl cũ, sau khi get_auto_delete_chat trả { group: {}, oneone: {} } -> reset về 0 & "Tin nhắn"
  const msgIn = byId.get("msg-in");
  hooks.openThread(grpRow);
  assert.equal(msgIn.getAttribute("data-placeholder"), "Tin nhắn tự xóa");

  await flush(20);
  assert.equal(grpRow.auto_delete_ttl, 0);
  assert.equal(hooks.S.conv["group|901"].auto_delete_ttl, 0);
  assert.equal(hooks.S.cur.auto_delete_ttl, 0);
  assert.equal(msgIn.getAttribute("data-placeholder"), "Tin nhắn");
  assert.equal(msgIn.classList.contains("is-ttl-mode"), false);
});

test("8. 'Bạn ngừng Tin nhắn tự xóa.' được phân loại turnedOff=true, là thông báo TTL, và tin gửi sau không có ttl không hiện badge .msg-ttl", () => {
  const { hooks, byId } = createMobileAppVm({ msgPlaceholder: "Tin nhắn" });
  const group = { id: "901", type: "group", name: "Nhóm Ngừng Tự Xoá" };
  hooks.S.cur = group;
  const nowSec = Math.floor(Date.now() / 1000);

  const stopNotice = hooks.normMsg({
    id: "sys-ttl-stop-1",
    time: nowSec - 30,
    kind: "system",
    text: "Bạn ngừng Tin nhắn tự xóa.",
  }, group);

  const cls = hooks.classifySysMsg(stopNotice);
  assert.equal(cls.kind, "ttl");
  assert.equal(cls.turnedOff, true);
  assert.equal(cls.showDivider, false);
  assert.equal(hooks.isAutoDeleteNoticeMsg(stopNotice), true);
  assert.equal(hooks.isTtlSettingNoticeMsg(stopNotice), true);

  for (const [id, text] of [
    ["sys-ttl-stop-2", "Bạn ngừng Tin nhắn tự xoá."],
    ["sys-ttl-stop-3", "Bạn huỷ tự xoá."],
  ]) {
    const notice = hooks.normMsg({
      id,
      time: nowSec - 25,
      kind: "system",
      text,
    }, group);
    const noticeCls = hooks.classifySysMsg(notice);
    assert.equal(noticeCls.kind, "ttl");
    assert.equal(noticeCls.turnedOff, true);
    assert.equal(noticeCls.showDivider, false);
    assert.equal(hooks.isAutoDeleteNoticeMsg(notice), true);
    assert.equal(hooks.isTtlSettingNoticeMsg(notice), true);
  }

  const nextSentMsg = hooks.normMsg({
    id: "m-after-stop-1",
    sender_id: "100",
    time: nowSec - 10,
    kind: "text",
    text: "Tin nhắn bình thường sau khi ngừng",
  }, group);

  hooks.S.msgs = [stopNotice, nextSentMsg];
  hooks.syncComposerPlaceholder(group);
  assert.equal(byId.get("msg-in").getAttribute("data-placeholder"), "Tin nhắn");

  hooks.renderMsgs();
  const msgsEl = byId.get("msgs");
  assert.equal(msgsEl.querySelectorAll(".msg-ttl").length, 0);
  const sysNodes = msgsEl.querySelectorAll(".sysmsg");
  assert.equal(sysNodes.length, 1);
  assert.ok(sysNodes[0].textContent.includes("Bạn ngừng Tin nhắn tự xóa."));
});
