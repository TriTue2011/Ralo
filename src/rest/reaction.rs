use std::sync::Arc;

use axum::{Json, extract::{Request, State}, http::StatusCode, response::{IntoResponse, Response}};
use serde_json::json;

use super::{App, error};

pub(super) async fn list(State(app): State<Arc<App>>, request: Request) -> Response {
    let ingress = match super::receive::local_ingress(&app, request.headers()) { Ok(value) => value, Err(error) => return error };
    let url = reqwest::Url::parse(&format!("http://local.invalid/?{}", request.uri().query().unwrap_or(""))).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().collect();
    let kind = query.get("thread_type").map(|value| value.as_ref()).filter(|value| !value.is_empty()).unwrap_or("user");
    let thread = query.get("thread_id").map(|value| value.as_ref()).unwrap_or("");
    if !matches!(kind, "user" | "group") || thread.is_empty() {
        return error(StatusCode::BAD_REQUEST, "thieu thread_type/thread_id");
    }
    let reactions = ingress.reactions.clone();
    let (kind, thread) = (kind.to_owned(), thread.to_owned());
    let id_map_opt = (app.zalo.mode() == crate::accounts::SessionMode::Mobile)
        .then(|| app.zalo.mobile.id_map());
    let (canonical, aliases) = if let Some(ref id_map) = id_map_opt {
        let id_kind = if kind == "group" {
            crate::mobile::id_map::IdKind::Group
        } else {
            crate::mobile::id_map::IdKind::User
        };
        let canonical = id_map.canonical_id(id_kind, &thread);
        let mut aliases = id_map.alias_ids(id_kind, &thread);
        if aliases.is_empty() {
            aliases.push(thread.clone());
        }
        (if canonical.is_empty() { thread.clone() } else { canonical }, Some(aliases))
    } else {
        (thread.clone(), None)
    };
    let value = tokio::task::spawn_blocking(move || {
        let mut map = if let Some(aliases) = aliases {
            reactions.for_threads(&kind, &aliases)
        } else {
            reactions.for_thread(&kind, &thread)
        };
        if let Some(ref id_map) = id_map_opt
            && let Some(msgs_obj) = map.as_object_mut()
        {
            for senders_val in msgs_obj.values_mut() {
                if let Some(senders_obj) = senders_val.as_object_mut() {
                    let old = std::mem::take(senders_obj);
                    for (sender, icon) in old {
                        let canon_sender = id_map.canonical_id(crate::mobile::id_map::IdKind::User, &sender);
                        if canon_sender == sender || !senders_obj.contains_key(&canon_sender) {
                            senders_obj.insert(canon_sender, icon);
                        }
                    }
                }
            }
        }
        json!({"reactions":map,"thread_id":canonical,"type":kind})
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

    #[tokio::test]
    async fn ws_cmd_612_real_wire_reactions_persist_and_return_via_api_reaction_list() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio_tungstenite::{accept_async, tungstenite::Message as WsMessage};
        use crate::zalo::ws;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel::<()>();
        let fake_ws = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            let key = STANDARD.encode([b'x'; 32]);
            socket.send(WsMessage::Binary(ws::encode(1, 1, &json!({"key": key})))).await.unwrap();

            let frame_user = json!({
                "data": {
                    "reacts": [
                        {
                            "actionId": "9001001",
                            "cliMsgId": "c9001001",
                            "idTo": "0",
                            "msgId": "9001001",
                            "msgType": "chat.reaction",
                            "ts": "1793984355844",
                            "uidFrom": "2006620018766825736",
                            "content": json!({
                                "rIcon": "/-heart",
                                "rMsg": [{"cMsgID": 1793984341001_u64, "gMsgID": "8537370937379", "msgType": 1}],
                                "rType": 5,
                                "source": 6
                            }).to_string()
                        },
                        {
                            "actionId": "9001002",
                            "cliMsgId": "c9001002",
                            "idTo": "7602591761395115371",
                            "msgId": "9001002",
                            "msgType": "chat.reaction",
                            "ts": "1793984355844",
                            "uidFrom": "0",
                            "content": json!({
                                "rIcon": ":-h",
                                "rMsg": [{"cMsgID": 1793984341063_u64, "gMsgID": "8460448471161", "msgType": 5}],
                                "rType": 20,
                                "source": 6
                            }).to_string()
                        }
                    ],
                    "reactGroups": []
                }
            });
            socket
                .send(WsMessage::Binary(ws::encode(612, 0, &json!({"encrypt": 0, "data": frame_user.to_string()}))))
                .await
                .unwrap();

            let frame_group = json!({
                "data": {
                    "reacts": [],
                    "reactGroups": [
                        {
                            "actionId": "9001003",
                            "cliMsgId": "c9001003",
                            "idTo": "7500000000000006113",
                            "msgId": "9001003",
                            "msgType": "chat.reaction",
                            "ts": "1793984355845",
                            "uidFrom": "2006620018766825736",
                            "content": json!({
                                "rMsg": [{"cMsgID": 1793984341099_u64, "gMsgID": "8537370937399", "msgType": 1}],
                                "rType": 3,
                                "source": 6
                            }).to_string()
                        }
                    ]
                }
            });
            socket
                .send(WsMessage::Binary(ws::encode(612, 1, &json!({"encrypt": 0, "data": frame_group.to_string()}))))
                .await
                .unwrap();

            loop {
                tokio::select! {
                    _ = &mut done_rx => break,
                    frame = socket.next() => {
                        match frame {
                            Some(Ok(WsMessage::Ping(p))) => { let _ = socket.send(WsMessage::Pong(p)).await; }
                            Some(Ok(WsMessage::Close(_))) | None => break,
                            _ => {}
                        }
                    }
                }
            }
        });

        let root = Fixture::new();
        let session = json!({
            "uid": "fake-own",
            "zpw_sek": "fake-cookie",
            "zpw_enk": STANDARD.encode([b'x'; 32]),
            "client": "pc",
            "ws_endpoint": [format!("ws://{ws_addr}/ws")]
        });
        write_private_atomic(&root.0.join("session.json"), session.to_string().as_bytes()).unwrap();

        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "1")]).unwrap(),
            ZaloEndpoints::loopback(ws_addr),
        );
        let cookie = login_ok(&app).await;

        async fn await_reactions(app: &Router, path: &str, cookie: &str, expected: Value) {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let (code, _, data) = send(app, "GET", path, cookie, "").await;
                    assert_eq!(code, 200);
                    if data["reactions"] == expected {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }

        let expected_peer = json!({"8537370937379": {"2006620018766825736": "/-heart"}});
        let expected_self_thread = json!({"8460448471161": {"fake-own": ":-h"}});
        let expected_group = json!({"8537370937399": {"2006620018766825736": "/-strong"}});

        await_reactions(&app, "/api/reaction/list?thread_type=user&thread_id=2006620018766825736", &cookie, expected_peer.clone()).await;
        await_reactions(&app, "/api/reaction/list?thread_type=user&thread_id=7602591761395115371", &cookie, expected_self_thread.clone()).await;
        await_reactions(&app, "/api/reaction/list?thread_type=group&thread_id=7500000000000006113", &cookie, expected_group.clone()).await;

        let persisted = crate::zalo::reaction::Reactions::open(&root.0, "fake-own");
        assert_eq!(persisted.for_thread("user", "2006620018766825736"), expected_peer);
        assert_eq!(persisted.for_thread("user", "7602591761395115371"), expected_self_thread);
        assert_eq!(persisted.for_thread("group", "7500000000000006113"), expected_group);

        let _ = done_tx.send(());
        drop(app);
        let _ = fake_ws.await;
    }
}
