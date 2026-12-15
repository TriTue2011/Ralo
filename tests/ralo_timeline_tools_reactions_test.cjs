"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const timelineJs = fs.readFileSync(path.join(ROOT, "static/zalo/timeline.js"), "utf8");
const errorsJs = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");

function createVm({ fetchHandler, withAppJs = true } = {}) {
  const byId = new Map();
  const railButtons = [];
  const panes = [];
  const apiCalls = [];
  const formCalls = [];
  const toasts = [];
  const sseSources = [];

  function matchSimple(el, part) {
    if (!el || el.nodeType !== 1 || !part) return false;
    let rest = part.trim();
    if (!rest) return false;
    const attrsReq = [];
    rest = rest.replace(/\[([^\]=]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/g, (_, k, v1, v2, v3) => {
      const val = v1 !== undefined ? v1 : (v2 !== undefined ? v2 : v3);
      attrsReq.push([k.trim(), val]);
      return "";
    });
    for (const [k, v] of attrsReq) {
      if (!el.hasAttribute(k)) return false;
      if (v !== undefined && el.getAttribute(k) !== v) return false;
    }
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    const tokens = rest.match(/[#.][a-zA-Z0-9_-]+/g) || [];
    if (tokens.join("") !== rest) return false;
    for (const tok of tokens) {
      if (tok[0] === "#") {
        if (el.id !== tok.slice(1)) return false;
      } else if (!el.classList.contains(tok.slice(1))) {
        return false;
      }
    }
    return true;
  }

  function matchSingleSelector(el, sel) {
    const parts = sel.trim().split(/\s+/).filter(Boolean);
    if (!parts.length || !matchSimple(el, parts[parts.length - 1])) return false;
    let cur = el;
    for (let i = parts.length - 2; i >= 0; i--) {
      let p = cur.parentNode;
      while (p && p.nodeType === 1 && !matchSimple(p, parts[i])) {
        p = p.parentNode;
      }
      if (!p || p.nodeType !== 1) return false;
      cur = p;
    }
    return true;
  }

  function matchSel(el, sel) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    return String(sel).split(",").some((s) => s.trim() && matchSingleSelector(el, s));
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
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
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      value: "",
      checked: false,
      disabled: false,
      files: [],
      parentElement: null,
      parentNode: null,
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
        forEach(fn) { classes.forEach((c) => fn(c)); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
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
        if (k === "value") el.value = s;
        if (k === "disabled") el.disabled = true;
        if (k === "checked") el.checked = true;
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
        if (k === "checked") el.checked = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, e);
        for (const fn of [...(listeners[ev.type] || [])]) fn.call(el, ev);
      },
      click() {
        el.dispatchEvent({ type: "click" });
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            for (const sub of c.children) {
              sub.parentElement = el;
              sub.parentNode = el;
              if (sub.id) byId.set(sub.id, sub);
              children.push(sub);
            }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            if (c.id) byId.set(c.id, c);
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
          if (c == null || c === false) continue;
          if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            if (c.id) byId.set(c.id, c);
            children.unshift(c);
          } else {
            children.unshift({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) {
        children.length = 0;
        el.append(...cs);
      },
      remove() {
        if (el.id && byId.get(el.id) === el) byId.delete(el.id);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
      },
      focus() {},
      blur() {},
      closest() { return null; },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const seen = new Set();
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchSel(c, sel) && !seen.has(c)) {
              seen.add(c);
              out.push(c);
            }
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (id) byId.set(id, el);
    return el;
  }

  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");
  rootEl.append(bodyEl);

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "dot-timeline", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page",
    "pane-calls", "calls-sub", "calls-page",
    "pane-feed", "feed-sub", "btn-feed-refresh", "feed-page",
    "pane-timeline", "timeline-sub", "btn-timeline-refresh", "timeline-page",
    "pane-notifications", "notif-page", "notif-sub",
    "pane-watch", "watch-sub", "watch-page",
    "pane-services", "svc-sub", "svc-page",
    "pane-cloud", "cloud-sub", "cloud-page",
    "pane-settings", "set-page",
    "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const el = makeEl(id);
    if (id.startsWith("pane-")) {
      el.classList.add("pane");
      panes.push(el);
    }
    bodyEl.append(el);
  }
  const qrTimelineBox = makeEl("qr-timeline-box");
  const qrOpenTimelineBtn = makeEl("qr-mobile", "button");
  qrOpenTimelineBtn.dataset.client = "mobile";
  qrTimelineBox.append(qrOpenTimelineBtn);
  byId.get("qr-choose").append(qrTimelineBox);

  const rail = byId.get("rail");
  for (const spec of [
    { tab: "chats", icon: "chat" },
    { tab: "timeline", icon: "timeline" },
    { id: "btn-cog", icon: "cog" },
  ]) {
    const btn = spec.id ? byId.get(spec.id) : makeEl("", "button");
    btn.classList.add("rail-btn");
    if (spec.tab) btn.setAttribute("data-tab", spec.tab);
    if (spec.tab) railButtons.push(btn);
    rail.append(btn);
  }

  class MockFormData {
    constructor() { this.fields = []; }
    append(k, v, name) { this.fields.push([k, v, name]); }
    getField(k) { const f = this.fields.find(([key]) => key === k); return f ? f[1] : undefined; }
  }

  class MockEventSource {
    constructor(url) { this.url = url; this.handlers = {}; this.closed = false; sseSources.push(this); }
    addEventListener(type, fn) { (this.handlers[type] = this.handlers[type] || []).push(fn); }
    close() { this.closed = true; }
  }

  let blobCounter = 0;
  const revokedUrls = [];
  class MockURL extends URL {
    static createObjectURL() { return "blob:mock-" + (++blobCounter); }
    static revokeObjectURL(u) { revokedUrls.push(u); }
  }

  let appHooks = null;
  const storage = {};
  const docListeners = {};
  const readers = [];
  let nextIntervalId = 1;
  const activeIntervals = new Map();
  const activeTimeouts = new Set();
  const ctx = {
    window: null,
    self: null,
    document: {
      documentElement: rootEl,
      body: bodyEl,
      hidden: false,
      activeElement: bodyEl,
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => {
        const el = makeEl("", tag);
        if (tag === "video") {
          Object.defineProperty(el, "src", {
            set(v) { el._src = v; },
            get() { return el._src; },
          });
        }
        return el;
      },
      createDocumentFragment: () => makeEl("", "#fragment"),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return makeEl("", "div");
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        return bodyEl.querySelector(sel);
      },
      querySelectorAll(sel) {
        if (sel === "#qr [data-client]") return [byId.get("qr-mobile")];
        if (sel === ".pane") return panes;
        if (sel === ".rail-btn[data-tab]") return railButtons;
        if (sel === "[data-i]") return [];
        return bodyEl.querySelectorAll(sel);
      },
      addEventListener(t, fn) { (docListeners[t] = docListeners[t] || []).push(fn); },
      removeEventListener(t, fn) { docListeners[t] = (docListeners[t] || []).filter((f) => f !== fn); },
    },
    location: { pathname: "/", hash: "", href: "http://localhost/" },
    history: { replaceState() {} },
    localStorage: {
      getItem: (k) => (Object.prototype.hasOwnProperty.call(storage, k) ? storage[k] : null),
      setItem: (k, v) => { storage[k] = String(v); },
    },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FileReader: class {
      constructor() { readers.push(this); }
      readAsDataURL(f) {
        this.file = f;
        this.result = "data:image/jpeg;base64," + encodeURIComponent((f && f.name) || "img");
        if (typeof this.onload === "function") this.onload();
      }
    },
    FormData: MockFormData,
    EventSource: MockEventSource,
    URL: MockURL,
    fetch: async (url, opts = {}) => {
      const method = opts.method || "GET";
      const body = opts.body && typeof opts.body === "string" ? JSON.parse(opts.body) : opts.body;
      if (opts.body instanceof MockFormData) formCalls.push({ url, form: opts.body, fields: opts.body.fields });
      apiCalls.push({ url, method, body });
      let data = fetchHandler ? await fetchHandler(url, method, body, opts) : undefined;
      if (data === undefined) {
        if (url.startsWith("/api/app/status")) data = { logged_in: true, desktop: "macos" };
        else if (url.startsWith("/api/status")) data = { login: false, uid: "1001", session_mode: "mobile" };
        else data = {};
      }
      return {
        ok: !(data && data._status >= 400),
        status: (data && data._status) || 200,
        json: async () => data,
      };
    },
    confirm: () => true,
    setTimeout: (fn, ms, ...args) => {
      const id = setTimeout(() => {
        activeTimeouts.delete(id);
        fn(...args);
      }, ms);
      activeTimeouts.add(id);
      return id;
    },
    clearTimeout: (id) => {
      activeTimeouts.delete(id);
      clearTimeout(id);
    },
    setInterval: (fn, ms) => {
      const id = nextIntervalId++;
      activeIntervals.set(id, { id, fn, ms });
      return id;
    },
    clearInterval: (id) => {
      activeIntervals.delete(id);
    },
    addEventListener() {},
    removeEventListener() {},
    __ZALO_TEST_HOOK__(hooks) { appHooks = hooks; },
    ZaloSse: {
      createSseRecovery(cfg) {
        const es = new MockEventSource(cfg.url);
        return { start() {}, stop() { es.close(); } };
      },
      bindResumeEvents() {},
      catchUpThread: async () => {},
    },
    console, Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsJs, ctx);
  vm.runInContext(timelineJs, ctx, { filename: "static/zalo/timeline.js" });
  if (withAppJs) {
    vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });
    if (appHooks && appHooks.S) {
      appHooks.S.uid = "1001";
      appHooks.S.desktop = "macos";
      appHooks.S.status = { login: false, session_mode: "mobile", uid: "1001" };
    }
    const origToast = appHooks.toast;
    if (origToast) {
      // Capture toast calls via #toast element if needed
    }
  }
  function cleanup() {
    if (appHooks && appHooks.RaloTimeline && appHooks.RaloTimeline.reset) {
      appHooks.RaloTimeline.reset();
    }
    for (const id of activeTimeouts) clearTimeout(id);
    activeTimeouts.clear();
    activeIntervals.clear();
  }
  return { ctx, appHooks, byId, apiCalls, formCalls, toasts, revokedUrls, readers, cleanup };
}

const NON_SEQ_REACTIONS = [
  { id: 1, name_vi: "Thích", name_en: "Like", effect_id: 1, effect_text: "/-heart", enable_post: true },
  { id: 3, name_vi: "Yêu thích", name_en: "Love", effect_id: 2, effect_text: ":b", enable_post: true },
  { id: 7, name_vi: "Haha", name_en: "Haha", effect_id: 3, effect_text: ":>", enable_post: true },
  { id: 9, name_vi: "Wow", name_en: "Wow", effect_id: 4, effect_text: ":o", enable_post: true },
  { id: 12, name_vi: "Buồn", name_en: "Sad", effect_id: 5, effect_text: ":-(", enable_post: true },
  { id: 15, name_vi: "Phẫn nộ", name_en: "Angry", effect_id: 6, effect_text: ":-h", enable_post: true },
  { id: 99, name_vi: "Ẩn", name_en: "Hidden", effect_id: 9, effect_text: "/-heart", enable_post: false },
];

test("6-Reaction Bar: non-sequential IDs mapped by effect_text, hover/long-press/contextmenu, react/switch/unreact, summary & likers modal", async () => {
  const posts = [
    {
      fid: 501,
      ftype: 0,
      author_uid: 2002,
      author_name: "Bạn A",
      caption: "Bài thử 6 cảm xúc",
      like_count: 0,
      comment_count: 0,
      is_liked: false,
      current_reaction_id: 0,
      top_reactions: [],
    },
    {
      fid: 502,
      ftype: 2,
      author_uid: 2003,
      author_name: "Bạn B",
      caption: "Ảnh xem chi tiết",
      photos: [{ origin: "https://cdn.example.com/photo502.jpg" }],
      like_count: 3,
      comment_count: 0,
      is_liked: true,
      current_reaction_id: 3,
      top_reactions: [
        { id: 7, count: 2 },
        { id: 15, count: 1 },
        { id: 3, count: 1 },
        { id: 9, count: 1 },
      ],
    },
  ];

  const env = createVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001, display_name: "Tôi" };
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts, next_cursor: null };
      if (url.startsWith("/api/timeline/post_options")) {
        return { reactions: NON_SEQ_REACTIONS, reactions_source: "api_test" };
      }
      const pathOnly = url.split("?")[0];
      if (pathOnly === "/api/timeline/post/501/reactions") {
        return {
          total_like: 5,
          list: [
            { uid: 2002, dpn: "Bạn A", reaction_id: 7 },
            { uid: 2003, dpn: "Bạn B", reaction_id: 15 },
            { uid: 100617995, dpn: "3 người khác", reaction_id: 1 },
          ],
        };
      }
      if (pathOnly === "/api/timeline/post/501/react") return { ok: true };
      if (pathOnly === "/api/timeline/post/502/react") return { ok: true };
      if (url.startsWith("/api/timeline/post/501/comments")) return { comments: [], has_more: false };
      return undefined;
    },
  });

  try {
    env.appHooks.setTab("timeline");
    await new Promise((r) => setTimeout(r, 40));

    const page = env.byId.get("timeline-page");
    const st = env.appHooks.RaloTimeline.getState();
    assert.equal(st.reactionsConfig.length, 7);
    assert.equal(st.reactionsSource, "api_test");

    // Card 502 shows current reaction 3 (:b -> 😍 + Yêu thích) and top 3 unique summary emojis sorted by count desc (7 🤣, 15 😡, 3 😍)
    const card502 = () => page.querySelectorAll(".tl-card")[1];
    assert.ok(card502().querySelector(".tn-like-btn").classList.contains("tn-reacted-3"));
    assert.match(card502().querySelector(".tn-like-btn").textContent, /😍.*Yêu thích/);
    const sum502 = card502().querySelectorAll(".tn-react-sum-em").map((n) => n.textContent);
    assert.deepEqual(sum502, ["🤣", "😡", "😍"]);

    // Hover >= 220ms on card 501 opens .tn-react-bar with 6 enabled items (item 99 excluded)
    const card501 = () => page.querySelectorAll(".tl-card")[0];
    card501().querySelector(".tn-like-group").dispatchEvent({ type: "mouseenter" });
    await new Promise((r) => setTimeout(r, 240));
    let bar = card501().querySelector(".tn-react-bar");
    assert.ok(bar, "hover >= 220ms phải mở .tn-react-bar");
    assert.equal(bar.getAttribute("role"), "toolbar");
    assert.equal(bar.getAttribute("aria-label"), "Chọn cảm xúc");
    const opts = bar.querySelectorAll(".tn-react-opt");
    assert.equal(opts.length, 6, "enable_post:false không được hiện trong thanh cảm xúc");
    assert.deepEqual(opts.map((o) => o.getAttribute("data-reaction-id")), ["1", "3", "7", "9", "12", "15"]);

    // Mouseleave >= 250ms closes bar
    card501().querySelector(".tn-like-group").dispatchEvent({ type: "mouseleave" });
    await new Promise((r) => setTimeout(r, 270));
    assert.equal(card501().querySelector(".tn-react-bar"), null);

    // Long-press (>= 380ms) opens bar and subsequent click does NOT toggle reaction
    card501().querySelector(".tn-like-btn").dispatchEvent({ type: "pointerdown", button: 0 });
    await new Promise((r) => setTimeout(r, 400));
    assert.ok(card501().querySelector(".tn-react-bar"), "long-press >= 380ms phải mở .tn-react-bar");
    const reactCallsBeforeClick = env.apiCalls.filter((c) => c.url.split("?")[0].endsWith("/react")).length;
    card501().querySelector(".tn-like-btn").click();
    await new Promise((r) => setTimeout(r, 20));
    assert.equal(env.apiCalls.filter((c) => c.url.split("?")[0].endsWith("/react")).length, reactCallsBeforeClick, "click ngay sau long-press không được toggle");

    // Click Haha (id=7, effect_text=":>") -> POST { new_reaction_id: 7, current_reaction_id: 0, react_context: 1 }
    card501().querySelectorAll(".tn-react-opt").find((o) => o.getAttribute("data-reaction-id") === "7").click();
    await new Promise((r) => setTimeout(r, 25));
    const call1 = env.apiCalls.find((c) => c.url.split("?")[0] === "/api/timeline/post/501/react");
    assert.deepEqual(call1.body, { new_reaction_id: 7, current_reaction_id: 0, react_context: 1 });
    assert.equal(card501().querySelector(".tn-react-bar"), null);
    assert.ok(card501().querySelector(".tn-like-btn").classList.contains("tn-liked"));
    assert.ok(card501().querySelector(".tn-like-btn").classList.contains("tn-reacted-7"));
    assert.match(card501().querySelector(".tn-like-btn").textContent, /🤣.*Haha/);
    assert.equal(posts[0].like_count, 1);
    assert.deepEqual(JSON.parse(JSON.stringify(posts[0].top_reactions)), [{ id: 7, count: 1 }]);

    // Contextmenu opens bar, switch reaction 7 -> 12 (Buồn 😭) keeps like_count = 1
    card501().querySelector(".tn-like-btn").dispatchEvent({ type: "contextmenu" });
    assert.ok(card501().querySelector(".tn-react-bar"), "contextmenu phải mở .tn-react-bar");
    card501().querySelectorAll(".tn-react-opt").find((o) => o.getAttribute("data-reaction-id") === "12").click();
    await new Promise((r) => setTimeout(r, 25));
    const react501Calls = env.apiCalls.filter((c) => c.url.split("?")[0] === "/api/timeline/post/501/react");
    assert.deepEqual(react501Calls[1].body, { new_reaction_id: 12, current_reaction_id: 7, react_context: 1 });
    assert.equal(posts[0].like_count, 1);
    assert.deepEqual(JSON.parse(JSON.stringify(posts[0].top_reactions)), [{ id: 12, count: 1 }]);
    assert.match(card501().querySelector(".tn-like-btn").textContent, /😭.*Buồn/);

    // Open likers modal on 501 -> checks emojis for 7 (🤣), 15 (😡), and preserves 100617995 aggregate without message button
    card501().querySelector(".tn-like-info").click();
    await new Promise((r) => setTimeout(r, 25));
    const modal = env.byId.get("tl-modal");
    const rows = modal.querySelectorAll(".tn-reactor");
    assert.equal(rows.length, 3);
    assert.equal(rows[0].querySelector(".tn-reactor-heart").textContent, "🤣");
    assert.equal(rows[1].querySelector(".tn-reactor-heart").textContent, "😡");
    assert.equal(rows[2].querySelector(".tn-reactor-heart").textContent, "❤️");
    assert.equal(rows[2].querySelector("button"), null, "100617995 không có nút nhắn tin");
    env.appHooks.RaloTimeline.closePostModal();

    // Quick click on 501 unreacts (12 -> 0, react_context: 0)
    card501().querySelector(".tn-like-btn").click();
    await new Promise((r) => setTimeout(r, 25));
    assert.deepEqual(env.apiCalls.filter((c) => c.url.split("?")[0] === "/api/timeline/post/501/react")[2].body, {
      new_reaction_id: 0,
      current_reaction_id: 12,
      react_context: 0,
    });
    assert.equal(posts[0].like_count, 0);
    assert.equal(posts[0].current_reaction_id, 0);
    assert.deepEqual(JSON.parse(JSON.stringify(posts[0].top_reactions)), []);

    // Media viewer also supports 6-reaction bar
    card502().querySelector(".tn-photo-tile").click();
    const viewer = env.ctx.document.body.querySelector(".tn-media-viewer");
    assert.ok(viewer);
    viewer.querySelector(".tn-like-btn").dispatchEvent({ type: "contextmenu" });
    const vBar = viewer.querySelector(".tn-react-bar");
    assert.ok(vBar, "media viewer phải mở được .tn-react-bar");
    vBar.querySelectorAll(".tn-react-opt").find((o) => o.getAttribute("data-reaction-id") === "9").click();
    await new Promise((r) => setTimeout(r, 25));
    const call502 = env.apiCalls.find((c) => c.url.split("?")[0] === "/api/timeline/post/502/react");
    assert.deepEqual(call502.body, { new_reaction_id: 9, current_reaction_id: 3, react_context: 1 });
    assert.match(viewer.querySelector(".tn-like-btn").textContent, /😮.*Wow/);
    viewer.querySelector(".tn-mv-icon").click();
  } finally {
    env.cleanup();
  }
});

test("All 6 Composer Tools: no tn-off buttons, mutual exclusion, Video/Album/Sticker/Tag/Link/Music submit contracts", async () => {
  const env = createVm({
    fetchHandler: async (url, method, body) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001, display_name: "Tôi" };
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) {
        return {
          posts: [
            { fid: 801, ftype: 0, author_uid: 2010, author_name: "Bạn Feed", caption: "Hi" },
            { fid: 802, ftype: 0, author_uid: 1001, author_name: "Tôi", sticker_id: 4321, caption: "" },
          ],
          next_cursor: null,
        };
      }
      if (url.startsWith("/api/timeline/post_options")) return { reactions: NON_SEQ_REACTIONS };
      if (url.startsWith("/api/timeline/stickers/10")) {
        return { stickers: [{ id: 1001, cate_id: 10, url: "https://stc-chat.zdn.vn/s1001.webp" }] };
      }
      if (url.startsWith("/api/timeline/stickers")) {
        return { packs: [{ id: 10, name: "Vui nhộn" }] };
      }
      if (url.startsWith("/api/timeline/friends")) {
        return {
          source: "cache",
          friends: [
            { uid: 2002, dpn: "Bạn Danh Bạ", avt: "https://cdn.example.com/f1.jpg" },
            { uid: 100617995, dpn: "Ẩn danh" },
          ],
        };
      }
      if (url.startsWith("/api/timeline/link_preview")) {
        return { title: "Trang mẫu", desc: "Mô tả ngắn", thumb: "https://cdn.example.com/og.jpg", url: body.url };
      }
      if (url.startsWith("/api/timeline/music/search")) {
        return { songs: [{ id: "m2", name: "Bài tìm thấy", artist: "Ca sĩ B", thumb: "https://cdn.example.com/m2.jpg" }] };
      }
      if (url.startsWith("/api/timeline/music")) {
        return { songs: [{ id: "m1", name: "Nhạc nền 1", artist: "Ca sĩ A", thumb: "https://cdn.example.com/m1.jpg" }] };
      }
      if (url.startsWith("/api/timeline/post")) return { ok: true, feed_id: 900 };
      return undefined;
    },
  });

  try {
    env.appHooks.setTab("timeline");
    await new Promise((r) => setTimeout(r, 40));

    const page = env.byId.get("timeline-page");
    const tl = env.appHooks.RaloTimeline;

    // Verify no .tn-off tools remain
    assert.equal(page.querySelectorAll(".tn-toolbar .tn-off").length, 0, "không còn công cụ nào bị khoá .tn-off");
    for (const id of ["tl-tool-video", "tl-tool-album", "tl-tool-sticker", "tl-tool-tag", "tl-tool-link", "tl-tool-music"]) {
      assert.ok(env.byId.get(id), "phải có nút #" + id);
      assert.equal(env.byId.get(id).getAttribute("aria-disabled"), null);
    }

    // Existing sticker post without image renders Sticker #4321 badge cleanly without disallowed URLs
    const stickerCard = page.querySelectorAll(".tl-card")[1];
    assert.equal(stickerCard.querySelector(".tn-sticker-badge").textContent, "Sticker #4321");

    // 1. Tag tool: loads friends + merges post authors (excludes self 1001 & 100617995), filters, selects, manual UID
    env.byId.get("tl-tool-tag").click();
    await new Promise((r) => setTimeout(r, 25));
    const tagCheckboxes = page.querySelectorAll(".tn-tag-item input");
    assert.equal(tagCheckboxes.length, 2, "gồm Bạn Danh Bạ (2002) và Bạn Feed (2010), loại trừ self & 100617995");
    env.byId.get("tl-tag-search").value = "Feed";
    env.byId.get("tl-tag-search").dispatchEvent({ type: "input", target: env.byId.get("tl-tag-search") });
    assert.equal(page.querySelectorAll(".tn-tag-item").length, 1);
    page.querySelector(".tn-tag-item input").checked = true;
    page.querySelector(".tn-tag-item input").dispatchEvent({ type: "change", target: page.querySelector(".tn-tag-item input") });
    env.byId.get("tl-tag-manual-uid").value = "3030";
    env.byId.get("tl-tag-manual-uid").dispatchEvent({ type: "input", target: env.byId.get("tl-tag-manual-uid") });
    env.byId.get("tl-tag-manual-btn").click();
    assert.match(page.querySelector(".tn-tag-chips").textContent, /cùng với.*Bạn Feed.*UID 3030/);

    // 2. Music tool: search + select + text-only rejection
    env.byId.get("tl-tool-music").click();
    await new Promise((r) => setTimeout(r, 25));
    assert.equal(page.querySelectorAll(".tn-music-item").length, 1);
    env.byId.get("tl-music-search").value = "tìm";
    env.byId.get("tl-music-search").dispatchEvent({ type: "input", target: env.byId.get("tl-music-search") });
    env.byId.get("tl-music-search-btn").click();
    await new Promise((r) => setTimeout(r, 25));
    assert.ok(env.apiCalls.some((c) => c.url.includes("/api/timeline/music/search?q=t%C3%ACm")));
    page.querySelector(".tn-music-item").click();
    assert.match(page.querySelector(".tn-music-chip").textContent, /♪ Bài tìm thấy — Ca sĩ B/);
    assert.ok(page.querySelector(".tn-music-note"), "phải nhắc nhạc chỉ đính kèm với Ảnh hoặc Album");

    // Text-only submit with composeSong must fail with exact error
    env.byId.get("tl-compose-text").value = "Chỉ chữ có nhạc";
    env.byId.get("tl-compose-text").dispatchEvent({ type: "input", target: env.byId.get("tl-compose-text") });
    page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
    await new Promise((r) => setTimeout(r, 15));
    assert.equal(tl.getState().composeErr, "Nhạc chỉ đính kèm được với Ảnh hoặc Album.");

    // 3. Album tool: > 2 images + song + tags -> FormData type=album, file_0, file_1, song, tags
    const albumIn = env.byId.get("tl-compose-album");
    albumIn.files = [
      { name: "a1.jpg", type: "image/jpeg" },
      { name: "a2.jpg", type: "image/jpeg" },
      { name: "a3.jpg", type: "image/jpeg" },
    ];
    albumIn.dispatchEvent({ type: "change", target: albumIn });
    assert.equal(page.querySelectorAll(".tn-album-thumb").length, 3);
    // Remove 1 photo -> 2 left
    page.querySelectorAll(".tn-album-rm")[1].click();
    assert.equal(page.querySelectorAll(".tn-album-thumb").length, 2);

    env.formCalls.length = 0;
    page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(env.formCalls.length, 1);
    const albForm = env.formCalls[0].form;
    assert.equal(albForm.getField("type"), "album");
    assert.ok(albForm.getField("file_0"));
    assert.ok(albForm.getField("file_1"));
    assert.deepEqual(JSON.parse(albForm.getField("tags")), [2010, 3030]);
    assert.equal(JSON.parse(albForm.getField("song")).id, "m2");

    // 4. Video tool: rejects > 100 MiB, accepts valid video (clears photo/album/song)
    const vidIn = env.byId.get("tl-compose-video");
    vidIn.files = [{ name: "huge.mp4", size: 101 * 1024 * 1024 }];
    vidIn.dispatchEvent({ type: "change", target: vidIn });
    assert.match(tl.getState().composeErr, /100 MiB/);

    // First select photo & song, then switch to video -> clears both
    env.byId.get("tl-compose-file").files = [{ name: "p.jpg", type: "image/jpeg" }];
    env.byId.get("tl-compose-file").dispatchEvent({ type: "change", target: env.byId.get("tl-compose-file") });
    tl.getState().composeSong = { id: "m1", name: "Nhạc", artist: "", thumb: "", enable_lyric: false };
    vidIn.files = [{ name: "clip.mp4", size: 1024 }];
    vidIn.dispatchEvent({ type: "change", target: vidIn });
    assert.equal(tl.getState().selectedFile, null);
    assert.equal(tl.getState().composeSong, null);
    assert.ok(tl.getState().selectedVideo);
    assert.equal(tl.getState().selectedVideo.width, 720);
    assert.equal(tl.getState().selectedVideo.height, 1280);

    const prevRevoked = env.revokedUrls.length;
    vidIn.files = [{ name: "clip2.mp4", size: 2048 }];
    vidIn.dispatchEvent({ type: "change", target: vidIn });
    assert.ok(env.revokedUrls.length > prevRevoked, "đổi video phải revoke objectURL cũ");

    env.formCalls.length = 0;
    page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
    await new Promise((r) => setTimeout(r, 30));
    const vidForm = env.formCalls[0].form;
    assert.equal(vidForm.getField("type"), "video");
    assert.ok(vidForm.getField("video"));
    assert.equal(vidForm.getField("width"), "720");
    assert.equal(vidForm.getField("height"), "1280");
    assert.ok(env.revokedUrls.length >= 1, "objectURL video phải được revoke sau khi đăng");

    // 5. Sticker tool: lazy-loads packs & items, proxies sticker img, clears conflicts & submits JSON
    env.byId.get("tl-tool-sticker").click();
    await new Promise((r) => setTimeout(r, 30));
    const stickerImg = page.querySelector(".tn-sticker-btn img");
    assert.ok(stickerImg);
    assert.ok(stickerImg.getAttribute("src").startsWith("/api/timeline/image?url="));
    page.querySelector(".tn-sticker-btn").click();
    assert.equal(tl.getState().composeSticker.id, 1001);
    env.apiCalls.length = 0;
    page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
    await new Promise((r) => setTimeout(r, 30));
    const stCall = env.apiCalls.find((c) => c.url.startsWith("/api/timeline/post") && c.method === "POST");
    assert.equal(stCall.body.type, "sticker");
    assert.equal(stCall.body.sticker_id, 1001);

    // 6. Link tool: rejects non-HTTPS, fetches preview, clears conflicts & submits JSON
    env.byId.get("tl-tool-link").click();
    env.byId.get("tl-link-url").value = "http://insecure.example.com/a";
    env.byId.get("tl-link-url").dispatchEvent({ type: "input", target: env.byId.get("tl-link-url") });
    env.byId.get("tl-link-preview-btn").click();
    assert.match(tl.getState().composeLinkErr, /HTTPS/);

    env.byId.get("tl-compose-text").value = "Text kèm link lỗi";
    env.byId.get("tl-compose-text").dispatchEvent({ type: "input", target: env.byId.get("tl-compose-text") });
    page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
    await new Promise((r) => setTimeout(r, 15));
    assert.match(tl.getState().composeErr, /HTTPS/);

    env.byId.get("tl-link-url").value = "https://example.com/article";
    env.byId.get("tl-link-url").dispatchEvent({ type: "input", target: env.byId.get("tl-link-url") });
    env.byId.get("tl-link-preview-btn").click();
    await new Promise((r) => setTimeout(r, 25));
    assert.ok(page.querySelector(".tn-link-preview-draft"));
    assert.match(page.querySelector(".tn-link-preview-draft").textContent, /Trang mẫu/);

    env.apiCalls.length = 0;
    page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
    await new Promise((r) => setTimeout(r, 30));
    const linkCall = env.apiCalls.find((c) => c.url.startsWith("/api/timeline/post") && c.method === "POST");
    assert.equal(linkCall.body.type, "link");
    assert.equal(linkCall.body.link_url, "https://example.com/article");
  } finally {
    env.cleanup();
  }
});
