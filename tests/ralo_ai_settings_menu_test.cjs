"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const AI_SETTINGS_JS_PATH = path.join(__dirname, "..", "static", "zalo", "ai-settings.js");
const AI_AUTOREPLY_JS_PATH = path.join(__dirname, "..", "static", "zalo", "ai-autoreply.js");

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
      focus() { document.activeElement = el; },
      click() {
        return this.dispatchEvent({ type: "click", target: this });
      },
      getBoundingClientRect() {
        return { left: 8, right: 64, top: 90, bottom: 130, width: 56, height: 40 };
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        if (k === "id") {
          this.id = s;
          elements.set(s, this);
        } else if (k === "class") {
          this.className = s;
        } else if (k === "value") {
          this.value = s;
        } else if (k === "type") {
          this.type = s;
        } else if (k === "placeholder") {
          this.placeholder = s;
        } else if (k === "href") {
          this.href = s;
        } else if (k === "target") {
          this.target = s;
        } else if (k === "rel") {
          this.rel = s;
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
    _listenerCount(t) { return (docListeners.get(t) || []).length; },
  };

  const windowObj = {
    document,
    innerWidth: 1280,
    innerHeight: 800,
    prompt() { throw new Error("window.prompt must NOT be called"); },
    confirm() { throw new Error("window.confirm must NOT be called"); },
  };

  const ctx = vm.createContext({
    window: windowObj,
    document,
    console,
    setTimeout,
    clearTimeout,
    encodeURIComponent,
  });

  const code = fs.readFileSync(AI_SETTINGS_JS_PATH, "utf8");
  vm.runInContext(code, ctx, { filename: AI_SETTINGS_JS_PATH });
  if (opts.loadAutoReply) {
    const arCode = fs.readFileSync(AI_AUTOREPLY_JS_PATH, "utf8");
    vm.runInContext(arCode, ctx, { filename: AI_AUTOREPLY_JS_PATH });
  }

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
    RaloAiAutoReply: windowObj.RaloAiAutoReply || null,
    document,
    window: windowObj,
    h,
    svg,
    put,
    section,
  };
}

describe("static/zalo/ai-settings.js — Safari 15 & Security", () => {
  it("không dùng API hậu Safari 15, không innerHTML gán chuỗi, không script inline", () => {
    const src = fs.readFileSync(AI_SETTINGS_JS_PATH, "utf8");
    assert.ok(src.includes('"use strict"'));
    assert.ok(src.includes("window.RaloAiSettings"));
    const forbidden = [
      "Object.hasOwn",
      ".at(",
      ".findLast(",
      ".toSorted(",
      "structuredClone",
      "AbortSignal.timeout",
      ".showModal(",
      "window.prompt",
    ];
    for (const tok of forbidden) {
      assert.equal(src.includes(tok), false, "Forbidden token found: " + tok);
    }
    assert.equal(/innerHTML\s*=/.test(src), false, "Must not assign innerHTML");
    assert.equal(/<script/i.test(src), false, "Must not embed inline script");
  });
});

describe("RaloAiSettings.renderAiSettings", () => {
  it("dựng danh sách nguồn AI thu gọn, trạng thái, LAN/Internet, tải model và kiểm tra kết nối", async () => {
    const env = createMockEnv();
    const calls = [];
    const toasts = [];
    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          addon_supervisor: false,
          sources: [
            { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, key_hint: "…ab12", state: "ok", is_lan: false },
            { id: "openai", type: "openai_compat", name: "OpenAI GPT", base_url: "https://api.openai.com/v1", model: "gpt-4o-mini", has_key: true, key_hint: "…cd34", state: "paused", is_lan: false },
            { id: "custom", type: "openai_compat", name: "Máy chủ riêng / Proxy", base_url: "", model: "", has_key: false },
            { id: "ollama", type: "openai_compat", name: "Ollama Local", base_url: "http://127.0.0.1:11434/v1", model: "qwen2.5:7b", has_key: false, state: "ok", is_lan: true },
            { id: "home_assistant", type: "home_assistant", name: "Home Assistant AI", base_url: "", model: "", has_key: false },
          ],
        };
      }
      if (url === "/api/ai/models") {
        return { models: ["gemini-2.5-flash", "gemini-2.5-pro"] };
      }
      if (url === "/api/ai/test") {
        if (body && body.source_id === "openai") {
          return { ok: false, step: "auth", error_code: "invalid_api_key", http_status: 401, latency_ms: 88 };
        }
        return { ok: true, step: "chat", latency_ms: 142, http_status: 200, models: ["gemini-2.5-flash", "gemini-2.5-pro"] };
      }
      if (url === "/api/ai/default") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        return { ok: true, default_source_id: body.source_id };
      }
      return { ok: true };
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

    // Preset chưa cấu hình (custom, home_assistant) KHÔNG hiện thành dòng
    const rowCards = root.querySelectorAll(".ai-src-row-card");
    assert.equal(rowCards.length, 3);
    assert.deepEqual(
      rowCards.map((c) => c.getAttribute("data-source-id")),
      ["gemini", "openai", "ollama"]
    );
    assert.equal(env.document.getElementById("ai-src-custom"), null);
    assert.equal(env.document.getElementById("ai-src-home_assistant"), null);

    const geminiCard = rowCards[0];
    const openaiCard = rowCards[1];
    const ollamaCard = rowCards[2];
    assert.ok(geminiCard.querySelector(".ai-dot.ok"));
    assert.ok(openaiCard.querySelector(".ai-dot.paused"));
    assert.ok(geminiCard.textContent.includes("Ngoài Internet"));
    assert.ok(ollamaCard.textContent.includes("Trong LAN"));
    assert.equal(geminiCard.querySelector(".ai-src-detail").hidden, true);
    assert.equal(openaiCard.querySelector(".ai-src-detail").hidden, true);

    // Bấm dòng Gemini -> mở chi tiết để tải model
    geminiCard.querySelector(".ai-src-row").click();
    assert.equal(geminiCard.querySelector(".ai-src-detail").hidden, false);

    const selectEl = env.document.getElementById("ai-src-model-select-gemini");
    const inputEl = env.document.getElementById("ai-src-model-gemini");
    const loadBtn = geminiCard.querySelector(".ai-load-models-btn");
    assert.ok(selectEl && inputEl && loadBtn);
    assert.equal(inputEl.value, "gemini-2.5-flash");

    loadBtn.click();
    await new Promise((r) => setTimeout(r, 0));
    const modelCall = calls.find((c) => c.url === "/api/ai/models");
    assert.ok(modelCall);
    assert.equal(modelCall.method, "POST");
    assert.ok(selectEl.querySelectorAll("option").some((o) => o.value === "gemini-2.5-pro"));

    const testResult = env.document.getElementById("ai-test-result");
    assert.equal(testResult.hidden, true);
    env.document.getElementById("ai-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(testResult.hidden, false);
    assert.ok(testResult.textContent.includes("142 ms"));
    assert.ok(testResult.textContent.includes("2 model"));

    // Bấm dòng OpenAI -> dòng Gemini đóng lại, OpenAI mở ra -> Đặt mặc định kèm confirm
    openaiCard.querySelector(".ai-src-row").click();
    assert.equal(geminiCard.querySelector(".ai-src-detail").hidden, true);
    assert.equal(openaiCard.querySelector(".ai-src-detail").hidden, false);
    openaiCard.querySelector(".ai-set-default-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const defDlg = env.document.querySelector(".fwd-dlg");
    assert.ok(defDlg);
    env.document.getElementById("ai-confirm-input").value = "pass-123";
    defDlg.querySelector(".btn.primary").click();
    await new Promise((r) => setTimeout(r, 0));
    const defCall = calls.find((c) => c.url === "/api/ai/default" && c.body && c.body.confirm === "pass-123");
    assert.ok(defCall);
    assert.equal(defCall.body.source_id, "openai");

    // Kiểm tra kết nối lỗi trên OpenAI -> hiện bước lỗi, mã lỗi, latency_ms & chấm lỗi
    env.document.getElementById("ai-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    assert.ok(testResult.textContent.includes("auth"));
    assert.ok(testResult.textContent.includes("invalid_api_key"));
    assert.ok(testResult.textContent.includes("88 ms"));
    assert.ok(openaiCard.querySelector(".ai-dot.err"));

    // Mở "+ Thêm nguồn AI" -> Bước 1 chọn Home Assistant -> hiện ô #ai-new-agent
    env.document.getElementById("ai-add-source-btn").click();
    const haTplBtn = root.querySelector('[data-template-id="home_assistant"]');
    assert.ok(haTplBtn);
    haTplBtn.click();
    assert.ok(env.document.getElementById("ai-new-agent"));
    assert.equal(env.document.getElementById("ai-new-agent").parentNode.hidden, false);
  });

  it("che API key, nút mắt đổi type password↔text, không rò rỉ secret, gửi PUT kèm confirm và clear_key", async () => {
    const env = createMockEnv();
    const calls = [];
    const toasts = [];
    let renderCount = 0;

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          sources: [
            { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, key_hint: "…abcd", state: "ok", is_lan: false },
            { id: "custom", type: "openai_compat", name: "Máy chủ riêng / Proxy", base_url: "http://c2a:8080/v1", model: "", has_key: false, state: "", is_lan: true },
          ],
        };
      }
      if (url === "/api/ai/sources/custom" && method === "PUT") {
        return { id: "custom", type: "openai_compat", name: "Máy chủ riêng / Proxy", base_url: body.base_url, model: body.model, has_key: true, key_hint: "…xyz9", state: "ok", is_lan: true };
      }
      if (url === "/api/ai/sources/gemini" && method === "PUT") {
        return { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", has_key: false, key_hint: "", state: "" };
      }
      return { ok: true };
    };

    const root = await env.RaloAiSettings.renderAiSettings({
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: (m) => toasts.push(m),
      uiConfirm: async () => true,
      renderSettings: () => { renderCount++; },
      S: {},
    });
    env.document.body.append(root);

    const gemCard = env.document.getElementById("ai-src-gemini");
    gemCard.querySelector(".ai-src-row").click();

    const gemKeyIn = env.document.getElementById("ai-src-key-gemini");
    assert.equal(gemKeyIn.type, "password");
    assert.equal(gemKeyIn.value, "");
    assert.ok(gemKeyIn.placeholder.includes("…abcd"));

    const eyeBtn = gemCard.querySelector(".ai-eye-btn");
    assert.equal(eyeBtn.getAttribute("aria-label"), "Hiện hoặc ẩn khoá");
    eyeBtn.click();
    assert.equal(gemKeyIn.type, "text");
    eyeBtn.click();
    assert.equal(gemKeyIn.type, "password");

    const extLink = gemCard.querySelector("a");
    assert.equal(extLink.target, "_blank");
    assert.equal(extLink.rel, "noopener noreferrer");

    // Nguồn chưa có key thì không hiện nút Xoá khoá; nguồn có key thì hiện nút Xoá khoá
    const customCard = env.document.getElementById("ai-src-custom");
    assert.equal(customCard.querySelector(".ai-clear-key-btn"), null);
    assert.ok(gemCard.querySelector(".ai-clear-key-btn"));

    // Mở custom, nhập thông tin và bấm Lưu -> mở modal confirm .fwd-dlg
    customCard.querySelector(".ai-src-row").click();
    env.document.getElementById("ai-src-url-custom").value = "http://c2a:8080/v1";
    env.document.getElementById("ai-src-model-custom").value = "glm-5.3";
    env.document.getElementById("ai-src-key-custom").value = "sk-custom-secret-xyz9";
    customCard.querySelector(".ai-eye-btn").click();
    assert.equal(env.document.getElementById("ai-src-key-custom").type, "text");
    customCard.querySelector(".ai-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));

    const dlg = env.document.querySelector(".fwd-dlg");
    assert.ok(dlg, "Confirm dialog .fwd-dlg must open");
    const confirmIn = env.document.getElementById("ai-confirm-input");
    assert.equal(confirmIn.type, "password");
    confirmIn.value = "my-app-pass";
    dlg.querySelector(".btn.primary").click();
    await new Promise((r) => setTimeout(r, 0));

    const putCustom = calls.find((c) => c.url === "/api/ai/sources/custom" && c.method === "PUT");
    assert.ok(putCustom);
    assert.equal(putCustom.body.base_url, "http://c2a:8080/v1");
    assert.equal(putCustom.body.model, "glm-5.3");
    assert.equal(putCustom.body.api_key, "sk-custom-secret-xyz9");
    assert.equal(putCustom.body.confirm, "my-app-pass");
    // Input key phải được xoá trắng và đặt lại type password sau khi lưu
    assert.equal(env.document.getElementById("ai-src-key-custom").value, "");
    assert.equal(env.document.getElementById("ai-src-key-custom").type, "password");
    assert.equal(renderCount, 1);

    // Mở lại Gemini và xoá khoá
    const gemCardAfter = env.document.getElementById("ai-src-gemini");
    gemCardAfter.querySelector(".ai-src-row").click();
    gemCardAfter.querySelector(".ai-clear-key-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const dlg2 = env.document.querySelector(".fwd-dlg");
    assert.ok(dlg2);
    env.document.getElementById("ai-confirm-input").value = "my-app-pass";
    dlg2.querySelector(".btn.primary").click();
    await new Promise((r) => setTimeout(r, 0));

    const putClear = calls.find((c) => c.url === "/api/ai/sources/gemini" && c.method === "PUT");
    assert.ok(putClear);
    assert.equal(putClear.body.clear_key, true);
    assert.equal(putClear.body.confirm, "my-app-pass");
  });

  it("hỗ trợ luồng need_ai_pin gọi POST /api/ai/pin, chế độ addon_supervisor và giữ agent_id khi API trả type:\"ha\"", async () => {
    const env = createMockEnv();
    const calls = [];
    const toasts = [];
    let savedHa = null;

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources" && method === "GET") {
        return {
          addon_supervisor: true,
          confirm_mode: "need_ai_pin",
          sources: savedHa ? [savedHa] : [],
        };
      }
      if (url === "/api/ai/pin" && method === "POST") {
        return { ok: true };
      }
      if (url === "/api/ai/sources" && method === "POST") {
        savedHa = {
          id: "home_assistant",
          type: "ha",
          name: body.name || "Home Assistant AI",
          base_url: "http://supervisor/core",
          model: "",
          agent_id: body.agent_id,
          has_key: true,
          key_hint: "",
          state: "ready",
          is_default: true,
          is_lan: true,
          uses_supervisor: true,
        };
        return savedHa;
      }
      if (url === "/api/ai/sources/home_assistant" && method === "PUT") {
        savedHa = Object.assign({}, savedHa, { agent_id: body.agent_id });
        return savedHa;
      }
      return { ok: true };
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

    assert.equal(root.querySelectorAll(".ai-src-row-card").length, 0);
    assert.ok(root.querySelector(".ai-src-empty"));

    // Thêm nguồn Home Assistant qua luồng 2 bước
    env.document.getElementById("ai-add-source-btn").click();
    root.querySelector('[data-template-id="home_assistant"]').click();

    const addForm = env.document.getElementById("ai-add-source-form");
    assert.ok(addForm.textContent.includes("Add-on dùng token Supervisor, không cần nhập khoá"));
    assert.equal(env.document.getElementById("ai-new-url-adv").hidden, true);
    assert.equal(root.querySelector(".ai-new-url-direct").hidden, true);

    const newAgentIn = env.document.getElementById("ai-new-agent");
    newAgentIn.value = "conversation.home_assistant";
    env.document.getElementById("ai-new-save-btn").click();
    assert.ok(toasts.some((t) => t.includes("conversation.home_assistant")));
    assert.equal(calls.some((c) => c.method === "POST" && c.url === "/api/ai/sources"), false);

    newAgentIn.value = "conversation.claude_ha";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));

    const dlg = env.document.querySelector(".fwd-dlg");
    assert.ok(dlg);
    const pin1 = env.document.getElementById("ai-pin-1");
    const pin2 = env.document.getElementById("ai-pin-2");
    assert.ok(pin1 && pin2);
    // PIN lệch không gọi /api/ai/pin
    pin1.value = "123456";
    pin2.value = "654321";
    dlg.querySelector(".btn.primary").click();
    assert.equal(calls.some((c) => c.url === "/api/ai/pin"), false);
    assert.ok(dlg.querySelector(".report-err").textContent.length > 0);
    // PIN khớp -> gọi POST /api/ai/pin rồi POST /api/ai/sources
    pin1.value = "123456";
    pin2.value = "123456";
    dlg.querySelector(".btn.primary").click();
    await new Promise((r) => setTimeout(r, 0));

    const pinCall = calls.find((c) => c.url === "/api/ai/pin" && c.method === "POST");
    assert.ok(pinCall);
    assert.equal(pinCall.body.pin, "123456");

    const haPost = calls.find((c) => c.url === "/api/ai/sources" && c.method === "POST");
    assert.ok(haPost);
    assert.equal(haPost.body.type, "home_assistant");
    assert.equal(haPost.body.agent_id, "conversation.claude_ha");
    assert.equal(haPost.body.confirm, "123456");

    // Tải lại trang với dữ liệu API Rust thật (type: "ha")
    const env2 = createMockEnv();
    const calls2 = [];
    const api2 = async (url, method = "GET", body) => {
      calls2.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default: "home_assistant",
          default_source_id: "home_assistant",
          addon_supervisor: true,
          confirm_mode: "pin",
          sources: [savedHa],
        };
      }
      if (url === "/api/ai/test" && method === "POST") {
        return { ok: true, step: "chat", latency_ms: 64, http_status: 200 };
      }
      if (url === "/api/ai/sources/home_assistant" && method === "PUT") {
        savedHa = Object.assign({}, savedHa, { agent_id: body.agent_id });
        return savedHa;
      }
      return { ok: true };
    };

    const root2 = await env2.RaloAiSettings.renderAiSettings({
      h: env2.h,
      svg: env2.svg,
      put: env2.put,
      section: env2.section,
      api: api2,
      toast: () => {},
      uiConfirm: async () => true,
      S: {},
    });
    env2.document.body.append(root2);

    const haCard2 = env2.document.getElementById("ai-src-home_assistant");
    assert.ok(haCard2);
    haCard2.querySelector(".ai-src-row").click();
    assert.ok(haCard2.textContent.includes("Add-on dùng token Supervisor, không cần nhập khoá"));
    assert.equal(env2.document.getElementById("ai-src-url-home_assistant"), null);
    assert.equal(env2.document.getElementById("ai-src-key-home_assistant"), null);

    const haAgentIn2 = env2.document.getElementById("ai-src-agent-home_assistant");
    assert.ok(haAgentIn2, "Reloaded HA source must render #ai-src-agent-home_assistant");
    assert.equal(haAgentIn2.value, "conversation.claude_ha");
    assert.equal(env2.document.getElementById("ai-src-model-select-home_assistant"), null);
    assert.equal(env2.document.getElementById("ai-src-model-home_assistant"), null);

    haAgentIn2.value = "conversation.gemini_ha";
    env2.document.getElementById("ai-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const haTest = calls2.find((c) => c.url === "/api/ai/test" && c.method === "POST");
    assert.ok(haTest);
    assert.equal(haTest.body.agent_id, "conversation.gemini_ha");

    haCard2.querySelector(".ai-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const dlgReload = env2.document.querySelector(".fwd-dlg");
    assert.ok(dlgReload);
    env2.document.getElementById("ai-confirm-input").value = "123456";
    dlgReload.querySelector(".btn.primary").click();
    await new Promise((r) => setTimeout(r, 0));

    const haPutReload = calls2.find((c) => c.url === "/api/ai/sources/home_assistant" && c.method === "PUT");
    assert.ok(haPutReload);
    assert.equal(haPutReload.body.agent_id, "conversation.gemini_ha");
    assert.equal(haPutReload.body.confirm, "123456");
  });

  it("cập nhật ô URL từ resolved_base_url qua tải model/thử kết nối -> lưu -> gợi ý và không ghi đè khi người dùng đổi URL giữa chừng", async () => {
    const env = createMockEnv();
    const calls = [];
    const upstreamUrls = [];
    let savedCustom = {
      id: "custom",
      type: "openai_compat",
      name: "Máy chủ riêng / Proxy",
      base_url: "http://c2a:8080",
      model: "",
      has_key: false,
      state: "",
      is_lan: true,
    };
    let resolveSlowTest = null;
    let slowTestMode = false;

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources") {
        return {
          default_source_id: "gemini",
          addon_supervisor: false,
          sources: [
            { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, key_hint: "…ab12", state: "ok", is_lan: false },
            Object.assign({}, savedCustom),
          ],
        };
      }
      if (url === "/api/ai/models" && method === "POST") {
        return { models: ["glm-5.3", "glm-5.0"], resolved_base_url: "http://c2a:8080/v1" };
      }
      if (url === "/api/ai/test" && method === "POST") {
        if (slowTestMode) {
          return new Promise((resolve) => {
            resolveSlowTest = resolve;
          });
        }
        return {
          ok: true,
          step: "chat",
          latency_ms: 52,
          http_status: 200,
          models: ["glm-5.3"],
          resolved_base_url: "http://c2a:8080/v1",
        };
      }
      if (url === "/api/ai/sources/custom" && method === "PUT") {
        savedCustom = {
          id: "custom",
          type: "openai",
          name: "Máy chủ riêng / Proxy",
          base_url: body.base_url,
          model: body.model,
          has_key: true,
          key_hint: "…xyz9",
          state: "ok",
          is_lan: true,
        };
        return savedCustom;
      }
      if (url === "/api/ai/suggest" && method === "POST") {
        const cleanBase = String((savedCustom && savedCustom.base_url) || "").replace(/\/+$/, "");
        const endpoint = cleanBase + "/chat/completions";
        upstreamUrls.push(endpoint);
        return { text: "Gợi ý thử", endpoint };
      }
      return { ok: true };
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

    let customCard = env.document.getElementById("ai-src-custom");
    assert.ok(customCard);
    customCard.querySelector(".ai-src-row").click();

    let urlIn = env.document.getElementById("ai-src-url-custom");
    const keyIn = env.document.getElementById("ai-src-key-custom");
    const modelIn = env.document.getElementById("ai-src-model-custom");
    urlIn.value = "http://c2a:8080";
    keyIn.value = "sk-custom-test-key";
    modelIn.value = "glm-5.3";
    modelIn.dispatchEvent({ type: "input" });

    // 1. Tải model trả resolved_base_url -> cập nhật ô URL
    customCard.querySelector(".ai-load-models-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(urlIn.value, "http://c2a:8080/v1");

    // 2. Đặt lại URL thiếu /v1, bấm Kiểm tra kết nối trên dòng -> cập nhật ô URL
    urlIn.value = "http://c2a:8080";
    customCard.querySelector(".ai-src-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(urlIn.value, "http://c2a:8080/v1");

    // 3. Lưu -> PUT gửi base_url đã chuẩn hoá có /v1
    customCard.querySelector(".ai-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const dlg = env.document.querySelector(".fwd-dlg");
    assert.ok(dlg);
    env.document.getElementById("ai-confirm-input").value = "pass-custom";
    dlg.querySelector(".btn.primary").click();
    await new Promise((r) => setTimeout(r, 0));

    const putCustom = calls.find((c) => c.url === "/api/ai/sources/custom" && c.method === "PUT");
    assert.ok(putCustom);
    assert.equal(putCustom.body.base_url, "http://c2a:8080/v1");
    assert.equal(putCustom.body.model, "glm-5.3");

    // 4. Gọi gợi ý từ cấu hình đã lưu -> đúng endpoint /v1/chat/completions
    const suggestRes = await api("/api/ai/suggest", "POST", { cmd: "suggest_reply" });
    assert.equal(suggestRes.endpoint, "http://c2a:8080/v1/chat/completions");
    assert.deepEqual(upstreamUrls, ["http://c2a:8080/v1/chat/completions"]);

    // 5. Probe chậm về trễ không ghi đè URL mới mà người dùng đã sửa
    customCard = env.document.getElementById("ai-src-custom");
    customCard.querySelector(".ai-src-row").click();
    urlIn = env.document.getElementById("ai-src-url-custom");
    slowTestMode = true;
    urlIn.value = "http://c2a:8080";
    customCard.querySelector(".ai-src-test-btn").click();
    assert.equal(typeof resolveSlowTest, "function");
    urlIn.value = "http://new-proxy:9090/v1";
    resolveSlowTest({
      ok: true,
      step: "chat",
      latency_ms: 120,
      http_status: 200,
      models: ["glm-5.3"],
      resolved_base_url: "http://c2a:8080/v1",
    });
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(urlIn.value, "http://new-proxy:9090/v1");
  });

  it("probe nguồn đã lưu với khoá ẩn (kể cả khi đổi model và khi resolved_base_url_persisted=true/false)", async () => {
    const createBackend = ({ persistResolvedUrl }) => {
      const saved = {
        id: "custom",
        type: "openai_compat",
        name: "Máy chủ riêng / Proxy",
        base_url: "http://c2a:8080",
        model: "glm-5.0",
        has_key: true,
        key_hint: "…1234",
        state: "ok",
        is_lan: true,
      };
      const savedApiKey = "sk-hidden-1234";
      const calls = [];
      const toasts = [];

      const resolveProbeAuth = (body) => {
        const hasDraft = Boolean(
          body && (
            body.base_url !== undefined ||
            body.api_key !== undefined ||
            body.type !== undefined ||
            body.agent_id !== undefined
          )
        );
        if (!hasDraft) {
          return { hasDraft: false, authHeader: "Bearer " + savedApiKey };
        }
        if (!body.confirm) {
          return { hasDraft: true, confirmError: { error: "can_xac_nhan_lai", status: 403 } };
        }
        const key = body.api_key !== undefined
          ? String(body.api_key)
          : (body.base_url === saved.base_url ? savedApiKey : "");
        return {
          hasDraft: true,
          authHeader: key ? ("Bearer " + key) : "",
        };
      };

      const api = async (url, method = "GET", body) => {
        calls.push({ url, method, body });
        if (url === "/api/ai/sources" && method === "GET") {
          return {
            default_source_id: "custom",
            addon_supervisor: false,
            sources: [Object.assign({}, saved)],
          };
        }
        if (url === "/api/ai/models" && method === "POST") {
          const probe = resolveProbeAuth(body);
          if (probe.confirmError) return probe.confirmError;
          if (probe.authHeader !== "Bearer " + savedApiKey) {
            return { error: "nguon_ai_loi", detail: "xac_thuc_that_bai" };
          }
          if (!probe.hasDraft) {
            if (persistResolvedUrl) {
              saved.base_url = "http://c2a:8080/v1";
              return {
                models: ["glm-5.3", "glm-5.0"],
                resolved_base_url: "http://c2a:8080/v1",
                resolved_base_url_persisted: true,
              };
            }
            return {
              models: ["glm-5.3"],
              resolved_base_url: "http://c2a:8080/v1",
              resolved_base_url_persisted: false,
            };
          }
          return {
            models: ["glm-5.3", "glm-5.0"],
            resolved_base_url: "http://c2a:8080/v1",
          };
        }
        if (url === "/api/ai/test" && method === "POST") {
          const probe = resolveProbeAuth(body);
          if (probe.confirmError) return probe.confirmError;
          if (probe.authHeader !== "Bearer " + savedApiKey) {
            return {
              ok: false,
              step: "auth",
              error_code: "xac_thuc_that_bai",
              http_status: 401,
            };
          }
          return {
            ok: true,
            step: "chat",
            latency_ms: 48,
            http_status: 200,
            models: ["glm-5.3", "glm-5.0"],
            resolved_base_url: persistResolvedUrl ? "http://c2a:8080/v1" : undefined,
            resolved_base_url_persisted: persistResolvedUrl ? true : undefined,
          };
        }
        if (url === "/api/ai/sources/custom" && method === "PUT") {
          if (!body || !body.confirm) {
            return { error: "can_xac_nhan_lai", status: 403 };
          }
          if (!body.api_key && !body.clear_key && body.base_url !== saved.base_url) {
            return { error: "doi_url_can_nhap_lai_khoa" };
          }
          saved.base_url = body.base_url;
          saved.model = body.model;
          return Object.assign({}, saved);
        }
        return { ok: true };
      };

      return { saved, calls, toasts, api };
    };

    // Nhánh chính: resolved_base_url_persisted: true
    const env1 = createMockEnv();
    const be1 = createBackend({ persistResolvedUrl: true });
    const root1 = await env1.RaloAiSettings.renderAiSettings({
      h: env1.h,
      svg: env1.svg,
      put: env1.put,
      section: env1.section,
      api: be1.api,
      toast: (msg) => be1.toasts.push(msg),
      uiConfirm: async () => true,
      S: {},
    });
    env1.document.body.append(root1);

    const customCard1 = env1.document.getElementById("ai-src-custom");
    customCard1.querySelector(".ai-src-row").click();

    // a) Render xong -> #ai-src-key-custom rỗng, placeholder chứa …1234
    const keyIn1 = env1.document.getElementById("ai-src-key-custom");
    const urlIn1 = env1.document.getElementById("ai-src-url-custom");
    assert.equal(keyIn1.value, "");
    assert.ok(keyIn1.placeholder.includes("…1234"));
    assert.equal(urlIn1.value, "http://c2a:8080");

    // b) Bấm .ai-load-models-btn -> POST /api/ai/models gửi { source_id: "custom" }, không mở confirm, URL thành http://c2a:8080/v1
    customCard1.querySelector(".ai-load-models-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const loadCall1 = be1.calls.find((c) => c.url === "/api/ai/models" && c.method === "POST");
    assert.ok(loadCall1);
    assert.deepEqual(JSON.parse(JSON.stringify(loadCall1.body)), { source_id: "custom" });
    assert.equal(env1.document.querySelector(".fwd-dlg"), null);
    assert.equal(urlIn1.value, "http://c2a:8080/v1");

    // c) Bấm #ai-test-btn (chưa đổi model) -> POST /api/ai/test gửi { source_id: "custom" }, không mở confirm, thành công
    env1.document.getElementById("ai-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const testCall1 = be1.calls.find((c) => c.url === "/api/ai/test" && c.method === "POST");
    assert.ok(testCall1);
    assert.deepEqual(JSON.parse(JSON.stringify(testCall1.body)), { source_id: "custom" });
    assert.equal(env1.document.querySelector(".fwd-dlg"), null);
    const testResEl1 = env1.document.getElementById("ai-test-result");
    assert.equal(testResEl1.hidden, false);
    assert.ok(testResEl1.textContent.includes("Kết nối thành công"));

    // d) Chọn "glm-5.3" trong #ai-src-model-select-custom (dispatch "change"), bấm #ai-test-btn -> gửi { source_id: "custom", model: "glm-5.3" }
    const modelSel1 = env1.document.getElementById("ai-src-model-select-custom");
    modelSel1.value = "glm-5.3";
    modelSel1.dispatchEvent({ type: "change" });
    env1.document.getElementById("ai-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const testCalls1 = be1.calls.filter((c) => c.url === "/api/ai/test" && c.method === "POST");
    assert.equal(testCalls1.length, 2);
    assert.deepEqual(JSON.parse(JSON.stringify(testCalls1[1].body)), { source_id: "custom", model: "glm-5.3" });
    assert.equal(env1.document.querySelector(".fwd-dlg"), null);
    assert.ok(testResEl1.textContent.includes("Kết nối thành công"));

    // e) Bấm .ai-save-btn của #ai-src-custom mà không nhập lại khoá, điền mật khẩu xác nhận trong .fwd-dlg -> PUT thành công
    customCard1.querySelector(".ai-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const dlg1 = env1.document.querySelector(".fwd-dlg");
    assert.ok(dlg1);
    env1.document.getElementById("ai-confirm-input").value = "pass-secret";
    dlg1.querySelector(".btn.primary").click();
    await new Promise((r) => setTimeout(r, 0));
    const putCall1 = be1.calls.find((c) => c.url === "/api/ai/sources/custom" && c.method === "PUT");
    assert.ok(putCall1);
    assert.equal(putCall1.body.base_url, "http://c2a:8080/v1");
    assert.equal(putCall1.body.model, "glm-5.3");
    assert.equal(Object.prototype.hasOwnProperty.call(putCall1.body, "api_key"), false);
    assert.equal(be1.saved.base_url, "http://c2a:8080/v1");
    assert.equal(be1.saved.model, "glm-5.3");
    assert.equal(be1.toasts.some((t) => String(t).includes("doi_url_can_nhap_lai_khoa")), false);

    // f) Nhánh xung đột phiên bản (resolved_base_url_persisted: false)
    const env2 = createMockEnv();
    const be2 = createBackend({ persistResolvedUrl: false });
    const root2 = await env2.RaloAiSettings.renderAiSettings({
      h: env2.h,
      svg: env2.svg,
      put: env2.put,
      section: env2.section,
      api: be2.api,
      toast: (msg) => be2.toasts.push(msg),
      uiConfirm: async () => true,
      S: {},
    });
    env2.document.body.append(root2);

    const customCard2 = env2.document.getElementById("ai-src-custom");
    customCard2.querySelector(".ai-src-row").click();
    const urlIn2 = env2.document.getElementById("ai-src-url-custom");
    assert.equal(urlIn2.value, "http://c2a:8080");

    customCard2.querySelector(".ai-load-models-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const loadCall2 = be2.calls.find((c) => c.url === "/api/ai/models" && c.method === "POST");
    assert.ok(loadCall2);
    assert.deepEqual(JSON.parse(JSON.stringify(loadCall2.body)), { source_id: "custom" });
    assert.equal(urlIn2.value, "http://c2a:8080");
    assert.equal(be2.saved.base_url, "http://c2a:8080");

    env2.document.getElementById("ai-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const testCall2 = be2.calls.find((c) => c.url === "/api/ai/test" && c.method === "POST");
    assert.ok(testCall2);
    assert.deepEqual(JSON.parse(JSON.stringify(testCall2.body)), { source_id: "custom" });
    assert.equal(env2.document.querySelector(".fwd-dlg"), null);
    assert.ok(env2.document.getElementById("ai-test-result").textContent.includes("Kết nối thành công"));
  });

  it("hỗ trợ nhiều nguồn AI OpenAI tương thích tuỳ biến: hiển thị, thêm mới, sửa, kiểm tra kết nối, đặt mặc định và xoá", async () => {
    const env = createMockEnv();
    const calls = [];
    const toasts = [];
    let defaultSourceId = "gemini";
    let customSeq = 0;

    const serverSources = [
      { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, key_hint: "…ab12", state: "ok", is_lan: false },
      { id: "c2a_glm", type: "openai_compat", name: "GLM Proxy LAN", base_url: "http://c2a:8080/v1", model: "glm-5.3", has_key: true, key_hint: "…g531", state: "ok", is_lan: true },
      { id: "ext_llama", type: "openai_compat", name: "Cloud Llama", base_url: "https://example.com/v1", model: "llama-3.3-70b", has_key: false, state: "", is_lan: false },
    ];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources" && method === "GET") {
        return {
          default_source_id: defaultSourceId,
          addon_supervisor: false,
          sources: serverSources.map((s) => Object.assign({}, s)),
        };
      }
      if (url === "/api/ai/sources" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        customSeq += 1;
        const created = {
          id: "custom_" + customSeq,
          type: body.type || "openai_compat",
          provider: body.provider || "openai_compat",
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
      if (url.startsWith("/api/ai/sources/") && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const sid = decodeURIComponent(url.slice("/api/ai/sources/".length));
        const found = serverSources.find((s) => s.id === sid);
        assert.ok(found, "PUT target source must exist: " + sid);
        if (body.name) found.name = body.name;
        if (body.base_url) found.base_url = body.base_url;
        if (body.model !== undefined) found.model = body.model;
        if (body.api_key) {
          found.has_key = true;
          found.key_hint = "…" + String(body.api_key).slice(-4);
        }
        return Object.assign({}, found);
      }
      if (url.startsWith("/api/ai/sources/") && method === "DELETE") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const sid = decodeURIComponent(url.slice("/api/ai/sources/".length));
        const idx = serverSources.findIndex((s) => s.id === sid);
        assert.ok(idx >= 0, "DELETE target source must exist: " + sid);
        serverSources.splice(idx, 1);
        if (defaultSourceId === sid) {
          defaultSourceId = serverSources[0] ? serverSources[0].id : "";
        }
        return { ok: true };
      }
      if (url === "/api/ai/test" && method === "POST") {
        return {
          ok: true,
          step: "chat",
          latency_ms: 67,
          http_status: 200,
          models: ["glm-5.3", "glm-5.3-flash"],
        };
      }
      if (url === "/api/ai/default" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        defaultSourceId = body.source_id;
        return { ok: true, default_source_id: defaultSourceId };
      }
      return { ok: true };
    };

    const submitConfirm = async (secret = "pass-custom-multi") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      assert.ok(dlg, "Confirm dialog .fwd-dlg must be open");
      const inp = env.document.getElementById("ai-confirm-input");
      assert.ok(inp);
      inp.value = secret;
      dlg.querySelector(".btn.primary").click();
      await new Promise((r) => setTimeout(r, 0));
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

    // 1. Render 1 preset đã cấu hình + 2 nguồn tuỳ biến dưới dạng 3 dòng thu gọn
    let rowCards = root.querySelectorAll(".ai-src-row-card");
    assert.equal(rowCards.length, 3);
    assert.deepEqual(
      rowCards.map((c) => c.getAttribute("data-source-id")),
      ["gemini", "c2a_glm", "ext_llama"]
    );
    assert.ok(rowCards[1].textContent.includes("Trong LAN"));
    assert.ok(rowCards[2].textContent.includes("Ngoài Internet"));

    const srcList = root.querySelector(".ai-src-list");
    const customCards = srcList.querySelectorAll('[data-custom-source="true"]');
    assert.equal(customCards.length, 2);
    const glmCard = env.document.getElementById("ai-src-c2a_glm");
    assert.ok(glmCard);
    assert.ok(glmCard.querySelector(".ai-src-test-btn"));
    assert.ok(glmCard.querySelector(".ai-set-default-btn"));
    assert.ok(glmCard.querySelector(".ai-delete-src-btn"));

    // 2. Mở form "+ Thêm nguồn AI" -> Bước 1 chọn loại -> Bước 2 nhập thông tin -> live scope badge -> POST /api/ai/sources
    const addBtn = env.document.getElementById("ai-add-source-btn");
    const addForm = env.document.getElementById("ai-add-source-form");
    assert.ok(addBtn && addForm);
    assert.equal(addForm.hidden, true);
    addBtn.click();
    assert.equal(addForm.hidden, false);
    assert.equal(env.document.getElementById("ai-add-step-1").hidden, false);
    assert.equal(env.document.getElementById("ai-add-step-2").hidden, true);

    root.querySelector('[data-template-id="openai_compat"]').click();
    assert.equal(env.document.getElementById("ai-add-step-1").hidden, true);
    assert.equal(env.document.getElementById("ai-add-step-2").hidden, false);

    const newName = env.document.getElementById("ai-new-name");
    const newUrl = env.document.getElementById("ai-new-url");
    const newKey = env.document.getElementById("ai-new-key");
    const newModel = env.document.getElementById("ai-new-model");
    const scopePill = env.document.getElementById("ai-new-scope-pill");

    newUrl.value = "http://127.0.0.1:9000/v1";
    newUrl.dispatchEvent({ type: "input" });
    assert.equal(scopePill.textContent, "Trong LAN");
    newUrl.value = "https://example.com/openai/v1";
    newUrl.dispatchEvent({ type: "input" });
    assert.equal(scopePill.textContent, "Ngoài Internet");

    newName.value = "Gateway Mới";
    newUrl.value = "http://c2a:8080/v1";
    newUrl.dispatchEvent({ type: "input" });
    newKey.value = "sk-new-secret-8888";
    newModel.value = "glm-5.3";

    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-add-1");

    const postCreate = calls.find((c) => c.url === "/api/ai/sources" && c.method === "POST");
    assert.ok(postCreate);
    assert.equal(postCreate.body.type, "openai_compat");
    assert.equal(postCreate.body.name, "Gateway Mới");
    assert.equal(postCreate.body.base_url, "http://c2a:8080/v1");
    assert.equal(postCreate.body.model, "glm-5.3");
    assert.equal(postCreate.body.api_key, "sk-new-secret-8888");
    assert.equal(postCreate.body.confirm, "pass-add-1");

    assert.equal(newKey.value, "", "Input key thêm mới phải được xoá trắng sau khi lưu");
    assert.equal(addForm.hidden, true);

    rowCards = root.querySelectorAll(".ai-src-row-card");
    assert.equal(rowCards.length, 4);
    assert.ok(rowCards.some((c) => c.getAttribute("data-source-id") === "custom_1" && c.textContent.includes("Gateway Mới")));
    const createdCard = env.document.getElementById("ai-src-custom_1");
    assert.ok(createdCard);

    // 3. Mở rộng và sửa nguồn custom_1
    const editBox = createdCard.querySelector(".ai-src-detail");
    assert.equal(editBox.hidden, true);
    createdCard.querySelector(".ai-src-row").click();
    assert.equal(editBox.hidden, false);

    env.document.getElementById("ai-src-name-custom_1").value = "Gateway Đã Sửa";
    env.document.getElementById("ai-src-url-custom_1").value = "http://127.0.0.1:8088/v1";
    env.document.getElementById("ai-src-model-custom_1").value = "glm-5.3-pro";
    editBox.querySelector(".ai-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-edit-1");

    const putEdit = calls.find((c) => c.url === "/api/ai/sources/custom_1" && c.method === "PUT");
    assert.ok(putEdit);
    assert.equal(putEdit.body.name, "Gateway Đã Sửa");
    assert.equal(putEdit.body.base_url, "http://127.0.0.1:8088/v1");
    assert.equal(putEdit.body.model, "glm-5.3-pro");

    let updatedCreatedCard = env.document.getElementById("ai-src-custom_1");
    assert.ok(updatedCreatedCard.textContent.includes("Gateway Đã Sửa"));

    // 4. Mở rộng dòng custom_1 -> kiểm tra kết nối trực tiếp
    updatedCreatedCard.querySelector(".ai-src-row").click();
    updatedCreatedCard.querySelector(".ai-src-test-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    const cardTestOut = updatedCreatedCard.querySelector(".ai-src-test-result");
    assert.equal(cardTestOut.hidden, false);
    assert.ok(cardTestOut.textContent.includes("Kết nối thành công"));
    assert.ok(cardTestOut.textContent.includes("67 ms"));
    assert.ok(env.document.getElementById("ai-test-result").textContent.includes("Kết nối thành công"));

    // 5. Đặt mặc định trên custom_1
    updatedCreatedCard.querySelector(".ai-set-default-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-def-1");
    const defCall = calls.find((c) => c.url === "/api/ai/default" && c.body && c.body.source_id === "custom_1");
    assert.ok(defCall);
    assert.equal(updatedCreatedCard.querySelector(".ai-set-default-btn").disabled, true);
    assert.equal(updatedCreatedCard.querySelector(".ai-default-pill").hidden, false);
    assert.ok(root.querySelector('[data-source-id="custom_1"]').classList.contains("is-default"));

    // 6. Xoá nguồn custom_1 -> DELETE /api/ai/sources/custom_1 kèm confirm, biến mất khỏi DOM và đồng bộ mặc định
    updatedCreatedCard.querySelector(".ai-delete-src-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-del-1");

    const delCall = calls.find((c) => c.url === "/api/ai/sources/custom_1" && c.method === "DELETE");
    assert.ok(delCall);
    assert.equal(delCall.body.confirm, "pass-del-1");
    assert.equal(env.document.getElementById("ai-src-custom_1"), null);
    assert.equal(root.querySelectorAll(".ai-src-row-card").length, 3);
    assert.equal(env.document.getElementById("ai-default-select").value, "gemini");
  });

  it("thêm nguồn đặt tên + mẫu nhà cung cấp + chặn trùng ID + tải lại giữ nguyên tên + đổi tên preset custom + xoá", async () => {
    const env = createMockEnv();
    const calls = [];
    const toasts = [];
    let defaultSourceId = "gemini";
    let customSeq = 0;

    const serverSources = [
      { id: "gemini", type: "openai_compat", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, key_hint: "…ab12", state: "ok", is_lan: false },
      { id: "custom", type: "openai_compat", name: "Máy chủ riêng / Proxy", base_url: "http://c2a:8080/v1", model: "glm-5.3", has_key: true, key_hint: "…9999", state: "ok", is_lan: true },
    ];

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources" && method === "GET") {
        return {
          default_source_id: defaultSourceId,
          addon_supervisor: false,
          sources: serverSources.map((s) => Object.assign({}, s)),
        };
      }
      if (url === "/api/ai/sources" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        if (body.id && serverSources.some((s) => s.id === body.id)) {
          return { error: "ai_id_da_ton_tai", status: 409 };
        }
        customSeq += 1;
        const createdId = body.id || ("nguon_moi_" + customSeq);
        const created = {
          id: createdId,
          type: body.type || "openai_compat",
          provider: body.provider || "",
          name: body.name,
          base_url: body.base_url || "",
          model: body.model || "",
          agent_id: body.agent_id || "",
          has_key: Boolean(body.api_key),
          key_hint: body.api_key ? ("…" + String(body.api_key).slice(-4)) : "",
          state: "ok",
          is_lan: body.type === "home_assistant" ? true : false,
        };
        serverSources.push(created);
        return Object.assign({}, created);
      }
      if (url.startsWith("/api/ai/sources/") && method === "PUT") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const sid = decodeURIComponent(url.slice("/api/ai/sources/".length));
        const found = serverSources.find((s) => s.id === sid);
        assert.ok(found, "PUT target source must exist: " + sid);
        if (body.name) found.name = body.name;
        if (body.base_url !== undefined) found.base_url = body.base_url;
        if (body.model !== undefined) found.model = body.model;
        if (body.agent_id !== undefined) found.agent_id = body.agent_id;
        return Object.assign({}, found);
      }
      if (url.startsWith("/api/ai/sources/") && method === "DELETE") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        const sid = decodeURIComponent(url.slice("/api/ai/sources/".length));
        const idx = serverSources.findIndex((s) => s.id === sid);
        assert.ok(idx >= 0, "DELETE target source must exist: " + sid);
        serverSources.splice(idx, 1);
        return { ok: true };
      }
      return { ok: true };
    };

    const submitConfirm = async (secret = "pass-tpl") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      assert.ok(dlg, "Confirm dialog .fwd-dlg must be open");
      const inp = env.document.getElementById("ai-confirm-input");
      assert.ok(inp);
      inp.value = secret;
      dlg.querySelector(".btn.primary").click();
      await new Promise((r) => setTimeout(r, 0));
    };

    const ctx = {
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: (m) => toasts.push(m),
      uiConfirm: async () => true,
      S: {},
    };

    const root = await env.RaloAiSettings.renderAiSettings(ctx);
    env.put(env.document.body, root);

    // 1. Thêm nguồn đặt tên qua "+ Thêm nguồn AI" (Bước 1 -> Bước 2), che key_hint, không lộ secret
    const addBtn = env.document.getElementById("ai-add-source-btn");
    const addForm = env.document.getElementById("ai-add-source-form");
    addBtn.click();
    assert.equal(addForm.hidden, false);
    root.querySelector('[data-template-id="openai_compat"]').click();

    const presetSel = env.document.getElementById("ai-new-preset");
    const idIn = env.document.getElementById("ai-new-id");
    const nameIn = env.document.getElementById("ai-new-name");
    const urlIn = env.document.getElementById("ai-new-url");
    const keyIn = env.document.getElementById("ai-new-key");
    const modelIn = env.document.getElementById("ai-new-model");
    const agentIn = env.document.getElementById("ai-new-agent");
    assert.ok(presetSel && idIn && nameIn && urlIn && keyIn && modelIn && agentIn);
    assert.equal(presetSel.value, "openai_compat");

    nameIn.value = "Claude Proxy Công Ty";
    urlIn.value = "http://c2a:8080/v1";
    keyIn.value = "sk-raw-secret-token-7744";
    modelIn.value = "claude-3-7";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-add-named");

    const row1 = env.document.getElementById("ai-src-nguon_moi_1");
    assert.ok(row1, "Nguồn tuỳ biến mới thêm phải xuất hiện trong .ai-src-list");
    assert.ok(row1.textContent.includes("Claude Proxy Công Ty"));
    row1.querySelector(".ai-src-row").click();
    assert.ok(env.document.getElementById("ai-src-key-nguon_moi_1").placeholder.includes("…7744"));
    assert.equal(row1.textContent.includes("sk-raw-secret-token-7744"), false);
    assert.equal(keyIn.value, "");
    assert.equal(env.document.getElementById("ai-src-key-nguon_moi_1").value, "");

    // 2. Chọn mẫu gemini -> tự điền URL (và không ghi đè URL do người dùng tự gõ), chọn home_assistant -> hiện #ai-new-agent và lưu
    addBtn.click();
    root.querySelector('[data-template-id="gemini"]').click();
    assert.equal(urlIn.value, "https://generativelanguage.googleapis.com/v1beta/openai");
    nameIn.value = "Gemini Dự Phòng";
    keyIn.value = "AIzaTestSecret3322";
    modelIn.value = "gemini-2.5-flash";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-add-gemini");

    const gemCustomCard = env.document.getElementById("ai-src-nguon_moi_2");
    assert.ok(gemCustomCard);
    assert.ok(gemCustomCard.textContent.includes("Gemini Dự Phòng"));
    assert.ok(env.document.getElementById("ai-src-key-nguon_moi_2").placeholder.includes("…3322"));
    assert.equal(gemCustomCard.textContent.includes("AIzaTestSecret3322"), false);

    // Kiểm tra không ghi đè URL người dùng tự nhập khi đổi mẫu, và mẫu home_assistant chuyển sang #ai-new-agent
    addBtn.click();
    root.querySelector('[data-template-id="openai_compat"]').click();
    urlIn.value = "https://example.com/custom-v1";
    presetSel.value = "openai";
    presetSel.dispatchEvent({ type: "change" });
    assert.equal(urlIn.value, "https://example.com/custom-v1");

    urlIn.value = "";
    presetSel.value = "home_assistant";
    presetSel.dispatchEvent({ type: "change" });
    assert.equal(agentIn.parentNode.hidden, false);
    assert.equal(modelIn.parentNode.hidden, true);
    nameIn.value = "HA Phòng Khách";
    urlIn.value = "http://homeassistant.local:8123";
    keyIn.value = "ha-token-secret-5566";
    agentIn.value = "conversation.openai_conversation";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-add-ha");

    const haCustomCard = env.document.getElementById("ai-src-nguon_moi_3");
    assert.ok(haCustomCard);
    assert.ok(haCustomCard.textContent.includes("HA Phòng Khách"));
    assert.ok(haCustomCard.textContent.includes("conversation.openai_conversation"));
    assert.ok(env.document.getElementById("ai-src-key-nguon_moi_3").placeholder.includes("…5566"));
    assert.equal(haCustomCard.textContent.includes("ha-token-secret-5566"), false);

    // 3. Chặn trùng ID phía client (ID tuỳ biến đang có & preset "gemini") -> toast, KHÔNG gọi POST
    addBtn.click();
    root.querySelector('[data-template-id="openai_compat"]').click();
    const postCountBefore = calls.filter((c) => c.url === "/api/ai/sources" && c.method === "POST").length;
    nameIn.value = "Trùng ID Custom";
    idIn.value = "nguon_moi_1";
    urlIn.value = "http://127.0.0.1:8080/v1";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(calls.filter((c) => c.url === "/api/ai/sources" && c.method === "POST").length, postCountBefore);
    assert.ok(toasts.some((t) => String(t).includes("Mã nguồn (ID) đã tồn tại: nguon_moi_1")));

    idIn.value = "gemini";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    assert.equal(calls.filter((c) => c.url === "/api/ai/sources" && c.method === "POST").length, postCountBefore);
    assert.ok(toasts.some((t) => String(t).includes("Mã nguồn (ID) đã tồn tại: gemini")));

    // 4. Chặn trùng ID phía server (409 ai_id_da_ton_tai) -> form vẫn mở, hiện toast tiếng Việt kèm mã lỗi, nguồn cũ còn nguyên
    idIn.value = "nguon_trung_srv";
    serverSources.push({ id: "nguon_trung_srv", type: "openai_compat", name: "Nguồn Gốc Server", base_url: "http://127.0.0.1:9001/v1", model: "m1", has_key: false, state: "ok", is_lan: true });
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-dup-srv");
    assert.equal(addForm.hidden, false, "Form phải giữ mở khi server trả lỗi ai_id_da_ton_tai");
    assert.ok(toasts.some((t) => String(t).includes("(ai_id_da_ton_tai)")));
    assert.equal(serverSources.find((s) => s.id === "nguon_trung_srv").name, "Nguồn Gốc Server");
    env.document.getElementById("ai-new-cancel-btn").click();

    // 5. Mở rộng và đổi tên preset "custom" -> lưu & hiển thị tên mới
    const customPresetCard = env.document.getElementById("ai-src-custom");
    customPresetCard.querySelector(".ai-src-row").click();
    const customPresetNameIn = env.document.getElementById("ai-src-name-custom");
    assert.ok(customPresetNameIn);
    customPresetNameIn.value = "Proxy GLM Riêng";
    customPresetCard.querySelector(".ai-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-rename-preset");

    assert.ok(env.document.getElementById("ai-src-custom").textContent.includes("Proxy GLM Riêng"));

    // 6. Reload toàn bộ (renderAiSettings chạy lại từ mock server) -> giữ nguyên tên nguồn đã lưu
    const reloadedRoot = await env.RaloAiSettings.renderAiSettings(ctx);
    env.put(env.document.body, reloadedRoot);
    assert.ok(env.document.getElementById("ai-src-nguon_moi_1").textContent.includes("Claude Proxy Công Ty"));
    assert.ok(env.document.getElementById("ai-src-nguon_moi_2").textContent.includes("Gemini Dự Phòng"));
    assert.ok(env.document.getElementById("ai-src-nguon_moi_3").textContent.includes("HA Phòng Khách"));
    assert.ok(env.document.getElementById("ai-src-custom").textContent.includes("Proxy GLM Riêng"));

    // 7. Mở rộng và xoá nguồn tuỳ biến -> biến mất khỏi DOM và backend
    const delTarget = env.document.getElementById("ai-src-nguon_moi_2");
    delTarget.querySelector(".ai-src-row").click();
    delTarget.querySelector(".ai-delete-src-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-del-named");
    assert.equal(env.document.getElementById("ai-src-nguon_moi_2"), null);
    assert.equal(serverSources.some((s) => s.id === "nguon_moi_2"), false);
  });

  it("cô lập nguồn AI theo tài khoản khi dùng withAcct với hai tài khoản acc_a và acc_b", async () => {
    const env = createMockEnv();
    const calls = [];
    const S = { uid: "acc_a" };
    const withAcct = (url) => (S.uid && typeof url === "string" && url.startsWith("/") && !url.startsWith("//") && !/[?&]account=/.test(url)) ? url + (url.includes("?") ? "&" : "?") + "account=" + encodeURIComponent(S.uid) : url;

    const stores = {
      acc_a: {
        default_source_id: "src_a",
        seq: 0,
        sources: [
          { id: "src_a", type: "openai_compat", name: "Nguồn Riêng Acc A", base_url: "http://127.0.0.1:8081/v1", model: "model-a", has_key: true, key_hint: "…aaaa", state: "ok", is_lan: true },
        ],
      },
      acc_b: {
        default_source_id: "src_b",
        seq: 0,
        sources: [
          { id: "src_b", type: "openai_compat", name: "Nguồn Riêng Acc B", base_url: "http://127.0.0.1:8082/v1", model: "model-b", has_key: true, key_hint: "…bbbb", state: "ok", is_lan: true },
        ],
      },
    };

    const api = async (url, method = "GET", body) => {
      const path = (body && typeof body === "object" && "account" in body) ? url : withAcct(url);
      calls.push({ url: path, method, body });
      const qIdx = path.indexOf("?");
      const basePath = qIdx >= 0 ? path.slice(0, qIdx) : path;
      const qs = qIdx >= 0 ? path.slice(qIdx + 1) : "";
      const accMatch = /(?:^|&)account=([^&]+)/.exec(qs);
      const accountId = (body && typeof body === "object" && body.account) || (accMatch ? decodeURIComponent(accMatch[1]) : "");
      const store = stores[accountId];
      assert.ok(store, "Unknown account store: " + accountId);

      if (basePath === "/api/ai/sources" && method === "GET") {
        return {
          default_source_id: store.default_source_id,
          addon_supervisor: false,
          sources: store.sources.map((s) => Object.assign({}, s)),
        };
      }
      if (basePath === "/api/ai/sources" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        store.seq += 1;
        const created = {
          id: "custom_" + accountId + "_" + store.seq,
          type: body.type || "openai_compat",
          name: body.name,
          base_url: body.base_url,
          model: body.model || "",
          has_key: Boolean(body.api_key),
          key_hint: body.api_key ? ("…" + String(body.api_key).slice(-4)) : "",
          state: "ok",
          is_lan: false,
        };
        store.sources.push(created);
        return Object.assign({}, created);
      }
      return { ok: true };
    };

    const submitConfirm = async (secret = "pass-acct") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      assert.ok(dlg, "Confirm dialog .fwd-dlg must be open");
      const inp = env.document.getElementById("ai-confirm-input");
      assert.ok(inp);
      inp.value = secret;
      dlg.querySelector(".btn.primary").click();
      await new Promise((r) => setTimeout(r, 0));
    };

    const ctx = {
      h: env.h,
      svg: env.svg,
      put: env.put,
      section: env.section,
      api,
      toast: () => {},
      uiConfirm: async () => true,
      S,
    };

    // 1. Render với S.uid = "acc_a"
    const rootA = await env.RaloAiSettings.renderAiSettings(ctx);
    env.put(env.document.body, rootA);

    assert.ok(calls.some((c) => c.url === "/api/ai/sources?account=acc_a" && c.method === "GET"));
    assert.equal(rootA.id, "set-ai");
    assert.equal(rootA.getAttribute("data-account"), "acc_a");
    assert.equal(env.document.getElementById("set-ai").getAttribute("data-account"), "acc_a");
    assert.ok(env.document.getElementById("ai-src-src_a"));
    assert.ok(rootA.textContent.includes("Nguồn Riêng Acc A"));
    assert.equal(env.document.getElementById("ai-src-src_b"), null);
    assert.equal(rootA.textContent.includes("Nguồn Riêng Acc B"), false);

    // 2. Thêm nguồn AI tuỳ biến mới trên acc_a qua luồng 2 bước -> chỉ cập nhật acc_a, không đụng acc_b
    env.document.getElementById("ai-add-source-btn").click();
    rootA.querySelector('[data-template-id="openai_compat"]').click();
    env.document.getElementById("ai-new-name").value = "Nguồn Mới Acc A";
    env.document.getElementById("ai-new-url").value = "http://127.0.0.1:9090/v1";
    env.document.getElementById("ai-new-key").value = "sk-acc-a-9999";
    env.document.getElementById("ai-new-model").value = "model-a-2";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-acc-a");

    assert.ok(calls.some((c) => c.url === "/api/ai/sources?account=acc_a" && c.method === "POST"));
    assert.equal(stores.acc_a.sources.length, 2);
    assert.equal(stores.acc_b.sources.length, 1);
    assert.equal(stores.acc_b.sources[0].id, "src_b");
    assert.ok(env.document.getElementById("ai-src-custom_acc_a_1"));
    assert.ok(rootA.textContent.includes("Nguồn Mới Acc A"));

    // 3. Đổi S.uid = "acc_b" và render lại -> chỉ hiện nguồn của acc_b
    S.uid = "acc_b";
    const rootB = await env.RaloAiSettings.renderAiSettings(ctx);
    env.put(env.document.body, rootB);

    assert.ok(calls.some((c) => c.url === "/api/ai/sources?account=acc_b" && c.method === "GET"));
    assert.equal(rootB.id, "set-ai");
    assert.equal(rootB.getAttribute("data-account"), "acc_b");
    assert.equal(env.document.getElementById("set-ai").getAttribute("data-account"), "acc_b");
    assert.ok(env.document.getElementById("ai-src-src_b"));
    assert.ok(rootB.textContent.includes("Nguồn Riêng Acc B"));
    assert.equal(env.document.getElementById("ai-src-src_a"), null);
    assert.equal(env.document.getElementById("ai-src-custom_acc_a_1"), null);
    assert.equal(rootB.textContent.includes("Nguồn Riêng Acc A"), false);
    assert.equal(rootB.textContent.includes("Nguồn Mới Acc A"), false);
  });

  it("danh sách gọn, thêm nhiều nguồn Gemini theo luồng 2 bước, accordion, đồng bộ Tự trả lời và bảo mật khoá (a-e)", async () => {
    const env = createMockEnv({ loadAutoReply: true });
    assert.ok(env.RaloAiAutoReply, "RaloAiAutoReply must be loaded");
    const calls = [];
    let defaultSourceId = "gemini";
    let seq = 0;

    const serverSources = [
      { id: "gemini", type: "openai_compat", provider: "gemini", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, key_hint: "…0001", state: "ok", is_lan: false },
      { id: "openai_no_key", type: "openai_compat", provider: "openai", name: "OpenAI Thiếu Khoá", base_url: "https://api.openai.com/v1", model: "gpt-4o-mini", has_key: false, state: "", is_lan: false },
      { id: "openai", type: "openai_compat", name: "OpenAI GPT", base_url: "", model: "", has_key: false },
      { id: "custom", type: "openai_compat", name: "Máy chủ riêng / Proxy", base_url: "", model: "", has_key: false },
      { id: "home_assistant", type: "home_assistant", name: "Home Assistant AI", base_url: "", model: "", has_key: false },
    ];
    const autoReplyConfig = {
      bat_tong: true,
      cooldown_s: 30,
      min_confidence: 0.25,
      nguoi_la: { bat: false, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      danh_ba: { bat: true, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      nguoi_cu_the: [
        { id: "u_1", label: "Anh An", bat: true, ai_source_id: "", che_do: "tu_gui", data_scope: [] },
      ],
      nhom: [],
    };

    const api = async (url, method = "GET", body) => {
      calls.push({ url, method, body });
      if (url === "/api/ai/sources" && method === "GET") {
        return {
          default_source_id: defaultSourceId,
          addon_supervisor: false,
          sources: serverSources.map((s) => Object.assign({}, s)),
        };
      }
      if (url === "/api/ai/sources" && method === "POST") {
        if (!body || !body.confirm) return { error: "can_xac_nhan_lai", status: 403 };
        seq += 1;
        const created = {
          id: "gemini_custom_" + seq,
          type: "openai",
          provider: body.provider || "gemini",
          name: body.name,
          base_url: body.base_url,
          model: body.model || "",
          has_key: Boolean(body.api_key),
          key_hint: body.api_key ? ("…" + String(body.api_key).slice(-4)) : "",
          state: "ok",
          is_lan: false,
        };
        serverSources.push(created);
        return Object.assign({}, created);
      }
      if (url === "/api/ai/autoreply" && method === "GET") return autoReplyConfig;
      if (url === "/api/ai/kb/categories" && method === "GET") return { categories: [] };
      if (url.startsWith("/api/ai/autoreply/logs") && method === "GET") return { logs: [] };
      return { ok: true };
    };

    const submitConfirm = async (secret = "pass-ae") => {
      const dlg = env.document.querySelector(".fwd-dlg");
      assert.ok(dlg);
      env.document.getElementById("ai-confirm-input").value = secret;
      dlg.querySelector(".btn.primary").click();
      await new Promise((r) => setTimeout(r, 0));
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

    // (b) Danh sách mặc định gọn: preset chưa cấu hình không hiện, không có form/ô nhập hiện khi chưa bấm
    const initialRows = root.querySelectorAll(".ai-src-row-card");
    assert.equal(initialRows.length, 2);
    assert.deepEqual(initialRows.map((r) => r.getAttribute("data-source-id")), ["gemini", "openai_no_key"]);
    assert.equal(env.document.getElementById("ai-add-source-form").hidden, true);
    for (const r of initialRows) {
      assert.equal(r.querySelector(".ai-src-detail").hidden, true);
      assert.equal(r.querySelector(".ai-src-row").getAttribute("aria-expanded"), "false");
    }
    const sourcesPanel = env.document.getElementById("ai-sources-panel");
    const allInputs = sourcesPanel.querySelectorAll("input");
    assert.ok(allInputs.length > 0);
    for (const inp of allInputs) {
      let cur = inp;
      let insideHidden = false;
      while (cur && cur !== sourcesPanel) {
        if (cur.hidden) {
          insideHidden = true;
          break;
        }
        cur = cur.parentNode;
      }
      assert.equal(insideHidden, true, "Không được có <input> nào hiển thị khi chưa bấm mở: " + inp.id);
    }
    assert.ok(initialRows[0].querySelector(".ai-dot.ok"));
    assert.ok(initialRows[1].querySelector(".ai-dot.paused"));
    assert.equal(initialRows[0].querySelector(".ai-default-pill").hidden, false);
    assert.equal(initialRows[1].querySelector(".ai-default-pill").hidden, true);

    // (c) Accordion: bấm dòng 1 -> chỉ dòng 1 mở; bấm dòng 2 -> dòng 1 đóng, dòng 2 mở; bấm lại dòng 2 -> đóng
    initialRows[0].querySelector(".ai-src-row").click();
    assert.equal(initialRows[0].querySelector(".ai-src-row").getAttribute("aria-expanded"), "true");
    assert.equal(initialRows[0].querySelector(".ai-src-detail").hidden, false);
    assert.equal(initialRows[1].querySelector(".ai-src-detail").hidden, true);

    initialRows[1].querySelector(".ai-src-row").click();
    assert.equal(initialRows[0].querySelector(".ai-src-row").getAttribute("aria-expanded"), "false");
    assert.equal(initialRows[0].querySelector(".ai-src-detail").hidden, true);
    assert.equal(initialRows[1].querySelector(".ai-src-row").getAttribute("aria-expanded"), "true");
    assert.equal(initialRows[1].querySelector(".ai-src-detail").hidden, false);

    initialRows[1].querySelector(".ai-src-row").click();
    assert.equal(initialRows[1].querySelector(".ai-src-detail").hidden, true);

    // (a) Thêm 2 nguồn Gemini mới tên khác nhau qua luồng 2 bước; kiểm tra gợi ý tên trùng & reset khi huỷ
    const addBtn = env.document.getElementById("ai-add-source-btn");
    addBtn.click();
    root.querySelector('[data-template-id="gemini"]').click();
    assert.equal(env.document.getElementById("ai-new-name").value, "Google Gemini 2");
    assert.equal(env.document.getElementById("ai-new-url-adv").hidden, false);
    assert.equal(Boolean(env.document.getElementById("ai-new-url-adv").open), false);

    // (e) Huỷ form thêm sau khi gõ khoá + bật mắt -> khoá phải bị xoá trắng & đổi lại type password
    env.document.getElementById("ai-new-key").value = "AIzaCanceledDraft9999";
    env.document.getElementById("ai-add-source-form").querySelector(".ai-eye-btn").click();
    assert.equal(env.document.getElementById("ai-new-key").type, "text");
    env.document.getElementById("ai-new-cancel-btn").click();
    assert.equal(env.document.getElementById("ai-add-source-form").hidden, true);
    assert.equal(env.document.getElementById("ai-new-key").value, "");
    assert.equal(env.document.getElementById("ai-new-key").type, "password");

    // Thêm nguồn Gemini 1
    addBtn.click();
    root.querySelector('[data-template-id="gemini"]').click();
    env.document.getElementById("ai-new-name").value = "Gemini Cá Nhân";
    env.document.getElementById("ai-new-key").value = "AIzaSecretPersonal1111";
    env.document.getElementById("ai-new-model").value = "gemini-2.5-flash";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-gem-1");

    // Thêm nguồn Gemini 2
    addBtn.click();
    root.querySelector('[data-template-id="gemini"]').click();
    env.document.getElementById("ai-new-name").value = "Gemini Công Việc";
    env.document.getElementById("ai-new-key").value = "AIzaSecretWork2222";
    env.document.getElementById("ai-new-model").value = "gemini-2.5-pro";
    env.document.getElementById("ai-new-save-btn").click();
    await new Promise((r) => setTimeout(r, 0));
    await submitConfirm("pass-gem-2");

    const rowsAfterAdd = root.querySelectorAll(".ai-src-row-card");
    const gemIds = rowsAfterAdd.map((r) => r.getAttribute("data-source-id"));
    assert.equal(gemIds.includes("gemini"), true, "Preset gemini gốc không được bị ghi đè");
    assert.equal(gemIds.includes("gemini_custom_1"), true);
    assert.equal(gemIds.includes("gemini_custom_2"), true);
    assert.equal(new Set(gemIds).size, gemIds.length);
    assert.ok(env.document.getElementById("ai-src-gemini").textContent.includes("Google Gemini"));
    assert.ok(env.document.getElementById("ai-src-gemini_custom_1").textContent.includes("Gemini Cá Nhân"));
    assert.ok(env.document.getElementById("ai-src-gemini_custom_2").textContent.includes("Gemini Công Việc"));

    // (d) Ô mặc định và ô Nguồn AI trong Tự trả lời liệt kê mọi nguồn bằng TÊN
    const defOpts = env.document.getElementById("ai-default-select").querySelectorAll("option").map((o) => ({ value: o.value, text: o.textContent }));
    assert.ok(defOpts.some((o) => o.value === "gemini" && o.text === "Google Gemini"));
    assert.ok(defOpts.some((o) => o.value === "gemini_custom_1" && o.text === "Gemini Cá Nhân"));
    assert.ok(defOpts.some((o) => o.value === "gemini_custom_2" && o.text === "Gemini Công Việc"));

    env.document.getElementById("ai-tab-autoreply").click();
    await new Promise((r) => setTimeout(r, 0));
    const arSelects = env.document.getElementById("ai-autoreply-panel").querySelectorAll('select[data-ar-field="ai_source_id"]');
    assert.equal(arSelects.length, 3);
    for (const sel of arSelects) {
      const opts = sel.querySelectorAll("option").map((o) => ({ value: o.value, text: o.textContent }));
      assert.ok(opts.some((o) => o.value === "gemini" && o.text === "Google Gemini"));
      assert.ok(opts.some((o) => o.value === "gemini_custom_1" && o.text === "Gemini Cá Nhân"));
      assert.ok(opts.some((o) => o.value === "gemini_custom_2" && o.text === "Gemini Công Việc"));
    }

    // (e) Khoá không xuất hiện trong toàn bộ DOM (chỉ key_hint trong placeholder)
    const walkCheckNoSecret = (node) => {
      if (!node || typeof node !== "object") return;
      for (const secret of ["AIzaSecretPersonal1111", "AIzaSecretWork2222", "AIzaCanceledDraft9999"]) {
        assert.equal(String(node.textContent || "").includes(secret), false, "Secret leaked in textContent");
        assert.equal(String(node.value || "").includes(secret), false, "Secret leaked in value");
        assert.equal(String(node.placeholder || "").includes(secret), false, "Secret leaked in placeholder");
      }
      for (const ch of node.children || []) walkCheckNoSecret(ch);
    };
    walkCheckNoSecret(root);
    assert.ok(env.document.getElementById("ai-src-key-gemini_custom_1").placeholder.includes("…1111"));
    assert.ok(env.document.getElementById("ai-src-key-gemini_custom_2").placeholder.includes("…2222"));

    // Cảnh báo nguồn mặc định bị xoá khi tải trang với default_source_id không tồn tại
    const envMissing = createMockEnv();
    const rootMissing = await envMissing.RaloAiSettings.renderAiSettings({
      h: envMissing.h,
      svg: envMissing.svg,
      put: envMissing.put,
      section: envMissing.section,
      api: async (url) => {
        if (url === "/api/ai/sources") {
          return {
            default_source_id: "gemini_deleted_x",
            sources: [
              { id: "gemini", type: "openai_compat", provider: "gemini", name: "Google Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", model: "gemini-2.5-flash", has_key: true, key_hint: "…0001", state: "ok" },
            ],
          };
        }
        return { ok: true };
      },
      toast: () => {},
      uiConfirm: async () => true,
      S: {},
    });
    envMissing.document.body.append(rootMissing);
    const defSelMissing = envMissing.document.getElementById("ai-default-select");
    const defWarn = envMissing.document.getElementById("ai-default-missing-warn");
    assert.equal(defSelMissing.value, "gemini_deleted_x");
    assert.equal(defWarn.hidden, false);
    assert.equal(defWarn.getAttribute("role"), "alert");
    assert.ok(defWarn.textContent.includes("gemini_deleted_x"));
  });
});

describe("RaloAiSettings.openFeaturesMenu & closeFeaturesMenu", () => {
  it("chỉ giữ AI Assistant, Tự động hoá, Giới thiệu; bỏ mục trùng rail và Cài đặt", () => {
    const env = createMockEnv();
    const calls = { setTab: [], openSettings: [], toast: [], closePop: 0 };
    const anchor = env.h("button", { id: "btn-features", type: "button" }, "Chức năng");
    env.document.body.append(anchor);

    const ctx = {
      h: env.h,
      svg: env.svg,
      toast: (m) => calls.toast.push(m),
      closePop: () => { calls.closePop++; },
      S: { tab: "chats", status: { version: "0.2.31", login: true, ws: { active: true, state: "connected" } } },
      setTab: (t) => calls.setTab.push(t),
      openSettings: (s) => calls.openSettings.push(s),
      unreadTotal: () => 7,
      hasCloudTab: () => false,
    };

    const menu = env.RaloAiSettings.openFeaturesMenu(ctx, anchor);
    assert.ok(menu);
    assert.equal(calls.closePop, 1);
    assert.equal(menu.id, "features-menu");
    assert.equal(menu.querySelector(".func-menu-hdr").textContent, "CHỨC NĂNG");

    const txt = menu.textContent;
    for (const fake of ["Dashboard", "CRM", "Bookmark", "Plugins", "Công việc", "Lịch", "Ghi chú", "Thông báo"]) {
      assert.equal(txt.includes(fake), false, "Fake item must not appear: " + fake);
    }
    // Menu CHỨC NĂNG chỉ giữ AI Assistant + Tự động hoá + Giới thiệu; mục trùng rail/Cài đặt đã bỏ (07/12).
    for (const dup of ["Tin nhắn", "Danh bạ", "Cuộc gọi", "Cloud của tôi", "Giao diện", "Phím tắt", "Bảo mật"]) {
      assert.equal(txt.includes(dup), false, "Mục trùng rail/Cài đặt phải bỏ: " + dup);
    }
    assert.equal(menu.querySelector(".func-menu-badge"), null);     // không còn mục nav mang huy hiệu chưa đọc
    assert.equal(menu.querySelector(".func-menu-soon"), null);      // Tự động hoá đã có (P2a) — bỏ huy hiệu "Sắp có"

    // Bấm Tự động hoá -> mở thẳng mục AI, tab con "Tự trả lời" (aiSubTab=autoreply), KHÔNG toast
    const items = menu.querySelectorAll(".func-menu-item");
    const autoBtn = items.find((b) => b.textContent.includes("Tự động hoá"));
    assert.ok(autoBtn);
    autoBtn.click();
    assert.equal(ctx.S.aiSubTab, "autoreply");
    assert.deepEqual(calls.openSettings, ["ai"]);
    assert.deepEqual(calls.toast, []);
    assert.equal(env.document.getElementById("features-menu"), null);

    // Mở lại, bấm AI Assistant -> openSettings("ai") (vào thẳng mục AI)
    calls.openSettings.length = 0;
    const menu2 = env.RaloAiSettings.openFeaturesMenu(ctx, anchor);
    const aiBtn = menu2.querySelectorAll(".func-menu-item").find((b) => b.textContent.includes("AI Assistant"));
    aiBtn.click();
    assert.deepEqual(calls.openSettings, ["ai"]);

    // Mở lại và bấm Giới thiệu -> hiện modal thật với version "0.2.31"
    const menu3 = env.RaloAiSettings.openFeaturesMenu(ctx, anchor);
    const aboutBtn = menu3.querySelectorAll(".func-menu-item").find((b) => b.textContent.includes("Giới thiệu"));
    aboutBtn.click();
    const aboutDlg = env.document.getElementById("about-ralo-dlg");
    assert.ok(aboutDlg);
    assert.ok(aboutDlg.textContent.includes("0.2.31"));
    assert.ok(aboutDlg.textContent.includes("Đã đăng nhập"));
    aboutDlg.querySelector(".btn.primary").click();
    assert.equal(env.document.getElementById("about-ralo-dlg"), null);
  });

  it("đóng toggle, Esc, click ngoài và không rò rỉ listener khi mở/đóng 25 lần", () => {
    const env = createMockEnv();
    const anchor = env.h("button", { id: "btn-features", type: "button" }, "Chức năng");
    const outside = env.h("div", { id: "outside-area" }, "Ngoài");
    env.document.body.append(anchor, outside);

    const ctx = {
      h: env.h,
      svg: env.svg,
      toast: () => {},
      S: { tab: "chats" },
      setTab: () => {},
      openSettings: () => {},
      unreadTotal: () => 0,
      hasCloudTab: () => true,
    };

    const baseKey = env.document._listenerCount("keydown");
    const baseClick = env.document._listenerCount("click");

    for (let i = 0; i < 25; i++) {
      env.RaloAiSettings.openFeaturesMenu(ctx, anchor);
      assert.ok(env.document.getElementById("features-menu"));
      if (i % 3 === 0) {
        // Toggle
        env.RaloAiSettings.openFeaturesMenu(ctx, anchor);
      } else if (i % 3 === 1) {
        // Esc
        env.document.dispatchEvent({ type: "keydown", key: "Escape" });
      } else {
        // Click ngoài
        env.document.dispatchEvent({ type: "click", target: outside });
      }
      assert.equal(env.document.getElementById("features-menu"), null);
    }

    assert.equal(env.document._listenerCount("keydown"), baseKey);
    assert.equal(env.document._listenerCount("click"), baseClick);
  });
});
