// Kiểm thử màn hình P2 (RALO-TRIEN-KHAI-1-5):
// P2-1 hộp thư lời mời nhóm (chỉ xem), P2-2 duyệt vào nhóm, P2-3 nhãn,
// P2-5 trả lời tự động + catalog, P2-6 poll/todo — gọi đúng svc, trường mảng/JSON
// là ô nhập riêng, GHI hỏi xác nhận trước, không còn ô chữ JSON chung.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");
const appJs = read("static/zalo/app.js");
const svcCatalog = JSON.parse(read("src/rest/svc_catalog.json"));
const flush = () => new Promise((resolve) => setImmediate(resolve));
const flushN = async (n) => { for (let i = 0; i < n; i++) await flush(); };

// --- khung VM DOM tối thiểu (sao từ tests/ralo_dich_vu_tab_test.cjs) ---
function createServicesAppVm(catalogProvider, options = {}) {
  const byId = new Map();
  const railButtons = [];
  const confirmCalls = [];
  const fetchCalls = [];
  let confirmImpl = typeof options.confirm === "function"
    ? options.confirm
    : () => (options.confirm !== undefined ? Boolean(options.confirm) : true);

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
        const expected = m[2] !== undefined ? m[2] : (m[3] !== undefined ? m[3] : m[4]);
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
      checked: false,
      disabled: false,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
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
        if (k === "value") el.value = s;
        if (k === "checked") el.checked = true;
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
          if (c == null || c === false) continue;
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
          if (c == null || c === false) continue;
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
      remove() {},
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
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const node = makeEl(id);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("svc-title").textContent = "Dịch vụ Ralo";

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
    confirm(msg) {
      confirmCalls.push(String(msg));
      return Boolean(confirmImpl(msg));
    },
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      let parsedBody = null;
      if (init && typeof init.body === "string") {
        try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
      }
      fetchCalls.push({
        url: urlStr,
        method: (init && init.method) || "GET",
        body: parsedBody,
      });
      if (urlStr.includes("/api/svc/catalog")) {
        const body = catalogProvider();
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => body,
          text: async () => JSON.stringify(body),
        };
      }
      if (urlStr.includes("/api/svc/") && typeof options.svcHandler === "function") {
        const body = options.svcHandler(urlStr, init, parsedBody);
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => body,
          text: async () => JSON.stringify(body),
        };
      }
      if (typeof options.fetchHandler === "function") {
        const body = options.fetchHandler(urlStr, init, parsedBody);
        if (body !== undefined) {
          return {
            ok: true,
            status: 200,
            headers: { get: () => "application/json" },
            json: async () => body,
            text: async () => JSON.stringify(body),
          };
        }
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
    FormData: class {},
    CSS: { escape: (x) => String(x) },
    URL,
    setTimeout,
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
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        if (sel === "#pane-services .head-name") return byId.get("svc-title");
        if (sel === '.rail-btn[data-tab="services"]') {
          return railButtons.find((b) => b.dataset.tab === "services") || null;
        }
        return docQueryAll(sel)[0] || null;
      },
      querySelectorAll: docQueryAll,
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    console,
    Map, Set, Date: options.Date || Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(options.appJs || appJs, ctx, { filename: "static/zalo/app.js" });
  return {
    hooks,
    byId,
    ctx,
    confirmCalls,
    fetchCalls,
    setConfirm(fnOrBool) {
      confirmImpl = typeof fnOrBool === "function" ? fnOrBool : () => Boolean(fnOrBool);
    },
    svcRailBtn: railButtons.find((b) => b.dataset.tab === "services"),
  };
}

function makeEnv(svcMap, options = {}) {
  const catalogProvider = () => ({
    services: [],
    counts: {
      total: 0, supported: 0, manual: 0, total_96: 0,
      kiem_chung: {}, kiem_chung_meta: {},
      kiem_chung_counts: { da_kiem_chung: 0, noi_san: 0, moi_lam: 0, chua_kiem_chung: 0, co_tac_dung_chua_kiem: 0, manual: 0, zalo_404_bo: 0, loi: 0 },
    },
    groups: [], zca: { apis: [] }, ui: {},
  });
  return createServicesAppVm(catalogProvider, {
    confirm: options.confirm,
    fetchHandler: options.fetchHandler,
    Date: options.Date,
    appJs: options.appJs,
    svcHandler: (url, init, parsedBody) => {
      const m = String(url).match(/\/api\/svc\/([^?]+)/);
      const action = m ? m[1] : "";
      const fn = svcMap[action];
      if (typeof fn === "function") return fn(parsedBody, url);
      if (fn !== undefined) return fn;
      return { ok: true };
    },
  });
}
const buttonsNamed = (root, label) =>
  root.querySelectorAll("button").filter((b) => (b.textContent || "").trim() === label);
const svcCall = (env, action) => env.fetchCalls.find((c) => c.url.includes("/api/svc/" + action));

const INVITES = { data: [{ id: "g100", name: "Nhóm Mời Thử", inviterName: "An", createdAt: 1764520000 }] };
const INVITE_DETAIL = { data: { id: "g100", name: "Nhóm Mời Thử", memberCount: 42, inviterName: "An" } };
const PENDING = { data: [{ uid: "u123", name: "Bình", createdAt: 1764520000 }] };
const LABELS = { data: [
  { id: 1, text: "Khách VIP", color: 0x3b82f6, offset: 0, conversations: ["u1", "u2"] },
  { id: 2, text: "Gia đình", color: 0xff0000, offset: 1 },
] };
const AUTOREPLIES = { data: [{ id: 3, content: "Xin chào!", isEnable: true, startTime: 8 * 3600 * 1000, endTime: 17 * 3600 * 1000, scope: "all" }] };
const CATALOGS = { data: [{ catalogId: "c1", catalogName: "Đồ gia dụng" }] };
const PRODUCTS = { data: [{ id: "p1", name: "Nồi cơm", price: "250000", description: "Nồi 1.8L" }] };
const BOARD = { data: [{ poll_id: "7", question: "Ăn gì trưa nay?", options: [
  { option_id: "a", content: "Cơm", votes: 3 },
  { option_id: "b", content: "Phở", votes: 5 },
], closed: false, multi: false, num_vote: 8 }] };
const TODOS = { data: [{ id: "t1", title: "Mua vé", content: "Vé xem phim", dueDate: 1764600000000, status: 0 }] };

test("P2-0. p2ListItems trích được danh sách từ nhiều hình dạng trả về", () => {
  const env = makeEnv({});
  const { p2ListItems } = env.hooks;
  // Kết quả trả từ VM khác realm nên so sánh qua JSON (như ralo_dich_vu_tab_test.cjs).
  const plain = (v) => JSON.parse(JSON.stringify(v));
  assert.deepEqual(plain(p2ListItems([{ id: 1 }])), [{ id: 1 }]);
  assert.deepEqual(plain(p2ListItems({ data: [{ id: 2 }] })), [{ id: 2 }]);
  assert.deepEqual(plain(p2ListItems({ data: { items: [{ id: 3 }] } })), [{ id: 3 }]);
  assert.deepEqual(plain(p2ListItems({ data: { labels: [{ id: 4 }] } })), [{ id: 4 }]);
  assert.deepEqual(plain(p2ListItems({ data: { members: [{ id: 5 }] } })), [{ id: 5 }]);
  assert.deepEqual(plain(p2ListItems({ data: { topics: [{ id: 6 }] } })), [{ id: 6 }]);
  assert.deepEqual(plain(p2ListItems({ data: { todos: [{ id: 7 }] } })), [{ id: 7 }]);
  assert.deepEqual(plain(p2ListItems({ data: { catalogs: [{ id: 8 }] } })), [{ id: 8 }]);
  assert.deepEqual(plain(p2ListItems({ error: "x" })), []);
  assert.deepEqual(plain(p2ListItems(null)), []);
  assert.deepEqual(plain(p2ListItems("chuỗi")), []);
});

test("P2-1. Hộp thư lời mời: hiện danh sách, bấm dòng xem chi tiết, không có nút nhận/từ chối", async () => {
  const env = makeEnv({
    get_group_invite_box_list: INVITES,
    get_group_invite_box_info: INVITE_DETAIL,
  });
  const box = env.byId.get("contacts-page");
  await env.hooks.renderP2Invites(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Nhóm Mời Thử"), "hiện tên nhóm được mời");
  assert.ok(box.textContent.includes("g100"), "hiện ID nhóm");
  assert.ok(box.textContent.includes("An"), "hiện người mời");
  assert.equal(buttonsNamed(box, "Nhận").length, 0, "lần đầu chưa có nút nhận lời mời");
  assert.equal(buttonsNamed(box, "Từ chối").length, 0, "lần đầu chưa có nút từ chối lời mời");
  assert.equal(buttonsNamed(box, "Duyệt").length, 0);
  const row = box.querySelectorAll(".crow")[0];
  assert.ok(row, "có dòng lời mời để bấm");
  row.click();
  await flushN(5);
  assert.ok(box.textContent.includes("Chi tiết lời mời"), "bấm dòng hiện chi tiết");
  assert.ok(box.textContent.includes("42"), "chi tiết hiện số thành viên từ API info");
  assert.ok(svcCall(env, "get_group_invite_box_list"), "đã gọi get_group_invite_box_list");
  const infoCall = svcCall(env, "get_group_invite_box_info");
  assert.ok(infoCall, "đã gọi get_group_invite_box_info");
  assert.equal(infoCall.body.groupId, "g100", "chi tiết gọi đúng groupId");
});

test("P2-1b. Menu Danh bạ 'Lời mời vào nhóm' mở đúng màn hình P2-1 (không còn chữ chờ PC)", async () => {
  const env = makeEnv({ get_group_invite_box_list: INVITES });
  env.hooks.S.cmenu = "ginvites";
  await env.hooks.renderContactsPage();
  await flushN(5);
  const box = env.byId.get("contacts-page");
  assert.ok(box.textContent.includes("Nhóm Mời Thử"));
  assert.equal(box.textContent.includes("Ralo PC chưa cho app đọc"), false);
});

test("P2-2. Duyệt vào nhóm: chọn nhóm, hiện yêu cầu kèm UID, bấm Duyệt gọi đúng svc kèm xác nhận", async () => {
  const env = makeEnv({ get_pending_group_members: PENDING });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Pending(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Bình"), "hiện tên người xin vào");
  assert.ok(box.textContent.includes("u123"), "hiện rõ UID để xác nhận");
  assert.equal(env.confirmCalls.length, 0, "chưa hỏi xác nhận khi chỉ xem danh sách");
  const approveBtn = buttonsNamed(box, "Duyệt")[0];
  assert.ok(approveBtn, "có nút Duyệt");
  approveBtn.click();
  await flushN(5);
  assert.equal(env.confirmCalls.length, 1, "bấm Duyệt hỏi xác nhận trước");
  assert.ok(env.confirmCalls[0].includes("u123"), "câu xác nhận nêu rõ UID");
  const call = svcCall(env, "review_pending_member_request");
  assert.ok(call, "đã gọi review_pending_member_request");
  assert.equal(call.body.groupId, "g1");
  assert.equal(call.body.payload.isApprove, true);
  assert.equal(call.body.payload.members[0].uid, "u123");
  assert.equal(call.body.confirm, true);
  assert.ok(box.textContent.includes("Đã duyệt"), "dòng hiện trạng thái đã duyệt");
});

test("P2-2b. Từ chối khi không đồng ý xác nhận thì không gọi svc", async () => {
  const env = makeEnv({ get_pending_group_members: PENDING }, { confirm: false });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Pending(box);
  await flushN(5);
  buttonsNamed(box, "Từ chối")[0].click();
  await flushN(5);
  assert.equal(svcCall(env, "review_pending_member_request"), undefined, "không đồng ý thì không gọi svc");
});

test("P2-3. Nhãn: hiện danh sách, tạo nhãn gửi đúng payload, lọc theo nhãn hiện hội thoại gắn", async () => {
  const env = makeEnv({ get_labels: LABELS });
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Labels(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Khách VIP"));
  assert.ok(box.textContent.includes("Gia đình"));
  const nameIn = box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tên nhãn mới");
  assert.ok(nameIn, "có ô nhập tên nhãn mới");
  nameIn.value = "Đối tác";
  buttonsNamed(box, "Tạo nhãn")[0].click();
  await flushN(5);
  const create = svcCall(env, "add_conversation_label");
  assert.ok(create, "đã gọi add_conversation_label");
  assert.equal(create.body.text, "Đối tác");
  assert.equal(typeof create.body.color, "number", "màu gửi dạng số, không phải chuỗi JSON");
  assert.ok(Array.isArray(create.body.conversations), "conversations gửi dạng mảng");
  const sel = box.querySelectorAll("select")[0];
  assert.ok(sel, "có ô lọc hội thoại theo nhãn");
  sel.value = "1";
  sel.dispatchEvent({ type: "change" });
  await flushN(3);
  assert.ok(box.textContent.includes("u1"), "lọc theo nhãn hiện hội thoại gắn nhãn");
});

test("P2-3b. Nhãn: đổi tên và xóa nhãn gọi đúng svc, xóa hỏi xác nhận", async () => {
  const env = makeEnv({ get_labels: LABELS });
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Labels(box);
  await flushN(5);
  const rows = box.querySelectorAll(".crow");
  const firstRow = rows[0];
  const renameIn = firstRow.querySelectorAll('input[type="text"]')[0];
  renameIn.value = "Khách VVIP";
  buttonsNamed(firstRow, "Lưu tên/màu")[0].click();
  await flushN(5);
  const upd = svcCall(env, "update_conversation_label_item");
  assert.ok(upd, "đã gọi update_conversation_label_item");
  assert.equal(upd.body.id, 1);
  assert.equal(upd.body.text, "Khách VVIP");
  assert.equal(typeof upd.body.color, "number");
  assert.equal(typeof upd.body.offset, "number");
  buttonsNamed(firstRow, "Xóa")[0].click();
  await flushN(5);
  assert.equal(env.confirmCalls.length, 1, "xóa nhãn hỏi xác nhận");
  const del = svcCall(env, "delete_conversation_label");
  assert.ok(del, "đã gọi delete_conversation_label");
  assert.deepEqual(del.body.labelIds, [1]);
  assert.equal(del.body.confirm, true);
});

test("P2-5a. Trả lời tự động: hiện danh sách, tạo kịch bản bằng ô giờ thật (không ô JSON)", async () => {
  const env = makeEnv({ get_auto_reply_list: AUTOREPLIES });
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2AutoReply(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Xin chào!"));
  assert.ok(box.textContent.includes("Đang bật"));
  const timeInputs = box.querySelectorAll('input[type="time"]');
  assert.ok(timeInputs.length >= 2, "khung giờ dùng ô nhập giờ thật");
  const contentIn = box.querySelector("textarea");
  assert.ok(contentIn, "nội dung dùng textarea");
  contentIn.value = "Cảm ơn bạn đã nhắn!";
  timeInputs[0].value = "09:00";
  timeInputs[1].value = "18:00";
  const scopeIn = box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Phạm vi (scope)");
  scopeIn.value = "all";
  buttonsNamed(box, "Tạo kịch bản")[0].click();
  await flushN(5);
  const create = svcCall(env, "create_auto_reply");
  assert.ok(create, "đã gọi create_auto_reply");
  assert.equal(create.body.content, "Cảm ơn bạn đã nhắn!");
  assert.equal(create.body.isEnable, true);
  assert.ok(create.body.startTime > 0 && create.body.endTime > create.body.startTime, "startTime/endTime là số ms theo giờ đã chọn");
  assert.equal(create.body.scope, "all");
  const del = buttonsNamed(box, "Xóa")[0];
  assert.ok(del, "có nút xóa kịch bản");
  del.click();
  await flushN(5);
  const delCall = svcCall(env, "delete_auto_reply");
  assert.ok(delCall, "đã gọi delete_auto_reply");
  assert.equal(delCall.body.id, 3);
  assert.equal(delCall.body.confirm, true);
});

test("P2-5c. Trả lời tự động: bật/tắt gửi lại uids (REVIEW FAIL #3, M1 của -5)", async () => {
  // Kịch bản giới hạn UID: tắt rồi đọc lại, UID không mất; bật lại vẫn giữ UID.
  const state = { isEnable: true };
  const list = () => ({ data: [{ id: 5, content: "Chỉ VIP", isEnable: state.isEnable, startTime: 8 * 3600 * 1000, endTime: 17 * 3600 * 1000, scope: "uids", uids: ["u111", "u222"] }] });
  const env = makeEnv({
    get_auto_reply_list: list,
    update_auto_reply: (body) => { state.isEnable = body.params ? body.params.enable : body.isEnable; return { ok: true }; },
  });
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2AutoReply(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Chỉ VIP"));
  const updates = () => env.fetchCalls.filter((c) => c.url.includes("/api/svc/update_auto_reply"));
  buttonsNamed(box, "Tắt")[0].click();
  await flushN(5);
  assert.equal(updates().length, 1, "đã gọi update_auto_reply khi tắt");
  const off = updates()[0].body;
  assert.ok(off.params && typeof off.params === "object", "update_auto_reply gửi params (zca mode raw, theo svc_catalog.json)");
  assert.equal(off.params.enable, false);
  assert.deepEqual(off.params.uids, ["u111", "u222"], "tắt vẫn gửi lại uids hiện tại");
  assert.equal(off.params.id, 5);
  assert.equal(off.params.content, "Chỉ VIP");
  assert.equal(off.params.scope, "uids");
  // Đọc lại sau khi tắt: danh sách vẫn trả kịch bản kèm uids, nút thành "Bật".
  assert.ok(box.textContent.includes("Chỉ VIP"), "đọc lại sau khi tắt vẫn thấy kịch bản");
  assert.ok(buttonsNamed(box, "Bật").length >= 1, "đọc lại thấy kịch bản đã tắt");
  buttonsNamed(box, "Bật")[0].click();
  await flushN(5);
  assert.equal(updates().length, 2, "đã gọi update_auto_reply khi bật lại");
  const on = updates()[1].body;
  assert.equal(on.params.enable, true);
  assert.deepEqual(on.params.uids, ["u111", "u222"], "bật lại vẫn giữ uids sau khi đọc lại");
});

test("P2-5d. Trả lời tự động: kịch bản không giới hạn UID thì bật/tắt không tự thêm uids", async () => {
  const env = makeEnv({ get_auto_reply_list: AUTOREPLIES });
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2AutoReply(box);
  await flushN(5);
  buttonsNamed(box, "Tắt")[0].click();
  await flushN(5);
  const upd = svcCall(env, "update_auto_reply");
  assert.ok(upd, "đã gọi update_auto_reply");
  assert.ok(upd.body.params && typeof upd.body.params === "object", "update_auto_reply gửi params (zca mode raw, theo svc_catalog.json)");
  assert.equal(upd.body.params.enable, false);
  assert.equal("uids" in upd.body.params, false, "không có uids thì không tự thêm uids");
  assert.equal(upd.body.params.id, 3);
});

test("P2-5b. Catalog: hiện danh sách, tạo/đổi tên/xóa và xem sản phẩm gọi đúng svc", async () => {
  const env = makeEnv({
    get_catalog_list: CATALOGS,
    get_product_catalog_list: PRODUCTS,
  });
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Catalog(box);
  await flushN(5);
  const catalogNameIn = box.querySelectorAll('input[type="text"]').find((i) => i.value === "Đồ gia dụng");
  assert.ok(catalogNameIn, "tên danh mục hiện trong ô nhập của dòng danh mục");
  const nameIn = box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tên danh mục mới");
  nameIn.value = "Đồ điện tử";
  buttonsNamed(box, "Tạo danh mục")[0].click();
  await flushN(5);
  const create = svcCall(env, "create_catalog");
  assert.ok(create, "đã gọi create_catalog");
  assert.equal(create.body.catalogName, "Đồ điện tử");
  buttonsNamed(box, "Xem sản phẩm")[0].click();
  await flushN(5);
  const prod = svcCall(env, "get_product_catalog_list");
  assert.ok(prod, "đã gọi get_product_catalog_list");
  assert.equal(prod.body.catalogId, "c1");
  assert.ok(box.textContent.includes("Nồi cơm"), "hiện tên sản phẩm trong danh mục");
  assert.ok(box.textContent.includes("250000"), "hiện giá sản phẩm");
  const row = box.querySelectorAll(".crow")[0];
  row.querySelectorAll('input[type="text"]')[0].value = "Đồ gia dụng mới";
  buttonsNamed(row, "Đổi tên")[0].click();
  await flushN(5);
  const upd = svcCall(env, "update_catalog");
  assert.ok(upd, "đã gọi update_catalog");
  assert.equal(upd.body.catalogId, "c1");
  assert.equal(upd.body.catalogName, "Đồ gia dụng mới");
  buttonsNamed(row, "Xóa")[0].click();
  await flushN(5);
  assert.equal(env.confirmCalls.length, 1, "xóa danh mục hỏi xác nhận");
  const del = svcCall(env, "delete_catalog");
  assert.ok(del, "đã gọi delete_catalog");
  assert.equal(del.body.catalogId, "c1");
  assert.equal(del.body.confirm, true);
});

test("P2-6. Poll: hiện bình chọn từ bảng tin, lựa chọn là ô nhập riêng, tạo poll gửi options dạng CSV", async () => {
  const env = makeEnv({
    get_list_board: BOARD,
    get_todo_list: TODOS,
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Board(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Ăn gì trưa nay?"), "hiện câu hỏi poll từ bảng tin");
  assert.ok(box.textContent.includes("Cơm"), "hiện lựa chọn Cơm");
  assert.ok(box.textContent.includes("Phở"), "hiện lựa chọn Phở");
  assert.ok(box.textContent.includes("8 người đã bình chọn"), "hiện tổng số người bình chọn");
  const optInputs = box.querySelectorAll(".p2-poll-opt");
  assert.ok(optInputs.length >= 2, "form tạo poll có ít nhất 2 ô lựa chọn riêng");
  const qIn = box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Câu hỏi bình chọn");
  qIn.value = "Họp lúc mấy giờ?";
  optInputs[0].value = "9 giờ";
  optInputs[1].value = "10 giờ";
  buttonsNamed(box, "Tạo bình chọn")[0].click();
  await flushN(5);
  const create = svcCall(env, "create_poll");
  assert.ok(create, "đã gọi create_poll");
  assert.equal(create.body.question, "Họp lúc mấy giờ?");
  assert.equal(create.body.options, "9 giờ,10 giờ", "options gửi dạng chuỗi CSV, không phải ô JSON");
  assert.equal(create.body.thread_id, "g1");
  assert.equal(create.body.type, "group");
  assert.equal(typeof create.body.expired_time, "number");
  const voteBtn = buttonsNamed(box, "Đổi bình chọn")[0];
  assert.ok(voteBtn, "poll đang mở có nút đổi bình chọn");
  voteBtn.click();
  await flushN(3);
  const radios = box.querySelectorAll('input[type="radio"]');
  assert.ok(radios.length >= 2, "form vote dùng radio riêng từng lựa chọn");
  radios[0].checked = true;
  const sendBtn = buttonsNamed(box, "Gửi phiếu")[0];
  assert.ok(sendBtn, "có nút gửi phiếu");
  await sendBtn.onclick();
  await flushN(5);
  const vote = svcCall(env, "vote_poll");
  assert.ok(vote, "đã gọi vote_poll");
  assert.equal(vote.body.poll_id, "7");
  assert.equal(vote.body.option_ids, "a");
});

test("P2-6c. Poll M3 (5-sua1): options dang chuoi CSV van ve duoc, todo van chay, vote gui dung option_ids", async () => {
  const env = makeEnv({
    get_list_board: { data: [{ poll_id: "7", question: "Ăn gì trưa nay?", options: "Cơm,Phở", closed: false, multi: false, num_vote: 8 }] },
    get_todo_list: TODOS,
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Board(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Ăn gì trưa nay?"), "hiện câu hỏi poll từ bảng tin (options CSV)");
  assert.ok(box.textContent.includes("Cơm"), "hiện lựa chọn Cơm (options CSV)");
  assert.ok(box.textContent.includes("Phở"), "hiện lựa chọn Phở (options CSV)");
  assert.ok(box.textContent.includes("Mua vé"), "todo vẫn chạy dù options là CSV");
  const voteBtn = buttonsNamed(box, "Đổi bình chọn")[0];
  assert.ok(voteBtn, "poll CSV đang mở có nút đổi bình chọn");
  voteBtn.click();
  await flushN(3);
  const radios = box.querySelectorAll('input[type="radio"]');
  assert.ok(radios.length >= 2, "form vote CSV dùng radio riêng từng lựa chọn");
  radios[0].checked = true;
  const sendBtn = buttonsNamed(box, "Gửi phiếu")[0];
  assert.ok(sendBtn, "có nút gửi phiếu (options CSV)");
  await sendBtn.onclick();
  await flushN(5);
  const vote = svcCall(env, "vote_poll");
  assert.ok(vote, "đã gọi vote_poll (options CSV)");
  assert.equal(vote.body.poll_id, "7");
  assert.equal(vote.body.option_ids, "0", "options CSV không có id thật nên vote gửi id vị trí, không phải 'undefined'");
});

test("P2-6d. Poll M3 (5-sua1): options dang mang chuoi van ve duoc, vote gui id vi tri", async () => {
  const env = makeEnv({
    get_list_board: { data: [{ poll_id: "7", question: "Ăn gì trưa nay?", options: ["Cơm", "Phở"], closed: false, multi: false, num_vote: 8 }] },
    get_todo_list: TODOS,
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Board(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Cơm"), "hiện lựa chọn Cơm (mảng chuỗi)");
  assert.ok(box.textContent.includes("Phở"), "hiện lựa chọn Phở (mảng chuỗi)");
  assert.ok(box.textContent.includes("Mua vé"), "todo vẫn chạy dù options là mảng chuỗi");
  const voteBtn = buttonsNamed(box, "Đổi bình chọn")[0];
  assert.ok(voteBtn, "poll mảng chuỗi đang mở có nút đổi bình chọn");
  voteBtn.click();
  await flushN(3);
  const radios = box.querySelectorAll('input[type="radio"]');
  assert.ok(radios.length >= 2, "form vote mảng chuỗi dùng radio riêng từng lựa chọn");
  radios[1].checked = true;
  const sendBtn = buttonsNamed(box, "Gửi phiếu")[0];
  await sendBtn.onclick();
  await flushN(5);
  const vote = svcCall(env, "vote_poll");
  assert.ok(vote, "đã gọi vote_poll (mảng chuỗi)");
  assert.equal(vote.body.option_ids, "1", "vote lựa chọn thứ hai gửi id vị trí '1', không phải 'undefined'");
});

test("P2-6e. Poll M3 (5-sua1): normalizePollOptions chuan hoa ca 3 dang options", () => {
  const env = makeEnv({});
  const { normalizePollOptions } = env.hooks;
  const plain = (v) => JSON.parse(JSON.stringify(v));
  assert.deepEqual(plain(normalizePollOptions("Cơm,Phở")), [
    { option_id: "0", content: "Cơm", votes: 0 },
    { option_id: "1", content: "Phở", votes: 0 },
  ]);
  assert.deepEqual(plain(normalizePollOptions(["Cơm", "Phở"])), [
    { option_id: "0", content: "Cơm", votes: 0 },
    { option_id: "1", content: "Phở", votes: 0 },
  ]);
  assert.deepEqual(plain(normalizePollOptions([{ option_id: "a", content: "Cơm", votes: 3 }])), [
    { option_id: "a", content: "Cơm", votes: 3 },
  ]);
  assert.deepEqual(plain(normalizePollOptions([{ content: "Cơm" }])), [
    { option_id: "0", content: "Cơm", votes: 0 },
  ]);
  assert.deepEqual(plain(normalizePollOptions('[{"option_id":"a","content":"Cơm","votes":3}]')), [
    { option_id: "a", content: "Cơm", votes: 3 },
  ]);
  assert.deepEqual(plain(normalizePollOptions(null)), []);
  assert.deepEqual(plain(normalizePollOptions(42)), []);
  assert.deepEqual(plain(normalizePollOptions("")), []);
});

test("P2-6f. Poll M3 (5-sua1): mot dong hong khong lam sap ca bang tin, todo van chay", async () => {
  const env = makeEnv({
    get_list_board: { data: [
      { poll_id: "7", question: "Ăn gì trưa nay?", options: [{ option_id: "a", content: "Cơm", votes: 3 }], closed: false, multi: false, num_vote: 3 },
      { poll_id: "8", question: "Poll hỏng", options: 42 },
      { title: "Tin thường" },
    ] },
    get_todo_list: TODOS,
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Board(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Ăn gì trưa nay?"), "poll tốt vẫn hiện dù có dòng hỏng");
  assert.ok(box.textContent.includes("Tin thường"), "mục thường vẫn hiện dù có dòng hỏng");
  assert.ok(box.textContent.includes("Mua vé"), "todo vẫn chạy dù có dòng bảng tin hỏng");
});

test("P2-6b. Todo: hiện danh sách, tạo việc bằng ô riêng, Ding/ACK/xóa gọi đúng svc", async () => {
  const env = makeEnv({
    get_list_board: { data: [] },
    get_todo_list: TODOS,
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Board(box);
  await flushN(5);
  assert.ok(box.textContent.includes("Mua vé"), "hiện tiêu đề công việc");
  assert.ok(box.textContent.includes("Vé xem phim"), "hiện nội dung công việc");
  const titleIn = box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tiêu đề công việc");
  assert.ok(titleIn, "có ô tiêu đề riêng");
  titleIn.value = "Đặt phòng họp";
  const dueIn = box.querySelectorAll('input[type="datetime-local"]').find((i) => (i.getAttribute("aria-label") || "") === "Hạn hoàn thành");
  assert.ok(dueIn, "hạn hoàn thành dùng ô ngày-giờ thật");
  dueIn.value = "2026-12-02T10:00";
  buttonsNamed(box, "Tạo công việc")[0].click();
  await flushN(5);
  const create = svcCall(env, "create_todo");
  assert.ok(create, "đã gọi create_todo");
  assert.equal(create.body.title, "Đặt phòng họp");
  assert.ok(create.body.dueDate > 0, "dueDate gửi dạng ms epoch");
  buttonsNamed(box, "Ding")[0].click();
  await flushN(5);
  const ding = svcCall(env, "ding_todo");
  assert.ok(ding, "đã gọi ding_todo");
  assert.deepEqual(ding.body.taskIds, ["t1"]);
  buttonsNamed(box, "ACK")[0].click();
  await flushN(5);
  const ack = svcCall(env, "ack_ding_todo");
  assert.ok(ack, "đã gọi ack_ding_todo");
  assert.deepEqual(ack.body.taskIds, ["t1"]);
  buttonsNamed(box, "Xóa")[0].click();
  await flushN(5);
  assert.equal(env.confirmCalls.length, 1, "xóa việc hỏi xác nhận");
  const del = svcCall(env, "delete_todo");
  assert.ok(del, "đã gọi delete_todo");
  assert.equal(del.body.todoId, "t1");
  assert.equal(del.body.confirm, true);
});

test("P2-7. Hub Dịch vụ: có 5 màn hình P2, bấm Mở thì mở màn hình, nút quay lại trở về", async () => {
  const env = makeEnv({ get_labels: LABELS });
  await env.hooks.renderServices();
  await flushN(5);
  const box = env.byId.get("svc-page");
  assert.ok(box.textContent.includes("Màn hình P2"), "tab Dịch vụ có hub màn hình P2");
  for (const label of ["Duyệt vào nhóm", "Quản lý nhãn", "Trả lời tự động", "Danh mục sản phẩm", "Poll / Nhắc hẹn / Todo"]) {
    assert.ok(box.textContent.includes(label), "hub có mục " + label);
  }
  assert.equal(buttonsNamed(box, "Mở").length, 5, "hub có 5 nút Mở");
  buttonsNamed(box, "Mở")[1].click();
  await flushN(5);
  assert.equal(env.hooks.S.p2Screen, "labels", "bấm Mở chuyển sang màn hình nhãn");
  assert.ok(box.textContent.includes("Quản lý nhãn"));
  assert.equal(buttonsNamed(box, "← Quay lại Dịch vụ").length, 1, "màn hình có nút quay lại");
  buttonsNamed(box, "← Quay lại Dịch vụ")[0].click();
  await flushN(5);
  assert.equal(env.hooks.S.p2Screen, null, "quay lại thì đóng màn hình P2");
  assert.ok(box.textContent.includes("Màn hình P2"), "quay lại thì hub hiện trở lại");
});

test("L1a. p2IntToHex và p2HexToInt chuyển đổi đúng mã màu 24-bit và round-trip", () => {
  const env = makeEnv({});
  const { p2IntToHex, p2HexToInt } = env.hooks;
  assert.equal(typeof p2IntToHex, "function", "p2IntToHex phải được export trong __ZALO_TEST_HOOK__");
  assert.equal(typeof p2HexToInt, "function", "p2HexToInt phải được export trong __ZALO_TEST_HOOK__");
  assert.equal(p2IntToHex(0x3b82f6), "#3b82f6");
  assert.equal(p2IntToHex(0xff0000), "#ff0000");
  assert.equal(p2IntToHex(0), "#000000");
  assert.equal(p2IntToHex(0x00000f), "#00000f");
  assert.equal(p2IntToHex(NaN), "#000000");
  assert.equal(p2IntToHex(undefined), "#000000");
  assert.equal(p2IntToHex(-1), "#ffffff");
  assert.equal(p2IntToHex(0x12345678), "#345678");
  assert.equal(p2HexToInt(p2IntToHex(0x3b82f6)), 0x3b82f6);
  assert.equal(p2HexToInt("#ff0000"), 0xff0000);
});

test("L1b. renderP2Labels hiển thị đúng #3b82f6 trong input/badge và lưu giữ nguyên 0x3b82f6", async () => {
  const env = makeEnv({ get_labels: LABELS });
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Labels(box);
  await flushN(5);
  const firstRow = box.querySelectorAll(".crow")[0];
  assert.ok(firstRow, "có dòng nhãn đầu tiên");
  const colorIn = firstRow.querySelector('input[type="color"]');
  assert.ok(colorIn, "có input chọn màu");
  assert.equal(colorIn.value, "#3b82f6", "input màu phải hiển thị đúng #3b82f6 thay vì #900150");
  const badge = firstRow.querySelector(".vbadge");
  assert.ok(badge, "có badge màu");
  const badgeStyle = String((badge.style && badge.style.cssText) || badge.getAttribute("style") || "");
  assert.ok(badgeStyle.includes("background:#3b82f6"), "badge phải tô màu #3b82f6");
  buttonsNamed(firstRow, "Lưu tên/màu")[0].click();
  await flushN(5);
  const upd = svcCall(env, "update_conversation_label_item");
  assert.ok(upd, "đã gọi update_conversation_label_item");
  assert.equal(upd.body.color, 0x3b82f6, "lưu khi chưa đổi màu phải giữ nguyên 0x3b82f6");
});

test("M6a. normalizeBoardItem chuẩn hóa dạng lồng {boardType, data}, dạng phẳng, và dữ liệu hỏng", () => {
  const env = makeEnv({});
  const { normalizeBoardItem } = env.hooks;
  assert.equal(typeof normalizeBoardItem, "function", "normalizeBoardItem phải được export trong __ZALO_TEST_HOOK__");
  const plain = (v) => JSON.parse(JSON.stringify(v));

  const nestedPoll = normalizeBoardItem({
    boardType: 3,
    data: { poll_id: "42", question: "Họp mấy giờ?", options: [{ option_id: "a", content: "9h", votes: 1 }], closed: false, multi: true, num_vote: 1 },
  });
  assert.equal(nestedPoll.boardType, 3);
  assert.equal(nestedPoll.pollId, "42");
  assert.equal(nestedPoll.topicId, "42");
  assert.equal(nestedPoll.title, "Họp mấy giờ?");
  assert.equal(nestedPoll.hasOptions, true);
  assert.equal(nestedPoll.poll.poll_id, "42");
  assert.equal(nestedPoll.poll.multi, true);

  const nestedById = normalizeBoardItem({ boardType: 3, data: { id: 99, title: "Khảo sát" } });
  assert.equal(nestedById.boardType, 3);
  assert.equal(nestedById.pollId, "99");
  assert.equal(nestedById.topicId, "99");
  assert.equal(nestedById.title, "Khảo sát");
  assert.equal(nestedById.hasOptions, false);

  const nestedNote = normalizeBoardItem({ boardType: 0, data: { id: "7", title: "Nội quy" } });
  assert.equal(nestedNote.boardType, 0);
  assert.equal(nestedNote.pollId, null);
  assert.equal(nestedNote.topicId, "7");
  assert.equal(nestedNote.title, "Nội quy");
  assert.equal(nestedNote.poll, null);

  const flatPoll = normalizeBoardItem({ poll_id: "7", question: "Ăn gì?", options: "Cơm,Phở" });
  assert.equal(flatPoll.boardType, null);
  assert.equal(flatPoll.pollId, "7");
  assert.equal(flatPoll.title, "Ăn gì?");
  assert.equal(flatPoll.hasOptions, true);

  for (const bad of [null, undefined, 42, ["x"], "chuỗi"]) {
    const res = plain(normalizeBoardItem(bad));
    assert.equal(res.boardType, null);
    assert.equal(res.pollId, null);
    assert.equal(res.topicId, "");
    assert.equal(res.title, "");
    assert.equal(res.hasOptions, false);
    assert.equal(res.poll, null);
  }
  const badDataNull = normalizeBoardItem({ boardType: 3, data: null });
  assert.equal(badDataNull.boardType, 3);
  assert.equal(badDataNull.pollId, null);
  const badDataStr = normalizeBoardItem({ boardType: 3, data: "bad" });
  assert.equal(badDataStr.boardType, 3);
  assert.equal(badDataStr.pollId, null);
  const badOpts = normalizeBoardItem({ boardType: 3, data: { poll_id: "9", options: 42 } });
  assert.equal(badOpts.pollId, "9");
  assert.equal(badOpts.hasOptions, true);
});

test("M6b. renderP2Board hỗ trợ {boardType: 3, data}, CSV lồng, thiếu options (renderPollCard), boardType: 0, dạng phẳng, và dòng hỏng", async () => {
  const env = makeEnv({
    get_list_board: {
      data: [
        { boardType: 3, data: { poll_id: "100", question: "Poll lồng mảng?", options: [{ option_id: "a", content: "Phương án A", votes: 2 }], closed: false, multi: false, num_vote: 2 } },
        { boardType: 3, data: { poll_id: "101", question: "Poll lồng CSV?", options: "Bún,Miến", closed: false, multi: false, num_vote: 0 } },
        { boardType: 3, data: { poll_id: "102", question: "Poll thiếu options?" } },
        { boardType: 0, data: { id: "200", title: "Ghi chú lồng", createdAt: 1764520000 } },
        { poll_id: "103", question: "Poll phẳng?", options: [{ option_id: "p", content: "Phẳng OK", votes: 1 }], closed: false, multi: false, num_vote: 1 },
        null,
        42,
        { boardType: 3, data: null },
        { boardType: 3, data: "bad" },
        { boardType: 3, data: { poll_id: "9", options: 42 } },
      ],
    },
    get_todo_list: TODOS,
  }, {
    fetchHandler: (url) => {
      if (url.includes("/api/group/g1/polls")) {
        return {
          polls: [{
            poll_id: "102",
            question: "Poll tải thêm",
            options: [{ option_id: "x", content: "Lựa chọn tải thêm", votes: 4 }],
            closed: false,
            multi: false,
            num_vote: 4,
          }],
        };
      }
      return undefined;
    },
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  await env.hooks.renderP2Board(box);
  await flushN(10);

  assert.ok(box.textContent.includes("Poll lồng mảng?"), "hiện câu hỏi poll dạng lồng");
  assert.ok(box.textContent.includes("Phương án A"), "hiện lựa chọn poll dạng lồng");
  assert.ok(box.textContent.includes("Poll lồng CSV?"), "hiện câu hỏi poll CSV dạng lồng");
  assert.ok(box.textContent.includes("Bún"), "hiện lựa chọn Bún (CSV lồng)");
  assert.ok(box.textContent.includes("Miến"), "hiện lựa chọn Miến (CSV lồng)");
  assert.ok(env.fetchCalls.some((c) => c.url.includes("/api/group/g1/polls")), "poll thiếu options phải gọi renderPollCard (/api/group/g1/polls)");
  assert.ok(box.textContent.includes("Poll tải thêm"), "renderPollCard điền nội dung poll thiếu options");
  assert.ok(box.textContent.includes("Lựa chọn tải thêm"), "renderPollCard điền lựa chọn poll thiếu options");
  assert.ok(box.textContent.includes("Ghi chú lồng"), "hiện mục boardType: 0 dạng lồng");
  assert.ok(box.textContent.includes("Loại: 0"), "hiện đúng Loại: 0 từ boardType");
  assert.ok(box.textContent.includes("Poll phẳng?"), "dạng phẳng vẫn hoạt động");
  assert.ok(box.textContent.includes("Phẳng OK"), "lựa chọn dạng phẳng vẫn hoạt động");
  assert.ok(box.textContent.includes("Mua vé"), "todo vẫn chạy khi bảng tin có dữ liệu lồng và dòng hỏng");
});

test("M1. Hợp đồng UI -> svc_catalog.json: 4 nút Duyệt, Tạo nhãn, Tạo kịch bản, Tạo công việc khớp zca.builder + cases[1]", async () => {
  const captured = {};
  const env = makeEnv({
    get_pending_group_members: PENDING,
    get_labels: LABELS,
    get_auto_reply_list: AUTOREPLIES,
    get_list_board: { data: [] },
    get_todo_list: TODOS,
    review_pending_member_request: (body) => { captured.review_pending_member_request = body; return { ok: true }; },
    add_conversation_label: (body) => { captured.add_conversation_label = body; return { ok: true }; },
    create_auto_reply: (body) => { captured.create_auto_reply = body; return { ok: true }; },
    create_todo: (body) => { captured.create_todo = body; return { ok: true }; },
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");

  await env.hooks.renderP2Pending(box);
  await flushN(5);
  buttonsNamed(box, "Duyệt")[0].click();
  await flushN(5);

  await env.hooks.renderP2Labels(box);
  await flushN(5);
  const labelNameIn = box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tên nhãn mới");
  labelNameIn.value = "Đối tác";
  buttonsNamed(box, "Tạo nhãn")[0].click();
  await flushN(5);

  await env.hooks.renderP2AutoReply(box);
  await flushN(5);
  box.querySelector("textarea").value = "Chào bạn!";
  const timeIns = box.querySelectorAll('input[type="time"]');
  timeIns[0].value = "09:00";
  timeIns[1].value = "18:00";
  box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Phạm vi (scope)").value = "all";
  buttonsNamed(box, "Tạo kịch bản")[0].click();
  await flushN(5);

  await env.hooks.renderP2Board(box);
  await flushN(5);
  box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tiêu đề công việc").value = "Đặt phòng";
  box.querySelectorAll('input[type="datetime-local"]').find((i) => (i.getAttribute("aria-label") || "") === "Hạn hoàn thành").value = "2026-12-02T10:00";
  buttonsNamed(box, "Tạo công việc")[0].click();
  await flushN(5);

  for (const action of ["review_pending_member_request", "add_conversation_label", "create_auto_reply", "create_todo"]) {
    const body = captured[action];
    assert.ok(body && typeof body === "object", `${action} phải được gọi từ UI`);
    const meta = svcCatalog[action];
    assert.ok(meta && meta.zca, `svc_catalog.json phải có zca cho ${action}`);
    assert.equal(typeof meta.zca.builder, "string", `${action} phải có zca.builder trong svc_catalog.json`);
    assert.ok(meta.zca.builder.length > 0, `${action} zca.builder không được rỗng`);
    assert.ok(Array.isArray(meta.cases) && meta.cases.length >= 2, `${action} phải có cases[1] trong svc_catalog.json`);
    const caseInput = meta.cases[1] && meta.cases[1].input;
    assert.ok(caseInput && typeof caseInput === "object", `${action} cases[1].input phải là object`);
    const argNames = new Set((meta.zca.args || []).map((a) => a.name).filter((n) => n && n !== "key"));
    for (const reqArg of (meta.zca.args || []).filter((a) => a.required && a.name !== "key")) {
      assert.ok(Object.prototype.hasOwnProperty.call(body, reqArg.name), `${action} body từ UI thiếu arg bắt buộc ${reqArg.name}`);
      assert.ok(Object.prototype.hasOwnProperty.call(caseInput, reqArg.name), `${action} cases[1].input thiếu arg bắt buộc ${reqArg.name}`);
    }
    for (const key of Object.keys(body)) {
      if (key === "confirm") continue;
      assert.ok(argNames.has(key), `${action} body từ UI chứa khóa lạ ${key} không có trong zca.args`);
    }
    for (const key of Object.keys(caseInput)) {
      if (key === "confirm") continue;
      assert.ok(argNames.has(key), `${action} cases[1].input chứa khóa lạ ${key} không có trong zca.args`);
    }
  }

  const fixture = JSON.parse(read("tests/contract/p2-write-ui-requests.json"));
  const actual = await captureP2WriteUiRequests();
  assert.equal(actual.length, fixture.length, "Số ca UI phải khớp p2-write-ui-requests.json");
  for (let i = 0; i < fixture.length; i++) {
    assert.equal(actual[i].name, fixture[i].name, `case[${i}].name`);
    assert.equal(actual[i].action, fixture[i].action, `${fixture[i].name}.action`);
    assert.equal(actual[i].method, fixture[i].method, `${fixture[i].name}.method`);
    assert.equal(actual[i].path, fixture[i].path, `${fixture[i].name}.path`);
    assert.deepStrictEqual(actual[i].ui_body, fixture[i].ui_body, `${fixture[i].name}.ui_body`);
  }
});

function createFixedUtcDate(baseUtcMs) {
  const RealDate = Date;
  function FixedDate(...args) {
    if (!(this instanceof FixedDate)) {
      return new RealDate(baseUtcMs).toUTCString();
    }
    const ctorArgs = args.length === 0
      ? [baseUtcMs]
      : (args.length === 1 && typeof args[0] === "string" && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/.test(args[0]))
        ? [args[0] + ":00.000Z"]
        : args;
    return Reflect.construct(RealDate, ctorArgs, FixedDate);
  }
  Object.setPrototypeOf(FixedDate.prototype, RealDate.prototype);
  Object.setPrototypeOf(FixedDate, RealDate);
  FixedDate.prototype.setHours = function setHours(...args) {
    return RealDate.prototype.setUTCHours.apply(this, args);
  };
  FixedDate.now = () => baseUtcMs;
  FixedDate.UTC = RealDate.UTC;
  FixedDate.parse = RealDate.parse;
  return FixedDate;
}

async function captureP2WriteUiRequests(sourceOverride) {
  const env = makeEnv({
    get_pending_group_members: PENDING,
    get_labels: LABELS,
    get_auto_reply_list: AUTOREPLIES,
    get_list_board: { data: [] },
    get_todo_list: TODOS,
  }, {
    Date: createFixedUtcDate(Date.UTC(2026, 11, 2, 0, 0, 0)),
    appJs: sourceOverride,
  });
  env.hooks.S.groups = [{ id: "g1", name: "Nhóm Thử", type: "group" }];
  env.hooks.S.p2Group = "g1";
  const box = env.byId.get("svc-page");
  const captured = [];

  const recordNext = async (name, action, fn) => {
    const startIdx = env.fetchCalls.length;
    await fn();
    await flushN(5);
    const call = env.fetchCalls.slice(startIdx).find((c) => c.url.includes("/api/svc/" + action));
    assert.ok(call, `${name}: phải phát request tới /api/svc/${action}`);
    const parsedUrl = new URL(call.url, "http://localhost");
    captured.push({
      name,
      action,
      method: call.method,
      path: parsedUrl.pathname,
      ui_body: call.body,
    });
  };

  await env.hooks.renderP2Pending(box);
  await flushN(5);
  await recordNext("review_pending_approve", "review_pending_member_request", () => {
    buttonsNamed(box, "Duyệt")[0].click();
  });

  await env.hooks.renderP2Pending(box);
  await flushN(5);
  await recordNext("review_pending_reject", "review_pending_member_request", () => {
    buttonsNamed(box, "Từ chối")[0].click();
  });

  await env.hooks.renderP2Labels(box);
  await flushN(5);
  await recordNext("add_label_default_color", "add_conversation_label", () => {
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tên nhãn mới").value = "Đối tác";
    buttonsNamed(box, "Tạo nhãn")[0].click();
  });

  await recordNext("add_label_custom_color_and_emoji", "add_conversation_label", () => {
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tên nhãn mới").value = "VIP";
    box.querySelectorAll('input[type="color"]').find((i) => (i.getAttribute("aria-label") || "") === "Màu nhãn").value = "#ff0000";
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Emoji (không bắt buộc)").value = "⭐";
    buttonsNamed(box, "Tạo nhãn")[0].click();
  });

  await env.hooks.renderP2AutoReply(box);
  await flushN(5);
  await recordNext("create_auto_reply_basic", "create_auto_reply", () => {
    box.querySelector("textarea").value = "Chào bạn!";
    const timeIns = box.querySelectorAll('input[type="time"]');
    timeIns[0].value = "09:00";
    timeIns[1].value = "18:00";
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Phạm vi (scope)").value = "all";
    buttonsNamed(box, "Tạo kịch bản")[0].click();
  });

  await recordNext("create_auto_reply_with_uids", "create_auto_reply", () => {
    box.querySelector("textarea").value = "Nghỉ trưa";
    box.querySelectorAll('input[type="checkbox"]').find((i) => (i.getAttribute("aria-label") || "") === "Bật kịch bản").checked = false;
    const timeIns = box.querySelectorAll('input[type="time"]');
    timeIns[0].value = "12:00";
    timeIns[1].value = "13:30";
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Phạm vi (scope)").value = "1";
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "UID áp dụng (cách nhau bằng dấu phẩy, không bắt buộc)").value = "u1, u2";
    buttonsNamed(box, "Tạo kịch bản")[0].click();
  });

  await env.hooks.renderP2Board(box);
  await flushN(5);
  await recordNext("create_todo_minimal", "create_todo", () => {
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tiêu đề công việc").value = "Việc thử";
    buttonsNamed(box, "Tạo công việc")[0].click();
  });

  await recordNext("create_todo_full", "create_todo", () => {
    box.querySelectorAll('input[type="text"]').find((i) => (i.getAttribute("placeholder") || "") === "Tiêu đề công việc").value = "Đặt phòng";
    box.querySelector("#p2-todo textarea").value = "Phòng họp A";
    box.querySelectorAll('input[type="datetime-local"]').find((i) => (i.getAttribute("aria-label") || "") === "Hạn hoàn thành").value = "2026-12-02T10:00";
    const assignBox = box.querySelector("#p2-todo-assignees");
    assignBox.querySelectorAll("input")[0].value = "u10";
    buttonsNamed(box, "＋ Thêm người được giao")[0].click();
    assignBox.querySelectorAll("input")[1].value = "u20";
    buttonsNamed(box, "Tạo công việc")[0].click();
  });

  return captured;
}

test("M1b. Đột biến body UI (members: [it] -> members: []) phải làm đỏ kiểm tra hợp đồng", async () => {
  assert.ok(appJs.includes("members: [it]"), "static/zalo/app.js phải chứa 'members: [it]'");
  const fixture = JSON.parse(read("tests/contract/p2-write-ui-requests.json"));
  const mutated = await captureP2WriteUiRequests(appJs.replace("members: [it]", "members: []"));
  assert.deepStrictEqual(mutated[0].ui_body.payload.members, []);
  assert.throws(() => assert.deepStrictEqual(mutated[0].ui_body, fixture[0].ui_body));
});
