// Kiểm thử fallback media đồng bộ từ điện thoại (ảnh/video thiếu URL, caption @mention, làm giàu mergeMsgs không nhân đôi)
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

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    let text = "";
    let html = "";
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
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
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
    addEventListener() {},
    removeEventListener() {},
    body: makeEl("body", "body"),
    activeElement: { tagName: "BODY" },
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };

  return { document, getEl };
}

function createSandbox() {
  const { document, getEl } = createMockDom();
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
    EventSource: class { addEventListener() {} removeEventListener() {} close() {} },
    FormData: class { append() {} },
    File: class {},
    Blob: class {},
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8095"); }, {
      createObjectURL: () => "blob:mock",
      revokeObjectURL: () => {},
    }),
    fetch: async () => ({ ok: true, status: 200, json: async () => ({ ok: true }), text: async () => "{}" }),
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

  vm.createContext(sandbox);
  vm.runInContext(appSrc, sandbox);
  assert.ok(hookData, "phải nhận được __ZALO_TEST_HOOK__");

  return { sandbox, hook: hookData, document, getEl };
}

test("1. Ảnh thiếu URL (chỉ có trên điện thoại) dựng thẻ .photo-unavail với icon image và tách tiền tố [Hình ảnh]", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const m = hook.normMsg({
    id: "p-unavail-1",
    kind: "photo",
    sender_id: "200",
    time: 1700000000,
    file_url: null,
    thumb_url: null,
    text: "[Hình ảnh] duma muse...",
  });
  const el = hook.bubbleBody(m);
  const card = el.classList.contains("photo-unavail") ? el : el.querySelector(".photo-unavail");
  assert.ok(card, "phải dựng thẻ .photo-unavail");
  assert.ok(card.classList.contains("filecard") && card.classList.contains("media-unavail"), "phải có .filecard.media-unavail");

  const iconSvg = card.querySelector("svg");
  assert.ok(iconSvg, "phải có SVG icon");
  assert.equal(iconSvg.getAttribute("data-i"), "image", "icon phải là image");
  assert.equal(iconSvg.innerHTML, hook.ICONS.image, "SVG nội dung phải là ICONS.image");
  assert.notEqual(iconSvg.innerHTML, hook.ICONS.file, "không được dùng icon file");
  assert.ok(card.textContent.includes("Ảnh chỉ có trên điện thoại"));

  const capEl = el.querySelector(".photo-cap");
  assert.ok(capEl, "phải hiện .photo-cap cho phần chú thích");
  assert.equal(capEl.textContent, "duma muse...");

  const plain = hook.normMsg({
    id: "p-unavail-2",
    kind: "photo",
    sender_id: "200",
    time: 1700000001,
    file_url: null,
    thumb_url: null,
    text: "[Hình ảnh]",
  });
  const el2 = hook.bubbleBody(plain);
  assert.equal(el2.querySelector(".photo-cap"), null, "text '[Hình ảnh]' thuần không hiện .photo-cap");
});

test("2. Video thiếu URL dựng thẻ .video-unavail với icon video và 'Video chỉ có trên điện thoại'", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const m = hook.normMsg({
    id: "v-unavail-1",
    kind: "video",
    sender_id: "200",
    time: 1700000002,
    file_url: null,
  });
  const el = hook.bubbleBody(m);
  const card = el.querySelector(".video-unavail");
  assert.ok(card, "phải dựng thẻ .video-unavail");
  assert.ok(card.classList.contains("filecard") && card.classList.contains("media-unavail"));

  const iconSvg = card.querySelector("svg");
  assert.ok(iconSvg, "phải có SVG icon");
  assert.equal(iconSvg.getAttribute("data-i"), "video", "icon phải là video");
  assert.equal(iconSvg.innerHTML, hook.ICONS.video);
  assert.ok(card.textContent.includes("Video chỉ có trên điện thoại"));
});

test("3. Ảnh có URL kèm chú thích chứa @Ngô Gia Qui và mentions dựng <img> và nút .mention bấm được trong .photo-cap", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const text = "Gửi @Ngô Gia Qui xem nhé";
  const pos = text.indexOf("@Ngô Gia Qui");
  const m = hook.normMsg({
    id: "p-mention-1",
    kind: "photo",
    sender_id: "200",
    time: 1700000003,
    file_url: "https://photo.zdn.vn/pic.jpg",
    thumb_url: "https://photo.zdn.vn/pic_thumb.jpg",
    text,
    mentions: [{ uid: "8888", pos, len: "@Ngô Gia Qui".length }],
  });
  const el = hook.bubbleBody(m);
  const img = el.querySelector("img.photo");
  assert.ok(img, "phải dựng <img> cho ảnh có URL");
  const cap = el.querySelector(".photo-cap");
  assert.ok(cap, "phải có .photo-cap");
  const mentionBtn = cap.querySelector("button.mention");
  assert.ok(mentionBtn, "phải dựng button.mention bấm được trong .photo-cap");
  assert.equal(mentionBtn.textContent, "@Ngô Gia Qui");
  assert.equal(typeof mentionBtn.listeners.click[0], "function", "nút .mention phải có handler click");
});

test("4. mergeMsgs làm giàu tin cũ thiếu mentions/reply_to/file_url mà không nhân đôi", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const poorOld = {
    id: "m-enrich-1",
    kind: "photo",
    sender_id: "200",
    time: 1700000010,
    text: "Xem nhé @An",
    file_url: "",
    thumb_url: "",
  };
  const richNew = {
    id: "m-enrich-1",
    kind: "photo",
    sender_id: "200",
    time: 1700000010,
    text: "Xem nhé @An",
    file_url: "https://photo.zdn.vn/enriched.jpg",
    thumb_url: "https://photo.zdn.vn/enriched_t.jpg",
    file_name: "enriched.jpg",
    file_size: 4096,
    file_ext: "jpg",
    mentions: [{ uid: "300", pos: 8, len: 3 }],
    reply_to: { id: "m-0", sender: "200", text: "Gốc" },
  };

  assert.equal(hook.mergeMsgs([poorOld], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([richNew], hook.S.cur), true);
  assert.equal(hook.S.msgs.length, 1, "không được nhân đôi tin khi làm giàu");
  const merged = hook.S.msgs[0];
  assert.equal(merged.file_url, "https://photo.zdn.vn/enriched.jpg");
  assert.equal(merged.file_name, "enriched.jpg");
  assert.equal(merged.file_size, 4096);
  assert.equal(merged.file_ext, "jpg");
  assert.deepEqual(merged.mentions, [{ uid: "300", pos: 8, len: 3 }]);
  assert.deepEqual(merged.reply_to, { id: "m-0", sender: "200", text: "Gốc" });

  // Trường hợp tin trước giàu hơn (có localUrl + mentions + reply_to) nhưng thiếu file_url/thumb_url -> nhận được từ m mới và báo changed=true
  hook.S.msgs = [];
  const localMentionFirst = {
    id: "m-enrich-2b",
    kind: "photo",
    sender_id: "200",
    time: 1700000021,
    text: "Chào @Bình",
    localUrl: "blob:local-1",
    mentions: [{ uid: "400", pos: 5, len: 5 }],
    reply_to: { id: "m-orig", text: "Hello" },
  };
  const urlOnlyLater = {
    id: "m-enrich-2b",
    kind: "photo",
    sender_id: "200",
    time: 1700000021,
    text: "Chào @Bình",
    file_url: "https://photo.zdn.vn/2.jpg",
    thumb_url: "https://photo.zdn.vn/2_t.jpg",
  };
  assert.equal(hook.mergeMsgs([localMentionFirst], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([urlOnlyLater], hook.S.cur), true);
  assert.equal(hook.S.msgs.length, 1, "không nhân đôi khi prev thắng richness");
  assert.equal(hook.S.msgs[0].localUrl, "blob:local-1");
  assert.equal(hook.S.msgs[0].file_url, "https://photo.zdn.vn/2.jpg");
  assert.equal(hook.S.msgs[0].thumb_url, "https://photo.zdn.vn/2_t.jpg");
  assert.deepEqual(hook.S.msgs[0].mentions, [{ uid: "400", pos: 5, len: 5 }]);
  assert.deepEqual(hook.S.msgs[0].reply_to, { id: "m-orig", text: "Hello" });
});

test("5. Ảnh thiếu URL có '[Hình ảnh] Chào @Ngô Gia Qui' dịch đúng offset mention không lệch", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const rawText = "[Hình ảnh] Chào @Ngô Gia Qui";
  const pos = rawText.indexOf("Ngô Gia Qui");
  const m = hook.normMsg({
    id: "p-unavail-mention-1",
    kind: "photo",
    sender_id: "200",
    time: 1700000030,
    file_url: null,
    thumb_url: null,
    text: rawText,
    mentions: [{ uid: "8888", pos, len: "Ngô Gia Qui".length }],
  });
  const el = hook.bubbleBody(m);
  const cap = el.querySelector(".photo-cap");
  assert.ok(cap, "phải có .photo-cap");
  assert.equal(cap.textContent, "Chào @Ngô Gia Qui");
  const mentionBtn = cap.querySelector("button.mention");
  assert.ok(mentionBtn, "phải dựng button.mention đúng offset sau khi cắt '[Hình ảnh] '");
  assert.equal(mentionBtn.textContent, "Ngô Gia Qui");
});

test("6. Video, file, voice thiếu URL có file_size / file_name vẫn hiện .media-unavail và thông báo chỉ có trên điện thoại", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const vidEl = hook.bubbleBody(hook.normMsg({
    id: "v-size-unavail",
    kind: "video",
    sender_id: "200",
    time: 1700000040,
    file_url: null,
    file_size: 2048,
  }));
  const vidCard = vidEl.querySelector(".video-unavail");
  assert.ok(vidCard && vidCard.classList.contains("media-unavail"), "video thiếu URL phải có .media-unavail.video-unavail");
  assert.ok(vidCard.textContent.includes("2.0 KB"), "video thiếu URL có file_size=2048 phải hiện dung lượng");
  assert.ok(vidCard.textContent.includes("Video chỉ có trên điện thoại"), "video thiếu URL có file_size vẫn phải hiện trạng thái điện thoại");

  const fileEl = hook.bubbleBody(hook.normMsg({
    id: "f-size-unavail",
    kind: "file",
    sender_id: "200",
    time: 1700000041,
    file_url: null,
    file_name: "tai-lieu.pdf",
    file_size: 2048,
  }));
  assert.ok(fileEl.classList.contains("media-unavail") && fileEl.classList.contains("file-unavail"), "file thiếu URL phải có .media-unavail.file-unavail");
  assert.ok(fileEl.textContent.includes("2.0 KB"), "file thiếu URL có file_size=2048 phải hiện dung lượng");
  assert.ok(fileEl.textContent.includes("Tệp chỉ có trên điện thoại"), "file thiếu URL có file_size vẫn phải hiện trạng thái điện thoại");

  const voiceEl = hook.bubbleBody(hook.normMsg({
    id: "a-name-unavail",
    kind: "voice",
    sender_id: "200",
    time: 1700000042,
    file_url: null,
    file_name: "voice_01.aac",
  }));
  assert.ok(voiceEl.classList.contains("media-unavail") && voiceEl.classList.contains("voice-unavail"), "voice thiếu URL phải có .media-unavail.voice-unavail");
  assert.ok(voiceEl.textContent.includes("voice_01.aac"), "voice thiếu URL phải giữ tên tệp");
  assert.ok(voiceEl.textContent.includes("Tin nhắn thoại chỉ có trên điện thoại"), "voice thiếu URL có file_name vẫn phải hiện trạng thái điện thoại");
});

test("7. Ảnh E2EE thiếu URL dựng thẻ .photo-unavail.media-e2ee, không lặp .photo-cap và vẫn giữ chú thích/@mention riêng", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const e2eeLabel = "Ảnh mã hoá đầu cuối — xem trên điện thoại";
  for (const extra of [{ e2ee: true }, { raw: { isE2EE: 1 } }, { raw: { isE2EE: true } }]) {
    const m = hook.normMsg(Object.assign({
      id: "p-e2ee-1",
      kind: "photo",
      sender_id: "200",
      time: 1700000050,
      file_url: null,
      thumb_url: null,
      text: e2eeLabel,
    }, extra));
    const el = hook.bubbleBody(m);
    const card = el.classList.contains("photo-unavail") ? el : el.querySelector(".photo-unavail");
    assert.ok(card, "phải dựng thẻ .photo-unavail");
    assert.ok(card.classList.contains("filecard") && card.classList.contains("media-unavail") && card.classList.contains("media-e2ee"), "phải có .filecard.media-unavail.photo-unavail.media-e2ee");

    const iconSvg = card.querySelector("svg");
    assert.ok(iconSvg, "phải có SVG icon");
    assert.equal(iconSvg.getAttribute("data-i"), "image", "icon phải là image");
    assert.equal(iconSvg.innerHTML, hook.ICONS.image, "SVG nội dung phải là ICONS.image");
    assert.ok(card.textContent.includes(e2eeLabel), "phải chứa nhãn E2EE");
    assert.ok(card.textContent.includes("Ralo không giải mã được ảnh mã hoá đầu cuối"), "phải chứa mô tả E2EE");
    assert.equal(el.querySelector(".photo-cap"), null, "không được dựng .photo-cap trùng lặp nhãn E2EE");
  }

  const capText = "Ảnh bí mật gửi @Ngô Gia Qui";
  const pos = capText.indexOf("Ngô Gia Qui");
  const mWithCap = hook.normMsg({
    id: "p-e2ee-cap",
    kind: "photo",
    sender_id: "200",
    time: 1700000051,
    file_url: null,
    thumb_url: null,
    e2ee: true,
    text: capText,
    mentions: [{ uid: "8888", pos, len: "Ngô Gia Qui".length }],
  });
  const elWithCap = hook.bubbleBody(mWithCap);
  const cardWithCap = elWithCap.querySelector(".photo-unavail.media-e2ee");
  assert.ok(cardWithCap, "vẫn phải dựng thẻ .photo-unavail.media-e2ee khi có chú thích riêng");
  const cap = elWithCap.querySelector(".photo-cap");
  assert.ok(cap, "phải dựng .photo-cap cho chú thích riêng khác nhãn E2EE");
  assert.equal(cap.textContent, capText);
  const mentionBtn = cap.querySelector("button.mention");
  assert.ok(mentionBtn, "phải dựng button.mention trong .photo-cap");
  assert.equal(mentionBtn.textContent, "Ngô Gia Qui");
});

test("8. mergeMsgs xoá e2ee khi nhận được file_url và thẻ trở thành <img>", () => {
  const { hook } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  // Trường hợp 1: bản e2ee: true trước, sau đó bản có file_url (thắng msgRichness)
  const e2eeMsg = {
    id: "m-e2ee-merge-1",
    kind: "photo",
    sender_id: "200",
    time: 1700000060,
    e2ee: true,
    local_only: true,
    text: "Ảnh mã hoá đầu cuối — xem trên điện thoại",
  };
  const resolvedMsg = {
    id: "m-e2ee-merge-1",
    kind: "photo",
    sender_id: "200",
    time: 1700000060,
    file_url: "https://photo.zdn.vn/decrypted.jpg",
    text: "",
  };

  assert.equal(hook.mergeMsgs([e2eeMsg], hook.S.cur), true);
  assert.ok(hook.bubbleBody(hook.S.msgs[0]).classList.contains("media-e2ee"), "ban đầu phải dựng thẻ .media-e2ee");
  assert.equal(hook.mergeMsgs([resolvedMsg], hook.S.cur), true);
  assert.equal(hook.S.msgs.length, 1);
  assert.equal("e2ee" in hook.S.msgs[0], false, "phải xoá thuộc tính e2ee sau khi có file_url");
  assert.equal("local_only" in hook.S.msgs[0], false, "phải xoá thuộc tính local_only sau khi có file_url");
  const imgEl = hook.bubbleBody(hook.S.msgs[0]);
  assert.ok(imgEl.querySelector("img.photo") || imgEl.tagName === "IMG", "thẻ sau merge có file_url phải trở thành <img>");

  // Trường hợp 2: prev thắng msgRichness (có mentions + reply_to, chưa có file_url/thumb_url)
  hook.S.msgs = [];
  const richPrev = {
    id: "m-e2ee-merge-2",
    kind: "photo",
    sender_id: "200",
    time: 1700000061,
    local_only: true,
    mentions: [{ uid: "300", pos: 0, len: 3 }],
    reply_to: { id: "m-0", text: "Gốc" },
    text: "@An",
  };
  const e2eeUpdate = {
    id: "m-e2ee-merge-2",
    kind: "photo",
    sender_id: "200",
    time: 1700000061,
    e2ee: true,
    text: "@An",
  };
  assert.equal(hook.mergeMsgs([richPrev], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([e2eeUpdate], hook.S.cur), true);
  assert.equal(hook.S.msgs[0].e2ee, true, "prev thắng richness phải nhận e2ee = true khi chưa có file_url/thumb_url");
  assert.equal("local_only" in hook.S.msgs[0], false, "phải xoá local_only khi chuyển sang e2ee");

  // Sau đó có bản localUrl + e2ee (110) thắng file_url (100), file_url vẫn phải xoá e2ee trên prev
  hook.S.msgs = [];
  const e2eeWithLocal = {
    id: "m-e2ee-merge-3",
    kind: "photo",
    sender_id: "200",
    time: 1700000062,
    e2ee: true,
    local_only: true,
    localUrl: "blob:local-e2ee",
    text: "Ảnh mã hoá đầu cuối — xem trên điện thoại",
  };
  const fileUrlOnly = {
    id: "m-e2ee-merge-3",
    kind: "photo",
    sender_id: "200",
    time: 1700000062,
    file_url: "https://photo.zdn.vn/decrypted3.jpg",
    text: "",
  };
  assert.equal(hook.mergeMsgs([e2eeWithLocal], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([fileUrlOnly], hook.S.cur), true);
  assert.equal("e2ee" in hook.S.msgs[0], false, "prev thắng richness vẫn phải xoá e2ee khi nhận file_url");
  assert.equal("local_only" in hook.S.msgs[0], false, "prev thắng richness vẫn phải xoá local_only khi nhận file_url");
  assert.equal(hook.S.msgs[0].file_url, "https://photo.zdn.vn/decrypted3.jpg");
});

test("9. Sticker sao lưu thiếu id dựng .sticker-unavail (không lộ '[Sticker]'), mergeMsgs bản có id nâng cấp thành .sticker-msg/.sticker-bare không nhân đôi", () => {
  const { hook, getEl } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const poorSticker = {
    id: "stk-backup-1",
    kind: "sticker",
    sender_id: "200",
    time: 1700000070,
    text: "[Sticker]",
    sticker: null,
    raw: { msgType: "chat.sticker", content: "[Sticker]" },
  };
  const richSticker = {
    id: "stk-backup-1",
    kind: "sticker",
    sender_id: "200",
    time: 1700000070,
    text: "[Sticker]",
    sticker: { cat_id: "11786", id: "43528", type: 3 },
  };

  assert.equal(hook.mergeMsgs([poorSticker], hook.S.cur), true);
  hook.renderMsgs();
  const msgsBox = getEl("msgs");
  const unavailCard = msgsBox.querySelector(".filecard.media-unavail.sticker-unavail");
  assert.ok(unavailCard, "phải dựng .filecard.media-unavail.sticker-unavail");
  const iconSvg = unavailCard.querySelector("svg");
  assert.ok(iconSvg && iconSvg.getAttribute("data-i") === "sticker", "phải dùng icon sticker");
  assert.ok(unavailCard.textContent.includes("Sticker"));
  assert.ok(unavailCard.textContent.includes("Sticker chỉ có trên điện thoại"));
  assert.equal(msgsBox.textContent.includes("[Sticker]"), false, "không được hiện chữ thô '[Sticker]'");

  assert.equal(hook.mergeMsgs([richSticker], hook.S.cur), true);
  assert.equal(hook.S.msgs.length, 1, "không được nhân đôi tin khi nâng cấp sticker");
  hook.renderMsgs();
  assert.ok(msgsBox.querySelector(".sticker-bare"), "sau mergeMsgs phải dựng .sticker-bare");
  assert.ok(msgsBox.querySelector(".sticker-msg"), "sau mergeMsgs phải dựng .sticker-msg");
  assert.equal(msgsBox.querySelector(".sticker-unavail"), null, "không còn .sticker-unavail sau khi đã có id sticker");
});

test("10. Video sao lưu có đường dẫn content:// dựng .video-unavail với tiêu đề 'Video' (không lộ content://), mergeMsgs bản giàu chuyển thành <video> không nhân đôi", () => {
  const { hook, getEl } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  const poorVideo = {
    id: "vid-backup-1",
    kind: "video",
    sender_id: "200",
    time: 1700000080,
    text: "content://media/external/video/media/16648",
    file_name: "content://media/external/video/media/16648",
    file_size: 14680064,
    file_url: null,
    thumb_url: null,
  };
  const richVideo = {
    id: "vid-backup-1",
    kind: "video",
    sender_id: "200",
    time: 1700000080,
    text: "",
    file_url: "https://video.zdn.vn/clip16648.mp4",
    thumb_url: "https://video.zdn.vn/clip16648_t.jpg",
    file_size: 14680064,
  };

  assert.equal(hook.mergeMsgs([poorVideo], hook.S.cur), true);
  hook.renderMsgs();
  const msgsBox = getEl("msgs");
  const card = msgsBox.querySelector(".video-unavail");
  assert.ok(card, "phải dựng .video-unavail");
  const fname = card.querySelector(".fname");
  assert.ok(fname, "phải có .fname");
  assert.equal(fname.textContent, "Video", "tiêu đề phải là 'Video'");
  assert.equal(fname.textContent.includes("content://"), false, "không được lộ content:// trong .fname");
  assert.equal(msgsBox.querySelector(".photo-cap"), null, "không được hiện content:// trong .photo-cap");
  assert.equal(msgsBox.textContent.includes("content://"), false, "không được lộ content:// trong giao diện");

  assert.equal(hook.mergeMsgs([richVideo], hook.S.cur), true);
  assert.equal(hook.S.msgs.length, 1, "không được nhân đôi tin khi làm giàu video");
  assert.equal((hook.S.msgs[0].text || "").includes("content://"), false, "phải xoá content:// khỏi text");
  assert.equal((hook.S.msgs[0].file_name || "").includes("content://"), false, "phải xoá content:// khỏi file_name");
  hook.renderMsgs();
  const vid = msgsBox.querySelector("video");
  assert.ok(vid, "sau mergeMsgs với file_url/thumb_url phải dựng <video>");
  assert.equal(msgsBox.querySelector(".video-unavail"), null, "không còn .video-unavail sau khi có file_url");
  assert.equal(msgsBox.textContent.includes("content://"), false, "không được lộ content:// sau merge");
});

test("11. Video thiếu URL có text '[Video]' giữ tiêu đề 'Video'; mergeMsgs xoá content:// ngay cả khi dst giữ file_url hoặc src cũng mang content://", () => {
  const { hook, getEl } = createSandbox();
  hook.S.uid = "100";
  hook.S.cur = { id: "g1", type: "group", name: "Nhóm" };

  // 1) Video thiếu URL với text "[Video]" và file_name rỗng -> .fname phải là "Video"
  const unavailPlaceholder = hook.normMsg({
    id: "vid-placeholder-1",
    kind: "video",
    sender_id: "200",
    time: 1700000090,
    text: "[Video]",
    file_name: "",
    file_url: null,
    thumb_url: null,
  });
  const cardEl = hook.bubbleBody(unavailPlaceholder);
  const fname = cardEl.querySelector(".fname");
  assert.ok(fname, "phải dựng .fname cho video thiếu URL");
  assert.equal(fname.textContent, "Video", "video với text '[Video]' phải hiện tiêu đề 'Video', không lộ '[Video]'");
  assert.equal(cardEl.querySelector(".photo-cap"), null, "text '[Video]' không được hiện .photo-cap");

  // 2) mergeMsgs: dst là tin đến giàu hơn sở hữu file_url và vẫn mang content://, trong khi src cũng mang content://
  const prevStale = {
    id: "vid-stale-1",
    kind: "video",
    sender_id: "200",
    time: 1700000091,
    text: "content://media/external/video/media/777",
    file_name: "content://media/external/video/media/777",
    file_url: null,
    thumb_url: null,
  };
  const incomingRicherWithStale = {
    id: "vid-stale-1",
    kind: "video",
    sender_id: "200",
    time: 1700000091,
    text: "content://media/external/video/media/777",
    file_name: "content://media/external/video/media/777",
    file_url: "https://video.zdn.vn/clip777.mp4",
    thumb_url: "https://video.zdn.vn/clip777_t.jpg",
  };
  assert.equal(hook.mergeMsgs([prevStale], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([incomingRicherWithStale], hook.S.cur), true);
  assert.equal(hook.S.msgs.length, 1);
  assert.equal(hook.S.msgs[0].file_name, "", "dst giữ file_url và src mang content:// vẫn phải xoá content:// khỏi file_name");
  assert.equal(hook.S.msgs[0].text, "", "dst giữ file_url và src mang content:// vẫn phải xoá content:// khỏi text");

  // 3) mergeMsgs: prev giàu hơn (đã có file_url + reply_to) nhưng mang content://, nhận src nghèo hơn cũng mang content://
  const prevRichStale = {
    id: "photo-stale-2",
    kind: "photo",
    sender_id: "200",
    time: 1700000092,
    text: "content://media/external/images/media/888",
    file_name: "content://media/external/images/media/888",
    file_url: "https://photo.zdn.vn/pic888.jpg",
    reply_to: { id: "r1", text: "ok" },
  };
  const incomingPoorStale = {
    id: "photo-stale-2",
    kind: "photo",
    sender_id: "200",
    time: 1700000092,
    text: "content://media/external/images/media/888",
    file_name: "content://media/external/images/media/888",
    file_url: null,
  };
  assert.equal(hook.mergeMsgs([prevRichStale], hook.S.cur), true);
  assert.equal(hook.mergeMsgs([incomingPoorStale], hook.S.cur), true);
  const mergedPhoto = hook.S.msgs.find((x) => x.id === "photo-stale-2");
  assert.ok(mergedPhoto, "phải tìm thấy tin photo-stale-2 sau merge");
  assert.equal(mergedPhoto.file_name, "", "prev giàu hơn giữ file_url phải xoá content:// khỏi file_name dù src mang content://");
  assert.equal(mergedPhoto.text, "", "prev giàu hơn giữ file_url phải xoá content:// khỏi text dù src mang content://");

  hook.renderMsgs();
  const msgsBox = getEl("msgs");
  assert.equal(msgsBox.textContent.includes("content://"), false, "giao diện không được lộ content://");
});
