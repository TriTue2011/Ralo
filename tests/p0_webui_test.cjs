const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");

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
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => this._set.add(x)); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); },
        toggle(x, f) { if (f === undefined) { if (this._set.has(x)) this._set.delete(x); else this._set.add(x); } else if (f) this._set.add(x); else this._set.delete(x); },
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

function applyB55Mutation(fileKey, src) {
  const mutation = process.env.ZALO_B55_JS_MUTATION || "";
  if (!mutation) return src;
  if (fileKey === "zalo/app.js" && mutation === "silent-insecure-mic") {
    const target = "const micInsecure = () => window.isSecureContext === false;";
    assert.ok(src.includes(target), "mutation silent-insecure-mic target missing in static/zalo/app.js");
    return src.replace(target, "const micInsecure = () => false;");
  }
  if (fileKey === "app.js" && mutation === "classic-undefined-frames") {
    const target = 'parts.push("Mic: "';
    assert.ok(src.includes(target), "mutation classic-undefined-frames target missing in static/app.js");
    return src.replace(target, 'parts.push("Mic: " + (mic ? (mic.alive ? "đang phát (" + mic.frames + " khung)" : "đã dừng") : "tắt")); // ');
  }
  return src;
}

function makeSandbox(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  const storage = new Map();
  const audioCtxInstances = [];
  const trackStops = [];
  const gumCalls = [];
  const fetchImpl = opts.fetch || (async () => ({ ok: true, status: 200, json: async () => ({}), text: async () => "{}" }));

  class FakeAudioContext {
    constructor() {
      this.sampleRate = 16000;
      this.state = opts.initialAudioState || "running";
      this.destination = {};
      this.closed = false;
      this.resumed = false;
      this.processor = null;
      audioCtxInstances.push(this);
    }
    async resume() {
      this.resumed = true;
      this.state = "running";
    }
    async close() {
      this.closed = true;
      this.state = "closed";
    }
    createMediaStreamSource() {
      return { connect() {}, disconnect() {} };
    }
    createScriptProcessor() {
      this.processor = { onaudioprocess: null, connect() {}, disconnect() {} };
      return this.processor;
    }
  }

  class FakeEventSource {
    constructor(url) {
      this.url = url;
      this.listeners = {};
      this.closed = false;
      eventSources.push(this);
    }
    addEventListener(name, fn) {
      (this.listeners[name] = this.listeners[name] || []).push(fn);
    }
    emit(name, data = "{}") {
      for (const fn of this.listeners[name] || []) fn({ data });
    }
    open() { if (this.onopen) this.onopen(); }
    close() { this.closed = true; }
  }
  const eventSources = [];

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
        getUserMedia: async (constraints) => {
          gumCalls.push(constraints || true);
          return {
            getTracks: () => [{ stop: () => { trackStops.push(true); } }],
          };
        },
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
    open: () => ({ closed: false, close() {}, focus() {}, document: createMockDom().document }),
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    ...(opts.isSecureContext !== undefined ? { isSecureContext: opts.isSecureContext } : {}),
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  return { sandbox, elements, getEl, audioCtxInstances, trackStops, eventSources, gumCalls };
}

function flushMicrotasks(n = 8) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function collectText(node) {
  if (!node) return "";
  if (typeof node === "string") return node;
  if (node.nodeType === 3) return node.textContent || "";
  return [node.textContent || "", ...(node.children || []).map(collectText)].filter(Boolean).join(" ");
}

function findButton(node, needle) {
  if (!node || typeof node !== "object") return null;
  if (node.tagName === "BUTTON" && collectText(node).includes(needle)) return node;
  for (const ch of node.children || []) {
    const found = findButton(ch, needle);
    if (found) return found;
  }
  return null;
}

function applyP03Mutation(fileKey, src) {
  const mutation = process.env.ZALO_P03_MUTATION || "";
  if (!mutation) return src;
  if (fileKey === "zalo/app.js" && mutation === "raw-id-fallback") {
    const target = "const placeholderName = (type, stranger) => (type === \"group\" ? \"Nhóm Zalo\" : stranger ? \"Người lạ\" : \"Người dùng Zalo\");";
    assert.ok(src.includes(target), "mutation raw-id-fallback target missing in static/zalo/app.js");
    return src.replace(target, "const placeholderName = (_type, _stranger, id) => id || \"Người dùng Zalo\";")
      .replace("return placeholderName(type, stranger);", "return placeholderName(type, stranger, id);");
  }
  if (fileKey === "zalo/app.js" && mutation === "drop-sse-names") {
    const target = "names: () => { loadConversations(); loadCalls(); },";
    assert.ok(src.includes(target), "mutation drop-sse-names target missing in static/zalo/app.js");
    return src.replace(target, "names: () => {},");
  }
  if (fileKey === "app.js" && mutation === "legacy-raw-peer") {
    const target = "function callPeerName(c) {";
    assert.ok(src.includes(target), "mutation legacy-raw-peer target missing in static/app.js");
    return src.replace(target, "function callPeerName(c) { if (c && (c.thread_id || c.id)) return String(c.thread_id || c.id);");
  }
  if (fileKey === "zalo/call.js" && mutation === "call-win-raw-id") {
    const target = "return placeholderName(a && a.type, Boolean(a && a.contact_status === \"stranger\"));";
    assert.ok(src.includes(target), "mutation call-win-raw-id target missing in static/zalo/call.js");
    return src.replace(target, "return tid || \"Người lạ\";");
  }
  return src;
}

function applyB25Mutation(fileKey, src) {
  const mutation = process.env.ZALO_B25_JS_MUTATION || "";
  if (!mutation) return src;
  if (fileKey === "zalo/app.js" && mutation === "auto-qr-on-kick") {
    const target = "if (!S.qrClient) { clearInterval(S.qrT); S.qrT = null; qrView(false); return; }";
    assert.ok(src.includes(target), "mutation auto-qr-on-kick target missing in static/zalo/app.js");
    return src.replace(target, "if (!S.qrClient) { S.qrClient = \"pc\"; }");
  }
  if (fileKey === "zalo/app.js" && mutation === "hide-kicked-banner") {
    const target = "function sessionEndText(st) {";
    assert.ok(src.includes(target), "mutation hide-kicked-banner target missing in static/zalo/app.js");
    return src.replace(target, "function sessionEndText(st) { return \"\";");
  }
  if (fileKey === "app.js" && mutation === "drop-auth-failed-note") {
    const target = "if (sync === \"auth_failed\") {";
    assert.ok(src.includes(target), "mutation drop-auth-failed-note target missing in static/app.js");
    return src.replace(target, "if (false && sync === \"auth_failed\") {");
  }
  return src;
}

function loadZaloApp(opts = {}) {
  const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
  const rawSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
  const src = applyB55Mutation("zalo/app.js", applyB25Mutation("zalo/app.js", applyP03Mutation("zalo/app.js", rawSrc)));
  const env = makeSandbox(opts);
  vm.runInContext(sseSrc, env.sandbox);
  let hook = null;
  env.sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(src, env.sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");
  return { ...env, src, hook };
}

function loadLegacyApp(opts = {}) {
  const rawSrc = fs.readFileSync(path.join(ROOT, "static/app.js"), "utf8");
  const src = applyB55Mutation("app.js", applyP03Mutation("app.js", rawSrc));
  const env = makeSandbox(opts);
  const wrapped = `${src}
;globalThis.__P0_LEGACY__ = {
  getContacts: () => contacts,
  setContacts: (c) => { contacts = c; },
  setCallsData: (d) => { callsData = d; },
  allRows,
  displayName: typeof displayName === "function" ? displayName : null,
  callPeerName: typeof callPeerName === "function" ? callPeerName : null,
  syncNoteText: typeof syncNoteText === "function" ? syncNoteText : null,
  loadMain: typeof loadMain === "function" ? loadMain : null,
  renderCalls: typeof renderCalls === "function" ? renderCalls : null,
  renderCallMedia: typeof renderCallMedia === "function" ? renderCallMedia : null,
  startBrowserMic: typeof startBrowserMic === "function" ? startBrowserMic : null,
  stopBrowserMic: typeof stopBrowserMic === "function" ? stopBrowserMic : null,
  setActiveCall: (a) => { currentCall = a ? { callId: String(a.call_id) } : null; callsData.active = a || null; },
};`;
  vm.runInContext(wrapped, env.sandbox);
  return { ...env, src, api: env.sandbox.__P0_LEGACY__ };
}

describe("P0-3 WebUI contact name resolution", () => {
  it("static/zalo/app.js resolves friend/group/profile names, uses neutral placeholders, and updates on SSE names", async () => {
    let strangerName = "";
    let callStrangerName = "Người lạ";
    const { src, hook, getEl, eventSources } = loadZaloApp({
      fetch: async (url) => {
        const u = String(url);
        if (u === "/api/conversations") {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              threads: [{
                thread_type: "user",
                thread_id: "99999",
                name: strangerName || "Người lạ",
                stranger: true,
                incoming_count: 1,
                count: 1,
                unread: 1,
                last_ts: 100,
                last_text: "Chao",
              }],
            }),
          };
        }
        if (u === "/api/calls") {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              calls: [{ call_id: "4", thread_id: "99999", peer: callStrangerName, type: "user", status: "incoming", direction: "in", started_at: 100, contact_status: "stranger" }],
              active: { call_id: "4", thread_id: "99999", peer: callStrangerName, type: "user", status: "incoming", direction: "in", started_at: 100, contact_status: "stranger" },
            }),
          };
        }
        if (u === "/api/svc/get_hidden_conversations") {
          return { ok: true, status: 200, json: async () => ({ ok: true, data: { threads: [] } }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    assert.equal(typeof hook.displayName, "function", "expected shared displayName helper in static/zalo/app.js");
    hook.S.friends = [{ id: "12345", type: "user", name: "Ban Mau A", avatar: "" }];
    hook.S.groups = [{ id: "g999", type: "group", name: "Nhom Du An", avatar: "" }];
    hook.S.contactsMeta = { friends: { rows: hook.S.friends }, groups: { rows: hook.S.groups } };

    hook.S.calls.active = { call_id: "1", thread_id: "12345", peer: "12345", type: "user", status: "incoming", direction: "in", started_at: 100 };
    hook.renderCallCard();
    assert.ok(collectText(getEl("callcard")).includes("Ban Mau A"));

    hook.S.calls.active = { call_id: "2", thread_id: "g999", peer: "g999", type: "group", status: "incoming", direction: "in", started_at: 100 };
    hook.renderCallCard();
    assert.ok(collectText(getEl("callcard")).includes("Nhom Du An"));

    // Chữ giữ chỗ không được chặn việc tra tên danh bạ khi danh bạ đã có
    hook.S.calls.active = { call_id: "2b", thread_id: "12345", peer: "Người lạ", type: "user", status: "incoming", direction: "in", started_at: 100 };
    assert.equal(hook.peerName(hook.S.calls.active), "Ban Mau A");

    hook.S.calls.active = { call_id: "3", thread_id: "12345", peer: "Biet Danh Rieng", type: "user", status: "incoming", direction: "in", started_at: 100 };
    hook.renderCallCard();
    assert.ok(collectText(getEl("callcard")).includes("Biet Danh Rieng"));

    // Người lạ chưa có tên -> dùng chữ giữ chỗ trung tính, TUYỆT ĐỐI không in mã 99999
    hook.S.calls.active = { call_id: "4", thread_id: "99999", peer: "99999", type: "user", status: "incoming", direction: "in", started_at: 100, contact_status: "stranger" };
    hook.S.calls.calls = [hook.S.calls.active];
    hook.renderCallCard();
    hook.renderCallsPage();
    assert.equal(hook.peerName(hook.S.calls.active), "Người lạ");
    assert.equal(collectText(getEl("callcard")).includes("99999"), false, "callcard must not leak raw thread_id");
    assert.ok(collectText(getEl("callcard")).includes("Người lạ"));
    assert.equal(collectText(getEl("calls-page")).includes("99999"), false, "calls-page must not leak raw thread_id");

    // Hội thoại & chat header chưa có tên -> giữ chỗ trung tính, không in mã trần
    hook.S.conv = { "user|12345": { thread_type: "user", thread_id: "12345", name: "12345", count: 1, last_ts: 10 },
      "user|99999": { thread_type: "user", thread_id: "99999", name: "99999", stranger: true, incoming_count: 1, count: 1, last_ts: 20 } };
    hook.refreshPeople();
    assert.equal(hook.convName(hook.S.conv["user|12345"]), "Ban Mau A");
    assert.equal(hook.convName(hook.S.conv["user|99999"]), "Người lạ");
    assert.ok(collectText(getEl("list")).includes("Ban Mau A"));
    assert.equal(collectText(getEl("list")).includes("99999"), false, "conversation list must not leak raw thread_id");

    hook.openThread({ id: "99999", type: "user", name: "", stranger: true });
    assert.equal(getEl("chat-name").textContent, "Người lạ");

    // Khi SSE 'names' về sau khi getprofiles/v2 trả tên mới -> UI tự cập nhật sang "Khach La Mau"
    hook.connectSse();
    const es = eventSources[eventSources.length - 1];
    assert.ok(es, "expected EventSource created by connectSse");
    es.open();
    await flushMicrotasks(12);
    strangerName = "Khach La Mau";
    callStrangerName = "Khach La Mau";
    assert.equal(hook.convName(hook.S.conv["user|99999"]), "Người lạ");
    assert.ok(collectText(getEl("callcard")).includes("Người lạ"));
    es.emit("names", JSON.stringify({ type: "names", at: 123 }));
    await flushMicrotasks(12);
    assert.equal(hook.convName(hook.S.conv["user|99999"]), "Khach La Mau");
    assert.equal(getEl("chat-name").textContent, "Khach La Mau");
    assert.ok(collectText(getEl("callcard")).includes("Khach La Mau"));

    const rawFallbackMatches = src.match(/\.(?:name|peer|dName|zaloName|displayName)\s*\|\|\s*[a-zA-Z0-9_.]*\b(?:id|thread_id|sender_id|userId|uid|owner)\b/g) || [];
    assert.deepEqual(rawFallbackMatches, [], `unexpected raw ID fallbacks left in static/zalo/app.js: ${rawFallbackMatches}`);
  });

  it("static/zalo/call.js resolves contact name, uses neutral placeholder for strangers, and updates on poll", async () => {
    const rawSrc = fs.readFileSync(path.join(ROOT, "static/zalo/call.js"), "utf8");
    const src = applyP03Mutation("zalo/call.js", rawSrc);
    let callPayload = {
      calls: [{ call_id: "77", thread_id: "12345", peer: "12345", type: "user", status: "incoming" }],
      active: { call_id: "77", thread_id: "12345", peer: "12345", type: "user", status: "incoming" },
    };
    const env = makeSandbox({
      fetch: async (url) => {
        if (String(url).startsWith("/api/contacts")) {
          return {
            ok: true,
            status: 200,
            json: async () => ({
              friends: { rows: [{ id: "12345", name: "Ban Call B" }] },
              groups: { rows: [{ id: "g88", name: "Nhom Call" }] },
            }),
          };
        }
        return { ok: true, status: 200, json: async () => callPayload };
      },
    });
    let hook = null;
    env.sandbox.__CALL_TEST_HOOK__ = (h) => { hook = h; };
    vm.runInContext(src, env.sandbox);
    assert.ok(hook, "expected __CALL_TEST_HOOK__ to run");
    await hook.loadCalls();
    await flushMicrotasks();
    hook.render();

    const texts = [...env.elements.values()].map((e) => e.textContent).filter(Boolean);
    assert.ok(texts.some((t) => t.includes("Ban Call B")), `expected Ban Call B in rendered call window elements, got ${JSON.stringify(texts)}`);

    // Người lạ chưa có tên -> giữ chỗ trung tính, không hiện mã 88888
    callPayload = {
      calls: [{ call_id: "88", thread_id: "88888", peer: "88888", type: "user", status: "incoming", contact_status: "stranger" }],
      active: { call_id: "88", thread_id: "88888", peer: "88888", type: "user", status: "incoming", contact_status: "stranger" },
    };
    await hook.loadCalls();
    assert.equal(env.getEl("cw-nm").textContent, "Người lạ");
    assert.equal(env.sandbox.document.title.includes("88888"), false, "call title must not leak raw thread_id");

    // Sau khi getprofiles trả tên -> cập nhật ngay ở lần poll tiếp theo
    callPayload = {
      calls: [{ call_id: "88", thread_id: "88888", peer: "Khach Goi Den", type: "user", status: "incoming", contact_status: "stranger" }],
      active: { call_id: "88", thread_id: "88888", peer: "Khach Goi Den", type: "user", status: "incoming", contact_status: "stranger" },
    };
    await hook.loadCalls();
    assert.equal(env.getEl("cw-nm").textContent, "Khach Goi Den");
    assert.equal(src.includes("a.peer || a.name"), false, "call.js must not let peer===thread_id shadow contact lookup");
  });

  it("static/app.js uses shared displayName/callPeerName without raw ID fallbacks", () => {
    const { src, api, getEl } = loadLegacyApp();
    assert.equal(typeof api.displayName, "function", "expected displayName helper in static/app.js");
    assert.equal(typeof api.callPeerName, "function", "expected callPeerName helper in static/app.js");
    api.setContacts({
      friends: { rows: [{ id: "12345", name: "Ban Legacy C" }] },
      groups: { rows: [{ id: "g77", name: "Nhom Gia Dinh" }] },
    });
    assert.equal(api.callPeerName({ thread_id: "12345", peer: "12345", type: "user" }), "Ban Legacy C");
    assert.equal(api.callPeerName({ thread_id: "g77", peer: "g77", type: "group" }), "Nhom Gia Dinh");
    assert.equal(api.callPeerName({ thread_id: "12345", peer: "Ten Rieng", type: "user" }), "Ten Rieng");
    assert.equal(api.callPeerName({ thread_id: "99999", peer: "99999", type: "user", contact_status: "stranger" }), "Người lạ");

    const strangerCall = { call_id: "9", thread_id: "99999", peer: "99999", type: "user", status: "incoming", started_at: 100, contact_status: "stranger" };
    const friendCall = { call_id: "10", thread_id: "12345", peer: "12345", type: "user", status: "ended", started_at: 90 };
    api.setCallsData({ active: strangerCall, calls: [strangerCall, friendCall] });
    api.renderCalls();
    assert.ok(getEl("topbar-call").textContent.includes("Người lạ"));
    assert.equal(getEl("topbar-call").textContent.includes("99999"), false, "topbar-call must not show raw ID");
    assert.ok(collectText(getEl("calls-history")).includes("Ban Legacy C"));

    const badMatches = src.match(/\b(?:c|active)\.peer\s*\|\|\s*(?:c|active)\.(?:name|thread_id)|\.(?:name|sender_name)\s*\|\|\s*[a-zA-Z0-9_.]*\b(?:id|thread_id|sender_id|uid)\b/g) || [];
    assert.deepEqual(badMatches, [], `unexpected raw peer/id fallbacks left in static/app.js: ${badMatches}`);
  });
});

describe("P0-7 WebUI browser mic error handling", () => {
  it("static/zalo/app.js startBrowserMic checks r.ok, toasts errors, and stops on 401", async () => {
    let fetchResponse = { ok: false, status: 409, json: async () => ({ error: "chua_co_media" }) };
    let rejectFetch = false;
    const { src, hook, getEl, audioCtxInstances } = loadZaloApp({
      initialAudioState: "suspended",
      fetch: async (url) => {
        if (String(url).startsWith("/api/call/audio/in/")) {
          if (rejectFetch) throw new Error("network_down");
          return fetchResponse;
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    assert.equal(/\/api\/call\/audio\/in\/[^;]*\.catch\(\s*\(\)\s*=>\s*\{\s*\}\s*\)/.test(src), false, "must not swallow audio/in errors");

    hook.S.calls.active = { call_id: "55", thread_id: "12345", peer: "Nguyen Van A", type: "user", status: "answered", answered_at: 1 };
    hook.S.cm.id = "55";
    hook.S.cm.srcMenu = "mic";
    const toggles = hook.mediaToggles();
    const bmicBtn = findButton(toggles, "Thiết bị này (mặc định)");
    assert.ok(bmicBtn, "expected browser mic source item in mediaToggles() .zcall-src-menu");
    bmicBtn.click();
    await flushMicrotasks();
    assert.equal(hook.S.cm.bmic, true, "browser mic should become active");

    const toastEl = getEl("toast");
    toastEl.textContent = "";
    const samples = new Float32Array(3200);
    const ev = { inputBuffer: { getChannelData: () => samples } };
    const activeCtx = audioCtxInstances[audioCtxInstances.length - 1];
    assert.ok(activeCtx && activeCtx.processor && activeCtx.processor.onaudioprocess, "expected processor callback");
    assert.equal(activeCtx.resumed, true, "suspended AudioContext must be resumed");

    activeCtx.processor.onaudioprocess(ev);
    await flushMicrotasks();
    assert.ok(toastEl.textContent.length > 0, `expected toast message on 409 error, got '${toastEl.textContent}'`);
    assert.equal(hook.S.cm.bmic, true, "single 409 keeps mic active until threshold");

    // Rejected fetch should also notify user via toast
    toastEl.textContent = "";
    rejectFetch = true;
    activeCtx.processor.onaudioprocess(ev);
    await flushMicrotasks();
    assert.ok(toastEl.textContent.length > 0, "expected toast message on rejected fetch");

    // 401 unauthorized must stop browser mic immediately
    rejectFetch = false;
    fetchResponse = { ok: false, status: 401, json: async () => ({ error: "chua_dang_nhap_app" }) };
    toastEl.textContent = "";
    activeCtx.processor.onaudioprocess(ev);
    await flushMicrotasks();
    assert.equal(hook.S.cm.bmic, false, "401 must stop browser mic");
    assert.ok(toastEl.textContent.length > 0, "expected toast message on 401");
  });

  it("static/app.js startBrowserMic checks r.ok, reports in call-media-state, and stops on 401", async () => {
    let fetchResponse = { ok: false, status: 409, json: async () => ({ error: "chua_co_media" }) };
    const { src, api, getEl, audioCtxInstances, trackStops } = loadLegacyApp({
      fetch: async (url) => {
        if (String(url).startsWith("/api/call/audio/in/")) return fetchResponse;
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    assert.equal(/\/api\/call\/audio\/in\/[^;]*\.catch\(\s*\(\)\s*=>\s*\{\s*\}\s*\)/.test(src), false, "static/app.js must not swallow audio/in errors");

    api.setActiveCall({ call_id: "55", thread_id: "12345", peer: "A", status: "connected" });
    await api.startBrowserMic();
    const ctx = audioCtxInstances[audioCtxInstances.length - 1];
    assert.ok(ctx && ctx.processor && ctx.processor.onaudioprocess, "expected processor callback in legacy app.js");

    const stateEl = getEl("call-media-state");
    stateEl.textContent = "";
    const ev = { inputBuffer: { getChannelData: () => new Float32Array(3200) } };
    ctx.processor.onaudioprocess(ev);
    await flushMicrotasks();
    assert.ok(stateEl.textContent.includes("chua_co_media") || stateEl.textContent.includes("409") || stateEl.textContent.toLowerCase().includes("lỗi"),
      `expected error feedback in call-media-state, got '${stateEl.textContent}'`);

    fetchResponse = { ok: false, status: 401, json: async () => ({ error: "chua_dang_nhap_app" }) };
    stateEl.textContent = "";
    ctx.processor.onaudioprocess(ev);
    await flushMicrotasks();
    assert.ok(trackStops.length >= 1, "401 must stop browser mic track in static/app.js");
    assert.ok(stateEl.textContent.length > 0, "expected error state text on 401 in static/app.js");
  });
});

describe("B2/5 WebUI kicked/health status & webhook test feedback", () => {
  it("static/zalo/app.js shows kicked reason, WS state, never auto-relogins via QR, and formats webhook test toast", async () => {
    const qrPosts = [];
    let statusPayload = {
      login: false,
      uid: "",
      phonenum: "",
      client: "pc",
      sync: "kicked_out",
      sync_error: "ws_bi_da",
      ctrl: "kicked_out",
      ctrl_error: "",
      ws: { state: "disabled", active: false, kicked: true, last_close: { code: 3003, reason: "cmd_3003", at: 100 }, last_error: "ws_bi_da", events: {} },
      health: { last_session_end: { t: 100, kind: "session_end", detail: "remote_revoked" }, events: [{ t: 100, kind: "session_end", detail: "remote_revoked" }] },
      engine: { ready: true, attached: false, detail: "Sẵn sàng" },
    };
    let testResponses = [
      { ok: true, dispatched: true, status: 200, error: "", reason: "sent" },
      { ok: false, dispatched: false, status: null, error: "", reason: "no_url" },
    ];
    let testIdx = 0;

    const { hook, getEl } = loadZaloApp({
      fetch: async (url, init) => {
        const u = String(url);
        if (u === "/api/status") return { ok: true, status: 200, json: async () => statusPayload };
        if (u === "/api/qr/new") {
          qrPosts.push(init && init.body);
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        if (u === "/api/webhooks") return { ok: true, status: 200, json: async () => ({ message_webhook_url: "http://127.0.0.1:8123/api/webhook/fake", message_enabled: true }) };
        if (u === "/api/webhooks/test") {
          const reply = testResponses[testIdx++] || testResponses[0];
          return { ok: true, status: 200, json: async () => reply };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });

    assert.equal(typeof hook.sessionEndText, "function", "expected sessionEndText helper");
    assert.equal(typeof hook.wsPill, "function", "expected wsPill helper");

    hook.S.qrClient = null;
    await hook.boot();
    await flushMicrotasks();

    assert.equal(qrPosts.length, 0, "kicked state must NEVER trigger POST /api/qr/new automatically");
    assert.equal(getEl("qr").hidden, false);
    const reasonText = collectText(getEl("qr-choose")) + " " + getEl("qr-reason").textContent;
    assert.ok(reasonText.includes("bị đá") || reasonText.includes("nơi khác") || reasonText.includes("remote_revoked"),
      `expected kicked reason banner in QR view, got '${reasonText}'`);

    const accEl = await hook.setAccount();
    const accText = collectText(accEl);
    assert.ok(accText.includes("bị đá"), `expected kicked status in setAccount, got '${accText}'`);
    assert.ok(accText.includes("3003"), `expected WS close code 3003 in setAccount, got '${accText}'`);

    const rejText = hook.sessionEndText({ sync: "auth_failed", ctrl: "auth_failed", health: { last_session_end: { detail: "session_rejected" } } });
    assert.ok(rejText.includes("từ chối") || rejText.includes("hết hạn") || rejText.includes("session_rejected"),
      `expected session_rejected text, got '${rejText}'`);

    const whEl = await hook.setWebhook();
    const testBtn = findButton(whEl, "Gửi thử");
    assert.ok(testBtn, "expected 'Gửi thử' button in setWebhook");
    testBtn.click();
    await flushMicrotasks();
    assert.ok(getEl("toast").textContent.includes("200") || getEl("toast").textContent.includes("thành công"),
      `expected success toast on dispatched webhook test, got '${getEl("toast").textContent}'`);
    testBtn.click();
    await flushMicrotasks();
    assert.ok(getEl("toast").textContent.includes("Chưa có địa chỉ") || getEl("toast").textContent.includes("lỗi"),
      `expected clear Vietnamese message on no_url webhook test, got '${getEl("toast").textContent}'`);
  });

  it("static/app.js reports kicked_out/auth_failed/backoff and shows kicked notice on QR view without auto-QR", async () => {
    const qrPosts = [];
    const statusPayload = {
      login: false,
      sync: "kicked_out",
      sync_error: "ws_bi_da",
      ctrl: "kicked_out",
      ctrl_error: "",
      ws: { state: "disabled", active: false, kicked: true, last_close: { code: 3003 } },
      health: { last_session_end: { t: 100, kind: "session_end", detail: "remote_revoked" } },
      engine: { detail: "Sẵn sàng" },
    };
    const { api, getEl } = loadLegacyApp({
      fetch: async (url) => {
        const u = String(url);
        if (u === "/api/status") return { ok: true, status: 200, json: async () => statusPayload };
        if (u === "/api/qr/new") {
          qrPosts.push(u);
          return { ok: true, status: 200, json: async () => ({ ok: true }) };
        }
        return { ok: true, status: 200, json: async () => ({}) };
      },
    });
    assert.equal(typeof api.syncNoteText, "function", "expected syncNoteText in static/app.js");
    assert.equal(typeof api.loadMain, "function", "expected loadMain in static/app.js");

    assert.equal(api.syncNoteText("kicked_out").showRetry, false);
    const authNote = api.syncNoteText("auth_failed");
    assert.equal(authNote.showRetry, false);
    assert.ok(authNote.text.includes("từ chối") || authNote.text.includes("hết hạn"),
      `expected Vietnamese auth_failed explanation, got '${authNote.text}'`);
    assert.equal(api.syncNoteText("backoff").showRetry, true);

    await api.loadMain();
    await flushMicrotasks();
    assert.equal(qrPosts.length, 0, "loadMain must not auto-start QR when kicked");
    const qrStatus = getEl("qr-status").textContent;
    assert.ok(qrStatus.includes("bị đá") || qrStatus.includes("nơi khác") || qrStatus.includes("remote_revoked"),
      `expected kicked explanation in #qr-status, got '${qrStatus}'`);
  });
});

function walkNodes(node, visit) {
  if (!node || typeof node !== "object") return;
  visit(node);
  if (Array.isArray(node.children)) {
    for (const c of node.children) walkNodes(c, visit);
  }
}

function nodeText(node) {
  if (!node) return "";
  if (typeof node.textContent === "string" && !node.children?.length) return node.textContent;
  return (node.children || []).map((c) => nodeText(c)).join(" ") + (node.textContent || "");
}

describe("B5/5 WebUI insecure-HTTP mic warning & Ingress shim", () => {
  it("static/zalo/app.js warns inline in mediaToggles and refuses silent getUserMedia on insecure HTTP", async () => {
    const { hook, getEl, gumCalls } = loadZaloApp({ isSecureContext: false });
    assert.equal(typeof hook.startBrowserMic, "function", "expected startBrowserMic in __ZALO_TEST_HOOK__");
    assert.equal(typeof hook.toggleRecord, "function", "expected toggleRecord in __ZALO_TEST_HOOK__");

    hook.S.calls.active = {
      call_id: 77,
      thread_id: "u1",
      type: "voice",
      status: "answered",
      answered_at: 10,
      media: { settling: false },
    };
    hook.S.cm = {
      id: "77",
      loaded: true,
      mic: false,
      speaker: false,
      video: false,
      bmic: false,
      listen: false,
      gain: { mic: 100, speaker: 100 },
    };

    const mt = hook.mediaToggles();
    let warnNode = null;
    walkNodes(mt, (n) => {
      if (String(n.className || "").split(/\s+/).includes("mic-warn")) warnNode = n;
    });
    assert.ok(warnNode, "expected .mic-warn banner inside mediaToggles when isSecureContext === false");
    const warnText = nodeText(warnNode);
    assert.ok(warnText.includes("HTTPS"), `expected HTTPS guidance in .mic-warn, got '${warnText}'`);
    assert.ok(warnText.includes("Home Assistant") || warnText.includes("Ingress") || warnText.includes("localhost"),
      `expected Home Assistant / localhost guidance in .mic-warn, got '${warnText}'`);

    await hook.startBrowserMic();
    assert.equal(gumCalls.length, 0, "startBrowserMic must not call getUserMedia on insecure HTTP");
    const toastMsg = getEl("toast").textContent;
    assert.ok(toastMsg.includes("HTTPS"), `expected HTTPS guidance toast from startBrowserMic, got '${toastMsg}'`);

    getEl("toast").textContent = "";
    hook.S.rec = null;
    await hook.toggleRecord();
    assert.equal(gumCalls.length, 0, "toggleRecord must not call getUserMedia on insecure HTTP");
    assert.ok(getEl("toast").textContent.includes("HTTPS"), "toggleRecord must toast HTTPS guidance on insecure HTTP");
  });

  it("static/app.js avoids 'undefined khung' in renderCallMedia and shows HTTPS guidance on insecure HTTP", async () => {
    const { api, getEl, gumCalls } = loadLegacyApp({ isSecureContext: false });
    assert.equal(typeof api.renderCallMedia, "function", "expected renderCallMedia in __P0_LEGACY__");

    api.renderCallMedia({
      status: "answered",
      type: "voice",
      media: {
        mic: { alive: true },
        video: { alive: true },
        speaker: { alive: true, echo_guard: true },
      },
    });
    const mediaState = getEl("call-media-state").textContent;
    assert.ok(!mediaState.includes("undefined"), `unexpected 'undefined' in call-media-state: '${mediaState}'`);
    assert.ok(mediaState.includes("0 khung"), `expected defaulted '0 khung', got '${mediaState}'`);
    assert.ok(mediaState.includes("0 lần"), `expected defaulted '0 lần', got '${mediaState}'`);

    api.setActiveCall({ call_id: 88, status: "answered" });
    await api.startBrowserMic();
    assert.equal(gumCalls.length, 0, "legacy startBrowserMic must not call getUserMedia on insecure HTTP");
    const micErr = getEl("call-media-state").textContent;
    assert.ok(micErr.includes("HTTPS"), `expected HTTPS guidance in #call-media-state, got '${micErr}'`);
    assert.ok(micErr.includes("Home Assistant") || micErr.includes("localhost"),
      `expected HA/localhost guidance in #call-media-state, got '${micErr}'`);
  });

  it("HA Ingress JS shim from Python oracle rewrites fetch, XHR, EventSource, DOM props/attrs, and window.open", async () => {
    const vec = JSON.parse(fs.readFileSync(path.join(ROOT, "tests/contract/b55-ingress-vectors.json"), "utf8"));
    const sample = vec.shim_cases[0];
    const prefix = sample.prefix;

    const fetchCalls = [];
    const xhrCalls = [];
    const esCalls = [];
    const openCalls = [];
    const attrCalls = [];

    function makeElClass(propName) {
      function Ctor() { this._vals = {}; }
      Object.defineProperty(Ctor.prototype, propName, {
        configurable: true,
        enumerable: true,
        get() { return this._vals[propName]; },
        set(v) { this._vals[propName] = v; },
      });
      return Ctor;
    }

    function Element() { this.attrs = {}; }
    Element.prototype.setAttribute = function (n, v) { attrCalls.push([n, v]); this.attrs[n] = v; };

    function XMLHttpRequest() {}
    XMLHttpRequest.prototype.open = function (m, u) { xhrCalls.push([m, u]); };

    function EventSource(u, o) { esCalls.push([u, o]); }

    const dom = {
      HTMLImageElement: makeElClass("src"),
      HTMLMediaElement: makeElClass("src"),
      HTMLSourceElement: makeElClass("src"),
      HTMLScriptElement: makeElClass("src"),
      HTMLAnchorElement: makeElClass("href"),
      HTMLLinkElement: makeElClass("href"),
      HTMLFormElement: makeElClass("action"),
      HTMLIFrameElement: makeElClass("src"),
      Element,
      XMLHttpRequest,
      EventSource,
      fetch: async (u, o) => { fetchCalls.push([u, o]); return { ok: true }; },
      open: (u, name) => { openCalls.push([u, name]); return null; },
    };
    dom.window = dom;
    vm.createContext(dom);
    vm.runInContext(sample.expected_js, dom);

    assert.equal(dom.window.__zIng, prefix);
    await dom.window.fetch("/api/calls", { method: "GET" });
    await dom.window.fetch("//cdn.example/x");
    await dom.window.fetch(`${prefix}/api/calls`);
    await dom.window.fetch("https://example.com/a");
    assert.deepEqual(fetchCalls.map((x) => x[0]), [
      `${prefix}/api/calls`,
      "//cdn.example/x",
      `${prefix}/api/calls`,
      "https://example.com/a",
    ]);

    const xhr = new dom.XMLHttpRequest();
    xhr.open("POST", "/api/call/audio/in/7");
    xhr.open("GET", "//cdn.example/x");
    assert.deepEqual(xhrCalls, [["POST", `${prefix}/api/call/audio/in/7`], ["GET", "//cdn.example/x"]]);

    new dom.window.EventSource("/api/events");
    assert.equal(esCalls[0][0], `${prefix}/api/events`);
    assert.equal(dom.window.EventSource.CONNECTING, 0);
    assert.equal(dom.window.EventSource.OPEN, 1);
    assert.equal(dom.window.EventSource.CLOSED, 2);

    const img = new dom.HTMLImageElement();
    img.src = "/api/call/video/view?call_id=1";
    assert.equal(img.src, `${prefix}/api/call/video/view?call_id=1`);

    const a = new dom.HTMLAnchorElement();
    a.href = "/call";
    assert.equal(a.href, `${prefix}/call`);

    const form = new dom.HTMLFormElement();
    form.action = "/api/app/login";
    assert.equal(form.action, `${prefix}/api/app/login`);

    const el = new dom.Element();
    el.setAttribute("SRC", "/ui/app.js");
    el.setAttribute("href", "//cdn.example/y");
    el.setAttribute("data-src", "/raw");
    assert.deepEqual(attrCalls, [
      ["SRC", `${prefix}/ui/app.js`],
      ["href", "//cdn.example/y"],
      ["data-src", "/raw"],
    ]);

    dom.window.open("/call", "zalo-call");
    assert.deepEqual(openCalls, [[`${prefix}/call`, "zalo-call"]]);
  });
});
