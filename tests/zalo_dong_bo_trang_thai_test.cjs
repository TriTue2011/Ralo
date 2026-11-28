// Kiểm thử đồng bộ trạng thái với điện thoại (cuộc gọi, đã đọc, rời nhóm, tin ghim lỗi)
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");

function makeDom() {
  class El {
    constructor(tag) {
      this.tagName = tag.toUpperCase();
      this.children = [];
      this.attributes = {};
      this.dataset = {};
      this.style = {};
      this.hidden = false;
      this.disabled = false;
      this._classes = new Set();
    }
    setAttribute(k, v) { this.attributes[k] = String(v); if (k === "id") this.id = v; }
    getAttribute(k) { return this.attributes[k] ?? null; }
    get classList() {
      return {
        add: (...c) => c.forEach((x) => x && this._classes.add(x)),
        remove: (...c) => c.forEach((x) => this._classes.delete(x)),
        contains: (c) => this._classes.has(c),
      };
    }
    set textContent(v) { this.children = [{ nodeType: 3, textContent: String(v) }]; }
    get textContent() { return this.children.map((c) => c.textContent || "").join(""); }
    append(...nodes) {
      for (const n of nodes) {
        if (n == null || n === false) continue;
        this.children.push(n.nodeType ? n : { nodeType: 3, textContent: String(n) });
      }
    }
    prepend(...nodes) {
      for (let i = nodes.length - 1; i >= 0; i--) {
        const n = nodes[i];
        if (n == null || n === false) continue;
        this.children.unshift(n.nodeType ? n : { nodeType: 3, textContent: String(n) });
      }
    }
    replaceChildren(...nodes) { this.children = []; this.append(...nodes); }
    addEventListener() {}
    after() {}
    get nodeType() { return 1; }
  }
  const byId = new Map();
  const doc = {
    title: "Ralo",
    hidden: false,
    body: new El("body"),
    createElement: (tag) => new El(tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
    getElementById: (id) => {
      if (!byId.has(id)) {
        const el = new El("div");
        el.id = id;
        byId.set(id, el);
      }
      return byId.get(id);
    },
    querySelector: () => null,
    addEventListener: () => {},
  };
  for (const id of ["callcard", "dot-calls", "dot-chats", "dot-watch", "btn-call", "btn-video", "list", "vidwin", "pane-chat"]) {
    doc.getElementById(id);
  }
  return doc;
}

function eventSources() {
  const sources = [];
  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; this.closed = false; sources.push(this); }
    addEventListener(name, fn) { this.listeners[name] = fn; }
    emit(name, data = "") { this.listeners[name]?.({ data }); }
    open() { this.onopen?.(); }
    error() { this.onerror?.(); }
    close() { this.closed = true; }
  }
  return { FakeEventSource, sources };
}

function extractSlices() {
  const hStart = appSrc.indexOf("function h(tag, props, ...kids)");
  const hEnd = appSrc.indexOf("// replaceChildren(null)", hStart);
  const putLine = appSrc.slice(hEnd, appSrc.indexOf("\n", appSrc.indexOf("const put =", hEnd)) + 1);
  const hBlock = appSrc.slice(hStart, hEnd) + "\n" + putLine;

  const pinStart = appSrc.indexOf("// ---- Thanh tin ghim trên cùng khung chat nhóm");
  const pinEnd = appSrc.indexOf("// Ảnh nhiều tấm gửi một lúc (album)");

  const endReasonStart = appSrc.indexOf("const END_REASON =");
  const loadCallsEnd = appSrc.indexOf("// ---- Chọn thiết bị khi GỌI ĐI", endReasonStart);

  const renderCallStart = appSrc.indexOf("function renderCallCard()");
  const renderCallEnd = appSrc.indexOf("function callPill(", renderCallStart);

  const badgeStart = appSrc.indexOf("function renderBadges()");
  const badgeEnd = appSrc.indexOf("\n}\n", badgeStart) + 3;

  const sseStart = appSrc.indexOf("let sseRecovery = null;");
  const convEnd = appSrc.indexOf("// ---- đăng nhập QR", sseStart);

  assert.ok(hStart > 0 && pinStart > 0 && pinEnd > pinStart);
  assert.ok(endReasonStart > 0 && loadCallsEnd > endReasonStart);
  assert.ok(renderCallStart > 0 && renderCallEnd > renderCallStart);
  assert.ok(badgeStart > 0 && badgeEnd > badgeStart && sseStart > 0 && convEnd > sseStart);

  return {
    hBlock,
    pinBlock: appSrc.slice(pinStart, pinEnd),
    callsBlock: appSrc.slice(endReasonStart, loadCallsEnd),
    renderCallBlock: appSrc.slice(renderCallStart, renderCallEnd),
    sseConvBlock: appSrc.slice(badgeStart, badgeEnd) + "\n" + appSrc.slice(sseStart, convEnd),
  };
}

function buildRuntime({ customApi, mutate } = {}) {
  const doc = makeDom();
  const { FakeEventSource, sources } = eventSources();
  const toasts = [];
  const panes = [];
  let nowMs = 1_700_000_000_000;
  const intervals = [];
  const win = { EventSource: FakeEventSource, addEventListener: () => {} };
  const fakeSetTimeout = (fn, ms) => { const t = setTimeout(fn, ms); if (t.unref) t.unref(); return t; };
  const fakeClearTimeout = (t) => clearTimeout(t);
  const sseMod = { exports: {} };
  vm.runInNewContext(sseSrc, { module: sseMod, setTimeout: fakeSetTimeout, clearTimeout: fakeClearTimeout, window: win });
  win.ZaloSse = sseMod.exports;

  const S = {
    tab: "chats",
    uid: "9100000000000002936",
    cur: null,
    msgs: [],
    groups: [],
    friends: [],
    conv: {},
    convReady: true,
    sse: false,
    sseSeen: 0,
    lastTime: 0,
    people: new Map(),
    removedThreads: new Set(),
    calls: { active: null, calls: [] },
    cm: {},
    info: false,
    ringId: "",
  };

  const slices = extractSlices();
  let code = [
    slices.hBlock,
    slices.pinBlock,
    slices.callsBlock,
    slices.renderCallBlock,
    slices.sseConvBlock,
  ].join("\n");
  if (mutate) code = mutate(code);

  const context = {
    S,
    document: doc,
    window: win,
    Date: { now: () => nowMs },
    navigator: {},
    CSS: { escape: (s) => s },
    setTimeout: fakeSetTimeout,
    clearTimeout: fakeClearTimeout,
    setInterval: (fn, ms) => { intervals.push({ fn, ms }); return intervals.length; },
    clearInterval: () => {},
    $: (id) => doc.getElementById(id),
    rowKey: (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id),
    rowOf: () => null,
    unreadTotal: () => Object.values(S.conv).reduce((n, c) => n + (c.unread || 0), 0),
    strangerList: () => Object.values(S.conv).filter((c) => c.stranger && c.incoming_count !== 0),
    isRealName: (v, id) => !!String(v || "").trim() && String(v).trim() !== String(id || ""),
    peerName: (c) => (c && c.peer) || "phong",
    avatar: () => doc.createElement("div"),
    svg: () => doc.createElement("span"),
    fmtDur: (s) => Math.max(0, Math.floor(s)) + "s",
    beep: () => {},
    toast: (msg) => toasts.push(msg),
    showPane: (p) => panes.push(p),
    stopPoll: () => {},
    stopBrowserMic: () => {},
    stopBrowserCam: () => {},
    stopListen: () => {},
    showVideoWin: () => {},
    ccHideT: 0,
    loadPins: async () => {},
    loadFiles: async () => {},
    mergeMsgs: () => false,
    renderMsgs: () => {},
    renderList: () => { context.listRenders += 1; },
    renderWatch: () => {},
    renderCallsPage: () => {},
    renderCallRows: () => {},
    refreshPeople: () => {},
    syncInfo: () => {},
    onMessageEvent: () => {},
    typeParam: () => "group",
    listRenders: 0,
    api: customApi || (async () => ({ ok: true })),
  };
  vm.runInNewContext(code, context);
  return {
    doc,
    S,
    context,
    sources,
    toasts,
    panes,
    intervals,
    setNowMs: (v) => { nowMs = v; },
  };
}

test("1. Cuộc gọi đến đóng ngay khi SSE call báo điện thoại đã nghe/tắt, và tự đóng sau hạn chót an toàn 60s (+ đột biến)", async () => {
  let serverCalls = {
    active: { call_id: "901", direction: "in", status: "incoming", type: "user", thread_id: "u-phong", peer: "phong", started_at: 1_700_000_000, answer_wait: 0 },
    calls: [],
  };
  const rt = buildRuntime({
    customApi: async (p) => {
      if (p === "/api/calls") return serverCalls;
      if (p === "/api/conversations") return { threads: [] };
      return { ok: true };
    },
  });
  rt.context.connectSse();
  rt.sources[0].open();
  await rt.context.loadCalls();
  assert.equal(rt.doc.getElementById("callcard").hidden, false, "hộp cuộc gọi đến đang hiện");
  assert.match(rt.doc.getElementById("callcard").textContent, /phong/);

  // Điện thoại nghe/tắt -> server phát SSE "call" -> UI gọi loadCalls() và đóng thẻ + hiện toast đúng lý do
  serverCalls = {
    active: null,
    calls: [{ call_id: "901", direction: "in", status: "ended", detail: "answered_elsewhere", peer: "phong" }],
  };
  rt.sources[0].emit("call", "{}");
  await new Promise((r) => setImmediate(r));
  assert.equal(rt.doc.getElementById("callcard").hidden, true, "hộp cuộc gọi phải đóng sau SSE call");
  assert.ok(rt.toasts.some((t) => t.includes("Đã nghe ở thiết bị khác")), rt.toasts.join(" | "));

  // Hạn chót an toàn 60s khi không có cập nhật SSE
  rt.S.calls.active = { call_id: "902", direction: "in", status: "incoming", type: "user", thread_id: "u-phong", peer: "phong", started_at: 1_700_000_000 };
  rt.context.renderCallCard();
  assert.equal(rt.doc.getElementById("callcard").hidden, false);
  assert.equal(rt.context.checkIncomingCallStale(1_700_000_030), false, "chưa tới 60s chưa đóng");
  assert.equal(rt.context.checkIncomingCallStale(1_700_000_061), true, "quá 60s phải đóng hộp cuộc gọi treo");
  assert.equal(rt.doc.getElementById("callcard").hidden, true);

  // Đột biến: bỏ checkIncomingCallStale ⇒ cuộc gọi treo 61s vẫn nằm mãi
  const mut = buildRuntime({
    mutate: (c) => c.replace("if (!started || now - started < INCOMING_CALL_TIMEOUT_S) return false;", "return false;"),
  });
  mut.S.calls.active = { call_id: "903", direction: "in", status: "incoming", type: "user", thread_id: "u-phong", peer: "phong", started_at: 1_700_000_000 };
  mut.context.renderCallCard();
  assert.equal(mut.context.checkIncomingCallStale(1_700_000_061), false);
  assert.equal(mut.doc.getElementById("callcard").hidden, false, "đột biến bỏ hạn chót khiến thẻ vẫn mở");
});

test("2. Đã đọc ở thiết bị khác: SSE mark_seen hạ 99+ và 47 xuống 0 ngay cả khi API chậm (+ đột biến)", async () => {
  let resolveConvs;
  const rt = buildRuntime({
    customApi: async (p) => {
      if (p === "/api/conversations") return new Promise((r) => { resolveConvs = r; });
      return { ok: true };
    },
  });
  rt.S.conv = {
    "group|4658": { thread_type: "group", thread_id: "4658", count: 150, unread: 105, name: "Nhóm 99+" },
    "user|8": { thread_type: "user", thread_id: "8", count: 50, unread: 47, name: "Khách 47" },
  };
  rt.context.renderBadges();
  assert.equal(rt.doc.getElementById("dot-chats").textContent, "99+");
  assert.equal(rt.doc.title, "(152) Ralo");

  rt.context.connectSse();
  rt.sources[0].open();
  await new Promise((r) => setImmediate(r));
  rt.sources[0].emit("mark_seen", JSON.stringify({ thread_type: "group", thread_id: "4658", unread: 0 }));
  assert.equal(rt.S.conv["group|4658"].unread, 0);
  assert.equal(rt.doc.getElementById("dot-chats").textContent, "47");
  assert.equal(rt.doc.title, "(47) Ralo");

  rt.sources[0].emit("mark_seen", JSON.stringify({ thread_type: "user", thread_id: "8", unread: 0 }));
  assert.equal(rt.S.conv["user|8"].unread, 0);
  assert.equal(rt.doc.getElementById("dot-chats").hidden, true);
  assert.equal(rt.doc.title, "Ralo");
  resolveConvs({ threads: [] });

  // Đột biến: bỏ handler mark_seen ⇒ số chưa đọc vẫn là 152
  const mut = buildRuntime({
    mutate: (c) => c.replace("mark_seen: (e) => {", "mark_seen_disabled: (e) => {"),
  });
  mut.S.conv = { "group|4658": { thread_type: "group", thread_id: "4658", count: 150, unread: 105 } };
  mut.context.connectSse();
  mut.sources[0].open();
  mut.sources[0].emit("mark_seen", JSON.stringify({ thread_type: "group", thread_id: "4658", unread: 0 }));
  assert.equal(mut.S.conv["group|4658"].unread, 105, "đột biến bỏ mark_seen khiến unread giữ nguyên 105");
});

test("3. Rời nhóm / bị xoá: SSE thread_removed & group_event gỡ nhóm khỏi danh sách, loadConversations không hồi sinh (+ đột biến)", async () => {
  const serverThreads = [
    { thread_type: "group", thread_id: "111", count: 5, unread: 0, name: "Nhóm còn ở lại" },
  ];
  const rt = buildRuntime({
    customApi: async (p) => (p === "/api/conversations" ? { threads: serverThreads } : { ok: true }),
  });
  rt.S.conv = {
    "group|7207174697869896661": { thread_type: "group", thread_id: "7207174697869896661", count: 141, unread: 0, name: "Nhóm Zalo" },
    "group|111": { thread_type: "group", thread_id: "111", count: 5, unread: 0, name: "Nhóm còn ở lại" },
  };
  rt.S.groups = [{ id: "7207174697869896661", type: "group", name: "Nhóm Zalo" }, { id: "111", type: "group", name: "Nhóm còn ở lại" }];
  rt.S.cur = { id: "7207174697869896661", type: "group", name: "Nhóm Zalo" };

  rt.context.connectSse();
  rt.sources[0].open();
  await new Promise((r) => setImmediate(r));

  // Người khác rời nhóm -> KHÔNG xoá nhóm khỏi danh sách
  rt.sources[0].emit("group_event", JSON.stringify({ data: { threadId: "111", act: "leave", data: { updateMembers: [{ id: "someone-else" }] } } }));
  assert.ok(rt.S.conv["group|111"], "người khác rời không làm mất nhóm");

  // Chính mình rời / bị xoá (thread_removed) -> gỡ khỏi S.conv, S.groups, đóng khung chat đang mở
  rt.sources[0].emit("thread_removed", JSON.stringify({ thread_type: "group", thread_id: "7207174697869896661", reason: "leave" }));
  await new Promise((r) => setImmediate(r));
  assert.equal(rt.S.conv["group|7207174697869896661"], undefined, "nhóm đã rời phải biến mất khỏi S.conv");
  assert.equal(rt.S.groups.some((g) => g.id === "7207174697869896661"), false);
  assert.equal(rt.S.cur, null, "đang mở nhóm vừa rời ⇒ đóng khung chat");
  assert.ok(rt.panes.includes("pane-empty"));

  // Kể cả khi từng có _localAt mới, loadConversations() không hồi sinh nhóm đã rời
  rt.S.conv["group|7207174697869896661"] = { thread_type: "group", thread_id: "7207174697869896661", count: 141, _localAt: Date.now() };
  await rt.context.loadConversations();
  assert.equal(rt.S.conv["group|7207174697869896661"], undefined, "loadConversations không được hồi sinh nhóm đã rời");

  // Đột biến: giữ lại dòng cũ trong loadConversations bất chấp server không trả về ⇒ nhóm đã rời bị hồi sinh
  const mut = buildRuntime({
    customApi: async (p) => (p === "/api/conversations" ? { threads: serverThreads } : { ok: true }),
    mutate: (c) => c.replace("for (const [k, c] of Object.entries(S.conv)) if (!next[k] && c.count && !removed.has(k) && c._localAt && Date.now() - c._localAt < 10000) next[k] = c;", "for (const [k, c] of Object.entries(S.conv)) if (!next[k] && c.count) next[k] = c;"),
  });
  mut.S.conv = {
    "group|7207174697869896661": { thread_type: "group", thread_id: "7207174697869896661", count: 141 },
  };
  await mut.context.loadConversations();
  assert.ok(mut.S.conv["group|7207174697869896661"], "đột biến hồi sinh lại nhóm đã rời");
});

test("4. get_list_pin_topics: 4 lần gọi đồng thời chỉ gửi 1 request và nhớ lỗi 502 đủ 5 phút (+ đột biến)", async () => {
  let resolvePin;
  let pinCalls = 0;
  const rt = buildRuntime({
    customApi: async (url) => {
      if (url === "/api/svc/get_list_pin_topics") {
        pinCalls += 1;
        return new Promise((r) => { resolvePin = r; });
      }
      return { ok: true };
    },
  });
  const grp = { id: "7207174697869896661", type: "group" };
  rt.S.cur = grp;

  const ps = [
    rt.context.loadGroupPins(grp),
    rt.context.loadGroupPins(grp),
    rt.context.loadGroupPins(grp),
    rt.context.loadGroupPins(grp),
  ];
  assert.equal(pinCalls, 1, "4 lần gọi chồng nhau chỉ gửi 1 request");
  resolvePin({ error: "HTTP 502" });
  await Promise.all(ps);
  await rt.context.loadGroupPins(grp);
  assert.equal(pinCalls, 1, "lỗi 502 vẫn được nhớ 5 phút");
  assert.equal(rt.doc.getElementById("chat-pin-bar")?.hidden ?? true, true);
});
