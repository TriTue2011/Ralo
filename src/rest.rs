use std::{net::SocketAddr, sync::{Arc, Mutex}};
use axum::{Router, Json, body::to_bytes, extract::{ConnectInfo, Request, State},
    http::{StatusCode, HeaderMap, header}, response::{IntoResponse, Response}, routing::{get, post}};
use serde_json::{Value, json};
use crate::{auth::{self, Auth}, config::Config, zalo::{http::ZaloEndpoints, qr_login::ClientKind}};

mod zalo_login;
mod receive;
mod send;
pub(crate) use send::{EffectiveTtl, effective_server_ttl};
mod auto_delete;
mod attachment;
pub(crate) mod upload_policy;
mod svc;
mod call_api;
mod call_video;
mod webui;
mod zalo_pc_assets;
mod privacy;
mod client_guard;
mod app_api;
mod info_api;
mod proxy_api;
mod account_registry;
mod account_api;
mod account_mode;
mod account_qr;
mod m7_account;
mod sticker;
mod group_polls;
mod m7_ops;
mod reaction;
mod voice2text;
mod file_inbox;
mod desktop_api;
mod feed;
mod ai_api;
mod ai_autoreply_api;
mod export_api;
mod backup_api;
mod drive_api;
mod notifications_api;
mod pin_hidden_api;
mod mobile_api;
mod mobile_captcha;
mod timeline_api;
mod typo_pack;
#[cfg(test)]
mod mobile_timeline_tests;
#[cfg(test)]
mod mobile_personal_tests;
#[cfg(test)]
mod mobile_extra_tests;
#[cfg(test)]
mod mobile_test_harness;
#[cfg(test)]
mod mobile_groups_tests;
#[cfg(test)]
mod mobile_conv_tests;
#[cfg(test)]
mod mobile_qr_login_tests;
#[cfg(test)]
mod mobile_board_tests;
#[cfg(test)]
mod mobile_msg_tests;
#[cfg(test)]
mod mobile_sticker_tests;
#[cfg(test)]
mod mobile_call_tests;
#[cfg(test)]
mod mobile_id_map_tests;
#[cfg(test)]
mod mobile_svc_id_tests;
#[cfg(test)]
mod mobile_cloud_history_tests;
#[cfg(test)]
mod unified_identity_tests;
#[cfg(test)]
mod mobile_autoreply_tests;
#[cfg(test)]
mod mobile_voice_location_tests;
use zalo_login::AccountRuntime;
use account_registry::AccountRegistry;
use tower::ServiceExt;

const MAX_JSON: usize = 64 * 1024;

// Các đường đã có trong hợp đồng Python, chờ các mốc sau. Đường lạ vẫn 404.
const GET_STUBS: &[&str] = &[
];
const POST_STUBS: &[&str] = &[
];
// Các đường đánh dấu Z trong HOP-DONG.md §2.1.
const GET_ZALO_STUBS: &[&str] = &[
];
const POST_ZALO_STUBS: &[&str] = &[
];

struct App { config: Arc<Config>, auth: Arc<Mutex<Auth>>, zalo: Arc<AccountRuntime>,devices:Arc<crate::calls::devices::Devices>,
    accounts:Arc<Mutex<AccountRegistry>>,qr:Arc<account_qr::AccountQr>, privacy:Arc<Mutex<privacy::Gate>>,proxy:Arc<crate::proxy::ProxyStore>,
    ingress_prefix: Option<String> }

#[derive(Clone)]
pub(super) struct IngressPrefix(pub(super) Option<String>);

impl App {
    fn with_ingress(self: &Arc<Self>, prefix: Option<String>) -> Arc<Self> {
        if prefix.is_none() && self.ingress_prefix.is_none() { return self.clone(); }
        Arc::new(Self {
            config: self.config.clone(), auth: self.auth.clone(), zalo: self.zalo.clone(), devices: self.devices.clone(),
            accounts: self.accounts.clone(), qr: self.qr.clone(), privacy: self.privacy.clone(), proxy: self.proxy.clone(),
            ingress_prefix: prefix,
        })
    }
}

pub fn router(config: Config) -> Router {
    let media=Arc::new(crate::calls::udp::UdpMedia::new(config.media.clone()));
    router_with_call_transport(config, ZaloEndpoints::default(),Some(media))
}

#[cfg(test)]
pub(crate) fn router_with_endpoints(config: Config, endpoints: ZaloEndpoints) -> Router {
    router_with_call_transport(config,endpoints,None)
}

#[cfg(test)]
fn router_and_app_with_endpoints(config: Config, endpoints: ZaloEndpoints) -> (Router, Arc<App>) {
    build_router_with_app(config, endpoints, None)
}

fn router_with_call_transport(config:Config,endpoints:ZaloEndpoints,media:Option<Arc<dyn crate::calls::MediaTransport>>)->Router {
    build_router_with_app(config, endpoints, media).0
}

fn build_router_with_app(config:Config,endpoints:ZaloEndpoints,media:Option<Arc<dyn crate::calls::MediaTransport>>)->(Router, Arc<App>) {
    let endpoints=endpoints.with_proxy_store(config.data_dir.join("proxy.json"));
    let auth = Arc::new(Mutex::new(Auth::load(&config)));
    let media_slot=Arc::new(tokio::sync::Semaphore::new(1));
    let events = Arc::new(crate::events::EventHub::default());
    let mut metadata = crate::accounts::Accounts::open(
        &config.data_dir,
        crate::zalo::session::SessionStore::new(&config.data_dir).load().as_ref(),
    );
    let recorded_mobile_uid = |meta: &crate::accounts::Accounts, uid: &str| -> Option<i64> {
        meta.mobile_uid(uid).or_else(|| {
            (meta.mode(uid) == crate::accounts::SessionMode::Mobile)
                .then(|| uid.parse::<i64>().ok().filter(|&n| n > 0))
                .flatten()
        })
    };
    let root_uid_owned = metadata.root_uid().to_owned();
    let root_mobile_uid = (!root_uid_owned.is_empty())
        .then(|| recorded_mobile_uid(&metadata, &root_uid_owned))
        .flatten();
    let zalo = Arc::new(AccountRuntime::load_with_mobile_uid(
        &config,
        &config.data_dir,
        (!root_uid_owned.is_empty()).then_some(root_uid_owned.as_str()),
        root_mobile_uid,
        endpoints.clone(),
        media.clone(),
        media_slot.clone(),
        events.clone(),
    ));
    if !root_uid_owned.is_empty() && metadata.mobile_uid(&root_uid_owned).is_none() {
        if let Some(muid) = zalo.mobile.expected_mobile_uid() {
            let _ = metadata.set_mobile_uid(&root_uid_owned, muid);
        }
    }
    let additional_dirs: Vec<(String, std::path::PathBuf)> = metadata.additional().into_iter().collect();
    let mut additional = std::collections::BTreeMap::new();
    for (uid, dir) in additional_dirs {
        let mob_uid = recorded_mobile_uid(&metadata, &uid);
        let runtime = Arc::new(AccountRuntime::load_with_mobile_uid(
            &config,
            &dir,
            Some(&uid),
            mob_uid,
            endpoints.clone(),
            media.clone(),
            media_slot.clone(),
            events.clone(),
        ));
        runtime.hooks.inherit_if_empty(&zalo.hooks.config());
        if metadata.mobile_uid(&uid).is_none() {
            if let Some(muid) = runtime.mobile.expected_mobile_uid() {
                let _ = metadata.set_mobile_uid(&uid, muid);
            }
        }
        additional.insert(uid, runtime);
    }
    let accounts=Arc::new(Mutex::new(AccountRegistry {metadata,root:zalo.clone(),additional,pending_mobile:Default::default()}));
    let runtimes: Vec<_> = accounts.lock().unwrap().runtimes().cloned().collect();
    for runtime in runtimes {
        if runtime.pc_enabled() { runtime.start_receiving(Arc::downgrade(&accounts)); }
        else {
            runtime.mobile.start_background();
            runtime.start_mobile_local_workers();
        }
        runtime.start_kb_online_sync_worker();
    }
    let devices=zalo.devices.clone();
    let qr=Arc::new(account_qr::AccountQr::new(endpoints));
    let proxy=Arc::new(crate::proxy::ProxyStore::new(&config.data_dir));
    let privacy=Arc::new(Mutex::new(privacy::Gate::default()));
    let app = Arc::new(App { config:Arc::new(config), auth, zalo,devices,accounts,qr,privacy,proxy, ingress_prefix: None });
    let mut routes = webui::routes()
        .route("/api/app/status", get(app_status))
        .route("/api/app/login", post(login))
        .route("/api/app/logout", post(logout))
        .route("/api/app/password", post(app_api::password))
        .route("/api/app/autologin", get(app_api::autologin))
        .route("/api/desktop/devices", get(desktop_api::devices))
        .route("/api/security", get(app_api::security).post(app_api::revoke))
        .route("/api/proxy", get(proxy_api::get_proxy).post(proxy_api::post_proxy))
        .route("/api/privacy/status", get(privacy::status))
        .route("/api/privacy/unlock", post(privacy::unlock))
        .route("/api/privacy/lock", post(privacy::lock))
        .route("/api/logout", post(app_api::logout_all))
        .route("/api/diagnostics", get(info_api::diagnostics))
        .route("/api/engine/status", get(info_api::engine_status))
        .route("/api/svc/catalog", get(info_api::catalog))
        .route("/api/svc/status", get(info_api::svc_status))
        .route("/api/svc/status/trace", get(info_api::svc_status_trace))
        .route("/api/status", get(status))
        .route("/api/qr/new", post(qr_new))
        .route("/api/qr/status", get(qr_status))
        .route("/api/zalo/logout", post(zalo_logout))
        .route("/api/account/{uid}/mode",get(account_mode::get).post(account_mode::set))
        .route("/api/accounts/mobile",post(account_mode::prepare))
        .route("/api/accounts/mobile/login",post(mobile_api::add_login))
        .route("/api/accounts",get(account_api::list))
        .route("/api/accounts/default",post(account_api::default))
        .route("/api/accounts/label",post(account_api::label))
        .route("/api/calls",get(call_api::list))
        .route("/api/call/request",post(call_api::request))
        .route("/api/call/answer",post(call_api::answer))
        .route("/api/call/answered",post(m7_ops::call_answered))
        .route("/api/call/reject",post(call_api::reject))
        .route("/api/call/end",post(call_api::end))
        .route("/api/call/media",post(call_api::media))
        .route("/api/call/upgrade_video",post(call_api::upgrade_video))
        .route("/api/call/video",post(call_api::video))
        .route("/api/call/video/snapshot",get(call_video::snapshot))
        .route("/api/call/video/view",get(call_video::view))
        .route("/api/call/video/ws",get(call_video::ws))
        .route("/api/call/video/self/snapshot",get(call_video::self_snapshot))
        .route("/api/call/video/self/view",get(call_video::self_view))
        .route("/api/call/say",post(call_api::say))
        .route("/api/call/audio/out/{token}",get(call_api::audio_out))
        .route("/api/call/audio/tap/{token}",get(call_api::audio_out))
        .route("/api/call/audio/in/{call_id}",post(call_api::audio_in))
        .route("/api/call/video/in/{call_id}",post(call_api::video_in))
        .route("/api/call/client_trace",post(call_api::client_trace))
        .route("/api/settings/devices",get(call_api::devices).post(call_api::save_devices))
        .route("/api/settings/ha_devices",get(call_api::ha_devices_get).post(call_api::ha_devices))
        .route("/api/calltrace",get(call_api::calltrace))
        .route("/api/calltrace/{id}",get(call_api::calltrace_read))
        .route("/api/thread/{id}/send",post(send::send))
        .route("/api/thread/{id}/sendlink",post(send::sendlink))
        .route("/api/thread/{id}/sendcontact",post(send::sendcontact))
        .route("/api/thread/{id}/sendlocation",post(send::sendlocation))
        .route("/api/thread/{id}/sendfile",post(send::sendfile))
        .route("/api/thread/{id}/sendvoice",post(send::sendvoice))
        .route("/api/auto-delete",get(auto_delete::list))
        .route("/api/auto-delete/options",get(auto_delete::options))
        .route("/api/auto-delete/{action}",post(auto_delete::action))
        .route("/api/thread/{id}/seen",post(svc::seen_route))
        .route("/api/thread/{id}/pins", get(pin_hidden_api::get_pins))
        .route("/api/thread/{id}/pin", post(pin_hidden_api::pin_message))
        .route("/api/thread/{id}/pins/reorder", post(pin_hidden_api::reorder_pins))
        .route("/api/thread/{id}/unpin", post(pin_hidden_api::unpin_message))
        .route("/api/hidden", get(pin_hidden_api::get_hidden_state))
        .route("/api/hidden/verify", post(pin_hidden_api::verify_hidden_pin))
        .route("/api/svc/{action}",post(svc::dispatch))
        .route("/api/sync/retry",post(m7_ops::retry_sync))
        .route("/api/contacts",get(receive::contacts))
        .route("/api/contacts/profiles",post(receive::profiles))
        .route("/api/stickers/search", get(sticker::search))
        .route("/api/stickers/recommended", get(sticker::recommended))
        .route("/api/stickers/category/{id}", get(sticker::category))
        .route("/api/stickers/detail/{id}", get(sticker::detail))
        .route("/api/reaction/list", get(reaction::list))
        .route("/api/voice2text", post(voice2text::start))
        .route("/api/voice2text/{req_id}", get(voice2text::get))
        .route("/api/file/view", get(file_inbox::view))
        .route("/api/file/download", get(file_inbox::download))
        .route("/api/file/list", get(file_inbox::list))
        .route("/api/file/forward", post(file_inbox::forward))
        .route("/api/file/redownload", post(file_inbox::redownload))
        .route("/api/feed", get(feed::get_feed))
        .route("/api/feed/image", get(feed::image))
        .route("/api/mobile/status", get(mobile_api::status))
        .route("/api/mobile/login", post(mobile_api::login))
        .route("/api/mobile/secure/2fa/methods", get(mobile_api::secure_2fa_methods))
        .route("/api/mobile/secure/2fa/select", post(mobile_api::secure_2fa_select))
        .route("/api/mobile/secure/2fa/verify", post(mobile_api::secure_2fa_verify))
        .route("/api/mobile/secure/complete", post(mobile_api::secure_complete))
        .route("/api/mobile/secure/qr", post(mobile_api::secure_qr))
        .route("/api/mobile/secure/qr/status", get(mobile_api::secure_qr_status))
        .route("/api/mobile/qr_login/decode", post(mobile_api::qr_login_decode))
        .route("/api/mobile/qr_login/confirm", post(mobile_api::qr_login_confirm))
        .route("/api/mobile/secure/question", post(mobile_api::secure_question))
        .route("/api/mobile/secure/answer", post(mobile_api::secure_answer))
        .route("/api/mobile/otp/request", post(mobile_api::otp_request))
        .route("/api/mobile/otp/verify", post(mobile_api::otp_verify))
        .route("/api/mobile/logout", post(mobile_api::logout))
        .route("/api/mobile/trace", get(mobile_api::trace))
        .route("/api/mobile/id-map", get(mobile_api::id_map_get).post(mobile_api::id_map_upsert).put(mobile_api::id_map_upsert).delete(mobile_api::id_map_delete))
        .route("/api/mobile/id-map/reconcile", post(mobile_api::id_map_reconcile))
        .route("/api/mobile/captcha/view", get(mobile_captcha::view))
        .route("/api/mobile/captcha/result", post(mobile_captcha::result))
        .route("/api/mobile/captcha/p/{*rest}", axum::routing::any(mobile_captcha::proxy))
        .route("/api/timeline/feed", get(timeline_api::feed))
        .route("/api/timeline/post", post(timeline_api::create_post))
        .route("/api/timeline/post_options", get(timeline_api::post_options))
        .route("/api/timeline/post_photo", post(timeline_api::create_photo_post))
        .route("/api/timeline/post/{fid}", get(timeline_api::post_detail).delete(timeline_api::delete_post))
        .route("/api/timeline/post/{fid}/comments", get(timeline_api::comments))
        .route("/api/timeline/post/{fid}/reactions", get(timeline_api::reactions))
        .route("/api/timeline/post/{fid}/react", post(timeline_api::react))
        .route("/api/timeline/post/{fid}/comment", post(timeline_api::post_comment))
        .route("/api/timeline/post/{fid}/delete", post(timeline_api::delete_post))
        .route("/api/timeline/notifications", get(timeline_api::notifications))
        .route("/api/timeline/image", get(timeline_api::image))
        .route("/api/timeline/video", get(timeline_api::video))
        .route("/api/timeline/typo_font/{id}/{version}", get(timeline_api::typo_font))
        .route("/api/timeline/link_preview", post(timeline_api::link_preview))
        .route("/api/timeline/stickers", get(timeline_api::sticker_packs))
        .route("/api/timeline/stickers/{cate_id}", get(timeline_api::sticker_pack_items))
        .route("/api/timeline/music", get(timeline_api::music_catalog))
        .route("/api/timeline/music/search", get(timeline_api::music_search))
        .route("/api/timeline/music/{song_id}", get(timeline_api::music_info))
        .route("/api/timeline/friends", get(timeline_api::friends))
        .route("/api/timeline/places", get(timeline_api::places))
        .route("/api/group/{id}/polls", get(group_polls::polls))
        .route("/api/group/{id}/poll_non_voters",
            get(group_polls::non_voters).post(group_polls::non_voters))
        .route("/api/group/{id}/remove_members", post(group_polls::remove_members))
        .route("/api/thread/{id}/history",get(receive::history))
        .route("/api/thread/{id}/auto_delete_keep", get(auto_delete::get_keep).post(auto_delete::set_keep))
        .route("/api/thread/{id}/updates",get(receive::updates))
        .route("/api/conversations",get(receive::conversations))
        .route("/api/watch",get(receive::watch))
        .route("/api/inbox/summary",get(receive::inbox))
        .route("/api/events",get(receive::events))
        .route("/api/webhooks",get(receive::webhooks).post(receive::save_webhooks))
        .route("/api/webhooks/test",post(receive::test_webhook))
        .route("/api/retention",get(receive::retention).post(receive::save_retention))
        .route("/api/settings/appearance",get(receive::appearance).post(receive::save_appearance))
        .route("/api/settings/wallpapers",get(receive::wallpapers).post(receive::save_wallpaper))
        .route("/api/settings/wallpapers/upload",post(receive::upload_wallpaper))
        .route("/api/settings/theme_sync",get(receive::theme_sync).post(receive::save_theme_sync))
        .route("/api/settings/zalo_ttl_expired", get(receive::zalo_ttl_expired).post(receive::save_zalo_ttl_expired))
        .route("/api/settings/zalo_ttl_expired/preview", get(receive::zalo_ttl_expired_preview).post(receive::zalo_ttl_expired_preview))
        .route("/api/settings/wallpapers/image/{name}",get(receive::wallpaper_image))
        .route("/api/settings/wallpapers/pack",get(receive::wallpaper_pack))
        .route("/api/settings/wallpapers/pack/{name}",get(receive::wallpaper_pack_image))
        .route("/api/settings/wallpapers/tele",get(receive::wallpaper_tele))
        .route("/api/settings/wallpapers/tele/{name}",get(receive::wallpaper_tele_image))
        .route("/api/settings/wallpapers/zalo", get(receive::wallpaper_zalo))
        .route("/api/settings/wallpapers/zalo/image", get(receive::wallpaper_zalo_image))
        .route("/api/retention/run",post(receive::prune))
        .route("/api/retention/preview",post(receive::prune_preview))
        .route("/api/history-sync/status",get(receive::history_sync_status))
        .route("/api/history-sync/start",post(receive::history_sync_start))
        .route("/api/history-sync/cancel",post(receive::history_sync_cancel))
        .route("/api/history-sync/retry",post(receive::history_sync_retry))
        .route("/api/history-sync/import",post(receive::history_sync_import))
        .route("/api/history/search",get(receive::search_history))
        .route("/api/ai/sources",get(ai_api::list_sources).post(ai_api::create_source))
        .route("/api/ai/sources/{id}",get(ai_api::get_source).put(ai_api::put_source).delete(ai_api::delete_source))
        .route("/api/ai/default",post(ai_api::set_default))
        .route("/api/ai/pin",post(ai_api::set_pin))
        .route("/api/ai/models",post(ai_api::list_models))
        .route("/api/ai/test",post(ai_api::test_source))
        .route("/api/ai/suggest",post(ai_api::suggest))
        .route("/api/ai/autoreply", get(ai_autoreply_api::get_config).put(ai_autoreply_api::put_config))
        .route("/api/ai/autoreply/logs", get(ai_autoreply_api::list_logs).delete(ai_autoreply_api::clear_logs))
        .route("/api/ai/autoreply/test", post(ai_autoreply_api::test_autoreply))
        .route("/api/ai/autoreply/mcp/test", post(ai_autoreply_api::test_mcp_server))
        .route("/api/ai/kb/categories", get(ai_autoreply_api::list_categories).post(ai_autoreply_api::create_category))
        .route("/api/ai/kb/categories/{id}", axum::routing::put(ai_autoreply_api::update_category).delete(ai_autoreply_api::delete_category))
        .route("/api/ai/kb/categories/{id}/docs", get(ai_autoreply_api::list_docs).post(ai_autoreply_api::upload_doc))
        .route("/api/ai/kb/categories/{id}/docs/{doc_id}", axum::routing::delete(ai_autoreply_api::delete_doc))
        .route("/api/ai/kb/categories/{id}/sync", post(ai_autoreply_api::sync_online_category))
        .route("/api/notifications", get(notifications_api::list))
        .route("/api/notifications/read", post(notifications_api::mark_read))
        .route("/api/thread/{id}/export", get(export_api::export_thread))
        .route("/api/backup/drive", get(drive_api::handle).post(drive_api::handle))
        .route("/api/backup/drive/authorize", post(drive_api::handle))
        .route("/api/backup/drive/exchange", post(drive_api::handle))
        .route("/api/backup/drive/files", get(drive_api::handle))
        .route("/api/backup/drive/restore", post(drive_api::handle))
        .route("/api/backup/drive/sync", post(drive_api::handle))
        .route("/api/backup", get(backup_api::get_config).post(backup_api::save_config))
        .route("/api/backup/run", post(backup_api::run_now))
        .route("/api/backup/download/{name}", get(backup_api::download));
    for path in GET_STUBS { routes = routes.route(path, get(stub)); }
    for path in POST_STUBS { routes = routes.route(path, post(stub)); }
    for path in GET_ZALO_STUBS { routes = routes.route(path, get(zalo_stub)); }
    for path in POST_ZALO_STUBS { routes = routes.route(path, post(zalo_stub)); }
    let app_out = Arc::clone(&app);
    let routes=routes.fallback(async || error(StatusCode::NOT_FOUND, "not_found"))
        .layer(axum::middleware::from_fn_with_state(app.clone(), privacy::middleware));
    let router = Router::new().fallback_service(tower::service_fn(move |mut request:Request| {
        let routes=routes.clone();let app=app.clone();
        async move {
            let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|ci| ci.0.ip());
            let prefix = crate::ha_ingress::prefix_for(app.config.ingress, peer, request.headers());
            request.extensions_mut().insert(IngressPrefix(prefix.clone()));
            let app = app.with_ingress(prefix);
            let req_path = request.uri().path().to_owned();
            if client_guard::is_ralo_client(request.headers())
                && client_guard::is_blocked_for_client(request.method(), &req_path)
            {
                return Ok::<_, std::convert::Infallible>(error(StatusCode::FORBIDDEN, "client_khong_duoc_phep"));
            }
            let is_call_path = req_path.starts_with("/api/call/");
            let caller = if is_call_path { call_api::caller_kind(&app, request.headers()) } else { "" };
            let fallback_trace = app.zalo.trace.clone();
            let response=match account_registry::context(app,request).await {
                Ok((scoped,request,_mode_guard))=>{
                    let scoped_trace = scoped.zalo.trace.clone();
                    let resp = routes.with_state(scoped).oneshot(request).await.unwrap();
                    if is_call_path && resp.status() == StatusCode::LOCKED {
                        call_api::trace_rest_call(&scoped_trace, None, caller, &req_path, StatusCode::LOCKED, Some("privacy_locked"), "");
                    }
                    resp
                }
                Err(response)=>{
                    if is_call_path {
                        let err_code = match response.status() {
                            StatusCode::UNAUTHORIZED => "chua_dang_nhap_app",
                            StatusCode::NOT_FOUND => "khong_ro_tai_khoan",
                            StatusCode::PAYLOAD_TOO_LARGE => "json_qua_lon",
                            StatusCode::BAD_REQUEST => "account_khong_khop",
                            _ => "loi_tin_hieu",
                        };
                        call_api::trace_rest_call(&fallback_trace, None, caller, &req_path, response.status(), Some(err_code), "");
                    }
                    response
                }
            };
            Ok::<_,std::convert::Infallible>(response)
        }
    }));
    (router, app_out)
}

fn error(status: StatusCode, code: &str) -> Response { (status, Json(json!({"error":code}))).into_response() }

/// Hạn đọc trọn thân yêu cầu JSON/âm thanh nhỏ (≤ 64 KiB): client nhỏ giọt từng byte không được giữ task vô hạn.
const BODY_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

enum BodyError { TooLarge, TimedOut }

impl BodyError {
    /// 413 với mã `too_large` do nơi gọi chọn (giữ nguyên mã cũ của từng đường), hoặc 408 khi hết giờ.
    fn response(&self, too_large: &str) -> Response {
        match self {
            Self::TooLarge => error(StatusCode::PAYLOAD_TOO_LARGE, too_large),
            Self::TimedOut => error(StatusCode::REQUEST_TIMEOUT, "het_gio_doc_than"),
        }
    }
}

/// `to_bytes` có hạn giờ: dùng cho MỌI chỗ đọc thân nhỏ vào RAM (JSON, âm thanh ≤ 64 KB). Tải lên lớn có hạn riêng ở `attachment.rs`.
async fn read_body(body: axum::body::Body, limit: usize) -> Result<axum::body::Bytes, BodyError> {
    read_body_within(body, limit, BODY_READ_TIMEOUT).await
}

async fn read_body_within(body: axum::body::Body, limit: usize, within: std::time::Duration) -> Result<axum::body::Bytes, BodyError> {
    match tokio::time::timeout(within, to_bytes(body, limit)).await {
        Ok(Ok(raw)) => Ok(raw),
        Ok(Err(_)) => Err(BodyError::TooLarge),
        Err(_) => Err(BodyError::TimedOut),
    }
}

fn token(headers: &HeaderMap) -> &str {
    let cookie_tok = headers.get_all(header::COOKIE).iter().filter_map(|h| h.to_str().ok())
        .flat_map(|s| s.split(';')).filter_map(|part| part.trim().split_once('='))
        .filter(|(name, _)| name.trim() == "zalo_pc_app").map(|(_, v)| v.trim()).last().unwrap_or("");
    if !cookie_tok.is_empty() { return cookie_tok; }
    if let Some(auth_hdr) = headers.get(header::AUTHORIZATION).and_then(|h| h.to_str().ok()) {
        if let Some(bearer) = auth_hdr.strip_prefix("Bearer ") {
            return bearer.trim();
        }
    }
    if let Some(tok) = headers.get("x-app-token").and_then(|h| h.to_str().ok()) {
        return tok.trim();
    }
    ""
}

fn auth_token_with_ingress(headers: &HeaderMap, ingress: bool) -> &str {
    if ingress { "ingress" } else { token(headers) }
}

fn auth_token<'a>(app: &App, headers: &'a HeaderMap) -> &'a str {
    auth_token_with_ingress(headers, app.ingress_prefix.is_some())
}

fn authenticated(app: &App, headers: &HeaderMap) -> bool {
    app.ingress_prefix.is_some()
        || app.auth.lock().unwrap().validate(token(headers), &app.config.username, auth::now())
}

fn cookie(app: &App, token: &str, seconds: u64) -> String {
    format!("zalo_pc_app={token}; HttpOnly; Path=/; SameSite=Lax; Max-Age={seconds}{}",
        if app.config.cookie_secure { "; Secure" } else { "" })
}

async fn app_status(State(app): State<Arc<App>>, headers: HeaderMap) -> Json<Value> {
    let mut body = if authenticated(&app, &headers) {
        json!({
            "logged_in": true,
            "username": app.config.username,
            "can_change_password": !app.config.managed_by_hash && !app.config.personal_mode,
            "personal_mode": app.config.personal_mode
        })
    } else {
        json!({
            "logged_in": false,
            "username": "",
            "personal_mode": app.config.personal_mode
        })
    };
    if let Some(desktop) = app.config.desktop.as_deref() {
        body["desktop"] = json!(desktop);
    }
    if client_guard::is_ralo_client(&headers) {
        body["client"] = json!(true);
    }
    Json(body)
}

async fn login(State(app): State<Arc<App>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, request: Request) -> Response {
    let raw = match read_body(request.into_body(), MAX_JSON).await {
        Ok(raw) => raw, Err(e) => return e.response("json_qua_lon"),
    };
    let body: Value = match serde_json::from_slice(&raw) {
        Ok(body) => body, Err(_) => return error(StatusCode::BAD_REQUEST, "json_khong_hop_le"),
    };
    if !body.is_object() { return error(StatusCode::BAD_REQUEST, "json_phai_la_object"); }
    // PBKDF2 và giao dịch limiter/phiên nằm trên blocking pool, không chặn runtime.
    tokio::task::spawn_blocking(move || {
        let mut auth = app.auth.lock().unwrap();
        let at = auth::now();
        if auth.blocked(peer.ip(), at, app.config.max_fails) {
            return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":"qua_nhieu_lan_sai","retry_after_seconds":900}))).into_response();
        }
        let username = body.get("username").and_then(Value::as_str);
        let password = body.get("password").and_then(Value::as_str);
        let valid = Auth::verify(username.unwrap_or(""), password.unwrap_or(""), &app.config.username, auth.password(&app.config));
        if !valid || username.is_none() || password.is_none() {
            auth.fail(peer.ip(), at);
            return error(StatusCode::UNAUTHORIZED, "sai_tai_khoan");
        }
        let Ok(token) = auth::random_token() else { return error(StatusCode::SERVICE_UNAVAILABLE, "khong_tao_duoc_phien"); };
        auth.reset(peer.ip());
        auth.sessions.insert(auth::digest(&token), (app.config.username.clone(), auth::now() + app.config.session_seconds));
        auth.persist(&app.config);
        ([(header::SET_COOKIE, cookie(&app, &token, app.config.session_seconds as u64))],
            Json(json!({"ok":true,"username":app.config.username}))).into_response()
    }).await.unwrap()
}

async fn logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    {
        let tok = auth_token(&app, &headers);
        app.privacy.lock().unwrap().lock(tok);
        let cookie_tok = token(&headers);
        let mut auth = app.auth.lock().unwrap();
        if !cookie_tok.is_empty() && auth.sessions.remove(&auth::digest(cookie_tok)).is_some() { auth.persist(&app.config); }
    }
    ([(header::SET_COOKIE, cookie(&app, "", 0))], Json(json!({"ok":true}))).into_response()
}

async fn status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let mode = app.zalo.mode();
    let is_mobile = mode == crate::accounts::SessionMode::Mobile;
    let (pc_logged_in, pc_uid, pc_phonenum, pc_client) = app.zalo.summary();
    let phone_status = app.zalo.mobile.status();
    let receive = app.zalo.receive_status();
    let (logged_in, uid, phonenum, client, keepalive_opened, pc_web_sess) = if is_mobile {
        let mob_logged_in = phone_status.logged_in && phone_status.expired_code.is_none();
        let mob_uid = if mob_logged_in {
            phone_status
                .account_uid
                .clone()
                .or_else(|| phone_status.uid.map(|u| u.to_string()))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let mob_phone = if mob_logged_in {
            app.zalo
                .mobile
                .session_snapshot()
                .and_then(|s| s.login_phone)
                .unwrap_or_default()
        } else {
            String::new()
        };
        let opened: u64 = if mob_logged_in && phone_status.connected { 1_u64 } else { 0_u64 };
        let pc_off = json!({
            "logged_in": false,
            "client": pc_client,
            "health": { "session_type": "pc_web", "receive_valid": false },
            "ws": crate::zalo::ws::Status::off_json(app.zalo.ping_seconds()),
            "sync": "off",
            "sync_error": "",
            "keepalive": "off",
            "session_end_notice": "",
        });
        (mob_logged_in, mob_uid, mob_phone, "mobile", opened, pc_off)
    } else {
        let pc_sess = json!({
            "logged_in": pc_logged_in,
            "client": pc_client,
            "health": receive["health"],
            "ws": receive["ws"],
            "sync": receive["sync"],
            "sync_error": receive["sync_error"],
            "keepalive": app.zalo.keepalive_state(),
            "session_end_notice": app.zalo.session_end_notice(),
        });
        (pc_logged_in, pc_uid, pc_phonenum, pc_client, 0_u64, pc_sess)
    };
    let mut body = json!({
        "version":app.config.version,"login":logged_in,"uid":uid,"phonenum":phonenum,"app_user":app.config.username,
        "sessions":{
            "pc_web":pc_web_sess,
            "phone":phone_status,
        },
        "client":client,"sync":receive["sync"],"sync_error":receive["sync_error"],"ctrl":receive["ctrl"],"ctrl_error":receive["ctrl_error"],"native_app":app.config.native_app,"ui":app.config.ui,
        "deps":{},"engine":info_api::engine(&app),"health":receive["health"],"ws":receive["ws"],"keepalive":{"opened":keepalive_opened,"state":app.zalo.keepalive_state()},"sync_lag_ms":{},"receipts":{}
    });
    body["session_mode"] = json!(mode);
    let notice = app.zalo.session_end_notice();
    if !notice.is_empty() { body["session_notice"] = json!(notice); }
    if !logged_in {
        let uid = {
            let accounts = app.accounts.lock().unwrap();
            if Arc::ptr_eq(&app.zalo, &accounts.root) { accounts.root_uid() }
            else { accounts.additional.iter().find(|(_, r)| Arc::ptr_eq(r, &app.zalo)).map(|(uid, _)| uid.clone()).unwrap_or_default() }
        };
        body["uid"] = json!(uid);
        // Chưa từng chọn chế độ ⇒ không khoá màn đăng nhập vào một kiểu (để người dùng chọn PC/Web/Điện thoại).
        if !uid.is_empty() && !app.accounts.lock().unwrap().metadata.has_mode(&uid) {
            body["session_mode"] = Value::Null;
        }
        if let Some(uid) = app.zalo.mobile.routing_uid() {
            let mode = app.accounts.lock().unwrap().metadata.mode(&uid);
            if mode == crate::accounts::SessionMode::Mobile {
                body["uid"] = json!(uid);
                body["session_mode"] = json!(mode);
            }
        }
    }
    if logged_in {
        let categories = app.zalo.business_categories();
        if !categories.is_empty() {
            body["business_categories"] = json!(categories);
        } else if let Some(receive) = app.zalo.receive() {
            receive.request_business_categories();
        }
    }
    let s2m = app.zalo.send2me_id_any();
    if !s2m.is_empty() {
        body["send2me_id"] = json!(s2m);
    }
    Json(body).into_response()
}

async fn qr_new(State(app): State<Arc<App>>, request: Request) -> Response {
    if !authenticated(&app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let raw = match read_body(request.into_body(), MAX_JSON).await {
        Ok(raw) => raw, Err(e) => return e.response("json_qua_lon"),
    };
    let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    if body.get("add").is_some_and(|value|!value.is_boolean()) {return error(StatusCode::BAD_REQUEST,"add_phai_la_bool");}
    // Gửi kiểu sai ⇒ 400. KHÔNG gửi kiểu (tích hợp HA custom_components/ralo/api.py:289 gửi `{}`) ⇒ giữ hành vi cũ:
    // dùng kiểu của phiên hiện tại (Claude 29/11 — không phá đường đang chạy).
    let client = match body.get("client").filter(|v| !v.is_null()) {
        Some(v) => match v.as_str().and_then(ClientKind::parse) {
            Some(c) => c,
            None => return error(StatusCode::BAD_REQUEST, "client_khong_hop_le"),
        },
        None => ClientKind::parse(app.zalo.summary().3).unwrap_or_default(),
    };
    let user_agent = crate::zalo::qr_login::sanitize_web_user_agent(
        body.get("user_agent").and_then(Value::as_str),
    );
    let add=body["add"].as_bool().unwrap_or(false);
    let known_account = {
        let accounts = app.accounts.lock().unwrap();
        let uid = accounts.selected_uid();
        !uid.is_empty() && accounts.metadata.has_mode(&uid)
    };
    if !add && known_account && client.name() != if app.zalo.mode() == crate::accounts::SessionMode::Web { "web" } else { "pc" } {
        return error(StatusCode::CONFLICT, "kieu_phien_khong_khop_che_do");
    }
    let owner=app.clone();let source=app.zalo.clone();
    app.qr.start(client, user_agent, &app.zalo, add, Box::new(move |session, protocol| {
        account_api::install(&owner, &source, add, session, protocol)
    }));
    Json(json!({"ok":true})).into_response()
}

async fn qr_status(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    ([(header::CACHE_CONTROL, "no-store")], Json(app.qr.status(&app.zalo))).into_response()
}

async fn zalo_logout(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    app.qr.cancel_for(&app.zalo);
    let mut accounts = app.accounts.lock().unwrap();
    if Arc::ptr_eq(&app.zalo, &accounts.root) {
        let uid = accounts.root_uid();
        if !uid.is_empty() && accounts.metadata.remember_root(&uid).is_err() {
            return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_luu_duoc_tai_khoan");
        }
    }
    if app.zalo.logout().is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "khong_xoa_duoc_phien_zalo");
    }
    Json(json!({"ok":true})).into_response()
}

async fn stub(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    error(StatusCode::NOT_IMPLEMENTED, "chua_trien_khai")
}

async fn zalo_stub(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !authenticated(&app, &headers) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    if !app.zalo.has_session() { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"); }
    error(StatusCode::NOT_IMPLEMENTED, "chua_trien_khai")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use axum::{body::Body, http::Request as HttpRequest};
    use futures_util::StreamExt;
    use tower::ServiceExt;

    fn app() -> (Router, crate::test_support::Fixture) {
        let root = crate::test_support::Fixture::new();
        (router(root.config(&[]).unwrap()), root)
    }
    pub(crate) async fn send(app: &Router, method: &str, path: &str, cookie: &str, body: impl Into<Body>) -> (u16, HeaderMap, Value) {
        let mut request = HttpRequest::builder().method(method).uri(path).header(header::COOKIE, cookie).body(body.into()).unwrap();
        request.extensions_mut().insert(ConnectInfo("127.0.0.1:1234".parse::<SocketAddr>().unwrap()));
        let response = app.clone().oneshot(request).await.unwrap();
        let code = response.status().as_u16();
        let headers = response.headers().clone();
        let raw = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (code, headers, if raw.is_empty() { Value::Null } else { serde_json::from_slice(&raw).unwrap() })
    }
    pub(crate) async fn login_ok(app: &Router) -> String {
        let (code, headers, body) = send(app, "POST", "/api/app/login", "", r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await;
        assert_eq!(code, 200);
        assert_eq!(body, json!({"ok":true,"username":"nguoi-thu"}));
        let cookie = headers[header::SET_COOKIE].to_str().unwrap();
        for flag in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=28800"] { assert!(cookie.contains(flag)); }
        cookie.split(';').next().unwrap().to_string()
    }

    /// Thân nhỏ giọt (gửi một khúc rồi im) bị cắt bằng 408 thay vì giữ task vô hạn; thân vượt trần vẫn 413; thân bình thường đọc đủ.
    #[tokio::test]
    async fn body_read_times_out_on_stalled_bodies_and_still_limits_size() {
        use std::time::Duration;
        let stalled = Body::from_stream(futures_util::stream::once(async { Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"{\"a\":")) })
            .chain(futures_util::stream::pending()));
        let began = std::time::Instant::now();
        assert!(matches!(read_body_within(stalled, 1024, Duration::from_millis(300)).await, Err(BodyError::TimedOut)));
        assert!(began.elapsed() < Duration::from_secs(3));
        assert!(matches!(read_body_within(Body::from(vec![0u8; 2048]), 1024, Duration::from_secs(5)).await, Err(BodyError::TooLarge)));
        assert_eq!(read_body_within(Body::from("{}"), 1024, Duration::from_secs(5)).await.ok().as_deref(), Some(b"{}".as_slice()));
        assert_eq!(BodyError::TimedOut.response("x").status(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(BodyError::TooLarge.response("x").status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn cookie_login_status_logout_and_stubs() {
        let (app, _root) = app();
        assert_eq!(send(&app,"GET","/api/app/status","","").await.2, json!({"logged_in":false,"username":"","personal_mode":false}));
        for path in ["/api/status","/api/contacts","/api/calls"] {
            let (code, _, body) = send(&app,"GET",path,"zalo_pc_app=sai","").await;
            assert_eq!((code, body), (401, json!({"error":"chua_dang_nhap_app"})));
        }
        let cookie = login_ok(&app).await;
        assert_eq!(send(&app,"GET","/api/app/status",&cookie,"").await.2, json!({"logged_in":true,"username":"nguoi-thu","can_change_password":true,"personal_mode":false}));
        let (code, _, status) = send(&app,"GET","/api/status",&cookie,"").await;
        assert_eq!(code, 200);
        assert_eq!(status["login"], false);
        assert_eq!(status.as_object().unwrap().len(), 21);
        assert_eq!(send(&app,"GET","/api/contacts",&cookie,"").await.2, json!({"error":"chua_dang_nhap"}));
        for cookie in [cookie.as_str(), ""] { assert_eq!(send(&app,"GET","/api/khong-co",cookie,"").await.0, 404); }
        let (code, headers, body) = send(&app,"POST","/api/app/logout",&cookie,"").await;
        assert_eq!((code, body), (200, json!({"ok":true})));
        assert!(headers[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0, 401);
        assert_eq!(send(&app,"POST","/api/app/logout","","").await.0, 200);
    }

    #[tokio::test]
    async fn wrong_missing_and_wrong_type_then_blocked() {
        let (app, _root) = app();
        for body in [r#"{"username":"sai","password":"mat-khau-gia-de-thu"}"#, r#"{"username":"nguoi-thu","password":"sai"}"#, "{}", r#"{"username":12,"password":true}"#, r#"{"username":"nguoi-thu"}"#] {
            let (code, _, result) = send(&app,"POST","/api/app/login","",body).await;
            assert_eq!((code, result), (401, json!({"error":"sai_tai_khoan"})));
        }
        let (code, _, result) = send(&app,"POST","/api/app/login","",r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await;
        assert_eq!((code, result), (429, json!({"error":"qua_nhieu_lan_sai","retry_after_seconds":900})));
    }

    #[tokio::test]
    async fn successful_login_resets_failures_and_json_is_bounded() {
        let (app, _root) = app();
        for _ in 0..4 { assert_eq!(send(&app,"POST","/api/app/login","","{}").await.0, 401); }
        login_ok(&app).await;
        for _ in 0..4 { assert_eq!(send(&app,"POST","/api/app/login","","{}").await.0, 401); }
        for body in ["{", "[]", "null", ""] { assert_eq!(send(&app,"POST","/api/app/login","",body).await.0, 400); }
        assert_eq!(send(&app,"POST","/api/app/login","","x".repeat(MAX_JSON+1)).await.0, 413);
    }

    #[tokio::test]
    async fn session_restores_over_http_and_logout_persists() {
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[]).unwrap());
        let cookie = login_ok(&app).await;
        drop(app);
        let app = router(root.config(&[]).unwrap());
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0, 200);
        assert_eq!(send(&app,"POST","/api/app/logout",&cookie,"{}").await.0, 200);
        drop(app);
        let app = router(root.config(&[]).unwrap());
        assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.0, 401);
    }

    #[tokio::test]
    async fn loaded_zalo_session_is_independent_of_app_cookie() {
        let root = crate::test_support::Fixture::new();
        crate::storage::write_private_atomic(&root.0.join("session.json"),
            br#"{"zpw_sek":"fake-cookie","uid":123,"phonenum":"fake-phone","client":"pc"}"#).unwrap();
        let app = router(root.config(&[]).unwrap());
        let cookie = login_ok(&app).await;
        let (_, _, status) = send(&app, "GET", "/api/status", &cookie, "").await;
        assert_eq!(status["login"], true);
        assert_eq!(status["client"], "pc");
        assert_eq!(status["uid"], "123");
        assert_eq!(status["phonenum"], "fake-phone");
        let (code, headers, body) = send(&app, "GET", "/api/qr/status", &cookie, "").await;
        assert_eq!(code, 200);
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert_eq!(body, json!({"state":"idle","error":"","wait_seconds":0,"client":"pc","uid":"123","phonenum":"fake-phone"}));
        let (code, _, body) = send(&app, "GET", "/api/calls", &cookie, "").await;
        assert_eq!((code, body), (200, json!({"calls":[],"active":null})));
        let (code, headers, body) = send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await;
        assert_eq!((code, body), (200, json!({"ok":true})));
        assert!(!headers.contains_key(header::SET_COOKIE));
        assert!(!root.0.join("session.json").exists());
        drop(app);
        let app = router(root.config(&[]).unwrap());
        let (_, _, status) = send(&app, "GET", "/api/status", &cookie, "").await;
        assert_eq!(status["login"], false);
        let (code, _, body) = send(&app, "GET", "/api/calls", &cookie, "").await;
        assert_eq!((code, body), (401, json!({"error":"chua_dang_nhap"})));
    }

    #[tokio::test]
    async fn qr_worker_serves_one_request_and_persists_only_after_confirmation() {
        use std::{sync::atomic::{AtomicUsize, Ordering}, time::Duration};
        use tokio::sync::Notify;

        let hits = Arc::new(AtomicUsize::new(0));
        let confirm = Arc::new(Notify::new());
        let fake = crate::test_support::FakeZalo::spawn(Router::new()
            .route("/api/login/reqqr", get({
                let hits = hits.clone();
                move |headers: HeaderMap| {
                    hits.fetch_add(1, Ordering::Relaxed);
                    async move {
                        let host = headers[header::HOST].to_str().unwrap();
                        Json(json!({"error_code":0,"data":{
                            "base64_qr":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aCMsAAAAASUVORK5CYII=",
                            "chk_wait_scan":format!("http://{host}/scan"),"chk_wait_cfirm":format!("http://{host}/confirm"),
                            "qr_timeout":9,"qr_retry":1
                        }}))
                    }
                }
            }))
            .route("/scan", get(|| async { Json(json!({"error_code":0,"data":{}})) }))
            .route("/confirm", get({
                let confirm = confirm.clone();
                move || async move {
                    confirm.notified().await;
                    Json(json!({"error_code":0,"data":{"uid":"fake-uid","dkey":"fake-dkey",
                        "zpw_sek":"fake-cookie","profile":{"phonenum":"fake-phone"}}}))
                }
            }))
            .route("/api/login/getLoginInfo", get(|headers: HeaderMap| async move {
                assert_eq!(headers[header::COOKIE], "zpw_sek=fake-cookie");
                Json(json!({"error_code":0,"data":{"zpw_enk":"fake-key"}}))
            }))).await;

        let root = crate::test_support::Fixture::new();
        let endpoints = ZaloEndpoints::loopback(fake.addr);
        let app = router_with_endpoints(root.config(&[]).unwrap(), endpoints.clone());
        let cookie = login_ok(&app).await;
        let qr_state = |state| {
            let app = &app;
            let cookie = &cookie;
            async move {
                tokio::time::timeout(Duration::from_secs(3), async {
                    loop {
                        let (_, _, body) = send(app, "GET", "/api/qr/status", cookie, "").await;
                        if body["state"] == state { break body; }
                        assert_ne!(body["state"], "error");
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.unwrap()
            }
        };

        for bad in [r#"{"client":"bad"}"#, r#"{"client":24}"#] {
            let (status, _, body) = send(&app, "POST", "/api/qr/new", &cookie, bad).await;
            assert_eq!((status, body), (400, json!({"error":"client_khong_hop_le"})));
        }
        assert_eq!(hits.load(Ordering::Relaxed), 0);

        let (status, _, body) = send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc"}"#).await;
        assert_eq!((status, body), (200, json!({"ok":true})));
        let scanned = qr_state("scanned").await;
        assert_eq!(scanned["client"], "pc");
        assert_eq!(scanned["countdown"], 9);
        assert!(scanned["qr_image"].as_str().unwrap().starts_with("data:image/png;base64,"));
        assert!(!root.0.join("session.json").exists());
        assert_eq!(send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc"}"#).await.2, json!({"ok":true}));
        confirm.notify_one();
        let done = qr_state("done").await;
        assert_eq!(done["uid"], "fake-uid");
        assert_eq!(done["phonenum"], "fake-phone");
        assert!(done.get("qr_image").is_none());
        assert_eq!(hits.load(Ordering::Relaxed), 1);

        let restarted = router_with_endpoints(root.config(&[]).unwrap(), endpoints);
        assert_eq!(send(&restarted, "GET", "/api/status", &cookie, "").await.2["login"], true);

        assert_eq!(send(&app, "POST", "/api/qr/new", &cookie, r#"{"client":"pc"}"#).await.0, 200);
        qr_state("scanned").await;
        assert_eq!(send(&app, "POST", "/api/zalo/logout", &cookie, "{}").await.0, 200);
        confirm.notify_one();
        assert_eq!(qr_state("idle").await["error"], "");
        assert_eq!(send(&app, "GET", "/api/status", &cookie, "").await.2["login"], false);
        assert!(!root.0.join("session.json").exists());
    }

    #[tokio::test]
    async fn secure_cookie_and_all_future_routes_require_auth() {
        let root = crate::test_support::Fixture::new();
        let app = router(root.config(&[("ZALO_PC_APP_COOKIE_SECURE","1")]).unwrap());
        let (code, headers, _) = send(&app,"POST","/api/app/login","",r#"{"username":"nguoi-thu","password":"mat-khau-gia-de-thu"}"#).await;
        assert_eq!(code,200);
        let cookie_header = headers[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie_header.contains("; Secure"));
        let cookie = cookie_header.split(';').next().unwrap();
        for (method, paths, needs_zalo) in [("GET",GET_STUBS,false),("POST",POST_STUBS,false),
            ("GET",GET_ZALO_STUBS,true),("POST",POST_ZALO_STUBS,true)] {
            for path in paths {
                let path = path.replace("{id}","fake-id").replace("{token}","fake-token")
                    .replace("{req_id}","fake-id").replace("{call_id}","123").replace("{action}","fake-action");
                assert_eq!(send(&app,method,&path,"","{}").await.0,401,"{method} {path}");
                let (code, _, body) = send(&app,method,&path,cookie,"{}").await;
                let expected = if needs_zalo { (401, "chua_dang_nhap") } else { (501, "chua_trien_khai") };
                assert_eq!((code,body),(expected.0,json!({"error":expected.1})),"{method} {path}");
            }
        }
        for (method, path) in [
            ("GET", "/api/history-sync/status"),
            ("POST", "/api/history-sync/start"),
            ("POST", "/api/history-sync/cancel"),
            ("POST", "/api/history-sync/retry"),
            ("POST", "/api/history-sync/import"),
            ("GET", "/api/history/search?q=test"),
        ] {
            let (code, _, body) = send(&app, method, path, "", "{}").await;
            assert_eq!((code, body), (401, json!({"error":"chua_dang_nhap_app"})), "{method} {path}");
            let (code, _, body) = send(&app, method, path, cookie, "{}").await;
            assert_eq!((code, body), (401, json!({"error":"chua_dang_nhap"})), "{method} {path}");
        }
        for (method, path) in [
            ("GET", "/api/mobile/secure/2fa/methods"),
            ("POST", "/api/mobile/secure/2fa/select"),
            ("POST", "/api/mobile/secure/2fa/verify"),
        ] {
            assert_eq!(send(&app, method, path, "", "{}").await.0, 401);
        }
        for (method, path) in [("POST","/api/qr/new"),("GET","/api/qr/status"),("POST","/api/zalo/logout")] {
            assert_eq!(send(&app,method,path,"","{}").await.2,json!({"error":"chua_dang_nhap_app"}));
        }
        let (_, headers, _) = send(&app,"POST","/api/app/logout",cookie,"{}").await;
        assert!(headers[header::SET_COOKIE].to_str().unwrap().contains("; Secure"));
    }

    #[tokio::test]
    async fn expired_file_cookie_cannot_authenticate() {
        let root = crate::test_support::Fixture::new();
        let config = root.config(&[]).unwrap();
        let fingerprint = auth::digest(&config.password.encoded);
        let sessions = json!({"fp":&fingerprint[..16],"sessions":{auth::digest("fake-expired-token"):[config.username,auth::now()-1.0]}});
        crate::storage::write_private_atomic(&root.0.join("app_sessions.json"), &serde_json::to_vec(&sessions).unwrap()).unwrap();
        let app = router(config);
        assert_eq!(send(&app,"GET","/api/status","zalo_pc_app=fake-expired-token","").await.0,401);
    }
}

#[cfg(test)]
mod receive_tests;
#[cfg(test)]
mod send_tests;
#[cfg(test)]
mod media_tests;
#[cfg(test)]
mod svc_tests;
#[cfg(test)]
mod call_tests;
#[cfg(test)]
mod account_tests;
#[cfg(test)]
mod account_qr_tests;
#[cfg(test)]
mod legacy_account_tests;
#[cfg(test)]
mod multi_tests;
#[cfg(test)]
mod p0_b1_tests;
#[cfg(test)]
mod wallpaper_tests;
#[cfg(test)]
mod ai_tests;
#[cfg(test)]
mod ai_autoreply_tests;
#[cfg(test)]
mod mefun1_tests;
