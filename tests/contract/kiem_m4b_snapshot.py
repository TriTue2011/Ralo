"""Check the public snapshot produced through REST with the real UDP transport."""
import json
from pathlib import Path

root = Path(__file__).resolve().parents[2]
snapshot = json.loads((root / "target/m4b-contract.json").read_text())
active = snapshot["active"]
assert active in snapshot["calls"] and active["status"] == "answered"
media = active["media"]
assert media["srtp"] == "wired"
assert isinstance(media["audio_token"], str) and len(media["audio_token"]) == 32
assert media["counters"]["rtp_rx"] >= 1
assert media["counters"]["rtcp_rx"] == 0
for key in ("session_id", "srtp_key", "token", "rtp_address", "rtcp_address"):
    assert key not in media
print("REAL_UDP_REST_SNAPSHOT_OK=1; PUBLIC_AUDIO_TOKEN_AND_COUNTERS_OK=1")
