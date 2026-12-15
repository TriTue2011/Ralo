// Kiểm thử cảm xúc (reaction): bảng chọn nét kiểu Zalo, viên số bám bong bóng, nút tròn ♡, bảng «ai thả gì» có lọc & gỡ, đối chiếu đa khoá, SSE realtime
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appSrc = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const sseSrc = fs.readFileSync(path.join(ROOT, "static/zalo/sse.js"), "utf8");
const emojiSrc = fs.readFileSync(path.join(ROOT, "static/zalo/emoji.js"), "utf8");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");

function matchesSingleSelector(el, sel) {
  if (!el || el.nodeType !== 1) return false;
  let rest = sel.trim();
  const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
  if (tagMatch) {
    if (el.tagName.toLowerCase() !== tagMatch[0].toLowerCase()) return false;
    rest = rest.slice(tagMatch[0].length);
  }
  while (rest.length) {
    if (rest[0] === ".") {
      const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
      if (!m || !el.classList.contains(m[0])) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === "#") {
      const m = rest.slice(1).match(/^[a-zA-Z0-9_-]+/);
      if (!m || el.id !== m[0]) return false;
      rest = rest.slice(1 + m[0].length);
    } else if (rest[0] === "[") {
      const end = rest.indexOf("]");
      if (end < 0) return false;
      const inner = rest.slice(1, end);
      const eq = inner.indexOf("=");
      if (eq < 0) {
        if (el.getAttribute(inner.trim()) === null) return false;
      } else {
        const attr = inner.slice(0, eq).trim();
        let val = inner.slice(eq + 1).trim();
        if ((val.startsWith('"') && val.endsWith('"')) || (val.startsWith("'") && val.endsWith("'"))) {
          val = val.slice(1, -1);
        }
        if (el.getAttribute(attr) !== val) return false;
      }
      rest = rest.slice(end + 1);
    } else {
      return false;
    }
  }
  return true;
}

function matchesSelectorChain(el, selector) {
  const parts = selector.trim().split(/\s+/).filter(Boolean);
  if (!parts.length || !matchesSingleSelector(el, parts[parts.length - 1])) return false;
  let cur = el.parentNode;
  for (let i = parts.length - 2; i >= 0; i -= 1) {
    while (cur && !matchesSingleSelector(cur, parts[i])) cur = cur.parentNode;
    if (!cur) return false;
    cur = cur.parentNode;
  }
  return true;
}

function makeDom() {
  const byId = new Map();
  const docListeners = new Map();

  class El {
    constructor(tag, doc) {
      this.tagName = tag.toUpperCase();
      this._doc = doc;
      this.parentNode = null;
      this.children = [];
      this.attributes = {};
      this.dataset = {};
      this.style = { cssText: "" };
      this.className = "";
      this.disabled = false;
      this._classes = new Set();
      this._listeners = new Map();
    }
    get hidden() { return Object.prototype.hasOwnProperty.call(this.attributes, "hidden"); }
    set hidden(v) {
      if (v) this.attributes.hidden = "";
      else delete this.attributes.hidden;
    }
    setAttribute(k, v) {
      if (k === "hidden") {
        this.hidden = v !== false && v !== null && v !== undefined;
        return;
      }
      const val = String(v);
      this.attributes[k] = val;
      if (k === "id") {
        this.id = val;
        this._doc._byId.set(val, this);
      } else if (k === "class") {
        this.className = val;
      } else if (k.startsWith("data-")) {
        const key = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        this.dataset[key] = val;
      }
    }
    getAttribute(k) {
      if (k === "id" && this.id !== undefined) return this.id;
      if (k === "class") return this.className;
      return Object.prototype.hasOwnProperty.call(this.attributes, k) ? this.attributes[k] : null;
    }
    get classList() {
      const self = this;
      return {
        add: (...c) => c.forEach((x) => {
          if (!x) return;
          self._classes.add(x);
          const parts = new Set(self.className.split(/\s+/).filter(Boolean));
          parts.add(x);
          self.className = [...parts].join(" ");
        }),
        remove: (...c) => c.forEach((x) => {
          self._classes.delete(x);
          self.className = self.className.split(/\s+/).filter((p) => p && p !== x).join(" ");
        }),
        toggle: (c, force) => {
          const on = force === undefined ? !self.classList.contains(c) : Boolean(force);
          if (on) self.classList.add(c);
          else self.classList.remove(c);
          return on;
        },
        contains: (c) => self._classes.has(c) || self.className.split(/\s+/).filter(Boolean).includes(c),
      };
    }
    set textContent(v) { this.children = [{ nodeType: 3, textContent: String(v), parentNode: this }]; }
    get textContent() { return this.children.map((c) => c.textContent || "").join(""); }
    get isConnected() {
      let cur = this;
      while (cur) {
        if (cur === this._doc.body) return true;
        cur = cur.parentNode;
      }
      return false;
    }
    contains(node) {
      let cur = node;
      while (cur) {
        if (cur === this) return true;
        cur = cur.parentNode;
      }
      return false;
    }
    append(...nodes) {
      for (const n of nodes) {
        if (n == null || n === false) continue;
        const node = n.nodeType ? n : { nodeType: 3, textContent: String(n) };
        if (node.parentNode && Array.isArray(node.parentNode.children)) {
          node.parentNode.children = node.parentNode.children.filter((x) => x !== node);
        }
        node.parentNode = this;
        this.children.push(node);
      }
    }
    replaceChildren(...nodes) {
      for (const c of this.children) c.parentNode = null;
      this.children = [];
      this.append(...nodes);
    }
    remove() {
      if (this.id && this._doc._byId.get(this.id) === this) this._doc._byId.delete(this.id);
      if (this.parentNode && Array.isArray(this.parentNode.children)) {
        this.parentNode.children = this.parentNode.children.filter((x) => x !== this);
        this.parentNode = null;
      }
    }
    addEventListener(name, fn) {
      if (!this._listeners.has(name)) this._listeners.set(name, []);
      this._listeners.get(name).push(fn);
    }
    removeEventListener(name, fn) {
      const list = this._listeners.get(name);
      if (!list) return;
      this._listeners.set(name, list.filter((f) => f !== fn));
    }
    dispatchEvent(ev = {}) {
      if (!ev.target) ev.target = this;
      if (!ev.stopPropagation) ev.stopPropagation = () => { ev._stopped = true; };
      if (!ev.preventDefault) ev.preventDefault = () => {};
      let cur = this;
      while (cur) {
        ev.currentTarget = cur;
        const list = (cur._listeners && cur._listeners.get(ev.type)) || [];
        for (const fn of [...list]) fn.call(cur, ev);
        if (ev._stopped) break;
        cur = cur.parentNode;
      }
    }
    click() {
      this.dispatchEvent({ type: "click", target: this });
    }
    getBoundingClientRect() {
      return { left: 100, top: 100, right: 160, bottom: 130, width: 60, height: 30 };
    }
    querySelectorAll(selector) {
      const out = [];
      const walk = (node) => {
        for (const c of node.children || []) {
          if (c.nodeType === 1) {
            if (matchesSelectorChain(c, selector)) out.push(c);
            walk(c);
          }
        }
      };
      walk(this);
      return out;
    }
    querySelector(selector) { return this.querySelectorAll(selector)[0] || null; }
    get nodeType() { return 1; }
  }

  const doc = {
    title: "Ralo",
    hidden: false,
    _byId: byId,
    createElement: (tag) => new El(tag, doc),
    createElementNS: (_ns, tag) => new El(tag, doc),
    createTextNode: (t) => ({ nodeType: 3, textContent: String(t), parentNode: null }),
    getElementById: (id) => {
      if (byId.has(id)) return byId.get(id);
      if (id === "rx-sheet") return null;
      const el = new El("div", doc);
      el.id = id;
      byId.set(id, el);
      return el;
    },
    addEventListener: (name, fn) => {
      if (!docListeners.has(name)) docListeners.set(name, []);
      docListeners.get(name).push(fn);
    },
    removeEventListener: (name, fn) => {
      const list = docListeners.get(name);
      if (!list) return;
      docListeners.set(name, list.filter((f) => f !== fn));
    },
    dispatchEvent: (ev) => {
      const list = docListeners.get(ev.type) || [];
      for (const fn of [...list]) fn(ev);
    },
  };
  doc.body = new El("body", doc);
  for (const id of ["dot-chats", "dot-watch"]) doc.getElementById(id);
  return doc;
}

function extractSlices() {
  const hStart = appSrc.indexOf("function h(tag, props, ...kids)");
  const hEnd = appSrc.indexOf("// replaceChildren(null)", hStart);
  const putLine = appSrc.slice(hEnd, appSrc.indexOf("\n", appSrc.indexOf("const put =", hEnd)) + 1);
  const hBlock = appSrc.slice(hStart, hEnd) + "\n" + putLine;

  const typeParamStart = appSrc.indexOf("const typeParam = () =>");
  const typeParamLine = appSrc.slice(typeParamStart, appSrc.indexOf("\n", typeParamStart) + 1);

  const reactStart = appSrc.indexOf("const msgRaw = (m) =>");
  const reactEnd = appSrc.indexOf("setInterval(noOverlap(() => { if (S.cur && !document.hidden) return loadReactions(); }), 4000);", reactStart);

  const badgeStart = appSrc.indexOf("function renderBadges()");
  const badgeEnd = appSrc.indexOf("\n}\n", badgeStart) + 3;

  const sseStart = appSrc.indexOf("let sseRecovery = null;");
  const convEnd = appSrc.indexOf("// ---- đăng nhập QR", sseStart);

  assert.ok(hStart > 0 && hEnd > hStart);
  assert.ok(typeParamStart > 0);
  assert.ok(reactStart > 0 && reactEnd > reactStart, "trích được khối reaction trong app.js");
  assert.ok(badgeStart > 0 && badgeEnd > badgeStart && sseStart > 0 && convEnd > sseStart, "trích được khối SSE trong app.js");

  return {
    hBlock,
    typeParamLine,
    reactBlock: appSrc.slice(reactStart, reactEnd),
    sseConvBlock: appSrc.slice(badgeStart, badgeEnd) + "\n" + appSrc.slice(sseStart, convEnd),
  };
}

function buildRuntime({ customApi, people } = {}) {
  const doc = makeDom();
  const sources = [];
  class FakeEventSource {
    constructor(url) { this.url = url; this.listeners = {}; this.closed = false; sources.push(this); }
    addEventListener(name, fn) { this.listeners[name] = fn; }
    emit(name, data = "") { this.listeners[name]?.({ data }); }
    open() { this.onopen?.(); }
    error() { this.onerror?.(); }
    close() { this.closed = true; }
  }
  const win = { EventSource: FakeEventSource, addEventListener: () => {}, innerWidth: 1280, innerHeight: 800 };
  const fakeSetTimeout = (fn, ms) => { const t = setTimeout(fn, ms); if (t.unref) t.unref(); return t; };
  const fakeClearTimeout = (t) => clearTimeout(t);
  const sseMod = { exports: {} };
  vm.runInNewContext(sseSrc, { module: sseMod, setTimeout: fakeSetTimeout, clearTimeout: fakeClearTimeout, window: win });
  win.ZaloSse = sseMod.exports;

  const peopleMap = new Map(Object.entries(people || {}));
  const S = {
    tab: "chats",
    uid: "10001",
    me: { id: "10001", name: "Tôi", avatar: "" },
    cur: { id: "20002", type: "user", name: "An" },
    msgs: [],
    groups: [],
    conv: {},
    convReady: true,
    sse: false,
    sseSeen: 0,
    lastTime: 0,
    people: peopleMap,
    profileUntil: new Map(),
    removedThreads: new Set(),
    reacts: {},
    _reactsJson: "",
    sel: null,
  };

  const toasts = [];
  let renderMsgsCount = 0;
  const apiCalls = [];

  const slices = extractSlices();
  const code = [
    slices.hBlock,
    slices.typeParamLine,
    slices.reactBlock,
    slices.sseConvBlock,
    "globalThis.__camXuc = { myReactionKey, reactKey, REACT_EMOJI, QUICK_KEYS, REACTIONS, summarizeReactions, openReactionSheet, closeReactionSheet, removeReaction, reactionBarFor, getSseRecovery: () => sseRecovery };",
  ].join("\n");

  const context = {
    S,
    document: doc,
    window: win,
    Date: { now: () => 1_700_000_000_000 },
    setTimeout: fakeSetTimeout,
    clearTimeout: fakeClearTimeout,
    $: (id) => doc.getElementById(id),
    rowKey: (r) => (r.type || r.thread_type) + "|" + (r.id || r.thread_id),
    unreadTotal: () => 0,
    strangerList: () => [],
    isRealName: (v, id) => !!String(v || "").trim() && String(v).trim() !== String(id || ""),
    personOf: (val, row) => {
      const id = String((val && typeof val === "object" ? (val.id || val.userId || val.uid) : val) || "");
      const top = ((row && row.top_members) || []).find((m) => String(m.id) === id) || {};
      const cached = peopleMap.get(id) || {};
      const me = id === S.uid ? S.me : {};
      return { id, name: top.name || cached.name || me.name || "", avatar: top.avatar || cached.avatar || me.avatar || "" };
    },
    displayName: (p) => (p && p.name) || (p && p.id) || "",
    avatar: (p) => {
      const av = doc.createElement("span");
      av.className = "av sm";
      av.textContent = p && p.avatar ? "" : ((p && (p.name || p.id)) || "?").slice(0, 1);
      if (p && p.avatar) {
        const img = doc.createElement("img");
        img.setAttribute("src", p.avatar);
        av.append(img);
      }
      return av;
    },
    queueProfiles: () => {},
    isVideoMsg: () => false,
    isImageMsg: () => false,
    uiConfirm: async () => true,
    toast: (msg) => toasts.push(msg),
    showPane: () => {},
    stopPoll: () => {},
    hidePinBar: () => {},
    closeLightbox: () => {},
    closeChatSearch: () => {},
    syncInfo: () => {},
    loadPins: async () => {},
    loadGroupPins: async () => {},
    loadCalls: () => {},
    loadFiles: async () => {},
    mergeMsgs: () => false,
    renderMsgs: () => { renderMsgsCount += 1; },
    renderList: () => {},
    renderWatch: () => {},
    refreshPeople: () => {},
    onMessageEvent: () => {},
    isZaloTtlExpired: () => false,        // khối tự huỷ nằm ngoài đoạn trích; tin thử không có ttl
    isArchivedHiddenMsg: () => false,
    isShowExpiredEnabled: () => false,
    api: async (url, method, body) => {
      apiCalls.push({ url, method: method || "GET", body });
      if (customApi) return customApi(url, method, body);
      if (url === "/api/conversations") return { threads: [] };
      if (url.startsWith("/api/reaction/list")) return { reactions: {} };
      return { ok: true };
    },
  };
  vm.runInNewContext(emojiSrc, context);
  win.Emoji = context.Emoji;
  vm.runInNewContext(code, context);

  return {
    S,
    doc,
    context,
    sources,
    toasts,
    apiCalls,
    get renderMsgsCount() { return renderMsgsCount; },
    resetRenderCount() { renderMsgsCount = 0; },
  };
}

const iconAlt = (el) => el.querySelector("img.rx-img")?.getAttribute("alt") || el.textContent;
const iconSrc = (el) => el.querySelector("img.rx-img")?.getAttribute("src") || "";

test("1. reactChips vẽ viên số tổng hợp + nút tròn ♡, gộp nguồn mã dây & tên khoá, đánh dấu mine cho S.uid", () => {
  const rt = buildRuntime();
  const m = { id: "m-1", raw: { msgId: "m-1", cliMsgId: "c-1" } };
  rt.S.reacts = {
    "m-1": {
      "10001": "/-heart",
      "20002": "heart",
      "30003": ":-h",
      "40004": "/-strong",
    },
  };

  const el = rt.context.reactChips(m);
  assert.ok(el, "phải vẽ khối .rchips");
  assert.equal(el.className, "rchips");

  const pill = el.querySelector(".rpill");
  const quick = el.querySelector(".rquick");
  assert.ok(pill, "có viên số .rpill");
  assert.ok(quick, "có nút tròn .rquick");
  assert.equal(pill.classList.contains("mine"), true, "viên số có class mine khi S.uid đã thả");
  assert.equal(pill.getAttribute("data-total"), "4");

  const rxEls = [...pill.querySelectorAll(".rpill-icons .rx-e")];
  assert.deepEqual(rxEls.map(iconAlt), ["❤️", "👍", "😡"], "nhiều nhất trước (❤️=2), hòa thì ưu tiên bộ nhanh (👍 trước 😡)");
  assert.deepEqual(rxEls.map(iconSrc), [
    "/ui/zalo-pc/reactions/heart.svg",
    "/ui/zalo-pc/reactions/like.svg",
    "/ui/zalo-pc/reactions/rage.svg",
  ]);
  assert.equal(pill.querySelector(".rpill-n").textContent, "4");
  assert.equal(rt.context.__camXuc.myReactionKey(m), "heart");
});

test("2. Đối chiếu khoá tin qua msgId, globalMsgId, và cliMsgId khớp reactChips & myReactionKey", () => {
  const rt = buildRuntime();

  const mByMsgId = { id: "101", raw: { msgId: "101", globalMsgId: "g-101", cliMsgId: "c-101" } };
  const mByGlobal = { id: "0", global_msg_id: "g-202", raw: { msgId: "0", globalMsgId: "g-202", cliMsgId: "c-202" } };
  const mByCli = { client_id: "c-303", raw: { msgId: "0", cliMsgId: "c-303" } };

  rt.S.reacts = {
    "101": { "10001": "/-heart" },
    "g-202": { "10001": "like" },
    "c-303": { "10001": ":>" },
  };

  assert.deepEqual([...rt.context.reactKeys(mByMsgId)], ["101", "g-101", "c-101"]);
  assert.deepEqual([...rt.context.reactKeys(mByGlobal)], ["g-202", "c-202"]);
  assert.deepEqual([...rt.context.reactKeys(mByCli)], ["c-303"]);

  assert.equal(rt.context.__camXuc.myReactionKey(mByMsgId), "heart");
  assert.equal(rt.context.__camXuc.myReactionKey(mByGlobal), "like");
  assert.equal(rt.context.__camXuc.myReactionKey(mByCli), "haha");

  const pillMsgId = rt.context.reactChips(mByMsgId).querySelector(".rpill");
  const pillGlobal = rt.context.reactChips(mByGlobal).querySelector(".rpill");
  const pillCli = rt.context.reactChips(mByCli).querySelector(".rpill");
  assert.equal(iconAlt(pillMsgId), "❤️");
  assert.equal(iconSrc(pillMsgId), "/ui/zalo-pc/reactions/heart.svg");
  assert.equal(iconAlt(pillGlobal), "👍");
  assert.equal(iconSrc(pillGlobal), "/ui/zalo-pc/reactions/like.svg");
  assert.equal(iconAlt(pillCli), "😆");
  assert.equal(iconSrc(pillCli), "/ui/zalo-pc/reactions/smile.svg");
});

test("3. SSE reaction: người khác thả, chính mình thả từ điện thoại (nhóm tiền tố g), gỡ cảm xúc, bỏ qua hội thoại khác", async () => {
  let listCalls = 0;
  const rt = buildRuntime({
    customApi: async (url) => {
      if (url.startsWith("/api/reaction/list")) {
        listCalls += 1;
        return { reactions: rt.S.reacts };
      }
      if (url === "/api/conversations") return { threads: [] };
      return { ok: true };
    },
  });

  const m1 = { id: "501", raw: { msgId: "501", cliMsgId: "cli-501" } };
  rt.S.msgs = [m1];
  rt.context.connectSse();
  rt.sources[0].open();
  await new Promise((r) => setImmediate(r));

  // a) Chat 1-1: người khác thả cảm xúc
  rt.resetRenderCount();
  listCalls = 0;
  rt.sources[0].emit("reaction", JSON.stringify({
    thread_type: 0,
    thread_id: "20002",
    message_id: "501",
    cli_msg_id: "cli-501",
    sender_id: "20002",
    icon: "/-strong",
  }));
  assert.equal(rt.S.reacts["501"]["20002"], "/-strong");
  assert.equal(rt.renderMsgsCount, 1, "nhận SSE reaction phải vẽ lại tin nhắn ngay");
  assert.equal(listCalls, 1, "sau SSE reaction hợp lệ gọi loadReactions()");
  const ssePill1 = rt.context.reactChips(m1).querySelector(".rpill");
  assert.equal(iconAlt(ssePill1), "👍");
  assert.equal(iconSrc(ssePill1), "/ui/zalo-pc/reactions/like.svg");

  // b) Hội thoại khác bị bỏ qua
  rt.resetRenderCount();
  listCalls = 0;
  rt.sources[0].emit("reaction", JSON.stringify({
    thread_type: 0,
    thread_id: "99999",
    message_id: "501",
    sender_id: "99999",
    icon: "/-heart",
  }));
  rt.sources[0].emit("reaction", JSON.stringify({
    thread_type: 1,
    thread_id: "20002",
    message_id: "501",
    sender_id: "99999",
    icon: "/-heart",
  }));
  assert.equal(rt.S.reacts["501"]["99999"], undefined);
  assert.equal(rt.renderMsgsCount, 0);
  assert.equal(listCalls, 0);

  // c) Chuyển sang nhóm, chính mình thả từ điện thoại (thread_type: 1, tiền tố "g")
  rt.S.cur = { id: "720717", type: "group", name: "Nhóm test" };
  const gm = { id: "800", raw: { msgId: "800", cliMsgId: "cli-800" } };
  rt.S.msgs = [gm];
  rt.S.reacts = { "cli-800": { "10001": "/-strong" } };
  rt.resetRenderCount();

  rt.sources[0].emit("reaction", JSON.stringify({
    data: {
      thread_type: 1,
      thread_id: "g720717",
      message_id: "800",
      cli_msg_id: "cli-800",
      sender_id: "10001",
      icon: "/-heart",
    },
  }));
  assert.equal(rt.S.reacts["800"]["10001"], "/-heart");
  assert.equal(rt.S.reacts["cli-800"]["10001"], "/-heart", "cập nhật đồng thời khoá cliMsgId cũ nếu tồn tại");
  assert.equal(rt.renderMsgsCount, 1);
  const chipWrap = rt.context.reactChips(gm);
  const gmPill = chipWrap.querySelector(".rpill");
  assert.equal(iconAlt(gmPill), "❤️");
  assert.equal(iconSrc(gmPill), "/ui/zalo-pc/reactions/heart.svg");
  assert.equal(gmPill.classList.contains("mine"), true);

  // d) Gỡ cảm xúc (icon: "") phải xoá ở cả khoá mới và cli_msg_id
  rt.resetRenderCount();
  rt.sources[0].emit("reaction", JSON.stringify({
    thread_type: "group",
    thread_id: "720717",
    message_id: "800",
    cli_msg_id: "cli-800",
    sender_id: "10001",
    icon: "",
  }));
  assert.equal(rt.S.reacts["800"], undefined);
  assert.equal(rt.S.reacts["cli-800"], undefined);
  assert.equal(rt.context.reactChips(gm), null);
  assert.equal(rt.renderMsgsCount, 1);

  // e) JSON hỏng không làm văng lỗi
  assert.doesNotThrow(() => rt.sources[0].emit("reaction", "{broken-json"));
});

test("4. SSE onRecover khi đang mở hội thoại gọi loadReactions()", async () => {
  let listCalls = 0;
  const rt = buildRuntime({
    customApi: async (url) => {
      if (url.startsWith("/api/reaction/list")) {
        listCalls += 1;
        return { reactions: {} };
      }
      return { threads: [], messages: [] };
    },
  });
  rt.context.connectSse();
  rt.sources[0].open();
  await new Promise((r) => setImmediate(r));
  listCalls = 0;

  rt.context.__camXuc.getSseRecovery().resume();
  await new Promise((r) => setImmediate(r));
  await new Promise((r) => setImmediate(r));
  assert.equal(listCalls, 1, "onRecover khi S.cur đang mở phải gọi loadReactions()");
});

test("5. reactTo(m, 'heart') khi API thành công cập nhật UI ngay và gọi loadReactions(); khi lỗi giữ nguyên", async () => {
  let listCalls = 0;
  let shouldFail = false;
  const rt = buildRuntime({
    customApi: async (url) => {
      if (url === "/api/svc/add_reaction") {
        return shouldFail ? { error: "Mất kết nối" } : { ok: true };
      }
      if (url.startsWith("/api/reaction/list")) {
        listCalls += 1;
        return { reactions: { "901": { "10001": "/-heart" } } };
      }
      return { ok: true };
    },
  });

  const m = { id: "901", raw: { msgId: "901", cliMsgId: "cli-901" } };
  rt.S.msgs = [m];

  await rt.context.reactTo(m, "heart");
  const postCall = rt.apiCalls.find((c) => c.url === "/api/svc/add_reaction");
  assert.ok(postCall);
  assert.deepEqual(Object.assign({}, postCall.body), {
    thread_id: "20002",
    type: "user",
    icon: "heart",
    msg_id: "901",
    cli_msg_id: "cli-901",
  });
  assert.equal(rt.S.reacts["901"]["10001"], "/-heart", "cập nhật S.reacts ngay lập tức với mã dây /-heart");
  assert.equal(rt.context.__camXuc.myReactionKey(m), "heart");
  const pill5 = rt.context.reactChips(m).querySelector(".rpill");
  assert.equal(iconAlt(pill5), "❤️");
  assert.equal(iconSrc(pill5), "/ui/zalo-pc/reactions/heart.svg");
  assert.ok(rt.renderMsgsCount >= 1, "đã vẽ lại danh sách tin nhắn");
  assert.equal(listCalls, 1, "đã gọi loadReactions()");
  assert.equal(rt.toasts.at(-1), "Đã thả cảm xúc");

  // Trường hợp API lỗi: không tự ghi vào S.reacts
  shouldFail = true;
  rt.S.reacts = {};
  rt.resetRenderCount();
  listCalls = 0;
  await rt.context.reactTo(m, "like");
  assert.deepEqual(Object.assign({}, rt.S.reacts), {});
  assert.equal(rt.renderMsgsCount, 0);
  assert.equal(listCalls, 0);
  assert.equal(rt.toasts.at(-1), "Lỗi thả cảm xúc: Mất kết nối");
});

test("6. Viên số tổng hợp tối đa 3 biểu tượng (nhiều nhất trước) + tổng số (vd «👍😂 3», «😎 2») và không hiện viên khi trống", () => {
  const rt = buildRuntime();
  const mEmpty = { id: "m-empty", raw: { msgId: "m-empty", cliMsgId: "c-empty" } };
  assert.equal(rt.context.reactChips(mEmpty), null);

  const mMany = { id: "m-many", raw: { msgId: "m-many", cliMsgId: "c-many" } };
  rt.S.reacts = {
    "m-many": {
      u1: "b-)", // sunglasses: 1
      u2: ":')", // tears_of_joy: 2
      u3: ":')",
      u4: "/-strong", // like: 3
      u5: "/-strong",
      u6: "/-strong",
      u7: "/-heart", // heart: 1
    },
  };
  const wrapMany = rt.context.reactChips(mMany);
  const pillMany = wrapMany.querySelector(".rpill");
  const iconsManyEls = [...pillMany.querySelectorAll(".rpill-icons .rx-e")];
  assert.deepEqual(iconsManyEls.map(iconAlt), ["👍", "😂", "❤️"], "chỉ lấy tối đa 3 loại: 👍(3), 😂(2), ❤️(1 ưu tiên bộ nhanh hơn 😎)");
  assert.deepEqual(iconsManyEls.map(iconSrc), [
    "/ui/zalo-pc/reactions/like.svg",
    "/ui/zalo-pc/emoji-64/row-3-column-42.png",
    "/ui/zalo-pc/reactions/heart.svg",
  ]);
  assert.equal(pillMany.querySelector(".rpill-n").textContent, "7");
  assert.equal(pillMany.getAttribute("data-total"), "7");

  const mTwoSame = { id: "m-cool", raw: { msgId: "m-cool", cliMsgId: "c-cool" } };
  rt.S.reacts["m-cool"] = { u1: "b-)", u2: "b-)" };
  const pillTwo = rt.context.reactChips(mTwoSame).querySelector(".rpill");
  const iconsTwoEls = [...pillTwo.querySelectorAll(".rpill-icons .rx-e")];
  assert.deepEqual(iconsTwoEls.map(iconAlt), ["😎"]);
  assert.deepEqual(iconsTwoEls.map(iconSrc), ["/ui/zalo-pc/emoji-64/row-2-column-42.png"]);
  assert.equal(pillTwo.querySelector(".rpill-n").textContent, "2");
});

test("7. Bảng chọn cảm xúc nét: bộ 6 Zalo nhanh ❤️👍😆😮😭😡, lưới 54 cảm xúc, CSS phông emoji cỡ lớn không transform", () => {
  const rt = buildRuntime();
  const quickEmojis = [...rt.context.__camXuc.QUICK_KEYS].map((k) => rt.context.__camXuc.REACTIONS.find((r) => r.key === k).emoji);
  assert.deepEqual(quickEmojis, ["❤️", "👍", "😆", "😮", "😭", "😡"]);
  assert.equal(rt.context.__camXuc.REACTIONS.length, 54);

  const m = { id: "m-bar", raw: { msgId: "m-bar", cliMsgId: "c-bar" } };
  rt.S.reacts = { "m-bar": { "10001": "/-heart" } };
  const bar = rt.context.__camXuc.reactionBarFor(m, null);
  const quickBtns = [...bar.querySelectorAll(".rx-row .rx-b")];
  assert.equal(quickBtns.length, 6);
  assert.deepEqual(quickBtns.map(iconSrc), [
    "/ui/zalo-pc/reactions/heart.svg",
    "/ui/zalo-pc/reactions/like.svg",
    "/ui/zalo-pc/reactions/smile.svg",
    "/ui/zalo-pc/reactions/surprised.svg",
    "/ui/zalo-pc/reactions/cry.svg",
    "/ui/zalo-pc/reactions/rage.svg",
  ]);
  assert.ok(bar.querySelector(".rx-more"), "có nút + mở bảng đầy đủ");
  assert.ok(bar.querySelector(".rx-remove"), "có nút trái tim gạch chéo khi mình đã thả");
  assert.equal(bar.querySelector(".rx-all").hidden, true);
  bar.querySelector(".rx-more").click();
  assert.equal(bar.querySelector(".rx-all").hidden, false);
  const allBtns = [...bar.querySelectorAll(".rx-all .rx-b")];
  assert.equal(allBtns.length, 54);
  const sunglassesBtn = allBtns.find((b) => b.getAttribute("data-key") === "sunglasses");
  const joyBtn = allBtns.find((b) => b.getAttribute("data-key") === "tears_of_joy");
  assert.equal(iconSrc(sunglassesBtn), "/ui/zalo-pc/emoji-64/row-2-column-42.png");
  assert.equal(iconSrc(joyBtn), "/ui/zalo-pc/emoji-64/row-3-column-42.png");

  // Khi chưa thả cảm xúc thì ẩn nút gỡ trái tim gạch chéo
  rt.S.reacts = {};
  const barNoMine = rt.context.__camXuc.reactionBarFor(m, null);
  assert.equal(barNoMine.querySelector(".rx-remove"), null);

  // Kiểm tra CSS: phông màu hệ thống + cỡ >= 28px trong lưới + hàng nhanh to hơn + không dùng transform: scale
  assert.match(appCss, /--emoji-font:[^;]*Apple Color Emoji[^;]*Segoe UI Emoji[^;]*Noto Color Emoji/);
  assert.match(appCss, /\.rx-all \.rx-b[^{]*\{[^}]*font-size:\s*1\.875rem/);
  assert.match(appCss, /\.rx-row \.rx-b[^{]*\{[^}]*font-size:\s*2\.125rem/);
  assert.equal(/\.rx-b:hover[^{]*\{[^}]*transform:\s*scale/i.test(appCss), false, "không dùng transform: scale gây mờ");
});

test("8. Bấm viên số mở bảng «ai thả gì» có hàng nhanh + nút + + trái tim gạch chéo, thẻ lọc và dòng của mình có «Gỡ»", () => {
  const rt = buildRuntime({
    people: {
      "10001": { name: "Minh Tú", avatar: "https://example.invalid/me.jpg" },
      "20002": { name: "Lan Anh", avatar: "https://example.invalid/lan.jpg" },
      "30003": { name: "Quốc Bảo", avatar: "" },
    },
  });
  const m = { id: "m-sheet", raw: { msgId: "m-sheet", cliMsgId: "c-sheet" } };
  rt.S.msgs = [m];
  rt.S.reacts = {
    "m-sheet": {
      "20002": "/-strong",
      "10001": "/-heart",
      "30003": "/-strong",
    },
  };

  const chips = rt.context.reactChips(m);
  chips.querySelector(".rpill").click();

  const sheetBg = rt.doc.getElementById("rx-sheet");
  assert.ok(sheetBg, "bảng #rx-sheet phải được mở");
  assert.equal(sheetBg.querySelectorAll(".rxsheet-head .rx-row .rx-b").length, 6);
  assert.ok(sheetBg.querySelector(".rxsheet-head .rx-more"));
  assert.ok(sheetBg.querySelector(".rxsheet-head .rx-remove"));

  const tabs = sheetBg.querySelectorAll(".rxsheet-tabs .rxtab");
  assert.equal(tabs.length, 3, "Tất cả 3 + 👍 2 + ❤️ 1");
  assert.equal(tabs[0].textContent, "Tất cả 3");
  assert.equal(tabs[0].getAttribute("data-filter"), "all");
  assert.equal(tabs[0].getAttribute("aria-selected"), "true");
  assert.equal(tabs[1].getAttribute("data-filter"), "like");
  assert.equal(iconAlt(tabs[1]), "👍");
  assert.equal(iconSrc(tabs[1]), "/ui/zalo-pc/reactions/like.svg");
  assert.equal(tabs[1].querySelector(".rxtab-n").textContent, "2");
  assert.equal(tabs[2].getAttribute("data-filter"), "heart");
  assert.equal(iconAlt(tabs[2]), "❤️");
  assert.equal(iconSrc(tabs[2]), "/ui/zalo-pc/reactions/heart.svg");
  assert.equal(tabs[2].querySelector(".rxtab-n").textContent, "1");

  const rows = sheetBg.querySelectorAll(".rxsheet-list .rxrow");
  assert.equal(rows.length, 3);
  assert.equal(rows[0].getAttribute("data-uid"), "10001", "dòng của mình đứng đầu");
  assert.equal(rows[0].classList.contains("mine"), true, "dòng của mình tô nền .mine");
  assert.ok(rows[0].querySelector(".rxrow-name").textContent.includes("Minh Tú"));
  assert.ok(rows[0].querySelector(".av"), "có ảnh đại diện");
  assert.ok(rows[0].querySelector(".rxrow-rm"), "dòng của mình có nút Gỡ");
  assert.equal(rows[0].querySelector(".rxrow-rm").textContent, "Gỡ");
  assert.equal(iconAlt(rows[0].querySelector(".rxrow-react")), "❤️");
  assert.equal(iconSrc(rows[0].querySelector(".rxrow-react")), "/ui/zalo-pc/reactions/heart.svg");
  assert.equal(rows[0].querySelector(".rxrow-cnt").textContent, "1");

  assert.equal(rows[1].getAttribute("data-uid"), "20002");
  assert.equal(rows[1].classList.contains("mine"), false);
  assert.equal(rows[1].querySelector(".rxrow-name").textContent, "Lan Anh");
  assert.equal(iconAlt(rows[1].querySelector(".rxrow-react")), "👍");
  assert.equal(iconSrc(rows[1].querySelector(".rxrow-react")), "/ui/zalo-pc/reactions/like.svg");
  assert.equal(rows[1].querySelector(".rxrow-rm"), null, "dòng người khác không có nút Gỡ");
});

test("9. Lọc theo thẻ trong bảng «ai thả gì» và đóng bảng bằng Escape / bấm nền", () => {
  const rt = buildRuntime({
    people: {
      "10001": { name: "Minh Tú", avatar: "" },
      "20002": { name: "Lan Anh", avatar: "" },
    },
  });
  const m = { id: "m-filter", raw: { msgId: "m-filter", cliMsgId: "c-filter" } };
  rt.S.msgs = [m];
  rt.S.reacts = {
    "m-filter": {
      "10001": "/-heart",
      "20002": "/-strong",
    },
  };

  rt.context.reactChips(m).querySelector(".rpill").click();
  const sheetBg = rt.doc.getElementById("rx-sheet");

  sheetBg.querySelector('.rxtab[data-filter="like"]').click();
  assert.equal(sheetBg.querySelector('.rxtab[data-filter="like"]').getAttribute("aria-selected"), "true");
  let rows = sheetBg.querySelectorAll(".rxrow");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].getAttribute("data-uid"), "20002");

  sheetBg.querySelector('.rxtab[data-filter="all"]').click();
  assert.equal(sheetBg.querySelectorAll(".rxrow").length, 2);

  // Bấm phím Escape để đóng
  rt.doc.dispatchEvent({ type: "keydown", key: "Escape" });
  assert.equal(rt.doc.getElementById("rx-sheet"), null);

  // Mở lại rồi bấm nền tối .rxsheet-bg để đóng
  rt.context.reactChips(m).querySelector(".rpill").click();
  const bg2 = rt.doc.getElementById("rx-sheet");
  assert.ok(bg2);
  bg2.click();
  assert.equal(rt.doc.getElementById("rx-sheet"), null);
});

test("10. Thao tác «Gỡ» (nút Gỡ ở dòng mình & nút trái tim gạch chéo) gọi add_reaction rType=-1, cập nhật & đóng bảng", async () => {
  let shouldFail = false;
  const rt = buildRuntime({
    people: {
      "10001": { name: "Minh Tú", avatar: "" },
      "20002": { name: "Lan Anh", avatar: "" },
    },
    customApi: async (url) => {
      if (url === "/api/svc/add_reaction") {
        return shouldFail ? { error: "Lỗi mạng" } : { ok: true };
      }
      if (url.startsWith("/api/reaction/list")) return { reactions: rt.S.reacts };
      return { ok: true };
    },
  });

  const m = { id: "m-rm", raw: { msgId: "m-rm", cliMsgId: "c-rm" } };
  rt.S.msgs = [m];
  rt.S.reacts = { "m-rm": { "10001": "/-heart", "20002": "/-strong" } };

  rt.context.reactChips(m).querySelector(".rpill").click();
  const sheetBg = rt.doc.getElementById("rx-sheet");
  sheetBg.querySelector(".rxrow.mine .rxrow-rm").click();
  await new Promise((r) => setImmediate(r));

  const call = rt.apiCalls.find((c) => c.url === "/api/svc/add_reaction");
  assert.ok(call);
  assert.deepEqual(Object.assign({}, call.body), {
    thread_id: "20002",
    type: "user",
    icon: "none",
    r_type: -1,
    r_icon: "",
    msg_id: "m-rm",
    cli_msg_id: "c-rm",
  });
  assert.equal(rt.S.reacts["m-rm"]["10001"], undefined, "đã xóa cảm xúc của mình");
  assert.equal(rt.S.reacts["m-rm"]["20002"], "/-strong", "cảm xúc người khác vẫn còn");
  assert.equal(rt.doc.getElementById("rx-sheet").querySelectorAll(".rxrow").length, 1, "bảng tự cập nhật còn 1 người");
  assert.equal(rt.toasts.at(-1), "Đã gỡ cảm xúc");

  // Nếu chỉ còn 1 cảm xúc của mình và bấm nút trái tim gạch chéo .rx-remove -> đóng bảng
  rt.S.reacts = { "m-rm": { "10001": "/-heart" } };
  rt.context.reactChips(m).querySelector(".rpill").click();
  rt.doc.getElementById("rx-sheet").querySelector(".rxsheet-head .rx-remove").click();
  await new Promise((r) => setImmediate(r));
  assert.equal(rt.S.reacts["m-rm"], undefined);
  assert.equal(rt.doc.getElementById("rx-sheet"), null, "không còn cảm xúc ⇒ tự đóng bảng");

  // Khi API báo lỗi thì giữ nguyên trạng thái
  shouldFail = true;
  rt.S.reacts = { "m-rm": { "10001": "/-heart" } };
  await rt.context.__camXuc.removeReaction(m);
  assert.equal(rt.S.reacts["m-rm"]["10001"], "/-heart");
  assert.equal(rt.toasts.at(-1), "Lỗi gỡ cảm xúc: Lỗi mạng");
});
