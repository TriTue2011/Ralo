// Kiểm thử WebUI cho My Documents (Cloud của tôi), Zalo Bot và Official Account đã xác thực.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appPath = path.join(ROOT, "static", "zalo", "app.js");
const cssPath = path.join(ROOT, "static", "zalo", "app.css");
const appSrc = fs.readFileSync(appPath, "utf8");
const cssSrc = fs.readFileSync(cssPath, "utf8");

function createTestApp(fetchHandler) {
  const byId = new Map();
  const requests = [];

  function makeTextNode(t) {
    const s = String(t);
    return { nodeType: 3, nodeValue: s, textContent: s, cloneNode: () => makeTextNode(s) };
  }

  function matchesSelector(el, sel) {
    if (!el || el.nodeType !== 1) return false;
    if (sel.includes(",")) return sel.split(",").some((p) => matchesSelector(el, p.trim()));
    if (sel.startsWith(".")) return el.classList.contains(sel.slice(1));
    if (sel.startsWith("#")) return el.id === sel.slice(1);
    if (sel === 'input[role="switch"]') return el.tagName === "INPUT" && el.getAttribute("role") === "switch";
    if (sel === 'input[type="search"]') return el.tagName === "INPUT" && el.getAttribute("type") === "search";
    if (sel.startsWith("[data-cat=")) return el.getAttribute("data-cat") === sel.slice(10, -1).replace(/['"]/g, "");
    return el.tagName === sel.toUpperCase();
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
      childNodes: children,
      listeners,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      scrollWidth: 100,
      clientWidth: 100,
      scrollLeft: 0,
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
        return children.map((c) => (c && c.textContent !== undefined && c.textContent !== null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        if (v !== "") children.push(makeTextNode(v));
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) { for (const fn of listeners[e.type] || []) fn.call(el, e); },
      click() { el.dispatchEvent({ type: "click", target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }); },
      append(...cs) {
        for (const c of cs) {
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType === 11) {
            for (const sub of c.children) { if (sub.nodeType === 1) sub.parentNode = sub.parentElement = el; children.push(sub); }
            c.children.length = 0;
          } else if (c.nodeType) {
            if (c.nodeType === 1) c.parentNode = c.parentElement = el;
            children.push(c);
          } else {
            children.push(makeTextNode(c));
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c === null || c === undefined || c === false) continue;
          const node = c.nodeType ? c : makeTextNode(c);
          if (node.nodeType === 1) node.parentNode = node.parentElement = el;
          children.unshift(node);
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith(rep) {
        if (el.id && rep && rep.id === el.id) byId.set(el.id, rep);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1, rep);
        }
      },
      after() {},
      remove() {
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
      },
      cloneNode(deep) {
        const copy = makeEl("", tag);
        copy.className = el.className;
        for (const [k, v] of Object.entries(attrs)) copy.setAttribute(k, v);
        if (deep) for (const c of children) copy.append(c.cloneNode ? c.cloneNode(true) : c);
        return copy;
      },
      focus() {},
      blur() {},
      closest(sel) {
        let cur = el;
        while (cur) { if (matchesSelector(cur, sel)) return cur; cur = cur.parentElement; }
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
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    byId.set(id, makeEl(id));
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
    fetch: async (url, opts = {}) => {
      const method = (opts && opts.method) || "GET";
      const body = opts && opts.body ? JSON.parse(opts.body) : null;
      requests.push({ url: String(url), method, body });
      const data = fetchHandler ? await fetchHandler(String(url), method, body) : {};
      return { ok: true, status: 200, json: async () => data };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: class {},
    CSS: { escape: (x) => String(x) },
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
      createTextNode: makeTextNode,
      createDocumentFragment: () => makeEl("", "#fragment"),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return chatHead;
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return bodyEl.querySelector(sel);
      },
      querySelectorAll: () => [],
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    confirm: () => true,
    prompt: (_m, d) => d || "",
    console,
    Map,
    Set,
    Date,
    Math,
    Number,
    String,
    Array,
    Object,
    JSON,
    Promise,
    Error,
    RegExp,
    encodeURIComponent,
    decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(appSrc, ctx, { filename: appPath });
  return { hooks, byId, bodyEl, requests, makeTextNode };
}

function seedSpecialDataset(hooks) {
  hooks.S.uid = "u-self-1";
  hooks.S.send2meId = "900000001";
  hooks.S.pins = new Set();
  hooks.S.unpinnedLocal = new Set();
  hooks.S.contactsMeta = { ok: true };
  hooks.S.friends = [
    {
      id: "900000001",
      type: "user",
      name: "My Documents",
      avatar: "",
      account_kind: "cloud",
      is_cloud: true,
      verified: true,
      description: "Cloud của tôi · Lưu trữ tài liệu & ghi chú",
    },
    {
      id: "800000001",
      type: "user",
      name: "Trợ lý Zalo Bot",
      avatar: "",
      account_kind: "bot",
      is_bot: true,
      is_oa: true,
      verified: true,
      description: "Bot hỗ trợ tự động đã xác thực",
    },
    {
      id: "800000002",
      type: "user",
      name: "Dịch vụ Công OA",
      avatar: "",
      account_kind: "oa",
      is_oa: true,
      verified: true,
      description: "Cổng thông tin chính thức",
    },
    {
      id: "u-friend-1",
      type: "user",
      name: "Trà My",
      avatar: "",
    },
    {
      id: "u-friend-2",
      type: "user",
      name: "An Bình",
      avatar: "",
    },
  ];
  hooks.S.groups = [
    { id: "g-1", type: "group", name: "Nhóm Dự Án", avatar: "", member_ids: ["u-self-1", "u-friend-1"] },
  ];
  hooks.S.conv = {
    "user|900000001": {
      thread_type: "user",
      thread_id: "900000001",
      name: "",
      last_text: "",
      last_ts: 100,
      unread: 0,
      stranger: true,
      count: 0,
      is_cloud: true,
      account_kind: "cloud",
      verified: true,
    },
    "user|u-friend-2": {
      thread_type: "user",
      thread_id: "u-friend-2",
      name: "An Bình",
      last_text: "Tin mới nhất",
      last_ts: 9999999999,
      unread: 1,
      stranger: false,
      count: 3,
    },
    "user|u-stranger-1": {
      thread_type: "user",
      thread_id: "u-stranger-1",
      name: "Khách lạ",
      last_text: "Xin chào",
      last_ts: 5000,
      unread: 1,
      stranger: true,
      count: 1,
    },
  };
}

test("1. My Documents ghim đầu danh sách kể cả khi count === 0, có .av-cloud & .vbadge, không bao giờ hiện 'Người lạ'", () => {
  const { hooks, byId } = createTestApp();
  seedSpecialDataset(hooks);
  hooks.S.tab = "chats";
  hooks.S.kind = "all";
  hooks.S.filter.chats = "all";
  hooks.S.q = "";

  hooks.renderChips();
  const chips = byId.get("chips").querySelectorAll(".chip");
  assert.equal(chips.length, 5, "giữ nguyên 5 chip danh mục");
  assert.deepEqual(chips.map((c) => c.getAttribute("data-cat")), ["all", "unread", "user", "group", "stranger"]);

  hooks.renderList();
  const listEl = byId.get("list");
  assert.equal(listEl.children.length, 3, "hiện đủ My Documents (count=0), An Bình và Khách lạ");

  const firstRow = listEl.children[0].querySelector(".row");
  assert.ok(firstRow.textContent.includes("My Documents"), "dòng đầu tiên là My Documents");
  assert.ok(firstRow.textContent.includes("📌"), "My Documents được ghim mặc định");
  assert.equal(firstRow.querySelectorAll(".pill.warn").length, 0, "My Documents không hiện nhãn Người lạ");

  const av = firstRow.querySelector(".av");
  assert.ok(av, "có phần tử gốc .av");
  assert.ok(av.classList.contains("av-cloud"), "My Documents dùng .av-cloud");
  assert.ok(av.classList.contains("av-verified"), "My Documents có .av-verified");
  assert.ok(av.querySelector(".vbadge"), "My Documents có .vbadge");

  // Lọc theo 'Người lạ' không được chứa My Documents
  hooks.S.kind = "stranger";
  hooks.renderList();
  assert.equal(listEl.children.length, 1);
  assert.ok(listEl.children[0].textContent.includes("Khách lạ"));

  // displayName fallback không trả về 'Bạn' hay 'Người lạ'
  hooks.S.friends = [];
  assert.equal(hooks.displayName({ id: "900000001", type: "user", stranger: true }), "My Documents");
  assert.equal(hooks.displayName({ id: "b1", type: "user", is_bot: true, stranger: true }), "Zalo Bot");
  assert.equal(hooks.displayName({ id: "o1", type: "user", is_oa: true, stranger: true }), "Official Account");

  // CSS có đầy đủ các lớp đặc biệt và quy tắc tương phản/bố cục chuẩn
  assert.match(cssSrc, /\.av\.av-cloud\s*\{[^}]*#237ef2/);
  assert.match(cssSrc, /\.av\.av-bot\s*\{/);
  assert.match(cssSrc, /\.av\.av-verified\s*\{/);
  assert.match(cssSrc, /\.vbadge\s*\{[^}]*#c97800/);
  assert.match(cssSrc, /:root\[data-theme="contrast"\]\s*\.vbadge\s*\{[^}]*#8a4b00/);
  assert.match(cssSrc, /\.imembers\s*\{[^}]*padding:\s*2px/);
  assert.match(cssSrc, /\.av\.mosaic\s*>\s*\.av\s*\.vbadge\s*\{/);
  assert.match(cssSrc, /\.crow\s+\.cmeta\s*\{/);
  assert.match(cssSrc, /html\[data-bp="phone"\]\s*\.info-top\s*\.av\.xl\s*\.vbadge\s*\{/);
});

test("2. Tìm 'my' xếp My Documents trước 'Trà My'; tìm 'bot' hiện Bot/OA với .vbadge và mô tả", () => {
  const { hooks, byId } = createTestApp();
  seedSpecialDataset(hooks);
  hooks.S.tab = "chats";
  hooks.S.kind = "all";
  hooks.S.filter.chats = "all";

  // Trường hợp chưa có trong S.conv (chỉ có trong danh bạ): 'my' vẫn xếp My Documents trước Trà My
  delete hooks.S.conv["user|900000001"];
  hooks.S.q = "my";
  hooks.renderList();
  const myRows = byId.get("list").querySelectorAll(".row");
  assert.equal(myRows.length, 2, "tìm 'my' ra My Documents và Trà My trong danh bạ");
  assert.ok(myRows[0].textContent.includes("My Documents"), "My Documents đứng đầu trước Trà My");
  assert.ok(myRows[1].textContent.includes("Trà My"));

  // Tìm 'bot' hiện các Bot/OA đã xác thực kèm .vbadge và mô tả
  hooks.S.q = "bot";
  hooks.renderList();
  const botRows = byId.get("list").querySelectorAll(".row");
  assert.ok(botRows.length >= 1);
  const botRow = botRows[0];
  assert.ok(botRow.textContent.includes("Trợ lý Zalo Bot"));
  assert.ok(botRow.textContent.includes("Bot hỗ trợ tự động đã xác thực"));
  const botAv = botRow.querySelector(".av");
  assert.ok(botAv.classList.contains("av-bot"));
  assert.ok(botAv.classList.contains("av-verified"));
  assert.ok(botAv.querySelector(".vbadge"));
});

async function flushAsync(predicate, maxTurns = 40) {
  for (let i = 0; i < maxTurns; i++) {
    await Promise.resolve();
    if (typeof predicate === "function" && predicate()) return;
  }
}

function findSwitchByLabel(container, labelText) {
  for (const row of container.querySelectorAll(".irow")) {
    if (row.textContent.includes(labelText)) {
      const sw = row.querySelector('input[role="switch"]');
      if (sw) return sw;
    }
  }
  return null;
}

test("3. Mở My Documents hoặc Bot/OA ẩn nút gọi, đặt #chat-sub chuẩn, ẩn gọi/nhóm trong Info và gửi tin nhắn", async () => {
  let failPin = false;
  const { hooks, byId, bodyEl, requests, makeTextNode } = createTestApp(async (url, method, body) => {
    if (url.includes("/history")) return { messages: [] };
    if (url.includes("/api/file/list")) return { files: [] };
    if (url.includes("/reactions")) return { reactions: {} };
    if (url.includes("/send")) {
      return {
        message: {
          id: "m-sent-1",
          sender_id: "u-self-1",
          direction: "out",
          kind: "text",
          text: body.message,
          time: 1700000100,
        },
      };
    }
    if (url.includes("/api/svc/set_pinned_conversation")) {
      if (failPin) return { error: "pin failed" };
      return { ok: true, data: {} };
    }
    if (url.includes("/api/svc/get_pin_conversations")) return { data: [] };
    if (url.includes("/api/svc/get_mute")) return { data: {} };
    if (url.includes("/api/svc/get_hidden_conversations")) return { data: { threads: [] } };
    if (url.includes("/api/svc/get_block_list")) return { data: { profiles: [] } };
    return { data: {} };
  });
  seedSpecialDataset(hooks);

  const cloudRow = hooks.S.friends[0];
  hooks.openThread(cloudRow);
  assert.equal(byId.get("btn-call").hidden, true, "My Documents ẩn #btn-call");
  assert.equal(byId.get("btn-video").hidden, true, "My Documents ẩn #btn-video");
  assert.ok(byId.get("chat-sub").textContent.includes("Cloud của tôi"), "#chat-sub hiển thị Cloud của tôi");
  assert.ok(byId.get("chat-av").classList.contains("av-cloud"));

  // Kiểm tra renderInfo + buildExtras cho My Documents
  const infoEl = byId.get("info");
  hooks.S.xi = null;
  hooks.renderInfo();
  await flushAsync(() => infoEl.querySelectorAll(".irow").length >= 3);
  assert.ok(infoEl.querySelector(".info-sub").textContent.includes("Cloud của tôi"));
  const infoActsText = infoEl.querySelectorAll(".iact").map((b) => b.textContent).join("|");
  assert.equal(infoActsText.includes("Gọi thoại"), false, "Info của My Documents không có Gọi thoại");
  assert.equal(infoActsText.includes("Gọi video"), false, "Info của My Documents không có Gọi video");
  assert.equal(infoActsText.includes("Tạo nhóm"), false, "Info của My Documents không có Tạo nhóm");
  assert.equal(infoActsText.includes("Xem trang cá nhân"), false, "Info của My Documents không có Xem trang cá nhân");
  assert.ok(infoActsText.includes("Đồng bộ Cloud"), "Info của My Documents có Đồng bộ Cloud");
  const extraText = infoEl.querySelector(".ixtra").textContent;
  assert.equal(extraText.includes("Nhóm chung"), false, "My Documents không hiện Nhóm chung");
  assert.equal(extraText.includes("Chặn"), false, "My Documents không hiện Chặn");
  assert.equal(requests.some((r) => r.url.includes("get_block_list")), false, "My Documents không gọi get_block_list");

  // Mục 'Ghim hội thoại' đã chuyển từ Info sang menu ngữ cảnh hội thoại (openConvContextMenu)
  assert.equal(extraText.includes("Ghim hội thoại"), false, "Info không còn mục Ghim hội thoại (chuyển sang menu hội thoại)");
  assert.equal(hooks.isPinnedConv(hooks.S.conv["user|900000001"]), true, "My Documents ban đầu đang được ghim");

  // Khi API lỗi phải giữ nguyên trạng thái ghim và không cập nhật S.unpinnedLocal
  hooks.openConvContextMenu(cloudRow);
  const dlg1 = bodyEl.querySelector(".conv-ctx-dlg");
  assert.ok(dlg1, "mở được menu hội thoại My Documents");
  const unpinBtn1 = dlg1.querySelectorAll(".conv-ctx-item").find((b) => b.textContent.includes("Bỏ ghim hội thoại"));
  assert.ok(unpinBtn1, "menu hội thoại có nút Bỏ ghim hội thoại");
  failPin = true;
  unpinBtn1.click();
  await flushAsync(() => byId.get("toast").textContent.includes("Không thực hiện được"));
  assert.equal(hooks.S.unpinnedLocal.has("user|900000001"), false, "lỗi API không được thay đổi S.unpinnedLocal");
  assert.equal(hooks.isPinnedConv(hooks.S.conv["user|900000001"]), true, "lỗi API giữ nguyên trạng thái ghim");

  // Khi API thành công mới thêm vào S.unpinnedLocal
  failPin = false;
  hooks.openConvContextMenu(cloudRow);
  const dlg2 = bodyEl.querySelector(".conv-ctx-dlg");
  assert.ok(dlg2);
  const unpinBtn2 = dlg2.querySelectorAll(".conv-ctx-item").find((b) => b.textContent.includes("Bỏ ghim hội thoại"));
  assert.ok(unpinBtn2);
  unpinBtn2.click();
  await flushAsync(() => hooks.S.unpinnedLocal.has("user|900000001"));
  assert.equal(hooks.S.unpinnedLocal.has("user|900000001"), true, "API thành công mới thêm vào S.unpinnedLocal");
  assert.equal(hooks.isPinnedConv(hooks.S.conv["user|900000001"]), false);

  // Gửi tin nhắn văn bản tới My Documents
  const msgIn = byId.get("msg-in");
  msgIn.replaceChildren(makeTextNode("Ghi chú tài liệu quan trọng"));
  await hooks.sendText();
  const sendReq = requests.find((r) => r.url.includes("/api/thread/900000001/send") && r.method === "POST");
  assert.ok(sendReq, "gửi POST /api/thread/900000001/send");
  assert.equal(sendReq.body.type, "user");
  assert.equal(sendReq.body.message, "Ghi chú tài liệu quan trọng");

  // Mở Zalo Bot
  const botRow = hooks.S.friends[1];
  hooks.openThread(botRow);
  assert.equal(byId.get("btn-call").hidden, true, "Zalo Bot ẩn #btn-call");
  assert.equal(byId.get("btn-video").hidden, true, "Zalo Bot ẩn #btn-video");
  assert.ok(byId.get("chat-sub").textContent.includes("Zalo Bot · Đã xác thực"));

  // Mở OA và kiểm tra toggle chặn gọi block_o_a (chọn theo nhãn .irow)
  const oaRow = hooks.S.friends[2];
  hooks.openThread(oaRow);
  assert.ok(byId.get("chat-sub").textContent.includes("Official Account · Đã xác thực"));
  hooks.S.xi = null;
  hooks.renderInfo();
  await flushAsync(() => findSwitchByLabel(infoEl, "Chặn tài khoản này") !== null);
  const blockSwitch = findSwitchByLabel(infoEl, "Chặn tài khoản này");
  assert.ok(blockSwitch, "tìm thấy công tắc Chặn tài khoản này theo nhãn");
  blockSwitch.checked = true;
  blockSwitch.dispatchEvent({ type: "change", target: blockSwitch });
  await flushAsync(() => requests.some((r) => r.url.includes("/api/svc/block_o_a")));
  const blockReq = requests.find((r) => r.url.includes("/api/svc/block_o_a"));
  assert.ok(blockReq, "chặn OA gọi /api/svc/block_o_a");
  assert.equal(blockReq.body.oaId, "800000002");
});

test("4. Danh bạ hiện mục 'Đã xác thực' trước chữ cái A-Z và contactMenu bỏ nút gọi cho tài khoản đặc biệt", async () => {
  const { hooks, byId, bodyEl } = createTestApp();
  seedSpecialDataset(hooks);
  hooks.S.tab = "contacts";
  hooks.S.cmenu = "friends";
  hooks.S.q = "";

  await hooks.renderContactsPage();
  const page = byId.get("contacts-page");
  const letters = page.querySelectorAll(".letter").map((el) => el.textContent);
  assert.equal(letters[0], "Đã xác thực", "mục 'Đã xác thực' xuất hiện đầu tiên trước A-Z");
  assert.ok(letters.slice(1).includes("A"));
  assert.ok(letters.slice(1).includes("T"));

  const crows = page.querySelectorAll(".crow");
  assert.ok(crows[0].textContent.includes("My Documents"), "Cloud đứng đầu trong mục Đã xác thực");

  // Bấm nút tuỳ chọn ở hàng đầu tiên (My Documents) để mở contactMenu
  const moreBtn = crows[0].querySelector("button");
  moreBtn.click();
  const pop = bodyEl.querySelector(".pop");
  assert.ok(pop, "popup contactMenu được tạo");
  const menuText = pop.textContent;
  assert.ok(menuText.includes("Nhắn tin"));
  assert.equal(menuText.includes("Gọi thoại"), false, "contactMenu ẩn Gọi thoại cho My Documents");
  assert.equal(menuText.includes("Gọi video"), false, "contactMenu ẩn Gọi video cho My Documents");
});

test("5. syncCloudHistory gọi ?sync=1 và gộp tin từ server vào S.msgs; bỏ ghim/ghim lại cập nhật isPinnedConv", async () => {
  const { hooks, byId, requests } = createTestApp(async (url) => {
    if (url.includes("/history") && url.includes("sync=1")) {
      return {
        messages: [
          {
            id: "srv-1",
            global_msg_id: "5001",
            sender_id: "u-self-1",
            direction: "out",
            kind: "text",
            text: "Tài liệu đồng bộ từ server",
            time: 1700000200,
          },
        ],
        has_more: false,
        next_offset: 1,
        synced_count: 1,
      };
    }
    if (url.includes("/history")) return { messages: [] };
    if (url.includes("/api/file/list")) return { files: [] };
    if (url.includes("/reactions")) return { reactions: {} };
    if (url.includes("/api/svc/set_pinned_conversation")) return { ok: true, data: {} };
    if (url.includes("/api/svc/get_pin_conversations")) return { data: [] };
    return { data: {} };
  });
  seedSpecialDataset(hooks);

  const cloudRow = hooks.S.friends[0];
  hooks.openThread(cloudRow);
  await hooks.syncCloudHistory(cloudRow);

  assert.ok(requests.some((r) => r.url.includes("/api/thread/900000001/history") && r.url.includes("sync=1")), "đã gọi ?sync=1");
  assert.equal(hooks.S.msgs.length, 1);
  assert.equal(hooks.S.msgs[0].text, "Tài liệu đồng bộ từ server");
  assert.ok(byId.get("toast").textContent.includes("Đã đồng bộ 1 tin nhắn từ máy chủ"));

  // Gọi sync lần 2 với older=true kèm before_global_msg_id=5001
  await hooks.syncCloudHistory(cloudRow, true);
  assert.ok(requests.some((r) => r.url.includes("before_global_msg_id=5001")), "truyền before_global_msg_id khi sync older");

  // Kiểm tra bật/tắt ghim cục bộ cho My Documents + loadContacts giữ metadata đặc biệt
  const conv = hooks.S.conv["user|900000001"];
  assert.equal(hooks.isPinnedConv(conv), true, "mặc định My Documents được ghim");
  hooks.S.unpinnedLocal.add("user|900000001");
  assert.equal(hooks.isPinnedConv(conv), false, "sau khi bỏ ghim cục bộ isPinnedConv là false");
  hooks.S.unpinnedLocal.delete("user|900000001");
  assert.equal(hooks.isPinnedConv(conv), true, "sau khi ghim lại isPinnedConv là true");
});

test("6. loadContacts giữ nguyên send2me_id, account_kind, is_cloud, is_oa, is_bot, verified, description", async () => {
  const { hooks } = createTestApp(async (url) => {
    if (url.includes("/api/contacts")) {
      return {
        send2me_id: "7770001",
        friends: {
          rows: [
            { id: "7770001", name: "My Documents", account_kind: "cloud", is_cloud: true, verified: true, description: "Cloud của tôi" },
            { id: "7770002", name: "Helper Bot", account_kind: "bot", is_bot: true, is_oa: true, verified: true, description: "Trợ lý AI" },
          ],
        },
        groups: { rows: [] },
      };
    }
    return {};
  });
  await hooks.loadContacts(false);
  assert.equal(hooks.S.send2meId, "7770001");
  assert.equal(hooks.S.friends.length, 2);
  assert.equal(hooks.isCloudRow(hooks.S.friends[0]), true);
  assert.equal(hooks.isVerifiedRow(hooks.S.friends[0]), true);
  assert.equal(hooks.S.friends[0].description, "Cloud của tôi");
  assert.equal(hooks.isBotRow(hooks.S.friends[1]), true);
  assert.equal(hooks.isOaRow(hooks.S.friends[1]), true);
  assert.equal(hooks.S.friends[1].description, "Trợ lý AI");
});

test("7. boot() đặt lại S.send2meId, S.unpinnedLocal, S.pins khi chuyển tài khoản", async () => {
  let activeUid = "u-acc-1";
  const { hooks } = createTestApp(async (url) => {
    if (url.includes("/api/app/status")) return { logged_in: true, desktop: "" };
    if (url.includes("/api/status")) return { login: false, uid: activeUid };
    if (url.includes("/api/accounts")) return { accounts: [] };
    return {};
  });
  await flushAsync();
  hooks.S.uid = "u-acc-1";
  hooks.S.send2meId = "900000001";
  hooks.S.unpinnedLocal.add("user|900000001");
  hooks.S.pins.add("user|u-friend-1");

  activeUid = "u-acc-2";
  await hooks.boot();
  assert.equal(hooks.S.uid, "u-acc-2");
  assert.equal(hooks.S.send2meId, "");
  assert.equal(hooks.S.unpinnedLocal.size, 0);
  assert.equal(hooks.S.pins.size, 0);
});

test("8. loadConversations cập nhật S.send2meId; strangerList và onMessageEvent loại trừ Cloud/Bot/OA", async () => {
  const { hooks, byId } = createTestApp(async (url) => {
    if (url.includes("/api/conversations")) {
      return {
        send2me_id: "900000001",
        threads: [
          { thread_type: "user", thread_id: "900000001", name: "", stranger: true, incoming_count: 2, unread: 1, count: 2, last_ts: 200 },
          { thread_type: "user", thread_id: "800000001", name: "Bot", is_bot: true, stranger: true, incoming_count: 3, unread: 1, count: 3, last_ts: 300 },
          { thread_type: "user", thread_id: "u-stranger-2", name: "Người ngoài", stranger: true, incoming_count: 1, unread: 1, count: 1, last_ts: 400 },
        ],
      };
    }
    if (url.includes("/api/svc/get_pin_conversations")) return { data: [] };
    if (url.includes("/api/svc/get_hidden_conversations")) return { data: { threads: [] } };
    return {};
  });

  await hooks.loadConversations();
  assert.equal(hooks.S.send2meId, "900000001");
  const strangers = hooks.strangerList();
  assert.equal(strangers.length, 1);
  assert.equal(strangers[0].thread_id, "u-stranger-2");

  // onMessageEvent cho Cloud không được hiện toast 'Người lạ nhắn' hay đánh dấu stranger
  byId.get("toast").textContent = "";
  hooks.onMessageEvent({
    thread_type: "user",
    thread_id: "900000001",
    stranger: true,
    msg: { id: "m-cloud-1", sender_id: "900000001", direction: "in", kind: "text", text: "Ghi chú mới", time: 1700000500 },
  });
  assert.equal(byId.get("toast").textContent.includes("Người lạ nhắn"), false);
  assert.equal(hooks.S.conv["user|900000001"].stranger, false);
});

test("9. syncCloudHistory xử lý lỗi, khoá inflight S.syncingCloud, bỏ qua thread cũ, giữ hasMore khi !older và khôi phục cuộn", async () => {
  let resolveSlow = null;
  let mode = "ok";
  let msgsBox = null;
  const { hooks, byId, requests } = createTestApp(async (url) => {
    if (url.includes("/history") && url.includes("sync=1")) {
      if (mode === "throw") throw new Error("network down");
      if (mode === "slow") {
        return await new Promise((r) => { resolveSlow = r; });
      }
      if (mode === "older") {
        return {
          messages: [{ id: "old-1", global_msg_id: "4000", sender_id: "u-self-1", direction: "out", kind: "text", text: "Tin cũ hơn", time: 1700000050 }],
          has_more: true,
          next_offset: 2,
          synced_count: 1,
        };
      }
      return {
        messages: [{ id: "new-1", global_msg_id: "5001", sender_id: "u-self-1", direction: "out", kind: "text", text: "Tin mới", time: 1700000300 }],
        has_more: false,
        next_offset: 1,
        synced_count: 1,
      };
    }
    if (url.includes("/history")) return { messages: [] };
    if (url.includes("/api/file/list")) return { files: [] };
    if (url.includes("/reactions")) return { reactions: {} };
    return {};
  });
  seedSpecialDataset(hooks);
  msgsBox = byId.get("msgs");

  const cloudRow = hooks.S.friends[0];
  const friendRow = hooks.S.friends[3];
  hooks.openThread(cloudRow);
  await flushAsync();

  // !older không ghi đè S.hasMore / S.nextOffset
  hooks.S.hasMore = true;
  hooks.S.nextOffset = 7;
  mode = "ok";
  await hooks.syncCloudHistory(cloudRow, false);
  await flushAsync();
  assert.equal(hooks.S.hasMore, true, "!older giữ nguyên S.hasMore");
  assert.equal(hooks.S.nextOffset, 7, "!older giữ nguyên S.nextOffset");

  // Bỏ qua global_msg_id="0" khi tìm before_global_msg_id và khôi phục scrollTop khi older=true
  hooks.S.hasMore = false;
  hooks.S.msgs.unshift({ _id: "tmp-0", id: "0", global_msg_id: "0", _t: 1700000000, kind: "text", text: "placeholder" });
  hooks.renderMsgs();
  msgsBox.scrollHeight = 300;
  msgsBox.scrollTop = 10;
  const origReplaceChildren = msgsBox.replaceChildren.bind(msgsBox);
  let growOnRender = true;
  msgsBox.replaceChildren = (...args) => {
    origReplaceChildren(...args);
    if (growOnRender) {
      msgsBox.scrollHeight = 440;
      growOnRender = false;
    }
  };
  mode = "older";
  await hooks.syncCloudHistory(cloudRow, true);
  const olderReq = requests.find((r) => r.url.includes("sync=1") && r.url.includes("before_global_msg_id="));
  assert.ok(olderReq, "gửi before_global_msg_id khi older=true");
  assert.equal(olderReq.url.includes("before_global_msg_id=0"), false, "không dùng global_msg_id='0'");
  assert.ok(olderReq.url.includes("before_global_msg_id=5001"), "dùng global_msg_id hợp lệ tiếp theo");
  assert.equal(hooks.S.hasMore, true, "older=true cập nhật S.hasMore");
  assert.equal(hooks.S.nextOffset, 2, "older=true cập nhật S.nextOffset");
  assert.equal(msgsBox.scrollTop, 150, "khôi phục scrollTop = newHeight(440) - prevH(300) + prevTop(10)");

  // Lỗi mạng phải báo toast và đặt lại S.syncingCloud = false
  mode = "throw";
  await hooks.syncCloudHistory(cloudRow, true);
  assert.equal(hooks.S.syncingCloud, false);
  assert.ok(byId.get("toast").textContent.includes("Không đồng bộ được"));

  // Khoá inflight S.syncingCloud chặn gọi trùng và bỏ qua phản hồi nếu đã đổi thread
  hooks.S.hasMore = false;
  hooks.renderMsgs();
  mode = "slow";
  const reqCountBefore = requests.length;
  const p1 = hooks.syncCloudHistory(cloudRow, true);
  assert.equal(hooks.S.syncingCloud, true);
  const btnWhileSync = msgsBox.querySelector(".load-more-btn");
  assert.ok(btnWhileSync && btnWhileSync.disabled === true, "nút tải thêm bị khoá khi đang đồng bộ");
  await hooks.syncCloudHistory(cloudRow, true);
  assert.equal(requests.filter((r) => r.url.includes("sync=1")).length, requests.slice(0, reqCountBefore).filter((r) => r.url.includes("sync=1")).length + 1, "không gửi thêm request khi đang syncingCloud");

  hooks.openThread(friendRow);
  const msgCountInFriend = hooks.S.msgs.length;
  resolveSlow({
    messages: [{ id: "stale-1", sender_id: "u-self-1", direction: "out", kind: "text", text: "Tin cũ của thread khác", time: 1700000400 }],
    has_more: false,
    next_offset: 99,
  });
  await p1;
  assert.equal(hooks.S.syncingCloud, false);
  assert.equal(hooks.S.msgs.length, msgCountInFriend, "bỏ qua tin đồng bộ nếu đã chuyển thread");
});

test("10. refreshPeople cập nhật #chat-sub & ẩn nút gọi khi metadata Bot/Cloud tới muộn; startCall từ chối tài khoản đặc biệt", async () => {
  const { hooks, byId, requests } = createTestApp(async () => ({ data: {} }));
  hooks.S.uid = "u-self-1";
  hooks.S.friends = [];
  hooks.S.groups = [];
  hooks.S.conv = {};

  // Mở thread lúc chưa có metadata đặc biệt
  hooks.openThread({ id: "800000009", type: "user", name: "800000009" });
  assert.equal(byId.get("btn-call").hidden, false);
  assert.equal(byId.get("btn-video").hidden, false);

  // Sau đó danh bạ & hội thoại tải về metadata Bot
  hooks.S.friends = [{ id: "800000009", type: "user", name: "Trợ lý Muộn", account_kind: "bot", is_bot: true, is_oa: true, verified: true }];
  hooks.S.conv["user|800000009"] = { thread_type: "user", thread_id: "800000009", description: "Mô tả muộn" };
  hooks.refreshPeople();

  assert.equal(byId.get("btn-call").hidden, true, "refreshPeople ẩn #btn-call cho Bot");
  assert.equal(byId.get("btn-video").hidden, true, "refreshPeople ẩn #btn-video cho Bot");
  assert.ok(byId.get("chat-sub").textContent.includes("Zalo Bot · Đã xác thực"), "refreshPeople cập nhật #chat-sub");
  assert.equal(hooks.S.cur.description, "Mô tả muộn", "refreshPeople gộp metadata từ cả S.friends và S.conv");

  const reqBeforeCall = requests.length;
  await hooks.startCall(false);
  await hooks.startCall(true);
  assert.equal(requests.length, reqBeforeCall, "startCall không gọi API khi S.cur là tài khoản đặc biệt");
});

test("11. avatar() chặn URL nguy hiểm qua safeUrl và giữ .vbadge khi ảnh lỗi", () => {
  const { hooks } = createTestApp();
  assert.equal(hooks.safeUrl("javascript:alert(1)"), "");

  const unsafeAv = hooks.avatar({ id: "800000002", type: "user", name: "OA Test", avatar: "javascript:alert(1)", is_oa: true, verified: true });
  assert.equal(unsafeAv.querySelector("img"), null, "không tạo <img> với javascript: URL");
  assert.ok(unsafeAv.querySelector(".vbadge"), "vẫn giữ .vbadge khi avatar không hợp lệ");

  const validAv = hooks.avatar({ id: "800000002", type: "user", name: "OA Test", avatar: "https://example.com/oa.png", is_oa: true, verified: true });
  const img = validAv.querySelector("img");
  assert.ok(img, "tạo <img> với https:// URL hợp lệ");
  img.dispatchEvent({ type: "error" });
  assert.equal(validAv.querySelector("img"), null, "xoá <img> khi tải ảnh lỗi");
  assert.ok(validAv.textContent.includes("OT"), "fallback về chữ cái đầu tên");
  assert.ok(validAv.querySelector(".vbadge"), "giữ nguyên .vbadge sau khi fallback ảnh lỗi");
});

test("12. Tìm kiếm tìm được My Documents/Bot/OA theo nhãn đặc biệt kể cả khi name rỗng", () => {
  const { hooks, byId } = createTestApp();
  hooks.S.uid = "u-self-1";
  hooks.S.send2meId = "900000001";
  hooks.S.friends = [
    { id: "900000001", type: "user", name: "", is_cloud: true, account_kind: "cloud", verified: true },
    { id: "800000001", type: "user", name: "", is_bot: true, is_oa: true, account_kind: "bot", verified: true },
    { id: "800000002", type: "user", name: "", is_oa: true, account_kind: "oa", verified: true },
  ];
  hooks.S.conv = {};
  hooks.S.tab = "chats";
  hooks.S.q = "official";
  hooks.renderList();
  const rows = byId.get("list").querySelectorAll(".row");
  assert.equal(rows.length, 1);
  assert.ok(rows[0].textContent.includes("Official Account"));
});
