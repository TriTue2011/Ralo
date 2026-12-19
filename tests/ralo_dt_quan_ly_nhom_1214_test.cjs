"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const errorsJs = read("static/zalo/errors.js");
const appJs = read("static/zalo/app.js");
const appCss = read("static/zalo/app.css");

const flush = async (ticks = 16) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

function createVm(options = {}) {
  const byId = new Map();
  const fetchCalls = [];
  const confirmCalls = [];
  const promptCalls = [];

  function matchesCompound(el, comp) {
    if (!el || el.nodeType !== 1 || !comp) return false;
    let rest = comp;
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    while (rest.length > 0) {
      if (rest[0] === "#") {
        const m = rest.match(/^#([a-zA-Z0-9_-]+)/);
        if (!m || el.id !== m[1]) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === ".") {
        const m = rest.match(/^\.([a-zA-Z0-9_-]+)/);
        if (!m || !el.classList.contains(m[1])) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === "[") {
        const m = rest.match(/^\[([a-zA-Z0-9_-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/);
        if (!m) return false;
        const attr = m[1];
        const expected = m[2] ?? m[3] ?? m[4];
        if (expected !== undefined) {
          if (el.getAttribute(attr) !== expected) return false;
        } else if (!el.hasAttribute(attr)) {
          return false;
        }
        rest = rest.slice(m[0].length);
      } else {
        return false;
      }
    }
    return true;
  }

  function matchesSelector(el, sel) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    const groups = String(sel).split(",").map((s) => s.trim()).filter(Boolean);
    for (const grp of groups) {
      const parts = grp.split(/\s+/).filter(Boolean);
      if (!parts.length) continue;
      if (!matchesCompound(el, parts[parts.length - 1])) continue;
      let idx = parts.length - 2;
      let cur = el.parentElement;
      while (idx >= 0 && cur) {
        if (matchesCompound(cur, parts[idx])) idx--;
        cur = cur.parentElement;
      }
      if (idx < 0) return true;
    }
    return false;
  }

  function unregisterIds(node) {
    if (!node || node.nodeType !== 1) return;
    if (node.id && byId.get(node.id) === node) byId.delete(node.id);
    for (const c of node.children || []) unregisterIds(c);
  }
  function registerIds(node) {
    if (!node || node.nodeType !== 1) return;
    if (node.id) byId.set(node.id, node);
    for (const c of node.children || []) registerIds(c);
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let propValue = "";
    let propChecked = false;
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "", setProperty() {} },
      dataset: {},
      children,
      listeners,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      offsetWidth: 160,
      offsetHeight: 120,
      type: "",
      disabled: false,
      parentElement: null,
      parentNode: null,
      get isConnected() {
        if (el === bodyEl || el === rootEl) return true;
        if (!el.parentNode) return false;
        return !!el.parentNode.isConnected;
      },
      [Symbol.for("nodejs.util.inspect.custom")]() {
        return `<${tag}${el.id ? "#" + el.id : ""}${el.className ? "." + el.className.split(/\s+/).join(".") : ""}>`;
      },
      get value() {
        if (tag === "select" && !propValue && children.length) {
          const firstOpt = children.find((c) => c && c.tagName === "OPTION");
          if (firstOpt) return firstOpt.value || "";
        }
        return propValue;
      },
      set value(v) {
        propValue = String(v == null ? "" : v);
        if (tag === "select") {
          for (const c of children) {
            if (c && c.tagName === "OPTION") c.selected = (c.value === propValue);
          }
        }
      },
      get checked() { return propChecked; },
      set checked(v) { propChecked = !!v; },
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      set innerHTML(v) { el._innerHTML = String(v); },
      get innerHTML() { return el._innerHTML || ""; },
      get firstChild() { return children[0] || null; },
      get textContent() {
        return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        children.push({ nodeType: 3, textContent: String(v) });
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "disabled") el.disabled = true;
        if (k === "value") propValue = s;
        if (k === "checked") propChecked = true;
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "disabled") el.disabled = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, e);
        for (const fn of (listeners[ev.type] || []).slice()) fn.call(el, ev);
      },
      click() { el.dispatchEvent({ type: "click" }); },
      append(...cs) {
        for (const c of cs) {
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType === 11) {
            for (const fc of c.children) {
              if (fc && fc.nodeType) { fc.parentElement = el; fc.parentNode = el; registerIds(fc); }
              children.push(fc);
            }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            registerIds(c);
            children.push(c);
          } else {
            children.push({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c === null || c === undefined || c === false) continue;
          if (c.nodeType) { c.parentElement = el; c.parentNode = el; registerIds(c); }
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(newNode, refNode) {
        if (!refNode) { el.append(newNode); return newNode; }
        const idx = children.indexOf(refNode);
        if (idx < 0) { el.append(newNode); return newNode; }
        if (newNode.nodeType) { newNode.parentElement = el; newNode.parentNode = el; registerIds(newNode); }
        children.splice(idx, 0, newNode);
        return newNode;
      },
      removeChild(c) {
        const idx = children.indexOf(c);
        if (idx >= 0) {
          children.splice(idx, 1);
          unregisterIds(c);
          if (c && c.nodeType) { c.parentElement = null; c.parentNode = null; }
        }
        return c;
      },
      replaceChildren(...cs) {
        for (const c of children) {
          unregisterIds(c);
          if (c && c.nodeType) { c.parentElement = null; c.parentNode = null; }
        }
        children.length = 0;
        el.append(...cs);
      },
      replaceWith(next) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          unregisterIds(el);
          el.parentNode = null;
          el.parentElement = null;
          next.parentNode = p;
          next.parentElement = p;
          registerIds(next);
          p.children[idx] = next;
        }
      },
      after() {},
      remove() {
        unregisterIds(el);
        const p = el.parentNode;
        el.parentNode = null;
        el.parentElement = null;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) p.children.splice(idx, 1);
      },
      focus() {},
      blur() {},
      setSelectionRange() {},
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 10, right: 180, top: 20, bottom: 52, width: 170, height: 32 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const directOnly = sel.startsWith(":scope > ");
        const cleanSel = directOnly ? sel.slice(":scope > ".length) : sel;
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchesSelector(c, cleanSel)) out.push(c);
            if (!directOnly) walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (id) attrs.id = id;
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "dot-discover", "dot-notifications", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-chat-search", "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers", "mentions",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-feed", "feed-sub", "feed-page", "pane-notifications", "notif-sub", "notif-page",
    "pane-discover", "discover-page", "pane-timeline", "timeline-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const node = makeEl(id);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("toast").hidden = true;
  byId.get("dot-calls").hidden = true;
  byId.get("dot-notifications").hidden = true;
  byId.get("dot-discover").hidden = true;
  byId.get("callcard").hidden = true;
  byId.get("vidwin").hidden = true;

  for (const tab of ["chats", "contacts", "calls", "watch", "timeline", "services"]) {
    const btn = makeEl("", "button");
    btn.className = "rail-btn";
    btn.setAttribute("data-tab", tab);
    byId.get("rail").append(btn);
  }

  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");
  rootEl.append(bodyEl);
  const searchBox = makeEl("", "div");
  searchBox.className = "search";
  searchBox.append(byId.get("q"));
  const searchBar = makeEl("", "div");
  searchBar.className = "searchbar";
  searchBar.append(searchBox, byId.get("btn-reload"));
  const listHead = makeEl("", "div");
  listHead.className = "list-head";
  listHead.append(searchBar, byId.get("chips"));
  byId.get("listcol").append(listHead, byId.get("list"), byId.get("list-foot"));
  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  chatHead.append(byId.get("chat-back"), byId.get("chat-av"), byId.get("chat-name"), byId.get("chat-sub"));
  const cinput = makeEl("", "div");
  cinput.className = "cinput";
  cinput.append(byId.get("btn-font"), byId.get("msg-in"), byId.get("btn-emoji"), byId.get("btn-send"), byId.get("btn-like"));
  byId.get("composer").append(byId.get("file-in"), byId.get("img-in"), cinput);
  byId.get("pane-chat").append(chatHead, byId.get("chat-notice"), byId.get("msgs"), byId.get("selbar"), byId.get("composer"));
  byId.get("mainpane").append(byId.get("pane-empty"), byId.get("pane-chat"));
  byId.get("app").append(byId.get("rail"), byId.get("listcol"), byId.get("mainpane"), byId.get("info"), byId.get("vidwin"), byId.get("callcard"));
  bodyEl.append(byId.get("app"), byId.get("qr"), byId.get("toast"));
  let confirmAnswer = options.confirmAnswer !== undefined ? options.confirmAnswer : true;
  let promptAnswer = options.promptAnswer !== undefined ? options.promptAnswer : "Nhóm Đã Đổi Tên";

  let hooks = null;
  const ctx = {
    window: null,
    self: null,
    innerWidth: options.innerWidth || 348,
    innerHeight: options.innerHeight || 740,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    localStorage: { getItem: () => null, setItem() {} },
    performance: { now: () => Date.now() },
    confirm: (msg) => {
      confirmCalls.push(String(msg || ""));
      return typeof confirmAnswer === "function" ? confirmAnswer(msg) : confirmAnswer;
    },
    prompt: (msg, defVal) => {
      promptCalls.push({ msg: String(msg || ""), defVal });
      return typeof promptAnswer === "function" ? promptAnswer(msg, defVal) : promptAnswer;
    },
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      const cleanUrl = urlStr.split("?")[0];
      let parsedBody = null;
      if (init && typeof init.body === "string") {
        try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
      }
      fetchCalls.push({ url: urlStr, cleanUrl, method: (init && init.method) || "GET", body: parsedBody });
      if (typeof options.fetchHandler === "function") {
        const custom = await options.fetchHandler(cleanUrl, parsedBody, init, urlStr);
        if (custom !== undefined) {
          const status = custom && typeof custom._status === "number" ? custom._status : 200;
          const payload = custom && custom._body !== undefined ? custom._body : custom;
          return {
            ok: status >= 200 && status < 300,
            status,
            headers: { get: () => "" },
            json: async () => payload,
            text: async () => JSON.stringify(payload),
          };
        }
      }
      return { ok: true, status: 200, headers: { get: () => "" }, json: async () => ({ ok: true, data: {} }), text: async () => "{}" };
    },
    EventSource: class {
      addEventListener() {}
      close() {}
    },
    Notification: class {},
    FormData: class {
      constructor() { this.fields = []; }
      append(k, v) { this.fields.push([k, v]); }
    },
    URLSearchParams,
    document: {
      documentElement: rootEl,
      body: bodyEl,
      title: "",
      hidden: false,
      querySelector: (sel) => {
        if (/^#[A-Za-z0-9_-]+$/.test(sel)) return byId.get(sel.slice(1)) || null;
        return bodyEl.querySelector(sel);
      },
      querySelectorAll: (sel) => bodyEl.querySelectorAll(sel),
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t == null ? "" : t) }),
      createDocumentFragment: () => makeEl("", "#fragment"),
      addEventListener() {},
      removeEventListener() {},
    },
    CSS: { escape: (s) => String(s) },
    AbortController,
    addEventListener() {},
    removeEventListener() {},
    setTimeout: (fn, ms, ...args) => {
      const t = setTimeout(fn, ms, ...args);
      if (t && typeof t.unref === "function") t.unref();
      return t;
    },
    clearTimeout,
    setInterval: () => 1,
    clearInterval: () => {},
    URL,
    Blob: class {},
    Date,
    Math,
    Map,
    Set,
    Array,
    Object,
    JSON,
    Promise,
    Error,
    Number,
    String,
    Boolean,
    RegExp,
    Intl,
    encodeURIComponent,
    decodeURIComponent,
    __ZALO_TEST_HOOK__: (h) => { hooks = h; },
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsJs, ctx);
  vm.runInContext(appJs, ctx);
  return {
    ctx,
    hooks,
    byId,
    bodyEl,
    rootEl,
    fetchCalls,
    confirmCalls,
    promptCalls,
    setConfirmAnswer(v) { confirmAnswer = v; },
    setPromptAnswer(v) { promptAnswer = v; },
    textOf(el) {
      if (!el) return "";
      if (el.nodeType === 3) return el.textContent || "";
      return (el.children || []).map((c) => this.textOf(c)).join(" ").replace(/\s+/g, " ").trim();
    },
    findButtons(root, label) {
      return root.querySelectorAll("button").filter((b) => this.textOf(b).includes(label) || String((b.getAttribute && b.getAttribute("aria-label")) || (b.attrs && b.attrs["aria-label"]) || "").includes(label));
    },
  };
}

function makeGroupState(options = {}) {
  const mode = options.mode || "mobile";
  const myUid = options.myUid || "100";
  const ownerUid = options.ownerUid || "100";
  let adminIds = (options.adminIds || ["201"]).slice();
  let memberIds = (options.memberIds || ["100", "201", "202", "203"]).slice();
  let blockedMembers = (options.blockedMembers || [{ id: "301", displayName: "Bị Chặn" }]).slice();
  let pendingMembers = (options.pendingMembers || [{ id: "401", displayName: "Chờ Duyệt A" }]).slice();
  let groupName = options.groupName || "AI học hỏi";
  let linkEnabled = options.linkEnabled !== undefined ? options.linkEnabled : true;
  let groupLink = options.groupLink || "https://zalo.me/g/test123";
  let setting = Object.assign({
    blockName: 0,
    signAdminMsg: 1,
    addMemberOnly: 0,
    setTopicOnly: 0,
    enableMsgHistory: 1,
    joinAppr: 1,
    lockCreatePost: 0,
    lockCreatePoll: 0,
    lockSendMsg: 0,
    lockViewMember: 0,
  }, options.setting || {});
  const caps = new Map([
    ["change_group_avatar", { action: "change_group_avatar", mobile: false, pc: true, web: true, allowed: mode !== "mobile", mobile_reason: mode === "mobile" ? "chua_ho_tro_dien_thoai" : "" }],
    ["update_group_settings", { action: "update_group_settings", mobile: true, pc: true, web: true, allowed: true, reason: "" }],
    ["add_group_deputy", { action: "add_group_deputy", mobile: true, pc: true, web: true, allowed: true, reason: "" }],
  ]);
  const friends = [
    { id: "501", name: "Bạn Mới 1", type: "user" },
    { id: "502", name: "Bạn Mới 2", type: "user" },
  ];
  const svcCalls = [];

  const handler = async (cleanUrl, body) => {
    if (cleanUrl === "/api/status") return { error: "test_boot_skip" };
    if (cleanUrl === "/api/contacts") {
      return {
        friends: { rows: friends.slice() },
        groups: { rows: [{ id: "900", name: groupName, type: "group", member_ids: memberIds.slice(), member_count: memberIds.length }] },
      };
    }
    if (!cleanUrl.startsWith("/api/svc/")) return { ok: true, data: {} };
    const action = cleanUrl.slice("/api/svc/".length);
    svcCalls.push({ action, body });
    if (typeof options.onSvc === "function") {
      const override = await options.onSvc(action, body, svcCalls);
      if (override !== undefined) return override;
    }
    if (action === "get_group_info") {
      const detail = {
        groupId: "900",
        id: "900",
        name: groupName,
        creatorId: ownerUid,
        adminIds: adminIds.slice(),
        memberIds: memberIds.slice(),
        totalMember: memberIds.length,
        currentMems: memberIds.map((id) => ({ id, displayName: id === "100" ? "Chủ Máy" : id === "201" ? "Bot Thử" : "Thành Viên " + id })),
        pendingApprove: { uids: pendingMembers.map((p) => p.id) },
        setting: mode === "mobile" ? JSON.stringify(setting) : Object.assign({}, setting),
      };
      if (mode === "mobile") {
        // Mobile normalized shape returns both flat fields + gridInfoMap
        return { ok: true, data: Object.assign({}, detail, { gridInfoMap: { "900": detail } }) };
      }
      return { ok: true, data: { gridInfoMap: { "900": detail } } };
    }
    if (action === "get_group_link") {
      return { ok: true, data: { link: linkEnabled ? groupLink : "", enabled: linkEnabled ? 1 : 0 } };
    }
    if (action === "enable_group_link") {
      linkEnabled = true;
      groupLink = "https://zalo.me/g/reset999";
      return { ok: true, data: { link: groupLink, enabled: 1 } };
    }
    if (action === "disable_group_link") {
      linkEnabled = false;
      return { ok: true, data: { enabled: 0 } };
    }
    if (action === "get_group_blocked_members") {
      return { ok: true, data: { blocked_members: blockedMembers.slice() } };
    }
    if (action === "get_pending_group_members") {
      return { ok: true, data: { pending_members: pendingMembers.slice() } };
    }
    if (action === "review_pending_member_request") {
      const uids = ((body && body.payload && body.payload.members) || []).map(String);
      const approve = !!(body && body.payload && body.payload.isApprove);
      pendingMembers = pendingMembers.filter((p) => !uids.includes(String(p.id)));
      if (approve) {
        for (const u of uids) if (!memberIds.includes(u)) memberIds.push(u);
      }
      return { ok: true, data: {} };
    }
    if (action === "add_group_deputy") {
      const id = String(body && body.member_id || "");
      if (id && !adminIds.includes(id)) adminIds.push(id);
      return { ok: true, data: {} };
    }
    if (action === "remove_group_deputy") {
      const id = String(body && body.member_id || "");
      adminIds = adminIds.filter((x) => x !== id);
      return { ok: true, data: {} };
    }
    if (action === "remove_user_from_group") {
      const id = String(body && body.member_id || "");
      memberIds = memberIds.filter((x) => x !== id);
      adminIds = adminIds.filter((x) => x !== id);
      return { ok: true, data: {} };
    }
    if (action === "add_group_blocked_member") {
      const id = String(body && body.user_ids || "");
      memberIds = memberIds.filter((x) => x !== id);
      adminIds = adminIds.filter((x) => x !== id);
      if (id && !blockedMembers.some((b) => String(b.id) === id)) blockedMembers.push({ id, displayName: "Blocked " + id });
      return { ok: true, data: {} };
    }
    if (action === "remove_group_blocked_member") {
      const id = String(body && body.user_ids || "");
      blockedMembers = blockedMembers.filter((b) => String(b.id) !== id);
      return { ok: true, data: {} };
    }
    if (action === "add_user_to_group") {
      const added = String(body && body.member_id || "").split(",").map((s) => s.trim()).filter(Boolean);
      for (const u of added) if (!memberIds.includes(u)) memberIds.push(u);
      return { ok: true, data: {} };
    }
    if (action === "change_group_name") {
      groupName = String(body && body.name || groupName);
      return { ok: true, data: {} };
    }
    if (action === "change_group_owner") {
      return { ok: true, data: {} };
    }
    if (action === "update_group_settings") {
      for (const [k, v] of Object.entries(body || {})) {
        if (k in setting) setting[k] = Number(v);
      }
      return { ok: true, data: { updated: body } };
    }
    if (action === "get_auto_delete_chat") {
      return { ok: true, data: { convers: [{ destId: "900", ttl: 86400000 }] } };
    }
    if (action === "get_list_board") {
      return { ok: true, data: { items: [{ boardType: 1, id: "pin1", title: "Ghi chú mẫu" }] } };
    }
    return { ok: true, data: {} };
  };

  const vmEnv = createVm({ fetchHandler: handler, innerWidth: options.innerWidth || 348 });
  const { S } = vmEnv.hooks;
  S.uid = myUid;
  S.status = { session_mode: mode, client: mode === "mobile" ? "mobile" : "pc" };
  S.capabilities = caps;
  S.capabilitiesUid = myUid;
  S.capabilitiesMode = mode;
  S.friends = friends.slice();
  const groupRow = { id: "900", name: groupName, type: "group", member_ids: memberIds.slice(), member_count: memberIds.length };
  S.groups = [groupRow];
  S.conv["group|900"] = { id: "900", name: groupName, type: "group" };
  S.cur = groupRow;

  return { vmEnv, svcCalls, groupRow };
}

test("1. infoOf, rolesOf & memberPermissions: chuẩn hoá JSON string setting/admins (Mobile) & phân quyền đúng APK", () => {
  const { vmEnv } = makeGroupState({ mode: "mobile" });
  const { infoOf, rolesOf, memberPermissions } = vmEnv.hooks;

  const mobileFlat = infoOf({
    groupId: "900",
    creatorId: 100,
    admins: [{ id: 201 }, "202_0"],
    setting: JSON.stringify({ joinAppr: 1, blockName: 1 }),
  }, "900");
  assert.equal(mobileFlat.setting.joinAppr, 1);
  assert.equal(mobileFlat.setting.blockName, 1);

  const rl = rolesOf(mobileFlat);
  assert.equal(rl.owner, "100");
  assert.deepEqual(Array.from(rl.admins), ["201", "202"]);

  // Owner permissions on regular member 203 vs deputy 201
  const ownerOnReg = memberPermissions(new Set(["100"]), "203", rl);
  assert.equal(ownerOnReg.canAppointDeputy, true);
  assert.equal(ownerOnReg.canRemoveDeputy, false);
  assert.equal(ownerOnReg.canKick, true);
  assert.equal(ownerOnReg.canBlock, true);
  assert.equal(ownerOnReg.canTransferOwner, true);
  assert.equal(ownerOnReg.canDisperse, true);

  const ownerOnDep = memberPermissions(new Set(["100"]), "201", rl);
  assert.equal(ownerOnDep.canAppointDeputy, false);
  assert.equal(ownerOnDep.canRemoveDeputy, true);
  assert.equal(ownerOnDep.canKick, true);
  assert.equal(ownerOnDep.canBlock, true);

  // Deputy permissions: can kick/block regular ONLY, NEVER owner or another deputy, NEVER appoint/remove deputy
  const depOnReg = memberPermissions(new Set(["201"]), "203", rl);
  assert.equal(depOnReg.canManage, true);
  assert.equal(depOnReg.canAppointDeputy, false);
  assert.equal(depOnReg.canRemoveDeputy, false);
  assert.equal(depOnReg.canTransferOwner, false);
  assert.equal(depOnReg.canDisperse, false);
  assert.equal(depOnReg.canKick, true);
  assert.equal(depOnReg.canBlock, true);

  const depOnOwner = memberPermissions(new Set(["201"]), "100", rl);
  assert.equal(depOnOwner.canKick, false);
  assert.equal(depOnOwner.canBlock, false);

  const depOnOtherDep = memberPermissions(new Set(["201"]), "202", rl);
  assert.equal(depOnOtherDep.canKick, false);
  assert.equal(depOnOtherDep.canBlock, false);

  // Regular member permissions: read-only
  const regOnOther = memberPermissions(new Set(["203"]), "202", rl);
  assert.equal(regOnOther.canManage, false);
  assert.equal(regOnOther.canKick, false);
  assert.equal(regOnOther.canBlock, false);
  assert.equal(regOnOther.canToggleLink, false);
  assert.equal(regOnOther.canDisperse, false);
});

test("2. Trang Thông tin nhóm & Quản lý nhóm: Trưởng/Phó/Thành viên thấy đúng nút, giữ nguyên tính năng Ralo", async () => {
  // A. Owner in Mobile mode
  const ownerCtx = makeGroupState({ mode: "mobile", myUid: "100", ownerUid: "100", adminIds: ["201"] });
  ownerCtx.vmEnv.hooks.S.infoPage = true;
  ownerCtx.vmEnv.hooks.S.info = true;
  ownerCtx.vmEnv.hooks.renderInfo(ownerCtx.groupRow);
  await flush();

  const infoEl = ownerCtx.vmEnv.byId.get("info");
  assert.ok(ownerCtx.vmEnv.byId.get("btn-manage-group"), "Trưởng nhóm phải thấy nút Quản lý nhóm");
  assert.ok(ownerCtx.vmEnv.byId.get("btn-rename-group"), "Trưởng nhóm phải thấy nút sửa tên nhóm");
  assert.equal(ownerCtx.vmEnv.byId.get("btn-change-group-avatar"), undefined, "Mobile mode ẩn Đổi ảnh nhóm khi capability=false");
  // Ralo-specific features preserved
  assert.ok(infoEl.querySelector('[data-svc-shortcut="info"]'), "Phải giữ lối tắt Dịch vụ khác…");
  assert.ok(ownerCtx.vmEnv.byId.get("btn-info-export"), "Phải giữ nút Xuất hội thoại");
  assert.ok(ownerCtx.vmEnv.byId.get("info-server-ttl"), "Phải giữ hàng Tin nhắn tự xoá (máy chủ)");
  assert.ok(ownerCtx.vmEnv.byId.get("info-show-expired"), "Phải giữ Hiện tin đã tự huỷ");
  const infoText = ownerCtx.vmEnv.textOf(infoEl);
  assert.ok(infoText.includes("Tự xoá của Ralo"), "Phải giữ Tự xoá của Ralo");
  assert.ok(infoText.includes("Hình nền cuộc trò chuyện"), "Phải giữ Hình nền cuộc trò chuyện");
  assert.ok(infoText.includes("Bảng tin nhóm"), "Phải giữ Bảng tin nhóm");
  assert.ok(infoText.includes("Giải tán nhóm"), "Trưởng nhóm phải thấy Giải tán nhóm");
  assert.ok(infoText.includes("Duyệt thành viên"), "Admin phải thấy lối tắt Duyệt thành viên");

  // Open Quản lý nhóm in Mobile mode
  ownerCtx.vmEnv.byId.get("btn-manage-group").click();
  await flush();
  const gsTextOwner = ownerCtx.vmEnv.textOf(infoEl);
  assert.ok(gsTextOwner.includes("Quyền ghim tin nhắn"));
  assert.ok(gsTextOwner.includes("Quyền xem danh sách thành viên"));
  assert.ok(gsTextOwner.includes("Chuyển quyền trưởng nhóm"));
  assert.ok(!gsTextOwner.includes("Quyền thêm thành viên"), "Mobile mode ẩn addMemberOnly vì APK cmd 1966 không hỗ trợ");

  // B. Deputy in PC mode
  const depCtx = makeGroupState({ mode: "pc", myUid: "201", ownerUid: "100", adminIds: ["201"] });
  depCtx.vmEnv.hooks.S.infoPage = true;
  depCtx.vmEnv.hooks.S.info = true;
  depCtx.vmEnv.hooks.renderInfo(depCtx.groupRow);
  await flush();
  assert.ok(depCtx.vmEnv.byId.get("btn-manage-group"), "Phó nhóm phải thấy nút Quản lý nhóm");
  assert.ok(depCtx.vmEnv.byId.get("btn-change-group-avatar"), "PC mode phải hiện Đổi ảnh nhóm");
  assert.ok(!depCtx.vmEnv.textOf(depCtx.vmEnv.byId.get("info")).includes("Giải tán nhóm"), "Phó nhóm KHÔNG thấy Giải tán nhóm");

  depCtx.vmEnv.byId.get("btn-manage-group").click();
  await flush();
  const gsTextDep = depCtx.vmEnv.textOf(depCtx.vmEnv.byId.get("info"));
  assert.ok(gsTextDep.includes("Quyền thêm thành viên"), "PC mode hiện Quyền thêm thành viên");
  assert.ok(!gsTextDep.includes("Chuyển quyền trưởng nhóm"), "Phó nhóm KHÔNG thấy Chuyển quyền trưởng nhóm");
  assert.ok(!gsTextDep.includes("Giải tán nhóm"), "Phó nhóm KHÔNG thấy Giải tán nhóm ở Quản lý nhóm");

  // C. Regular member
  const regCtx = makeGroupState({ mode: "mobile", myUid: "203", ownerUid: "100", adminIds: ["201"], setting: { blockName: 1, addMemberOnly: 1 } });
  regCtx.vmEnv.hooks.S.infoPage = true;
  regCtx.vmEnv.hooks.S.info = true;
  regCtx.vmEnv.hooks.renderInfo(regCtx.groupRow);
  await flush();
  const regStrip = regCtx.vmEnv.byId.get("info").querySelector(".info-acts.apk-strip.cols-4");
  assert.ok(regStrip);
  assert.equal(regStrip.querySelectorAll(".iact").length, 4);
  regCtx.vmEnv.byId.get("btn-manage-group").click();
  await flush();
  const regSettings = regCtx.vmEnv.byId.get("info");
  assert.ok(!regCtx.vmEnv.textOf(regSettings).includes("Chuyển quyền trưởng nhóm"));
  assert.ok(!regCtx.vmEnv.textOf(regSettings).includes("Giải tán nhóm"));
  regSettings.querySelector(".info-h.sub .back").click();
  assert.equal(regCtx.vmEnv.byId.get("btn-rename-group"), undefined, "blockName=1 => thành viên thường KHÔNG thấy nút sửa tên");
  assert.equal(regCtx.vmEnv.byId.get("btn-add-group-member").disabled, true, "addMemberOnly=1 => vô hiệu nút Thêm thành viên cho thành viên thường");

  // Bug 4: menu bút #btn-info-edit cũng phải ẩn Đổi tên nhóm & Đổi ảnh nhóm khi blockName=1 với thành viên thường
  regCtx.vmEnv.byId.get("btn-info-edit").click();
  const regEditPop = regCtx.vmEnv.bodyEl.querySelector(".pop");
  assert.ok(regEditPop, "Menu chỉnh sửa vẫn mở với các tuỳ chọn còn lại");
  const regEditLabels = regEditPop.querySelectorAll("button").map((b) => regCtx.vmEnv.textOf(b));
  assert.equal(regEditLabels.includes("Đổi tên nhóm"), false, "blockName=1 => thành viên thường KHÔNG thấy Đổi tên nhóm trong menu bút");
  assert.equal(regEditLabels.includes("Đổi ảnh nhóm"), false, "blockName=1 => thành viên thường KHÔNG thấy Đổi ảnh nhóm trong menu bút");

  regCtx.vmEnv.setPromptAnswer("Bị Chặn Đổi Tên");
  await regCtx.vmEnv.hooks.promptRenameGroup(regCtx.groupRow, regCtx.vmEnv.hooks.S.xi.groupInfo);
  assert.equal(regCtx.svcCalls.filter((c) => c.action === "change_group_name").length, 0, "blockName=1 => promptRenameGroup không gửi change_group_name");

  // D. Kiểm tra openMembersPage / openPendingPage dùng S.infoSubBack và applyLocalGroupMeta giữ nguyên .chat-sub-main/.chat-sub-id
  ownerCtx.vmEnv.hooks.S.infoSub = null;
  ownerCtx.vmEnv.hooks.resetInfoCache();
  ownerCtx.vmEnv.hooks.renderInfo(ownerCtx.groupRow);
  await flush();
  // Chủ nhóm vẫn thấy Đổi tên nhóm trong menu #btn-info-edit
  ownerCtx.vmEnv.byId.get("btn-info-edit").click();
  const ownerEditPop = ownerCtx.vmEnv.bodyEl.querySelector(".pop");
  assert.ok(ownerEditPop.querySelectorAll("button").map((b) => ownerCtx.vmEnv.textOf(b)).includes("Đổi tên nhóm"), "Trưởng nhóm vẫn thấy Đổi tên nhóm trong menu bút");
  assert.ok(ownerCtx.vmEnv.byId.get("chat-sub").querySelector(".chat-sub-main"), "applyLocalGroupMeta phải giữ .chat-sub-main");
  assert.ok(ownerCtx.vmEnv.byId.get("chat-sub").querySelector(".chat-sub-id"), "applyLocalGroupMeta phải giữ .chat-sub-id");
  ownerCtx.vmEnv.hooks.openMembersPage(ownerCtx.groupRow, "gsettings", "all");
  await flush();
  assert.equal(ownerCtx.vmEnv.hooks.S.infoSub, "gmembers");
  assert.equal(ownerCtx.vmEnv.hooks.S.infoSubBack, "gsettings");
  ownerCtx.vmEnv.findButtons(ownerCtx.vmEnv.byId.get("info").querySelector(".info-h.sub"), "Quay lại")[0].click();
  await flush();
  assert.equal(ownerCtx.vmEnv.hooks.S.infoSub, "gsettings");
  ownerCtx.vmEnv.hooks.openPendingPage(ownerCtx.groupRow, null);
  await flush();
  assert.equal(ownerCtx.vmEnv.hooks.S.infoSub, "gpending");
  assert.equal(ownerCtx.vmEnv.hooks.S.infoSubBack, "info");
  ownerCtx.vmEnv.findButtons(ownerCtx.vmEnv.byId.get("info").querySelector(".info-h.sub"), "Quay lại")[0].click();
  await flush();
  assert.equal(ownerCtx.vmEnv.hooks.S.infoSub, null);
});

test("3. Menu thành viên: đúng quyền, hỏi uiConfirm trước thao tác phá huỷ, cập nhật vai trò/danh sách ngay sau thao tác", async () => {
  const { vmEnv, svcCalls, groupRow } = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202", "203"],
  });
  const { openMembersPage } = vmEnv.hooks;

  // Open Thành viên page via rendered hook or click
  vmEnv.hooks.S.infoPage = true;
  vmEnv.hooks.S.info = true;
  vmEnv.hooks.S.infoSub = "gmembers";
  vmEnv.hooks.S.infoSubKey = "group|900";
  vmEnv.hooks.S.gmTab = "all";
  vmEnv.hooks.renderInfo(groupRow);
  await flush();

  const infoEl = vmEnv.byId.get("info");
  // Find ⋯ menu button for regular member 203
  const btn203 = infoEl.querySelectorAll("button.imember-more").find((b) => (b.getAttribute("aria-label") || "").includes("203"));
  assert.ok(btn203, "Phải có nút menu thành viên 203");

  // Open popup for member 203 as Owner
  btn203.click();
  let pop = vmEnv.bodyEl.querySelector(".pop");
  assert.ok(pop, "Phải mở menu nổi thành viên");
  let popLabels = pop.querySelectorAll("button").map((b) => vmEnv.textOf(b));
  assert.ok(popLabels.includes("Xem trang cá nhân"));
  assert.ok(popLabels.includes("Nhắn tin"));
  assert.ok(popLabels.includes("Bổ nhiệm làm phó nhóm"));
  assert.ok(popLabels.includes("Chuyển quyền trưởng nhóm"));
  assert.ok(popLabels.includes("Xoá khỏi nhóm"));
  assert.ok(popLabels.includes("Chặn khỏi nhóm"));

  // Cancel confirm on "Xoá khỏi nhóm" -> ZERO write calls
  vmEnv.setConfirmAnswer(false);
  pop.querySelectorAll("button").find((b) => vmEnv.textOf(b) === "Xoá khỏi nhóm").click();
  await flush();
  assert.equal(svcCalls.filter((c) => c.action === "remove_user_from_group").length, 0, "Huỷ xác nhận thì KHÔNG gọi remove_user_from_group");

  // Confirm "Bổ nhiệm làm phó nhóm" on 203 -> sends add_group_deputy & refreshes badge immediately
  vmEnv.setConfirmAnswer(true);
  btn203.click();
  pop = vmEnv.bodyEl.querySelector(".pop");
  pop.querySelectorAll("button").find((b) => vmEnv.textOf(b) === "Bổ nhiệm làm phó nhóm").click();
  await flush();

  const addDep = svcCalls.find((c) => c.action === "add_group_deputy");
  assert.ok(addDep, "Phải gọi add_group_deputy");
  assert.equal(addDep.body.member_id, "203");
  assert.equal(addDep.body.thread_id, "900");
  assert.equal(addDep.body.type, "group");

  // Re-open menu for 203 now that 203 became Deputy -> shows "Bãi nhiệm phó nhóm" instead of "Bổ nhiệm làm phó nhóm"
  const btn203After = infoEl.querySelectorAll("button.imember-more").find((b) => (b.getAttribute("aria-label") || "").includes("203"));
  btn203After.click();
  pop = vmEnv.bodyEl.querySelector(".pop");
  popLabels = pop.querySelectorAll("button").map((b) => vmEnv.textOf(b));
  assert.ok(popLabels.includes("Bãi nhiệm phó nhóm"), "Sau khi bổ nhiệm, menu phải đổi ngay sang Bãi nhiệm phó nhóm");
  assert.ok(!popLabels.includes("Bổ nhiệm làm phó nhóm"));

  // Now check Deputy ("201") opening menu on Owner ("100") and on another Deputy ("203")
  const depState = makeGroupState({
    mode: "mobile",
    myUid: "201",
    ownerUid: "100",
    adminIds: ["201", "203"],
    memberIds: ["100", "201", "202", "203"],
  });
  depState.vmEnv.hooks.S.infoPage = true;
  depState.vmEnv.hooks.S.info = true;
  depState.vmEnv.hooks.S.infoSub = "gmembers";
  depState.vmEnv.hooks.S.infoSubKey = "group|900";
  depState.vmEnv.hooks.renderInfo(depState.groupRow);
  await flush();
  const depInfo = depState.vmEnv.byId.get("info");

  const btnOwner = depInfo.querySelectorAll("button.imember-more").find((b) => (b.getAttribute("aria-label") || "").includes("Chủ Máy"));
  btnOwner.click();
  let depPopLabels = depState.vmEnv.bodyEl.querySelector(".pop").querySelectorAll("button").map((b) => depState.vmEnv.textOf(b));
  assert.deepEqual(depPopLabels, ["Xem trang cá nhân", "Nhắn tin"], "Phó nhóm bấm Trưởng nhóm chỉ thấy Xem trang cá nhân và Nhắn tin");

  const btnOtherDep = depInfo.querySelectorAll("button.imember-more").find((b) => (b.getAttribute("aria-label") || "").includes("203"));
  btnOtherDep.click();
  depPopLabels = depState.vmEnv.bodyEl.querySelector(".pop").querySelectorAll("button").map((b) => depState.vmEnv.textOf(b));
  assert.deepEqual(depPopLabels, ["Xem trang cá nhân", "Nhắn tin"], "Phó nhóm bấm Phó nhóm khác chỉ thấy Xem trang cá nhân và Nhắn tin");
});

test("4. Duyệt thành viên, Đặt lại link, Đổi tên nhóm, Thêm nhiều TV, Rời nhóm & Giải tán nhóm", async () => {
  const { vmEnv, svcCalls, groupRow } = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202"],
    pendingMembers: [{ id: "401", displayName: "Chờ Duyệt 1" }, { id: "402", displayName: "Chờ Duyệt 2" }],
  });
  const { hooks, byId } = vmEnv;

  // A. Pending approval subpage: Approve 401 & Reject 402 (cancel confirm first, then confirm)
  hooks.S.infoPage = true;
  hooks.S.info = true;
  hooks.S.infoSub = "gpending";
  hooks.S.infoSubKey = "group|900";
  hooks.renderInfo(groupRow);
  await flush();
  const infoEl = byId.get("info");
  assert.ok(vmEnv.textOf(infoEl).includes("Chờ Duyệt 1"));
  assert.ok(vmEnv.textOf(infoEl).includes("Chờ Duyệt 2"));
  assert.ok(infoEl.querySelector(".imember-pending .imember-acts"), "Hàng chờ duyệt có lớp imember-pending và bọc nút imember-acts");

  // Click single "Duyệt" on first pending member
  const approveBtns = vmEnv.findButtons(infoEl, "Duyệt").filter((b) => vmEnv.textOf(b) === "Duyệt");
  approveBtns[0].click();
  await flush();
  const revApprove = svcCalls.find((c) => c.action === "review_pending_member_request");
  assert.ok(revApprove, "Phải gọi review_pending_member_request");
  assert.equal(revApprove.body.groupId, "900");
  assert.equal(revApprove.body.thread_id, "900");
  assert.equal(revApprove.body.type, "group");
  assert.equal(revApprove.body.confirm, true);
  assert.deepEqual(revApprove.body.payload, { members: ["401"], isApprove: true });

  // Remaining pending member 402: cancel reject confirm -> no call, then confirm -> sends isApprove: false
  vmEnv.setConfirmAnswer(false);
  vmEnv.findButtons(infoEl, "Từ chối").find((b) => vmEnv.textOf(b) === "Từ chối").click();
  await flush();
  assert.equal(svcCalls.filter((c) => c.action === "review_pending_member_request").length, 1);

  vmEnv.setConfirmAnswer(true);
  vmEnv.findButtons(infoEl, "Từ chối").find((b) => vmEnv.textOf(b) === "Từ chối").click();
  await flush();
  const revReject = svcCalls.filter((c) => c.action === "review_pending_member_request")[1];
  assert.deepEqual(revReject.body.payload, { members: ["402"], isApprove: false });

  // B. Reset link nhóm (qua trang phụ glink kiểu APK) + Rename group
  hooks.S.infoSub = null;
  hooks.resetInfoCache();
  hooks.renderInfo(groupRow);
  await flush();
  vmEnv.findButtons(infoEl, "Link nhóm")[0].click();
  await flush();
  assert.equal(hooks.S.infoSub, "glink", "Bấm Link nhóm phải mở trang phụ glink");
  byId.get("btn-reset-group-link").click();
  await flush();
  assert.ok(svcCalls.some((c) => c.action === "enable_group_link"), "Đặt lại link gọi enable_group_link");
  vmEnv.findButtons(infoEl.querySelector(".info-h.sub"), "Quay lại")[0].click();
  await flush();
  assert.equal(hooks.S.infoSub, null, "Quay lại từ glink phải về trang Thông tin");

  vmEnv.setPromptAnswer("Tên Nhóm Mới 1214");
  byId.get("btn-rename-group").click();
  await flush();
  assert.equal(svcCalls.find((c) => c.action === "change_group_name").body.name, "Tên Nhóm Mới 1214");
  assert.equal(hooks.S.cur.name, "Tên Nhóm Mới 1214", "Tên nhóm trên S.cur cập nhật ngay");
  assert.equal(byId.get("chat-name").textContent, "Tên Nhóm Mới 1214", "Tiêu đề chat cập nhật ngay");

  // C. Multi-select Add Members modal
  byId.get("btn-add-group-member").click();
  await flush();
  const addDlg = byId.get("addmem-dlg");
  assert.ok(addDlg, "Mở hộp thoại thêm thành viên");
  const cbs = addDlg.querySelectorAll("input[type=checkbox]");
  assert.equal(cbs.length, 2);
  cbs[0].checked = true;
  cbs[0].dispatchEvent({ type: "change" });
  cbs[1].checked = true;
  cbs[1].dispatchEvent({ type: "change" });
  byId.get("addmem-submit").click();
  await flush();
  const addCall = svcCalls.find((c) => c.action === "add_user_to_group");
  assert.equal(addCall.body.member_id, "501,502");

  // D. Leave group modal as Owner: requires new_owner_id, supports silent + prevent_add
  hooks.openLeaveGroupModal(groupRow, { creatorId: "100" }, { owner: "100", admins: ["201"] }, ["100", "201", "202"], (id) => "U" + id);
  const leaveDlg = byId.get("leave-dlg");
  assert.ok(leaveDlg, "Mở hộp thoại rời nhóm");
  byId.get("leave-confirm-btn").click();
  await flush();
  assert.equal(svcCalls.filter((c) => c.action === "leave_group").length, 0, "Trưởng nhóm chưa chọn người kế nhiệm thì không gọi leave_group");

  byId.get("leave-new-owner").value = "201";
  byId.get("leave-silent").checked = true;
  byId.get("leave-prevent-add").checked = true;
  byId.get("leave-confirm-btn").click();
  await flush();
  const leaveCall = svcCalls.find((c) => c.action === "leave_group");
  assert.deepEqual(leaveCall.body, {
    thread_id: "900",
    type: "group",
    silent: true,
    prevent_add: true,
    new_owner_id: "201",
  });

  // E. Disperse group (owner sees «Giải tán nhóm», must type exact group name; cancel or wrong name does NOT call API; deputy & regular do not see it)
  const dispOwner = makeGroupState({ mode: "mobile", myUid: "100", ownerUid: "100", adminIds: ["201"] });
  dispOwner.vmEnv.hooks.S.infoPage = true;
  dispOwner.vmEnv.hooks.S.info = true;
  dispOwner.vmEnv.hooks.renderInfo(dispOwner.groupRow);
  await flush();
  const dispInfo = dispOwner.vmEnv.byId.get("info");
  const dispBtn = dispOwner.vmEnv.findButtons(dispInfo, "Giải tán nhóm")[0];
  assert.ok(dispBtn, "Trưởng nhóm thấy nút Giải tán nhóm");

  dispOwner.vmEnv.setPromptAnswer(null);
  dispBtn.click();
  await flush();
  assert.equal(dispOwner.svcCalls.filter((c) => c.action === "disperse_group").length, 0, "Huỷ nhập tên thì KHÔNG gọi disperse_group");
  assert.equal(dispOwner.vmEnv.hooks.S.groups.some((g) => g.id === "900"), true);

  dispOwner.vmEnv.setPromptAnswer("Sai tên nhóm");
  dispBtn.click();
  await flush();
  assert.equal(dispOwner.svcCalls.filter((c) => c.action === "disperse_group").length, 0, "Nhập sai tên nhóm thì KHÔNG gọi disperse_group");
  assert.equal(dispOwner.vmEnv.hooks.S.groups.some((g) => g.id === "900"), true);
  assert.match(dispOwner.vmEnv.byId.get("toast").textContent, /Tên nhóm không khớp/);

  dispOwner.vmEnv.setPromptAnswer("AI học hỏi");
  dispBtn.click();
  await flush();
  const dispCall = dispOwner.svcCalls.find((c) => c.action === "disperse_group");
  assert.ok(dispCall, "Gõ đúng tên nhóm thì gọi disperse_group");
  assert.equal(dispCall.body.thread_id, "900");
  assert.equal(dispCall.body.type, "group");
  assert.equal(dispOwner.vmEnv.hooks.S.groups.some((g) => g.id === "900"), false, "Xoá nhóm khỏi S.groups sau khi giải tán");
  assert.equal(dispOwner.vmEnv.hooks.S.conv["group|900"], undefined, "Xoá nhóm khỏi S.conv sau khi giải tán");
  assert.equal(dispOwner.vmEnv.hooks.S.cur, null, "Đóng hội thoại hiện tại sau khi giải tán");

  for (const roleOpts of [{ mode: "mobile", myUid: "201", ownerUid: "100", adminIds: ["201"] }, { mode: "mobile", myUid: "203", ownerUid: "100", adminIds: ["201"] }]) {
    const nonOwner = makeGroupState(roleOpts);
    nonOwner.vmEnv.hooks.S.infoPage = true;
    nonOwner.vmEnv.hooks.S.info = true;
    nonOwner.vmEnv.hooks.renderInfo(nonOwner.groupRow);
    await flush();
    assert.equal(nonOwner.vmEnv.findButtons(nonOwner.vmEnv.byId.get("info"), "Giải tán nhóm").length, 0, "Phó nhóm và thành viên thường KHÔNG thấy Giải tán nhóm");
  }
});

test("5. CSS 348px @ 18.8px & màn rộng: không có confirm() trần, lưới 4 cột trên điện thoại, danh sách thành viên & hộp Rời nhóm không tràn", async () => {
  // Phone 4-col grid & compact 2.75rem circles for 348px @ 18.8px
  assert.match(appCss, /html\[data-bp="phone"\]\s*\.info-acts\s*\{[^}]*grid-template-columns:\s*repeat\(4,\s*minmax\(0,\s*1fr\)\)/);
  assert.match(appCss, /html\[data-bp="phone"\]\s*\.info-acts\.cols-3\s*\{[^}]*grid-template-columns:\s*repeat\(3,\s*minmax\(0,\s*1fr\)\)/);
  assert.match(appCss, /html\[data-bp="phone"\]\s*\.iact span\.c\s*\{[^}]*width:\s*2\.75rem;\s*height:\s*2\.75rem/);
  // Non-wrapping member row + ellipsis name + pending wrap
  assert.match(appCss, /\.imember-row\s*\{[^}]*flex-wrap:\s*nowrap/);
  assert.match(appCss, /\.imember-name\s*\{[^}]*white-space:\s*nowrap;\s*overflow:\s*hidden;\s*text-overflow:\s*ellipsis/);
  assert.match(appCss, /\.isec\s+h4\s*\{[^}]*flex-wrap:\s*wrap/);
  assert.match(appCss, /\.imember-pending\s*\{[^}]*flex-wrap:\s*wrap/);
  assert.match(appCss, /\.imember-acts\s*\{[^}]*display:\s*flex/);
  // Responsive modal width cap & checkbox rule separation + overflow guard for leave modal & gmembers tabs
  assert.match(appCss, /\.fwd-box\s*\{[^}]*width:\s*min\(26rem,\s*calc\(100vw - 1\.25rem\)\)/);
  assert.match(appCss, /\.fwd-box\s*\{[^}]*box-sizing:\s*border-box[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)/);
  assert.match(appCss, /\.fwd-box\s*>\s*\*\s*\{[^}]*min-width:\s*0/);
  assert.match(appCss, /\.field\s*\{[^}]*min-width:\s*0;\s*max-width:\s*100%/);
  assert.match(appCss, /\.field input,\s*\.field select\s*\{[^}]*width:\s*100%;\s*max-width:\s*100%;\s*min-width:\s*0;\s*box-sizing:\s*border-box/);
  assert.match(appCss, /\.info \.tabs,\s*\.gmembers-tabs\s*\{[^}]*margin:\s*0[^}]*max-width:\s*100%;\s*box-sizing:\s*border-box/);
  assert.match(appCss, /\.fwd-box\s+input:not\(\[type="checkbox"\]\)/);

  // Verify DOM structure for gmembers-tabs and leave-dlg with long successor name
  const { vmEnv, groupRow } = makeGroupState({ mode: "mobile", myUid: "100", ownerUid: "100", adminIds: ["201"], memberIds: ["100", "201", "202"] });
  vmEnv.hooks.S.infoPage = true;
  vmEnv.hooks.S.info = true;
  vmEnv.hooks.openMembersPage(groupRow, null, "all");
  await flush();
  const tabList = vmEnv.byId.get("info").querySelector('[role="tablist"]');
  assert.ok(tabList && tabList.classList.contains("gmembers-tabs"), "Thanh tab Thành viên phải có lớp gmembers-tabs để bỏ lề âm");

  const longName = "Nguyễn Văn Trưởng Nhóm Kế Nhiệm Rất Dài ".repeat(3).trim();
  vmEnv.hooks.openLeaveGroupModal(groupRow, { creatorId: "100" }, { owner: "100", admins: ["201"] }, ["100", "201"], () => longName);
  const leaveDlg = vmEnv.byId.get("leave-dlg");
  assert.ok(leaveDlg && leaveDlg.querySelector(".fwd-box"));
  const ownerSel = vmEnv.byId.get("leave-new-owner");
  assert.ok(ownerSel && ownerSel.classList.contains("leave-owner-sel"), "Ô chọn người kế nhiệm phải nằm trong .field với lớp leave-owner-sel");
  assert.ok(leaveDlg.querySelector(".field #leave-new-owner"));
  assert.ok(leaveDlg.querySelector(".wp-actions #leave-confirm-btn"));

  // Verify no bare confirm( / window.confirm( in our new group management block (marker-based slice)
  const lines = appJs.split(/\r?\n/);
  const startIdx = lines.findIndex((l) => l.includes("const GROUP_SW"));
  const endIdx = lines.findIndex((l) => l.includes("// ---- cuộc gọi"));
  assert.ok(startIdx >= 0 && endIdx > startIdx, "Phải tìm thấy khối quản lý nhóm theo marker");
  const slice = lines.slice(startIdx, endIdx).join("\n");
  assert.equal(/\b(?:window\.)?confirm\s*\(/.test(slice), false, "Khối quản lý nhóm mới không được gọi confirm() trần");
});

test("6. openUserProfileModal: hiển thị đúng cả phản hồi phẳng Mobile và changed_profiles PC/Web", async () => {
  let profilePayload = {
    userId: "202",
    displayName: "Nguyễn Mobile",
    phoneNumber: "84901234567",
    username: "mobile_user",
    sdob: "01/02/1995",
    gender: 1,
    status: "Xin chào Mobile",
    isFr: 1,
  };
  const { vmEnv, groupRow } = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    onSvc: async (action) => {
      if (action === "get_user_info") return { ok: true, data: profilePayload };
      return undefined;
    },
  });

  // Mobile flat response
  vmEnv.hooks.openMemberMenu(null, groupRow, null, "202");
  let pop = vmEnv.bodyEl.querySelector(".pop");
  pop.querySelectorAll("button").find((b) => vmEnv.textOf(b) === "Xem trang cá nhân").click();
  await flush();

  let dlg = vmEnv.byId.get("member-profile-dlg");
  assert.ok(dlg, "Phải mở hộp thoại trang cá nhân");
  assert.ok(dlg.querySelector(".fwd-box-3"), "Hộp thoại trang cá nhân dùng lớp fwd-box-3");
  let text = vmEnv.textOf(dlg);
  for (const expected of ["Nguyễn Mobile", "202", "mobile_user", "+84901234567", "Nữ", "01/02/1995", "Xin chào Mobile", "Có"]) {
    assert.ok(text.includes(expected), "Mobile profile phải hiển thị: " + expected);
  }

  // PC/Web changed_profiles[uid] response
  profilePayload = {
    changed_profiles: {
      "202": {
        userId: "202",
        displayName: "Trần PC",
        phoneNumber: "84987654321",
        username: "pc_user",
        sdob: "03/04/1992",
        gender: 0,
        status: "PC Bio",
        isFr: 0,
      },
    },
  };
  vmEnv.hooks.openMemberMenu(null, groupRow, null, "202");
  pop = vmEnv.bodyEl.querySelector(".pop");
  pop.querySelectorAll("button").find((b) => vmEnv.textOf(b) === "Xem trang cá nhân").click();
  await flush();

  dlg = vmEnv.byId.get("member-profile-dlg");
  assert.ok(dlg);
  text = vmEnv.textOf(dlg);
  for (const expected of ["Trần PC", "202", "pc_user", "+84987654321", "Nam", "03/04/1992", "PC Bio", "Không"]) {
    assert.ok(text.includes(expected), "PC/Web profile phải hiển thị: " + expected);
  }
});

test("7. openLeaveGroupModal chế độ PC/Web: 2 bước change_group_owner + leave_group và không lặp change_group_owner khi thử lại", async () => {
  // A. Happy path 2-step in PC mode
  const happy = makeGroupState({ mode: "pc", myUid: "100", ownerUid: "100", adminIds: ["201"], memberIds: ["100", "201", "202"] });
  happy.vmEnv.hooks.openLeaveGroupModal(happy.groupRow, { creatorId: "100" }, { owner: "100", admins: ["201"] }, ["100", "201", "202"], (id) => "U" + id);
  assert.equal(happy.vmEnv.byId.get("leave-prevent-add"), undefined, "PC/Web không hiện tuỳ chọn prevent_add");
  happy.vmEnv.byId.get("leave-new-owner").value = "201";
  happy.vmEnv.byId.get("leave-silent").checked = true;
  happy.vmEnv.byId.get("leave-confirm-btn").click();
  await flush();

  const ownerIdx = happy.svcCalls.findIndex((c) => c.action === "change_group_owner");
  const leaveIdx = happy.svcCalls.findIndex((c) => c.action === "leave_group");
  assert.ok(ownerIdx >= 0 && leaveIdx > ownerIdx, "PC/Web phải gọi change_group_owner trước leave_group");
  assert.equal(happy.svcCalls[ownerIdx].body.member_id, "201");
  assert.deepEqual(happy.svcCalls[leaveIdx].body, { thread_id: "900", type: "group", silent: true });
  assert.equal(happy.vmEnv.byId.get("leave-dlg"), undefined, "Đóng hộp thoại sau khi rời nhóm thành công");

  // B. Partial failure: change_group_owner succeeds, leave_group fails -> retry only calls leave_group
  let leaveAttempts = 0;
  const retry = makeGroupState({
    mode: "pc",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202"],
    onSvc: async (action) => {
      if (action === "leave_group") {
        leaveAttempts++;
        if (leaveAttempts === 1) return { ok: false, error: "leave_failed" };
        return { ok: true, data: {} };
      }
      return undefined;
    },
  });
  retry.vmEnv.hooks.openLeaveGroupModal(retry.groupRow, { creatorId: "100" }, { owner: "100", admins: ["201"] }, ["100", "201", "202"], (id) => "U" + id);
  retry.vmEnv.byId.get("leave-new-owner").value = "201";
  retry.vmEnv.byId.get("leave-confirm-btn").click();
  await flush();

  assert.equal(retry.svcCalls.filter((c) => c.action === "change_group_owner").length, 1, "Lần đầu gọi change_group_owner 1 lần");
  assert.equal(retry.svcCalls.filter((c) => c.action === "leave_group").length, 1, "Lần đầu gọi leave_group 1 lần (thất bại)");
  assert.ok(retry.vmEnv.byId.get("leave-dlg"), "leave_group lỗi thì giữ nguyên hộp thoại để thử lại");
  assert.equal(retry.vmEnv.byId.get("leave-confirm-btn").disabled, false, "Bật lại nút Rời nhóm khi lỗi");

  // Retry click
  retry.vmEnv.byId.get("leave-confirm-btn").click();
  await flush();
  assert.equal(retry.svcCalls.filter((c) => c.action === "change_group_owner").length, 1, "Thử lại KHÔNG được gọi change_group_owner lần thứ 2");
  assert.equal(retry.svcCalls.filter((c) => c.action === "leave_group").length, 2, "Thử lại chỉ gọi leave_group lần 2");
  assert.equal(retry.vmEnv.byId.get("leave-dlg"), undefined, "Đóng hộp thoại sau khi thử lại thành công");
});

test("8. lockViewMember=1: ẩn danh sách thành viên ở cả Thông tin và Thành viên với thành viên thường kể cả khi có dữ liệu đệm", async () => {
  const reg = makeGroupState({
    mode: "mobile",
    myUid: "203",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202", "203"],
    setting: { lockViewMember: 1 },
  });
  reg.vmEnv.hooks.S.infoPage = true;
  reg.vmEnv.hooks.S.info = true;
  reg.vmEnv.hooks.renderInfo(reg.groupRow);
  await flush();

  const infoEl = reg.vmEnv.byId.get("info");
  assert.equal(infoEl.querySelectorAll(".imember-row").length, 0, "Thông tin không được dựng 4 hàng thành viên khi lockViewMember=1");
  const membersRow = infoEl.querySelectorAll("button.apk-row").find((button) => reg.vmEnv.textOf(button).startsWith("Thành viên ("));
  assert.ok(membersRow);
  membersRow.click();
  await flush();
  assert.equal(infoEl.querySelectorAll(".imember-row").length, 0, "Trang Thành viên không được dựng 4 hàng thành viên khi lockViewMember=1");
  assert.ok(reg.vmEnv.textOf(infoEl).includes("Trưởng nhóm đã giới hạn xem danh sách thành viên."), "Trang Thành viên phải hiện thông báo giới hạn");
  const searchIn = infoEl.querySelector('input[type="search"]');
  assert.equal(searchIn.hidden, true, "Ẩn ô tìm kiếm khi lockViewMember=1");

  // Deputy / Owner vẫn xem được đầy đủ 4 người
  const admin = makeGroupState({
    mode: "mobile",
    myUid: "201",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202", "203"],
    setting: { lockViewMember: 1 },
  });
  admin.vmEnv.hooks.S.infoPage = true;
  admin.vmEnv.hooks.S.info = true;
  admin.vmEnv.hooks.renderInfo(admin.groupRow);
  await flush();
  assert.equal(admin.vmEnv.byId.get("info").querySelectorAll(".imember-row").length, 0, "Danh sách chỉ xuất hiện ở trang Thành viên");

  admin.vmEnv.hooks.openMembersPage(admin.groupRow, null, "all");
  await flush();
  assert.equal(admin.vmEnv.byId.get("info").querySelectorAll(".imember-row").length, 4, "Phó nhóm vẫn thấy đủ 4 thành viên ở Thành viên");
});

test("9. extractMemberIds & applyLocalGroupMeta: đọc memVerList và giữ đủ UID khi currentMems chỉ trả một phần", async () => {
  // Case A: currentMems chỉ có 2 người nhưng memVerList có đủ 4
  const caseA = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202", "203"],
    onSvc: async (action) => {
      if (action === "get_group_info") {
        return {
          ok: true,
          data: {
            groupId: "900",
            id: "900",
            name: "AI học hỏi",
            creatorId: "100",
            adminIds: ["201"],
            totalMember: 4,
            currentMems: [{ id: "100", displayName: "Chủ Máy" }, { id: "201", displayName: "Bot Thử" }],
            memVerList: ["100_0", "201_2", "202_1", "203_0"],
            setting: {},
          },
        };
      }
      return undefined;
    },
  });
  caseA.vmEnv.hooks.S.infoPage = true;
  caseA.vmEnv.hooks.S.info = true;
  caseA.vmEnv.hooks.renderInfo(caseA.groupRow);
  await flush();
  assert.deepEqual(Array.from(caseA.groupRow.member_ids).slice().sort(), ["100", "201", "202", "203"], "row.member_ids phải giữ đủ 4 UID từ memVerList");
  assert.deepEqual(Array.from(caseA.vmEnv.hooks.S.cur.member_ids).slice().sort(), ["100", "201", "202", "203"], "S.cur.member_ids phải giữ đủ 4 UID");
  assert.deepEqual(Array.from(caseA.vmEnv.hooks.S.groups[0].member_ids).slice().sort(), ["100", "201", "202", "203"], "S.groups[0].member_ids phải giữ đủ 4 UID");

  // Case B: currentMems chỉ có 2 người, KHÔNG có memVerList, totalMember = 4 -> không được cắt cụt danh sách đã biết
  const caseB = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202", "203"],
    onSvc: async (action) => {
      if (action === "get_group_info") {
        return {
          ok: true,
          data: {
            groupId: "900",
            id: "900",
            name: "AI học hỏi",
            creatorId: "100",
            adminIds: ["201"],
            totalMember: 4,
            currentMems: [{ id: "100", displayName: "Chủ Máy" }, { id: "201", displayName: "Bot Thử" }],
            setting: {},
          },
        };
      }
      return undefined;
    },
  });
  caseB.vmEnv.hooks.S.infoPage = true;
  caseB.vmEnv.hooks.S.info = true;
  caseB.vmEnv.hooks.renderInfo(caseB.groupRow);
  await flush();
  assert.deepEqual(Array.from(caseB.groupRow.member_ids).slice().sort(), ["100", "201", "202", "203"], "Phản hồi một phần không được thu hẹp row.member_ids từ 4 xuống 2");
  assert.deepEqual(Array.from(caseB.vmEnv.hooks.S.cur.member_ids).slice().sort(), ["100", "201", "202", "203"], "Phản hồi một phần không được thu hẹp S.cur.member_ids");
  assert.deepEqual(Array.from(caseB.vmEnv.hooks.S.groups[0].member_ids).slice().sort(), ["100", "201", "202", "203"], "Phản hồi một phần không được thu hẹp S.groups[0].member_ids");

  // Case C: Phản hồi đầy đủ sau khi 1 thành viên rời nhóm (memberIds đủ 3, totalMember=3) -> cập nhật đúng còn 3 UID
  const caseC = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    memberIds: ["100", "201", "202", "203"],
    onSvc: async (action) => {
      if (action === "get_group_info") {
        return {
          ok: true,
          data: {
            groupId: "900",
            id: "900",
            name: "AI học hỏi",
            creatorId: "100",
            adminIds: ["201"],
            memberIds: ["100", "201", "202"],
            totalMember: 3,
            currentMems: [{ id: "100" }, { id: "201" }, { id: "202" }],
            setting: {},
          },
        };
      }
      return undefined;
    },
  });
  caseC.vmEnv.hooks.S.infoPage = true;
  caseC.vmEnv.hooks.S.info = true;
  caseC.vmEnv.hooks.renderInfo(caseC.groupRow);
  await flush();
  assert.deepEqual(Array.from(caseC.groupRow.member_ids).slice().sort(), ["100", "201", "202"], "Phản hồi đầy đủ (totalMember=3) phải cập nhật còn đúng 3 UID");
});

test("10. Trang Duyệt thành viên: tải tiếp theo con trỏ hasMore/last_uid trước khi cho Duyệt/Từ chối tất cả", async () => {
  // Case A: 2-page cursor pagination
  const caseA = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    onSvc: async (action, body) => {
      if (action === "get_pending_group_members") {
        if (!body || !body.last_uid) {
          return {
            ok: true,
            data: {
              pending_members: [
                { id: "401", displayName: "Chờ 1" },
                { id: "402", displayName: "Chờ 2" },
              ],
              hasMore: true,
              last_uid: "402",
              total: 4,
            },
          };
        }
        if (body.last_uid === "402") {
          return {
            ok: true,
            data: {
              pending_members: [
                { id: "403", displayName: "Chờ 3" },
                { id: "404", displayName: "Chờ 4" },
              ],
              hasMore: false,
              total: 4,
            },
          };
        }
      }
      return undefined;
    },
  });
  caseA.vmEnv.hooks.S.infoPage = true;
  caseA.vmEnv.hooks.S.info = true;
  caseA.vmEnv.hooks.openPendingPage(caseA.groupRow, null);
  await flush();

  const pendCallsA = caseA.svcCalls.filter((c) => c.action === "get_pending_group_members");
  assert.equal(pendCallsA.length, 2, "Phải gọi get_pending_group_members đủ 2 trang");
  assert.equal(pendCallsA[1].body.last_uid, "402", "Trang 2 phải truyền last_uid=402");
  assert.equal(pendCallsA[1].body.page, 1, "Trang 2 phải truyền page=1");

  const infoA = caseA.vmEnv.byId.get("info");
  const textA = caseA.vmEnv.textOf(infoA);
  for (const expected of ["Yêu cầu đang chờ (4)", "Chờ 1", "Chờ 2", "Chờ 3", "Chờ 4"]) {
    assert.ok(textA.includes(expected), "Trang Duyệt phải hiển thị: " + expected);
  }

  caseA.vmEnv.setConfirmAnswer(true);
  caseA.vmEnv.findButtons(infoA, "Duyệt tất cả")[0].click();
  await flush();
  const revAll = caseA.svcCalls.find((c) => c.action === "review_pending_member_request");
  assert.ok(revAll, "Phải gửi review_pending_member_request khi bấm Duyệt tất cả");
  assert.deepEqual(revAll.body.payload, { members: ["401", "402", "403", "404"], isApprove: true });

  // Case B: page 2 fails -> bulk buttons disabled & #btn-pending-load-more loads page 2
  let reqCount = 0;
  const caseB = makeGroupState({
    mode: "mobile",
    myUid: "100",
    ownerUid: "100",
    adminIds: ["201"],
    onSvc: async (action) => {
      if (action === "get_pending_group_members") {
        reqCount++;
        if (reqCount === 1) {
          return {
            ok: true,
            data: {
              pending_members: [
                { id: "401", displayName: "Chờ 1" },
                { id: "402", displayName: "Chờ 2" },
              ],
              hasMore: true,
              last_uid: "402",
            },
          };
        }
        if (reqCount === 2) {
          return { ok: false, error: "timeout" };
        }
        return {
          ok: true,
          data: {
            pending_members: [{ id: "403", displayName: "Chờ 3" }],
            hasMore: false,
          },
        };
      }
      return undefined;
    },
  });
  caseB.vmEnv.hooks.S.infoPage = true;
  caseB.vmEnv.hooks.S.info = true;
  caseB.vmEnv.hooks.openPendingPage(caseB.groupRow, null);
  await flush();

  const infoB = caseB.vmEnv.byId.get("info");
  const approveAllBtn = caseB.vmEnv.findButtons(infoB, "Duyệt tất cả")[0];
  const rejectAllBtn = caseB.vmEnv.findButtons(infoB, "Từ chối tất cả")[0];
  const loadMoreBtn = caseB.vmEnv.byId.get("btn-pending-load-more");
  assert.ok(loadMoreBtn, "Khi tải trang 2 lỗi phải hiện nút Tải thêm #btn-pending-load-more");
  assert.equal(approveAllBtn.disabled, true, "Khi hasMore=true phải vô hiệu Duyệt tất cả");
  assert.equal(rejectAllBtn.disabled, true, "Khi hasMore=true phải vô hiệu Từ chối tất cả");

  loadMoreBtn.click();
  await flush();
  assert.equal(caseB.vmEnv.byId.get("btn-pending-load-more"), undefined, "Sau khi tải hết phải ẩn nút Tải thêm");
  const approveAllBtnAfter = caseB.vmEnv.findButtons(infoB, "Duyệt tất cả")[0];
  assert.equal(approveAllBtnAfter.disabled, false, "Sau khi tải đủ trang phải bật lại nút Duyệt tất cả");

  caseB.vmEnv.setConfirmAnswer(true);
  approveAllBtnAfter.click();
  await flush();
  const revAllB = caseB.svcCalls.find((c) => c.action === "review_pending_member_request");
  assert.deepEqual(revAllB.body.payload, { members: ["401", "402", "403"], isApprove: true });
});
