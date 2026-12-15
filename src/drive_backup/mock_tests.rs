//! End-to-end HTTP fixtures: no Google requests or live credentials.
use super::*;
use axum::{Router, routing::{get, post, put}, extract::{State, Path as AxPath, Query}, response::IntoResponse, http::StatusCode};
use std::collections::BTreeMap;
#[derive(Default)]
struct Server { files:BTreeMap<String,(Value,Vec<u8>)>, pending:Value, count:u64, fail:bool, wrong_size:bool, puts:u32 }
type Shared=Arc<Mutex<Server>>;
async fn start()->(Drive,Shared,tokio::task::JoinHandle<()>) {
    let state=Shared::default();
    let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin=format!("http://{}",listener.local_addr().unwrap());let location=format!("{origin}/session");
    let app=Router::new().route("/token",post(||async{axum::Json(json!({"access_token":"fixture"}))}))
        .route("/upload/files",post(move|State(s):State<Shared>,axum::Json(v):axum::Json<Value>|{let location=location.clone();async move{s.lock().await.pending=v;([("location",location)],"{}")}}))
        .route("/session",put(|State(s):State<Shared>,bytes:axum::body::Bytes|async move{
            let mut s=s.lock().await;s.puts+=1;if s.fail{
                // The server drops a successful HTTP response midway: upload acknowledgement is uncertain.
                let chunks=vec![Ok::<_,io::Error>(axum::body::Bytes::from_static(b"{\"id\":")),Err(io::Error::other("fixture connection reset"))];
                return axum::response::Response::new(axum::body::Body::from_stream(futures_util::stream::iter(chunks)));
            }
            s.count+=1;let id=format!("f{}",s.count);let mut meta=s.pending.clone();meta["id"]=json!(id);meta["size"]=json!(bytes.len().to_string());
            s.files.insert(id.clone(),(meta,bytes.to_vec()));axum::Json(json!({"id":id})).into_response()
        }))
        .route("/api/files",get(|State(s):State<Shared>,Query(q):Query<BTreeMap<String,String>>|async move{
            let s=s.lock().await;
            if q.get("q").is_some_and(|q|q.starts_with("name =")){axum::Json(json!({"files":[{"id":"folder"}]}))}
            else{axum::Json(json!({"files":s.files.values().map(|(v,_)|v).collect::<Vec<_>>()}))}
        }))
        .route("/api/files/{id}",get(|State(s):State<Shared>,AxPath(id):AxPath<String>,Query(q):Query<BTreeMap<String,String>>|async move{
            let s=s.lock().await;let Some((v,b))=s.files.get(&id) else{return StatusCode::NOT_FOUND.into_response();};
            if q.get("alt").is_some(){b.clone().into_response()}else{let mut v=v.clone();if s.wrong_size{v["size"]=json!("999999");}axum::Json(v).into_response()}
        }).delete(|State(s):State<Shared>,AxPath(id):AxPath<String>|async move{s.lock().await.files.remove(&id);StatusCode::NO_CONTENT}))
        .with_state(state.clone());
    let task=tokio::spawn(async move{axum::serve(listener,app).await.unwrap();});
    (Drive{api:format!("{origin}/api"),upload:format!("{origin}/upload"),token:format!("{origin}/token"),..Drive::google()},state,task)
}
fn config()->Config{Config{folder:"folder".into(),keep:1,interval_minutes:30,..Config::default()}}
#[tokio::test]
async fn cursor_rotation_restore_and_portable_media() {
    let (drive,remote,task)=start().await;let root=crate::test_support::Fixture::new();
    let store=Arc::new(crate::store::Store::open(&root.0,"test").unwrap());let mut cfg=config();
    let media_dir=root.0.join(format!("m7-downloads-{}",crate::auth::digest("test")));fs::create_dir(&media_dir).unwrap();fs::write(media_dir.join("abcdef"),b"photo").unwrap();
    cfg.delete_local=true;store.record("user","peer",&json!({"id":"1","content":"one","timestamp":1000})).unwrap();
    let full=run_with(&store,&mut cfg,true,&drive).await.unwrap();let cursor=cfg.cursor;assert!(cursor>0);assert!(!media_dir.join("abcdef").exists());assert!(cfg.media.contains_key("abcdef"));
    store.record("user","peer",&json!({"id":"2","content":"late","timestamp":1})).unwrap();
    let delta=run_with(&store,&mut cfg,false,&drive).await.unwrap();assert!(cfg.cursor>cursor);
    // Simulate a fresh installation: locate its existing folder and recover media mapping.
    let fresh=crate::test_support::Fixture::new();let fresh_store=Arc::new(crate::store::Store::open(&fresh.0,"test").unwrap());let mut fresh_cfg=config();fresh_cfg.folder.clear();
    restore_with(fresh_store.clone(),delta["id"].as_str().unwrap(),String::new(),&drive,&mut fresh_cfg).await.unwrap();
    assert_eq!(fresh_store.thread_message_count("user","peer").unwrap(),2);assert_eq!(fresh_cfg.media["abcdef"].remote_size,5);
    hydrate_with(&fresh.0,"test",&["abcdef".into()],&drive).await.unwrap();assert_eq!(fs::read(fresh.0.join(format!("m7-downloads-{}",crate::auth::digest("test"))).join("abcdef")).unwrap(),b"photo");
    run_with(&store,&mut cfg,true,&drive).await.unwrap();
    let s=remote.lock().await;assert!(!s.files.contains_key(full["id"].as_str().unwrap()));assert!(!s.files.contains_key(delta["id"].as_str().unwrap()));
    assert_eq!(s.files.values().filter(|(v,_)|v["appProperties"]["kind"]=="full").count(),1);
    assert_eq!(s.files.values().filter(|(v,_)|v["appProperties"]["kind"]=="manifest").count(),1);drop(s);task.abort();
}
#[tokio::test]
async fn failed_or_unconfirmed_upload_preserves_local_and_cursor() {
    let (drive,remote,task)=start().await;let root=crate::test_support::Fixture::new();let store=Arc::new(crate::store::Store::open(&root.0,"test").unwrap());let mut cfg=config();cfg.delete_local=true;
    let dir=root.0.join(format!("m7-downloads-{}",crate::auth::digest("test")));fs::create_dir(&dir).unwrap();let path=dir.join("abcd");fs::write(&path,b"only local copy").unwrap();
    store.record("user","peer",&json!({"id":"1","content":"new"})).unwrap();
    remote.lock().await.fail=true;assert!(run_with(&store,&mut cfg,true,&drive).await.is_err());assert_eq!(cfg.cursor,0);assert!(path.exists());assert!(cfg.media.is_empty());assert_eq!(remote.lock().await.puts,3);
    remote.lock().await.fail=false;remote.lock().await.wrong_size=true;
    assert!(run_with(&store,&mut cfg,true,&drive).await.is_err());assert_eq!(cfg.cursor,0);assert!(path.exists());assert!(cfg.media.is_empty());
    remote.lock().await.wrong_size=false;run_with(&store,&mut cfg,true,&drive).await.unwrap();assert!(cfg.cursor>0);assert!(!path.exists());task.abort();
}
#[tokio::test]
async fn encrypted_restore_wrong_password_does_not_change_database() {
    let (drive,_,task)=start().await;let root=crate::test_support::Fixture::new();let store=Arc::new(crate::store::Store::open(&root.0,"test").unwrap());let mut cfg=config();cfg.password="fixture password".into();
    store.record("user","peer",&json!({"id":"1","content":"original"})).unwrap();let backup=run_with(&store,&mut cfg,true,&drive).await.unwrap();
    store.record("user","peer",&json!({"id":"2","content":"after"})).unwrap();
    assert_eq!(restore_with(store.clone(),backup["id"].as_str().unwrap(),"wrong".into(),&drive,&mut cfg).await.unwrap_err(),"drive_password_or_integrity");
    assert_eq!(store.thread_message_count("user","peer").unwrap(),2);
    restore_with(store.clone(),backup["id"].as_str().unwrap(),"fixture password".into(),&drive,&mut cfg).await.unwrap();assert_eq!(store.thread_message_count("user","peer").unwrap(),2);task.abort();
}

#[test]
fn drive_mode_suppresses_persistent_local_schedule() {
    let root=crate::test_support::Fixture::new();let store=crate::store::Store::open(&root.0,"test").unwrap();
    let mut cfg=config();cfg.enabled=true;cfg.save(&root.0).unwrap();
    assert!(crate::backup::maybe_run_scheduled(&store,&root.0,2_000_000_000.0).is_none());
    assert!(!root.0.join("backups").exists());
}

#[tokio::test]
async fn three_devices_merge_dedup_blob_cache_and_wrong_password() {
    let (drive,remote,task)=start().await;
    let a=crate::test_support::Fixture::new();let b=crate::test_support::Fixture::new();let c=crate::test_support::Fixture::new();
    let sa=Arc::new(crate::store::Store::open(&a.0,"shared").unwrap());
    let sb=Arc::new(crate::store::Store::open(&b.0,"shared").unwrap());
    let sc=Arc::new(crate::store::Store::open(&c.0,"shared").unwrap());
    let mut ca=config();let mut cb=config();let mut cc=config();
    sa.record("user","peer",&json!({"raw":{"msgId":"a","cliMsgId":"ca"},"text":"from A"})).unwrap();
    run_with(&sa,&mut ca,true,&drive).await.unwrap();
    let aid=ca.device_id.clone();let aseq=ca.sequence;
    sb.record("user","peer",&json!({"raw":{"msgId":"b"},"text":"from B"})).unwrap();
    run_with(&sb,&mut cb,true,&drive).await.unwrap();run_with(&sa,&mut ca,false,&drive).await.unwrap();
    assert_ne!(ca.device_id,cb.device_id);assert_eq!(Config::load(&a.0).device_id,aid);
    for st in [&sa,&sb]{assert_eq!(st.thread_message_count("user","peer").unwrap(),2);}
    assert!(remote.lock().await.files.values().any(|(v,_)|v["appProperties"]["device"]==aid && v["appProperties"]["sequence"]==aseq.to_string()));
    let root=a.0.join(format!("m7-downloads-{}",crate::auth::digest("shared")));fs::create_dir(&root).unwrap();
    fs::write(root.join("abcd"),b"office fixture").unwrap();fs::write(root.join("abce"),b"office fixture").unwrap();ca.delete_local=true;
    run_with(&sa,&mut ca,false,&drive).await.unwrap();assert!(!root.join("abcd").exists());
    assert_eq!(remote.lock().await.files.values().filter(|(v,_)|v["appProperties"]["kind"]=="media").count(),1);
    run_with(&sc,&mut cc,false,&drive).await.unwrap();assert_eq!(sc.thread_message_count("user","peer").unwrap(),2);
    assert!(cc.readers.contains_key(&aid));assert!(cc.readers.contains_key(&cb.device_id));
    let cache=c.0.join(format!("m7-downloads-{}",crate::auth::digest("shared")));
    hydrate_with(&c.0,"shared",&["abcd".into()],&drive).await.unwrap();assert_eq!(fs::read(cache.join("abcd")).unwrap(),b"office fixture");
    let id=cc.media["abcd"].id.clone();let saved=remote.lock().await.files.remove(&id).unwrap();
    hydrate_with(&c.0,"shared",&["abcd".into()],&drive).await.unwrap(); // cached, remote unavailable
    remote.lock().await.files.insert(id,saved);fs::remove_dir_all(&cache).unwrap();
    hydrate_with(&c.0,"shared",&["abcd".into()],&drive).await.unwrap();assert!(cache.join("abcd").exists());
    fs::write(cache.join("abcf"),b"older").unwrap();
    super::shared::evict(&cache,10,15,"ffff",&[ ("abcd".into(),MediaEntry{id:"blob".into(),fingerprint:super::shared::fingerprint(&cache.join("abcd")).unwrap(),..MediaEntry::default()}),("abcf".into(),MediaEntry{id:"blob".into(),fingerprint:super::shared::fingerprint(&cache.join("abcf")).unwrap(),..MediaEntry::default()}) ].into_iter().collect()).unwrap();assert!(cache.join("abcf").exists());assert!(!cache.join("abcd").exists());
    let before=remote.lock().await.files.len();cc.password="wrong".into();
    assert_eq!(run_with(&sc,&mut cc,false,&drive).await.unwrap_err(),"drive_password_or_integrity");
    assert_eq!(remote.lock().await.files.len(),before);assert_eq!(sc.thread_message_count("user","peer").unwrap(),2);
    task.abort();
}

#[test]
fn tombstone_and_recall_survive_stale_full_segments() {
    let a=crate::test_support::Fixture::new();let b=crate::test_support::Fixture::new();
    let sa=crate::store::Store::open(&a.0,"same").unwrap();let sb=crate::store::Store::open(&b.0,"same").unwrap();
    let msg=json!({"raw":{"msgId":"m","cliMsgId":"client"},"text":"original"});
    sa.record("user","peer",&msg).unwrap();let first=a.0.join("first");let c=sa.drive_delta(0,&first).unwrap();
    sb.drive_merge(&first).unwrap();sb.drive_merge(&first).unwrap();assert_eq!(sb.thread_message_count("user","peer").unwrap(),1);
    sa.change_message("user","peer",&json!({"globalMsgId":"m"}),false).unwrap();
    let recall=a.0.join("recall");sa.drive_delta(c,&recall).unwrap();sb.drive_merge(&recall).unwrap();sb.drive_merge(&first).unwrap();
    let exported=b.0.join("export");sb.drive_delta(0,&exported).unwrap();assert!(fs::read_to_string(&exported).unwrap().contains("recalled"));
    let conn=rusqlite::Connection::open(a.0.join("messages.db")).unwrap();conn.execute("DELETE FROM messages",[]).unwrap();drop(conn);
    let deleted=a.0.join("deleted");sa.drive_delta(0,&deleted).unwrap();sb.drive_merge(&deleted).unwrap();sb.drive_merge(&first).unwrap();
    assert_eq!(sb.thread_message_count("user","peer").unwrap(),0);
}

#[test]
fn tombstones_match_client_server_keys_even_before_content() {
    let a=crate::test_support::Fixture::new();let b=crate::test_support::Fixture::new();let c=crate::test_support::Fixture::new();
    let sa=crate::store::Store::open(&a.0,"same").unwrap();
    let sb=crate::store::Store::open(&b.0,"same").unwrap();
    let sc=crate::store::Store::open(&c.0,"same").unwrap();
    sa.record("user","peer",&json!({"raw":{"msgId":"server","cliMsgId":"client"},"text":"original"})).unwrap();
    sb.record("user","peer",&json!({"raw":{"msgId":"client"},"text":"original"})).unwrap();
    let first=a.0.join("first");let cursor=sa.drive_delta(0,&first).unwrap();
    let local=b.0.join("local");sb.drive_delta(0,&local).unwrap();
    assert_ne!(serde_json::from_str::<Value>(fs::read_to_string(&first).unwrap().trim()).unwrap()["dedup_key"],serde_json::from_str::<Value>(fs::read_to_string(&local).unwrap().trim()).unwrap()["dedup_key"]);
    // Delete before B has ever received A's content or learned its server key.
    let conn=rusqlite::Connection::open(a.0.join("messages.db")).unwrap();conn.execute("DELETE FROM messages",[]).unwrap();drop(conn);
    let deleted=a.0.join("deleted");sa.drive_delta(cursor,&deleted).unwrap();
    sb.drive_merge(&deleted).unwrap();sb.drive_merge(&first).unwrap();
    assert_eq!(sb.thread_message_count("user","peer").unwrap(),0);
    // A new machine receives the tombstone first, then an older client-key snapshot.
    sc.drive_merge(&deleted).unwrap();sc.drive_merge(&local).unwrap();
    assert_eq!(sc.thread_message_count("user","peer").unwrap(),0);
}

#[test]
fn connected_drive_blocks_all_retention_including_exceptions() {
    for enabled in [false,true] {
        let root=crate::test_support::Fixture::new();let store=crate::store::Store::open(&root.0,"same").unwrap();
        for thread in ["ordinary","exception"] {
            for id in ["1","2"] {store.record("user",thread,&json!({"id":id,"time":1,"text":"old"})).unwrap();}
        }
        store.update_retention(&json!({"messages_days":1,"keep_user_days":1,"keep_group_days":1,"max_per_thread":1,"exceptions":[{"thread_type":"user","thread_id":"exception","days":1}]})).unwrap();
        let mut cfg=Config::default();cfg.enabled=enabled;
        if !enabled {cfg.refresh_token="connected".into();}cfg.save(&root.0).unwrap();
        let delta=root.0.join("delta");let cursor=store.drive_delta(0,&delta).unwrap();
        assert_eq!(store.prune_preview(2_000_000_000.0).unwrap(),0);
        assert_eq!(store.prune(2_000_000_000.0).unwrap(),0);
        assert_eq!(store.drive_delta(cursor,&delta).unwrap(),cursor);
        assert_eq!(store.thread_message_count("user","exception").unwrap(),2);
    }
}

#[tokio::test]
async fn hydrated_cache_survives_manifest_pull_then_evicts() {
    let (drive,_remote,task)=start().await;
    let a=crate::test_support::Fixture::new();let c=crate::test_support::Fixture::new();
    let sa=Arc::new(crate::store::Store::open(&a.0,"shared").unwrap());let sc=Arc::new(crate::store::Store::open(&c.0,"shared").unwrap());
    let mut ca=config();let mut cc=config();
    sa.record("user","peer",&json!({"id":"1","text":"media"})).unwrap();
    let root=a.0.join(format!("m7-downloads-{}",crate::auth::digest("shared")));fs::create_dir(&root).unwrap();
    for key in ["abcd","abce"] {fs::write(root.join(key),b"office fixture").unwrap();}
    run_with(&sa,&mut ca,true,&drive).await.unwrap();run_with(&sc,&mut cc,false,&drive).await.unwrap();
    cc.cache_bytes=14;cc.save(&c.0).unwrap();
    hydrate_with(&c.0,"shared",&["abcd".into()],&drive).await.unwrap();
    let local=Config::load(&c.0).media["abcd"].fingerprint.clone();
    assert!(!local.is_empty());
    // Ensure the publisher has a different mtime; do not construct a matching fingerprint.
    fs::File::options().write(true).open(root.join("abcd")).unwrap().set_times(fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH+Duration::from_secs(100))).unwrap();
    run_with(&sa,&mut ca,false,&drive).await.unwrap();
    cc=Config::load(&c.0);run_with(&sc,&mut cc,false,&drive).await.unwrap();
    assert_eq!(cc.media["abcd"].fingerprint,local);
    hydrate_with(&c.0,"shared",&["abce".into()],&drive).await.unwrap();
    let cache=c.0.join(format!("m7-downloads-{}",crate::auth::digest("shared")));
    assert!(!cache.join("abcd").exists());assert_eq!(fs::read(cache.join("abce")).unwrap(),b"office fixture");
    task.abort();
}
