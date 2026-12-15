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
const timelineJs = read("static/zalo/timeline.js");

const flush = async (ticks = 14) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function createVm(options = {}) {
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
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "disabled") el.disabled = true;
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
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, e);
        for (const fn of listeners[ev.type] || []) fn.call(el, ev);
      },
      click() { el.dispatchEvent({ type: "click" }); },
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
        if (!refNode) { el.append(newNode); return newNode; }
        const idx = children.indexOf(refNode);
        if (idx < 0) { el.append(newNode); return newNode; }
        if (newNode.nodeType) { newNode.parentElement = el; newNode.parentNode = el; }
        children.splice(idx, 0, newNode);
        return newNode;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) children.splice(idx, 1);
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
  byId.get("toast").hidden = true;
  byId.get("dot-calls").hidden = true;
  byId.get("dot-notifications").hidden = true;
  byId.get("dot-discover").hidden = true;
  byId.get("callcard").hidden = true;
  byId.get("vidwin").hidden = true;

  for (const tab of ["chats", "contacts", "calls", "watch", "timeline", "services"]) {
    const btn = makeEl("", "button");
    btn.tagName = "BUTTON";
    btn.className = "rail-btn";
    btn.setAttribute("data-tab", tab);
    byId.get("rail").append(btn);
    railButtons.push(btn);
  }

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");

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
    URL,
    setTimeout: (fn, ms) => { const t = setTimeout(fn, ms); if (t && t.unref) t.unref(); return t; },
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
        if (sel === '[data-tab="timeline"]') return railButtons.find((b) => b.getAttribute("data-tab") === "timeline") || null;
        return null;
      },
      querySelectorAll(sel) {
        if (sel === "[data-i]") return [];
        if (sel === ".rail-btn[data-tab]") return railButtons;
        return [];
      },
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
  hooks.S.status = { session_mode: "mobile", uid: "100", login: true, sessions: { pc_web: { logged_in: false }, phone: { logged_in: true, connected: true, uid: 100 } } };
  return { hooks, byId, fetchCalls, RaloErrors: ctx.RaloErrors, railButtons };
}

test("A1. Chế độ Điện thoại: tab feed gọi GET /api/feed và hiển thị đúng schema fetch_feed_mobile", async () => {
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/feed") {
        return {
          ok: true,
          cached: false,
          stale: false,
          profiles_count: 61,
          note: "Tổng hợp hoạt động hồ sơ mạng xã hội bạn bè và kho ảnh đại diện qua giao thức Điện thoại.",
          my_avatars: [
            { photo_id: "888", media_type: "image", url: "/api/feed/image?url=https%3A%2F%2Fava.zadn.vn%2F1.jpg" },
          ],
          items: [
            {
              feed_id: "profile_activity_201",
              kind: "profile_activity",
              is_self: false,
              author: { uid: "201", display_name: "Lê Văn Thử", avatar_url: "/api/feed/image?url=https%3A%2F%2Fava.zadn.vn%2F2.jpg" },
              date_str: "14/12/2026 lúc 09:30:00",
              timestamp_ms: 1765704600000,
              time_source: "account_last_action",
              status_badge: "Tiểu sử & Ảnh bìa",
              content: "Đang thử chế độ điện thoại",
              media_list: [{ url: "/api/feed/image?url=https%3A%2F%2Fcov.zadn.vn%2F1.jpg" }],
            },
          ],
        };
      }
      return undefined;
    },
  });

  env.hooks.setTab("feed");
  await flush();

  assert.equal(env.fetchCalls.some((c) => c.cleanUrl === "/api/feed"), true);
  const page = env.byId.get("feed-page");
  const sub = env.byId.get("feed-sub");
  assert.equal(sub.textContent, "1 cập nhật · 1 ảnh đại diện");
  assert.ok(page.textContent.includes("Lê Văn Thử"), page.textContent);
  assert.ok(page.textContent.includes("Đang thử chế độ điện thoại"), page.textContent);
  assert.ok(page.textContent.includes("Tiểu sử & Ảnh bìa"), page.textContent);
  assert.ok(page.textContent.includes("Hoạt động tài khoản gần nhất:"), page.textContent);
  assert.ok(!page.textContent.includes("chưa có ở chế độ Điện thoại"));
});

test("A2. Chế độ Điện thoại: tab notifications gọi GET /api/notifications và hiển thị đủ dữ liệu", async () => {
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/notifications") {
        return {
          items: [
            {
              id: "mention:group:99:m1",
              kind: "mention",
              title: "Mạnh Hùng · Nhóm thử",
              body: "@Bot Thử xem giúp log",
              thread_type: "group",
              thread_id: "99",
              ts: 1765704600,
              unread: true,
            },
            {
              id: "missed_call:c1",
              kind: "missed_call",
              title: "Cuộc gọi nhỡ từ Nguyễn Minh Thử",
              body: "Cuộc gọi thoại nhỡ",
              thread_type: "user",
              thread_id: "454612832",
              ts: 1765704000,
              unread: true,
            },
          ],
          counts: { all: 2, unread: 2, mention: 1, missed_call: 1, friend_request: 0, sync_error: 0 },
          unread: 2,
        };
      }
      return undefined;
    },
  });

  env.hooks.setTab("notifications");
  await flush();

  assert.equal(env.fetchCalls.some((c) => c.cleanUrl === "/api/notifications"), true);
  const page = env.byId.get("notif-page");
  const sub = env.byId.get("notif-sub");
  assert.equal(sub.textContent, "2 chưa đọc · 2 thông báo");
  assert.equal(env.byId.get("dot-notifications").textContent, "2");
  assert.ok(page.textContent.includes("@Bot Thử xem giúp log"), page.textContent);
  assert.ok(page.textContent.includes("Cuộc gọi nhỡ từ Nguyễn Minh Thử"), page.textContent);
  assert.ok(!page.textContent.includes("chưa có ở chế độ Điện thoại"));
});

test("A3. Máy chủ trả khong_ap_dung_dien_thoai / chua_ho_tro_dien_thoai => hiện đúng lý do máy chủ ở feed, notifications & renderSvcResult", async () => {
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/feed") {
        return {
          _status: 501,
          _body: { error: "khong_ap_dung_dien_thoai", message: "Lý do feed từ máy chủ" },
        };
      }
      if (cleanUrl === "/api/notifications") {
        return {
          _status: 501,
          _body: { error: "chua_ho_tro_dien_thoai" },
        };
      }
      return undefined;
    },
  });

  env.hooks.setTab("feed");
  await flush();
  const feedPage = env.byId.get("feed-page");
  assert.ok(feedPage.textContent.includes("Lý do feed từ máy chủ"), feedPage.textContent);
  assert.ok(!feedPage.textContent.includes("Thử lại"), "lỗi khả năng không hiện nút thử lại giả");

  env.hooks.setTab("notifications");
  await flush();
  const notifPage = env.byId.get("notif-page");
  assert.ok(notifPage.textContent.includes(env.RaloErrors.text("chua_ho_tro_dien_thoai")), notifPage.textContent);
  assert.ok(!notifPage.textContent.includes("Chưa có thông báo nào."));

  const svcRes = env.hooks.renderSvcResult({
    error: "khong_ap_dung_dien_thoai",
    message: "Danh sách tin nhắn quan trọng chỉ có trên PC/Web",
  });
  assert.ok(svcRes.textContent.includes("Danh sách tin nhắn quan trọng chỉ có trên PC/Web"), svcRes.textContent);
  assert.ok(!svcRes.textContent.startsWith("Lỗi:"));

  // Kiểm tra message toàn khoảng trắng không làm kẹt vòng lặp S.notif.err === ""
  const wsEnv = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/notifications") return { error: "chua_dang_nhap", message: "   " };
      return undefined;
    },
  });
  await wsEnv.hooks.loadNotifications(false);
  assert.equal(wsEnv.hooks.S.notif.err, "chua_dang_nhap");
});

test("A4. loadAccountCapabilities đọc capabilities[] từ /api/account/{uid}/mode và ẩn thao tác mobile_not_applicable", async () => {
  const env = createVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/account/100/mode") {
        return {
          uid: "100",
          mode: "mobile",
          capabilities: [
            { action: "timeline", pc: false, web: false, mobile: true },
            { action: "create_poll", pc: true, web: true, mobile: true },
            {
              action: "create_todo",
              pc: true,
              web: true,
              mobile: false,
              mobile_not_applicable: true,
              mobile_reason: "Việc cần làm chỉ có trên PC/Web",
              mobile_error: "khong_ap_dung_dien_thoai",
            },
            {
              action: "fetch_important",
              pc: true,
              web: true,
              mobile: false,
              mobile_not_applicable: true,
              mobile_reason: "Tin nhắn quan trọng chỉ có trên PC/Web",
              mobile_error: "khong_ap_dung_dien_thoai",
            },
            { action: "get_user_info", pc: true, web: true, mobile: true },
          ],
        };
      }
      return undefined;
    },
  });

  await env.hooks.loadAccountCapabilities("100", true);
  assert.equal(env.hooks.isCapAllowed("timeline"), true);
  assert.equal(env.hooks.isCapAllowed("create_todo"), false);
  assert.equal(env.hooks.isCapAllowed("create_poll"), true);

  env.hooks.S.cur = { type: "group", id: "901" };
  env.hooks.S.catalog = {
    byAction: new Map([
      ["create_poll", { action: "create_poll", label: "Tạo bình chọn", _kc: { key: "da_kiem_chung", hiddenByDefault: false } }],
      ["create_todo", { action: "create_todo", label: "Tạo việc cần làm", _kc: { key: "da_kiem_chung", hiddenByDefault: false } }],
    ]),
  };
  const slashActions = env.hooks.matchedSlashServices("").map((x) => x.action);
  assert.equal(slashActions.includes("create_poll"), true);
  assert.equal(slashActions.includes("create_todo"), false, "mobile_not_applicable phải bị ẩn khỏi gợi ý");

  env.hooks.S.cur = { type: "user", id: "201" };
  env.hooks.S.catalog.byAction.set("fetch_important", { action: "fetch_important", label: "Tin quan trọng", _kc: { key: "da_kiem_chung", hiddenByDefault: false } });
  env.hooks.S.catalog.byAction.set("get_user_info", { action: "get_user_info", label: "Thông tin", _kc: { key: "da_kiem_chung", hiddenByDefault: false } });
  const userActions = env.hooks.chatSvcItemsFor("thread", env.hooks.S.cur).map((x) => x.action);
  assert.equal(userActions.includes("get_user_info"), true);
  assert.equal(userActions.includes("fetch_important"), false);
});

test("A5. Không còn danh sách khoá cứng MOBILE_TAB_FEATURE / mobileModeNotice / chuỗi cũ ở timeline.js", () => {
  assert.equal(appJs.includes("MOBILE_TAB_FEATURE"), false);
  assert.equal(appJs.includes("mobileModeNotice"), false);
  assert.equal(timelineJs.includes("cần danh sách bạn bè — chưa có ở chế độ Điện thoại"), false);
});

test("B1. Nhóm PC chưa ghép hiển thị tên theo người gửi gần nhất, lý do chưa ghép và cập nhật khi ghép xong", () => {
  const env = createVm();
  const c1 = {
    thread_type: "group",
    thread_id: "7400000000000005911",
    name: "Nhóm Ralo",
    count: 476,
    last_ts: 1765704600,
    last_out: true,
    last_text: "Em đã gửi lệnh...",
    unmapped_pc_group: true,
    unmapped_reason: "only_self_or_no_senders",
    recent_senders: ["Bạn"],
  };
  const c2 = {
    thread_type: "group",
    thread_id: "7300000000000005728",
    name: "Nhóm Ralo",
    count: 846,
    last_ts: 1765704500,
    last_out: false,
    last_sender_name: "Mạnh Hùng",
    last_text: "go2rtc_cua_gui3.jpg",
    unmapped_pc_group: true,
    unmapped_reason: "insufficient_senders",
    recent_senders: ["Mạnh Hùng", "Lê Văn Thử"],
  };
  const c3 = {
    thread_type: "group",
    thread_id: "6683680861034270202",
    name: "Nhóm Ralo",
    count: 32,
    last_ts: 1765704400,
    last_out: true,
    last_text: "Sáng thứ Sáu...",
    unmapped_pc_group: true,
    unmapped_reason: "msg_ids_ambiguous",
    recent_senders: ["Bạn"],
  };

  env.hooks.S.tab = "chats";
  env.hooks.S.conv = {
    "group|7400000000000005911": c1,
    "group|7300000000000005728": c2,
    "group|6683680861034270202": c3,
  };
  env.hooks.renderList();

  const listEl = env.byId.get("list");
  assert.equal(listEl.children.length, 3);
  const txt = listEl.textContent;
  assert.equal(txt.includes("Nhóm Ralo"), false, txt);
  assert.ok(txt.includes("Nhóm (Bạn) #5911"), txt);
  assert.ok(txt.includes("Mạnh Hùng, Lê Văn Thử"), txt);
  assert.ok(txt.includes("Nhóm (Bạn) #0202"), txt);
  assert.ok(txt.includes("Chưa ghép với nhóm điện thoại"), txt);
  assert.ok(txt.includes("Chỉ có tin của bạn hoặc chưa có tin đến"), txt);
  assert.ok(txt.includes("Chưa đủ người gửi để đối soát"), txt);
  assert.ok(txt.includes("Trùng mã tin ở nhiều nhóm ĐT"), txt);
  assert.ok(txt.includes("Gần đây: Mạnh Hùng, Lê Văn Thử"), txt);
  assert.ok(txt.includes("Gần đây: Bạn"), txt);

  const c2Li = listEl.children.find((li) => li.getAttribute("data-conv-key") === "group|7300000000000005728");
  assert.ok(c2Li);
  const c2Pill = c2Li.querySelector(".unmapped-group-meta .pill.warn");
  assert.equal(c2Pill.getAttribute("data-reason"), "insufficient_senders");
  assert.equal(c2Pill.getAttribute("title"), "Chưa đủ người gửi để đối soát");
  const c2ReasonEl = c2Li.querySelector(".unmapped-group-meta .unmapped-reason");
  assert.equal(c2ReasonEl.getAttribute("data-reason"), "insufficient_senders");
  assert.equal(c2ReasonEl.textContent, "Chưa đủ người gửi để đối soát");

  assert.equal(env.hooks.unmappedGroupDisplayName({ thread_type: "group", thread_id: "12345678", name: "Nhóm Ralo", recent_senders: [] }), "Nhóm #5678");
  assert.equal(env.hooks.unmappedGroupDisplayName({ thread_type: "group", thread_id: "", name: "Nhóm Ralo", recent_senders: [] }), "Nhóm chưa đặt tên");
  assert.equal(env.hooks.unmappedReasonLabel("msg_ids_ambiguous"), "Trùng mã tin ở nhiều nhóm ĐT");

  env.hooks.openThread(env.hooks.convRow(c2));
  assert.equal(env.byId.get("chat-name").textContent, "Mạnh Hùng, Lê Văn Thử");
  assert.ok(env.byId.get("chat-sub").textContent.includes("Nhóm chưa ghép với nhóm điện thoại"), env.byId.get("chat-sub").textContent);
  assert.ok(env.byId.get("chat-sub").textContent.includes("Chưa đủ người gửi để đối soát"), env.byId.get("chat-sub").textContent);
  assert.ok(env.byId.get("chat-sub").textContent.includes("Gần đây: Mạnh Hùng, Lê Văn Thử"), env.byId.get("chat-sub").textContent);

  // Kiểm tra patchConvLi cập nhật người gửi gần đây, lý do chưa ghép và gỡ nhãn khi nhóm đã ghép xong
  c2.recent_senders = ["Mạnh Hùng", "Lê Văn Thử", "Nguyễn Minh Thử"];
  c2.unmapped_reason = "msg_ids_ambiguous";
  env.hooks.renderList();
  assert.ok(c2Li.textContent.includes("Mạnh Hùng, Lê Văn Thử, Nguyễn Minh Thử"), c2Li.textContent);
  assert.ok(c2Li.textContent.includes("Gần đây: Mạnh Hùng, Lê Văn Thử, Nguyễn Minh Thử"), c2Li.textContent);
  assert.ok(c2Li.textContent.includes("Trùng mã tin ở nhiều nhóm ĐT"), c2Li.textContent);
  c2.unmapped_pc_group = false;
  c2.unmapped_reason = "";
  c2.name = "Nhóm Thiết Kế";
  env.hooks.renderList();
  assert.ok(c2Li.textContent.includes("Nhóm Thiết Kế"), c2Li.textContent);
  assert.equal(c2Li.textContent.includes("Mạnh Hùng, Lê Văn Thử, Nguyễn Minh Thử"), false);
  assert.equal(c2Li.querySelector(".unmapped-group-meta"), null);
  assert.equal(c2Li.querySelector(".unmapped-reason"), null);
});

test("C1. CSS màn chat không dùng var(..., inherit) trên .msgs và cô lập phần tử UI bằng var(--font)", () => {
  assert.doesNotMatch(appCss, /\.msgs\s*\{[^}]*font-family:\s*var\(--chat-font,\s*inherit\)/);
  assert.match(appCss, /\.msgs\s*\{[^}]*font-family:\s*var\(--chat-font,\s*var\(--font\)\)/);
  assert.match(appCss, /\.msgs\s*>\s*\.empty,\s*\.msgs\s+\.load-more-wrap,\s*\.msgs\s+\.load-more-btn[^}]*font-family:\s*var\(--font\)/);
  assert.equal(appCss.includes(".mobile-mode-note"), false);
});
