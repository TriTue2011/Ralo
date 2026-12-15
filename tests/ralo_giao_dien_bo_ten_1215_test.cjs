"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

function scanJsStringLiterals(src) {
  const out = [];
  const n = src.length;
  let i = 0;
  let line = 1;

  function scanBlock(stopAtBrace) {
    let prevTokenType = "start";
    let braceDepth = 0;
    while (i < n) {
      const ch = src[i];
      if (ch === "\n") {
        line += 1;
        i += 1;
        continue;
      }
      if (ch === " " || ch === "\t" || ch === "\r") {
        i += 1;
        continue;
      }
      if (ch === "/" && src[i + 1] === "/") {
        i += 2;
        while (i < n && src[i] !== "\n") i += 1;
        continue;
      }
      if (ch === "/" && src[i + 1] === "*") {
        i += 2;
        while (i < n && !(src[i] === "*" && src[i + 1] === "/")) {
          if (src[i] === "\n") line += 1;
          i += 1;
        }
        i += 2;
        continue;
      }
      if (ch === "/" && (prevTokenType === "start" || prevTokenType === "punct")) {
        i += 1;
        let inClass = false;
        while (i < n) {
          const c = src[i];
          if (c === "\\") {
            i += 2;
            continue;
          }
          if (c === "[") inClass = true;
          else if (c === "]") inClass = false;
          else if (c === "/" && !inClass) {
            i += 1;
            break;
          } else if (c === "\n") {
            break;
          }
          i += 1;
        }
        while (i < n && /[a-z]/i.test(src[i])) i += 1;
        prevTokenType = "expr";
        continue;
      }
      if (ch === '"' || ch === "'") {
        const quote = ch;
        const startLine = line;
        let val = "";
        i += 1;
        while (i < n && src[i] !== quote) {
          if (src[i] === "\\") {
            const nxt = src[i + 1] || "";
            if (nxt === "\n") line += 1;
            val += src[i] + nxt;
            i += 2;
            continue;
          }
          if (src[i] === "\n") break;
          val += src[i];
          i += 1;
        }
        if (src[i] === quote) i += 1;
        out.push({ line: startLine, val });
        prevTokenType = "expr";
        continue;
      }
      if (ch === "`") {
        const startLine = line;
        let val = "";
        i += 1;
        while (i < n) {
          const c = src[i];
          if (c === "\\") {
            const nxt = src[i + 1] || "";
            if (nxt === "\n") line += 1;
            val += c + nxt;
            i += 2;
            continue;
          }
          if (c === "\n") line += 1;
          if (c === "$" && src[i + 1] === "{") {
            if (val) {
              out.push({ line: startLine, val });
              val = "";
            }
            i += 2;
            scanBlock(true);
            continue;
          }
          if (c === "`") {
            i += 1;
            break;
          }
          val += c;
          i += 1;
        }
        if (val) out.push({ line: startLine, val });
        prevTokenType = "expr";
        continue;
      }
      if (stopAtBrace) {
        if (ch === "{") {
          braceDepth += 1;
          i += 1;
          prevTokenType = "punct";
          continue;
        }
        if (ch === "}") {
          if (braceDepth === 0) {
            i += 1;
            return;
          }
          braceDepth -= 1;
          i += 1;
          prevTokenType = "expr";
          continue;
        }
      }
      if (/[A-Za-z0-9_$]/.test(ch)) {
        let ident = "";
        while (i < n && /[A-Za-z0-9_$]/.test(src[i])) {
          ident += src[i];
          i += 1;
        }
        prevTokenType = (
          ident === "return" || ident === "case" || ident === "typeof" ||
          ident === "void" || ident === "delete" || ident === "throw" ||
          ident === "in" || ident === "of" || ident === "instanceof" ||
          ident === "new" || ident === "else" || ident === "await" ||
          ident === "yield"
        ) ? "punct" : "expr";
        continue;
      }
      if (
        ch === ")" || ch === "]" ||
        (ch === "+" && src[i + 1] === "+") ||
        (ch === "-" && src[i + 1] === "-")
      ) {
        if ((ch === "+" || ch === "-") && src[i + 1] === ch) i += 2;
        else i += 1;
        prevTokenType = "expr";
        continue;
      }
      prevTokenType = "punct";
      i += 1;
    }
  }

  scanBlock(false);
  return out;
}

function extractHtmlVisibleAndAttrs(html) {
  const withoutComments = html.replace(/<!--[\s\S]*?-->/g, " ");
  const withoutScriptsAndStyles = withoutComments
    .replace(/<script\b[^>]*>[\s\S]*?<\/script>/gi, " ")
    .replace(/<style\b[^>]*>[\s\S]*?<\/style>/gi, " ");

  const attrs = [];
  const attrRe = /\b(title|aria-label|placeholder|alt)\s*=\s*(?:"([^"]*)"|'([^']*)')/gi;
  let m;
  while ((m = attrRe.exec(withoutScriptsAndStyles)) !== null) {
    attrs.push({ name: m[1].toLowerCase(), value: m[2] != null ? m[2] : (m[3] || "") });
  }

  const textChunks = withoutScriptsAndStyles
    .replace(/<[^>]+>/g, "\n")
    .split(/\n+/)
    .map((s) => s.trim())
    .filter(Boolean);

  return { textChunks, attrs };
}

test("1. errors.js: RaloErrors.messages không chứa tên thương hiệu cũ nhưng giữ nguyên mã lỗi kỹ thuật", () => {
  const errorsSrc = read("static/zalo/errors.js");
  const ctx = { window: {} };
  vm.createContext(ctx);
  vm.runInContext(errorsSrc, ctx);

  const msgs = ctx.window.RaloErrors && ctx.window.RaloErrors.messages;
  assert.ok(msgs && typeof msgs === "object", "RaloErrors.messages phải tồn tại");

  const brandRe = /zalo|vng|zcloud|zbusiness|zenterprise/i;
  const bad = [];
  for (const [key, val] of Object.entries(msgs)) {
    if (brandRe.test(String(val))) bad.push({ key, val });
  }
  assert.deepEqual(bad, [], `RaloErrors.messages còn chuỗi thương hiệu cũ: ${JSON.stringify(bad)}`);

  for (const requiredKey of [
    "khong_tai_duoc_hinh_nen_zalo",
    "khong_tai_duoc_anh_len_zalo",
    "khong_tai_duoc_chu_de_zalo",
    "session_rejected",
    "upstream_timeout",
    "server_rejected",
  ]) {
    assert.ok(
      Object.prototype.hasOwnProperty.call(msgs, requiredKey),
      `Phải giữ nguyên khoá mã lỗi kỹ thuật: ${requiredKey}`
    );
  }
});

test("2. HTML pages: văn bản hiển thị và title/aria-label/placeholder/alt sạch thương hiệu, giữ DOM id/class/data-*", () => {
  const brandRe = /zalo|vng/i;
  const htmlFiles = [
    "static/zalo/index.html",
    "static/app.html",
    "static/login.html",
  ];

  for (const rel of htmlFiles) {
    const html = read(rel);
    const { textChunks, attrs } = extractHtmlVisibleAndAttrs(html);

    const badText = textChunks.filter((t) => brandRe.test(t));
    assert.deepEqual(badText, [], `${rel} còn văn bản hiển thị chứa thương hiệu cũ: ${JSON.stringify(badText)}`);

    const badAttrs = attrs.filter((a) => brandRe.test(a.value));
    assert.deepEqual(badAttrs, [], `${rel} còn thuộc tính hiển thị chứa thương hiệu cũ: ${JSON.stringify(badAttrs)}`);
  }

  const indexHtml = read("static/zalo/index.html");
  assert.ok(indexHtml.includes('id="btn-ttl"'), "index.html phải giữ id=\"btn-ttl\"");
  assert.ok(indexHtml.includes("ttl-group-zalo"), "index.html phải giữ class ttl-group-zalo");
  assert.ok(indexHtml.includes("data-zalo-conv-days"), "index.html phải giữ data-zalo-conv-days");
});

test("3. JS display strings: các tệp JS UI không còn chuỗi hiển thị chứa thương hiệu cũ", () => {
  const jsFiles = [
    "static/zalo/app.js",
    "static/zalo/call.js",
    "static/zalo/wallpaper.js",
    "static/zalo/timeline.js",
    "static/app.js",
  ];
  const brandRe = /zalo|vng|zcloud|zbusiness|zenterprise|zalopay|zalobot|zdk/i;

  // Cho phép chuỗi kỹ thuật (mã lỗi, khoá localStorage, class/id DOM, đường dẫn API/URL, key JSON) với lý do rõ ràng:
  const ALLOWED_EXACT = new Set([
    // Khoá/giá trị phân loại & nguồn nội bộ
    "zalo",
    "zalo_ttl",
    "zalo_expired",
    "zalo_404_bo",
    "zcloud",
    "zalobot",
    "zalo_emoji",
    "zaloName",
    "zalo_name",
    "ZaloSse",
    // Tên miền CDN/Web được giữ theo LUAT-BO-TEN
    "zalo.me",
    "zaloapp.com",
    "zalocdn.com",
    // Mã lỗi kỹ thuật
    "khong_tai_duoc_hinh_nen_zalo",
    "khong_tai_duoc_anh_len_zalo",
    "khong_tai_duoc_chu_de_zalo",
    // Tên cửa sổ & class/id DOM giữ tương thích CSS/test
    "zalo-call",
    "zalo-call-",
    "ttl-group ttl-group-zalo",
    "ttl-zalo-days",
    "data-zalo-conv-days",
    "msg-ttl is-expired-zalo",
    " is-zalo",
    "wp-presets wp-zalo-grid",
    "wp-pr zalo",
    "wp-zalo-refresh",
    "wp-zalo-err",
    "wp-zalo-img",
    "zalo-ttl-modal-keep",
    "zalo-ttl-modal-delete",
    "zalo-ttl-policy-keep",
    "zalo-ttl-policy-delete",
    "zalo-ttl-policy-section",
    "zalo-ttl-policy-badge",
    "zalo-ttl-policy-note",
    "zalo-ttl-modal-note",
    "zalo-ttl-confirm-cancel",
    "zalo-ttl-confirm-ok",
    "zalo-ttl-confirm-summary",
    "zalo-ttl-modal-close",
    "zalo-ttl-dlg",
    "zalo-ttl-delete-confirm-dlg",
    "zalo-ttl-policy-dlg",
    "info-zalo-ttl",
    "info-zalo-ttl-err",
    "info-zalo-ttl-policy",
    // Khoá localStorage giữ tương thích cấu hình người dùng cũ
    "zalo-theme",
    "zalo-look",
    "zalo-cols",
    "zalo-show-expired",
    "zalo-calldev",
    "zalo-calldev-in",
    "zalo-vup-cam",
    "zalo-callwin",
    "zalo-callwin-cmd",
    "zalo-callwin-closed",
    "zalo-quiet-hours",
    "zalo-notify",
    "zalo-autostart",
    "zalo-sound",
    "zalo-dev-mic",
    "zalo-dev-cam",
    "zalo-dev-spk",
    "zalo-dev-mic-label",
    "zalo-dev-cam-label",
    "zalo-dev-spk-label",
  ]);
  const ALLOWED_PATTERNS = [
    /^https?:\/\/\S+$/i,                                  // URL kỹ thuật không phải văn bản UI
    /^\/(?:api|ui|zalocloud)\/\S*$/i,                     // Đường dẫn API/tài nguyên giữ nguyên
    /^user_end;\s*zalo_/i,                                // Tiền tố detail kỹ thuật từ backend
    /^(?:[.#\[]|\s*[.#\[])[\w\-.*#\[\]="'\s,:>~+]+$/,     // Selector CSS nội bộ
    /^\[data-zalo-[a-z0-9-]+\]$/i,                        // Selector data-attribute DOM
  ];

  const bad = [];
  for (const rel of jsFiles) {
    const src = read(rel);
    for (const item of scanJsStringLiterals(src)) {
      if (!brandRe.test(item.val)) continue;
      if (ALLOWED_EXACT.has(item.val)) continue;
      if (ALLOWED_PATTERNS.some((re) => re.test(item.val))) continue;
      bad.push({ file: rel, line: item.line, val: item.val });
    }
  }
  assert.deepEqual(bad, [], `Còn chuỗi hiển thị JS chứa thương hiệu cũ: ${JSON.stringify(bad, null, 2)}`);
});

test("4. svc_catalog.json & svc_kiem_chung.json: nhãn & lý do sạch thương hiệu, giữ nguyên mã kỹ thuật", () => {
  const catalog = JSON.parse(read("src/rest/svc_catalog.json"));
  const kiemChung = JSON.parse(read("src/rest/svc_kiem_chung.json"));
  const brandRe = /zalo|vng|zcloud|zbusiness|zenterprise/i;

  const catalogHits = [];
  let hasZcloudGroup = false;
  for (const [action, entry] of Object.entries(catalog)) {
    if (!entry || typeof entry !== "object") continue;
    if (entry.group === "zcloud") hasZcloudGroup = true;
    if (typeof entry.label === "string" && brandRe.test(entry.label)) {
      catalogHits.push({ action, field: "label", value: entry.label });
    }
    for (const f of entry.fields || []) {
      if (f && typeof f.label === "string" && brandRe.test(f.label)) {
        catalogHits.push({ action, field: `fields.${f.key || ""}.label`, value: f.label });
      }
    }
    const zcaArgs = (entry.zca && Array.isArray(entry.zca.args)) ? entry.zca.args : (Array.isArray(entry.args) ? entry.args : []);
    for (const a of zcaArgs) {
      if (a && typeof a.description === "string" && brandRe.test(a.description)) {
        catalogHits.push({ action, field: `args.${a.name || ""}.description`, value: a.description });
      }
    }
  }
  assert.deepEqual(catalogHits, [], `svc_catalog.json còn nhãn/mô tả chứa thương hiệu cũ: ${JSON.stringify(catalogHits.slice(0, 10), null, 2)}`);
  assert.equal(hasZcloudGroup, true, 'svc_catalog.json phải giữ nguyên group: "zcloud"');

  const kcHits = [];
  let hasZalo404 = false;
  for (const [action, entry] of Object.entries(kiemChung)) {
    if (entry === "zalo_404_bo") hasZalo404 = true;
    if (entry && typeof entry === "object") {
      if (entry.status === "zalo_404_bo") hasZalo404 = true;
      if (typeof entry.ly_do === "string" && brandRe.test(entry.ly_do)) {
        kcHits.push({ action, ly_do: entry.ly_do });
      }
    }
  }
  assert.deepEqual(kcHits, [], `svc_kiem_chung.json còn ly_do chứa thương hiệu cũ: ${JSON.stringify(kcHits)}`);
  assert.equal(hasZalo404, true, "svc_kiem_chung.json phải giữ nguyên mã trạng thái zalo_404_bo");
});

test("5. 348px / 18.8px layout & chip contract trong app.js và app.css", () => {
  const appJs = read("static/zalo/app.js");
  const appCss = read("static/zalo/app.css");

  assert.match(appJs, /isRalo\s*\?\s*"Ralo"\s*:\s*"Máy chủ"/, 'app.js phải dùng nhãn "Ralo" vs "Máy chủ" cho chip TTL');
  assert.match(appJs, /"Đã tự huỷ \(máy chủ\)"/, 'app.js phải dùng nhãn "Đã tự huỷ (máy chủ)"');

  assert.match(
    appCss,
    /\.msg-ttl\s*\{[^}]*max-width:\s*100%[^}]*box-sizing:\s*border-box/,
    "app.css phải giữ .msg-ttl { ... max-width: 100%; box-sizing: border-box ... }"
  );
  assert.match(
    appCss,
    /\.msg-ttl-t\s*\{[^}]*min-width:\s*0[^}]*overflow-wrap:\s*break-word/,
    "app.css phải giữ .msg-ttl-t { min-width: 0; overflow-wrap: break-word }"
  );

  const cssIdx = appCss.indexOf(".msg-ttl {");
  assert.ok(cssIdx >= 0, "app.css phải có quy tắc .msg-ttl {");
  const cssTail = appCss.slice(cssIdx);
  assert.equal(cssTail.includes(":has("), false, "phần đuôi app.css không được dùng :has() (Safari 15)");
  assert.equal(cssTail.includes("color-mix("), false, "phần đuôi app.css không được dùng color-mix() (Safari 15)");
});
