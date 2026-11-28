const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { describe, it } = require("node:test");

const MACOS_APP_PATH = path.resolve(__dirname, "..", "src", "bin", "macos_app.rs");

function readMacosApp() {
  return fs.readFileSync(MACOS_APP_PATH, "utf8");
}

function stripRustStringsAndComments(src) {
  let out = "";
  let i = 0;
  let blockCommentDepth = 0;
  while (i < src.length) {
    if (blockCommentDepth > 0) {
      if (src[i] === "/" && src[i + 1] === "*") {
        blockCommentDepth += 1;
        i += 2;
      } else if (src[i] === "*" && src[i + 1] === "/") {
        blockCommentDepth -= 1;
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
      blockCommentDepth = 1;
      i += 2;
      continue;
    }
    if (src[i] === '"') {
      i += 1;
      while (i < src.length) {
        if (src[i] === "\\") {
          i += 2;
        } else if (src[i] === '"') {
          i += 1;
          break;
        } else {
          i += 1;
        }
      }
      continue;
    }
    if (src[i] === "'" && src[i + 2] === "'" && src[i + 1] !== "\\") {
      i += 3;
      continue;
    }
    if (src[i] === "'" && src[i + 1] === "\\" && src[i + 3] === "'") {
      i += 4;
      continue;
    }
    out += src[i];
    i += 1;
  }
  return out;
}

describe("macOS WKWebView contract (src/bin/macos_app.rs)", () => {
  it("sets ZALO_PC_NATIVE_APP to '1' in Config::from_values", () => {
    const src = readMacosApp();
    assert.match(
      src,
      /"ZALO_PC_NATIVE_APP"\s*=>\s*Some\("1"\.into\(\)\)/,
      "Expected ZALO_PC_NATIVE_APP => Some(\"1\".into()) in Config::from_values"
    );
  });

  it("configures initial window width >= 1280 and min inner size width > 900", () => {
    const src = readMacosApp();
    const innerMatch = src.match(/\.with_inner_size\(\s*Size::Logical\(\s*LogicalSize::new\(\s*([0-9]+(?:\.[0-9]+)?)\s*,\s*([0-9]+(?:\.[0-9]+)?)\s*\)\s*\)\s*\)/);
    assert.ok(innerMatch, "Expected .with_inner_size(Size::Logical(LogicalSize::new(...)))");
    const innerWidth = Number(innerMatch[1]);
    assert.ok(innerWidth >= 1280, `Expected initial window width >= 1280, got ${innerWidth}`);

    const minMatch = src.match(/\.with_min_inner_size\(\s*Size::Logical\(\s*LogicalSize::new\(\s*([0-9]+(?:\.[0-9]+)?)\s*,\s*([0-9]+(?:\.[0-9]+)?)\s*\)\s*\)\s*\)/);
    assert.ok(minMatch, "Expected .with_min_inner_size(Size::Logical(LogicalSize::new(...)))");
    const minWidth = Number(minMatch[1]);
    assert.ok(minWidth > 900, `Expected min inner window width > 900, got ${minWidth}`);
  });

  it("configures WebViewBuilder with autoplay, clipboard, navigation, new_window_req, and download_started handlers without NewWindowResponse", () => {
    const src = readMacosApp();
    assert.match(src, /WebViewBuilder::new\(\)/);
    assert.match(src, /\.with_autoplay\(\s*true\s*\)/);
    assert.match(src, /\.with_clipboard\(\s*true\s*\)/);
    assert.match(src, /\.with_navigation_handler\(/);
    assert.match(src, /\.with_new_window_req_handler\(/);
    assert.match(src, /\.with_download_started_handler\(/);
    assert.equal(
      src.includes("NewWindowResponse"),
      false,
      "Must NOT use NewWindowResponse (not present in wry 0.47.2; with_new_window_req_handler returns bool)"
    );
  });

  it("opens external URLs safely via /usr/bin/open with '--', rejects unsafe schemes, and never opens local server URLs externally", () => {
    const src = readMacosApp();
    assert.match(
      src,
      /Command::new\(\s*"\/usr\/bin\/open"\s*\)\s*\.arg\(\s*"--"\s*\)/,
      "Expected /usr/bin/open invocation with '--' argument separator"
    );
    assert.match(src, /fn\s+is_allowed_webview_url\s*\(/);
    assert.match(src, /fn\s+is_external_openable_url\s*\(/);
    assert.match(src, /https:\/\//i);
    assert.match(src, /mailto:/i);
    assert.match(src, /127\.0\.0\.1/);

    // Verify local origin check exists inside external openable guard so local token URLs are not opened externally
    const extFnMatch = src.match(/fn\s+is_external_openable_url[\s\S]*?\n\}/);
    assert.ok(extFnMatch, "Expected is_external_openable_url function body");
    const extBody = extFnMatch[0];
    assert.ok(
      extBody.includes("is_local_origin") || extBody.includes("127.0.0.1"),
      "is_external_openable_url must explicitly exclude local origin URLs"
    );
    for (const unsafeScheme of ["javascript:", "file:", "data:", "smb:", "ssh:"]) {
      assert.equal(
        extBody.toLowerCase().includes(`"${unsafeScheme}"`),
        false,
        `is_external_openable_url allowlist must not allow ${unsafeScheme}`
      );
    }
  });

  it("handles downloads into Downloads with sanitized non-clobbering filename and rejects unsafe schemes", () => {
    const src = readMacosApp();
    assert.match(src, /fn\s+is_downloadable_url\s*\(/);
    assert.match(src, /fn\s+unique_download_path\s*\(/);
    assert.match(src, /fn\s+resolve_download_path\s*\(/);
    assert.match(src, /\.join\(\s*"Downloads"\s*\)/);
    assert.match(src, /is_downloadable_url\(/);
    assert.match(src, /resolve_download_path\(/);

    const uniqueFnMatch = src.match(/fn\s+unique_download_path[\s\S]*?\n\}/);
    assert.ok(uniqueFnMatch, "Expected unique_download_path function body");
    const uniqueBody = uniqueFnMatch[0];
    assert.ok(
      uniqueBody.includes("ralo-download") && (uniqueBody.includes("file_name") || uniqueBody.includes("Path::new")),
      "unique_download_path must sanitize filename to base name with safe fallback"
    );
    assert.ok(
      uniqueBody.includes("exists()") && (uniqueBody.includes("({") || uniqueBody.includes("({counter})") || uniqueBody.includes(" ({")),
      "unique_download_path must avoid clobbering existing files"
    );
  });

  it("has balanced braces, no unused sync::Arc import, and includes #[cfg(test)] mod tests for pure helpers", () => {
    const src = readMacosApp();
    assert.equal(src.includes("sync::Arc"), false, "Expected unused sync::Arc import to be removed");
    assert.match(src, /#\[cfg\(any\(target_os\s*=\s*"macos",\s*test\)\)\]/);
    assert.match(src, /#\[cfg\(test\)\]\s*mod\s+tests\s*\{/);

    const stripped = stripRustStringsAndComments(src);
    let depth = 0;
    for (const ch of stripped) {
      if (ch === "{") depth += 1;
      else if (ch === "}") depth -= 1;
      assert.ok(depth >= 0, "Unmatched closing brace '}' in macos_app.rs");
    }
    assert.equal(depth, 0, `Unbalanced braces in macos_app.rs (final depth=${depth})`);
  });
});
