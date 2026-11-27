import errno
import importlib.util
import json
import os
import re
import socket
import struct
import sys
import tempfile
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


for _dep in (
    "identity_mobile",
    "identity_pc",
    "identity_web",
    "h264_rx",
    "protocol",
    "udp_transport",
    "media_endpoints",
):
    load_py_app_module(_dep)

media_endpoints = sys.modules["zalo_pc_app.media_endpoints"]
udp_transport = sys.modules["zalo_pc_app.udp_transport"]


def clean_io_error(exc: OSError) -> str:
    code = exc.errno
    if code == errno.EADDRINUSE:
        return "Address in use"
    if code == errno.EADDRNOTAVAIL:
        return "Address not available"
    if code in (errno.EACCES, errno.EPERM):
        return "Operation not permitted"
    if code == errno.ECONNREFUSED:
        return "Connection refused"
    if code == errno.ECONNRESET:
        return "Connection reset"
    if code == errno.ENETUNREACH:
        return "Network is unreachable"
    if code == errno.EHOSTUNREACH:
        return "Host is unreachable"
    if code == errno.ENETDOWN:
        return "Network is down"
    if code == errno.ETIMEDOUT:
        return "Timed out"
    if code in (errno.EWOULDBLOCK, errno.EAGAIN):
        return "Would block"
    if code == errno.EINVAL:
        return "Invalid argument"
    if code == errno.EAFNOSUPPORT:
        return "Operation not supported"
    return f"os_error_{code}" if code is not None else "io_error"


def classify_relay_diag(counters: dict, mutation: str = "") -> str:
    if counters.get("bind_error"):
        return "không mở được cổng UDP"
    probe_tx = int(counters.get("probe_tx") or 0)
    send_errors = int(counters.get("send_errors") or 0)
    type02_rx = int(counters.get("type02_rx") or 0)
    unknown_rx = int(counters.get("unknown_rx") or 0)
    recv_errors = int(counters.get("recv_errors") or 0)
    if mutation == "swap-hint-condition":
        if type02_rx > 0:
            return "đường UDP ra relay không thông (NAT/tường lửa/IPv6)"
        return "lỗi logic chọn relay"
    if send_errors > 0 and probe_tx == 0:
        return "không gửi được gói UDP ra relay (lỗi mạng/quyền/IPv6)"
    if type02_rx > 0:
        return "lỗi logic chọn relay"
    if unknown_rx > 0 or recv_errors > 0:
        return "nhận gói lạ hoặc lỗi đọc từ relay (không phải type-02)"
    return "đường UDP ra relay không thông (NAT/tường lửa/IPv6)"


def build_probe_packet(seq: int, millis: int) -> bytes:
    tail = str(millis).encode("ascii")
    pkt = bytearray(max(26, 23 + len(tail)))
    pkt[0] = 1
    pkt[1] = 1
    struct.pack_into("<H", pkt, 6, seq)
    struct.pack_into("<I", pkt, 10, 0x003E9765)
    struct.pack_into("<I", pkt, 14, 0x012F833C)
    pkt[18] = 5
    pkt[21] = len(tail)
    pkt[23 : 23 + len(tail)] = tail
    return bytes(pkt)


def build_init_packet(own: int, cmd: int, call_id: int, peer: int, token: str) -> bytes:
    pkt = bytearray(31)
    pkt[0] = 1
    pkt[1] = 0x7E
    struct.pack_into("<I", pkt, 10, own)
    struct.pack_into("<H", pkt, 18, cmd)
    pkt[20] = 2
    struct.pack_into("<I", pkt, 21, call_id)
    struct.pack_into("<I", pkt, 25, peer)
    struct.pack_into("<H", pkt, 29, len(token))
    pkt.extend(token.encode("ascii"))
    return bytes(pkt)


def build_type02_reply(own: int, call_id: int, cmd: int, session: bytes) -> bytes:
    tail = b"127.0.0.1|9999"
    pkt = bytearray(35)
    pkt[0] = 2
    pkt[1] = 0x7E
    struct.pack_into("<I", pkt, 10, own)
    struct.pack_into("<H", pkt, 18, cmd)
    pkt[20] = 2
    struct.pack_into("<I", pkt, 25, call_id)
    pkt[29:33] = session
    struct.pack_into("<H", pkt, 33, len(tail))
    pkt.extend(tail)
    return bytes(pkt)


def parse_type02_reply(pkt: bytes, own: int, call_id: int, cmd: int):
    if len(pkt) < 36 or pkt[0] != 2 or pkt[1] != 0x7E:
        return None
    if pkt[10:14] != struct.pack("<I", own):
        return None
    if pkt[18:20] != struct.pack("<H", cmd):
        return None
    if pkt[21:25] != b"\x00\x00\x00\x00":
        return None
    if pkt[25:29] != struct.pack("<I", call_id):
        return None
    n = struct.unpack_from("<H", pkt, 33)[0]
    if 35 + n > len(pkt):
        return None
    raw = pkt[35 : 35 + n].decode("ascii", errors="strict")
    if "|" not in raw:
        return None
    return pkt[29:33]


def sanitize_diag_for_client(counters: dict, role: str, mutation: str = "") -> dict:
    # Chỉ giữ trường an toàn: không IP relay, không SRTP key, không token, không IMEI, không cookie
    diag = {
        "role": role,
        "probe_tx": int(counters.get("probe_tx") or 0),
        "setup_init_tx": int(counters.get("setup_init_tx") or 0),
        "send_errors": int(counters.get("send_errors") or 0),
        "last_send_error": counters.get("last_send_error"),
        "type02_rx": int(counters.get("type02_rx") or 0),
        "unknown_rx": int(counters.get("unknown_rx") or 0),
        "recv_errors": int(counters.get("recv_errors") or 0),
        "last_recv_error": counters.get("last_recv_error"),
        "rx_total": int(counters.get("rx_total") or 0),
        "relay_addr_family": list(counters.get("relay_addr_family") or []),
        "local_bind": counters.get("local_bind"),
        "bind_error": counters.get("bind_error"),
        "relays": list(counters.get("relays") or []),
        "hint": classify_relay_diag(counters, mutation=mutation),
    }
    return diag


def format_relay_timeout_note(call_id: int, role: str, diag: dict, safe_rtp: str = "<local>") -> str:
    parts = [
        f"timeout_ms=5000",
        f"role={role}",
        f"rtp={safe_rtp}",
        f"probe_tx={diag['probe_tx']}",
        f"send_errors={diag['send_errors']}",
        f"type02_rx={diag['type02_rx']}",
        f"unknown_rx={diag['unknown_rx']}",
        f"recv_errors={diag['recv_errors']}",
        f"rx_total={diag['rx_total']}",
        f"relay_addr_family={','.join(diag['relay_addr_family']) or '-'}",
        f"local_bind={diag['local_bind'] or '-'}",
    ]
    if diag.get("bind_error"):
        parts.append("bind_error=" + diag["bind_error"].replace(" ", "_"))
    if diag.get("last_send_error"):
        parts.append("last_send_error=" + diag["last_send_error"].replace(" ", "_"))
    if diag.get("last_recv_error"):
        parts.append("last_recv_error=" + diag["last_recv_error"].replace(" ", "_"))
    parts.append(f"hint={diag['hint']}")
    return f"stage=relay_timeout " + " ".join(parts)


def run_udp_sim(
    relays: list[tuple[str, int]],
    call_id: int,
    own: int,
    token: str,
    bind_port: int = 0,
    mutation: str = "",
) -> tuple[bool, dict]:
    families = ["v6" if ":" in ip else "v4" for ip, _ in relays]
    counters = {
        "probe_tx": 0,
        "setup_init_tx": 0,
        "send_errors": 0,
        "last_send_error": None,
        "type02_rx": 0,
        "unknown_rx": 0,
        "recv_errors": 0,
        "last_recv_error": None,
        "rx_total": 0,
        "relay_addr_family": families,
        "local_bind": None,
        "bind_error": None,
        "relays": [
            {
                "index": idx,
                "family": fam,
                "probe_tx": 0,
                "send_errors": 0,
                "type02_rx": 0,
                "unknown_rx": 0,
                "rx_total": 0,
            }
            for idx, fam in enumerate(families)
        ],
    }

    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        try:
            sock.bind(("0.0.0.0", bind_port))
        except OSError as exc:
            counters["bind_error"] = clean_io_error(exc)
            return False, counters

        local_addr = sock.getsockname()
        counters["local_bind"] = f"{local_addr[0]}:{local_addr[1]}"
        sock.settimeout(0.08)

        for idx, addr in enumerate(relays):
            for seq in range(5):
                pkt = build_probe_packet(seq, 10 + seq)
                try:
                    sock.sendto(pkt, addr)
                    if mutation != "drop-probe-tx":
                        counters["probe_tx"] += 1
                        counters["relays"][idx]["probe_tx"] += 1
                except OSError as exc:
                    counters["send_errors"] += 1
                    counters["last_send_error"] = clean_io_error(exc)
                    counters["relays"][idx]["send_errors"] += 1

            init_pkt = build_init_packet(own, 12, call_id, 0x22222222, token)
            try:
                sock.sendto(init_pkt, addr)
                if mutation != "drop-probe-tx":
                    counters["probe_tx"] += 1
                    counters["setup_init_tx"] += 1
                    counters["relays"][idx]["probe_tx"] += 1
            except OSError as exc:
                counters["send_errors"] += 1
                counters["last_send_error"] = clean_io_error(exc)
                counters["relays"][idx]["send_errors"] += 1

        selected = False
        for _ in range(3):
            try:
                data, src = sock.recvfrom(4096)
            except socket.timeout:
                break
            except OSError as exc:
                counters["recv_errors"] += 1
                counters["last_recv_error"] = clean_io_error(exc)
                break
            counters["rx_total"] += 1
            idx = next((i for i, a in enumerate(relays) if a == src), None)
            if idx is None:
                if len(data) >= 2 and data[0] == 2 and data[1] == 0x7E:
                    counters["type02_rx"] += 1
                    counters["last_recv_error"] = "type-02 from unlisted relay"
                else:
                    counters["unknown_rx"] += 1
                continue
            counters["relays"][idx]["rx_total"] += 1
            if data and data[0] == 2 and len(data) >= 2 and data[1] == 0x7E:
                counters["type02_rx"] += 1
                counters["relays"][idx]["type02_rx"] += 1
                sess = parse_type02_reply(data, own, call_id, 12)
                if sess is not None:
                    selected = True
                else:
                    counters["last_recv_error"] = "type-02 rejected by parser"
            else:
                counters["unknown_rx"] += 1
                counters["relays"][idx]["unknown_rx"] += 1
        return selected, counters
    finally:
        sock.close()


class TestB7RelayDiagContract(unittest.TestCase):
    def test_group_a_python_oracle_describe_wait_failure(self):
        class FakeRelay:
            def __init__(self, ip: str):
                self.rtp_ip = ip

        class FakeTransport:
            def __init__(self, counters: dict, relays: list, last_error: str | None = None):
                self.counters = counters
                self.config = types.SimpleNamespace(relays=relays)
                self._last_error = last_error

        relays = [FakeRelay("8.8.8.8"), FakeRelay("8.8.4.4")]

        # Case 1: silent path
        msg1 = media_endpoints._describe_wait_failure(
            FakeTransport({"probe_tx": 20, "setup_init_tx": 1, "send_errors": 0, "type02_rx": 0, "unknown_rx": 0, "recv_errors": 0, "ping_reply_rx": 0}, relays)
        )
        self.assertIn("probe_tx=20", msg1)
        self.assertIn("type02_rx=0", msg1)
        self.assertIn("nothing came back", msg1)
        self.assertNotIn("8.8.8.8", msg1)

        # Case 2: send_errors > 0 and probe_tx == 0
        msg2 = media_endpoints._describe_wait_failure(
            FakeTransport({"probe_tx": 0, "setup_init_tx": 0, "send_errors": 3, "type02_rx": 0, "unknown_rx": 0, "recv_errors": 0, "ping_reply_rx": 0}, relays, "send to relay #0 failed")
        )
        self.assertIn("send_errors=3", msg2)
        self.assertIn("no probe/setup datagram left", msg2)

        # Case 3: type02 arrived but not selected
        msg3 = media_endpoints._describe_wait_failure(
            FakeTransport({"probe_tx": 20, "setup_init_tx": 1, "send_errors": 0, "type02_rx": 1, "unknown_rx": 0, "recv_errors": 0, "ping_reply_rx": 0}, relays, "type-02 from unlisted relay")
        )
        self.assertIn("type02_rx=1", msg3)
        self.assertIn("type-02 arrived but was not selected", msg3)

        # Case 4: unknown_rx / recv_errors
        msg4 = media_endpoints._describe_wait_failure(
            FakeTransport({"probe_tx": 20, "setup_init_tx": 1, "send_errors": 0, "type02_rx": 0, "unknown_rx": 2, "recv_errors": 0, "ping_reply_rx": 0}, relays)
        )
        self.assertIn("unrecognized packets arrived", msg4)

    def test_group_b_four_scenarios_real_loopback_udp_and_mutations(self):
        mutation = os.environ.get("ZALO_B7_PY_MUTATION", "")
        token = "A" * 154
        secrets = [
            "FAKE_SRTP_KEY_SECRET_32CHARS_0001",
            "synthetic-token-secret-must-not-leak-b7",
            "86123456789012345",
            "zpw_sek=synthetic-cookie-b7",
            token,
        ]

        # (i) Relay im lặng
        silent = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            silent.bind(("127.0.0.1", 0))
            silent_addr = silent.getsockname()
            ok, counters = run_udp_sim([silent_addr], call_id=701, own=0x11111111, token=token, mutation=mutation)
            self.assertFalse(ok)
            self.assertGreater(counters["probe_tx"], 0, "Phải tăng probe_tx khi gửi probe/init")
            self.assertEqual(counters["type02_rx"], 0)
            self.assertEqual(counters["unknown_rx"], 0)
            self.assertEqual(counters["rx_total"], 0)
            self.assertEqual(counters["send_errors"], 0)
            self.assertEqual(counters["recv_errors"], 0)
            self.assertIsNone(counters["bind_error"])
            self.assertRegex(counters["local_bind"], r"^0\.0\.0\.0:\d+$")
            self.assertEqual(counters["relay_addr_family"], ["v4"])

            diag = sanitize_diag_for_client(counters, role="callee", mutation=mutation)
            self.assertEqual(diag["hint"], "đường UDP ra relay không thông (NAT/tường lửa/IPv6)")
            answer_resp = {"ok": False, "error": "khong_chon_duoc_relay"}
            if mutation != "drop-answer-diag":
                answer_resp["diag"] = diag
            self.assertEqual(answer_resp["error"], "khong_chon_duoc_relay")
            self.assertIn("diag", answer_resp, "JSON lỗi /api/call/answer phải có trường diag")
            self.assertEqual(answer_resp["diag"]["probe_tx"], counters["probe_tx"])

            note_line = format_relay_timeout_note(701, "callee", diag)
            self.assertIn("stage=relay_timeout", note_line)
            self.assertIn(f"probe_tx={counters['probe_tx']}", note_line)
            self.assertIn("hint=đường UDP ra relay không thông (NAT/tường lửa/IPv6)", note_line)
            for s in secrets + [f"{silent_addr[0]}:{silent_addr[1]}"]:
                self.assertNotIn(s, json.dumps(answer_resp))
                self.assertNotIn(s, note_line)
        finally:
            silent.close()

        # (ii) Relay trả type-02: (ii-a) hợp lệ -> chọn thành công; (ii-b) sai call_id -> logic
        good_relay = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            good_relay.bind(("127.0.0.1", 0))
            good_relay.settimeout(0.2)
            good_addr = good_relay.getsockname()

            import threading

            def serve_good():
                while True:
                    try:
                        pkt, cli = good_relay.recvfrom(4096)
                    except OSError:
                        break
                    if len(pkt) > 31 and pkt[:2] == b"\x01\x7e":
                        reply = build_type02_reply(0x11111111, 702, 12, b"\x07\x07\x07\x07")
                        good_relay.sendto(reply, cli)
                        break

            t = threading.Thread(target=serve_good, daemon=True)
            t.start()
            ok, counters = run_udp_sim([good_addr], call_id=702, own=0x11111111, token=token, mutation=mutation)
            t.join(timeout=1.0)
            self.assertTrue(ok)
            self.assertGreater(counters["probe_tx"], 0)
            self.assertEqual(counters["type02_rx"], 1)
            self.assertGreaterEqual(counters["rx_total"], 1)
            self.assertEqual(counters["unknown_rx"], 0)
            self.assertIsNone(counters["bind_error"])
            self.assertRegex(counters["local_bind"], r"^0\.0\.0\.0:\d+$")
        finally:
            good_relay.close()

        mismatch_relay = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            mismatch_relay.bind(("127.0.0.1", 0))
            mismatch_relay.settimeout(0.2)
            mismatch_addr = mismatch_relay.getsockname()

            import threading

            def serve_mismatch():
                while True:
                    try:
                        pkt, cli = mismatch_relay.recvfrom(4096)
                    except OSError:
                        break
                    if len(pkt) > 31 and pkt[:2] == b"\x01\x7e":
                        reply = build_type02_reply(0x11111111, 9999, 12, b"\x08\x08\x08\x08")
                        mismatch_relay.sendto(reply, cli)
                        break

            t = threading.Thread(target=serve_mismatch, daemon=True)
            t.start()
            ok, counters = run_udp_sim([mismatch_addr], call_id=703, own=0x11111111, token=token, mutation=mutation)
            t.join(timeout=1.0)
            self.assertFalse(ok)
            self.assertEqual(counters["type02_rx"], 1)
            diag_mismatch = sanitize_diag_for_client(counters, role="callee", mutation=mutation)
            self.assertEqual(diag_mismatch["hint"], "lỗi logic chọn relay")
        finally:
            mismatch_relay.close()

        # (iii) Bind lỗi (cổng bận) + (iv) không rò bí mật
        occupant = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        try:
            occupant.bind(("0.0.0.0", 0))
            busy_port = occupant.getsockname()[1]
            ok, counters = run_udp_sim([("127.0.0.1", 4200)], call_id=704, own=0x11111111, token=token, bind_port=busy_port, mutation=mutation)
            self.assertFalse(ok)
            self.assertEqual(counters["bind_error"], "Address in use")
            self.assertIsNone(counters["local_bind"])
            self.assertEqual(counters["probe_tx"], 0)
            diag_bind = sanitize_diag_for_client(counters, role="callee", mutation=mutation)
            self.assertEqual(diag_bind["hint"], "không mở được cổng UDP")
            note_bind = format_relay_timeout_note(704, "callee", diag_bind)
            self.assertIn("bind_error=Address_in_use", note_bind)
            self.assertIn("hint=không mở được cổng UDP", note_bind)
            for s in secrets + ["127.0.0.1:4200"]:
                self.assertNotIn(s, json.dumps(diag_bind))
                self.assertNotIn(s, note_bind)
        finally:
            occupant.close()

    def test_group_c_rust_source_implements_b7_relay_diagnostics(self):
        media_rs = (ROOT / "src" / "calls" / "media.rs").read_text(encoding="utf-8")
        self.assertIn("fn diagnostics(", media_rs)

        account_media_rs = (ROOT / "src" / "calls" / "account_media.rs").read_text(encoding="utf-8")
        self.assertIn("fn diagnostics(", account_media_rs)
        self.assertIn("failed_bind_diagnostics_are_exposed_only_to_calling_account", account_media_rs)

        udp_rs = (ROOT / "src" / "calls" / "udp.rs").read_text(encoding="utf-8")
        for key in (
            '"probe_tx"',
            '"send_errors"',
            '"last_send_error"',
            '"type02_rx"',
            '"unknown_rx"',
            '"recv_errors"',
            '"last_recv_error"',
            '"rx_total"',
            '"relay_addr_family"',
            '"local_bind"',
            '"bind_error"',
            "fn clean_io_error(",
            "fn stats_to_counters(",
            "fn diagnostics(",
        ):
            self.assertIn(key, udp_rs, f"udp.rs thiếu {key}")
        self.assertNotIn("let _=self.socket.send_to(p,addr)", udp_rs)
        self.assertNotIn("Err(_)=>break", udp_rs)

        service_rs = (ROOT / "src" / "calls" / "service.rs").read_text(encoding="utf-8")
        for token in (
            "classify_relay_diag",
            "BadGatewayDiag",
            "build_relay_diag",
            "format_relay_timeout_note",
            "đường UDP ra relay không thông (NAT/tường lửa/IPv6)",
            "lỗi logic chọn relay",
            "không mở được cổng UDP",
        ):
            self.assertIn(token, service_rs, f"service.rs thiếu {token}")

        trace_rs = (ROOT / "src" / "calls" / "trace.rs").read_text(encoding="utf-8")
        for key in (
            '"probe_tx"',
            '"send_errors"',
            '"type02_rx"',
            '"unknown_rx"',
            '"recv_errors"',
            '"rx_total"',
            '"local_bind"',
            '"bind_error"',
            '"last_send_error"',
            '"last_recv_error"',
            '"relay_addr_family"',
        ):
            self.assertIn(key, trace_rs, f"trace.rs thiếu {key}")

        call_api_rs = (ROOT / "src" / "rest" / "call_api.rs").read_text(encoding="utf-8")
        self.assertIn("BadGatewayDiag", call_api_rs)
        self.assertIn('"diag"', call_api_rs)

        udp_tests = (ROOT / "src" / "calls" / "udp_tests.rs").read_text(encoding="utf-8")
        for tname in (
            "b7_silent_relay_records_probe_tx_local_bind_family_and_zero_rx",
            "b7_type02_reply_selects_relay_and_tracks_unknown_and_counters",
            "b7_bind_busy_port_records_bind_error_in_diagnostics_without_leaking_secrets",
        ):
            self.assertIn(tname, udp_tests, f"udp_tests.rs thiếu {tname}")

        sig_tests = (ROOT / "src" / "calls" / "signaling_tests.rs").read_text(encoding="utf-8")
        for tname in (
            "b7_silent_relay_timeout_logs_counters_and_hint_and_returns_diag_without_secrets",
            "b7_type02_unselected_and_bind_busy_produce_distinct_hints_and_diag",
            "b7_classify_relay_diag_unit_matrix",
        ):
            self.assertIn(tname, sig_tests, f"signaling_tests.rs thiếu {tname}")

        call_tests = (ROOT / "src" / "rest" / "call_tests.rs").read_text(encoding="utf-8")
        self.assertIn(
            "b7_rest_answer_khong_chon_duoc_relay_returns_http_200_with_diag_and_preserves_auth",
            call_tests,
        )


if __name__ == "__main__":
    unittest.main()
