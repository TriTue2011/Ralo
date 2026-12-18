use super::*;
use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering};
use axum::{Router,Json,body::to_bytes,extract::Request,http::HeaderMap,routing::{get,post},response::IntoResponse};
use base64::{Engine as _,engine::general_purpose::STANDARD};
use crate::test_support::FakeZalo;

fn key()->String {STANDARD.encode([b'k';32])}
fn response(value:Value)->Value {json!({"error_code":0,"data":crypto::session_encrypt(&key(),&json!({"error_code":0,"data":value})).unwrap()})}
fn session()->Session {serde_json::from_value(json!({"uid":"fake-own","zpw_sek":"fake-cookie","zpw_enk":key(),"device_id":"fake-device","client":"pc"})).unwrap()}

#[test]
fn group_keeps_top_profiles_and_legacy_members_from_all_wire_shapes() {
    let row=group_row("fake-group",&json!({"name":"Nhóm mẫu","avt":"","totalMember":322,
        "topMember":[{"id":"fake-a","dName":"An Mẫu","avatar":"https://example.invalid/a.png"},{"id":12345,"dName":"Bình Mẫu","avatar":""}],
        "memberIds":["fake-a","fake-b"],"currentMems":[{"id":"fake-c"}],"memVerList":["fake-d_7","fake-b_0"]}));
    assert_eq!(row["top_members"],json!([{"id":"fake-a","name":"An Mẫu","avatar":"https://example.invalid/a.png"},{"id":"12345","name":"Bình Mẫu","avatar":""}]));
    assert_eq!(row["members"],json!(["fake-a","12345"]));
    assert_eq!(row["member_ids"],json!(["fake-a","12345","fake-b","fake-c","fake-d"]));
    assert_eq!(row["member_count"],322);
}

#[test]
fn top_profiles_are_bounded_without_shortening_legacy_member_ids() {
    let members:Vec<Value>=(0..25).map(|i|json!({"id":format!("fake-{i}"),"dName":"Tên ".repeat(100),"avatar":"a".repeat(5000)})).collect();
    let row=group_row("fake-group",&json!({"avt":"https://example.invalid/group.png","topMember":members}));
    assert_eq!(row["top_members"].as_array().unwrap().len(),20);
    assert_eq!(row["members"].as_array().unwrap().len(),25);
    assert!(row["top_members"][0]["name"].as_str().unwrap().chars().count()<=256);
    assert!(row["top_members"][0]["avatar"].as_str().unwrap().len()<=4096);
    assert_eq!(row["avatar"],"https://example.invalid/group.png");
}

#[tokio::test]
async fn two_layer_friends_two_step_groups_raw_id_cache_and_rate_limit() {
    let gets=Arc::new(AtomicUsize::new(0));let posts=Arc::new(AtomicUsize::new(0));let limited=Arc::new(AtomicBool::new(false));
    let fake=FakeZalo::spawn(Router::new()
        .route("/api/social/friend/getfriends",get({let gets=gets.clone();let limited=limited.clone();move |request:Request|{let gets=gets.clone();let limited=limited.clone();async move{
            let n=gets.fetch_add(1,Ordering::Relaxed);
            assert_eq!(request.headers()["Cookie"],"zpw_sek=fake-cookie");
            let url=Url::parse(&format!("http://fake.invalid{}",request.uri())).unwrap();let fields:std::collections::HashMap<_,_>=url.query_pairs().into_owned().collect();
            assert_eq!(fields.get("init").map(String::as_str),if n==0{Some("1")}else{None});
            let body=crypto::postlogin(&json!({"data":fields["params"]}),&key()).unwrap();
            assert_eq!(body,json!({"incInvalid":1,"page":1,"count":20000,"avatar_size":160,"actiontime":0,"imei":"fake-device"}));
            if limited.load(Ordering::Relaxed){StatusCode::TOO_MANY_REQUESTS.into_response()}else{Json(response(json!([{"userId":"fake-peer","displayName":"Bạn giả","avatar":""}]))).into_response()}
        }}}))
        .route("/api/group/getlg/v4",get(||async{Json(response(json!({"gridVerMap":{"fake-raw-group":"42"},"version":1})))}))
        .route("/api/group/getmg-v2",post({let posts=posts.clone();move |headers:HeaderMap,request:Request|{let posts=posts.clone();async move{
            posts.fetch_add(1,Ordering::Relaxed);assert_eq!(headers["Content-Type"],"application/x-www-form-urlencoded");
            let raw=to_bytes(request.into_body(),4096).await.unwrap();
            let form=std::str::from_utf8(&raw).unwrap();let fields:std::collections::HashMap<_,_>=Url::parse(&format!("http://fake.invalid/?{form}")).unwrap().query_pairs().into_owned().collect();
            assert_eq!(crypto::postlogin(&json!({"data":fields["params"]}),&key()).unwrap(),json!({"gridVerMap":"{\"fake-raw-group\":0}"}));
            Json(response(json!({"gridInfoMap":{"fake-raw-group":{"name":"Nhóm giả","totalMember":25,"topMember":[],"memVerList":["fake-peer_1"]}}})))
        }}}))).await;
    let endpoints=ZaloEndpoints::loopback(fake.addr);let mut http=ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap();http.session_cookie("zpw_sek","fake-cookie").unwrap();
    let contacts=Contacts::new(Arc::new(http),endpoints,session(),(24,697));
    let data=contacts.get(false).await.unwrap();assert_eq!(data["friends"]["rows"][0]["id"],"fake-peer");assert_eq!(data["groups"]["rows"][0]["id"],"fake-raw-group");assert_eq!(data["groups"]["rows"][0]["member_count"],25);assert_eq!(data["cached"],false);
    assert_eq!(contacts.get(false).await.unwrap()["cached"],true);assert_eq!(gets.load(Ordering::Relaxed),1);assert_eq!(posts.load(Ordering::Relaxed),1);
    contacts.get(true).await.unwrap();limited.store(true,Ordering::Relaxed);
    assert_eq!(contacts.get(true).await.unwrap()["rate_limited"],true);let n=gets.load(Ordering::Relaxed);
    assert_eq!(contacts.get(true).await.unwrap()["stale"],true);assert_eq!(gets.load(Ordering::Relaxed),n);
}

#[tokio::test]
async fn empty_groups_never_fetch_multi_info_and_inner_errors_are_not_empty_success() {
    let hits=Arc::new(AtomicUsize::new(0));let h=hits.clone();
    let fake=FakeZalo::spawn(Router::new()
        .route("/api/social/friend/getfriends",get(||async{Json(response(json!([])))}))
        .route("/api/group/getlg/v4",get(||async{Json(response(json!({"gridVerMap":{}})))}))
        .route("/api/group/getmg-v2",post(move ||{let h=h.clone();async move{h.fetch_add(1,Ordering::Relaxed);Json(json!({}))}}))).await;
    let endpoints=ZaloEndpoints::loopback(fake.addr);let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
    let contacts=Contacts::new(http,endpoints,session(),(30,695));let data=contacts.get(false).await.unwrap();
    assert_eq!(data["groups"]["rows"],json!([]));assert_eq!(hits.load(Ordering::Relaxed),0);
    let denied=json!({"error_code":0,"data":crypto::session_encrypt(&key(),&json!({"error_code":114,"data":[]})).unwrap()});
    assert_eq!(crypto::postlogin(&denied,&key()),Err(crypto::Error::Inner(Some(114))));
}

#[tokio::test]
async fn profile_batch_uses_encrypted_wire_cache_expiry_and_rate_limit() {
    let hits=Arc::new(AtomicUsize::new(0));let h=hits.clone();
    let fake=FakeZalo::spawn(Router::new().route("/api/social/group/members",get(move |request:Request|{let h=h.clone();async move{
        h.fetch_add(1,Ordering::Relaxed);
        let url=Url::parse(&format!("http://fake.invalid{}",request.uri())).unwrap();
        let fields:std::collections::HashMap<_,_>=url.query_pairs().into_owned().collect();
        let body=crypto::postlogin(&json!({"data":fields["params"]}),&key()).unwrap();
        assert_eq!(body,json!({"friend_pversion_map":["fake-a_0","fake-b_0"]}));
        Json(response(json!({"changed_profiles":{"fake-a":{"displayName":"An Mẫu","avatar":"fake.png"}},"unchanged_profiles":[]})))
    }}))).await;
    let endpoints=ZaloEndpoints::loopback(fake.addr);let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
    let contacts=Contacts::new(http,endpoints,session(),(30,695));let ids=vec!["fake-a".into(),"fake-b".into()];
    let data=contacts.profiles(&ids).await;
    assert_eq!(data["rows"],json!([{"id":"fake-a","name":"An Mẫu","avatar":"fake.png"}]));
    assert_eq!(contacts.profiles(&ids).await["rows"],data["rows"]);assert_eq!(hits.load(Ordering::Relaxed),1);
    assert_eq!(contacts.profiles(&["fake-other".into()]).await["retry_after_seconds"],1);
    {
        let mut cache=contacts.profiles.lock().await;
        for entry in cache.entries.values_mut(){entry.at=Instant::now()-Duration::from_secs(601);}
        cache.next=None;
    }
    assert_eq!(contacts.profiles(&ids).await["rows"],data["rows"]);assert_eq!(hits.load(Ordering::Relaxed),2);
}

#[tokio::test]
async fn slow_profile_does_not_block_contacts_or_queue_more_profile_requests() {
    let started=Arc::new(tokio::sync::Notify::new());let release=Arc::new(tokio::sync::Notify::new());
    let s=started.clone();let r=release.clone();
    let fake=FakeZalo::spawn(Router::new()
        .route("/api/social/group/members",get(move ||{let s=s.clone();let r=r.clone();async move{s.notify_one();r.notified().await;Json(response(json!({"profiles":[]})))}}))
        .route("/api/social/friend/getfriends",get(||async{Json(response(json!([])))}))
        .route("/api/group/getlg/v4",get(||async{Json(response(json!({"gridVerMap":{}})))}))).await;
    let endpoints=ZaloEndpoints::loopback(fake.addr);let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
    let contacts=Arc::new(Contacts::new(http,endpoints,session(),(30,695)));let c=contacts.clone();
    let worker=tokio::spawn(async move{c.profiles(&["fake-a".into()]).await});
    tokio::time::timeout(Duration::from_secs(1),started.notified()).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(1),contacts.get(false)).await.unwrap().is_ok());
    assert_eq!(contacts.profiles(&["fake-b".into()]).await["retry_after_seconds"],1);
    release.notify_one();assert_eq!(worker.await.unwrap()["rows"],json!([]));
}

#[tokio::test]
async fn profile_errors_are_quiet_and_back_off_without_poisoning_contacts() {
    for status in [StatusCode::TOO_MANY_REQUESTS,StatusCode::BAD_GATEWAY] {
        let hits=Arc::new(AtomicUsize::new(0));let h=hits.clone();
        let fake=FakeZalo::spawn(Router::new().route("/api/social/group/members",get(move ||{let h=h.clone();async move{h.fetch_add(1,Ordering::Relaxed);status}}))).await;
        let endpoints=ZaloEndpoints::loopback(fake.addr);let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
        let contacts=Contacts::new(http,endpoints,session(),(30,695));
        let data=contacts.profiles(&["fake-a".into()]).await;
        assert_eq!(data["rows"],json!([]));assert_eq!(data["retry_after_seconds"],if status==StatusCode::TOO_MANY_REQUESTS{60}else{15});
        assert!(contacts.profiles(&["fake-a".into()]).await["retry_after_seconds"].as_u64().unwrap()>0);
        assert_eq!(hits.load(Ordering::Relaxed),1);
    }
}

#[tokio::test]
async fn profile_lookup_has_a_deadline_and_the_cache_never_exceeds_5000_entries() {
    let fake=FakeZalo::spawn(Router::new().route("/api/social/group/members",get(||async{
        tokio::time::sleep(Duration::from_secs(10)).await;Json(response(json!({})))
    }))).await;
    let endpoints=ZaloEndpoints::loopback(fake.addr);let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
    let contacts=Contacts::new(http,endpoints,session(),(30,695));
    let data=tokio::time::timeout(Duration::from_secs(6),contacts.profiles(&["fake-slow".into()])).await.unwrap();
    assert_eq!(data,json!({"rows":[],"retry_after_seconds":15}));

    let fake=FakeZalo::spawn(Router::new().route("/api/social/group/members",get(||async{Json(response(json!({"changed_profiles":{}})))}))).await;
    let endpoints=ZaloEndpoints::loopback(fake.addr);let http=Arc::new(ZaloHttp::new(endpoints.clone(),"fake-agent").unwrap());
    let contacts=Contacts::new(http,endpoints,session(),(30,695));
    {
        let mut cache=contacts.profiles.lock().await;
        for i in 0..5000 {cache.entries.insert(format!("fake-old-{i}"),profiles::Entry {row:None,at:Instant::now()});}
    }
    assert_eq!(contacts.profiles(&["fake-new".into()]).await["rows"],json!([]));
    let cache=contacts.profiles.lock().await;assert_eq!(cache.entries.len(),5000);assert!(cache.entries.contains_key("fake-new"));
}

#[tokio::test]
async fn fetch_profile_v2_uses_getprofiles_post_contract() {
    let seen = Arc::new(tokio::sync::Mutex::new(None::<Value>));
    let cap = seen.clone();
    let fake = FakeZalo::spawn(Router::new().route("/api/social/friend/getprofiles/v2", post(move |request: Request| {
        let cap = cap.clone();
        async move {
            let raw = to_bytes(request.into_body(), 4096).await.unwrap();
            let form = std::str::from_utf8(&raw).unwrap();
            let fields: std::collections::HashMap<_, _> = Url::parse(&format!("http://fake.invalid/?{form}")).unwrap().query_pairs().into_owned().collect();
            let body = crypto::postlogin(&json!({"data": fields["params"]}), &key()).unwrap();
            *cap.lock().await = Some(body);
            Json(response(json!({"changed_profiles": {"99999": {"displayName": "Khach La V2", "userId": "99999"}}})))
        }
    }))).await;
    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
    let contacts = Contacts::new(http, endpoints, session(), (24, 697));
    let name = contacts.fetch_profile_v2("99999").await.unwrap();
    assert_eq!(name, "Khach La V2");
    assert_eq!(seen.lock().await.clone().unwrap(), json!({
        "phonebook_version": 0,
        "friend_pversion_map": ["99999_0"],
        "avatar_size": 160,
        "language": "vi",
        "show_online_status": 1,
        "imei": "fake-device"
    }));
}

#[tokio::test]
async fn fetch_profiles_v2_batch_posts_version_map_returns_raw_and_maps_429() {
    let seen = Arc::new(tokio::sync::Mutex::new(None::<Value>));
    let cap = seen.clone();
    let fake = FakeZalo::spawn(Router::new().route("/api/social/friend/getprofiles/v2", post(move |request: Request| {
        let cap = cap.clone();
        async move {
            let raw = to_bytes(request.into_body(), 4096).await.unwrap();
            let form = std::str::from_utf8(&raw).unwrap();
            let fields: std::collections::HashMap<_, _> = Url::parse(&format!("http://fake.invalid/?{form}")).unwrap().query_pairs().into_owned().collect();
            let body = crypto::postlogin(&json!({"data": fields["params"]}), &key()).unwrap();
            *cap.lock().await = Some(body);
            Json(response(json!({"phonebook_version": 7, "changed_profiles": {"111": {"displayName": "An", "userId": "111"}}, "unchanged_profiles": {"222": {"avatar": "b.png"}}})))
        }
    }))).await;
    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
    let contacts = Contacts::new(http, endpoints, session(), (24, 697));
    let raw = contacts.fetch_profiles_v2_batch(&["111_3".to_owned(), "222_0".to_owned()], 7).await.unwrap();
    assert_eq!(raw["phonebook_version"], 7);
    assert_eq!(raw["changed_profiles"]["111"]["displayName"], "An");
    assert_eq!(raw["unchanged_profiles"]["222"]["avatar"], "b.png");
    assert_eq!(seen.lock().await.clone().unwrap(), json!({
        "phonebook_version": 7,
        "friend_pversion_map": ["111_3", "222_0"],
        "avatar_size": 160,
        "language": "vi",
        "show_online_status": 1,
        "imei": "fake-device"
    }));
    // 429 → "rate_limited" (không lẫn với "upstream"), để handler giữ phần đã đồng bộ.
    let fake = FakeZalo::spawn(Router::new().route("/api/social/friend/getprofiles/v2", post(|| async {
        StatusCode::TOO_MANY_REQUESTS.into_response()
    }))).await;
    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
    let contacts = Contacts::new(http, endpoints, session(), (24, 697));
    assert_eq!(contacts.fetch_profiles_v2_batch(&["111_3".to_owned()], 7).await, Err("rate_limited".to_owned()));
}

#[test]
fn contact_book_empty_friend_name_falls_back_to_profile() {
    let book = ContactBook::default();
    book.update_contacts(&json!({
        "friends": {"rows": [{"id": "12345", "name": ""}]},
        "groups": {"rows": []}
    }));
    book.remember_profile("12345", "Ten Hop Le");
    assert_eq!(book.name("user", "12345").as_deref(), Some("Ten Hop Le"));
    assert_eq!(book.display_name("user", "12345", "own", ""), "Ten Hop Le");
}

#[test]
fn classify_contact_meta_detects_cloud_bot_oa_verified_and_ignores_plain_numeric_type() {
    let normal = classify_contact_meta(&json!({"userId": "u1", "type": 1, "oaInfo": {}, "oaStatus": 0, "verifyStatus": 0, "status": "hi"}), false, false);
    assert!(normal.is_empty());
    let mut normal_obj = json!({"id": "u1"});
    normal.attach_to_value(&mut normal_obj);
    assert_eq!(normal_obj, json!({"id": "u1"}));

    let cloud = classify_contact_meta(&json!({"userId": "s2m"}), true, false);
    assert_eq!(cloud, ContactMeta::cloud());

    let bot = classify_contact_meta(&json!({"userId": "bot-1", "isZaloBot": 1, "description": "Tro ly\nAI"}), false, false);
    assert!(bot.is_bot && bot.is_oa && bot.verified);
    assert_eq!(bot.account_kind, "bot");
    assert_eq!(bot.description, "Tro lyAI");

    let oa = classify_contact_meta(&json!({"userId": "oa-1", "oaInfo": {"description": "Trang chinh thuc"}, "status": "ignored"}), false, false);
    assert!(oa.is_oa && !oa.is_bot && oa.verified);
    assert_eq!(oa.account_kind, "oa");
    assert_eq!(oa.description, "Trang chinh thuc");

    let page_oa = classify_contact_meta(&json!({"uidFrom": "oa-2"}), false, true);
    assert!(page_oa.is_oa && page_oa.verified);
    assert_eq!(page_oa.account_kind, "oa");

    let verified = classify_contact_meta(&json!({"userId": "v-1", "isVerified": "yes", "bio": "x".repeat(250)}), false, false);
    assert!(!verified.is_oa && !verified.is_bot && verified.verified);
    assert_eq!(verified.account_kind, "verified");
    assert_eq!(verified.description.chars().count(), 200);

    let mut merged = ContactMeta::oa();
    merged.merge(&ContactMeta::bot());
    assert_eq!(merged.account_kind, "bot");
    merged.merge(&ContactMeta::cloud());
    assert_eq!(merged.account_kind, "cloud");
}

#[test]
fn contact_book_tracks_send2me_and_special_metadata_before_and_after_sync() {
    let book = ContactBook::default();
    book.set_send2me_id("cloud-999");
    assert_eq!(book.send2me_id(), "cloud-999");
    assert!(book.is_send2me("cloud-999"));
    assert_eq!(book.contact_status("user", "cloud-999", "own"), "cloud");
    assert_eq!(book.name("user", "cloud-999").as_deref(), Some(MY_DOCUMENTS_NAME));

    book.remember_meta("oa-1", ContactMeta::oa());
    book.remember_meta("bot-1", ContactMeta::bot());
    assert_eq!(book.contact_status("user", "oa-1", "own"), "oa");
    assert_eq!(book.contact_status("user", "bot-1", "own"), "bot");
    assert!(book.is_oa_or_bot("oa-1"));
    assert!(book.is_oa_or_bot("bot-1"));
    assert!(!book.is_oa_or_bot("cloud-999"));
    assert_eq!(book.special_contacts().len(), 3);
}

#[tokio::test]
async fn contacts_get_prepends_my_documents_and_preserves_oa_bot_fields() {
    let fake = FakeZalo::spawn(Router::new()
        .route("/api/social/friend/getfriends", get(|| async {
            Json(response(json!([
                {"userId": "bot-1", "displayName": "Zalo Bot", "avatar": "", "isZaloBot": true, "oaInfo": {"description": "Bot ho tro"}},
                {"userId": "peer-1", "displayName": "Ban A", "avatar": ""}
            ])))
        }))
        .route("/api/group/getlg/v4", get(|| async { Json(response(json!({"gridVerMap": {}}))) }))).await;
    let endpoints = ZaloEndpoints::loopback(fake.addr);
    let http = Arc::new(ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap());
    let s2m_session: Session = serde_json::from_value(json!({
        "uid": "fake-own", "zpw_sek": "fake-cookie", "zpw_enk": key(),
        "device_id": "fake-device", "client": "pc", "send2me_id": "cloud-999"
    })).unwrap();
    let contacts = Contacts::new(http, endpoints, s2m_session, (24, 697));
    let data = contacts.get(false).await.unwrap();
    let rows = data["friends"]["rows"].as_array().unwrap();
    assert_eq!(rows[0]["id"], "cloud-999");
    assert_eq!(rows[0]["name"], MY_DOCUMENTS_NAME);
    assert_eq!(rows[0]["is_cloud"], true);
    assert_eq!(rows[0]["account_kind"], "cloud");
    assert_eq!(rows[1]["id"], "bot-1");
    assert_eq!(rows[1]["is_bot"], true);
    assert_eq!(rows[1]["is_oa"], true);
    assert_eq!(rows[1]["description"], "Bot ho tro");
    assert!(rows[2].get("is_oa").is_none());
    assert_eq!(contacts.book().contact_status("user", "cloud-999", "fake-own"), "cloud");
    assert_eq!(contacts.book().contact_status("user", "bot-1", "fake-own"), "bot");
}

#[test]
fn fallback_group_name_uses_members_or_short_id_and_never_placeholder() {
    let members: Vec<String> = vec![
        "Bạn".into(),
        PLACEHOLDER_GROUP.into(),
        PLACEHOLDER_GROUP_MEMBER.into(),
        "987654321".into(),
        " An ".into(),
        "an".into(),
        "Bình".into(),
        "Chi".into(),
        "Dũng".into(),
    ];
    let joined = fallback_group_name(&members, "987654321");
    assert_eq!(joined, UNNAMED_GROUP_NAME);
    assert_ne!(joined, PLACEHOLDER_GROUP);
    assert!(!joined.contains("An") && !joined.contains("Bình") && !joined.contains("Chi"));

    assert_eq!(
        fallback_group_name(&["Nguyễn Thử".into()], "7300000000000005728"),
        "Nhóm (chưa có tên)"
    );

    let self_only = vec!["Bạn".to_owned()];
    assert_eq!(fallback_group_name(&self_only, "group-987654"), UNNAMED_GROUP_NAME);
    assert_eq!(fallback_group_name(&self_only, "   "), UNNAMED_GROUP_NAME);
    assert_eq!(fallback_group_name(&[], "group-123456"), UNNAMED_GROUP_NAME);
    assert_eq!(fallback_group_name(&[], ""), UNNAMED_GROUP_NAME);
}

#[test]
fn contact_book_add_group_and_name_work_before_ready_while_group_ids_stays_none() {
    let book = ContactBook::default();
    assert!(!book.ready());
    assert!(book.group_ids().is_none());

    book.add_group("90001", UNNAMED_GROUP_NAME);
    assert!(book.name("group", "90001").is_none());
    assert!(is_placeholder_name(UNNAMED_GROUP_NAME));

    book.add_group("90001", "  Nhóm Dự Án  ");
    assert_eq!(book.name("group", "90001").as_deref(), Some("Nhóm Dự Án"));
    assert!(book.group_ids().is_none());
}

#[test]
fn contact_book_clear_resets_session_data_and_preserves_hooks() {
    let book = ContactBook::default();
    let ensure_hits = Arc::new(AtomicUsize::new(0));
    let ensure_hits_hook = Arc::clone(&ensure_hits);
    book.set_ensurer(Arc::new(move |_| {
        ensure_hits_hook.fetch_add(1, Ordering::Relaxed);
    }));

    let fix = crate::test_support::Fixture::new();
    let id_map = Arc::new(crate::mobile::id_map::IdMapStore::open(&fix.0));
    id_map
        .upsert_manual(
            crate::mobile::id_map::IdKind::User,
            "5000000001",
            "2002",
            None,
            1_700_000_000.0,
        )
        .unwrap();
    book.set_id_map(id_map);
    book.set_own_mobile_uid("1001");
    book.set_send2me_id("s2m_a");
    book.update_contacts(&json!({
        "friends": {
            "rows": [
                {
                    "id": "f1",
                    "name": "Bạn Một",
                    "avatar": "https://example.invalid/f1.png"
                }
            ]
        },
        "groups": {
            "rows": [
                {
                    "id": "g1",
                    "name": "Nhóm Một"
                }
            ]
        }
    }));
    book.remember_profile("u99", "Secret Name");
    book.remember_meta("oa1", ContactMeta::oa());

    assert!(book.ready());
    assert!(book.synced_at() > 0.0);
    assert!(book.friend_ids().is_some_and(|s| s.contains("f1")));
    assert!(book.group_ids().is_some_and(|s| s.contains("g1")));
    assert_eq!(book.name("user", "f1").as_deref(), Some("Bạn Một"));
    assert_eq!(book.name("group", "g1").as_deref(), Some("Nhóm Một"));
    assert_eq!(book.name("user", "u99").as_deref(), Some("Secret Name"));
    assert_eq!(
        book.avatar("f1").as_deref(),
        Some("https://example.invalid/f1.png")
    );
    assert_eq!(book.meta("oa1"), Some(ContactMeta::oa()));
    assert_eq!(book.send2me_id(), "s2m_a");
    assert_eq!(book.canonicalize_user_id("1001", "own_a"), "own_a");
    assert_eq!(book.canonicalize_user_id("2002", "own_a"), "5000000001");

    book.clear();

    assert!(!book.ready());
    assert_eq!(book.synced_at(), 0.0);
    assert!(book.send2me_id().is_empty());
    assert!(book.friend_ids().is_none());
    assert!(book.group_ids().is_none());
    assert!(book.name("user", "f1").is_none());
    assert!(book.name("group", "g1").is_none());
    assert!(book.name("user", "u99").is_none());
    assert!(book.avatar("f1").is_none());
    assert!(book.meta("oa1").is_none());
    assert_eq!(book.canonicalize_user_id("1001", "own_b"), "1001");
    assert_eq!(book.canonicalize_user_id("2002", "own_b"), "5000000001");

    book.ensure_profiles(&["x".to_owned()]);
    assert_eq!(ensure_hits.load(Ordering::Relaxed), 1);
}

#[test]
fn profile_preserves_distinct_name_aliases_and_omits_duplicates() {
    let row = profiles::profile(
        &json!({
            "userId": "u-dung",
            "displayName": "Biệt danh",
            "dName": "Dũng Pro",
            "zaloName": "Dũng",
            "avatar": "a.png"
        }),
        "",
    )
    .unwrap();
    assert_eq!(row["id"], "u-dung");
    assert_eq!(row["name"], "Biệt danh");
    assert_eq!(row["dName"], "Dũng Pro");
    assert_eq!(row["zaloName"], "Dũng");
    assert_eq!(row["avatar"], "a.png");
    assert!(row.get("displayName").is_none());

    let same = profiles::profile(
        &json!({
            "userId": "u-an",
            "displayName": "An",
            "dName": "An",
            "zaloName": "An",
            "avatar": "a.png"
        }),
        "",
    )
    .unwrap();
    assert_eq!(same, json!({"id": "u-an", "name": "An", "avatar": "a.png"}));
}

#[test]
fn group_row_and_friend_rows_preserve_zalo_name_when_display_name_differs() {
    let group = group_row(
        "g-alias",
        &json!({
            "name": "Nhóm Alias",
            "topMember": [
                {"id": "u-1", "displayName": "Biệt danh nhóm", "zaloName": "Tên Zalo", "avatar": "a.png"}
            ]
        }),
    );
    assert_eq!(group["top_members"][0]["id"], "u-1");
    assert_eq!(group["top_members"][0]["name"], "Biệt danh nhóm");
    assert_eq!(group["top_members"][0]["zaloName"], "Tên Zalo");
    assert!(group["top_members"][0].get("displayName").is_none());

    let friends = friend_rows(
        &json!([
            {"userId": "u-1", "displayName": "Biệt danh bạn", "zaloName": "Tên Zalo", "avatar": "a.png"}
        ]),
        "",
    );
    assert_eq!(friends.len(), 1);
    assert_eq!(friends[0]["id"], "u-1");
    assert_eq!(friends[0]["name"], "Biệt danh bạn");
    assert_eq!(friends[0]["zaloName"], "Tên Zalo");
    assert!(friends[0].get("displayName").is_none());
}

#[test]
fn contact_book_clear_resets_session_data_and_keeps_hooks() {
    let root = crate::test_support::Fixture::new();
    let book = ContactBook::default();
    book.set_ensurer(Arc::new(|_| {}));
    book.set_id_map(Arc::new(crate::mobile::id_map::IdMapStore::open(&root.0)));
    book.set_own_mobile_uid("100");
    book.set_send2me_id("999");
    book.update_contacts(&json!({"friends":{"rows":[{"id":"201","name":"An","avatar":"https://example.invalid/a.png"}]},"groups":{"rows":[{"id":"301","name":"Nhom"}]}}));
    book.remember_profile("202", "Binh");
    book.remember_avatar("202", "https://example.invalid/b.png");
    book.remember_meta("201", ContactMeta::oa());

    assert!(book.ready());
    assert!(book.friend_ids().is_some());
    assert!(book.group_ids().is_some());

    book.clear();

    assert!(!book.ready());
    assert_eq!(book.synced_at(), 0.0);
    assert!(book.send2me_id().is_empty());
    assert!(book.friend_ids().is_none());
    assert!(book.group_ids().is_none());
    assert!(book.name("user", "202").is_none());
    assert!(book.avatar("202").is_none());
    assert!(book.meta("201").is_none());

    let inner = book.0.read().unwrap();
    assert!(inner.ensurer.is_some());
    assert!(inner.id_map.is_some());
    assert!(inner.own_mobile_uid.is_empty());
}
