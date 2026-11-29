// Kiểm thử tính năng tải lên tệp/ảnh, khóa bảo mật 3 action phiên, cài đặt tài khoản/nhóm/PIN ẩn & svcBody:
// 1. Catalog & Security Lock: 12 action mới không còn manual; get_cookie/export_session/get_context giữ manual & khóa bảo mật.
// 2. setAccount() UI: đổi ảnh đại diện, xem/dùng lại/xóa kho ảnh đại diện cũ, đăng ký dùng thử Business, xác minh eKYC.
// 3. buildExtras() nhóm: #btn-change-group-avatar & #grp-avatar-file tải lên FormData tới /api/svc/change_group_avatar.
// 4. setPrivacy() PIN hội thoại ẩn: input password, kiểm tra định dạng/khớp, xác nhận, POST & xóa sạch ô nhập sau khi đặt.
// 5. svcBody() trên tab Dịch vụ: update_hidden_convers_pin, upload_attachment, scan_u_r_l.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const appJs = read("static/zalo/app.js");
const svcRs = read("src/rest/svc.rs");
const svcActions = read("src/rest/svc_actions.txt").trim().split(/\s+/);
const svcCatalog = JSON.parse(read("src/rest/svc_catalog.json"));
const svcKiemChung = JSON.parse(read("src/rest/svc_kiem_chung.json"));

const flush = async (ticks = 10) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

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
  if (val === "zalo_404_bo") return "zalo_404_bo";
  if (val === "co_tac_dung_chua_kiem") return "co_tac_dung_chua_kiem";
  if (val === "manual") return "manual";
  if (typeof val === "string" && val.startsWith("loi_")) return val;
  return "chua_kiem_chung";
}

function buildCatalogResponse() {
  const implMatch = svcRs.match(/pub\(super\)\s+const\s+IMPLEMENTED\s*:\s*&\[&str\]\s*=\s*&\[([^\]]+)\]/);
  assert.ok(implMatch, "Tìm thấy IMPLEMENTED trong src/rest/svc.rs");
  const implemented = new Set([...implMatch[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]));

  const kiemChung = {};
  const kiemChungMeta = {};
  const counts = {
    da_kiem_chung: 0,
    chua_kiem_chung: 0,
    co_tac_dung_chua_kiem: 0,
    manual: 0,
    zalo_404_bo: 0,
    loi: 0,
  };

  const services = svcActions.map((action) => {
    const meta = svcCatalog[action];
    const supported = implemented.has(action);
    const manualReason = typeof meta.manual === "string" ? meta.manual : null;
    const kcState = kiemChungState(svcKiemChung[action], manualReason !== null);

    if (kcState === "manual") counts.manual++;
    else if (kcState === "da_kiem_chung") counts.da_kiem_chung++;
    else if (kcState === "zalo_404_bo") counts.zalo_404_bo++;
    else if (kcState === "co_tac_dung_chua_kiem") counts.co_tac_dung_chua_kiem++;
    else if (kcState.startsWith("loi_")) counts.loi++;
    else counts.chua_kiem_chung++;

    kiemChung[action] = kcState;
    if (svcKiemChung[action] && typeof svcKiemChung[action] === "object" && !Array.isArray(svcKiemChung[action])) {
      kiemChungMeta[action] = svcKiemChung[action];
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

  return {
    services,
    counts: {
      total: services.length,
      supported: implemented.size,
      manual: services.length - implemented.size,
      total_96: 0,
      kiem_chung: kiemChung,
      kiem_chung_meta: kiemChungMeta,
      kiem_chung_counts: counts,
    },
    groups: [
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
    ],
    zca: { apis: [] },
    ui: {},
  };
}

class MockFormData {
  constructor() {
    this.entries = [];
  }
  append(key, value, filename) {
    this.entries.push([String(key), value, filename]);
  }
  get(key) {
    const found = this.entries.find(([k]) => k === key);
    return found ? found[1] : null;
  }
  getEntry(key) {
    return this.entries.find(([k]) => k === key) || null;
  }
  has(key) {
    return this.entries.some(([k]) => k === key);
  }
}

function createAppVm(options = {}) {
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
      type: "",
      files: [],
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
        if (k === "type") el.type = s;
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
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "acc-quick-row", "acc-quick", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "chat-notice", "msgs", "selbar", "composer",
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
  byId.get("toast").hidden = true;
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

  const safeSetTimeout = (fn, ms) => {
    const t = setTimeout(fn, ms);
    if (t && typeof t.unref === "function") t.unref();
    return t;
  };

  class MockImage {
    constructor() {
      this.naturalWidth = 256;
      this.naturalHeight = 256;
    }
    set src(_v) {
      queueMicrotask(() => {
        if (typeof this.onload === "function") this.onload();
      });
    }
  }

  const MockURL = Object.assign(URL, {
    createObjectURL: () => "blob:mock-url",
    revokeObjectURL: () => {},
  });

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
    Image: MockImage,
    confirm(msg) {
      confirmCalls.push(String(msg));
      return Boolean(confirmImpl(msg));
    },
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      const cleanUrl = urlStr.split("?")[0];
      const isFormData = init && init.body instanceof MockFormData;
      let parsedBody = null;
      if (isFormData) {
        parsedBody = init.body;
      } else if (init && typeof init.body === "string") {
        try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
      }
      fetchCalls.push({
        url: urlStr,
        cleanUrl,
        method: (init && init.method) || "GET",
        body: parsedBody,
        isFormData,
      });
      if (cleanUrl === "/api/svc/catalog") {
        const body = buildCatalogResponse();
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => body,
          text: async () => JSON.stringify(body),
        };
      }
      if (typeof options.fetchHandler === "function") {
        const custom = await options.fetchHandler(cleanUrl, init, parsedBody, urlStr);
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
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ ok: true, data: { ok: true } }),
        text: async () => '{"ok":true}',
      };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: MockFormData,
    CSS: { escape: (x) => String(x) },
    URL: MockURL,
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
    confirmCalls,
    fetchCalls,
    setConfirm(fnOrBool) {
      confirmImpl = typeof fnOrBool === "function" ? fnOrBool : () => Boolean(fnOrBool);
    },
  };
}

test("1. Catalog & Security Lock: 12 dịch vụ mới không còn manual; 3 dịch vụ phiên bị khóa bảo mật", async () => {
  const unlocked12 = [
    "change_account_avatar",
    "change_group_avatar",
    "delete_avatar",
    "reuse_avatar",
    "upload_attachment",
    "upload_product_photo",
    "upload_backup_chunk",
    "reset_hidden_convers_pin",
    "update_hidden_convers_pin",
    "register_trial_biz_account",
    "push_profile_verification_message",
    "scan_u_r_l",
  ];
  for (const action of unlocked12) {
    assert.ok(svcCatalog[action], `svc_catalog.json thiếu ${action}`);
    assert.equal(svcCatalog[action].manual, undefined, `${action} không được còn trường manual trong svc_catalog.json`);
    assert.notEqual(svcKiemChung[action], "manual", `${action} không được còn trạng thái manual trong svc_kiem_chung.json`);
  }

  const securityLocked3 = ["get_cookie", "export_session", "get_context"];
  for (const action of securityLocked3) {
    assert.equal(typeof svcCatalog[action].manual, "string", `${action} phải giữ manual trong svc_catalog.json`);
    assert.equal(svcKiemChung[action], "manual", `${action} phải giữ manual trong svc_kiem_chung.json`);
  }

  const { hooks } = createAppVm();
  const cat = await hooks.ensureCatalog();
  for (const action of securityLocked3) {
    const svc = cat.byAction.get(action);
    assert.ok(svc, `Catalog phải chứa ${action}`);
    assert.equal(svc._kc.key, "manual");
    const bodyEl = hooks.svcBody(svc);
    assert.ok(bodyEl.textContent.includes("Bị khóa để bảo mật"), `${action} phải hiển thị 'Bị khóa để bảo mật'`);
    assert.equal(bodyEl.textContent.includes("Đang làm"), false, `${action} không được hiển thị 'Đang làm'`);
    assert.equal(bodyEl.querySelectorAll("button").length, 0, `${action} không được có nút Chạy`);
  }
});

test("2. setAccount() UI: đổi ảnh đại diện, kho ảnh đại diện cũ, dùng thử Business & xác minh eKYC", async () => {
  const vmEnv = createAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/status") {
        return { login: true, uid: "u-me", phonenum: "84900000001", client: "web", sync: "running", ctrl: "running", version: "1.0.0" };
      }
      if (cleanUrl === "/api/svc/get_avatar_list") {
        return {
          ok: true,
          data: {
            items: [
              { photoId: "ph-1", avatar: "https://example.com/a1.png" },
              { photoId: "ph-2", photoUrl: "https://example.com/a2.png" },
            ],
          },
        };
      }
      return undefined;
    },
  });
  const { hooks, byId, confirmCalls, fetchCalls, setConfirm } = vmEnv;
  hooks.S.uid = "u-me";
  hooks.S.setSec = "account";
  hooks.setTab("settings");
  await flush();

  const secAvatar = byId.get("set-account-avatar");
  assert.ok(secAvatar, "Phải render #set-account-avatar");
  const fileInput = byId.get("acc-avatar-file");
  const uploadBtn = byId.get("acc-avatar-upload");
  const listBtn = byId.get("acc-avatar-list-btn");
  const bizBtn = byId.get("acc-biz-trial");
  const verifyBtn = byId.get("acc-verify-profile");
  assert.ok(fileInput && uploadBtn && listBtn && bizBtn && verifyBtn);
  assert.ok(secAvatar.contains(fileInput));
  assert.ok(secAvatar.contains(uploadBtn));
  assert.ok(secAvatar.contains(listBtn));

  // Bấm Đổi ảnh đại diện khi chưa chọn tệp -> hiện toast, không gửi request
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  uploadBtn.click();
  await flush();
  assert.equal(byId.get("toast").hidden, false);
  assert.ok(byId.get("toast").textContent.includes("chọn tệp ảnh"), byId.get("toast").textContent);
  assert.equal(fetchCalls.length, 0);
  assert.equal(confirmCalls.length, 0);

  // Chọn file PNG hợp lệ + hủy confirm -> 0 request
  const pngFile = { name: "me.png", type: "image/png", size: 2048 };
  fileInput.files = [pngFile];
  setConfirm(false);
  uploadBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  assert.equal(fetchCalls.length, 0);

  // Xác nhận -> POST FormData với confirm="true" và file tới /api/svc/change_account_avatar
  setConfirm(true);
  uploadBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 2);
  const avatarPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/change_account_avatar");
  assert.equal(avatarPosts.length, 1);
  assert.equal(avatarPosts[0].method, "POST");
  assert.equal(avatarPosts[0].isFormData, true);
  assert.equal(avatarPosts[0].body.get("confirm"), "true");
  const fileEntry = avatarPosts[0].body.getEntry("file");
  assert.ok(fileEntry, "FormData phải chứa trường file");
  assert.equal(fileEntry[1], pngFile);
  assert.equal(fileEntry[2], "me.png");

  // Bấm #acc-avatar-list-btn -> gọi /api/svc/get_avatar_list & render danh sách
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  listBtn.click();
  await flush();
  assert.equal(fetchCalls.filter((c) => c.cleanUrl === "/api/svc/get_avatar_list").length, 1);
  const cards = byId.get("acc-avatar-list").querySelectorAll(".avatar-hist-card");
  assert.equal(cards.length, 2);

  // Bấm "Dùng lại" -> gọi uiConfirm rồi POST {photoId, confirm: true} tới /api/svc/reuse_avatar
  const reuseBtn = cards[0].querySelectorAll("button").find((b) => b.textContent === "Dùng lại");
  assert.ok(reuseBtn, "Thẻ ảnh cũ phải có nút Dùng lại");
  reuseBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  const reusePosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/reuse_avatar");
  assert.equal(reusePosts.length, 1);
  assert.equal(reusePosts[0].method, "POST");
  assert.deepEqual(reusePosts[0].body, { photoId: "ph-1", confirm: true });

  // Bấm "Xóa" -> gọi uiConfirm rồi POST {photoId, confirm: true} tới /api/svc/delete_avatar
  const delBtn = cards[0].querySelectorAll("button").find((b) => b.textContent === "Xóa");
  assert.ok(delBtn, "Thẻ ảnh cũ phải có nút Xóa");
  delBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 2);
  const delPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/delete_avatar");
  assert.equal(delPosts.length, 1);
  assert.equal(delPosts[0].method, "POST");
  assert.deepEqual(delPosts[0].body, { photoId: "ph-1", confirm: true });

  // Bấm #acc-biz-trial -> gọi uiConfirm rồi POST {confirm: true} tới /api/svc/register_trial_biz_account
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  bizBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  const bizPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/register_trial_biz_account");
  assert.equal(bizPosts.length, 1);
  assert.deepEqual(bizPosts[0].body, { confirm: true });

  // Bấm #acc-verify-profile -> gọi uiConfirm rồi POST {confirm: true} tới /api/svc/push_profile_verification_message
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  verifyBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  const verifyPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/push_profile_verification_message");
  assert.equal(verifyPosts.length, 1);
  assert.deepEqual(verifyPosts[0].body, { confirm: true });
});

test("3. Bảng thông tin nhóm (buildExtras): #btn-change-group-avatar & #grp-avatar-file tải ảnh nhóm", async () => {
  const vmEnv = createAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_group_info") {
        return { data: { gridInfoMap: { "g-777": { name: "Nhóm Ảnh", creatorId: "u-me", adminIds: [] } } } };
      }
      if (cleanUrl === "/api/svc/get_mute") return { data: { groupChatEntries: [], chatEntries: [] } };
      if (cleanUrl === "/api/svc/get_hidden_conversations") return { data: { threads: [] } };
      if (cleanUrl === "/api/svc/get_group_link") return { data: { enabled: 0 } };
      if (cleanUrl === "/api/svc/get_list_board") return { data: { items: [] } };
      if (cleanUrl === "/api/svc/get_pin_conversations") return { data: { conversations: [] } };
      return undefined;
    },
  });
  const { hooks, byId, confirmCalls, fetchCalls, setConfirm } = vmEnv;
  hooks.S.uid = "u-me";
  hooks.S.cur = { id: "g-777", type: "group", name: "Nhóm Ảnh" };
  hooks.renderInfo();
  await flush();

  const infoEl = byId.get("info");
  const grpBtn = byId.get("btn-change-group-avatar");
  const grpFile = byId.get("grp-avatar-file");
  assert.ok(grpBtn && infoEl.contains(grpBtn), "Phải render #btn-change-group-avatar trong #info");
  assert.ok(grpFile && infoEl.contains(grpFile), "Phải render #grp-avatar-file trong #info");
  assert.equal(grpFile.getAttribute("accept"), "image/jpeg,image/png,image/webp");

  const pngFile = { name: "group.png", type: "image/png", size: 4096 };
  grpFile.files = [pngFile];

  // Hủy confirm -> 0 request tới change_group_avatar
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  setConfirm(false);
  grpFile.dispatchEvent({ type: "change" });
  await flush();
  assert.equal(confirmCalls.length, 1);
  assert.equal(fetchCalls.filter((c) => c.cleanUrl === "/api/svc/change_group_avatar").length, 0);

  // Đồng ý confirm -> POST FormData với thread_id, type="group", confirm="true", file
  grpFile.files = [pngFile];
  setConfirm(true);
  grpFile.dispatchEvent({ type: "change" });
  await flush();
  assert.equal(confirmCalls.length, 2);
  const posts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/change_group_avatar");
  assert.equal(posts.length, 1);
  assert.equal(posts[0].method, "POST");
  assert.equal(posts[0].isFormData, true);
  assert.equal(posts[0].body.get("thread_id"), "g-777");
  assert.equal(posts[0].body.get("type"), "group");
  assert.equal(posts[0].body.get("confirm"), "true");
  const fileEntry = posts[0].body.getEntry("file");
  assert.ok(fileEntry);
  assert.equal(fileEntry[1], pngFile);
  assert.equal(fileEntry[2], "group.png");
});

test("4. Quyền riêng tư (setPrivacy): PIN hội thoại ẩn là input password, kiểm tra hợp lệ, confirm & xóa sau gửi", async () => {
  const vmEnv = createAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_settings") {
        return { data: { show_online_status: 1 } };
      }
      return undefined;
    },
  });
  const { hooks, byId, confirmCalls, fetchCalls, setConfirm } = vmEnv;
  hooks.S.uid = "u-me";
  hooks.S.setSec = "privacy";
  hooks.setTab("settings");
  await flush();

  const pin1 = byId.get("pv-hidden-pin");
  const pin2 = byId.get("pv-hidden-pin2");
  const saveBtn = byId.get("pv-hidden-pin-save");
  const resetBtn = byId.get("pv-hidden-pin-reset");
  assert.ok(pin1 && pin2 && saveBtn && resetBtn);
  assert.equal(pin1.tagName, "INPUT");
  assert.equal(pin1.type, "password");
  assert.equal(pin2.tagName, "INPUT");
  assert.equal(pin2.type, "password");

  // Từ chối PIN không hợp lệ ("12", "abcd") và PIN không khớp mà không gọi confirm hay API
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  for (const [a, b] of [["12", "12"], ["abcd", "abcd"], ["1234", "5678"]]) {
    pin1.value = a;
    pin2.value = b;
    saveBtn.click();
    await flush();
    assert.equal(confirmCalls.length, 0, `Không được gọi confirm với PIN (${a}, ${b})`);
    assert.equal(fetchCalls.length, 0, `Không được gửi API với PIN (${a}, ${b})`);
  }

  // PIN hợp lệ "1234" khớp nhau + hủy confirm -> 0 request
  pin1.value = "1234";
  pin2.value = "1234";
  setConfirm(false);
  saveBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  assert.equal(fetchCalls.length, 0);

  // Đồng ý confirm -> POST {pin: "1234", confirm: true} tới /api/svc/update_hidden_convers_pin và xóa sạch 2 ô PIN
  setConfirm(true);
  saveBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 2);
  const updatePosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/update_hidden_convers_pin");
  assert.equal(updatePosts.length, 1);
  assert.equal(updatePosts[0].method, "POST");
  assert.deepEqual(updatePosts[0].body, { pin: "1234", confirm: true });
  assert.equal(pin1.value, "", "Ô #pv-hidden-pin phải được xóa sạch sau khi gửi");
  assert.equal(pin2.value, "", "Ô #pv-hidden-pin2 phải được xóa sạch sau khi gửi");

  // Bấm #pv-hidden-pin-reset -> gọi uiConfirm rồi POST {confirm: true} tới /api/svc/reset_hidden_convers_pin
  fetchCalls.length = 0;
  confirmCalls.length = 0;
  resetBtn.click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  const resetPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/reset_hidden_convers_pin");
  assert.equal(resetPosts.length, 1);
  assert.equal(resetPosts[0].method, "POST");
  assert.deepEqual(resetPosts[0].body, { confirm: true });
});

test("5. Tab Dịch vụ svcBody: update_hidden_convers_pin, upload_attachment & scan_u_r_l", async () => {
  const vmEnv = createAppVm();
  const { hooks, confirmCalls, fetchCalls, setConfirm } = vmEnv;
  const cat = await hooks.ensureCatalog();

  // 5a) update_hidden_convers_pin
  const pinSvc = cat.byAction.get("update_hidden_convers_pin");
  assert.ok(pinSvc);
  const pinBody = hooks.svcBody(pinSvc);
  const pinInput = pinBody.querySelector("#svc-update_hidden_convers_pin-pin");
  assert.ok(pinInput, "Phải render #svc-update_hidden_convers_pin-pin");
  assert.equal(pinInput.type, "password");
  pinInput.value = "4321";

  fetchCalls.length = 0;
  confirmCalls.length = 0;
  setConfirm(true);
  pinBody.querySelector("button.warn-btn").click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  const pinPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/update_hidden_convers_pin");
  assert.equal(pinPosts.length, 1);
  assert.deepEqual(pinPosts[0].body, { confirm: true, pin: "4321" });
  assert.equal(pinInput.value, "", "Ô PIN trong svcBody phải được xóa sạch sau khi gửi");

  // 5b) upload_attachment
  const uploadSvc = cat.byAction.get("upload_attachment");
  assert.ok(uploadSvc);
  hooks.S.cur = { id: "u-55", type: "user", name: "Bạn A" };
  const uploadBody = hooks.svcBody(uploadSvc);
  const uploadInputs = uploadBody.querySelectorAll("input");
  assert.equal(uploadInputs.length, 1, "upload_attachment chỉ được có 1 input file (không có ô nhập đường dẫn/URL)");
  const attachInput = uploadBody.querySelector("#svc-upload_attachment-file");
  assert.ok(attachInput);
  assert.equal(attachInput.type, "file");
  assert.equal(attachInput.getAttribute("accept"), null, "upload_attachment không được giới hạn accept='image/*'");

  const docFile = { name: "tailieu.pdf", type: "application/pdf", size: 5120 };
  attachInput.files = [docFile];
  fetchCalls.length = 0;
  uploadBody.querySelector("button.btn").click();
  await flush();
  const uploadPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/upload_attachment");
  assert.equal(uploadPosts.length, 1);
  assert.equal(uploadPosts[0].isFormData, true);
  assert.equal(uploadPosts[0].body.get("thread_id"), "u-55");
  assert.equal(uploadPosts[0].body.get("type"), "user");
  const upEntry = uploadPosts[0].body.getEntry("file");
  assert.ok(upEntry);
  assert.equal(upEntry[1], docFile);
  assert.equal(upEntry[2], "tailieu.pdf");

  // 5c) scan_u_r_l
  const scanSvc = cat.byAction.get("scan_u_r_l");
  assert.ok(scanSvc);
  const scanBody = hooks.svcBody(scanSvc);
  const urlInput = scanBody.querySelector("#svc-scan_u_r_l-url");
  assert.ok(urlInput, "Phải render #svc-scan_u_r_l-url");
  urlInput.value = "https://example.com/check";
  fetchCalls.length = 0;
  scanBody.querySelector("button.btn").click();
  await flush();
  const scanPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/scan_u_r_l");
  assert.equal(scanPosts.length, 1);
  assert.equal(scanPosts[0].method, "POST");
  assert.deepEqual(scanPosts[0].body, { url: "https://example.com/check" });

  // 5d) upload_product_photo & upload_backup_chunk + reset file/PIN khi lỗi
  assert.equal(attachInput.value, "", "Input file trong svcBody phải được reset trong finally");

  const prodSvc = cat.byAction.get("upload_product_photo");
  assert.ok(prodSvc);
  const prodBody = hooks.svcBody(prodSvc);
  const prodInput = prodBody.querySelector("#svc-upload_product_photo-file");
  assert.equal(prodInput.getAttribute("accept"), "image/jpeg,image/png,image/webp");

  const backupSvc = cat.byAction.get("upload_backup_chunk");
  assert.ok(backupSvc);
  const backupBody = hooks.svcBody(backupSvc);
  const backupInput = backupBody.querySelector("#svc-upload_backup_chunk-file");
  const backupField = backupBody.querySelector("#svc-upload_backup_chunk-field_name");
  assert.equal(backupInput.getAttribute("accept"), null);
  assert.ok(backupField);
  backupInput.files = [{ name: "chunk.bin", type: "application/octet-stream", size: 128 }];
  backupInput.value = "C:\\fakepath\\chunk.bin";
  backupField.value = "chunkContent";
  fetchCalls.length = 0;
  backupBody.querySelector("button.btn").click();
  await flush();
  const backupPosts = fetchCalls.filter((c) => c.cleanUrl === "/api/svc/upload_backup_chunk");
  assert.equal(backupPosts.length, 1);
  assert.equal(backupPosts[0].isFormData, true);
  assert.equal(backupPosts[0].body.get("field_name"), "chunkContent");
  assert.equal(backupInput.value, "", "Input file backup phải được reset trong finally");

  // Kiểm tra finally xóa PIN kể cả khi API trả lỗi
  const vmErr = createAppVm({
    fetchHandler: async (url) => {
      if (url === "/api/svc/update_hidden_convers_pin") {
        return { error: "upstream_fail" };
      }
      return undefined;
    },
  });
  const catErr = await vmErr.hooks.ensureCatalog();
  const pinErrBody = vmErr.hooks.svcBody(catErr.byAction.get("update_hidden_convers_pin"));
  const pinErrInput = pinErrBody.querySelector("#svc-update_hidden_convers_pin-pin");
  pinErrInput.value = "9876";
  vmErr.setConfirm(true);
  pinErrBody.querySelector("button.warn-btn").click();
  await flush();
  assert.equal(pinErrInput.value, "", "Ô PIN phải được xóa sạch kể cả khi API lỗi");
});

test("6. Kho ảnh đại diện lọc URL không an toàn (safeUrl) và reset avatarFile khi upload lỗi", async () => {
  const vmEnv = createAppVm({
    fetchHandler: async (url) => {
      if (url === "/api/status") {
        return { login: true, uid: "u-self", client: "web", sync: "running", ctrl: "running", ws: { active: true } };
      }
      if (url === "/api/svc/get_avatar_list") {
        return {
          ok: true,
          data: {
            items: [
              { photoId: "p-safe", avatar: "https://cdn.example.com/ok.jpg" },
              { photoId: "p-xss", avatar: "javascript:alert(1)" },
              { photoId: "p-data", avatar: "data:image/svg+xml,<svg/>" },
            ],
          },
        };
      }
      if (url === "/api/svc/change_account_avatar") {
        return { error: "upload_failed" };
      }
      return undefined;
    },
  });
  const accEl = await vmEnv.hooks.setAccount();
  accEl.querySelector("#acc-avatar-list-btn").click();
  await flush();
  const imgs = accEl.querySelectorAll("#acc-avatar-list img.avatar-hist-thumb");
  assert.equal(imgs.length, 1, "Chỉ URL https hợp lệ mới được render thành <img>");
  assert.equal(imgs[0].getAttribute("src"), "https://cdn.example.com/ok.jpg");
  assert.equal(accEl.querySelectorAll("#acc-avatar-list .avatar-hist-empty").length, 2, "URL không an toàn phải rơi về placeholder an toàn");

  const avatarFile = accEl.querySelector("#acc-avatar-file");
  avatarFile.files = [{ name: "bad.png", type: "image/png", size: 1024 }];
  avatarFile.value = "C:\\fakepath\\bad.png";
  vmEnv.setConfirm(true);
  accEl.querySelector("#acc-avatar-upload").click();
  await flush();
  assert.equal(avatarFile.value, "", "avatarFile phải được reset trong finally kể cả khi upload lỗi");
});
