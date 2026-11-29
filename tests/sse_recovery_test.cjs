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

test("no url option keeps the old bare path (mọi tài khoản); an explicit url is used as-is, including reconnects", () => {
  {
    const clock = new FakeClock();
    const { FakeEventSource, sources } = eventSources();
    const recovery = controller(clock, FakeEventSource);
    recovery.start();
    assert.equal(sources[0].url, "/api/events");
    recovery.stop();
  }
  {
    const clock = new FakeClock();
    const { FakeEventSource, sources } = eventSources();
    const recovery = controller(clock, FakeEventSource, { url: "/api/events?account=84900000001" });
    recovery.start();
    sources[0].open();
    clock.tick(46000);                 // buộc kết nối lại, phải vẫn mang đúng tài khoản — không rơi về URL trần
    assert.equal(sources.length, 2);
    assert.equal(sources[1].url, "/api/events?account=84900000001");
    recovery.stop();
  }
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

test("TC-VISIBILITY-UNREAD: visibilitychange nối lại SSE + fetch /api/conversations cập nhật badge/title; mark_seen hạ unread ngay", async () => {
  const source = fs.readFileSync("static/zalo/app.js", "utf8");
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  let hidden = true;
  const doc = eventTarget();
  doc.title = "Ralo";
  Object.defineProperty(doc, "hidden", { get: () => hidden, configurable: true });
  const win = eventTarget();
  win.EventSource = FakeEventSource;
  win.ZaloSse = {
    ...sseApi,
    createSseRecovery: (options) => controller(clock, FakeEventSource, options),
  };
  const dots = {
    "dot-chats": { hidden: true, textContent: "" },
    "dot-watch": { hidden: true, textContent: "" },
  };
  const S = {
    tab: "chats", uid: "u1", conv: {}, convReady: false, cur: null,
    sse: false, sseSeen: 0, lastTime: 0, msgs: [], people: new Map(),
  };
  let serverThreads = [
    { thread_type: "user", thread_id: "1", count: 3, incoming_count: 3, unread: 3, name: "An", stranger: false },
    { thread_type: "group", thread_id: "2", count: 2, incoming_count: 2, unread: 2, name: "Nhóm", stranger: false },
  ];
  const calls = [];
  let listRenders = 0;
  let watchRenders = 0;
  let reloaded = 0;
  const context = {
    S, window: win, document: doc, Date: { now: () => clock.now },
    location: { reload: () => { reloaded++; } },
    $: (id) => dots[id],
    rowKey: (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id),
    unreadTotal: () => Object.values(S.conv).reduce((n, c) => n + (c.unread || 0), 0),
    strangerList: () => Object.values(S.conv).filter((c) => c.stranger && c.incoming_count !== 0),
    isRealName: (v, id) => !!String(v || "").trim() && String(v).trim() !== String(id || ""),
    loadPins: async () => {},
    loadCalls: () => {},
    loadFiles: async () => {},
    mergeMsgs: () => false,
    renderMsgs: () => {},
    renderList: () => { listRenders++; },
    renderWatch: () => { watchRenders++; },
    refreshPeople: () => { listRenders++; },
    onMessageEvent: () => {},
    api: async (path) => {
      calls.push(path);
      if (path === "/api/conversations") return { threads: serverThreads.map((t) => ({ ...t })) };
      return { messages: [] };
    },
  };
  const badgeBegin = source.indexOf("function renderBadges() {");
  const badgeEnd = source.indexOf("\n}\n", badgeBegin) + 3;
  const sseBegin = source.indexOf("let sseRecovery = null;");
  const convEnd = source.indexOf("// ---- đăng nhập QR", sseBegin);
  assert.ok(badgeBegin > 0 && badgeEnd > badgeBegin && sseBegin > 0 && convEnd > sseBegin, "trích được renderBadges + connectSse + loadConversations");
  vm.runInNewContext(source.slice(badgeBegin, badgeEnd) + "\n" + source.slice(sseBegin, convEnd), context);

  // 1) Mở SSE lúc tab đang ẩn, sau đó SSE bị đứt (onerror)
  context.connectSse();
  sources[0].open();
  await new Promise((r) => setImmediate(r));
  sources[0].error();
  assert.equal(S.sse, false, "SSE đang đứt khi tab ẩn");

  // Đang ẩn và đang mở hội thoại user|1: loadConversations nền không được xoá nhầm unread khi chưa nhìn màn hình
  S.cur = { type: "user", id: "1" };
  await context.loadConversations();
  assert.equal(S.conv["user|1"].unread, 3, "tab đang ẩn không được tự đặt unread=0 cho hội thoại đang mở");
  assert.equal(doc.title, "(5) Ralo");
  assert.equal(dots["dot-chats"].textContent, "5");
  assert.equal(dots["dot-chats"].hidden, false);

  // 2) Mở lại tab (visibilitychange: hidden=false, không chọn thread để kiểm nguyên tổng 5) -> nối lại SSE + fetch /api/conversations
  S.cur = null;
  calls.length = 0;
  listRenders = 0;
  const beforeSources = sources.length;
  hidden = false;
  doc.dispatch("visibilitychange");
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
  assert.equal(sources.length, beforeSources + 1, "visibilitychange phải nối lại SSE mới");
  assert.equal(active().length, 1, "chỉ còn một kết nối SSE sống");
  assert.ok(calls.includes("/api/conversations"), "visibilitychange phải fetch /api/conversations");
  assert.equal(doc.title, "(5) Ralo", "title hiển thị tổng tin chưa đọc");
  assert.equal(dots["dot-chats"].textContent, "5");
  assert.equal(dots["dot-chats"].hidden, false);
  assert.ok(listRenders >= 1, "danh sách được cập nhật lại");
  assert.equal(reloaded, 0, "không tự location.reload()");

  // 3) Thiết bị khác đọc hội thoại user|1 -> sự kiện SSE mark_seen hạ unread ngay trước cả khi /api/conversations trả về
  let resolveSync;
  const syncPromise = new Promise((r) => { resolveSync = r; });
  serverThreads = [
    { thread_type: "user", thread_id: "1", count: 3, incoming_count: 3, unread: 0, name: "An", stranger: false },
    { thread_type: "group", thread_id: "2", count: 2, incoming_count: 2, unread: 2, name: "Nhóm", stranger: false },
  ];
  const origApi = context.api;
  context.api = async (path) => {
    calls.push(path);
    if (path === "/api/conversations") { await syncPromise; return { threads: serverThreads.map((t) => ({ ...t })) }; }
    return origApi(path);
  };
  calls.length = 0;
  sources.at(-1).open();
  sources.at(-1).emit("mark_seen", JSON.stringify({ thread_type: "user", thread_id: "1" }));
  assert.equal(S.conv["user|1"].unread, 0, "mark_seen phải hạ unread của user|1 về 0 ngay");
  assert.equal(doc.title, "(2) Ralo", "title cập nhật ngay từ (5) xuống (2)");
  assert.equal(dots["dot-chats"].textContent, "2");
  resolveSync();
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));

  // 4) Đọc nốt group|2 -> title về "Ralo" và badge ẩn; payload hỏng không làm văng
  context.api = origApi;
  serverThreads = [
    { thread_type: "user", thread_id: "1", count: 3, incoming_count: 3, unread: 0, name: "An", stranger: false },
    { thread_type: "group", thread_id: "2", count: 2, incoming_count: 2, unread: 0, name: "Nhóm", stranger: false },
  ];
  sources.at(-1).emit("mark_seen", JSON.stringify({ thread_type: "group", thread_id: "2" }));
  assert.equal(doc.title, "Ralo", "hết tin chưa đọc ⇒ bỏ tiền tố (N)");
  assert.equal(dots["dot-chats"].hidden, true, "hết tin chưa đọc ⇒ ẩn dot-chats");
  sources.at(-1).emit("mark_seen", "{broken-json");
  assert.equal(reloaded, 0);
});

test("TC-HEARTBEAT-60S: SSE im 60 s ⇒ tu noi lai va bat dau recover", async () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  let recovered = 0;
  const recovery = controller(clock, FakeEventSource, {
    onRecover: async () => { recovered++; },
  });
  recovery.start();
  sources[0].open();

  // SSE im lặng 60 giây (vượt ngưỡng STALE_MS = 45 s)
  clock.tick(60000);
  await new Promise((r) => setImmediate(r));

  assert.equal(sources.length, 2, "SSE phải tự tạo kết nối mới sau 60s im lặng");
  assert.equal(sources[0].closed, true, "kết nối cũ phải bị đóng");
  assert.equal(active().length, 1, "chỉ duy nhất 1 kết nối SSE đang sống");
  assert.equal(recovered, 1, "phải gọi onRecover để tải bù dữ liệu bị trễ");
  recovery.stop();
});

test("TC-TAB-HIDDEN-WAKE: tab an roi hien ⇒ co tin moi trong luc an duoc tai day du, khong trung, khong nhay", async () => {
  const source = fs.readFileSync("static/zalo/app.js", "utf8");
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  let hidden = false;
  const doc = eventTarget();
  doc.title = "Ralo";
  Object.defineProperty(doc, "hidden", { get: () => hidden, configurable: true });
  const win = eventTarget();
  win.EventSource = FakeEventSource;
  win.ZaloSse = {
    ...sseApi,
    createSseRecovery: (options) => controller(clock, FakeEventSource, options),
  };
  const dots = {
    "dot-chats": { hidden: true, textContent: "" },
    "dot-watch": { hidden: true, textContent: "" },
  };
  const { S, mergeMsgs } = messageMerger();
  S.cur = { type: "user", id: "peer1" };
  S.lastTime = 1000;
  S.people = new Map();
  S.msgs = [{ _id: "m1", id: "m1", _t: 1000, time: 1000, text: "Tin cu", sender_id: "peer1" }];
  S.conv = {
    "user|peer1": { thread_type: "user", thread_id: "peer1", count: 1, unread: 0, name: "Ban" },
  };
  let renders = 0;
  const calls = [];
  const serverMessages = [
    { id: "m1", time: 1000, text: "Tin cu", sender_id: "peer1" },
    { id: "m2", time: 1050, text: "Tin moi 1 trong luc an", sender_id: "peer1" },
    { id: "m3", time: 1100, text: "Tin moi 2 trong luc an", sender_id: "peer1" },
  ];
  const context = {
    S, window: win, document: doc, Date: { now: () => clock.now },
    $: (id) => dots[id],
    rowKey: (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id),
    unreadTotal: () => Object.values(S.conv).reduce((n, c) => n + (c.unread || 0), 0),
    strangerList: () => [],
    isRealName: () => true,
    loadPins: async () => {},
    loadCalls: () => calls.push("calls"),
    loadFiles: async () => calls.push("files"),
    mergeMsgs,
    renderMsgs: () => { renders++; calls.push("render"); },
    renderList: () => calls.push("list"),
    renderWatch: () => {},
    refreshPeople: () => {},
    onMessageEvent: () => {},
    api: async (path) => {
      calls.push(path);
      if (path === "/api/conversations") {
        return { threads: [{ thread_type: "user", thread_id: "peer1", count: 3, incoming_count: 3, unread: 0, name: "Ban" }] };
      }
      if (path.startsWith("/api/thread/peer1/updates")) {
        return { messages: serverMessages.slice(1) };
      }
      return { messages: [] };
    },
  };
  const badgeBegin = source.indexOf("function renderBadges() {");
  const badgeEnd = source.indexOf("\n}\n", badgeBegin) + 3;
  const sseBegin = source.indexOf("let sseRecovery = null;");
  const convEnd = source.indexOf("// ---- đăng nhập QR", sseBegin);
  vm.runInNewContext(source.slice(badgeBegin, badgeEnd) + "\n" + source.slice(sseBegin, convEnd), context);

  // Khởi động SSE khi tab đang mở
  context.connectSse();
  sources[0].open();
  await new Promise((r) => setImmediate(r));

  // 1) Người dùng tắt màn hình / chuyển tab (tab ẩn)
  hidden = true;
  doc.dispatch("visibilitychange");
  // Trong lúc ẩn, SSE bị đứt im lặng (không có error event)
  clock.tick(120000); // 2 phút trôi qua trong lúc tắt màn

  // 2) Người dùng bật sáng màn hình / quay lại tab (tab hiện)
  hidden = false;
  calls.length = 0;
  renders = 0;
  const beforeSources = sources.length;
  doc.dispatch("visibilitychange");
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));

  // Kiểm tra kết nối được làm mới ngay lập tức
  assert.equal(sources.length, beforeSources + 1, "phải nối lại SSE ngay khi tab hiện");
  assert.equal(active().length, 1, "chỉ có duy nhất 1 SSE sống");
  // Khung chat đang mở nhận tin m2, m3 từ con trỏ lastTime-1
  assert.equal(S.msgs.length, 3, "nhận đủ 3 tin nhắn gồm 1 tin cũ + 2 tin mới");
  assert.equal(S.msgs[1]._id, "m2");
  assert.equal(S.msgs[2]._id, "m3");
  assert.equal(S.lastTime, 1100, "con trỏ thời gian cập nhật lên 1100");
  assert.ok(renders >= 1, "tin nhắn được render vào khung");
  assert.ok(calls.includes("/api/thread/peer1/updates?type=user&after=999"), "gọi đúng endpoint updates với after con trỏ");
  assert.ok(calls.includes("/api/conversations"), "danh sách hội thoại được đồng bộ lại");
  assert.equal(doc.title, "Ralo", "hội thoại đang xem nên unread=0 và title không có (N)");
});

test("TC-MARK-SEEN-ZERO: mark_seen tu thiet bi khac ⇒ so chua doc + tieu de tab + badge ve 0 ngay", async () => {
  const source = fs.readFileSync("static/zalo/app.js", "utf8");
  const clock = new FakeClock();
  const { FakeEventSource, sources } = eventSources();
  const doc = eventTarget();
  doc.title = "(4) Zalo";
  doc.hidden = false;
  const win = eventTarget();
  win.EventSource = FakeEventSource;
  win.ZaloSse = {
    ...sseApi,
    createSseRecovery: (options) => controller(clock, FakeEventSource, options),
  };
  const dots = {
    "dot-chats": { hidden: false, textContent: "4" },
    "dot-watch": { hidden: true, textContent: "" },
  };
  let appBadgeValue = null;
  const fakeNav = {
    setAppBadge: async (val) => { appBadgeValue = val; },
    clearAppBadge: async () => { appBadgeValue = 0; },
  };
  const S = {
    tab: "chats", uid: "u1", cur: null, sse: false, sseSeen: 0, lastTime: 0, msgs: [], people: new Map(),
    conv: {
      "user|peer1": { thread_type: "user", thread_id: "peer1", count: 4, unread: 4, name: "Peer 1" },
    },
    convReady: true,
  };
  let listRenders = 0;
  let serverUnread = 4;
  const context = {
    S, window: win, document: doc, navigator: fakeNav, Date: { now: () => clock.now },
    $: (id) => dots[id],
    rowKey: (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id),
    unreadTotal: () => Object.values(S.conv).reduce((n, c) => n + (c.unread || 0), 0),
    strangerList: () => [],
    isRealName: () => true,
    loadPins: async () => {},
    loadCalls: () => {},
    loadFiles: async () => {},
    mergeMsgs: () => false,
    renderMsgs: () => {},
    renderList: () => { listRenders++; },
    renderWatch: () => {},
    refreshPeople: () => { listRenders++; },
    onMessageEvent: () => {},
    api: async (path) => {
      if (path === "/api/conversations") {
        return { threads: [{ thread_type: "user", thread_id: "peer1", count: 4, unread: serverUnread, name: "Peer 1" }] };
      }
      return { messages: [] };
    },
  };
  const badgeBegin = source.indexOf("function renderBadges() {");
  const badgeEnd = source.indexOf("\n}\n", badgeBegin) + 3;
  const sseBegin = source.indexOf("let sseRecovery = null;");
  const convEnd = source.indexOf("// ---- đăng nhập QR", sseBegin);
  vm.runInNewContext(source.slice(badgeBegin, badgeEnd) + "\n" + source.slice(sseBegin, convEnd), context);

  context.connectSse();
  sources[0].open();
  await new Promise((r) => setImmediate(r));

  assert.equal(S.conv["user|peer1"].unread, 4);
  assert.equal(doc.title, "(4) Ralo");
  assert.equal(dots["dot-chats"].hidden, false);
  assert.equal(dots["dot-chats"].textContent, "4");

  // Thiết bị khác đọc tin: server phát mark_seen
  serverUnread = 0;
  sources[0].emit("mark_seen", JSON.stringify({ thread_type: "user", thread_id: "peer1", unread: 0 }));

  assert.equal(S.conv["user|peer1"].unread, 0, "unread phải về 0 ngay khi nhận sự kiện mark_seen");
  assert.equal(doc.title, "Ralo", "tiêu đề tab không còn (4)");
  assert.equal(dots["dot-chats"].hidden, true, "chấm đỏ badge tab chats ẩn đi");
  assert.equal(appBadgeValue, 0, "app badge hệ thống được xoá về 0");
  assert.ok(listRenders >= 1, "danh sách chat được render lại");
});

test("stream cut (onerror) auto-reconnects with backoff and calls onRecover only on reconnect onopen", async () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  const openFlags = [];
  let recovered = 0;
  const recovery = controller(clock, FakeEventSource, {
    onOpen: (reconnected) => openFlags.push(reconnected),
    onRecover: async () => { recovered++; },
  });

  recovery.start();
  sources[0].open();
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(openFlags, [false]);
  assert.equal(recovered, 0, "initial onopen must not trigger onRecover");

  sources[0].error();
  assert.equal(sources[0].closed, true);
  assert.equal(recovery.connected, false);
  assert.equal(recovery.isStale(), false);

  clock.tick(1000);
  assert.equal(sources.length, 2);
  assert.equal(recovered, 0, "onRecover waits until reconnected stream opens");

  sources[1].open();
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(openFlags, [false, true]);
  assert.equal(recovered, 1, "reconnected onopen must trigger onRecover");
  assert.equal(active().length, 1);
  recovery.stop();
});

test("full exponential backoff progression (1s -> 2s -> 5s -> 10s -> 15s -> 30s -> 30s) resets after onopen", () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources } = eventSources();
  const recovery = controller(clock, FakeEventSource);
  recovery.start();

  const delays = [1000, 2000, 5000, 10000, 15000, 30000, 30000];
  for (let i = 0; i < delays.length; i++) {
    const before = sources.length;
    sources[before - 1].error();
    clock.tick(delays[i] - 1);
    assert.equal(sources.length, before, `step ${i} must wait full ${delays[i]}ms`);
    clock.tick(1);
    assert.equal(sources.length, before + 1, `step ${i} must reconnect at ${delays[i]}ms`);
  }

  sources.at(-1).open();
  const afterOpenCount = sources.length;
  sources.at(-1).error();
  clock.tick(999);
  assert.equal(sources.length, afterOpenCount);
  clock.tick(1);
  assert.equal(sources.length, afterOpenCount + 1, "backoff must reset to 1s after successful onopen");
  recovery.stop();
});

test("hung CONNECTING stream times out after 20s, retries with backoff, and recovers on onopen", async () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  const openFlags = [];
  let recovered = 0;
  const recovery = controller(clock, FakeEventSource, {
    onOpen: (reconnected) => openFlags.push(reconnected),
    onRecover: async () => { recovered++; },
  });

  recovery.start();
  assert.equal(sources.length, 1);
  assert.equal(recovery.isStale(), false);

  clock.tick(19999);
  assert.equal(sources.length, 1);
  assert.equal(sources[0].closed, false);

  clock.tick(1);
  assert.equal(sources[0].closed, true, "hung CONNECTING stream must close at 20s");
  assert.equal(sources.length, 1, "retry waits for 1s backoff after connect timeout");

  clock.tick(1000);
  assert.equal(sources.length, 2);
  sources[1].open();
  await new Promise((r) => setImmediate(r));

  assert.deepEqual(openFlags, [true]);
  assert.equal(recovered, 1);
  assert.equal(active().length, 1);
  recovery.stop();
});

test("silently closed EventSource (readyState === 2 while opened) is detected by watchdog and isStale()", async () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  let recovered = 0;
  const recovery = controller(clock, FakeEventSource, {
    onRecover: async () => { recovered++; },
  });

  recovery.start();
  sources[0].open();
  assert.equal(recovery.connected, true);
  assert.equal(recovery.isStale(), false);

  sources[0].readyState = 2;
  assert.equal(recovery.isStale(), true, "isStale() must detect readyState === 2");

  clock.tick(10000);
  await new Promise((r) => setImmediate(r));

  assert.equal(sources.length, 2, "watchdog must reconnect silently closed EventSource");
  assert.equal(sources[0].closed, true);
  assert.equal(active().length, 1);
  assert.equal(recovered, 1);
  recovery.stop();
});

test("new EventSource throwing synchronously schedules retry and recovers when next attempt opens", async () => {
  const clock = new FakeClock();
  const { FakeEventSource, sources } = eventSources();
  let attempts = 0;
  class FlakyEventSource extends FakeEventSource {
    constructor(url) {
      attempts++;
      if (attempts === 1) throw new Error("network down");
      super(url);
    }
  }
  const openFlags = [];
  let recovered = 0;
  const recovery = controller(clock, FlakyEventSource, {
    onOpen: (reconnected) => openFlags.push(reconnected),
    onRecover: async () => { recovered++; },
  });

  recovery.start();
  assert.equal(attempts, 1);
  assert.equal(sources.length, 0);

  clock.tick(2000);
  assert.equal(recovery.isStale(), false, "retry already fired at 1000ms and created sources[0]");
  assert.equal(attempts, 2);
  assert.equal(sources.length, 1);

  sources[0].open();
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(openFlags, [true]);
  assert.equal(recovered, 1);
  recovery.stop();
});

test("production app.js wiring: onerror reconnect catches up missed messages, conversations, and calls", async () => {
  const source = fs.readFileSync("static/zalo/app.js", "utf8");
  const clock = new FakeClock();
  const { FakeEventSource, sources, active } = eventSources();
  const doc = eventTarget();
  doc.title = "Ralo";
  doc.hidden = false;
  const win = eventTarget();
  win.EventSource = FakeEventSource;
  win.ZaloSse = {
    ...sseApi,
    createSseRecovery: (options) => controller(clock, FakeEventSource, options),
  };
  const dots = {
    "dot-chats": { hidden: true, textContent: "" },
    "dot-watch": { hidden: true, textContent: "" },
  };
  const { S, mergeMsgs } = messageMerger();
  S.cur = { type: "user", id: "peer1" };
  S.lastTime = 1000;
  S.people = new Map();
  S.msgs = [{ _id: "m1", id: "m1", _t: 1000, time: 1000, text: "Tin cu", sender_id: "peer1" }];
  S.conv = {
    "user|peer1": { thread_type: "user", thread_id: "peer1", count: 1, unread: 0, name: "Ban" },
  };
  const calls = [];
  const context = {
    S, window: win, document: doc, Date: { now: () => clock.now },
    $: (id) => dots[id],
    rowKey: (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id),
    unreadTotal: () => Object.values(S.conv).reduce((n, c) => n + (c.unread || 0), 0),
    strangerList: () => [],
    isRealName: () => true,
    loadPins: async () => {},
    loadCalls: () => calls.push("calls"),
    loadFiles: async () => calls.push("files"),
    mergeMsgs,
    renderMsgs: () => calls.push("render"),
    renderList: () => calls.push("list"),
    renderWatch: () => {},
    refreshPeople: () => {},
    onMessageEvent: () => {},
    api: async (path) => {
      calls.push(path);
      if (path === "/api/conversations") {
        return { threads: [{ thread_type: "user", thread_id: "peer1", count: 2, incoming_count: 2, unread: 0, name: "Ban" }] };
      }
      if (path.startsWith("/api/thread/peer1/updates")) {
        return { messages: [{ id: "m2", time: 1050, text: "Tin lo mat khi dut SSE", sender_id: "peer1" }] };
      }
      return { messages: [] };
    },
  };
  const badgeBegin = source.indexOf("function renderBadges() {");
  const badgeEnd = source.indexOf("\n}\n", badgeBegin) + 3;
  const sseBegin = source.indexOf("let sseRecovery = null;");
  const convEnd = source.indexOf("// ---- đăng nhập QR", sseBegin);
  vm.runInNewContext(source.slice(badgeBegin, badgeEnd) + "\n" + source.slice(sseBegin, convEnd), context);

  context.connectSse();
  sources[0].open();
  await new Promise((r) => setImmediate(r));
  assert.equal(S.sse, true);

  sources[0].error();
  assert.equal(S.sse, false);
  calls.length = 0;

  clock.tick(1000);
  assert.equal(sources.length, 2);
  sources[1].open();
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));

  assert.equal(S.sse, true);
  assert.equal(active().length, 1);
  assert.equal(calls.filter((c) => c === "/api/conversations").length, 1, "must reload conversations once after reconnect");
  assert.ok(calls.includes("/api/thread/peer1/updates?type=user&after=999"), "must catch up missed messages");
  assert.ok(calls.includes("calls"), "must reload calls after reconnect");
  assert.equal(S.msgs.length, 2);
  assert.equal(S.msgs[1]._id, "m2");
});
