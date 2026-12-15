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

fn poll_options(data: &Value) -> &[Value] {
    let opts = array(&data["options"]);
    if !opts.is_empty() {
        opts
    } else {
        array(&data["answers"])
    }
}

impl Poll {
    fn is_closed(&self) -> bool {
        if truthy(&self.data["closed"])
            || truthy(&self.data["isClosed"])
            || truthy(&self.data["is_closed"])
            || integer(&self.data["state"]) == Some(2_i64)
        {
            return true;
        }
        let end = integer(&self.data["endAt"])
            .or_else(|| integer(&self.data["expiredTime"]))
            .unwrap_or(0_i64);
        if end > 0_i64 {
            let end_ms = if end > 1_000_000_000_000_i64 {
                end
            } else {
                end.saturating_mul(1000_i64)
            };
            let now_ms = (crate::auth::now() * 1000.0) as i64;
            return end_ms <= now_ms;
        }
        false
    }

    fn is_anonymous(&self) -> bool {
        truthy(&self.data["is_anonymous"])
            || truthy(&self.data["isAnonymous"])
            || truthy(&self.data["isHideVotePreview"])
            || truthy(&self.data["hide_vote_preview"])
    }

    fn is_multi(&self) -> bool {
        truthy(&self.data["allow_multi_choices"])
            || truthy(&self.data["allowMultiChoices"])
            || truthy(&self.data["isMultiChoice"])
    }

    fn num_vote(&self) -> i64 {
        let top = integer(&self.data["num_vote"])
            .or_else(|| integer(&self.data["numVote"]))
            .unwrap_or(0_i64);
        if top > 0_i64 {
            return top;
        }
        poll_options(&self.data)
            .iter()
            .map(|o| {
                integer(&o["votes"])
                    .or_else(|| integer(&o["totalVote"]))
                    .or_else(|| integer(&o["numVote"]))
                    .unwrap_or(0_i64)
                    .max(0_i64)
            })
            .sum()
    }

    fn from_board(item: &Value) -> Option<Self> {
        let data = &item["data"];
        let id = text(&data["poll_id"]);
        if item["boardType"] != 3 || id.is_empty() {
            return None;
        }
        let voters = array(&data["options"]).iter().flat_map(|o| array(&o["voters"]).iter().map(text)).collect();
        Some(Self { id, data: data.clone(), voters })
    }

    fn from_board_any(item: &Value) -> Option<Self> {
        let has_type = ["boardType", "topicType", "type"].iter().any(|k| !item[*k].is_null());
        let is_poll = ["boardType", "topicType", "type"].iter().any(|k| integer(&item[*k]) == Some(3_i64));
        if !is_poll && (has_type || (item.get("poll_id").is_none() && item.get("pollId").is_none())) {
            return None;
        }
        let parse_obj = |val: &Value| -> Option<Value> {
            if val.is_object() {
                Some(val.clone())
            } else {
                val.as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok())
                    .filter(Value::is_object)
            }
        };
        let data = parse_obj(&item["data"])
            .or_else(|| parse_obj(&item["params"]))
            .unwrap_or_else(|| item.clone());
        let id = ["poll_id", "pollId", "id"]
            .iter()
            .map(|k| text(&data[*k]))
            .chain(["poll_id", "pollId", "id"].iter().map(|k| text(&item[*k])))
            .find(|s| !s.is_empty())?;
        fn voter_id(v: &Value) -> String {
            let direct = text(v);
            if !direct.is_empty() {
                direct
            } else if v.is_object() {
                first(v, &["uid", "id", "userId", "user_id"])
            } else {
                String::new()
            }
        }
        let voters: HashSet<String> = poll_options(&data)
            .iter()
            .flat_map(|o| {
                array(&o["voters"])
                    .iter()
                    .chain(array(&o["usersVote"]).iter())
                    .chain(array(&o["usersVoteProfile"]).iter())
                    .map(voter_id)
            })
            .chain(array(&data["voters"]).iter().map(voter_id))
            .chain(array(&data["votedUids"]).iter().map(voter_id))
            .filter(|s| !s.is_empty())
            .collect();
        Some(Self { id, data, voters })
    }

    fn summary(&self) -> Value {
        let data = &self.data;
        let options: Vec<_> = poll_options(data).iter().map(|o| json!({
            "content":first(o, &["content", "title"]),
            "votes":integer(&o["votes"])
                .or_else(|| integer(&o["totalVote"]))
                .or_else(|| integer(&o["numVote"]))
                .unwrap_or(0_i64),
        })).collect();
        let created_time = if !data["created_time"].is_null() {
            data["created_time"].clone()
        } else if !data["createdTime"].is_null() {
            data["createdTime"].clone()
        } else {
            data["createAt"].clone()
        };
        json!({"poll_id":self.id,"question":text(&data["question"]),"closed":self.is_closed(),
            "anonymous":self.is_anonymous(),"multi":self.is_multi(),
            "num_vote":self.num_vote(),"voted":self.voters.len(),
            "created_time":created_time,"options":options})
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

async fn load_mobile(app: &App, raw_id: &str) -> Result<(u64, i32, String, Group, Vec<Poll>), Response> {
    validate_id(raw_id)?;
    let id_map = app.zalo.mobile.id_map();
    let wire_gid = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::Group, raw_id);
    if crate::mobile::id_map::is_pc_id(&wire_gid) {
        return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
    }
    let gid_u32 = wire_gid
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|&n| n > 0_u32)
        .ok_or_else(|| send::bad("group_id phai la so"))?;
    let gid = gid_u32 as i32;
    let (session_gen, session) = app
        .zalo
        .mobile
        .session_with_gen()
        .filter(|(_, s)| !s.is_expired())
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"))?;
    let active_uid = app.zalo.active_uid().filter(|s| !s.trim().is_empty());
    let sess_uid_str = session.uid.to_string();
    let canon_user = |raw: &str| -> String {
        let t = raw.trim();
        if t.is_empty() {
            return String::new();
        }
        if t == sess_uid_str
            && let Some(ref active) = active_uid
        {
            return active.clone();
        }
        id_map.canonical_id(crate::mobile::id_map::IdKind::User, t)
    };
    let own = canon_user(&sess_uid_str);

    let host = super::svc::mobile_common::resolve_host(
        app,
        session_gen,
        crate::mobile::svc_common::resolve_group_api_host(&session),
    )
    .await?;
    let client = match app.zalo.mobile.http_client() {
        Ok(c) => c,
        Err(e) => {
            return Err(
                super::svc::mobile_common::mobile_error_response(app, session_gen, e).await,
            );
        }
    };
    let raw_group = match crate::mobile::contacts::fetch_group_info_http(
        &client,
        &session,
        i64::from(gid_u32),
        Some(&host),
    )
    .await
    {
        Ok(g) => g,
        Err(e) => {
            return Err(
                super::svc::mobile_common::mobile_error_response(app, session_gen, e).await,
            );
        }
    };
    if !raw_group.as_object().is_some_and(|m| !m.is_empty()) {
        return Err(send::bad("Không đọc được thông tin nhóm"));
    }
    let g = crate::mobile::group_ops::normalize_group_detail(i64::from(gid_u32), &raw_group);
    if !g.is_object() {
        return Err(send::bad("Không đọc được thông tin nhóm"));
    }

    let book = app.zalo.mobile.contact_book();
    let mut named: Vec<(String, String)> = Vec::new();
    let mut name_pos: HashMap<String, usize> = HashMap::new();
    for key in ["currentMems", "updateMems", "members"] {
        for m in array(&g[key]) {
            let raw_member_id = first(m, &["id", "userId", "uid"]);
            let id = canon_user(&raw_member_id);
            if id.is_empty() {
                continue;
            }
            let raw_name = first(
                m,
                &[
                    "dName",
                    "displayName",
                    "dpn",
                    "zaloName",
                    "name",
                    "display_name",
                    "zalo_name",
                ],
            );
            let resolved = if !raw_name.is_empty() && raw_name != id && raw_name != raw_member_id {
                raw_name
            } else {
                book.name("user", &id)
                    .or_else(|| book.name("user", &raw_member_id))
                    .unwrap_or_else(|| id.clone())
            };
            if let Some(&idx) = name_pos.get(&id) {
                if named[idx].1 == id && resolved != id {
                    named[idx].1 = resolved;
                }
            } else {
                name_pos.insert(id.clone(), named.len());
                named.push((id, resolved));
            }
        }
    }
    let names: HashMap<_, _> = named
        .iter()
        .map(|(id, name)| (id.as_str(), name.as_str()))
        .collect();
    let ids = array(&g["memberIds"]);
    let members = if ids.is_empty() {
        named.clone()
    } else {
        ids.iter()
            .filter_map(|member| {
                let raw_member_id = if member.is_object() {
                    first(member, &["id", "userId", "uid"])
                } else {
                    text(member)
                };
                let id = canon_user(&raw_member_id);
                (!id.is_empty()).then(|| {
                    let name = names
                        .get(id.as_str())
                        .filter(|n| !n.is_empty() && **n != id.as_str())
                        .map(|n| (*n).to_owned())
                        .or_else(|| book.name("user", &id))
                        .or_else(|| book.name("user", &raw_member_id))
                        .unwrap_or_else(|| id.clone());
                    (id, name)
                })
            })
            .collect()
    };
    let total = integer(&g["totalMember"])
        .or_else(|| integer(&g["totalMembers"]))
        .or_else(|| integer(&g["member_count"]))
        .and_then(|n| usize::try_from(n).ok())
        .filter(|n| *n != 0)
        .unwrap_or(members.len());
    let group_name = text(&g["name"]);
    let canonical_gid = id_map.canonical_id(crate::mobile::id_map::IdKind::Group, &gid_u32.to_string());
    book.add_group(&canonical_gid, &group_name);
    let creator = canon_user(&first(&g, &["creatorId", "creator_id"]));
    let admins: HashSet<String> = array(&g["adminIds"])
        .iter()
        .chain(array(&g["admins"]).iter())
        .map(|v| {
            let raw_admin = if v.is_object() {
                first(v, &["id", "userId", "uid"])
            } else {
                text(v)
            };
            canon_user(&raw_admin)
        })
        .filter(|s| !s.is_empty())
        .collect();
    let group = Group {
        name: group_name,
        total,
        creator,
        admins,
        complete: !truthy(&g["hasMoreMember"]) && !truthy(&g["hasMore"]) && members.len() >= total,
        members,
    };

    let mut seen = HashSet::new();
    let mut polls = Vec::new();
    let mut last_id = 0_i64;
    let mut last_type = 0_i32;
    for page in 1..=5 {
        let params = crate::mobile::board_ops::build_get_list_board_params(
            gid,
            3,
            page as i16,
            last_id,
            last_type,
        );
        let data = super::svc::mobile_common::socket_checked(
            app,
            session_gen,
            crate::mobile::board_ops::CMD_BOARD_LIST,
            crate::mobile::board_ops::SUBCMD_BOARD_LIST,
            params,
        )
        .await?;
        let items = data
            .as_array()
            .map(Vec::as_slice)
            .or_else(|| {
                ["boards", "items", "boardList", "list", "topics", "data"]
                    .iter()
                    .find_map(|k| data.get(*k).and_then(Value::as_array).map(Vec::as_slice))
            })
            .unwrap_or_default();
        polls.extend(
            items
                .iter()
                .filter_map(Poll::from_board_any)
                .filter(|poll| seen.insert(poll.id.clone()))
                .map(|mut poll| {
                    poll.voters = poll
                        .voters
                        .into_iter()
                        .map(|v| canon_user(&v))
                        .filter(|v| !v.is_empty())
                        .collect();
                    poll
                }),
        );
        let has_more = data.get("isLoadMore");
        if items.is_empty()
            || has_more.is_some_and(|v| !truthy(v))
            || (has_more.is_none() && items.len() < PAGE_SIZE)
        {
            break;
        }
        if let Some(last) = items.last() {
            if let Some(lid) = ["id", "topicId", "topic_id", "boardId"]
                .iter()
                .find_map(|k| integer(&last[*k]))
                .filter(|&n| n > 0_i64)
            {
                last_id = lid;
            }
            if let Some(lt) = ["topicType", "boardType", "type"]
                .iter()
                .find_map(|k| integer(&last[*k]))
                .and_then(|n| i32::try_from(n).ok())
            {
                last_type = lt;
            }
        }
    }

    for poll in &mut polls {
        let options_empty = poll_options(&poll.data).is_empty();
        if !poll.is_anonymous() && poll.voters.is_empty() && (poll.num_vote() > 0_i64 || options_empty) {
            if let Some(poll_id_i64) = poll.id.trim().parse::<i64>().ok().filter(|&n| n > 0_i64) {
                let params = match crate::mobile::board_ops::build_get_poll_detail_params(poll_id_i64) {
                    Ok(p) => p,
                    Err(e) => {
                        return Err(
                            super::svc::mobile_common::mobile_error_response(app, session_gen, e)
                                .await,
                        );
                    }
                };
                let detail = match super::svc::mobile_common::socket_checked(
                    app,
                    session_gen,
                    crate::mobile::board_ops::CMD_POLL_DETAIL,
                    crate::mobile::board_ops::SUBCMD_POLL_DETAIL,
                    params,
                )
                .await
                {
                    Ok(d) => d,
                    Err(resp) if resp.status() == StatusCode::UNAUTHORIZED => return Err(resp),
                    Err(_) => continue,
                };
                let detail_obj = if detail.get("poll").is_some_and(Value::is_object) {
                    &detail["poll"]
                } else {
                    &detail
                };
                if let Some(mut h) = Poll::from_board_any(&json!({
                    "boardType": 3,
                    "poll_id": poll.id,
                    "data": detail_obj,
                })) {
                    if let (Some(new_obj), Some(old_obj)) = (h.data.as_object_mut(), poll.data.as_object()) {
                        for (k, v) in old_obj {
                            new_obj.entry(k.clone()).or_insert_with(|| v.clone());
                        }
                    }
                    poll.data = h.data;
                    if !h.voters.is_empty() {
                        poll.voters = h
                            .voters
                            .into_iter()
                            .map(|v| canon_user(&v))
                            .filter(|v| !v.is_empty())
                            .collect();
                    }
                }
            }
        }
    }

    Ok((session_gen, gid, own, group, polls))
}

fn filters(polls: &[Poll], body: &Value, group: &Group, own: &str) -> Result<Value, Response> {
    if !body["poll_ids"].is_null() && !body["poll_ids"].is_array() {
        return Err(send::bad("poll_ids phải là danh sách"));
    }
    let requested = array(&body["poll_ids"]);
    let mut chosen = Vec::new();
    if requested.is_empty() {
        chosen.extend(polls.iter().filter(|p| !p.is_closed()));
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
    let (skipped, usable): (Vec<_>, Vec<_>) = chosen
        .into_iter()
        .partition(|p| p.is_anonymous() || (p.num_vote() > 0_i64 && p.voters.is_empty()));
    if usable.is_empty() {
        return Err(send::bad("Chưa có bình chọn nào dùng được (không có bình chọn, hoặc tất cả đều ẩn danh/thiếu danh sách người chọn)"));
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
    let skipped: Vec<_> = skipped
        .into_iter()
        .map(|p| {
            let why = if p.is_anonymous() {
                "bình chọn ẩn danh: không có danh sách người chọn"
            } else {
                "bình chọn có lượt vote nhưng thiếu danh sách người chọn"
            };
            json!({"poll_id": p.id, "question": text(&p.data["question"]), "why": why})
        })
        .collect();
    Ok(json!({"mode":mode,"min_votes":min_votes,"polls_used":usable.iter().map(|p| &p.id).collect::<Vec<_>>(),
        "skipped":skipped,"non_voters":non_voters,"protected":protected,"members_total":group.members.len(),
        "members_complete":group.complete,"polls_count":usable.len()}))
}

fn validate_id(id: &str) -> Result<(), Response> {
    if (1..=30).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()) { Ok(()) } else {
        Err(error(StatusCode::NOT_FOUND, "not_found"))
    }
}

async fn parse_non_voters_body(request: Request) -> Result<Value, Response> {
    if request.method() == Method::GET {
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
        Ok(body)
    } else {
        send::body(request).await
    }
}

fn select_remove_ids<F>(body: &Value, pool: &[String], resolve: F) -> Result<Vec<String>, Response>
where
    F: Fn(&str) -> Result<String, Response>,
{
    if body["all"] == true {
        return Ok(pool.iter().take(MAX_REMOVE).cloned().collect());
    }
    let raw_ids = array(&body["member_ids"]);
    if raw_ids.is_empty() {
        return Err(send::bad("Chưa chọn thành viên nào"));
    }
    if raw_ids.len() > MAX_REMOVE {
        return Err(send::bad(&format!(
            "Mỗi lần xoá tối đa {MAX_REMOVE} người (đã chọn {}); xoá từng đợt",
            raw_ids.len()
        )));
    }
    let mut ids = Vec::with_capacity(raw_ids.len());
    let mut invalid = Vec::new();
    for raw in raw_ids.iter().map(text) {
        let resolved = resolve(&raw)?;
        if resolved.is_empty() || !pool.contains(&resolved) {
            invalid.push(raw);
        } else {
            ids.push(resolved);
        }
    }
    if !invalid.is_empty() {
        return Err(send::bad(&format!(
            "Không được xoá (không nằm trong danh sách chưa bình chọn hiện tại, hoặc là trưởng/phó nhóm): {}",
            invalid.join(", ")
        )));
    }
    Ok(ids)
}

pub(super) async fn polls(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        return match load_mobile(&app, &id).await {
            Ok((_session_gen, _gid, _own, group, polls)) => Json(json!({
                "group": {
                    "name": group.name,
                    "members": group.members.len(),
                    "total": group.total,
                    "complete": group.complete
                },
                "polls": polls.iter().map(Poll::summary).collect::<Vec<_>>()
            }))
            .into_response(),
            Err(response) => response,
        };
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    if let Err(response) = validate_id(&id) { return response; }
    match load(&receive.chat, &receive.contacts.book(), &id).await {
        Ok((group, polls)) => Json(json!({"group":{"name":group.name,"members":group.members.len(),
            "total":group.total,"complete":group.complete},"polls":polls.iter().map(Poll::summary).collect::<Vec<_>>()})).into_response(),
        Err(response) => response,
    }
}

pub(super) async fn non_voters(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let body = match parse_non_voters_body(request).await {
            Ok(body) => body,
            Err(response) => return response,
        };
        return match load_mobile(&app, &id).await.and_then(|(_session_gen, _gid, own, group, polls)| {
            filters(&polls, &body, &group, &own)
        }) {
            Ok(value) => Json(value).into_response(),
            Err(response) => response,
        };
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    if let Err(response) = validate_id(&id) { return response; }
    let body = match parse_non_voters_body(request).await { Ok(body) => body, Err(response) => return response };
    match load(&receive.chat, &receive.contacts.book(), &id).await.and_then(|(group, polls)| filters(&polls, &body, &group, &receive.chat.own())) {
        Ok(value) => Json(value).into_response(), Err(response) => response,
    }
}

pub(super) async fn remove_members(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        if !super::authenticated(&app, request.headers()) {
            return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
        }
        let body = match send::body(request).await {
            Ok(body) => body,
            Err(response) => return response,
        };
        let (session_gen, gid, own, group, polls) = match load_mobile(&app, &id).await {
            Ok(value) => value,
            Err(response) => return response,
        };
        let result = match filters(&polls, &body, &group, &own) {
            Ok(value) => value,
            Err(response) => return response,
        };
        if body["confirm"] != true {
            return send::bad("Cần confirm: true để xoá thành viên (không hoàn tác được)");
        }
        if !group.complete {
            return send::bad("Danh sách thành viên của nhóm chưa đủ (nhóm lớn): không xoá theo danh sách thiếu");
        }
        let pool: Vec<_> = array(&result["non_voters"]).iter().map(|m| text(&m["id"])).collect();
        let id_map = app.zalo.mobile.id_map();
        let ids = match select_remove_ids(&body, &pool, |raw| {
            let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, raw);
            if crate::mobile::id_map::is_pc_id(&wire) {
                Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"))
            } else {
                Ok(id_map.canonical_id(crate::mobile::id_map::IdKind::User, raw))
            }
        }) {
            Ok(ids) => ids,
            Err(response) => return response,
        };
        let mut results = Vec::new();
        let mut removed = 0_usize;
        for (index, member) in ids.into_iter().enumerate() {
            if index != 0 {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            let wire_member = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, &member);
            if crate::mobile::id_map::is_pc_id(&wire_member) {
                results.push(json!({"id": member, "ok": false, "error": "chua_anh_xa_id_dien_thoai"}));
                continue;
            }
            let Some(uid_u32) = wire_member.trim().parse::<u32>().ok().filter(|&n| n > 0_u32) else {
                results.push(json!({"id": member, "ok": false, "error": "member_id phai la so"}));
                continue;
            };
            let params = crate::mobile::group_ops::build_remove_user_from_group_params(gid, &[uid_u32 as i32]);
            let response = super::svc::mobile_common::socket_checked(
                &app,
                session_gen,
                crate::mobile::group_ops::CMD_REMOVE_USER_FROM_GROUP,
                crate::mobile::group_ops::SUBCMD_REMOVE_USER_FROM_GROUP,
                params,
            )
            .await;
            results.push(match response {
                Ok(_) => {
                    removed += 1;
                    json!({"id": member, "ok": true})
                }
                Err(resp) => {
                    let err_msg = match axum::body::to_bytes(resp.into_body(), 65_536).await {
                        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                            .ok()
                            .and_then(|v| v["error"].as_str().map(str::to_owned))
                            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned()),
                        Err(_) => "loi_khong_xac_dinh".to_owned(),
                    };
                    json!({"id": member, "ok": false, "error": err_msg})
                }
            });
        }
        return Json(json!({
            "results": results,
            "removed": removed,
            "remaining": pool.len().saturating_sub(removed)
        }))
        .into_response();
    }
    let receive = match m7_account::receiving(&app, &request) { Ok(value) => value, Err(response) => return response };
    if let Err(response) = validate_id(&id) { return response; }
    let body = match send::body(request).await { Ok(body) => body, Err(response) => return response };
    let chat = &receive.chat;
    let (group, polls) = match load(chat, &receive.contacts.book(), &id).await { Ok(value) => value, Err(response) => return response };
    let result = match filters(&polls, &body, &group, &chat.own()) { Ok(value) => value, Err(response) => return response };
    if body["confirm"] != true { return send::bad("Cần confirm: true để xoá thành viên (không hoàn tác được)"); }
    if !group.complete { return send::bad("Danh sách thành viên của nhóm chưa đủ (nhóm lớn): không xoá theo danh sách thiếu"); }
    let pool: Vec<_> = array(&result["non_voters"]).iter().map(|m| text(&m["id"])).collect();
    let ids = match select_remove_ids(&body, &pool, |s| Ok(s.to_owned())) {
        Ok(ids) => ids,
        Err(response) => return response,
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

    #[tokio::test]
    async fn mobile_poll_routes_hydrate_filter_and_kick_without_pc_requests() {
        use std::sync::Mutex;
        use axum::Router;
        use super::super::mobile_test_harness::{
            FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
            spawn_fake_mobile_http, spawn_fake_mobile_socket,
        };
        use super::super::mobile_timeline_tests::sample_mobile_session;
        use super::super::{router_with_endpoints, tests::login_ok};
        use crate::{
            mobile::{
                board_ops::{
                    CMD_BOARD_LIST, CMD_POLL_DETAIL, SUBCMD_BOARD_LIST, SUBCMD_POLL_DETAIL,
                    build_get_list_board_params, build_get_poll_detail_params,
                },
                group_ops::{
                    CMD_REMOVE_USER_FROM_GROUP, SUBCMD_REMOVE_USER_FROM_GROUP,
                    build_remove_user_from_group_params,
                },
            },
            test_support::{FakeZalo, Fixture},
            zalo::http::ZaloEndpoints,
        };

        let pc_calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let pc_calls_srv = Arc::clone(&pc_calls);
        let fake_pc = FakeZalo::spawn(Router::new().fallback(move |req: Request| {
            let pc_calls_srv = Arc::clone(&pc_calls_srv);
            async move {
                pc_calls_srv.lock().unwrap().push(req.uri().to_string());
                Json(json!({"error_code": 0, "data": {}}))
            }
        }))
        .await;

        let zcid = sample_mobile_session(100).zcid;
        let (fake_http, http_calls) = spawn_fake_mobile_http(&zcid, |path, query, _post| {
            if path == "/group/info" && query.get("group_id").map(String::as_str) == Some("555") {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "group": {
                                "groupId": "555",
                                "name": "Mobile Group",
                                "creatorId": "101",
                                "adminIds": ["102"],
                                "memberIds": ["101", "102", "100", "103", "104"],
                                "currentMems": [
                                    {"id": "101", "dName": "Owner"},
                                    {"id": "102", "dName": "Admin"},
                                    {"id": "103", "dName": "Voter"},
                                    {"id": "104", "dName": "Missing User"}
                                ],
                                "totalMember": 5,
                                "hasMoreMember": false
                            }
                        }
                    }),
                )
            } else {
                (StatusCode::NOT_FOUND, json!({"error_code": 404}))
            }
        })
        .await;

        let board_reply = json!({
            "error_code": 0,
            "data": {
                "items": [
                    {
                        "topicType": 0,
                        "id": 1,
                        "title": "Pinned note"
                    },
                    {
                        "topicType": 3,
                        "params": "{\"poll_id\":99,\"question\":\"Lunch?\",\"num_vote\":1,\"options\":[{\"content\":\"Pho\",\"votes\":1}]}"
                    },
                    {
                        "topicType": 3,
                        "data": {
                            "poll_id": 100,
                            "question": "Secret?",
                            "is_anonymous": true
                        }
                    }
                ]
            }
        });
        let detail_reply = json!({
            "error_code": 0,
            "data": {
                "poll_id": 99,
                "question": "Lunch?",
                "num_vote": 1,
                "options": [
                    {"content": "Pho", "votes": 1, "voters": ["103"]}
                ]
            }
        });

        let replies = vec![
            // 1. GET /api/group/555/polls -> 1700/1 + 1641/1
            FakeSocketReply::Json(board_reply.clone()),
            FakeSocketReply::Json(detail_reply.clone()),
            // 2. GET /api/group/555/poll_non_voters -> 1700/1 + 1641/1
            FakeSocketReply::Json(board_reply.clone()),
            FakeSocketReply::Json(detail_reply.clone()),
            // 3. POST /api/group/555/poll_non_voters -> 1700/1 + 1641/1
            FakeSocketReply::Json(board_reply.clone()),
            FakeSocketReply::Json(detail_reply.clone()),
            // 4. POST /api/group/555/remove_members (missing confirm -> 400 after load) -> 1700/1 + 1641/1
            FakeSocketReply::Json(board_reply.clone()),
            FakeSocketReply::Json(detail_reply.clone()),
            // 5. POST /api/group/555/remove_members (valid kick) -> 1700/1 + 1641/1 + 228/0
            FakeSocketReply::Json(board_reply),
            FakeSocketReply::Json(detail_reply),
            FakeSocketReply::Json(json!({"error_code": 0, "data": {"ok": true}})),
        ];

        let (sock_port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let http_base = format!("http://{}", fake_http.addr);
        let session = session_with_fake_socket_and_http(100, sock_port, Some(&http_base), &["group_api"]);

        let root = Fixture::new();
        seed_mobile_account(&root, session);
        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake_pc.addr),
        );
        let cookie = login_ok(&app).await;

        // Auth, invalid id, and unmapped PC group id checks
        assert_eq!(send(&app, "GET", "/api/group/555/polls", "", "").await.0, 401);
        assert_eq!(send(&app, "GET", "/api/group/bad-id/polls", &cookie, "").await.0, 404);
        let (unmapped_code, _, unmapped_body) = send(&app, "GET", "/api/group/7000000000000000555/polls", &cookie, "").await;
        assert_eq!((unmapped_code, unmapped_body), (409, json!({"error": "chua_anh_xa_id_dien_thoai"})));

        // 1. GET /api/group/555/polls
        let (c, _, got) = send(&app, "GET", "/api/group/555/polls", &cookie, "").await;
        assert_eq!(c, 200, "{got}");
        assert_eq!(got["group"], json!({"name": "Mobile Group", "members": 5, "total": 5, "complete": true}));
        assert_eq!(got["polls"].as_array().unwrap().len(), 2);
        assert_eq!(got["polls"][0]["poll_id"], "99");
        assert_eq!(got["polls"][0]["voted"], 1);
        assert_eq!(got["polls"][1]["poll_id"], "100");
        assert_eq!(got["polls"][1]["anonymous"], true);

        // 2. GET /api/group/555/poll_non_voters
        let (c, _, got) = send(&app, "GET", "/api/group/555/poll_non_voters", &cookie, "").await;
        assert_eq!(c, 200, "{got}");
        assert_eq!(got["non_voters"], json!([{"id": "104", "name": "Missing User", "voted": 0}]));
        assert_eq!(got["protected"].as_array().unwrap().len(), 3);
        assert_eq!(got["skipped"][0]["poll_id"], "100");

        // 3. POST /api/group/555/poll_non_voters filtered
        let (c, _, got) = send(&app, "POST", "/api/group/555/poll_non_voters", &cookie, r#"{"poll_ids":[99]}"#).await;
        assert_eq!(c, 200, "{got}");
        assert_eq!(got["skipped"], json!([]));
        assert_eq!(got["polls_used"], json!(["99"]));

        // 4. POST /api/group/555/remove_members without confirm -> 400
        let (c, _, _) = send(&app, "POST", "/api/group/555/remove_members", &cookie, r#"{"member_ids":["104"]}"#).await;
        assert_eq!(c, 400);

        // 5. POST /api/group/555/remove_members -> 200 & kicks 104 via 228/0
        let (c, _, got) = send(&app, "POST", "/api/group/555/remove_members", &cookie, r#"{"confirm":true,"member_ids":["104"]}"#).await;
        assert_eq!((c, got), (200, json!({"results": [{"id": "104", "ok": true}], "removed": 1, "remaining": 0})));

        let (lc, _, lb) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
        assert_eq!(lc, 200, "{lb}");
        tokio::time::timeout(Duration::from_secs(5), fake_sock.peer).await.unwrap().unwrap();

        let expected_board = build_get_list_board_params(555, 3, 1, 0, 0);
        let expected_detail = build_get_poll_detail_params(99).unwrap();
        let expected_kick = build_remove_user_from_group_params(555, &[104]);
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 11);
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd, recorded[0].body.as_slice()), (CMD_BOARD_LIST, SUBCMD_BOARD_LIST, expected_board.as_slice()));
        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd, recorded[1].body.as_slice()), (CMD_POLL_DETAIL, SUBCMD_POLL_DETAIL, expected_detail.as_slice()));
        assert_eq!((recorded[10].cmd, recorded[10].sub_cmd, recorded[10].body.as_slice()), (CMD_REMOVE_USER_FROM_GROUP, SUBCMD_REMOVE_USER_FROM_GROUP, expected_kick.as_slice()));
        assert_eq!(http_calls.lock().unwrap().iter().filter(|c| c.path == "/group/info").count(), 5);
        assert!(pc_calls.lock().unwrap().is_empty(), "expected zero PC requests, got {:?}", *pc_calls.lock().unwrap());
    }

    #[tokio::test]
    async fn mobile_poll_real_wire_payloads_and_safety_guards() {
        use std::sync::Mutex;
        use axum::Router;
        use super::super::mobile_test_harness::{
            FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
            spawn_fake_mobile_http, spawn_fake_mobile_socket,
        };
        use super::super::mobile_timeline_tests::sample_mobile_session;
        use super::super::{router_with_endpoints, tests::login_ok};
        use crate::{
            mobile::board_ops::{
                CMD_BOARD_LIST, CMD_POLL_DETAIL, SUBCMD_BOARD_LIST, SUBCMD_POLL_DETAIL,
                build_get_list_board_params,
            },
            test_support::{FakeZalo, Fixture},
            zalo::http::ZaloEndpoints,
        };

        let pc_calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let pc_calls_srv = Arc::clone(&pc_calls);
        let fake_pc = FakeZalo::spawn(Router::new().fallback(move |req: Request| {
            let pc_calls_srv = Arc::clone(&pc_calls_srv);
            async move {
                pc_calls_srv.lock().unwrap().push(req.uri().to_string());
                Json(json!({"error_code": 0, "data": {}}))
            }
        }))
        .await;

        let zcid = sample_mobile_session(100).zcid;
        let (fake_http, _http_calls) = spawn_fake_mobile_http(&zcid, |path, query, _post| {
            if path == "/group/info" && query.get("group_id").map(String::as_str) == Some("777") {
                (
                    StatusCode::OK,
                    json!({
                        "error_code": 0,
                        "data": {
                            "group": {
                                "groupId": "777",
                                "name": "Wire Group",
                                "creatorId": "200",
                                "admins": ["201"],
                                "memberIds": ["200", "201", "100", "202", "203"],
                                "currentMems": [],
                                "updateMems": [
                                    {"uid": "200", "dpn": "Owner"},
                                    {"uid": "201", "dpn": "Deputy"},
                                    {"uid": "202", "dpn": "B"},
                                    {"uid": "203", "dpn": "NonVoter"}
                                ],
                                "totalMember": 5,
                                "hasMoreMember": false
                            }
                        }
                    }),
                )
            } else {
                (StatusCode::NOT_FOUND, json!({"error_code": 404}))
            }
        })
        .await;

        let board_reply = json!({
            "error_code": 0,
            "data": {
                "isLoadMore": false,
                "boards": [
                    {
                        "boardType": 3,
                        "data": {
                            "poll_id": 301,
                            "question": "Real Wire Poll",
                            "numVote": 1,
                            "isMultiChoice": true,
                            "createAt": 1_700_000_000_000_i64,
                            "state": 1
                        }
                    },
                    {
                        "boardType": 3,
                        "data": {
                            "poll_id": 302,
                            "question": "Hidden Preview Poll",
                            "isHideVotePreview": true,
                            "numVote": 3
                        }
                    },
                    {
                        "boardType": 3,
                        "data": {
                            "poll_id": 303,
                            "question": "Failed Hydration Poll",
                            "numVote": 2
                        }
                    },
                    {
                        "boardType": 3,
                        "data": {
                            "poll_id": 304,
                            "question": "Closed State Poll",
                            "state": 2,
                            "numVote": 1,
                            "answers": [{"content": "Done", "numVote": 1, "usersVote": [202]}]
                        }
                    }
                ]
            }
        });
        let detail_301 = json!({
            "error_code": 0,
            "data": {
                "poll_id": 301,
                "question": "Real Wire Poll",
                "numVote": 1,
                "isMultiChoice": true,
                "createAt": 1_700_000_000_000_i64,
                "state": 1,
                "answers": [
                    {
                        "content": "Option A",
                        "numVote": 1,
                        "usersVote": [202],
                        "usersVoteProfile": [{"uid": 202, "dpn": "B"}]
                    }
                ]
            }
        });
        let detail_303_err = json!({
            "error_code": -1,
            "error_message": "poll detail temporarily unavailable"
        });

        let replies = vec![
            // 1. GET /api/group/777/polls -> 1700/1 + 1641/1(301) + 1641/1(303 err)
            FakeSocketReply::Json(board_reply.clone()),
            FakeSocketReply::Json(detail_301.clone()),
            FakeSocketReply::Json(detail_303_err.clone()),
            // 2. GET /api/group/777/poll_non_voters -> 1700/1 + 1641/1(301) + 1641/1(303 err)
            FakeSocketReply::Json(board_reply),
            FakeSocketReply::Json(detail_301),
            FakeSocketReply::Json(detail_303_err),
        ];

        let (sock_port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let http_base = format!("http://{}", fake_http.addr);
        let session = session_with_fake_socket_and_http(100, sock_port, Some(&http_base), &["group_api"]);

        let root = Fixture::new();
        seed_mobile_account(&root, session);
        let app = router_with_endpoints(
            root.config(&[("ZALO_PC_WS", "0")]).unwrap(),
            ZaloEndpoints::loopback(fake_pc.addr),
        );
        let cookie = login_ok(&app).await;

        let (c, _, got) = send(&app, "GET", "/api/group/777/polls", &cookie, "").await;
        assert_eq!(c, 200, "{got}");
        let polls = got["polls"].as_array().unwrap();
        assert_eq!(polls.len(), 4);
        assert_eq!(polls[0]["poll_id"], "301");
        assert_eq!(polls[0]["multi"], true);
        assert_eq!(polls[0]["closed"], false);
        assert_eq!(polls[0]["voted"], 1);
        assert_eq!(polls[0]["created_time"], 1_700_000_000_000_i64);
        assert_eq!(polls[0]["options"], json!([{"content": "Option A", "votes": 1}]));
        assert_eq!(polls[1]["poll_id"], "302");
        assert_eq!(polls[1]["anonymous"], true);
        assert_eq!(polls[2]["poll_id"], "303");
        assert_eq!(polls[2]["voted"], 0);
        assert_eq!(polls[3]["poll_id"], "304");
        assert_eq!(polls[3]["closed"], true);

        let (c, _, nv) = send(&app, "GET", "/api/group/777/poll_non_voters", &cookie, "").await;
        assert_eq!(c, 200, "{nv}");
        assert_eq!(nv["polls_used"], json!(["301"]));
        assert_eq!(nv["non_voters"], json!([{"id": "203", "name": "NonVoter", "voted": 0}]));
        let protected = nv["protected"].as_array().unwrap();
        assert!(protected.iter().any(|m| m["id"] == "201" && m["why"] == "phó nhóm"));
        let skipped = nv["skipped"].as_array().unwrap();
        assert_eq!(skipped.len(), 2);
        assert!(skipped.iter().any(|s| s["poll_id"] == "302"));
        assert!(skipped.iter().any(|s| s["poll_id"] == "303"));

        let (lc, _, lb) = send(&app, "POST", "/api/mobile/logout", &cookie, "{}").await;
        assert_eq!(lc, 200, "{lb}");
        tokio::time::timeout(Duration::from_secs(5), fake_sock.peer).await.unwrap().unwrap();

        let expected_board = build_get_list_board_params(777, 3, 1, 0, 0);
        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 6);
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd, recorded[0].body.as_slice()), (CMD_BOARD_LIST, SUBCMD_BOARD_LIST, expected_board.as_slice()));
        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (CMD_POLL_DETAIL, SUBCMD_POLL_DETAIL));
        assert_eq!((recorded[2].cmd, recorded[2].sub_cmd), (CMD_POLL_DETAIL, SUBCMD_POLL_DETAIL));
        assert!(pc_calls.lock().unwrap().is_empty());
    }
}
