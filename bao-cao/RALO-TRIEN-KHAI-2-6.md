# Báo cáo phiếu RALO-TRIEN-KHAI-2-6 — Gỡ 15 file .pyc khỏi cây + thêm kiểm chặn

- **Phiếu:** RALO-TRIEN-KHAI-2-6 (Vòng 2, sửa REVIEW FAIL #6 của Codex, báo cáo codex-muse/ralo-soat-muse-v1.md)
- **Nhánh cơ sở:** `nguon/ralo-ralo-tich-hop-b145`, đầu `efb7cafc2`
- **Nhánh làm:** `muse/muse8-tho-rust/RALO-TRIEN-KHAI-2-6`
- **Ba đã duyệt:** làm trên repo du-an bất chấp rủi ro thực thi (21:59 ngày 2026-12-01 và duyệt cả vòng 2 lúc 07:57 ngày 2026-12-02).
- **Đóng chỉ khi:** benbap115 (muse6-kiem-dinh) REVIEW PASS — con KHÔNG tự đánh review_pass.

## Thay đổi

1. **Gỡ 15 tệp .pyc khỏi cây** bằng `git rm --cached` (không xóa file local):
   - `deploy/__pycache__/phat-hanh.cpython-310.pyc` (1 tệp)
   - `tests/contract/__pycache__/` (14 tệp: kiem_addon_ci, kiem_hop_dong, kiem_m10_binary, kiem_m11_video, kiem_m4b_snapshot, kiem_m4b_wire, kiem_m5_snapshot, kiem_m6, kiem_svc_catalog, quet_ui, sinh_m11_vectors, sinh_m4b_vectors, sinh_m5_vectors, tao_mau_ws — đều `.cpython-310.pyc`)
   - Cả 15 tệp vẫn còn trên đĩa local sau khi gỡ (đã kiểm chứng bằng `ls`/`find`).
   - `.gitignore` đã có `__pycache__/` và `*.pyc` từ trước nên không cần sửa.
2. **Thêm kiểm contract** `tests/contract/kiem_khong_pyc.py` (chuẩn thư viện, theo mẫu `kiem_addon_ci.py`): chạy `git ls-files`, assert không còn tệp `.pyc` và không còn tệp trong `__pycache__`; chạy bằng `python3 tests/contract/kiem_khong_pyc.py`, mã 0 = đạt.
3. **Thêm bước CI** trong `.github/workflows/ci.yml` chạy kiểm mới sau bước `kiem_loader.py`, để kiểm chặn chạy ở mọi lần CI.

## Test

- **Trước khi gỡ:** kiểm mới fail (exit 1), liệt kê đúng 15 tệp .pyc — chứng tỏ kiểm bắt đúng lỗi.
- **Sau khi gỡ:** `git ls-files | grep .pyc` rỗng; kiểm mới `KHONG_PYC_OK=1; TRACKED_FILES=1699` (exit 0).
- `python3 tests/contract/quet_ui.py`: exit 0 (`UI_SCAN_FILES=20; REVIEW_HITS=0`).
- `python3 tests/contract/kiem_loader.py`: exit 1, `KẾT QUẢ: 6 hỏng` — đã đối chiếu trên cây gốc `efb7cafc2` (worktree tạm, đã xóa): lỗi giống hệt từng byte, có sẵn từ trước, không do phiếu này.

## Mục chưa kiểm + lý do

- Chưa chạy toàn bộ CI trên GitHub (chỉ chạy local các kiểm contract liên quan); CI đầy đủ sẽ chạy khi mở PR/gộp.
- Chưa kiểm chứng metadata `co_filename` của từng .pyc đã gỡ có chứa đường dẫn tuyệt đối hay không — không cần thiết cho việc gỡ, tệp đã khỏi cây.
- `kiem_loader.py` lỗi sẵn 6 trường hợp trên cây gốc (nêu trên); cần phiếu riêng điều tra, ngoài phạm vi phiếu này.
- Không đẩy `main`/`nguon`/GitHub; không thử lệnh GHI trên tài khoản Zalo thật.
