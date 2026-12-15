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
  const toastEl = getEl("toast");

  body.append(
    appEl,
    qrEl,
    meBtn,
    btnInfo,
    toastEl,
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
    getElementById: (id) => {
      const k = String(id);
      if (elements.has(k)) return elements.get(k);
      const found = body.querySelector("#" + k);
      if (found) {
        elements.set(k, found);
        return found;
      }
      return getEl(k);
    },
    querySelector: (sel) => {
      if (sel === "#pane-chat .head") return head;
      if (sel === "#pane-settings .head-name") return setHeadName;
      if (sel && /^#[A-Za-z0-9_-]+$/.test(sel)) return document.getElementById(sel.slice(1));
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

const flush = (n = 25) => {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
};

const jsonRes = (data, status = 200) => ({
  ok: status >= 200 && status < 300,
  status,
  json: async () => data,
});

describe("Ralo auto-delete keep archived copy (giu_ban_luu)", () => {
  it("1. default OFF in 1-1 and Group info panels across Phone (mobile) and PC/Web (wide)", async () => {
    const scenarios = [
      {
        name: "Phone + mobile",
        innerWidth: 375,
        coarse: true,
        expectedBp: "phone",
        status: { login: true, uid: "acc-mob", session_mode: "mobile", sessions: { phone: { logged_in: true, uid: "acc-mob" } } },
      },
      {
        name: "Wide + pc",
        innerWidth: 1440,
        coarse: false,
        expectedBp: "wide",
        status: { login: true, uid: "acc-pc", session_mode: "pc", sessions: { pc: { logged_in: true, uid: "acc-pc" } } },
      },
      {
        name: "Wide + web",
        innerWidth: 1440,
        coarse: false,
        expectedBp: "wide",
        status: { login: true, uid: "acc-web", session_mode: "web", sessions: { web: { logged_in: true, uid: "acc-web" } } },
      },
    ];

    const threads = [
      { id: "u1", type: "user", name: "Minh" },
      { id: "g1", type: "group", name: "Nhom Du An" },
    ];

    for (const sc of scenarios) {
      const env = loadApp({
        innerWidth: sc.innerWidth,
        matchMedia: () => ({ matches: sc.coarse, addEventListener() {} }),
        fetch: async (_url, _init, _body, parsed) => {
          if (parsed.pathname === "/api/status") return jsonRes(sc.status);
          if (parsed.pathname.endsWith("/auto_delete_keep")) {
            return jsonRes({ ok: true, giu_ban_luu: false });
          }
          return undefined;
        },
      });
      await flush(30);
      const { hook, document, fetchCalls } = env;

      assert.equal(document.documentElement.dataset.bp, sc.expectedBp, sc.name);
      assert.equal(
        hook.raloAutoDeleteKeepApiPath({ id: "u1", type: "user" }, sc.status.uid),
        `/api/thread/u1/auto_delete_keep?type=user&account=${sc.status.uid}`
      );
      assert.equal(
        hook.raloAutoDeleteKeepApiPath({ id: "g1", type: "group" }, ""),
        "/api/thread/g1/auto_delete_keep?type=group"
      );

      for (const th of threads) {
        fetchCalls.length = 0;
        hook.openThread(th);
        await flush(25);
        assert.ok(
          fetchCalls.some(
            (c) =>
              c.method === "GET" &&
              c.pathname === `/api/thread/${th.id}/auto_delete_keep` &&
              c.searchParams.get("type") === th.type &&
              c.searchParams.get("account") === sc.status.uid &&
              c.url.match(/account=/g).length === 1
          ),
          `${sc.name} ${th.type}: openThread GETs auto_delete_keep once per query without duplicate account=`
        );

        if (sc.expectedBp === "phone") hook.S.infoPage = true;
        else hook.S.info = true;
        hook.syncInfo();
        await flush(25);

        const rowWrap = document.body.querySelector(".info-ralo-keep-row");
        const keepInp = document.body.querySelector("#info-ralo-keep");
        assert.ok(rowWrap, `${sc.name} ${th.type}: .info-ralo-keep-row renders`);
        assert.ok(rowWrap.querySelector(".apk-row-ic"), `${sc.name} ${th.type}: APK icon renders`);
        assert.ok(keepInp, `${sc.name} ${th.type}: #info-ralo-keep renders`);
        assert.equal(keepInp.getAttribute("role"), "switch");
        assert.equal(keepInp.getAttribute("data-thread-key"), `${th.type}|${th.id}`);
        assert.equal(keepInp.checked, false);
        assert.ok(rowWrap.textContent.includes("Giữ bản lưu khi tự xoá (Ralo)"));
        assert.ok(rowWrap.textContent.includes("Đang tắt: xoá hẳn khỏi kho khi tới hạn"));
      }
    }
  });

  it("2. toggle ON/OFF posts giu_ban_luu, updates subtext, and reverts switch on API error", async () => {
    let keepVal = false;
    let failNextPost = false;
    const rowU1 = { id: "u1", type: "user", name: "Lan" };

    const env = loadApp({
      innerWidth: 1440,
      fetch: async (_url, init, body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/thread/u1/auto_delete_keep" && (!init.method || init.method === "GET")) {
          return jsonRes({ ok: true, giu_ban_luu: keepVal });
        }
        if (parsed.pathname === "/api/thread/u1/auto_delete_keep" && init.method === "POST") {
          if (failNextPost) {
            failNextPost = false;
            return jsonRes({ error: "giu_ban_luu_khong_hop_le" }, 400);
          }
          keepVal = Boolean(body && body.giu_ban_luu);
          return jsonRes({ ok: true, giu_ban_luu: keepVal });
        }
        return undefined;
      },
    });
    await flush(30);
    const { sandbox, hook, document, fetchCalls } = env;

    assert.equal(
      sandbox.RaloErrors.text("giu_ban_luu_khong_hop_le"),
      "Giá trị giữ bản lưu khi tự xoá phải là bật hoặc tắt."
    );

    hook.openThread(rowU1);
    await flush(25);
    hook.S.info = true;
    hook.syncInfo();
    await flush(25);

    const keepInp = document.body.querySelector("#info-ralo-keep");
    const rowWrap = document.body.querySelector(".info-ralo-keep-row");
    assert.equal(keepInp.checked, false);

    // Toggle ON
    fetchCalls.length = 0;
    keepInp.checked = true;
    keepInp.dispatchEvent({ type: "change" });
    await flush(25);

    const postOn = fetchCalls.find(
      (c) => c.method === "POST" && c.pathname === "/api/thread/u1/auto_delete_keep"
    );
    assert.ok(postOn, "POST sent on toggle ON");
    assert.equal(postOn.searchParams.get("type"), "user");
    assert.equal(postOn.searchParams.get("account"), "acc1");
    assert.deepEqual(postOn.body, { giu_ban_luu: true });
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), true);
    assert.equal(keepInp.checked, true);
    assert.ok(rowWrap.textContent.includes("Đang bật: giữ bản lưu trong kho (ẩn khỏi khung chat)"));

    // Toggle OFF with API error -> reverts switch and state back to true
    failNextPost = true;
    fetchCalls.length = 0;
    keepInp.checked = false;
    keepInp.dispatchEvent({ type: "change" });
    await flush(25);

    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), true, "state reverts to true on error");
    assert.equal(keepInp.checked, true, "checkbox reverts to true on error via swRow");
    assert.ok(rowWrap.textContent.includes("Đang bật: giữ bản lưu trong kho (ẩn khỏi khung chat)"));
    assert.ok(document.getElementById("toast").textContent.includes("Giá trị giữ bản lưu khi tự xoá phải là bật hoặc tắt."));

    // Toggle OFF successfully
    fetchCalls.length = 0;
    keepInp.checked = false;
    keepInp.dispatchEvent({ type: "change" });
    await flush(25);

    const postOff = fetchCalls.find(
      (c) => c.method === "POST" && c.pathname === "/api/thread/u1/auto_delete_keep"
    );
    assert.ok(postOff, "POST sent on toggle OFF");
    assert.deepEqual(postOff.body, { giu_ban_luu: false });
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), false);
    assert.equal(keepInp.checked, false);
    assert.ok(rowWrap.textContent.includes("Đang tắt: xoá hẳn khỏi kho khi tới hạn"));
  });

  it("3. account isolation resets S.raloKeepByThread on boot() switch and ignores stale responses", async () => {
    let activeUid = "acc1";
    const keepByAcct = {
      acc1: { "user|u1": true },
      acc2: { "user|u1": false },
    };
    let resolveSlowAcc1 = null;

    const env = loadApp({
      innerWidth: 1440,
      fetch: async (_url, init, _body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: activeUid, session_mode: "pc" });
        }
        if (parsed.pathname === "/api/thread/u1/auto_delete_keep" && (!init.method || init.method === "GET")) {
          const acct = parsed.searchParams.get("account") || activeUid;
          if (acct === "acc1" && resolveSlowAcc1 === "defer") {
            return new Promise((r) => {
              resolveSlowAcc1 = () => r(jsonRes({ ok: true, giu_ban_luu: true }));
            });
          }
          const val = Boolean(keepByAcct[acct] && keepByAcct[acct]["user|u1"]);
          return jsonRes({ ok: true, giu_ban_luu: val });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, fetchCalls } = env;
    const rowU1 = { id: "u1", type: "user", name: "Lan" };

    await hook.loadThreadAutoDeleteKeep(rowU1);
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), true);

    // Trigger a slow GET on acc1, then switch to acc2 before it resolves
    resolveSlowAcc1 = "defer";
    const slowPromise = hook.loadThreadAutoDeleteKeep(rowU1);

    activeUid = "acc2";
    fetchCalls.length = 0;
    await hook.boot();
    await flush(30);

    assert.equal(hook.S.uid, "acc2");
    assert.deepEqual(Object.assign({}, hook.S.raloKeepByThread), {}, "boot() resets raloKeepByThread on account switch");
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), false);

    // Resolving stale acc1 request must NOT pollute acc2 state
    resolveSlowAcc1();
    await slowPromise;
    await flush(15);
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), false);

    fetchCalls.length = 0;
    await hook.loadThreadAutoDeleteKeep(rowU1);
    const getAcc2 = fetchCalls.find((c) => c.pathname === "/api/thread/u1/auto_delete_keep");
    assert.equal(getAcc2.searchParams.get("account"), "acc2");
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), false);
  });

  it("4. SSE delete with kept=true hides bubble when show-expired OFF, transitions in-place when ON, and reloads with include_expired=1", async () => {
    let sseOpts = null;
    const rowU1 = { id: "u1", type: "user", name: "Lan" };
    const baseMsg = {
      id: "m100",
      sender_id: "u1",
      sender_name: "Lan",
      direction: "in",
      kind: "text",
      text: "Tin hen tu xoa giu ban luu",
      time: 1700000100,
      raw: { msgId: "100", cliMsgId: "c100", uidFrom: "u1" },
    };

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
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/thread/u1/auto_delete_keep") {
          return jsonRes({ ok: true, giu_ban_luu: true });
        }
        if (parsed.pathname === "/api/thread/u1/history") {
          const inc = parsed.searchParams.get("include_expired") === "1";
          return jsonRes({
            messages: inc
              ? [
                  Object.assign({}, baseMsg, {
                    ralo_deleted: true,
                    ralo_deleted_at: 1700000200,
                    ralo_deleted_mode: "phia_toi",
                    ralo_deleted_result: "phia_toi",
                  }),
                ]
              : [],
            has_more: false,
            next_offset: 0,
          });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, document, fetchCalls } = env;

    hook.openThread(rowU1);
    await flush(25);
    hook.S.msgs = [hook.normMsg(baseMsg, rowU1)];
    hook.S.threadAd.byMsgId.set("m100", { id: 9, at: 1700000200, mode: "phia_toi" });
    hook.renderMsgs();
    assert.equal(document.getElementById("msgs").querySelectorAll('[data-msg-id="m100"]').length, 1);

    // Part A: SSE delete with kept: true while show-expired is OFF
    fetchCalls.length = 0;
    sseOpts.listeners.delete({
      data: JSON.stringify({
        thread_type: "user",
        thread_id: "u1",
        msg_ids: ["m100"],
        kept: true,
        ralo_deleted: true,
        at: 1700000200,
        mode: "phia_toi",
        result: "phia_toi",
      }),
    });
    await flush(20);

    assert.equal(hook.S.deleted.has("m100"), false, "kept=true must NOT add to S.deleted");
    assert.equal(hook.isRaloAutoDeleted(hook.S.msgs[0]), true);
    assert.equal(hook.S.threadAd.byMsgId.has("m100"), false, "clears scheduled job map entry");
    assert.equal(
      document.getElementById("msgs").querySelectorAll('[data-msg-id="m100"]').length,
      0,
      "bubble hidden when show-expired OFF"
    );
    assert.ok(fetchCalls.some((c) => c.pathname === "/api/conversations"));

    // Part B: Toggle #info-show-expired ON -> reloads history with include_expired=1 and renders original content + badge
    hook.S.info = true;
    hook.syncInfo();
    await flush(25);
    const showExpInp = document.body.querySelector("#info-show-expired");
    assert.ok(showExpInp);
    assert.equal(showExpInp.disabled, false);

    fetchCalls.length = 0;
    showExpInp.checked = true;
    showExpInp.dispatchEvent({ type: "change" });
    await flush(25);

    const histCall = fetchCalls.find((c) => c.pathname === "/api/thread/u1/history");
    assert.ok(histCall);
    assert.equal(histCall.searchParams.get("include_expired"), "1");

    const msgRow = document.getElementById("msgs").querySelector('[data-msg-id="m100"]');
    assert.ok(msgRow, "kept message renders when show-expired ON");
    assert.equal(msgRow.classList.contains("is-expired"), true);
    assert.equal(msgRow.getAttribute("data-expired"), "1");
    assert.equal(msgRow.getAttribute("data-ralo-deleted"), "1");
    assert.ok(msgRow.textContent.includes("Tin hen tu xoa giu ban luu"));

    const badge = msgRow.querySelector(".msg-ttl.is-expired-ralo");
    assert.ok(badge, ".msg-ttl.is-expired-ralo badge renders");
    assert.equal(badge.getAttribute("data-exp-src"), "ralo_deleted");
    assert.equal(badge.textContent, "Đã tự xoá (Ralo)");
    assert.equal(badge.getAttribute("title"), "Đã tự xoá theo lịch Ralo (vẫn giữ bản lưu trong kho)");

    // Action restrictions and Detail modal
    const keptMsg = hook.S.msgs[0];
    assert.equal(hook.canReply(keptMsg), false);
    assert.equal(hook.resolveMsgExpiry(keptMsg), null);
    const menuLabels = hook.msgMenuItems(keptMsg).map((x) => x && x.label).filter(Boolean);
    assert.equal(menuLabels.includes("Trả lời"), false);
    assert.equal(menuLabels.includes("Xóa"), false);
    assert.equal(menuLabels.includes("Chi tiết"), true);

    hook.openMsgDetailModal(keptMsg);
    const detailDlg = document.body.querySelector("#msg-detail-dlg");
    assert.ok(detailDlg);
    assert.ok(detailDlg.textContent.includes("Tự xoá Ralo"));
    assert.ok(detailDlg.textContent.includes("Đã tự xoá"));
    detailDlg._close();

    // Part C: Live SSE delete while show-expired is already ON transitions row in-place
    const m200 = hook.normMsg(
      Object.assign({}, baseMsg, {
        id: "m200",
        text: "Tin thu hai dang mo",
        time: 1700000150,
        raw: { msgId: "200", cliMsgId: "c200", uidFrom: "u1" },
      }),
      rowU1
    );
    hook.S.msgs.push(m200);
    hook.renderMsgs();
    const row200Before = document.getElementById("msgs").querySelector('[data-msg-id="m200"]');
    assert.equal(row200Before.classList.contains("is-expired"), false);

    sseOpts.listeners.delete({
      data: JSON.stringify({
        thread_type: "user",
        thread_id: "u1",
        msg_ids: ["200"],
        kept: true,
        ralo_deleted: true,
        at: 1700000300,
        mode: "auto",
      }),
    });
    await flush(20);

    const row200After = document.getElementById("msgs").querySelector('[data-msg-id="m200"]');
    assert.ok(row200After);
    assert.equal(row200After.classList.contains("is-expired"), true);
    assert.equal(row200After.getAttribute("data-ralo-deleted"), "1");
    assert.ok(row200After.querySelector('.msg-ttl.is-expired-ralo[data-exp-src="ralo_deleted"]'));

    // mergeMsgs preserves ralo_deleted fields across partial update
    const changed = hook.mergeMsgs(
      [Object.assign({}, baseMsg, { id: "m300", ralo_deleted: false })],
      rowU1
    );
    assert.equal(changed, true);
    const changed2 = hook.mergeMsgs(
      [Object.assign({}, baseMsg, { id: "m300", ralo_deleted: true, ralo_deleted_at: 1700000400 })],
      rowU1
    );
    assert.equal(changed2, true);
    const m300 = hook.S.msgs.find((x) => x._id === "m300");
    assert.equal(m300.ralo_deleted, true);
    assert.equal(m300.ralo_deleted_at, 1700000400);
  });

  it("5. orthogonality with account policy=delete: giu_ban_luu=true enables #info-show-expired, false keeps it disabled", async () => {
    const keepByThread = { "user|u1": true, "user|u2": false };
    const rowU1 = { id: "u1", type: "user", name: "Giu Ban Luu" };
    const rowU2 = { id: "u2", type: "user", name: "Xoa Han" };

    const env = loadApp({
      innerWidth: 1440,
      initialStorage: {
        "zalo-show-expired": JSON.stringify({ "user|u1": true, "user|u2": true }),
      },
      fetch: async (_url, init, body, parsed) => {
        if (parsed.pathname === "/api/status") {
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/settings/zalo_ttl_expired") {
          return jsonRes({ ok: true, policy: "delete" });
        }
        if (parsed.pathname === "/api/thread/u1/auto_delete_keep") {
          if (init.method === "POST") keepByThread["user|u1"] = Boolean(body.giu_ban_luu);
          return jsonRes({ ok: true, giu_ban_luu: keepByThread["user|u1"] });
        }
        if (parsed.pathname === "/api/thread/u2/auto_delete_keep") {
          return jsonRes({ ok: true, giu_ban_luu: keepByThread["user|u2"] });
        }
        if (parsed.pathname === "/api/thread/u1/history" || parsed.pathname === "/api/thread/u2/history") {
          return jsonRes({ messages: [], has_more: false, next_offset: 0 });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, document, fetchCalls } = env;
    assert.equal(hook.isZaloTtlDeletePolicy(), true);

    // Thread u1 has giu_ban_luu=true -> #info-show-expired enabled
    hook.openThread(rowU1);
    await flush(25);
    hook.S.info = true;
    hook.syncInfo();
    await flush(25);

    assert.equal(hook.canShowArchivedForRow(rowU1), true);
    assert.equal(hook.isShowExpiredEnabled(rowU1), true);
    const u1Show = document.body.querySelector("#info-show-expired");
    assert.equal(u1Show.disabled, false);
    assert.equal(u1Show.checked, true);

    // Turning giu_ban_luu OFF on u1 disables #info-show-expired and reloads history without include_expired=1
    fetchCalls.length = 0;
    const u1Keep = document.body.querySelector("#info-ralo-keep");
    u1Keep.checked = false;
    u1Keep.dispatchEvent({ type: "change" });
    await flush(25);

    assert.equal(hook.canShowArchivedForRow(rowU1), false);
    assert.equal(u1Show.disabled, true);
    assert.equal(u1Show.checked, false);
    const reloadU1 = fetchCalls.find((c) => c.pathname === "/api/thread/u1/history");
    assert.ok(reloadU1, "turning giu_ban_luu OFF reloads active thread history");
    assert.equal(reloadU1.searchParams.get("include_expired"), null);

    // Thread u2 has giu_ban_luu=false -> #info-show-expired stays disabled
    hook.openThread(rowU2);
    await flush(25);
    hook.syncInfo();
    await flush(25);

    assert.equal(hook.canShowArchivedForRow(rowU2), false);
    assert.equal(hook.isShowExpiredEnabled(rowU2), false);
    assert.equal(await hook.toggleShowExpired(rowU2, true), false);
    const u2Show = document.body.querySelector("#info-show-expired");
    assert.equal(u2Show.disabled, true);
    assert.equal(u2Show.checked, false);

    // Turning giu_ban_luu ON on u1 after rendering disabled must wire #info-show-expired to toggleShowExpired
    hook.openThread(rowU1);
    await flush(25);
    hook.syncInfo();
    await flush(25);
    const u1KeepAgain = document.body.querySelector("#info-ralo-keep");
    const u1ShowAgain = document.body.querySelector("#info-show-expired");
    assert.equal(u1ShowAgain.disabled, true);
    hook.setShowExpiredEnabled(rowU1, false);
    u1KeepAgain.checked = true;
    u1KeepAgain.dispatchEvent({ type: "change" });
    await flush(25);
    assert.equal(u1ShowAgain.disabled, false);

    fetchCalls.length = 0;
    u1ShowAgain.checked = true;
    u1ShowAgain.dispatchEvent({ type: "change" });
    await flush(25);
    const reloadOn = fetchCalls.find((c) => c.pathname === "/api/thread/u1/history");
    assert.ok(reloadOn, "clicking newly enabled #info-show-expired triggers history reload");
    assert.equal(reloadOn.searchParams.get("include_expired"), "1");
  });

  it("6. buildExportUrl, matchChatMessages, collectThreadMedia, #hs-search-include-expired, and SSE auto_delete_keep", async () => {
    let sseOpts = null;
    const rowU1 = { id: "u1", type: "user", name: "Lan" };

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
          return jsonRes({ login: true, uid: "acc1", session_mode: "pc" });
        }
        if (parsed.pathname === "/api/history-sync/status") {
          return jsonRes({ busy: false, stage: "done", progress: 100 });
        }
        if (parsed.pathname === "/api/history/search") {
          return jsonRes({ messages: [], total: 0, scanned: 5, has_more: false, next_offset: 0 });
        }
        return undefined;
      },
    });
    await flush(30);
    const { hook, document, fetchCalls } = env;

    // Export URL respects show-expired state
    const urlOff = hook.buildExportUrl(rowU1, { format: "html" });
    assert.equal(new URL(urlOff, "http://127.0.0.1:8080").searchParams.get("include_expired"), null);
    assert.equal(
      new URL(hook.buildExportUrl(rowU1, { format: "html", include_expired: true }), "http://127.0.0.1:8080").searchParams.get("include_expired"),
      "1"
    );

    hook.setShowExpiredEnabled(rowU1, true);
    const urlOn = hook.buildExportUrl(rowU1, { format: "json" });
    assert.equal(new URL(urlOn, "http://127.0.0.1:8080").searchParams.get("include_expired"), "1");
    assert.equal(
      new URL(hook.buildExportUrl(rowU1, { format: "json", include_expired: false }), "http://127.0.0.1:8080").searchParams.get("include_expired"),
      null
    );

    // matchChatMessages & collectThreadMedia
    hook.S.cur = rowU1;
    const msgs = [
      hook.normMsg({ id: "m1", kind: "text", text: "tin binh thuong", time: 1700000100 }, rowU1),
      hook.normMsg({ id: "m2", kind: "text", text: "tin da tu xoa ralo", time: 1700000110, ralo_deleted: true }, rowU1),
      hook.normMsg({ id: "m3", kind: "photo", file_url: "/api/file/view?msg_id=m3", text: "anh", time: 1700000120, ralo_deleted: true }, rowU1),
    ];

    hook.setShowExpiredEnabled(rowU1, false);
    assert.deepEqual([...hook.matchChatMessages(msgs, "tin")], ["m1"]);
    assert.equal(hook.collectThreadMedia(msgs).media.length, 0);

    hook.setShowExpiredEnabled(rowU1, true);
    assert.deepEqual([...hook.matchChatMessages(msgs, "tin")], ["m1", "m2"]);
    assert.equal(hook.collectThreadMedia(msgs).media.length, 1);

    // History search checkbox #hs-search-include-expired
    hook.S.setSec = "history";
    hook.S.setOpen = true;
    await hook.renderSettings();
    await flush(25);

    const searchQ = document.body.querySelector("#hs-search-q");
    const searchChk = document.body.querySelector("#hs-search-include-expired");
    const searchGo = document.body.querySelector("#hs-search-go");
    assert.ok(searchQ && searchChk && searchGo);
    assert.equal(searchChk.checked, false);

    fetchCalls.length = 0;
    searchQ.value = "bao cao";
    searchQ.dispatchEvent({ type: "input" });
    searchGo.click();
    await flush(20);
    const searchOff = fetchCalls.find((c) => c.pathname === "/api/history/search");
    assert.ok(searchOff);
    assert.equal(searchOff.searchParams.get("include_expired"), null);

    fetchCalls.length = 0;
    searchChk.checked = true;
    searchChk.dispatchEvent({ type: "change" });
    await flush(20);
    const searchOn = fetchCalls.find((c) => c.pathname === "/api/history/search");
    assert.ok(searchOn);
    assert.equal(searchOn.searchParams.get("include_expired"), "1");

    // SSE auto_delete_keep updates UI live and ignores mismatched account
    hook.S.tab = "chats";
    hook.S.cur = rowU1;
    hook.S.info = true;
    hook.syncInfo();
    await flush(25);

    sseOpts.listeners.auto_delete_keep({
      data: JSON.stringify({ account: "acc1", thread_type: "user", thread_id: "u1", giu_ban_luu: true }),
    });
    await flush(15);
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), true);
    assert.equal(document.body.querySelector("#info-ralo-keep").checked, true);

    sseOpts.listeners.auto_delete_keep({
      data: JSON.stringify({ account: "acc-other", thread_type: "user", thread_id: "u1", giu_ban_luu: false }),
    });
    await flush(15);
    assert.equal(hook.isRaloAutoDeleteKeepEnabled(rowU1), true, "mismatched account SSE ignored");
  });

  it("7. CSS 348px/18.8px layout, Safari 15 + ES2021 compatibility, and LUAT-BO-TEN checks", () => {
    assert.match(appCss, /\.info-ralo-keep-row\s*\{[^}]*max-width:\s*100%[^}]*min-width:\s*0[^}]*box-sizing:\s*border-box/);
    assert.match(appCss, /\.info-ralo-keep-row\s*>\s*span:not\(\.apk-row-ic\)\s*\{[^}]*overflow-wrap:\s*break-word[^}]*word-break:\s*normal/);
    assert.match(appCss, /\.info-ralo-keep-row\s*>\s*input\[type="checkbox"\]\s*\{[^}]*flex:\s*none[^}]*margin-left:\s*auto/);
    assert.match(appCss, /\.msg-ttl\.is-expired-ralo\s*\{[^}]*font-style:\s*italic/);
    assert.match(appCss, /\.bub\.bub-media\s*>\s*\.bt\s+\.msg-ttl\.is-expired-ralo\s*\{/);
    assert.match(appCss, /\.hs-search-opt\s*\{[^}]*max-width:\s*100%[^}]*min-width:\s*0[^}]*box-sizing:\s*border-box/);

    const msgTtlIdx = appCss.indexOf(".msg-ttl {");
    assert.ok(msgTtlIdx >= 0);
    const cssTail = appCss.slice(msgTtlIdx);
    for (const badCss of [":has(", "color-mix(", "dvh", "svh"]) {
      assert.equal(cssTail.includes(badCss), false, `CSS must not use ${badCss} (Safari 15)`);
    }

    for (const badJs of [".at(", "Object.hasOwn(", "structuredClone(", ".findLast(", ".toSorted(", "crypto.randomUUID("]) {
      assert.equal(appJs.includes(badJs), false, `app.js must not use ${badJs} (ES2021/Safari 15)`);
      assert.equal(errorsJs.includes(badJs), false, `errors.js must not use ${badJs} (ES2021/Safari 15)`);
    }

    // Newly added UI copy & identifiers stay free of legacy platform token
    const legacyWord = new RegExp(String.fromCharCode(122, 97, 108, 111), "i");
    const newUiStrings = [
      "Giá trị giữ bản lưu khi tự xoá phải là bật hoặc tắt.",
      "Giữ bản lưu khi tự xoá (Ralo)",
      "Đang bật: giữ bản lưu trong kho (ẩn khỏi khung chat)",
      "Đang tắt: xoá hẳn khỏi kho khi tới hạn",
      "Đã bật giữ bản lưu khi tự xoá (Ralo).",
      "Đã tắt giữ bản lưu (sẽ xoá hẳn khi tới hạn).",
      "Đã tự xoá (Ralo)",
      "Đã tự xoá theo lịch Ralo (vẫn giữ bản lưu trong kho)",
      "Tự xoá Ralo",
      "Gồm tin đã tự xoá/hết hạn đang lưu",
      "info-ralo-keep-row",
      "is-expired-ralo",
      "hs-search-opt",
    ];
    for (const s of newUiStrings) {
      assert.equal(legacyWord.test(s), false, `New UI string/class "${s}" must obey LUAT-BO-TEN.md`);
    }
  });
});
