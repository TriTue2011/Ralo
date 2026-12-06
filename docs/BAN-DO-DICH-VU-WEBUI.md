# BẢN ĐỒ DỊCH VỤ ↔ WEBUI & ĐỀ XUẤT MÀN HÌNH RALO

> Tài liệu đối chiếu 328 dịch vụ trong `src/rest/svc_catalog.json` với `static/zalo/app.js` (nền `9c78b36`, chỉ thiết kế — chưa sửa mã).

## 1. Bảng tổng hợp theo nhóm (328 dịch vụ)

| Nhóm | Tổng | Khớp `app.js` | Màn riêng | Form chung | Ẩn 404 / Chặn | Chưa khớp | (a) Ngầm / REST | (b) Cần lên UI | (c) Quản trị xác nhận |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `auth` | 13 | 5 | 0 | 2 | 3 (chặn) | 8 | 6 | 2 | 0 |
| `board` | 21 | 10 | 9 | 1 | 0 | 11 | 2 | 9 | 0 |
| `business` | 30 | 18 | 15 | 3 | 0 | 12 | 0 | 6 | 6 |
| `call` | 30 | 0 | 0 | 0 | 0 | 30 | 30 | 0 | 0 |
| `chat` | 26 | 9 | 3 | 6 | 0 | 17 | 10 | 5 | 2 |
| `friend` | 21 | 5 | 0 | 2 | 3 (404) | 16 | 6 | 7 | 3 |
| `group` | 26 | 8 | 4 | 4 | 0 | 18 | 3 | 10 | 5 |
| `ho_so` | 25 | 20 | 17 | 3 | 0 | 5 | 1 | 3 | 1 |
| `hoi_thoai` | 15 | 10 | 9 | 1 | 0 | 5 | 0 | 5 | 0 |
| `media` | 7 | 3 | 1 | 0 | 2 (404) | 4 | 1 | 1 | 2 |
| `nhac` | 10 | 6 | 4 | 2 | 0 | 4 | 0 | 4 | 0 |
| `nhan` | 3 | 2 | 2 | 0 | 0 | 1 | 0 | 1 | 0 |
| `nhom` | 26 | 25 | 21 | 4 | 0 | 1 | 0 | 1 | 0 |
| `profile` | 16 | 7 | 5 | 2 | 0 | 9 | 2 | 7 | 0 |
| `sticker` | 24 | 2 | 1 | 0 | 1 (404) | 22 | 6 | 16 | 0 |
| `sync` | 10 | 0 | 0 | 0 | 0 | 10 | 10 | 0 | 0 |
| `tin_nhan` | 9 | 8 | 4 | 4 | 0 | 1 | 0 | 1 | 0 |
| `zcloud` | 16 | 5 | 5 | 0 | 0 | 11 | 6 | 4 | 1 |
| **Tổng** | **328** | **143** | **100** | **34** | **9** | **185** | **83** | **82** | **20** |

- **Tách 143 tên khớp trong `static/zalo/app.js` trước khi kết luận độ phủ:**
  - **100** dịch vụ có màn hình/thao tác riêng (xuất hiện ngoài vùng form dịch vụ `static/zalo/app.js:10537-11487`).
  - **34** dịch vụ chỉ có form chung (**22** qua lối tắt khung chat `CHAT_*_ACTIONS`/`CHAT_SLASH_SERVICES` ở `11276-11487`, **12** chỉ nằm ở bảng/cấu hình form chung `10537-11275`).
  - **6** dịch vụ chỉ nằm trong danh sách ẩn 404 `SVC_KNOWN_DEAD_404` (`app.js:10631-10634`).
  - **3** dịch vụ bị chặn bảo mật trong `SVC_SECURITY_BLOCKED` (`app.js:10639`: `get_cookie`, `export_session`, `get_context`) — không được UI gọi.
  - **Độ phủ thực:** **100/328** màn riêng + **34/328** chỉ form chung = **134/328** thực dùng; **9/328** ẩn 404 hoặc bị chặn; **185/328** chưa khớp `app.js`.
- Toàn bộ 185 dịch vụ chưa khớp trong `static/zalo/app.js` đều đã có nhánh xử lý ở `POST /api/svc/{action}` (`zca`: 109, `native`: 45, `wire`: 19, `multistep`: 10, `upload`: 2; `manual`: 0).
- Trong các tệp `static/` khác chỉ có 1 tên xuất hiện: `search_sticker` trong `static/app.js:1287` (giao diện `/classic`).

## 2. Script đo lặp lại (chạy từ thư mục gốc repo)

Khớp tên dịch vụ đặt trong chuỗi nháy hoặc sau `/api/svc/` (tránh khớp nhầm tiền tố như `create_note` trong `create_note_group` hoặc tham số cục bộ `undo` ở `app.js:12234`), đồng thời tách 4 nhóm con của 143 tên khớp:

```bash
python3 -c '
import json, re
from collections import defaultdict

cat = json.load(open("src/rest/svc_catalog.json"))
lines = open("static/zalo/app.js").read().splitlines()
pat = re.compile(r"(?:[\"\x27]|/api/svc/)(" + "|".join(re.escape(n) for n in cat) + r")[\"\x27]")
occ = defaultdict(list)
for i, ln in enumerate(lines, 1):
    for m in pat.findall(ln):
        occ[m].append(i)
called = set(occ)
print(f"Total={len(cat)} Matched={len(called)} Unmatched={len(cat)-len(called)}")
sub = defaultdict(int)
g = defaultdict(lambda: [0, 0])
for n, m in cat.items():
    g[m["group"]][0 if n in called else 1] += 1
    if n in called:
        lns = occ[n]
        k = "dedicated" if any(not (10537 <= i <= 11487) for i in lns) else (
            "blocked" if all(i == 10639 for i in lns) else (
            "dead404" if all(10631 <= i <= 10634 for i in lns) else "form_only"))
        sub[k] += 1
print("Breakdown:", dict(sub))
for k in sorted(g):
    print(f"{k:10s}: {g[k][0]}/{g[k][1]}")
'
```

## 3. Phân loại toàn bộ 185 dịch vụ chưa gọi trực tiếp

### (a) Chạy ngầm / nội bộ / đã có REST hoặc nút tương đương — 83 dịch vụ (không tạo nút)

1. **`call` (30 — toàn nhóm):** WebUI dùng `/api/call/*` (`src/rest.rs:125-143`, `call_api.rs`, `call_video.rs`, `m7_ops.rs` → `src/calls/service.rs`). Trong `src/rest/svc_native.rs:72-118`, cần phân biệt rõ:
   - **Đã có đường gọi `/api/call/*` hoặc vòng đời nội bộ 1-1 (`svc_native.rs:72-88`, 13 dịch vụ):** `answer_ack_voice_call`, `answer_voice_call`, `cancel_voice_call`, `create_controller`, `create_rtc_session`, `end_voice_call`, `log_end_voice_call`, `request_audio_to_video_call`, `request_voice_call`, `ring_ring_voice_call`, `send_request_voice_call`, `send_voice_call`, `update_call_media_state`.
   - **Chỉ có handler ở `POST /api/svc/*` (`svc_native.rs:102-118`), chưa có route `/api/call/*` tương ứng ở `src/rest.rs:125-143` — đề xuất giữ nội bộ / để nhánh giao diện cuộc gọi nối sau (17 dịch vụ):**
     - Tạm giữ & chia sẻ màn hình 1-1 (3): `hold_voice_call`, `unhold_voice_call`, `request_share_screen_call`.
     - Signaling cuộc gọi nhóm (14): `add_user_group_call`, `answer_group_call`, `broadcast_group_call_state`, `cancel_group_call`, `end_group_call`, `finish_group_call`, `get_group_call_state`, `join_group_call`, `notify_group_call`, `ping_group_call`, `request_group_call`, `ring_ring_group_call`, `send_request_group_call`, `share_screen_group_call`.
2. **`sync` (10 — toàn nhóm):** WebUI dùng `/api/history-sync/*` (`src/rest/receive.rs:568-636`) và `/api/sync/retry` (`src/rest/m7_ops.rs:32-61` → `src/zalo/phone_sync.rs`):
   - Gọi vào `receive.phone_sync` / nhánh tải bản sao lưu (`svc_native.rs:67-71`, `svc_upload.rs:187-244`): `cancel_pull_mobile`, `download_transfer_sync`, `get_sync_data`, `pull_mobile`, `request_sync_from_phone`, `upload_backup_chunk`.
   - Giao thức đồng bộ cấp thấp (`zca`): `delete_mobile_msg_snapshot`, `get_backup_msg_info`, `get_cross_db_info`, `submit_sync_media_actions`.
3. **Ngầm hệ thống / phiên / ID / biên nhận / làm giàu dữ liệu (28):**
   - `auth` (6): `decrypt_gids`, `get_noised_ids` (`svc_multistep.rs:48`), `get_own_id` (`svc_native.rs:58`, đã có qua `/api/status`), `lost_focus`, `update_active_status` (`svc_native.rs:91`), `update_lang` (Ralo cố định tiếng Việt).
   - `chat` (8): `get_conv_offline_messages`, `get_last_seen`, `get_last_seen_reaction`, `get_recent_search_list`, `update_recent_search`, `mark_sub_tab_seen`, `send_delivered_event` (`svc_native.rs:64`), `send_seen_event` (`svc_native.rs:63` — WebUI gọi `/api/thread/{id}/seen` + `mark_seen`).
   - `friend` (4): `clear_unread_friend_requests`, `get_last_read_contact_tab`, `read_contact_tab`, `get_extra_friend_info`.
   - `profile` (2): `fetch_account_info` (đã có `get_my_profile`), `get_avatar_url_profile`.
   - `zcloud` (6 — bắt tay/khoá giải mã/hàng đợi nội bộ `svc_native.rs:96-101`, `svc_multistep.rs:49-62`): `ack_cloud_onboarding`, `get_cloud_upload_url`, `get_cloud_viewer_key`, `get_family_viewer_key`, `submit_cloud_media_ext_info`, `submit_cloud_verify_action`.
   - `group` (2 — đồng bộ Cloud đa nhóm nội bộ): `get_group_cloud_message_path`, `get_multi_group_cloud_messages`.
4. **Trùng / V2 của dịch vụ hoặc REST đã có trong WebUI (15):**
   - `board` (2): `create_note` (UI dùng `create_note_group`), `edit_note` (UI dùng `edit_note_group`).
   - `chat` (2): `undo` (`svc_native.rs:62`, UI dùng `undo_message`), `update_pin_conversations` (`svc_native.rs:65`, UI dùng `set_pinned_conversation(s)`).
   - `friend` (2): `get_alias_list_v2` (UI dùng `get_alias_list`), `get_friend_recommendations` (UI dùng `get_friend_recommends`).
   - `group` (1): `get_group_info_v2` (`svc_native.rs:66`, UI dùng `get_group_info`).
   - `ho_so` (1): `find_user` (UI dùng `get_user_by_phone`).
   - `media` (1): `upload_attachment` (`svc_upload.rs:150`, UI dùng `/api/thread/{id}/sendfile`).
   - `sticker` (6 — UI đã gọi `/api/stickers/{search,recommended,category/{id},detail/{id}}` ở `src/rest/sticker.rs`): `get_recommended_stickers`, `get_sticker_categories_v2`, `get_sticker_category_detail`, `get_stickers`, `get_stickers_detail`, `search_sticker`.

### (b) Người dùng cần thấy — 82 dịch vụ phân vào 8 màn hình

| Màn hình | SL | Dịch vụ cần gắn |
|---|---:|---|
| **1. Thanh menu chức năng mới** | 17 | `get_list_device`, `scan_u_r_l`, `get_suggested_conversations`, `get_multi_users_by_phones`, `add_unread_mark`, `remove_unread_mark`, `get_unread_mark`, `get_archived_chat_list`, `update_archived_chat_list`, `get_reminder`, `get_reminder_responses`, `edit_reminder`, `remove_reminder`, `get_todo_detail`, `update_todo`, `update_todo_status`, `update_label` |
| **2. Trang hồ sơ** | 15 | `accept_friend_request`, `reject_friend_request`, `undo_friend_request`, `find_user_by_username`, `get_friend_request_status`, `get_multi_user_q_r_codes`, `get_phonebook_v2`, `update_close_friend`, `get_emoji_status_config`, `get_enterprise_profiles`, `get_profile_extra`, `get_profile_rank`, `get_profile_verification_status`, `update_profile_bio`, `update_profile_mode` |
| **3. Trang nhóm** | 13 | `get_group_list_v3`, `get_group_link_info`, `join_group` *(luôn qua xem trước + `confirm`)*, `join_group_invite_box`, `invite_members_v2`, `invite_user_to_groups`, `get_e2ee_group_list`, `check_quota_community_member`, `get_quota_community`, `add_poll_options`, `share_poll`, `multi_unpin_board_topics`, `reorder_pin_topics` |
| **4. Khung chat** | 10 | `get_group_chat_history`, `get_direct_message_status`, `get_group_message_status`, `get_group_cloud_message_jump`, `get_translate_setting`, `renew_message_link`, `reorder_friend_board`, `unpin_friend_messages`, `get_media_store_preview`, `get_auto_delete_chat` |
| **5. Kho sticker / GIF** | 16 | `get_default_guggy_gifs`, `get_gif_categories`, `get_gif_dictionaries`, `get_gifs_by_category`, `get_gifs_by_dictionary`, `get_trending_gifs`, `search_gifs`, `search_guggy_gifs`, `get_tenor_sticker_mapping`, `get_personalized_sticker_list`, `update_personalized_sticker_list`, `get_sticker_hello`, `get_sticker_suggest_keywords`, `get_sticker_suggestion`, `get_message_effects`, `get_message_effect_by_id` |
| **6. Cloud** | 4 | `get_usage_z_cloud`, `get_family_profile`, `get_family_usage`, `migrate_cloud_recent` |
| **7. Business** | 6 | `get_o_a_profile`, `register_catalog`, `create_product_catalog`, `update_product_catalog`, `get_product_detail`, `reorder_conversation_labels` |
| **8. Bảng tin** | 1 | `get_friends_emoji_status` |

- *Lưu ý bổ sung cho `get_group_chat_history` (Khung chat):* Dịch vụ này lấy lịch sử nhóm **trực tiếp từ máy chủ Zalo** qua `/api/group/history`, khác với `GET /api/thread/{id}/history` vốn chỉ đọc tin nhóm **đã lưu cục bộ** trong SQLite (`src/rest/receive.rs:266`, không sync cloud cho nhóm). Khi máy thiếu tin cũ trước lúc Ralo chạy, hai đường cho kết quả khác nhau; cần thêm nút «Tải lịch sử nhóm cũ từ Zalo» trong khung chat nhóm.

### (c) Nguy hiểm / hiếm dùng — 20 dịch vụ (chỉ trong mục Quản trị có xác nhận)

Mở qua mục «Quản trị nâng cao» trong menu Chức năng hoặc hộp thoại `uiConfirm` ghi rõ tác động + tên đối tượng trước khi gọi (backend từ chối `400 can confirm: true` nếu thiếu `confirm`, `src/rest/svc_zca.rs:582`, `svc_wire.rs:68`, `svc_multistep.rs:529`):
- **Ngân hàng & Sản phẩm (`business`, 6):** `get_list_bank`, `create_bank_account`, `update_bank_account`, `delete_bank_account`, `delete_product_catalog`, `delete_single_product`.
- **Nhóm & Thành viên (`group`, 5):** `delete_group_invite_box`, `get_group_blocked_member`, `remove_group_topic`, `remove_user_from_groups`, `upgrade_group_to_community`.
- **Bạn bè & Đề xuất (`friend` 3 + `ho_so` 1):** `get_block_friends`, `remove_friend_recommendation`, `remove_friend_recommendation_v2`, `remove_friend`.
- **Xoá lưu trữ & Hàng đợi (`media` 2 + `zcloud` 1):** `remove_conversation_media`, `remove_personal_media`, `reset_cloud_queue`.
- **Chính sách chia sẻ (`chat`, 2):** `get_block_sharing_conversations` *(catalog đặt `danger: true`, cần `confirm`)*, `update_block_sharing_conversation`.

## 4. Đề xuất bố cục Menu «CHỨC NĂNG» của Ralo

Học ý tưởng lớp tiện ích quanh lõi từ mẫu menu ứng dụng chat (Top 10 + Menu) nhưng **loại bỏ** các mục giả/kém (Dashboard ngẫu nhiên, Lưu trữ rình DOM, CRM nhập tay, Plugins cứng, Giao diện/Giới thiệu trùng với `Cài đặt`, Tự động hoá không sandbox). Bổ sung nút `[⚡ Chức năng]` trên `#rail` (hoặc ngăn kéo cạnh `#me-btn`) gồm **8 mục theo thứ tự ưu tiên**:

| STT | Biểu tượng | Mục menu | Nội dung gộp & dịch vụ / điểm nối |
|---:|:---:|---|---|
| 1 | 🔔 | **Trung tâm thông báo** | Hộp lịch sử thông báo (Hôm nay / Trước đó), đánh dấu đã đọc, «đi tới nguồn»; nối nhánh **tắt tiếng & giờ yên tĩnh**. |
| 2 | ⏰ | **Nhắc hẹn & Việc cần làm** | Gộp Nhắc hẹn (`create_reminder`, `get_list_reminder`, `edit_reminder`, `remove_reminder`, `get_reminder`, `get_reminder_responses`) + To-Do (`get_todo_list`, `get_todo_detail`, `update_todo`, `update_todo_status`). |
| 3 | 🏷️ | **Đánh dấu & Lưu trữ chat** | Gộp đánh dấu chưa đọc (`add/remove/get_unread_mark`), hộp Lưu trữ (`get/update_archived_chat_list`), gắn nhãn nhanh (`update_label`), gợi ý hội thoại (`get_suggested_conversations`). |
| 4 | 💾 | **Xuất chat & Sao lưu SQLite** | Xuất hội thoại TXT/HTML/JSON từ SQLite + kích hoạt `VACUUM INTO` xoay 7 bản (không copy file đang ghi). |
| 5 | 🔍 | **Tra cứu & An toàn liên kết** | Tra nhiều SĐT (`get_multi_users_by_phones`), quét link an toàn (`scan_u_r_l`), xem thiết bị đang đăng nhập (`get_list_device`). |
| 6 | ☁️ | **Cloud & Lưu nhanh 1 chạm** | Mở nhanh `#pane-cloud` (ZCloud V2 + Gia đình), cải tiến `saveMsgToCloud` thành 1 chạm. |
| 7 | 💼 | **Business & Tự động hoá** | Lối tắt P2 Business (Catalog / Auto-reply) + **điểm nối** tới tab `automation` / «Trợ lý AI» (`docs/THIET-KE-AI-TU-DONG.md`). |
| 8 | 🛡️ | **Quản trị nâng cao (xác nhận)** | Khoanh vùng 20 dịch vụ loại (c) + lối tắt đổi PIN trên UI & bảng phím tắt (`?` / điểm nối `Ctrl/Cmd+K`). |

## 5. Lộ trình 3 đợt triển khai, API & Test từng màn hình

### Đợt 1 — Lợi ích cao, ít rủi ro (Menu Chức năng lõi + Hồ sơ + Khung chat đọc/nhãn)
- **Thanh menu chức năng (mục 1–5):**
  - *Dịch vụ:* `get_unread_mark`, `add_unread_mark`, `remove_unread_mark`, `get_archived_chat_list`, `update_archived_chat_list`, `update_label`, `edit_reminder`, `remove_reminder`, `get_reminder`, `get_reminder_responses`, `get_todo_detail`, `update_todo`, `update_todo_status`, `scan_u_r_l`, `get_list_device`, `get_multi_users_by_phones`, `get_suggested_conversations`.
  - *API:* Zalo dùng sẵn `POST /api/svc/{action}`. Cần thêm các REST cục bộ (đều đưa vào `scoped` của `account_registry.rs` và tuân thủ `docs/QUY-TAC-TAI-NGUYEN.md`):
    - **Trung tâm thông báo (mục #1):** lưu bảng `notifications` trong `<account_dir>/messages.db` riêng từng tài khoản (giữ tối đa 500 bản ghi/tài khoản, ghi nhận sự kiện từ `Ingress`/`CallService` kèm `thread_id`, `thread_type`, `msg_id`, `read_at`); API mới `GET /api/notifications?limit=50&before=&unread_only=0|1` và `POST /api/notifications/read` (`{ id }` hoặc `{ all: true }`).
    - **Xuất/Sao lưu (mục #4):** `GET /api/history/export?thread_id=&fmt=txt|html|json` và `POST /api/backup/sqlite` (dùng `VACUUM INTO` + `spawn_blocking`).
- **Trang hồ sơ (`#pane-contacts` + modal hồ sơ):**
  - *Dịch vụ:* `accept_friend_request`, `reject_friend_request`, `undo_friend_request` (hiển thị ngay ở danh sách lời mời), `find_user_by_username`, `get_friend_request_status`, `update_close_friend`, `update_profile_bio`, `get_profile_extra`, `get_profile_rank`, `get_profile_verification_status`, `get_multi_user_q_r_codes`.
  - *API:* Đã có đủ qua `/api/svc/{action}` + `/api/contacts/profiles`.
- **Khung chat (`#pane-chat` + `#info`):**
  - *Dịch vụ:* `get_group_chat_history` (nút tải tin nhóm cũ từ Zalo khi DB cục bộ thiếu), `get_direct_message_status`, `get_group_message_status`, `get_media_store_preview`, `get_translate_setting`, `renew_message_link`, `get_auto_delete_chat`, `reorder_friend_board`, `unpin_friend_messages`, `get_group_cloud_message_jump`.
  - *API:* Đã có đủ qua `/api/svc/{action}` + `/api/thread/{id}/*`.

### Đợt 2 — Mở rộng trải nghiệm (Sticker/GIF + Nhóm nâng cao + Bảng tin + Cloud)
- **Kho sticker / GIF (trong composer):**
  - *Dịch vụ:* 16 dịch vụ GIF Giphy/Guggy/Tenor, gợi ý theo từ khoá (`get_sticker_suggestion`, `get_sticker_suggest_keywords`, `get_sticker_hello`), cá nhân hoá (`get/update_personalized_sticker_list`), hiệu ứng tin nhắn (`get_message_effects`, `get_message_effect_by_id`).
  - *API:* Có sẵn `/api/svc/{action}`. Chính sách CSP hiện tại (`src/rest/webui.rs:189`) đã mở `img-src 'self' https: data: blob:` nên GIF HTTPS tải trực tiếp được ngay; chỉ cần thêm `/api/stickers/gif-proxy` nếu chọn che IP máy khách hoặc cache cục bộ.
- **Trang nhóm (`#pane-contacts` → Nhóm & P2):**
  - *Dịch vụ:* `get_group_list_v3`, `get_group_link_info` + `join_group` (bắt buộc qua xem trước rồi gửi `confirm: true`), `join_group_invite_box`, `invite_members_v2`, `invite_user_to_groups`, `add_poll_options`, `share_poll`, `multi_unpin_board_topics`, `reorder_pin_topics`, `get_e2ee_group_list`, `get_quota_community`, `check_quota_community_member`.
  - *API:* Đã có đủ qua `/api/svc/{action}` + `/api/group/{id}/*`.
- **Cloud (`#pane-cloud`) & Bảng tin (`#pane-feed`):**
  - *Dịch vụ:* `get_usage_z_cloud`, `get_family_profile`, `get_family_usage`, `migrate_cloud_recent` (Cloud); `get_friends_emoji_status` + `get_emoji_status_config` (Bảng tin/Hồ sơ).
  - *API:* Đã có đủ `/api/svc/{action}`.

### Đợt 3 — Business đầy đủ & Vùng Quản trị có xác nhận
- **Business (P2 Business & hồ sơ OA) + Hồ sơ doanh nghiệp/danh bạ:**
  - *Dịch vụ:* `get_o_a_profile`, `register_catalog`, `create_product_catalog`, `update_product_catalog`, `get_product_detail`, `reorder_conversation_labels` (màn Business); bổ sung vào Trang hồ sơ: `get_enterprise_profiles`, `get_phonebook_v2`, `update_profile_mode`.
  - *API:* Đã có đủ `/api/svc/{action}`.
- **Quản trị nâng cao (20 dịch vụ loại c):**
  - *API:* Đã có `/api/svc/{action}`. Chuẩn hoá UI `uiConfirm` 2 bước (bắt buộc truyền `confirm: true`) cho nhóm ngân hàng/xoá dữ liệu/chính sách chia sẻ, và thêm API đổi PIN UI nếu tách khỏi `/api/app/password`.

### Test bắt buộc cho cả 3 đợt (Quyền, Hành vi & IDOR theo `?account=`)
- **Lỗ hổng test hiện tại:** Dù `/api/svc/` đã nằm trong `scoped` của `account_registry::context` (`src/rest/account_registry.rs:54`), `src/rest/svc_*.rs` **chưa có test đa tài khoản / IDOR nào** cho `/api/svc/{action}`.
- **Bộ test chung + ca theo từng màn (`src/rest/` + `tests/contract/`):**
  1. **Xác thực & PIN:** không cookie app → `401 chua_dang_nhap_app`; khoá PIN → `423`; tài khoản đã `/api/zalo/logout` (`?account=two`) → `401 chua_dang_nhap`.
  2. **Bộ chọn `?account=`:** sai/traversal (`""`, `".."`, `"/"`, `"%2F"`, `"unknown"`, `>64` ký tự) → `404 khong_ro_tai_khoan`; lệch `?account=one` và `body.account="two"` → `400 account_khong_khop`; `body.account` không phải chuỗi → `400 account_phai_la_chuoi`.
  3. **Trung tâm thông báo (`/api/notifications*`):** `?account=one` chỉ đọc và đánh dấu đã đọc thông báo trong `messages.db` của `one`, không đọc/sửa được thông báo của `two`; tôn trọng khoá PIN `423` và giới hạn xoay vòng 500 bản ghi.
  4. **Xuất chat & Sao lưu SQLite (`/api/history/export`, `/api/backup/sqlite`):** `one` chỉ xuất `thread_id` và tạo/tải backup trong `<account_dir>` của `one`, không truy cập được `two`; chặn path traversal.
  5. **Hồ sơ & Khung chat (`get_group_chat_history`, lời mời, tiểu sử):** thao tác dưới `?account=one` không rò/ghi sang `two`; kiểm tra nút tải lịch sử nhóm từ Zalo bổ sung tin cũ khi DB cục bộ thiếu mà không làm lệch tài khoản.
  6. **Trang nhóm (quyền thành viên):** kiểm tra vai trò thành viên (`multi_unpin_board_topics`, `reorder_pin_topics`, `invite_members_v2`, `add_poll_options`): tài khoản `one` là thành viên thường không mượn được phiên trưởng/phó `two`; `join_group` thiếu bước xem trước/`confirm: true` bị chặn.
  7. **Cloud & Gia đình (`get_usage_z_cloud`, `get_family_profile`, `get_family_usage`, `migrate_cloud_recent`):** cách ly dữ liệu cá nhân và **dữ liệu gia đình** giữa `one` và `two` (không dùng chung `ZCLOUD_VIEWER_CACHE`/`ZFAMILY_VIEWER_CACHE`, không lộ thành viên/dung lượng gia đình hay khoá nhạy cảm `CLOUD_SENSITIVE_KEY`).
  8. **Sticker/GIF, Business & Quản trị (20 dịch vụ loại c):** cách ly danh sách sticker cá nhân, catalog OA, nhãn giữa `one` và `two`; mọi dịch vụ `danger: true` (kể cả `get_block_sharing_conversations`) thiếu `confirm: true` phải trả `400 can confirm: true`, có `confirm: true` chỉ tác động đúng `?account=`.

## 6. Điểm nối với tính năng đang làm ở nhánh khác (không lặp lại)

- **Ô tin trong suốt + màu riêng:** Nối qua cấu hình giao diện `look.js` / `/api/settings/appearance?account=...` — các panel/menu mới dùng chung biến CSS (`--card`, `--accent`, nền mờ), không tự định nghĩa bảng màu riêng.
- **Tắt tiếng / giờ yên tĩnh, `Ctrl/Cmd+K`, bắt lỗi toàn cục:** Mục #1 (Trung tâm thông báo) đọc cờ tắt tiếng/giờ yên tĩnh trước khi rung/hiện badge; mục #8 + thanh tìm đầu menu «CHỨC NĂNG» mở bảng lệnh `Ctrl/Cmd+K` nếu đã có; mọi handler gọi `/api/svc/*` mới chạy qua vỏ lỗi chung để rơi đúng vào trình bắt lỗi toàn cục.
- **Giao diện cửa sổ cuộc gọi:** Giữ nguyên 13 dịch vụ cuộc gọi 1-1 dưới `/api/call/*` (`call.js`, `call-video.js`) và 17 dịch vụ hold/chia sẻ màn hình/cuộc gọi nhóm trong `svc_native.rs` để nhánh cuộc gọi phát triển, không tạo nút trùng trong menu Chức năng.
- **Trợ lý AI + Tự động hoá (`docs/THIET-KE-AI-TU-DONG.md`, nhánh `ralo-thiet-ke-ai-tu-dong`):** Mục #7 của menu Chức năng chỉ đặt lối tắt tới tab `automation` (`#pane-automation`) và `SET_GROUPS` nhóm «Kết nối» (`ai`); tự động hoá dựa trên hook ở `Ingress::handle_batch_data` (`src/ingress.rs:1969`) và `CallService::changed_with_counters` (`src/calls/service.rs:1128`), đi qua `/api/ai/suggest` & `/api/automation/` (đều `scoped` theo `?account=`), tuyệt đối không tự gọi các `/api/svc/*` nguy hiểm từ rule ngoài whitelist.

## 7. Câu hỏi cho chủ máy (5 câu kèm đề xuất)

1. **Vị trí nút «Chức năng»:** Đặt nút `[⚡ Chức năng]` thành nút riêng trên thanh `#rail` (cùng 7 tab hiện có) hay gộp thành ngăn kéo từ nút `#me-btn` / ô tìm đầu cột chat để khỏi chật rail trên màn nhỏ?
   *Đề xuất:* Đặt trên `#rail` (nhóm trên cùng cạnh tab `services`), trên mobile gộp vào dòng đầu bảng Cài đặt giống `#me-btn`.
2. **Mức độ lộ mặt nhóm «Quản trị nâng cao» (20 dịch vụ loại c):** Hiển thị sẵn trong mục #8 của menu Chức năng (có xác nhận `uiConfirm`) hay ẩn sau một công tắc «Chế độ nâng cao» trong `Cài đặt`?
   *Đề xuất:* Mặc định ẩn trong `Cài đặt` hoặc yêu cầu xác nhận kép + nhập lại tên/ID cho các lệnh xoá nhiều nhóm / ngân hàng.
3. **Kho GIF ngoài (Giphy/Guggy/Tenor):** `src/rest/webui.rs:189` hiện đã mở CSP cho ảnh HTTPS (`img-src 'self' https: data: blob:`); anh muốn để trình duyệt tải GIF trực tiếp cho nhẹ máy chủ hay đi qua proxy Ralo (`/api/stickers/gif-proxy`) để che IP máy khách và cache cục bộ?
   *Đề xuất:* Nếu cần che IP máy khách hoặc cache offline thì bật `/api/stickers/gif-proxy` (kèm whitelist domain GIF để chống SSRF); mặc định có thể tải trực tiếp qua HTTPS.
4. **Xuất hội thoại & Sao lưu SQLite (Đợt 1):** Cho phép tải về ngay qua trình duyệt (`/api/history/export`) và lưu bản xoay 7 ngày vào `<data_dir>/backups/` theo từng tài khoản hay dùng chung 1 thư mục?
   *Đề xuất:* Tách `<account_dir>/backups/` theo từng `?account=` để tránh lộ dữ liệu giữa các tài khoản khi dùng chung máy.
5. **Danh mục dịch vụ cũ (`#pane-services`):** Sau khi đưa 82 dịch vụ vào đúng màn hình, có giữ lại danh sách 328 form thô ở cuối tab `services` (cho kỹ thuật viên thử API) hay chuyển hẳn vào mục «Chẩn đoán / Thử nghiệm»?
   *Đề xuất:* Giữ dưới nút bật «Chế độ kỹ thuật» (mặc định thu gọn) để người dùng thường chỉ thấy các màn hình gọn gàng.
