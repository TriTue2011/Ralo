// Chrome thật: (1) tiếng cuộc gọi phát bằng Web Audio, độ trễ ≤ 0,45 s kể cả dồn cục; (2) mic máy gửi khung 40 ms, một yêu cầu bay, không dồn khi gateway chậm.
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { mkdtempSync, readFileSync, rmSync } = require("node:fs");
const { once } = require("node:events");
const test = require("node:test");

const root = `${__dirname}/..`;
const lowlat = readFileSync(`${root}/static/zalo/lowlat.js`, "utf8");
const app = readFileSync(`${root}/static/zalo/app.js`, "utf8");

async function chrome(t, windowSize) {
  const profile = mkdtempSync(`${require("node:os").tmpdir()}/zalo-lowlat-`);
  const browser = spawn(process.env.CHROME_BIN || "google-chrome", ["--headless", "--no-sandbox", "--disable-gpu", "--no-first-run", "--disable-extensions",
    "--autoplay-policy=no-user-gesture-required", "--no-proxy-server", "--remote-debugging-port=0",
    ...(windowSize ? [`--window-size=${windowSize}`] : []), `--user-data-dir=${profile}`, "about:blank"]);
  t.after(async () => {
    if (browser.exitCode === null && browser.signalCode === null) { browser.kill(); await once(browser, "exit"); }
    try { rmSync(profile, { recursive: true, force: true, maxRetries: 20, retryDelay: 150 }); } catch { /* không làm hỏng kết quả */ }
  });
  let log = "";
  const port = await new Promise((resolve, reject) => {
    browser.once("error", reject); browser.once("exit", () => reject(new Error(log)));
    browser.stderr.on("data", (c) => { log += c; const m = /DevTools listening on ws:\/\/127\.0\.0\.1:(\d+)/.exec(log); if (m) resolve(m[1]); });
  });
  const page = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((x) => x.type === "page");
  const ws = new WebSocket(page.webSocketDebuggerUrl); await once(ws, "open"); t.after(() => ws.close());
  const pending = new Map(); let seq = 0;
  ws.addEventListener("message", ({ data }) => { const m = JSON.parse(data); if (m.id) { pending.get(m.id)(m); pending.delete(m.id); } });
  const cdp = async (method, params = {}) => { const id = ++seq; const m = await new Promise((r) => { pending.set(id, r); ws.send(JSON.stringify({ id, method, params })); }); assert.equal(m.error, undefined, JSON.stringify(m.error)); return m.result; };
  const evaluate = async (expression) => { const r = await cdp("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }); assert.equal(r.exceptionDetails, undefined, JSON.stringify(r.exceptionDetails)); return r.result.value; };
  await cdp("Runtime.enable");
  return { evaluate, cdp, sleep: (ms) => new Promise((r) => setTimeout(r, ms)) };
}

test("ZALO-LOWLAT: tiếng bên kia phát bằng Web Audio, trễ ≤ 0,45 s kể cả khi luồng dồn cục", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  await evaluate(`
    window.feed = null;
    function wav(rate) { const h = new Uint8Array(44), v = new DataView(h.buffer); h.set([82,73,70,70],0); v.setUint32(4,0xFFFFFFFF,true); h.set([87,65,86,69,102,109,116,32],8);
      v.setUint32(16,16,true); v.setUint16(20,1,true); v.setUint16(22,1,true); v.setUint32(24,rate,true); v.setUint32(28,rate*2,true); v.setUint16(32,2,true); v.setUint16(34,16,true); h.set([100,97,116,97],36); v.setUint32(40,0xFFFFFFFF,true); return h; }
    window.pcm = (ms) => { const b = new Uint8Array(16000/1000*ms*2); for (let i = 0; i < b.length; i += 2) b[i+1] = (i/2) % 40 < 20 ? 40 : 216; return b; };
    window.fetch = () => Promise.resolve({ ok: true, status: 200, body: new ReadableStream({ start(c) { window.feed = c; c.enqueue(wav(16000)); } }) });
  ` + lowlat + `;window.ctl = LowLat.output("/api/call/audio/out/tok", {});`);
  for (let n = 0; n < 100 && !(await evaluate("Boolean(window.feed)")); n++) await sleep(20);
  assert.equal(await evaluate("LowLat.supported()"), true);
  let maxLead = 0;
  for (let n = 0; n < 40; n++) { await evaluate("window.feed.enqueue(pcm(20))"); await sleep(20); maxLead = Math.max(maxLead, await evaluate("ctl.out.next - ctl.ctx.currentTime")); }
  assert.ok(await evaluate("ctl.out.scheduled") >= 30, "phải xếp lịch được các khối");
  assert.ok(maxLead <= 0.2, `luồng đều: trễ ≤ 0,2 s, thấy ${maxLead}`);
  await evaluate("for (let i = 0; i < 150; i++) window.feed.enqueue(pcm(20))");
  await sleep(300);
  const burst = await evaluate("ctl.out.next - ctl.ctx.currentTime");
  assert.ok(burst <= 0.45, `dồn cục: trễ ≤ 0,45 s, thấy ${burst}`);
  await evaluate("ctl.stop()");
});

test("ZALO-MIC: mic máy gửi khung 40 ms, một yêu cầu bay, không dồn khi gateway chậm", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const start = app.indexOf("let bmic = null, listenEl = null;"), end = app.indexOf("function stopListen()");
  assert.ok(start > 0 && end > start, "không thấy mã mic trong zalo/app.js");
  await evaluate(`
    Object.defineProperty(window, 'isSecureContext', { value: true });
    var getMedia = (kind, c) => navigator.mediaDevices.getUserMedia(c);
    var S = { calls: { active: { call_id: "c1" } }, cm: {} }; var toast = (m) => { window.lastToast = m; }; var renderCallCard = () => {};
    window.posts = []; window.delay = 0; window.inflight = 0; window.maxInflight = 0;
    window.fetch = async (url, init) => { window.inflight++; window.maxInflight = Math.max(window.maxInflight, window.inflight); window.posts.push({ url, bytes: init.body.byteLength });
      await new Promise((r) => setTimeout(r, window.delay)); window.inflight--; return { ok: true, status: 200, json: async () => ({}) }; };
    const c0 = new AudioContext(), osc = c0.createOscillator(), dest = c0.createMediaStreamDestination(); osc.connect(dest); osc.start();
    Object.defineProperty(navigator, 'mediaDevices', { value: { getUserMedia: async () => dest.stream }, configurable: true });
  ` + app.slice(start, end) + `;window.go = startBrowserMic;`);
  await evaluate("window.go()");
  await sleep(1500);
  const steady = await evaluate("window.posts.slice()");
  assert.ok(steady.length >= 20, `phải gửi đều khung, thấy ${steady.length} (toast: ${await evaluate("window.lastToast || ''")})`);
  assert.ok(steady.every((p) => p.bytes === 1280 && p.url === "/api/call/audio/in/c1"), "mỗi khung 40 ms = 640 mẫu × 2 byte = 1280 byte");
  await evaluate("window.delay = 300; window.posts.length = 0; window.maxInflight = 0");
  await sleep(1500);
  const slow = await evaluate("({ n: window.posts.length, max: window.maxInflight })");
  assert.equal(slow.max, 1, "chỉ một yêu cầu bay tại một thời điểm");
  assert.ok(slow.n <= 7 && slow.n >= 3, `gateway chậm: không dồn khung, thấy ${slow.n}`);
});

test("ZALO-CAM: webcam máy gửi JPEG tới /api/call/video/in, đặt camera_url=browser, một yêu cầu bay, dừng thì gọi stop", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const start = app.indexOf("let bcam = null;"), end = app.indexOf("const toggleBrowserCam");
  assert.ok(start > 0 && end > start, "không thấy mã webcam trong zalo/app.js");
  await evaluate(`
    Object.defineProperty(window, 'isSecureContext', { value: true });
    var S = { calls: { active: { call_id: "c1", type: "video" } }, cm: {} }; var toast = (m) => { window.lastToast = m; }; var renderCallCard = () => {};
    var getMedia = (kind, c) => navigator.mediaDevices.getUserMedia(c);
    var micInsecure = () => false; var micBlockedMsg = () => "x"; var mediaErr = (e) => e;
    window.apiCalls = []; var api = async (url, method, body) => { window.apiCalls.push({ url, body }); return { ok: true }; };
    window.posts = []; window.delay = 0; window.inflight = 0; window.maxInflight = 0;
    window.fetch = async (url, init) => { window.inflight++; window.maxInflight = Math.max(window.maxInflight, window.inflight);
      window.posts.push({ url, type: init.body.type, size: init.body.size }); await new Promise((r) => setTimeout(r, window.delay)); window.inflight--; return { ok: true, status: 200 }; };
    const cv = document.createElement("canvas"); cv.width = 320; cv.height = 240; const g = cv.getContext("2d"); setInterval(() => { g.fillStyle = "#" + Math.floor(Math.random()*0xffffff).toString(16).padStart(6,"0"); g.fillRect(0,0,320,240); }, 30);
    Object.defineProperty(navigator, 'mediaDevices', { value: { getUserMedia: async () => cv.captureStream(15) }, configurable: true });
  ` + app.slice(start, end) + `;window.go = startBrowserCam; window.stopIt = () => stopBrowserCam(true);`);
  await evaluate("window.go()");
  await sleep(1500);
  const first = await evaluate("window.apiCalls[0]");
  assert.deepEqual(first, { url: "/api/call/video", body: { call_id: "c1", action: "start", target: "video", camera_url: "browser" } });
  const steady = await evaluate("window.posts.slice()");
  assert.ok(steady.length >= 8, `phải gửi đều khung, thấy ${steady.length} (toast: ${await evaluate("window.lastToast || ''")})`);
  assert.ok(steady.every((p) => p.url === "/api/call/video/in/c1" && p.type === "image/jpeg" && p.size > 200), "mỗi khung là một JPEG thật");
  await evaluate("window.delay = 400; window.posts.length = 0; window.maxInflight = 0");
  await sleep(1500);
  const slow = await evaluate("({ n: window.posts.length, max: window.maxInflight })");
  assert.equal(slow.max, 1, "chỉ một yêu cầu bay tại một thời điểm");
  assert.ok(slow.n <= 5, `gateway chậm: không dồn khung, thấy ${slow.n}`);
  await evaluate("window.stopIt()");
  await sleep(200);
  const last = await evaluate("window.apiCalls[window.apiCalls.length - 1]");
  assert.deepEqual(last, { url: "/api/call/video", body: { call_id: "c1", action: "stop", target: "video" } });
  await evaluate("window.posts.length = 0"); await sleep(500);
  assert.equal(await evaluate("window.posts.length"), 0, "dừng rồi thì không gửi nữa");
});

test("ZALO-STORAGE: màn Dữ liệu có kiểu lưu trữ; đổi chế độ gửi NGAY không hỏi (chủ máy 26/11), đúng thân và hoàn tác khi lỗi", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const fs_ = app.indexOf("function fmtSize"), fe = app.indexOf("\n", fs_);
  const ss = app.indexOf("const section = (id, title"), se = app.indexOf("\n", ss);
  const ds = app.indexOf("// Dữ liệu và tự xóa:"), de = app.indexOf("\n}\n", app.indexOf("async function setData()")) + 3;
  assert.ok(hs > 0 && fs_ > 0 && ss > 0 && ds > 0 && de > ds, "không trích được mã màn Dữ liệu");
  await evaluate(`
    var $ = (id) => document.getElementById(id); var svg = () => document.createElement("span");
    window.sent = []; window.answer = true; window.failNext = false;
    window.confirm = () => window.answer;
    var api = async (url, method, body) => { if (method === "POST") { window.sent.push({ url, body }); if (window.failNext) { window.failNext = false; return { error: "loi_gia" }; } return { ok: true }; }
      return { settings: { messages_days: 365, max_per_thread: 20000, files_days: 30, sync_days: 7, mode: "local", stream_ttl_s: 600, auto_photo: false, max_cache_mb: 0 }, usage: { messages: 3, threads: 1, messages_bytes: 10, files_bytes: 2048 } }; };
  ` + app.slice(hs, he) + app.slice(fs_, fe) + "\n" + app.slice(ss, se) + "\n" + app.slice(ds, de) + `;window.go = async () => { const el = await setData(); document.body.append(el); };`);
  await evaluate("window.go()");
  assert.equal(await evaluate("document.getElementById('ret-mode-badge').textContent"), "Lưu cục bộ");
  assert.equal(await evaluate("document.getElementById('ret-mode')"), null, "chỉ MỘT điều khiển chế độ lưu (nút chuyển), không còn ô chọn trùng");
  assert.equal(await evaluate("document.getElementById('ret-auto-photo').disabled"), false);
  await evaluate("window.answer = false; document.getElementById('ret-mode-switch').click()");
  await sleep(100);
  assert.deepEqual(await evaluate("window.sent"), [{ url: "/api/retention", body: { mode: "stream" } }]);
  await evaluate("window.sent.length = 0; window.failNext = true; (() => { const c = document.getElementById('ret-max_cache_mb'); c.value = '1000'; c.dispatchEvent(new Event('change')); })()");
  await sleep(100);
  assert.equal(await evaluate("document.getElementById('ret-max_cache_mb').value"), "0", "lỗi từ máy chủ thì hoàn tác lựa chọn");
  await evaluate("(() => { const c = document.getElementById('ret-max_cache_mb'); c.value = '1000'; c.dispatchEvent(new Event('change')); })()"); await sleep(100);
  assert.deepEqual(await evaluate("window.sent.at(-1)"), { url: "/api/retention", body: { max_cache_mb: 1000 } });
});

test("ZALO-DEVICES: getMedia ràng buộc đúng deviceId đã chọn; thiết bị đã rút thì về mặc định và quên lựa chọn", async (t) => {
  const { evaluate } = await chrome(t);
  const s = app.indexOf("const DEV_KEY"), e = app.indexOf("async function listDevices");
  assert.ok(s > 0 && e > s, "không trích được getMedia");
  await evaluate(`
    window.calls = []; window.rejectExact = false; const store = {};
    Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });
    Object.defineProperty(navigator, 'mediaDevices', { value: { getUserMedia: async (c) => { window.calls.push(JSON.parse(JSON.stringify(c)));
      const ex = (c.audio && c.audio.deviceId) || (c.video && c.video.deviceId); if (ex && window.rejectExact) { const er = new Error("x"); er.name = "OverconstrainedError"; throw er; } return { ok: true }; } }, configurable: true });
  ` + app.slice(s, e) + `;window.gm = getMedia; window.sp = setDevPref; window.gp = devPref;`);
  await evaluate("window.gm('mic', { audio: { channelCount: 1 } })");
  assert.deepEqual(await evaluate("window.calls.pop()"), { audio: { channelCount: 1 } }, "chưa chọn ⇒ không ràng buộc");
  await evaluate("window.sp('mic', 'usb-mic-1')");
  await evaluate("window.gm('mic', { audio: { channelCount: 1 } })");
  assert.deepEqual(await evaluate("window.calls.pop()"), { audio: { channelCount: 1, deviceId: { exact: "usb-mic-1" } } });
  await evaluate("window.sp('cam', 'webcam-9')");
  await evaluate("window.gm('cam', { video: { width: { ideal: 640 } }, audio: false })");
  assert.deepEqual(await evaluate("window.calls.pop()"), { video: { width: { ideal: 640 }, deviceId: { exact: "webcam-9" } }, audio: false });
  await evaluate("window.rejectExact = true; window.calls.length = 0");
  await evaluate("window.gm('mic', { audio: true })");
  assert.equal(await evaluate("window.calls.length"), 2, "thử có ràng buộc rồi thử lại không ràng buộc");
  assert.deepEqual(await evaluate("window.calls[1]"), { audio: true });
  assert.equal(await evaluate("window.gp('mic')"), "", "thiết bị đã rút ⇒ quên lựa chọn");
});

test("ZALO-LOOK: tuỳ chỉnh giao diện áp dụng + nhớ + loại giá trị sai; kéo tay cầm đổi độ rộng cột có giới hạn và nhấp đúp để đặt lại", async (t) => {
  const { evaluate } = await chrome(t);
  const look = readFileSync(`${root}/static/zalo/look.js`, "utf8");
  await evaluate(`
    document.body.style.margin = '0'; document.body.innerHTML = '<div class="app" style="display:grid;grid-template-columns:64px 344px 1fr"><nav></nav><section id="listcol" style="width:344px"></section><main></main></div>';
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });
    window.__store = store;
  ` + look + `;`);
  // 1. giá trị sai bị loại, giá trị đúng được áp dụng và lưu
  const bad = await evaluate(`Look.set({ font: "wingdings", accent: "red", size: 99, bubble: "rounded", lh: "relaxed", bg: "pattern" })`);
  assert.deepEqual(bad, { theme: "auto", font: "zalo", fscope: "chat", size: 0, accent: "blue", bubble: "rounded", lh: "relaxed", bg: "pattern" });
  assert.equal(await evaluate(`document.documentElement.dataset.bubble + "/" + document.documentElement.dataset.chatbg`), "rounded/pattern");
  assert.equal(await evaluate(`document.documentElement.style.getPropertyValue("--chat-lh")`), "1.7");
  await evaluate(`Look.set({ accent: "green", size: 18, font: "mono" })`);
  assert.equal(await evaluate(`document.documentElement.style.getPropertyValue("--accent")`), "#0f7b3f");
  assert.equal(await evaluate(`document.documentElement.style.getPropertyValue("--chat-fs")`), "18px");
  assert.match(await evaluate(`document.documentElement.style.getPropertyValue("--chat-font")`), /Mono/);
  assert.equal(JSON.parse(await evaluate(`window.__store["zalo-look"]`)).accent, "green", "lưu bền");
  await evaluate(`Look.set({ accent: "blue" })`);
  assert.equal(await evaluate(`document.documentElement.style.getPropertyValue("--accent")`), "", "xanh dương = trả về màu gốc của stylesheet");
  await evaluate(`Look.reset()`);
  assert.equal(await evaluate(`document.documentElement.dataset.bubble`), "classic");
  // 2. tay cầm kéo cột
  await evaluate(`Look.installResizers()`);
  assert.equal(await evaluate(`document.querySelectorAll(".resz").length`), 1, "chưa có cột thông tin ⇒ một tay cầm");
  assert.equal(await evaluate(`Look.clamp("--listw", 9999)`), 560);
  assert.equal(await evaluate(`Look.clamp("--listw", 10)`), 220);
  await evaluate(`(() => { const h = document.querySelector(".resz"); h.setPointerCapture = () => {};
    h.dispatchEvent(new PointerEvent("pointerdown", { pointerId: 1, clientX: 408 })); h.dispatchEvent(new PointerEvent("pointermove", { pointerId: 1, clientX: 64 + 300 })); h.dispatchEvent(new PointerEvent("pointerup", { pointerId: 1 })); })()`);
  assert.equal(await evaluate(`document.documentElement.style.getPropertyValue("--listw")`), "300px");
  assert.equal(JSON.parse(await evaluate(`window.__store["zalo-cols"]`))["--listw"], 300, "độ rộng được nhớ");
  await evaluate(`document.querySelector(".resz").dispatchEvent(new MouseEvent("dblclick"))`);
  assert.equal(await evaluate(`document.documentElement.style.getPropertyValue("--listw")`), "", "nhấp đúp ⇒ về mặc định");
});

test("ZALO-LOOK-SYNC: giao diện đồng bộ máy chủ theo tài khoản — máy chủ thắng bản cục bộ, đổi thì đẩy lên (gộp), máy chủ trống thì về mặc định và KHÔNG đẩy bản cục bộ lên khi khởi động", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const look = readFileSync(`${root}/static/zalo/look.js`, "utf8");
  await evaluate(`
    document.body.innerHTML = '<div class="app"></div>';
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });
    window.__store = store; window.saved = []; window.server = { theme: "midnight", accent: "green", size: 16 };
  ` + look + `;`);
  await evaluate(`Look.attach({ load: async () => window.server, save: async (v) => { window.saved.push(v); } })`);
  assert.equal(await evaluate(`document.documentElement.dataset.theme`), "midnight", "máy chủ thắng");
  assert.equal(await evaluate(`Look.get().accent`), "green");
  assert.equal(JSON.parse(await evaluate(`window.__store["zalo-look"]`)).theme, "midnight", "và được nhớ cục bộ");
  assert.equal(await evaluate(`window.saved.length`), 0, "tải về không đẩy ngược lại");
  await evaluate(`Look.set({ bubble: "compact" }); Look.set({ lh: "relaxed" }); Look.set({ bg: "pattern" })`);
  await sleep(700);
  assert.equal(await evaluate(`window.saved.length`), 1, "ba lần đổi liên tiếp gộp thành một lần đẩy");
  assert.deepEqual(await evaluate(`({ b: window.saved[0].bubble, l: window.saved[0].lh, g: window.saved[0].bg, t: window.saved[0].theme })`), { b: "compact", l: "relaxed", g: "pattern", t: "midnight" });
  // máy chủ chưa có gì + bản cục bộ đã tuỳ chỉnh ⇒ về mặc định và KHÔNG tự đẩy bản cục bộ lên
  await evaluate(`window.saved.length = 0; window.server = {}; Look.attach({ load: async () => ({}), save: async (v) => { window.saved.push(v); } })`);
  await sleep(700);
  assert.equal(await evaluate(`window.saved.length`), 0, "máy chủ trống ⇒ KHÔNG tự đẩy bản cục bộ lên khi khởi động");
  assert.equal(await evaluate(`Look.get().bubble`), "classic", "máy chủ trống ⇒ về mặc định");
  await evaluate(`Look.set({ bubble: "compact" })`);
  await sleep(700);
  // lỗi mạng khi tải ⇒ giữ bản cục bộ, không văng
  await evaluate(`Look.attach({ load: async () => { throw new Error("mạng"); }, save: async () => {} })`);
  assert.equal(await evaluate(`Look.get().bubble`), "compact");
});

const wallpaperJs = readFileSync(`${root}/static/zalo/wallpaper-art.js`, "utf8") + "\n" + readFileSync(`${root}/static/zalo/wallpaper.js`, "utf8");
const emojiJs = readFileSync(`${root}/static/zalo/emoji-data.js`, "utf8") + "\n" + readFileSync(`${root}/static/zalo/emoji.js`, "utf8");
const FILE_A = "a".repeat(32) + ".jpg";

test("ZALO-WALLPAPER-0: danh sách mẫu JS khớp danh sách Rust (46), 30 minh hoạ s01–s30 có SVG hợp lệ", async (t) => {
  const rs = readFileSync(`${root}/src/wallpaper.rs`, "utf8");
  const block = /pub const PRESETS: \[&str; (\d+)\] = \[([\s\S]*?)\n\];/.exec(rs);
  const rustIds = [...block[2].replace(/\/\/.*$/gm, "").matchAll(/"([a-z0-9]+)"/g)].map((m) => m[1]);
  assert.equal(rustIds.length, Number(block[1]), "độ dài khai báo = số phần tử");
  const { evaluate } = await chrome(t);
  await evaluate(wallpaperJs);
  const jsIds = await evaluate(`Wallpaper.presetIds()`);
  assert.deepEqual(jsIds.slice().sort(), rustIds.slice().sort(), "JS và Rust phải có CÙNG tập mã mẫu");
  assert.equal(await evaluate(`WallpaperArt.SAMPLES.length`), 30);
  assert.equal(await evaluate(`WallpaperArt.SAMPLES.every((a) => /^s\\d\\d$/.test(a.id) && a.svg.startsWith("<svg") && a.svg.endsWith("</svg>") && a.svg.length < 30000)`), true);
  assert.equal(await evaluate(`new Set(WallpaperArt.SAMPLES.map((a) => a.svg)).size`), 30, "30 hình khác nhau");
  assert.equal(await evaluate(`WallpaperArt.SAMPLES.every((a) => Wallpaper.style({kind:"preset",id:a.id}).background.indexOf("data:image/svg+xml") > 0)`), true);
});

test("ZALO-WALLPAPER-1: chuẩn hoá, ưu tiên riêng > mặc định, kiểu CSS từng loại", async (t) => {
  const { evaluate } = await chrome(t);
  await evaluate(wallpaperJs);
  assert.equal(await evaluate(`JSON.stringify(Wallpaper.normalize({kind:"color",color:"#ABCDEF",x:1}))`), `{"kind":"color","color":"#abcdef"}`);
  for (const bad of [`{kind:"color",color:"red"}`, `{kind:"preset",id:"nope"}`, `{kind:"preset",id:"s31"}`, `{kind:"image",file:"../x.jpg"}`, `{kind:"gradient",from:"#000000",to:"#fff"}`, `null`, `"x"`]) assert.equal(await evaluate(`Wallpaper.normalize(${bad})`), null, bad);
  assert.equal(await evaluate(`Wallpaper.normalize({kind:"preset",id:"s07"}).id`), "s07", "mã minh hoạ hợp lệ");
  assert.equal(await evaluate(`Wallpaper.normalize({kind:"image",file:"${FILE_A}",dim:999,blur:-5}).dim`), 80, "dim bị cắt về 80");
  assert.equal(await evaluate(`Wallpaper.normalize({kind:"gradient",from:"#000000",to:"#ffffff"}).angle`), 160);
  const settings = `{default:{kind:"color",color:"#111111"},chats:{"user|7":{kind:"color",color:"#222222"},"group|7":{kind:"preset",id:"night"}}}`;
  assert.equal(await evaluate(`Wallpaper.resolve(${settings},"user","7").color`), "#222222", "riêng thắng mặc định");
  assert.equal(await evaluate(`Wallpaper.resolve(${settings},"group","7").id`), "night", "user|7 và group|7 là hai khoá khác nhau");
  assert.equal(await evaluate(`Wallpaper.resolve(${settings},"user","8").color`), "#111111", "không có riêng ⇒ mặc định");
  assert.equal(await evaluate(`Wallpaper.resolve({},"user","8")`), null);
  assert.equal(await evaluate(`Wallpaper.resolve(null,"user","8")`), null);
  assert.equal(await evaluate(`Wallpaper.style({kind:"gradient",from:"#000000",to:"#ffffff",angle:90}).background`), "linear-gradient(90deg,#000000,#ffffff)");
  const img = await evaluate(`Wallpaper.style({kind:"image",file:"${FILE_A}",dim:30,blur:4},(f)=>"/u/"+f)`);
  assert.equal(img.dim, 0.3); assert.equal(img.filter, "blur(4px)"); assert.match(img.background, new RegExp(`url\\("/u/${FILE_A}"\\)`));
  assert.equal(await evaluate(`Wallpaper.style({kind:"image",file:"${FILE_A}"},(f)=>f).filter`), "", "không mờ ⇒ không filter");
  assert.equal(await evaluate(`Wallpaper.PRESETS.length`), 16);
  assert.equal(await evaluate(`Wallpaper.PRESETS.every((p)=>Wallpaper.style({kind:"preset",id:p.id}).background.length>10)`), true);
});

test("ZALO-WALLPAPER-2: mount bọc .msgs đúng một lần, show đặt/xoá lớp nền và cờ data-wp", async (t) => {
  const { evaluate } = await chrome(t);
  await evaluate(`document.body.innerHTML='<div id="pane"><div class="msgs" id="msgs">tin</div></div>'; ` + wallpaperJs);
  await evaluate(`window.w1 = Wallpaper.mount(document.getElementById("msgs")); window.w2 = Wallpaper.mount(document.getElementById("msgs"));`);
  assert.equal(await evaluate(`w1 === w2 && document.querySelectorAll(".wp-wrap").length`), 1, "mount lặp lại không bọc thêm");
  assert.equal(await evaluate(`document.getElementById("msgs").parentNode === w1`), true);
  assert.equal(await evaluate(`w1.firstChild.className + "|" + w1.children[1].className`), "wp-layer|wp-dim");
  await evaluate(`Wallpaper.show(w1, {kind:"color",color:"#336699"})`);
  assert.equal(await evaluate(`w1.dataset.wp`), "on"); assert.match(await evaluate(`w1.querySelector(".wp-layer").style.background`), /rgb\(51, 102, 153\)/);
  await evaluate(`Wallpaper.show(w1, {kind:"image",file:"${FILE_A}",dim:40,blur:6},(f)=>"/x/"+f)`);
  assert.match(await evaluate(`w1.querySelector(".wp-dim").style.background`), /rgba\(0, 0, 0, 0\.4\)/);
  assert.equal(await evaluate(`w1.querySelector(".wp-layer").style.filter`), "blur(6px)");
  await evaluate(`Wallpaper.show(w1, {kind:"preset",id:"s20"})`);
  assert.match(await evaluate(`w1.querySelector(".wp-layer").style.background`), /data:image\/svg\+xml/, "minh hoạ dùng làm nền thật");
  await evaluate(`Wallpaper.show(w1, null)`);
  assert.equal(await evaluate(`w1.dataset.wp + "|" + w1.querySelector(".wp-layer").style.background + "|" + w1.querySelector(".wp-dim").style.background`), "||", "xoá hết ⇒ trả về nền mặc định của app");
});

test("ZALO-WALLPAPER-3: nén ảnh lớn, từ chối không phải ảnh", async (t) => {
  const { evaluate } = await chrome(t);
  await evaluate(wallpaperJs);
  const r = await evaluate(`(async () => {
    const c = document.createElement("canvas"); c.width = 4000; c.height = 3000; const g = c.getContext("2d");
    for (let i = 0; i < 400; i++) { g.fillStyle = "hsl(" + (i * 7) + ",70%,50%)"; g.fillRect((i * 97) % 4000, (i * 53) % 3000, 600, 400); }
    const big = await new Promise((res) => c.toBlob(res, "image/png"));
    const out = await Wallpaper.shrink(new File([big], "big.png", { type: "image/png" }));
    const bmp = await createImageBitmap(out);
    let rej = ""; try { await Wallpaper.shrink(new File(["x"], "a.txt", { type: "text/plain" })); } catch (e) { rej = e.message; }
    let gif = ""; try { await Wallpaper.shrink(new File(["x"], "a.gif", { type: "image/gif" })); } catch (e) { gif = e.message; }
    const small = document.createElement("canvas"); small.width = 100; small.height = 80;
    const sb = await new Promise((res) => small.toBlob(res, "image/png"));
    const same = await Wallpaper.shrink(new File([sb], "s.png", { type: "image/png" }));
    return { type: out.type, w: bmp.width, h: bmp.height, size: out.size, rej, gif, untouched: same.size === sb.size && same.type === "image/png" };
  })()`);
  assert.equal(r.type, "image/jpeg"); assert.ok(Math.max(r.w, r.h) <= 1920, `cạnh dài ${r.w}x${r.h}`); assert.ok(r.size <= 3 * 1024 * 1024);
  assert.match(r.rej, /JPEG, PNG hoặc WebP/); assert.match(r.gif, /JPEG, PNG hoặc WebP/); assert.equal(r.untouched, true, "ảnh nhỏ hợp lệ giữ nguyên");
});

test("ZALO-WALLPAPER-4: hộp chọn — bộ sưu tập, màu, ảnh tải lên, ngày/đêm, cả hai bên, lưu/bỏ/huỷ/Esc, lỗi giữ hộp mở", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  await evaluate(`document.body.innerHTML=''; window.saved = []; window.uploads = []; window.failSave = false; window.closedCount = 0; ` + wallpaperJs + `;
    window.open1 = (current, extra) => Wallpaper.openPicker(Object.assign({ title: "T", current, imageUrl: (f) => "/img/" + f, inheritLabel: "Dùng mặc định", mine: ["${FILE_A}"], onClose: () => { window.closedCount++; },
      upload: async (b) => { window.uploads.push({ type: b.type, size: b.size }); return b.size > 0 ? { ok: true, file: "${FILE_A}" } : { error: "anh_rong" }; },
      save: async (e, o) => { window.saved.push({ e, o }); return window.failSave ? { error: "loi_gia" } : { ok: true }; } }, extra || {}));`);
  // 0) bố cục như Zalo: ô chụp/chọn ảnh, ô «không có», 30 minh hoạ, 16 màu/hoạ tiết
  await evaluate(`open1(null)`);
  assert.equal(await evaluate(`document.querySelector('[role=dialog]').getAttribute("aria-modal")`), "true");
  assert.equal(await evaluate(`document.querySelectorAll(".wp-tab").length`), 6);
  assert.equal(await evaluate(`document.querySelector(".wp-tab.on").textContent`), "Bộ sưu tập");
  assert.equal(await evaluate(`document.querySelectorAll(".wp-pr").length`), 2 + 30 + 16);
  assert.equal(await evaluate(`document.querySelector(".wp-pr.cam").getAttribute("aria-label")`), "Chọn ảnh của tôi");
  assert.equal(await evaluate(`document.querySelector(".wp-pr.none").classList.contains("on")`), true, "chưa có nền ⇒ ô «không có» đang chọn");
  assert.equal(await evaluate(`document.getElementById("wp-both")`), null, "không bật «cả hai bên» khi bên kia không hỗ trợ");
  // 1) ngày/đêm: chỉ đổi cách xem trước
  await evaluate(`document.getElementById("wp-night").click()`);
  assert.equal(await evaluate(`document.querySelector(".wp-preview").dataset.night`), "1");
  await evaluate(`document.getElementById("wp-night").click()`); assert.equal(await evaluate(`document.querySelector(".wp-preview").dataset.night`), "");
  // 2) chọn minh hoạ → Lưu
  await evaluate(`document.querySelector('.wp-pr[aria-label="Hoa đào"]').click(); document.getElementById("wp-save").click()`); await sleep(50);
  assert.deepEqual(await evaluate(`window.saved[0]`), { e: { kind: "preset", id: "s20" }, o: { both: false } });
  assert.equal(await evaluate(`document.getElementById("wp-dlg")`), null, "lưu xong đóng hộp"); assert.equal(await evaluate(`window.closedCount`), 1);
  // 3) tab Màu: chọn màu có sẵn
  await evaluate(`open1(null); document.querySelectorAll(".wp-tab")[1].click(); document.querySelectorAll(".wp-sw")[3].click(); document.getElementById("wp-save").click()`); await sleep(50);
  assert.deepEqual(await evaluate(`window.saved[1].e`), { kind: "color", color: "#e3f5ea" });
  // 4) mở lại với mẫu hiện có → thấy đang chọn; đổi sang mẫu khác
  await evaluate(`open1({kind:"preset",id:"waves"})`);
  assert.equal(await evaluate(`document.querySelector(".wp-pr.on").getAttribute("aria-label")`), "Sóng");
  await evaluate(`document.querySelector('.wp-pr[aria-label="Đêm"]').click(); document.getElementById("wp-save").click()`); await sleep(50);
  assert.deepEqual(await evaluate(`window.saved[2].e`), { kind: "preset", id: "night" });
  // 5) tải ảnh lên (ảnh thật tạo bằng canvas) → có thanh tối/mờ → lưu kèm dim/blur; «Ảnh đã dùng» chọn lại được
  await evaluate(`open1(null); document.querySelectorAll(".wp-tab")[3].click();`);
  assert.equal(await evaluate(`document.querySelectorAll(".wp-pr.mine").length`), 1, "có ảnh đã dùng để chọn lại");
  await evaluate(`(async () => { const c = document.createElement("canvas"); c.width = 50; c.height = 40; c.getContext("2d").fillRect(0, 0, 50, 40);
    const b = await new Promise((r) => c.toBlob(r, "image/png")); const dt = new DataTransfer(); dt.items.add(new File([b], "p.png", { type: "image/png" }));
    const input = document.querySelector('#wp-dlg input[type=file]'); input.files = dt.files; input.dispatchEvent(new Event("change")); })()`);
  await sleep(300);
  assert.equal(await evaluate(`window.uploads.length`), 1); assert.equal(await evaluate(`window.uploads[0].type`), "image/png");
  assert.equal(await evaluate(`document.querySelectorAll('.wp-body input[type=range]').length`), 2, "có thanh độ tối và độ mờ");
  await evaluate(`const r = document.querySelectorAll('.wp-body input[type=range]'); r[0].value = "45"; r[0].dispatchEvent(new Event("input")); r[1].value = "7"; r[1].dispatchEvent(new Event("input"));`);
  assert.match(await evaluate(`document.querySelector(".wp-preview .wp-dim").style.background`), /0\.45/);
  await evaluate(`document.getElementById("wp-save").click()`); await sleep(50);
  assert.deepEqual(await evaluate(`window.saved[3].e`), { kind: "image", file: FILE_A, dim: 45, blur: 7 });
  await evaluate(`open1(null); document.querySelectorAll(".wp-tab")[3].click(); document.querySelector(".wp-pr.mine").click(); document.getElementById("wp-save").click()`); await sleep(50);
  assert.equal(await evaluate(`window.saved[4].e.file`), FILE_A); assert.equal(await evaluate(`window.saved[4].e.dim`), 20);
  // 6) ô chụp/chọn ảnh ở bộ sưu tập mở hộp chọn tệp; ảnh sai loại → lỗi, không gọi upload
  await evaluate(`open1(null); window.fileClicks = 0; document.querySelector('#wp-dlg input[type=file]').addEventListener("click", (e) => { window.fileClicks++; e.preventDefault(); }); document.querySelector(".wp-pr.cam").click();`);
  assert.equal(await evaluate(`window.fileClicks`), 1);
  await evaluate(`const dt = new DataTransfer(); dt.items.add(new File(["x"], "a.gif", { type: "image/gif" })); const input = document.querySelector('#wp-dlg input[type=file]'); input.files = dt.files; input.dispatchEvent(new Event("change"));`);
  await sleep(150);
  assert.match(await evaluate(`document.querySelector(".wp-msg").textContent`), /JPEG, PNG hoặc WebP/); assert.equal(await evaluate(`window.uploads.length`), 1);
  // 7) Lưu khi chưa chọn gì ⇒ nhắc; «Bỏ» gửi null; lỗi lưu ⇒ hộp còn mở và báo lỗi
  await evaluate(`document.getElementById("wp-save").click()`);
  assert.match(await evaluate(`document.querySelector(".wp-msg").textContent`), /chọn một hình nền/);
  assert.equal(await evaluate(`window.saved.length`), 5, "chưa chọn thì không gửi");
  await evaluate(`window.failSave = true; document.getElementById("wp-clear").click()`); await sleep(80);
  assert.equal(await evaluate(`window.saved[5].e`), null); assert.notEqual(await evaluate(`document.getElementById("wp-dlg")`), null, "lỗi ⇒ giữ hộp");
  assert.match(await evaluate(`document.querySelector(".wp-msg").textContent`), /loi_gia/);
  // 8) «Đổi cho cả hai bên»: chỉ khi bên kia hỗ trợ; giá trị gửi kèm
  await evaluate(`window.failSave = false; document.getElementById("wp-cancel").click(); open1(null, { both: { label: "Đổi hình nền cho cả hai bên", checked: true } });`);
  assert.equal(await evaluate(`document.getElementById("wp-both").checked`), true);
  await evaluate(`document.getElementById("wp-both").click(); document.querySelector('.wp-pr[aria-label="Núi sương mai"]').click(); document.getElementById("wp-save").click()`); await sleep(50);
  assert.deepEqual(await evaluate(`window.saved[6]`), { e: { kind: "preset", id: "s02" }, o: { both: false } }, "bỏ tích ⇒ chỉ phía mình");
  // 9) Esc đóng; Huỷ đóng; mỗi lần chỉ một hộp
  await evaluate(`open1(null); document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  assert.equal(await evaluate(`document.getElementById("wp-dlg")`), null);
  await evaluate(`open1(null); open1(null);`); assert.equal(await evaluate(`document.querySelectorAll("#wp-dlg").length`), 1);
  await evaluate(`document.getElementById("wp-cancel").click()`); assert.equal(await evaluate(`document.getElementById("wp-dlg")`), null);
});

test("ZALO-EMOJI-1: dữ liệu emoji đủ nhóm, tìm kiếm không phân biệt dấu + từ khoá tiếng Việt, dùng gần đây", async (t) => {
  const { evaluate } = await chrome(t);
  await evaluate(`const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });` + emojiJs);
  const total = await evaluate(`Emoji.index().length`);
  assert.ok(total >= 1300, `chỉ có ${total} emoji`);
  assert.deepEqual(await evaluate(`EmojiData.categories.map((c) => c.id)`), ["smileys", "people", "animals", "food", "activities", "travel", "objects", "symbols", "flags"]);
  assert.equal(await evaluate(`EmojiData.categories.every((c) => c.items.length > 0 && c.items.every((i) => i.length === 3 && typeof i[0] === "string" && i[0].length >= 1 && i[1]))`), true);
  assert.equal(await evaluate(`new Set(Emoji.index().map((e) => e.ch)).size`), total, "không trùng emoji");
  const has = async (q, ch) => assert.ok((await evaluate(`Emoji.search(${JSON.stringify(q)}).map((e) => e.ch)`)).includes(ch), `“${q}” phải ra ${ch}`);
  await has("tim", "❤️"); await has("cuoi", "😂"); await has("cười", "😀"); await has("CƯỜI RA NƯỚC MẮT", "😂"); await has("heart", "❤️"); await has("khoc", "😭");
  await has("meo", "🐱"); await has("pho", "🍜"); await has("bia", "🍺"); await has("viet nam", "🇻🇳"); await has("thich", "👍"); await has("xe may", "🏍️");
  assert.deepEqual(await evaluate(`Emoji.search("zzzkhongco")`), []); assert.deepEqual(await evaluate(`Emoji.search("   ")`), []);
  assert.equal(await evaluate(`Emoji.search("meo huu").length`), 0, "mọi từ phải khớp (AND)");
  assert.equal(await evaluate(`Emoji.strip("Đường Phố Việt")`), "duong pho viet");
  // dùng gần đây: mới nhất trước, không trùng, tối đa 32
  await evaluate(`Emoji.remember("😀"); Emoji.remember("🔥"); Emoji.remember("😀");`);
  assert.deepEqual(await evaluate(`Emoji.recent()`), ["😀", "🔥"]);
  await evaluate(`for (let i = 0; i < 40; i++) Emoji.remember(String.fromCodePoint(0x1F600 + i));`);
  assert.equal(await evaluate(`Emoji.recent().length`), 32);
  assert.equal(await evaluate(`Emoji.recent()[0]`), String.fromCodePoint(0x1F600 + 39));
  await evaluate(`localStorage.setItem("emoji-recent", "không phải json")`); assert.deepEqual(await evaluate(`Emoji.recent()`), [], "dữ liệu hỏng ⇒ rỗng, không văng");
});

test("ZALO-EMOJI-2: bảng emoji — nhóm, tìm kiếm, chọn nhiều, phím mũi tên, Esc, bấm ra ngoài, một bảng", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  await evaluate(`document.head.insertAdjacentHTML("beforeend", "<style>" + ${JSON.stringify(readFileSync(`${root}/static/zalo/app.css`, "utf8"))} + "</style>"); document.body.innerHTML='<textarea id="in"></textarea><button id="anchor" style="position:fixed;left:300px;top:300px">😀</button>'; window.picked = []; window.closedN = 0;
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });` + emojiJs +
    `;window.openE = () => Emoji.open({ anchor: document.getElementById("anchor"), keepOpen: true, onPick: (c) => window.picked.push(c), onClose: () => { window.closedN++; } });`);
  await evaluate(`openE()`);
  assert.equal(await evaluate(`document.querySelectorAll(".ep-t").length`), 9, "chưa có «gần đây» ⇒ 9 nhóm");
  assert.ok(await evaluate(`document.querySelectorAll(".ep-e").length`) >= 1300);
  assert.equal(await evaluate(`document.activeElement.className`), "ep-q", "mở ra là gõ tìm được ngay");
  const rect = await evaluate(`(() => { const r = document.getElementById("emoji-panel").getBoundingClientRect(); return { l: r.left, t: r.top, r: r.right, b: r.bottom, w: innerWidth, h: innerHeight }; })()`);
  assert.ok(rect.l >= 0 && rect.t >= 0 && rect.r <= rect.w && rect.b <= rect.h, "bảng nằm trọn trong cửa sổ: " + JSON.stringify(rect));
  // chọn → gọi onPick, giữ mở, nhớ vào «gần đây» và hiện nhóm mới
  await evaluate(`document.querySelector('.ep-e[aria-label$="— fire"]').click(); document.querySelector('.ep-e[aria-label$="— fire"]').click();`);
  assert.deepEqual(await evaluate(`window.picked`), ["🔥", "🔥"], "chọn liên tiếp được");
  assert.equal(await evaluate(`!!document.getElementById("emoji-panel")`), true, "keepOpen");
  assert.equal(await evaluate(`document.querySelector(".ep-t").getAttribute("aria-label")`), "Dùng gần đây");
  assert.equal(await evaluate(`document.querySelectorAll(".ep-g")[0].children.length`), 1);
  // tìm kiếm: ẩn thanh nhóm, hiện số kết quả, và báo khi không có
  await evaluate(`(() => { const q = document.querySelector(".ep-q"); q.value = "khóc"; q.dispatchEvent(new Event("input")); })()`);
  assert.equal(await evaluate(`document.querySelector(".ep-tabs").hidden`), true);
  assert.match(await evaluate(`document.querySelector(".ep-h").textContent`), /^Kết quả \(\d+\)$/);
  assert.ok(await evaluate(`[...document.querySelectorAll(".ep-e")].some((b) => b.textContent === "😭")`));
  await evaluate(`(() => { const q = document.querySelector(".ep-q"); q.value = "zzzkhongco"; q.dispatchEvent(new Event("input")); })()`);
  assert.match(await evaluate(`document.querySelector(".ep-none").textContent`), /Không thấy emoji nào khớp/);
  await evaluate(`(() => { const q = document.querySelector(".ep-q"); q.value = ""; q.dispatchEvent(new Event("input")); })()`);
  assert.equal(await evaluate(`document.querySelector(".ep-tabs").hidden`), false, "xoá ô tìm ⇒ về lại các nhóm");
  // bấm biểu tượng nhóm ⇒ cuộn tới đúng nhóm
  await evaluate(`document.querySelector('.ep-t[data-cat="food"]').click()`); await sleep(100);
  assert.ok(await evaluate(`(() => { const h = document.getElementById("ep-food"), s = document.querySelector(".ep-scroll"); return Math.abs(h.getBoundingClientRect().top - s.getBoundingClientRect().top) < 40; })()`), "cuộn tới nhóm Đồ ăn");
  // phím mũi tên: Xuống từ ô tìm → ô đầu; phải/xuống di chuyển; lên ở hàng đầu về ô tìm
  await evaluate(`document.querySelector(".ep-q").focus(); document.querySelector(".ep-q").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));`);
  assert.equal(await evaluate(`document.activeElement.classList.contains("ep-e")`), true);
  await evaluate(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));`);
  assert.equal(await evaluate(`[...document.querySelectorAll(".ep-e")].indexOf(document.activeElement)`), 1);
  await evaluate(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));`);
  assert.equal(await evaluate(`[...document.querySelectorAll(".ep-e")].indexOf(document.activeElement)`), 9, "xuống = +8 cột");
  await evaluate(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));`);
  await evaluate(`document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));`);
  assert.equal(await evaluate(`document.activeElement.className`), "ep-q", "lên khỏi hàng đầu ⇒ về ô tìm");
  // mở lần nữa không tạo bảng thứ hai; Esc đóng; bấm ra ngoài đóng; bấm nút neo không tự đóng
  await evaluate(`openE()`); assert.equal(await evaluate(`document.querySelectorAll("#emoji-panel").length`), 1);
  await evaluate(`document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))`);
  assert.equal(await evaluate(`document.getElementById("emoji-panel")`), null);
  await evaluate(`openE()`); await sleep(20);
  await evaluate(`document.getElementById("anchor").dispatchEvent(new MouseEvent("mousedown", { bubbles: true }))`); assert.equal(await evaluate(`!!document.getElementById("emoji-panel")`), true, "bấm nút neo không đóng (để nút tự bật/tắt)");
  await evaluate(`document.getElementById("in").dispatchEvent(new MouseEvent("mousedown", { bubbles: true }))`); assert.equal(await evaluate(`document.getElementById("emoji-panel")`), null, "bấm ra ngoài ⇒ đóng");
  assert.ok(await evaluate(`window.closedN`) >= 3);
  // không keepOpen ⇒ chọn xong đóng
  await evaluate(`Emoji.open({ anchor: document.getElementById("anchor"), onPick: (c) => window.picked.push(c) }); document.querySelector(".ep-e").click();`);
  assert.equal(await evaluate(`document.getElementById("emoji-panel")`), null);
});

test("ZALO-EMOJI-3: thanh cảm xúc — hàng nhanh, «⌄» mở toàn bộ, chọn, làm nổi cảm xúc của mình", async (t) => {
  const { evaluate } = await chrome(t);
  await evaluate(`document.body.innerHTML=''; window.rxp = [];` + emojiJs);
  await evaluate(`window.q = [{key:"heart",emoji:"❤️",label:"Yêu thích"},{key:"like",emoji:"👍",label:"Thích"}]; window.all = q.concat([{key:"beer",emoji:"🍺",label:"Bia"},{key:"rose",emoji:"🌹",label:"Hoa hồng"}]);
    window.bar = Emoji.reactionBar({ quick: q, all: all, mine: "like", onPick: (k, r) => window.rxp.push(k + ":" + r.emoji) }); document.body.append(bar);`);
  assert.equal(await evaluate(`bar.querySelectorAll(".rx-row .rx-b").length`), 2);
  assert.equal(await evaluate(`bar.querySelector(".rx-all").hidden`), true);
  assert.equal(await evaluate(`bar.querySelector('.rx-b[data-key="like"]').classList.contains("mine")`), true, "cảm xúc mình đã thả được làm nổi");
  assert.equal(await evaluate(`bar.querySelector('.rx-b[data-key="heart"]').classList.contains("mine")`), false);
  await evaluate(`bar.querySelector(".rx-more").click()`);
  assert.equal(await evaluate(`bar.querySelector(".rx-all").hidden`), false); assert.equal(await evaluate(`bar.querySelector(".rx-more").getAttribute("aria-expanded")`), "true");
  assert.equal(await evaluate(`bar.querySelectorAll(".rx-all .rx-b").length`), 4);
  await evaluate(`bar.querySelector('.rx-all .rx-b[data-key="beer"]').click(); bar.querySelector('.rx-row .rx-b[data-key="heart"]').click();`);
  assert.deepEqual(await evaluate(`window.rxp`), ["beer:🍺", "heart:❤️"]);
  await evaluate(`bar.querySelector(".rx-more").click()`); assert.equal(await evaluate(`bar.querySelector(".rx-all").hidden`), true, "bấm lại thì thu gọn");
  assert.equal(await evaluate(`Emoji.reactionBar({ quick: q, all: q, onPick() {} }).querySelector(".rx-more")`), null, "không có gì để mở rộng ⇒ không có nút «⌄»");
  assert.equal(await evaluate(`Emoji.reactionBar({ quick: [], all: [] }).querySelectorAll(".rx-b").length`), 0);
});

test("ZALO-EMOJI-4: bảng cảm xúc trong app.js khớp bảng Rust (54), mọi mục có emoji + nhãn, mã không trùng", async () => {
  const rs = readFileSync(`${root}/src/zalo/rich_text.rs`, "utf8");
  const block = /pub const REACTION_ICONS[\s\S]*?\n\];/.exec(rs)[0];
  const rust = [...block.matchAll(/\("([a-z_0-9]+)", (\d+), "([^"]+)"\)/g)].map((m) => ({ key: m[1], code: m[3] }));
  const appJs = readFileSync(`${root}/static/zalo/app.js`, "utf8");
  const table = /const REACTIONS = \[([\s\S]*?)\n\];/.exec(appJs)[1];
  const js = [...table.matchAll(/\{ key: "([a-z_0-9]+)", code: ("(?:[^"\\]|\\.)*"), emoji: "([^"]+)", label: "([^"]+)" \}/g)].map((m) => ({ key: m[1], code: JSON.parse(m[2]), emoji: m[3], label: m[4] }));
  assert.equal(rust.length, 54); assert.equal(js.length, rust.length, "mỗi cảm xúc Rust phải có trong bảng giao diện");
  assert.deepEqual(js.map((r) => [r.key, r.code]), rust.map((r) => [r.key, r.code]), "cùng thứ tự, cùng khoá, cùng mã Zalo");
  assert.equal(new Set(js.map((r) => r.code)).size, js.length, "mã Zalo không trùng");
  assert.ok(js.every((r) => r.emoji && r.label), "đủ emoji và nhãn");
  for (const k of ["heart", "like", "dislike", "haha", "love", "handclap", "big_laugh"]) assert.ok(js.some((r) => r.key === k), "thiếu cảm xúc nhanh " + k);
});

test("ZALO-FONT: chọn phông Arial/Times New Roman…; áp khung chat hoặc cả giao diện; phông lạ bị loại; dò phông đã cài", async (t) => {
  const { evaluate } = await chrome(t);
  const look = readFileSync(`${root}/static/zalo/look.js`, "utf8");
  await evaluate(`document.body.innerHTML = '<div class="app"></div>'; const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });` + look);
  const css = (name) => evaluate(`document.documentElement.style.getPropertyValue(${JSON.stringify(name)})`);
  const rust = readFileSync(`${root}/src/store.rs`, "utf8");
  const allowed = [...(/\("font", &\[([^\]]+)\]\)/.exec(rust)[1]).matchAll(/"([a-z]+)"/g)].map((m) => m[1]);
  assert.deepEqual((await evaluate(`Look.OPTS.font.map((o) => o[0])`)).slice().sort(), allowed.slice().sort(), "danh sách phông JS = danh sách Rust chấp nhận");
  assert.ok(allowed.length >= 20);
  for (const [key, expect] of [["arial", /Arial/], ["times", /Times New Roman/], ["georgia", /Georgia/], ["verdana", /Verdana/], ["tahoma", /Tahoma/], ["couriernew", /Courier New/], ["comic", /Comic Sans MS/]]) {
    await evaluate(`Look.set({ font: "${key}", fscope: "chat" })`);
    assert.match(await css("--chat-font"), expect, key);
    assert.equal(await css("--font"), "", "chỉ khung chat ⇒ không đụng --font toàn app");
  }
  await evaluate(`Look.set({ font: "times", fscope: "all" })`);
  assert.match(await css("--font"), /Times New Roman/); assert.match(await css("--chat-font"), /Times New Roman/);
  await evaluate(`Look.set({ fscope: "chat" })`); assert.equal(await css("--font"), "", "về «chỉ khung chat» ⇒ trả --font");
  await evaluate(`Look.set({ font: "arial", fscope: "all" }); Look.set({ font: "zalo" })`);
  assert.equal(await css("--font") + "|" + await css("--chat-font"), "|", "về mặc định Zalo ⇒ gỡ cả hai");
  assert.equal(await evaluate(`Look.set({ font: "wingdings" }).font`), "zalo", "phông không có trong danh sách bị loại");
  assert.equal(await evaluate(`Look.set({ fscope: "everything" }).fscope`), "chat");
  assert.equal(JSON.parse(await evaluate(`localStorage.getItem("zalo-look")`)).fscope, "chat");
  // dò phông: phông chắc chắn không tồn tại ⇒ false; họ chung luôn true
  assert.equal(await evaluate(`Look.fontAvailable("zalo") && Look.fontAvailable("system") && Look.fontAvailable("serif")`), true);
  assert.equal(await evaluate(`(Look.FONTS.__probe = '"Phong Khong Ton Tai 12345", serif', Look.fontAvailable("__probe"))`), false, "phông chưa cài ⇒ phát hiện được");
  assert.equal(await evaluate(`Look.fontAvailable("khong-co-trong-bang")`), false);
});

test("ZALO-POLL: thẻ bình chọn nhóm vẽ phương án/số phiếu, đổi phiếu gửi đúng vote_poll, chỉ một thẻ cho mỗi bình chọn", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ps = app.indexOf("// ---- Thẻ bình chọn nhóm"), pe = app.indexOf("function renderMsgs() {");
  assert.ok(hs > 0 && ps > 0 && pe > ps, "không trích được mã thẻ bình chọn");
  await evaluate(`
    window.sent = []; window.state = { closed: false };
    var api = async (url, method, body) => { if (method === "POST") { window.sent.push({ url, body }); return { ok: true }; }
      return { polls: [{ poll_id: "9", question: "Ăn gì?", closed: window.state.closed, multi: false, anonymous: true, num_vote: 3, options: [{ option_id: 1, content: "Phở", votes: 2 }, { option_id: 2, content: "Bún", votes: 1 }] }] }; };
  ` + app.slice(hs, he) + app.slice(ps, pe) + `;window.card = document.createElement("div"); document.body.append(window.card);`);
  await evaluate("renderPollCard(window.card, 'g1', '9')"); await sleep(100);
  assert.equal(await evaluate("window.card.querySelector('.poll-q').textContent"), "Ăn gì?");
  assert.equal(await evaluate("window.card.querySelector('.poll-sub').textContent"), "3 người đã bình chọn · Ẩn danh");
  assert.deepEqual(await evaluate("[...window.card.querySelectorAll('.poll-opt')].map((o) => [o.querySelector('.poll-label').textContent, o.querySelector('.poll-count').textContent, o.classList.contains('leader'), o.querySelector('.poll-bar').style.width])"),
    [["Phở", "2", true, "100%"], ["Bún", "1", false, "50%"]]);
  await evaluate("window.card.querySelector('.poll-change').click()");
  await evaluate("window.card.querySelector('.poll-form button, button:not(.poll-change)').click()");
  assert.equal(await evaluate("window.card.querySelector('.poll-sub').textContent"), "Hãy chọn ít nhất một phương án.", "chưa chọn thì không gửi");
  assert.equal(await evaluate("window.sent.length"), 0);
  await evaluate("window.card.querySelector('input[value=\"2\"]').click(); window.card.querySelector('button:not(.poll-change)').click()"); await sleep(150);
  assert.deepEqual(await evaluate("window.sent"), [{ url: "/api/svc/vote_poll", body: { poll_id: "9", option_ids: "2" } }]);
  assert.equal(await evaluate("!!window.card.querySelector('.poll-change')"), true, "gửi xong vẽ lại thẻ");
  await evaluate("window.state.closed = true; renderPollCard(window.card, 'g1', '9')"); await sleep(100);
  assert.equal(await evaluate("window.card.querySelector('.poll-change')"), null, "bình chọn đã đóng thì không cho đổi phiếu");
  assert.equal(await evaluate("(() => { const l = lastPollEvent([{ kind: 'system', poll_id: '9', n: 1 }, { kind: 'text' }, { kind: 'system', poll_id: '9', n: 2 }, { kind: 'system', poll_id: '7', n: 3 }]); return l['9'].n + ',' + l['7'].n; })()"), "2,3");
});

test("ZALO-NOTIFY-TYPING: thông báo chỉ khi bật + tab ẩn; báo «đang soạn» nhịp 4 giây, không gửi khi ô trống", async (t) => {
  const { evaluate } = await chrome(t);
  const ns = app.indexOf("// ---- Thông báo trình duyệt"), ne = app.indexOf("function beep() {");
  assert.ok(ns > 0 && ne > ns, "không trích được mã thông báo/đang soạn");
  await evaluate(`
    window.shown = []; window.posts = []; const store = {}; var S = { cur: { type: "user", id: "42" } }; var toast = () => {}; var convName = (c) => c.name;
    Object.defineProperty(window, "localStorage", { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); } }, configurable: true });
    window.Notification = function (title, o) { window.shown.push([title, o.body, o.tag]); this.close = () => {}; }; Notification.permission = "default"; Notification.requestPermission = async () => (Notification.permission = window.willGrant ? "granted" : "denied");
    var hidden = true; Object.defineProperty(document, "hidden", { get: () => hidden, configurable: true }); window.setHidden = (v) => { hidden = v; };
    var $ = (id) => ({ value: window.boxText || "", textContent: window.boxText || "" }); var api = async (u, m, b) => { window.posts.push([u, m, b]); return {}; };
  ` + app.slice(ns, ne));
  await evaluate("notifyIncoming({ name: 'An' }, { text: 'chào' }, 'user', '42')");
  assert.equal(await evaluate("window.shown.length"), 0, "chưa bật thì không báo");
  assert.equal(await evaluate("setNotifyPref(true)"), false, "trình duyệt từ chối ⇒ không bật");
  await evaluate("window.willGrant = true");
  assert.equal(await evaluate("setNotifyPref(true)"), true);
  await evaluate("setHidden(false); notifyIncoming({ name: 'An' }, { text: 'chào' }, 'user', '42')");
  assert.equal(await evaluate("window.shown.length"), 0, "tab đang xem thì không báo");
  await evaluate("setHidden(true); notifyIncoming({ name: 'An' }, { text: 'x'.repeat(300) }, 'user', '42')");
  assert.deepEqual(await evaluate("window.shown.map((x) => [x[0], x[1].length, x[2]])"), [["An", 120, "user|42"]]);
  await evaluate("setNotifyPref(false)");
  await evaluate("notifyIncoming({ name: 'An' }, { text: 'sau khi tắt' }, 'user', '42')");
  assert.equal(await evaluate("window.shown.length"), 1, "tắt rồi thì không báo nữa");
  // đang soạn: ô trống không gửi; có chữ gửi một lần, trong 4 giây không gửi lại
  await evaluate("window.boxText = ''; sendTyping()");
  assert.equal(await evaluate("window.posts.length"), 0);
  await evaluate("window.boxText = 'a'; sendTyping(); sendTyping(); sendTyping()");
  assert.deepEqual(await evaluate("window.posts"), [["/api/svc/send_typing_event", "POST", { thread_id: "42", type: "user" }]]);
  await evaluate("typingAt -= 4001; sendTyping()");
  assert.equal(await evaluate("window.posts.length"), 2, "qua 4 giây thì gửi lại");
});

test("ZALO-PIN: danh sách ghim đọc từ máy chủ (u/g), hội thoại ghim lên đầu, ghim/bỏ ghim gửi đúng dịch vụ, chỉ đọc lại sau 30 giây", async (t) => {
  const { evaluate } = await chrome(t);
  const ps = app.indexOf("// Hội thoại ghim:"), pe = app.indexOf("async function svcRead(action, body) {");
  assert.ok(ps > 0 && pe > ps, "không trích được mã ghim");
  await evaluate(`
    window.calls = []; window.reply = { version: 3, conversations: ["u42", "g7", "m1", "bậy"] };
    var S = {}; var svcRead = async (a, b) => { window.calls.push([a, b]); return window.reply; };
  ` + app.slice(ps, pe) + ";window.rk = (r) => r.thread_type + '|' + r.thread_id;");
  await evaluate("loadPins(true)");
  assert.deepEqual(await evaluate("[...S.pins].sort()"), ["group|7", "user|42"], "bỏ qua m1 và giá trị rác");
  await evaluate("loadPins(); loadPins()");
  assert.equal(await evaluate("window.calls.length"), 1, "trong 30 giây không hỏi lại");
  await evaluate("window.reply = [\"u9\"]; loadPins(true)");
  assert.deepEqual(await evaluate("[...S.pins]"), ["user|9"], "dạng mảng trần cũng đọc được; ép đọc lại thì lấy bản mới");
  assert.ok(app.includes("S.pins.has(rowKey(b)) - S.pins.has(rowKey(a))"), "renderList phải sắp ghim lên đầu đúng biểu thức này");
  // sắp xếp đúng như renderList: ghim trước, trong cùng nhóm theo thời gian mới nhất
  assert.deepEqual(await evaluate(`(() => { S.pins = new Set(["user|9"]); const l = [{ thread_type: "user", thread_id: "1", last_ts: 50 }, { thread_type: "user", thread_id: "9", last_ts: 1 }, { thread_type: "group", thread_id: "2", last_ts: 60 }];
    l.sort((a, b) => (S.pins.has(rk(b)) - S.pins.has(rk(a))) || ((b.last_ts || 0) - (a.last_ts || 0))); return l.map((x) => x.thread_id); })()`), ["9", "2", "1"]);
});

test("ZALO-CLEAN-PREVIEW: «Dọn ngay» xem trước, không có gì thì không xóa, từ chối xác nhận thì không xóa, đồng ý mới gọi dọn thật", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const fs_ = app.indexOf("function fmtSize"), fe = app.indexOf("\n", fs_);
  const ss = app.indexOf("const section = (id, title"), se = app.indexOf("\n", ss);
  const ds = app.indexOf("// Dữ liệu và tự xóa:"), de = app.indexOf("\n}\n", app.indexOf("async function setData()")) + 3;
  assert.ok(hs > 0 && fs_ > 0 && ss > 0 && ds > 0 && de > ds, "không trích được mã màn Dữ liệu");
  await evaluate(`
    var $ = (id) => document.getElementById(id); var svg = () => document.createElement("span");
    window.calls = []; window.asked = []; window.answer = true; window.preview = { ok: true, report: { messages_deleted: 0, files_deleted: 0, freed_bytes: 0 } };
    window.confirm = (m) => { window.asked.push(m); return window.answer; };
    var api = async (url, method, body) => { window.calls.push(url);
      if (url === "/api/retention/preview") return window.preview;
      if (url === "/api/retention/run") return { ok: true, report: { messages_deleted: 5, files_deleted: 2, freed_bytes: 3000 } };
      return { settings: { messages_days: 365, max_per_thread: 20000, files_days: 30, sync_days: 7, mode: "local", stream_ttl_s: 600, auto_photo: false, max_cache_mb: 0 }, usage: { messages: 3, threads: 1, messages_bytes: 10, files_bytes: 2048 } }; };
  ` + app.slice(hs, he) + app.slice(fs_, fe) + "\n" + app.slice(ss, se) + "\n" + app.slice(ds, de) + `;window.go = async () => { const el = await setData(); document.body.append(el); };window.click = () => [...document.querySelectorAll("button")].find((b) => b.textContent === "Dọn ngay").click();`);
  await evaluate("window.go()");
  await evaluate("window.click()"); await sleep(100);
  assert.deepEqual(await evaluate("window.calls.filter((u) => u.includes('retention/'))"), ["/api/retention/preview"], "không có gì để dọn ⇒ không gọi dọn thật");
  assert.equal(await evaluate("window.asked.length"), 0);
  await evaluate("window.calls.length = 0; window.preview = { ok: true, report: { messages_deleted: 5, files_deleted: 2, freed_bytes: 3000 } }; window.answer = false; window.click()"); await sleep(100);
  assert.deepEqual(await evaluate("window.calls"), ["/api/retention/preview"], "từ chối xác nhận ⇒ không xóa");
  assert.match(await evaluate("window.asked[0]"), /5 tin nhắn và 2 tệp/, "hộp xác nhận nêu đúng số lượng");
  assert.equal(await evaluate("[...document.querySelectorAll('button')].find((b) => b.textContent === 'Dọn ngay').disabled"), false, "nút được mở lại");
  await evaluate("window.calls.length = 0; window.answer = true; window.click()"); await sleep(150);
  assert.deepEqual(await evaluate("window.calls"), ["/api/retention/preview", "/api/retention/run"], "đồng ý ⇒ dọn thật");
  await evaluate("window.calls.length = 0; window.preview = { error: 'loi_gia' }; window.click()"); await sleep(100);
  assert.deepEqual(await evaluate("window.calls"), ["/api/retention/preview"], "xem trước lỗi ⇒ không xóa mù");
});

test("ZALO-PROFILE: form sửa hồ sơ chỉ gửi ô đã điền, hỏi xác nhận, báo lỗi và mở lại nút khi thất bại", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ps = app.indexOf("// Sửa hồ sơ:"), pe = app.indexOf("async function setAccount() {");
  assert.ok(hs > 0 && ps > 0 && pe > ps, "không trích được mã sửa hồ sơ");
  await evaluate(`
    window.sent = []; window.answer = true; window.fail = false; window.rendered = [];
    var nameOfUser = (p) => p.displayName || ""; var toast = () => {}; var renderSettings = (id) => window.rendered.push(id);
    window.confirm = () => window.answer;
    var svcRead = async (a, b) => { window.sent.push([a, b]); if (window.fail) throw new Error("loi_gia"); return {}; };
  ` + app.slice(hs, he) + app.slice(ps, pe) + `;document.body.append(profileForm({ displayName: "An" }));
    window.set = (id, v) => { const e = document.getElementById(id); e.value = v; }; window.save = () => [...document.querySelectorAll("button")].find((b) => b.textContent === "Lưu hồ sơ").click();`);
  assert.equal(await evaluate("document.getElementById('pf-name').placeholder"), "An");
  await evaluate("window.save()"); await sleep(50);
  assert.equal(await evaluate("window.sent.length"), 0, "chưa điền gì ⇒ không gửi");
  await evaluate("window.set('pf-name', '  Bình  '); window.set('pf-gender', '1'); window.answer = false; window.save()"); await sleep(50);
  assert.equal(await evaluate("window.sent.length"), 0, "từ chối xác nhận ⇒ không gửi");
  await evaluate("window.answer = true; window.save()"); await sleep(80);
  assert.deepEqual(await evaluate("window.sent"), [["update_profile", { name: "Bình", gender: 1 }]], "chỉ gửi ô đã điền (dob trống bị bỏ), tên được cắt khoảng trắng");
  assert.deepEqual(await evaluate("window.rendered"), ["set-myprofile"], "thành công ⇒ vẽ lại để thấy tên mới");
  await evaluate("window.sent.length = 0; window.fail = true; window.set('pf-dob', '1990-02-21'); window.save()"); await sleep(80);
  assert.match(await evaluate("document.querySelector('.inote[role=status]').textContent"), /Không cập nhật được: loi_gia/);
  assert.equal(await evaluate("[...document.querySelectorAll('button')].find((b) => b.textContent === 'Lưu hồ sơ').disabled"), false, "lỗi ⇒ mở lại nút");
  assert.deepEqual(await evaluate("window.sent[0][1]"), { name: "Bình", dob: "1990-02-21", gender: 1 });
});

test("ZALO-AUTODL: tự tải theo loại (ảnh/tệp/video/thoại) gửi đúng bản vá từng phần, đổi giới hạn MB, hoàn tác khi lỗi, khoá ở chế độ xem trực tuyến", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const fs_ = app.indexOf("function fmtSize"), fe = app.indexOf("\n", fs_);
  const ss = app.indexOf("const section = (id, title"), se = app.indexOf("\n", ss);
  const ds = app.indexOf("// Dữ liệu và tự xóa:"), de = app.indexOf("\n}\n", app.indexOf("async function setData()")) + 3;
  assert.ok(hs > 0 && fs_ > 0 && ss > 0 && ds > 0 && de > ds, "không trích được mã màn Dữ liệu");
  await evaluate(`
    var $ = (id) => document.getElementById(id); var svg = () => document.createElement("span");
    window.sent = []; window.failNext = false; window.mode = "local";
    var api = async (url, method, body) => { if (method === "POST") { window.sent.push(body); if (window.failNext) { window.failNext = false; return { error: "loi_gia" }; } return { ok: true }; }
      return { settings: { messages_days: 365, max_per_thread: 20000, files_days: 30, sync_days: 7, mode: window.mode, stream_ttl_s: 600, max_cache_mb: 0,
        auto_download: { file: { on: true, max_mb: 50 }, photo: { on: false, max_mb: 20 }, video: { on: false, max_mb: 100 }, voice: { on: false, max_mb: 10 } } }, usage: {} }; };
  ` + app.slice(hs, he) + app.slice(fs_, fe) + "\n" + app.slice(ss, se) + "\n" + app.slice(ds, de) + `;window.go = async () => { document.body.replaceChildren(await setData()); };
    window.chg = (id, prop, v) => { const e = document.getElementById(id); e[prop] = v; e.dispatchEvent(new Event("change")); };`);
  await evaluate("window.go()");
  assert.deepEqual(await evaluate("['ret-auto-photo','ret-auto-file','ret-auto-video','ret-auto-voice'].map((i) => document.getElementById(i).checked)"), [false, true, false, false], "hiện đúng trạng thái từng loại");
  assert.equal(await evaluate("document.getElementById('ret-ad-mb-video').value"), "100");
  await evaluate("window.chg('ret-auto-video', 'checked', true)"); await sleep(80);
  assert.deepEqual(await evaluate("window.sent"), [{ auto_download: { video: { on: true } } }], "chỉ gửi đúng ô vừa đổi");
  await evaluate("window.sent.length = 0; window.chg('ret-ad-mb-voice', 'value', '20')"); await sleep(80);
  assert.deepEqual(await evaluate("window.sent"), [{ auto_download: { voice: { max_mb: 20 } } }]);
  await evaluate("window.sent.length = 0; window.chg('ret-auto-photo', 'checked', true)"); await sleep(80);
  assert.deepEqual(await evaluate("window.sent"), [{ auto_download: { photo: { on: true } } }], "ảnh cũng đi đường auto_download (không còn auto_photo cũ)");
  await evaluate("window.failNext = true; window.chg('ret-auto-file', 'checked', false)"); await sleep(80);
  assert.equal(await evaluate("document.getElementById('ret-auto-file').checked"), true, "lỗi máy chủ ⇒ hoàn tác");
  await evaluate("window.mode = 'stream'; window.go()");
  assert.deepEqual(await evaluate("['ret-auto-photo','ret-auto-file','ret-auto-video','ret-auto-voice'].map((i) => document.getElementById(i).disabled)"), [true, true, true, true], "xem trực tuyến ⇒ không tự tải ⇒ khoá");
});

test("ZALO-WP-EMOJI: hộp chọn có tab «Biểu tượng»; chọn emoji + màu nền rồi Lưu gửi đúng mô hình {kind:emoji}", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const wp = readFileSync(`${root}/static/zalo/wallpaper.js`, "utf8"), art = readFileSync(`${root}/static/zalo/wallpaper-art.js`, "utf8");
  await evaluate(`window.saved = [];` + art + ";" + wp + `;window.dlg = Wallpaper.openPicker({ title: "t", current: null, imageUrl: (f) => f, mine: [], upload: async () => ({ error: "x" }),
    save: async (entry, o) => { window.saved.push(entry); return { ok: true }; }, onClose() {} });`);
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.wp-tab')].map((b) => b.textContent)"), ["Bộ sưu tập", "Màu", "Chuyển màu", "Ảnh của tôi", "Biểu tượng", "Từ APK"]);
  await evaluate("[...document.querySelectorAll('.wp-tab')].find((b) => b.textContent === 'Biểu tượng').click()");
  assert.equal(await evaluate("document.querySelectorAll('.wp-pr.emo').length"), 12, "12 biểu tượng để chọn");
  assert.equal(await evaluate("window.dlg.draft().kind"), "emoji", "mở tab là có sẵn bản nháp để xem trước ngay");
  await evaluate("document.querySelector('.wp-pr.emo[aria-label=\"Biểu tượng ⛄\"]').click()");
  await evaluate("document.querySelector('.wp-sw[aria-label^=\"Màu nền\"]').click()");
  assert.match(await evaluate("document.querySelector('.wp-preview .wp-layer').style.background"), /data:image\/svg\+xml/, "xem trước hiện lớp lát biểu tượng");
  await evaluate("document.getElementById('wp-save').click()"); await sleep(100);
  const saved = await evaluate("window.saved[0]");
  assert.equal(saved.kind, "emoji"); assert.equal(saved.emoji, "⛄"); assert.match(saved.color, /^#[0-9a-f]{6}$/);
});

test("ZALO-WP-LAYOUT: hộp hình nền nhiều ô vẫn nằm trọn màn hình, lưới cuộn riêng, hàng nút Lưu/Huỷ KHÔNG đè lên lưới", async (t) => {
  const { evaluate } = await chrome(t);
  const wp = readFileSync(`${root}/static/zalo/wallpaper.js`, "utf8"), art = readFileSync(`${root}/static/zalo/wallpaper-art.js`, "utf8"), css = readFileSync(`${root}/static/zalo/app.css`, "utf8");
  await evaluate(`const st = document.createElement("style"); st.textContent = ${JSON.stringify(css)}; document.head.append(st); document.body.className = "";` + art + ";" + wp +
    `;Wallpaper.openPicker({ title: "t", current: null, imageUrl: (f) => f, mine: [], upload: async () => ({ error: "x" }), save: async () => ({ ok: true }), onClose() {} });`);
  const r = await evaluate(`(() => { const q = (s) => document.querySelector(s).getBoundingClientRect(), box = q(".wp-box"), body = document.querySelector(".wp-body");
    const tiles = [...document.querySelectorAll(".wp-body .wp-pr")].length;
    return { tiles, box: box.toJSON(), body: q(".wp-body").toJSON(), act: q(".wp-actions").toJSON(), scroll: body.scrollHeight > body.clientHeight, h: innerHeight, w: innerWidth }; })()`);
  assert.ok(r.tiles >= 40, "có nhiều ô hình để thử: " + r.tiles);
  assert.ok(r.box.top >= 0 && r.box.bottom <= r.h + 1, "hộp nằm trọn trong màn hình: " + JSON.stringify(r.box));
  assert.ok(r.act.top >= r.body.bottom - 1, `hàng nút phải nằm DƯỚI lưới (nút top ${Math.round(r.act.top)} ≥ lưới bottom ${Math.round(r.body.bottom)})`);
  assert.ok(r.act.bottom <= r.box.bottom + 1, "hàng nút nằm trong hộp " + JSON.stringify({ box: r.box, body: r.body, act: r.act, h: r.h }));
  assert.equal(r.scroll, true, "lưới dài thì cuộn riêng trong hộp");
});

test("ZALO-FONT-POP: nút «Aa» (trong ô soạn) mở bảng định dạng + phông/cỡ chữ, đổi áp dụng ngay và nhớ, Esc/bấm ra ngoài/Aa lần nữa đóng", async (t) => {
  const { evaluate } = await chrome(t, "390,900");
  const look = readFileSync(`${root}/static/zalo/look.js`, "utf8"), css = readFileSync(`${root}/static/zalo/app.css`, "utf8");
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const cs = app.indexOf("// ---- Định dạng chữ trong ô soạn"), ce = app.indexOf("async function sendRaw(");
  const ps = app.indexOf("// Khối chọn phông + phạm vi + cỡ chữ"), pe = app.indexOf("function lookControls() {");
  assert.ok(hs > 0 && cs > 0 && ce > cs && ps > 0 && pe > ps, "không trích được mã bảng phông");
  assert.match(readFileSync(`${root}/static/zalo/index.html`, "utf8"), /id="btn-font"[^>]*>Aa</, "index.html có nút Aa");
  assert.match(readFileSync(`${root}/static/zalo/index.html`, "utf8"), /cinput">[\s\S]{0,200}id="btn-font"/, "nút Aa nằm trong ô soạn (cinput), không phải header");
  assert.match(app, /\$\("btn-font"\)\.addEventListener\("click", toggleFontPop\)/, "nút Aa được nối với bảng phông");
  await evaluate(`const st = document.createElement("style"); st.textContent = ${JSON.stringify(css)}; document.head.append(st);
    document.body.innerHTML = '<header class="head"><button class="icon-btn back" id="chat-back"></button><span class="av" id="chat-av"></span>' +
      '<div class="head-main"><div class="head-name" id="chat-name">Nguyễn Việt</div></div>' +
      '<button class="icon-btn" id="btn-call"></button><button class="icon-btn" id="btn-video"></button><button class="icon-btn" id="btn-info"></button></header>' +
      '<div class="composer"><div class="ctools"><button class="icon-btn" id="btn-more"></button><button class="icon-btn" id="btn-img"></button><button class="icon-btn" id="btn-attach"></button><button class="icon-btn" id="btn-sticker"></button><button class="icon-btn" id="btn-rec"></button></div>' +
      '<div class="cinput"><button class="icon-btn font-btn" id="btn-font" type="button" aria-expanded="false">Aa</button><div id="msg-in" class="msg-in is-empty" contenteditable="true"></div><button class="icon-btn" id="btn-emoji"></button></div></div>';
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });
    var $ = (id) => document.getElementById(id); var toast = () => {}; var S = { pending: [] };` + look + ";" + app.slice(hs, he) + app.slice(cs, ce) + app.slice(ps, pe) + ";");
  await evaluate("toggleFontPop()");
  assert.equal(await evaluate("!!document.getElementById('font-pop')"), true);
  assert.equal(await evaluate("document.getElementById('btn-font').getAttribute('aria-expanded')"), "true");
  assert.equal(await evaluate("document.querySelectorAll('#fp-font option').length"), 23, "đủ 23 phông (Arial, Times New Roman, …)");
  const r = await evaluate("(() => { const b = document.getElementById('font-pop').getBoundingClientRect(); return { top: b.top, bottom: b.bottom, left: b.left, right: b.right, w: innerWidth, h: innerHeight }; })()");
  assert.ok(r.top >= 0 && r.left >= 0 && r.right <= r.w && r.bottom <= r.h, "bảng nằm trọn trong màn hình: " + JSON.stringify(r));
  await evaluate("(() => { const s = document.getElementById('fp-font'); s.value = 'times'; s.dispatchEvent(new Event('change')); })()");
  assert.equal(await evaluate("Look.get().font"), "times");
  assert.match(await evaluate("document.documentElement.style.getPropertyValue('--chat-font')"), /Times/, "áp dụng ngay vào khung chat");
  assert.match(await evaluate("document.getElementById('fp-font-sample').style.fontFamily"), /Times/, "dòng mẫu hiện bằng chính phông đó");
  await evaluate("(() => { const z = document.getElementById('fp-size'); z.value = '19'; z.dispatchEvent(new Event('input')); })()");
  assert.equal(await evaluate("Look.get().size"), 19);
  await evaluate("document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
  assert.equal(await evaluate("!!document.getElementById('font-pop')"), false, "Esc đóng bảng");
  await evaluate("toggleFontPop(); toggleFontPop()");
  assert.equal(await evaluate("!!document.getElementById('font-pop')"), false, "bấm Aa lần nữa đóng");
  assert.equal(await evaluate("document.getElementById('btn-font').getAttribute('aria-expanded')"), "false");
});

test("ZALO-FONT-FORMAT: chọn chữ rồi bấm B/I/U bọc đúng thẻ (bấm lại thì gỡ), chọn màu bọc <font>, trích ra đúng styles Zalo gộp theo đoạn", async (t) => {
  const { evaluate } = await chrome(t);
  const cs = app.indexOf("// ---- Định dạng chữ trong ô soạn"), ce = app.indexOf("async function sendRaw(");
  assert.ok(cs > 0 && ce > cs, "không trích được mã định dạng");
  await evaluate(`document.body.innerHTML = '<div id="msg-in" contenteditable="true"></div>';
    const $ = (id) => document.getElementById(id);
    ` + app.slice(cs, ce));
  // Gõ chữ thuần rồi chọn 2 ký tự đầu, áp đậm — chỉ 2 ký tự đó được bọc <b>.
  await evaluate(`(() => { $("msg-in").focus(); document.execCommand("insertText", false, "ab cd");
    const r = document.createRange(); r.setStart($("msg-in").firstChild, 0); r.setEnd($("msg-in").firstChild, 2);
    window.getSelection().removeAllRanges(); window.getSelection().addRange(r); applyComposerFormat("bold"); })()`);
  assert.equal(await evaluate('$("msg-in").innerHTML'), "<b>ab</b> cd");
  const got1 = await evaluate('(() => { const { text, entities } = extractComposerContent($("msg-in")); return JSON.stringify({ text, entities }); })()');
  assert.deepEqual(JSON.parse(got1), { text: "ab cd", entities: [{ type: "bold", offset: 0, length: 2 }] });
  // Bấm đậm lần nữa trên đúng vùng đó: gỡ định dạng (toggle tắt).
  await evaluate(`(() => { const b = $("msg-in").querySelector("b"), r = document.createRange(); r.selectNodeContents(b);
    window.getSelection().removeAllRanges(); window.getSelection().addRange(r); applyComposerFormat("bold"); })()`);
  assert.equal(await evaluate('$("msg-in").innerHTML'), "ab cd");
  // Chọn "cd" (2 ký tự cuối), tô màu đỏ — bọc <font color="#db342e">. (gộp lại nút chữ liền kề trước, vì gỡ định dạng để lại nhiều nút chữ rời rạc)
  await evaluate(`(() => { $("msg-in").normalize(); const tn = $("msg-in").firstChild, r = document.createRange(); r.setStart(tn, 3); r.setEnd(tn, 5);
    window.getSelection().removeAllRanges(); window.getSelection().addRange(r); applyComposerColor("#db342e"); })()`);
  assert.match(await evaluate('$("msg-in").innerHTML'), /^ab <font color="#db342e">cd<\/font>$/);
  const got2 = JSON.parse(await evaluate('(() => { const { text, entities } = extractComposerContent($("msg-in")); return JSON.stringify({ text, entities }); })()'));
  assert.deepEqual(got2, { text: "ab cd", entities: [{ type: "color", offset: 3, length: 2, value: "#db342e" }] });
  assert.deepEqual(await evaluate(`entitiesToZaloStyles(${JSON.stringify(got2.text)}, ${JSON.stringify(got2.entities)})`), [{ start: 3, len: 2, st: "c_db342e" }]);
  // Đậm chồng lên PHẦN GIỮA của vùng đã tô màu: hai đoạn chồng nhau phải gộp mã (vd "c_db342e,b") đúng ví dụ thật đo ở send_tests.rs.
  await evaluate(`(() => { const tn = $("msg-in").querySelector("font").firstChild, r = document.createRange(); r.setStart(tn, 0); r.setEnd(tn, 1);
    window.getSelection().removeAllRanges(); window.getSelection().addRange(r); applyComposerFormat("bold"); })()`);
  const got3 = JSON.parse(await evaluate('(() => { const { text, entities } = extractComposerContent($("msg-in")); return JSON.stringify({ text, entities }); })()'));
  const styles3 = await evaluate(`entitiesToZaloStyles(${JSON.stringify(got3.text)}, ${JSON.stringify(got3.entities)})`);
  assert.deepEqual(styles3, [{ start: 3, len: 1, st: "c_db342e,b" }, { start: 4, len: 1, st: "c_db342e" }]);
  // Bỏ màu (swatch "Mặc định"): applyComposerColor("") gỡ <font> nhưng giữ <b> nằm trong.
  await evaluate(`(() => { const font = $("msg-in").querySelector("font"), r = document.createRange(); r.selectNodeContents(font);
    window.getSelection().removeAllRanges(); window.getSelection().addRange(r); applyComposerColor(""); })()`);
  assert.equal(await evaluate('$("msg-in").querySelectorAll("font").length'), 0, "đã gỡ hết font");
  assert.equal(await evaluate('$("msg-in").querySelector("b")?.textContent'), "c", "chữ đậm vẫn còn nguyên sau khi gỡ màu");
});

test("ZALO-FONT-SHORTCUT: Ctrl/Cmd+B, +I, +U trong ô soạn áp đúng định dạng (không gửi tin, không chèn ký tự)", async (t) => {
  // Mục M (sổ việc 25/11): "phím tắt Ctrl+B/I/U có code nhưng chưa có test Chrome riêng cho phím tắt" — trích đúng khối
  // keydown thật gắn trên #msg-in (dòng ~3118-3127 app.js), không viết lại logic, để bắt được nếu ai sửa sai sau này.
  const { evaluate } = await chrome(t);
  const cs = app.indexOf("// ---- Định dạng chữ trong ô soạn"), ce = app.indexOf("async function sendRaw(");
  const ks = app.indexOf('$("msg-in").addEventListener("keydown", (e) => {'), ke = app.indexOf('$("msg-in").addEventListener("paste"', ks);
  assert.ok(cs > 0 && ce > cs && ks > 0 && ke > ks, "không trích được mã định dạng/phím tắt");
  let sent = 0;
  await evaluate(`document.body.innerHTML = '<div id="msg-in" contenteditable="true"></div>';
    const $ = (id) => document.getElementById(id); function sendText() { window.__sent = (window.__sent || 0) + 1; }
    ` + app.slice(cs, ce) + ";" + app.slice(ks, ke));
  await evaluate(`(() => { $("msg-in").focus(); document.execCommand("insertText", false, "ab");
    const r = document.createRange(); r.selectNodeContents($("msg-in")); window.getSelection().removeAllRanges(); window.getSelection().addRange(r); })()`);
  const fire = (key) => evaluate(`$("msg-in").dispatchEvent(new KeyboardEvent("keydown", { key: ${JSON.stringify(key)}, ctrlKey: true, bubbles: true, cancelable: true }))`);
  await fire("b");
  assert.equal(await evaluate('$("msg-in").innerHTML'), "<b>ab</b>", "Ctrl+B bọc <b> đúng như bấm nút đậm");
  await evaluate(`(() => { const b = $("msg-in").querySelector("b"), r = document.createRange(); r.selectNodeContents(b);
    window.getSelection().removeAllRanges(); window.getSelection().addRange(r); })()`);
  await fire("i");
  assert.equal(await evaluate('$("msg-in").innerHTML'), "<b><i>ab</i></b>", "Ctrl+I chồng thêm <i>, không thay thế <b>");
  await fire("u");
  assert.equal(await evaluate('$("msg-in").innerHTML'), "<b><i><u>ab</u></i></b>", "Ctrl+U chồng thêm gạch chân, không thay thế <b>/<i>");
  assert.equal(await evaluate('$("msg-in").textContent'), "ab", "không chèn thêm ký tự 'b'/'i'/'u' vào nội dung");
  assert.equal(await evaluate("window.__sent || 0"), 0, "phím tắt định dạng không gọi sendText (khác phím Enter)");
});

test("TC-COLOR-PENDING: chọn màu chữ trước khi gõ (chế độ chờ, toggle off, đổi màu, bọc <font> khi gõ, giữ nguyên hành vi bôi đen)", async (t) => {
  const { evaluate } = await chrome(t, "420,900");
  const look = readFileSync(`${root}/static/zalo/look.js`, "utf8"), css = readFileSync(`${root}/static/zalo/app.css`, "utf8");
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const cs = app.indexOf("// ---- Định dạng chữ trong ô soạn"), ce = app.indexOf("async function sendRaw(");
  const ps = app.indexOf("// Khối chọn phông + phạm vi + cỡ chữ"), pe = app.indexOf("function lookControls() {");
  const ls = app.indexOf('$("msg-in").addEventListener("beforeinput"'), le = app.indexOf('for (const ev of ["input", "click", "keyup"])', ls);
  assert.ok(hs > 0 && cs > 0 && ce > cs && ps > 0 && pe > ps && ls > 0 && le > ls, "không trích được mã định dạng/sự kiện ô soạn");
  await evaluate(`const st = document.createElement("style"); st.textContent = ${JSON.stringify(css)}; document.head.append(st);
    document.body.innerHTML = '<div class="composer"><div class="cinput"><button class="icon-btn font-btn" id="btn-font" type="button" aria-expanded="false">Aa</button><div id="msg-in" class="msg-in is-empty" contenteditable="true"></div><button id="btn-send" hidden></button><button id="btn-like"></button></div></div>';
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });
    var $ = (id) => document.getElementById(id); var toast = () => {}; var S = { pending: [] };
    var sendTyping = () => {};
    ` + look + ";" + app.slice(hs, he) + app.slice(cs, ce) + app.slice(ps, pe) + ";" + app.slice(ls, le) + ";");

  const swSel = (hex) => `.fmt-swatch[data-color="${hex}"]`;
  const clickSw = (hex) => evaluate(`document.querySelector(${JSON.stringify(swSel(hex))}).click()`);
  const clickClear = () => evaluate(`document.querySelector('.fmt-swatch[aria-label="Bỏ màu chữ"]').click()`);
  const swState = (hex) => evaluate(`(() => { const b = document.querySelector(${JSON.stringify(swSel(hex))}); return { pressed: b.getAttribute("aria-pressed"), pending: b.classList.contains("pending"), outlineStyle: getComputedStyle(b).outlineStyle }; })()`);

  await evaluate("toggleFontPop()");
  // 1) Bấm đỏ khi ô trống -> bật trạng thái chờ + viền nổi.
  await clickSw("#db342e");
  const redOn = await swState("#db342e");
  assert.equal(redOn.pressed, "true");
  assert.equal(redOn.pending, true);
  assert.equal(redOn.outlineStyle, "solid", "nút màu đang chờ phải có viền sáng");

  // 2) Bấm lại cùng màu đỏ -> toggle off; gõ 'a' ra chữ thường không bọc <font>.
  await clickSw("#db342e");
  assert.deepEqual(await swState("#db342e"), { pressed: "false", pending: false, outlineStyle: "none" });
  await evaluate('$("msg-in").focus(); document.execCommand("insertText", false, "a")');
  assert.equal(await evaluate('$("msg-in").innerHTML'), "a");

  // 3) Bấm đỏ rồi bấm cam -> đỏ tắt chờ, cam bật chờ; gõ 'x' rồi 'y' -> cả 'xy' mang màu cam và tự xoá trạng thái chờ.
  await clickSw("#db342e");
  await clickSw("#f27806");
  assert.equal((await swState("#db342e")).pressed, "false");
  assert.equal((await swState("#f27806")).pressed, "true");
  await evaluate('document.execCommand("insertText", false, "x")');
  assert.equal((await swState("#f27806")).pressed, "false", "sau khi gõ ký tự đầu phải xoá pendingColor");
  assert.equal((await swState("#f27806")).pending, false);
  await evaluate('document.execCommand("insertText", false, "y")');
  assert.equal(await evaluate('$("msg-in").innerHTML'), 'a<font color="#f27806">xy</font>');

  // 4) Bấm '✕' khi con trỏ đứng yên trong <font> rồi gõ 'z' -> 'z' thoát màu.
  await clickClear();
  await evaluate('document.execCommand("insertText", false, "z")');
  assert.equal(await evaluate('$("msg-in").innerHTML'), 'a<font color="#f27806">xy</font>z');

  // 5) Bấm xanh lá ở cuối 'z|' rồi gõ 'k' -> chỉ 'k' có màu xanh lá.
  await clickSw("#15a85f");
  await evaluate('document.execCommand("insertText", false, "k")');
  assert.equal(await evaluate('$("msg-in").innerHTML'), 'a<font color="#f27806">xy</font>z<font color="#15a85f">k</font>');
  const got = JSON.parse(await evaluate('(() => { const { text, entities } = extractComposerContent($("msg-in")); return JSON.stringify({ text, styles: entitiesToZaloStyles(text, entities) }); })()'));
  assert.deepEqual(got, { text: "axyzk", styles: [{ start: 1, len: 2, st: "c_f27806" }, { start: 4, len: 1, st: "c_15a85f" }] });

  // 6) Bấm đỏ rồi bấm '✕' khi đang trong <font> -> tắt chờ đỏ và thoát màu cho ký tự gõ kế tiếp; clearComposer() -> xoá sạch trạng thái chờ.
  await clickSw("#db342e");
  assert.equal((await swState("#db342e")).pressed, "true");
  await clickClear();
  assert.equal((await swState("#db342e")).pressed, "false");
  await evaluate('document.execCommand("insertText", false, "m")');
  assert.equal(await evaluate('$("msg-in").innerHTML'), 'a<font color="#f27806">xy</font>z<font color="#15a85f">k</font>m');
  await clickSw("#db342e");
  assert.equal((await swState("#db342e")).pressed, "true");
  await evaluate("clearComposer()");
  assert.equal((await swState("#db342e")).pressed, "false");

  // 7) Giữ nguyên hành vi bôi đen + áp màu hiện tại.
  await evaluate(`(() => { $("msg-in").focus(); document.execCommand("insertText", false, "ab cd");
    const tn = $("msg-in").firstChild, r = document.createRange(); r.setStart(tn, 3); r.setEnd(tn, 5);
    window.getSelection().removeAllRanges(); window.getSelection().addRange(r); })()`);
  await clickSw("#db342e");
  assert.equal(await evaluate('$("msg-in").innerHTML'), 'ab <font color="#db342e">cd</font>');
  assert.equal((await swState("#db342e")).pressed, "false", "bôi đen áp màu ngay không bật trạng thái chờ");
});

test("ZALO-ROW-ACTIVE: hội thoại đang mở có nền đậm hơn hẳn, vạch nhấn trái và đổ bóng; hàng khác không", async (t) => {
  const { evaluate } = await chrome(t);
  const css = readFileSync(`${root}/static/zalo/app.css`, "utf8");
  await evaluate(`const st = document.createElement("style"); st.textContent = ${JSON.stringify(css)}; document.head.append(st);
    document.body.innerHTML = '<ul><li><button class="row" id="a"><div class="row-main"><div class="row-top"><span class="row-name">An</span></div></div></button></li><li><button class="row" id="b" aria-current="true"><div class="row-main"><div class="row-top"><span class="row-name">Bình</span></div></div></button></li></ul>';`);
  const r = await evaluate(`(() => { const g = (id) => getComputedStyle(document.getElementById(id)); return { bgA: g("a").backgroundColor, bgB: g("b").backgroundColor, shA: g("a").boxShadow, shB: g("b").boxShadow, wB: getComputedStyle(document.querySelector("#b .row-name")).fontWeight, ink: getComputedStyle(document.querySelector("#b .row-name")).color }; })()`);
  assert.notEqual(r.bgB, r.bgA, "hàng đang mở đổi màu nền");
  assert.match(r.shB, /inset/, "có vạch nhấn bên trái (đổ bóng trong)");
  assert.notEqual(r.shB, "none"); assert.equal(r.shA, "none", "hàng khác không có bóng");
  assert.equal(r.wB, "700", "tên đậm");
  const rgb = (c) => c.match(/[\d.]+/g).slice(0, 3).map(Number).map((v) => (c.startsWith("color(") ? v * 255 : v)), lum = (c) => rgb(c).map((v) => v / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)).reduce((n, v, i) => n + v * [0.2126, 0.7152, 0.0722][i], 0);
  const lb = lum(r.bgB), lt = lum(r.ink); assert.ok((Math.max(lb, lt) + 0.05) / (Math.min(lb, lt) + 0.05) >= 4.5, "chữ vẫn đọc được trên nền đậm");
});

test("ZALO-CALL-DEVICES: thẻ cuộc gọi có «Thiết bị của máy này»; đổi mic/camera/loa nhớ lựa chọn và khởi động lại đúng luồng đang dùng", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ds = app.indexOf("const DEV_KEY"), de = app.indexOf("let bcam = null;");
  assert.ok(hs > 0 && ds > 0 && de > ds, "không trích được mã thiết bị");
  assert.match(app, /h\("div", \{ class: "gns" \}, gains\), callDevices\(\)\)/, "mediaToggles phải chèn khối thiết bị vào thẻ cuộc gọi");
  await evaluate(`
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });
    Object.defineProperty(navigator, 'mediaDevices', { value: { enumerateDevices: async () => [
      { kind: "audioinput", deviceId: "m1", label: "Mic USB" }, { kind: "audioinput", deviceId: "m2", label: "Mic máy" }, { kind: "videoinput", deviceId: "c1", label: "Webcam" }, { kind: "audiooutput", deviceId: "s1", label: "Loa ngoài" }] }, configurable: true });
    window.log = []; var S = { cm: {}, devs: null, calls: { active: null } }; var toggleMedia = (k) => { window.log.push("home:" + k); }; var bmic = null, bcam = null, listenEl = null;
    var renderCallCard = () => { window.log.push("render"); window.paint && window.paint(); }; var toast = () => {};
    var stopBrowserMic = () => { window.log.push("stopMic"); bmic = null; }, startBrowserMic = () => { window.log.push("startMic"); }, stopBrowserCam = () => { window.log.push("stopCam"); bcam = null; }, startBrowserCam = () => { window.log.push("startCam"); }, stopListen = () => { window.log.push("stopSpk"); listenEl = null; }, startListen = () => { window.log.push("startSpk"); };
    window.AudioContext = function () {}; window.AudioContext.prototype.setSinkId = () => {};
  ` + app.slice(hs, he) + app.slice(ds, de) + `;window.paint = () => { const old = document.getElementById("box"); const box = callDevices(); box.id = "box"; if (old) old.replaceWith(box); else document.body.append(box); }; window.paint();`);
  assert.equal(await evaluate("document.querySelector('#box summary').textContent"), "Thiết bị của máy này (mic, camera, loa)");
  assert.equal(await evaluate("document.querySelectorAll('#box select').length"), 0, "đóng thì chưa hiện ô chọn");
  await evaluate("document.querySelector('#box').open = true; document.querySelector('#box').dispatchEvent(new Event('toggle'))"); await sleep(200);
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#box select')].map((x) => x.id)"), ["dev-mic", "dev-cam", "dev-spk"]);
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#dev-mic option')].map((o) => o.textContent)"), ["Mặc định của máy", "Theo automation Home Assistant (thiết bị nhà)", "Mic USB", "Mic máy"]);
  // chưa dùng mic ⇒ đổi chỉ nhớ lựa chọn, không khởi động lại gì
  await evaluate("window.log.length = 0; (() => { const m = document.getElementById('dev-mic'); m.value = 'm2'; m.dispatchEvent(new Event('change')); })()");
  assert.equal(await evaluate("devPref('mic')"), "m2"); assert.deepEqual(await evaluate("window.log"), []);
  // đang dùng mic ⇒ dừng rồi mở lại với thiết bị mới; camera/loa tương tự
  await evaluate("bmic = { on: 1 }; (() => { const m = document.getElementById('dev-mic'); m.value = 'm1'; m.dispatchEvent(new Event('change')); })()");
  assert.deepEqual(await evaluate("window.log"), ["stopMic", "startMic"]);
  await evaluate("window.log.length = 0; bcam = {}; (() => { const c = document.getElementById('dev-cam'); c.value = 'c1'; c.dispatchEvent(new Event('change')); })()");
  assert.deepEqual(await evaluate("window.log"), ["stopCam", "startCam"]);
  await evaluate("window.log.length = 0; listenEl = {}; (() => { const c = document.getElementById('dev-spk'); c.value = 's1'; c.dispatchEvent(new Event('change')); })()");
  assert.deepEqual(await evaluate("window.log"), ["stopSpk", "startSpk"]);
  // «Theo automation Home Assistant»: có trong cả 3 ô; chọn thì DỪNG luồng của máy này và bật thiết bị NHÀ tương ứng (chưa bật mới bật); không dùng mã «ha» làm deviceId
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#box select')].map((x) => [...x.options].some((o) => o.value === 'ha'))"), [true, true, true]);
  await evaluate("window.log.length = 0; bmic = { on: 1 }; S.calls = { active: { call_id: 5, type: 'user' } }; S.cm = { devOpen: true };(() => { const m = document.getElementById('dev-mic'); m.value = 'ha'; m.dispatchEvent(new Event('change')); })()");
  assert.deepEqual(await evaluate("window.log"), ["stopMic", "home:mic"], "dừng mic máy, bật mic nhà");
  assert.equal(await evaluate("devPref('mic')"), "ha"); assert.equal(await evaluate("devId('mic')"), "", "«ha» không bị dùng làm deviceId của trình duyệt");
  await evaluate("window.log.length = 0; S.cm.mic = true; (() => { const m = document.getElementById('dev-mic'); m.value = 'ha'; m.dispatchEvent(new Event('change')); })()");
  assert.deepEqual(await evaluate("window.log"), [], "mic nhà đã bật thì không bật lại");
  await evaluate("window.log.length = 0; bcam = {}; (() => { const c = document.getElementById('dev-cam'); c.value = 'ha'; c.dispatchEvent(new Event('change')); })()");
  assert.deepEqual(await evaluate("window.log"), ["stopCam"], "cuộc THOẠI: dừng webcam máy nhưng KHÔNG tự xin nâng lên video");
  await evaluate("window.log.length = 0; S.calls.active.type = 'video'; (() => { const c = document.getElementById('dev-cam'); c.value = 'c1'; c.dispatchEvent(new Event('change')); c.value = 'ha'; c.dispatchEvent(new Event('change')); })()");
  assert.deepEqual(await evaluate("window.log"), ["home:video"], "cuộc VIDEO: bật camera nhà");
  // cuộc gọi ĐẾN luôn tự động theo automation: không có dòng «Theo automation» trong ô chọn
  await evaluate("S.calls.active.direction = 'in'; paint()");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#box select')].map((x) => [...x.options].some((o) => o.value === 'ha'))"), [false, false, false], "gọi đến: không có «Theo automation»");
  await evaluate("S.calls.active.direction = 'out'; paint()");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#box select')].map((x) => [...x.options].some((o) => o.value === 'ha'))"), [true, true, true], "gọi đi: có");
});

test("ZALO-CALL-PICKER: gọi đi hỏi thiết bị (thiết bị này / URL / thiết bị HA / automation), kiểm URL, nhớ lựa chọn và áp đúng sau khi nghe máy", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ps = app.indexOf("// ---- Chọn thiết bị khi GỌI ĐI"), pe = app.indexOf("async function startCall(video) {");
  assert.ok(hs > 0 && ps > 0 && pe > ps, "không trích được mã chọn thiết bị khi gọi đi");
  assert.match(app, /await loadHaDevices\(\);[^\n]*\n\s*const pick = await pickCallDevices\(video\)/, "startCall phải lấy danh mục HA mới rồi hỏi thiết bị trước khi gọi");
  assert.match(app, /markOpsReady\(a\); applyCallDevices\(a\); \}/, "thẻ cuộc gọi áp thiết bị (gọi đi lẫn tự nghe) khi sẵn sàng");
  assert.match(app, /choices = await pickCallDevices\(a\.type === "video", true\)/, "tự bấm Nghe phải hỏi thiết bị");
  await evaluate(`
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); }, removeItem: (k) => { delete store[k]; } }, configurable: true });
    window.calls = []; window.log = []; var S = { haDev: { mic: [{ id: "sensor.cam_mic", name: "Mic cam phòng khách" }], speaker: [{ id: "media_player.r1", name: "Loa R1" }], camera: [] } };
    var toast = () => {}, mediaErr = (e) => e, refreshCallMedia = () => window.log.push("refresh");
    var startBrowserMic = () => window.log.push("bmic"), startListen = () => window.log.push("listen"), startBrowserCam = () => window.log.push("bcam");
    var api = async (u, m, b) => { window.calls.push([u, b]); return { ok: true }; };
  ` + app.slice(hs, he) + app.slice(ps, pe));
  // 1) làm sạch lựa chọn
  assert.deepEqual(await evaluate(`[callDevCleanChoice(null), callDevCleanChoice({ mode: "url", value: "ftp://x" }), callDevCleanChoice({ mode: "url", value: " rtsp://cam/1 " }), callDevCleanChoice({ mode: "ha", value: "" }), callDevCleanChoice({ mode: "bậy", value: "x" }), callDevCleanChoice({ mode: "browser", value: "rác" })]`),
    [{ mode: "auto", value: "" }, { mode: "auto", value: "" }, { mode: "url", value: "rtsp://cam/1" }, { mode: "auto", value: "" }, { mode: "auto", value: "" }, { mode: "browser", value: "" }]);
  // 2) hộp gọi THOẠI: có mic + loa, không có camera; thiết bị HA chỉ hiện khi danh mục có; Huỷ ⇒ null
  await evaluate("(() => { window.p = pickCallDevices(false); })()");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#calldev-dlg select[id^=cd-]:not([id$=-ha])')].map((x) => x.id)"), ["cd-mic", "cd-speaker"], "gọi thoại không hỏi camera");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#cd-mic option')].map((o) => o.value)"), ["auto", "browser", "url", "ha"]);
  await evaluate("document.getElementById('cd-cancel').click()");
  assert.equal(await evaluate("window.p"), null, "Huỷ ⇒ không gọi");
  assert.equal(await evaluate("!!document.getElementById('calldev-dlg')"), false);
  // 3) hộp gọi VIDEO: có camera, danh mục camera rỗng ⇒ không có «Thiết bị Home Assistant» cho camera; URL sai bị từ chối, URL đúng đi tiếp
  await evaluate("(() => { window.p = pickCallDevices(true); })()");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#cd-camera option')].map((o) => o.value)"), ["auto", "browser", "url"]);
  await evaluate("(() => { const m = document.getElementById('cd-mic'); m.value = 'url'; m.dispatchEvent(new Event('change')); document.getElementById('cd-mic-url').value = 'khong-phai-url'; document.getElementById('cd-go').click(); })()");
  assert.match(await evaluate("document.querySelector('#calldev-dlg [role=alert]').textContent"), /URL RTSP hoặc HTTP hợp lệ/);
  assert.equal(await evaluate("!!document.getElementById('calldev-dlg')"), true, "URL sai ⇒ hộp vẫn mở");
  await evaluate(`(() => { document.getElementById('cd-mic-url').value = 'rtsp://cam/mic'; const s = document.getElementById('cd-speaker'); s.value = 'ha'; s.dispatchEvent(new Event('change')); document.getElementById('cd-speaker-ha').value = 'media_player.r1';
    const c = document.getElementById('cd-camera'); c.value = 'browser'; c.dispatchEvent(new Event('change')); document.getElementById('cd-remember').checked = true; document.getElementById('cd-go').click(); })()`);
  const got = await evaluate("window.p");
  assert.deepEqual([got.mic, got.speaker, got.camera, got.remember], [{ mode: "url", value: "rtsp://cam/mic" }, { mode: "ha", value: "media_player.r1" }, { mode: "browser", value: "" }, true]);
  assert.equal(JSON.parse(await evaluate("localStorage.getItem('zalo-calldev')")).skip, true, "nhớ lựa chọn");
  // 4) áp sau khi nghe máy: url/ha gửi máy chủ, browser bật luồng máy này; chỉ một lần; thoại bỏ qua camera
  await evaluate(`window.calls.length = 0; S.pendDev = { peer: "42", choices: ${JSON.stringify({ mic: got.mic, speaker: got.speaker, camera: got.camera })}, done: false };
    window.done = applyCallDevices({ call_id: 7, thread_id: 42, type: "video" })`); await evaluate("window.done");
  assert.deepEqual(await evaluate("window.calls"), [["/api/call/media", { call_id: 7, action: "start", target: "mic", source: "rtsp://cam/mic" }], ["/api/call/media", { call_id: 7, action: "start", target: "speaker", ha_device: "media_player.r1" }]]);
  assert.deepEqual(await evaluate("window.log"), ["bcam", "refresh"], "camera = thiết bị này ⇒ bật webcam máy");
  await evaluate("window.calls.length = 0; window.log.length = 0; applyCallDevices({ call_id: 7, thread_id: 42, type: 'video' })"); await sleep(50);
  assert.deepEqual(await evaluate("[window.calls, window.log]"), [[], []], "chỉ áp một lần cho mỗi cuộc gọi");
  await evaluate(`S.pendDev = { peer: "9", choices: { mic: { mode: "auto", value: "" }, speaker: { mode: "auto", value: "" }, camera: { mode: "browser", value: "" } }, done: false }; window.done = applyCallDevices({ call_id: 8, thread_id: 9, type: "user" })`); await evaluate("window.done");
  assert.deepEqual(await evaluate("[window.calls, window.log]"), [[], ["refresh"]], "automation = không làm gì; cuộc thoại bỏ qua camera");
  // tự bấm NGHE trên app: người nghe quyết định ⇒ KHÔNG có «Theo automation», có «Không nối thiết bị», mặc định «Thiết bị này», nhớ RIÊNG với gọi đi
  await evaluate("localStorage.removeItem('zalo-calldev'); (() => { window.q = pickCallDevices(true, true); })()");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#cd-mic option')].map((o) => o.value)"), ["off", "browser", "url", "ha"], "nghe: không có auto, có off");
  assert.equal(await evaluate("document.getElementById('cd-mic').value"), "browser", "mặc định: thiết bị này");
  assert.equal(await evaluate("document.getElementById('cd-go').textContent"), "Nghe video");
  assert.match(await evaluate("document.querySelector('#calldev-dlg .fwd-t').textContent"), /để nghe cuộc gọi/);
  await evaluate("document.getElementById('cd-speaker').value = 'off'; document.getElementById('cd-remember').checked = true; document.getElementById('cd-go').click()");
  const gotIn = await evaluate("window.q");
  assert.deepEqual([gotIn.mic.mode, gotIn.speaker.mode, gotIn.camera.mode], ["browser", "off", "browser"]);
  assert.equal(JSON.parse(await evaluate("localStorage.getItem('zalo-calldev-in')")).skip, true, "nhớ riêng cho nghe máy");
  assert.equal(await evaluate("localStorage.getItem('zalo-calldev')"), null, "không đụng bộ nhớ của gọi đi");
  await evaluate(`window.calls.length = 0; window.log.length = 0; S.pendDev = { peer: "5", choices: { mic: { mode: "off", value: "" }, speaker: { mode: "off", value: "" }, camera: { mode: "off", value: "" } }, done: false }; window.done = applyCallDevices({ call_id: 11, thread_id: 5, type: "video", direction: "in" })`); await evaluate("window.done");
  assert.deepEqual(await evaluate("[window.calls, window.log]"), [[], ["refresh"]], "«Không nối thiết bị» = không làm gì");
  // thiết bị HA đã chọn không còn trong danh mục ⇒ báo RÕ (không im lặng, không nói «lỗi mạng»)
  await evaluate(`window.toasts = []; toast = (m) => window.toasts.push(m); api = async (u, m, b) => ({ ok: false, error: "thiet_bi_ha_khong_co_trong_danh_sach" });
    S.pendDev = { peer: "9", choices: { mic: { mode: "ha", value: "sensor.cam_mic" }, speaker: { mode: "auto", value: "" }, camera: { mode: "auto", value: "" } }, done: false }; window.done = applyCallDevices({ call_id: 9, thread_id: 9, type: "user" })`); await evaluate("window.done");
  assert.match(await evaluate("window.toasts[0]"), /Mic gửi đi.*không khả dụng — tạm theo automation/);
});

test("ZALO-ACCOUNTS: mục «Tài khoản Zalo»: danh sách + Đang dùng, chuyển tài khoản (hỏi xác nhận), đổi tên, đăng xuất đúng uid, thêm bằng QR kiểu add và cập nhật khi xong", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ps = app.indexOf("// ---- Nhiều tài khoản Zalo"), pe = app.indexOf("async function setAccount() {");
  assert.ok(hs > 0 && ps > 0 && pe > ps, "không trích được mã nhiều tài khoản");
  assert.match(app, /accounts: setAccounts, account: setAccount/, "mục được nối vào màn cài đặt");
  assert.match(app, /\["accounts", "Tài khoản Zalo \(nhiều tài khoản\)"/, "mục có trong menu cài đặt");
  await evaluate(`
    window.calls = []; window.answer = true; window.reloaded = 0; window.qr = { state: "waiting", qr_image: "data:image/png;base64,AAAA", countdown: 80 };
    window.accts = [{ uid: "111", phonenum: "0900000001", login: true, label: "Nhà", default: true }, { uid: "222", phonenum: "0900000002", login: false, label: "", default: false }];
    var toast = () => {}; var section = (id, title, ...kids) => { const d = document.createElement("section"); d.id = id; d.append(...kids.filter(Boolean)); return d; };
    window.confirm = () => window.answer; window.prompt = () => "Văn phòng";
    var api = async (u, m, b) => { window.calls.push([u, m, b]); if (u === "/api/accounts") return { accounts: window.accts, default: "111" }; if (u === "/api/qr/status") return window.qr; return { ok: true }; };
  ` + app.slice(hs, he) + app.slice(ps, pe) + `;reloadApp = () => { window.reloaded++; }; window.go = async () => { document.body.replaceChildren(await setAccounts()); };`);
  await evaluate("window.go()");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.acc-row')].map((r) => [r.dataset.uid, r.querySelector('strong').textContent, !!r.querySelector('.pill.ok'), r.textContent.includes('Đang dùng')])"),
    [["111", "Nhà", true, true], ["222", "0900000002", false, false]], "tên gọi, số điện thoại làm tên khi chưa đặt, chỉ tài khoản mặc định có «Đang dùng»");
  assert.equal(await evaluate("document.querySelectorAll('.acc-row')[0].textContent.includes('Dùng tài khoản này')"), false, "tài khoản đang dùng không có nút chuyển");
  // chuyển tài khoản: từ chối xác nhận ⇒ không gửi; đồng ý ⇒ POST default rồi tải lại
  await evaluate("window.calls.length = 0; window.answer = false; [...document.querySelectorAll('.acc-row')[1].querySelectorAll('button')].find((b) => b.textContent === 'Dùng tài khoản này').click()"); await sleep(50);
  assert.deepEqual(await evaluate("window.calls"), [], "từ chối ⇒ không đổi");
  await evaluate("window.answer = true; [...document.querySelectorAll('.acc-row')[1].querySelectorAll('button')].find((b) => b.textContent === 'Dùng tài khoản này').click()"); await sleep(600);
  assert.deepEqual(await evaluate("window.calls"), [["/api/accounts/default", "POST", { uid: "222" }]]); assert.equal(await evaluate("window.reloaded"), 1, "đổi xong tải lại trang để dữ liệu theo tài khoản mới");
  // đổi tên + đăng xuất đúng uid
  await evaluate("window.calls.length = 0; [...document.querySelectorAll('.acc-row')[1].querySelectorAll('button')].find((b) => b.textContent === 'Đổi tên gọi').click()"); await sleep(80);
  assert.deepEqual(await evaluate("window.calls.find((c) => c[0] === '/api/accounts/label')"), ["/api/accounts/label", "POST", { uid: "222", label: "Văn phòng" }]);
  await evaluate("window.calls.length = 0; [...document.querySelectorAll('.acc-row')[1].querySelectorAll('button')].find((b) => b.textContent === 'Đăng xuất').click()"); await sleep(80);
  assert.deepEqual(await evaluate("window.calls.find((c) => c[0] === '/api/zalo/logout')"), ["/api/zalo/logout", "POST", { account: "222" }], "đăng xuất đúng tài khoản được bấm");
  // thêm bằng QR: gửi add:true, hiện ảnh QR, xong thì tải lại danh sách
  await evaluate("window.calls.length = 0; document.getElementById('acc-add-pc').click()"); await sleep(150);
  assert.deepEqual(await evaluate("window.calls.find((c) => c[0] === '/api/qr/new')"), ["/api/qr/new", "POST", { client: "pc", add: true }], "thêm tài khoản dùng add:true (không thay tài khoản đang dùng)");
  assert.match(await evaluate("document.querySelector('#acc-qr img').src"), /^data:image\/png/);
  await evaluate("window.accts.push({ uid: '333', phonenum: '0900000003', login: true, label: '', default: false }); window.qr = { state: 'done', phonenum: '0900000003' }; window.calls.length = 0"); await sleep(3300);
  assert.equal(await evaluate("document.querySelectorAll('.acc-row').length"), 3, "xong ⇒ danh sách có thêm tài khoản mới");
  assert.equal(await evaluate("document.getElementById('acc-add').children.length"), 0, "khung QR đóng lại");
});

test("ZALO-ME-BTN: bấm avatar hiện NGAY popup chuyển tài khoản (không phải đi vào Cài đặt); chọn tài khoản khác thì hỏi xác nhận rồi đổi", async (t) => {
  assert.match(app, /\$\("me-btn"\)\.addEventListener\("click", \(\) => avatarMenu\(\)\)/, "me-btn phải gọi avatarMenu, không phải openSettings trực tiếp");
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ps = app.indexOf("function popup(anchor, items, opts)"), pe = app.indexOf("\n}\n", ps) + 3;
  const ns = app.indexOf("const accName = "), ne = app.indexOf("\n", ns) + 1;
  const ms = app.indexOf("async function avatarMenu(anchor)"), me = app.indexOf("\n}\n", ms) + 3;
  assert.ok(hs > 0 && ps > 0 && ns > 0 && ms > 0, "không trích được h + popup + accName + avatarMenu");
  await evaluate(`
    document.body.innerHTML = '<button id="me-btn"></button>';
    var $ = (id) => document.getElementById(id);
    window.calls = []; window.answer = true; window.reloaded = 0;
    var toast = () => {}; var closePop = () => { const p = document.querySelector(".pop"); if (p) p.remove(); }; var popEl = null;
    var svg = () => null; var openSettings = (sec) => { window.calls.push(["openSettings", sec]); };
    var reloadApp = () => { window.reloaded++; };
    var api = async (u, m, b) => { window.calls.push([u, m, b]); if (u === "/api/accounts") return { accounts: window.accts }; return { ok: true }; };
    window.confirm = () => window.answer;
  ` + app.slice(hs, he) + app.slice(ps, pe) + app.slice(ns, ne) + app.slice(ms, me) + `;document.getElementById("me-btn").addEventListener("click", avatarMenu);`);
  await evaluate(`window.accts = [{ uid: "111", phonenum: "0900000001", login: true, default: true }, { uid: "222", phonenum: "0900000002", login: false, default: false }]; document.getElementById("me-btn").click();`);
  await sleep(30);
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.pop button')].map((b) => b.textContent)"),
    ["✓ 0900000001", "0900000002 · chưa đăng nhập", "Quản lý tài khoản…"], "popup liệt kê tài khoản, đánh dấu tài khoản đang dùng, có lối vào Cài đặt đầy đủ");
  // bấm tài khoản khác ⇒ hỏi xác nhận rồi đổi
  await evaluate("window.calls.length = 0; [...document.querySelectorAll('.pop button')][1].click()"); await sleep(600);
  assert.deepEqual(await evaluate("window.calls.find((c) => c[0] === '/api/accounts/default')"), ["/api/accounts/default", "POST", { uid: "222" }]);
  assert.equal(await evaluate("window.reloaded"), 1, "đổi xong tải lại app");
  // «Quản lý tài khoản…» vẫn mở Cài đặt như trước (cho thêm/đổi tên/đăng xuất)
  await evaluate(`window.accts = [{ uid: "111", phonenum: "0900000001", login: true, default: true }, { uid: "222", phonenum: "0900000002", login: false, default: false }]; window.calls.length = 0; document.getElementById("me-btn").click();`);
  await sleep(30);
  await evaluate("window.calls.length = 0; [...document.querySelectorAll('.pop button')].find((b) => b.textContent === 'Quản lý tài khoản…').click()");
  assert.deepEqual(await evaluate("window.calls"), [["openSettings", "accounts"]]);
});

test("ZALO-LINKIFY: tin chữ thường có URL ⇒ tự thành thẻ <a> bấm mở tab mới, không còn chữ trơ", async (t) => {
  const { evaluate } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ls = app.indexOf("const URL_RE = "), le = app.indexOf("\n}\n", app.indexOf("function linkify(")) + 3;
  assert.ok(hs > 0 && ls > 0 && le > ls, "không trích được linkify");
  await evaluate(app.slice(hs, he) + app.slice(ls, le) + `
    window.a = linkify("tiền đâu mua máy giặt: https://github.com/sionetta/wm_animated_ha_card xem thử");
    window.b = linkify("không có link nào ở đây cả");
    window.c = linkify("https://a.example lẫn https://b.example hai link liền nhau");
  `);
  assert.deepEqual(await evaluate(`[...window.a.childNodes].map((n) => [n.nodeName, n.tagName === "A" ? n.href : n.textContent])`),
    [["#text", "tiền đâu mua máy giặt: "], ["A", "https://github.com/sionetta/wm_animated_ha_card"], ["#text", " xem thử"]], "URL giữa câu thành <a>, chữ còn lại vẫn là chữ thường");
  assert.equal(await evaluate("window.b.childNodes.length === 1 && window.b.firstChild.nodeName === '#text'"), true, "không có URL thì chỉ là chữ thường, không bọc gì");
  assert.equal(await evaluate("[...window.c.childNodes].filter((n) => n.nodeName === 'A').length"), 2, "nhiều URL liền nhau đều thành link riêng");
  await evaluate('document.body.appendChild(window.a)');
  assert.deepEqual(await evaluate('[document.querySelector("body > a").target, document.querySelector("body > a").rel]'), ["_blank", "noopener"]);
});

test("ZALO-ME-BTN-ONLY: đã bỏ ô chọn nhanh #acc-quick; menu avatar là lối duy nhất — 1 tài khoản ⇒ «Chưa có tài khoản khác…», ≥2 ⇒ liệt kê + ✓ + POST default; điện thoại vào qua dòng đầu Cài đặt", async (t) => {
  const fs = require("node:fs"), path = require("node:path");
  const dir = path.join(__dirname, "..", "static", "zalo");
  for (const f of ["index.html", "app.css", "app.js"]) assert.doesNotMatch(fs.readFileSync(path.join(dir, f), "utf8"), /acc-quick|loadAccQuick/, f + " không còn dấu vết ô chọn nhanh");
  assert.match(fs.readFileSync(path.join(dir, "app.css"), "utf8"), /html\[data-bp="phone"\] \.rail \.me/, "bố cục điện thoại vẫn ẩn #me-btn ⇒ cần lối khác (dòng set-me)");
  assert.match(app, /id: "set-me"[^\n]*avatarMenu\(e\.currentTarget\)/, "điện thoại: dòng «tài khoản đang dùng» đầu Cài đặt mở cùng avatarMenu");
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ps = app.indexOf("function popup(anchor, items, opts)"), pe = app.indexOf("\n}\n", ps) + 3;
  const ns = app.indexOf("const accName = "), ne = app.indexOf("\n", ns) + 1;
  const ms = app.indexOf("async function avatarMenu(anchor)"), me = app.indexOf("\n}\n", ms) + 3;
  assert.ok(hs > 0 && ps > 0 && ns > 0 && ms > 0, "không trích được h + popup + accName + avatarMenu");
  await evaluate(`
    document.body.innerHTML = '<button id="me-btn"></button><button id="alt-anchor"></button>';
    var $ = (id) => document.getElementById(id);
    window.calls = []; window.answer = true; window.reloaded = 0;
    var toast = () => {}; var closePop = () => { const p = document.querySelector(".pop"); if (p) p.remove(); }; var popEl = null;
    var svg = () => null; var openSettings = (sec) => { window.calls.push(["openSettings", sec]); };
    var reloadApp = () => { window.reloaded++; };
    var api = async (u, m, b) => { window.calls.push([u, m, b]); if (u === "/api/accounts") return { accounts: window.accts }; return { ok: true }; };
    window.confirm = () => window.answer;
  ` + app.slice(hs, he) + app.slice(ps, pe) + app.slice(ns, ne) + app.slice(ms, me) + `;window.menu = avatarMenu;`);
  // 1 tài khoản ⇒ mục «Chưa có tài khoản khác…» + Quản lý
  await evaluate(`window.accts = [{ uid: "111", phonenum: "0900000001", login: true, default: true }]; window.menu();`);
  await sleep(30);
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.pop button')].map((b) => b.textContent)"), ["Chưa có tài khoản khác để chuyển", "Quản lý tài khoản…"]);
  // ≥2 tài khoản ⇒ liệt kê, ✓ tài khoản đang dùng; bấm tài khoản khác ⇒ xác nhận + POST default + tải lại
  await evaluate(`window.accts = [{ uid: "111", phonenum: "0900000001", login: true, default: true }, { uid: "222", phonenum: "0900000002", login: false, default: false }]; window.menu();`);
  await sleep(30);
  assert.deepEqual(await evaluate("[...document.querySelectorAll('.pop button')].map((b) => b.textContent)"), ["✓ 0900000001", "0900000002 · chưa đăng nhập", "Quản lý tài khoản…"]);
  await evaluate("window.calls.length = 0; [...document.querySelectorAll('.pop button')][1].click()"); await sleep(600);
  assert.deepEqual(await evaluate("window.calls.find((c) => c[0] === '/api/accounts/default')"), ["/api/accounts/default", "POST", { uid: "222" }]);
  assert.equal(await evaluate("window.reloaded"), 1, "đổi xong tải lại app");
  // neo khác (dòng Cài đặt trên điện thoại) vẫn mở cùng menu
  await evaluate(`window.calls.length = 0; window.menu($("alt-anchor"));`); await sleep(30);
  assert.equal(await evaluate("document.querySelectorAll('.pop button').length"), 3, "neo khác vẫn ra cùng menu");
});

test("ZALO-QR-SWITCH: màn hình QR (chặn hết, không có nút nào khác) cho chuyển sang tài khoản KHÁC còn đăng nhập, khỏi phải quét QR", async (t) => {
  // Chủ máy báo thật: một tài khoản bị đá (remote_revoked) hiện màn QR chặn hết, dù tài khoản kia vẫn còn đăng nhập
  // bình thường — "có 1 tài khoản logout thôi mà, của tôi còn 1 tk". loadQrSwitch() thêm lối tắt chuyển tài khoản.
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const ns = app.indexOf("const accName = "), ne = app.indexOf("\n", ns) + 1;
  const qs = app.indexOf("async function loadQrSwitch()"), qe = app.indexOf("\nfunction startQr(client)");
  assert.ok(hs > 0 && qs > 0 && qe > qs, "không trích được loadQrSwitch");
  await evaluate(`
    document.body.innerHTML = '<div id="qr-switch" hidden></div>';
    window.calls = []; window.reloaded = 0; window.answer = true;
    var $ = (id) => document.getElementById(id);
    var toast = (m) => { window.toastMsg = m; }; var reloadApp = () => { window.reloaded++; };
    var api = async (u, m, b) => { window.calls.push([u, m, b]); if (u === "/api/accounts") return { accounts: window.accts }; return { ok: true }; };
    window.confirm = () => window.answer;
  ` + app.slice(hs, he) + app.slice(ns, ne) + app.slice(qs, qe));
  // chỉ có 1 tài khoản (chính nó) ⇒ ẩn, không có gì để chuyển sang
  await evaluate(`window.accts = [{ uid: "111", phonenum: "0900000001", login: false, default: true }]; window.go = loadQrSwitch;`);
  await evaluate("window.go()");
  assert.equal(await evaluate("document.getElementById('qr-switch').hidden"), true, "không có tài khoản khác ⇒ ẩn");
  // có tài khoản khác nhưng CŨNG chưa đăng nhập ⇒ vẫn ẩn (chuyển sang cũng vô dụng)
  await evaluate(`window.accts = [{ uid: "111", phonenum: "0900000001", login: false, default: true }, { uid: "222", phonenum: "0900000002", login: false, default: false }];`);
  await evaluate("window.go()");
  assert.equal(await evaluate("document.getElementById('qr-switch').hidden"), true, "tài khoản khác cũng chưa đăng nhập ⇒ vẫn ẩn");
  // có tài khoản khác ĐANG đăng nhập ⇒ hiện, đúng tên, không liệt kê chính tài khoản hiện tại (default)
  await evaluate(`window.accts = [{ uid: "111", phonenum: "0900000001", login: false, default: true }, { uid: "222", phonenum: "0900000002", login: true, default: false }, { uid: "333", phonenum: "0900000003", login: true, default: false }];`);
  await evaluate("window.go()");
  assert.equal(await evaluate("document.getElementById('qr-switch').hidden"), false, "có tài khoản khác còn sống ⇒ hiện lối tắt");
  assert.deepEqual(await evaluate("[...document.querySelectorAll('#qr-switch button')].map((b) => b.textContent)"), ["0900000002", "0900000003"], "chỉ liệt kê tài khoản KHÁC đang đăng nhập, không có tài khoản hiện tại (111)");
  // bấm vào một tài khoản ⇒ hỏi xác nhận rồi POST default + tải lại (đúng mẫu avatarMenu đã có)
  await evaluate("window.calls.length = 0; window.answer = true; document.querySelectorAll('#qr-switch button')[1].click();"); await sleep(600);
  assert.deepEqual(await evaluate("window.calls.find((c) => c[0] === '/api/accounts/default')"), ["/api/accounts/default", "POST", { uid: "333" }]);
  assert.equal(await evaluate("window.reloaded"), 1, "đổi xong tải lại app");
  // từ chối xác nhận ⇒ không gửi gì
  await evaluate("window.calls.length = 0; window.answer = false; document.querySelectorAll('#qr-switch button')[0].click();"); await sleep(50);
  assert.equal(await evaluate("window.calls.find((c) => c[0] === '/api/accounts/default')"), undefined, "từ chối ⇒ không đổi tài khoản");
});

test("ZALO-THEME-SYNC: trình duyệt tải lại hình nền khi có sự kiện «wallpaper»; ô «tự áp chủ đề» đọc/ghi đúng và hoàn tác khi lỗi", async (t) => {
  assert.match(app, /wallpaper: \(\) => \{ loadWallpapers\(\); \}/, "listener SSE «wallpaper» gọi loadWallpapers");
  const { evaluate, sleep } = await chrome(t);
  const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
  const us = app.indexOf("async function setUi() {"), ue = app.indexOf("\nasync function setWebhook() {");
  assert.ok(hs > 0 && us > 0 && ue > us, "không trích được setUi");
  await evaluate(`
    window.calls = []; window.fail = false; window.on = true;
    const store = {}; Object.defineProperty(window, 'localStorage', { value: { getItem: (k) => store[k] ?? null, setItem: (k, v) => { store[k] = String(v); } }, configurable: true });
    var root = document.documentElement, S = { sound: true }, toast = () => {}, scalePref = () => "auto", setScale = () => {}, applyTheme = () => {}, lookControls = () => document.createElement("div"), openWallpaperPicker = () => {}, renderSettings = () => {};
    var section = (id, title, ...kids) => { const d = document.createElement("section"); d.id = id; d.append(...kids.filter(Boolean)); return d; }; var notifyOn = () => false, setNotifyPref = async () => false;
    var api = async (u, m, b) => { window.calls.push([u, m, b]); if (u === "/api/settings/theme_sync") { if (m === "POST") return window.fail ? { error: "loi_gia" } : { ok: true, enabled: b.enabled }; return { ok: true, enabled: window.on }; } return {}; };
  ` + app.slice(hs, he) + app.slice(us, ue) + `;window.go = async () => { document.body.replaceChildren(await setUi()); };`);
  await evaluate("window.go()");
  assert.equal(await evaluate("document.getElementById('set-theme-sync').checked"), true, "mặc định BẬT");
  await evaluate("window.on = false; window.go()");
  assert.equal(await evaluate("document.getElementById('set-theme-sync').checked"), false, "đọc đúng trạng thái đã lưu");
  await evaluate("window.calls.length = 0; (() => { const c = document.getElementById('set-theme-sync'); c.checked = true; c.dispatchEvent(new Event('change')); })()"); await sleep(80);
  assert.deepEqual(await evaluate("window.calls"), [["/api/settings/theme_sync", "POST", { enabled: true }]]);
  await evaluate("window.fail = true; (() => { const c = document.getElementById('set-theme-sync'); c.checked = false; c.dispatchEvent(new Event('change')); })()"); await sleep(80);
  assert.equal(await evaluate("document.getElementById('set-theme-sync').checked"), true, "lỗi máy chủ ⇒ hoàn tác ô tick");
});

test("ZALO-WP-PACK: tab «Từ APK» liệt kê ảnh trong gói ngoài, chọn ⇒ {kind:tile,file}; gói rỗng ⇒ hướng dẫn nhập", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const wp = readFileSync(`${root}/static/zalo/wallpaper.js`, "utf8"), art = readFileSync(`${root}/static/zalo/wallpaper-art.js`, "utf8"), css = readFileSync(`${root}/static/zalo/app.css`, "utf8");
  await evaluate(`const st = document.createElement("style"); st.textContent = ${JSON.stringify(css)}; document.head.append(st); window.saved = [];` + art + ";" + wp +
    `;Wallpaper.setPackUrl((f) => "/pack/" + f); window.open1 = (pack) => Wallpaper.openPicker({ title: "t", current: null, imageUrl: (f) => f, mine: [], pack, upload: async () => ({ error: "x" }), save: async (entry) => { window.saved.push(entry); return { ok: true }; }, onClose() {} });`);
  const tabs = "[...document.querySelectorAll('.wp-tab')]";
  await evaluate("window.open1([])");
  await evaluate(`${tabs}.find((b) => b.textContent === 'Từ APK').click()`);
  assert.match(await evaluate("[...document.querySelectorAll('.wp-body .wp-msg')].map((p) => p.textContent).join('|')"), /hoạ tiết nhỏ lặp lại.*nhap_hinh_nen_apk\.py/is, "có ghi chú hoạ tiết nhỏ + gói rỗng ⇒ hướng dẫn nhập");
  await evaluate("document.getElementById('wp-cancel').click(); window.open1(['bg_01.png', 'bg_02.png', '../x.png', 'a.txt'])");
  await evaluate(`${tabs}.find((b) => b.textContent === 'Từ APK').click()`);
  assert.equal(await evaluate("document.querySelectorAll('.wp-pr.pack').length"), 2, "tên không hợp lệ bị bỏ (../x.png, a.txt)");
  assert.match(await evaluate("document.querySelector('.wp-pr.pack').style.background"), /\/pack\/bg_01\.png/, "ô xem trước dùng đúng đường dẫn gói");
  await evaluate("document.querySelectorAll('.wp-pr.pack')[1].click()");
  assert.match(await evaluate("document.querySelector('.wp-preview .wp-layer').style.background"), /\/pack\/bg_02\.png/, "xem trước lát ảnh đã chọn");
  await evaluate("document.getElementById('wp-save').click()"); await sleep(100);
  assert.deepEqual(await evaluate("window.saved[0]"), { kind: "tile", file: "bg_02.png" });
});

test("ZALO-401-NO-LOOP: api() chỉ điều hướng /login khi THIẾU ĐĂNG NHẬP APP, không điều hướng khi chỉ thiếu phiên Zalo (tránh vòng lặp tải lại)", async (t) => {
  const { evaluate } = await chrome(t);
  const as = app.indexOf("const withAcct = "), ae = app.indexOf("\n}\n", app.indexOf("async function api(path")) + 3;   // api() dùng withAcct() đứng ngay trước nó
  assert.ok(as > 0 && ae > as, "không trích được api()");
  // window.location không cho defineProperty, và top-level "let location" đụng thẳng biến toàn cục có sẵn (Chrome chặn cả
  // hai) — bọc trong IIFE để "location" thành biến cục bộ THẬT (không đụng global), api() định nghĩa CÙNG trong đó nên tra
  // theo phạm vi từ vựng sẽ bắt đúng biến che này; gắn api ra window để các evaluate() sau gọi lại được.
  await evaluate(`window.__navigated = null; window.__zIng = ""; window.S = { uid: "" };
    window.__status = 401; window.__body = {};
    window.fetch = async () => ({ status: window.__status, json: async () => window.__body });
    (function () {
      let location = { set href(v) { window.__navigated = v; }, get href() { return window.__navigated; } };
      ` + app.slice(as, ae) + `
      window.api = api;
    })();`);
  // thiếu đăng nhập ỨNG DỤNG (chua_dang_nhap_app) ⇒ phải điều hướng + ném lỗi.
  await evaluate('window.__body = { error: "chua_dang_nhap_app" };');
  assert.equal(await evaluate('(async () => { try { await api("/api/settings/appearance"); return "khong_nem"; } catch (e) { return e.message; } })()'), "chua_dang_nhap_app");
  assert.equal(await evaluate("window.__navigated"), "/login", "phải điều hướng sang /login");
  // chỉ thiếu phiên ZALO (chua_dang_nhap) ⇒ KHÔNG điều hướng, trả lại dữ liệu cho nơi gọi tự xử lý (vd hiện QR).
  await evaluate('window.__navigated = null; window.__body = { error: "chua_dang_nhap" };');
  assert.deepEqual(await evaluate('api("/api/settings/appearance")'), { error: "chua_dang_nhap" });
  assert.equal(await evaluate("window.__navigated"), null, "KHÔNG được điều hướng — đây chính là lỗi gây vòng lặp tải lại đo thật 25/11 (8906 request/1,3 phút)");
});

test("ZALO-API-ACCOUNT-PIN: api() ghim ?account=S.uid vào MỌI lệnh gọi chưa tự chọn tài khoản, tránh tin nhắn lẫn giữa 2 tài khoản", async (t) => {
  // Chủ máy báo "tin nhắn Zalo này nhảy sang Zalo khác" — gốc: tài khoản "mặc định" dùng CHUNG cho mọi trình duyệt
  // (xem confirm() lúc đổi: "áp cho mọi trình duyệt"); mọi lệnh /api/thread, /api/conversations… không tự kèm
  // ?account= thì server lấy đúng mặc định đó (account_registry.rs::context) — ai đổi mặc định ở đâu, tab đang mở
  // một tài khoản khác lập tức bị lệch sang tài khoản mới ở lần gọi kế tiếp, dù không bấm gì ở tab đó.
  const { evaluate } = await chrome(t);
  const as = app.indexOf("const withAcct = "), ae = app.indexOf("\n}\n", app.indexOf("async function api(path")) + 3;   // api() dùng withAcct() đứng ngay trước nó
  assert.ok(as > 0 && ae > as, "không trích được api()");
  await evaluate(`window.__calls = []; window.S = { uid: "" };
    window.fetch = async (path) => { window.__calls.push(path); return { status: 200, json: async () => ({ ok: true }) }; };
    (function () { let location = {};
      ` + app.slice(as, ae) + `
      window.api = api;
    })();`);
  // chưa boot xong (S.uid rỗng) ⇒ không ghim gì, theo đúng mặc định máy chủ (như lúc mở /api/status lần đầu).
  await evaluate('api("/api/conversations")');
  assert.equal(await evaluate("window.__calls.at(-1)"), "/api/conversations", "S.uid rỗng (chưa boot) thì giữ nguyên đường dẫn");
  // đã boot xong, có S.uid ⇒ mọi lệnh tự ghim đúng tài khoản đó.
  await evaluate('window.S.uid = "111"; window.__calls.length = 0;');
  await evaluate('api("/api/conversations")');
  assert.equal(await evaluate("window.__calls.at(-1)"), "/api/conversations?account=111");
  // đường dẫn đã có tham số khác (vd ?type=user&count=50) ⇒ nối thêm bằng "&", không ghi đè.
  await evaluate('api("/api/thread/9/history?type=user&count=50")');
  assert.equal(await evaluate("window.__calls.at(-1)"), "/api/thread/9/history?type=user&count=50&account=111");
  // đường dẫn TỰ đã chọn tài khoản khác (vd xem lịch sử cuộc gọi của watch) ⇒ KHÔNG ghi đè lên lựa chọn đó.
  await evaluate('api("/api/thread/9/history?account=222")');
  assert.equal(await evaluate("window.__calls.at(-1)"), "/api/thread/9/history?account=222", "đường dẫn đã tự chỉ định tài khoản thì giữ nguyên, không ghim chồng S.uid");
  // body đã tự chỉ định "account" (vd đăng xuất một tài khoản KHÁC tài khoản đang xem — /api/zalo/logout) ⇒ KHÔNG
  // thêm ?account= vào URL (mới gây "account_khong_khop" ở server, account_registry.rs:71), để nguyên cho body quyết.
  await evaluate('api("/api/zalo/logout", "POST", { account: "222" })');
  assert.equal(await evaluate("window.__calls.at(-1)"), "/api/zalo/logout", "body đã tự chọn tài khoản thì URL không ghim thêm, tránh account_khong_khop");
});

test("TC-VISIBILITY-UNREAD: tab ẩn → visible tự nối lại SSE + fetch /api/conversations cập nhật badge/title; mark_seen hạ unread ngay", async (t) => {
  const { evaluate, sleep } = await chrome(t);
  const sseJs = readFileSync(`${root}/static/zalo/sse.js`, "utf8");
  const badgeBegin = app.indexOf("function renderBadges() {");
  const badgeEnd = app.indexOf("\n}\n", badgeBegin) + 3;
  const sseBegin = app.indexOf("let sseRecovery = null;");
  const convEnd = app.indexOf("// ---- đăng nhập QR", sseBegin);
  assert.ok(badgeBegin > 0 && badgeEnd > badgeBegin && sseBegin > 0 && convEnd > sseBegin, "không trích được renderBadges + connectSse + loadConversations");
  await evaluate(`
    document.title = "Zalo";
    document.body.innerHTML = '<span id="dot-chats" hidden></span><span id="dot-watch" hidden></span>';
    window.__hidden = true;
    Object.defineProperty(document, "hidden", { get: () => window.__hidden, configurable: true });
    window.__sources = [];
    window.EventSource = class FakeES {
      constructor(url) { this.url = url; this.listeners = {}; this.closed = false; window.__sources.push(this); }
      addEventListener(name, fn) { this.listeners[name] = fn; }
      emit(name, data) { if (this.listeners[name]) this.listeners[name]({ data }); }
      open() { if (this.onopen) this.onopen(); }
      error() { if (this.onerror) this.onerror(); }
      close() { this.closed = true; }
    };
    window.__threads = [
      { thread_type: "user", thread_id: "1", count: 3, incoming_count: 3, unread: 3, name: "An", stranger: false },
      { thread_type: "group", thread_id: "2", count: 2, incoming_count: 2, unread: 2, name: "Nhóm", stranger: false },
    ];
    window.__apiCalls = []; window.__renders = 0;
    var $ = (id) => document.getElementById(id);
    var S = { tab: "chats", uid: "u1", conv: {}, convReady: false, cur: null, sse: false, sseSeen: 0, lastTime: 0, msgs: [], people: new Map() };
    var rowKey = (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id);
    var unreadTotal = () => Object.values(S.conv).reduce((n, c) => n + (c.unread || 0), 0);
    var strangerList = () => Object.values(S.conv).filter((c) => c.stranger && c.incoming_count !== 0);
    var isRealName = (v, id) => !!String(v || "").trim() && String(v).trim() !== String(id || "");
    var loadPins = async () => {}; var loadCalls = () => {}; var loadFiles = async () => {};
    var mergeMsgs = () => false; var renderMsgs = () => {};
    var renderList = () => { window.__renders++; }; var renderWatch = () => {}; var refreshPeople = () => { window.__renders++; };
    var onMessageEvent = () => {};
    var api = async (path) => { window.__apiCalls.push(path); if (path === "/api/conversations") return { threads: window.__threads.map((x) => Object.assign({}, x)) }; return { messages: [] }; };
  ` + sseJs + "\n" + app.slice(badgeBegin, badgeEnd) + "\n" + app.slice(sseBegin, convEnd) + `;window.__connectSse = connectSse; window.__loadConversations = loadConversations; window.__S = S;`);

  // 1) Tab ẩn, SSE đứt; tải nền không tự xoá unread của hội thoại đang mở
  await evaluate(`window.__connectSse(); window.__sources[0].open(); window.__sources[0].error(); window.__S.cur = { type: "user", id: "1" };`);
  await evaluate(`window.__loadConversations()`);
  assert.equal(await evaluate(`window.__S.conv["user|1"].unread`), 3, "tab ẩn không được tự đặt unread=0");
  assert.equal(await evaluate(`document.title`), "(5) Zalo");
  assert.equal(await evaluate(`document.getElementById("dot-chats").textContent`), "5");

  // 2) Tab hiện lại (visibilitychange) ⇒ nối lại SSE + fetch /api/conversations + cập nhật badge/title
  await evaluate(`window.__S.cur = null; window.__apiCalls.length = 0; window.__renders = 0; window.__hidden = false; document.dispatchEvent(new Event("visibilitychange"));`);
  await sleep(50);
  assert.equal(await evaluate(`window.__sources.length`), 2, "visibilitychange nối lại SSE");
  assert.equal(await evaluate(`window.__sources.filter((s) => !s.closed).length`), 1, "chỉ giữ 1 kết nối SSE mở");
  assert.equal(await evaluate(`window.__apiCalls.includes("/api/conversations")`), true, "fetch /api/conversations");
  assert.equal(await evaluate(`document.title`), "(5) Zalo");
  assert.equal(await evaluate(`document.getElementById("dot-chats").hidden`), false);
  assert.ok((await evaluate(`window.__renders`)) >= 1);

  // 3) Sự kiện SSE mark_seen từ thiết bị khác ⇒ hạ unread + title + dot-chats ngay
  await evaluate(`window.__threads[0].unread = 0; window.__sources.at(-1).open(); window.__sources.at(-1).emit("mark_seen", JSON.stringify({ thread_type: "user", thread_id: "1" }));`);
  assert.equal(await evaluate(`window.__S.conv["user|1"].unread`), 0);
  assert.equal(await evaluate(`document.title`), "(2) Zalo");
  assert.equal(await evaluate(`document.getElementById("dot-chats").textContent`), "2");
  await sleep(50);

  // 4) Đọc hết ⇒ title về "Zalo", ẩn badge; JSON lỗi không văng
  await evaluate(`window.__threads[1].unread = 0; window.__sources.at(-1).emit("mark_seen", JSON.stringify({ thread_type: "group", thread_id: "2" }));`);
  assert.equal(await evaluate(`document.title`), "Zalo");
  assert.equal(await evaluate(`document.getElementById("dot-chats").hidden`), true);
  await evaluate(`window.__sources.at(-1).emit("mark_seen", "{broken-json");`);
});
