const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  const makeEl = (id, tag = "div") => {
    let text = "";
    let html = "";
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children: [],
      listeners: {},
      firstChild: null,
      parentElement: null,
      parentNode: null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      isContentEditable: id === "msg-in",
      className: "",
      src: "",
      href: "",
      type: "",
      get childNodes() { return this.children; },
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => x && this._set.add(x)); el.className = [...this._set].join(" "); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); el.className = [...this._set].join(" "); },
        toggle(x, f) {
          if (f === undefined) {
            if (this._set.has(x)) this._set.delete(x);
            else this._set.add(x);
          } else if (f) this._set.add(x);
          else this._set.delete(x);
          el.className = [...this._set].join(" ");
        },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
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
          if (c == null || c === false) continue;
          this.appendChild(typeof c === "object" ? c : makeText(c));
        }
      },
      replaceChildren(...cs) {
        for (const ch of this.children) { if (ch && typeof ch === "object") { ch.parentNode = null; ch.parentElement = null; } }
        this.children = [];
        this.firstChild = null;
        this.append(...cs);
      },
      replaceWith(n) {
        if (!this.parentNode) return;
        const idx = this.parentNode.children.indexOf(this);
        if (idx >= 0) {
          if (n && typeof n === "object") { n.parentNode = this.parentNode; n.parentElement = this.parentNode; }
          this.parentNode.children.splice(idx, 1, n);
        }
        this.parentNode = null;
      },
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
          this.parentNode.firstChild = this.parentNode.children[0] || null;
        }
        this.parentNode = null;
        this.parentElement = null;
      },
      focus() { document.activeElement = el; },
      blur() { if (document.activeElement === el) document.activeElement = body; },
      scrollIntoView() {},
      setAttribute(k, v) {
        if (k === "id") this.id = String(v);
        else if (k === "class") this.className = String(v);
        this[k] = v;
      },
      getAttribute(k) { return this[k] ?? null; },
      hasAttribute(k) { return this[k] !== undefined; },
      removeAttribute(k) { delete this[k]; },
      closest(sel) {
        let cur = this;
        while (cur) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentNode;
        }
        return null;
      },
      querySelector(sel) { return findOne(this, sel); },
      querySelectorAll(sel) { return findAll(this, sel); },
      get textContent() {
        if (this.children.length) return this.children.map((c) => (typeof c === "string" ? c : c.textContent || "")).join("");
        return text;
      },
      set textContent(v) {
        const s = String(v ?? "");
        text = s;
        this.children = s ? [makeText(s)] : [];
        if (this.children[0]) this.children[0].parentNode = this;
        this.firstChild = this.children[0] || null;
      },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
      get offsetWidth() { return 100; },
      get offsetHeight() { return 40; },
    };
    return el;
  };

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

  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object" || node.nodeType !== 1) return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return String(node.className || "").split(/\s+/).includes(sel.slice(1));
    return String(node.tagName || "").toLowerCase() === sel.toLowerCase();
  };
  const findAll = (root, sel, out = []) => {
    const parts = String(sel || "").trim().split(/\s+/);
    if (parts.length > 1) {
      const firstMatches = findAll(root, parts[0]);
      const rest = parts.slice(1).join(" ");
      for (const m of firstMatches) findAll(m, rest, out);
      return out;
    }
    for (const c of root?.children || []) {
      if (matchesSelector(c, sel)) out.push(c);
      findAll(c, sel, out);
    }
    return out;
  };
  const findOne = (root, sel) => findAll(root, sel)[0] || null;

  const body = makeEl("body", "body");
  const documentElement = makeEl("html", "html");
  const ensureEl = (id, tag = "div") => {
    const existing = findOne(body, "#" + String(id));
    if (existing) return existing;
    const el = makeEl(id, tag);
    if (id === "msg-in") el.isContentEditable = true;
    elements.set(id, el);
    return el;
  };
  const getEl = (id) => findOne(body, "#" + String(id)) || elements.get(String(id)) || null;

  for (const id of ["app", "mainpane", "pane-chat", "msgs", "msg-in", "q", "list", "list-foot", "chips", "info", "btn-info", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog", "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload", "chat-back", "me-btn", "acc-quick", "acc-quick-row", "qr", "qr-choose", "qr-scan", "qr-status", "qr-slot", "qr-again", "qr-back", "qr-switch", "stickers", "emoji", "callcard", "vidwin", "dot-chats", "dot-watch", "dot-calls", "toast", "chat-notice", "chat-av", "chat-name", "chat-sub", "selbar", "file-in", "img-in", "contacts-page", "contacts-title", "set-page", "pane-settings", "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub"]) {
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
    body.append(el);
  }
  getEl("q").tagName = "INPUT";
  const qWrap1 = makeEl("", "div");
  const qWrap2 = makeEl("", "div");
  qWrap2.append(getEl("q"));
  qWrap1.append(qWrap2);
  body.append(qWrap1);

  const document = {
    activeElement: body,
    getElementById: getEl,
    querySelector: (sel) => findOne(body, sel),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: makeText,
    createRange() { throw new Error("no range"); },
    addEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      list.push({ fn, cap: !!cap });
      docListeners.set(t, list);
    },
    removeEventListener(t, fn, cap) {
      const list = docListeners.get(t) || [];
      docListeners.set(t, list.filter((x) => x.fn !== fn || x.cap !== !!cap));
    },
    body,
    documentElement,
    title: "",
    cookie: "",
    hidden: false,
  };
  return { getEl, document };
}

function findAllNodes(root, pred, out = []) {
  if (!root || typeof root !== "object") return out;
  if (pred(root)) out.push(root);
  for (const c of root.children || []) findAllNodes(c, pred, out);
  return out;
}

function findNode(root, pred) {
  return findAllNodes(root, pred)[0] || null;
}

function flushMicrotasks(n = 30) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

async function loadApp(opts = {}) {
  const { getEl, document } = createMockDom();
  const storage = new Map();
  const fetchCalls = [];

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    close() {}
  }

  const defaultFetch = async (url, init) => {
    const u = String(url);
    fetchCalls.push({ url: u, method: (init && init.method) || "GET", body: init && init.body });
    const base = u.split("?")[0];
    if (opts.fetchHandler) {
      const handled = await opts.fetchHandler(u, base, init);
      if (handled !== undefined) return handled;
    }
    if (base === "/api/app/status") return { ok: true, status: 200, json: async () => ({ logged_in: true }) };
    if (base === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true, uid: "me" }) };
    if (base === "/api/conversations") return { ok: true, status: 200, json: async () => ({ threads: [] }) };
    if (base === "/api/contacts") return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    if (base === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    if (base === "/api/settings/ha_devices") return { ok: true, status: 200, json: async () => ({ devices: { mic: [], speaker: [], camera: [] } }) };
    if (base === "/api/settings/devices") return { ok: true, status: 200, json: async () => ({ client: "pc", active: "pc", devices: { video: {} } }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  };

  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, WeakMap, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    URLSearchParams, Intl,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: true,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    document,
    getSelection: () => ({ rangeCount: 0, removeAllRanges() {}, addRange() {} }),
    CSS: { escape: (s) => String(s) },
    navigator: { mediaDevices: { enumerateDevices: async () => [] }, clipboard: { writeText: async () => {} } },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:", host: "127.0.0.1:8080", reload() {} },
    history: { replaceState() {}, pushState() {} },
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} },
    ResizeObserver: class { observe() {} disconnect() {} },
    IntersectionObserver: class { observe() {} disconnect() {} },
    URL: function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); },
    Image: class { set src(_) {} },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => Date.now() },
    open: () => ({ closed: false, close() {}, focus() {} }),
    confirm: () => true,
    alert: () => {},
    prompt: () => "ok",
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: defaultFetch,
    Notification: { permission: "denied" },
  };

  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
  const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
  vm.runInContext(sseSrc, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");
  await flushMicrotasks();
  return { hook, getEl, fetchCalls };
}

describe("quote media preview and reply payload", () => {
  it("1. quoteBlock with photo in S.msgs renders img.qthumb, [Hình ảnh], and .qwho", async () => {
    const { hook } = await loadApp();
    const { S, quoteBlock } = hook;
    S.uid = "me";
    S.cur = { id: "g1", type: "group", name: "Nhóm A", members: [{ id: "u2", name: "Lan" }] };
    S.msgs = [{
      _id: "m100",
      id: "m100",
      global_msg_id: "gmsg-100",
      client_id: "cli-100",
      kind: "photo",
      sender_id: "u2",
      thumb_url: "https://cdn.example.com/photo-thumb.jpg",
      file_url: "https://cdn.example.com/photo.jpg",
    }];

    const el = quoteBlock({
      reply_to: {
        global_msg_id: "gmsg-100",
        owner: "u2",
      },
    });
    assert.ok(el);
    assert.ok(el.className.includes("has-thumb"));
    const img = findNode(el, (n) => n.tagName === "IMG" && n.className === "qthumb");
    assert.ok(img, "expected img.qthumb");
    assert.ok(img.src.includes("/api/file/view") && img.src.includes("thumb=1"));
    const who = findNode(el, (n) => n.className === "qwho");
    const txt = findNode(el, (n) => n.className === "qtxt");
    assert.equal(who.textContent, "Lan");
    assert.equal(txt.textContent, "[Hình ảnh]");
  });

  it("2. quoteBlock with photo NOT in S.msgs uses reply_to.thumb + attach_kind: 'photo'", async () => {
    const { hook } = await loadApp();
    const { S, quoteBlock } = hook;
    S.uid = "me";
    S.cur = { id: "u5", type: "user", name: "Minh" };
    S.msgs = [];

    const el = quoteBlock({
      reply_to: {
        global_msg_id: "missing-1",
        owner: "u5",
        attach_kind: "photo",
        thumb: "https://cdn.example.com/fallback-thumb.jpg",
      },
    });
    const img = findNode(el, (n) => n.tagName === "IMG" && n.className === "qthumb");
    assert.ok(img);
    assert.equal(img.src, "https://cdn.example.com/fallback-thumb.jpg");
    const txt = findNode(el, (n) => n.className === "qtxt");
    assert.equal(txt.textContent, "[Hình ảnh]");
  });

  it("3. quoteBlock with video (with/without thumb), GIF, and sticker handles thumbs safely", async () => {
    const { hook } = await loadApp();
    const { S, quoteBlock } = hook;
    S.uid = "me";
    S.cur = { id: "g1", type: "group" };
    S.stickerUrls.set("stk-99", {
      url: "https://cdn.example.com/stk-sprite.png",
      staticUrl: "https://cdn.example.com/stk-static.png",
      webpUrl: "",
      spriteUrl: "https://cdn.example.com/stk-sprite.png",
    });
    S.msgs = [
      {
        _id: "vid-with-thumb",
        global_msg_id: "vid-1",
        kind: "video",
        file_url: "https://cdn.example.com/clip.mp4",
        thumb_url: "https://cdn.example.com/clip-thumb.jpg",
      },
      {
        _id: "vid-no-thumb",
        global_msg_id: "vid-2",
        kind: "video",
        file_url: "https://cdn.example.com/no-thumb.mp4",
      },
      {
        _id: "gif-1",
        global_msg_id: "gif-1",
        kind: "photo",
        file_name: "funny.gif",
        file_url: "https://cdn.example.com/funny.gif",
        thumb_url: "https://cdn.example.com/funny-thumb.jpg",
        raw: { msgType: "chat.gif" },
      },
    ];

    const vidWithThumbEl = quoteBlock({ reply_to: { global_msg_id: "vid-1", owner: "u2" } });
    const vidImg = findNode(vidWithThumbEl, (n) => n.tagName === "IMG");
    assert.ok(vidImg);
    assert.ok(!vidImg.src.includes(".mp4"));
    assert.ok(vidImg.src.includes("/api/file/view") && vidImg.src.includes("thumb=1"));

    const vidNoThumbEl = quoteBlock({ reply_to: { global_msg_id: "vid-2", owner: "u2" } });
    assert.equal(findNode(vidNoThumbEl, (n) => n.tagName === "IMG"), null);

    const gifEl = quoteBlock({ reply_to: { global_msg_id: "gif-1", owner: "u2" } });
    const gifImg = findNode(gifEl, (n) => n.tagName === "IMG");
    assert.ok(gifImg);
    assert.equal(findNode(gifEl, (n) => n.className === "qtxt").textContent, "[GIF]");

    const stkEl = quoteBlock({
      reply_to: { global_msg_id: "stk-missing", owner: "u2", attach_kind: "sticker", sticker_id: "stk-99" },
    });
    const stkImg = findNode(stkEl, (n) => n.tagName === "IMG");
    assert.ok(stkImg);
    assert.equal(stkImg.src, "https://cdn.example.com/stk-static.png");
    assert.equal(findNode(stkEl, (n) => n.className === "qtxt").textContent, "[Sticker]");
  });

  it("4. quoteBlock with plain text / file / voice without thumb renders NO img", async () => {
    const { hook } = await loadApp();
    const { S, quoteBlock } = hook;
    S.uid = "me";
    S.cur = { id: "g1", type: "group" };
    S.msgs = [
      { _id: "t1", global_msg_id: "t1", kind: "text", text: "Xin chào" },
      { _id: "f1", global_msg_id: "f1", kind: "file", file_name: "bao-cao.pdf", file_url: "https://cdn.example.com/bao-cao.pdf" },
      { _id: "v1", global_msg_id: "v1", kind: "voice", file_url: "https://cdn.example.com/voice.aac" },
    ];

    for (const id of ["t1", "f1", "v1"]) {
      const el = quoteBlock({ reply_to: { global_msg_id: id, owner: "u2" } });
      assert.equal(findNode(el, (n) => n.tagName === "IMG"), null);
      assert.ok(!el.className.includes("has-thumb"));
    }
  });

  it("5. quoteBlock XSS guard rejects javascript: URLs in reply_to.thumb", async () => {
    const { hook } = await loadApp();
    const { S, quoteBlock } = hook;
    S.uid = "me";
    S.cur = { id: "u5", type: "user", name: "Minh" };

    const el = quoteBlock({
      reply_to: {
        global_msg_id: "xss-1",
        owner: "u5",
        attach_kind: "photo",
        thumb: "javascript:alert(1)",
      },
    });
    assert.equal(findNode(el, (n) => n.tagName === "IMG"), null);
  });

  it("6. setReply on photo shows img.rb-thumb and [Hình ảnh]; setReply on text shows NO img", async () => {
    const { hook, getEl } = await loadApp();
    const { S, setReply } = hook;
    S.uid = "me";
    S.cur = { id: "u5", type: "user", name: "Minh" };
    const bar = getEl("reply-bar");

    setReply({
      id: "p1",
      _id: "p1",
      kind: "photo",
      sender_id: "u5",
      sender_name: "Minh",
      thumb_url: "https://cdn.example.com/p1-thumb.jpg",
      raw: { cliMsgId: "c1", uidFrom: "u5" },
    });
    const img = findNode(bar, (n) => n.tagName === "IMG" && n.className === "rb-thumb");
    assert.ok(img);
    assert.ok(img.src.includes("/api/file/view") && img.src.includes("thumb=1"));
    assert.equal(findNode(bar, (n) => n.className === "rb-x").textContent, "[Hình ảnh]");

    setReply({
      id: "t1",
      _id: "t1",
      kind: "text",
      text: "Alo",
      sender_id: "u5",
      sender_name: "Minh",
      raw: { cliMsgId: "c2", uidFrom: "u5" },
    });
    assert.equal(findNode(bar, (n) => n.tagName === "IMG"), null);
    assert.equal(findNode(bar, (n) => n.className === "rb-x").textContent, "Alo");
  });

  it("7. sendReply on chat.photo in group sends qmsg_msg_type, qmsg_content object, mentions, without hardcoded qmsg_type/qmsg", async () => {
    const { hook, fetchCalls } = await loadApp();
    const { S, sendReply } = hook;
    S.uid = "me";
    S.cur = { id: "g9", type: "group", name: "Nhóm 9" };

    const contentObj = {
      href: "https://cdn.example.com/full.jpg",
      thumb: "https://cdn.example.com/thumb.jpg",
      title: "",
      description: "",
    };
    const msg = {
      id: "msg-9",
      sender_id: "u3",
      kind: "photo",
      raw: {
        msgId: "msg-9",
        cliMsgId: "cli-9",
        uidFrom: "u3",
        ts: 1700000000,
        msgType: "chat.photo",
        content: contentObj,
      },
    };
    const mentions = [{ uid: "u3", name: "An" }];
    const ok = await sendReply("@An đẹp quá", msg, mentions);
    assert.equal(ok, true);

    const req = fetchCalls.find((c) => c.url.startsWith("/api/svc/quote_message"));
    assert.ok(req);
    const body = JSON.parse(req.body);
    assert.equal(body.qmsg_msg_type, "chat.photo");
    assert.deepEqual(body.qmsg_content, contentObj);
    assert.deepEqual(body.mentions, mentions);
    assert.equal("qmsg_type" in body, false);
    assert.equal("qmsg" in body, false);
  });

  it("8. sendReply on webchat text sends string qmsg_content and includes qmsg_property_ext only when object", async () => {
    const { hook, fetchCalls } = await loadApp();
    const { S, sendReply } = hook;
    S.uid = "me";
    S.cur = { id: "u4", type: "user", name: "Bình" };

    const propExt = { color: -1, size: -1, type: 0 };
    await sendReply("Trả lời 1", {
      id: "w1",
      sender_id: "u4",
      kind: "text",
      text: "Tin gốc",
      raw: {
        msgId: "w1",
        cliMsgId: "cw1",
        uidFrom: "u4",
        ts: 1700000100,
        msgType: "webchat",
        content: "Tin gốc",
        propertyExt: propExt,
      },
    }, []);

    let req = fetchCalls.filter((c) => c.url.startsWith("/api/svc/quote_message")).pop();
    let body = JSON.parse(req.body);
    assert.equal(body.qmsg_msg_type, "webchat");
    assert.equal(body.qmsg_content, "Tin gốc");
    assert.deepEqual(body.qmsg_property_ext, propExt);

    await sendReply("Trả lời 2", {
      id: "w2",
      sender_id: "u4",
      kind: "text",
      text: "Tin 2",
      raw: {
        msgId: "w2",
        cliMsgId: "cw2",
        uidFrom: "u4",
        ts: 1700000200,
        msgType: "webchat",
        content: "Tin 2",
        propertyExt: "not-an-object",
      },
    }, []);

    req = fetchCalls.filter((c) => c.url.startsWith("/api/svc/quote_message")).pop();
    body = JSON.parse(req.body);
    assert.equal(body.qmsg_msg_type, "webchat");
    assert.equal(body.qmsg_content, "Tin 2");
    assert.equal("qmsg_property_ext" in body, false);
  });

  it("9. sendReply on self-sent photo lacking raw.msgType/raw.content infers chat.photo and builds { href, thumb, title, description }", async () => {
    const { hook, fetchCalls } = await loadApp();
    const { S, sendReply } = hook;
    S.uid = "me";
    S.cur = { id: "g9", type: "group" };

    const ok = await sendReply("Ảnh đây", {
      id: "self-1",
      _out: true,
      sender_id: "me",
      kind: "photo",
      file_name: "anh.jpg",
      file_url: "https://cdn.example.com/anh.jpg",
      thumb_url: "https://cdn.example.com/anh-thumb.jpg",
      raw: {
        cliMsgId: "cli-self-1",
        uidFrom: "me",
        ts: 1700000300,
      },
    }, []);
    assert.equal(ok, true);

    const req = fetchCalls.filter((c) => c.url.startsWith("/api/svc/quote_message")).pop();
    const body = JSON.parse(req.body);
    assert.equal(body.qmsg_msg_type, "chat.photo");
    assert.deepEqual(body.qmsg_content, {
      title: "anh.jpg",
      description: "",
      href: "https://cdn.example.com/anh.jpg",
      thumb: "https://cdn.example.com/anh-thumb.jpg",
    });
  });
});
