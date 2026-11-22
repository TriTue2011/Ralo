#!/usr/bin/env bash
# Dựng, kiểm tra và chạy test zalo-rs cục bộ (mặc định) hoặc qua SSH vào máy dựng.
# Dùng: ./build.sh [build|test|check]
# Biến môi trường:
#   ZRS_BUILD_HOST          Host SSH dựng từ xa (mặc định rỗng = chạy cục bộ, không SSH)
#   ZRS_BUILD_DIR           Thư mục nguồn trên máy dựng từ xa (mặc định /tmp/zalo-rs-build)
#   ZRS_BUILD_IMAGE         Ảnh Docker dựng Rust (mặc định zrs-m4b-builder:1.90-opus)
#   ZRS_BUILD_CPUS          Giới hạn CPU cho container dựng (mặc định 3)
#   ZRS_BUILD_LOCK          Tệp khóa flock trên máy từ xa (mặc định /tmp/zrs-build.lock)
#   ZRS_CARGO_REGISTRY_VOL  Docker volume cache cargo registry (mặc định zrs-cargo-registry)
#   ZRS_BUILD_DOCKER        Cục bộ: 1 = ép dùng Docker, 0 = ép dùng cargo trực tiếp, rỗng = tự chọn
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
HOST=${ZRS_BUILD_HOST:-}
DEST=${ZRS_BUILD_DIR:-/tmp/zalo-rs-build}
IMG=${ZRS_BUILD_IMAGE:-zrs-m4b-builder:1.90-opus}
CPUS=${ZRS_BUILD_CPUS:-3}
LOCK_FILE=${ZRS_BUILD_LOCK:-/tmp/zrs-build.lock}
REG_VOL=${ZRS_CARGO_REGISTRY_VOL:-zrs-cargo-registry}
USE_DOCKER=${ZRS_BUILD_DOCKER:-}
CMD=${1:-build}

case "$CMD" in
  build) ARGS="cargo build --release" ;;
  test)  ARGS="FFMPEG_REQUIRED=1 cargo test --release" ;;
  check) ARGS="cargo clippy --release --all-targets || cargo check --release --all-targets" ;;
  *) echo "lệnh lạ: $CMD" >&2; exit 64 ;;
esac

valid_abs_path() {
  local val=$1
  [[ "$val" =~ ^/[a-zA-Z0-9._/-]+$ ]] && [[ "$val" != "/" ]] && [[ "$val" != *".."* ]]
}

if [[ -n "$HOST" ]] && [[ ! "$HOST" =~ ^[a-zA-Z0-9._@-]+$ ]]; then
  echo "ZRS_BUILD_HOST không hợp lệ" >&2
  exit 64
fi
if ! valid_abs_path "$DEST"; then
  echo "ZRS_BUILD_DIR không hợp lệ" >&2
  exit 64
fi
if ! valid_abs_path "$LOCK_FILE"; then
  echo "ZRS_BUILD_LOCK không hợp lệ" >&2
  exit 64
fi
if [[ ! "$IMG" =~ ^[a-zA-Z0-9._:/-]+$ ]]; then
  echo "ZRS_BUILD_IMAGE không hợp lệ" >&2
  exit 64
fi
if [[ ! "$CPUS" =~ ^[0-9]+(\.[0-9]+)?$ ]]; then
  echo "ZRS_BUILD_CPUS không hợp lệ" >&2
  exit 64
fi
if [[ ! "$REG_VOL" =~ ^[a-zA-Z0-9._-]+$ ]]; then
  echo "ZRS_CARGO_REGISTRY_VOL không hợp lệ" >&2
  exit 64
fi
case "$USE_DOCKER" in
  ""|0|1) ;;
  *) echo "ZRS_BUILD_DOCKER phải là 0, 1 hoặc rỗng" >&2; exit 64 ;;
esac

copy_observed_local() {
  if [[ "$CMD" == test ]]; then
    [[ -f "$HERE/target/m4b-wire-observed.json" ]] && cp "$HERE/target/m4b-wire-observed.json" "$HERE/m4b-wire-observed.json"
    [[ -f "$HERE/target/m11-video-observed.json" ]] && cp "$HERE/target/m11-video-observed.json" "$HERE/m11-video-observed.json"
  fi
  return 0
}

if [[ -z "$HOST" ]]; then
  if [[ "$USE_DOCKER" == "0" ]] || { [[ -z "$USE_DOCKER" ]] && command -v cargo >/dev/null 2>&1; }; then
    set +e
    (cd "$HERE" && sh -c "$ARGS")
    rc=$?
    set -e
    printf 'BUILD_EXIT=%s\n' "$rc"
    if [[ "$rc" -eq 0 ]]; then
      copy_observed_local
    fi
    exit "$rc"
  fi
  if command -v docker >/dev/null 2>&1; then
    docker image inspect "$IMG" >/dev/null 2>&1 || docker build -q -t "$IMG" - < "$HERE/docker/m4b-builder.Dockerfile"
    LOG_FILE="$HERE/build-$CMD.build-log"
    set +e
    docker run --rm --cpus "$CPUS" -v "$HERE:/src" -w /src -v "$REG_VOL:/usr/local/cargo/registry" \
      "$IMG" sh -c "$ARGS" > "$LOG_FILE" 2>&1
    rc=$?
    set -e
    tail -60 "$LOG_FILE"
    printf 'BUILD_EXIT=%s\n' "$rc"
    if [[ "$rc" -eq 0 ]]; then
      copy_observed_local
    fi
    exit "$rc"
  fi
  echo "Không tìm thấy cargo hoặc docker để dựng cục bộ (hoặc đặt ZRS_BUILD_HOST để dựng từ xa)." >&2
  exit 127
fi

ssh "$HOST" "docker image inspect $IMG >/dev/null 2>&1" || ssh "$HOST" "docker build -q -t $IMG -" < "$HERE/docker/m4b-builder.Dockerfile"
tar -C "$HERE" --exclude=./target --exclude=./.git --exclude=./tham-khao --exclude='./*.log' --exclude='./*.build-log' --exclude=./m4b-wire-observed.json --exclude=./m11-video-observed.json -cf - . | \
  ssh "$HOST" "mkdir -p $DEST && flock $LOCK_FILE sh -c 'tar -C $DEST -xf - || exit; \
    docker run --rm --cpus $CPUS -v $DEST:/src -w /src -v $REG_VOL:/usr/local/cargo/registry \
    $IMG sh -c \"\$1\" > $DEST/build-$CMD.log 2>&1; rc=\$?; \
    tail -60 $DEST/build-$CMD.log; printf \"BUILD_EXIT=%s\\n\" \"\$rc\"; exit \"\$rc\"' -- '$ARGS'"
scp -q "$HOST:$DEST/Cargo.lock" "$HERE/Cargo.lock"
if [[ "$CMD" == test ]]; then
  scp -q "$HOST:$DEST/target/m4b-wire-observed.json" "$HERE/m4b-wire-observed.json"
  scp -q "$HOST:$DEST/target/m11-video-observed.json" "$HERE/m11-video-observed.json"
fi
