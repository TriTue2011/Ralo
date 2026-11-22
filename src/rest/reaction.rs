use std::sync::Arc;

use axum::{Json, extract::{Request, State}, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::json;

use super::{App, error, m7_account};

pub(super) async fn list(State(app): State<Arc<App>>, request: Request) -> Response {
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(error) => return error };
    let url = reqwest::Url::parse(&format!("http://local.invalid/?{}", request.uri().query().unwrap_or(""))).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
    let kind = query.get("thread_type").map(|value| value.as_ref()).filter(|value| !value.is_empty()).unwrap_or("user");
    let thread = query.get("thread_id").map(|value| value.as_ref()).unwrap_or("");
    if !matches!(kind, "user" | "group") || thread.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu thread_type/thread_id");
    }
    let reactions = receive.ingress.reactions.clone();
    let (kind, thread) = (kind.to_owned(), thread.to_owned());
    let value = tokio::task::spawn_blocking(move || {
        json!({"reactions":reactions.for_thread(&kind, &thread),"thread_id":thread,"type":kind})
    }).await.unwrap();
    Json(value).into_response()
}

#[cfg(test)]
mod tests {
    use std::{sync::atomic::{AtomicBool, Ordering}, time::Duration};

    use axum::{Router, http::HeaderMap, routing::get};
    use serde_json::Value;

    use super::*;
    use crate::{accounts::Accounts, rest::{router_with_endpoints, tests::{login_ok, send}},
        storage::write_private_atomic, test_support::{FakeZalo, Fixture}, zalo::http::ZaloEndpoints};

    #[tokio::test]
    async fn reactions_from_ctrl_are_scoped_persisted_and_can_be_removed() {
        let remove = Arc::new(AtomicBool::new(false));
        let fake = FakeZalo::spawn(Router::new().route("/ctrl/", get({ let remove = remove.clone(); move |headers: HeaderMap| {
            let remove = remove.clone();
            async move {
                let data = if headers["cookie"] == "zpw_sek=fake-two" {
                    json!({"reacts":[{"idTo":"0","uidFrom":"peer","content":{"rMsg":[
                        {"rMsgId":"message","rIcon":if remove.load(Ordering::Relaxed){""}else{"heart"}}
                    ]}}],"reactGroups":[{"idTo":"peer","uidFrom":"peer","msgId":"message","icon":"group-icon"}]})
                } else { json!({}) };
                Json(json!({"error_code":0,"data":data}))
            }
        }}))).await;
        let root = Fixture::new();
        let other = Accounts::open(&root.0,None).prepare_additional("two").unwrap();
        for (dir, uid) in [(&root.0, "one"), (&other, "two")] {
            let session = json!({"uid":uid,"zpw_sek":format!("fake-{uid}"),"client":"pc",
                "poll_ctl_urls":[format!("http://{}/ctrl",fake.addr)]});
            write_private_atomic(&dir.join("session.json"), session.to_string().as_bytes()).unwrap();
        }
        let app = router_with_endpoints(root.config(&[("ZALO_PC_WS","0")]).unwrap(), ZaloEndpoints::loopback(fake.addr));
        let cookie = login_ok(&app).await;
        let path = "/api/reaction/list?thread_id=peer";
        assert_eq!(send(&app, "GET", path, "", "").await.0, 401);
        assert_eq!(send(&app, "GET", &format!("{path}&account=unknown"), &cookie, "").await.0, 404);
        assert_eq!(send(&app, "GET", "/api/reaction/list?account=two", &cookie, "").await.0, 400);
        let selected = format!("{path}&account=two");
        async fn await_reactions(app: &Router, path: &str, cookie: &str, expected: Value) {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let (code, _, data) = send(app, "GET", path, cookie, "").await;
                    assert_eq!(code, 200);
                    if data["reactions"] == expected { break; }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.unwrap();
        }
        let expected = json!({"message":{"peer":"heart"}});
        await_reactions(&app, &selected, &cookie, expected.clone()).await;
        assert_eq!(crate::zalo::reaction::Reactions::open(&other, "two").for_thread("user", "peer"), expected);
        assert_eq!(send(&app, "GET", &format!("{path}&account=one"), &cookie, "").await.2,
            json!({"reactions":{},"thread_id":"peer","type":"user"}));
        assert_eq!(send(&app, "GET", &format!("{selected}&thread_type=group"), &cookie, "").await.2["reactions"],
            json!({"message":{"peer":"group-icon"}}));
        remove.store(true, Ordering::Relaxed);
        await_reactions(&app, &selected, &cookie, json!({})).await;
    }
}
