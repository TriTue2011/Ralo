use std::{collections::{HashMap, HashSet}, sync::Arc, time::Duration};

use axum::{Json, extract::{Path, Request, State}, http::{Method, StatusCode}, response::{IntoResponse, Response}};
use serde_json::{Value, json};

use super::{App, error, m7_account, send};
use crate::{store::first, zalo::{chat::{Chat, GROUP}, cursor::text}};

const BOARD: &str = "https://groupboard-wpa.api.zalo.me";
const PAGE_SIZE: usize = 20;
const MAX_REMOVE: usize = 10;

struct Poll {
    id: String,
    data: Value,
    voters: HashSet<String>,
}

struct Group {
    name: String,
    members: Vec<(String, String)>,
    total: usize,
    creator: String,
    admins: HashSet<String>,
    complete: bool,
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.trim().parse().ok())
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64() != Some(0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

impl Poll {
    fn from_board(item: &Value) -> Option<Self> {
        let data = &item["data"];
        let id = text(&data["poll_id"]);
        if item["boardType"] != 3 || id.is_empty() {
            return None;
        }
        let voters = array(&data["options"]).iter().flat_map(|o| array(&o["voters"]).iter().map(text)).collect();
        Some(Self { id, data: data.clone(), voters })
    }

    fn summary(&self) -> Value {
        let data = &self.data;
        let options: Vec<_> = array(&data["options"]).iter().map(|o| json!({
            "content":text(&o["content"]),"votes":integer(&o["votes"]).unwrap_or(0),
        })).collect();
        json!({"poll_id":self.id,"question":text(&data["question"]),"closed":truthy(&data["closed"]),
            "anonymous":truthy(&data["is_anonymous"]),"multi":truthy(&data["allow_multi_choices"]),
            "num_vote":integer(&data["num_vote"]).unwrap_or(0),"voted":self.voters.len(),
            "created_time":data["created_time"],"options":options})
    }
}

async fn load(chat: &Chat, book: &crate::zalo::contacts::ContactBook, id: &str) -> Result<(Group, Vec<Poll>), Response> {
    let data = chat.request(true, GROUP, "/api/group/getmg", json!({"grids":[id],"avatar_size":160,
        "member_avatar_size":160,"mpage":1,"mcount":50,"imei":chat.device()})).await
        .map_err(send::upstream)?;
    let g = data.get(id).unwrap_or(&data);
    if !g.is_object() {
        return Err(send::bad("Không đọc được thông tin nhóm"));
    }
    let named: Vec<_> = array(&g["currentMems"]).iter().filter_map(|m| {
        let id = text(&m["id"]);
        (!id.is_empty()).then(|| {
            let name = first(m, &["dName", "zaloName"]);
            let name = if !name.is_empty() && name != id { name } else { book.name("user", &id).unwrap_or_else(|| id.clone()) };
            (id, name)
        })
    }).collect();
    let names: HashMap<_, _> = named.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
    let ids = array(&g["memberIds"]);
    let members = if ids.is_empty() { named.clone() } else {
        ids.iter().map(|member| {
            let id = text(member);
            let name = names.get(id.as_str())
                .filter(|n| !n.is_empty() && **n != id.as_str())
                .map(|n| (*n).to_owned())
                .or_else(|| book.name("user", &id))
                .unwrap_or_else(|| id.clone());
            (id, name)
        }).collect()
    };
    let total = integer(&g["totalMember"]).and_then(|n| usize::try_from(n).ok()).filter(|n| *n != 0).unwrap_or(members.len());
    let group = Group { name: text(&g["name"]), total, creator: text(&g["creatorId"]),
        admins: array(&g["adminIds"]).iter().map(text).collect(),
        complete: !truthy(&g["hasMoreMember"]) && members.len() >= total, members };
    let mut seen = HashSet::new();
    let mut polls = Vec::new();
    for page in 1..=5 {
        let data = chat.request(false, BOARD, "/api/board/list", json!({"group_id":id,"board_type":0,
            "page":page,"count":PAGE_SIZE,"last_id":0,"last_type":0,"imei":chat.device()})).await
            .map_err(send::upstream)?;
        let items = array(&data["items"]);
        let before = polls.len();
        polls.extend(items.iter().filter_map(Poll::from_board).filter(|poll| seen.insert(poll.id.clone())));
        if items.len() < PAGE_SIZE || before == polls.len() {
            break;
        }
    }
    Ok((group, polls))
}

fn filters(polls: &[Poll], body: &Value, group: &Group, own: &str) -> Result<Value, Response> {
    if !body["poll_ids"].is_null() && !body["poll_ids"].is_array() {
        return Err(send::bad("poll_ids phải là danh sách"));
    }
    let requested = array(&body["poll_ids"]);
    let mut chosen = Vec::new();
    if requested.is_empty() {
        chosen.extend(polls.iter().filter(|p| !truthy(&p.data["closed"])));
    } else {
        let mut missing = Vec::new();
        for id in requested.iter().map(text) {
            if let Some(poll) = polls.iter().find(|p| p.id == id) { chosen.push(poll); } else { missing.push(id); }
        }
        if !missing.is_empty() {
            return Err(send::bad(&format!("Không thấy bình chọn: {}", missing.join(", "))));
        }
    }
    let mode = body["mode"].as_str().filter(|s| !s.is_empty()).unwrap_or("none");
    if !matches!(mode, "none" | "any" | "min") {
        return Err(send::bad("mode phải là một trong: none, any, min"));
    }
    let (skipped, usable): (Vec<_>, Vec<_>) = chosen.into_iter().partition(|p| truthy(&p.data["is_anonymous"]));
    if usable.is_empty() {
        return Err(send::bad("Chưa có bình chọn nào dùng được (không có bình chọn, hoặc tất cả đều ẩn danh)"));
    }
    let min_votes = if truthy(&body["min_votes"]) {
        integer(&body["min_votes"]).ok_or_else(|| send::bad("min_votes phải là số nguyên"))?.max(1) as usize
    } else { 1 }.min(usable.len());
    let threshold = match mode { "any" => usable.len(), "min" => min_votes, _ => 1 };
    let mut non_voters = Vec::new();
    let mut protected = Vec::new();
    for (id, name) in &group.members {
        let voted = usable.iter().filter(|p| p.voters.contains(id)).count();
        if voted >= threshold {
            continue;
        }
        let reason = if id == &group.creator { "trưởng nhóm" } else if id == own { "chính tài khoản này" }
            else if group.admins.contains(id) { "phó nhóm" } else { "" };
        let mut member = json!({"id":id,"name":name,"voted":voted});
        if reason.is_empty() { non_voters.push(member); } else {
            member["why"] = json!(reason);
            protected.push(member);
        }
    }
    let skipped: Vec<_> = skipped.into_iter().map(|p| json!({"poll_id":p.id,"question":text(&p.data["question"]),
        "why":"bình chọn ẩn danh: không có danh sách người chọn"})).collect();
    Ok(json!({"mode":mode,"min_votes":min_votes,"polls_used":usable.iter().map(|p| &p.id).collect::<Vec<_>>(),
        "skipped":skipped,"non_voters":non_voters,"protected":protected,"members_total":group.members.len(),
        "members_complete":group.complete,"polls_count":usable.len()}))
}

fn validate_id(id: &str) -> Result<(), Response> {
    if (1..=30).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()) { Ok(()) } else {
        Err(error(StatusCode::NOT_FOUND, "not_found"))
    }
}

pub(super) async fn polls(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    if let Err(response) = validate_id(&id) { return response; }
    match load(&receive.chat, &receive.contacts.book(), &id).await {
        Ok((group, polls)) => Json(json!({"group":{"name":group.name,"members":group.members.len(),
            "total":group.total,"complete":group.complete},"polls":polls.iter().map(Poll::summary).collect::<Vec<_>>()})).into_response(),
        Err(response) => response,
    }
}

pub(super) async fn non_voters(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    if let Err(response) = validate_id(&id) { return response; }
    let body = if request.method() == Method::GET {
        let url = reqwest::Url::parse(&format!("http://local.invalid/?{}", request.uri().query().unwrap_or(""))).unwrap();
        let mut body = json!({});
        let mut ids = Vec::new();
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "poll_ids" => ids.extend(value.split(',').filter(|id| !id.is_empty()).map(str::to_owned)),
                "mode" | "min_votes" => body[key.as_ref()] = json!(value),
                _ => (),
            }
        }
        body["poll_ids"] = json!(ids);
        body
    } else { match send::body(request).await { Ok(body) => body, Err(response) => return response } };
    match load(&receive.chat, &receive.contacts.book(), &id).await.and_then(|(group, polls)| filters(&polls, &body, &group, &receive.chat.own())) {
        Ok(value) => Json(value).into_response(), Err(response) => response,
    }
}

pub(super) async fn remove_members(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    if let Err(response) = validate_id(&id) { return response; }
    let body = match send::body(request).await { Ok(body) => body, Err(response) => return response };
    let chat = &receive.chat;
    let (group, polls) = match load(chat, &receive.contacts.book(), &id).await { Ok(value) => value, Err(response) => return response };
    let result = match filters(&polls, &body, &group, &chat.own()) { Ok(value) => value, Err(response) => return response };
    if body["confirm"] != true { return send::bad("Cần confirm: true để xoá thành viên (không hoàn tác được)"); }
    if !group.complete { return send::bad("Danh sách thành viên của nhóm chưa đủ (nhóm lớn): không xoá theo danh sách thiếu"); }
    let pool: Vec<_> = array(&result["non_voters"]).iter().map(|m| text(&m["id"])).collect();
    let ids: Vec<_> = if body["all"] == true { pool.iter().take(MAX_REMOVE).cloned().collect() } else {
        let ids: Vec<_> = array(&body["member_ids"]).iter().map(text).collect();
        if ids.is_empty() { return send::bad("Chưa chọn thành viên nào"); }
        if ids.len() > MAX_REMOVE {
            return send::bad(&format!("Mỗi lần xoá tối đa {MAX_REMOVE} người (đã chọn {}); xoá từng đợt", ids.len()));
        }
        let invalid: Vec<_> = ids.iter().filter(|id| id.is_empty() || !pool.contains(id)).map(String::as_str).collect();
        if !invalid.is_empty() {
            return send::bad(&format!("Không được xoá (không nằm trong danh sách chưa bình chọn hiện tại, hoặc là trưởng/phó nhóm): {}", invalid.join(", ")));
        }
        ids
    };
    let mut results = Vec::new();
    let mut removed = 0usize;
    for (index, member) in ids.into_iter().enumerate() {
        if index != 0 { tokio::time::sleep(Duration::from_millis(1500)).await; }
        let response = chat.request(true, GROUP, "/api/group/kickout", json!({"grid":id,"members":[member],"imei":chat.device()})).await;
        results.push(match response {
            Ok(_) => { removed += 1; json!({"id":member,"ok":true}) }
            Err(e) => json!({"id":member,"ok":false,"error":e.to_string()}),
        });
    }
    Json(json!({"results":results,"removed":removed,"remaining":pool.len().saturating_sub(removed)})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rest::{send_tests::setup, tests::send}, zalo::crypto};

    #[tokio::test]
    async fn poll_routes_read_fresh_group_and_protect_members_before_kickout() {
        let (app, _root, _fake, capture, cookie) = setup().await;
        let fake_key = "MDEyMzQ1Njc4OWFiY2RlZg==";
        let data = json!({"123":{"name":"fake-group","memberIds":["owner","admin","fake-own","voter","missing"],
            "creatorId":"owner","adminIds":["admin"],"totalMember":5},"items":[
                {"boardType":3,"data":{"poll_id":99,"question":"fake-poll","options":[{"content":"fake-option","votes":1,"voters":["voter"]}]}},
                {"boardType":3,"data":{"poll_id":100,"is_anonymous":true}}]});
        *capture.reply.lock().unwrap() = Some((200, json!({"error_code":0,"data":
            crypto::session_encrypt(fake_key, &json!({"error_code":0,"data":data})).unwrap()})));
        for (method, path) in [("GET", "polls"), ("GET", "poll_non_voters"), ("POST", "remove_members")] {
            let path = format!("/api/group/123/{path}");
            assert_eq!(send(&app, method, &path, "", "{}").await.0, 401);
            assert_eq!(send(&app, method, &format!("{path}?account=unknown"), &cookie, "{}").await.0, 404);
        }
        assert!(capture.calls.lock().unwrap().is_empty());
        let got = send(&app,"GET","/api/group/123/polls",&cookie,"").await;
        assert_eq!(got.0, 200);
        assert_eq!(got.2["group"], json!({"name":"fake-group","members":5,"total":5,"complete":true}));
        assert_eq!(got.2["polls"][0]["voted"], 1);
        let path = "/api/group/123/poll_non_voters";
        let got = send(&app,"GET",path,&cookie,"").await;
        assert_eq!(got.0, 200);
        assert_eq!(got.2["non_voters"], json!([{"id":"missing","name":"missing","voted":0}]));
        assert_eq!(got.2["protected"].as_array().unwrap().len(), 3);
        assert_eq!(got.2["skipped"][0]["poll_id"], "100");
        let filtered = send(&app,"POST",path,&cookie,r#"{"poll_ids":[99]}"#).await;
        assert_eq!(filtered.0, 200);
        assert_eq!(filtered.2["skipped"], json!([]));
        let remove = "/api/group/123/remove_members";
        for body in [r#"{"member_ids":["missing"]}"#, r#"{"confirm":true,"member_ids":["admin","missing"]}"#] {
            assert_eq!(send(&app,"POST",remove,&cookie,body).await.0, 400);
        }
        assert!(capture.calls.lock().unwrap().iter().all(|(_, path, _)| path != "/api/group/kickout"));
        let got = send(&app,"POST",remove,&cookie,r#"{"confirm":true,"member_ids":["missing"]}"#).await;
        assert_eq!((got.0, got.2), (200, json!({"results":[{"id":"missing","ok":true}],"removed":1,"remaining":0})));
        {
            let calls = capture.calls.lock().unwrap();
            assert_eq!(calls.last().unwrap(), &("POST".into(), "/api/group/kickout".into(),
                json!({"grid":"123","members":["missing"],"imei":"fake-device"})));
            assert_eq!(calls[1], ("GET".into(), "/api/board/list".into(), json!({"group_id":"123","board_type":0,
                "page":1,"count":20,"last_id":0,"last_type":0,"imei":"fake-device"})));
        }
        let mut incomplete = data;
        incomplete["123"]["hasMoreMember"] = json!(true);
        *capture.reply.lock().unwrap() = Some((200, json!({"error_code":0,"data":
            crypto::session_encrypt(fake_key, &json!({"error_code":0,"data":incomplete})).unwrap()})));
        let got = send(&app,"POST",remove,&cookie,r#"{"confirm":true,"all":true}"#).await;
        assert_eq!((got.0, got.2), (400, json!({"error":"Danh sách thành viên của nhóm chưa đủ (nhóm lớn): không xoá theo danh sách thiếu"})));
        assert_eq!(capture.calls.lock().unwrap().iter().filter(|(_, path, _)| path == "/api/group/kickout").count(), 1);
    }

    #[tokio::test]
    async fn poll_load_maps_upstream_error_to_502() {
        let (app, _root, _fake, capture, cookie) = setup().await;
        *capture.reply.lock().unwrap() = Some((503, json!({})));
        assert_eq!(send(&app, "GET", "/api/group/123/polls", &cookie, "").await.0, 502);
    }
}
