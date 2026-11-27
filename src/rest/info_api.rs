use super::*;

pub(super) fn engine(app: &App) -> Value {
    let attached = app.zalo.receive().is_some_and(|receive| {
        receive.calls.snapshot()["calls"].as_array().is_some_and(|calls|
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
    let text = format!("== Zalo Call — báo cáo chẩn đoán Rust ==\nphiên bản nhị phân: {}\nhệ điều hành: {}\nWebUI: {}\nđã đăng nhập Zalo: {}\nđồng bộ: {}\nPIN riêng tư: {}\nmedia engine: {}\nHTTPS: rustls, xác minh chứng chỉ; không thực hiện probe mạng trong báo cáo.\nNhật ký: không nhúng log vào báo cáo.\n",
        env!("CARGO_PKG_VERSION"), std::env::consts::OS, app.config.ui, app.zalo.has_session(), sync, app.config.pin.is_some(), engine(&app)["attached"]);
    Json(json!({"text":text})).into_response()
}

pub(super) fn catalog_value() -> Value {
    let metadata: Value = serde_json::from_str(include_str!("svc_catalog.json")).unwrap();
    let services: Vec<_> = include_str!("svc_actions.txt").split_whitespace().map(|action| {
        let supported = svc::IMPLEMENTED.contains(&action);
        let meta = &metadata[action];
        json!({"action":action,"addon":action,"addon_no":null,"group":meta["group"].as_str().unwrap_or("khac"),
            "label":meta["label"].as_str().unwrap_or(action),"desc":"","status":if supported {"supported"} else {"manual"},
            "fields":meta.get("fields").cloned().unwrap_or(json!([])),"thread":meta["thread"].as_str().unwrap_or("none"),
            "danger":meta["danger"].as_bool().unwrap_or(false),"body_unverified":false,"pc":null,
            "reason":if supported {""} else {"Chưa triển khai trong Rust; thao tác này trả HTTP 501."}})
    }).collect();
    let total = services.len();
    json!({"services":services,"counts":{"supported":svc::IMPLEMENTED.len(),"manual":total-svc::IMPLEMENTED.len(),"total_96":0},
        "groups":[{"id":"tin_nhan","label":"Tác động tin nhắn"},{"id":"nhan","label":"Nhãn / đang gõ"},{"id":"hoi_thoai","label":"Hội thoại / trạng thái"},{"id":"khac","label":"Tài khoản / hệ thống"}],
        "zca":{"apis":[]},"ui":crate::zalo::rich_text::ui_catalog()})
}

pub(super) async fn catalog(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    Json(catalog_value()).into_response()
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
        assert_eq!(catalog["ui"]["emoji"].as_object().unwrap().len(), 67);
        assert_eq!(catalog["ui"]["reactions"].as_array().unwrap().len(), 54);
        assert_eq!(catalog["ui"]["style"]["size"].as_array().unwrap().len(), 4);
        for action in svc::IMPLEMENTED {
            assert!(services.iter().any(|s|s["action"]==*action&&s["status"]=="supported"));
        }
        let root=crate::test_support::Fixture::new();
        std::fs::create_dir(root.0.join("logs")).unwrap();
        std::fs::write(root.0.join("logs/app.log"),"password=fake-log-secret").unwrap();
        let app=router(root.config(&[]).unwrap()); let cookie=super::super::tests::login_ok(&app).await;
        let result=super::super::tests::send(&app,"GET","/api/diagnostics",&cookie,"").await;
        assert!(!result.2.to_string().contains("fake-log-secret"));
    }
}
