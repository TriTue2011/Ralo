const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const CALL_JS_PATH = path.join(ROOT, "static/zalo/call.js");

function createMockDom() {
  const elements = new Map();
  const makeEl = (id, tag = "div") => {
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
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      className: "",
      src: "",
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
      append(...cs) {
        for (const c of cs) {
          if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; }
          else this.children.push(c);
        }
      },
      replaceChildren(...cs) { this.children = []; this.append(...cs); },
      click() { for (const fn of this.listeners.click || []) fn({ currentTarget: this, target: this, preventDefault() {} }); },
      setAttribute(k, v) { this[k] = v; },
      getAttribute(k) { return this[k] ?? null; },
      removeAttribute(k) { delete this[k]; },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
    };
    return el;
  };
  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };
  const document = {
    getElementById: (id) => getEl(String(id)),
    createElement: (tag) => makeEl("", tag),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    documentElement: makeEl("html", "html"),
    body: makeEl("body", "body"),
    title: "",
  };
  return { elements, getEl, document };
}

function flushMicrotasks(n = 10) {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p;
}

function makeCallSandbox(opts = {}) {
  const { elements, getEl, document } = createMockDom();
  if (opts.initialStatusText !== undefined) {
    getEl("cw-st").textContent = opts.initialStatusText;
  }
  const storage = new Map();
  let nextTimerId = 1;
  const timers = new Map();
  const clearedTimers = [];
  const images = [];
  let closeCalls = 0;
  let nowMs = 10000;

  class FakeImage {
    constructor() {
      this.src = "";
      this.onload = null;
      this.onerror = null;
      images.push(this);
    }
  }

  const fetchImpl = opts.fetch || (async () => ({ ok: true, status: 200, json: async () => ({}) }));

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
        clearedTimers.push(id);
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
    location: { href: "http://127.0.0.1:8080/call" },
    performance: { now: () => nowMs },
    close: () => { closeCalls++; },
    fetch: (...args) => sandbox._fetch(...args),
    _fetch: fetchImpl,
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  let hook = null;
  sandbox.__CALL_TEST_HOOK__ = (h) => { hook = h; };
  vm.createContext(sandbox);
  const src = fs.readFileSync(CALL_JS_PATH, "utf8");
  vm.runInContext(fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8"), sandbox);
  vm.runInContext(src, sandbox);
  assert.ok(hook, "expected __CALL_TEST_HOOK__ to be registered");

  return {
    sandbox,
    hook,
    elements,
    getEl,
    timers,
    clearedTimers,
    images,
    getCloseCalls: () => closeCalls,
    advanceNow: (ms) => { nowMs += ms; },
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

describe("call.js regression tests (CALL-27 through CALL-31)", () => {
  it("CALL-27: renders active call even when /api/contacts fails, and avoids re-fetching empty contacts once loaded", async () => {
    const fetched = [];
    let contactsResp = { error: "fail" };
    let activeCall = { call_id: "101", thread_id: "555", peer: "Nguyen Van A", type: "user", status: "incoming", direction: "in" };

    const env = makeCallSandbox({
      initialStatusText: "Đang tải…",
      fetch: async (url) => {
        fetched.push(String(url));
        if (String(url).startsWith("/api/contacts")) {
          return { ok: true, status: 200, json: async () => contactsResp };
        }
        return { ok: true, status: 200, json: async () => ({ active: activeCall, calls: activeCall ? [activeCall] : [] }) };
      },
    });

    await flushMicrotasks();
    // Reset counter after initial boot fetch, then run explicit loadCalls with failing /api/contacts
    fetched.length = 0;
    env.getEl("cw-st").textContent = "Đang tải…";
    env.getEl("cw-acts").replaceChildren();

    await env.hook.loadCalls();
    assert.notEqual(env.getEl("cw-st").textContent, "Đang tải…", "cw-st must update even if /api/contacts returned error");
    assert.ok(env.getEl("cw-acts").children.length > 0, "action buttons must be rendered even if /api/contacts returned error");

    // Now /api/contacts succeeds with empty lists; subsequent loadCalls polls must NOT re-fetch /api/contacts
    contactsResp = { friends: { rows: [] }, groups: { rows: [] } };
    await env.hook.loadContacts();
    fetched.length = 0;

    await env.hook.loadCalls();
    await env.hook.loadCalls();
    const contactFetches = fetched.filter((u) => u.startsWith("/api/contacts"));
    assert.equal(contactFetches.length, 0, `expected 0 /api/contacts re-fetches after empty success, got ${contactFetches.length}`);
  });

  it("CALL-28: cancels pending 2.5s window.close timer when a new call arrives", async () => {
    const env = makeCallSandbox({
      fetch: async (url) => {
        if (String(url).startsWith("/api/contacts")) {
          return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
        }
        return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
      },
    });
    await flushMicrotasks();

    // Call ends -> schedules 2500ms close timer
    env.hook.S.call = null;
    env.hook.render();
    const pendingBeforeNewCall = [...env.timers.values()].filter((t) => t.ms === 2500);
    assert.equal(pendingBeforeNewCall.length, 1, "expected 2500ms close timer to be scheduled when call ends");

    // New call arrives within 2.5s
    env.hook.S.call = { call_id: "202", thread_id: "777", peer: "Khach B", type: "user", status: "incoming", direction: "in" };
    env.hook.render();

    // Even if anything still holds a 2500ms timer callback, firing remaining 2500ms timers must not close window
    for (const t of [...env.timers.values()].filter((x) => x.ms === 2500)) {
      env.timers.delete(t.id);
      t.fn();
    }
    assert.equal(env.getCloseCalls(), 0, "window.close() must NOT be called after a new call has arrived");
    const remaining2500 = [...env.timers.values()].filter((t) => t.ms === 2500);
    assert.equal(remaining2500.length, 0, "2500ms close timer should have been cleared on new call");
  });

  it("CALL-29: startVideo fallback clears MJPEG img handlers/src and stopVideo detaches handlers & cancels retry timer", async () => {
    const env = makeCallSandbox({
      fetch: async () => ({ ok: true, status: 200, json: async () => ({ active: null, calls: [] }) }),
    });
    await flushMicrotasks();

    const el = env.getEl("cw-vview");
    const callA = { call_id: "301", thread_id: "111", peer: "Peer V", type: "video", status: "answered", answered_at: 100 };
    env.hook.S.call = callA;
    env.hook.startVideo(callA);

    assert.ok(String(el.src || "").includes("/api/call/video/view"), "expected initial MJPEG stream src");
    assert.equal(typeof el.onload, "function");
    assert.equal(typeof el.onerror, "function");

    // Trigger 6s fallback timeout
    const fired = env.fireTimersByDelay(6000);
    assert.equal(fired, 1, "expected 6000ms fallback timer");
    assert.equal(el.onload, null, "fallback must clear el.onload");
    assert.equal(el.onerror, null, "fallback must clear el.onerror");
    assert.equal(String(el.src || "").includes("/api/call/video/view"), false, "fallback must clear MJPEG view src");

    // Start a fresh video call, trigger 1st stream error (schedules 3000ms retry), then end call (stopVideo)
    const callB = { call_id: "302", thread_id: "222", peer: "Peer V2", type: "video", status: "answered", answered_at: 200 };
    env.hook.S.call = callB;
    env.hook.startVideo(callB);
    assert.equal(typeof el.onerror, "function");
    el.onerror();

    const retryTimersBeforeStop = [...env.timers.values()].filter((t) => t.ms === 3000);
    assert.equal(retryTimersBeforeStop.length, 1, "expected 3000ms stream retry timer on first error");

    env.hook.S.call = null;
    env.hook.render(); // calls stopVideo()

    assert.equal(el.onload, null, "stopVideo must clear el.onload");
    assert.equal(el.onerror, null, "stopVideo must clear el.onerror");
    const retryTimersAfterStop = [...env.timers.values()].filter((t) => t.ms === 3000);
    assert.equal(retryTimersAfterStop.length, 0, "stopVideo must cancel pending 3000ms retry timer");
  });

  it("CALL-30: stale refreshMedia/toggleMedia/changeGain from Call A cannot overwrite Call B, and call switch resets busy & gain", async () => {
    const deferred = [];
    const env = makeCallSandbox({
      fetch: (url, init) => {
        const u = String(url);
        if (u.startsWith("/api/contacts")) {
          return Promise.resolve({ ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) });
        }
        if (u === "/api/calls") {
          return Promise.resolve({ ok: true, status: 200, json: async () => ({ active: null, calls: [] }) });
        }
        return new Promise((resolve) => {
          const body = init && init.body ? JSON.parse(init.body) : {};
          deferred.push({ url: u, body, resolve });
        });
      },
    });
    await flushMicrotasks();

    const callA = {
      call_id: "401",
      thread_id: "10",
      peer: "Peer A",
      type: "user",
      status: "answered",
      answered_at: 10,
      media: { settling: false, counters: { rtp_rx: 5 } },
    };
    const callB = {
      call_id: "402",
      thread_id: "20",
      peer: "Peer B",
      type: "user",
      status: "answered",
      answered_at: 20,
      media: { settling: false, counters: { rtp_rx: 5 } },
    };

    // Start Call A -> triggers refreshMedia() for Call A (deferred[0])
    env.hook.S.call = callA;
    env.hook.render();
    assert.equal(deferred.length, 1);
    assert.equal(deferred[0].body.action, "status");

    // Trigger toggleMedia("mic") and changeGain("mic", 10) on Call A
    const toggleP = env.hook.toggleMedia("mic");
    const gainP = env.hook.changeGain("mic", 10);
    assert.equal(env.hook.S.cm.busy, "mic");

    // Switch to Call B before Call A's requests resolve
    env.hook.S.cm.gain = { mic: 180, speaker: 190 }; // simulate non-default gain from Call A
    env.hook.S.call = callB;
    env.hook.render();

    assert.equal(env.hook.S.cm.id, "402");
    assert.equal(env.hook.S.cm.busy, "", "switching calls must reset S.cm.busy");
    assert.deepEqual({ mic: env.hook.S.cm.gain.mic, speaker: env.hook.S.cm.gain.speaker }, { mic: 100, speaker: 100 }, "switching calls must reset S.cm.gain");

    // Resolve Call B's refreshMedia first with Call B's real state
    const callBStatus = deferred.find((d) => String(d.body.call_id) === "402" && d.body.action === "status");
    assert.ok(callBStatus, "expected Call B refreshMedia request");
    callBStatus.resolve({
      ok: true,
      status: 200,
      json: async () => ({ ok: true, mic: { alive: false }, speaker: { alive: true }, video: null, gain: { mic: 110, speaker: 120 } }),
    });
    await flushMicrotasks();
    assert.equal(env.hook.S.cm.mic, false);
    assert.equal(env.hook.S.cm.speaker, true);
    assert.deepEqual({ mic: env.hook.S.cm.gain.mic, speaker: env.hook.S.cm.gain.speaker }, { mic: 110, speaker: 120 });

    // Now set Call B busy="speaker" and resolve stale Call A responses (status, start, gain)
    env.hook.S.cm.busy = "speaker";
    for (const d of deferred.filter((x) => String(x.body.call_id) === "401")) {
      d.resolve({
        ok: true,
        status: 200,
        json: async () => ({ ok: true, mic: { alive: true }, speaker: { alive: false }, video: { alive: true }, gain: { mic: 250, speaker: 260 } }),
      });
    }
    await Promise.all([toggleP, gainP]);
    await flushMicrotasks();

    assert.equal(env.hook.S.cm.id, "402");
    assert.equal(env.hook.S.cm.busy, "speaker", "stale Call A toggleMedia must not clear Call B S.cm.busy");
    assert.equal(env.hook.S.cm.mic, false, "stale Call A must not overwrite Call B S.cm.mic");
    assert.equal(env.hook.S.cm.speaker, true, "stale Call A must not overwrite Call B S.cm.speaker");
    assert.equal(env.hook.S.cm.video, false, "stale Call A must not overwrite Call B S.cm.video");
    assert.deepEqual({ mic: env.hook.S.cm.gain.mic, speaker: env.hook.S.cm.gain.speaker }, { mic: 110, speaker: 120 }, "stale Call A must not overwrite Call B S.cm.gain");
  });

  it("CALL-31: network errors in endCall, answerCall, rejectCall are caught and toast() is shown without unhandled rejection", async () => {
    const env = makeCallSandbox({
      fetch: async (url) => {
        const u = String(url);
        if (u.startsWith("/api/contacts")) {
          return { ok: true, status: 200, json: async () => ({ friends: { rows: [] }, groups: { rows: [] } }) };
        }
        if (u === "/api/calls") {
          return { ok: true, status: 200, json: async () => ({ active: null, calls: [] }) };
        }
        throw new Error("network_down");
      },
    });
    await flushMicrotasks();

    env.hook.S.call = { call_id: "501", thread_id: "99", peer: "Peer N", type: "user", status: "incoming", direction: "in" };
    const toastEl = env.getEl("cw-toast");

    for (const [name, fn] of [
      ["endCall", env.hook.endCall],
      ["answerCall", env.hook.answerCall],
      ["rejectCall", env.hook.rejectCall],
    ]) {
      toastEl.hidden = true;
      toastEl.textContent = "";
      await assert.doesNotReject(fn(), `${name} must not reject on network error`);
      assert.equal(toastEl.hidden, false, `${name} must show toast on network error`);
      assert.ok(toastEl.textContent.length > 0, `${name} must set non-empty toast text`);
    }
  });
});
