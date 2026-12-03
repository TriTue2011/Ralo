#!/usr/bin/env bash
# Kiểm script check-ghcr-anonymous-pull.sh bằng docker giả (không cần docker thật).
# Dùng đúng giá trị LOADER_TAGS mà workflow image.yml truyền (tên image đầy đủ),
# kèm trường hợp tên thẻ trần (tương thích cũ) và pull bị từ chối phải thoát 1.
# Sửa M1 REVIEW FAIL 2-1: test này phải HỎNG trên script cũ (ghép sai tên image)
# và ĐẠT trên script đã sửa. Thư mục tạm đặt dưới $HOME vì /tmp trên máy Nhà Muse
# mount noexec nên không chạy được docker giả từ đó.
set -euo pipefail

REPO_ROOT=$(cd "$(dirname "$0")/../.." && pwd)
SCRIPT="$REPO_ROOT/scripts/check-ghcr-anonymous-pull.sh"
WORKDIR=$(mktemp -d "${HOME}/.kiem-pull-an-danh.XXXXXX")
trap 'rm -rf "$WORKDIR"' EXIT

# docker giả: ghi lại mọi lần gọi; pull thất bại khi ref nằm trong DENY_REFS.
cat > "$WORKDIR/docker" <<'DOCKEREOF'
#!/usr/bin/env bash
echo "docker $*" >> "$FAKE_DOCKER_LOG"
case "$1" in
  logout|rmi) exit 0 ;;
  pull)
    for deny in $DENY_REFS; do
      [ "$2" = "$deny" ] && exit 1
    done
    exit 0 ;;
  *) exit 0 ;;
esac
DOCKEREOF
chmod +x "$WORKDIR/docker"

LOADER="ghcr.io/tritue2011/zalo-rs-loader"
FULL_TAGS="${LOADER}:0.2.17"$'\n'"${LOADER}:latest"
BARE_TAGS="0.2.17"$'\n'"latest"

run_case() { # $1=tên, $2=LOADER_TAGS, $3=DENY_REFS, $4=exit mong đợi, $5=các ref pull mong đợi (mỗi dòng một ref)
  local name="$1" tags="$2" deny="$3" want_exit="$4" want_pulls="$5"
  export FAKE_DOCKER_LOG="$WORKDIR/$name.log" DENY_REFS="$deny"
  : > "$FAKE_DOCKER_LOG"
  set +e
  PATH="$WORKDIR:$PATH" LOADER_IMAGE="$LOADER" LOADER_TAGS="$tags" bash "$SCRIPT" > "$WORKDIR/$name.out" 2>&1
  local got=$?
  set -e
  if [ "$got" -ne "$want_exit" ]; then
    echo "HỎNG [$name]: exit=$got, mong đợi $want_exit"
    cat "$WORKDIR/$name.out"
    return 1
  fi
  local pulls
  pulls=$(grep '^docker pull ' "$FAKE_DOCKER_LOG" | sed 's/^docker pull //' || true)
  if [ "$pulls" != "$want_pulls" ]; then
    echo "HỎNG [$name]: docker pull gọi sai."
    echo "  mong đợi:"
    printf '%s\n' "$want_pulls" | sed 's/^/    /'
    echo "  thực tế:"
    printf '%s\n' "$pulls" | sed 's/^/    /'
    return 1
  fi
  echo "ĐẠT [$name]"
  return 0
}

FAIL=0
run_case "ten-day-du" "$FULL_TAGS" "" 0 "${LOADER}:0.2.17"$'\n'"${LOADER}:latest" || FAIL=1
run_case "ten-the-tran" "$BARE_TAGS" "" 0 "${LOADER}:0.2.17"$'\n'"${LOADER}:latest" || FAIL=1
run_case "pull-bi-tu-choi" "$FULL_TAGS" "${LOADER}:latest" 1 "${LOADER}:0.2.17"$'\n'"${LOADER}:latest" || FAIL=1
run_case "the-rong" "" "" 1 "" || FAIL=1

if [ "$FAIL" -ne 0 ]; then
  echo "KIEM_PULL_AN_DANH_FAIL=1"
  exit 1
fi
echo "PULL_AN_DANH_OK=1"
