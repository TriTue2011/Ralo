# Bổ sung đo THẬT 15/12 02:30 (Claude) — bắt buộc đọc ở vòng sửa kế

Trên 8095 (0.2.52-th1215d, đã gộp sua2), tin `group.add.admin` ở nhóm «AI học hỏi» VẪN hiện «Đã bổ nhiệm phó nhóm», `system_event.actor_id = 900008914`.

`GET /api/mobile/id-map` cho thấy: `{"kind":"group","mobile_id":"900008914","pc_id":"7400000000000005911","source":"message_ids"}`
⇒ **900008914 là mã ĐT của CHÍNH NHÓM**, không phải người. Ở luồng ĐT, tin `group.*` có `uidFrom` = mã nhóm.

Hệ quả cần sửa:
1. `uidFrom` trùng mã nhóm (idTo/mã nhóm ĐT hoặc quy đổi ra mã PC nhóm) ⇒ KHÔNG coi là người làm; tìm người làm ở chỗ APK đọc (APK tệp:dòng).
2. Tin cũ đã lưu với `actor_id` = mã nhóm phải được heal lại (hiện `needs_system_heal` coi tin đã có actor_id là xong).
3. Thẻ `chat.ecard` «Là phó nhóm, bạn có quyền…» cùng `ts` ⇒ người được bổ nhiệm là mình (chỉ suy nếu APK cũng suy).
4. Test bằng đúng dữ liệu này (ẩn danh hoá số).
