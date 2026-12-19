"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const AI_AUTOREPLY_JS_PATH = path.join(__dirname, "..", "static", "zalo", "ai-autoreply.js");
const AI_SETTINGS_JS_PATH = path.join(__dirname, "..", "static", "zalo", "ai-settings.js");
const APP_CSS_PATH = path.join(__dirname, "..", "static", "zalo", "app.css");

function createMockEnv(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();

  const matchesSingle = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    const s = String(sel || "").trim();
    if (!s) return false;
    if (s.startsWith("#")) return node.id === s.slice(1);
    if (s.startsWith(".")) {
      const nodeCls = String(node.className || "").split(/\s+/).filter(Boolean);
      const wantCls = s.slice(1).split(".").filter(Boolean);
      return wantCls.every((c) => nodeCls.includes(c));
    }
    const attrM = /^([a-zA-Z0-9_-]*)\[([^=\]]+)(?:="([^"]*)")?\]$/.exec(s);
    if (attrM) {
      if (attrM[1] && String(node.tagName || "").toLowerCase() !== attrM[1].toLowerCase()) return false;
      const val = node.getAttribute(attrM[2]);
      return attrM[3] !== undefined ? val === attrM[3] : val !== null;
    }
    return String(node.tagName || "").toLowerCase() === s.toLowerCase();
  };

  const matchesSelector = (node, sel) => {
    const parts = String(sel || "").split(",").map((x) => x.trim()).filter(Boolean);
    return parts.some((part) => {
      const chain = part.split(/\s+/).filter(Boolean);
      if (chain.length <= 1) return matchesSingle(node, part);
      if (!matchesSingle(node, chain[chain.length - 1])) return false;
      let cur = node.parentNode;
      for (let i = chain.length - 2; i >= 0; i--) {
        while (cur && !matchesSingle(cur, chain[i])) cur = cur.parentNode;
        if (!cur) return false;
        cur = cur.parentNode;
      }
      return true;
    });
  };

  const findAll = (root, sel, out = []) => {
    for (const c of root?.children || []) {
      if (matchesSelector(c, sel)) out.push(c);
      findAll(c, sel, out);
    }
    return out;
  };
  const findOne = (root, sel) => findAll(root, sel)[0] || null;

  let body;
  let documentElement;

  const makeText = (v) => ({
    nodeType: 3,
    nodeValue: String(v ?? ""),
    parentNode: null,
    get textContent() { return this.nodeValue; },
    set textContent(val) { this.nodeValue = String(val ?? ""); },
    remove() {
      if (this.parentNode) this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
      this.parentNode = null;
    },
  });

  const makeEl = (id, tag = "div") => {
    let text = "";
    const attrs = Object.create(null);
    const classes = new Set();

    const el = {
      id: id || "",
      nodeType: 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "" },
      dataset: {},
      children: [],
      listeners: {},
      firstChild: null,
      parentNode: null,
      parentElement: null,
      value: "",
      checked: false,
      disabled: false,
      selected: false,
      multiple: false,
      accept: "",
      files: [],
      type: "",
      placeholder: "",
      href: "",
      target: "",
      rel: "",
      offsetWidth: 240,
      offsetHeight: 380,
      get hidden() { return Boolean(attrs.hidden !== undefined && attrs.hidden !== "false"); },
      set hidden(v) {
        if (v) attrs.hidden = "";
        else delete attrs.hidden;
      },
      get className() { return [...classes].join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = [...classes].join(" ");
      },
      get childNodes() { return this.children; },
      get selectedOptions() {
        return findAll(this, "option").filter((o) => o.selected || o.value === this.value);
      },
      get isConnected() {
        let cur = this;
        while (cur) {
          if (cur === body || cur === documentElement) return true;
          cur = cur.parentNode;
        }
        return false;
      },
      classList: {
        add(...xs) { xs.forEach((x) => x && classes.add(x)); attrs.class = [...classes].join(" "); },
        remove(...xs) { xs.forEach((x) => x && classes.delete(x)); attrs.class = [...classes].join(" "); },
        toggle(x, f) {
          if (f === undefined) {
            if (classes.has(x)) classes.delete(x);
            else classes.add(x);
          } else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = [...classes].join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const event = Object.assign({
          target: el,
          currentTarget: el,
          defaultPrevented: false,
          preventDefault() { event.defaultPrevented = true; },
          stopPropagation() {},
        }, ev);
        for (const fn of [...(this.listeners[event.type] || [])]) fn.call(el, event);
        return event;
      },
      appendChild(c) {
        if (!c) return c;
        if (c.parentNode && Array.isArray(c.parentNode.children)) {
          c.parentNode.children = c.parentNode.children.filter((x) => x !== c);
        }
        if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        this.children.push(c);
        this.firstChild = this.children[0] || null;
        return c;
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c === null || c === undefined || c === false) continue;
          this.appendChild(typeof c === "object" ? c : document.createTextNode(c));
        }
      },
      replaceChildren(...cs) {
        for (const ch of this.children) { if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; } }
        this.children = [];
        this.firstChild = null;
        this.append(...cs);
      },
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
          this.parentNode.firstChild = this.parentNode.children[0] || null;
        }
        this.parentNode = null;
        this.parentElement = null;
        if (this.id && elements.get(this.id) === this) elements.delete(this.id);
      },
      removeChild(c) {
        this.children = this.children.filter((x) => x !== c);
        this.firstChild = this.children[0] || null;
        if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
        return c;
      },
      contains(other) {
        if (other === this) return true;
        for (const c of this.children) {
          if (c === other) return true;
          if (c && c.contains && c.contains(other)) return true;
        }
        return false;
      },
      closest(sel) {
        let cur = this;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
      focus() { document.activeElement = el; },
      click() { return this.dispatchEvent({ type: "click", target: this }); },
      getBoundingClientRect() { return { left: 8, right: 64, top: 90, bottom: 130, width: 56, height: 40 }; },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        if (k === "id") { this.id = s; elements.set(s, this); }
        else if (k === "class") this.className = s;
        else if (k === "value") this.value = s;
        else if (k === "type") this.type = s;
        else if (k === "placeholder") this.placeholder = s;
        else if (k === "href") this.href = s;
        else if (k === "target") this.target = s;
        else if (k === "rel") this.rel = s;
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          this.dataset[camel] = s;
        }
        attrs[k] = s;
      },
      getAttribute(k) {
        if (k === "id") return this.id || null;
        if (k === "class") return this.className || null;
        return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
      },
      querySelector(sel) { return findOne(this, sel); },
      querySelectorAll(sel) { return findAll(this, sel); },
      get textContent() {
        if (this.children.length === 0) return text;
        return this.children.map((c) => (typeof c === "string" ? c : c.textContent)).join("");
      },
      set textContent(v) {
        text = String(v ?? "");
        this.children = [];
        this.firstChild = null;
      },
    };
    if (id) elements.set(id, el);
    return el;
  };

  documentElement = makeEl("", "html");
  body = makeEl("", "body");
  documentElement.appendChild(body);

  const document = {
    documentElement,
    body,
    activeElement: body,
    createElement(tag) { return makeEl("", tag); },
    createElementNS(_ns, tag) { return makeEl("", tag); },
    createTextNode(v) { return makeText(v); },
    getElementById(id) {
      const found = findOne(documentElement, "#" + id);
      if (found) return found;
      const cached = elements.get(id);
      return cached && cached.isConnected ? cached : null;
    },
    querySelector(sel) { return findOne(documentElement, sel); },
    querySelectorAll(sel) { return findAll(documentElement, sel); },
    addEventListener(t, fn, cap) {
      const arr = docListeners.get(t) || [];
      arr.push({ fn, cap: Boolean(cap) });
      docListeners.set(t, arr);
    },
    removeEventListener(t, fn, cap) {
      const arr = (docListeners.get(t) || []).filter((x) => !(x.fn === fn && x.cap === Boolean(cap)));
      docListeners.set(t, arr);
    },
    dispatchEvent(ev) {
      const event = Object.assign({
        target: body,
        defaultPrevented: false,
        preventDefault() { event.defaultPrevented = true; },
        stopPropagation() {},
      }, ev);
      for (const entry of [...(docListeners.get(event.type) || [])]) {
        entry.fn.call(document, event);
      }
      return event;
    },
  };

  class MockFormData {
    constructor() { this._entries = []; }
    append(k, v, name) { this._entries.push([k, v, name]); }
    get(k) { const found = this._entries.find((e) => e[0] === k); return found ? found[1] : null; }
  }

  class MockFile {
    constructor(parts, name, options = {}) {
      this._parts = parts;
      this.name = name;
      this.type = options.type || "text/plain";
      this.size = options.size !== undefined
        ? options.size
        : parts.reduce((acc, p) => acc + Buffer.byteLength(String(p)), 0);
    }
    async text() { return this._parts.map((p) => String(p)).join(""); }
  }

  const windowObj = {
    document,
    innerWidth: 1280,
    innerHeight: 800,
    prompt() { throw new Error("window.prompt must NOT be called"); },
    confirm() { throw new Error("window.confirm must NOT be called"); },
    fetch: opts.fetch || (async () => ({ ok: true, status: 200, async json() { return {}; } })),
  };
  if (opts.RaloErrors) {
    windowObj.RaloErrors = opts.RaloErrors;
  }

  const ctx = vm.createContext({
    window: windowObj,
    document,
    console,
    setTimeout,
    clearTimeout,
    encodeURIComponent,
    decodeURIComponent,
    URLSearchParams,
    FormData: MockFormData,
    File: MockFile,
    Blob: MockFile,
    fetch: windowObj.fetch,
  });

  const arCode = fs.readFileSync(AI_AUTOREPLY_JS_PATH, "utf8");
  vm.runInContext(arCode, ctx, { filename: AI_AUTOREPLY_JS_PATH });
  const settingsCode = fs.readFileSync(AI_SETTINGS_JS_PATH, "utf8");
  vm.runInContext(settingsCode, ctx, { filename: AI_SETTINGS_JS_PATH });

  const h = (tag, props, ...kids) => {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(props || {})) {
      if (v == null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "text") el.textContent = v;
      else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
      else if (k === "style") el.style.cssText = v;
      else if (k === "checked") el.checked = Boolean(v);
      else if (k === "disabled") el.disabled = Boolean(v);
      else if (k === "selected") el.selected = Boolean(v);
      else el.setAttribute(k, v === true ? "" : v);
    }
    for (const c of kids.flat()) {
      if (c == null || c === false) continue;
      el.append(c.nodeType ? c : document.createTextNode(String(c)));
    }
    return el;
  };
  const svg = (name) => {
    const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    s.setAttribute("class", "i");
    s.setAttribute("data-i", name);
    return s;
  };
  const put = (el, ...kids) => el.replaceChildren(...kids.flat().filter((k) => k != null && k !== false));
  const section = (id, title, ...kids) => h("div", { class: "card", id }, h("h3", {}, title), ...kids);

  return {
    RaloAiSettings: windowObj.RaloAiSettings,
    RaloAiAutoReply: windowObj.RaloAiAutoReply,
    document,
    window: windowObj,
    h,
    svg,
    put,
    section,
  };
}

function tick() {
  return new Promise((resolve) => setTimeout(resolve, 0));
}

describe("Chỉ nội dung gắn — Safari 15, ES2020, DOM safety & chuẩn hoá", () => {
  it("kiểm tra Safari 15 / ES2020, không innerHTML =, không :has() trong app.css, không đường dẫn tuyệt đối", () => {
    const src = fs.readFileSync(AI_AUTOREPLY_JS_PATH, "utf8");
    const forbidden = [
      "Object.hasOwn",
      ".at(",
      ".replaceAll(",
      "structuredClone",
      "randomUUID",
      "AbortSignal.timeout",
      ".showModal(",
      "window.prompt",
      ".findLast(",
      ".toSorted(",
    ];
    for (const tok of forbidden) {
      assert.equal(src.includes(tok), false, "Forbidden token in ai-autoreply.js: " + tok);
    }
    assert.equal(/innerHTML\s*=/.test(src), false, "Must not assign innerHTML");
    assert.equal(/<script/i.test(src), false, "Must not embed <script");
    assert.equal((src.match(/window\.RaloErrors\.text\(/g) || []).length, 1, "window.RaloErrors.text should only appear inside formatErrorText");
    assert.equal(src.includes("function formatErrorText("), true, "Must define formatErrorText helper");
    for (const badPath of ["/Users/", "/home/"]) {
      assert.equal(src.includes(badPath), false, "Absolute host path found in ai-autoreply.js: " + badPath);
    }

    const css = fs.readFileSync(APP_CSS_PATH, "utf8");
    const aiMarker = "/* ---- Menu Chức năng";
    const idx = css.indexOf(aiMarker);
    assert.ok(idx >= 0);
    assert.equal(css.slice(idx).includes(":has("), false, "Must not use :has() in AI CSS");
    for (const cls of [
      ".ai-ar-strict-wrap",
      ".ai-ar-strict-note",
      ".ai-ar-source-mode-field.is-disabled",
      ".ai-ar-mcp-wrap.is-disabled",
      ".ai-ar-grounding-warn",
    ]) {
      assert.ok(css.slice(idx).includes(cls), "Missing CSS rule: " + cls);
    }
  });

  it("normalizeConfig và normalizeSpecificRule mặc định chi_noi_dung: false và ép dung_cong_cu: false khi chi_noi_dung: true", () => {
    const env = createMockEnv();
    const { normalizeConfig, normalizeSpecificRule } = env.RaloAiAutoReply;

    // Cấu hình cũ không có chi_noi_dung -> mặc định false
    const legacyCfg = normalizeConfig({
      bat_tong: true,
      nguoi_la: { bat: true, data_scope: ["cat_pub"] },
      danh_ba: { bat: true, dung_cong_cu: true, mcp_server_ids: ["srv1"] },
      nguoi_cu_the: [{ id: "u_1", ten: "Bạn A", bat: true }],
      nhom: [{ id: "g_1", label: "Nhóm A", bat: true, dung_cong_cu: true }],
    });
    assert.equal(legacyCfg.nguoi_la.chi_noi_dung, false);
    assert.equal(legacyCfg.nguoi_la.dung_kb, true);
    assert.equal(legacyCfg.nguoi_la.dung_cong_cu, false);
    assert.equal(legacyCfg.danh_ba.chi_noi_dung, false);
    assert.equal(legacyCfg.danh_ba.dung_kb, false);
    assert.equal(legacyCfg.danh_ba.dung_cong_cu, true);
    assert.equal(legacyCfg.nguoi_cu_the[0].chi_noi_dung, false);
    assert.equal(legacyCfg.nguoi_cu_the[0].dung_kb, true);
    assert.equal(legacyCfg.nhom[0].chi_noi_dung, false);
    assert.equal(legacyCfg.nhom[0].dung_kb, false);
    assert.equal(legacyCfg.nhom[0].dung_cong_cu, true);

    // Khi chi_noi_dung: true -> ép dung_cong_cu: false và giữ/bật dung_kb: true
    const strictCfg = normalizeConfig({
      bat_tong: true,
      nguoi_la: { bat: true, chi_noi_dung: true, dung_cong_cu: true },
      danh_ba: { bat: true, chi_noi_dung: 1, dung_cong_cu: true },
      nguoi_cu_the: [{ id: "u_2", label: "Khách B", bat: true, chi_noi_dung: true, dung_cong_cu: true }],
      nhom: [{ id: "g_2", ten: "Nhóm B", bat: true, chi_noi_dung: true, dung_cong_cu: true }],
    });
    assert.equal(strictCfg.nguoi_la.chi_noi_dung, true);
    assert.equal(strictCfg.nguoi_la.dung_kb, true);
    assert.equal(strictCfg.nguoi_la.dung_cong_cu, false);
    assert.equal(strictCfg.danh_ba.chi_noi_dung, true);
    assert.equal(strictCfg.danh_ba.dung_kb, true);
    assert.equal(strictCfg.danh_ba.dung_cong_cu, false);
    assert.equal(strictCfg.nguoi_cu_the[0].chi_noi_dung, true);
    assert.equal(strictCfg.nguoi_cu_the[0].dung_kb, true);
    assert.equal(strictCfg.nguoi_cu_the[0].dung_cong_cu, false);
    assert.equal(strictCfg.nhom[0].chi_noi_dung, true);
    assert.equal(strictCfg.nhom[0].dung_kb, true);
    assert.equal(strictCfg.nhom[0].dung_cong_cu, false);

    const specStrict = normalizeSpecificRule({
      id: "u_9",
      label: "Khách VIP",
      bat: true,
      chi_noi_dung: true,
      dung_cong_cu: true,
    });
    assert.equal(specStrict.chi_noi_dung, true);
    assert.equal(specStrict.dung_kb, true);
    assert.equal(specStrict.dung_cong_cu, false);
  });
});

describe("Chỉ nội dung gắn — Ma trận 4 loại hàng & Lưu cấu hình", () => {
  it("hiển thị công tắc ở đủ 4 loại hàng, khoá MCP khi bật, mở lại khi tắt và lưu đúng PUT /api/ai/autoreply", async () => {
    const calls = [];
    let configState = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      mcp_servers: [
        { id: "crm_srv", name: "CRM Nội Bộ", url: "https://mcp.example.com/crm", allow_private: true, timeout_s: 15, has_auth: false, auth_hint: "" },
      ],
      nguoi_la: { bat: false, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], chi_noi_dung: false, dung_cong_cu: false, mcp_server_ids: [] },
      danh_ba: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], chi_noi_dung: false, dung_cong_cu: true, mcp_server_ids: ["crm_srv"] },
      nguoi_cu_the: [
        { id: "u_vip", ten: "Khách VIP", bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], chi_noi_dung: false, dung_cong_cu: true, mcp_server_ids: ["crm_srv"] },
      ],
      nhom: [
        { id: "grp_cskh", ten: "Nhóm CSKH", bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], chi_noi_dung: false, dung_cong_cu: false, mcp_server_ids: [] },
      ],
    };

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [{ id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" }],
        };
      }
      if (url === "/api/ai/autoreply" && method === "GET") return { config: configState };
      if (url === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        configState = Object.assign({}, body);
        delete configState.confirm;
        return { ok: true, config: configState };
      }
      if (url === "/api/ai/kb/categories") {
        return { categories: [{ id: "cat_pub", label: "Bảng giá", cong_khai: true, description: "" }] };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs")) return { docs: [] };
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const submitConfirmModal = async (secret = "pin-strict-1") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      assert.ok(dlg, "Phải hiển thị hộp thoại xác nhận");
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      dlg.querySelector(".btn.primary").click();
      await tick();
    };

    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h, svg: env.svg, put: env.put, section: env.section,
      api, toast: () => {}, uiConfirm: async () => true, S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    const strangerCard = root.querySelector('[data-group-kind="nguoi_la"]');
    const friendCard = root.querySelector('[data-group-kind="danh_ba"]');
    const userRow = env.document.getElementById("ai-ar-specific-users").querySelector(".ai-ar-specific-row");
    const groupRow = env.document.getElementById("ai-ar-specific-groups").querySelector(".ai-ar-specific-row");

    const allRows = [
      { name: "nguoi_la", el: strangerCard },
      { name: "danh_ba", el: friendCard },
      { name: "nguoi_cu_the", el: userRow },
      { name: "nhom", el: groupRow },
    ];

    for (const row of allRows) {
      assert.ok(row.el, "Phải có hàng " + row.name);
      const cb = row.el.querySelector('input[data-ar-field="chi_noi_dung"]');
      const note = row.el.querySelector(".ai-ar-strict-note");
      assert.ok(cb, "Phải có checkbox chi_noi_dung ở " + row.name);
      assert.ok(note, "Phải có dòng giải thích .ai-ar-strict-note ở " + row.name);
      assert.ok(note.textContent.includes("Chỉ trả lời đúng nội dung trong kho dữ liệu gắn"));
      assert.equal(cb.checked, false);
    }

    // Kiểm tra trạng thái ban đầu của danh_ba (đang ở chế độ tools)
    const friendStrictCb = friendCard.querySelector('input[data-ar-field="chi_noi_dung"]');
    const friendKbCb = friendCard.querySelector('input[data-ar-field="dung_kb"]');
    const friendMcpModeCb = friendCard.querySelector('input[data-ar-field="dung_cong_cu"]');
    const friendSourceModeField = friendCard.querySelector(".ai-ar-source-mode-field");
    const friendMcpWrap = friendCard.querySelector(".ai-ar-mcp-wrap");
    const friendScopeWrap = friendCard.querySelector(".ai-ar-scope-wrap");
    const friendMcpCbs = friendCard.querySelectorAll('input[data-mcp-server]');

    assert.ok(friendKbCb, "Phải có checkbox dung_kb");
    assert.ok(friendMcpModeCb, "Phải có checkbox dung_cong_cu");
    assert.equal(friendKbCb.checked, false);
    assert.equal(friendKbCb.disabled, false);
    assert.equal(friendMcpModeCb.checked, true);
    assert.equal(friendMcpModeCb.disabled, false);
    assert.equal(friendScopeWrap.hidden, true);
    assert.equal(friendMcpWrap.hidden, false);
    assert.equal(friendMcpCbs.length, 1);
    assert.equal(friendMcpCbs[0].disabled, false);

    // Bật công tắc "Chỉ nội dung gắn" trên danh_ba (đang là tools) và nguoi_cu_the (đang là tools)
    friendStrictCb.checked = true;
    friendStrictCb.dispatchEvent({ type: "change" });

    assert.equal(friendKbCb.checked, true);
    assert.equal(friendKbCb.disabled, true);
    assert.equal(friendMcpModeCb.checked, false);
    assert.equal(friendMcpModeCb.disabled, true);
    assert.equal(friendSourceModeField.classList.contains("is-disabled"), true);
    assert.equal(friendMcpCbs[0].disabled, true);
    assert.equal(friendMcpWrap.hidden, true);
    assert.equal(friendMcpWrap.classList.contains("is-disabled"), true);
    assert.equal(friendScopeWrap.hidden, false);

    const userStrictCb = userRow.querySelector('input[data-ar-field="chi_noi_dung"]');
    userStrictCb.checked = true;
    userStrictCb.dispatchEvent({ type: "change" });
    assert.equal(userRow.querySelector('input[data-ar-field="dung_kb"]').checked, true);
    assert.equal(userRow.querySelector('input[data-ar-field="dung_kb"]').disabled, true);
    assert.equal(userRow.querySelector('input[data-ar-field="dung_cong_cu"]').checked, false);
    assert.equal(userRow.querySelector('input[data-ar-field="dung_cong_cu"]').disabled, true);

    // Bấm Lưu -> PUT /api/ai/autoreply gửi chi_noi_dung: true, dung_kb: true & dung_cong_cu: false cho hàng bật
    env.document.getElementById("ai-ar-save-btn").click();
    await tick();
    await submitConfirmModal("pin-strict-1");

    const putCall = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT" && c.body && c.body.confirm === "pin-strict-1");
    assert.ok(putCall, "Phải gọi PUT /api/ai/autoreply");
    assert.equal(putCall.body.nguoi_la.chi_noi_dung, false);
    assert.equal(putCall.body.danh_ba.chi_noi_dung, true);
    assert.equal(putCall.body.danh_ba.dung_kb, true);
    assert.equal(putCall.body.danh_ba.dung_cong_cu, false);
    assert.equal(putCall.body.nguoi_cu_the[0].chi_noi_dung, true);
    assert.equal(putCall.body.nguoi_cu_the[0].dung_kb, true);
    assert.equal(putCall.body.nguoi_cu_the[0].dung_cong_cu, false);
    assert.equal(putCall.body.nhom[0].chi_noi_dung, false);

    // Sau khi render lại, compactRule hiển thị "Chỉ nội dung gắn" ở tóm tắt hàng đã bật
    const friendCardAfter = root.querySelector('[data-group-kind="danh_ba"]');
    assert.ok(friendCardAfter.querySelector(".ai-src-row-model").textContent.includes("Chỉ nội dung gắn"));

    // Tắt công tắc trên danh_ba -> mở khoá lại 2 ô tích nguồn và checkbox MCP
    const friendStrictAfter = friendCardAfter.querySelector('input[data-ar-field="chi_noi_dung"]');
    const friendKbAfter = friendCardAfter.querySelector('input[data-ar-field="dung_kb"]');
    const friendModeAfter = friendCardAfter.querySelector('input[data-ar-field="dung_cong_cu"]');
    const friendModeFieldAfter = friendCardAfter.querySelector(".ai-ar-source-mode-field");
    const friendMcpWrapAfter = friendCardAfter.querySelector(".ai-ar-mcp-wrap");
    const friendMcpCbAfter = friendCardAfter.querySelector('input[data-mcp-server]');

    assert.equal(friendStrictAfter.checked, true);
    assert.equal(friendKbAfter.disabled, true);
    assert.equal(friendModeAfter.disabled, true);

    friendStrictAfter.checked = false;
    friendStrictAfter.dispatchEvent({ type: "change" });

    assert.equal(friendKbAfter.disabled, false);
    assert.equal(friendModeAfter.disabled, false);
    assert.equal(friendModeFieldAfter.classList.contains("is-disabled"), false);
    assert.equal(friendMcpWrapAfter.classList.contains("is-disabled"), false);
    assert.equal(friendMcpCbAfter.disabled, false);
  });
});

describe("Chỉ nội dung gắn — Hiển thị kiem_can_cu trong Kiểm thử nhanh & Nhật ký", () => {
  it("renderAutoReplyPanel hiển thị kiem_can_cu (ĐẠT / CHƯA ĐẠT + câu không căn cứ / LỖI) ở #ai-ar-test-out và #ai-ar-logs-list", async () => {
    const testCases = [
      {
        matched: true,
        group_kind: "danh_ba",
        mode: "tu_gui",
        chi_noi_dung: true,
        grounded: true,
        confidence: 0.9,
        routed_category_label: "Bảng giá",
        reply_preview: "Giá gói cơ bản là 199k/tháng.",
        kiem_can_cu: { hop_le: true, cau_khong_can_cu: [] },
        snippets: [{ filename: "gia.md", score: 0.9, text: "Gói cơ bản 199k/tháng." }],
      },
      {
        matched: true,
        group_kind: "danh_ba",
        mode: "goi_y",
        chi_noi_dung: true,
        grounded: true,
        confidence: 0.8,
        routed_category_label: "Bảng giá",
        reason: "kiem_can_cu_khong_dat",
        reply_preview: "Giá 199k và được tặng thêm 2 tháng.",
        kiem_can_cu: { hop_le: false, cau_khong_can_cu: ["Được tặng thêm 2 tháng."] },
        snippets: [{ filename: "gia.md", score: 0.8, text: "Gói cơ bản 199k/tháng." }],
      },
      {
        matched: true,
        group_kind: "danh_ba",
        mode: "goi_y",
        chi_noi_dung: true,
        grounded: true,
        confidence: 0.75,
        routed_category_label: "Bảng giá",
        reason: "kiem_can_cu_loi",
        reply_preview: "Giá gói cơ bản 199k.",
        kiem_can_cu: { hop_le: false, loi: { code: "json_hong", message: "JSON kiểm căn cứ không hợp lệ" } },
        snippets: [{ filename: "gia.md", score: 0.75, text: "Gói cơ bản 199k/tháng." }],
      },
    ];
    let testCallIdx = 0;
    const testPayloads = [];

    const api = async (url, method = "GET", body) => {
      if (url === "/api/ai/autoreply" && method === "GET") {
        return {
          config: {
            bat_tong: true,
            cooldown_s: 30,
            min_confidence: 0.25,
            mcp_servers: [],
            nguoi_la: {},
            danh_ba: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], chi_noi_dung: true, dung_cong_cu: false, mcp_server_ids: [] },
            nguoi_cu_the: [],
            nhom: [],
          },
        };
      }
      if (url === "/api/ai/kb/categories") {
        return { categories: [{ id: "cat_pub", label: "Bảng giá", cong_khai: true, description: "" }] };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs")) return { docs: [] };
      if (url === "/api/ai/sources") {
        return { sources: [{ id: "gemini", name: "Google Gemini", type: "openai_compat" }] };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) {
        return {
          logs: [
            {
              id: "log_pass",
              at: 1700001000,
              sender_name: "Khách Đạt",
              ai_source_name: "Gemini",
              routed_category_label: "Bảng giá",
              grounded: true,
              chi_noi_dung: true,
              kiem_can_cu: { hop_le: true, cau_khong_can_cu: [] },
              outcome: "da_gui",
              incoming_preview: "Giá bao nhiêu?",
              reply_text: "Gói cơ bản 199k.",
            },
            {
              id: "log_fail",
              at: 1700001100,
              sender_name: "Khách Chưa Đạt",
              ai_source_name: "Gemini",
              routed_category_label: "Bảng giá",
              grounded: true,
              chi_noi_dung: true,
              kiem_can_cu: { hop_le: false, cau_khong_can_cu: ["Miễn phí giao hàng toàn quốc."] },
              outcome: "nhap",
              reason: "kiem_can_cu_khong_dat",
              incoming_preview: "Có freeship không?",
              reply_text: "Miễn phí giao hàng toàn quốc.",
            },
            {
              id: "log_err",
              at: 1700001200,
              sender_name: "Khách Lỗi",
              ai_source_name: "Gemini",
              routed_category_label: "Bảng giá",
              grounded: true,
              chi_noi_dung: true,
              kiem_can_cu: { hop_le: false, loi: { code: "timeout", message: "Hết thời gian chờ AI" } },
              outcome: "nhap",
              reason: "kiem_can_cu_loi",
              incoming_preview: "Hỏi chính sách bảo hành",
              reply_text: "Bảo hành 12 tháng.",
            },
          ],
        };
      }
      if (url === "/api/ai/autoreply/test" && method === "POST") {
        testPayloads.push(body);
        const res = testCases[testCallIdx] || testCases[0];
        testCallIdx += 1;
        return res;
      }
      return { ok: true };
    };

    const env = createMockEnv({
      RaloErrors: {
        text(v) {
          if (v && typeof v === "object") return String(v.message || v.code || "");
          return String(v == null ? "" : v);
        },
      },
    });
    const targetEl = env.h("div", { id: "ar-host" });
    env.document.body.append(targetEl);

    await env.RaloAiAutoReply.renderAutoReplyPanel(
      { h: env.h, svg: env.svg, put: env.put, section: env.section, api, toast: () => {}, uiConfirm: async () => true, S: {} },
      { targetEl }
    );
    await tick();

    // 1. Kiểm tra Nhật ký (#ai-ar-logs-list)
    const logsList = env.document.getElementById("ai-ar-logs-list");
    const logItems = logsList.querySelectorAll(".ai-log-item");
    assert.equal(logItems.length, 3);

    // Log ĐẠT
    assert.ok(logItems[0].textContent.includes("Chỉ nội dung gắn"));
    assert.ok(logItems[0].textContent.includes("Kiểm căn cứ: ĐẠT"));
    assert.equal(logItems[0].querySelector(".ai-ar-grounding-warn"), null);

    // Log CHƯA ĐẠT + câu không căn cứ + REASON_LABELS
    assert.ok(logItems[1].textContent.includes("Kiểm căn cứ: CHƯA ĐẠT"));
    assert.ok(logItems[1].textContent.includes("Câu trả lời có nội dung ngoài tài liệu gắn — đã hạ sang gợi ý · kiem_can_cu_khong_dat"));
    const warnFail = logItems[1].querySelector(".ai-ar-grounding-warn");
    assert.ok(warnFail);
    assert.ok(warnFail.textContent.includes("Miễn phí giao hàng toàn quốc."));

    // Log LỖI + formatErrorText(check.loi) + REASON_LABELS
    assert.ok(logItems[2].textContent.includes("Kiểm căn cứ: LỖI"));
    assert.ok(logItems[2].textContent.includes("Không kiểm được căn cứ (AI lỗi hoặc JSON hỏng) — đã hạ sang gợi ý · kiem_can_cu_loi"));
    const warnErr = logItems[2].querySelector(".ai-ar-grounding-warn");
    assert.ok(warnErr);
    assert.ok(warnErr.textContent.includes("Hết thời gian chờ AI"));

    // 2. Kiểm tra Kiểm thử nhanh (#ai-ar-test-out) qua 3 lần bấm
    const testTextIn = env.document.getElementById("ai-ar-test-text");
    const testRunBtn = env.document.getElementById("ai-ar-test-btn");
    const testOutEl = env.document.getElementById("ai-ar-test-out");

    // Case 1: ĐẠT
    testTextIn.value = "Giá gói cơ bản?";
    testRunBtn.click();
    await tick();
    assert.equal(testPayloads[0].call_ai, false, "Nút #ai-ar-test-btn phải giữ nguyên call_ai: false");
    assert.ok(testOutEl.textContent.includes("Chỉ nội dung gắn"));
    assert.ok(testOutEl.textContent.includes("Kiểm căn cứ: ĐẠT"));
    assert.equal(testOutEl.querySelector(".ai-ar-grounding-warn"), null);

    // Case 2: CHƯA ĐẠT + cau_khong_can_cu
    testTextIn.value = "Có tặng thêm tháng không?";
    testRunBtn.click();
    await tick();
    assert.equal(testPayloads[1].call_ai, false);
    assert.ok(testOutEl.textContent.includes("Kiểm căn cứ: CHƯA ĐẠT"));
    assert.ok(testOutEl.textContent.includes("kiem_can_cu_khong_dat"));
    const outWarn2 = testOutEl.querySelector(".ai-ar-grounding-warn");
    assert.ok(outWarn2);
    assert.ok(outWarn2.textContent.includes("Được tặng thêm 2 tháng."));

    // Case 3: LỖI + loi
    testTextIn.value = "Chính sách khác?";
    testRunBtn.click();
    await tick();
    assert.equal(testPayloads[2].call_ai, false);
    assert.ok(testOutEl.textContent.includes("Kiểm căn cứ: LỖI"));
    assert.ok(testOutEl.textContent.includes("kiem_can_cu_loi"));
    const outWarn3 = testOutEl.querySelector(".ai-ar-grounding-warn");
    assert.ok(outWarn3);
    assert.ok(outWarn3.textContent.includes("JSON kiểm căn cứ không hợp lệ"));
  });
});
