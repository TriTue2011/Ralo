const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

function createMockDom() {
  const elements = new Map();
  const docListeners = {};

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
      download: "",
      type: "",
      placeholder: "",
      options: [],
      selectedIndex: 0,
      selectedOptions: [{ textContent: "" }],
      files: [],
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
        if (c && c.nodeType === 11) {
          for (const ch of c.children) { ch.parentNode = this; ch.parentElement = this; this.children.push(ch); }
          c.children = [];
          return c;
        }
        if (c && typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        this.children.push(c);
        if (this.tagName === "SELECT" && c && c.tagName === "OPTION") this.options.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (c && typeof c === "object") { c.parentNode = this; c.parentElement = this; }
        const idx = ref ? this.children.indexOf(ref) : -1;
        if (idx >= 0) this.children.splice(idx, 0, c);
        else this.children.unshift(c);
        return c;
      },
      append(...cs) { for (const c of cs) this.appendChild(c); },
      replaceChildren(...cs) { this.children = []; this.append(...cs); },
      replaceWith() {},
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
        }
        this.parentNode = null;
        this.parentElement = null;
      },
      focus() { document.activeElement = this; },
      blur() {},
      click() {
        const ev = { currentTarget: this, target: this, preventDefaultCalled: false, preventDefault() { this.preventDefaultCalled = true; } };
        if (typeof this.onclick === "function") this.onclick(ev);
        for (const fn of this.listeners.click || []) fn(ev);
        return ev;
      },
      scrollIntoView() {},
      setAttribute(k, v) { this[k] = v; },
      getAttribute(k) { return this[k] ?? null; },
      removeAttribute(k) { delete this[k]; },
      closest() { return null; },
      querySelector(sel) {
        const all = el.querySelectorAll(sel);
        return all[0] || null;
      },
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
      getElementsByTagName(tagName) { return el.querySelectorAll(tagName); },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); if (html === "") { el.children = []; el.options = []; } },
      get innerText() { return text; },
      set innerText(v) { text = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };
    return el;
  };

  function matchesSel(node, sel) {
    if (!node || typeof node !== "object") return false;
    if (sel.startsWith(".")) {
      const cls = sel.slice(1).split(".")[0];
      return String(node.className || "").split(/\s+/).includes(cls);
    }
    if (sel.startsWith("#")) {
      return node.id === sel.slice(1);
    }
    return node.tagName === sel.toUpperCase();
  }

  const DYNAMIC_IDS = new Set([
    "forward-overlay",
    "forward-name",
    "forward-thread",
    "forward-error",
    "chat-reply-bar",
  ]);
  const findById = (node, id) => {
    if (!node || typeof node !== "object") return null;
    if (node.id === id) return node;
    for (const c of node.children || []) {
      const hit = findById(c, id);
      if (hit) return hit;
    }
    return null;
  };
  const getEl = (id) => {
    const key = String(id);
    if (elements.has(key)) return elements.get(key);
    const inDom = findById(body, key);
    if (inDom) return inDom;
    if (DYNAMIC_IDS.has(key)) return null;
    const el = makeEl(key);
    elements.set(key, el);
    return el;
  };

  const body = makeEl("body", "body");
  const document = {
    getElementById: (id) => getEl(String(id)),
    querySelector: (sel) => {
      if (sel && sel.startsWith("#")) return getEl(sel.slice(1).split(/\s/)[0]);
      return body.querySelector(sel || "");
    },
    querySelectorAll: (sel) => body.querySelectorAll(sel || ""),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(t, fn) { (docListeners[t] = docListeners[t] || []).push(fn); },
    removeEventListener(t, fn) { docListeners[t] = (docListeners[t] || []).filter((f) => f !== fn); },
    dispatchDocEvent(t, ev) { for (const fn of [...(docListeners[t] || [])]) fn(ev); },
    docListeners,
    body,
    documentElement: makeEl("html", "html"),
    activeElement: null,
    title: "",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document };
}

function loadLegacyApp(opts = {}) {
  const src = fs.readFileSync(path.join(ROOT, "static/app.js"), "utf8");
  const { elements, getEl, document } = createMockDom();
  const storage = new Map();
  const audioCtxInstances = [];
  const trackStops = [];
  const createdUrls = [];
  const revokedUrls = [];
  const timers = [];
  const clearedTimers = [];
  const intervals = [];
  const clearedIntervals = [];
  const gumCalls = [];
  let timerSeq = 1;
  let urlSeq = 1;
  const winListeners = {};
  const confirmCalls = [];
  const promptCalls = [];

  class FakeAudioContext {
    constructor() {
      this.sampleRate = 16000;
      this.state = "running";
      this.destination = {};
      this.closed = false;
      this.processor = null;
      audioCtxInstances.push(this);
      if (opts.throwOnAudioContext) throw new Error("AudioContext failed");
    }
    async resume() { this.state = "running"; }
    async close() { this.closed = true; this.state = "closed"; }
    createMediaStreamSource() { return { connect() {}, disconnect() {} }; }
    createScriptProcessor() {
      this.processor = { onaudioprocess: null, connect() {}, disconnect() {} };
      return this.processor;
    }
  }

  class FakeImage {
    constructor() {
      this._src = "";
      this.naturalWidth = 100;
      this.naturalHeight = 80;
    }
    set src(v) {
      this._src = v;
      if (opts.autoImageLoad !== false) {
        Promise.resolve().then(() => { if (typeof this.onload === "function") this.onload(); });
      }
    }
    get src() { return this._src; }
  }

  class FakeMediaRecorder {
    constructor(stream, options) {
      if (opts.throwOnMediaRecorder) throw new Error("MediaRecorder init failed");
      this.stream = stream;
      this.mimeType = (options && options.mimeType) || opts.recorderMimeType || "";
      this.state = "inactive";
    }
    start() { this.state = "recording"; }
    stop() {
      this.state = "inactive";
      if (typeof this.ondataavailable === "function" && opts.recChunk !== false) {
        this.ondataavailable({ data: { size: 128, type: opts.chunkType || "audio/mp4" } });
      }
      if (typeof this.onstop === "function") this.onstop();
    }
  }
  FakeMediaRecorder.isTypeSupported = (m) => {
    if (opts.supportedMimes) return opts.supportedMimes.includes(m);
    return m === "audio/webm";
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
    AbortController,
    Image: FakeImage,
    setTimeout: (fn, ms) => {
      const id = timerSeq++;
      timers.push({ id, fn, ms, cleared: false });
      return id;
    },
    clearTimeout: (id) => {
      clearedTimers.push(id);
      const t = timers.find((x) => x.id === id);
      if (t) t.cleared = true;
    },
    setInterval: (fn, ms) => {
      const id = timerSeq++;
      intervals.push({ id, fn, ms, cleared: false });
      return id;
    },
    clearInterval: (id) => {
      clearedIntervals.push(id);
      const t = intervals.find((x) => x.id === id);
      if (t) t.cleared = true;
    },
    innerWidth: 1280,
    innerHeight: 800,
    addEventListener(t, fn) { (winListeners[t] = winListeners[t] || []).push(fn); },
    removeEventListener(t, fn) { winListeners[t] = (winListeners[t] || []).filter((f) => f !== fn); },
    document,
    navigator: {
      mediaDevices: {
        getUserMedia: async (c) => {
          gumCalls.push(c || true);
          return {
            getTracks: () => [{ stop: () => { trackStops.push(true); } }],
          };
        },
      },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
    history: { replaceState() {}, pushState() {} },
    AudioContext: FakeAudioContext,
    webkitAudioContext: FakeAudioContext,
    MediaRecorder: opts.noMediaRecorder ? undefined : FakeMediaRecorder,
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8080"); }, {
      createObjectURL: () => {
        const u = "blob:mock-" + (urlSeq++);
        createdUrls.push(u);
        return u;
      },
      revokeObjectURL: (u) => { revokedUrls.push(u); },
    }),
    Blob: class { constructor(parts, o) { this.parts = parts; this.type = o?.type || ""; this.size = 128; } },
    File: class { constructor(parts, name, o) { this.parts = parts; this.name = name; this.type = o?.type || ""; this.size = 128; } },
    FormData: class { constructor() { this.items = []; } append(k, v) { this.items.push([k, v]); } },
    confirm: (m) => { confirmCalls.push(m); return opts.confirmResult ?? true; },
    prompt: (m, d) => { promptCalls.push([m, d]); return opts.promptResult ?? ""; },
    alert: () => {},
    isSecureContext: opts.isSecureContext !== undefined ? opts.isSecureContext : true,
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: opts.fetch || (async () => ({ ok: true, status: 200, json: async () => ({}), text: async () => "{}" })),
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);

  const wrapped = `${src}
;globalThis.__AUDIT__ = {
  getDesktopPlatform: () => typeof desktopPlatform !== "undefined" ? desktopPlatform : undefined,
  setDesktopPlatform: (p) => { if (typeof desktopPlatform !== "undefined") desktopPlatform = p; },
  uiConfirm: typeof uiConfirm === "function" ? uiConfirm : null,
  uiPrompt: typeof uiPrompt === "function" ? uiPrompt : null,
  show: typeof show === "function" ? show : null,
  apiForm: typeof apiForm === "function" ? apiForm : null,
  loadMain: typeof loadMain === "function" ? loadMain : null,
  loadCalls: typeof loadCalls === "function" ? loadCalls : null,
  startCall: typeof startCall === "function" ? startCall : null,
  endCall: typeof endCall === "function" ? endCall : null,
  stopCallMedia: typeof stopCallMedia === "function" ? stopCallMedia : null,
  startBrowserMic: typeof startBrowserMic === "function" ? startBrowserMic : null,
  stopBrowserMic: typeof stopBrowserMic === "function" ? stopBrowserMic : null,
  openThread: typeof openThread === "function" ? openThread : null,
  loadThreadHistory: typeof loadThreadHistory === "function" ? loadThreadHistory : null,
  pollChatOnce: typeof pollChatOnce === "function" ? pollChatOnce : null,
  refreshThreadFiles: typeof refreshThreadFiles === "function" ? refreshThreadFiles : null,
  renderMessages: typeof renderMessages === "function" ? renderMessages : null,
  chatRenderedMessages: typeof chatRenderedMessages === "function" ? chatRenderedMessages : null,
  sendChatText: typeof sendChatText === "function" ? sendChatText : null,
  sendReply: typeof sendReply === "function" ? sendReply : null,
  setReplyTo: typeof setReplyTo === "function" ? setReplyTo : null,
  sendChatFile: typeof sendChatFile === "function" ? sendChatFile : null,
  sendChatFiles: typeof sendChatFiles === "function" ? sendChatFiles : null,
  toggleRecord: typeof toggleRecord === "function" ? toggleRecord : null,
  undoMessage: typeof undoMessage === "function" ? undoMessage : null,
  runSvc: typeof runSvc === "function" ? runSvc : null,
  svcSpecialForm: typeof svcSpecialForm === "function" ? svcSpecialForm : null,
  removeNonVoters: typeof removeNonVoters === "function" ? removeNonVoters : null,
  openForwardDialog: typeof openForwardDialog === "function" ? openForwardDialog : null,
  resumeRefresh: typeof resumeRefresh === "function" ? resumeRefresh : null,
  startQr: typeof startQr === "function" ? startQr : null,
  setPollsState: (s) => { pollsState = s; },
  getCallsData: () => callsData,
  setCallsData: (d) => { callsData = d; },
  getCurrentCall: () => currentCall,
  setCurrentCall: (c) => { currentCall = c; },
  getDetailCall: () => detailCall,
  setDetailCall: (c) => { detailCall = c; },
  getCurrentThread: () => currentThread,
  setCurrentThread: (t) => { currentThread = t; },
  getThreadFiles: () => _threadFiles,
  setThreadFiles: (f) => { _threadFiles = f; },
  getInboxTimer: () => inboxTimer,
  setInboxTimer: (t) => { inboxTimer = t; },
  getPollTimer: () => pollTimer,
  setPollTimer: (t) => { pollTimer = t; },
  getCallsTimer: () => callsTimer,
  setCallsTimer: (t) => { callsTimer = t; },
};`;

  vm.runInContext(fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8"), sandbox);
  vm.runInContext(wrapped, sandbox);

  // Enhance call-audio element with pause/load spies to detect media stop calls
  const callAudio = getEl("call-audio");
  callAudio.paused = false;
  callAudio.loaded = false;
  callAudio.pause = () => { callAudio.paused = true; };
  callAudio.load = () => { callAudio.loaded = true; };

  return {
    sandbox,
    api: sandbox.__AUDIT__,
    elements,
    getEl,
    document,
    audioCtxInstances,
    trackStops,
    createdUrls,
    revokedUrls,
    timers,
    clearedTimers,
    intervals,
    clearedIntervals,
    gumCalls,
    confirmCalls,
    promptCalls,
  };
}

function flushMicrotasks(n = 10) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

describe("Classic WebUI audit fixes", () => {
  it("CSS & HTML fixes: [hidden], devices-form password, and table-scroll wrapper", () => {
    const css = fs.readFileSync(path.join(ROOT, "static/style.css"), "utf8");
    const html = fs.readFileSync(path.join(ROOT, "static/app.html"), "utf8");

    assert.match(css, /\[hidden\]\s*\{\s*display:\s*none\s*!important;\s*\}/);
    assert.match(css, /\.devices-form input\[type=text\],\s*\.devices-form input\[type=password\],\s*\.devices-form select/);
    assert.match(html, /<div class="table-scroll">\s*<table class="call-table">[\s\S]*<\/table>\s*<\/div>/);
  });

  it("(a) macOS WKWebView modal fallback for confirm/prompt without window.confirm/prompt", async () => {
    const { api, document, confirmCalls, promptCalls } = loadLegacyApp({
      fetch: async (url) => {
        if (String(url) === "/api/app/status") return { ok: true, status: 200, json: async () => ({ desktop: "macos" }) };
        if (String(url) === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true }) };
        return { ok: true, status: 200, json: async () => ({ calls: [], friends: { rows: [] }, groups: { rows: [] } }) };
      },
    });
    assert.equal(typeof api.uiConfirm, "function", "uiConfirm must exist");
    assert.equal(typeof api.uiPrompt, "function", "uiPrompt must exist");

    await api.loadMain();
    assert.equal(api.getDesktopPlatform(), "macos");

    // Non-blocking uiConfirm OK via Enter / button
    const pConfirm = api.uiConfirm("Xác nhận xoá?");
    await flushMicrotasks();
    const overlay = document.body.querySelector(".modal-overlay");
    assert.ok(overlay, "expected .modal-overlay on macos");
    assert.equal(confirmCalls.length, 0, "must not call window.confirm on macos");
    assert.ok((document.docListeners.keydown || []).length > 0, "expected keydown listener");

    // Escape cancels
    document.dispatchDocEvent("keydown", { key: "Escape", preventDefault() {} });
    assert.equal(await pConfirm, false);
    assert.equal((document.docListeners.keydown || []).length, 0, "keydown listener must be cleaned up");

    // uiPrompt accepts input and Enter submits
    const pPrompt = api.uiPrompt("Nhập số", "42");
    await flushMicrotasks();
    const ov2 = document.body.querySelector(".modal-overlay");
    assert.ok(ov2, "expected .modal-overlay for uiPrompt on macos");
    assert.equal(promptCalls.length, 0, "must not call window.prompt on macos");
    const inp = ov2.querySelector("input");
    assert.ok(inp, "expected input inside prompt modal");
    assert.equal(inp.value, "42");
    inp.value = "7";
    document.dispatchDocEvent("keydown", { key: "Enter", target: inp, preventDefault() {} });
    assert.equal(await pPrompt, "7");
    assert.equal((document.docListeners.keydown || []).length, 0, "keydown listener must be cleaned up after prompt");

    // Verify undoMessage uses uiConfirm (does not call window.confirm on macos)
    api.setCurrentThread({ id: "t1", type: "user" });
    const undoP = api.undoMessage({ id: "m1", raw: { msgId: "1", cliMsgId: "2" } });
    await flushMicrotasks();
    const ovUndo = document.body.querySelector(".modal-overlay");
    assert.ok(ovUndo, "undoMessage must open modal on macos");
    assert.equal(confirmCalls.length, 0);
    document.dispatchDocEvent("keydown", { key: "Escape", preventDefault() {} });
    await undoP;
  });

  it("(b) thread-switch async race: stale history/files/updates abort and pollChatOnce re-dedups", async () => {
    let resolveHistoryA;
    const historyAPromise = new Promise((r) => { resolveHistoryA = r; });
    let resolveFilesPoll;
    const filesPollPromise = new Promise((r) => { resolveFilesPoll = r; });
    let mode = "history";

    const { api, getEl } = loadLegacyApp({
      fetch: async (url) => {
        const u = String(url);
        if (u === "/api/status") return { ok: true, status: 200, json: async () => ({ sync: "running" }) };
        if (u.startsWith("/api/thread/A/history")) return historyAPromise;
        if (u.startsWith("/api/thread/B/history")) {
          return { ok: true, status: 200, json: async () => ({ messages: [{ id: "b1", text: "Hello B", time: 20 }] }) };
        }
        if (u.startsWith("/api/file/list")) {
          if (mode === "poll") return filesPollPromise;
          if (u.includes("thread_id=A")) return { ok: true, status: 200, json: async () => ({ files: [{ msg_id: "fa", status: "downloaded" }] }) };
          return { ok: true, status: 200, json: async () => ({ files: [] }) };
        }
        if (u.startsWith("/api/thread/B/updates")) {
          return { ok: true, status: 200, json: async () => ({ messages: [{ id: "b2", text: "Incoming B2", time: 25 }] }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    api.openThread({ id: "A", type: "user", name: "User A" });
    await flushMicrotasks(25);
    // Switch to B before A finishes
    api.openThread({ id: "B", type: "user", name: "User B" });
    await flushMicrotasks(25);
    assert.deepEqual(api.chatRenderedMessages().map((m) => m.id), ["b1"]);

    // Now resolve A's stale history -> must be ignored!
    resolveHistoryA({ ok: true, status: 200, json: async () => ({ messages: [{ id: "a1", text: "Stale A", time: 10 }] }) });
    await flushMicrotasks(25);
    assert.deepEqual(api.chatRenderedMessages().map((m) => m.id), ["b1"], "stale A history must not overwrite B");
    assert.equal(getEl("chat-name").textContent, "User B");

    // pollChatOnce re-dedups after refreshThreadFiles
    mode = "poll";
    const pollP = api.pollChatOnce();
    await flushMicrotasks();
    // While refreshThreadFiles is pending, local echo adds b2
    api.renderMessages([...api.chatRenderedMessages(), { id: "b2", text: "Echo B2", time: 25 }]);
    resolveFilesPoll({ ok: true, status: 200, json: async () => ({ files: [] }) });
    await pollP;
    assert.deepEqual(api.chatRenderedMessages().map((m) => m.id), ["b1", "b2"], "pollChatOnce must re-dedup after refreshThreadFiles");
  });

  it("(c) thread switch during sendChatFiles & toggleRecord keeps original target and keeps attach disabled", async () => {
    const fetchLog = [];
    const deferredSend = [];
    const { api, getEl } = loadLegacyApp({
      fetch: async (url, init) => {
        const u = String(url);
        if (u.includes("/sendfile") || u.includes("/sendvoice")) {
          fetchLog.push({ url: u, form: init && init.body });
          return new Promise((res) => deferredSend.push(res));
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    api.setCurrentThread({ id: "A", type: "group", name: "Group A" });
    const f1 = { name: "one.txt", size: 10, type: "text/plain" };
    const f2 = { name: "two.txt", size: 10, type: "text/plain" };
    const sendP = api.sendChatFiles([f1, f2]);
    await flushMicrotasks();

    assert.equal(getEl("btn-chat-attach").disabled, true);
    // User switches thread to B while f1 is uploading
    api.setCurrentThread({ id: "B", type: "user", name: "User B" });
    getEl("chat-notice").hidden = true;
    getEl("chat-notice").textContent = "";

    deferredSend[0]({ ok: true, status: 200, json: async () => ({ message: { id: "m1", text: "f1" } }) });
    await flushMicrotasks();
    // Must stay disabled while f2 uploads, and f2 must still go to A!
    assert.equal(getEl("btn-chat-attach").disabled, true, "attach button must stay disabled across entire loop");
    assert.equal(fetchLog.length, 2);
    assert.ok(fetchLog[0].url.includes("/api/thread/A/sendfile"));
    assert.ok(fetchLog[1].url.includes("/api/thread/A/sendfile"));

    deferredSend[1]({ ok: true, status: 200, json: async () => ({ message: { id: "m2", text: "f2" } }) });
    await sendP;
    assert.equal(getEl("btn-chat-attach").disabled, false);
    assert.equal(getEl("chat-notice").hidden, true, "must not mutate thread B's notice");

    // toggleRecord thread switch
    api.setCurrentThread({ id: "A", type: "group", name: "Group A" });
    await api.toggleRecord(); // start
    api.setCurrentThread({ id: "B", type: "user", name: "User B" });
    await api.toggleRecord(); // stop -> triggers sendvoice
    await flushMicrotasks();
    assert.ok(fetchLog[2].url.includes("/api/thread/A/sendvoice"), `expected sendvoice to A, got ${fetchLog[2].url}`);
  });

  it("(d) loadCalls() & startCall() races and error visibility", async () => {
    let callsPayload = { bad: true };
    let resolveReq;
    const reqPromise = new Promise((r) => { resolveReq = r; });
    const endedCalls = [];

    const { api, getEl } = loadLegacyApp({
      fetch: async (url, init) => {
        const u = String(url);
        if (u === "/api/calls") return { ok: true, status: 200, json: async () => callsPayload };
        if (u === "/api/call/request") return reqPromise;
        if (u === "/api/call/end") {
          endedCalls.push(JSON.parse(init.body));
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    api.setCallsData({ calls: [{ call_id: "1", thread_id: "10", type: "user", status: "ended", started_at: 1 }], active: null });
    await api.loadCalls();
    assert.equal(api.getCallsData().calls.length, 1, "malformed /api/calls must not overwrite callsData");

    // In-flight startCall must NOT be killed by concurrent loadCalls()
    let resolveReq2;
    const reqPromise2 = new Promise((r) => { resolveReq2 = r; });
    const ended2 = [];
    const { api: apiInFlight, getEl: getElInFlight } = loadLegacyApp({
      fetch: async (url, init) => {
        const u = String(url);
        if (u === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
        if (u === "/api/call/request") return reqPromise2;
        if (u === "/api/call/end") { ended2.push(JSON.parse(init.body)); return { ok: true, status: 200, json: async () => ({ ok: true }) }; }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    await flushMicrotasks(30);
    const startInFlightP = apiInFlight.startCall({ id: "444", type: "user", name: "Carol" });
    await flushMicrotasks();
    await apiInFlight.loadCalls();
    assert.ok(apiInFlight.getCurrentCall(), "concurrent loadCalls during /api/call/request must not clear currentCall");
    assert.equal(getElInFlight("view-call").style.display, "");
    resolveReq2({ ok: true, status: 200, json: async () => ({ call_id: 555, request_sent: true }) });
    await startInFlightP;
    assert.equal(ended2.length, 0, "must not send /api/call/end when user did not cancel");

    // startCall race with endCall before request resolves
    const startP = api.startCall({ id: "222", type: "user", name: "Bob" });
    await flushMicrotasks();
    await api.endCall(); // user cancels while request is in flight -> sets currentCall = null
    resolveReq({ ok: true, status: 200, json: async () => ({ call_id: 999, request_sent: true }) });
    await startP;
    await flushMicrotasks();
    assert.equal(api.getCurrentCall(), null, "startCall must not resurrect cancelled currentCall");
    assert.ok(endedCalls.some((e) => e.call_id === 999), "startCall must send /api/call/end for orphaned r.call_id");

    // startCall error keeps view-call open and #call-state error visible
    callsPayload = { calls: [], active: null };
    const { api: api2, getEl: getEl2 } = loadLegacyApp({
      fetch: async (url) => {
        if (String(url) === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true }) };
        if (String(url) === "/api/call/request") return { ok: true, status: 200, json: async () => ({ error: "relays_failed" }) };
        if (String(url) === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
        return { ok: true, status: 200, json: async () => ({ calls: [], friends: { rows: [] }, groups: { rows: [] } }) };
      },
    });
    await flushMicrotasks(50);
    await api2.startCall({ id: "333", type: "user", name: "Alice" });
    assert.equal(getEl2("view-call").style.display, "", "view-call must remain visible on startCall error");
    assert.ok(getEl2("call-state").textContent.includes("Chưa thực hiện được thao tác"), "call-state must keep error message");
  });

  it("(e) browser mic / audio leaks, MediaRecorder fallback, stopCallMedia, and POST cap", async () => {
    // 1. AudioContext throw stops stream tracks
    const { api: apiErr, trackStops: stopsErr } = loadLegacyApp({ throwOnAudioContext: true });
    apiErr.setCurrentCall({ callId: "c1", started_at: 100 });
    await apiErr.startBrowserMic();
    assert.equal(stopsErr.length, 1, "startBrowserMic catch must stop acquired stream tracks");

    // 2. Missing MediaRecorder handled cleanly without calling getUserMedia
    const { api: apiNoRec, getEl: getElNoRec, gumCalls: gumNoRec } = loadLegacyApp({ noMediaRecorder: true });
    apiNoRec.setCurrentThread({ id: "t1", type: "user" });
    await apiNoRec.toggleRecord();
    assert.ok(getElNoRec("chat-rec-state").textContent.length > 0);
    assert.equal(gumNoRec.length, 0);

    // 3. WebKit audio/mp4 fallback
    const postedVoices = [];
    const { api: apiMp4 } = loadLegacyApp({
      supportedMimes: ["audio/mp4"],
      recorderMimeType: "",
      chunkType: "audio/mp4",
      fetch: async (url, init) => {
        if (String(url).includes("/sendvoice")) postedVoices.push(init.body);
        return { ok: true, status: 200, json: async () => ({ message: { id: "v1" } }) };
      },
    });
    apiMp4.setCurrentThread({ id: "t1", type: "user" });
    await apiMp4.toggleRecord();
    await apiMp4.toggleRecord();
    await flushMicrotasks();
    assert.equal(postedVoices.length, 1);
    const fileItem = postedVoices[0].items.find(([k]) => k === "file")[1];
    assert.equal(fileItem.name, "voice.mp4", "WebKit audio/mp4 fallback must produce voice.mp4");

    // 4. stopCallMedia on endCall and remote hangup + POST cap < 2
    const pendingAudioPosts = [];
    const { api: apiMic, getEl: getElMic, audioCtxInstances } = loadLegacyApp({
      fetch: async (url) => {
        if (String(url).startsWith("/api/call/audio/in/")) {
          return new Promise((res) => pendingAudioPosts.push(res));
        }
        if (String(url) === "/api/calls") return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
        return { ok: true, status: 200, json: async () => ({ ok: true }) };
      },
    });
    apiMic.setCurrentCall({ callId: "a/b", started_at: 100 });
    await apiMic.startBrowserMic();
    const ctx = audioCtxInstances[0];
    const samples = new Float32Array(8000); // 5 chunks of 1600
    ctx.processor.onaudioprocess({ inputBuffer: { getChannelData: () => samples } });
    assert.equal(pendingAudioPosts.length, 2, "must cap in-flight audio POSTs at < 2");

    const audioEl = getElMic("call-audio");
    audioEl.src = "/api/call/audio/out/tok";
    audioEl.dataset.src = "/api/call/audio/out/tok";
    await apiMic.loadCalls(); // remote hangup: gone === true
    assert.equal(audioEl.paused, true, "stopCallMedia must pause call-audio");
    assert.ok(!audioEl.src, "stopCallMedia must remove call-audio src");
    assert.equal(audioEl.dataset.src, undefined, "stopCallMedia must clear dataset.src");
    assert.equal(audioEl.loaded, true, "stopCallMedia must call load()");
  });

  it("(f) URL.createObjectURL revoked for probe and on thread switch / history reload", async () => {
    const { api, createdUrls, revokedUrls } = loadLegacyApp({
      fetch: async (url) => {
        if (String(url).includes("/sendfile")) {
          return { ok: true, status: 200, json: async () => ({ message: { id: "p1", kind: "photo" } }) };
        }
        return { ok: true, status: 200, json: async () => ({ messages: [], files: [], sync: "running" }) };
      },
    });
    api.setCurrentThread({ id: "t1", type: "user" });
    await api.sendChatFile({ name: "pic.png", size: 100, type: "image/png" });
    assert.equal(createdUrls.length, 2, "probeUrl + localUrl created");
    assert.equal(revokedUrls.length, 1, "probeUrl must be revoked immediately in finish()");

    api.openThread({ id: "t2", type: "user", name: "T2" });
    assert.equal(revokedUrls.length, 2, "localUrl must be revoked in openThread()");
  });

  it("(g) file download link uses fetch + blob download and shows 404 errors in #chat-notice", async () => {
    let dlResp = { ok: false, status: 404, json: async () => ({ error: "file_khong_ton_tai" }) };
    const { api, getEl, createdUrls, timers } = loadLegacyApp({
      fetch: async () => dlResp,
    });
    api.setCurrentThread({ id: "t1", type: "user" });
    api.setThreadFiles({ f1: { msg_id: "f1", status: "downloaded" } });
    api.renderMessages([{ id: "f1", kind: "file", file_name: "doc.pdf", direction: "in" }]);

    const a = getEl("chat-history").querySelector("a");
    assert.ok(a, "expected download <a>");
    const ev = a.click();
    assert.equal(ev.preventDefaultCalled, true, "click handler must call preventDefault()");
    await flushMicrotasks();
    assert.equal(getEl("chat-notice").hidden, false);
    assert.ok(getEl("chat-notice").textContent.includes("file_khong_ton_tai"));

    // Success case: blob download + 10s revoke timer
    dlResp = { ok: true, status: 200, blob: async () => ({ size: 10 }) };
    a.click();
    await flushMicrotasks();
    assert.equal(createdUrls.length, 1);
    assert.ok(timers.some((t) => t.ms === 10000), "expected 10s revokeObjectURL timeout");
  });

  it("(h) loadMain() catches /api/contacts errors and staleRefreshTimer does not hijack active view", async () => {
    let failContacts = true;
    const { api, getEl, timers } = loadLegacyApp({
      fetch: async (url) => {
        const u = String(url);
        if (u === "/api/status") return { ok: true, status: 200, json: async () => ({ login: true }) };
        if (u.startsWith("/api/contacts")) {
          if (failContacts) throw new Error("contacts_boom");
          return { ok: true, status: 200, json: async () => ({ stale: true, friends: { rows: [] }, groups: { rows: [] } }) };
        }
        return { ok: true, status: 200, json: async () => ({ calls: [] }) };
      },
    });
    await api.loadMain();
    assert.equal(getEl("view-main").style.display, "", "loadMain must still show view-main if /api/contacts rejects");
    assert.equal(getEl("contacts-error").hidden, false);

    failContacts = false;
    await api.loadMain();
    const staleTimer = timers.find((t) => t.ms === 3000);
    assert.ok(staleTimer, "expected 3000ms staleRefreshTimer");

    // User switches to view-chat before staleRefreshTimer fires
    api.show("view-chat");
    await staleTimer.fn();
    await flushMicrotasks();
    assert.equal(getEl("view-chat").style.display, "", "stale background refresh must not hijack view-chat");
    assert.equal(getEl("view-main").style.display, "none");
  });

  it("(i) Medium fixes: IME guard, sendChatText try/catch, timer cleanup, apiForm 401, member_count, forward btns", async () => {
    let failSend = true;
    let formResp = { ok: false, status: 401, text: async () => "{}" };
    const { api, getEl, sandbox, clearedIntervals } = loadLegacyApp({
      fetch: async (url) => {
        const u = String(url);
        if (u.includes("/send")) {
          if (failSend) throw new Error("net_fail");
        }
        if (u === "/api/upload") return formResp;
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    // 1. IME guard on chat-input onkeydown
    api.setCurrentThread({ id: "t1", type: "user" });
    getEl("chat-input").value = "xin chao";
    getEl("chat-input").onkeydown({ key: "Enter", isComposing: true });
    assert.equal(getEl("chat-input").value, "xin chao", "isComposing Enter must not send");
    getEl("chat-input").onkeydown({ key: "Enter", keyCode: 229 });
    assert.equal(getEl("chat-input").value, "xin chao", "keyCode 229 Enter must not send");

    // 2. sendChatText catch restores input only if still on target
    await api.sendChatText();
    assert.equal(getEl("chat-input").value, "xin chao", "input must be restored on sendChatText network error");
    assert.equal(getEl("chat-notice").hidden, false);

    // 3. openThread prefers member_count
    api.openThread({ id: "g1", type: "group", name: "Group 1", member_count: 42, members: [] });
    assert.ok(getEl("chat-members").textContent.includes("42 thành viên"));

    // 4. openForwardDialog button classes and types
    api.openForwardDialog({ id: "m1", file_name: "a.txt" });
    const fwdBtns = getEl("forward-overlay").querySelectorAll("button");
    assert.equal(fwdBtns.length, 2);
    assert.equal(fwdBtns[0].type, "button");
    assert.equal(fwdBtns[0].className, "btn btn-primary");
    assert.equal(fwdBtns[1].type, "button");
    assert.equal(fwdBtns[1].className, "btn btn-secondary");

    // 5. apiForm 401 redirect and non-JSON handling
    await assert.rejects(() => api.apiForm("/api/upload", {}), /chua_dang_nhap_app/);
    assert.ok(sandbox.location.href.endsWith("/login"));
    formResp = { ok: false, status: 502, text: async () => "<html>Bad Gateway</html>" };
    await assert.rejects(() => api.apiForm("/api/upload", {}), /HTTP 502/);
    formResp = { ok: false, status: 502, text: async () => "" };
    await assert.rejects(() => api.apiForm("/api/upload", {}), /HTTP 502/);

    // 6. Leaving view-login stops pollTimer; resumeRefresh skips on view-login/view-loading
    api.show("view-login");
    api.setPollTimer(999);
    api.setInboxTimer(888);
    let inboxFetched = 0;
    sandbox._fetch = async (url) => {
      if (String(url) === "/api/inbox/summary") inboxFetched++;
      return { ok: true, status: 200, json: async () => ({}) };
    };
    api.resumeRefresh();
    assert.equal(inboxFetched, 0, "resumeRefresh must skip on view-login");
    api.show("view-loading");
    api.resumeRefresh();
    assert.equal(inboxFetched, 0, "resumeRefresh must skip on view-loading");
    api.show("view-main");
    assert.ok(clearedIntervals.includes(999), "leaving view-login must stop pollTimer");
    api.show("view-login");
    assert.ok(clearedIntervals.includes(888), "session loss / view-login must stop inboxTimer");
  });

  it("(j) sendChatText handles partial response: renders sent parts, restores only remaining, retries without resending delivered prefix", async () => {
    // Case 1: send -> partial -> retry via #btn-chat-send
    const sendCalls = [];
    const { api, getEl, sandbox } = loadLegacyApp({
      fetch: async (url, init) => {
        const u = String(url);
        if (u === "/api/thread/t1/send") {
          const payload = JSON.parse(init.body);
          sendCalls.push({ url: u, body: payload });
          if (sendCalls.length === 1) {
            return {
              ok: false,
              status: 502,
              json: async () => ({
                error: "upstream_timeout",
                partial: true,
                sent: [{
                  id: "m-p1",
                  client_id: "c1",
                  sender_id: "me",
                  direction: "out",
                  kind: "text",
                  text: "a".repeat(3000),
                  time: 1700000001,
                }],
                sent_parts: 1,
                parts: 2,
                remaining: "b".repeat(1000),
              }),
            };
          }
          return {
            ok: true,
            status: 200,
            json: async () => ({
              message: {
                id: "m-p2",
                client_id: "c2",
                sender_id: "me",
                direction: "out",
                kind: "text",
                text: "b".repeat(1000),
                time: 1700000002,
              },
            }),
          };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    api.setCurrentThread({ id: "t1", type: "user", name: "Peer" });
    getEl("chat-empty").hidden = false;
    getEl("chat-input").value = "a".repeat(3000) + "b".repeat(1000);

    getEl("btn-chat-send").click();
    await flushMicrotasks();

    assert.equal(sendCalls.length, 1);
    assert.equal(sendCalls[0].body.message.length, 4000);
    assert.equal(api.chatRenderedMessages().length, 1);
    assert.equal(api.chatRenderedMessages()[0].id, "m-p1");
    assert.equal(api.chatRenderedMessages()[0].text, "a".repeat(3000));
    assert.equal(getEl("chat-empty").hidden, true);
    assert.equal(getEl("chat-notice").hidden, false);
    assert.ok(getEl("chat-notice").textContent.includes("1/2"));
    assert.ok(getEl("chat-notice").textContent.includes("Hết thời gian chờ máy chủ Zalo"));
    assert.equal(getEl("chat-input").value, "b".repeat(1000));

    getEl("btn-chat-send").click();
    await flushMicrotasks();

    assert.equal(sendCalls.length, 2);
    assert.equal(sendCalls[1].body.message, "b".repeat(1000));
    assert.equal(sendCalls[1].body.message.length, 1000);
    assert.ok(!sendCalls[1].body.message.startsWith("a"));
    assert.deepEqual(Array.from(api.chatRenderedMessages(), (m) => m.id), ["m-p1", "m-p2"]);
    assert.equal(getEl("chat-input").value, "");
    assert.equal(getEl("chat-notice").hidden, true);

    // Case 2: partial with empty remaining: "" does NOT restore original text
    sandbox._fetch = async (url) => {
      if (String(url) === "/api/thread/t1/send") {
        return {
          ok: false,
          status: 502,
          json: async () => ({
            error: "upstream_timeout",
            partial: true,
            sent: [{
              id: "m-p3",
              client_id: "c3",
              sender_id: "me",
              direction: "out",
              kind: "text",
              text: "x".repeat(3000),
              time: 1700000003,
            }],
            sent_parts: 1,
            parts: 1,
            remaining: "",
          }),
        };
      }
      return { ok: true, status: 200, json: async () => ({}) };
    };
    getEl("chat-input").value = "x".repeat(3000);
    await api.sendChatText();
    assert.equal(getEl("chat-input").value, "");

    // Case 3: partial after switching thread while in flight (sameThread === false)
    let resolveDeferredSend;
    const deferredSendP = new Promise((r) => { resolveDeferredSend = r; });
    const case3 = loadLegacyApp({
      fetch: async (url) => {
        const u = String(url);
        if (u === "/api/thread/t1/send") return deferredSendP;
        if (u.startsWith("/api/thread/t1/history")) return { ok: true, status: 200, json: async () => ({ messages: [] }) };
        if (u.startsWith("/api/thread/t1/files")) return { ok: true, status: 200, json: async () => ({ files: [] }) };
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    case3.api.setCurrentThread({ id: "t1", type: "user", name: "Peer 1" });
    case3.getEl("chat-input").value = "a".repeat(3000) + "b".repeat(1000);
    const inFlightP = case3.api.sendChatText();
    await flushMicrotasks();

    // Switch to t2 while t1's send is in flight
    case3.api.setCurrentThread({ id: "t2", type: "user", name: "Peer 2" });
    case3.api.renderMessages([]);
    case3.getEl("chat-input").value = "draft-t2";
    case3.getEl("chat-notice").hidden = true;
    case3.getEl("chat-notice").textContent = "";

    resolveDeferredSend({
      ok: false,
      status: 502,
      json: async () => ({
        error: "upstream_timeout",
        partial: true,
        sent: [{
          id: "m-p1",
          client_id: "c1",
          sender_id: "me",
          direction: "out",
          kind: "text",
          text: "a".repeat(3000),
          time: 1700000001,
        }],
        sent_parts: 1,
        parts: 2,
        remaining: "b".repeat(1000),
      }),
    });
    await inFlightP;

    assert.equal(case3.getEl("chat-input").value, "draft-t2");
    assert.equal(case3.getEl("chat-notice").hidden, true);
    assert.ok(!case3.api.chatRenderedMessages().some((m) => m.id === "m-p1"));

    // Switch back to t1 and load history: _setSendError banner must appear
    case3.api.setCurrentThread({ id: "t1", type: "user", name: "Peer 1" });
    await case3.api.loadThreadHistory();
    assert.equal(case3.getEl("chat-notice").hidden, false);
    assert.ok(case3.getEl("chat-notice").textContent.includes("Hết thời gian chờ máy chủ Zalo"));

    // Case 4: non-partial error without partial: true restores full original text
    case3.sandbox._fetch = async (url) => {
      if (String(url) === "/api/thread/t1/send") {
        return { ok: false, status: 500, json: async () => ({ error: "send_failed" }) };
      }
      return { ok: true, status: 200, json: async () => ({}) };
    };
    case3.api.setCurrentThread({ id: "t1", type: "user", name: "Peer 1" });
    case3.getEl("chat-input").value = "hello world";
    await case3.api.sendChatText();
    assert.equal(case3.getEl("chat-input").value, "hello world");
    assert.equal(case3.getEl("chat-notice").hidden, false);
    assert.equal(case3.getEl("chat-notice").textContent, "Lỗi gửi tin: Chưa thực hiện được thao tác. Vui lòng thử lại.");
  });

  it("(k) svcSpecialForm send_message handles partial response: keeps only remaining, resets formatting/emoji on retry, avoids resending delivered prefix", async () => {
    const catalog = {
      ui: {
        emoji: { ok: "✅" },
        reactions: ["heart"],
        style: {
          size: ["off", "small", "big", "auto"],
          color: ["off", "auto", "red"],
          toggle: ["off", "on", "auto"],
          auto_color: ["red", "green"],
        },
      },
    };
    const sendCalls = [];
    let nextHandlers = [];
    const { api, getEl } = loadLegacyApp({
      fetch: async (url, opts) => {
        if (String(url) === "/api/thread/t1/send") {
          const body = opts && opts.body ? JSON.parse(opts.body) : {};
          sendCalls.push({ url: String(url), body });
          const fn = nextHandlers.shift();
          return fn ? fn(body) : { ok: true, status: 200, json: async () => ({ ok: true, data: { msgId: "m-default" } }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    getEl("svc-thread-id").value = "t1";
    getEl("svc-thread-type").value = "user";

    const built = api.svcSpecialForm({ status: "chat", addon: "send_message" }, catalog);
    assert.equal(built.ui, "form");
    const form = built.form;
    const fieldsByLabel = {};
    for (const lab of form.children) {
      if (lab.tagName === "LABEL" && lab.children.length >= 2) {
        fieldsByLabel[lab.children[0].textContent] = lab.children[1];
      }
    }
    const textarea = fieldsByLabel["Nội dung *"];
    const sendBtn = form.querySelector("button");
    assert.ok(textarea, "textarea must exist");
    assert.ok(sendBtn, "send button must exist");

    const resetLabels = [
      "Cỡ chữ",
      "Màu chữ",
      "In đậm",
      "In nghiêng",
      "Gạch chân",
      "Tiêu đề",
      "Màu cho chế độ auto",
      "Emoji (chèn đầu tin)",
      "Emoji Zalo (mã /-heart…)",
      "Tự thêm emoji",
      "Tự nhấn mạnh số (màu)",
    ];
    for (const lbl of ["Định dạng chữ", ...resetLabels]) {
      assert.ok(fieldsByLabel[lbl], "missing field: " + lbl);
    }

    // Sub-case 1: Codex 2 exact repro + rich formatting/emoji options
    const setAllFormatting = () => {
      fieldsByLabel["Định dạng chữ"].value = "markdown";
      fieldsByLabel["Cỡ chữ"].value = "big";
      fieldsByLabel["Màu chữ"].value = "red";
      fieldsByLabel["In đậm"].value = "on";
      fieldsByLabel["In nghiêng"].value = "on";
      fieldsByLabel["Gạch chân"].value = "on";
      fieldsByLabel["Tiêu đề"].value = "on";
      fieldsByLabel["Màu cho chế độ auto"].value = "green";
      fieldsByLabel["Emoji (chèn đầu tin)"].value = "ok";
      fieldsByLabel["Emoji Zalo (mã /-heart…)"].value = "heart";
      fieldsByLabel["Tự thêm emoji"].value = "true";
      fieldsByLabel["Tự nhấn mạnh số (màu)"].value = "red";
    };

    textarea.value = "a".repeat(3000) + "b".repeat(1000);
    setAllFormatting();
    nextHandlers.push(
      async () => ({
        ok: false,
        status: 502,
        json: async () => ({
          error: "upstream_timeout",
          partial: true,
          sent: [{ id: "m-s1", text: "a".repeat(3000) }],
          sent_parts: 1,
          parts: 2,
          remaining: "b".repeat(1000),
        }),
      }),
      async () => ({
        ok: true,
        status: 200,
        json: async () => ({
          ok: true,
          data: { msgId: "m-s2" },
          message: { id: "m-s2", text: "b".repeat(1000) },
        }),
      })
    );

    sendBtn.click();
    await flushMicrotasks();

    assert.equal(sendCalls.length, 1);
    assert.equal(sendCalls[0].body.message.length, 4000);
    assert.equal(sendCalls[0].body.format, "markdown");
    assert.deepEqual(sendCalls[0].body.style, {
      size: "big",
      color: "red",
      bold: "on",
      italic: "on",
      underline: "on",
      heading: "on",
      auto_color: "green",
    });
    assert.equal(sendCalls[0].body.emoji, "ok");
    assert.equal(sendCalls[0].body.zalo_emoji, "heart");
    assert.equal(sendCalls[0].body.auto_emoji, true);
    assert.equal(sendCalls[0].body.auto_emphasis, "red");

    assert.equal(textarea.value, "b".repeat(1000));
    assert.equal(textarea.value.length, 1000);
    assert.equal(fieldsByLabel["Định dạng chữ"].value, "plain");
    for (const lbl of resetLabels) {
      assert.equal(fieldsByLabel[lbl].value, "", "expected reset for " + lbl);
    }
    assert.ok(getEl("svc-result").className.includes("svc-err"));
    assert.ok(getEl("svc-result").textContent.includes("1/2"));
    assert.ok(getEl("svc-result").textContent.includes("Hết thời gian chờ máy chủ Zalo"));

    // Retry: click Gửi again -> must send only remaining 1000 chars without re-applying format/style/emoji
    sendBtn.click();
    await flushMicrotasks();

    assert.equal(sendCalls.length, 2);
    assert.equal(sendCalls[1].body.message, "b".repeat(1000));
    assert.equal(sendCalls[1].body.message.length, 1000);
    assert.ok(!sendCalls[1].body.message.startsWith("a"));
    assert.equal(sendCalls[1].body.format, "plain");
    assert.equal(sendCalls[1].body.style, undefined);
    assert.equal(sendCalls[1].body.emoji, undefined);
    assert.equal(sendCalls[1].body.zalo_emoji, undefined);
    assert.equal(sendCalls[1].body.auto_emoji, undefined);
    assert.equal(sendCalls[1].body.auto_emphasis, undefined);
    assert.equal(textarea.value, "");
    assert.ok(getEl("svc-result").className.includes("svc-ok"));
    assert.ok(getEl("svc-result").textContent.includes("Đã gửi"));

    // Sub-case 2: partial followed by non-partial failure on retry, then final retry success
    textarea.value = "head-part|tail-part";
    fieldsByLabel["Định dạng chữ"].value = "markdown";
    nextHandlers.push(
      async () => ({
        ok: false,
        status: 502,
        json: async () => ({
          error: "partial_err",
          partial: true,
          sent: [{ id: "m-s2a", text: "head-part|" }],
          sent_parts: 1,
          parts: 2,
          remaining: "tail-part",
        }),
      }),
      async () => ({
        ok: false,
        status: 502,
        json: async () => ({ error: "temp_down" }),
      }),
      async () => ({
        ok: true,
        status: 200,
        json: async () => ({ ok: true, data: { msgId: "m-s3" } }),
      })
    );

    sendBtn.click();
    await flushMicrotasks();
    assert.equal(textarea.value, "tail-part");

    sendBtn.click();
    await flushMicrotasks();
    assert.equal(sendCalls.length, 4);
    assert.equal(sendCalls[3].body.message, "tail-part");
    assert.equal(textarea.value, "tail-part");
    assert.ok(getEl("svc-result").className.includes("svc-err"));
    assert.ok(getEl("svc-result").textContent.includes("Chưa thực hiện được thao tác"));

    sendBtn.click();
    await flushMicrotasks();
    assert.equal(sendCalls.length, 5);
    assert.equal(sendCalls[4].body.message, "tail-part");
    assert.equal(sendCalls[4].body.format, "plain");
    assert.equal(sendCalls[4].body.style, undefined);
    assert.equal(sendCalls[4].body.emoji, undefined);
    assert.equal(textarea.value, "");

    // Sub-case 3: partial with empty remaining: ""
    textarea.value = "only-part";
    nextHandlers.push(async () => ({
      ok: false,
      status: 502,
      json: async () => ({
        error: "post_send_err",
        partial: true,
        sent: [{ id: "m-s4", text: "only-part" }],
        sent_parts: 1,
        parts: 1,
        remaining: "",
      }),
    }));
    sendBtn.click();
    await flushMicrotasks();
    assert.equal(sendCalls.length, 6);
    assert.equal(textarea.value, "");

    sendBtn.click();
    await flushMicrotasks();
    assert.equal(sendCalls.length, 6);
    assert.equal(getEl("svc-result").textContent, "Thiếu: Nội dung.");

    // Sub-case 4: normal non-partial error on initial send preserves textarea and formatting/emoji
    textarea.value = "hello *world*";
    fieldsByLabel["Định dạng chữ"].value = "markdown";
    fieldsByLabel["Emoji (chèn đầu tin)"].value = "ok";
    nextHandlers.push(async () => ({
      ok: false,
      status: 500,
      json: async () => ({ error: "send_failed" }),
    }));
    sendBtn.click();
    await flushMicrotasks();
    assert.equal(sendCalls.length, 7);
    assert.equal(textarea.value, "hello *world*");
    assert.equal(fieldsByLabel["Định dạng chữ"].value, "markdown");
    assert.equal(fieldsByLabel["Emoji (chèn đầu tin)"].value, "ok");
    assert.equal(getEl("svc-result").textContent, "Lỗi: Chưa thực hiện được thao tác. Vui lòng thử lại.");
  });
});
