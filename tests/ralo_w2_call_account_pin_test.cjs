const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const APP_JS_PATH = path.join(ROOT, "static/zalo/app.js");
const SSE_JS_PATH = path.join(ROOT, "static/zalo/sse.js");
const CALL_JS_PATH = path.join(ROOT, "static/zalo/call.js");

function createMockDom() {
  const elements = new Map();
  const makeEl = (id, tag = "div", depth = 0) => {
    let text = "";
    let html = "";
    const el = {
      id,
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children: [],
      listeners: {},
      firstChild: null,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      className: "",
      src: "",
      href: "",
      type: "",
      placeholder: "",
      onload: null,
      onerror: null,
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => this._set.add(x)); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); },
        toggle(x, f) {
          if (f === undefined) {
            if (this._set.has(x)) this._set.delete(x);
            else this._set.add(x);
          } else if (f) this._set.add(x);
          else this._set.delete(x);
        },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      appendChild(c) {
        if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; return c; }
        this.children.push(c); return c;
      },
      insertBefore(c) { this.children.unshift(c); return c; },
      append(...cs) {
        for (const c of cs) {
          if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; }
          else this.children.push(c);
        }
      },
      replaceChildren(...cs) { this.children = []; this.append(...cs); },
      replaceWith() {},
      remove() {},
      focus() {},
      blur() {},
      click() { for (const fn of this.listeners.click || []) fn({ currentTarget: this, target: this, preventDefault() {} }); },
      scrollIntoView() {},
      setAttribute(k, v) { this[k] = v; },
      getAttribute(k) { return this[k] ?? null; },
      removeAttribute(k) { delete this[k]; },
      closest() { return null; },
      querySelector() { return makeEl("", "div"); },
      querySelectorAll() { return []; },
      getElementsByTagName() { return []; },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
      get innerText() { return text; },
      set innerText(v) { text = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };
    return el;
  };
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };
  const document = {
    getElementById: (id) => getEl(String(id)),
    querySelector: () => makeEl("", "div"),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
    body: makeEl("body", "body"),
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document };
}

function flushMicrotasks(n = 10) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function loadZaloApp(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  const storage = new Map();
  const openCalls = [];
  const fetchImpl = opts.fetch || (async () => ({ ok: true, status: 200, json: async () => ({}), text: async () => "{}" }));

  class FakeAudioContext {
    constructor() {
      this.sampleRate = 16000;
      this.state = "running";
      this.destination = {};
    }
    async resume() {}
    async close() {}
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() { return { onaudioprocess: null, connect() {}, disconnect() {} }; }
  }

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.closed = false;
    }
    addEventListener(name, fn) { (this.listeners[name] = this.listeners[name] || []).push(fn); }
    close() { this.closed = true; }
  }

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
    Promise,
    Error,
    TypeError,
    RegExp,
    Number,
    String,
    Boolean,
    Int16Array,
    Float32Array,
    Uint8Array,
    ArrayBuffer,
    URLSearchParams,
    Intl,
    encodeURIComponent,
    decodeURIComponent,
    isNaN,
    isFinite,
    parseInt,
    parseFloat,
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
    navigator: {
      mediaDevices: {
        getUserMedia: async () => ({ getTracks: () => [{ stop() {} }] }),
      },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: {
      getItem: () => null,
      setItem: () => {},
      removeItem: () => {},
    },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: opts.search || "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    Notification: { permission: "denied" },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    EventSource: FakeEventSource,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    Blob: class { constructor(parts, o) { this.parts = parts; this.type = o?.type || ""; } },
    FormData: class { constructor() { this.items = []; } append(k, v) { this.items.push([k, v]); } },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => Date.now() },
    open: (url, name, features) => {
      const popup = {
        url,
        name,
        features,
        closed: false,
        focusCount: 0,
        focus() { this.focusCount += 1; },
        close() { this.closed = true; },
        document: createMockDom().document,
      };
      openCalls.push({ url, name, features, popup });
      return popup;
    },
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  const sseSrc = fs.readFileSync(SSE_JS_PATH, "utf8");
  const appSrc = fs.readFileSync(APP_JS_PATH, "utf8");
  vm.runInContext(sseSrc, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");
  return { sandbox, hook, elements, getEl, openCalls, storage };
}

function makeCallSandbox(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  const storage = new Map();
  let nextTimerId = 1;
  const timers = new Map();
  const images = [];
  const requests = [];
  let nowMs = 10000;

  class FakeImage {
    constructor() {
      this.src = "";
      this.onload = null;
      this.onerror = null;
      images.push(this);
    }
  }

  const fetchImpl = opts.fetch || (async (url, init) => {
    const method = (init && init.method) || "GET";
    const body = init && init.body ? JSON.parse(init.body) : null;
    requests.push({ method, url: String(url), body });
    const u = String(url);
    if (u.startsWith("/api/contacts")) {
      return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
    }
    if (u.startsWith("/api/calls")) {
      return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: true }, video: { alive: false }, standby_camera: true, gain: { mic: 110, speaker: 100 } }) };
  });

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    Promise,
    Error,
    TypeError,
    RegExp,
    Number,
    String,
    Boolean,
    encodeURIComponent,
    decodeURIComponent,
    isNaN,
    isFinite,
    parseInt,
    parseFloat,
    Image: FakeImage,
    setTimeout: (fn, ms = 0) => {
      const id = nextTimerId++;
      timers.set(id, { id, fn, ms, cleared: false });
      return id;
    },
    clearTimeout: (id) => {
      if (id !== undefined && id !== null && timers.has(id)) {
        timers.get(id).cleared = true;
        timers.delete(id);
      }
    },
    setInterval: () => 1,
    clearInterval: () => {},
    document,
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    location: opts.location || { href: "http://127.0.0.1:8080/call" },
    performance: { now: () => nowMs },
    close: () => {},
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: fetchImpl,
  };
  if (opts.includeURLSearchParams !== false) {
    sandbox.URLSearchParams = URLSearchParams;
  }
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  let hook = null;
  sandbox.__CALL_TEST_HOOK__ = (h) => { hook = h; };
  vm.createContext(sandbox);
  const src = fs.readFileSync(CALL_JS_PATH, "utf8");
  vm.runInContext(src, sandbox);
  assert.ok(hook, "expected __CALL_TEST_HOOK__ to be registered");

  return {
    sandbox,
    hook,
    elements,
    getEl,
    timers,
    images,
    requests,
    fireTimersByDelay: (ms) => {
      const matching = [...timers.values()].filter((t) => t.ms === ms && !t.cleared);
      for (const t of matching) {
        timers.delete(t.id);
        t.fn();
      }
      return matching.length;
    },
  };
}

describe("W2 call account pinning", () => {
  it("app.js openCallWindow pins account query, ingress prefix, account-scoped window name, focus/reopen on switch, MouseEvent arg, and answerCall", async () => {
    const env = loadZaloApp({
      fetch: async () => ({
        ok: true,
        status: 200,
        json: async () => ({ ok: true, devices: { mic: [], speaker: [], camera: [] }, active: null, calls: [] }),
        text: async () => "{}",
      }),
    });
    const { sandbox, hook, openCalls } = env;

    // 1. S.uid = "accB" opens /call?account=accB with account-scoped window name
    hook.S.uid = "accB";
    hook.S.callWin = null;
    hook.S.calls.active = null;
    const winB1 = hook.openCallWindow();
    assert.equal(openCalls.length, 1);
    assert.equal(openCalls[0].url, "/call?account=accB");
    assert.ok(openCalls[0].name.includes("accB"), `expected account-scoped window name for accB, got ${openCalls[0].name}`);
    assert.notEqual(openCalls[0].name, "zalo-call");
    assert.equal(winB1, openCalls[0].popup);

    // 2. Same S.uid = "accB" focuses existing popup instead of reopening
    const winB2 = hook.openCallWindow();
    assert.equal(openCalls.length, 1, "expected existing popup to be reused when S.uid is unchanged");
    assert.equal(winB1.focusCount, 1, "expected existing popup to be focused");
    assert.equal(winB2, winB1);

    // 3. Switching S.uid to "accC" while accB popup is still open opens a new URL & different window name
    hook.S.uid = "accC";
    const winC = hook.openCallWindow();
    assert.equal(openCalls.length, 2, "expected new window.open when S.uid switches to accC");
    assert.equal(openCalls[1].url, "/call?account=accC");
    assert.ok(openCalls[1].name.includes("accC"), `expected account-scoped window name for accC, got ${openCalls[1].name}`);
    assert.notEqual(openCalls[1].name, openCalls[0].name, "expected distinct window names for different accounts");
    assert.equal(winC, openCalls[1].popup);

    // 4. Ingress prefix with window.__zIng = "/api/hassio_ingress/tok"
    sandbox.__zIng = "/api/hassio_ingress/tok";
    hook.S.uid = "accB";
    hook.S.callWin = null;
    hook.openCallWindow();
    assert.equal(openCalls.length, 3);
    assert.equal(openCalls[2].url, "/api/hassio_ingress/tok/call?account=accB");
    assert.ok(openCalls[2].name.includes("accB"));
    sandbox.__zIng = "";

    // 5. MouseEvent passed via onclick ({ type: "click" }) uses S.uid (or S.calls.active.account if set)
    hook.S.uid = "accB";
    hook.S.callWin = null;
    hook.S.calls.active = null;
    hook.openCallWindow({ type: "click" });
    assert.equal(openCalls.length, 4);
    assert.equal(openCalls[3].url, "/call?account=accB");
    assert.ok(openCalls[3].name.includes("accB"));

    hook.S.uid = "accB";
    hook.S.callWin = null;
    hook.S.calls.active = { call_id: "c-act", account: "accActive" };
    hook.openCallWindow({ type: "click" });
    assert.equal(openCalls.length, 5);
    assert.equal(openCalls[4].url, "/call?account=accActive");
    assert.ok(!openCalls[4].url.includes("object"), "must not serialize MouseEvent into account query");

    // 6. answerCall({ call_id: "c9", type: "video", account: "accX", thread_id: "t1" }) pins accX even if S.uid differs
    sandbox.localStorage.setItem("zalo-calldev-in", JSON.stringify({ skip: true }));
    sandbox.localStorage.setItem("zalo-callwin", "1");
    hook.S.uid = "accB";
    hook.S.callWin = null;
    hook.S.calls.active = null;
    await hook.answerCall({ call_id: "c9", type: "video", account: "accX", thread_id: "t1" });
    assert.equal(openCalls.length, 6);
    assert.equal(openCalls[5].url, "/call?account=accX");
    assert.ok(openCalls[5].name.includes("accX"), `expected account-scoped window name for accX, got ${openCalls[5].name}`);
  });

  it("call.js with ?account=accB pins account=accB on all API requests and video view/snapshot URLs", async () => {
    const env = makeCallSandbox({
      location: { href: "http://127.0.0.1:8080/call?account=accB", search: "?account=accB" },
    });
    await flushMicrotasks();

    assert.ok(env.requests.some((r) => r.method === "GET" && r.url === "/api/contacts?account=accB"), "boot /api/contacts must pin account=accB");
    assert.ok(env.requests.some((r) => r.method === "GET" && r.url === "/api/calls?account=accB"), "boot /api/calls must pin account=accB");

    env.requests.length = 0;

    // Answered video call -> triggers refreshMedia() POST /api/call/media?account=accB (status)
    const videoCall = {
      call_id: "c1",
      thread_id: "t1",
      peer: "Peer Video",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 5 } },
    };
    env.hook.S.call = videoCall;
    env.hook.S.cm.id = "";
    env.hook.S.cm.loaded = false;
    env.hook.render();
    await flushMicrotasks();

    assert.ok(
      env.requests.some((r) => r.method === "POST" && r.url === "/api/call/media?account=accB" && r.body && r.body.action === "status"),
      "refreshMedia status must pin account=accB"
    );

    // toggleMedia("mic") & changeGain("mic", 10)
    await env.hook.toggleMedia("mic");
    assert.ok(
      env.requests.some((r) => r.method === "POST" && r.url === "/api/call/media?account=accB" && r.body && r.body.target === "mic" && (r.body.action === "start" || r.body.action === "stop")),
      "toggleMedia('mic') must POST /api/call/media?account=accB"
    );

    await env.hook.changeGain("mic", 10);
    assert.ok(
      env.requests.some((r) => r.method === "POST" && r.url === "/api/call/media?account=accB" && r.body && r.body.action === "gain" && r.body.target === "mic"),
      "changeGain('mic', 10) must POST /api/call/media?account=accB"
    );

    // toggleMedia("video") on video call -> POST /api/call/video?account=accB
    env.hook.S.cm.video = false;
    await env.hook.toggleMedia("video");
    assert.ok(
      env.requests.some((r) => r.method === "POST" && r.url === "/api/call/video?account=accB"),
      "toggleMedia('video') on video call must POST /api/call/video?account=accB"
    );

    // toggleMedia("video") on voice call -> POST /api/call/upgrade_video?account=accB
    const voiceCall = {
      call_id: "c2",
      thread_id: "t2",
      peer: "Peer Voice",
      type: "user",
      status: "answered",
      answered_at: 200,
      media: { settling: false, counters: { rtp_rx: 5 } },
    };
    env.hook.S.call = voiceCall;
    env.hook.S.cm.id = "c2";
    env.hook.S.cm.video = false;
    env.hook.S.cm.busy = "";
    await env.hook.toggleMedia("video");
    assert.ok(
      env.requests.some((r) => r.method === "POST" && r.url === "/api/call/upgrade_video?account=accB"),
      "toggleMedia('video') on voice call must POST /api/call/upgrade_video?account=accB"
    );

    // endCall, answerCall, rejectCall
    env.hook.S.call = voiceCall;
    await env.hook.endCall();
    assert.ok(env.requests.some((r) => r.method === "POST" && r.url === "/api/call/end?account=accB"), "endCall must POST /api/call/end?account=accB");

    env.hook.S.call = voiceCall;
    await env.hook.answerCall();
    assert.ok(env.requests.some((r) => r.method === "POST" && r.url === "/api/call/answer?account=accB"), "answerCall must POST /api/call/answer?account=accB");

    env.hook.S.call = voiceCall;
    await env.hook.rejectCall();
    assert.ok(env.requests.some((r) => r.method === "POST" && r.url === "/api/call/reject?account=accB"), "rejectCall must POST /api/call/reject?account=accB");

    // Video view stream src + retry src + fallback snapshot img.src
    const el = env.getEl("cw-vview");
    env.hook.S.vid = null;
    env.hook.S.call = videoCall;
    env.hook.startVideo(videoCall);
    assert.match(String(el.src), /^\/api\/call\/video\/view\?.*account=accB(?:&|$)/, `expected stream src to pin account=accB, got ${el.src}`);

    el.onerror();
    assert.equal(env.fireTimersByDelay(3000), 1, "expected 3000ms retry timer");
    assert.match(String(el.src), /^\/api\/call\/video\/view\?.*account=accB(?:&|$)/, `expected retry stream src to pin account=accB, got ${el.src}`);

    el.onerror();
    assert.ok(env.images.length >= 1, "expected fallback snapshot Image to be created");
    const snapSrc = String(env.images[env.images.length - 1].src);
    assert.match(snapSrc, /^\/api\/call\/video\/snapshot\?.*account=accB(?:&|$)/, `expected snapshot src to pin account=accB, got ${snapSrc}`);
  });

  it("call.js works without URLSearchParams or location.search (parses location.href with encoded account)", async () => {
    const env = makeCallSandbox({
      includeURLSearchParams: false,
      location: { href: "http://localhost/call?account=acc%20B" },
    });
    assert.equal(typeof env.sandbox.URLSearchParams, "undefined");
    await flushMicrotasks();

    assert.ok(env.requests.some((r) => r.method === "GET" && r.url === "/api/contacts?account=acc%20B"), "must pin account=acc%20B on /api/contacts");
    assert.ok(env.requests.some((r) => r.method === "GET" && r.url === "/api/calls?account=acc%20B"), "must pin account=acc%20B on /api/calls");

    const callObj = {
      call_id: "c3",
      thread_id: "t3",
      peer: "Peer C",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 5 } },
    };
    env.hook.S.call = callObj;
    env.hook.S.cm.id = "";
    env.hook.S.cm.loaded = false;
    env.hook.render();
    await flushMicrotasks();

    await env.hook.toggleMedia("mic");
    await env.hook.endCall();

    assert.ok(env.requests.some((r) => r.url === "/api/call/media?account=acc%20B"), "must pin account=acc%20B on /api/call/media");
    assert.ok(env.requests.some((r) => r.url === "/api/call/end?account=acc%20B"), "must pin account=acc%20B on /api/call/end");

    const el = env.getEl("cw-vview");
    env.hook.S.vid = null;
    env.hook.S.call = callObj;
    env.hook.startVideo(callObj);
    assert.match(String(el.src), /^\/api\/call\/video\/view\?.*account=acc%20B(?:&|$)/, `expected stream src to pin account=acc%20B, got ${el.src}`);
    assert.equal(env.fireTimersByDelay(6000), 1, "expected 6000ms fallback timer");
    assert.ok(env.images.length >= 1);
    assert.match(String(env.images[env.images.length - 1].src), /^\/api\/call\/video\/snapshot\?.*account=acc%20B(?:&|$)/);
  });

  it("call.js without ?account= leaves /api/calls and /api/call/... URLs without account= param", async () => {
    const env = makeCallSandbox({
      location: { href: "http://127.0.0.1:8080/call", search: "" },
    });
    await flushMicrotasks();

    assert.ok(env.requests.some((r) => r.method === "GET" && r.url === "/api/contacts"));
    assert.ok(env.requests.some((r) => r.method === "GET" && r.url === "/api/calls"));

    const videoCall = {
      call_id: "c4",
      thread_id: "t4",
      peer: "Peer D",
      type: "video",
      status: "answered",
      answered_at: 100,
      media: { settling: false, counters: { rtp_rx: 5 } },
    };
    env.hook.S.call = videoCall;
    env.hook.S.cm.id = "";
    env.hook.S.cm.loaded = false;
    env.hook.render();
    await flushMicrotasks();

    await env.hook.toggleMedia("mic");
    await env.hook.changeGain("mic", 10);
    await env.hook.toggleMedia("video");

    const voiceCall = { ...videoCall, call_id: "c5", type: "user" };
    env.hook.S.call = voiceCall;
    env.hook.S.cm.id = "c5";
    env.hook.S.cm.video = false;
    env.hook.S.cm.busy = "";
    await env.hook.toggleMedia("video");

    env.hook.S.call = voiceCall;
    await env.hook.endCall();
    env.hook.S.call = voiceCall;
    await env.hook.answerCall();
    env.hook.S.call = voiceCall;
    await env.hook.rejectCall();

    assert.ok(env.requests.some((r) => r.url === "/api/call/media"));
    assert.ok(env.requests.some((r) => r.url === "/api/call/video"));
    assert.ok(env.requests.some((r) => r.url === "/api/call/upgrade_video"));
    assert.ok(env.requests.some((r) => r.url === "/api/call/end"));
    assert.ok(env.requests.some((r) => r.url === "/api/call/answer"));
    assert.ok(env.requests.some((r) => r.url === "/api/call/reject"));
    for (const req of env.requests) {
      assert.ok(!req.url.includes("account="), `unexpected account= param in ${req.url}`);
    }

    const el = env.getEl("cw-vview");
    env.hook.S.vid = null;
    env.hook.S.call = videoCall;
    env.hook.startVideo(videoCall);
    assert.ok(String(el.src).startsWith("/api/call/video/view?") && !String(el.src).includes("account="));
    assert.equal(env.fireTimersByDelay(6000), 1);
    assert.ok(env.images.length >= 1);
    const snapSrc = String(env.images[env.images.length - 1].src);
    assert.ok(snapSrc.startsWith("/api/call/video/snapshot?") && !snapSrc.includes("account="));
  });
});
