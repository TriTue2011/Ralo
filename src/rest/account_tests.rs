use serde_json::{Value, json};
use crate::{storage::write_private_atomic, test_support::Fixture};
use super::{router, tests::{login_ok, send}};

fn seed(root: &Fixture) {
    write_private_atomic(&root.0.join("session.json"), br#"{"uid":"one","zpw_sek":"fake-cookie-one","client":"pc"}"#).unwrap();
    let accounts=crate::accounts::Accounts::open(&root.0,None);
    let dir=accounts.prepare_additional("two").unwrap();
    write_private_atomic(&dir.join("session.json"), br#"{"uid":"two","zpw_sek":"fake-cookie-two","client":"web"}"#).unwrap();
}

#[tokio::test]
async fn legacy_root_and_added_account_route_status_settings_and_logout_independently() {
    let root=Fixture::new();seed(&root);
    let app=router(root.config(&[("ZALO_PC_WS","0")]).unwrap());
    let cookie=login_ok(&app).await;
    for (path,uid,client) in [("/api/status","one","pc"),("/api/status?account=one","one","pc"),("/api/status?account=two","two","web")] {
        let (code,_,value)=send(&app,"GET",path,&cookie,"").await;
        assert_eq!(code,200);assert_eq!(value["uid"],uid);assert_eq!(value["client"],client);
        assert_eq!(value.as_object().unwrap().len(),19);
    }
    let (code,_,_)=send(&app,"POST","/api/settings/devices",&cookie,r#"{"account":"two","mic_url":"test"}"#).await;
    assert_eq!(code,200);
    assert_eq!(send(&app,"GET","/api/settings/devices?account=two",&cookie,"").await.2["devices"]["mic_url"],"test");
    assert_eq!(send(&app,"GET","/api/settings/devices",&cookie,"").await.2["devices"]["mic_url"],"");
    assert_eq!(send(&app,"POST","/api/settings/devices?account=two",&cookie,r#"{"account":"one"}"#).await.0,400);
    assert!(root.0.join("messages.db").is_file());
    assert!(root.0.join("accounts/two/messages.db").is_file());
    assert_eq!(send(&app,"POST","/api/zalo/logout",&cookie,r#"{"account":"two"}"#).await.2,json!({"ok":true}));
    assert_eq!(send(&app,"GET","/api/status",&cookie,"").await.2["login"],true);
    assert_eq!(send(&app,"GET","/api/status?account=two",&cookie,"").await.2["login"],false);
    assert_eq!(send(&app,"GET","/api/calls?account=two",&cookie,"").await.2,json!({"error":"chua_dang_nhap"}));
    assert!(root.0.join("accounts/two/messages.db").is_file());
    assert!(root.0.join("session.json").is_file());
    assert!(!root.0.join("accounts/two/session.json").exists());
    for uid in ["", "..", "%2F", "unknown", &"x".repeat(65)] {
        let path=format!("/api/status?account={uid}");
        let (code,_,body)=send(&app,"GET",&path,&cookie,"").await;
        assert_eq!((code,body),(404,json!({"error":"khong_ro_tai_khoan"})));
        assert_eq!(send(&app,"GET",&path,"","").await.0,401);
    }
    let restarted=router(root.config(&[("ZALO_PC_WS","0")]).unwrap());
    assert_eq!(send(&restarted,"GET","/api/status?account=two",&cookie,"").await.2["login"],Value::Bool(false));
    send(&app,"POST","/api/zalo/logout",&cookie,"{}").await;
}
