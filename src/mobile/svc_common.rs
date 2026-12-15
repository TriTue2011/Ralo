//! Shared mobile service helpers: LE packet buffer (`p620`/`g620`), host resolution, HTTP Mode 1/2, and socket dispatchers.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use serde_json::{Value, json};

use crate::mobile::{
    constants::*,
    crypto::ChatElementFrame,
    login::MobileError,
    session::MobileSession,
    transport::BinaryCommand,
};

pub use crate::mobile::personal::{
    build_encrypted_post_request, build_signed_get_request, check_inner_code, http_get_signed,
    http_post_encrypted, resolve_setting_host, unwrap_mobile_envelope, unwrap_socket_value,
};

use super::{
    ActiveSocket, MobileRuntime, SocketCommandResponse, mark_session_expired_inner,
    try_refresh_session_key_set,
};

/// Little-Endian binary parameter builder matching Android `p620.e/f/g` and `g620.a/b/c`.
#[derive(Debug, Default, Clone)]
pub struct PacketBuf {
    buf: Vec<u8>,
}

impl PacketBuf {
    pub fn new() -> Self {
        Self { buf: Vec::new() }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    pub fn write_u8(&mut self, v: u8) -> &mut Self {
        self.buf.push(v);
        self
    }

    pub fn write_i8(&mut self, v: i8) -> &mut Self {
        self.buf.push(v as u8);
        self
    }

    pub fn write_bool_u8(&mut self, v: bool) -> &mut Self {
        self.buf.push(u8::from(v));
        self
    }

    pub fn write_i16(&mut self, v: i16) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn write_u16(&mut self, v: u16) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn write_i32(&mut self, v: i32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn write_u32(&mut self, v: u32) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn write_i64(&mut self, v: i64) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn write_u64(&mut self, v: u64) -> &mut Self {
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) -> &mut Self {
        self.buf.extend_from_slice(bytes);
        self
    }

    /// Standard 9-byte `g620.a` header (`g620.java:5-14`):
    /// `0_i16 LE + CLIENT_TYPE_IOS (2u8) + CLIENT_VERSION_IOS (i32 LE) + flag (u16 LE)`.
    pub fn write_g620_header(&mut self, flag: u16) -> &mut Self {
        self.write_i16(0)
            .write_u8(CLIENT_TYPE_IOS)
            .write_i32(CLIENT_VERSION_IOS)
            .write_u16(flag)
    }

    /// Length-prefixed UTF-8 string with `u16` LE length (`g620.b`, `g620.java:16-25`).
    pub fn write_str_u16(&mut self, s: &str) -> Result<&mut Self, MobileError> {
        let bytes = s.as_bytes();
        let len = u16::try_from(bytes.len()).map_err(|_| {
            MobileError::InvalidArgument(format!("Chuỗi quá dài ({} byte, tối đa 65535)", bytes.len()))
        })?;
        self.write_u16(len);
        if !bytes.is_empty() {
            self.write_bytes(bytes);
        }
        Ok(self)
    }

    /// Length-prefixed UTF-8 string with `i32` LE length (`p620.e(bytes.length)` + bytes).
    pub fn write_str_i32(&mut self, s: &str) -> Result<&mut Self, MobileError> {
        let bytes = s.as_bytes();
        let len = i32::try_from(bytes.len()).map_err(|_| {
            MobileError::InvalidArgument(format!("Chuỗi quá dài ({} byte)", bytes.len()))
        })?;
        self.write_i32(len);
        if !bytes.is_empty() {
            self.write_bytes(bytes);
        }
        Ok(self)
    }

    /// Null `TrackingSource` (`g620.c(out, null)`, `g620.java:27-32`): `0_u16 LE + 0_i32 LE`.
    pub fn write_empty_tracking(&mut self) -> &mut Self {
        self.write_u16(0).write_i32(0)
    }
}

/// Validates and trims a resolved host URL, rejecting forbidden Zalo Web (`*-wpa`) hosts.
pub fn validate_resolved_host(raw: String) -> Result<String, MobileError> {
    let trimmed = raw.trim().trim_end_matches('/').to_owned();
    if trimmed.is_empty() || is_forbidden_web_host(&trimmed) {
        return Err(MobileError::InvalidArgument(format!(
            "Host không hợp lệ hoặc bị chặn: {raw}"
        )));
    }
    Ok(trimmed)
}

/// Resolves the first valid non-forbidden host from `session.service_hosts` for `keys`, else `fallback`.
pub fn resolve_host_candidates(
    session: &MobileSession,
    keys: &[&str],
    fallback: &str,
) -> Result<String, MobileError> {
    if let Some(first) = session
        .resolved_service_hosts(keys, &[fallback])
        .into_iter()
        .next()
    {
        return Ok(first);
    }
    validate_resolved_host(fallback.to_owned())
}

/// Resolves a single `service_hosts` entry or falls back to `fallback` (rejecting forbidden web hosts).
pub fn resolve_service_host(
    session: &MobileSession,
    key: &str,
    fallback: &str,
) -> Result<String, MobileError> {
    resolve_host_candidates(session, &[key], fallback)
}

/// Resolves the Group API base URL (`session.group_api_host` / `service_hosts["group_api"]`, `d17.GROUP_API`).
pub fn resolve_group_api_host(session: &MobileSession) -> Result<String, MobileError> {
    let raw = session.resolved_service_host("group_api", &session.group_api_host);
    if !raw.trim().is_empty() && !is_forbidden_web_host(&raw) {
        return validate_resolved_host(raw);
    }
    resolve_host_candidates(session, &["group_api"], DEFAULT_GROUP_API_HOST)
}

/// Resolves `d17.FETCH_PREVIEW_MSG_OFFLINE_GROUP_API` (`fe_gr`, `https://fe-gr-chat.zalo.me`).
pub fn resolve_mfetch_host(session: &MobileSession) -> Result<String, MobileError> {
    let raw = session.resolved_service_host("fe_gr", &session.mfetch_host);
    validate_resolved_host(raw)
}

/// Resolves `d17.FETCH_OLD_MSG_MY_CLOUD_API` (`fe_mc`, `https://fe-mc.chat.zalo.me`).
pub fn resolve_femc_host(session: &MobileSession) -> Result<String, MobileError> {
    let raw = session.resolved_service_host("fe_mc", &session.femc_host);
    validate_resolved_host(raw)
}

/// Resolves `d17.CALENDAR_API_S` (`calendar_api_s`, `https://calendar.api.zaloapp.com`).
pub fn resolve_calendar_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_host_candidates(
        session,
        &["calendar_api_s", "calendar"],
        DEFAULT_CALENDAR_HOST,
    )
}

/// Resolves `d17.SUGGEST_STICKER` (`suggest_sticker` / `sticker`, `https://stickers.zaloapp.com`).
pub fn resolve_suggest_sticker_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_host_candidates(
        session,
        &["suggest_sticker", "sticker"],
        DEFAULT_SUGGEST_STICKER_HOST,
    )
}

/// Resolves `d17.STICKERS_DOWNLOAD` (`stickers_download`, `https://zalo-api.zadn.vn`).
pub fn resolve_stickers_download_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_host_candidates(
        session,
        &["stickers_download"],
        DEFAULT_STICKERS_DOWNLOAD_HOST,
    )
}

/// Resolves `d17.ZALO_CLOUD` (`zcloud`, `https://zcld.chat.zalo.me`).
pub fn resolve_zalo_cloud_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_host_candidates(session, &["zcloud"], DEFAULT_ZALO_CLOUD_HOST)
}

/// Resolves `d17.GOOGLE_TRANSLATION` (`google_translation`, `https://translation.googleapis.com`).
pub fn resolve_google_translation_host(session: &MobileSession) -> Result<String, MobileError> {
    resolve_host_candidates(
        session,
        &["google_translation"],
        DEFAULT_GOOGLE_TRANSLATION_HOST,
    )
}

fn http_get_status_error(status: reqwest::StatusCode, target: &str) -> MobileError {
    if crate::mobile::service_map::is_retryable_http_status(status) {
        MobileError::Transport(format!("HTTP GET {status} on {target}"))
    } else {
        MobileError::Server {
            code: i32::from(status.as_u16()),
            message: format!("HTTP GET {status} on {target}"),
        }
    }
}

/// Mode 1 signed GET with extra headers (e.g. `cloud-viewer-key` for ZCloud).
pub async fn http_get_signed_with_headers(
    client: &reqwest::Client,
    session: &MobileSession,
    base_url: &str,
    path: &str,
    extra_params: &BTreeMap<String, String>,
    extra_headers: &[(&str, &str)],
) -> Result<Value, MobileError> {
    let candidates = {
        let list = session.fallback_hosts_for_base(base_url);
        if list.is_empty() {
            vec![base_url.to_owned()]
        } else {
            list
        }
    };
    let mut last_err: Option<MobileError> = None;
    for candidate in &candidates {
        let now_ms = (crate::auth::now() * 1000.0) as i64;
        let (full_url, cookie) =
            build_signed_get_request(session, candidate, path, extra_params, now_ms)?;
        let mut req = client
            .get(&full_url)
            .header("Accept", "*/*")
            .header("User-Agent", UA_UX_HTTP)
            .header("Cookie", &cookie);
        for &(k, v) in extra_headers {
            req = req.header(k, v);
        }
        let attempt: Result<Value, MobileError> = async {
            let resp = req.send().await.map_err(|e| {
                let clean = e.without_url();
                if clean.is_timeout() {
                    MobileError::Timeout(format!("HTTP GET timeout on {path}: {clean}"))
                } else {
                    MobileError::Transport(format!("HTTP GET failed on {path}: {clean}"))
                }
            })?;
            let status = resp.status();
            let bytes = resp.bytes().await.map_err(|e| {
                let clean = e.without_url();
                if clean.is_timeout() {
                    MobileError::Timeout(format!("HTTP GET body timeout on {path}: {clean}"))
                } else {
                    MobileError::Transport(format!("HTTP GET body read failed on {path}: {clean}"))
                }
            })?;
            if status.as_u16() >= 400 {
                return Err(http_get_status_error(status, path));
            }
            unwrap_mobile_envelope(&bytes, Some(&session.zcid))
        }
        .await;
        match attempt {
            Ok(val) => return Ok(val),
            Err(err) if crate::mobile::service_map::is_retryable_host_error(&err) => {
                last_err = Some(err);
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| MobileError::Transport(format!("HTTP GET failed on {path}"))))
}

/// Plain HTTP GET returning raw response bytes (for public/CDN endpoints such as `zalo-api.zadn.vn`).
pub async fn http_get_raw_bytes(
    client: &reqwest::Client,
    url: &str,
) -> Result<Vec<u8>, MobileError> {
    if is_forbidden_web_host(url) {
        return Err(MobileError::InvalidArgument(format!("URL bị chặn: {url}")));
    }
    let resp = client
        .get(url)
        .header("Accept", "*/*")
        .header("User-Agent", UA_UX_HTTP)
        .send()
        .await
        .map_err(|e| {
            let clean = e.without_url();
            if clean.is_timeout() {
                MobileError::Timeout(format!("HTTP GET timeout on {url}: {clean}"))
            } else {
                MobileError::Transport(format!("HTTP GET failed on {url}: {clean}"))
            }
        })?;
    let status = resp.status();
    let bytes = resp.bytes().await.map_err(|e| {
        let clean = e.without_url();
        if clean.is_timeout() {
            MobileError::Timeout(format!("HTTP GET body timeout on {url}: {clean}"))
        } else {
            MobileError::Transport(format!("HTTP GET body read failed on {url}: {clean}"))
        }
    })?;
    if status.as_u16() >= 400 {
        return Err(http_get_status_error(status, url));
    }
    Ok(bytes.to_vec())
}

/// Plain HTTP GET returning decoded JSON (without mobile Mode 1 query signing).
pub async fn http_get_json_plain(
    client: &reqwest::Client,
    url: &str,
    params: &BTreeMap<String, String>,
) -> Result<Value, MobileError> {
    if is_forbidden_web_host(url) {
        return Err(MobileError::InvalidArgument(format!("URL bị chặn: {url}")));
    }
    let parsed = reqwest::Url::parse_with_params(url, params.iter())
        .map_err(|e| MobileError::InvalidArgument(format!("URL không hợp lệ: {e}")))?;
    let bytes = http_get_raw_bytes(client, parsed.as_str()).await?;
    unwrap_mobile_envelope(&bytes, None)
}

fn json_ok_or_empty(val: Value) -> Value {
    if val.is_null() {
        json!({"ok": true})
    } else {
        val
    }
}

impl MobileRuntime {
    /// Sends a `BinaryCommand` and waits for a non-receipt JSON response (e.g. `msg_type == 1` with `destination`),
    /// handling `SessionExpired` and `ERR_INVALID_SESSION_KEY` keySet refresh identically to `send_socket_command_with_meta`.
    pub async fn send_binary_json_with_meta(
        &self,
        cmd: i16,
        sub_cmd: i8,
        msg_type: i8,
        destination: i32,
        destination_type: i8,
        client_id: i64,
        body: &[u8],
    ) -> Result<SocketCommandResponse, MobileError> {
        self.ensure_connected().await?;
        let ActiveSocket {
            session_gen: sock_gen,
            zcid: sock_zcid,
            sock,
        } = self
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::Transport("Socket chưa sẵn sàng".into()))?;

        let req = BinaryCommand {
            cmd,
            sub_cmd,
            msg_type,
            destination,
            destination_type,
            client_id,
            response_type: 0,
            body,
        };
        match sock
            .send_binary_json_command(req, Duration::from_secs(15))
            .await
        {
            Ok(value) => Ok(SocketCommandResponse {
                session_gen: sock_gen,
                zcid: sock_zcid,
                value: json_ok_or_empty(value),
            }),
            Err(MobileError::SessionExpired { code, message }) => {
                mark_session_expired_inner(&self.inner, code, &message, Some(sock_gen)).await;
                Err(MobileError::SessionExpired { code, message })
            }
            Err(MobileError::Server { code, message }) if code == ERR_INVALID_SESSION_KEY => {
                sock.close_with_reason("invalid_session_key");
                {
                    let mut sock_guard = self.inner.socket.lock().await;
                    let mut core = self.inner.core.lock().unwrap();
                    if sock_guard
                        .as_ref()
                        .is_some_and(|a| a.session_gen == sock_gen && Arc::ptr_eq(&a.sock, &sock))
                    {
                        *sock_guard = None;
                        if core.session_gen == sock_gen {
                            core.connected = false;
                        }
                    }
                }
                self.inner.record_socket_closed("invalid_session_key", &[]);
                if try_refresh_session_key_set(&self.inner, sock_gen)
                    .await
                    .is_ok()
                {
                    self.ensure_connected().await?;
                    let retry_active = {
                        let guard = self.inner.socket.lock().await;
                        guard
                            .as_ref()
                            .filter(|a| a.session_gen == sock_gen)
                            .cloned()
                    };
                    if let Some(ActiveSocket {
                        session_gen: retry_gen,
                        zcid: retry_zcid,
                        sock: retry_sock,
                    }) = retry_active
                    {
                        let retry_req = BinaryCommand {
                            cmd,
                            sub_cmd,
                            msg_type,
                            destination,
                            destination_type,
                            client_id,
                            response_type: 0,
                            body,
                        };
                        match retry_sock
                            .send_binary_json_command(retry_req, Duration::from_secs(15))
                            .await
                        {
                            Ok(value) => {
                                return Ok(SocketCommandResponse {
                                    session_gen: retry_gen,
                                    zcid: retry_zcid,
                                    value: json_ok_or_empty(value),
                                });
                            }
                            Err(MobileError::SessionExpired { code: c, message: m }) => {
                                mark_session_expired_inner(&self.inner, c, &m, Some(retry_gen))
                                    .await;
                                return Err(MobileError::SessionExpired {
                                    code: c,
                                    message: m,
                                });
                            }
                            Err(e) => return Err(e),
                        }
                    }
                }
                Err(MobileError::Server { code, message })
            }
            Err(e) => Err(e),
        }
    }

    /// Sends a single-attempt binary `ChatElementFrame` and checks `ret_code == 0`.
    /// Intended for idempotent-guarded chat sends (`quote_message`, `forward_message`, receipts).
    pub async fn send_checked_chat_frame(
        &self,
        cmd: i16,
        sub_cmd: i8,
        msg_type: i8,
        destination: i32,
        destination_type: i8,
        client_id: i64,
        response_type: i8,
        body: &[u8],
        reject_msg: &str,
    ) -> Result<ChatElementFrame, MobileError> {
        self.ensure_connected().await?;
        let active = self
            .inner
            .socket
            .lock()
            .await
            .clone()
            .ok_or_else(|| MobileError::Transport("Socket chưa sẵn sàng".into()))?;
        let (generation, _) = self
            .session_with_gen()
            .ok_or_else(|| MobileError::SafetyGate("Chưa đăng nhập phiên Điện thoại".into()))?;
        if generation != active.session_gen {
            return Err(MobileError::SafetyGate(
                "Phiên mobile đã thay đổi trước khi gửi".into(),
            ));
        }
        let ack = match active
            .sock
            .send_frame(
                BinaryCommand {
                    cmd,
                    sub_cmd,
                    msg_type,
                    destination,
                    destination_type,
                    client_id,
                    response_type,
                    body,
                },
                Duration::from_secs(15),
            )
            .await
        {
            Ok(frame) => frame,
            Err(e @ (MobileError::Server { .. } | MobileError::SessionExpired { .. })) => {
                return Err(e);
            }
            Err(_) => {
                return Err(MobileError::Transport(format!(
                    "chua_ro_da_gui client_id={client_id}"
                )));
            }
        };
        if ack.ret_code != 0 {
            return Err(MobileError::Server {
                code: ack.ret_code,
                message: reject_msg.to_owned(),
            });
        }
        Ok(ack)
    }
}
