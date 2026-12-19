// Chỉ dữ liệu tổng hợp; không cần gói npm.
const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { spawn, spawnSync } = require("node:child_process");
const { test } = require("node:test");

const PNG_1X1 = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aN2kAAAAASUVORK5CYII=",
  "base64",
);
const DEFAULT_PHOTO_PATH = "/api/file/view?thread_type=group&thread_id=g1&msg_id=p1&thumb=1";

function extractFnBody(source, signature) {
  const start = source.indexOf(signature);
  if (start === -1) return null;
  const openBrace = source.indexOf("{", start);
  if (openBrace === -1) return null;

  let depth = 0;
  for (let i = openBrace; i < source.length; i++) {
    const ch = source[i];
    const next = source[i + 1];

    if (ch === "/" && next === "/") {
      i += 2;
      while (i < source.length && source[i] !== "\n") i++;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i + 1 < source.length && !(source[i] === "*" && source[i + 1] === "/")) i++;
      i++;
      continue;
    }
    if (ch === "\"") {
      i++;
      while (i < source.length) {
        if (source[i] === "\\") {
          i += 2;
          continue;
        }
        if (source[i] === "\"") break;
        i++;
      }
      continue;
    }
    if (ch === "'" && (next === "\\" || (source[i + 2] === "'"))) {
      i += next === "\\" ? 3 : 2;
      continue;
    }
    if (ch === "{") depth++;
    if (ch === "}") {
      depth--;
      if (depth === 0) return source.slice(openBrace, i + 1);
    }
  }
  return null;
}

function parseCookies(cookieHeader) {
  const map = new Map();
  if (!cookieHeader) return map;
  for (const part of String(cookieHeader).split(";")) {
    const eq = part.indexOf("=");
    if (eq === -1) continue;
    const name = part.slice(0, eq).trim();
    const value = part.slice(eq + 1).trim();
    if (name) map.set(name, value);
  }
  return map;
}

function parseCacheControl(headerValue) {
  const directives = new Map();
  if (!headerValue) return directives;
  for (const rawPart of String(headerValue).split(",")) {
    const part = rawPart.trim();
    if (!part) continue;
    const eq = part.indexOf("=");
    if (eq === -1) {
      directives.set(part.toLowerCase(), true);
    } else {
      const key = part.slice(0, eq).trim().toLowerCase();
      let val = part.slice(eq + 1).trim();
      if (val.startsWith("\"") && val.endsWith("\"")) val = val.slice(1, -1);
      directives.set(key, val);
    }
  }
  return directives;
}

function startFixtureServer({ withVary = true, etag = "\"t-fixture\"" } = {}) {
  const sessions = new Set();
  const state = { serverHits: 0 };

  const server = http.createServer((req, res) => {
    const url = new URL(req.url || "/", "http://127.0.0.1");

    if (req.method === "GET" && url.pathname === "/") {
      res.writeHead(200, {
        "Content-Type": "text/html; charset=utf-8",
        "Cache-Control": "no-store",
      });
      res.end(`<!doctype html>
<html lang="vi">
<head><meta charset="utf-8"><title>Kiểm cache ảnh</title></head>
<body>
<div id="app"></div>
<script>
window.loadImage = (url) => new Promise((resolve) => {
  const img = new Image();
  img.onload = () => resolve({ ok: true, naturalWidth: img.naturalWidth, naturalHeight: img.naturalHeight });
  img.onerror = () => resolve({ ok: false, naturalWidth: img.naturalWidth, naturalHeight: img.naturalHeight });
  img.src = url;
  document.getElementById("app").appendChild(img);
});
window.fetchDefault = async (url) => {
  const resp = await fetch(url, { cache: "default", credentials: "include" });
  const buf = await resp.arrayBuffer();
  return { status: resp.status, size: buf.byteLength, vary: resp.headers.get("vary") || "", cacheControl: resp.headers.get("cache-control") || "" };
};
</script>
</body>
</html>`);
      return;
    }

    if (url.pathname === "/favicon.ico") {
      res.writeHead(204);
      res.end();
      return;
    }

    if (req.method === "POST" && url.pathname === "/api/app/login") {
      req.resume();
      const token = crypto.randomBytes(16).toString("hex");
      sessions.add(token);
      res.writeHead(200, {
        "Content-Type": "application/json",
        "Cache-Control": "no-store",
        "Set-Cookie": `zalo_pc_app=${token}; HttpOnly; Path=/; SameSite=Lax; Max-Age=28800`,
      });
      res.end(JSON.stringify({ ok: true }));
      return;
    }

    if (req.method === "POST" && url.pathname === "/api/app/logout") {
      req.resume();
      const token = parseCookies(req.headers.cookie).get("zalo_pc_app");
      if (token) sessions.delete(token);
      res.writeHead(200, {
        "Content-Type": "application/json",
        "Cache-Control": "no-store",
        "Set-Cookie": "zalo_pc_app=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0",
      });
      res.end(JSON.stringify({ ok: true }));
      return;
    }

    if (req.method === "GET" && url.pathname === "/api/file/view") {
      state.serverHits++;
      const token = parseCookies(req.headers.cookie).get("zalo_pc_app");
      if (!token || !sessions.has(token)) {
        res.writeHead(401, {
          "Content-Type": "application/json",
          "Cache-Control": "no-store",
        });
        res.end(JSON.stringify({ error: "unauthorized" }));
        return;
      }
      const headers = {
        "Content-Type": "image/png",
        "Content-Length": String(PNG_1X1.length),
        "Cache-Control": "private, max-age=31536000, immutable",
        ETag: etag,
      };
      if (withVary) headers.Vary = "Cookie";
      res.writeHead(200, headers);
      res.end(PNG_1X1);
      return;
    }

    res.writeHead(404, { "Content-Type": "application/json", "Cache-Control": "no-store" });
    res.end(JSON.stringify({ error: "not_found" }));
  });

  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({
        baseUrl: `http://127.0.0.1:${addr.port}`,
        state,
        close: () => {
          server.closeAllConnections();
          return new Promise((done) => server.close(done));
        },
      });
    });
  });
}

function rawHttpRequest(targetUrl, method, headers, body) {
  return new Promise((resolve, reject) => {
    const req = http.request(
      targetUrl,
      { method, headers },
      (res) => {
        const chunks = [];
        res.on("data", (chunk) => chunks.push(chunk));
        res.on("end", () => {
          resolve({
            status: res.statusCode || 0,
            headers: res.headers,
            body: Buffer.concat(chunks),
          });
        });
      },
    );
    req.on("error", reject);
    if (body) req.write(body);
    req.end();
  });
}

function createPrivateHttpCache(baseUrl) {
  const cookieJar = new Map();
  const entries = new Map();
  let networkHits = 0;

  function applySetCookies(setCookieHeader) {
    if (!setCookieHeader) return;
    const list = Array.isArray(setCookieHeader) ? setCookieHeader : [setCookieHeader];
    for (const raw of list) {
      const parts = raw.split(";").map((p) => p.trim());
      const first = parts[0] || "";
      const eq = first.indexOf("=");
      if (eq === -1) continue;
      const name = first.slice(0, eq).trim();
      const value = first.slice(eq + 1).trim();
      let maxAge = null;
      for (const attr of parts.slice(1)) {
        const aeq = attr.indexOf("=");
        const key = (aeq === -1 ? attr : attr.slice(0, aeq)).trim().toLowerCase();
        if (key === "max-age" && aeq !== -1) {
          const parsed = Number.parseInt(attr.slice(aeq + 1).trim(), 10);
          if (Number.isFinite(parsed)) maxAge = parsed;
        }
      }
      if (!value || (maxAge !== null && maxAge <= 0)) {
        cookieJar.delete(name);
      } else {
        cookieJar.set(name, value);
      }
    }
  }

  function buildRequestHeaders(extraHeaders = {}) {
    const normalized = {};
    for (const [key, value] of Object.entries(extraHeaders)) {
      if (value !== undefined) normalized[key.toLowerCase()] = String(value);
    }
    if (!("cookie" in normalized) && cookieJar.size > 0) {
      normalized.cookie = [...cookieJar.entries()].map(([k, v]) => `${k}=${v}`).join("; ");
    }
    return normalized;
  }

  function varyMatches(entry, reqHeaders) {
    return entry.varyNames.every((name) => (reqHeaders[name] || "") === (entry.varyValues[name] || ""));
  }

  async function request(method, pathAndQuery, extraHeaders = {}, body = null) {
    const upperMethod = method.toUpperCase();
    const targetUrl = new URL(pathAndQuery, baseUrl).toString();
    const reqHeaders = buildRequestHeaders(extraHeaders);

    if (upperMethod === "GET") {
      const entry = entries.get(targetUrl);
      if (entry && Date.now() < entry.expiresAt && varyMatches(entry, reqHeaders)) {
        return {
          fromCache: true,
          status: entry.status,
          body: Buffer.from(entry.body),
          headers: { ...entry.headers },
        };
      }
    }

    networkHits++;
    const payload = body === null ? null : Buffer.from(body);
    if (payload && !("content-length" in reqHeaders)) {
      reqHeaders["content-length"] = String(payload.length);
    }
    const resp = await rawHttpRequest(targetUrl, upperMethod, reqHeaders, payload);
    applySetCookies(resp.headers["set-cookie"]);

    if (upperMethod === "GET" && resp.status === 200) {
      const cc = parseCacheControl(resp.headers["cache-control"]);
      const maxAgeRaw = cc.get("max-age");
      const maxAgeSec = typeof maxAgeRaw === "string" ? Number.parseInt(maxAgeRaw, 10) : 0;
      const cacheable = maxAgeSec > 0 && !cc.has("no-store") && !cc.has("no-cache");

      const varyRaw = resp.headers.vary ? String(resp.headers.vary) : "";
      const varyNames = varyRaw
        .split(",")
        .map((v) => v.trim().toLowerCase())
        .filter(Boolean);
      const hasWildcardVary = varyNames.includes("*");

      if (cacheable && !hasWildcardVary) {
        const varyValues = {};
        for (const name of varyNames) varyValues[name] = reqHeaders[name] || "";
        entries.set(targetUrl, {
          status: resp.status,
          headers: { ...resp.headers },
          body: Buffer.from(resp.body),
          varyNames,
          varyValues,
          expiresAt: Date.now() + maxAgeSec * 1000,
        });
      }
    }

    return {
      fromCache: false,
      status: resp.status,
      body: resp.body,
      headers: resp.headers,
    };
  }

  return {
    request,
    get: (pathAndQuery, headers) => request("GET", pathAndQuery, headers),
    post: (pathAndQuery, body = "{}", headers = { "Content-Type": "application/json" }) =>
      request("POST", pathAndQuery, headers, body),
    getCookie: (name) => cookieJar.get(name),
    get networkHits() {
      return networkHits;
    },
  };
}

function findChromeBinary() {
  const candidates = [
    process.env.CHROME_BIN,
    "google-chrome",
    "chromium",
    "chromium-browser",
  ].filter(Boolean);

  for (const bin of candidates) {
    const res = spawnSync(bin, ["--version"], { stdio: "ignore" });
    if (!res.error && res.status === 0) return bin;
  }
  return null;
}

async function launchChromeWithCache(chromeBin) {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "ralo-cache-logout-"));
  const child = spawn(
    chromeBin,
    [
      "--headless",
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--disable-gpu",
      "--disable-breakpad",
      "--no-first-run",
      "--disable-background-networking",
      "--disable-component-update",
      "--disable-sync",
      "--remote-debugging-address=127.0.0.1",
      "--remote-debugging-port=0",
      `--user-data-dir=${profile}`,
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe"] },
  );

  let ws;
  try {
    const endpoint = await new Promise((resolve, reject) => {
      const timeout = setTimeout(() => reject(new Error("Chrome did not start")), 15000);
      child.once("error", (err) => {
        clearTimeout(timeout);
        reject(err);
      });
      child.stderr.on("data", (data) => {
        const match = data.toString().match(/DevTools listening on (ws:\/\/[^\s]+)/);
        if (match) {
          clearTimeout(timeout);
          resolve(match[1]);
        }
      });
    });

    const host = new URL(endpoint).host;
    const page = await (await fetch(`http://${host}/json/new?about:blank`, { method: "PUT" })).json();
    ws = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      ws.addEventListener("open", resolve, { once: true });
      ws.addEventListener("error", reject, { once: true });
    });

    let sequence = 0;
    const pending = new Map();
    const responses = [];
    const requestsById = new Map();
    const cachedRequestIds = new Set();

    ws.addEventListener("message", ({ data }) => {
      const message = JSON.parse(data);
      if (message.method === "Network.requestWillBeSent") {
        requestsById.set(message.params.requestId, message.params.request.url);
      }
      if (message.method === "Network.requestServedFromCache") {
        cachedRequestIds.add(message.params.requestId);
      }
      if (message.method === "Network.responseReceived") {
        const { requestId, response } = message.params;
        responses.push({
          requestId,
          url: response.url || requestsById.get(requestId) || "",
          status: response.status,
          fromDiskCache: Boolean(response.fromDiskCache),
          fromMemoryCache: Boolean(cachedRequestIds.has(requestId)),
        });
      }
      if (message.id) {
        const entry = pending.get(message.id);
        if (entry) {
          pending.delete(message.id);
          clearTimeout(entry.timeout);
          if (message.error) entry.reject(new Error(message.error.message));
          else entry.resolve(message.result);
        }
      }
    });

    const cdp = (method, params = {}) => new Promise((resolve, reject) => {
      const id = ++sequence;
      const timeout = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`DevTools timeout: ${method}`));
      }, 20000);
      pending.set(id, { resolve, reject, timeout });
      ws.send(JSON.stringify({ id, method, params }));
    });

    const evaluate = async (expression) => {
      const result = await cdp("Runtime.evaluate", {
        expression,
        returnByValue: true,
        awaitPromise: true,
      });
      if (result.exceptionDetails) {
        throw new Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
      }
      return result.result.value;
    };

    const navigate = async (url) => {
      await cdp("Page.navigate", { url });
      const deadline = Date.now() + 12000;
      while (Date.now() < deadline) {
        const ready = await evaluate("document.readyState === 'complete'").catch(() => false);
        if (ready) return;
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      throw new Error(`Navigation timeout: ${url}`);
    };

    await cdp("Network.enable");
    await cdp("Page.enable");
    await cdp("Runtime.enable");
    await cdp("Network.setCacheDisabled", { cacheDisabled: false });

    return {
      cdp,
      evaluate,
      navigate,
      responses,
      close: async () => {
        try {
          await cdp("Browser.close");
        } catch {
          child.kill();
        }
        try {
          ws.close();
        } catch {}
        if (child.exitCode === null) {
          await new Promise((resolve) => {
            const timer = setTimeout(() => {
              child.kill();
              resolve();
            }, 3000);
            child.once("exit", () => {
              clearTimeout(timer);
              resolve();
            });
          });
        }
        await fs.promises.rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
      },
    };
  } catch (err) {
    try { ws?.close(); } catch {}
    child.kill();
    await fs.promises.rm(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    throw err;
  }
}

test("hợp đồng nguồn Rust: Vary: Cookie trên mọi nhánh trả ảnh của src/rest/file_inbox.rs", () => {
  const sourcePath = path.join(__dirname, "..", "src", "rest", "file_inbox.rs");
  const source = fs.readFileSync(sourcePath, "utf8");
  const varyInsert = /headers\.insert\(\s*header::VARY\s*,\s*HeaderValue::from_static\(\s*"Cookie"\s*\)\s*\)\s*;/;

  for (const signature of [
    "fn not_modified_response",
    "fn serve_bytes_with_range",
    "async fn serve_local_window",
    "pub(super) async fn view",
  ]) {
    const body = extractFnBody(source, signature);
    assert.ok(body, `Không tìm thấy ${signature} trong src/rest/file_inbox.rs`);
    assert.match(body, varyInsert, `${signature} thiếu Vary: Cookie`);
  }

  const localBody = extractFnBody(source, "async fn serve_local_window");
  assert.match(
    localBody,
    /headers\.insert\(\s*header::CACHE_CONTROL\s*,\s*HeaderValue::from_static\(\s*image_cache_control\s*\)\s*\)\s*;\s*headers\.insert\(\s*header::VARY\s*,\s*HeaderValue::from_static\(\s*"Cookie"\s*\)\s*\)\s*;/,
    "nhánh ảnh gốc cục bộ trong serve_local_window thiếu Vary: Cookie",
  );

  const viewBody = extractFnBody(source, "pub(super) async fn view");
  assert.match(
    viewBody,
    /let\s+mut\s+headers\s*=\s*bytes_headers\(\s*mime\s*,\s*"inline"\s*\)\s*;\s*headers\.insert\(\s*header::CACHE_CONTROL\s*,\s*HeaderValue::from_static\(\s*cache_control\s*\)\s*\)\s*;\s*headers\.insert\(\s*header::VARY\s*,\s*HeaderValue::from_static\(\s*"Cookie"\s*\)\s*\)\s*;/,
    "nhánh trả ảnh remote trong view thiếu Vary: Cookie",
  );
});

test("cache HTTP riêng tư chuẩn RFC 9111 qua HTTP thật: Vary: Cookie chặn ảnh sau logout và đối chứng khi thiếu Vary", async () => {
  // Kịch bản chính: withVary = true
  const secureServer = await startFixtureServer({ withVary: true });
  try {
    const cache = createPrivateHttpCache(secureServer.baseUrl);

    const loginRes = await cache.post("/api/app/login", JSON.stringify({ username: "u", password: "p" }));
    assert.equal(loginRes.status, 200);
    assert.ok(cache.getCookie("zalo_pc_app"), "login phải đặt cookie zalo_pc_app");

    const first = await cache.get(DEFAULT_PHOTO_PATH);
    assert.equal(first.fromCache, false);
    assert.equal(first.status, 200);
    assert.deepEqual(first.body, PNG_1X1);
    assert.equal(secureServer.state.serverHits, 1);

    const second = await cache.get(DEFAULT_PHOTO_PATH);
    assert.equal(second.fromCache, true);
    assert.equal(second.status, 200);
    assert.deepEqual(second.body, PNG_1X1);
    assert.equal(secureServer.state.serverHits, 1);

    const hitsBeforeLogout = cache.networkHits;
    const logoutRes = await cache.post("/api/app/logout");
    assert.equal(logoutRes.status, 200);
    assert.equal(cache.getCookie("zalo_pc_app"), undefined, "logout phải xóa cookie zalo_pc_app");

    const afterLogout = await cache.get(DEFAULT_PHOTO_PATH);
    assert.equal(afterLogout.fromCache, false);
    assert.equal(afterLogout.status, 401);
    assert.equal(secureServer.state.serverHits, 2);
    assert.equal(cache.networkHits, hitsBeforeLogout + 2);
    assert.equal(afterLogout.body.equals(PNG_1X1), false);
  } finally {
    await secureServer.close();
  }

  // Đối chứng: withVary = false (mô phỏng mã cũ thiếu Vary: Cookie)
  const leakyServer = await startFixtureServer({ withVary: false });
  try {
    const cache = createPrivateHttpCache(leakyServer.baseUrl);

    const loginRes = await cache.post("/api/app/login", JSON.stringify({ username: "u", password: "p" }));
    assert.equal(loginRes.status, 200);
    assert.ok(cache.getCookie("zalo_pc_app"));

    const first = await cache.get(DEFAULT_PHOTO_PATH);
    assert.equal(first.fromCache, false);
    assert.equal(first.status, 200);
    assert.deepEqual(first.body, PNG_1X1);
    assert.equal(leakyServer.state.serverHits, 1);

    const logoutRes = await cache.post("/api/app/logout");
    assert.equal(logoutRes.status, 200);
    assert.equal(cache.getCookie("zalo_pc_app"), undefined);

    const leaked = await cache.get(DEFAULT_PHOTO_PATH);
    assert.equal(leaked.fromCache, true);
    assert.equal(leaked.status, 200);
    assert.deepEqual(leaked.body, PNG_1X1);
    assert.equal(leakyServer.state.serverHits, 1);
  } finally {
    await leakyServer.close();
  }
});

test("trình duyệt Chrome thật bật cache qua CDP: tải lại dùng cache khi đăng nhập, sau logout nhận 401", async (t) => {
  const chromeBin = findChromeBinary();
  if (!chromeBin) {
    t.skip("Không có Chrome/Chromium trong môi trường để chạy test CDP bật cache");
    return;
  }

  const externalBaseUrl = process.env.RALO_BASE_URL ? process.env.RALO_BASE_URL.replace(/\/+$/, "") : "";
  const photoPath = process.env.RALO_PHOTO_PATH || DEFAULT_PHOTO_PATH;
  const fixture = externalBaseUrl ? null : await startFixtureServer({ withVary: true, etag: "\"t-cdp\"" });
  const baseUrl = externalBaseUrl || fixture.baseUrl;
  const startUrl = externalBaseUrl ? `${baseUrl}/login` : `${baseUrl}/`;
  const username = process.env.RALO_USERNAME || "fixture-user";
  const password = process.env.RALO_PASSWORD || "fixture-pass";
  const photoUrl = new URL(photoPath, baseUrl).toString();
  const photoPathAndSearch = new URL(photoUrl).pathname + new URL(photoUrl).search;

  const browser = await launchChromeWithCache(chromeBin);
  try {
    await browser.navigate(startUrl);

    // 1. Đăng nhập
    const loginStatus = await browser.evaluate(`(async () => {
      const r = await fetch("/api/app/login", {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(${JSON.stringify({ username, password })}),
      });
      return r.status;
    })()`);
    assert.equal(loginStatus, 200, "đăng nhập phải trả 200");

    // 2. Mở ảnh qua cả <img> và fetch(..., { cache: "default" })
    const loadImgExpr = `(url) => new Promise((resolve) => {
      const img = new Image();
      img.onload = () => resolve({ ok: true, naturalWidth: img.naturalWidth });
      img.onerror = () => resolve({ ok: false, naturalWidth: img.naturalWidth });
      img.src = url;
      document.body.appendChild(img);
    })`;

    const img1 = await browser.evaluate(`(${loadImgExpr})(${JSON.stringify(photoUrl)})`);
    assert.ok(img1.ok && img1.naturalWidth > 0, "<img> lần đầu phải hiển thị");

    const fetch1 = await browser.evaluate(`(async () => {
      const r = await fetch(${JSON.stringify(photoUrl)}, { cache: "default", credentials: "include" });
      await r.arrayBuffer();
      return r.status;
    })()`);
    assert.equal(fetch1, 200, "fetch lần đầu phải trả 200");

    const hitsAfterFirstLoad = fixture ? fixture.state.serverHits : 0;
    const responseMarkBeforeReload = browser.responses.length;

    // 3. Tải lại đúng URL khi vẫn đăng nhập
    const fetch2 = await browser.evaluate(`(async () => {
      const r = await fetch(${JSON.stringify(photoUrl)}, { cache: "default", credentials: "include" });
      await r.arrayBuffer();
      return r.status;
    })()`);
    assert.equal(fetch2, 200, "fetch lần hai khi đang đăng nhập phải trả 200");

    const reloadResponses = browser.responses
      .slice(responseMarkBeforeReload)
      .filter((entry) => entry.url.includes(photoPathAndSearch));

    if (fixture) {
      assert.equal(fixture.state.serverHits, hitsAfterFirstLoad, "tải lại khi đang đăng nhập không được tăng serverHits");
    }
    assert.ok(
      reloadResponses.some((entry) => entry.fromDiskCache || entry.fromMemoryCache),
      "tải lại khi đang đăng nhập phải lấy từ cache (fromDiskCache hoặc fromMemoryCache)",
    );

    // 4. Đăng xuất
    const logoutStatus = await browser.evaluate(`(async () => {
      const r = await fetch("/api/app/logout", {
        method: "POST",
        credentials: "include",
        headers: { "Content-Type": "application/json" },
        body: "{}",
      });
      return r.status;
    })()`);
    assert.equal(logoutStatus, 200, "đăng xuất phải trả 200");

    // Tải lại trang gốc trong cùng phiên Chrome (vẫn bật cache) để kiểm HTTP cache thật sự
    await browser.navigate(startUrl);
    const hitsBeforePostLogout = fixture ? fixture.state.serverHits : 0;

    // 5. Mở lại đúng URL sau logout trong cùng phiên Chrome vẫn bật cache
    const fetchAfterLogout = await browser.evaluate(`(async () => {
      const r = await fetch(${JSON.stringify(photoUrl)}, { cache: "default", credentials: "include" });
      await r.arrayBuffer();
      return r.status;
    })()`);
    assert.equal(fetchAfterLogout, 401, "fetch sau logout phải nhận 401 thay vì ảnh từ cache");

    const imgAfterLogout = await browser.evaluate(`(${loadImgExpr})(${JSON.stringify(photoUrl)})`);
    assert.equal(imgAfterLogout.naturalWidth, 0, "<img> sau logout không được hiển thị");

    if (fixture) {
      assert.ok(
        fixture.state.serverHits > hitsBeforePostLogout,
        "sau logout, yêu cầu phải đi tới server và làm tăng serverHits",
      );
    }
  } finally {
    await browser.close();
    if (fixture) await fixture.close();
  }
});
