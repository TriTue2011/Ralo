## LUẬT CHUNG «BỎ TÊN» (chủ máy 15/12 09:4x — BẮT BUỘC)
- Chủ máy: «không nhắc bất cứ từ ngữ nào liên quan [tới Zalo]. Còn API hay URL vẫn phải giữ nguyên.»
- BỎ: mọi chữ «Zalo»/«zalo» (mọi hoa thường, cả ghép như zalo_bot, ZaloCall…) trong chữ hiển thị, README/tài liệu, mô tả, chú thích mã, tên biến/hàm/lớp/tệp/thư mục nội bộ, nhãn HA, thông báo lỗi.
- GIỮ NGUYÊN (không được sửa): URL/tên miền máy chủ (vd *.zalo.me, *.zaloapp.com, zalo.me/…), đường dẫn & tên trường API của máy chủ (JSON/khoá giao thức), tên trường REST của app Ralo mà client khác đang gọi. Khi phải nhắc tới nền tảng, dùng từ trung tính thống nhất (bảng thuật ngữ đề xuất trong KET-QUA, vd «máy chủ», «app điện thoại», «ứng dụng gốc»).
- KHÔNG đổi unique_id/entity_id hiện có của HA (bài học 14/12: đổi tên entity làm cảnh báo camera hỏng 17 giờ). Tên trường dịch vụ/khoá input cũ có chứa chữ cũ: thêm tên mới, VẪN NHẬN tên cũ (bí danh) — không phá automation đang chạy.
- Chưa đổi định danh hạ tầng: slug add-on, tên ảnh Docker ghcr, tên gói/crate, tên nhị phân, tên container — để BƯỚC 2 (Claude lập kế hoạch chuyển dữ liệu). Ghi danh sách các chỗ này vào KET-QUA mục «Để bước 2».
- Kiểm: `git grep -ic zalo` sau khi sửa chỉ còn các dòng thuộc diện GIỮ NGUYÊN hoặc «Để bước 2»; liệt kê đủ trong KET-QUA kèm lý do từng nhóm.

## MỤC TIÊU THẬT (chủ máy 15/12 09:5x — đọc trước mọi luật khác)
«Phải hiểu cho đúng, tránh làm lỗi Ralo. Tôi chỉ muốn không có từ nào liên quan để khi người khác TÌM KIẾM không hiện ra.»
- Ưu tiên 1: KHÔNG làm hỏng Ralo/HA/automation đang chạy. Chỗ nào đổi có rủi ro chức năng ⇒ không đổi, ghi vào KET-QUA «Để Claude quyết».
- Ưu tiên 2: những gì công khai, tìm được (nội dung kho GitHub công khai, README, mô tả, tên tệp/thư mục, chú thích, nhãn) không còn từ đó.
- URL/API giữ nguyên chức năng. Nếu chuỗi URL/API chứa từ đó, KHÔNG tự ý mã hoá/che — liệt kê số lượng và vị trí trong KET-QUA để Claude hỏi chủ máy.
