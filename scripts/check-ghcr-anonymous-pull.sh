#!/usr/bin/env bash
# Kiểm pull ẩn danh image loader GHCR — chứng minh package đang Public.
#
# Home Assistant kéo image loader không cần đăng nhập; package mới dưới
# personal account mặc định là private nên phải kiểm sau mỗi lần push.
# Bước này đăng xuất GHCR trước khi pull nên lần pull thực sự ẩn danh.
#
# Cách dùng (trong workflow image.yml, sau bước đẩy loader):
#   LOADER_IMAGE=ghcr.io/tritue2011/zalo-rs-loader \
#   LOADER_TAGS=$'ghcr.io/tritue2011/zalo-rs-loader:0.2.17\nghcr.io/tritue2011/zalo-rs-loader:latest' \
#   bash scripts/check-ghcr-anonymous-pull.sh
#
# LOADER_TAGS là danh sách mỗi dòng một giá trị, chấp nhận cả hai dạng:
#   - tên image đầy đủ (đúng giá trị workflow truyền qua needs.verify.outputs.loader_tags),
#     ví dụ: ghcr.io/tritue2011/zalo-rs-loader:0.2.17
#   - tên thẻ trần (tương thích cũ), ví dụ: 0.2.17 — script tự ghép với LOADER_IMAGE.
#   (Sửa H1 REVIEW FAIL 2-1: trước đây script chỉ nhận tên thẻ trần nên khi workflow
#   truyền tên đầy đủ, script ghép ra tên sai và docker pull luôn lỗi.)
#
# Thoát 1 nếu pull ẩn danh thất bại (package chưa công khai) — KHÔNG được
# bỏ check để cho xanh. Làm công khai một lần trên github.com:
# Packages -> zalo-rs-loader -> Package settings -> Change visibility -> Public.
set -euo pipefail

IMAGE="${LOADER_IMAGE:-ghcr.io/tritue2011/zalo-rs-loader}"
TAGS_RAW="${LOADER_TAGS:-}"

if [ -z "${TAGS_RAW}" ]; then
  echo "::error::Không có thẻ image nào để kiểm (LOADER_TAGS rỗng)"
  exit 1
fi

# Runner đã đăng nhập GHCR ở bước push trước đó — đăng xuất để pull ẩn danh thật.
docker logout ghcr.io >/dev/null 2>&1 || true

FAILED=0
while IFS= read -r TAG; do
  [ -n "$TAG" ] || continue
  # Hợp đồng LOADER_TAGS: tên đầy đủ dùng nguyên; tên thẻ trần ghép với LOADER_IMAGE.
  case "$TAG" in
    */*) REF="$TAG" ;;
    *) REF="${IMAGE}:${TAG}" ;;
  esac
  echo "Kiểm pull ẩn danh: ${REF}"
  # Xoá bản local (nếu có) để lần pull này thực sự tải từ registry.
  docker rmi "${REF}" >/dev/null 2>&1 || true
  if docker pull "${REF}"; then
    echo "OK pull ẩn danh: ${REF}"
  else
    echo "::error::Không pull ẩn danh được ${REF} — package GHCR chưa công khai."
    echo "::error::Làm công khai một lần trên github.com: Packages -> zalo-rs-loader -> Package settings -> Change visibility -> Public."
    FAILED=1
  fi
done <<< "${TAGS_RAW}"

if [ "$FAILED" -ne 0 ]; then
  exit 1
fi
echo "Tất cả thẻ loader đều pull ẩn danh được."
