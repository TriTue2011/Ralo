use super::*;

pub(super) fn engine(app: &App) -> Value {
    let attached = app.zalo.call_service().is_some_and(|calls| {
        calls.snapshot()["calls"].as_array().is_some_and(|calls|
            calls.iter().any(|call| call["media"].is_object() && call["status"].as_str()
                .is_some_and(|status| crate::calls::LIVE_STATUSES.contains(&status))))
    });
    if attached { json!({"attached":true,"detail":"Đang gắn bộ truyền âm thanh Opus/SRTP."}) }
    else { json!({"attached":false,"ready":true,"detail":"Sẵn sàng: tiếng tự gắn khi cuộc gọi bắt đầu."}) }
}

pub(super) async fn engine_status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    Json(engine(&app)).into_response()
}

pub(super) async fn diagnostics(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let receive = app.zalo.receive_status();
    // Chỉ dùng cờ/trạng thái đã chọn; không đưa env, log, uid, đường đĩa hay lỗi mạng tự do vào báo cáo.
    let sync = match receive["sync"].as_str() { Some("running") => "running", Some("error") => "error", _ => "idle" };
    let text = format!("== Ralo — báo cáo chẩn đoán Rust ==\nphiên bản nhị phân: {}\nhệ điều hành: {}\nWebUI: {}\nđã đăng nhập máy chủ: {}\nđồng bộ: {}\nPIN riêng tư: {}\nmedia engine: {}\nHTTPS: rustls, xác minh chứng chỉ; không thực hiện probe mạng trong báo cáo.\nNhật ký: không nhúng log vào báo cáo.\n",
        env!("CARGO_PKG_VERSION"), std::env::consts::OS, app.config.ui, app.zalo.is_logged_in(), sync, app.config.pin.is_some(), engine(&app)["attached"]);
    Json(json!({"text":text})).into_response()
}

fn kiem_chung_state<'a>(raw: &'a Value, action: &str, is_manual: bool) -> &'a str {
    if is_manual {
        return "manual";
    }
    let val = raw.get(action).and_then(|v| {
        v.as_str().or_else(|| v.get("status").and_then(Value::as_str))
    });
    match val {
        Some("da_kiem_chung") | Some("verified") => "da_kiem_chung",
        Some("noi_san") => "noi_san",
        Some("moi_lam") => "moi_lam",
        Some("zalo_404_bo") => "zalo_404_bo",
        Some("co_tac_dung_chua_kiem") => "co_tac_dung_chua_kiem",
        Some("manual") => "manual",
        Some(s) if s.starts_with("loi_") => s,
        _ => "chua_kiem_chung",
    }
}

fn service_fields(meta: &Value) -> Value {
    if let Some(fields) = meta.get("fields").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        return Value::Array(fields.clone());
    }
    let Some(zca) = meta.get("zca").and_then(Value::as_object) else {
        return json!([]);
    };
    let mut synthesized: Vec<Value> = Vec::new();
    if let Some(args) = zca.get("args").and_then(Value::as_array) {
        for arg in args {
            let Some(name) = arg.get("name").and_then(Value::as_str) else {
                continue;
            };
            let desc = arg.get("description").and_then(Value::as_str).unwrap_or("").trim();
            let typ = arg.get("type").and_then(Value::as_str).unwrap_or("").trim();
            let label = if !desc.is_empty() {
                desc.to_owned()
            } else if !typ.is_empty() {
                format!("{name} ({typ})")
            } else {
                name.to_owned()
            };
            let required = arg.get("required").and_then(Value::as_bool).unwrap_or(false);
            synthesized.push(json!({"key": name, "label": label, "required": required}));
        }
    }
    if zca.get("mode").and_then(Value::as_str) == Some("raw") && zca.get("builder").is_none_or(Value::is_null) {
        synthesized.push(json!({"key": "params", "label": "Tham số JSON (params)", "required": true}));
    }
    Value::Array(synthesized)
}

pub(super) fn catalog_value() -> Value {
    catalog_value_for_mode(crate::accounts::SessionMode::Pc)
}

pub(super) fn catalog_value_for_mode(mode: crate::accounts::SessionMode) -> Value {
    let metadata: Value = serde_json::from_str(include_str!("svc_catalog.json")).unwrap();
    let kiem_chung_raw: Value = serde_json::from_str(include_str!("svc_kiem_chung.json")).unwrap();
    let mut kiem_chung_map: serde_json::Map<String, Value> = serde_json::Map::new();
    let mut kiem_chung_meta: serde_json::Map<String, Value> = serde_json::Map::new();
    let mut supported_count: usize = 0_usize;
    let mut kc_da: usize = 0_usize;
    let mut kc_noi_san: usize = 0_usize;
    let mut kc_moi_lam: usize = 0_usize;
    let mut kc_chua: usize = 0_usize;
    let mut kc_co_tac_dung: usize = 0_usize;
    let mut kc_manual: usize = 0_usize;
    let mut kc_404: usize = 0_usize;
    let mut kc_loi: usize = 0_usize;
    let services: Vec<Value> = include_str!("svc_actions.txt").split_whitespace().map(|action| {
        let meta = &metadata[action];
        let mobile_only = meta["mobile_only"].as_bool().unwrap_or(false);
        let supported = svc::IMPLEMENTED.contains(&action)
            || (mobile_only && mode == crate::accounts::SessionMode::Mobile);
        if supported {
            supported_count += 1_usize;
        }
        let manual_reason = meta["manual"].as_str();
        let kc_state = kiem_chung_state(&kiem_chung_raw, action, manual_reason.is_some());
        match kc_state {
            "manual" => kc_manual += 1_usize,
            "da_kiem_chung" => kc_da += 1_usize,
            "noi_san" => kc_noi_san += 1_usize,
            "moi_lam" => kc_moi_lam += 1_usize,
            "zalo_404_bo" => kc_404 += 1_usize,
            "co_tac_dung_chua_kiem" => kc_co_tac_dung += 1_usize,
            s if s.starts_with("loi_") => kc_loi += 1_usize,
            _ => kc_chua += 1_usize,
        }
        kiem_chung_map.insert(action.to_owned(), Value::String(kc_state.to_owned()));
        if let Some(obj) = kiem_chung_raw.get(action).and_then(Value::as_object) {
            kiem_chung_meta.insert(action.to_owned(), Value::Object(obj.clone()));
        }
        let reason = if supported {
            ""
        } else if mobile_only {
            "Tính năng này chỉ có ở chế độ Điện thoại."
        } else {
            manual_reason.unwrap_or("Chưa triển khai trong Rust; thao tác này trả HTTP 501.")
        };
        let mut item = json!({"action":action,"addon":action,"addon_no":null,"group":meta["group"].as_str().unwrap_or("khac"),
            "label":meta["label"].as_str().unwrap_or(action),"desc":"","status":if supported {"supported"} else {"manual"},
            "fields":service_fields(meta),"thread":meta["thread"].as_str().unwrap_or("none"),
            "danger":meta["danger"].as_bool().unwrap_or(false),"body_unverified":false,"pc":null,"mobile_only":mobile_only,
            "reason":reason});
        if let Some(required_any) = meta.get("required_any") {
            item["required_any"] = required_any.clone();
        }
        item
    }).collect();
    let total: usize = services.len();
    json!({"services":services,"counts":{"total":total,"supported":supported_count,"manual":total-supported_count,"total_96":0,
            "kiem_chung":Value::Object(kiem_chung_map),
            "kiem_chung_meta":Value::Object(kiem_chung_meta),
            "kiem_chung_counts":{"da_kiem_chung":kc_da,"noi_san":kc_noi_san,"moi_lam":kc_moi_lam,"chua_kiem_chung":kc_chua,"co_tac_dung_chua_kiem":kc_co_tac_dung,"manual":kc_manual,"zalo_404_bo":kc_404,"loi":kc_loi}},
        "groups":[
            {"id":"tin_nhan","label":"Tác động tin nhắn"},
            {"id":"nhan","label":"Nhãn / đang gõ"},
            {"id":"hoi_thoai","label":"Hội thoại / trạng thái"},
            {"id":"nhom","label":"Nhóm"},
            {"id":"ho_so","label":"Hồ sơ / bạn bè"},
            {"id":"nhac","label":"Nhắc hẹn / tin nhanh"},
            {"id":"business","label":"Kinh doanh / OA"},
            {"id":"chat","label":"Trò chuyện mở rộng"},
            {"id":"group","label":"Nhóm mở rộng"},
            {"id":"friend","label":"Bạn bè mở rộng"},
            {"id":"profile","label":"Tài khoản / hồ sơ"},
            {"id":"board","label":"Bảng tin / bình chọn / việc"},
            {"id":"sticker","label":"Nhãn dán / GIF"},
            {"id":"call","label":"Cuộc gọi"},
            {"id":"zcloud","label":"Đám mây"},
            {"id":"media","label":"Kho lưu trữ / tệp"},
            {"id":"auth","label":"Xác thực / mã hóa"},
            {"id":"sync","label":"Đồng bộ"}
        ],
        "zca":{"apis":[]},"ui":crate::zalo::rich_text::ui_catalog()})
}

pub(super) async fn catalog(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    Json(catalog_value_for_mode(app.zalo.mode())).into_response()
}

// B8: hop tinh trang dich vu / chan doan da che.
// Chi xuat so dem, trang thai va nhan tai khoan; KHONG xuat uid, so dien
// thoai, cookie, khoa, payload hay chuoi loi tu do (theo ky luat cua
// `diagnostics`).
fn account_rows(app: &App) -> Value {
    let accounts = app.accounts.lock().unwrap();
    let default_uid = accounts.selected_uid();
    let root_uid = accounts.root_uid();
    let mut rows: Vec<Value> = Vec::new();
    for (uid, runtime) in std::iter::once((root_uid.as_str(), &accounts.root))
        .chain(accounts.additional.iter().map(|(u, r)| (u.as_str(), r)))
    {
        let (pc_login, _, _, pc_client) = runtime.summary();
        let is_mobile = accounts.metadata.mode(uid) == crate::accounts::SessionMode::Mobile;
        let login = if is_mobile { runtime.is_logged_in() } else { pc_login };
        let server = if !login { "" } else if is_mobile { "mobile" } else { pc_client };
        let status = runtime.receive_status();
        let sync = status.get("sync").and_then(Value::as_str).unwrap_or("chua_biet");
        let has_error = status.get("sync_error").and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        rows.push(json!({
            "nhan": accounts.metadata.label(uid),
            "mac_dinh": uid == default_uid,
            "da_dang_nhap": login,
            "may_chu": server,
            "dong_bo": sync,
            "co_loi_dong_bo": has_error,
        }));
    }
    Value::Array(rows)
}

fn history_sync_value(app: &App) -> Value {
    let Some(receive) = app.zalo.receive() else { return json!({"co_phien": false}) };
    let st = receive.phone_sync.status();
    json!({
        "co_phien": true,
        "giai_doan": st.get("stage").and_then(Value::as_str).unwrap_or("chua_biet"),
        "tien_do": st.get("progress"),
        "da_dong_bo_tin": st.get("added_messages"),
        "da_dong_bo_nhom": st.get("synced_threads"),
        "cap_nhat": st.get("updated_at"),
        "dang_chay": st.get("busy").and_then(Value::as_bool).unwrap_or(false),
        "co_loi": st.get("last_error").and_then(Value::as_str).is_some_and(|s| !s.is_empty()),
    })
}

pub(super) fn service_status_value(app: &App) -> Value {
    let catalog = catalog_value();
    let kc_counts = catalog["counts"]["kiem_chung_counts"].clone();
    let mut chua_kiem: Vec<String> = Vec::new();
    if let Some(map) = catalog["counts"]["kiem_chung"].as_object() {
        for (action, state) in map {
            if matches!(state.as_str(), Some("chua_kiem_chung") | Some("co_tac_dung_chua_kiem") | Some("moi_lam")) {
                chua_kiem.push(action.clone());
            }
        }
    }
    chua_kiem.sort();
    json!({
        "phien_ban_nhi_phan": env!("CARGO_PKG_VERSION"),
        "he_dieu_hanh": std::env::consts::OS,
        "webui": app.config.ui,
        "da_dang_nhap_zalo": app.zalo.is_logged_in(),
        "handler": svc::handler_summary(),
        "kiem_chung": kc_counts,
        "chua_kiem_chung": chua_kiem,
        "tai_khoan": account_rows(app),
        "dong_bo_lich_su": history_sync_value(app),
    })
}

pub(super) fn service_status_trace(app: &App) -> String {
    let v = service_status_value(app);
    let h = &v["handler"];
    let kc = &v["kiem_chung"];
    let mut out = String::new();
    out.push_str("== Ralo — tinh trang dich vu (B8) ==\n");
    out.push_str(&format!("phien ban nhi phan: {}\nhe dieu hanh: {}\nwebui: {}\nda dang nhap may chu: {}\n",
        v["phien_ban_nhi_phan"].as_str().unwrap_or("?"),
        v["he_dieu_hanh"].as_str().unwrap_or("?"),
        v["webui"].as_bool().unwrap_or(false),
        v["da_dang_nhap_zalo"].as_bool().unwrap_or(false)));
    out.push_str(&format!("handler (tong {}):\n", h["total"].as_u64().unwrap_or(0)));
    for kind in ["wire", "zca", "native", "multistep", "legacy", "upload", "manual", "mobile_only", "chua_trien_khai"] {
        out.push_str(&format!("  {}: {}\n", kind, h["handler"][kind].as_u64().unwrap_or(0)));
    }
    out.push_str(&format!("unverified (zca hoac multistep): {}\n", h["unverified_count"].as_u64().unwrap_or(0)));
    out.push_str("kiem chung (ledger):\n");
    for kind in ["da_kiem_chung", "noi_san", "moi_lam", "chua_kiem_chung", "co_tac_dung_chua_kiem", "manual", "zalo_404_bo", "loi"] {
        out.push_str(&format!("  {}: {}\n", kind, kc[kind].as_u64().unwrap_or(0)));
    }
    out.push_str(&format!("chua kiem chung (danh sach): {} dich vu\n", v["chua_kiem_chung"].as_array().map(|a| a.len()).unwrap_or(0)));
    if let Some(rows) = v["tai_khoan"].as_array() {
        out.push_str("tai khoan (chi nhan + trang thai, khong uid/so dien thoai):\n");
        for row in rows {
            // B8-sua1 L3: tai khoan chua co nhan (thieu/rong) hien fallback
            // "Tài khoản", giong WebUI (a.nhan || "Tài khoản"), khong de trong.
            let nhan = row["nhan"].as_str().filter(|s| !s.trim().is_empty()).unwrap_or("Tài khoản");
            out.push_str(&format!("  {}: dang nhap={}, may chu={}, dong bo={}, co loi={}\n",
                nhan,
                row["da_dang_nhap"].as_bool().unwrap_or(false),
                row["may_chu"].as_str().unwrap_or(""),
                row["dong_bo"].as_str().unwrap_or("chua_biet"),
                row["co_loi_dong_bo"].as_bool().unwrap_or(false)));
        }
    }
    let hs = &v["dong_bo_lich_su"];
    out.push_str(&format!("dong bo lich su: co phien={}, giai doan={}, co loi={}\n",
        hs["co_phien"].as_bool().unwrap_or(false),
        hs["giai_doan"].as_str().unwrap_or("chua_biet"),
        hs["co_loi"].as_bool().unwrap_or(false)));
    out.push_str("Ghi chu: bao cao da che uid, so dien thoai, cookie, khoa va noi dung rieng tu; chi co so dem va trang thai de bao loi.\n");
    out
}

pub(super) async fn svc_status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    Json(service_status_value(&app)).into_response()
}

pub(super) async fn svc_status_trace(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    Json(json!({"text": service_status_trace(&app)})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn info_is_read_only_and_catalog_matches_dispatch() {
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[("ZALO_PC_VERSION", "fake-secret-version-must-not-be-exposed")]).unwrap());
        let cookie = super::super::tests::login_ok(&app).await;
        for path in ["/api/engine/status","/api/diagnostics","/api/svc/catalog"] {
            assert_eq!(super::super::tests::send(&app,"GET",path,"","").await.0,401);
            let result = super::super::tests::send(&app,"GET",path,&cookie,"").await;
            assert_eq!(result.0,200);
            assert!(!result.2.to_string().contains("fake-secret-version"));
        }
        let catalog=catalog_value();
        let services=catalog["services"].as_array().unwrap();
        assert_eq!(services.len(),include_str!("svc_actions.txt").split_whitespace().count());
        assert_eq!(services.iter().filter(|s|s["status"]=="supported").count(),9);
        assert_eq!(catalog["counts"]["total"].as_u64(), Some(329_u64));
        assert_eq!(catalog["counts"]["kiem_chung"].as_object().unwrap().len(), 329_usize);
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["manual"].as_u64(), Some(3_u64));
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["noi_san"].as_u64(), Some(24_u64));
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["moi_lam"].as_u64(), Some(56_u64));
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["da_kiem_chung"].as_u64(), Some(40_u64));
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["zalo_404_bo"].as_u64(), Some(6_u64));
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["loi"].as_u64(), Some(5_u64));
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["co_tac_dung_chua_kiem"].as_u64(), Some(124_u64));
        assert_eq!(catalog["counts"]["kiem_chung_counts"]["chua_kiem_chung"].as_u64(), Some(71_u64));
        let kc_map = catalog["counts"]["kiem_chung"].as_object().unwrap();
        let kc_meta = catalog["counts"]["kiem_chung_meta"].as_object().unwrap();
        assert_eq!(kc_meta.len(), 51_usize);
        for (action, state) in kc_map {
            let s = state.as_str().unwrap();
            if s == "da_kiem_chung" || s == "zalo_404_bo" || s.starts_with("loi_") {
                assert!(kc_meta.contains_key(action), "missing kiem_chung_meta for {action}");
            }
        }
        assert_eq!(catalog["groups"].as_array().unwrap().len(), 18_usize);
        assert_eq!(catalog["ui"]["emoji"].as_object().unwrap().len(), 67);
        assert_eq!(catalog["ui"]["reactions"].as_array().unwrap().len(), 54);
        assert_eq!(catalog["ui"]["style"]["size"].as_array().unwrap().len(), 4);
        for action in svc::IMPLEMENTED {
            assert!(services.iter().any(|s|s["action"]==*action&&s["status"]=="supported"));
        }
        let send_loc_pc = services.iter().find(|s| s["action"] == "send_location").unwrap();
        assert_eq!(send_loc_pc["status"], "manual");
        assert_eq!(send_loc_pc["mobile_only"], true);
        assert_eq!(send_loc_pc["reason"], "Tính năng này chỉ có ở chế độ Điện thoại.");
        assert_eq!(catalog["counts"]["supported"].as_u64(), Some(9_u64));
        let mob = catalog_value_for_mode(crate::accounts::SessionMode::Mobile);
        let send_loc_mob = mob["services"].as_array().unwrap().iter().find(|s| s["action"] == "send_location").unwrap();
        assert_eq!(send_loc_mob["status"], "supported");
        assert_eq!(send_loc_mob["mobile_only"], true);
        assert_eq!(send_loc_mob["reason"], "");
        assert_eq!(mob["counts"]["supported"].as_u64(), Some(10_u64));
        assert_eq!(mob["counts"]["manual"].as_u64(), Some(319_u64));
        let root=crate::test_support::Fixture::new();
        std::fs::create_dir(root.0.join("logs")).unwrap();
        std::fs::write(root.0.join("logs/app.log"),"password=fake-log-secret").unwrap();
        let app=router(root.config(&[]).unwrap()); let cookie=super::super::tests::login_ok(&app).await;
        let result=super::super::tests::send(&app,"GET","/api/diagnostics",&cookie,"").await;
        assert!(!result.2.to_string().contains("fake-log-secret"));
    }

    #[tokio::test]
    async fn svc_status_box_matches_catalog_and_b1() {
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[("ZALO_PC_VERSION", "fake-secret-version-must-not-be-exposed")]).unwrap());
        let cookie = super::super::tests::login_ok(&app).await;
        for path in ["/api/svc/status", "/api/svc/status/trace"] {
            assert_eq!(super::super::tests::send(&app, "GET", path, "", "").await.0, 401);
            let (code, _, body) = super::super::tests::send(&app, "GET", path, &cookie, "").await;
            assert_eq!(code, 200);
            assert!(!body.to_string().contains("fake-secret-version"));
        }
        let (_, _, st) = super::super::tests::send(&app, "GET", "/api/svc/status", &cookie, "").await;
        let h = &st["handler"];
        assert_eq!(h["total"].as_u64(), Some(329_u64));
        assert_eq!(h["handler"]["wire"].as_u64(), Some(82_u64));
        assert_eq!(h["handler"]["zca"].as_u64(), Some(169_u64));
        assert_eq!(h["handler"]["native"].as_u64(), Some(48_u64));
        assert_eq!(h["handler"]["multistep"].as_u64(), Some(15_u64));
        assert_eq!(h["handler"]["legacy"].as_u64(), Some(6_u64));
        assert_eq!(h["handler"]["upload"].as_u64(), Some(5_u64));
        assert_eq!(h["handler"]["manual"].as_u64(), Some(3_u64));
        assert_eq!(h["handler"]["mobile_only"].as_u64(), Some(1_u64));
        assert_eq!(h["handler"]["chua_trien_khai"].as_u64(), Some(0_u64));
        assert_eq!(h["unverified_count"].as_u64(), Some(184_u64));
        assert_eq!(h["unverified"].as_array().unwrap().len(), 184_usize);
        assert_eq!(st["kiem_chung"]["da_kiem_chung"].as_u64(), Some(40_u64));
        assert_eq!(st["kiem_chung"]["noi_san"].as_u64(), Some(24_u64));
        assert_eq!(st["kiem_chung"]["moi_lam"].as_u64(), Some(56_u64));
        assert_eq!(st["kiem_chung"]["chua_kiem_chung"].as_u64(), Some(71_u64));
        assert_eq!(st["kiem_chung"]["co_tac_dung_chua_kiem"].as_u64(), Some(124_u64));
        assert_eq!(st["kiem_chung"]["manual"].as_u64(), Some(3_u64));
        assert_eq!(st["kiem_chung"]["zalo_404_bo"].as_u64(), Some(6_u64));
        assert_eq!(st["kiem_chung"]["loi"].as_u64(), Some(5_u64));
        assert_eq!(st["chua_kiem_chung"].as_array().unwrap().len(), 251_usize);
        // Khong lo uid / so dien thoai / cookie / khoa.
        let raw = st.to_string();
        assert!(!raw.contains("\"uid\""), "status phai che uid");
        assert!(!raw.contains("phonenum"), "status phai che so dien thoai");
        assert!(!raw.to_lowercase().contains("cookie"), "status phai che cookie");
        let rows = st["tai_khoan"].as_array().unwrap();
        assert!(!rows.is_empty());
        for row in rows {
            assert!(row.get("uid").is_none() && row.get("phonenum").is_none());
            assert!(row.get("nhan").is_some() && row.get("dong_bo").is_some());
        }
        let (_, _, tr) = super::super::tests::send(&app, "GET", "/api/svc/status/trace", &cookie, "").await;
        let text = tr["text"].as_str().unwrap();
        assert!(text.contains("wire: 82"));
        assert!(text.contains("zca: 169"));
        assert!(text.contains("unverified (zca hoac multistep): 184"));
        // B8-sua1 L3 (DO truoc): tai khoan chua co nhan phai hien fallback "Tài khoản",
        // khong de nhan trong trong trace.
        assert!(text.contains("Tài khoản: dang nhap="), "trace phai co fallback 'Tài khoản' khi chua co nhan");
        assert!(!text.contains("fake-secret-version"));
        assert!(!text.contains("cookie=") && !text.contains("cookie:"), "trace khong duoc chua gia tri cookie");
    }

    #[test]
    fn get_conversation_media_catalog_declares_at_least_one_id() {
        let catalog = catalog_value();
        let svc = catalog["services"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["action"] == "get_conversation_media")
            .expect("get_conversation_media in catalog");
        assert_eq!(svc["required_any"], json!([["groupId", "threadId"]]));
        let fields = svc["fields"].as_array().unwrap();
        for key in ["groupId", "threadId"] {
            let f = fields
                .iter()
                .find(|f| f["key"] == key)
                .unwrap_or_else(|| panic!("missing field {key}"));
            assert_eq!(f["required"], json!(false), "{key} must not be individually required");
            let label = f["label"].as_str().unwrap_or("");
            assert!(label.contains("ít nhất một"), "{key} label missing any-of hint: {label}");
        }
    }
}
