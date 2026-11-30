"""Strict public M5 JSON shapes from the real-UDP synthetic REST fixture."""
import json
from pathlib import Path
from kiem_hop_dong import call_response_shape, call_snapshot_shape, require, shape

root = Path(__file__).resolve().parents[2]
sample = json.loads((root / "target/m5-contract.json").read_text())
shape(sample, {"snapshot": dict, "responses": list, "empty": dict, "ended": dict, "jpeg": dict}, "M5 fixture")
call_snapshot_shape(sample["snapshot"])
active = sample["snapshot"]["active"]
require(active["status"] == "answered", "video fixture must be answered")
media = active["media"]
shape(media, {"srtp": str, "mic": (dict, type(None)), "speaker": (dict, type(None)),
              "video": (dict, type(None)), "gain": dict, "settling": bool,
              "audio_token": str, "video_token": str, "counters": dict, "peer_video": dict}, "M5 media",
      optional={"video_viewers": int, "ffmpeg_missing": bool, "video_error": str})
shape(media["peer_video"], {"on": bool, "frames": int, "key": int, "size": int,
                           "dropped": int, "bad": int}, "peer_video")
require(media["peer_video"]["frames"] == 4 and media["peer_video"]["size"] > 0, "missing synthetic I/P frames")
require(media["peer_video"]["on"] and media["video"] is None, "must receive video without pretending to send")
require(len(media["video_token"]) == 32 and media["video_token"] != media["audio_token"], "invalid distinct media tokens")
require(set(media["video_token"]) <= set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"), "invalid token alphabet")
for key in ("video_rx", "video_rtcp_rx", "video_pli_tx"):
    require(type(media["counters"][key]) is int, "invalid video counter")
for response in sample["responses"]:
    shape(response, {"action": str, "body": dict}, "M5 response")
    call_response_shape(response["action"], response["body"])
require(sample["empty"] == {"code": 409, "body": {"error": "chua_co_hinh"}}, "wrong empty snapshot")
require(sample["ended"] == {"code": 404, "body": {"error": "no_live_call"}}, "wrong ended snapshot")
shape(sample["jpeg"], {"width": int, "height": int, "bytes": int}, "JPEG")
require((sample["jpeg"]["width"], sample["jpeg"]["height"]) == (480, 360), "wrong JPEG dimensions")
require(0 < sample["jpeg"]["bytes"] <= 512 * 1024, "unbounded JPEG")
print(f"M5_JSON_RESPONSES_OK={len(sample['responses'])}; M5_VIDEO_SNAPSHOT_OK=1; M5_JPEG_OK=1")
