# Báo cáo soát lại phiếu RALO-TRIEN-KHAI-2-1 — REVIEW PASS (soát lại vòng 1 sau REVIEW FAIL)

- Phiếu: RALO-TRIEN-KHAI-2-1 (HIGH — GHCR image chưa chắc công khai: thêm kiểm pull ẩn danh sau push)
- Nhánh thợ: muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-1 @ 99339d79c1543a721fd46cff524cbd415f45d5d2
- Nhánh cơ sở: nguon/ralo-ralo-tich-hop-b145 @ efb7cafc2
- Người soát: muse6-kiem-dinh. Soát lại vòng 1 sau REVIEW FAIL ngày 02/12 (commit 3da09497a).
- Kết luận: **«REVIEW PASS»** — 0 critical/high/medium; 2 low (chỉ sai số liệu trong báo cáo thợ, không ảnh hưởng code). Chuẩn PASS theo GM dặn: 0 critical/high/medium.
- Thời gian soát: 2026-12-03 ~10:36–10:45 +07:00.

## Bảng đối chiếu khẳng định trong báo cáo thợ

| Khẳng định thợ | Bằng chứng của Kiểm Định | Kết quả |
|---|---|---|
| H1 đã sửa: script chấp nhận cả tên image đầy đủ và tên thẻ trần | Tự chạy `bash tests/contract/kiem_pull_an_danh.sh` trên nhánh thợ: 4/4 ĐẠT, `PULL_AN_DANH_OK=1`, exit 0. Trường hợp `ten-day-du` pull đúng `ghcr.io/tritue2011/zalo-rs-loader:0.2.17` và `...:latest` (không còn ghép đôi). Đối chiếu workflow: `image.yml:74-81` sinh `loader_tags` đúng dạng tên đầy đủ (`${LOADER}:${VER}` + `${LOADER}:latest`); script `check-ghcr-anonymous-pull.sh:44-47` dùng nguyên giá trị có `/`, chỉ ghép khi là tên thẻ trần | ĐÚNG |
| M1 đã sửa: thêm `tests/contract/kiem_pull_an_danh.sh` + nối vào CI | Test có thật, đã chạy 4/4 đạt (xem trên); `.github/workflows/ci.yml` có bước mới chạy test này sau bước `kiem_loader.py`. Đỏ-trước-xanh đã kiểm: chép test mới vào cây script cũ (ee056a957) rồi chạy → HỎNG 2/4, exit 1 (`ten-day-du` pull sai tên ghép đôi; `pull-bi-tu-choi` thoát 0 thay vì 1). Trên script đã sửa → ĐẠT 4/4 | ĐÚNG |
| L1 đã sửa: số dòng config.yaml thành 9-12 | Đối chiếu thật: khối chú thích mới nằm ở dòng **10-13** (dòng 9 là chú thích cũ có sẵn từ trước), không phải 9-12. Báo cáo thợ vẫn ghi sai, lệch 1 dòng | SAI — ghi L1 dưới đây (low) |
| `kiem_addon_ci.py`: `ADDON_CI_CHECK_OK=1` | Tự chạy trên nhánh thợ: `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0 | ĐÚNG |
| `kiem_loader.py`: 6 hỏng, lỗi có sẵn | Tự chạy trên nhánh thợ: **0 hỏng, exit 0** (8/8 ĐẠT). Số liệu 6 hỏng của thợ là trên bản sao kiểm tra thiếu token/bản lưu, không phải trên nhánh thợ; không phải hồi quy | Không hồi quy |
| Package đã công khai (12 thẻ) | Tự kiểm API GHCR ẩn danh ngày 03/12: token endpoint 200, `tags/list` 200, đúng 12 thẻ (0.2.5, latest, 0.2.6, 0.2.8, 0.2.9, 0.2.11, 0.2.12, 0.2.14, 0.2.15, 0.2.16, 0.2.17, 0.2.18) | ĐÚNG |
| YAML parse OK; `bash -n` OK | Tự chạy: `python3 -c yaml.safe_load` cả 3 tệp (image.yml, ci.yml, config.yaml) OK; `bash -n` cả 2 script OK | ĐÚNG |

## Lệnh kiểm chứng tự chạy (đều trên nhánh thợ @ 99339d79c, trừ khi ghi khác)

- `bash tests/contract/kiem_pull_an_danh.sh` → 4/4 ĐẠT (`ten-day-du`, `ten-the-tran`, `pull-bi-tu-choi`, `the-rong`), `PULL_AN_DANH_OK=1`, exit 0.
- Đỏ-trước-xanh: cùng test trên script cũ ee056a957 → HỎNG 2/4, `KIEM_PULL_AN_DANH_FAIL=1`, exit 1.
- `python3 tests/contract/kiem_addon_ci.py` → `ADDON_CI_CHECK_OK=1; VERSION=0.2.17; WORKFLOWS=6`, exit 0.
- `python3 tests/contract/kiem_loader.py` → 0 hỏng, exit 0.
- `ocr delegate preview --format json --from efb7cafc2 --to 99339d79c` → 6 tệp, 5 soát được, 1 loại (báo cáo .md). `ocr delegate rule` cùng phạm vi → áp nhóm luật workflow/YAML/script, tự soát từng tệp theo luật (không chạy `ocr review`).
- API GHCR ẩn danh (curl, 03/12): token 200, `tags/list` 200, 12 thẻ như trên.
- OCR v1.14.4 đã cài lại trong lượt này (VM thay mới xóa npm global; `npm install -g @alibaba-group/open-code-review@1.14.4`, `ocr --version` ra v1.14.4).

## Tự soát OCR — độ phủ và kết quả

- Tổng 6 tệp / đã soát 5 / bỏ qua 1 (bao-cao/RALO-TRIEN-KHAI-2-1.md, không phải mã) / tỉ lệ 5/6.
- Đã soát: `.github/workflows/ci.yml`, `.github/workflows/image.yml`, `addon/zalo-rs/config.yaml`, `scripts/check-ghcr-anonymous-pull.sh`, `tests/contract/kiem_pull_an_danh.sh`.
- Workflow: bước kiểm mới đứng sau bước đẩy loader, là bước cuối job `publish`, cùng điều kiện `if: needs.verify.outputs.tag != ''` với bước đẩy — không chạy lệch; `LOADER_TAGS` truyền qua `env`, không nội suy `${{ }}` trực tiếp trong `run` (không lỗi script injection); không in secret, không thêm quyền, không đổi action nào. Script: `set -euo pipefail`, `docker pull "${REF}"` có quote, `LOADER_TAGS` rỗng thoát 1, pull hỏng đặt `FAILED=1` và thoát 1, không nuốt lỗi (chỉ `|| true` ở `logout`/`rmi` là cố ý). Test giả docker: ghi log đầy đủ, dọn thư mục tạm bằng trap, không cần docker thật.
- Không phát hiện critical/high/medium.

## An ninh và phạm vi

- Diff so với cơ sở: đúng 6 tệp (5 tệp mã + báo cáo thợ), +230 dòng, 0 dòng xóa — toàn bộ trong phạm vi phiếu (workflow image.yml, config.yaml, script kiểm, test, CI). Không chạm tệp ngoài phạm vi, không thêm tính năng.
- Không có bí mật/token/key/đường dẫn tuyệt đối trong diff. Các kết quả grep thấy (`ZALO_PC_APP_PASSWORD=<redacted>`, `app_password: ""`) đều là dòng có sẵn từ trước, không thuộc diff này.
- Lưu ý nhỏ (không phải lỗi): `case */*` coi mọi giá trị chứa `/` là tên đầy đủ — thẻ thật không chứa `/` nên không ảnh hưởng; tên đầy đủ không kèm `:tag` sẽ pull `:latest` ngầm định, đúng hành vi docker mặc định.

## Phát hiện

- L1 (low) — Báo cáo thợ vẫn ghi sai số dòng config.yaml: báo cáo ghi khối yêu cầu công khai ở dòng 9-12, thực tế khối mới nằm ở dòng 10-13 (`addon/zalo-rs/config.yaml:10-13`; dòng 9 là chú thích cũ có sẵn). Chỉ sai số liệu trong báo cáo, code đúng. Thợ sửa lại số dòng khi rảnh, không chặn PASS.
- L2 (low) — Đầu báo cáo thợ ghi "Commit code: 1cd32d0ea" là commit trước khi sửa; commit nộp để soát là 99339d79c. Chỉ sai tham chiếu trong báo cáo, không ảnh hưởng code.

## Mục chưa kiểm + lý do

- Chưa chạy thật workflow image.yml trên GitHub (không đẩy main/GitHub; workflow chỉ chạy khi push main/tag hoặc workflow_dispatch) — check sẽ chạy lần đầu ở lần phát hành tới.
- Chưa chạy `docker pull` thật (không có docker trên máy soát lẫn máy Nhà Muse) — đã kiểm logic bằng docker giả (4/4 đạt, đỏ-trước-xanh đã kiểm) + kiểm API GHCR ẩn danh thật (package đang Public, 12 thẻ).
- Image chính `ghcr.io/tritue2011/zalo-rs` không nằm trong phạm vi check này (cố ý private, cần `docker login`), chỉ image loader phải công khai.

## Kết luận

**«REVIEW PASS»** — H1 và M1 của REVIEW FAIL vòng 1 đã sửa đúng và đã kiểm chứng độc lập (test 4/4 đạt, đỏ-trước-xanh đạt, API GHCR xác nhận package đang Public). Chỉ còn 2 low là sai số liệu trong báo cáo thợ (số dòng config.yaml, commit tham chiếu), không ảnh hưởng code. GM quyết 2 low có cần thợ sửa báo cáo hay không.
