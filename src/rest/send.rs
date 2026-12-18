use std::sync::Arc;
use axum::{Json,extract::{State,Path,Request},http::StatusCode,response::{IntoResponse,Response}};
use serde_json::{Value,json};
use super::{App,authenticated,error,MAX_JSON};
use crate::{receive::Receive,zalo::{chat::{self,Sent},recall,rich_text}};

pub(super) fn receiving(app:&App,request:&Request)->Result<Arc<Receive>,Response> {
    if !authenticated(app,request.headers()){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app"));}
    super::account_mode::require(app.zalo.mode(), "send")?;
    if !app.zalo.has_session(){return Err(error(StatusCode::UNAUTHORIZED,"chua_dang_nhap"));}
    app.zalo.receive().ok_or_else(||error(StatusCode::SERVICE_UNAVAILABLE,"kho_nhan_tin_chua_san_sang"))
}
pub(super) async fn body(request:Request)->Result<Value,Response> {
    let raw=super::read_body(request.into_body(),MAX_JSON).await.map_err(|e|e.response("json_qua_lon"))?;
    let value:Value=serde_json::from_slice(&raw).map_err(|_|error(StatusCode::BAD_REQUEST,"json_khong_hop_le"))?;
    if !value.is_object(){return Err(bad("json_phai_la_object"));}Ok(value)
}
pub(super) fn bad(code:&str)->Response {error(StatusCode::BAD_REQUEST,code)}
pub(super) fn upstream(e:chat::Error)->Response {
    // Giới hạn tra cứu theo số điện thoại của Zalo (lỗi 312/313 — xem RALO-TRIEN-KHAI-1-12):
    // trả 429 để webui/client lùi lại thay vì nhận 502 chung chung. 60 giây theo quy ước
    // RateLimited(60) ở contacts.rs; expireTs trong thân lỗi đã bị crypto::postlogin bỏ
    // nên chưa truyền được (chưa kiểm hình dạng thật của thân lỗi 312/313 trên tài khoản thật).
    if let chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(code)) | crate::zalo::crypto::Error::Inner(Some(code))) = &e {
        if *code == 312 || *code == 313 {
            return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error":"tim_kiem_sdt_bi_gioi_han","retry_after_seconds":60}))).into_response();
        }
    }
    error(if matches!(e,chat::Error::LoggedOut){StatusCode::UNAUTHORIZED}else{StatusCode::BAD_GATEWAY},&e.to_string())
}
pub(super) fn upstream_for_ttl(e:chat::Error,explicit_ttl:bool)->Response {
    if !explicit_ttl || matches!(e,chat::Error::LoggedOut) { return upstream(e); }
    if let chat::Error::Crypto(crate::zalo::crypto::Error::Outer(Some(code)) | crate::zalo::crypto::Error::Inner(Some(code))) = &e {
        if *code == 312 || *code == 313 {
            return upstream(e);
        }
    }
    error(StatusCode::BAD_GATEWAY,&format!("Máy chủ từ chối thời lượng tự xoá hoặc yêu cầu gửi tin: {e}"))
}
pub(super) fn kind(body:&Value)->Result<&str,Response> {
    match body.get("type").and_then(Value::as_str).unwrap_or(if body.get("type").is_none(){"user"}else{""}) {
        "user"=>Ok("user"),"group"=>Ok("group"),_=>Err(bad("type phai la user|group")),
    }
}
pub(super) fn explicit_ttl(body:&Value)->Result<(u64,bool),Response> {
    if let Some(v)=body.get("tu_xoa_sau").filter(|v|!v.is_null() && v.as_str().is_none_or(|s|!s.trim().is_empty())) {
        let ms=crate::auto_delete::duration(v).and_then(|n|n.checked_mul(1000).ok_or("Thời lượng quá lớn")).map_err(bad)?;
        return Ok((ms, ms>0));
    }
    if let Some(v)=body.get("ttl").filter(|v|!v.is_null() && v.as_str().is_none_or(|s|!s.trim().is_empty())) {
        let ms=chat::integer(v).ok_or_else(||bad("ttl phai la so nguyen khong am"))?;
        return Ok((ms, ms>0));
    }
    Ok((0,false))
}
/// Như `explicit_ttl`, nhưng cờ trả về = người gọi CÓ nêu `ttl`/`tu_xoa_sau`, kể cả 0 («không tự xoá»).
/// Dùng để quyết định có kế thừa tự xoá của hội thoại không; `explicit_ttl` giữ nghĩa «ttl > 0» cho việc quy lỗi máy chủ.
pub(super) fn explicit_ttl_given(body:&Value)->Result<(u64,bool),Response> {
    let (ms,_)=explicit_ttl(body)?;
    let given=["tu_xoa_sau","ttl"].iter().any(|k|body.get(*k).is_some_and(|v|!v.is_null() && v.as_str().is_none_or(|s|!s.trim().is_empty())));
    Ok((ms,given))
}

/// Hạn tự xoá (TTL) mà máy chủ thực sự áp lên tin vừa gửi, dùng để ghi kho tin và trả phản hồi.
///
/// Bảng quy tắc đo thực tế:
/// - Phiên điện thoại + chat 1-1 (`via_phone && !is_group`): máy chủ giữ đúng hạn riêng nếu người
///   gọi có nêu (`requested.1 == true`, kể cả `0` để không tự xoá); không nêu thì kế thừa
///   `conversation_ttl`. `ignored_request_ms = None`.
/// - Phiên điện thoại + nhóm (`via_phone && is_group`): máy chủ luôn áp `conversation_ttl` của
///   nhóm (nhóm tắt => 0; nhóm bật 1 ngày => 86_400_000). Nếu `requested.0 > 0 && requested.0 != conversation_ttl`
///   thì `ignored_request_ms = Some(requested.0)`, ngược lại `None`.
/// - Phiên PC/Web (`!via_phone`), cả nhóm lẫn chat 1-1: máy chủ luôn áp `conversation_ttl` của
///   hội thoại tương ứng (không biết => 0); `ignored_request_ms` giống nhánh nhóm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EffectiveTtl {
    pub(crate) applied_ms: u64,
    pub(crate) ignored_request_ms: Option<u64>,
}

pub(crate) fn effective_server_ttl(
    via_phone: bool,
    is_group: bool,
    requested: (u64, bool),
    conversation_ttl: u64,
) -> EffectiveTtl {
    let (requested_ms, requested_given) = requested;
    if via_phone && !is_group {
        let applied_ms = if requested_given || requested_ms > 0_u64 {
            requested_ms
        } else {
            conversation_ttl
        };
        EffectiveTtl {
            applied_ms,
            ignored_request_ms: None,
        }
    } else {
        let ignored_request_ms = if requested_ms > 0_u64 && requested_ms != conversation_ttl {
            Some(requested_ms)
        } else {
            None
        };
        EffectiveTtl {
            applied_ms: conversation_ttl,
            ignored_request_ms,
        }
    }
}

pub(in crate::rest) fn append_warning(resp: &mut Value, extra: &str) {
    let trimmed = extra.trim();
    if trimmed.is_empty() {
        return;
    }
    let merged = match resp
        .get("warning")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(existing) => format!("{existing} {trimmed}"),
        None => trimmed.to_owned(),
    };
    resp["warning"] = json!(merged);
}

fn effective_ttl_warning_text(xin_ms: u64, ap_dung_ms: u64, is_group: bool) -> String {
    if is_group {
        if ap_dung_ms == 0_u64 {
            format!(
                "Máy chủ không áp hạn tự xoá riêng cho tin nhóm (đã xin {xin_ms} ms); tin giữ theo hạn nhóm hiện tại (không tự xoá)."
            )
        } else {
            format!(
                "Máy chủ không áp hạn tự xoá riêng cho tin nhóm (đã xin {xin_ms} ms); tin giữ theo hạn nhóm hiện tại ({ap_dung_ms} ms)."
            )
        }
    } else if ap_dung_ms == 0_u64 {
        format!(
            "Máy chủ không áp hạn tự xoá riêng khi gửi từ phiên máy tính (đã xin {xin_ms} ms); tin giữ theo hạn hội thoại hiện tại (không tự xoá)."
        )
    } else {
        format!(
            "Máy chủ không áp hạn tự xoá riêng khi gửi từ phiên máy tính (đã xin {xin_ms} ms); tin giữ theo hạn hội thoại hiện tại ({ap_dung_ms} ms)."
        )
    }
}

pub(in crate::rest) fn attach_effective_ttl_fields(
    resp: &mut Value,
    effective: EffectiveTtl,
    is_group: bool,
) {
    resp["ttl_ap_dung_ms"] = json!(effective.applied_ms);
    if let Some(xin_ms) = effective.ignored_request_ms {
        let ly_do = if is_group { "nhom" } else { "may_tinh" };
        resp["ttl_canh_bao"] = json!({
            "xin_ms": xin_ms,
            "ap_dung_ms": effective.applied_ms,
            "ly_do": ly_do,
        });
        append_warning(
            resp,
            &effective_ttl_warning_text(xin_ms, effective.applied_ms, is_group),
        );
    }
}

pub(in crate::rest) fn attach_mobile_svc_ttl_envelope_fields(
    data: &mut Value,
    effective: EffectiveTtl,
    is_group: bool,
) {
    data["__ttl_ap_dung_ms"] = json!(effective.applied_ms);
    if let Some(xin_ms) = effective.ignored_request_ms {
        let ly_do = if is_group { "nhom" } else { "may_tinh" };
        data["__ttl_canh_bao"] = json!({
            "xin_ms": xin_ms,
            "ap_dung_ms": effective.applied_ms,
            "ly_do": ly_do,
        });
        data["__ttl_warning"] = json!(effective_ttl_warning_text(
            xin_ms,
            effective.applied_ms,
            is_group,
        ));
    }
}

pub(in crate::rest) async fn resolve_pc_send_ttl(
    receive: &Arc<Receive>,
    is_group: bool,
    thread_id: &str,
    explicit: (u64, bool),
) -> (u64, EffectiveTtl) {
    let conv_ttl = receive.chat.conversation_ttl(thread_id).await;
    let wire_ttl = if explicit.1 || explicit.0 > 0_u64 {
        explicit.0
    } else {
        conv_ttl
    };
    let effective = effective_server_ttl(false, is_group, explicit, conv_ttl);
    (wire_ttl, effective)
}
pub(super) const RALO_SCHEDULE_FAILED_CODE: &str = "da_gui_nhung_chua_dat_duoc_lich";
pub(super) const STORAGE_FAILED_CODE: &str = "da_gui_nhung_khong_luu_duoc_tin";

pub(super) fn mark_ralo_auto_delete_failed(resp: &mut Value, detail: &str) {
    resp["ok"] = json!(false);
    resp["sent"] = json!(true);
    resp["status"] = json!(RALO_SCHEDULE_FAILED_CODE);
    resp["error"] = json!(RALO_SCHEDULE_FAILED_CODE);
    resp["ralo_auto_delete_status"] = json!("failed");
    resp["ralo_auto_delete_error"] = json!(detail);
    resp["warning"] = json!(format!("Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo: {detail}"));
}

pub(super) fn send_json_response(value: Value) -> Response {
    let err = value.get("error").and_then(Value::as_str);
    if err == Some(RALO_SCHEDULE_FAILED_CODE)
        || err == Some(STORAGE_FAILED_CODE)
        || value.get("storage_status").and_then(Value::as_str) == Some("failed")
    {
        (StatusCode::SERVICE_UNAVAILABLE, Json(value)).into_response()
    } else {
        Json(value).into_response()
    }
}

pub(super) fn finalize_send_storage_and_schedule(
    resp: &mut Value,
    storage_err: Option<&str>,
    ralo_seconds: u64,
    schedule_err: Option<&str>,
) {
    if let Some(sched_err) = schedule_err {
        mark_ralo_auto_delete_failed(resp, sched_err);
    }
    if let Some(st_err) = storage_err {
        resp["ok"] = json!(false);
        resp["sent"] = json!(true);
        resp["storage_status"] = json!("failed");
        resp["storage_error"] = json!(st_err);
        if let Some(sched_err) = schedule_err {
            resp["warning"] = json!(format!(
                "Đã gửi tin, nhưng chưa lưu được vào kho ({st_err}) và chưa đặt được lịch tự xoá Ralo: {sched_err}"
            ));
        } else {
            resp["status"] = json!(STORAGE_FAILED_CODE);
            resp["error"] = json!(STORAGE_FAILED_CODE);
            resp["warning"] = if ralo_seconds > 0 {
                json!(format!(
                    "Đã gửi tin và đã đặt lịch tự xoá Ralo, nhưng chưa lưu được vào kho: {st_err}"
                ))
            } else {
                json!(format!("Đã gửi tin, nhưng chưa lưu được vào kho: {st_err}"))
            };
        }
    }
}

enum SingleSendNotice {
    None,
    Inline(String),
    Followup {
        now_secs: i64,
        wire_ttl: u64,
        applied_ttl: u64,
    },
}

#[allow(clippy::too_many_arguments)]
async fn finalize_single_send(
    app: &App,
    receive: &Arc<Receive>,
    kind: &str,
    thread_id: &str,
    mut value: Value,
    store_err: Option<String>,
    ralo_at: Option<f64>,
    ralo_mode: &str,
    effective_ttl: EffectiveTtl,
    notice: SingleSendNotice,
) -> Response {
    let valid_at = ralo_at.filter(|at| at.is_finite() && *at > 0.0_f64);
    let has_ralo = valid_at.is_some();
    let schedule_err = if let Some(at) = valid_at {
        match attach_ralo_auto_delete_at(&app.zalo.deletion, kind, thread_id, &mut value, at, ralo_mode).await {
            Ok(()) => {
                value["ralo_auto_delete_status"] = json!("scheduled");
                None
            }
            Err(err) => Some(err),
        }
    } else {
        None
    };
    finalize_send_storage_and_schedule(
        &mut value,
        store_err.as_deref(),
        if has_ralo { 1_u64 } else { 0_u64 },
        schedule_err.as_deref(),
    );
    attach_effective_ttl_fields(&mut value, effective_ttl, kind == "group");
    match notice {
        SingleSendNotice::None => {}
        SingleSendNotice::Inline(line) => {
            value["ralo_bao_gio_xoa"] = json!({
                "text": line,
                "note_msg_id": Value::Null,
                "job": Value::Null,
            });
        }
        SingleSendNotice::Followup {
            now_secs,
            wire_ttl,
            applied_ttl,
        } => {
            if schedule_err.is_none()
                && let Some(at) = valid_at
            {
                let note_text = format_followup_delete_notice(&app.zalo.dir, now_secs, at as i64);
                value["ralo_bao_gio_xoa"] = send_pc_delete_time_note(
                    app,
                    receive,
                    kind,
                    thread_id,
                    wire_ttl,
                    applied_ttl,
                    at,
                    ralo_mode,
                    note_text,
                )
                .await;
            }
        }
    }
    send_json_response(value)
}

#[derive(Clone, Debug)]
struct RaloAutoDeleteSpec {
    seconds: u64,
    mode: String,
    notify_time: bool,
}

fn parse_ralo_bao_gio_xoa(body: &Value) -> bool {
    match body.get("ralo_bao_gio_xoa") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64() == Some(1_i64) || n.as_u64() == Some(1_u64),
        Some(Value::String(s)) => {
            let t = s.trim();
            t.eq_ignore_ascii_case("true") || t == "1"
        }
        _ => false,
    }
}

pub(super) fn parse_ralo_auto_delete(body: &Value) -> Result<(u64, String), Response> {
    let seconds = match body.get("ralo_tu_xoa_sau") {
        Some(v) if !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()) => {
            crate::auto_delete::duration(v).map_err(bad)?
        }
        _ => 0,
    };
    let mode = match body.get("ralo_che_do") {
        None | Some(Value::Null) => "auto".to_owned(),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                "auto".to_owned()
            } else if matches!(t, "auto" | "hai_phia" | "phia_toi" | "thu_hoi") {
                t.to_owned()
            } else {
                return Err(bad("ralo_che_do phải là auto, hai_phia, phia_toi hoặc thu_hoi"));
            }
        }
        Some(_) => return Err(bad("ralo_che_do phải là auto, hai_phia, phia_toi hoặc thu_hoi")),
    };
    Ok((seconds, mode))
}

fn parse_ralo_auto_delete_spec(body: &Value) -> Result<RaloAutoDeleteSpec, Response> {
    let (seconds, mode) = parse_ralo_auto_delete(body)?;
    let notify_time = seconds > 0_u64 && parse_ralo_bao_gio_xoa(body);
    Ok(RaloAutoDeleteSpec {
        seconds,
        mode,
        notify_time,
    })
}

#[cfg(all(unix, target_pointer_width = "64"))]
fn system_localtime(unix_secs: i64) -> Option<(i64, u32, u32, u32, u32, i64)> {
    #[repr(C)]
    #[allow(dead_code)]
    struct Tm {
        tm_sec: std::ffi::c_int,
        tm_min: std::ffi::c_int,
        tm_hour: std::ffi::c_int,
        tm_mday: std::ffi::c_int,
        tm_mon: std::ffi::c_int,
        tm_year: std::ffi::c_int,
        tm_wday: std::ffi::c_int,
        tm_yday: std::ffi::c_int,
        tm_isdst: std::ffi::c_int,
        tm_gmtoff: std::ffi::c_long,
        tm_zone: *const std::ffi::c_char,
    }
    unsafe extern "C" {
        fn localtime_r(timep: *const std::ffi::c_long, result: *mut Tm) -> *mut Tm;
    }
    let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
    let t = unix_secs as std::ffi::c_long;
    // SAFETY: `t` trỏ tới giá trị `time_t` hợp lệ và `tm` đủ bộ nhớ để `localtime_r` ghi kết quả.
    let ptr = unsafe { localtime_r(&t, tm.as_mut_ptr()) };
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `localtime_r` trả về con trỏ khác null nên toàn bộ trường của `Tm` đã được khởi tạo.
    let tm = unsafe { tm.assume_init() };
    Some((
        i64::from(tm.tm_year) + 1900_i64,
        u32::try_from(tm.tm_mon + 1_i32).ok()?,
        u32::try_from(tm.tm_mday).ok()?,
        u32::try_from(tm.tm_hour).ok()?,
        u32::try_from(tm.tm_min).ok()?,
        tm.tm_gmtoff as i64,
    ))
}

#[cfg(not(all(unix, target_pointer_width = "64")))]
fn system_localtime(_unix_secs: i64) -> Option<(i64, u32, u32, u32, u32, i64)> {
    None
}

fn parse_tz_env_offset_min(tz_raw: &str) -> Option<i32> {
    let trimmed = tz_raw.trim();
    let s = trimmed.strip_prefix(':').unwrap_or(trimmed);
    match s {
        "UTC" | "GMT" | "Etc/UTC" | "Etc/GMT" | "Z" | "UTC0" | "GMT0" => return Some(0_i32),
        "Asia/Ho_Chi_Minh"
        | "Asia/Saigon"
        | "Asia/Bangkok"
        | "Asia/Jakarta"
        | "Asia/Phnom_Penh"
        | "Asia/Vientiane" => return Some(420_i32),
        "Asia/Singapore"
        | "Asia/Shanghai"
        | "Asia/Hong_Kong"
        | "Asia/Taipei"
        | "Asia/Manila" => return Some(480_i32),
        "Asia/Tokyo" | "Asia/Seoul" => return Some(540_i32),
        _ => {}
    }
    let rest = if let Some(prefix) = s.as_bytes().get(..3)
        && (prefix.eq_ignore_ascii_case(b"UTC") || prefix.eq_ignore_ascii_case(b"GMT"))
    {
        &s[3..]
    } else {
        s
    };
    let (sign, digits) = if let Some(r) = rest.strip_prefix('+') {
        (1_i32, r)
    } else if let Some(r) = rest.strip_prefix('-') {
        (-1_i32, r)
    } else {
        return None;
    };
    let (hh_str, mm_str) = match digits.split_once(':') {
        Some((h, m)) => {
            if m.len() != 2_usize || !m.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (h, Some(m))
        }
        None => (digits, None),
    };
    if hh_str.is_empty() || hh_str.len() > 2_usize || !hh_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hh = hh_str.parse::<i32>().ok()?;
    let mm = match mm_str {
        Some(m) => m.parse::<i32>().ok()?,
        None => 0_i32,
    };
    if !(0_i32..=14_i32).contains(&hh) || !(0_i32..=59_i32).contains(&mm) {
        return None;
    }
    let total = sign * (hh * 60_i32 + mm);
    if !(-720_i32..=840_i32).contains(&total) {
        return None;
    }
    Some(total)
}

fn local_ymd_hm_for_account(account_dir: &std::path::Path, unix_secs: i64) -> (i64, u32, u32, u32, u32) {
    let tz_env = std::env::var("TZ")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some((y, m, d, hh, mm, gmtoff)) = system_localtime(unix_secs) {
        if gmtoff != 0_i64 {
            return (y, m, d, hh, mm);
        }
        if let Some(ref tz) = tz_env {
            if let Some(off) = parse_tz_env_offset_min(tz) {
                let (y2, m2, d2, hh2, mm2, _ss) = crate::backup::local_ymd_hms(unix_secs, off);
                return (y2, m2, d2, hh2, mm2);
            }
            return (y, m, d, hh, mm);
        }
        let off = crate::backup::load_config(account_dir).tz_offset_min;
        let (y2, m2, d2, hh2, mm2, _ss) = crate::backup::local_ymd_hms(unix_secs, off);
        return (y2, m2, d2, hh2, mm2);
    }
    let off = tz_env
        .as_deref()
        .and_then(parse_tz_env_offset_min)
        .unwrap_or_else(|| crate::backup::load_config(account_dir).tz_offset_min);
    let (y, m, d, hh, mm, _ss) = crate::backup::local_ymd_hms(unix_secs, off);
    (y, m, d, hh, mm)
}

fn format_delete_time_stamp_parts(
    now_ymd: (i64, u32, u32),
    at_ymd_hm: (i64, u32, u32, u32, u32),
) -> String {
    if (at_ymd_hm.0, at_ymd_hm.1, at_ymd_hm.2) == now_ymd {
        format!("{:02}:{:02}", at_ymd_hm.3, at_ymd_hm.4)
    } else {
        format!(
            "{:02}:{:02} {:02}/{:02}",
            at_ymd_hm.3, at_ymd_hm.4, at_ymd_hm.2, at_ymd_hm.1
        )
    }
}

#[cfg(test)]
fn format_delete_time_with_offset(now_secs: i64, at_secs: i64, tz_offset_min: i32) -> String {
    let (ny, nm, nd, _, _, _) = crate::backup::local_ymd_hms(now_secs, tz_offset_min);
    let (ay, am, ad, ahh, amm, _) = crate::backup::local_ymd_hms(at_secs, tz_offset_min);
    format_delete_time_stamp_parts((ny, nm, nd), (ay, am, ad, ahh, amm))
}

fn format_inline_delete_notice(account_dir: &std::path::Path, now_secs: i64, at_secs: i64) -> String {
    let (ny, nm, nd, _, _) = local_ymd_hm_for_account(account_dir, now_secs);
    let at_parts = local_ymd_hm_for_account(account_dir, at_secs);
    let stamp = format_delete_time_stamp_parts((ny, nm, nd), at_parts);
    format!("🕒 Tự xoá lúc {stamp}")
}

fn format_followup_delete_notice(
    account_dir: &std::path::Path,
    now_secs: i64,
    at_secs: i64,
) -> String {
    let (ny, nm, nd, _, _) = local_ymd_hm_for_account(account_dir, now_secs);
    let at_parts = local_ymd_hm_for_account(account_dir, at_secs);
    let stamp = format_delete_time_stamp_parts((ny, nm, nd), at_parts);
    format!("🕒 Tin trên tự xoá lúc {stamp}")
}

fn append_inline_notice_capped(caption: &mut String, line: &str, max_chars: usize) {
    let suffix_chars = 1_usize + line.chars().count();
    let keep = max_chars.saturating_sub(suffix_chars);
    if caption.chars().count() > keep {
        *caption = caption.chars().take(keep).collect();
    }
    caption.push('\n');
    caption.push_str(line);
}

fn is_album_non_last(photo: bool, bundle: &Value) -> bool {
    if !photo {
        return false;
    }
    let has_layout = bundle
        .get("groupLayoutId")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if !has_layout {
        return false;
    }
    let Some(idx) = bundle.get("idInGroup").and_then(Value::as_u64) else {
        return false;
    };
    let Some(total) = bundle.get("totalItemInGroup").and_then(Value::as_u64) else {
        return false;
    };
    total > 0_u64 && idx + 1_u64 < total
}

async fn attach_ralo_auto_delete_msg_at(
    deletion: &Arc<crate::auto_delete::Scheduler>,
    kind: &str,
    thread_id: &str,
    local_msg: Value,
    resp: &mut Value,
    at: f64,
    ralo_mode: &str,
) -> Result<(), String> {
    if !at.is_finite() || at <= 0.0_f64 {
        return Ok(());
    }
    if !local_msg.is_object() {
        let detail = "Thiếu bản ghi tin nhắn để đặt lịch tự xoá".to_owned();
        mark_ralo_auto_delete_failed(resp, &detail);
        return Err(detail);
    }
    let deletion = Arc::clone(deletion);
    let k = kind.to_owned();
    let t = thread_id.to_owned();
    let mode = ralo_mode.to_owned();
    match tokio::task::spawn_blocking(move || {
        deletion.add_for_own(&k, &t, local_msg, at, &mode, true)
    })
    .await
    {
        Ok(Ok(job)) => {
            resp["ralo_auto_delete"] = job;
            Ok(())
        }
        Ok(Err(e)) => {
            mark_ralo_auto_delete_failed(resp, &e);
            Err(e)
        }
        Err(e) => {
            let detail = format!("Không thể chạy tác vụ ghi lịch tự xoá: {e}");
            mark_ralo_auto_delete_failed(resp, &detail);
            Err(detail)
        }
    }
}

async fn attach_ralo_auto_delete_at(
    deletion: &Arc<crate::auto_delete::Scheduler>,
    kind: &str,
    thread_id: &str,
    resp: &mut Value,
    at: f64,
    ralo_mode: &str,
) -> Result<(), String> {
    if !at.is_finite() || at <= 0.0_f64 {
        return Ok(());
    }
    let local_msg = resp.get("message").cloned().unwrap_or(Value::Null);
    attach_ralo_auto_delete_msg_at(deletion, kind, thread_id, local_msg, resp, at, ralo_mode).await
}

pub(super) async fn attach_ralo_auto_delete_msg(
    deletion: &Arc<crate::auto_delete::Scheduler>,
    kind: &str,
    thread_id: &str,
    local_msg: Value,
    resp: &mut Value,
    ralo_seconds: u64,
    ralo_mode: &str,
) -> Result<(), String> {
    if ralo_seconds == 0 {
        return Ok(());
    }
    let at = crate::auth::now() + ralo_seconds as f64;
    attach_ralo_auto_delete_msg_at(deletion, kind, thread_id, local_msg, resp, at, ralo_mode).await
}

pub(super) async fn attach_ralo_auto_delete(
    deletion: &Arc<crate::auto_delete::Scheduler>,
    kind: &str,
    thread_id: &str,
    resp: &mut Value,
    ralo_seconds: u64,
    ralo_mode: &str,
) -> Result<(), String> {
    if ralo_seconds == 0 {
        return Ok(());
    }
    let local_msg = resp.get("message").cloned().unwrap_or(Value::Null);
    attach_ralo_auto_delete_msg(
        deletion,
        kind,
        thread_id,
        local_msg,
        resp,
        ralo_seconds,
        ralo_mode,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn send_pc_delete_time_note(
    app: &App,
    receive: &Arc<Receive>,
    kind: &str,
    thread_id: &str,
    wire_ttl: u64,
    applied_ttl: u64,
    ralo_at: f64,
    ralo_mode: &str,
    note_text: String,
) -> Value {
    let outcome = receive
        .chat
        .send_text(kind, thread_id, &note_text, wire_ttl, Vec::new(), None)
        .await;
    if let Some(err) = outcome.error {
        eprintln!("[ralo_bao_gio_xoa] loi gui tin bao (PC) thread={thread_id}: {err}");
        return json!({
            "text": note_text,
            "note_msg_id": Value::Null,
            "job": Value::Null,
            "error": err.to_string(),
        });
    }
    let Some(part) = outcome.sent.into_iter().next() else {
        eprintln!("[ralo_bao_gio_xoa] khong gui duoc tin bao (PC) thread={thread_id}");
        return json!({
            "text": note_text,
            "note_msg_id": Value::Null,
            "job": Value::Null,
            "error": "khong_gui_duoc_tin_bao",
        });
    };
    let (mut recorded, store_err) = record_full_outcome(
        receive,
        kind,
        thread_id,
        part.sent,
        "text",
        &part.text,
        "",
        0_u64,
        applied_ttl,
        None,
        &[],
    )
    .await;
    let note_msg_id = recorded["message"]["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            recorded["message"]["client_id"]
                .as_str()
                .filter(|s| !s.is_empty())
        })
        .map(|s| json!(s))
        .unwrap_or(Value::Null);
    let sched_res = attach_ralo_auto_delete_at(
        &app.zalo.deletion,
        kind,
        thread_id,
        &mut recorded,
        ralo_at,
        ralo_mode,
    )
    .await;
    let mut out = json!({
        "text": note_text,
        "note_msg_id": note_msg_id,
        "job": recorded.get("ralo_auto_delete").cloned().unwrap_or(Value::Null),
    });
    if let Some(ref err) = store_err {
        eprintln!("[ralo_bao_gio_xoa] loi luu tin bao (PC) thread={thread_id}: {err}");
    }
    if let Err(ref err) = sched_res {
        eprintln!("[ralo_bao_gio_xoa] loi dat lich tin bao (PC) thread={thread_id}: {err}");
        out["error"] = json!(RALO_SCHEDULE_FAILED_CODE);
    } else if store_err.is_some() {
        out["error"] = json!(STORAGE_FAILED_CODE);
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn send_mobile_delete_time_note(
    app: &App,
    ingress: &crate::ingress::Ingress,
    kind: &str,
    canonical: &str,
    to: i64,
    wire_ttl: u64,
    applied_ttl: u64,
    ralo_at: f64,
    ralo_mode: &str,
    note_text: String,
) -> Value {
    let result = if kind == "group" {
        app.zalo
            .mobile
            .send_text_group_ext(to, &note_text, &[], wire_ttl, None, None)
            .await
    } else {
        app.zalo
            .mobile
            .send_text_1to1_ext(to, &note_text, None, wire_ttl, None)
            .await
    };
    match result {
        Ok((cid, ack)) => {
            let mid = if ack.global_msg_id > 0_i64 && ack.global_msg_id != cid {
                ack.global_msg_id.to_string()
            } else {
                String::new()
            };
            let mut raw = json!({
                "msgId": &mid,
                "globalMsgId": &mid,
                "cliMsgId": cid.to_string(),
                "uidFrom": ingress.own_uid(),
                "idTo": canonical,
                "ts": cid,
                "msgType": "webchat",
                "content": &note_text,
            });
            if applied_ttl > 0_u64 {
                raw["ttl"] = json!(applied_ttl);
            }
            let fallback_id = if !mid.is_empty() {
                json!(mid)
            } else {
                json!(cid.to_string())
            };
            let recorded = mobile_record_with_recall(
                app,
                ingress,
                kind,
                canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                0_u64,
                Some(ralo_at),
                ralo_mode,
            )
            .await;
            let note_msg_id = recorded["message"]["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    recorded["message"]["client_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                })
                .map(|s| json!(s))
                .unwrap_or(fallback_id);
            let mut out = json!({
                "text": note_text,
                "note_msg_id": note_msg_id,
                "job": recorded.get("ralo_auto_delete").cloned().unwrap_or(Value::Null),
            });
            if let Some(err) = recorded
                .get("error")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                eprintln!("[ralo_bao_gio_xoa] loi ghi/dat lich tin bao (DT) thread={canonical}: {err}");
                out["error"] = json!(err);
            }
            out
        }
        Err(err) => {
            eprintln!("[ralo_bao_gio_xoa] loi gui tin bao (DT) thread={canonical}: {err}");
            json!({
                "text": note_text,
                "note_msg_id": Value::Null,
                "job": Value::Null,
                "error": err.to_string(),
            })
        }
    }
}
pub(super) fn text<'a>(body:&'a Value,key:&str)->Result<&'a str,Response> {
    body.get(key).filter(|v|!v.is_null()).map_or(Ok(""),|v|v.as_str().ok_or_else(||bad(&format!("{key} phai la chuoi"))))
}
#[allow(dead_code)]
pub(super) async fn record(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str)->Result<Value,Response> {
    record_with_ttl(receive,kind,id,sent,message_kind,text,filename,0).await
}
pub(super) async fn record_with_ttl(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str,ttl:u64)->Result<Value,Response> {
    let (value, store_err) = record_full_outcome(receive,kind,id,sent,message_kind,text,filename,0,ttl,None,&[]).await;
    if store_err.is_some() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, STORAGE_FAILED_CODE));
    }
    Ok(value)
}
/// Như Zalo gửi cho bên NHẬN (raw.content.params): ảnh gửi theo album phải giữ vị trí album trong bản ghi tự gửi, không thì
/// giao diện bên GỬI hiện từng ảnh rời (đo 27/11: 3 ảnh go2rtc HA gửi — bên nhận có group_layout_id, bên gửi raw chỉ 4 khoá).
fn album_params(bundle:&Value)->Option<Value>{
    bundle.get("groupLayoutId").filter(|v|v.as_str().is_some_and(|s|!s.is_empty())).map(|gid|json!({"params":{
        "group_layout_id":gid,"id_in_group":bundle["idInGroup"],"total_item_in_group":bundle["totalItemInGroup"],"is_group_layout":bundle["isGroupLayout"]}}))
}
/// `mentions`: đúng danh sách đã gửi lên Zalo (mentionInfo) — bản ghi tự gửi phải mang như tin nhận (ingress `mentions`), không thì giao diện
/// không tô màu/không bấm được @Tên trong tin của mình (chủ máy 29/11: «tôi đánh mới cũng bị»).
#[allow(clippy::too_many_arguments)]
async fn record_full_outcome(receive:&Arc<Receive>,kind:&str,id:&str,sent:Sent,message_kind:&str,text:&str,filename:&str,recall_after:u64,ttl:u64,content:Option<Value>,mentions:&[Value])->(Value,Option<String>) {
    let mid=crate::store::first(&sent.data,&["msgId","msgID","messageId","globalMsgId"]);
    let mut local=json!({"id":mid,"client_id":sent.client_id.to_string(),"sender_id":receive.chat.own(),"sender_name":"Tôi","text":text,
        "time":crate::auth::now() as u64,"kind":message_kind,"direction":"out","is_self":true,"file_name":filename,"file_url":sent.file_url.clone().map_or(Value::Null,|u|json!(u)),
        "raw":{"msgId":mid,"cliMsgId":sent.client_id.to_string(),"uidFrom":receive.chat.own(),"ts":sent.client_id}});
    if ttl>0 { local["ttl"]=json!(ttl); }
    if let Some(thumb)=&sent.thumb_url { local["thumb_url"]=json!(thumb); }
    if let Some(content)=content { local["raw"]["content"]=content; }
    if !mentions.is_empty() { local["mentions"]=json!(mentions); local["raw"]["mentions"]=json!(mentions); }
    let store=receive.ingress.store.clone();let k=kind.to_owned();let t=id.to_owned();let m=local.clone();
    let store_err = match tokio::task::spawn_blocking(move ||store.record(&k,&t,&m)).await {
        Ok(Ok(_)) => None,
        Ok(Err(e)) => Some(e.to_string()),
        Err(e) => Some(e.to_string()),
    };
    if store_err.is_none() {
        receive.ingress.events.publish_for(&receive.chat.own(),json!({"type":"message","thread_type":kind,"thread_id":id,"msg":local,"stranger":false,"received_at":crate::auth::now()}));
    }
    let recall_at=if recall_after>0 {
        receive.recall.add(kind,id,&mid,&sent.client_id.to_string(),recall_after)
    } else { None };
    let out = json!({"ok":true,"data":sent.data,"message":local,"recall_at":recall_at});
    (out, store_err)
}
fn render_rich_text(raw_msg_in:&str,body:&Value)->Result<(String,Option<Vec<Value>>,bool),Response> {
    let fmt_in=match text(body,"format"){Ok(v)=>v.trim().to_lowercase(),Err(e)=>return Err(e)};
    let mut fmt=if fmt_in.is_empty(){"plain".to_owned()}else{fmt_in};
    if !matches!(fmt.as_str(),"plain"|"markdown"){return Err(bad("format phải là plain hoặc markdown"));}
    let mut auto_emoji=rich_text::parse_auto_emoji_flag(body.get("auto_emoji"));
    let has_styles=body.get("styles").is_some_and(rich_text::has_non_empty_styles);
    let ai_markup_val=body.get("ai_markup");
    let ai_markup_present=ai_markup_val.is_some_and(|v|!v.is_null()&&*v!=false&&*v!=0&&v.as_str()!=Some(""));
    let mut raw_msg=raw_msg_in.to_owned();
    let mut ai_used=false;
    let style_parsed=if ai_markup_present&&!has_styles {
        match rich_text::use_ai_markup(&raw_msg,ai_markup_val.unwrap(),body.get("style"),auto_emoji,fmt=="markdown") {
            Ok(outcome)=>{
                ai_used=outcome.accepted;raw_msg=outcome.text;fmt=outcome.format.to_owned();auto_emoji=outcome.auto_emoji;outcome.style
            }
            Err(e)=>return Err(bad(&e)),
        }
    } else {
        match rich_text::normalize_style(body.get("style")) {Ok(s)=>s,Err(e)=>return Err(bad(&e))}
    };
    let emphasis=match rich_text::normalize_emphasis(body.get("auto_emphasis")){Ok(v)=>v,Err(e)=>return Err(bad(&e))};
    let emoji_present=body.get("emoji").is_some_and(|v|!v.is_null()&&*v!=false&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
    let zalo_emoji_present=body.get("zalo_emoji").is_some_and(|v|!v.is_null()&&*v!=false&&v.as_str().is_none_or(|s|!s.trim().is_empty()));
    let need_render=fmt!="plain"||emphasis.is_some()||has_styles||emoji_present||zalo_emoji_present||rich_text::style_is_active(&style_parsed)||auto_emoji;
    let (message,styles)=if need_render {
        match rich_text::render_with_mode(&raw_msg,&fmt,emphasis,body.get("styles"),body.get("emoji"),auto_emoji,body.get("zalo_emoji"),&style_parsed,ai_used) {
            Ok((rendered,list))=>(rendered,if list.is_empty(){None}else{Some(list)}),
            Err(e)=>return Err(bad(&e)),
        }
    } else {
        (raw_msg.trim().to_owned(),None)
    };
    if message.trim().is_empty(){return Err(bad("message rong"));}
    Ok((message,styles,ai_used))
}
pub(super) async fn send(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_send(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let raw_msg_in=match text(&body,"message"){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ralo = match parse_ralo_auto_delete_spec(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let (mut message, styles_vec, ai_used) = match render_rich_text(raw_msg_in, &body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let styles = styles_vec.map(Value::Array);
    let (explicit, ttl_explicit) = match explicit_ttl_given(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let had_explicit_ttl = explicit > 0;
    let is_group = kind == "group";
    let (wire_ttl, effective_ttl) =
        resolve_pc_send_ttl(&receive, is_group, &id, (explicit, ttl_explicit)).await;
    let mentions = if is_group {
        match chat::mentions(&message, &body["mentions"]) {
            Ok(v) => v,
            Err(e) => return bad(e),
        }
    } else {
        Vec::new()
    };
    let mut inline_notice: Option<String> = None;
    if ralo.notify_time
        && let Some(at) = ralo_at
    {
        let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
        message.push('\n');
        message.push_str(&line);
        inline_notice = Some(line);
    }
    if message.encode_utf16().count() > chat::SEND_TEXT_MAX_CHARS {
        return bad("tin_vuot_150000_ky_tu");
    }
    let outcome=receive.chat.send_text(kind,&id,&message,wire_ttl,mentions,styles).await;
    let total=outcome.total;
    let sent_count=outcome.sent.len();
    // Tin dài chia nhiều đoạn: lưu từng đoạn vào kho (mỗi đoạn một mã tin riêng);
    // đoạn đã tới Zalo được lưu ngay cả khi đoạn sau lỗi (RALO-TRIEN-KHAI-2-4).
    let mut saved:Vec<Value>=Vec::new();
    let mut last:Option<Value>=None;
    let mut storage_err:Option<String>=None;
    let mut schedule_err:Option<String>=None;
    for part in outcome.sent {
        let (mut value, st_err) = record_full_outcome(&receive,kind,&id,part.sent,"text",&part.text,"",recall_after,effective_ttl.applied_ms,None,&part.mentions).await;
        if storage_err.is_none() {
            storage_err = st_err;
        }
        if let Some(at) = ralo_at {
            match attach_ralo_auto_delete_at(&app.zalo.deletion, kind, &id, &mut value, at, &ralo.mode).await {
                Ok(()) => {
                    value["ralo_auto_delete_status"] = json!("scheduled");
                }
                Err(err) => {
                    if schedule_err.is_none() {
                        schedule_err = Some(err);
                    }
                }
            }
        }
        saved.push(value["message"].clone());
        last=Some(value);
    }
    match outcome.error {
        None=>match last {
            Some(mut value)=>{
                value["ai_style"]=json!(ai_used);
                if total>1{value["parts"]=json!(total);}
                if let Some(line) = inline_notice {
                    value["ralo_bao_gio_xoa"] = json!({
                        "text": line,
                        "note_msg_id": Value::Null,
                        "job": Value::Null,
                    });
                }
                finalize_send_storage_and_schedule(
                    &mut value,
                    storage_err.as_deref(),
                    ralo.seconds,
                    schedule_err.as_deref(),
                );
                attach_effective_ttl_fields(&mut value, effective_ttl, is_group);
                send_json_response(value)
            },
            None=>bad("message rong"),
        },
        Some(e)=>if saved.is_empty() {upstream_for_ttl(e,had_explicit_ttl)} else {
            // Đã gửi được một phần: trả lỗi kèm bản ghi các đoạn đã lưu + phần chưa gửi,
            // để phía gọi retry chỉ gửi phần còn lại, không gửi trùng đoạn đã tới Zalo.
            let status=if matches!(e,chat::Error::LoggedOut){StatusCode::UNAUTHORIZED}else{StatusCode::BAD_GATEWAY};
            let mut payload=json!({"error":e.to_string(),"partial":true,"sent":saved,"sent_parts":sent_count,"parts":total,"remaining":chat::unsent_text(&message,sent_count),"ai_style":ai_used});
            if let Some(err)=storage_err {
                payload["storage_status"]=json!("failed");
                payload["storage_error"]=json!(err);
            }
            if let Some(err)=schedule_err {
                payload["ralo_auto_delete_status"]=json!("failed");
                payload["ralo_auto_delete_error"]=json!(err);
            }
            (status,Json(payload)).into_response()
        },
    }
}
pub(super) async fn sendlink(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendlink(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let link=match text(&body,"link"){Ok(v)=>v.trim(),Err(e)=>return e};
    if link.is_empty(){return bad("link rong");}
    for key in ["message","title","desc","thumbnail","thumb"]{if let Err(e)=text(&body,key){return e;}}
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ralo = match parse_ralo_auto_delete_spec(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let (explicit,ttl_explicit)=match explicit_ttl_given(&body){Ok(v)=>v,Err(e)=>return e};
    let had_explicit_ttl=explicit>0;
    let is_group = kind == "group";
    let (wire_ttl, effective_ttl) =
        resolve_pc_send_ttl(&receive, is_group, &id, (explicit, ttl_explicit)).await;
    let raw_message = text(&body, "message").unwrap();
    let raw_desc = text(&body, "desc").unwrap();
    let has_message = !raw_message.trim().is_empty();
    let has_desc = !raw_desc.trim().is_empty();
    let mut link_body = body.clone();
    let mut notice = SingleSendNotice::None;
    if ralo.notify_time
        && let Some(at) = ralo_at
    {
        if has_message {
            let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
            link_body["message"] = json!(format!("{}\n{}", raw_message.trim(), line));
            notice = SingleSendNotice::Inline(line);
        } else if has_desc {
            let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
            link_body["desc"] = json!(format!("{}\n{}", raw_desc.trim(), line));
            notice = SingleSendNotice::Inline(line);
        } else {
            notice = SingleSendNotice::Followup {
                now_secs: ralo_now as i64,
                wire_ttl,
                applied_ttl: effective_ttl.applied_ms,
            };
        }
    }
    match receive.chat.send_link(kind, &id, &link_body, wire_ttl).await {
        Ok(sent) => {
            let effective_msg = link_body["message"].as_str().unwrap_or("");
            let (value, store_err) = record_full_outcome(
                &receive,
                kind,
                &id,
                sent,
                "text",
                if effective_msg.is_empty() { link } else { effective_msg },
                "",
                recall_after,
                effective_ttl.applied_ms,
                None,
                &[],
            )
            .await;
            finalize_single_send(
                &app,
                &receive,
                kind,
                &id,
                value,
                store_err,
                ralo_at,
                &ralo.mode,
                effective_ttl,
                notice,
            )
            .await
        }
        Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}
pub(super) async fn sendlocation(State(app): State<Arc<App>>, Path(id): Path<String>, request: Request) -> Response {
    if app.zalo.mode() == crate::accounts::SessionMode::Mobile {
        return mobile_sendlocation(&app, id, request).await;
    }
    if !authenticated(&app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    match super::account_mode::require(app.zalo.mode(), "send_location") {
        Ok(()) => error(StatusCode::NOT_IMPLEMENTED, "chua_ho_tro"),
        Err(e) => e,
    }
}
pub(super) async fn sendcontact(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendcontact(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let contact_id=match text(&body,"contact_id"){Ok(v)=>v.trim(),Err(e)=>return e};
    if contact_id.is_empty(){return bad("contact_id rong");}
    for key in ["name","avatar","qr_code_url","oa_short_link","g_contact_id"]{if let Err(e)=text(&body,key){return e;}}
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ralo = match parse_ralo_auto_delete_spec(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let (explicit,ttl_explicit)=match explicit_ttl_given(&body){Ok(v)=>v,Err(e)=>return e};
    let had_explicit_ttl=explicit>0;
    let is_group = kind == "group";
    let (wire_ttl, effective_ttl) =
        resolve_pc_send_ttl(&receive, is_group, &id, (explicit, ttl_explicit)).await;
    let name=text(&body,"name").unwrap().trim();
    let avatar=text(&body,"avatar").unwrap().trim();
    let qr=text(&body,"qr_code_url").unwrap().trim();
    let oa=text(&body,"oa_short_link").unwrap().trim();
    let g_contact=text(&body,"g_contact_id").unwrap().trim();
    match receive.chat.send_contact(kind,&id,contact_id,qr,oa,if g_contact.is_empty(){None}else{Some(g_contact)},wire_ttl).await {
        Ok(sent)=>{
            // Bản ghi tự gửi mang đúng dạng PC `_sendContact`: content {action: "recommened.user"
            // (đúng lỗi chính tả PC), description: JSON {qrCodeUrl}, params: userId, thumb, title}.
            let title=if name.is_empty(){contact_id}else{name};
            let content=json!({"action":"recommened.user","description":json!({"qrCodeUrl":qr}).to_string(),"params":contact_id,"thumb":avatar,"title":title});
            let (value, store_err) = record_full_outcome(&receive,kind,&id,sent,"contact",title,"",recall_after,effective_ttl.applied_ms,Some(content),&[]).await;
            let notice = if ralo.notify_time {
                SingleSendNotice::Followup {
                    now_secs: ralo_now as i64,
                    wire_ttl,
                    applied_ttl: effective_ttl.applied_ms,
                }
            } else {
                SingleSendNotice::None
            };
            finalize_single_send(
                &app,
                &receive,
                kind,
                &id,
                value,
                store_err,
                ralo_at,
                &ralo.mode,
                effective_ttl,
                notice,
            )
            .await
        },
        Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}
#[cfg(test)]
pub(super) fn album_params_for_test(bundle:&Value)->Option<Value>{album_params(bundle)}
fn photo_bundle(fields:&std::collections::HashMap<String,String>)->Result<Value,Response>{
    let keys=["groupLayoutId","totalItemInGroup","isGroupLayout","idInGroup"];
    if !keys.iter().any(|k|fields.contains_key(*k)){return Ok(json!({}));}
    if !keys.iter().all(|k|fields.contains_key(*k)){return Err(bad("photo_bundle thieu truong"));}
    let number=|key:&str|fields[key].parse::<u64>().map_err(|_|bad("photo_bundle phai la so"));
    let total=number("totalItemInGroup")?;let layout=number("isGroupLayout")?;let index=number("idInGroup")?;
    if fields["groupLayoutId"].is_empty()||total<2||layout!=1||index>=total{return Err(bad("photo_bundle khong hop le"));}
    Ok(json!({"groupLayoutId":fields["groupLayoutId"],"totalItemInGroup":total,"isGroupLayout":layout,"idInGroup":index}))
}
pub(super) async fn sendfile(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendfile(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(input.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ralo = match parse_ralo_auto_delete_spec(&input) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let Some(file)=attachment.files.get("file")else{return bad("thieu file (field 'file')")};
    if file.filename.trim().is_empty(){return bad("dinh kem: thieu ten file");}
    if file.data.is_empty(){return bad("file rong (0 byte)");}
    // Thống nhất với đường service upload_attachment: chặn đuôi thực thi và
    // MIME chứa ký tự điều khiển ở cả hai đường (B5; trước đây sendfile
    // không chặn gì ở bước này).
    if let Err(code)=super::upload_policy::validate_file_part(&file.filename,&file.mime){return bad(code);}
    let requested=text(&input,"kind").unwrap_or("");if !matches!(requested,""|"file"|"photo"|"video"){return bad("kind phai la file|photo|video");}
    let extension=super::upload_policy::extension_of(&file.filename);
    let photo=requested=="photo"&&(matches!(extension.as_str(),"jpg"|"jpeg"|"png"|"webp")||(extension.is_empty()&&matches!(file.mime.as_str(),"image/jpeg"|"image/png"|"image/webp")));
    let video=!photo&&matches!(extension.as_str(),"mp4"|"mov"|"m4v"|"webm"|"mkv"|"3gp");
    if photo {
        if file.data.len()>super::attachment::MAX_PHOTO{return bad("anh qua lon (>25MB)");}
        if !matches!(crate::zalo::image_size::format(&file.data),Some("jpg"|"png"|"webp")){return bad("file khong phai anh that (JPEG/PNG/WebP)");}
        // MIME khai báo của ảnh kiểm như đường service; ảnh thật đã qua
        // magic bytes ở trên.
        if let Err(code)=super::upload_policy::validate_image_mime(&file.mime){return bad(code);}
    }
    let mut params=match photo_bundle(&attachment.fields){Ok(v)=>v,Err(e)=>return e};
    let album=if photo{album_params(&params)}else{None};
    let number=|key:&str|attachment.fields.get(key).and_then(|v|v.parse::<u64>().ok()).unwrap_or(0);
    let (mut width,mut height)=(number("width"),number("height"));
    if photo&&(width==0||height==0){let size=crate::zalo::image_size::image_size(&file.data);width=size.0 as u64;height=size.1 as u64;}
    let thumb=attachment.files.get("thumb").filter(|p|crate::zalo::image_size::format(&p.data)==Some("jpg"));
    if thumb.is_some_and(|p|p.data.len()>super::attachment::MAX_PHOTO){return bad("anh qua lon (>25MB)");}
    let (explicit,ttl_explicit)=match explicit_ttl_given(&input){Ok(v)=>v,Err(e)=>return e};
    let had_explicit_ttl=explicit>0;
    let mut duration=number("duration");
    let mut probed_thumb=None;
    if video&&(width==0||height==0||duration==0||thumb.is_none()){
        // Người gọi (vd. automation HA) không biết kích thước/thời lượng video thật, chỉ gửi tệp —
        // tự đo bằng ffprobe/ffmpeg như đường chuyển tiếp tệp nhận được (file_inbox.rs) đã làm.
        // Thiếu duration khiến Zalo từ chối gửi (error_code=114 "Tham số không hợp lệ").
        let (probed,thumb_bytes)=receive.file_inbox.probe_video(file.data.clone()).await;
        let size=|key:&str|crate::zalo::chat::integer(&probed[key]).unwrap_or(0);
        if width==0{width=size("width");} if height==0{height=size("height");} if duration==0{duration=size("duration");}
        if thumb.is_none(){probed_thumb=thumb_bytes;}
    }
    let is_group = kind == "group";
    let (wire_ttl, effective_ttl) =
        resolve_pc_send_ttl(&receive, is_group, &id, (explicit, ttl_explicit)).await;
    let mut caption=text(&input,"desc").unwrap_or("").trim().chars().take(4000).collect::<String>();
    // zca-js/apis/sendMessage.js:282 gửi mentionInfo là chuỗi JSON cùng desc của ảnh nhóm.
    // Áp dụng cấu trúc này vào đường sendpt sẵn có của Ralo; cần chủ máy kiểm tra trên điện thoại.
    // pos/len tính theo UTF-16 của desc đã trim (cùng cách JS đếm).
    let mut sent_mentions:Vec<Value>=Vec::new();
    if photo&&is_group{
        if let Some(raw)=attachment.fields.get("mentions").filter(|v|!v.trim().is_empty()){
            let list=match serde_json::from_str::<Value>(raw){Ok(v)=>v,Err(_)=>return bad("mentions phai la JSON danh sach")};
            sent_mentions=match chat::mentions(&caption,&list){Ok(v)=>v,Err(e)=>return bad(e)};
        }
    }
    let album_non_last = is_album_non_last(photo, &params);
    let mut notice = SingleSendNotice::None;
    if ralo.notify_time
        && !album_non_last
        && let Some(at) = ralo_at
    {
        if (photo || video) && !caption.is_empty() {
            let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
            append_inline_notice_capped(&mut caption, &line, 4000_usize);
            notice = SingleSendNotice::Inline(line);
        } else {
            notice = SingleSendNotice::Followup {
                now_secs: ralo_now as i64,
                wire_ttl,
                applied_ttl: effective_ttl.applied_ms,
            };
        }
    }
    let result=if photo {
        params["width"]=json!(width);params["height"]=json!(height);params["desc"]=json!(caption);if wire_ttl>0{params["ttl"]=json!(wire_ttl);}
        if !sent_mentions.is_empty(){params["mentionInfo"]=json!(Value::Array(sent_mentions.clone()).to_string());}
        receive.chat.send_photo(kind,&id,&file.filename,&file.mime,&file.data,params).await
    }else if video {
        let thumb_bytes=thumb.map(|p|p.data.as_slice()).or(probed_thumb.as_deref());
        receive.chat.send_video_file(kind,&id,&file.filename,&file.data,wire_ttl,&caption,width,height,duration,thumb_bytes).await
    }else{receive.chat.send_file(kind,&id,&file.filename,&file.data,wire_ttl).await};
    match result {
        Ok(sent)=>{
            let mid=crate::store::first(&sent.data,&["msgId","msgID","messageId","globalMsgId"]);
            let canonical_id=if mid.is_empty(){sent.client_id.to_string()}else{mid.clone()};
            let url=sent.file_url.as_deref().unwrap_or("");
            let _ = receive.file_inbox.save(kind, &id, &canonical_id, url, &file.data);
            let (value, store_err) = record_full_outcome(&receive,kind,&id,sent,if photo{"photo"}else if video{"video"}else{"file"},if (photo||video)&&!caption.is_empty(){&caption}else{&file.filename},&file.filename,recall_after,effective_ttl.applied_ms,album,&sent_mentions).await;
            finalize_single_send(
                &app,
                &receive,
                kind,
                &id,
                value,
                store_err,
                ralo_at,
                &ralo.mode,
                effective_ttl,
                notice,
            )
            .await
        },
        Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}
pub(super) async fn sendvoice(State(app):State<Arc<App>>,Path(id):Path<String>,request:Request)->Response {
    if app.zalo.mode()==crate::accounts::SessionMode::Mobile {
        return mobile_sendvoice(&app,id,request).await;
    }
    let receive=match receiving(&app,&request){Ok(r)=>r,Err(e)=>return e};
    let mut attachment=match super::attachment::read(request).await{Ok(v)=>v,Err(e)=>return e};
    let input=json!(attachment.fields);let kind=match kind(&input){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(input.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ralo = match parse_ralo_auto_delete_spec(&input) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let Some(file)=attachment.files.remove("file")else{return bad("thieu file (field 'file')")};
    if file.filename.trim().is_empty(){return bad("dinh kem: thieu ten file");}
    if file.data.is_empty(){return bad("file rong (0 byte)");}
    let (explicit,ttl_explicit)=match explicit_ttl_given(&input){Ok(v)=>v,Err(e)=>return e};
    let had_explicit_ttl=explicit>0;
    let (aac,converted)=match crate::zalo::voice::ensure_aac(file.data,receive.valid.clone()).await {
        Ok(result)=>result,Err(e)=>return error(StatusCode::BAD_GATEWAY,&format!("khong_chuyen_duoc_sang_aac: {e}")),
    };
    let is_group = kind == "group";
    let (wire_ttl, effective_ttl) =
        resolve_pc_send_ttl(&receive, is_group, &id, (explicit, ttl_explicit)).await;
    match receive.chat.send_voice(kind,&id,&aac,wire_ttl).await {
        Ok((sent,url))=>{
            let (mut value, store_err) = record_full_outcome(&receive,kind,&id,sent,"voice","voice.aac","voice.aac",recall_after,effective_ttl.applied_ms,None,&[]).await;
            value["voice_url"]=json!(url);value["converted_to_aac"]=json!(converted);value["note"]=json!("AAC-LC mono 16 kHz ADTS; asyncfile/upload, file_done, forward msgType=3.");
            let notice = if ralo.notify_time {
                SingleSendNotice::Followup {
                    now_secs: ralo_now as i64,
                    wire_ttl,
                    applied_ttl: effective_ttl.applied_ms,
                }
            } else {
                SingleSendNotice::None
            };
            finalize_single_send(
                &app,
                &receive,
                kind,
                &id,
                value,
                store_err,
                ralo_at,
                &ralo.mode,
                effective_ttl,
                notice,
            )
            .await
        },Err(e)=>upstream_for_ttl(e,had_explicit_ttl),
    }
}

fn mobile_upstream_error(err: crate::mobile::login::MobileError) -> Response {
    match err {
        crate::mobile::login::MobileError::Transport(message) if message.starts_with("chua_ro_da_gui client_id=") => {
            let cid = message.trim_start_matches("chua_ro_da_gui client_id=");
            (StatusCode::BAD_GATEWAY, Json(json!({
                "error": "chua_ro_da_gui",
                "delivery": "unknown",
                "client_id": cid,
                "message": "Chưa rõ đã gửi; hãy đối chiếu tin nhắn trước khi gửi lại"
            }))).into_response()
        }
        crate::mobile::login::MobileError::InvalidArgument(message) if message == "chua_ho_tro_dien_thoai" => {
            error(StatusCode::NOT_IMPLEMENTED, &message)
        }
        crate::mobile::login::MobileError::SessionExpired { .. } => error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
        other => error(StatusCode::BAD_GATEWAY, &other.to_string()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn mobile_record_with_recall(
    app: &App,
    ingress: &crate::ingress::Ingress,
    kind: &str,
    canonical: &str,
    mut raw: Value,
    cid: i64,
    mid: &str,
    global_msg_id: i64,
    recall_after: u64,
    ralo_at: Option<f64>,
    ralo_mode: &str,
) -> Value {
    let id_map = app.zalo.mobile.id_map();
    let session_uid = app.zalo.mobile.session_snapshot().map(|s| s.uid).unwrap_or(0);
    if global_msg_id > 0
        && raw
            .get("globalMsgId")
            .and_then(Value::as_str)
            .is_none_or(|s| s.trim().is_empty())
    {
        raw["globalMsgId"] = json!(global_msg_id.to_string());
    }
    crate::mobile::id_map::canonicalize_mentions_and_quote(
        &mut raw,
        &id_map,
        session_uid,
        ingress.own_uid(),
    );
    let is_group = kind == "group";
    let key = if is_group { "groupMsgs" } else { "msgs" };
    let data = json!({ key: [raw] });
    let normalized = crate::ingress::messages(&data, ingress.own_uid())
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            json!({
                "id": mid,
                "client_id": cid.to_string(),
                "sender_id": ingress.own_uid(),
                "sender_name": "Tôi",
                "text": "",
                "time": crate::auth::now() as u64,
                "kind": "text",
                "direction": "out",
                "is_self": true,
                "raw": data[key][0].clone(),
            })
        });
    let store_err = ingress
        .handle_from(data, "mobile")
        .await
        .err()
        .map(|e| e.to_string());
    let recall_at = if recall_after > 0 {
        let recall_mid = if !mid.is_empty() {
            mid.to_owned()
        } else if global_msg_id > 0 {
            global_msg_id.to_string()
        } else if cid > 0 {
            cid.to_string()
        } else {
            String::new()
        };
        let at = app
            .zalo
            .mobile
            .recall_queue()
            .add(kind, canonical, &recall_mid, &cid.to_string(), recall_after);
        if at.is_some() {
            app.zalo.start_mobile_local_workers();
        }
        at
    } else {
        None
    };
    let mut out = json!({
        "ok": true,
        "data": { "msgId": mid, "cliMsgId": cid.to_string() },
        "message": normalized,
        "delivery": "accepted",
        "client_id": cid.to_string(),
        "recall_at": recall_at
    });
    let valid_at = ralo_at.filter(|at| at.is_finite() && *at > 0.0_f64);
    let has_ralo = valid_at.is_some();
    let schedule_err = if let Some(at) = valid_at {
        match attach_ralo_auto_delete_at(
            &app.zalo.deletion,
            kind,
            canonical,
            &mut out,
            at,
            ralo_mode,
        )
        .await
        {
            Ok(()) => {
                out["ralo_auto_delete_status"] = json!("scheduled");
                app.zalo.start_mobile_local_workers();
                None
            }
            Err(err) => Some(err),
        }
    } else {
        None
    };
    finalize_send_storage_and_schedule(
        &mut out,
        store_err.as_deref(),
        if has_ralo { 1_u64 } else { 0_u64 },
        schedule_err.as_deref(),
    );
    out
}

struct ParsedMobileQuote {
    owner_id: i32,
    cli_msg_id: i64,
    global_msg_id: i64,
    ts_ms: i64,
    qmsg_type: String,
    wire_mt: i16,
    qmsg: String,
    attach_json: String,
    qmsg_ttl: i64,
}

impl ParsedMobileQuote {
    fn as_quote_data(&self) -> crate::mobile::msg_ops::QuoteData<'_> {
        crate::mobile::msg_ops::QuoteData {
            owner_id: self.owner_id,
            cli_msg_id: self.cli_msg_id,
            global_msg_id: self.global_msg_id,
            ts_ms: self.ts_ms,
            qmsg_type: &self.qmsg_type,
            qmsg: &self.qmsg,
            attach_json: &self.attach_json,
            qmsg_ttl: self.qmsg_ttl,
        }
    }

    fn raw_json(&self) -> Value {
        json!({
            "ownerId": (self.owner_id as u32).to_string(),
            "cliMsgId": self.cli_msg_id.to_string(),
            "globalMsgId": self.global_msg_id.to_string(),
            "cliMsgType": self.wire_mt,
            "ts": self.ts_ms,
            "msg": self.qmsg,
            "attach": self.attach_json,
        })
    }
}

fn parse_mobile_quote(
    app: &App,
    quote_val: &Value,
) -> Result<ParsedMobileQuote, Response> {
    let Some(obj) = quote_val.as_object() else {
        return Err(bad("quote phai la object"));
    };
    let global_msg_id = crate::mobile::msg_ops::json_i64_field(
        quote_val,
        &["msg_id", "msgId", "globalMsgId", "global_msg_id", "qmsg_id", "qmsgId"],
    );
    if global_msg_id <= 0 {
        return Err(bad("thieu msg_id trong quote"));
    }
    let raw_owner = ["owner_id", "ownerId", "uidFrom", "qmsg_owner", "qmsgOwner"]
        .iter()
        .filter_map(|k| obj.get(*k))
        .map(crate::zalo::cursor::text)
        .map(|s| s.trim().to_owned())
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    if raw_owner.is_empty() {
        return Err(bad("thieu owner_id trong quote"));
    }
    let wire_owner = app
        .zalo
        .mobile
        .id_map()
        .wire_mobile_id(crate::mobile::id_map::IdKind::User, &raw_owner);
    let resolved_owner = if crate::mobile::id_map::is_pc_id(&wire_owner) {
        let own_uid = app
            .zalo
            .local_ingress()
            .map(|ing| ing.own_uid().to_owned())
            .or_else(|| app.zalo.active_uid());
        let sess_uid = app
            .zalo
            .mobile
            .session_snapshot()
            .map(|s| s.uid)
            .filter(|&u| u > 0);
        if own_uid.as_deref().map(str::trim) == Some(raw_owner.as_str())
            && let Some(uid) = sess_uid
        {
            uid.to_string()
        } else {
            return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
        }
    } else {
        wire_owner
    };
    let owner_id = resolved_owner
        .parse::<u32>()
        .ok()
        .filter(|&v| v > 0)
        .map(|v| v as i32)
        .ok_or_else(|| bad("thieu owner_id trong quote"))?;
    let cli_msg_id = crate::mobile::msg_ops::json_i64_field(
        quote_val,
        &["cli_msg_id", "cliMsgId", "qmsg_cli_id", "qmsgCliId"],
    );
    let ts_ms = crate::mobile::msg_ops::json_i64_field(
        quote_val,
        &["ts", "qmsg_ts", "qmsgTs"],
    );
    let qmsg_type = ["msg_type", "msgType", "qmsg_msg_type", "qmsgMsgType"]
        .iter()
        .filter_map(|k| obj.get(*k).and_then(Value::as_str))
        .map(|s| s.trim().to_owned())
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let numeric_fallback = ["cliMsgType", "qmsg_type", "qmsgType"]
        .iter()
        .find_map(|k| {
            obj.get(*k).and_then(|v| {
                v.as_i64()
                    .and_then(|n| i16::try_from(n).ok())
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i16>().ok()))
            })
        });
    let wire_mt = crate::mobile::msg_ops::resolve_qmsg_wire_type(&qmsg_type, numeric_fallback);
    let qmsg = ["msg", "qmsg", "text", "content"]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    let mut attach_json = ["attach", "qmsg_attach", "qmsgAttach"]
        .iter()
        .find_map(|k| obj.get(*k).filter(|v| !v.is_null()))
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Object(_) => v.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    if attach_json.is_empty()
        && let Some(content_obj) = obj.get("content").filter(|v| v.is_object())
    {
        attach_json = content_obj.to_string();
    }
    let qmsg_ttl = match ["qmsg_ttl", "qmsgTTL", "ttl"].iter().find_map(|k| {
        obj.get(*k)
            .filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()))
    }) {
        None => 0_i64,
        Some(v) => {
            let parsed = match v {
                Value::Number(num) => num
                    .as_i64()
                    .ok_or_else(|| bad("qmsg_ttl khong hop le"))?,
                Value::String(s) => s
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| bad("qmsg_ttl khong hop le"))?,
                _ => return Err(bad("qmsg_ttl khong hop le")),
            };
            if parsed < 0 {
                return Err(bad("qmsg_ttl khong hop le"));
            }
            parsed
        }
    };
    Ok(ParsedMobileQuote {
        owner_id,
        cli_msg_id,
        global_msg_id,
        ts_ms,
        qmsg_type,
        wire_mt,
        qmsg,
        attach_json,
        qmsg_ttl,
    })
}

fn resolve_mobile_target(app: &App, is_group: bool, raw_id: &str) -> Result<(String, i64), Response> {
    let id_kind = if is_group {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let id_map = app.zalo.mobile.id_map();
    let wire = id_map.wire_mobile_id(id_kind, raw_id);
    if crate::mobile::id_map::is_pc_id(&wire) {
        if !is_group {
            let trimmed = raw_id.trim();
            let book = app.zalo.local_contact_book();
            let any_s2m = app.zalo.send2me_id_any();
            if !trimmed.is_empty() && (book.is_send2me(trimmed) || any_s2m == trimmed) {
                let s2m_wire = app
                    .zalo
                    .mobile
                    .session_snapshot()
                    .map(|s| s.send_to_me_id)
                    .filter(|&v| v > 0_i64 && v <= i64::from(u32::MAX))
                    .unwrap_or(crate::mobile::constants::DEFAULT_SEND_TO_ME_ID);
                let canonical = id_map.canonical_id(id_kind, trimmed);
                return Ok((canonical, s2m_wire));
            }
        }
        return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
    }
    let canonical = id_map.canonical_id(id_kind, raw_id);
    match wire.parse::<i64>() {
        Ok(v) if v > 0 && v <= i64::from(u32::MAX) => Ok((canonical, v)),
        _ => Err(bad("id_khong_hop_le")),
    }
}

fn map_mobile_mentions(app: &App, input: &Value) -> Result<Value, Response> {
    let Some(items) = input.as_array() else {
        return Ok(input.clone());
    };
    let id_map = app.zalo.mobile.id_map();
    let mut mapped = Vec::with_capacity(items.len());
    for item in items {
        let Some(obj) = item.as_object() else {
            mapped.push(item.clone());
            continue;
        };
        let mut out = obj.clone();
        if let Some(uid_val) = obj.get("uid") {
            let raw_uid = crate::zalo::cursor::text(uid_val);
            let trimmed = raw_uid.trim();
            if crate::mobile::id_map::is_pc_id(trimmed) {
                let wire = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, trimmed);
                if crate::mobile::id_map::is_pc_id(&wire) {
                    return Err(error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai"));
                }
                if wire != trimmed {
                    out.insert("uid".to_owned(), json!(wire));
                }
            }
        }
        mapped.push(Value::Object(out));
    }
    Ok(Value::Array(mapped))
}

fn lookup_mobile_conv_ttl(
    app: &App,
    ingress: &crate::ingress::Ingress,
    is_group: bool,
    canonical: &str,
    raw_id: &str,
) -> u64 {
    let kind_str = if is_group { "group" } else { "user" };
    if let Ok(Some(conv_ttl)) = ingress.store.get_conversation_ttl(kind_str, canonical) {
        return u64::try_from(conv_ttl).unwrap_or(0_u64);
    }
    let id_kind = if is_group {
        crate::mobile::id_map::IdKind::Group
    } else {
        crate::mobile::id_map::IdKind::User
    };
    let wire = app.zalo.mobile.id_map().wire_mobile_id(id_kind, raw_id);
    if !wire.is_empty()
        && wire != canonical
        && let Ok(Some(conv_ttl)) = ingress.store.get_conversation_ttl(kind_str, &wire)
    {
        return u64::try_from(conv_ttl).unwrap_or(0_u64);
    }
    0_u64
}

pub(in crate::rest) fn resolve_mobile_send_ttl(
    app: &App,
    ingress: &crate::ingress::Ingress,
    is_group: bool,
    canonical: &str,
    raw_id: &str,
    explicit: (u64, bool),
) -> (u64, EffectiveTtl) {
    let conv_ttl = lookup_mobile_conv_ttl(app, ingress, is_group, canonical, raw_id);
    let wire_ttl = if explicit.1 || explicit.0 > 0_u64 {
        explicit.0
    } else {
        conv_ttl
    };
    let effective = effective_server_ttl(true, is_group, explicit, conv_ttl);
    (wire_ttl, effective)
}

async fn mobile_send(app:&App,id:String,request:Request)->Response {
    if !authenticated(app,request.headers()){return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap_app");}
    let body=match body(request).await{Ok(v)=>v,Err(e)=>return e};
    let kind=match kind(&body){Ok(v)=>v,Err(e)=>return e};
    let is_group = kind == "group";
    if !is_group && body.get("mentions").is_some_and(|v|!v.is_null() && *v!=false && v.as_array().is_none_or(|a|!a.is_empty())) {
        return super::account_mode::mobile_not_applicable_response(
            "mentions_1to1",
            super::account_mode::mobile_not_applicable_reason("mentions_1to1").unwrap(),
        );
    }
    let raw_msg_in=match text(&body,"message"){Ok(v)=>v,Err(e)=>return e};
    let recall_after=match recall::parse_after(body.get("recall_after")){Ok(v)=>v,Err(e)=>return bad(e)};
    let ralo = match parse_ralo_auto_delete_spec(&body) { Ok(v) => v, Err(e) => return e };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let (mut message, styles, ai_used) = match render_rich_text(raw_msg_in, &body) { Ok(v) => v, Err(e) => return e };
    if message.encode_utf16().count()>chat::SEND_TEXT_MAX_CHARS{return bad("tin_vuot_150000_ky_tu");}
    let ttl_arg = match explicit_ttl_given(&body) { Ok(v) => v, Err(e) => return e };
    let parsed_quote = if let Some(q_val) = body.get("quote").filter(|v| !v.is_null() && *v != false) {
        Some(match parse_mobile_quote(app, q_val) {
            Ok(q) => q,
            Err(e) => return e,
        })
    } else {
        None
    };
    let (canonical, to) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mentions = if is_group {
        let mapped_mentions = match map_mobile_mentions(app, &body["mentions"]) {
            Ok(v) => v,
            Err(e) => return e,
        };
        match chat::mentions(&message, &mapped_mentions) { Ok(v) => v, Err(e) => return bad(e) }
    } else {
        Vec::new()
    };
    let mut inline_notice: Option<String> = None;
    if ralo.notify_time
        && let Some(at) = ralo_at
    {
        let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
        message.push('\n');
        message.push_str(&line);
        if message.encode_utf16().count() > chat::SEND_TEXT_MAX_CHARS {
            return bad("tin_vuot_150000_ky_tu");
        }
        inline_notice = Some(line);
    }
    let ingress=match app.zalo.mobile.configure_chat(&app.zalo.dir,app.zalo.hooks.clone()){Ok(v)=>v,Err(_)=>return error(StatusCode::UNAUTHORIZED,"chua_dang_nhap")};
    let (wire_ttl, effective_ttl) =
        resolve_mobile_send_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let chunks = chat::split_text(&message);
    let total = chunks.len();
    let mut saved: Vec<Value> = Vec::new();
    let mut last: Option<Value> = None;
    let mut storage_err: Option<String> = None;
    let mut schedule_err: Option<String> = None;
    let mut send_error: Option<crate::mobile::login::MobileError> = None;

    for (idx, chunk) in chunks.into_iter().enumerate() {
        let start = chunk.start;
        let end = start + chunk.text.encode_utf16().count();
        let chunk_mentions = chat::mentions_for_range(&mentions, start, end);
        let chunk_styles = styles
            .as_ref()
            .map(|a| chat::styles_for_range(a, start, end))
            .filter(|a| !a.is_empty());
        let text_props_json = chunk_styles.as_ref().map(|s| rich_text::text_properties(s));
        let chunk_quote_owned = if idx == 0 {
            parsed_quote.as_ref().map(|q| (q.as_quote_data(), q.wire_mt))
        } else {
            None
        };
        let chunk_quote = chunk_quote_owned.as_ref().map(|(q, mt)| (q, *mt));
        let result = if is_group {
            app.zalo
                .mobile
                .send_text_group_ext(
                    to,
                    &chunk.text,
                    &chunk_mentions,
                    wire_ttl,
                    chunk_quote,
                    text_props_json.as_deref(),
                )
                .await
        } else {
            app.zalo
                .mobile
                .send_text_1to1_ext(
                    to,
                    &chunk.text,
                    chunk_quote,
                    wire_ttl,
                    text_props_json.as_deref(),
                )
                .await
        };
        match result {
            Ok((cid, ack)) => {
                let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                    ack.global_msg_id.to_string()
                } else {
                    String::new()
                };
                let mut raw = json!({
                    "msgId": &mid,
                    "globalMsgId": &mid,
                    "cliMsgId": cid.to_string(),
                    "uidFrom": ingress.own_uid(),
                    "idTo": &canonical,
                    "ts": cid,
                    "msgType": "webchat",
                    "content": chunk.text,
                });
                if effective_ttl.applied_ms > 0_u64 {
                    raw["ttl"] = json!(effective_ttl.applied_ms);
                }
                if !chunk_mentions.is_empty() {
                    raw["mentions"] = json!(chunk_mentions);
                }
                if idx == 0
                    && let Some(q) = parsed_quote.as_ref()
                {
                    raw["quote"] = q.raw_json();
                }
                if let Some(tp) = text_props_json.as_ref() {
                    raw["propertyExt"] = json!(tp);
                }
                let value = mobile_record_with_recall(
                    app,
                    &ingress,
                    kind,
                    &canonical,
                    raw,
                    cid,
                    &mid,
                    ack.global_msg_id,
                    recall_after,
                    ralo_at,
                    &ralo.mode,
                )
                .await;
                if storage_err.is_none()
                    && let Some(err) = value.get("storage_error").and_then(Value::as_str)
                {
                    storage_err = Some(err.to_owned());
                }
                if schedule_err.is_none()
                    && let Some(err) = value.get("ralo_auto_delete_error").and_then(Value::as_str)
                {
                    schedule_err = Some(err.to_owned());
                }
                saved.push(value["message"].clone());
                last = Some(value);
            }
            Err(e) => {
                send_error = Some(e);
                break;
            }
        }
    }

    match send_error {
        None => match last {
            Some(mut value) => {
                value["ai_style"] = json!(ai_used);
                if total > 1 {
                    value["parts"] = json!(total);
                }
                if let Some(line) = inline_notice {
                    value["ralo_bao_gio_xoa"] = json!({
                        "text": line,
                        "note_msg_id": Value::Null,
                        "job": Value::Null,
                    });
                }
                finalize_send_storage_and_schedule(
                    &mut value,
                    storage_err.as_deref(),
                    if ralo.seconds > 0_u64 { ralo.seconds } else { 0_u64 },
                    schedule_err.as_deref(),
                );
                attach_effective_ttl_fields(&mut value, effective_ttl, is_group);
                send_json_response(value)
            }
            None => bad("message rong"),
        },
        Some(e) => {
            if saved.is_empty() {
                mobile_upstream_error(e)
            } else {
                let status = if matches!(e, crate::mobile::login::MobileError::SessionExpired { .. }) {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::BAD_GATEWAY
                };
                let mut payload = json!({
                    "error": e.to_string(),
                    "partial": true,
                    "sent": saved,
                    "sent_parts": saved.len(),
                    "parts": total,
                    "remaining": chat::unsent_text(&message, saved.len()),
                    "ai_style": ai_used
                });
                if let Some(err) = storage_err {
                    payload["storage_status"] = json!("failed");
                    payload["storage_error"] = json!(err);
                }
                if let Some(err) = schedule_err {
                    payload["ralo_auto_delete_status"] = json!("failed");
                    payload["ralo_auto_delete_error"] = json!(err);
                }
                (status, Json(payload)).into_response()
            }
        }
    }
}

async fn mobile_sendfile(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let attachment = match super::attachment::read(request).await { Ok(v) => v, Err(e) => return e };
    let input = json!(attachment.fields);
    let kind = match kind(&input) { Ok(v) => v, Err(e) => return e };
    let is_group = kind == "group";
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let recall_after = match recall::parse_after(input.get("recall_after")) { Ok(v) => v, Err(e) => return bad(e) };
    let ralo = match parse_ralo_auto_delete_spec(&input) { Ok(v) => v, Err(e) => return e };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let Some(file) = attachment.files.get("file") else { return bad("thieu file (field 'file')"); };
    if file.filename.trim().is_empty() { return bad("dinh kem: thieu ten file"); }
    if file.data.is_empty() { return bad("file rong (0 byte)"); }
    if let Err(code) = super::upload_policy::validate_file_part(&file.filename, &file.mime) { return bad(code); }
    let requested = text(&input, "kind").unwrap_or("");
    if !matches!(requested, "" | "file" | "photo" | "video") { return bad("kind phai la file|photo|video"); }
    let extension = super::upload_policy::extension_of(&file.filename);
    let photo = requested == "photo" && (matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "webp") || (extension.is_empty() && matches!(file.mime.as_str(), "image/jpeg" | "image/png" | "image/webp")));
    let video = !photo && matches!(extension.as_str(), "mp4" | "mov" | "m4v" | "webm" | "mkv" | "3gp");
    if photo {
        if file.data.len() > super::attachment::MAX_PHOTO { return bad("anh qua lon (>25MB)"); }
        if !matches!(crate::zalo::image_size::format(&file.data), Some("jpg" | "png" | "webp")) { return bad("file khong phai anh that (JPEG/PNG/WebP)"); }
        if let Err(code) = super::upload_policy::validate_image_mime(&file.mime) { return bad(code); }
    }
    let bundle = match photo_bundle(&attachment.fields) { Ok(v) => v, Err(e) => return e };
    let number = |key: &str| attachment.fields.get(key).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let (mut width, mut height) = (number("width"), number("height"));
    if photo && (width == 0 || height == 0) {
        let size = crate::zalo::image_size::image_size(&file.data);
        width = size.0 as u64;
        height = size.1 as u64;
    }
    let thumb = attachment
        .files
        .get("thumb")
        .filter(|p| crate::zalo::image_size::format(&p.data) == Some("jpg"));
    if thumb.is_some_and(|p| p.data.len() > super::attachment::MAX_PHOTO) {
        return bad("anh qua lon (>25MB)");
    }
    let mut duration = number("duration");
    let mut probed_thumb = None;
    if video && (width == 0 || height == 0 || duration == 0 || thumb.is_none()) {
        if let Some(inbox) = app.zalo.local_file_inbox() {
            let (probed, thumb_bytes) = inbox.probe_video(file.data.clone()).await;
            let size = |key: &str| crate::zalo::chat::integer(&probed[key]).unwrap_or(0);
            if width == 0 {
                width = size("width");
            }
            if height == 0 {
                height = size("height");
            }
            if duration == 0 {
                duration = size("duration");
            }
            if thumb.is_none() {
                probed_thumb = thumb_bytes;
            }
        }
    }
    let ttl_arg = match explicit_ttl_given(&input) { Ok(v) => v, Err(e) => return e };
    let (wire_ttl, effective_ttl) =
        resolve_mobile_send_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let mut caption = text(&input, "desc").unwrap_or("").trim().chars().take(4000).collect::<String>();
    let mut sent_mentions: Vec<Value> = Vec::new();
    if photo && is_group {
        if let Some(raw) = attachment.fields.get("mentions").filter(|v| !v.trim().is_empty()) {
            let list = match serde_json::from_str::<Value>(raw) { Ok(v) => v, Err(_) => return bad("mentions phai la JSON danh sach") };
            let mapped_list = match map_mobile_mentions(app, &list) {
                Ok(v) => v,
                Err(e) => return e,
            };
            sent_mentions = match chat::mentions(&caption, &mapped_list) { Ok(v) => v, Err(e) => return bad(e) };
        }
    }
    let album_non_last = is_album_non_last(photo, &bundle);
    let mut inline_notice: Option<String> = None;
    let mut need_followup = false;
    if ralo.notify_time
        && !album_non_last
        && let Some(at) = ralo_at
    {
        if (photo || video) && !caption.is_empty() {
            let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
            append_inline_notice_capped(&mut caption, &line, 4000_usize);
            inline_notice = Some(line);
        } else {
            need_followup = true;
        }
    }
    let gl_arg = if bundle.as_object().is_some_and(|m| !m.is_empty()) { Some(&bundle) } else { None };
    #[cfg(test)]
    let upload_cfg = app
        .zalo
        .mobile
        .session_snapshot()
        .and_then(|s| s.service_hosts.get("upload_config").cloned())
        .filter(|s| !s.trim().is_empty());
    let result = if photo {
        #[cfg(test)]
        let res = if let Some(cfg) = upload_cfg.as_deref() {
            app.zalo
                .mobile
                .send_photo_with_upload_override(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    &sent_mentions,
                    wire_ttl,
                    gl_arg,
                    Some(cfg),
                )
                .await
        } else {
            app.zalo
                .mobile
                .send_photo(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    &sent_mentions,
                    wire_ttl,
                    gl_arg,
                )
                .await
        };
        #[cfg(not(test))]
        let res = app
            .zalo
            .mobile
            .send_photo(
                is_group,
                tid,
                &file.filename,
                &file.data,
                &caption,
                width as u32,
                height as u32,
                &sent_mentions,
                wire_ttl,
                gl_arg,
            )
            .await;
        res
    } else if video {
        let thumb_bytes = thumb.map(|p| p.data.as_slice()).or(probed_thumb.as_deref());
        #[cfg(test)]
        let res = if let Some(cfg) = upload_cfg.as_deref() {
            app.zalo
                .mobile
                .send_video_with_upload_override(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    duration,
                    thumb_bytes,
                    &sent_mentions,
                    wire_ttl,
                    Some(cfg),
                )
                .await
        } else {
            app.zalo
                .mobile
                .send_video(
                    is_group,
                    tid,
                    &file.filename,
                    &file.data,
                    &caption,
                    width as u32,
                    height as u32,
                    duration,
                    thumb_bytes,
                    &sent_mentions,
                    wire_ttl,
                )
                .await
        };
        #[cfg(not(test))]
        let res = app
            .zalo
            .mobile
            .send_video(
                is_group,
                tid,
                &file.filename,
                &file.data,
                &caption,
                width as u32,
                height as u32,
                duration,
                thumb_bytes,
                &sent_mentions,
                wire_ttl,
            )
            .await;
        res
    } else {
        #[cfg(test)]
        let res = if let Some(cfg) = upload_cfg.as_deref() {
            app.zalo
                .mobile
                .send_file_with_upload_override(is_group, tid, &file.filename, &file.data, wire_ttl, Some(cfg))
                .await
        } else {
            app.zalo
                .mobile
                .send_file(is_group, tid, &file.filename, &file.data, wire_ttl)
                .await
        };
        #[cfg(not(test))]
        let res = app
            .zalo
            .mobile
            .send_file(is_group, tid, &file.filename, &file.data, wire_ttl)
            .await;
        res
    };
    match result {
        Ok((cid, ack, uploaded)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid { ack.global_msg_id.to_string() } else { String::new() };
            let canonical_id = if mid.is_empty() { cid.to_string() } else { mid.clone() };
            if let Some(inbox) = app.zalo.local_file_inbox() {
                let _ = inbox.save(kind, &canonical, &canonical_id, &uploaded.url, &file.data);
            }
            let content = if photo {
                let mut params_obj = json!({"width": width, "height": height});
                if let Some(al) = album_params(&bundle) {
                    if let Some(p) = al["params"].as_object() {
                        for (k, v) in p { params_obj[k] = v.clone(); }
                    }
                }
                json!({"title": "", "description": caption, "href": uploaded.url, "thumb": if uploaded.thumb_url.is_empty() { uploaded.url.clone() } else { uploaded.thumb_url.clone() }, "params": params_obj})
            } else if video {
                json!({
                    "title": file.filename,
                    "description": caption,
                    "href": uploaded.url,
                    "thumb": uploaded.thumb_url,
                    "params": {
                        "duration": duration,
                        "fileSize": file.data.len(),
                        "video_width": width,
                        "video_height": height,
                    }
                })
            } else {
                json!({"title": file.filename, "href": uploaded.url, "params": {"fileName": file.filename, "fileSize": file.data.len()}})
            };
            let msg_type = if photo {
                "chat.photo"
            } else if video {
                "chat.video.msg"
            } else {
                "share.file"
            };
            let mut raw = json!({
                "msgId": &mid, "cliMsgId": cid.to_string(), "uidFrom": ingress.own_uid(),
                "idTo": &canonical, "ts": cid,
                "msgType": msg_type,
                "content": content,
            });
            if effective_ttl.applied_ms > 0_u64 {
                raw["ttl"] = json!(effective_ttl.applied_ms);
            }
            if !sent_mentions.is_empty() { raw["mentions"] = json!(sent_mentions); }
            let mut value = mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_at,
                &ralo.mode,
            )
            .await;
            if let Some(line) = inline_notice {
                value["ralo_bao_gio_xoa"] = json!({
                    "text": line,
                    "note_msg_id": Value::Null,
                    "job": Value::Null,
                });
            } else if need_followup
                && let Some(at) = ralo_at
                && value.get("ralo_auto_delete_status").and_then(Value::as_str) != Some("failed")
            {
                let note_text = format_followup_delete_notice(
                    &app.zalo.dir,
                    ralo_now as i64,
                    at as i64,
                );
                value["ralo_bao_gio_xoa"] = send_mobile_delete_time_note(
                    app,
                    &ingress,
                    kind,
                    &canonical,
                    tid,
                    wire_ttl,
                    effective_ttl.applied_ms,
                    at,
                    &ralo.mode,
                    note_text,
                )
                .await;
            }
            attach_effective_ttl_fields(&mut value, effective_ttl, is_group);
            send_json_response(value)
        }
        Err(e) => mobile_upstream_error(e),
    }
}

async fn mobile_sendvoice(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) { return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app"); }
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let mut attachment = match super::attachment::read(request).await { Ok(v) => v, Err(e) => return e };
    let input = json!(attachment.fields);
    let kind = match kind(&input) { Ok(v) => v, Err(e) => return e };
    let is_group = kind == "group";
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let recall_after = match recall::parse_after(input.get("recall_after")) { Ok(v) => v, Err(e) => return bad(e) };
    let ralo = match parse_ralo_auto_delete_spec(&input) { Ok(v) => v, Err(e) => return e };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let Some(file) = attachment.files.remove("file") else { return bad("thieu file (field 'file')"); };
    if file.filename.trim().is_empty() { return bad("dinh kem: thieu ten file"); }
    if file.data.is_empty() { return bad("file rong (0 byte)"); }
    let ttl_arg = match explicit_ttl_given(&input) { Ok(v) => v, Err(e) => return e };
    let (wire_ttl, effective_ttl) =
        resolve_mobile_send_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let (aac, converted) = match crate::zalo::voice::ensure_aac(file.data, Arc::new(std::sync::atomic::AtomicBool::new(true))).await {
        Ok(result) => result,
        Err(e) => return error(StatusCode::BAD_GATEWAY, &format!("khong_chuyen_duoc_sang_aac: {e}")),
    };
    #[cfg(test)]
    let upload_cfg = app
        .zalo
        .mobile
        .session_snapshot()
        .and_then(|s| s.service_hosts.get("upload_config").cloned())
        .filter(|s| !s.trim().is_empty());
    #[cfg(test)]
    let voice_result = if let Some(cfg) = upload_cfg.as_deref() {
        app.zalo
            .mobile
            .send_voice_with_upload_override(is_group, tid, &aac, wire_ttl, Some(cfg))
            .await
    } else {
        app.zalo.mobile.send_voice(is_group, tid, &aac, wire_ttl).await
    };
    #[cfg(not(test))]
    let voice_result = app.zalo.mobile.send_voice(is_group, tid, &aac, wire_ttl).await;
    match voice_result {
        Ok((cid, ack, uploaded)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid { ack.global_msg_id.to_string() } else { String::new() };
            let canonical_id = if mid.is_empty() { cid.to_string() } else { mid.clone() };
            if let Some(inbox) = app.zalo.local_file_inbox() {
                let _ = inbox.save(kind, &canonical, &canonical_id, &uploaded.url, &aac);
            }
            let m4a = if uploaded.m4a_url.is_empty() { uploaded.url.clone() } else { uploaded.m4a_url.clone() };
            let mut raw = json!({
                "msgId": &mid, "cliMsgId": cid.to_string(), "uidFrom": ingress.own_uid(),
                "idTo": &canonical, "ts": cid, "msgType": "chat.voice",
                "content": {"title": "voice.aac", "href": &uploaded.url, "params": {"m4a": m4a, "fileSize": aac.len()}},
            });
            if effective_ttl.applied_ms > 0_u64 {
                raw["ttl"] = json!(effective_ttl.applied_ms);
            }
            let mut value = mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_at,
                &ralo.mode,
            )
            .await;
            value["voice_url"] = json!(uploaded.url);
            value["converted_to_aac"] = json!(converted);
            if ralo.notify_time
                && let Some(at) = ralo_at
                && value.get("ralo_auto_delete_status").and_then(Value::as_str) != Some("failed")
            {
                let note_text = format_followup_delete_notice(
                    &app.zalo.dir,
                    ralo_now as i64,
                    at as i64,
                );
                value["ralo_bao_gio_xoa"] = send_mobile_delete_time_note(
                    app,
                    &ingress,
                    kind,
                    &canonical,
                    tid,
                    wire_ttl,
                    effective_ttl.applied_ms,
                    at,
                    &ralo.mode,
                    note_text,
                )
                .await;
            }
            attach_effective_ttl_fields(&mut value, effective_ttl, is_group);
            send_json_response(value)
        }
        Err(e) => mobile_upstream_error(e),
    }
}

async fn mobile_sendlink(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match kind(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let is_group = kind == "group";
    let link = match text(&body, "link") {
        Ok(v) => v.trim(),
        Err(e) => return e,
    };
    if link.is_empty() {
        return bad("link rong");
    }
    let normalized_link = match crate::mobile::msg_ops::normalize_link_url(link) {
        Ok(u) => u,
        Err(e) => return bad(&e.to_string()),
    };
    for key in ["message", "title", "desc", "thumbnail", "thumb"] {
        if let Err(e) = text(&body, key) {
            return e;
        }
    }
    let recall_after = match recall::parse_after(body.get("recall_after")) {
        Ok(v) => v,
        Err(e) => return bad(e),
    };
    let ralo = match parse_ralo_auto_delete_spec(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let ttl_arg = match explicit_ttl_given(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let (wire_ttl, effective_ttl) =
        resolve_mobile_send_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let message = text(&body, "message").unwrap_or("").trim();
    let title = text(&body, "title").unwrap_or("").trim();
    let desc = text(&body, "desc").unwrap_or("").trim();
    let t1 = text(&body, "thumbnail").unwrap_or("").trim();
    let thumb = if !t1.is_empty() {
        t1
    } else {
        text(&body, "thumb").unwrap_or("").trim()
    };
    let mut message_owned = message.to_owned();
    let mut desc_owned = desc.to_owned();
    let has_message = !message.is_empty() && message != "sendBubbleMessage";
    let has_desc = !desc.is_empty() && desc != "sendBubbleMessage";
    let mut inline_notice: Option<String> = None;
    let mut need_followup = false;
    if ralo.notify_time
        && let Some(at) = ralo_at
    {
        if has_message {
            let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
            message_owned = format!("{message}\n{line}");
            inline_notice = Some(line);
        } else if has_desc {
            let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
            desc_owned = format!("{desc}\n{line}");
            inline_notice = Some(line);
        } else {
            need_followup = true;
        }
    }
    match app
        .zalo
        .mobile
        .send_link(
            is_group,
            tid,
            &normalized_link,
            title,
            &desc_owned,
            thumb,
            &message_owned,
            wire_ttl,
        )
        .await
    {
        Ok((cid, ack)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                ack.global_msg_id.to_string()
            } else {
                String::new()
            };
            let domain = reqwest::Url::parse(&normalized_link)
                .ok()
                .and_then(|u| {
                    u.host_str()
                        .map(|h| h.strip_prefix("www.").unwrap_or(h).to_owned())
                })
                .unwrap_or_else(|| normalized_link.clone());
            let eff_title = if !title.is_empty() && title != "sendBubbleMessage" {
                title
            } else {
                domain.as_str()
            };
            let eff_desc = if !desc_owned.is_empty() && desc_owned != "sendBubbleMessage" {
                desc_owned.as_str()
            } else if !message_owned.is_empty() && message_owned != "sendBubbleMessage" {
                message_owned.as_str()
            } else {
                domain.as_str()
            };
            let mut raw = json!({
                "msgId": &mid,
                "cliMsgId": cid.to_string(),
                "uidFrom": ingress.own_uid(),
                "idTo": &canonical,
                "ts": cid,
                "msgType": "chat.recommended",
                "content": {
                    "title": eff_title,
                    "description": eff_desc,
                    "href": normalized_link,
                    "thumb": thumb,
                    "action": "recommened.link",
                }
            });
            if effective_ttl.applied_ms > 0_u64 {
                raw["ttl"] = json!(effective_ttl.applied_ms);
            }
            let mut value = mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_at,
                &ralo.mode,
            )
            .await;
            if let Some(line) = inline_notice {
                value["ralo_bao_gio_xoa"] = json!({
                    "text": line,
                    "note_msg_id": Value::Null,
                    "job": Value::Null,
                });
            } else if need_followup
                && let Some(at) = ralo_at
                && value.get("ralo_auto_delete_status").and_then(Value::as_str) != Some("failed")
            {
                let note_text = format_followup_delete_notice(
                    &app.zalo.dir,
                    ralo_now as i64,
                    at as i64,
                );
                value["ralo_bao_gio_xoa"] = send_mobile_delete_time_note(
                    app,
                    &ingress,
                    kind,
                    &canonical,
                    tid,
                    wire_ttl,
                    effective_ttl.applied_ms,
                    at,
                    &ralo.mode,
                    note_text,
                )
                .await;
            }
            attach_effective_ttl_fields(&mut value, effective_ttl, is_group);
            send_json_response(value)
        }
        Err(e) => mobile_upstream_error(e),
    }
}

fn parse_coord(
    body: &Value,
    keys: &[&str],
    min: f64,
    max: f64,
    err_msg: &str,
) -> Result<f64, Response> {
    for k in keys {
        if let Some(val) = body.get(*k).filter(|v| !v.is_null()) {
            let parsed = val
                .as_f64()
                .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()));
            return match parsed {
                Some(v) if v.is_finite() && (min..=max).contains(&v) => Ok(v),
                _ => Err(bad(err_msg)),
            };
        }
    }
    Err(bad(err_msg))
}

async fn mobile_sendlocation(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    match mobile_sendlocation_body(app, id, body).await {
        Ok(v) => send_json_response(v),
        Err(e) => e,
    }
}

pub(super) async fn mobile_sendlocation_body(app: &App, id: String, body: Value) -> Result<Value, Response> {
    let kind = match kind(&body) {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let is_group = kind == "group";
    let lat = match parse_coord(&body, &["lat", "latitude"], -90.0_f64, 90.0_f64, "lat khong hop le (-90..=90)") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let lon = match parse_coord(&body, &["lon", "lng", "longitude"], -180.0_f64, 180.0_f64, "lon khong hop le (-180..=180)") {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    for key in ["title", "desc", "description", "address", "thumb", "thumbnail"] {
        if let Err(e) = text(&body, key) {
            return Err(e);
        }
    }
    let title = text(&body, "title").unwrap_or("").trim();
    let desc = ["desc", "description", "address"]
        .iter()
        .find_map(|k| {
            let t = text(&body, k).unwrap_or("").trim();
            if t.is_empty() { None } else { Some(t) }
        })
        .unwrap_or("");
    let thumb = ["thumbnail", "thumb"]
        .iter()
        .find_map(|k| {
            let t = text(&body, k).unwrap_or("").trim();
            if t.is_empty() { None } else { Some(t) }
        })
        .unwrap_or("");
    let recall_after = match recall::parse_after(body.get("recall_after")) {
        Ok(v) => v,
        Err(e) => return Err(bad(e)),
    };
    let ralo = match parse_ralo_auto_delete_spec(&body) {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let ttl_arg = match explicit_ttl_given(&body) {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return Err(e),
    };
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return Err(error(StatusCode::UNAUTHORIZED, "chua_dang_nhap")),
    };
    let (wire_ttl, effective_ttl) =
        resolve_mobile_send_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let mut desc_owned = desc.to_owned();
    let mut inline_notice: Option<String> = None;
    let mut need_followup = false;
    if ralo.notify_time
        && let Some(at) = ralo_at
    {
        if !desc.is_empty() {
            let line = format_inline_delete_notice(&app.zalo.dir, ralo_now as i64, at as i64);
            desc_owned = format!("{desc}\n{line}");
            inline_notice = Some(line);
        } else {
            need_followup = true;
        }
    }
    match app
        .zalo
        .mobile
        .send_location(is_group, tid, lat, lon, title, &desc_owned, thumb, wire_ttl)
        .await
    {
        Ok((cid, ack)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                ack.global_msg_id.to_string()
            } else {
                String::new()
            };
            let fallback_title = format!("{lat:.6}, {lon:.6}");
            let eff_title = if !title.is_empty() {
                title
            } else {
                fallback_title.as_str()
            };
            let mut loc_params = json!({
                "lat": lat,
                "lon": lon,
            });
            if !title.is_empty() {
                loc_params["locationName"] = json!(title);
            }
            if !desc_owned.is_empty() {
                loc_params["address"] = json!(&desc_owned);
            }
            let mut raw = json!({
                "msgId": &mid,
                "cliMsgId": cid.to_string(),
                "uidFrom": ingress.own_uid(),
                "idTo": &canonical,
                "ts": cid,
                "msgType": "chat.location.new",
                "content": {
                    "title": eff_title,
                    "description": desc_owned,
                    "thumb": thumb,
                    "action": "chat.location.new",
                    "params": loc_params,
                }
            });
            if effective_ttl.applied_ms > 0_u64 {
                raw["ttl"] = json!(effective_ttl.applied_ms);
            }
            let mut value = mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_at,
                &ralo.mode,
            )
            .await;
            if let Some(line) = inline_notice {
                value["ralo_bao_gio_xoa"] = json!({
                    "text": line,
                    "note_msg_id": Value::Null,
                    "job": Value::Null,
                });
            } else if need_followup
                && let Some(at) = ralo_at
                && value.get("ralo_auto_delete_status").and_then(Value::as_str) != Some("failed")
            {
                let note_text = format_followup_delete_notice(
                    &app.zalo.dir,
                    ralo_now as i64,
                    at as i64,
                );
                value["ralo_bao_gio_xoa"] = send_mobile_delete_time_note(
                    app,
                    &ingress,
                    kind,
                    &canonical,
                    tid,
                    wire_ttl,
                    effective_ttl.applied_ms,
                    at,
                    &ralo.mode,
                    note_text,
                )
                .await;
            }
            attach_effective_ttl_fields(&mut value, effective_ttl, is_group);
            Ok(value)
        }
        Err(e) => Err(mobile_upstream_error(e)),
    }
}

async fn mobile_sendcontact(app: &App, id: String, request: Request) -> Response {
    if !authenticated(app, request.headers()) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    let body = match body(request).await {
        Ok(v) => v,
        Err(e) => return e,
    };
    let kind = match kind(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let is_group = kind == "group";
    let contact_id = match text(&body, "contact_id") {
        Ok(v) => v.trim(),
        Err(e) => return e,
    };
    if contact_id.is_empty() {
        return bad("contact_id rong");
    }
    for key in ["name", "avatar", "qr_code_url", "oa_short_link", "g_contact_id"] {
        if let Err(e) = text(&body, key) {
            return e;
        }
    }
    let recall_after = match recall::parse_after(body.get("recall_after")) {
        Ok(v) => v,
        Err(e) => return bad(e),
    };
    let ralo = match parse_ralo_auto_delete_spec(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let ralo_now = crate::auth::now();
    let ralo_at: Option<f64> = if ralo.seconds > 0_u64 {
        Some(ralo_now + ralo.seconds as f64)
    } else {
        None
    };
    let ttl_arg = match explicit_ttl_given(&body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let (canonical, tid) = match resolve_mobile_target(app, is_group, &id) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let id_map = app.zalo.mobile.id_map();
    let wire_contact = id_map.wire_mobile_id(crate::mobile::id_map::IdKind::User, contact_id);
    if crate::mobile::id_map::is_pc_id(&wire_contact) {
        return error(StatusCode::CONFLICT, "chua_anh_xa_id_dien_thoai");
    }
    if !wire_contact.parse::<i64>().is_ok_and(|v| v > 0) {
        return bad("contact_id phai la so");
    }
    let canonical_contact = id_map.canonical_id(crate::mobile::id_map::IdKind::User, contact_id);
    let ingress = match app.zalo.mobile.configure_chat(&app.zalo.dir, app.zalo.hooks.clone()) {
        Ok(v) => v,
        Err(_) => return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap"),
    };
    let (wire_ttl, effective_ttl) =
        resolve_mobile_send_ttl(app, &ingress, is_group, &canonical, &id, ttl_arg);
    let name = text(&body, "name").unwrap_or("").trim();
    let avatar = text(&body, "avatar").unwrap_or("").trim();
    let qr = text(&body, "qr_code_url").unwrap_or("").trim();
    let oa = text(&body, "oa_short_link").unwrap_or("").trim();
    match app
        .zalo
        .mobile
        .send_contact(is_group, tid, &wire_contact, name, avatar, qr, oa, wire_ttl)
        .await
    {
        Ok((cid, ack)) => {
            let mid = if ack.global_msg_id > 0 && ack.global_msg_id != cid {
                ack.global_msg_id.to_string()
            } else {
                String::new()
            };
            let title = if name.is_empty() {
                canonical_contact.as_str()
            } else {
                name
            };
            let mut desc = json!({"qrCodeUrl": qr});
            if !oa.is_empty() {
                desc["oaShortLink"] = json!(oa);
            }
            let content = json!({
                "action": "recommened.user",
                "description": desc.to_string(),
                "params": &canonical_contact,
                "thumb": avatar,
                "title": title,
            });
            let mut raw = json!({
                "msgId": &mid,
                "cliMsgId": cid.to_string(),
                "uidFrom": ingress.own_uid(),
                "idTo": &canonical,
                "ts": cid,
                "msgType": "chat.recommended",
                "content": content,
            });
            if effective_ttl.applied_ms > 0_u64 {
                raw["ttl"] = json!(effective_ttl.applied_ms);
            }
            let mut value = mobile_record_with_recall(
                app,
                &ingress,
                kind,
                &canonical,
                raw,
                cid,
                &mid,
                ack.global_msg_id,
                recall_after,
                ralo_at,
                &ralo.mode,
            )
            .await;
            if ralo.notify_time
                && let Some(at) = ralo_at
                && value.get("ralo_auto_delete_status").and_then(Value::as_str) != Some("failed")
            {
                let note_text = format_followup_delete_notice(
                    &app.zalo.dir,
                    ralo_now as i64,
                    at as i64,
                );
                value["ralo_bao_gio_xoa"] = send_mobile_delete_time_note(
                    app,
                    &ingress,
                    kind,
                    &canonical,
                    tid,
                    wire_ttl,
                    effective_ttl.applied_ms,
                    at,
                    &ralo.mode,
                    note_text,
                )
                .await;
            }
            attach_effective_ttl_fields(&mut value, effective_ttl, is_group);
            send_json_response(value)
        }
        Err(e) => mobile_upstream_error(e),
    }
}

#[cfg(test)]
mod mobile_send_parity_tests {
    use std::{
        collections::{BTreeMap, VecDeque},
        sync::{Arc, Mutex},
    };

    use axum::{
        Json, Router,
        body::{Body, Bytes},
        extract::State,
        http::{HeaderMap, Uri, header},
        routing::{get, post},
    };
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::super::{
        mobile_test_harness::{
            FakeSocketReply, seed_mobile_account, session_with_fake_socket_and_http,
            spawn_fake_mobile_socket,
        },
        router,
        tests::{login_ok, send},
    };
    use crate::{
        mobile::crypto::aes_cbc_decrypt,
        test_support::{FakeZalo, Fixture},
    };

    fn read_u16_le(bytes: &[u8], pos: &mut usize) -> u16 {
        let val = u16::from_le_bytes(bytes[*pos..*pos + 2].try_into().unwrap());
        *pos += 2;
        val
    }

    fn read_i16_le(bytes: &[u8], pos: &mut usize) -> i16 {
        let val = i16::from_le_bytes(bytes[*pos..*pos + 2].try_into().unwrap());
        *pos += 2;
        val
    }

    fn read_i32_le(bytes: &[u8], pos: &mut usize) -> i32 {
        let val = i32::from_le_bytes(bytes[*pos..*pos + 4].try_into().unwrap());
        *pos += 4;
        val
    }

    fn read_i64_le(bytes: &[u8], pos: &mut usize) -> i64 {
        let val = i64::from_le_bytes(bytes[*pos..*pos + 8].try_into().unwrap());
        *pos += 8;
        val
    }

    struct ParsedTlvProps {
        tags: Vec<u8>,
        quote: Option<(i32, i64, i64, i64, i16, String, String, i64)>,
        ttl: Option<i64>,
        styles_json: Option<String>,
        mention_count: usize,
    }

    fn parse_tlv_props(bytes: &[u8], mut pos: usize, prop_count: u8) -> (ParsedTlvProps, usize) {
        let mut out = ParsedTlvProps {
            tags: Vec::new(),
            quote: None,
            ttl: None,
            styles_json: None,
            mention_count: 0,
        };
        for _ in 0..prop_count {
            let tag = bytes[pos];
            pos += 1;
            out.tags.push(tag);
            match tag {
                2 => {
                    let owner = read_i32_le(bytes, &mut pos);
                    let cli = read_i64_le(bytes, &mut pos);
                    let gmi = read_i64_le(bytes, &mut pos);
                    let ts = read_i64_le(bytes, &mut pos);
                    let wire_mt = read_i16_le(bytes, &mut pos);
                    let qmsg_len = read_u16_le(bytes, &mut pos) as usize;
                    let qmsg = String::from_utf8(bytes[pos..pos + qmsg_len].to_vec()).unwrap();
                    pos += qmsg_len;
                    let att_len = read_u16_le(bytes, &mut pos) as usize;
                    let att = String::from_utf8(bytes[pos..pos + att_len].to_vec()).unwrap();
                    pos += att_len;
                    let qttl = read_i64_le(bytes, &mut pos);
                    out.quote = Some((owner, cli, gmi, ts, wire_mt, qmsg, att, qttl));
                }
                5 => {
                    let _kind = read_i32_le(bytes, &mut pos);
                    let len = read_i32_le(bytes, &mut pos) as usize;
                    pos += len;
                }
                7 => {
                    pos += 1 + 8 + 4;
                    let len = read_i32_le(bytes, &mut pos) as usize;
                    pos += len;
                }
                8 => {
                    out.ttl = Some(read_i64_le(bytes, &mut pos));
                }
                11 => {
                    let count = read_u16_le(bytes, &mut pos) as usize;
                    out.mention_count = count;
                    for _ in 0..count {
                        let mtype = bytes[pos] as i8;
                        pos += 5;
                        if mtype == 0 {
                            pos += 4;
                        }
                    }
                }
                15 => {
                    let len = read_i32_le(bytes, &mut pos) as usize;
                    let s = String::from_utf8(bytes[pos..pos + len].to_vec()).unwrap();
                    pos += len;
                    out.styles_json = Some(s);
                }
                other => panic!("unexpected TLV tag {other}"),
            }
        }
        (out, pos)
    }

    async fn multipart_send(
        app: &Router,
        cookie: &str,
        path: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &str, &[u8])],
    ) -> (u16, Value) {
        let mut data = Vec::new();
        for (k, v) in fields {
            data.extend_from_slice(
                format!("--parity\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                    .as_bytes(),
            );
        }
        for (field, name, mime, bytes) in files {
            data.extend_from_slice(
                format!(
                    "--parity\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n"
                )
                .as_bytes(),
            );
            data.extend_from_slice(bytes);
            data.extend_from_slice(b"\r\n");
        }
        data.extend_from_slice(b"--parity--\r\n");
        let req = axum::http::Request::builder()
            .method("POST")
            .uri(path)
            .header(header::COOKIE, cookie)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=parity")
            .body(Body::from(data))
            .unwrap();
        let response = app.clone().oneshot(req).await.unwrap();
        let code = response.status().as_u16();
        let raw = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (code, serde_json::from_slice(&raw).unwrap())
    }

    #[derive(Default)]
    struct MockUploadState {
        base_url: String,
        config_queries: Vec<BTreeMap<String, String>>,
        responses: VecDeque<Value>,
    }

    async fn spawn_mock_upload(responses: Vec<Value>) -> (FakeZalo, Arc<Mutex<MockUploadState>>, String) {
        let state = Arc::new(Mutex::new(MockUploadState {
            responses: VecDeque::from(responses),
            ..Default::default()
        }));

        async fn handle_config(
            State(st): State<Arc<Mutex<MockUploadState>>>,
            uri: Uri,
        ) -> Json<Value> {
            let q: BTreeMap<String, String> = uri
                .query()
                .and_then(|qs| reqwest::Url::parse(&format!("http://local.invalid/?{qs}")).ok())
                .map(|u| {
                    u.query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect()
                })
                .unwrap_or_default();
            let base_url = {
                let mut g = st.lock().unwrap();
                g.config_queries.push(q);
                g.base_url.clone()
            };
            Json(json!({
                "error_code": 0,
                "data": { "listUrls": [format!("{base_url}/upload")] }
            }))
        }

        async fn handle_upload(
            State(st): State<Arc<Mutex<MockUploadState>>>,
            _headers: HeaderMap,
            _body: Bytes,
        ) -> Json<Value> {
            let payload = st
                .lock()
                .unwrap()
                .responses
                .pop_front()
                .unwrap_or_else(|| json!({}));
            Json(payload)
        }

        let app_router = Router::new()
            .route("/upload-config", get(handle_config))
            .route("/upload", post(handle_upload))
            .with_state(Arc::clone(&state));
        let fake = FakeZalo::spawn(app_router).await;
        let base_url = format!("http://{}", fake.addr);
        state.lock().unwrap().base_url = base_url.clone();
        let cfg_url = format!("{base_url}/upload-config");
        (fake, state, cfg_url)
    }

    #[tokio::test]
    async fn mobile_send_supports_quote_styles_emoji_ttl_recall_and_rejects_1to1_mentions() {
        let root = Fixture::new();
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        let crypt_key = session.crypt_key.clone();
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        // 1. 1-1 mentions must return 501 khong_ap_dung_dien_thoai naming 1-1
        let (c_m, _, r_m) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            r#"{"message":"@An chao","mentions":[{"uid":"42","name":"An"}]}"#,
        )
        .await;
        assert_eq!(c_m, 501, "{r_m}");
        assert_eq!(r_m["error"], "khong_ap_dung_dien_thoai");
        assert_eq!(r_m["action"], "mentions_1to1");
        assert!(r_m["message"].as_str().unwrap().contains("1-1"));

        // 2. 1-1 quote + markdown + emoji + ttl + recall_after
        let (c1, _, r1) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "**Xin** chao",
                "format": "markdown",
                "emoji": "ok",
                "ttl": 30000,
                "recall_after": 60,
                "quote": {
                    "msg_id": "9001",
                    "owner_id": "42",
                    "cli_msg_id": "8001",
                    "ts": 1730538722000_i64,
                    "msg": "Tin goc"
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c1, 200, "{r1}");
        assert!(r1["recall_at"].as_f64().unwrap() > 0.0);
        assert_eq!(r1["message"]["reply_to"]["text"], "Tin goc");
        assert_eq!(r1["message"]["reply_to"]["global_msg_id"], "9001");
        assert_eq!(r1["message"]["ttl"], 30000);
        assert!(r1["message"]["raw"]["propertyExt"].as_str().is_some());

        // 3. 1-1 explicit styles
        let (c2, _, r2) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Chao ban",
                "styles": [{"start": 0, "len": 4, "st": "b"}]
            })
            .to_string(),
        )
        .await;
        assert_eq!(c2, 200, "{r2}");

        // 4. 1-1 zalo_emoji
        let (c3, _, r3) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            r#"{"message":"Hay qua","zalo_emoji":"like"}"#,
        )
        .await;
        assert_eq!(c3, 200, "{r3}");
        assert_eq!(r3["message"]["text"], "/-strong Hay qua");

        // 5. Group quote + style + mentions + ttl + recall_after
        let (c4, _, r4) = send(
            &app,
            "POST",
            "/api/thread/900/send",
            &cookie,
            json!({
                "type": "group",
                "message": "@An xem nhe",
                "mentions": [{"uid": "55", "name": "An"}],
                "style": {"bold": "on"},
                "ttl": 15000,
                "recall_after": 60,
                "quote": {
                    "msgId": "9002",
                    "ownerId": "55",
                    "cliMsgId": "8002",
                    "ts": 1730538723000_i64,
                    "msg": "Tin nhom"
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c4, 200, "{r4}");
        assert!(r4["recall_at"].as_f64().unwrap() > 0.0);
        assert_eq!(r4["message"]["reply_to"]["global_msg_id"], "9002");
        assert_eq!(r4["message"]["mentions"][0]["uid"], "55");
        assert!(r4["message"]["ttl"].is_null(), "{r4}");
        assert_eq!(r4["ttl_ap_dung_ms"], 0_u64, "{r4}");
        assert_eq!(
            r4["ttl_canh_bao"],
            json!({"xin_ms": 15000_u64, "ap_dung_ms": 0_u64, "ly_do": "nhom"}),
            "{r4}"
        );
        assert!(r4["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r4}");

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 4);

        // Verify 1-1 frame 0 (quote + ttl + styles + emoji)
        let f0 = &recorded[0];
        assert_eq!((f0.cmd, f0.sub_cmd, f0.destination, f0.destination_type), (113, 41, 42, 3));
        assert_eq!(&f0.body[..2], &41_i16.to_le_bytes());
        let (props0, after0) = parse_tlv_props(&f0.body, 3, f0.body[2]);
        assert!(props0.tags.contains(&2));
        assert!(props0.tags.contains(&8));
        assert!(props0.tags.contains(&15));
        assert_eq!(props0.quote.as_ref().unwrap().2, 9001);
        assert_eq!(props0.quote.as_ref().unwrap().5, "Tin goc");
        assert_eq!(props0.ttl, Some(30_000));
        let st0: Value = serde_json::from_str(props0.styles_json.as_deref().unwrap()).unwrap();
        assert!(!st0["styles"].as_array().unwrap().is_empty());
        assert_eq!(f0.body[after0], 1);
        let iv0: [u8; 16] = f0.body[after0 + 1..after0 + 17].try_into().unwrap();
        let ct0_len = u16::from_le_bytes(f0.body[after0 + 17..after0 + 19].try_into().unwrap()) as usize;
        let pt0 = aes_cbc_decrypt(&crypt_key, &iv0, &f0.body[after0 + 19..after0 + 19 + ct0_len]).unwrap();
        assert_eq!(String::from_utf8(pt0).unwrap(), "✅ Xin chao");

        // Verify 1-1 frame 1 (explicit styles)
        let f1 = &recorded[1];
        let (props1, _) = parse_tlv_props(&f1.body, 3, f1.body[2]);
        assert!(props1.tags.contains(&15));
        let st1: Value = serde_json::from_str(props1.styles_json.as_deref().unwrap()).unwrap();
        assert_eq!(st1["styles"][0]["st"], "b");

        // Verify 1-1 frame 2 (zalo_emoji)
        let f2 = &recorded[2];
        let (_props2, after2) = parse_tlv_props(&f2.body, 3, f2.body[2]);
        let iv2: [u8; 16] = f2.body[after2 + 1..after2 + 17].try_into().unwrap();
        let ct2_len = u16::from_le_bytes(f2.body[after2 + 17..after2 + 19].try_into().unwrap()) as usize;
        let pt2 = aes_cbc_decrypt(&crypt_key, &iv2, &f2.body[after2 + 19..after2 + 19 + ct2_len]).unwrap();
        assert_eq!(String::from_utf8(pt2).unwrap(), "/-strong Hay qua");

        // Verify group frame 3 (Tag 2 + Tag 11 + Tag 8 + Tag 15)
        let f3 = &recorded[3];
        assert_eq!((f3.cmd, f3.sub_cmd, f3.destination, f3.destination_type), (207, 1, 900, 4));
        assert_eq!(&f3.body[..2], &1_i16.to_le_bytes());
        let (props3, after3) = parse_tlv_props(&f3.body, 3, f3.body[2]);
        assert_eq!(props3.tags, vec![11, 2, 8, 15]);
        assert_eq!(props3.quote.as_ref().unwrap().2, 9002);
        assert_eq!(props3.mention_count, 1);
        assert_eq!(props3.ttl, Some(15_000));
        assert_eq!(&f3.body[after3..], b"@An xem nhe");

        let recall_raw = std::fs::read_to_string(root.0.join("recall_queue.json")).unwrap();
        let recall_items: Value = serde_json::from_str(&recall_raw).unwrap();
        assert_eq!(recall_items.as_array().unwrap().len(), 2);

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_sendfile_video_and_sendvoice_support_recall() {
        let root = Fixture::new();
        let (_fake_http, up_state, cfg_url) = spawn_mock_upload(vec![
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.zdn.vn/clip.mp4",
                    "thumbUrl": "https://cdn.zdn.vn/poster.jpg"
                }
            }),
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.zdn.vn/voice.aac",
                    "m4aUrl": "https://cdn.zdn.vn/voice.m4a"
                }
            }),
        ])
        .await;
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let mut session = session_with_fake_socket_and_http(100, port, None, &[]);
        session.service_hosts.insert("upload_config".into(), cfg_url);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let thumb_jpg = b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9";
        let (c_vid, r_vid) = multipart_send(
            &app,
            &cookie,
            "/api/thread/42/sendfile",
            &[
                ("kind", "video"),
                ("width", "1280"),
                ("height", "720"),
                ("duration", "4500"),
                ("desc", "Clip thu"),
                ("recall_after", "60"),
            ],
            &[
                ("file", "clip.mp4", "video/mp4", b"fake-mp4-data".as_slice()),
                ("thumb", "poster.jpg", "image/jpeg", thumb_jpg.as_slice()),
            ],
        )
        .await;
        assert_eq!(c_vid, 200, "{r_vid}");
        assert_eq!(r_vid["message"]["kind"], "video");
        assert!(r_vid["recall_at"].as_f64().unwrap() > 0.0);

        let aac_bytes = STANDARD
            .decode(include_str!("../../tests/contract/voice-aac.b64").trim())
            .unwrap();
        let (c_voice, r_voice) = multipart_send(
            &app,
            &cookie,
            "/api/thread/42/sendvoice",
            &[("recall_after", "60")],
            &[("file", "voice.aac", "audio/aac", &aac_bytes)],
        )
        .await;
        assert_eq!(c_voice, 200, "{r_voice}");
        assert_eq!(r_voice["message"]["kind"], "voice");
        assert!(r_voice["recall_at"].as_f64().unwrap() > 0.0);

        {
            let g = up_state.lock().unwrap();
            assert_eq!(g.config_queries.len(), 2);
            assert_eq!(g.config_queries[0].get("uploadFeature").map(String::as_str), Some("2"));
            assert_eq!(g.config_queries[1].get("uploadFeature").map(String::as_str), Some("2"));
        }

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd), (113, 44));
        let vid_wire = String::from_utf8_lossy(&recorded[0].body);
        assert!(vid_wire.contains("chat.video.msg"));
        assert!(vid_wire.contains(r#""video_width":1280"#));
        assert!(vid_wire.contains(r#""video_height":720"#));
        assert!(vid_wire.contains(r#""duration":4500"#));
        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd), (113, 31));

        let recall_raw = std::fs::read_to_string(root.0.join("recall_queue.json")).unwrap();
        let recall_items: Value = serde_json::from_str(&recall_raw).unwrap();
        assert_eq!(recall_items.as_array().unwrap().len(), 2);

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_sendlink_and_sendcontact_parity_and_recall() {
        let root = Fixture::new();
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (c_lnk, _, r_lnk) = send(
            &app,
            "POST",
            "/api/thread/42/sendlink",
            &cookie,
            json!({
                "link": "example.com/news",
                "title": "Tin nong",
                "desc": "Mo ta",
                "thumbnail": "https://cdn.example/t.jpg",
                "message": "Xem ngay",
                "ttl": 10000,
                "recall_after": 60
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_lnk, 200, "{r_lnk}");
        assert!(r_lnk["recall_at"].as_f64().unwrap() > 0.0);
        assert_eq!(r_lnk["message"]["file_url"], "https://example.com/news");
        assert_eq!(r_lnk["message"]["ttl"], 10000);

        let (c_cnt, _, r_cnt) = send(
            &app,
            "POST",
            "/api/thread/900/sendcontact",
            &cookie,
            json!({
                "type": "group",
                "contact_id": "200002",
                "name": "Nguyen Van A",
                "avatar": "https://ava.zdn.vn/a.jpg",
                "qr_code_url": "https://qr.zdn.vn/u/200002",
                "oa_short_link": "https://zalo.me/nva",
                "ttl": 5000,
                "recall_after": 60
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_cnt, 200, "{r_cnt}");
        assert!(r_cnt["recall_at"].as_f64().unwrap() > 0.0);
        assert!(r_cnt["message"]["ttl"].is_null(), "{r_cnt}");
        assert_eq!(r_cnt["ttl_ap_dung_ms"], 0_u64, "{r_cnt}");
        assert_eq!(
            r_cnt["ttl_canh_bao"],
            json!({"xin_ms": 5000_u64, "ap_dung_ms": 0_u64, "ly_do": "nhom"}),
            "{r_cnt}"
        );
        assert!(
            r_cnt["warning"].as_str().is_some_and(|s| !s.is_empty()),
            "{r_cnt}"
        );
        assert_eq!(r_cnt["message"]["raw"]["content"]["action"], "recommened.user");
        assert_eq!(r_cnt["message"]["raw"]["content"]["params"], "200002");
        let cnt_desc: Value = serde_json::from_str(
            r_cnt["message"]["raw"]["content"]["description"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(cnt_desc["qrCodeUrl"], "https://qr.zdn.vn/u/200002");
        assert_eq!(cnt_desc["oaShortLink"], "https://zalo.me/nva");

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!((recorded[0].cmd, recorded[0].sub_cmd, recorded[0].destination, recorded[0].destination_type), (113, 38, 42, 3));
        let lnk_wire = String::from_utf8_lossy(&recorded[0].body);
        assert!(lnk_wire.contains("recommened.link"));
        assert!(lnk_wire.contains("https://example.com/news"));
        assert!(lnk_wire.contains("Tin nong"));

        assert_eq!((recorded[1].cmd, recorded[1].sub_cmd, recorded[1].destination, recorded[1].destination_type), (207, 38, 900, 4));
        let cnt_wire = String::from_utf8_lossy(&recorded[1].body);
        assert!(cnt_wire.contains("recommened.user"));
        assert!(cnt_wire.contains("Nguyen Van A"));
        assert!(cnt_wire.contains("200002"));
        assert!(cnt_wire.contains("qrCodeUrl"));
        assert!(cnt_wire.contains("oaShortLink"));

        let recall_raw = std::fs::read_to_string(root.0.join("recall_queue.json")).unwrap();
        let recall_items: Value = serde_json::from_str(&recall_raw).unwrap();
        assert_eq!(recall_items.as_array().unwrap().len(), 2);

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_send_quote_high_uid_qmsg_ttl_and_object_content() {
        let high_uid = 3_000_000_000_u32;
        let parsed = super::ParsedMobileQuote {
            owner_id: high_uid as i32,
            cli_msg_id: 8101,
            global_msg_id: 9101,
            ts_ms: 1_730_538_724_000_i64,
            qmsg_type: "webchat".to_owned(),
            wire_mt: 1,
            qmsg: "Tin goc".to_owned(),
            attach_json: String::new(),
            qmsg_ttl: 0,
        };
        assert_eq!(parsed.raw_json()["ownerId"], "3000000000");

        let root = Fixture::new();
        let replies = vec![FakeSocketReply::send_ack()];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (c_neg, _, r_neg) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Tra loi loi ttl",
                "quote": {
                    "msg_id": "9102",
                    "owner_id": "3000000000",
                    "cli_msg_id": "8102",
                    "ts": 1_730_538_724_000_i64,
                    "msg": "Tin goc",
                    "qmsg_ttl": -1
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_neg, 400, "{r_neg}");
        assert_eq!(r_neg["error"], "qmsg_ttl khong hop le");

        let (c_bad_type, _, r_bad_type) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Tra loi sai kieu qmsg_ttl",
                "quote": {
                    "msg_id": "9103",
                    "owner_id": "3000000000",
                    "cli_msg_id": "8103",
                    "ts": 1_730_538_724_000_i64,
                    "msg": "Tin goc",
                    "qmsg_ttl": "abc"
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_bad_type, 400, "{r_bad_type}");
        assert_eq!(r_bad_type["error"], "qmsg_ttl khong hop le");

        let (c_ok, _, r_ok) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "Tra loi anh",
                "tu_xoa_sau": "90s",
                "quote": {
                    "msg_id": "9104",
                    "owner_id": "3000000000",
                    "cli_msg_id": "8104",
                    "ts": 1_730_538_724_000_i64,
                    "msg_type": "chat.photo",
                    "content": {
                        "href": "https://cdn.example/1.jpg",
                        "thumb": "https://cdn.example/t.jpg"
                    }
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_ok, 200, "{r_ok}");
        assert_eq!(r_ok["message"]["raw"]["quote"]["ownerId"], "3000000000");
        assert_eq!(r_ok["message"]["reply_to"]["owner"], "3000000000");
        assert_eq!(r_ok["message"]["ttl"], 90_000);

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        let (props, _) = parse_tlv_props(&recorded[0].body, 3, recorded[0].body[2]);
        assert_eq!(props.ttl, Some(90_000));
        let q = props.quote.as_ref().unwrap();
        assert_eq!(q.0, high_uid as i32);
        assert_eq!(q.7, 0);
        let att: Value = serde_json::from_str(&q.6).unwrap();
        assert_eq!(att["href"], "https://cdn.example/1.jpg");
        assert_eq!(att["thumb"], "https://cdn.example/t.jpg");

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_send_text_and_file_schedule_auto_delete_when_store_write_fails() {
        let root = Fixture::new();
        let (_fake_http, _up_state, cfg_url) = spawn_mock_upload(vec![json!({
            "error_code": 0,
            "data": {
                "normalUrl": "https://cdn.zdn.vn/clip.mp4",
                "thumbUrl": "https://cdn.zdn.vn/poster.jpg"
            }
        })])
        .await;
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let mut session = session_with_fake_socket_and_http(100, port, None, &[]);
        session.service_hosts.insert("upload_config".into(), cfg_url);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (c_ok, _, r_ok) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({"message": "mobile binhthuong"}).to_string(),
        )
        .await;
        assert_eq!(c_ok, 200, "{r_ok}");
        assert_eq!(r_ok["ok"], true, "{r_ok}");

        {
            let conn = rusqlite::Connection::open(root.0.join("messages.db")).unwrap();
            conn.execute(
                "CREATE TRIGGER fail_messages_insert BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
                [],
            )
            .unwrap();
        }

        let (c_txt, _, r_txt) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "mobile text loi kho",
                "ralo_tu_xoa_sau": "60s",
                "ralo_che_do": "thu_hoi"
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_txt, 503, "{r_txt}");
        assert_eq!(r_txt["ok"], false, "{r_txt}");
        assert_eq!(r_txt["sent"], true, "{r_txt}");
        assert_eq!(r_txt["error"], super::STORAGE_FAILED_CODE, "{r_txt}");
        assert_eq!(r_txt["status"], super::STORAGE_FAILED_CODE, "{r_txt}");
        assert_eq!(r_txt["storage_status"], "failed", "{r_txt}");
        assert!(
            r_txt["storage_error"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{r_txt}"
        );
        assert_eq!(r_txt["ralo_auto_delete_status"], "scheduled", "{r_txt}");
        assert_eq!(r_txt["ralo_auto_delete"]["status"], "pending", "{r_txt}");
        assert_eq!(r_txt["ralo_auto_delete"]["mode"], "thu_hoi", "{r_txt}");
        assert_eq!(r_txt["ralo_auto_delete"]["thread_id"], "42", "{r_txt}");
        assert_eq!(
            r_txt["ralo_auto_delete"]["message"]["client_id"],
            r_txt["data"]["cliMsgId"],
            "{r_txt}"
        );

        let thumb_jpg =
            b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00\xff\xd9";
        let (c_vid, r_vid) = multipart_send(
            &app,
            &cookie,
            "/api/thread/42/sendfile",
            &[
                ("kind", "video"),
                ("width", "1280"),
                ("height", "720"),
                ("duration", "4500"),
                ("desc", "Clip loi kho"),
                ("ralo_tu_xoa_sau", "60s"),
                ("ralo_che_do", "thu_hoi"),
            ],
            &[
                ("file", "clip.mp4", "video/mp4", b"fake-mp4-data".as_slice()),
                ("thumb", "poster.jpg", "image/jpeg", thumb_jpg.as_slice()),
            ],
        )
        .await;
        assert_eq!(c_vid, 503, "{r_vid}");
        assert_eq!(r_vid["ok"], false, "{r_vid}");
        assert_eq!(r_vid["sent"], true, "{r_vid}");
        assert_eq!(r_vid["error"], super::STORAGE_FAILED_CODE, "{r_vid}");
        assert_eq!(r_vid["status"], super::STORAGE_FAILED_CODE, "{r_vid}");
        assert_eq!(r_vid["storage_status"], "failed", "{r_vid}");
        assert!(
            r_vid["storage_error"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{r_vid}"
        );
        assert_eq!(r_vid["ralo_auto_delete_status"], "scheduled", "{r_vid}");
        assert_eq!(r_vid["ralo_auto_delete"]["status"], "pending", "{r_vid}");
        assert_eq!(r_vid["ralo_auto_delete"]["mode"], "thu_hoi", "{r_vid}");
        assert_eq!(r_vid["ralo_auto_delete"]["thread_id"], "42", "{r_vid}");
        assert_eq!(r_vid["ralo_auto_delete"]["message"]["kind"], "video", "{r_vid}");
        assert_eq!(
            r_vid["ralo_auto_delete"]["message"]["client_id"],
            r_vid["data"]["cliMsgId"],
            "{r_vid}"
        );

        let (c_list, _, list) = send(&app, "GET", "/api/auto-delete", &cookie, "").await;
        assert_eq!(c_list, 200, "{list}");
        assert_eq!(list["jobs"].as_array().unwrap().len(), 2, "{list}");

        let ad_path = root.0.join("auto_delete.json");
        if ad_path.exists() {
            std::fs::remove_file(&ad_path).unwrap();
        }
        std::fs::create_dir_all(&ad_path).unwrap();

        let (c_both, _, r_both) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({
                "message": "mobile loi ca hai",
                "ralo_tu_xoa_sau": "60s"
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_both, 503, "{r_both}");
        assert_eq!(r_both["ok"], false, "{r_both}");
        assert_eq!(r_both["sent"], true, "{r_both}");
        assert_eq!(r_both["error"], super::RALO_SCHEDULE_FAILED_CODE, "{r_both}");
        assert_eq!(r_both["storage_status"], "failed", "{r_both}");
        assert!(
            r_both["storage_error"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{r_both}"
        );
        assert_eq!(r_both["ralo_auto_delete_status"], "failed", "{r_both}");
        assert!(
            r_both["ralo_auto_delete_error"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{r_both}"
        );
        assert!(
            r_both["warning"]
                .as_str()
                .is_some_and(|s| s.contains("kho") && s.contains("lịch")),
            "{r_both}"
        );

        assert_eq!(fake_sock.recorded.lock().unwrap().len(), 4);
        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn mobile_ralo_bao_gio_xoa_text_photo_album_noop_and_note_error() {
        let root = Fixture::new();
        let (_fake_http, _up_state, cfg_url) = spawn_mock_upload(vec![
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.example/p0.jpg",
                    "thumbUrl": "https://cdn.example/p0_t.jpg"
                }
            }),
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.example/a0.jpg",
                    "thumbUrl": "https://cdn.example/a0_t.jpg"
                }
            }),
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.example/a1.jpg",
                    "thumbUrl": "https://cdn.example/a1_t.jpg"
                }
            }),
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.example/a2.jpg",
                    "thumbUrl": "https://cdn.example/a2_t.jpg"
                }
            }),
        ])
        .await;
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::RawAck {
                ret_code: 1_i32,
                msg_type: 4_i8,
                body: Vec::new(),
            },
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100_i32, replies).await;
        let mut session = session_with_fake_socket_and_http(100_i64, port, None, &[]);
        let crypt_key = session.crypt_key.clone();
        session.service_hosts.insert("upload_config".into(), cfg_url);
        seed_mobile_account(&root, session);
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        // 1. Noop: bật ralo_bao_gio_xoa nhưng không hẹn ralo_tu_xoa_sau
        let (c_noop, _, r_noop) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({"message": "Tin noop", "ralo_bao_gio_xoa": true}).to_string(),
        )
        .await;
        assert_eq!(c_noop, 200_u16, "{r_noop}");
        assert!(r_noop.get("ralo_auto_delete").is_none(), "{r_noop}");
        assert!(r_noop.get("ralo_bao_gio_xoa").is_none(), "{r_noop}");

        // 2. Tin chữ nhóm khác ngày (30h => có dd/MM)
        let (c_txt, _, r_txt) = send(
            &app,
            "POST",
            "/api/thread/900/send",
            &cookie,
            json!({
                "type": "group",
                "message": "Tin nhom 30h",
                "ralo_tu_xoa_sau": "30h",
                "ralo_bao_gio_xoa": true
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_txt, 200_u16, "{r_txt}");
        assert_eq!(r_txt["ralo_auto_delete"]["mode"], "auto");
        let txt_line = r_txt["ralo_bao_gio_xoa"]["text"]
            .as_str()
            .expect("ralo_bao_gio_xoa.text");
        let txt_stamp = txt_line
            .strip_prefix("🕒 Tự xoá lúc ")
            .expect("tiền tố dòng giờ nội tuyến");
        assert!(txt_stamp.contains('/'), "30h phải có dd/MM: {txt_line}");
        assert!(r_txt["ralo_bao_gio_xoa"]["note_msg_id"].is_null());
        assert!(r_txt["ralo_bao_gio_xoa"]["job"].is_null());

        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(640_u32.to_be_bytes());
        png.extend(360_u32.to_be_bytes());

        // 3. Ảnh nhóm không chú thích => gửi kèm tin báo theo sau cùng `at` và `mode`
        let (c_pic, r_pic) = multipart_send(
            &app,
            &cookie,
            "/api/thread/900/sendfile",
            &[
                ("kind", "photo"),
                ("type", "group"),
                ("ralo_tu_xoa_sau", "45s"),
                ("ralo_che_do", "hai_phia"),
                ("ralo_bao_gio_xoa", "true"),
            ],
            &[("file", "anh.png", "image/png", &png)],
        )
        .await;
        assert_eq!(c_pic, 200_u16, "{r_pic}");
        assert_eq!(r_pic["ralo_auto_delete"]["mode"], "hai_phia");
        let pic_note = &r_pic["ralo_bao_gio_xoa"];
        let pic_note_text = pic_note["text"].as_str().unwrap();
        assert!(pic_note_text.starts_with("🕒 Tin trên tự xoá lúc "), "{pic_note}");
        assert!(pic_note["note_msg_id"].as_str().is_some_and(|s| !s.is_empty()), "{pic_note}");
        assert_eq!(pic_note["job"]["mode"], "hai_phia");
        assert_eq!(pic_note["job"]["strategy_preview"]["strategy"], "xoa_moi_nguoi");
        assert_eq!(pic_note["job"]["at"], r_pic["ralo_auto_delete"]["at"]);

        // 4. Album 3 ảnh nhóm => 4 khung socket (3 ảnh + 1 tin báo sau ảnh cuối)
        let frames_before_album = fake_sock.recorded.lock().unwrap().len();
        let mut album_last_resp = Value::Null;
        for idx in 0_u64..3_u64 {
            let idx_str = idx.to_string();
            let (ca, ra) = multipart_send(
                &app,
                &cookie,
                "/api/thread/900/sendfile",
                &[
                    ("kind", "photo"),
                    ("type", "group"),
                    ("groupLayoutId", "998877"),
                    ("totalItemInGroup", "3"),
                    ("isGroupLayout", "1"),
                    ("idInGroup", &idx_str),
                    ("ralo_tu_xoa_sau", "60s"),
                    ("ralo_che_do", "thu_hoi"),
                    ("ralo_bao_gio_xoa", "1"),
                ],
                &[("file", "alb.png", "image/png", &png)],
            )
            .await;
            assert_eq!(ca, 200_u16, "idx={idx} resp={ra}");
            assert_eq!(ra["ralo_auto_delete"]["mode"], "thu_hoi");
            if idx < 2_u64 {
                assert!(ra.get("ralo_bao_gio_xoa").is_none(), "idx={idx} resp={ra}");
            } else {
                album_last_resp = ra;
            }
        }
        let frames_after_album = fake_sock.recorded.lock().unwrap().len();
        assert_eq!(frames_after_album - frames_before_album, 4_usize);
        assert!(
            album_last_resp["ralo_bao_gio_xoa"]["text"]
                .as_str()
                .unwrap()
                .starts_with("🕒 Tin trên tự xoá lúc ")
        );
        assert!(
            album_last_resp["ralo_bao_gio_xoa"]["note_msg_id"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        assert_eq!(album_last_resp["ralo_bao_gio_xoa"]["job"]["mode"], "thu_hoi");
        assert_eq!(
            album_last_resp["ralo_bao_gio_xoa"]["job"]["at"],
            album_last_resp["ralo_auto_delete"]["at"]
        );

        // 5. Lỗi gửi tin báo trên mobile_sendcontact => phản hồi chính vẫn 200 và giữ ralo_auto_delete
        let (c_cnt, _, r_cnt) = send(
            &app,
            "POST",
            "/api/thread/900/sendcontact",
            &cookie,
            json!({
                "type": "group",
                "contact_id": "200002",
                "name": "Ban B",
                "ralo_tu_xoa_sau": "45s",
                "ralo_bao_gio_xoa": true
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_cnt, 200_u16, "{r_cnt}");
        assert_eq!(r_cnt["ralo_auto_delete"]["status"], "pending");
        assert!(
            r_cnt["ralo_bao_gio_xoa"]["text"]
                .as_str()
                .unwrap()
                .starts_with("🕒 Tin trên tự xoá lúc ")
        );
        assert!(r_cnt["ralo_bao_gio_xoa"]["note_msg_id"].is_null());
        assert!(r_cnt["ralo_bao_gio_xoa"]["job"].is_null());
        assert!(
            r_cnt["ralo_bao_gio_xoa"]["error"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 10_usize);

        let f0 = &recorded[0];
        let (_p0, after0) = parse_tlv_props(&f0.body, 3_usize, f0.body[2]);
        let iv0: [u8; 16] = f0.body[after0 + 1_usize..after0 + 17_usize].try_into().unwrap();
        let ct0_len = u16::from_le_bytes(
            f0.body[after0 + 17_usize..after0 + 19_usize]
                .try_into()
                .unwrap(),
        ) as usize;
        let pt0 = aes_cbc_decrypt(&crypt_key, &iv0, &f0.body[after0 + 19_usize..after0 + 19_usize + ct0_len]).unwrap();
        assert_eq!(String::from_utf8(pt0).unwrap(), "Tin noop");

        let f1 = &recorded[1];
        assert_eq!((f1.cmd, f1.sub_cmd, f1.destination, f1.destination_type), (201_i16, 1_i8, 900_i32, 4_i8));
        assert_eq!(
            String::from_utf8(f1.body.clone()).unwrap(),
            format!("Tin nhom 30h\n{txt_line}")
        );

        let f3 = &recorded[3];
        assert_eq!((f3.cmd, f3.sub_cmd, f3.destination, f3.destination_type), (201_i16, 1_i8, 900_i32, 4_i8));
        assert_eq!(String::from_utf8(f3.body.clone()).unwrap(), pic_note_text);

        let f7 = &recorded[7];
        assert_eq!((f7.cmd, f7.sub_cmd, f7.destination, f7.destination_type), (201_i16, 1_i8, 900_i32, 4_i8));
        assert_eq!(
            String::from_utf8(f7.body.clone()).unwrap(),
            album_last_resp["ralo_bao_gio_xoa"]["text"].as_str().unwrap()
        );

        fake_sock.peer.abort();
    }

    #[test]
    fn ttl_may_chu_ham_thuan_ma_tran_day_du() {
        let requests = [
            (0_u64, false),
            (0_u64, true),
            (30_000_u64, true),
            (86_400_000_u64, true),
        ];
        let conv_ttls = [0_u64, 86_400_000_u64, 604_800_000_u64];
        for via_phone in [false, true] {
            for is_group in [false, true] {
                for &(req_ms, req_given) in &requests {
                    for &conv_ttl in &conv_ttls {
                        let out = super::effective_server_ttl(
                            via_phone,
                            is_group,
                            (req_ms, req_given),
                            conv_ttl,
                        );
                        if via_phone && !is_group {
                            let want = if req_given || req_ms > 0_u64 {
                                req_ms
                            } else {
                                conv_ttl
                            };
                            assert_eq!(
                                out,
                                super::EffectiveTtl {
                                    applied_ms: want,
                                    ignored_request_ms: None,
                                },
                                "via_phone={via_phone} is_group={is_group} req=({req_ms},{req_given}) conv={conv_ttl}"
                            );
                        } else {
                            let want_ignored = if req_ms > 0_u64 && req_ms != conv_ttl {
                                Some(req_ms)
                            } else {
                                None
                            };
                            assert_eq!(
                                out,
                                super::EffectiveTtl {
                                    applied_ms: conv_ttl,
                                    ignored_request_ms: want_ignored,
                                },
                                "via_phone={via_phone} is_group={is_group} req=({req_ms},{req_given}) conv={conv_ttl}"
                            );
                        }
                    }
                }
            }
        }

        let mut resp = json!({
            "ok": false,
            "sent": true,
            "warning": "Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo: test",
        });
        super::attach_effective_ttl_fields(
            &mut resp,
            super::EffectiveTtl {
                applied_ms: 86_400_000_u64,
                ignored_request_ms: Some(30_000_u64),
            },
            true,
        );
        assert_eq!(resp["ttl_ap_dung_ms"], 86_400_000_u64);
        assert_eq!(
            resp["ttl_canh_bao"],
            json!({"xin_ms": 30_000_u64, "ap_dung_ms": 86_400_000_u64, "ly_do": "nhom"})
        );
        let warn = resp["warning"].as_str().unwrap();
        assert!(warn.starts_with("Đã gửi tin, nhưng chưa đặt được lịch tự xoá Ralo: test "));
        assert!(warn.contains("30000 ms"));
    }

    #[tokio::test]
    async fn ttl_may_chu_dt_1to1_giu_han_xin_ke_thua_va_tat_ro() {
        let root = Fixture::new();
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        seed_mobile_account(&root, session);
        crate::store::Store::open(&root.0, "100")
            .unwrap()
            .set_conversation_ttl("user", "43", 604_800_000_i64, 1_730_538_900.0)
            .unwrap();
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (c1, _, r1) = send(
            &app,
            "POST",
            "/api/thread/42/send",
            &cookie,
            json!({"message": "dm tat xin 30s", "ttl": 30_000_u64}).to_string(),
        )
        .await;
        assert_eq!(c1, 200_u16, "{r1}");
        assert_eq!(r1["message"]["ttl"], 30_000_u64, "{r1}");
        assert_eq!(r1["ttl_ap_dung_ms"], 30_000_u64, "{r1}");
        assert!(r1["ttl_canh_bao"].is_null(), "{r1}");
        assert!(r1["warning"].is_null(), "{r1}");

        let (c2, _, r2) = send(
            &app,
            "POST",
            "/api/thread/43/send",
            &cookie,
            json!({"message": "dm 7d xin 60s", "ttl": 60_000_u64}).to_string(),
        )
        .await;
        assert_eq!(c2, 200_u16, "{r2}");
        assert_eq!(r2["message"]["ttl"], 60_000_u64, "{r2}");
        assert_eq!(r2["ttl_ap_dung_ms"], 60_000_u64, "{r2}");
        assert!(r2["ttl_canh_bao"].is_null(), "{r2}");

        let (c3, _, r3) = send(
            &app,
            "POST",
            "/api/thread/43/send",
            &cookie,
            json!({"message": "dm 7d khong xin"}).to_string(),
        )
        .await;
        assert_eq!(c3, 200_u16, "{r3}");
        assert_eq!(r3["message"]["ttl"], 604_800_000_u64, "{r3}");
        assert_eq!(r3["ttl_ap_dung_ms"], 604_800_000_u64, "{r3}");
        assert!(r3["ttl_canh_bao"].is_null(), "{r3}");

        let (c4, _, r4) = send(
            &app,
            "POST",
            "/api/thread/43/send",
            &cookie,
            json!({"message": "dm 7d xin tat ro", "ttl": 0_u64}).to_string(),
        )
        .await;
        assert_eq!(c4, 200_u16, "{r4}");
        assert!(r4["message"]["ttl"].is_null(), "{r4}");
        assert_eq!(r4["ttl_ap_dung_ms"], 0_u64, "{r4}");
        assert!(r4["ttl_canh_bao"].is_null(), "{r4}");

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn ttl_may_chu_dt_nhom_ap_han_nhom_va_canh_bao() {
        let root = Fixture::new();
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        seed_mobile_account(&root, session);
        crate::store::Store::open(&root.0, "100")
            .unwrap()
            .set_conversation_ttl("group", "901", 86_400_000_i64, 1_730_538_900.0)
            .unwrap();
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (c1, _, r1) = send(
            &app,
            "POST",
            "/api/thread/900/send",
            &cookie,
            json!({"type": "group", "message": "nhom tat xin 30s", "ttl": 30_000_u64}).to_string(),
        )
        .await;
        assert_eq!(c1, 200_u16, "{r1}");
        assert!(r1["message"]["ttl"].is_null(), "{r1}");
        assert_eq!(r1["ttl_ap_dung_ms"], 0_u64, "{r1}");
        assert_eq!(
            r1["ttl_canh_bao"],
            json!({"xin_ms": 30_000_u64, "ap_dung_ms": 0_u64, "ly_do": "nhom"}),
            "{r1}"
        );
        assert!(r1["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r1}");

        let (c2, _, r2) = send(
            &app,
            "POST",
            "/api/thread/901/send",
            &cookie,
            json!({"type": "group", "message": "nhom 1d xin 30s", "ttl": 30_000_u64}).to_string(),
        )
        .await;
        assert_eq!(c2, 200_u16, "{r2}");
        assert_eq!(r2["message"]["ttl"], 86_400_000_u64, "{r2}");
        assert_eq!(r2["ttl_ap_dung_ms"], 86_400_000_u64, "{r2}");
        assert_eq!(
            r2["ttl_canh_bao"],
            json!({"xin_ms": 30_000_u64, "ap_dung_ms": 86_400_000_u64, "ly_do": "nhom"}),
            "{r2}"
        );
        assert!(r2["warning"].as_str().is_some_and(|s| !s.is_empty()), "{r2}");

        let (c3, _, r3) = send(
            &app,
            "POST",
            "/api/thread/901/send",
            &cookie,
            json!({"type": "group", "message": "nhom 1d xin dung 1d", "ttl": 86_400_000_u64}).to_string(),
        )
        .await;
        assert_eq!(c3, 200_u16, "{r3}");
        assert_eq!(r3["message"]["ttl"], 86_400_000_u64, "{r3}");
        assert_eq!(r3["ttl_ap_dung_ms"], 86_400_000_u64, "{r3}");
        assert!(r3["ttl_canh_bao"].is_null(), "{r3}");
        assert!(r3["warning"].is_null(), "{r3}");

        let (c4, _, r4) = send(
            &app,
            "POST",
            "/api/thread/901/send",
            &cookie,
            json!({"type": "group", "message": "nhom 1d khong xin"}).to_string(),
        )
        .await;
        assert_eq!(c4, 200_u16, "{r4}");
        assert_eq!(r4["message"]["ttl"], 86_400_000_u64, "{r4}");
        assert_eq!(r4["ttl_ap_dung_ms"], 86_400_000_u64, "{r4}");
        assert!(r4["ttl_canh_bao"].is_null(), "{r4}");
        assert!(r4["warning"].is_null(), "{r4}");

        let recorded = fake_sock.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 4_usize);
        let (props1, _) = parse_tlv_props(&recorded[1].body, 3, recorded[1].body[2]);
        assert_eq!(props1.ttl, Some(30_000_i64));

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn ttl_may_chu_dt_nhom_anh_tep_link_nhac_ten_quote() {
        let root = Fixture::new();
        let (_fake_http, _up_state, cfg_url) = spawn_mock_upload(vec![
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.example/nhom-anh.png",
                    "thumbUrl": "https://cdn.example/nhom-anh-t.jpg"
                }
            }),
            json!({
                "error_code": 0,
                "data": {
                    "normalUrl": "https://cdn.example/nhom-tep.txt"
                }
            }),
        ])
        .await;
        let replies = vec![
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
            FakeSocketReply::send_ack(),
        ];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let mut session = session_with_fake_socket_and_http(100, port, None, &[]);
        session.service_hosts.insert("upload_config".into(), cfg_url);
        seed_mobile_account(&root, session);
        crate::store::Store::open(&root.0, "100")
            .unwrap()
            .set_conversation_ttl("group", "901", 86_400_000_i64, 1_730_538_900.0)
            .unwrap();
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let want_warn = json!({"xin_ms": 30_000_u64, "ap_dung_ms": 86_400_000_u64, "ly_do": "nhom"});

        let (c_m, _, r_m) = send(
            &app,
            "POST",
            "/api/thread/901/send",
            &cookie,
            json!({
                "type": "group",
                "message": "@An xem",
                "mentions": [{"uid": "55", "name": "An"}],
                "ttl": 30_000_u64
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_m, 200_u16, "{r_m}");
        assert_eq!(r_m["message"]["ttl"], 86_400_000_u64, "{r_m}");
        assert_eq!(r_m["ttl_canh_bao"], want_warn, "{r_m}");

        let (c_q, _, r_q) = send(
            &app,
            "POST",
            "/api/thread/901/send",
            &cookie,
            json!({
                "type": "group",
                "message": "tra loi nhom",
                "ttl": 30_000_u64,
                "quote": {
                    "msg_id": "9002",
                    "owner_id": "55",
                    "cli_msg_id": "8002",
                    "ts": 1_730_538_723_000_i64,
                    "msg": "Tin goc"
                }
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_q, 200_u16, "{r_q}");
        assert_eq!(r_q["message"]["ttl"], 86_400_000_u64, "{r_q}");
        assert_eq!(r_q["ttl_canh_bao"], want_warn, "{r_q}");

        let (c_l, _, r_l) = send(
            &app,
            "POST",
            "/api/thread/901/sendlink",
            &cookie,
            json!({
                "type": "group",
                "link": "https://example.com/news",
                "ttl": 30_000_u64
            })
            .to_string(),
        )
        .await;
        assert_eq!(c_l, 200_u16, "{r_l}");
        assert_eq!(r_l["message"]["ttl"], 86_400_000_u64, "{r_l}");
        assert_eq!(r_l["ttl_canh_bao"], want_warn, "{r_l}");

        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x02\0\0\0\x02";
        let (c_p, r_p) = multipart_send(
            &app,
            &cookie,
            "/api/thread/901/sendfile",
            &[("type", "group"), ("kind", "photo"), ("ttl", "30000")],
            &[("file", "nhom.png", "image/png", png.as_slice())],
        )
        .await;
        assert_eq!(c_p, 200_u16, "{r_p}");
        assert_eq!(r_p["message"]["ttl"], 86_400_000_u64, "{r_p}");
        assert_eq!(r_p["ttl_canh_bao"], want_warn, "{r_p}");

        let (c_f, r_f) = multipart_send(
            &app,
            &cookie,
            "/api/thread/901/sendfile",
            &[("type", "group"), ("kind", "file"), ("ttl", "30000")],
            &[("file", "doc.txt", "text/plain", b"noi dung tep".as_slice())],
        )
        .await;
        assert_eq!(c_f, 200_u16, "{r_f}");
        assert_eq!(r_f["message"]["ttl"], 86_400_000_u64, "{r_f}");
        assert_eq!(r_f["ttl_canh_bao"], want_warn, "{r_f}");

        fake_sock.peer.abort();
    }

    #[tokio::test]
    async fn ttl_may_chu_tin_nhom_xin_30s_khong_bi_an_sau_2_phut() {
        let root = Fixture::new();
        let replies = vec![FakeSocketReply::send_ack()];
        let (port, fake_sock) = spawn_fake_mobile_socket(100, replies).await;
        let session = session_with_fake_socket_and_http(100, port, None, &[]);
        seed_mobile_account(&root, session);
        crate::store::Store::open(&root.0, "100")
            .unwrap()
            .set_conversation_ttl("group", "901", 86_400_000_i64, 1_730_538_900.0)
            .unwrap();
        let app = router(root.config(&[("ZALO_PC_WS", "0")]).unwrap());
        let cookie = login_ok(&app).await;

        let (code, _, res) = send(
            &app,
            "POST",
            "/api/thread/901/send",
            &cookie,
            json!({"type": "group", "message": "tin nhom 30s", "ttl": 30_000_u64}).to_string(),
        )
        .await;
        assert_eq!(code, 200_u16, "{res}");
        assert_eq!(res["message"]["ttl"], 86_400_000_u64, "{res}");
        let sent_secs = res["message"]["time"].as_f64().unwrap();
        assert!(
            !crate::store::is_zalo_ttl_expired(&res["message"], sent_secs + 120.0_f64),
            "tin nhom theo han 1 ngay khong duoc an sau 2 phut: {res}"
        );
        let mut buggy_msg = res["message"].clone();
        buggy_msg["ttl"] = json!(30_000_u64);
        buggy_msg["raw"]["ttl"] = json!(30_000_u64);
        assert!(crate::store::is_zalo_ttl_expired(&buggy_msg, sent_secs + 120.0_f64));

        let old_secs = crate::auth::now() - 120.0_f64;
        crate::store::Store::open(&root.0, "100")
            .unwrap()
            .record(
                "group",
                "901",
                &json!({
                    "id": "901-old-2m",
                    "client_id": "901-old-2m",
                    "sender_id": "100",
                    "sender_name": "Tôi",
                    "text": "tin nhom 2 phut truoc",
                    "time": old_secs,
                    "kind": "text",
                    "direction": "out",
                    "is_self": true,
                    "ttl": res["ttl_ap_dung_ms"],
                    "raw": {
                        "msgId": "901-old-2m",
                        "cliMsgId": "901-old-2m",
                        "uidFrom": "100",
                        "idTo": "901",
                        "ts": (old_secs * 1000.0_f64) as i64,
                        "ttl": res["ttl_ap_dung_ms"],
                    }
                }),
            )
            .unwrap();

        let (hc, _, hist) = send(
            &app,
            "GET",
            "/api/thread/901/history?type=group",
            &cookie,
            "",
        )
        .await;
        assert_eq!(hc, 200_u16, "{hist}");
        let msgs = hist["messages"].as_array().unwrap();
        assert!(
            msgs.iter().any(|m| m["text"] == "tin nhom 30s"),
            "thieu tin moi: {hist}"
        );
        assert!(
            msgs.iter().any(|m| m["id"] == "901-old-2m"),
            "tin nhom 2 phut truoc khong duoc bi an: {hist}"
        );

        fake_sock.peer.abort();
    }
}

#[cfg(test)]
mod ralo_delete_time_tests {
    use serde_json::{Value, json};

    use super::{
        format_delete_time_with_offset, is_album_non_last, parse_ralo_auto_delete_spec,
        parse_ralo_bao_gio_xoa, parse_tz_env_offset_min,
    };

    #[test]
    fn parse_ralo_bao_gio_xoa_accepts_bool_one_and_strings() {
        assert!(!parse_ralo_bao_gio_xoa(&json!({})));
        assert!(!parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": Value::Null})));
        assert!(!parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": false})));
        assert!(!parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": 0_i64})));
        assert!(!parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": 2_i64})));
        assert!(!parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": "false"})));
        assert!(!parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": "0"})));

        assert!(parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": true})));
        assert!(parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": 1_i64})));
        assert!(parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": 1_u64})));
        assert!(parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": "true"})));
        assert!(parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": " TRUE "})));
        assert!(parse_ralo_bao_gio_xoa(&json!({"ralo_bao_gio_xoa": " 1 "})));
    }

    #[test]
    fn parse_ralo_auto_delete_requires_positive_duration_for_notify_time() {
        let noop = parse_ralo_auto_delete_spec(&json!({"ralo_bao_gio_xoa": true})).unwrap();
        assert_eq!(noop.seconds, 0_u64);
        assert_eq!(noop.mode, "auto");
        assert!(!noop.notify_time);

        let zero = parse_ralo_auto_delete_spec(&json!({"ralo_tu_xoa_sau": 0_u64, "ralo_bao_gio_xoa": true})).unwrap();
        assert_eq!(zero.seconds, 0_u64);
        assert!(!zero.notify_time);

        let active = parse_ralo_auto_delete_spec(&json!({
            "ralo_tu_xoa_sau": "45s",
            "ralo_che_do": "phia_toi",
            "ralo_bao_gio_xoa": "1"
        }))
        .unwrap();
        assert_eq!(active.seconds, 45_u64);
        assert_eq!(active.mode, "phia_toi");
        assert!(active.notify_time);

        assert!(parse_ralo_auto_delete_spec(&json!({"ralo_tu_xoa_sau": "bad", "ralo_bao_gio_xoa": true})).is_err());
        assert!(parse_ralo_auto_delete_spec(&json!({"ralo_tu_xoa_sau": "45s", "ralo_che_do": "sai", "ralo_bao_gio_xoa": true})).is_err());
    }

    #[test]
    fn parse_tz_env_offset_min_handles_names_and_offsets() {
        for name in ["UTC", "GMT", "Etc/UTC", "Etc/GMT", "Z", "UTC0", "GMT0"] {
            assert_eq!(parse_tz_env_offset_min(name), Some(0_i32), "{name}");
        }
        for name in [
            "Asia/Ho_Chi_Minh",
            "Asia/Saigon",
            "Asia/Bangkok",
            "Asia/Jakarta",
            "Asia/Phnom_Penh",
            "Asia/Vientiane",
        ] {
            assert_eq!(parse_tz_env_offset_min(name), Some(420_i32), "{name}");
        }
        for name in [
            "Asia/Singapore",
            "Asia/Shanghai",
            "Asia/Hong_Kong",
            "Asia/Taipei",
            "Asia/Manila",
        ] {
            assert_eq!(parse_tz_env_offset_min(name), Some(480_i32), "{name}");
        }
        for name in ["Asia/Tokyo", "Asia/Seoul"] {
            assert_eq!(parse_tz_env_offset_min(name), Some(540_i32), "{name}");
        }

        assert_eq!(parse_tz_env_offset_min("+07:00"), Some(420_i32));
        assert_eq!(parse_tz_env_offset_min("+7"), Some(420_i32));
        assert_eq!(parse_tz_env_offset_min("UTC+7"), Some(420_i32));
        assert_eq!(parse_tz_env_offset_min("GMT+07:00"), Some(420_i32));
        assert_eq!(parse_tz_env_offset_min("-05:30"), Some(-330_i32));
        assert_eq!(parse_tz_env_offset_min("UTC-5"), Some(-300_i32));
        assert_eq!(parse_tz_env_offset_min("-12:00"), Some(-720_i32));
        assert_eq!(parse_tz_env_offset_min("+14:00"), Some(840_i32));

        for bad in ["", "Invalid/Zone", "+15", "+14:01", "-12:01", "+07:60", "+07:5"] {
            assert_eq!(parse_tz_env_offset_min(bad), None, "{bad}");
        }
    }

    #[test]
    fn format_delete_time_with_offset_handles_same_day_midnight_new_year_and_timezones() {
        // 2026-05-10 03:15:00 UTC => 10:15:00 +07:00
        let ts_day = 1_778_382_900_i64;
        assert_eq!(format_delete_time_with_offset(ts_day, ts_day + 45_i64, 420_i32), "10:15");
        assert_eq!(format_delete_time_with_offset(ts_day, ts_day + 300_i64, 420_i32), "10:20");
        assert_eq!(format_delete_time_with_offset(ts_day, ts_day + 108_000_i64, 420_i32), "16:15 11/05");

        // 2026-05-10 16:50:00 UTC => 23:50:00 +07:00; +30m => 00:20 11/05
        let ts_midnight = 1_778_431_800_i64;
        assert_eq!(
            format_delete_time_with_offset(ts_midnight, ts_midnight + 1_800_i64, 420_i32),
            "00:20 11/05"
        );
        assert_eq!(
            format_delete_time_with_offset(ts_midnight, ts_midnight + 1_800_i64, 0_i32),
            "17:20"
        );
        assert_eq!(
            format_delete_time_with_offset(ts_midnight, ts_midnight + 1_800_i64, 540_i32),
            "02:20"
        );
        assert_eq!(
            format_delete_time_with_offset(ts_midnight, ts_midnight + 1_800_i64, -300_i32),
            "12:20"
        );

        // 2026-12-31 16:45:00 UTC => 23:45:00 +07:00; +30m => 00:15 01/01
        let ts_nye = 1_798_735_500_i64;
        assert_eq!(
            format_delete_time_with_offset(ts_nye, ts_nye + 1_800_i64, 420_i32),
            "00:15 01/01"
        );
        assert_eq!(
            format_delete_time_with_offset(ts_nye, ts_nye + 1_800_i64, 0_i32),
            "17:15"
        );
    }

    #[test]
    fn is_album_non_last_only_suppresses_non_last_photos() {
        assert!(!is_album_non_last(
            false,
            &json!({"groupLayoutId": "g1", "idInGroup": 0_u64, "totalItemInGroup": 3_u64})
        ));
        assert!(!is_album_non_last(true, &json!({})));
        assert!(is_album_non_last(
            true,
            &json!({"groupLayoutId": "g1", "idInGroup": 0_u64, "totalItemInGroup": 3_u64})
        ));
        assert!(is_album_non_last(
            true,
            &json!({"groupLayoutId": "g1", "idInGroup": 1_u64, "totalItemInGroup": 3_u64})
        ));
        assert!(!is_album_non_last(
            true,
            &json!({"groupLayoutId": "g1", "idInGroup": 2_u64, "totalItemInGroup": 3_u64})
        ));
    }
}
