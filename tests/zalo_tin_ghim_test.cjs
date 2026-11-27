// Kiểm thử thanh Tin Ghim nhóm Zalo (WebUI tương đương app điện thoại)
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const sampleData = JSON.parse(fs.readFileSync(path.join(__dirname, "MAU-get_list_pin_topics.json"), "utf8"));

// Trích xuất mã chính xác từ static/zalo/app.js
const hs = appSrc.indexOf("function h(tag, props, ...kids)");
const he = appSrc.indexOf("\n}\n", hs) + 3;
const hFn = appSrc.slice(hs, he);

const ps = appSrc.indexOf("const put =");
const pe = appSrc.indexOf("\n", ps);
const putFn = appSrc.slice(ps, pe);

const ws = appSrc.indexOf("const withAcct =");
const we = appSrc.indexOf("\n", ws);
const withAcctFn = appSrc.slice(ws, we);

const pinsS = appSrc.indexOf("// ---- Thanh tin ghim trên cùng khung chat nhóm");
const pinsE = appSrc.indexOf("// Ảnh nhiều tấm gửi một lúc (album)");
assert.ok(pinsS > 0 && pinsE > pinsS, "không tìm thấy vùng mã thanh tin ghim trong app.js");
const pinBlock = appSrc.slice(pinsS, pinsE);

// Mock DOM tối giản chuẩn Node.js
class Element {
  constructor(tag) {
    this.tagName = tag.toUpperCase();
    this.children = [];
    this.attributes = {};
    this.listeners = {};
    this.style = {};
    this._value = "";
    this.nodeType = 1;
    this.parentNode = null;
    this._classes = new Set();
    this._hidden = false;
  }
  setAttribute(k, v) {
    this.attributes[k] = String(v);
    if (k === "id") this.id = v;
    if (k === "class") {
      this._classes = new Set(String(v).split(/\s+/).filter(Boolean));
    }
    if (k === "hidden") this._hidden = true;
  }
  getAttribute(k) { return this.attributes[k] !== undefined ? this.attributes[k] : null; }
  hasAttribute(k) { return this.attributes[k] !== undefined; }
  removeAttribute(k) {
    delete this.attributes[k];
    if (k === "id") delete this.id;
    if (k === "class") this._classes.clear();
    if (k === "hidden") this._hidden = false;
  }
  set className(v) { this.setAttribute("class", v); }
  get className() { return Array.from(this._classes).join(" "); }
  get classList() {
    return {
      add: (...cls) => { for (const c of cls) if (c) this._classes.add(c); this.attributes["class"] = this.className; },
      remove: (...cls) => { for (const c of cls) if (c) this._classes.delete(c); this.attributes["class"] = this.className; },
      contains: (c) => this._classes.has(c),
      toggle: (c) => { if (this._classes.has(c)) this._classes.delete(c); else this._classes.add(c); this.attributes["class"] = this.className; },
    };
  }
  set hidden(v) {
    this._hidden = Boolean(v);
    if (this._hidden) this.attributes["hidden"] = "";
    else delete this.attributes["hidden"];
  }
  get hidden() { return this._hidden; }
  set textContent(v) {
    this.children = [new TextNode(v)];
  }
  get textContent() {
    return this.children.map(c => c.textContent || "").join("");
  }
  append(...nodes) {
    for (const n of nodes) {
      if (n == null || n === false) continue;
      const node = n.nodeType ? n : new TextNode(String(n));
      node.parentNode = this;
      this.children.push(node);
    }
  }
  prepend(...nodes) {
    for (let i = nodes.length - 1; i >= 0; i--) {
      const n = nodes[i];
      if (n == null || n === false) continue;
      const node = n.nodeType ? n : new TextNode(String(n));
      node.parentNode = this;
      this.children.unshift(node);
    }
  }
  replaceChildren(...nodes) {
    this.children = [];
    this.append(...nodes);
  }
  after(...nodes) {
    if (!this.parentNode) return;
    const idx = this.parentNode.children.indexOf(this);
    if (idx === -1) return;
    for (let i = 0; i < nodes.length; i++) {
      const n = nodes[i];
      if (n == null || n === false) continue;
      const node = n.nodeType ? n : new TextNode(String(n));
      node.parentNode = this.parentNode;
      this.parentNode.children.splice(idx + 1 + i, 0, node);
    }
  }
  addEventListener(evt, fn) {
    (this.listeners[evt] = this.listeners[evt] || []).push(fn);
  }
  dispatchEvent(evt) {
    const list = this.listeners[evt.type] || [];
    for (const fn of list) fn.call(this, evt);
  }
  click() {
    this.dispatchEvent({ type: "click", stopPropagation() {}, preventDefault() {} });
  }
  querySelector(sel) {
    const res = this.querySelectorAll(sel);
    return res.length ? res[0] : null;
  }
  querySelectorAll(sel) {
    const out = [];
    const match = (el) => {
      if (!el || el.nodeType !== 1) return false;
      if (sel.startsWith("#")) return el.id === sel.slice(1);
      if (sel.includes(".")) {
        const parts = sel.split(".");
        const tag = parts[0];
        const cls = parts.slice(1);
        if (tag && el.tagName.toLowerCase() !== tag.toLowerCase()) return false;
        return cls.every(c => el.classList && el.classList.contains(c));
      }
      if (sel.startsWith("[") && sel.endsWith("]")) {
        const inner = sel.slice(1, -1);
        if (inner.includes("=")) {
          const [k, v] = inner.split("=");
          const rawV = v.replace(/^["']|["']$/g, "");
          return el.getAttribute(k) === rawV;
        }
        return el.hasAttribute(inner);
      }
      return el.tagName.toLowerCase() === sel.toLowerCase();
    };
    const walk = (node) => {
      for (const child of node.children || []) {
        if (child.nodeType === 1) {
          if (match(child)) out.push(child);
          walk(child);
        }
      }
    };
    walk(this);
    return out;
  }
  scrollIntoView(opts) {
    this._scrolled = opts || true;
  }
}
class TextNode {
  constructor(text) {
    this.nodeType = 3;
    this.textContent = String(text);
    this.parentNode = null;
  }
}

function createTestEnvironment(customApi, customPinBlock = null) {
  const elementsById = new Map();
  const doc = {
    body: new Element("body"),
    createElement: (tag) => {
      const el = new Element(tag);
      const origSetAttr = el.setAttribute.bind(el);
      el.setAttribute = (k, v) => {
        origSetAttr(k, v);
        if (k === "id") elementsById.set(v, el);
      };
      return el;
    },
    createTextNode: (t) => new TextNode(t),
    getElementById: (id) => elementsById.get(id),
    querySelector: (sel) => doc.body.querySelector(sel),
    querySelectorAll: (sel) => doc.body.querySelectorAll(sel),
  };

  // Cấu trúc DOM chat cơ bản
  const paneChat = doc.createElement("div");
  paneChat.setAttribute("id", "pane-chat");
  const head = doc.createElement("header");
  head.setAttribute("class", "head");
  paneChat.append(head);
  const msgs = doc.createElement("div");
  msgs.setAttribute("id", "msgs");
  paneChat.append(msgs);
  doc.body.append(paneChat);

  const S = {
    uid: "4455397773561422596",
    cur: null,
    msgs: [],
    groupPins: null,
    pinExpanded: false,
    tab: "chats",
  };

  const blockToUse = customPinBlock !== null ? customPinBlock : pinBlock;
  const fullCode = [
    hFn,
    putFn,
    withAcctFn,
    blockToUse,
    "return { S, getPinBar, hidePinBar, loadGroupPins, renderPinBar, jumpToPinMessage, pinItemTitle };"
  ].join("\n");

  const fn = new Function(
    "document", "window", "S", "$", "api", "CSS",
    fullCode
  );

  const apiFn = customApi || (async () => ({ ok: true }));
  const res = fn(doc, {}, S, (id) => doc.getElementById(id), apiFn, { escape: (s) => s });
  return { doc, S, api: apiFn, ...res };
}

test("1. Dựng dải từ MAU-get_list_pin_topics.json: 3 mục, mục đầu là 'token cho zalo bot...', nút '+2'", async () => {
  const customApi = async (url, method, body) => {
    if (url === "/api/svc/get_list_pin_topics") {
      assert.equal(method, "POST");
      assert.equal(body.confirm, true);
      assert.equal(body.groupId, "4455563318823150085");
      return sampleData;
    }
    return { ok: true };
  };

  const { doc, S, loadGroupPins } = createTestEnvironment(customApi);
  const group = { id: "4455563318823150085", type: "group", name: "Smarthome" };
  S.cur = group;

  await loadGroupPins(group);

  const pinBar = doc.getElementById("chat-pin-bar");
  assert.ok(pinBar, "thanh ghim #chat-pin-bar phải được tạo");
  assert.equal(pinBar.hidden, false, "thanh ghim phải hiển thị khi có mục ghim");

  // Kiểm tra 3 mục hợp lệ
  assert.equal(S.groupPins.length, 3, "phải có 3 mục tin ghim hợp lệ");

  // Kiểm tra mục đầu tiên ở dải thu gọn
  const titleEl = pinBar.querySelector(".pin-title");
  assert.ok(titleEl, "phải có .pin-title");
  assert.match(titleEl.textContent, /token cho zalo bot không giới hạn/, "tiêu đề mục đầu tiên đúng");

  const senderEl = pinBar.querySelector(".pin-sender");
  assert.ok(senderEl, "phải có .pin-sender");
  assert.match(senderEl.textContent, /Tin nhắn của Nguyễn Việt/, "tên người gửi hiển thị đúng");

  const moreBtn = pinBar.querySelector(".pin-btn-more");
  assert.ok(moreBtn, "phải có nút '+N' khi > 1 mục");
  assert.match(moreBtn.textContent, /\+2/, "nút phải chứa '+2'");
});

test("2. Bấm nút '+2' mở 'Danh sách ghim' đủ 3 mục, có nút 'Thu gọn', tin link hiện [Link] và ảnh nhỏ", async () => {
  const { doc, S, loadGroupPins } = createTestEnvironment(async () => sampleData);
  const group = { id: "4455563318823150085", type: "group", name: "Smarthome" };
  S.cur = group;
  await loadGroupPins(group);

  const pinBar = doc.getElementById("chat-pin-bar");
  const moreBtn = pinBar.querySelector(".pin-btn-more");
  assert.ok(moreBtn);

  // Bấm nút mở rộng
  moreBtn.click();
  assert.equal(S.pinExpanded, true, "trạng thái mở rộng chuyển thành true");

  const panelTitle = pinBar.querySelector(".pin-panel-title");
  assert.ok(panelTitle, "phải có tiêu đề danh sách ghim");
  assert.equal(panelTitle.textContent, "Danh sách ghim");

  const collapseBtn = pinBar.querySelector(".pin-btn-collapse");
  assert.ok(collapseBtn, "phải có nút Thu gọn");
  assert.match(collapseBtn.textContent, /Thu gọn/);

  const rows = pinBar.querySelectorAll(".pin-item-row");
  assert.equal(rows.length, 3, "phải hiển thị đủ 3 dòng tin ghim");

  // Mục 3 là tin link
  const linkRow = rows[2];
  const linkTitle = linkRow.querySelector(".pin-item-title");
  assert.match(linkTitle.textContent, /^\[Link\]/, "tin link phải có tiền tố [Link]");

  const thumbImg = linkRow.querySelector("img.pin-item-thumb");
  assert.ok(thumbImg, "tin link có ảnh nhỏ thì phải hiện <img>");
  assert.match(thumbImg.getAttribute("src"), /photo-link-talk\.zadn\.vn/, "src của ảnh nhỏ đúng");

  // Bấm nút Thu gọn
  collapseBtn.click();
  assert.equal(S.pinExpanded, false, "trạng thái mở rộng quay về false");
  assert.ok(pinBar.querySelector(".pin-collapsed"), "quay lại dải thu gọn 1 dòng");
});

test("3. Bấm một mục → cuộn tới tin global_msg_id nếu đang có trong khung (tô sáng 1,5 s); không có thì bỏ qua êm", async () => {
  const { doc, S, loadGroupPins } = createTestEnvironment(async () => sampleData);
  const group = { id: "4455563318823150085", type: "group" };
  S.cur = group;

  // Tạo tin nhắn trong msgs có global_msg_id khớp mục đầu tiên
  const msgEl = doc.createElement("div");
  msgEl.setAttribute("class", "msg in");
  msgEl.setAttribute("data-msg-id", "8505085626765");
  doc.getElementById("msgs").append(msgEl);

  S.msgs = [{ _id: "8505085626765", global_msg_id: "8505085626765", id: "8505085626765" }];

  await loadGroupPins(group);
  const pinBar = doc.getElementById("chat-pin-bar");
  const summary = pinBar.querySelector(".pin-summary");
  assert.ok(summary);

  // Bấm mục đầu -> cuộn tới tin nhắn
  summary.click();
  assert.ok(msgEl._scrolled, "phải gọi scrollIntoView");
  assert.ok(msgEl.classList.contains("pin-flash"), "phải thêm lớp tô sáng pin-flash");

  // Thử bấm với ID không tồn tại trong msgs: không throw lỗi
  assert.doesNotThrow(() => {
    const { jumpToPinMessage } = createTestEnvironment();
    jumpToPinMessage("id-khong-ton-tai");
  }, "bỏ qua êm khi không có tin trong khung");
});

test("4. params hỏng bị bỏ; nếu toàn bộ hỏng thì ẩn dải", async () => {
  const brokenData = {
    action: "get_list_pin_topics",
    data: {
      items: [
        { type: 2, emoji: "📌", params: "json_hong_{", createTime: 100 },
        { type: 2, emoji: "📌", params: JSON.stringify({ title: "Tin hop le", senderName: "A", global_msg_id: "1" }), createTime: 200 }
      ]
    }
  };

  const { doc, S, loadGroupPins } = createTestEnvironment(async () => brokenData);
  const group = { id: "123", type: "group" };
  S.cur = group;
  await loadGroupPins(group);

  assert.equal(S.groupPins.length, 1, "mục params hỏng JSON phải bị bỏ, chỉ giữ 1 mục hợp lệ");
  assert.equal(S.groupPins[0].parsed.title, "Tin hop le");

  // Toàn bộ hỏng -> ẩn dải
  const allBrokenData = {
    action: "get_list_pin_topics",
    data: {
      items: [
        { type: 2, emoji: "📌", params: "khong_phai_json", createTime: 100 }
      ]
    }
  };
  const { doc: doc2, S: S2, loadGroupPins: load2 } = createTestEnvironment(async () => allBrokenData);
  S2.cur = group;
  await load2(group);
  const pinBar2 = doc2.getElementById("chat-pin-bar");
  assert.ok(!pinBar2 || pinBar2.hidden, "toàn bộ params hỏng thì dải ghim phải bị ẩn");
});

test("5. An toàn XSS: tiêu đề chứa <img onerror> hiện nguyên chữ, không tạo thẻ img", async () => {
  const xssData = {
    action: "get_list_pin_topics",
    data: {
      items: [
        {
          type: 2,
          emoji: "📌",
          createTime: 100,
          params: JSON.stringify({
            title: '<img src=x onerror="alert(1)">Tiêu đề tấn công',
            senderName: '<script>alert(2)</script>',
            global_msg_id: "999"
          })
        }
      ]
    }
  };

  const { doc, S, loadGroupPins } = createTestEnvironment(async () => xssData);
  const group = { id: "123", type: "group" };
  S.cur = group;
  await loadGroupPins(group);

  const pinBar = doc.getElementById("chat-pin-bar");
  const titleEl = pinBar.querySelector(".pin-title");
  assert.equal(titleEl.textContent, '<img src=x onerror="alert(1)">Tiêu đề tấn công');
  // Không có thẻ img nào được tạo từ tiêu đề
  assert.equal(titleEl.querySelector("img"), null);
});

test("6. Không nhóm (chat 1-1) → không gọi API, không hiện dải", async () => {
  let called = false;
  const customApi = async (url) => {
    if (url === "/api/svc/get_list_pin_topics") called = true;
    return { ok: true };
  };

  const { doc, S, loadGroupPins } = createTestEnvironment(customApi);
  const user = { id: "user123", type: "user" };
  S.cur = user;

  await loadGroupPins(user);

  assert.equal(called, false, "không được gọi API get_list_pin_topics với chat 1-1");
  const pinBar = doc.getElementById("chat-pin-bar");
  assert.ok(!pinBar || pinBar.hidden, "dải ghim phải bị ẩn khi là chat 1-1");
});

test("7. Đột biến: bỏ bước parse params khiến test đỏ", async () => {
  // Thay thế bước parse JSON bằng việc bỏ qua bước parse
  const mutatedBlock = pinBlock.replace(
    /try\s*\{\s*p\s*=\s*JSON\.parse\(p\);\s*\}\s*catch\s*\(e\)\s*\{\s*continue;\s*\}/,
    "/* bỏ bước parse params */"
  );
  assert.notEqual(mutatedBlock, pinBlock, "phải thay thế được đoạn parse params");

  // Chạy môi trường với mutatedBlock
  const { doc, S, loadGroupPins } = createTestEnvironment(async () => sampleData, mutatedBlock);
  const group = { id: "4455563318823150085", type: "group" };
  S.cur = group;
  await loadGroupPins(group);

  // Khi bỏ bước parse params, p vẫn là chuỗi JSON thô, không phải object.
  // Do đó p.title là undefined. Ta assert rằng test kiểm tra title sẽ fail (test đỏ).
  assert.throws(() => {
    const first = S.groupPins && S.groupPins[0];
    if (!first || !first.parsed || typeof first.parsed !== "object" || !first.parsed.title) {
      throw new assert.AssertionError({ message: "Đột biến bỏ parse: p.title bị undefined khiến test đỏ" });
    }
    assert.match(first.parsed.title, /token cho zalo bot/);
  }, /AssertionError/);
});

test("8. Nhớ kết quả tin ghim 5 phút: mở lại / hồi phục kết nối không hỏi Zalo lại; sự kiện ghim (force) thì hỏi lại", async () => {
  let calls = 0;
  const customApi = async (url) => {
    if (url === "/api/svc/get_list_pin_topics") { calls += 1; return sampleData; }
    return { ok: true };
  };
  const { S, loadGroupPins } = createTestEnvironment(customApi);
  const group = { id: "4455563318823150085", type: "group", name: "Smarthome" };
  S.cur = group;
  await loadGroupPins(group);
  await loadGroupPins(group);
  await loadGroupPins(group);
  assert.equal(calls, 1, "3 lần mở/hồi phục chỉ hỏi Zalo 1 lần");
  assert.equal(S.groupPins.length, 3, "vẫn hiện đủ tin ghim từ bộ nhớ tạm");
  await loadGroupPins(group, true);
  assert.equal(calls, 2, "sự kiện ghim/bỏ ghim buộc hỏi lại");
});

test("9. Gộp 4 lần gọi đồng thời vào cùng 1 request; nhớ lỗi 502 đủ 5 phút (đột biến bỏ cache lỗi ⇒ đỏ)", async () => {
  let resolveReq;
  let calls = 0;
  const inflightApi = async (url) => {
    if (url === "/api/svc/get_list_pin_topics") {
      calls += 1;
      return new Promise((r) => { resolveReq = r; });
    }
    return { ok: true };
  };
  const { S, loadGroupPins } = createTestEnvironment(inflightApi);
  const group = { id: "7207174697869896661", type: "group" };
  S.cur = group;

  const p1 = loadGroupPins(group);
  const p2 = loadGroupPins(group);
  const p3 = loadGroupPins(group);
  const p4 = loadGroupPins(group);
  assert.equal(calls, 1, "4 lần mở/hồi phục cùng lúc chỉ gửi 1 request tới Zalo");
  resolveReq({ error: "HTTP 502" });
  await Promise.all([p1, p2, p3, p4]);
  await loadGroupPins(group);
  assert.equal(calls, 1, "lỗi cũng được nhớ 5 phút, không gọi lại");

  // Đột biến bỏ pinInflight + bỏ cache khi lỗi ⇒ gọi lặp 5 lần thay vì 1
  const mutated = pinBlock
    .replace("if (!force && S.pinInflight.has(key))", "if (false)")
    .replace("S.pinCache.set(key, { at: Date.now(), res: val });\n          return val;", "if (!val.error) S.pinCache.set(key, { at: Date.now(), res: val });\n          return val;");
  assert.notEqual(mutated, pinBlock);
  let mutCalls = 0;
  const { S: S2, loadGroupPins: loadMut } = createTestEnvironment(async () => { mutCalls += 1; return { error: "HTTP 502" }; }, mutated);
  S2.cur = group;
  await Promise.all([loadMut(group), loadMut(group), loadMut(group), loadMut(group)]);
  assert.ok(mutCalls > 1, "đột biến bỏ gộp/nhớ lỗi phải làm số lần gọi > 1");
});
