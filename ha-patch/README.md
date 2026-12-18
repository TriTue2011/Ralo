# Bản vá service Tường nhà & Tự xoá tin nhắn

Chép các tệp trong `custom_components/ralo/` (`api.py`, `services.py`, `services.yaml`, `timeline_services.py`, `auto_delete_services.py`, `translations/en.json`, `translations/vi.json`) đè vào cùng đường dẫn của kho `zalo_call`; giữ các tệp khác (như `compat.py`, `const.py`, `catalog.json`). Đây là các tệp thay đổi đầy đủ, lấy nền từ bản tham chiếu HA trong worktree, kèm hai module mới `timeline_services.py` và `auto_delete_services.py`. Bản vá chưa được cài vào HA thật; không tự khởi động lại dịch vụ.

Yêu cầu HA hiện đại có `ServiceValidationError`, `SupportsResponse` và Python >=3.11. Máy chủ Ralo phải có các API tương ứng:
- Tường nhà: `/api/timeline/post` (multipart) và `/api/timeline/post_options`
- Tự xoá: `/api/auto-delete/options`, `/api/auto-delete`, `/api/auto-delete/{hen,quy_tac,huy}`, và `/api/svc/update_auto_delete_chat`

## 1. Tường nhà (Timeline)

```yaml
action: ralo.timeline_post_options
data:
  account: "123456789"
response_variable: timeline_options
```

`timeline_options` trả catalog khả năng (các loại bài, giới hạn, trường hỗ trợ) và `typo_presets` chứa ID nền quan sát từ feed của chính tài khoản. Catalog `typo_presets` có thể rỗng: đọc feed Tường nhà trước, không tự tạo ID. Các ô màu UI chọn đồng thời màu chữ và nền đã quan sát; không có danh sách màu phỏng đoán. Không cần sensor mới; automation có thể lưu response vào attribute/sensor của mình.

```yaml
action: ralo.timeline_post
data:
  account: "123456789"
  message: "Chào ngày mới"
  privacy: only_me
  # typo_preset: "ID lấy từ timeline_options.typo_presets"
response_variable: published
```

Kết quả có `published.fid` (alias của `feed_id`). Upstream có thể không trả ID; khi đó fid là null, không tự nhận là đã có ID. `account` nhận UID của tài khoản đã cấu hình hoặc entry ID; `entry_id` giữ cách chọn của service cũ. Không khai thì dùng mục đầu tiên như các service hiện có; khai sai hoặc xung đột báo lỗi.

Các loại media/đính kèm (chỉ chọn tối đa **một** loại trong một lần đăng; các bài có media không kết hợp `typo_preset` hay `checkin`):
- **Một ảnh**: chọn **một** trong `image_path` (được HA cho phép qua `allowlist_external_dirs`), `image_url` (HTTP/HTTPS), `image_entity` (`camera.*`, ảnh chụp), `media_content_id` (`media-source://…`). HA tải tối đa 15 MiB trong 30 giây rồi gửi bytes lên Ralo (`file`), không đưa đường dẫn HA/URL cho Zalo.
- **Album ảnh**: chọn `image_paths` (2–20 đường dẫn thuộc `allowlist_external_dirs`) hoặc `image_urls` (2–20 URL HTTP/HTTPS), tối đa 15 MiB mỗi ảnh; gửi multipart `file_0`..`file_{n-1}` với `type="album"`.
- **Video**: chọn **một** trong `video_path` (`allowlist_external_dirs`), `video_url` (HTTP/HTTPS), `video_media_content_id` (`media-source://…`). HA đọc/tải tối đa 100 MiB trong 60 giây rồi gửi multipart `video` lên Ralo (timeout tải lên 180 giây) với `type="video"`.
- **Sticker**: truyền `sticker_id` (số nguyên dương), gửi JSON `type="sticker"`.
- **Liên kết**: truyền `link_url` (HTTP/HTTPS), gửi JSON `type="link"`.
- **Nhạc nền**: truyền `song_id` (chuỗi không rỗng) và tuỳ chọn `song_enable_lyric` (mặc định `false`) để gửi `song: {"id": ..., "enable_lyric": ...}`; chỉ dùng kèm bài một ảnh hoặc album.
- **Bài chữ**: hỗ trợ `typo_preset`, `tags` (UID số nguyên dương), `location: {latitude, longitude, name}` và `checkin: true` khi có location (`tags` và `location` cũng dùng được kèm các loại bài khác).

Tránh tự retry khi timeout: bài có thể đã được tạo. HTTP 401 của thao tác đăng cũng không tự phát lại multipart. Các thao tác đăng tiếp theo dùng phiên đã đăng nhập của tích hợp.

## 2. Tự xoá tin nhắn (`auto_delete_services.py`)

### 2.1. Trường `tu_xoa_sau` trên các service gửi tin
12 service gửi tin nhắn (`send_message`, `send_link`, `send_file`, `send_image`, `send_image_to_user`, `send_images_to_user`, `send_image_to_group`, `send_images_to_group`, `send_voice`, `send_video`, `send_sticker`, `quote_message`) hỗ trợ thêm trường tuỳ chọn `tu_xoa_sau` (số giây hoặc chuỗi `90s`/`15m`/`2h`/`3d`, không phân biệt hoa thường). Giá trị được quy đổi sang mili-giây (`ttl`) trước khi gửi lên Ralo.

### 2.2. 6 service tự xoá mới
Các service theo hội thoại (`hen_xoa_tin`, `quy_tac_tu_xoa`, `tu_xoa_hoi_thoai`) và `danh_sach_tu_xoa` hỗ trợ chọn `recipient` (`notify.ralo_*`) giống các service gửi tin hiện có, cũng như `thread_id` (nhận cả số nguyên YAML không nháy) và `type` (`user` / `group` / `0` / `1`).

1. **`ralo.hen_xoa_tin`** (`SupportsResponse.OPTIONAL`): hẹn xoá một `message_id` theo `luc` (Unix timestamp giây) **hoặc** `sau` (số giây / `90s`/`15m`/`2h`/`3d`), không chọn cả hai. `che_do` mặc định `auto` (`auto` | `hai_phia` | `phia_toi` | `thu_hoi`).
2. **`ralo.quy_tac_tu_xoa`** (`SupportsResponse.OPTIONAL`): đặt quy tắc tự xoá định kỳ cho hội thoại với `giu_toi_da` (số giây / `7d`; đặt `0` để tắt) và `che_do` tuỳ chọn (mặc định `phia_toi`, hỗ trợ `auto` | `hai_phia` | `phia_toi` | `thu_hoi`).
3. **`ralo.tu_xoa_hoi_thoai`** (`SupportsResponse.OPTIONAL`): bật/tắt tự xoá hội thoại phía Zalo theo `ngay` trong `[0, 1, 7, 14]` (gọi `update_auto_delete_chat`; ngoài ra `update_auto_delete_chat` cũng đã có lựa chọn `14 ngày` / `1209600000`).
4. **`ralo.tu_xoa_lua_chon`** (`SupportsResponse.ONLY`): lấy các tuỳ chọn mẫu từ `/api/auto-delete/options`.
5. **`ralo.danh_sach_tu_xoa`** (`SupportsResponse.ONLY`): lấy danh sách lịch hẹn và quy tắc tự xoá đang lưu từ `/api/auto-delete` (hỗ trợ lọc tuỳ chọn qua `recipient`, `thread_id` và `type`).
6. **`ralo.huy_hen_xoa_tin`** (`SupportsResponse.OPTIONAL`): huỷ lịch hẹn đang chờ theo `id` (số nguyên `>= 1`).

## 3. Một danh bạ thống nhất (`identity_sync.py`, `notify.py`)

Chép thêm `api.py` (có `mobile_id_map()`), `identity_sync.py` và `notify.py` vào `custom_components/ralo/` trong kho HA. Khi cài vào kho HA thật, tăng `version` trong `custom_components/ralo/manifest.json` (tệp `manifest.json` gốc nằm ở kho HA ngoài nên không có trong `ha-patch/`).

- `identity_sync.py` đọc các cặp đã xác nhận từ `GET /api/mobile/id-map` (bỏ qua `unmapped`; ở chế độ PC trả HTTP 501 `chi_che_do_dien_thoai` thì hạ cấp êm sang `{}`).
- `migrate_notify_registry` xoá thực thể trùng lặp phía mobile (`_2`/`_3`), bỏ ẩn thực thể PC nếu thực thể mobile đang hiện, cập nhật in-place `unique_id` khi gộp muộn (late merge), giữ nguyên thực thể chưa map, và chuẩn hoá `entry.options["recipients"]`.
- `notify.py` chạy đối soát trước khi dựng thực thể, chuẩn hoá danh bạ nhận từ `/api/contacts`, gửi kèm `entry_id` trong `async_send_message`, và tự chạy lại ở chu kỳ `refresh`.

## 4. Kiểm chứng
- Tường nhà: `tests/test_ha_timeline_patch.py`
- Tự xoá tin nhắn: `tests/test_ha_auto_delete_patch.py`
- Một danh bạ thống nhất: `tests/test_ha_unified_identity.py`

Các bộ test dùng shim nhỏ cho HA/Python cũ trên máy kiểm tra, không thay thế kiểm tra tích hợp trên HA thật. Rust fixture nằm trong module test của từng tính năng.
