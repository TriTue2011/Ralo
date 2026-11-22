#!/usr/bin/env bash
# Own temporary container, synthetic sessions, isolated HTTP port and no real Zalo access.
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
if docker container inspect zrs-m10-thu >/dev/null 2>&1; then
    printf '%s\n' 'BLACKBOX_FAIL=ten_container_da_ton_tai'
    exit 1
fi
python3 - "$PORT" <<'PY'
import socket, sys
s = socket.socket()
s.bind(("127.0.0.1", int(sys.argv[1])))
s.close()
PY
start() {
    docker run -d --name zrs-m10-thu --rm --network host --add-host wpa.zalo.me:127.0.0.1 \
        -e ZALO_PC_HOST=127.0.0.1 -e ZALO_PC_PORT="$PORT" -e ZALO_PC_UDP_PORT=0 -e ZALO_PC_DATA_DIR=/tmp \
        -e ZALO_PC_WS=0 -e ZALO_PC_APP_USER=nguoi-thu -e ZALO_PC_APP_PASSWORD=mat-khau-gia-de-thu \
        -e ZALO_PC_VERSION=m10-thu \
        -v "$SRC_DIR:/src:ro" -w /src "$IMG" "$@"
}
ready() {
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
}
check_logs() {
    python3 - <<'PY'
import subprocess
result = subprocess.run(["docker", "logs", "zrs-m10-thu"], capture_output=True, check=True)
raw = result.stdout + result.stderr
for secret in (b"FAKE-CONTENT-MUST-NOT-BE-LOGGED", b"FAKE-PHONE-MUST-NOT-BE-LOGGED",
               b"mat-khau-gia-de-thu", b"fake-cookie-one", b"fake-cookie-two", b"+84900000000", b"+84900000001",
               b"zpw_sek", b"zpw_enk"):
    assert secret not in raw, "BLACKBOX_FAIL=lo_du_lieu_trong_log"
print("LOG_SECRETS=0")
PY
}
start ./target/release/zalo-rs serve
trap 'rc=$?; docker stop zrs-m10-thu; exit "$rc"' EXIT
ready
python3 - "$SRC_DIR" "$BASE_URL" <<'PY'
import subprocess, sys
subprocess.run(["python3", "-B", "tests/contract/kiem_hop_dong.py", sys.argv[2],
                "nguoi-thu", "mat-khau-gia-de-thu"], cwd=sys.argv[1], check=True)
PY
check_logs
docker stop zrs-m10-thu
start sh -c 'umask 077; mkdir -m 700 -p /tmp/accounts/two; printf "%s" '\''{"uid":"one","client":"pc","zpw_sek":"fake-cookie-one","phonenum":"+84900000000"}'\'' > /tmp/session.json; printf "%s" '\''{"uid":"two","client":"web","zpw_sek":"fake-cookie-two","phonenum":"+84900000001"}'\'' > /tmp/accounts/two/session.json; exec ./target/release/zalo-rs serve'
ready
python3 - "$SRC_DIR" "$BASE_URL" <<'PY'
import subprocess, sys
subprocess.run(["python3", "-B", "tests/contract/kiem_m10_binary.py", sys.argv[2],
                "nguoi-thu", "mat-khau-gia-de-thu"], cwd=sys.argv[1], check=True)
PY
docker exec zrs-m10-thu sh -c 'test -f /tmp/messages.db && test -f /tmp/accounts/two/messages.db && test ! -e /tmp/session.json && test -f /tmp/accounts/two/session.json && test "$(stat -c %a /tmp/accounts/two)" = 700 && test "$(stat -c %a /tmp/accounts/two/session.json)" = 600'
check_logs
printf '%s\n' 'BINARY_BLACKBOX_OK=1; M10_DATA_FILES_PRESERVED_OK=1'
REMOTE
