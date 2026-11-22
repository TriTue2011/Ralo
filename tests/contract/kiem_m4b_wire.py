"""Check captured *synthetic* UDP output with the independent Python SRTP code."""
import base64
import importlib
import json
import pathlib
import struct
import sys

root = pathlib.Path(__file__).resolve().parents[2]
sys.dont_write_bytecode = True
sys.path.insert(0, str(root / "tham-khao/python-app"))
sp = importlib.import_module("zalo_pc_app.srtp_pure")
sp._LIBCRYPTO = None
observed = json.loads((root / "m4b-wire-observed.json").read_text())
rx = sp.SrtpSession(base64.b64decode(observed["key"]))
last = None
voiced = 0
for item in observed["packets"]:
    packet = base64.b64decode(item["packet"])
    assert packet[:5] == b"\x03" + bytes([7]) * 4
    plain = rx.unprotect(packet[5:])
    header, seq, ssrc = sp._split_rtp(plain)
    assert ssrc == 0x11111111 and plain[1] & 127 == 112
    ts = struct.unpack_from(">I", plain, 4)[0]
    if last:
        assert seq == (last[0] + 1) & 65535
        assert ts == (last[1] + 320) & 0xFFFFFFFF
    if plain[header:] != b"\xf8\xff\xfe":
        voiced += 1
    last = seq, ts
packets = observed["packets"]
assert voiced >= 8
assert packets[-1]["elapsed_us"] - packets[0]["elapsed_us"] >= (len(packets) - 1) * 20000 - 15000
print(f"PYTHON_OBSERVED_SRTP_OK={len(packets)}; VOICED={voiced}; SSRC_SEQ_TIMESTAMP_PACING_OK=1")
