"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const AI_CHAT_PATH = path.join(ROOT, "static", "zalo", "ai-chat.js");
const AI_SETTINGS_PATH = path.join(ROOT, "static", "zalo", "ai-settings.js");
const aiChatSrc = fs.readFileSync(AI_CHAT_PATH, "utf8");

function createHarness(opts) {
  const options = opts || {};
  const elements = new Map();
  const docListeners = { click: [], keydown: [] };

  function makeNode(tag, id) {
    const attrs = {};
    const children = [];
    const listeners = {};
    let textContent = "";

    const node = {
      nodeType: tag === "#text" ? 3 : 1,
      tagName: tag === "#text" ? "#TEXT" : String(tag).toUpperCase(),
      id: id || "",
      className: "",
      style: {},
      disabled: false,
      offsetWidth: 240,
      offsetHeight: 180,
      children,
      childNodes: children,
      parentNode: null,
      get firstChild() {
        return children[0] || null;
      },
      get textContent() {
        if (this.nodeType === 3) return textContent;
        if (children.length === 0) return textContent;
        return children.map((c) => c.textContent).join("");
      },
      set textContent(v) {
        textContent = String(v == null ? "" : v);
        if (this.nodeType !== 3) children.length = 0;
      },
      setAttribute(k, v) {
        const val = v === true ? "" : String(v);
        attrs[k] = val;
        if (k === "id") {
          node.id = val;
          elements.set(val, node);
        } else if (k === "class") {
          node.className = val;
        } else if (k === "disabled") {
          node.disabled = true;
        }
      },
      getAttribute(k) {
        return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null;
      },
      hasAttribute(k) {
        return Object.prototype.hasOwnProperty.call(attrs, k);
      },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "disabled") node.disabled = false;
      },
      addEventListener(type, fn) {
        (listeners[type] = listeners[type] || []).push(fn);
      },
      removeEventListener(type, fn) {
        listeners[type] = (listeners[type] || []).filter((f) => f !== fn);
      },
      append() {
        for (const item of arguments) {
          if (!item) continue;
          const child = typeof item === "string" ? makeTextNode(item) : item;
          if (child.parentNode && typeof child.parentNode.removeChild === "function") {
            child.parentNode.removeChild(child);
          }
          child.parentNode = node;
          children.push(child);
        }
      },
      appendChild(child) {
        node.append(child);
        return child;
      },
      insertBefore(child, ref) {
        if (!child) return child;
        if (child.parentNode && typeof child.parentNode.removeChild === "function") {
          child.parentNode.removeChild(child);
        }
        child.parentNode = node;
        const idx = ref ? children.indexOf(ref) : -1;
        if (idx >= 0) children.splice(idx, 0, child);
        else children.push(child);
        return child;
      },
      removeChild(child) {
        const idx = children.indexOf(child);
        if (idx >= 0) {
          children.splice(idx, 1);
          child.parentNode = null;
        }
        return child;
      },
      remove() {
        if (node.parentNode) node.parentNode.removeChild(node);
        if (node.id && elements.get(node.id) === node) elements.delete(node.id);
      },
      contains(target) {
        if (!target) return false;
        if (target === node) return true;
        return children.some((c) => typeof c.contains === "function" && c.contains(target));
      },
      getBoundingClientRect() {
        return { left: 120, top: 500, right: 152, bottom: 532, width: 32, height: 32 };
      },
      click() {
        if (node.disabled) return;
        const evt = { target: node, currentTarget: node, preventDefault() {}, stopPropagation() {} };
        for (const fn of (listeners.click || []).slice()) fn.call(node, evt);
      },
      findAll(pred) {
        const out = [];
        const walk = (n) => {
          if (pred(n)) out.push(n);
          for (const c of n.children || []) walk(c);
        };
        walk(node);
        return out;
      },
      findByText(substr, tagFilter) {
        const matches = node.findAll((n) => {
          if (n.nodeType !== 1) return false;
          if (tagFilter && n.tagName !== tagFilter.toUpperCase()) return false;
          return n.textContent.includes(substr);
        });
        return matches[matches.length - 1] || null;
      }
    };
    if (id) elements.set(id, node);
    return node;
  }

  function makeTextNode(text) {
    const t = makeNode("#text");
    t.textContent = text;
    return t;
  }

  const body = makeNode("body");
  const composer = makeNode("div", "composer");
  const msgIn = makeNode("div", "msg-in");
  const btnAiAssist = makeNode("button", "btn-ai-assist");
  composer.append(msgIn, btnAiAssist);
  body.append(composer);

  const document = {
    body,
    getElementById(id) {
      if (elements.has(id)) {
        const el = elements.get(id);
        if (el === composer || el === msgIn || el === btnAiAssist || body.contains(el)) return el;
      }
      const found = body.findAll((n) => n.id === id)[0] || null;
      return found;
    },
    createElement(tag) {
      return makeNode(tag);
    },
    createTextNode(text) {
      return makeTextNode(text);
    },
    addEventListener(type, fn) {
      (docListeners[type] = docListeners[type] || []).push(fn);
    },
    removeEventListener(type, fn) {
      docListeners[type] = (docListeners[type] || []).filter((f) => f !== fn);
    },
    dispatchEvent(evt) {
      for (const fn of (docListeners[evt.type] || []).slice()) fn(evt);
    }
  };

  function h(tag, props) {
    const el = document.createElement(tag);
    const p = props || {};
    for (const k of Object.keys(p)) {
      const v = p[k];
      if (v == null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "text") el.textContent = v;
      else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
      else if (k === "style") el.style.cssText = v;
      else el.setAttribute(k, v === true ? "" : v);
    }
    for (let i = 2; i < arguments.length; i++) {
      const arg = arguments[i];
      const list = Array.isArray(arg) ? arg : [arg];
      for (const c of list) {
        if (c == null || c === false) continue;
        el.append(c && c.nodeType ? c : document.createTextNode(String(c)));
      }
    }
    return el;
  }

  function svg(name) {
    const s = document.createElement("svg");
    s.setAttribute("data-i", name);
    return s;
  }

  const windowObj = { innerWidth: 1280, innerHeight: 800 };
  const sandbox = {
    window: windowObj,
    document,
    console,
    setTimeout,
    clearTimeout,
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(aiChatSrc, sandbox, { filename: "ai-chat.js" });

  const apiCalls = [];
  const toasts = [];
  const settingsCalls = [];
  const fillCalls = [];
  let closePopCount = 0;
  let sendCalled = false;

  const S = {
    cur: options.cur !== undefined ? options.cur : { id: "1001", type: "user", name: "An" },
    msgs: options.msgs || [
      { _id: "m1", kind: "text", text: "Chào bạn, giá gói này bao nhiêu?" },
      { _id: "m2", kind: "image", text: "" }
    ]
  };

  const ctx = {
    h,
    svg,
    S,
    closePop() {
      closePopCount++;
    },
    toast(msg, ms) {
      toasts.push({ msg, ms });
    },
    openSettings(sec) {
      settingsCalls.push(sec);
    },
    fillDraft(text) {
      fillCalls.push(text);
      msgIn.textContent = text;
    },
    sendText() {
      sendCalled = true;
      throw new Error("KHÔNG ĐƯỢC tự động gửi tin nhắn ở P1");
    },
    async api(pathStr, method, bodyObj) {
      apiCalls.push({ path: pathStr, method, body: bodyObj });
      if (pathStr.includes("/send")) {
        sendCalled = true;
        throw new Error("KHÔNG ĐƯỢC gọi endpoint /send ở P1");
      }
      if (typeof options.apiImpl === "function") {
        return options.apiImpl(pathStr, method, bodyObj);
      }
      return { text: "Gợi ý mặc định", model: "glm-5.3", latency_ms: 42 };
    }
  };

  return {
    RaloAiChat: windowObj.RaloAiChat,
    ctx,
    S,
    document,
    body,
    msgIn,
    btnAiAssist,
    docListeners,
    apiCalls,
    toasts,
    settingsCalls,
    fillCalls,
    get closePopCount() {
      return closePopCount;
    },
    get sendCalled() {
      return sendCalled;
    }
  };
}

test("openComposerMenu mở #ai-assist-pop với 3 lệnh P1 và điền nháp cho cả 3 lệnh, KHÔNG gửi tin", async () => {
  const env = createHarness({
    cur: { id: "88801", type: "group", name: "Nhóm thử" },
    msgs: [
      { _id: "m1", kind: "text", text: "Tin cũ" },
      { _id: "m2", kind: "text", text: "Hello from customer" },
      { _id: "m3", kind: "sticker", text: "" }
    ],
    apiImpl: async (_p, _m, body) => ({ text: "Draft:" + body.action })
  });

  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  const pop = env.document.getElementById("ai-assist-pop");
  assert.ok(pop, "#ai-assist-pop được tạo");
  assert.equal(pop.getAttribute("role"), "menu");
  assert.ok(pop.findByText("Trợ lý AI (chỉ điền nháp)"));

  const btnReply = pop.findByText("Gợi ý trả lời", "BUTTON");
  const btnSum = pop.findByText("Tóm tắt 15 tin gần đây", "BUTTON");
  const btnTrans = pop.findByText("Dịch tin gần nhất", "BUTTON");
  const btnSet = pop.findByText("Cài đặt AI & API Keys", "BUTTON");
  assert.ok(btnReply && btnSum && btnTrans && btnSet);

  // 1) Gợi ý trả lời
  btnReply.click();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(env.document.getElementById("ai-assist-pop"), null, "Menu đóng sau khi bấm");
  assert.equal(env.apiCalls.length, 1);
  assert.equal(env.apiCalls[0].path, "/api/ai/suggest");
  assert.equal(env.apiCalls[0].method, "POST");
  assert.equal(env.apiCalls[0].body.thread_id, "88801");
  assert.equal(env.apiCalls[0].body.thread_type, "group");
  assert.equal(env.apiCalls[0].body.action, "reply");
  assert.equal(env.msgIn.textContent, "Draft:reply");
  assert.equal(env.sendCalled, false);

  // 2) Tóm tắt 15 tin gần đây
  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  const pop2 = env.document.getElementById("ai-assist-pop");
  pop2.findByText("Tóm tắt 15 tin gần đây", "BUTTON").click();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(env.apiCalls.length, 2);
  assert.equal(env.apiCalls[1].body.action, "summarize");
  assert.equal(env.apiCalls[1].body.count, 15);
  assert.equal(env.msgIn.textContent, "Draft:summarize");
  assert.equal(env.sendCalled, false);

  // 3) Dịch tin gần nhất (lấy tin văn bản cuối cùng bỏ qua sticker ở cuối)
  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  const pop3 = env.document.getElementById("ai-assist-pop");
  pop3.findByText("Dịch tin gần nhất", "BUTTON").click();
  await new Promise((r) => setTimeout(r, 0));
  assert.equal(env.apiCalls.length, 3);
  assert.equal(env.apiCalls[2].body.action, "translate");
  assert.equal(env.apiCalls[2].body.target_text, "Hello from customer");
  assert.equal(env.msgIn.textContent, "Draft:translate");
  assert.equal(env.sendCalled, false);

  // 4) Mở cài đặt AI
  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  const pop4 = env.document.getElementById("ai-assist-pop");
  pop4.findByText("Cài đặt AI & API Keys", "BUTTON").click();
  assert.deepEqual(env.settingsCalls, ["ai"]);
});

test("openComposerMenu toggle, Escape, click ngoài và gỡ listener khi đóng", () => {
  const env = createHarness({ msgs: [] });

  // Mở rồi gọi lại để toggle đóng
  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  assert.ok(env.document.getElementById("ai-assist-pop"));
  assert.equal(env.docListeners.click.length, 1);
  assert.equal(env.docListeners.keydown.length, 1);

  // Không có tin văn bản -> nút Dịch tin gần nhất bị disabled
  const btnTrans = env.document.getElementById("ai-assist-pop").findByText("Dịch tin gần nhất", "BUTTON");
  assert.equal(btnTrans.disabled, true);

  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  assert.equal(env.document.getElementById("ai-assist-pop"), null);
  assert.equal(env.docListeners.click.length, 0);
  assert.equal(env.docListeners.keydown.length, 0);

  // Đóng bằng Escape
  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  env.document.dispatchEvent({ type: "keydown", key: "Escape", preventDefault() {} });
  assert.equal(env.document.getElementById("ai-assist-pop"), null);
  assert.equal(env.docListeners.click.length, 0);
  assert.equal(env.docListeners.keydown.length, 0);

  // Đóng khi click ra ngoài
  env.RaloAiChat.openComposerMenu(env.ctx, env.btnAiAssist);
  const outside = env.document.createElement("div");
  env.document.dispatchEvent({ type: "click", target: outside });
  assert.equal(env.document.getElementById("ai-assist-pop"), null);
  assert.equal(env.docListeners.click.length, 0);
});

test("Đổi hội thoại giữa lúc chờ /api/ai/suggest sẽ bỏ qua kết quả cũ, không ghi đè hội thoại mới", async () => {
  let resolveApi;
  const env = createHarness({
    cur: { id: "thread-A", type: "user" },
    apiImpl: () =>
      new Promise((resolve) => {
        resolveApi = resolve;
      })
  });

  const pending = env.RaloAiChat.runSuggest(env.ctx, { action: "reply" });
  assert.equal(env.btnAiAssist.getAttribute("aria-busy"), "true");
  assert.ok(env.document.getElementById("ai-assist-bar"), "Hiện thanh trạng thái #ai-assist-bar");

  // Người dùng đổi sang hội thoại B trước khi API trả về
  env.S.cur = { id: "thread-B", type: "user" };
  env.msgIn.textContent = "Nháp đang gõ ở hội thoại B";

  resolveApi({ text: "Gợi ý cũ của thread A" });
  const res = await pending;

  assert.equal(res, null);
  assert.equal(env.fillCalls.length, 0, "Không gọi fillDraft cho kết quả cũ");
  assert.equal(env.msgIn.textContent, "Nháp đang gõ ở hội thoại B");
  assert.equal(env.document.getElementById("ai-assist-bar"), null);
  assert.equal(env.btnAiAssist.getAttribute("aria-busy"), null);
});

test("Bấm Huỷ trên #ai-assist-bar bỏ qua kết quả về muộn và ánh xạ lỗi dễ hiểu", async () => {
  let resolveApi;
  const env = createHarness({
    cur: { id: "thread-1", type: "user" },
    apiImpl: () =>
      new Promise((resolve) => {
        resolveApi = resolve;
      })
  });

  const pending = env.RaloAiChat.runSuggest(env.ctx, { action: "reply" });
  const bar = env.document.getElementById("ai-assist-bar");
  assert.ok(bar);
  bar.findByText("Huỷ", "BUTTON").click();
  assert.equal(env.document.getElementById("ai-assist-bar"), null);
  assert.equal(env.btnAiAssist.getAttribute("aria-busy"), null);

  resolveApi({ text: "Gợi ý về muộn" });
  const res = await pending;
  assert.equal(res, null);
  assert.equal(env.fillCalls.length, 0);

  // Kiểm tra ánh xạ lỗi
  for (const [code, expectedSub] of [
    ["chua_cau_hinh_ai", "Chưa cấu hình nguồn AI"],
    ["nguon_ai_loi", "Nguồn AI trả lỗi"],
    ["qua_gioi_han", "Thao tác quá nhanh"]
  ]) {
    const errEnv = createHarness({
      apiImpl: async () => ({ error: code, step: "chat" })
    });
    await errEnv.RaloAiChat.runSuggest(errEnv.ctx, { action: "reply" });
    assert.equal(errEnv.fillCalls.length, 0);
    assert.ok(errEnv.toasts.some((t) => t.msg.includes(expectedSub)), "Thiếu thông báo cho lỗi " + code);
  }

  // Chưa chọn hội thoại
  const noCurEnv = createHarness({ cur: null });
  await noCurEnv.RaloAiChat.runSuggest(noCurEnv.ctx, { action: "reply" });
  assert.equal(noCurEnv.apiCalls.length, 0);
  assert.match(noCurEnv.toasts[0].msg, /Chọn một hội thoại trước/);
});

test("msgMenuItems trả về mục AI đúng cho tin text và bỏ mục Dịch cho tin ảnh/sticker", async () => {
  const noCurEnv = createHarness({ cur: null });
  assert.equal(noCurEnv.RaloAiChat.msgMenuItems(noCurEnv.ctx, { kind: "text", text: "hi" }).length, 0);

  const env = createHarness({
    cur: { id: "u9", type: "user" },
    apiImpl: async (_p, _m, body) => ({ text: "Dịch: " + body.target_text })
  });

  const textItems = env.RaloAiChat.msgMenuItems(env.ctx, { kind: "text", text: "Good morning" });
  assert.deepEqual(
    Array.from(textItems, (i) => i.label),
    ["Gợi ý trả lời (AI)", "Dịch tin này (AI)"]
  );
  await textItems[1].run();
  assert.equal(env.apiCalls[0].body.action, "translate");
  assert.equal(env.apiCalls[0].body.target_text, "Good morning");
  assert.equal(env.msgIn.textContent, "Dịch: Good morning");

  const imgItems = env.RaloAiChat.msgMenuItems(env.ctx, { kind: "image", text: "" });
  assert.deepEqual(Array.from(imgItems, (i) => i.label), ["Gợi ý trả lời (AI)"]);

  const stickerItems = env.RaloAiChat.msgMenuItems(env.ctx, { kind: "sticker", text: "" });
  assert.deepEqual(Array.from(stickerItems, (i) => i.label), ["Gợi ý trả lời (AI)"]);
});

test("Kiểm tra tương thích Safari 15 và an toàn DOM trên ai-chat.js (và ai-settings.js nếu có)", () => {
  const files = [{ name: "ai-chat.js", src: aiChatSrc }];
  if (fs.existsSync(AI_SETTINGS_PATH)) {
    files.push({ name: "ai-settings.js", src: fs.readFileSync(AI_SETTINGS_PATH, "utf8") });
  }

  const forbidden = [
    { re: /\bObject\.hasOwn\b/, label: "Object.hasOwn" },
    { re: /\.at\(/, label: ".at(" },
    { re: /\.findLast\(/, label: ".findLast(" },
    { re: /\.toSorted\(/, label: ".toSorted(" },
    { re: /\bstructuredClone\b/, label: "structuredClone" },
    { re: /\bAbortSignal\.timeout\b/, label: "AbortSignal.timeout" },
    { re: /\.showModal\(/, label: ".showModal(" }
  ];

  for (const f of files) {
    for (const rule of forbidden) {
      assert.equal(rule.re.test(f.src), false, `${f.name} không được dùng ${rule.label} (Safari 15)`);
    }
    assert.equal(/\binnerHTML\b/.test(f.src), false, `${f.name} không được dùng innerHTML`);
  }

  assert.equal(/\/api\/thread\/.*\/send/.test(aiChatSrc), false, "ai-chat.js không được gọi endpoint /send");
  assert.equal(/\bsendText\s*\(/.test(aiChatSrc), false, "ai-chat.js không được gọi sendText()");
});
