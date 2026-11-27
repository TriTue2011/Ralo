// Kiểm chứng tính năng hiển thị và chuyển đổi chế độ lưu local/stream trong cài đặt Zalo
const fs = require("node:fs");
const assert = require("node:assert/strict");

const root = `${__dirname}/..`;
const app = fs.readFileSync(`${root}/static/zalo/app.js`, "utf8");

const hs = app.indexOf("function h(tag, props, ...kids)"), he = app.indexOf("\n}\n", hs) + 3;
const fs_ = app.indexOf("function fmtSize"), fe = app.indexOf("\n", fs_);
const ss = app.indexOf("const section = (id, title"), se = app.indexOf("\n", ss);
const ds = app.indexOf("// Dữ liệu và tự xóa:"), de = app.indexOf("\n}\n", app.indexOf("async function setData()")) + 3;

assert.ok(hs > 0 && fs_ > 0 && ss > 0 && ds > 0 && de > ds, "không trích được mã màn Dữ liệu");

class Element {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.children = [];
    this.attributes = {};
    this.listeners = {};
    this.style = {};
    this._value = "";
    this.checked = false;
    this.disabled = false;
    this.nodeType = 1;
  }
  setAttribute(k, v) { this.attributes[k] = String(v); if (k === "id") this.id = v; }
  getAttribute(k) { return this.attributes[k]; }
  set className(v) { this.attributes["class"] = v; }
  get className() { return this.attributes["class"] || ""; }
  set value(v) { this._value = String(v); }
  get value() { return this._value; }
  set textContent(v) { this._text = String(v); this.children = [new TextNode(v)]; }
  get textContent() { return this.children.map(c => c.textContent || "").join(""); }
  append(...nodes) {
    for (const n of nodes) {
      if (n) {
        if (!n.nodeType) this.children.push(new TextNode(String(n)));
        else this.children.push(n);
        if (this.tagName === "SELECT" && n.attributes && "selected" in n.attributes) {
          this._value = n.attributes.value || "";
        }
      }
    }
  }
  replaceChildren(...nodes) {
    this.children = [];
    this.append(...nodes);
  }
  addEventListener(evt, fn) {
    if (!this.listeners[evt]) this.listeners[evt] = [];
    this.listeners[evt].push(fn);
  }
  dispatchEvent(evt) {
    const list = this.listeners[evt.type] || [];
    for (const fn of list) fn.call(this, evt);
  }
  click() {
    this.dispatchEvent(new Event("click"));
  }
}
class TextNode {
  constructor(text) { this.nodeType = 3; this.textContent = String(text); }
}
class Event {
  constructor(type) { this.type = type; }
}

const elementsById = new Map();
const origCreateElement = (tag) => {
  const el = new Element(tag);
  const origSetAttr = el.setAttribute.bind(el);
  el.setAttribute = (k, v) => {
    origSetAttr(k, v);
    if (k === "id") elementsById.set(v, el);
  };
  return el;
};

const dom = {
  createElement: origCreateElement,
  createTextNode: (t) => new TextNode(t),
  getElementById: (id) => elementsById.get(id),
  body: new Element("body")
};

global.document = dom;
global.Event = Event;
global.window = global;
global.S = { cur: null, convs: [] };

const code = `
  var $ = (id) => document.getElementById(id); var svg = () => document.createElement("span");
  window.sent = []; window.answer = true; window.failNext = false;
  window.confirm = () => window.answer;
  var api = async (url, method, body) => {
    if (method === "POST") {
      window.sent.push({ url, body });
      if (window.failNext) { window.failNext = false; return { error: "loi_gia" }; }
      return { ok: true };
    }
    return { settings: { messages_days: 365, max_per_thread: 20000, files_days: 30, sync_days: 7, mode: "local", stream_ttl_s: 600, auto_photo: false, max_cache_mb: 0 }, usage: { messages: 3, threads: 1, messages_bytes: 10, files_bytes: 2048 } };
  };
` + app.slice(hs, he) + "\n" + app.slice(fs_, fe) + "\n" + app.slice(ss, se) + "\n" + app.slice(ds, de) + `
;window.go = async () => { const el = await setData(); document.body.append(el); };
`;

eval(code);

(async () => {
  await window.go();

  // 1. Khởi tạo: mode mặc định local
  assert.equal(document.getElementById("ret-mode").value, "local");
  assert.equal(document.getElementById("ret-auto-photo").disabled, false);
  assert.equal(document.getElementById("ret-mode-badge").textContent, "Lưu cục bộ");
  assert.ok(document.getElementById("ret-mode-badge").className.includes("ok"));
  assert.equal(document.getElementById("ret-mode-switch").textContent, "Chuyển sang Truyền trực tuyến");
  assert.ok(document.getElementById("ret-mode-desc").textContent.includes("Tự động tải"));

  // 2. Chủ máy 26/11: «chuyển là chuyển luôn» — KHÔNG hỏi xác nhận; dù confirm() trả false vẫn gửi ngay.
  window.answer = false;
  const m = document.getElementById("ret-mode");
  m.value = "stream";
  m.dispatchEvent(new Event("change"));
  await new Promise(r => setTimeout(r, 20));
  assert.deepEqual(window.sent, [{ url: "/api/retention", body: { mode: "stream" } }]);
  assert.equal(document.getElementById("ret-mode").value, "stream");
  assert.equal(document.getElementById("ret-mode-badge").textContent, "Truyền trực tuyến");
  assert.ok(document.getElementById("ret-mode-badge").className.includes("warn"));
  assert.equal(document.getElementById("ret-mode-switch").textContent, "Chuyển sang Lưu cục bộ");
  assert.equal(document.getElementById("ret-auto-photo").disabled, true);
  assert.ok(document.getElementById("ret-mode-desc").textContent.includes("Xem trực tuyến"));

  // 4. Bấm nút chuyển mode nhanh (#ret-mode-switch) để về local
  window.sent.length = 0;
  const btn = document.getElementById("ret-mode-switch");
  btn.click();
  await new Promise(r => setTimeout(r, 20));
  assert.deepEqual(window.sent, [{ url: "/api/retention", body: { mode: "local" } }]);
  assert.equal(document.getElementById("ret-mode").value, "local");
  assert.equal(document.getElementById("ret-mode-badge").textContent, "Lưu cục bộ");
  assert.ok(document.getElementById("ret-mode-badge").className.includes("ok"));
  assert.equal(document.getElementById("ret-mode-switch").textContent, "Chuyển sang Truyền trực tuyến");
  assert.equal(document.getElementById("ret-auto-photo").disabled, false);

  // 5. Thử lỗi mạng/server -> hoàn tác lựa chọn
  window.sent.length = 0;
  window.failNext = true;
  m.value = "stream";
  m.dispatchEvent(new Event("change"));
  await new Promise(r => setTimeout(r, 20));
  assert.equal(document.getElementById("ret-mode").value, "local", "lỗi máy chủ thì hoàn tác về local");
  assert.equal(document.getElementById("ret-mode-badge").textContent, "Lưu cục bộ");
  assert.equal(document.getElementById("ret-mode-switch").textContent, "Chuyển sang Truyền trực tuyến");
  assert.equal(document.getElementById("ret-auto-photo").disabled, false);

  // 6. Test tương thích max_cache_mb từ bài test gốc
  window.sent.length = 0;
  window.failNext = true;
  const c = document.getElementById("ret-max_cache_mb");
  c.value = "1000";
  c.dispatchEvent(new Event("change"));
  await new Promise(r => setTimeout(r, 20));
  assert.equal(document.getElementById("ret-max_cache_mb").value, "0", "lỗi từ máy chủ thì hoàn tác lựa chọn");
  c.value = "1000";
  c.dispatchEvent(new Event("change"));
  await new Promise(r => setTimeout(r, 20));
  assert.deepEqual(window.sent.at(-1), { url: "/api/retention", body: { max_cache_mb: 1000 } });

  console.log("XAC_MINH_THANH_CONG: Tat ca 6 ca kiem thu che do luu local/stream deu dat 100%!");
})();
