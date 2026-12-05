// Kiểm thử W5: toggle Tắt/Bật trong renderP2AutoReply giữ nguyên recurrence và cliLang.
"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const appJs = fs.readFileSync(path.join(ROOT, "static/zalo/app.js"), "utf8");
const flush = () => new Promise((resolve) => setImmediate(resolve));
const flushN = async (n) => { for (let i = 0; i < n; i++) await flush(); };
const activeTimers = new Set();
test.afterEach(() => {
  for (const id of activeTimers) clearTimeout(id);
  activeTimers.clear();
});

function createServicesAppVm(catalogProvider, options = {}) {
  const byId = new Map();
  const railButtons = [];
  const confirmCalls = [];
  const fetchCalls = [];
  const confirmImpl = typeof options.confirm === "function"
    ? options.confirm
    : () => (options.confirm !== undefined ? Boolean(options.confirm) : true);

  function matchesCompound(el, comp) {
    if (!el || el.nodeType !== 1 || !comp) return false;
    let rest = comp;
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    while (rest.length > 0) {
      if (rest[0] === "#") {
        const m = rest.match(/^#([a-zA-Z0-9_-]+)/);
        if (!m || el.id !== m[1]) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === ".") {
        const m = rest.match(/^\.([a-zA-Z0-9_-]+)/);
        if (!m || !el.classList.contains(m[1])) return false;
        rest = rest.slice(m[0].length);
      } else if (rest[0] === "[") {
        const m = rest.match(/^\[([a-zA-Z0-9_-]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/);
        if (!m) return false;
        const attr = m[1];
        const expected = m[2] !== undefined ? m[2] : (m[3] !== undefined ? m[3] : m[4]);
        if (expected !== undefined) {
          if (el.getAttribute(attr) !== expected) return false;
        } else if (!el.hasAttribute(attr)) {
          return false;
        }
        rest = rest.slice(m[0].length);
      } else {
        return false;
      }
    }
    return true;
  }

  function matchesSelector(el, sel) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    const groups = String(sel).split(",").map((s) => s.trim()).filter(Boolean);
    for (const grp of groups) {
      const parts = grp.split(/\s+/).filter(Boolean);
      if (!parts.length) continue;
      if (!matchesCompound(el, parts[parts.length - 1])) continue;
      let idx = parts.length - 2;
      let cur = el.parentElement;
      while (idx >= 0 && cur) {
        if (matchesCompound(cur, parts[idx])) idx--;
        cur = cur.parentElement;
      }
      if (idx < 0) return true;
    }
    return false;
  }

  function makeEl(id, tag = "div", depth = 0) {
    const attrs = {};
    const classes = new Set();
    const listeners = {};
    const children = [];
    const el = {
      id: id || "",
      nodeType: tag === "#fragment" ? 11 : 1,
      tagName: tag.toUpperCase(),
      style: { cssText: "" },
      dataset: {},
      children,
      listeners,
      scrollTop: 0,
      scrollHeight: 100,
      clientHeight: 100,
      value: "",
      checked: false,
      disabled: false,
      parentElement: depth < 2 ? makeEl("", "div", depth + 1) : null,
      parentNode: depth < 2 ? makeEl("", "div", depth + 1) : null,
      classList: {
        add(...xs) { for (const x of xs) if (x) classes.add(x); attrs.class = Array.from(classes).join(" "); },
        remove(...xs) { for (const x of xs) classes.delete(x); attrs.class = Array.from(classes).join(" "); },
        toggle(x, f) {
          if (f === undefined) { if (classes.has(x)) classes.delete(x); else classes.add(x); }
          else if (f) classes.add(x);
          else classes.delete(x);
          attrs.class = Array.from(classes).join(" ");
          return classes.has(x);
        },
        contains(x) { return classes.has(x); },
        forEach(fn) { classes.forEach((c) => fn(c)); },
      },
      get className() { return Array.from(classes).join(" "); },
      set className(v) {
        classes.clear();
        for (const c of String(v || "").split(/\s+/).filter(Boolean)) classes.add(c);
        attrs.class = Array.from(classes).join(" ");
      },
      get hidden() { return "hidden" in attrs && attrs.hidden !== "false"; },
      set hidden(v) { if (v) attrs.hidden = ""; else delete attrs.hidden; },
      set innerHTML(v) { el._innerHTML = String(v); },
      get innerHTML() { return el._innerHTML || ""; },
      get textContent() {
        return children.map((c) => (c && c.textContent != null ? c.textContent : "")).join("");
      },
      set textContent(v) {
        children.length = 0;
        children.push({ nodeType: 3, textContent: String(v) });
      },
      setAttribute(k, v) {
        const s = v === true ? "" : String(v);
        attrs[k] = s;
        if (k === "id") { el.id = s; byId.set(s, el); }
        if (k === "class") el.className = s;
        if (k === "value") el.value = s;
        if (k === "checked") el.checked = true;
        if (k === "disabled") el.disabled = true;
        if (k.startsWith("data-")) {
          const camel = k.slice(5).replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
          el.dataset[camel] = s;
        }
      },
      getAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      hasAttribute(k) { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute(k) {
        delete attrs[k];
        if (k === "class") classes.clear();
        if (k === "checked") el.checked = false;
        if (k === "disabled") el.disabled = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({
          target: el,
          currentTarget: el,
          preventDefault() {},
          stopPropagation() {},
        }, e);
        for (const fn of listeners[ev.type] || []) fn.call(el, ev);
      },
      click() {
        el.dispatchEvent({ type: "click" });
      },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            for (const fc of c.children) {
              if (fc && fc.nodeType) { fc.parentElement = el; fc.parentNode = el; }
              children.push(fc);
            }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            children.push(c);
          } else {
            children.push({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      appendChild(c) { el.append(c); return c; },
      prepend(...cs) {
        for (let i = cs.length - 1; i >= 0; i--) {
          const c = cs[i];
          if (c == null || c === false) continue;
          if (c.nodeType) { c.parentElement = el; c.parentNode = el; }
          children.unshift(c.nodeType ? c : { nodeType: 3, textContent: String(c) });
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) { children.length = 0; el.append(...cs); },
      replaceWith(next) {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) {
          next.parentNode = p;
          next.parentElement = p;
          p.children[idx] = next;
        }
      },
      after() {},
      remove() {},
      focus() {},
      blur() {},
      setSelectionRange() {},
      closest(sel) {
        let cur = el;
        while (cur && cur.nodeType === 1) {
          if (matchesSelector(cur, sel)) return cur;
          cur = cur.parentElement;
        }
        return null;
      },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchesSelector(c, sel)) out.push(c);
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (id) attrs.id = id;
    return el;
  }

  for (const id of [
    "app", "rail", "me-btn", "dot-chats", "dot-calls", "dot-watch", "btn-cog",
    "listcol", "q", "btn-reload", "chips", "list", "list-foot",
    "mainpane", "pane-empty", "pane-chat", "chat-back", "chat-av", "chat-name", "chat-sub",
    "btn-call", "btn-video", "btn-info", "btn-report", "chat-notice", "msgs", "selbar", "composer",
    "file-in", "img-in", "btn-more", "btn-img", "btn-attach", "btn-sticker", "btn-rec",
    "btn-thread-svc", "btn-font", "msg-in", "btn-emoji", "btn-send", "btn-like", "emoji", "stickers",
    "pane-contacts", "contacts-title", "contacts-page", "pane-calls", "calls-sub", "calls-page",
    "pane-watch", "watch-sub", "watch-page", "pane-services", "svc-title", "svc-sub", "svc-page",
    "pane-settings", "set-page", "info", "vidwin", "callcard", "qr", "qr-choose", "qr-scan",
    "qr-slot", "qr-status", "qr-back", "qr-again", "toast",
  ]) {
    const node = makeEl(id);
    if (id.startsWith("pane-")) node.className = "pane";
    byId.set(id, node);
  }
  byId.get("svc-title").textContent = "Dịch vụ Ralo";

  const railSpecs = [
    { tab: "chats", icon: "chat" },
    { tab: "contacts", icon: "contact" },
    { tab: "calls", icon: "phone" },
    { tab: "watch", icon: "eye" },
    { tab: "services", icon: "grid", ariaLabel: "Dịch vụ", title: "Dịch vụ" },
    { id: "btn-cog", icon: "cog" },
  ];
  const initialIcons = [];
  for (const spec of railSpecs) {
    const btn = spec.id ? byId.get(spec.id) : makeEl("", "button");
    btn.tagName = "BUTTON";
    btn.className = "rail-btn";
    if (spec.tab) btn.setAttribute("data-tab", spec.tab);
    if (spec.ariaLabel) btn.setAttribute("aria-label", spec.ariaLabel);
    if (spec.title) btn.setAttribute("title", spec.title);
    const ico = makeEl("", "span");
    ico.className = "rail-ico";
    const ph = makeEl("", "span");
    ph.setAttribute("data-i", spec.icon);
    ico.append(ph);
    btn.append(ico);
    byId.get("rail").append(btn);
    if (spec.tab) railButtons.push(btn);
    initialIcons.push(ph);
  }

  const chatHead = makeEl("", "header");
  chatHead.className = "head";
  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");

  function docQueryAll(sel) {
    if (sel === "[data-i]") return initialIcons;
    if (sel === ".rail-btn[data-tab]") return railButtons;
    const seen = new Set();
    const out = [];
    const visit = (n) => {
      if (!n || n.nodeType !== 1 || seen.has(n)) return;
      seen.add(n);
      if (matchesSelector(n, sel)) out.push(n);
      for (const c of n.children || []) visit(c);
    };
    visit(bodyEl);
    for (const n of byId.values()) visit(n);
    return out;
  }

  let hooks = null;
  const ctx = {
    window: null,
    self: null,
    location: { pathname: "/", href: "http://localhost/", hash: "" },
    history: { replaceState() {} },
    navigator: {},
    matchMedia: () => ({ matches: false }),
    MutationObserver: class { observe() {} },
    ResizeObserver: class { observe() {} },
    localStorage: { getItem: () => null, setItem() {} },
    confirm(msg) {
      confirmCalls.push(String(msg));
      return Boolean(confirmImpl(msg));
    },
    fetch: async (url, init = {}) => {
      const urlStr = String(url);
      let parsedBody = null;
      if (init && typeof init.body === "string") {
        try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
      }
      fetchCalls.push({
        url: urlStr,
        method: (init && init.method) || "GET",
        body: parsedBody,
      });
      if (urlStr.includes("/api/svc/catalog")) {
        const body = catalogProvider();
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => body,
          text: async () => JSON.stringify(body),
        };
      }
      if (urlStr.includes("/api/svc/") && typeof options.svcHandler === "function") {
        const body = options.svcHandler(urlStr, init, parsedBody);
        return {
          ok: true,
          status: 200,
          headers: { get: () => "application/json" },
          json: async () => body,
          text: async () => JSON.stringify(body),
        };
      }
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ ok: true }),
        text: async () => '{"ok":true}',
      };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: class {},
    CSS: { escape: (x) => String(x) },
    URL,
    setTimeout: (fn, ms) => {
      const id = setTimeout(() => { activeTimers.delete(id); fn(); }, ms);
      if (id && typeof id.unref === "function") id.unref();
      activeTimers.add(id);
      return id;
    },
    clearTimeout: (id) => { activeTimers.delete(id); clearTimeout(id); },
    setInterval: () => 1,
    clearInterval() {},
    __ZALO_TEST_HOOK__(h) { hooks = h; },
    document: {
      documentElement: rootEl,
      body: bodyEl,
      activeElement: { tagName: "BODY" },
      title: "Ralo",
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createElementNS: (_ns, tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      createDocumentFragment: () => makeEl("", "#fragment"),
      querySelector(sel) {
        if (sel === "#pane-chat .head") return chatHead;
        if (sel === ".cinput") return makeEl("", "div");
        if (sel === "#pane-settings .head-name") return makeEl("", "div");
        if (sel === "#pane-services .head-name") return byId.get("svc-title");
        if (sel === '.rail-btn[data-tab="services"]') {
          return railButtons.find((b) => b.dataset.tab === "services") || null;
        }
        return docQueryAll(sel)[0] || null;
      },
      querySelectorAll: docQueryAll,
      addEventListener() {},
      removeEventListener() {},
    },
    addEventListener() {},
    console,
    Map, Set, Date: options.Date || Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(options.appJs || appJs, ctx, { filename: "static/zalo/app.js" });
  return { hooks, byId, ctx, confirmCalls, fetchCalls };
}

function makeEnv(svcMap, options = {}) {
  const catalogProvider = () => ({
    services: [],
    counts: {
      total: 0, supported: 0, manual: 0, total_96: 0,
      kiem_chung: {}, kiem_chung_meta: {},
      kiem_chung_counts: { da_kiem_chung: 0, noi_san: 0, moi_lam: 0, chua_kiem_chung: 0, co_tac_dung_chua_kiem: 0, manual: 0, zalo_404_bo: 0, loi: 0 },
    },
    groups: [], zca: { apis: [] }, ui: {},
  });
  return createServicesAppVm(catalogProvider, {
    confirm: options.confirm,
    Date: options.Date,
    appJs: options.appJs,
    svcHandler: (url, init, parsedBody) => {
      const m = String(url).match(/\/api\/svc\/([^?]+)/);
      const action = m ? m[1] : "";
      const fn = svcMap[action];
      if (typeof fn === "function") return fn(parsedBody, url);
      if (fn !== undefined) return fn;
      return { ok: true };
    },
  });
}

const buttonsNamed = (root, label) =>
  root.querySelectorAll("button").filter((b) => (b.textContent || "").trim() === label);
const svcCalls = (env, action) =>
  env.fetchCalls.filter((c) => c.url.includes("/api/svc/" + action));

test("W5-1. Toggle Tắt giữ nguyên recurrence dạng mảng và không mutate mảng gốc", async () => {
  const origRecurrence = ["RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR"];
  const env = makeEnv({
    get_auto_reply_list: () => ({
      data: [{
        id: 101,
        content: "Lịch hàng tuần",
        isEnable: true,
        startTime: 28800000,
        endTime: 61200000,
        scope: "all",
        recurrence: origRecurrence,
      }],
    }),
    update_auto_reply: () => ({ ok: true }),
  });

  const box = env.byId.get("svc-page");
  await env.hooks.renderP2AutoReply(box);
  await flushN(5);

  const offBtns = buttonsNamed(box, "Tắt");
  assert.equal(offBtns.length, 1);
  offBtns[0].click();
  await flushN(5);

  const updates = svcCalls(env, "update_auto_reply");
  assert.equal(updates.length, 1);
  const { params } = updates[0].body;
  assert.equal(params.enable, false);
  assert.deepEqual(params.recurrence, ["RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR"]);
  assert.deepEqual(origRecurrence, ["RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR"]);
});

test("W5-2. Toggle Tắt giữ nguyên chuỗi recurrence nguyên văn (verbatim)", async () => {
  const rawRecurrence = '["RRULE:FREQ=MONTHLY;BYMONTHDAY=1"]';
  const env = makeEnv({
    get_auto_reply_list: () => ({
      data: [{
        id: 102,
        content: "Lịch hàng tháng",
        isEnable: true,
        startTime: 28800000,
        endTime: 61200000,
        scope: "all",
        recurrence: rawRecurrence,
      }],
    }),
    update_auto_reply: () => ({ ok: true }),
  });

  const box = env.byId.get("svc-page");
  await env.hooks.renderP2AutoReply(box);
  await flushN(5);

  buttonsNamed(box, "Tắt")[0].click();
  await flushN(5);

  const updates = svcCalls(env, "update_auto_reply");
  assert.equal(updates.length, 1);
  const { params } = updates[0].body;
  assert.equal(params.enable, false);
  assert.strictEqual(params.recurrence, '["RRULE:FREQ=MONTHLY;BYMONTHDAY=1"]');
});

test("W5-3. Toggle Tắt bỏ qua trường recurrence khi item không có recurrence (undefined hoặc chuỗi rỗng)", async () => {
  const env = makeEnv({
    get_auto_reply_list: () => ({
      data: [
        {
          id: 103,
          content: "Không có recurrence",
          isEnable: true,
          startTime: 28800000,
          endTime: 61200000,
          scope: "all",
        },
        {
          id: 104,
          content: "Recurrence rỗng",
          isEnable: true,
          startTime: 28800000,
          endTime: 61200000,
          scope: "all",
          recurrence: "",
        },
      ],
    }),
    update_auto_reply: () => ({ ok: true }),
  });

  const box = env.byId.get("svc-page");
  await env.hooks.renderP2AutoReply(box);
  await flushN(5);

  const offBtns = buttonsNamed(box, "Tắt");
  assert.equal(offBtns.length, 2);

  offBtns[0].click();
  await flushN(5);

  // Sau lần click thứ nhất p2ReloadAutoReply render lại danh sách, lấy lại nút ở hàng 2.
  buttonsNamed(box, "Tắt")[1].click();
  await flushN(5);

  const updates = svcCalls(env, "update_auto_reply");
  assert.equal(updates.length, 2);
  assert.equal("recurrence" in updates[0].body.params, false, "omits recurrence when undefined");
  assert.equal("recurrence" in updates[1].body.params, false, "omits recurrence when empty string");
});

test("W5-4. Toggle Tắt/Bật giữ nguyên startTime, endTime, uids, scope, content và cliLang", async () => {
  const state = { enEnable: true, viEnable: false };
  const env = makeEnv({
    get_auto_reply_list: () => ({
      data: [
        {
          id: 201,
          content: "English reply",
          isEnable: state.enEnable,
          startTime: 32400000,
          endTime: 64800000,
          scope: "uids",
          uids: ["u10", "u20"],
          cliLang: "en",
          recurrence: ["RRULE:FREQ=DAILY;"],
        },
        {
          id: 202,
          content: "Mặc định tiếng Việt",
          isEnable: state.viEnable,
          startTime: 36000000,
          endTime: 68400000,
          scope: "uids",
          uids: ["u30"],
        },
      ],
    }),
    update_auto_reply: (body) => {
      if (body.params.id === 201) state.enEnable = body.params.enable;
      if (body.params.id === 202) state.viEnable = body.params.enable;
      return { ok: true };
    },
  });

  const box = env.byId.get("svc-page");
  await env.hooks.renderP2AutoReply(box);
  await flushN(5);

  buttonsNamed(box, "Tắt")[0].click();
  await flushN(5);

  const updatesAfterOff = svcCalls(env, "update_auto_reply");
  assert.equal(updatesAfterOff.length, 1);
  const enParams = updatesAfterOff[0].body.params;
  assert.equal(enParams.id, 201);
  assert.equal(enParams.enable, false);
  assert.equal(enParams.startTime, 32400000);
  assert.equal(enParams.endTime, 64800000);
  assert.deepEqual(enParams.uids, ["u10", "u20"]);
  assert.equal(enParams.scope, "uids");
  assert.equal(enParams.content, "English reply");
  assert.equal(enParams.cliLang, "en");

  // Hàng 2 ban đầu tắt (nút Bật); sau khi hàng 1 tắt thì cả 2 hàng đều có nút Bật.
  const onBtns = buttonsNamed(box, "Bật");
  assert.equal(onBtns.length, 2);
  onBtns[1].click();
  await flushN(5);

  const updatesAfterOn = svcCalls(env, "update_auto_reply");
  assert.equal(updatesAfterOn.length, 2);
  const viParams = updatesAfterOn[1].body.params;
  assert.equal(viParams.id, 202);
  assert.equal(viParams.enable, true);
  assert.equal(viParams.startTime, 36000000);
  assert.equal(viParams.endTime, 68400000);
  assert.deepEqual(viParams.uids, ["u30"]);
  assert.equal(viParams.scope, "uids");
  assert.equal(viParams.content, "Mặc định tiếng Việt");
  assert.equal(viParams.cliLang, "vi");
});
