"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const AI_AUTOREPLY_JS_PATH = path.join(__dirname, "..", "static", "zalo", "ai-autoreply.js");
const AI_SETTINGS_JS_PATH = path.join(__dirname, "..", "static", "zalo", "ai-settings.js");

function createMockEnv(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();

  const matchesSingle = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    let rest = String(sel || "").trim();
    if (!rest) return false;

    const attrChecks = [];
    rest = rest.replace(/\[([^\]=]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/g, (_, name, dq, sq, bare) => {
      const hasVal = dq !== undefined || sq !== undefined || bare !== undefined;
      const val = dq !== undefined ? dq : (sq !== undefined ? sq : bare);
      attrChecks.push({ name: name.trim(), hasVal, val });
      return "";
    });

    if (rest) {
      const nodeCls = String(node.className || "").split(/\s+/).filter(Boolean);
      const parts = rest.split(/(?=[.#])/).filter(Boolean);
      for (const part of parts) {
        if (part.startsWith("#")) {
          if (node.id !== part.slice(1)) return false;
        } else if (part.startsWith(".")) {
          if (!nodeCls.includes(part.slice(1))) return false;
        } else {
          if (String(node.tagName || "").toLowerCase() !== part.toLowerCase()) return false;
        }
      }
    }

    for (const ac of attrChecks) {
      const actual = node.getAttribute(ac.name);
      if (ac.hasVal) {
        if (actual !== ac.val) return false;
      } else if (actual === null) {
        return false;
      }
    }
    return true;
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
      role: "",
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
      click() {
        if (this.disabled) return;
        return this.dispatchEvent({ type: "click", target: this });
      },
      getBoundingClientRect() { return { left: 8, right: 64, top: 90, bottom: 130, width: 56, height: 40 }; },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        if (k === "id") { this.id = s; elements.set(s, this); }
        else if (k === "class") this.className = s;
        else if (k === "value") this.value = s;
        else if (k === "type") this.type = s;
        else if (k === "role") this.role = s;
        else if (k === "placeholder") this.placeholder = s;
        else if (k === "href") this.href = s;
        else if (k === "target") this.target = s;
        else if (k === "rel") this.rel = s;
        else if (k === "disabled") this.disabled = v !== false && v !== "false";
        else if (k === "hidden") this.hidden = v !== false && v !== "false";
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          this.dataset[camel] = s;
        }
        attrs[k] = s;
      },
      getAttribute(k) {
        if (k === "id") return this.id || null;
        if (k === "class") return this.className || null;
        if (k === "type") return this.type || (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null);
        if (k === "role") return this.role || (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null);
        if (k === "disabled") return this.disabled ? (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : "") : null;
        if (k === "hidden") return this.hidden ? (Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : "") : null;
        return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
      },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "disabled") this.disabled = false;
        else if (k === "hidden") this.hidden = false;
        else if (k === "role") this.role = "";
        else if (k === "class") this.className = "";
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          delete this.dataset[camel];
        }
      },
      hasAttribute(k) { return this.getAttribute(k) !== null; },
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
  vm.runInContext(arCode, ctx, { filename: "ai-autoreply.js" });
  const settingsCode = fs.readFileSync(AI_SETTINGS_JS_PATH, "utf8");
  vm.runInContext(settingsCode, ctx, { filename: "ai-settings.js" });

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
      else if (k === "hidden") el.hidden = Boolean(v);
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
    MockFile,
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

async function submitConfirmModal(env, secret = "pass-123") {
  const dlg = env.document.querySelector(".fwd-dlg");
  if (!dlg) return false;
  const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
  if (confirmInput) confirmInput.value = secret;
  const okBtn = dlg.querySelector(".btn.primary");
  if (okBtn) okBtn.click();
  await tick();
  return true;
}

function isPickerClosed(env, pickerId) {
  const el = env.document.getElementById(pickerId);
  return !el || el.hidden === true;
}

function parseApiUrl(rawUrl) {
  const parts = String(rawUrl || "").split("?");
  return {
    pathname: parts[0],
    params: new URLSearchParams(parts[1] || ""),
  };
}

function toHost(v) {
  return JSON.parse(JSON.stringify(v));
}

describe("window.RaloAiAutoReply — Unit tests cho helper chọn danh bạ & nhóm", () => {
  it("extractContactsFromResponse giữ bạn bè & nhóm thường, lọc OA/Bot/Cloud/send2me_id/ownUid, khử trùng và sắp xếp tăng dần", () => {
    const env = createMockEnv();
    const { extractContactsFromResponse } = env.RaloAiAutoReply;
    assert.equal(typeof extractContactsFromResponse, "function");

    const extracted = extractContactsFromResponse({
      send2me_id: "cloud_send2me",
      friends: {
        rows: [
          { id: "u_cuong", name: "Cường Phạm" },
          { id: "u_an", name: "An Nguyễn" },
          { id: "u_cuong", name: "Cường Phạm (trùng)" },
          { id: "oa_1", name: "Zalo Official", is_oa: true },
          { id: "bot_1", name: "Trợ lý Bot", is_bot: true },
          { id: "cloud_1", name: "Cloud của tôi", is_cloud: true },
          { id: "oa_kind", name: "Shop OA", account_kind: "oa" },
          { id: "bot_kind", name: "Bot Kind", account_kind: "bot" },
          { id: "cloud_kind", name: "Cloud Kind", account_kind: "cloud" },
          { id: "cloud_send2me", name: "Truyền File" },
          { id: "acc_self", name: "Tài khoản đang đăng nhập" },
          { id: "u_binh", name: "Bình Lê" },
        ],
      },
      groups: {
        rows: [
          { id: "g_z", name: "Nhóm Z" },
          { id: "g_a", name: "Nhóm A" },
          { id: "g_z", name: "Nhóm Z trùng" },
        ],
      },
    }, "acc_self");

    assert.ok(extracted && Array.isArray(extracted.friends) && Array.isArray(extracted.groups));
    assert.deepEqual(toHost(extracted.friends.map((x) => x.id)), ["u_an", "u_binh", "u_cuong"]);
    assert.deepEqual(toHost(extracted.groups.map((x) => x.id)), ["g_a", "g_z"]);
  });

  it("extractGroupThreadsFromConversations lọc thread nhóm, khử trùng và sắp xếp tăng dần theo tên", () => {
    const env = createMockEnv();
    const { extractGroupThreadsFromConversations } = env.RaloAiAutoReply;
    assert.equal(typeof extractGroupThreadsFromConversations, "function");

    const groups = extractGroupThreadsFromConversations({
      threads: [
        { thread_id: "u_1", thread_type: "user", name: "Tin nhắn cá nhân" },
        { thread_id: "g_3", thread_type: "group", name: "Nhóm Hỗ Trợ" },
        { thread_id: "g_1", thread_type: "group", name: "Ban Điều Hành" },
        { thread_id: "g_3", thread_type: "group", name: "Nhóm Hỗ Trợ trùng" },
        { id: "g_2", type: "group", name: "Kinh Doanh" },
      ],
    });

    assert.ok(Array.isArray(groups));
    assert.deepEqual(toHost(groups.map((x) => x.id)), ["g_1", "g_2", "g_3"]);
  });

  it("filterPickerEntries tìm kiếm không phân biệt hoa thường, bỏ dấu tiếng Việt và khớp cả id", () => {
    const env = createMockEnv();
    const { filterPickerEntries } = env.RaloAiAutoReply;
    assert.equal(typeof filterPickerEntries, "function");

    const entries = [
      { id: "u_101", name: "Lê Minh Quân" },
      { id: "u_202", name: "Đặng Thuỳ Trang" },
      { id: "987654321", name: "Nguyễn Văn An" },
    ];

    assert.equal(filterPickerEntries(entries, "").length, 3);
    assert.deepEqual(toHost(filterPickerEntries(entries, "le minh").map((x) => x.id)), ["u_101"]);
    assert.deepEqual(toHost(filterPickerEntries(entries, "LÊ MINH").map((x) => x.id)), ["u_101"]);
    assert.deepEqual(toHost(filterPickerEntries(entries, "dang thuy").map((x) => x.id)), ["u_202"]);
    assert.deepEqual(toHost(filterPickerEntries(entries, "98765").map((x) => x.id)), ["987654321"]);
    assert.deepEqual(toHost(filterPickerEntries(entries, "khong-ton-tai")), []);
  });

  it("normalizeSpecificRule giữ id, đọc label/ten/name và bảo toàn đầy đủ các trường rule", () => {
    const env = createMockEnv();
    const { normalizeSpecificRule } = env.RaloAiAutoReply;
    assert.equal(typeof normalizeSpecificRule, "function");

    const fromLabel = normalizeSpecificRule({
      id: "u_1",
      label: "Lê Minh Quân",
      bat: true,
      che_do: "goi_y",
      ai_source_id: "gemini",
      dung_cong_cu: true,
      data_scope: ["cat_1", "cat_1"],
      mcp_server_ids: ["mcp_1"],
    });
    assert.equal(fromLabel.id, "u_1");
    assert.equal(fromLabel.label, "Lê Minh Quân");
    assert.equal(fromLabel.bat, true);
    assert.equal(fromLabel.che_do, "goi_y");
    assert.equal(fromLabel.ai_source_id, "gemini");
    assert.equal(fromLabel.dung_kb, false);
    assert.equal(fromLabel.dung_cong_cu, true);
    assert.deepEqual(toHost(fromLabel.data_scope), ["cat_1"]);
    assert.deepEqual(toHost(fromLabel.mcp_server_ids), ["mcp_1"]);

    const fromTen = normalizeSpecificRule({ id: "u_2", ten: "Chị Bình", bat: false });
    assert.equal(fromTen.id, "u_2");
    assert.equal(fromTen.label, "Chị Bình");
    assert.equal(fromTen.bat, false);
    assert.equal(fromTen.dung_kb, true);
    assert.equal(fromTen.dung_cong_cu, false);

    const fromName = normalizeSpecificRule({ id: "u_3", name: "Anh Cường", enabled: true });
    assert.equal(fromName.id, "u_3");
    assert.equal(fromName.label, "Anh Cường");
    assert.equal(fromName.bat, true);
  });
});

describe("UI chọn danh bạ cho nguoi_cu_the", () => {
  it("mở picker qua GET /api/contacts?account=acc_77, lọc OA/Bot/Cloud/ownUid, tìm kiếm giữ focus, chọn, kiểm tra Đã thêm, lưu và đổi người", async () => {
    const calls = [];
    let savedConfig = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      nguoi_la: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      danh_ba: { bat: false, ai_source_id: "", che_do: "goi_y", data_scope: [] },
      nguoi_cu_the: [],
      nhom: [],
    };

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      const { pathname, params } = parseApiUrl(url);
      if (pathname === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [
            { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" },
            { id: "openai", type: "openai_compat", name: "OpenAI GPT", base_url: "https://api.openai.com/v1", model: "gpt-4o-mini", has_key: true, state: "ok" },
          ],
        };
      }
      if (pathname === "/api/ai/autoreply" && method === "GET") return savedConfig;
      if (pathname === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        savedConfig = Object.assign({}, savedConfig, body);
        delete savedConfig.confirm;
        return savedConfig;
      }
      if (pathname === "/api/ai/kb/categories") return { categories: [] };
      if (pathname === "/api/ai/autoreply/logs") return { logs: [] };
      if (pathname === "/api/contacts" && method === "GET") {
        assert.equal(params.get("account"), "acc_77");
        return {
          send2me_id: "cloud_me",
          friends: {
            rows: [
              { id: "u_minh", name: "Lê Minh Quân" },
              { id: "u_hoa", name: "Nguyễn Thị Hoa" },
              { id: "oa_9", name: "Zalo OA Official", is_oa: true },
              { id: "bot_9", name: "Chatbot CSKH", is_bot: true },
              { id: "cloud_9", name: "Cloud Cá Nhân", is_cloud: true },
              { id: "kind_oa", name: "Shop OA", account_kind: "oa" },
              { id: "kind_bot", name: "Helper Bot", account_kind: "bot" },
              { id: "kind_cloud", name: "My Cloud", account_kind: "cloud" },
              { id: "cloud_me", name: "Send2Me Cloud" },
              { id: "acc_77", name: "Chính Tài Khoản Này" },
            ],
          },
          groups: { rows: [] },
        };
      }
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
      S: { uid: "acc_77" },
    });
    env.document.body.append(root);

    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    const specificUsers = env.document.getElementById("ai-ar-specific-users");
    assert.ok(specificUsers);
    assert.equal(specificUsers.querySelectorAll('input[type="text"]').length, 0);
    assert.equal(specificUsers.querySelectorAll('[data-ar-field="ten"]').length, 0);

    // Mở picker người cụ thể
    const addUserBtn = env.document.getElementById("ai-ar-add-user");
    assert.ok(addUserBtn);
    addUserBtn.click();
    await tick();

    const contactCalls = calls.filter((c) => parseApiUrl(c.url).pathname === "/api/contacts");
    assert.equal(contactCalls.length, 1);
    assert.equal(contactCalls[0].url, "/api/contacts?account=acc_77");
    assert.equal(calls.some((c) => c.url === "/api/contacts"), false);

    const picker = env.document.getElementById("ai-ar-user-picker");
    assert.ok(picker);
    assert.equal(picker.hidden, false);

    const pickerBody = env.document.getElementById("ai-ar-user-picker-body");
    assert.ok(pickerBody);
    const bodyText = pickerBody.textContent;
    assert.ok(bodyText.includes("Lê Minh Quân"));
    assert.ok(bodyText.includes("Nguyễn Thị Hoa"));
    for (const forbiddenName of ["Zalo OA Official", "Chatbot CSKH", "Cloud Cá Nhân", "Shop OA", "Helper Bot", "My Cloud", "Send2Me Cloud", "Chính Tài Khoản Này"]) {
      assert.equal(bodyText.includes(forbiddenName), false, "Không được hiển thị: " + forbiddenName);
    }

    // Lọc tìm kiếm và giữ nguyên identity của #ai-ar-user-picker-search
    const searchEl = env.document.getElementById("ai-ar-user-picker-search");
    assert.ok(searchEl);
    assert.equal(searchEl.type, "search");
    searchEl.value = "le minh";
    searchEl.dispatchEvent({ type: "input" });
    await tick();

    assert.strictEqual(env.document.getElementById("ai-ar-user-picker-search"), searchEl);
    const filteredItems = pickerBody.querySelectorAll(".ai-ar-picker-item");
    assert.equal(filteredItems.length, 1);
    assert.equal(filteredItems[0].getAttribute("data-pick-id"), "u_minh");
    assert.equal(filteredItems[0].getAttribute("data-pick-label"), "Lê Minh Quân");

    // Chọn trực tiếp từ danh sách không gõ ID/tên
    filteredItems[0].click();
    await tick();

    assert.equal(isPickerClosed(env, "ai-ar-user-picker"), true);
    const specificUsersAfterPick = env.document.getElementById("ai-ar-specific-users");
    const rows = specificUsersAfterPick.querySelectorAll(".ai-ar-specific-row");
    assert.equal(rows.length, 1);
    const row = rows[0];
    assert.equal(row.getAttribute("data-rule-id"), "u_minh");
    assert.equal(row.getAttribute("data-rule-label"), "Lê Minh Quân");

    // Không có ô nhập tay id / label / ten
    assert.equal(specificUsersAfterPick.querySelectorAll('input[type="text"]').length, 0);
    const idDisp = row.querySelector('[data-ar-field="id"]');
    const labelDisp = row.querySelector('[data-ar-field="label"]');
    if (idDisp) assert.notEqual(idDisp.tagName, "INPUT");
    if (labelDisp) assert.notEqual(labelDisp.tagName, "INPUT");

    // Mở lại picker -> mục đã thêm phải disabled và hiển thị "Đã thêm"
    env.document.getElementById("ai-ar-add-user").click();
    await tick();
    const reopenedItem = env.document.getElementById("ai-ar-user-picker-body").querySelector('.ai-ar-picker-item[data-pick-id="u_minh"]');
    assert.ok(reopenedItem);
    assert.equal(reopenedItem.disabled, true);
    assert.ok(reopenedItem.textContent.includes("Đã thêm"));

    const closeBtn = env.document.getElementById("ai-ar-user-picker-close");
    assert.ok(closeBtn);
    closeBtn.click();
    await tick();
    assert.equal(isPickerClosed(env, "ai-ar-user-picker"), true);

    // Đổi chế độ sang goi_y và nguồn AI sang gemini rồi lưu
    const rowForEdit = env.document.getElementById("ai-ar-specific-users").querySelector(".ai-ar-specific-row");
    const modeSel = rowForEdit.querySelector('[data-ar-field="che_do"]');
    const srcSel = rowForEdit.querySelector('[data-ar-field="ai_source_id"]');
    assert.ok(modeSel && srcSel);
    modeSel.value = "goi_y";
    modeSel.dispatchEvent({ type: "change" });
    srcSel.value = "gemini";
    srcSel.dispatchEvent({ type: "change" });

    env.document.getElementById("ai-ar-save-btn").click();
    await tick();
    await submitConfirmModal(env, "pin-user-1");

    const putCall = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT" && c.body && c.body.confirm === "pin-user-1");
    assert.ok(putCall);
    assert.equal(putCall.body.nguoi_cu_the.length, 1);
    assert.deepEqual(toHost(putCall.body.nguoi_cu_the[0]), {
      id: "u_minh",
      label: "Lê Minh Quân",
      bat: true,
      che_do: "goi_y",
      ai_source_id: "gemini",
      chi_noi_dung: false,
      dung_kb: true,
      dung_cong_cu: false,
      data_scope: [],
      mcp_server_ids: [],
    });
    assert.equal(Object.prototype.hasOwnProperty.call(putCall.body.nguoi_cu_the[0], "ten"), false);

    // Đổi người qua .ai-ar-change-target -> cập nhật id + label, bảo toàn che_do & ai_source_id
    const changeBtn = env.document.getElementById("ai-ar-specific-users").querySelector(".ai-ar-specific-row .ai-ar-change-target");
    assert.ok(changeBtn);
    changeBtn.click();
    await tick();
    assert.equal(isPickerClosed(env, "ai-ar-user-picker"), false);

    const otherItem = env.document.getElementById("ai-ar-user-picker-body").querySelector('.ai-ar-picker-item[data-pick-id="u_hoa"]');
    assert.ok(otherItem);
    otherItem.click();
    await tick();

    assert.equal(isPickerClosed(env, "ai-ar-user-picker"), true);
    const updatedRows = env.document.getElementById("ai-ar-specific-users").querySelectorAll(".ai-ar-specific-row");
    assert.equal(updatedRows.length, 1);
    assert.equal(updatedRows[0].getAttribute("data-rule-id"), "u_hoa");
    assert.equal(updatedRows[0].getAttribute("data-rule-label"), "Nguyễn Thị Hoa");
    assert.equal(updatedRows[0].querySelector('[data-ar-field="che_do"]').value, "goi_y");
    assert.equal(updatedRows[0].querySelector('[data-ar-field="ai_source_id"]').value, "gemini");
  });
});

describe("UI chọn nhóm cho nhom & fallback /api/conversations", () => {
  it("lấy nhóm từ /api/contacts?account=acc_88, lọc, chọn và lưu nhom[0] không có ten", async () => {
    const calls = [];
    let savedConfig = {
      bat_tong: false,
      cooldown_s: 30,
      min_confidence: 0.25,
      nguoi_la: {},
      danh_ba: {},
      nguoi_cu_the: [],
      nhom: [],
    };

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      const { pathname, params } = parseApiUrl(url);
      if (pathname === "/api/ai/sources") return { default_source_id: "gemini", sources: [] };
      if (pathname === "/api/ai/autoreply" && method === "GET") return savedConfig;
      if (pathname === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        savedConfig = Object.assign({}, savedConfig, body);
        delete savedConfig.confirm;
        return savedConfig;
      }
      if (pathname === "/api/ai/kb/categories") return { categories: [] };
      if (pathname === "/api/ai/autoreply/logs") return { logs: [] };
      if (pathname === "/api/contacts" && method === "GET") {
        assert.equal(params.get("account"), "acc_88");
        return {
          friends: { rows: [] },
          groups: {
            rows: [
              { id: "g_sales", name: "Nhóm Bán Hàng" },
              { id: "g_tech", name: "Đội Kỹ Thuật" },
            ],
          },
        };
      }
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
      S: { uid: "acc_88" },
    });
    env.document.body.append(root);

    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    env.document.getElementById("ai-ar-add-group").click();
    await tick();

    assert.ok(calls.some((c) => c.url === "/api/contacts?account=acc_88"));
    const picker = env.document.getElementById("ai-ar-group-picker");
    assert.ok(picker && picker.hidden === false);

    const searchEl = env.document.getElementById("ai-ar-group-picker-search");
    assert.ok(searchEl);
    searchEl.value = "ky thuat";
    searchEl.dispatchEvent({ type: "input" });
    await tick();

    assert.strictEqual(env.document.getElementById("ai-ar-group-picker-search"), searchEl);
    const items = env.document.getElementById("ai-ar-group-picker-body").querySelectorAll(".ai-ar-picker-item");
    assert.equal(items.length, 1);
    assert.equal(items[0].getAttribute("data-pick-id"), "g_tech");
    assert.equal(items[0].getAttribute("data-pick-label"), "Đội Kỹ Thuật");

    items[0].click();
    await tick();

    assert.equal(isPickerClosed(env, "ai-ar-group-picker"), true);
    const specificGroups = env.document.getElementById("ai-ar-specific-groups");
    assert.equal(specificGroups.querySelectorAll('input[type="text"]').length, 0);
    const row = specificGroups.querySelector(".ai-ar-specific-row");
    assert.ok(row);
    assert.equal(row.getAttribute("data-rule-id"), "g_tech");
    assert.equal(row.getAttribute("data-rule-label"), "Đội Kỹ Thuật");

    env.document.getElementById("ai-ar-save-btn").click();
    await tick();
    await submitConfirmModal(env, "pin-group-1");

    const putCall = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT" && c.body && c.body.confirm === "pin-group-1");
    assert.ok(putCall);
    assert.equal(putCall.body.nhom.length, 1);
    assert.equal(putCall.body.nhom[0].id, "g_tech");
    assert.equal(putCall.body.nhom[0].label, "Đội Kỹ Thuật");
    assert.equal(Object.prototype.hasOwnProperty.call(putCall.body.nhom[0], "ten"), false);
  });

  it("fallback sang GET /api/conversations?account=acc_99 khi /api/contacts trả groups.rows rỗng", async () => {
    const calls = [];
    const api = async (url, method = "GET") => {
      calls.push({ url, method });
      const { pathname, params } = parseApiUrl(url);
      if (pathname === "/api/ai/sources") return { default_source_id: "gemini", sources: [] };
      if (pathname === "/api/ai/autoreply") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (pathname === "/api/ai/kb/categories") return { categories: [] };
      if (pathname === "/api/ai/autoreply/logs") return { logs: [] };
      if (pathname === "/api/contacts") {
        assert.equal(params.get("account"), "acc_99");
        return { friends: { rows: [] }, groups: { rows: [] } };
      }
      if (pathname === "/api/conversations") {
        assert.equal(params.get("account"), "acc_99");
        return {
          threads: [
            { thread_id: "u_private", thread_type: "user", name: "Người dùng riêng" },
            { thread_id: "g_cskh", thread_type: "group", name: "Nhóm CSKH 24/7" },
          ],
        };
      }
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
      S: { uid: "acc_99" },
    });
    env.document.body.append(root);

    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    env.document.getElementById("ai-ar-add-group").click();
    await tick();

    assert.ok(calls.some((c) => c.url === "/api/contacts?account=acc_99"));
    assert.ok(calls.some((c) => c.url === "/api/conversations?account=acc_99"));

    const bodyEl = env.document.getElementById("ai-ar-group-picker-body");
    assert.ok(bodyEl.textContent.includes("Nhóm CSKH 24/7"));
    assert.equal(bodyEl.textContent.includes("Người dùng riêng"), false);

    const pickBtn = bodyEl.querySelector('.ai-ar-picker-item[data-pick-id="g_cskh"]');
    assert.ok(pickBtn);
    pickBtn.click();
    await tick();

    const row = env.document.getElementById("ai-ar-specific-groups").querySelector(".ai-ar-specific-row");
    assert.ok(row);
    assert.equal(row.getAttribute("data-rule-id"), "g_cskh");
    assert.equal(row.getAttribute("data-rule-label"), "Nhóm CSKH 24/7");
  });
});

describe("Xử lý lỗi tải danh bạ & nút làm mới", () => {
  it("hiển thị thông báo lỗi khi danh_ba_bi_gioi_han và gọi ?force=1&account=... khi bấm làm mới", async () => {
    const calls = [];
    let attempt = 0;

    const api = async (url, method = "GET") => {
      calls.push({ url, method });
      const { pathname, params } = parseApiUrl(url);
      if (pathname === "/api/ai/sources") return { default_source_id: "gemini", sources: [] };
      if (pathname === "/api/ai/autoreply") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (pathname === "/api/ai/kb/categories") return { categories: [] };
      if (pathname === "/api/ai/autoreply/logs") return { logs: [] };
      if (pathname === "/api/contacts") {
        attempt += 1;
        assert.equal(params.get("account"), "acc_55");
        if (attempt === 1) {
          return { error: "danh_ba_bi_gioi_han", retry_after_seconds: 30 };
        }
        return {
          friends: { rows: [{ id: "u_retry", name: "Khách Hàng Mới" }] },
          groups: { rows: [] },
        };
      }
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
      S: { uid: "acc_55" },
    });
    env.document.body.append(root);

    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    env.document.getElementById("ai-ar-add-user").click();
    await tick();

    const pickerBody = env.document.getElementById("ai-ar-user-picker-body");
    assert.ok(pickerBody);
    assert.equal(pickerBody.querySelectorAll(".ai-ar-picker-item").length, 0);
    assert.ok(pickerBody.textContent.trim().length > 0);
    assert.ok(pickerBody.textContent.includes("30") || pickerBody.textContent.includes("giới hạn") || pickerBody.textContent.includes("danh_ba_bi_gioi_han"));

    const refreshBtn = env.document.getElementById("ai-ar-user-picker-refresh");
    assert.ok(refreshBtn);
    refreshBtn.click();
    await tick();

    const refreshCall = calls.find((c) => {
      const parsed = parseApiUrl(c.url);
      return parsed.pathname === "/api/contacts" && parsed.params.get("force") === "1" && parsed.params.get("account") === "acc_55";
    });
    assert.ok(refreshCall, "Phải gọi GET /api/contacts?force=1&account=acc_55 khi bấm làm mới");

    const items = pickerBody.querySelectorAll(".ai-ar-picker-item");
    assert.equal(items.length, 1);
    assert.equal(items[0].getAttribute("data-pick-id"), "u_retry");
    assert.equal(items[0].getAttribute("data-pick-label"), "Khách Hàng Mới");
  });
});

describe("Kiểm tra an toàn tĩnh static/zalo/ai-autoreply.js", () => {
  it("không chứa console.log, không dùng API hậu Safari 15, không gán innerHTML =", () => {
    const src = fs.readFileSync(AI_AUTOREPLY_JS_PATH, "utf8");
    assert.ok(src.includes('"use strict"'));
    const forbidden = [
      "console.log",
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
      assert.equal(src.includes(tok), false, "Forbidden token found in ai-autoreply.js: " + tok);
    }
    assert.equal(/innerHTML\s*=/.test(src), false, "Must not assign innerHTML");
    assert.equal(/<script/i.test(src), false, "Must not embed inline script");
  });
});
