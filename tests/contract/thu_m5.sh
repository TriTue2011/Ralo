#!/usr/bin/env bash
# Isolated binary, synthetic credentials, no QR/session or real Zalo connection.
set -euo pipefail
trap 'rc=$?; printf "BLACKBOX_EXIT=%s\n" "$rc"' EXIT

REPO_ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TEST_HOST=${ZRS_TEST_HOST:-${ZRS_BUILD_HOST:-}}
if [[ -n "$TEST_HOST" ]]; then
  SRC_DIR=${ZRS_TEST_DIR:-${ZRS_BUILD_DIR:-/tmp/zalo-rs-build}}
else
  SRC_DIR=${ZRS_TEST_DIR:-${ZRS_BUILD_DIR:-$REPO_ROOT}}
fi
IMG=${ZRS_TEST_IMAGE:-${ZRS_BUILD_IMAGE:-zrs-m4b-builder:1.90-opus}}
PORT=${ZRS_TEST_PORT:-8099}
UDP_PORT=${ZRS_TEST_UDP_PORT:-14201}
BASE_URL=${ZRS_TEST_URL:-http://127.0.0.1:$PORT}

if [[ -n "$TEST_HOST" ]] && [[ ! "$TEST_HOST" =~ ^[a-zA-Z0-9._@-]+$ ]]; then
  echo "ZRS_TEST_HOST không hợp lệ" >&2; exit 64
fi
if [[ ! "$SRC_DIR" =~ ^/[a-zA-Z0-9._/-]+$ ]] || [[ "$SRC_DIR" == "/" ]] || [[ "$SRC_DIR" == *".."* ]]; then
  echo "ZRS_TEST_DIR không hợp lệ" >&2; exit 64
fi
if [[ ! "$IMG" =~ ^[a-zA-Z0-9._:/-]+$ ]]; then
  echo "ZRS_TEST_IMAGE không hợp lệ" >&2; exit 64
fi
if [[ ! "$PORT" =~ ^[0-9]+$ ]] || (( PORT < 1 || PORT > 65535 )); then
  echo "ZRS_TEST_PORT không hợp lệ" >&2; exit 64
fi
if [[ ! "$UDP_PORT" =~ ^[0-9]+$ ]] || (( UDP_PORT < 0 || UDP_PORT > 65535 )); then
  echo "ZRS_TEST_UDP_PORT không hợp lệ" >&2; exit 64
fi
if [[ ! "$BASE_URL" =~ ^https?://[a-zA-Z0-9._:-]+$ ]]; then
  echo "ZRS_TEST_URL không hợp lệ" >&2; exit 64
fi

run_target() {
  if [[ -n "$TEST_HOST" ]]; then
    ssh "$TEST_HOST" bash -s -- "$SRC_DIR" "$IMG" "$PORT" "$UDP_PORT" "$BASE_URL"
  else
    bash -s -- "$SRC_DIR" "$IMG" "$PORT" "$UDP_PORT" "$BASE_URL"
  fi
}

run_target <<'REMOTE'
set -euo pipefail
SRC_DIR=$1 IMG=$2 PORT=$3 UDP_PORT=$4 BASE_URL=$5
if docker container inspect zrs-m5-thu >/dev/null 2>&1; then
    printf '%s\n' 'BLACKBOX_FAIL=ten_container_da_ton_tai'
    exit 1
fi
python3 - "$PORT" "$UDP_PORT" <<'PY'
import socket, sys
s = socket.socket()
s.bind(("127.0.0.1", int(sys.argv[1])))
s.close()
u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
u.bind(("127.0.0.1", int(sys.argv[2])))
u.close()
PY
docker run -d --name zrs-m5-thu --rm --network host --add-host wpa.zalo.me:127.0.0.1 \
    -e ZALO_PC_HOST=127.0.0.1 -e ZALO_PC_PORT="$PORT" -e ZALO_PC_UDP_PORT="$UDP_PORT" -e ZALO_PC_DATA_DIR=/tmp \
    -e ZALO_PC_APP_USER=nguoi-thu -e ZALO_PC_APP_PASSWORD=mat-khau-gia-de-thu -e ZALO_PC_VERSION=m5-thu \
    -v "$SRC_DIR:/src:ro" -w /src "$IMG" ./target/release/zalo-rs serve
trap 'rc=$?; docker stop zrs-m5-thu; exit "$rc"' EXIT
python3 - "$BASE_URL" <<'PY'
import http.cookiejar, json, sys, time, urllib.error, urllib.request
base = sys.argv[1].rstrip("/")
for _ in range(50):
    try:
        with urllib.request.urlopen(base + "/api/app/status", timeout=1) as response:
            assert response.status == 200
        break
    except OSError:
        time.sleep(0.1)
else:
    raise SystemExit("BLACKBOX_FAIL=khoi_dong_qua_han")
for path in ("/api/call/audio/out/synthetic-invalid", "/api/call/audio/tap/synthetic-invalid", "/api/call/video/view?token=synthetic-invalid"):
    try:
        urllib.request.urlopen(base + path, timeout=1)
        raise AssertionError("invalid token accepted")
    except urllib.error.HTTPError as error:
        assert error.code == 404
        assert json.load(error) == {"error": "token_khong_hop_le"}
try:
    urllib.request.urlopen(base + "/api/call/video/snapshot", timeout=1)
    raise AssertionError("snapshot without cookie accepted")
except urllib.error.HTTPError as error:
    assert error.code == 401
    assert json.load(error) == {"error": "chua_dang_nhap_app"}
client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
login = urllib.request.Request(base + "/api/app/login", data=json.dumps({"username": "nguoi-thu", "password": "mat-khau-gia-de-thu"}).encode(), headers={"Content-Type": "application/json"})
with client.open(login, timeout=5) as response:
    assert response.status == 200
try:
    client.open(base + "/api/call/video/snapshot?call_id=1", timeout=1)
    raise AssertionError("absent call snapshot accepted")
except urllib.error.HTTPError as error:
    assert error.code == 404
    assert json.load(error) == {"error": "no_live_call"}
print("MEDIA_TOKEN_BLACKBOX_OK=3; VIDEO_SNAPSHOT_AUTH_AND_ABSENT_OK=2")
PY
cd "$SRC_DIR"
python3 -B tests/contract/kiem_hop_dong.py "$BASE_URL" nguoi-thu mat-khau-gia-de-thu
python3 -B tests/contract/kiem_m4b_snapshot.py
python3 -B tests/contract/kiem_m5_snapshot.py
if docker logs zrs-m5-thu 2>&1 | grep -Eq "FAKE-CONTENT-MUST-NOT-BE-LOGGED|FAKE-PHONE-MUST-NOT-BE-LOGGED|mat-khau-gia-de-thu|zpw_sek|zpw_enk|127\\.0\\.0\\.1:$UDP_PORT|synthetic-invalid"; then
    printf '%s\n' 'BLACKBOX_FAIL=lo_du_lieu_trong_log'
    exit 1
fi
printf '%s\n' 'BINARY_BLACKBOX_OK=1; LOG_SECRETS=0'
REMOTE
