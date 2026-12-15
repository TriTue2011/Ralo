"use strict";

// Kiểm thử runtime bằng vm.runInNewContext cho các tính năng:
// - #4: Menu nhiều tài khoản, badge chưa đọc tài khoản khác, thông báo gắn tiền tố tài khoản & tag cô lập theo S.uid
// - #9: Trung tâm thông báo (loadNotifications, syncNotifBadge, renderNotifications, lọc, nhóm ngày, chống XSS, đã xem, mở hội thoại)
// - #3: Xuất hội thoại (buildExportUrl, openExportModal, #btn-info-export trong renderInfo/infoExtras)
// - #3: Sao lưu hằng ngày trong setData() / renderBackupSection()
// - Bảo vệ tương thích Safari 15 cho các hàm mới thêm

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const APP_JS_PATH = path.join(__dirname, "..", "static", "zalo", "app.js");

function parseSimpleSelector(part) {
  const tokens = [];
  const s = String(part || "").trim();
  const re = /(#[A-Za-z0-9_-]+|\.[A-Za-z0-9_-]+|\[[A-Za-z0-9_-]+(?:="[^"]*"|='[^']*')?\]|[A-Za-z0-9_-]+)/g;
  let m;
  while ((m = re.exec(s))) tokens.push(m[1]);
  return tokens;
}

function matchesSimple(node, part) {
  if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
  const tokens = parseSimpleSelector(part);
  if (!tokens.length) return false;
  for (const tok of tokens) {
    if (tok.startsWith("#")) {
      if (node.id !== tok.slice(1)) return false;
    } else if (tok.startsWith(".")) {
      const cls = tok.slice(1);
      if (!String(node.className || "").split(/\s+/).includes(cls)) return false;
    } else if (tok.startsWith("[")) {
      const inner = tok.slice(1, -1);
      const eq = inner.indexOf("=");
      if (eq < 0) {
        if (!node.hasAttribute || !node.hasAttribute(inner)) return false;
      } else {
        const attr = inner.slice(0, eq);
        const rawVal = inner.slice(eq + 1).replace(/^['"]|['"]$/g, "");
        if (!node.getAttribute || node.getAttribute(attr) !== rawVal) return false;
      }
    } else {
      if (String(node.tagName || "").toLowerCase() !== tok.toLowerCase()) return false;
    }
  }
  return true;
}

function queryInRoot(root, selector) {
  const out = [];
  const seen = new Set();
  for (const branch of String(selector || "").split(",")) {
    const sel = branch.trim();
    if (!sel) continue;
    if (sel.startsWith(":scope >")) {
      const sub = sel.slice(":scope >".length).trim();
      for (const c of root?.children || []) {
        if (matchesSimple(c, sub) && !seen.has(c)) {
          seen.add(c);
          out.push(c);
        }
      }
      continue;
    }
    const parts = sel.split(/\s+/).filter(Boolean);
    const collect = (node, idx) => {
      for (const c of node?.children || []) {
        if (matchesSimple(c, parts[idx])) {
          if (idx === parts.length - 1) {
            if (!seen.has(c)) { seen.add(c); out.push(c); }
          } else {
            collect(c, idx + 1);
          }
        }
        collect(c, idx);
      }
    };
    if (parts.length) collect(root, 0);
  }
  return out;
}

function makeEl(id, tag = "div") {
  let text = "";
  let html = "";
  let valueSetExplicitly = false;
  let ownValue = "";
  const attrs = Object.create(null);
  const cssVars = Object.create(null);
  const el = {
    id: id || "",
    nodeType: tag === "#fragment" ? 11 : 1,
    tagName: tag.toUpperCase(),
    style: {
      cssText: "",
      setProperty(k, v) { cssVars[k] = String(v); },
      getPropertyValue(k) { return cssVars[k] || ""; },
      removeProperty(k) { delete cssVars[k]; },
    },
    dataset: {},
    children: [],
    listeners: {},
    firstChild: null,
    parentElement: null,
    parentNode: null,
    get value() {
      if (this.tagName === "SELECT" && !valueSetExplicitly) {
        const opts = this.children.filter((c) => c && c.tagName === "OPTION");
        const sel = opts.find((o) => o.selected) || opts[0];
        return sel ? String(sel.value || "") : "";
      }
      return ownValue;
    },
    set value(v) {
      valueSetExplicitly = true;
      ownValue = String(v ?? "");
    },
    checked: false,
    disabled: false,
    hidden: false,
    selected: false,
    open: false,
    offsetWidth: 180,
    offsetHeight: 160,
    scrollWidth: 0,
    clientWidth: 0,
    scrollHeight: 0,
    clientHeight: 0,
    scrollTop: 0,
    _classSet: new Set(),
    get className() { return [...this._classSet].join(" "); },
    set className(v) { this._classSet = new Set(String(v || "").split(/\s+/).filter(Boolean)); },
    src: "",
    href: "",
    download: "",
    type: "",
    title: "",
    muted: false,
    classList: {
      add(...xs) { xs.forEach((x) => x && el._classSet.add(x)); },
      remove(...xs) { xs.forEach((x) => x && el._classSet.delete(x)); },
      toggle(x, f) {
        if (f === undefined) {
          if (el._classSet.has(x)) el._classSet.delete(x);
          else el._classSet.add(x);
        } else if (f) el._classSet.add(x);
        else el._classSet.delete(x);
        return el._classSet.has(x);
      },
      contains(x) { return el._classSet.has(x); },
    },
    getBoundingClientRect() {
      return { left: 12, top: 12, right: 52, bottom: 52, width: 40, height: 40 };
    },
    addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
    removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
    dispatchEvent(ev) {
      const event = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, ev);
      for (const fn of [...(this.listeners[event.type] || [])]) fn.call(el, event);
      return event;
    },
    appendChild(c) {
      if (!c) return c;
      if (c.nodeType === 11) {
        for (const ch of c.children) { ch.parentNode = this; ch.parentElement = this; }
        this.children.push(...c.children);
        c.children = [];
        this.firstChild = this.children[0] || null;
        return c;
      }
      if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
      this.children.push(c);
      this.firstChild = this.children[0] || null;
      return c;
    },
    insertBefore(c, ref) {
      if (!c) return c;
      if (typeof c === "object") { c.parentNode = this; c.parentElement = this; }
      if (ref) {
        const idx = this.children.indexOf(ref);
        if (idx >= 0) this.children.splice(idx, 0, c);
        else this.children.push(c);
      } else {
        this.children.unshift(c);
      }
      this.firstChild = this.children[0] || null;
      return c;
    },
    append(...cs) {
      for (const c of cs.flat()) {
        if (c === null || c === undefined || c === false) continue;
        this.appendChild(typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) });
      }
    },
    prepend(...cs) {
      const flat = cs.flat().filter((c) => c !== null && c !== undefined && c !== false);
      for (let i = flat.length - 1; i >= 0; i--) {
        const c = flat[i];
        const node = typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) };
        this.insertBefore(node, this.firstChild);
      }
    },
    after(...cs) {
      if (!this.parentNode || !Array.isArray(this.parentNode.children)) return;
      const idx = this.parentNode.children.indexOf(this);
      const ref = idx >= 0 ? this.parentNode.children[idx + 1] || null : null;
      for (const c of cs.flat()) {
        if (c === null || c === undefined || c === false) continue;
        const node = typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) };
        if (ref) this.parentNode.insertBefore(node, ref);
        else this.parentNode.appendChild(node);
      }
    },
    replaceWith(...cs) {
      if (!this.parentNode || !Array.isArray(this.parentNode.children)) return;
      const p = this.parentNode;
      const idx = p.children.indexOf(this);
      const ref = idx >= 0 ? p.children[idx + 1] || null : null;
      this.remove();
      for (const c of cs.flat()) {
        if (c === null || c === undefined || c === false) continue;
        const node = typeof c === "object" ? c : { nodeType: 3, nodeValue: String(c), textContent: String(c) };
        if (ref) p.insertBefore(node, ref);
        else p.appendChild(node);
      }
    },
    replaceChildren(...cs) {
      for (const ch of this.children) {
        if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; }
      }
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
    },
    removeChild(c) {
      this.children = this.children.filter((x) => x !== c);
      this.firstChild = this.children[0] || null;
      if (c && typeof c === "object") { c.parentNode = null; c.parentElement = null; }
      return c;
    },
    focus() {},
    blur() {},
    click() {
      if (this.disabled) return;
      if (typeof this.onSyntheticClick === "function") this.onSyntheticClick();
      this.dispatchEvent({ type: "click" });
    },
    contains(other) {
      if (!other) return false;
      if (other === this) return true;
      for (const c of this.children || []) {
        if (c === other || (c.contains && c.contains(other))) return true;
      }
      return false;
    },
    closest(sel) {
      const branches = String(sel || "").split(",").map((s) => s.trim()).filter(Boolean);
      let cur = this;
      while (cur) {
        if (branches.some((b) => matchesSimple(cur, b))) return cur;
        cur = cur.parentElement || cur.parentNode || null;
      }
      return null;
    },
    setAttribute(k, v) {
      const sv = String(v);
      if (k === "id") this.id = sv;
      else if (k === "class") this.className = sv;
      else if (k === "src") this.src = sv;
      else if (k === "href") this.href = sv;
      else if (k === "download") this.download = sv;
      else if (k === "type") this.type = sv;
      else if (k === "value") this.value = sv;
      else if (k === "checked") this.checked = true;
      else if (k === "selected") this.selected = true;
      else if (k === "disabled") this.disabled = true;
      else if (k === "hidden") this.hidden = true;
      else if (k === "title") this.title = sv;
      if (k.startsWith("data-")) {
        const dk = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        this.dataset[dk] = sv;
      }
      attrs[k] = sv;
    },
    getAttribute(k) { return k in attrs ? attrs[k] : null; },
    hasAttribute(k) { return k in attrs; },
    removeAttribute(k) {
      delete attrs[k];
      if (k === "src") this.src = "";
      else if (k === "href") this.href = "";
      else if (k === "download") this.download = "";
      else if (k === "checked") this.checked = false;
      else if (k === "selected") this.selected = false;
      else if (k === "disabled") this.disabled = false;
      else if (k === "hidden") this.hidden = false;
    },
    querySelector(sel) { return queryInRoot(this, sel)[0] || null; },
    querySelectorAll(sel) { return queryInRoot(this, sel); },
    get innerHTML() { return html; },
    set innerHTML(v) {
      html = String(v ?? "");
      if (html === "") { this.children = []; this.firstChild = null; }
    },
    get textContent() {
      if (this.children.length) return this.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
      return text;
    },
    set textContent(v) {
      const s = String(v ?? "");
      text = s;
      this.children = s ? [{ nodeType: 3, nodeValue: s, textContent: s }] : [];
      this.firstChild = this.children[0] || null;
    },
  };
  return el;
}

function findNode(root, predicate) {
  if (!root || typeof root !== "object") return null;
  if (predicate(root)) return root;
  for (const c of root.children || []) {
    const hit = findNode(c, predicate);
    if (hit) return hit;
  }
  return null;
}

function findById(root, id) {
  return findNode(root, (n) => n.id === id);
}

function flushAsync() {
  return new Promise((resolve) => setImmediate(resolve));
}

function createHarness(opts = {}) {
  const elements = new Map();
  const docListeners = new Map();
  const timers = [];
  const intervals = [];
  const fetchCalls = [];
  const ipcMessages = [];
  const notifications = [];
  const confirmCalls = [];
  const createdObjectUrls = [];
  const revokedObjectUrls = [];
  const anchorClicks = [];
  let blobSeq = 0;
  let reloadCalls = 0;
  let confirmResult = opts.confirmResult ?? true;
  let nowMs = opts.startNowMs ?? new Date(2026, 11, 5, 14, 0, 0, 0).getTime();
  let currentUid = String(opts.uid ?? "1001");
  let currentDesktop = opts.desktop ?? "";

  let statusResponse = opts.statusResponse ?? null;
  let accountsResponse = opts.accountsResponse ?? { accounts: [] };
  let accountsDefaultResponse = opts.accountsDefaultResponse ?? { ok: true };
  let notificationsResponse = opts.notificationsResponse ?? { items: [], unread: 0, counts: { all: 0, unread: 0 } };
  let notificationsReadResponse = opts.notificationsReadResponse ?? { ok: true };
  let retentionResponse = opts.retentionResponse ?? { usage: { messages: 12, threads: 3, messages_bytes: 2048, files_bytes: 1024, sync_bytes: 512 }, settings: { mode: "local" } };
  let backupGetResponse = opts.backupGetResponse ?? {
    config: { enabled: true, time: "03:00", keep: 7 },
    backups: [{ name: "ralo-2026-12-05.tar.gz", size: 4096, ts: Math.floor(nowMs / 1000) }],
  };
  let backupPostResponse = opts.backupPostResponse ?? { ok: true };
  let backupRunResponse = opts.backupRunResponse ?? { ok: true };
  let exportHandler = opts.exportHandler ?? null;
  let backupDownloadHandler = opts.backupDownloadHandler ?? null;

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const ensureEl = (id, tag = "div") => {
    const el = makeEl(id, tag);
    elements.set(id, el);
    body.appendChild(el);
    return el;
  };

  for (const id of [
    "app", "mainpane", "pane-chat", "pane-empty", "pane-notifications", "pane-settings",
    "pane-contacts", "pane-calls", "pane-watch", "pane-feed", "pane-cloud", "pane-services",
    "msgs", "msg-in", "q", "list", "list-foot", "chips", "info",
    "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog",
    "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload",
    "btn-notif-refresh", "btn-feed-refresh", "btn-scroll-bottom",
    "chat-back", "me-btn", "qr", "qr-choose", "qr-scan", "qr-status",
    "qr-slot", "qr-again", "qr-back", "qr-switch", "stickers", "emoji", "mentions", "callcard", "vidwin",
    "dot-chats", "dot-watch", "dot-calls", "dot-notifications",
    "toast", "chat-notice", "chat-av", "chat-name", "chat-sub",
    "selbar", "file-in", "img-in", "contacts-page", "contacts-title", "set-page",
    "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub",
    "notif-page", "notif-sub", "quick-msgs",
  ]) {
    const el = ensureEl(id);
    if (id === "pane-chat") {
      const head = makeEl("", "div");
      head.className = "head";
      head.append(makeEl("", "div"));
      el.append(head);
    }
    if (id === "pane-settings") {
      const hn = makeEl("", "div");
      hn.className = "head-name";
      el.append(hn);
    }
    if (id === "mainpane") {
      const comp = makeEl("composer", "div");
      const ci = makeEl("", "div");
      ci.className = "cinput";
      comp.append(ci);
      el.append(comp);
    }
  }
  const qWrap1 = makeEl("", "div");
  const qWrap2 = makeEl("", "div");
  qWrap2.appendChild(elements.get("q"));
  qWrap1.appendChild(qWrap2);
  body.appendChild(qWrap1);

  const document = {
    activeElement: body,
    body,
    documentElement,
    hidden: false,
    title: "Ralo",
    getElementById: (id) => findById(body, String(id)) || elements.get(String(id)) || null,
    querySelector: (sel) => queryInRoot(body, sel)[0] || null,
    querySelectorAll: (sel) => queryInRoot(body, sel),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createTextNode: (v) => ({ nodeType: 3, nodeValue: String(v ?? ""), textContent: String(v ?? "") }),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createElement: (tag) => {
      const el = makeEl("", tag);
      if (String(tag).toLowerCase() === "a") {
        el.onSyntheticClick = () => {
          anchorClicks.push({ href: el.href, download: el.download });
        };
      }
      return el;
    },
    addEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      list.push({ fn, cap: !!cap });
      docListeners.set(t, list);
    },
    removeEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      docListeners.set(t, list.filter((x) => x.fn !== fn || x.cap !== !!cap));
    },
    dispatchEvent(ev) {
      const event = Object.assign({ target: body, preventDefault() {}, stopPropagation() {} }, ev);
      for (const x of [...(docListeners.get(event.type) || [])]) x.fn.call(document, event);
      return event;
    },
  };

  class FakeBlob {
    constructor(parts = [], options = {}) {
      const bufs = parts.map((p) => (p instanceof Uint8Array ? Buffer.from(p) : Buffer.from(String(p))));
      this._buf = Buffer.concat(bufs);
      this.size = this._buf.length;
      this.type = options.type || "";
    }
    async arrayBuffer() {
      return this._buf.buffer.slice(this._buf.byteOffset, this._buf.byteOffset + this._buf.byteLength);
    }
    textSync() {
      return this._buf.toString("utf8");
    }
  }

  class FakeDate extends Date {
    constructor(...args) {
      super(...(args.length ? args : [nowMs]));
    }
    static now() { return nowMs; }
  }

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; }
    addEventListener() {}
    close() {}
  }

  class FakeAudioContext {
    constructor() {
      this.sampleRate = 16000;
      this.currentTime = 0;
      this.state = "running";
      this.destination = {};
    }
    async resume() {}
    async close() {}
    createGain() { return { connect() {}, gain: { value: 0 } }; }
    createOscillator() { return { frequency: { value: 0 }, connect() {}, start() {}, stop() {} }; }
  }

  class FakeURL extends URL {
    static createObjectURL(blob) {
      const u = "blob:ralo-test/" + (++blobSeq);
      createdObjectUrls.push({ url: u, blob });
      return u;
    }
    static revokeObjectURL(u) {
      revokedObjectUrls.push(String(u));
    }
  }

  const storage = new Map();
  if (opts.storage) {
    for (const [k, v] of Object.entries(opts.storage)) storage.set(k, String(v));
  }
  let hook = null;

  const fetch = async (url, init = {}) => {
    const u = String(url);
    const base = u.split("?")[0];
    const method = (init.method || "GET").toUpperCase();
    const parsedBody = typeof init.body === "string" ? (() => { try { return JSON.parse(init.body); } catch { return init.body; } })() : init.body;
    fetchCalls.push({ url: u, base, method, headers: init.headers || {}, body: parsedBody });

    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => (opts.appStatus || { logged_in: true, desktop: currentDesktop }) };
    if (base === "/api/status") {
      if (typeof statusResponse === "function") return statusResponse(u, init);
      return { ok: true, status: 200, json: async () => (statusResponse || { login: true, uid: currentUid }) };
    }
    if (base === "/api/accounts") return { ok: true, status: 200, json: async () => accountsResponse };
    if (base === "/api/accounts/default") {
      if (typeof accountsDefaultResponse === "function") return accountsDefaultResponse(u, init);
      return { ok: true, status: 200, json: async () => accountsDefaultResponse };
    }
    if (base === "/api/notifications") {
      if (typeof notificationsResponse === "function") return notificationsResponse(u, init);
      return { ok: true, status: 200, json: async () => notificationsResponse };
    }
    if (base === "/api/notifications/read") {
      if (typeof notificationsReadResponse === "function") return notificationsReadResponse(u, init);
      return { ok: true, status: 200, json: async () => notificationsReadResponse };
    }
    if (base === "/api/retention") return { ok: true, status: 200, json: async () => retentionResponse };
    if (base === "/api/backup") {
      if (method === "POST") {
        if (typeof backupPostResponse === "function") return backupPostResponse(u, init);
        return { ok: true, status: 200, json: async () => backupPostResponse };
      }
      return { ok: true, status: 200, json: async () => backupGetResponse };
    }
    if (base === "/api/backup/run") return { ok: true, status: 200, json: async () => backupRunResponse };
    if (base.startsWith("/api/backup/download/")) {
      if (typeof backupDownloadHandler === "function") return backupDownloadHandler(u, init);
      const fname = decodeURIComponent(base.slice("/api/backup/download/".length));
      return {
        ok: true,
        status: 200,
        headers: { get: (k) => (k.toLowerCase() === "content-disposition" ? `attachment; filename="${fname}"` : null) },
        blob: async () => new FakeBlob(["backup-archive-bytes"], { type: "application/gzip" }),
      };
    }
    if (/^\/api\/thread\/[^/]+\/export$/.test(base)) {
      if (typeof exportHandler === "function") return exportHandler(u, init);
      return {
        ok: true,
        status: 200,
        headers: { get: (k) => (k.toLowerCase() === "content-disposition" ? "attachment; filename*=UTF-8''xuat-hoi-thoai.html" : null) },
        blob: async () => new FakeBlob(["<html>ok</html>"], { type: "text/html" }),
      };
    }
    if (/^\/api\/thread\/[^/]+\/history$/.test(base)) {
      return { ok: true, status: 200, json: async () => ({ messages: [], has_more: false, next_offset: 0 }) };
    }
    if (/^\/api\/thread\/[^/]+\/files$/.test(base)) {
      return { ok: true, status: 200, json: async () => ({ files: {} }) };
    }
    if (/^\/api\/thread\/[^/]+\/reactions$/.test(base)) {
      return { ok: true, status: 200, json: async () => ({ reactions: {} }) };
    }
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ threads: opts.threads || [] }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    if (base === "/api/desktop/devices") return { ok: true, status: 200, json: async () => ({ ok: true, devices: { mic: [], cam: [], spk: [] } }) };
    if (base === "/api/settings/theme_sync") return { ok: true, status: 200, json: async () => ({ ok: true, enabled: true }) };
    if (base === "/api/settings/appearance") return { ok: true, status: 200, json: async () => ({ ok: true, settings: {} }) };
    if (base === "/api/settings/wallpapers") return { ok: true, status: 200, json: async () => ({ ok: true, settings: {} }) };
    if (base.startsWith("/api/svc/")) {
      const action = base.slice("/api/svc/".length);
      if (action === "get_mute") return { ok: true, status: 200, json: async () => ({ ok: true, data: { chatEntries: [], groupChatEntries: [] } }) };
      if (action === "get_group_info") return { ok: true, status: 200, json: async () => ({ ok: true, data: { gridInfoMap: {} } }) };
      if (action === "get_hidden_conversations") return { ok: true, status: 200, json: async () => ({ ok: true, data: { threads: [] } }) };
      if (action === "get_block_list") return { ok: true, status: 200, json: async () => ({ ok: true, data: { profiles: [] } }) };
      if (action === "get_pin_conversations") return { ok: true, status: 200, json: async () => ({ ok: true, data: { conversations: [] } }) };
      if (action === "get_list_board") return { ok: true, status: 200, json: async () => ({ ok: true, data: { items: [] } }) };
      if (action === "get_group_link") return { ok: true, status: 200, json: async () => ({ ok: true, data: { enabled: 0 } }) };
      if (action === "get_my_profile") return { ok: true, status: 200, json: async () => ({ ok: true, data: { profile: { displayName: "Tôi" } } }) };
      return { ok: true, status: 200, json: async () => ({ ok: true, data: {} }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  class FakeNotification {
    static permission = opts.notificationPermission ?? "granted";
    static async requestPermission() { return FakeNotification.permission; }
    constructor(title, options) {
      this.title = title;
      this.options = options || {};
      this.onclick = null;
      notifications.push(this);
    }
    close() {}
  }

  const sandbox = {
    console: { ...console, warn() {}, debug() {}, log() {} },
    Math, Date: FakeDate, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    Int16Array, Float32Array, Uint8Array, ArrayBuffer, URLSearchParams, Intl, Buffer,
    URL: FakeURL,
    Blob: FakeBlob,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    atob: (b64) => Buffer.from(b64, "base64").toString("binary"),
    btoa: (bin) => Buffer.from(bin, "binary").toString("base64"),
    AbortController: class { constructor() { this.signal = {}; this.aborted = false; } abort() { this.aborted = true; } },
    setTimeout: (fn, ms) => { const item = { id: timers.length + 1, fn, ms, cleared: false }; timers.push(item); return item.id; },
    clearTimeout: (id) => { const item = timers.find((x) => x.id === id); if (item) item.cleared = true; },
    setInterval: (fn, ms) => { const item = { id: intervals.length + 1, fn, ms, cleared: false }; intervals.push(item); return item.id; },
    clearInterval: (id) => { const item = intervals.find((x) => x.id === id); if (item) item.cleared = true; },
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: opts.isSecureContext ?? true,
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    addEventListener() {},
    removeEventListener() {},
    document,
    navigator: {
      mediaDevices: {
        enumerateDevices: async () => [],
        getUserMedia: async () => { throw new Error("no media in harness"); },
      },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    ipc: opts.ipc === null ? null : {
      postMessage(msg) { ipcMessages.push(JSON.parse(String(msg))); },
    },
    Notification: FakeNotification,
    confirm: (msg) => { confirmCalls.push(String(msg)); return confirmResult; },
    prompt: (_msg, defVal) => defVal ?? "",
    location: {
      origin: "http://127.0.0.1:8080",
      href: opts.href ?? "http://127.0.0.1:8080/",
      search: opts.search ?? "",
      pathname: "/",
      protocol: "http:",
      host: "127.0.0.1:8080",
      reload() { reloadCalls++; },
      hash: "",
    },
    history: { replaceState() {}, pushState() {} },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    Image: class { set src(v) { this._src = v; } get src() { return this._src || ""; } },
    fetch,
    performance: { now: () => nowMs },
    window: null,
    self: null,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };

  const code = fs.readFileSync(APP_JS_PATH, "utf8");
  vm.runInNewContext(fs.readFileSync(path.join(path.dirname(APP_JS_PATH), "errors.js"), "utf8"), sandbox, { filename: "static/zalo/errors.js" });
  vm.runInNewContext(code, sandbox, { filename: "static/zalo/app.js" });

  hook.S.uid = currentUid;
  hook.S.desktop = currentDesktop;

  return {
    hook,
    sandbox,
    document,
    timers,
    fetchCalls,
    ipcMessages,
    notifications,
    confirmCalls,
    createdObjectUrls,
    revokedObjectUrls,
    anchorClicks,
    localStorage: sandbox.localStorage,
    getNowMs: () => nowMs,
    setNowMs: (ms) => { nowMs = ms; },
    setLocalClock: (hh, mm, baseDate = [2026, 11, 5]) => {
      nowMs = new Date(baseDate[0], baseDate[1], baseDate[2], hh, mm, 0, 0).getTime();
    },
    setDesktop: (d) => { currentDesktop = d; hook.S.desktop = d; },
    setConfirmResult: (v) => { confirmResult = !!v; },
    getReloadCalls: () => reloadCalls,
    setStatusResponse: (r) => { statusResponse = r; },
    setAccountsResponse: (r) => { accountsResponse = r; },
    setAccountsDefaultResponse: (r) => { accountsDefaultResponse = r; },
    setNotificationsResponse: (r) => { notificationsResponse = r; },
    setNotificationsReadResponse: (r) => { notificationsReadResponse = r; },
    setRetentionResponse: (r) => { retentionResponse = r; },
    setBackupGetResponse: (r) => { backupGetResponse = r; },
    setBackupPostResponse: (r) => { backupPostResponse = r; },
    setBackupRunResponse: (r) => { backupRunResponse = r; },
    setExportHandler: (fn) => { exportHandler = fn; },
    setBackupDownloadHandler: (fn) => { backupDownloadHandler = fn; },
    getDocListenerCount: (t) => (docListeners.get(t) || []).length,
    flushTimers: (minMs = 0) => {
      for (const t of [...timers]) {
        if (!t.cleared && t.ms >= minMs) {
          t.cleared = true;
          t.fn();
        }
      }
    },
    notifyIpcMessages: () => ipcMessages.filter((x) => x.type === "notify_message"),
    resetCounters: () => {
      fetchCalls.length = 0;
      ipcMessages.length = 0;
      notifications.length = 0;
      confirmCalls.length = 0;
      createdObjectUrls.length = 0;
      revokedObjectUrls.length = 0;
      anchorClicks.length = 0;
      reloadCalls = 0;
    },
  };
}

describe("1. Menu nhiều tài khoản, badge chưa đọc & thông báo gắn tiền tố tài khoản (#4)", () => {
  it("accName ưu tiên label > display_name > phonenum > uid và accountSubtitle tạo phụ đề gọn sạch", () => {
    const { hook } = createHarness();
    assert.equal(hook.accName({ label: "Công việc", display_name: "An", phonenum: "0901", uid: "11" }), "Công việc");
    assert.equal(hook.accName({ label: "", display_name: "An", phonenum: "0901", uid: "11" }), "An");
    assert.equal(hook.accName({ phonenum: "0901", uid: "11" }), "0901");
    assert.equal(hook.accName({ uid: "11" }), "11");
    assert.equal(hook.accName(null), "");

    assert.equal(
      hook.accountSubtitle({ label: "Công việc", display_name: "Nguyễn An", phonenum: "0901234567", uid: "11", login: true }),
      "Nguyễn An · 0901234567"
    );
    assert.equal(
      hook.accountSubtitle({ display_name: "Nguyễn An", phonenum: "0901234567", uid: "11", login: true }),
      "0901234567"
    );
    assert.equal(
      hook.accountSubtitle({ display_name: "Nguyễn An", phonenum: "Nguyễn An", uid: "11", login: false }),
      "chưa đăng nhập"
    );
    assert.equal(hook.accountSubtitle(null), "");
  });

  it("refreshAccounts() + syncAccountBadge() cập nhật #dot-accounts theo tổng chưa đọc tài khoản khác và ẩn khi bằng 0", async () => {
    const env = createHarness({ uid: "1001" });
    const { hook, document } = env;

    env.setAccountsResponse({
      accounts: [
        { uid: "1001", label: "Chính", unread: 9, default: true, login: true },
        { uid: "1002", label: "Phụ A", unread: 4, default: false, login: true },
        { uid: "1003", label: "Phụ B", unread: 3, default: false, login: true },
      ],
    });
    await hook.refreshAccounts();
    const dot = document.getElementById("dot-accounts");
    assert.ok(dot, "#dot-accounts phải được tạo khi tài khoản khác có tin chưa đọc");
    assert.equal(dot.textContent, "7");
    assert.equal(dot.hidden, false);

    // Vượt quá 99 hiển thị 99+
    env.setAccountsResponse({
      accounts: [
        { uid: "1001", label: "Chính", unread: 1, default: true, login: true },
        { uid: "1002", label: "Phụ A", unread: 105, default: false, login: true },
      ],
    });
    await hook.refreshAccounts();
    assert.equal(document.getElementById("dot-accounts").textContent, "99+");

    // Khi chỉ tài khoản hiện tại có unread, tài khoản khác = 0 ⇒ ẩn/xoá #dot-accounts
    env.setAccountsResponse({
      accounts: [
        { uid: "1001", label: "Chính", unread: 12, default: true, login: true },
        { uid: "1002", label: "Phụ A", unread: 0, default: false, login: true },
      ],
    });
    await hook.refreshAccounts();
    const cleared = document.getElementById("dot-accounts");
    assert.ok(!cleared || cleared.hidden, "#dot-accounts phải bị ẩn hoặc xoá khi tổng unread tài khoản khác = 0");
  });

  it("avatarMenu() tải /api/accounts, dựng các mục .pop-acc đủ avatar + tên + phụ đề + badge, xác nhận rồi gọi POST /api/accounts/default + reloadApp", async () => {
    const env = createHarness({ uid: "1001" });
    const { hook, document } = env;

    env.setAccountsResponse({
      accounts: [
        { uid: "1001", label: "Công việc", display_name: "An Nguyễn", phonenum: "0901", unread: 2, default: true, login: true, avatar: "https://example.com/a1.jpg" },
        { uid: "1002", label: "Gia đình", display_name: "Bình Trần", phonenum: "0902", unread: 5, default: false, login: true },
      ],
    });

    await hook.avatarMenu(document.getElementById("me-btn"));
    assert.ok(env.fetchCalls.some((c) => c.base === "/api/accounts" && c.method === "GET"));

    const pop = document.querySelector(".pop");
    assert.ok(pop, "popup menu tài khoản phải xuất hiện");
    const accItems = pop.querySelectorAll(".pop-acc");
    assert.equal(accItems.length, 2);

    assert.ok(accItems[0].querySelector(".av"));
    assert.equal(accItems[0].querySelector(".pop-acc-name").textContent, "✓ Công việc");
    assert.equal(accItems[0].querySelector(".pop-acc-sub").textContent, "An Nguyễn · 0901");
    assert.equal(accItems[0].querySelector(".pop-acc-badge").textContent, "2");

    assert.equal(accItems[1].querySelector(".pop-acc-name").textContent, "Gia đình");
    assert.equal(accItems[1].querySelector(".pop-acc-sub").textContent, "Bình Trần · 0902");
    assert.equal(accItems[1].querySelector(".pop-acc-badge").textContent, "5");

    // Bấm hủy ở uiConfirm ⇒ không gọi POST /api/accounts/default và không reload
    env.setConfirmResult(false);
    accItems[1].click();
    await flushAsync();
    assert.equal(env.confirmCalls.length, 1);
    assert.equal(env.fetchCalls.filter((c) => c.base === "/api/accounts/default").length, 0);
    assert.equal(env.getReloadCalls(), 0);

    // Mở lại và bấm đồng ý ⇒ gọi POST /api/accounts/default { uid: "1002" } rồi reloadApp()
    await hook.avatarMenu(document.getElementById("me-btn"));
    const accItems2 = document.querySelector(".pop").querySelectorAll(".pop-acc");
    env.setConfirmResult(true);
    accItems2[1].click();
    await flushAsync();
    const postDefault = env.fetchCalls.find((c) => c.base === "/api/accounts/default" && c.method === "POST");
    assert.ok(postDefault, "phải gọi POST /api/accounts/default");
    assert.deepEqual(postDefault.body, { uid: "1002" });
    env.flushTimers(400);
    assert.equal(env.getReloadCalls(), 1, "phải gọi reloadApp() sau khi đổi tài khoản");
  });

  it("reloadApp() xoá hoặc cập nhật ?account=, avatarMenu() đánh dấu theo S.uid và bắt lỗi mạng không unhandled rejection", async () => {
    const env = createHarness({
      uid: "1002",
      href: "http://127.0.0.1:8080/?account=1001&tab=chats",
      search: "?account=1001&tab=chats",
    });
    const { hook, document, sandbox } = env;

    // Gọi reloadApp() không truyền uid ⇒ gỡ ?account= và giữ nguyên các query khác
    hook.reloadApp();
    assert.equal(sandbox.location.href, "http://127.0.0.1:8080/?tab=chats");
    assert.equal(env.getReloadCalls(), 0);

    // Gọi reloadApp("1002") khi URL đang có ?account=1001 ⇒ cập nhật ?account=1002
    sandbox.location.href = "http://127.0.0.1:8080/?account=1001&tab=chats";
    sandbox.location.search = "?account=1001&tab=chats";
    hook.reloadApp("1002");
    assert.equal(sandbox.location.href, "http://127.0.0.1:8080/?account=1002&tab=chats");

    // avatarMenu(): khi S.uid="1002" khác default="1001", dấu ✓ nằm ở "1002" và bấm "1001" được phép chuyển + cập nhật ?account=1001
    sandbox.location.href = "http://127.0.0.1:8080/?account=1002";
    sandbox.location.search = "?account=1002";
    env.setAccountsResponse({
      accounts: [
        { uid: "1001", label: "Chính", default: true, login: true },
        { uid: "1002", label: "Phụ", default: false, login: true },
      ],
    });
    await hook.avatarMenu(document.getElementById("me-btn"));
    const accItems = document.querySelector(".pop").querySelectorAll(".pop-acc");
    assert.equal(accItems[0].querySelector(".pop-acc-name").textContent, "Chính");
    assert.equal(accItems[1].querySelector(".pop-acc-name").textContent, "✓ Phụ");

    // Lỗi mạng ở POST /api/accounts/default ⇒ bắt gọn và hiện toast, không ném unhandled rejection
    env.setAccountsDefaultResponse(async () => { throw new Error("network_down"); });
    env.setConfirmResult(true);
    accItems[0].click();
    await flushAsync();
    assert.equal(document.getElementById("toast").textContent, sandbox.RaloErrors.text("Không đổi được: network_down"));
    assert.equal(sandbox.location.href, "http://127.0.0.1:8080/?account=1002");

    // Thành công ⇒ cập nhật URL thành ?account=1001
    env.setAccountsDefaultResponse({ ok: true });
    await hook.avatarMenu(document.getElementById("me-btn"));
    document.querySelector(".pop").querySelectorAll(".pop-acc")[0].click();
    await flushAsync();
    env.flushTimers(400);
    assert.equal(sandbox.location.href, "http://127.0.0.1:8080/?account=1001");
  });

  it("notifyIncoming() gắn tiền tố [AccountLabel] và tag cô lập theo S.uid cho cả Browser Notification lẫn macOS IPC, vẫn tôn trọng Quiet Hours, mute và @mention", () => {
    const env = createHarness({ uid: "2001", desktop: "" });
    const { hook, document } = env;
    env.localStorage.setItem("zalo-notify", "1");
    document.hidden = true;
    hook.S.accounts = [
      { uid: "2001", label: "Kinh doanh", display_name: "Shop A", login: true },
      { uid: "2002", label: "Cá nhân", login: true },
    ];

    const conv = { thread_type: "group", thread_id: "g99", peer: "Nhóm Dự Án" };
    const msg = { text: "Báo cáo mới", sender_id: "u5", raw: {} };

    // 1) Browser Notification
    hook.notifyIncoming(conv, msg, "group", "g99");
    assert.equal(env.notifications.length, 1);
    assert.equal(env.notifications[0].title, "[Kinh doanh] Nhóm Dự Án");
    assert.equal(env.notifications[0].options.tag, "2001|group|g99");
    assert.equal(env.notifications[0].options.body, "Báo cáo mới");

    // 2) macOS IPC
    env.resetCounters();
    env.setDesktop("macos");
    hook.notifyIncoming(conv, msg, "group", "g99");
    assert.equal(env.notifications.length, 0);
    const ipcNotes = env.notifyIpcMessages();
    assert.equal(ipcNotes.length, 1);
    assert.equal(ipcNotes[0].title, "[Kinh doanh] Nhóm Dự Án");
    assert.equal(ipcNotes[0].tag, "2001|group|g99");

    // 3) Quiet Hours đang bật (lịch khác mặc định 21:00–06:00) ⇒ chặn cả Notification & IPC lúc 21:30
    env.resetCounters();
    env.setLocalClock(21, 30);
    hook.setQuietHours({ enabled: true, from: "21:00", to: "06:00" });
    hook.notifyIncoming(conv, msg, "group", "g99");
    env.setDesktop("");
    hook.notifyIncoming(conv, msg, "group", "g99");
    assert.equal(env.notifyIpcMessages().length, 0);
    assert.equal(env.notifications.length, 0);

    // 4) Tắt Quiet Hours, bật mute cho g99 ⇒ chặn tin thường, nhưng cho qua khi @mention mình
    hook.setQuietHours({ enabled: false, from: "21:00", to: "06:00" });
    hook.setLocalMute({ type: "group", id: "g99" }, -1);
    hook.notifyIncoming(conv, msg, "group", "g99");
    assert.equal(env.notifications.length, 0);

    const mentionMsg = {
      text: "@Tôi xem gấp",
      sender_id: "u5",
      raw: { mentions: [{ uid: "2001", pos: 0, len: 4 }] },
    };
    hook.notifyIncoming(conv, mentionMsg, "group", "g99");
    assert.equal(env.notifications.length, 1);
    assert.equal(env.notifications[0].title, "[Kinh doanh] Nhóm Dự Án");
    assert.equal(env.notifications[0].options.tag, "2001|group|g99");
  });
});

describe("2. Trung tâm thông báo (#9)", () => {
  it("loadNotifications() gọi /api/notifications?limit=100, nạp S.notif và cập nhật #dot-notifications (ẩn khi 0, 99+ khi > 99)", async () => {
    const env = createHarness({ uid: "1001" });
    const { hook, document } = env;

    env.setNotificationsResponse({
      items: [{ id: "n1", kind: "mention", title: "An nhắc bạn", unread: true, ts: 1700000000 }],
      unread: 0,
      counts: { all: 1, unread: 0, mention: 1 },
    });
    await hook.loadNotifications(true);
    const call = env.fetchCalls.find((c) => c.base === "/api/notifications");
    assert.ok(call && call.url.includes("limit=100"), "phải gọi /api/notifications?limit=100");
    const dot = document.getElementById("dot-notifications");
    assert.equal(dot.hidden, true);
    assert.equal(dot.textContent, "");

    env.setNotificationsResponse({
      items: [{ id: "n2", kind: "missed_call", title: "Nhỡ", unread: true, ts: 1700000100 }],
      unread: 120,
      counts: { all: 120, unread: 120, missed_call: 120 },
    });
    await hook.loadNotifications(true);
    assert.equal(dot.hidden, false);
    assert.equal(dot.textContent, "99+");
    assert.equal(hook.S.notif.items.length, 1);
    assert.equal(hook.S.notif.unread, 120);
  });

  it("renderNotifications() vẽ chip đếm thật, nhóm Hôm nay / Trước đó, thoát HTML an toàn, Đã xem / Tất cả đã xem và bấm mở hội thoại", async () => {
    const env = createHarness({ uid: "1001" });
    env.setLocalClock(15, 0, [2026, 11, 5]);
    const { hook, document } = env;

    const todaySec = Math.floor(new Date(2026, 11, 5, 10, 30, 0, 0).getTime() / 1000);
    const earlierSec = Math.floor(new Date(2026, 11, 3, 9, 0, 0, 0).getTime() / 1000);
    const xssTitle = '<img src=x onerror="window.__xss=1">';
    const xssBody = '<script>throw new Error("xss")</script>Nội dung an toàn';

    const items = [
      { id: "n1", kind: "mention", title: xssTitle, body: xssBody, unread: true, ts: todaySec, thread_type: "group", thread_id: "g1" },
      { id: "n2", kind: "missed_call", title: "Cuộc gọi nhỡ từ Bình", body: "", unread: true, ts: earlierSec, thread_type: "user", thread_id: "u2" },
      { id: "n3", kind: "friend_request", title: "Lời mời kết bạn", unread: false, ts: earlierSec },
      { id: "n4", kind: "sync_error", title: "Lỗi đồng bộ", unread: false, ts: earlierSec },
    ];
    env.setNotificationsResponse({
      items,
      unread: 2,
      counts: { all: 4, unread: 2, mention: 1, missed_call: 1, friend_request: 1, sync_error: 1 },
    });

    hook.S.friends = [{ type: "user", id: "u2", name: "Bình" }];
    hook.S.groups = [{ type: "group", id: "g1", name: "Nhóm G1" }];

    await hook.loadNotifications(false);
    hook.setTab("notifications");

    const page = document.getElementById("notif-page");
    const chips = page.querySelectorAll("[data-notif-filter]");
    assert.deepEqual(
      chips.map((c) => c.textContent),
      ["Tất cả (4)", "Chưa đọc (2)", "Nhắc đến (1)", "Cuộc gọi nhỡ (1)", "Lời mời kết bạn (1)", "Lỗi đồng bộ (1)"]
    );

    // Nhóm ngày địa phương: Hôm nay vs Trước đó
    const groupTitles = page.querySelectorAll(".notif-group-title").map((x) => x.textContent);
    assert.deepEqual(groupTitles, ["Hôm nay", "Trước đó"]);

    // Chống XSS: render bằng text node / textContent, không có innerHTML hay thẻ img/script
    const firstTitleEl = page.querySelector(".notif-title");
    const firstBodyEl = page.querySelector(".notif-body");
    assert.equal(firstTitleEl.textContent, xssTitle);
    assert.equal(firstBodyEl.textContent, xssBody);
    assert.equal(firstTitleEl.innerHTML, "");
    assert.equal(firstBodyEl.innerHTML, "");
    assert.equal(page.querySelectorAll("script").length, 0);
    assert.equal(page.querySelectorAll("img").length, 0);

    // Lọc chip "Cuộc gọi nhỡ"
    const missedChip = page.querySelector('[data-notif-filter="missed_call"]');
    missedChip.click();
    assert.equal(page.querySelector('[data-notif-filter="missed_call"]').getAttribute("aria-pressed"), "true");
    assert.equal(page.querySelectorAll(".notif-card").length, 1);
    assert.equal(page.querySelector(".notif-title").textContent, "Cuộc gọi nhỡ từ Bình");

    // Quay về "Tất cả" và bấm nút "Đã xem" trên thẻ n1 ⇒ gọi POST /api/notifications/read { id: "n1" } và không mở chat
    page.querySelector('[data-notif-filter="all"]').click();
    env.resetCounters();
    const firstCard = page.querySelectorAll(".notif-card")[0];
    const markOneBtn = firstCard.querySelector("button");
    assert.equal(markOneBtn.textContent, "Đã xem");
    markOneBtn.click();
    await flushAsync();
    const readOneCall = env.fetchCalls.find((c) => c.base === "/api/notifications/read" && c.method === "POST");
    assert.ok(readOneCall, "bấm Đã xem phải gọi POST /api/notifications/read");
    assert.deepEqual(readOneCall.body, { id: "n1" });
    assert.equal(hook.S.tab, "notifications");
    assert.equal(hook.S.cur, null);

    // Bấm "Đánh dấu tất cả đã xem" ⇒ gọi POST /api/notifications/read { all: true }
    env.resetCounters();
    env.setNotificationsResponse({
      items: items.map((x) => ({ ...x, unread: false })),
      unread: 0,
      counts: { all: 4, unread: 0, mention: 1, missed_call: 1, friend_request: 1, sync_error: 1 },
    });
    const readAllBtn = document.getElementById("btn-notif-read-all");
    readAllBtn.click();
    await flushAsync();
    const readAllCall = env.fetchCalls.find((c) => c.base === "/api/notifications/read" && c.method === "POST");
    assert.ok(readAllCall);
    assert.deepEqual(readAllCall.body, { all: true });
    assert.equal(document.getElementById("btn-notif-read-all").disabled, true);
    assert.equal(document.getElementById("dot-notifications").hidden, true);

    // Bấm vào thẻ thông báo gắn hội thoại ⇒ chuyển sang tab chats và mở đúng thread
    const targetCard = page.querySelectorAll(".notif-card")[1];
    targetCard.click();
    await flushAsync();
    assert.equal(hook.S.tab, "chats");
    assert.ok(hook.S.cur);
    assert.equal(hook.S.cur.type, "user");
    assert.equal(hook.S.cur.id, "u2");
  });

  it("loadNotifications() chống race theo seq/S.uid, markNotificationRead() cập nhật counts ngay & boot() xoá #dot-notifications khi login=false, Enter trên nút «Đã xem» không mở hội thoại", async () => {
    const env = createHarness({ uid: "1001" });
    const { hook, document } = env;

    // 1) Race condition trong loadNotifications(): phản hồi cũ đến sau không được ghi đè kết quả mới
    let resolveSlow;
    const slowPromise = new Promise((res) => { resolveSlow = res; });
    env.setNotificationsResponse(async () => slowPromise);
    const pSlow = hook.loadNotifications(true);

    env.setNotificationsResponse({
      items: [{ id: "new1", kind: "mention", title: "Mới", unread: true, ts: 1700000200 }],
      unread: 1,
      counts: { all: 1, unread: 1, mention: 1 },
    });
    await hook.loadNotifications(true);
    resolveSlow({
      ok: true,
      status: 200,
      json: async () => ({
        items: [{ id: "old1", kind: "mention", title: "Cũ", unread: true, ts: 1700000000 }],
        unread: 9,
        counts: { all: 9, unread: 9, mention: 9 },
      }),
    });
    await pSlow;
    assert.equal(hook.S.notif.items[0].id, "new1");
    assert.equal(hook.S.notif.unread, 1);

    // 2) markNotificationRead() cập nhật S.notif.unread + S.notif.counts.unread ngay cả khi loadNotifications(true) kế tiếp lỗi mạng
    hook.S.notif = {
      items: [
        { id: "m1", kind: "mention", title: "M1", unread: true, ts: 1700000200, thread_type: "user", thread_id: "u1" },
        { id: "m2", kind: "missed_call", title: "M2", unread: true, ts: 1700000100, thread_type: "user", thread_id: "u2" },
      ],
      counts: { all: 2, unread: 2, mention: 1, missed_call: 1, friend_request: 0, sync_error: 0 },
      unread: 2,
      filter: "all",
      loading: false,
      loaded: true,
      err: "",
    };
    hook.setTab("notifications");
    env.setNotificationsReadResponse({ ok: true, unread: 1 });
    env.setNotificationsResponse(async () => { throw new Error("offline"); });
    const ok = await hook.markNotificationRead("m1");
    assert.equal(ok, true);
    assert.equal(hook.S.notif.unread, 1);
    assert.equal(hook.S.notif.counts.unread, 1);
    assert.equal(document.getElementById("dot-notifications").textContent, "1");
    assert.equal(
      document.getElementById("notif-page").querySelector('[data-notif-filter="unread"]').textContent,
      "Chưa đọc (1)"
    );

    // 3) Nếu S.uid đổi trong lúc await /api/notifications/read ⇒ không làm bẩn S.notif của tài khoản mới
    let resolveRead;
    env.setNotificationsReadResponse(async () => new Promise((res) => { resolveRead = res; }));
    const pRead = hook.markNotificationRead("m2");
    hook.S.uid = "2002";
    hook.S.notif = { items: [], counts: null, unread: 0, filter: "all", loading: false, loaded: false, err: "" };
    resolveRead({ ok: true, status: 200, json: async () => ({ ok: true, unread: 5 }) });
    const staleRes = await pRead;
    assert.equal(staleRes, false);
    assert.equal(hook.S.notif.unread, 0);

    // 4) Phím Enter/Space trên nút "Đã xem" trong .notif-card không kích hoạt openNotificationTarget()
    hook.S.uid = "1001";
    hook.S.cur = null;
    hook.S.friends = [{ type: "user", id: "u1", name: "An" }];
    hook.S.notif = {
      items: [{ id: "k1", kind: "mention", title: "Nhắc", unread: true, ts: 1700000200, thread_type: "user", thread_id: "u1" }],
      counts: { all: 1, unread: 1, mention: 1 },
      unread: 1,
      filter: "all",
      loading: false,
      loaded: true,
      err: "",
    };
    hook.setTab("notifications");
    const card = document.getElementById("notif-page").querySelector(".notif-card");
    const btn = card.querySelector("button");
    card.dispatchEvent({ type: "keydown", key: "Enter", target: btn });
    assert.equal(hook.S.tab, "notifications");
    assert.equal(hook.S.cur, null);
    card.dispatchEvent({ type: "keydown", key: "Enter", target: card });
    assert.equal(hook.S.tab, "chats");
    assert.equal(hook.S.cur.id, "u1");

    // 5) boot() đặt lại S.notif và gọi syncNotifBadge() để xoá #dot-notifications ngay cả khi st.login === false
    hook.S.notif = { items: [{ id: "x", unread: true }], counts: null, unread: 7, filter: "all", loading: false, loaded: true, err: "" };
    hook.syncNotifBadge();
    assert.equal(document.getElementById("dot-notifications").hidden, false);
    env.setStatusResponse({ login: false, uid: "3003" });
    await hook.boot();
    assert.equal(hook.S.uid, "3003");
    assert.equal(document.getElementById("dot-notifications").hidden, true);
    assert.equal(document.getElementById("dot-notifications").textContent, "");
  });
});

describe("3. Giao diện xuất hội thoại (#3)", () => {
  it("buildExportUrl() dựng URL /api/thread/<id>/export đủ type, format, from, to, tz_offset_min và ?account=S.uid", () => {
    const env = createHarness({ uid: "acct-77" });
    const { hook } = env;

    const u1 = hook.buildExportUrl(
      { type: "group", id: "grp/100" },
      { format: "json", from: "2026-12-01", to: "2026-12-05" }
    );
    const parsed1 = new URL(u1, "http://127.0.0.1:8080");
    assert.equal(parsed1.pathname, "/api/thread/grp%2F100/export");
    assert.equal(parsed1.searchParams.get("origin"), "http://127.0.0.1:8080");
    assert.equal(parsed1.searchParams.get("type"), "group");
    assert.equal(parsed1.searchParams.get("format"), "json");
    assert.equal(parsed1.searchParams.get("from"), "2026-12-01");
    assert.equal(parsed1.searchParams.get("to"), "2026-12-05");
    assert.equal(parsed1.searchParams.get("tz_offset_min"), String(-new Date(env.getNowMs()).getTimezoneOffset()));
    assert.equal(parsed1.searchParams.get("account"), "acct-77");

    const u2 = hook.buildExportUrl({ type: "user", id: "u9" }, {});
    const parsed2 = new URL(u2, "http://127.0.0.1:8080");
    assert.equal(parsed2.pathname, "/api/thread/u9/export");
    assert.equal(parsed2.searchParams.get("type"), "user");
    assert.equal(parsed2.searchParams.get("format"), "html");
    assert.equal(parsed2.searchParams.get("from"), null);
    assert.equal(parsed2.searchParams.get("to"), null);
    assert.equal(parsed2.searchParams.get("account"), "acct-77");
  });

  it("openExportModal() dựng hộp thoại .fwd-dlg, kiểm tra ngày, xử lý lỗi API và tải Blob + URL.revokeObjectURL", async () => {
    const env = createHarness({ uid: "1001" });
    const { hook, document } = env;
    const row = { type: "user", id: "u55", name: "Minh" };

    hook.openExportModal(row);
    const dlg = document.getElementById("exp-dlg");
    assert.ok(dlg && dlg.classList.contains("fwd-dlg"));
    const fmtSel = document.getElementById("exp-format");
    const fromIn = document.getElementById("exp-from");
    const toIn = document.getElementById("exp-to");
    const dlBtn = document.getElementById("exp-download");
    const statusEl = document.getElementById("exp-status");
    assert.ok(fmtSel && fromIn && toIn && dlBtn && statusEl);

    // Khoảng ngày ngược: báo lỗi tại chỗ và không fetch
    fromIn.value = "2026-12-05";
    toIn.value = "2026-12-01";
    dlBtn.click();
    await flushAsync();
    assert.match(statusEl.textContent, /Ngày bắt đầu/);
    assert.equal(env.fetchCalls.filter((c) => c.base.includes("/export")).length, 0);

    // Lỗi server HTTP 500: hiện lỗi ở #exp-status, mở lại nút tải và giữ hộp thoại
    fromIn.value = "2026-12-01";
    toIn.value = "2026-12-05";
    fmtSel.value = "txt";
    env.setExportHandler(async () => ({
      ok: false,
      status: 500,
      json: async () => ({ error: "tao_tep_that_bai" }),
    }));
    dlBtn.click();
    await flushAsync();
    assert.match(statusEl.textContent, /tao_tep_that_bai/);
    assert.equal(dlBtn.disabled, false);
    assert.ok(document.getElementById("exp-dlg"), "hộp thoại phải còn mở khi xuất lỗi");

    // Thành công: tải Blob với tên từ Content-Disposition, đóng hộp thoại, và revokeObjectURL
    env.resetCounters();
    fmtSel.value = "json";
    env.setExportHandler(async (url) => {
      assert.ok(url.includes("/api/thread/u55/export"));
      assert.ok(url.includes("format=json"));
      assert.ok(url.includes("account=1001"));
      return {
        ok: true,
        status: 200,
        headers: { get: (k) => (k.toLowerCase() === "content-disposition" ? "attachment; filename*=UTF-8''minh-chat.json" : null) },
        blob: async () => new env.sandbox.Blob(['{"messages":[]}'], { type: "application/json" }),
      };
    });
    dlBtn.click();
    await flushAsync();

    assert.equal(env.createdObjectUrls.length, 1);
    assert.equal(env.anchorClicks.length, 1);
    assert.equal(env.anchorClicks[0].href, env.createdObjectUrls[0].url);
    assert.equal(env.anchorClicks[0].download, "minh-chat.json");
    assert.equal(document.getElementById("exp-dlg"), null, "hộp thoại phải đóng sau khi tải thành công");
    env.flushTimers(1500);
    assert.deepEqual(env.revokedObjectUrls, [env.createdObjectUrls[0].url]);
  });

  it("openExportModal() dọn listener khi mở lại, Escape gọi stopPropagation và bỏ qua cập nhật DOM sau khi đóng", async () => {
    const env = createHarness({ uid: "1001" });
    const { hook, document } = env;
    const row = { type: "user", id: "u55", name: "Minh" };

    const baseKeyListeners = env.getDocListenerCount("keydown");
    hook.openExportModal(row);
    assert.equal(env.getDocListenerCount("keydown"), baseKeyListeners + 1);

    // Mở lần 2 khi modal cũ chưa đóng ⇒ đóng modal cũ và không rò listener keydown
    hook.openExportModal({ type: "user", id: "u56", name: "Lan" });
    assert.equal(document.querySelectorAll("#exp-dlg").length, 1);
    assert.equal(env.getDocListenerCount("keydown"), baseKeyListeners + 1);

    // Bấm Escape ⇒ gọi preventDefault + stopPropagation và tháo listener
    let stopped = false, prevented = false;
    document.dispatchEvent({
      type: "keydown",
      key: "Escape",
      preventDefault() { prevented = true; },
      stopPropagation() { stopped = true; },
    });
    assert.equal(prevented, true);
    assert.equal(stopped, true);
    assert.equal(document.getElementById("exp-dlg"), null);
    assert.equal(env.getDocListenerCount("keydown"), baseKeyListeners);

    // Đóng hộp thoại trong lúc downloadApiBlob đang chạy ⇒ không toast hay ghi vào statusEl đã tháo
    hook.openExportModal(row);
    let rejectExport;
    env.setExportHandler(() => new Promise((_, rej) => { rejectExport = rej; }));
    const statusEl = document.getElementById("exp-status");
    const dlBtn = document.getElementById("exp-download");
    dlBtn.click();
    assert.equal(statusEl.textContent, "Đang xuất hội thoại…");
    document.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {}, stopPropagation() {} });
    assert.equal(document.getElementById("exp-dlg"), null);
    rejectExport(new Error("late_failure"));
    await flushAsync();
    assert.equal(statusEl.textContent, "Đang xuất hội thoại…", "không được ghi lỗi vào dialog đã đóng");
    assert.equal(document.getElementById("toast").textContent, "");
  });

  it("renderInfo() / infoExtras() gắn nút #btn-info-export («Xuất hội thoại») và mở modal khi bấm", () => {
    const env = createHarness({ uid: "1001" });
    const { hook, document } = env;
    const row = { type: "user", id: "u88", name: "Lan" };
    hook.S.cur = row;

    hook.renderInfo(row);
    const btn = document.getElementById("btn-info-export");
    assert.ok(btn, "#btn-info-export phải có mặt trong #info");
    assert.match(btn.textContent, /Xuất hội thoại/);

    btn.click();
    assert.ok(document.getElementById("exp-dlg"), "bấm #btn-info-export phải mở hộp thoại xuất");
  });
});

describe("4. Sao lưu hằng ngày trong setData() / renderBackupSection() (#3)", () => {
  it("setData() nạp cấu hình /api/backup, lưu POST /api/backup kèm tz_offset_min, chạy /api/backup/run và tải tệp sao lưu", async () => {
    const env = createHarness({ uid: "u-bak" });
    const { hook, document } = env;

    env.setBackupGetResponse({
      config: { enabled: false, time: "02:30", keep: 10 },
      backups: [
        { name: "ralo backup 01.tar.gz", size: 2048, ts: 1700000000 },
      ],
    });

    const sec = await hook.setData();
    document.getElementById("set-page").replaceChildren(sec);
    await flushAsync();

    const enabledIn = document.getElementById("bak-enabled");
    const timeIn = document.getElementById("bak-time");
    const keepIn = document.getElementById("bak-keep");
    const runBtn = document.getElementById("bak-run-now");
    const listEl = document.getElementById("bak-list");
    assert.ok(enabledIn && timeIn && keepIn && runBtn && listEl);

    assert.equal(enabledIn.checked, false);
    assert.equal(timeIn.value, "02:30");
    assert.equal(keepIn.value, "10");
    assert.ok(listEl.textContent.includes("ralo backup 01.tar.gz"));

    // Thay đổi cấu hình ⇒ POST /api/backup kèm tz_offset_min
    env.resetCounters();
    enabledIn.checked = true;
    timeIn.value = "04:15";
    keepIn.value = "14";
    enabledIn.dispatchEvent({ type: "change" });
    await flushAsync();

    const postBak = env.fetchCalls.find((c) => c.base === "/api/backup" && c.method === "POST");
    assert.ok(postBak, "phải gửi POST /api/backup khi đổi cấu hình");
    assert.deepEqual(postBak.body, {
      enabled: true,
      time: "04:15",
      keep: 14,
      tz_offset_min: -new Date(env.getNowMs()).getTimezoneOffset(),
    });

    // Chạy "Sao lưu ngay" ⇒ POST /api/backup/run rồi làm mới danh sách
    env.resetCounters();
    env.setBackupGetResponse({
      config: { enabled: true, time: "04:15", keep: 14 },
      backups: [
        { name: "ralo-newest.tar.gz", size: 8192, ts: 1700001000 },
        { name: "ralo backup 01.tar.gz", size: 2048, ts: 1700000000 },
      ],
    });
    runBtn.click();
    await flushAsync();

    const runCall = env.fetchCalls.find((c) => c.base === "/api/backup/run" && c.method === "POST");
    assert.ok(runCall, "bấm #bak-run-now phải gọi POST /api/backup/run");
    assert.ok(listEl.textContent.includes("ralo-newest.tar.gz"));

    // Bấm "Tải về" trên mục đầu tiên ⇒ fetch /api/backup/download/<name> và tải Blob
    env.resetCounters();
    const dlBtns = listEl.querySelectorAll("button");
    assert.equal(dlBtns.length, 2);
    dlBtns[0].click();
    await flushAsync();

    const dlCall = env.fetchCalls.find((c) => c.base === "/api/backup/download/ralo-newest.tar.gz");
    assert.ok(dlCall, "phải gọi /api/backup/download/<name>");
    assert.ok(dlCall.url.includes("account=u-bak"));
    assert.equal(env.createdObjectUrls.length, 1);
    assert.equal(env.anchorClicks.length, 1);
    assert.equal(env.anchorClicks[0].download, "ralo-newest.tar.gz");
    env.flushTimers(1500);
    assert.deepEqual(env.revokedObjectUrls, [env.createdObjectUrls[0].url]);
  });

  it("renderBackupSection() saveCfg bắt lỗi mạng / lỗi API khi POST /api/backup mà không gây unhandled rejection", async () => {
    const env = createHarness({ uid: "u-bak-err" });
    const { hook, document } = env;

    env.setBackupGetResponse({ config: { enabled: false, time: "03:00", keep: 7 }, backups: [] });
    const sec = await hook.setData();
    document.getElementById("set-page").replaceChildren(sec);
    await flushAsync();

    const enabledIn = document.getElementById("bak-enabled");
    const statusNote = document.getElementById("bak-section").querySelector('[role="status"]');
    assert.ok(enabledIn && statusNote);

    env.setBackupPostResponse(async () => { throw new Error("bak_save_timeout"); });
    enabledIn.checked = true;
    enabledIn.dispatchEvent({ type: "change" });
    await flushAsync();
    assert.match(statusNote.textContent, /bak_save_timeout/);
  });
});

describe("5. Kiểm tra tương thích Safari 15 cho các helper mới", () => {
  it("các hàm helper mới không dùng API hậu Safari 15 (.at, Object.hasOwn, structuredClone, findLast, toSorted, crypto.randomUUID)", () => {
    const { hook } = createHarness();
    const helperNames = [
      "accName", "accountSubtitle", "currentAccountLabel", "syncAccountBadge", "refreshAccounts", "avatarMenu",
      "syncNotifBadge", "loadNotifications", "markNotificationRead", "openNotificationTarget", "renderNotifications",
      "buildExportUrl", "openExportModal", "infoExtras", "renderBackupSection", "downloadApiBlob", "notifyIncoming",
      "reloadApp", "setAccounts", "boot",
    ];
    const forbidden = [
      { name: ".at(", re: /\.at\s*\(/ },
      { name: "Object.hasOwn(", re: /\bObject\.hasOwn\s*\(/ },
      { name: "structuredClone(", re: /\bstructuredClone\s*\(/ },
      { name: "findLast(", re: /\.findLast\s*\(/ },
      { name: "toSorted(", re: /\.toSorted\s*\(/ },
      { name: "crypto.randomUUID(", re: /\bcrypto\.randomUUID\s*\(/ },
    ];
    for (const fnName of helperNames) {
      const fn = hook[fnName];
      assert.equal(typeof fn, "function", "thiếu hook hàm " + fnName);
      const src = fn.toString();
      for (const rule of forbidden) {
        assert.equal(rule.re.test(src), false, `${fnName} không được dùng ${rule.name} (Safari 15)`);
      }
    }
  });
});
