#!/usr/bin/env bash
# Kiểm nhị phân M4a với container, cổng riêng và dữ liệu tổng hợp.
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
if docker container inspect zrs-m4a-thu >/dev/null 2>&1; then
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
docker run -d --name zrs-m4a-thu --rm --network host --add-host wpa.zalo.me:127.0.0.1 \
    -e ZALO_PC_HOST=127.0.0.1 -e ZALO_PC_PORT="$PORT" -e ZALO_PC_DATA_DIR=/tmp \
    -e ZALO_PC_APP_USER=nguoi-thu -e ZALO_PC_APP_PASSWORD=mat-khau-gia-de-thu \
    -e ZALO_PC_VERSION=m4a-thu \
    -v "$SRC_DIR:/src:ro" -w /src "$IMG" ./target/release/zalo-rs serve
trap 'rc=$?; docker stop zrs-m4a-thu; exit "$rc"' EXIT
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
python3 -B "$SRC_DIR/tests/contract/kiem_hop_dong.py" "$BASE_URL" nguoi-thu mat-khau-gia-de-thu
if docker logs zrs-m4a-thu 2>&1 | grep -Eq 'FAKE-CONTENT-MUST-NOT-BE-LOGGED|FAKE-PHONE-MUST-NOT-BE-LOGGED|mat-khau-gia-de-thu|zpw_sek|zpw_enk'; then
    printf '%s\n' 'BLACKBOX_FAIL=lo_du_lieu_trong_log'
    exit 1
fi
printf '%s\n' 'BINARY_BLACKBOX_OK=1; LOG_SECRETS=0'
REMOTE
