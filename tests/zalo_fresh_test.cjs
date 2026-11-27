// Tin mới KHÔNG chậm: thăm dò thread 2,5 s, và làm tươi NGAY khi mở lại màn hình / tab quay lại / có mạng lại (như Tele).
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const test = require("node:test");
const vm = require("node:vm");

const js = fs.readFileSync(path.join(__dirname, "..", "static", "app.js"), "utf8");
const from = js.indexOf("let chatPollTimer = null;");
const to = js.indexOf("// -- file den: tai ve + gui lai");
assert.ok(from > 0 && to > from, "không thấy khối thăm dò tin trong app.js");
const block = js.slice(from, to);

function harness() {
  const calls = [], timers = [], listeners = { document: {}, window: {} };
  const ctx = {
    currentThread: { id: "t1", type: "user" }, callsTimer: 1, chatLastTime: 0, calls, timers,
    $: () => ({ style: { display: "block" } }),
    api: async (url) => { calls.push(url); return { messages: [{ id: "m2", time: 5 }] }; },
    chatThreadParam: () => "?type=user",
    chatRenderedMessages: () => [{ id: "m1" }], refreshThreadFiles: async () => {}, renderMessages: (m) => { ctx.rendered = m; },
    refreshInboxSummary: () => calls.push("inbox"), loadCalls: () => calls.push("calls"),
    setInterval: (fn, ms) => { timers.push({ fn, ms }); return timers.length; }, clearInterval: () => {},
    document: { hidden: false, addEventListener: (t, f) => { listeners.document[t] = f; } },
    window: { addEventListener: (t, f) => { listeners.window[t] = f; } },
  };
  vm.createContext(ctx);
  vm.runInContext(block + "\nthis.startChatPoll = startChatPoll; this.resumeRefresh = resumeRefresh;", ctx);
  return { ctx, calls, timers, listeners };
}

test("thăm dò thread mỗi 2,5 giây (không còn 5 giây)", () => {
  const { ctx, timers } = harness();
  ctx.startChatPoll();
  assert.equal(timers.at(-1).ms, 2500);
});

test("mở lại màn hình / quay lại tab / có mạng lại ⇒ làm tươi hộp thư, cuộc gọi và tin của thread ngay", async () => {
  const { ctx, calls, listeners } = harness();
  for (const [where, ev] of [["document", "visibilitychange"], ["window", "pageshow"], ["window", "focus"], ["window", "online"]]) {
    calls.length = 0;
    assert.equal(typeof listeners[where][ev], "function", `${ev} chưa được nghe`);
    listeners[where][ev]();
    await new Promise((r) => setTimeout(r, 5));
    assert.ok(calls.includes("inbox") && calls.includes("calls") && calls.some((c) => String(c).includes("/api/thread/t1/updates")), `${ev}: ${JSON.stringify(calls)}`);
  }
  // Tab đang ẩn thì visibilitychange không làm gì.
  ctx.document.hidden = true; calls.length = 0;
  listeners.document.visibilitychange();
  assert.deepEqual(calls, []);
});
