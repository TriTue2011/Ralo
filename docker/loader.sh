#!/usr/bin/env bash
# Loader add-on Ralo (Zalo viết bằng Rust; image công khai, KHÔNG chứa nhị phân zalo-rs).
#
# Hợp đồng:
#   Vào:  /data/options.json (github_token, app_version) hoặc biến ZALO_GITHUB_TOKEN / ZALO_APP_REF (biến thắng tuỳ chọn).
#         ZALO_APP_BAKED_REF  thẻ đóng gói theo image (vd v0.2.1) — dùng khi app_version để trống.
#         ZALO_GITHUB_REPO / ZALO_GITHUB_API  kho và địa chỉ API (mặc định TriTue2011/Ralo, https://api.github.com; đổi để kiểm thử).
#         ZALO_LOADER_DIR     nơi lưu các bản đã tải (mặc định /data/loader), ZALO_LOADER_BIN thư mục cài (mặc định /usr/local/bin).
#   Làm:  tìm bản phát hành → tải tài sản zalo-rs-linux-<amd64|arm64>.tar.gz bằng token (token KHÔNG gửi sang máy chủ tải chuyển hướng)
#         → giải nén, kiểm nhị phân chạy được trên máy này → lưu <dir>/<thẻ>/ → giữ 3 bản gần nhất.
#   Ra:   cài zalo-rs + entrypoint của ĐÚNG bản đó rồi exec entrypoint (giống image đầy đủ).
#   Hỏng: không tải được (token sai/hết hạn, mất mạng, chưa có bản) ⇒ chạy bản đã lưu gần nhất; chưa có bản nào ⇒ thoát 1 kèm lý do.
#         Token không bao giờ in ra nhật ký.
set -euo pipefail

OPTIONS_FILE="${ZALO_PC_OPTIONS_FILE:-/data/options.json}"
REPO="${ZALO_GITHUB_REPO:-TriTue2011/Ralo}"
API="${ZALO_GITHUB_API:-https://api.github.com}"
CACHE="${ZALO_LOADER_DIR:-/data/loader}"
BIN_DIR="${ZALO_LOADER_BIN:-/usr/local/bin}"
KEEP=3

log() { echo "Ralo: $*" >&2; }

opt() {  # opt <khoá>: giá trị chuỗi trong options.json hoặc rỗng
  [ -r "$OPTIONS_FILE" ] || return 0
  jq -r --arg k "$1" 'if has($k) and .[$k] != null then (.[$k] | tostring) else "" end' "$OPTIONS_FILE" 2>/dev/null || true
}

TOKEN="${ZALO_GITHUB_TOKEN:-$(opt github_token)}"
WANT="${ZALO_APP_REF:-$(opt app_version)}"
WANT="${WANT:-${ZALO_APP_BAKED_REF:-}}"
WANT="${WANT:-latest}"

case "$(uname -m)" in
  x86_64|amd64) ARCH=amd64 ;;
  aarch64|arm64) ARCH=arm64 ;;
  *) log "KHÔNG CHẠY — kiến trúc $(uname -m) chưa có bản dựng sẵn (chỉ amd64, arm64)."; exit 1 ;;
esac
ASSET="zalo-rs-linux-${ARCH}.tar.gz"

safe_ref() { [[ "$1" =~ ^[A-Za-z0-9._-]{1,64}$ ]]; }

reason() {  # reason <mã HTTP>
  case "$1" in
    401) echo "token GitHub sai hoặc đã hết hạn (401)" ;;
    403) echo "token không đủ quyền đọc kho $REPO hoặc bị giới hạn tần suất (403)" ;;
    404) echo "không thấy kho/bản phát hành/tệp $ASSET — token chưa được cấp quyền đọc kho $REPO hoặc bản này chưa dựng xong (404)" ;;
    000) echo "không kết nối được GitHub (mạng)" ;;
    *)   echo "GitHub trả mã $1" ;;
  esac
}

api_json() {  # api_json <đường> <tệp ra>: in mã HTTP
  curl -sS -L -o "$2" -w '%{http_code}' --max-time 30 \
    -H "Accept: application/vnd.github+json" -H "Authorization: Bearer $TOKEN" \
    "$API$1" 2>/dev/null || true   # curl lỗi (mất mạng) đã tự in 000 qua -w; KHÔNG thêm `echo 000` (thành 000000, reason() không khớp)
}

cached() {  # cached <thẻ>: có bản lưu dùng được không
  [ -x "$CACHE/$1/zalo-rs" ] && [ -f "$CACHE/$1/entrypoint.sh" ]
}

newest_cached() {
  [ -d "$CACHE" ] || return 0
  ls -1t "$CACHE" 2>/dev/null | while read -r d; do
    if safe_ref "$d" && cached "$d"; then echo "$d"; break; fi
  done
}

prune() {
  ls -1t "$CACHE" 2>/dev/null | grep -v '^\.' | tail -n +$((KEEP + 1)) | while read -r d; do
    safe_ref "$d" && rm -r -- "${CACHE:?}/$d"
  done
}

download() {  # download: in thẻ đã tải vào stdout; lỗi ⇒ trả 1 và ghi lý do
  local tmp code url tag dir
  tmp="$(mktemp -d "$CACHE/.tai.XXXXXX")"
  trap 'rm -rf -- "$tmp"' RETURN
  if [ "$WANT" = latest ]; then
    code="$(api_json "/repos/$REPO/releases/latest" "$tmp/rel.json")"
  else
    safe_ref "$WANT" || { log "app_version «$WANT» không hợp lệ (chỉ chữ, số, . _ -)."; return 1; }
    code="$(api_json "/repos/$REPO/releases/tags/$WANT" "$tmp/rel.json")"
  fi
  [ "$code" = 200 ] || { log "không tải được: $(reason "$code")."; return 1; }
  tag="$(jq -r '.tag_name // ""' "$tmp/rel.json")"
  safe_ref "$tag" || { log "bản phát hành trả thẻ lạ, bỏ qua."; return 1; }
  if cached "$tag"; then echo "$tag"; return 0; fi
  url="$(jq -r --arg n "$ASSET" '[.assets[]? | select(.name == $n) | .url][0] // ""' "$tmp/rel.json")"
  [ -n "$url" ] || { log "bản $tag chưa có tệp $ASSET (đang dựng? thử lại sau vài phút)."; return 1; }
  log "tải $tag ($ASSET) từ kho riêng…"
  # Bước 1 có token tới api.github.com; GitHub chuyển hướng sang máy chủ tải — curl không gửi Authorization sang máy khác.
  code="$(curl -sS -L -o "$tmp/a.tgz" -w '%{http_code}' --max-time 600 --max-filesize 268435456 \
    -H "Accept: application/octet-stream" -H "Authorization: Bearer $TOKEN" "$url" 2>/dev/null || true)"
  [ "$code" = 200 ] || { log "không tải được tệp: $(reason "$code")."; return 1; }
  mkdir "$tmp/x"
  tar -xzf "$tmp/a.tgz" -C "$tmp/x" --no-same-owner zalo-rs entrypoint.sh 2>/dev/null \
    || { log "tệp $ASSET hỏng hoặc thiếu zalo-rs/entrypoint.sh."; return 1; }
  chmod 0755 "$tmp/x/zalo-rs" "$tmp/x/entrypoint.sh"
  # Kiểm chạy được trên máy này: không đối số ⇒ zalo-rs in cách dùng, thoát 64. 126/127 = sai kiến trúc / thiếu thư viện.
  local rc=0; "$tmp/x/zalo-rs" >/dev/null 2>&1 || rc=$?
  [ "$rc" = 64 ] || { log "nhị phân $tag không chạy được trên máy này (mã $rc)."; return 1; }
  dir="$CACHE/$tag"
  [ -e "$dir" ] && rm -r -- "$dir"
  mv "$tmp/x" "$dir"
  log "đã chuẩn bị $tag."
  echo "$tag"
}

mkdir -p "$CACHE"; chmod 0700 "$CACHE"
TAG=""
if [ "$WANT" != latest ] && safe_ref "$WANT" && cached "$WANT"; then
  TAG="$WANT"                                            # bản ghim đã có: không cần mạng/token
elif [ -n "$TOKEN" ]; then
  TAG="$(download || true)"
else
  log "chưa điền github_token (tab Cấu hình) — không tải được bản mới."
fi
if [ -z "$TAG" ]; then
  TAG="$(newest_cached)"
  if [ -z "$TAG" ]; then
    log "KHÔNG CHẠY — chưa có bản nào đã lưu và không tải được. Điền github_token chỉ đọc kho $REPO (xem DOCS) rồi khởi động lại."
    exit 1
  fi
  log "dùng bản đã lưu $TAG (token hết hạn vẫn chạy, chỉ không cập nhật được)."
fi
touch "$CACHE/$TAG"                                    # bản đang dùng là mới nhất ⇒ không bị dọn
prune || true

install -m 0755 "$CACHE/$TAG/zalo-rs" "$BIN_DIR/zalo-rs"
install -m 0755 "$CACHE/$TAG/entrypoint.sh" "$BIN_DIR/zalo-rs-entrypoint"
export ZALO_PC_VERSION="${TAG#v}"
unset ZALO_GITHUB_TOKEN TOKEN
exec "$BIN_DIR/zalo-rs-entrypoint" "$@"
