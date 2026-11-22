#!/usr/bin/env bash
# Công cụ và WAV/AAC tổng hợp trong container dùng một lần, không gọi Zalo.
set -euo pipefail
trap 'rc=$?; printf "FFMPEG_EXIT=%s\n" "$rc"' EXIT

REPO_ROOT=$(cd "$(dirname "$0")/../.." && pwd)
TEST_HOST=${ZRS_TEST_HOST:-${ZRS_BUILD_HOST:-}}
if [[ -n "$TEST_HOST" ]]; then
  SRC_DIR=${ZRS_TEST_DIR:-${ZRS_BUILD_DIR:-/tmp/zalo-rs-build}}
else
  SRC_DIR=${ZRS_TEST_DIR:-${ZRS_BUILD_DIR:-$REPO_ROOT}}
fi
IMG=${ZRS_TEST_IMAGE:-${ZRS_BUILD_IMAGE:-zrs-m4b-builder:1.90-opus}}
CPUS=${ZRS_BUILD_CPUS:-3}
REG_VOL=${ZRS_CARGO_REGISTRY_VOL:-zrs-cargo-registry}

if [[ -n "$TEST_HOST" ]] && [[ ! "$TEST_HOST" =~ ^[a-zA-Z0-9._@-]+$ ]]; then
  echo "ZRS_TEST_HOST không hợp lệ" >&2; exit 64
fi
if [[ ! "$SRC_DIR" =~ ^/[a-zA-Z0-9._/-]+$ ]] || [[ "$SRC_DIR" == "/" ]] || [[ "$SRC_DIR" == *".."* ]]; then
  echo "ZRS_TEST_DIR không hợp lệ" >&2; exit 64
fi
if [[ ! "$IMG" =~ ^[a-zA-Z0-9._:/-]+$ ]]; then
  echo "ZRS_TEST_IMAGE không hợp lệ" >&2; exit 64
fi
if [[ ! "$CPUS" =~ ^[0-9]+(\.[0-9]+)?$ ]]; then
  echo "ZRS_BUILD_CPUS không hợp lệ" >&2; exit 64
fi
if [[ ! "$REG_VOL" =~ ^[a-zA-Z0-9._-]+$ ]]; then
  echo "ZRS_CARGO_REGISTRY_VOL không hợp lệ" >&2; exit 64
fi

run_target() {
  if [[ -n "$TEST_HOST" ]]; then
    ssh "$TEST_HOST" bash -s -- "$SRC_DIR" "$IMG" "$CPUS" "$REG_VOL"
  else
    bash -s -- "$SRC_DIR" "$IMG" "$CPUS" "$REG_VOL"
  fi
}

run_target <<'REMOTE'
set -euo pipefail
SRC_DIR=$1 IMG=$2 CPUS=$3 REG_VOL=$4
docker run --rm --name zrs-m3-ffmpeg --cpus "$CPUS" -v "$SRC_DIR:/src" -w /src -v "$REG_VOL:/usr/local/cargo/registry" "$IMG" sh -c \
  'command -v ffmpeg >/dev/null 2>&1 || (apt-get update -qq >/dev/null 2>&1 && apt-get install -y -qq --no-install-recommends ffmpeg >/dev/null 2>&1); FFMPEG_REQUIRED=1 cargo test --release real_ffmpeg_conversion_or_explicit_missing_error -- --nocapture'
REMOTE
