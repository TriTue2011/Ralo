"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.join(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.js"), "utf8");
const cssSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "app.css"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static", "zalo", "sse.js"), "utf8");

function createMockDom() {
  const byId = new Map();
  const docListeners = new Map();
  const intersectionObservers = [];

  function detach(node) {
    if (!node || !node.parentNode) return;
    const arr = node.parentNode.childNodes;
    const idx = arr.indexOf(node);
    if (idx >= 0) arr.splice(idx, 1);
    node.parentNode = null;
  }

  function makeNode(tag, id = "") {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const childNodes = [];
    let _id = id || "";

    const dataset = new Proxy({}, {
      get(_, prop) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        return Object.prototype.hasOwnProperty.call(attrs, attr) ? attrs[attr] : undefined;
      },
      set(_, prop, val) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        if (val === undefined) delete attrs[attr];
        else attrs[attr] = String(val);
        return true;
      },
      deleteProperty(_, prop) {
        const attr = "data-" + String(prop).replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
        delete attrs[attr];
        return true;
      },
    });

    const el = {
      get id() { return _id; },
      set id(v) {
        if (_id && byId.get(_id) === el) byId.delete(_id);
        _id = String(v || "");
        if (_id) byId.set(_id, el);
      },
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "", setProperty() {}, removeProperty() {} },
      dataset,
      childNodes,
      listeners,
      parentNode: null,
      get parentElement() { return this.parentNode && this.parentNode.nodeType === 1 ? this.parentNode : null; },
      value: "",
      checked: false,
      disabled: false,
      complete: false,
      isContentEditable: false,
      get children() { return childNodes.filter((n) => n && n.nodeType === 1); },
      get firstChild() { return childNodes[0] || null; },
      get nextSibling() {
        if (!this.parentNode) return null;
        const idx = this.parentNode.childNodes.indexOf(this);
        return idx >= 0 ? (this.parentNode.childNodes[idx + 1] || null) : null;
      },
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
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn, opts) {
        const capture = typeof opts === "boolean" ? opts : Boolean(opts && opts.capture);
        const once = typeof opts === "object" && Boolean(opts && opts.once);
        (listeners[t] = listeners[t] || []).push({ fn, capture, once });
      },
      removeEventListener(t, fn, opts) {
        const capture = typeof opts === "boolean" ? opts : Boolean(opts && opts.capture);
        listeners[t] = (listeners[t] || []).filter((e) => !(e.fn === fn && e.capture === capture));
      },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const k of [...c.childNodes]) el.appendChild(k);
          return c;
        }
        detach(c);
        c.parentNode = el;
        childNodes.push(c);
        return c;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          for (const k of [...c.childNodes]) el.insertBefore(k, ref);
          return c;
        }
        detach(c);
        c.parentNode = el;
        const idx = ref ? childNodes.indexOf(ref) : -1;
        if (idx >= 0) childNodes.splice(idx, 0, c);
        else childNodes.push(c);
        return c;
      },
      replaceChild(nextNode, oldNode) {
        const idx = childNodes.indexOf(oldNode);
        if (idx < 0) return oldNode;
        detach(nextNode);
        oldNode.parentNode = null;
        nextNode.parentNode = el;
        childNodes.splice(idx, 1, nextNode);
        return oldNode;
      },
      removeChild(oldNode) {
        const idx = childNodes.indexOf(oldNode);
        if (idx >= 0) {
          childNodes.splice(idx, 1);
          oldNode.parentNode = null;
        }
        return oldNode;
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { for (const k of [...c.childNodes]) el.appendChild(k); }
          else if (c.nodeType) el.appendChild(c);
          else el.appendChild({ nodeType: 3, textContent: String(c), parentNode: null });
        }
      },
      replaceChildren(...cs) {
        for (const c of childNodes) if (c) c.parentNode = null;
        childNodes.length = 0;
        el.append(...cs);
      },
      replaceWith(nextNode) {
        if (el.parentNode && nextNode) el.parentNode.replaceChild(nextNode, el);
      },
      remove() { detach(el); },
      focus() {},
      blur() {},
      scrollTo() {},
      closest(sel) { return sel === ".msg" || sel === "div" ? el : null; },
      contains(target) {
        if (!target) return false;
        if (target === el) return true;
        return childNodes.some((c) => c === target || (c && c.nodeType === 1 && c.contains && c.contains(target)));
      },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const trimmed = String(sel || "").trim();
        const attrMatch = /^\[([a-zA-Z0-9_-]+)="(.+)"\]$/.exec(trimmed);
        function walk(node) {
          for (const c of node.children || []) {
            if (attrMatch) {
              const val = attrMatch[2].replace(/\\(["\\])/g, "$1");
              if (c.getAttribute(attrMatch[1]) === val) out.push(c);
            } else {
              const parts = trimmed.replace(/^:scope\s*>\s*/, "").split(".");
              const tagFilter = parts[0] ? parts[0].toUpperCase() : "";
              const clsFilter = parts.slice(1).filter(Boolean);
              const okTag = !tagFilter || c.tagName === tagFilter;
              const okCls = clsFilter.every((cls) => c.classList && c.classList.contains(cls));
              if (okTag && okCls) out.push(c);
            }
            walk(c);
          }
        }
        walk(el);
        return out;
      },
      get textContent() { return attrs._text || childNodes.map((c) => c.textContent || "").join(""); },
      set textContent(v) {
        attrs._text = String(v ?? "");
        for (const c of childNodes) if (c) c.parentNode = null;
        childNodes.length = 0;
      },
      get innerHTML() { return ""; },
      set innerHTML(_) {},
      scrollHeight: 0,
      scrollTop: 0,
      clientHeight: 600,
      _attrs: attrs,
    };
    if (id) byId.set(id, el);
    return el;
  }

  const getEl = (id) => {
    const key = String(id);
    if (!byId.has(key)) {
      const tag = key === "q" || key === "chat-search-in" ? "input" : (key === "btn-scroll-bottom" ? "button" : "div");
      const el = makeNode(tag, key);
      if (key === "btn-scroll-bottom" || key === "scroll-down-badge" || key === "chat-pin-bar") el.hidden = true;
      byId.set(key, el);
    }
    return byId.get(key);
  };

  getEl("msg-in").isContentEditable = true;
  const searchWrap = makeNode("div");
  searchWrap.className = "search";
  searchWrap.appendChild(getEl("q"));
  const searchBar = makeNode("div");
  searchBar.className = "searchbar";
  searchBar.appendChild(searchWrap);
  const listHead = makeNode("div");
  listHead.className = "list-head";
  listHead.append(searchBar, getEl("chips"));
  getEl("listcol").append(listHead, getEl("list"), getEl("list-foot"));
  const stage = getEl("msgs-stage");
  stage.appendChild(getEl("msgs"));
  stage.appendChild(getEl("btn-scroll-bottom"));
  getEl("pane-chat").appendChild(getEl("head"));
  getEl("pane-chat").appendChild(stage);
  getEl("app").append(getEl("rail"), getEl("listcol"), getEl("mainpane"), getEl("info"));

  const document = {
    getElementById: getEl,
    querySelector: (sel) => {
      if (sel === "#pane-chat .head") return getEl("head");
      return getEl(sel.replace(/^[#.]/, ""));
    },
    querySelectorAll: () => [],
    createElement: (tag) => makeNode(tag),
    createDocumentFragment: () => makeNode("#fragment"),
    createElementNS: (_ns, tag) => makeNode(tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? ""), parentNode: null }),
    addEventListener(type, fn, opts) {
      if (!docListeners.has(type)) docListeners.set(type, []);
      docListeners.get(type).push({ fn, once: Boolean(opts && opts.once) });
    },
    removeEventListener(type, fn) {
      if (!docListeners.has(type)) return;
      docListeners.set(type, docListeners.get(type).filter((e) => e.fn !== fn));
    },
    hasFocus: () => true,
    body: makeNode("body", "body"),
    activeElement: null,
    documentElement: makeNode("html", "html"),
    title: "Ralo",
    cookie: "",
    hidden: false,
    visibilityState: "visible",
    fonts: { ready: Promise.resolve() },
  };
  document.activeElement = document.body;
  document.body.appendChild(getEl("app"));

  class MockIntersectionObserver {
    constructor(cb, opts) {
      this.cb = cb;
      this.opts = opts || {};
      this.observed = [];
      this.unobserved = [];
      this.disconnected = false;
      intersectionObservers.push(this);
    }
    observe(target) {
      this.observed.push(target);
    }
    unobserve(target) {
      this.unobserved.push(target);
    }
    disconnect() {
      this.disconnected = true;
    }
  }

  return { document, getEl, makeNode, MockIntersectionObserver, intersectionObservers };
}

function createSandbox() {
  const { document, getEl, makeNode, MockIntersectionObserver, intersectionObservers } = createMockDom();
  let hookData = null;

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
    WeakSet,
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
    CSS: { escape: (s) => String(s) },
    setTimeout: () => 1,
    clearTimeout: () => {},
    setInterval: () => 1,
    clearInterval: () => {},
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 2,
    addEventListener() {},
    removeEventListener() {},
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document,
    window: null,
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: MockIntersectionObserver,
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://127.0.0.1:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async () => ({ ok: true, status: 200, json: async () => ({ ok: true, messages: [], files: [], reactions: {} }) }),
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://127.0.0.1:8095/", origin: "http://127.0.0.1:8095", search: "", pathname: "/" },
    history: { replaceState() {} },
    navigator: { userAgent: "Mozilla/5.0", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {},
    close() {},
    confirm: () => true,
    alert() {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;
  const sseMod = { exports: {} };
  vm.runInNewContext(sseSrc, { module: sseMod, setTimeout: sandbox.setTimeout, clearTimeout: sandbox.clearTimeout, window: sandbox });
  sandbox.ZaloSse = sseMod.exports;
  vm.runInNewContext(appSrc, sandbox, { filename: "static/zalo/app.js" });

  return { sandbox, hook: hookData, document, getEl, makeNode, intersectionObservers };
}

test("1. mediaBoxSize đọc params.thumb_width/thumb_height, m.thumb_width/thumb_height và vẫn ưu tiên params.width/height", () => {
  const { hook } = createSandbox();

  // params.thumb_width / params.thumb_height (360x480)
  const fromParamsThumb = hook.mediaBoxSize({
    raw: { content: { params: JSON.stringify({ thumb_width: 360, thumb_height: 480 }) } },
  }, 340, 340);
  assert.deepEqual({ ...fromParamsThumb }, { width: 255, height: 340, naturalWidth: 360, naturalHeight: 480 });

  // m.thumb_width / m.thumb_height
  const fromMsgThumb = hook.mediaBoxSize({
    thumb_width: 360,
    thumb_height: 480,
  }, 340, 340);
  assert.deepEqual({ ...fromMsgThumb }, { width: 255, height: 340, naturalWidth: 360, naturalHeight: 480 });

  // camelCase thumbWidth / thumbHeight trên message & content
  const fromCamelMsg = hook.mediaBoxSize({ thumbWidth: 200, thumbHeight: 400 }, 340, 340);
  assert.deepEqual({ ...fromCamelMsg }, { width: 170, height: 340, naturalWidth: 200, naturalHeight: 400 });

  const fromContentThumb = hook.mediaBoxSize({
    raw: { content: { thumb_width: 600, thumb_height: 300 } },
  }, 340, 340);
  assert.deepEqual({ ...fromContentThumb }, { width: 340, height: 170, naturalWidth: 600, naturalHeight: 300 });

  // Vẫn ưu tiên params.width / params.height hơn thumb_width / thumb_height
  const prefersParamsWidth = hook.mediaBoxSize({
    thumb_width: 360,
    thumb_height: 480,
    raw: {
      content: {
        params: JSON.stringify({ width: 1290, height: 2796, thumb_width: 360, thumb_height: 480 }),
      },
    },
  }, 340, 340);
  assert.deepEqual({ ...prefersParamsWidth }, { width: 157, height: 340, naturalWidth: 1290, naturalHeight: 2796 });
});

test("2. albumBody / patchAlbumRow gắn loading/decoding/width/height, ưu tiên thumb=1 kể cả khi đã downloaded, giữ href gốc và localUrl", () => {
  const { hook, getEl } = createSandbox();
  const group = { id: "g-alb", type: "group", name: "Nhóm Album" };
  hook.S.uid = "me";
  hook.S.cur = group;
  hook.S.files = {
    a1: { msg_id: "a1", thread_type: "group", thread_id: "g-alb", status: "downloaded" },
    a2: { msg_id: "a2", thread_type: "group", thread_id: "g-alb", status: "downloaded" },
    solo: { msg_id: "solo", thread_type: "group", thread_id: "g-alb", status: "downloaded" },
  };

  const makeAlbMsg = (id, gid, idx, extra = {}) => Object.assign(hook.normMsg({
    id,
    time: 1000 + idx,
    sender_id: "u1",
    kind: "photo",
    file_name: id + ".jpg",
    file_url: "https://cdn.example.com/" + id + ".jpg",
    thumb_url: "https://cdn.example.com/" + id + "_t.jpg",
    raw: {
      msgType: "chat.photo",
      content: {
        params: JSON.stringify({ thumb_width: 360, thumb_height: 480 }),
      },
    },
  }, group), { _album: { gid, idx } }, extra);

  const a1 = makeAlbMsg("a1", "gid-2", 0);
  const a2 = makeAlbMsg("a2", "gid-2", 1, { localUrl: "blob:optimistic-a2" });
  const solo = makeAlbMsg("solo", "gid-1", 0);
  hook.S.msgs = [a1, a2, solo];

  // Album 2 ảnh
  const el2 = hook.albumBody(a1);
  const imgs2 = el2.querySelectorAll("img.photo");
  const links2 = el2.querySelectorAll("a");
  assert.equal(imgs2.length, 2);
  assert.equal(imgs2[0].getAttribute("loading"), "lazy");
  assert.equal(imgs2[0].getAttribute("decoding"), "async");
  assert.equal(imgs2[0].getAttribute("width"), "255");
  assert.equal(imgs2[0].getAttribute("height"), "340");
  assert.ok(String(imgs2[0].getAttribute("src") || "").includes("thumb=1"), "ảnh đã downloaded vẫn phải dùng thumb=1 trong lưới album");
  assert.ok(!String(links2[0].getAttribute("href") || "").includes("thumb=1"), "href mở lightbox phải giữ bản gốc");
  assert.equal(imgs2[1].getAttribute("src"), "blob:optimistic-a2", "phải giữ localUrl blob nếu có");
  assert.equal(String(imgs2[0].style.cssText || ""), "", "album nhiều ảnh không gắn style aspect-ratio riêng trên img.photo");

  // Album 1 ảnh -> gắn style aspect-ratio trên img.photo
  const el1 = hook.albumBody(solo);
  const img1 = el1.querySelector("img.photo");
  assert.ok(img1);
  assert.equal(img1.getAttribute("loading"), "lazy");
  assert.equal(img1.getAttribute("decoding"), "async");
  assert.equal(img1.getAttribute("width"), "255");
  assert.equal(img1.getAttribute("height"), "340");
  assert.match(String(img1.style.cssText || ""), /aspect-ratio:\s*255\s*\/\s*340/);
  assert.ok(String(img1.getAttribute("src") || "").includes("thumb=1"));

  // Kiểm tra buildAlbumTile thông qua patchAlbumRow (syncMsgsIncremental)
  hook.S.msgs = [a1, a2];
  hook.renderMsgs();
  const a3 = makeAlbMsg("a3", "gid-2", 2);
  hook.S.files.a3 = { msg_id: "a3", thread_type: "group", thread_id: "g-alb", status: "downloaded" };
  hook.S.msgs = [a1, a2, a3];
  hook.syncMsgsIncremental();
  const patchedImgs = getEl("msgs").querySelectorAll("img.photo");
  assert.equal(patchedImgs.length, 3);
  assert.equal(patchedImgs[2].getAttribute("loading"), "lazy");
  assert.equal(patchedImgs[2].getAttribute("decoding"), "async");
  assert.equal(patchedImgs[2].getAttribute("width"), "255");
  assert.equal(patchedImgs[2].getAttribute("height"), "340");
  assert.ok(String(patchedImgs[2].getAttribute("src") || "").includes("thumb=1"));
  const patchedLinks = getEl("msgs").querySelectorAll("a");
  assert.ok(!String(patchedLinks[2].getAttribute("href") || "").includes("thumb=1"));
});

test("3. bubbleBody ảnh lẻ (nhánh safeThumb) có loading=lazy, decoding=async và aspect-ratio từ thumb_width/thumb_height", () => {
  const { hook } = createSandbox();
  const group = { id: "g-single", type: "group", name: "Nhóm Lẻ" };
  hook.S.cur = group;
  hook.S.files = {};

  const m = hook.normMsg({
    id: "p-thumb-1",
    time: 1000,
    sender_id: "u1",
    kind: "photo",
    file_name: "p.jpg",
    file_url: "https://cdn.example.com/p.jpg",
    thumb_url: "https://cdn.example.com/p_t.jpg",
    raw: {
      msgType: "chat.photo",
      content: {
        params: JSON.stringify({ thumb_width: 360, thumb_height: 480 }),
      },
    },
  }, group);

  const el = hook.bubbleBody(m);
  const img = el.querySelector("img.photo");
  assert.ok(img);
  assert.equal(img.getAttribute("loading"), "lazy");
  assert.equal(img.getAttribute("decoding"), "async");
  assert.equal(img.getAttribute("width"), "255");
  assert.equal(img.getAttribute("height"), "340");
  assert.match(String(img.style.cssText || ""), /aspect-ratio:\s*255\s*\/\s*340/);
});

test("4. collectThreadMedia / collectThreadPhotos / msgThumbSrc ưu tiên thumb=1 khi đã downloaded, giữ src gốc; infoArchiveSubPage gắn loading=lazy + decoding=async", () => {
  const { hook, getEl } = createSandbox();
  const group = { id: "g-arch", type: "group", name: "Nhóm Kho" };
  hook.S.cur = group;
  hook.S.files = {
    archP: { msg_id: "archP", thread_type: "group", thread_id: "g-arch", status: "downloaded" },
    archV: { msg_id: "archV", thread_type: "group", thread_id: "g-arch", status: "downloaded" },
  };

  const photo = hook.normMsg({
    id: "archP",
    time: 2000,
    sender_id: "u1",
    kind: "photo",
    file_name: "arch.jpg",
    file_url: "https://cdn.example.com/arch.jpg",
    thumb_url: "https://cdn.example.com/arch_t.jpg",
  }, group);
  const video = hook.normMsg({
    id: "archV",
    time: 2001,
    sender_id: "u1",
    kind: "video",
    file_name: "clip.mp4",
    file_url: "https://cdn.example.com/clip.mp4",
    thumb_url: "https://cdn.example.com/clip_t.jpg",
  }, group);
  hook.S.msgs = [photo, video];

  const arch = hook.collectThreadMedia(hook.S.msgs);
  const pItem = arch.media.find((x) => x.kind === "photo");
  assert.ok(pItem);
  assert.ok(pItem.src.includes("/api/file/download"), "item.src giữ bản gốc");
  assert.ok(pItem.thumb.includes("/api/file/view") && pItem.thumb.includes("thumb=1"), "item.thumb dùng thumb=1");

  const lbPhotos = hook.collectThreadPhotos(hook.S.msgs);
  const lbP = lbPhotos.find((x) => x.kind === "photo");
  assert.ok(lbP);
  assert.ok(lbP.src.includes("/api/file/download"));
  assert.ok(lbP.thumb.includes("thumb=1"));

  const msgThumb = hook.msgThumbSrc(photo);
  assert.ok(msgThumb.includes("/api/file/view") && msgThumb.includes("thumb=1"));

  // localUrl vẫn được ưu tiên cho blob optimistic
  const optPhoto = Object.assign({}, photo, { localUrl: "blob:local-opt" });
  assert.equal(hook.msgThumbSrc(optPhoto), "blob:local-opt");
  assert.equal(hook.collectThreadMedia([optPhoto]).media[0].thumb, "blob:local-opt");

  // infoArchiveSubPage gắn loading=lazy + decoding=async cho cả ảnh và video tile
  hook.S.info = true;
  hook.S.infoMediaTab = "media";
  hook.openInfoSub(group, "archive");
  const infoImgs = getEl("info").querySelectorAll("img");
  assert.equal(infoImgs.length, 2, "kho media phải hiển thị 1 ảnh và 1 thumbnail video");
  for (const img of infoImgs) {
    assert.equal(img.getAttribute("loading"), "lazy");
    assert.equal(img.getAttribute("decoding"), "async");
  }
});

test("5. prioritizeVisiblePhotos(box): ảnh trong khung nhìn được nâng priority/eager + unobserve; ảnh ngoài khung nhận low; ảnh complete bỏ qua", () => {
  const { hook, makeNode, intersectionObservers } = createSandbox();
  const box = makeNode("div", "custom-msgs");

  const imgIn = makeNode("img");
  imgIn.className = "photo";
  imgIn.complete = false;
  imgIn.setAttribute("loading", "lazy");

  const imgOut = makeNode("img");
  imgOut.className = "photo";
  imgOut.complete = false;
  imgOut.setAttribute("loading", "lazy");

  const imgDone = makeNode("img");
  imgDone.className = "photo";
  imgDone.complete = true;
  imgDone.setAttribute("loading", "lazy");

  box.append(imgIn, imgOut, imgDone);
  hook.prioritizeVisiblePhotos(box);

  assert.equal(intersectionObservers.length, 1);
  const obs = intersectionObservers[0];
  assert.equal(obs.opts.root, box);
  assert.equal(obs.opts.rootMargin, "150px 0px");
  assert.ok(obs.observed.includes(imgIn));
  assert.ok(obs.observed.includes(imgOut));
  assert.ok(!obs.observed.includes(imgDone), "ảnh complete === true không bị observe");

  // Gọi lại trên cùng box không observe trùng
  hook.prioritizeVisiblePhotos(box);
  assert.equal(obs.observed.length, 2);

  obs.cb([
    { target: imgIn, isIntersecting: true },
    { target: imgOut, isIntersecting: false },
  ], obs);

  assert.equal(imgIn.getAttribute("fetchpriority"), "high");
  assert.equal(imgIn.getAttribute("loading"), "eager");
  assert.ok(obs.unobserved.includes(imgIn));

  assert.equal(imgOut.getAttribute("fetchpriority"), "low");
  assert.equal(imgOut.getAttribute("loading"), "lazy");
  assert.ok(!obs.unobserved.includes(imgOut));
});

test("6. Hợp đồng CSS tĩnh cho khung tỉ lệ .album a trong static/zalo/app.css", () => {
  assert.match(cssSrc, /\.album\s+a\s*\{[^}]*aspect-ratio:\s*1\b[^}]*overflow:\s*hidden\b/s);
  assert.match(cssSrc, /\.album\.n1\s+a\s*\{[^}]*aspect-ratio:\s*auto\b/s);
  assert.match(cssSrc, /\.album\.n1\s+img\.photo\s*\{[^}]*aspect-ratio:\s*auto\b/s);
  assert.match(cssSrc, /\.album\.n3\s+a:nth-child\(3\)\s*\{[^}]*grid-column:\s*1\s*\/\s*-1\b[^}]*aspect-ratio:\s*16\s*\/\s*10\b/s);
});
