// Kiểm chứng giao diện Đồng bộ lịch sử chat từ điện thoại trong cài đặt Zalo
const fs = require("node:fs");
const assert = require("node:assert/strict");

const root = `${__dirname}/..`;
const app = fs.readFileSync(`${root}/static/zalo/app.js`, "utf8");

const hs = app.indexOf("function h(tag, props, ...kids)");
const he = app.indexOf("\n}\n", hs) + 3;
const ps = app.indexOf("const put = (el, ...kids)");
const pe = app.indexOf("\n", ps);
const ss = app.indexOf("const section = (id, title");
const se = app.indexOf("\n", ss);
const hss = app.indexOf("const HS_STAGE =");
const hse = app.indexOf("\n}\n", app.indexOf("async function setHistory()")) + 3;

assert.ok(hs > 0 && ps > 0 && ss > 0 && hss > 0 && hse > hss, "không trích được mã màn Đồng bộ lịch sử");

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
  setAttribute(k, v) {
    this.attributes[k] = String(v);
    if (k === "id") this.id = v;
    if (k === "disabled") this.disabled = true;
  }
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
    if (this.disabled) return;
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
function indexIds(node) {
  if (!node || !node.nodeType || node.nodeType !== 1) return;
  if (node.id) elementsById.set(node.id, node);
  for (const child of node.children || []) indexIds(child);
}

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
  getElementById: (id) => {
    elementsById.clear();
    indexIds(dom.body);
    return elementsById.get(id);
  },
  body: new Element("body")
};

global.document = dom;
global.Event = Event;
global.window = global;
global.S = { cur: null, convs: [] };

const code = `
  window.sent = [];
  window.mockStatus = {
    stage: "idle",
    detail: "Chưa chạy",
    busy: false,
    can_retry: false,
    files: [],
    schema: {}
  };
  var api = async (url, method, body) => {
    if (window.mockApiReject && method === "POST") throw window.mockApiReject;
    if (method === "POST") {
      window.sent.push({ url, method, body });
      return { ok: true, status: window.mockStatus };
    }
    return window.mockStatus;
  };
` + app.slice(hs, he) + "\n" + app.slice(ps, pe) + "\n" + app.slice(ss, se) + "\n" + app.slice(hss, hse) + `
;window.go = async () => {
  dom.body.replaceChildren();
  const el = await setHistory();
  document.body.append(el);
};
window.stopHsTimer = () => clearInterval(hsTimer);
`;

eval(code);

(async () => {
  try {
    // 1. Khởi tạo trạng thái idle: kiểm tra câu chữ và nút #hs-start
    await window.go();
    const card = document.getElementById("set-history");
    assert.ok(card, "phải dựng thẻ #set-history");
    const txt = card.textContent;
    // Chủ máy 27/11: GIỮ NGUYÊN chữ «mở Ralo trên ĐIỆN THOẠI» (không đổi sang Zalo).
    assert.ok(txt.includes("mở Ralo trên ĐIỆN THOẠI"), "giữ nguyên hướng dẫn «mở Ralo trên ĐIỆN THOẠI»");
    assert.equal(document.getElementById("hs-progress"), undefined);
    assert.equal(document.getElementById("hs-cancel"), undefined);
    assert.equal(document.getElementById("hs-retry"), undefined);
    assert.equal(document.getElementById("hs-import"), undefined);

    const startBtn = document.getElementById("hs-start");
    assert.ok(startBtn && !startBtn.disabled);
    startBtn.click();
    await new Promise(r => setTimeout(r, 20));
    assert.deepEqual(window.sent, [{ url: "/api/history-sync/start", method: "POST", body: {} }]);

    // 2. Trạng thái busy: hiện #hs-progress với width %, khóa #hs-start, hiện #hs-cancel
    window.sent.length = 0;
    window.mockStatus = {
      stage: "downloading",
      detail: "Đang tải gói dữ liệu",
      busy: true,
      progress: 42,
      can_retry: false,
      files: [],
      schema: {}
    };
    await window.go();
    const progressEl = document.getElementById("hs-progress");
    assert.ok(progressEl, "trạng thái busy phải hiện #hs-progress");
    assert.ok(progressEl.children[0].style.cssText.includes("width:42%"), "thanh tiến độ phải có width:42%");
    assert.equal(document.getElementById("hs-start").disabled, true);
    const cancelBtn = document.getElementById("hs-cancel");
    assert.ok(cancelBtn);
    cancelBtn.click();
    await new Promise(r => setTimeout(r, 20));
    assert.deepEqual(window.sent, [{ url: "/api/history-sync/cancel", method: "POST", body: {} }]);

    // 3. can_retry: true -> hiện #hs-retry và bấm gửi POST /api/history-sync/retry
    window.sent.length = 0;
    window.mockStatus = {
      stage: "error",
      detail: "Lỗi tải",
      last_error: "download_timeout",
      busy: false,
      can_retry: true,
      files: [],
      schema: {}
    };
    await window.go();
    assert.ok(document.getElementById("set-history").textContent.includes("download_timeout"));
    const retryBtn = document.getElementById("hs-retry");
    assert.ok(retryBtn);
    retryBtn.click();
    await new Promise(r => setTimeout(r, 20));
    assert.deepEqual(window.sent, [{ url: "/api/history-sync/retry", method: "POST", body: {} }]);

    // 4. stage: "done" -> thống kê, KHÔNG còn nút #hs-import
    window.sent.length = 0;
    window.mockStatus = {
      stage: "done",
      detail: "Đã giải mã xong",
      busy: false,
      progress: 100,
      can_retry: false,
      synced_threads: 5,
      added_messages: 120,
      import_state: { stage: "idle", detail: "Chưa nhập" },
      files: ["zalo.db"],
      schema: { "zalo.db": { messages: { rows: 120 } } }
    };
    await window.go();
    const doneTxt = document.getElementById("set-history").textContent;
    assert.ok(doneTxt.includes("120") && doneTxt.includes("5"));
    // Chủ máy 28/11: bỏ bước «Nhập vào khung chat» — đồng bộ xong là tin vào khung chat luôn, không còn nút.
    assert.equal(document.getElementById("hs-import"), undefined);
    assert.ok(!doneTxt.includes("Nhập vào khung chat"));

    // 5. #hs-resync khóa khi busy, mở khi rảnh và bấm gửi POST /api/history-sync/start { full: true }; enriched_messages hiển thị "Tin đã làm giàu"
    window.sent.length = 0;
    window.mockStatus = {
      stage: "downloading",
      detail: "Đang tải gói dữ liệu",
      busy: true,
      progress: 50,
      can_retry: false,
      files: [],
      schema: {}
    };
    await window.go();
    const resyncBusyBtn = document.getElementById("hs-resync");
    assert.ok(resyncBusyBtn, "phải dựng nút #hs-resync");
    assert.equal(resyncBusyBtn.disabled, true, "#hs-resync phải khóa khi busy");
    resyncBusyBtn.click();
    await new Promise(r => setTimeout(r, 20));
    assert.deepEqual(window.sent, [], "khi busy không gửi yêu cầu resync");

    window.sent.length = 0;
    window.mockStatus = {
      stage: "done",
      detail: "Đã giải mã xong",
      busy: false,
      progress: 100,
      can_retry: false,
      synced_threads: 5,
      added_messages: 10,
      enriched_messages: 42,
      files: ["zalo.db"],
      schema: { "zalo.db": { messages: { rows: 120 } } }
    };
    await window.go();
    const enrichedTxt = document.getElementById("set-history").textContent;
    assert.ok(enrichedTxt.includes("Tin đã làm giàu"), "phải hiển thị nhãn 'Tin đã làm giàu'");
    assert.ok(enrichedTxt.includes("42"), "phải hiển thị số enriched_messages = 42");
    const resyncBtn = document.getElementById("hs-resync");
    assert.ok(resyncBtn && !resyncBtn.disabled, "#hs-resync phải bật khi không busy");
    resyncBtn.click();
    await new Promise(r => setTimeout(r, 20));
    assert.deepEqual(window.sent, [{ url: "/api/history-sync/start", method: "POST", body: { full: true } }]);

    // enriched_messages: 0 không hiện dòng "Tin đã làm giàu"; api reject không văng unhandled rejection mà hiện lỗi
    window.mockStatus = {
      stage: "done",
      detail: "Đã giải mã xong",
      busy: false,
      progress: 100,
      can_retry: false,
      synced_threads: 5,
      added_messages: 10,
      enriched_messages: 0,
      files: [],
      schema: {}
    };
    await window.go();
    assert.ok(!document.getElementById("set-history").textContent.includes("Tin đã làm giàu"), "enriched_messages: 0 không hiện 'Tin đã làm giàu'");

    let unhandled = false;
    const onUnhandled = () => { unhandled = true; };
    process.once("unhandledRejection", onUnhandled);
    window.mockApiReject = new Error("mat_ket_noi");
    try {
      document.getElementById("hs-resync").click();
      await new Promise(r => setTimeout(r, 30));
      assert.equal(unhandled, false, "reject khi bấm #hs-resync không được văng unhandledRejection");
      assert.ok(document.getElementById("set-history").textContent.includes("mat_ket_noi"), "lỗi reject phải hiện trong status note");
    } finally {
      window.mockApiReject = null;
      process.removeListener("unhandledRejection", onUnhandled);
    }

    console.log("XAC_MINH_THANH_CONG: Tat ca 5 ca kiem thu UI dong bo lich su chat deu dat 100%!");
  } finally {
    window.stopHsTimer();
  }
})();
