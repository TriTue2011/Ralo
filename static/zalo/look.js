/* Tuỳ chỉnh giao diện kiểu Tele: phông chữ, cỡ chữ, màu nhấn, kiểu bong bóng, giãn dòng, nền khung chat và kéo đổi độ rộng cột.
   Lưu theo trình duyệt (localStorage, try/catch vì chế độ riêng tư). Không phụ thuộc app.js: app.js chỉ gọi Look.get/set/OPTS. */
(function (global) {
  "use strict";
  var KEY = "zalo-look", WKEY = "zalo-cols";
  var OPTS = {
    theme: [["auto", "Theo máy"], ["light", "Sáng"], ["dark", "Tối"], ["midnight", "Nửa đêm"], ["contrast", "Tương phản cao"], ["sepia", "Giấy cũ"], ["forest", "Rừng đêm"], ["amoled", "Đen tuyền (AMOLED)"], ["rose", "Hồng phấn"], ["ocean", "Biển xanh"], ["workspace", "Workspace"]],
    font: [["zalo", "Mặc định Ralo"], ["system", "Hệ thống"], ["sans", "Không chân (IBM Plex)"], ["serif", "Có chân"], ["mono", "Đơn cách"],
      ["arial", "Arial"], ["times", "Times New Roman"], ["georgia", "Georgia"], ["verdana", "Verdana"], ["tahoma", "Tahoma"], ["trebuchet", "Trebuchet MS"],
      ["segoe", "Segoe UI"], ["roboto", "Roboto"], ["calibri", "Calibri"], ["cambria", "Cambria"], ["palatino", "Palatino"], ["garamond", "Garamond"],
      ["couriernew", "Courier New"], ["consolas", "Consolas"], ["comic", "Comic Sans MS"], ["dejavu", "DejaVu Sans"], ["noto", "Noto Sans"], ["liberation", "Liberation Sans"]],
    fscope: [["chat", "Chỉ khung chat"], ["all", "Cả giao diện"]],
    fsize: [["auto", "Tự động"], ["sm", "Nhỏ"], ["md", "Vừa"], ["lg", "Lớn"], ["xl", "Rất lớn"]],
    accent: [["ralo", "Ralo (cam gỉ)"], ["blue", "Xanh dương"], ["green", "Xanh lá"], ["purple", "Tím"], ["orange", "Cam"], ["pink", "Hồng"], ["teal", "Xanh ngọc"], ["indigo", "Chàm Workspace"]],
    bubble: [["classic", "Cổ điển"], ["rounded", "Bo tròn"], ["compact", "Gọn"]],
    lh: [["compact", "Chặt"], ["normal", "Vừa"], ["relaxed", "Thoáng"]],
    bg: [["plain", "Phẳng"], ["pattern", "Chấm"], ["gradient", "Chuyển màu"]],
    bubble_style: [["solid", "Đặc"], ["glass", "Kính mờ"], ["clear", "Trong suốt"]]
  };
  var COLOR_KEYS = ["c_text", "c_text_out", "c_mention", "c_link", "c_quote", "c_meta", "c_bubble_in", "c_bubble_out"];
  var COLOR_VARS = {
    c_text: "--u-text",
    c_text_out: "--u-text-out",
    c_mention: "--u-mention",
    c_link: "--u-link",
    c_quote: "--u-quote",
    c_meta: "--u-meta",
    c_bubble_in: "--u-bubble-in",
    c_bubble_out: "--u-bubble-out"
  };
  var DEFAULT = {
    theme: "auto", font: "zalo", fscope: "chat", size: 0, fsize: "auto", accent: "ralo", bubble: "classic", lh: "normal", bg: "plain",
    bubble_style: "solid", bubble_alpha: 55, text_shadow: false,
    c_text: "", c_text_out: "", c_mention: "", c_link: "", c_quote: "", c_meta: "", c_bubble_in: "", c_bubble_out: "",
    rv: 1
  };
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
    teal: "#0b6b66",
    indigo: "#4a5ae8"
  };
  var LH = { compact: "1.25", normal: "1.45", relaxed: "1.7" };
  var SIZE_MIN = 12, SIZE_MAX = 22;
  var FSIZE_PX = { sm: 14, md: 16, lg: 18, xl: 20 };

  function normalizeHex(hex) {
    if (typeof hex !== "string") return null;
    var s = hex.trim();
    var m6 = /^#?([0-9a-fA-F]{6})$/.exec(s);
    if (m6) return "#" + m6[1];
    var m3 = /^#?([0-9a-fA-F])([0-9a-fA-F])([0-9a-fA-F])$/.exec(s);
    if (m3) return "#" + m3[1] + m3[1] + m3[2] + m3[2] + m3[3] + m3[3];
    return null;
  }
  function parseHex(hex) {
    var norm = normalizeHex(hex);
    if (!norm) return [206, 66, 43];
    var n = parseInt(norm.slice(1), 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }
  function toHex(r, g, b) {
    var hex2 = function (x) {
      var n = Math.round(Number(x));
      if (isNaN(n)) n = 0;
      if (n < 0) n = 0;
      else if (n > 255) n = 255;
      var s = n.toString(16);
      return s.length < 2 ? "0" + s : s;
    };
    return "#" + hex2(r) + hex2(g) + hex2(b);
  }
  function hexToRgbStr(hex) {
    var c = parseHex(hex);
    return c[0] + ", " + c[1] + ", " + c[2];
  }
  function strictHex(val) {
    return typeof val === "string" && /^#[0-9a-fA-F]{6}$/.test(val) ? val : "";
  }
  function shadowForHex(hex) {
    var c = parseHex(hex);
    var l = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) / 255;
    return l >= 0.45
      ? "0 1px 3px rgba(0, 0, 0, .75), 0 0 2px rgba(0, 0, 0, .55)"
      : "0 1px 2px rgba(255, 255, 255, .9), 0 0 2px rgba(255, 255, 255, .65)";
  }
  function mixHex(hexA, pctA, hexB) {
    var a = parseHex(hexA);
    var b = parseHex(hexB);
    var p = Number(pctA);
    var t = isNaN(p) ? 0 : Math.max(0, Math.min(1, p / 100));
    return toHex(
      a[0] * t + b[0] * (1 - t),
      a[1] * t + b[1] * (1 - t),
      a[2] * t + b[2] * (1 - t)
    );
  }
  var THEME_MIX = {
    light: { surface: "#ffffff", text: "#141824", bubbleIn: "#ffffff", soft: 12, rail: 86, ha: 82, hb: 96, bub: 15, mout: 58, fgMode: "accent", fgPct: 100, pillBg: "#ffffff", pillInk: "mix88" },
    dark: { surface: "#131a23", text: "#e8edf5", bubbleIn: "#1c2532", soft: 22, rail: 58, ha: 56, hb: 72, bub: 32, mout: 36, fgMode: "white", fgPct: 68, pillBg: "mix16", pillInk: "mix82" },
    midnight: { surface: "#0b0f16", text: "#dfe6f1", bubbleIn: "#121925", soft: 20, rail: 44, ha: 46, hb: 62, bub: 28, mout: 36, fgMode: "white", fgPct: 64, pillBg: "mix16", pillInk: "mix82" },
    contrast: { surface: "#ffffff", text: "#000000", bubbleIn: "#ffffff", soft: 14, rail: 0, ha: 0, hb: 0, bub: 16, mout: 58, fgMode: "black", fgPct: 85, pillBg: "#ffffff", pillInk: "#000000" },
    sepia: { surface: "#fbf6e9", text: "#3b2f1e", bubbleIn: "#fffaf0", soft: 14, rail: 72, ha: 74, hb: 86, bub: 18, mout: 58, fgMode: "accent", fgPct: 100, pillBg: "#ffffff", pillInk: "mix88" },
    forest: { surface: "#111c16", text: "#dcebe1", bubbleIn: "#14211a", soft: 22, rail: 48, ha: 50, hb: 66, bub: 30, mout: 36, fgMode: "white", fgPct: 68, pillBg: "#dcfce7", pillInk: "#064e24" },
    amoled: { surface: "#000000", text: "#e8e8e8", bubbleIn: "#101010", soft: 20, rail: 22, ha: 18, hb: 30, bub: 26, mout: 36, fgMode: "white", fgPct: 66, pillBg: "mix16", pillInk: "mix82" },
    rose: { surface: "#ffffff", text: "#3a1f27", bubbleIn: "#ffffff", soft: 14, rail: 82, ha: 80, hb: 94, bub: 16, mout: 58, fgMode: "accent", fgPct: 100, pillBg: "#ffffff", pillInk: "mix88" },
    ocean: { surface: "#ffffff", text: "#12313a", bubbleIn: "#ffffff", soft: 14, rail: 82, ha: 80, hb: 94, bub: 16, mout: 58, fgMode: "accent", fgPct: 100, pillBg: "#ffffff", pillInk: "mix88" },
    workspace: { surface: "#1e293b", text: "#f1f5f9", bubbleIn: "#1e293b", soft: 22, rail: 28, railBase: "#0f172a", ha: 44, hb: 60, bub: 28, mout: 36, fgMode: "white", fgPct: 62, pillBg: "mix16", pillInk: "mix82" }
  };
  function effectiveTheme(theme) {
    if (theme === "auto") {
      var mql = typeof global.matchMedia === "function" ? global.matchMedia("(prefers-color-scheme: dark)") : null;
      return (mql && mql.matches) ? "dark" : "light";
    }
    return Object.prototype.hasOwnProperty.call(THEME_MIX, theme) ? theme : "light";
  }
  function computeAccentPalette(hex, theme) {
    var t = THEME_MIX[effectiveTheme(theme)];
    var accent = normalizeHex(hex) || "#CE422B";
    var accentFg = accent;
    if (t.fgMode === "white") accentFg = mixHex(accent, t.fgPct, "#ffffff");
    else if (t.fgMode === "black") accentFg = mixHex(accent, t.fgPct, "#000000");
    var railPillBg = t.pillBg === "mix16" ? mixHex(accent, 16, "#ffffff") : t.pillBg;
    var railPillInk = t.pillInk;
    if (t.pillInk === "mix88") railPillInk = mixHex(accent, 88, "#000000");
    else if (t.pillInk === "mix82") railPillInk = mixHex(accent, 82, "#000000");
    var darkBase = t.railBase || "#000000";
    return {
      accent: accent,
      accentRgb: hexToRgbStr(accent),
      accentFg: accentFg,
      accentSoft: mixHex(accent, t.soft, t.surface),
      railBg: mixHex(accent, t.rail, darkBase),
      railPillBg: railPillBg,
      railPillInk: railPillInk,
      hdrA: mixHex(accent, t.ha, darkBase),
      hdrB: mixHex(accent, t.hb, darkBase),
      bubbleOut: mixHex(accent, t.bub, t.surface),
      meRingA: mixHex(accent, 75, "#ffffff"),
      meRingB: mixHex(accent, 55, "#ffffff"),
      callcardTgOn: mixHex(accent, 75, "#000000"),
      mentionOutFg: mixHex(accentFg, t.mout, t.text),
      mentionTagFg: mixHex(accentFg, 76, t.text)
    };
  }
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
    ["theme", "font", "fscope", "fsize", "accent", "bubble", "lh", "bg", "bubble_style"].forEach(function (key) { if (valid(OPTS[key], raw[key])) out[key] = raw[key]; });
    // Chuyển một lần (27/11): cài đặt lưu trước khi có màu Ralo mang accent «blue» là MẶC ĐỊNH CŨ, không phải lựa chọn ⇒ sang «ralo».
    // Có rv=1 nghĩa là đã chuyển — chọn lại «blue» sau đó vẫn giữ.
    if (raw.rv !== 1 && raw.accent === "blue") out.accent = "ralo";
    if (out.theme === "workspace" && !valid(OPTS.accent, raw.accent)) out.accent = "indigo";
    out.rv = 1;
    var n = Number(raw.size);
    if (n === 0 || (n >= SIZE_MIN && n <= SIZE_MAX && n === Math.round(n))) out.size = n;
    if (typeof raw.bubble_alpha === "number" && isFinite(raw.bubble_alpha) && raw.bubble_alpha >= 0 && raw.bubble_alpha <= 100 && raw.bubble_alpha === Math.round(raw.bubble_alpha)) {
      out.bubble_alpha = raw.bubble_alpha;
    }
    if (typeof raw.text_shadow === "boolean") out.text_shadow = raw.text_shadow;
    else out.text_shadow = out.bubble_style === "clear";
    COLOR_KEYS.forEach(function (ck) { out[ck] = strictHex(raw[ck]); });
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
    var pal = computeAccentPalette(hex, v.theme);
    st.setProperty("--accent", pal.accent);
    st.setProperty("--accent-rgb", pal.accentRgb);
    st.setProperty("--accent-ink", "#ffffff");
    st.setProperty("--accent-fg", pal.accentFg);
    st.setProperty("--accent-soft", pal.accentSoft);
    st.setProperty("--rail-bg", pal.railBg);
    st.setProperty("--rail-pill-bg", pal.railPillBg);
    st.setProperty("--rail-pill-ink", pal.railPillInk);
    st.setProperty("--hdr-a", pal.hdrA);
    st.setProperty("--hdr-b", pal.hdrB);
    st.setProperty("--bubble-out", pal.bubbleOut);
    st.setProperty("--bubble-out-ink", "var(--text)");
    st.setProperty("--me-ring-a", pal.meRingA);
    st.setProperty("--me-ring-b", pal.meRingB);
    st.setProperty("--mention-out-fg", pal.mentionOutFg);
    st.setProperty("--mention-tag-fg", pal.mentionTagFg);
    st.setProperty("--callcard-tg-on", pal.callcardTgOn);
    var bstyle = (v.bubble_style === "glass" || v.bubble_style === "clear") ? v.bubble_style : "solid";
    var balpha = (typeof v.bubble_alpha === "number" && isFinite(v.bubble_alpha)) ? Math.max(0, Math.min(100, Math.round(v.bubble_alpha))) : DEFAULT.bubble_alpha;
    var tshadow = typeof v.text_shadow === "boolean" ? v.text_shadow : (bstyle === "clear");
    COLOR_KEYS.forEach(function (ck) {
      var cv = strictHex(v[ck]);
      if (cv) st.setProperty(COLOR_VARS[ck], cv);
      else st.removeProperty(COLOR_VARS[ck]);
    });
    var qHex = strictHex(v.c_quote);
    if (qHex) st.setProperty("--u-quote-rgb", hexToRgbStr(qHex));
    else st.removeProperty("--u-quote-rgb");
    // Nhãn trong bong bóng (thời hạn tin…) theo «màu chữ phụ» người dùng đặt; không đặt thì giữ màu của chủ đề.
    var mHex = strictHex(v.c_meta);
    if (mHex) { st.setProperty("--u-meta-rgb", hexToRgbStr(mHex)); root.dataset.umeta = "1"; }
    else { st.removeProperty("--u-meta-rgb"); delete root.dataset.umeta; }
    if (bstyle === "glass") {
      var tInfo = THEME_MIX[effectiveTheme(v.theme)];
      var effIn = strictHex(v.c_bubble_in) || tInfo.bubbleIn;
      var effOut = strictHex(v.c_bubble_out) || pal.bubbleOut;
      st.setProperty("--u-bubble-alpha", (balpha / 100).toFixed(2));
      st.setProperty("--u-bubble-in-rgb", hexToRgbStr(effIn));
      st.setProperty("--u-bubble-out-rgb", hexToRgbStr(effOut));
    } else {
      st.removeProperty("--u-bubble-alpha");
      st.removeProperty("--u-bubble-in-rgb");
      st.removeProperty("--u-bubble-out-rgb");
    }
    if (tshadow) {
      var ct = strictHex(v.c_text);
      var cto = strictHex(v.c_text_out);
      if (ct) st.setProperty("--u-tshadow", shadowForHex(ct));
      else st.removeProperty("--u-tshadow");
      if (cto) st.setProperty("--u-tshadow-out", shadowForHex(cto));
      else st.removeProperty("--u-tshadow-out");
    } else {
      st.removeProperty("--u-tshadow");
      st.removeProperty("--u-tshadow-out");
    }
    root.dataset.theme = v.theme; root.dataset.bubble = v.bubble; root.dataset.chatbg = v.bg; root.dataset.fsize = v.fsize;
    root.dataset.bstyle = bstyle; root.dataset.tshadow = tshadow ? "1" : "0";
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
  function set(patch) {
    rev++; dirty = true;
    var merged = Object.assign({}, current, patch, { rv: 1 });
    // Workspace dùng chàm khi chuyển từ màu mặc định; lựa chọn màu rõ ràng luôn được giữ.
    if (patch && patch.theme === "workspace" && current.theme !== "workspace" &&
        current.accent === DEFAULT.accent && !Object.prototype.hasOwnProperty.call(patch, "accent")) {
      merged.accent = "indigo";
    }
    if (patch && typeof patch.text_shadow !== "boolean") {
      if (patch.bubble_style === "clear" && current.bubble_style !== "clear") merged.text_shadow = true;
      else if (patch.bubble_style && patch.bubble_style !== "clear" && current.bubble_style === "clear") merged.text_shadow = false;
    }
    current = normalize(merged);
    save(current); apply(current); push();
    return get();
  }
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
  if (typeof global.matchMedia === "function") {
    var darkMql = global.matchMedia("(prefers-color-scheme: dark)");
    if (darkMql) {
      var onSchemeChange = function () { if (current.theme === "auto") apply(current); };
      if (typeof darkMql.addEventListener === "function") darkMql.addEventListener("change", onSchemeChange);
      else if (typeof darkMql.addListener === "function") darkMql.addListener(onSchemeChange);
    }
  }
  if (typeof window !== "undefined" && typeof window.addEventListener === "function") window.addEventListener("pagehide", flush);
  if (typeof document !== "undefined" && typeof document.addEventListener === "function") document.addEventListener("visibilitychange", function () { if (document.visibilityState === "hidden") flush(); });
  if (typeof document !== "undefined") { if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", installResizers); else installResizers(); }
  global.Look = { fontAvailable: fontAvailable, FONTS: FONTS, attach: attach, flush: flush, OPTS: OPTS, DEFAULT: DEFAULT, SIZE_MIN: SIZE_MIN, SIZE_MAX: SIZE_MAX, FSIZE_PX: FSIZE_PX, COLOR_KEYS: COLOR_KEYS, COLOR_VARS: COLOR_VARS, strictHex: strictHex, autoFontPx: autoFontPx, resolveFontPx: resolveFontPx, get: get, set: set, reset: reset, apply: apply, normalize: normalize, clamp: clamp, installResizers: installResizers, mixHex: mixHex, computeAccentPalette: computeAccentPalette };
})(typeof window !== "undefined" ? window : globalThis);
