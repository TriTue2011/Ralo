//! Durable, account-scoped deletion schedules and retention rules.
use std::{collections::HashSet, path::PathBuf, sync::{Arc, Mutex}};
use serde_json::{Value, json};
use crate::zalo::{
    chat::{Chat, CHAT, Error, GROUP, keep_alive_auth_error},
    crypto::Error as CryptoError,
};

const MAX_FINISHED_JOBS: usize = 500;
const MAX_RULE_FAILED: usize = 2000;
const MAX_TRANSIENT_ATTEMPTS: u64 = 3;
const RETRY_DELAY_SECS: f64 = 30.0;

pub fn duration(v: &Value) -> Result<u64, &'static str> {
    if let Some(n) = v.as_u64() {
        return Ok(n);
    }
    let s = v
        .as_str()
        .ok_or("Thời lượng phải là số giây hoặc 90s/15m/2h/3d")?
        .trim();
    if s.is_empty() {
        return Err("Thời lượng không hợp lệ hoặc quá lớn");
    }
    let (digits, mult) = match s.as_bytes().last().map(|b| b.to_ascii_lowercase()) {
        Some(b's') => (&s[..s.len() - 1], 1u64),
        Some(b'm') => (&s[..s.len() - 1], 60u64),
        Some(b'h') => (&s[..s.len() - 1], 3600u64),
        Some(b'd') => (&s[..s.len() - 1], 86400u64),
        _ => (s, 1u64),
    };
    let digits = digits.trim();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Thời lượng không hợp lệ hoặc quá lớn");
    }
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(mult))
        .ok_or("Thời lượng không hợp lệ hoặc quá lớn")
}

pub fn is_own(m: &Value, own_uid: &str) -> bool {
    m["is_self"].as_bool() == Some(true)
        || (!own_uid.is_empty() && crate::zalo::cursor::text(&m["sender_id"]) == own_uid)
}

fn parse_ts_val(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite() && *n > 0.0)
}

pub fn msg_ts(m: &Value) -> Option<f64> {
    parse_ts_val(&m["time"]).or_else(|| parse_ts_val(&m["raw"]["ts"]))
}

fn valid_mode(mode: &str) -> bool {
    matches!(mode, "auto" | "hai_phia" | "phia_toi" | "thu_hoi")
}

pub fn preview_for_message(kind: &str, own: bool, _msg_ts: Option<f64>, _at: f64, mode: &str) -> Value {
    let (scope, strategy, two_sided, summary) = match mode {
        "phia_toi" => (
            "phia_toi",
            "phia_toi",
            false,
            "Chỉ phía tôi: xoá phía bạn trên máy chủ (onlyMe) và xoá khỏi kho tin Ralo.",
        ),
        "thu_hoi" => {
            if own {
                (
                    "thu_hoi",
                    "thu_hoi",
                    true,
                    "Thu hồi: thu hồi tin của bạn trên cả hai phía (trong hạn máy chủ cho phép; người khác sẽ thấy \"Tin nhắn đã được thu hồi\"). Nếu quá hạn hoặc máy chủ từ chối sẽ giữ nguyên tin.",
                )
            } else {
                (
                    "khong_the_thu_hoi",
                    "khong_the_thu_hoi",
                    false,
                    "Chỉ thu hồi được tin của bạn; tin của người khác sẽ được giữ nguyên.",
                )
            }
        }
        "hai_phia" => {
            if kind == "group" {
                (
                    "co_the_hai_phia",
                    "xoa_moi_nguoi",
                    true,
                    "Hai phía: thử xoá cho mọi người trong nhóm; nếu máy chủ từ chối sẽ giữ nguyên tin.",
                )
            } else {
                (
                    "khong_the_hai_phia",
                    "khong_the_hai_phia",
                    false,
                    "Chat riêng không xoá cho người kia được; dùng thu_hoi nếu muốn thu hồi.",
                )
            }
        }
        _ => {
            if kind == "group" {
                (
                    "co_the_hai_phia",
                    "xoa_moi_nguoi",
                    true,
                    "Tự động: thử xoá cho mọi người trong nhóm; nếu máy chủ từ chối sẽ hạ xuống chỉ phía tôi.",
                )
            } else {
                (
                    "phia_toi",
                    "phia_toi",
                    false,
                    "Chỉ phía tôi: chat riêng chỉ xoá phía bạn (onlyMe) và xoá khỏi kho tin Ralo.",
                )
            }
        }
    };

    json!({
        "che_do": mode,
        "own": own,
        "thread_type": kind,
        "scope": scope,
        "strategy": strategy,
        "two_sided": two_sided,
        "summary": summary,
    })
}

fn format_count_vi(n: u64) -> String {
    let s = n.to_string();
    let mut rev = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            rev.push('.');
        }
        rev.push(ch);
    }
    rev.chars().rev().collect()
}

pub fn format_duration_vi(secs: u64) -> String {
    if secs == 0 {
        "Tắt".to_owned()
    } else if secs % 86_400u64 == 0 {
        format!("{} ngày", secs / 86_400u64)
    } else if secs % 3_600u64 == 0 {
        format!("{} giờ", secs / 3_600u64)
    } else if secs % 60u64 == 0 {
        format!("{} phút", secs / 60u64)
    } else {
        format!("{secs} giây")
    }
}

pub fn preview_for_rule(
    kind: &str,
    seconds: u64,
    mode: &str,
    counts: crate::store::DeletionCandidateCounts,
) -> Value {
    if seconds == 0 {
        return json!({
            "ok": true,
            "tong": 0u64,
            "chac_hai_phia": 0u64,
            "co_the_hai_phia": 0u64,
            "chi_phia_toi": 0u64,
            "thu_hoi_duoc": 0u64,
            "giu_nguyen": 0u64,
            "che_do": mode,
            "tom_tat": "Tắt quy tắc tự xoá: không xoá tin nhắn nào.",
        });
    }

    let ref_at: f64 = 200_000.0_f64;
    let mut chac_hai_phia = 0u64;
    let mut co_the_hai_phia = 0u64;
    let mut chi_phia_toi = 0u64;
    let mut thu_hoi_duoc = 0u64;
    let mut giu_nguyen = 0u64;

    for (own, ts, n) in [
        (true, Some(ref_at - 60.0_f64), counts.own_within_24h),
        (true, Some(ref_at - 90_000.0_f64), counts.own_over_24h),
        (false, Some(ref_at - 60.0_f64), counts.other),
    ] {
        if n == 0 {
            continue;
        }
        let p = preview_for_message(kind, own, ts, ref_at, mode);
        match p["scope"].as_str() {
            Some("hai_phia") => chac_hai_phia += n,
            Some("co_the_hai_phia") => co_the_hai_phia += n,
            Some("phia_toi") => chi_phia_toi += n,
            Some("thu_hoi") => thu_hoi_duoc += n,
            Some("khong_the_hai_phia" | "khong_the_thu_hoi") => giu_nguyen += n,
            _ => {}
        }
    }

    let dur = format_duration_vi(seconds);
    let tom_tat = if counts.total == 0 {
        format!(
            "Hiện chưa có tin nào cũ hơn {dur} trong kho Ralo. Quy tắc vẫn sẽ tự xoá các tin cũ dần về sau."
        )
    } else {
        let mut parts: Vec<String> = Vec::new();
        if chac_hai_phia > 0 {
            parts.push(format!("{} tin xoá hai phía", format_count_vi(chac_hai_phia)));
        }
        if co_the_hai_phia > 0 {
            if mode == "hai_phia" {
                parts.push(format!(
                    "tối đa {} tin có thể xoá cho mọi người (nếu máy chủ từ chối sẽ giữ nguyên)",
                    format_count_vi(co_the_hai_phia)
                ));
            } else {
                parts.push(format!(
                    "tối đa {} tin có thể xoá cho mọi người",
                    format_count_vi(co_the_hai_phia)
                ));
            }
        }
        if chi_phia_toi > 0 {
            parts.push(format!(
                "{} tin chỉ xoá phía bạn",
                format_count_vi(chi_phia_toi)
            ));
        }
        if thu_hoi_duoc > 0 {
            parts.push(format!(
                "{} tin thu hồi được (trong hạn máy chủ cho phép)",
                format_count_vi(thu_hoi_duoc)
            ));
        }
        if giu_nguyen > 0 {
            if mode == "thu_hoi" {
                parts.push(format!(
                    "{} tin giữ nguyên (chỉ thu hồi được tin của bạn)",
                    format_count_vi(giu_nguyen)
                ));
            } else {
                parts.push(format!(
                    "{} tin giữ nguyên (không thể xoá hai phía)",
                    format_count_vi(giu_nguyen)
                ));
            }
        }
        if chac_hai_phia == 0
            && co_the_hai_phia == 0
            && chi_phia_toi == 0
            && thu_hoi_duoc == 0
            && giu_nguyen > 0
        {
            if mode == "thu_hoi" {
                format!(
                    "Có {} tin cũ hơn {dur}: {} tin giữ nguyên (chỉ thu hồi được tin của bạn). Quy tắc vẫn áp dụng cho tin mới về sau.",
                    format_count_vi(counts.total),
                    format_count_vi(giu_nguyen)
                )
            } else {
                format!(
                    "Có {} tin cũ hơn {dur}: {} tin giữ nguyên (không thể xoá hai phía). Quy tắc vẫn áp dụng cho tin mới về sau.",
                    format_count_vi(counts.total),
                    format_count_vi(giu_nguyen)
                )
            }
        } else if mode == "thu_hoi" && thu_hoi_duoc > 0 {
            format!(
                "Sẽ thu hồi {} / {} tin cũ hơn {dur}: {}. Người khác sẽ thấy \"đã thu hồi\".",
                format_count_vi(thu_hoi_duoc),
                format_count_vi(counts.total),
                parts.join(", ")
            )
        } else {
            format!(
                "Sẽ xoá {} tin cũ hơn {dur}: {}. Không lấy lại được.",
                format_count_vi(counts.total),
                parts.join(", ")
            )
        }
    };

    json!({
        "ok": true,
        "tong": counts.total,
        "chac_hai_phia": chac_hai_phia,
        "co_the_hai_phia": co_the_hai_phia,
        "chi_phia_toi": chi_phia_toi,
        "thu_hoi_duoc": thu_hoi_duoc,
        "giu_nguyen": giu_nguyen,
        "che_do": mode,
        "tom_tat": tom_tat,
    })
}

pub async fn record_auto_delete_notice(
    ingress: &crate::ingress::Ingress,
    own_uid: &str,
    kind: &str,
    thread_id: &str,
    ttl_ms: u64,
    state: &str,
    source: &str,
    custom_label: Option<&str>,
) {
    let text = if source == "zalo" {
        match ttl_ms {
            0 => "Bạn đã tắt tin nhắn tự xóa.".to_owned(),
            86_400_000 => "Bạn đặt thời gian tự xóa là 1 ngày.".to_owned(),
            604_800_000 => "Bạn đặt thời gian tự xóa là 7 ngày.".to_owned(),
            1_209_600_000 => "Bạn đặt thời gian tự xóa là 14 ngày.".to_owned(),
            2_592_000_000 => "Bạn đặt thời gian tự xóa là 30 ngày.".to_owned(),
            _ => format!("Bạn đặt thời gian tự xóa là {} ngày.", ttl_ms / 86_400_000_u64),
        }
    } else if ttl_ms == 0 {
        "Bạn đã tắt tự xóa của Ralo.".to_owned()
    } else {
        format!(
            "Bạn đặt tự xóa của Ralo là {}.",
            custom_label.filter(|s| !s.is_empty()).unwrap_or("tuỳ chỉnh")
        )
    };
    let own = if own_uid.trim().is_empty() {
        ingress.own_uid().to_owned()
    } else {
        own_uid.trim().to_owned()
    };
    let cid = crate::zalo::chat::new_client_id().to_string();
    let now = crate::auth::now();
    let notice = json!({
        "state": state,
        "ttl_ms": ttl_ms,
        "source": source,
        "actor": "Bạn",
    });
    let msg = json!({
        "id": cid,
        "client_id": cid,
        "sender_id": own,
        "sender_name": "Bạn",
        "text": text,
        "time": now as u64,
        "kind": "system",
        "direction": "out",
        "is_self": true,
        "thread_type": kind,
        "thread_id": thread_id,
        "auto_delete_notice": notice,
        "raw": {
            "msgId": cid,
            "cliMsgId": cid,
            "uidFrom": own,
            "idTo": thread_id,
            "ts": cid,
            "msgType": "msginfo.actionlist",
            "action": "msginfo.actionlist",
            "auto_delete_notice": notice,
        }
    });
    let store = ingress.store.clone();
    let k = kind.to_owned();
    let t = thread_id.to_owned();
    let m = msg.clone();
    if matches!(
        tokio::task::spawn_blocking(move || store.record(&k, &t, &m)).await,
        Ok(Ok(_))
    ) {
        ingress.events.publish_for(
            &own,
            json!({
                "type": "message",
                "thread_type": kind,
                "thread_id": thread_id,
                "msg": msg,
                "stranger": false,
                "received_at": now,
            }),
        );
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => s[..idx].to_owned(),
        None => s.to_owned(),
    }
}

fn dedup_msg_id(m: &Value) -> Option<String> {
    let gid = crate::store::first(m, &["id", "global_msg_id"]);
    if !gid.is_empty() {
        return Some(gid);
    }
    let raw_gid = crate::store::first(&m["raw"], &["msgId", "msgID", "globalMsgId"]);
    if !raw_gid.is_empty() {
        return Some(raw_gid);
    }
    let cid = crate::store::first(m, &["client_id"]);
    if !cid.is_empty() {
        return Some(cid);
    }
    let raw_cid = crate::store::first(&m["raw"], &["cliMsgId", "cliMsgID"]);
    if !raw_cid.is_empty() {
        return Some(raw_cid);
    }
    None
}

pub fn message_ids(msg: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for v in [
        &msg["id"],
        &msg["global_msg_id"],
        &msg["client_id"],
        &msg["raw"]["msgId"],
        &msg["raw"]["msgID"],
        &msg["raw"]["globalMsgId"],
        &msg["raw"]["cliMsgId"],
        &msg["raw"]["cliMsgID"],
    ] {
        let s = crate::zalo::cursor::text(v).trim().to_owned();
        if s.is_empty() || s == "0" {
            continue;
        }
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

fn compact_message(msg: &Value) -> Value {
    let gid = {
        let g = crate::store::first(msg, &["id", "global_msg_id"]);
        if g.is_empty() {
            crate::store::first(&msg["raw"], &["msgId", "msgID", "globalMsgId"])
        } else {
            g
        }
    };
    let id_val = if gid.is_empty() {
        Value::Null
    } else {
        Value::String(gid)
    };
    let text = msg["text"]
        .as_str()
        .map(|s| truncate_chars(s, 200))
        .unwrap_or_default();
    let raw = &msg["raw"];
    json!({
        "id": id_val,
        "global_msg_id": msg["global_msg_id"],
        "client_id": msg["client_id"],
        "sender_id": msg["sender_id"],
        "sender_name": msg["sender_name"],
        "is_self": msg["is_self"],
        "time": msg["time"],
        "kind": msg["kind"],
        "text": text,
        "file_name": msg["file_name"],
        "raw": {
            "msgId": raw["msgId"],
            "msgID": raw["msgID"],
            "cliMsgId": raw["cliMsgId"],
            "cliMsgID": raw["cliMsgID"],
            "globalMsgId": raw["globalMsgId"],
            "uidFrom": raw["uidFrom"],
            "ts": raw["ts"],
            "msgType": raw["msgType"],
        }
    })
}

fn is_done_or_cancelled(job: &Value) -> bool {
    matches!(job["status"].as_str(), Some("done" | "cancelled"))
}

fn is_finished(job: &Value) -> bool {
    matches!(job["status"].as_str(), Some("done" | "failed" | "cancelled"))
}

fn trim_finished_jobs(state: &mut Value) {
    let mut dropped_failed: Vec<String> = Vec::new();
    {
        let Some(jobs) = state.get_mut("jobs").and_then(Value::as_array_mut) else {
            return;
        };
        let finished = jobs.iter().filter(|j| is_finished(j)).count();
        if finished <= MAX_FINISHED_JOBS {
            return;
        }
        let mut drop_n = finished - MAX_FINISHED_JOBS;
        jobs.retain(|j| {
            if drop_n > 0 && is_done_or_cancelled(j) {
                drop_n -= 1;
                false
            } else {
                true
            }
        });
        if drop_n > 0 {
            jobs.retain(|j| {
                if drop_n > 0 && j["status"] == "failed" {
                    drop_n -= 1;
                    if let (Some(k), Some(t), Some(mid)) = (
                        j["type"].as_str(),
                        j["thread_id"].as_str(),
                        dedup_msg_id(&j["message"]),
                    ) {
                        if !k.is_empty() && !t.is_empty() {
                            dropped_failed.push(format!("{k}|{t}|{mid}"));
                        }
                    }
                    false
                } else {
                    true
                }
            });
        }
    }
    if !dropped_failed.is_empty() {
        let mut list: Vec<String> = Vec::new();
        let mut existing: HashSet<String> = HashSet::new();
        for v in state["rule_failed"].as_array().into_iter().flatten() {
            if let Some(s) = v.as_str() {
                if existing.insert(s.to_owned()) {
                    list.push(s.to_owned());
                }
            }
        }
        for key in dropped_failed {
            if existing.insert(key.clone()) {
                list.push(key);
            }
        }
        if list.len() > MAX_RULE_FAILED {
            let excess = list.len() - MAX_RULE_FAILED;
            list.drain(..excess);
        }
        state["rule_failed"] = Value::Array(list.into_iter().map(Value::String).collect());
    }
}

fn id_kind_for_thread_type(kind: &str) -> crate::mobile::id_map::IdKind {
    if kind == "group" {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    }
}

fn job_with_message_ids(j: &Value, canonical_thread: Option<&str>) -> Value {
    let mut item = j.clone();
    if let Some(canon) = canonical_thread {
        item["thread_id"] = Value::String(canon.to_owned());
    }
    let ids: Vec<Value> = message_ids(&item["message"])
        .into_iter()
        .map(Value::String)
        .collect();
    item["message_ids"] = Value::Array(ids);
    item
}

fn canonicalize_state_value(
    state: &mut Value,
    id_map: &crate::mobile::id_map::IdMapStore,
) -> bool {
    let mut changed = false;

    if let Some(rules) = state.get_mut("rules").and_then(Value::as_array_mut) {
        let mut existing_canonical: HashSet<(String, String)> = HashSet::new();
        for r in rules.iter() {
            let Some(kind_str) = r["type"].as_str() else {
                continue;
            };
            let Some(tid) = r["thread_id"].as_str() else {
                continue;
            };
            let canon = id_map.canonical_id(id_kind_for_thread_type(kind_str), tid);
            if tid.trim() == canon {
                existing_canonical.insert((kind_str.to_owned(), canon));
            }
        }

        let mut seen_rules: HashSet<(String, String)> = HashSet::new();
        let mut next_rules = Vec::with_capacity(rules.len());
        for mut r in std::mem::take(rules) {
            let kind_str = r["type"].as_str().map(str::to_owned);
            let tid = r["thread_id"].as_str().map(str::to_owned);
            if let (Some(kind_str), Some(tid)) = (kind_str, tid) {
                let canon = id_map.canonical_id(id_kind_for_thread_type(&kind_str), &tid);
                let is_orig_canonical = tid.trim() == canon;
                let key = (kind_str, canon.clone());
                if existing_canonical.contains(&key) && !is_orig_canonical {
                    changed = true;
                    continue;
                }
                if !seen_rules.insert(key) {
                    changed = true;
                    continue;
                }
                if tid != canon {
                    r["thread_id"] = Value::String(canon);
                    changed = true;
                }
            }
            next_rules.push(r);
        }
        *rules = next_rules;
    }

    if let Some(jobs) = state.get_mut("jobs").and_then(Value::as_array_mut) {
        for j in jobs.iter_mut() {
            let kind_str = j["type"].as_str().unwrap_or("").to_owned();
            let id_kind = id_kind_for_thread_type(&kind_str);
            if let Some(tid) = j["thread_id"].as_str().map(str::to_owned) {
                let canon = id_map.canonical_id(id_kind, &tid);
                if tid != canon {
                    j["thread_id"] = Value::String(canon);
                    changed = true;
                }
            }
            if let Some(msg_obj) = j.get_mut("message").and_then(Value::as_object_mut) {
                if let Some(mtid) = msg_obj
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    && !mtid.trim().is_empty()
                {
                    let canon = id_map.canonical_id(id_kind, &mtid);
                    if mtid != canon {
                        msg_obj.insert("thread_id".to_owned(), Value::String(canon));
                        changed = true;
                    }
                }
                if let Some(msid) = msg_obj
                    .get("sender_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    && !msid.trim().is_empty()
                {
                    let canon =
                        id_map.canonical_id(crate::mobile::id_map::IdKind::User, &msid);
                    if msid != canon {
                        msg_obj.insert("sender_id".to_owned(), Value::String(canon));
                        changed = true;
                    }
                }
            }
        }
    }

    if let Some(rf) = state.get_mut("rule_failed").and_then(Value::as_array_mut) {
        let mut seen_rf: HashSet<String> = HashSet::new();
        let mut next_rf = Vec::with_capacity(rf.len());
        for v in std::mem::take(rf) {
            if let Some(entry) = v.as_str() {
                let mut parts = entry.splitn(3, '|');
                let rewritten = match (parts.next(), parts.next(), parts.next()) {
                    (Some(k), Some(tid), Some(mid)) => {
                        let canon = id_map.canonical_id(id_kind_for_thread_type(k), tid);
                        let out_entry = format!("{k}|{canon}|{mid}");
                        if out_entry != entry {
                            changed = true;
                        }
                        out_entry
                    }
                    _ => entry.to_owned(),
                };
                if seen_rf.insert(rewritten.clone()) {
                    next_rf.push(Value::String(rewritten));
                } else {
                    changed = true;
                }
            } else {
                next_rf.push(v);
            }
        }
        *rf = next_rf;
    }

    changed
}

pub struct Scheduler {
    path: PathBuf,
    state: Mutex<Value>,
    running: tokio::sync::Mutex<()>,
    load_error: Option<String>,
}

impl Scheduler {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let mut state = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                json!({"next": 1, "jobs": [], "rules": [], "rule_failed": []})
            }
            Err(e) => return Err(e.to_string()),
        };
        let valid_rule_failed = match state.get("rule_failed") {
            None | Some(Value::Null) => true,
            Some(Value::Array(arr)) => arr.iter().all(Value::is_string),
            Some(_) => false,
        };
        if !state["jobs"].is_array()
            || !state["rules"].is_array()
            || state["next"].as_u64().is_none()
            || !valid_rule_failed
        {
            return Err("Kho lịch xoá không hợp lệ".into());
        }
        if state.get("rule_failed").is_none_or(Value::is_null) {
            state["rule_failed"] = json!([]);
        }
        for j in state["jobs"].as_array().unwrap() {
            if j["id"].as_u64().is_none()
                || !matches!(j["type"].as_str(), Some("user" | "group"))
                || j["thread_id"].as_str().is_none_or(|s| s.trim().is_empty())
                || j["at"].as_f64().is_none_or(|n| !n.is_finite() || n < 0.0)
                || !j["mode"].as_str().is_some_and(valid_mode)
                || !matches!(
                    j["status"].as_str(),
                    Some("pending" | "done" | "failed" | "cancelled")
                )
                || !j["message"].is_object()
            {
                return Err("Lịch xoá trên đĩa không hợp lệ".into());
            }
        }
        for r in state["rules"].as_array().unwrap() {
            if !matches!(r["type"].as_str(), Some("user" | "group"))
                || r["thread_id"].as_str().is_none_or(|s| s.trim().is_empty())
                || r["seconds"].as_u64().is_none()
                || r.get("mode").is_some_and(|v| {
                    !v.is_null() && !v.as_str().is_some_and(valid_mode)
                })
            {
                return Err("Quy tắc trên đĩa không hợp lệ".into());
            }
        }
        Ok(Self {
            path,
            state: Mutex::new(state),
            running: tokio::sync::Mutex::new(()),
            load_error: None,
        })
    }

    pub fn open_resilient(path: PathBuf) -> Self {
        match Self::open(path.clone()) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("[auto_delete] khong doc duoc {}: {err}", path.display());
                Self {
                    path,
                    state: Mutex::new(json!({
                        "next": 1,
                        "jobs": [],
                        "rules": [],
                        "rule_failed": [],
                        "error": err,
                    })),
                    running: tokio::sync::Mutex::new(()),
                    load_error: Some(err),
                }
            }
        }
    }

    fn update<T>(&self, f: impl FnOnce(&mut Value) -> Result<T, String>) -> Result<T, String> {
        if let Some(err) = &self.load_error {
            return Err(err.clone());
        }
        let mut guard = self.state.lock().unwrap();
        let mut next = guard.clone();
        let out = f(&mut next)?;
        crate::storage::write_private_atomic(
            &self.path,
            &serde_json::to_vec(&next).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        *guard = next;
        Ok(out)
    }

    pub fn list(&self) -> Value {
        self.state.lock().unwrap().clone()
    }

    pub fn consolidate_ids(&self, id_map: &crate::mobile::id_map::IdMapStore) -> bool {
        if self.load_error.is_some() {
            return false;
        }
        let mut guard = self.state.lock().unwrap();
        let mut next = guard.clone();
        if !canonicalize_state_value(&mut next, id_map) {
            return false;
        }
        let Ok(bytes) = serde_json::to_vec(&next) else {
            return false;
        };
        if crate::storage::write_private_atomic(&self.path, &bytes).is_err() {
            return false;
        }
        *guard = next;
        true
    }

    pub fn list_canonical(&self, id_map: &crate::mobile::id_map::IdMapStore) -> Value {
        let mut out = self.state.lock().unwrap().clone();
        canonicalize_state_value(&mut out, id_map);
        out
    }

    pub fn list_for_thread(&self, kind: &str, thread: &str) -> Value {
        let state = self.state.lock().unwrap();
        let jobs: Vec<Value> = state["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|j| j["status"] == "pending" && j["type"] == kind && j["thread_id"] == thread)
            .map(|j| job_with_message_ids(j, None))
            .collect();
        let rules: Vec<Value> = state["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["type"] == kind && r["thread_id"] == thread)
            .cloned()
            .collect();
        let mut out = json!({
            "type": kind,
            "thread_id": thread,
            "jobs": jobs,
            "rules": rules,
        });
        if state.get("error").is_some_and(|v| !v.is_null()) {
            out["error"] = state["error"].clone();
        }
        out
    }

    pub fn list_for_thread_aliases(
        &self,
        kind: &str,
        canonical: &str,
        aliases: &[String],
    ) -> Value {
        let state = self.state.lock().unwrap();
        let matches_thread = |tid: &str| tid == canonical || aliases.iter().any(|a| a == tid);
        let jobs: Vec<Value> = state["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|j| {
                j["status"] == "pending"
                    && j["type"] == kind
                    && j["thread_id"].as_str().is_some_and(matches_thread)
            })
            .map(|j| job_with_message_ids(j, Some(canonical)))
            .collect();
        let matching_rules: Vec<&Value> = state["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["type"] == kind && r["thread_id"].as_str().is_some_and(matches_thread))
            .collect();
        let selected_rule = matching_rules
            .iter()
            .copied()
            .find(|r| r["thread_id"].as_str() == Some(canonical))
            .or_else(|| matching_rules.first().copied())
            .map(|r| {
                let mut item = r.clone();
                item["thread_id"] = Value::String(canonical.to_owned());
                item
            });
        let rules: Vec<Value> = selected_rule.into_iter().collect();
        let mut out = json!({
            "type": kind,
            "thread_id": canonical,
            "jobs": jobs,
            "rules": rules,
        });
        if state.get("error").is_some_and(|v| !v.is_null()) {
            out["error"] = state["error"].clone();
        }
        out
    }

    pub fn cancel(&self, id: u64) -> Result<(), String> {
        self.update(|s| {
            {
                let jobs = s["jobs"].as_array_mut().unwrap();
                let j = jobs
                    .iter_mut()
                    .find(|j| j["id"] == id)
                    .ok_or("Không tìm thấy lịch")?;
                if j["status"] != "pending" {
                    return Err("Lịch đã chạy hoặc bị huỷ".into());
                }
                j["status"] = json!("cancelled");
            }
            trim_finished_jobs(s);
            Ok(())
        })
    }

    pub fn add(
        &self,
        kind: &str,
        thread: &str,
        msg: Value,
        at: f64,
        mode: &str,
    ) -> Result<Value, String> {
        let own = is_own(&msg, "");
        self.add_for_own(kind, thread, msg, at, mode, own)
    }

    pub fn add_for_own(
        &self,
        kind: &str,
        thread: &str,
        msg: Value,
        at: f64,
        mode: &str,
        own: bool,
    ) -> Result<Value, String> {
        self.add_batch_for_own(vec![(
            kind.to_owned(),
            thread.to_owned(),
            msg,
            at,
            mode.to_owned(),
            own,
        )])
        .map(|mut v| v.pop().unwrap())
    }

    pub fn add_batch_for_own(
        &self,
        items: Vec<(String, String, Value, f64, String, bool)>,
    ) -> Result<Vec<Value>, String> {
        if items.is_empty() {
            return Ok(Vec::new());
        }
        let now = crate::auth::now();
        let mut prepared = Vec::with_capacity(items.len());
        for (kind, thread, msg, at, mode, own) in items {
            if !matches!(kind.as_str(), "user" | "group") {
                return Err("Loại hội thoại phải là user hoặc group".into());
            }
            if thread.trim().is_empty() {
                return Err("Thiếu thread_id".into());
            }
            if !at.is_finite() || at < 0.0 || !valid_mode(&mode) {
                return Err("Lịch hoặc chế độ không hợp lệ".into());
            }
            let strategy_preview = preview_for_message(&kind, own, msg_ts(&msg), at.max(now), &mode);
            let compact = compact_message(&msg);
            prepared.push((kind, thread, compact, at, mode, strategy_preview));
        }
        self.update(|s| {
            let mut id = s["next"].as_u64().unwrap();
            let next_id = id.checked_add(prepared.len() as u64).ok_or("Hết mã lịch")?;
            s["next"] = json!(next_id);
            let mut created = Vec::with_capacity(prepared.len());
            {
                let jobs = s["jobs"].as_array_mut().unwrap();
                for (kind, thread, compact, at, mode, strategy_preview) in prepared {
                    let j = json!({
                        "id": id,
                        "type": kind,
                        "thread_id": thread,
                        "message": compact,
                        "at": at,
                        "mode": mode,
                        "status": "pending",
                        "preview": preview(&mode),
                        "strategy_preview": strategy_preview,
                    });
                    jobs.push(j.clone());
                    created.push(j);
                    id += 1;
                }
            }
            trim_finished_jobs(s);
            Ok(created)
        })
    }

    pub fn rule(&self, kind: &str, thread: &str, seconds: u64) -> Result<(), String> {
        self.rule_with_mode(kind, thread, seconds, "phia_toi")
    }

    pub fn rule_with_mode(
        &self,
        kind: &str,
        thread: &str,
        seconds: u64,
        mode: &str,
    ) -> Result<(), String> {
        if !matches!(kind, "user" | "group") {
            return Err("Loại hội thoại phải là user hoặc group".into());
        }
        if thread.trim().is_empty() {
            return Err("Thiếu thread_id".into());
        }
        if !valid_mode(mode) {
            return Err("Chế độ không hợp lệ".into());
        }
        self.update(|s| {
            let r = s["rules"].as_array_mut().unwrap();
            r.retain(|r| r["type"] != kind || r["thread_id"] != thread);
            if seconds > 0 {
                r.push(json!({
                    "type": kind,
                    "thread_id": thread,
                    "seconds": seconds,
                    "mode": mode,
                }));
            }
            let prefix = format!("{kind}|{thread}|");
            if let Some(rf) = s.get_mut("rule_failed").and_then(Value::as_array_mut) {
                rf.retain(|v| v.as_str().is_none_or(|entry| !entry.starts_with(&prefix)));
            }
            Ok(())
        })
    }

    pub async fn tick(
        self: &Arc<Self>,
        chat: &Chat,
        ingress: &crate::ingress::Ingress,
    ) -> Result<(), String> {
        self.tick_with_target(ExecTarget::PcWeb(chat), ingress).await
    }

    pub async fn tick_mobile(
        self: &Arc<Self>,
        mobile: &crate::mobile::MobileRuntime,
        ingress: &crate::ingress::Ingress,
    ) -> Result<(), String> {
        self.tick_with_target(ExecTarget::Mobile(mobile), ingress).await
    }

    async fn tick_with_target(
        self: &Arc<Self>,
        target: ExecTarget<'_>,
        ingress: &crate::ingress::Ingress,
    ) -> Result<(), String> {
        if let Some(err) = &self.load_error {
            return Err(err.clone());
        }
        if matches!(target, ExecTarget::Mobile(_)) && !target.is_active() {
            return Ok(());
        }
        let now = crate::auth::now();
        let snapshot = self.list();
        let mut seen = build_seen(&snapshot);
        let own_uid = target.own_uid(ingress);
        let mut batch = Vec::new();
        for rule in snapshot["rules"].as_array().into_iter().flatten() {
            let Some(k) = rule["type"].as_str().map(str::to_owned) else {
                continue;
            };
            let Some(t) = rule["thread_id"].as_str().map(str::to_owned) else {
                continue;
            };
            let Some(secs) = rule["seconds"].as_u64() else {
                continue;
            };
            let mode = rule["mode"]
                .as_str()
                .filter(|m| valid_mode(m))
                .unwrap_or("auto");
            let before = now - secs as f64;
            let (canon, threads_to_scan) = target.resolve_thread_aliases(&k, &t);
            let mut queued = 0usize;
            for thread_scan in &threads_to_scan {
                if queued >= 100 {
                    break;
                }
                let mut after_ts = 0.0_f64;
                let mut after_key = String::new();
                for _ in 0..50 {
                    let store = ingress.store.clone();
                    let (k2, t2, key2) = (k.clone(), thread_scan.clone(), after_key.clone());
                    let candidates = tokio::task::spawn_blocking(move || {
                        store.deletion_candidates_after(&k2, &t2, before, after_ts, &key2)
                    })
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                    let page_len = candidates.len();
                    if let Some((last_ts, last_key, _)) = candidates.last() {
                        after_ts = *last_ts;
                        after_key = last_key.clone();
                    }
                    for (_, _, m) in candidates {
                        let Some(mid) = dedup_msg_id(&m) else {
                            continue;
                        };
                        if !is_seen_in_aliases(&seen, &k, &canon, &threads_to_scan, &mid)
                            && seen.insert((k.clone(), canon.clone(), mid))
                        {
                            let own = target.is_own_msg(&m, &own_uid);
                            batch.push((k.clone(), canon.clone(), m, now, mode.to_owned(), own));
                            queued += 1;
                            if queued >= 100 {
                                break;
                            }
                        }
                    }
                    if page_len < 100 || queued >= 100 {
                        break;
                    }
                }
            }
        }
        if !batch.is_empty() {
            let this = Arc::clone(self);
            tokio::task::spawn_blocking(move || this.add_batch_for_own(batch))
                .await
                .map_err(|e| e.to_string())??;
        }

        let pending = self.list();
        let now = crate::auth::now();
        let due_jobs: Vec<Value> = pending["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|j| {
                j["status"] == "pending"
                    && j["at"].as_f64().unwrap_or(f64::MAX) <= now
                    && j["retry_after"].as_f64().unwrap_or(0.0) <= now
            })
            .cloned()
            .collect();

        for job in due_jobs {
            if !target.is_active() {
                break;
            }
            // Serialise cancellation against execution per job so cancel_safe never stalls.
            let _run = self.running.lock().await;
            let still_pending = self.list()["jobs"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|j| j["id"] == job["id"] && j["status"] == "pending"));
            if !still_pending {
                continue;
            }
            let result = execute_with_target(target, ingress, &job).await;
            if matches!(result, Err(ExecError::NotReady)) {
                break;
            }
            let attempt_now = crate::auth::now();
            let this = Arc::clone(self);
            let job_id = job["id"].clone();
            tokio::task::spawn_blocking(move || {
                this.update(|s| {
                    {
                        let jobs = s["jobs"].as_array_mut().unwrap();
                        if let Some(j) = jobs.iter_mut().find(|j| j["id"] == job_id) {
                            match result {
                                Ok(strategy) => {
                                    j["status"] = json!("done");
                                    j["result"] = json!(strategy);
                                    j["finished_at"] = json!(attempt_now);
                                }
                                Err(ExecError::Transient(msg)) => {
                                    let attempts = j["attempts"].as_u64().unwrap_or(0) + 1;
                                    j["attempts"] = json!(attempts);
                                    j["last_error"] = json!(msg);
                                    if attempts < MAX_TRANSIENT_ATTEMPTS {
                                        j["retry_after"] = json!(attempt_now + RETRY_DELAY_SECS);
                                    } else {
                                        j["status"] = json!("failed");
                                        j["result"] = json!(msg);
                                        j["finished_at"] = json!(attempt_now);
                                    }
                                }
                                Err(ExecError::Permanent(msg)) => {
                                    j["status"] = json!("failed");
                                    j["result"] = json!(msg);
                                    j["finished_at"] = json!(attempt_now);
                                }
                                Err(ExecError::NotReady) => unreachable!(),
                            }
                        }
                    }
                    trim_finished_jobs(s);
                    Ok(())
                })
            })
            .await
            .map_err(|e| e.to_string())??;
        }
        Ok(())
    }

    pub async fn cancel_safe(self: &Arc<Self>, id: u64) -> Result<(), String> {
        let _run = self.running.lock().await;
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.cancel(id))
            .await
            .map_err(|e| e.to_string())?
    }
}

fn is_seen_in_aliases(
    seen: &HashSet<(String, String, String)>,
    kind: &str,
    canon: &str,
    aliases: &[String],
    mid: &str,
) -> bool {
    seen.contains(&(kind.to_owned(), canon.to_owned(), mid.to_owned()))
        || aliases
            .iter()
            .any(|alias| seen.contains(&(kind.to_owned(), alias.clone(), mid.to_owned())))
}

fn build_seen(snapshot: &Value) -> HashSet<(String, String, String)> {
    let mut seen: HashSet<(String, String, String)> = snapshot["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|j| j["status"] != "cancelled")
        .filter_map(|j| {
            let k = j["type"].as_str()?;
            let t = j["thread_id"].as_str()?;
            let mid = dedup_msg_id(&j["message"])?;
            Some((k.to_owned(), t.to_owned(), mid))
        })
        .collect();
    for entry in snapshot["rule_failed"].as_array().into_iter().flatten() {
        let Some(s) = entry.as_str() else {
            continue;
        };
        let mut parts = s.splitn(3, '|');
        if let (Some(k), Some(t), Some(mid)) = (parts.next(), parts.next(), parts.next()) {
            if !k.is_empty() && !t.is_empty() && !mid.is_empty() {
                seen.insert((k.to_owned(), t.to_owned(), mid.to_owned()));
            }
        }
    }
    seen
}

pub fn preview(mode: &str) -> &'static str {
    match mode {
        "phia_toi" => "Chỉ phía tôi: xoá phía bạn trên máy chủ và kho Ralo",
        "hai_phia" => "Hai phía: xoá cho mọi người trong nhóm; thất bại sẽ giữ tin",
        "thu_hoi" => "Thu hồi: thu hồi tin của bạn trên cả hai phía (trong hạn máy chủ cho phép); thất bại sẽ giữ tin",
        _ => "Tự động: thử xoá cho mọi người trong nhóm, không thì chỉ phía tôi",
    }
}

fn msg_ids(m: &Value) -> (String, String, String) {
    let gid = {
        let g = crate::store::first(m, &["id", "global_msg_id"]);
        if g.is_empty() {
            crate::store::first(&m["raw"], &["msgId", "msgID"])
        } else {
            g
        }
    };
    let cid = {
        let c = crate::store::first(m, &["client_id"]);
        if c.is_empty() {
            crate::store::first(&m["raw"], &["cliMsgId", "cliMsgID"])
        } else {
            c
        }
    };
    let owner = {
        let s = crate::zalo::cursor::text(&m["sender_id"]);
        if s.is_empty() {
            crate::zalo::cursor::text(&m["raw"]["uidFrom"])
        } else {
            s
        }
    };
    (gid, cid, owner)
}

fn is_protocol_refusal(e: &Error) -> bool {
    matches!(
        e,
        Error::Crypto(CryptoError::Inner(Some(_)) | CryptoError::Outer(Some(_)))
    )
}

fn pc_server_error_code(e: &Error) -> Option<i64> {
    match e {
        Error::Crypto(CryptoError::Inner(Some(c)) | CryptoError::Outer(Some(c))) => Some(*c),
        _ => None,
    }
}

fn mobile_server_error_code(e: &crate::mobile::login::MobileError) -> Option<i64> {
    match e {
        crate::mobile::login::MobileError::Server { code, .. } => Some(i64::from(*code)),
        _ => None,
    }
}

fn is_explicit_expired_detail(code: Option<i64>, low: &str) -> bool {
    code.is_some()
        && code != Some(-219)
        && [
            "expire",
            "quá hạn",
            "hết hạn",
            "overdue",
            "max_time",
            "time_limit",
            "timeout_delete",
            "undo_time",
        ]
        .iter()
        .any(|kw| low.contains(kw))
}

fn format_code_suffix(code: Option<i64>) -> String {
    code.map(|c| format!(" (mã {c})")).unwrap_or_default()
}

fn format_recall_error(code: Option<i64>, detail: &str) -> String {
    let low = detail.to_lowercase();
    let suffix = format_code_suffix(code);
    if code == Some(-105) {
        format!(
            "Không thu hồi được tin nhắn: phía người nhận không hỗ trợ thu hồi (mã -105): {detail}"
        )
    } else if code == Some(-219) {
        format!(
            "Không thu hồi được tin nhắn: dữ liệu gửi lên không hợp lệ (mã -219): {detail}"
        )
    } else if is_explicit_expired_detail(code, &low) {
        format!(
            "Không thu hồi được tin nhắn: đã quá hạn thu hồi của máy chủ{suffix}: {detail}"
        )
    } else if let Some(c) = code {
        format!("Không thu hồi được tin nhắn: máy chủ từ chối (mã {c}): {detail}")
    } else {
        format!("Không thu hồi được tin nhắn: {detail}")
    }
}

fn format_admin_delete_error(code: Option<i64>, detail: &str) -> String {
    let low = detail.to_lowercase();
    let suffix = format_code_suffix(code);
    if code == Some(114)
        || [
            "permission",
            "admin",
            "quyền",
            "quản trị",
            "not allow",
            "denied",
            "forbidden",
        ]
        .iter()
        .any(|kw| low.contains(kw))
    {
        format!(
            "Không xoá được cho mọi người trong nhóm: không đủ quyền quản trị{suffix}: {detail}"
        )
    } else if code == Some(-219)
        || ["invalid data", "invalid param", "dữ liệu"]
            .iter()
            .any(|kw| low.contains(kw))
    {
        format!(
            "Không xoá được cho mọi người trong nhóm: dữ liệu tin nhắn không hợp lệ hoặc máy chủ từ chối{suffix}: {detail}"
        )
    } else if is_explicit_expired_detail(code, &low) {
        format!(
            "Không xoá được cho mọi người trong nhóm: đã quá hạn xoá cho mọi người của máy chủ{suffix}: {detail}"
        )
    } else if let Some(c) = code {
        format!("Không xoá được cho mọi người trong nhóm: máy chủ từ chối (mã {c}): {detail}")
    } else {
        format!("Không xoá được cho mọi người trong nhóm: {detail}")
    }
}

fn format_only_me_error(code: Option<i64>, detail: &str) -> String {
    match code {
        Some(c) => format!("Không xoá được phía tôi (mã {c}): {detail}"),
        None => format!("Không xoá được phía tôi: {detail}"),
    }
}

fn is_auth_error(e: &Error) -> bool {
    matches!(e, Error::LoggedOut) || keep_alive_auth_error(e)
}

#[derive(Clone, Copy)]
enum ExecTarget<'a> {
    PcWeb(&'a Chat),
    Mobile(&'a crate::mobile::MobileRuntime),
}

impl ExecTarget<'_> {
    fn own_uid(&self, ingress: &crate::ingress::Ingress) -> String {
        match self {
            Self::PcWeb(chat) => chat.own(),
            Self::Mobile(mobile) => mobile
                .routing_uid()
                .unwrap_or_else(|| ingress.own_uid().to_owned()),
        }
    }

    fn is_active(&self) -> bool {
        match self {
            Self::PcWeb(chat) => chat.is_active(),
            Self::Mobile(mobile) => {
                mobile.session_snapshot().is_some_and(|s| !s.is_expired())
                    && mobile.is_session_active()
            }
        }
    }

    fn is_own_msg(&self, m: &Value, own_uid: &str) -> bool {
        if is_own(m, own_uid) {
            return true;
        }
        if let Self::Mobile(mobile) = self {
            return mobile
                .session_snapshot()
                .is_some_and(|s| is_own(m, &s.uid.to_string()));
        }
        false
    }

    fn resolve_thread_aliases(&self, kind: &str, thread: &str) -> (String, Vec<String>) {
        match self {
            Self::PcWeb(_) => (thread.to_owned(), vec![thread.to_owned()]),
            Self::Mobile(mobile) => {
                let id_map = mobile.id_map();
                let id_kind = id_kind_for_thread_type(kind);
                let canon = id_map.canonical_id(id_kind, thread);
                let mut aliases = id_map.alias_ids(id_kind, thread);
                if !aliases.iter().any(|a| a == thread) {
                    aliases.push(thread.to_owned());
                }
                if !aliases.iter().any(|a| a == &canon) {
                    aliases.push(canon.clone());
                }
                (canon, aliases)
            }
        }
    }
}

enum ExecError {
    Permanent(String),
    Transient(String),
    NotReady,
}

async fn delete(chat: &Chat, k: &str, t: &str, m: &Value, only_me: bool) -> Result<(), Error> {
    let group = k == "group";
    let (gid, cid, owner) = msg_ids(m);
    let own = is_own(m, &chat.own());
    let owner = if owner.is_empty() || (own && (owner == "0" || owner == "me")) {
        if own {
            chat.own()
        } else if !group {
            t.to_owned()
        } else {
            owner
        }
    } else {
        owner
    };
    chat.request(
        true,
        if group { GROUP } else { CHAT },
        if group {
            "/api/group/deletemsg"
        } else {
            "/api/message/delete"
        },
        json!({
            if group { "grid" } else { "toid" }: t,
            "cliMsgId": crate::zalo::chat::new_client_id().to_string(),
            "imei": chat.device(),
            "onlyMe": if only_me { 1 } else { 0 },
            "msgs": [{
                "cliMsgId": cid,
                "globalMsgId": gid,
                "ownerId": owner,
                "destId": t
            }]
        }),
    )
    .await
    .map(|_| ())
}

fn map_exec_err(e: Error, msg: impl FnOnce(&Error) -> String) -> ExecError {
    if is_auth_error(&e) {
        ExecError::NotReady
    } else {
        let text = msg(&e);
        if is_protocol_refusal(&e) {
            ExecError::Permanent(text)
        } else {
            ExecError::Transient(text)
        }
    }
}

fn map_mobile_exec_err(
    e: crate::mobile::login::MobileError,
    msg: impl FnOnce(&crate::mobile::login::MobileError) -> String,
) -> ExecError {
    use crate::mobile::login::MobileError;
    if e.is_terminal_auth_error()
        || e.status_code() == axum::http::StatusCode::UNAUTHORIZED
        || matches!(e, MobileError::SessionExpired { .. } | MobileError::SafetyGate(_))
    {
        return ExecError::NotReady;
    }
    let text = msg(&e);
    match e {
        MobileError::Transport(_) | MobileError::Timeout(_) => ExecError::Transient(text),
        MobileError::Server { code, .. } if matches!(code, 429 | 500..=599) => {
            ExecError::Transient(text)
        }
        MobileError::Server { .. }
        | MobileError::InvalidArgument(_)
        | MobileError::Crypto(_)
        | MobileError::Storage(_) => ExecError::Permanent(text),
        MobileError::SessionExpired { .. } | MobileError::SafetyGate(_) => ExecError::NotReady,
    }
}

fn resolve_mobile_actor_i64(
    mobile: &crate::mobile::MobileRuntime,
    own_uid: &str,
    session_uid: i64,
    raw: &str,
) -> i64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" || trimmed == "me" {
        return 0;
    }
    if trimmed == own_uid {
        return session_uid;
    }
    let wire = mobile
        .id_map()
        .wire_mobile_id(crate::mobile::id_map::IdKind::User, trimmed);
    wire.trim()
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0 && v <= i64::from(u32::MAX))
        .unwrap_or(0)
}

async fn pc_delete_only_me(chat: &Chat, k: &str, t: &str, m: &Value) -> Result<&'static str, ExecError> {
    delete(chat, k, t, m, true)
        .await
        .map(|()| "phia_toi")
        .map_err(|e| {
            map_exec_err(e, |e| {
                format_only_me_error(pc_server_error_code(e), &e.to_string())
            })
        })
}

async fn pc_recall(
    chat: &Chat,
    k: &str,
    t: &str,
    gid: &str,
    cid: &str,
) -> Result<&'static str, ExecError> {
    chat.undo_message(k, t, gid, cid.parse::<u64>().ok())
        .await
        .map(|_| "thu_hoi")
        .map_err(|e| {
            map_exec_err(e, |e| {
                format_recall_error(pc_server_error_code(e), &e.to_string())
            })
        })
}

async fn execute_pc_web(
    chat: &Chat,
    k: &str,
    t: &str,
    m: &Value,
    mode: &str,
    own: bool,
    gid: &str,
    cid: &str,
) -> Result<&'static str, ExecError> {
    match mode {
        "thu_hoi" => {
            if !own {
                return Err(ExecError::Permanent(
                    "Chỉ thu hồi được tin của bạn".into(),
                ));
            }
            pc_recall(chat, k, t, gid, cid).await
        }
        "phia_toi" => pc_delete_only_me(chat, k, t, m).await,
        "hai_phia" => {
            if k != "group" {
                Err(ExecError::Permanent(
                    "Chat riêng không xoá cho người kia được; dùng thu_hoi nếu muốn thu hồi"
                        .into(),
                ))
            } else {
                delete(chat, k, t, m, false)
                    .await
                    .map(|()| "xoa_moi_nguoi")
                    .map_err(|e| {
                        map_exec_err(e, |e| {
                            format_admin_delete_error(pc_server_error_code(e), &e.to_string())
                        })
                    })
            }
        }
        _ => {
            if k == "group" {
                match delete(chat, k, t, m, false).await {
                    Ok(()) => Ok("xoa_moi_nguoi"),
                    Err(e) if is_auth_error(&e) => Err(ExecError::NotReady),
                    Err(e) if !is_protocol_refusal(&e) => {
                        Err(ExecError::Transient(e.to_string()))
                    }
                    Err(_) => pc_delete_only_me(chat, k, t, m).await,
                }
            } else {
                pc_delete_only_me(chat, k, t, m).await
            }
        }
    }
}

struct MobileExecCtx<'a> {
    mobile: &'a crate::mobile::MobileRuntime,
    is_group: bool,
    tid: i64,
    session_uid: i64,
    send_to_me_id: i64,
    own: bool,
    own_uid: &'a str,
    eff_owner: &'a str,
    eff_gid: &'a str,
    eff_cid: &'a str,
    wire_mt: i32,
}

async fn run_mobile_recall(ctx: &MobileExecCtx<'_>) -> Result<&'static str, ExecError> {
    let gmi = ctx
        .eff_gid
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| {
            ExecError::Permanent("Không thu hồi được tin nhắn: thiếu msg_id hợp lệ".into())
        })?;
    let mut cmi = ctx.eff_cid.parse::<i64>().ok().filter(|&v| v > 0).unwrap_or(0);
    if cmi <= 0 {
        cmi = gmi;
    }
    let sender_id = if ctx.own {
        ctx.session_uid
    } else {
        let sid = resolve_mobile_actor_i64(ctx.mobile, ctx.own_uid, ctx.session_uid, ctx.eff_owner);
        if sid > 0 { sid } else { ctx.session_uid }
    };
    if sender_id <= 0 {
        return Err(ExecError::Permanent("sender_id mobile không hợp lệ".into()));
    }
    let recall_tid = if !ctx.is_group && ctx.tid == ctx.session_uid && ctx.send_to_me_id > 0 {
        ctx.send_to_me_id
    } else {
        ctx.tid
    };
    ctx.mobile
        .recall_message(ctx.is_group, recall_tid, cmi, gmi, ctx.wire_mt, sender_id)
        .await
        .map(|_| "thu_hoi")
        .map_err(|e| {
            map_mobile_exec_err(e, |e| {
                format_recall_error(mobile_server_error_code(e), &e.to_string())
            })
        })
}

fn wire_mt_from_raw(raw: &Value, kind_fallback: Option<&str>) -> Option<i32> {
    if let Some(s) = raw["msgType"].as_str().filter(|s| !s.trim().is_empty()) {
        return Some(crate::mobile::chat::wire_server_msg_type(s));
    }
    if let Some(n) = raw["msgType"]
        .as_i64()
        .filter(|&n| n > 0 && n <= i64::from(i32::MAX))
    {
        return Some(n as i32);
    }
    kind_fallback
        .filter(|s| !s.trim().is_empty())
        .map(crate::mobile::chat::wire_server_msg_type)
}

async fn run_mobile_delete(
    ctx: &MobileExecCtx<'_>,
    only_me: bool,
) -> Result<&'static str, ExecError> {
    let has_cid = !ctx.eff_cid.is_empty() && ctx.eff_cid != "0";
    let has_gid = !ctx.eff_gid.is_empty() && ctx.eff_gid != "0";
    if !has_cid && (!only_me || !has_gid) {
        return Err(ExecError::Permanent("Thiếu mã tin nhắn để xoá".into()));
    }
    let wire_cid = if has_cid { ctx.eff_cid } else { "" };
    // APK iqv.java:47 & bb20.java:69: gmi rỗng khi chưa có globalMsgId tách biệt khỏi cliMsgId.
    let wire_gmi = if !has_gid || (has_cid && ctx.eff_gid == ctx.eff_cid) {
        ""
    } else {
        ctx.eff_gid
    };
    let owner_id = if ctx.own
        || ctx.eff_owner.is_empty()
        || ctx.eff_owner == "0"
        || ctx.eff_owner == "me"
    {
        if ctx.own {
            ctx.session_uid
        } else if !ctx.is_group {
            ctx.tid
        } else {
            0
        }
    } else {
        let oid = resolve_mobile_actor_i64(ctx.mobile, ctx.own_uid, ctx.session_uid, ctx.eff_owner);
        if oid > 0 {
            oid
        } else if !ctx.is_group {
            ctx.tid
        } else {
            0
        }
    };
    if owner_id <= 0 {
        return Err(ExecError::Permanent(
            "Không xác định được owner_id mobile để xoá tin nhắn".into(),
        ));
    }
    ctx.mobile
        .delete_message(
            ctx.is_group,
            ctx.tid,
            owner_id,
            wire_cid,
            wire_gmi,
            ctx.wire_mt,
            only_me,
        )
        .await
        .map(|_| if only_me { "phia_toi" } else { "xoa_moi_nguoi" })
        .map_err(|e| {
            map_mobile_exec_err(e, |e| {
                let code = mobile_server_error_code(e);
                let detail = e.to_string();
                if only_me {
                    format_only_me_error(code, &detail)
                } else {
                    format_admin_delete_error(code, &detail)
                }
            })
        })
}

#[allow(clippy::too_many_arguments)]
async fn execute_mobile(
    mobile: &crate::mobile::MobileRuntime,
    ingress: &crate::ingress::Ingress,
    k: &str,
    t: &str,
    m: &Value,
    mode: &str,
    own: bool,
    own_uid: &str,
    gid: &str,
    cid: &str,
    owner: &str,
) -> Result<(&'static str, String, String), ExecError> {
    if mode == "thu_hoi" && !own {
        return Err(ExecError::Permanent(
            "Chỉ thu hồi được tin của bạn".into(),
        ));
    }
    if mode == "hai_phia" && k != "group" {
        return Err(ExecError::Permanent(
            "Chat riêng không xoá cho người kia được; dùng thu_hoi nếu muốn thu hồi"
                .into(),
        ));
    }
    let Some(session) = mobile.session_snapshot().filter(|s| !s.is_expired()) else {
        return Err(ExecError::NotReady);
    };
    if !mobile.is_session_active() {
        return Err(ExecError::NotReady);
    }
    let is_group = k == "group";
    let id_kind = id_kind_for_thread_type(k);
    let id_map = mobile.id_map();
    let wire_tid = id_map.wire_mobile_id(id_kind, t.trim());
    let tid = wire_tid
        .trim()
        .parse::<i64>()
        .ok()
        .filter(|&v| v > 0 && v <= i64::from(u32::MAX))
        .or_else(|| {
            t.trim()
                .parse::<i64>()
                .ok()
                .filter(|&v| v > 0 && v <= i64::from(u32::MAX))
        })
        .ok_or_else(|| ExecError::Permanent("thread_id mobile không hợp lệ".into()))?;

    let mut eff_gid = gid.trim().to_owned();
    let mut eff_cid = cid.trim().to_owned();
    let mut eff_owner = owner.trim().to_owned();
    let mut wire_mt = wire_mt_from_raw(&m["raw"], m["kind"].as_str()).unwrap_or(1);

    let mut aliases = id_map.alias_ids(id_kind, t.trim());
    if !aliases.iter().any(|a| a == t.trim()) {
        aliases.push(t.trim().to_owned());
    }
    if (eff_gid.is_empty() || eff_gid == "0" || eff_gid == eff_cid)
        && !eff_cid.is_empty()
        && eff_cid != "0"
    {
        let store = ingress.store.clone();
        let kind_owned = k.to_owned();
        let aliases_for_resolve = aliases.clone();
        let target_cmi = eff_cid.clone();
        if let Ok(Ok(Some(resolved))) = tokio::task::spawn_blocking(move || {
            store.resolve_msg_id_many(&kind_owned, &aliases_for_resolve, &target_cmi)
        })
        .await
        {
            let resolved = resolved.trim().to_owned();
            if !resolved.is_empty() && resolved != "0" && resolved != eff_cid {
                eff_gid = resolved;
            }
        }
    }
    if eff_gid.is_empty()
        || eff_gid == "0"
        || eff_gid == eff_cid
        || eff_cid.is_empty()
        || m["raw"]["msgType"].is_null()
    {
        let store = ingress.store.clone();
        let kind_owned = k.to_owned();
        let target_gmi = eff_gid.clone();
        let target_cmi = eff_cid.clone();
        if let Ok(Ok((history, _))) = tokio::task::spawn_blocking(move || {
            store.history_many(&kind_owned, &aliases, 100, 0, None)
        })
        .await
        {
            if let Some(found) = history.iter().rev().find(|item| {
                let id_match = !target_gmi.is_empty()
                    && target_gmi != "0"
                    && (item.get("id").and_then(Value::as_str) == Some(target_gmi.as_str())
                        || crate::zalo::cursor::text(&item["raw"]["msgId"]).trim() == target_gmi);
                let cmi_match = !target_cmi.is_empty()
                    && target_cmi != "0"
                    && (item.get("client_id").and_then(Value::as_str) == Some(target_cmi.as_str())
                        || crate::zalo::cursor::text(&item["raw"]["cliMsgId"]).trim()
                            == target_cmi);
                id_match || cmi_match
            }) {
                if eff_cid.is_empty() || eff_cid == "0" {
                    let cmi_num = crate::mobile::msg_ops::json_i64_field(
                        &found["raw"],
                        &["cliMsgId", "cmi"],
                    );
                    if cmi_num > 0 {
                        eff_cid = cmi_num.to_string();
                    } else {
                        let c = crate::zalo::cursor::text(&found["client_id"]).trim().to_owned();
                        if !c.is_empty() && c != "0" {
                            eff_cid = c;
                        }
                    }
                }
                let server_mid = [
                    &found["raw"]["msgId"],
                    &found["raw"]["globalMsgId"],
                    &found["raw"]["gmi"],
                    &found["global_msg_id"],
                    &found["id"],
                ]
                .into_iter()
                .map(|v| crate::zalo::cursor::text(v).trim().to_owned())
                .find(|s| !s.is_empty() && s != "0" && s.as_str() != eff_cid)
                .unwrap_or_default();
                if !server_mid.is_empty()
                    && (eff_gid.is_empty() || eff_gid == "0" || eff_gid == eff_cid)
                {
                    eff_gid = server_mid;
                }
                if let Some(mt) = wire_mt_from_raw(&found["raw"], None) {
                    wire_mt = mt;
                }
                if eff_owner.is_empty() || eff_owner == "0" {
                    let s = crate::store::first(&found["raw"], &["uidFrom", "fromUid", "si"]);
                    if !s.is_empty() && s != "0" {
                        eff_owner = s;
                    }
                }
            }
        }
    }
    if wire_mt <= 0 {
        wire_mt = 1;
    }

    let ctx = MobileExecCtx {
        mobile,
        is_group,
        tid,
        session_uid: session.uid,
        send_to_me_id: session.send_to_me_id,
        own,
        own_uid,
        eff_owner: &eff_owner,
        eff_gid: &eff_gid,
        eff_cid: &eff_cid,
        wire_mt,
    };
    let strategy = match mode {
        "thu_hoi" => run_mobile_recall(&ctx).await?,
        "phia_toi" => run_mobile_delete(&ctx, true).await?,
        "hai_phia" => run_mobile_delete(&ctx, false).await?,
        _ => {
            if is_group {
                match run_mobile_delete(&ctx, false).await {
                    Ok(s) => s,
                    Err(ExecError::Permanent(_)) => run_mobile_delete(&ctx, true).await?,
                    Err(e) => return Err(e),
                }
            } else {
                run_mobile_delete(&ctx, true).await?
            }
        }
    };
    Ok((strategy, eff_gid, eff_cid))
}

#[cfg(test)]
async fn execute(
    chat: &Chat,
    ingress: &crate::ingress::Ingress,
    j: &Value,
) -> Result<String, ExecError> {
    execute_with_target(ExecTarget::PcWeb(chat), ingress, j).await
}

async fn execute_with_target(
    target: ExecTarget<'_>,
    ingress: &crate::ingress::Ingress,
    j: &Value,
) -> Result<String, ExecError> {
    let k = j["type"].as_str().unwrap_or("");
    let t = j["thread_id"].as_str().unwrap_or("");
    let m = &j["message"];
    let mode = j["mode"].as_str().unwrap_or("auto");
    let own_uid = target.own_uid(ingress);
    let own = target.is_own_msg(m, &own_uid);
    let (gid, cid, owner) = msg_ids(m);

    let (strategy, eff_gid, eff_cid) = match target {
        ExecTarget::PcWeb(chat) => {
            let s = execute_pc_web(chat, k, t, m, mode, own, &gid, &cid).await?;
            (s, gid, cid)
        }
        ExecTarget::Mobile(mobile) => {
            execute_mobile(mobile, ingress, k, t, m, mode, own, &own_uid, &gid, &cid, &owner).await?
        }
    };

    let is_delete = strategy != "thu_hoi";
    let ids = json!({"msgId": eff_gid, "cliMsgId": eff_cid});
    let store = ingress.store.clone();
    let k2 = k.to_owned();
    let mode2 = mode.to_owned();
    let (event_thread, threads) = target.resolve_thread_aliases(k, t);
    let event_thread_q = event_thread.clone();
    let deleted_at = crate::auth::now();
    let (changed, keep) = tokio::task::spawn_blocking(move || {
        let keep = store.ralo_auto_delete_keep_many(&k2, &event_thread_q, &threads)?;
        let changed = if keep {
            store.mark_ralo_deleted_many(&k2, &threads, &ids, deleted_at, &mode2, strategy)?
        } else {
            store.change_message_many(&k2, &threads, &ids, is_delete)?
        };
        Ok::<_, crate::store::Error>((changed, keep))
    })
    .await
    .map_err(|e| ExecError::Transient(e.to_string()))?
    .map_err(|e| ExecError::Transient(e.to_string()))?;
    let sse = if keep {
        json!({
            "type": "delete",
            "thread_type": k,
            "thread_id": event_thread,
            "msg_ids": changed,
            "kept": true,
            "ralo_deleted": true,
            "mode": mode,
            "result": strategy,
            "at": deleted_at,
        })
    } else {
        json!({
            "type": if is_delete { "delete" } else { "recall" },
            "thread_type": k,
            "thread_id": event_thread,
            "msg_ids": changed,
            "at": deleted_at,
        })
    };
    ingress.events.publish_for(&own_uid, sse);
    Ok(strategy.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        for (s, n) in [
            ("90s", 90),
            ("90S", 90),
            (" 15M ", 900),
            ("2h", 7200),
            ("2H", 7200),
            ("3d", 259200),
            ("3D", 259200),
            ("42", 42),
            ("999999d", 86399913600),
        ] {
            assert_eq!(duration(&json!(s)), Ok(n), "{s}");
        }
        assert_eq!(duration(&json!(0)), Ok(0));
        for v in [
            json!(-1),
            json!(1.5),
            json!(""),
            json!("   "),
            json!("s"),
            json!("2x"),
            json!("+10s"),
            json!("18446744073709551615d"),
        ] {
            assert!(duration(&v).is_err(), "{v}");
        }
    }

    #[test]
    fn preview_for_message_matrix() {
        let base_s = 1_700_000_000.0;
        let base_ms = base_s * 1000.0;

        for (mode, kind, own, ts, exp_scope, exp_strategy, exp_two_sided) in [
            ("auto", "user", true, Some(base_ms), "phia_toi", "phia_toi", false),
            ("auto", "user", false, Some(base_s), "phia_toi", "phia_toi", false),
            ("auto", "group", true, Some(base_s), "co_the_hai_phia", "xoa_moi_nguoi", true),
            ("auto", "group", false, Some(base_s), "co_the_hai_phia", "xoa_moi_nguoi", true),
            ("hai_phia", "user", true, Some(base_s), "khong_the_hai_phia", "khong_the_hai_phia", false),
            ("hai_phia", "user", false, Some(base_s), "khong_the_hai_phia", "khong_the_hai_phia", false),
            ("hai_phia", "group", true, Some(base_s), "co_the_hai_phia", "xoa_moi_nguoi", true),
            ("hai_phia", "group", false, Some(base_s), "co_the_hai_phia", "xoa_moi_nguoi", true),
            ("phia_toi", "user", true, Some(base_s), "phia_toi", "phia_toi", false),
            ("phia_toi", "user", false, Some(base_s), "phia_toi", "phia_toi", false),
            ("phia_toi", "group", true, None, "phia_toi", "phia_toi", false),
            ("phia_toi", "group", false, None, "phia_toi", "phia_toi", false),
            ("thu_hoi", "user", true, Some(base_s), "thu_hoi", "thu_hoi", true),
            ("thu_hoi", "user", false, Some(base_s), "khong_the_thu_hoi", "khong_the_thu_hoi", false),
            ("thu_hoi", "group", true, Some(base_s), "thu_hoi", "thu_hoi", true),
            ("thu_hoi", "group", false, Some(base_s), "khong_the_thu_hoi", "khong_the_thu_hoi", false),
        ] {
            let p = preview_for_message(kind, own, ts, base_s + 3600.0, mode);
            assert_eq!(p["che_do"], mode, "{mode}/{kind}/{own}");
            assert_eq!(p["scope"], exp_scope, "{mode}/{kind}/{own}");
            assert_eq!(p["strategy"], exp_strategy, "{mode}/{kind}/{own}");
            assert_eq!(p["two_sided"], exp_two_sided, "{mode}/{kind}/{own}");
            let sum = p["summary"].as_str().unwrap();
            assert!(!sum.is_empty(), "{mode}/{kind}/{own}");
            assert!(!sum.to_ascii_lowercase().contains("zalo"), "{mode}/{kind}/{own}: {sum}");
        }

        for m in ["auto", "hai_phia", "phia_toi", "thu_hoi"] {
            let text = preview(m).to_ascii_lowercase();
            assert!(!text.contains("zalo"), "{m}");
            assert!(!text.contains("quản trị"), "{m}");
        }
        assert!(!preview("auto").to_ascii_lowercase().contains("thu hồi"));
        assert!(!preview("hai_phia").to_ascii_lowercase().contains("thu hồi"));
        assert!(!preview("phia_toi").to_ascii_lowercase().contains("thu hồi"));
        assert!(preview("thu_hoi").to_ascii_lowercase().contains("thu hồi"));
    }

    #[test]
    fn durable_cancel_rule_validation_and_compaction() {
        let f = crate::test_support::Fixture::new();
        let path = f.0.join("auto.json");
        let q = Scheduler::open(path.clone()).unwrap();

        assert!(q.add("invalid", "a", json!({"id": "x"}), 10.0, "auto").is_err());
        assert!(q.add("user", "  ", json!({"id": "x"}), 10.0, "auto").is_err());
        assert!(q.add("user", "a", json!({"id": "x"}), -1.0, "auto").is_err());
        assert!(q.add("user", "a", json!({"id": "x"}), 10.0, "bad").is_err());
        assert!(q.rule_with_mode("user", " ", 60, "auto").is_err());
        assert!(q.rule_with_mode("user", "a", 60, "bad").is_err());

        let long_text = "ă".repeat(250);
        let j = q
            .add_for_own(
                "user",
                "a",
                json!({
                    "id": "x",
                    "text": long_text,
                    "extra_blob": "should_be_stripped",
                    "raw": {"msgId": "x", "cliMsgId": "1", "big": "drop"}
                }),
                10.0,
                "auto",
                true,
            )
            .unwrap();
        assert_eq!(j["message"]["text"].as_str().unwrap().chars().count(), 200);
        assert!(j["message"].get("extra_blob").is_none());
        assert!(j["message"]["raw"].get("big").is_none());
        assert_eq!(j["strategy_preview"]["strategy"], "phia_toi");

        q.rule_with_mode("user", "a", 60, "phia_toi").unwrap();
        drop(q);

        let q = Scheduler::open(path.clone()).unwrap();
        assert_eq!(q.list()["rules"][0]["seconds"], 60);
        assert_eq!(q.list()["rules"][0]["mode"], "phia_toi");
        q.cancel(j["id"].as_u64().unwrap()).unwrap();
        assert_eq!(q.list()["jobs"][0]["status"], "cancelled");
        assert!(q.cancel(j["id"].as_u64().unwrap()).is_err());
        assert!(q.cancel(99).is_err());

        let j_thu_hoi = q
            .add("user", "b", json!({"id": "y", "is_self": true}), 20.0, "thu_hoi")
            .unwrap();
        assert_eq!(j_thu_hoi["mode"], "thu_hoi");
        assert_eq!(j_thu_hoi["strategy_preview"]["strategy"], "thu_hoi");
        q.rule_with_mode("user", "b", 120, "thu_hoi").unwrap();
        drop(q);

        let reopened = Scheduler::open(path).unwrap();
        assert_eq!(reopened.list()["jobs"][1]["mode"], "thu_hoi");
        assert_eq!(reopened.list()["rules"][1]["mode"], "thu_hoi");
    }

    #[test]
    fn corrupt_and_invalid_schema_not_reset() {
        let f = crate::test_support::Fixture::new();
        let path = f.0.join("auto.json");
        std::fs::write(&path, b"broken").unwrap();
        assert!(Scheduler::open(path.clone()).is_err());

        std::fs::write(
            &path,
            json!({
                "next": 2,
                "jobs": [{"id": 1, "type": "user", "thread_id": "a", "at": 10.0, "mode": "auto", "status": "bogus", "message": {}}],
                "rules": []
            })
            .to_string(),
        )
        .unwrap();
        assert!(Scheduler::open(path).is_err());
    }

    #[test]
    fn store_deletion_message_rejects_zero_and_empty() {
        let f = crate::test_support::Fixture::new();
        let store = crate::store::Store::open(&f.0, "own").unwrap();
        store
            .record(
                "user",
                "peer",
                &json!({"id": "m-1", "client_id": "c-1", "sender_id": "peer", "text": "hi", "time": 100.0}),
            )
            .unwrap();
        assert_eq!(store.deletion_message("user", "peer", "0").unwrap(), None);
        assert_eq!(store.deletion_message("user", "peer", " 0 ").unwrap(), None);
        assert_eq!(store.deletion_message("user", "peer", "").unwrap(), None);
        assert!(store.deletion_message("user", "peer", "m-1").unwrap().is_some());
    }

    #[test]
    fn compact_message_and_dedup_msg_id_fallbacks() {
        let msg_gid = json!({
            "id": "",
            "global_msg_id": "g-1",
            "client_id": "c-1",
            "raw": {"msgId": "0", "cliMsgId": "c-1"}
        });
        let c1 = compact_message(&msg_gid);
        assert_eq!(c1["id"], "g-1");
        assert_eq!(c1["global_msg_id"], "g-1");
        assert_eq!(dedup_msg_id(&msg_gid).as_deref(), Some("g-1"));
        assert_eq!(dedup_msg_id(&c1).as_deref(), Some("g-1"));

        let msg_raw = json!({
            "id": "0",
            "global_msg_id": "0",
            "client_id": "c-2",
            "raw": {
                "msgId": "m-1",
                "msgID": "m-2",
                "cliMsgId": "c-2",
                "cliMsgID": "c-2b",
                "globalMsgId": "g-2",
                "uidFrom": "u-1",
                "ts": 12345
            }
        });
        let c2 = compact_message(&msg_raw);
        assert_eq!(c2["id"], "m-1");
        assert_eq!(c2["raw"]["msgID"], "m-2");
        assert_eq!(c2["raw"]["cliMsgID"], "c-2b");
        assert_eq!(c2["raw"]["globalMsgId"], "g-2");
        assert_eq!(dedup_msg_id(&msg_raw).as_deref(), Some("m-1"));
        assert_eq!(dedup_msg_id(&c2).as_deref(), Some("m-1"));

        let msg_client = json!({
            "id": "0",
            "client_id": "c-only",
            "raw": {}
        });
        let c3 = compact_message(&msg_client);
        assert!(c3["id"].is_null());
        assert_eq!(dedup_msg_id(&msg_client).as_deref(), Some("c-only"));
        assert_eq!(dedup_msg_id(&c3).as_deref(), Some("c-only"));

        let msg_raw_cli = json!({
            "id": "",
            "client_id": "0",
            "raw": {"cliMsgID": "c-raw"}
        });
        assert_eq!(dedup_msg_id(&msg_raw_cli).as_deref(), Some("c-raw"));

        assert_eq!(
            dedup_msg_id(&json!({"id": "0", "client_id": "", "raw": {"msgId": "0", "cliMsgId": "0"}})),
            None
        );
    }

    #[test]
    fn trim_finished_jobs_rule_failed_and_rule_clear() {
        let f = crate::test_support::Fixture::new();
        let path = f.0.join("auto.json");

        // Backward compat: state file without "rule_failed" loads cleanly.
        std::fs::write(
            &path,
            json!({"next": 1, "jobs": [], "rules": []}).to_string(),
        )
        .unwrap();
        let q = Scheduler::open(path.clone()).unwrap();
        assert_eq!(q.list()["rule_failed"], json!([]));

        // Invalid "rule_failed" schema is rejected.
        let bad_path = f.0.join("bad.json");
        std::fs::write(
            &bad_path,
            json!({"next": 1, "jobs": [], "rules": [], "rule_failed": [123]}).to_string(),
        )
        .unwrap();
        assert!(Scheduler::open(bad_path).is_err());

        // Seed 2 done + 1 cancelled + 502 failed jobs -> drops done/cancelled first, then oldest 2 failed.
        q.update(|s| {
            let mut jobs = Vec::new();
            let mut next_id = 1u64;
            for (idx, status) in ["done", "cancelled", "done"].into_iter().enumerate() {
                jobs.push(json!({
                    "id": next_id,
                    "type": "user",
                    "thread_id": "thread-a",
                    "message": {"id": format!("dc-{idx}")},
                    "at": 10.0,
                    "mode": "auto",
                    "status": status,
                }));
                next_id += 1;
            }
            for idx in 0..(MAX_FINISHED_JOBS + 2) {
                let thread = if idx == 0 { "thread-a" } else { "thread-b" };
                let msg = if idx == 10 {
                    json!({"id": Value::Null, "client_id": "cid-10", "raw": {}})
                } else {
                    json!({"id": format!("f-{idx}")})
                };
                jobs.push(json!({
                    "id": next_id,
                    "type": "user",
                    "thread_id": thread,
                    "message": msg,
                    "at": 10.0,
                    "mode": "auto",
                    "status": "failed",
                }));
                next_id += 1;
            }
            s["next"] = json!(next_id);
            s["jobs"] = Value::Array(jobs);
            trim_finished_jobs(s);
            Ok(())
        })
        .unwrap();

        let snap = q.list();
        assert_eq!(snap["jobs"].as_array().unwrap().len(), MAX_FINISHED_JOBS);
        assert!(snap["jobs"].as_array().unwrap().iter().all(|j| j["status"] == "failed"));
        assert_eq!(
            snap["rule_failed"],
            json!(["user|thread-a|f-0", "user|thread-b|f-1"])
        );

        // build_seen includes both rule_failed and remaining jobs (including client_id fallback).
        let seen = build_seen(&snap);
        assert!(seen.contains(&("user".to_owned(), "thread-a".to_owned(), "f-0".to_owned())));
        assert!(seen.contains(&("user".to_owned(), "thread-b".to_owned(), "f-1".to_owned())));
        assert!(seen.contains(&("user".to_owned(), "thread-b".to_owned(), "cid-10".to_owned())));
        let aliases = vec![
            "thread-a".to_owned(),
            "thread-b".to_owned(),
            "canon-thread".to_owned(),
        ];
        assert!(is_seen_in_aliases(&seen, "user", "canon-thread", &aliases, "f-0"));
        assert!(is_seen_in_aliases(&seen, "user", "canon-thread", &aliases, "f-1"));
        assert!(is_seen_in_aliases(&seen, "user", "canon-thread", &aliases, "cid-10"));
        assert!(!is_seen_in_aliases(&seen, "user", "canon-thread", &aliases, "unseen-mid"));
        assert!(!is_seen_in_aliases(&seen, "group", "canon-thread", &aliases, "f-0"));

        // Updating rule for thread-a clears only thread-a entries; disabling thread-b clears thread-b.
        q.rule_with_mode("user", "thread-a", 60, "auto").unwrap();
        assert_eq!(q.list()["rule_failed"], json!(["user|thread-b|f-1"]));
        q.rule_with_mode("user", "thread-b", 0, "auto").unwrap();
        assert_eq!(q.list()["rule_failed"], json!([]));

        // rule_failed is deduplicated and capped at MAX_RULE_FAILED (2000).
        q.update(|s| {
            s["rule_failed"] = Value::Array(
                (0..1999)
                    .map(|i| json!(format!("user|t|{i}")))
                    .collect(),
            );
            let mut jobs = Vec::new();
            for i in 0..(MAX_FINISHED_JOBS + 5) {
                jobs.push(json!({
                    "id": i + 1,
                    "type": "user",
                    "thread_id": "t",
                    "message": {"id": format!("new-{i}")},
                    "at": 10.0,
                    "mode": "auto",
                    "status": "failed",
                }));
            }
            s["jobs"] = Value::Array(jobs);
            trim_finished_jobs(s);
            Ok(())
        })
        .unwrap();
        let rf = q.list()["rule_failed"].as_array().unwrap().clone();
        assert_eq!(rf.len(), MAX_RULE_FAILED);
        assert_eq!(rf.last().unwrap(), "user|t|new-4");
    }

    #[test]
    fn add_batch_for_own_persists_multiple_jobs_atomically() {
        let f = crate::test_support::Fixture::new();
        let path = f.0.join("auto.json");
        let q = Scheduler::open(path.clone()).unwrap();
        let items = vec![
            ("user".into(), "a".into(), json!({"id": "m1"}), 10.0, "auto".into(), true),
            ("group".into(), "g1".into(), json!({"id": "m2"}), 20.0, "phia_toi".into(), false),
        ];
        let created = q.add_batch_for_own(items).unwrap();
        assert_eq!(created.len(), 2);
        assert_eq!(created[0]["id"], 1);
        assert_eq!(created[1]["id"], 2);
        drop(q);

        let reopened = Scheduler::open(path).unwrap();
        let snap = reopened.list();
        assert_eq!(snap["next"], 3);
        assert_eq!(snap["jobs"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn open_resilient_preserves_corrupt_file_and_refuses_writes() {
        let f = crate::test_support::Fixture::new();
        let path = f.0.join("auto.json");
        let corrupt = b"{not-valid-json";
        std::fs::write(&path, corrupt).unwrap();

        let q = Scheduler::open_resilient(path.clone());
        let snap = q.list();
        assert!(snap["error"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(snap["jobs"], json!([]));
        assert_eq!(snap["rules"], json!([]));

        assert!(q.add("user", "a", json!({"id": "m1"}), 10.0, "auto").is_err());
        assert!(q.rule_with_mode("user", "a", 60, "auto").is_err());
        assert!(q.cancel(1).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
    }

    #[test]
    fn deletion_candidates_after_paginates_past_100_seen_messages() {
        let f = crate::test_support::Fixture::new();
        let store = crate::store::Store::open(&f.0, "own").unwrap();
        for i in 0..125u32 {
            store
                .record(
                    "user",
                    "peer",
                    &json!({
                        "id": format!("m-{i:03}"),
                        "client_id": format!("c-{i:03}"),
                        "sender_id": "peer",
                        "text": format!("msg {i}"),
                        "time": 100.0 + (i / 5) as f64,
                    }),
                )
                .unwrap();
        }
        assert_eq!(store.deletion_candidates("user", "peer", 1000.0).unwrap().len(), 100);

        let path = f.0.join("auto.json");
        let q = Scheduler::open(path).unwrap();
        q.update(|s| {
            s["rule_failed"] = Value::Array((0..105u32).map(|i| json!(format!("user|peer|m-{i:03}"))).collect());
            Ok(())
        })
        .unwrap();
        let mut seen = build_seen(&q.list());
        let mut collected = Vec::new();
        let mut after_ts = 0.0_f64;
        let mut after_key = String::new();
        for _ in 0..50 {
            let page = store
                .deletion_candidates_after("user", "peer", 1000.0, after_ts, &after_key)
                .unwrap();
            let page_len = page.len();
            if let Some((last_ts, last_key, _)) = page.last() {
                after_ts = *last_ts;
                after_key = last_key.clone();
            }
            for (_, _, m) in page {
                if let Some(mid) = dedup_msg_id(&m)
                    && seen.insert(("user".to_owned(), "peer".to_owned(), mid.clone()))
                {
                    collected.push(mid);
                }
            }
            if page_len < 100 {
                break;
            }
        }
        assert_eq!(collected.len(), 20);
        assert_eq!(collected.first().map(String::as_str), Some("m-105"));
        assert_eq!(collected.last().map(String::as_str), Some("m-124"));
    }

    #[test]
    fn deletion_candidate_counts_filters_and_buckets() {
        let f = crate::test_support::Fixture::new();
        let store = crate::store::Store::open(&f.0, "own").unwrap();
        let before = 1_000_000.0_f64;
        let within_24h_since = before - 86_400.0_f64;

        // 1. Tin mình <24h qua sender_id == "own"
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-own-uid",
                    "sender_id": "own",
                    "text": "own by uid",
                    "time": within_24h_since + 100.0_f64,
                }),
            )
            .unwrap();
        // 2. Tin mình <24h qua is_self == true (sender_id khác hoặc rỗng)
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-own-self",
                    "sender_id": "alias-uid",
                    "is_self": true,
                    "text": "own by is_self",
                    "time": within_24h_since,
                }),
            )
            .unwrap();
        // 3. Tin mình >24h
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-own-old",
                    "sender_id": "own",
                    "text": "own over 24h",
                    "time": within_24h_since - 1.0_f64,
                }),
            )
            .unwrap();
        // 4. Tin người khác < before
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-other",
                    "sender_id": "peer",
                    "is_self": false,
                    "text": "from peer",
                    "time": before - 50.0_f64,
                }),
            )
            .unwrap();
        // 5. Tin mới hơn hoặc bằng before -> KHÔNG đếm
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-new-eq",
                    "sender_id": "own",
                    "text": "at before",
                    "time": before,
                }),
            )
            .unwrap();
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-new-gt",
                    "sender_id": "peer",
                    "text": "newer",
                    "time": before + 10.0_f64,
                }),
            )
            .unwrap();
        // 6. Tin system -> KHÔNG đếm
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-sys",
                    "sender_id": "own",
                    "kind": "system",
                    "text": "system notice",
                    "time": before - 200.0_f64,
                }),
            )
            .unwrap();
        // 7. Tin đã thu hồi recalled: true -> KHÔNG đếm
        store
            .record(
                "user",
                "peer",
                &json!({
                    "id": "m-recalled",
                    "sender_id": "own",
                    "recalled": true,
                    "text": "recalled",
                    "time": before - 300.0_f64,
                }),
            )
            .unwrap();
        // 8. Tin ở hội thoại khác -> KHÔNG đếm
        store
            .record(
                "user",
                "other-peer",
                &json!({
                    "id": "m-other-thread",
                    "sender_id": "own",
                    "text": "other user thread",
                    "time": before - 400.0_f64,
                }),
            )
            .unwrap();
        store
            .record(
                "group",
                "peer",
                &json!({
                    "id": "m-group-thread",
                    "sender_id": "own",
                    "text": "group same id",
                    "time": before - 400.0_f64,
                }),
            )
            .unwrap();

        let counts = store
            .deletion_candidate_counts("user", "peer", before, "own", within_24h_since)
            .unwrap();
        assert_eq!(
            counts,
            crate::store::DeletionCandidateCounts {
                total: 4u64,
                own_within_24h: 2u64,
                own_over_24h: 1u64,
                other: 1u64,
            }
        );

        let empty = store
            .deletion_candidate_counts("user", "no-messages", before, "own", within_24h_since)
            .unwrap();
        assert_eq!(empty, crate::store::DeletionCandidateCounts::default());
    }

    #[test]
    fn preview_for_rule_matches_preview_for_message_matrix() {
        let counts = crate::store::DeletionCandidateCounts {
            total: 1234u64,
            own_within_24h: 1000u64,
            own_over_24h: 200u64,
            other: 34u64,
        };

        let off = preview_for_rule("user", 0u64, "phia_toi", counts);
        assert_eq!(
            off,
            json!({
                "ok": true,
                "tong": 0u64,
                "chac_hai_phia": 0u64,
                "co_the_hai_phia": 0u64,
                "chi_phia_toi": 0u64,
                "thu_hoi_duoc": 0u64,
                "giu_nguyen": 0u64,
                "che_do": "phia_toi",
                "tom_tat": "Tắt quy tắc tự xoá: không xoá tin nhắn nào.",
            })
        );

        let empty = preview_for_rule(
            "user",
            86_400u64,
            "phia_toi",
            crate::store::DeletionCandidateCounts::default(),
        );
        assert_eq!(empty["tong"], 0u64);
        assert_eq!(empty["thu_hoi_duoc"], 0u64);
        assert!(empty["tom_tat"].as_str().unwrap().contains("1 ngày"));
        assert!(empty["tom_tat"].as_str().unwrap().contains("Hiện chưa có tin nào"));

        let ref_at: f64 = 200_000.0_f64;
        for kind in ["user", "group"] {
            for mode in ["phia_toi", "auto", "hai_phia", "thu_hoi"] {
                let mut exp_chac = 0u64;
                let mut exp_co_the = 0u64;
                let mut exp_phia_toi = 0u64;
                let mut exp_thu_hoi = 0u64;
                let mut exp_giu = 0u64;
                for (own, ts, n) in [
                    (true, Some(ref_at - 60.0_f64), counts.own_within_24h),
                    (true, Some(ref_at - 90_000.0_f64), counts.own_over_24h),
                    (false, Some(ref_at - 60.0_f64), counts.other),
                ] {
                    let p = preview_for_message(kind, own, ts, ref_at, mode);
                    match p["scope"].as_str() {
                        Some("hai_phia") => exp_chac += n,
                        Some("co_the_hai_phia") => exp_co_the += n,
                        Some("phia_toi") => exp_phia_toi += n,
                        Some("thu_hoi") => exp_thu_hoi += n,
                        Some("khong_the_hai_phia" | "khong_the_thu_hoi") => exp_giu += n,
                        other => panic!("unexpected scope: {other:?}"),
                    }
                }
                let got = preview_for_rule(kind, 3_600u64, mode, counts);
                assert_eq!(got["ok"], true);
                assert_eq!(got["tong"], 1234u64);
                assert_eq!(got["chac_hai_phia"], exp_chac);
                assert_eq!(got["co_the_hai_phia"], exp_co_the);
                assert_eq!(got["chi_phia_toi"], exp_phia_toi);
                assert_eq!(got["thu_hoi_duoc"], exp_thu_hoi);
                assert_eq!(got["giu_nguyen"], exp_giu);
                assert_eq!(got["che_do"], mode);
                let summary = got["tom_tat"].as_str().unwrap();
                assert!(summary.contains("1.234"), "{summary}");
                assert!(summary.contains("1 giờ"), "{summary}");
                if kind == "user" && mode == "hai_phia" {
                    assert_eq!(exp_giu, 1234_u64);
                    assert!(summary.contains("giữ nguyên"), "{summary}");
                }
                if kind == "group" && mode == "hai_phia" {
                    assert_eq!(exp_co_the, 1234_u64);
                }
                if mode == "thu_hoi" {
                    assert_eq!(exp_thu_hoi, 1200u64);
                    assert_eq!(exp_giu, 34u64);
                    assert!(summary.contains("thu hồi"), "{summary}");
                    assert!(summary.contains("giữ nguyên"), "{summary}");
                }
            }
        }

        let all_kept = preview_for_rule(
            "user",
            60u64,
            "hai_phia",
            crate::store::DeletionCandidateCounts {
                total: 5u64,
                own_within_24h: 0u64,
                own_over_24h: 0u64,
                other: 5u64,
            },
        );
        assert_eq!(all_kept["giu_nguyen"], 5u64);
        assert_eq!(all_kept["thu_hoi_duoc"], 0u64);
        assert_eq!(
            all_kept["tom_tat"],
            "Có 5 tin cũ hơn 1 phút: 5 tin giữ nguyên (không thể xoá hai phía). Quy tắc vẫn áp dụng cho tin mới về sau."
        );

        let all_kept_thu_hoi = preview_for_rule(
            "user",
            60u64,
            "thu_hoi",
            crate::store::DeletionCandidateCounts {
                total: 3u64,
                own_within_24h: 0u64,
                own_over_24h: 0u64,
                other: 3u64,
            },
        );
        assert_eq!(all_kept_thu_hoi["giu_nguyen"], 3u64);
        assert_eq!(all_kept_thu_hoi["thu_hoi_duoc"], 0u64);
        assert_eq!(
            all_kept_thu_hoi["tom_tat"],
            "Có 3 tin cũ hơn 1 phút: 3 tin giữ nguyên (chỉ thu hồi được tin của bạn). Quy tắc vẫn áp dụng cho tin mới về sau."
        );
    }

    #[test]
    fn list_for_thread_filters_pending_jobs_attaches_message_ids_and_keeps_full_list_unchanged() {
        let f = crate::test_support::Fixture::new();
        let q = Scheduler::open(f.0.join("auto.json")).unwrap();

        let p1 = q
            .add(
                "user",
                "t1",
                json!({
                    "id": "m-1",
                    "global_msg_id": "0",
                    "client_id": "c-1",
                    "raw": {
                        "msgId": "r-1",
                        "msgID": "  ",
                        "cliMsgId": "rc-1",
                        "cliMsgID": "c-1"
                    }
                }),
                100.0_f64,
                "auto",
            )
            .unwrap();
        let c1 = q
            .add(
                "user",
                "t1",
                json!({"id": "m-cancel", "client_id": "c-cancel"}),
                100.0_f64,
                "auto",
            )
            .unwrap();
        q.cancel(c1["id"].as_u64().unwrap()).unwrap();

        let d1 = q
            .add(
                "user",
                "t1",
                json!({"id": "m-done", "client_id": "c-done"}),
                100.0_f64,
                "auto",
            )
            .unwrap();
        let f1 = q
            .add(
                "user",
                "t1",
                json!({"id": "m-fail", "client_id": "c-fail"}),
                100.0_f64,
                "auto",
            )
            .unwrap();
        let done_id = d1["id"].clone();
        let fail_id = f1["id"].clone();
        q.update(|s| {
            for j in s["jobs"].as_array_mut().unwrap() {
                if j["id"] == done_id {
                    j["status"] = json!("done");
                } else if j["id"] == fail_id {
                    j["status"] = json!("failed");
                }
            }
            Ok(())
        })
        .unwrap();

        q.add(
            "user",
            "t2",
            json!({"id": "m-t2", "client_id": "c-t2"}),
            100.0_f64,
            "auto",
        )
        .unwrap();
        q.add(
            "group",
            "t1",
            json!({"id": "m-grp", "client_id": "c-grp"}),
            100.0_f64,
            "auto",
        )
        .unwrap();

        q.rule_with_mode("user", "t1", 60u64, "phia_toi").unwrap();
        q.rule_with_mode("group", "t1", 120u64, "auto").unwrap();

        let filtered = q.list_for_thread("user", "t1");
        assert_eq!(filtered["type"], "user");
        assert_eq!(filtered["thread_id"], "t1");
        let jobs = filtered["jobs"].as_array().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["id"], p1["id"]);
        assert_eq!(jobs[0]["status"], "pending");
        assert_eq!(
            jobs[0]["message_ids"],
            json!(["m-1", "c-1", "r-1", "rc-1"])
        );
        assert_eq!(
            filtered["rules"],
            json!([{"type": "user", "thread_id": "t1", "seconds": 60u64, "mode": "phia_toi"}])
        );

        let full = q.list();
        assert_eq!(full["jobs"].as_array().unwrap().len(), 6);
        assert_eq!(full["rules"].as_array().unwrap().len(), 2);
        assert!(full["jobs"][0].get("message_ids").is_none());
    }

    #[test]
    fn open_loads_legacy_undo_and_group_admin_results() {
        let f = crate::test_support::Fixture::new();
        let path = f.0.join("auto_delete.json");
        std::fs::write(
            &path,
            json!({
                "next": 3,
                "jobs": [
                    {
                        "id": 1,
                        "type": "user",
                        "thread_id": "u-1",
                        "message": {"id": "m-1"},
                        "at": 100.0,
                        "mode": "auto",
                        "status": "done",
                        "result": "undo"
                    },
                    {
                        "id": 2,
                        "type": "group",
                        "thread_id": "g-1",
                        "message": {"id": "m-2"},
                        "at": 100.0,
                        "mode": "hai_phia",
                        "status": "done",
                        "result": "group_admin"
                    }
                ],
                "rules": [],
                "rule_failed": []
            })
            .to_string(),
        )
        .unwrap();
        let q = Scheduler::open(path).unwrap();
        let snap = q.list();
        assert_eq!(snap["jobs"][0]["result"], "undo");
        assert_eq!(snap["jobs"][1]["result"], "group_admin");
    }

    const TEST_KEY: &str = "MDEyMzQ1Njc4OWFiY2RlZg==";

    #[derive(Clone)]
    struct FakeZaloState {
        calls: Arc<Mutex<Vec<(String, Value)>>>,
        replies: Arc<Mutex<std::collections::VecDeque<(axum::http::StatusCode, Value)>>>,
    }

    fn inner_error_reply(code: i64) -> (axum::http::StatusCode, Value) {
        let enc = crate::zalo::crypto::session_encrypt(
            TEST_KEY,
            &json!({"error_code": code, "data": Value::Null}),
        )
        .unwrap();
        (axum::http::StatusCode::OK, json!({"error_code": 0, "data": enc}))
    }

    async fn fake_zalo_handler(
        axum::extract::State(state): axum::extract::State<FakeZaloState>,
        req: axum::extract::Request,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        let path = req.uri().path().to_owned();
        let query = reqwest::Url::parse(&format!("http://fake.invalid{}", req.uri())).unwrap();
        let q: std::collections::HashMap<_, _> = query.query_pairs().into_owned().collect();
        let encoded = if req.method() == axum::http::Method::GET || q.contains_key("params") {
            q["params"].clone()
        } else {
            let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                .await
                .unwrap();
            let form = reqwest::Url::parse(&format!(
                "http://fake.invalid/?{}",
                String::from_utf8(bytes.to_vec()).unwrap()
            ))
            .unwrap();
            form.query_pairs()
                .find(|(k, _)| k == "params")
                .unwrap()
                .1
                .into_owned()
        };
        let body = crate::zalo::crypto::postlogin(&json!({"data": encoded}), TEST_KEY).unwrap();
        state.calls.lock().unwrap().push((path, body));
        let (status, payload) = state
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                let enc = crate::zalo::crypto::session_encrypt(
                    TEST_KEY,
                    &json!({"error_code": 0, "data": {"ok": true}}),
                )
                .unwrap();
                (
                    axum::http::StatusCode::OK,
                    json!({"error_code": 0, "data": enc}),
                )
            });
        (status, axum::Json(payload)).into_response()
    }

    struct Harness {
        _fixture: crate::test_support::Fixture,
        _fake: crate::test_support::FakeZalo,
        fake_state: FakeZaloState,
        chat: Chat,
        ingress: crate::ingress::Ingress,
        scheduler: Arc<Scheduler>,
    }

    impl Harness {
        async fn new() -> Self {
            let fixture = crate::test_support::Fixture::new();
            let fake_state = FakeZaloState {
                calls: Arc::new(Mutex::new(Vec::new())),
                replies: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            };
            let router = axum::Router::new()
                .fallback(fake_zalo_handler)
                .with_state(fake_state.clone());
            let fake = crate::test_support::FakeZalo::spawn(router).await;
            let endpoints = crate::zalo::http::ZaloEndpoints::loopback(fake.addr);
            let mut http =
                crate::zalo::http::ZaloHttp::new(endpoints.clone(), "fake-agent").unwrap();
            http.session_cookie("zpw_sek", "fake-cookie").unwrap();
            let session: crate::zalo::session::Session = serde_json::from_value(json!({
                "zpw_sek": "fake-cookie",
                "zpw_enk": TEST_KEY,
                "device_id": "fake-device",
                "uid": "fake-own",
                "client": "pc",
            }))
            .unwrap();
            let chat = Chat::new(
                Arc::new(http),
                endpoints,
                session,
                (24, 697),
                Arc::new(std::sync::atomic::AtomicBool::new(true)),
                Arc::new(crate::zalo::file_async::FileAsync::default()),
            );
            let store = Arc::new(crate::store::Store::open(&fixture.0, "fake-own").unwrap());
            let events = Arc::new(crate::events::EventHub::default());
            let hooks = crate::webhooks::Webhooks::open(&fixture.0, &json!({}));
            let ingress = crate::ingress::Ingress::new(store, events, hooks, "fake-own".into());
            let scheduler =
                Arc::new(Scheduler::open(fixture.0.join("auto_delete.json")).unwrap());
            Self {
                _fixture: fixture,
                _fake: fake,
                fake_state,
                chat,
                ingress,
                scheduler,
            }
        }
    }

    fn test_msg(id: &str, cid: &str, own: bool) -> Value {
        json!({
            "id": id,
            "client_id": cid,
            "sender_id": if own { "fake-own" } else { "peer-1" },
            "is_self": own,
            "text": "noi dung thu",
            "time": 100.0_f64,
        })
    }

    fn count_undo_calls(calls: &[(String, Value)]) -> usize {
        calls
            .iter()
            .filter(|(p, _)| p.ends_with("/undomsg") || p.ends_with("/undo"))
            .count()
    }

    #[test]
    fn error_formatting_helpers() {
        assert_eq!(
            pc_server_error_code(&Error::Crypto(CryptoError::Inner(Some(-219)))),
            Some(-219)
        );
        assert_eq!(
            pc_server_error_code(&Error::Crypto(CryptoError::Outer(Some(114)))),
            Some(114)
        );
        assert_eq!(pc_server_error_code(&Error::LoggedOut), None);
        assert_eq!(
            mobile_server_error_code(&crate::mobile::login::MobileError::Server {
                code: -105,
                message: "nope".into(),
            }),
            Some(-105)
        );
        assert_eq!(
            mobile_server_error_code(&crate::mobile::login::MobileError::Timeout("t".into())),
            None
        );

        let r105 = format_recall_error(Some(-105), "inner error_code=-105");
        assert!(r105.contains("phía người nhận không hỗ trợ thu hồi (mã -105)"), "{r105}");
        let rexp = format_recall_error(Some(120), "undo_time exceeded");
        assert!(rexp.contains("đã quá hạn thu hồi của máy chủ (mã 120)"), "{rexp}");
        let rexp_none = format_recall_error(None, "Quá hạn thu hồi");
        assert_eq!(rexp_none, "Không thu hồi được tin nhắn: Quá hạn thu hồi");
        let r_timeout_none = format_recall_error(None, "operation timed out");
        assert_eq!(
            r_timeout_none,
            "Không thu hồi được tin nhắn: operation timed out"
        );
        assert!(!r_timeout_none.contains("quá hạn"), "{r_timeout_none}");
        let r_time_word = format_recall_error(Some(120), "Recall timeout exceeded");
        assert_eq!(
            r_time_word,
            "Không thu hồi được tin nhắn: máy chủ từ chối (mã 120): Recall timeout exceeded"
        );
        let r219_exp = format_recall_error(Some(-219), "expire");
        assert_eq!(
            r219_exp,
            "Không thu hồi được tin nhắn: dữ liệu gửi lên không hợp lệ (mã -219): expire"
        );
        let r219 = format_recall_error(Some(-219), "inner error_code=-219");
        assert!(r219.contains("dữ liệu gửi lên không hợp lệ (mã -219)"), "{r219}");
        let r114 = format_recall_error(Some(114), "inner error_code=114");
        assert!(r114.contains("máy chủ từ chối (mã 114)"), "{r114}");
        assert_eq!(
            format_recall_error(None, "network"),
            "Không thu hồi được tin nhắn: network"
        );

        let a219 = format_admin_delete_error(Some(-219), "inner error_code=-219");
        assert!(
            a219.contains("dữ liệu tin nhắn không hợp lệ hoặc máy chủ từ chối (mã -219)"),
            "{a219}"
        );
        assert!(!a219.contains("quyền quản trị"), "{a219}");
        let a219_exp = format_admin_delete_error(Some(-219), "expire");
        assert!(
            a219_exp.contains("dữ liệu tin nhắn không hợp lệ hoặc máy chủ từ chối (mã -219)"),
            "{a219_exp}"
        );
        let a114 = format_admin_delete_error(Some(114), "inner error_code=114");
        assert!(a114.contains("không đủ quyền quản trị (mã 114)"), "{a114}");
        let a_perm = format_admin_delete_error(Some(1), "permission denied");
        assert!(a_perm.contains("không đủ quyền quản trị (mã 1)"), "{a_perm}");
        let a_exp = format_admin_delete_error(Some(2), "delete time_limit");
        assert!(
            a_exp.contains("đã quá hạn xoá cho mọi người của máy chủ (mã 2)"),
            "{a_exp}"
        );
        let a_timeout_none = format_admin_delete_error(None, "operation timed out");
        assert_eq!(
            a_timeout_none,
            "Không xoá được cho mọi người trong nhóm: operation timed out"
        );
        assert!(!a_timeout_none.contains("quá hạn"), "{a_timeout_none}");
        let a_other = format_admin_delete_error(Some(99), "unknown");
        assert!(a_other.contains("máy chủ từ chối (mã 99)"), "{a_other}");
        assert!(!a_other.contains("quyền quản trị"), "{a_other}");
        assert_eq!(
            format_admin_delete_error(None, "other"),
            "Không xoá được cho mọi người trong nhóm: other"
        );

        assert_eq!(
            format_only_me_error(Some(500), "fail"),
            "Không xoá được phía tôi (mã 500): fail"
        );
        assert_eq!(
            format_only_me_error(None, "fail"),
            "Không xoá được phía tôi: fail"
        );

        assert_eq!(
            wire_mt_from_raw(&json!({"msgType": "chat.photo"}), None),
            Some(32)
        );
        assert_eq!(wire_mt_from_raw(&json!({"msgType": 36}), None), Some(36));
        assert_eq!(
            wire_mt_from_raw(&json!({"msgType": 0}), Some("sticker")),
            Some(36)
        );
        assert_eq!(wire_mt_from_raw(&json!({}), None), None);
    }

    #[tokio::test]
    async fn execute_matrix_success_cases() {
        let h = Harness::new().await;
        let cases: [(&str, bool, &str, Vec<(axum::http::StatusCode, Value)>, &[(&str, Option<i64>)], &str, bool, &str); 14] = [
            ("group", true, "auto", vec![], &[("/api/group/deletemsg", Some(0))], "xoa_moi_nguoi", true, "delete"),
            ("group", false, "auto", vec![], &[("/api/group/deletemsg", Some(0))], "xoa_moi_nguoi", true, "delete"),
            ("group", true, "auto", vec![inner_error_reply(-219)], &[("/api/group/deletemsg", Some(0)), ("/api/group/deletemsg", Some(1))], "phia_toi", true, "delete"),
            ("group", false, "auto", vec![inner_error_reply(114)], &[("/api/group/deletemsg", Some(0)), ("/api/group/deletemsg", Some(1))], "phia_toi", true, "delete"),
            ("user", true, "auto", vec![], &[("/api/message/delete", Some(1))], "phia_toi", true, "delete"),
            ("user", false, "auto", vec![], &[("/api/message/delete", Some(1))], "phia_toi", true, "delete"),
            ("group", true, "hai_phia", vec![], &[("/api/group/deletemsg", Some(0))], "xoa_moi_nguoi", true, "delete"),
            ("group", false, "hai_phia", vec![], &[("/api/group/deletemsg", Some(0))], "xoa_moi_nguoi", true, "delete"),
            ("group", true, "phia_toi", vec![], &[("/api/group/deletemsg", Some(1))], "phia_toi", true, "delete"),
            ("group", false, "phia_toi", vec![], &[("/api/group/deletemsg", Some(1))], "phia_toi", true, "delete"),
            ("user", true, "phia_toi", vec![], &[("/api/message/delete", Some(1))], "phia_toi", true, "delete"),
            ("user", false, "phia_toi", vec![], &[("/api/message/delete", Some(1))], "phia_toi", true, "delete"),
            ("group", true, "thu_hoi", vec![], &[("/api/group/undomsg", None)], "thu_hoi", false, "recall"),
            ("user", true, "thu_hoi", vec![], &[("/api/message/undo", None)], "thu_hoi", false, "recall"),
        ];

        for (idx, (kind, own, mode, replies, expected_calls, expected_result, expect_deleted, expected_sse)) in
            cases.into_iter().enumerate()
        {
            let thread = format!("t-{idx}");
            let mid = format!("m-{idx}");
            let cid = format!("{}", 1000 + idx);
            let msg = test_msg(&mid, &cid, own);
            h.ingress.store.record(kind, &thread, &msg).unwrap();
            {
                let mut q = h.fake_state.replies.lock().unwrap();
                q.clear();
                q.extend(replies);
            }
            h.fake_state.calls.lock().unwrap().clear();
            let sub = h.ingress.events.subscribe(Some("fake-own".into())).unwrap();

            let job = h
                .scheduler
                .add_for_own(kind, &thread, msg, 0.0_f64, mode, own)
                .unwrap();
            h.scheduler.tick(&h.chat, &h.ingress).await.unwrap();

            let calls = h.fake_state.calls.lock().unwrap().clone();
            assert_eq!(calls.len(), expected_calls.len(), "case {idx} ({kind}/{own}/{mode})");
            for ((actual_path, actual_body), (exp_path, exp_only_me)) in
                calls.iter().zip(expected_calls.iter())
            {
                assert_eq!(actual_path, exp_path, "case {idx}");
                if let Some(only_me) = exp_only_me {
                    assert_eq!(actual_body["onlyMe"], *only_me, "case {idx}");
                }
            }
            if mode != "thu_hoi" {
                assert_eq!(count_undo_calls(&calls), 0, "case {idx} must never call undo");
            }

            let snap = h.scheduler.list();
            let saved = snap["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|j| j["id"] == job["id"])
                .unwrap();
            assert_eq!(saved["status"], "done", "case {idx}");
            assert_eq!(saved["result"], expected_result, "case {idx}");

            let hist = h.ingress.store.history(kind, &thread, 10, 0, None).unwrap().0;
            if expect_deleted {
                assert!(hist.is_empty(), "case {idx} should delete from store");
            } else {
                assert_eq!(hist.len(), 1, "case {idx} should keep recalled msg");
                assert_eq!(hist[0]["recalled"], true, "case {idx}");
            }

            let ev = tokio::time::timeout(std::time::Duration::from_secs(1), sub.next())
                .await
                .unwrap();
            assert_eq!(ev["type"], expected_sse, "case {idx}");
            assert_eq!(ev["thread_type"], kind, "case {idx}");
            assert_eq!(ev["thread_id"], thread, "case {idx}");
            assert_eq!(ev["msg_ids"], json!([mid]), "case {idx}");
            assert!(ev["at"].as_f64().is_some(), "case {idx}");
        }
    }

    #[tokio::test]
    async fn execute_matrix_refusals_zero_call_guards_and_retry_errors() {
        let h = Harness::new().await;
        let permanent_cases: [(&str, bool, &str, Vec<(axum::http::StatusCode, Value)>, &[(&str, i64)], &str, bool); 11] = [
            ("user", true, "hai_phia", vec![], &[], "Chat riêng không xoá cho người kia được; dùng thu_hoi nếu muốn thu hồi", true),
            ("user", false, "hai_phia", vec![], &[], "Chat riêng không xoá cho người kia được; dùng thu_hoi nếu muốn thu hồi", true),
            ("group", true, "hai_phia", vec![inner_error_reply(114)], &[("/api/group/deletemsg", 0)], "Không xoá được cho mọi người trong nhóm: không đủ quyền quản trị (mã 114): ", false),
            ("group", false, "hai_phia", vec![inner_error_reply(114)], &[("/api/group/deletemsg", 0)], "Không xoá được cho mọi người trong nhóm: không đủ quyền quản trị (mã 114): ", false),
            ("group", true, "hai_phia", vec![inner_error_reply(-219)], &[("/api/group/deletemsg", 0)], "Không xoá được cho mọi người trong nhóm: dữ liệu tin nhắn không hợp lệ hoặc máy chủ từ chối (mã -219): ", false),
            ("group", false, "hai_phia", vec![inner_error_reply(-219)], &[("/api/group/deletemsg", 0)], "Không xoá được cho mọi người trong nhóm: dữ liệu tin nhắn không hợp lệ hoặc máy chủ từ chối (mã -219): ", false),
            ("group", false, "thu_hoi", vec![], &[], "Chỉ thu hồi được tin của bạn", true),
            ("user", false, "thu_hoi", vec![], &[], "Chỉ thu hồi được tin của bạn", true),
            ("group", true, "thu_hoi", vec![inner_error_reply(114)], &[("/api/group/undomsg", -1)], "Không thu hồi được tin nhắn: máy chủ từ chối (mã 114): ", false),
            ("user", true, "thu_hoi", vec![inner_error_reply(-105)], &[("/api/message/undo", -1)], "Không thu hồi được tin nhắn: phía người nhận không hỗ trợ thu hồi (mã -105): ", false),
            ("user", true, "thu_hoi", vec![inner_error_reply(-219)], &[("/api/message/undo", -1)], "Không thu hồi được tin nhắn: dữ liệu gửi lên không hợp lệ (mã -219): ", false),
        ];

        for (idx, (kind, own, mode, replies, expected_calls, expected_err, exact_err)) in
            permanent_cases.into_iter().enumerate()
        {
            let thread = format!("fail-{idx}");
            let mid = format!("fm-{idx}");
            let cid = format!("{}", 2000 + idx);
            let msg = test_msg(&mid, &cid, own);
            h.ingress.store.record(kind, &thread, &msg).unwrap();
            {
                let mut q = h.fake_state.replies.lock().unwrap();
                q.clear();
                q.extend(replies);
            }
            h.fake_state.calls.lock().unwrap().clear();
            let sub = h.ingress.events.subscribe(Some("fake-own".into())).unwrap();

            let job = h
                .scheduler
                .add_for_own(kind, &thread, msg, 0.0_f64, mode, own)
                .unwrap();
            h.scheduler.tick(&h.chat, &h.ingress).await.unwrap();

            let calls = h.fake_state.calls.lock().unwrap().clone();
            assert_eq!(calls.len(), expected_calls.len(), "perm case {idx}");
            for ((actual_path, actual_body), (exp_path, exp_only_me)) in
                calls.iter().zip(expected_calls.iter())
            {
                assert_eq!(actual_path, exp_path, "perm case {idx}");
                if *exp_only_me >= 0 {
                    assert_eq!(actual_body["onlyMe"], *exp_only_me, "perm case {idx}");
                }
            }
            if mode != "thu_hoi" {
                assert_eq!(count_undo_calls(&calls), 0, "perm case {idx}");
            }

            let snap = h.scheduler.list();
            let saved = snap["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|j| j["id"] == job["id"])
                .unwrap();
            assert_eq!(saved["status"], "failed", "perm case {idx}");
            let res_str = saved["result"].as_str().unwrap();
            if exact_err {
                assert_eq!(res_str, expected_err, "perm case {idx}");
            } else {
                assert!(res_str.starts_with(expected_err), "perm case {idx}: {res_str}");
            }
            if expected_err.contains("-219") {
                assert!(!res_str.contains("quản trị"), "perm case {idx}: {res_str}");
            }

            let hist = h.ingress.store.history(kind, &thread, 10, 0, None).unwrap().0;
            assert_eq!(hist.len(), 1, "perm case {idx} must leave store untouched");
            assert_ne!(hist[0]["recalled"], true, "perm case {idx}");
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(10), sub.next())
                    .await
                    .is_err(),
                "perm case {idx} must not publish SSE"
            );
        }

        // Auth error (600) -> ExecError::NotReady, job stays "pending".
        let h_auth = Harness::new().await;
        let auth_msg = test_msg("m-auth", "3001", true);
        h_auth.ingress.store.record("user", "t-auth", &auth_msg).unwrap();
        h_auth.fake_state.replies.lock().unwrap().push_back(inner_error_reply(600));
        h_auth.fake_state.replies.lock().unwrap().push_back(inner_error_reply(600));
        let sub_auth = h_auth.ingress.events.subscribe(Some("fake-own".into())).unwrap();
        let auth_job = h_auth
            .scheduler
            .add_for_own("user", "t-auth", auth_msg, 0.0_f64, "phia_toi", true)
            .unwrap();
        assert!(matches!(
            execute(&h_auth.chat, &h_auth.ingress, &auth_job).await,
            Err(ExecError::NotReady)
        ));
        h_auth.scheduler.tick(&h_auth.chat, &h_auth.ingress).await.unwrap();
        let snap_auth = h_auth.scheduler.list();
        assert_eq!(snap_auth["jobs"][0]["status"], "pending");
        assert!(snap_auth["jobs"][0].get("attempts").is_none());
        assert_eq!(h_auth.ingress.store.history("user", "t-auth", 10, 0, None).unwrap().0.len(), 1);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), sub_auth.next())
                .await
                .is_err()
        );

        // HTTP 500 -> ExecError::Transient, job stays "pending" with attempts == 1 & retry_after set.
        let h_500 = Harness::new().await;
        let msg_500 = test_msg("m-500", "3002", true);
        h_500.ingress.store.record("group", "t-500", &msg_500).unwrap();
        h_500.fake_state.replies.lock().unwrap().push_back((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({}),
        ));
        h_500.fake_state.replies.lock().unwrap().push_back((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            json!({}),
        ));
        let sub_500 = h_500.ingress.events.subscribe(Some("fake-own".into())).unwrap();
        let job_500 = h_500
            .scheduler
            .add_for_own("group", "t-500", msg_500, 0.0_f64, "hai_phia", true)
            .unwrap();
        assert!(matches!(
            execute(&h_500.chat, &h_500.ingress, &job_500).await,
            Err(ExecError::Transient(_))
        ));
        h_500.scheduler.tick(&h_500.chat, &h_500.ingress).await.unwrap();
        let snap_500 = h_500.scheduler.list();
        assert_eq!(snap_500["jobs"][0]["status"], "pending");
        assert_eq!(snap_500["jobs"][0]["attempts"], 1u64);
        assert!(snap_500["jobs"][0]["retry_after"].as_f64().is_some_and(|t| t > 0.0_f64));
        assert_eq!(h_500.ingress.store.history("group", "t-500", 10, 0, None).unwrap().0.len(), 1);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), sub_500.next())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn execute_keep_archive_matrix_and_isolation() {
        let h = Harness::new().await;
        let keep_cases: [(&str, bool, &str, Vec<(axum::http::StatusCode, Value)>, &str); 5] = [
            ("user", true, "phia_toi", vec![], "phia_toi"),
            ("group", false, "hai_phia", vec![], "xoa_moi_nguoi"),
            ("group", true, "thu_hoi", vec![], "thu_hoi"),
            ("user", true, "thu_hoi", vec![], "thu_hoi"),
            ("group", true, "auto", vec![inner_error_reply(114)], "phia_toi"),
        ];

        for (idx, (kind, own, mode, replies, expected_result)) in keep_cases.into_iter().enumerate() {
            let thread = format!("keep-t-{idx}");
            let mid = format!("km-{idx}");
            let cid = format!("{}", 4000 + idx);
            let msg = test_msg(&mid, &cid, own);
            h.ingress.store.record(kind, &thread, &msg).unwrap();
            h.ingress
                .store
                .set_ralo_auto_delete_keep(kind, &thread, true, 100.0_f64)
                .unwrap();

            {
                let mut q = h.fake_state.replies.lock().unwrap();
                q.clear();
                q.extend(replies);
            }
            h.fake_state.calls.lock().unwrap().clear();
            let sub = h.ingress.events.subscribe(Some("fake-own".into())).unwrap();

            let job = h
                .scheduler
                .add_for_own(kind, &thread, msg, 0.0_f64, mode, own)
                .unwrap();
            h.scheduler.tick(&h.chat, &h.ingress).await.unwrap();

            let snap = h.scheduler.list();
            let saved = snap["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|j| j["id"] == job["id"])
                .unwrap();
            assert_eq!(saved["status"], "done", "keep case {idx}");
            assert_eq!(saved["result"], expected_result, "keep case {idx}");

            // Default history hides the kept archive message.
            assert!(
                h.ingress.store.history(kind, &thread, 10, 0, None).unwrap().0.is_empty(),
                "keep case {idx} must hide from default history"
            );

            // Split visibility & include_expired=true both expose the preserved original message.
            let vis = crate::store::ExpiredVisibility {
                include_server_ttl: false,
                include_ralo_deleted: true,
            };
            let kept_hist = h
                .ingress
                .store
                .history_with_visibility(kind, &thread, 10, 0, None, vis)
                .unwrap()
                .0;
            assert_eq!(kept_hist.len(), 1, "keep case {idx}");
            assert_eq!(kept_hist[0]["id"], mid, "keep case {idx}");
            assert_eq!(kept_hist[0]["text"], "noi dung thu", "keep case {idx}");
            assert_ne!(kept_hist[0]["recalled"], true, "keep case {idx}");
            assert_eq!(kept_hist[0]["ralo_deleted"], true, "keep case {idx}");
            assert_eq!(kept_hist[0]["ralo_deleted_mode"], mode, "keep case {idx}");
            assert_eq!(kept_hist[0]["ralo_deleted_result"], expected_result, "keep case {idx}");
            assert!(
                kept_hist[0]["ralo_deleted_at"].as_f64().is_some_and(|t| t > 0.0_f64),
                "keep case {idx}"
            );

            let inc_hist = h
                .ingress
                .store
                .history_with_options(kind, &thread, 10, 0, None, true)
                .unwrap()
                .0;
            assert_eq!(inc_hist.len(), 1, "keep case {idx}");
            assert_eq!(inc_hist[0]["ralo_deleted"], true, "keep case {idx}");

            // SSE payload includes kept archive metadata and uses type="delete" even for thu_hoi.
            let ev = tokio::time::timeout(std::time::Duration::from_secs(1), sub.next())
                .await
                .unwrap();
            assert_eq!(ev["type"], "delete", "keep case {idx}");
            assert_eq!(ev["thread_type"], kind, "keep case {idx}");
            assert_eq!(ev["thread_id"], thread, "keep case {idx}");
            assert_eq!(ev["msg_ids"], json!([mid]), "keep case {idx}");
            assert_eq!(ev["kept"], true, "keep case {idx}");
            assert_eq!(ev["ralo_deleted"], true, "keep case {idx}");
            assert_eq!(ev["mode"], mode, "keep case {idx}");
            assert_eq!(ev["result"], expected_result, "keep case {idx}");
            assert!(ev["at"].as_f64().is_some_and(|t| t > 0.0_f64), "keep case {idx}");
        }

        // Per-thread isolation: sibling thread without keep=true still deletes physically.
        let sibling_msg = test_msg("sib-1", "4100", true);
        h.ingress.store.record("user", "sibling-off", &sibling_msg).unwrap();
        let sub_sib = h.ingress.events.subscribe(Some("fake-own".into())).unwrap();
        h.scheduler
            .add_for_own("user", "sibling-off", sibling_msg, 0.0_f64, "phia_toi", true)
            .unwrap();
        h.scheduler.tick(&h.chat, &h.ingress).await.unwrap();
        assert!(
            h.ingress
                .store
                .history_with_options("user", "sibling-off", 10, 0, None, true)
                .unwrap()
                .0
                .is_empty()
        );
        let ev_sib = tokio::time::timeout(std::time::Duration::from_secs(1), sub_sib.next())
            .await
            .unwrap();
        assert_eq!(ev_sib["type"], "delete");
        assert!(ev_sib.get("kept").is_none());
        assert!(ev_sib.get("ralo_deleted").is_none());

        // Per-account isolation: separate harness/account with keep=false on the same thread id deletes normally.
        let h_other = Harness::new().await;
        let other_msg = test_msg("other-1", "4200", true);
        h_other.ingress.store.record("user", "keep-t-0", &other_msg).unwrap();
        assert!(!h_other.ingress.store.ralo_auto_delete_keep("user", "keep-t-0").unwrap());
        let sub_other = h_other.ingress.events.subscribe(Some("fake-own".into())).unwrap();
        h_other
            .scheduler
            .add_for_own("user", "keep-t-0", other_msg, 0.0_f64, "thu_hoi", true)
            .unwrap();
        h_other.scheduler.tick(&h_other.chat, &h_other.ingress).await.unwrap();
        let other_hist = h_other
            .ingress
            .store
            .history_with_options("user", "keep-t-0", 10, 0, None, true)
            .unwrap()
            .0;
        assert_eq!(other_hist.len(), 1);
        assert_eq!(other_hist[0]["recalled"], true);
        assert!(other_hist[0].get("ralo_deleted").is_none());
        let ev_other = tokio::time::timeout(std::time::Duration::from_secs(1), sub_other.next())
            .await
            .unwrap();
        assert_eq!(ev_other["type"], "recall");
        assert!(ev_other.get("kept").is_none());
    }
}
