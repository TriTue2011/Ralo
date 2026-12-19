#!/usr/bin/env python3
"""M9 catalog coverage and offline Python oracle. No network, no external imports.

--refresh svc|zca regenerates declarations/fixtures from the local reference only.
The expected request bodies execute Python builders, independently of Rust templates.
"""
import argparse
import ast
from collections import Counter
from datetime import datetime, timezone
import json
import logging
from pathlib import Path
import re
import subprocess
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "tham-khao/python-app/zalo_pc_app"
TABLE = ROOT / "src/rest/svc_catalog.json"
HOSTS = {"conversation": "convers", "group_board": "board", "file": "file",
         **{k: k for k in ("chat", "group", "profile", "friend", "alias", "label", "sticker")}}
RAW_BUILDERS = {
    "translateMessage": "translate",
    "translateMessageSuggest": "translate_suggest",
    "updateTranslateSetting": "update_translate_setting",
}
TEMPLATE_EXPR_OPS = {"lit", "now", "ctx", "arg", "arg_or_ctx", "bool01", "str", "num", "json", "join", "phones"}
RAW_PREFIX_REPLACE = re.compile(r'''[A-Za-z_][A-Za-z0-9_-]*\.replace\(/\^[A-Za-z0-9_-]+/, (?:"[^"\\$\r\n]*"|'[^'\\$\r\n]*')\)''')
IMPLEMENTED_MODES = ("wire", "zca", "legacy", "native", "multistep", "upload")
HANDLER_MODES = IMPLEMENTED_MODES + ("manual", "mobile_only")
BOOL_MODES = ("legacy", "native", "multistep", "upload", "mobile_only")


def entry_handler_mode(name, entry):
    """Return the unique handler mode of a svc_catalog.json entry and check types."""
    for key in BOOL_MODES:
        if key in entry:
            assert type(entry[key]) is bool, (name, key, type(entry[key]).__name__)
    if "manual" in entry:
        assert type(entry["manual"]) is str and bool(entry["manual"]), (name, "manual")
    modes = [k for k in HANDLER_MODES if entry.get(k)]
    assert len(modes) == 1, (name, modes)
    return modes[0]


def valid_template_expr(expr):
    if not isinstance(expr, list) or not expr or not isinstance(expr[0], str):
        return False
    if expr[0] in TEMPLATE_EXPR_OPS:
        return True
    return expr[0] == "raw" and len(expr) == 2 and isinstance(expr[1], str) and RAW_PREFIX_REPLACE.fullmatch(expr[1]) is not None


SECURITY = {
    "parse_link": "Xử lý URL ngoài cần ghim DNS và chặn chuyển hướng; endpoint Zalo tự tải URL nên chưa bảo đảm được chính sách source.rs.",
    "change_group_avatar": "Tải avatar lên từ tệp/URL cần multipart và kiểm nguồn bằng DNS ghim; JSON gateway chưa có đường upload được duyệt.",
    "change_account_avatar": "Upload và thay ảnh nhận diện tài khoản; cần chủ máy duyệt thay đổi tài khoản và đường tải tệp/URL.",
    "update_hidden_convers_pin": "Thay mã PIN bảo vệ hội thoại ẩn có thể thay quyền truy cập nội dung riêng; cần chủ máy duyệt.",
    "reset_hidden_convers_pin": "Xóa mã PIN bảo vệ hội thoại ẩn làm mất lớp bảo vệ nội dung; cần chủ máy duyệt.",
    "delete_avatar": "Xóa ảnh nhận diện của tài khoản; thao tác tài khoản phải được chủ máy duyệt.",
    "reuse_avatar": "Thay ảnh nhận diện tài khoản bằng ảnh cũ; thao tác tài khoản phải được chủ máy duyệt.",
    "register_trial_biz_account": "Kích hoạt gói Business và đổi trạng thái thuê bao tài khoản; cần chủ máy duyệt.",
    "push_profile_verification_message": "Khởi động xác minh danh tính/hồ sơ thương mại của tài khoản; cần chủ máy duyệt.",
    "export_session": "Xuất phiên chứa cookie và khóa AES có thể cho phép chiếm phiên; không trả phiên qua gateway.",
    "get_cookie": "Cookie xác thực cho phép dùng phiên đăng nhập; không trả cookie qua gateway.",
    "get_context": "Context nội bộ chứa cookie/khóa và thông tin phiên; không trả context qua gateway.",
    "scan_u_r_l": "Nhận URL ngoài để quét; chưa có kiểm DNS ghim, chặn metadata/loopback và chuyển hướng cho nguồn này.",
    "upload_attachment": "Nguồn tệp/URL upload có thể đọc tệp cục bộ hoặc truy cập mạng nội bộ; chưa có đường upload được duyệt.",
    "upload_backup_chunk": "Tải phân mảnh sao lưu lên bằng BodyInit/multipart, khác JSON đã mã hóa; chưa có đường upload được duyệt.",
    "upload_product_photo": "Tải ảnh sản phẩm từ tệp/URL có thể đọc tệp cục bộ hoặc mạng nội bộ; chưa có đường upload được duyệt.",
}
TECHNICAL = {}


def registry_host(entry):
    # Python ZcaApi._domain: PC hosts first, otherwise session map then fixed fallback.
    if entry.get("service") in HOSTS:
        return HOSTS[entry["service"]]
    assert entry.get("service"), entry["name"]
    return {"service": entry["service"], "fallback": entry.get("fixed_domain")}


def load_python(name):
    tree = ast.parse((SOURCE / name).read_text())
    tree.body = [n for n in tree.body if not isinstance(n, (ast.Import, ast.ImportFrom))]
    protocol = SimpleNamespace(LANGUAGE="vi", AVATAR_SIZE=160, new_client_id=lambda: 1700000000123)
    ns = {"json": json, "logging": logging, "time": SimpleNamespace(time=lambda: 1700000000.123),
          "datetime": datetime, "timezone": timezone, "protocol": protocol, "re": re,
          "os": SimpleNamespace(path=SimpleNamespace(join=lambda *a: "unused", dirname=lambda p: "unused", abspath=lambda p: p)),
          "__file__": str(SOURCE / name)}
    exec(compile(tree, str(SOURCE / name), "exec"), ns)
    return ns


def fixture_input(spec, full=True):
    special = {"phone": "+84900000000", "remind_time": "2027-01-15T22:00:00+07:00", "options": "fake-a,fake-b",
               "label_data": [{"id": "fake-label", "text": "fake-title"}], "pinned": True, "hidden": True,
               "silent": True, "pin_act": True, "is_block_feed": True, "allow_multi_choices": True,
               "allow_add_new_option": False, "hide_vote_preview": True, "is_anonymous": True,
               "link": "https://example.invalid/fake", "gender": "1", "dob": "2000-01-01",
               "blockName": "1", "status": "1", "setting_type": "show_online_status", "duration": "0",
               "version": "7", "count": "17", "page": "2", "ttl": "86400000", "expired_time": "1800000000000"}
    out = {}
    for field in spec["fields"]:
        key = field["key"]
        if not full and not field.get("required"):
            continue
        if key in special:
            out[key] = special[key]
        elif key in ("msg_id", "cli_msg_id", "qmsg_cli_id", "qmsg_type", "qmsg_ts", "msg_type", "r_type", "sticker_id", "sticker_type", "sticker_album", "cate_id", "poll_id", "option_ids", "reminder_id", "topic_id", "item_ids", "item_id", "user_ids", "member_ids", "member_id", "user_id", "friend_id", "owner_id"):
            out[key] = "123"
        elif key == "icon":
            out[key] = "heart"
        elif key == "type":
            continue
        else:
            out[key] = "fake-text"
    return out


def refresh_svc(table, names):
    py = load_python("services.py")
    def spec(action, thread, endpoint, params=None, **extra):
        table[action] = {"thread": thread, "wire": {"endpoint": endpoint, **({"params": params} if params is not None else {}), **extra}}
    spec("send_sticker", "both", ["POST","chat","/api/message/sticker"],
         {"toid":["thread"], "stickerId":["id","sticker_id"], "cateId":["value","cate_id",""], "type":["value","sticker_type",""],"clientId":["client_id"],"imei":["imei"],"ttl":["int","ttl",0]},
         group=["POST","group","/api/group/sticker"],group_params={"grid":["thread"], "stickerId":["id","sticker_id"], "cateId":["value","cate_id",""], "type":["value","sticker_type",""],"clientId":["client_id"],"imei":["imei"],"ttl":["int","ttl",0]})
    spec("delete_chat","both",["POST","chat","/api/message/deleteconver"],
         {"toid":["thread"],"onlyMe":1,"imei":["imei"],"cliMsgId":["optional_int","cli_msg_id"],"conver":["optional_text","conver"]},
         group=["POST","group","/api/group/deleteconver"],group_params={"grid":["thread"],"onlyMe":1,"imei":["imei"],"cliMsgId":["optional_int","cli_msg_id"],"conver":["optional_text","conver"]})
    for action,builder,thread,endpoint in [
        ("update_profile","profile","none",["POST","profile","/api/social/profile/update"]),
        ("update_settings","settings","none",["GET","auth","/api/setting/update"]),
        ("set_mute","mute","both",["POST","profile","/api/social/profile/setmute"]),
        ("set_hidden_conversations","hidden","both",["POST","convers","/api/hiddenconvers/add-remove"]),
        ("add_unread_mark","unread_add","both",["POST","convers","/api/conv/addUnreadMark"]),
        ("remove_unread_mark","unread_remove","both",["POST","convers","/api/conv/removeUnreadMark"]),
        ("set_pinned_conversation","pin","both",["POST","convers","/api/pinconvers/update"]),
        ("update_group_settings","group_settings","group",["POST","group","/api/group/setting/update"]),
    ]: spec(action,thread,endpoint,builder=builder)
    for action,verb in [("create_reminder","create"),("edit_reminder","update")]:
        spec(action,"both",["POST","board",f"/api/board/oneone/{verb}"],builder="reminder_create" if verb=="create" else "reminder_edit",group=["POST","board",f"/api/board/topic/{verb}"])
    qm = {"service": "quick_message", "fallback": None}
    spec("add_quick_message", "none", ["GET", qm, "/api/quickmessage/create"],
         {"keyword": ["text", "keyword"], "message": ["text", "title"], "imei": ["imei"]})
    spec("get_quick_message", "none", ["GET", qm, "/api/quickmessage/list"],
         {"version": 0, "lang": 0, "imei": ["imei"]})
    spec("remove_quick_message", "none", ["GET", qm, "/api/quickmessage/delete"],
         {"itemIds": ["csv", "item_ids"]})
    spec("update_quick_message", "none", ["GET", qm, "/api/quickmessage/update"],
         {"itemId": ["id", "item_id"], "keyword": ["text", "keyword", ""], "message": ["text", "title", ""]})
    spec("get_settings", "none", ["GET", "auth", "/api/setting/me"], no_params=True)
    spec("update_auto_delete_chat", "both", ["POST_QUERY", "convers", "/api/conv/autodelete/updateConvers"],
         {"threadId": ["thread"], "isGroup": ["group", 1, 0], "ttl": ["int", "ttl"], "clientLang": "vi"})
    table["get_unread_mark"]["wire"]["params"] = {}
    table["vote_poll"]["thread"] = "group"
    for action in names:
        if table.get(action, {}).get("native") or table.get(action, {}).get("multistep"):
            continue
        source = py["OPS"][action]
        prev = table.get(action, {})
        if action in SECURITY or action in TECHNICAL:
            table[action] = {"manual": (SECURITY | TECHNICAL)[action], "manual_category": "security" if action in SECURITY else "technical"}
        elif action == "get_stickers":
            table[action] = {
                "thread": source["thread"],
                "label": source["label"],
                "group": source["group"],
                "fields": source["fields"],
                "danger": source["danger"],
                "kind": "svc",
                "cases": prev.get("cases", []),
                "wire": prev.get("wire", {"endpoint": ["GET", "sticker", "/api/message/sticker/category/list"], "raw_empty_params": True}),
            }
            continue
        entry=table[action]
        entry.update({k:source[k] for k in ("thread","label","group","fields","danger")})
        entry["kind"]="svc"
        entry["cases"]=[]
        if "manual" in entry:
            continue
        for full in (False,True):
            for kind in (["user","group"] if source["thread"]=="both" else ["group" if source["thread"]=="group" else "user"]):
                data=fixture_input(source,full)
                if source["thread"]!="none":data.update(thread_id="fake-thread",type=kind)
                if action=="update_profile" and not full:data["name"]="fake-text"
                if action=="update_group_settings":data={"thread_id":"fake-thread","type":"group","blockName":"1"}
                if action=="set_pinned_conversation":data["pinned"]=full
                params={**data,"_imei":"fake-device","_uid":"fake-own"}
                reads=[]
                if action=="set_pinned_conversation":
                    params.update(_pin_version=7,_pin_conversations=["ufake-other"]+(["gfake-thread" if kind=="group" else "ufake-thread"] if full else []))
                    reads=[{"path":"/api/pinconvers/list","method":"GET","body":{"imei":"fake-device"},"reply":{"version":7,"conversations":["m1","ufake-other"]}}]
                if action=="update_group_settings":
                    params["_group_setting"]={k:0 for k in py["GROUP_SETTING_KEYS"]}
                    params["_group_setting"]["lockCreatePoll"]=1
                    reads=[{"path":"/api/group/getmg","method":"POST","body":{"grids":["fake-thread"],"avatar_size":160,"member_avatar_size":160,"mpage":1,"mcount":50,"imei":"fake-device"},"reply":{"gridInfoMap":{"fake-thread":{"setting":params["_group_setting"]}}}}]
                if entry.get("legacy"):
                    continue  # existing stateful message tests cover these independently
                expected=source["body_fn"](params,"fake-thread" if source["thread"]!="none" else "",kind)
                _,path,_=py["_resolve"](action,source,kind)
                entry["cases"].append({"input":data,"method":source["method"],"path":path,"body":expected,"reads":reads,"no_params":source.get("no_params",False)})


def refresh_zca(table,names):
    py=load_python("zca_api.py")
    registry=json.loads((SOURCE/"zca_registry.json").read_text())["apis"]
    by={re.sub(r"(?<!^)(?=[A-Z])","_",e["name"]).lower():e for e in registry}
    for name in sorted(names):
        existing=table.get(name,{})
        if existing.get("native") or existing.get("multistep"):
            continue
        e=by[name]
        entry={"kind":"zca","thread":"none","group":e["domain"],"label":e["summary"],"fields":[],"danger":e["danger"],"cases":[],"python_name":e["name"]}
        reason=SECURITY.get(name) or (e.get("reason") if e["mode"]=="manual" and not existing.get("zca") else None)
        if reason:
            entry["manual"]=reason
            entry["manual_category"]="registry" if e["mode"]=="manual" else "security"
        elif existing.get("zca") and e["mode"]=="manual":
            entry=existing
        else:
            host = registry_host(e)
            defaults=py["signature_defaults"](e.get("signature"))
            entry["zca"]={"endpoint":[e.get("method","GET"),host,e["path"]],"mode":e["mode"],"danger":e["danger"],"args":e.get("args",[]),"defaults":defaults,"params":e.get("params",{}),"encrypted":e.get("encrypted",True),"query":e.get("query",{})}
            if e["mode"]=="raw":
                inputs = [{"params": {"fake": "value"}, "confirm": True}]
                if e["name"] == "translateMessageAuto":
                    inputs = [{"params": {"reqId": "fake-request", "threadId": "fake-thread", "type": 1,
                                          "srcLang": "vi", "desLang": "en", "msgs": [{"text": "fake-text",
                                          "metadata": {"immutableItems": []}}]}}]
                if builder := RAW_BUILDERS.get(e["name"]):
                    entry["zca"]["builder"] = builder
                    if builder == "update_translate_setting":
                        inputs += [
                            {"threadId": "fake-thread", "settings": {"auto": False, "suggest": True, "srcLang": "vi", "desLang": "en"}},
                            {"threadId": "fake-thread", "type": "group", "settings": '{"auto":true,"srcLang":"en","desLang":"vi"}'},
                        ]
                    else:
                        fields = {"threadId": "fake-thread", "srcLang": "vi", "desLang": "en", "text": "fake-text"}
                        if builder == "translate":
                            fields["msgId"] = "fake-message"
                        inputs += [fields, {**fields, "type": "group", "reqId": "fake-request",
                                            "immutableItems": '[{"value":"fake-item"}]'}]
                for data in inputs:
                    expected = py["build_params"](e, data, {"imei": "fake-device", "uid": "fake-own", "language": "vi"})
                    entry["cases"].append({"input":data,"method":e.get("method","GET"),"path":e["path"],"body":expected,"reads":[]})
            else:
                for full in (False,True):
                    data={"confirm":True}
                    for a in e.get("args",[]):
                        if not full and not a["required"]:continue
                        t=a["type"].replace(" ","")
                        data[a["name"]]=(["fake-id"] if t.endswith("[]") or t.startswith("Array") else "3" if t.startswith("number") else True if t.startswith("boolean") else "fake-text" if t.startswith("string") else {"fake":"value"})
                    expected=py["build_params"](e,data,{"imei":"fake-device","uid":"fake-own","language":"vi"})
                    entry["cases"].append({"input":data,"method":e.get("method","GET"),"path":e["path"],"body":expected,"reads":[]})
                if not e.get("encrypted",True):
                    data={"params":{"fake":"a & +/Tiếng Việt","n":3,"flag":True,"nested":{"fake":1},"list":[]},"confirm":True}
                    expected=py["build_params"](e,data,{"imei":"fake-device","uid":"fake-own","language":"vi"})
                    entry["cases"].append({"input":data,"method":"GET","path":e["path"],"body":expected,"reads":[]})
                edge_inputs={
                    "removePersonalMedia":[{"mediaType":"media","mediaId":["fake-id",123],"confirm":True}],
                    "deleteBankAccount":[{"accountId":"9007199254740993","isDefault":False,"confirm":True},
                                         {"accountId":9007199254740993,"isDefault":False,"confirm":True}],
                }
                for data in edge_inputs.get(e["name"],[]):
                    expected=py["build_params"](e,data,{"imei":"fake-device","uid":"fake-own","language":"vi"})
                    entry["cases"].append({"input":data,"method":e["method"],"path":e["path"],"body":expected,"reads":[]})
        table[name]=entry
        for case in entry["cases"]:
            case.update(encrypted=e.get("encrypted",True), query=e.get("query",{}))


def manual_counts(table, registry):
    counts=Counter(registry=0, security=0, technical=0)
    for name, entry in table.items():
        if not entry.get("manual"): continue
        if entry["kind"]=="zca" and registry[entry["python_name"]]["mode"]=="manual":
            category="registry"
        elif name in TECHNICAL or "accessor" in entry["manual"] or "transport" in entry["manual"]:
            category="technical"
        else:
            category="security"
        assert entry.get("manual_category",category)==category, name
        counts[category]+=1
    return counts


def binary_check(base, user, password):
    from kiem_hop_dong import Client
    table=json.loads(TABLE.read_text())
    client=Client(base)
    for name in table:
        status,_,body=client.request("POST",f"/api/svc/{name}",{})
        assert status==401 and body=={"error":"chua_dang_nhap_app"}, name
    assert client.request("POST","/api/app/login",{"username":user,"password":password})[0]==200
    for name in table:
        status,_,body=client.request("POST",f"/api/svc/{name}",{})
        assert status==401 and body=={"error":"chua_dang_nhap"}, name
    observed=json.loads((ROOT/"target/m9-svc-observed.json").read_text())
    cases=sum(len(e["cases"]) for e in table.values())
    assert observed=={"declarations":len(table),"oracle_cases":cases}, observed
    print(f"SVC_BINARY_AUTH_OK={len(table)}; AUTH_LAYERS=2")
    print(f"M9_FAKE_ZALO_OK=1; declarations={len(table)}; oracle_cases={cases}")


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list",action="store_true")
    parser.add_argument("--refresh",choices=["svc","zca","all"])
    parser.add_argument("--report",action="store_true",help="ghi số đo và lý do từng mục manual vào docs/M9.md")
    parser.add_argument("--compare-ref",help="đo manual trước/sau từ bảng ở commit cục bộ")
    parser.add_argument("--binary",nargs=3,metavar=("BASE_URL","USER","PASSWORD"))
    args=parser.parse_args()
    if args.binary:
        binary_check(*args.binary)
        return
    catalog=json.loads((ROOT/"tham-khao/python-app/ha_zalo_call/catalog.json").read_text())
    groups={kind:{e["action"] for e in catalog if e["kind"]==kind} for kind in ("svc","zca")}
    actual=(ROOT/"src/rest/svc_actions.txt").read_text().split()
    assert len(actual)==len(set(actual))
    assert set(actual)==groups["svc"]|groups["zca"]
    table=json.loads(TABLE.read_text())
    if args.refresh:
        for kind in ("svc","zca") if args.refresh=="all" else (args.refresh,):
            (refresh_svc if kind=="svc" else refresh_zca)(table,groups[kind])
        # One action per line keeps endpoint and source-derived fixtures reviewable together.
        TABLE.write_text("{\n"+",\n".join("  "+json.dumps(k)+":"+json.dumps(v,ensure_ascii=False,separators=(",",":")) for k,v in sorted(table.items()))+"\n}\n")
    assert set(table)==set(actual),f"missing declarations: {sorted(set(actual)-set(table))}"
    services=load_python("services.py")
    registry=json.loads((SOURCE/"zca_registry.json").read_text())["apis"]
    registry={e["name"]:e for e in registry}
    for name,e in table.items():
        mode=entry_handler_mode(name,e)
        assert e.get("thread") in ("none","user","group","both")
        if mode in ("wire","zca"):
            assert e.get("cases"),f"missing independent oracle: {name}"
        if "wire" in e:
            source=services["OPS"][name]
            for key,thread in (("endpoint","user"),("group","group")):
                if key not in e["wire"]:continue
                domain,path,_=services["_resolve"](name,source,thread)
                host = {"service": domain, "fallback": None} if domain == "quick_message" else "convers" if domain=="convers_web" else domain
                assert e["wire"][key]==[source["method"],host,path],name
            assert e["wire"].get("no_params",False)==source.get("no_params",False),name
            assert e["thread"]==source["thread"],name
        if "manual" in e:
            category=e["manual_category"]
            assert category in ("registry","security","technical"),name
            if category=="registry":assert e["kind"]=="zca" and registry[e["python_name"]]["mode"]=="manual",name
            if category=="security":assert e["manual"]==SECURITY[name],name
            if category=="technical":assert e["manual"]==TECHNICAL[name],name
        if "zca" in e:
            source=registry[e["python_name"]]
            assert e["zca"]["mode"]==source["mode"] in ("raw","template"),name
            assert e["zca"].get("builder")==RAW_BUILDERS.get(source["name"]),name
            assert e["zca"]["endpoint"]==[source.get("method","GET"),registry_host(source),source["path"]],name
            assert e["zca"]["encrypted"]==source.get("encrypted",True),name
            assert e["zca"]["query"]==source.get("query",{}),name
            if e["zca"]["mode"]=="template":
                assert all(valid_template_expr(v) for v in e["zca"]["params"].values()),name
    for kind,names in groups.items():
        done=sorted(n for n in names if n in table and any(table[n].get(k) for k in IMPLEMENTED_MODES))
        mobile_only=sorted(n for n in names if n in table and table[n].get("mobile_only"))
        manual=sorted(n for n in names if n in table and table[n].get("manual"))
        pending=sorted(names-set(done)-set(mobile_only)-set(manual))
        print(f"{kind}: implemented={len(done)}/{len(names)}; mobile_only={len(mobile_only)}; manual={len(manual)}; pending={len(pending)}")
        if args.list:
            for label,items in (("implemented",done),("mobile_only",mobile_only),("manual",manual),("pending",pending)):print(f"{kind} {label}: {' '.join(items)}")
    print(f"SVC_CATALOG_OK=1; declarations={len(table)}; distinct={len(actual)}; oracle_cases={sum(len(e.get('cases',[])) for e in table.values())}")
    counts=manual_counts(table,registry)
    total_registry=sum(e["mode"]=="manual" for e in registry.values())
    catalog_registry=sum(registry[e["python_name"]]["mode"]=="manual" for e in table.values() if e["kind"]=="zca")
    print(f"REGISTRY_MANUAL={total_registry}/{len(registry)}; CATALOG_REGISTRY_MANUAL={catalog_registry}/{len(groups['zca'])}")
    print("MANUAL_AFTER="+json.dumps(counts,sort_keys=True))
    before=None
    before_table=None
    if args.compare_ref:
        before_table=json.loads(subprocess.check_output(["git","show",f"{args.compare_ref}:src/rest/svc_catalog.json"],cwd=ROOT,text=True))
        before=manual_counts(before_table,registry)
        print("MANUAL_BEFORE="+json.dumps(before,sort_keys=True))
    if args.report:
        path=ROOT/"docs/M9.md"
        marker="\n## Số đo bảng thực thi\n"
        plan=path.read_text().split(marker)[0]
        lines=["", "## Số đo bảng thực thi", "", "Sinh bằng `python3 -B tests/contract/kiem_svc_catalog.py --report`; số thực thi chỉ tính `wire`/`legacy`/`zca`/`native`/`multistep`/`upload`, không tính `manual` và `mobile_only`.", "", "| Loại | Tổng | Thực thi | Chỉ ĐT | Manual | Chưa có mục |", "|---|---:|---:|---:|---:|---:|"]
        for kind,names in groups.items():
            done=sum(any(table[n].get(k) for k in IMPLEMENTED_MODES) for n in names)
            mobile_only=sum(bool(table[n].get("mobile_only")) for n in names)
            manual=sum(bool(table[n].get("manual")) for n in names)
            lines.append(f"| {kind} | {len(names)} | {done} | {mobile_only} | {manual} | {len(names)-done-mobile_only-manual} |")
        lines.extend(["",f"Registry toàn bộ: {total_registry}/{len(registry)} manual; tập HA: {catalog_registry}/{len(groups['zca'])}.","","| Nguồn manual | Trước | Sau |","|---|---:|---:|"])
        for category in ("registry","security","technical"):
            lines.append(f"| {category} | {before[category] if before else '—'} | {counts[category]} |")
        if before_table:
            lines.extend(["", "### Từng mục manual đã mở so với mốc trước", "", "| Action | Loại | Chế độ mới | Điểm nối |", "|---|---|---|---|"])
            for name,entry in sorted(table.items()):
                if before_table.get(name, {}).get("manual") and not entry.get("manual"):
                    if entry.get("native"):
                        mode = "native"
                        lines.append(f"| `{name}` | {entry['kind']} | {mode} | `POST /api/svc/{name}` |")
                    elif entry.get("multistep"):
                        lines.append(f"| `{name}` | {entry['kind']} | multistep | `multistep` |")
                    elif entry.get("legacy"):
                        lines.append(f"| `{name}` | {entry['kind']} | legacy | `POST /api/svc/{name}` |")
                    elif entry.get("upload"):
                        lines.append(f"| `{name}` | {entry['kind']} | upload | `POST /api/svc/{name}` |")
                    elif entry.get("mobile_only"):
                        lines.append(f"| `{name}` | {entry['kind']} | mobile_only | `POST /api/svc/{name}` |")
                    else:
                        mode="wire" if entry.get("wire") else entry["zca"]["mode"]
                        endpoint=(entry.get("wire") or entry.get("zca"))["endpoint"]
                        lines.append(f"| `{name}` | {entry['kind']} | {mode} | `{endpoint[0]} {endpoint[2]}` |")
        lines.extend(["", "### Các nhóm đã làm", "", "| Loại / nhóm | Thực thi | Manual |", "|---|---:|---:|"])
        counts=Counter((e["kind"],e["group"],"manual" if e.get("manual") else "done") for e in table.values())
        for kind,group in sorted({(e["kind"],e["group"]) for e in table.values()}):
            lines.append(f"| {kind} / {group} | {counts[kind,group,'done']} | {counts[kind,group,'manual']} |")
        lines.extend(["", "### Mục manual và lý do", "", "Các mục này trả HTTP 409 `status:manual`, không gửi yêu cầu Zalo và không được tính là chức năng đã thực thi. Registry được phân loại trước; security là phần Rust thêm ngoài manual gốc.", "", "| Action | Loại | Nguồn | Lý do |", "|---|---|---|---|"])
        for name,e in sorted(table.items()):
            if e.get("manual"):lines.append(f"| `{name}` | {e['kind']} | {e['manual_category']} | {e['manual']} |")
        lines.extend([
            "", "### Khác Python và giới hạn", "",
            "- Giá trị sai kiểu tại biên JSON trả 400. Lỗi HTTP và lỗi ở hai lớp phản hồi Zalo trả 502, giữ mã số và bỏ thông báo có thể chứa dữ liệu nhạy cảm.",
            "- `parse_link` ở trạng thái manual vì không thể ghim DNS cho việc tải URL diễn ra tại máy chủ Zalo.",
            "- GET không params, POST_QUERY, query bổ sung, GET tham số không mã hóa, AES chuỗi rỗng và domain theo service map đã có transport.",
            "- Domain PC được ưu tiên như Python; các dịch vụ khác lấy map phiên trước rồi mới dùng fixed_domain trong registry. Thiếu cả hai trả 409 unsupported. Domain bị chặn trả 502 và không gửi mạng.",
            "- `translate_message` và `translate_message_suggest` có builder tương ứng với Python. `translate_message_auto` cần object `params`. Kết quả dịch bất đồng bộ chưa được kiểm.",
            "- Ba action group_cloud_message trả dữ liệu tin nhắn nhóm qua phiên, không cấp viewer key hay tải URL ngoài; đã bỏ chặn chỉ dựa vào tên cloud. Các API zcloud manual giữ nguyên chế độ registry.",
            "- `GET /api/svc/catalog` thuộc `info_api.rs` vẫn là snapshot M6 có 9 trạng thái supported. Các số liệu M9 ở đây đo đường POST.",
            "- Các lệnh gọi upstream được kiểm bằng Zalo giả. Chưa kiểm trên Zalo thật.",
            "", "### Cách kiểm", "",
            "- Test Rust giải mã yêu cầu gửi đến Zalo giả và đối chiếu phương thức, đường dẫn và tham số với Python. Ca kiểm gồm JSON lồng, cả user và group, thao tác đọc trước khi ghi, mã lỗi và hai lớp xác thực.",
            "- Checker catalog bắt buộc đủ 328 khai báo và đúng một chế độ cho mỗi mục. Số ca đối chiếu lấy từ bảng.",
            "- Chạy ba lệnh `./build.sh check`, `test` và `build`, rồi chạy kiểm hợp đồng trong cây dự án trên nhị phân thử cổng 8099.",
        ])
        path.write_text(plan+"\n".join(lines)+"\n")


if __name__=="__main__":main()
