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
      const parts = grp.split(/\s+/).filter(Boolean);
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
      focus() {},
      blur() {},
      setSelectionRange() {},
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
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
            if (matchesSelector(c, sel)) out.push(c);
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
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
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
      if (matchesSelector(n, sel)) out.push(n);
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
      fetchCalls.push({ url: urlStr, cleanUrl, method: (init && init.method) || "GET" });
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

test("1. Tin kind='unknown' có msgType hiện nhãn đầy đủ qua bubbleBody, touchConv, msgPreview và đổi msgContentSig", () => {
  const { hooks } = createMobileAppVm();
  const msg = {
    id: "unk-1",
    sender_id: "2001",
    sender_name: "Bạn A",
    time: 1700000100,
    kind: "unknown",
    text: "",
    raw: { msgType: "chat.alien.future" },
  };
  const bodyEl = hooks.bubbleBody(msg);
  assert.equal(bodyEl.className, "unknown-msg");
  assert.equal(bodyEl.textContent, "[Loại tin chưa hỗ trợ: chat.alien.future]");

  const conv = hooks.touchConv("user", "2001", msg);
  assert.equal(conv.last_text, "[Loại tin chưa hỗ trợ: chat.alien.future]");
  assert.equal(hooks.msgPreview(msg), "[Loại tin chưa hỗ trợ: chat.alien.future]");

  const sig1 = hooks.msgContentSig(msg, true);
  const sig2 = hooks.msgContentSig({ ...msg, raw: { msgType: "chat.alien.v2" } }, true);
  assert.notEqual(sig1, sig2);
  assert.match(appCss, /\.unknown-msg\s*\{[^}]*font-style:\s*italic/);
});

test("2. Tin kind='unknown' không có msgType hiện nhãn mặc định; msgType chứa HTML giữ text thuần không tạo tag", () => {
  const { hooks } = createMobileAppVm();
  const emptyTypeMsg = {
    id: "unk-2",
    sender_id: "2001",
    time: 1700000105,
    kind: "unknown",
    text: "",
  };
  const emptyBody = hooks.bubbleBody(emptyTypeMsg);
  assert.equal(emptyBody.className, "unknown-msg");
  assert.equal(emptyBody.textContent, "[Loại tin chưa hỗ trợ]");
  assert.equal(hooks.touchConv("user", "2002", emptyTypeMsg).last_text, "[Loại tin chưa hỗ trợ]");
  assert.equal(hooks.msgPreview(emptyTypeMsg), "[Loại tin chưa hỗ trợ]");

  const xssType = "<img onerror=1>";
  const xssMsg = {
    id: "unk-3",
    sender_id: "2001",
    time: 1700000110,
    kind: "unknown",
    text: "",
    raw: { msgType: xssType },
  };
  const xssBody = hooks.bubbleBody(xssMsg);
  assert.equal(xssBody.className, "unknown-msg");
  assert.equal(xssBody.textContent, "[Loại tin chưa hỗ trợ: <img onerror=1>]");
  assert.equal(xssBody.innerHTML, "");
  assert.equal(xssBody.querySelectorAll("img").length, 0);
  assert.equal(xssBody.children.length, 1);
  assert.equal(xssBody.children[0].nodeType, 3);
});

test("3. Nhật ký cuộc gọi thoại nhỡ, video nhỡ và video đã nghe qua collectMsgRenderItems/buildRenderItemEl và renderMsgs", () => {
  const { hooks, byId } = createMobileAppVm();
  const thread = { id: "3001", type: "user", name: "Nguyễn Văn A" };
  hooks.S.cur = thread;
  hooks.S.msgs = [
    hooks.normMsg({
      id: "call-1",
      time: 1700000200,
      kind: "system",
      text: "Cuộc gọi nhỡ",
      call_record: { missed: true, is_video: false, call_type: "user" },
    }, thread),
    hooks.normMsg({
      id: "call-2",
      time: 1700000260,
      kind: "system",
      text: "Cuộc gọi video nhỡ",
      call_record: { missed: true, is_video: true, call_type: "video" },
    }, thread),
    hooks.normMsg({
      id: "call-3",
      time: 1700000320,
      kind: "system",
      text: "Cuộc gọi video · 1:05",
      call_record: { missed: false, is_video: true, call_type: "video" },
    }, thread),
  ];

  const items = hooks.collectMsgRenderItems().filter((it) => it.kind === "sys");
  assert.equal(items.length, 3);

  const built = items.map((it) => hooks.buildRenderItemEl(it));
  assert.equal(built[0].classList.contains("sysmsg"), true);
  assert.equal(built[0].classList.contains("missed"), true);
  assert.equal(built[0].querySelector(".sysico svg").getAttribute("data-i"), "phone");
  assert.ok(built[0].textContent.includes("Cuộc gọi nhỡ"));

  assert.equal(built[1].classList.contains("sysmsg"), true);
  assert.equal(built[1].classList.contains("missed"), true);
  assert.equal(built[1].querySelector(".sysico svg").getAttribute("data-i"), "video");
  assert.ok(built[1].textContent.includes("Cuộc gọi video nhỡ"));

  assert.equal(built[2].classList.contains("sysmsg"), true);
  assert.equal(built[2].classList.contains("missed"), false);
  assert.equal(built[2].querySelector(".sysico svg").getAttribute("data-i"), "video");
  assert.equal(built[2].querySelector(".call-card-title").textContent, "Cuộc gọi video đến");
  assert.ok(built[2].querySelector(".call-card-sub").textContent.includes("1 phút 5 giây"));

  hooks.renderMsgs();
  const msgsEl = byId.get("msgs");
  const sysNodes = msgsEl.querySelectorAll(".sysmsg");
  assert.equal(sysNodes.length, 3);

  assert.equal(sysNodes[0].classList.contains("missed"), true);
  assert.equal(sysNodes[0].querySelector(".sysico svg").getAttribute("data-i"), "phone");

  assert.equal(sysNodes[1].classList.contains("missed"), true);
  assert.equal(sysNodes[1].querySelector(".sysico svg").getAttribute("data-i"), "video");

  assert.equal(sysNodes[2].classList.contains("missed"), false);
  assert.equal(sysNodes[2].querySelector(".sysico svg").getAttribute("data-i"), "video");

  // Kiểm tra cập nhật tăng dần khi is_video đổi từ false -> true
  hooks.S.msgs[0].call_record = { missed: true, is_video: true, call_type: "video" };
  hooks.syncMsgsIncremental();
  const updatedSysNodes = msgsEl.querySelectorAll(".sysmsg");
  assert.equal(updatedSysNodes[0].querySelector(".sysico svg").getAttribute("data-i"), "video");
});

test("4. /api/calls qua renderCallRows và renderCallsPage: type='user' hiện 'Thoại', type='video' hiện 'Video'", async () => {
  const nowSec = Math.floor(Date.now() / 1000);
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/calls") {
        return {
          active: null,
          calls: [
            {
              call_id: "c-voice-1",
              thread_id: "4001",
              peer: "Trần Thoại",
              type: "user",
              status: "ended",
              detail: "missed",
              started_at: nowSec - 120,
            },
            {
              call_id: "c-video-1",
              thread_id: "4002",
              peer: "Phạm Video",
              type: "video",
              status: "answered",
              started_at: nowSec - 90,
              ended_at: nowSec - 25,
            },
          ],
        };
      }
      return undefined;
    },
  });

  vmEnv.hooks.setTab("calls");
  await vmEnv.hooks.loadCalls();
  await flush();
  assert.ok(vmEnv.fetchCalls.some((u) => String((u && (u.cleanUrl || u.url)) || u).includes("/api/calls")));

  const ul = vmEnv.makeEl("", "ul");
  vmEnv.hooks.renderCallRows(ul);
  const rowSubs = ul.querySelectorAll(".row-sub").map((n) => n.textContent);
  assert.equal(rowSubs.length, 2);
  assert.ok(rowSubs[0].startsWith("Thoại · "), rowSubs[0]);
  assert.ok(rowSubs[1].startsWith("Video · "), rowSubs[1]);

  vmEnv.hooks.renderCallsPage();
  const callsPage = vmEnv.byId.get("calls-page");
  assert.ok(callsPage.textContent.includes("Trần Thoại"), callsPage.textContent);
  assert.ok(callsPage.textContent.includes("Thoại · "), callsPage.textContent);
  assert.ok(callsPage.textContent.includes("Phạm Video"), callsPage.textContent);
  assert.ok(callsPage.textContent.includes("Video · "), callsPage.textContent);

  const listEl = vmEnv.byId.get("list");
  assert.ok(listEl.textContent.includes("Thoại · "), listEl.textContent);
  assert.ok(listEl.textContent.includes("Video · "), listEl.textContent);
});
