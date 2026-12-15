# Khả năng phiên Điện thoại

Khảo sát tĩnh ngày 12/12/2026. Phiên Điện thoại đá phiên PC cùng tài khoản theo phép đo chủ máy; chỉ dùng với tài khoản chủ động chọn Điện thoại. Không đăng nhập thử, trích khoá, can thiệp TLS hoặc sao chép dữ liệu ứng dụng.

APK `oc-logs/apk-26-11-02/strings.txt`, tài liệu `tham-khao/MAU-ZALO-NHAT-KY.md` và kho HA tham chiếu được chỉ định không hiện diện trong môi trường này. Không thể xác nhận tính độc quyền mobile chỉ từ tên tính năng hoặc host. Bảng ghi mức bằng chứng của mã đang có, không khẳng định đã gọi thành công máy chủ thật.

| Tính năng | Lệnh/endpoint có bằng chứng | Ralo hiện có | Khả thi và căn cứ |
|---|---|---|---|
| Nhật ký / Tường | 1230/6 feed, 1232/0 detail, 1233/4 text, 1796/1 photo | Có REST và HA | Contract nhị phân và test: `src/mobile/timeline.rs:10`, `src/rest.rs:204`, `ha-patch/custom_components/ralo/timeline_services.py:80` |
| Bình luận / thả cảm xúc Tường | 191/4, 188/5, 614/0, 189/5 | Có REST | `src/mobile/timeline.rs:14`, `src/rest.rs:209`; không suy sang chat |
| Xoá bài Tường | 296/0 | Có REST | `src/mobile/timeline.rs:26`, `src/rest.rs:208` |
| Kiểu nền/chữ bài Tường (typofeed) | typofeed_id và TypofeedInfo trong post | Có preset quan sát từ feed và HA timeline_post | `src/mobile/timeline.rs:372`, `src/mobile/timeline.rs:430`, `ha-patch/custom_components/ralo/timeline_services.py:107`; chỉ dùng ID đã quan sát |
| zStyle tin nhắn: chữ/khung/hiệu ứng | Chưa có bằng chứng contract mobile chat | Chưa có backend mobile chat | `src/rest/account_mode.rs:8` chỉ chọn mobile cho timeline; không dùng typofeed của Tường để giả lập zStyle chat |
| Story / Khoảnh khắc | Chưa có bằng chứng | Chưa có adapter mobile | Chưa đủ căn cứ triển khai |
| Album | Parser field album, chưa có lệnh tạo album | Hiển thị dữ liệu feed, chưa đăng album | `src/mobile/timeline.rs:146`, `src/mobile/timeline.rs:887`; field JSON chưa đủ contract ghi |
| Bình chọn | Chưa có bằng chứng mobile | Catalog PC có, chưa mobile | `src/rest/account_mode.rs:8`; cần contract riêng |
| Nhắc hẹn | Chưa có bằng chứng mobile | Chưa adapter mobile | Chưa đủ căn cứ triển khai |
| Ghi chú / ghim | Chưa có bằng chứng mobile | Chưa adapter mobile | Chưa đủ căn cứ triển khai |
| Cloud của tôi | Chưa có bằng chứng mobile | Chưa adapter mobile | Không đồng nhất với Google Drive của Ralo |
| Tin nhanh | Host quickmessage.chat.zalo.me trong allowlist | Chưa contract mobile | `src/mobile/constants.rs:82`; hostname không chứng minh payload/lệnh |
| Danh bạ đồng bộ | Chưa có bằng chứng contract mobile | PC có danh bạ, chưa adapter mobile | Không suy từ login sang quyền đọc danh bạ |

Phần chắc chắn đã có service HA `ralo.timeline_post`, `ralo.timeline_post_options`; giữ nguyên triển khai, kiểm thử hồi quy. Không port Swift/JS/Python sang Rust trong đợt này; backend Drive là mã Rust mới. Không tuyên bố gate chuyển mã đã đạt.
