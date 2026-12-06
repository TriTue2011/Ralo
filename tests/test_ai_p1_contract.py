import re
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def strip_rust_comments_and_tests(src: str) -> str:
    main_part = src.split("#[cfg(test)]", 1)[0]
    no_block = re.sub(r"/\*[\s\S]*?\*/", " ", main_part)
    return re.sub(r"//.*", "", no_block)


class TestAiP1Contract(unittest.TestCase):
    def test_addon_config_enables_homeassistant_api(self):
        cfg = (ROOT / "addon" / "zalo-rs" / "config.yaml").read_text(encoding="utf-8")
        self.assertRegex(cfg, r"(?m)^homeassistant_api:\s*true\s*$")

    def test_net_guard_ssrf_controls(self):
        path = ROOT / "src" / "net_guard.rs"
        self.assertTrue(path.is_file(), "Thiếu src/net_guard.rs")
        src = path.read_text(encoding="utf-8")
        for token in ("allowed_ip", "validate_ai_url", "SafeDns", "read_response_capped", "metadata.google.internal"):
            self.assertIn(token, src, f"Thiếu {token} trong src/net_guard.rs")
        self.assertTrue(
            "169.254" in src or "is_link_local" in src,
            "src/net_guard.rs phải chặn dải link-local 169.254.0.0/16 / is_link_local",
        )

    def test_ai_modules_and_rest_security_contracts(self):
        files = {
            "mod": ROOT / "src" / "ai" / "mod.rs",
            "openai": ROOT / "src" / "ai" / "openai.rs",
            "ha": ROOT / "src" / "ai" / "ha.rs",
            "api": ROOT / "src" / "rest" / "ai_api.rs",
            "tests": ROOT / "src" / "rest" / "ai_tests.rs",
        }
        texts = {}
        for key, path in files.items():
            self.assertTrue(path.is_file(), f"Thiếu {path.relative_to(ROOT)}")
            texts[key] = path.read_text(encoding="utf-8")

        combined_storage = texts["mod"] + "\n" + texts["api"]
        for token in ("ai.json", "ai_secrets.json", "write_private_atomic"):
            self.assertIn(token, combined_storage, f"Thiếu {token} trong lớp lưu trữ AI")

        combined_ha = texts["mod"] + "\n" + texts["ha"] + "\n" + texts["api"]
        for token in (
            "ha_agent_khong_an_toan",
            "conversation.home_assistant",
            "action_done",
            "SUPERVISOR_TOKEN",
            "http://supervisor/core",
        ):
            self.assertIn(token, combined_ha, f"Thiếu mốc an toàn HA: {token}")

        combined_prompt = texts["mod"] + "\n" + texts["openai"] + "\n" + texts["ha"] + "\n" + texts["api"]
        self.assertIn("tin_den", combined_prompt, "Thiếu tách vai JSON tin_den chống tiêm lệnh")

        openai_prod = strip_rust_comments_and_tests(texts["openai"])
        self.assertTrue(
            "/v1/chat/completions" in texts["openai"] or "/chat/completions" in texts["openai"],
            "src/ai/openai.rs phải dùng đường dẫn chat completions",
        )
        self.assertIsNone(
            re.search(r'"(?:tools|tool_choice|functions)"', openai_prod),
            "src/ai/openai.rs không được gửi tools/tool_choice/functions tới model",
        )

        combined_api_and_tests = texts["api"] + "\n" + texts["tests"]
        self.assertIn("account_khong_khop", combined_api_and_tests, "Thiếu kiểm tra account_khong_khop")

    def test_account_registry_scopes_ai_suggest(self):
        src = (ROOT / "src" / "rest" / "account_registry.rs").read_text(encoding="utf-8")
        m = re.search(r"let\s+scoped\s*=([\s\S]*?);", src)
        self.assertIsNotNone(m, "Không tìm thấy khai báo scoped trong src/rest/account_registry.rs")
        self.assertIn("/api/ai/suggest", m.group(1), "/api/ai/suggest phải nằm trong danh sách scoped")

    def test_webui_and_frontend_wiring(self):
        webui_src = (ROOT / "src" / "rest" / "webui.rs").read_text(encoding="utf-8")
        self.assertIn("/ui/ai-settings.js", webui_src)
        self.assertIn("/ui/ai-chat.js", webui_src)

        html_src = (ROOT / "static" / "zalo" / "index.html").read_text(encoding="utf-8")
        scripts = re.findall(r"<script\b([^>]*)>([\s\S]*?)</script>", html_src, flags=re.IGNORECASE)
        self.assertTrue(any("/ui/ai-settings.js" in attrs for attrs, _ in scripts), "index.html thiếu script /ui/ai-settings.js")
        self.assertTrue(any("/ui/ai-chat.js" in attrs for attrs, _ in scripts), "index.html thiếu script /ui/ai-chat.js")
        for attrs, body in scripts:
            self.assertRegex(attrs, r"\bsrc\s*=", f"Không được dùng inline <script> trong index.html: {attrs!r}")
            self.assertEqual(body.strip(), "", f"Thẻ <script src=...> không được chứa mã inline: {attrs!r}")

        app_src = (ROOT / "static" / "zalo" / "app.js").read_text(encoding="utf-8")
        for token in ("btn-features", "btn-ai-assist", "setAi", "openFeaturesMenu", "fillComposerDraft"):
            self.assertIn(token, app_src, f"static/zalo/app.js thiếu đấu nối {token}")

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


if __name__ == "__main__":
    unittest.main()
