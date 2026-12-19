"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const timelineJs = fs.readFileSync(path.join(ROOT, "static/zalo/timeline.js"), "utf8");
const errorsJs = fs.readFileSync(path.join(ROOT, "static/zalo/errors.js"), "utf8");
const appCss = fs.readFileSync(path.join(ROOT, "static/zalo/app.css"), "utf8");
const manifestXml = fs.readFileSync(
  path.join(ROOT, "clients/android/app/src/main/AndroidManifest.xml"),
  "utf8"
);
const mainActivityJava = fs.readFileSync(
  path.join(ROOT, "clients/android/app/src/main/java/io/github/tritue2011/ralo/MainActivity.java"),
  "utf8"
);

function createTimelineVm({ fetchHandler, geolocation = null } = {}) {
  const byId = new Map();
  const apiCalls = [];
  const formCalls = [];
  const toasts = [];

  function matchSimple(el, part) {
    if (!el || el.nodeType !== 1 || !part) return false;
    let rest = part.trim();
    if (!rest) return false;
    const attrsReq = [];
    rest = rest.replace(/\[([^\]=]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]/g, (_, k, v1, v2, v3) => {
      const val = v1 !== undefined ? v1 : (v2 !== undefined ? v2 : v3);
      attrsReq.push([k.trim(), val]);
      return "";
    });
    for (const [k, v] of attrsReq) {
      if (!el.hasAttribute(k)) return false;
      if (v !== undefined && el.getAttribute(k) !== v) return false;
    }
    const tagMatch = rest.match(/^[a-zA-Z0-9_-]+/);
    if (tagMatch) {
      if (el.tagName !== tagMatch[0].toUpperCase()) return false;
      rest = rest.slice(tagMatch[0].length);
    }
    const tokens = rest.match(/[#.][a-zA-Z0-9_-]+/g) || [];
    if (tokens.join("") !== rest) return false;
    for (const tok of tokens) {
      if (tok[0] === "#") {
        if (el.id !== tok.slice(1)) return false;
      } else if (!el.classList.contains(tok.slice(1))) {
        return false;
      }
    }
    return true;
  }

  function matchSingleSelector(el, sel) {
    const parts = sel.trim().split(/\s+/).filter(Boolean);
    if (!parts.length || !matchSimple(el, parts[parts.length - 1])) return false;
    let cur = el;
    for (let i = parts.length - 2; i >= 0; i--) {
      let p = cur.parentNode;
      while (p && p.nodeType === 1 && !matchSimple(p, parts[i])) p = p.parentNode;
      if (!p || p.nodeType !== 1) return false;
      cur = p;
    }
    return true;
  }

  function matchSel(el, sel) {
    if (!el || el.nodeType !== 1 || !sel) return false;
    return String(sel).split(",").some((s) => s.trim() && matchSingleSelector(el, s));
  }

  function makeEl(id, tag = "div") {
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
      value: "",
      checked: false,
      disabled: false,
      files: [],
      parentElement: null,
      parentNode: null,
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
        if (k === "disabled") el.disabled = true;
        if (k === "checked") el.checked = true;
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
        if (k === "disabled") el.disabled = false;
        if (k === "checked") el.checked = false;
      },
      addEventListener(t, fn) { (listeners[t] = listeners[t] || []).push(fn); },
      removeEventListener(t, fn) { listeners[t] = (listeners[t] || []).filter((f) => f !== fn); },
      dispatchEvent(e) {
        const ev = Object.assign({ target: el, currentTarget: el, preventDefault() {}, stopPropagation() {} }, e);
        for (const fn of [...(listeners[ev.type] || [])]) fn.call(el, ev);
      },
      click() { el.dispatchEvent({ type: "click" }); },
      append(...cs) {
        for (const c of cs) {
          if (c == null || c === false) continue;
          if (c.nodeType === 11) {
            for (const sub of c.children) {
              sub.parentElement = el;
              sub.parentNode = el;
              if (sub.id) byId.set(sub.id, sub);
              children.push(sub);
            }
            c.children = [];
          } else if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            if (c.id) byId.set(c.id, c);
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
          if (c.nodeType) {
            c.parentElement = el;
            c.parentNode = el;
            if (c.id) byId.set(c.id, c);
            children.unshift(c);
          } else {
            children.unshift({ nodeType: 3, textContent: String(c) });
          }
        }
      },
      insertBefore(c) { el.prepend(c); return c; },
      replaceChildren(...cs) {
        children.length = 0;
        el.append(...cs);
      },
      remove() {
        if (el.id && byId.get(el.id) === el) byId.delete(el.id);
        if (el.parentNode && Array.isArray(el.parentNode.children)) {
          const idx = el.parentNode.children.indexOf(el);
          if (idx >= 0) el.parentNode.children.splice(idx, 1);
        }
      },
      focus() {},
      blur() {},
      closest() { return null; },
      contains(t) { return t === el || children.some((c) => c && c.contains && c.contains(t)); },
      getBoundingClientRect() { return { left: 0, right: 100, top: 0, bottom: 30, width: 100, height: 30 }; },
      querySelector(sel) { return el.querySelectorAll(sel)[0] || null; },
      querySelectorAll(sel) {
        const out = [];
        const seen = new Set();
        const walk = (n) => {
          for (const c of n.children || []) {
            if (!c || c.nodeType !== 1) continue;
            if (matchSel(c, sel) && !seen.has(c)) {
              seen.add(c);
              out.push(c);
            }
            walk(c);
          }
        };
        walk(el);
        return out;
      },
    };
    if (id) byId.set(id, el);
    return el;
  }

  function h(tag, attrs, ...children) {
    const el = makeEl("", tag);
    if (attrs && typeof attrs === "object") {
      for (const [k, v] of Object.entries(attrs)) {
        if (v == null || v === false) continue;
        if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2).toLowerCase(), v);
        else if (k === "value") el.value = String(v);
        else if (k === "checked") el.checked = Boolean(v);
        else if (k === "selected") el.selected = Boolean(v);
        else if (k === "disabled") el.disabled = Boolean(v);
        else el.setAttribute(k, v);
      }
    }
    for (const c of children) {
      if (Array.isArray(c)) el.append(...c);
      else if (c != null && c !== false) el.append(c);
    }
    return el;
  }

  class MockFormData {
    constructor() { this.entries = []; }
    append(k, v, name) { this.entries.push([k, v, name]); }
    getField(k) { const row = this.entries.find((e) => e[0] === k); return row ? row[1] : undefined; }
    hasField(k) { return this.entries.some((e) => e[0] === k); }
  }

  const bodyEl = makeEl("", "body");
  const rootEl = makeEl("", "html");
  rootEl.append(bodyEl);
  const page = makeEl("timeline-page");
  const sub = makeEl("timeline-sub");
  bodyEl.append(page, sub);

  const nav = {};
  if (geolocation) nav.geolocation = geolocation;

  const ctx = {
    console,
    setTimeout,
    clearTimeout,
    URL,
    Date,
    Math,
    JSON,
    Object,
    Array,
    String,
    Number,
    Boolean,
    RegExp,
    Error,
    Promise,
    Set,
    Map,
    FormData: MockFormData,
    navigator: nav,
    document: {
      documentElement: rootEl,
      body: bodyEl,
      getElementById: (id) => byId.get(id) || null,
      createElement: (tag) => makeEl("", tag),
      createTextNode: (t) => ({ nodeType: 3, textContent: String(t) }),
      createDocumentFragment: () => makeEl("", "#fragment"),
      addEventListener() {},
      removeEventListener() {},
    },
    window: null,
  };
  ctx.window = ctx;
  ctx.window.addEventListener = () => {};
  ctx.window.removeEventListener = () => {};
  ctx.window.URL = URL;
  ctx.window.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  ctx.window.scrollTo = () => {};
  ctx.window.requestAnimationFrame = (fn) => setTimeout(fn, 0);

  vm.createContext(ctx);
  vm.runInContext(errorsJs, ctx, { filename: "errors.js" });
  vm.runInContext(timelineJs, ctx, { filename: "timeline.js" });

  const S = { acct: "1001", friends: [], groups: [] };
  const api = async (url, method = "GET", body = undefined) => {
    apiCalls.push({ url, method, body });
    if (fetchHandler) {
      const r = await fetchHandler(url, method, body);
      if (r !== undefined) return r;
    }
    return { ok: true };
  };
  const apiForm = async (url, form) => {
    formCalls.push({ url, form });
    if (fetchHandler) {
      const r = await fetchHandler(url, "POST_FORM", form);
      if (r !== undefined) return r;
    }
    return { ok: true, feed_id: 901 };
  };
  ctx.RaloTimeline.init({
    api,
    apiForm,
    withAcct: (u) => u,
    h,
    uiConfirm: async () => true,
    toast: (m) => toasts.push(String(m)),
    S,
    onMobileStatus() {},
    openTimelineChat() {},
  });

  return {
    ctx,
    tl: ctx.RaloTimeline,
    byId,
    page,
    apiCalls,
    formCalls,
    toasts,
    S,
  };
}

const flush = (ms = 25) => new Promise((r) => setTimeout(r, ms));

test("Privacy: 4 dòng quyền xem đều bật, chọn Bạn bè từ danh bạ/Trong nhóm/Một số/Ngoại trừ và gửi privacy_ids", async () => {
  const env = createTimelineVm({
    fetchHandler: async (url, method, body) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001, display_name: "Tôi" };
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [], reactions: [] };
      if (url.startsWith("/api/timeline/friends")) {
        return {
          friends: [
            { uid: 2001, dpn: "Bạn A" },
            { uid: 2002, dpn: "Bạn B" },
            { uid: 100617995, dpn: "Ẩn danh" },
          ],
        };
      }
      if (url.startsWith("/api/contacts")) {
        return {
          friends: {
            rows: [
              { id: "2001", name: "Bạn A Danh Bạ" },
              { id: "2003", name: "Bạn C Danh Bạ" },
            ],
          },
          groups: {
            rows: [
              { id: "7001", name: "Nhóm A", member_count: 3 },
            ],
          },
        };
      }
      if (url.startsWith("/api/svc/get_group_info")) {
        return {
          data: {
            gridInfoMap: {
              "7001": { memVerList: ["1001_0", "2001_0", "2002_0", "9001_0"] },
            },
          },
        };
      }
      if (url.startsWith("/api/timeline/post")) return { ok: true, feed_id: 910 };
      return undefined;
    },
  });

  await env.tl.refresh();
  await flush();

  // Open privacy sheet
  env.page.querySelector(".tn-priv-btn").click();
  const rows = env.page.querySelectorAll(".tn-priv-row");
  assert.equal(rows.length, 6);
  assert.equal(env.page.querySelectorAll(".tn-priv-row.tn-off").length, 0, "không còn dòng quyền xem nào bị tắt");

  // 1. "Một số bạn bè" — rejecting empty list
  rows[2].click();
  await flush();
  env.page.querySelector(".tn-priv-picker-head .tn-priv-done").click();
  assert.match(env.tl.getState().composePrivErr, /ít nhất 1/);

  // Pick Bạn A (2001) and submit
  const itemA = env.page.querySelectorAll(".tn-priv-item input")[0];
  itemA.checked = true;
  itemA.dispatchEvent({ type: "change", target: itemA });
  env.page.querySelector(".tn-priv-picker-head .tn-priv-done").click();
  assert.equal(env.tl.getState().composePrivacy, "some");
  assert.deepEqual(Array.from(env.tl.getState().composePrivacyIds), ["2001"]);
  assert.match(env.page.querySelector(".tn-priv-btn").textContent, /Một số bạn bè \(1\)/);

  // Submit text post with privacy some
  env.byId.get("tl-compose-text").value = "Bài riêng 1";
  env.byId.get("tl-compose-text").dispatchEvent({ type: "input", target: env.byId.get("tl-compose-text") });
  env.page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await flush();
  const postSome = env.apiCalls.filter((c) => c.method === "POST" && c.url.split("?")[0] === "/api/timeline/post").at(-1);
  assert.equal(postSome.body.privacy, "some");
  assert.deepEqual(JSON.parse(JSON.stringify(postSome.body.privacy_ids)), [2001]);

  // 2. "Bạn bè từ danh bạ" -> loads /api/contacts, commits as privacy: "some"
  env.page.querySelector(".tn-priv-btn").click();
  env.page.querySelectorAll(".tn-priv-row")[3].click();
  await flush();
  assert.ok(env.apiCalls.some((c) => c.url.startsWith("/api/contacts")));
  const contactItem = env.page.querySelectorAll(".tn-priv-item").find((el) => el.textContent.includes("Bạn C Danh Bạ"));
  assert.ok(contactItem, "phải hiện Bạn C từ danh bạ");
  const cCb = contactItem.querySelector("input");
  cCb.checked = true;
  cCb.dispatchEvent({ type: "change", target: cCb });
  env.page.querySelector(".tn-priv-picker-head .tn-priv-done").click();
  assert.equal(env.tl.getState().composePrivacy, "some");
  assert.deepEqual(Array.from(env.tl.getState().composePrivacyIds), ["2003"]);

  // 3. "Bạn bè trong nhóm" -> selects group -> extracts member UIDs (NOT group ID 7001)
  env.page.querySelector(".tn-priv-btn").click();
  env.page.querySelectorAll(".tn-priv-row")[4].click();
  await flush();
  const groupBtn = env.page.querySelector(".tn-priv-group-item");
  assert.ok(groupBtn, "phải hiện Nhóm A");
  groupBtn.click();
  await flush();
  assert.ok(env.apiCalls.some((c) => c.url.startsWith("/api/svc/get_group_info") && c.body.group_id === "7001"));
  // Friends 2001 and 2002 are pre-selected; self 1001 excluded; group id 7001 never in privacy_ids
  env.page.querySelector(".tn-priv-picker-head .tn-priv-done").click();
  assert.equal(env.tl.getState().composePrivacy, "some");
  const grpIds = Array.from(env.tl.getState().composePrivacyIds);
  assert.deepEqual(grpIds, ["2001", "2002"]);
  assert.ok(!grpIds.includes("7001"), "KHÔNG gửi group_id vào privacy_ids");
  assert.ok(!grpIds.includes("1001"), "KHÔNG gửi UID của chính mình");
  assert.match(env.page.querySelector(".tn-priv-btn").textContent, /Một số bạn bè \(2\)/);

  // 4. "Bạn bè ngoại trừ…" -> privacy: "except"
  env.page.querySelector(".tn-priv-btn").click();
  env.page.querySelectorAll(".tn-priv-row")[5].click();
  await flush();
  const itemB = env.page.querySelectorAll(".tn-priv-item").find((el) => el.textContent.includes("Bạn B"));
  const bCb = itemB.querySelector("input");
  bCb.checked = true;
  bCb.dispatchEvent({ type: "change", target: bCb });
  env.page.querySelector(".tn-priv-picker-head .tn-priv-done").click();
  assert.equal(env.tl.getState().composePrivacy, "except");
  assert.deepEqual(Array.from(env.tl.getState().composePrivacyIds), ["2002"]);
  assert.match(env.page.querySelector(".tn-priv-btn").textContent, /Bạn bè ngoại trừ \(1\)/);

  // Submit photo post with privacy except + privacy_ids in FormData
  env.byId.get("tl-compose-file").files = [{ name: "a.jpg", type: "image/jpeg" }];
  env.byId.get("tl-compose-file").dispatchEvent({ type: "change", target: env.byId.get("tl-compose-file") });
  env.page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await flush();
  assert.equal(env.formCalls.length, 1);
  assert.equal(env.formCalls[0].form.getField("privacy"), "except");
  assert.deepEqual(JSON.parse(env.formCalls[0].form.getField("privacy_ids")), [2002]);
});

test("Location: xin vị trí thiết bị, hiện danh sách, chọn điền toạ độ, không còn lỗi cũ, từ chối vị trí vẫn tìm theo tên", async () => {
  let geoCalls = 0;
  const envOk = createTimelineVm({
    geolocation: {
      getCurrentPosition(ok) {
        geoCalls++;
        ok({ coords: { latitude: 21.0285, longitude: 105.8542 } });
      },
    },
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [], reactions: [] };
      if (url.startsWith("/api/timeline/places")) {
        return {
          ok: true,
          places: [
            { name: "Hồ Hoàn Kiếm", address: "Hoàn Kiếm, Hà Nội", lat: 21.0288, lng: 105.8525, distance: 180 },
            { name: "Nhà hát Lớn", address: "Tràng Tiền, Hà Nội", lat: 21.0245, lng: 105.8576, distance: 520 },
          ],
          src_type: 1,
          has_more: false,
        };
      }
      if (url.startsWith("/api/timeline/post")) return { ok: true, feed_id: 920 };
      return undefined;
    },
  });

  await envOk.tl.refresh();
  await flush();
  envOk.byId.get("tl-tool-loc").click();
  await flush();
  assert.equal(geoCalls, 1);
  assert.ok(envOk.apiCalls.some((c) => c.url.includes("/api/timeline/places?lat=21.0285&lng=105.8542")));
  assert.equal(envOk.page.querySelectorAll(".tn-loc-item").length, 2);

  // Typing "Ct4bx2" shows custom option using current coords (no "Cần cả toạ độ…" error!)
  const locSearch = envOk.byId.get("tl-loc-search");
  locSearch.value = "Ct4bx2";
  locSearch.dispatchEvent({ type: "input", target: locSearch });
  const customRow = envOk.page.querySelector(".tn-loc-custom");
  assert.ok(customRow, "phải hiện dòng chọn tên tự gõ với toạ độ hiện tại");
  assert.doesNotMatch(envOk.page.textContent, /Cần cả toạ độ/);
  customRow.click();
  assert.deepEqual(JSON.parse(JSON.stringify(envOk.tl.getState().composeLocation)), {
    longitude: 105.8542,
    latitude: 21.0285,
    name: "Ct4bx2",
  });

  // Submit text post with location
  envOk.byId.get("tl-compose-text").value = "Đang ở đây";
  envOk.byId.get("tl-compose-text").dispatchEvent({ type: "input", target: envOk.byId.get("tl-compose-text") });
  envOk.page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await flush();
  const postWithLoc = envOk.apiCalls.filter((c) => c.method === "POST" && c.url.split("?")[0] === "/api/timeline/post").at(-1);
  assert.deepEqual(JSON.parse(JSON.stringify(postWithLoc.body.location)), {
    longitude: 105.8542,
    latitude: 21.0285,
    name: "Ct4bx2",
  });

  // Denied geolocation case
  const envDenied = createTimelineVm({
    geolocation: {
      getCurrentPosition(_ok, err) {
        err({ code: 1, message: "Permission denied" });
      },
    },
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [], reactions: [] };
      if (url.startsWith("/api/timeline/places")) return { ok: true, places: [], needs_location: true };
      return undefined;
    },
  });

  await envDenied.tl.refresh();
  await flush();
  envDenied.byId.get("tl-tool-loc").click();
  await flush();
  const errEl = envDenied.page.querySelector(".tn-loc-err");
  assert.ok(errEl, "lỗi vị trí phải dùng .tn-loc-err (chữ thường, không phải .notice.bad)");
  assert.match(errEl.textContent, /Cho phép truy cập vị trí để hiện địa điểm gần đây/);
  assert.equal(envDenied.page.querySelector(".tn-loc-panel .notice.bad"), null);

  // Can still search by keyword without coordinates
  const dSearch = envDenied.byId.get("tl-loc-search");
  dSearch.value = "Ct4bx2";
  dSearch.dispatchEvent({ type: "input", target: dSearch });
  envDenied.byId.get("tl-loc-search-btn").click();
  await flush();
  assert.ok(envDenied.apiCalls.some((c) => c.url.includes("/api/timeline/places?q=Ct4bx2")));
});

test("Music: chỉ gửi {id, enable_lyric}, xoá nền chữ khi chọn nhạc, chặn text+nhạc", async () => {
  const env = createTimelineVm({
    fetchHandler: async (url) => {
      if (url.startsWith("/api/mobile/status")) return { logged_in: true, connected: true, uid: 1001 };
      if (url.startsWith("/api/timeline/notifications")) return { notifications: [] };
      if (url.startsWith("/api/timeline/feed")) return { posts: [], next_cursor: null };
      if (url.startsWith("/api/timeline/post_options")) return { typo_presets: [{ id: "p1", bg_color: -132877, text_color: -12241621 }], reactions: [] };
      if (url.startsWith("/api/timeline/music")) {
        return { songs: [{ id: "ZW123", name: "Bài hát mẫu", artist: "Ca sĩ mẫu", thumb: "https://cdn.example.com/t.jpg" }] };
      }
      if (url.startsWith("/api/timeline/post")) return { ok: true, feed_id: 930 };
      return undefined;
    },
  });

  await env.tl.refresh();
  await flush();
  env.tl.getState().composePreset = "p1";
  env.byId.get("tl-tool-music").click();
  await flush();
  env.page.querySelector(".tn-music-item").click();
  assert.equal(env.tl.getState().composePreset, "", "chọn nhạc phải xoá nền chữ");

  // Text-only blocked
  env.byId.get("tl-compose-text").value = "Chỉ chữ";
  env.byId.get("tl-compose-text").dispatchEvent({ type: "input", target: env.byId.get("tl-compose-text") });
  env.page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await flush();
  assert.equal(env.tl.getState().composeErr, "Nhạc chỉ đính kèm được với Ảnh hoặc Album.");

  // Single photo sends strictly {id, enable_lyric}
  env.byId.get("tl-compose-file").files = [{ name: "p.jpg", type: "image/jpeg" }];
  env.byId.get("tl-compose-file").dispatchEvent({ type: "change", target: env.byId.get("tl-compose-file") });
  env.page.querySelector(".tl-composer").dispatchEvent({ type: "submit", preventDefault() {} });
  await flush();
  assert.equal(env.formCalls.length, 1);
  assert.deepEqual(JSON.parse(env.formCalls[0].form.getField("song")), {
    id: "ZW123",
    enable_lyric: false,
  });
});

test("CSS di động 348px & không có :has() & AndroidManifest/MainActivity geolocation", () => {
  const timelineCss = appCss.slice(appCss.indexOf(".tn-priv-btn"));
  assert.equal(/:has\s*\(/.test(timelineCss), false, "CSS Tường nhà không được dùng :has()");
  assert.match(appCss, /\.tn-loc-status,\s*\.tn-loc-err\s*\{[^}]*user-select:\s*none/);
  assert.match(appCss, /@media\s*\(max-width:\s*400px\)/);

  assert.match(manifestXml, /android\.permission\.ACCESS_FINE_LOCATION/);
  assert.match(manifestXml, /android\.permission\.ACCESS_COARSE_LOCATION/);
  assert.match(mainActivityJava, /setGeolocationEnabled\(true\)/);
  assert.match(mainActivityJava, /onGeolocationPermissionsShowPrompt/);
  assert.match(mainActivityJava, /ServerUrlValidator\.isSameOrigin/);
});
