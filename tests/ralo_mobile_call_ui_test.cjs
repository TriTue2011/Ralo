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
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "" },
      dataset: {},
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
      insertBefore(c) { el.prepend(c); return c; },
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

  return { hooks, byId, fetchCalls, RaloErrors: ctx.RaloErrors };
}

// Lý do cập nhật test 1: trước đây kiểm tra hành vi khoá cứng cũ (`MOBILE_TAB_FEATURE` / `mobileModeNotice`);
// nay máy chủ đã mở `/api/feed` và `/api/notifications` ở chế độ Điện thoại nên giao diện phải gọi API thật và hiển thị dữ liệu.
test("1. Chế độ Điện thoại: tab calls, feed & notifications gọi API và hiển thị dữ liệu thật (không còn khoá cứng mobileModeNotice)", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/feed") {
        return {
          ok: true,
          cached: false,
          note: "Tổng hợp hoạt động hồ sơ qua giao thức Điện thoại.",
          profiles_count: 61,
          my_avatars: [{ url: "https://ava.zadn.vn/me.jpg" }],
          items: [
            {
              feed_id: "profile_activity_201",
              kind: "profile_activity",
              is_self: false,
              author: { uid: "201", display_name: "Bạn Di Động" },
              status_badge: "Trạng thái",
              content: "Cà phê sáng",
              date_str: "14/12/2026 lúc 08:00:00",
            },
          ],
        };
      }
      if (cleanUrl === "/api/notifications") {
        return {
          items: [
            {
              id: "mention:group:1:m1",
              kind: "mention",
              title: "Bạn Di Động · Nhóm thử",
              body: "@Bot Thử kiểm tra thông báo",
              thread_type: "group",
              thread_id: "1",
              ts: 1700000100,
              unread: true,
            },
          ],
          counts: { all: 1, unread: 1, mention: 1, missed_call: 0, friend_request: 0, sync_error: 0 },
          unread: 1,
        };
      }
      return undefined;
    },
  });
  vmEnv.hooks.S.calls = {
    active: null,
    calls: [
      {
        call_id: "c-101",
        thread_id: "2001",
        peer: "Nguyễn Văn A",
        type: "audio",
        status: "ended",
        detail: "normal",
        started_at: 1700000000,
        ended_at: 1700000045,
      },
    ],
  };

  vmEnv.hooks.setTab("calls");
  await flush();

  const listEl = vmEnv.byId.get("list");
  const callsPage = vmEnv.byId.get("calls-page");
  const callsSub = vmEnv.byId.get("calls-sub");
  assert.equal(vmEnv.hooks.S.tab, "calls");
  assert.equal(listEl.dataset.mode, "calls");
  assert.equal(listEl.textContent.includes("Cuộc gọi chưa có ở chế độ Điện thoại."), false);
  assert.equal(callsPage.textContent.includes("Cuộc gọi chưa có ở chế độ Điện thoại."), false);
  assert.ok(callsPage.textContent.includes("Lịch sử cuộc gọi"), callsPage.textContent);
  assert.ok(callsPage.textContent.includes("Nguyễn Văn A"), callsPage.textContent);
  assert.ok(listEl.textContent.includes("Nguyễn Văn A"), listEl.textContent);
  assert.equal(callsSub.textContent, "1 cuộc gần đây");

  vmEnv.hooks.setTab("feed");
  await flush();
  const feedPage = vmEnv.byId.get("feed-page");
  assert.equal(vmEnv.fetchCalls.some((c) => c.cleanUrl === "/api/feed"), true);
  assert.equal(feedPage.textContent.includes("Thay đổi hồ sơ chưa có ở chế độ Điện thoại."), false);
  assert.ok(feedPage.textContent.includes("Bạn Di Động"), feedPage.textContent);
  assert.ok(feedPage.textContent.includes("Cà phê sáng"), feedPage.textContent);

  vmEnv.hooks.setTab("notifications");
  await flush();
  const notifPage = vmEnv.byId.get("notif-page");
  assert.equal(vmEnv.fetchCalls.some((c) => c.cleanUrl === "/api/notifications"), true);
  assert.equal(notifPage.textContent.includes("Thông báo chưa có ở chế độ Điện thoại."), false);
  assert.ok(notifPage.textContent.includes("@Bot Thử kiểm tra thông báo"), notifPage.textContent);
});

test("2. loadCalls() ở chế độ Điện thoại cập nhật S.calls, #dot-calls, #callcard và lịch sử cuộc gọi", async () => {
  const nowSec = Math.floor(Date.now() / 1000);
  let callState = {
    active: {
      call_id: "mob-call-1",
      thread_id: "3001",
      peer: "Trần Thị B",
      direction: "in",
      type: "audio",
      status: "incoming",
      started_at: nowSec - 2,
      answer_wait: 0,
    },
    calls: [
      {
        call_id: "mob-call-0",
        thread_id: "3002",
        peer: "Lê Văn C",
        type: "video",
        status: "answered",
        started_at: nowSec - 300,
        ended_at: nowSec - 240,
      },
    ],
  };

  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/calls") {
        return callState;
      }
      return undefined;
    },
  });

  vmEnv.hooks.setTab("calls");
  await vmEnv.hooks.loadCalls();
  await flush();

  assert.equal(vmEnv.hooks.S.calls.active.call_id, "mob-call-1");
  assert.equal(vmEnv.hooks.S.calls.calls.length, 1);
  assert.equal(vmEnv.byId.get("dot-calls").hidden, false);
  assert.equal(vmEnv.byId.get("dot-discover").hidden, false);

  const callCard = vmEnv.byId.get("callcard");
  assert.equal(callCard.hidden, false);
  assert.equal(callCard.dataset.state, "incoming");
  assert.ok(callCard.textContent.includes("Trần Thị B"), callCard.textContent);
  assert.ok(callCard.textContent.includes("Cuộc gọi đến"), callCard.textContent);

  const callsPage = vmEnv.byId.get("calls-page");
  const listEl = vmEnv.byId.get("list");
  assert.equal(vmEnv.byId.get("calls-sub").textContent, "Đang có cuộc gọi");
  assert.ok(callsPage.textContent.includes("Lê Văn C"), callsPage.textContent);
  assert.ok(listEl.textContent.includes("Lê Văn C"), listEl.textContent);

  callState = {
    active: null,
    calls: [
      {
        call_id: "mob-call-1",
        thread_id: "3001",
        peer: "Trần Thị B",
        type: "audio",
        status: "ended",
        detail: "hangup",
        started_at: nowSec - 10,
        ended_at: nowSec,
      },
      ...callState.calls,
    ],
  };
  await vmEnv.hooks.loadCalls();
  await flush();

  assert.equal(vmEnv.hooks.S.calls.active, null);
  assert.equal(vmEnv.hooks.S.calls.calls.length, 2);
  assert.equal(vmEnv.byId.get("dot-calls").hidden, true);
  assert.equal(vmEnv.byId.get("callcard").hidden, true);
  assert.equal(vmEnv.byId.get("calls-sub").textContent, "2 cuộc gần đây");
  assert.ok(callsPage.textContent.includes("Trần Thị B"), callsPage.textContent);
  assert.ok(vmEnv.fetchCalls.some((c) => c.cleanUrl === "/api/calls"));
});

test("3. RaloErrors.text('khong_ap_dung_dien_thoai') trả thông điệp tiếng Việt chuẩn", () => {
  const vmEnv = createMobileAppVm();
  assert.equal(
    vmEnv.RaloErrors.text("khong_ap_dung_dien_thoai"),
    "Không áp dụng ở chế độ Điện thoại"
  );
  assert.equal(
    vmEnv.RaloErrors.text("thuoc_dong_bo_pc_dt"),
    "Thuộc luồng đồng bộ PC↔Điện thoại"
  );
  assert.equal(
    vmEnv.RaloErrors.text("chua_ho_tro_dien_thoai"),
    "Chưa hỗ trợ ở chế độ Điện thoại"
  );
  assert.equal(
    vmEnv.RaloErrors.text("kho_goi_dien_thoai_chua_san_sang"),
    "Dịch vụ cuộc gọi Điện thoại chưa sẵn sàng"
  );
});
