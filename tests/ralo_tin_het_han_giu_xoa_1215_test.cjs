"use strict";

const { describe, it } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const errorsJs = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();
  let activeElement = null;

  function matchesCompound(node, sel) {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    let rest = String(sel || "").trim();
    if (!rest) return false;
    const tagM = /^[a-zA-Z][a-zA-Z0-9-]*/.exec(rest);
    if (tagM) {
      if (node.tagName !== tagM[0].toUpperCase()) return false;
      rest = rest.slice(tagM[0].length);
    }
    while (rest.length > 0) {
      if (rest.startsWith("#")) {
        const m = /^#([A-Za-z0-9_-]+)/.exec(rest);
        if (!m || node.id !== m[1]) return false;
        rest = rest.slice(m[0].length);
      } else if (rest.startsWith(".")) {
        const m = /^\.([A-Za-z0-9_-]+)/.exec(rest);
        if (!m || !node.classList || !node.classList.contains(m[1])) return false;
        rest = rest.slice(m[0].length);
      } else if (rest.startsWith("[")) {
        const m = /^\[([^\]]+)\]/.exec(rest);
        if (!m) return false;
        const expr = m[1];
        const eqIdx = expr.indexOf("=");
        if (eqIdx >= 0) {
          const attrName = expr.slice(0, eqIdx).trim();
          let expected = expr.slice(eqIdx + 1).trim();
          if (
            (expected.startsWith('"') && expected.endsWith('"')) ||
            (expected.startsWith("'") && expected.endsWith("'"))
          ) {
            expected = expected.slice(1, -1);
          }
          let actual = null;
          if (attrName.startsWith("data-")) {
            const camel = attrName.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
            if (node.dataset && camel in node.dataset) actual = node.dataset[camel];
            else if (node.getAttribute) actual = node.getAttribute(attrName);
          } else {
            actual = node.getAttribute ? node.getAttribute(attrName) : node[attrName];
          }
          if (String(actual) !== expected) return false;
        } else {
          const attrName = expr.trim();
          if (attrName.startsWith("data-")) {
            const camel = attrName.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
            const hasDs = Boolean(node.dataset && camel in node.dataset);
            const hasAttr = Boolean(node.getAttribute && node.getAttribute(attrName) != null);
            if (!hasDs && !hasAttr) return false;
          } else if (!(attrName in node) && !(node.getAttribute && node.getAttribute(attrName) != null)) {
            return false;
          }
        }
        rest = rest.slice(m[0].length);
      } else {
        return false;
      }
    }
    return true;
  }

  function matchesDescendantChain(node, rootEl, parts) {
    if (!matchesCompound(node, parts[parts.length - 1])) return false;
    if (parts.length === 1) return true;
    let idx = parts.length - 2;
    let cur = node.parentNode;
    while (cur && idx >= 0) {
      if (matchesCompound(cur, parts[idx])) idx--;
      if (cur === rootEl) break;
      cur = cur.parentNode;
    }
    return idx < 0;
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
      style: { cssText: "", setProperty() {} },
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
        add(...xs) {
          for (const x of xs) if (x) classes.add(x);
          attrs.class = [...classes].join(" ");
        },
        remove(...xs) {
          for (const x of xs) classes.delete(x);
          attrs.class = [...classes].join(" ");
        },
        toggle(x, f) {
          if (f === undefined) {
            if (classes.has(x)) classes.delete(x);
            else classes.add(x);
          } else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = [...classes].join(" ");
          return classes.has(x);
        },
        contains(x) {
          return classes.has(x);
        },
        forEach(fn) {
          classes.forEach(fn);
        },
      },
      get className() {
        return [...classes].join(" ");
      },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = [...classes].join(" ");
      },
      addEventListener(t, fn) {
        (listeners[t] = listeners[t] || []).push(fn);
      },
      removeEventListener(t, fn) {
        listeners[t] = (listeners[t] || []).filter((f) => f !== fn);
      },
      dispatchEvent(ev) {
        const e = Object.assign(
          { target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} },
          ev
        );
        if (e.type === "click" && typeof el.onclick === "function") el.onclick(e);
        for (const fn of [...(listeners[e.type] || [])]) fn.call(el, e);
        return e;
      },
      click() {
        return el.dispatchEvent({ type: "click" });
      },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const ch of c.children) {
            ch.parentNode = el;
            ch.parentElement = el;
            if (ch.id) elements.set(ch.id, ch);
            children.push(ch);
          }
          c.children = [];
          return c;
        }
        if (typeof c === "object") {
          c.parentNode = el;
          c.parentElement = el;
          if (c.id) elements.set(c.id, c);
        }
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
        if (typeof c === "object") {
          c.parentNode = el;
          c.parentElement = el;
          if (c.id) elements.set(c.id, c);
        }
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, c);
        else children.push(c);
        return c;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) children.splice(idx, 1);
        if (c && typeof c === "object") {
          c.parentNode = null;
          c.parentElement = null;
        }
        return c;
      },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
          el.appendChild(typeof c === "object" ? c : document.createTextNode(c));
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          el.insertBefore(
            typeof c === "object" ? c : document.createTextNode(c),
            children[0] || null
          );
        }
      },
      replaceChildren(...cs) {
        for (const ch of children) {
          if (ch && typeof ch === "object") {
            ch.parentNode = null;
            ch.parentElement = null;
          }
        }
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
      replaceWith() {},
      focus() {
        activeElement = el;
      },
      blur() {
        if (activeElement === el) activeElement = null;
      },
      scrollIntoView() {},
      getBoundingClientRect() {
        return { left: 0, right: 40, top: 0, bottom: 40, width: 40, height: 40 };
      },
      offsetWidth: 160,
      offsetHeight: 200,
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") {
          el.id = s;
          elements.set(s, el);
        } else if (k === "class") {
          el.className = s;
        } else if (k === "value") {
          el.value = s;
        } else if (k === "hidden") {
          el.hidden = v !== false && v !== null;
        } else if (k === "disabled") {
          el.disabled = v !== false && v !== null;
        } else if (k === "checked") {
          el.checked = v !== false && v !== null;
        } else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        } else {
          el[k] = s;
        }
      },
      getAttribute(k) {
        if (Object.prototype.hasOwnProperty.call(attrs, k)) return attrs[k];
        if (k === "id" && el.id) return el.id;
        if (k === "class" && el.className) return el.className;
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          if (camel in el.dataset) return String(el.dataset[camel]);
        }
        return null;
      },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "hidden") el.hidden = false;
        else if (k === "disabled") el.disabled = false;
        else if (k === "checked") el.checked = false;
        else if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          delete el.dataset[camel];
        } else {
          delete el[k];
        }
      },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.contains && c.contains(target));
      },
      closest(sel) {
        let cur = el;
        while (cur) {
          if (matchesCompound(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
      querySelector(sel) {
        return el.querySelectorAll(sel)[0] || null;
      },
      querySelectorAll(sel) {
        const branches = String(sel || "")
          .split(",")
          .map((s) => s.trim().split(/\s+/).filter(Boolean))
          .filter((p) => p.length > 0);
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (branches.some((parts) => matchesDescendantChain(c, el, parts))) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
      get firstChild() {
        return children[0] || null;
      },
      get textContent() {
        return text || children.map((c) => (c && c.textContent) || "").join("");
      },
      set textContent(v) {
        text = String(v ?? "");
        children.length = 0;
      },
      get innerHTML() {
        return "";
      },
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
  const foot = getEl("list-foot");
  const sb = getEl("session-badges");
  sb.append(getEl("session-badge-pc"), getEl("session-badge-phone"));
  foot.append(sb);

  const cinput = makeEl("", "div");
  cinput.className = "cinput";
  const paneChat = getEl("pane-chat");
  const head = makeEl("", "header");
  head.className = "head";
  paneChat.append(head);

  const paneSettings = getEl("pane-settings");
  const setHeadName = makeEl("", "span");
  setHeadName.className = "head-name";
  paneSettings.append(setHeadName);

  const setPage = getEl("set-page");
  const msgs = getEl("msgs");
  const info = getEl("info");
  const list = getEl("list");
  const appEl = getEl("app");
  const qrEl = getEl("qr");
  const meBtn = getEl("me-btn");
  const btnInfo = getEl("btn-info");

  body.append(
    appEl,
    qrEl,
    meBtn,
    btnInfo,
    setPage,
    paneSettings,
    msgs,
    info,
    list,
    cinput,
    paneChat,
    foot,
    pop
  );

  const document = {
    getElementById: getEl,
    querySelector: (sel) => {
      if (sel === "#pane-chat .head") return head;
      if (sel === "#pane-settings .head-name") return setHeadName;
      if (sel && /^#[A-Za-z0-9_-]+$/.test(sel)) return getEl(sel.slice(1));
      return body.querySelector(sel || "");
    },
    querySelectorAll: (sel) => body.querySelectorAll(sel || ""),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(t, fn) {
      (docListeners.get(t) || docListeners.set(t, []).get(t)).push(fn);
    },
    removeEventListener(t, fn) {
      if (docListeners.has(t)) {
        docListeners.set(
          t,
          docListeners.get(t).filter((f) => f !== fn)
        );
      }
    },
    dispatchEvent(ev) {
      for (const fn of [...(docListeners.get(ev.type) || [])]) fn(ev);
    },
    body,
    documentElement: makeEl("html", "html"),
    get activeElement() {
      return activeElement;
    },
    set activeElement(v) {
      activeElement = v;
    },
    title: "Ralo",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document };
}

function loadApp(opts = {}) {
  const { elements, getEl, document } = createMockDom(opts);
  const intervals = new Map();
  let nextIntervalId = 1;
  const fetchCalls = [];
  const storageMap = new Map(Object.entries(opts.initialStorage || {}));
  const localStorage = opts.localStorage || {
    getItem: (k) => (storageMap.has(String(k)) ? storageMap.get(String(k)) : null),
    setItem: (k, v) => {
      storageMap.set(String(k), String(v));
    },
    removeItem: (k) => {
      storageMap.delete(String(k));
    },
  };
  const fetchImpl = async (url, init = {}) => {
    const u = String(url);
    const body = init.body && typeof init.body === "string" ? JSON.parse(init.body) : init.body;
    const method = (init.method || "GET").toUpperCase();
    const parsed = new URL(u, "http://127.0.0.1:8080");
    fetchCalls.push({
      url: u,
      pathname: parsed.pathname,
      searchParams: parsed.searchParams,
      method,
      body,
      init,
    });
    if (opts.fetch) {
      const res = await opts.fetch(u, init, body, parsed);
      if (res !== undefined) return res;
    }
    if (parsed.pathname === "/api/app/status") {
      return { ok: true, status: 200, json: async () => ({ logged_in: true, desktop: "" }) };
    }
    if (parsed.pathname === "/api/status") {
      return { ok: true, status: 200, json: async () => ({ login: false, uid: "" }) };
    }
    if (parsed.pathname === "/api/retention") {
      return { ok: true, status: 200, json: async () => ({ settings: {}, usage: {} }) };
    }
    if (parsed.pathname === "/api/backups") {
      return { ok: true, status: 200, json: async () => ({ backups: [] }) };
    }
    return { ok: true, status: 200, json: async () => ({}) };
  };
  const sandbox = {
    console,
    Math,
    Date: opts.Date || Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    Promise,
    Error,
    TypeError,
    RegExp,
    Number,
    String,
    Boolean,
    URL,
    URLSearchParams,
    Intl,
    AbortController,
    encodeURIComponent,
    decodeURIComponent,
    isNaN,
    isFinite,
    parseInt,
    parseFloat,
    setTimeout: opts.setTimeout || (() => 1),
    clearTimeout: opts.clearTimeout || (() => {}),
    setInterval: (fn, ms) => {
      const id = nextIntervalId++;
      intervals.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearInterval: (id) => {
      const e = intervals.get(id);
      if (e) e.cleared = true;
    },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: opts.innerWidth ?? 1440,
    innerHeight: opts.innerHeight ?? 900,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() {
      return true;
    },
    document,
    navigator: {
      mediaDevices: { getUserMedia: async () => ({ getTracks: () => [] }) },
      clipboard: { writeText: async () => {} },
    },
    localStorage,
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: {
      origin: "http://127.0.0.1:8080",
      href: "http://127.0.0.1:8080/",
      search: "",
      pathname: "/",
      protocol: "http:",
      hash: "",
    },
    history: { replaceState() {}, pushState() {} },
    EventSource: class {
      constructor() {}
      addEventListener() {}
      close() {}
    },
    MutationObserver: class {
      observe() {}
      disconnect() {}
      takeRecords() {
        return [];
      }
    },
    ResizeObserver: class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
    IntersectionObserver: class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
    FormData: class {
      constructor() {
        this.map = new Map();
      }
      append(k, v) {
        this.map.set(k, v);
      }
    },
    Blob: class {
      constructor(p, o) {
        this.p = p;
        this.type = o?.type || "";
      }
    },
    URL: Object.assign(
      function (u, b) {
        return new URL(u, b || "http://127.0.0.1:8080");
      },
      { createObjectURL: () => "blob:x", revokeObjectURL() {} }
    ),
    matchMedia: opts.matchMedia || (() => ({ matches: false, addEventListener() {} })),
    performance: { now: () => Date.now() },
    confirm: () => true,
    alert() {},
    prompt: () => "",
    ZaloSse: opts.ZaloSse,
    fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(errorsJs, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => {
    hook = h;
  };
  vm.runInContext(appJs, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__");
  return { sandbox, elements, getEl, document, intervals, fetchCalls, localStorage, storageMap, hook };
}

const flush = (n = 20) => {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
};

const jsonRes = (data, status = 200) => ({
  ok: status >= 200 && status < 300,
  status,
  json: async () => data,
});

describe("Zalo TTL expired policy (Giữ lại / Xoá hẳn)", () => {
  it("1. default keep & UI rendering in both Phone (bp=phone, session_mode=mobile) and PC/Web (bp=wide, session_mode=pc and web)", async () => {
    const scenarios = [
      {
        name: "Phone + mobile",
        innerWidth: 375,
        coarse: true,
        expectedBp: "phone",
        uid: "acc-mob",
        status: {
          login: true,
          uid: "acc-mob",
          session_mode: "mobile",
          sessions: { phone: { logged_in: true, uid: "acc-mob" } },
        },
      },
      {
        name: "Wide + pc",
        innerWidth: 1440,
        coarse: false,
        expectedBp: "wide",
        uid: "acc-pc",
        status: {
          login: true,
          uid: "acc-pc",
          session_mode: "pc",
          sessions: { pc: { logged_in: true, uid: "acc-pc" } },
        },
      },
      {
        name: "Wide + web",
        innerWidth: 1440,
        coarse: false,
        expectedBp: "wide",
        uid: "acc-web",
        status: {
          login: true,
          uid: "acc-web",
          session_mode: "web",
          sessions: { web: { logged_in: true, uid: "acc-web" } },
        },
      },
    ];

    for (const sc of scenarios) {
      const env = loadApp({
        innerWidth: sc.innerWidth,
        matchMedia: () => ({ matches: sc.coarse, addEventListener() {} }),
        fetch: async (_url, _init, _body, parsed) => {
          if (parsed.pathname === "/api/status") return jsonRes(sc.status);
          if (parsed.pathname === "/api/settings/zalo_ttl_expired") {
            return jsonRes({ ok: true }); // omit policy to verify default "keep"
          }
          return undefined;
        },
      });
      await flush(30);
      const { hook, document, fetchCalls } = env;

      assert.equal(document.documentElement.dataset.bp, sc.expectedBp, `${sc.name}: bp`);
      assert.ok(
        fetchCalls.some((c) => c.method === "GET" && c.pathname === "/api/settings/zalo_ttl_expired"),
        `${sc.name}: boot() must fetch GET /api/settings/zalo_ttl_expired`
      );
      assert.equal(hook.S.zaloTtlExpiredPolicy, "keep", `${sc.name}: defaults to keep`);
      assert.equal(hook.isZaloTtlDeletePolicy(), false);

      // Open Cài đặt ▸ Tin nhắn ▸ Dữ liệu và tự xóa
      hook.S.setSec = "data";
      hook.S.setOpen = true;
      await hook.renderSettings();
      await flush(20);

      const sectionEl = document.body.querySelector("#zalo-ttl-policy-section");
      const badgeEl = document.body.querySelector("#zalo-ttl-policy-badge");
      const keepBtn = document.body.querySelector("#zalo-ttl-policy-keep");
      const delBtn = document.body.querySelector("#zalo-ttl-policy-delete");
      assert.ok(sectionEl, `${sc.name}: #zalo-ttl-policy-section renders`);
      assert.ok(badgeEl, `${sc.name}: #zalo-ttl-policy-badge renders`);
      assert.equal(badgeEl.textContent, "Giữ lại (ẩn)");
      assert.equal(keepBtn.getAttribute("aria-checked"), "true");
      assert.equal(delBtn.getAttribute("aria-checked"), "false");
      assert.equal(
        sectionEl.querySelectorAll('[role="radio"]').length,
        2,
        `${sc.name}: radiogroup renders 2 radio options`
      );

      // Conversation Info panel
      const rowU1 = { id: "u1", type: "user", name: "Lan" };
      hook.S.tab = "chats";
      hook.S.cur = rowU1;
      if (sc.expectedBp === "phone") hook.S.infoPage = true;
      else hook.S.info = true;
      hook.syncInfo();
      await flush(20);

      const showExpiredChk = document.body.querySelector("#info-show-expired");
      const infoPolicyRow = document.body.querySelector("#info-zalo-ttl-policy");
      assert.ok(showExpiredChk, `${sc.name}: #info-show-expired renders`);
      assert.equal(showExpiredChk.disabled, false, `${sc.name}: #info-show-expired enabled`);
      assert.ok(infoPolicyRow, `${sc.name}: #info-zalo-ttl-policy renders`);
      assert.equal(infoPolicyRow.querySelector(".apk-row-val").textContent, "Giữ lại");
    }
  });

  it("2. switch Giữ lại -> Xoá hẳn: preview first, cancel aborts without POST, ok purges/disables show-expired & reloads, preview error aborts", async () => {
    let serverPolicy = "keep";
    const rowU1 = { id: "u1", type: "user", name: "Lan" };

    const env = loadApp({
      innerWidth: 1440,
      initialStorage: {
        "zalo-show-expired": JSON.stringify({ "user|u1": true }),
      },
      fetch: async (_url, _init, body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired" && (!_init.method || _init.method === "GET")) {
          return jsonRes({ ok: true, policy: serverPolicy });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired/preview") {
          return jsonRes({
            ok: true,
            policy: serverPolicy,
            expired_messages: 12,
            expired_files: 3,
            freed_bytes: 20480,
          });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired" && _init.method === "POST") {
          serverPolicy = body.policy;
          return jsonRes({
            ok: true,
            policy: serverPolicy,
            purged: { messages_deleted: 12, files_deleted: 3, freed_bytes: 20480 },
          });
        }
        if (parsed.pathname === "/api/thread/u1/history") {
          return jsonRes({ messages: [], has_more: false, next_offset: 0 });
        }
        if (parsed.pathname === "/api/conversations") {
          return jsonRes({ threads: [] });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, document, fetchCalls } = env;

    assert.equal(hook.S.zaloTtlExpiredPolicy, "keep");
    assert.equal(hook.isShowExpiredEnabled(rowU1), true);

    hook.S.tab = "chats";
    hook.S.cur = rowU1;
    hook.S.info = true;
    hook.syncInfo();
    hook.S.setSec = "data";
    hook.S.setOpen = true;
    await hook.renderSettings();
    await flush(20);

    // Part A: Click Delete -> Preview -> Cancel aborts
    fetchCalls.length = 0;
    document.body.querySelector("#zalo-ttl-policy-delete").click();
    await flush(20);

    assert.equal(fetchCalls[0].pathname, "/api/settings/zalo_ttl_expired/preview");
    assert.equal(fetchCalls[0].method, "GET");
    assert.equal(
      fetchCalls.some((c) => c.method === "POST" && c.pathname === "/api/settings/zalo_ttl_expired"),
      false,
      "preview must run before any POST"
    );

    const dlg = document.body.querySelector("#zalo-ttl-delete-confirm-dlg");
    assert.ok(dlg, "#zalo-ttl-delete-confirm-dlg opens");
    const summaryText = document.body.querySelector("#zalo-ttl-confirm-summary").textContent;
    assert.ok(summaryText.includes("12"), "summary mentions 12 expired messages");
    assert.ok(summaryText.includes("3"), "summary mentions 3 expired files");
    assert.ok(summaryText.includes("20.0 KB"), "summary mentions freed size (20.0 KB)");
    const warnText = dlg.querySelector(".ttl-del-confirm-warn").textContent;
    assert.ok(warnText.includes("không thể đảo ngược"), "warning mentions irreversible");

    document.body.querySelector("#zalo-ttl-confirm-cancel").click();
    await flush(20);

    assert.equal(document.body.querySelector("#zalo-ttl-delete-confirm-dlg"), null, "cancel closes modal");
    assert.equal(
      fetchCalls.some((c) => c.method === "POST" && c.pathname === "/api/settings/zalo_ttl_expired"),
      false,
      "cancel sends ZERO POST"
    );
    assert.equal(hook.S.zaloTtlExpiredPolicy, "keep");

    // Part B: Click Delete again -> Confirm OK
    fetchCalls.length = 0;
    document.body.querySelector("#zalo-ttl-policy-delete").click();
    await flush(20);
    assert.ok(document.body.querySelector("#zalo-ttl-delete-confirm-dlg"));
    document.body.querySelector("#zalo-ttl-confirm-ok").click();
    await flush(30);

    const postCall = fetchCalls.find(
      (c) => c.method === "POST" && c.pathname === "/api/settings/zalo_ttl_expired"
    );
    assert.ok(postCall, "confirm OK sends POST /api/settings/zalo_ttl_expired");
    assert.deepEqual(postCall.body, { policy: "delete" });
    assert.equal(postCall.searchParams.get("account"), "acc1");
    assert.equal(document.body.querySelector("#zalo-ttl-delete-confirm-dlg"), null);

    assert.equal(document.body.querySelector("#zalo-ttl-policy-badge").textContent, "Xoá hẳn");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-delete").getAttribute("aria-checked"), "true");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-keep").getAttribute("aria-checked"), "false");
    assert.equal(hook.isZaloTtlDeletePolicy(), true);
    assert.equal(
      hook.isShowExpiredEnabled(rowU1),
      false,
      "isShowExpiredEnabled returns false even when localStorage has user|u1: true"
    );
    const infoChk = document.body.querySelector("#info-show-expired");
    assert.equal(infoChk.disabled, true, "#info-show-expired disabled");
    assert.equal(infoChk.checked, false);
    assert.equal(
      document.body.querySelector("#info-zalo-ttl-policy").querySelector(".apk-row-val").textContent,
      "Xoá hẳn"
    );
    assert.ok(
      fetchCalls.some((c) => c.pathname === "/api/thread/u1/history"),
      "reloads active thread history"
    );
    assert.ok(
      fetchCalls.some((c) => c.pathname === "/api/conversations"),
      "reloads conversations"
    );
    assert.equal(await hook.toggleShowExpired(rowU1, true), false);

    // Part C: Preview failure aborts without opening confirmation modal or sending POST
    const errEnv = loadApp({
      innerWidth: 1440,
      fetch: async (_url, _init, _body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired" && (!_init.method || _init.method === "GET")) {
          return jsonRes({ ok: true, policy: "keep" });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired/preview") {
          return jsonRes({ error: "loi_kho_tin" }, 500);
        }
        return undefined;
      },
    });
    await flush(30);
    errEnv.hook.S.setSec = "data";
    errEnv.hook.S.setOpen = true;
    await errEnv.hook.renderSettings();
    await flush(20);
    errEnv.fetchCalls.length = 0;

    errEnv.document.body.querySelector("#zalo-ttl-policy-delete").click();
    await flush(20);

    assert.ok(
      errEnv.fetchCalls.some((c) => c.pathname === "/api/settings/zalo_ttl_expired/preview"),
      "preview called"
    );
    assert.equal(
      errEnv.document.body.querySelector("#zalo-ttl-delete-confirm-dlg"),
      null,
      "preview error must NOT open confirmation modal"
    );
    assert.equal(
      errEnv.fetchCalls.some((c) => c.method === "POST" && c.pathname === "/api/settings/zalo_ttl_expired"),
      false,
      "preview error must send ZERO POST"
    );
    assert.equal(errEnv.hook.S.zaloTtlExpiredPolicy, "keep");
  });

  it("3. switch Xoá hẳn -> Giữ lại posts directly without confirmation dialog and re-enables #info-show-expired", async () => {
    let serverPolicy = "delete";
    const rowU1 = { id: "u1", type: "user", name: "Lan" };
    const env = loadApp({
      innerWidth: 1440,
      fetch: async (_url, init, body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired" && (!init.method || init.method === "GET")) {
          return jsonRes({ ok: true, policy: serverPolicy });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired" && init.method === "POST") {
          serverPolicy = body.policy;
          return jsonRes({ ok: true, policy: serverPolicy });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, document, fetchCalls } = env;
    assert.equal(hook.S.zaloTtlExpiredPolicy, "delete");

    hook.S.tab = "chats";
    hook.S.cur = rowU1;
    hook.S.info = true;
    hook.syncInfo();
    hook.S.setSec = "data";
    hook.S.setOpen = true;
    await hook.renderSettings();
    await flush(20);

    assert.equal(document.body.querySelector("#info-show-expired").disabled, true);
    assert.equal(document.body.querySelector("#zalo-ttl-policy-badge").textContent, "Xoá hẳn");

    fetchCalls.length = 0;
    document.body.querySelector("#zalo-ttl-policy-keep").click();
    await flush(30);

    assert.equal(
      fetchCalls.some((c) => c.pathname === "/api/settings/zalo_ttl_expired/preview"),
      false,
      "switching delete -> keep skips preview"
    );
    assert.equal(
      document.body.querySelector("#zalo-ttl-delete-confirm-dlg"),
      null,
      "switching delete -> keep does NOT open confirmation modal"
    );
    const postCall = fetchCalls.find(
      (c) => c.method === "POST" && c.pathname === "/api/settings/zalo_ttl_expired"
    );
    assert.ok(postCall);
    assert.deepEqual(postCall.body, { policy: "keep" });
    assert.equal(postCall.searchParams.get("account"), "acc1");

    assert.equal(hook.S.zaloTtlExpiredPolicy, "keep");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-badge").textContent, "Giữ lại (ẩn)");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-keep").getAttribute("aria-checked"), "true");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-delete").getAttribute("aria-checked"), "false");
    assert.equal(
      document.body.querySelector("#info-zalo-ttl-policy").querySelector(".apk-row-val").textContent,
      "Giữ lại"
    );
    assert.equal(document.body.querySelector("#info-show-expired").disabled, false);
  });

  it("4. Info Panel APK modal (#info-zalo-ttl-policy -> openZaloTtlExpiredPolicyModal) switches keep -> delete and closes cleanly", async () => {
    let serverPolicy = "keep";
    const rowU1 = { id: "u1", type: "user", name: "Lan" };
    const env = loadApp({
      innerWidth: 1440,
      fetch: async (_url, init, body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired" && (!init.method || init.method === "GET")) {
          return jsonRes({ ok: true, policy: serverPolicy });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired/preview") {
          return jsonRes({
            ok: true,
            policy: serverPolicy,
            expired_messages: 5,
            expired_files: 1,
            freed_bytes: 4096,
          });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired" && init.method === "POST") {
          serverPolicy = body.policy;
          return jsonRes({
            ok: true,
            policy: serverPolicy,
            purged: { messages_deleted: 5, files_deleted: 1, freed_bytes: 4096 },
          });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, document, fetchCalls } = env;

    hook.S.tab = "chats";
    hook.S.cur = rowU1;
    hook.S.info = true;
    hook.syncInfo();
    await flush(20);

    document.body.querySelector("#info-zalo-ttl-policy").click();
    await flush(20);

    const modal = document.body.querySelector("#zalo-ttl-policy-dlg");
    assert.ok(modal, "#zalo-ttl-policy-dlg opens");
    const modalKeep = document.body.querySelector("#zalo-ttl-modal-keep");
    const modalDel = document.body.querySelector("#zalo-ttl-modal-delete");
    assert.ok(modalKeep);
    assert.ok(modalDel);
    assert.equal(modalKeep.getAttribute("aria-checked"), "true");
    assert.equal(modalDel.getAttribute("aria-checked"), "false");

    fetchCalls.length = 0;
    modalDel.click();
    await flush(20);

    assert.ok(fetchCalls.some((c) => c.pathname === "/api/settings/zalo_ttl_expired/preview"));
    assert.ok(document.body.querySelector("#zalo-ttl-delete-confirm-dlg"));
    document.body.querySelector("#zalo-ttl-confirm-ok").click();
    await flush(30);

    const postCall = fetchCalls.find(
      (c) => c.method === "POST" && c.pathname === "/api/settings/zalo_ttl_expired"
    );
    assert.ok(postCall);
    assert.deepEqual(postCall.body, { policy: "delete" });
    assert.equal(postCall.searchParams.get("account"), "acc1");
    assert.equal(hook.S.zaloTtlExpiredPolicy, "delete");
    assert.equal(modalKeep.getAttribute("aria-checked"), "false");
    assert.equal(modalDel.getAttribute("aria-checked"), "true");
    assert.equal(
      document.body.querySelector("#info-zalo-ttl-policy").querySelector(".apk-row-val").textContent,
      "Xoá hẳn"
    );

    document.body.querySelector("#zalo-ttl-modal-close").click();
    await flush(10);
    assert.equal(document.body.querySelector("#zalo-ttl-policy-dlg"), null, "modal closes cleanly");
  });

  it("5. per-account isolation on boot() switch + SSE zalo_ttl_expired_policy updates state and UI", async () => {
    let activeUid = "acc1";
    const accountPolicies = { acc1: "delete", acc2: "keep" };
    let sseOpts = null;

    const env = loadApp({
      innerWidth: 1440,
      ZaloSse: {
        createSseRecovery: (o) => {
          sseOpts = o;
          return { start() {}, stop() {} };
        },
        bindResumeEvents() {},
        catchUpThread: async () => {},
      },
      fetch: async (_url, _init, _body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: activeUid, session_mode: "pc" });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired") {
          const acct = parsed.searchParams.get("account") || activeUid;
          return jsonRes({ ok: true, policy: accountPolicies[acct] || "keep" });
        }
        if (parsed.pathname === "/api/thread/u1/history") {
          return jsonRes({ messages: [], has_more: false, next_offset: 0 });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, document, fetchCalls } = env;

    assert.equal(hook.S.uid, "acc1");
    assert.equal(hook.S.zaloTtlExpiredPolicy, "delete");

    // Switch to acc2 via boot() -> resets state and loads acc2 policy
    activeUid = "acc2";
    fetchCalls.length = 0;
    await hook.boot();
    await flush(30);

    assert.equal(hook.S.uid, "acc2");
    assert.equal(hook.S.zaloTtlExpiredPolicy, "keep");
    assert.ok(
      fetchCalls.some(
        (c) =>
          c.pathname === "/api/settings/zalo_ttl_expired" &&
          c.searchParams.get("account") === "acc2"
      ),
      "boot() fetches policy scoped to acc2"
    );

    // Open settings & info panel, then dispatch SSE zalo_ttl_expired_policy
    const rowU1 = { id: "u1", type: "user", name: "Lan" };
    hook.S.tab = "chats";
    hook.S.cur = rowU1;
    hook.S.info = true;
    hook.syncInfo();
    hook.S.setSec = "data";
    hook.S.setOpen = true;
    await hook.renderSettings();
    await flush(20);

    assert.ok(sseOpts && sseOpts.listeners && typeof sseOpts.listeners.zalo_ttl_expired_policy === "function");

    fetchCalls.length = 0;
    sseOpts.listeners.zalo_ttl_expired_policy({ data: JSON.stringify({ policy: "delete" }) });
    await flush(25);

    assert.equal(hook.S.zaloTtlExpiredPolicy, "delete");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-badge").textContent, "Xoá hẳn");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-delete").getAttribute("aria-checked"), "true");
    assert.equal(
      document.body.querySelector("#info-zalo-ttl-policy").querySelector(".apk-row-val").textContent,
      "Xoá hẳn"
    );
    assert.equal(document.body.querySelector("#info-show-expired").disabled, true);
    assert.ok(
      fetchCalls.some((c) => c.pathname === "/api/thread/u1/history"),
      "SSE switch to delete reloads active thread history"
    );

    sseOpts.listeners.zalo_ttl_expired_policy({ data: JSON.stringify({ policy: "keep" }) });
    await flush(25);

    assert.equal(hook.S.zaloTtlExpiredPolicy, "keep");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-badge").textContent, "Giữ lại (ẩn)");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-keep").getAttribute("aria-checked"), "true");
    assert.equal(
      document.body.querySelector("#info-zalo-ttl-policy").querySelector(".apk-row-val").textContent,
      "Giữ lại"
    );
    assert.equal(document.body.querySelector("#info-show-expired").disabled, false);

    // Mismatched account SSE event while S.uid is acc2 must be ignored
    sseOpts.listeners.zalo_ttl_expired_policy({
      data: JSON.stringify({ policy: "delete", account: "acc1" }),
    });
    await flush(25);
    assert.equal(hook.S.zaloTtlExpiredPolicy, "keep");
    assert.equal(document.body.querySelector("#zalo-ttl-policy-badge").textContent, "Giữ lại (ẩn)");

    // Opening #zalo-ttl-policy-dlg on acc2 and switching accounts via boot() closes it
    hook.openZaloTtlExpiredPolicyModal();
    await flush(20);
    assert.ok(document.body.querySelector("#zalo-ttl-policy-dlg"), "#zalo-ttl-policy-dlg opens on acc2");

    activeUid = "acc1";
    await hook.boot();
    await flush(30);
    assert.equal(hook.S.uid, "acc1");
    assert.equal(hook.S.zaloTtlExpiredPolicy, "delete");
    assert.equal(
      document.body.querySelector("#zalo-ttl-policy-dlg"),
      null,
      "switching account via boot() closes #zalo-ttl-policy-dlg"
    );
  });

  it("6. CSS 348px/18.8px narrow layout & Safari 15 + ES2021 compatibility checks", () => {
    assert.match(appCss, /\.ttl-policy-card\s*\{[^}]*max-width:\s*100%[^}]*min-width:\s*0/);
    assert.match(appCss, /\.ttl-policy-opt\s*\{[^}]*min-width:\s*0[^}]*max-width:\s*100%/);
    assert.match(appCss, /\.ttl-policy-copy\s*\{[^}]*min-width:\s*0/);
    assert.match(appCss, /\.ttl-policy-title\s*\{[^}]*overflow-wrap:\s*break-word/);
    assert.match(appCss, /\.ttl-policy-sub\s*\{[^}]*overflow-wrap:\s*break-word/);
    assert.match(appCss, /\.ttl-del-confirm-box\s*\{[^}]*max-width:\s*calc\(100vw - 1\.5rem\)/);
    assert.match(appCss, /#zalo-ttl-confirm-summary\s*\{[^}]*overflow-wrap:\s*break-word/);
    assert.match(appCss, /\.ttl-del-confirm-warn\s*\{[^}]*overflow-wrap:\s*break-word/);

    const msgTtlIdx = appCss.indexOf(".msg-ttl {");
    assert.ok(msgTtlIdx >= 0, ".msg-ttl { must exist in app.css");
    const cssTail = appCss.slice(msgTtlIdx);
    assert.equal(cssTail.includes(":has("), false, "CSS after .msg-ttl { must not use :has()");
    assert.equal(cssTail.includes("color-mix("), false, "CSS after .msg-ttl { must not use color-mix()");

    for (const forbidden of [
      ".at(",
      "Object.hasOwn(",
      "structuredClone(",
      ".findLast(",
      ".toSorted(",
      "crypto.randomUUID(",
    ]) {
      assert.equal(appJs.includes(forbidden), false, `app.js must not use ${forbidden} (ES2021/Safari 15)`);
    }
  });
});
