// Kiểm thử mục Kho media Cloud trong tab Cloud (RALO-TRIEN-KHAI-1-16, P2-4a — chỉ đọc):
// 1. app.js: renderCloud vẽ thêm thẻ "Kho media Cloud" với 3 form chỉ đọc: duyệt kho media hội thoại
//    (get_conversation_media), lấy link tải hàng loạt (get_cloud_download_urls), kiểm tra media
//    (verify_cloud_media) — đều qua POST /api/svc/<action> (backend Ralo, GET theo P1-11).
// 2. app.js thật trong VM — mỗi form chỉ gọi đúng 1 svc của nó, không gọi viewer key / upload / di trú /
//    reset queue, không gọi thẳng route PC cũ (/api/zcloud, /cloudmedia/, /zalocloud/).
// 3. app.js thật trong VM — hiển thị danh sách/metadata media đã phân loại theo loại, link tải hàng loạt,
//    kết quả kiểm tra; không hiển thị/ghi log viewer key hay khóa giải mã.
// 4. Helper: cloudMediaList trích mảng mục từ nhiều dạng trả về; cloudParseNoiseIds nhận CSV hoặc JSON array;
//    cloudMediaUrls trích danh sách link tải.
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

const MEDIA_OK = {
  ok: true,
  data: {
    items: [
      { noiseId: "n1", fileName: "anh-1.jpg", media_type: "media", size: 204800 },
      { noiseId: "n2", fileName: "tai-lieu.pdf", media_type: "file", size: 1048576 },
      { noiseId: "n3", fileName: "lien-ket", media_type: "link", url: "https://example.com/x" },
    ],
    hasMore: false,
  },
};
const DL_OK = {
  ok: true,
  data: {
    urls: [
      { noiseId: "n1", url: "https://dl.example.com/n1" },
      { noiseId: "n2", url: "https://dl.example.com/n2" },
    ],
  },
};
const VERIFY_OK = {
  ok: true,
  data: {
    items: [
      { noiseId: "n1", status: "ok" },
      { noiseId: "n2", status: "missing" },
    ],
  },
};

function mediaSvcHandler(responses) {
  return svcHandlerFor(Object.assign({
    get_usage_my_cloud: { ok: true, data: {} },
    get_cloud_info: { ok: true, data: {} },
    get_cloud_settings: { ok: true, data: {} },
  }, responses));
}

async function openCloudMediaTab(responses) {
  const vmEnv = createCloudAppVm({ svcHandler: mediaSvcHandler(responses) });
  await flush();
  await flush();
  await vmEnv.hooks.renderCloud();
  await flush();
  await flush();
  return vmEnv;
}

function setInput(vmEnv, id, value) {
  const el = vmEnv.byId.get(id);
  assert.ok(el, "có ô nhập #" + id);
  el.value = value;
}

test("1. app.js: renderCloud vẽ thẻ Kho media Cloud với đủ 3 form (duyệt / link tải / kiểm tra)", async () => {
  assert.match(appJs, /CLOUD_MEDIA_SVC/);
  assert.match(appJs, /get_conversation_media/);
  assert.match(appJs, /get_cloud_download_urls/);
  assert.match(appJs, /verify_cloud_media/);
  const { hooks, byId } = await openCloudMediaTab({});
  assert.equal(typeof hooks.renderCloudMediaSearch, "function");
  assert.equal(typeof hooks.renderCloudDownloads, "function");
  assert.equal(typeof hooks.renderCloudVerify, "function");
  assert.equal(typeof hooks.cloudMediaList, "function");
  assert.equal(typeof hooks.cloudParseNoiseIds, "function");
  assert.equal(typeof hooks.cloudMediaUrls, "function");
  const text = byId.get("cloud-page").textContent;
  assert.match(text, /Kho media Cloud/);
  assert.match(text, /Duyệt kho media/);
  assert.match(text, /Lấy link tải/);
  assert.match(text, /Kiểm tra media/);
  for (const id of ["cloud-media-thread", "cloud-media-group", "cloud-media-type", "cloud-media-limit", "cloud-media-noise", "cloud-media-options"]) {
    assert.ok(byId.get(id), "có ô nhập #" + id);
  }
});

test("2. VM: Tìm media chỉ gọi get_conversation_media qua POST /api/svc, đúng body, không gọi route PC hay svc nhạy cảm", async () => {
  const { hooks, byId, fetchCalls } = await openCloudMediaTab({ get_conversation_media: MEDIA_OK });
  setInput({ byId }, "cloud-media-thread", "t1");
  setInput({ byId }, "cloud-media-type", "file");
  setInput({ byId }, "cloud-media-limit", "20");
  const before = fetchCalls.length;
  const btn = findButtonByText(byId.get("cloud-page"), "Tìm media");
  assert.ok(btn, "có nút Tìm media");
  btn.click();
  await flush();
  await flush();
  const calls = fetchCalls.slice(before).filter((c) => c.url.includes("/api/svc/"));
  assert.equal(calls.length, 1, "chỉ gọi 1 svc");
  assert.equal(calls[0].url.replace(/^.*\/api\/svc\//, "").replace(/\?.*$/, ""), "get_conversation_media");
  assert.equal(calls[0].method, "POST");
  assert.deepEqual(calls[0].body, { threadId: "t1", mediaType: "file", limit: 20 });
  for (const c of fetchCalls.slice(before)) {
    assert.equal(/\/api\/zcloud|\/cloudmedia\/|\/zalocloud\//.test(c.url), false, "không gọi thẳng route PC: " + c.url);
    assert.equal(/viewer_key|upload_url|migrate|reset_cloud_queue/.test(c.url), false, "không gọi svc nhạy cảm: " + c.url);
  }
});

test("3. VM: kết quả duyệt hiện danh sách media đã phân loại theo loại + dung lượng", async () => {
  const { hooks, byId } = await openCloudMediaTab({ get_conversation_media: MEDIA_OK });
  setInput({ byId }, "cloud-media-type", "media");
  findButtonByText(byId.get("cloud-page"), "Tìm media").click();
  await flush();
  await flush();
  const text = byId.get("cloud-media-result").textContent;
  assert.match(text, /3 mục/);
  assert.match(text, /anh-1\.jpg/);
  assert.match(text, /tai-lieu\.pdf/);
  assert.match(text, /lien-ket/);
  assert.match(text, /200\.0 KB/);
  assert.match(text, /1\.0 MB/);
  assert.match(text, /media: 1/);
  assert.match(text, /file: 1/);
  assert.match(text, /link: 1/);
});

test("4. VM: không hiển thị/ghi log viewer key hay khóa giải mã trong mục media", async () => {
  const { hooks, byId, fetchCalls } = await openCloudMediaTab({
    get_conversation_media: {
      ok: true,
      data: { items: [{ noiseId: "n9", fileName: "bi-mat.jpg", viewer_key: "vk-bi-mat-999", enk: "enk-bi-mat-888" }] },
    },
  });
  findButtonByText(byId.get("cloud-page"), "Tìm media").click();
  await flush();
  await flush();
  const text = byId.get("cloud-media-result").textContent;
  assert.match(text, /bi-mat\.jpg/);
  assert.equal(text.includes("vk-bi-mat-999"), false, "không hiển thị viewer_key");
  assert.equal(text.includes("enk-bi-mat-888"), false, "không hiển thị enk");
  assert.equal(JSON.stringify(fetchCalls).includes("vk-bi-mat-999"), false, "không log khóa ra ngoài");
});

test("5. VM: Lấy link tải gửi listNoiseIds dạng mảng, hiện link; ô trống thì không gọi svc", async () => {
  const { hooks, byId, fetchCalls } = await openCloudMediaTab({ get_cloud_download_urls: DL_OK });
  setInput({ byId }, "cloud-media-noise", "n1, n2");
  const before = fetchCalls.length;
  findButtonByText(byId.get("cloud-page"), "Lấy link tải").click();
  await flush();
  await flush();
  const calls = fetchCalls.slice(before).filter((c) => c.url.includes("/api/svc/"));
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url.replace(/^.*\/api\/svc\//, "").replace(/\?.*$/, ""), "get_cloud_download_urls");
  assert.equal(calls[0].method, "POST");
  assert.deepEqual(calls[0].body, { listNoiseIds: ["n1", "n2"] });
  const text = byId.get("cloud-dl-result").textContent;
  assert.match(text, /2 link/);
  assert.match(text, /dl\.example\.com\/n1/);
  assert.match(text, /dl\.example\.com\/n2/);
  // Ô trống: báo rõ, không gọi thêm svc.
  setInput({ byId }, "cloud-media-noise", "   ");
  const before2 = fetchCalls.filter((c) => c.url.includes("/api/svc/")).length;
  findButtonByText(byId.get("cloud-page"), "Lấy link tải").click();
  await flush();
  await flush();
  const after2 = fetchCalls.filter((c) => c.url.includes("/api/svc/")).length;
  assert.equal(after2, before2, "ô trống không gọi svc");
  assert.match(byId.get("cloud-dl-result").textContent, /Nhập ít nhất một noiseId/);
});

test("6. VM: Kiểm tra media gửi options, hiện kết quả; JSON sai thì báo rõ, không gọi svc", async () => {
  const { hooks, byId, fetchCalls } = await openCloudMediaTab({ verify_cloud_media: VERIFY_OK });
  setInput({ byId }, "cloud-media-options", JSON.stringify({ lastNoiseId: "n0", loadType: 1 }));
  const before = fetchCalls.length;
  findButtonByText(byId.get("cloud-page"), "Kiểm tra").click();
  await flush();
  await flush();
  const calls = fetchCalls.slice(before).filter((c) => c.url.includes("/api/svc/"));
  assert.equal(calls.length, 1);
  assert.equal(calls[0].url.replace(/^.*\/api\/svc\//, "").replace(/\?.*$/, ""), "verify_cloud_media");
  assert.equal(calls[0].method, "POST");
  assert.deepEqual(calls[0].body, { options: { lastNoiseId: "n0", loadType: 1 } });
  const text = byId.get("cloud-verify-result").textContent;
  assert.match(text, /2 mục/);
  assert.match(text, /missing/);
  // JSON sai: báo rõ, không gọi thêm svc.
  setInput({ byId }, "cloud-media-options", "{khong-phai-json");
  const before2 = fetchCalls.filter((c) => c.url.includes("/api/svc/")).length;
  findButtonByText(byId.get("cloud-page"), "Kiểm tra").click();
  await flush();
  await flush();
  const after2 = fetchCalls.filter((c) => c.url.includes("/api/svc/")).length;
  assert.equal(after2, before2, "JSON sai không gọi svc");
  assert.match(byId.get("cloud-verify-result").textContent, /options phải là JSON/);
});

test("7. VM: lỗi một form không che form khác; lỗi duyệt media báo rõ trong đúng ô kết quả", async () => {
  const { hooks, byId } = await openCloudMediaTab({
    get_conversation_media: { ok: false, error: "loi_ket_noi_zalo" },
    get_cloud_download_urls: DL_OK,
    verify_cloud_media: VERIFY_OK,
  });
  findButtonByText(byId.get("cloud-page"), "Tìm media").click();
  await flush();
  await flush();
  assert.match(byId.get("cloud-media-result").textContent, /Không đọc được/);
  setInput({ byId }, "cloud-media-noise", "n1");
  findButtonByText(byId.get("cloud-page"), "Lấy link tải").click();
  await flush();
  await flush();
  assert.match(byId.get("cloud-dl-result").textContent, /dl\.example\.com\/n1/);
  setInput({ byId }, "cloud-media-options", "{}");
  findButtonByText(byId.get("cloud-page"), "Kiểm tra").click();
  await flush();
  await flush();
  assert.match(byId.get("cloud-verify-result").textContent, /2 mục/);
});

test("8. Helper: cloudMediaList trích mảng mục nhiều dạng; cloudParseNoiseIds nhận CSV/JSON; cloudMediaUrls trích link", async () => {
  const { hooks } = createCloudAppVm({ svcHandler: svcHandlerFor({}) });
  await flush();
  await flush();
  // Lưu ý: object trả về từ trong vm có prototype khác realm ngoài, nên so từng trường thay vì deepEqual.
  assert.equal(hooks.cloudMediaList({ data: { items: [{ a: 1 }] } }).length, 1);
  assert.equal(hooks.cloudMediaList({ items: [{ a: 1 }, { a: 2 }] }).length, 2);
  assert.equal(hooks.cloudMediaList({ data: [{ a: 1 }] }).length, 1);
  assert.equal(hooks.cloudMediaList({ data: { list: [{ a: 1 }] } }).length, 1);
  assert.equal(hooks.cloudMediaList({ data: {} }).length, 0);
  assert.equal(hooks.cloudMediaList(null).length, 0);
  // Lưu ý: mảng trả về từ trong vm có prototype khác realm ngoài nên deepEqual (strict)
  // sẽ fail dù giá trị giống hệt — so sánh qua JSON để về cùng realm ngoài.
  const plain = (v) => JSON.parse(JSON.stringify(v));
  assert.deepEqual(plain(hooks.cloudParseNoiseIds("n1, n2 ,n3")), ["n1", "n2", "n3"]);
  assert.deepEqual(plain(hooks.cloudParseNoiseIds('["a", "b"]')), ["a", "b"]);
  assert.deepEqual(plain(hooks.cloudParseNoiseIds("")), []);
  assert.deepEqual(plain(hooks.cloudParseNoiseIds("  ,  ")), []);
  assert.deepEqual(plain(hooks.cloudParseNoiseIds("n1")), ["n1"]);
  const urls = hooks.cloudMediaUrls({ data: { urls: [{ noiseId: "n1", url: "https://x/n1" }, { noiseId: "n2", url: "https://x/n2" }] } });
  assert.equal(urls.length, 2);
  assert.equal(urls[0].noiseId, "n1");
  assert.equal(urls[0].url, "https://x/n1");
  const urls2 = hooks.cloudMediaUrls({ data: ["https://y/a", "https://y/b"] });
  assert.equal(urls2.length, 2);
  assert.equal(urls2[1].url, "https://y/b");
  assert.equal(hooks.cloudMediaUrls({ data: {} }).length, 0);
});
