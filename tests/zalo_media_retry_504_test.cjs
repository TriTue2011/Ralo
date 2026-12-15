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

  function attachChild(parent, child) {
    if (!child) return;
    if (child.nodeType === 11) {
      for (const gc of child.children) attachChild(parent, gc);
      child.children = [];
      return;
    }
    if (child.nodeType === 1) {
      if (child.parentNode && child.parentNode !== parent && child.parentNode.children) {
        const idx = child.parentNode.children.indexOf(child);
        if (idx >= 0) child.parentNode.children.splice(idx, 1);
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
      removeAttribute(k) { delete attrs[k]; if (k === "class") classes.clear(); },
      addEventListener(t, fn, opts) {
        (listeners[t] = listeners[t] || []).push({ fn, once: Boolean(opts && opts.once) });
      },
      removeEventListener(t, fn) {
        listeners[t] = (listeners[t] || []).filter((x) => x.fn !== fn);
      },
      dispatchEvent(e) {
        const evt = {
          type: e.type,
          target: e.target || el,
          currentTarget: el,
          defaultPrevented: false,
          propagationStopped: false,
          preventDefault() { evt.defaultPrevented = true; },
          stopPropagation() { evt.propagationStopped = true; },
          ...e,
        };
        let cur = el;
        while (cur && !evt.propagationStopped) {
          const list = [...((cur.listeners && cur.listeners[evt.type]) || [])];
          for (const entry of list) {
            if (entry.once) cur.listeners[evt.type] = (cur.listeners[evt.type] || []).filter((x) => x !== entry);
            entry.fn.call(cur, evt);
          }
          cur = evt.bubbles === false ? null : cur.parentNode;
        }
        return evt;
      },
      click(extra = {}) {
        return el.dispatchEvent({ type: "click", target: el, ...extra });
      },
      appendChild(c) { attachChild(el, c); return c; },
      get nextSibling() {
        if (!el.parentNode || !el.parentNode.children) return null;
        const idx = el.parentNode.children.indexOf(el);
        return idx >= 0 && idx + 1 < el.parentNode.children.length ? el.parentNode.children[idx + 1] : null;
      },
      insertBefore(c, ref) {
        if (!c) return c;
        if (c.nodeType === 11) {
          const items = [...c.children];
          c.children = [];
          for (const gc of items) el.insertBefore(gc, ref);
          return c;
        }
        if (c.nodeType === 1) {
          if (c.parentNode && c.parentNode.children) {
            const oldIdx = c.parentNode.children.indexOf(c);
            if (oldIdx >= 0) c.parentNode.children.splice(oldIdx, 1);
          }
          c.parentNode = el;
          c.parentElement = el;
        }
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, c);
        else children.push(c);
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
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
        el.parentNode = null;
        el.parentElement = null;
      },
      focus() {},
      blur() {},
      scrollIntoView() {},
      closest(sel) { return sel === ".msg" || sel === "div" ? el : null; },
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
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };

    for (const k of ["src", "href", "poster", "preload", "alt", "loading", "download", "target", "rel", "type", "name"]) {
      Object.defineProperty(el, k, {
        get() { return attrs[k]; },
        set(v) { attrs[k] = String(v); },
        enumerable: true,
        configurable: true,
      });
    }
    for (const k of ["controls", "playsinline"]) {
      Object.defineProperty(el, k, {
        get() { return Object.prototype.hasOwnProperty.call(attrs, k) ? true : undefined; },
        set(v) { if (v) attrs[k] = ""; else delete attrs[k]; },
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
    querySelector: (sel) => getEl(sel.replace(/^[#.]/, "")),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
    body,
    activeElement: { tagName: "BODY" },
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl };
}

function createSandbox(opts = {}) {
  const { document, getEl } = createMockDom();
  let hookData = null;

  const fetchHandler = opts.fetch || (async () => ({
    ok: true,
    status: 200,
    json: async () => ({ ok: true }),
    text: async () => "{}",
  }));

  const sandbox = {
    console, Math, Date, JSON, Object, Array, Map, Set, WeakMap, RegExp, Number, String, Boolean,
    Promise, Error, TypeError, parseInt, parseFloat, isNaN, isFinite, encodeURIComponent, decodeURIComponent,
    setTimeout: opts.setTimeout || (() => 1), clearTimeout: opts.clearTimeout || (() => {}), setInterval: () => 1, clearInterval: () => {},
    innerWidth: 1280, innerHeight: 800, devicePixelRatio: 1,
    addEventListener() {}, removeEventListener() {}, dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document, window: null, Image: class {}, AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} }, File: class {}, Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock", revokeObjectURL: () => {},
    }),
    history: { replaceState() {} },
    fetch: fetchHandler,
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/", hash: "" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
    performance: { now: () => Date.now() },
    open() {}, close() {}, confirm: () => true, alert() {}, prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  vm.createContext(sandbox);
  vm.runInContext(appSrc, sandbox);
  return { sandbox, hook: hookData, document, getEl };
}

const GROUP_A = { id: "7953696368991176113", type: "group", name: "Nhóm A" };
const GROUP_B = { id: "1226188476715737044", type: "group", name: "Nhóm B" };
const ACCOUNT = "9100000000000002936";

test("0. retryViewUrl strips old _r=<n> cleanly and leaves non-/api/file/view URLs untouched", () => {
  const { hook } = createSandbox();
  assert.equal(hook.MEDIA_SLOW_MSG, "Máy chủ Zalo chậm, thử lại");
  assert.equal(hook.retryViewUrl("/api/file/view?a=1&_r=1", 2), "/api/file/view?a=1&_r=2");
  assert.equal(hook.retryViewUrl("/api/file/view?a=1&_r=1&b=2", 2), "/api/file/view?a=1&b=2&_r=2");
  assert.equal(hook.retryViewUrl("/api/file/view?_r=1&a=1", 2), "/api/file/view?a=1&_r=2");
  assert.equal(hook.retryViewUrl("/api/file/view?_r=1", 2), "/api/file/view?_r=2");
  assert.equal(hook.retryViewUrl("/api/file/view", 1), "/api/file/view?_r=1");
  assert.equal(hook.retryViewUrl("https://cdn.example/a.jpg", 1), "https://cdn.example/a.jpg");
});

test("1. Video <video src='/api/file/view?...'>: 1st error auto-retries once (_r=1 + load()), 2nd error shows .media-retry, clicking 'Thử lại' reloads _r=2, loadedmetadata clears/keeps cleared, thread switch cancels", () => {
  const { hook } = createSandbox();
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const m = hook.normMsg({
    id: "vid-504-1",
    kind: "video",
    file_url: "https://video-stal.dlmd.me/clip.mp4",
    thumb_url: "https://photo.zdn.vn/clip_t.jpg",
  }, GROUP_A);

  const wrap = hook.bubbleBody(m);
  const vid = wrap.querySelector("video");
  assert.ok(vid);
  const initialSrc = vid.getAttribute("src");
  assert.match(initialSrc, /^\/api\/file\/view\?/);

  let loadCalls = 0;
  vid.load = () => { loadCalls += 1; };

  // Error #1 -> auto-retry ONCE with _r=1 and call vid.load()
  vid.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(loadCalls, 1);
  assert.equal(vid.getAttribute("src"), `${initialSrc}&_r=1`);
  assert.equal(wrap.querySelector(".media-retry"), null);

  // Error #2 -> shows .media-retry with expected message & button
  vid.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(loadCalls, 1);
  const notice = wrap.querySelector("div.media-retry");
  assert.ok(notice, "phải hiện .media-retry sau khi thử lại tự động vẫn lỗi");
  assert.match(notice.textContent, /Máy chủ Zalo chậm, thử lại/);
  const btn = notice.querySelector("button.media-retry-btn");
  assert.ok(btn);
  assert.equal(btn.textContent, "Thử lại");

  // Click "Thử lại" -> clears notice & reloads with _r=2 + vid.load()
  btn.click();
  assert.equal(wrap.querySelector("div.media-retry"), null);
  assert.equal(loadCalls, 2);
  assert.equal(vid.getAttribute("src"), `${initialSrc}&_r=2`);

  // Firing loadedmetadata keeps notice cleared (and clears if one appeared)
  vid.dispatchEvent({ type: "loadedmetadata", bubbles: false });
  assert.equal(wrap.querySelector("div.media-retry"), null);

  // Error #3 shows notice again, then loadedmetadata clears it
  vid.dispatchEvent({ type: "error", bubbles: false });
  assert.ok(wrap.querySelector("div.media-retry"));
  vid.dispatchEvent({ type: "loadedmetadata", bubbles: false });
  assert.equal(wrap.querySelector("div.media-retry"), null);

  // Thread switch cancels pending error handling on a fresh video element
  const wrapSwitched = hook.bubbleBody(m);
  const vidSwitched = wrapSwitched.querySelector("video");
  const baseSwitchedSrc = vidSwitched.getAttribute("src");
  let switchedLoads = 0;
  vidSwitched.load = () => { switchedLoads += 1; };

  hook.S.cur = GROUP_B;
  vidSwitched.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(switchedLoads, 0);
  assert.equal(vidSwitched.getAttribute("src"), baseSwitchedSrc);
  assert.equal(wrapSwitched.querySelector("div.media-retry"), null);
});

test("2. Photo <img src='/api/file/view?...'> without external thumb: 1st error auto-retries (_r=1), 2nd error shows .media-retry as sibling of <a>, clicking text or 'Thử lại' does not open lightbox", () => {
  const { hook, document } = createSandbox();
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const m = hook.normMsg({
    id: "photo-no-thumb-1",
    kind: "photo",
    file_url: "https://photo.zdn.vn/full.jpg",
  }, GROUP_A);

  const a = hook.bubbleBody(m);
  assert.equal(a.tagName, "A");
  const box = document.createElement("div");
  box.append(a);
  const img = a.querySelector("img");
  assert.ok(img);
  const initialSrc = img.getAttribute("src");
  assert.match(initialSrc, /^\/api\/file\/view\?/);

  // Error #1 -> auto-retry ONCE with _r=1
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=1`);
  assert.equal(box.querySelector("div.media-retry"), null);
  assert.equal(a.querySelector(".media-retry"), null);

  // Error #2 -> shows .media-retry as sibling of <a> inside box (NOT inside <a>)
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(a.querySelector(".media-retry"), null);
  const notice = box.querySelector("div.media-retry");
  assert.ok(notice);
  assert.equal(box.children[0], a);
  assert.equal(box.children[1], notice);
  assert.match(notice.textContent, /Máy chủ Zalo chậm, thử lại/);

  // Clicking .media-retry-text stops propagation and does not open #lightbox
  const textEl = notice.querySelector(".media-retry-text");
  assert.ok(textEl);
  const textEvt = textEl.click();
  assert.equal(textEvt.defaultPrevented, true);
  assert.equal(textEvt.propagationStopped, true);
  assert.equal(document.getElementById("lightbox"), null);

  const btn = notice.querySelector("button.media-retry-btn");
  assert.ok(btn);

  // Clicking "Thử lại" stops propagation (does not open lightbox), clears notice, reloads _r=2
  const clickEvt = btn.click();
  assert.equal(clickEvt.defaultPrevented, true);
  assert.equal(clickEvt.propagationStopped, true);
  assert.equal(document.getElementById("lightbox"), null);
  assert.equal(box.querySelector("div.media-retry"), null);
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=2`);
});

test("3. Photo with external safeThumb: 1st error auto-retries /api/file/view (_r=1), 2nd error falls back to safeThumb, 3rd error shows .media-retry outside <a>, manual retry does not bounce back to fallbackUrl", () => {
  const { hook, document } = createSandbox();
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const m = hook.normMsg({
    id: "photo-ext-thumb-1",
    kind: "photo",
    file_url: "https://photo.zdn.vn/full.jpg",
    thumb_url: "https://photo.zdn.vn/thumb.jpg",
  }, GROUP_A);

  const a = hook.bubbleBody(m);
  const box = document.createElement("div");
  box.append(a);
  const img = a.querySelector("img");
  const initialSrc = img.getAttribute("src");
  assert.match(initialSrc, /^\/api\/file\/view\?/);

  // Error #1 -> auto-retry /api/file/view with _r=1
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=1`);
  assert.equal(box.querySelector("div.media-retry"), null);

  // Error #2 -> fallback to external safeThumb
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.getAttribute("src"), "https://photo.zdn.vn/thumb.jpg");
  assert.equal(box.querySelector("div.media-retry"), null);

  // Error #3 -> show .media-retry as sibling in box, NOT inside <a>
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(a.querySelector(".media-retry"), null);
  const notice = box.querySelector("div.media-retry");
  assert.ok(notice);
  assert.equal(box.children[1], notice);
  assert.match(notice.textContent, /Máy chủ Zalo chậm, thử lại/);

  const textEvt = notice.querySelector(".media-retry-text").click();
  assert.equal(textEvt.propagationStopped, true);
  assert.equal(document.getElementById("lightbox"), null);

  // Clicking "Thử lại" retries /api/file/view with _r=2
  notice.querySelector("button.media-retry-btn").click();
  assert.equal(box.querySelector("div.media-retry"), null);
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=2`);

  // Error #4 after manual retry -> does NOT bounce back to fallbackUrl; shows notice immediately
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=2`);
  assert.ok(box.querySelector("div.media-retry"));
});

test("4. redownload() and saveToDevice() on HTTP 504 show toast containing 'Máy chủ Zalo chậm, thử lại'", async () => {
  const { hook, getEl } = createSandbox({
    fetch: async (url) => {
      if (String(url).includes("/api/file/redownload")) {
        return {
          ok: false,
          status: 504,
          json: async () => ({ error: "het gio tai tep" }),
        };
      }
      if (String(url).includes("/api/file/view")) {
        return {
          ok: false,
          status: 504,
          json: async () => ({}),
        };
      }
      return { ok: true, status: 200, json: async () => ({}) };
    },
  });

  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;
  hook.S.desktop = "macos";

  const m = hook.normMsg({
    id: "vid-504-dl",
    kind: "video",
    file_name: "clip.mp4",
    file_url: "https://video-stal.dlmd.me/clip.mp4",
  }, GROUP_A);

  await hook.redownload(m);
  const toastEl = getEl("toast");
  assert.equal(toastEl.hidden, false);
  assert.match(toastEl.textContent, /Máy chủ Zalo chậm, thử lại/);

  toastEl.textContent = "";
  toastEl.hidden = true;
  await hook.saveToDevice(m);
  assert.equal(toastEl.hidden, false);
  assert.match(toastEl.textContent, /Máy chủ Zalo chậm, thử lại/);
});

test("5. openLightbox on /api/file/view image: 1st error retries _r=1, 2nd falls back to thumb, 3rd shows slow notice in lb-cap", () => {
  const { hook, document } = createSandbox();
  const items = [
    { id: "p1", src: "/api/file/view?thread_type=group&thread_id=g1&msg_id=p1&account=u1", thumb: "https://cdn.example/thumb.jpg", name: "p1.jpg", caption: "", sender: "An", time: "10:00" },
  ];
  hook.openLightbox(items, 0);
  const lb = document.getElementById("lightbox");
  assert.ok(lb);
  const img = lb.querySelector("img.lb-img");
  const cap = lb.querySelector("div.lb-cap");
  assert.equal(cap.hidden, true);

  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.src, "/api/file/view?thread_type=group&thread_id=g1&msg_id=p1&account=u1&_r=1");
  assert.equal(cap.hidden, true);

  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.src, "https://cdn.example/thumb.jpg");
  assert.equal(cap.hidden, true);

  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(cap.hidden, false);
  assert.equal(cap.textContent, "Máy chủ Zalo chậm, thử lại");
  hook.closeLightbox();
});

test("6. albumBody retry: _r=1 -> full fallback -> single .media-retry in outer wrap when multiple tiles fail", () => {
  const { hook, document } = createSandbox();
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const m1 = hook.normMsg({
    id: "alb-1",
    kind: "photo",
    file_url: "https://photo.zdn.vn/a1.jpg",
    thumb_url: "https://photo.zdn.vn/a1_t.jpg",
    raw: { content: { group_layout_id: "g-504", id_in_group: 0 } },
  }, GROUP_A);
  const m2 = hook.normMsg({
    id: "alb-2",
    kind: "photo",
    file_url: "https://photo.zdn.vn/a2.jpg",
    thumb_url: "https://photo.zdn.vn/a2_t.jpg",
    raw: { content: { group_layout_id: "g-504", id_in_group: 1 } },
  }, GROUP_A);
  m1._album = { gid: "g-504", idx: 0 };
  m2._album = { gid: "g-504", idx: 1 };
  hook.S.msgs = [m1, m2];

  const wrap = hook.albumBody(m1);
  const imgs = wrap.querySelectorAll("img.photo");
  assert.equal(imgs.length, 2);
  const s1 = imgs[0].getAttribute("src");
  const s2 = imgs[1].getAttribute("src");
  assert.match(s1, /^\/api\/file\/view\?/);
  assert.match(s2, /^\/api\/file\/view\?/);

  // Tile 1 fails: _r=1 -> full view URL -> .media-retry in outer wrap
  imgs[0].dispatchEvent({ type: "error", bubbles: false });
  assert.equal(imgs[0].getAttribute("src"), `${s1}&_r=1`);
  imgs[0].dispatchEvent({ type: "error", bubbles: false });
  assert.match(imgs[0].getAttribute("src"), /^\/api\/file\/view\?/);
  assert.notEqual(imgs[0].getAttribute("src"), `${s1}&_r=1`);
  assert.equal(imgs[0].getAttribute("src").includes("thumb=1"), false);
  imgs[0].dispatchEvent({ type: "error", bubbles: false });

  // Tile 2 also fails all the way -> must NOT append a second .media-retry
  imgs[1].dispatchEvent({ type: "error", bubbles: false });
  imgs[1].dispatchEvent({ type: "error", bubbles: false });
  imgs[1].dispatchEvent({ type: "error", bubbles: false });

  const notices = wrap.querySelectorAll("div.media-retry");
  assert.equal(notices.length, 1);
  for (const a of wrap.querySelectorAll("a")) {
    assert.equal(a.querySelector(".media-retry"), null);
  }
  assert.equal(document.getElementById("lightbox"), null);
});

test("7. img 'load' and <video> 'canplay' clear .media-retry notice", () => {
  const { hook, document } = createSandbox();
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const mp = hook.normMsg({
    id: "photo-clear-1",
    kind: "photo",
    file_url: "https://photo.zdn.vn/p_clear.jpg",
  }, GROUP_A);
  const a = hook.bubbleBody(mp);
  const box = document.createElement("div");
  box.append(a);
  const img = a.querySelector("img");
  img.dispatchEvent({ type: "error", bubbles: false });
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.ok(box.querySelector("div.media-retry"));
  img.dispatchEvent({ type: "load", bubbles: false });
  assert.equal(box.querySelector("div.media-retry"), null);

  const mv = hook.normMsg({
    id: "vid-clear-1",
    kind: "video",
    file_url: "https://video-stal.dlmd.me/v_clear.mp4",
  }, GROUP_A);
  const wrap = hook.bubbleBody(mv);
  const vid = wrap.querySelector("video");
  vid.load = () => {};
  vid.dispatchEvent({ type: "error", bubbles: false });
  vid.dispatchEvent({ type: "error", bubbles: false });
  assert.ok(wrap.querySelector("div.media-retry"));
  vid.dispatchEvent({ type: "canplay", bubbles: false });
  assert.equal(wrap.querySelector("div.media-retry"), null);
});

test("8. openLightbox #lb-next / #lb-prev reset retriedView/triedThumb/capEl and sanitize thumb", () => {
  const { hook, document } = createSandbox();
  const items = [
    { id: "p1", src: "/api/file/view?thread_type=group&thread_id=g1&msg_id=p1&account=u1", thumb: "javascript:alert(1)", name: "p1.jpg", caption: "", sender: "An", time: "10:00" },
    { id: "p2", src: "/api/file/view?thread_type=group&thread_id=g1&msg_id=p2&account=u1", thumb: "https://cdn.example/t2.jpg", name: "p2.jpg", caption: "Chú thích 2", sender: "Bình", time: "10:01" },
  ];
  hook.openLightbox(items, 0);
  const lb = document.getElementById("lightbox");
  const img = lb.querySelector("img.lb-img");
  const cap = lb.querySelector("div.lb-cap");
  const nextBtn = lb.querySelector("#lb-next");
  const prevBtn = lb.querySelector("#lb-prev");

  // p1 has unsafe thumb -> 1st error retries _r=1, 2nd skips unsafe thumb and shows slow notice
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.src, "/api/file/view?thread_type=group&thread_id=g1&msg_id=p1&account=u1&_r=1");
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.notEqual(img.src, "javascript:alert(1)");
  assert.equal(cap.hidden, false);
  assert.equal(cap.textContent, "Máy chủ Zalo chậm, thử lại");

  // Navigate next -> cap resets to item[1].caption, retriedView & triedThumb reset
  nextBtn.click();
  assert.equal(img.src, "/api/file/view?thread_type=group&thread_id=g1&msg_id=p2&account=u1");
  assert.equal(cap.hidden, false);
  assert.equal(cap.textContent, "Chú thích 2");

  // Item 2 should retry _r=1 and fall back to safe thumb on 2nd error
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.src, "/api/file/view?thread_type=group&thread_id=g1&msg_id=p2&account=u1&_r=1");
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.src, "https://cdn.example/t2.jpg");

  // Navigate prev -> back to item 0, caption cleared and retriedView reset
  prevBtn.click();
  assert.equal(img.src, "/api/file/view?thread_type=group&thread_id=g1&msg_id=p1&account=u1");
  assert.equal(cap.hidden, true);
  assert.equal(cap.textContent, "");
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.src, "/api/file/view?thread_type=group&thread_id=g1&msg_id=p1&account=u1&_r=1");
  hook.closeLightbox();
});

test("9. api() and apiForm() HTTP 504 handling with JSON { error: 'het gio tai tep' } and non-JSON responses", async () => {
  let mode = "json";
  const { hook } = createSandbox({
    fetch: async () => {
      if (mode === "json") {
        return {
          ok: false,
          status: 504,
          json: async () => ({ error: "het gio tai tep", code: "timeout" }),
        };
      }
      return {
        ok: false,
        status: 504,
        json: async () => { throw new SyntaxError("Unexpected token <"); },
      };
    },
  });
  hook.S.uid = ACCOUNT;

  const r1 = await hook.api("/api/test", "GET");
  assert.equal(r1.status, 504);
  assert.equal(r1.error, "Máy chủ Zalo chậm, thử lại");
  assert.equal(r1.code, "timeout");

  const r2 = await hook.apiForm("/api/upload", {});
  assert.equal(r2.status, 504);
  assert.equal(r2.error, "Máy chủ Zalo chậm, thử lại");
  assert.equal(r2.code, "timeout");

  mode = "non-json";
  const r3 = await hook.api("/api/test", "GET");
  assert.equal(r3.status, 504);
  assert.equal(r3.error, "Máy chủ Zalo chậm, thử lại");

  const r4 = await hook.apiForm("/api/upload", {});
  assert.equal(r4.status, 504);
  assert.equal(r4.error, "Máy chủ Zalo chậm, thử lại");
});

const flushMicrotasks = () => new Promise((resolve) => setImmediate(resolve));

test("10. Photo /api/file/view returning 503 on HEAD probe hides img, shows 'Ảnh đang xử lý…', then recovers to 200 with _r=2", async () => {
  let probeCount = 0;
  const timers = [];
  let nextTimerId = 1;
  const clearedIds = new Set();

  const { hook, document } = createSandbox({
    setTimeout: (fn, delay) => {
      const id = nextTimerId++;
      timers.push({ id, fn, delay });
      return id;
    },
    clearTimeout: (id) => { clearedIds.add(id); },
    fetch: async (url, init) => {
      if (String(url).includes("/api/file/view") && init && init.method === "HEAD") {
        probeCount += 1;
        if (probeCount === 1) {
          return {
            ok: false,
            status: 503,
            headers: { get: (k) => (k.toLowerCase() === "retry-after" ? "2" : "") },
            json: async () => ({ code: "media_processing" }),
          };
        }
        return {
          ok: true,
          status: 200,
          headers: { get: (k) => (k.toLowerCase() === "content-type" ? "image/jpeg" : "") },
          json: async () => ({}),
        };
      }
      return { ok: true, status: 200, headers: { get: () => "" }, json: async () => ({ ok: true }) };
    },
  });

  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const m = hook.normMsg({
    id: "photo-503-recover",
    kind: "photo",
    file_url: "https://photo.zdn.vn/proc.jpg",
  }, GROUP_A);

  const a = hook.bubbleBody(m);
  const box = document.createElement("div");
  box.append(a);
  const img = a.querySelector("img");
  const initialSrc = img.getAttribute("src");

  // Error #1 -> _r=1
  img.dispatchEvent({ type: "error", bubbles: false });
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=1`);

  // Error #2 -> .media-retry + HEAD probe
  img.dispatchEvent({ type: "error", bubbles: false });
  await flushMicrotasks();

  assert.equal(probeCount, 1);
  assert.equal(img.hidden, true);
  const notice = box.querySelector("div.media-retry");
  assert.ok(notice);
  assert.equal(notice.classList.contains("media-processing"), true);
  assert.equal(notice.querySelector(".media-retry-text").textContent, "Ảnh đang xử lý…");
  assert.equal(timers.length, 1);
  assert.equal(timers[0].delay, 2000);
  assert.equal(clearedIds.has(timers[0].id), false);

  // Scheduled timer fires -> HEAD probe gets 200 image/jpeg -> restores img and reloads _r=2
  timers[0].fn();
  await flushMicrotasks();

  assert.equal(probeCount, 2);
  assert.equal(img.hidden, false);
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=2`);
  img.dispatchEvent({ type: "load", bubbles: false });
  assert.equal(box.querySelector("div.media-retry"), null);
});

test("11. Photo /api/file/view returning 503 forever bounds retries to 4, shows 'Ảnh đang xử lý', 'Thử lại' resets, and thread switch cancels pending timer", async () => {
  let probeCount = 0;
  const timers = [];
  let nextTimerId = 1;
  const clearedIds = new Set();

  const { hook, document } = createSandbox({
    setTimeout: (fn, delay) => {
      const id = nextTimerId++;
      timers.push({ id, fn, delay });
      return id;
    },
    clearTimeout: (id) => { clearedIds.add(id); },
    fetch: async (url, init) => {
      if (String(url).includes("/api/file/view") && init && init.method === "HEAD") {
        probeCount += 1;
        return {
          ok: false,
          status: 503,
          headers: { get: (k) => (k.toLowerCase() === "retry-after" ? "1" : "") },
          json: async () => ({ code: "media_processing" }),
        };
      }
      return { ok: true, status: 200, headers: { get: () => "" }, json: async () => ({ ok: true }) };
    },
  });

  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;

  const m = hook.normMsg({
    id: "photo-503-forever",
    kind: "photo",
    file_url: "https://photo.zdn.vn/forever.jpg",
  }, GROUP_A);

  const a = hook.bubbleBody(m);
  const box = document.createElement("div");
  box.append(a);
  const img = a.querySelector("img");
  const initialSrc = img.getAttribute("src");

  img.dispatchEvent({ type: "error", bubbles: false });
  img.dispatchEvent({ type: "error", bubbles: false });
  await flushMicrotasks();

  assert.equal(probeCount, 1);
  assert.equal(timers.length, 1);

  for (let i = 0; i < 4; i++) {
    const t = timers[i];
    assert.ok(t, `expected scheduled retry #${i + 1}`);
    t.fn();
    await flushMicrotasks();
  }

  // Bounded at 4 scheduled retries (1 initial probe + 4 timer probes = 5 HEAD requests)
  assert.equal(probeCount, 5);
  assert.equal(timers.length, 4);
  assert.equal(img.hidden, true);
  const notice = box.querySelector("div.media-retry");
  assert.ok(notice);
  assert.equal(notice.querySelector(".media-retry-text").textContent, "Ảnh đang xử lý");

  // Manual click on "Thử lại" restores img and increments _r
  const btn = notice.querySelector("button.media-retry-btn");
  btn.click();
  assert.equal(img.hidden, false);
  assert.equal(box.querySelector("div.media-retry"), null);
  assert.equal(img.getAttribute("src"), `${initialSrc}&_r=2`);

  // Error again schedules a timer; switching thread cancels/aborts pending retry
  img.dispatchEvent({ type: "error", bubbles: false });
  await flushMicrotasks();
  assert.equal(timers.length, 5);
  const pendingTimer = timers[4];
  const probesBeforeSwitch = probeCount;
  hook.S.cur = GROUP_B;
  pendingTimer.fn();
  await flushMicrotasks();
  assert.equal(probeCount, probesBeforeSwitch);
  assert.equal(timers.length, 5);
});

test("12. redownload() and saveToDevice() on 503 media_processing show 'Ảnh đang xử lý' toast; generic 503 preserves original error", async () => {
  let mode = "media_processing";
  const { hook, getEl } = createSandbox({
    fetch: async (url) => {
      const s = String(url);
      if (s.includes("/api/file/redownload") || s.includes("/api/file/view")) {
        return {
          ok: false,
          status: 503,
          json: async () => (mode === "media_processing" ? { code: "media_processing", error: "anh dang xu ly" } : { error: "kho_nhan_tin_chua_san_sang" }),
        };
      }
      if (s.includes("/api/generic503")) {
        return {
          ok: false,
          status: 503,
          json: async () => ({ error: "kho_nhan_tin_chua_san_sang" }),
        };
      }
      return { ok: true, status: 200, json: async () => ({}) };
    },
  });

  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;
  hook.S.desktop = "macos";

  const m = hook.normMsg({
    id: "photo-503-dl",
    kind: "photo",
    file_name: "pic.jpg",
    file_url: "https://photo.zdn.vn/pic.jpg",
  }, GROUP_A);

  await hook.redownload(m);
  const toastEl = getEl("toast");
  assert.equal(toastEl.hidden, false);
  assert.match(toastEl.textContent, /Ảnh đang xử lý/);

  toastEl.textContent = "";
  toastEl.hidden = true;
  await hook.saveToDevice(m);
  assert.equal(toastEl.hidden, false);
  assert.equal(toastEl.textContent, "Ảnh đang xử lý");

  const generic = await hook.api("/api/generic503", "GET");
  assert.equal(generic.error, "kho_nhan_tin_chua_san_sang");
});

test("15/12: video lỗi — máy chủ trả 404/410 ⇒ báo «tệp không còn», ẩn «Thử lại»; 504 ⇒ giữ «chậm, thử lại»", async () => {
  for (const [status, gone] of [[404, true], [410, true], [504, false]]) {
    const heads = [];
    const { hook } = createSandbox({ fetch: async (url, init) => { heads.push([url, init && init.method]); return { status, ok: false, headers: { get: () => "" } }; } });
    hook.S.uid = ACCOUNT;
    hook.S.cur = GROUP_A;
    const m = hook.normMsg({ id: "vid-gone-" + status, kind: "video", file_url: "https://video-stal.dlmd.me/old.mp4", thumb_url: "https://photo.zdn.vn/old_t.jpg" }, GROUP_A);
    const wrap = hook.bubbleBody(m);
    const vid = wrap.querySelector("video");
    vid.load = () => {};
    vid.dispatchEvent({ type: "error", bubbles: false });
    vid.dispatchEvent({ type: "error", bubbles: false });
    const notice = wrap.querySelector("div.media-retry");
    assert.ok(notice);
    await new Promise((r) => setTimeout(r, 20));
    assert.ok(heads.some(([u, meth]) => meth === "HEAD" && /\/api\/file\/view\?/.test(u)), "phải hỏi mã lỗi thật bằng HEAD");
    const btn = notice.querySelector("button.media-retry-btn");
    if (gone) {
      assert.equal(notice.querySelector(".media-retry-text").textContent, hook.MEDIA_GONE_MSG);
      assert.equal(btn.hidden, true);
    } else {
      assert.equal(notice.querySelector(".media-retry-text").textContent, hook.MEDIA_SLOW_MSG);
      assert.notEqual(btn.hidden, true);
    }
  }
  assert.equal(hook0().mediaErrorTextForStatus(200), null);
});
function hook0() { return createSandbox().hook; }

test("15/12: ảnh lỗi — HEAD trả 404 ⇒ báo «tệp không còn», ẩn «Thử lại» (dùng chung bước hỏi sẵn có, không hỏi thêm)", async () => {
  let heads = 0;
  const { hook, document } = createSandbox({ fetch: async (url, init) => { if (init && init.method === "HEAD") heads += 1; return { status: 404, ok: false, headers: { get: () => "" } }; } });
  hook.S.uid = ACCOUNT;
  hook.S.cur = GROUP_A;
  const m = hook.normMsg({ id: "photo-gone-1", kind: "photo", file_url: "https://photo.zdn.vn/old.jpg" }, GROUP_A);
  const a = hook.bubbleBody(m);
  const box = document.createElement("div");
  box.append(a);
  const img = a.querySelector("img");
  img.dispatchEvent({ type: "error", bubbles: false });
  img.dispatchEvent({ type: "error", bubbles: false });
  await new Promise((r) => setTimeout(r, 20));
  const notice = box.querySelector("div.media-retry");
  assert.equal(notice.querySelector(".media-retry-text").textContent, hook.MEDIA_GONE_MSG);
  assert.equal(notice.querySelector("button.media-retry-btn").hidden, true);
  assert.equal(heads, 1);
});
