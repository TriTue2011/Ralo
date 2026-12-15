"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const root = path.join(__dirname, "..");
const errorsSrc = fs.readFileSync(path.join(root, "static/zalo/errors.js"), "utf8");
const appSrc = fs.readFileSync(path.join(root, "static/zalo/app.js"), "utf8");

const hs = appSrc.indexOf("function h(tag, props, ...kids)");
const he = appSrc.indexOf("\n}\n", hs) + 3;
const ps = appSrc.indexOf("const put = (el, ...kids)");
const pe = appSrc.indexOf("\n", ps);
const ss = appSrc.indexOf("const section = (id, title");
const se = appSrc.indexOf("\n", ss);
const hss = appSrc.indexOf("const HS_STAGE =");
const hse = appSrc.indexOf("\n}\n", appSrc.indexOf("async function setHistory()")) + 3;

assert.ok(hs > 0 && he > hs && ps > 0 && ss > 0 && hss > 0 && hse > hss, "không trích được mã màn Đồng bộ lịch sử");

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
    this.hidden = false;
    this.nodeType = 1;
  }
  setAttribute(k, v) {
    this.attributes[k] = String(v);
    if (k === "id") this.id = String(v);
    if (k === "disabled") this.disabled = true;
  }
  getAttribute(k) { return this.attributes[k]; }
  set className(v) { this.attributes["class"] = String(v); }
  get className() { return this.attributes["class"] || ""; }
  set value(v) { this._value = String(v); }
  get value() { return this._value; }
  set textContent(v) { this._text = String(v); this.children = [new TextNode(v)]; }
  get textContent() { return this.children.map((c) => c.textContent || "").join(""); }
  contains(target) {
    if (!target) return false;
    if (target === this) return true;
    return this.children.some((c) => c.nodeType === 1 && c.contains(target));
  }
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
}

class TextNode {
  constructor(text) {
    this.nodeType = 3;
    this.textContent = String(text);
  }
}

function findAll(node, pred, out = []) {
  if (!node || node.nodeType !== 1) return out;
  if (pred(node)) out.push(node);
  for (const c of node.children || []) findAll(c, pred, out);
  return out;
}

function hasClass(node, cls) {
  const classes = (node.className || "").split(/\s+/).filter(Boolean);
  return classes.includes(cls);
}

function setup(mockStatus) {
  let intervalCalls = 0;
  let clearCalls = 0;
  let nextTimerId = 1;
  const activeTimers = new Set();

  const body = new Element("body");
  const dom = {
    body,
    activeElement: null,
    createElement: (tag) => new Element(tag),
    createTextNode: (t) => new TextNode(t),
    getElementById: (id) => findAll(body, (n) => n.id === id)[0],
  };

  const ctx = {
    document: dom,
    S: { cur: null, convs: [] },
    setInterval: () => {
      intervalCalls += 1;
      const id = nextTimerId++;
      activeTimers.add(id);
      return id;
    },
    clearInterval: (id) => {
      clearCalls += 1;
      if (id !== null && id !== undefined) activeTimers.delete(id);
    },
    api: async (url) => {
      if (url === "/api/history-sync/status") return mockStatus;
      return { ok: true };
    },
  };
  ctx.window = ctx;

  vm.createContext(ctx);
  vm.runInContext(errorsSrc, ctx);
  const snippet = [
    appSrc.slice(hs, he),
    appSrc.slice(ps, pe),
    appSrc.slice(ss, se),
    appSrc.slice(hss, hse),
    ";globalThis.__setHistory = setHistory;",
  ].join("\n");
  vm.runInContext(snippet, ctx);

  return {
    ctx,
    dom,
    get intervalCalls() { return intervalCalls; },
    get clearCalls() { return clearCalls; },
    get activeTimers() { return activeTimers; },
    async render() {
      dom.body.replaceChildren();
      const box = await ctx.__setHistory();
      dom.body.append(box);
      return box;
    },
  };
}

test("1. /api/history-sync/status trả khong_ap_dung_dien_thoai: hiện #hs-not-applicable, không polling, giữ #set-profile-sync và #set-history-search", async () => {
  const reason = "Đồng bộ lịch sử từ điện thoại sang PC chỉ áp dụng cho phiên PC/Web; ở chế độ Điện thoại ứng dụng đã kết nối trực tiếp như điện thoại";
  const env = setup({
    error: "khong_ap_dung_dien_thoai",
    message: reason,
    action: "/api/history-sync/status",
  });

  const box = await env.render();
  const setHistoryEl = env.dom.getElementById("set-history");
  assert.ok(setHistoryEl, "phải dựng thẻ #set-history");

  const notApplicable = env.dom.getElementById("hs-not-applicable");
  assert.ok(notApplicable, "phải dựng #hs-not-applicable");
  assert.equal(notApplicable.getAttribute("role"), "status");
  assert.equal(notApplicable.textContent, reason);

  const badNotices = findAll(box, (n) => hasClass(n, "notice") && hasClass(n, "bad"));
  assert.equal(badNotices.length, 0, "không được dựng .notice.bad");
  assert.ok(!box.textContent.includes("Không đọc được trạng thái"), "không được hiện 'Không đọc được trạng thái'");

  for (const id of ["hs-start", "hs-resync", "hs-cancel", "hs-retry"]) {
    assert.equal(env.dom.getElementById(id), undefined, `không được dựng #${id}`);
  }

  assert.ok(env.dom.getElementById("set-profile-sync"), "vẫn phải giữ #set-profile-sync");
  assert.ok(env.dom.getElementById("set-history-search"), "vẫn phải giữ #set-history-search");
  assert.equal(env.intervalCalls, 0, "setInterval không được gọi khi khong_ap_dung_dien_thoai");
  assert.ok(env.clearCalls >= 1, "clearInterval phải được gọi khi khong_ap_dung_dien_thoai");
  assert.equal(env.activeTimers.size, 0, "không được còn timer hoạt động khi khong_ap_dung_dien_thoai");
});

test("2. /api/history-sync/status trả { error: 'network' }: vẫn hiện .notice.bad", async () => {
  const env = setup({ error: "network" });
  const box = await env.render();

  const badNotices = findAll(box, (n) => hasClass(n, "notice") && hasClass(n, "bad"));
  assert.equal(badNotices.length, 1, "phải dựng 1 .notice.bad");
  assert.ok(badNotices[0].textContent.includes("Không đọc được trạng thái:"), "phải giữ thông báo lỗi trạng thái");
  assert.ok(badNotices[0].textContent.includes(env.ctx.RaloErrors.text("network")), "phải dịch mã lỗi network");
  assert.equal(env.dom.getElementById("hs-not-applicable"), undefined);
});

test("3. RaloErrors.text('tai_khoan_khong_ho_tro_catalog') trả chuỗi tiếng Việt rõ nghĩa", () => {
  const env = setup({ error: "network" });
  const txt = env.ctx.RaloErrors.text("tai_khoan_khong_ho_tro_catalog");
  assert.notEqual(txt, "tai_khoan_khong_ho_tro_catalog");
  assert.notEqual(txt, "Chưa thực hiện được thao tác. Vui lòng thử lại.");
  assert.match(txt, /Danh mục sản phẩm/);
  assert.match(txt, /Business/);
  assert.doesNotMatch(txt, /Zalo/);
});
