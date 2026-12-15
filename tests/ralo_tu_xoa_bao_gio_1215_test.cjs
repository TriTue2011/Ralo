"use strict";

const { describe, it } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const indexHtml = fs.readFileSync(path.join(ROOT, "static/zalo/index.html"), "utf8");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const errorsJs = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");

function createMemoryStorage(initial = {}) {
  const store = new Map(Object.entries(initial).map(([k, v]) => [String(k), String(v)]));
  return {
    store,
    getItem(k) { return store.has(String(k)) ? store.get(String(k)) : null; },
    setItem(k, v) { store.set(String(k), String(v)); },
    removeItem(k) { store.delete(String(k)); },
    clear() { store.clear(); },
  };
}

function createMockDom(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  let activeElement = null;

  function matchesSimple(node, sel) {
    if (!node || typeof node !== "object") return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return node.classList ? node.classList.contains(sel.slice(1)) : false;
    const attrM = /^\[([^=\]]+)(?:=["']?([^"'\]]*)["']?)?\]$/.exec(sel);
    if (attrM) {
      const k = attrM[1];
      const expected = attrM[2];
      let actual = null;
      if (k.startsWith("data-")) {
        const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
        if (node.dataset && Object.prototype.hasOwnProperty.call(node.dataset, camel)) {
          actual = node.dataset[camel];
        } else if (node.getAttribute) {
          actual = node.getAttribute(k);
        }
      } else {
        actual = node.getAttribute ? node.getAttribute(k) : (k in node ? node[k] : null);
      }
      if (actual == null) return false;
      return expected === undefined ? true : String(actual) === expected;
    }
    return node.tagName === sel.toUpperCase();
  }

  function matchesSel(node, sel) {
    if (!node || typeof node !== "object" || !sel) return false;
    const parts = String(sel).trim().split(/\s+/);
    const leaf = parts[parts.length - 1];
    const tokens = leaf.match(/(?:[#.][A-Za-z0-9_-]+|\[[^\]]+\]|[A-Za-z0-9_-]+)/g) || [leaf];
    for (const tok of tokens) {
      if (!matchesSimple(node, tok)) return false;
    }
    if (parts.length > 1) {
      let cur = node.parentNode;
      for (let i = parts.length - 2; i >= 0; i--) {
        while (cur && !matchesSel(cur, parts[i])) cur = cur.parentNode;
        if (!cur) return false;
        cur = cur.parentNode;
      }
    }
    return true;
  }

  function makeEl(id, tag = "div", depth = 0) {
    let text = "";
    const classes = new Set();
    const attrs = {};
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
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      isConnected: true,
      files: [],
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = [...classes].join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = [...classes].join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = [...classes].join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
        forEach(fn) { classes.forEach(fn); },
      },
      get className() { return [...classes].join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = [...classes].join(" ");
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(ev) {
        const e = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, ev);
        if (e.type === "click" && typeof el.onclick === "function") el.onclick(e);
        for (const fn of [...(listeners[e.type] || [])]) fn.call(el, e);
        return e;
      },
      click() { return el.dispatchEvent({ type: "click" }); },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const ch of c.children) { ch.parentNode = el; ch.parentElement = el; if (ch.id) elements.set(ch.id, ch); children.push(ch); }
          c.children = [];
          return c;
        }
        if (typeof c === "object") { c.parentNode = el; c.parentElement = el; if (c.id) elements.set(c.id, c); }
        children.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          const list = [...c.children];
          c.children = [];
          for (const ch of list) el.insertBefore(ch, ref);
          return c;
        }
        const curIdx = children.indexOf(c);
        if (curIdx >= 0) children.splice(curIdx, 1);
        if (typeof c === "object") { c.parentNode = el; c.parentElement = el; if (c.id) elements.set(c.id, c); }
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, c);
        else children.push(c);
        return c;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) children.splice(idx, 1);
        if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
        return c;
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
          el.appendChild(typeof c === "object" ? c : document.createTextNode(c));
        }
      },
      replaceChildren(...cs) {
        for (const ch of children) if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; }
        children.length = 0;
        el.append(...cs);
      },
      remove() {
        el.isConnected = false;
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
        if (el.id && elements.get(el.id) === el) elements.delete(el.id);
      },
      replaceWith(newEl) {
        if (!newEl) return;
        const p = el.parentNode;
        if (p && Array.isArray(p.children)) {
          const idx = p.children.indexOf(el);
          if (idx >= 0) {
            if (typeof newEl === "object") { newEl.parentNode = p; newEl.parentElement = p; if (newEl.id) elements.set(newEl.id, newEl); }
            p.children.splice(idx, 1, newEl);
            el.parentNode = null;
            el.parentElement = null;
          }
        }
      },
      focus() { activeElement = el; },
      blur() { if (activeElement === el) activeElement = null; },
      scrollIntoView() {},
      getBoundingClientRect() { return { left: 0, right: 40, top: 0, bottom: 40, width: 40, height: 40 }; },
      offsetWidth: 160,
      offsetHeight: 200,
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; elements.set(s, el); }
        else if (k === "class") el.className = s;
        else if (k === "value") el.value = s;
        else if (k === "hidden") el.hidden = (v !== false && v !== null);
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        } else {
          el[k] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : (el[k] ?? null); },
      removeAttribute(k) { delete attrs[k]; if (k === "hidden") el.hidden = false; else delete el[k]; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.contains && c.contains(target));
      },
      closest(sel) {
        let cur = el;
        while (cur) {
          if (matchesSel(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (matchesSel(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
      get firstChild() { return children[0] || null; },
      get textContent() { return text || children.map((c) => (c && c.textContent) || "").join(""); },
      set textContent(v) { text = String(v ?? ""); children.length = 0; },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
    };
    return el;
  }

  const body = makeEl("body", "body");
  const getEl = (id) => {
    const k = String(id);
    if (!elements.has(k)) elements.set(k, makeEl(k));
    return elements.get(k);
  };

  const pop = getEl("ttl-pop");
  pop.hidden = true;
  for (const v of ["", "10s", "1m", "5m", "1h", "1d", "7d", "30d"]) {
    const b = makeEl("", "button");
    b.dataset.ttl = v;
    b.textContent = v || "Tắt";
    pop.append(b);
  }
  if (opts.withIndexRaloPop !== false) {
    for (const d of ["0", "1", "7", "30"]) {
      const b = makeEl("", "button");
      b.dataset.zaloConvDays = d;
      b.textContent = d === "0" ? "Tắt" : (d + " ngày");
      pop.append(b);
    }
    const raloGroup = makeEl("", "div");
    raloGroup.className = "ttl-group ttl-group-ralo";
    const raloRow = makeEl("", "div");
    raloRow.className = "ttl-ralo-row";
    const numIn = getEl("ralo-ttl-num");
    numIn.tagName = "INPUT";
    const unitSel = getEl("ralo-ttl-unit");
    unitSel.tagName = "SELECT";
    unitSel.value = "m";
    for (const [val, lbl] of [["s", "giây"], ["m", "phút"], ["h", "giờ"], ["d", "ngày"]]) {
      const o = makeEl("", "option");
      o.value = val;
      o.textContent = lbl;
      unitSel.append(o);
    }
    const modeSel = getEl("ralo-ttl-mode");
    modeSel.tagName = "SELECT";
    modeSel.value = "auto";
    for (const val of ["auto", "phia_toi", "thu_hoi", "hai_phia"]) {
      const o = makeEl("", "option");
      o.value = val;
      modeSel.append(o);
    }
    raloRow.append(numIn, unitSel, modeSel);

    const optLbl = makeEl("", "label");
    optLbl.className = "ttl-ralo-opt";
    optLbl.setAttribute("for", "ralo-ttl-notify");
    const notifyIn = getEl("ralo-ttl-notify");
    notifyIn.tagName = "INPUT";
    notifyIn.setAttribute("type", "checkbox");
    const optSpan = makeEl("", "span");
    optSpan.textContent = "Báo giờ xoá cho người nhận";
    optLbl.append(notifyIn, optSpan);

    const actions = makeEl("", "div");
    actions.className = "ttl-ralo-actions";
    const sendBtn = getEl("ralo-ttl-send-btn");
    sendBtn.tagName = "BUTTON";
    const ruleBtn = getEl("ralo-ttl-rule-btn");
    ruleBtn.tagName = "BUTTON";
    const clearBtn = getEl("ralo-ttl-clear-btn");
    clearBtn.tagName = "BUTTON";
    actions.append(sendBtn, ruleBtn, clearBtn);

    raloGroup.append(raloRow, optLbl, actions);
    pop.append(raloGroup);
  }

  const msgIn = getEl("msg-in");
  msgIn.setAttribute("data-placeholder", "Tin nhắn");
  const cinput = makeEl("", "div");
  cinput.className = "cinput";
  cinput.append(msgIn);
  const paneChat = getEl("pane-chat");
  const head = makeEl("", "header");
  head.className = "head";
  head.append(getEl("chat-av"));
  paneChat.append(head, getEl("msgs"));
  const foot = getEl("list-foot");
  const sb = getEl("session-badges");
  sb.append(getEl("session-badge-pc"), getEl("session-badge-phone"));
  foot.append(sb);
  body.append(pop, cinput, paneChat, getEl("info"), getEl("list"), foot, getEl("set-page"));

  const document = {
    getElementById: getEl,
    querySelector: (sel) => {
      if (sel === "#pane-chat .head") return head;
      if (sel && sel.startsWith("#") && !sel.includes(" ")) return getEl(sel.slice(1));
      return body.querySelector(sel || "");
    },
    querySelectorAll: (sel) => body.querySelectorAll(sel || ""),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(t, fn) { (docListeners.get(t) || docListeners.set(t, []).get(t)).push(fn); },
    removeEventListener(t, fn) { if (docListeners.has(t)) docListeners.set(t, docListeners.get(t).filter((f) => f !== fn)); },
    body,
    documentElement: makeEl("html", "html"),
    get activeElement() { return activeElement; },
    set activeElement(v) { activeElement = v; },
    title: "Ralo",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document };
}

function loadApp(opts = {}) {
  const { elements, getEl, document } = createMockDom(opts);
  const storage = opts.localStorage || createMemoryStorage();
  const fetchCalls = [];
  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    const body = init.body && typeof init.body === "string" ? JSON.parse(init.body) : init.body;
    fetchCalls.push({ url: u, method: init.method || "GET", body, init });
    if (u.startsWith("/api/app/status")) return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
    if (u.startsWith("/api/status")) return { ok: true, status: 200, json: async () => ({ login: false, uid: "" }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };
  class FakeFormData {
    constructor() { this.map = new Map(); }
    append(k, v) { this.map.set(k, v); }
    has(k) { return this.map.has(k); }
    get(k) { return this.map.get(k); }
  }
  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    URLSearchParams, Intl, AbortController, encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    document,
    navigator: { mediaDevices: { getUserMedia: async () => ({ getTracks: () => [] }) }, clipboard: { writeText: async () => {} } },
    localStorage: storage,
    sessionStorage: createMemoryStorage(),
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    EventSource: class { constructor() {} addEventListener() {} close() {} },
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    FormData: FakeFormData,
    Blob: class { constructor(p, o) { this.p = p; this.type = o?.type || ""; } },
    URL: Object.assign(function (u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, { createObjectURL: () => "blob:x", revokeObjectURL() {} }),
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => Date.now() },
    confirm: () => true,
    alert() {},
    prompt: () => "",
    fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(errorsJs, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appJs, sandbox);
  assert.ok(hook, "expected test hook from app.js");
  return { sandbox, elements, getEl, document, fetchCalls, hook, FakeFormData, storage };
}

const flush = (n = 15) => {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
};

describe("Ralo tự xoá: báo giờ xoá cho người nhận", () => {
  it("a) index.html và fallback DOM của app.js có #ralo-ttl-notify và .ttl-ralo-opt đúng vị trí giữa .ttl-ralo-row và .ttl-ralo-actions", async () => {
    const raloBlockMatch = indexHtml.match(/<div class="ttl-group ttl-group-ralo">([\s\S]*?)<\/div>\s*<\/div>\s*<div class="cinput">/);
    assert.ok(raloBlockMatch, "index.html phải có .ttl-group.ttl-group-ralo");
    const raloBlock = raloBlockMatch[1];
    assert.match(
      raloBlock,
      /<label class="ttl-ralo-opt" for="ralo-ttl-notify">\s*<input id="ralo-ttl-notify" type="checkbox">\s*<span>Báo giờ xoá cho người nhận<\/span>\s*<\/label>/
    );
    const idxRow = raloBlock.indexOf('class="ttl-ralo-row"');
    const idxOpt = raloBlock.indexOf('class="ttl-ralo-opt"');
    const idxActions = raloBlock.indexOf('class="ttl-ralo-actions"');
    assert.ok(idxRow >= 0 && idxOpt > idxRow && idxActions > idxOpt, ".ttl-ralo-opt phải nằm giữa .ttl-ralo-row và .ttl-ralo-actions");

    const envFallback = loadApp({ withIndexRaloPop: false });
    await flush();
    const pop = envFallback.getEl("ttl-pop");
    const raloGroup = pop.querySelector(".ttl-group-ralo");
    assert.ok(raloGroup, "fallback phải dựng .ttl-group-ralo");
    const rowIdx = raloGroup.children.findIndex((c) => c.classList && c.classList.contains("ttl-ralo-row"));
    const optIdx = raloGroup.children.findIndex((c) => c.classList && c.classList.contains("ttl-ralo-opt"));
    const actIdx = raloGroup.children.findIndex((c) => c.classList && c.classList.contains("ttl-ralo-actions"));
    assert.ok(rowIdx >= 0 && optIdx === rowIdx + 1 && actIdx === optIdx + 1, "fallback DOM phải chèn .ttl-ralo-opt ngay giữa .ttl-ralo-row và .ttl-ralo-actions");

    const notifyLabel = raloGroup.children[optIdx];
    assert.equal(notifyLabel.tagName, "LABEL");
    assert.equal(notifyLabel.getAttribute("for"), "ralo-ttl-notify");
    const notifyIn = envFallback.getEl("ralo-ttl-notify");
    assert.equal(notifyIn.tagName, "INPUT");
    assert.equal(notifyIn.getAttribute("type"), "checkbox");
    assert.equal(notifyIn.checked, false);
    assert.match(notifyLabel.textContent, /Báo giờ xoá cho người nhận/);
  });

  it("b) mặc định tắt; đặt 45s khi chưa tích gửi ralo_tu_xoa_sau='45s' nhưng KHÔNG gửi ralo_bao_gio_xoa trên cả 5 endpoint", async () => {
    const env = loadApp();
    await flush();
    const { hook, getEl, fetchCalls, FakeFormData } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "An" };

    const notifyEl = getEl("ralo-ttl-notify");
    assert.equal(notifyEl.checked, false, "mặc định #ralo-ttl-notify phải tắt");

    getEl("ralo-ttl-num").value = "45";
    getEl("ralo-ttl-unit").value = "s";
    getEl("ralo-ttl-mode").value = "phia_toi";
    getEl("ralo-ttl-send-btn").click();
    await flush();

    assert.equal(getEl("ttl-chip").textContent, "Ralo: 45s");

    fetchCalls.length = 0;
    await hook.api("/api/thread/u1/send", "POST", { type: "user", text: "Xin chào" });
    await hook.api("/api/thread/u1/sendlink", "POST", { type: "user", link: "https://example.com" });
    await hook.api("/api/thread/u1/sendcontact", "POST", { type: "user", contact_id: "u2" });

    for (const ep of ["/api/thread/u1/send", "/api/thread/u1/sendlink", "/api/thread/u1/sendcontact"]) {
      const call = fetchCalls.find((c) => c.url.includes(ep));
      assert.ok(call, `phải gọi ${ep}`);
      assert.equal(call.body.ralo_tu_xoa_sau, "45s");
      assert.equal("ralo_bao_gio_xoa" in call.body, false, `${ep} không được có ralo_bao_gio_xoa khi chưa tích`);
    }

    const fileForm = new FakeFormData();
    fileForm.append("type", "user");
    await hook.apiForm("/api/thread/u1/sendfile", fileForm);
    assert.equal(fileForm.get("ralo_tu_xoa_sau"), "45s");
    assert.equal(fileForm.has("ralo_bao_gio_xoa"), false, "/sendfile không được có ralo_bao_gio_xoa khi chưa tích");

    const voiceForm = new FakeFormData();
    voiceForm.append("type", "user");
    await hook.apiForm("/api/thread/u1/sendvoice", voiceForm);
    assert.equal(voiceForm.get("ralo_tu_xoa_sau"), "45s");
    assert.equal(voiceForm.has("ralo_bao_gio_xoa"), false, "/sendvoice không được có ralo_bao_gio_xoa khi chưa tích");
  });

  it("c) khi tích #ralo-ttl-notify + đặt 45s, cả /send, /sendlink, /sendcontact, /sendfile và /sendvoice đều gửi ralo_bao_gio_xoa", async () => {
    const env = loadApp();
    await flush();
    const { hook, getEl, fetchCalls, FakeFormData, storage } = env;
    hook.S.uid = "me1";
    hook.S.cur = { id: "u1", type: "user", name: "An" };

    const notifyEl = getEl("ralo-ttl-notify");
    notifyEl.checked = true;
    notifyEl.dispatchEvent({ type: "change" });
    assert.equal(storage.getItem("ralo-ttl-bao-gio-xoa"), "1");

    getEl("ralo-ttl-num").value = "45";
    getEl("ralo-ttl-unit").value = "s";
    getEl("ralo-ttl-mode").value = "auto";
    getEl("ralo-ttl-send-btn").click();
    await flush();

    assert.equal(getEl("ttl-chip").textContent, "Ralo: 45s");
    assert.equal(hook.S.composerRaloTtl.bao_gio_xoa, true);

    fetchCalls.length = 0;
    await hook.api("/api/thread/u1/send", "POST", { type: "user", text: "Tin 45s" });
    await hook.api("/api/thread/u1/sendlink", "POST", { type: "user", link: "https://example.com" });
    await hook.api("/api/thread/u1/sendcontact", "POST", { type: "user", contact_id: "u2" });

    for (const ep of ["/api/thread/u1/send", "/api/thread/u1/sendlink", "/api/thread/u1/sendcontact"]) {
      const call = fetchCalls.find((c) => c.url.includes(ep));
      assert.ok(call, `phải gọi ${ep}`);
      assert.equal(call.body.ralo_tu_xoa_sau, "45s");
      assert.equal(call.body.ralo_bao_gio_xoa, true, `${ep} phải gửi ralo_bao_gio_xoa: true`);
    }

    const fileForm = new FakeFormData();
    fileForm.append("type", "user");
    await hook.apiForm("/api/thread/u1/sendfile", fileForm);
    assert.equal(fileForm.get("ralo_tu_xoa_sau"), "45s");
    assert.equal(fileForm.get("ralo_bao_gio_xoa"), "true", "/sendfile phải gửi ralo_bao_gio_xoa='true'");

    const voiceForm = new FakeFormData();
    voiceForm.append("type", "user");
    await hook.apiForm("/api/thread/u1/sendvoice", voiceForm);
    assert.equal(voiceForm.get("ralo_tu_xoa_sau"), "45s");
    assert.equal(voiceForm.get("ralo_bao_gio_xoa"), "true", "/sendvoice phải gửi ralo_bao_gio_xoa='true'");
  });

  it("d) tắt Ralo giữ nguyên localStorage['ralo-ttl-bao-gio-xoa']='1'; tải lại khôi phục trạng thái; bỏ tích lưu '0' và cập nhật S.composerRaloTtl", async () => {
    const sharedStorage = createMemoryStorage();
    const env1 = loadApp({ localStorage: sharedStorage });
    await flush();
    env1.hook.S.uid = "me1";

    const notify1 = env1.getEl("ralo-ttl-notify");
    notify1.checked = true;
    notify1.dispatchEvent({ type: "change" });
    env1.getEl("ralo-ttl-num").value = "45";
    env1.getEl("ralo-ttl-unit").value = "s";
    env1.getEl("ralo-ttl-send-btn").click();
    await flush();

    // Tắt Ralo -> ngừng gửi trường Ralo nhưng giữ localStorage["ralo-ttl-bao-gio-xoa"] === "1"
    env1.getEl("ralo-ttl-clear-btn").click();
    await flush();
    assert.equal(env1.hook.S.composerRaloTtl, null);
    assert.equal(sharedStorage.getItem("ralo-ttl-bao-gio-xoa"), "1");

    env1.fetchCalls.length = 0;
    await env1.hook.api("/api/thread/u1/send", "POST", { type: "user", text: "Sau khi tắt" });
    const afterClearCall = env1.fetchCalls.find((c) => c.url.includes("/api/thread/u1/send"));
    assert.ok(afterClearCall);
    assert.equal("ralo_tu_xoa_sau" in afterClearCall.body, false);
    assert.equal("ralo_bao_gio_xoa" in afterClearCall.body, false);

    // Tải lại app.js với cùng localStorage -> #ralo-ttl-notify.checked === true
    const env2 = loadApp({ localStorage: sharedStorage });
    await flush();
    env2.hook.S.uid = "me1";
    const notify2 = env2.getEl("ralo-ttl-notify");
    assert.equal(notify2.checked, true, "tải lại phải khôi phục #ralo-ttl-notify.checked === true");

    // Đặt lại 45s đang bật rồi bỏ tích trực tiếp
    env2.getEl("ralo-ttl-num").value = "45";
    env2.getEl("ralo-ttl-unit").value = "s";
    env2.getEl("ralo-ttl-send-btn").click();
    await flush();
    assert.equal(env2.hook.S.composerRaloTtl.bao_gio_xoa, true);

    notify2.checked = false;
    notify2.dispatchEvent({ type: "change" });
    assert.equal(sharedStorage.getItem("ralo-ttl-bao-gio-xoa"), "0");
    assert.equal(env2.hook.S.composerRaloTtl.bao_gio_xoa, false);

    env2.hook.openTtlPop();
    assert.equal(notify2.checked, false);

    env2.fetchCalls.length = 0;
    await env2.hook.api("/api/thread/u1/send", "POST", { type: "user", text: "Sau khi bỏ tích" });
    const afterUncheckCall = env2.fetchCalls.find((c) => c.url.includes("/api/thread/u1/send"));
    assert.ok(afterUncheckCall);
    assert.equal(afterUncheckCall.body.ralo_tu_xoa_sau, "45s");
    assert.equal("ralo_bao_gio_xoa" in afterUncheckCall.body, false);
  });

  it("e) CSS .ttl-ralo-opt vừa khung 348px @ 18.8px và tương thích Safari 15", () => {
    const startIdx = appCss.indexOf(".ttl-pop {");
    const endIdx = appCss.indexOf("/* Điều hướng 5 tab");
    assert.ok(startIdx >= 0 && endIdx > startIdx);
    const slice = appCss.slice(startIdx, endIdx);

    assert.match(slice, /\.ttl-ralo-opt\s*\{[^}]*display:\s*flex[^}]*min-width:\s*0[^}]*max-width:\s*100%[^}]*box-sizing:\s*border-box[^}]*-webkit-user-select:\s*none[^}]*user-select:\s*none/);
    assert.match(slice, /\.ttl-ralo-opt input\[type="checkbox"\]\s*\{[^}]*flex:\s*none[^}]*width:\s*1\.0625rem[^}]*height:\s*1\.0625rem/);
    assert.match(slice, /\.ttl-ralo-opt span\s*\{[^}]*min-width:\s*0[^}]*flex:\s*1 1 auto[^}]*overflow-wrap:\s*break-word/);

    assert.equal(slice.includes(":has("), false, "CSS không được dùng :has() (Safari 15)");
    assert.equal(slice.includes("color-mix("), false, "CSS không được dùng color-mix() (Safari 15)");
    for (const m of slice.matchAll(/(?:^|[;\s{])(?:width|min-width|max-width):\s*(\d+(?:\.\d+)?)px/g)) {
      assert.ok(Number(m[1]) <= 348, `chiều rộng cố định ${m[1]}px vượt 348px`);
    }
    for (const m of slice.matchAll(/(?:^|[;\s{])width:\s*(\d+(?:\.\d+)?)rem/g)) {
      assert.ok(Number(m[1]) <= 18.5, `chiều rộng cố định ${m[1]}rem vượt 18.5rem (348px @ 18.8px)`);
    }
  });
});
