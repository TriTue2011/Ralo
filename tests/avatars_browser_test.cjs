// Chỉ dữ liệu tổng hợp; chạy Chrome riêng qua DevTools, không cần gói npm.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { test } = require("node:test");

const root = path.resolve(__dirname, "..");
const uiRoot = path.join(root, "static/zalo");
const colors = ["#3468ad", "#5d3a89", "#28765e", "#a74d30", "#6f731d"];
const top = ["An Mẫu", "Bình Mẫu", "Chi Mẫu", "Dũng Mẫu", "Hà Mẫu"].map((name, i) => ({ id: `fake-${i}`, name, avatar: `/test-avatar/${i}.svg` }));
const group = { id: "fake-group", name: "Nhóm kiểm thử", avatar: "", member_count: 322, members: top.map((m) => m.id), top_members: top, member_ids: Array.from({ length: 322 }, (_, i) => `fake-${i}`) };

async function browserFixture(phoneList = false) {
  const state = { calls: [], sends: [], failures: 0, delay: 0, fail: false, ownAvatar: top[0].avatar, ownError: false };
  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url, "http://localhost");
    const json = (data, status = 200) => { res.writeHead(status, { "Content-Type": "application/json" }); res.end(JSON.stringify(data)); };
    const uiFile = /^\/ui\/([a-z0-9-]+\.(?:css|js))$/.exec(url.pathname)?.[1];
    const file = url.pathname === "/" ? "index.html" : uiFile;
    if (file && fs.existsSync(path.join(uiRoot, file))) {
      res.writeHead(200, { "Content-Type": file.endsWith(".js") ? "text/javascript" : file.endsWith(".css") ? "text/css" : "text/html" });
      res.end(fs.readFileSync(path.join(uiRoot, file))); return;
    }
    const face = /^\/test-avatar\/([0-4])\.svg$/.exec(url.pathname);
    if (face) {
      res.writeHead(200, { "Content-Type": "image/svg+xml" });
      res.end(`<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80"><rect width="80" height="80" fill="${colors[face[1]]}"/><circle cx="40" cy="28" r="14" fill="white"/><ellipse cx="40" cy="65" rx="25" ry="20" fill="white"/></svg>`);
      return;
    }
    if (url.pathname === "/favicon.ico") { res.writeHead(204); res.end(); return; }
    if (url.pathname === "/api/status") return json({
      login: true, uid: "fake-own", phonenum: "FAKE-PHONE",
      ...(phoneList ? { session_mode: "mobile", sessions: { phone: { uid: "12345", logged_in: true, connected: true } } } : {}),
    });
    if (phoneList && url.pathname === "/api/svc/get_q_r") {
      let raw = ""; for await (const chunk of req) raw += chunk;
      state.qrRequest = JSON.parse(raw);
      return json({ data: { "12345": "/ui/img/qr-fixture.png" } });
    }
    if (phoneList && url.pathname === "/ui/img/qr-fixture.png") {
      res.writeHead(200, { "Content-Type": "image/png" });
      res.end(Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aN2kAAAAASUVORK5CYII=", "base64"));
      return;
    }
    if (url.pathname === "/api/privacy/status") return json({ enabled: false, unlocked: true });
    if (url.pathname === "/api/contacts") return json({ friends: { rows: [] }, groups: { rows: [phoneList ? { ...group, member_count: 21, top_members: [] } : group, { ...group, id: "fake-custom", name: "Nhóm có ảnh riêng", avatar: top[4].avatar }] } });
    if (url.pathname === "/api/svc/get_group_info") return json({ data: { groupId: group.id, memberIds: group.member_ids, totalMember: group.member_count } });
    if (url.pathname === "/api/svc/get_my_profile") return json(state.ownError ? { error: "loi_gia" } : { ok: true, data: { profile: { displayName: "Chủ Mẫu", avatar: state.ownAvatar } } });
    if (url.pathname === "/api/contacts/profiles") {
      let raw = ""; for await (const chunk of req) raw += chunk;
      const { ids } = JSON.parse(raw); state.calls.push(ids);
      if (state.delay) await new Promise((resolve) => setTimeout(resolve, state.delay));
      if (state.fail) { state.failures++; return json({ rows: [], retry_after_seconds: 1 }); }
      return json({ rows: ids.map((id) => ({ id, name: "Thành viên " + id.slice(5), avatar: top[2].avatar })), retry_after_seconds: 0 });
    }
    if (url.pathname === "/api/events") {
      state.events = res;
      res.writeHead(200, { "Content-Type": "text/event-stream" });
      res.write("retry: 2000\n\n");
      return;
    }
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
  fs.mkdirSync(path.join(root, "target"), { recursive: true });
  const profile = fs.mkdtempSync(path.join(root, "target/avatar-chrome-"));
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
    await b.evaluate("(() => { const el = testApp.avatar({ id: '123456', name: 'An Mẫu', avatar: '/test-avatar/broken.svg' }); el.id = 'broken-test'; document.body.append(el); })()");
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
    await b.until(`[...document.querySelectorAll('#info button.apk-row')].some(el => el.textContent.includes('Thành viên (322)'))`);
    await b.evaluate(`[...document.querySelectorAll('#info button.apk-row')].find(el => el.textContent.includes('Thành viên (322)')).click()`);
    await b.until("document.querySelectorAll('#info .imember').length === 322");
    assert.ok(await b.evaluate("document.getElementById('info').textContent.includes('An Mẫu')"));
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
      { id: 'all-photo', sender_id: 'fake-1', text: '😀 @All cập nhật', time: Date.now()/1000+1, kind: 'photo', direction: 'in', file_url: '${top[0].avatar}', mentions: [{ uid: '-1', pos: 3, len: 4, type: 1 }] }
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

test("message list matches the phone layout and keeps the 1280px desktop layout", async () => {
  const b = await browserFixture(true);
  try {
    await b.evaluate(`testApp.setScale('md');
      testApp.S.conv = {
        'group|fake-group': {thread_type:'group', thread_id:'fake-group', last_text:'Tin nhắn mẫu rất dài '.repeat(12), last_ts:Date.now()/1000-120, unread:2},
        'user|official': {thread_type:'user', thread_id:'official', account_kind:'oa', name:'Tài khoản mẫu', unread:1},
        'group|fake-custom': {thread_type:'group', thread_id:'fake-custom', last_text:'Tin đã đọc', unread:0},
      };
      testApp.S.pins.add('group|fake-group');
      testApp.S.mutes.set('group|fake-group', Infinity);
      testApp.renderList();`);
    await b.cdp("Emulation.setDeviceMetricsOverride", { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false });
    await b.until("innerWidth === 1280 && document.documentElement.dataset.bp === 'wide'");
    await b.evaluate(`window.readLayout = () => {
      const row = document.querySelector('[data-conv-key="group|fake-group"] .row');
      const visible = sel => Boolean(document.querySelector(sel)?.getClientRects().length);
      return {
        chips: visible('#chips .cat-chips'), reload: visible('#btn-reload'),
        qr: visible('#btn-list-qr'), avatar: row.querySelector('.av').getBoundingClientRect().width,
        height: row.getBoundingClientRect().height,
        nameSize: getComputedStyle(row.querySelector('.row-name')).fontSize,
        previewSize: getComputedStyle(row.querySelector('.row-sub')).fontSize,
        nav: [...document.querySelectorAll('.rail-btn')].filter(el => el.getClientRects().length && el.querySelector('.rail-lbl').getClientRects().length).map(el => el.dataset.tab),
      };
    };`);
    const desktop = {
      chips: true, reload: true, qr: false, avatar: 48, height: 68,
      nameSize: '15px', previewSize: '13.5008px', nav: ['chats'],
    };
    assert.deepEqual(await b.evaluate("readLayout()"), desktop);
    await b.cdp("Emulation.setDeviceMetricsOverride", { width: 412, height: 900, deviceScaleFactor: 1, mobile: true });
    await b.until("innerWidth === 412 && document.documentElement.dataset.bp === 'phone'");
    const phone = await b.evaluate("readLayout()");
    assert.deepEqual([phone.chips, phone.reload, phone.qr, phone.nav], [false, false, true, ["chats"]]);
    assert.ok(phone.avatar >= 52 && phone.avatar <= 60);
    assert.ok(phone.height >= 80 && phone.height <= 90);
    assert.ok(await b.evaluate(`document.querySelector('[data-conv-key="group|fake-custom"] .av > img') &&
      [...document.querySelectorAll('[data-conv-key="group|fake-group"] :is(.row-group, .row-phone-pin, .row-phone-mute)')]
        .every(el => el.getClientRects().length)`));
    await b.until(`document.querySelector('[data-conv-key="group|fake-group"] .mosaic .av-count')?.textContent === '21'`);
    await b.until(`document.querySelector('[data-conv-key="group|fake-group"] .mosaic img')?.naturalWidth > 0`);
    assert.ok(await b.evaluate(`[...document.querySelectorAll('[data-conv-key="group|fake-group"] .mosaic > .av')]
      .every(el => el.getBoundingClientRect().width <= 28 && el.getBoundingClientRect().height <= 28)`));
    assert.ok(b.state.calls.some(ids => ids.includes("fake-0")), "profiles were requested for ID-only group members");
    assert.equal(await b.evaluate(`document.querySelector('[data-conv-key="user|official"] .badge').getBoundingClientRect().width`), 11);
    await b.evaluate("document.getElementById('btn-list-qr').click()");
    await b.until("document.querySelector('#personal-qr img')?.complete && document.querySelector('#personal-qr img').naturalWidth > 0");
    assert.deepEqual(b.state.qrRequest, { userId: "12345" });
    await b.cdp("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
    await b.cdp("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
    await b.until("!document.getElementById('personal-qr')");
    assert.equal(await b.evaluate("document.activeElement.id"), "btn-list-qr");
    const selectFilter = label => b.evaluate(`document.getElementById('btn-list-plus').click();
      [...document.querySelectorAll('.pop [role=menuitem]')].find(el => el.textContent.startsWith('Lọc hội thoại')).click();
      [...document.querySelectorAll('.pop [role=menuitem]')].find(el => el.textContent.trim() === '${label}').click()`);
    await selectFilter("Chưa đọc");
    assert.equal(await b.evaluate("testApp.S.filter.chats"), "unread");
    assert.equal(await b.evaluate("document.querySelectorAll('#list [data-conv-key]').length"), 2);
    await selectFilter("Tất cả");
    assert.equal(await b.evaluate("testApp.S.filter.chats"), "all");
    assert.equal(await b.evaluate("document.querySelectorAll('#list [data-conv-key]').length"), 3);
    await b.evaluate("testApp.setTab('discover')");
    assert.deepEqual((await b.evaluate("readLayout()")).nav, ["discover"]);
    await b.evaluate("testApp.setTab('chats')");
    assert.ok(b.state.events);
    b.state.events.write('event: mobile_notification\ndata: {"data":{"id":"fake-timeline-notification"}}\n\n');
    await b.until("!document.getElementById('dot-timeline').hidden");
    assert.equal(await b.evaluate("document.getElementById('dot-timeline').textContent"), "N");
    await b.evaluate("testApp.setTab('timeline')");
    assert.ok(await b.evaluate("document.getElementById('dot-timeline').hidden"));
    await b.evaluate("testApp.setTab('chats')");
    if (process.env.RALO_LIST_SCREENSHOT === "1") {
      fs.mkdirSync(path.join(root, "target/avatar-qa"), { recursive: true });
      const shot = await b.cdp("Page.captureScreenshot", { format: "png" });
      fs.writeFileSync(path.join(root, "target/avatar-qa/message-list-412.png"), Buffer.from(shot.data, "base64"));
    }
    await b.evaluate("testApp.setScale('xl')");
    await b.cdp("Emulation.setDeviceMetricsOverride", { width: 348, height: 800, deviceScaleFactor: 1, mobile: true });
    await b.until("innerWidth === 348");
    const narrow = await b.evaluate(`document.documentElement.style.fontSize = '18.8px'; readLayout();`);
    assert.equal(narrow.avatar, phone.avatar);
    assert.equal(narrow.height, phone.height);
    assert.ok(parseFloat(narrow.nameSize) > parseFloat(phone.nameSize));
    assert.ok(parseFloat(narrow.previewSize) > parseFloat(phone.previewSize));
    assert.ok(await b.evaluate(`document.documentElement.scrollWidth <= innerWidth &&
      [...document.querySelectorAll('#list .row-name, #list .row-sub')].every(el => {
        const css = getComputedStyle(el);
        return el.clientWidth > 0 && css.whiteSpace === 'nowrap' && css.writingMode === 'horizontal-tb';
      })`));
    for (const width of [412, 1280]) {
      await b.evaluate("testApp.setScale('md')");
      await b.cdp("Emulation.setDeviceMetricsOverride", { width, height: 900, deviceScaleFactor: 1, mobile: width === 412 });
      await b.until(`innerWidth === ${width} && document.documentElement.dataset.bp === '${width === 412 ? "phone" : "wide"}'`);
      for (const connected of [true, false]) {
        assert.ok(await b.evaluate(`testApp.renderSessionBadges({ session_mode:'mobile', sessions:{ phone:{ logged_in:true, connected:${connected} } } });
          !document.getElementById('session-badge-phone')`));
      }
    }
    assert.deepEqual(await b.evaluate("readLayout()"), desktop);
    assert.deepEqual(b.errors, []);
  } finally { await b.close(); }
});

test("Trang Thông tin ở 348 px và cỡ chữ 18,8 px không tràn hoặc tách chữ theo chiều dọc", async () => {
  const b = await browserFixture();
  try {
    await b.cdp("Emulation.setDeviceMetricsOverride", { width: 348, height: 800, deviceScaleFactor: 1, mobile: true });
    await b.until("innerWidth === 348 && document.documentElement.dataset.bp === 'phone'");
    await b.evaluate("document.documentElement.style.fontSize = '18.8px'");
    for (const type of ["user", "group"]) {
      await b.evaluate(`testApp.openThread(${type === "group" ? "testApp.S.groups[0]" : "{ type: 'user', id: 'fake-peer', name: 'Người dùng tên dài để thử xuống dòng' }"});`);
      await b.until("testApp.S.msgs.length > 0");
      await b.evaluate(`testApp.S.msgs.push(...Array.from({ length: 5 }, (_, i) => testApp.normMsg({
        id: 'photo-' + i, kind: 'photo', file_name: 'ảnh ' + i,
        file_url: '/test-avatar/' + i + '.svg',
      }))); document.getElementById('btn-info').click();`);
      await b.until("document.querySelector('#info #info-server-ttl')");
      const layout = await b.evaluate(`(() => {
        const pane = document.getElementById('info');
        const labels = [...pane.querySelectorAll('.apk-row-lbl, .apk-row-val, .iact-label')].filter(el => el.textContent);
        const splitWords = [];
        for (const el of labels) {
          const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
          for (let node = walker.nextNode(); node; node = walker.nextNode()) {
            for (const word of node.textContent.matchAll(/\\p{L}+/gu)) {
              const range = document.createRange();
              range.setStart(node, word.index);
              range.setEnd(node, word.index + word[0].length);
              if (range.getClientRects().length > 1) splitWords.push(word[0]);
            }
          }
        }
        return {
          fontSize: getComputedStyle(document.documentElement).fontSize,
          overflow: Math.max(pane.scrollWidth - pane.clientWidth, document.documentElement.scrollWidth - innerWidth),
          splitWords,
          verticalLabels: labels.filter(el => getComputedStyle(el).writingMode !== 'horizontal-tb').length,
          tooManyLines: [...pane.querySelectorAll('.iact-label')].filter(el =>
            el.clientHeight > 2 * parseFloat(getComputedStyle(el).lineHeight) + 1).length,
          tiles: [...pane.querySelectorAll('.info-archive-preview > *')].map(el => {
            const rect = el.getBoundingClientRect();
            return [rect.y, Math.abs(rect.width - rect.height)];
          }),
        };
      })()`);
      assert.equal(layout.fontSize, "18.8px");
      assert.equal(layout.overflow, 0, type);
      assert.deepEqual(layout.splitWords, [], type);
      assert.equal(layout.verticalLabels, 0, type);
      assert.equal(layout.tooManyLines, 0, type);
      assert.equal(layout.tiles.length, 5, type);
      assert.ok(layout.tiles.every(([y, skew]) => y === layout.tiles[0][0] && skew < 1), type);
      await b.evaluate("document.querySelector('#info .info-h .back').click()");
    }
    assert.deepEqual(b.errors, []);
  } finally { await b.close(); }
});
