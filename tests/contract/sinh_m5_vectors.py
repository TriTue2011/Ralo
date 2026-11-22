"""Fixed synthetic M5 vectors produced by patched Python, independently of Rust."""
import base64
import importlib
import json
from pathlib import Path
import struct
import sys

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tham-khao/python-app-ban-va-relay"))
import zalo_pc_app
zalo_pc_app.__path__.append(str(ROOT / "tham-khao/python-app/zalo_pc_app"))
ut = importlib.import_module("zalo_pc_app.udp_transport")
sp = importlib.import_module("zalo_pc_app.srtp_pure")
sp._LIBCRYPTO = None
own, peer, session = 0x11111111, 0x22222222, bytes.fromhex("aabbccdd")
v = {"camera_on": ut.build_req_forward(own, session, 0, 7, struct.pack("<II", 4, 0)).hex(),
     "camera_off": ut.build_req_forward(own, session, 0, 8, struct.pack("<II", 4, 0)).hex(),
     "pli": ut.build_rtcp_pli_video(own, peer, session).hex()}
v["rr"] = ut.build_rtcp_rr_video(own, {"ssrc": peer, "fraction": 0, "cum_lost": 0,
    "ext_high": 7, "jitter": 0, "lsr": 0, "dlsr": 0}, session).hex()
encoded = json.dumps(v, indent=2) + "\n"
path = ROOT / "tests/contract/m5-vectors.json"
if "--check" in sys.argv:
    assert path.read_text() == encoded, "M5 vectors drifted"
else:
    path.write_text(encoded)
print("PYTHON_M5_VECTORS_OK=4")
