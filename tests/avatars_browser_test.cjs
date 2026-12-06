// Chỉ dữ liệu tổng hợp; chạy Chrome riêng qua DevTools, không cần gói npm.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { test } = require("node:test");

const root = path.resolve(__dirname, "..");
const face = (color) => "data:image/svg+xml," + encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80"><rect width="80" height="80" fill="${color}"/><circle cx="40" cy="28" r="14" fill="white"/><ellipse cx="40" cy="65" rx="25" ry="20" fill="white"/></svg>`);
const top = Array.from({ length: 5 }, (_, i) => ({ id: `fake-${i}`, name: ["An Mẫu", "Bình Mẫu", "Chi Mẫu", "Dũng Mẫu", "Hà Mẫu"][i], avatar: face(["#3468ad", "#5d3a89", "#28765e", "#a74d30", "#6f731d"][i]) }));
const group = { id: "fake-group", name: "Nhóm kiểm thử", avatar: "", member_count: 322, members: top.map((m) => m.id), top_members: top, member_ids: Array.from({ length: 322 }, (_, i) => `fake-${i}`) };

async function browserFixture() {
  const state = { calls: [], sends: [], failures: 0, delay: 0, fail: false, ownAvatar: top[0].avatar, ownError: false };
  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, "http://localhost");
    const json = (data, status = 200) => { res.writeHead(status, { "Content-Type": "application/json" }); res.end(JSON.stringify(data)); };
    const files = { "/": "static/zalo/index.html", "/ui/app.js": "static/zalo/app.js", "/ui/app.css": "static/zalo/app.css", "/ui/sse.js": "static/zalo/sse.js", "/ui/lowlat.js": "static/zalo/lowlat.js", "/ui/look.js": "static/zalo/look.js", "/ui/wallpaper.js": "static/zalo/wallpaper.js", "/ui/wallpaper-art.js": "static/zalo/wallpaper-art.js", "/ui/emoji.js": "static/zalo/emoji.js", "/ui/emoji-data.js": "static/zalo/emoji-data.js", "/ui/ai-settings.js": "static/zalo/ai-settings.js", "/ui/ai-chat.js": "static/zalo/ai-chat.js" };
    if (files[url.pathname]) {
      res.writeHead(200, { "Content-Type": url.pathname.endsWith(".js") ? "text/javascript" : url.pathname.endsWith(".css") ? "text/css" : "text/html" });
      res.end(fs.readFileSync(path.join(root, files[url.pathname]))); return;
    }
    if (url.pathname === "/favicon.ico") { res.writeHead(204); res.end(); return; }
    if (url.pathname === "/api/status") return json({ login: true, uid: "fake-own", phonenum: "FAKE-PHONE" });
    if (url.pathname === "/api/privacy/status") return json({ enabled: false, unlocked: true });
    if (url.pathname === "/api/contacts") return json({ friends: { rows: [] }, groups: { rows: [group, { ...group, id: "fake-custom", name: "Nhóm có ảnh riêng", avatar: top[4].avatar }] } });
    if (url.pathname === "/api/svc/get_my_profile") return json(state.ownError ? { error: "loi_gia" } : { ok: true, data: { profile: { displayName: "Chủ Mẫu", avatar: state.ownAvatar } } });
    if (url.pathname === "/api/contacts/profiles") {
      let raw = ""; for await (const chunk of req) raw += chunk;
      const { ids } = JSON.parse(raw); state.calls.push(ids);
      if (state.delay) await new Promise((resolve) => setTimeout(resolve, state.delay));
      if (state.fail) { state.failures++; return json({ rows: [], retry_after_seconds: 1 }); }
      return json({ rows: ids.map((id) => ({ id, name: "Thành viên " + id.slice(5), avatar: top[2].avatar })), retry_after_seconds: 0 });
    }
    if (url.pathname === "/api/events") { res.writeHead(200, { "Content-Type": "text/event-stream" }); res.write("retry: 2000\n\n"); return; }
    if (url.pathname === "/api/conversations") return json({ threads: [] });
    if (url.pathname === "/api/calls") return json({ active: null, calls: [] });
    if (url.pathname.includes("/history")) return json({ messages: [{ id: "fake-msg", kind: "text", sender_id: "fake-12", text: "Tin mẫu", time: 1700000000 }] });
    if (url.pathname.includes("/updates")) return json({ messages: [] });
    if (url.pathname === "/api/file/list") return json({ files: [] });
    if (url.pathname.includes("/reactions")) return json({ reactions: {} });
    if (url.pathname.endsWith("/sendfile")) {
      const chunks = []; for await (const chunk of req) chunks.push(chunk);
      const form = await new Response(Buffer.concat(chunks), { headers: { "Content-Type": req.headers["content-type"] } }).formData();
      state.sends.push({ path: url.pathname, desc: form.get("desc"), mentions: JSON.parse(form.get("mentions") || "[]") });
      return json({ ok: true });
    }
    return json({ ok: true, data: {} });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const profile = fs.mkdtempSync(path.join(root, "tests/.avatar-chrome-"));
  const child = spawn(process.env.CHROME_BIN || "google-chrome", ["--headless", "--no-sandbox", "--disable-dev-shm-usage", "--disable-gpu", "--disable-breakpad", "--no-first-run", "--disable-background-networking", "--disable-component-update", "--disable-sync", "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
  let ws;
  try {
    const endpoint = await new Promise((resolve, reject) => {
      const timeout = setTimeout(() => reject(new Error("Chrome did not start")), 15000);
      child.once("error", (e) => { clearTimeout(timeout); reject(e); });
      child.stderr.on("data", (data) => { const match = data.toString().match(/DevTools listening on (ws:\/\/[^\s]+)/); if (match) { clearTimeout(timeout); resolve(match[1]); } });
    });
    const host = new URL(endpoint).host;
    const page = await (await fetch(`http://${host}/json/new?about:blank`, { method: "PUT" })).json();
    ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.addEventListener("open", resolve, { once: true }); ws.addEventListener("error", reject, { once: true }); });
    let sequence = 0; const pending = new Map(), errors = [];
    ws.addEventListener("message", ({ data }) => {
      const message = JSON.parse(data);
      if (message.method === "Runtime.exceptionThrown") errors.push(message.params.exceptionDetails.text + ": " + (message.params.exceptionDetails.exception?.description || ""));
      if (message.id) { const entry = pending.get(message.id); if (entry) { pending.delete(message.id); clearTimeout(entry.timeout); message.error ? entry.reject(new Error(message.error.message)) : entry.resolve(message.result); } }
    });
    const cdp = (method, params = {}) => new Promise((resolve, reject) => {
      const id = ++sequence;
      const timeout = setTimeout(() => { pending.delete(id); reject(new Error("DevTools timeout: " + method)); }, 20000);
      pending.set(id, { resolve, reject, timeout }); ws.send(JSON.stringify({ id, method, params }));
    });
    const evaluate = async (expression) => {
      const result = await cdp("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
      if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
      return result.result.value;
    };
    const until = async (expression, timeout = 12000) => {
      const start = Date.now();
      while (!await evaluate(expression)) { if (Date.now() - start > timeout) throw new Error("Browser condition failed: " + expression); await new Promise((resolve) => setTimeout(resolve, 50)); }
    };
    await cdp("Runtime.enable"); await cdp("Page.enable");
    await cdp("Page.addScriptToEvaluateOnNewDocument", { source: "window.__ZALO_TEST_HOOK__ = (api) => { window.testApp = api; };" });
    await cdp("Emulation.setDeviceMetricsOverride", { width: 1440, height: 1000, deviceScaleFactor: 1, mobile: false });
    await cdp("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/` });
    await until("window.testApp && testApp.S.groups.length === 2");
    return { state, errors, evaluate, until, cdp, close: async () => { await cdp("Browser.close"); ws.close(); if (child.exitCode === null) await new Promise((resolve) => child.once("exit", resolve)); server.closeAllConnections(); await new Promise((resolve) => server.close(resolve)); await fs.promises.rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); } };
  } catch (e) {
    ws?.close(); child.kill(); server.closeAllConnections(); server.close(); await fs.promises.rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }); throw e;
  }
}

test("own profile loads at startup; empty and failed images fall back to the name", async () => {
  const b = await browserFixture();
  try {
    await b.until("document.querySelector('#me-btn img')?.complete");
    assert.equal(await b.evaluate("testApp.S.me.name"), "Chủ Mẫu");
    b.state.ownAvatar = "";
    await b.evaluate("testApp.loadMyProfile()");
    assert.equal(await b.evaluate("document.getElementById('me-btn').textContent"), "CM");
    b.state.ownError = true;
    await b.evaluate("testApp.loadMyProfile()");
    assert.equal(await b.evaluate("document.getElementById('me-btn').textContent"), "CM");
    await b.evaluate("(() => { const el = testApp.avatar({ id: '123456', name: 'An Mẫu', avatar: 'data:image/png;base64,bad' }); el.id = 'broken-test'; document.body.append(el); })()");
    await b.until("document.getElementById('broken-test').textContent === 'AM'");
    assert.equal(await b.evaluate("testApp.avatar({id:'123456',name:''}).textContent"), "?");
    assert.deepEqual(await b.evaluate("testApp.memberRows({member_ids:['legacy'],members:[{id:'legacy',dName:'Tên cũ',avatar:'old.png'}]})"), [{ id: "legacy", name: "Tên cũ", avatar: "old.png" }]);
    assert.deepEqual(b.errors, []);
  } finally { await b.close(); }
});

test("groups use two to four cells, preserve custom avatars, and update all 322 members after slow profile lookup", async () => {
  const b = await browserFixture();
  try {
    for (const count of [2, 3, 4, 5]) {
      assert.equal(await b.evaluate(`testApp.avatar({...testApp.S.groups[0], top_members:testApp.S.groups[0].top_members.slice(0,${count})}).querySelectorAll('.av').length`), Math.min(count, 4));
    }
    assert.equal(await b.evaluate("testApp.avatar(testApp.S.groups[1]).classList.contains('mosaic')"), false);
    assert.equal(await b.evaluate("testApp.avatar(testApp.S.groups[1]).querySelectorAll('img').length"), 1);
    b.state.delay = 350; b.state.fail = true;
    await b.evaluate("testApp.openThread(testApp.S.groups[0]); document.getElementById('btn-info').click()");
    await b.until("document.querySelectorAll('#info .imember').length === 322");
    assert.ok(await b.evaluate("document.getElementById('info').textContent.includes('An Mẫu')"));
    assert.ok(await b.evaluate("document.getElementById('info').textContent.includes('fake-321')"));
    await b.until("!!document.querySelector('#msgs .who')");
    await b.evaluate("window.originalBubble = document.querySelector('#msgs .bub')");
    for (let i = 0; i < 80 && !b.state.failures; i++) await new Promise((resolve) => setTimeout(resolve, 50));
    assert.ok(b.state.failures > 0, "the fixture must actually return an error before recovery");
    b.state.fail = false;
    await b.until("document.getElementById('info').textContent.includes('Thành viên 321')", 20000);
    assert.equal(await b.evaluate("document.querySelector('#msgs .who').textContent"), "Thành viên 12");
    assert.ok(await b.evaluate("!!document.querySelector('#msgs .msg.in > .av img')"));
    assert.ok(await b.evaluate("window.originalBubble === document.querySelector('#msgs .bub')"));
    await b.evaluate("const input = document.getElementById('msg-in'); input.focus(); document.execCommand('insertText', false, '@Thành');");
    assert.ok(await b.evaluate("!document.getElementById('mentions').hidden && document.getElementById('mentions').textContent.includes('Thành viên')"));
    assert.ok(await b.evaluate("!!document.querySelector('#mentions img')"));
    assert.ok(b.state.calls.length >= 7);
    assert.ok(b.state.calls.every((ids) => ids.length <= 50));
    assert.ok(await b.evaluate("document.documentElement.scrollWidth <= innerWidth"));
    assert.ok(await b.evaluate("[...document.querySelectorAll('.mosaic > .av')].every(el => {const a=el.getBoundingClientRect(),b=el.parentElement.getBoundingClientRect();return a.width>0 && a.height>0 && a.right<=b.right+1 && a.bottom<=b.bottom+1})"));
    if (process.env.ZALO_AVATAR_SCREENSHOTS === "1") {
      fs.mkdirSync(path.join(root, "target/avatar-qa"), { recursive: true });
      const shot = await b.cdp("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(path.join(root, "target/avatar-qa/desktop.png"), Buffer.from(shot.data, "base64"));
    }
    await b.cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: true });
    await b.until("document.documentElement.dataset.bp === 'phone'");
    await b.evaluate("document.getElementById('btn-info').click()");
    assert.ok(await b.evaluate("document.documentElement.scrollWidth <= innerWidth"));
    if (process.env.ZALO_AVATAR_SCREENSHOTS === "1") {
      const shot = await b.cdp("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(path.join(root, "target/avatar-qa/phone.png"), Buffer.from(shot.data, "base64"));
    }
    assert.deepEqual(b.errors, []);
  } finally { await b.close(); }
});

test("@All gắn thẻ mọi người trong nhóm: hiện đầu danh sách gõ \"@\" trống, chọn thì chèn đúng chữ và ghi uid=\"-1\"", async () => {
  const b = await browserFixture();
  try {
    await b.evaluate("testApp.openThread(testApp.S.groups[0])");
    await b.until("!!document.getElementById('msg-in')");
    await b.evaluate("const input = document.getElementById('msg-in'); input.focus(); document.execCommand('insertText', false, '@');");
    assert.ok(await b.evaluate("!document.getElementById('mentions').hidden"), "bảng gợi ý phải mở khi gõ @");
    assert.ok(await b.evaluate("document.getElementById('mentions').querySelectorAll('button')[0].textContent.includes('All')"), "All phải là lựa chọn đầu tiên");
    await b.evaluate("document.getElementById('mentions').querySelector('button').click()");
    assert.equal(await b.evaluate("document.getElementById('msg-in').textContent.trim()"), "@All");
    assert.deepEqual(await b.evaluate("testApp.S.mentions"), [{ uid: "-1", name: "All" }]);
    // Gõ "@all" (không phân biệt hoa thường) vẫn khớp «All»; gõ «@tat» (tiếng Việt không dấu) cũng ra mục này.
    await b.evaluate("testApp.clearComposer(); testApp.S.mentions = []; document.execCommand('insertText', false, '@all');");
    assert.ok(await b.evaluate("!document.getElementById('mentions').hidden && document.getElementById('mentions').textContent.includes('All')"), "gõ 'all' vẫn khớp All");
    await b.evaluate("testApp.clearComposer(); document.execCommand('insertText', false, '@tất');");
    assert.ok(await b.evaluate("!document.getElementById('mentions').hidden && document.getElementById('mentions').textContent.includes('All')"), "gõ tiếng Việt vẫn tìm được All");
    await b.evaluate(`testApp.clearComposer();
      document.execCommand('insertText', false, '  😀 Chào ');
      testApp.pickMention({ id: '-1', name: 'All' }, 0);
      document.execCommand('insertText', false, 'cập nhật  ');
      const png = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aX1sAAAAASUVORK5CYII='), c => c.charCodeAt(0));
      testApp.S.pending = [new File([png], 'a.png', { type: 'image/png' })];
      testApp.sendText();`);
    await b.until("testApp.S.pending.length === 0 && !document.getElementById('msg-in').textContent");
    for (let i = 0; i < 100 && !b.state.sends.length; i++) await new Promise((resolve) => setTimeout(resolve, 50));
    assert.deepEqual(b.state.sends, [{ path: "/api/thread/fake-group/sendfile", desc: "😀 Chào @All cập nhật", mentions: [{ uid: "-1", pos: 8, len: 4 }] }]);
    // Tin nhận từ điện thoại: tô thẻ trong cả tin chữ và chú thích ảnh, bấm @All giữ nguyên nhóm.
    await b.evaluate(`testApp.mergeMsgs([
      { id: 'all-text', sender_id: 'fake-1', text: '😀 @All cập nhật', time: Date.now()/1000, kind: 'text', direction: 'in', mentions: [{ uid: '-1', pos: 3, len: 4, type: 1 }] },
      { id: 'all-photo', sender_id: 'fake-1', text: '😀 @All cập nhật', time: Date.now()/1000+1, kind: 'photo', direction: 'in', file_url: '${face('#3468ad')}', mentions: [{ uid: '-1', pos: 3, len: 4, type: 1 }] }
    ]); testApp.renderMsgs();`);
    assert.deepEqual(await b.evaluate("[...document.querySelectorAll('#msgs button.mention')].map(el => el.textContent)"), ["@All", "@All"]);
    await b.evaluate("document.querySelector('#msgs button.mention').click()");
    assert.equal(await b.evaluate("testApp.S.cur.id"), "fake-group");
    assert.deepEqual(b.errors, []);
  } finally { await b.close(); }
});

test("tin nhắn: @Tên tô màu + bấm mở hội thoại người đó; trích dẫn trả lời bấm vào cuộn tới + nháy sáng tin gốc", async () => {
  const b = await browserFixture();
  try {
    await b.evaluate("testApp.openThread(testApp.S.groups[0])");
    await b.until("!!document.getElementById('msg-in')");
    await b.evaluate(`testApp.mergeMsgs([
      { id: "g1", sender_id: "fake-1", text: "Tin gốc để trích dẫn", time: Date.now()/1000 - 20, kind: "text", direction: "in", is_self: false, global_msg_id: "g1" },
      { id: "g2", sender_id: "fake-2", text: "@An Mẫu xem cái này", time: Date.now()/1000 - 10, kind: "text", direction: "in", is_self: false,
        mentions: [{ uid: "fake-0", pos: 0, len: 7, type: 0 }],
        reply_to: { owner: "fake-1", text: "Tin gốc để trích dẫn", global_msg_id: "g1", client_id: "" } },
    ]); testApp.renderMsgs();`);
    await b.until("document.querySelectorAll('#msgs .msg').length >= 2");
    const mentionBtn = await b.evaluate("document.querySelector('#msgs button.mention')?.textContent");
    assert.equal(mentionBtn, "@An Mẫu");
    assert.ok(await b.evaluate("document.querySelector('#msgs .quote')?.textContent.includes('Tin gốc để trích dẫn')"), "trích dẫn phải hiện tin gốc");
    await b.evaluate("document.querySelector('#msgs .quote').click()");
    assert.ok(await b.evaluate('document.querySelector(\'[data-msg-id="g1"]\')?.classList.contains("flash")'), "bấm trích dẫn phải nháy sáng tin gốc");
    // Bấm @Tên điều hướng sang hội thoại khác (làm cuối, vì nó xoá S.msgs của hội thoại đang xem).
    await b.evaluate("document.querySelector('#msgs button.mention').click()");
    assert.equal(await b.evaluate("testApp.S.cur.id"), "fake-0", "bấm @Tên phải mở hội thoại đúng người");
    assert.equal(await b.evaluate("testApp.S.cur.name"), "An Mẫu");
    assert.deepEqual(b.errors, []);
  } finally { await b.close(); }
});
