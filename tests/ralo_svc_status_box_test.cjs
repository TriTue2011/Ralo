// Kiểm thử hộp Tình trạng dịch vụ / chẩn đoán B8 (RALO-TRIEN-KHAI-1-B8):
// 1. Rust: GET /api/svc/status + /api/svc/status/trace (info_api.rs, svc.rs
//    handler_summary, route trong rest.rs, contract kiem_hop_dong.py):
//    handler wire 82 / zca 169 / native 48 / multistep 15 / legacy 6 /
//    upload 5 / manual 3 / mobile_only 1 / chua_trien_khai 0 (tong 329, khop B1),
//    unverified 184, kiem_chung 40/24/56/71/124/3/6/5, chua kiem 251,
//    khong lo uid/so dien thoai/cookie.
// 2. app.js thật trong VM — renderServices hiện hộp trạng thái: đủ số đếm
//    handler + kiểm chứng, hàng tài khoản theo nhãn (không uid), danh sách
//    chưa kiểm chứng 251 mục.
// 3. app.js thật trong VM — nút Xuất trace tải file
//    ralo-tinh-trang-dich-vu.txt (text đã che, có wire: 82, không cookie);
//    nút Làm mới gọi lại /api/svc/status.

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
    Blob,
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
const restRs = read("src/rest.rs");
const appCss = read("static/zalo/app.css");
const contractPy = read("tests/contract/kiem_hop_dong.py");

function buildStatusFixture() {
  const kinds = { wire: 0, zca: 0, native: 0, multistep: 0, legacy: 0, upload: 0, manual: 0, mobile_only: 0, chua_trien_khai: 0 };
  const unverified = [];
  for (const [action, meta] of Object.entries(svcCatalog)) {
    let kind;
    if (meta.manual) kind = "manual";
    else if (meta.upload) kind = "upload";
    else if (meta.wire) kind = "wire";
    else if (meta.zca) kind = "zca";
    else if (meta.multistep) kind = "multistep";
    else if (meta.legacy) kind = "legacy";
    else if (meta.native) kind = "native";
    else if (meta.mobile_only) kind = "mobile_only";
    else kind = "chua_trien_khai";
    kinds[kind] = (kinds[kind] || 0) + 1;
    if (meta.zca || meta.multistep) unverified.push(action);
  }
  const kc = { da_kiem_chung: 0, noi_san: 0, moi_lam: 0, chua_kiem_chung: 0, co_tac_dung_chua_kiem: 0, manual: 0, zalo_404_bo: 0, loi: 0 };
  const chuaKiem = [];
  for (const [action, raw] of Object.entries(svcKiemChung)) {
    const st = kiemChungState(raw, !!svcCatalog[action].manual);
    if (st.startsWith("loi_")) kc.loi++;
    else kc[st] = (kc[st] || 0) + 1;
    if (st === "chua_kiem_chung" || st === "co_tac_dung_chua_kiem" || st === "moi_lam") chuaKiem.push(action);
  }
  chuaKiem.sort();
  return {
    phien_ban_nhi_phan: "0.2.17",
    he_dieu_hanh: "linux",
    webui: true,
    da_dang_nhap_zalo: true,
    handler: { total: svcActions.length, handler: kinds, unverified, unverified_count: unverified.length },
    kiem_chung: kc,
    chua_kiem_chung: chuaKiem,
    tai_khoan: [
      { nhan: "Tài khoản chính", mac_dinh: true, da_dang_nhap: true, may_chu: "pc", dong_bo: "idle", co_loi_dong_bo: false },
      { nhan: "Tài khoản phụ", mac_dinh: false, da_dang_nhap: false, may_chu: "", dong_bo: "logged_out", co_loi_dong_bo: false },
    ],
    dong_bo_lich_su: { co_phien: false },
  };
}

const TRACE_TEXT = [
  "== Ralo — tinh trang dich vu (B8) ==",
  "handler (tong 329):",
  "  wire: 82",
  "  zca: 169",
  "unverified (zca hoac multistep): 184",
  "Ghi chu: bao cao da che uid, so dien thoai, cookie, khoa va noi dung rieng tu.",
].join("\n");

function statusHandler(urlStr) {
  if (urlStr.includes("/api/svc/status/trace")) return { text: TRACE_TEXT };
  if (urlStr.includes("/api/svc/status")) return buildStatusFixture();
  return { ok: true };
}

function allText(env) {
  return env.byId.get("svc-page").textContent;
}

function findButton(env, label) {
  const btns = env.byId.get("svc-page").querySelectorAll("button");
  return btns.find((b) => b.textContent.trim() === label);
}

test("1. RUST + ROUTE: /api/svc/status + /api/svc/status/trace ton tai, dung so B1, khong lo du lieu rieng tu", () => {
  assert.ok(restRs.includes('.route("/api/svc/status", get(info_api::svc_status))'), "rest.rs co route /api/svc/status");
  assert.ok(restRs.includes('.route("/api/svc/status/trace", get(info_api::svc_status_trace))'), "rest.rs co route /api/svc/status/trace");
  assert.ok(infoApiRs.includes("fn service_status_value"), "info_api.rs co service_status_value");
  assert.ok(infoApiRs.includes("fn service_status_trace"), "info_api.rs co service_status_trace");
  assert.ok(infoApiRs.includes("async fn svc_status("), "info_api.rs co handler svc_status");
  assert.ok(infoApiRs.includes("async fn svc_status_trace("), "info_api.rs co handler svc_status_trace");
  assert.ok(svcRs.includes("fn handler_summary"), "svc.rs co handler_summary");
  assert.ok(contractPy.includes('"svc/status"'), "kiem_hop_dong.py liet ke svc/status");
  assert.ok(contractPy.includes('"svc/status/trace"'), "kiem_hop_dong.py liet ke svc/status/trace");
  assert.ok(appJs.includes("ensureSvcStatus"), "app.js co ensureSvcStatus");
  assert.ok(appJs.includes("svcStatusBox"), "app.js co svcStatusBox");
  assert.ok(appJs.includes("/api/svc/status/trace"), "app.js goi /api/svc/status/trace de xuat trace");
  assert.ok(appJs.includes("ralo-tinh-trang-dich-vu.txt"), "app.js tai trace ve ten ralo-tinh-trang-dich-vu.txt");
  assert.ok(appCss.includes(".svc-status"), "app.css co kieu .svc-status");
  const fx = buildStatusFixture();
  assert.equal(fx.handler.total, 329);
  assert.deepEqual(fx.handler.handler, { wire: 82, zca: 169, native: 48, multistep: 15, legacy: 6, upload: 5, manual: 3, mobile_only: 1, chua_trien_khai: 0 });
  assert.equal(fx.handler.unverified_count, 184);
  assert.deepEqual(fx.kiem_chung, { da_kiem_chung: 40, noi_san: 24, moi_lam: 56, chua_kiem_chung: 71, co_tac_dung_chua_kiem: 124, manual: 3, zalo_404_bo: 6, loi: 5 });
  assert.equal(fx.chua_kiem_chung.length, 251);
  const raw = JSON.stringify(fx);
  assert.equal(raw.includes('"uid"'), false, "fixture trang thai khong co khoa uid");
  assert.equal(raw.includes("phonenum"), false, "fixture trang thai khong co so dien thoai");
  assert.equal(raw.toLowerCase().includes("cookie"), false, "fixture trang thai khong co cookie");
});

test("2. APP JS VM: renderServices hien hop tinh trang dich vu day du so dem + tai khoan + danh sach chua kiem", async () => {
  const env = createServicesAppVm(() => buildCatalogResponse(), { svcHandler: statusHandler });
  await env.hooks.renderServices();
  await flush();
  const txt = allText(env);
  assert.ok(txt.includes("Tình trạng dịch vụ"), "hop co tieu de");
  assert.ok(txt.includes("wire 82"), "hop hien wire 82");
  assert.ok(txt.includes("zca 169"), "hop hien zca 169");
  assert.ok(txt.includes("native 48"), "hop hien native 48");
  assert.ok(txt.includes("multistep 15"), "hop hien multistep 15");
  assert.ok(txt.includes("legacy 6"), "hop hien legacy 6");
  assert.ok(txt.includes("upload 5"), "hop hien upload 5");
  assert.ok(txt.includes("manual 3"), "hop hien manual 3");
  assert.ok(txt.includes("mobile_only 1"), "hop hien mobile_only 1");
  assert.ok(txt.includes("chua_trien_khai 0"), "hop hien chua_trien_khai 0");
  assert.ok(txt.includes("184"), "hop hien unverified 184");
  // B8-sua1 M1 (DO truoc): nhan dong 184 khong duoc dung cum "Chưa kiểm chứng"
  // (trung voi muc "Danh sách chưa kiểm chứng (251)" ben duoi) — phai noi ro
  // day la so dich vu TRA unverified (zca hoac multistep).
  assert.ok(txt.includes("Trả unverified (zca hoặc multistep): 184"), "hop hien nhan unverified moi, khong nham voi danh sach 251");
  assert.equal(txt.includes("Chưa kiểm chứng (trả unverified)"), false, "khong con nhan cu gay nham voi danh sach chua kiem 251");
  assert.ok(txt.includes("Tài khoản chính"), "hop hien nhan tai khoan chinh");
  assert.ok(txt.includes("Tài khoản phụ"), "hop hien nhan tai khoan phu");
  assert.ok(txt.includes("đồng bộ: idle"), "hop hien trang thai dong bo tai khoan chinh");
  assert.ok(txt.includes("đồng bộ: logged_out"), "hop hien trang thai dong bo tai khoan phu");
  assert.ok(txt.includes("Danh sách chưa kiểm chứng (251)"), "hop hien danh sach chua kiem 251 muc");
  const lists = env.byId.get("svc-page").querySelectorAll(".svc-status-unv-list");
  assert.equal(lists.length, 1, "co 1 danh sach chua kiem");
  assert.equal(lists[0].children.length, 251, "danh sach chua kiem co 251 muc");
  assert.ok(env.fetchCalls.some((c) => c.url === "/api/svc/status"), "renderServices goi /api/svc/status");
  assert.equal(txt.includes("3000"), false, "hop khong lo uid");
});

test("3. APP JS VM: nut Xuat trace tai file da che, nut Lam moi goi lai trang thai", async () => {
  const env = createServicesAppVm(() => buildCatalogResponse(), { svcHandler: statusHandler });
  const created = [];
  const RealURL = env.ctx.URL;
  env.ctx.URL.createObjectURL = (blob) => { created.push(blob); return "blob:fake-trace"; };
  await env.hooks.renderServices();
  await flush();
  const traceBtn = findButton(env, "Xuất trace");
  assert.ok(traceBtn, "co nut Xuat trace");
  traceBtn.click();
  await flush(); await flush(); await flush();
  assert.ok(env.fetchCalls.some((c) => c.url === "/api/svc/status/trace"), "nut Xuat trace goi /api/svc/status/trace");
  assert.equal(created.length, 1, "tao 1 blob de tai");
  assert.equal(created[0].type, "text/plain;charset=utf-8");
  const text = await created[0].text();
  assert.ok(text.includes("wire: 82"), "trace co wire: 82");
  assert.ok(text.includes("unverified (zca hoac multistep): 184"), "trace co unverified 184");
  assert.equal(text.includes("cookie=") || text.includes("cookie:"), false, "trace khong chua gia tri cookie");
  const before = env.fetchCalls.filter((c) => c.url === "/api/svc/status").length;
  const refreshBtn = findButton(env, "Làm mới");
  assert.ok(refreshBtn, "co nut Lam moi");
  refreshBtn.click();
  await flush(); await flush(); await flush();
  const after = env.fetchCalls.filter((c) => c.url === "/api/svc/status").length;
  assert.ok(after > before, "nut Lam moi goi lai /api/svc/status");
  env.ctx.URL.createObjectURL = RealURL.createObjectURL;
});
