# Kho chung Google Drive của Ralo

Docker, add-on HA và macOS dùng cùng module Rust, thư mục Drive theo UID Zalo.
App Zalo chính thức trên điện thoại/PC KHÔNG đọc được kho này. Chỉ Ralo,
kể cả WebUI Ralo mở trên điện thoại, đọc được lịch sử trong kho.

1. Trong **Sao lưu → Google Drive**, nhập OAuth Client ID/secret của chính bạn,
   đăng ký Redirect URI tương ứng. Mọi máy dùng cùng client và Google account:
   quyền `drive.file` của một client khác không tự thấy kho của client ban đầu.
2. Bấm **Lưu Drive**, **Cấp quyền Google**, mở liên kết rồi lấy `code`, `state`
   từ URL chuyển hướng, nhập và bấm **Kết nối**. Không chia sẻ URL này.
   Token/config lưu riêng tư trong data; API chỉ trả `key_hint`.
3. Máy mới nhập cùng mật khẩu mã hoá nếu kho đã dùng mã hoá. Dấu kiểm trên Drive
   chỉ chứa chuỗi kiểm chứng mã hoá bằng AES-GCM/PBKDF2 và salt; không chứa mật khẩu.
   Sai mật khẩu dừng trước khi ghi đoạn/media. Không đổi chế độ mã hoá của kho đang dùng.
4. Worker bắt đầu kéo khi kho nhận tin sẵn sàng và đã nối Drive; nút **Đồng bộ ngay**
   đẩy và kéo. Bật đồng bộ để lặp theo chu kỳ mặc định 30 phút. UI/API và sensor HA
   trả số đoạn đã kéo/tổng. Con trỏ đọc riêng từng máy nguồn, chỉ lưu sau gộp thành công.
5. Mỗi máy có device_id bền trong data; không sao chép drive.json sang máy khác.
   Đoạn có số thứ tự riêng, UID, device_id; nhập bằng gộp SQLite có khử trùng ID
   trong hội thoại, giữ thu hồi và dấu xoá. Xung đột dùng thời gian thay đổi:
   cần đồng hồ hệ thống đúng. Máy chỉ xoay vòng chuỗi đầy đủ/tăng dần của chính mình.
   Bản đầy đủ theo lịch giờ/múi giờ của sao lưu local, giữ K chuỗi như trước.
   Khi nối Drive, tự dọn tin theo tuổi/số lượng được vô hiệu để không biến việc
   giảm dung lượng một máy thành xoá lịch sử chung; dọn media vẫn hoạt động.
6. Media mọi loại được băm SHA-256, dùng lại blob đã tồn tại. Manifest mang ánh xạ
   cache key → blob giữa các máy. Chỉ xoá local sau xác nhận ID/kích thước Drive.
   Xem/tải dùng đường file view/download sẵn có, tự tải lại khi local thiếu.
   Bộ đệm mặc định 256 MiB, cài trong UI; dọn tệp đã đồng bộ cũ nhất, giữ tệp chưa
   lên Drive. Tệp lớn hơn trần báo lỗi; tăng trần để mở. Dọn local vẫn tải lại được.
7. **Danh sách Drive → Khôi phục tin nhắn** gộp đoạn v2 được chọn.
   Bản sao lưu cũ trước v2 vẫn có thao tác tay thay DB, cần xác nhận rõ trong UI.
   Kho cũ đã mã hoá được xác minh mật khẩu bằng bản cũ trước khi tạo dấu kiểm.
   Lịch sử chỉ nằm trong bản cũ cần phục hồi thủ công trước khi đẩy thành đoạn v2.

HA giữ `ralo.sao_luu_ngay`, `ralo.dong_bo_drive`, `ralo.khoi_phuc_drive`;
thêm `ralo.dong_bo_drive_ngay` để đẩy + kéo. Service nhận `entry_id`/`account`.
Mẫu sensor lần cuối và tiến trình kéo: `ha-patch/drive-sensor.yaml`.

Lỗi mạng thử lại giãn cách, không tiến con trỏ upload trước xác nhận.
Giới hạn: Drive không cung cấp unique constraint theo tên/băm. Hai máy tải cùng
blob đúng lúc hoặc tạo thư mục UID lần đầu đúng lúc vẫn có thể sinh bản trùng;
không tự xoá blob/thư mục khác để tránh mất dữ liệu. Blob lịch sử chưa thu gom.
Chưa kiểm chứng Google thật hay runtime Docker/add-on/macOS trong lượt này.
