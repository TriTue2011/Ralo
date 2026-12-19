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
  const capturedTimers = [];
  let nextTimerId = 1;

  const mockSetTimeout = (fn, delay = 0, ...args) => {
    if (opts.capturePollTimers && Number(delay) >= 1000) {
      const entry = {
        id: nextTimerId++,
        delay: Number(delay),
        cleared: false,
        run: () => fn(...args),
      };
      capturedTimers.push(entry);
      return entry.id;
    }
    return setTimeout(fn, delay, ...args);
  };

  const mockClearTimeout = (id) => {
    if (opts.capturePollTimers) {
      const found = capturedTimers.find((t) => t.id === id);
      if (found) {
        found.cleared = true;
        return;
      }
    }
    clearTimeout(id);
  };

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

  const ctx = vm.createContext({
    window: windowObj,
    document,
    console,
    setTimeout: mockSetTimeout,
    clearTimeout: mockClearTimeout,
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

  const pendingPollTimers = () => capturedTimers.filter((t) => !t.cleared);
  const runNextPollTimer = async () => {
    const idx = capturedTimers.findIndex((t) => !t.cleared);
    if (idx < 0) return false;
    const entry = capturedTimers.splice(idx, 1)[0];
    await entry.run();
    return true;
  };

  return {
    RaloAiSettings: windowObj.RaloAiSettings,
    RaloAiAutoReply: windowObj.RaloAiAutoReply,
    MockFile,
    document,
    window: windowObj,
    h,
    svg,
    put,
    section,
    pendingPollTimers,
    runNextPollTimer,
  };
}

async function tick(n = 3) {
  for (let i = 0; i < n; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
}

async function submitConfirmModal(env, secret = "mat-khau-xac-nhan") {
  const dlg = env.document.querySelector(".fwd-dlg");
  if (!dlg) return false;
  const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
  if (confirmInput) confirmInput.value = secret;
  const okBtn = dlg.querySelector(".btn.primary");
  if (okBtn) okBtn.click();
  await tick(4);
  return true;
}

describe("Kho online UI — Tạo nguồn, kiểm tra giờ làm mới, hiển thị card & preview, đồng bộ & polling", () => {
  it("tạo phạm trù online qua #ai-kb-create-form (header auth + refresh_time) và chặn giờ làm mới không hợp lệ", async () => {
    const calls = [];
    const toasts = [];
    const categories = [];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [{ id: "gemini", type: "openai_compat", name: "Gemini", has_key: true, state: "ok" }],
        };
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories" && method === "GET") {
        return { categories };
      }
      if (url === "/api/ai/kb/categories" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const st = body.source_type || "upload";
        const hasAuth = Boolean(body.auth_token);
        const created = {
          id: "cat_online_1",
          label: body.label,
          cong_khai: Boolean(body.cong_khai),
          description: body.description || "",
          source_type: st,
          source_config: body.source_config || {},
          has_auth: hasAuth,
          auth_hint: hasAuth ? "…" + String(body.auth_token).slice(-4) : "",
          adapter_ready: st === "upload" || st === "online",
          adapter_note: (st === "upload" || st === "online") ? "" : "nguon_nay_can_p2b",
          doc_count: 0,
          total_bytes: 0,
          online_status: { syncing: false, page_count: 0, error_count: 0, recent_errors: [] },
        };
        categories.push(created);
        return { ok: true, category: created };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.includes("/docs")) {
        return { docs: [] };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: (m) => toasts.push(m),
      uiConfirm: async () => true,
      S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    const srcTypeSel = env.document.getElementById("ai-kb-cat-source-type");
    assert.ok(srcTypeSel, "Phải có #ai-kb-cat-source-type");
    const opts = srcTypeSel.querySelectorAll("option");
    const onlineOpt = opts.find((o) => o.value === "online");
    const mcpOpt = opts.find((o) => o.value === "mcp");
    const driveOpt = opts.find((o) => o.value === "drive");
    assert.ok(onlineOpt && mcpOpt && driveOpt, "Phải có đủ option online/mcp/drive");
    assert.equal(onlineOpt.textContent.includes("P2b"), false, "Option online không được chứa P2b");
    assert.ok(mcpOpt.textContent.includes("P2b"), "Option mcp vẫn phải chứa P2b");
    assert.ok(driveOpt.textContent.includes("P2b"), "Option drive vẫn phải chứa P2b");

    srcTypeSel.value = "online";
    srcTypeSel.dispatchEvent({ type: "change" });
    await tick();

    const urlIn = env.document.getElementById("ai-kb-online-url");
    const authTypeSel = env.document.getElementById("ai-kb-online-auth-type");
    assert.ok(urlIn && authTypeSel);
    urlIn.value = "https://docs.example.com/kb/";
    authTypeSel.value = "header";
    authTypeSel.dispatchEvent({ type: "change" });
    await tick();

    const authHeaderIn = env.document.getElementById("ai-kb-online-auth-header");
    const authTokenIn = env.document.getElementById("ai-kb-source-auth");
    const refreshTimeIn = env.document.getElementById("ai-kb-online-refresh-time");
    assert.ok(authHeaderIn, "Phải hiện #ai-kb-online-auth-header khi chọn header");
    assert.ok(authTokenIn, "Phải hiện #ai-kb-source-auth khi chọn header");
    assert.ok(refreshTimeIn, "Phải hiện #ai-kb-online-refresh-time");

    env.document.getElementById("ai-kb-cat-label").value = "Tài liệu hướng dẫn";
    env.document.getElementById("ai-kb-cat-public").checked = true;
    authHeaderIn.value = "X-API-Key";
    authTokenIn.value = "api-secret-key-4321";

    // Giờ làm mới không hợp lệ ("25:99") -> chặn ở client, báo toast, KHÔNG gọi POST
    refreshTimeIn.value = "25:99";
    env.document.getElementById("ai-kb-create-form").dispatchEvent({ type: "submit" });
    await tick();
    assert.equal(calls.some((c) => c.url === "/api/ai/kb/categories" && c.method === "POST"), false, "Không được gọi POST khi online_refresh_time = 25:99");
    assert.ok(toasts.some((m) => String(m).includes("HH:MM")), "Phải báo toast lỗi định dạng HH:MM");
    assert.equal(env.document.querySelector(".fwd-dlg"), null, "Không được mở confirm modal khi form không hợp lệ");

    // Sửa thành "04:30" hợp lệ và gửi
    refreshTimeIn.value = "04:30";
    env.document.getElementById("ai-kb-create-form").dispatchEvent({ type: "submit" });
    await tick();
    await submitConfirmModal(env, "pin-kho-online");

    const postCall = calls.find((c) => c.url === "/api/ai/kb/categories" && c.method === "POST");
    assert.ok(postCall, "Phải gọi POST /api/ai/kb/categories");
    assert.equal(postCall.body.source_type, "online");
    assert.deepEqual(Object.assign({}, postCall.body.source_config), {
      online_url: "https://docs.example.com/kb/",
      online_auth_type: "header",
      online_auth_header: "X-API-Key",
      online_refresh_time: "04:30",
    });
    assert.equal(postCall.body.auth_token, "api-secret-key-4321");
    assert.equal(postCall.body.confirm, "pin-kho-online");
  });

  it("hiển thị card kho online (URL, auth_hint, lịch 04:30, 3 trang, 1 lỗi, recent_errors, 3 preview markdown) và giữ mcp/drive là P2b", async () => {
    const calls = [];
    const categories = [
      {
        id: "cat_online",
        label: "Kho tài liệu web",
        cong_khai: true,
        description: "Trang hỗ trợ khách hàng",
        source_type: "online",
        source_config: {
          online_url: "https://help.example.com/vi/",
          online_auth_type: "header",
          online_auth_header: "X-API-Key",
          online_refresh_time: "04:30",
        },
        has_auth: true,
        auth_hint: "…4321",
        doc_count: 3,
        online_status: {
          syncing: false,
          page_count: 3,
          error_count: 1,
          last_sync_at: 1734250200,
          recent_errors: [
            { url: "https://help.example.com/vi/spa", code: "can_javascript" },
          ],
        },
      },
      {
        id: "cat_mcp",
        label: "Kho MCP",
        cong_khai: false,
        description: "Nguồn MCP ngoài",
        source_type: "mcp",
        source_config: {
          mcp_transport: "http",
          mcp_endpoint: "https://mcp.example.com/mcp",
          mcp_target: "kb://faq",
        },
      },
      {
        id: "cat_drive",
        label: "Kho Drive",
        cong_khai: false,
        description: "Thư mục Drive",
        source_type: "drive",
        source_config: {
          drive_folder_id: "folder_abc_123",
        },
      },
    ];

    const previewDocs = [
      {
        id: "doc_1",
        filename: "gioi-thieu.md",
        size_bytes: 512,
        chunk_count: 2,
        source_url: "https://help.example.com/vi/gioi-thieu",
        preview: "Nguồn: https://help.example.com/vi/gioi-thieu\n# Giới thiệu\nHướng dẫn bắt đầu nhanh.",
      },
      {
        id: "doc_2",
        filename: "bao-hanh.md",
        size_bytes: 768,
        chunk_count: 3,
        source_url: "https://help.example.com/vi/bao-hanh",
        preview: "Nguồn: https://help.example.com/vi/bao-hanh\n# Bảo hành\nThời hạn bảo hành 12 tháng.",
      },
      {
        id: "doc_3",
        filename: "van-chuyen.md",
        size_bytes: 640,
        chunk_count: 1,
        source_url: "https://help.example.com/vi/van-chuyen",
        preview: "Nguồn: https://help.example.com/vi/van-chuyen\n# Vận chuyển\nGiao hàng toàn quốc.",
      },
    ];

    const api = async (url, method = "GET") => {
      calls.push({ url, method });
      if (url === "/api/ai/sources") {
        return { default_source_id: "gemini", sources: [{ id: "gemini", type: "openai_compat", name: "Gemini", has_key: true, state: "ok" }] };
      }
      if (url === "/api/ai/autoreply") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories") {
        return { categories };
      }
      if (url === "/api/ai/kb/categories/cat_online/docs?preview=1&limit=3") {
        return { docs: previewDocs };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: () => {},
      uiConfirm: async () => true,
      S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    assert.ok(
      calls.some((c) => c.url === "/api/ai/kb/categories/cat_online/docs?preview=1&limit=3" && c.method === "GET"),
      "Phải gọi GET /api/ai/kb/categories/cat_online/docs?preview=1&limit=3"
    );

    const onlineCard = root.querySelector('[data-cat-id="cat_online"]');
    assert.ok(onlineCard, "Phải render card cat_online");
    assert.equal(onlineCard.textContent.includes("P2b"), false, "Card online tuyệt đối không được có chữ P2b");
    assert.ok(onlineCard.textContent.includes("https://help.example.com/vi/"));
    assert.ok(onlineCard.textContent.includes("…4321"));
    assert.ok(onlineCard.textContent.includes("04:30"));
    assert.ok(onlineCard.textContent.includes("3 trang"));
    assert.ok(onlineCard.textContent.includes("1 lỗi"));
    assert.ok(onlineCard.textContent.includes("Đồng bộ cuối:"), "Phải hiển thị thời gian đồng bộ cuối");

    const errBox = onlineCard.querySelector(".ai-kb-online-errors");
    assert.ok(errBox, "Phải hiển thị khối .ai-kb-online-errors");
    assert.ok(errBox.textContent.toLowerCase().includes("trang cần javascript, chưa đọc được"));
    assert.ok(errBox.textContent.includes("https://help.example.com/vi/spa"));

    const previewItems = onlineCard.querySelectorAll(".ai-kb-preview-item");
    const previewMds = onlineCard.querySelectorAll(".ai-kb-preview-md");
    assert.equal(previewItems.length, 3, "Phải render đủ 3 mục preview");
    assert.equal(previewMds.length, 3, "Phải render đủ 3 khối markdown preview");
    for (const pre of previewMds) {
      assert.ok(pre.textContent.includes("Nguồn:"), "Mỗi preview markdown phải chứa Nguồn:");
      assert.ok(pre.textContent.includes("# "), "Mỗi preview markdown phải chứa nội dung markdown");
    }

    // Kiểm tra mcp và drive giữ nguyên P2b và không có nút sync
    const mcpCard = root.querySelector('[data-cat-id="cat_mcp"]');
    const driveCard = root.querySelector('[data-cat-id="cat_drive"]');
    assert.ok(mcpCard && driveCard);
    assert.ok(mcpCard.textContent.includes("P2b"), "Card MCP vẫn phải hiển thị P2b");
    assert.ok(driveCard.textContent.includes("P2b"), "Card Drive vẫn phải hiển thị P2b");
    assert.equal(mcpCard.querySelector('[data-kb-sync="cat_mcp"]'), null);
    assert.equal(driveCard.querySelector('[data-kb-sync="cat_drive"]'), null);
  });

  it("bấm «Đồng bộ ngay» gửi POST .../sync kèm confirm; cập nhật khi syncing=false và poll tới khi syncing=false khi syncing=true", async () => {
    const calls = [];
    const toasts = [];
    let syncCalls = 0;
    let pollStep = 0;
    let categoryState = {
      id: "cat_sync",
      label: "Tài liệu đồng bộ",
      cong_khai: true,
      source_type: "online",
      source_config: { online_url: "https://kb.example.com/", online_auth_type: "none", online_refresh_time: "03:00" },
      doc_count: 0,
      online_status: { syncing: false, page_count: 0, error_count: 0, recent_errors: [] },
    };
    let docsState = [];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return { default_source_id: "gemini", sources: [{ id: "gemini", type: "openai_compat", name: "Gemini", has_key: true, state: "ok" }] };
      }
      if (url === "/api/ai/autoreply") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories" && method === "GET") {
        if (syncCalls === 2) {
          if (pollStep === 1) {
            categoryState = Object.assign({}, categoryState, {
              doc_count: 2,
              online_status: { syncing: true, page_count: 2, error_count: 0, recent_errors: [] },
            });
          } else if (pollStep >= 2) {
            categoryState = Object.assign({}, categoryState, {
              doc_count: 5,
              online_status: { syncing: false, page_count: 5, error_count: 0, last_sync_at: 1734251111, recent_errors: [] },
            });
            docsState = [
              { id: "p1", filename: "p1.md", size_bytes: 120, chunk_count: 1, source_url: "https://kb.example.com/1", preview: "Nguồn: https://kb.example.com/1\n# Trang 1" },
              { id: "p2", filename: "p2.md", size_bytes: 130, chunk_count: 1, source_url: "https://kb.example.com/2", preview: "Nguồn: https://kb.example.com/2\n# Trang 2" },
            ];
          }
        }
        return { categories: [categoryState] };
      }
      if (url === "/api/ai/kb/categories/cat_sync/docs?preview=1&limit=3" && method === "GET") {
        return { docs: docsState };
      }
      if (url === "/api/ai/kb/categories/cat_sync/sync" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        syncCalls += 1;
        if (syncCalls === 1) {
          // Trường hợp 1: đồng bộ trả kết quả ngay (syncing: false)
          categoryState = Object.assign({}, categoryState, {
            doc_count: 2,
            online_status: { syncing: false, page_count: 2, error_count: 0, last_sync_at: 1734250500, recent_errors: [] },
          });
          docsState = [
            { id: "d1", filename: "a.md", size_bytes: 210, chunk_count: 1, source_url: "https://kb.example.com/a", preview: "Nguồn: https://kb.example.com/a\n# Mục A\nNội dung A" },
            { id: "d2", filename: "b.md", size_bytes: 320, chunk_count: 2, source_url: "https://kb.example.com/b", preview: "Nguồn: https://kb.example.com/b\n# Mục B\nNội dung B" },
          ];
          return { ok: true, syncing: false, status: categoryState.online_status, category: categoryState };
        }
        // Trường hợp 2: đồng bộ chạy nền (syncing: true) -> cần poll
        categoryState = Object.assign({}, categoryState, {
          online_status: { syncing: true, page_count: 0, error_count: 0, recent_errors: [] },
        });
        docsState = [];
        return { ok: true, syncing: true, status: categoryState.online_status, category: categoryState };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv({ capturePollTimers: true });
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: (m) => toasts.push(m),
      uiConfirm: async () => true,
      S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    // 1. Bấm Đồng bộ ngay -> syncing: false
    const syncBtn1 = root.querySelector('[data-kb-sync="cat_sync"]');
    assert.ok(syncBtn1);
    syncBtn1.click();
    await tick();
    await submitConfirmModal(env, "pin-sync-1");

    const postSync1 = calls.find((c) => c.url === "/api/ai/kb/categories/cat_sync/sync" && c.method === "POST");
    assert.ok(postSync1, "Phải gọi POST /api/ai/kb/categories/cat_sync/sync");
    assert.equal(postSync1.body.confirm, "pin-sync-1");

    let card = root.querySelector('[data-cat-id="cat_sync"]');
    assert.ok(card.textContent.includes("2 trang"), "Sau sync đồng bộ phải cập nhật 2 trang");
    assert.equal(card.querySelectorAll(".ai-kb-preview-item").length, 2, "Phải hiển thị 2 preview mới sau sync");
    assert.equal(env.pendingPollTimers().length, 0, "Không đặt timer poll khi syncing: false");

    // 2. Bấm Đồng bộ ngay lần 2 -> syncing: true -> poll timer -> dừng khi syncing: false
    const syncBtn2 = card.querySelector('[data-kb-sync="cat_sync"]');
    syncBtn2.click();
    await tick();
    await submitConfirmModal(env, "pin-sync-2");

    assert.equal(env.pendingPollTimers().length, 1, "Phải đặt timer poll 3000ms khi syncing: true");
    card = root.querySelector('[data-cat-id="cat_sync"]');
    assert.ok(card.textContent.includes("Đang đồng bộ"));

    // Poll lần 1: vẫn syncing: true -> tiếp tục đặt timer
    pollStep = 1;
    const catGetsBeforePoll = calls.filter((c) => c.url === "/api/ai/kb/categories" && c.method === "GET").length;
    await env.runNextPollTimer();
    await tick();
    const catGetsAfterPoll1 = calls.filter((c) => c.url === "/api/ai/kb/categories" && c.method === "GET").length;
    assert.equal(catGetsAfterPoll1, catGetsBeforePoll + 1, "Poll lần 1 phải gọi GET /api/ai/kb/categories");
    assert.equal(env.pendingPollTimers().length, 1, "Vẫn phải tiếp tục poll khi syncing còn true");

    // Poll lần 2: syncing: false -> dừng poll và cập nhật 5 trang + previews
    pollStep = 2;
    await env.runNextPollTimer();
    await tick();
    assert.equal(env.pendingPollTimers().length, 0, "Phải dừng poll khi syncing chuyển sang false");

    card = root.querySelector('[data-cat-id="cat_sync"]');
    assert.ok(card.textContent.includes("5 trang"), "Sau khi poll hoàn tất phải hiển thị 5 trang");
    assert.equal(card.querySelectorAll(".ai-kb-preview-item").length, 2);
  });

  it("dừng poll ngay và không gọi GET /api/ai/kb/categories khi root.remove() được gọi lúc đang poll", async () => {
    const calls = [];
    const categoryState = {
      id: "cat_unmount",
      label: "Kho đang đồng bộ",
      cong_khai: true,
      source_type: "online",
      source_config: { online_url: "https://kb.example.com/", online_auth_type: "none", online_refresh_time: "03:00" },
      doc_count: 0,
      online_status: { syncing: true, page_count: 0, error_count: 0, recent_errors: [] },
    };

    const api = async (url, method = "GET") => {
      calls.push({ url, method });
      if (url === "/api/ai/sources") {
        return { default_source_id: "gemini", sources: [{ id: "gemini", type: "openai_compat", name: "Gemini", has_key: true, state: "ok" }] };
      }
      if (url === "/api/ai/autoreply") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories" && method === "GET") {
        return { categories: [categoryState] };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.includes("/docs")) {
        return { docs: [] };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv({ capturePollTimers: true });
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: () => {},
      uiConfirm: async () => true,
      S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    assert.equal(env.pendingPollTimers().length, 1, "Phải có 1 timer poll đang chạy khi syncing=true");
    const catGetsBefore = calls.filter((c) => c.url === "/api/ai/kb/categories" && c.method === "GET").length;

    root.remove();
    assert.equal(root.isConnected, false, "root.isConnected phải là false sau khi remove()");

    await env.runNextPollTimer();
    await tick();

    const catGetsAfter = calls.filter((c) => c.url === "/api/ai/kb/categories" && c.method === "GET").length;
    assert.equal(catGetsAfter, catGetsBefore, "Không được gọi thêm GET /api/ai/kb/categories sau khi root đã unmount");
    assert.equal(env.pendingPollTimers().length, 0, "Phải dừng hẳn poll timer sau khi unmount");
  });

  it("giữ nút sync disabled và vẫn bắt đầu poll khi reloadCategoriesAndDocs() lỗi tạm thời sau POST .../sync, và bỏ qua phần tử null trong categories/docs", async () => {
    const toasts = [];
    let reloadMode = "normal";
    const categoryState = {
      id: "cat_resilient",
      label: "Kho resilient",
      cong_khai: true,
      source_type: "online",
      source_config: { online_url: "https://kb.example.com/", online_auth_type: "none", online_refresh_time: "03:00" },
      doc_count: 1,
      online_status: { syncing: false, page_count: 1, error_count: 0, recent_errors: [] },
    };

    const api = async (url, method = "GET", body) => {
      if (url === "/api/ai/sources") {
        return { default_source_id: "gemini", sources: [{ id: "gemini", type: "openai_compat", name: "Gemini", has_key: true, state: "ok" }] };
      }
      if (url === "/api/ai/autoreply") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories" && method === "GET") {
        if (reloadMode === "fail") throw new Error("network_blip");
        if (reloadMode === "with_null") {
          return {
            categories: [
              null,
              Object.assign({}, categoryState, {
                doc_count: 2,
                online_status: { syncing: false, page_count: 2, error_count: 0, recent_errors: [] },
              }),
            ],
          };
        }
        return { categories: [categoryState] };
      }
      if (url === "/api/ai/kb/categories/cat_resilient/docs?preview=1&limit=3" && method === "GET") {
        return { docs: [null, { id: "d1", filename: "a.md", size_bytes: 100, chunk_count: 1, preview: "# OK" }] };
      }
      if (url === "/api/ai/kb/categories/cat_resilient/sync" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        reloadMode = "fail";
        return { ok: true, syncing: true, status: { syncing: true, page_count: 1, error_count: 0 } };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv({ capturePollTimers: true });
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: (m) => toasts.push(m),
      uiConfirm: async () => true,
      S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    const syncBtn = root.querySelector('[data-kb-sync="cat_resilient"]');
    assert.ok(syncBtn, "Phải render card hợp lệ dù có phần tử null trong docs");
    assert.equal(syncBtn.disabled, false);

    syncBtn.click();
    await tick();
    await submitConfirmModal(env, "pin-resilient");

    assert.equal(syncBtn.disabled, true, "syncBtn phải giữ disabled khi syncing=true dù reload lỗi tạm thời");
    assert.equal(env.pendingPollTimers().length, 1, "Phải vẫn bắt đầu poll khi reload lỗi tạm thời");
    assert.ok(toasts.some((m) => String(m).includes("Đang đồng bộ kho online")), "Phải vẫn hiện toast đang đồng bộ");

    // Khi poll tiếp theo nhận categories có phần tử null, renderKbList vẫn chạy an toàn
    reloadMode = "with_null";
    await env.runNextPollTimer();
    await tick();
    const updatedCard = root.querySelector('[data-cat-id="cat_resilient"]');
    assert.ok(updatedCard && updatedCard.textContent.includes("2 trang"), "renderKbList phải bỏ qua phần tử null và render card hợp lệ");
    assert.equal(env.pendingPollTimers().length, 0);
  });

  it("hiển thị attempts (> 1) và ngày giữ bản cũ trong khối «Lỗi gần đây» và giữ nguyên item cũ không có metadata", async () => {
    const pad = (n) => (n < 10 ? "0" + n : String(n));
    const d = new Date(1765929600 * 1000);
    const expectedDate = pad(d.getDate()) + "/" + pad(d.getMonth() + 1) + "/" + d.getFullYear();

    const categories = [
      {
        id: "cat_retry_meta",
        label: "Kho thử lại",
        cong_khai: true,
        source_type: "online",
        source_config: {
          online_url: "https://help.example.com/vi/",
          online_refresh_time: "03:00",
        },
        doc_count: 1,
        online_status: {
          syncing: false,
          page_count: 1,
          error_count: 4,
          last_sync_at: 1765929600,
          recent_errors: [
            { url: "https://help.example.com/vi/a", code: "http_loi", message: "HTTP 502", attempts: 3, kept_old_at: 1765929600 },
            { url: "https://help.example.com/vi/b", code: "http_loi", message: "HTTP 502", attempts: 3 },
            { url: "https://help.example.com/vi/c", code: "ai_xac_thuc_that_bai", message: "HTTP 403", attempts: 1, kept_old_at: 1765929600 },
            { url: "https://help.example.com/vi/d", code: "http_loi", message: "HTTP 502" },
          ],
        },
      },
    ];

    const api = async (url) => {
      if (url === "/api/ai/sources") {
        return { default_source_id: "gemini", sources: [{ id: "gemini", type: "openai_compat", name: "Gemini", has_key: true, state: "ok" }] };
      }
      if (url === "/api/ai/autoreply") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories") {
        return { categories };
      }
      if (url === "/api/ai/kb/categories/cat_retry_meta/docs?preview=1&limit=3") {
        return { docs: [] };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: () => {},
      uiConfirm: async () => true,
      S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    const card = root.querySelector('[data-cat-id="cat_retry_meta"]');
    assert.ok(card, "Phải render card cat_retry_meta");
    const rows = card.querySelectorAll(".ai-kb-online-error-row");
    assert.equal(rows.length, 4, "Phải render đủ 4 dòng lỗi gần đây");

    const rowTexts = Array.from(rows).map((r) => {
      const msgEl = r.querySelector(".ai-kb-online-error-msg");
      return msgEl ? msgEl.textContent : "";
    });

    assert.equal(
      rowTexts[0],
      "HTTP 502 (đã thử 3 lần, giữ bản cũ ngày " + expectedDate + ")",
      "Item a phải hiển thị đủ số lần thử và ngày giữ bản cũ"
    );
    assert.equal(
      rowTexts[1],
      "HTTP 502 (đã thử 3 lần)",
      "Item b không có kept_old_at chỉ hiển thị số lần thử"
    );
    assert.equal(rowTexts[1].includes("giữ bản cũ"), false);
    assert.equal(
      rowTexts[2],
      "HTTP 403 (giữ bản cũ ngày " + expectedDate + ")",
      "Item c có attempts=1 chỉ hiển thị giữ bản cũ, không hiển thị đã thử 1 lần"
    );
    assert.equal(rowTexts[2].includes("đã thử 1 lần"), false);
    assert.equal(
      rowTexts[3],
      "HTTP 502",
      "Item d không có attempts/kept_old_at không có dấu ngoặc"
    );
  });
});

describe("Kiểm tra tĩnh APK / Safari 15 / LUAT-BO-TEN.md cho phần Kho online", () => {
  it("không dùng innerHTML =, không API hậu Safari 15, không :has() trong CSS mới, và không có tên nền tảng cũ trong chuỗi UI kho online", () => {
    const jsSrc = fs.readFileSync(AI_AUTOREPLY_JS_PATH, "utf8");
    const cssSrc = fs.readFileSync(APP_CSS_PATH, "utf8");

    assert.equal(/innerHTML\s*=/.test(jsSrc), false, "ai-autoreply.js không được gán innerHTML =");

    const forbiddenSafari15 = [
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
    for (const tok of forbiddenSafari15) {
      assert.equal(jsSrc.includes(tok), false, "Phát hiện API hậu Safari 15 trong ai-autoreply.js: " + tok);
    }

    const onlineCssStart = cssSrc.indexOf(".ai-kb-online-status");
    assert.ok(onlineCssStart >= 0, "Phải có CSS .ai-kb-online-status trong app.css");
    const onlineCssEnd = cssSrc.indexOf("/* ---- Tường nhà", onlineCssStart);
    const onlineCssSection = onlineCssEnd >= 0 ? cssSrc.slice(onlineCssStart, onlineCssEnd) : cssSrc.slice(onlineCssStart);
    assert.equal(onlineCssSection.includes(":has("), false, "CSS kho online không được dùng :has()");
    assert.equal(/zalo/i.test(onlineCssSection), false, "CSS kho online không được chứa tên nền tảng cũ");

    // Kiểm tra các đoạn JS mới/sửa của kho online không chứa tên nền tảng cũ (ngoại trừ r.zalo_name ở helper thành viên nhóm cũ)
    const jsLines = jsSrc.split(/\r?\n/);
    const nonApiLegacyHits = [];
    for (let i = 0; i < jsLines.length; i++) {
      if (/zalo/i.test(jsLines[i]) && !jsLines[i].includes("zalo_name")) {
        nonApiLegacyHits.push({ line: i + 1, text: jsLines[i] });
      }
    }
    assert.deepEqual(nonApiLegacyHits, [], "Không được có tên nền tảng cũ trong phần JS UI/Kho online");
  });
});
