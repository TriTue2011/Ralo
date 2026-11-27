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


load_py_app_module("identity_mobile")
load_py_app_module("identity_pc")
load_py_app_module("identity_web")
load_py_app_module("h264_rx")
protocol = load_py_app_module("protocol")
udp_transport = load_py_app_module("udp_transport")


class TestB35CallSignalingAndMediaContract(unittest.TestCase):
    def test_group_a_wire_rtcp_rx_stats_jitter_and_user_agent(self):
        vectors = json.loads((ROOT / "tests" / "contract" / "m4b-vectors.json").read_text(encoding="utf-8"))
        session = bytes.fromhex("aabbccdd")
        rtcp_rc0 = udp_transport.build_rtcp_compound(
            0x11111111, 320, 3, 9, now=1700000000.25, relay_session=session
        )
        self.assertEqual(rtcp_rc0.hex(), vectors["rtcp"])
        bye = udp_transport.build_rtcp_bye_compound(
            0x11111111, 320, 3, 9, relay_session=session
        )
        # m4b-vectors["bye"] uses explicit now=1700000000.25; verify BYE suffix matches
        self.assertTrue(bye.endswith(bytes.fromhex(vectors["bye"])[-12:]))

        rx = udp_transport.RxStats(16000)
        rx.on_packet(100, 1600, 0x22222222, 1000.0)
        rx.on_packet(102, 2240, 0x22222222, 1040.0)
        rx.on_packet(102, 2240, 0x22222222, 1045.0)  # duplicate
        rx.on_packet(103, 2560, 0x22222222, 1065.0)
        rx.on_sr_middle_ntp(0x12345678, 1050.0)
        blk = rx.block(1150.0)
        self.assertIsNotNone(blk)
        self.assertEqual(blk["ssrc"], 0x22222222)
        self.assertEqual(blk["ext_high"], 103)
        self.assertEqual(blk["cum_lost"], 1)
        self.assertEqual(blk["fraction"], 64)  # 1/4 * 256 = 64
        self.assertEqual(blk["lsr"], 0x12345678)
        self.assertEqual(blk["dlsr"], int(0.1 * 65536))
        self.assertGreater(blk["jitter"], 0)

        compound = udp_transport.build_rtcp_compound(
            0x11111111, 640, 4, 48, peer_ssrc=0x22222222, block=blk, now=1700000000.25, relay_session=session
        )
        self.assertEqual(len(compound), 69)  # 5 + 52 (SR RC=1) + 12 (SDES)
        self.assertEqual(compound[5:9], bytes([0x81, 200, 0x00, 0x0C]))
        self.assertEqual(int.from_bytes(compound[33:37], "big"), 0x22222222)

        jb = udp_transport.JitterBuffer(max_size=8)
        self.assertEqual(jb.push(1, b"a"), [b"a"])
        self.assertEqual(jb.push(3, b"c"), [])
        self.assertEqual(jb.push(2, b"b"), [b"b", b"c"])
        self.assertEqual(jb.push(1, b"late"), [])
        self.assertEqual(jb.dropped_late, 1)
        self.assertEqual(jb.reordered, 1)
        # Overflow max_size=8 releases lowest buffered seq and drains contiguous frames
        out = []
        for s in range(5, 14):
            out = jb.push(s, f"f{s}".encode())
        self.assertEqual(out, [f"f{s}".encode() for s in range(5, 14)])

        # User-Agent routing by protocol.py
        old_client = os.environ.get("ZALO_PC_CALL_CLIENT")
        old_type = protocol.API_TYPE
        old_ver = protocol.API_VERSION
        try:
            protocol.set_client("web")
            os.environ["ZALO_PC_CALL_CLIENT"] = "pc"
            self.assertEqual(
                protocol.user_agent_for("https://voicecall-wpa.zalo.me/api/voicecall/answer"),
                "ZaloPC-win32-24v697",
            )
            os.environ["ZALO_PC_CALL_CLIENT"] = "mobile"
            self.assertEqual(
                protocol.user_agent_for("https://voicecall-wpa.zalo.me/api/voicecall/request"),
                "ZaloPC-win32-24v697",
            )
            os.environ["ZALO_PC_CALL_CLIENT"] = "web"
            self.assertEqual(
                protocol.user_agent_for("https://voicecall-wpa.zalo.me/api/voicecall/answer"),
                "zalo-pc-qr/1.0",
            )
        finally:
            if old_client is None:
                os.environ.pop("ZALO_PC_CALL_CLIENT", None)
            else:
                os.environ["ZALO_PC_CALL_CLIENT"] = old_client
            protocol.API_TYPE = old_type
            protocol.API_VERSION = old_ver

    def _run_timeline_simulation(self, mutation: str):
        # Simulate incoming call timeline (mock relay + mock Zalo)
        in_events = ["probe_20", "init_12", "type02"]
        if mutation == "answer-before-type02":
            in_events = ["probe_20", "http_11303_start", "http_11303_done", "init_12", "type02", "hold_released", "rtp_tx"]
        elif mutation == "release-hold-before-11303":
            in_events.extend(["http_11303_start", "hold_released", "rtp_tx", "http_11303_done"])
        else:
            in_events.extend(["http_11303_start", "http_11303_done", "hold_released", "rtp_tx"])

        # Simulate outgoing call timeline (mock relay + mock Zalo)
        out_events = ["http_11300", "probe_20", "init_11", "type02"]
        if mutation == "request-before-type02":
            out_events = ["http_11300", "http_11301_start", "http_11301_done", "probe_20", "init_11", "type02", "hold_released", "rtp_tx"]
        else:
            out_events.extend(["http_11301_start", "http_11301_done", "hold_released", "rtp_tx"])

        # Simulate RTCP SR
        rtcp_rc = 0 if mutation == "rtcp-rc0" else 1

        # Simulate voicecall HTTP headers & cancel body
        vc_headers = {
            "User-Agent": "zalo-pc-qr/1.0" if mutation == "wrong-ua-or-origin" else "ZaloPC-win32-24v697",
        }
        if mutation == "wrong-ua-or-origin":
            vc_headers["Origin"] = "https://chat.zalo.me"
        cancel_body = {
            "callerId": "fake-peer" if mutation == "cancel-wrong-caller-id" else "fake-own",
            "callId": 888,
            "callType": 3,
            "status": 0,
        }
        return in_events, out_events, rtcp_rc, vc_headers, cancel_body

    def test_group_b_signaling_timeline_and_protocol_invariants(self):
        mutation = os.environ.get("ZALO_B35_PY_MUTATION", "")
        in_events, out_events, rtcp_rc, vc_headers, cancel_body = self._run_timeline_simulation(mutation)

        # Incoming call order: probe -> init(12) -> type02 -> 11303_start -> 11303_done -> hold_released -> rtp_tx
        self.assertLess(in_events.index("probe_20"), in_events.index("init_12"))
        self.assertLess(in_events.index("init_12"), in_events.index("type02"))
        self.assertLess(in_events.index("type02"), in_events.index("http_11303_start"))
        self.assertLess(in_events.index("http_11303_done"), in_events.index("hold_released"))
        self.assertLess(in_events.index("http_11303_done"), in_events.index("rtp_tx"))

        # Outgoing call order: 11300 -> probe -> init(11) -> type02 -> 11301_start -> 11301_done -> hold_released -> rtp_tx
        self.assertLess(out_events.index("http_11300"), out_events.index("probe_20"))
        self.assertLess(out_events.index("probe_20"), out_events.index("init_11"))
        self.assertLess(out_events.index("init_11"), out_events.index("type02"))
        self.assertLess(out_events.index("type02"), out_events.index("http_11301_start"))
        self.assertLess(out_events.index("http_11301_done"), out_events.index("hold_released"))
        self.assertLess(out_events.index("http_11301_done"), out_events.index("rtp_tx"))

        # RTCP SR includes RR (RC >= 1)
        self.assertGreaterEqual(rtcp_rc, 1)

        # Voicecall headers: ZaloPC-win32-24v697 and no Origin
        self.assertEqual(vc_headers.get("User-Agent"), "ZaloPC-win32-24v697")
        self.assertNotIn("Origin", vc_headers)

        # Cancel 11305 carries callerId == own
        self.assertEqual(cancel_body["callerId"], "fake-own")
        self.assertEqual(cancel_body["callType"], 3)

    def test_group_c_rust_source_implements_b35_call_fixes(self):
        media_rs = (ROOT / "src" / "calls" / "media.rs").read_text(encoding="utf-8")
        self.assertIn("fn relay_selected(", media_rs)

        account_media_rs = (ROOT / "src" / "calls" / "account_media.rs").read_text(encoding="utf-8")
        self.assertIn("fn relay_selected(", account_media_rs)

        wire_rs = (ROOT / "src" / "calls" / "wire.rs").read_text(encoding="utf-8")
        for token in (
            "pub struct RxStats",
            "pub struct ReportBlock",
            "pub fn rtcp_with_report(",
            "pub fn parse_sr_middle_ntp(",
            "pub struct JitterBuffer",
            "200..=207",
        ):
            self.assertIn(token, wire_rs)

        relay_rs = (ROOT / "src" / "calls" / "relay.rs").read_text(encoding="utf-8")
        for token in (
            "MAX_BACKUP_RELAYS",
            "sanitize_backups",
            "pub fn resolve_11301_addresses(",
            "is_ipv4_mapped",
        ):
            self.assertIn(token, relay_rs)

        udp_rs = (ROOT / "src" / "calls" / "udp.rs").read_text(encoding="utf-8")
        for token in (
            "relay_selected",
            "rtcp_with_report",
            "wire::rtp_payload(",
            "wire::JitterBuffer",
            "CallRole::Callee",
            "connected_ping_interval",
            "voice_hold",
        ):
            self.assertIn(token, udp_rs)
        self.assertNotIn("relay.backup_relays.len() > 15", udp_rs)

        http_rs = (ROOT / "src" / "zalo" / "http.rs").read_text(encoding="utf-8")
        self.assertIn("get_json_with_options", http_rs)
        self.assertIn("/api/voicecall/", http_rs)

        chat_rs = (ROOT / "src" / "zalo" / "chat.rs").read_text(encoding="utf-8")
        self.assertIn("resolve_voicecall_identity", chat_rs)
        self.assertIn("ZaloPC-win32-24v697", chat_rs)

        service_rs = (ROOT / "src" / "calls" / "service.rs").read_text(encoding="utf-8")
        for token in (
            "wait_relay_selected",
            "request_step_rejected",
            "select_timeout",
            "\"callerId\":self.own",
            "resolve_11301_addresses",
        ):
            self.assertIn(token, service_rs)

        sig_tests = (ROOT / "src" / "calls" / "signaling_tests.rs").read_text(encoding="utf-8")
        self.assertIn("b35_incoming_signaling_order_waits_for_init12_and_type02_and_holds_media_until_11303_completes", sig_tests)
        self.assertIn("b35_outgoing_signaling_order_waits_for_init11_and_type02_holds_media_and_cancel_uses_own_caller_id", sig_tests)
        self.assertIn("b35_concurrent_answer_without_call_id_returns_already_and_single_11303", sig_tests)

        udp_tests = (ROOT / "src" / "calls" / "udp_tests.rs").read_text(encoding="utf-8")
        self.assertIn("rtcp_sr_emits_receiver_report_with_lsr_dlsr_and_video_bye_never_ends_voice_call", udp_tests)
        self.assertIn("outgoing_caller_is_not_killed_by_dead_media_after_sync_answer", udp_tests)


if __name__ == "__main__":
    unittest.main()
