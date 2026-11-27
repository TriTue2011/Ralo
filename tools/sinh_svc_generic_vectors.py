#!/usr/bin/env python3
"""Sinh ca golden cho các dịch vụ catalog CHƯA có ca: điền mỗi trường bắt buộc một giá trị giả, chạy Python thật (tham-khao-py), ghi (phương thức, đường dẫn, tham số).
Chỉ ghi dịch vụ mà Python gửi được đúng MỘT lời gọi HTTP; còn lại (cuộc gọi/WebSocket/đa bước) liệt kê ở stderr để xử lý riêng."""
import json, os, re, sys
sys.path.insert(0, os.path.dirname(__file__)); 
import importlib.util
spec = importlib.util.spec_from_file_location("core", os.path.join(os.path.dirname(__file__), "sinh_svc_core_vectors.py"))
# dùng lại phần chặn của bộ sinh lõi nhưng không chạy CASES: nạp nguồn, cắt phần chạy
src = open(spec.origin, encoding="utf-8").read().split("CASES = [")[0] + "\nRANDOM_ANY={'clientId'}\nRANDOM_TOP={'cliMsgId'}\n" + open(spec.origin, encoding="utf-8").read().split("RANDOM_ANY = {")[1].join(["RANDOM_ANY = {", ""]).split("out = []")[0]
ns = {"__file__": spec.origin}; exec(compile(src, "core", "exec"), ns)
cat = json.load(open(os.path.join(os.path.dirname(__file__), "..", "src", "rest", "svc_catalog.json"), encoding="utf-8"))
out, skipped = [], []
for action, spec_ in cat.items():
    if spec_.get("cases"): continue
    params = {"thread_id": "peer-1", "type": "user"}
    for f in spec_.get("fields", []):
        if f.get("required"): params[f["key"]] = "9001" if re.search(r"(id|uid)$", f["key"]) else "v-" + f["key"]
    r = ns["run"](action, params)
    cap = r.get("captured", [])
    if len(cap) == 1 and "error" not in r: out.append({"action": action, "kind": "generic", "input": params, "captured": [ns["scrub"](cap[0])]})
    else: skipped.append((action, r.get("error", "%d lời gọi" % len(cap))))
json.dump(out, sys.stdout, ensure_ascii=False, indent=1, sort_keys=True)
print("%d ca sinh được, %d bỏ qua:" % (len(out), len(skipped)), file=sys.stderr)
for a, why in skipped: print("  ", a, "-", why, file=sys.stderr)
