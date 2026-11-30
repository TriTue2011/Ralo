import importlib.util
import json
import os
import re
import sys
import tempfile
import time
import types
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
PY_APP_DIR = ROOT / "tham-khao-py" / "zalo_pc_app"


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


call_trace = load_py_app_module("call_trace")

WHITELIST_STAGES = (
    "incoming_request",
    "signal_rx",
    "answer_request",
    "answer_gate",
    "min_ring_wait",
    "ringring",
    "req11300",
    "relay_info",
    "media_start",
    "relay_selected",
    "relay_timeout",
    "answer11303",
    "answer_result",
    "answer_mode",
    "media_hold",
    "connect_wait",
    "first_media",
    "fallback",
    "media_error",
    "media_control",
    "hangup_request",
    "reject_request",
    "cancel_remote",
    "accepted_elsewhere",
    "busy",
    "supersede",
    "ring_timeout",
    "dead_media",
    "peer_answer",
    "answer_ack",
    "logendcall",
    "video_signal",
    "video_decode",
    "auto_rule_eval",
    "auto_answer_decision",
    "outgoing_request",
    "outgoing_11300",
    "outgoing_11301",
    "outgoing_result",
    "rest_call",
    "http_status",
    "error",
)

SAFE_REASONS = {
    "user_end",
    "user_rejected",
    "peer_ended",
    "peer_declined",
    "missed",
    "busy_rejected",
    "ring_timeout",
    "dead_media",
    "superseded_by_new_call",
    "session_ended",
    "server_rejected",
    "zalo_answer_-101",
    "no_incoming_call",
    "no_live_call",
    "group_call_unsupported",
    "upgrade_video_unsupported",
    "thieu_relay_info",
    "thieu_phien_media",
    "khong_chon_duoc_relay",
    "media_start_failed",
    "media_init_failed",
    "media_control_failed",
    "media_send_failed",
    "media_transport_chua_san_sang",
    "chua_nghe_may",
    "chua_co_media",
    "chua_dang_nhap",
    "chua_dang_nhap_app",
    "url_zalo_bi_chan",
    "loi_tin_hieu_zalo",
    "already_answered",
    "accepted_elsewhere",
    "cancel_remote",
    "relay_timeout",
    "connect_timeout",
    "timeout",
    "network",
    "duplicate",
    "stale_event",
    "privacy_locked",
    "json_khong_hop_le",
    "json_qua_lon",
    "json_phai_la_object",
    "am_thanh_qua_lon",
    "am_thanh_rong",
    "thieu_file",
    "call_id_exhausted",
    "khong_tao_duoc_khoa_media",
    "kho_nhan_tin_chua_san_sang",
    "token_khong_hop_le",
    "chua_co_hinh",
    "qua_nhieu_nguoi_xem",
    "nguoi_xem",
    "chup_mot_lan",
    "het_nguoi_xem",
    "khong_ro_tai_khoan",
    "account_khong_khop",
    "thieu_callee_id",
    "call_id_khong_hop_le",
    "loi_cau_hinh",
    "codec_khong_hop_le",
    "action_khong_hop_le",
    "target_khong_hop_le",
    "media_error",
    "error",
}


class SimCallTrace:
    """Bộ mô phỏng B6 CallTrace (khớp hợp đồng Rust note / _chung.log / sanitize)."""

    def __init__(self, data_dir: Path, mutation: str = ""):
        self.root = data_dir / "calltrace"
        self.root.mkdir(parents=True, exist_ok=True)
        self.mutation = mutation
        self.t0 = time.monotonic()

    @staticmethod
    def safe_stage(stage: str) -> str:
        return stage if stage in WHITELIST_STAGES else "update"

    @staticmethod
    def safe_reason(reason: str) -> str:
        return reason if reason in SAFE_REASONS else "loi_tin_hieu"

    @staticmethod
    def mask_middle(text: str) -> str:
        cleaned = re.sub(r"[\x00-\x1f\x7f]", "", str(text)).strip().replace(" ", "_")
        if not cleaned:
            return "-"
        n = len(cleaned)
        if n <= 4:
            return "***"
        if n <= 8:
            return cleaned[0] + "***" + cleaned[-1]
        return cleaned[:2] + "***" + cleaned[-2:]

    @staticmethod
    def safe_relay_addr(addr: str) -> str:
        raw = str(addr).strip()
        if not raw:
            return "-"
        if ":" not in raw:
            return "<local>"
        ip_part, port_part = raw.rsplit(":", 1)
        if not port_part.isdigit() or int(port_part) == 0:
            return "<local>"
        octets = ip_part.split(".")
        if len(octets) != 4 or not all(o.isdigit() and 0 <= int(o) <= 255 for o in octets):
            return "<local>"
        a, b = int(octets[0]), int(octets[1])
        if a in (0, 10, 127) or (a == 192 and b == 168) or (a == 172 and 16 <= b <= 31) or (a == 169 and b == 254):
            return "<local>"
        return raw

    def sanitize_detail(self, detail: str) -> str:
        if self.mutation == "disable-mask":
            return re.sub(r"[\r\n\t]+", " ", detail).strip()[:320]
        cleaned_ctrl = "".join(" " if ord(c) < 32 or ord(c) == 127 else c for c in detail)
        tokens = []
        safe_num_keys = {
            "call_id", "by_call_id", "replaced_call_id", "active_call_id", "requested_call_id",
            "code", "status", "http_status", "step", "ms", "wait_ms", "timeout_ms", "min_ring_ms",
            "relays", "backups", "count", "session_len", "call_type", "type_request", "answer_mode",
            "retry", "order", "index", "duration", "rx", "tx", "delay_s", "age_s", "from_id", "to_id",
            "nguoi_xem",
        }
        safe_meta_keys = {
            "has_key", "has_srtp", "srtp_mode", "srtp_wired", "key_src", "has_session", "has_token",
            "has_relay", "has_event_relay", "has_alloc_relay", "has_local_session", "has_peer_session",
            "has_codec", "has_rtp", "has_camera", "has_audio", "caller", "source", "role", "via",
            "ok", "already", "hold", "early", "sync", "async", "skipped", "aborted", "acquired",
            "connected", "available", "enabled", "accept", "rejected", "request_sent", "auto_mic",
            "peer_video", "local_camera", "on", "direction", "elapsed", "action", "target", "op",
            "from", "to", "after", "event", "act", "rule", "profile", "mode", "kind", "layer",
            "next_role", "signal", "outcome", "prev_status", "call_status", "current_status",
            "unsupported", "ignored", "parsed", "step_changed", "warning", "reason", "err",
        }
        relay_keys = {"relay", "rtp", "rtcp", "selected", "next_rtp", "addr", "server", "ip"}
        person_keys = {"peer", "caller_name", "phone", "phonenum", "name", "callee", "thread", "uid", "caller_id", "callee_id"}
        secret_words = ("srtp", "key", "token", "sess", "cookie", "zpw", "imei", "device", "secret", "pass", "auth", "bearer", "pin", "hash", "url", "msg", "content", "body", "text", "sig")

        def sanitize_bare(v: str) -> str:
            if v.lower() == "bearer":
                return "<an>"
            if "://" in v:
                return "<url>"
            if re.match(r"^\d+\.\d+\.\d+\.\d+:\d+$", v):
                return self.safe_relay_addr(v)
            if v in SAFE_REASONS:
                return v
            digits = v[1:] if v.startswith("+") else v
            if digits.isdigit() and len(digits) >= 12:
                return "<an>"
            if digits.isdigit() and 9 <= len(digits) <= 11:
                return self.mask_middle(v)
            if len(v) >= 32:
                return "<an>"
            if len(v) >= 16 and (any(ch in v for ch in "=+/") or (any(c.isalpha() for c in v) and any(c.isdigit() for c in v))):
                return "<an>"
            return v

        for tok in cleaned_ctrl.split():
            if "://" in tok:
                tokens.append("<url>")
            elif "=" in tok:
                k, v = tok.split("=", 1)
                low = k.lower()
                if low == "path":
                    p = v.split("?", 1)[0].split("#", 1)[0]
                    for prefix in ("/api/call/audio/out/", "/api/call/audio/tap/", "/api/call/audio/in/"):
                        if p.startswith(prefix):
                            p = prefix.rstrip("/")
                    tokens.append(f"{k}={p[:48] if p.startswith('/api/call') else '<path>'}")
                elif low in safe_num_keys:
                    tokens.append(f"{k}={v if len(v) <= 20 and re.match(r'^[0-9a-zA-Z_.>-]+$', v) else '<an>'}")
                elif low in safe_meta_keys:
                    tokens.append(f"{k}={v if v in SAFE_REASONS else sanitize_bare(v)}")
                elif low in relay_keys:
                    tokens.append(f"{k}={'-' if v == '-' else self.safe_relay_addr(v)}")
                elif low in person_keys:
                    tokens.append(f"{k}={'-' if v == '-' else (v if '***' in v else self.mask_middle(v))}")
                elif any(w in low for w in secret_words):
                    tokens.append(f"{k}=<an>")
                else:
                    tokens.append(f"{k}={sanitize_bare(v)}")
            else:
                tokens.append(sanitize_bare(tok))
        return " ".join(tokens)[:320]

    def _write_line(self, stem: str, kind_part: str):
        p = self.root / f"{stem}.log"
        elapsed = time.monotonic() - self.t0
        line = f"12:00:00.000 +{elapsed:.3f}s {kind_part}\n"
        old = p.read_text(encoding="utf-8") if p.exists() else ""
        p.write_text(old + line, encoding="utf-8")

    def note(self, call_id: int, stage: str, detail: str):
        if call_id == 0:
            self.note_general(stage, detail)
            return
        if self.mutation == "drop-answer-result" and stage == "answer_result":
            return
        st = self.safe_stage(stage)
        clean = self.sanitize_detail(detail)
        self._write_line(str(call_id), f"stage={st}" + (f" {clean}" if clean else ""))
        if st in ("error", "media_error", "relay_timeout"):
            loi = self.root / f"{call_id}.loi"
            if not loi.exists():
                reason = "zalo_answer_-101" if "code=-101" in clean else self.safe_reason(st)
                for part in clean.split():
                    if part.startswith("reason="):
                        reason = self.safe_reason(part.split("=", 1)[1])
                        break
                loi.write_text(f"{reason}\n", encoding="utf-8")

    def note_general(self, stage: str, detail: str):
        if self.mutation == "drop-chung-log":
            return
        st = self.safe_stage(stage)
        clean = self.sanitize_detail(detail)
        self._write_line("_chung", f"stage={st}" + (f" {clean}" if clean else ""))

    def record(self, call_id: int, status: str, event: str, reason: str = ""):
        part = f"call call_id={call_id} status={status} event={event}"
        if reason:
            part += f" reason={self.safe_reason(reason)}"
        self._write_line(str(call_id), part)

    def list(self):
        out = []
        for p in self.root.iterdir():
            if p.suffix == ".log" and (p.stem == "_chung" or (p.stem.isdigit() and int(p.stem) > 0)):
                out.append(p.stem)
        return out

    def read(self, call_id: str):
        if call_id != "_chung" and not (call_id.isdigit() and int(call_id) > 0):
            return None
        p = self.root / f"{call_id}.log"
        return p.read_text(encoding="utf-8") if p.exists() else None


class TestB6CallTraceContract(unittest.TestCase):
    def test_group_a_python_calltrace_oracle(self):
        with tempfile.TemporaryDirectory() as td:
            call_trace.reset_for_tests()
            call_trace.configure(td)
            long_secret = "A" * 48
            self.assertEqual(call_trace.mask(f"token: {long_secret}"), "token: <ẩn>")
            call_trace.mirror("incoming call_id=701 peer=NguoiThu")
            call_trace.mark_bad(701, "zalo_answer_-101")
            call_trace.mirror("end call_id=701 reason=dead_media")
            listed = call_trace.list_traces()
            self.assertEqual(len(listed), 1)
            self.assertEqual(listed[0]["call_id"], "701")
            self.assertEqual(listed[0]["loi"], "zalo_answer_-101")
            body = call_trace.read("701")
            self.assertIsNotNone(body)
            self.assertIn("danh-dau-loi", body)
            self.assertIsNone(call_trace.read("../etc/passwd"))
            call_trace.reset_for_tests()

    def test_group_b_six_scenarios_and_four_mutations(self):
        mutation = os.environ.get("ZALO_B6_PY_MUTATION", "")
        with tempfile.TemporaryDirectory() as td:
            tr = SimCallTrace(Path(td), mutation=mutation)

            # (i) Nghe máy thành công: đúng thứ tự stage
            tr.note(101, "incoming_request", "via=ctrl_poll call_type=user peer=Nguyen_Van_A has_rtp=true rtp=8.8.8.8:4200")
            tr.note(101, "answer_request", "requested=true has_codec=false")
            tr.note(101, "answer_gate", "acquired=true wait_ms=0 call_type=user")
            tr.note(101, "min_ring_wait", "wait_ms=0 min_ring_ms=3000")
            tr.note(101, "ringring", "already_sent=true")
            tr.note(101, "answer_mode", "step=0 hold=true early=true source=auto order=0 retry=false")
            tr.note(101, "req11300", "code=0 ok=true has_relay=true backups=1 has_session=true")
            tr.note(101, "relay_info", "source=event role=callee rtp=8.8.8.8:4200 rtcp=8.8.8.8:4201 backups=1 has_session=true")
            tr.note(101, "media_start", "role=callee hold=true rtp=8.8.8.8:4200 backups=1 has_srtp=true")
            if mutation == "swap-stage-order":
                tr.note(101, "answer11303", "role=callee early=true order=0 rtp=8.8.8.8:4200 rtcp=8.8.8.8:4201 session_len=154")
                tr.note(101, "relay_selected", "ok=true rtp=8.8.8.8:4200 rtcp=8.8.8.8:4201 wait_ms=12")
            else:
                tr.note(101, "relay_selected", "ok=true rtp=8.8.8.8:4200 rtcp=8.8.8.8:4201 wait_ms=12")
                tr.note(101, "answer11303", "role=callee early=true order=0 rtp=8.8.8.8:4200 rtcp=8.8.8.8:4201 session_len=154")
            tr.note(101, "media_hold", "hold=false")
            tr.note(101, "answer_result", "code=0 ok=true")
            tr.record(101, "answered", "answered")

            lines_101 = tr.read("101").splitlines()
            expected_seq = [
                "stage=answer_request",
                "stage=min_ring_wait",
                "stage=req11300",
                "stage=media_start",
                "stage=relay_selected",
                "stage=answer11303",
                "stage=answer_result code=0",
                "event=answered",
            ]
            indices = []
            for marker in expected_seq:
                pos = next((i for i, line in enumerate(lines_101) if marker in line), None)
                self.assertIsNotNone(pos, f"Thiếu mốc {marker} trong {lines_101}")
                indices.append(pos)
            self.assertEqual(indices, sorted(indices), f"Sai thứ tự stage: {indices}")

            # (ii) 11303 trả -101 -> answer_result code=-101 + error + .loi
            tr.note(102, "answer11303", "role=callee early=true rtp=8.8.8.8:4200")
            tr.note(102, "answer_result", "code=-101 ok=false warning=zalo_answer_-101")
            tr.note(102, "error", "from=answer11303 code=-101 reason=zalo_answer_-101")
            log_102 = tr.read("102")
            self.assertIn("stage=answer_result code=-101", log_102)
            self.assertIn("stage=error", log_102)
            self.assertEqual((Path(td) / "calltrace" / "102.loi").read_text(encoding="utf-8").strip(), "zalo_answer_-101")

            # (iii) wait_relay_selected hết hạn -> relay_timeout + fallback
            tr.note(103, "media_start", "role=callee hold=true rtp=8.8.8.8:4200")
            tr.note(103, "relay_timeout", "timeout_ms=5000 role=callee rtp=8.8.8.8:4200")
            tr.note(103, "fallback", "available=true next_role=caller next_rtp=8.8.4.4:4200")
            lines_103 = tr.read("103").splitlines()
            idx_to = next((i for i, l in enumerate(lines_103) if "stage=relay_timeout" in l), None)
            idx_fb = next((i for i, l in enumerate(lines_103) if "stage=fallback" in l), None)
            self.assertIsNotNone(idx_to)
            self.assertIsNotNone(idx_fb)
            self.assertLess(idx_to, idx_fb)

            # (iv) nghe máy khi không có cuộc đến -> _chung.log
            tr.note_general("rest_call", "caller=cookie path=/api/call/answer http_status=200 err=no_incoming_call outcome=no_incoming_call")
            self.assertIn("_chung", tr.list())
            chung_body = tr.read("_chung")
            self.assertIsNotNone(chung_body)
            self.assertIn("stage=rest_call", chung_body)
            self.assertIn("http_status=200", chung_body)

            # (v) cancel từ xa khi đang đổ chuông -> cancel_remote
            tr.note(105, "incoming_request", "via=ws call_type=user")
            tr.note(105, "cancel_remote", "via=ws act=cancelcall prev_status=incoming")
            self.assertIn("stage=cancel_remote", tr.read("105"))

            # (vi) không rò bí mật
            secrets = [
                "FAKE_SRTP_KEY_SECRET_32CHARS_0001",
                "86123456789012345",
                "synthetic-bearer-token-secret-must-not-leak-999",
                "zpw_sek=synthetic-cookie-secret-val",
                "Nguyen_Van_Bi_Mat",
                "0901234567",
                "127.0.0.1:4400",
                "192.168.1.5:4200",
            ]
            tr.note(
                106,
                "answer11303",
                "srtpKey=FAKE_SRTP_KEY_SECRET_32CHARS_0001 imei=86123456789012345 "
                "token=synthetic-bearer-token-secret-must-not-leak-999 cookie=zpw_sek=synthetic-cookie-secret-val "
                "peer=Nguyen_Van_Bi_Mat phone=0901234567 rtp=127.0.0.1:4400 rtcp=192.168.1.5:4200 "
                "public_relay=8.8.8.8:4200",
            )
            log_106 = tr.read("106")
            for sec in secrets:
                self.assertNotIn(sec, log_106, f"Rò bí mật: {sec}")
            self.assertIn("8.8.8.8:4200", log_106)

    def test_group_c_rust_source_implements_b6_calltrace_everywhere(self):
        trace_rs = (ROOT / "src" / "calls" / "trace.rs").read_text(encoding="utf-8")
        for token in (
            'pub const GENERAL_ID: &str = "_chung"',
            "pub fn note(&self, call_id: u32, stage: &str, detail: &str)",
            "pub fn note_general(&self, stage: &str, detail: &str)",
            "pub fn safe_reason(",
            "pub fn safe_relay_addr(",
            "pub fn mask_middle(",
            "pub fn sanitize_detail(",
            "fn safe_stage(",
        ):
            self.assertIn(token, trace_rs, f"trace.rs thiếu {token}")

        for stage in WHITELIST_STAGES:
            self.assertIn(f'"{stage}"', trace_rs, f"trace.rs thiếu stage {stage}")

        # Không được lọt stage ngoài danh sách trắng trong mã sản phẩm toàn bộ src/
        for rs_path in (ROOT / "src").rglob("*.rs"):
            if rs_path.name.endswith("tests.rs"):
                continue
            content = rs_path.read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
            for call_name in (r"\.note\(", r"\.note_general\("):
                for m in re.finditer(call_name + r'\s*(?:[^,"]+,\s*)?"([^"]+)"', content):
                    st = m.group(1)
                    self.assertIn(st, WHITELIST_STAGES, f"{rs_path}: stage ngoài danh sách trắng: {st}")

        service_rs = (ROOT / "src" / "calls" / "service.rs").read_text(encoding="utf-8")
        for token in (
            "pub fn new_with_trace(",
            "pub fn trace(&self)",
            "pub fn handle_batch_from(",
            "incoming_request",
            "answer_request",
            "answer_gate",
            "min_ring_wait",
            "req11300",
            "relay_info",
            "media_start",
            "relay_selected",
            "relay_timeout",
            "fallback",
            "answer11303",
            "answer_result",
            "answer_mode",
            "cancel_remote",
            "accepted_elsewhere",
            "auto_rule_eval",
            "auto_answer_decision",
            "outgoing_request",
            "outgoing_11300",
            "outgoing_11301",
            "outgoing_result",
            "hangup_request",
            "reject_request",
        ):
            self.assertIn(token, service_rs, f"service.rs thiếu {token}")

        # Kiểm tra thứ tự các stage trong answer_with và experimental_answer của service.rs
        ans_start = service_rs.index("pub async fn answer_with(")
        ans_end = service_rs.index("async fn wait_relay_selected(")
        ans_body = service_rs[ans_start:ans_end]
        for a, b in (
            ('"answer_request"', '"min_ring_wait"'),
            ('"min_ring_wait"', '"req11300"'),
            ('"req11300"', '"relay_info"'),
            ('"relay_info"', '"relay_selected"'),
            ('"relay_timeout"', '"fallback"'),
            ('"relay_selected"', "self.experimental_answer("),
            ("self.experimental_answer(", '"answer_result"'),
        ):
            ia = ans_body.find(a)
            ib = ans_body.find(b)
            self.assertTrue(0 <= ia < ib, f"Thứ tự stage trong answer_with sai: {a} ({ia}) vs {b} ({ib})")

        exp_start = service_rs.index("async fn experimental_answer(")
        exp_end = service_rs.index("fn stop_media(")
        exp_body = service_rs[exp_start:exp_end]
        ia = exp_body.find('"answer11303"')
        ib = exp_body.find('self.chat.voicecall("answer"')
        self.assertTrue(0 <= ia < ib, f"Thứ tự trong experimental_answer sai: answer11303 ({ia}) vs voicecall ({ib})")

        call_api_rs = (ROOT / "src" / "rest" / "call_api.rs").read_text(encoding="utf-8")
        for token in ("caller_kind", "trace_rest_call", "rest_call", "http_status="):
            self.assertIn(token, call_api_rs, f"call_api.rs thiếu {token}")

        m7_ops_rs = (ROOT / "src" / "rest" / "m7_ops.rs").read_text(encoding="utf-8")
        self.assertIn("trace_rest_call", m7_ops_rs)

        call_video_rs = (ROOT / "src" / "rest" / "call_video.rs").read_text(encoding="utf-8")
        self.assertIn("trace_rest_call", call_video_rs)

        rest_rs = (ROOT / "src" / "rest.rs").read_text(encoding="utf-8")
        self.assertIn("trace_rest_call", rest_rs)

        zlogin_rs = (ROOT / "src" / "rest" / "zalo_login.rs").read_text(encoding="utf-8")
        self.assertIn("start_with_health_and_trace", zlogin_rs)
        self.assertIn("pub(super) trace:", zlogin_rs)

        ingress_rs = (ROOT / "src" / "ingress.rs").read_text(encoding="utf-8")
        self.assertIn("pub async fn handle_from(", ingress_rs)
        self.assertIn("handle_batch_from", ingress_rs)

        receive_rs = (ROOT / "src" / "receive.rs").read_text(encoding="utf-8")
        self.assertIn("pub fn start_with_health_and_trace(", receive_rs)
        self.assertIn('handle_from(data, "ws")', receive_rs)

        poll_rs = (ROOT / "src" / "zalo" / "poll.rs").read_text(encoding="utf-8")
        self.assertIn("handle_from(", poll_rs)

        sig_tests = (ROOT / "src" / "calls" / "signaling_tests.rs").read_text(encoding="utf-8")
        for tname in (
            "b6_answer_success_records_ordered_lifecycle_stages_without_secrets",
            "b6_answer_11303_minus101_records_code_and_error_and_marks_loi",
            "b6_relay_timeout_records_timeout_and_fallback_then_succeeds",
            "b6_remote_cancel_accepted_elsewhere_busy_and_outgoing_trace_stages",
            "b6_no_secret_leak_in_trace_for_srtpkey_imei_and_token",
        ):
            self.assertIn(tname, sig_tests, f"signaling_tests.rs thiếu {tname}")

        call_tests = (ROOT / "src" / "rest" / "call_tests.rs").read_text(encoding="utf-8")
        self.assertIn("b6_rest_call_no_incoming_logs_to_chung_lists_and_enforces_auth_without_leaking_secrets", call_tests)

        doi_chieu = (ROOT / "DOI-CHIEU.md").read_text(encoding="utf-8")
        self.assertIn("NHẬT KÝ CUỘC GỌI", doi_chieu)
        self.assertIn("_chung.log", doi_chieu)


if __name__ == "__main__":
    unittest.main()
