// Kiểm thử tab Dịch vụ Ralo & trạng thái kiểm chứng:
// 1. HTML (static/zalo/index.html): không còn chuỗi cứng "Dịch vụ (96)" hay "96 dịch vụ", có #svc-title.
// 2. Dữ liệu (src/rest/svc_kiem_chung.json): đủ 327 khoá khớp svc_actions.txt và svc_catalog.json, đúng số lượng 8 nhóm trạng thái (40 da_kiem_chung, 24 noi_san, 54 moi_lam, 71 chua_kiem_chung, 124 co_tac_dung_chua_kiem, 3 manual, 6 zalo_404_bo, 5 loi_*), svc_catalog.json còn 3 manual.
// 3. Rust (src/rest/info_api.rs): nạp svc_kiem_chung.json, giữ hợp đồng supported == 9, xuất kiem_chung, kiem_chung_meta, 8 bộ đếm kiem_chung_counts (manual == 3, moi_lam == 54), service_fields và 18 nhóm.
// 4. app.js thật trong VM — Phân nhóm mục đích & ẩn/hiện dịch vụ 404 (#svc-show-dead), kiểm tra 24 noi_san, 54 moi_lam, 3 manual ("đang làm"); mặc định ẩn thêm 197 dịch vụ nâng cao (doanh_nghiep + có tác dụng) -> 124 thẻ .svc.
// 10. app.js thật trong VM — Chế độ Nâng cao (#svc-advanced): mặc định ẩn 197 dịch vụ nâng cao, bật lên hiện đủ 321 (327 khi bật cả #svc-show-dead).
// 5. app.js thật trong VM — Tiêu đề nhóm thu gọn được (.svc-grp-head), bộ đếm đã kiểm chứng & thứ tự xếp hạng trạng thái.
// 6. app.js thật trong VM — Tìm kiếm không dấu & xác nhận uiConfirm (.warn-btn) trước khi POST dịch vụ có tác dụng.
// 7. app.js thật trong VM — Lối tắt "Dịch vụ khác…" từ Thông tin nhóm (renderInfo -> [data-svc-shortcut="info"]).
// 8. app.js thật trong VM — svcBody() mở form cho dịch vụ noi_san / moi_lam có danger: true, hỏi uiConfirm và chỉ POST /api/svc/<action> kèm confirm: true khi đồng ý.
// 9. app.js thật trong VM — 18 dịch vụ moi_lam mới, svcVerifyInfo, svcHasSideEffect (7 có tác dụng / 11 chỉ đọc) và svcBody xác nhận / bỏ qua xác nhận.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const indexHtml = read("static/zalo/index.html");
const appJs = read("static/zalo/app.js");
const infoApiRs = read("src/rest/info_api.rs");
const svcRs = read("src/rest/svc.rs");
const svcActions = read("src/rest/svc_actions.txt").trim().split(/\s+/);
const svcCatalog = JSON.parse(read("src/rest/svc_catalog.json"));
const svcKiemChung = JSON.parse(read("src/rest/svc_kiem_chung.json"));

const flush = () => new Promise((resolve) => setImmediate(resolve));

function serviceFields(meta) {
  if (Array.isArray(meta.fields) && meta.fields.length > 0) {
    return meta.fields;
  }
  if (!meta.zca || typeof meta.zca !== "object") {
    return [];
  }
  const synthesized = [];
  if (Array.isArray(meta.zca.args)) {
    for (const arg of meta.zca.args) {
      if (!arg || typeof arg.name !== "string") continue;
      const desc = typeof arg.description === "string" ? arg.description.trim() : "";
      const typ = typeof arg.type === "string" ? arg.type.trim() : "";
      const label = desc || (typ ? `${arg.name} (${typ})` : arg.name);
      synthesized.push({
        key: arg.name,
        label,
        required: Boolean(arg.required),
      });
    }
  }
  if (meta.zca.mode === "raw" && meta.zca.builder == null) {
    synthesized.push({ key: "params", label: "Tham số JSON (params)", required: true });
  }
  return synthesized;
}

function kiemChungState(rawEntry, isManual) {
  if (isManual) return "manual";
  const val = typeof rawEntry === "string"
    ? rawEntry
    : (rawEntry && typeof rawEntry === "object" && typeof rawEntry.status === "string" ? rawEntry.status : null);
  if (val === "da_kiem_chung" || val === "verified") return "da_kiem_chung";
  if (val === "noi_san") return "noi_san";
  if (val === "moi_lam") return "moi_lam";
  if (val === "zalo_404_bo") return "zalo_404_bo";
  if (val === "co_tac_dung_chua_kiem") return "co_tac_dung_chua_kiem";
  if (val === "manual") return "manual";
  if (typeof val === "string" && val.startsWith("loi_")) return val;
  return "chua_kiem_chung";
}

function buildCatalogResponse(kcOverrides = {}) {
  const implMatch = svcRs.match(/pub\(super\)\s+const\s+IMPLEMENTED\s*:\s*&\[&str\]\s*=\s*&\[([^\]]+)\]/);
  assert.ok(implMatch, "Tìm thấy IMPLEMENTED trong src/rest/svc.rs");
  const implemented = new Set([...implMatch[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]));

  const kiemChung = {};
  const kiemChungMeta = {};
  let da = 0;
  let noiSan = 0;
  let moiLam = 0;
  let chua = 0;
  let coTacDung = 0;
  let manual = 0;
  let zalo404 = 0;
  let loi = 0;

  const services = svcActions.map((action) => {
    const meta = svcCatalog[action];
    const supported = implemented.has(action);
    const manualReason = typeof meta.manual === "string" ? meta.manual : null;
    const rawEntry = Object.prototype.hasOwnProperty.call(kcOverrides, action)
      ? kcOverrides[action]
      : svcKiemChung[action];
    const kcState = kiemChungState(rawEntry, manualReason !== null);

    if (kcState === "manual") manual++;
    else if (kcState === "da_kiem_chung") da++;
    else if (kcState === "noi_san") noiSan++;
    else if (kcState === "moi_lam") moiLam++;
    else if (kcState === "zalo_404_bo") zalo404++;
    else if (kcState === "co_tac_dung_chua_kiem") coTacDung++;
    else if (kcState.startsWith("loi_")) loi++;
    else chua++;

    kiemChung[action] = kcState;
    if (rawEntry && typeof rawEntry === "object" && !Array.isArray(rawEntry)) {
      kiemChungMeta[action] = rawEntry;
    }

    return {
      action,
      addon: action,
      addon_no: null,
      group: meta.group || "khac",
      label: meta.label || action,
      desc: "",
      status: supported ? "supported" : "manual",
      fields: serviceFields(meta),
      thread: meta.thread || "none",
      danger: !!meta.danger,
      body_unverified: false,
      pc: null,
      reason: supported
        ? ""
        : manualReason || "Chưa triển khai trong Rust; thao tác này trả HTTP 501.",
    };
  });

  const groups = [
    { id: "tin_nhan", label: "Tác động tin nhắn" },
    { id: "nhan", label: "Nhãn / đang gõ" },
    { id: "hoi_thoai", label: "Hội thoại / trạng thái" },
    { id: "nhom", label: "Nhóm" },
    { id: "ho_so", label: "Hồ sơ / bạn bè" },
    { id: "nhac", label: "Nhắc hẹn / tin nhanh" },
    { id: "business", label: "Kinh doanh / OA" },
    { id: "chat", label: "Trò chuyện mở rộng" },
    { id: "group", label: "Nhóm mở rộng" },
    { id: "friend", label: "Bạn bè mở rộng" },
    { id: "profile", label: "Tài khoản / hồ sơ" },
    { id: "board", label: "Bảng tin / bình chọn / việc" },
    { id: "sticker", label: "Nhãn dán / GIF" },
    { id: "call", label: "Cuộc gọi" },
    { id: "zcloud", label: "Đám mây (ZCloud)" },
    { id: "media", label: "Kho lưu trữ / tệp" },
    { id: "auth", label: "Xác thực / mã hóa" },
    { id: "sync", label: "Đồng bộ" },
  ];

  return {
    services,
    counts: {
      total: services.length,
      supported: implemented.size,
      manual: services.length - implemented.size,
      total_96: 0,
      kiem_chung: kiemChung,
      kiem_chung_meta: kiemChungMeta,
      kiem_chung_counts: {
        da_kiem_chung: da,
        noi_san: noiSan,
        moi_lam: moiLam,
        chua_kiem_chung: chua,
        co_tac_dung_chua_kiem: coTacDung,
        manual,
        zalo_404_bo: zalo404,
        loi,
      },
    },
    groups,
    zca: { apis: [] },
    ui: {},
  };
}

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
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });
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

test("1. HTML: index.html bỏ số cứng 96 ở nút rail Dịch vụ & tiêu đề tab Dịch vụ", () => {
  assert.equal(indexHtml.includes("Dịch vụ (96)"), false, "index.html không được còn 'Dịch vụ (96)'");
  assert.equal(indexHtml.includes("96 dịch vụ"), false, "index.html không được còn '96 dịch vụ'");
  assert.match(indexHtml, /data-tab="services"[^>]*aria-label="Dịch vụ"[^>]*title="Dịch vụ"/);
  assert.match(indexHtml, /<div class="head-name" id="svc-title">Dịch vụ Ralo<\/div>/);
});

test("2. JSON: svc_kiem_chung.json đủ 327 khoá khớp svc_actions.txt và svc_catalog.json, đúng số lượng 8 nhóm trạng thái & 3 manual", () => {
  assert.equal(svcActions.length, 327);
  assert.equal(new Set(svcActions).size, 327);

  const kcKeys = Object.keys(svcKiemChung);
  assert.equal(kcKeys.length, 327);
  assert.deepEqual(kcKeys, [...svcActions].sort());

  const catalogKeys = Object.keys(svcCatalog).sort();
  assert.deepEqual(kcKeys, catalogKeys);

  let da = 0;
  let noiSan = 0;
  let moiLam = 0;
  let zalo404 = 0;
  let coTacDung = 0;
  let manual = 0;
  let chua = 0;
  const loiStatuses = [];

  for (const k of kcKeys) {
    const entry = svcKiemChung[k];
    if (typeof entry === "string") {
      if (entry === "noi_san") noiSan++;
      else if (entry === "moi_lam") moiLam++;
      else if (entry === "co_tac_dung_chua_kiem") coTacDung++;
      else if (entry === "manual") manual++;
      else if (entry === "chua_kiem_chung") chua++;
      else assert.fail(`Chuỗi trạng thái không hợp lệ ở ${k}: ${entry}`);
    } else {
      assert.equal(typeof entry, "object");
      assert.ok(entry !== null);
      if (entry.status === "da_kiem_chung") {
        da++;
        assert.equal(entry.ngay, "2026-11-29", `${k}: thiếu ngay`);
        assert.equal(entry.nguon, ":8095", `${k}: thiếu nguon`);
      } else if (entry.status === "zalo_404_bo") {
        zalo404++;
        assert.equal(typeof entry.ly_do, "string", `${k}: thiếu ly_do`);
        assert.ok(entry.ly_do.length > 0, `${k}: ly_do rỗng`);
      } else if (typeof entry.status === "string" && entry.status.startsWith("loi_")) {
        loiStatuses.push(entry.status);
        assert.equal(typeof entry.ly_do, "string", `${k}: thiếu ly_do`);
        assert.ok(entry.ly_do.length > 0, `${k}: ly_do rỗng`);
      } else {
        assert.fail(`Trạng thái object không hợp lệ ở ${k}: ${JSON.stringify(entry)}`);
      }
    }
  }

  assert.equal(da, 40);
  assert.equal(noiSan, 24);
  assert.equal(moiLam, 54);
  assert.equal(zalo404, 6);
  assert.deepEqual(loiStatuses.sort(), ["loi_-69", "loi_111", "loi_112", "loi_114", "loi_212"]);
  assert.equal(coTacDung, 124);
  assert.equal(manual, 3);
  assert.equal(chua, 71);

  let manualCount = 0;
  let remainingServiceMap = 0;
  for (const k of catalogKeys) {
    const m = svcCatalog[k].manual;
    if (typeof m === "string") {
      manualCount++;
      if (m.includes("khong dung dich vu Zalo qua serviceMap")) remainingServiceMap++;
    }
  }
  assert.equal(manualCount, 3);
  assert.equal(remainingServiceMap, 0);
});

test("3. RUST: info_api.rs nạp svc_kiem_chung.json, giữ supported == 9, xuất kiem_chung, kiem_chung_meta, 8 bộ đếm & 18 nhóm", () => {
  assert.ok(infoApiRs.includes('include_str!("svc_kiem_chung.json")'));
  assert.ok(infoApiRs.includes('assert_eq!(services.iter().filter(|s|s["status"]=="supported").count(),9);'));
  assert.ok(infoApiRs.includes("fn service_fields("));
  assert.ok(infoApiRs.includes('"fields":service_fields(meta)'));
  assert.ok(infoApiRs.includes('"total":total'));
  assert.ok(infoApiRs.includes('"kiem_chung":Value::Object(kiem_chung_map)'));
  assert.ok(infoApiRs.includes('"kiem_chung_meta":Value::Object(kiem_chung_meta)'));
  assert.ok(infoApiRs.includes('"kiem_chung_counts"'));
  for (const field of [
    "da_kiem_chung",
    "noi_san",
    "moi_lam",
    "chua_kiem_chung",
    "co_tac_dung_chua_kiem",
    "manual",
    "zalo_404_bo",
    "loi",
  ]) {
    assert.ok(infoApiRs.includes(`"${field}":`), `info_api.rs thiếu trường kiem_chung_counts.${field}`);
  }
  assert.ok(infoApiRs.includes('Some("noi_san") => "noi_san"'));
  assert.ok(infoApiRs.includes('Some("moi_lam") => "moi_lam"'));
  assert.ok(infoApiRs.includes("manual_reason.unwrap_or("));
  for (const g of [
    "tin_nhan", "nhan", "hoi_thoai", "nhom", "ho_so", "nhac", "business",
    "chat", "group", "friend", "profile", "board", "sticker", "call",
    "zcloud", "media", "auth", "sync",
  ]) {
    assert.ok(infoApiRs.includes(`{"id":"${g}"`), `info_api.rs thiếu nhóm ${g}`);
  }
  assert.ok(infoApiRs.includes('catalog["counts"]["total"]'));
  assert.ok(infoApiRs.includes('catalog["counts"]["kiem_chung"]'));
  assert.match(infoApiRs, /catalog\["counts"\]\["kiem_chung_counts"\]\["manual"\]\.as_u64\(\),\s*Some\(3_u64\)/);
  assert.match(infoApiRs, /catalog\["counts"\]\["kiem_chung_counts"\]\["moi_lam"\]\.as_u64\(\),\s*Some\(54_u64\)/);
});

test("4. APP JS VM: Phân nhóm mục đích (0 ungrouped), ẩn mặc định 6 zalo_404_bo + 197 nâng cao -> 124 thẻ, đủ 8 trạng thái (24 noi_san, 54 moi_lam, 3 manual) và bật #svc-show-dead hiện 130", async () => {
  let overrides = {};
  const { hooks, byId, svcRailBtn } = createServicesAppVm(() => buildCatalogResponse(overrides));

  await hooks.renderServices();

  const validGroupIds = new Set(hooks.SVC_PURPOSE_GROUPS.map((g) => g.id));
  assert.equal(hooks.S.catalog.items.length, 327);
  for (const item of hooks.S.catalog.items) {
    const pg = hooks.svcPurposeGroup(item);
    assert.ok(validGroupIds.has(pg), `${item.action} rơi vào nhóm không hợp lệ: ${pg}`);
    assert.equal(item._pg, pg);
  }
  assert.equal(hooks.S.svcShowDead, false);

  // Mặc định ẩn 6 zalo_404_bo + 197 nâng cao (doanh_nghiep / có tác dụng) -> 124 dịch vụ thường
  assert.equal(svcRailBtn.getAttribute("aria-label"), "Dịch vụ (321)");
  assert.equal(svcRailBtn.getAttribute("title"), "321 / 327 dịch vụ");
  assert.equal(byId.get("svc-title").textContent, "Dịch vụ Ralo (321/327)");

  const subText = byId.get("svc-sub").textContent;
  assert.ok(subText.includes("321 dịch vụ"), subText);
  assert.ok(subText.includes("40 đã kiểm chứng"), subText);
  assert.ok(subText.includes("24 nối sẵn"), subText);
  assert.ok(subText.includes("54 mới làm"), subText);
  assert.ok(subText.includes("71 chưa kiểm"), subText);
  assert.ok(subText.includes("3 đang làm"), subText);
  assert.ok(subText.includes("124 có tác dụng – chưa kiểm"), subText);
  assert.ok(subText.includes("5 lỗi"), subText);
  assert.ok(subText.includes("ẩn 6 không dùng được"), subText);
  assert.ok(subText.includes("ẩn 197 nâng cao"), subText);

  const svcPage = byId.get("svc-page");
  const cards = svcPage.querySelectorAll(".svc");
  assert.equal(cards.length, 124, "Mặc định ẩn 6 zalo_404_bo + 197 nâng cao, còn 124 thẻ .svc");

  let countDa = 0;
  let countChua = 0;
  let countNoiSan = 0;
  let countMoiLam = 0;
  let countManual = 0;
  let countSide = 0;
  let countLoi = 0;
  for (const card of cards) {
    const pill = card.querySelector(".pill");
    assert.ok(pill);
    const kcKey = pill.getAttribute("data-kc");
    if (kcKey === "da_kiem_chung") {
      countDa++;
      assert.equal(pill.textContent, "đã kiểm chứng");
      assert.equal(pill.classList.contains("ok"), true);
    } else if (kcKey === "chua_kiem_chung") {
      countChua++;
      assert.equal(pill.textContent, "chưa kiểm");
      assert.equal(pill.classList.contains("warn"), true);
    } else if (kcKey === "noi_san") {
      countNoiSan++;
      assert.equal(pill.textContent, "nối sẵn");
      assert.equal(pill.classList.contains("warn"), true);
    } else if (kcKey === "moi_lam") {
      countMoiLam++;
      assert.equal(pill.textContent, "mới làm");
      assert.equal(pill.classList.contains("warn"), true);
    } else if (kcKey === "manual") {
      countManual++;
      assert.equal(pill.textContent, "đang làm");
      assert.equal(pill.classList.contains("wip"), true);
    } else if (kcKey === "co_tac_dung_chua_kiem") {
      countSide++;
      assert.equal(pill.textContent, "có tác dụng – chưa kiểm");
      assert.equal(pill.classList.contains("warn"), true);
    } else if (kcKey.startsWith("loi_")) {
      countLoi++;
      assert.equal(pill.classList.contains("bad"), true);
      assert.equal(card.classList.contains("svc-dim"), true);
    } else if (kcKey === "zalo_404_bo") {
      assert.fail("Không được render thẻ zalo_404_bo khi S.svcShowDead === false");
    } else {
      assert.fail(`data-kc không hợp lệ: ${kcKey}`);
    }
  }
  assert.equal(countDa, 35);
  assert.equal(countNoiSan, 3);
  assert.equal(countMoiLam, 14);
  assert.equal(countChua, 65);
  assert.equal(countManual, 2);
  assert.equal(countSide, 0);
  assert.equal(countLoi, 5);

  // Tích #svc-show-dead để hiện 130 dịch vụ (124 + 6 zalo_404_bo; vẫn ẩn 197 nâng cao)
  const showDeadChk = byId.get("svc-show-dead");
  assert.ok(showDeadChk, "Phải có checkbox #svc-show-dead");
  showDeadChk.checked = true;
  showDeadChk.dispatchEvent({ type: "change" });
  await flush();

  assert.equal(hooks.S.svcShowDead, true);
  assert.equal(svcRailBtn.getAttribute("aria-label"), "Dịch vụ (327)");
  assert.equal(byId.get("svc-title").textContent, "Dịch vụ Ralo (327)");

  const cardsAll = svcPage.querySelectorAll(".svc");
  assert.equal(cardsAll.length, 130);
  const deadCards = cardsAll.filter((c) => c.querySelector(".pill").getAttribute("data-kc") === "zalo_404_bo");
  assert.equal(deadCards.length, 6);
  for (const dc of deadCards) {
    assert.equal(dc.classList.contains("svc-dim"), true);
    const pill = dc.querySelector(".pill");
    assert.equal(pill.textContent, "không dùng được (404)");
    assert.equal(pill.classList.contains("bad"), true);
  }

  // Mở một thẻ zalo_404_bo và kiểm tra lý do .svc-reason
  const deadBtn = deadCards[0].querySelector("button");
  const deadAction = deadCards[0].getAttribute("data-svc-action");
  deadBtn.click();
  await flush();

  const openedDead = svcPage.querySelector(`[data-svc-action="${deadAction}"]`);
  const reasonEl = openedDead.querySelector(".svc-reason");
  assert.ok(reasonEl, "Thẻ zalo_404_bo khi mở phải hiện .svc-reason");
  assert.equal(reasonEl.textContent, svcKiemChung[deadAction].ly_do);

  // Đột biến: đổi 1 dịch vụ chua_kiem_chung (analyse_group) sang da_kiem_chung
  overrides = { analyse_group: { status: "da_kiem_chung", ngay: "2026-11-29", nguon: ":8095" } };
  hooks.S.catalog = null;
  await hooks.renderServices();
  assert.ok(byId.get("svc-sub").textContent.includes("41 đã kiểm chứng"));
});

test("5. APP JS VM: Nhóm thu gọn (.svc-grp-head), bộ đếm đã kiểm chứng & thứ tự xếp hạng trạng thái", async () => {
  const { hooks, byId } = createServicesAppVm(() => buildCatalogResponse());
  hooks.S.svcShowDead = true;
  await hooks.renderServices();

  const svcPage = byId.get("svc-page");
  const groups = svcPage.querySelectorAll(".svc-grp");
  assert.ok(groups.length > 0);

  const expectedRank = (kcKey) => {
    if (kcKey === "da_kiem_chung") return 0;
    if (kcKey === "noi_san" || kcKey === "moi_lam" || kcKey === "chua_kiem_chung") return 1;
    if (kcKey === "manual") return 2;
    if (kcKey === "co_tac_dung_chua_kiem") return 3;
    if (kcKey && kcKey.startsWith("loi_")) return 4;
    if (kcKey === "zalo_404_bo") return 5;
    return -1;
  };

  for (const grp of groups) {
    const cntEl = grp.querySelector(".svc-grp-cnt");
    assert.ok(cntEl, "Mỗi .svc-grp phải có .svc-grp-cnt");
    const cards = grp.querySelectorAll(".svc");
    const verifiedCount = cards.filter((c) => c.querySelector(".pill").getAttribute("data-kc") === "da_kiem_chung").length;
    assert.equal(cntEl.textContent, `${verifiedCount} / ${cards.length} đã kiểm chứng`);

    let prevRank = -1;
    for (const card of cards) {
      const kcKey = card.querySelector(".pill").getAttribute("data-kc");
      const r = expectedRank(kcKey);
      assert.ok(r >= 0, `Rank không hợp lệ cho ${kcKey}`);
      assert.ok(
        r >= prevRank,
        `Nhóm ${grp.getAttribute("data-svc-group")}: thẻ ${card.getAttribute("data-svc-action")} (${kcKey}, rank=${r}) đứng sau rank=${prevRank}`
      );
      prevRank = r;
    }
  }

  // Bấm .svc-grp-head để thu gọn rồi bấm lại để mở
  const firstGroupId = groups[0].getAttribute("data-svc-group");
  const firstHead = groups[0].querySelector(".svc-grp-head");
  assert.equal(firstHead.getAttribute("aria-expanded"), "true");
  assert.equal(groups[0].querySelector(".svc-grp-body").hidden, false);

  firstHead.click();
  await flush();

  const collapsedGrp = svcPage.querySelector(`.svc-grp[data-svc-group="${firstGroupId}"]`);
  assert.equal(collapsedGrp.classList.contains("collapsed"), true);
  assert.equal(collapsedGrp.querySelector(".svc-grp-head").getAttribute("aria-expanded"), "false");
  assert.equal(collapsedGrp.querySelector(".svc-grp-body").hidden, true);

  collapsedGrp.querySelector(".svc-grp-head").click();
  await flush();

  const expandedGrp = svcPage.querySelector(`.svc-grp[data-svc-group="${firstGroupId}"]`);
  assert.equal(expandedGrp.classList.contains("collapsed"), false);
  assert.equal(expandedGrp.querySelector(".svc-grp-head").getAttribute("aria-expanded"), "true");
  assert.equal(expandedGrp.querySelector(".svc-grp-body").hidden, false);
});

test("6. APP JS VM: Tìm kiếm không dấu ('binh chon' / 'get_my_profile') & xác nhận uiConfirm (.warn-btn) khi chạy dịch vụ có tác dụng", async () => {
  const vmEnv = createServicesAppVm(() => buildCatalogResponse(), { confirm: false });
  const { hooks, byId, confirmCalls, fetchCalls, setConfirm } = vmEnv;
  await hooks.renderServices();

  // create_poll / change_group_name là dịch vụ có tác dụng -> cần bật Nâng cao mới tìm thấy
  const advChk = byId.get("svc-advanced");
  assert.ok(advChk, "Phải có checkbox #svc-advanced");
  advChk.checked = true;
  advChk.dispatchEvent({ type: "change" });
  await flush();
  assert.equal(hooks.S.svcAdvanced, true);

  const svcPage = byId.get("svc-page");
  const searchInput = svcPage.querySelector("[data-svcq]");
  assert.ok(searchInput, "Phải có ô tìm kiếm [data-svcq]");

  // Tìm không dấu "binh chon" -> khớp create_poll ("Tạo bình chọn")
  searchInput.value = "binh chon";
  searchInput.dispatchEvent({ type: "input" });
  await flush();

  const pollMatches = svcPage.querySelectorAll(".svc").map((c) => c.getAttribute("data-svc-action"));
  assert.ok(pollMatches.includes("create_poll"), `Tìm 'binh chon' phải có create_poll, nhận được: ${pollMatches.join(",")}`);

  // Tìm theo khoá "get_my_profile"
  const searchInput2 = svcPage.querySelector("[data-svcq]");
  searchInput2.value = "get_my_profile";
  searchInput2.dispatchEvent({ type: "input" });
  await flush();

  const profileMatches = svcPage.querySelectorAll(".svc").map((c) => c.getAttribute("data-svc-action"));
  assert.deepEqual(profileMatches, ["get_my_profile"]);

  // Mở dịch vụ có tác dụng (change_group_name) với ngữ cảnh nhóm -> hiện .warn-btn và gọi uiConfirm trước khi POST
  hooks.S.cur = { id: "g-123", type: "group", name: "Nhóm Thử" };
  const searchInput3 = svcPage.querySelector("[data-svcq]");
  searchInput3.value = "change_group_name";
  searchInput3.dispatchEvent({ type: "input" });
  await flush();

  const card = svcPage.querySelector('.svc[data-svc-action="change_group_name"]');
  assert.ok(card);
  card.querySelector("button").click();
  await flush();

  const openedCard = svcPage.querySelector('.svc[data-svc-action="change_group_name"]');
  const warnBtn = openedCard.querySelector(".warn-btn");
  assert.ok(warnBtn, "Dịch vụ có tác dụng phải render nút .warn-btn");

  const nameInput = byId.get("svc-change_group_name-name");
  assert.ok(nameInput);
  nameInput.value = "Tên Nhóm Mới";

  // 1) Người dùng huỷ confirm -> không POST /api/svc/change_group_name
  setConfirm(false);
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  warnBtn.click();
  await flush();

  assert.equal(confirmCalls.length, 1);
  assert.ok(confirmCalls[0].includes("Đổi tên nhóm"));
  assert.equal(fetchCalls.filter((c) => c.url.includes("/api/svc/change_group_name")).length, 0);

  // 2) Người dùng đồng ý confirm -> gọi POST /api/svc/change_group_name và render .svc-res
  setConfirm(true);
  warnBtn.click();
  await flush();

  assert.equal(confirmCalls.length, 2);
  const svcPosts = fetchCalls.filter((c) => c.url.includes("/api/svc/change_group_name"));
  assert.equal(svcPosts.length, 1);
  assert.equal(svcPosts[0].method, "POST");
  assert.deepEqual(svcPosts[0].body, {
    thread_id: "g-123",
    type: "group",
    name: "Tên Nhóm Mới",
  });
  assert.ok(openedCard.querySelector(".svc-res"), "Sau khi chạy thành công phải render .svc-res");
});

test("7. APP JS VM: Lối tắt từ Thông tin nhóm (renderInfo -> [data-svc-shortcut='info']) mở đúng ngữ cảnh g-999", async () => {
  const { hooks, byId, fetchCalls } = createServicesAppVm(() => buildCatalogResponse());

  hooks.S.cur = { id: "g-999", type: "group", name: "Nhóm Test" };
  hooks.renderInfo();

  const infoEl = byId.get("info");
  const shortcutBtn = infoEl.querySelector('[data-svc-shortcut="info"]');
  assert.ok(shortcutBtn, 'renderInfo() phải render nút [data-svc-shortcut="info"]');

  shortcutBtn.click();
  await flush();

  assert.equal(hooks.S.tab, "services");
  assert.equal(hooks.S.svcGroup, "nhom");
  assert.deepEqual(JSON.parse(JSON.stringify(hooks.S.svcContext)), {
    type: "group",
    id: "g-999",
    name: "Nhóm Test",
  });

  const svcPage = byId.get("svc-page");
  const banner = svcPage.querySelector(".svc-ctx-banner");
  assert.ok(banner, "#svc-page phải hiển thị .svc-ctx-banner");
  assert.ok(banner.textContent.includes("g-999"), `Banner thiếu g-999: ${banner.textContent}`);
  assert.ok(banner.textContent.includes("Nhóm Test"), `Banner thiếu Nhóm Test: ${banner.textContent}`);

  // Trong nhóm 'nhom' mặc định: mở analyse_group -> trường groupId tự điền 'g-999'
  const analyseCard = svcPage.querySelector('.svc[data-svc-action="analyse_group"]');
  assert.ok(analyseCard, "Nhóm 'nhom' phải chứa analyse_group");
  analyseCard.querySelector("button").click();
  await flush();

  const openedAnalyse = svcPage.querySelector('.svc[data-svc-action="analyse_group"]');
  assert.ok(openedAnalyse.querySelector(".notice").textContent.includes("Nhóm Test (nhóm)"));
  const groupIdInput = byId.get("svc-analyse_group-groupId");
  assert.ok(groupIdInput, "Dịch vụ zca analyse_group phải tổng hợp trường groupId");
  assert.equal(groupIdInput.value, "g-999");

  // Chuyển chip sang "Tất cả" và mở get_group_chat_history -> hiển thị ngữ cảnh nhóm g-999 & POST đúng thread_id/type
  const allChip = svcPage.querySelector(".chips .chip");
  assert.ok(allChip && allChip.textContent.startsWith("Tất cả"));
  allChip.click();
  await flush();

  const histCard = svcPage.querySelector('.svc[data-svc-action="get_group_chat_history"]');
  assert.ok(histCard, "Danh sách dịch vụ nhóm phải chứa get_group_chat_history");
  histCard.querySelector("button").click();
  await flush();

  const openedHist = svcPage.querySelector('.svc[data-svc-action="get_group_chat_history"]');
  const notice = openedHist.querySelector(".notice");
  assert.ok(notice);
  assert.ok(notice.textContent.includes("Nhóm Test (nhóm)"), notice.textContent);

  fetchCalls.length = 0;
  openedHist.querySelector(".btn.primary").click();
  await flush();

  const histPost = fetchCalls.find((c) => c.url.includes("/api/svc/get_group_chat_history"));
  assert.ok(histPost, "Phải gọi POST /api/svc/get_group_chat_history");
  assert.equal(histPost.method, "POST");
  assert.deepEqual(histPost.body, { thread_id: "g-999", type: "group" });

  // Khi đang chọn chip 'nhom', tìm 'get_my_profile' (nhóm 'ho_so') phải tự về chip 'all' để không kẹt rỗng
  hooks.S.svcContext = null;
  hooks.S.svcGroup = "nhom";
  hooks.S.svcQ = "get_my_profile";
  await hooks.renderServices();
  assert.equal(hooks.S.svcGroup, "all", "Orphan S.svcGroup phải tự reset về 'all' khi không còn dịch vụ khớp trong nhóm cũ");
  assert.ok(svcPage.querySelector('.svc[data-svc-action="get_my_profile"]'));

  // openServicesForContext không ghi đè S.cur đang mở ở tab Chats
  const prevCur = { id: "u-active", type: "user", name: "Active Chat" };
  hooks.S.cur = prevCur;
  hooks.openServicesForContext({ id: "g-999", type: "group", name: "Nhóm Test" });
  await flush();
  assert.equal(hooks.S.cur, prevCur, "openServicesForContext không được ghi đè S.cur của tab Chats");
  assert.equal(hooks.S.svcContext.id, "g-999");
});

test("8. APP JS VM: svcBody mở form cho dịch vụ noi_san / moi_lam có danger: true, hỏi uiConfirm và chỉ gọi /api/svc/<action> khi đồng ý", async () => {
  const vmEnv = createServicesAppVm(() => ({
    services: [
      {
        action: "demo_noi_san_danger",
        addon: "demo_noi_san_danger",
        addon_no: null,
        group: "call",
        label: "Demo nối sẵn nguy hiểm",
        desc: "",
        status: "manual",
        fields: [],
        thread: "none",
        danger: true,
        body_unverified: false,
        pc: null,
        reason: "",
      },
      {
        action: "demo_moi_lam_danger",
        addon: "demo_moi_lam_danger",
        addon_no: null,
        group: "chat",
        label: "Demo mới làm nguy hiểm",
        desc: "",
        status: "manual",
        fields: [],
        thread: "none",
        danger: true,
        body_unverified: false,
        pc: null,
        reason: "",
      },
      {
        action: "demo_manual_only",
        addon: "demo_manual_only",
        addon_no: null,
        group: "auth",
        label: "Demo manual",
        desc: "",
        status: "manual",
        fields: [],
        thread: "none",
        danger: false,
        body_unverified: false,
        pc: null,
        reason: "Chưa làm trong Rust",
      },
    ],
    counts: {
      total: 3,
      supported: 0,
      manual: 3,
      total_96: 0,
      kiem_chung: {
        demo_noi_san_danger: "noi_san",
        demo_moi_lam_danger: "moi_lam",
        demo_manual_only: "manual",
      },
      kiem_chung_counts: {
        da_kiem_chung: 0,
        noi_san: 1,
        moi_lam: 1,
        chua_kiem_chung: 0,
        co_tac_dung_chua_kiem: 0,
        manual: 1,
        zalo_404_bo: 0,
        loi: 0,
      },
    },
    groups: [
      { id: "call", label: "call" },
      { id: "chat", label: "chat" },
      { id: "auth", label: "auth" },
    ],
    zca: { apis: [] },
    ui: {},
  }), { confirm: false });

  await vmEnv.hooks.renderServices();

  const itemsByAction = new Map(vmEnv.hooks.S.catalog.items.map((item) => [item.action, item]));

  // Manual item must remain blocked without a Run button
  const manualBody = vmEnv.hooks.svcBody(itemsByAction.get("demo_manual_only"));
  assert.equal(manualBody.querySelector("button"), null);
  assert.ok(manualBody.textContent.includes("Chưa làm trong Rust"));

  for (const action of ["demo_noi_san_danger", "demo_moi_lam_danger"]) {
    const body = vmEnv.hooks.svcBody(itemsByAction.get(action));
    const runBtn = body.querySelector(".warn-btn");
    assert.ok(runBtn, `${action} phải mở form có nút .warn-btn dù status == 'manual'`);

    const confirmsBefore = vmEnv.confirmCalls.length;
    const svcCallsBefore = vmEnv.fetchCalls.filter((c) => c.url.includes(`/api/svc/${action}`)).length;

    // 1. uiConfirm returns false -> abort without calling /api/svc/<action>
    vmEnv.setConfirm(false);
    runBtn.click();
    await flush();
    assert.equal(vmEnv.confirmCalls.length, confirmsBefore + 1);
    assert.ok(vmEnv.confirmCalls[vmEnv.confirmCalls.length - 1].includes("không hoàn tác được"));
    assert.equal(
      vmEnv.fetchCalls.filter((c) => c.url.includes(`/api/svc/${action}`)).length,
      svcCallsBefore,
      `${action} không được gọi /api/svc/${action} khi uiConfirm trả false`,
    );

    // 2. uiConfirm returns true -> calls /api/svc/<action> with confirm: true
    vmEnv.setConfirm(true);
    runBtn.click();
    await flush();
    assert.equal(vmEnv.confirmCalls.length, confirmsBefore + 2);
    const posts = vmEnv.fetchCalls.filter((c) => c.url.includes(`/api/svc/${action}`));
    assert.equal(
      posts.length,
      svcCallsBefore + 1,
      `${action} phải gọi /api/svc/${action} khi uiConfirm trả true`,
    );
    const lastPost = posts[posts.length - 1];
    assert.equal(lastPost.method, "POST");
    assert.deepEqual(lastPost.body, { confirm: true });
  }
});

const NEW_18_MOI_LAM = [
  "ack_cloud_onboarding",
  "get_cloud_download_urls",
  "get_cloud_info",
  "get_cloud_settings",
  "get_cloud_upload_url",
  "get_family_profile",
  "get_family_usage",
  "get_noised_ids",
  "get_sticker_categories_v2",
  "get_stickers",
  "get_usage_my_cloud",
  "get_usage_z_cloud",
  "migrate_cloud_recent",
  "reset_cloud_queue",
  "submit_cloud_media_ext_info",
  "submit_cloud_verify_action",
  "update_translate_setting",
  "verify_cloud_media",
];

const NEW_18_SIDE_EFFECT = new Set([
  "ack_cloud_onboarding",
  "migrate_cloud_recent",
  "reset_cloud_queue",
  "submit_cloud_media_ext_info",
  "submit_cloud_verify_action",
  "update_translate_setting",
  "verify_cloud_media",
]);

test("9. APP JS VM: 18 dịch vụ moi_lam mới, svcVerifyInfo, svcHasSideEffect (7 có tác dụng / 11 chỉ đọc) và svcBody xác nhận đúng", async () => {
  const vmEnv = createServicesAppVm(() => buildCatalogResponse());
  const { hooks, fetchCalls, confirmCalls, setConfirm } = vmEnv;

  assert.equal(typeof hooks.svcHasSideEffect, "function", "svcHasSideEffect phải được xuất qua __ZALO_TEST_HOOK__");

  // Kiểm tra svcVerifyInfo hỗ trợ đầy đủ noi_san và moi_lam
  assert.deepEqual(
    { ...hooks.svcVerifyInfo({ action: "get_stickers" }, { get_stickers: "moi_lam" }) },
    { key: "moi_lam", label: "mới làm", cls: "warn", rank: 1, hiddenByDefault: false, dimmed: false, runnable: true, reason: "", meta: null },
  );
  assert.deepEqual(
    { ...hooks.svcVerifyInfo({ action: "get_stickers" }, { get_stickers: "noi_san" }) },
    { key: "noi_san", label: "nối sẵn", cls: "warn", rank: 1, hiddenByDefault: false, dimmed: false, runnable: true, reason: "", meta: null },
  );

  // Kiểm tra 18 khoá trong svcKiemChung & svcCatalog, badge moi_lam qua svcItem, và svcHasSideEffect (7 có tác dụng / 11 chỉ đọc)
  let sideEffectCount = 0;
  let readOnlyCount = 0;
  for (const action of NEW_18_MOI_LAM) {
    assert.equal(svcKiemChung[action], "moi_lam", `svc_kiem_chung.json[${action}] phải là moi_lam`);
    const meta = svcCatalog[action];
    assert.ok(meta, `Thiếu ${action} trong svc_catalog.json`);
    assert.notEqual(typeof meta.manual, "string", `${action} trong svc_catalog.json không được còn trường manual`);

    const svc = {
      action,
      addon: action,
      label: meta.label || action,
      status: "manual",
      thread: meta.thread || "none",
      fields: serviceFields(meta),
      danger: !!meta.danger,
      _key: "x:" + action,
      _kc: hooks.svcVerifyInfo({ action }, { [action]: "moi_lam" }),
    };

    const card = hooks.svcItem(svc);
    const pill = card.querySelector('.pill[data-kc="moi_lam"]');
    assert.ok(pill, `svcItem phải render .pill[data-kc="moi_lam"] cho ${action}`);
    assert.equal(pill.textContent, "mới làm", `Pill label cho ${action}`);
    assert.equal(pill.classList.contains("warn"), true);

    const hasSideEffect = hooks.svcHasSideEffect(svc);
    if (NEW_18_SIDE_EFFECT.has(action)) {
      sideEffectCount++;
      assert.equal(hasSideEffect, true, `${action} phải bị coi là có tác dụng`);
    } else {
      readOnlyCount++;
      assert.equal(hasSideEffect, false, `${action} phải là chỉ đọc`);
    }
  }
  assert.equal(sideEffectCount, 7);
  assert.equal(readOnlyCount, 11);

  hooks.S.cur = { id: "u123", type: "user", name: "Nguoi Thu" };

  // 1. Dịch vụ CÓ TÁC DỤNG: từ chối uiConfirm -> KHÔNG gọi /api/svc/<action>; đồng ý -> gọi POST /api/svc/<action>
  const sideEffectActions = [
    "update_translate_setting",
    "ack_cloud_onboarding",
    "reset_cloud_queue",
    "verify_cloud_media",
  ];
  for (const action of sideEffectActions) {
    const meta = svcCatalog[action] || {};
    const svc = {
      action,
      addon: action,
      label: meta.label || action,
      status: "manual",
      thread: meta.thread || "none",
      fields: serviceFields(meta),
      danger: !!meta.danger,
      _kc: hooks.svcVerifyInfo({ action }, { [action]: "moi_lam" }),
    };
    assert.equal(hooks.svcHasSideEffect(svc), true, `${action} phải bị coi là có tác dụng`);

    const body = hooks.svcBody(svc);
    const runBtn = body.querySelector("button.warn-btn") || body.querySelector("button.primary");
    assert.ok(runBtn, `${action} phải mở form có nút Chạy`);

    // Từ chối xác nhận
    confirmCalls.length = 0;
    fetchCalls.length = 0;
    setConfirm(false);
    runBtn.click();
    await flush();
    assert.equal(confirmCalls.length, 1, `${action} phải hỏi uiConfirm`);
    assert.equal(
      fetchCalls.filter((c) => c.url.includes(`/api/svc/${action}`)).length,
      0,
      `${action} không được gọi fetch khi từ chối uiConfirm`,
    );

    // Đồng ý xác nhận
    confirmCalls.length = 0;
    fetchCalls.length = 0;
    setConfirm(true);
    runBtn.click();
    await flush();
    assert.equal(confirmCalls.length, 1, `${action} phải hỏi uiConfirm`);
    const svcCalls = fetchCalls.filter((c) => c.url.includes(`/api/svc/${action}`));
    assert.equal(svcCalls.length, 1, `${action} phải gọi POST /api/svc/${action} khi đồng ý uiConfirm`);
    assert.equal(svcCalls[0].method, "POST");
    if (action === "reset_cloud_queue") {
      assert.equal(svcCalls[0].body && svcCalls[0].body.confirm, true, "reset_cloud_queue phải gửi kèm confirm: true");
      assert.ok(confirmCalls[0].includes("không hoàn tác được"), "reset_cloud_queue phải dùng thông báo danger");
    } else {
      assert.ok(confirmCalls[0].includes("có tác dụng lên Zalo"), `${action} phải dùng thông báo svcConfirmMessage`);
    }
  }

  // 2. Dịch vụ CHỈ ĐỌC: KHÔNG gọi uiConfirm mà gọi thẳng POST /api/svc/<action>
  const readOnlyActions = ["get_stickers", "get_cloud_info", "get_noised_ids"];
  for (const action of readOnlyActions) {
    const meta = svcCatalog[action] || {};
    const svc = {
      action,
      addon: action,
      label: meta.label || action,
      status: "manual",
      thread: meta.thread || "none",
      fields: serviceFields(meta),
      danger: !!meta.danger,
      _kc: hooks.svcVerifyInfo({ action }, { [action]: "moi_lam" }),
    };
    assert.equal(hooks.svcHasSideEffect(svc), false, `${action} phải là chỉ đọc`);

    const body = hooks.svcBody(svc);
    const runBtn = body.querySelector("button.warn-btn") || body.querySelector("button.primary");
    assert.ok(runBtn, `${action} phải mở form có nút Chạy`);

    confirmCalls.length = 0;
    fetchCalls.length = 0;
    setConfirm(false);
    runBtn.click();
    await flush();
    assert.equal(confirmCalls.length, 0, `${action} chỉ đọc không được hỏi uiConfirm`);
    const svcCalls = fetchCalls.filter((c) => c.url.includes(`/api/svc/${action}`));
    assert.equal(svcCalls.length, 1, `${action} phải gọi thẳng POST /api/svc/${action}`);
    assert.equal(svcCalls[0].method, "POST");
  }
});

test("10. APP JS VM: Chế độ Nâng cao (#svc-advanced) ẩn mặc định 197 dịch vụ nâng cao, bật lên hiện đủ 321/327", async () => {
  const { hooks, byId, svcRailBtn } = createServicesAppVm(() => buildCatalogResponse());

  await hooks.renderServices();

  assert.equal(hooks.S.svcAdvanced, false);
  const advChk = byId.get("svc-advanced");
  assert.ok(advChk, "Phải có checkbox #svc-advanced");
  assert.equal(advChk.checked, false);

  const svcPage = byId.get("svc-page");
  const byAction = hooks.S.catalog.byAction;
  const isAdvanced = (action) => {
    const s = byAction.get(action);
    if (!s) return false;
    return hooks.svcPurposeGroup(s) === "doanh_nghiep" || hooks.svcHasSideEffect(s);
  };
  const cardsOf = () => svcPage.querySelectorAll(".svc");

  // Mặc định: 124 thẻ, không thẻ nào thuộc nhóm nâng cao
  let cards = cardsOf();
  assert.equal(cards.length, 124);
  let nAdvancedShown = 0;
  let nBusinessShown = 0;
  for (const c of cards) {
    const a = c.getAttribute("data-svc-action");
    if (isAdvanced(a)) nAdvancedShown++;
    const s = byAction.get(a);
    if (s && hooks.svcPurposeGroup(s) === "doanh_nghiep") nBusinessShown++;
  }
  assert.equal(nAdvancedShown, 0, "Mặc định không hiện dịch vụ nâng cao");
  assert.equal(nBusinessShown, 0, "Mặc định không hiện nhóm Doanh nghiệp & ngân hàng");
  assert.ok(byId.get("svc-sub").textContent.includes("ẩn 197 nâng cao"));

  // Bật Nâng cao: hiện đủ 321 dịch vụ hoạt động (vẫn ẩn 6 zalo_404_bo)
  advChk.checked = true;
  advChk.dispatchEvent({ type: "change" });
  await flush();
  assert.equal(hooks.S.svcAdvanced, true);
  cards = cardsOf();
  assert.equal(cards.length, 321);
  nAdvancedShown = 0;
  nBusinessShown = 0;
  for (const c of cards) {
    const a = c.getAttribute("data-svc-action");
    if (isAdvanced(a)) nAdvancedShown++;
    const s = byAction.get(a);
    if (s && hooks.svcPurposeGroup(s) === "doanh_nghiep") nBusinessShown++;
  }
  assert.equal(nAdvancedShown, 197);
  assert.equal(nBusinessShown, 30);
  assert.ok(!byId.get("svc-sub").textContent.includes("nâng cao"));

  // Tắt lại: về 124 thẻ
  advChk.checked = false;
  advChk.dispatchEvent({ type: "change" });
  await flush();
  assert.equal(hooks.S.svcAdvanced, false);
  assert.equal(cardsOf().length, 124);

  // Bật cả Nâng cao + Hiện dịch vụ chưa dùng được: đủ 327
  const showDeadChk = byId.get("svc-show-dead");
  showDeadChk.checked = true;
  showDeadChk.dispatchEvent({ type: "change" });
  await flush();
  advChk.checked = true;
  advChk.dispatchEvent({ type: "change" });
  await flush();
  assert.equal(cardsOf().length, 327);
  assert.equal(svcRailBtn.getAttribute("aria-label"), "Dịch vụ (327)");
});
