// Kiểm thử BỔ SUNG 2: Dịch vụ ngay trong khung chat (panel hội thoại, menu tin nhắn ⋯, gợi ý lệnh /, xác nhận tác dụng phụ)
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const appSrc = read("static/zalo/app.js");
const svcRs = read("src/rest/svc.rs");
const svcActions = read("src/rest/svc_actions.txt").trim().split(/\s+/);
const svcCatalog = JSON.parse(read("src/rest/svc_catalog.json"));
const svcKiemChung = JSON.parse(read("src/rest/svc_kiem_chung.json"));

function kiemChungState(raw, action, isManual) {
  if (isManual) return "manual";
  const entry = raw[action];
  const val = typeof entry === "string" ? entry : (entry && typeof entry.status === "string" ? entry.status : null);
  if (val === "da_kiem_chung" || val === "verified") return "da_kiem_chung";
  if (val === "noi_san") return "noi_san";
  if (val === "moi_lam") return "moi_lam";
  if (val === "zalo_404_bo") return "zalo_404_bo";
  if (val === "co_tac_dung_chua_kiem") return "co_tac_dung_chua_kiem";
  if (val === "manual") return "manual";
  if (typeof val === "string" && val.startsWith("loi_")) return val;
  return "chua_kiem_chung";
}

function synthesizeFields(meta) {
  if (Array.isArray(meta.fields) && meta.fields.length > 0) {
    return meta.fields;
  }
  const zca = meta.zca && typeof meta.zca === "object" ? meta.zca : null;
  if (!zca) return [];
  const synthesized = [];
  if (Array.isArray(zca.args)) {
    for (const arg of zca.args) {
      if (!arg || typeof arg.name !== "string") continue;
      const desc = String(arg.description || "").trim();
      const typ = String(arg.type || "").trim();
      const label = desc || (typ ? `${arg.name} (${typ})` : arg.name);
      synthesized.push({ key: arg.name, label, required: !!arg.required });
    }
  }
  if (zca.mode === "raw" && !zca.builder) {
    synthesized.push({ key: "params", label: "Tham số JSON (params)", required: true });
  }
  return synthesized;
}

function buildCatalogPayload() {
  const implMatch = svcRs.match(/pub\(super\)\s+const\s+IMPLEMENTED\s*:\s*&\[&str\]\s*=\s*&\[([^\]]+)\]/);
  assert.ok(implMatch, "Tìm thấy IMPLEMENTED trong src/rest/svc.rs");
  const implemented = new Set([...implMatch[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]));

  const kiemChungMap = {};
  const kiemChungMeta = {};
  const counts = { da_kiem_chung: 0, noi_san: 0, moi_lam: 0, chua_kiem_chung: 0, co_tac_dung_chua_kiem: 0, manual: 0, zalo_404_bo: 0, loi: 0 };

  const services = svcActions.map((action) => {
    const meta = svcCatalog[action] || {};
    const supported = implemented.has(action);
    const manualReason = typeof meta.manual === "string" ? meta.manual : null;
    const kcState = kiemChungState(svcKiemChung, action, manualReason !== null);

    if (kcState === "manual") counts.manual++;
    else if (kcState === "da_kiem_chung") counts.da_kiem_chung++;
    else if (kcState === "noi_san") counts.noi_san++;
    else if (kcState === "moi_lam") counts.moi_lam++;
    else if (kcState === "zalo_404_bo") counts.zalo_404_bo++;
    else if (kcState === "co_tac_dung_chua_kiem") counts.co_tac_dung_chua_kiem++;
    else if (kcState.startsWith("loi_")) counts.loi++;
    else counts.chua_kiem_chung++;

    kiemChungMap[action] = kcState;
    if (svcKiemChung[action] && typeof svcKiemChung[action] === "object") {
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
      fields: synthesizeFields(meta),
      thread: meta.thread || "none",
      danger: !!meta.danger,
      body_unverified: false,
      pc: null,
      reason: supported ? "" : (manualReason || "Chưa triển khai trong Rust; thao tác này trả HTTP 501."),
    };
  });

  const groups = [...new Set(svcActions.map((a) => (svcCatalog[a] && svcCatalog[a].group) || "khac"))].map((id) => ({
    id,
    label: id,
  }));

  return {
    services,
    counts: {
      total: services.length,
      supported: implemented.size,
      manual: services.length - implemented.size,
      total_96: 0,
      kiem_chung: kiemChungMap,
      kiem_chung_meta: kiemChungMeta,
      kiem_chung_counts: counts,
    },
    groups,
    zca: { apis: [] },
    ui: {},
  };
}

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  function matchSingleSelector(el, sel) {
    if (!el || el.nodeType !== 1) return false;
    let rest = sel.trim();
    if (!rest) return false;

    const attrMatches = [];
    rest = rest.replace(/\[([^\]]+)\]/g, (_m, inner) => {
      attrMatches.push(inner);
      return "";
    });

    const idMatches = [];
    rest = rest.replace(/#([A-Za-z0-9_-]+)/g, (_m, id) => {
      idMatches.push(id);
      return "";
    });

    const classMatches = [];
    rest = rest.replace(/\.([A-Za-z0-9_-]+)/g, (_m, cls) => {
      classMatches.push(cls);
      return "";
    });

    const tag = rest.trim();
    if (tag && el.tagName.toLowerCase() !== tag.toLowerCase()) return false;
    for (const id of idMatches) if (el.id !== id) return false;
    for (const cls of classMatches) if (!el.classList || !el.classList.contains(cls)) return false;
    for (const rawAttr of attrMatches) {
      const eq = rawAttr.indexOf("=");
      if (eq === -1) {
        if (!el.hasAttribute(rawAttr.trim())) return false;
      } else {
        const key = rawAttr.slice(0, eq).trim();
        let val = rawAttr.slice(eq + 1).trim();
        if ((val.startsWith('"') && val.endsWith('"')) || (val.startsWith("'") && val.endsWith("'"))) {
          val = val.slice(1, -1);
        }
        if (el.getAttribute(key) !== val) return false;
      }
    }
    return true;
  }

  function queryFrom(root, selector) {
    const out = [];
    const seen = new Set();
    for (const group of selector.split(",")) {
      const parts = group.trim().split(/\s+/).filter(Boolean);
      if (!parts.length) continue;
      let candidates = [];
      const walkAll = (node) => {
        for (const c of node.children || []) {
          if (c.nodeType === 1) candidates.push(c);
          if (c.children) walkAll(c);
        }
      };
      walkAll(root);

      let matched = candidates.filter((el) => matchSingleSelector(el, parts[0]));
      for (let i = 1; i < parts.length; i++) {
        const next = [];
        for (const anc of matched) {
          const desc = [];
          const walkDesc = (node) => {
            for (const c of node.children || []) {
              if (c.nodeType === 1) desc.push(c);
              if (c.children) walkDesc(c);
            }
          };
          walkDesc(anc);
          for (const d of desc) if (matchSingleSelector(d, parts[i])) next.push(d);
        }
        matched = next;
      }
      for (const el of matched) {
        if (!seen.has(el)) {
          seen.add(el);
          out.push(el);
        }
      }
    }
    return out;
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let text = "";

    const attachChild = (c) => {
      if (!c) return;
      if (c.parentNode && Array.isArray(c.parentNode.children)) {
        const i = c.parentNode.children.indexOf(c);
        if (i >= 0) c.parentNode.children.splice(i, 1);
      }
      c.parentNode = el;
      c.parentElement = el;
    };

    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: new Proxy({}, {
        get(_t, prop) {
          if (typeof prop !== "string") return undefined;
          const attrName = "data-" + prop.replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
          return Object.prototype.hasOwnProperty.call(attrs, attrName) ? attrs[attrName] : undefined;
        },
        set(_t, prop, val) {
          if (typeof prop !== "string") return true;
          const attrName = "data-" + prop.replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
          attrs[attrName] = String(val);
          return true;
        },
      }),
      children,
      get childNodes() { return children; },
      listeners,
      parentElement: null,
      parentNode: null,
      type: "",
      value: "",
      checked: false,
      disabled: false,
      files: [],
      isContentEditable: id === "msg-in",
      isConnected: true,
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
        },
        contains(x) { return classes.has(x); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return Object.prototype.hasOwnProperty.call(attrs, "hidden") && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; elements.set(s, el); }
        else if (k === "class") el.className = s;
        else if (k === "type") el.type = s;
        else if (k === "value") el.value = s;
        else if (k === "disabled") el.disabled = true;
        else if (k === "checked") el.checked = true;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "disabled") el.disabled = false;
        if (k === "checked") el.checked = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        let defaultPrevented = false;
        const evt = {
          target: el,
          currentTarget: el,
          preventDefault() { defaultPrevented = true; },
          stopPropagation() {},
          get defaultPrevented() { return defaultPrevented; },
          ...e,
        };
        for (const fn of listeners[evt.type] || []) fn.call(el, evt);
        return evt;
      },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) { for (const x of [...c.children]) { attachChild(x); children.push(x); } c.children.length = 0; return c; }
        attachChild(c);
        children.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        const list = c.nodeType === 11 ? [...c.children] : [c];
        if (c.nodeType === 11) c.children.length = 0;
        let idx = ref ? children.indexOf(ref) : -1;
        if (idx < 0) idx = children.length;
        for (const node of list) {
          attachChild(node);
          children.splice(idx++, 0, node);
        }
        return c;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) {
          children.splice(idx, 1);
          c.parentNode = null;
          c.parentElement = null;
        }
        return c;
      },
      prepend(...cs) {
        const flat = cs.flat().filter((c) => c != null && c !== false);
        for (let i = flat.length - 1; i >= 0; i--) {
          const c = flat[i];
          if (c.nodeType) { attachChild(c); children.unshift(c); }
          else children.unshift({ nodeType: 3, textContent: String(c), nodeValue: String(c), parentNode: el });
        }
      },
      after(...cs) {
        if (!el.parentNode || !Array.isArray(el.parentNode.children)) return;
        const p = el.parentNode;
        const idx = p.children.indexOf(el);
        if (idx < 0) return;
        let insertAt = idx + 1;
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : { nodeType: 3, textContent: String(c), nodeValue: String(c) };
          node.parentNode = p;
          node.parentElement = p;
          p.children.splice(insertAt++, 0, node);
        }
      },
      get firstChild() { return children[0] || null; },
      append(...cs) {
        for (const c of cs.flat()) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { for (const x of [...c.children]) { attachChild(x); children.push(x); } c.children.length = 0; }
          else if (c.nodeType) { attachChild(c); children.push(c); }
          else children.push({ nodeType: 3, textContent: String(c), nodeValue: String(c), parentNode: el });
        }
      },
      replaceChildren(...cs) {
        for (const c of children) { c.parentNode = null; c.parentElement = null; }
        children.length = 0;
        el.append(...cs);
      },
      replaceWith(next) {
        if (!next) return;
        if (el.id && next.id === el.id) elements.set(el.id, next);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const p = el.parentNode;
          const idx = p.children.indexOf(el);
          if (idx >= 0) {
            next.parentNode = p;
            next.parentElement = p;
            p.children.splice(idx, 1, next);
            el.parentNode = null;
            el.parentElement = null;
          }
        }
      },
      remove() {
        el.isConnected = false;
        if (el.id && elements.get(el.id) === el) elements.delete(el.id);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const i = el.parentNode.children.indexOf(el);
          if (i >= 0) el.parentNode.children.splice(i, 1);
        }
      },
      focus() { document.activeElement = el; },
      blur() {},
      click() { return el.dispatchEvent({ type: "click" }); },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c === target || (typeof c.contains === "function" && c.contains(target)));
      },
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchSingleSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) { return queryFrom(el, sel); },
      get textContent() {
        if (children.length) return children.map((c) => c.textContent || "").join("");
        return text;
      },
      set textContent(v) {
        text = String(v ?? "");
        children.length = 0;
        if (text) children.push({ nodeType: 3, textContent: text, nodeValue: text, parentNode: el });
      },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      getBoundingClientRect() { return { left: 0, top: 0, right: 0, bottom: 0, width: 0, height: 0 }; },
      setSelectionRange() {},
      scrollTo() {},
      [Symbol.for("nodejs.util.inspect.custom")]() {
        return `<${this.tagName.toLowerCase()}${this.id ? "#" + this.id : ""}${this.className ? "." + this.className.split(/\s+/).join(".") : ""}>`;
      },
    };
    if (id) elements.set(id, el);
    return el;
  }

  const body = makeEl("body", "body");
  const app = makeEl("app", "div");
  app.dataset.tab = "chats";
  app.dataset.pane = "list";
  body.append(app);

  // Rail + dịch vụ
  const rail = makeEl("rail", "nav");
  for (const tab of ["chats", "contacts", "calls", "watch", "services"]) {
    const rb = makeEl("", "button");
    rb.className = "rail-btn";
    rb.setAttribute("data-tab", tab);
    rail.append(rb);
  }
  app.append(rail);

  // Listcol (giữ cấu trúc $("q").parentElement.parentElement cho renderList())
  const listcol = makeEl("listcol", "section");
  const listHead = makeEl("", "div");
  const searchBar = makeEl("", "div");
  const searchWrap = makeEl("", "div");
  const qIn = makeEl("q", "input");
  searchWrap.append(qIn);
  searchBar.append(searchWrap, makeEl("btn-reload", "button"));
  listHead.append(makeEl("acc-quick-row", "div"), searchBar, makeEl("chips", "div"));
  listHead.querySelector = () => null;
  listcol.append(listHead, makeEl("list", "ul"), makeEl("list-foot", "div"));
  app.append(listcol);

  // Mainpane & pane-chat
  const mainpane = makeEl("mainpane", "main");
  const paneEmpty = makeEl("pane-empty", "div");
  paneEmpty.className = "pane on";
  const paneChat = makeEl("pane-chat", "div");
  paneChat.className = "pane";

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const headMain = makeEl("", "div");
  headMain.className = "head-main";
  headMain.append(makeEl("chat-name", "div"), makeEl("chat-sub", "div"));
  chatHead.append(
    makeEl("chat-back", "button"),
    makeEl("chat-av", "span"),
    headMain,
    makeEl("btn-chat-search", "button"),
    makeEl("btn-call", "button"),
    makeEl("btn-video", "button"),
    makeEl("btn-info", "button")
  );

  const msgsStage = makeEl("msgs-stage", "div");
  msgsStage.append(makeEl("msgs", "div"), makeEl("btn-scroll-bottom", "button"), makeEl("scroll-down-badge", "span"));

  const composer = makeEl("composer", "div");
  composer.className = "composer";
  const ctools = makeEl("", "div");
  ctools.className = "ctools";
  ctools.append(
    makeEl("btn-more", "button"),
    makeEl("btn-img", "button"),
    makeEl("btn-attach", "button"),
    makeEl("btn-sticker", "button"),
    makeEl("btn-rec", "button"),
    makeEl("btn-quickmsg", "button"),
    makeEl("btn-thread-svc", "button")
  );
  const cinput = makeEl("cinput-wrap", "div");
  cinput.className = "cinput";
  const stickers = makeEl("stickers", "div");
  stickers.hidden = true;
  const emoji = makeEl("emoji", "div");
  emoji.hidden = true;
  cinput.append(
    makeEl("btn-font", "button"),
    makeEl("msg-in", "div"),
    makeEl("btn-emoji", "button"),
    makeEl("btn-send", "button"),
    makeEl("btn-like", "button"),
    emoji,
    stickers
  );
  composer.append(makeEl("file-in", "input"), makeEl("img-in", "input"), ctools, cinput);

  paneChat.append(chatHead, makeEl("chat-notice", "div"), msgsStage, makeEl("selbar", "div"), composer);

  const paneSvc = makeEl("pane-services", "div");
  paneSvc.className = "pane";
  const svcHead = makeEl("", "header");
  svcHead.className = "head";
  svcHead.append(makeEl("svc-title", "div"), makeEl("svc-sub", "div"));
  paneSvc.append(svcHead, makeEl("svc-page", "div"));

  const paneContacts = makeEl("pane-contacts", "div");
  paneContacts.className = "pane";
  paneContacts.append(makeEl("contacts-page", "div"), makeEl("contacts-title", "div"));

  const paneCalls = makeEl("pane-calls", "div");
  paneCalls.className = "pane";
  paneCalls.append(makeEl("calls-page", "div"), makeEl("calls-sub", "div"));

  const paneWatch = makeEl("pane-watch", "div");
  paneWatch.className = "pane";
  paneWatch.append(makeEl("watch-page", "div"), makeEl("watch-sub", "div"));

  const paneSettings = makeEl("pane-settings", "div");
  paneSettings.className = "pane";
  const setHead = makeEl("", "header");
  setHead.className = "head";
  const setHeadName = makeEl("", "div");
  setHeadName.className = "head-name";
  setHead.append(setHeadName);
  paneSettings.append(setHead, makeEl("set-page", "div"));

  mainpane.append(paneEmpty, paneChat, paneContacts, paneCalls, paneWatch, paneSvc, paneSettings);
  app.append(mainpane, makeEl("info", "aside"), makeEl("vidwin", "aside"), makeEl("callcard", "aside"));

  for (const id of ["acc-quick", "me-btn", "btn-cog", "qr", "qr-again", "qr-back", "toast", "dot-chats", "dot-calls", "dot-watch"]) {
    const el = makeEl(id, "div");
    body.append(el);
  }

  const getEl = (id) => elements.get(String(id)) || null;

  const document = {
    body,
    documentElement: makeEl("html", "html"),
    activeElement: body,
    hidden: false,
    title: "",
    getElementById: (id) => elements.get(String(id)) || null,
    querySelector: (sel) => queryFrom(body, sel)[0] || null,
    querySelectorAll: (sel) => queryFrom(body, sel),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? ""), nodeValue: String(t ?? "") }),
    addEventListener(t, fn) { (docListeners.get(t) || docListeners.set(t, []).get(t)).push(fn); },
    removeEventListener(t, fn) { if (docListeners.has(t)) docListeners.set(t, docListeners.get(t).filter((f) => f !== fn)); },
    dispatchDocEvent(t, extra) {
      let defaultPrevented = false;
      const evt = { type: t, target: body, preventDefault() { defaultPrevented = true; }, get defaultPrevented() { return defaultPrevented; }, ...extra };
      for (const fn of docListeners.get(t) || []) fn(evt);
      return evt;
    },
  };

  return { document, getEl, elements };
}

function createHarness(options = {}) {
  const { document, getEl, elements } = createMockDom();
  const svcPosts = [];
  const allRequests = [];
  const confirmCalls = [];
  let confirmHandler = options.confirmHandler || (() => true);
  let svcResponder = options.svcResponder || ((action, body) => ({ ok: true, data: { ok: true, action, echo: body } }));
  const catalogPayload = buildCatalogPayload();
  let hookData = null;

  const origGetById = document.getElementById;
  document.getElementById = (id) => origGetById(id) || null;

  const fetch = async (url, init = {}) => {
    const method = (init.method || "GET").toUpperCase();
    const rawBody = typeof init.body === "string" ? init.body : null;
    let parsedBody = null;
    if (rawBody) {
      try { parsedBody = JSON.parse(rawBody); } catch (_e) { parsedBody = rawBody; }
    }
    const cleanUrl = String(url).split("?")[0];
    allRequests.push({ url: String(url), cleanUrl, method, body: parsedBody });

    if (cleanUrl === "/api/status" || cleanUrl === "/api/app/status") {
      return { ok: true, status: 200, json: async () => null };
    }
    if (cleanUrl === "/api/svc/catalog") {
      return { ok: true, status: 200, json: async () => JSON.parse(JSON.stringify(catalogPayload)) };
    }
    if (cleanUrl.startsWith("/api/svc/") && method === "POST") {
      const action = cleanUrl.slice("/api/svc/".length);
      svcPosts.push({ action, path: cleanUrl, method, body: parsedBody });
      if (action === "get_quick_message") {
        return { ok: true, status: 200, json: async () => ({ ok: true, data: options.quickMsgs || [{ id: "qm-1", keyword: "chao", title: "Xin chào!" }] }) };
      }
      if (action === "get_list_pin_topics") {
        return { ok: true, status: 200, json: async () => ({ ok: true, data: [] }) };
      }
      const resp = await svcResponder(action, parsedBody);
      return { ok: true, status: 200, json: async () => resp };
    }
    if (cleanUrl.includes("/history")) {
      return { ok: true, status: 200, json: async () => ({ messages: [], has_more: false }) };
    }
    if (cleanUrl.endsWith("/files")) {
      return { ok: true, status: 200, json: async () => ({ files: [] }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
  };

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    RegExp,
    Number,
    String,
    Boolean,
    Promise,
    Error,
    TypeError,
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
    CSS: { escape: (s) => String(s) },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document,
    window: null,
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch,
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", hash: "" },
    history: { replaceState() {} },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {},
    close() {},
    confirm: (msg) => {
      confirmCalls.push(String(msg));
      return Boolean(confirmHandler(String(msg)));
    },
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.runInNewContext(appSrc, sandbox, { filename: "static/zalo/app.js" });

  // Tránh network không cần thiết cho quick messages nếu test không đặt riêng
  if (hookData && hookData.S) {
    hookData.S.uid = "own-1";
    hookData.S.quickMsgsUid = "own-1";
    hookData.S.quickMsgs = options.quickMsgs || [
      { id: "qm-1", keyword: "chao", title: "Xin chào anh/chị!" },
    ];
  }

  return {
    sandbox,
    hook: hookData,
    document,
    getEl,
    elements,
    svcPosts,
    allRequests,
    confirmCalls,
    catalogPayload,
    setConfirmHandler(fn) { confirmHandler = fn; },
    setSvcResponder(fn) { svcResponder = fn; },
  };
}

async function flush() {
  for (let i = 0; i < 8; i++) await Promise.resolve();
}

const GROUP_THREAD = { id: "g-100", type: "group", name: "Nhóm Dự Án" };
const USER_THREAD = { id: "u-200", type: "user", name: "Minh" };

test("1. #btn-thread-svc giữ nguyên tab 'chats', lọc đúng dịch vụ nhóm vs 1-1 và đóng khi đổi hội thoại", async () => {
  const { hook, getEl } = createHarness();

  hook.openThread(GROUP_THREAD);
  await flush();
  assert.equal(hook.S.tab, "chats");

  getEl("btn-thread-svc").click();
  await flush();

  assert.equal(hook.S.tab, "chats", "Mở dịch vụ trong chat KHÔNG được chuyển sang tab 'services'");
  const panel = getEl("chat-svc-panel");
  assert.ok(panel, "#chat-svc-panel phải được tạo");
  assert.equal(panel.hidden, false, "#chat-svc-panel phải hiển thị");

  const groupPanelActions = panel.querySelectorAll("[data-chat-svc]").map((el) => el.getAttribute("data-chat-svc"));
  for (const expected of ["create_poll", "get_group_info", "get_group_link", "create_note_group"]) {
    assert.ok(groupPanelActions.includes(expected), `Nhóm phải liệt kê ${expected}`);
  }
  for (const forbidden of ["get_user_info", "change_friend_alias", "block_user", "get_friend_board_list"]) {
    assert.ok(!groupPanelActions.includes(forbidden), `Nhóm KHÔNG được liệt kê dịch vụ 1-1 ${forbidden}`);
  }

  // Chuyển sang hội thoại 1-1 -> panel tự đóng, bấm lại mở danh sách lọc cho 1-1
  hook.openThread(USER_THREAD);
  await flush();
  assert.equal(panel.hidden, true, "openThread phải tự đóng #chat-svc-panel");
  assert.equal(hook.S.chatSvcOpen, false);

  getEl("btn-thread-svc").click();
  await flush();
  assert.equal(hook.S.tab, "chats");
  assert.equal(panel.hidden, false);

  const userPanelActions = panel.querySelectorAll("[data-chat-svc]").map((el) => el.getAttribute("data-chat-svc"));
  for (const expected of ["get_user_info", "change_friend_alias", "block_user", "send_bank_card"]) {
    assert.ok(userPanelActions.includes(expected), `Chat 1-1 phải liệt kê ${expected}`);
  }
  for (const forbidden of ["create_poll", "get_group_info"]) {
    assert.ok(!userPanelActions.includes(forbidden), `Chat 1-1 KHÔNG được liệt kê dịch vụ nhóm ${forbidden}`);
  }
});

test("2. Điền sẵn ID hội thoại, ẩn trường plumbing, render kết quả dạng key/value + nút 'Xem dữ liệu gốc'", async () => {
  const h = createHarness({
    svcResponder: (action) => {
      if (action === "get_group_info") {
        return {
          ok: true,
          data: {
            grid: "g-100",
            name: "Nhóm Dự Án",
            totalMember: 12,
            creatorId: "u-1",
          },
        };
      }
      return { ok: true, data: { ok: true } };
    },
  });
  const { hook, getEl, svcPosts } = h;

  hook.openThread(GROUP_THREAD);
  await flush();
  svcPosts.length = 0;

  getEl("btn-thread-svc").click();
  await flush();

  const panel = getEl("chat-svc-panel");
  const grpInfoRow = panel.querySelector('[data-chat-svc="get_group_info"]');
  assert.ok(grpInfoRow, "Phải có dòng get_group_info");
  grpInfoRow.click();

  const runBtn = panel.querySelector(".svc-body button.btn");
  assert.ok(runBtn, "Phải có nút chạy dịch vụ");
  runBtn.click();
  await flush();

  const infoPost = svcPosts.find((p) => p.action === "get_group_info");
  assert.ok(infoPost, "Phải gọi POST /api/svc/get_group_info");
  assert.deepEqual(infoPost.body, { thread_id: "g-100", type: "group" });

  const resBox = panel.querySelector(".svc-res");
  assert.ok(resBox, "Phải render .svc-res");
  const kv = resBox.querySelector(".svc-kv");
  assert.ok(kv, "Phải render .svc-kv");
  assert.ok(kv.textContent.includes("Nhóm Dự Án"), "Kết quả .svc-kv phải hiện tên nhóm");
  assert.ok(kv.textContent.includes("12"), "Kết quả .svc-kv phải hiện tổng thành viên");

  const rawBtn = resBox.querySelector(".svc-res-raw-btn");
  const pre = resBox.querySelector("pre.out");
  assert.ok(rawBtn && pre, "Phải có .svc-res-raw-btn và pre.out");
  assert.equal(rawBtn.textContent, "Xem dữ liệu gốc");
  assert.equal(pre.hidden, true, "Dữ liệu JSON gốc ban đầu phải ẩn");

  rawBtn.click();
  assert.equal(pre.hidden, false, "Bấm 'Xem dữ liệu gốc' phải hiện pre.out");
  assert.equal(rawBtn.textContent, "Ẩn dữ liệu gốc");
  assert.ok(pre.textContent.includes('"grid": "g-100"'));

  // Kiểm tra dịch vụ có trường phụ cần nhập tay (change_friend_alias trong 1-1 "u-200")
  hook.openThread(USER_THREAD);
  await flush();
  svcPosts.length = 0;

  getEl("btn-thread-svc").click();
  await flush();
  panel.querySelector('[data-chat-svc="change_friend_alias"]').click();

  assert.equal(getEl("cpanel-change_friend_alias-friend_id"), null, "friend_id phải được điền ngầm và ẩn trong chế độ compact");
  const aliasInput = getEl("cpanel-change_friend_alias-alias");
  assert.ok(aliasInput, "Phải chỉ hỏi trường alias");
  aliasInput.value = "Anh Minh";

  panel.querySelector(".svc-body button.btn").click();
  await flush();

  const aliasPost = svcPosts.find((p) => p.action === "change_friend_alias");
  assert.ok(aliasPost, "Phải gọi POST /api/svc/change_friend_alias");
  assert.equal(aliasPost.body.friend_id, "u-200");
  assert.equal(aliasPost.body.alias, "Anh Minh");
  assert.equal(aliasPost.body.confirm, true);
});

test("3. Dịch vụ zalo_404_bo và manual KHÔNG BAO GIỜ xuất hiện trong chat và biến mất ngay khi đổi trạng thái", async () => {
  const { hook, getEl } = createHarness();
  await hook.ensureCatalog();

  const unavailable404 = [
    "get_a_i_sticker_list",
    "get_close_friends",
    "get_friend_onlines",
    "get_friends_active_p_c_web",
    "get_personal_media",
    "get_personal_media_preview",
  ];
  const allManual = hook.S.catalog.items
    .filter((s) => s._kc && (s._kc.key === "manual" || s._kc.key === "zalo_404_bo"))
    .map((s) => s.action);
  assert.ok(allManual.includes("get_cookie"), "get_cookie phải vẫn nằm trong manual");
  assert.ok(allManual.includes("export_session"), "export_session phải vẫn nằm trong manual");
  assert.ok(allManual.includes("get_context"), "get_context phải vẫn nằm trong manual");
  assert.ok(!allManual.includes("change_group_avatar"), "change_group_avatar không còn là manual");
  for (const a of unavailable404) assert.ok(allManual.includes(a), `${a} phải nằm trong danh sách loại trừ`);

  const sampleMsg = { _id: "m-1", kind: "text", text: "hi", sender_id: "u-200", raw: { msgId: "101", cliMsgId: "102", uidFrom: "u-200" } };
  const forbiddenSet = new Set(allManual);

  for (const thread of [GROUP_THREAD, USER_THREAD]) {
    hook.openThread(thread);
    await flush();

    for (const mode of ["thread", "message"]) {
      const list = hook.chatSvcItemsFor(mode, thread, sampleMsg);
      for (const s of list) {
        assert.ok(!forbiddenSet.has(s.action), `chatSvcItemsFor(${mode}, ${thread.type}) không được chứa ${s.action}`);
      }
    }

    getEl("btn-thread-svc").click();
    await flush();
    const panelActions = getEl("chat-svc-panel").querySelectorAll("[data-chat-svc]").map((el) => el.getAttribute("data-chat-svc"));
    for (const act of panelActions) {
      assert.ok(!forbiddenSet.has(act), `#chat-svc-panel không được chứa ${act}`);
    }

    for (const mi of hook.msgMenuItems(sampleMsg)) {
      if (mi && mi.svcAction) assert.ok(!forbiddenSet.has(mi.svcAction), `msgMenuItems không được chứa ${mi.svcAction}`);
    }

    for (const sl of hook.matchedSlashServices("")) {
      assert.ok(!forbiddenSet.has(sl.action), `matchedSlashServices không được chứa ${sl.action}`);
    }
  }

  // Đột biến S.catalog: đánh dấu get_user_info, create_poll, translate_message là zalo_404_bo
  for (const target of ["get_user_info", "create_poll", "translate_message"]) {
    const svc = hook.S.catalog.byAction.get(target);
    assert.ok(svc, `Catalog phải có ${target}`);
    svc._kc = { ...svc._kc, key: "zalo_404_bo", hiddenByDefault: true, runnable: false };
  }

  // Trong 1-1: get_user_info biến mất khỏi #chat-svc-panel, Dịch tin nhắn biến mất khỏi msgMenuItems
  hook.openThread(USER_THREAD);
  await flush();
  getEl("btn-thread-svc").click();
  await flush();
  const uActionsAfter = getEl("chat-svc-panel").querySelectorAll("[data-chat-svc]").map((el) => el.getAttribute("data-chat-svc"));
  assert.ok(!uActionsAfter.includes("get_user_info"), "get_user_info phải biến mất ngay khi chuyển sang zalo_404_bo");

  const menuLabelsAfter = hook.msgMenuItems(sampleMsg).filter((x) => x !== "-").map((x) => x.label);
  assert.ok(!menuLabelsAfter.includes("Dịch tin nhắn"), "Dịch tin nhắn phải biến mất khỏi msgMenuItems khi translate_message là zalo_404_bo");

  // Trong nhóm: create_poll biến mất khỏi #chat-svc-panel và matchedSlashServices
  hook.openThread(GROUP_THREAD);
  await flush();
  getEl("btn-thread-svc").click();
  await flush();
  const gActionsAfter = getEl("chat-svc-panel").querySelectorAll("[data-chat-svc]").map((el) => el.getAttribute("data-chat-svc"));
  assert.ok(!gActionsAfter.includes("create_poll"), "create_poll phải biến mất khỏi #chat-svc-panel khi chuyển sang zalo_404_bo");
  assert.ok(!hook.matchedSlashServices("").some((x) => x.action === "create_poll"), "create_poll phải biến mất khỏi matchedSlashServices");
});

test("4. Menu tin nhắn ⋯ (msgMenuItems): Ghim, Dịch (điền sẵn), Lưu Cloud của tôi, Dịch vụ cho tin này…", async () => {
  const { hook, getEl, svcPosts, confirmCalls, allRequests } = createHarness();
  await hook.ensureCatalog();

  hook.S.friends = [
    { id: "cloud-1", type: "user", name: "Cloud của tôi", is_cloud: true },
    USER_THREAD,
  ];

  const msg = {
    _id: "m-555",
    id: "m-555",
    kind: "text",
    text: "Hello",
    sender_id: "u-200",
    raw: { msgId: "9001", cliMsgId: "8001", uidFrom: "u-200" },
  };

  // 1-1 chat
  hook.openThread(USER_THREAD);
  await flush();
  svcPosts.length = 0;

  const items = hook.msgMenuItems(msg);
  const labels = items.filter((x) => x !== "-").map((x) => x.label);
  for (const expected of ["Ghim tin nhắn", "Dịch tin nhắn", "Lưu Cloud của tôi", "Dịch vụ cho tin này…"]) {
    assert.ok(labels.includes(expected), `msgMenuItems phải có "${expected}"`);
  }

  // Chạy "Dịch tin nhắn"
  const translateItem = items.find((x) => x.label === "Dịch tin nhắn");
  translateItem.run();
  await flush();

  const panel = getEl("chat-svc-panel");
  assert.equal(panel.hidden, false);
  assert.equal(hook.S.chatSvcMode, "message");
  assert.equal(hook.S.chatSvcAction, "translate_message");
  assert.equal(getEl("cpanel-translate_message-text").value, "Hello");

  panel.querySelector(".svc-body button.btn").click();
  await flush();
  const trPost = svcPosts.find((p) => p.action === "translate_message");
  assert.ok(trPost, "Phải gọi POST /api/svc/translate_message");
  assert.equal(trPost.body.msgId, "9001");
  assert.equal(trPost.body.threadId, "u-200");
  assert.equal(trPost.body.text, "Hello");

  // Chạy "Lưu Cloud của tôi"
  const saveCloudItem = items.find((x) => x.label === "Lưu Cloud của tôi");
  await saveCloudItem.run();
  await flush();
  assert.ok(confirmCalls.some((c) => c.includes("Cloud của tôi")), "Lưu Cloud phải xác nhận trước khi gửi");
  assert.ok(allRequests.some((r) => r.cleanUrl === "/api/thread/cloud-1/send" && r.method === "POST" && r.body.message === "Hello"));

  // Chạy "Dịch vụ cho tin này…" -> mở chế độ message, chọn pin_friend_message có conversationId sẵn sàng
  const msgSvcItem = items.find((x) => x.label === "Dịch vụ cho tin này…");
  msgSvcItem.run();
  await flush();
  assert.equal(panel.hidden, false);
  assert.equal(hook.S.chatSvcMode, "message");
  assert.equal(hook.S.chatSvcAction, null);

  const pinFriendRow = panel.querySelector('[data-chat-svc="pin_friend_message"]');
  assert.ok(pinFriendRow, "Chế độ message ở 1-1 phải có pin_friend_message");
  pinFriendRow.click();
  assert.equal(getEl("cpanel-pin_friend_message-conversationId"), null, "conversationId được điền sẵn và ẩn ở compact mode");
  getEl("cpanel-pin_friend_message-topic").value = '{"msgId":"9001"}';
  getEl("cpanel-pin_friend_message-params").value = '{"msgId":"9001"}';
  svcPosts.length = 0;
  panel.querySelector(".svc-body button.btn").click();
  await flush();
  const pinFriendPost = svcPosts.find((p) => p.action === "pin_friend_message");
  assert.ok(pinFriendPost);
  assert.equal(pinFriendPost.body.conversationId, "u-200");

  // Trong nhóm: mở "Dịch vụ cho tin này…" -> chọn pin_board_topic có groupId ("g-100"), còn type chủ đề KHÔNG bị ghi đè thành "group"
  hook.openThread(GROUP_THREAD);
  await flush();
  const groupMenu = hook.msgMenuItems(msg);
  groupMenu.find((x) => x.label === "Dịch vụ cho tin này…").run();
  await flush();
  const pinGroupRow = panel.querySelector('[data-chat-svc="pin_board_topic"]');
  assert.ok(pinGroupRow, "Chế độ message ở nhóm phải có pin_board_topic");
  pinGroupRow.click();
  assert.equal(getEl("cpanel-pin_board_topic-groupId"), null, "groupId được điền sẵn và ẩn ở compact mode");
  const topicTypeInput = getEl("cpanel-pin_board_topic-type");
  assert.ok(topicTypeInput, "type của pin_board_topic (loại chủ đề số) phải vẫn hiện để người dùng nhập");
  assert.equal(topicTypeInput.value, "", "type của pin_board_topic không được bị điền nhầm thành 'group'");
  topicTypeInput.value = "1";
  getEl("cpanel-pin_board_topic-topicId").value = "topic-9001";
  getEl("cpanel-pin_board_topic-params").value = '{"topicId":"topic-9001","type":1}';
  svcPosts.length = 0;
  panel.querySelector(".svc-body button.btn").click();
  await flush();
  const pinGroupPost = svcPosts.find((p) => p.action === "pin_board_topic");
  assert.ok(pinGroupPost);
  assert.equal(pinGroupPost.body.groupId, "g-100");
  assert.equal(pinGroupPost.body.type, "1");
});

test("5. Composer '/' gợi ý dịch vụ gửi vào hội thoại và mở #composer-svc-form ngay trong #composer", async () => {
  const { hook, getEl, svcPosts } = createHarness();
  await hook.ensureCatalog();

  const msgIn = getEl("msg-in");
  const qmBox = getEl("quick-msgs");
  const composer = getEl("composer");

  // Trong nhóm "g-100"
  hook.openThread(GROUP_THREAD);
  await flush();
  msgIn.textContent = "/";
  hook.updateQuickMsgSuggest();

  assert.equal(qmBox.hidden, false);
  assert.ok(qmBox.querySelectorAll(".qm-item").length >= 1, "Phải hiển thị .qm-item tin nhắn nhanh");
  const groupSlashActions = qmBox.querySelectorAll(".qm-svc-item").map((el) => el.getAttribute("data-slash-svc"));
  assert.deepEqual(groupSlashActions, [
    "send_bank_card",
    "get_q_r",
    "create_poll",
    "create_reminder",
    "create_note_group",
    "create_todo",
  ]);

  // Trong 1-1 "u-200": không có create_poll & create_note_group, có send_bank_card & create_reminder
  hook.openThread(USER_THREAD);
  await flush();
  msgIn.textContent = "/";
  hook.updateQuickMsgSuggest();

  const userSlashActions = qmBox.querySelectorAll(".qm-svc-item").map((el) => el.getAttribute("data-slash-svc"));
  assert.ok(!userSlashActions.includes("create_poll"), "1-1 không được có create_poll");
  assert.ok(!userSlashActions.includes("create_note_group"), "1-1 không được có create_note_group");
  assert.ok(userSlashActions.includes("send_bank_card"), "1-1 phải có send_bank_card");
  assert.ok(userSlashActions.includes("create_reminder"), "1-1 phải có create_reminder");

  // Gõ /thenganhang và chọn -> xóa token "/", ẩn #quick-msgs, mở #composer-svc-form trong #composer với threadId điền sẵn
  msgIn.textContent = "/thenganhang";
  hook.updateQuickMsgSuggest();
  const bankBtn = qmBox.querySelector('[data-slash-svc="send_bank_card"]');
  assert.ok(bankBtn, "Phải khớp nút /thenganhang");
  bankBtn.click();
  await flush();

  assert.equal(msgIn.textContent, "", "Phải xóa '/...' khỏi #msg-in sau khi chọn dịch vụ");
  assert.equal(qmBox.hidden, true, "#quick-msgs phải ẩn");

  const cForm = getEl("composer-svc-form");
  assert.ok(cForm && !cForm.hidden, "#composer-svc-form phải hiển thị");
  assert.ok(composer.contains(cForm), "#composer-svc-form phải nằm bên trong #composer");
  assert.equal(getEl("ccomp-send_bank_card-threadId"), null, "threadId được điền sẵn và ẩn trong compact form");

  getEl("ccomp-send_bank_card-payload").value = '{"binBank":"970407"}';
  getEl("ccomp-send_bank_card-params").value = '{"bin":"970407"}';
  svcPosts.length = 0;
  cForm.querySelector(".svc-body button.btn").click();
  await flush();

  const bankPost = svcPosts.find((p) => p.action === "send_bank_card");
  assert.ok(bankPost, "Phải gửi POST /api/svc/send_bank_card");
  assert.equal(bankPost.body.threadId, "u-200");
  assert.equal(bankPost.body.confirm, true);

  // Mở đồng thời #chat-svc-panel cho cùng action -> id input không trùng nhau (cpanel- vs ccomp-)
  getEl("btn-thread-svc").click();
  await flush();
  getEl("chat-svc-panel").querySelector('[data-chat-svc="send_bank_card"]').click();
  assert.ok(getEl("cpanel-send_bank_card-payload"), "Panel dùng tiền tố cpanel-");
  assert.ok(getEl("ccomp-send_bank_card-payload"), "Composer form dùng tiền tố ccomp-");
  assert.notEqual(getEl("cpanel-send_bank_card-payload"), getEl("ccomp-send_bank_card-payload"));

  // toList() phải đóng cả #chat-svc-panel và #composer-svc-form
  hook.toList();
  assert.equal(hook.S.chatSvcOpen, false);
  assert.equal(hook.S.composerSvcAction, null);
  assert.equal(getEl("chat-svc-panel").hidden, true);
  assert.equal(getEl("composer-svc-form").hidden, true);
});

test("6. Dịch vụ có tác dụng phụ trong chat gọi confirm tiếng Việt rõ ràng; hủy confirm thì KHÔNG gọi POST", async () => {
  const { hook, getEl, svcPosts, confirmCalls, setConfirmHandler } = createHarness();

  hook.openThread(USER_THREAD);
  await flush();

  getEl("btn-thread-svc").click();
  await flush();

  const panel = getEl("chat-svc-panel");
  panel.querySelector('[data-chat-svc="block_user"]').click();

  // Từ chối confirm -> không được gọi POST /api/svc/block_user
  setConfirmHandler(() => false);
  svcPosts.length = 0;
  confirmCalls.length = 0;

  panel.querySelector(".svc-body button.btn").click();
  await flush();

  assert.equal(confirmCalls.length, 1, "Phải gọi confirm đúng 1 lần");
  assert.ok(confirmCalls[0].includes("Chặn người dùng"), "Nội dung confirm phải nêu rõ tên hành động tiếng Việt");
  assert.ok(confirmCalls[0].includes("Minh"), "Nội dung confirm phải nêu rõ đối tượng hội thoại");
  assert.equal(svcPosts.length, 0, "Khi người dùng từ chối confirm thì KHÔNG được gọi POST /api/svc/*");

  // Đồng ý confirm -> gửi POST /api/svc/block_user
  setConfirmHandler(() => true);
  panel.querySelector(".svc-body button.btn").click();
  await flush();

  assert.equal(confirmCalls.length, 2);
  assert.equal(svcPosts.length, 1);
  assert.equal(svcPosts[0].action, "block_user");
  assert.deepEqual(svcPosts[0].body, { user_id: "u-200" });

  // Kiểm tra thêm dịch vụ co_tac_dung_chua_kiem không đặt danger (create_poll) cũng hỏi confirm và hủy nếu trả về false
  hook.openThread(GROUP_THREAD);
  await flush();
  getEl("btn-thread-svc").click();
  await flush();

  // Tìm nhanh trong #chat-svc-panel giữ nguyên focus trên .chat-svc-search sau khi gõ
  const searchIn = panel.querySelector("input.chat-svc-search");
  assert.ok(searchIn, "Phải có ô tìm kiếm .chat-svc-search trong #chat-svc-panel");
  searchIn.focus();
  searchIn.value = "binh chon";
  searchIn.dispatchEvent({ type: "input" });
  const searchAfter = panel.querySelector("input.chat-svc-search");
  assert.equal(hook.S.chatSvcQ, "binh chon");
  assert.ok(panel.querySelector('[data-chat-svc="create_poll"]'), "Tìm 'binh chon' phải lọc ra create_poll");
  assert.equal(searchAfter.value, "binh chon");

  panel.querySelector('[data-chat-svc="create_poll"]').click();
  getEl("cpanel-create_poll-question").value = "Ăn trưa gì?";
  getEl("cpanel-create_poll-options").value = "Phở,Bún";

  setConfirmHandler(() => false);
  svcPosts.length = 0;
  confirmCalls.length = 0;
  panel.querySelector(".svc-body button.btn").click();
  await flush();
  assert.equal(confirmCalls.length, 1);
  assert.ok(confirmCalls[0].includes("Tạo bình chọn"));
  assert.ok(confirmCalls[0].includes("Nhóm Dự Án"));
  assert.equal(svcPosts.length, 0);
});
