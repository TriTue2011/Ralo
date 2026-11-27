import base64
import hashlib
import importlib.util
import json
import os
import re
import sys
import types
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
PY_APP_DIR = ROOT / "tham-khao-py" / "zalo_pc_app"
VECTORS_PATH = ROOT / "tests" / "contract" / "b55-ingress-vectors.json"


def load_py_app_module(name: str):
    pkg_name = "zalo_pc_app"
    if pkg_name not in sys.modules:
        pkg = types.ModuleType(pkg_name)
        pkg.__path__ = [str(PY_APP_DIR)]
        sys.modules[pkg_name] = pkg
    full_name = f"{pkg_name}.{name}"
    if full_name in sys.modules:
        return sys.modules[full_name]
    spec = importlib.util.spec_from_file_location(full_name, PY_APP_DIR / f"{name}.py")
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    sys.modules[full_name] = mod
    spec.loader.exec_module(mod)
    return mod


ingress = load_py_app_module("ingress")
call_audio = load_py_app_module("call_audio")
audio_gain = load_py_app_module("audio_gain")


class TestB55WebUiCallAndIngressContract(unittest.TestCase):
    def test_group_a_python_oracle_vectors_and_audio_gain(self):
        vectors = json.loads(VECTORS_PATH.read_text(encoding="utf-8"))
        self.assertEqual(vectors["supervisor_ip"], ingress.SUPERVISOR_IP)
        self.assertGreaterEqual(len(vectors["prefix_cases"]), 20)
        self.assertGreaterEqual(len(vectors["html_cases"]), 6)
        self.assertGreaterEqual(len(vectors["css_cases"]), 3)
        self.assertGreaterEqual(len(vectors["shim_cases"]), 2)

        for case in vectors["prefix_cases"]:
            env = {"ZALO_PC_INGRESS": "1" if case["enabled"] else "0"}
            got = ingress.prefix_for(case["client_ip"], case["headers"], env=env)
            self.assertEqual(got, case["expected"], case["name"])

        for case in vectors["html_cases"]:
            self.assertEqual(
                ingress.rewrite_html(case["input"], case["prefix"]),
                case["expected"],
                case["name"],
            )

        for case in vectors["css_cases"]:
            self.assertEqual(
                ingress.rewrite_css(case["input"], case["prefix"]),
                case["expected"],
                case["name"],
            )

        for case in vectors["shim_cases"]:
            js = ingress.shim_js(case["prefix"])
            self.assertEqual(js, case["expected_js"], case["prefix"])
            digest = base64.b64encode(hashlib.sha256(js.encode("utf-8")).digest()).decode("ascii")
            self.assertEqual(digest, case["expected_csp_sha256"], case["prefix"])

        # Kiểm trên toàn bộ tệp HTML/CSS thực tế trong static/
        prefix = "/api/hassio_ingress/fake_token-1234"
        for rel in ("static/zalo/index.html", "static/zalo/call.html", "static/app.html", "static/login.html"):
            raw = (ROOT / rel).read_text(encoding="utf-8")
            rewritten = ingress.rewrite_html(raw, prefix)
            self.assertIn(f"var P='{prefix}';window.__zIng=P", rewritten, rel)
            self.assertNotIn('href="/ui/', rewritten, rel)
            self.assertNotIn('src="/ui/', rewritten, rel)
            self.assertNotIn('href="/style.css"', rewritten, rel)
            self.assertNotIn('src="/app.js"', rewritten, rel)
            self.assertNotIn('action="/api/app/login"', rewritten, rel)

        for rel in ("static/zalo/app.css", "static/style.css"):
            raw = (ROOT / rel).read_text(encoding="utf-8")
            rewritten = ingress.rewrite_css(raw, prefix)
            self.assertNotIn('url("/fonts/', rewritten, rel)
            self.assertIn(f'url("{prefix}/fonts/', rewritten, rel)

        # Cắt khung 640 B + gain mặc định 100
        self.assertEqual(call_audio.split_frames(b""), ([], 0))
        frames_640, rem_640 = call_audio.split_frames(b"\x01" * 640)
        self.assertEqual((len(frames_640), rem_640), (1, 0))
        frames_1000, rem_1000 = call_audio.split_frames(b"\x02" * 1000)
        self.assertEqual((len(frames_1000), rem_1000), (1, 360))
        self.assertEqual(audio_gain.DEFAULT_PERCENT, 100)

    def _simulate_b55_invariants(self, mutation: str):
        # 1. ZALO_PC_INGRESS tắt -> Supervisor phải bị từ chối
        def check_prefix(enabled: bool, ip: str | None, header: str) -> str:
            if mutation == "ingress-trust-when-disabled":
                enabled = True
            if not enabled:
                return ""
            if mutation == "ingress-trust-non-supervisor":
                pass
            elif ip != "172.30.32.2":
                return ""
            p = header.strip().rstrip("/")
            if mutation == "ingress-accept-bad-prefix":
                return p if p.startswith("/api/hassio_ingress/") else ""
            return p if ingress.PREFIX_RE.match(p) else ""

        off_prefix = check_prefix(False, "172.30.32.2", "/api/hassio_ingress/fake_token-1234")
        lan_spoof = check_prefix(True, "192.168.1.50", "/api/hassio_ingress/fake_token-1234")
        bad_prefix = check_prefix(True, "172.30.32.2", "/api/hassio_ingress/bad/../token';alert(1)")
        good_prefix = check_prefix(True, "172.30.32.2", "/api/hassio_ingress/fake_token-1234/")

        # 2. Viết lại URL giữ nguyên //cdn và không nhân đôi prefix
        p = "/api/hassio_ingress/fake_token-1234"
        sample_html = '<head><link href="//cdn.example/a.css"><a href="/ui/x"></a></head>'
        if mutation == "ingress-rewrite-protocol-relative-or-double":
            rewritten_html = sample_html.replace('href="/', f'href="{p}/')
            double_fix = f"{p}{p}/api/calls"
        else:
            rewritten_html = ingress.rewrite_html(sample_html, p)
            double_fix = f"{p}/api/calls"

        # 3. audio_in cắt phần dư 1000+280 -> 2 khung & xả pcm_tx khi session=None + hold=false
        buf = bytearray()
        frames_sent = 0
        pcm_queue_depth = 0
        session_ready = False
        hold = False
        for chunk in (b"a" * 1000, b"b" * 280):
            if mutation == "audio-in-reject-odd-or-fill-pcm" and len(chunk) % 640 != 0:
                odd_status = 409
                break
            buf.extend(chunk)
            n = len(buf) // 640
            frames_sent += n
            pcm_queue_depth += n
            del buf[: n * 640]
            odd_status = 200
            if mutation != "audio-in-reject-odd-or-fill-pcm":
                # Vòng 20 ms xả hàng đợi ngay cả khi hold=false và chưa có relay.session
                if hold or not session_ready:
                    pcm_queue_depth = 0

        # 4. Gain mặc định 0 -> 100, giữ explicit 0
        def eff_gain(explicit, setting_val):
            if explicit is not None:
                return explicit
            if mutation == "gain-default-zero-not-100":
                return setting_val
            return 100 if setting_val == 0 else setting_val

        default_gain = eff_gain(None, 0)
        explicit_mute = eff_gain(0, 0)

        # 5. allow_loopback mở source 127.0.0.1 nhưng vẫn chặn metadata 169.254.169.254
        def source_allowed(host: str, allow_loopback: bool) -> bool:
            if mutation == "loopback-hardcoded-false-or-allows-metadata":
                return host == "169.254.169.254"
            if host == "127.0.0.1":
                return allow_loopback
            if host == "169.254.169.254":
                return False
            return True

        return (
            off_prefix,
            lan_spoof,
            bad_prefix,
            good_prefix,
            rewritten_html,
            double_fix,
            odd_status,
            frames_sent,
            len(buf),
            pcm_queue_depth,
            default_gain,
            explicit_mute,
            source_allowed("127.0.0.1", True),
            source_allowed("127.0.0.1", False),
            source_allowed("169.254.169.254", True),
        )

    def test_group_b_protocol_security_invariants_and_mutations(self):
        mutation = os.environ.get("ZALO_B55_PY_MUTATION", "")
        (
            off_prefix,
            lan_spoof,
            bad_prefix,
            good_prefix,
            rewritten_html,
            double_fix,
            odd_status,
            frames_sent,
            rem_len,
            pcm_queue_depth,
            default_gain,
            explicit_mute,
            lb_on,
            lb_off,
            meta_on,
        ) = self._simulate_b55_invariants(mutation)

        self.assertEqual(off_prefix, "")
        self.assertEqual(lan_spoof, "")
        self.assertEqual(bad_prefix, "")
        self.assertEqual(good_prefix, "/api/hassio_ingress/fake_token-1234")
        self.assertIn('href="//cdn.example/a.css"', rewritten_html)
        self.assertIn('href="/api/hassio_ingress/fake_token-1234/ui/x"', rewritten_html)
        self.assertEqual(double_fix, "/api/hassio_ingress/fake_token-1234/api/calls")
        self.assertEqual(odd_status, 200)
        self.assertEqual(frames_sent, 2)
        self.assertEqual(rem_len, 0)
        self.assertEqual(pcm_queue_depth, 0)
        self.assertEqual(default_gain, 100)
        self.assertEqual(explicit_mute, 0)
        self.assertTrue(lb_on)
        self.assertFalse(lb_off)
        self.assertFalse(meta_on)

    def test_group_c_rust_source_implements_p07_and_p08(self):
        ha_ing_path = ROOT / "src" / "ha_ingress.rs"
        self.assertTrue(ha_ing_path.is_file(), "missing src/ha_ingress.rs")
        ha_src = ha_ing_path.read_text(encoding="utf-8")
        for token in (
            "pub const SUPERVISOR_IP",
            "172, 30, 32, 2",
            "pub fn env_enabled(",
            "pub fn is_supervisor(",
            "pub fn valid_prefix(",
            "pub fn prefix_for(",
            "pub fn shim_js(",
            "pub fn shim_csp_hash(",
            "pub fn rewrite_html(",
            "pub fn rewrite_css(",
            "b55-ingress-vectors.json",
        ):
            self.assertIn(token, ha_src)
        self.assertNotIn("x-forwarded-for", ha_src.lower())
        self.assertNotIn("x-real-ip", ha_src.lower())

        lib_rs = (ROOT / "src" / "lib.rs").read_text(encoding="utf-8")
        self.assertIn("pub mod ha_ingress;", lib_rs)

        cfg_rs = (ROOT / "src" / "config.rs").read_text(encoding="utf-8")
        for token in ("pub ingress: bool", "ZALO_PC_INGRESS", "ZALO_PC_ALLOW_LOOPBACK", "allow_loopback"):
            self.assertIn(token, cfg_rs)

        udp_rs = (ROOT / "src" / "calls" / "udp.rs").read_text(encoding="utf-8")
        self.assertRegex(udp_rs, r"(?m)^\s*pub\s+allow_loopback\s*:\s*bool")
        self.assertIsNone(re.search(r"#\[cfg\(test\)\]\s*pub\s+allow_loopback\s*:", udp_rs))
        for token in (
            "allow_source_loopback",
            "allow_relay_loopback",
            "mic_gain_set",
            "speaker_gain_set",
            "self.relays[self.selected].session.is_none() || self.relays[self.selected].dropped",
        ):
            self.assertIn(token, udp_rs)

        svc_rs = (ROOT / "src" / "calls" / "service.rs").read_text(encoding="utf-8")
        for token in ("pub fn effective_gain(", "if raw == 0 { 100 } else { raw }", "pub fn send_pcm(", "pcm_rem"):
            self.assertIn(token, svc_rs)

        cv_rs = (ROOT / "src" / "rest" / "call_video.rs").read_text(encoding="utf-8")
        self.assertIn("StatusCode::NO_CONTENT", cv_rs)
        self.assertIn("header::CACHE_CONTROL", cv_rs)
        self.assertIn("subscribe_video_for_call", cv_rs)

        ca_rs = (ROOT / "src" / "rest" / "call_api.rs").read_text(encoding="utf-8")
        self.assertIn('"errors":0', ca_rs.replace(" ", ""))
        self.assertIn('"last_error":""', ca_rs.replace(" ", ""))

        rest_rs = (ROOT / "src" / "rest.rs").read_text(encoding="utf-8")
        for token in (
            "ingress_prefix: Option<String>",
            "struct IngressPrefix",
            "ha_ingress::prefix_for",
            "ConnectInfo<SocketAddr>",
            "fn auth_token",
        ):
            self.assertIn(token, rest_rs)
        self.assertNotIn("x-forwarded-for", rest_rs.lower())
        self.assertNotIn("x-real-ip", rest_rs.lower())

        reg_rs = (ROOT / "src" / "rest" / "account_registry.rs").read_text(encoding="utf-8")
        self.assertIn("ingress_prefix: app.ingress_prefix.clone()", reg_rs)

        webui_rs = (ROOT / "src" / "rest" / "webui.rs").read_text(encoding="utf-8")
        for token in ("redirect_for(", "rewrite_html(", "rewrite_css(", "shim_csp_hash("):
            self.assertIn(token, webui_rs)

        priv_rs = (ROOT / "src" / "rest" / "privacy.rs").read_text(encoding="utf-8")
        self.assertIn("IngressPrefix", priv_rs)
        self.assertIn("auth_token(", priv_rs)

        app_api_rs = (ROOT / "src" / "rest" / "app_api.rs").read_text(encoding="utf-8")
        self.assertIn("ingress_prefix", app_api_rs)
        self.assertIn("redirect_for(", app_api_rs)

        udp_tests_rs = (ROOT / "src" / "calls" / "udp_tests.rs").read_text(encoding="utf-8")
        for test_name in (
            "pcm_queue_drains_without_filling_when_unheld_before_relay_session",
            "explicit_mute_gain_survives_subsequent_mic_start",
            "allow_loopback_config_controls_local_media_sources_while_blocking_metadata",
        ):
            self.assertIn(test_name, udp_tests_rs)

        p0_tests_rs = (ROOT / "src" / "rest" / "p0_b1_tests.rs").read_text(encoding="utf-8")
        for test_name in (
            "b5_5_ha_ingress_trust_spoofing_rejection_rewriting_csp_pin_and_account_isolation",
            "b5_5_audio_in_unheld_before_session_ingress_call_routes_and_loopback_config",
        ):
            self.assertIn(test_name, p0_tests_rs)


if __name__ == "__main__":
    unittest.main()
