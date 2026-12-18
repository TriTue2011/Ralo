//! A single capability table decides which session may execute an action.
use std::sync::Arc;
use axum::{Json, extract::{Path, Request, State}, http::{HeaderMap, StatusCode}, response::{IntoResponse, Response}};
use serde_json::json;
use crate::accounts::SessionMode;
use super::{App, authenticated, error};

/// Columns are PC, Web, Mobile. New mobile actions stay disabled until verified.
fn capability_flags(action: &str) -> [bool; 3] {
    match action {
        "call"
        | "request_voice_call"
        | "send_request_voice_call"
        | "send_voice_call"
        | "ring_ring_voice_call"
        | "answer_voice_call"
        | "answer_ack_voice_call"
        | "cancel_voice_call"
        | "end_voice_call"
        | "log_end_voice_call"
        | "hold_voice_call"
        | "unhold_voice_call"
        | "request_audio_to_video_call"
        | "update_call_media_state"
        | "create_controller"
        | "create_rtc_session"
        | "request_group_call"
        | "send_request_group_call"
        | "ring_ring_group_call"
        | "cancel_group_call"
        | "answer_group_call"
        | "end_group_call"
        | "add_user_group_call"
        | "join_group_call"
        | "finish_group_call"
        | "ping_group_call"
        | "get_group_call_state"
        | "broadcast_group_call_state"
        | "send_text_1to1"
        | "receive_text_1to1"
        | "send_text_group"
        | "receive_text_group"
        | "mobile_local_history"
        | "contacts"
        | "contacts_profiles"
        | "conversations"
        | "get_user_info"
        | "get_group_info"
        | "get_my_profile"
        | "get_own_id"
        | "mark_seen"
        | "send_seen_event"
        | "send_typing_event"
        | "undo_message"
        | "undo"
        | "delete_message"
        | "add_reaction"
        | "send_media"
        | "send_photo"
        | "send_file"
        | "send_voice"
        | "send_sticker"
        | "send_link"
        | "send_contact"
        | "sync_retry"
        | "receive_media"
        | "voice2text"
        | "thread" => [true, true, true],
        "timeline" | "mobile" | "send_location" => [false, false, true],
        "get_settings" | "update_settings"
        | "get_block_list" | "block_user" | "unblock_user"
        | "get_alias_list" | "change_friend_alias" | "remove_friend_alias"
        | "get_friend_recommends" | "block_view_feed"
        | "update_profile" | "get_avatar_list" | "reuse_avatar" | "last_online"
        | "find_user" | "get_user_by_phone"
        | "send_friend_request" | "accept_friend_request" | "reject_friend_request"
        | "undo_friend_request" | "get_sent_friend_requests" | "remove_friend" => [true, true, true],
        // ralo-dt-dot4-con-lai: 60 verified mobile /api/svc/* actions
        "get_cloud_viewer_key" | "get_family_viewer_key" | "get_cloud_info" | "get_cloud_download_urls" | "get_family_profile"
        | "reset_cloud_queue" | "verify_cloud_media" | "get_backup_msg_info" | "submit_sync_media_actions"
        | "encrypt_gids" | "decrypt_gids"
        | "get_o_a_profile" | "block_o_a" | "unblock_o_a" | "get_biz_account"
        | "get_catalog_list" | "create_catalog" | "update_catalog" | "delete_catalog"
        | "get_product_catalog_list" | "get_product_detail" | "create_product_catalog"
        | "update_product_catalog" | "delete_product_catalog" | "delete_single_product"
        | "get_auto_reply_list" | "create_auto_reply" | "update_auto_reply" | "delete_auto_reply"
        | "create_bank_account"
        | "fetch_account_info" | "get_mini_profile" | "get_profile_extra"
        | "get_profile_verification_status" | "update_profile_bio" | "update_lang" | "sync_profiles"
        | "delete_avatar" | "get_avatar_url_profile" | "get_full_avatar" | "get_q_r" | "get_multi_user_q_r_codes"
        | "get_alias_list_v2" | "get_block_friends" | "get_close_friends" | "update_close_friend"
        | "get_friend_onlines" | "get_friend_recommendations" | "remove_friend_recommendation"
        | "remove_friend_recommendation_v2" | "get_friend_request_status" | "get_last_read_contact_tab"
        | "read_contact_tab" | "get_multi_users_by_phones" | "get_phonebook_v2" | "verify_friend"
        | "get_list_device" | "send_report" | "update_active_status" | "upload_attachment"
        // ralo-dt-25-muc-con-lai: 13 action dịch vụ ĐT mới (+ "thread" ở trên = 14)
        | "get_cloud_settings" | "get_usage_my_cloud" | "get_usage_z_cloud" | "get_family_usage"
        | "submit_cloud_media_ext_info" | "get_list_bank" | "send_bank_card"
        | "find_user_by_username" | "upload_product_photo" => [true, true, true],
        // "change_account_avatar" (cmd=162/6, rq4.java:358-366) and "change_group_avatar" (cmd=230/1, rq4.java:401-410)
        // stay false (501 chua_ho_tro_dien_thoai): APK uses RequestUploadPacket -> JNI libznetwork.so (framing not in repo),
        // whereas Ralo's upload-config uses iOS uploadFeature (0..4, NOT the Android urr enum) with no avatar apply endpoint.
        // Đợt 4 — Miền A: Nhóm (34 actions)
        "get_group_list_v3" | "get_e2ee_group_list" | "get_group_info_v2"
        | "get_extra_group_info" | "get_group_members_info" | "get_group_link"
        | "get_group_link_info" | "get_group_blocked_members" | "get_group_blocked_member"
        | "get_pending_group_members" | "get_group_invite_box_list" | "get_group_invite_box_info"
        | "get_related_friend_group" | "create_group" | "change_group_name"
        | "change_group_owner" | "update_group_settings" | "add_user_to_group"
        | "invite_members_v2" | "remove_user_from_group" | "remove_user_from_groups"
        | "add_group_deputy" | "remove_group_deputy" | "add_group_blocked_member"
        | "remove_group_blocked_member" | "review_pending_member_request" | "enable_group_link"
        | "disable_group_link" | "join_group" | "join_group_invite_box"
        | "delete_group_invite_box" | "leave_group" | "disperse_group"
        | "invite_user_to_groups"
        // Đợt 4 — Miền B: Hội thoại, Nhãn, Dịch, Trạng thái, ZCloud (42 actions)
        | "get_auto_delete_chat" | "get_hidden_conversations" | "get_mute" | "set_mute"
        | "get_pin_conversations" | "get_unread_mark" | "get_labels"
        | "get_block_sharing_conversations" | "get_recent_search_list" | "get_suggested_conversations"
        | "get_last_seen" | "get_last_seen_reaction" | "preload_conversations" | "get_translate_setting"
        | "get_emoji_status_config" | "get_friends_emoji_status" | "add_unread_mark"
        | "remove_unread_mark" | "delete_chat" | "reset_hidden_convers_pin"
        | "set_hidden_conversations" | "update_hidden_convers_pin" | "set_pinned_conversation"
        | "set_pinned_conversations" | "update_pin_conversations" | "update_auto_delete_chat"
        | "update_block_sharing_conversation" | "update_recent_search" | "update_label"
        | "add_conversation_label" | "delete_conversation_label" | "reorder_conversation_labels"
        | "update_conversation_label_item" | "mark_sub_tab_seen" | "update_translate_setting"
        | "translate_message_auto" | "translate_message" | "translate_message_suggest"
        | "get_archived_chat_list" | "update_archived_chat_list"
        | "clear_unread_friend_requests" | "ack_cloud_onboarding"
        // Đợt 4 — Miền C: Bảng tin, Bình chọn, Ghi chú, Nhắc hẹn (27 actions)
        | "get_poll_detail" | "get_list_board" | "get_list_pin_topics"
        | "get_friend_board_list" | "get_list_reminder" | "get_reminder"
        | "get_reminder_responses" | "create_poll" | "vote_poll"
        | "lock_poll" | "add_poll_options" | "share_poll"
        | "create_note_group" | "edit_note_group" | "create_note"
        | "edit_note" | "remove_group_topic" | "pin_board_topic"
        | "unpin_board_topic" | "reorder_pin_topics" | "multi_unpin_board_topics"
        | "pin_friend_message" | "reorder_friend_board" | "unpin_friend_messages"
        | "create_reminder" | "edit_reminder" | "remove_reminder"
        // Đợt 4 — Miền D: Tin nhắn, Cloud, Media, Tin nhanh (22 actions)
        | "get_group_chat_history" | "parse_link" | "get_conv_offline_messages"
        | "get_group_cloud_message_jump" | "get_group_cloud_message_path" | "get_multi_group_cloud_messages"
        | "get_conversation_media" | "get_media_store_preview"
        | "get_personal_media" | "get_personal_media_preview" | "remove_personal_media"
        | "get_quick_message" | "add_quick_message"
        | "update_quick_message" | "remove_quick_message" | "quote_message"
        | "forward_message" | "send_delivered_event" | "undo_multi_message"
        | "remove_conversation_media"
        | "get_direct_message_status" | "get_group_message_status"
        // Đợt 4 — Miền E: Sticker, GIF, Hiệu ứng tin nhắn (19 actions)
        | "get_stickers" | "get_sticker_categories_v2" | "get_stickers_detail"
        | "get_sticker_category_detail" | "get_recommended_stickers" | "get_sticker_suggest_keywords"
        | "get_sticker_suggestion" | "get_sticker_hello" | "get_a_i_sticker_list"
        | "get_personalized_sticker_list" | "update_personalized_sticker_list" | "search_sticker"
        | "get_tenor_sticker_mapping" | "get_message_effects" | "get_message_effect_by_id"
        | "search_gifs" | "get_trending_gifs" | "search_guggy_gifs"
        | "get_default_guggy_gifs" => [true, true, true],
        _ => [true, true, false],
    }
}

/// Lý do cụ thể cho các action thuộc luồng đồng bộ PC↔ĐT hoặc thật sự chỉ có trên PC/Web.

pub(super) fn selected_backend(mode: SessionMode) -> &'static str {
    match mode { SessionMode::Pc => "pc", SessionMode::Web => "web", SessionMode::Mobile => "mobile" }
}

pub(super) fn supports(mode: SessionMode, action: &str) -> bool {
    let column = match mode { SessionMode::Pc => 0, SessionMode::Web => 1, SessionMode::Mobile => 2 };
    capability_flags(action)[column]
}

/// Returns a Vietnamese reason for the 8 PC↔Mobile sync actions (`thuoc_dong_bo_pc_dt`).
pub(super) fn mobile_sync_flow_reason(action: &str) -> Option<&'static str> {
    match action {
        "pull_mobile" | "request_sync_from_phone" => Some(
            "Thuộc luồng đồng bộ PC↔ĐT: phía PC gửi yêu cầu kéo dữ liệu; trên ĐT chờ phản hồi xác nhận và đẩy dữ liệu sang PC",
        ),
        "cancel_pull_mobile" => Some(
            "Thuộc luồng đồng bộ PC↔ĐT: phía PC huỷ phiên đồng bộ; trên ĐT chỉ nhận sự kiện huỷ để dừng xuất dữ liệu",
        ),
        "get_sync_data" | "delete_mobile_msg_snapshot" => Some(
            "Thuộc luồng đồng bộ PC↔ĐT: phía PC tải/xoá snapshot .db.crypt; trên ĐT là bên xuất và tải snapshot lên trans-bin",
        ),
        "download_transfer_sync" => Some(
            "Thuộc luồng đồng bộ PC↔ĐT: phía PC tải gói Sync V2 từ transfersync; trên ĐT là bên đóng gói và đẩy gói lên",
        ),
        "get_cross_db_info" => Some(
            "Thuộc luồng đồng bộ PC↔ĐT: phía PC đọc thông tin cross-DB để kéo sang PC; trên ĐT là bên tải chunk lên và xác nhận sync",
        ),
        "upload_backup_chunk" => Some(
            "Thuộc luồng đồng bộ PC↔ĐT: phía PC tải từng phần sao lưu lên backuppc2mb; trên ĐT là bên tải về và khôi phục dữ liệu từ PC",
        ),
        _ => None,
    }
}

/// Returns a Vietnamese reason when an action only makes sense on PC/Web (not on Mobile).
pub(super) fn mobile_not_applicable_reason(action: &str) -> Option<&'static str> {
    match action {
        "notify_group_call" => Some("Thông báo cuộc gọi nhóm kiểu PC/Web; điện thoại tự nhận qua báo hiệu gọi"),
        // (gộp từ nhánh đợt 4 nhóm/hội thoại)
        "get_quota_community" | "check_quota_community_member" | "analyse_group" => {
            Some("Tính năng kiểm tra hạn mức/phân tích cộng đồng chỉ có trên PC/Web")
        }
        "upgrade_group_to_community" => {
            Some("Nâng cấp nhóm lên cộng đồng trên điện thoại mở trang WebView riêng, không có API gốc")
        }
        "convert_o_a_ids" => {
            Some("API chuyển đổi OA ID (/api/social/oa/convertid) chỉ có trên PC/Web")
        }
        "lost_focus" => {
            Some("Trạng thái nền/tập trung trình duyệt (/api/social/profile/changefgtobg) không áp dụng ở chế độ Điện thoại")
        }
        "disable_limit_search_phone_reminder" => {
            Some("Nhắc giới hạn tìm kiếm số điện thoại (/api/social/profile/biz-off-remind) chỉ có trên PC/Web")
        }
        "get_todo_list" | "get_todo_detail" | "create_todo" | "update_todo"
        | "update_todo_status" | "delete_todo" | "ding_todo" | "ack_ding_todo"
        | "verify_todo" => Some("To-Do (/api/board/personal/*) là tính năng riêng của PC/Web"),
        "fetch_important" => {
            Some("Danh sách tin nhắn quan trọng (/api/message/fetchImportant) chỉ có trên PC/Web")
        }
        "get_gif_categories" | "get_gif_dictionaries" | "get_gifs_by_category"
        | "get_gifs_by_dictionary" => {
            Some("Duyệt danh mục/từ điển Giphy chỉ có trên PC/Web; điện thoại tìm GIF trực tiếp")
        }
        "get_enterprise_profiles" => Some(
            "Hồ sơ doanh nghiệp qua API này chỉ áp dụng trên PC/Web",
        ),
        "register_trial_biz_account" => Some(
            "Đăng ký dùng thử Business trên điện thoại thực hiện qua WebView IAP, không có API riêng",
        ),
        "register_catalog" => Some(
            "Tính năng danh mục sản phẩm trên điện thoại do cấu hình tài khoản từ máy chủ điều khiển, không có API đăng ký riêng",
        ),
        "get_list_bank_account" | "update_bank_account" | "delete_bank_account" => Some(
            "Quản lý danh sách/sửa/xoá tài khoản ngân hàng QR Wallet trên điện thoại chạy qua Mini App/Zinstant",
        ),
        "push_profile_verification_message" => Some(
            "Lệnh đẩy tin nhắn hướng dẫn eKYC sang điện thoại chỉ dùng khi thao tác từ PC/Web",
        ),
        "get_noised_ids" => Some(
            "Phiên điện thoại dùng UID/GID số 32-bit trực tiếp, không có API chuyển đổi sang 19-digit Noised ID (/api/znoise) của PC/Web",
        ),
        "get_extra_friend_info" => Some(
            "Ngữ cảnh/vai trò bạn bè mở rộng (context/multiget) chỉ có ở PC/Web",
        ),
        "get_friends_active_p_c_web" => Some(
            "Danh sách bạn bè đang hoạt động trên PC/Web chỉ có ở PC/Web; dùng get_friend_onlines trên điện thoại",
        ),
        "export_session" | "get_context" | "get_cookie" => Some(
            "Chính sách bảo mật không xuất phiên/context/cookie qua gateway và phiên điện thoại không dùng cookie trình duyệt",
        ),
        "get_cloud_upload_url" => Some(
            "API lấy URL tải lên di trú Cloud chỉ có trên PC/Web; điện thoại tải trực tiếp qua luồng upload gốc",
        ),
        "migrate_cloud_recent" => Some(
            "API di trú tệp gần đây lên Cloud chỉ có trên PC/Web; điện thoại chỉ đồng bộ trạng thái qua migratestatus",
        ),
        "submit_cloud_verify_action" => Some(
            "API xác thực khởi tạo Cloud v2 chỉ có trên PC/Web; điện thoại chỉ dùng onboarding/ack/v1",
        ),
        "request_share_screen_call" => Some(
            "Chia sẻ màn hình trong cuộc gọi 1-1 (/api/voicecall/requestsharescreen) chỉ có trên PC/Web",
        ),
        "share_screen_group_call" => Some(
            "Phát chia sẻ màn hình trong cuộc gọi nhóm (/api/voicecall/group/sharescreen) chỉ có trên PC/Web; điện thoại chỉ nhận xem",
        ),
        "renew_message_link" => Some(
            "API gia hạn đường dẫn tệp tin nhắn (/api/message/renewlink) chỉ có trên PC/Web",
        ),
        "scan_u_r_l" => Some(
            "API quét an toàn đường dẫn (/api/message/scanurl) chỉ có trên PC/Web; điện thoại kiểm tra liên kết cục bộ và theo cờ cảnh báo từ máy chủ",
        ),
        "get_profile_rank" => Some(
            "API lấy hạng tài khoản (/api/social/profile/getrank) chỉ có trên PC/Web",
        ),
        "update_profile_mode" => Some(
            "API cập nhật chế độ hồ sơ (/api/social/profile/mode) chỉ có trên PC/Web",
        ),
        "qr_login" => Some(
            "Đăng nhập bằng mã QR PC/Web không áp dụng ở chế độ Điện thoại; hãy dùng /api/mobile/login hoặc /api/mobile/secure/qr",
        ),
        "mentions_1to1" => Some(
            "Máy chủ không hỗ trợ @nhắc tên (mentions) trong hội thoại 1-1, chỉ áp dụng cho nhóm",
        ),
        p if p == "history_sync" || p.starts_with("/api/history-sync/") => Some(
            "Đồng bộ lịch sử từ điện thoại sang PC chỉ áp dụng cho phiên PC/Web; ở chế độ Điện thoại ứng dụng đã kết nối trực tiếp như điện thoại",
        ),
        _ => None,
    }
}

pub(super) fn mobile_sync_flow_response(action: &str, reason: &str) -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": "thuoc_dong_bo_pc_dt",
            "message": reason,
            "action": action,
        })),
    )
        .into_response()
}

pub(super) fn mobile_not_applicable_response(action: &str, reason: &str) -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": "khong_ap_dung_dien_thoai",
            "message": reason,
            "action": action,
        })),
    )
        .into_response()
}

pub(super) fn require(mode: SessionMode, action: &str) -> Result<(), Response> {
    if supports(mode, action) { return Ok(()); }
    if mode == SessionMode::Mobile {
        if let Some(reason) = mobile_sync_flow_reason(action) {
            return Err(mobile_sync_flow_response(action, reason));
        }
        if let Some(reason) = mobile_not_applicable_reason(action) {
            return Err(mobile_not_applicable_response(action, reason));
        }
    }
    let (code, message) = if mode != SessionMode::Mobile {
        let msg = if action == "timeline" {
            "Tường nhà chỉ có ở chế độ Điện thoại"
        } else {
            "Tính năng này chỉ có ở chế độ Điện thoại"
        };
        ("chi_che_do_dien_thoai", msg)
    } else {
        ("chua_ho_tro_dien_thoai", "Chưa hỗ trợ ở chế độ Điện thoại")
    };
    Err((StatusCode::NOT_IMPLEMENTED, Json(json!({"error": code, "message": message, "action": action}))).into_response())
}

pub(super) fn capability(action: &str) -> serde_json::Value {
    let mobile = supports(SessionMode::Mobile, action);
    let mut entry = json!({
        "action": action,
        "pc": supports(SessionMode::Pc, action),
        "web": supports(SessionMode::Web, action),
        "mobile": mobile,
        "backends": {"pc": "pc", "web": "web", "mobile": "mobile"},
        "verification": "existing",
    });
    if !mobile {
        if let Some(reason) = mobile_sync_flow_reason(action) {
            entry["mobile_sync_flow"] = json!(true);
            entry["mobile_reason"] = json!(reason);
            entry["mobile_error"] = json!("thuoc_dong_bo_pc_dt");
        } else if let Some(reason) = mobile_not_applicable_reason(action) {
            entry["mobile_not_applicable"] = json!(true);
            entry["mobile_reason"] = json!(reason);
            entry["mobile_error"] = json!("khong_ap_dung_dien_thoai");
        } else {
            entry["mobile_error"] = json!("chua_ho_tro_dien_thoai");
        }
    }
    entry
}

pub(super) async fn get(State(app): State<Arc<App>>, Path(uid): Path<String>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let (runtime, mode) = {
        let accounts = app.accounts.lock().unwrap();
        let runtime = match accounts.select(&uid) { Ok(v) => v, Err(e) => return e };
        (runtime.clone(), accounts.metadata.login_mode(&uid, runtime.summary().3))
    };
    let mut capabilities: Vec<_> = include_str!("svc_actions.txt").split_whitespace().map(capability).collect();
    capabilities.extend([
        "thread",
        "call",
        "timeline",
        "send_text_1to1",
        "receive_text_1to1",
        "send_text_group",
        "receive_text_group",
        "mobile_local_history",
        "contacts",
        "contacts_profiles",
        "conversations",
        "send_media",
        "send_photo",
        "send_file",
        "send_voice",
        "voice2text",
        "receive_media",
    ].into_iter().map(capability));
    Json(json!({"uid": uid, "mode": mode, "pc": {"logged_in": runtime.summary().0},
        "mobile": runtime.mobile.status(), "capabilities": capabilities})).into_response()
}

pub(super) async fn set(State(app): State<Arc<App>>, Path(uid): Path<String>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let body = match super::send::body(request).await { Ok(v) => v, Err(e) => return e };
    let mode: SessionMode = match serde_json::from_value(body.get("mode").cloned().unwrap_or_default()) {
        Ok(v) => v, Err(_) => return error(StatusCode::BAD_REQUEST, "mode_khong_hop_le"),
    };
    if mode == SessionMode::Mobile && body.get("risk_ack").and_then(|v| v.as_bool()) != Some(true) {
        return error(StatusCode::BAD_REQUEST, "can_dong_y_dang_xuat_dien_thoai");
    }
    let runtime = {
        let accounts = app.accounts.lock().unwrap();
        match accounts.select(&uid) { Ok(r) => r, Err(e) => return e }
    };
    let _switch = runtime.mode_switch.write().await;
    let old = app.accounts.lock().unwrap().metadata.mode(&uid);
    if old == mode { return Json(json!({"ok": true, "mode": mode})).into_response(); }
    // Stop both paths before persisting intent. Failure leaves the account offline.
    runtime.set_mode(SessionMode::Mobile);
    app.qr.cancel_for(&runtime);
    runtime.mobile.pause().await;
    runtime.stop_mobile_local_workers();
    if runtime.logout().is_err() {
        runtime.set_mode(old);
        if old == SessionMode::Mobile {
            runtime.mobile.resume();
            runtime.start_mobile_local_workers();
        }
        return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_dung_duoc_phien_pc");
    }
    if app.accounts.lock().unwrap().metadata.set_mode(&uid, mode).is_err() {
        runtime.set_mode(old);
        if old == SessionMode::Mobile {
            runtime.mobile.resume();
            runtime.start_mobile_local_workers();
        }
        return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_che_do");
    }
    runtime.set_mode(mode);
    if mode == SessionMode::Mobile {
        runtime.mobile.resume();
        runtime.start_mobile_local_workers();
    }
    Json(json!({"ok": true, "mode": mode, "login_required": mode != SessionMode::Mobile})).into_response()
}

/// Reserve a directory with an explicit expected UID before sending credentials.
/// A wrong UID is rejected by MobileRuntime without overwriting another account.
pub(super) async fn prepare(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let body = match super::send::body(request).await { Ok(v) => v, Err(e) => return e };
    let uid = body.get("uid").and_then(|v| v.as_str()).unwrap_or("");
    if !crate::accounts::valid_uid(uid) { return error(StatusCode::BAD_REQUEST, "uid_khong_hop_le"); }
    if body.get("risk_ack").and_then(|v| v.as_bool()) != Some(true) {
        return error(StatusCode::BAD_REQUEST, "can_dong_y_dang_xuat_dien_thoai");
    }
    let mut accounts = app.accounts.lock().unwrap();
    if accounts.select(uid).is_ok() { return error(StatusCode::CONFLICT, "tai_khoan_da_ton_tai"); }
    let dir = match accounts.metadata.prepare_additional(uid) {
        Ok(v) => v, Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_tao_duoc_thu_muc_tai_khoan"),
    };
    if accounts.metadata.set_mode(uid, SessionMode::Mobile).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_che_do");
    }
    let mobile_uid = uid.parse::<i64>().ok().filter(|&n| n > 0);
    if let Some(muid) = mobile_uid {
        if accounts.metadata.set_mobile_uid(uid, muid).is_err() {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_tai_khoan");
        }
    }
    if accounts.root_uid().is_empty() && accounts.metadata.default_uid().is_empty()
        && accounts.metadata.set_default(uid).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_tai_khoan");
    }
    let runtime = Arc::new(accounts.root.sibling_with_mobile_uid(&app.config, &dir, uid, mobile_uid));
    accounts.additional.insert(uid.into(), runtime);
    Json(json!({"ok": true, "uid": uid, "mode": "mobile"})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_capability_and_reason_tables_invariants() {
        let mut not_applicable_count = 0_usize;
        let mut sync_flow_count = 0_usize;

        for action in include_str!("svc_actions.txt").split_whitespace() {
            let cap = capability(action);
            let mobile_supported = supports(SessionMode::Mobile, action);
            let na_reason = mobile_not_applicable_reason(action);
            let sync_reason = mobile_sync_flow_reason(action);

            assert!(
                !(na_reason.is_some() && sync_reason.is_some()),
                "{action} cannot be in both not_applicable and sync_flow"
            );

            if mobile_supported {
                assert!(
                    na_reason.is_none() && sync_reason.is_none(),
                    "supported mobile action {action} must not have a disable reason"
                );
                assert!(cap.get("mobile_not_applicable").is_none());
                assert!(cap.get("mobile_sync_flow").is_none());
            } else if let Some(reason) = sync_reason {
                sync_flow_count += 1;
                assert!(!reason.trim().is_empty(), "empty sync_flow reason for {action}");
                assert_eq!(cap["mobile_sync_flow"], true, "{action}: {cap}");
                assert!(cap.get("mobile_not_applicable").is_none(), "{action}: {cap}");
                assert_eq!(cap["mobile_error"], "thuoc_dong_bo_pc_dt", "{action}: {cap}");
                assert_eq!(cap["mobile_reason"], reason, "{action}: {cap}");
                assert!(require(SessionMode::Mobile, action).is_err());
            } else if let Some(reason) = na_reason {
                not_applicable_count += 1;
                assert!(!reason.trim().is_empty(), "empty not_applicable reason for {action}");
                assert_eq!(cap["mobile_not_applicable"], true, "{action}: {cap}");
                assert!(cap.get("mobile_sync_flow").is_none(), "{action}: {cap}");
                assert_eq!(cap["mobile_error"], "khong_ap_dung_dien_thoai", "{action}: {cap}");
                assert_eq!(cap["mobile_reason"], reason, "{action}: {cap}");
                assert!(require(SessionMode::Mobile, action).is_err());
            } else {
                assert!(cap.get("mobile_not_applicable").is_none());
                assert!(cap.get("mobile_sync_flow").is_none());
                assert_eq!(cap["mobile_error"], "chua_ho_tro_dien_thoai", "{action}: {cap}");
            }

            if cap.get("mobile_not_applicable") == Some(&json!(true)) {
                assert!(
                    na_reason.is_some(),
                    "invariant failed: {action} has mobile_not_applicable == true without reason in mobile_not_applicable_reason"
                );
            }
            if cap.get("mobile_sync_flow") == Some(&json!(true)) {
                assert!(
                    sync_reason.is_some(),
                    "invariant failed: {action} has mobile_sync_flow == true without reason in mobile_sync_flow_reason"
                );
            }
        }

        assert_eq!(not_applicable_count, 44);
        assert_eq!(sync_flow_count, 8);
    }
}
