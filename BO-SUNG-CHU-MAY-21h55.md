# Việc: ralo-giong-apk-dieu-huong-1214 — Tra soát APK: điều hướng và hiển thị WebUI giống app Zalo nhất có thể

Loại việc: lon
Kho: worktree cùng tên, cắt từ bản đang chạy 8095 (`0.2.52-th1214e`). Hộp cát không có cargo; Claude biên dịch/test/chụp. APK: `tham-khao/apk-26-11-02/` (mã Java) và tài nguyên giải mã `/opt/claude-c2a/oc-logs/apk-26-11-02/tainguyen` (layout/dimens/màu/drawable) — LÀM THEO APK, ghi tệp:dòng nguồn cho mỗi thứ làm theo.
QUY TẮC: chế độ ĐT chỉ dùng giao thức app điện thoại; không đổi PC/Web ngoài phạm vi. WebUI phải đạt khổ 348px chữ 18,8px (không tràn ngang, không chữ dựng đứng) VÀ màn rộng. Không gọi lệnh GHI lên máy chủ thật, không push, không restart.
Kết thúc: KET-QUA.md (nguồn APK tệp:dòng, chỗ sửa), HOAN-TAT.md, tự soát OCR. Test node cho phần WebUI, test Rust cho phần máy chủ; test hiện có không hỏng thêm, KHÔNG nới khẳng định.
Kiểm chứng: true

## Chủ máy (14/12): «Tra soát lại apk đi, làm app phải giống apk nhất có thể ở điều hướng hiển thị» — ảnh app thật trong `anh-chu-may/`:
- `app-thong-tin-nhom.jpg`: Thông tin nhóm — ảnh ghép thành viên, tên, 4 nút tròn (Tìm tin nhắn, Thêm thành viên, Quản lý nhóm, Tắt thông báo), «Ảnh, file, link» + dải ảnh + mũi tên, Thành viên (n), Link nhóm (Đang tắt), Bảng tin nhóm, Thông báo, Sắp xếp và phân loại…
- `app-thong-tin-nguoi.jpg`: Thông tin người — ảnh, tên, 3 nút (Tìm tin nhắn, Xem trang cá nhân, Tắt thông báo), Ảnh/file/link, Nhóm chung (n), Thêm vào nhóm, Thông báo, Sắp xếp và phân loại, Dịch trò chuyện…
- `app-menu-tin-1.jpg`, `app-menu-tin-2.jpg`: bấm giữ tin — hàng 6 cảm xúc + «+» nổi trên tin, bảng 12 thao tác lưới 4 cột có biểu tượng màu (Trả lời, Chuyển tiếp, Lưu My Documents, Sao chép, Ghim, Nhắc hẹn, Chọn nhiều, Tạo tin nhắn nhanh, Dịch, Đọc văn bản, Chi tiết, Xóa); nền mờ phần còn lại.
- `app-bam-giu-so.jpg`: bấm giữ chuỗi số/điện thoại trong tin ⇒ hộp «Sao chép / Gọi điện / Tìm bạn từ số này / Lưu vào danh bạ máy».

## Việc cần làm
A. Liệt kê các màn/khung WebUI đang KHÁC app (thông tin hội thoại người/nhóm, menu bấm giữ tin, bấm giữ số/link, thanh trên khung chat, màn danh sách) — đối chiếu layout tài nguyên APK; ghi bảng khác biệt.
B. Làm lại theo APK: thông tin nhóm, thông tin người, menu bấm giữ tin (cảm xúc + lưới thao tác có biểu tượng), bấm giữ số/link. Chức năng nào Ralo chưa có thì nút vẫn hiện như app nhưng báo rõ «chưa hỗ trợ» (không giấu, không làm giả).
C. Giữ chức năng hiện có; chỉ đổi điều hướng/hiển thị.

## Chủ máy bổ sung (14/12 21:2x)
- «Xem lại APK thật kỹ với cá nhân, nhóm» — trang Thông tin người và Thông tin nhóm phải đủ mục như app (mọi dòng, mọi nút).
- «Ralo có cái gì bổ sung khác Zalo thì cũng tích hợp vào» — các tính năng riêng Ralo (AI tự trả lời, tự xoá Ralo, HA, xuất dữ liệu, thông báo…) đặt vào đúng chỗ tương ứng trong điều hướng kiểu app, không để rời rạc.
- Áp cho cả PC/Web (WebUI dùng chung).

## Chủ máy bổ sung (14/12 21:5x) — TRỌNG TÂM: KHUNG CHAT cá nhân và KHUNG CHAT nhóm giống APK nhất có thể (hiển thị + điều hướng)
Ảnh app thật: `anh-chu-may/app-khung-chat-ca-nhan.jpg` (1-1 Bot Thử: thanh trên ← tên, nút gọi, gọi video, menu ☰; bong bóng; «GỌI LẠI» thẻ cuộc gọi; mốc giờ giữa «19:43 11/12/2026»; nút cuộn xuống), `anh-chu-may/app-khung-chat-nhom.jpg` + `app-khung-chat-nhom-2.jpg` (nhóm «AI học hỏi»: tên + «2 thành viên», nút gọi video nhóm, tìm, menu; tên người gửi trên bong bóng; dải hệ thống giữa; «TIN NHẮN TỰ XÓA»; khung soạn «Tin nhắn tự xóa», 😊, ⋯, mic, ảnh).
Đối chiếu từng phần với layout APK (màn chat: thanh tiêu đề, danh sách tin, bong bóng gửi/nhận, ảnh đại diện + tên trong nhóm, mốc thời gian, tin hệ thống, thẻ cuộc gọi, trích dẫn trả lời, cảm xúc trên bong bóng, khung soạn và các nút, bảng ⋯, nút cuộn xuống, thanh ghim) — ghi bảng khác biệt + nguồn tệp:dòng, rồi làm lại cho giống. Chức năng hiện có giữ nguyên; nút app có mà Ralo chưa có chức năng thì hiện và báo «chưa hỗ trợ». Khổ 348px chữ 18,8px VÀ màn rộng (màn rộng giữ bố cục 3 cột nhưng khung chat theo kiểu app).

## Chủ máy nhấn mạnh (14/12 22:0x): «Khung chat nhưng có cả ĐIỀU HƯỚNG đúng»
Mọi chỗ bấm trong khung chat phải dẫn đúng nơi như app (đọc luồng điều hướng trong APK — Activity/Fragment/ZaloView mở ra khi bấm, ghi tệp:dòng):
- ← quay lại danh sách; bấm tên/ảnh trên thanh tiêu đề ⇒ trang Thông tin (người: «Thông tin» với Tìm tin nhắn / Xem trang cá nhân / Tắt thông báo…; nhóm: Thông tin nhóm…); ☰ ⇒ cùng trang Thông tin; 🔍 ⇒ tìm trong hội thoại; nút gọi/gọi video; trong nhóm nút gọi video nhóm.
- Bấm ảnh đại diện / tên người gửi trong nhóm ⇒ trang cá nhân người đó; bấm giữ tin ⇒ cảm xúc + lưới thao tác; bấm số/link ⇒ hộp lựa chọn; bấm ảnh/video ⇒ xem toàn màn hình có vuốt; bấm thẻ cuộc gọi «GỌI LẠI» ⇒ gọi lại; bấm tin trả lời ⇒ cuộn tới tin gốc; bấm thanh ghim ⇒ tới tin ghim / danh sách ghim; bấm dải «Thay đổi» ở tin tự xoá ⇒ chọn thời gian tự xoá.
- Trong trang Thông tin: từng dòng mở đúng màn con (Ảnh/file/link, Thành viên, Nhóm chung, Link nhóm, Bảng tin nhóm, Thông báo, Quản lý nhóm…) và ← quay đúng về khung chat.
- Nút Back của trình duyệt/điện thoại đi đúng ngược chuỗi điều hướng (dùng lịch sử #hash như hiện có), không thoát ra ngoài.
Test node: từng đường điều hướng trên mở đúng màn và quay lại đúng.
