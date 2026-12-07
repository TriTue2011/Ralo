// Kiểm thử tab Cloud của tôi (RALO-TRIEN-KHAI-1-15, P2-4a — chỉ đọc):
// 1. HTML (static/zalo/index.html): nút rail Cloud (data-tab="cloud") + pane #pane-cloud (#cloud-sub, #cloud-page).
// 2. app.js: "cloud" trong WIDE, setTab("cloud") gọi renderCloud(), renderCloud + helper xuất qua __ZALO_TEST_HOOK__.
// 3. app.js thật trong VM — renderCloud chỉ gọi đúng 3 svc chỉ đọc (get_usage_my_cloud, get_cloud_info,
//    get_cloud_settings) qua POST /api/svc/<action>, không gọi viewer key / upload / di trú / reset queue,
//    không gọi thẳng route PC cũ (/api/zcloud, /cloudmedia/, /zalocloud/).
// 4. app.js thật trong VM — hiển thị dung lượng đã dùng/tổng + cấu hình; lỗi một mục không che mục khác.
// 5. app.js thật trong VM — không hiển thị/ghi log viewer key hay khóa giải mã (kể cả khi dữ liệu trả về có chứa).
// 6. Helper: cloudUsageNumbers nhận diện cặp used/total; cloudFmtBytes định dạng tới TB;
//    cloudSafeEntries bỏ mọi khóa nhạy cảm ở mọi cấp.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const indexHtml = read("static/zalo/index.html");
const appJs = read("static/zalo/app.js");

const flush = () => new Promise((resolve) => setImmediate(resolve));

function createCloudAppVm(options = {}) {
  const byId = new Map();
  const railButtons = [];
  const confirmCalls = [];
  const fetchCalls = [];
  let confirmImpl = typeof options.confirm === "function"
    ? options.confirm
    : () => (options.confirm !== undefined ? Boolean(options.confirm) : true);

  function matchesCompound(el, comp) {
    if (!el || el.nodeType !== 1 || !comp) return false;
    let rest = comp;
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    while (rest.length > 0) {
      if (rest[0] === "#") {
        const m = rest.match(/^#([a-zA-Z0-9_-]+)/);
        if (!m || el.id !== m[1]) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === ".") {
        const m = rest.match(/^\.([a-zA-Z0-9_-]+)/);
        if (!m || !el.classList.contains(m[1])) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === "[") {
        const m = rest.match(/^\[([a-zA-Z0-9_-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/);
        if (!m) return false;
        const attr = m[1];
        const expected = m[2] !== undefined ? m[2] : (m[3] !== undefined ? m[3] : m[4]);
        if (expected !== undefined) {
          if (el.getAttribute(attr) !== expected) return false;
        } else if (!el.hasAttribute(attr)) {
          return false;
        }
        rest = rest.slice(m[0].length);
      } else {
        return false;
      }
    }
    return true;
  }

  function matchesSelector(el, sel) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    const groups = String(sel).split(",").map((s) => s.trim()).filter(Boolean);
    for (const grp of groups) {
      const parts = grp.split(/\s+/).filter(Boolean);
      if (!parts.length) continue;
      if (!matchesCompound(el, parts[parts.length - 1])) continue;
      let idx = parts.length - 2;
      let cur = el.parentElement;
      while (idx >= 0 && cur) {
        if (matchesCompound(cur, parts[idx])) idx--;
        cur = cur.parentElement;
      }
      if (idx < 0) return true;
    }
    return false;
  }

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "" },
      dataset: {},
      children,
      listeners,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      value: "",
      checked: false,
      disabled: false,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
        forEach(fn) { classes.forEach((c) => fn(c)); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      set innerHTML(v) { el._innerHTML = String(v); },
      get innerHTML() { return el._innerHTML || ""; },
      get textContent() {
        return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        children.push({ nodeType: 3, textContent: String(v) });
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "value") el.value = s;
        if (k === "checked") el.checked = true;
        if (k === "disabled") el.disabled = true;
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "checked") el.checked = false;
        if (k === "disabled") el.disabled = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({
          target: el,
          currentTarget: el,
          preventDefault() {},
          stopPropagation() {},
        }, e);
        for (const fn of listeners[ev.type] || []) fn.call(el, ev);
      },
      click() {
        el.dispatchEvent({ type: "click" });
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            for (const fc of c.children) {
              if (fc && fc.nodeType) { fc.parentElement = el; fc.parentNode = el; }
              children.push(fc);
            }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            children.push(c);
          } else {
            children.push({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          if (c.nodeType) { c.parentElement = el; c.parentNode = el; }
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith(next) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          next.parentNode = p;
          next.parentElement = p;
          p.children[idx] = next;
        }
      },
      after() {},
      remove() {},
      focus() {},
      blur() {},
      setSelectionRange() {},
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchesSelector(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (id) attrs.id = id;
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-cloud", "cloud-sub", "cloud-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const node = makeEl(id);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("svc-title").textContent = "Dịch vụ Ralo";

  const railSpecs = [
    { tab: "chats", icon: "chat" },
    { tab: "contacts", icon: "contact" },
    { tab: "calls", icon: "phone" },
    { tab: "watch", icon: "eye" },
    { tab: "services", icon: "grid", ariaLabel: "Dịch vụ", title: "Dịch vụ" },
    { tab: "cloud", icon: "cloud_folder", ariaLabel: "Cloud của tôi", title: "Cloud của tôi" },
    { id: "btn-cog", icon: "cog" },
  ];
  const initialIcons = [];
  for (const spec of railSpecs) {
    const btn = spec.id ? byId.get(spec.id) : makeEl("", "button");
    btn.tagName = "BUTTON";
    btn.className = "rail-btn";
    if (spec.tab) btn.setAttribute("data-tab", spec.tab);
    if (spec.ariaLabel) btn.setAttribute("aria-label", spec.ariaLabel);
    if (spec.title) btn.setAttribute("title", spec.title);
    const ico = makeEl("", "span");
    ico.className = "rail-ico";
    const ph = makeEl("", "span");
    ph.setAttribute("data-i", spec.icon);
    ico.append(ph);
    btn.append(ico);
    byId.get("rail").append(btn);
    if (spec.tab) railButtons.push(btn);
    initialIcons.push(ph);
  }

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");

  function docQueryAll(sel) {
    if (sel === "[data-i]") return initialIcons;
    if (sel === ".rail-btn[data-tab]") return railButtons;
    const seen = new Set();
    const out = [];
    const visit = (n) => {
      if (!n || n.nodeType !== 1 || seen.has(n)) return;
      seen.add(n);
      if (matchesSelector(n, sel)) out.push(n);
      for (const c of n.children || []) visit(c);
    };
    visit(bodyEl);
    for (const n of byId.values()) visit(n);
    return out;
  }

  let hooks = null;
  const ctx = {
    window: null,
    self: null,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    localStorage: { getItem: () => null, setItem() {} },
    confirm(msg) {
      confirmCalls.push(String(msg));
      return Boolean(confirmImpl(msg));
    },
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      let parsedBody = null;
      if (init && typeof init.body === "string") {
        try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
      }
      fetchCalls.push({
        url: urlStr,
        method: (init && init.method) || "GET",
        body: parsedBody,
      });
      if (urlStr.includes("/api/svc/") && typeof options.svcHandler === "function") {
        const body = options.svcHandler(urlStr, init, parsedBody);
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => body,
          text: async () => JSON.stringify(body),
        };
      }
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ ok: true }),
        text: async () => '{"ok":true}',
      };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: class {},
    CSS: { escape: (x) => String(x) },
    URL,
    setTimeout,
    clearTimeout,
    setInterval: () => 1,
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: {
      documentElement: rootEl,
      body: bodyEl,
      activeElement: { tagName: "BODY" },
      title: "Ralo",
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      createDocumentFragment: () => makeEl("", "#fragment"),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return chatHead;
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        if (sel === "#pane-services .head-name") return byId.get("svc-title");
        if (sel === '.rail-btn[data-tab="services"]') {
          return railButtons.find((b) => b.dataset.tab === "services") || null;
        }
        return docQueryAll(sel)[0] || null;
      },
      querySelectorAll: docQueryAll,
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    console,
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });
  return {
    hooks,
    byId,
    ctx,
    confirmCalls,
    fetchCalls,
    setConfirm(fnOrBool) {
      confirmImpl = typeof fnOrBool === "function" ? fnOrBool : () => Boolean(fnOrBool);
    },
    svcRailBtn: railButtons.find((b) => b.dataset.tab === "services"),
    cloudRailBtn: railButtons.find((b) => b.dataset.tab === "cloud"),
  };
}

// ---- tiện ích cho test ----
function svcHandlerFor(responses) {
  return (urlStr, init, parsedBody) => {
    const m = String(urlStr).match(/\/api\/svc\/([^?]+)/);
    const action = m ? m[1] : "";
    if (Object.prototype.hasOwnProperty.call(responses, action)) return responses[action];
    return { ok: true, data: {} };
  };
}

function findButtonByText(root, text) {
  const out = [];
  const walk = (n) => {
    if (!n || !n.children) return;
    for (const c of n.children) {
      if (!c) continue;
      if (c.tagName === "BUTTON" && String(c.textContent || "").includes(text)) out.push(c);
      walk(c);
    }
  };
  walk(root);
  return out[0] || null;
}

const USAGE_OK = { ok: true, data: { used: 1073741824, total: 5368709120 } };
const INFO_OK = { ok: true, data: { goi: "Cloud Miễn phí", han_muc: "5 GB" } };
const SETTINGS_OK = { ok: true, data: { gioi_han_tep: "100 MB", dong_bo_anh: "bật" } };

test("1. HTML: Cloud KHÔNG còn nút rail (đã đưa vào Cài đặt), vẫn còn pane #pane-cloud", () => {
  assert.equal(/data-tab="cloud"/.test(indexHtml), false, "Cloud không còn nút rail");
  assert.match(indexHtml, /<div class="pane" id="pane-cloud">/);
  assert.match(indexHtml, /<div class="head-name">Cloud của tôi<\/div>/);
  assert.match(indexHtml, /id="cloud-sub"/);
  assert.match(indexHtml, /id="cloud-page"/);
  assert.match(appJs, /onclick: \(\) => setTab\("cloud"\)/);   // vào Cloud từ menu Cài đặt
});

test("2. app.js: 'cloud' trong WIDE, setTab('cloud') gọi renderCloud(), hook xuất renderCloud + helper", async () => {
  assert.match(appJs, /const WIDE = new Set\(\[[^\]]*"cloud"[^\]]*\]\)/);
  assert.match(appJs, /if \(tab === "cloud"\) renderCloud\(\);/);
  const { hooks } = createCloudAppVm({ svcHandler: svcHandlerFor({}) });
  await flush();
  await flush();
  assert.equal(typeof hooks.renderCloud, "function", "renderCloud phải được xuất qua __ZALO_TEST_HOOK__");
  assert.equal(typeof hooks.cloudUsageNumbers, "function");
  assert.equal(typeof hooks.cloudFmtBytes, "function");
  assert.equal(typeof hooks.cloudSafeEntries, "function");
});

test("3. VM: renderCloud chỉ gọi đúng 3 svc chỉ đọc qua POST /api/svc/<action>, không gọi khóa/upload/di trú/reset, không gọi thẳng route PC", async () => {
  const { hooks, fetchCalls } = createCloudAppVm({
    svcHandler: svcHandlerFor({
      get_usage_my_cloud: USAGE_OK,
      get_cloud_info: INFO_OK,
      get_cloud_settings: SETTINGS_OK,
    }),
  });
  await flush();
  await flush();
  const before = fetchCalls.length;
  await hooks.renderCloud();
  await flush();
  await flush();
  const calls = fetchCalls.slice(before);
  const svcCalls = calls.filter((c) => c.url.includes("/api/svc/"));
  assert.deepEqual(
    svcCalls.map((c) => c.url.replace(/^.*\/api\/svc\//, "").replace(/\?.*$/, "")).sort(),
    ["get_cloud_info", "get_cloud_settings", "get_usage_my_cloud"],
  );
  for (const c of svcCalls) {
    assert.equal(c.method, "POST", c.url + " phải POST qua backend Ralo");
    assert.deepEqual(c.body, {}, c.url + " chỉ gửi body rỗng");
  }
  const forbidden = ["viewer_key", "upload_url", "migrate", "reset_cloud_queue", "verify_cloud_media", "download_urls", "submit_"];
  for (const c of calls) assert.equal(forbidden.some((f) => c.url.includes(f)), false, "không được gọi " + c.url);
  for (const c of calls) {
    assert.equal(/\/api\/zcloud|\/cloudmedia\/|\/zalocloud\//.test(c.url), false, "không được gọi thẳng route PC: " + c.url);
  }
});

test("4. VM: hiển thị dung lượng đã dùng/tổng + cấu hình Cloud", async () => {
  const { hooks, byId } = createCloudAppVm({
    svcHandler: svcHandlerFor({
      get_usage_my_cloud: USAGE_OK,
      get_cloud_info: INFO_OK,
      get_cloud_settings: SETTINGS_OK,
    }),
  });
  await flush();
  await flush();
  await hooks.renderCloud();
  await flush();
  await flush();
  const text = byId.get("cloud-page").textContent;
  assert.match(text, /1\.0 GB/, "hiện đã dùng 1.0 GB");
  assert.match(text, /5\.0 GB/, "hiện tổng 5.0 GB");
  assert.match(text, /20%/, "hiện tỉ lệ 20%");
  assert.match(text, /Cloud Miễn phí/);
  assert.match(text, /100 MB/);
  assert.match(text, /bật/);
});

test("5. VM: không hiển thị/ghi log viewer key hay khóa giải mã dù dữ liệu trả về có chứa", async () => {
  const { hooks, byId, fetchCalls } = createCloudAppVm({
    svcHandler: svcHandlerFor({
      get_usage_my_cloud: { ok: true, data: { used: 100, total: 200, viewer_key: "vk-bi-mat-123", enk: "enk-bi-mat-456" } },
      get_cloud_info: { ok: true, data: { goi: "Gói Pro", viewer_key: "vk-khac-789" } },
      get_cloud_settings: SETTINGS_OK,
    }),
  });
  await flush();
  await flush();
  await hooks.renderCloud();
  await flush();
  await flush();
  const text = byId.get("cloud-page").textContent;
  assert.equal(text.includes("vk-bi-mat-123"), false, "không hiển thị viewer_key");
  assert.equal(text.includes("enk-bi-mat-456"), false, "không hiển thị khóa giải mã enk");
  assert.equal(text.includes("vk-khac-789"), false, "không hiển thị viewer_key ở mục info");
  assert.equal(JSON.stringify(fetchCalls).includes("vk-bi-mat-123"), false, "không log khóa ra ngoài");
});

test("6. VM: lỗi một mục không che mục khác", async () => {
  const { hooks, byId } = createCloudAppVm({
    svcHandler: svcHandlerFor({
      get_usage_my_cloud: { ok: false, error: "loi_ket_noi_zalo" },
      get_cloud_info: INFO_OK,
      get_cloud_settings: SETTINGS_OK,
    }),
  });
  await flush();
  await flush();
  await hooks.renderCloud();
  await flush();
  await flush();
  const text = byId.get("cloud-page").textContent;
  assert.match(text, /Không đọc được/, "mục dung lượng báo lỗi rõ");
  assert.match(text, /Cloud Miễn phí/, "mục info vẫn hiện");
  assert.match(text, /100 MB/, "mục settings vẫn hiện");
});

test("7. VM: nút Tải lại gọi lại đúng 3 svc", async () => {
  const { hooks, byId, fetchCalls } = createCloudAppVm({
    svcHandler: svcHandlerFor({
      get_usage_my_cloud: USAGE_OK,
      get_cloud_info: INFO_OK,
      get_cloud_settings: SETTINGS_OK,
    }),
  });
  await flush();
  await flush();
  await hooks.renderCloud();
  await flush();
  await flush();
  const before = fetchCalls.filter((c) => c.url.includes("/api/svc/")).length;
  const btn = findButtonByText(byId.get("cloud-page"), "Tải lại");
  assert.ok(btn, "có nút Tải lại");
  btn.click();
  await flush();
  await flush();
  await flush();
  const after = fetchCalls.filter((c) => c.url.includes("/api/svc/")).length;
  assert.equal(after - before, 3, "Tải lại gọi lại đúng 3 svc");
});

test("8. Helper: cloudUsageNumbers nhận diện cặp used/total, cloudFmtBytes tới TB, cloudSafeEntries bỏ khóa nhạy cảm", async () => {
  const { hooks } = createCloudAppVm({ svcHandler: svcHandlerFor({}) });
  await flush();
  await flush();
  // Lưu ý: object trả về từ trong vm có prototype khác realm ngoài, nên so từng trường thay vì deepEqual.
  const u1 = hooks.cloudUsageNumbers({ used: 10, total: 100 });
  assert.equal(u1.used, 10);
  assert.equal(u1.total, 100);
  const u2 = hooks.cloudUsageNumbers({ data: { usedBytes: 5, totalBytes: 50 } });
  assert.equal(u2.used, 5);
  assert.equal(u2.total, 50);
  const u3 = hooks.cloudUsageNumbers({ data: { used_size: 7, total_size: 70 } });
  assert.equal(u3.used, 7);
  assert.equal(u3.total, 70);
  assert.equal(hooks.cloudUsageNumbers({ foo: 1 }), null);
  assert.equal(hooks.cloudUsageNumbers({ used: 10 }), null);
  assert.equal(hooks.cloudFmtBytes(0), "0 B");
  assert.equal(hooks.cloudFmtBytes(1536), "1.5 KB");
  assert.equal(hooks.cloudFmtBytes(1073741824), "1.0 GB");
  assert.equal(hooks.cloudFmtBytes(1099511627776), "1.0 TB");
  const entries = hooks.cloudSafeEntries({ a: 1, viewer_key: "x", enk: "y", token: "z", nested: { token: "w", b: 2 } });
  const flat = JSON.stringify(entries);
  assert.equal(flat.includes("viewer_key"), false);
  assert.equal(flat.includes("enk"), false);
  assert.equal(flat.includes("token"), false);
  assert.match(flat, /"a"/);
  assert.match(flat, /nested\.b/);
});
