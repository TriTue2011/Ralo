// Kiểm thử 5 lỗi media Zalo – 27/11 trên đường code thật static/zalo/app.js (vm + __ZALO_TEST_HOOK__) + MAU-du-lieu-that-27-11.json:
// 1. Album tự gửi từ MAU.anh_tu_gui: 2 ảnh cùng group_layout_id + 1 ảnh lẻ -> renderMsgs() tạo đúng 2 bong bóng (1 lưới .album.n2 + 1 ảnh lẻ)
// 2. Album 3 ảnh camera HA khác sender_id / extraData-only -> renderMsgs() gom thành 1 lưới .album.n3 (3 ảnh), gid="0" bị loại
// 3. Đột biến album: trả lại lọc sender_id ở albumBody + renderMsgs -> 3 ảnh khác sender bị tách (test đỏ)
// 4. Video nhóm MAU.view_404: preload="metadata" + poster=?thumb=1 (kể cả khi thiếu thumb_url ngoài, có raw.content.thumb); video không thumb không gắn poster; đột biến preload="auto" -> đỏ
// 5. AudioContext: beep() và onMessageEvent() (tab ẩn) không tạo AudioContext trước gesture đầu tiên; sau click/keydown mới tạo & resume(); đột biến bỏ _userGestured -> đỏ

"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const appSrc = fs.readFileSync(appJsPath, "utf8");
const MAU = JSON.parse(fs.readFileSync(path.join(ROOT, "tests", "fixtures", "mau-media-27-11.json"), "utf8"));

function createMockDom() {
  const elements = new Map();
  const docListeners = new Map();

  function makeEl(id, tag = "div", depth = 0) {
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
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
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
      dispatchEvent(e) { for (const fn of listeners[e.type] || []) fn.call(el, e); },
      appendChild(c) {
        if (!c) return c;
        if (c.nodeType === 11) { children.push(...c.children); c.children = []; return c; }
        children.push(c);
        return c;
      },
      insertBefore(c) {
        if (!c) return c;
        if (c.nodeType === 11) { children.unshift(...c.children); c.children = []; return c; }
        children.unshift(c);
        return c;
      },
      get firstChild() { return children[0] || null; },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) { children.push(...c.children); c.children = []; }
          else if (c.nodeType) children.push(c);
          else children.push({ nodeType: 3, textContent: String(c) });
        }
      },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      after() {},
      replaceWith() {},
      remove() {},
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
        const out = [];
        const parts = sel.split(".");
        const tagFilter = parts[0] ? parts[0].toUpperCase() : "";
        const clsFilter = parts.slice(1).filter(Boolean);
        function walk(node) {
          for (const c of node.children || []) {
            if (!c || c.nodeType !== 1) continue;
            const okTag = !tagFilter || c.tagName === tagFilter;
            const okCls = clsFilter.every((cls) => c.classList && c.classList.contains(cls));
            if (okTag && okCls) out.push(c);
            walk(c);
          }
        }
        walk(el);
        return out;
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

  const getEl = (id) => {
    const key = String(id);
    if (!elements.has(key)) elements.set(key, makeEl(key));
    return elements.get(key);
  };

  const document = {
    getElementById: getEl,
    querySelector: (sel) => getEl(sel.replace(/^[#.]/, "")),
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
      for (const entry of list) {
        if (entry.once) {
          docListeners.set(type, (docListeners.get(type) || []).filter((x) => x !== entry));
        }
        entry.fn({ type, target: document.body, key: "", preventDefault() {}, ...evt });
      }
    },
    body: makeEl("body", "body"),
    activeElement: { tagName: "BODY" },
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl, docListeners };
}

function createSandbox(opts = {}) {
  const { document, getEl, docListeners } = createMockDom();
  let hookData = null;

  class FakeImage {
    constructor() {
      this.naturalWidth = 640;
      this.naturalHeight = 480;
    }
  }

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
    innerWidth: 1280,
    innerHeight: 800,
    devicePixelRatio: 1,
    addEventListener() {},
    removeEventListener() {},
    dispatchEvent() { return true; },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    document,
    window: null,
    Image: FakeImage,
    AbortController,
    MutationObserver: class { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class { observe() {} disconnect() {} unobserve() {} },
    Audio: class { play() { return Promise.resolve(); } pause() {} },
    AudioContext: opts.AudioContext || undefined,
    webkitAudioContext: opts.webkitAudioContext || undefined,
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async () => ({
      ok: true,
      status: 200,
      json: async () => ({ ok: true }),
      text: async () => "{}",
    }),
    localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    sessionStorage: { getItem: () => null, setItem() {}, removeItem() {} },
    location: { href: "http://localhost:8095/", origin: "http://localhost:8095", search: "", pathname: "/" },
    navigator: { userAgent: "NodeTest", mediaDevices: null, clipboard: { writeText: async () => {} } },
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

  const src = opts.src || appSrc;
  vm.createContext(sandbox);
  vm.runInContext(src, sandbox);

  return { sandbox, hook: hookData, document, getEl, docListeners };
}

function rowToMsg(row) {
  const r = JSON.parse(row.raw_json);
  return {
    id: row.msg_id,
    client_id: r.client_id,
    global_msg_id: row.global_msg_id || r.global_msg_id || "",
    sender_id: row.sender_id,
    sender_name: r.sender_name || "",
    text: r.text || "",
    time: row.ts,
    kind: r.kind || row.msg_type,
    direction: r.direction || "out",
    is_self: Boolean(r.is_self),
    file_name: r.file_name || "",
    file_size: r.file_size || null,
    file_url: r.file_url || "",
    thumb_url: r.thumb_url || "",
    raw: r.raw || {},
  };
}

// -----------------------------------------------------------------------------
// 1. Dữ liệu thật MAU.anh_tu_gui: album 2 ảnh + 1 ảnh lẻ -> renderMsgs() ra đúng 2 bong bóng
// -----------------------------------------------------------------------------
test("1. Dữ liệu thật MAU.anh_tu_gui: 2 ảnh cùng group_layout_id + 1 ảnh lẻ -> 1 lưới .album.n2 và 1 ảnh lẻ", () => {
  const { hook, getEl } = createSandbox();
  hook.S.uid = "22992<sdt>936";
  hook.S.cur = { id: "61155<sdt>758", type: "user", name: "Peer" };

  const albumRows = MAU.anh_tu_gui.filter((r) => r.msg_id === "8534329628475" || r.msg_id === "8534329632134");
  const singleRow = MAU.anh_tu_gui.find((r) => r.msg_id === "8534228622370");
  assert.equal(albumRows.length, 2);
  assert.ok(singleRow);

  const msgs = [albumRows[0], albumRows[1], singleRow].map(rowToMsg);
  hook.mergeMsgs(msgs);
  hook.renderMsgs();

  const msgsBox = getEl("msgs");
  const bubbles = msgsBox.querySelectorAll("div.msg");
  assert.equal(bubbles.length, 2, "phải dựng 2 bong bóng: 1 lưới album + 1 ảnh lẻ");
  const albums = msgsBox.querySelectorAll("div.album");
  assert.equal(albums.length, 1, "chỉ có 1 lưới .album");
  assert.ok(albums[0].classList.contains("n2"), "2 ảnh cùng gid phải thành .album.n2");
  const albumImgs = albums[0].querySelectorAll("img.photo");
  assert.equal(albumImgs.length, 2, "lưới .album.n2 phải chứa đủ 2 ảnh");
  for (const img of albumImgs) {
    assert.match(img.getAttribute("src"), /\/api\/file\/view\?.*thumb=1.*account=22992/, "ảnh album giữ thumb + account");
  }
});

// -----------------------------------------------------------------------------
// 2. Album 3 ảnh camera HA khác sender_id / extraData-only -> 1 lưới .album.n3
// -----------------------------------------------------------------------------
test("2. Album 3 ảnh camera HA khác sender_id và extraData-only -> renderMsgs() gom 1 lưới .album.n3; gid=0 bị loại", () => {
  const { hook, getEl } = createSandbox();
  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "7500000000000006113", type: "group", name: "Camera" };

  const GID = "1795753504835";
  const m1 = {
    id: "cam-1",
    kind: "photo",
    direction: "out",
    is_self: true,
    sender_id: "9100000000000002936",
    time: 1795753504,
    file_url: "https://photo-stal-14.zdn.vn/1.jpg",
    raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 0, total_item_in_group: 3, is_group_layout: 1 }) } },
  };
  const m2 = {
    id: "cam-2",
    kind: "photo",
    direction: "out",
    is_self: true,
    sender_id: "me",
    time: 1795753505,
    file_url: "https://photo-stal-14.zdn.vn/2.jpg",
    raw: { content: { params: { group_layout_id: GID, id_in_group: 1, total_item_in_group: 3, is_group_layout: 1 } } },
  };
  const m3 = {
    id: "cam-3",
    kind: "photo",
    direction: "out",
    is_self: true,
    sender_id: "9100000000000002936-device2",
    time: 1795753506,
    file_url: "https://photo-stal-14.zdn.vn/3.jpg",
    raw: {
      content: { params: null },
      extraData: JSON.stringify({ groupMediaMsg: { groupLayoutId: GID } }),
    },
  };

  assert.equal(hook.albumOf({ raw: { content: { params: JSON.stringify({ group_layout_id: "0", total_item_in_group: 2 }) } } }), null);
  hook.mergeMsgs([m1, m2, m3]);
  hook.renderMsgs();

  const msgsBox = getEl("msgs");
  const bubbles = msgsBox.querySelectorAll("div.msg");
  assert.equal(bubbles.length, 1, "3 ảnh cùng gid phải gom thành 1 bong bóng duy nhất");
  const album = msgsBox.querySelector("div.album");
  assert.ok(album && album.classList.contains("n3"), "phải có lớp .album.n3");
  assert.equal(album.querySelectorAll("img.photo").length, 3, "lưới .album.n3 phải có đủ 3 ảnh");
});

// -----------------------------------------------------------------------------
// 3. Đột biến album: trả lại lọc sender_id cũ ở albumBody + renderMsgs -> đỏ
// -----------------------------------------------------------------------------
test("3. Đột biến album: lọc lại theo sender_id -> 3 ảnh khác sender bị tách bong bóng (đỏ)", () => {
  let mutatedSrc = appSrc.replace(
    "const mates = S.msgs.filter((x) => x._album && x._album.gid === m._album.gid && !S.deleted.has(x._id) && !S.recalled.has(x._id)).sort((a, b) => (a._album.idx - b._album.idx) || (a._t - b._t));",
    "const mates = S.msgs.filter((x) => x._album && x._album.gid === m._album.gid && x.sender_id === m.sender_id && !S.deleted.has(x._id) && !S.recalled.has(x._id)).sort((a, b) => (a._album.idx - b._album.idx) || (a._t - b._t));"
  );
  mutatedSrc = mutatedSrc.replace(
    "if (m._album) { const key = m._album.gid; if (albumDone.has(key)) continue; albumDone.add(key); }",
    "if (m._album) { const key = m.sender_id + \"|\" + m._album.gid; if (albumDone.has(key)) continue; albumDone.add(key); }"
  );
  assert.notEqual(mutatedSrc, appSrc, "phải tạo được bản đột biến album");

  const { hook, getEl } = createSandbox({ src: mutatedSrc });
  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "7500000000000006113", type: "group" };

  const GID = "1795753504835";
  hook.mergeMsgs([
    { id: "a1", kind: "photo", sender_id: "9100000000000002936", time: 1, file_url: "https://x/1.jpg", raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 0, total_item_in_group: 3 }) } } },
    { id: "a2", kind: "photo", sender_id: "me", time: 2, file_url: "https://x/2.jpg", raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 1, total_item_in_group: 3 }) } } },
    { id: "a3", kind: "photo", sender_id: "9100000000000002936-dev2", time: 3, file_url: "https://x/3.jpg", raw: { content: { params: JSON.stringify({ group_layout_id: GID, id_in_group: 2, total_item_in_group: 3 }) } } },
  ]);
  hook.renderMsgs();

  const bubbles = getEl("msgs").querySelectorAll("div.msg");
  assert.equal(bubbles.length, 3, "bản đột biến tách thành 3 bong bóng rời (khiến test gom 1 lưới bị đỏ)");
});

// -----------------------------------------------------------------------------
// 4. Video MAU.view_404: preload="metadata" + poster=?thumb=1; video không thumb không gắn poster
// -----------------------------------------------------------------------------
test("4. Video MAU.view_404: preload=metadata + poster=?thumb=1; không thumb không gắn poster; đột biến preload=auto -> đỏ", () => {
  const { hook } = createSandbox();
  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "7500000000000006113", type: "group" };

  for (const row of MAU.view_404) {
    const m = hook.normMsg(rowToMsg(row));
    const dom = hook.bubbleBody(m);
    const vid = dom.querySelector("video");
    assert.ok(vid, `tin ${row.msg_id} phải vẽ <video>`);
    assert.equal(vid.getAttribute("preload"), "metadata");
    // Như app Zalo (13/12): chưa phát thì ảnh bìa + nút ▶, chưa hiện thanh điều khiển; bấm ▶ thì phát và hiện điều khiển.
    assert.notEqual(vid.controls, true);
    const vplay = dom.querySelector(".vid-play");
    assert.ok(vplay, "phải có nút ▶ phát video");
    vplay.dispatchEvent({ type: "click" });
    assert.equal(vid.controls, true);
    assert.match(vid.getAttribute("src"), new RegExp(`/api/file/view\\?.*msg_id=${row.msg_id}.*account=9100000000000002936`));
    assert.match(vid.getAttribute("poster"), new RegExp(`/api/file/view\\?.*msg_id=${row.msg_id}.*thumb=1.*account=9100000000000002936`));
  }

  const noThumbMsg = hook.normMsg({
    id: "vid-no-thumb",
    kind: "file",
    file_name: "clip.mp4",
    file_url: "https://fg41.dlfl.vn/clip.mp4",
  });
  const noThumbVid = hook.bubbleBody(noThumbMsg).querySelector("video");
  assert.ok(noThumbVid);
  assert.equal(noThumbVid.getAttribute("preload"), "metadata");
  assert.equal(noThumbVid.hasAttribute("poster"), false, "video không có thumb thì không gắn poster");

  const mutatedSrc = appSrc.replace('preload: "metadata", playsinline: true', 'preload: "auto", playsinline: true');
  assert.notEqual(mutatedSrc, appSrc);
  const { hook: mutatedHook } = createSandbox({ src: mutatedSrc });
  mutatedHook.S.uid = "9100000000000002936";
  mutatedHook.S.cur = { id: "7500000000000006113", type: "group" };
  const mutatedVid = mutatedHook.bubbleBody(mutatedHook.normMsg(rowToMsg(MAU.view_404[0]))).querySelector("video");
  assert.notEqual(mutatedVid.getAttribute("preload"), "metadata", "đột biến bỏ preload=metadata khiến kiểm thử đỏ");
});

// -----------------------------------------------------------------------------
// 5. AudioContext: chỉ tạo/resume sau click hoặc keydown đầu tiên trên đường code thật
// -----------------------------------------------------------------------------
test("5. AudioContext: không tạo trước gesture đầu tiên; click/keydown mở khoá + resume() khi suspended; đột biến -> đỏ", () => {
  function makeSpyAudio() {
    let created = 0;
    let resumed = 0;
    let state = "running";
    class FakeAudioCtx {
      constructor() { created += 1; }
      get state() { return state; }
      resume() { resumed += 1; state = "running"; return Promise.resolve(); }
      createOscillator() { return { connect() {}, frequency: { value: 0 }, start() {}, stop() {} }; }
      createGain() { return { connect() {}, gain: { value: 0 } }; }
      get destination() { return {}; }
      get currentTime() { return 0; }
    }
    return {
      FakeAudioCtx,
      setState(s) { state = s; },
      counts() { return { created, resumed }; },
    };
  }

  for (const gesture of ["click", "keydown"]) {
    const spy = makeSpyAudio();
    const { hook, document } = createSandbox({ AudioContext: spy.FakeAudioCtx });
    hook.S.uid = "9100000000000002936";
    hook.S.sound = true;
    document.hidden = true;

    hook.beep();
    hook.onMessageEvent({
      thread_type: "user",
      thread_id: "peer-1",
      msg: { id: "m-in", sender_id: "peer-1", text: "xin chao", time: 1795753504, kind: "text", direction: "in" },
    });
    assert.equal(spy.counts().created, 0, `chưa có ${gesture} thì không được tạo AudioContext`);

    document.dispatchDocEvent(gesture);
    hook.beep();
    assert.equal(spy.counts().created, 1, `sau ${gesture} đầu tiên mới tạo AudioContext`);

    spy.setState("suspended");
    hook.beep();
    assert.equal(spy.counts().resumed, 1, "AudioContext ở trạng thái suspended phải gọi resume()");
  }

  const mutatedSrc = appSrc.replace("if (!_userGestured) return;", "/* bỏ chắn gesture */");
  assert.notEqual(mutatedSrc, appSrc);
  const spyMut = makeSpyAudio();
  const { hook: mutatedHook } = createSandbox({ src: mutatedSrc, AudioContext: spyMut.FakeAudioCtx });
  mutatedHook.S.sound = true;
  mutatedHook.beep();
  assert.equal(spyMut.counts().created, 1, "đột biến bỏ _userGestured tạo AudioContext ngay trước gesture (đỏ)");
});
