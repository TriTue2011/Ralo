use super::*;
use axum::http::Uri;

pub(super) async fn security(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let mut auth = app.auth.lock().unwrap();
    let blocked = auth.blocked_count(auth::now(), app.config.max_fails);
    Json(json!({"app_user":app.config.username,"session_hours":app.config.session_seconds / 3600.0,
        "sessions":auth.sessions.len(),"blocked_ips":blocked,"login_max_fails":app.config.max_fails,
        "password_source":if app.config.managed_by_hash {"hash"} else {"env"}})).into_response()
}

pub(super) async fn revoke(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let token = token(request.headers()).to_owned();
    let body = match send::body(request).await { Ok(body) => body, Err(error) => return error };
    let all = match body["action"].as_str() {
        Some("revoke_others") => false, Some("revoke_all") => true,
        _ => return error(StatusCode::BAD_REQUEST, "action khong hop le"),
    };
    let mut auth = app.auth.lock().unwrap();
    if app.ingress_prefix.is_none() && !auth.validate(&token, &app.config.username, auth::now()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let n = auth.revoke_all(if all { "" } else { &token }, &app.config);
    let mut response = Json(json!({"ok":true,"revoked":n})).into_response();
    if all { response.headers_mut().insert(header::SET_COOKIE, cookie(&app, "", 0).parse().unwrap()); }
    response
}

pub(super) async fn password(State(app): State<Arc<App>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let token = token(request.headers()).to_owned();
    let body = match send::body(request).await { Ok(body) => body, Err(error) => return error };
    tokio::task::spawn_blocking(move || {
        let mut auth = app.auth.lock().unwrap();
        let at = auth::now();
        if app.ingress_prefix.is_none() && !auth.validate(&token, &app.config.username, at) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
        if auth.blocked(peer.ip(), at, app.config.max_fails) {
            return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":"qua_nhieu_lan_sai","retry_after_seconds":900}))).into_response();
        }
        match auth.change_password(body["old_password"].as_str(), body["new_password"].as_str(), &token, &app.config) {
            Ok(n) => { auth.reset(peer.ip()); Json(json!({"ok":true,"other_sessions_revoked":n})).into_response() },
            Err(code) => {
                let status = match code {
                    "sai_mat_khau_cu" => { auth.fail(peer.ip(), at); StatusCode::FORBIDDEN },
                    "managed_by_env" => StatusCode::CONFLICT,
                    "khong_doi_duoc_mat_khau" => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::BAD_REQUEST,
                };
                (status, Json(json!({"ok":false,"error":code}))).into_response()
            }
        }
    }).await.unwrap()
}

pub(super) async fn autologin(State(app): State<Arc<App>>, uri: Uri) -> Response {
    let candidate = uri.query().and_then(|query| reqwest::Url::parse(&format!("http://localhost/?{query}")).ok())
        .and_then(|url| url.query_pairs().find(|(key, _)| key == "t").map(|(_, value)| value.into_owned())).unwrap_or_default();
    let result = app.auth.lock().unwrap().autologin(&candidate, auth::now(), &app.config);
    match result {
        Ok(Some(token)) => {
            let mut response = webui::redirect_for(&app, "/");
            response.headers_mut().insert(header::SET_COOKIE, cookie(&app, &token, app.config.session_seconds as u64).parse().unwrap());
            response
        },
        Ok(None) => webui::redirect_for(&app, "/login"),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "khong_tao_duoc_phien"),
    }
}

pub(super) async fn logout_all(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    app.qr.cancel_all();
    let runtimes: Vec<_> = {
        let mut accounts = app.accounts.lock().unwrap();
        let uid = accounts.root_uid();
        if !uid.is_empty() && accounts.metadata.remember_root(&uid).is_err() {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_tai_khoan");
        }
        accounts.runtimes().cloned().collect()
    };
    for runtime in runtimes {
        if runtime.logout().is_err() {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_xoa_duoc_phien_zalo");
        }
    }
    super::logout(State(app), headers).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::{send, login_ok};
    use axum::body::Body;
    use tower::ServiceExt;

    #[tokio::test]
    async fn password_security_and_restarted_credentials() {
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[]).unwrap());
        let cookie = login_ok(&app).await; let other = login_ok(&app).await;
        let security = send(&app, "GET", "/api/security", &cookie, "").await;
        assert_eq!(security.0, 200); assert_eq!(security.2["sessions"], 2);
        assert_eq!(security.2["password_source"], "env");
        for (new, expected) in [("short", "mat_khau_qua_ngan"), (&"a".repeat(257), "mat_khau_qua_dai"), ("mat-khau-gia-de-thu", "mat_khau_trung")] {
            let body = json!({"old_password":"mat-khau-gia-de-thu","new_password":new}).to_string();
            let result = send(&app, "POST", "/api/app/password", &cookie, body).await;
            assert_eq!((result.0, result.2), (400, json!({"ok":false,"error":expected})));
        }
        let wrong = send(&app,"POST","/api/app/password",&cookie,r#"{"old_password":"wrong","new_password":"new-fake-password"}"#).await;
        assert_eq!((wrong.0,wrong.2),(403,json!({"ok":false,"error":"sai_mat_khau_cu"})));
        let changed = send(&app,"POST","/api/app/password",&cookie,r#"{"old_password":"mat-khau-gia-de-thu","new_password":"new-fake-password"}"#).await;
        assert_eq!((changed.0,changed.2),(200,json!({"ok":true,"other_sessions_revoked":1})));
        assert_eq!(send(&app,"GET","/api/status",&other,"").await.0,401);
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0,200);
        assert_eq!(send(&app,"POST","/api/app/login","",r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await.0,401);
        let login = send(&app,"POST","/api/app/login","",r#"{"username":"nguoi-thu","password":"new-fake-password"}"#).await;
        assert_eq!(login.0,200);
        let new_cookie=login.1[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
        drop(app);
        let app=router(root.config(&[]).unwrap());
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0,200);
        assert_eq!(send(&app,"GET","/api/status",&new_cookie,"").await.0,200);
        let revoke=send(&app,"POST","/api/security",&cookie,r#"{"action":"revoke_others"}"#).await;
        assert_eq!(revoke.2,json!({"ok":true,"revoked":1}));
        assert_eq!(send(&app,"GET","/api/status",&new_cookie,"").await.0,401);
        let revoke=send(&app,"POST","/api/security",&cookie,r#"{"action":"revoke_all"}"#).await;
        assert_eq!(revoke.2,json!({"ok":true,"revoked":1})); assert!(revoke.1[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0,401);
        let bytes=std::fs::read_to_string(root.0.join("app_auth.json")).unwrap();
        assert!(!bytes.contains("new-fake-password"));
    }

    #[tokio::test]
    async fn pin_default_deny_covers_old_routes_and_allows_public_resources() {
        let root=crate::test_support::Fixture::new();
        let app=router(root.config(&[("ZALO_PC_APP_PIN","fake-pin")]).unwrap());
        for (method,path) in [("GET","/api/privacy/status"),("POST","/api/privacy/unlock"),("POST","/api/privacy/lock"),("POST","/api/app/password"),("GET","/api/security"),("POST","/api/security"),("POST","/api/logout")] {
            assert_eq!(send(&app,method,path,"","{}").await.2,json!({"error":"chua_dang_nhap_app"}));
        }
        let cookie=login_ok(&app).await;
        let other=login_ok(&app).await;
        for path in ["/api/contacts","/api/events","/api/proxy","/api/diagnostics","/api/svc/catalog","/api/engine/status"] {
            let result=send(&app,"GET",path,&cookie,"").await; assert_eq!((result.0,result.2),(423,json!({"error":"privacy_locked"})));
        }
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0,200);
        let initial=send(&app,"GET","/api/privacy/status",&cookie,"").await.2;
        assert_eq!(initial,json!({"enabled":true,"unlocked":false,"seconds_left":0}));
        assert_eq!(send(&app,"POST","/api/privacy/unlock",&cookie,r#"{"pin":12}"#).await.0,401);
        assert_eq!(send(&app,"POST","/api/privacy/unlock",&cookie,r#"{"pin":"fake-pin"}"#).await.0,200);
        assert_eq!(send(&app,"GET","/api/contacts",&cookie,"").await.2,json!({"error":"chua_dang_nhap"}));
        assert_eq!(send(&app,"GET","/api/contacts",&other,"").await.0,423);
        assert_eq!(send(&app,"POST","/api/privacy/lock",&cookie,"{}").await.2["unlocked"],false);
        for path in ["/style.css","/ui/app.css","/fonts/ibmplexsans-400-latin.woff2"] {
            let response=app.clone().oneshot(Request::builder().uri(path).header(header::COOKIE,&cookie).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(),StatusCode::OK);
        }
        for _ in 0..5 { assert_eq!(send(&app,"POST","/api/privacy/unlock",&cookie,"{}").await.0,401); }
        assert_eq!(send(&app,"POST","/api/privacy/unlock",&cookie,r#"{"pin":"fake-pin"}"#).await.0,429);
    }

    #[tokio::test]
    async fn hash_managed_password_and_autologin_redirects() {
        let root=crate::test_support::Fixture::new();
        let hash=auth::Password::new("mat-khau-gia-de-thu").unwrap();
        let app=router(root.config(&[("ZALO_PC_APP_PASSWORD_HASH",&hash.encoded),("ZALO_PC_AUTOLOGIN_TOKEN","fake-launcher-token")]).unwrap());
        let cookie=login_ok(&app).await;
        let changed=send(&app,"POST","/api/app/password",&cookie,"{}").await;
        assert_eq!((changed.0,changed.2),(409,json!({"ok":false,"error":"managed_by_env"})));
        for (query,location) in [("wrong","/login"),("fake-launcher-token","/"),("fake-launcher-token","/login")] {
            let response=app.clone().oneshot(Request::builder().uri(format!("/api/app/autologin?t={query}")).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(),StatusCode::FOUND); assert_eq!(response.headers()[header::LOCATION],location);
            assert_eq!(response.headers().contains_key(header::SET_COOKIE),location=="/");
        }
        let result=send(&app,"POST","/api/logout",&cookie,"{}").await;
        assert_eq!(result.2,json!({"ok":true}));
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0,401);
    }

    #[tokio::test]
    async fn password_uses_login_limiter_and_failed_write_preserves_live_credentials() {
        let root=crate::test_support::Fixture::new();let app=router(root.config(&[]).unwrap());let cookie=login_ok(&app).await;
        for _ in 0..5 { assert_eq!(send(&app,"POST","/api/app/password",&cookie,r#"{"old_password":"wrong","new_password":"new-fake-password"}"#).await.0,403); }
        let result=send(&app,"POST","/api/app/password",&cookie,r#"{"old_password":"mat-khau-gia-de-thu","new_password":"new-fake-password"}"#).await;
        assert_eq!((result.0,result.2),(429,json!({"error":"qua_nhieu_lan_sai","retry_after_seconds":900})));
        assert_eq!(send(&app,"GET","/api/security",&cookie,"").await.2["blocked_ips"],1);
        assert_eq!(send(&app,"POST","/api/app/login","",r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await.0,429);
        let root=crate::test_support::Fixture::new();let config=root.config(&[]).unwrap();let mut auth=Auth::load(&config);
        let token=auth.create_session(&config).unwrap();
        // Đổi đích sang thư mục để rename nguyên tử thất bại; không làm mất credential/phien trong bộ nhớ.
        let old=std::fs::read(root.0.join("app_auth.json")).unwrap();
        std::fs::rename(root.0.join("app_auth.json"),root.0.join("original-auth.json")).unwrap();
        std::fs::create_dir(root.0.join("app_auth.json")).unwrap();
        assert_eq!(auth.change_password(Some("mat-khau-gia-de-thu"),Some("new-fake-password"),&token,&config),Err("khong_doi_duoc_mat_khau"));
        assert!(auth.password(&config).verify("mat-khau-gia-de-thu")); assert!(auth.validate(&token,&config.username,auth::now()));
        assert_eq!(std::fs::read(root.0.join("original-auth.json")).unwrap(),old);
    }

    #[tokio::test]
    async fn logout_all_clears_additional_accounts_and_remembers_legacy_root() {
        let root = crate::test_support::Fixture::new();
        crate::storage::write_private_atomic(
            &root.0.join("session.json"),
            br#"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"#,
        ).unwrap();
        let two = crate::accounts::Accounts::open(&root.0, None).prepare_additional("two").unwrap();
        crate::storage::write_private_atomic(
            &two.join("session.json"),
            br#"{"uid":"two","zpw_sek":"fake-cookie-two","client":"web"}"#,
        ).unwrap();
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;
        let (code, _, body) = send(&app, "POST", "/api/logout", &cookie, "{}").await;
        assert_eq!((code, body), (200, json!({"ok":true})));
        assert!(!root.0.join("session.json").exists());
        assert!(!root.0.join("accounts/two/session.json").exists());

        let cookie = login_ok(&app).await;
        for uid in ["one", "two"] {
            let (code, _, status) = send(&app, "GET", &format!("/api/status?account={uid}"), &cookie, "").await;
            assert_eq!(code, 200);
            assert_eq!(status["login"], false);
        }
        let (code, _, listed) = send(&app, "GET", "/api/accounts", &cookie, "").await;
        assert_eq!(code, 200);
        assert!(listed["accounts"].as_array().unwrap().iter().any(|row| row["uid"] == "one"));
    }
}
