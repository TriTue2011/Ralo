import re
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]

AI_PER_ACCOUNT_RUST_FILES = [
    "src/ai/mod.rs",
    "src/rest.rs",
    "src/rest/account_registry.rs",
    "src/rest/zalo_login.rs",
    "src/rest/ai_api.rs",
    "src/rest/ai_autoreply_api.rs",
    "src/rest/ai_tests.rs",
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
                    errors.append(f"Mismatched '{top}' (line {top_line}) closed by '{ch}' (line {line})")

        code_chars.append(ch)
        i += 1

    for top, top_line in stack:
        errors.append(f"Unclosed '{top}' opened at line {top_line}")
    return "".join(code_chars), errors


class TestAiPerAccountContract(unittest.TestCase):
    def test_rest_rs_no_global_ai_store(self):
        raw = (ROOT / "src" / "rest.rs").read_text(encoding="utf-8")
        code_only, errors = scan_rust_tokens(raw)
        self.assertEqual(errors, [], f"Lỗi ngoặc/chuỗi Rust trong src/rest.rs: {errors}")
        self.assertNotIn("AiStore::new", code_only, "src/rest.rs không được khởi tạo AiStore::new dùng chung")
        self.assertNotIn("ai:Arc<crate::ai::AiStore>", code_only, "App không được giữ field ai dùng chung")
        self.assertNotIn("ai: Arc<crate::ai::AiStore>", code_only, "App không được giữ field ai dùng chung")
        self.assertIsNone(
            re.search(r"\bai\s*:\s*Arc\s*<\s*(?:crate::ai::)?AiStore\s*>", code_only),
            "src/rest.rs không được khai báo field ai: Arc<...AiStore> trên App",
        )

    def test_account_registry_scopes_ai_routes(self):
        raw = (ROOT / "src" / "rest" / "account_registry.rs").read_text(encoding="utf-8")
        code_only, errors = scan_rust_tokens(raw)
        self.assertEqual(errors, [], f"Lỗi ngoặc/chuỗi Rust trong account_registry.rs: {errors}")

        m_scoped = re.search(r"let\s+scoped\s*=([\s\S]*?);", raw)
        self.assertIsNotNone(m_scoped, "Không tìm thấy `let scoped = ...;` trong account_registry.rs")
        scoped_block = m_scoped.group(1)
        for route in (
            "/api/ai/sources",
            "/api/ai/default",
            "/api/ai/pin",
            "/api/ai/models",
            "/api/ai/test",
            "/api/ai/suggest",
            "/api/ai/autoreply",
            "/api/ai/kb",
        ):
            self.assertIn(route, scoped_block, f"scoped thiếu route AI theo tài khoản: {route}")

        m_scoped_app = re.search(r"let\s+scoped_app\s*=([\s\S]*?);", raw)
        self.assertIsNotNone(m_scoped_app, "Không tìm thấy `let scoped_app = ...;` trong account_registry.rs")
        self.assertNotIn("app.ai", m_scoped_app.group(1), "scoped_app không được sao chép app.ai")
        self.assertIsNone(re.search(r"\bai\s*:", m_scoped_app.group(1)), "scoped_app không được gán field ai")
        self.assertIsNone(re.search(r"\bapp\.ai\b", code_only), "account_registry.rs không được tham chiếu app.ai")

    def test_zalo_login_opens_per_account_ai_store(self):
        raw = (ROOT / "src" / "rest" / "zalo_login.rs").read_text(encoding="utf-8")
        code_only, errors = scan_rust_tokens(raw)
        self.assertEqual(errors, [], f"Lỗi ngoặc/chuỗi Rust trong zalo_login.rs: {errors}")

        m_load = re.search(r"fn\s+load\b([\s\S]*?)fn\s+start_receiving\b", code_only)
        self.assertIsNotNone(m_load, "Không tìm thấy AccountRuntime::load trong zalo_login.rs")
        self.assertIn("AiStore::open_for_account", m_load.group(1), "AccountRuntime::load phải gọi AiStore::open_for_account")

        m_sibling = re.search(r"fn\s+sibling\b([\s\S]*?)fn\s+uid\b", code_only)
        self.assertIsNotNone(m_sibling, "Không tìm thấy AccountRuntime::sibling trong zalo_login.rs")
        self.assertIn(
            "AiStore::mark_account_initialized",
            m_sibling.group(1),
            "AccountRuntime::sibling phải gọi AiStore::mark_account_initialized",
        )

    def test_ai_handlers_use_zalo_ai(self):
        for rel in ("src/rest/ai_api.rs", "src/rest/ai_autoreply_api.rs"):
            raw = (ROOT / rel).read_text(encoding="utf-8")
            code_only, errors = scan_rust_tokens(raw)
            self.assertEqual(errors, [], f"Lỗi ngoặc/chuỗi Rust trong {rel}: {errors}")
            self.assertIsNone(re.search(r"\bapp\.ai\b", code_only), f"{rel} không được dùng app.ai")
            self.assertIn("app.zalo.ai", code_only, f"{rel} phải dùng app.zalo.ai")

    def test_ai_mod_per_account_store_and_migration_guards(self):
        raw = (ROOT / "src" / "ai" / "mod.rs").read_text(encoding="utf-8")
        code_only, errors = scan_rust_tokens(raw)
        self.assertEqual(errors, [], f"Lỗi ngoặc/chuỗi Rust trong src/ai/mod.rs: {errors}")
        for token in (
            "open_for_account",
            "mark_account_initialized",
            "AI_MIGRATED_MARKER",
            "symlink_metadata",
            "write_private_atomic",
        ):
            self.assertIn(token, code_only, f"src/ai/mod.rs thiếu {token}")

    def test_ui_marks_set_ai_data_account(self):
        ui_src = (ROOT / "static" / "zalo" / "ai-settings.js").read_text(encoding="utf-8")
        self.assertIn("data-account", ui_src, "static/zalo/ai-settings.js thiếu thuộc tính data-account trên #set-ai")

    def test_no_changes_in_src_calls(self):
        if not (ROOT / ".git").exists():
            self.skipTest("Không có thư mục .git")
        status = subprocess.run(
            ["git", "-C", str(ROOT), "status", "--porcelain", "--", "src/calls/"],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(status.stdout.strip(), "", f"Không được thay đổi src/calls/: {status.stdout}")

        has_main = subprocess.run(
            ["git", "-C", str(ROOT), "rev-parse", "--verify", "ralo/main"],
            capture_output=True,
            text=True,
        )
        if has_main.returncode == 0:
            diff = subprocess.run(
                ["git", "-C", str(ROOT), "diff", "--name-only", "ralo/main", "--", "src/calls/"],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertEqual(diff.stdout.strip(), "", f"Không được có diff trong src/calls/ so với ralo/main: {diff.stdout}")

    def test_rust_static_sanity_linter(self):
        forbidden_paths = (
            "/opt/" + "claude-c2a",
            "/Users" + "/",
            "/home" + "/",
        )
        for rel in AI_PER_ACCOUNT_RUST_FILES:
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
            for forbidden_path in forbidden_paths:
                self.assertNotIn(forbidden_path, raw, f"{rel} chứa đường dẫn tuyệt đối của máy chủ: {forbidden_path}")


if __name__ == "__main__":
    unittest.main()
