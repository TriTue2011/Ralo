"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { execFileSync } = require("node:child_process");

const ROOT = path.resolve(__dirname, "..");
const ZALO_DIR = path.join(ROOT, "static", "zalo");
const LOOK_PATH = path.join(ZALO_DIR, "look.js");
const CALL_HTML_PATH = path.join(ZALO_DIR, "call.html");

const lookSrc = fs.readFileSync(LOOK_PATH, "utf8");
const callHtmlSrc = fs.readFileSync(CALL_HTML_PATH, "utf8");

function listZaloCssFiles() {
  return fs
    .readdirSync(ZALO_DIR)
    .filter((f) => f.endsWith(".css"))
    .sort()
    .map((f) => ({
      name: f,
      path: path.join(ZALO_DIR, f),
      src: fs.readFileSync(path.join(ZALO_DIR, f), "utf8"),
    }));
}

/**
 * Thay thế comment /* ... *\/ bằng khoảng trắng nhưng giữ nguyên ký tự xuống dòng '\n'
 * để giữ chính xác số dòng khi báo lỗi, đồng thời bỏ qua nội dung bên trong chuỗi '...' / "...".
 */
function stripCssComments(src) {
  let out = "";
  let i = 0;
  let quote = null;
  while (i < src.length) {
    const ch = src[i];
    if (quote) {
      out += ch;
      if (ch === "\\" && i + 1 < src.length) {
        out += src[i + 1];
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i++;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      out += ch;
      i++;
      continue;
    }
    if (ch === "/" && src[i + 1] === "*") {
      out += "  ";
      i += 2;
      while (i < src.length && !(src[i] === "*" && src[i + 1] === "/")) {
        out += src[i] === "\n" ? "\n" : " ";
        i++;
      }
      if (i < src.length) {
        out += "  ";
        i += 2;
      }
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

function normWs(s) {
  return s.replace(/\s+/g, " ").trim();
}

function isColorMixSupportsPrelude(normPrelude) {
  return /^@supports\s*\(\s*color\s*:\s*color-mix\s*\(\s*in\s+srgb\s*,\s*red\s+50%\s*,\s*blue\s*\)\s*\)$/i.test(
    normPrelude
  );
}

/**
 * Phân tích danh sách khai báo bên trong một block rule (tôn trọng ngoặc tròn và chuỗi).
 */
function parseDeclarations(bodyText, baseLine) {
  const decls = [];
  let start = 0;
  let parenDepth = 0;
  let quote = null;
  let line = baseLine;
  let declStartLine = baseLine;

  const pushDecl = (raw, startLine) => {
    const trimmed = raw.trim();
    if (!trimmed) return;
    let dQuote = null;
    let dParen = 0;
    let colonIdx = -1;
    for (let j = 0; j < trimmed.length; j++) {
      const c = trimmed[j];
      if (dQuote) {
        if (c === "\\" && j + 1 < trimmed.length) {
          j++;
          continue;
        }
        if (c === dQuote) dQuote = null;
        continue;
      }
      if (c === "'" || c === '"') {
        dQuote = c;
        continue;
      }
      if (c === "(") dParen++;
      else if (c === ")" && dParen > 0) dParen--;
      else if (c === ":" && dParen === 0) {
        colonIdx = j;
        break;
      }
    }
    if (colonIdx === -1) return;
    const prop = trimmed.slice(0, colonIdx).trim();
    const value = normWs(trimmed.slice(colonIdx + 1));
    decls.push({ prop, value, raw, line: startLine });
  };

  for (let i = 0; i < bodyText.length; i++) {
    const ch = bodyText[i];
    if (ch === "\n") line++;
    if (quote) {
      if (ch === "\\" && i + 1 < bodyText.length) {
        if (bodyText[i + 1] === "\n") line++;
        i++;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "(") parenDepth++;
    else if (ch === ")" && parenDepth > 0) parenDepth--;
    else if (ch === ";" && parenDepth === 0) {
      pushDecl(bodyText.slice(start, i), declStartLine);
      start = i + 1;
      declStartLine = line;
    }
  }
  pushDecl(bodyText.slice(start), declStartLine);
  return decls;
}

/**
 * Bộ phân tích CSS nhận biết comment, stack khối {} và @supports (color: color-mix(...)).
 */
function parseCss(src) {
  const clean = stripCssComments(src);
  const rules = [];
  const supportsColorMixBlocks = [];
  const stack = [];

  let bufStart = 0;
  let line = 1;
  let bufStartLine = 1;
  let quote = null;
  let parenDepth = 0;

  for (let i = 0; i < clean.length; i++) {
    const ch = clean[i];
    if (ch === "\n") line++;
    if (quote) {
      if (ch === "\\" && i + 1 < clean.length) {
        if (clean[i + 1] === "\n") line++;
        i++;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "(") {
      parenDepth++;
      continue;
    }
    if (ch === ")" && parenDepth > 0) {
      parenDepth--;
      continue;
    }

    if (ch === ";" && parenDepth === 0) {
      const top = stack[stack.length - 1];
      if (!top || top.kind === "at-group") {
        // Kết thúc statement ngoài rule (ví dụ @import / @charset)
        bufStart = i + 1;
        bufStartLine = line;
      }
      continue;
    }

    if (ch === "{" && parenDepth === 0) {
      const prelude = normWs(clean.slice(bufStart, i));
      const isAtRule = prelude.startsWith("@");
      const isDirectDeclAtRule = /^@(font-face|page|property)\b/i.test(prelude);
      const isAtGroup = isAtRule && !isDirectDeclAtRule;
      const parentSupports = stack.some((b) => b.inSupportsColorMix);
      const selfSupportsColorMix = isColorMixSupportsPrelude(prelude);

      stack.push({
        kind: isAtGroup ? "at-group" : "rule",
        prelude,
        startOffset: bufStart,
        bodyStartOffset: i + 1,
        startLine: bufStartLine,
        bodyStartLine: line,
        selfSupportsColorMix,
        inSupportsColorMix: parentSupports || selfSupportsColorMix,
        atContext: stack.filter((b) => b.kind === "at-group").map((b) => b.prelude),
      });

      bufStart = i + 1;
      bufStartLine = line;
      continue;
    }

    if (ch === "}" && parenDepth === 0) {
      const block = stack.pop();
      assert.ok(block, `Dư dấu '}' tại dòng ${line}`);
      if (block.kind === "rule") {
        const bodyText = clean.slice(block.bodyStartOffset, i);
        const declarations = parseDeclarations(bodyText, block.bodyStartLine);
        rules.push({
          selector: block.prelude,
          atContext: block.atContext,
          inSupportsColorMix: block.inSupportsColorMix,
          startLine: block.startLine,
          endLine: line,
          declarations,
        });
      } else if (block.selfSupportsColorMix) {
        supportsColorMixBlocks.push({
          prelude: block.prelude,
          startOffset: block.startOffset,
          endOffset: i + 1,
          startLine: block.startLine,
          endLine: line,
        });
      }
      bufStart = i + 1;
      bufStartLine = line;
    }
  }

  assert.equal(stack.length, 0, `Thiếu dấu '}' đóng khối (còn ${stack.length} khối mở)`);
  return { clean, rules, supportsColorMixBlocks };
}

function stripSupportsColorMixBlocks(src) {
  const { supportsColorMixBlocks } = parseCss(src);
  // Chỉ cắt các khối ngoài cùng để tránh chồng lấn
  const topBlocks = supportsColorMixBlocks
    .filter(
      (b, idx, arr) =>
        !arr.some((other, j) => j !== idx && other.startOffset <= b.startOffset && b.endOffset <= other.endOffset)
    )
    .sort((a, b) => a.startOffset - b.startOffset);

  let result = "";
  let cursor = 0;
  for (const b of topBlocks) {
    result += src.slice(cursor, b.startOffset);
    cursor = b.endOffset;
  }
  result += src.slice(cursor);
  return result;
}

/**
 * Quét mọi khai báo color-mix( nằm ngoài @supports (color: color-mix(in srgb, red 50%, blue)).
 */
function findColorMixOutsideSupports(src, fileLabel = "<css>") {
  const parsed = parseCss(src);
  const violations = [];
  const lineSet = new Set();
  const rawLines = parsed.clean.split(/\r?\n/);

  for (const rule of parsed.rules) {
    if (rule.inSupportsColorMix) continue;
    for (const decl of rule.declarations) {
      if (/color-mix\s*\(/i.test(decl.value)) {
        violations.push({
          file: fileLabel,
          selector: rule.selector,
          prop: decl.prop,
          value: decl.value,
          line: decl.line,
        });
        for (let ln = decl.line; ln <= rule.endLine; ln++) {
          if (/color-mix\s*\(/i.test(rawLines[ln - 1] || "")) lineSet.add(ln);
        }
      }
    }
  }
  return { parsed, violations, lineCount: lineSet.size };
}

function splitSelectorList(selectorText) {
  const parts = [];
  let start = 0;
  let parenDepth = 0;
  let bracketDepth = 0;
  let quote = null;
  for (let i = 0; i < selectorText.length; i++) {
    const ch = selectorText[i];
    if (quote) {
      if (ch === "\\" && i + 1 < selectorText.length) {
        i++;
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === "(") parenDepth++;
    else if (ch === ")" && parenDepth > 0) parenDepth--;
    else if (ch === "[") bracketDepth++;
    else if (ch === "]" && bracketDepth > 0) bracketDepth--;
    else if (ch === "," && parenDepth === 0 && bracketDepth === 0) {
      parts.push(normWs(selectorText.slice(start, i)));
      start = i + 1;
    }
  }
  parts.push(normWs(selectorText.slice(start)));
  return parts.filter(Boolean);
}

const SHORTHAND_FALLBACKS = {
  "border-color": ["border"],
  "border-top-color": ["border-top", "border-color", "border"],
  "border-right-color": ["border-right", "border-color", "border"],
  "border-bottom-color": ["border-bottom", "border-color", "border"],
  "border-left-color": ["border-left", "border-color", "border"],
  "background-image": ["background"],
  "background-color": ["background"],
};

function declProvidesFallback(baseProp, targetProp) {
  if (baseProp === targetProp) return true;
  const accepted = SHORTHAND_FALLBACKS[targetProp];
  return Array.isArray(accepted) && accepted.includes(baseProp);
}

function lum(hex) {
  const [r, g, b] = [1, 3, 5]
    .map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrastRatio(a, b) {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

function createSafari15LookVm(initialDark = false) {
  let darkMatches = initialDark;
  const store = Object.create(null);
  const props = new Map();
  const listeners = [];

  const rootEl = {
    dataset: {},
    style: {
      setProperty(k, v) {
        props.set(k, String(v));
      },
      removeProperty(k) {
        props.delete(k);
      },
      getPropertyValue(k) {
        return props.get(k) || "";
      },
    },
  };

  const mql = {
    media: "(prefers-color-scheme: dark)",
    get matches() {
      return darkMatches;
    },
    addEventListener(type, fn) {
      if (type === "change" && typeof fn === "function") listeners.push(fn);
    },
    removeEventListener(type, fn) {
      const idx = listeners.indexOf(fn);
      if (idx >= 0) listeners.splice(idx, 1);
    },
    addListener(fn) {
      if (typeof fn === "function") listeners.push(fn);
    },
    removeListener(fn) {
      const idx = listeners.indexOf(fn);
      if (idx >= 0) listeners.splice(idx, 1);
    },
  };

  const ctx = {
    window: null,
    innerWidth: 1280,
    document: {
      readyState: "complete",
      documentElement: rootEl,
      body: { classList: { contains: () => false } },
      querySelector: () => null,
      getElementById: () => null,
      addEventListener() {},
    },
    localStorage: {
      getItem(k) {
        return Object.prototype.hasOwnProperty.call(store, k) ? store[k] : null;
      },
      setItem(k, v) {
        store[k] = String(v);
      },
    },
    matchMedia(query) {
      if (String(query).includes("prefers-color-scheme: dark")) return mql;
      return { matches: false, addEventListener() {}, addListener() {} };
    },
    addEventListener() {},
    setTimeout,
    clearTimeout,
    Promise,
    JSON,
    Object,
    Number,
    Math,
  };
  ctx.window = ctx;
  ctx.globalThis = ctx;
  vm.createContext(ctx);
  vm.runInContext(lookSrc, ctx, { filename: LOOK_PATH });

  return {
    Look: ctx.Look,
    rootEl,
    props,
    setDarkScheme(nextDark) {
      darkMatches = Boolean(nextDark);
      const ev = { matches: darkMatches, media: mql.media };
      for (const fn of listeners.slice()) fn(ev);
    },
    getListenerCount() {
      return listeners.length;
    },
  };
}

// =============================================================================
// 1. Bộ phân tích CSS nhận biết {} / comment / @supports
// =============================================================================
test("CSS parser: 0 khai báo color-mix( ngoài @supports (color: color-mix(in srgb, red 50%, blue)) trên toàn bộ static/zalo/*.css", () => {
  const files = listZaloCssFiles();
  assert.ok(files.some((f) => f.name === "app.css"), "Phải có static/zalo/app.css");
  assert.ok(files.some((f) => f.name === "call.css"), "Phải có static/zalo/call.css");

  for (const file of files) {
    const res = findColorMixOutsideSupports(file.src, file.name);
    assert.deepEqual(
      res.violations,
      [],
      `${file.name} có color-mix( ngoài @supports (color: color-mix(...)): ${JSON.stringify(res.violations)}`
    );

    // Kiểm tra thêm: trong toàn tệp bỏ comment, sau khi tước khối @supports (color: color-mix(...)) thì không còn color-mix( nào
    const stripped = stripSupportsColorMixBlocks(file.src);
    const strippedClean = stripCssComments(stripped);
    assert.equal(
      /color-mix\s*\(/i.test(strippedClean),
      false,
      `${file.name} vẫn còn color-mix( sau khi tước @supports (color: color-mix(...))`
    );
  }
});

test("CSS parser: mọi khai báo trong @supports (color: color-mix(...)) đều có khai báo dự phòng cùng thuộc tính ở rule nền trước nó", () => {
  const files = listZaloCssFiles();

  for (const file of files) {
    const parsed = parseCss(file.src);
    const supportsRules = parsed.rules.filter((r) => r.inSupportsColorMix);
    assert.ok(
      file.name !== "app.css" || supportsRules.length > 0,
      "app.css phải có các rule nâng cấp trong @supports (color: color-mix(...))"
    );

    for (let idx = 0; idx < parsed.rules.length; idx++) {
      const rule = parsed.rules[idx];
      if (!rule.inSupportsColorMix) continue;

      const targetSelectors = splitSelectorList(rule.selector);
      const nonSupportsAtContext = rule.atContext.filter((at) => !isColorMixSupportsPrelude(at));
      const precedingBaseRules = parsed.rules
        .slice(0, idx)
        .filter((prev) => {
          if (prev.inSupportsColorMix) return false;
          if (prev.atContext.length !== nonSupportsAtContext.length) return false;
          if (!prev.atContext.every((at, k) => at === nonSupportsAtContext[k])) return false;
          const prevSelectors = splitSelectorList(prev.selector);
          return targetSelectors.every((sel) => prevSelectors.includes(sel));
        });

      assert.ok(
        precedingBaseRules.length > 0,
        `${file.name}:${rule.startLine} rule "${rule.selector}" trong @supports không có rule nền trước nó`
      );

      for (const decl of rule.declarations) {
        const hasFallback = precedingBaseRules.some((baseRule) =>
          baseRule.declarations.some(
            (bDecl) => declProvidesFallback(bDecl.prop, decl.prop) && !/color-mix\s*\(/i.test(bDecl.value)
          )
        );
        assert.ok(
          hasFallback,
          `${file.name}:${decl.line} khai báo "${decl.prop}: ${decl.value}" trong "${rule.selector}" (@supports) thiếu khai báo dự phòng ở rule nền trước nó`
        );
      }
    }
  }
});

test("CSS parser (kiểm chứng ĐỎ trên mã cũ): bắt được >= 87 dòng vi phạm color-mix( ngoài @supports ở commit e720591", () => {
  const oldAppCss = execFileSync("git", ["-C", ROOT, "show", "e720591:static/zalo/app.css"], {
    encoding: "utf8",
  });
  const res = findColorMixOutsideSupports(oldAppCss, "e720591:static/zalo/app.css");
  assert.ok(
    res.lineCount >= 87,
    `Kỳ vọng bắt được >= 87 dòng vi phạm color-mix( trên mã cũ e720591, nhưng chỉ bắt được ${res.lineCount} dòng (${res.violations.length} khai báo)`
  );
  assert.ok(res.violations.length > 0, "Phải có các khai báo vi phạm trên mã cũ");
});

// =============================================================================
// 2. Mô phỏng Safari 15 (tước toàn bộ @supports color-mix) + look.js trong VM
// =============================================================================
test("look.js: không chứa color-mix( và hoạt động đúng trên Safari 15 giả lập cho cả 12 chủ đề x 8 màu nhấn", () => {
  assert.equal(/color-mix\s*\(/i.test(lookSrc), false, "look.js không được chứa color-mix(");

  const colorVars = [
    "--accent",
    "--accent-fg",
    "--accent-soft",
    "--rail-bg",
    "--rail-pill-bg",
    "--rail-pill-ink",
    "--hdr-a",
    "--hdr-b",
    "--bubble-out",
    "--me-ring-a",
    "--me-ring-b",
    "--mention-out-fg",
    "--mention-tag-fg",
    "--callcard-tg-on",
  ];
  const themeCases = [
    { theme: "auto", dark: false, label: "auto (sáng)" },
    { theme: "auto", dark: true, label: "auto (tối)" },
    { theme: "light", dark: false, label: "light" },
    { theme: "dark", dark: true, label: "dark" },
    { theme: "midnight", dark: true, label: "midnight" },
    { theme: "contrast", dark: false, label: "contrast" },
    { theme: "sepia", dark: false, label: "sepia" },
    { theme: "forest", dark: true, label: "forest" },
    { theme: "amoled", dark: true, label: "amoled" },
    { theme: "rose", dark: false, label: "rose" },
    { theme: "ocean", dark: false, label: "ocean" },
    { theme: "workspace", dark: true, label: "workspace" },
  ];

  const vmEnv = createSafari15LookVm(false);
  const accents = Array.from(vmEnv.Look.OPTS.accent, (a) => a[0]);
  assert.deepEqual(accents, ["ralo", "blue", "green", "purple", "orange", "pink", "teal", "indigo"]);
  assert.equal(themeCases.length, 12);

  for (const tc of themeCases) {
    vmEnv.setDarkScheme(tc.dark);
    for (const accent of accents) {
      vmEnv.props.clear();
      vmEnv.Look.apply({
        theme: tc.theme,
        accent,
        font: "zalo",
        fscope: "chat",
        fsize: "auto",
        size: 0,
        bubble: "classic",
        lh: "normal",
        bg: "plain",
      });

      for (const [k, v] of vmEnv.props.entries()) {
        assert.equal(
          /color-mix\s*\(/i.test(v),
          false,
          `[${tc.label} × ${accent}] inline style ${k} chứa color-mix(: ${v}`
        );
      }

      for (const cv of colorVars) {
        const val = vmEnv.props.get(cv);
        assert.match(
          val || "",
          /^#[0-9a-fA-F]{6}$/,
          `[${tc.label} × ${accent}] ${cv} phải là mã #rrggbb hợp lệ, nhận được: ${val}`
        );
      }

      const accHex = vmEnv.props.get("--accent");
      const expectedRgb = [1, 3, 5]
        .map((i) => parseInt(accHex.slice(i, i + 2), 16))
        .join(", ");
      assert.equal(
        vmEnv.props.get("--accent-rgb"),
        expectedRgb,
        `[${tc.label} × ${accent}] --accent-rgb không khớp --accent (${accHex})`
      );

      // Kiểm tra tương phản WCAG trên Safari 15
      const railRatio = contrastRatio("#ffffff", vmEnv.props.get("--rail-bg"));
      assert.ok(
        railRatio >= 3.0,
        `[${tc.label} × ${accent}] tương phản icon trắng trên --rail-bg (${vmEnv.props.get("--rail-bg")}) chỉ ${railRatio.toFixed(2)}:1 (< 3.0)`
      );

      const pillRatio = contrastRatio(vmEnv.props.get("--rail-pill-ink"), vmEnv.props.get("--rail-pill-bg"));
      assert.ok(
        pillRatio >= 3.0,
        `[${tc.label} × ${accent}] tương phản --rail-pill-ink trên --rail-pill-bg chỉ ${pillRatio.toFixed(2)}:1 (< 3.0)`
      );

      const mentionOutRatio = contrastRatio(vmEnv.props.get("--mention-out-fg"), vmEnv.props.get("--bubble-out"));
      assert.ok(
        mentionOutRatio >= 4.5,
        `[${tc.label} × ${accent}] tương phản --mention-out-fg trên --bubble-out chỉ ${mentionOutRatio.toFixed(2)}:1 (< 4.5)`
      );

      const mentionTagRatio = contrastRatio(vmEnv.props.get("--mention-tag-fg"), vmEnv.props.get("--accent-soft"));
      assert.ok(
        mentionTagRatio >= 4.5,
        `[${tc.label} × ${accent}] tương phản --mention-tag-fg trên --accent-soft chỉ ${mentionTagRatio.toFixed(2)}:1 (< 4.5)`
      );
    }
  }
});

test("look.js: sự kiện matchMedia prefers-color-scheme change tự động cập nhật bảng màu khi theme === 'auto'", () => {
  const vmEnv = createSafari15LookVm(false);
  assert.ok(vmEnv.getListenerCount() >= 1, "look.js phải đăng ký listener change trên matchMedia dark");

  vmEnv.Look.set({ theme: "auto", accent: "ralo" });
  const lightSnap = {
    railBg: vmEnv.props.get("--rail-bg"),
    bubbleOut: vmEnv.props.get("--bubble-out"),
    accentSoft: vmEnv.props.get("--accent-soft"),
    accentFg: vmEnv.props.get("--accent-fg"),
  };

  vmEnv.setDarkScheme(true);
  const darkSnap = {
    railBg: vmEnv.props.get("--rail-bg"),
    bubbleOut: vmEnv.props.get("--bubble-out"),
    accentSoft: vmEnv.props.get("--accent-soft"),
    accentFg: vmEnv.props.get("--accent-fg"),
  };

  for (const key of ["railBg", "bubbleOut", "accentSoft", "accentFg"]) {
    assert.notEqual(
      darkSnap[key],
      lightSnap[key],
      `Khi đổi prefers-color-scheme sang dark ở theme=auto, ${key} phải thay đổi (${lightSnap[key]} -> ${darkSnap[key]})`
    );
  }

  vmEnv.setDarkScheme(false);
  assert.deepEqual(
    {
      railBg: vmEnv.props.get("--rail-bg"),
      bubbleOut: vmEnv.props.get("--bubble-out"),
      accentSoft: vmEnv.props.get("--accent-soft"),
      accentFg: vmEnv.props.get("--accent-fg"),
    },
    lightSnap,
    "Khi đổi prefers-color-scheme ngược về light ở theme=auto, các biến phải trở lại bảng màu sáng"
  );
});

test("Safari 15 CSS stripped: tước bỏ @supports (color: color-mix(...)) vẫn đủ 10 khối theme và các selector chính với fallback hợp lệ", () => {
  const appCss = fs.readFileSync(path.join(ZALO_DIR, "app.css"), "utf8");
  const stripped = stripSupportsColorMixBlocks(appCss);
  const parsed = parseCss(stripped);

  assert.equal(
    /color-mix\s*\(/i.test(parsed.clean),
    false,
    "app.css sau khi tước @supports (color: color-mix(...)) không được còn color-mix("
  );

  // 10 khối theme
  const themeChecks = [
    { selector: ":root", at: null },
    { selector: ':root[data-theme="dark"]', at: null },
    { selector: ':root[data-theme="auto"]', at: "@media (prefers-color-scheme: dark)" },
    { selector: ':root[data-theme="midnight"]', at: null },
    { selector: ':root[data-theme="contrast"]', at: null },
    { selector: ':root[data-theme="sepia"]', at: null },
    { selector: ':root[data-theme="forest"]', at: null },
    { selector: ':root[data-theme="amoled"]', at: null },
    { selector: ':root[data-theme="rose"]', at: null },
    { selector: ':root[data-theme="ocean"]', at: null },
    { selector: ':root[data-theme="workspace"]', at: null },
  ];

  const requiredThemeVars = ["--bg", "--surface", "--text", "--accent-fg", "--accent-soft", "--rail-bg", "--hdr-a", "--hdr-b", "--bubble-out"];

  for (const tc of themeChecks) {
    const matching = parsed.rules.filter(
      (r) =>
        r.selector === tc.selector &&
        (tc.at === null ? r.atContext.length === 0 : r.atContext.includes(tc.at))
    );
    assert.ok(matching.length > 0, `Thiếu khối theme ${tc.at ? tc.at + " " : ""}${tc.selector} khi tước @supports`);

    const declMap = new Map();
    for (const r of matching) {
      for (const d of r.declarations) declMap.set(d.prop, d.value);
    }
    for (const vName of requiredThemeVars) {
      const val = declMap.get(vName);
      assert.ok(val && val.length > 0, `Khối theme ${tc.selector} thiếu biến dự phòng ${vName}`);
      assert.equal(/color-mix\s*\(/i.test(val), false, `Khối theme ${tc.selector} biến ${vName} còn color-mix(`);
    }
  }

  // Các selector chính phải có mặt và có giá trị dự phòng hợp lệ
  const keySelectors = [
    { selector: ".rail", props: ["background-color", "background-image"] },
    { selector: ".me", props: ["background"] },
    { selector: ".head", props: ["background", "border-bottom"] },
    { selector: ".head.scrolled", props: ["border-bottom-color"] },
    { selector: ".row:hover", props: ["background"] },
    { selector: ".chip:hover", props: ["border-color"] },
    { selector: ".msg.out .bub", props: ["background"] },
    { selector: ".msg.out .bub .mention", props: ["color"] },
    { selector: ".cinput .msg-in .mention-tag", props: ["color"] },
    { selector: ".filecard.media-unavail", props: ["border", "background"] },
    { selector: ".rxpill", props: ["background", "-webkit-backdrop-filter", "backdrop-filter"] },
    { selector: ".pop.msgmenu.tg", props: ["background", "-webkit-backdrop-filter", "backdrop-filter"] },
    { selector: ".callcard", props: ["background"] },
    { selector: ".poll-bar", props: ["background"] },
  ];

  for (const item of keySelectors) {
    const matches = parsed.rules.filter((r) => splitSelectorList(r.selector).includes(item.selector));
    assert.ok(matches.length > 0, `Thiếu selector "${item.selector}" sau khi tước @supports`);
    const allDecls = matches.flatMap((m) => m.declarations);
    for (const prop of item.props) {
      const found = allDecls.filter((d) => d.prop === prop);
      assert.ok(found.length > 0, `Selector "${item.selector}" thiếu thuộc tính dự phòng "${prop}"`);
      for (const d of found) {
        assert.ok(d.value.length > 0, `Selector "${item.selector}" thuộc tính "${prop}" rỗng`);
        assert.equal(
          /color-mix\s*\(/i.test(d.value),
          false,
          `Selector "${item.selector}" thuộc tính "${prop}" còn color-mix(`
        );
      }
    }
  }
});

// =============================================================================
// 3. Vệ sinh tương thích Safari 15.0–15.3
// =============================================================================
test("Safari 15.0–15.3: không gộp :focus-visible với selector khác bằng dấu phẩy", () => {
  for (const file of listZaloCssFiles()) {
    const parsed = parseCss(file.src);
    for (const rule of parsed.rules) {
      const parts = splitSelectorList(rule.selector);
      if (parts.length > 1 && parts.some((p) => /:focus-visible\b/.test(p))) {
        assert.fail(
          `${file.name}:${rule.startLine} gộp :focus-visible với selector khác ("${rule.selector}"), Safari <= 15.3 sẽ bỏ rơi cả rule`
        );
      }
    }
  }
});

test("Safari 15.0–15.3: overflow-wrap: anywhere luôn có overflow-wrap: break-word ngay trước nó", () => {
  for (const file of listZaloCssFiles()) {
    const parsed = parseCss(file.src);
    for (const rule of parsed.rules) {
      for (let i = 0; i < rule.declarations.length; i++) {
        const d = rule.declarations[i];
        if (d.prop === "overflow-wrap" && d.value === "anywhere") {
          const prev = rule.declarations[i - 1];
          assert.ok(
            prev && prev.prop === "overflow-wrap" && prev.value === "break-word",
            `${file.name}:${d.line} "${rule.selector}" dùng overflow-wrap: anywhere nhưng không có overflow-wrap: break-word ngay trước`
          );
        }
      }
    }
  }
});

test("Safari 15.0–15.3: user-select: none luôn đi kèm -webkit-user-select: none trong cùng rule", () => {
  for (const file of listZaloCssFiles()) {
    const parsed = parseCss(file.src);
    for (const rule of parsed.rules) {
      for (const d of rule.declarations) {
        if (d.prop === "user-select" && d.value === "none") {
          const hasWebkit = rule.declarations.some(
            (x) => x.prop === "-webkit-user-select" && x.value === "none"
          );
          assert.ok(
            hasWebkit,
            `${file.name}:${d.line} "${rule.selector}" có user-select: none nhưng thiếu -webkit-user-select: none`
          );
        }
      }
    }
  }
});

test("Safari 15.0–15.3: call.html có class='callroot' trên <html> và call.css có html.callroot { font-size: 16px; }", () => {
  assert.match(
    callHtmlSrc,
    /<html\b[^>]*\bclass="[^"]*\bcallroot\b[^"]*"/i,
    'call.html phải đặt class="callroot" trên thẻ <html>'
  );

  const callCss = fs.readFileSync(path.join(ZALO_DIR, "call.css"), "utf8");
  const parsed = parseCss(callCss);
  const callrootRule = parsed.rules.find(
    (r) => r.selector === "html.callroot" && r.declarations.some((d) => d.prop === "font-size" && d.value === "16px")
  );
  assert.ok(callrootRule, "call.css phải có rule html.callroot { font-size: 16px; }");

  const callrootFsizeRule = parsed.rules.find(
    (r) => r.selector === "html.callroot[data-fsize]" && r.declarations.some((d) => d.prop === "font-size" && d.value === "16px")
  );
  assert.ok(callrootFsizeRule, "call.css phải có rule html.callroot[data-fsize] { font-size: 16px; } thắng :root[data-fsize]");
});

test("look.js edge cases: hex 3 ký tự (#fff) và matchMedia trả null không ném lỗi", () => {
  const vmEnv = createSafari15LookVm(false);
  assert.equal(vmEnv.Look.mixHex("#fff", 50, "#000"), "#808080");
  const palWhite = vmEnv.Look.computeAccentPalette("#fff", "light");
  assert.equal(palWhite.accent, "#ffffff");
  assert.equal(palWhite.accentRgb, "255, 255, 255");

  const props = new Map();
  const rootEl = {
    dataset: {},
    style: {
      setProperty(k, v) { props.set(k, String(v)); },
      removeProperty(k) { props.delete(k); },
      getPropertyValue(k) { return props.get(k) || ""; },
    },
  };
  const ctxNullMql = {
    window: null,
    document: { readyState: "loading", documentElement: rootEl, body: { classList: { contains: () => false } }, addEventListener() {} },
    localStorage: { getItem: () => null, setItem() {} },
    matchMedia: () => null,
    setTimeout, clearTimeout, Promise, JSON, Object, Number, Math,
  };
  ctxNullMql.window = ctxNullMql;
  ctxNullMql.globalThis = ctxNullMql;
  vm.createContext(ctxNullMql);
  vm.runInContext(lookSrc, ctxNullMql, { filename: LOOK_PATH });
  assert.equal(props.get("--accent"), "#CE422B");
  assert.equal(props.get("--rail-bg"), "#b13925");
});

test("Safari 15.0–15.3: .ep-tabs có .ep-tabs::-webkit-scrollbar { display: none; }", () => {
  const appCss = fs.readFileSync(path.join(ZALO_DIR, "app.css"), "utf8");
  const parsed = parseCss(appCss);
  const hasScrollbarHide = parsed.rules.some(
    (r) =>
      splitSelectorList(r.selector).includes(".ep-tabs::-webkit-scrollbar") &&
      r.declarations.some((d) => d.prop === "display" && d.value === "none")
  );
  assert.ok(hasScrollbarHide, "app.css phải có .ep-tabs::-webkit-scrollbar { display: none; }");
});

test("Safari 15.0–15.3: mọi 100dvh có 100vh ngay trước và mọi backdrop-filter có -webkit-backdrop-filter cùng rule", () => {
  for (const file of listZaloCssFiles()) {
    const parsed = parseCss(file.src);
    for (const rule of parsed.rules) {
      for (let i = 0; i < rule.declarations.length; i++) {
        const d = rule.declarations[i];
        if (/\b100dvh\b/.test(d.value)) {
          const prev = rule.declarations[i - 1];
          const expectedVh = d.value.replace(/\b100dvh\b/g, "100vh");
          assert.ok(
            prev && prev.prop === d.prop && prev.value === expectedVh,
            `${file.name}:${d.line} "${rule.selector}" dùng 100dvh (${d.prop}: ${d.value}) nhưng không có ${d.prop}: ${expectedVh} ngay trước`
          );
        }
        if (d.prop === "backdrop-filter") {
          const hasWebkit = rule.declarations.some(
            (x) => x.prop === "-webkit-backdrop-filter" && x.value === d.value
          );
          assert.ok(
            hasWebkit,
            `${file.name}:${d.line} "${rule.selector}" dùng backdrop-filter: ${d.value} nhưng thiếu -webkit-backdrop-filter cùng rule`
          );
        }
      }
    }
  }
});
