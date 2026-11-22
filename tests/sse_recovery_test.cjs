const assert = require("node:assert/strict");
const fs = require("node:fs");
const { test } = require("node:test");
const vm = require("node:vm");
let sseApi = require("../static/zalo/sse.js");
// Chạy cùng bộ test trên bản đột biến trong bộ nhớ, không sửa mã đang được build.
if (process.env.ZALO_SSE_MUTATION === "disable-watchdog") {
  const source = fs.readFileSync("static/zalo/sse.js", "utf8");
  const mutated = source.replace("if (!opened || stopped) return;", "if (!opened || stopped || true) return;");
  assert.notEqual(mutated, source, "watchdog mutation must change the implementation");
  const context = { module: { exports: {} }, setTimeout, clearTimeout };
  vm.runInNewContext(mutated, context);
  sseApi = context.module.exports;
}
const { createSseRecovery, bindResumeEvents, catchUpThread } = sseApi;

class FakeClock {
  constructor() { this.now = 0; this.nextId = 1; this.tasks = new Map(); }
  setTimeout = (fn, delay) => {
    const id = this.nextId++;
    this.tasks.set(id, { at: this.now + delay, fn, interval: 0 });
    return id;
  };
  clearTimeout = (id) => this.tasks.delete(id);
  tick(ms) {
    const end = this.now + ms;
    while (true) {
      let nextId = 0, next = null;
      for (const [id, task] of this.tasks) {
        if (task.at <= end && (!next || task.at < next.at)) { nextId = id; next = task; }
      }
      if (!next) break;
      this.now = next.at;
      this.tasks.delete(nextId);
      next.fn();
    }
    this.now = end;
  }
}

function eventSources() {
  const sources = [];
  let maxOpen = 0;
  class FakeEventSource {
    constructor(url) {
      this.url = url; this.listeners = {}; this.closed = false; sources.push(this);
      maxOpen = Math.max(maxOpen, sources.filter((source) => !source.closed).length);
    }
    addEventListener(name, fn) { this.listeners[name] = fn; }
    emit(name, data = "") { this.listeners[name]?.({ data }); }
    open() { this.onopen?.(); }
    error() { this.onerror?.(); }
    close() { this.closed = true; }
  }
  return { FakeEventSource, sources, active: () => sources.filter((source) => !source.closed), maxOpen: () => maxOpen };
}

function eventTarget() {
  const listeners = {};
  return {
    addEventListener(name, listener) { (listeners[name] ||= []).push(listener); },
    dispatch(name) { for (const listener of listeners[name] || []) listener(); },
  };
}

function messageMerger() {
  const source = fs.readFileSync("static/zalo/app.js", "utf8");
  const start = source.indexOf("function normMsg(m) {");
  const end = source.indexOf("async function loadHistory()", start);
  const context = { S: { uid: "", msgs: [], lastTime: 0 }, albumOf: () => null };
  vm.runInNewContext(source.slice(start, end), context);
  return { S: context.S, mergeMsgs: context.mergeMsgs };
}

function controller(clock, FakeEventSource, options = {}) {
  return createSseRecovery({
    EventSource: FakeEventSource,
    now: () => clock.now,
    setTimeout: clock.setTimeout,
    clearTimeout: clock.clearTimeout,
    isVisible: () => true,
    ...options,
  });
}

test("reconnects exactly once after 46 seconds without a visible SSE event", () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  const recovery = controller(clock, FakeEventSource);
  recovery.start();
  sources[0].open();

  clock.tick(46000);

  assert.equal(sources.length, 2);
  assert.equal(sources[0].closed, true);
  assert.equal(active().length, 1);
  recovery.stop();
});

test("regular ping events keep SSE alive", () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  const recovery = controller(clock, FakeEventSource);
  recovery.start();
  sources[0].open();

  for (let i = 0; i < 4; i++) {
    clock.tick(15000);
    sources[0].emit("ping");
  }
  clock.tick(10000);

  assert.equal(sources.length, 1);
  assert.equal(active().length, 1);
  recovery.stop();
});

test("failed streams retry after 1, then 2, then 5 seconds", () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources } = eventSources();
  const recovery = controller(clock, FakeEventSource);
  recovery.start();

  sources[0].error();
  clock.tick(999);
  assert.equal(sources.length, 1);
  clock.tick(1);
  assert.equal(sources.length, 2);
  sources[1].error();
  clock.tick(1999);
  assert.equal(sources.length, 2);
  clock.tick(1);
  assert.equal(sources.length, 3);
  sources[2].error();
  clock.tick(4999);
  assert.equal(sources.length, 3);
  clock.tick(1);
  assert.equal(sources.length, 4);
  recovery.stop();
});

test("wake recovery reloads conversations, catches up after lastTime - 1 and loads calls", async () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources } = eventSources();
  let visible = false;
  const doc = eventTarget();
  Object.defineProperty(doc, "hidden", { get: () => !visible });
  const win = eventTarget();
  let current = { type: "group", id: "thread/7" };
  const { S, mergeMsgs } = messageMerger();
  S.lastTime = 1234;
  const operations = [];
  const recovery = controller(clock, FakeEventSource, {
    isVisible: () => visible,
    onRecover: async () => {
      operations.push("conversations");
      await catchUpThread({
        current: () => current,
        lastTime: () => S.lastTime,
        api: async (path) => { operations.push(path); return { messages: [{ id: "message-1", time: 1235, sender_id: "peer" }] }; },
        mergeMsgs,
        loadFiles: async () => operations.push("files"),
        renderMsgs: () => operations.push("render"),
      });
      operations.push("calls");
    },
    listeners: { message: (event) => mergeMsgs([JSON.parse(event.data).msg]) },
  });
  bindResumeEvents(doc, win, () => recovery);
  recovery.start();
  sources[0].open();
  clock.tick(300000);
  assert.equal(sources.length, 1);

  visible = true;
  doc.dispatch("visibilitychange");
  await new Promise((resolve) => setImmediate(resolve));
  sources[1].emit("message", JSON.stringify({ msg: { id: "message-1", time: 1235, sender_id: "peer" } }));

  assert.equal(sources.length, 2);
  assert.equal(sources[0].closed, true);
  assert.equal(S.msgs.filter((message) => message._id === "message-1").length, 1);
  assert.deepEqual(operations, [
    "conversations",
    "/api/thread/thread%2F7/updates?type=group&after=1233",
    "render",
    "files",
    "render",
    "calls",
  ]);
  recovery.stop();
});

test("catch-up renders messages before slow file metadata and ignores a switched thread", async () => {
  let current = { type: "user", id: "peer" };
  let finishFiles;
  const files = new Promise((resolve) => { finishFiles = resolve; });
  const { S, mergeMsgs } = messageMerger();
  let renders = 0;
  const caughtUp = catchUpThread({
    current: () => current,
    lastTime: () => S.lastTime,
    api: async () => ({ messages: [{ id: "new-message", time: 20 }] }),
    mergeMsgs,
    loadFiles: () => files,
    renderMsgs: () => { renders++; },
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(S.msgs.length, 1);
  assert.equal(renders, 1, "message must be visible while file metadata is pending");
  current = { type: "user", id: "another-peer" };
  finishFiles();
  await caughtUp;
  assert.equal(renders, 1, "old catch-up must not render a different thread");
});

test("catch-up renders a server echo replacing a pending message with no change in count", async () => {
  const thread = { type: "user", id: "peer" };
  const { S, mergeMsgs } = messageMerger();
  mergeMsgs([{ id: "pending", client_id: "client-id", sender_id: "me", time: 10 }]);
  let renders = 0;
  const changed = await catchUpThread({
    current: () => thread,
    lastTime: () => S.lastTime,
    api: async () => ({ messages: [{ id: "server-id", direction: "out", time: 20, raw: { cliMsgId: "client-id" } }] }),
    mergeMsgs,
    loadFiles: async () => {},
    renderMsgs: () => { renders++; },
  });
  assert.equal(changed, true);
  assert.equal(S.msgs.length, 1);
  assert.equal(S.msgs[0]._id, "server-id");
  assert.equal(renders, 2);
});

test("production resume wiring refreshes immediately for each wake event and polling backs up stale SSE", async () => {
  const source = fs.readFileSync("static/zalo/app.js", "utf8");
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  const doc = eventTarget();
  doc.hidden = false;
  const win = eventTarget();
  win.EventSource = FakeEventSource;
  win.ZaloSse = {
    ...sseApi,
    createSseRecovery: (options) => controller(clock, FakeEventSource, options),
  };
  const { S, mergeMsgs } = messageMerger();
  Object.assign(S, { cur: { type: "user", id: "peer" }, tab: "chats", sse: false, sseSeen: 0 });
  const operations = [];
  let poll;
  const context = {
    S, window: win, document: doc, Date: { now: () => clock.now },
    setInterval: (fn, ms) => { assert.equal(ms, 3000); poll = fn; return 1; },
    clearInterval: () => {},
    typeParam: () => "user",
    api: async (path) => { operations.push(path); return { messages: [{ id: "wake-message", time: 30 }] }; },
    mergeMsgs,
    loadFiles: async () => {}, renderMsgs: () => operations.push("render"),
    renderList: () => {},
    loadConversations: () => operations.push("conversations"),
    loadCalls: () => operations.push("calls"),
    onMessageEvent: (event) => mergeMsgs([event.msg]),
  };
  const begin = source.indexOf("let sseRecovery = null;");
  const end = source.indexOf("async function loadConversations()", begin);
  vm.runInNewContext(source.slice(begin, end), context);
  const pollBegin = source.indexOf("function stopPoll()");
  const pollEnd = source.indexOf("const downloadUrl", pollBegin);
  vm.runInNewContext(source.slice(pollBegin, pollEnd), context);
  context.connectSse();
  sources[0].open();
  context.startPoll();
  operations.length = 0;
  await poll();
  assert.equal(operations.length, 0, "fresh SSE suppresses fallback polling");
  clock.tick(21000);
  await poll();
  assert.ok(operations.includes("/api/thread/peer/updates?type=user&after=0"));

  for (const [target, event] of [[doc, "visibilitychange"], [win, "focus"], [win, "online"], [win, "pageshow"]]) {
    operations.length = 0;
    const before = sources.length;
    target.dispatch(event);
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(sources.length, before + 1, event);
    assert.equal(active().length, 1, event);
    assert.ok(operations.includes("conversations"), event);
    assert.ok(operations.includes("calls"), event);
    assert.ok(operations.includes("/api/thread/peer/updates?type=user&after=29"), event);
  }
  sources.at(-1).emit("message", JSON.stringify({ msg: { id: "wake-message", time: 30 } }));
  assert.equal(S.msgs.length, 1);
});

test("twenty immediate focus recoveries never leave more than one SSE open", () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources, active, maxOpen } = eventSources();
  const doc = eventTarget();
  Object.defineProperty(doc, "hidden", { value: false });
  const win = eventTarget();
  const recovery = controller(clock, FakeEventSource);
  bindResumeEvents(doc, win, () => recovery);
  recovery.start();
  sources[0].open();

  for (let i = 0; i < 20; i++) win.dispatch("focus");

  assert.equal(active().length, 1);
  assert.equal(maxOpen(), 1, "old SSE must close before creating the next one");
  recovery.stop();
});
