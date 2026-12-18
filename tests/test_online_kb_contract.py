import re
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]

ONLINE_KB_RUST_FILES = [
    "src/ai/online_convert.rs",
    "src/ai/online_sync.rs",
    "src/ai/online_tests.rs",
    "src/ai/kb.rs",
    "src/ai/mod.rs",
    "src/net_guard.rs",
    "src/rest/ai_autoreply_api.rs",
    "src/rest/ai_autoreply_tests.rs",
    "src/rest.rs",
    "src/rest/zalo_login.rs",
]

PRODUCTION_ONLINE_FILES = [
    "src/ai/online_convert.rs",
    "src/ai/online_sync.rs",
    "src/ai/kb.rs",
]

BO_TEN_CLEAN_FILES = [
    "src/ai/online_convert.rs",
    "src/ai/online_sync.rs",
    "src/ai/online_tests.rs",
]


def scan_rust_tokens(src: str):
    """Return (code_only_str, delimiter_errors) by lexing comments, strings, raw strings, and chars."""
    n = len(src)
    i = 0
    stack = []
    errors = []
    code_chars = []
    line = 1
    pairs = {"{": "}", "[": "]", "(": ")"}
    closing = {"}": "{", "]": "[", ")": "("}

    while i < n:
        ch = src[i]
        if ch == "\n":
            line += 1
            code_chars.append(ch)
            i += 1
            continue

        # Line comment
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            i += 2
            while i < n and src[i] != "\n":
                i += 1
            code_chars.append(" ")
            continue

        # Nested block comment
        if ch == "/" and i + 1 < n and src[i + 1] == "*":
            depth = 1
            start_line = line
            i += 2
            while i < n and depth > 0:
                if src[i] == "\n":
                    line += 1
                    i += 1
                elif src[i] == "/" and i + 1 < n and src[i + 1] == "*":
                    depth += 1
                    i += 2
                elif src[i] == "*" and i + 1 < n and src[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    i += 1
            if depth > 0:
                errors.append(f"Unclosed block comment starting at line {start_line}")
            code_chars.append(" ")
            continue

        # Raw string literal: r#"..."#, r"...", br#"..."#, cr#"..."#
        raw_match = None
        if ch == "r" and i + 1 < n and src[i + 1] in ('"', "#"):
            raw_match = i
        elif ch in ("b", "c") and i + 2 < n and src[i + 1] == "r" and src[i + 2] in ('"', "#"):
            raw_match = i + 1
        if raw_match is not None:
            prev_is_ident = i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_")
            if not prev_is_ident:
                j = raw_match + 1
                hashes = 0
                while j < n and src[j] == "#":
                    hashes += 1
                    j += 1
                if j < n and src[j] == '"':
                    start_line = line
                    j += 1
                    end_seq = '"' + ("#" * hashes)
                    closed = False
                    while j < n:
                        if src[j] == "\n":
                            line += 1
                        if src.startswith(end_seq, j):
                            j += len(end_seq)
                            closed = True
                            break
                        j += 1
                    if not closed:
                        errors.append(f"Unclosed raw string starting at line {start_line}")
                    code_chars.append(" ")
                    i = j
                    continue

        # Byte/C string literal: "..." / b"..." / c"..."
        if ch == '"' or (
            ch in ("b", "c")
            and i + 1 < n
            and src[i + 1] == '"'
            and not (i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_"))
        ):
            start_line = line
            i += 2 if ch in ("b", "c") else 1
            closed = False
            while i < n:
                if src[i] == "\n":
                    line += 1
                if src[i] == "\\":
                    i += 2
                    continue
                if src[i] == '"':
                    i += 1
                    closed = True
                    break
                i += 1
            if not closed:
                errors.append(f"Unclosed string literal starting at line {start_line}")
            code_chars.append(" ")
            continue

        # Char / byte-char literal vs lifetime
        if ch == "'" or (
            ch == "b"
            and i + 1 < n
            and src[i + 1] == "'"
            and not (i > 0 and (src[i - 1].isalnum() or src[i - 1] == "_"))
        ):
            q = i + 1 if ch == "b" else i
            if q + 1 < n:
                if src[q + 1] == "\\":
                    j = q + 2
                    if j < n:
                        j += 1
                    while j < n and src[j] != "'" and src[j] != "\n":
                        j += 1
                    if j < n and src[j] == "'":
                        i = j + 1
                        code_chars.append(" ")
                        continue
                elif q + 2 < n and src[q + 2] == "'" and src[q + 1] != "'":
                    i = q + 3
                    code_chars.append(" ")
                    continue
            code_chars.append(ch)
            i += 1
            continue

        if ch in pairs:
            stack.append((ch, line))
        elif ch in closing:
            if not stack:
                errors.append(f"Unexpected closing '{ch}' at line {line}")
            else:
                top, top_line = stack.pop()
                if pairs[top] != ch:
                    errors.append(
                        f"Mismatched '{top}' (line {top_line}) closed by '{ch}' (line {line})"
                    )

        code_chars.append(ch)
        i += 1

    for top, top_line in stack:
        errors.append(f"Unclosed '{top}' opened at line {top_line}")
    return "".join(code_chars), errors


def find_mutex_guard_across_await(code_only: str):
    """Detect `let guard = ...lock().unwrap();` bindings held across `.await` in the same async frame."""
    violations = []
    depth = 0
    # Stack of (frame_depth, [(var_name, guard_depth, start_line)]) for each async fn / async block
    async_frames = []
    pending_async = False
    token_re = re.compile(
        r"\basync\b(?:\s+(?:unsafe\s+)?fn\b|\s+move\b)?|\{|\}|\.await\b|\bdrop\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*\)"
    )

    for lineno, line in enumerate(code_only.splitlines(), start=1):
        for m in token_re.finditer(line):
            tok = m.group(0)
            if tok.startswith("async"):
                pending_async = True
            elif tok == "{":
                depth += 1
                if pending_async:
                    async_frames.append((depth, []))
                    pending_async = False
            elif tok == "}":
                if async_frames and depth == async_frames[-1][0]:
                    async_frames.pop()
                elif async_frames:
                    async_frames[-1] = (
                        async_frames[-1][0],
                        [g for g in async_frames[-1][1] if g[1] < depth],
                    )
                depth -= 1
            elif tok.startswith("drop"):
                if async_frames:
                    dropped = m.group(1)
                    async_frames[-1] = (
                        async_frames[-1][0],
                        [g for g in async_frames[-1][1] if g[0] != dropped],
                    )
            elif tok == ".await":
                if async_frames:
                    for var_name, g_depth, g_line in async_frames[-1][1]:
                        if depth >= g_depth:
                            violations.append(
                                f"line {lineno}: `.await` while MutexGuard `{var_name}` from line {g_line} may still be held"
                            )

        if ";" in line:
            # Clear pending_async on semicolon (e.g. trait method signature) before `{`
            if "{" not in line:
                pending_async = False

        if async_frames:
            guard_m = re.search(
                r"\blet\s+(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*[^;]*\.lock\(\)\s*(?:\.\s*(?:unwrap|expect)\s*\([^()]*\))?\s*;",
                line,
            )
            if guard_m:
                var_name = guard_m.group(1)
                async_frames[-1][1].append((var_name, depth, lineno))

    return violations


def extract_brace_block(code_only: str, open_brace_idx: int) -> str:
    depth = 0
    for idx in range(open_brace_idx, len(code_only)):
        ch = code_only[idx]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return code_only[open_brace_idx : idx + 1]
    raise AssertionError(f"Unclosed '{{' at index {open_brace_idx}")


class TestOnlineKbContract(unittest.TestCase):
    def test_online_kb_files_exist(self):
        required = ONLINE_KB_RUST_FILES + [
            "static/zalo/ai-autoreply.js",
            "tests/ralo_kho_online_ui_test.cjs",
            "mau-kho-online/sp.html",
            "mau-kho-online/sp.md",
            "mau-kho-online/mau2-wordpress-sp.html",
        ]
        for rel in required:
            self.assertTrue((ROOT / rel).is_file(), f"Thiếu tệp bắt buộc của kho online: {rel}")

    def test_rust_static_sanity_and_rust2024_and_mutex_await(self):
        for rel in ONLINE_KB_RUST_FILES:
            path = ROOT / rel
            self.assertTrue(path.is_file(), f"Thiếu {rel}")
            raw = path.read_text(encoding="utf-8")
            code_only, errors = scan_rust_tokens(raw)
            self.assertEqual(errors, [], f"Lỗi ngoặc/chuỗi Rust trong {rel}: {errors}")
            self.assertNotIn("Result::filter", code_only, f"{rel} không được dùng Result::filter")
            self.assertIsNone(
                re.search(r"\b(?:let\s+(?:mut\s+)?gen|fn\s+gen)\b", code_only),
                f"{rel} dùng từ khoá `gen` (cấm trong Rust edition 2024)",
            )
            for forbidden_path in ("/opt/claude-c2a", "/Users/", "/home/"):
                self.assertNotIn(
                    forbidden_path,
                    raw,
                    f"{rel} chứa đường dẫn tuyệt đối của máy chủ: {forbidden_path}",
                )
            violations = find_mutex_guard_across_await(code_only)
            self.assertEqual(
                violations,
                [],
                f"{rel} có nguy cơ giữ MutexGuard qua .await: {violations}",
            )

        sync_src = (ROOT / "src" / "ai" / "online_sync.rs").read_text(encoding="utf-8")
        sync_code, _ = scan_rust_tokens(sync_src)
        self.assertNotIn("std::sync::Mutex", sync_code, "online_sync.rs không được dùng std::sync::Mutex")
        self.assertNotIn("MutexGuard", sync_code, "online_sync.rs không được giữ MutexGuard")

        for rel in ONLINE_KB_RUST_FILES:
            raw = (ROOT / rel).read_text(encoding="utf-8")
            code_only, _ = scan_rust_tokens(raw)
            for m in re.finditer(r"\bDocMeta\s*\{", code_only):
                block = extract_brace_block(code_only, m.end() - 1)
                self.assertIsNotNone(
                    re.search(r"\btitle\s*:", block),
                    f"{rel} có DocMeta {{ ... }} thiếu trường `title:`",
                )

    def test_no_site_specific_hardcoding_in_production_rust(self):
        forbidden_ci = ("kinhbac", "tuya-228", "959.000", "pocketbase", "everon", "estmc-27011")
        for rel in PRODUCTION_ONLINE_FILES:
            raw = (ROOT / rel).read_text(encoding="utf-8")
            lower = raw.lower()
            for pat in forbidden_ci:
                self.assertNotIn(
                    pat,
                    lower,
                    f"Tệp production {rel} không được hardcode mẫu trang web: {pat}",
                )
            self.assertNotIn(
                '"/sp/"',
                raw,
                f"Tệp production {rel} không được hardcode đường dẫn \"/sp/\"",
            )

    def test_cargo_toml_intact_and_no_changes_in_src_calls(self):
        cargo_toml = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
        for expected in ('name = "zalo-rs"', 'edition = "2024"', "reqwest =", "axum =", "tokio =", "serde_json ="):
            self.assertIn(expected, cargo_toml, f"Cargo.toml thiếu cấu hình cốt lõi: {expected}")
        for forbidden_crate in ("scraper", "dom_smoothie", "html2md", "lol_html", "quick-xml", "readability"):
            self.assertNotIn(
                forbidden_crate,
                cargo_toml,
                f"Cargo.toml không được thêm crate lạ: {forbidden_crate}",
            )

        if not (ROOT / ".git").exists():
            self.skipTest("Không có thư mục .git")

        cargo_status = subprocess.run(
            ["git", "-C", str(ROOT), "status", "--porcelain", "--", "Cargo.toml", "Cargo.lock"],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(
            cargo_status.stdout.strip(),
            "",
            f"Cargo.toml / Cargo.lock không được thay đổi: {cargo_status.stdout}",
        )

        calls_status = subprocess.run(
            ["git", "-C", str(ROOT), "status", "--porcelain", "--", "src/calls/"],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(
            calls_status.stdout.strip(),
            "",
            f"Không được có thay đổi chưa commit trong src/calls/: {calls_status.stdout}",
        )

    def test_online_kb_contract_wiring_and_luat_bo_ten(self):
        ai_mod = (ROOT / "src" / "ai" / "mod.rs").read_text(encoding="utf-8")
        for token in ("pub mod online_convert;", "pub mod online_sync;", "mod online_tests;"):
            self.assertIn(token, ai_mod, f"src/ai/mod.rs thiếu {token}")

        kb_src = (ROOT / "src" / "ai" / "kb.rs").read_text(encoding="utf-8")
        for token in (
            "MAX_ONLINE_DOCS_PER_CATEGORY",
            "MAX_ONLINE_DOC_BYTES",
            "MAX_ONLINE_TOTAL_BYTES",
            "OnlineAdapter",
            "validate_online_url",
            "commit_online_sync",
        ):
            self.assertIn(token, kb_src, f"src/ai/kb.rs thiếu {token}")

        kb_code, _ = scan_rust_tokens(kb_src)
        drop_m = re.search(r"\bimpl\s+Drop\s+for\s+OnlineSyncGuard\s*\{", kb_code)
        self.assertIsNotNone(drop_m, "src/ai/kb.rs thiếu impl Drop for OnlineSyncGuard")
        drop_block = extract_brace_block(kb_code, drop_m.end() - 1)
        self.assertIsNone(
            re.search(r"\.\s*unwrap\s*\(", drop_block),
            "impl Drop for OnlineSyncGuard trong src/ai/kb.rs không được gọi .unwrap()",
        )

        online_tests_src = (ROOT / "src" / "ai" / "online_tests.rs").read_text(encoding="utf-8")
        self.assertIn(
            "mau-kho-online/mau2-wordpress-sp.html",
            online_tests_src,
            "src/ai/online_tests.rs phải tham chiếu mau-kho-online/mau2-wordpress-sp.html",
        )

        sync_src = (ROOT / "src" / "ai" / "online_sync.rs").read_text(encoding="utf-8")
        for token in (
            "MAX_ONLINE_DOCS_PER_CATEGORY",
            "validate_online_url",
            "sync_online_category",
            "run_scheduled_online_syncs",
        ):
            self.assertIn(token, sync_src, f"src/ai/online_sync.rs thiếu {token}")

        net_guard_src = (ROOT / "src" / "net_guard.rs").read_text(encoding="utf-8")
        self.assertIn("pub fn validate_online_url", net_guard_src)
        self.assertIn("pub fn build_online_client", net_guard_src)

        rest_src = (ROOT / "src" / "rest.rs").read_text(encoding="utf-8")
        self.assertIn("/api/ai/kb/categories/{id}/sync", rest_src)
        self.assertIn("start_kb_online_sync_worker", rest_src)

        api_src = (ROOT / "src" / "rest" / "ai_autoreply_api.rs").read_text(encoding="utf-8")
        for token in ("sync_online_category", "online_status", "validate_online_url", "read_doc_preview"):
            self.assertIn(token, api_src, f"src/rest/ai_autoreply_api.rs thiếu {token}")

        login_src = (ROOT / "src" / "rest" / "zalo_login.rs").read_text(encoding="utf-8")
        self.assertIn("start_kb_online_sync_worker", login_src)
        self.assertIn("run_scheduled_online_syncs", login_src)

        reg_src = (ROOT / "src" / "rest" / "account_registry.rs").read_text(encoding="utf-8")
        self.assertIn("/api/ai/kb", reg_src)

        # LUAT-BO-TEN.md: no "zalo" (case-insensitive) in new online KB Rust files
        for rel in BO_TEN_CLEAN_FILES:
            raw = (ROOT / rel).read_text(encoding="utf-8")
            self.assertIsNone(
                re.search(r"zalo", raw, flags=re.IGNORECASE),
                f"Vi phạm LUAT-BO-TEN.md: {rel} vẫn còn chứa chữ bị cấm",
            )


if __name__ == "__main__":
    unittest.main()
