#!/usr/bin/env python3
"""Kiểm docker/loader.sh (add-on Zalo Rust, kho riêng) trên máy chủ GitHub GIẢ — đi qua đúng script thật, không cần mạng.

Tình huống: tải lần đầu → chạy; token hỏng → chạy bản đã lưu; chưa có bản + không token → thoát 1 nói rõ lý do;
nhị phân không chạy được trên máy → từ chối; token KHÔNG bị gửi sang máy chủ tải chuyển hướng; bản ghim đã lưu → không gọi mạng;
token không lộ ra nhật ký; mất mạng → lý do «không kết nối được GitHub (mạng)», không phải mã 000000.
Chạy: python3 tests/contract/kiem_loader.py  (mã 0 = đạt)
"""
import http.server, io, json, os, socket, subprocess, sys, tarfile, tempfile, threading

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
LOADER = os.path.join(ROOT, "docker", "loader.sh")
TOKEN = "github_pat_GIA_" + "x" * 30
ARCH = {"x86_64": "amd64", "aarch64": "arm64"}[os.uname().machine]
ASSET = "zalo-rs-linux-%s.tar.gz" % ARCH
FAKE_BIN = '#!/bin/sh\n[ "$#" -eq 0 ] && exit 64\necho "BIN $*"\n'
FAKE_EP = '#!/bin/sh\necho "ENTRYPOINT version=$ZALO_PC_VERSION args=$* token=${ZALO_GITHUB_TOKEN:-}"\n'


def tgz(bin_text):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as t:
        for name, text in (("zalo-rs", bin_text), ("entrypoint.sh", FAKE_EP)):
            data = text.encode(); info = tarfile.TarInfo(name); info.size = len(data); info.mode = 0o755
            t.addfile(info, io.BytesIO(data))
    return buf.getvalue()


class State:
    calls = []; dl_auth = []; asset = tgz(FAKE_BIN); tag = "v0.2.1"; status = 200


def make(handler_kind, port_ref):
    class H(http.server.BaseHTTPRequestHandler):
        def log_message(self, *a): pass

        def do_GET(self):
            State.calls.append(self.path)
            if handler_kind == "dl":                       # máy chủ tải (khác cổng = khác máy)
                State.dl_auth.append(self.headers.get("Authorization"))
                self.send_response(200); self.end_headers(); self.wfile.write(State.asset); return
            if self.headers.get("Authorization") != "Bearer " + TOKEN or State.status != 200:
                self.send_response(401 if State.status == 200 else State.status); self.end_headers(); return
            if self.path.startswith("/repos/o/r/releases/"):
                rel = {"tag_name": State.tag, "assets": [{"name": ASSET, "url": "http://127.0.0.1:%d/asset/1" % port_ref[0]}]}
                body = json.dumps(rel).encode(); self.send_response(200); self.end_headers(); self.wfile.write(body); return
            if self.path == "/asset/1":
                self.send_response(302); self.send_header("Location", "http://127.0.0.1:%d/blob" % port_ref[1]); self.end_headers(); return
            self.send_response(404); self.end_headers()
    return H


def serve(kind, ports):
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), make(kind, ports))
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


def run(work, token=TOKEN, ref=""):
    env = dict(os.environ, ZALO_GITHUB_REPO="o/r", ZALO_GITHUB_API=API, ZALO_LOADER_DIR=os.path.join(work, "cache"),
               ZALO_LOADER_BIN=os.path.join(work, "bin"), ZALO_PC_OPTIONS_FILE=os.path.join(work, "options.json"))
    with open(env["ZALO_PC_OPTIONS_FILE"], "w") as f:
        json.dump({"github_token": token, "app_version": ref}, f)
    return subprocess.run(["bash", LOADER, "serve"], env=env, capture_output=True, text=True, timeout=60)


def run_mat_mang(work):
    """Máy chủ API không nghe (cổng vừa đóng): curl lỗi kết nối. Token qua biến môi trường để ca này không phụ thuộc jq."""
    s = socket.socket(); s.bind(("127.0.0.1", 0)); dead = s.getsockname()[1]; s.close()
    env = dict(os.environ, ZALO_GITHUB_REPO="o/r", ZALO_GITHUB_API="http://127.0.0.1:%d" % dead, ZALO_GITHUB_TOKEN=TOKEN,
               ZALO_APP_REF="latest", ZALO_LOADER_DIR=os.path.join(work, "cache"), ZALO_LOADER_BIN=os.path.join(work, "bin"),
               ZALO_PC_OPTIONS_FILE=os.path.join(work, "options.json"))
    return subprocess.run(["bash", LOADER, "serve"], env=env, capture_output=True, text=True, timeout=60)


ports = [0, 0]
api, dl = serve("api", ports), serve("dl", ports)
ports[0], ports[1] = api.server_address[1], dl.server_address[1]
API = "http://127.0.0.1:%d" % ports[0]
fails = []


def check(name, cond, detail=""):
    print(("ĐẠT  " if cond else "HỎNG ") + name + ("" if cond else " — " + detail))
    if not cond:
        fails.append(name)


with tempfile.TemporaryDirectory() as work:
    os.makedirs(os.path.join(work, "bin"))
    r = run(work)
    check("tải lần đầu rồi exec entrypoint của đúng bản", r.returncode == 0 and "ENTRYPOINT version=0.2.1 args=serve" in r.stdout, r.stdout + r.stderr)
    check("token không gửi sang máy chủ tải chuyển hướng", State.dl_auth == [None], repr(State.dl_auth))
    check("token không lộ ra nhật ký/biến môi trường", TOKEN not in r.stdout + r.stderr and "token=\n" in r.stdout + "\n", r.stdout)
    r = run(work, token="github_pat_SAI_" + "y" * 30)
    check("token sai ⇒ chạy bản đã lưu", r.returncode == 0 and "version=0.2.1" in r.stdout and "401" in r.stderr, r.stdout + r.stderr)
    State.calls.clear()
    r = run(work, token="", ref="v0.2.1")
    check("bản ghim đã lưu ⇒ không gọi mạng", r.returncode == 0 and State.calls == [], repr(State.calls))

with tempfile.TemporaryDirectory() as work:
    os.makedirs(os.path.join(work, "bin"))
    r = run(work, token="")
    check("chưa có bản + không token ⇒ thoát 1 kèm lý do", r.returncode == 1 and "github_token" in r.stderr, r.stderr)
    State.asset = tgz("#!/bin/sh\nexit 127\n")
    r = run(work)
    check("nhị phân không chạy được trên máy ⇒ từ chối, không lưu", r.returncode == 1 and "không chạy được" in r.stderr
          and not os.path.exists(os.path.join(work, "cache", "v0.2.1")), r.stderr)

with tempfile.TemporaryDirectory() as work:
    os.makedirs(os.path.join(work, "bin"))
    r = run_mat_mang(work)
    check("mất mạng + chưa có bản ⇒ thoát 1, nói rõ là lỗi mạng (không phải mã 000000)",
          r.returncode == 1 and "không kết nối được GitHub (mạng)" in r.stderr and "000000" not in r.stderr, r.stderr)

api.shutdown(); dl.shutdown()
print("KẾT QUẢ: %d hỏng" % len(fails))
sys.exit(1 if fails else 0)
