/* Tuỳ chỉnh giao diện kiểu Tele: phông chữ, cỡ chữ, màu nhấn, kiểu bong bóng, giãn dòng, nền khung chat và kéo đổi độ rộng cột.
   Lưu theo trình duyệt (localStorage, try/catch vì chế độ riêng tư). Không phụ thuộc app.js: app.js chỉ gọi Look.get/set/OPTS. */
(function (global) {
  "use strict";
  var KEY = "zalo-look", WKEY = "zalo-cols";
  var OPTS = {
    theme: [["auto", "Theo máy"], ["light", "Sáng"], ["dark", "Tối"], ["midnight", "Nửa đêm"], ["contrast", "Tương phản cao"], ["sepia", "Giấy cũ"], ["forest", "Rừng đêm"], ["amoled", "Đen tuyền (AMOLED)"], ["rose", "Hồng phấn"], ["ocean", "Biển xanh"]],
    font: [["zalo", "Mặc định Ralo"], ["system", "Hệ thống"], ["sans", "Không chân (IBM Plex)"], ["serif", "Có chân"], ["mono", "Đơn cách"],
      ["arial", "Arial"], ["times", "Times New Roman"], ["georgia", "Georgia"], ["verdana", "Verdana"], ["tahoma", "Tahoma"], ["trebuchet", "Trebuchet MS"],
      ["segoe", "Segoe UI"], ["roboto", "Roboto"], ["calibri", "Calibri"], ["cambria", "Cambria"], ["palatino", "Palatino"], ["garamond", "Garamond"],
      ["couriernew", "Courier New"], ["consolas", "Consolas"], ["comic", "Comic Sans MS"], ["dejavu", "DejaVu Sans"], ["noto", "Noto Sans"], ["liberation", "Liberation Sans"]],
    fscope: [["chat", "Chỉ khung chat"], ["all", "Cả giao diện"]],
    fsize: [["auto", "Tự động"], ["sm", "Nhỏ"], ["md", "Vừa"], ["lg", "Lớn"], ["xl", "Rất lớn"]],
    accent: [["ralo", "Ralo (cam gỉ)"], ["blue", "Xanh dương"], ["green", "Xanh lá"], ["purple", "Tím"], ["orange", "Cam"], ["pink", "Hồng"], ["teal", "Xanh ngọc"]],
    bubble: [["classic", "Cổ điển"], ["rounded", "Bo tròn"], ["compact", "Gọn"]],
    lh: [["compact", "Chặt"], ["normal", "Vừa"], ["relaxed", "Thoáng"]],
    bg: [["plain", "Phẳng"], ["pattern", "Chấm"], ["gradient", "Chuyển màu"]]
  };
  var DEFAULT = { theme: "auto", font: "zalo", fscope: "chat", size: 0, fsize: "auto", accent: "ralo", bubble: "classic", lh: "normal", bg: "plain", rv: 1 };
  var FONTS = {
    system: 'system-ui, -apple-system, "Segoe UI", Roboto, sans-serif',
    sans: '"IBM Plex Sans", "Segoe UI", Roboto, sans-serif',
    serif: 'Georgia, "Times New Roman", "Noto Serif", serif',
    mono: '"IBM Plex Mono", ui-monospace, Menlo, Consolas, monospace',
    // Phông cài sẵn trên máy: mỗi mục có phông dự phòng cùng họ nên máy thiếu phông vẫn hiển thị đẹp (Windows/macOS/Linux/Android đều có một trong các tên).
    arial: 'Arial, "Helvetica Neue", Helvetica, "Liberation Sans", sans-serif',
    times: '"Times New Roman", Times, "Liberation Serif", "Nimbus Roman", serif',
    georgia: 'Georgia, "Times New Roman", serif',
    verdana: 'Verdana, Geneva, "DejaVu Sans", sans-serif',
    tahoma: 'Tahoma, Geneva, "DejaVu Sans", sans-serif',
    trebuchet: '"Trebuchet MS", "Lucida Grande", Tahoma, sans-serif',
    segoe: '"Segoe UI", system-ui, "Helvetica Neue", sans-serif',
    roboto: 'Roboto, "Segoe UI", "Helvetica Neue", Arial, sans-serif',
    calibri: 'Calibri, Carlito, "Segoe UI", sans-serif',
    cambria: 'Cambria, Caladea, Georgia, serif',
    palatino: '"Palatino Linotype", Palatino, "Book Antiqua", "URW Palladio L", serif',
    garamond: 'Garamond, "EB Garamond", "Times New Roman", serif',
    couriernew: '"Courier New", Courier, "Liberation Mono", monospace',
    consolas: 'Consolas, "Courier New", "DejaVu Sans Mono", monospace',
    comic: '"Comic Sans MS", "Comic Neue", "Chalkboard SE", cursive',
    dejavu: '"DejaVu Sans", Verdana, sans-serif',
    noto: '"Noto Sans", "Segoe UI", sans-serif',
    liberation: '"Liberation Sans", Arial, sans-serif'
  };
  /** Tên phông ĐẦU của danh sách (để dò xem máy có cài không). */
  function firstFamily(key) { var m = /^\s*"?([^",]+)"?/.exec(FONTS[key] || ""); return m ? m[1].trim() : ""; }
  var probe = null;
  /** Máy này có cài phông `key` không (đo độ rộng chữ so với phông dự phòng chung — cách chuẩn vì CSS không cho hỏi trực tiếp). */
  function fontAvailable(key) {
    if (!FONTS[key]) return key === "zalo";
    var name = firstFamily(key); if (!name) return true;
    if (["system", "sans", "serif", "mono"].indexOf(key) >= 0) return true;
    try {
      probe = probe || document.createElement("canvas").getContext("2d");
      var text = "mmmmmmmmmmlliWÀỆỞ";
      return ["monospace", "serif", "sans-serif"].some(function (base) {
        probe.font = "72px " + base; var w0 = probe.measureText(text).width;
        probe.font = '72px "' + name + '", ' + base; return probe.measureText(text).width !== w0;
      });
    } catch (e) { return true; }
  }
  // Chữ trắng trên màu nhấn phải đạt ≥ 4,5:1, nên mọi màu nhấn đều đã chọn đủ đậm.
  var ACCENTS = {
    ralo: "#CE422B",
    blue: "#0068ff",
    green: "#0f7b3f",
    purple: "#6d3fd1",
    orange: "#b24f00",
    pink: "#c2255c",
    teal: "#0b6b66"
  };
  var LH = { compact: "1.25", normal: "1.45", relaxed: "1.7" };
  var SIZE_MIN = 12, SIZE_MAX = 22;
  var FSIZE_PX = { sm: 14, md: 16, lg: 18, xl: 20 };
  function autoFontPx(width, touch) {
    var w = Number(width);
    if (!(w > 0)) return 16;
    if (w <= 900) {
      var base = w < 380 ? 15.04 : 16;
      return touch ? Math.round(base * 1.06 * 100) / 100 : base;
    }
    return Math.round(Math.max(16, Math.min(18, 12.2 + 0.003 * w)) * 100) / 100;
  }
  function resolveFontPx(fsize, width, touch) {
    return FSIZE_PX[fsize] || autoFontPx(width, touch);
  }

  function valid(list, v) { return list.some(function (o) { return o[0] === v; }); }
  function normalize(raw) {
    var out = {}, k;
    for (k in DEFAULT) out[k] = DEFAULT[k];
    if (!raw || typeof raw !== "object") return out;
    ["theme", "font", "fscope", "fsize", "accent", "bubble", "lh", "bg"].forEach(function (key) { if (valid(OPTS[key], raw[key])) out[key] = raw[key]; });
    // Chuyển một lần (27/11): cài đặt lưu trước khi có màu Ralo mang accent «blue» là MẶC ĐỊNH CŨ, không phải lựa chọn ⇒ sang «ralo».
    // Có rv=1 nghĩa là đã chuyển — chọn lại «blue» sau đó vẫn giữ.
    if (raw.rv !== 1 && raw.accent === "blue") out.accent = "ralo";
    out.rv = 1;
    var n = Number(raw.size);
    if (n === 0 || (n >= SIZE_MIN && n <= SIZE_MAX && n === Math.round(n))) out.size = n;
    return out;
  }
  function load() {
    try {
      var raw = localStorage.getItem(KEY);
      if (raw !== null) return normalize(JSON.parse(raw));
      var old = localStorage.getItem("zalo-theme");
      if (old && valid(OPTS.theme, old)) return normalize({ theme: old });
      return normalize(null);
    } catch (e) { return normalize(null); }
  }
  function save(v) { try { localStorage.setItem(KEY, JSON.stringify(v)); } catch (e) { /* riêng tư */ } }

  var current = load();
  function apply(v, root) {
    root = root || document.documentElement;
    var st = root.style;
    if (v.font === "zalo") { st.removeProperty("--chat-font"); st.removeProperty("--font"); }
    else { st.setProperty("--chat-font", FONTS[v.font]); if (v.fscope === "all") st.setProperty("--font", FONTS[v.font]); else st.removeProperty("--font"); }      // «Cả giao diện» đổi luôn --font của toàn app
    if (!v.size) st.removeProperty("--chat-fs"); else st.setProperty("--chat-fs", v.size + "px");
    st.setProperty("--chat-lh", LH[v.lh]);
    var hex = ACCENTS[v.accent] || ACCENTS[DEFAULT.accent];
    st.setProperty("--accent", hex);
    st.setProperty("--accent-ink", "#ffffff");
    st.setProperty("--accent-soft", "color-mix(in srgb, " + hex + " var(--accent-soft-mix, 12%), var(--surface))");
    st.setProperty("--rail-bg", "color-mix(in srgb, " + hex + " var(--rail-mix, 86%), #000)");
    st.setProperty("--hdr-a", "color-mix(in srgb, " + hex + " var(--hdr-a-mix, 82%), #000)");
    st.setProperty("--hdr-b", "color-mix(in srgb, " + hex + " var(--hdr-b-mix, 96%), #000)");
    st.setProperty("--bubble-out", "color-mix(in srgb, " + hex + " var(--bubble-mix, 15%), var(--surface))");
    st.setProperty("--bubble-out-ink", "var(--text)");
    root.dataset.theme = v.theme; root.dataset.bubble = v.bubble; root.dataset.chatbg = v.bg; root.dataset.fsize = v.fsize;
    var isCallPage = typeof document !== "undefined" && document.body && document.body.classList && document.body.classList.contains("callpage");
    if (!isCallPage) {
      if (FSIZE_PX[v.fsize]) {
        var fpx = FSIZE_PX[v.fsize] + "px";
        st.setProperty("font-size", fpx);
        st.fontSize = fpx;
      } else {
        var vw = typeof global.innerWidth === "number" ? global.innerWidth : 0;
        if (vw > 0) {
          var coarse = typeof global.matchMedia === "function" && global.matchMedia("(pointer: coarse)").matches;
          var apx = autoFontPx(vw, coarse).toFixed(2) + "px";
          st.setProperty("font-size", apx);
          st.fontSize = apx;
        } else {
          st.removeProperty("font-size");
          if ("fontSize" in st) st.fontSize = "";
        }
      }
    }
    return v;
  }
  // Đồng bộ với máy chủ (theo tài khoản, như Tele): mở trình duyệt khác vẫn giữ giao diện. `remote` = {account?, load():Promise<obj|null>, save(obj, opts?):Promise}.
  var remote = null, timer = null, attachedAccount = null, hasAttached = false, dirty = false, rev = 0, loadSeq = 0;
  function sendNow(opts) {
    if (!remote) return;
    if (timer !== null) { clearTimeout(timer); timer = null; }
    dirty = false;
    try {
      Promise.resolve(remote.save(get(), opts || {})).catch(function () { /* mạng lỗi: bản cục bộ vẫn giữ */ });
    } catch (e) { /* bỏ qua */ }
  }
  function push() {
    if (!remote) return;
    clearTimeout(timer);
    timer = setTimeout(function () { timer = null; sendNow({}); }, 150);
  }
  function flush() {
    if (!remote || (timer === null && !dirty)) return;
    sendNow({ keepalive: true });
  }
  function get() { return Object.assign({}, current); }
  function set(patch) { rev++; dirty = true; current = normalize(Object.assign({}, current, patch, { rv: 1 })); save(current); apply(current); push(); return get(); }
  function reset() { rev++; dirty = true; current = normalize(null); save(current); apply(current); push(); return get(); }
  function attach(r) {
    var acct = (r && typeof r.account === "string") ? r.account : "";
    var switching = hasAttached && acct !== attachedAccount;
    if (switching && timer !== null) { clearTimeout(timer); timer = null; dirty = false; }
    if (switching) { dirty = false; }
    remote = r; attachedAccount = acct; hasAttached = true; var seq = ++loadSeq;
    if (!switching && dirty) { push(); return Promise.resolve(get()); }
    var startRev = rev;
    return Promise.resolve().then(function () { return r.load(); }).then(function (srv) {
      if (seq !== loadSeq || rev !== startRev) return get();
      if (srv && typeof srv === "object" && !Array.isArray(srv)) {
        current = Object.keys(srv).length ? normalize(srv) : normalize(null);
        save(current);
        apply(current);
      }
      return get();
    }).catch(function () { return get(); });
  }

  // ---- kéo đổi độ rộng cột (danh sách hội thoại, bảng thông tin) ----
  var LIMITS = { "--listw": [220, 560], "--infow": [240, 560] };
  function clamp(name, px) { var l = LIMITS[name]; return Math.max(l[0], Math.min(l[1], Math.round(px))); }
  function loadCols() { try { var o = JSON.parse(localStorage.getItem(WKEY) || "{}"); var r = {}; Object.keys(LIMITS).forEach(function (k) { if (Number(o[k]) > 0) r[k] = clamp(k, Number(o[k])); }); return r; } catch (e) { return {}; } }
  function saveCols(o) { try { localStorage.setItem(WKEY, JSON.stringify(o)); } catch (e) { /* riêng tư */ } }
  function applyCols(o, root) { root = root || document.documentElement; Object.keys(o).forEach(function (k) { root.style.setProperty(k, o[k] + "px"); }); }

  function makeHandle(name, anchor, edge, app) {
    var h = document.createElement("div");
    h.className = "resz"; h.setAttribute("role", "separator"); h.setAttribute("aria-orientation", "vertical"); h.tabIndex = 0;
    h.title = "Kéo để đổi độ rộng · nhấp đúp để về mặc định"; h.dataset.var = name;
    function place() { var r = anchor().getBoundingClientRect(); h.style.left = (edge === "right" ? r.right : r.left) - 3 + "px"; h.hidden = r.width === 0 || getComputedStyle(anchor()).display === "none"; }
    h.place = place;
    function commit(px) { var cols = loadCols(); cols[name] = clamp(name, px); applyCols(cols); saveCols(cols); place(); }
    h.addEventListener("pointerdown", function (ev) {
      ev.preventDefault(); h.setPointerCapture(ev.pointerId); h.classList.add("drag");
      var move = function (e) { var r = anchor().getBoundingClientRect(); commit(edge === "right" ? e.clientX - r.left : r.right - e.clientX); };
      var up = function () { h.classList.remove("drag"); h.removeEventListener("pointermove", move); h.removeEventListener("pointerup", up); h.removeEventListener("pointercancel", up); };
      h.addEventListener("pointermove", move); h.addEventListener("pointerup", up); h.addEventListener("pointercancel", up);
    });
    h.addEventListener("dblclick", function () { var cols = loadCols(); delete cols[name]; document.documentElement.style.removeProperty(name); saveCols(cols); place(); });
    h.addEventListener("keydown", function (e) {
      if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
      var cur = anchor().getBoundingClientRect().width, d = (e.key === "ArrowRight" ? 1 : -1) * (edge === "right" ? 1 : -1) * 16;
      commit(cur + d); e.preventDefault();
    });
    app.appendChild(h);
    return h;
  }
  function installResizers() {
    var app = document.querySelector(".app"), list = document.getElementById("listcol"), info = document.getElementById("info");
    if (!app || !list || app.dataset.resz) return;
    app.dataset.resz = "1"; applyCols(loadCols());
    var hs = [makeHandle("--listw", function () { return list; }, "right", app)];
    if (info) hs.push(makeHandle("--infow", function () { return info; }, "left", app));
    var again = function () { hs.forEach(function (h) { h.place(); }); };
    if (typeof ResizeObserver !== "undefined") { var ro = new ResizeObserver(again); ro.observe(app); ro.observe(list); if (info) ro.observe(info); }
    new MutationObserver(again).observe(app, { attributes: true, attributeFilter: ["data-info", "data-tab"] });
    window.addEventListener("resize", again); again();
  }

  apply(current);
  if (typeof window !== "undefined" && typeof window.addEventListener === "function") window.addEventListener("pagehide", flush);
  if (typeof document !== "undefined" && typeof document.addEventListener === "function") document.addEventListener("visibilitychange", function () { if (document.visibilityState === "hidden") flush(); });
  if (typeof document !== "undefined") { if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", installResizers); else installResizers(); }
  global.Look = { fontAvailable: fontAvailable, FONTS: FONTS, attach: attach, flush: flush, OPTS: OPTS, DEFAULT: DEFAULT, SIZE_MIN: SIZE_MIN, SIZE_MAX: SIZE_MAX, FSIZE_PX: FSIZE_PX, autoFontPx: autoFontPx, resolveFontPx: resolveFontPx, get: get, set: set, reset: reset, apply: apply, normalize: normalize, clamp: clamp, installResizers: installResizers };
})(typeof window !== "undefined" ? window : globalThis);
