use super::*;

pub(super) async fn get_proxy(State(app):State<Arc<App>>,headers:HeaderMap)->Response {
    if !authenticated(&app,&headers){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    Json(app.proxy.public()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::{send,login_ok};
    #[tokio::test]
    async fn rest_mutations_and_errors_never_echo_proxy_credentials() {
        let root=crate::test_support::Fixture::new();let app=router(root.config(&[]).unwrap());
        for method in ["GET","POST"] {assert_eq!(send(&app,method,"/api/proxy","","{}").await.0,401);}
        let cookie=login_ok(&app).await;
        let public=send(&app,"POST","/api/proxy",&cookie,r#"{"action":"add","url":"http://fake-user:fake-proxy-secret@192.0.2.1:3128"}"#).await;
        assert_eq!(public.0,200);assert!(!public.2.to_string().contains("fake-proxy-secret"));
        let id=public.2["items"][0]["id"].as_str().unwrap();
        for (action,active) in [("activate",id),("deactivate",""),("activate",id),("remove","")] {
            let response=send(&app,"POST","/api/proxy",&cookie,json!({"action":action,"id":id}).to_string()).await;
            assert_eq!(response.0,200);assert_eq!(response.2["active"],active);assert!(!response.2.to_string().contains("fake-proxy-secret"));
        }
        for body in [json!({"action":"add","url":"http://fake-user:fake-proxy-secret@bad:99999"}),json!({"action":"unknown"})] {
            let response=send(&app,"POST","/api/proxy",&cookie,body.to_string()).await;
            assert_eq!(response.0,400);assert!(!response.2.to_string().contains("fake-proxy-secret"));
        }
        let result=send(&app,"POST","/api/proxy",&cookie,r#"{"action":"test","url":"invalid proxy"}"#).await;
        assert_eq!(result.0,200);assert_eq!(result.2["ok"],false);
    }
}

pub(super) async fn post_proxy(State(app):State<Arc<App>>,request:Request)->Response {
    if !authenticated(&app,request.headers()){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let body=match send::body(request).await{Ok(b)=>b,Err(e)=>return e};
    if body["action"]=="test" {
        let url=app.proxy.url_of(body["id"].as_str().unwrap_or(""));
        let raw=url.map(Value::String).unwrap_or_else(||body.get("url").cloned().unwrap_or(json!("")));
        let url=match crate::proxy::validate(&raw){Ok(url)=>url,Err(code)=>return Json(json!({"ok":false,"error":code})).into_response()};
        return Json(crate::zalo::http::test_proxy(&url, &app.zalo.effective_user_agent()).await).into_response();
    }
    match app.proxy.update(&body){Ok(value)=>Json(value).into_response(),Err(code)=>error(StatusCode::BAD_REQUEST,code)}
}
