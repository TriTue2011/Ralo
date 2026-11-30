"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  function attachChild(parent, child) {
    if (!child) return;
    if (child.nodeType === 11) {
      for (const gc of child.children) attachChild(parent, gc);
      child.children = [];
      return;
    }
    if (child.nodeType === 1) {
      if (child.parentNode && child.parentNode !== parent && child.parentNode.children) {
        child.parentNode.children = child.parentNode.children.filter((x) => x !== child);
      }
      child.parentNode = parent;
      child.parentElement = parent;
    }
    parent.children.push(child);
  }

  function makeEl(id, tag = "div") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let text = "";
    let focusCount = 0;
    let scrolledIntoView = 0;

    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children,
      listeners,
      parentElement: null,
      parentNode: null,
      value: "",
      checked: false,
      disabled: false,
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
        },
        contains(x) { return classes.has(x); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") el.id = s;
        if (k === "class") el.className = s;
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const evt = {
          type: e.type,
          target: e.target || el,
          currentTarget: el,
          preventDefault() { evt.defaultPrevented = true; },
          defaultPrevented: false,
          ...e,
        };
        let cur = el;
        while (cur) {
          for (const fn of (cur.listeners && cur.listeners[evt.type]) || []) {
            fn.call(cur, evt);
          }
          cur = evt.bubbles === false ? null : cur.parentNode;
        }
        return evt;
      },
      click(extra = {}) {
        return el.dispatchEvent({ type: "click", target: el, ...extra });
      },
      appendChild(c) { attachChild(el, c); return c; },
      insertBefore(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (let i = c.children.length - 1; i >= 0; i--) el.insertBefore(c.children[i]);
          c.children = [];
          return c;
        }
        if (c.nodeType === 1) { c.parentNode = el; c.parentElement = el; }
        children.unshift(c);
        return c;
      },
      get firstChild() { return children[0] || null; },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType) attachChild(el, c);
          else children.push({ nodeType: 3, textContent: String(c) });
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          const node = c.nodeType ? c : { nodeType: 3, textContent: String(c) };
          if (node.nodeType === 1) { node.parentNode = el; node.parentElement = el; }
          children.unshift(node);
        }
      },
      replaceChildren(...cs) { children.length = 0; text = ""; el.append(...cs); },
      after() {},
      replaceWith() {},
      remove() {
        if (el.parentNode && el.parentNode.children) {
          el.parentNode.children = el.parentNode.children.filter((x) => x !== el);
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      focus() { focusCount += 1; },
      get _focusCount() { return focusCount; },
      blur() {},
      scrollIntoView() { scrolledIntoView += 1; },
      get _scrolledIntoView() { return scrolledIntoView; },
      closest(sel) {
        if (sel === ".msg" || sel === "div") return el;
        return null;
      },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return children.some((c) => c && c.nodeType === 1 && c.contains && c.contains(target));
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const parts = String(sel || "").trim().split(/\s+/).filter(Boolean);
        if (!parts.length) return [];
        function matchSimple(node, simple) {
          const attrMatch = /^\[([a-zA-Z0-9_-]+)="([^"]*)"\]$/.exec(simple);
          if (attrMatch) return node.getAttribute(attrMatch[1]) === attrMatch[2];
          if (simple.startsWith("#")) return node.id === simple.slice(1);
          const segs = simple.split(".");
          const tagFilter = segs[0] ? segs[0].toUpperCase() : "";
          const clsFilter = segs.slice(1).filter(Boolean);
          return (!tagFilter || node.tagName === tagFilter) && clsFilter.every((cls) => node.classList && node.classList.contains(cls));
        }
        function collect(rootNode, simple) {
          const out = [];
          function walk(node) {
            for (const c of node.children || []) {
              if (!c || c.nodeType !== 1) continue;
              if (matchSimple(c, simple)) out.push(c);
              walk(c);
            }
          }
          walk(rootNode);
          return out;
        }
        let current = [el];
        for (const p of parts) {
          const next = [];
          for (const node of current) {
            for (const m of collect(node, p)) {
              if (!next.includes(m)) next.push(m);
            }
          }
          current = next;
        }
        return current;
      },
      get textContent() { return text || children.map((c) => c.textContent || "").join(""); },
      set textContent(v) { text = String(v ?? ""); children.length = 0; },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
      _attrs: attrs,
    };

    for (const k of ["src", "href", "poster", "preload", "alt", "loading", "download", "target", "rel", "type", "name"]) {
      Object.defineProperty(el, k, {
        get() { return attrs[k]; },
        set(v) { attrs[k] = String(v); },
        enumerable: true,
        configurable: true,
      });
    }
    return el;
  }

  const body = makeEl("body", "body");
  const getEl = (id) => {
    const key = String(id);
    if (!elements.has(key)) {
      const el = makeEl(key);
      const p1 = makeEl("", "div");
      const p2 = makeEl("", "div");
      p1.parentNode = p2;
      p1.parentElement = p2;
      el.parentNode = p1;
      el.parentElement = p1;
      elements.set(key, el);
    }
    return elements.get(key);
  };

  function findByIdIn(node, id) {
    for (const c of node.children || []) {
      if (c && c.nodeType === 1) {
        if (c.id === id) return c;
        const found = findByIdIn(c, id);
        if (found) return found;
      }
    }
    return null;
  }

  const document = {
    getElementById(id) {
      const key = String(id);
      if (key === "lightbox") return findByIdIn(body, "lightbox");
      return getEl(key);
    },
    querySelector(sel) {
      if (sel.startsWith("[")) return getEl("msgs").querySelector(sel) || body.querySelector(sel);
      if (sel.startsWith("#")) return document.getElementById(sel.slice(1));
      return getEl(sel.replace(/^[#.]/, ""));
    },
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener(type, fn, opts) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push({ fn, once: Boolean(opts && opts.once) });
    },
    removeEventListener(type, fn) {
      if (!docListeners.has(type)) return;
      docListeners.set(type, docListeners.get(type).filter((entry) => entry.fn !== fn));
    },
    dispatchDocEvent(type, evt = {}) {
      const list = [...(docListeners.get(type) || [])];
      const eObj = { type, target: body, key: "", preventDefault() { eObj.defaultPrevented = true; }, defaultPrevented: false, ...evt };
      for (const entry of list) {
        if (entry.once) {
          docListeners.set(type, (docListeners.get(type) || []).filter((x) => x !== entry));
        }
        entry.fn(eObj);
      }
      return eObj;
    },
    body,
    activeElement: { tagName: "BODY" },
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl, docListeners };
}

function createSandbox() {
  const { document, getEl, docListeners } = createMockDom();
  let hookData = null;
  const openedUrls = [];

  const sandbox = {
    console,
    Math,
    Date,
    JSON,
    Object,
    Array,
    Map,
    Set,
    WeakMap,
    RegExp,
    Number,
    String,
    Boolean,
    Promise,
    Error,
    TypeError,
    parseInt,
    parseFloat,
    isNaN,
    isFinite,
    encodeURIComponent,
    decodeURIComponent,
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1400,
    innerHeight: 900,
    devicePixelRatio: 1,
    CSS: { escape: (s) => String(s) },
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    history: { replaceState() {} },
    document,
    window: null,
    Image: class {},
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async () => ({ ok: true, status: 200, json: async () => ({}), text: async () => "{}" }),
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open(u, t, f) { openedUrls.push({ u, t, f }); },
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(appSrc, sandbox);
  return { sandbox, hook: hookData, document, getEl, docListeners, openedUrls };
}

test("1. collectThreadMedia: tách đúng Ảnh, Video, Tệp (badge PDF/DOCX, href tải), Link (domain, khử trùng, lọc deleted/recalled, từ chối non-http(s))", () => {
  const { hook } = createSandbox();
  hook.S.uid = "u1";
  hook.S.cur = { id: "t1", type: "user", name: "Lan" };
  hook.S.files = {
    "f-pdf": { msg_id: "f-pdf", thread_id: "t1", thread_type: "user", status: "downloaded", file_name: "BaoCao.pdf", size_bytes: 2048 },
  };
  hook.S.deleted.add("p-del");
  hook.S.recalled.add("l-rec");

  const msgs = [
    hook.normMsg({ id: "p-1", kind: "photo", file_name: "mot.jpg", file_url: "https://cdn.zdn.vn/1.jpg", time: 100 }),
    hook.normMsg({ id: "p-del", kind: "photo", file_name: "xoa.jpg", file_url: "https://cdn.zdn.vn/del.jpg", time: 110 }),
    hook.normMsg({ id: "v-1", kind: "video", file_name: "clip.mp4", file_url: "https://cdn.zdn.vn/clip.mp4", thumb_url: "https://cdn.zdn.vn/clip.jpg", time: 120 }),
    hook.normMsg({ id: "f-pdf", kind: "file", file_name: "BaoCao.pdf", file_size: 2048, file_url: "https://cdn.zdn.vn/bc.pdf", time: 130 }),
    hook.normMsg({ id: "f-docx", kind: "file", file_name: "TaiLieu.docx", file_size: 4096, file_url: "https://cdn.zdn.vn/tl.docx", time: 140 }),
    hook.normMsg({ id: "l-1", kind: "text", text: "Mở https://www.example.com/a, và https://sub.domain.vn/b.", time: 150 }),
    hook.normMsg({ id: "l-dup", kind: "text", text: "Gửi lại https://www.example.com/a nha", time: 160 }),
    hook.normMsg({ id: "l-rec", kind: "text", text: "Thu hồi https://recalled.example.org/x", time: 170 }),
    hook.normMsg({ id: "l-bad", kind: "text", text: "Đừng bấm javascript:alert(1) hay ftp://files.example.com/a", time: 180 }),
    hook.normMsg({ id: "p-2", kind: "file", file_name: "hai.png", file_url: "https://cdn.zdn.vn/2.png", time: 190 }),
  ];

  const arch = hook.collectThreadMedia(msgs);
  assert.equal(arch.media.length, 3);
  assert.deepEqual(JSON.parse(JSON.stringify(arch.media.map((x) => [x.kind, x.id]))), [
    ["photo", "p-2"],
    ["video", "v-1"],
    ["photo", "p-1"],
  ]);

  assert.equal(arch.files.length, 2);
  assert.equal(arch.files[0].ext, "DOCX");
  assert.equal(arch.files[0].download, false);
  // /api/file/view chỉ phục vụ ảnh/video/âm thanh (máy chủ trả 415 cho .docx) ⇒ tệp chưa tải về dùng địa chỉ gốc như nút «Mở» (30/11).
  assert.equal(arch.files[0].href, "https://cdn.zdn.vn/tl.docx");

  assert.equal(arch.files[1].ext, "PDF");
  assert.equal(arch.files[1].download, true);
  assert.match(arch.files[1].href, /\/api\/file\/download\?.*msg_id=f-pdf/);

  assert.equal(arch.links.length, 2);
  assert.deepEqual(JSON.parse(JSON.stringify(arch.links.map((x) => [x.host, x.url]))), [
    ["example.com", "https://www.example.com/a"],
    ["sub.domain.vn", "https://sub.domain.vn/b"],
  ]);
});

test("2. Click ảnh trong albumBody / bubbleBody: mở #lightbox đúng vị trí; ctrlKey=true không preventDefault và không mở lightbox", () => {
  const { hook, document } = createSandbox();
  hook.S.uid = "u1";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm Test" };

  const GID = "777777";
  const m1 = hook.normMsg({
    id: "img-1", kind: "photo", file_name: "1.jpg", file_url: "https://cdn/1.jpg", time: 10,
    raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 0, total_item_in_group: 2 }) } },
  });
  const m2 = hook.normMsg({
    id: "img-2", kind: "photo", file_name: "2.jpg", file_url: "https://cdn/2.jpg", time: 20,
    raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 1, total_item_in_group: 2 }) } },
  });
  const m3 = hook.normMsg({
    id: "img-3", kind: "photo", file_name: "3.jpg", file_url: "https://cdn/3.jpg", thumb_url: "https://cdn/3t.jpg", time: 30,
  });
  hook.mergeMsgs([m1, m2, m3]);

  // Ctrl+click trên ảnh 2 trong albumBody -> không preventDefault, không mở lightbox
  const albumDom = hook.albumBody(m1);
  const albumLinks = albumDom.querySelectorAll("a");
  assert.equal(albumLinks.length, 2);
  const ctrlEvt = albumLinks[1].click({ ctrlKey: true });
  assert.equal(ctrlEvt.defaultPrevented, false);
  assert.equal(document.getElementById("lightbox"), null);

  // Click thường trên ảnh 2 trong albumBody -> preventDefault & mở lightbox ở vị trí 2 / 3
  const normEvt = albumLinks[1].click();
  assert.equal(normEvt.defaultPrevented, true);
  let lb = document.getElementById("lightbox");
  assert.ok(lb);
  assert.equal(lb.querySelector("span.lb-count").textContent, "2 / 3");
  hook.closeLightbox();
  assert.equal(document.getElementById("lightbox"), null);

  // Click ảnh lẻ trong bubbleBody -> mở lightbox ở vị trí 3 / 3
  const singleDom = hook.bubbleBody(m3);
  const singleLink = singleDom.tagName === "A" ? singleDom : singleDom.querySelector("a");
  assert.ok(singleLink);
  const singleEvt = singleLink.click();
  assert.equal(singleEvt.defaultPrevented, true);
  lb = document.getElementById("lightbox");
  assert.ok(lb);
  assert.equal(lb.querySelector("span.lb-count").textContent, "3 / 3");

  // openThread reset tab/all và đóng lightbox
  hook.S.infoMediaTab = "links";
  hook.S.infoMediaAll = true;
  hook.openThread({ id: "g2", type: "group", name: "Khác" });
  assert.equal(hook.S.infoMediaTab, "media");
  assert.equal(hook.S.infoMediaAll, false);
  assert.equal(document.getElementById("lightbox"), null);
});

test("3. openLightbox: điều hướng ›/‹, zoom + / - / 0, caption chống XSS qua textContent, fallback thumb, Escape đóng và gỡ listener", () => {
  const { hook, document, docListeners } = createSandbox();
  // Kích hoạt gesture đầu tiên (once listener âm thanh) trước khi đo số listener keydown nền
  document.dispatchDocEvent("keydown", { key: "Shift" });
  const baseKeyListeners = (docListeners.get("keydown") || []).length;

  const items = [
    { id: "a", src: "https://cdn/a.jpg", thumb: "https://cdn/a-thumb.jpg", name: "a.jpg", caption: "<script>alert(1)</script>", sender: "An", time: "10:00" },
    { id: "b", src: "https://cdn/b.jpg", thumb: "https://cdn/b-thumb.jpg", name: "b.jpg", caption: "", sender: "Bình", time: "10:05" },
  ];

  hook.openLightbox(items, 0);
  const lb = document.getElementById("lightbox");
  assert.ok(lb);
  assert.equal(lb.getAttribute("role"), "dialog");
  assert.equal(lb.getAttribute("aria-modal"), "true");
  assert.equal((docListeners.get("keydown") || []).length, baseKeyListeners + 1);

  // Caption XSS safety
  const cap = lb.querySelector("div.lb-cap");
  assert.equal(cap.hidden, false);
  assert.equal(cap.textContent, "<script>alert(1)</script>");
  assert.equal(cap.querySelectorAll("script").length, 0);

  // Fallback sang thumb khi ảnh chính lỗi
  const img = lb.querySelector("img.lb-img");
  img.dispatchEvent({ type: "error", target: img, bubbles: false });
  assert.equal(img.src, "https://cdn/a-thumb.jpg");

  // Zoom + / - / 0 và clamp [0.5, 3]
  const zReset = lb.querySelector("button.lb-zreset");
  assert.equal(zReset.textContent, "100%");
  document.dispatchDocEvent("keydown", { key: "+" });
  assert.equal(zReset.textContent, "125%");
  assert.equal(img.style.transform, "scale(1.25)");
  document.dispatchDocEvent("keydown", { key: "-" });
  document.dispatchDocEvent("keydown", { key: "-" });
  assert.equal(zReset.textContent, "75%");
  assert.equal(img.style.transform, "scale(0.75)");
  document.dispatchDocEvent("keydown", { key: "0" });
  assert.equal(zReset.textContent, "100%");
  assert.equal(img.style.transform, "scale(1)");

  // Double-click ảnh zoom 200%, double-click lại về 100%
  img.dispatchEvent({ type: "dblclick", target: img, bubbles: false });
  assert.equal(zReset.textContent, "200%");
  assert.equal(img.style.transform, "scale(2)");
  img.dispatchEvent({ type: "dblclick", target: img, bubbles: false });
  assert.equal(zReset.textContent, "100%");

  // Điều hướng › / ‹ (hoặc phím mũi tên)
  lb.querySelector("button.lb-next").click();
  assert.equal(lb.querySelector("span.lb-count").textContent, "2 / 2");
  assert.equal(cap.hidden, true);
  document.dispatchDocEvent("keydown", { key: "ArrowLeft" });
  assert.equal(lb.querySelector("span.lb-count").textContent, "1 / 2");

  // Escape gọi closeLightbox, dọn DOM và gỡ listener
  const escEvt = document.dispatchDocEvent("keydown", { key: "Escape" });
  assert.equal(escEvt.defaultPrevented, true);
  assert.equal(document.getElementById("lightbox"), null);
  assert.equal((docListeners.get("keydown") || []).length, baseKeyListeners);

  // Click nền .lb-stage cũng đóng lightbox
  hook.openLightbox(items, 0);
  const lb2 = document.getElementById("lightbox");
  assert.ok(lb2);
  lb2.querySelector("div.lb-stage").click();
  assert.equal(document.getElementById("lightbox"), null);
  assert.equal((docListeners.get("keydown") || []).length, baseKeyListeners);
});

test("4. renderInfo(): 3 tab Ảnh/Video · Tệp · Link, nút Xem tất cả > 8 ảnh, mở lightbox từ tab Ảnh/Video", () => {
  const { hook, document, getEl } = createSandbox();
  hook.S.uid = "u1";
  const row = { id: "t-info", type: "user", name: "Minh" };
  hook.S.cur = row;
  hook.S.info = true;
  hook.S.files = {
    "file-dl": { msg_id: "file-dl", thread_id: "t-info", thread_type: "user", status: "downloaded", file_name: "HopDong.pdf", size_bytes: 5120 },
  };

  const msgs = [];
  for (let i = 1; i <= 10; i++) {
    msgs.push(hook.normMsg({ id: "img-" + i, kind: "photo", file_name: i + ".jpg", file_url: "https://cdn/" + i + ".jpg", time: 100 + i }));
  }
  msgs.push(hook.normMsg({ id: "file-dl", kind: "file", file_name: "HopDong.pdf", file_size: 5120, file_url: "https://cdn/hd.pdf", time: 200 }));
  msgs.push(hook.normMsg({ id: "txt-link", kind: "text", text: "Tài liệu: https://docs.example.org/guide", time: 210 }));
  hook.mergeMsgs(msgs);

  hook.renderInfo();
  const infoBox = getEl("info");
  const tabs = infoBox.querySelectorAll("button.info-mtab");
  assert.equal(tabs.length, 3);
  assert.equal(tabs[0].textContent, "Ảnh/Video (10)");
  assert.equal(tabs[1].textContent, "Tệp (1)");
  assert.equal(tabs[2].textContent, "Link (1)");

  // Mặc định chỉ hiện 8 ảnh đầu (mới nhất)
  assert.equal(infoBox.querySelectorAll("div.igrid a").length, 8);
  const moreBtn = infoBox.querySelector("button.info-more-btn");
  assert.ok(moreBtn);
  assert.equal(moreBtn.textContent, "Xem tất cả (10)");
  moreBtn.click();
  assert.equal(infoBox.querySelectorAll("div.igrid a").length, 10);

  // Bấm ảnh đầu tiên trong igrid (là img-10, mới nhất) -> mở lightbox ở vị trí 10 / 10 trong collectThreadPhotos
  const firstTile = infoBox.querySelectorAll("div.igrid a")[0];
  firstTile.click();
  const lb = document.getElementById("lightbox");
  assert.ok(lb);
  assert.equal(lb.querySelector("span.lb-count").textContent, "10 / 10");
  hook.closeLightbox();

  // Chuyển sang tab Tệp
  infoBox.querySelectorAll("button.info-mtab")[1].click();
  const fext = infoBox.querySelector("span.fext");
  assert.ok(fext);
  assert.equal(fext.textContent, "PDF");
  const fileLink = infoBox.querySelector("a.ifile-a");
  assert.ok(fileLink);
  assert.match(fileLink.getAttribute("href"), /\/api\/file\/download\?.*msg_id=file-dl/);
  assert.equal(fileLink.getAttribute("download"), "HopDong.pdf");

  // Chuyển sang tab Link
  infoBox.querySelectorAll("button.info-mtab")[2].click();
  assert.equal(infoBox.querySelector("div.ldom").textContent, "docs.example.org");
  const aLink = infoBox.querySelector("a.link-url");
  assert.ok(aLink);
  assert.equal(aLink.getAttribute("href"), "https://docs.example.org/guide");
  assert.equal(aLink.getAttribute("target"), "_blank");
  assert.equal(aLink.getAttribute("rel"), "noopener noreferrer");
});
