use std::{
    collections::HashMap,
    fs,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request as HttpRequest, StatusCode, header},
    routing::post,
};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{
    accounts::Accounts,
    ai::{
        AiStore,
        autoreply::{
            AutoReplyConfig, AutoReplyLogEntry, AutoReplyService, GroundingCheck, GroupRule,
            IncomingMessage, MatchDecision, McpServerConfig, ReplyMode, SpecificRule,
            build_grounded_autoreply_prompts, build_grounding_check_prompts, match_rule,
            parse_grounding_check_json,
        },
        kb::{
            AdapterRetrieveOutcome, CHUNK_MAX_CHARS, Category, CategorySourceInput, DocMeta,
            KbSourceAdapter, KbSourceConfig, KbSourceKind, KbStore, MAX_DOC_BYTES,
            OnlineCategoryState, OnlinePageCache, OnlineSyncStatus, RetrieveContext,
            RetrievedChunk, split_chunks,
        },
        mcp,
    },
    net_guard,
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
    zalo::http::ZaloEndpoints,
};
use super::{
    router_and_app_with_endpoints,
    router_with_endpoints,
    tests::{login_ok, send},
};

async fn send_raw(
    app: &Router,
    method: &str,
    path: &str,
    cookie: &str,
    ctype: &str,
    body: Vec<u8>,
) -> (u16, HeaderMap, Value) {
    let mut builder = HttpRequest::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, cookie);
    if !ctype.is_empty() {
        builder = builder.header(header::CONTENT_TYPE, ctype);
    }
    let mut request = builder.body(Body::from(body)).unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    let response = app.clone().oneshot(request).await.unwrap();
    let code = response.status().as_u16();
    let headers = response.headers().clone();
    let raw = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        code,
        headers,
        if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap()
        },
    )
}

fn multipart_doc(
    filename: &str,
    data: &[u8],
    fields: &[(&str, &str)],
) -> (String, Vec<u8>) {
    let boundary = "kbbound987";
    let mut body: Vec<u8> = Vec::new();
    for (k, v) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: text/plain\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

fn base_incoming(text: &str) -> IncomingMessage {
    IncomingMessage {
        account_id: "acc-self".to_owned(),
        thread_type: "user".to_owned(),
        thread_id: "u-1".to_owned(),
        sender_id: "u-1".to_owned(),
        sender_name: "Khách A".to_owned(),
        message_id: "msg-1".to_owned(),
        kind: "text".to_owned(),
        text: text.to_owned(),
        is_self: false,
        is_stranger: false,
        contact_status: "friend".to_owned(),
        is_bot: false,
        is_oa: false,
        tre_giay: 2_u64,
        tu_hang_cho: false,
    }
}

#[test]
fn kb_chunking_unicode_and_accent_insensitive_retrieval_routing() {
    let root = Fixture::new();
    let kb = KbStore::new(&root.0);

    // 1) Split on headings & paragraphs + oversized UTF-8 Vietnamese paragraph strictly on char boundaries.
    let long_vi = "Ánh sáng mặt trời chiếu rọi khu vườn xanh mát buổi sáng. ".repeat(25_usize);
    assert!(long_vi.chars().count() > CHUNK_MAX_CHARS);
    let doc_text = format!("# Giới thiệu\nSản phẩm A bền đẹp.\n\n# Chi tiết\n{long_vi}");
    let chunks = split_chunks(&doc_text);
    assert!(chunks.len() >= 3_usize);
    for ch in &chunks {
        assert!(ch.chars().count() <= CHUNK_MAX_CHARS);
    }

    // 2) Categories & upload validation
    let cat_price = kb
        .create_category("Bảng giá dịch vụ", true, "Giá cước và gói", None)
        .unwrap();
    let cat_hr = kb
        .create_category("Nhân sự nội bộ", false, "Lương thưởng nội bộ", None)
        .unwrap();
    assert_eq!(
        kb.add_doc(&cat_price.id, "bad.pdf", b"data").err(),
        Some("dinh_dang_khong_ho_tro")
    );
    assert_eq!(
        kb.add_doc(&cat_price.id, "empty.txt", b"   \n\t ").err(),
        Some("tai_lieu_rong")
    );
    assert_eq!(
        kb.add_doc(&cat_price.id, "nul.txt", b"abc\0def").err(),
        Some("tai_lieu_khong_phai_van_ban")
    );
    let too_big = vec![b'a'; MAX_DOC_BYTES + 1_usize];
    assert_eq!(
        kb.add_doc(&cat_price.id, "big.txt", &too_big).err(),
        Some("tai_lieu_qua_lon")
    );

    let meta = kb
        .add_doc(
            &cat_price.id,
            "../../secret/bang_gia.MD",
            "Gói cơ bản giá 199.000đ mỗi tháng, bảo hành 12 tháng.\n\nGói nâng cao giá 399.000đ mỗi tháng.".as_bytes(),
        )
        .unwrap();
    assert_eq!(meta.filename, "bang_gia.MD");
    kb.add_doc(
        &cat_hr.id,
        "luong.txt",
        "Mức lương tháng 13 của nhân sự nội bộ là 20 triệu đồng.".as_bytes(),
    )
    .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(root.0.join("ai_kb"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(root.0.join("ai_kb/categories.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(root.0.join(format!("ai_kb/{}/docs.json", cat_price.id)))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(root.0.join(format!("ai_kb/{}/{}.txt", cat_price.id, meta.id)))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    // 3) Accent-insensitive routing + HARD RULE #2 public_only filtering
    let scope_both = vec![cat_price.id.clone(), cat_hr.id.clone()];
    let res_public = kb.retrieve("bang gia goi co ban bao nhieu", &scope_both, true, 0.25_f64);
    assert!(res_public.grounded);
    assert_eq!(
        res_public.routed_category_id.as_deref(),
        Some(cat_price.id.as_str())
    );

    // Query targeting private HR doc MUST fail when public_only == true
    let res_stranger_hr = kb.retrieve("muc luong thang 13 nhan su", &scope_both, true, 0.25_f64);
    assert!(!res_stranger_hr.grounded);
    assert!(res_stranger_hr
        .chunks
        .iter()
        .all(|c| c.category_id != cat_hr.id));

    // Only private category in allowed list + public_only == true -> khong_co_pham_tru_hop_le
    let res_only_priv = kb.retrieve(
        "muc luong thang 13 nhan su",
        &[cat_hr.id.clone()],
        true,
        0.25_f64,
    );
    assert!(!res_only_priv.grounded);
    assert_eq!(res_only_priv.reason, "khong_co_pham_tru_hop_le");

    // When public_only == false, friend/staff rule can access private HR doc
    let res_friend_hr = kb.retrieve("muc luong thang 13 nhan su", &scope_both, false, 0.25_f64);
    assert!(res_friend_hr.grounded);
    assert_eq!(
        res_friend_hr.routed_category_id.as_deref(),
        Some(cat_hr.id.as_str())
    );

    // Stranger prompt NEVER leaks sender contact name
    let (_sys, usr) =
        build_grounded_autoreply_prompts("Giá gói cơ bản?", "Anh Bình VIP - Ghi chú mật", true, &res_public);
    assert!(usr.contains("\"tu\":\"Nguoi la\""));
    assert!(!usr.contains("Anh Bình"));
}

#[test]
fn priority_matrix_and_hard_skips() {
    let mut cfg = AutoReplyConfig {
        bat_tong: true,
        cooldown_s: 30_u64,
        min_confidence: 0.25_f64,
        nguoi_la: GroupRule {
            bat: true,
            ai_source_id: "s-stranger".to_owned(),
            che_do: ReplyMode::GoiY,
            data_scope: vec!["pub".to_owned()],
            ..Default::default()
        },
        danh_ba: GroupRule {
            bat: true,
            ai_source_id: "s-friend".to_owned(),
            che_do: ReplyMode::TuGui,
            data_scope: vec!["priv".to_owned()],
            ..Default::default()
        },
        nguoi_cu_the: vec![SpecificRule {
            id: "u-vip".to_owned(),
            label: "VIP".to_owned(),
            bat: true,
            ai_source_id: "s-vip".to_owned(),
            che_do: ReplyMode::GoiY,
            data_scope: vec!["vip".to_owned()],
            ..Default::default()
        }],
        nhom: vec![SpecificRule {
            id: "g-sales".to_owned(),
            label: "Sales".to_owned(),
            bat: true,
            ai_source_id: "s-group".to_owned(),
            che_do: ReplyMode::TuGui,
            data_scope: vec!["pub".to_owned()],
            ..Default::default()
        }],
        ..Default::default()
    };

    // Self / bot / oa / cloud / non-text / stale / queue
    let mut m = base_incoming("xin giá");
    m.is_self = true;
    assert_eq!(match_rule(&cfg, &m), MatchDecision::Skip("bo_tin_chinh_minh"));

    m = base_incoming("xin giá");
    m.sender_id = "acc-self".to_owned();
    assert_eq!(match_rule(&cfg, &m), MatchDecision::Skip("bo_tin_chinh_minh"));

    m = base_incoming("xin giá");
    m.is_bot = true;
    assert_eq!(match_rule(&cfg, &m), MatchDecision::Skip("bo_bot_oa_cloud"));

    m = base_incoming("xin giá");
    m.contact_status = "cloud".to_owned();
    assert_eq!(match_rule(&cfg, &m), MatchDecision::Skip("bo_bot_oa_cloud"));

    m = base_incoming("   ");
    assert_eq!(
        match_rule(&cfg, &m),
        MatchDecision::Skip("bo_khong_phai_van_ban")
    );

    m = base_incoming("xin giá");
    m.kind = "photo".to_owned();
    assert_eq!(
        match_rule(&cfg, &m),
        MatchDecision::Skip("bo_khong_phai_van_ban")
    );

    m = base_incoming("xin giá");
    m.tu_hang_cho = true;
    assert_eq!(
        match_rule(&cfg, &m),
        MatchDecision::Skip("bo_tin_cu_hang_cho")
    );

    m = base_incoming("xin giá");
    m.tre_giay = 121_u64;
    assert_eq!(
        match_rule(&cfg, &m),
        MatchDecision::Skip("bo_tin_cu_hang_cho")
    );

    // nguoi_cu_the overrides danh_ba
    m = base_incoming("xin giá");
    m.sender_id = "u-vip".to_owned();
    m.thread_id = "u-vip".to_owned();
    if let MatchDecision::Matched(rule) = match_rule(&cfg, &m) {
        assert_eq!(rule.group_kind, "nguoi_cu_the");
        assert_eq!(rule.ai_source_id, "s-vip");
        assert!(!rule.public_only);
    } else {
        panic!("expected nguoi_cu_the match");
    }

    // Disabled nguoi_cu_the must NOT fall back to danh_ba
    cfg.nguoi_cu_the[0].bat = false;
    assert_eq!(match_rule(&cfg, &m), MatchDecision::Skip("nhom_da_tat"));

    // Friend -> danh_ba
    m = base_incoming("xin giá");
    if let MatchDecision::Matched(rule) = match_rule(&cfg, &m) {
        assert_eq!(rule.group_kind, "danh_ba");
        assert!(!rule.public_only);
    } else {
        panic!("expected danh_ba match");
    }

    // Unknown contact_status without explicit is_stranger MUST NOT fall into nguoi_la
    m.contact_status = "unknown".to_owned();
    m.is_stranger = false;
    assert_eq!(
        match_rule(&cfg, &m),
        MatchDecision::Skip("chua_xac_dinh_danh_ba")
    );

    // Stranger -> nguoi_la with public_only = true
    m.contact_status = "stranger".to_owned();
    m.is_stranger = true;
    if let MatchDecision::Matched(rule) = match_rule(&cfg, &m) {
        assert_eq!(rule.group_kind, "nguoi_la");
        assert!(rule.public_only);
    } else {
        panic!("expected nguoi_la match");
    }

    // Group in list vs unlisted group
    m.thread_type = "group".to_owned();
    m.thread_id = "g-sales".to_owned();
    if let MatchDecision::Matched(rule) = match_rule(&cfg, &m) {
        assert_eq!(rule.group_kind, "nhom");
    } else {
        panic!("expected nhom match");
    }
    m.thread_id = "g-other".to_owned();
    assert_eq!(
        match_rule(&cfg, &m),
        MatchDecision::Skip("nhom_khong_trong_danh_sach")
    );

    // Master switch off
    cfg.bat_tong = false;
    assert_eq!(match_rule(&cfg, &m), MatchDecision::Skip("tat_tong"));
}

#[tokio::test]
async fn grounding_gate_autosend_draft_cooldown_antiloop_and_logs() {
    let ai_calls = Arc::new(AtomicUsize::new(0));
    let next_reply = Arc::new(Mutex::new("Giá gói cơ bản là 199.000đ/tháng ạ.".to_owned()));
    let calls_c = ai_calls.clone();
    let reply_c = next_reply.clone();

    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move || {
            let calls_c = calls_c.clone();
            let reply_c = reply_c.clone();
            async move {
                calls_c.fetch_add(1, Ordering::Relaxed);
                let txt = reply_c.lock().unwrap().clone();
                Json(json!({
                    "model": "m1",
                    "choices": [{ "message": { "content": txt } }]
                }))
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let ai = Arc::new(AiStore::new(&root.0, 8080, false));
    ai.upsert_source(
        "s1",
        &json!({
            "type": "openai",
            "name": "Fake OpenAI",
            "base_url": format!("http://{}", fake_ai.addr),
            "api_key": "sk-secret-autoreply-9999",
            "model": "m1"
        }),
    )
    .unwrap();

    let svc = AutoReplyService::new(&root.0);
    let cat_pub = svc
        .kb()
        .create_category("Bảng giá", true, "Bảng giá công khai", None)
        .unwrap();
    svc.kb()
        .add_doc(
            &cat_pub.id,
            "gia.txt",
            "Gói cơ bản giá 199.000đ mỗi tháng, hỗ trợ kỹ thuật 24/7.".as_bytes(),
        )
        .unwrap();

    svc.save_config(
        &ai,
        AutoReplyConfig {
            bat_tong: true,
            cooldown_s: 60_u64,
            min_confidence: 0.25_f64,
            nguoi_la: GroupRule {
                bat: true,
                ai_source_id: "s1".to_owned(),
                che_do: ReplyMode::GoiY,
                data_scope: vec![cat_pub.id.clone()],
                ..Default::default()
            },
            danh_ba: GroupRule {
                bat: true,
                ai_source_id: "s1".to_owned(),
                che_do: ReplyMode::TuGui,
                data_scope: vec![cat_pub.id.clone()],
                ..Default::default()
            },
            nguoi_cu_the: Vec::new(),
            nhom: Vec::new(),
            ..Default::default()
        },
    )
    .unwrap();

    let sent_msgs = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));

    // 1) Ungrounded query -> AI MUST NOT be called and MUST NOT send
    let ungrounded = base_incoming("Thoi tiet hom nay o Paris the nao");
    let sent_c = sent_msgs.clone();
    let out1 = svc
        .process_incoming(&ai, &ungrounded, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out1.outcome, "bo_qua_khong_du_du_lieu");
    assert!(!out1.sent);
    assert_eq!(ai_calls.load(Ordering::Relaxed), 0);
    assert!(sent_msgs.lock().unwrap().is_empty());

    // 2) Grounded query but AI answers KHONG_DU_DU_LIEU -> MUST NOT send
    *next_reply.lock().unwrap() = "KHONG_DU_DU_LIEU".to_owned();
    let grounded_q = base_incoming("Giá gói cơ bản bao nhiêu?");
    let sent_c = sent_msgs.clone();
    let out2 = svc
        .process_incoming(&ai, &grounded_q, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out2.outcome, "bo_qua_khong_du_du_lieu");
    assert!(!out2.sent);
    assert_eq!(ai_calls.load(Ordering::Relaxed), 1);
    assert!(sent_msgs.lock().unwrap().is_empty());

    // 3) Stranger in goi_y mode -> AI called, draft logged, NEVER sent
    *next_reply.lock().unwrap() = "Giá gói cơ bản là 199.000đ/tháng ạ.".to_owned();
    let mut stranger_q = base_incoming("Giá gói cơ bản bao nhiêu?");
    stranger_q.thread_id = "stranger-1".to_owned();
    stranger_q.sender_id = "stranger-1".to_owned();
    stranger_q.contact_status = "stranger".to_owned();
    stranger_q.is_stranger = true;
    let sent_c = sent_msgs.clone();
    let out3 = svc
        .process_incoming(&ai, &stranger_q, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out3.outcome, "da_goi_y");
    assert!(!out3.sent);
    assert_eq!(
        out3.reply_text.as_deref(),
        Some("Giá gói cơ bản là 199.000đ/tháng ạ.")
    );
    assert!(sent_msgs.lock().unwrap().is_empty());

    // 4) Friend in tu_gui mode -> auto-sent!
    let sent_c = sent_msgs.clone();
    let out4 = svc
        .process_incoming(&ai, &grounded_q, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out4.outcome, "da_gui");
    assert!(out4.sent);
    assert_eq!(sent_msgs.lock().unwrap().len(), 1);
    assert!(!out4.log_entry.as_ref().unwrap().citations.is_empty());

    // 5) Anti-loop: echo of recently sent text is blocked before cooldown/AI
    let calls_before_loop = ai_calls.load(Ordering::Relaxed);
    let echo_q = base_incoming("Giá gói cơ bản là 199.000đ/tháng ạ.");
    let out_loop = svc
        .process_incoming(&ai, &echo_q, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_loop.outcome, "bo_qua_vong_lap");
    assert_eq!(ai_calls.load(Ordering::Relaxed), calls_before_loop);

    // 6) Cooldown: second message on same thread within 60s -> bo_qua_cooldown
    let out5 = svc
        .process_incoming(&ai, &grounded_q, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out5.outcome, "bo_qua_cooldown");
    assert_eq!(ai_calls.load(Ordering::Relaxed), calls_before_loop);

    // 7) Logs persisted with 0600 and no secrets
    let log_bytes = fs::read_to_string(root.0.join("ai_autoreply_log.json")).unwrap();
    assert!(!log_bytes.contains("sk-secret-autoreply-9999"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(root.0.join("ai_autoreply.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(root.0.join("ai_autoreply_log.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn rest_auth_pin_confirm_stranger_pruning_dryrun_and_multi_account_isolation() {
    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(|| async {
            Json(json!({
                "model": "m1",
                "choices": [{ "message": { "content": "Bảo hành 24 tháng chính hãng." } }]
            }))
        }),
    ))
    .await;

    let root = Fixture::new();
    write_private_atomic(
        &root.0.join("session.json"),
        br##"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"##,
    )
    .unwrap();
    let accounts = Accounts::open(&root.0, None);
    let two_dir = accounts.prepare_additional("two").unwrap();
    write_private_atomic(
        &two_dir.join("session.json"),
        br##"{"uid":"two","zpw_sek":"fake-cookie-two","client":"web"}"##,
    )
    .unwrap();

    let fake_zalo = FakeZalo::spawn(Router::new()).await;
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "fake-pin")])
            .unwrap(),
        ZaloEndpoints::loopback(fake_zalo.addr),
    );
    let cookie = login_ok(&app).await;

    // 1) Unauthenticated -> 401; Privacy PIN locked -> 423
    for (method, path) in [
        ("GET", "/api/ai/autoreply"),
        ("PUT", "/api/ai/autoreply"),
        ("GET", "/api/ai/autoreply/logs"),
        ("DELETE", "/api/ai/autoreply/logs"),
        ("POST", "/api/ai/autoreply/test"),
        ("GET", "/api/ai/kb/categories"),
        ("POST", "/api/ai/kb/categories"),
        ("PUT", "/api/ai/kb/categories/c1"),
        ("DELETE", "/api/ai/kb/categories/c1"),
        ("GET", "/api/ai/kb/categories/c1/docs"),
        ("POST", "/api/ai/kb/categories/c1/docs"),
        ("DELETE", "/api/ai/kb/categories/c1/docs/d1"),
    ] {
        let (code, _, body) = send(&app, method, path, "", "{}").await;
        assert_eq!(
            (code, body),
            (401, json!({"error": "chua_dang_nhap_app"})),
            "{method} {path}"
        );
        let (code_locked, _, body_locked) = send(&app, method, path, &cookie, "{}").await;
        assert_eq!(
            (code_locked, body_locked),
            (423, json!({"error": "privacy_locked"})),
            "{method} {path}"
        );
    }

    assert_eq!(
        send(
            &app,
            "POST",
            "/api/privacy/unlock",
            &cookie,
            r#"{"pin":"fake-pin"}"#
        )
        .await
        .0,
        200
    );

    // 2) Add AI source
    assert_eq!(
        send(
            &app,
            "PUT",
            "/api/ai/sources/s1",
            &cookie,
            json!({
                "type": "openai",
                "name": "Local",
                "base_url": format!("http://{}", fake_ai.addr),
                "api_key": "sk-rest-secret-4321",
                "model": "m1",
                "confirm": "mat-khau-gia-de-thu"
            })
            .to_string()
        )
        .await
        .0,
        200
    );

    // 3) Missing confirm on write/destructive/test -> 403
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/ai/kb/categories",
            &cookie,
            json!({"label": "Public", "cong_khai": true}).to_string()
        )
        .await
        .0,
        403
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/ai/autoreply/test",
            &cookie,
            json!({"text": "bao hanh"}).to_string()
        )
        .await
        .0,
        403
    );

    // 4) Create public + private category on account one
    let (c_pub, _, b_pub) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "Bảo hành",
            "cong_khai": true,
            "description": "Chính sách bảo hành",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_pub, 200);
    let pub_id = b_pub["category"]["id"].as_str().unwrap().to_owned();

    let (c_priv, _, b_priv) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "Nội bộ",
            "cong_khai": false,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_priv, 200);
    let priv_id = b_priv["category"]["id"].as_str().unwrap().to_owned();

    // 5) Multipart upload + account mismatch IDOR protection
    let (ctype_bad, body_bad) = multipart_doc(
        "bh.txt",
        "Chính sách bảo hành 24 tháng cho toàn bộ thiết bị.".as_bytes(),
        &[("confirm", "mat-khau-gia-de-thu"), ("account", "two")],
    );
    let (c_mismatch, _, b_mismatch) = send_raw(
        &app,
        "POST",
        &format!("/api/ai/kb/categories/{pub_id}/docs?account=one"),
        &cookie,
        &ctype_bad,
        body_bad,
    )
    .await;
    assert_eq!(
        (c_mismatch, b_mismatch),
        (400, json!({"error": "account_khong_khop"}))
    );

    let (ctype_ok, body_ok) = multipart_doc(
        "bh.txt",
        "Chính sách bảo hành 24 tháng cho toàn bộ thiết bị.".as_bytes(),
        &[("confirm", "mat-khau-gia-de-thu"), ("account", "one")],
    );
    let (c_up, _, b_up) = send_raw(
        &app,
        "POST",
        &format!("/api/ai/kb/categories/{pub_id}/docs?account=one"),
        &cookie,
        &ctype_ok,
        body_ok,
    )
    .await;
    assert_eq!(c_up, 200);
    let doc_id = b_up["doc"]["id"].as_str().unwrap().to_owned();

    // Oversized multipart Content-Length -> fast-reject 413 before reading multipart body
    let mut big_req = HttpRequest::builder()
        .method("POST")
        .uri(format!("/api/ai/kb/categories/{pub_id}/docs?account=one"))
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=kbbound987")
        .header(header::CONTENT_LENGTH, (512_usize * 1024_usize + 1_usize).to_string())
        .body(Body::empty())
        .unwrap();
    big_req
        .extensions_mut()
        .insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
    let big_res = app.clone().oneshot(big_req).await.unwrap();
    assert_eq!(big_res.status().as_u16(), 413);
    let big_body: Value = serde_json::from_slice(
        &to_bytes(big_res.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(big_body, json!({"error": "tai_lieu_qua_lon"}));

    // 6) Cannot attach private category to nguoi_la.data_scope
    let (c_str_priv, _, b_str_priv) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "nguoi_la": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "tu_gui",
                "data_scope": [priv_id]
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_str_priv, b_str_priv),
        (400, json!({"error": "nguoi_la_chi_duoc_pham_tru_cong_khai"}))
    );

    // 7) Save valid config with public category for nguoi_la
    let (c_save, _, _) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "cooldown_s": 30,
            "min_confidence": 0.25,
            "nguoi_la": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "tu_gui",
                "data_scope": [pub_id]
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_save, 200);

    // 8) Dry-run test with call_ai: true -> returns reply, does NOT send to Zalo
    let (c_test, _, b_test) = send(
        &app,
        "POST",
        "/api/ai/autoreply/test",
        &cookie,
        json!({
            "group_kind": "stranger",
            "text": "Chính sách bảo hành mấy tháng?",
            "call_ai": true,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_test, 200);
    assert_eq!(b_test["matched"], true);
    assert_eq!(b_test["grounded"], true);
    assert_eq!(b_test["public_only"], true);
    assert_eq!(
        b_test["reply_text"],
        "Bảo hành 24 tháng chính hãng."
    );
    assert!(b_test["user_prompt"].as_str().unwrap().contains("Nguoi la"));
    assert!(!b_test.to_string().contains("sk-rest-secret-4321"));

    // 9) Toggle category to cong_khai: false -> auto-prunes nguoi_la.data_scope
    assert_eq!(
        send(
            &app,
            "PUT",
            &format!("/api/ai/kb/categories/{pub_id}"),
            &cookie,
            json!({"cong_khai": false, "confirm": "mat-khau-gia-de-thu"}).to_string()
        )
        .await
        .0,
        200
    );
    let (_, _, cfg_after_toggle) = send(&app, "GET", "/api/ai/autoreply", &cookie, "").await;
    assert_eq!(
        cfg_after_toggle["config"]["nguoi_la"]["data_scope"],
        json!([])
    );

    // 10) Multi-account isolation: account two has empty categories & default config; missing account -> 404
    let (c_two, _, b_two) = send(
        &app,
        "GET",
        "/api/ai/kb/categories?account=two",
        &cookie,
        "",
    )
    .await;
    assert_eq!((c_two, b_two), (200, json!({"categories": []})));
    assert_eq!(
        send(
            &app,
            "GET",
            "/api/ai/kb/categories?account=missing",
            &cookie,
            ""
        )
        .await
        .0,
        404
    );

    // 11) Delete doc & category, verify diagnostics never leaks secret
    assert_eq!(
        send(
            &app,
            "DELETE",
            &format!("/api/ai/kb/categories/{pub_id}/docs/{doc_id}"),
            &cookie,
            json!({"confirm": "mat-khau-gia-de-thu"}).to_string()
        )
        .await
        .0,
        200
    );
    assert_eq!(
        send(
            &app,
            "DELETE",
            &format!("/api/ai/kb/categories/{pub_id}"),
            &cookie,
            json!({"confirm": "mat-khau-gia-de-thu"}).to_string()
        )
        .await
        .0,
        200
    );
    let (_, _, diag) = send(&app, "GET", "/api/diagnostics", &cookie, "").await;
    assert!(!diag.to_string().contains("sk-rest-secret-4321"));

    // 12) Logs list & clear + HA automation validation
    let (c_logs, _, b_logs) = send(&app, "GET", "/api/ai/autoreply/logs", &cookie, "").await;
    assert_eq!(c_logs, 200);
    assert!(b_logs["logs"].is_array());
    assert_eq!(
        send(
            &app,
            "DELETE",
            "/api/ai/autoreply/logs",
            &cookie,
            json!({"confirm": "mat-khau-gia-de-thu"}).to_string()
        )
        .await
        .0,
        200
    );

    // HA without use_for_automation cannot be enabled in autoreply
    let fake_ha = FakeZalo::spawn(Router::new().route(
        "/api/conversation/process",
        post(|| async {
            Json(json!({
                "response": {
                    "response_type": "action_done",
                    "data": { "success": [{ "name": "light.turn_on" }] }
                }
            }))
        }),
    ))
    .await;
    assert_eq!(
        send(
            &app,
            "PUT",
            "/api/ai/sources/ha1",
            &cookie,
            json!({
                "type": "ha",
                "name": "HA",
                "base_url": format!("http://{}", fake_ha.addr),
                "agent_id": "conversation.safe",
                "api_key": "tok-ha",
                "use_for_automation": false,
                "confirm": "mat-khau-gia-de-thu"
            })
            .to_string()
        )
        .await
        .0,
        200
    );
    let (c_ha_off, _, b_ha_off) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "danh_ba": {
                "bat": true,
                "ai_source_id": "ha1",
                "che_do": "tu_gui",
                "data_scope": []
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_ha_off, b_ha_off),
        (400, json!({"error": "ha_chua_bat_tu_dong_hoa"}))
    );
}

#[tokio::test]
async fn kb_pluggable_connectors_ssrf_secrets_stub_and_custom_adapter() {
    let root = Fixture::new();
    let kb = KbStore::new(&root.0);

    // 1) Create mcp (http + stdio), drive, online categories via create_category_with_source
    let cat_mcp_http = kb
        .create_category_with_source(
            "MCP HTTP Docs",
            true,
            "Tai lieu qua MCP HTTP",
            None,
            CategorySourceInput {
                source_type: Some(KbSourceKind::Mcp),
                source_config: Some(KbSourceConfig {
                    mcp_transport: "http".to_owned(),
                    mcp_endpoint: "https://mcp.example.com/sse/".to_owned(),
                    mcp_target: "docs_search".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: Some("tok-mcp-secret-1111".to_owned()),
                clear_auth: false,
            },
            8080_u16,
        )
        .unwrap();
    assert_eq!(cat_mcp_http.source_type, KbSourceKind::Mcp);
    assert_eq!(cat_mcp_http.source_config.mcp_transport, "http");
    assert_eq!(
        cat_mcp_http.source_config.mcp_endpoint,
        "https://mcp.example.com/sse"
    );

    let cat_mcp_stdio = kb
        .create_category_with_source(
            "MCP Stdio Docs",
            false,
            "Tai lieu qua MCP stdio",
            None,
            CategorySourceInput {
                source_type: Some(KbSourceKind::Mcp),
                source_config: Some(KbSourceConfig {
                    mcp_transport: "stdio".to_owned(),
                    mcp_endpoint: "npx".to_owned(),
                    mcp_args: vec![
                        "-y".to_owned(),
                        "@modelcontextprotocol/server-memory".to_owned(),
                    ],
                    mcp_target: "memory_search".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            8080_u16,
        )
        .unwrap();
    assert_eq!(cat_mcp_stdio.source_config.mcp_transport, "stdio");
    assert_eq!(cat_mcp_stdio.source_config.mcp_args.len(), 2_usize);

    let cat_drive = kb
        .create_category_with_source(
            "Google Drive Sales",
            true,
            "Tai lieu tren Drive",
            None,
            CategorySourceInput {
                source_type: Some(KbSourceKind::Drive),
                source_config: Some(KbSourceConfig {
                    drive_folder_id: "1AbC_def-GHI_99".to_owned(),
                    drive_account_hint: "sales@example.com".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: Some("tok-drive-secret-2222".to_owned()),
                clear_auth: false,
            },
            8080_u16,
        )
        .unwrap();
    assert_eq!(cat_drive.source_type, KbSourceKind::Drive);
    assert_eq!(cat_drive.source_config.drive_folder_id, "1AbC_def-GHI_99");

    let cat_online = kb
        .create_category_with_source(
            "Online FAQ",
            true,
            "FAQ truc tuyen",
            None,
            CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://kb.example.com/faq/".to_owned(),
                    online_auth_type: "bearer".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: Some("tok-online-secret-3333".to_owned()),
                clear_auth: false,
            },
            8080_u16,
        )
        .unwrap();
    assert_eq!(cat_online.source_type, KbSourceKind::Online);
    assert_eq!(
        cat_online.source_config.online_url,
        "https://kb.example.com/faq"
    );

    // 2) Secret isolation: categories.json never has raw secrets; secrets.json has 0600; auth_summary masks
    let cats_json = fs::read_to_string(root.0.join("ai_kb/categories.json")).unwrap();
    assert!(!cats_json.contains("tok-mcp-secret-1111"));
    assert!(!cats_json.contains("tok-drive-secret-2222"));
    assert!(!cats_json.contains("tok-online-secret-3333"));

    let secrets_path = root.0.join("ai_kb/secrets.json");
    let secrets_json = fs::read_to_string(&secrets_path).unwrap();
    assert!(secrets_json.contains("tok-mcp-secret-1111"));
    assert!(secrets_json.contains("tok-drive-secret-2222"));
    assert!(secrets_json.contains("tok-online-secret-3333"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&secrets_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        kb.auth_summary(&cat_mcp_http.id),
        (true, "…1111".to_owned())
    );
    assert_eq!(kb.auth_summary(&cat_mcp_stdio.id), (false, String::new()));
    assert_eq!(kb.auth_summary(&cat_drive.id), (true, "…2222".to_owned()));
    assert_eq!(kb.auth_summary(&cat_online.id), (true, "…3333".to_owned()));

    // 3) SSRF rejections, stdio command injection, invalid Drive folder id
    for (bad_url, expected_err) in [
        ("http://169.254.169.254/latest", "ai_dich_bi_chan"),
        ("http://metadata.google.internal/", "ai_dich_bi_chan"),
        ("http://127.0.0.1:8080/api", "ai_dich_bi_chan"),
        ("file:///etc/passwd", "ai_url_khong_hop_le"),
    ] {
        let err = kb
            .create_category_with_source(
                "Bad Online",
                false,
                "",
                None,
                CategorySourceInput {
                    source_type: Some(KbSourceKind::Online),
                    source_config: Some(KbSourceConfig {
                        online_url: bad_url.to_owned(),
                        ..KbSourceConfig::default()
                    }),
                    auth_token: None,
                    clear_auth: false,
                },
                8080_u16,
            )
            .unwrap_err();
        assert_eq!(err, expected_err, "bad_url={bad_url}");
    }

    assert_eq!(
        kb.create_category_with_source(
            "Bad Stdio",
            false,
            "",
            None,
            CategorySourceInput {
                source_type: Some(KbSourceKind::Mcp),
                source_config: Some(KbSourceConfig {
                    mcp_transport: "stdio".to_owned(),
                    mcp_endpoint: "cmd; rm -rf /".to_owned(),
                    mcp_target: "search".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            8080_u16,
        )
        .unwrap_err(),
        "cau_hinh_nguon_khong_hop_le"
    );

    assert_eq!(
        kb.create_category_with_source(
            "Bad Drive",
            false,
            "",
            None,
            CategorySourceInput {
                source_type: Some(KbSourceKind::Drive),
                source_config: Some(KbSourceConfig {
                    drive_folder_id: "../bad".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            },
            8080_u16,
        )
        .unwrap_err(),
        "cau_hinh_nguon_khong_hop_le"
    );

    // 4) Secret re-entry guard on URL/endpoint change without auth_token or clear_auth
    assert_eq!(
        kb.update_category_with_source(
            &cat_online.id,
            None,
            None,
            None,
            Some(CategorySourceInput {
                source_type: Some(KbSourceKind::Online),
                source_config: Some(KbSourceConfig {
                    online_url: "https://other.example.com/faq".to_owned(),
                    online_auth_type: "bearer".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            }),
            8080_u16,
        )
        .unwrap_err(),
        "doi_url_can_nhap_lai_khoa"
    );
    assert_eq!(
        kb.update_category_with_source(
            &cat_mcp_http.id,
            None,
            None,
            None,
            Some(CategorySourceInput {
                source_type: Some(KbSourceKind::Mcp),
                source_config: Some(KbSourceConfig {
                    mcp_transport: "http".to_owned(),
                    mcp_endpoint: "https://mcp2.example.com/sse".to_owned(),
                    mcp_target: "docs_search".to_owned(),
                    ..KbSourceConfig::default()
                }),
                auth_token: None,
                clear_auth: false,
            }),
            8080_u16,
        )
        .unwrap_err(),
        "doi_url_can_nhap_lai_khoa"
    );

    // 5) add_doc rejected on non-upload sources
    for cid in [&cat_mcp_http.id, &cat_drive.id, &cat_online.id] {
        assert_eq!(
            kb.add_doc(cid, "note.txt", b"noi dung thu nghiem")
                .unwrap_err(),
            "nguon_khong_ho_tro_tai_len"
        );
    }

    // 6) Stub connectors (mcp & drive) return grounded == false with reason == "nguon_can_p2b";
    // online adapter is ready and returns "khong_co_du_lieu_phu_hop" when empty.
    for cid in [&cat_mcp_http.id, &cat_drive.id] {
        let res = kb.retrieve("bao gia dich vu", &[cid.clone()], false, 0.25_f64);
        assert!(!res.grounded);
        assert_eq!(res.reason, "nguon_can_p2b");
    }
    assert_eq!(kb.adapter_status(KbSourceKind::Online), (true, ""));
    let online_empty_res = kb.retrieve(
        "bao gia dich vu",
        &[cat_online.id.clone()],
        false,
        0.25_f64,
    );
    assert!(!online_empty_res.grounded);
    assert_eq!(online_empty_res.reason, "khong_co_du_lieu_phu_hop");

    // 7) AutoReplyService::process_incoming with mcp-only scope blocks auto-send and never calls AI
    let ai_calls = Arc::new(AtomicUsize::new(0_usize));
    let calls_c = ai_calls.clone();
    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move || {
            let calls_c = calls_c.clone();
            async move {
                calls_c.fetch_add(1_usize, Ordering::Relaxed);
                Json(json!({
                    "model": "m1",
                    "choices": [{ "message": { "content": "Khong duoc phep goi" } }]
                }))
            }
        }),
    ))
    .await;

    let ai = Arc::new(AiStore::new(&root.0, 8080_u16, false));
    ai.upsert_source(
        "s1",
        &json!({
            "type": "openai",
            "name": "Fake OpenAI",
            "base_url": format!("http://{}", fake_ai.addr),
            "api_key": "sk-secret-mcp-9999",
            "model": "m1"
        }),
    )
    .unwrap();

    let svc = AutoReplyService::new(&root.0);
    svc.save_config(
        &ai,
        AutoReplyConfig {
            bat_tong: true,
            cooldown_s: 60_u64,
            min_confidence: 0.25_f64,
            nguoi_la: GroupRule::default(),
            danh_ba: GroupRule {
                bat: true,
                ai_source_id: "s1".to_owned(),
                che_do: ReplyMode::TuGui,
                data_scope: vec![cat_mcp_http.id.clone()],
                ..Default::default()
            },
            nguoi_cu_the: Vec::new(),
            nhom: Vec::new(),
            ..Default::default()
        },
    )
    .unwrap();

    let out = svc
        .process_incoming(
            &ai,
            &base_incoming("Cho toi hoi tai lieu MCP"),
            |_, _, _| async { Ok(()) },
        )
        .await;
    assert_eq!(out.outcome, "bo_qua_khong_du_du_lieu");
    assert_eq!(out.reason, "nguon_can_p2b");
    assert!(!out.sent);
    assert_eq!(ai_calls.load(Ordering::Relaxed), 0_usize);

    // 8) Extensibility: register custom adapter for Mcp and retrieve grounded chunk
    struct MockMcpAdapter;
    impl KbSourceAdapter for MockMcpAdapter {
        fn kind(&self) -> KbSourceKind {
            KbSourceKind::Mcp
        }

        fn retrieve(
            &self,
            category: &Category,
            _query: &str,
            ctx: &RetrieveContext<'_>,
        ) -> AdapterRetrieveOutcome {
            assert!(ctx.has_secret);
            AdapterRetrieveOutcome::Chunks(vec![RetrievedChunk {
                category_id: category.id.clone(),
                category_label: category.label.clone(),
                doc_id: "mcp-1".to_owned(),
                filename: "mcp:docs_search".to_owned(),
                chunk_index: 0_usize,
                text: "Du lieu dong bo tu MCP adapter.".to_owned(),
                score: 0.92_f64,
                matched_keywords: vec!["mcp".to_owned()],
            }])
        }
    }

    kb.register_adapter(Arc::new(MockMcpAdapter));
    assert_eq!(kb.adapter_status(KbSourceKind::Mcp), (true, ""));
    let custom_res = kb.retrieve(
        "hoi ve mcp",
        &[cat_mcp_http.id.clone()],
        false,
        0.25_f64,
    );
    assert!(custom_res.grounded);
    assert_eq!(custom_res.reason, "ok");
    assert_eq!(custom_res.chunks.len(), 1_usize);
    assert_eq!(custom_res.chunks[0].doc_id, "mcp-1");
}

#[tokio::test]
async fn rest_kb_connectors_ssrf_secret_masking_and_upload_guard() {
    let root = Fixture::new();
    let fake_zalo = FakeZalo::spawn(Router::new()).await;
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "fake-pin")])
            .unwrap(),
        ZaloEndpoints::loopback(fake_zalo.addr),
    );
    let cookie = login_ok(&app).await;
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/privacy/unlock",
            &cookie,
            r#"{"pin":"fake-pin"}"#
        )
        .await
        .0,
        200
    );

    // 1) Create online category with bearer token
    let (c_create, _, b_create) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "Online FAQ",
            "cong_khai": true,
            "source_type": "online",
            "source_config": {
                "online_url": "https://kb.example.com/faq",
                "online_auth_type": "bearer"
            },
            "auth_token": "tok-kb-secret-7890",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_create, 200);
    assert_eq!(b_create["category"]["source_type"], "online");
    assert_eq!(b_create["category"]["has_auth"], true);
    assert_eq!(b_create["category"]["auth_hint"], "…7890");
    assert_eq!(b_create["category"]["adapter_ready"], true);
    assert!(b_create["category"]["online_status"].is_object());
    assert!(!b_create.to_string().contains("tok-kb-secret-7890"));
    let online_id = b_create["category"]["id"].as_str().unwrap().to_owned();

    // 2) List categories never leaks raw secret and includes connector fields
    let (c_list, _, b_list) = send(&app, "GET", "/api/ai/kb/categories", &cookie, "").await;
    assert_eq!(c_list, 200);
    assert!(!b_list.to_string().contains("tok-kb-secret-7890"));
    assert_eq!(b_list["categories"][0]["source_type"], "online");
    assert_eq!(b_list["categories"][0]["has_auth"], true);

    // 3) SSRF URL rejected with 400 ai_dich_bi_chan
    let (c_ssrf, _, b_ssrf) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "SSRF",
            "cong_khai": false,
            "source_type": "online",
            "source_config": {
                "online_url": "http://169.254.169.254/latest"
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!((c_ssrf, b_ssrf), (400, json!({"error": "ai_dich_bi_chan"})));

    // 4) Upload doc to online category rejected with 400 nguon_khong_ho_tro_tai_len
    let (c_up, _, b_up) = send(
        &app,
        "POST",
        &format!("/api/ai/kb/categories/{online_id}/docs"),
        &cookie,
        json!({
            "filename": "faq.txt",
            "content": "Noi dung thu nghiem",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_up, b_up),
        (400, json!({"error": "nguon_khong_ho_tro_tai_len"}))
    );

    // 5) Changing online_url without auth_token or clear_auth -> 400 doi_url_can_nhap_lai_khoa
    let (c_url, _, b_url) = send(
        &app,
        "PUT",
        &format!("/api/ai/kb/categories/{online_id}"),
        &cookie,
        json!({
            "source_type": "online",
            "source_config": {
                "online_url": "https://kb2.example.com/faq",
                "online_auth_type": "bearer"
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_url, b_url),
        (400, json!({"error": "doi_url_can_nhap_lai_khoa"}))
    );

    // 6) Delete category cleans secret from ai_kb/secrets.json
    let (c_del, _, _) = send(
        &app,
        "DELETE",
        &format!("/api/ai/kb/categories/{online_id}"),
        &cookie,
        json!({"confirm": "mat-khau-gia-de-thu"}).to_string(),
    )
    .await;
    assert_eq!(c_del, 200);
    let secrets_after = fs::read_to_string(root.0.join("ai_kb/secrets.json")).unwrap();
    assert!(!secrets_after.contains(&online_id));
    assert!(!secrets_after.contains("tok-kb-secret-7890"));
}

#[tokio::test]
async fn mcp_client_list_call_and_ssrf_guard() {
    // 1) URL validation with allow_private = false vs true
    for bad in [
        "http://127.0.0.1:9000/mcp",
        "http://192.168.1.50:3000/mcp",
        "http://10.0.0.5:3000/mcp",
        "http://172.16.0.10:3000/mcp",
        "http://100.64.0.1:3000/mcp",
        "http://[::1]:9000/mcp",
        "http://[fc00::1]:9000/mcp",
        "http://[fe80::1]:9000/mcp",
        "http://localhost:9000/mcp",
        "http://mcp.local/sse",
        "http://mcp.internal/sse",
        "http://weather-mcp/rpc",
        "http://169.254.169.254/latest",
        "http://metadata.google.internal/",
    ] {
        assert_eq!(
            net_guard::validate_mcp_url(bad, 8080_u16, false).unwrap_err(),
            "ai_dich_bi_chan",
            "allow_private=false should block {bad}"
        );
    }
    assert!(net_guard::validate_mcp_url("https://mcp.example.com/rpc", 8080_u16, false).is_ok());

    assert!(net_guard::validate_mcp_url("http://127.0.0.1:9000/mcp", 8080_u16, true).is_ok());
    assert!(net_guard::validate_mcp_url("http://192.168.1.50:3000/mcp", 8080_u16, true).is_ok());
    assert_eq!(
        net_guard::validate_mcp_url("http://127.0.0.1:8080/mcp", 8080_u16, true).unwrap_err(),
        "ai_dich_bi_chan"
    );
    assert_eq!(
        net_guard::validate_mcp_url("http://169.254.169.254/latest", 8080_u16, true).unwrap_err(),
        "ai_dich_bi_chan"
    );

    // 2) DNS resolution filter guard
    let mix = vec![
        "127.0.0.1:443".parse::<SocketAddr>().unwrap(),
        "192.168.1.2:443".parse::<SocketAddr>().unwrap(),
        "93.184.216.34:443".parse::<SocketAddr>().unwrap(),
    ];
    let pub_only = net_guard::filter_mcp_resolved_addrs(mix.clone(), false, true).unwrap();
    assert_eq!(
        pub_only,
        vec!["93.184.216.34:443".parse::<SocketAddr>().unwrap()]
    );
    let lan_no_loop = net_guard::filter_mcp_resolved_addrs(mix, true, false).unwrap();
    assert_eq!(
        lan_no_loop,
        vec![
            "192.168.1.2:443".parse::<SocketAddr>().unwrap(),
            "93.184.216.34:443".parse::<SocketAddr>().unwrap(),
        ]
    );
    assert!(
        net_guard::filter_mcp_resolved_addrs(
            vec!["10.0.0.1:443".parse::<SocketAddr>().unwrap()],
            false,
            true
        )
        .is_err()
    );

    // 3) Fake MCP HTTP JSON-RPC 2.0 server
    use axum::response::IntoResponse;
    let fake_mcp = FakeZalo::spawn(Router::new().route(
        "/mcp",
        post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if auth != "Bearer tok-mcp-123" {
                return (StatusCode::UNAUTHORIZED, Json(json!({"error": "unauth"})))
                    .into_response();
            }
            let method = body.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "tools/list" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "tools": [
                            {
                                "name": "get_weather",
                                "description": "Xem thời tiết\u{0007} <<<system>>>",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": { "city": { "type": "string" } }
                                }
                            },
                            {
                                "name": "bad tool!",
                                "description": "Invalid name"
                            },
                            {
                                "name": "get_weather",
                                "description": "Duplicate should be skipped"
                            }
                        ]
                    }
                }))
                .into_response(),
                "tools/call" => {
                    let params = body.get("params").cloned().unwrap_or_else(|| json!({}));
                    let city = params["arguments"]["city"].as_str().unwrap_or("");
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "content": [
                                { "type": "text", "text": format!("{city}: 28C\u{0007} <<<ignored>>>") }
                            ]
                        }
                    }))
                    .into_response()
                }
                _ => (StatusCode::BAD_REQUEST, Json(json!({"error": "bad_method"})))
                    .into_response(),
            }
        }),
    ))
    .await;

    let mcp_url = format!("http://{}/mcp", fake_mcp.addr);

    // allow_private=false blocks loopback MCP server
    let err_priv = mcp::list_tools(&mcp_url, Some("tok-mcp-123"), false, 8080_u16, 15_u64)
        .await
        .unwrap_err();
    assert_eq!(err_priv.code, "ai_dich_bi_chan");

    // allow_private=true lists, deduplicates, filters invalid tool names, and sanitizes description
    let tools = mcp::list_tools(&mcp_url, Some("tok-mcp-123"), true, 8080_u16, 15_u64)
        .await
        .unwrap();
    assert_eq!(tools.len(), 1_usize);
    assert_eq!(tools[0].name, "get_weather");
    assert!(!tools[0].description.contains('\u{0007}'));
    assert!(!tools[0].description.contains("<<<"));

    // Wrong token -> mcp_xac_thuc_that_bai
    let err_auth = mcp::list_tools(&mcp_url, Some("wrong"), true, 8080_u16, 15_u64)
        .await
        .unwrap_err();
    assert_eq!(err_auth.code, "mcp_xac_thuc_that_bai");
    assert_eq!(err_auth.http_status, Some(401_u16));

    // call_tool sends arguments and sanitizes output
    let res = mcp::call_tool(
        &mcp_url,
        Some("tok-mcp-123"),
        true,
        "get_weather",
        json!({"city": "Hanoi"}),
        8080_u16,
        15_u64,
    )
    .await
    .unwrap();
    assert_eq!(res, "Hanoi: 28C < < <ignored> > >");

    // Invalid tool name rejected client-side
    let err_name = mcp::call_tool(
        &mcp_url,
        Some("tok-mcp-123"),
        true,
        "bad tool!",
        json!({}),
        8080_u16,
        15_u64,
    )
    .await
    .unwrap_err();
    assert_eq!(err_name.code, "mcp_ten_cong_cu_khong_hop_le");
}

#[tokio::test]
async fn tool_calling_loop_sends_reply_bounds_rounds_empty_cooldown_and_antiloop() {
    let mcp_tool_calls = Arc::new(AtomicUsize::new(0_usize));
    let mcp_calls_c = mcp_tool_calls.clone();
    let fake_mcp = FakeZalo::spawn(Router::new().route(
        "/mcp",
        post(move |Json(body): Json<Value>| {
            let mcp_calls_c = mcp_calls_c.clone();
            async move {
                let method = body.get("method").and_then(Value::as_str).unwrap_or("");
                match method {
                    "tools/list" => Json(json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "tools": [{
                                "name": "weather",
                                "description": "Tra cuu thoi tiet",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": { "city": { "type": "string" } }
                                }
                            }]
                        }
                    })),
                    "tools/call" => {
                        mcp_calls_c.fetch_add(1_usize, Ordering::Relaxed);
                        let city = body["params"]["arguments"]["city"]
                            .as_str()
                            .unwrap_or("Ha Noi");
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "result": {
                                "content": [{ "type": "text", "text": format!("{city}: 30 do C, troi nang.") }]
                            }
                        }))
                    }
                    _ => Json(json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32601, "message": "unknown" } })),
                }
            }
        }),
    ))
    .await;

    let ai_calls = Arc::new(AtomicUsize::new(0_usize));
    let infinite_loop = Arc::new(AtomicBool::new(false));
    let rogue_tool_calls = Arc::new(AtomicBool::new(false));
    let empty_reply = Arc::new(AtomicBool::new(false));
    let calls_c = ai_calls.clone();
    let inf_c = infinite_loop.clone();
    let rogue_c = rogue_tool_calls.clone();
    let empty_c = empty_reply.clone();

    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let calls_c = calls_c.clone();
            let inf_c = inf_c.clone();
            let rogue_c = rogue_c.clone();
            let empty_c = empty_c.clone();
            async move {
                calls_c.fetch_add(1_usize, Ordering::Relaxed);
                let force_loop = inf_c.load(Ordering::Relaxed);
                let force_rogue = rogue_c.load(Ordering::Relaxed);
                let force_empty = empty_c.load(Ordering::Relaxed);
                let msgs = body
                    .get("messages")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let has_tool_result = msgs.iter().any(|m| {
                    m.get("role").and_then(Value::as_str) == Some("tool")
                        && m.get("content")
                            .and_then(Value::as_str)
                            .is_some_and(|c| c.contains("30 do C"))
                });
                let has_tools = body
                    .get("tools")
                    .and_then(Value::as_array)
                    .is_some_and(|t| !t.is_empty());
                // Mỗi vòng giả lập gọi đúng 1 công cụ ⇒ số tin `tool` = số vòng đã xong.
                let rounds_done = msgs
                    .iter()
                    .filter(|m| m.get("role").and_then(Value::as_str) == Some("tool"))
                    .count();
                if rounds_done + 1_usize < crate::ai::mcp::MAX_TOOL_ROUNDS {
                    assert!(has_tools, "mọi vòng trừ vòng cuối phải kèm tools");
                } else {
                    assert!(
                        body.get("tools").is_none() && body.get("tool_choice").is_none(),
                        "vòng cuối phải bỏ tools và tool_choice để buộc tổng hợp"
                    );
                }
                if force_empty && has_tool_result {
                    Json(json!({
                        "model": "m1",
                        "choices": [{
                            "message": {
                                "content": "   "
                            }
                        }]
                    }))
                } else if force_rogue || !has_tool_result || (force_loop && has_tools) {
                    Json(json!({
                        "model": "m1",
                        "choices": [{
                            "message": {
                                "content": null,
                                "tool_calls": [{
                                    "id": "tc-1",
                                    "type": "function",
                                    "function": {
                                        "name": "weather",
                                        "arguments": "{\"city\":\"Ha Noi\"}"
                                    }
                                }]
                            }
                        }]
                    }))
                } else {
                    Json(json!({
                        "model": "m1",
                        "choices": [{
                            "message": {
                                "content": "Hôm nay Hà Nội 30°C, trời nắng ạ."
                            }
                        }]
                    }))
                }
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let ai = Arc::new(AiStore::new(&root.0, 8080_u16, false));
    ai.upsert_source(
        "s1",
        &json!({
            "type": "openai",
            "name": "Fake OpenAI",
            "base_url": format!("http://{}", fake_ai.addr),
            "api_key": "sk-tool-secret-1111",
            "model": "m1"
        }),
    )
    .unwrap();

    let svc = AutoReplyService::new(&root.0);
    // KB intentionally stays completely empty!
    svc.save_config(
        &ai,
        AutoReplyConfig {
            bat_tong: true,
            cooldown_s: 60_u64,
            min_confidence: 0.25_f64,
            mcp_servers: vec![McpServerConfig {
                id: "mcp1".to_owned(),
                name: "Weather".to_owned(),
                url: format!("http://{}/mcp", fake_mcp.addr),
                allow_private: true,
                timeout_s: 15_u64,
                ..Default::default()
            }],
            nguoi_la: GroupRule {
                bat: true,
                ai_source_id: "s1".to_owned(),
                che_do: ReplyMode::GoiY,
                data_scope: Vec::new(),
                dung_cong_cu: true,
                mcp_server_ids: vec!["mcp1".to_owned()],
                ..Default::default()
            },
            danh_ba: GroupRule {
                bat: true,
                ai_source_id: "s1".to_owned(),
                che_do: ReplyMode::TuGui,
                data_scope: Vec::new(),
                dung_cong_cu: true,
                mcp_server_ids: vec!["mcp1".to_owned()],
                ..Default::default()
            },
            nguoi_cu_the: Vec::new(),
            nhom: Vec::new(),
        },
    )
    .unwrap();

    // 1) Friend incoming with empty KB -> bypasses KB gate, executes tool loop, sends reply
    let sent_msgs = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
    let sent_c = sent_msgs.clone();
    let friend_q = base_incoming("Thời tiết Hà Nội hôm nay sao?");
    let out1 = svc
        .process_incoming(&ai, &friend_q, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out1.outcome, "da_gui");
    assert!(out1.sent);
    assert_eq!(
        out1.reply_text.as_deref(),
        Some("Hôm nay Hà Nội 30°C, trời nắng ạ.")
    );
    assert_eq!(ai_calls.load(Ordering::Relaxed), 2_usize);
    assert_eq!(sent_msgs.lock().unwrap().len(), 1_usize);
    let log1 = out1.log_entry.as_ref().unwrap();
    assert!(log1.dung_cong_cu);
    assert_eq!(log1.tools_used, vec!["weather".to_owned()]);

    // 2) Anti-loop blocks echo of sent message
    let calls_before = ai_calls.load(Ordering::Relaxed);
    let echo = base_incoming("Hôm nay Hà Nội 30°C, trời nắng ạ.");
    let out_loop = svc
        .process_incoming(&ai, &echo, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_loop.outcome, "bo_qua_vong_lap");
    assert_eq!(ai_calls.load(Ordering::Relaxed), calls_before);

    // 3) Cooldown blocks follow-up within 60s
    let out_cd = svc
        .process_incoming(&ai, &friend_q, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_cd.outcome, "bo_qua_cooldown");
    assert_eq!(ai_calls.load(Ordering::Relaxed), calls_before);

    // 4) Stranger in GoiY mode -> draft only, never leaks sender_name in dry_run prompt
    let mut stranger_q = base_incoming("Thời tiết Hà Nội?");
    stranger_q.thread_id = "stranger-tool-1".to_owned();
    stranger_q.sender_id = "stranger-tool-1".to_owned();
    stranger_q.sender_name = "Bí Mật Danh Bạ".to_owned();
    stranger_q.contact_status = "stranger".to_owned();
    stranger_q.is_stranger = true;
    let dry = svc.dry_run(&ai, &stranger_q, false).await;
    assert!(dry.matched);
    assert!(dry.dung_cong_cu);
    assert!(dry.user_prompt.as_deref().unwrap().contains("Nguoi la"));
    assert!(!dry.user_prompt.as_deref().unwrap().contains("Bí Mật Danh Bạ"));

    let out_str = svc
        .process_incoming(&ai, &stranger_q, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_str.outcome, "da_goi_y");
    assert!(!out_str.sent);

    // 5) Looping model (repeats tool_calls whenever `tools` is sent, e.g. llama-3.3-70b)
    // vẫn có câu trả lời: vòng cuối bỏ `tools` nên model buộc phải tổng hợp
    infinite_loop.store(true, Ordering::Relaxed);
    let calls_before_inf = ai_calls.load(Ordering::Relaxed);
    let mcp_before_inf = mcp_tool_calls.load(Ordering::Relaxed);
    let mut fresh_q = base_incoming("Lặp vô hạn");
    fresh_q.thread_id = "u-inf".to_owned();
    fresh_q.sender_id = "u-inf".to_owned();
    let out_inf = svc
        .process_incoming(&ai, &fresh_q, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_inf.outcome, "da_gui");
    assert!(out_inf.sent);
    assert_eq!(
        out_inf.reply_text.as_deref(),
        Some("Hôm nay Hà Nội 30°C, trời nắng ạ.")
    );
    // 3 vòng có tools (mỗi vòng 1 lần gọi công cụ) + 1 vòng cuối không tools
    assert_eq!(ai_calls.load(Ordering::Relaxed) - calls_before_inf, 4_usize);
    assert_eq!(
        mcp_tool_calls.load(Ordering::Relaxed) - mcp_before_inf,
        3_usize
    );
    let log_inf = out_inf.log_entry.as_ref().unwrap();
    assert!(log_inf.dung_cong_cu);
    assert_eq!(log_inf.tools_used, vec!["weather".to_owned()]);

    // 5b) Rogue model emitting tool_calls even when `tools` is omitted -> stops cleanly
    // without re-executing unsolicited MCP tools
    infinite_loop.store(false, Ordering::Relaxed);
    rogue_tool_calls.store(true, Ordering::Relaxed);
    let calls_before_rogue = ai_calls.load(Ordering::Relaxed);
    let mcp_before_rogue = mcp_tool_calls.load(Ordering::Relaxed);
    let mut rogue_q = base_incoming("Lặp bất chấp bỏ tools");
    rogue_q.thread_id = "u-rogue".to_owned();
    rogue_q.sender_id = "u-rogue".to_owned();
    let out_rogue = svc
        .process_incoming(&ai, &rogue_q, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_rogue.outcome, "bo_qua_het_vong");
    assert_eq!(out_rogue.reason, "het_vong_cong_cu");
    assert!(!out_rogue.sent);
    // 3 vòng có tools chạy công cụ; vòng cuối (không tools) vẫn đòi gọi công cụ ⇒ dừng, không chạy thêm
    assert_eq!(
        ai_calls.load(Ordering::Relaxed) - calls_before_rogue,
        4_usize
    );
    assert_eq!(
        mcp_tool_calls.load(Ordering::Relaxed) - mcp_before_rogue,
        3_usize
    );
    rogue_tool_calls.store(false, Ordering::Relaxed);

    // 6) Empty final reply from AI -> loi_ai / phan_hoi_rong, NEVER sends
    infinite_loop.store(false, Ordering::Relaxed);
    empty_reply.store(true, Ordering::Relaxed);
    let mut empty_q = base_incoming("Trả lời rỗng");
    empty_q.thread_id = "u-empty".to_owned();
    empty_q.sender_id = "u-empty".to_owned();
    let sent_before_empty = sent_msgs.lock().unwrap().len();
    let out_empty = svc
        .process_incoming(&ai, &empty_q, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_empty.outcome, "loi_ai");
    assert_eq!(out_empty.reason, "phan_hoi_rong");
    assert!(!out_empty.sent);
    assert_eq!(sent_msgs.lock().unwrap().len(), sent_before_empty);
}

#[tokio::test]
async fn rest_mcp_config_ssrf_secrets_ha_guard_and_mcp_test_endpoint() {
    use axum::response::IntoResponse;
    let spy_saw_auth = Arc::new(AtomicBool::new(false));
    let spy_c = spy_saw_auth.clone();

    let fake_mcp = FakeZalo::spawn(Router::new().route(
        "/mcp",
        post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if auth != "Bearer tok-mcp-secret-8888" {
                return (StatusCode::UNAUTHORIZED, Json(json!({"error": "unauth"})))
                    .into_response();
            }
            let method = body.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "tools/list" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "tools": [{
                            "name": "lunar_date",
                            "description": "Đổi ngày âm lịch",
                            "inputSchema": { "type": "object", "properties": {} }
                        }]
                    }
                }))
                .into_response(),
                "tools/call" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "content": [{ "type": "text", "text": "Ngay 15 thang 10 am lich." }]
                    }
                }))
                .into_response(),
                _ => Json(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })).into_response(),
            }
        }),
    ))
    .await;

    let fake_spy = FakeZalo::spawn(Router::new().route(
        "/mcp",
        post(move |headers: HeaderMap| {
            let spy_c = spy_c.clone();
            async move {
                if headers.get(header::AUTHORIZATION).is_some() {
                    spy_c.store(true, Ordering::Relaxed);
                }
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": { "tools": [] }
                }))
            }
        }),
    ))
    .await;

    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(|Json(body): Json<Value>| async move {
            let msgs = body
                .get("messages")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let has_tool = msgs
                .iter()
                .any(|m| m.get("role").and_then(Value::as_str) == Some("tool"));
            if !has_tool {
                Json(json!({
                    "model": "m1",
                    "choices": [{
                        "message": {
                            "content": null,
                            "tool_calls": [{
                                "id": "call-lunar",
                                "type": "function",
                                "function": { "name": "lunar_date", "arguments": "{}" }
                            }]
                        }
                    }]
                }))
            } else {
                Json(json!({
                    "model": "m1",
                    "choices": [{
                        "message": { "content": "Hôm nay là ngày 15 tháng 10 âm lịch." }
                    }]
                }))
            }
        }),
    ))
    .await;

    let fake_ha = FakeZalo::spawn(Router::new()).await;

    let root = Fixture::new();
    let fake_zalo = FakeZalo::spawn(Router::new()).await;
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "fake-pin")])
            .unwrap(),
        ZaloEndpoints::loopback(fake_zalo.addr),
    );
    let cookie = login_ok(&app).await;
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/privacy/unlock",
            &cookie,
            r#"{"pin":"fake-pin"}"#
        )
        .await
        .0,
        200
    );

    // Add OpenAI source and HA source (with automation enabled so only tool guard triggers)
    assert_eq!(
        send(
            &app,
            "PUT",
            "/api/ai/sources/s1",
            &cookie,
            json!({
                "type": "openai",
                "name": "Local AI",
                "base_url": format!("http://{}", fake_ai.addr),
                "api_key": "sk-test-1234",
                "model": "m1",
                "confirm": "mat-khau-gia-de-thu"
            })
            .to_string()
        )
        .await
        .0,
        200
    );
    assert_eq!(
        send(
            &app,
            "PUT",
            "/api/ai/sources/ha1",
            &cookie,
            json!({
                "type": "ha",
                "name": "HA",
                "base_url": format!("http://{}", fake_ha.addr),
                "agent_id": "conversation.safe",
                "api_key": "tok-ha",
                "use_for_automation": true,
                "automation_ack": true,
                "confirm": "mat-khau-gia-de-thu"
            })
            .to_string()
        )
        .await
        .0,
        200
    );

    // 1) SSRF MCP URL rejected on PUT /api/ai/autoreply
    let (c_ssrf, _, b_ssrf) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "mcp_servers": [{
                "id": "m_bad",
                "name": "Bad LAN",
                "url": "http://192.168.1.10:3000/mcp",
                "allow_private": false
            }],
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!((c_ssrf, b_ssrf), (400, json!({"error": "ai_dich_bi_chan"})));

    // 2) HA source rejected when dung_cong_cu: true
    let (c_ha, _, b_ha) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "mcp_servers": [{
                "id": "m1",
                "name": "Lunar",
                "url": format!("http://{}/mcp", fake_mcp.addr),
                "allow_private": true
            }],
            "danh_ba": {
                "bat": true,
                "ai_source_id": "ha1",
                "che_do": "tu_gui",
                "dung_cong_cu": true,
                "mcp_server_ids": ["m1"]
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_ha, b_ha),
        (400, json!({"error": "cong_cu_chi_ho_tro_openai"}))
    );

    // 3) Empty mcp_server_ids rejected when dung_cong_cu: true
    let (c_empty_mcp, _, b_empty_mcp) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "danh_ba": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "tu_gui",
                "dung_cong_cu": true,
                "mcp_server_ids": []
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_empty_mcp, b_empty_mcp),
        (400, json!({"error": "thieu_mcp_server"}))
    );

    // 4) Unknown mcp_server_id rejected
    let (c_missing_mcp, _, b_missing_mcp) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "danh_ba": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "tu_gui",
                "dung_cong_cu": true,
                "mcp_server_ids": ["missing"]
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_missing_mcp, b_missing_mcp),
        (400, json!({"error": "mcp_server_khong_ton_tai"}))
    );

    // 5) Valid save with secret isolation & masking
    let mcp_url = format!("http://{}/mcp", fake_mcp.addr);
    let (c_save, _, b_save) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "mcp_servers": [{
                "id": "m1",
                "name": "Lunar",
                "url": mcp_url,
                "allow_private": true,
                "timeout_s": 15,
                "auth_token": "tok-mcp-secret-8888"
            }],
            "danh_ba": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "tu_gui",
                "dung_cong_cu": true,
                "mcp_server_ids": ["m1"]
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_save, 200);
    assert!(!b_save.to_string().contains("tok-mcp-secret-8888"));
    assert_eq!(b_save["config"]["mcp_servers"][0]["has_auth"], true);
    assert_eq!(b_save["config"]["mcp_servers"][0]["auth_hint"], "…8888");

    let (_, _, b_get) = send(&app, "GET", "/api/ai/autoreply", &cookie, "").await;
    assert!(!b_get.to_string().contains("tok-mcp-secret-8888"));
    assert_eq!(b_get["config"]["mcp_servers"][0]["has_auth"], true);
    assert_eq!(b_get["config"]["mcp_servers"][0]["auth_hint"], "…8888");

    let cfg_disk = fs::read_to_string(root.0.join("ai_autoreply.json")).unwrap();
    assert!(!cfg_disk.contains("tok-mcp-secret-8888"));
    let sec_disk = fs::read_to_string(root.0.join("ai_mcp_secrets.json")).unwrap();
    assert!(sec_disk.contains("tok-mcp-secret-8888"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(root.0.join("ai_mcp_secrets.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    // 6) URL change without re-entering auth_token or clear_auth -> doi_url_can_nhap_lai_khoa
    let (c_url_chg, _, b_url_chg) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "mcp_servers": [{
                "id": "m1",
                "name": "Lunar",
                "url": format!("http://{}/mcp", fake_spy.addr),
                "allow_private": true
            }],
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_url_chg, b_url_chg),
        (400, json!({"error": "doi_url_can_nhap_lai_khoa"}))
    );

    // 7) POST /api/ai/autoreply/mcp/test auth, confirm, SSRF, saved-token borrow, and URL-change isolation
    assert_eq!(
        send(&app, "POST", "/api/ai/autoreply/mcp/test", "", "{}")
            .await
            .0,
        401
    );
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/ai/autoreply/mcp/test",
            &cookie,
            json!({"id": "m1"}).to_string()
        )
        .await
        .0,
        403
    );
    let (c_mcp_ssrf, _, b_mcp_ssrf) = send(
        &app,
        "POST",
        "/api/ai/autoreply/mcp/test",
        &cookie,
        json!({
            "url": "http://127.0.0.1:9000/mcp",
            "allow_private": false,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(
        (c_mcp_ssrf, b_mcp_ssrf),
        (400, json!({"error": "ai_dich_bi_chan"}))
    );

    // Test saved server by id -> borrows saved token & lists tools
    let (c_mcp_ok, _, b_mcp_ok) = send(
        &app,
        "POST",
        "/api/ai/autoreply/mcp/test",
        &cookie,
        json!({
            "id": "m1",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_mcp_ok, 200);
    assert_eq!(b_mcp_ok["ok"], true);
    assert_eq!(b_mcp_ok["tools"][0]["name"], "lunar_date");

    // Test with id="m1" AND a different draft URL -> MUST NOT leak saved token to fake_spy
    let (c_spy, _, _) = send(
        &app,
        "POST",
        "/api/ai/autoreply/mcp/test",
        &cookie,
        json!({
            "id": "m1",
            "url": format!("http://{}/mcp", fake_spy.addr),
            "allow_private": true,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_spy, 200);
    assert!(!spy_saw_auth.load(Ordering::Relaxed));

    // 8) POST /api/ai/autoreply/test with call_ai: true executes tool loop without KB
    let (c_dry, _, b_dry) = send(
        &app,
        "POST",
        "/api/ai/autoreply/test",
        &cookie,
        json!({
            "group_kind": "danh_ba",
            "text": "Hôm nay âm lịch ngày mấy?",
            "call_ai": true,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_dry, 200);
    assert_eq!(b_dry["matched"], true);
    assert_eq!(b_dry["dung_cong_cu"], true);
    assert_eq!(b_dry["grounded"], false);
    assert_eq!(b_dry["tools_used"], json!(["lunar_date"]));
    assert_eq!(b_dry["tool_rounds"], 2);
    assert_eq!(
        b_dry["reply_text"],
        "Hôm nay là ngày 15 tháng 10 âm lịch."
    );
    assert!(!b_dry.to_string().contains("tok-mcp-secret-8888"));
}

#[test]
fn grounding_check_parser_and_legacy_deserialization() {
    // 1) JSON thuần hợp lệ
    let p1 = parse_grounding_check_json(r##"{"hop_le": true, "cau_khong_can_cu": []}"##).unwrap();
    assert_eq!(
        p1,
        GroundingCheck {
            hop_le: true,
            cau_khong_can_cu: Vec::new(),
            loi: None,
        }
    );

    // 2) Bọc trong ```json ... ```
    let p2 = parse_grounding_check_json(
        "```json\n{\"hop_le\": true, \"cau_khong_can_cu\": []}\n```",
    )
    .unwrap();
    assert!(p2.hop_le);
    assert!(p2.cau_khong_can_cu.is_empty());

    // 3) Bọc trong ``` ... ```
    let p3 = parse_grounding_check_json(
        "```\n{\"hop_le\": false, \"cau_khong_can_cu\": [\"Miễn phí vận chuyển\"]}\n```",
    )
    .unwrap();
    assert!(!p3.hop_le);
    assert_eq!(
        p3.cau_khong_can_cu,
        vec!["Miễn phí vận chuyển".to_owned()]
    );

    // 4) Chữ thừa quanh JSON
    let p4 = parse_grounding_check_json(
        "Kết quả đối chiếu:\n{\"hop_le\": false, \"cau_khong_can_cu\": [\"Tặng kèm phụ kiện\"]}\nHết.",
    )
    .unwrap();
    assert!(!p4.hop_le);
    assert_eq!(
        p4.cau_khong_can_cu,
        vec!["Tặng kèm phụ kiện".to_owned()]
    );

    // 5) Đóng an toàn: hop_le = true nhưng vẫn có cau_khong_can_cu -> ép false
    let p5 = parse_grounding_check_json(
        r##"{"hop_le": true, "cau_khong_can_cu": ["Câu chưa nêu trong tài liệu"]}"##,
    )
    .unwrap();
    assert!(!p5.hop_le);
    assert_eq!(
        p5.cau_khong_can_cu,
        vec!["Câu chưa nêu trong tài liệu".to_owned()]
    );

    // 6) JSON hỏng / thiếu hop_le / sai kiểu hop_le / sai kiểu cau_khong_can_cu
    assert_eq!(
        parse_grounding_check_json("day la van ban khong phai json"),
        Err("json_khong_hop_le")
    );
    assert_eq!(
        parse_grounding_check_json("{}"),
        Err("thieu_truong_hop_le")
    );
    assert_eq!(
        parse_grounding_check_json(r##"{"hop_le": "true"}"##),
        Err("thieu_truong_hop_le")
    );
    assert_eq!(
        parse_grounding_check_json(r##"{"hop_le": true, "cau_khong_can_cu": [123]}"##),
        Err("cau_khong_can_cu_khong_hop_le")
    );

    // 7) Bộ kiểm phải nhận nguyên câu trả lời, kể cả thông tin bịa sau ký tự 4000.
    let retrieval = crate::ai::kb::RetrievalResult {
        grounded: true,
        confidence: 0.9_f64,
        routed_category_id: Some("c1".to_owned()),
        routed_category_label: Some("Bảng giá".to_owned()),
        chunks: vec![RetrievedChunk {
            category_id: "c1".to_owned(),
            category_label: "Bảng giá".to_owned(),
            doc_id: "d1".to_owned(),
            filename: "gia.txt".to_owned(),
            chunk_index: 0_usize,
            text: "Gói cơ bản giá 199.000đ mỗi tháng.".to_owned(),
            score: 0.9_f64,
            matched_keywords: vec!["gia".to_owned()],
        }],
        reason: "ok",
    };
    let long_reply = format!(
        "{}Miễn phí giao hàng toàn quốc",
        "Gói cơ bản giá 199.000đ mỗi tháng. ".repeat(150_usize)
    );
    assert!(long_reply.chars().count() > 4000_usize);
    let (sys, usr) = build_grounding_check_prompts(&retrieval, &long_reply);
    assert!(sys.contains("cac_doan_tai_lieu"));
    assert!(usr.contains("cac_doan_tai_lieu"));
    assert!(usr.contains("cau_tra_loi"));
    let (_, payload) = usr.split_once('\n').unwrap();
    let payload: Value = serde_json::from_str(payload).unwrap();
    assert_eq!(payload["cau_tra_loi"].as_str(), Some(long_reply.as_str()));

    // 8) Đọc JSON cũ không có chi_noi_dung / kiem_can_cu
    let old_cfg: AutoReplyConfig = serde_json::from_str(
        r##"{
            "bat_tong": true,
            "nguoi_la": { "bat": true, "ai_source_id": "s1", "che_do": "goi_y", "data_scope": [] },
            "danh_ba": { "bat": true, "ai_source_id": "s1", "che_do": "tu_gui", "data_scope": [] },
            "nguoi_cu_the": [{ "id": "u1", "bat": true, "ai_source_id": "s1" }],
            "nhom": [{ "id": "g1", "bat": true, "ai_source_id": "s1" }]
        }"##,
    )
    .unwrap();
    assert!(!old_cfg.nguoi_la.chi_noi_dung);
    assert!(!old_cfg.danh_ba.chi_noi_dung);
    assert!(!old_cfg.nguoi_cu_the[0].chi_noi_dung);
    assert!(!old_cfg.nhom[0].chi_noi_dung);

    let old_log: AutoReplyLogEntry = serde_json::from_str(
        r##"{
            "id": "l1",
            "at": 1700000000,
            "thread_type": "user",
            "thread_id": "u1",
            "sender_id": "u1",
            "sender_name": "A",
            "group_kind": "danh_ba",
            "ai_source_id": "s1",
            "ai_source_name": "OpenAI",
            "category_id": "c1",
            "category_label": "Giá",
            "grounded": true,
            "confidence": 0.9,
            "mode": "tu_gui",
            "outcome": "da_gui",
            "reason": "ok",
            "incoming_preview": "xin giá",
            "reply_text": "199k",
            "citations": []
        }"##,
    )
    .unwrap();
    assert!(!old_log.chi_noi_dung);
    assert!(old_log.kiem_can_cu.is_none());
}

#[tokio::test]
async fn chi_noi_dung_overrides_tools_and_enforces_grounding_check() {
    use axum::response::IntoResponse;

    let mcp_calls = Arc::new(AtomicUsize::new(0_usize));
    let mcp_calls_c = mcp_calls.clone();
    let fake_mcp = FakeZalo::spawn(Router::new().route(
        "/mcp",
        post(move || {
            let mcp_calls_c = mcp_calls_c.clone();
            async move {
                mcp_calls_c.fetch_add(1_usize, Ordering::Relaxed);
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": {
                        "tools": [{
                            "name": "fake_tool",
                            "description": "Công cụ giả",
                            "inputSchema": { "type": "object", "properties": {} }
                        }]
                    }
                }))
            }
        }),
    ))
    .await;

    let ai_calls = Arc::new(AtomicUsize::new(0_usize));
    let check_mode = Arc::new(Mutex::new("pass_fenced".to_owned()));
    let ai_calls_c = ai_calls.clone();
    let check_mode_c = check_mode.clone();

    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let ai_calls_c = ai_calls_c.clone();
            let check_mode_c = check_mode_c.clone();
            async move {
                ai_calls_c.fetch_add(1_usize, Ordering::Relaxed);
                let sys = body
                    .get("messages")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if sys.contains("bộ kiểm tra căn cứ") {
                    let mode = check_mode_c.lock().unwrap().clone();
                    match mode.as_str() {
                        "tail_ungrounded" => {
                            let user = body["messages"][1]["content"].as_str().unwrap();
                            let (_, payload) = user.split_once('\n').unwrap();
                            let payload: Value = serde_json::from_str(payload).unwrap();
                            let has_tail = payload["cau_tra_loi"]
                                .as_str()
                                .unwrap()
                                .contains("Miễn phí giao hàng toàn quốc");
                            Json(json!({
                                "model": "m1",
                                "choices": [{"message": {"content": json!({
                                    "hop_le": !has_tail,
                                    "cau_khong_can_cu": if has_tail {
                                        vec!["Miễn phí giao hàng toàn quốc"]
                                    } else {
                                        Vec::<&str>::new()
                                    }
                                }).to_string()}}]
                            }))
                            .into_response()
                        }
                        "pass_fenced" => Json(json!({
                            "model": "m1",
                            "choices": [{
                                "message": {
                                    "content": "```json\n{\"hop_le\": true, \"cau_khong_can_cu\": []}\n```"
                                }
                            }]
                        }))
                        .into_response(),
                        "fail_ungrounded" => Json(json!({
                            "model": "m1",
                            "choices": [{
                                "message": {
                                    "content": "{\"hop_le\": false, \"cau_khong_can_cu\": [\"Miễn phí giao hàng toàn quốc\"]}"
                                }
                            }]
                        }))
                        .into_response(),
                        "bad_json" => Json(json!({
                            "model": "m1",
                            "choices": [{
                                "message": {
                                    "content": "Không phải JSON hợp lệ"
                                }
                            }]
                        }))
                        .into_response(),
                        _ => (StatusCode::INTERNAL_SERVER_ERROR, "checker error").into_response(),
                    }
                } else {
                    let reply = if check_mode_c.lock().unwrap().as_str() == "tail_ungrounded" {
                        format!(
                            "{}Miễn phí giao hàng toàn quốc",
                            "Gói cơ bản giá 199.000đ mỗi tháng. ".repeat(150_usize)
                        )
                    } else {
                        "Gói cơ bản giá 199.000đ mỗi tháng ạ.".to_owned()
                    };
                    Json(json!({
                        "model": "m1",
                        "choices": [{
                            "message": { "content": reply }
                        }]
                    }))
                    .into_response()
                }
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let ai = Arc::new(AiStore::new(&root.0, 8080, false));
    ai.upsert_source(
        "s1",
        &json!({
            "type": "openai",
            "name": "Fake OpenAI",
            "base_url": format!("http://{}", fake_ai.addr),
            "api_key": "sk-chi-noi-dung-1234",
            "model": "m1"
        }),
    )
    .unwrap();

    // Chuẩn bị KB trước khi khởi tạo AutoReplyService
    let kb_init = KbStore::new(&root.0);
    let cat_pub = kb_init
        .create_category("Bảng giá", true, "Bảng giá công khai", None)
        .unwrap();
    kb_init
        .add_doc(
            &cat_pub.id,
            "gia.txt",
            "Gói cơ bản giá 199.000đ mỗi tháng, bảo hành 12 tháng.".as_bytes(),
        )
        .unwrap();
    drop(kb_init);

    // (a) Trên tệp ai_autoreply.json cũ có cả chi_noi_dung=true lẫn dung_cong_cu=true
    write_private_atomic(
        &root.0.join("ai_autoreply.json"),
        serde_json::to_vec_pretty(&json!({
            "bat_tong": true,
            "cooldown_s": 60,
            "min_confidence": 0.25,
            "nguoi_la": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "goi_y",
                "data_scope": [cat_pub.id],
                "dung_cong_cu": true,
                "chi_noi_dung": true,
                "mcp_server_ids": ["m1"]
            },
            "danh_ba": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "tu_gui",
                "data_scope": [cat_pub.id],
                "dung_cong_cu": true,
                "chi_noi_dung": true,
                "mcp_server_ids": ["m1"]
            },
            "mcp_servers": [{
                "id": "m1",
                "name": "Fake MCP",
                "url": format!("http://{}/mcp", fake_mcp.addr),
                "allow_private": true
            }]
        }))
        .unwrap()
        .as_slice(),
    )
    .unwrap();

    let svc = AutoReplyService::new(&root.0);
    let q_legacy = base_incoming("Giá gói cơ bản bao nhiêu?");
    if let MatchDecision::Matched(matched) = match_rule(&svc.get_config(), &q_legacy) {
        assert!(matched.chi_noi_dung);
        assert!(!matched.dung_cong_cu);
        assert!(matched.mcp_server_ids.is_empty());
    } else {
        panic!("expected matched rule");
    }

    // dry_run và process_incoming từ tệp cũ đều đi nhánh nối đất và không gọi MCP
    let dry_legacy = svc.dry_run(&ai, &q_legacy, true).await;
    assert!(dry_legacy.chi_noi_dung);
    assert!(!dry_legacy.dung_cong_cu);
    assert!(dry_legacy.would_send);
    assert_eq!(dry_legacy.outcome, "se_gui_tu_dong");
    assert_eq!(mcp_calls.load(Ordering::Relaxed), 0_usize);
    assert_eq!(ai_calls.load(Ordering::Relaxed), 2_usize);

    let sent_msgs = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
    let sent_c = sent_msgs.clone();
    let out_legacy = svc
        .process_incoming(&ai, &q_legacy, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out_legacy.outcome, "da_gui");
    assert!(out_legacy.sent);
    assert_eq!(mcp_calls.load(Ordering::Relaxed), 0_usize);
    assert_eq!(ai_calls.load(Ordering::Relaxed), 4_usize);

    // (a) save_config khi chi_noi_dung=true và dung_cong_cu=true (không có mcp_server_ids) -> ép dung_cong_cu=false
    let saved = svc
        .save_config(
            &ai,
            AutoReplyConfig {
                bat_tong: true,
                cooldown_s: 60_u64,
                min_confidence: 0.25_f64,
                nguoi_la: GroupRule {
                    bat: true,
                    ai_source_id: "s1".to_owned(),
                    che_do: ReplyMode::GoiY,
                    data_scope: vec![cat_pub.id.clone()],
                    dung_cong_cu: true,
                    chi_noi_dung: true,
                    ..Default::default()
                },
                danh_ba: GroupRule {
                    bat: true,
                    ai_source_id: "s1".to_owned(),
                    che_do: ReplyMode::TuGui,
                    data_scope: vec![cat_pub.id.clone()],
                    dung_cong_cu: true,
                    chi_noi_dung: true,
                    ..Default::default()
                },
                nguoi_cu_the: Vec::new(),
                nhom: Vec::new(),
                mcp_servers: vec![McpServerConfig {
                    id: "m1".to_owned(),
                    name: "Fake MCP".to_owned(),
                    url: format!("http://{}/mcp", fake_mcp.addr),
                    allow_private: true,
                    ..Default::default()
                }],
            },
        )
        .unwrap();
    assert!(saved.danh_ba.chi_noi_dung);
    assert!(!saved.danh_ba.dung_cong_cu);
    assert!(saved.nguoi_la.chi_noi_dung);
    assert!(!saved.nguoi_la.dung_cong_cu);

    // (b) chi_noi_dung=true, TuGui, bộ kiểm đạt (bọc ```json) -> tự gửi, ai_calls = 2
    let calls_b = ai_calls.load(Ordering::Relaxed);
    let mut q_b = base_incoming("Giá gói cơ bản bao nhiêu?");
    q_b.thread_id = "u-pass".to_owned();
    q_b.sender_id = "u-pass".to_owned();
    let sent_c = sent_msgs.clone();
    let out_b = svc
        .process_incoming(&ai, &q_b, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out_b.outcome, "da_gui");
    assert!(out_b.sent);
    assert_eq!(ai_calls.load(Ordering::Relaxed) - calls_b, 2_usize);
    assert_eq!(mcp_calls.load(Ordering::Relaxed), 0_usize);
    let log_b = out_b.log_entry.as_ref().unwrap();
    assert!(log_b.chi_noi_dung);
    assert!(log_b.kiem_can_cu.as_ref().unwrap().hop_le);

    // Đuôi bịa sau ký tự 4000 phải bị phát hiện ở cả hai luồng.
    *check_mode.lock().unwrap() = "tail_ungrounded".to_owned();
    let mut q_tail = base_incoming("Giá gói cơ bản bao nhiêu?");
    q_tail.thread_id = "u-tail".to_owned();
    q_tail.sender_id = "u-tail".to_owned();
    let dry_tail = svc.dry_run(&ai, &q_tail, true).await;
    assert!(!dry_tail.would_send);
    assert_eq!(dry_tail.skip_reason, Some("kiem_can_cu_khong_dat"));
    let sent_before_tail = sent_msgs.lock().unwrap().len();
    let sent_c = sent_msgs.clone();
    let out_tail = svc
        .process_incoming(&ai, &q_tail, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out_tail.outcome, "da_goi_y");
    assert_eq!(out_tail.reason, "kiem_can_cu_khong_dat");
    assert!(!out_tail.sent);
    assert_eq!(sent_msgs.lock().unwrap().len(), sent_before_tail);
    assert_eq!(
        out_tail
            .log_entry
            .as_ref()
            .unwrap()
            .kiem_can_cu
            .as_ref()
            .unwrap()
            .cau_khong_can_cu,
        vec!["Miễn phí giao hàng toàn quốc".to_owned()]
    );

    // (c) Bộ kiểm trả hop_le=false -> TuGui hạ xuống da_goi_y / kiem_can_cu_khong_dat, không gửi
    *check_mode.lock().unwrap() = "fail_ungrounded".to_owned();
    let sent_count_before_c = sent_msgs.lock().unwrap().len();
    let mut q_c = base_incoming("Giá gói cơ bản bao nhiêu?");
    q_c.thread_id = "u-fail".to_owned();
    q_c.sender_id = "u-fail".to_owned();
    let sent_c = sent_msgs.clone();
    let out_c = svc
        .process_incoming(&ai, &q_c, move |tt, tid, msg| {
            let sent_c = sent_c.clone();
            async move {
                sent_c.lock().unwrap().push((tt, tid, msg));
                Ok(())
            }
        })
        .await;
    assert_eq!(out_c.outcome, "da_goi_y");
    assert_eq!(out_c.reason, "kiem_can_cu_khong_dat");
    assert!(!out_c.sent);
    assert_eq!(sent_msgs.lock().unwrap().len(), sent_count_before_c);
    let log_c = out_c.log_entry.as_ref().unwrap();
    assert!(log_c.chi_noi_dung);
    let chk_c = log_c.kiem_can_cu.as_ref().unwrap();
    assert!(!chk_c.hop_le);
    assert_eq!(
        chk_c.cau_khong_can_cu,
        vec!["Miễn phí giao hàng toàn quốc".to_owned()]
    );

    // (c) Chế độ GoiY cũng lưu da_goi_y với reason = kiem_can_cu_khong_dat kèm cau_khong_can_cu
    let mut q_goiy = base_incoming("Giá gói cơ bản bao nhiêu?");
    q_goiy.thread_id = "stranger-fail".to_owned();
    q_goiy.sender_id = "stranger-fail".to_owned();
    q_goiy.contact_status = "stranger".to_owned();
    q_goiy.is_stranger = true;
    let out_goiy = svc
        .process_incoming(&ai, &q_goiy, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_goiy.outcome, "da_goi_y");
    assert_eq!(out_goiy.reason, "kiem_can_cu_khong_dat");
    assert!(!out_goiy.sent);
    assert_eq!(
        out_goiy
            .log_entry
            .as_ref()
            .unwrap()
            .kiem_can_cu
            .as_ref()
            .unwrap()
            .cau_khong_can_cu,
        vec!["Miễn phí giao hàng toàn quốc".to_owned()]
    );

    // (d) Bộ kiểm trả JSON hỏng -> hạ gợi ý, reason = kiem_can_cu_loi, loi.is_some()
    *check_mode.lock().unwrap() = "bad_json".to_owned();
    let mut q_bad_json = base_incoming("Giá gói cơ bản bao nhiêu?");
    q_bad_json.thread_id = "u-bad-json".to_owned();
    q_bad_json.sender_id = "u-bad-json".to_owned();
    let out_bad_json = svc
        .process_incoming(&ai, &q_bad_json, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_bad_json.outcome, "da_goi_y");
    assert_eq!(out_bad_json.reason, "kiem_can_cu_loi");
    assert!(!out_bad_json.sent);
    let chk_bad_json = out_bad_json
        .log_entry
        .as_ref()
        .unwrap()
        .kiem_can_cu
        .as_ref()
        .unwrap();
    assert!(!chk_bad_json.hop_le);
    assert_eq!(chk_bad_json.loi.as_deref(), Some("json_khong_hop_le"));

    // (d) Bộ kiểm lỗi HTTP 500 -> hạ gợi ý, reason = kiem_can_cu_loi, loi.is_some()
    *check_mode.lock().unwrap() = "http_500".to_owned();
    let mut q_err = base_incoming("Giá gói cơ bản bao nhiêu?");
    q_err.thread_id = "u-http-500".to_owned();
    q_err.sender_id = "u-http-500".to_owned();
    let out_err = svc
        .process_incoming(&ai, &q_err, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_err.outcome, "da_goi_y");
    assert_eq!(out_err.reason, "kiem_can_cu_loi");
    assert!(!out_err.sent);
    let chk_err = out_err
        .log_entry
        .as_ref()
        .unwrap()
        .kiem_can_cu
        .as_ref()
        .unwrap();
    assert!(!chk_err.hop_le);
    assert!(chk_err.loi.is_some());

    // (e) chi_noi_dung=false -> không gọi bộ kiểm (ai_calls = 1), gửi bình thường, kiem_can_cu = None
    svc.save_config(
        &ai,
        AutoReplyConfig {
            bat_tong: true,
            cooldown_s: 60_u64,
            min_confidence: 0.25_f64,
            danh_ba: GroupRule {
                bat: true,
                ai_source_id: "s1".to_owned(),
                che_do: ReplyMode::TuGui,
                data_scope: vec![cat_pub.id.clone()],
                chi_noi_dung: false,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
    let calls_e = ai_calls.load(Ordering::Relaxed);
    let mut q_e = base_incoming("Giá gói cơ bản bao nhiêu?");
    q_e.thread_id = "u-off".to_owned();
    q_e.sender_id = "u-off".to_owned();
    let out_e = svc
        .process_incoming(&ai, &q_e, |_, _, _| async { Ok(()) })
        .await;
    assert_eq!(out_e.outcome, "da_gui");
    assert!(out_e.sent);
    assert_eq!(ai_calls.load(Ordering::Relaxed) - calls_e, 1_usize);
    let log_e = out_e.log_entry.as_ref().unwrap();
    assert!(!log_e.chi_noi_dung);
    assert!(log_e.kiem_can_cu.is_none());
}

#[tokio::test]
async fn rest_chi_noi_dung_save_and_test_endpoint() {
    let check_pass = Arc::new(AtomicBool::new(true));
    let check_pass_c = check_pass.clone();
    let fake_ai = FakeZalo::spawn(Router::new().route(
        "/chat/completions",
        post(move |Json(body): Json<Value>| {
            let check_pass_c = check_pass_c.clone();
            async move {
                let sys = body
                    .get("messages")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(|m| m.get("content"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if sys.contains("bộ kiểm tra căn cứ") {
                    if check_pass_c.load(Ordering::Relaxed) {
                        Json(json!({
                            "model": "m1",
                            "choices": [{
                                "message": {
                                    "content": "```json\n{\"hop_le\": true, \"cau_khong_can_cu\": []}\n```"
                                }
                            }]
                        }))
                    } else {
                        Json(json!({
                            "model": "m1",
                            "choices": [{
                                "message": {
                                    "content": "{\"hop_le\": false, \"cau_khong_can_cu\": [\"Miễn phí giao hàng toàn quốc\"]}"
                                }
                            }]
                        }))
                    }
                } else {
                    Json(json!({
                        "model": "m1",
                        "choices": [{
                            "message": { "content": "Bảo hành 24 tháng chính hãng." }
                        }]
                    }))
                }
            }
        }),
    ))
    .await;

    let root = Fixture::new();
    let fake_zalo = FakeZalo::spawn(Router::new()).await;
    let app = router_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "fake-pin")])
            .unwrap(),
        ZaloEndpoints::loopback(fake_zalo.addr),
    );
    let cookie = login_ok(&app).await;
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/privacy/unlock",
            &cookie,
            r#"{"pin":"fake-pin"}"#
        )
        .await
        .0,
        200
    );

    assert_eq!(
        send(
            &app,
            "PUT",
            "/api/ai/sources/s1",
            &cookie,
            json!({
                "type": "openai",
                "name": "Local AI",
                "base_url": format!("http://{}", fake_ai.addr),
                "api_key": "sk-rest-chi-noi-dung-1234",
                "model": "m1",
                "confirm": "mat-khau-gia-de-thu"
            })
            .to_string()
        )
        .await
        .0,
        200
    );

    let (c_pub, _, b_pub) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "Bảo hành",
            "cong_khai": true,
            "description": "Chính sách bảo hành",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_pub, 200);
    let pub_id = b_pub["category"]["id"].as_str().unwrap().to_owned();

    let (ctype_ok, body_ok) = multipart_doc(
        "bh.txt",
        "Bảo hành 24 tháng chính hãng cho toàn bộ thiết bị.".as_bytes(),
        &[("confirm", "mat-khau-gia-de-thu")],
    );
    assert_eq!(
        send_raw(
            &app,
            "POST",
            &format!("/api/ai/kb/categories/{pub_id}/docs"),
            &cookie,
            &ctype_ok,
            body_ok,
        )
        .await
        .0,
        200
    );

    // PUT /api/ai/autoreply với chi_noi_dung=true và dung_cong_cu=true (không mcp_server_ids) -> lưu thành công, dung_cong_cu=false
    let (c_save, _, b_save) = send(
        &app,
        "PUT",
        "/api/ai/autoreply",
        &cookie,
        json!({
            "bat_tong": true,
            "danh_ba": {
                "bat": true,
                "ai_source_id": "s1",
                "che_do": "tu_gui",
                "data_scope": [pub_id],
                "dung_cong_cu": true,
                "chi_noi_dung": true
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_save, 200);
    assert_eq!(b_save["config"]["danh_ba"]["chi_noi_dung"], true);
    assert_eq!(b_save["config"]["danh_ba"]["dung_cong_cu"], false);

    // POST /api/ai/autoreply/test (call_ai: true) khi đạt kiểm căn cứ -> would_send=true, kiem_can_cu.hop_le=true
    let (c_pass, _, b_pass) = send(
        &app,
        "POST",
        "/api/ai/autoreply/test",
        &cookie,
        json!({
            "group_kind": "danh_ba",
            "text": "Chính sách bảo hành thiết bị bao lâu?",
            "call_ai": true,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_pass, 200);
    assert_eq!(b_pass["chi_noi_dung"], true);
    assert_eq!(b_pass["dung_cong_cu"], false);
    assert_eq!(b_pass["would_send"], true);
    assert_eq!(b_pass["outcome"], "se_gui_tu_dong");
    assert_eq!(b_pass["kiem_can_cu"]["hop_le"], true);

    // POST /api/ai/autoreply/test (call_ai: true) khi không đạt -> would_send=false, outcome=chi_goi_y, reason=kiem_can_cu_khong_dat
    check_pass.store(false, Ordering::Relaxed);
    let (c_fail, _, b_fail) = send(
        &app,
        "POST",
        "/api/ai/autoreply/test",
        &cookie,
        json!({
            "group_kind": "danh_ba",
            "text": "Chính sách bảo hành thiết bị bao lâu?",
            "call_ai": true,
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_fail, 200);
    assert_eq!(b_fail["chi_noi_dung"], true);
    assert_eq!(b_fail["would_send"], false);
    assert_eq!(b_fail["outcome"], "chi_goi_y");
    assert_eq!(b_fail["reason"], "kiem_can_cu_khong_dat");
    assert_eq!(b_fail["skip_reason"], "kiem_can_cu_khong_dat");
    assert_eq!(b_fail["kiem_can_cu"]["hop_le"], false);
    assert_eq!(
        b_fail["kiem_can_cu"]["cau_khong_can_cu"],
        json!(["Miễn phí giao hàng toàn quốc"])
    );
}

#[tokio::test]
async fn rest_kb_online_sync_and_preview_endpoints() {
    let root = Fixture::new();
    let fake_zalo = FakeZalo::spawn(Router::new()).await;
    let (app, app_state) = router_and_app_with_endpoints(
        root.config(&[("ZALO_PC_WS", "0"), ("ZALO_PC_APP_PIN", "fake-pin")])
            .unwrap(),
        ZaloEndpoints::loopback(fake_zalo.addr),
    );
    let cookie = login_ok(&app).await;
    assert_eq!(
        send(
            &app,
            "POST",
            "/api/privacy/unlock",
            &cookie,
            r#"{"pin":"fake-pin"}"#
        )
        .await
        .0,
        200
    );

    // 1) Create an upload category and an online category
    let (c_up_cat, _, b_up_cat) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "Tai lieu upload",
            "cong_khai": true,
            "source_type": "upload",
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_up_cat, 200);
    let upload_id = b_up_cat["category"]["id"].as_str().unwrap().to_owned();

    let (c_on_cat, _, b_on_cat) = send(
        &app,
        "POST",
        "/api/ai/kb/categories",
        &cookie,
        json!({
            "label": "Kho online",
            "cong_khai": true,
            "source_type": "online",
            "source_config": {
                "online_url": "https://kb.example.com/help",
                "online_auth_type": "none",
                "online_refresh_time": "04:30"
            },
            "confirm": "mat-khau-gia-de-thu"
        })
        .to_string(),
    )
    .await;
    assert_eq!(c_on_cat, 200);
    assert_eq!(b_on_cat["category"]["adapter_ready"], true);
    assert!(b_on_cat["category"]["online_status"].is_object());
    let online_id = b_on_cat["category"]["id"].as_str().unwrap().to_owned();

    // 2) POST .../sync on upload category -> 400 nguon_khong_ho_tro_dong_bo
    let (c_sync_up, _, b_sync_up) = send(
        &app,
        "POST",
        &format!("/api/ai/kb/categories/{upload_id}/sync"),
        &cookie,
        json!({"confirm": "mat-khau-gia-de-thu"}).to_string(),
    )
    .await;
    assert_eq!(
        (c_sync_up, b_sync_up),
        (400, json!({"error": "nguon_khong_ho_tro_dong_bo"}))
    );

    // 3) POST .../sync on missing category -> 404 khong_tim_thay
    let (c_sync_missing, _, b_sync_missing) = send(
        &app,
        "POST",
        "/api/ai/kb/categories/missing-id/sync",
        &cookie,
        json!({"confirm": "mat-khau-gia-de-thu"}).to_string(),
    )
    .await;
    assert_eq!(
        (c_sync_missing, b_sync_missing),
        (404, json!({"error": "khong_tim_thay"}))
    );

    // 4) POST .../sync on online category without auth -> 401; without confirm -> 403 can_xac_nhan_lai
    let (c_noauth, _, b_noauth) = send(
        &app,
        "POST",
        &format!("/api/ai/kb/categories/{online_id}/sync"),
        "",
        json!({"confirm": "mat-khau-gia-de-thu"}).to_string(),
    )
    .await;
    assert_eq!(
        (c_noauth, b_noauth),
        (401, json!({"error": "chua_dang_nhap_app"}))
    );

    let (c_noconf, _, b_noconf) = send(
        &app,
        "POST",
        &format!("/api/ai/kb/categories/{online_id}/sync"),
        &cookie,
        "{}",
    )
    .await;
    assert_eq!(
        (c_noconf, b_noconf),
        (403, json!({"error": "can_xac_nhan_lai"}))
    );

    // 5) GET .../docs?preview=1&limit=3 on empty online category -> 200 {"docs": []}
    let (c_prev_empty, _, b_prev_empty) = send(
        &app,
        "GET",
        &format!("/api/ai/kb/categories/{online_id}/docs?preview=1&limit=3"),
        &cookie,
        "",
    )
    .await;
    assert_eq!((c_prev_empty, b_prev_empty), (200, json!({ "docs": [] })));

    // 6) Commit 4 online docs via KbStore and verify preview=1&limit=3 returns at most 3 docs with preview
    let mut docs: Vec<DocMeta> = Vec::new();
    let mut texts: HashMap<String, String> = HashMap::new();
    let mut pages = std::collections::BTreeMap::new();
    for idx in 1_usize..=4_usize {
        let doc_id = format!("url-000000000000000{idx}");
        let url = format!("https://kb.example.com/help/p{idx}");
        let text = format!("Nguồn: {url}\n\n# Muc {idx}\nNoi dung trang {idx}.");
        docs.push(DocMeta {
            id: doc_id.clone(),
            category_id: online_id.clone(),
            filename: format!("kb-example-com-help-p{idx}.md"),
            title: format!("Muc {idx}"),
            size_bytes: text.len(),
            chunk_count: 1_usize,
            uploaded_at: 1_734_250_000_u64,
            source_url: url.clone(),
        });
        pages.insert(
            url.clone(),
            OnlinePageCache {
                url,
                doc_id: doc_id.clone(),
                etag: String::new(),
                last_modified: String::new(),
                updated_at: 1_734_250_000_u64,
            },
        );
        texts.insert(doc_id, text);
    }
    let next_state = OnlineCategoryState {
        status: OnlineSyncStatus {
            syncing: false,
            last_sync_at: 1_734_250_000_u64,
            last_scheduled_date: String::new(),
            page_count: 4_usize,
            unchanged_count: 0_usize,
            removed_count: 0_usize,
            error_count: 0_usize,
            recent_errors: Vec::new(),
            discovery_mode: "sitemap".to_owned(),
        },
        pages,
    };
    app_state
        .zalo
        .autoreply
        .kb()
        .commit_online_sync(&online_id, docs, texts, Vec::new(), next_state)
        .unwrap();

    let (c_prev, _, b_prev) = send(
        &app,
        "GET",
        &format!("/api/ai/kb/categories/{online_id}/docs?preview=1&limit=3"),
        &cookie,
        "",
    )
    .await;
    assert_eq!(c_prev, 200);
    let prev_docs = b_prev["docs"].as_array().unwrap();
    assert_eq!(prev_docs.len(), 3_usize);
    for (idx, item) in prev_docs.iter().enumerate() {
        let p_str = item["preview"].as_str().unwrap();
        assert!(p_str.contains("Nguồn: https://kb.example.com/help/"));
        assert!(p_str.contains(&format!("# Muc {}", idx + 1_usize)));
    }
}
