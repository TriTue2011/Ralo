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
3. `addon/zalo-rs/config.yaml` (dòng 9-12): giữ nguyên dòng mô tả cũ, thêm yêu cầu bắt buộc
   công khai: image loader PHẢI ở chế độ Public trên GHCR (Home Assistant kéo không cần
   đăng nhập); package mới dưới personal account mặc định private, để private thì cài Add-on
   sạch không pull được image; làm công khai một lần trên github.com (Packages ->
   zalo-rs-loader -> Change visibility -> Public); workflow image.yml kiểm pull ẩn danh sau
   mỗi lần push, chưa công khai thì workflow đỏ.

## Sửa REVIEW FAIL (vòng 1 — Bao Cong, 23:28 02/12; con sửa TRỰC TIẾP, không subagent)

- H1: workflow truyền `LOADER_TAGS` là tên image đầy đủ (`ghcr.io/tritue2011/zalo-rs-loader:0.2.17`,
  `...:latest`, từ `needs.verify.outputs.loader_tags`) nhưng script cũ chỉ nhận tên thẻ trần nên
  ghép ra `ghcr.io/tritue2011/zalo-rs-loader:ghcr.io/tritue2011/zalo-rs-loader:0.2.17`, docker pull
  luôn lỗi. Sửa: script chấp nhận cả hai dạng — giá trị có `/` (tên đầy đủ) dùng nguyên, tên thẻ
  trần ghép với `LOADER_IMAGE`. Không sửa workflow vì `loader_tags` còn dùng làm `tags:` cho bước
  đẩy image (cần tên đầy đủ).
- M1: thêm `tests/contract/kiem_pull_an_danh.sh` (docker giả, không cần docker thật), chạy script
  với đúng giá trị `LOADER_TAGS` workflow truyền: tên đầy đủ đạt, tên thẻ trần đạt (tương thích cũ),
  pull bị từ chối phải thoát 1, `LOADER_TAGS` rỗng thoát 1. Nối vào CI (`.github/workflows/ci.yml`,
  sau bước `kiem_loader.py`).
- L1: sửa số dòng `config.yaml` trong báo cáo thành 9-12 theo kiểm định.

## Test đã chạy — kết quả thật

- Script logic với docker giả (stub ghi lại mọi lệnh gọi, chạy trên máy Nhà Muse): 4 trường hợp.
  all-ok: exit 0, gọi đúng `logout ghcr.io` + `rmi`/`pull` đủ 2 thẻ (0.2.17, latest).
  latest-denied (mô phỏng package private): exit 1, in đúng thông báo hướng dẫn làm Public.
  empty-tags (`LOADER_TAGS` rỗng): exit 1. default-image (không đặt `LOADER_IMAGE`): exit 0,
  dùng đúng image mặc định.
- Test mới `bash tests/contract/kiem_pull_an_danh.sh`: 4/4 đạt, `PULL_AN_DANH_OK=1`.
  Đỏ-trước-xanh: trên script cũ, test HỎNG (pull đúng tên sai đã ghép đôi
  `ghcr.io/tritue2011/zalo-rs-loader:ghcr.io/...:0.2.17`; trường hợp pull bị từ chối thoát 0
  thay vì 1); trên script đã sửa, test ĐẠT cả 4 trường hợp.
- `python3 tests/contract/kiem_addon_ci.py`: `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`
  (chạy trên bản sao kiểm tra, đã chép đủ 4 file đã đổi).
- `python3 tests/contract/kiem_loader.py`: 6 hỏng, exit 1 — đối chiếu bằng `git stash` trên cây
  gốc: output giống hệt, lỗi có sẵn từ trước (chưa điền github_token, không có bản đã lưu),
  không do phiếu này.
- `bash -n scripts/check-ghcr-anonymous-pull.sh`: OK. `bash -n tests/contract/kiem_pull_an_danh.sh`: OK.
  YAML parse (qua kiem_addon_ci.py, UniqueKeyLoader): OK.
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
- Chuyển Kiểm Định soát lại vòng 1 khi GM sẵn sàng (Bao Cong soát lại H1/M1/L1).
