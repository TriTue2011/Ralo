use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::{
    mobile_test_harness::{
        seed_mobile_account, session_with_fake_socket_and_http, spawn_fake_mobile_http,
    },
    router,
    tests::{login_ok, send},
};
use crate::{
    mobile::{
        chat::{ingest_frame_with_id_map, text_body},
        constants::*,
        crypto::{encrypt_zcid_params, pack_chat_element_frame, unpack_chat_element_frame},
        id_map::{IdKind, IdMapStore},
    },
    store::Store,
    test_support::Fixture,
};

#[tokio::test]
async fn mobile_cloud_history_loads_two_pages_via_femc_dedups_and_keeps_media_notes() {
    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let page_hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = Arc::clone(&page_hits);
    let zcid_srv = zcid.to_owned();

    let (fake, calls) = spawn_fake_mobile_http(zcid, move |path, _query, body| {
        assert_eq!(path, "/api/cm/femc");
        let n = hits_srv.fetch_add(1, Ordering::SeqCst);
        let data_val: Value = serde_json::from_str(body["data"].as_str().unwrap()).unwrap();
        let req_gmi = data_val["lastGlobalMsgId"].as_i64().unwrap();
        let req_cmi = data_val["lastClientMsgId"].as_i64().unwrap();

        let resp_inner = if req_gmi == 0 {
            assert_eq!(req_cmi, 0);
            json!({
                "msg": [
                    {
                        "globalMsgId": "5003",
                        "cliMsgId": "9003",
                        "fromU": 100,
                        "to": DEFAULT_SEND_TO_ME_ID,
                        "ts": 1_730_538_903_000_i64,
                        "text": {
                            "type": "webchat",
                            "data": {
                                "msgId": "5003",
                                "cliMsgId": "9003",
                                "fromU": 100,
                                "ts": 1_730_538_903_000_i64,
                                "msg": "Ghi chú Cloud trang 1"
                            }
                        }
                    },
                    {
                        "globalMsgId": "5002",
                        "cliMsgId": "9002",
                        "fromU": 100,
                        "to": DEFAULT_SEND_TO_ME_ID,
                        "ts": 1_730_538_902_000_i64,
                        "text": {
                            "type": "chat.photo",
                            "data": {
                                "msgId": "5002",
                                "cliMsgId": "9002",
                                "fromU": 100,
                                "ts": 1_730_538_902_000_i64,
                                "attach": {
                                    "href": "https://cdn.example.invalid/cloud-1.jpg",
                                    "thumb": "https://cdn.example.invalid/cloud-1-t.jpg",
                                    "title": "cloud-1.jpg"
                                }
                            }
                        }
                    },
                    {
                        "globalMsgId": "5001",
                        "cliMsgId": "9001",
                        "fromU": 100,
                        "to": DEFAULT_SEND_TO_ME_ID,
                        "ts": 1_730_538_901_000_i64,
                        "text": {
                            "type": "share.file",
                            "data": {
                                "msgId": "5001",
                                "cliMsgId": "9001",
                                "fromU": 100,
                                "ts": 1_730_538_901_000_i64,
                                "attach": {
                                    "href": "https://cdn.example.invalid/tai-lieu.pdf",
                                    "title": "tai-lieu.pdf",
                                    "params": "{\"fileExt\":\"pdf\",\"fileSize\":2048}"
                                }
                            }
                        }
                    }
                ],
                "hasMore": true,
                "isOld": 0,
                "lastMsgId": "5001",
                "lastClientMsgId": "9001"
            })
        } else {
            assert_eq!(req_gmi, 5001);
            assert_eq!(req_cmi, 9001);
            json!({
                "msg": [
                    {
                        "globalMsgId": "5001",
                        "cliMsgId": "9001",
                        "fromU": 100,
                        "to": DEFAULT_SEND_TO_ME_ID,
                        "ts": 1_730_538_901_000_i64,
                        "msgType": "share.file",
                        "attach": {
                            "href": "https://cdn.example.invalid/tai-lieu.pdf",
                            "title": "tai-lieu.pdf"
                        }
                    },
                    {
                        "globalMsgId": "5000",
                        "cliMsgId": "9000",
                        "fromU": 100,
                        "to": DEFAULT_SEND_TO_ME_ID,
                        "ts": 1_730_538_900_000_i64,
                        "text": {
                            "type": "chat.recommended",
                            "data": {
                                "msgId": "5000",
                                "cliMsgId": "9000",
                                "fromU": 100,
                                "ts": 1_730_538_900_000_i64,
                                "attach": {
                                    "href": "https://example.invalid/ghi-chu",
                                    "title": "Ghi chú liên kết Cloud",
                                    "description": "Mô tả trang 2"
                                }
                            }
                        }
                    },
                    {
                        "globalMsgId": "4999",
                        "cliMsgId": "8999",
                        "fromU": 100,
                        "to": DEFAULT_SEND_TO_ME_ID,
                        "ts": 1_730_538_899_000_i64,
                        "msgType": "webchat",
                        "msg": "Ghi chú Cloud trang 2"
                    }
                ],
                "hasMore": false,
                "isOld": 1,
                "lastMsgId": "4999",
                "lastClientMsgId": "8999"
            })
        };
        assert!(n < 3);
        let enc = encrypt_zcid_params(&resp_inner, &zcid_srv).unwrap();
        (StatusCode::OK, json!({ "e": 0, "data": enc }))
    })
    .await;

    let root = Fixture::new();
    let session = session_with_fake_socket_and_http(
        100,
        1,
        Some(&format!("http://{}", fake.addr)),
        &["fe_mc"],
    );
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let cloud_id = DEFAULT_SEND_TO_ME_ID.to_string();
    let (code1, _, p1) = send(
        &app,
        "GET",
        &format!("/api/thread/{cloud_id}/history?type=user&count=50&sync=1"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(code1, 200, "{p1}");
    assert_eq!(p1["cloud_synced"], 3);
    assert_eq!(p1["synced_count"], 3);
    assert_eq!(p1["cloud_has_more"], true);
    assert_eq!(p1["returned"], 3);
    let msgs1 = p1["messages"].as_array().unwrap();
    assert_eq!(msgs1[0]["global_msg_id"], "5001");
    assert_eq!(msgs1[0]["kind"], "file");
    assert_eq!(msgs1[0]["file_name"], "tai-lieu.pdf");
    assert_eq!(msgs1[1]["global_msg_id"], "5002");
    assert_eq!(msgs1[1]["kind"], "photo");
    assert_eq!(
        msgs1[1]["file_url"],
        "https://cdn.example.invalid/cloud-1.jpg"
    );
    assert_eq!(msgs1[2]["global_msg_id"], "5003");
    assert_eq!(msgs1[2]["text"], "Ghi chú Cloud trang 1");

    let (code2, _, p2) = send(
        &app,
        "GET",
        &format!(
            "/api/thread/{cloud_id}/history?type=user&count=50&sync=1&mark_read=0&before_global_msg_id=5001"
        ),
        &cookie,
        "",
    )
    .await;
    assert_eq!(code2, 200, "{p2}");
    assert_eq!(p2["cloud_synced"], 2);
    assert_eq!(p2["cloud_has_more"], false);
    assert_eq!(p2["returned"], 2);
    let msgs2 = p2["messages"].as_array().unwrap();
    assert_eq!(msgs2[0]["global_msg_id"], "4999");
    assert_eq!(msgs2[0]["text"], "Ghi chú Cloud trang 2");
    assert_eq!(msgs2[1]["global_msg_id"], "5000");

    // Đồng bộ lại trang đầu: không chèn trùng bản ghi đã có.
    let (code3, _, p3) = send(
        &app,
        "GET",
        &format!("/api/thread/{cloud_id}/history?type=user&count=50&sync=1"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(code3, 200, "{p3}");
    assert_eq!(p3["cloud_synced"], 0);
    assert_eq!(p3["returned"], 5);
    assert_eq!(calls.lock().unwrap().len(), 3);

    let store = Store::open(&root.0, "100").unwrap();
    assert_eq!(store.thread_message_count("user", &cloud_id).unwrap(), 5);
}

#[tokio::test]
async fn mobile_cloud_history_supports_canonical_pc_alias_and_auto_sync_when_empty() {
    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let pc_cloud = "7100000000000008601";
    let mobile_cloud = DEFAULT_SEND_TO_ME_ID.to_string();
    let zcid_srv = zcid.to_owned();

    let (fake, calls) = spawn_fake_mobile_http(zcid, move |path, _query, body| {
        assert_eq!(path, "/api/cm/femc");
        assert_eq!(body["trackingSource"], "1");
        let resp_inner = json!({
            "msg": [
                {
                    "globalMsgId": "7100",
                    "cliMsgId": "8100",
                    "fromU": 100,
                    "to": DEFAULT_SEND_TO_ME_ID,
                    "ts": 1_730_539_100_000_i64,
                    "msgType": "webchat",
                    "msg": "Tin đồng bộ tự động theo mã chuẩn"
                }
            ],
            "hasMore": false,
            "isOld": 0,
            "lastMsgId": "7100",
            "lastClientMsgId": "8100"
        });
        let enc = encrypt_zcid_params(&resp_inner, &zcid_srv).unwrap();
        (StatusCode::OK, json!({ "e": 0, "data": enc }))
    })
    .await;

    let root = Fixture::new();
    let session = session_with_fake_socket_and_http(
        100,
        1,
        Some(&format!("http://{}", fake.addr)),
        &["fe_mc"],
    );
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let (c_map, _, map_resp) = send(
        &app,
        "POST",
        "/api/mobile/id-map",
        &cookie,
        serde_json::to_string(&json!({
            "kind": "user",
            "pc_id": pc_cloud,
            "mobile_id": mobile_cloud,
        }))
        .unwrap(),
    )
    .await;
    assert_eq!(c_map, 200, "{map_resp}");

    // Mở hội thoại Cloud lần đầu (không truyền sync=1) khi kho rỗng => tự đồng bộ từ máy chủ.
    let (code_pc, _, hist_pc) = send(
        &app,
        "GET",
        &format!("/api/thread/{pc_cloud}/history?type=user&count=50"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(code_pc, 200, "{hist_pc}");
    assert_eq!(hist_pc["thread_id"], pc_cloud);
    assert_eq!(hist_pc["cloud_synced"], 1);
    assert_eq!(hist_pc["returned"], 1);
    assert_eq!(
        hist_pc["messages"][0]["text"],
        "Tin đồng bộ tự động theo mã chuẩn"
    );
    assert_eq!(calls.lock().unwrap().len(), 1);

    // Đọc lại qua bí danh mobile => trả cùng thread_id chuẩn và không gọi thêm máy chủ.
    let (code_mob, _, hist_mob) = send(
        &app,
        "GET",
        &format!("/api/thread/{mobile_cloud}/history?type=user&count=50"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(code_mob, 200, "{hist_mob}");
    assert_eq!(hist_mob["thread_id"], pc_cloud);
    assert_eq!(hist_mob["returned"], 1);
    assert_eq!(calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn mobile_cloud_history_reports_clear_errors_and_keeps_non_cloud_501() {
    let zcid = "1_ABCDEF0123456789ABCDEF0123456789";
    let mode_idx = Arc::new(AtomicUsize::new(0));
    let mode_srv = Arc::clone(&mode_idx);

    let (fake, _calls) = spawn_fake_mobile_http(zcid, move |_path, _query, _body| {
        match mode_srv.load(Ordering::SeqCst) {
            0 => (
                StatusCode::OK,
                json!({ "e": -12, "errMessage": "cloud_busy" }),
            ),
            1 => (
                StatusCode::OK,
                json!({ "e": ERR_FEMC_INVALID_SESSION, "errMessage": "session_invalid" }),
            ),
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "error": "upstream_down" }),
            ),
        }
    })
    .await;

    let root = Fixture::new();
    let session = session_with_fake_socket_and_http(
        100,
        1,
        Some(&format!("http://{}", fake.addr)),
        &["fe_mc"],
    );
    seed_mobile_account(&root, session);
    let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
    let cookie = login_ok(&app).await;

    let cloud_id = DEFAULT_SEND_TO_ME_ID.to_string();

    // 1. Non-Cloud thread với sync=1 vẫn giữ nguyên 501 chua_ho_tro_dien_thoai.
    let (c_non, _, r_non) = send(
        &app,
        "GET",
        "/api/thread/999001/history?type=user&sync=1",
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_non, 501, "{r_non}");
    assert_eq!(r_non["error"], "chua_ho_tro_dien_thoai");

    // 2. Mã lỗi nghiệp vụ từ máy chủ Cloud => 502 + thông báo rõ mã và chi tiết.
    mode_idx.store(0, Ordering::SeqCst);
    let (c_srv, _, r_srv) = send(
        &app,
        "GET",
        &format!("/api/thread/{cloud_id}/history?type=user&sync=1"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_srv, 502, "{r_srv}");
    assert_eq!(r_srv["error"], "loi_may_chu_cloud");
    assert_eq!(r_srv["code"], -12);
    let msg_srv = r_srv["message"].as_str().unwrap();
    assert!(msg_srv.contains("-12"), "{msg_srv}");
    assert!(msg_srv.contains("cloud_busy"), "{msg_srv}");

    // 3. HTTP 500 từ máy chủ => 502 loi_tai_lich_su_cloud.
    mode_idx.store(2, Ordering::SeqCst);
    let (c_http, _, r_http) = send(
        &app,
        "GET",
        &format!("/api/thread/{cloud_id}/history?type=user&sync=1"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_http, 502, "{r_http}");
    assert_eq!(r_http["error"], "loi_tai_lich_su_cloud");
    assert!(
        !r_http["message"].as_str().unwrap_or("").is_empty(),
        "{r_http}"
    );

    // 4. Hết hạn phiên (-96) => 401 chua_dang_nhap.
    mode_idx.store(1, Ordering::SeqCst);
    let (c_exp, _, r_exp) = send(
        &app,
        "GET",
        &format!("/api/thread/{cloud_id}/history?type=user&sync=1"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_exp, 401, "{r_exp}");
    assert_eq!(r_exp["error"], "chua_dang_nhap");
}

#[tokio::test]
async fn mobile_socket_ingest_routes_live_cloud_messages_with_global_msg_id() {
    let root = Fixture::new();
    let own_uid = "100";
    let pc_cloud = "7100000000000008601";
    let mobile_cloud_i64 = DEFAULT_SEND_TO_ME_ID;
    let mobile_cloud_str = mobile_cloud_i64.to_string();

    let id_map = Arc::new(IdMapStore::open(&root.0));
    id_map
        .upsert_manual(IdKind::User, pc_cloud, &mobile_cloud_str, None, 100.0)
        .unwrap();

    let events = Arc::new(crate::events::EventHub::default());
    let hooks = crate::webhooks::Webhooks::open(&root.0, &json!({}));
    let store = Arc::new(Store::open(&root.0, own_uid).unwrap());
    let ingress = crate::ingress::Ingress::new(store.clone(), events, hooks, own_uid.into());
    ingress.set_send2me_id(pc_cloud);

    let session = session_with_fake_socket_and_http(100, 1, None, &[]);

    let cases = [
        (9501_i64, mobile_cloud_i64, "Cloud to=send2me"),
        (9502_i64, 100_i64, "Cloud to=own"),
        (9503_i64, 0_i64, "Cloud to=0"),
    ];
    for (idx, (gmi, to_val, text_msg)) in cases.iter().enumerate() {
        let cid = 1_700_000_600_000_i64 + idx as i64;
        let enc = text_body(
            text_msg,
            &session.crypt_key,
            &[0_u8; 16],
            cid,
            "00000000000000000000000000000000",
        )
        .unwrap();
        let raw_in = json!({
            "id": gmi,
            "cliMsgId": cid,
            "fromU": 100_i64,
            "to": to_val,
            "ts": cid,
            "msgType": "webchat",
            "mcrypt": 1_i64,
            "msg": STANDARD.encode(enc),
        });
        let wire = pack_chat_element_frame(
            &serde_json::to_vec(&raw_in).unwrap(),
            100_i32,
            3_i8,
            2_i8,
            113_i16,
            41_i8,
            (idx + 1) as i32,
            1_u8,
            *to_val as i32,
            3_i8,
            *gmi,
            0_i32,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        let frame = unpack_chat_element_frame(&wire, SOCKET_KEY_DATA).unwrap();
        let outcome = ingest_frame_with_id_map(&ingress, &session, &frame, Some(&id_map))
            .await
            .unwrap();
        assert_eq!(outcome.saved_count, 1, "gmi={gmi}");
    }

    let (hist, _) = store.history("user", pc_cloud, 20, 0, None).unwrap();
    assert_eq!(hist.len(), 3);
    for (gmi, _, text_msg) in cases {
        let gmi_str = gmi.to_string();
        let found = hist.iter().find(|m| m["id"] == gmi_str).unwrap();
        assert_eq!(found["global_msg_id"], gmi_str);
        assert_eq!(found["is_self"], true);
        assert_eq!(found["text"], text_msg);
    }
}
