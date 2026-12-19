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

describe("MCP Tool-Calling — Safari 15, CSS & normalizeMcpServer", () => {
  it("kiểm tra Safari 15, không innerHTML, không :has() trong app.css, không đường dẫn máy chủ và normalizeMcpServer", () => {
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
    for (const badPath of ["/opt/claude-c2a", "/Users/", "/home/"]) {
      assert.equal(src.includes(badPath), false, "Host path found in ai-autoreply.js: " + badPath);
    }

    const css = fs.readFileSync(APP_CSS_PATH, "utf8");
    const aiMarker = "/* ---- Menu Chức năng";
    const idx = css.indexOf(aiMarker);
    assert.ok(idx >= 0);
    assert.equal(css.slice(idx).includes(":has("), false, "Must not use :has() in AI CSS");

    const env = createMockEnv();
    assert.equal(typeof env.RaloAiAutoReply.normalizeMcpServer, "function");
    const normSrv = env.RaloAiAutoReply.normalizeMcpServer({ id: "  w1 ", name: " Weather ", url: " https://mcp.example.com/mcp ", timeout_s: 999, allow_private: 1, has_auth: 1, auth_hint: "…1234" });
    assert.deepEqual(Object.assign({}, normSrv), {
      id: "w1",
      name: "Weather",
      url: "https://mcp.example.com/mcp",
      allow_private: true,
      timeout_s: 60,
      has_auth: true,
      auth_hint: "…1234",
    });
    assert.equal(env.RaloAiAutoReply.normalizeMcpServer({ id: "w2", timeout_s: 0 }).timeout_s, 1);
    assert.equal(env.RaloAiAutoReply.normalizeMcpServer({ id: "w3" }).timeout_s, 15);
  });
});

describe("MCP Tool-Calling UI — Máy chủ MCP, Ma trận công cụ, Dry-run & Nhật ký", () => {
  it("thêm, kiểm tra, sửa và xoá máy chủ MCP kèm confirm, che token và tỉa ID bị xoá khỏi quy tắc", async () => {
    const calls = [];
    const toasts = [];
    let configState = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      mcp_servers: [],
      nguoi_la: { bat: false, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], dung_cong_cu: false, mcp_server_ids: [] },
      danh_ba: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], dung_cong_cu: false, mcp_server_ids: [] },
      nguoi_cu_the: [],
      nhom: [{ id: "g_1", ten: "Nhóm CSKH", bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], dung_cong_cu: false, mcp_server_ids: [] }],
    };

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [{ id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" }],
        };
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return { config: configState };
      }
      if (url === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const nextServers = (body.mcp_servers || []).map((srv) => {
          const prev = (configState.mcp_servers || []).find((p) => p.id === srv.id);
          let has_auth = prev ? Boolean(prev.has_auth) : false;
          let auth_hint = prev ? String(prev.auth_hint || "") : "";
          if (srv.auth_token) {
            has_auth = true;
            auth_hint = "…" + String(srv.auth_token).slice(-4);
          } else if (srv.clear_auth) {
            has_auth = false;
            auth_hint = "";
          }
          return {
            id: srv.id,
            name: srv.name,
            url: srv.url,
            allow_private: Boolean(srv.allow_private),
            timeout_s: srv.timeout_s,
            has_auth,
            auth_hint,
          };
        });
        configState = {
          bat_tong: Boolean(body.bat_tong),
          cooldown_s: body.cooldown_s,
          min_confidence: body.min_confidence,
          mcp_servers: nextServers,
          nguoi_la: body.nguoi_la,
          danh_ba: body.danh_ba,
          nguoi_cu_the: body.nguoi_cu_the,
          nhom: body.nhom,
        };
        return { ok: true, config: configState };
      }
      if (url === "/api/ai/autoreply/mcp/test" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        return {
          ok: true,
          tools: [
            { name: "thoi_tiet", description: "Tra cứu thời tiết hiện tại" },
            { name: "ngay_gio", description: "Lấy ngày giờ hiện tại" },
          ],
        };
      }
      if (url === "/api/ai/kb/categories") {
        return { categories: [{ id: "cat_pub", label: "Bảng giá", cong_khai: true, description: "" }] };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs")) return { docs: [] };
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const submitConfirmModal = async (secret = "pass-123") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      assert.ok(dlg, "Phải hiển thị hộp thoại xác nhận");
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      dlg.querySelector(".btn.primary").click();
      await tick();
    };

    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h, svg: env.svg, put: env.put, section: env.section,
      api, toast: (m) => toasts.push(m), uiConfirm: async () => true, S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    // 1. Kiểm tra vị trí section #ai-ar-mcp-servers nằm giữa #ai-ar-overview và #ai-ar-matrix-card
    const arTabPanel = env.document.getElementById("ai-ar-mcp-servers").parentNode;
    const childIds = arTabPanel.children.map((c) => c.id);
    assert.ok(childIds.indexOf("ai-ar-overview") < childIds.indexOf("ai-ar-mcp-servers"));
    assert.ok(childIds.indexOf("ai-ar-mcp-servers") < childIds.indexOf("ai-ar-matrix-card"));

    // 2. Form MCP ẩn mặc định (dạng danh sách như nguồn AI); bấm "+ Thêm máy chủ MCP" mới hiện
    const mcpFormEl = env.document.getElementById("ai-ar-mcp-form");
    assert.equal(mcpFormEl.hidden, true, "Form MCP phải ẩn khi chưa bấm Thêm/Sửa");
    env.document.getElementById("ai-ar-mcp-add-btn").click();
    assert.equal(mcpFormEl.hidden, false, "Bấm + Thêm máy chủ MCP phải hiện form");
    assert.equal(env.document.getElementById("ai-ar-mcp-cancel-btn").hidden, false, "Có nút Huỷ khi đang thêm");

    // Thêm máy chủ MCP (ID tự tạo từ tên qua foldText) + Bearer token
    env.document.getElementById("ai-ar-mcp-name").value = "Thời tiết Hà Nội";
    env.document.getElementById("ai-ar-mcp-id").value = "";
    env.document.getElementById("ai-ar-mcp-url").value = "https://mcp.example.com/mcp";
    env.document.getElementById("ai-ar-mcp-token").value = "secret-mcp-key-9999";
    env.document.getElementById("ai-ar-mcp-timeout").value = "20";
    env.document.getElementById("ai-ar-mcp-allow-private").checked = true;
    env.document.getElementById("ai-ar-mcp-save-btn").click();
    await tick();
    await submitConfirmModal("xac-nhan-1");

    const addPut = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT");
    assert.ok(addPut);
    assert.equal(addPut.body.confirm, "xac-nhan-1");
    assert.equal(addPut.body.mcp_servers.length, 1);
    assert.equal(addPut.body.mcp_servers[0].id, "thoi_tiet_ha_noi");
    assert.equal(addPut.body.mcp_servers[0].url, "https://mcp.example.com/mcp");
    assert.equal(addPut.body.mcp_servers[0].allow_private, true);
    assert.equal(addPut.body.mcp_servers[0].timeout_s, 20);
    assert.equal(addPut.body.mcp_servers[0].auth_token, "secret-mcp-key-9999");

    assert.equal(mcpFormEl.hidden, true, "Lưu xong thì form MCP phải đóng lại");
    const mcpCard = root.querySelector('[data-mcp-id="thoi_tiet_ha_noi"]');
    assert.ok(mcpCard, "Thẻ MCP phải xuất hiện trong #ai-ar-mcp-list");
    // Dạng danh sách gọn: mỗi máy chủ một dòng, chi tiết (nút Kiểm tra/Sửa/Xoá) chỉ mở khi bấm dòng
    const mcpDetail = mcpCard.querySelector(".ai-ar-mcp-detail");
    assert.equal(mcpDetail.hidden, true, "Chi tiết máy chủ MCP phải thu gọn mặc định");
    mcpCard.querySelector(".ai-ar-mcp-row").click();
    assert.equal(mcpDetail.hidden, false, "Bấm dòng phải mở chi tiết");
    mcpCard.querySelector(".ai-ar-mcp-row").click();
    assert.equal(mcpDetail.hidden, true, "Bấm lần nữa phải thu gọn");
    assert.ok(mcpCard.textContent.includes("Đã lưu khoá (…9999)"));
    assert.ok(mcpCard.textContent.includes("Cho phép LAN/nội bộ"));
    assert.equal(mcpCard.textContent.includes("secret-mcp-key-9999"), false, "Không được lộ token thô ra DOM");

    // 3. Kiểm tra kết nối MCP qua POST /api/ai/autoreply/mcp/test
    mcpCard.querySelector(".ai-mcp-test-btn").click();
    await tick();
    await submitConfirmModal("xac-nhan-test");
    const testMcpCall = calls.find((c) => c.url === "/api/ai/autoreply/mcp/test" && c.method === "POST");
    assert.ok(testMcpCall);
    assert.equal(testMcpCall.body.server_id, "thoi_tiet_ha_noi");
    assert.equal(testMcpCall.body.confirm, "xac-nhan-test");
    const mcpTestOut = mcpCard.querySelector(".ai-ar-mcp-test-out");
    assert.equal(mcpTestOut.hidden, false);
    assert.ok(mcpTestOut.textContent.includes("2 công cụ"));
    assert.ok(mcpTestOut.textContent.includes("thoi_tiet"));
    assert.ok(mcpTestOut.textContent.includes("ngay_gio"));

    // 4. Gán máy chủ MCP cho danh_ba để sau đó kiểm tra tỉa ID khi xoá
    const friendCard = root.querySelector('[data-group-kind="danh_ba"]');
    const friendModeCb = friendCard.querySelector('input[data-ar-field="dung_cong_cu"]');
    friendModeCb.checked = true;
    friendModeCb.dispatchEvent({ type: "change" });
    const friendMcpCb = friendCard.querySelector('[data-mcp-server="thoi_tiet_ha_noi"]');
    assert.ok(friendMcpCb);
    friendMcpCb.checked = true;

    // 5. Sửa máy chủ MCP (không nhập token mới -> KHÔNG được gửi auth_token: "")
    mcpCard.querySelector(".ai-mcp-edit-btn").click();
    await tick();
    assert.equal(env.document.getElementById("ai-ar-mcp-id").disabled, true);
    assert.equal(env.document.getElementById("ai-ar-mcp-clear-wrap").hidden, false);
    assert.equal(env.document.getElementById("ai-ar-mcp-cancel-btn").hidden, false);
    assert.equal(mcpFormEl.hidden, false, "Bấm Sửa phải hiện form");
    assert.ok(env.document.getElementById("ai-ar-mcp-token").placeholder.includes("…9999"));

    env.document.getElementById("ai-ar-mcp-name").value = "Thời tiết Pro";
    env.document.getElementById("ai-ar-mcp-timeout").value = "25";
    env.document.getElementById("ai-ar-mcp-save-btn").click();
    await tick();
    await submitConfirmModal("xac-nhan-edit");

    const editPut = calls.filter((c) => c.url === "/api/ai/autoreply" && c.method === "PUT").slice(-1)[0];
    assert.equal(editPut.body.mcp_servers[0].name, "Thời tiết Pro");
    assert.equal(editPut.body.mcp_servers[0].timeout_s, 25);
    assert.equal("auth_token" in editPut.body.mcp_servers[0], false, "Không được gửi auth_token rỗng khi không đổi khoá");
    assert.deepEqual(Array.from(editPut.body.danh_ba.mcp_server_ids), ["thoi_tiet_ha_noi"]);

    // 6. Sửa lại và tích clear_auth -> gửi clear_auth: true
    root.querySelector('[data-mcp-id="thoi_tiet_ha_noi"] .ai-mcp-edit-btn').click();
    await tick();
    env.document.getElementById("ai-ar-mcp-clear-auth").checked = true;
    env.document.getElementById("ai-ar-mcp-save-btn").click();
    await tick();
    await submitConfirmModal("xac-nhan-clear");
    const clearPut = calls.filter((c) => c.url === "/api/ai/autoreply" && c.method === "PUT").slice(-1)[0];
    assert.equal(clearPut.body.mcp_servers[0].clear_auth, true);
    assert.equal("auth_token" in clearPut.body.mcp_servers[0], false);

    // 7. Xoá máy chủ MCP -> tỉa "thoi_tiet_ha_noi" khỏi danh_ba.mcp_server_ids
    root.querySelector('[data-mcp-id="thoi_tiet_ha_noi"] .ai-mcp-del-btn').click();
    await tick();
    await submitConfirmModal("xac-nhan-del");
    const delPut = calls.filter((c) => c.url === "/api/ai/autoreply" && c.method === "PUT").slice(-1)[0];
    assert.equal(delPut.body.mcp_servers.length, 0);
    assert.deepEqual(Array.from(delPut.body.danh_ba.mcp_server_ids), [], "Xoá MCP server phải tỉa ID khỏi quy tắc");
    assert.equal(root.querySelector('[data-mcp-id="thoi_tiet_ha_noi"]'), null);
  });

  it("chuyển nhóm danh_ba và nhom sang Chế độ: Dùng công cụ (MCP), ẩn/hiện KB scope vs MCP wrap và lưu dung_cong_cu + mcp_server_ids", async () => {
    const calls = [];
    let configState = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      mcp_servers: [
        { id: "crm_srv", name: "CRM Nội Bộ", url: "https://mcp.example.com/crm", allow_private: true, timeout_s: 15, has_auth: false, auth_hint: "" },
      ],
      nguoi_la: { bat: false, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], dung_cong_cu: false, mcp_server_ids: [] },
      danh_ba: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], dung_cong_cu: false, mcp_server_ids: [] },
      nguoi_cu_the: [],
      nhom: [
        { id: "grp_sales", ten: "Nhóm Sale", bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"], dung_cong_cu: false, mcp_server_ids: [] },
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
    const submitConfirmModal = async (secret = "pass-123") => {
      const dlg = env.document.querySelector(".fwd-dlg");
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

    // Ban đầu (chế độ KB): scopeWrap hiện, mcpWrap ẩn
    const friendCard = root.querySelector('[data-group-kind="danh_ba"]');
    const friendScopeWrap = friendCard.querySelector(".ai-ar-scope-wrap");
    const friendMcpWrap = friendCard.querySelector(".ai-ar-mcp-wrap");
    assert.equal(friendScopeWrap.hidden, false);
    assert.equal(friendMcpWrap.hidden, true);

    const groupRow = env.document.getElementById("ai-ar-specific-groups").querySelector(".ai-ar-specific-row");
    assert.ok(groupRow);
    const groupScopeWrap = groupRow.querySelector(".ai-ar-scope-wrap");
    const groupMcpWrap = groupRow.querySelector(".ai-ar-mcp-wrap");
    assert.equal(groupScopeWrap.hidden, false);
    assert.equal(groupMcpWrap.hidden, true);

    // Chuyển danh_ba sang cả 2 nguồn rồi sang chỉ MCP; nhom bật cả 2 nguồn (KB + MCP)
    const friendKbCb = friendCard.querySelector('input[data-ar-field="dung_kb"]');
    const friendMcpModeCb = friendCard.querySelector('input[data-ar-field="dung_cong_cu"]');
    assert.equal(friendKbCb.checked, true);
    assert.equal(friendMcpModeCb.checked, false);

    friendMcpModeCb.checked = true;
    friendMcpModeCb.dispatchEvent({ type: "change" });
    assert.equal(friendScopeWrap.hidden, false, "Bật cả hai phải giữ scopeWrap");
    assert.equal(friendMcpWrap.hidden, false, "Bật cả hai phải hiện mcpWrap");
    assert.ok(friendCard.querySelector(".ai-src-row-model").textContent.includes("KB + Công cụ MCP"));

    friendKbCb.checked = false;
    friendKbCb.dispatchEvent({ type: "change" });
    assert.equal(friendScopeWrap.hidden, true);
    assert.equal(friendMcpWrap.hidden, false);
    assert.ok(friendCard.querySelector(".ai-src-row-model").textContent.includes("Công cụ MCP"));

    // Thử bỏ tích nốt nguồn cuối cùng -> giữ lại checked=true và hiện lỗi
    friendMcpModeCb.checked = false;
    friendMcpModeCb.dispatchEvent({ type: "change" });
    assert.equal(friendMcpModeCb.checked, true, "Không được phép bỏ tích cả hai nguồn");
    assert.equal(friendCard.querySelector(".ai-ar-source-mode-err").hidden, false);

    friendCard.querySelector('[data-mcp-server="crm_srv"]').checked = true;

    const groupMcpModeCb = groupRow.querySelector('input[data-ar-field="dung_cong_cu"]');
    groupMcpModeCb.checked = true;
    groupMcpModeCb.dispatchEvent({ type: "change" });
    assert.equal(groupScopeWrap.hidden, false);
    assert.equal(groupMcpWrap.hidden, false);
    groupRow.querySelector('[data-mcp-server="crm_srv"]').checked = true;

    // Lưu cấu hình qua #ai-ar-save-btn
    env.document.getElementById("ai-ar-save-btn").click();
    await tick();
    await submitConfirmModal("save-tools-1");

    const putCall = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT");
    assert.ok(putCall);
    assert.equal(putCall.body.danh_ba.dung_kb, false);
    assert.equal(putCall.body.danh_ba.dung_cong_cu, true);
    assert.deepEqual(Array.from(putCall.body.danh_ba.mcp_server_ids), ["crm_srv"]);
    assert.equal(putCall.body.nhom[0].dung_kb, true);
    assert.equal(putCall.body.nhom[0].dung_cong_cu, true);
    assert.deepEqual(Array.from(putCall.body.nhom[0].mcp_server_ids), ["crm_srv"]);
    assert.equal(putCall.body.mcp_servers.length, 1);
    assert.equal(putCall.body.mcp_servers[0].id, "crm_srv");

    // Sau render lại: bật lại dung_kb rồi bỏ dung_cong_cu -> hiện lại .ai-ar-scope-wrap và ẩn .ai-ar-mcp-wrap
    const friendCardAfter = root.querySelector('[data-group-kind="danh_ba"]');
    const friendKbAfter = friendCardAfter.querySelector('input[data-ar-field="dung_kb"]');
    const friendMcpAfter = friendCardAfter.querySelector('input[data-ar-field="dung_cong_cu"]');
    assert.equal(friendKbAfter.checked, false);
    assert.equal(friendMcpAfter.checked, true);
    assert.equal(friendCardAfter.querySelector(".ai-ar-scope-wrap").hidden, true);
    assert.equal(friendCardAfter.querySelector(".ai-ar-mcp-wrap").hidden, false);

    friendKbAfter.checked = true;
    friendKbAfter.dispatchEvent({ type: "change" });
    friendMcpAfter.checked = false;
    friendMcpAfter.dispatchEvent({ type: "change" });
    assert.equal(friendCardAfter.querySelector(".ai-ar-scope-wrap").hidden, false);
    assert.equal(friendCardAfter.querySelector(".ai-ar-mcp-wrap").hidden, true);
  });

  it("hiển thị dry-run test và nhật ký với dung_cong_cu, tools_used, loi_mcp và bo_qua_het_vong", async () => {
    let dryRunMode = "tools_only";
    const api = async (url, method = "GET", body) => {
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [{ id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" }],
        };
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return {
          config: {
            bat_tong: true,
            cooldown_s: 30,
            min_confidence: 0.25,
            mcp_servers: [{ id: "weather", name: "Weather", url: "https://mcp.example.com/mcp", allow_private: false, timeout_s: 15, has_auth: false, auth_hint: "" }],
            nguoi_la: {},
            danh_ba: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: [], dung_cong_cu: true, mcp_server_ids: ["weather"] },
            nguoi_cu_the: [],
            nhom: [],
          },
        };
      }
      if (url === "/api/ai/kb/categories") return { categories: [] };
      if (url.startsWith("/api/ai/autoreply/logs")) {
        return {
          logs: [
            {
              id: "log_tool_ok",
              at: 1700000700,
              sender_name: "Bạn Thân",
              ai_source_name: "Gemini",
              dung_cong_cu: true,
              tools_used: ["thoi_tiet", "ngay_gio"],
              grounded: false,
              outcome: "da_gui",
              incoming_preview: "Hôm nay Hà Nội mấy độ?",
              reply_text: "Hà Nội hiện tại 26°C, trời mát.",
            },
            {
              id: "log_mcp_err",
              at: 1700000800,
              sender_name: "Khách B",
              dung_cong_cu: true,
              tools_used: [],
              grounded: false,
              outcome: "loi_mcp",
              reason: "mcp_khong_co_cong_cu",
            },
            {
              id: "log_max_rounds",
              at: 1700000900,
              sender_name: "Khách C",
              dung_cong_cu: true,
              tools_used: ["tra_don"],
              grounded: false,
              outcome: "bo_qua_het_vong",
              reason: "het_vong_cong_cu",
            },
            {
              id: "log_dual_ok",
              at: 1700000950,
              sender_name: "Khách D",
              dung_kb: true,
              dung_cong_cu: true,
              tools_used: ["tra_don"],
              grounded: false,
              outcome: "da_gui",
              reply_text: "Đơn đã giao sáng nay.",
            },
          ],
        };
      }
      if (url === "/api/ai/autoreply/test" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        if (dryRunMode === "dual_fallback") {
          return {
            matched: true,
            group_kind: "danh_ba",
            mode: "tu_gui",
            dung_kb: true,
            dung_cong_cu: true,
            tools_used: ["thoi_tiet"],
            tool_rounds: 1,
            grounded: false,
            confidence: 0.1,
            snippets: [],
            reply_preview: "Hà Nội 26°C từ MCP.",
          };
        }
        return {
          matched: true,
          group_kind: "danh_ba",
          mode: "tu_gui",
          dung_cong_cu: true,
          tools_used: ["thoi_tiet"],
          tool_rounds: 1,
          grounded: false,
          confidence: 0,
          reply_preview: "Thời tiết Hà Nội 26°C.",
        };
      }
      return { ok: true };
    };

    const env = createMockEnv();
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h, svg: env.svg, put: env.put, section: env.section,
      api, toast: () => {}, uiConfirm: async () => true, S: {},
    });
    env.document.body.append(root);
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    // 1. Nhật ký hiển thị đúng badge & nhãn outcome MCP
    const logsEl = env.document.getElementById("ai-ar-logs-list");
    const logsText = logsEl.textContent;
    assert.ok(logsText.includes("Công cụ MCP"), "Log dung_cong_cu phải hiển thị nhãn Công cụ MCP");
    assert.ok(logsText.includes("KB + Công cụ MCP"), "Log chế độ kép phải hiển thị nhãn KB + Công cụ MCP");
    assert.equal(logsText.includes("Nối đất CHƯA ĐẠT"), false, "Log dung_cong_cu không được hiển thị Nối đất CHƯA ĐẠT");
    assert.ok(logsText.includes("Công cụ đã dùng: thoi_tiet, ngay_gio"));
    assert.ok(logsText.includes("Lỗi MCP"));
    assert.ok(logsText.includes("Bỏ qua (hết vòng công cụ)"));
    assert.ok(logsText.includes("mcp_khong_co_cong_cu"));
    assert.ok(logsText.includes("het_vong_cong_cu"));

    const fmt = (o) => {
      const r = env.RaloAiAutoReply.formatLogOutcome(o);
      return { label: r.label, cls: r.cls };
    };
    assert.deepEqual(fmt("loi_mcp"), { label: "Lỗi MCP", cls: "bad" });
    assert.deepEqual(fmt("bo_qua_het_vong"), { label: "Bỏ qua (hết vòng công cụ)", cls: "warn" });

    // 2. Dry-run test ở chế độ công cụ MCP
    env.document.getElementById("ai-ar-test-text").value = "Thời tiết hôm nay?";
    env.document.getElementById("ai-ar-test-group").value = "friend";
    env.document.getElementById("ai-ar-test-btn").click();
    await tick();
    const dlg = env.document.querySelector(".fwd-dlg");
    env.document.getElementById("ai-confirm-input").value = "pin-123";
    dlg.querySelector(".btn.primary").click();
    await tick();

    const testOutText = env.document.getElementById("ai-ar-test-out").textContent;
    assert.ok(testOutText.includes("Chế độ: Công cụ (MCP)"));
    assert.equal(testOutText.includes("CHƯA ĐẠT nối đất"), false);
    assert.ok(testOutText.includes("Công cụ đã dùng: thoi_tiet"));
    assert.ok(testOutText.includes("Thời tiết Hà Nội 26°C."));

    // 3. Dry-run test ở chế độ kép (KB + MCP fallback)
    dryRunMode = "dual_fallback";
    env.document.getElementById("ai-ar-test-btn").click();
    await tick();
    const dlg2 = env.document.querySelector(".fwd-dlg");
    env.document.getElementById("ai-confirm-input").value = "pin-123";
    dlg2.querySelector(".btn.primary").click();
    await tick();

    const dualOutText = env.document.getElementById("ai-ar-test-out").textContent;
    assert.ok(dualOutText.includes("Chế độ: KB + Công cụ (MCP)"));
    assert.ok(dualOutText.includes("KB thiếu → dùng MCP"));
    assert.ok(dualOutText.includes("Hà Nội 26°C từ MCP."));
  });
});
