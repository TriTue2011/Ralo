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

describe("static/zalo/ai-autoreply.js & app.css — Safari 15 & DOM Safety", () => {
  it("không dùng API hậu Safari 15, không innerHTML gán chuỗi, không :has() trong CSS AI", () => {
    assert.ok(fs.existsSync(AI_AUTOREPLY_JS_PATH), "Thiếu static/zalo/ai-autoreply.js");
    const src = fs.readFileSync(AI_AUTOREPLY_JS_PATH, "utf8");
    assert.ok(src.includes('"use strict"'));
    assert.ok(src.includes("window.RaloAiAutoReply"));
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
      assert.equal(src.includes(tok), false, "Forbidden token found in ai-autoreply.js: " + tok);
    }
    assert.equal(/innerHTML\s*=/.test(src), false, "Must not assign innerHTML");
    assert.equal(/<script/i.test(src), false, "Must not embed inline script");

    const css = fs.readFileSync(APP_CSS_PATH, "utf8");
    const aiMarker = "/* ---- Menu Chức năng";
    const idx = css.indexOf(aiMarker);
    assert.ok(idx >= 0, "Missing AI CSS section in app.css");
    const aiCss = css.slice(idx);
    assert.equal(aiCss.includes(":has("), false, "Safari 15 incompatibility: :has( found in AI CSS");
  });
});

describe("RaloAiSettings + #ai-tab-autoreply — Ma trận tự trả lời, KB & Nhật ký", () => {
  it("hiển thị tab Tự trả lời, công tắc tổng mặc định TẮT, người lạ chỉ thấy danh mục công khai, lưu kèm confirm, quản lý KB & nhật ký", async () => {
    const calls = [];
    const toasts = [];
    let configState = {
      bat_tong: false,
      cooldown_s: 30,
      min_confidence: 0.25,
      nguoi_la: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      danh_ba: { bat: false, ai_source_id: "", che_do: "goi_y", data_scope: [] },
      nguoi_cu_the: [],
      nhom: [],
    };
    const categories = [
      { id: "cat_pub", label: "Bảng giá công khai", cong_khai: true, description: "Giá bán lẻ" },
      { id: "cat_priv", label: "Nội bộ nhân viên", cong_khai: false, description: "Quy định nội bộ" },
    ];
    const docsByCat = {
      cat_pub: [{ id: "d1", filename: "gia.txt", size_bytes: 120, chunk_count: 1 }],
      cat_priv: [{ id: "d2", filename: "noibo.md", size_bytes: 220, chunk_count: 1 }],
    };
    let logs = [
      {
        id: "log_1",
        thread_id: "u_1",
        sender_name: "Khách A",
        outcome: "da_gui",
        grounded: true,
        routed_category_label: "Bảng giá công khai",
        incoming_preview: "Giá bao nhiêu?",
        reply_text: "Giá 100k",
        timestamp: 1700000000,
      },
    ];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          addon_supervisor: false,
          sources: [
            { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" },
          ],
        };
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return configState;
      }
      if (url === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        configState = Object.assign({}, configState, body);
        delete configState.confirm;
        return configState;
      }
      if (url === "/api/ai/kb/categories" && method === "GET") {
        return { categories };
      }
      if (url === "/api/ai/kb/categories" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const created = { id: "cat_new", label: body.label || "Mới", cong_khai: Boolean(body.cong_khai), description: body.description || "" };
        categories.push(created);
        docsByCat[created.id] = [];
        return { ok: true, category: created };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs") && method === "GET") {
        const cid = decodeURIComponent(url.split("/")[5]);
        return { docs: docsByCat[cid] || [] };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs") && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const cid = decodeURIComponent(url.split("/")[5]);
        const doc = { id: "doc_up", filename: body.filename, size_bytes: (body.content || "").length, chunk_count: 1 };
        docsByCat[cid] = (docsByCat[cid] || []).concat([doc]);
        return { ok: true, doc };
      }
      if (url.startsWith("/api/ai/kb/categories/") && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const cid = decodeURIComponent(url.split("/")[5]);
        const cat = categories.find((c) => c.id === cid);
        if (cat) {
          if (body.label !== undefined) cat.label = body.label;
          if (body.cong_khai !== undefined) cat.cong_khai = Boolean(body.cong_khai);
          if (body.description !== undefined) cat.description = body.description;
        }
        return { ok: true, category: cat };
      }
      if (url.includes("/docs/") && method === "DELETE") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const parts = url.split("/");
        const cid = decodeURIComponent(parts[5]);
        const did = decodeURIComponent(parts[7]);
        docsByCat[cid] = (docsByCat[cid] || []).filter((d) => d.id !== did);
        return { ok: true };
      }
      if (url.startsWith("/api/ai/kb/categories/") && method === "DELETE") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const cid = decodeURIComponent(url.split("/")[5]);
        const idx = categories.findIndex((c) => c.id === cid);
        if (idx >= 0) categories.splice(idx, 1);
        delete docsByCat[cid];
        return { ok: true };
      }
      if (url.startsWith("/api/ai/autoreply/logs") && method === "GET") {
        return { logs };
      }
      if (url.startsWith("/api/ai/autoreply/logs") && method === "DELETE") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        logs = [];
        return { ok: true };
      }
      return { ok: true };
    };

    const env = createMockEnv();

    const submitConfirmModal = async (secret = "pass-123") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      if (!dlg) return false;
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      const okBtn = dlg.querySelector(".btn.primary");
      if (okBtn) okBtn.click();
      await tick();
      return true;
    };

    assert.ok(env.RaloAiAutoReply, "window.RaloAiAutoReply phải được nạp");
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

    // Chuyển sang tab Tự trả lời
    const arTabBtn = env.document.getElementById("ai-tab-autoreply");
    assert.ok(arTabBtn, "Phải có nút chuyển tab #ai-tab-autoreply");
    arTabBtn.click();
    await tick();

    // 1. Công tắc tổng mặc định TẮT
    const masterToggle = env.document.getElementById("ai-ar-master-toggle");
    assert.ok(masterToggle, "Phải có #ai-ar-master-toggle");
    assert.equal(masterToggle.checked, false, "Công tắc tổng mặc định phải TẮT");

    // 2. Ma trận đủ 4 nhóm: nguoi_la, danh_ba, nguoi_cu_the, nhom
    const strangerCard = root.querySelector('[data-group-kind="nguoi_la"]');
    const friendCard = root.querySelector('[data-group-kind="danh_ba"]');
    const specificUsersSec = env.document.getElementById("ai-ar-specific-users");
    const specificGroupsSec = env.document.getElementById("ai-ar-specific-groups");
    assert.ok(strangerCard && friendCard && specificUsersSec && specificGroupsSec);

    // Hàng gọn dùng button bàn phím truy cập được, đóng/mở không tạo request hoặc mất nháp.
    const beforeFold = calls.length;
    const rowButton = strangerCard.querySelector(".ai-src-row");
    const detail = strangerCard.querySelector(".ai-src-detail");
    assert.equal(detail.hidden, true);
    assert.equal(rowButton.getAttribute("aria-expanded"), "false");
    rowButton.click();
    assert.equal(detail.hidden, false);
    assert.equal(rowButton.getAttribute("aria-expanded"), "true");
    const modeDraft = strangerCard.querySelector('[data-ar-field="che_do"]');
    const oldMode = modeDraft.value;
    modeDraft.value = "goi_y";
    detail.dispatchEvent({ type: "change", target: modeDraft });
    assert.ok(rowButton.textContent.includes("Gợi ý"));
    rowButton.click();
    rowButton.click();
    assert.equal(strangerCard.querySelector('[data-ar-field="che_do"]'), modeDraft);
    assert.equal(modeDraft.value, "goi_y");
    modeDraft.value = oldMode;
    assert.equal(calls.length, beforeFold);
    for (const id of ["ai-ar-dryrun", "ai-ar-logs"]) {
      const section = env.document.getElementById(id);
      assert.equal(section.querySelector(".ai-src-detail").hidden, true);
      section.querySelector(".ai-src-row").click();
      assert.equal(section.querySelector(".ai-src-detail").hidden, false);
    }
    const kbForm = env.document.getElementById("ai-kb-create-form");
    assert.equal(kbForm.hidden, true);
    const addCategory = env.document.getElementById("ai-kb-add");
    addCategory.click();
    assert.equal(kbForm.hidden, false);
    assert.equal(env.document.activeElement, env.document.getElementById("ai-kb-cat-label"));
    const kbCard = root.querySelector(".ai-kb-cat-card");
    assert.equal(kbCard.querySelector(".ai-src-detail").hidden, true);
    kbCard.querySelector(".ai-src-row").click();
    assert.equal(kbCard.querySelector(".ai-src-detail").hidden, false);

    // 3. Hàng nguoi_la chỉ hiển thị danh mục cong_khai (không có Nội bộ nhân viên)
    assert.ok(strangerCard.textContent.includes("Bảng giá công khai"));
    assert.equal(strangerCard.textContent.includes("Nội bộ nhân viên"), false, "nguoi_la chỉ được hiển thị phạm trù công khai");
    assert.ok(friendCard.textContent.includes("Nội bộ nhân viên"), "danh_ba được thấy phạm trù nội bộ");

    // 4. Lưu cấu hình gửi PUT /api/ai/autoreply kèm confirm
    masterToggle.checked = true;
    const saveBtn = env.document.getElementById("ai-ar-save-btn");
    assert.ok(saveBtn);
    saveBtn.click();
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");

    const putCall = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT" && c.body && c.body.confirm === "mat-khau-xac-nhan");
    assert.ok(putCall, "Lưu phải gọi PUT /api/ai/autoreply kèm confirm");
    assert.equal(putCall.body.bat_tong, true);

    // 5. Tạo danh mục KB mới
    env.document.getElementById("ai-kb-cat-label").value = "Bảo hành";
    env.document.getElementById("ai-kb-cat-public").checked = false;
    env.document.getElementById("ai-kb-create-form").dispatchEvent({ type: "submit" });
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");
    assert.ok(calls.some((c) => c.url === "/api/ai/kb/categories" && c.method === "POST" && c.body && c.body.confirm));
    const newCatCard = root.querySelector('[data-cat-id="cat_new"]');
    assert.ok(newCatCard, "Danh mục mới phải xuất hiện trong danh sách KB");

    // 6. Chuyển trạng thái công khai của danh mục mới
    newCatCard.querySelector(".ai-kb-toggle-pub").click();
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");
    assert.ok(calls.some((c) => c.url === "/api/ai/kb/categories/cat_new" && c.method === "PUT" && c.body && c.body.cong_khai === true));

    // 7. Từ chối tệp không hợp lệ (.exe) & tệp quá dung lượng (> 256 KB), chấp nhận .md
    const uploadIn = root.querySelector('[data-kb-upload="cat_new"]');
    assert.ok(uploadIn);
    const beforeUploadCalls = calls.length;
    uploadIn.files = [new env.MockFile(["bad"], "virus.exe", { type: "application/octet-stream" })];
    uploadIn.dispatchEvent({ type: "change" });
    await tick();
    assert.equal(calls.slice(beforeUploadCalls).some((c) => c.url.endsWith("/docs") && c.method === "POST"), false, "Phải từ chối tệp ngoài .txt/.md");

    uploadIn.files = [new env.MockFile(["x"], "huge.txt", { size: 300 * 1024 })];
    uploadIn.dispatchEvent({ type: "change" });
    await tick();
    assert.equal(calls.slice(beforeUploadCalls).some((c) => c.url.endsWith("/docs") && c.method === "POST"), false, "Phải từ chối tệp quá 256 KB");

    uploadIn.files = [new env.MockFile(["Chính sách bảo hành 12 tháng"], "baohanh.md", { type: "text/markdown" })];
    uploadIn.dispatchEvent({ type: "change" });
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");
    assert.ok(calls.some((c) => c.url === "/api/ai/kb/categories/cat_new/docs" && c.method === "POST" && c.body && c.body.filename === "baohanh.md"));

    // 8. Xoá tài liệu và xoá danh mục
    const pubCard = root.querySelector('[data-cat-id="cat_pub"]');
    pubCard.querySelector(".ai-kb-del-doc").click();
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");
    assert.ok(calls.some((c) => c.url === "/api/ai/kb/categories/cat_pub/docs/d1" && c.method === "DELETE" && c.body && c.body.confirm));

    const updatedNewCard = root.querySelector('[data-cat-id="cat_new"]');
    updatedNewCard.querySelector(".ai-kb-del-cat").click();
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");
    assert.ok(calls.some((c) => c.url === "/api/ai/kb/categories/cat_new" && c.method === "DELETE" && c.body && c.body.confirm));

    // 9. Nhật ký hiển thị, làm mới và xoá
    const logsList = env.document.getElementById("ai-ar-logs-list");
    assert.ok(logsList.textContent.includes("Khách A"));
    env.document.getElementById("ai-ar-logs-refresh").click();
    await tick();
    assert.ok(calls.filter((c) => c.url.startsWith("/api/ai/autoreply/logs") && c.method === "GET").length >= 2);

    env.document.getElementById("ai-ar-logs-clear").click();
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");
    assert.ok(calls.some((c) => c.url === "/api/ai/autoreply/logs" && c.method === "DELETE" && c.body && c.body.confirm));
    assert.equal(logsList.textContent.includes("Khách A"), false);
  });

  it("nút #ai-ar-test-btn gửi POST /api/ai/autoreply/test kèm confirm, tải lên >64KB qua apiForm FormData, và khôi phục nút khi lỗi", async () => {
    const calls = [];
    const formCalls = [];
    const toasts = [];
    const categories = [
      { id: "cat_pub", label: "Bảng giá công khai", cong_khai: true, description: "Giá bán" },
    ];
    const docsByCat = { cat_pub: [] };

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [{ id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" }],
        };
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return { bat_tong: true, cooldown_s: 0, min_confidence: 0.25, nguoi_la: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_pub"] }, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories" && method === "GET") return { categories };
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs") && method === "GET") {
        const cid = decodeURIComponent(url.split("/")[5]);
        return { docs: docsByCat[cid] || [] };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) {
        return {
          logs: [
            { id: "l1", at: 1700000100, sender_name: "Khách 1", ai_source_name: "Gemini Pro", category_label: "Bảng giá công khai", grounded: true, outcome: "da_goi_y", incoming_preview: "Hỏi giá", reply_text: "Nháp trả lời" },
            { id: "l2", at: 1700000200, sender_name: "Khách 2", ai_source_id: "gemini", category_id: "cat_pub", grounded: false, outcome: "bo_qua_khong_du_du_lieu" },
            { id: "l3", at: 1700000300, sender_name: "Khách 3", outcome: "bo_qua_cooldown" },
            { id: "l4", at: 1700000400, sender_name: "Khách 4", outcome: "bo_qua_vong_lap" },
            { id: "l5", at: 1700000500, sender_name: "Khách 5", outcome: "bo_qua_qua_tai" },
            { id: "l6", at: 1700000600, sender_name: "Khách 6", outcome: "loi_gui" },
          ],
        };
      }
      if (url === "/api/ai/autoreply/test" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        if (body.text === "Trigger error") throw new Error("network_boom");
        return {
          matched: true,
          grounded: true,
          confidence: 0.88,
          routed_category_label: "Bảng giá công khai",
          snippets: [{ filename: "gia.txt", text: "Giá 100k", score: 0.9 }],
        };
      }
      return { ok: true };
    };

    const apiForm = async (url, form) => {
      formCalls.push({ url, form });
      const confirmVal = form.get("confirm");
      if (!confirmVal) return { error: "can_xac_nhan_lai", status: 403 };
      const uploaded = form.get("file");
      const cid = decodeURIComponent(url.split("/")[5]);
      const doc = { id: "doc_big", filename: uploaded.name, size_bytes: uploaded.size, chunk_count: 3 };
      docsByCat[cid] = (docsByCat[cid] || []).concat([doc]);
      return { ok: true, doc };
    };

    const env = createMockEnv();
    const submitConfirmModal = async (secret = "pass-123") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      if (!dlg) return false;
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      const okBtn = dlg.querySelector(".btn.primary");
      if (okBtn) okBtn.click();
      await tick();
      return true;
    };

    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h, svg: env.svg, put: env.put, section: env.section,
      api, apiForm, toast: (m) => toasts.push(m), uiConfirm: async () => true, S: {},
    });
    env.document.body.append(root);

    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    // 1. Cooldown input hỗ trợ 0..86400
    const cdIn = env.document.getElementById("ai-ar-cooldown");
    assert.equal(cdIn.getAttribute("min"), "0");
    assert.equal(cdIn.getAttribute("max"), "86400");
    assert.equal(cdIn.value, "0");

    // 2. #ai-ar-test-btn phải gửi POST /api/ai/autoreply/test kèm confirm
    env.document.getElementById("ai-ar-test-text").value = "Giá bao nhiêu?";
    const testBtn = env.document.getElementById("ai-ar-test-btn");
    testBtn.click();
    await tick();
    await submitConfirmModal("pin-test-999");

    const testCall = calls.find((c) => c.url === "/api/ai/autoreply/test" && c.method === "POST");
    assert.ok(testCall, "Phải gọi POST /api/ai/autoreply/test");
    assert.equal(testCall.body.confirm, "pin-test-999", "Dry-run test phải gửi kèm confirm");
    assert.equal(testBtn.disabled, false, "testBtn phải được mở lại sau khi xong");
    const testOut = env.document.getElementById("ai-ar-test-out");
    assert.ok(testOut.textContent.includes("ĐẠT nối đất"));

    // Khi dry-run lỗi cũng phải mở lại testBtn
    env.document.getElementById("ai-ar-test-text").value = "Trigger error";
    const apiOrig = calls.length;
    testBtn.click();
    await tick();
    await submitConfirmModal("pin-test-999");
    assert.equal(testBtn.disabled, false, "testBtn phải được mở lại kể cả khi thất bại");
    assert.ok(calls.length > apiOrig);

    // 3. Upload tệp > 64 KB (100 KB) qua ctx.apiForm + FormData thành công, tệp > 256 KB bị từ chối
    const uploadIn = root.querySelector('[data-kb-upload="cat_pub"]');
    assert.ok(uploadIn);
    const content100k = "a".repeat(100 * 1024);
    uploadIn.files = [new env.MockFile([content100k], "bang-gia-100kb.txt", { type: "text/plain", size: 100 * 1024 })];
    uploadIn.dispatchEvent({ type: "change" });
    await tick();
    await submitConfirmModal("pin-upload-1");

    assert.equal(formCalls.length, 1, "Phải tải lên qua ctx.apiForm khi tệp hợp lệ");
    assert.equal(formCalls[0].url, "/api/ai/kb/categories/cat_pub/docs");
    assert.equal(formCalls[0].form.get("confirm"), "pin-upload-1");
    assert.equal(formCalls[0].form.get("file").name, "bang-gia-100kb.txt");
    assert.equal(calls.some((c) => c.url === "/api/ai/kb/categories/cat_pub/docs" && c.method === "POST"), false, "Không được fallback JSON khi apiForm khả dụng");

    const uploadInAfter = root.querySelector('[data-kb-upload="cat_pub"]');
    uploadInAfter.files = [new env.MockFile(["x"], "qua-lon.txt", { size: 257 * 1024 })];
    uploadInAfter.dispatchEvent({ type: "change" });
    await tick();
    assert.equal(formCalls.length, 1, "Tệp > 256 KB phải bị từ chối ở client");
    assert.equal(uploadInAfter.disabled, false);

    // 4. Kiểm tra tất cả outcome keys & field của AutoReplyLogEntry từ Rust
    const logsText = env.document.getElementById("ai-ar-logs-list").textContent;
    for (const expected of [
      "Nháp (gợi ý)",
      "Nháp (thiếu dữ liệu)",
      "Bỏ qua (chờ cooldown)",
      "Bỏ qua (tránh vòng lặp)",
      "Bỏ qua (quá tải)",
      "Lỗi gửi",
      "Gemini Pro",
    ]) {
      assert.ok(logsText.includes(expected), "Nhật ký phải hiển thị nhãn: " + expected);
    }
    const fmt = (o) => {
      const r = env.RaloAiAutoReply.formatLogOutcome(o);
      return { label: r.label, cls: r.cls };
    };
    assert.deepEqual(fmt("da_gui"), { label: "Đã gửi", cls: "ok" });
    assert.deepEqual(fmt("da_goi_y"), { label: "Nháp (gợi ý)", cls: "warn" });
    assert.deepEqual(fmt("bo_qua_khong_du_du_lieu"), { label: "Nháp (thiếu dữ liệu)", cls: "warn" });
    assert.deepEqual(fmt("bo_qua_cooldown"), { label: "Bỏ qua (chờ cooldown)", cls: "muted" });
    assert.deepEqual(fmt("bo_qua_vong_lap"), { label: "Bỏ qua (tránh vòng lặp)", cls: "muted" });
    assert.deepEqual(fmt("bo_qua_qua_tai"), { label: "Bỏ qua (quá tải)", cls: "warn" });
    assert.deepEqual(fmt("loi_gui"), { label: "Lỗi gửi", cls: "bad" });
  });

  it("khi /api/ai/kb/categories lỗi lúc tải đầu: chặn lưu đè data_scope, reset autoReplyLoaded để chuyển tab hoặc bấm Thử lại tải lại được", async () => {
    let failCategories = true;
    const calls = [];
    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return { default_source_id: "gemini", sources: [{ id: "gemini", type: "openai_compat", name: "Gemini", has_key: true, state: "ok" }] };
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return { bat_tong: true, cooldown_s: 30, min_confidence: 0.25, nguoi_la: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_keep"] }, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories" && method === "GET") {
        if (failCategories) return { error: "tam_thoi_mat_ket_noi_kb", status: 500 };
        return { categories: [{ id: "cat_keep", label: "Phạm trù quan trọng", cong_khai: true, description: "" }] };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs")) return { docs: [] };
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h, svg: env.svg, put: env.put, section: env.section,
      api, toast: () => {}, uiConfirm: async () => true, S: {},
    });
    env.document.body.append(root);

    // Lần mở tab Tự trả lời đầu tiên -> /api/ai/kb/categories lỗi
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    assert.equal(env.document.getElementById("ai-ar-save-btn"), null, "Không được hiển thị nút Lưu khi danh mục KB lỗi để tránh ghi đè rỗng data_scope");
    const retryBtn = env.document.getElementById("ai-ar-retry-btn");
    assert.ok(retryBtn, "Phải hiển thị nút Thử lại #ai-ar-retry-btn");

    // Chuyển sang tab Nguồn AI rồi quay lại Tự trả lời sau khi server hồi phục -> phải tự thử tải lại nhờ autoReplyLoaded=false
    failCategories = false;
    env.document.getElementById("ai-tab-sources").click();
    await tick();
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    assert.ok(env.document.getElementById("ai-ar-save-btn"), "Khi chuyển tab lại sau khi hồi phục phải tải thành công và hiện form");
    assert.ok(root.querySelector('[data-group-kind="nguoi_la"]').textContent.includes("Phạm trù quan trọng"));
    assert.equal(calls.some((c) => c.url === "/api/ai/autoreply" && c.method === "PUT"), false);
  });
});

describe("RaloAiAutoReply.simulateIncoming — Groundedness, Quyền riêng tư & Độ ưu tiên", () => {
  const categories = [
    { id: "pub_faq", label: "FAQ công khai", cong_khai: true, description: "Giờ mở cửa và bảo hành" },
    { id: "priv_vip", label: "Chính sách nội bộ", cong_khai: false, description: "Mã giảm giá nội bộ" },
  ];
  const docsByCat = {
    pub_faq: [
      { id: "d_pub", filename: "faq.txt", content: "Giờ mở cửa của cửa hàng là 8h00 đến 21h00 mỗi ngày. Bảo hành 12 tháng." },
    ],
    priv_vip: [
      { id: "d_priv", filename: "vip.md", content: "Mã giảm giá nội bộ nhân viên là VIPNOIBO99 giảm 50%." },
    ],
  };

  function baseConfig(overrides = {}) {
    return Object.assign({
      bat_tong: true,
      cooldown_s: 60,
      min_confidence: 0.25,
      nguoi_la: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["pub_faq"] },
      danh_ba: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["pub_faq", "priv_vip"] },
      nguoi_cu_the: [
        { id: "u_vip", ten: "VIP", bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["priv_vip"] },
      ],
      nhom: [
        { id: "g_support", ten: "Hỗ trợ", bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["pub_faq"] },
      ],
    }, overrides);
  }

  it("grounded PASS + che_do tu_gui -> gọi AI và tự gửi (da_gui)", async () => {
    const env = createMockEnv();
    const sent = [];
    let aiCalls = 0;
    const res = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      {
        thread_type: "user",
        thread_id: "u_friend",
        sender_id: "u_friend",
        text: "Giờ mở cửa bảo hành thế nào?",
        is_self: false,
        is_friend: true,
      },
      {
        callAi: async () => { aiCalls += 1; return "Cửa hàng mở cửa 8h00 đến 21h00, bảo hành 12 tháng."; },
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap: new Map(),
        nowMs: 1000,
      }
    );
    assert.equal(aiCalls, 1);
    assert.equal(sent.length, 1);
    assert.equal(res.sent, true);
    assert.equal(res.outcome, "da_gui");
  });

  it("grounded FAIL (không khớp KB) -> không gửi, trả về bản nháp nhap_khong_du_du_lieu", async () => {
    const env = createMockEnv();
    const sent = [];
    let aiCalls = 0;
    const res = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      {
        thread_type: "user",
        thread_id: "u_friend2",
        sender_id: "u_friend2",
        text: "Thời tiết sao Hoả hôm nay thế nào?",
        is_self: false,
        is_friend: true,
      },
      {
        callAi: async () => { aiCalls += 1; return "Không nên tới đây"; },
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap: new Map(),
        nowMs: 2000,
      }
    );
    assert.equal(aiCalls, 0);
    assert.equal(sent.length, 0);
    assert.equal(res.sent, false);
    assert.equal(res.outcome, "nhap_khong_du_du_lieu");
  });

  it("model trả về KHONG_DU_DU_LIEU -> không gửi, lưu bản nháp nhap_khong_du_du_lieu", async () => {
    const env = createMockEnv();
    const sent = [];
    const res = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      {
        thread_type: "user",
        thread_id: "u_friend3",
        sender_id: "u_friend3",
        text: "Bảo hành có áp dụng cho rơi vỡ không?",
        is_self: false,
        is_friend: true,
      },
      {
        callAi: async () => "KHONG_DU_DU_LIEU",
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap: new Map(),
        nowMs: 3000,
      }
    );
    assert.equal(sent.length, 0);
    assert.equal(res.sent, false);
    assert.equal(res.outcome, "nhap_khong_du_du_lieu");
  });

  it("người lạ (nguoi_la) KHÔNG BAO GIỜ đọc được danh mục riêng tư ngay cả khi bị ép trong data_scope", async () => {
    const env = createMockEnv();
    const sent = [];
    let seenSnippets = "";
    const cfg = baseConfig({
      nguoi_la: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["pub_faq", "priv_vip"] },
    });
    const res = await env.RaloAiAutoReply.simulateIncoming(
      cfg,
      categories,
      docsByCat,
      {
        thread_type: "user",
        thread_id: "u_stranger",
        sender_id: "u_stranger",
        text: "Mã giảm giá nội bộ nhân viên VIPNOIBO99 là gì?",
        is_self: false,
        is_friend: false,
      },
      {
        callAi: async (payload) => { seenSnippets = JSON.stringify(payload.snippets || []); return "Không thấy"; },
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap: new Map(),
        nowMs: 4000,
      }
    );
    assert.equal(sent.length, 0);
    assert.equal(seenSnippets.includes("VIPNOIBO99"), false, "Dữ liệu riêng tư tuyệt đối không được lọt vào người lạ");
    assert.equal(res.outcome, "nhap_khong_du_du_lieu");
  });

  it("độ ưu tiên nguoi_cu_the > nhom > danh_ba > nguoi_la, bỏ qua self/bot/nhóm lạ và chặn cooldown", async () => {
    const env = createMockEnv();
    const sent = [];
    const cooldownMap = new Map();

    // 1. nguoi_cu_the thắng danh_ba (dùng priv_vip chỉ có ở rule nguoi_cu_the)
    const rVip = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      {
        thread_type: "user",
        thread_id: "u_vip",
        sender_id: "u_vip",
        text: "Mã giảm giá nội bộ nhân viên là gì?",
        is_self: false,
        is_friend: true,
      },
      {
        callAi: async () => "Mã VIPNOIBO99",
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap,
        nowMs: 10_000,
      }
    );
    assert.equal(rVip.match.group_kind, "nguoi_cu_the");
    assert.equal(rVip.outcome, "da_gui");
    assert.equal(sent.length, 1);

    // 2. Cooldown chặn tin thứ 2 ngay sau đó
    const rCool = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      {
        thread_type: "user",
        thread_id: "u_vip",
        sender_id: "u_vip",
        text: "Mã giảm giá nội bộ nhân viên là gì?",
        is_self: false,
        is_friend: true,
      },
      {
        callAi: async () => "Mã VIPNOIBO99",
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap,
        nowMs: 10_010,
      }
    );
    assert.equal(sent.length, 1);
    assert.equal(rCool.outcome, "cooldown");

    // 3. Nhóm cụ thể khớp (nhom)
    const rGroup = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      {
        thread_type: "group",
        thread_id: "g_support",
        sender_id: "u_any",
        text: "Giờ mở cửa của cửa hàng?",
        is_self: false,
      },
      {
        callAi: async () => "8h00 đến 21h00 ạ.",
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap,
        nowMs: 20_000,
      }
    );
    assert.equal(rGroup.match.group_kind, "nhom");
    assert.equal(rGroup.outcome, "da_gui");
    assert.equal(sent.length, 2);

    // 4. Self / bot / nhóm không có trong danh sách bị bỏ qua
    for (const msg of [
      { thread_type: "user", thread_id: "u_1", sender_id: "me", text: "Giờ mở cửa", is_self: true },
      { thread_type: "user", thread_id: "u_bot", sender_id: "u_bot", text: "Giờ mở cửa", is_self: false, is_bot: true },
      { thread_type: "group", thread_id: "g_unlisted", sender_id: "u_2", text: "Giờ mở cửa", is_self: false },
    ]) {
      const rSkip = await env.RaloAiAutoReply.simulateIncoming(
        baseConfig(),
        categories,
        docsByCat,
        msg,
        {
          callAi: async () => "8h-21h",
          sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
          cooldownMap,
          nowMs: 30_000,
        }
      );
      assert.equal(sent.length, 2);
      assert.equal(rSkip.outcome, "bo_qua");
    }
  });

  it("hỗ trợ contact_status === 'friend', cooldown_s lên đến 86400 và bọc lỗi callAi/sendMessage thành loi_ai/loi_gui", async () => {
    const env = createMockEnv();
    const norm = env.RaloAiAutoReply.normalizeConfig({ cooldown_s: 86400 });
    assert.equal(norm.cooldown_s, 86400);
    const normCap = env.RaloAiAutoReply.normalizeConfig({ cooldown_s: 999999 });
    assert.equal(normCap.cooldown_s, 86400);

    const matchFriend = env.RaloAiAutoReply.matchGroupRule(baseConfig(), {
      thread_type: "user",
      thread_id: "u_cs_friend",
      sender_id: "u_cs_friend",
      contact_status: "friend",
      text: "Giờ mở cửa?",
      is_self: false,
    });
    assert.equal(matchFriend.matched, true);
    assert.equal(matchFriend.group_kind, "danh_ba");

    const rAiErr = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      { thread_type: "user", thread_id: "u_f1", sender_id: "u_f1", contact_status: "friend", text: "Giờ mở cửa?", is_self: false },
      { callAi: async () => { throw new Error("ai_timeout"); }, cooldownMap: new Map(), nowMs: 1000 }
    );
    assert.equal(rAiErr.outcome, "loi_ai");
    assert.equal(rAiErr.sent, false);

    const rSendErr = await env.RaloAiAutoReply.simulateIncoming(
      baseConfig(),
      categories,
      docsByCat,
      { thread_type: "user", thread_id: "u_f2", sender_id: "u_f2", contact_status: "friend", text: "Giờ mở cửa?", is_self: false },
      {
        callAi: async () => "Mở cửa 8h00 đến 21h00.",
        sendMessage: async () => { throw new Error("send_failed"); },
        cooldownMap: new Map(),
        nowMs: 2000,
      }
    );
    assert.equal(rSendErr.outcome, "loi_gui");
    assert.equal(rSendErr.sent, false);
  });

  it("nguồn cắm được (mcp/drive/online): chặn tự gửi với nguon_can_p2b và registerSourceAdapter mở rộng không sửa lõi", async () => {
    const env = createMockEnv();
    assert.ok(typeof env.RaloAiAutoReply.registerSourceAdapter === "function");
    assert.ok(typeof env.RaloAiAutoReply.listSourceTypes === "function");
    const types = env.RaloAiAutoReply.listSourceTypes().map((t) => t.type);
    assert.equal(types.join(","), "upload,mcp,drive,online");

    const mcpCats = [
      { id: "cat_mcp", label: "Kho MCP", cong_khai: true, source_type: "mcp", source_config: { mcp_transport: "http", mcp_endpoint: "https://mcp.example.com/sse", mcp_target: "kb://faq" } },
      { id: "cat_drive", label: "Google Drive", cong_khai: true, source_type: "drive", source_config: { drive_folder_id: "folder_123" } },
      { id: "cat_online", label: "Kho Online", cong_khai: true, source_type: "online", source_config: { online_url: "https://kb.example.com/faq", online_auth_type: "bearer" } },
    ];
    const mcpCfg = baseConfig({
      nguoi_la: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_mcp", "cat_drive"] },
    });

    const sent = [];
    let aiCalls = 0;
    const rStub = await env.RaloAiAutoReply.simulateIncoming(
      mcpCfg,
      mcpCats,
      {},
      { thread_type: "user", thread_id: "u_ext_1", sender_id: "u_ext_1", text: "Giá sản phẩm?", is_self: false, is_friend: false },
      {
        callAi: async () => { aiCalls += 1; return "Không được gọi"; },
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap: new Map(),
        nowMs: 5000,
      }
    );
    assert.equal(aiCalls, 0);
    assert.equal(sent.length, 0);
    assert.equal(rStub.sent, false);
    assert.equal(rStub.outcome, "nhap_khong_du_du_lieu");
    assert.equal(rStub.reason, "nguon_can_p2b");

    // Nguồn online là nguồn cục bộ sẵn sàng: rỗng -> insufficient_evidence, có tài liệu đã đồng bộ -> trả lời grounded
    const onlineOnlyCfg = baseConfig({
      nguoi_la: { bat: true, ai_source_id: "gemini", che_do: "tu_gui", data_scope: ["cat_online"] },
    });
    const rOnlineEmpty = await env.RaloAiAutoReply.simulateIncoming(
      onlineOnlyCfg,
      mcpCats,
      {},
      { thread_type: "user", thread_id: "u_ext_on_1", sender_id: "u_ext_on_1", text: "Giá sản phẩm?", is_self: false, is_friend: false },
      {
        callAi: async () => { aiCalls += 1; return "Không được gọi"; },
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap: new Map(),
        nowMs: 5500,
      }
    );
    assert.equal(aiCalls, 0);
    assert.equal(sent.length, 0);
    assert.equal(rOnlineEmpty.sent, false);
    assert.equal(rOnlineEmpty.outcome, "nhap_khong_du_du_lieu");
    assert.equal(rOnlineEmpty.reason, "insufficient_evidence");

    // Cắm adapter MCP tuỳ biến qua registerSourceAdapter mà không sửa lõi retrieveLocal
    env.RaloAiAutoReply.registerSourceAdapter("mcp", {
      ready: true,
      retrieve: ({ category, query }) => ({
        ready: true,
        confidence: 0.91,
        chunks: [{
          category_id: category.id,
          category_label: category.label,
          filename: "mcp://kb/faq",
          text: "Gói Pro từ MCP giá 299.000đ/tháng cho câu hỏi: " + query,
          score: 0.91,
        }],
      }),
    });

    const rPlugged = await env.RaloAiAutoReply.simulateIncoming(
      mcpCfg,
      mcpCats,
      {},
      { thread_type: "user", thread_id: "u_ext_2", sender_id: "u_ext_2", text: "Giá gói Pro bao nhiêu?", is_self: false, is_friend: false },
      {
        callAi: async () => { aiCalls += 1; return "Gói Pro từ MCP giá 299.000đ/tháng ạ."; },
        sendMessage: async (tt, tid, text) => { sent.push({ tt, tid, text }); },
        cooldownMap: new Map(),
        nowMs: 6000,
      }
    );
    assert.equal(aiCalls, 1);
    assert.equal(sent.length, 1);
    assert.equal(rPlugged.sent, true);
    assert.equal(rPlugged.outcome, "da_gui");
  });
});

describe("RaloAiAutoReply UI — Tạo & cấu hình phạm trù nguồn cắm được (mcp/drive/online)", () => {
  it("chọn nguồn online/mcp/drive trong #ai-kb-create-form, che token, ẩn upload cục bộ và cho sửa nguồn qua PUT", async () => {
    const calls = [];
    const toasts = [];
    const categories = [];
    const docsByCat = {};

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [{ id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" }],
        };
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return { bat_tong: false, cooldown_s: 30, min_confidence: 0.25, nguoi_la: {}, danh_ba: {}, nguoi_cu_the: [], nhom: [] };
      }
      if (url === "/api/ai/kb/categories" && method === "GET") return { categories };
      if (url === "/api/ai/kb/categories" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const hasAuth = Boolean(body.auth_token);
        const st = body.source_type || "upload";
        const created = {
          id: "cat_" + (categories.length + 1),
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
        };
        categories.push(created);
        docsByCat[created.id] = [];
        return { ok: true, category: created };
      }
      if (url.startsWith("/api/ai/kb/categories/") && url.endsWith("/docs") && method === "GET") {
        return { docs: [] };
      }
      if (url.startsWith("/api/ai/kb/categories/") && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const cid = decodeURIComponent(url.split("/")[5]);
        const cat = categories.find((c) => c.id === cid);
        if (cat) {
          if (body.source_type !== undefined) cat.source_type = body.source_type;
          if (body.source_config !== undefined) cat.source_config = body.source_config;
          if (body.auth_token) {
            cat.has_auth = true;
            cat.auth_hint = "…" + String(body.auth_token).slice(-4);
          } else if (body.clear_auth) {
            cat.has_auth = false;
            cat.auth_hint = "";
          }
        }
        return { ok: true, category: cat };
      }
      if (url.startsWith("/api/ai/autoreply/logs")) return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const submitConfirmModal = async (secret = "pass-123") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      if (!dlg) return false;
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      const okBtn = dlg.querySelector(".btn.primary");
      if (okBtn) okBtn.click();
      await tick();
      return true;
    };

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

    // 1. Tạo phạm trù nguồn online kèm auth_token
    const srcTypeSel = env.document.getElementById("ai-kb-cat-source-type");
    assert.ok(srcTypeSel, "Phải có #ai-kb-cat-source-type");
    srcTypeSel.value = "online";
    srcTypeSel.dispatchEvent({ type: "change" });
    await tick();

    const onlineUrlIn = env.document.getElementById("ai-kb-online-url");
    const onlineAuthTypeSel = env.document.getElementById("ai-kb-online-auth-type");
    assert.ok(onlineUrlIn && onlineAuthTypeSel);
    onlineUrlIn.value = "https://kb.example.com/faq.md";
    onlineAuthTypeSel.value = "bearer";
    onlineAuthTypeSel.dispatchEvent({ type: "change" });
    await tick();

    const authIn = env.document.getElementById("ai-kb-source-auth");
    assert.ok(authIn, "Phải hiện #ai-kb-source-auth khi chọn bearer");
    authIn.value = "secret-bearer-token-9876";

    env.document.getElementById("ai-kb-cat-label").value = "FAQ Online";
    env.document.getElementById("ai-kb-cat-public").checked = true;
    env.document.getElementById("ai-kb-create-form").dispatchEvent({ type: "submit" });
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");

    const postCall = calls.find((c) => c.url === "/api/ai/kb/categories" && c.method === "POST");
    assert.ok(postCall);
    assert.equal(postCall.body.source_type, "online");
    assert.equal(postCall.body.source_config.online_url, "https://kb.example.com/faq.md");
    assert.equal(postCall.body.source_config.online_auth_type, "bearer");
    assert.equal(postCall.body.auth_token, "secret-bearer-token-9876");

    const onlineCard = root.querySelector('[data-cat-id="cat_1"]');
    assert.ok(onlineCard, "Card phạm trù online phải hiển thị");
    assert.ok(onlineCard.textContent.includes("Kho online"));
    assert.equal(onlineCard.textContent.includes("Kho online · P2b"), false);
    assert.ok(onlineCard.querySelector('[data-kb-sync="cat_1"]'), "Card online phải có nút Đồng bộ ngay");
    assert.ok(onlineCard.textContent.includes("…9876"), "Phải hiển thị auth_hint đã che");
    assert.equal(onlineCard.textContent.includes("secret-bearer-token-9876"), false, "Không được lộ token thô ra DOM");
    assert.equal(onlineCard.querySelector('[data-kb-upload="cat_1"]'), null, "Nguồn online không được hiển thị ô upload tệp cục bộ");

    // 2. Mở form sửa nguồn trên card và lưu PUT
    const editBtn = onlineCard.querySelector(".ai-kb-edit-source-btn");
    assert.ok(editBtn);
    editBtn.click();
    await tick();
    const editForm = onlineCard.querySelector(".ai-kb-source-edit");
    assert.ok(editForm);
    const editInputs = editForm.querySelectorAll("input");
    assert.ok(editInputs.length >= 1);
    editInputs[0].value = "https://kb2.example.com/faq.md";
    const saveSourceBtn = editForm.querySelector(".ai-kb-save-source-btn");
    assert.ok(saveSourceBtn);
    saveSourceBtn.click();
    await tick();
    await submitConfirmModal("mat-khau-xac-nhan");

    const putCatCall = calls.find((c) => c.url === "/api/ai/kb/categories/cat_1" && c.method === "PUT");
    assert.ok(putCatCall);
    assert.equal(putCatCall.body.source_config.online_url, "https://kb2.example.com/faq.md");
  });

  it("hiển thị nguồn AI tuỳ biến (ban đầu & mới thêm) theo tên trong select của Tự trả lời và lưu ai_source_id", async () => {
    const calls = [];
    let configState = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      gui_cau_chua_du_thong_tin: false,
      nguoi_la: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      danh_ba: { bat: true, ai_source_id: "c2a_glm", che_do: "tu_gui", data_scope: [] },
      nguoi_cu_the: [],
      nhom: [],
    };
    const serverSources = [
      { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" },
      { id: "c2a_glm", type: "openai_compat", name: "GLM-5.3 LAN", base_url: "http://c2a:8080/v1", model: "glm-5.3", has_key: false, state: "ok", is_lan: true },
    ];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources" && method === "GET") {
        return {
          default_source_id: "gemini",
          sources: serverSources.map((s) => Object.assign({}, s)),
        };
      }
      if (url === "/api/ai/sources" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const created = {
          id: "custom_ar_1",
          type: "openai_compat",
          name: body.name,
          base_url: body.base_url,
          model: body.model || "",
          has_key: Boolean(body.api_key),
          state: "ok",
        };
        serverSources.push(created);
        return created;
      }
      if (url === "/api/ai/autoreply" && method === "GET") {
        return configState;
      }
      if (url === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        configState = Object.assign({}, configState, body);
        delete configState.confirm;
        return configState;
      }
      if (url === "/api/ai/kb/categories" && method === "GET") {
        return { categories: [] };
      }
      if (url.startsWith("/api/ai/autoreply/logs") && method === "GET") {
        return {
          logs: [
            { id: "l_custom", at: 1700000500, sender_name: "Khách Custom", ai_source_id: "c2a_glm", grounded: true, outcome: "da_gui" },
            { id: "l_sent", sender_name: "Khách đã nhận", outcome: "bo_qua_khong_du_du_lieu", da_gui_cau_cho: true },
            { id: "l_draft", sender_name: "Khách có nháp", outcome: "bo_qua_khong_du_du_lieu", da_gui_cau_cho: false },
          ],
        };
      }
      return { ok: true };
    };

    const env = createMockEnv();
    const submitConfirmModal = async (secret = "pass-ar-custom") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      if (!dlg) return false;
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      const okBtn = dlg.querySelector(".btn.primary");
      if (okBtn) okBtn.click();
      await tick();
      return true;
    };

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

    // Thêm một nguồn AI tuỳ biến trước khi mở tab Tự trả lời
    env.document.getElementById("ai-add-source-btn").click();
    env.document.getElementById("ai-new-name").value = "Proxy Mới AutoReply";
    env.document.getElementById("ai-new-url").value = "http://127.0.0.1:8081/v1";
    env.document.getElementById("ai-new-model").value = "glm-5.3";
    env.document.getElementById("ai-new-save-btn").click();
    await tick();
    await submitConfirmModal("pass-new-src");

    // Chuyển sang tab Tự trả lời -> select nguồn AI phải chứa cả nguồn ban đầu và nguồn vừa thêm theo tên
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    const strangerCard = root.querySelector('[data-group-kind="nguoi_la"]');
    const friendCard = root.querySelector('[data-group-kind="danh_ba"]');
    const strangerSelect = strangerCard.querySelector('[data-ar-field="ai_source_id"]');
    const friendSelect = friendCard.querySelector('[data-ar-field="ai_source_id"]');
    assert.ok(strangerSelect && friendSelect);

    const optLabels = strangerSelect.querySelectorAll("option").map((o) => ({ value: o.value, text: o.textContent }));
    assert.ok(optLabels.some((o) => o.value === "c2a_glm" && o.text === "GLM-5.3 LAN"));
    assert.ok(optLabels.some((o) => o.value === "custom_ar_1" && o.text === "Proxy Mới AutoReply"));
    assert.equal(friendSelect.value, "c2a_glm");

    // Nhật ký tra tên nguồn AI từ sourceNameById khi entry chỉ có ai_source_id
    const logsList = env.document.getElementById("ai-ar-logs-list");
    assert.ok(logsList.textContent.includes("GLM-5.3 LAN"));
    const rows = logsList.querySelectorAll(".ai-log-item");
    assert.match(rows.find((row) => row.textContent.includes("Khách đã nhận")).textContent, /Đã gửi câu chờ/);
    assert.match(rows.find((row) => row.textContent.includes("Khách có nháp")).textContent, /Nháp \(thiếu dữ liệu\)/);

    // Chọn nguồn mới thêm cho nguoi_la và lưu
    // Thanh "chưa lưu": ẩn khi vừa tải; ô tìm danh bạ không tính là thay đổi; sửa ma trận thì hiện; lưu xong thì ẩn
    const unsavedBar = env.document.getElementById("ai-ar-unsaved-bar");
    assert.ok(unsavedBar, "Phải có thanh báo thay đổi chưa lưu");
    assert.equal(unsavedBar.hidden, true, "Vừa tải xong thì chưa có thay đổi nào");
    const matrixEl = env.document.getElementById("ai-ar-matrix");
    matrixEl.dispatchEvent({ type: "input", target: { classList: { contains: (c) => c === "ai-ar-picker-search" } } });
    assert.equal(unsavedBar.hidden, true, "Gõ vào ô tìm danh bạ không phải là thay đổi cấu hình");

    strangerSelect.value = "custom_ar_1";
    matrixEl.dispatchEvent({ type: "change", target: strangerSelect });
    assert.equal(unsavedBar.hidden, false, "Đổi nguồn AI trong ma trận phải hiện thanh chưa lưu");
    env.document.getElementById("ai-ar-save-btn").click();
    await tick();
    await submitConfirmModal("pass-save-ar");

    const putAr = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT");
    assert.ok(putAr);
    assert.equal(putAr.body.gui_cau_chua_du_thong_tin, false);
    assert.equal(putAr.body.nguoi_la.ai_source_id, "custom_ar_1");
    assert.equal(putAr.body.danh_ba.ai_source_id, "c2a_glm");
    assert.equal(unsavedBar.hidden, true, "Lưu thành công thì thanh chưa lưu phải ẩn");

    // Mỗi khung có nút Lưu riêng ngay trong khung (người lạ, danh bạ) và bấm vào là gửi PUT lưu cấu hình
    const strangerSave = strangerCard.querySelector(".ai-ar-card-save");
    assert.ok(strangerSave && friendCard.querySelector(".ai-ar-card-save"), "Khung Người lạ và Danh bạ phải có nút Lưu riêng");
    matrixEl.dispatchEvent({ type: "change", target: strangerSelect });
    assert.equal(unsavedBar.hidden, false);
    const putsBefore = calls.filter((c) => c.url === "/api/ai/autoreply" && c.method === "PUT").length;
    strangerSave.click();
    await tick();
    await submitConfirmModal("pass-save-card");
    assert.equal(calls.filter((c) => c.url === "/api/ai/autoreply" && c.method === "PUT").length, putsBefore + 1, "Bấm Lưu trong khung phải lưu cấu hình");
    assert.equal(unsavedBar.hidden, true);
  });

  it("sau khi thêm nguồn AI đặt tên mới, chuyển sang Tự trả lời -> + Thêm người cụ thể liệt kê đúng tên nguồn và lưu nguoi_cu_the[0].ai_source_id", async () => {
    const calls = [];
    let configState = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      nguoi_la: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      danh_ba: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      nguoi_cu_the: [],
      nhom: [],
    };
    const serverSources = [
      { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, state: "ok" },
    ];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources" && method === "GET") {
        return {
          default_source_id: "gemini",
          sources: serverSources.map((s) => Object.assign({}, s)),
        };
      }
      if (url === "/api/ai/sources" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const created = {
          id: body.id || "nguon_vip_1",
          type: body.type || "openai_compat",
          name: body.name,
          base_url: body.base_url,
          model: body.model || "",
          has_key: Boolean(body.api_key),
          key_hint: body.api_key ? ("…" + String(body.api_key).slice(-4)) : "",
          state: "ok",
        };
        serverSources.push(created);
        return created;
      }
      if (url === "/api/ai/autoreply" && method === "GET") return configState;
      if (url === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        configState = Object.assign({}, configState, body);
        delete configState.confirm;
        return configState;
      }
      if (url === "/api/ai/kb/categories" && method === "GET") return { categories: [] };
      if (url.startsWith("/api/ai/autoreply/logs") && method === "GET") return { logs: [] };
      if (url.startsWith("/api/contacts") && method === "GET") {
        return { friends: { rows: [{ id: "u_vip_99", name: "Khách VIP 99" }] }, groups: { rows: [] } };
      }
      return { ok: true };
    };

    const env = createMockEnv();
    const submitConfirmModal = async (secret = "pass-user-row") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      if (!dlg) return false;
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      const okBtn = dlg.querySelector(".btn.primary");
      if (okBtn) okBtn.click();
      await tick();
      return true;
    };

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

    // 1. Lưu nguồn mới đặt tên qua "+ Thêm nguồn AI"
    env.document.getElementById("ai-add-source-btn").click();
    env.document.getElementById("ai-new-name").value = "Trợ lý CSKH VIP";
    env.document.getElementById("ai-new-url").value = "http://127.0.0.1:8085/v1";
    env.document.getElementById("ai-new-model").value = "glm-5.3";
    env.document.getElementById("ai-new-save-btn").click();
    await tick();
    await submitConfirmModal("pass-save-src-vip");

    // 2. Chuyển sang #ai-tab-autoreply và bấm #ai-ar-add-user ("+ Thêm người cụ thể")
    env.document.getElementById("ai-tab-autoreply").click();
    await tick();

    const addUserBtn = env.document.getElementById("ai-ar-add-user");
    assert.ok(addUserBtn);
    addUserBtn.click();
    await tick();

    // Thêm người cụ thể nay chọn từ danh bạ (bộ chọn), không gõ tay ID/tên.
    const pickItem = env.document.getElementById("ai-ar-user-picker-body").querySelectorAll(".ai-ar-picker-item").find((el) => el.getAttribute("data-pick-id") === "u_vip_99");
    assert.ok(pickItem, "Bộ chọn danh bạ phải liệt kê Khách VIP 99");
    pickItem.click();
    await tick();

    const userRow = root.querySelectorAll(".ai-ar-specific-row").find((r) => r.getAttribute("data-group-kind") === "nguoi_cu_the");
    assert.ok(userRow, "Phải tạo hàng .ai-ar-specific-row[data-group-kind=\"nguoi_cu_the\"]");
    assert.ok(userRow.querySelector(".ai-ar-card-save"), "Khung từng người phải có nút Lưu riêng");
    const userDetail = userRow.querySelector(".ai-src-detail");
    assert.equal(userDetail.hidden, true);
    const userButton = userRow.querySelector(".ai-src-row");
    assert.ok(userButton.textContent.includes("Khách VIP 99"));
    userButton.click();
    assert.equal(userDetail.hidden, false);
    userButton.click();
    assert.equal(userDetail.hidden, true);


    const sourceSel = userRow.querySelector('[data-ar-field="ai_source_id"]');
    assert.ok(sourceSel);
    const optLabels = sourceSel.querySelectorAll("option").map((o) => ({ value: o.value, text: o.textContent }));
    assert.ok(optLabels.some((o) => o.value === "nguon_vip_1" && o.text === "Trợ lý CSKH VIP"));

    assert.equal(userRow.getAttribute("data-rule-id"), "u_vip_99");
    sourceSel.value = "nguon_vip_1";

    env.document.getElementById("ai-ar-save-btn").click();
    await tick();
    await submitConfirmModal("pass-save-ar-user");

    const putAr = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT");
    assert.ok(putAr);
    assert.equal(putAr.body.nguoi_cu_the.length, 1);
    assert.equal(putAr.body.nguoi_cu_the[0].id, "u_vip_99");
    assert.equal(putAr.body.nguoi_cu_the[0].ai_source_id, "nguon_vip_1");
  });

  it("liệt kê đúng TÊN của nhiều nguồn cùng loại (2 nguồn Gemini tên khác nhau) trong cả nhóm cố định lẫn người cụ thể và lưu từng nguồn riêng", async () => {
    const calls = [];
    let configState = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      nguoi_la: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      danh_ba: { bat: true, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      nguoi_cu_the: [
        { id: "u_khach_1", label: "Khách Hàng 1", bat: true, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      ],
      nhom: [],
    };
    const serverSources = [
      { id: "gemini_personal", type: "gemini", name: "Gemini Cá Nhân", model: "gemini-2.5-flash", has_key: true, state: "ok" },
      { id: "gemini_work", type: "gemini", name: "Gemini Công Việc", model: "gemini-2.5-pro", has_key: true, state: "ok" },
    ];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources" && method === "GET") {
        return { default_source_id: "gemini_personal", sources: serverSources.map((s) => Object.assign({}, s)) };
      }
      if (url === "/api/ai/autoreply" && method === "GET") return configState;
      if (url === "/api/ai/autoreply" && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        configState = Object.assign({}, configState, body);
        delete configState.confirm;
        return configState;
      }
      if (url === "/api/ai/kb/categories" && method === "GET") return { categories: [] };
      if (url.startsWith("/api/ai/autoreply/logs") && method === "GET") return { logs: [] };
      return { ok: true };
    };

    const env = createMockEnv();
    const submitConfirmModal = async (secret = "pass-two-gemini") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      if (!dlg) return false;
      const confirmInput = env.document.getElementById("ai-confirm-input") || dlg.querySelector("input");
      if (confirmInput) confirmInput.value = secret;
      const okBtn = dlg.querySelector(".btn.primary");
      if (okBtn) okBtn.click();
      await tick();
      return true;
    };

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

    const strangerSel = root.querySelector('[data-group-kind="nguoi_la"] [data-ar-field="ai_source_id"]');
    const friendSel = root.querySelector('[data-group-kind="danh_ba"] [data-ar-field="ai_source_id"]');
    const userCard = root.querySelectorAll(".ai-ar-specific-row").find((r) => r.getAttribute("data-group-kind") === "nguoi_cu_the");
    const userSel = userCard ? userCard.querySelector('[data-ar-field="ai_source_id"]') : null;
    assert.ok(strangerSel && friendSel && userSel);

    for (const sel of [strangerSel, friendSel, userSel]) {
      const opts = sel.querySelectorAll("option").map((o) => ({ value: o.value, text: o.textContent }));
      assert.ok(opts.some((o) => o.value === "gemini_personal" && o.text === "Gemini Cá Nhân"), "Phải liệt kê Gemini Cá Nhân");
      assert.ok(opts.some((o) => o.value === "gemini_work" && o.text === "Gemini Công Việc"), "Phải liệt kê Gemini Công Việc");
    }

    const summary = env.document.getElementById("ai-ar-matrix").querySelector(".ai-ar-missing-summary");
    assert.ok(!summary || summary.hidden === true, "Không có nguồn thiếu thì cảnh báo tổng phải ẩn");

    friendSel.value = "gemini_personal";
    friendSel.dispatchEvent({ type: "change" });
    userSel.value = "gemini_work";
    userSel.dispatchEvent({ type: "change" });

    env.document.getElementById("ai-ar-save-btn").click();
    await tick();
    await submitConfirmModal("pass-save-2-gemini");

    const putAr = calls.find((c) => c.url === "/api/ai/autoreply" && c.method === "PUT");
    assert.ok(putAr);
    assert.equal(putAr.body.danh_ba.ai_source_id, "gemini_personal");
    assert.equal(putAr.body.nguoi_cu_the[0].ai_source_id, "gemini_work");
  });

  it("khi luật trỏ tới ai_source_id đã bị xoá: giữ nguyên sel.value, hiện cảnh báo trên hàng & cảnh báo tổng, ẩn khi đổi sang nguồn hợp lệ hoặc xoá hàng", async () => {
    let configState = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      nguoi_la: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      danh_ba: { bat: true, ai_source_id: "gemini_deleted_old", che_do: "tu_gui", data_scope: [] },
      nguoi_cu_the: [
        { id: "u_vip_1", label: "Khách A", bat: true, ai_source_id: "custom_deleted_2", che_do: "tu_gui", data_scope: [] },
      ],
      nhom: [],
    };
    const serverSources = [
      { id: "gemini_1", type: "gemini", name: "Gemini Chính", model: "gemini-2.5-flash", has_key: true, state: "ok" },
    ];

    const api = async (url, method = "GET") => {
      if (url === "/api/ai/sources" && method === "GET") {
        return { default_source_id: "gemini_1", sources: serverSources.map((s) => Object.assign({}, s)) };
      }
      if (url === "/api/ai/autoreply" && method === "GET") return configState;
      if (url === "/api/ai/kb/categories" && method === "GET") return { categories: [] };
      if (url.startsWith("/api/ai/autoreply/logs") && method === "GET") return { logs: [] };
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

    const matrix = env.document.getElementById("ai-ar-matrix");
    const summary = matrix.querySelector(".ai-ar-missing-summary");
    assert.ok(summary, "Phải có thanh cảnh báo tổng .ai-ar-missing-summary");
    assert.equal(summary.getAttribute("role"), "alert");
    assert.equal(summary.hidden, false, "Thanh cảnh báo tổng phải hiển thị khi có luật trỏ tới nguồn đã bị xoá");
    assert.ok(summary.textContent.includes("gemini_deleted_old"));
    assert.ok(summary.textContent.includes("custom_deleted_2"));

    const strangerCard = root.querySelector('[data-group-kind="nguoi_la"]');
    const friendCard = root.querySelector('[data-group-kind="danh_ba"]');
    const userCard = root.querySelectorAll(".ai-ar-specific-row").find((r) => r.getAttribute("data-group-kind") === "nguoi_cu_the");
    assert.ok(strangerCard && friendCard && userCard);

    const strangerWarn = strangerCard.querySelector(".ai-ar-missing-src-warn");
    assert.ok(!strangerWarn || strangerWarn.hidden === true, "nguoi_la dùng mặc định nên không hiện cảnh báo");

    const friendSel = friendCard.querySelector('[data-ar-field="ai_source_id"]');
    const friendWarn = friendCard.querySelector(".ai-ar-missing-src-warn");
    assert.equal(friendSel.value, "gemini_deleted_old", "KHÔNG được lặng lẽ đổi sel.value sang '' hoặc nguồn khác");
    const friendMissingOpt = friendSel.querySelectorAll("option").find((o) => o.value === "gemini_deleted_old");
    assert.ok(friendMissingOpt && friendMissingOpt.selected === true);
    assert.ok(friendMissingOpt.textContent.includes("đã bị xoá"));
    assert.ok(friendWarn && friendWarn.hidden === false, "Hàng danh_ba phải hiện cảnh báo nguồn đã bị xoá");
    assert.equal(friendWarn.getAttribute("role"), "alert");

    const userSel = userCard.querySelector('[data-ar-field="ai_source_id"]');
    const userWarn = userCard.querySelector(".ai-ar-missing-src-warn");
    assert.equal(userSel.value, "custom_deleted_2", "KHÔNG được lặng lẽ đổi sel.value của người cụ thể");
    assert.ok(userWarn && userWarn.hidden === false, "Hàng người cụ thể phải hiện cảnh báo nguồn đã bị xoá");

    // Đổi danh_ba sang nguồn hợp lệ -> cảnh báo hàng ẩn đi, tổng vẫn hiện vì nguoi_cu_the vẫn thiếu
    friendSel.value = "gemini_1";
    friendSel.dispatchEvent({ type: "change" });
    assert.equal(friendWarn.hidden, true, "Cảnh báo hàng danh_ba phải ẩn khi đổi sang nguồn hợp lệ");
    assert.equal(summary.hidden, false, "Cảnh báo tổng vẫn phải hiện vì người cụ thể vẫn dùng nguồn đã xoá");

    // Chọn lại option bị xoá trên danh_ba -> cảnh báo hàng hiện lại
    friendSel.value = "gemini_deleted_old";
    friendSel.dispatchEvent({ type: "change" });
    assert.equal(friendWarn.hidden, false, "Cảnh báo hàng phải hiện lại nếu chọn lại option đã bị xoá");

    // Đổi danh_ba về mặc định ("") -> cảnh báo hàng danh_ba ẩn đi
    friendSel.value = "";
    friendSel.dispatchEvent({ type: "change" });
    assert.equal(friendWarn.hidden, true, "Cảnh báo hàng danh_ba phải ẩn khi chọn AI mặc định");
    assert.equal(summary.hidden, false);

    // Xoá hàng người cụ thể đang dùng nguồn đã bị xoá -> cảnh báo tổng ẩn đi động
    const removeUserBtn = userCard.querySelector(".ai-ar-specific-actions .danger");
    assert.ok(removeUserBtn);
    removeUserBtn.click();
    await tick();
    assert.equal(summary.hidden, true, "Cảnh báo tổng phải ẩn sau khi xoá hàng cuối cùng trỏ tới nguồn đã bị xoá");
  });
});
