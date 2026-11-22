#!/usr/bin/env bash
# Chỉ container riêng, cổng thử riêng, dữ liệu/mật khẩu giả; không khởi tạo phiên Zalo.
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
if [[ ! "$BASE_URL" =~ ^https?://[a-zA-Z0-9._:-]+$ ]]; then
  echo "ZRS_TEST_URL không hợp lệ" >&2; exit 64
fi

run_target() {
  if [[ -n "$TEST_HOST" ]]; then
    ssh "$TEST_HOST" bash -s -- "$SRC_DIR" "$IMG" "$PORT" "$BASE_URL"
  else
    bash -s -- "$SRC_DIR" "$IMG" "$PORT" "$BASE_URL"
  fi
}

run_target <<'REMOTE'
set -euo pipefail
SRC_DIR=$1 IMG=$2 PORT=$3 BASE_URL=$4
if docker container inspect zrs-m6-thu >/dev/null 2>&1; then
    printf '%s\n' 'BLACKBOX_FAIL=ten_container_da_ton_tai'
    exit 1
fi
python3 - "$PORT" <<'PY'
import socket, sys
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", int(sys.argv[1])))
s.close()
PY
running=0
cleanup() { rc=$?; if [ "$running" = 1 ]; then docker stop zrs-m6-thu; fi; exit "$rc"; }
trap cleanup EXIT
for mode in normal pin hash noui expired; do
    extra=()
    case "$mode" in
        pin) extra=(-e ZALO_PC_APP_PIN=fake-pin-m6 -e ZALO_PC_APP_PIN_MINUTES=1) ;;
        hash) extra=(-e 'ZALO_PC_APP_PASSWORD_HASH=$pbkdf2-sha256$210000$bTAtZmFrZS1zYWx0LTEyMzQ=$Qt/QiwYnsIHdmUzZHO+UEDwWEIYTWqKlWBUYcUjfLaQ=') ;;
        noui) extra=(-e ZALO_PC_UI=0) ;;
    esac
    while docker container inspect zrs-m6-thu >/dev/null 2>&1; do sleep 1; done  # chờ container chế độ trước dừng hẳn
    docker run -d --name zrs-m6-thu --rm --network host --add-host wpa.zalo.me:127.0.0.1 \
        -e ZALO_PC_HOST=127.0.0.1 -e ZALO_PC_PORT="$PORT" -e ZALO_PC_UDP_PORT=0 -e ZALO_PC_DATA_DIR=/tmp \
        -e ZALO_PC_APP_USER=nguoi-thu -e ZALO_PC_APP_PASSWORD=mat-khau-gia-de-thu \
        -e ZALO_PC_AUTOLOGIN_TOKEN=fake-launcher-token-m6 -e ZALO_PC_VERSION=m6-thu \
        "${extra[@]}" -v "$SRC_DIR:/src:ro" -w /src \
        "$IMG" ./target/release/zalo-rs serve
    running=1
    python3 - "$BASE_URL" <<'PY'
import sys, time, urllib.request
base = sys.argv[1].rstrip("/")
for attempt in range(50):
    try:
        with urllib.request.urlopen(base + "/api/app/status", timeout=1) as response:
            assert response.status == 200
        break
    except OSError:
        time.sleep(0.1)
else:
    raise SystemExit("BLACKBOX_FAIL=khoi_dong_qua_han")
PY
    if [ "$mode" = normal ]; then
        python3 -B - "$SRC_DIR" "$BASE_URL" <<'PY'
import os, runpy, sys
os.chdir(sys.argv[1])
sys.argv = ["tests/contract/kiem_hop_dong.py", sys.argv[2], "nguoi-thu", "mat-khau-gia-de-thu"]
runpy.run_path(sys.argv[0], run_name="__main__")
PY
    fi
    python3 -B - "$SRC_DIR" "$BASE_URL" "$mode" <<'PY'
import os, runpy, sys
os.chdir(sys.argv[1])
sys.path.insert(0, "tests/contract")
sys.argv = ["tests/contract/kiem_m6.py", sys.argv[2], sys.argv[3]]
runpy.run_path(sys.argv[0], run_name="__main__")
PY
    if [ "$mode" = normal ]; then
        test "$(docker exec zrs-m6-thu stat -c '%a' /tmp/proxy.json)" = 600
        test "$(docker exec zrs-m6-thu stat -c '%a' /tmp/app_auth.json)" = 600
        test "$(docker exec zrs-m6-thu stat -c '%a' /tmp/app_sessions.json)" = 600
        printf '%s\n' 'M6_PRIVATE_FILES_OK=3'
    fi
    if docker logs zrs-m6-thu 2>&1 | grep -Eq 'FAKE-CONTENT-MUST-NOT-BE-LOGGED|FAKE-PHONE-MUST-NOT-BE-LOGGED|mat-khau-gia-de-thu|new-fake-password-m6|fake-launcher-token-m6|fake-pin-m6|fake-proxy-user|fake-proxy-secret-m6|pbkdf2-sha256'; then
        printf '%s\n' 'BLACKBOX_FAIL=lo_bi_mat_trong_log'
        exit 1
    fi
    docker stop zrs-m6-thu
    running=0
done
printf '%s\n' 'BINARY_BLACKBOX_OK=5; LOG_SECRETS=0'
REMOTE
