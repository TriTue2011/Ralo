"use strict";

const { describe, it } = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const ROOT = path.resolve(__dirname, "..");

function readRepoFile(relPath) {
  return fs.readFileSync(path.join(ROOT, relPath), "utf8");
}

function stripJavaCommentsAndStrings(src) {
  let out = "";
  let i = 0;
  const n = src.length;
  while (i < n) {
    const ch = src[i];
    const next = src[i + 1];

    if (ch === "/" && next === "/") {
      i += 2;
      while (i < n && src[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < n && !(src[i] === "*" && src[i + 1] === "/")) i += 1;
      i += 2;
      continue;
    }
    if (ch === '"' && next === '"' && src[i + 2] === '"') {
      i += 3;
      while (i < n && !(src[i] === '"' && src[i + 1] === '"' && src[i + 2] === '"')) {
        if (src[i] === "\\") i += 2;
        else i += 1;
      }
      i += 3;
      continue;
    }
    if (ch === '"') {
      i += 1;
      while (i < n && src[i] !== '"') {
        if (src[i] === "\\") i += 2;
        else i += 1;
      }
      i += 1;
      continue;
    }
    if (ch === "'") {
      i += 1;
      while (i < n && src[i] !== "'") {
        if (src[i] === "\\") i += 2;
        else i += 1;
      }
      i += 1;
      continue;
    }

    out += ch;
    i += 1;
  }
  return out;
}

function extractMethodBody(src, signatureRegex) {
  const match = signatureRegex.exec(src);
  assert.ok(match, `Không tìm thấy method khớp ${signatureRegex}`);
  const openBrace = src.indexOf("{", match.index);
  assert.ok(openBrace >= 0, `Không tìm thấy '{' mở thân method cho ${signatureRegex}`);
  let depth = 0;
  for (let i = openBrace; i < src.length; i += 1) {
    const ch = src[i];
    if (ch === "{") depth += 1;
    else if (ch === "}") {
      depth -= 1;
      if (depth === 0) {
        return src.slice(openBrace, i + 1);
      }
    }
  }
  assert.fail(`Thân method không đóng ngoặc cho ${signatureRegex}`);
}

describe("Android MainActivity.java static contract", () => {
  const mainActivity = readRepoFile(
    "clients/android/app/src/main/java/io/github/tritue2011/ralo/MainActivity.java"
  );
  const stripped = stripJavaCommentsAndStrings(mainActivity);

  it("cấu hình quyền camera, autoplay và ẩn video poster mặc định", () => {
    for (const token of [
      "import android.graphics.Bitmap;",
      "onPermissionRequest",
      "PermissionRequest.RESOURCE_VIDEO_CAPTURE",
      "Manifest.permission.CAMERA",
      "request.grant(",
      "getDefaultVideoPoster",
      "Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)",
      "setMediaPlaybackRequiresUserGesture(false)",
    ]) {
      assert.ok(mainActivity.includes(token), `Thiếu token bắt buộc trong MainActivity.java: ${token}`);
    }
  });

  it("cấu hình chọn tệp/ảnh và fallback mở tài liệu/thư viện", () => {
    for (const token of [
      "onShowFileChooser",
      "Intent.ACTION_GET_CONTENT",
      "Intent.ACTION_OPEN_DOCUMENT",
      "Intent.ACTION_PICK",
      "image/*",
      "FLAG_GRANT_READ_URI_PERMISSION",
      "data.getData()",
      "cb.onReceiveValue(uris)",
    ]) {
      assert.ok(mainActivity.includes(token), `Thiếu token chọn tệp trong MainActivity.java: ${token}`);
    }
  });

  it("launchFileChooser chỉ gắn createCameraCaptureIntent khi có captureEnabled", () => {
    const body = extractMethodBody(
      stripped,
      /private\s+void\s+launchFileChooser\s*\([^)]*\)/
    );
    assert.ok(
      body.includes("createCameraCaptureIntent()"),
      "launchFileChooser phải gọi createCameraCaptureIntent() khi capture được bật"
    );
    assert.match(
      body,
      /if\s*\(\s*captureEnabled\s*&&[\s\S]*?createCameraCaptureIntent\s*\(\s*\)/,
      "launchFileChooser chỉ được gọi createCameraCaptureIntent() trong nhánh kiểm captureEnabled"
    );
  });

  it("onPause bỏ qua webView.onPause() khi đang xin quyền hoặc mở trình chọn tệp", () => {
    const body = extractMethodBody(stripped, /protected\s+void\s+onPause\s*\(\s*\)/);
    assert.match(
      body,
      /pendingPermissionRequest\s*==\s*null/,
      "onPause() phải kiểm pendingPermissionRequest == null"
    );
    assert.match(
      body,
      /filePathCallback\s*==\s*null/,
      "onPause() phải kiểm filePathCallback == null"
    );
    assert.match(
      body,
      /if\s*\([^)]*pendingPermissionRequest\s*==\s*null[^)]*filePathCallback\s*==\s*null[^)]*\)\s*\{\s*webView\.onPause\s*\(\s*\)\s*;/,
      "webView.onPause() chỉ được gọi khi không có pendingPermissionRequest và không có filePathCallback"
    );
  });

  it("onRequestPermissionsResult gọi webView.onResume() trước grantWebResources", () => {
    const body = extractMethodBody(
      stripped,
      /public\s+void\s+onRequestPermissionsResult\s*\([^)]*\)/
    );
    const resumeIdx = body.indexOf("webView.onResume()");
    const grantIdx = body.indexOf("grantWebResources(");
    assert.ok(resumeIdx >= 0, "onRequestPermissionsResult phải gọi webView.onResume()");
    assert.ok(grantIdx >= 0, "onRequestPermissionsResult phải gọi grantWebResources(...)");
    assert.ok(
      resumeIdx < grantIdx,
      "webView.onResume() phải được gọi trước grantWebResources(...)"
    );
  });

  it("cân bằng ngoặc nhọn {} và ngoặc tròn () sau khi bỏ comment/chuỗi", () => {
    let braceDepth = 0;
    let parenDepth = 0;
    for (let i = 0; i < stripped.length; i += 1) {
      const ch = stripped[i];
      if (ch === "{") braceDepth += 1;
      else if (ch === "}") braceDepth -= 1;
      else if (ch === "(") parenDepth += 1;
      else if (ch === ")") parenDepth -= 1;
      assert.ok(braceDepth >= 0, `Dư dấu '}' tại offset ${i}`);
      assert.ok(parenDepth >= 0, `Dư dấu ')' tại offset ${i}`);
    }
    assert.equal(braceDepth, 0, "Số lượng '{' và '}' không cân bằng trong MainActivity.java");
    assert.equal(parenDepth, 0, "Số lượng '(' và ')' không cân bằng trong MainActivity.java");
  });
});

describe("AndroidManifest.xml static contract", () => {
  const manifest = readRepoFile("clients/android/app/src/main/AndroidManifest.xml");

  it("khai báo quyền camera và intent queries chọn ảnh/tệp", () => {
    for (const token of [
      "android.permission.CAMERA",
      "android.intent.action.GET_CONTENT",
      "android.intent.action.OPEN_DOCUMENT",
      "android.intent.action.PICK",
      "image/*",
    ]) {
      assert.ok(manifest.includes(token), `Thiếu khai báo trong AndroidManifest.xml: ${token}`);
    }
  });
});

describe("Cross-platform camera & shared webui contract", () => {
  it("src/rest/webui.rs nhúng đủ app.js, app.css và errors.js", () => {
    const webui = readRepoFile("src/rest/webui.rs");
    for (const asset of ["zalo/app.js", "zalo/app.css", "zalo/errors.js"]) {
      assert.ok(webui.includes(asset), `src/rest/webui.rs phải nhúng ${asset}`);
    }
  });

  it("Windows client bật autoplay và xử lý PermissionKind::Camera", () => {
    const winMain = readRepoFile("clients/windows/src/main.rs");
    assert.ok(winMain.includes("with_autoplay(true)"), "clients/windows/src/main.rs thiếu with_autoplay(true)");
    assert.ok(winMain.includes("PermissionKind::Camera"), "clients/windows/src/main.rs thiếu PermissionKind::Camera");
  });

  it("macOS app bật autoplay, xử lý Camera và có Info.plist/entitlements camera", () => {
    const macMain = readRepoFile("src/bin/macos_app.rs");
    const infoPlist = readRepoFile("deploy/macos/Info.plist");
    const entitlements = readRepoFile("deploy/macos/entitlements.plist");

    assert.ok(macMain.includes("with_autoplay(true)"), "src/bin/macos_app.rs thiếu with_autoplay(true)");
    assert.ok(macMain.includes("PermissionKind::Camera"), "src/bin/macos_app.rs thiếu PermissionKind::Camera");
    assert.ok(infoPlist.includes("NSCameraUsageDescription"), "deploy/macos/Info.plist thiếu NSCameraUsageDescription");
    assert.ok(
      entitlements.includes("com.apple.security.device.camera"),
      "deploy/macos/entitlements.plist thiếu com.apple.security.device.camera"
    );
  });
});

describe("QR login legacy cleanup & file input CSS contract", () => {
  it("static/zalo/app.js không còn định danh/thông báo QR legacy cũ", () => {
    const appJs = readRepoFile("static/zalo/app.js");
    for (const forbidden of [
      "parseLegacyQrLoginUrl",
      "qr_login_legacy",
      "QR_LOGIN_LEGACY_HOSTS",
      "định dạng cũ (URL /qr/l)",
    ]) {
      assert.ok(!appJs.includes(forbidden), `static/zalo/app.js vẫn còn chuỗi cũ: ${forbidden}`);
    }
  });

  it("static/zalo/app.css không dùng display: none cho .qr-scan-file", () => {
    const appCss = readRepoFile("static/zalo/app.css");
    const blocks = appCss.match(/\.qr-scan-file\b[^{]*\{[^}]*\}/g) || [];
    assert.ok(blocks.length > 0, "Không tìm thấy rule .qr-scan-file trong static/zalo/app.css");
    for (const block of blocks) {
      assert.doesNotMatch(
        block,
        /display\s*:\s*none\b/i,
        `Rule .qr-scan-file không được dùng display: none: ${block}`
      );
    }
  });
});
