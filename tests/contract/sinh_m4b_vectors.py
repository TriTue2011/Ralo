"""Independent fixed vectors: invoke the original Python functions, synthetic inputs only."""
import base64
import importlib
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tham-khao/python-app-ban-va-relay"))
import zalo_pc_app
zalo_pc_app.__path__.append(str(ROOT / "tham-khao/python-app/zalo_pc_app"))
ut = importlib.import_module("zalo_pc_app.udp_transport")
# The patch only includes the changed modules; SRTP is unchanged in the original.
sp = importlib.import_module("zalo_pc_app.srtp_pure")
sp._LIBCRYPTO = None
ssrc, peer, call = 0x11111111, 0x22222222, 0x04030201
session = bytes.fromhex("aabbccdd")
token = base64.urlsafe_b64encode(bytes([42]) * 115).rstrip(b"=").decode()
v = {"token": token, "key": sp.key_from_session(token).hex()}
for name, command in (("caller", 11), ("callee", 12), ("join", 13)):
    v[name] = ut.build_setup_init(ssrc, command, call.to_bytes(4, "little"), peer, token).hex()
for name, packet in {
    "refresh": ut.build_setup_refresh(ssrc, session, token),
    "probe": ut.build_probe(7, 123),
    "ping": ut.build_ping(ssrc, session, 7, 42),
    "end": ut.build_end_call(ssrc, session, call.to_bytes(4, "little")),
    "rtp": ut.build_rtp(65535, 320, ssrc, b"\xf8\xff\xfe"),
    "rtcp": ut.build_rtcp_compound(ssrc, 320, 3, 9, relay_session=session, now=1700000000.25),
}.items():
    v[name] = packet.hex()
original_time = ut.time.time
ut.time.time = lambda: 1700000000.25
v["bye"] = ut.build_rtcp_bye_compound(ssrc, 320, 3, 9, relay_session=session).hex()
ut.time.time = original_time
ctx = sp.SrtpSession(bytes.fromhex(v["key"]))
audio_gain = importlib.import_module("zalo_pc_app.audio_gain")
agc = audio_gain.MicAgc(max_gain=10 ** (18 / 20))
v["agc"] = []
import struct
for level in (1000, 1000, 1000, 20000, 0):
    frame = struct.pack("<320h", *([level] * 320))
    v["agc"].append({"input": level, "output": struct.unpack_from("<h", agc.process(frame))[0]})
v["srtp"] = []
for i, seq in enumerate((65534, 65535, 0, 1)):
    plain = ut.build_rtp(seq, (i + 1) * 320, peer, b"\xf8\xff\xfe", ext=None if i % 2 else b"\x51\x00\x00\x00")
    encrypted = ctx.protect(plain)
    v["srtp"].append({"plain": plain.hex(), "encrypted": encrypted.hex()})
encoded = json.dumps(v, indent=2) + "\n"
path = ROOT / "tests/contract/m4b-vectors.json"
if "--check" in sys.argv:
    assert path.read_text() == encoded, "vectors have drifted"
else:
    path.write_text(encoded)
print("PYTHON_M4B_VECTORS_OK=14")
if "--follow-tests" in sys.argv:
    import runpy
    runpy.run_path(str(ROOT / "tham-khao/python-app-ban-va-relay/tests/test_relay_follow_phone.py"), run_name="__main__")
