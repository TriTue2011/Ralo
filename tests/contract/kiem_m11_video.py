"""Decrypt a captured synthetic camera frame with the independent Python SRTP code."""
import base64
import importlib
import json
from pathlib import Path
import struct
import sys

sys.dont_write_bytecode = True
root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root / "tham-khao/python-app"))
srtp = importlib.import_module("zalo_pc_app.srtp_pure")
srtp._LIBCRYPTO = None
key = base64.urlsafe_b64encode(bytes([42]) * 115)[:30]
rx = srtp.SrtpSession(key)
packets = json.loads((root / "m11-video-observed.json").read_text())
assembled = bytearray()
previous_seq = previous_tw = timestamp = None
assert len(packets) >= 2
for i, hex_packet in enumerate(packets):
    packet = bytes.fromhex(hex_packet)
    assert packet[:5] == b"\x0d" + bytes([7]) * 4
    plain = rx.unprotect(packet[5:])
    header, seq, ssrc = srtp._split_rtp(plain)
    assert ssrc == 0x11111111 and plain[1] & 127 == 98
    assert bool(plain[1] & 128) == (i == len(packets) - 1)
    assert plain[12:17] == b"\xbe\xde\x00\x01\x51"
    ts, tw = struct.unpack_from(">I", plain, 4)[0], struct.unpack_from(">H", plain, 17)[0]
    if previous_seq is not None:
        assert seq == (previous_seq + 1) & 65535 and ts == timestamp
        assert tw == (previous_tw + 1) & 65535
    previous_seq, previous_tw, timestamp = seq, tw, ts
    payload = plain[header:]
    assert payload[:2] == bytes([0x1C, 0x80 if i == 0 else 0x40 if i == len(packets) - 1 else 0])
    assembled.extend(payload[2:])
types = {nal[0] & 31 for nal in assembled.split(b"\x00\x00\x01")[1:] if nal}
assert {9, 7, 8, 5} <= types
print(f"PYTHON_M11_OBSERVED_VIDEO_SRTP_OK={len(packets)}; H264_IDR_OK=1")
