"""Independent M11 video packetization vectors from the patched Python app."""
import importlib
import json
from pathlib import Path
import sys

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tham-khao/python-app-ban-va-relay"))
import zalo_pc_app
zalo_pc_app.__path__.append(str(ROOT / "tham-khao/python-app/zalo_pc_app"))
ut = importlib.import_module("zalo_pc_app.udp_transport")

inputs = {"short": "001122334455", "long": ("ab" * 2140)}
vectors = {
    "inputs": inputs,
    "outputs": {name: [part.hex() for part in ut.packetize_video_frame(bytes.fromhex(value))]
                for name, value in inputs.items()},
}
path = ROOT / "tests/contract/m11-video-vectors.json"
encoded = json.dumps(vectors, indent=2) + "\n"
if "--check" in sys.argv:
    assert path.read_text() == encoded, "M11 video vectors drifted"
else:
    path.write_text(encoded)
print("PYTHON_M11_VIDEO_VECTORS_OK=2")

call = bytes([1, 2, 3, 4])
bind = ut.build_p2p_bind(1, call, 0x1234, 0x5678)
p2p = {"bind": bind.hex(),
       "answer": ut.build_p2p_bind_answer(1, call, bind, "192.0.2.9|12345").hex(),
       "media": ut.build_p2p_media(1, call, bytes([0x80, 112, 0, 1])).hex()}
path = ROOT / "tests/contract/m11-p2p-vectors.json"
encoded = json.dumps(p2p, indent=2) + "\n"
if "--check" in sys.argv:
    assert path.read_text() == encoded, "M11 P2P vectors drifted"
else:
    path.write_text(encoded)
print(f"PYTHON_M11_P2P_VECTORS_OK={len(p2p)}")

recorder = ut.TwccRecorder()
for seq, quarter_ms in [(65534, 256), (1, 600), (65535, 610)]:
    recorder.add(seq, quarter_ms / 4)
packet, = recorder.build(0x11111111, 0x22222222)
path = ROOT / "tests/contract/m11-twcc-vector.txt"
encoded = packet.hex() + "\n"
if "--check" in sys.argv:
    assert path.read_text() == encoded, "M11 TWCC vector drifted"
else:
    path.write_text(encoded)
print("PYTHON_M11_TWCC_VECTORS_OK=1")

rx = importlib.import_module("zalo_pc_app.audio_rx")
clock = [0.0]
echo = []
for classic in (True, False):
    gate = rx.EchoGuard(clock=lambda: clock[0], classic=classic, delay=(0.3, 0.75), ratio=2.0)
    clock[0] = 0.0
    gate.note_far((200).to_bytes(2, "little", signed=True) * 320)
    for ms, level in [(249, 200), (250, 200), (300, 399), (500, 400), (750, 399), (751, 200)]:
        clock[0] = ms / 1000
        echo.append({"classic": classic, "ms": ms, "level": level, "blocked": gate.blocked(level)})
adapt_mod = importlib.import_module("zalo_pc_app.video_adapt")
adapt = adapt_mod.Controller(0)
adaptation = []
for seconds, bad in [(6, True), (8, True), (10, True), (12, True), (26, False), (28, False),
                     (30, True), (32, True), (48, False), (62, False)]:
    adaptation.append({"seconds": seconds, "nack": 30 if bad else 0,
                       "change": adapt.update({"nack": 30 if bad else 0}, seconds)})
path = ROOT / "tests/contract/m11-pcm-adapt-vectors.json"
encoded = json.dumps({"echo": echo, "adapt": adaptation}, indent=2) + "\n"
if "--check" in sys.argv:
    assert path.read_text() == encoded, "M11 PCM/adaptation vectors drifted"
else:
    path.write_text(encoded)
print(f"PYTHON_M11_PCM_ADAPT_VECTORS_OK={len(echo) + len(adaptation)}")
