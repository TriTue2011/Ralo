//! Admin-only, account-scoped Drive operations. No secrets in responses.
use std::sync::Arc;
use axum::{Json, extract::{State, Request}, http::StatusCode, response::{Response, IntoResponse}};
use serde_json::json;
use super::{App, error};
use crate::drive_backup::{Config, Drive};

pub(super) async fn handle(State(app):State<Arc<App>>,request:Request)->Response {
    if let Err(e)=super::backup_api::require_admin(&app,request.headers()){return e;}
    let action=request.uri().path().rsplit('/').next().unwrap_or("").to_owned();
    let get=request.method()==axum::http::Method::GET;
    let body=if get{json!({})}else{match super::send::body(request).await{Ok(v)=>v,Err(e)=>return e}};
    let dir=app.zalo.dir.clone();
    let result=async {
        let _guard=if (get && action=="drive") || matches!(action.as_str(),"sync"|"restore"){None}else{Some(crate::drive_backup::LOCK.lock().await)};
        let mut cfg=Config::load(&dir);
        match action.as_str() {
            "drive" if get=>Ok(cfg.public()),
            "drive"=>{cfg.patch(&body)?;cfg.save(&dir)?;Ok(cfg.public())},
            "authorize"=>{let url=crate::drive_backup::authorization(&mut cfg)?;cfg.save(&dir)?;Ok(json!({"url":url}))},
            "exchange"=>{Drive::google().exchange(&mut cfg,body["code"].as_str().unwrap_or(""),body["state"].as_str().unwrap_or("")).await?;cfg.save(&dir)?;Ok(cfg.public())},
            "files"=>{let d=Drive::google();let token=d.access(&cfg).await?;if cfg.folder.is_empty(){
                let store=app.zalo.receive().ok_or("kho_nhan_tin_chua_san_sang")?.ingress.store.clone();
                let Some(folder)=d.find_folder(&token,store.uid()).await? else{return Ok(json!({"files":[]}));};
                cfg.folder=folder;cfg.save(&dir)?;
            }Ok(json!({"files":d.list(&token,&cfg.folder).await?}))},
            "restore"=>{if body["confirm"].as_bool()!=Some(true){return Err("drive_restore_confirm");}let store=app.zalo.receive().ok_or("kho_nhan_tin_chua_san_sang")?.ingress.store.clone();crate::drive_backup::restore(store,body["id"].as_str().unwrap_or(""),body["password"].as_str().unwrap_or("").to_owned()).await?;Ok(json!({"ok":true}))},
            "sync"=>{let store=app.zalo.receive().ok_or("kho_nhan_tin_chua_san_sang")?.ingress.store.clone();crate::drive_backup::run(store,body["full"].as_bool().unwrap_or(false)).await},
            _=>Err("drive_action"),
        }
    }.await;
    match result {Ok(v)=>([("cache-control","no-store")],Json(v)).into_response(),Err(code)=>error(StatusCode::BAD_REQUEST,code)}
}
