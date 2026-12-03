# Báo cáo soát phiếu RALO-TRIEN-KHAI-2-6 (vòng 1) — Kiểm Định

**KẾT QUẢ: REVIEW PASS — nhánh thợ gỡ đúng 15 tệp .pyc khỏi cây, kiểm chặn mới đỏ-trước-xanh đã kiểm chứng, không còn lỗi critical/high.**

- **Phiếu:** RALO-TRIEN-KHAI-2-6 (vòng 2, sửa REVIEW FAIL #6 của Codex)
- **Nhánh thợ:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-6` @ `d17d60bc0aa73aa6eaeea4e3d5dd727dd971ef52` (1 commit, cha là `efb7cafc2`)
- **Nhánh cơ sở:** `nguon/ralo-ralo-tich-hop-b145` @ `efb7cafc20c1952ba2ef22e072e76ca790ee55d3`
- **Nhánh báo cáo này:** `muse/muse6-kiem-dinh/RALO-TRIEN-KHAI-2-6`
- **Người soát:** muse6-kiem-dinh (benbap115)

## Bảng đối chiếu khẳng định trong báo cáo thợ

| Khẳng định trong báo cáo thợ | Lệnh kiểm chứng của Kiểm Định | Kết quả | Đúng/sai |
|---|---|---|---|
| Gỡ 15 tệp .pyc bằng `git rm --cached` (1 ở `deploy/`, 14 ở `tests/contract/`) | `git ls-tree -r --name-only efb7cafc2 \| grep '\.pyc$'` → 15 tệp; `git --no-pager diff --name-only --diff-filter=D efb7cafc2..d17d60bc0` → đúng 15 tệp đó, `diff` hai danh sách rỗng | Danh sách gỡ trùng khít danh sách .pyc trên cây gốc | Đúng |
| Nhánh thợ không còn .pyc | `git ls-tree -r --name-only d17d60bc0 \| grep -c '\.pyc$'` → 0; `git ls-files \| grep -c '\.pyc$'` trong worktree nhánh thợ → 0 | 0 tệp .pyc | Đúng |
| `.gitignore` đã có `__pycache__/` và `*.pyc` từ trước | `grep -n 'pyc\|__pycache__' .gitignore` → dòng 23 `__pycache__/`, dòng 24 `*.pyc` | Có sẵn, không cần sửa | Đúng |
| Kiểm mới `kiem_khong_pyc.py` đỏ-trước-xanh (fail 15 tệp → pass 0 tệp) | Chép kiểm mới sang worktree cây gốc `efb7cafc2` rồi chạy: exit 1, `AssertionError: cây còn 15 tệp .pyc...` (liệt kê đúng 15 tệp); chạy trên nhánh thợ: exit 0, `KHONG_PYC_OK=1; TRACKED_FILES=1701` | Đỏ trên cây gốc, xanh trên nhánh thợ | Đúng |
| `quet_ui.py` exit 0 | `python3 tests/contract/quet_ui.py` trên nhánh thợ → exit 0, `UI_SCAN_FILES=20; UI_BYTES=6379065; REVIEW_HITS=0` | Đạt | Đúng |
| `kiem_loader.py` 6 lỗi, giống hệt trên cây gốc | `python3 tests/contract/kiem_loader.py` trên nhánh thợ và trên cây gốc, lưu output rồi `diff` | Cả hai đều exit 0, `KẾT QUẢ: 0 hỏng`, output giống hệt từng byte | Đúng một nửa — xem L2 dưới đây |
| `TRACKED_FILES=1699` | `git ls-files \| wc -l` trên nhánh thợ → 1701 | Chênh 2 tệp — xem L1 dưới đây | Sai số, không ảnh hưởng kết luận |

## Kiểm chứng tự chạy (Kiểm Định)

1. `git fetch --all` rồi `git ls-files | grep -c '\.pyc$'` trên nhánh thợ → 0 (exit 0).
2. `python3 tests/contract/kiem_khong_pyc.py` trên nhánh thợ → exit 0, `KHONG_PYC_OK=1; TRACKED_FILES=1701`.
3. `python3 tests/contract/quet_ui.py` trên nhánh thợ → exit 0, `REVIEW_HITS=0`.
4. `python3 tests/contract/kiem_loader.py` trên nhánh thợ và trên cây gốc `efb7cafc2` → cả hai exit 0, `KẾT QUẢ: 0 hỏng`, `diff` hai output rỗng (giống hệt từng byte).
5. **Đột biến:** khôi phục 1 tệp .pyc (`tests/contract/__pycache__/kiem_m6.cpython-310.pyc` từ cây gốc) vào index bằng `git add -f` rồi chạy kiểm mới → exit 1, `AssertionError: cây còn 1 tệp .pyc được đưa vào nhánh: tests/contract/__pycache__/kiem_m6.cpython-310.pyc`. Gỡ đột biến (`git reset`, xóa tệp) rồi chạy lại → exit 0. Kiểm chặn bắt đúng lỗi.
6. `git --no-pager diff --stat efb7cafc2..d17d60bc0` → 18 tệp: 15 .pyc bị gỡ + `tests/contract/kiem_khong_pyc.py` (mới, 40 dòng) + `.github/workflows/ci.yml` (+3 dòng, thêm bước chạy kiểm mới sau bước `kiem_loader.py`) + `bao-cao/RALO-TRIEN-KHAI-2-6.md` (mới). Không chạm tệp nào ngoài phạm vi.

## Soát OCR ủy quyền

- `ocr delegate preview --format json --from efb7cafc2 --to origin/muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-6` (OCR v1.14.4, cài lại do VM thay mới làm mất npm global) → exit 0: tổng 18 tệp, 2 tệp soát được (`.github/workflows/ci.yml`, `tests/contract/kiem_khong_pyc.py`), 16 tệp loại (15 .pyc nhị phân + báo cáo .md).
- `ocr delegate rule --format json` trên 2 tệp soát được → exit 0, không có finding; con tự đọc diff từng tệp theo nhóm luật.
- **Không chạy `ocr review`, không cấu hình API key.**
- Độ phủ: 2/2 tệp văn bản đã soát (100%); 15 .pyc chỉ kiểm bằng `git ls-files`/`git ls-tree` (đã gỡ khỏi cây, không còn nội dung để soát); báo cáo .md đã đọc.

## Đọc diff từng tệp

- `tests/contract/kiem_khong_pyc.py` (mới, 40 dòng): theo đúng mẫu `ROOT = Path(__file__).resolve().parents[2]` của `kiem_addon_ci.py`; chạy `git -C <ROOT> ls-files` bằng `subprocess.run` với danh sách tham số cố định (không shell, không input người dùng); assert không còn tệp `.pyc` và không còn tệp trong `__pycache__/`; chỉ in số lượng và tối đa 10 đường dẫn tương đối. Không bí mật, không đường dẫn tuyệt đối.
- `.github/workflows/ci.yml` (+3 dòng): thêm một bước `run: python3 tests/contract/kiem_khong_pyc.py` sau bước `kiem_loader.py`; không đổi quyền, không dùng secret, không ghép chuỗi từ input ngoài.
- 15 tệp .pyc bị gỡ: đúng danh sách trên cây gốc; việc gỡ loại luôn metadata `co_filename` chứa đường dẫn tuyệt đối của worktree khác ra khỏi cây (lỗi gốc của REVIEW FAIL #6).

## An ninh và phạm vi

- Không có bí mật/token/khóa, không có đường dẫn tuyệt đối, không có dữ liệu người dùng trong diff hay trong kiểm mới.
- Phạm vi đúng phiếu: chỉ gỡ .pyc, thêm kiểm chặn và bước CI. Không thêm tính năng, không sửa logic nào khác.
- Lưu ý: `git add` thường từ chối tệp `.pyc` vì `.gitignore` đã chặn (đã kiểm: `git add` báo ignored, phải `git add -f` mới đưa vào được) — kiểm chặn là lớp phòng thủ cho trường hợp ai đó force-add.

## Lỗi còn lại (đều low, GM quyết)

- **L1 (low) — báo cáo thợ ghi sai số lượng tệp theo dõi:** báo cáo ghi `TRACKED_FILES=1699`, con đo lại là 1701 (`git ls-files | wc -l` trên nhánh thợ; cây gốc có 1714 tệp, trừ 15 .pyc, cộng 2 tệp mới = 1701). Thợ có thể đã chạy kiểm trước khi đưa 2 tệp mới vào index. Không ảnh hưởng kết luận vì kiểm vẫn exit 0 và `git ls-files | grep .pyc` rỗng.
- **L2 (low) — số lỗi `kiem_loader.py` trong báo cáo thợ không tái hiện được:** báo cáo ghi exit 1, `KẾT QUẢ: 6 hỏng` trên cả hai cây; con chạy lại trên cả hai cây đều exit 0, `KẾT QUẢ: 0 hỏng`, output giống hệt từng byte. Phần quan trọng của khẳng định — lỗi (nếu có) giống hệt trên cây gốc, có sẵn từ trước, ngoài phạm vi phiếu — vẫn đúng theo phép đối chiếu của con (hai cây cho kết quả như nhau). Chỉ con số 6 không khớp với môi trường chạy lại của con; cần thợ ghi chú lại nếu chạy lại vẫn thấy 6.

## Mục chưa kiểm + lý do

- Chưa chạy toàn bộ CI trên GitHub (chỉ chạy local các kiểm contract liên quan); CI đầy đủ sẽ chạy khi mở PR/gộp — giống mục chưa kiểm của thợ.
- Chưa kiểm chứng metadata `co_filename` của từng .pyc đã gỡ có chứa đường dẫn tuyệt đối hay không — không cần thiết cho việc gỡ, tệp đã khỏi cây (thợ cũng ghi như vậy).
- Chưa kiểm chứng khẳng định "cả 15 tệp vẫn còn trên đĩa local" của thợ — đó là trạng thái đĩa máy thợ, không kiểm được từ xa; `git rm --cached` theo thiết kế không xóa tệp local.
- Không cần cargo/rust-anything cho phiếu này: diff không chạm mã Rust, chỉ có kiểm Python và CI; nên không cài thêm công cụ Rust.
- `kiem_loader.py` có 0 hỏng trong môi trường chạy lại của con (xem L2); nếu GM muốn điều tra vì sao thợ thấy 6 hỏng thì cần phiếu riêng, ngoài phạm vi phiếu này.

## Kết luận

**REVIEW PASS.** 0 critical/high, kiểm chặn mới đỏ-trước-xanh đã kiểm chứng bằng đột biến, kiểm chứng tự chạy đạt. Hai lỗi low (L1, L2) chỉ là số liệu trong báo cáo thợ không khớp với phép chạy lại, không phải lỗi trong mã; GM quyết có cần thợ sửa báo cáo hay không.
