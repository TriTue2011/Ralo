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
      selected: false,
      open: false,
      className: "",
      src: "",
      href: "",
      type: "",
      placeholder: "",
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
          for (const ch of c.children) ch.parentNode = this;
          this.children.push(...c.children);
          c.children = [];
          this.firstChild = this.children[0] || null;
          return c;
        }
        if (c && typeof c === "object") c.parentNode = this;
        this.children.push(c);
        this.firstChild = this.children[0] || null;
        return c;
      },
      insertBefore(c) {
        if (c && typeof c === "object") c.parentNode = this;
        this.children.unshift(c);
        this.firstChild = this.children[0] || null;
        return c;
      },
      append(...cs) {
        for (const c of cs) this.appendChild(c);
      },
      replaceChildren(...cs) {
        this.children = [];
        this.firstChild = null;
        this.append(...cs);
      },
      replaceWith() {},
      remove() {
        if (this.parentNode && Array.isArray(this.parentNode.children)) {
          this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
          this.parentNode.firstChild = this.parentNode.children[0] || null;
        }
      },
      focus() {},
      blur() {},
      click() { for (const fn of this.listeners.click || []) fn({ currentTarget: this, target: this, preventDefault() {} }); },
      scrollIntoView() {},
      setAttribute(k, v) {
        if (k === "id") this.id = String(v);
        else if (k === "selected") this.selected = v !== false && v !== null;
        else if (k === "open") this.open = v !== false && v !== null;
        this[k] = v;
      },
      getAttribute(k) { return this[k] ?? null; },
      removeAttribute(k) { delete this[k]; },
      closest() { return null; },
      querySelector(sel) { return findOne(this, sel) || makeEl("", "div"); },
      querySelectorAll(sel) { return findAll(this, sel); },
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
  const matchesSelector = (node, sel) => {
    if (!node || typeof node !== "object") return false;
    if (sel.startsWith("#")) return node.id === sel.slice(1);
    if (sel.startsWith(".")) return String(node.className || "").split(/\s+/).includes(sel.slice(1));
    return String(node.tagName || "").toLowerCase() === sel.toLowerCase();
  };
  const findAll = (root, sel, out = []) => {
    for (const c of root?.children || []) {
      if (matchesSelector(c, sel)) out.push(c);
      findAll(c, sel, out);
    }
    return out;
  };
  const findOne = (root, sel) => findAll(root, sel)[0] || null;
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };
  const body = makeEl("body", "body");
  const document = {
    getElementById: (id) => findOne(body, "#" + String(id)) || getEl(String(id)),
    querySelector: (sel) => findOne(body, sel) || makeEl("", "div"),
    querySelectorAll: (sel) => findAll(body, sel),
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
    body,
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };
  return { elements, getEl, document, findAll, findOne };
}

function walk(node, visit) {
  if (!node || typeof node !== "object") return;
  visit(node);
  for (const c of node.children || []) walk(c, visit);
}

function findNode(root, pred) {
  let found = null;
  walk(root, (n) => {
    if (!found && pred(n)) found = n;
  });
  return found;
}

function findNodes(root, pred) {
  const out = [];
  walk(root, (n) => {
    if (pred(n)) out.push(n);
  });
  return out;
}

function collectText(node) {
  if (!node) return "";
  if (typeof node === "string") return node;
  if (node.nodeType === 3) return node.textContent || "";
  return [node.textContent || "", ...(node.children || []).map(collectText)].filter(Boolean).join(" ");
}

function flushMicrotasks(n = 30) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

const plain = (v) => JSON.parse(JSON.stringify(v));

function loadApp(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  const storage = new Map(Object.entries(opts.initialStorage || {}));
  const gumCalls = [];
  const lowLatCalls = [];
  const audioInstances = [];
  const fetchCalls = [];

  let enumerated = opts.devices || [];
  let getUserMediaImpl = opts.getUserMedia || (async (constraints) => {
    gumCalls.push(constraints || true);
    return { getTracks: () => [{ stop() {} }] };
  });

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
  if (opts.audioCtxSetSinkId !== false) {
    FakeAudioContext.prototype.setSinkId = async () => {};
  }

  class FakeAudio {
    constructor() {
      this.src = "";
      this.sinkIds = [];
      audioInstances.push(this);
    }
    setSinkId(id) {
      this.sinkIds.push(id);
      return Promise.resolve();
    }
    play() { return Promise.resolve(); }
    pause() {}
    removeAttribute() {}
    load() {}
  }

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
    if (base === "/api/app/status") {
      return { ok: true, status: 200, json: async () => (opts.appStatus || { logged_in: true }) };
    }
    if (base === "/api/status") {
      return { ok: true, status: 200, json: async () => (opts.status || { login: true, uid: "1001" }) };
    }
    if (base === "/api/desktop/devices") {
      if (opts.desktopDevicesError) throw new Error("desktop devices unavailable");
      return { ok: true, status: 200, json: async () => (opts.desktopDevices ?? []) };
    }
    if (base === "/api/settings/ha_devices") {
      return { ok: true, status: 200, json: async () => ({ devices: { mic: [], speaker: [], camera: [] } }) };
    }
    if (base === "/api/settings/devices") {
      return { ok: true, status: 200, json: async () => ({ client: "pc", active: "pc", devices: { video: {} } }) };
    }
    if (base === "/api/calls") {
      return { ok: true, status: 200, json: async () => ({ calls: [], active: null }) };
    }
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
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
    navigator: {
      mediaDevices: {
        enumerateDevices: async () => enumerated,
        getUserMedia: async (constraints) => getUserMediaImpl(constraints, gumCalls),
      },
      clipboard: { writeText: async () => {} },
    },
    localStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
      removeItem: (k) => storage.delete(k),
    },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { origin: "http://127.0.0.1:8080", href: "http://127.0.0.1:8080/", search: "", pathname: "/", protocol: "http:" },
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
    Audio: FakeAudio,
    Blob: class { constructor(parts, o) { this.parts = parts; this.type = o?.type || ""; } },
    FormData: class { constructor() { this.items = []; } append(k, v) { this.items.push([k, v]); } },
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    performance: { now: () => Date.now() },
    open: () => ({ closed: false, close() {}, focus() {}, document: createMockDom().document }),
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: defaultFetch,
  };
  if (opts.useLowLat !== false) {
    sandbox.LowLat = {
      supported: () => true,
      output: (url, llOpts) => {
        lowLatCalls.push({ url, sinkId: llOpts && llOpts.sinkId });
        return { stop() {} };
      },
    };
  }
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8"), sandbox);

  const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
  let appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
  if (typeof opts.transformAppSrc === "function") {
    appSrc = opts.transformAppSrc(appSrc);
  }
  vm.runInContext(sseSrc, sandbox);
  let hook = null;
  sandbox.__ZALO_TEST_HOOK__ = (h) => { hook = h; };
  vm.runInContext(appSrc, sandbox);
  assert.ok(hook, "expected __ZALO_TEST_HOOK__ to run");

  return {
    hook,
    sandbox,
    document,
    elements,
    getEl,
    storage,
    gumCalls,
    lowLatCalls,
    audioInstances,
    fetchCalls,
    setDevices(next) { enumerated = next; },
    setGetUserMedia(fn) { getUserMediaImpl = fn; },
  };
}

function triggerSelectChange(sel, value) {
  sel.value = value;
  for (const fn of sel.listeners.change || []) fn({ target: sel, currentTarget: sel });
}

describe("macOS desktop call devices", () => {
  it("1. boot() detects S.desktop = 'macos' from /api/app/status and '' when desktop is absent", async () => {
    const mac = loadApp({ appStatus: { logged_in: true, desktop: "macos" } });
    await flushMicrotasks();
    assert.equal(mac.hook.S.desktop, "macos");

    const web = loadApp({ appStatus: { logged_in: true } });
    await flushMicrotasks();
    assert.equal(web.hook.S.desktop, "");

    // Compatibility: if /api/app/status returns {} (without boolean logged_in), S.desktop stays ""
    const unmocked = loadApp({ appStatus: {} });
    await flushMicrotasks();
    assert.equal(unmocked.hook.S.desktop, "");
  });

  it("2. macOS never opens #calldev-dlg or fetches ha_devices on startCall / answerCall", async () => {
    const env = loadApp({ appStatus: { logged_in: true, desktop: "macos" } });
    await flushMicrotasks();
    const { hook, document, fetchCalls } = env;

    hook.S.cur = { id: "u2", type: "user", name: "Ban B" };
    hook.S.calls.active = null;
    await hook.startCall(false);
    assert.equal(findNode(document.body, (n) => n.id === "calldev-dlg"), null);
    assert.equal(fetchCalls.some((c) => c.url.startsWith("/api/settings/ha_devices")), false);
    assert.deepEqual(plain(hook.S.pendDev.choices), {
      mic: { mode: "browser", value: "" },
      speaker: { mode: "browser", value: "" },
      camera: { mode: "off", value: "" },
    });

    hook.S.pendDev = null;
    hook.S.calls.active = null;
    await hook.startCall(true);
    assert.equal(findNode(document.body, (n) => n.id === "calldev-dlg"), null);
    assert.deepEqual(plain(hook.S.pendDev.choices), {
      mic: { mode: "browser", value: "" },
      speaker: { mode: "browser", value: "" },
      camera: { mode: "browser", value: "" },
    });

    hook.S.pendDev = null;
    await hook.answerCall({ call_id: 99, thread_id: "u3", type: "video" });
    assert.equal(findNode(document.body, (n) => n.id === "calldev-dlg"), null);
    assert.equal(fetchCalls.some((c) => c.url.startsWith("/api/settings/ha_devices")), false);
    assert.deepEqual(plain(hook.S.pendDev.choices), {
      mic: { mode: "browser", value: "" },
      speaker: { mode: "browser", value: "" },
      camera: { mode: "browser", value: "" },
    });
  });

  it("3. macOS Auto prioritizes builtin > usb > virtual via /api/desktop/devices (neutral names) and falls back cleanly on error", async () => {
    const devices = [
      { kind: "audioinput", deviceId: "dev-usb", label: "Audio A (046d:0825)" },
      { kind: "audioinput", deviceId: "dev-virt", label: "Audio C" },
      { kind: "audioinput", deviceId: "dev-bi", label: "Default - Audio B" },
    ];
    const desktopDevices = [
      { kind: "mic", name: "Audio A", transport: "usb" },
      { kind: "mic", name: "Audio B", transport: "builtin" },
      { kind: "mic", name: "Audio C", transport: "virtual" },
    ];
    const env = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices,
      desktopDevices,
    });
    await flushMicrotasks();

    await env.hook.getMedia("mic", { audio: true });
    assert.equal(env.gumCalls.at(-1).audio.deviceId.exact, "dev-bi");

    // Remove builtin -> picks usb over virtual
    env.setDevices([
      { kind: "audioinput", deviceId: "dev-virt", label: "Audio C" },
      { kind: "audioinput", deviceId: "dev-usb", label: "Audio A (046d:0825)" },
    ]);
    await env.hook.getMedia("mic", { audio: true });
    assert.equal(env.gumCalls.at(-1).audio.deviceId.exact, "dev-usb");

    // When /api/desktop/devices errors -> falls back to first device
    const errEnv = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices: [
        { kind: "audioinput", deviceId: "first-id", label: "Audio X" },
        { kind: "audioinput", deviceId: "second-id", label: "Audio Y" },
      ],
      desktopDevicesError: true,
    });
    await flushMicrotasks();
    await errEnv.hook.getMedia("mic", { audio: true });
    assert.equal(errEnv.gumCalls.at(-1).audio.deviceId.exact, "first-id");
  });

  it("4. User-saved device overrides builtin default for mic, camera, and speaker (LowLat & Audio)", async () => {
    const devices = [
      { kind: "audioinput", deviceId: "mic-bi", label: "Audio Mic A" },
      { kind: "audioinput", deviceId: "mic-usb", label: "Audio Mic B" },
      { kind: "videoinput", deviceId: "cam-bi", label: "Cam A" },
      { kind: "videoinput", deviceId: "cam-usb", label: "Cam B" },
      { kind: "audiooutput", deviceId: "spk-bi", label: "Spk A" },
      { kind: "audiooutput", deviceId: "spk-usb", label: "Spk B" },
    ];
    const desktopDevices = [
      { kind: "mic", name: "Audio Mic A", transport: "builtin" },
      { kind: "mic", name: "Audio Mic B", transport: "usb" },
      { kind: "camera", name: "Cam A", transport: "builtin" },
      { kind: "camera", name: "Cam B", transport: "usb" },
      { kind: "speaker", name: "Spk A", transport: "builtin" },
      { kind: "speaker", name: "Spk B", transport: "usb" },
    ];
    const env = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices,
      desktopDevices,
    });
    await flushMicrotasks();

    const ui = await env.hook.setCalls();
    triggerSelectChange(findNode(ui, (n) => n.id === "dev-mic"), "mic-usb");
    triggerSelectChange(findNode(ui, (n) => n.id === "dev-cam"), "cam-usb");
    triggerSelectChange(findNode(ui, (n) => n.id === "dev-spk"), "spk-usb");

    assert.equal(env.hook.devPref("mic"), "mic-usb");
    assert.equal(env.hook.devPrefLabel("mic"), "Audio Mic B");

    await env.hook.getMedia("mic", { audio: true });
    assert.equal(env.gumCalls.at(-1).audio.deviceId.exact, "mic-usb");

    await env.hook.getMedia("cam", { video: true });
    assert.equal(env.gumCalls.at(-1).video.deviceId.exact, "cam-usb");

    env.hook.S.calls.active = { call_id: 50, media: { audio_token: "tok1" } };
    env.hook.S.devs = null;
    await env.hook.startListen();
    assert.equal(env.lowLatCalls.at(-1).sinkId, "spk-usb");

    // Also check fallback <audio>.setSinkId when LowLat is unavailable
    const envAudio = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices,
      desktopDevices,
      useLowLat: false,
      initialStorage: { "zalo-dev-spk": "spk-usb", "zalo-dev-spk-label": "Spk B" },
    });
    await flushMicrotasks();
    envAudio.hook.S.calls.active = { call_id: 51, media: { audio_token: "tok2" } };
    await envAudio.hook.startListen();
    assert.deepEqual(plain(envAudio.audioInstances.at(-1).sinkIds), ["spk-usb"]);
  });

  it("5. Re-matches saved device by label when deviceId changes and updates localStorage", async () => {
    const env = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices: [
        { kind: "audioinput", deviceId: "mic-bi", label: "Device One" },
        { kind: "audioinput", deviceId: "mic-new-id-99", label: "Device Two" },
      ],
      desktopDevices: [
        { kind: "mic", name: "Device One", transport: "builtin" },
        { kind: "mic", name: "Device Two", transport: "usb" },
      ],
      initialStorage: {
        "zalo-dev-mic": "mic-old-id-11",
        "zalo-dev-mic-label": "Device Two",
      },
    });
    await flushMicrotasks();

    await env.hook.getMedia("mic", { audio: true });
    assert.equal(env.gumCalls.at(-1).audio.deviceId.exact, "mic-new-id-99");
    assert.equal(env.hook.devPref("mic"), "mic-new-id-99");
    assert.equal(env.hook.devPrefLabel("mic"), "Device Two");
  });

  it("6. Unplugged saved device falls back to Auto (absent from enumerateDevices AND OverconstrainedError)", async () => {
    // Case A: Absent from enumerateDevices()
    const envAbsent = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices: [
        { kind: "audioinput", deviceId: "mic-bi", label: "Device One" },
        { kind: "audioinput", deviceId: "mic-virt", label: "Device Two" },
      ],
      desktopDevices: [
        { kind: "mic", name: "Device One", transport: "builtin" },
        { kind: "mic", name: "Device Two", transport: "virtual" },
      ],
      initialStorage: {
        "zalo-dev-mic": "mic-unplugged",
        "zalo-dev-mic-label": "External USB Mic",
      },
    });
    await flushMicrotasks();

    await envAbsent.hook.getMedia("mic", { audio: true });
    assert.equal(envAbsent.gumCalls.at(-1).audio.deviceId.exact, "mic-bi");

    // Case B: Present in enumerateDevices(), but getUserMedia throws OverconstrainedError -> clears pref and uses fallback auto
    const attempted = [];
    const envOver = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices: [
        { kind: "audioinput", deviceId: "mic-bi", label: "Device One" },
        { kind: "audioinput", deviceId: "mic-flaky", label: "Device Flaky" },
      ],
      desktopDevices: [
        { kind: "mic", name: "Device One", transport: "builtin" },
        { kind: "mic", name: "Device Flaky", transport: "usb" },
      ],
      initialStorage: {
        "zalo-dev-mic": "mic-flaky",
        "zalo-dev-mic-label": "Device Flaky",
      },
      getUserMedia: async (constraints) => {
        const id = constraints?.audio?.deviceId?.exact || "";
        attempted.push(id);
        if (id === "mic-flaky") {
          const err = new Error("overconstrained");
          err.name = "OverconstrainedError";
          throw err;
        }
        return { getTracks: () => [{ stop() {} }] };
      },
    });
    await flushMicrotasks();

    await envOver.hook.getMedia("mic", { audio: true });
    assert.deepEqual(plain(attempted), ["mic-flaky", "mic-bi"]);
    assert.equal(envOver.hook.devPref("mic"), "");
    assert.equal(envOver.hook.devPrefLabel("mic"), "");
  });

  it("7. macOS Settings & in-call UI show 'Thiết bị gọi' with auto/transport tags and omit HA/URL controls", async () => {
    const env = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices: [
        { kind: "audioinput", deviceId: "m1", label: "Alpha" },
        { kind: "audiooutput", deviceId: "s1", label: "Beta" },
        { kind: "videoinput", deviceId: "c1", label: "Gamma" },
      ],
      desktopDevices: [
        { kind: "mic", name: "Alpha", transport: "builtin" },
        { kind: "speaker", name: "Beta", transport: "usb" },
        { kind: "camera", name: "Gamma", transport: "builtin" },
      ],
    });
    await flushMicrotasks();

    const ui = await env.hook.setCalls();
    const uiText = collectText(ui);
    assert.ok(uiText.includes("Thiết bị gọi"));
    assert.equal(findNode(ui, (n) => n.id === "dev-mic-url"), null);
    assert.equal(findNode(ui, (n) => n.id === "dev-speaker-url"), null);
    assert.equal(findNode(ui, (n) => n.id === "dev-camera-url"), null);

    for (const selId of ["dev-mic", "dev-spk", "dev-cam"]) {
      const sel = findNode(ui, (n) => n.id === selId);
      assert.ok(sel, `expected #${selId}`);
      const optsText = collectText(sel);
      assert.ok(optsText.includes("Tự động (ưu tiên máy Mac, không có thì USB)"));
      assert.equal(optsText.includes("Theo automation Home Assistant"), false);
    }
    assert.ok(collectText(findNode(ui, (n) => n.id === "dev-mic")).includes("Alpha (tích hợp)"));
    assert.ok(collectText(findNode(ui, (n) => n.id === "dev-spk")).includes("Beta (USB)"));
    assert.ok(collectText(findNode(ui, (n) => n.id === "dev-cam")).includes("Gamma (tích hợp)"));

    env.hook.S.calls.active = { call_id: "1", type: "video", status: "answered", media: { counters: { video_rx: 1 } } };
    env.hook.S.cm = { id: "1", loaded: true, mic: false, speaker: false, video: false, bmic: false, bcam: false, listen: false, gain: { mic: 100, speaker: 100 }, devMenu: "mic" };
    env.hook.S.devs = await env.hook.listDevices();
    const mt = env.hook.mediaToggles();
    const mtText = collectText(mt);
    assert.equal(mtText.includes("Mic nhà"), false);
    assert.equal(mtText.includes("Loa nhà"), false);
    assert.equal(mtText.includes("Camera nhà"), false);
    assert.ok(findNode(mt, (n) => String(n.className || "").includes("zcall-bar")), "expected .zcall-bar in macOS mediaToggles");
    assert.ok(findNode(mt, (n) => n["data-pick"] === "mic"), "expected [data-pick='mic'] option in devMenu");
    assert.ok(mtText.includes("Alpha (tích hợp)"));
    assert.ok(mtText.includes("Tự động (ưu tiên máy Mac, không có thì USB)"));
  });

  it("8. Non-macOS keeps HA/WebUI/URL dialog, URL settings fields, and 'Mic nhà' toggles", async () => {
    const env = loadApp({ appStatus: { logged_in: true } });
    await flushMicrotasks();
    const { hook, document } = env;

    hook.S.cur = { id: "u9", type: "user", name: "Web User" };
    hook.S.calls.active = null;
    const callP = hook.startCall(false);
    await flushMicrotasks();

    const dlg = findNode(document.body, (n) => n.id === "calldev-dlg");
    assert.ok(dlg, "non-macOS startCall must render #calldev-dlg");
    const dlgText = collectText(dlg);
    assert.ok(dlgText.includes("Theo automation Home Assistant"));
    assert.ok(dlgText.includes("Thiết bị này (máy đang mở WebUI)"));
    assert.ok(dlgText.includes("Nhập URL"));
    findNode(dlg, (n) => n.id === "cd-cancel").click();
    await callP;

    const ansP = hook.answerCall({ call_id: 77, thread_id: "u9", type: "voice" });
    await flushMicrotasks();
    const ansDlg = findNode(document.body, (n) => n.id === "calldev-dlg");
    assert.ok(ansDlg, "non-macOS answerCall must render #calldev-dlg");
    findNode(ansDlg, (n) => n.id === "cd-cancel").click();
    await ansP;

    const setUi = await hook.setCalls();
    assert.ok(findNode(setUi, (n) => n.id === "dev-mic-url"));
    assert.ok(findNode(setUi, (n) => n.id === "dev-speaker-url"));
    assert.ok(findNode(setUi, (n) => n.id === "dev-camera-url"));

    hook.S.cm = { id: "77", loaded: true, mic: false, speaker: false, video: false, bmic: false, bcam: false, listen: false, gain: { mic: 100, speaker: 100 }, srcMenu: "" };
    const mtBar = hook.mediaToggles();
    assert.ok(findNode(mtBar, (n) => String(n.className || "").includes("zcall-web-bar")), "expected .zcall-web-bar in non-macOS mediaToggles");
    assert.ok(findNode(mtBar, (n) => n["data-ctrl"] === "mic"), "expected [data-ctrl='mic'] in .zcall-web-bar");
    assert.ok(findNode(mtBar, (n) => n["data-pick"] === "mic"), "expected [data-pick='mic'] in .zcall-web-bar");
    hook.S.cm.srcMenu = "mic";
    const mtMenuText = collectText(hook.mediaToggles());
    assert.ok(mtMenuText.includes("Tự động (Home Assistant)"), "expected Auto HA option in .zcall-src-menu");
    assert.ok(mtMenuText.includes("Thiết bị này"), "expected browser option in .zcall-src-menu");
    assert.ok(mtMenuText.includes("Nhập URL"), "expected URL option in .zcall-src-menu");
  });

  it("9a. Mutation test: removing builtin priority over usb causes priority assertion to fail", async () => {
    const mutatedEnv = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      devices: [
        { kind: "audioinput", deviceId: "dev-usb", label: "Audio A" },
        { kind: "audioinput", deviceId: "dev-bi", label: "Audio B" },
      ],
      desktopDevices: [
        { kind: "mic", name: "Audio A", transport: "usb" },
        { kind: "mic", name: "Audio B", transport: "builtin" },
      ],
      transformAppSrc: (src) => {
        const target = "const TRANSPORT_RANK = { builtin: 0, usb: 1, external: 2, bluetooth: 2, unknown: 3, \"\": 3, virtual: 4 };";
        assert.ok(src.includes(target), "expected TRANSPORT_RANK in static/zalo/app.js");
        return src.replace(target, "const TRANSPORT_RANK = { builtin: 2, usb: 0, external: 2, bluetooth: 2, unknown: 3, \"\": 3, virtual: 4 };");
      },
    });
    await flushMicrotasks();

    await assert.rejects(async () => {
      await mutatedEnv.hook.getMedia("mic", { audio: true });
      assert.equal(mutatedEnv.gumCalls.at(-1).audio.deviceId.exact, "dev-bi");
    });
  });

  it("9b. Mutation test: disabling isMacDesktop() guard in startCall/pickCallDevices causes no-dialog check to fail", async () => {
    const mutatedEnv = loadApp({
      appStatus: { logged_in: true, desktop: "macos" },
      transformAppSrc: (src) => {
        const targetPick = "if (isMacDesktop()) return Promise.resolve(macDefaultChoices(video));";
        const targetStart = "if (isMacDesktop()) {\n      choices = macDefaultChoices(video);";
        assert.ok(src.includes(targetPick), "expected macOS guard in pickCallDevices");
        assert.ok(src.includes(targetStart), "expected macOS guard in startCall");
        return src
          .replace(targetPick, "if (false && isMacDesktop()) return Promise.resolve(macDefaultChoices(video));")
          .replace(targetStart, "if (false && isMacDesktop()) {\n      choices = macDefaultChoices(video);");
      },
    });
    await flushMicrotasks();

    mutatedEnv.hook.S.cur = { id: "u2", type: "user", name: "Ban B" };
    mutatedEnv.hook.S.calls.active = null;
    const callP = mutatedEnv.hook.startCall(false);
    await flushMicrotasks();

    await assert.rejects(async () => {
      const dlg = findNode(mutatedEnv.document.body, (n) => n.id === "calldev-dlg");
      assert.equal(dlg, null);
    });
    findNode(mutatedEnv.document.body, (n) => n.id === "cd-cancel").click();
    await callP;
  });
});
