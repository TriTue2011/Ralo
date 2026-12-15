const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJsPath = path.join(ROOT, "static", "zalo", "app.js");
const appCssPath = path.join(ROOT, "static", "zalo", "app.css");
const indexHtmlPath = path.join(ROOT, "static", "zalo", "index.html");

function createMockDom() {
  const elements = new Map();
  const makeEl = (id, tag = "div", depth = 0) => {
    let text = "";
    let html = "";
    const el = {
      id,
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: {},
      dataset: {},
      children: [],
      listeners: {},
      firstChild: null,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      value: "",
      checked: false,
      disabled: false,
      hidden: false,
      className: "",
      src: "",
      href: "",
      type: "",
      placeholder: "",
      classList: {
        _set: new Set(),
        add(...xs) { xs.forEach((x) => this._set.add(x)); },
        remove(...xs) { xs.forEach((x) => this._set.delete(x)); },
        toggle(x, f) { if (f === undefined) { if (this._set.has(x)) this._set.delete(x); else this._set.add(x); } else if (f) this._set.add(x); else this._set.delete(x); },
        contains(x) { return this._set.has(x); },
      },
      addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { this.listeners[t] = (this.listeners[t] || []).filter((f) => f !== fn); },
      appendChild(c) {
        if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; return c; }
        this.children.push(c); return c;
      },
      insertBefore(c) { this.children.unshift(c); return c; },
      append(...cs) {
        for (const c of cs) {
          if (c && c.nodeType === 11) { this.children.push(...c.children); c.children = []; }
          else this.children.push(c);
        }
      },
      replaceChildren(...cs) { this.children = []; this.append(...cs); },
      replaceWith() {},
      remove() {},
      focus() {},
      blur() {},
      click() { for (const fn of this.listeners.click || []) fn({ currentTarget: this, target: this, preventDefault() {} }); },
      scrollIntoView() {},
      setAttribute(k, v) { this[k] = (v === "" || v === true) ? true : v; },
      getAttribute(k) { return this[k] ?? null; },
      hasAttribute(k) { return k in this; },
      removeAttribute(k) { delete this[k]; },
      closest(sel) {
        if (sel === ".msg" || sel === "div") return this;
        return null;
      },
      querySelector(sel) {
        return findTag(this, sel.toUpperCase());
      },
      querySelectorAll() { return []; },
      getElementsByTagName() { return []; },
      get textContent() { return text; },
      set textContent(v) { text = String(v ?? ""); },
      get innerHTML() { return html; },
      set innerHTML(v) { html = String(v ?? ""); },
      get innerText() { return text; },
      set innerText(v) { text = String(v ?? ""); },
      get scrollHeight() { return 0; },
      get scrollTop() { return 0; },
      set scrollTop(_) {},
      get clientHeight() { return 0; },
    };
    return el;
  };

  const getEl = (id) => {
    if (!elements.has(id)) elements.set(id, makeEl(id));
    return elements.get(id);
  };

  const document = {
    getElementById: (id) => getEl(String(id)),
    querySelector: (sel) => getEl(sel.replace(/^[#.]/, "")),
    querySelectorAll: () => [],
    createElement: (tag) => makeEl("", tag),
    createDocumentFragment: () => makeEl("", "#fragment"),
    createElementNS: (_ns, tag) => makeEl("", tag),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t ?? "") }),
    addEventListener() {},
    removeEventListener() {},
    body: makeEl("body", "body"),
    documentElement: makeEl("html", "html"),
    title: "",
    cookie: "",
    hidden: false,
  };

  return { elements, getEl, document };
}

function findTag(node, tagName) {
  if (!node || typeof node !== "object") return null;
  if (node.tagName === tagName) return node;
  for (const child of node.children || []) {
    const found = findTag(child, tagName);
    if (found) return found;
  }
  return null;
}

function hasClass(node, className) {
  if (!node || typeof node !== "object") return false;
  if (node.className === className || (node.classList && node.classList.contains(className))) return true;
  for (const child of node.children || []) {
    if (hasClass(child, className)) return true;
  }
  return false;
}

function createSandbox(customAppJsSrc, fetchHandler) {
  const { elements, getEl, document } = createMockDom();
  let hookData = null;

  class FakeFormData {
    constructor() {
      this.entries = [];
    }
    append(key, val, filename) {
      this.entries.push({ key, val, filename });
    }
    get(key) {
      const item = this.entries.find((e) => e.key === key);
      return item ? item.val : null;
    }
  }

  class FakeFile {
    constructor(bits, name, opts = {}) {
      this.bits = bits;
      this.name = name;
      this.type = opts.type || "";
    }
  }

  class FakeImage {
    constructor() {
      this.naturalWidth = 640;
      this.naturalHeight = 480;
      setTimeout(() => { if (this.onload) this.onload(); }, 0);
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
    MutationObserver: class FakeMutationObserver { observe() {} disconnect() {} takeRecords() { return []; } },
    ResizeObserver: class FakeResizeObserver { observe() {} disconnect() {} unobserve() {} },
    IntersectionObserver: class FakeIntersectionObserver { observe() {} disconnect() {} unobserve() {} },
    Audio: class FakeAudio { play() { return Promise.resolve(); } pause() {} },
    EventSource: class FakeEventSource { addEventListener() {} removeEventListener() {} close() {} },
    FormData: FakeFormData,
    File: FakeFile,
    Blob: class FakeBlob { constructor(p, o) { this.parts = p; this.type = o?.type || ""; } },
    URL: Object.assign(function FakeURL(u, b) { return new URL(u, b || "http://localhost:8080"); }, {
      createObjectURL: (f) => "blob:mock-" + (f?.name || "file"),
      revokeObjectURL: () => {},
    }),
    fetch: fetchHandler || (async () => ({
      ok: true,
      status: 200,
      json: async () => ({ ok: true, message: { id: "m-sent", file_name: "sent.mp4" } }),
      text: async () => "{}",
    })),
    localStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    sessionStorage: { getItem: () => null, setItem: () => {}, removeItem: () => {} },
    location: { href: "http://localhost:8080/", origin: "http://localhost:8080", search: "", pathname: "/" },
    navigator: {
      userAgent: "NodeTest",
      mediaDevices: { getUserMedia: async () => ({ getTracks: () => [] }) },
      clipboard: { writeText: async () => {} },
    },
    performance: { now: () => Date.now() },
    open: () => {},
    close: () => {},
    confirm: () => true,
    alert: () => {},
    prompt: () => "",
    __ZALO_TEST_HOOK__: (data) => { hookData = data; },
  };
  sandbox.window = sandbox;
  sandbox.self = sandbox;
  sandbox.globalThis = sandbox;

  const src = customAppJsSrc || fs.readFileSync(appJsPath, "utf8");
  vm.createContext(sandbox);
  vm.runInContext(src, sandbox);

  return { sandbox, hook: hookData, elements, getEl };
}

// -----------------------------------------------------------------------------------------
// 1. Kiểm tra HTML và CSS
// -----------------------------------------------------------------------------------------
test("1. Nút ảnh nhận cả video (accept=image/*,video/*) và đổi nhãn/tooltip Ảnh/Video", () => {
  const html = fs.readFileSync(indexHtmlPath, "utf8");
  assert.match(
    html,
    /<input[^>]+id="img-in"[^>]+accept="image\/\*,video\/\*"[^>]*>/,
    "input #img-in phải có accept=\"image/*,video/*\""
  );
  assert.match(
    html,
    /<button[^>]+id="btn-img"[^>]+aria-label="Ảnh\/Video"[^>]+title="Ảnh\/Video"[^>]*>/,
    "nút #btn-img phải có aria-label=\"Ảnh/Video\" và title=\"Ảnh/Video\""
  );

  const css = fs.readFileSync(appCssPath, "utf8");
  assert.match(
    css,
    /\.tray-item\s+img\s*,\s*\.tray-item\s+video\s*\{/,
    "CSS phải tạo kiểu cho cả .tray-item img và .tray-item video"
  );
});

// -----------------------------------------------------------------------------------------
// 2. Khay chờ gửi: thẻ <video> muted, không tự phát
// -----------------------------------------------------------------------------------------
test("2. Khay chờ gửi hiện thẻ <video> muted không tự phát cho video thay vì biểu tượng tệp", () => {
  const { hook, getEl } = createSandbox();
  assert.ok(hook, "không lấy được __ZALO_TEST_HOOK__");

  const tray = getEl("attach-tray");
  hook.S.cur = { id: "thread1", type: "user" };

  const videoFile = { name: "demo.mp4", type: "video/mp4" };
  const zipFile = { name: "doc.zip", type: "application/zip" };
  const imgFile = { name: "pic.jpg", type: "image/jpeg" };

  hook.S.pending = [videoFile, zipFile, imgFile];
  hook.renderTray();

  assert.equal(tray.hidden, false, "khay tệp phải hiển thị khi có pending");
  assert.equal(tray.children.length, 4, "khay tệp phải chứa 3 item + 1 hint");

  // Item 0: videoFile -> phải vẽ <video>
  const item0 = tray.children[0];
  const videoEl = findTag(item0, "VIDEO");
  assert.ok(videoEl, "item video trong khay phải có thẻ VIDEO");
  assert.equal(videoEl.muted, true, "thẻ video trong khay phải có muted=true");
  assert.equal(videoEl.autoplay, undefined, "thẻ video không được tự phát (autoplay=false/undefined)");
  assert.match(videoEl.src, /^blob:mock/, "thẻ video phải có src từ ObjectURL");

  // Item 1: zipFile -> phải vẽ thẻ tệp (.tray-file), không có VIDEO
  const item1 = tray.children[1];
  assert.equal(findTag(item1, "VIDEO"), null, "tệp .zip không được vẽ thẻ VIDEO");
  assert.ok(hasClass(item1, "tray-file"), "tệp .zip phải vẽ biểu tượng thẻ tệp");

  // Item 2: imgFile -> phải vẽ <img>
  const item2 = tray.children[2];
  const imgEl = findTag(item2, "IMG");
  assert.ok(imgEl, "item ảnh phải vẽ thẻ IMG");
});

// -----------------------------------------------------------------------------------------
// 3. Chọn/gửi tệp a.mp4 -> Form gửi có tệp đúng tên đuôi và kind=video
// -----------------------------------------------------------------------------------------
test("3. Chọn/gửi tệp a.mp4 thì form gửi có tệp đúng tên đuôi và kind=video; chú thích gửi cùng", async () => {
  const sentForms = [];
  const fakeFetch = async (url, opts) => {
    if (opts && opts.body) sentForms.push({ url, form: opts.body });
    return {
      ok: true,
      status: 200,
      json: async () => ({ ok: true, message: { id: "msg-123", file_name: "a.mp4", file_url: "https://dlfl.vn/a.mp4" } }),
    };
  };

  const { hook } = createSandbox(null, fakeFetch);
  hook.S.cur = { id: "user123", type: "user" };

  const file = { name: "a.mp4", type: "video/mp4" };
  await hook.sendFiles([file], "chú thích video");

  assert.equal(sentForms.length, 1, "phải gửi 1 yêu cầu /sendfile");
  const form = sentForms[0].form;

  // Kiểm tra các trường trong FormData
  assert.equal(form.get("kind"), "video", "form kind phải là video");
  assert.equal(form.get("desc"), "chú thích video", "form desc phải chứa chú thích của video đơn");

  const fileEntry = form.entries.find((e) => e.key === "file");
  assert.ok(fileEntry, "form phải chứa trường 'file'");
  assert.equal(fileEntry.filename, "a.mp4", "tên tệp gửi phải đúng đuôi .mp4");

  // Test video không có đuôi (vd. từ clipboard dán: name="blob", type="video/mp4")
  sentForms.length = 0;
  const pastedFile = { name: "blob", type: "video/mp4" };
  await hook.sendFiles([pastedFile], "");
  assert.equal(sentForms.length, 1);
  const pastedFileEntry = sentForms[0].form.entries.find((e) => e.key === "file");
  assert.equal(pastedFileEntry.filename, "blob.mp4", "phải tự gắn đuôi .mp4 cho video dán từ clipboard");
});

// -----------------------------------------------------------------------------------------
// 4. Hiển thị tin: kind=file nhưng tên đuôi video và có file_url => vẽ <video>
//                  kind=file nhưng .zip => vẽ filecard (thẻ tệp)
//                  URL phải có ?account= qua withAcct
// -----------------------------------------------------------------------------------------
test("4. Hiển thị tin: tin kind=file tên đuôi .mp4 và có file_url vẽ <video>, tin .zip vẫn thẻ tệp", () => {
  const { hook } = createSandbox();
  hook.S.uid = "9100000000000002936";
  hook.S.cur = { id: "group789", type: "group" };

  // 4.1. Tin kind=file nhưng tên đuôi .mp4 có file_url
  const videoMsg = {
    _id: "m_vid1",
    kind: "file",
    file_name: "go2rtc_phong_khach_video.mp4",
    file_url: "https://dlfl.vn/video.mp4",
  };
  const videoDom = hook.bubbleBody(videoMsg);
  const videoTag = findTag(videoDom, "VIDEO");
  assert.ok(videoTag, "tin kind=file có đuôi .mp4 và file_url PHẢI vẽ thẻ <video>");
  assert.equal(videoTag.className, "vid");
  // Như app Zalo (13/12): thanh điều khiển chỉ hiện sau khi bấm ▶ (.vid-play).
  assert.notEqual(videoTag.controls, true);
  // Kiểm tra URL đi qua withAcct (chứa ?account= hoặc &account=)
  assert.match(videoTag.src, /[?&]account=9100000000000002936(&|$)/, "src video phải có ?account=");

  // 4.2. Tin kind=file đuôi .zip
  const zipMsg = {
    _id: "m_zip1",
    kind: "file",
    file_name: "tai_lieu.zip",
    file_url: "https://dlfl.vn/tai_lieu.zip",
  };
  const zipDom = hook.bubbleBody(zipMsg);
  const zipVideoTag = findTag(zipDom, "VIDEO");
  assert.equal(zipVideoTag, null, "tin .zip KHÔNG được vẽ thẻ <video>");
  assert.ok(hasClass(zipDom, "filecard"), "tin .zip PHẢI vẽ thẻ tệp (.filecard)");

  // 4.3. Tin kind=video thông thường
  const regularVideo = {
    _id: "m_vid2",
    kind: "video",
    file_name: "clip.mp4",
    file_url: "https://dlfl.vn/clip.mp4",
    text: "chú thích video",
  };
  const regDom = hook.bubbleBody(regularVideo);
  assert.ok(findTag(regDom, "VIDEO"), "tin kind=video phải vẽ thẻ <video>");
});

// -----------------------------------------------------------------------------------------
// 5. Đột biến: Bỏ nhánh (3) nhận diện kind=file có đuôi video => ĐỎ
// -----------------------------------------------------------------------------------------
test("5. Đột biến: Bỏ nhánh (3) nhận diện kind=file video khiến kiểm thử hiển thị video đỏ (thất bại)", () => {
  const originalSrc = fs.readFileSync(appJsPath, "utf8");

  // Mô phỏng đột biến: loại bỏ nhánh (3) trong isVideoMsg (chỉ chấp nhận m.kind === "video")
  const mutatedTarget = "const isVideoMsg = (m) => Boolean(m && (m.kind === \"video\" || (m.kind === \"file\" && (VIDEO_EXT.test(m.file_name || \"\") || VIDEO_EXT.test(m.text || \"\") || VIDEO_EXT.test(m.file_url || \"\")) && Boolean(m.file_url))));";
  assert.ok(originalSrc.includes(mutatedTarget), "không tìm thấy dòng isVideoMsg cần đột biến trong app.js");

  const mutatedSrc = originalSrc.replace(
    mutatedTarget,
    "const isVideoMsg = (m) => Boolean(m && m.kind === \"video\");" // BỎ nhánh kind === "file"
  );

  const { hook: mutatedHook } = createSandbox(mutatedSrc);
  mutatedHook.S.uid = "9100000000000002936";
  mutatedHook.S.cur = { id: "group789", type: "group" };

  const testFileMsg = {
    _id: "m_mut1",
    kind: "file",
    file_name: "go2rtc_phong_khach_video.mp4",
    file_url: "https://dlfl.vn/video.mp4",
  };

  // Với mã bị đột biến (bỏ nhánh 3), hàm bubbleBody sẽ KHÔNG vẽ thẻ <video> mà vẽ .filecard
  const mutatedDom = mutatedHook.bubbleBody(testFileMsg);
  const mutatedVideoTag = findTag(mutatedDom, "VIDEO");

  // Kiểm tra chứng minh đột biến làm đỏ (thất bại nếu kỳ vọng videoTag tồn tại)
  assert.equal(
    mutatedVideoTag,
    null,
    "Khi bỏ nhánh (3), tin kind=file đuôi .mp4 không thể vẽ <video> (đã biến thành filecard -> ĐỎ kỳ vọng video)"
  );
  assert.ok(
    hasClass(mutatedDom, "filecard"),
    "Khi bỏ nhánh (3), tin kind=file bị rơi về thẻ tệp (.filecard) như trước khi sửa"
  );
});
