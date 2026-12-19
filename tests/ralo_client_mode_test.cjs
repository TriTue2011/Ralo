"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");
const vm = require("node:vm");

const ROOT = path.resolve(__dirname, "..");
const readRel = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");

function stripRustStringsAndComments(src) {
  let out = "";
  let i = 0;
  let blockDepth = 0;
  while (i < src.length) {
    if (blockDepth > 0) {
      if (src[i] === "/" && src[i + 1] === "*") {
        blockDepth += 1;
        i += 2;
      } else if (src[i] === "*" && src[i + 1] === "/") {
        blockDepth -= 1;
        i += 2;
      } else {
        i += 1;
      }
      continue;
    }
    if (src[i] === "/" && src[i + 1] === "/") {
      while (i < src.length && src[i] !== "\n") i += 1;
      continue;
    }
    if (src[i] === "/" && src[i + 1] === "*") {
      blockDepth = 1;
      i += 2;
      continue;
    }
    // Raw string literals: r"...", r#"..."#, br#"..."#, r##"..."##
    if (
      (src[i] === "r" || (src[i] === "b" && src[i + 1] === "r")) &&
      (i === 0 || !/[A-Za-z0-9_]/.test(src[i - 1]))
    ) {
      let j = src[i] === "b" ? i + 2 : i + 1;
      let hashes = 0;
      while (src[j] === "#") {
        hashes += 1;
        j += 1;
      }
      if (src[j] === '"') {
        const endMarker = '"' + "#".repeat(hashes);
        const endIdx = src.indexOf(endMarker, j + 1);
        i = endIdx >= 0 ? endIdx + endMarker.length : src.length;
        continue;
      }
    }
    if (src[i] === '"') {
      i += 1;
      while (i < src.length) {
        if (src[i] === "\\") i += 2;
        else if (src[i] === '"') {
          i += 1;
          break;
        } else i += 1;
      }
      continue;
    }
    // Char literal (not lifetime): 'x' or '\...'
    if (src[i] === "'" && src[i + 1] === "\\") {
      i += 2;
      while (i < src.length && src[i] !== "'") i += 1;
      i += 1;
      continue;
    }
    if (src[i] === "'" && src[i + 2] === "'") {
      i += 3;
      continue;
    }
    out += src[i];
    i += 1;
  }
  return out;
}

function assertBalancedBraces(relPath) {
  const src = readRel(relPath);
  const stripped = stripRustStringsAndComments(src);
  let depth = 0;
  for (const ch of stripped) {
    if (ch === "{") depth += 1;
    else if (ch === "}") depth -= 1;
    assert.ok(depth >= 0, `Unmatched '}' in ${relPath}`);
  }
  assert.equal(depth, 0, `Unbalanced braces in ${relPath}: depth=${depth}`);
}

function collectFiles(dir, out = []) {
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, ent.name);
    if (ent.isDirectory()) collectFiles(full, out);
    else out.push(full);
  }
  return out;
}

describe("Ralo Client mode & guards", () => {
  it("isRaloClientUa matches valid RaloClient/<ver> tokens and rejects invalid ones", () => {
    const appJs = readRel("static/zalo/app.js");
    const start = appJs.indexOf("const isRaloClientUa =");
    const end = appJs.indexOf("const isLocalDeviceOnly =", start);
    assert.ok(start >= 0 && end > start, "Expected isRaloClientUa..isLocalDeviceOnly in static/zalo/app.js");
    const snippet = appJs.slice(start, end);

    const runWithUa = (ua) => {
      const ctx = { S: { client: false }, navigator: { userAgent: ua } };
      vm.createContext(ctx);
      vm.runInContext(
        `${snippet}\nglobalThis.checkUa = isRaloClientUa;\nglobalThis.checkClient = isRaloClient;`,
        ctx
      );
      return { uaMatch: ctx.checkUa(), clientMatch: ctx.checkClient() };
    };

    for (const valid of [
      "RaloClient/1",
      "RaloClient/0.2.52",
      "Mozilla/5.0 (Macintosh) RaloClient/1.2_beta-3",
      "Mozilla/5.0 RaloClient/2.0 Safari/605.1.15",
    ]) {
      assert.deepEqual(runWithUa(valid), { uaMatch: true, clientMatch: true }, valid);
    }

    for (const invalid of [
      "",
      "Mozilla/5.0 Chrome/120.0",
      "RaloClient/",
      "MyRaloClient/1.0",
      "RaloClient/1.0/extra",
      "RaloClient/1.0;extra",
    ]) {
      assert.deepEqual(runWithUa(invalid), { uaMatch: false, clientMatch: false }, invalid);
    }
  });

  it("accountModeControls returns null for RaloClient and renders buttons otherwise", () => {
    const appJs = readRel("static/zalo/app.js");
    const start = appJs.indexOf("function accountModeControls(");
    const end = appJs.indexOf("async function setAccounts()", start);
    assert.ok(start >= 0 && end > start);
    const fnCode = appJs.slice(start, end);

    const makeCtx = (clientVal) => {
      const ctx = {
        clientKindLabel: (c) => ({ pc: "PC", web: "Web" }[c] || ""),
        h: (tag, props, ...children) => ({ tag, ...props, children }),
        encodeURIComponent,
        api: async () => ({ ok: true }),
        reloadApp: () => {},
        uiConfirm: async () => true,
      };
      if (clientVal !== undefined) ctx.isRaloClient = () => clientVal;
      vm.createContext(ctx);
      vm.runInContext(fnCode, ctx);
      return ctx.accountModeControls({ uid: "u1", mode: "pc", mobile: { logged_in: true } }, () => {}, () => {});
    };

    assert.equal(makeCtx(true), null);
    assert.notEqual(makeCtx(false), null);
    assert.notEqual(makeCtx(undefined), null);
  });

  it("visibleSetGroups hides ai, webhook, proxy, data for RaloClient and keeps them for normal browser", () => {
    const appJs = readRel("static/zalo/app.js");
    const start = appJs.indexOf("const SET_GROUPS =");
    const end = appJs.indexOf("const setGroupItemLabel =", start);
    assert.ok(start >= 0 && end > start);
    const snippet = appJs.slice(start, end);

    const evalGroups = (clientMode) => {
      const ctx = { isRaloClient: () => clientMode };
      vm.createContext(ctx);
      vm.runInContext(`${snippet}\nglobalThis.groups = visibleSetGroups();`, ctx);
      return ctx.groups.flatMap(([, items]) => items.map(([id]) => id));
    };

    const clientIds = evalGroups(true);
    assert.ok(clientIds.includes("ai"), "client được chỉnh AI + Tự động hoá (chủ máy 18/12)");
    assert.equal(clientIds.includes("webhook"), false);
    assert.equal(clientIds.includes("proxy"), false);
    assert.equal(clientIds.includes("data"), false);
    assert.ok(clientIds.includes("calls"));
    assert.ok(clientIds.includes("accounts"));
    assert.ok(clientIds.includes("ui"));

    const browserIds = evalGroups(false);
    assert.ok(browserIds.includes("ai"));
    assert.ok(browserIds.includes("webhook"));
    assert.ok(browserIds.includes("proxy"));
    assert.ok(browserIds.includes("data"));
  });

  it("static/zalo/app.css hides client-restricted buttons and mode pickers under html[data-ralo-client=\"1\"]", () => {
    const css = readRel("static/zalo/app.css");
    for (const selector of [
      "#btn-thread-svc",
      ".qrkind",
      ".qr-acc-mode",
      "#qr-add-picker",
      ".qr-add-picker",
    ]) {
      assert.ok(
        css.includes(`html[data-ralo-client="1"] ${selector}`),
        `Expected CSS hiding rule for ${selector}`
      );
    }
    for (const selector of ["#btn-ai-assist", "#btn-features"]) {
      assert.equal(css.includes(`html[data-ralo-client="1"] ${selector}`), false, `${selector} phải hiện ở client (chủ máy 18/12)`);
    }
  });

  it("static/zalo/call.js checks isRaloClient() in loadHaDevices, pickVupCamera, buildSrcMenu, toggleMedia, answerCall, and shouldSkipVupCamPicker", () => {
    const callJs = readRel("static/zalo/call.js");
    assert.match(callJs, /const isRaloClient =/);
    const loadStart = callJs.indexOf("async function loadHaDevices(");
    const loadEnd = callJs.indexOf("function clearImg(", loadStart);
    assert.ok(loadStart >= 0 && loadEnd > loadStart);
    assert.ok(callJs.slice(loadStart, loadEnd).includes("isRaloClient()"));

    const pickStart = callJs.indexOf("function pickVupCamera(");
    const pickEnd = callJs.indexOf("const toVupSec =", pickStart);
    assert.ok(pickStart >= 0 && pickEnd > pickStart);
    assert.ok(callJs.slice(pickStart, pickEnd).includes("isRaloClient()"));

    const menuStart = callJs.indexOf("function buildSrcMenu(");
    const menuEnd = callJs.indexOf("function renderPanel(", menuStart);
    assert.ok(menuStart >= 0 && menuEnd > menuStart);
    assert.ok(callJs.slice(menuStart, menuEnd).includes("isRaloClient()"));

    const toggleStart = callJs.indexOf("async function toggleMedia(");
    const toggleEnd = callJs.indexOf("const SRC_KIND_MAP =", toggleStart);
    assert.ok(toggleStart >= 0 && toggleEnd > toggleStart);
    assert.ok(callJs.slice(toggleStart, toggleEnd).includes("isRaloClient()"));

    const skipStart = callJs.indexOf("function shouldSkipVupCamPicker(");
    const skipEnd = callJs.indexOf("function vupCamPayload(", skipStart);
    assert.ok(skipStart >= 0 && skipEnd > skipStart);
    assert.ok(callJs.slice(skipStart, skipEnd).includes("isRaloClient()"));

    const ansStart = callJs.indexOf("async function answerCall(");
    const ansEnd = callJs.indexOf("async function rejectCall(", ansStart);
    assert.ok(ansStart >= 0 && ansEnd > ansStart);
    assert.ok(callJs.slice(ansStart, ansEnd).includes("isRaloClient()"));
  });

  it("Rust files have balanced braces, expected blocked routes, and no stray sync::Arc in macos_app.rs", () => {
    assertBalancedBraces("src/rest/client_guard.rs");
    assertBalancedBraces("src/bin/macos_app.rs");
    assertBalancedBraces("clients/windows/src/main.rs");

    const guard = readRel("src/rest/client_guard.rs");
    for (const route of [
      "/api/settings/ha_devices",
      "/api/webhooks",
      "/api/settings/devices",
      "/api/call/say",
      "/api/desktop/devices",
      "/api/proxy",
      "/classic",
      "/api/retention",
      "/api/backup",
      "/api/accounts/mobile",
    ]) {
      assert.ok(guard.includes(`"${route}"`), `Expected blocked route ${route} in client_guard.rs`);
    }

    const macosApp = readRel("src/bin/macos_app.rs");
    assert.equal(macosApp.includes("sync::Arc"), false, "macos_app.rs must not contain sync::Arc");
    assert.equal(
      (macosApp.match(/with_drag_drop_handler/g) || []).length,
      1,
      "macos_app.rs must keep exactly 1 with_drag_drop_handler call"
    );
    assert.ok(macosApp.includes("CLIENT_IN_SETUP"), "macos_app.rs must use CLIENT_IN_SETUP");

    const winMain = readRel("clients/windows/src/main.rs");
    assert.ok(winMain.includes("ShellExecuteW"), "clients/windows/src/main.rs must use ShellExecuteW");
    assert.equal(
      winMain.includes('Command::new("cmd")'),
      false,
      'clients/windows/src/main.rs must not contain Command::new("cmd")'
    );
    assert.ok(winMain.includes("in_setup_mode"), "clients/windows/src/main.rs must check in_setup_mode");

    const guardFnStart = guard.indexOf("pub(super) fn validate_client_media_command(");
    const guardFnEnd = guard.indexOf("#[cfg(test)]", guardFnStart);
    assert.ok(guardFnStart >= 0 && guardFnEnd > guardFnStart);
    assert.ok(
      guard.slice(guardFnStart, guardFnEnd).includes('"upgrade"'),
      'client_guard.rs validate_client_media_command must enforce "upgrade" on action == "start" without browser cam'
    );
  });

  it("clients/ obeys naming rule, package ID io.github.tritue2011.ralo, and valid icon headers", () => {
    const clientsDir = path.join(ROOT, "clients");
    const files = collectFiles(clientsDir);
    assert.ok(files.length >= 20, `Expected >=20 files in clients/, got ${files.length}`);

    const textExts = new Set([".rs", ".toml", ".java", ".gradle", ".xml", ".properties", ".md", ".gitignore"]);
    for (const f of files) {
      if (textExts.has(path.extname(f)) || path.basename(f) === ".gitignore") {
        const content = fs.readFileSync(f, "utf8");
        assert.equal(
          /zalo/i.test(content),
          false,
          `Forbidden brand mention in ${path.relative(ROOT, f)}`
        );
      }
      assert.equal(/zalo/i.test(path.relative(ROOT, f)), false, `Forbidden path name: ${f}`);
    }

    const appGradle = readRel("clients/android/app/build.gradle");
    assert.ok(appGradle.includes('applicationId = "io.github.tritue2011.ralo"'));
    assert.ok(appGradle.includes('namespace = "io.github.tritue2011.ralo"'));

    const icoBuf = fs.readFileSync(path.join(ROOT, "clients/windows/assets/app.ico"));
    assert.equal(icoBuf.readUInt16LE(0), 0);
    assert.equal(icoBuf.readUInt16LE(2), 1); // ICO type
    assert.equal(icoBuf.readUInt16LE(4), 4); // 4 icon sizes

    const pngSig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
    for (const relPng of [
      "clients/windows/assets/app-icon.png",
      "clients/android/app/src/main/res/mipmap-mdpi/ic_launcher.png",
      "clients/android/app/src/main/res/mipmap-hdpi/ic_launcher.png",
      "clients/android/app/src/main/res/mipmap-xhdpi/ic_launcher.png",
      "clients/android/app/src/main/res/mipmap-xxhdpi/ic_launcher.png",
      "clients/android/app/src/main/res/mipmap-xxxhdpi/ic_launcher.png",
    ]) {
      const buf = fs.readFileSync(path.join(ROOT, relPng));
      assert.ok(buf.subarray(0, 8).equals(pngSig), `Invalid PNG signature: ${relPng}`);
    }
  });
});
