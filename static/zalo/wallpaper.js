/* Hình nền khung chat theo từng hội thoại + mặc định (màu, chuyển màu, 16 mẫu, ảnh tự gán).
   MÔ-ĐUN DÙNG CHUNG với Tele (cùng mô hình dữ liệu, cùng danh sách mẫu, cùng JS): không phụ thuộc app.js — chỉ cần DOM + fetch do app truyền vào.
   Mô hình: {kind:"tile",file} (ảnh lát từ GÓI ẢNH NGOÀI, ví dụ ảnh nền của APK Ralo nhập bằng scripts/nhap_hinh_nen_apk.py) | {kind:"emoji",emoji:"🐥",color} (nền màu lát biểu tượng, kiểu «chủ đề emoji» của Telegram) | {kind:"color",color} | {kind:"gradient",from,to,angle} | {kind:"preset",id} | {kind:"image",file,dim:0-80,blur:0-20}. */
(function (global) {
  "use strict";
  var MAX_IMAGE = 3 * 1024 * 1024, MAX_SIDE = 1920;
  var svg = function (body, w, h) { return "url(\"data:image/svg+xml;utf8," + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="' + w + '" height="' + h + '">' + body + "</svg>") + "\")"; };
  // Mỗi mẫu: id (khớp PRESETS ở Rust), nhãn, nhóm, css = {background, size?} (có thể nhiều lớp).
  var PRESETS = [
    { id: "sunrise", label: "Bình minh", group: "gradient", bg: "linear-gradient(160deg,#ffe29f,#ffa99f 55%,#ff719a)" },
    { id: "ocean", label: "Đại dương", group: "gradient", bg: "linear-gradient(160deg,#a1c4fd,#c2e9fb)" },
    { id: "forest", label: "Rừng xanh", group: "gradient", bg: "linear-gradient(160deg,#d4fc79,#96e6a1)" },
    { id: "dusk", label: "Hoàng hôn tím", group: "gradient", bg: "linear-gradient(160deg,#a18cd1,#fbc2eb)" },
    { id: "peach", label: "Đào", group: "gradient", bg: "linear-gradient(160deg,#ffecd2,#fcb69f)" },
    { id: "mint", label: "Bạc hà", group: "gradient", bg: "linear-gradient(160deg,#c1f0e8,#e0f7fa)" },
    { id: "night", label: "Đêm", group: "gradient", bg: "linear-gradient(160deg,#0f2027,#203a43 55%,#2c5364)" },
    { id: "aurora", label: "Cực quang", group: "gradient", bg: "linear-gradient(160deg,#00c9ff,#92fe9d)" },
    { id: "dots", label: "Chấm bi", group: "pattern", bg: "radial-gradient(rgba(60,80,120,.22) 1.2px,transparent 1.6px) 0 0/16px 16px,#eef2f7" },
    { id: "grid", label: "Kẻ ô", group: "pattern", bg: "linear-gradient(rgba(60,80,120,.12) 1px,transparent 1px) 0 0/24px 24px,linear-gradient(90deg,rgba(60,80,120,.12) 1px,transparent 1px) 0 0/24px 24px,#f4f7fb" },
    { id: "waves", label: "Sóng", group: "pattern", bg: svg('<path d="M0 20 Q15 5 30 20 T60 20" fill="none" stroke="rgba(40,110,180,.25)" stroke-width="2"/>', 60, 40) + " 0 0/60px 40px,#e6f2fb" },
    { id: "diagonal", label: "Sọc chéo", group: "pattern", bg: "repeating-linear-gradient(45deg,rgba(90,110,150,.12) 0 6px,transparent 6px 16px),#f1f4f9" },
    { id: "stars", label: "Sao", group: "pattern", bg: svg('<g fill="rgba(255,255,255,.55)"><circle cx="10" cy="12" r="1.4"/><circle cx="48" cy="30" r="1"/><circle cx="30" cy="52" r="1.6"/><circle cx="64" cy="8" r="1"/></g>', 70, 70) + " 0 0/70px 70px,linear-gradient(160deg,#1b2440,#2a1f4d)" },
    { id: "bubbles", label: "Bong bóng", group: "pattern", bg: svg('<g fill="none" stroke="rgba(60,140,200,.28)" stroke-width="1.5"><circle cx="14" cy="16" r="8"/><circle cx="52" cy="42" r="12"/><circle cx="26" cy="58" r="5"/></g>', 80, 80) + " 0 0/80px 80px,#e8f5ff" },
    { id: "paper", label: "Giấy", group: "pattern", bg: "radial-gradient(rgba(120,100,60,.08) 1px,transparent 1.4px) 0 0/6px 6px,#f6f1e7" },
    { id: "carbon", label: "Sợi carbon", group: "pattern", bg: "repeating-linear-gradient(45deg,rgba(255,255,255,.05) 0 2px,transparent 2px 6px),linear-gradient(#1d1f23,#17191c)" }
  ];
  var COLORS = ["#ffffff", "#f1f2f4", "#e8f0fe", "#e3f5ea", "#fff4d6", "#fde8ef", "#efe8fb", "#dff4f2", "#cfd8dc", "#90a4ae",
    "#455a64", "#263238", "#101820", "#0b3d91", "#1b5e20", "#6a1b9a", "#b71c1c", "#e65100"];
  var HEX = /^#[0-9a-fA-F]{6}$/, FILE = /^[0-9a-f]{32}\.(jpg|png|webp)$/;

  function art() { return global.WallpaperArt ? global.WallpaperArt.SAMPLES : []; }
  function presetIds() { return PRESETS.map(function (p) { return p.id; }).concat(art().map(function (a) { return a.id; })); }
  // Biểu tượng cho nền emoji: 1–8 ký tự KHÔNG phải ASCII (emoji, kể cả chuỗi ghép ZWJ) — chặn mọi ký tự có thể phá SVG/CSS. Khớp wallpaper.rs::emoji_ok.
  var EMOJI = ["🐥", "⛄", "🌸", "🐱", "🐶", "🚀", "🎄", "⚽", "🍜", "❤️", "🌙", "🎮"];
  function emojiOk(s) { if (typeof s !== "string" || s.length === 0 || s.length > 32) return false; var n = 0; for (var c of s) { if (c.codePointAt(0) < 0x80) return false; n++; } return n >= 1 && n <= 8; }
  function emojiTile(em) {
    var t = "font-size='26' opacity='.22'";
    return "url(\"data:image/svg+xml;utf8," + encodeURIComponent("<svg xmlns='http://www.w3.org/2000/svg' width='72' height='72'><text x='6' y='28' " + t + ">" + em + "</text><text x='40' y='62' " + t + " transform='rotate(-14 54 52)'>" + em + "</text></svg>") + "\")";
  }
  var PACKRE = /^[A-Za-z0-9_-]{1,40}\.(png|jpe?g|webp)$/, packUrlFn = function (f) { return f; }, teleUrlFn = function (f) { return f; };
  var ZALO_ID = /^[A-Za-z0-9_-]{1,64}$/, zaloUrlFn = function (u) { return u; };
  var ZALO_HOSTS = ["zadn.vn", "zdn.vn", "zalo.me", "zaloapp.com", "zalocdn.com"];
  function zaloUrlOk(raw) {
    if (typeof raw !== "string" || !raw || raw.length > 1024 || /[\u0000-\u001f\u007f\s"']/.test(raw)) return false;
    var parsed;
    try { parsed = new URL(raw); } catch (e) { return false; }
    if (parsed.protocol !== "https:" || parsed.username !== "" || parsed.password !== "" || parsed.port !== "") return false;
    var host = (parsed.hostname || "").toLowerCase();
    return ZALO_HOSTS.some(function (suf) { return host === suf || host.slice(-suf.length - 1) === "." + suf; });
  }
  function normalize(e) {
    if (!e || typeof e !== "object") return null;
    if (e.kind === "tile" && PACKRE.test(e.file || "")) return { kind: "tile", file: e.file };
    if (e.kind === "tele" && PACKRE.test(e.file || "")) return { kind: "tele", file: e.file };
    if (e.kind === "zalo") {
      var zid = typeof e.id === "string" ? e.id.trim() : "";
      var rawBg = typeof e.background_url === "string" ? e.background_url.trim() : (typeof e.url === "string" ? e.url.trim() : "");
      if (!ZALO_ID.test(zid) || zid === "0" || !zaloUrlOk(rawBg)) return null;
      var rawThumb = typeof e.thumb_url === "string" ? e.thumb_url.trim() : (typeof e.thumb === "string" ? e.thumb.trim() : "");
      var zthumb = (rawThumb && zaloUrlOk(rawThumb)) ? rawThumb : rawBg;
      var ztitle = typeof e.title === "string" ? e.title.trim().slice(0, 128) : "";
      var zcol = Number.isInteger(e.action_bar_color) && e.action_bar_color >= -2147483648 && e.action_bar_color <= 2147483647 ? e.action_bar_color : 1073741824;
      return { kind: "zalo", id: zid, title: ztitle, background_url: rawBg, thumb_url: zthumb, action_bar_color: zcol };
    }
    if (e.kind === "emoji" && emojiOk(e.emoji) && HEX.test(e.color || "")) return { kind: "emoji", emoji: e.emoji, color: e.color.toLowerCase() };
    if (e.kind === "color" && HEX.test(e.color || "")) return { kind: "color", color: e.color.toLowerCase() };
    if (e.kind === "gradient" && HEX.test(e.from || "") && HEX.test(e.to || "")) { var a = Number(e.angle); return { kind: "gradient", from: e.from.toLowerCase(), to: e.to.toLowerCase(), angle: a >= 0 && a <= 360 ? Math.round(a) : 160 }; }
    if (e.kind === "preset" && presetIds().indexOf(e.id) >= 0) return { kind: "preset", id: e.id };
    if (e.kind === "image" && FILE.test(e.file || "")) { var d = Number(e.dim) || 0, b = Number(e.blur) || 0; return { kind: "image", file: e.file, dim: Math.max(0, Math.min(80, Math.round(d))), blur: Math.max(0, Math.min(20, Math.round(b))) }; }
    return null;
  }
  /** Hình nền áp cho hội thoại (type = "user"|"group"): riêng của hội thoại, nếu không có thì mặc định, nếu không có thì null. */
  function resolve(settings, type, id) {
    var s = settings || {}, key = (type === "group" ? "group" : "user") + "|" + id;
    return normalize((s.chats || {})[key]) || normalize(s.default) || null;
  }
  /** Kiểu CSS của lớp nền: {background, filter, transform, dim}; image cần imageUrl(file). */
  function style(entry, imageUrl) {
    var e = normalize(entry);
    if (!e) return { background: "", filter: "", transform: "", dim: 0 };
    if (e.kind === "tile") {
      var isTg = e.file && e.file.slice(0, 3) === "tg_";
      var u = isTg ? teleUrlFn(e.file) : packUrlFn(e.file);
      var bg = isTg ? "center/cover no-repeat url(" + JSON.stringify(u) + ")" : "url(" + JSON.stringify(u) + ") 0 0 / auto repeat, #f3f4f6";
      return { background: bg, filter: "", transform: "", dim: 0 };
    }
    if (e.kind === "tele") return { background: "center/cover no-repeat url(" + JSON.stringify(teleUrlFn(e.file)) + ")", filter: "", transform: "", dim: 0 };
    if (e.kind === "zalo") {
      var zu = zaloUrlFn(e.background_url);
      return { background: zu ? "center/cover no-repeat url(" + JSON.stringify(zu) + ")" : "", filter: "", transform: "", dim: 0 };
    }
    if (e.kind === "emoji") return { background: emojiTile(e.emoji) + " 0 0 / 72px 72px repeat, " + e.color, filter: "", transform: "", dim: 0 };
    if (e.kind === "color") return { background: e.color, filter: "", transform: "", dim: 0 };
    if (e.kind === "gradient") return { background: "linear-gradient(" + e.angle + "deg," + e.from + "," + e.to + ")", filter: "", transform: "", dim: 0 };
    if (e.kind === "preset") {
      var p = PRESETS.filter(function (x) { return x.id === e.id; })[0];
      return { background: p ? p.bg : global.WallpaperArt.css(e.id), filter: "", transform: "", dim: 0 };
    }
    return { background: "center/cover no-repeat url(\"" + imageUrl(e.file) + "\")", filter: e.blur ? "blur(" + e.blur + "px)" : "", transform: e.blur ? "scale(1.08)" : "", dim: e.dim / 100 };
  }

  // ---- lớp nền phía sau danh sách tin (không cuộn theo tin) ----
  function mount(msgs) {
    if (!msgs || msgs.parentNode.classList.contains("wp-wrap")) return msgs && msgs.parentNode;
    var wrap = document.createElement("div"); wrap.className = "wp-wrap";
    var layer = document.createElement("div"); layer.className = "wp-layer"; layer.setAttribute("aria-hidden", "true");
    var dim = document.createElement("div"); dim.className = "wp-dim"; dim.setAttribute("aria-hidden", "true");
    msgs.parentNode.insertBefore(wrap, msgs); wrap.append(layer, dim, msgs); return wrap;
  }
  function show(wrap, entry, imageUrl) {
    if (!wrap) return;
    var layer = wrap.querySelector(".wp-layer"), dim = wrap.querySelector(".wp-dim"), st = style(entry, imageUrl || function (f) { return f; });
    layer.style.background = st.background; layer.style.filter = st.filter; layer.style.transform = st.transform;
    dim.style.background = st.dim ? "rgba(0,0,0," + st.dim + ")" : "";
    wrap.dataset.wp = st.background ? "on" : "";
  }

  // ---- ảnh: tự nén nếu quá lớn (≤ 3 MB, cạnh dài ≤ 1920 px) ----
  function shrink(file) {
    return new Promise(function (resolve, reject) {
      if (!/^image\/(jpeg|png|webp)$/.test(file.type)) return reject(new Error("Chỉ nhận ảnh JPEG, PNG hoặc WebP."));
      var url = URL.createObjectURL(file), img = new Image();
      img.onload = function () {
        URL.revokeObjectURL(url);
        var w = img.naturalWidth, h = img.naturalHeight, scale = Math.min(1, MAX_SIDE / Math.max(w, h));
        if (file.size <= MAX_IMAGE && scale === 1) return resolve(file);
        var c = document.createElement("canvas"); c.width = Math.max(1, Math.round(w * scale)); c.height = Math.max(1, Math.round(h * scale));
        c.getContext("2d").drawImage(img, 0, 0, c.width, c.height);
        c.toBlob(function (blob) { blob && blob.size <= MAX_IMAGE ? resolve(blob) : reject(new Error("Ảnh vẫn quá lớn sau khi nén (tối đa 3 MB).")); }, "image/jpeg", 0.85);
      };
      img.onerror = function () { URL.revokeObjectURL(url); reject(new Error("Không đọc được ảnh này.")); };
      img.src = url;
    });
  }

  function drawLinearGrad(ctx, w, h, angleDeg, stops) {
    var rad = (angleDeg * Math.PI) / 180;
    var dx = Math.sin(rad), dy = -Math.cos(rad);
    var half = (Math.abs(dx) * w + Math.abs(dy) * h) / 2;
    var g = ctx.createLinearGradient(w / 2 - dx * half, h / 2 - dy * half, w / 2 + dx * half, h / 2 + dy * half);
    for (var i = 0; i < stops.length; i++) g.addColorStop(stops[i][0], stops[i][1]);
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, w, h);
  }
  function drawDiagonalStripes(ctx, w, h, color, stripeW, period) {
    var diag = w + h;
    ctx.save();
    ctx.translate(w / 2, h / 2);
    ctx.rotate(-Math.PI / 4);
    ctx.fillStyle = color;
    for (var x = -diag; x < diag; x += period) ctx.fillRect(x, -diag, stripeW, diag * 2);
    ctx.restore();
  }
  function canvasToJpegBlob(canvas) {
    return new Promise(function (resolve, reject) {
      canvas.toBlob(function (blob) {
        if (blob) resolve(blob);
        else reject(new Error("Không xuất được ảnh hình nền."));
      }, "image/jpeg", 0.88);
    });
  }
  function loadCanvasImage(src) {
    return new Promise(function (resolve, reject) {
      if (!src) return reject(new Error("Thiếu địa chỉ ảnh hình nền."));
      var img = new Image();
      img.crossOrigin = "anonymous";
      img.onload = function () { resolve(img); };
      img.onerror = function () { reject(new Error("Không tải được ảnh hình nền.")); };
      img.src = src;
    });
  }
  function drawCover(ctx, img, w, h, scaleExtra) {
    var iw = img.naturalWidth || img.width || w;
    var ih = img.naturalHeight || img.height || h;
    var scale = Math.max(w / iw, h / ih) * (scaleExtra || 1);
    var dw = iw * scale, dh = ih * scale;
    ctx.drawImage(img, (w - dw) / 2, (h - dh) / 2, dw, dh);
  }
  function renderEntryToBlob(entry, imageUrl) {
    var e = normalize(entry);
    if (!e || (e.kind !== "color" && e.kind !== "gradient" && e.kind !== "emoji" && e.kind !== "preset" && e.kind !== "image" && e.kind !== "tile")) {
      return Promise.reject(new Error("Chỉ hỗ trợ xuất hình nền màu, chuyển màu, biểu tượng, ảnh hoặc mẫu có sẵn."));
    }
    var W = 720, H = 1280;
    var c = document.createElement("canvas");
    c.width = W; c.height = H;
    var ctx = c.getContext("2d");
    if (!ctx) return Promise.reject(new Error("Không khởi tạo được canvas hình nền."));
    if (e.kind === "image") {
      var imgSrc = typeof imageUrl === "function" ? imageUrl(e.file) : e.file;
      return loadCanvasImage(imgSrc).then(function (img) {
        if (e.blur > 0) {
          ctx.save();
          ctx.filter = "blur(" + (e.blur * 2) + "px)";
          drawCover(ctx, img, W, H, 1.08);
          ctx.restore();
        } else {
          drawCover(ctx, img, W, H, 1);
        }
        if (e.dim > 0) {
          ctx.fillStyle = "rgba(0,0,0," + (e.dim / 100) + ")";
          ctx.fillRect(0, 0, W, H);
        }
        return canvasToJpegBlob(c);
      });
    }
    if (e.kind === "tile") {
      var isTg = e.file.slice(0, 3) === "tg_";
      var tileSrc = isTg ? teleUrlFn(e.file) : packUrlFn(e.file);
      return loadCanvasImage(tileSrc).then(function (img) {
        if (isTg) {
          drawCover(ctx, img, W, H, 1);
        } else {
          ctx.fillStyle = "#f3f4f6";
          ctx.fillRect(0, 0, W, H);
          var pat = ctx.createPattern(img, "repeat");
          if (pat) {
            ctx.fillStyle = pat;
            ctx.fillRect(0, 0, W, H);
          } else {
            drawCover(ctx, img, W, H, 1);
          }
        }
        return canvasToJpegBlob(c);
      });
    }
    if (e.kind === "color") {
      ctx.fillStyle = e.color;
      ctx.fillRect(0, 0, W, H);
      return canvasToJpegBlob(c);
    }
    if (e.kind === "gradient") {
      drawLinearGrad(ctx, W, H, e.angle, [[0, e.from], [1, e.to]]);
      return canvasToJpegBlob(c);
    }
    if (e.kind === "emoji") {
      ctx.fillStyle = e.color;
      ctx.fillRect(0, 0, W, H);
      var et = document.createElement("canvas");
      et.width = 144; et.height = 144;
      var ec = et.getContext("2d");
      ec.scale(2, 2);
      ec.globalAlpha = 0.22;
      ec.font = "26px sans-serif";
      ec.fillText(e.emoji, 6, 28);
      ec.save();
      ec.translate(54, 52);
      ec.rotate((-14 * Math.PI) / 180);
      ec.translate(-54, -52);
      ec.fillText(e.emoji, 40, 62);
      ec.restore();
      var ep = ctx.createPattern(et, "repeat");
      if (ep) { ctx.fillStyle = ep; ctx.fillRect(0, 0, W, H); }
      return canvasToJpegBlob(c);
    }
    var GRAD_PRESETS = {
      sunrise: [[0, "#ffe29f"], [0.55, "#ffa99f"], [1, "#ff719a"]],
      ocean: [[0, "#a1c4fd"], [1, "#c2e9fb"]],
      forest: [[0, "#d4fc79"], [1, "#96e6a1"]],
      dusk: [[0, "#a18cd1"], [1, "#fbc2eb"]],
      peach: [[0, "#ffecd2"], [1, "#fcb69f"]],
      mint: [[0, "#c1f0e8"], [1, "#e0f7fa"]],
      night: [[0, "#0f2027"], [0.55, "#203a43"], [1, "#2c5364"]],
      aurora: [[0, "#00c9ff"], [1, "#92fe9d"]]
    };
    if (GRAD_PRESETS[e.id]) {
      drawLinearGrad(ctx, W, H, 160, GRAD_PRESETS[e.id]);
      return canvasToJpegBlob(c);
    }
    var pt, pc;
    if (e.id === "dots") {
      ctx.fillStyle = "#eef2f7"; ctx.fillRect(0, 0, W, H);
      pt = document.createElement("canvas"); pt.width = 32; pt.height = 32; pc = pt.getContext("2d");
      pc.scale(2, 2); pc.fillStyle = "rgba(60,80,120,.22)";
      pc.beginPath(); pc.arc(8, 8, 1.4, 0, Math.PI * 2); pc.fill();
      ctx.fillStyle = ctx.createPattern(pt, "repeat"); ctx.fillRect(0, 0, W, H);
      return canvasToJpegBlob(c);
    }
    if (e.id === "grid") {
      ctx.fillStyle = "#f4f7fb"; ctx.fillRect(0, 0, W, H);
      pt = document.createElement("canvas"); pt.width = 48; pt.height = 48; pc = pt.getContext("2d");
      pc.scale(2, 2); pc.fillStyle = "rgba(60,80,120,.12)";
      pc.fillRect(0, 0, 24, 1); pc.fillRect(0, 0, 1, 24);
      ctx.fillStyle = ctx.createPattern(pt, "repeat"); ctx.fillRect(0, 0, W, H);
      return canvasToJpegBlob(c);
    }
    if (e.id === "waves") {
      ctx.fillStyle = "#e6f2fb"; ctx.fillRect(0, 0, W, H);
      pt = document.createElement("canvas"); pt.width = 120; pt.height = 80; pc = pt.getContext("2d");
      pc.scale(2, 2); pc.strokeStyle = "rgba(40,110,180,.25)"; pc.lineWidth = 2;
      pc.beginPath(); pc.moveTo(0, 20); pc.quadraticCurveTo(15, 5, 30, 20); pc.quadraticCurveTo(45, 35, 60, 20); pc.stroke();
      ctx.fillStyle = ctx.createPattern(pt, "repeat"); ctx.fillRect(0, 0, W, H);
      return canvasToJpegBlob(c);
    }
    if (e.id === "diagonal") {
      ctx.fillStyle = "#f1f4f9"; ctx.fillRect(0, 0, W, H);
      drawDiagonalStripes(ctx, W, H, "rgba(90,110,150,.12)", 12, 32);
      return canvasToJpegBlob(c);
    }
    if (e.id === "stars") {
      drawLinearGrad(ctx, W, H, 160, [[0, "#1b2440"], [1, "#2a1f4d"]]);
      pt = document.createElement("canvas"); pt.width = 140; pt.height = 140; pc = pt.getContext("2d");
      pc.scale(2, 2); pc.fillStyle = "rgba(255,255,255,.55)";
      [[10, 12, 1.4], [48, 30, 1], [30, 52, 1.6], [64, 8, 1]].forEach(function (s) {
        pc.beginPath(); pc.arc(s[0], s[1], s[2], 0, Math.PI * 2); pc.fill();
      });
      ctx.fillStyle = ctx.createPattern(pt, "repeat"); ctx.fillRect(0, 0, W, H);
      return canvasToJpegBlob(c);
    }
    if (e.id === "bubbles") {
      ctx.fillStyle = "#e8f5ff"; ctx.fillRect(0, 0, W, H);
      pt = document.createElement("canvas"); pt.width = 160; pt.height = 160; pc = pt.getContext("2d");
      pc.scale(2, 2); pc.strokeStyle = "rgba(60,140,200,.28)"; pc.lineWidth = 1.5;
      [[14, 16, 8], [52, 42, 12], [26, 58, 5]].forEach(function (b) {
        pc.beginPath(); pc.arc(b[0], b[1], b[2], 0, Math.PI * 2); pc.stroke();
      });
      ctx.fillStyle = ctx.createPattern(pt, "repeat"); ctx.fillRect(0, 0, W, H);
      return canvasToJpegBlob(c);
    }
    if (e.id === "paper") {
      ctx.fillStyle = "#f6f1e7"; ctx.fillRect(0, 0, W, H);
      pt = document.createElement("canvas"); pt.width = 12; pt.height = 12; pc = pt.getContext("2d");
      pc.scale(2, 2); pc.fillStyle = "rgba(120,100,60,.08)";
      pc.beginPath(); pc.arc(3, 3, 1.1, 0, Math.PI * 2); pc.fill();
      ctx.fillStyle = ctx.createPattern(pt, "repeat"); ctx.fillRect(0, 0, W, H);
      return canvasToJpegBlob(c);
    }
    if (e.id === "carbon") {
      drawLinearGrad(ctx, W, H, 180, [[0, "#1d1f23"], [1, "#17191c"]]);
      drawDiagonalStripes(ctx, W, H, "rgba(255,255,255,.05)", 4, 12);
      return canvasToJpegBlob(c);
    }
    var sample = art().filter(function (a) { return a.id === e.id; })[0];
    if (!sample || !sample.svg) return Promise.reject(new Error("Không tìm thấy mẫu hình nền."));
    var svgSrc = sample.svg.replace(/^<svg\s+/, '<svg width="' + W + '" height="' + H + '" ');
    return new Promise(function (resolve, reject) {
      var img = new Image();
      img.onload = function () {
        ctx.drawImage(img, 0, 0, W, H);
        canvasToJpegBlob(c).then(resolve, reject);
      };
      img.onerror = function () { reject(new Error("Không vẽ được mẫu hình nền.")); };
      img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svgSrc);
    });
  }

  // ---- hộp chọn hình nền (bố cục như Ralo «Đổi hình nền» / Telegram «Chọn chủ đề»: lưới ảnh mẫu, ô chọn ảnh, ô «không có», xem trước ngày/đêm) ----
  function el(tag, attrs) {
    var n = document.createElement(tag), kids = Array.prototype.slice.call(arguments, 2);
    Object.keys(attrs || {}).forEach(function (k) { if (k === "class") n.className = attrs[k]; else if (k.slice(0, 2) === "on") n.addEventListener(k.slice(2), attrs[k]); else if (attrs[k] !== null && attrs[k] !== undefined && attrs[k] !== false) n.setAttribute(k, attrs[k]); });
    kids.flat().forEach(function (k) { if (k !== null && k !== undefined) n.append(k); });
    return n;
  }
  /** opts: {title, current(entry|null), inheritLabel, imageUrl(file), mine:[file…] (ảnh đã dùng để chọn lại), upload(blob)->Promise<{file}|{error}>,
        save(entry|null,{both})->Promise<{ok}|{error}>, both:{label,checked}|undefined (đổi cho cả hai bên — chỉ hiện khi bên kia hỗ trợ), onClose()} */
  function openPicker(opts) {
    var old = document.getElementById("wp-dlg"); if (old) { if (old.__close) old.__close(); else old.remove(); }
    var bothDisabled = !!(opts.both && opts.both.disabled);
    var bothReason = (opts.both && opts.both.reason) || "";
    var draft = normalize(opts.current) || null, busy = false, night = false, both = bothDisabled ? false : !!(opts.both && opts.both.checked);
    var hadInitial = !!draft, pickedNone = false, zaloLoading = false, zaloError = opts.zaloError || "";
    var tab = draft ? (({ color: "color", gradient: "gradient", preset: "gallery", image: "image", emoji: "emoji", tile: "pack", tele: "gallery", zalo: "gallery" })[draft.kind] || "gallery") : "gallery";
    function parseZaloItems(arr) {
      var out = [], seen = {};
      if (!Array.isArray(arr)) return out;
      for (var i = 0; i < arr.length; i++) {
        var it = arr[i];
        if (!it || typeof it !== "object") continue;
        var n = normalize({
          kind: "zalo",
          id: it.id,
          title: it.title,
          background_url: it.background_url,
          url: it.url,
          thumb_url: it.thumb_url,
          thumb: it.thumb,
          action_bar_color: it.action_bar_color
        });
        if (n && !seen[n.id]) {
          seen[n.id] = true;
          out.push(n);
        }
      }
      return out;
    }
    var zaloList = parseZaloItems(opts.zaloThemes);
    var msg = el("p", { class: "wp-msg", role: "status" });
    var nightBtn = el("button", { type: "button", class: "wp-night", id: "wp-night", "aria-pressed": "false", title: "Xem trước ban ngày / ban đêm", "aria-label": "Xem trước ban đêm", onclick: function () {
      night = !night; preview.dataset.night = night ? "1" : ""; nightBtn.setAttribute("aria-pressed", String(night)); nightBtn.textContent = night ? "🌙" : "☀️"; } }, "☀️");
    var preview = el("div", { class: "wp-preview" }, el("div", { class: "wp-layer" }), el("div", { class: "wp-dim" }), nightBtn,
      el("div", { class: "wp-sample in" }, "Xin chào! Đây là tin nhận."), el("div", { class: "wp-sample out" }, "Tin gửi trên hình nền này."));
    var body = el("div", { class: "wp-body" });
    function paint() { show(preview, draft, opts.imageUrl); }
    function say(t, bad) { msg.textContent = t || ""; msg.className = "wp-msg" + (bad ? " bad" : ""); }
    function pickColor(c) { draft = { kind: "color", color: c }; pickedNone = false; tab = "color"; paint(); drawBody(); }
    var tabs = [["gallery", "Bộ sưu tập"], ["color", "Màu"], ["gradient", "Chuyển màu"], ["image", "Ảnh của tôi"], ["emoji", "Biểu tượng"], ["pack", "Từ APK"]];
    var tablist = el("div", { class: "wp-tabs", role: "tablist", "aria-label": "Loại hình nền" });
    function drawTabs() {
      tablist.replaceChildren.apply(tablist, tabs.map(function (t) {
        return el("button", { type: "button", role: "tab", "aria-selected": String(tab === t[0]), class: "wp-tab" + (tab === t[0] ? " on" : ""), onclick: function () { tab = t[0]; drawTabs(); drawBody(); } }, t[1]);
      }));
    }
    var fileInput = el("input", { type: "file", accept: "image/jpeg,image/png,image/webp", hidden: true, "aria-label": "Chọn ảnh làm hình nền", onchange: function (e) { upload(e.target.files && e.target.files[0]); e.target.value = ""; } });
    function isOn(kind, id) {
      if (kind === "zalo") return !!(draft && draft.kind === "zalo" && (id === undefined || draft.id === id));
      return !!(draft && (draft.kind === kind || (kind === "tile" && draft.kind === "tele") || (kind === "tele" && draft.kind === "tile")) && (id === undefined || draft.id === id || draft.file === id));
    }
    function tile(cls, label, css, on, click, content) {
      return el("button", { type: "button", class: "wp-pr " + cls + (on ? " on" : ""), "aria-label": label, title: label, "aria-pressed": String(!!on), style: css ? "background:" + css : null, onclick: click }, content || el("span", {}, label));
    }
    function refreshZalo() {
      if (zaloLoading || typeof opts.onRefreshZalo !== "function") return;
      zaloLoading = true;
      zaloError = "";
      drawBody();
      Promise.resolve(opts.onRefreshZalo()).then(function (res) {
        zaloLoading = false;
        if (Array.isArray(res)) {
          zaloList = parseZaloItems(res);
          zaloError = "";
        } else if (res && Array.isArray(res.items)) {
          zaloList = parseZaloItems(res.items);
          zaloError = res.error ? (res.detail || (typeof opts.formatError === "function" ? opts.formatError(res.error) : res.error)) : "";
        } else if (res && res.error) {
          zaloError = res.detail || (typeof opts.formatError === "function" ? opts.formatError(res.error) : res.error);
        }
        if (dlg.isConnected && tab === "gallery") drawBody();
      }).catch(function (e) {
        zaloLoading = false;
        var rawErr = (e && e.message) ? e.message : String(e || "khong_tai_duoc_hinh_nen_zalo");
        zaloError = typeof opts.formatError === "function" ? opts.formatError(rawErr) : rawErr;
        if (dlg.isConnected && tab === "gallery") drawBody();
      });
    }
    function drawBody() {
      var kids = [fileInput];
      if (tab === "gallery") {
        var teleItems = (opts.tele || []).filter(function (it) {
          var f = typeof it === "string" ? it : (it && it.file);
          return PACKRE.test(f || "");
        });
        if (zaloList.length > 0) {
          var headerKids = [el("span", {}, "Hình nền có sẵn (" + zaloList.length + ")")];
          if (typeof opts.onRefreshZalo === "function") {
            headerKids.push(el("button", { type: "button", class: "wp-zalo-refresh", disabled: zaloLoading ? "" : null, onclick: refreshZalo }, zaloLoading ? "Đang tải…" : "Làm mới"));
          }
          kids.push(el("div", { class: "wp-h wp-h-row" }, headerKids));
          if (zaloError) {
            kids.push(el("div", { class: "wp-zalo-err" },
              el("span", {}, zaloError),
              typeof opts.onRefreshZalo === "function" ? el("button", { type: "button", class: "wp-zalo-refresh", disabled: zaloLoading ? "" : null, onclick: refreshZalo }, "Thử lại") : null));
          }
          kids.push(el("div", { class: "wp-presets wp-zalo-grid" },
            tile("cam", "Chọn ảnh của tôi", "", false, function () { fileInput.click(); }, el("b", { "aria-hidden": "true" }, "📷")),
            tile("none", opts.inheritLabel || "Không có", "", !draft, function () { draft = null; pickedNone = true; paint(); drawBody(); }, el("b", { "aria-hidden": "true" }, "∅")),
            zaloList.map(function (z) {
              var zLabel = z.title || ("Chủ đề " + z.id);
              var on = isOn("zalo", z.id);
              return el("button", {
                type: "button",
                class: "wp-pr zalo" + (on ? " on" : ""),
                "data-theme-id": z.id,
                "aria-label": zLabel,
                title: zLabel,
                "aria-pressed": String(on),
                onclick: function () { draft = z; pickedNone = false; paint(); drawBody(); }
              }, el("img", {
                class: "wp-zalo-img",
                src: zaloUrlFn(z.thumb_url || z.background_url),
                alt: "",
                loading: "lazy",
                decoding: "async",
                referrerpolicy: "no-referrer"
              }));
            })));
          kids.push(el("h4", { class: "wp-h" }, "Minh hoạ có sẵn"),
            el("div", { class: "wp-presets" }, art().map(function (a) {
              return tile("art", a.label, global.WallpaperArt.css(a.id), isOn("preset", a.id), function () { draft = { kind: "preset", id: a.id }; pickedNone = false; paint(); drawBody(); });
            })));
        } else {
          if (zaloError) {
            kids.push(el("div", { class: "wp-zalo-err" },
              el("span", {}, zaloError),
              typeof opts.onRefreshZalo === "function" ? el("button", { type: "button", class: "wp-zalo-refresh", disabled: zaloLoading ? "" : null, onclick: refreshZalo }, zaloLoading ? "Đang tải…" : "Thử lại") : null));
          } else if (zaloLoading) {
            kids.push(el("p", { class: "wp-msg" }, "Đang tải bộ hình nền có sẵn…"));
          }
          kids.push(el("div", { class: "wp-presets" },
            tile("cam", "Chọn ảnh của tôi", "", false, function () { fileInput.click(); }, el("b", { "aria-hidden": "true" }, "📷")),
            tile("none", opts.inheritLabel || "Không có", "", !draft, function () { draft = null; pickedNone = true; paint(); drawBody(); }, el("b", { "aria-hidden": "true" }, "∅")),
            art().map(function (a) { return tile("art", a.label, global.WallpaperArt.css(a.id), isOn("preset", a.id), function () { draft = { kind: "preset", id: a.id }; pickedNone = false; paint(); drawBody(); }); })));
        }
        if (teleItems.length) {
          kids.push(el("h4", { class: "wp-h" }, "Telegram"), el("div", { class: "wp-presets" }, teleItems.map(function (it) {
            var f = typeof it === "string" ? it : it.file;
            var name = (typeof it === "object" && it.name) || f.replace(/\.[^.]+$/, "");
            var label = name + " (Telegram)";
            var bgCss = "center/cover no-repeat url(" + JSON.stringify(teleUrlFn(f)) + ")";
            return tile("tele", label, bgCss, isOn("tile", f), function () {
              draft = { kind: "tile", file: f }; pickedNone = false; paint(); drawBody();
            }, el("span", {}, name));
          })));
        }
        kids.push(el("h4", { class: "wp-h" }, "Màu và hoạ tiết"), el("div", { class: "wp-presets" }, PRESETS.map(function (p) {
          return tile("pat", p.label, p.bg, isOn("preset", p.id), function () { draft = { kind: "preset", id: p.id }; pickedNone = false; paint(); drawBody(); });
        })));
      } else if (tab === "emoji") {
        var em = draft && draft.kind === "emoji" ? draft : { kind: "emoji", emoji: EMOJI[0], color: "#e8f0fe" };
        var setEm = function () { draft = normalize(em); pickedNone = false; paint(); drawBody(); };
        kids.push(el("h4", { class: "wp-h" }, "Biểu tượng lát nền"),
          el("div", { class: "wp-presets" }, EMOJI.map(function (x) { return el("button", { type: "button", class: "wp-pr emo" + (draft && draft.kind === "emoji" && draft.emoji === x ? " on" : ""), "aria-label": "Biểu tượng " + x, "aria-pressed": String(!!(draft && draft.kind === "emoji" && draft.emoji === x)), onclick: function () { em.emoji = x; setEm(); } }, el("b", { "aria-hidden": "true" }, x)); })),
          el("h4", { class: "wp-h" }, "Màu nền"),
          el("div", { class: "wp-swatches" }, COLORS.map(function (c) { return el("button", { type: "button", class: "wp-sw" + (em.color === c ? " on" : ""), style: "background:" + c, "aria-label": "Màu nền " + c, onclick: function () { em.color = c; setEm(); } }); })));
        if (!draft || draft.kind !== "emoji") { draft = normalize(em); pickedNone = false; paint(); }
      } else if (tab === "pack") {
        var names = (opts.pack || []).filter(function (f) { return PACKRE.test(f); });
        kids.push(el("p", { class: "wp-msg" }, "Hoạ tiết nhỏ lặp lại đóng gói sẵn trong app Ralo (không phải bộ ảnh đầy khung tải về từ máy chủ mà điện thoại hiện khi đổi chủ đề)."));
        if (!names.length) kids.push(el("p", { class: "wp-msg" }, "Chưa có ảnh nào. Nhập ảnh nền có sẵn từ gói APK vào thư mục tài khoản bằng: python3 scripts/nhap_hinh_nen_apk.py <tệp_apk> <thư mục tài khoản> (ảnh thuộc bản quyền bên thứ ba nên không đi kèm app)."));
        else kids.push(el("div", { class: "wp-presets" }, names.map(function (f) {
          return tile("pack", f.replace(/\.[^.]+$/, ""), "url(" + JSON.stringify(packUrlFn(f)) + ") 0 0 / 60px repeat, #f3f4f6", isOn("tile") && draft.file === f, function () { draft = { kind: "tile", file: f }; pickedNone = false; paint(); drawBody(); });
        })));
      } else if (tab === "color") {
        var input = el("input", { type: "color", "aria-label": "Chọn màu tuỳ ý", value: draft && draft.kind === "color" ? draft.color : "#e8f0fe", oninput: function (e) { pickColor(e.target.value); } });
        kids.push(el("div", { class: "wp-swatches" }, COLORS.map(function (c) { return el("button", { type: "button", class: "wp-sw" + (draft && draft.kind === "color" && draft.color === c ? " on" : ""), style: "background:" + c, "aria-label": "Màu " + c, onclick: function () { pickColor(c); } }); })),
          el("label", { class: "wp-row" }, el("span", {}, "Màu tuỳ ý"), input));
      } else if (tab === "gradient") {
        var g = draft && draft.kind === "gradient" ? draft : { kind: "gradient", from: "#a1c4fd", to: "#c2e9fb", angle: 160 };
        var upd = function () { draft = normalize(g); pickedNone = false; paint(); };
        kids.push(el("label", { class: "wp-row" }, el("span", {}, "Từ màu"), el("input", { type: "color", value: g.from, "aria-label": "Màu đầu", oninput: function (e) { g.from = e.target.value; upd(); } })),
          el("label", { class: "wp-row" }, el("span", {}, "Đến màu"), el("input", { type: "color", value: g.to, "aria-label": "Màu cuối", oninput: function (e) { g.to = e.target.value; upd(); } })),
          el("label", { class: "wp-row" }, el("span", {}, "Góc"), el("input", { type: "range", min: "0", max: "360", step: "5", value: String(g.angle), "aria-label": "Góc chuyển màu", oninput: function (e) { g.angle = Number(e.target.value); upd(); } })));
        if (!draft || draft.kind !== "gradient") { draft = normalize(g); pickedNone = false; paint(); }
      } else {
        var img = draft && draft.kind === "image" ? draft : null;
        var drop = el("div", { class: "wp-drop", tabindex: "0", role: "button", "aria-label": "Chọn hoặc kéo thả ảnh vào đây", onclick: function () { fileInput.click(); },
          onkeydown: function (e) { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); fileInput.click(); } },
          ondragover: function (e) { e.preventDefault(); drop.classList.add("over"); }, ondragleave: function () { drop.classList.remove("over"); },
          ondrop: function (e) { e.preventDefault(); drop.classList.remove("over"); upload(e.dataTransfer && e.dataTransfer.files && e.dataTransfer.files[0]); } },
          "Bấm để chọn ảnh, hoặc kéo thả ảnh vào đây", el("small", {}, "JPEG, PNG hoặc WebP · tự nén nếu lớn hơn 3 MB"));
        kids.push(drop);
        var mine = (opts.mine || []).filter(function (f, i, a) { return FILE.test(f) && a.indexOf(f) === i; });
        if (mine.length) kids.push(el("h4", { class: "wp-h" }, "Ảnh đã dùng"), el("div", { class: "wp-presets" }, mine.map(function (f) {
          return tile("mine", "Ảnh đã dùng", "center/cover no-repeat url(" + JSON.stringify(opts.imageUrl(f)) + ")", isOn("image") && draft.file === f, function () { draft = { kind: "image", file: f, dim: draft && draft.kind === "image" ? draft.dim : 20, blur: 0 }; pickedNone = false; paint(); drawBody(); });
        })));
        if (img) {
          kids.push(el("label", { class: "wp-row" }, el("span", {}, "Làm tối ảnh"), el("input", { type: "range", min: "0", max: "80", step: "5", value: String(img.dim), "aria-label": "Độ tối", oninput: function (e) { draft = Object.assign({}, draft, { dim: Number(e.target.value) }); pickedNone = false; paint(); } })),
            el("label", { class: "wp-row" }, el("span", {}, "Làm mờ ảnh"), el("input", { type: "range", min: "0", max: "20", step: "1", value: String(img.blur), "aria-label": "Độ mờ", oninput: function (e) { draft = Object.assign({}, draft, { blur: Number(e.target.value) }); pickedNone = false; paint(); } })));
        }
      }
      body.replaceChildren.apply(body, kids);
    }
    function upload(f) {
      if (!f || busy) return;
      busy = true; say("Đang xử lý ảnh…");
      shrink(f).then(function (blob) { return opts.upload(blob); }).then(function (r) {
        if (!r || r.error || !r.file) throw new Error(r && r.error ? r.error : "Không tải được ảnh.");
        draft = { kind: "image", file: r.file, dim: draft && draft.kind === "image" ? draft.dim : 20, blur: 0 }; pickedNone = false; tab = "image"; say("Đã tải ảnh lên."); paint(); drawTabs(); drawBody();
      }).catch(function (e) { say(e.message || String(e), true); }).then(function () { busy = false; });
    }
    function close() { if (!dlg.isConnected) return; dlg.remove(); document.removeEventListener("keydown", onKey, true); if (opts.onClose) opts.onClose(); }
    function onKey(e) { if (e.key === "Escape") { e.stopPropagation(); close(); } }
    function commit(entry) {
      if (busy) return;
      busy = true;
      say(opts.both && !bothDisabled && both ? "Đang đồng bộ hình nền lên máy chủ…" : "Đang lưu…");
      Promise.resolve(opts.save(entry, { both: (opts.both && !bothDisabled) ? both : false }))
        .then(function (r) {
          if (r && r.error) {
            var errMsg = r.detail || (typeof opts.formatError === "function" ? opts.formatError(r.error) : r.error);
            throw new Error(errMsg);
          }
          close();
        })
        .catch(function (e) {
          busy = false;
          say("Không lưu được: " + (e && e.message ? e.message : e), true);
        });
    }
    function submitDraft() {
      if (draft) return commit(draft);
      if (pickedNone && hadInitial) return commit(null);
      say("Hãy chọn một hình nền trước.", true);
    }
    var head = el("div", { class: "fwd-t wp-head" },
      el("button", { type: "button", class: "wp-head-btn wp-head-close", id: "wp-head-close", "aria-label": "Đóng", title: "Đóng", onclick: close }, "✕"),
      el("span", { class: "wp-head-title" }, opts.title || "Đổi hình nền"),
      el("button", { type: "button", class: "wp-head-btn wp-head-done", id: "wp-head-done", onclick: submitDraft }, "✓ Xong"));
    var bothRow = opts.both ? el("label", {
      class: "wp-both",
      onclick: (bothDisabled && bothReason) ? function () { say(bothReason, true); } : null
    }, el("input", {
      type: "checkbox",
      id: "wp-both",
      disabled: bothDisabled ? "" : null,
      checked: both ? "" : null,
      onchange: function (e) {
        if (bothDisabled) { e.target.checked = false; if (bothReason) say(bothReason, true); return; }
        both = e.target.checked;
      }
    }), el("span", {}, opts.both.label || "Đổi hình nền cho cả hai bên")) : null;
    var bothNote = (opts.both && bothDisabled && bothReason) ? el("p", { class: "wp-both-note", id: "wp-both-note" }, bothReason) : null;
    var dlg = el("div", { class: "fwd-dlg", id: "wp-dlg", role: "dialog", "aria-modal": "true", "aria-label": opts.title || "Hình nền" },
      el("div", { class: "fwd-box wp-box" }, head, preview, tablist, body,
        // 16/12 chủ máy: chân hộp (đổi cả hai bên + thông báo + nút) dính cố định ở đáy, không trôi theo lưới.
        el("div", { class: "wp-foot" }, bothRow, bothNote, msg,
        el("div", { class: "wp-actions" },
          el("button", { type: "button", class: "btn", id: "wp-clear", onclick: function () { commit(null); } }, opts.inheritLabel || "Bỏ hình nền"),
          el("button", { type: "button", class: "btn", id: "wp-cancel", onclick: close }, "Huỷ"),
          el("button", { type: "button", class: "btn primary", id: "wp-save", onclick: submitDraft }, "Lưu")))))
    dlg.__close = close;
    document.body.append(dlg); document.addEventListener("keydown", onKey, true);
    drawTabs(); drawBody(); paint();
    var first = dlg.querySelector(".wp-tab.on"); if (first) first.focus();
    return {
      close: close,
      draft: function () { return draft; },
      setZaloThemes: function (items, err) {
        zaloList = parseZaloItems(items);
        zaloError = err || "";
        zaloLoading = false;
        if (dlg.isConnected && tab === "gallery") drawBody();
      }
    };
  }

  global.Wallpaper = { setPackUrl: function (fn) { if (typeof fn === "function") packUrlFn = fn; }, setTeleUrl: function (fn) { if (typeof fn === "function") teleUrlFn = fn; }, setZaloUrl: function (fn) { if (typeof fn === "function") zaloUrlFn = fn; }, EMOJI: EMOJI, emojiOk: emojiOk, presetIds: presetIds, PRESETS: PRESETS, COLORS: COLORS, normalize: normalize, resolve: resolve, style: style, mount: mount, show: show, shrink: shrink, renderEntryToBlob: renderEntryToBlob, openPicker: openPicker };
})(typeof window !== "undefined" ? window : globalThis);
