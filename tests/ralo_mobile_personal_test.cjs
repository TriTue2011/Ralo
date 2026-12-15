"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

const errorsJs = read("static/zalo/errors.js");
const appJs = read("static/zalo/app.js");

const MOBILE_STATUS = {
  session_mode: "mobile",
  uid: "100",
  login: true,
  sessions: {
    pc_web: { logged_in: false },
    phone: { logged_in: true, connected: true, uid: 100 },
  },
};

const flush = async (ticks = 12) => {
  for (let i = 0; i < ticks; i++) {
    await new Promise((resolve) => setImmediate(resolve));
  }
};

class MockFormData {
  constructor() {
    this.entries = [];
  }
  append(key, value, filename) {
    this.entries.push([String(key), value, filename]);
  }
  get(key) {
    const found = this.entries.find(([k]) => k === key);
    return found ? found[1] : null;
  }
  has(key) {
    return this.entries.some(([k]) => k === key);
  }
}

function createMobileAppVm(options = {}) {
  const byId = new Map();
  const railButtons = [];
  const confirmCalls = [];
  const fetchCalls = [];
  let confirmImpl = typeof options.confirm === "function"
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
      type: "",
      files: [],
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
      get firstChild() { return children[0] || null; },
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
        if (k === "type") el.type = s;
        if (k === "checked") el.checked = true;
        if (k === "disabled") el.disabled = true;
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
            if (el.tagName === "SELECT" && c.tagName === "OPTION" && c.hasAttribute("selected")) {
              el.value = c.value;
            }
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
      remove() {
        const p = el.parentNode;
        if (!p || !Array.isArray(p.children)) return;
        const idx = p.children.indexOf(el);
        if (idx >= 0) p.children.splice(idx, 1);
      },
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
  byId.get("toast").hidden = true;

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
  const settingsHeadName = makeEl("", "div");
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

  const safeSetTimeout = (fn, ms) => {
    const t = setTimeout(fn, ms);
    if (t && typeof t.unref === "function") t.unref();
    return t;
  };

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
      const cleanUrl = urlStr.split("?")[0];
      const isFormData = init && init.body instanceof MockFormData;
      let parsedBody = null;
      if (isFormData) {
        parsedBody = init.body;
      } else if (init && typeof init.body === "string") {
        try { parsedBody = JSON.parse(init.body); } catch { parsedBody = init.body; }
      }
      fetchCalls.push({
        url: urlStr,
        cleanUrl,
        method: (init && init.method) || "GET",
        body: parsedBody,
        isFormData,
      });
      if (typeof options.fetchHandler === "function") {
        const custom = await options.fetchHandler(cleanUrl, init, parsedBody, urlStr);
        if (custom !== undefined) {
          const status = custom && typeof custom.__httpStatus === "number" ? custom.__httpStatus : 200;
          const payload = custom && typeof custom.__httpStatus === "number" ? (custom.body || {}) : custom;
          return {
            ok: status >= 200 && status < 300,
            status,
            headers: { get: () => "application/json" },
            json: async () => payload,
            text: async () => JSON.stringify(payload),
          };
        }
      }
      return {
        ok: true,
        status: 200,
        headers: { get: () => "application/json" },
        json: async () => ({ ok: true, data: { ok: true } }),
        text: async () => '{"ok":true}',
      };
    },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    FormData: MockFormData,
    CSS: { escape: (x) => String(x) },
    URL,
    setTimeout: safeSetTimeout,
    clearTimeout,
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
        if (sel === "#pane-settings .head-name") return settingsHeadName;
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
    Map, Set, Date, Math, Number, String, Array, Object, JSON, Promise, Error, RegExp,
    encodeURIComponent, decodeURIComponent,
  };
  ctx.window = ctx;
  ctx.self = ctx;
  vm.createContext(ctx);
  vm.runInContext(errorsJs, ctx, { filename: "static/zalo/errors.js" });
  vm.runInContext(appJs, ctx, { filename: "static/zalo/app.js" });

  hooks.S.uid = "100";
  hooks.S.status = JSON.parse(JSON.stringify(MOBILE_STATUS));

  return {
    hooks,
    byId,
    confirmCalls,
    fetchCalls,
    setConfirm(fnOrBool) {
      confirmImpl = typeof fnOrBool === "function" ? fnOrBool : () => Boolean(fnOrBool);
    },
  };
}

test("1. setPrivacy() ở chế độ Điện thoại render đủ toggle/choice và gọi /api/svc/update_settings", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_settings") {
        return {
          ok: true,
          data: {
            show_online_status: 1,
            display_seen_status: 0,
            add_friend_via_phone: 1,
            add_friend_via_qr: 1,
            add_friend_via_group: 1,
            add_friend_via_contact: 0,
            display_on_recommend_friend: 1,
            view_birthday: 2,
            receive_message: 1,
            accept_stranger_call: 3,
          },
        };
      }
      if (cleanUrl === "/api/svc/update_settings") {
        return { ok: true, data: { ok: true } };
      }
      return undefined;
    },
  });

  vmEnv.hooks.S.setSec = "privacy";
  vmEnv.hooks.setTab("settings");
  await flush();
  const el = vmEnv.byId.get("set-privacy");
  assert.ok(el, "Phải render #set-privacy trong màn Cài đặt ở chế độ Điện thoại");
  const fullText = el.textContent;
  assert.equal(fullText.includes("Chưa hỗ trợ ở chế độ Điện thoại"), false);

  const toggleIds = [
    "pv-show_online_status",
    "pv-display_seen_status",
    "pv-add_friend_via_phone",
    "pv-add_friend_via_qr",
    "pv-add_friend_via_group",
    "pv-add_friend_via_contact",
    "pv-display_on_recommend_friend",
  ];
  for (const id of toggleIds) {
    const chk = el.querySelector("#" + id);
    assert.ok(chk, `Phải render #${id} ở chế độ Điện thoại`);
    assert.equal(chk.tagName, "INPUT");
    assert.equal(chk.type, "checkbox");
  }

  const choiceIds = ["pv-view_birthday", "pv-receive_message", "pv-accept_stranger_call"];
  for (const id of choiceIds) {
    const sel = el.querySelector("#" + id);
    assert.ok(sel, `Phải render #${id} ở chế độ Điện thoại`);
    assert.equal(sel.tagName, "SELECT");
  }

  vmEnv.fetchCalls.length = 0;
  const onlineToggle = el.querySelector("#pv-show_online_status");
  onlineToggle.checked = false;
  onlineToggle.dispatchEvent({ type: "change" });
  await flush();

  const seenToggle = el.querySelector("#pv-display_seen_status");
  seenToggle.checked = true;
  seenToggle.dispatchEvent({ type: "change" });
  await flush();

  const birthdaySel = el.querySelector("#pv-view_birthday");
  birthdaySel.value = "1";
  birthdaySel.dispatchEvent({ type: "change" });
  await flush();

  const msgSel = el.querySelector("#pv-receive_message");
  msgSel.value = "2";
  msgSel.dispatchEvent({ type: "change" });
  await flush();

  const callSel = el.querySelector("#pv-accept_stranger_call");
  callSel.value = "4";
  callSel.dispatchEvent({ type: "change" });
  await flush();

  const updates = vmEnv.fetchCalls.filter((c) => c.cleanUrl === "/api/svc/update_settings");
  assert.equal(updates.length, 5);
  assert.deepEqual(updates.map((u) => u.body), [
    { setting_type: "show_online_status", status: 0 },
    { setting_type: "display_seen_status", status: 1 },
    { setting_type: "view_birthday", status: 1 },
    { setting_type: "receive_message", status: 2 },
    { setting_type: "accept_stranger_call", status: 4 },
  ]);
});

test("2. setContacts() ở chế độ Điện thoại render đủ 4 mục, dịch lỗi thân thiện và gửi update_profile", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_my_profile") {
        return {
          ok: true,
          data: {
            profile: {
              userId: "100",
              displayName: "Tài khoản Mobile",
              username: "mobile_user",
              avatar: "https://example.com/me.png",
            },
          },
        };
      }
      if (cleanUrl === "/api/svc/get_block_list") {
        return {
          ok: true,
          data: {
            profiles: [{ userId: "201", displayName: "Người Bị Chặn" }],
            hasMore: false,
          },
        };
      }
      if (cleanUrl === "/api/svc/get_alias_list") {
        return {
          ok: true,
          data: {
            items: [{ userId: "202", alias: "Biệt Danh A" }],
            hasMore: false,
          },
        };
      }
      if (cleanUrl === "/api/svc/get_friend_recommends") {
        return {
          ok: true,
          data: {
            recommItems: [{ dataInfo: { userId: "203", displayName: "Gợi Ý Bạn B" } }],
          },
        };
      }
      if (cleanUrl === "/api/svc/update_profile") {
        return { ok: true, data: { ok: true } };
      }
      return undefined;
    },
  });

  const el = await vmEnv.hooks.setContacts();
  const fullText = el.textContent;
  assert.equal(fullText.includes("Chưa hỗ trợ ở chế độ Điện thoại"), false);

  const myProfile = el.querySelector("#set-myprofile");
  const blocked = el.querySelector("#set-blocked");
  const alias = el.querySelector("#set-alias");
  const recommend = el.querySelector("#set-recommend");
  assert.ok(myProfile && blocked && alias && recommend, "Phải render đủ 4 card trong setContacts()");

  assert.ok(myProfile.textContent.includes("Tài khoản Mobile"));
  assert.ok(myProfile.textContent.includes("100"));
  assert.ok(myProfile.textContent.includes("mobile_user"));

  assert.ok(blocked.textContent.includes("Người Bị Chặn"));
  assert.ok(blocked.textContent.includes("201"));

  assert.ok(alias.textContent.includes("Biệt Danh A"));
  assert.ok(alias.textContent.includes("202"));

  assert.ok(recommend.textContent.includes("Gợi Ý Bạn B"));
  assert.ok(recommend.textContent.includes("203"));

  const nameInput = myProfile.querySelector("#pf-name");
  const genderSelect = myProfile.querySelector("#pf-gender");
  const saveBtn = myProfile.querySelectorAll("button").find((b) => b.textContent === "Lưu hồ sơ");
  assert.ok(nameInput && genderSelect && saveBtn);

  nameInput.value = "  Tên Mới Mobile  ";
  genderSelect.value = "1";
  vmEnv.fetchCalls.length = 0;
  vmEnv.confirmCalls.length = 0;
  vmEnv.setConfirm(true);
  saveBtn.click();
  await flush();

  assert.equal(vmEnv.confirmCalls.length, 1);
  const updateCalls = vmEnv.fetchCalls.filter((c) => c.cleanUrl === "/api/svc/update_profile");
  assert.equal(updateCalls.length, 1);
  assert.deepEqual(updateCalls[0].body, { name: "Tên Mới Mobile", gender: 1 });

  // Kiểm tra lỗi chua_dang_nhap_mobile trong setContacts() được errText dịch sang tiếng Việt dễ đọc
  const vmErr = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_my_profile") {
        return { error: "chua_dang_nhap_mobile" };
      }
      return { ok: true, data: { items: [], profiles: [], recommItems: [] } };
    },
  });
  const errEl = await vmErr.hooks.setContacts();
  const errProfile = errEl.querySelector("#set-myprofile");
  assert.equal(errProfile.textContent.includes("chua_dang_nhap_mobile"), false);
  assert.ok(errProfile.textContent.includes("Chưa đăng nhập Điện thoại"), errProfile.textContent);
});

test("3. setAccount() ở chế độ Điện thoại: kho ảnh đại diện cũ (get_avatar_list, reuse_avatar) & báo lỗi change_account_avatar", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/status") {
        return JSON.parse(JSON.stringify(MOBILE_STATUS));
      }
      if (cleanUrl === "/api/svc/get_avatar_list") {
        return {
          ok: true,
          data: {
            items: [
              { photoId: "mob-ph-1", avatar: "https://example.com/mob1.png" },
              { photoId: "mob-ph-2", photoUrl: "https://example.com/mob2.png" },
            ],
          },
        };
      }
      if (cleanUrl === "/api/svc/reuse_avatar") {
        return { ok: true, data: { ok: true } };
      }
      if (cleanUrl === "/api/svc/change_account_avatar") {
        return { __httpStatus: 501, body: { error: "chua_ho_tro_dien_thoai" } };
      }
      return undefined;
    },
  });

  const accEl = await vmEnv.hooks.setAccount();
  assert.ok(accEl.textContent.includes("Đã kết nối"), "Phải hiển thị trạng thái Phiên Điện thoại đã kết nối");

  const listBtn = accEl.querySelector("#acc-avatar-list-btn");
  assert.ok(listBtn, "Phải có #acc-avatar-list-btn");
  vmEnv.fetchCalls.length = 0;
  listBtn.click();
  await flush();

  const listCalls = vmEnv.fetchCalls.filter((c) => c.cleanUrl === "/api/svc/get_avatar_list");
  assert.equal(listCalls.length, 1);

  const cards = accEl.querySelectorAll("#acc-avatar-list .avatar-hist-card");
  assert.equal(cards.length, 2, "Phải render 2 thẻ ảnh đại diện cũ");
  assert.equal(cards[0].querySelector("img.avatar-hist-thumb").getAttribute("src"), "https://example.com/mob1.png");

  const reuseBtn = cards[0].querySelectorAll("button").find((b) => b.textContent === "Dùng lại");
  assert.ok(reuseBtn, "Thẻ ảnh cũ phải có nút Dùng lại");
  vmEnv.fetchCalls.length = 0;
  vmEnv.confirmCalls.length = 0;
  vmEnv.setConfirm(true);
  reuseBtn.click();
  await flush();

  assert.equal(vmEnv.confirmCalls.length, 1);
  const reuseCalls = vmEnv.fetchCalls.filter((c) => c.cleanUrl === "/api/svc/reuse_avatar");
  assert.equal(reuseCalls.length, 1);
  assert.deepEqual(reuseCalls[0].body, { photoId: "mob-ph-1", confirm: true });

  // change_account_avatar trả 501 chua_ho_tro_dien_thoai -> dịch sang tiếng Việt sạch
  const fileInput = accEl.querySelector("#acc-avatar-file");
  const uploadBtn = accEl.querySelector("#acc-avatar-upload");
  fileInput.files = [{ name: "avatar.png", type: "image/png", size: 1024 }];
  uploadBtn.click();
  await flush();
  assert.ok(
    vmEnv.byId.get("toast").textContent.includes("Chưa hỗ trợ ở chế độ Điện thoại"),
    vmEnv.byId.get("toast").textContent
  );
});

test("4. loadMyProfile() ở chế độ Điện thoại điền S.me.name và S.me.avatar từ /api/svc/get_my_profile", async () => {
  const vmEnv = createMobileAppVm({
    fetchHandler: async (cleanUrl) => {
      if (cleanUrl === "/api/svc/get_my_profile") {
        return {
          ok: true,
          data: {
            profile: {
              userId: "100",
              displayName: "Tên Hồ Sơ Mobile",
              avatar: "https://example.com/my-mobile-avatar.png",
            },
          },
        };
      }
      return undefined;
    },
  });

  vmEnv.hooks.S.me = { id: "100", name: "Tôi", avatar: "" };
  await vmEnv.hooks.loadMyProfile();

  const profileCalls = vmEnv.fetchCalls.filter((c) => c.cleanUrl === "/api/svc/get_my_profile");
  assert.equal(profileCalls.length, 1);
  assert.equal(vmEnv.hooks.S.me.name, "Tên Hồ Sơ Mobile");
  assert.equal(vmEnv.hooks.S.me.avatar, "https://example.com/my-mobile-avatar.png");
});
