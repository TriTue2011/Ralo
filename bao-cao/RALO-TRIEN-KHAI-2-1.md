# Báo cáo phiếu RALO-TRIEN-KHAI-2-1 — HIGH: GHCR image chưa chắc công khai, thêm kiểm pull ẩn danh sau push

- Phiếu: RALO-TRIEN-KHAI-2-1 (vòng 2, ưu tiên cao; sửa REVIEW FAIL #1 của Codex, báo cáo codex-muse/ralo-soat-muse-v1.md, commit 77ed32cc8)
- Nhánh: muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-1 (từ nguon/ralo-ralo-tich-hop-b145 @ efb7cafc2)
- Commit code: 1cd32d0ea7529896bbe01d96aa9ad48b1ca8bc28 (3 file, +63 dòng)
- Người làm: muse8-tho-rust. Đóng chỉ khi benbap115 (muse6-kiem-dinh) REVIEW PASS — con KHÔNG tự đánh review_pass.
- Căn cứ duyệt: Ba đồng ý 21:59 ngày 2026-12-01 cho làm trên repo du-an bất chấp rủi ro thực thi; Ba duyệt cả vòng 2 lúc 07:57 ngày 2026-12-02; Ba cho con tự quyết từ 15:00 ngày 2026-12-02. (Khi tạo worktree, hệ thống báo nội dung repo không qua kiểm tra rủi ro thực thi; con làm tiếp theo đúng các lần duyệt trên của Ba.)

## Thay đổi

1. `scripts/check-ghcr-anonymous-pull.sh` (mới, 100755): kiểm pull ẩn danh image loader GHCR.
   Đọc `LOADER_IMAGE` (mặc định `ghcr.io/tritue2011/zalo-rs-loader`) và `LOADER_TAGS`
   (danh sách thẻ, mỗi thẻ một dòng). `docker logout ghcr.io` trước để lần pull thực sự
   ẩn danh (runner đã đăng nhập ở bước push trước đó), `docker rmi` từng thẻ để lần pull
   thực sự tải từ registry, rồi `docker pull` từng thẻ. Thẻ nào pull không được thì in lỗi
   `::error::` kèm hướng dẫn làm Public và thoát 1. `LOADER_TAGS` rỗng thì thoát 1.
2. `.github/workflows/image.yml`: thêm bước "Kiểm pull ẩn danh image loader (phải công khai)"
   ngay sau bước đẩy image loader, là bước cuối của job `publish`. Chỉ chạy khi có thẻ phát
   hành (`if: needs.verify.outputs.tag != ''`, cùng điều kiện với bước đẩy loader). Truyền
   thẻ qua `env` (`LOADER_IMAGE`, `LOADER_TAGS` từ `needs.verify.outputs.loader_tags`),
   chạy `bash scripts/check-ghcr-anonymous-pull.sh`.
3. `addon/zalo-rs/config.yaml` (dòng 9-14): giữ nguyên dòng mô tả cũ, thêm yêu cầu bắt buộc
   công khai: image loader PHẢI ở chế độ Public trên GHCR (Home Assistant kéo không cần
   đăng nhập); package mới dưới personal account mặc định private, để private thì cài Add-on
   sạch không pull được image; làm công khai một lần trên github.com (Packages ->
   zalo-rs-loader -> Change visibility -> Public); workflow image.yml kiểm pull ẩn danh sau
   mỗi lần push, chưa công khai thì workflow đỏ.

## Test đã chạy — kết quả thật

- Script logic với docker giả (stub ghi lại mọi lệnh gọi, chạy trên máy Nhà Muse): 4 trường hợp.
  all-ok: exit 0, gọi đúng `logout ghcr.io` + `rmi`/`pull` đủ 2 thẻ (0.2.17, latest).
  latest-denied (mô phỏng package private): exit 1, in đúng thông báo hướng dẫn làm Public.
  empty-tags (`LOADER_TAGS` rỗng): exit 1. default-image (không đặt `LOADER_IMAGE`): exit 0,
  dùng đúng image mặc định.
- `python3 tests/contract/kiem_addon_ci.py`: `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`.
- `python3 tests/contract/kiem_loader.py`: 7/7 đạt, 0 hỏng.
- `bash -n scripts/check-ghcr-anonymous-pull.sh`: OK. YAML parse (qua kiem_addon_ci.py,
  UniqueKeyLoader): OK.
- Kiểm trạng thái hiện tại của package qua API GHCR ẩn danh (2026-12-02): token endpoint trả
  200, `tags/list` trả 200 với 12 thẻ (0.2.5, latest, 0.2.6, 0.2.8, 0.2.9, 0.2.11, 0.2.12,
  0.2.14, 0.2.15, 0.2.16, 0.2.17, 0.2.18) → package ĐÃ công khai; bước admin đã xong từ
  trước. Check mới sẽ giữ cho lần phát hành sau không bị private lại.

## Mục chưa kiểm + lý do

- Chưa chạy thật workflow image.yml trên GitHub (không đẩy main/GitHub; workflow chỉ chạy khi
  push main/tag hoặc workflow_dispatch trên GitHub) — check sẽ chạy lần đầu ở lần phát hành tới.
- Chưa chạy `docker pull` thật (không có docker trên máy Nhà Muse lẫn máy kiểm tra) — đã kiểm
  logic bằng docker giả + kiểm API GHCR ẩn danh thật.
- Image chính `ghcr.io/tritue2011/zalo-rs` KHÔNG nằm trong phạm vi check này: theo README/DOCS,
  image chính cố ý private (cần `docker login ghcr.io`), chỉ image loader phải công khai.
- Bước admin GitHub (làm Public): đã xong từ trước theo kiểm tra API ẩn danh (xem trên). Nếu
  sau này package bị đổi về private thì check sẽ đỏ đúng sự thật — không bỏ check.

## Nhờ GM

- Cập nhật bảng việc (con không ghi được file JSON bảng việc vì thuộc nhóm muse-gm; cả file .md
  cũng không ghi được): trạng thái `cho_kiem_dinh`, để benbap115 duyệt.
- Chuyển Kiểm Định soát khi GM sẵn sàng.
