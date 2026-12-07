use std::{
    fs,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request as HttpRequest, header},
    routing::post,
};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{
    accounts::Accounts,
    ai::{
        AiStore,
        autoreply::{
            AutoReplyConfig, AutoReplyService, GroupRule, IncomingMessage, MatchDecision,
            ReplyMode, SpecificRule, build_grounded_autoreply_prompts, match_rule,
        },
        kb::{
            AdapterRetrieveOutcome, CHUNK_MAX_CHARS, Category, CategorySourceInput,
            KbSourceAdapter, KbSourceConfig, KbSourceKind, KbStore, MAX_DOC_BYTES,
            RetrieveContext, RetrievedChunk, split_chunks,
        },
    },
    storage::write_private_atomic,
    test_support::{FakeZalo, Fixture},
    zalo::http::ZaloEndpoints,
};
use super::{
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
        },
        danh_ba: GroupRule {
            bat: true,
            ai_source_id: "s-friend".to_owned(),
            che_do: ReplyMode::TuGui,
            data_scope: vec!["priv".to_owned()],
        },
        nguoi_cu_the: vec![SpecificRule {
            id: "u-vip".to_owned(),
            label: "VIP".to_owned(),
            bat: true,
            ai_source_id: "s-vip".to_owned(),
            che_do: ReplyMode::GoiY,
            data_scope: vec!["vip".to_owned()],
        }],
        nhom: vec![SpecificRule {
            id: "g-sales".to_owned(),
            label: "Sales".to_owned(),
            bat: true,
            ai_source_id: "s-group".to_owned(),
            che_do: ReplyMode::TuGui,
            data_scope: vec!["pub".to_owned()],
        }],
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
            },
            danh_ba: GroupRule {
                bat: true,
                ai_source_id: "s1".to_owned(),
                che_do: ReplyMode::TuGui,
                data_scope: vec![cat_pub.id.clone()],
            },
            nguoi_cu_the: Vec::new(),
            nhom: Vec::new(),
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

    // 6) Stub connectors return grounded == false with reason == "nguon_can_p2b"
    for cid in [&cat_mcp_http.id, &cat_drive.id, &cat_online.id] {
        let res = kb.retrieve("bao gia dich vu", &[cid.clone()], false, 0.25_f64);
        assert!(!res.grounded);
        assert_eq!(res.reason, "nguon_can_p2b");
    }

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
            },
            nguoi_cu_the: Vec::new(),
            nhom: Vec::new(),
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
    assert_eq!(b_create["category"]["adapter_ready"], false);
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
