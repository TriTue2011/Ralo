// RALO-tài-nguyên (E-js): mở/đóng 50 hội thoại + 20 cuộc gọi giả ⇒ số interval/listener/objectURL/Map KHÔNG tăng theo N.
// Nạp thật static/zalo/app.js trong vm (mẫu quote_media.test.cjs) với bộ đếm giả bọc setInterval/clearInterval, addEventListener/removeEventListener,
// URL.createObjectURL/revokeObjectURL, getUserMedia (track.stop), AudioContext (close). Chạy: node tests/ralo_tai_nguyen_js_test.cjs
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

  for (const id of ["app", "mainpane", "pane-chat", "msgs", "msg-in", "q", "list", "list-foot", "chips", "info", "btn-info", "btn-report", "btn-font", "btn-rec", "btn-call", "btn-video", "btn-send", "btn-like", "btn-cog", "btn-attach", "btn-img", "btn-sticker", "btn-emoji", "btn-thread-svc", "btn-more", "btn-reload", "chat-back", "me-btn", "qr", "qr-choose", "qr-scan", "qr-status", "qr-slot", "qr-again", "qr-back", "qr-switch", "stickers", "emoji", "callcard", "vidwin", "dot-chats", "dot-watch", "dot-calls", "toast", "chat-notice", "chat-av", "chat-name", "chat-sub", "selbar", "file-in", "img-in", "contacts-page", "contacts-title", "set-page", "pane-settings", "calls-page", "calls-sub", "watch-page", "watch-sub", "svc-page", "svc-sub"]) {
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


function flushMicrotasks(n = 40) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

// Bộ đếm giả: bọc setInterval/clearInterval, addEventListener/removeEventListener (document + window), URL.createObjectURL/revokeObjectURL,
// getUserMedia track.stop, AudioContext tạo/đóng. Mọi test dưới đây so sánh SỐ ĐANG SỐNG sau N lần mở/đóng — không được tăng theo N.
function createCounters() {
  const c = {
    intervals: new Map(), nextInterval: 1,
    listeners: new Map(),                 // "doc:keydown:true:fnId" -> 1
    fnIds: new WeakMap(), nextFn: 1,
    urls: new Set(), nextUrl: 1, urlsCreated: 0,
    streams: [], contexts: [],
    fakeNow: Date.now(),
  };
  const fid = (fn) => { if (!c.fnIds.has(fn)) c.fnIds.set(fn, c.nextFn++); return c.fnIds.get(fn); };
  const lkey = (who, t, fn, cap) => who + ":" + t + ":" + (cap === true || (cap && cap.capture) ? 1 : 0) + ":" + fid(fn);
  c.setInterval = (fn, ms) => { const id = c.nextInterval++; c.intervals.set(id, { fn, ms }); return id; };
  c.clearInterval = (id) => { c.intervals.delete(id); };
  c.addL = (who, t, fn, cap) => { if (typeof fn === "function") c.listeners.set(lkey(who, t, fn, cap), 1); };
  c.remL = (who, t, fn, cap) => { if (typeof fn === "function") c.listeners.delete(lkey(who, t, fn, cap)); };
  c.listenerCount = (who) => [...c.listeners.keys()].filter((k) => !who || k.startsWith(who + ":")).length;
  c.createObjectURL = () => { const u = "blob:fake/" + c.nextUrl++; c.urls.add(u); c.urlsCreated++; return u; };
  c.revokeObjectURL = (u) => { c.urls.delete(u); };
  c.fakeStream = (kind) => {
    const tracks = [{ kind, stopped: false, stop() { this.stopped = true; }, addEventListener() {}, removeEventListener() {} }];
    const s = { tracks, getTracks: () => tracks, getVideoTracks: () => (kind === "video" ? tracks : []), getAudioTracks: () => (kind === "audio" ? tracks : []) };
    c.streams.push(s);
    return s;
  };
  c.openTracks = () => c.streams.reduce((n, s) => n + s.tracks.filter((t) => !t.stopped).length, 0);
  return c;
}

async function loadApp(opts = {}) {
  const { getEl, document } = createMockDom();
  const cnt = createCounters();
  const storage = new Map();
  const fetchCalls = [];
  const origAdd = document.addEventListener, origRem = document.removeEventListener;
  document.addEventListener = function (t, fn, cap) { cnt.addL("doc", t, fn, cap); return origAdd.call(this, t, fn, cap); };
  document.removeEventListener = function (t, fn, cap) { cnt.remL("doc", t, fn, cap); return origRem.call(this, t, fn, cap); };

  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; FakeEventSource.live.add(this); }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    close() { FakeEventSource.live.delete(this); }
  }
  FakeEventSource.live = new Set();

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

  class FakeAudioContext {
    constructor() { this.state = "running"; this.sampleRate = 48000; this.destination = {}; cnt.contexts.push(this); }
    resume() { return Promise.resolve(); }
    close() { this.closedTimes = (this.closedTimes || 0) + 1; this.state = "closed"; return Promise.resolve(); }
    createMediaStreamSource() { if (cnt.failSource) throw new Error("createMediaStreamSource boom"); return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { connect() {}, disconnect() {}, onaudioprocess: null }; }
  }
  class FakeAudio {
    constructor() { this.attrs = {}; this.paused = false; }
    set src(v) { this.attrs.src = v; }
    get src() { return this.attrs.src || ""; }
    removeAttribute(k) { delete this.attrs[k]; }
    pause() { this.paused = true; }
    load() {}
    play() { return Promise.resolve(); }
  }
  class FakeDate extends Date { static now() { return cnt.fakeNow; } }

  const mediaDevices = {
    enumerateDevices: async () => [],
    getUserMedia: async (constraints) => cnt.fakeStream(constraints && constraints.video ? "video" : "audio"),
  };
  if (opts.getUserMedia) mediaDevices.getUserMedia = opts.getUserMedia(cnt);

  const sandbox = {
    console, Math, Date: FakeDate, JSON, Object, Array, Map, Set, WeakMap, WeakSet, Promise, Error, TypeError, RegExp, Number, String, Boolean,
    URLSearchParams, Intl, Blob, Uint8Array, Int16Array, Float32Array,
    encodeURIComponent, decodeURIComponent, isNaN, isFinite, parseInt, parseFloat,
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: cnt.setInterval,
    clearInterval: cnt.clearInterval,
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    isSecureContext: true,
    addEventListener(t, fn, cap) { cnt.addL("win", t, fn, cap); },
    removeEventListener(t, fn, cap) { cnt.remL("win", t, fn, cap); },
    dispatchEvent() { return true; },
    document,
    getSelection: () => ({ rangeCount: 0, removeAllRanges() {}, addRange() {} }),
    CSS: { escape: (s) => String(s) },
    navigator: { mediaDevices, clipboard: { writeText: async () => {} } },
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
    AudioContext: FakeAudioContext,
    Audio: FakeAudio,
    Image: class { set src(_) {} },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => cnt.fakeNow },
    open: () => ({ closed: false, close() {}, focus() {} }),
    confirm: () => true,
    alert: () => {},
    prompt: () => "ok",
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: defaultFetch,
    Notification: { permission: "denied" },
  };
  const FakeURL = function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); };
  FakeURL.createObjectURL = cnt.createObjectURL;
  FakeURL.revokeObjectURL = cnt.revokeObjectURL;
  sandbox.URL = FakeURL;
  if (opts.sandbox) Object.assign(sandbox, opts.sandbox);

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
  return { hook, getEl, fetchCalls, cnt, sandbox, document, FakeEventSource };
}

const row = (i, type = "user") => ({ type, id: (type === "group" ? "g" : "u") + i, name: "Hội thoại " + i });

describe("RALO tài nguyên JS — mở/đóng 50 hội thoại", () => {
  it("1. interval/listener/objectURL KHÔNG tăng theo số hội thoại đã mở (mở nối tiếp và mở rồi đóng)", async () => {
    const { hook, cnt } = await loadApp();
    hook.S.uid = "me";
    const warm = () => { hook.openThread(row(0)); hook.toList(); };
    warm(); warm();
    const base = { iv: cnt.intervals.size, doc: cnt.listenerCount("doc"), win: cnt.listenerCount("win"), urls: cnt.urls.size };
    // mở nối tiếp 50 hội thoại (không đóng ở giữa): vòng bù tin chỉ được có MỘT
    for (let i = 1; i <= 50; i++) {
      hook.S.msgs = [{ _id: "m" + i, localUrl: cnt.createObjectURL() }];       // ảnh vừa gửi (blob:)
      hook.openThread(row(i, i % 2 ? "user" : "group"));
      await flushMicrotasks(5);
      assert.ok(cnt.intervals.size <= base.iv + 1, "interval tăng ở hội thoại " + i + ": " + cnt.intervals.size);
    }
    assert.equal(cnt.intervals.size, base.iv + 1, "đang mở 1 hội thoại ⇒ đúng +1 interval (startPoll)");
    // đóng: startPoll phải dừng
    hook.toList();
    assert.equal(cnt.intervals.size, base.iv, "đóng hội thoại ⇒ interval về mức cũ");
    // mở/đóng thêm 50 lần
    for (let i = 51; i <= 100; i++) { hook.openThread(row(i)); hook.toList(); }
    assert.equal(cnt.intervals.size, base.iv);
    assert.equal(cnt.listenerCount("doc"), base.doc, "listener document không tăng");
    assert.equal(cnt.listenerCount("win"), base.win, "listener window không tăng");
    assert.ok(cnt.urls.size <= 1, "objectURL của tin đang xem phải được revoke khi đổi/đóng hội thoại, còn " + cnt.urls.size);
  });

  it("2. mở bảng cảm xúc/lightbox 50 lần: mỗi lần đóng đều gỡ listener keydown", async () => {
    const { hook, cnt } = await loadApp();
    hook.S.uid = "me"; hook.openThread(row(1));
    const base = cnt.listenerCount("doc");
    for (let i = 0; i < 50; i++) {
      hook.openReactionSheet({ _id: "m" + i, id: "m" + i });
      assert.ok(cnt.listenerCount("doc") <= base + 1);
    }
    hook.closeReactionSheet();
    for (let i = 0; i < 50; i++) hook.openLightbox([{ src: "/a.jpg", kind: "photo" }], 0);
    hook.closeLightbox();
    assert.equal(cnt.listenerCount("doc"), base, "đóng xong không còn listener keydown dư");
  });

  it("3. khay đính kèm: vẽ lại 50 lần chỉ giữ objectURL của tệp đang hiện; gửi/đổi hội thoại ⇒ 0", async () => {
    const { hook, cnt } = await loadApp();
    hook.S.uid = "me"; hook.openThread(row(1));
    const files = [{ name: "a.png", type: "image/png" }, { name: "b.mp4", type: "video/mp4" }, { name: "c.txt", type: "text/plain" }];
    for (let i = 0; i < 50; i++) { hook.S.pending = files.slice(); hook.renderTray(); }
    assert.ok(cnt.urls.size <= 2, "khay có 2 tệp xem trước ⇒ tối đa 2 URL sống, thực tế " + cnt.urls.size);
    assert.ok(cnt.urlsCreated >= 100, "bộ đếm phải thực sự đếm lần tạo (" + cnt.urlsCreated + ")");
    hook.openThread(row(2));       // đổi hội thoại ⇒ S.pending = [] + renderTray()
    assert.equal(cnt.urls.size, 0);
  });
});

describe("RALO tài nguyên JS — 20 cuộc gọi giả", () => {
  it("4. mic/loa/camera của máy: mở-đóng 20 cuộc gọi ⇒ mọi track dừng, AudioContext đóng, interval/listener không tăng", async () => {
    const { hook, cnt, getEl } = await loadApp();
    hook.S.uid = "me";
    const base = { iv: cnt.intervals.size, doc: cnt.listenerCount("doc"), win: cnt.listenerCount("win") };
    for (let i = 1; i <= 20; i++) {
      hook.S.calls = { active: { call_id: "c" + i, thread_id: "u1", type: "voice", status: "answered", answered_at: 1, direction: "out", media: { audio_token: "tok" + i } }, calls: [] };
      hook.renderCallCard();                 // thẻ cuộc gọi ghi nhận cuộc gọi mới (như khi người dùng thấy cuộc gọi rồi mới bấm mic)
      await hook.startBrowserMic();
      hook.startListenWithSink("tok" + i, "");
      await hook.startBrowserCam();
      if (i === 1) assert.ok(cnt.openTracks() >= 1, "mic/camera phải thật sự mở trong cuộc gọi (kiểm chứng bộ đếm không rỗng)");
      assert.ok(cnt.intervals.size <= base.iv + 1 + 1, "tối đa 1 interval camera (+ không có gì khác) trong cuộc gọi, thực tế " + (cnt.intervals.size - base.iv));
      hook.S.calls = { active: null, calls: [] };
      hook.renderCallCard();                 // cuộc gọi kết thúc ⇒ phải dừng mic/loa/camera
      await flushMicrotasks(5);
    }
    assert.equal(cnt.openTracks(), 0, "mọi track mic/camera đã stop()");
    assert.ok(cnt.streams.length >= 20, "đã mở stream cho mỗi cuộc gọi (" + cnt.streams.length + ")");
    assert.ok(cnt.contexts.length >= 20, "đã tạo AudioContext cho mỗi cuộc gọi (" + cnt.contexts.length + ")");
    assert.ok(cnt.contexts.every((c) => c.state === "closed"), "mọi AudioContext đã close()");
    assert.equal(cnt.intervals.size, base.iv, "interval về mức cũ");
    assert.equal(cnt.listenerCount("doc"), base.doc, "listener document về mức cũ");
    assert.equal(cnt.listenerCount("win"), base.win);
  });

  it("5. loa độ trễ thấp ở trạng thái «suspended» lặp lại: chỉ MỘT cặp listener pointerdown/keydown, stopListen gỡ hết", async () => {
    const outputs = [];
    const { hook, cnt } = await loadApp({
      sandbox: {
        LowLat: {
          supported: () => true,
          output: (url, hooks) => { const o = { url, hooks, stopped: 0, resume() {}, stop() { this.stopped++; } }; outputs.push(o); return o; },
        },
      },
    });
    hook.S.uid = "me";
    hook.S.calls = { active: { call_id: "c1", thread_id: "u1", type: "voice", status: "answered", answered_at: 1, direction: "out" }, calls: [] };
    hook.renderCallCard();
    const base = cnt.listenerCount("doc");
    hook.startListenWithSink("tok", "");
    assert.equal(outputs.length, 1);
    for (let i = 0; i < 30; i++) outputs[0].hooks.onState("suspended");
    assert.equal(cnt.listenerCount("doc"), base + 2, "30 lần suspended ⇒ vẫn chỉ +2 listener (pointerdown+keydown)");
    hook.stopListen();
    assert.equal(cnt.listenerCount("doc"), base, "stopListen gỡ listener chờ cử chỉ");
    assert.equal(outputs[0].stopped, 1);
  });

  it("6. mic: AudioContext lỗi giữa chừng ⇒ vẫn dừng track và đóng context (không rò mic), cờ đang-mở được nhả", async () => {
    const { hook, cnt } = await loadApp();
    hook.S.uid = "me";
    hook.S.calls = { active: { call_id: "c1", thread_id: "u1", type: "voice", status: "answered", answered_at: 1, direction: "out" }, calls: [] };
    hook.renderCallCard();
    cnt.failSource = true;
    for (let i = 0; i < 20; i++) await hook.startBrowserMic().then(() => assert.fail("phải ném lỗi"), (e) => assert.match(String(e.message), /boom/));
    assert.equal(cnt.openTracks(), 0, "track mic phải được stop() dù lỗi");
    assert.equal(cnt.streams.length, 20);
    assert.ok(cnt.contexts.length === 20 && cnt.contexts.every((c) => c.state === "closed"), "AudioContext phải được close()");
    cnt.failSource = false;
    await hook.startBrowserMic();            // sau lỗi vẫn mở lại được (bmicStarting đã nhả)
    assert.equal(cnt.openTracks(), 1);
    hook.stopBrowserMic();
    assert.equal(cnt.openTracks(), 0);
  });
});

describe("RALO tài nguyên JS — Map/Set/đối tượng cache có trần", () => {
  it("7. nhãn dán: 5000 nhãn khác nhau ⇒ stickerUrls ≤ 2000, mục mới nhất còn", async () => {
    const { hook } = await loadApp();
    for (let i = 1; i <= 5000; i++) hook.cacheStickerItem({ id: String(i), url: "https://cdn.example.com/s/" + i + ".webp" });
    assert.ok(hook.S.stickerUrls.size <= 2000, "stickerUrls " + hook.S.stickerUrls.size);
    assert.ok(hook.S.stickerUrls.has("5000"), "mục mới nhất phải còn");
    assert.ok(!hook.S.stickerUrls.has("1"), "mục cũ nhất bị bỏ");
  });

  it("8. setCapped/addCapped: LRU + trần, ghi lại mục cũ đưa lên cuối", async () => {
    const { hook } = await loadApp();
    const m = new Map();
    for (let i = 0; i < 10; i++) hook.setCapped(m, i, i, 3);
    assert.deepEqual([...m.keys()], [7, 8, 9]);
    hook.setCapped(m, 7, "x", 3); hook.setCapped(m, 10, 10, 3);
    assert.deepEqual([...m.keys()], [9, 7, 10]);
    const s = new Set();
    for (let i = 0; i < 100; i++) hook.addCapped(s, "k" + i, 5);
    assert.equal(s.size, 5); assert.ok(s.has("k99") && !s.has("k0"));
  });

  it("9. danh bạ nhớ tạm: people/profileUntil quá 5000 ⇒ trimPeople cắt về ≤ 5000 (profileUntil hết hạn bị bỏ)", async () => {
    const { hook } = await loadApp();
    const now = Date.now();
    for (let i = 0; i < 7000; i++) { hook.S.people.set("p" + i, { id: "p" + i }); hook.S.profileUntil.set("p" + i, now + 600000); }
    for (let i = 0; i < 100; i++) hook.S.profileUntil.set("old" + i, now - 1000);
    hook.trimPeople();
    assert.ok(hook.S.people.size <= 5000, "people " + hook.S.people.size);
    assert.ok(hook.S.profileUntil.size <= 5000, "profileUntil " + hook.S.profileUntil.size);
    assert.ok(!hook.S.profileUntil.has("old0"), "mục hết hạn bị bỏ");
    assert.ok(hook.S.people.has("p6999"), "mục mới nhất còn");
  });

  it("10. tin ghim nhóm: mở 400 nhóm ⇒ pinCache ≤ 300", async () => {
    const { hook } = await loadApp({ fetchHandler: async (u, base) => (base === "/api/svc/get_list_pin_topics" ? { ok: true, status: 200, json: async () => ({ data: [] }) } : undefined) });
    hook.S.uid = "me";
    for (let i = 1; i <= 400; i++) { const g = { type: "group", id: "g" + i, name: "N" + i }; hook.S.cur = g; await hook.loadGroupPins(g); }
    assert.ok(hook.S.pinCache.size <= 300, "pinCache " + hook.S.pinCache.size);
    assert.ok(hook.S.pinCache.size >= 250, "vẫn nhớ được (không xoá sạch) " + hook.S.pinCache.size);
  });

  it("11. tập id thu hồi/xoá: 20000 id ⇒ ≤ 5000 (SSE recall/delete)", async () => {
    const { hook } = await loadApp();
    for (let i = 0; i < 20000; i++) { hook.addCapped(hook.S.recalled, "r" + i, 5000); hook.addCapped(hook.S.deleted, "d" + i, 5000); }
    assert.equal(hook.S.recalled.size, 5000); assert.equal(hook.S.deleted.size, 5000);
  });
});

describe("RALO tài nguyên JS — noOverlap, nhả media, ghi âm có trần", () => {
  it("12. noOverlap: tick chồng lên tick chưa xong bị bỏ; xong rồi chạy lại; lỗi cũng nhả khoá", async () => {
    const { hook } = await loadApp();
    let runs = 0, release;
    const slow = hook.noOverlap(() => { runs++; return new Promise((r) => { release = r; }); });
    for (let i = 0; i < 25; i++) slow();
    assert.equal(runs, 1, "25 tick khi tick đầu chưa xong ⇒ chỉ chạy 1");
    release(); await flushMicrotasks();
    slow(); assert.equal(runs, 2);
    release(); await flushMicrotasks();
    let n = 0;
    const bad = hook.noOverlap(async () => { n++; throw new Error("x"); });
    await bad().catch(() => {}); await bad().catch(() => {});
    assert.equal(n, 2, "lỗi không giữ khoá");
  });

  it("13. setInterval gọi mạng của cửa sổ chính (loadCalls 2 s) bọc noOverlap: yêu cầu còn treo thì tick sau bị bỏ", async () => {
    let block = false, hits = 0, release = null;
    const o = await loadApp({ fetchHandler: async (u, base) => {
      if (block && base === "/api/calls") { hits++; await new Promise((r) => { release = r; }); return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) }; }
      return undefined;
    } });
    await o.hook.boot();
    await flushMicrotasks();
    const calls2s = [...o.cnt.intervals.values()].filter((x) => x.ms === 2000);
    assert.equal(calls2s.length, 1, "đúng một interval 2 s");
    block = true;
    for (let i = 0; i < 10; i++) calls2s[0].fn();
    await flushMicrotasks(5);
    assert.equal(hits, 1, "10 tick khi yêu cầu còn treo ⇒ chỉ 1 yêu cầu, thực tế " + hits);
    release(); await flushMicrotasks();
    calls2s[0].fn(); await flushMicrotasks(5);
    assert.equal(hits, 2, "xong rồi tick sau chạy lại");
    release(); await flushMicrotasks();
    // boot() gọi lần nữa (đăng nhập QR xong) KHÔNG tạo thêm interval toàn cục
    block = false;
    const n = o.cnt.intervals.size;
    await o.hook.boot(); await o.hook.boot();
    assert.equal(o.cnt.intervals.size, n, "boot lặp không nhân interval");
  });

  it("14. releaseMsgMedia: đổi hội thoại ⇒ video/audio trong khung tin bị pause + gỡ src + load()", async () => {
    const { hook, getEl } = await loadApp();
    hook.S.uid = "me";
    const mk = () => { const e = { paused: false, attrs: { src: "/api/file/view?x" }, loaded: 0, pause() { this.paused = true; }, removeAttribute(k) { delete this.attrs[k]; }, load() { this.loaded++; } }; return e; };
    const media = [mk(), mk(), mk()];
    getEl("msgs").querySelectorAll = (sel) => (/video/.test(sel) ? media : []);
    hook.openThread(row(2));
    for (const m of media) { assert.ok(m.paused && m.loaded === 1 && !("src" in m.attrs), "video/audio phải được nhả"); }
    // toList cũng nhả
    const m2 = [mk()]; getEl("msgs").querySelectorAll = () => m2; hook.toList();
    assert.ok(m2[0].paused && m2[0].loaded === 1);
  });

  it("15. ghi âm tin thoại tự dừng sau trần 10 phút (đúng một lần), micro được nhả", async () => {
    let recorder = null;
    class FakeRecorder {
      constructor(stream) { this.stream = stream; this.state = "inactive"; this.stops = 0; recorder = this; }
      static isTypeSupported() { return true; }
      start() { this.state = "recording"; }
      stop() { if (this.state === "inactive") throw new Error("InvalidStateError"); this.state = "inactive"; this.stops++; if (this.onstop) Promise.resolve().then(() => this.onstop()); }
    }
    const { hook, cnt, sandbox, getEl } = await loadApp({ sandbox: { MediaRecorder: FakeRecorder, File: class { constructor(parts, name, o) { this.name = name; this.type = o && o.type; } }, FormData: class { constructor() { this.d = []; } append(k, v) { this.d.push([k, v]); } } } });
    hook.S.uid = "me"; hook.openThread(row(1));
    const msgIn = getEl("msg-in"); if (typeof msgIn.after !== "function") msgIn.after = () => {};
    const before = cnt.intervals.size;
    await hook.toggleRecord();
    assert.ok(recorder && recorder.state === "recording", "đã bắt đầu ghi");
    assert.equal(cnt.intervals.size, before + 1, "1 interval đếm giờ");
    const timer = [...cnt.intervals.values()].pop();
    cnt.fakeNow += 9 * 60 * 1000; timer.fn();
    assert.equal(recorder.stops, 0, "9 phút chưa tới trần");
    cnt.fakeNow += 2 * 60 * 1000; timer.fn(); timer.fn(); timer.fn();
    assert.equal(recorder.stops, 1, "quá 10 phút: dừng đúng 1 lần dù tick lặp");
    await flushMicrotasks(10);
    assert.equal(cnt.intervals.size, before, "dừng ghi ⇒ gỡ interval đếm giờ");
    assert.equal(cnt.openTracks(), 0, "micro đã nhả");
    void sandbox;
  });
});

describe("RALO tài nguyên JS — cửa sổ cuộc gọi & app cũ (kiểm mã nguồn)", () => {
  const read = (p) => fs.readFileSync(path.join(ROOT, p), "utf8");
  it("16. call.js / call-video.js: setInterval gọi mạng bọc noOverlap", () => {
    const call = read("static/zalo/call.js"), cv = read("static/zalo/call-video.js");
    assert.ok(/setInterval\(noOverlap\(loadCalls\), 1500\)/.test(call));
    assert.ok(/setInterval\(noOverlap\(\(\) => \{[^}]*refreshMedia\(\);? \}\), 3000\)/.test(call));
    assert.ok(/setInterval\(noOverlap\(loadCalls\), 1500\)/.test(cv));
    assert.ok(!/setInterval\(loadCalls/.test(call + cv), "không còn setInterval(loadCalls…) trần");
  });
  it("17. static/app.js (giao diện cũ): loadCalls/inbox bọc noOverlap, ghi âm có trần + huỷ khi rời khung chat", () => {
    const legacy = read("static/app.js");
    assert.ok(/setInterval\(noOverlap\(loadCalls\), 3000\)/.test(legacy));
    assert.ok(/setInterval\(noOverlap\(refreshInboxSummary\), 6000\)/.test(legacy));
    assert.ok(/MAX_VOICE_REC_MS = 10 \* 60 \* 1000/.test(legacy));
    assert.ok(/function show\(view\) \{\s*currentView = view;\s*if \(view !== "view-chat"\) cancelRecording\(\);/.test(legacy));
    assert.ok(/function openThread\(row\) \{\s*cancelRecording\(\);/.test(legacy));
  });
  it("18. SSE: createSseRecovery.stop() đóng EventSource và gỡ mọi timer (không rò khi đóng/mở lại 50 lần)", () => {
    const sse = require(path.join(ROOT, "static/zalo/sse.js"));
    const timers = new Map(); let nextT = 1; const live = new Set();
    class ES { constructor() { live.add(this); } addEventListener() {} close() { live.delete(this); } }
    for (let i = 0; i < 50; i++) {
      const r = sse.createSseRecovery({ EventSource: ES, setTimeout: (fn) => { const id = nextT++; timers.set(id, fn); return id; }, clearTimeout: (id) => timers.delete(id), listeners: { message() {} } });
      r.start(); r.resume(); r.stop();
    }
    assert.equal(live.size, 0, "không còn EventSource mở");
    assert.equal(timers.size, 0, "không còn timer treo");
  });
});
