#!/usr/bin/env python3
"""Chụp gói Python THẬT gửi cho các dịch vụ nhắn tin cốt lõi (thu hồi, xoá, chuyển tiếp, trích dẫn, thả cảm xúc, đã xem) để Rust đối chiếu từng trường.
Dùng bản Python trong tham-khao-py/ (không sửa). Chặn mã hoá + mạng: ghi lại (phương thức, đường dẫn, tham số trước khi mã hoá).
    python3 tools/sinh_svc_core_vectors.py > tests/contract/svc-core-vectors.json
Trường thay đổi mỗi lần gọi (clientId, cliMsgId ngẫu nhiên) được thay bằng chuỗi "<ngẫu nhiên>" để so khớp ổn định."""
import json, os, re, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "tham-khao-py"))
from zalo_pc_app import services as S

captured = []
last = {}
def fake_aes(key, raw):                       # Services._aes: ghi tham số TRƯỚC khi mã hoá
    last["params"] = json.loads(raw) if isinstance(raw, str) else raw
    return "ENC"
S.session_aes_encrypt = fake_aes
def _record(method, url):
    u = re.match(r"(https?://[^/]+)([^?]*)", url)
    captured.append({"method": method, "host": u.group(1) if u else "", "path": u.group(2) if u else url, "params": last.pop("params", None)})
def fake_get(url, timeout=30):
    _record("GET", url); return 200, {"error_code": 0, "data": ""}
def fake_post(url, data=None, timeout=30, **k):
    _record("POST", url); return 200, {"error_code": 0, "data": ""}

def run(action, params, service_map=None):
    captured.clear()
    svc = S.Services(fake_get, fake_post, "fake-device", "a" * 44, service_map=service_map or {"reaction": ["https://reaction.example"]})
    svc.uid = "fake-own"
    try: svc.dispatch(action, params)
    except Exception as e: return {"error": type(e).__name__ + ": " + str(e)[:100], "captured": list(captured)}
    return {"captured": list(captured)}

CASES = [
    ("undo_message", "user", {"thread_id": "peer-1", "type": "user", "msg_id": "111", "cli_msg_id": "222"}),
    ("undo_message", "group", {"thread_id": "grp-1", "type": "group", "msg_id": "111", "cli_msg_id": "222"}),
    ("undo_message", "user", {"thread_id": "peer-1", "type": "user", "msg_id": "111"}),
    ("delete_message", "user", {"thread_id": "peer-1", "type": "user", "msg_id": "111", "cli_msg_id": "222"}),
    ("delete_message", "group", {"thread_id": "grp-1", "type": "group", "msg_id": "111", "cli_msg_id": "222", "owner_id": "own-9", "only_me": False}),
    ("quote_message", "user", {"thread_id": "peer-1", "type": "user", "msg_id": "111", "text": "tra loi", "qmsg_owner": "peer-1", "qmsg_cli_id": "222", "qmsg_type": 1, "qmsg_ts": 1700000000000, "qmsg": "noi dung goc"}),
    ("quote_message", "group", {"thread_id": "grp-1", "type": "group", "msg_id": "111", "text": "tra loi", "qmsg_owner": "peer-1", "qmsg": "noi dung goc"}),
    ("add_reaction", "user", {"thread_id": "peer-1", "type": "user", "icon": "heart", "msg_id": "111", "cli_msg_id": "222"}),
    ("add_reaction", "group", {"thread_id": "grp-1", "type": "group", "icon": "like", "msg_id": "111", "cli_msg_id": "222", "msg_type": 2}),
    ("forward_message", "user", {"message": "chuyen tiep", "dest_thread_ids": ["peer-2"], "type": "user"}),
    ("forward_message", "group", {"message": "chuyen tiep", "dest_thread_ids": ["g-2", "g-3"], "type": "group", "ttl": 5000}),
    ("mark_seen", "user", {"thread_id": "peer-1", "type": "user", "msg_ids": ["111"]}),
]
RANDOM_ANY = {"clientId"}                     # ngẫu nhiên ở mọi cấp
RANDOM_TOP = {"cliMsgId"}                     # chỉ ngẫu nhiên ở cấp ngoài cùng (trong msgs[] là mã tin thật do người gọi đưa vào)
def scrub(v, top=True):
    if isinstance(v, dict): return {k: ("<ngau nhien>" if (k in RANDOM_ANY or (top and k in RANDOM_TOP)) else scrub(x, False)) for k, x in v.items()}
    if isinstance(v, list): return [scrub(x, False) for x in v]
    if isinstance(v, str):
        try:
            j = json.loads(v)
            if isinstance(j, (dict, list)): return json.dumps(scrub(j, False), sort_keys=True, ensure_ascii=False)
        except ValueError: pass
    return v
out = []
for action, kind, params in CASES:
    r = run(action, params)
    out.append({"action": action, "kind": kind, "input": params, **{k: scrub(v) for k, v in r.items()}})
json.dump(out, sys.stdout, ensure_ascii=False, indent=1, sort_keys=True)
