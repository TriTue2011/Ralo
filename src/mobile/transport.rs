//! Encrypted UXChatSocket (`0x7d0`) TCP transport: pseudo-HTTP preamble, 0x08 AUTHEN, 0x04 AES-GCM framing, heartbeat, cmd 600 push routing, and reconnect circuit breaker.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpStream,
    sync::{Notify, mpsc, oneshot},
    task::JoinHandle,
};

use crate::mobile::{
    constants::*,
    crypto::{
        ChatElementFrame, SocketCrypto, pack_chat_element_frame, pack_socket_authen_frame,
        pack_socket_heartbeat_frame, unpack_chat_element_frame,
    },
    login::MobileError,
    redact::{MobileTrace, TraceEntry},
};

const MAX_HTTP_PREAMBLE_BYTES: usize = 16 * 1024;
const MAX_WIRE_FRAME_BYTES: usize = 1_048_576;
const OUTBOUND_QUEUE_CAP: usize = 64;
const PUSH_QUEUE_CAP: usize = 128;

pub const RECONNECT_BACKOFF_SECS: [u64; 4] = [2, 5, 15, 30];

#[derive(Clone, Debug)]
pub struct MobileSocketConfig {
    pub uid: i64,
    pub session_key: String,
    pub zcid: String,
    pub device_model: String,
    pub imei: String,
    pub key_set_id: String,
    pub key_set_value: String,
    pub previous_key_set_value: Option<String>,
    pub endpoints: Vec<(String, u16, String)>,
    pub heartbeat_interval: Duration,
    pub per_endpoint_timeout: Duration,
}

impl Default for MobileSocketConfig {
    fn default() -> Self {
        Self {
            uid: 0,
            session_key: String::new(),
            zcid: String::new(),
            device_model: "iP16Pro_@26.3.1_@NJ".to_owned(),
            imei: DEFAULT_IDFA.to_owned(),
            key_set_id: String::new(),
            key_set_value: String::new(),
            previous_key_set_value: None,
            endpoints: DEFAULT_VERIFIED_ENDPOINTS
                .iter()
                .map(|&(h, p, k)| (h.to_owned(), p, k.to_owned()))
                .collect(),
            heartbeat_interval: Duration::from_secs(18),
            per_endpoint_timeout: Duration::from_millis(3500),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TimelinePushRaw {
    pub body: Vec<u8>,
    pub seq_id: i32,
}

#[derive(Debug, Default, Clone)]
pub struct ReconnectSupervisor {
    attempt: usize,
    tripped: bool,
    trip_reason: Option<String>,
}

impl ReconnectSupervisor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_tripped(&self) -> bool {
        self.tripped
    }

    pub fn trip_reason(&self) -> Option<&str> {
        self.trip_reason.as_deref()
    }

    pub fn trip(&mut self, reason: impl Into<String>) {
        self.tripped = true;
        self.trip_reason = Some(reason.into());
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
        self.tripped = false;
        self.trip_reason = None;
    }

    pub fn on_connected(&mut self) {
        self.attempt = 0;
    }

    /// Evaluates whether reconnecting should continue after `err`. Returns `false` if circuit breaker trips.
    pub fn on_error(&mut self, err: &MobileError) -> bool {
        if err.is_terminal_auth_error() {
            self.trip(err.to_string());
            return false;
        }
        true
    }

    /// Returns the next exponential backoff duration (`2s, 5s, 15s, 30s`), or `None` if tripped.
    pub fn next_delay(&mut self) -> Option<Duration> {
        if self.tripped {
            return None;
        }
        let idx = self.attempt.min(RECONNECT_BACKOFF_SECS.len() - 1);
        let secs = RECONNECT_BACKOFF_SECS[idx];
        self.attempt = self.attempt.saturating_add(1);
        Some(Duration::from_secs(secs))
    }
}

/// Wire fields supplied by the operation, without guessing its JSON or binary envelope.
pub struct BinaryCommand<'a> {
    pub cmd: i16,
    pub sub_cmd: i8,
    pub msg_type: i8,
    pub destination: i32,
    pub destination_type: i8,
    pub client_id: i64,
    pub response_type: i8,
    pub body: &'a [u8],
}

struct WaiterEntry {
    id: u64,
    cmd: i16,
    seq_id: i32,
    response_type: Option<i8>,
    tx: oneshot::Sender<Result<ChatElementFrame, MobileError>>,
}

pub struct MobileSocket {
    src_id: i32,
    crypto: Arc<Mutex<SocketCrypto>>,
    outbound_tx: mpsc::Sender<Vec<u8>>,
    waiters: Arc<Mutex<Vec<WaiterEntry>>>,
    chat_pushes: Mutex<Option<mpsc::Receiver<ChatElementFrame>>>,
    voip_pushes: Mutex<Option<mpsc::Receiver<ChatElementFrame>>>,
    next_waiter_id: AtomicU64,
    seq_counter: AtomicI32,
    closed: Arc<AtomicBool>,
    close_notify: Arc<Notify>,
    close_reason: Arc<Mutex<Option<String>>>,
    trace: Option<Arc<MobileTrace>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

fn record_close_reason(slot: &Mutex<Option<String>>, reason: impl Into<String>) {
    let mut guard = slot.lock().unwrap();
    if guard.is_none() {
        *guard = Some(reason.into());
    }
}

struct WaiterDropGuard<'a> {
    socket: &'a MobileSocket,
    id: u64,
    armed: bool,
}

impl Drop for WaiterDropGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.socket.remove_waiter(self.id);
        }
    }
}

impl MobileSocket {
    pub async fn connect(
        config: MobileSocketConfig,
        trace: Option<Arc<MobileTrace>>,
    ) -> Result<(Self, mpsc::Receiver<TimelinePushRaw>), MobileError> {
        Self::connect_inner(config, trace, false).await
    }

    /// Enables binary chat dispatch from the first inbound frame. The caller must
    /// take and drain `take_chat_pushes()`; saturation closes without ACKing chat.
    pub async fn connect_with_chat(
        config: MobileSocketConfig,
        trace: Option<Arc<MobileTrace>>,
    ) -> Result<(Self, mpsc::Receiver<TimelinePushRaw>), MobileError> {
        Self::connect_inner(config, trace, true).await
    }

    async fn connect_inner(
        config: MobileSocketConfig,
        trace: Option<Arc<MobileTrace>>,
        chat_enabled: bool,
    ) -> Result<(Self, mpsc::Receiver<TimelinePushRaw>), MobileError> {
        if config.session_key.trim().is_empty() {
            return Err(MobileError::SafetyGate("Missing session_key for socket connect".into()));
        }
        if config.endpoints.is_empty() {
            return Err(MobileError::SafetyGate("No verified socket endpoints configured".into()));
        }

        let mut crypto = SocketCrypto::new(&config.key_set_id, &config.key_set_value)?;
        if let Some(ref prev_val) = config.previous_key_set_value {
            if !prev_val.trim().is_empty() && prev_val.trim() != config.key_set_value.trim() {
                let mut rotated = SocketCrypto::new(&config.key_set_id, prev_val)?;
                rotated.rotate_key_set(&config.key_set_id, &config.key_set_value)?;
                crypto = rotated;
            }
        }

        let src_id = config.uid as i32;
        let authen_ce = pack_socket_authen_frame(
            src_id,
            &config.session_key,
            &config.device_model,
            &config.imei,
            1,
        );

        let mut last_err = MobileError::Transport("Không thể kết nối máy chủ socket Zalo".into());
        // Lỗi của endpoint đã nối được TCP nói thật về phiên/giao thức; lỗi không nối được
        // (vd IPv6 «Network is unreachable» trên máy không có IPv6) không được đè lên nó.
        let mut reached_server = false;
        let mut closed_before_auth_ack = 0_usize;

        for (host, port, pub_key_b64) in &config.endpoints {
            let wire_authen = crypto.seal_authen_frame(&authen_ce, pub_key_b64)?;
            let attempt = tokio::time::timeout(
                config.per_endpoint_timeout,
                connect_and_authen_single(host, *port, pub_key_b64, &wire_authen, &crypto),
            )
            .await;

            match attempt {
                Ok(Ok((stream, leftover_buf, authen_resp))) => {
                    if let Some(ref tr) = trace {
                        tr.record(TraceEntry {
                            at_ms: now_ms(),
                            cmd: 1,
                            sub_cmd: authen_resp.sub_cmd,
                            req_bytes: wire_authen.len(),
                            resp_bytes: authen_resp.frame_size as usize,
                            error_code: authen_resp.ret_code,
                            elapsed_ms: 0,
                            ok: authen_resp.ret_code == 0,
                            note: format!("AUTHEN {host}:{port}"),
                        });
                    }
                    if authen_resp.ret_code == ERR_SESSION_EXPIRED
                        || authen_resp.ret_code == ERR_FEMC_INVALID_SESSION
                    {
                        return Err(MobileError::SessionExpired {
                            code: authen_resp.ret_code,
                            message: format!(
                                "Phiên Điện thoại đã hết hạn trên socket (retCode={})",
                                authen_resp.ret_code
                            ),
                        });
                    }
                    if authen_resp.ret_code != 0 {
                        return Err(MobileError::Server {
                            code: authen_resp.ret_code,
                            message: format!(
                                "Socket AUTHEN bị từ chối (retCode={})",
                                authen_resp.ret_code
                            ),
                        });
                    }

                    return Ok(Self::spawn_loops(
                        src_id,
                        stream,
                        leftover_buf,
                        crypto,
                        config.heartbeat_interval,
                        trace,
                        chat_enabled,
                    ));
                }
                Ok(Err((tcp_ready, clean_eof, err))) => {
                    if err.is_terminal_auth_error() || err.code() == Some(ERR_INVALID_SESSION_KEY) {
                        return Err(err);
                    }
                    if tcp_ready && clean_eof {
                        closed_before_auth_ack += 1;
                    }
                    if tcp_ready || !reached_server {
                        last_err = err;
                    }
                    reached_server |= tcp_ready;
                }
                Err(_) if !reached_server => {
                    last_err = MobileError::Timeout(format!(
                        "Quá thời gian kết nối socket {host}:{port}"
                    ));
                }
                Err(_) => {}
            }
        }

        if closed_before_auth_ack > 0 {
            return Err(MobileError::Server {
                code: ERR_INVALID_SESSION_KEY,
                message: "Máy chủ đóng kết nối ngay sau AUTHEN (keySet có thể đã hết hạn)".into(),
            });
        }
        Err(last_err)
    }

    fn spawn_loops(
        src_id: i32,
        stream: TcpStream,
        mut read_buf: Vec<u8>,
        crypto: SocketCrypto,
        heartbeat_interval: Duration,
        trace: Option<Arc<MobileTrace>>,
        chat_enabled: bool,
    ) -> (Self, mpsc::Receiver<TimelinePushRaw>) {
        let (mut read_half, mut write_half) = stream.into_split();
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<Vec<u8>>(OUTBOUND_QUEUE_CAP);
        let (push_tx, push_rx) = mpsc::channel::<TimelinePushRaw>(PUSH_QUEUE_CAP);

        let (chat_tx, chat_rx) = mpsc::channel::<ChatElementFrame>(PUSH_QUEUE_CAP);
        let (voip_tx, voip_rx) = mpsc::channel::<ChatElementFrame>(PUSH_QUEUE_CAP);
        let crypto_arc = Arc::new(Mutex::new(crypto));
        let waiters: Arc<Mutex<Vec<WaiterEntry>>> = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let close_notify = Arc::new(Notify::new());
        let close_reason: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let last_inbound_ms = Arc::new(AtomicU64::new(now_ms()));

        let reader_crypto = Arc::clone(&crypto_arc);
        let reader_waiters = Arc::clone(&waiters);
        let reader_closed = Arc::clone(&closed);
        let reader_close_notify = Arc::clone(&close_notify);
        let reader_close_reason = Arc::clone(&close_reason);
        let reader_last_in = Arc::clone(&last_inbound_ms);
        let reader_trace = trace.clone();

        let reader_handle = tokio::spawn(async move {
            let mut tmp = [0_u8; 16_384];
            loop {
                while let Some(wire_frame) = take_next_wire_frame(&mut read_buf) {
                    reader_last_in.store(now_ms(), Ordering::Release);
                    let opened = {
                        let c = reader_crypto.lock().unwrap();
                        c.open_data_frame(&wire_frame)
                    };
                    let reconstructed = match opened {
                        Ok(r) => r,
                        Err(_) => {
                            record_close_reason(&reader_close_reason, "aes_gcm_open_failed");
                            reader_closed.store(true, Ordering::Release);
                            reader_close_notify.notify_waiters();
                            fail_all_waiters(&reader_waiters, "AES-GCM open failed on inbound frame");
                            return;
                        }
                    };
                    let Ok(frame) = unpack_chat_element_frame(&reconstructed, SOCKET_KEY_DATA) else {
                        continue;
                    };

                    if let Some(ref tr) = reader_trace {
                        if frame.cmd != 2 {
                            tr.record(TraceEntry {
                                at_ms: now_ms(),
                                cmd: frame.cmd,
                                sub_cmd: frame.sub_cmd,
                                req_bytes: 0,
                                resp_bytes: wire_frame.len(),
                                error_code: frame.ret_code,
                                elapsed_ms: 0,
                                ok: frame.ret_code == 0,
                                note: format!("rx msgType={}", frame.msg_type),
                            });
                        }
                    }

                    if frame.cmd == 600 {
                        let _ = push_tx.try_send(TimelinePushRaw {
                            body: frame.decoded_body_data,
                            seq_id: frame.seq_id,
                        });
                        continue;
                    }

                    let matched_tx = {
                        let mut guard = reader_waiters.lock().unwrap();
                        let pos = response_waiter(&guard, &frame);
                        pos.map(|idx| guard.swap_remove(idx).tx)
                    };
                    if let Some(tx) = matched_tx {
                        let _ = tx.send(Ok(frame));
                    } else if frame.msg_type != 4
                        && crate::mobile::call::is_voip_push(frame.cmd)
                        && !(frame.cmd == 402 && frame.msg_type == 3 && frame.sub_cmd == 3)
                    {
                        let _ = voip_tx.try_send(frame);
                    } else if chat_enabled && frame.msg_type != 4 && is_chat_push(frame.cmd) {
                        // Never ACK here: the consumer must persist before acknowledging.
                        // Saturation closes the link so offline replay can recover the batch.
                        if chat_tx.try_send(frame).is_err() {
                            record_close_reason(&reader_close_reason, "chat_queue_unavailable");
                            reader_closed.store(true, Ordering::Release);
                            reader_close_notify.notify_waiters();
                            fail_all_waiters(&reader_waiters, "Chat ingress queue unavailable");
                            return;
                        }
                    }
                }

                if read_buf.len() >= 4 {
                    let declared = u32::from_le_bytes([read_buf[0], read_buf[1], read_buf[2], read_buf[3]]) as usize;
                    if declared < 51 || declared > MAX_WIRE_FRAME_BYTES {
                        record_close_reason(&reader_close_reason, "invalid_wire_frame_size");
                        break;
                    }
                }

                let notified = reader_close_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if reader_closed.load(Ordering::Acquire) {
                    break;
                }
                tokio::select! {
                    _ = &mut notified => break,
                    res = read_half.read(&mut tmp) => match res {
                        Ok(0) => {
                            record_close_reason(&reader_close_reason, "peer_eof");
                            break;
                        }
                        Err(e) => {
                            record_close_reason(&reader_close_reason, format!("read_error:{}", e.kind()));
                            break;
                        }
                        Ok(n) => read_buf.extend_from_slice(&tmp[..n]),
                    }
                }
            }
            record_close_reason(&reader_close_reason, "reader_closed");
            reader_closed.store(true, Ordering::Release);
            reader_close_notify.notify_waiters();
            fail_all_waiters(&reader_waiters, "Socket reader closed");
        });

        let writer_closed = Arc::clone(&closed);
        let writer_close_notify = Arc::clone(&close_notify);
        let writer_close_reason = Arc::clone(&close_reason);
        let writer_waiters = Arc::clone(&waiters);
        let writer_handle = tokio::spawn(async move {
            while let Some(wire) = outbound_rx.recv().await {
                if write_half.write_all(&wire).await.is_err() {
                    record_close_reason(&writer_close_reason, "write_error");
                    break;
                }
                if write_half.flush().await.is_err() {
                    record_close_reason(&writer_close_reason, "write_error");
                    break;
                }
            }
            record_close_reason(&writer_close_reason, "writer_closed");
            writer_closed.store(true, Ordering::Release);
            writer_close_notify.notify_waiters();
            fail_all_waiters(&writer_waiters, "Socket writer closed");
        });

        let hb_closed = Arc::clone(&closed);
        let hb_close_notify = Arc::clone(&close_notify);
        let hb_close_reason = Arc::clone(&close_reason);
        let hb_crypto = Arc::clone(&crypto_arc);
        let hb_tx = outbound_tx.clone();
        let hb_last_in = Arc::clone(&last_inbound_ms);
        let hb_waiters = Arc::clone(&waiters);
        let hb_seq = Arc::new(AtomicI32::new(100_000));
        let hb_handle = tokio::spawn(async move {
            if heartbeat_interval.is_zero() {
                return;
            }
            let idle_limit_ms = (heartbeat_interval.as_millis() as u64)
                .saturating_mul(5)
                .saturating_div(2)
                .max(45_000);
            let mut ticker = tokio::time::interval(heartbeat_interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                if hb_closed.load(Ordering::Acquire) {
                    break;
                }
                let elapsed = now_ms().saturating_sub(hb_last_in.load(Ordering::Acquire));
                if elapsed > idle_limit_ms {
                    record_close_reason(&hb_close_reason, "heartbeat_idle_timeout");
                    hb_closed.store(true, Ordering::Release);
                    hb_close_notify.notify_waiters();
                    fail_all_waiters(&hb_waiters, "Heartbeat idle timeout");
                    break;
                }
                let seq = hb_seq.fetch_add(1, Ordering::Relaxed);
                let counter = (crate::auth::now() as u64) as u32;
                let frame = pack_socket_heartbeat_frame(src_id, counter, seq);
                let sealed = {
                    let c = hb_crypto.lock().unwrap();
                    c.seal_data_frame(&frame)
                };
                if let Ok(wire) = sealed {
                    if hb_tx.try_send(wire).is_err() {
                        // Drop heartbeat if queue saturated; reader idle check handles dead links.
                    }
                }
            }
        });

        let socket = Self {
            src_id,
            crypto: crypto_arc,
            outbound_tx,
            waiters,
            chat_pushes: Mutex::new(chat_enabled.then_some(chat_rx)),
            voip_pushes: Mutex::new(Some(voip_rx)),
            next_waiter_id: AtomicU64::new(1),
            seq_counter: AtomicI32::new(2),
            closed,
            close_notify,
            close_reason,
            trace,
            tasks: Mutex::new(vec![reader_handle, writer_handle, hb_handle]),
        };
        (socket, push_rx)
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn rotate_key_set(&self, key_set_id: &str, key_set_value_b64: &str) -> Result<(), MobileError> {
        let mut guard = self.crypto.lock().unwrap();
        guard.rotate_key_set(key_set_id, key_set_value_b64)
    }

    pub async fn send_command(
        &self,
        cmd: i16,
        sub_cmd: i8,
        params: &[u8],
        timeout: Duration,
    ) -> Result<Value, MobileError> {
        let started = now_ms();
        let (resp, req_bytes) = self
            .send_request(cmd, sub_cmd, params, timeout, None, None)
            .await?;
        let result = if resp.decoded_body_data.is_empty() {
            Ok(json!({"ok": true, "ret_code": 0}))
        } else {
            serde_json::from_slice::<Value>(&resp.decoded_body_data).map_err(|e|
                MobileError::Transport(format!("Phản hồi JSON lệnh {cmd} không hợp lệ: {e}")))
        };
        if let Some(ref tr) = self.trace {
            let ec = result.as_ref().map(json_body_error_code).unwrap_or(-1);
            tr.record(TraceEntry { at_ms: started, cmd, sub_cmd, req_bytes,
                resp_bytes: resp.frame_size as usize, error_code: ec,
                elapsed_ms: now_ms().saturating_sub(started), ok: ec == 0,
                note: if result.is_err() { "invalid_json" } else if ec != 0 { "body_error" } else { "cmd" }.into() });
        }
        result
    }

    /// Binary response API. Exact nonzero sequence only; no JSON decoding, no retry.
    /// A receipt is transport confirmation; callers must validate business success themselves.
    pub async fn send_frame(
        &self, request: BinaryCommand<'_>, timeout: Duration,
    ) -> Result<ChatElementFrame, MobileError> {
        self.send_request(
            request.cmd,
            request.sub_cmd,
            request.body,
            timeout,
            Some(&request),
            Some(request.response_type),
        )
        .await
        .map(|(frame, _)| frame)
    }

    /// Sends a binary `ChatElement` command and waits for a non-receipt JSON response
    /// (`ZolaMessageActions.swift:67-104`). Empty `msg_type == 4` receipt ACKs never settle
    /// the waiter (`waiter_response_type: None`).
    pub async fn send_binary_json_command(
        &self,
        request: BinaryCommand<'_>,
        timeout: Duration,
    ) -> Result<Value, MobileError> {
        let started = now_ms();
        let (resp, req_bytes) = self
            .send_request(
                request.cmd,
                request.sub_cmd,
                request.body,
                timeout,
                Some(&request),
                None,
            )
            .await?;
        let result = serde_json::from_slice::<Value>(&resp.decoded_body_data).map_err(|e| {
            MobileError::Transport(format!("Phản hồi JSON lệnh {} không hợp lệ: {e}", request.cmd))
        });
        if let Some(ref tr) = self.trace {
            let ec = result.as_ref().map(json_body_error_code).unwrap_or(-1);
            tr.record(TraceEntry {
                at_ms: started,
                cmd: request.cmd,
                sub_cmd: request.sub_cmd,
                req_bytes,
                resp_bytes: resp.frame_size as usize,
                error_code: ec,
                elapsed_ms: now_ms().saturating_sub(started),
                ok: ec == 0,
                note: if result.is_err() {
                    "invalid_json"
                } else if ec != 0 {
                    "body_error"
                } else {
                    "cmd"
                }
                .into(),
            });
        }
        result
    }

    /// One ordered consumer for live and offline chat frames, separate from Timeline JSON.
    /// Use `connect_with_chat` to enable it; ordinary `connect` keeps legacy routing.
    pub fn take_chat_pushes(&self) -> Option<mpsc::Receiver<ChatElementFrame>> {
        self.chat_pushes.lock().unwrap().take()
    }

    /// One ordered consumer for asynchronous VoIP push/status frames (cmds 402..=471).
    pub fn take_voip_pushes(&self) -> Option<mpsc::Receiver<ChatElementFrame>> {
        self.voip_pushes.lock().unwrap().take()
    }

    async fn send_request(
        &self, cmd: i16, sub_cmd: i8, params: &[u8], timeout: Duration,
        binary: Option<&BinaryCommand<'_>>,
        waiter_response_type: Option<i8>,
    ) -> Result<(ChatElementFrame, usize), MobileError> {
        if self.is_closed() {
            return Err(MobileError::Transport("Socket đã đóng".into()));
        }
        let started = now_ms();
        let seq_id = self.next_seq_id();
        let ce = pack_chat_element_frame(
            params, self.src_id, 3, binary.map_or(1, |b| b.msg_type),
            cmd, sub_cmd, seq_id, 1, binary.map_or(0, |b| b.destination),
            binary.map_or(0, |b| b.destination_type), binary.map_or(0, |b| b.client_id), 0,
            CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
        );
        let wire = {
            let c = self.crypto.lock().unwrap();
            c.seal_data_frame(&ce)?
        };
        let req_len = wire.len();

        let waiter_id = self.next_waiter_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.waiters.lock().unwrap();
            if self.is_closed() {
                return Err(MobileError::Transport("Socket đã đóng".into()));
            }
            guard.push(WaiterEntry {
                id: waiter_id,
                cmd,
                seq_id,
                response_type: waiter_response_type,
                tx,
            });
        }

        let mut guard_waiter = WaiterDropGuard {
            socket: self,
            id: waiter_id,
            armed: true,
        };

        let record_trace = |resp_bytes: usize, error_code: i32, ok: bool, note: &str| {
            if let Some(ref tr) = self.trace {
                tr.record(TraceEntry {
                    at_ms: started,
                    cmd,
                    sub_cmd,
                    req_bytes: req_len,
                    resp_bytes,
                    error_code,
                    elapsed_ms: now_ms().saturating_sub(started),
                    ok,
                    note: note.into(),
                });
            }
        };

        let send_res = tokio::time::timeout(Duration::from_secs(5), self.outbound_tx.send(wire)).await;
        if send_res.is_err() || matches!(send_res, Ok(Err(_))) {
            record_trace(0, -1, false, "send_failed");
            return Err(MobileError::Transport(format!("Gửi lệnh {cmd} thất bại")));
        }

        let resp = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(frame))) => {
                guard_waiter.armed = false;
                frame
            }
            Ok(Ok(Err(e))) => {
                guard_waiter.armed = false;
                record_trace(0, e.code().unwrap_or(-1), false, "recv_error");
                return Err(e);
            }
            Ok(Err(_)) => {
                guard_waiter.armed = false;
                record_trace(0, -1, false, "channel_closed");
                return Err(MobileError::Transport(format!("Kênh phản hồi lệnh {cmd} bị đóng")));
            }
            Err(_) => {
                record_trace(0, -1, false, "timeout");
                return Err(MobileError::Timeout(format!(
                    "Quá thời gian chờ phản hồi lệnh {cmd}"
                )));
            }
        };

        let resp_bytes = resp.frame_size as usize;

        if resp.ret_code == ERR_SESSION_EXPIRED || resp.ret_code == ERR_FEMC_INVALID_SESSION {
            record_trace(resp_bytes, resp.ret_code, false, "session_expired");
            return Err(MobileError::SessionExpired {
                code: resp.ret_code,
                message: format!("Phiên Điện thoại đã hết hạn (retCode={})", resp.ret_code),
            });
        }
        if resp.ret_code != 0 {
            record_trace(resp_bytes, resp.ret_code, false, "frame_error");
            return Err(MobileError::Server {
                code: resp.ret_code,
                message: format!("Lệnh {cmd} trả mã lỗi {}", resp.ret_code),
            });
        }
        if waiter_response_type.is_some() { record_trace(resp_bytes, 0, true, "frame"); }
        Ok((resp, req_len))
    }

    pub async fn send_fire_and_forget(
        &self,
        cmd: i16,
        sub_cmd: i8,
        need_ack: u8,
        params: &[u8],
    ) -> Result<(), MobileError> {
        if self.is_closed() {
            return Err(MobileError::Transport("Socket đã đóng".into()));
        }
        let seq_id = self.next_seq_id();
        let ce = pack_chat_element_frame(
            params,
            self.src_id,
            3,
            1,
            cmd,
            sub_cmd,
            seq_id,
            need_ack,
            0,
            0,
            0,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        let wire = {
            let c = self.crypto.lock().unwrap();
            c.seal_data_frame(&ce)?
        };
        tokio::time::timeout(Duration::from_secs(5), self.outbound_tx.send(wire))
            .await
            .map_err(|_| MobileError::Timeout(format!("Timeout gửi lệnh {cmd}")))?
            .map_err(|_| MobileError::Transport(format!("Hàng đợi gửi lệnh {cmd} đã đóng")))
    }

    async fn send_outbound(&self, ce: Vec<u8>, op: &str) -> Result<(), MobileError> {
        if self.is_closed() {
            return Err(MobileError::Transport("Socket đã đóng".into()));
        }
        let wire = self.crypto.lock().unwrap().seal_data_frame(&ce)?;
        match self.outbound_tx.try_send(wire) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                Err(MobileError::Transport(format!("{op} closed")))
            }
            Err(mpsc::error::TrySendError::Full(wire)) => {
                tokio::time::timeout(Duration::from_secs(5), self.outbound_tx.send(wire))
                    .await
                    .map_err(|_| MobileError::Timeout(op.into()))?
                    .map_err(|_| MobileError::Transport(format!("{op} closed")))
            }
        }
    }

    /// Initial 1:1 offline queue drain from ZolaKit (cmd=121, subCmd=1).
    pub async fn get_offline_1to1(&self, last_global_msg_id: i64, sub_cmd: i8) -> Result<(), MobileError> {
        let mut body=last_global_msg_id.max(0).to_le_bytes().to_vec(); body.push(50_u8);
        let ce=pack_chat_element_frame(&body,self.src_id,3,1,121,sub_cmd,self.next_seq_id(),0,self.src_id,3,0,0,CHAT_ELEMENT_VERSION,SOCKET_KEY_DATA);
        self.send_outbound(ce, "GetOffline chat").await
    }

    /// Group offline queue drain (`cmd=224, sub_cmd=1|0`; `ZolaCrypto.swift:1866-1889`, `bco.java:135-158`).
    pub async fn get_offline_group(&self, last_global_msg_id: i64, sub_cmd: i8) -> Result<(), MobileError> {
        let mut body = last_global_msg_id.max(0).to_le_bytes().to_vec();
        body.push(50_u8);
        let ce = pack_chat_element_frame(
            &body, self.src_id, 3, 1, 224, sub_cmd,
            self.next_seq_id(), 0, self.src_id, 3, 0, 0,
            CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
        );
        self.send_outbound(ce, "GetOffline group").await
    }

    /// ZolaKit delivered ACK: msgType=1 carries no destination fields.
    pub async fn ack_chat(&self, body: &[u8]) -> Result<(), MobileError> {
        let ce = pack_chat_element_frame(body, self.src_id, 3, 1, 102, 3,
            self.next_seq_id(), 1, self.src_id, 3, 0, 0, CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA);
        self.send_outbound(ce, "ACK chat").await
    }

    /// Group delivered/seen ACK (`cmd=202, sub_cmd=3`; `ZolaCrypto.swift:1891-1923`, `cfg.java:682-704`).
    pub async fn ack_chat_group(&self, body: &[u8]) -> Result<(), MobileError> {
        let ce = pack_chat_element_frame(
            body, self.src_id, 3, 1, 202, 3,
            self.next_seq_id(), 1, self.src_id, 3, 0, 0,
            CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
        );
        self.send_outbound(ce, "ACK chat group").await
    }

    /// ACK-of-status for delivered/seen receipt queues (`103/3`, `108/1`, `210/3`, `211/1`;
    /// `ZolaNativeChatSignals.swift:81-86,129-130`, `bco.java:388-404`).
    pub async fn ack_status(&self, cmd: i16, sub_cmd: i8, body: &[u8]) -> Result<(), MobileError> {
        let ce = pack_chat_element_frame(
            body, self.src_id, 3, 1, cmd, sub_cmd,
            self.next_seq_id(), 0, self.src_id, 3, 0, 0,
            CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
        );
        self.send_outbound(ce, "ACK status").await
    }

    /// Requests next page of delivered/seen receipt queue (`104`, `1996`, `212`, `213`;
    /// `ZolaNativeChatSignals.swift:74-78`, `bco.java:68-87`).
    pub async fn pull_status(&self, cmd: i16) -> Result<(), MobileError> {
        let ce = pack_chat_element_frame(
            &[], self.src_id, 3, 1, cmd, 0,
            self.next_seq_id(), 0, self.src_id, 3, 0, 0,
            CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
        );
        self.send_outbound(ce, "Pull status").await
    }

    /// Native reaction envelope ACK (`cmd=1781/0` 1-1, `1786/1` group;
    /// `ZolaCrypto.swift:1928-1940`, `rzk.java:111-195`).
    pub async fn ack_reaction(&self, is_group: bool, envelope_ids: &[i64]) -> Result<(), MobileError> {
        let mut body = Vec::with_capacity(envelope_ids.len() * 8);
        for &id in envelope_ids {
            if id > 0 {
                body.extend_from_slice(&id.to_le_bytes());
            }
        }
        if body.is_empty() {
            return Ok(());
        }
        let ce = pack_chat_element_frame(
            &body,
            self.src_id,
            3,
            1,
            if is_group { 1786 } else { 1781 },
            if is_group { 1 } else { 0 },
            self.next_seq_id(),
            0,
            0,
            0,
            0,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        self.send_outbound(ce, "ACK reaction").await
    }

    /// Offline reactions queue drain (`cmd=1782` 1-1, `1787` group;
    /// `a84.java:258-264`, `bco.java:135-158`).
    pub async fn get_offline_reactions(
        &self,
        is_group: bool,
        last_id: i64,
        sub_cmd: i8,
    ) -> Result<(), MobileError> {
        let mut body = last_id.max(0).to_le_bytes().to_vec();
        body.push(50_u8);
        let ce = pack_chat_element_frame(
            &body,
            self.src_id,
            3,
            1,
            if is_group { 1787 } else { 1782 },
            sub_cmd,
            self.next_seq_id(),
            0,
            self.src_id,
            3,
            0,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        self.send_outbound(ce, "GetOffline reactions").await
    }

    /// Outgoing typing indicator frame (`cmd=106` 1-1, `206` group;
    /// `ZolaNativeChatSignals.swift:152-159,216-234`, `g1v.java:1480-1518`).
    pub async fn send_typing_frame(
        &self,
        is_group: bool,
        thread_id: i32,
        sub_cmd: i8,
        ts_ms: i64,
    ) -> Result<(), MobileError> {
        let ce = pack_chat_element_frame(
            &[0_u8],
            self.src_id,
            3,
            2,
            if is_group { 206 } else { 106 },
            sub_cmd,
            self.next_seq_id(),
            0,
            thread_id,
            3,
            ts_ms,
            0,
            CHAT_ELEMENT_VERSION,
            SOCKET_KEY_DATA,
        );
        self.send_outbound(ce, "Typing").await
    }

    /// Sends an immediate socket heartbeat ping (`cmd=2, sub_cmd=2`).
    pub async fn send_heartbeat(&self) -> Result<u32, MobileError> {
        let seq = self.next_seq_id();
        let counter = (crate::auth::now() as u64) as u32;
        let frame = pack_socket_heartbeat_frame(self.src_id, counter, seq);
        self.send_outbound(frame, "Heartbeat").await?;
        Ok(counter)
    }

    pub fn close_with_reason(&self, reason: &str) {
        record_close_reason(&self.close_reason, reason);
        self.closed.store(true, Ordering::Release);
        self.close_notify.notify_waiters();
        for h in self.tasks.lock().unwrap().drain(..) {
            h.abort();
        }
        fail_all_waiters(&self.waiters, "Socket closed by client");
    }

    pub fn close(&self) {
        self.close_with_reason("client_closed");
    }

    pub fn close_reason(&self) -> Option<String> {
        self.close_reason.lock().unwrap().clone()
    }

    fn next_seq_id(&self) -> i32 {
        let v = self.seq_counter.fetch_add(1, Ordering::Relaxed);
        if v <= 1 {
            self.seq_counter.store(3, Ordering::Relaxed);
            2
        } else {
            v
        }
    }

    fn remove_waiter(&self, id: u64) {
        let mut guard = self.waiters.lock().unwrap();
        if let Some(pos) = guard.iter().position(|w| w.id == id) {
            guard.swap_remove(pos);
        }
    }
}

impl Drop for MobileSocket {
    fn drop(&mut self) {
        self.close();
    }
}

async fn connect_and_authen_single(
    host: &str,
    port: u16,
    server_pub_key_b64: &str,
    wire_authen: &[u8],
    crypto: &SocketCrypto,
) -> Result<(TcpStream, Vec<u8>, ChatElementFrame), (bool, bool, MobileError)> {
    let mut stream = TcpStream::connect((host, port))
        .await
        .map_err(|e| (false, false, MobileError::Transport(format!("TCP connect {host}:{port}: {e}"))))?;
    let _ = stream.set_nodelay(true);

    let preamble = format!("GET/HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0\r\n\r\n");
    stream
        .write_all(preamble.as_bytes())
        .await
        .map_err(|e| (true, false, MobileError::Transport(format!("write preamble failed: {e}"))))?;
    stream
        .write_all(wire_authen)
        .await
        .map_err(|e| (true, false, MobileError::Transport(format!("write AUTHEN failed: {e}"))))?;
    stream
        .flush()
        .await
        .map_err(|e| (true, false, MobileError::Transport(format!("flush AUTHEN failed: {e}"))))?;

    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0_u8; 4096];
    let mut http_checked = false;

    loop {
        if !http_checked && buf.len() >= 4 {
            if buf.starts_with(b"HTTP") {
                if let Some(pos) = find_crlf_crlf(&buf) {
                    buf.drain(..pos + 4);
                    http_checked = true;
                } else if buf.len() > MAX_HTTP_PREAMBLE_BYTES {
                    return Err((
                        true,
                        false,
                        MobileError::Transport("HTTP preamble exceeded 16 KiB".into()),
                    ));
                }
            } else {
                http_checked = true;
            }
        }

        if http_checked {
            while let Some(wire) = take_next_wire_frame(&mut buf) {
                let reconstructed = crypto
                    .open_authen_response(&wire, server_pub_key_b64)
                    .map_err(|e| (true, false, e))?;
                let Ok(frame) = unpack_chat_element_frame(&reconstructed, SOCKET_KEY_DATA) else {
                    continue;
                };
                if frame.cmd == 1 {
                    return Ok((stream, buf, frame));
                }
            }
            if buf.len() >= 4 {
                let declared = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                if declared < 51 || declared > MAX_WIRE_FRAME_BYTES {
                    return Err((
                        true,
                        false,
                        MobileError::Crypto(format!("Invalid AUTHEN response wire size {declared}")),
                    ));
                }
            }
        }

        match stream.read(&mut tmp).await {
            Ok(0) => {
                return Err((
                    true,
                    true,
                    MobileError::Transport(format!("Socket {host}:{port} closed before AUTHEN ACK")),
                ));
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) => {
                return Err((
                    true,
                    false,
                    MobileError::Transport(format!("Socket read error on AUTHEN: {e}")),
                ));
            }
        }
    }
}

fn find_crlf_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn take_next_wire_frame(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    if buf.len() < 51 {
        return None;
    }
    let total_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if total_len < 51 || total_len > MAX_WIRE_FRAME_BYTES || buf.len() < total_len {
        return None;
    }
    let frame: Vec<u8> = buf.drain(..total_len).collect();
    Some(frame)
}

// Receipt-only ACKs cannot settle JSON operations such as recall.
fn response_waiter(waiters: &[WaiterEntry], frame: &ChatElementFrame) -> Option<usize> {
    let eligible = |w: &WaiterEntry| match w.response_type {
        Some(t) => frame.seq_id != 0 && (frame.msg_type == t || frame.ret_code != 0),
        None => !(frame.msg_type == 4 && frame.ret_code == 0
            && frame.body_data.is_empty() && frame.cmd != 2),
    };
    waiters.iter().position(|w| eligible(w) && w.seq_id == frame.seq_id
        && (w.response_type.is_some() || w.cmd == frame.cmd))
        .or_else(|| if frame.seq_id == 0 {
            waiters.iter().position(|w| w.response_type.is_none() && eligible(w) && w.cmd == frame.cmd)
        } else { None })
}

fn is_chat_push(cmd: i16) -> bool {
    matches!(cmd, 101 | 113 | 121 | 137 | 201 | 207 | 224 | 245 | 1992 | 10109 | 10207 | 10209
        | 102 | 104 | 107 | 1996 | 202 | 203 | 208 | 209 | 212 | 213
        | 106 | 206 | 114 | 204 | 1780 | 1782 | 1785 | 1787)
}

fn fail_all_waiters(waiters: &Mutex<Vec<WaiterEntry>>, reason: &str) {
    let drained: Vec<WaiterEntry> = waiters.lock().unwrap().drain(..).collect();
    for w in drained {
        let _ = w.tx.send(Err(MobileError::Transport(reason.to_owned())));
    }
}

fn now_ms() -> u64 {
    (crate::auth::now() * 1000.0) as u64
}

fn json_body_error_code(val: &Value) -> i32 {
    let raw = val.get("error_code").or_else(|| val.get("e"));
    match raw {
        Some(Value::Number(n)) => n
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .or_else(|| n.as_u64().and_then(|v| i32::try_from(v).ok()))
            .or_else(|| n.as_f64().map(|v| v as i32))
            .unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<i32>().unwrap_or(0),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobile::x25519::x25519_public_key;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use tokio::net::TcpListener;

    #[test]
    fn reconnect_supervisor_backoff_and_circuit_breaker() {
        let mut sup = ReconnectSupervisor::new();
        assert_eq!(sup.next_delay(), Some(Duration::from_secs(2)));
        assert_eq!(sup.next_delay(), Some(Duration::from_secs(5)));
        assert_eq!(sup.next_delay(), Some(Duration::from_secs(15)));
        assert_eq!(sup.next_delay(), Some(Duration::from_secs(30)));
        assert_eq!(sup.next_delay(), Some(Duration::from_secs(30)));

        assert!(sup.on_error(&MobileError::Transport("temporary".into())));
        assert!(!sup.is_tripped());

        assert!(!sup.on_error(&MobileError::SessionExpired {
            code: 102,
            message: "expired".into(),
        }));
        assert!(sup.is_tripped());
        assert_eq!(sup.next_delay(), None);

        sup.reset();
        assert!(!sup.is_tripped());
        assert_eq!(sup.next_delay(), Some(Duration::from_secs(2)));
    }

    #[tokio::test]
    async fn socket_connects_sends_cmd_and_receives_cmd600_push() {
        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let key_set_id = "ks_test_00000001";
        let key_32 = [0x61_u8; 32];
        let key_b64 = STANDARD.encode(key_32);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];

            // 1. Read HTTP preamble
            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_crlf_crlf(&buf) {
                    let preamble = String::from_utf8_lossy(&buf[..pos]);
                    assert!(preamble.starts_with("GET/HTTP/1.1"));
                    buf.drain(..pos + 4);
                    break;
                }
            }

            // 2. Read 0x08 AUTHEN wire frame
            while buf.len() < 4 {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            while buf.len() < auth_len {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_wire: Vec<u8> = buf.drain(..auth_len).collect();
            assert_eq!(auth_wire[4], 0x08);
            let (ce_auth, got_ks_id, _) = SocketCrypto::open_authen_frame(&auth_wire, srv_priv, |id| {
                if id == key_set_id { Some(key_32) } else { None }
            })
            .unwrap();
            assert_eq!(got_ks_id, key_set_id);
            let unpacked_auth = unpack_chat_element_frame(&ce_auth, SOCKET_KEY_DATA).unwrap();
            assert_eq!(unpacked_auth.cmd, 1);
            assert_eq!(unpacked_auth.sub_cmd, 5);

            // 3. Reply with HTTP response preamble + 0x04 AUTHEN-RESP (msgType=3, retCode=0)
            let srv_crypto = SocketCrypto::new(key_set_id, &STANDARD.encode(key_32)).unwrap();
            let auth_ack_ce = pack_chat_element_frame(
                b"",
                100_000_101,
                3,
                3,
                1,
                5,
                unpacked_auth.seq_id,
                0,
                0,
                0,
                0,
                0,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            let auth_ack_wire = srv_crypto.seal_data_frame(&auth_ack_ce).unwrap();
            sock.write_all(b"HTTP/1.1 200 OK\r\nServer: Zalo\r\n\r\n").await.unwrap();
            sock.write_all(&auth_ack_wire).await.unwrap();

            // 4. Read next command (cmd=1230), send cmd=600 push + cmd=1230 response
            loop {
                while buf.len() < 4 {
                    let n = sock.read(&mut tmp).await.unwrap();
                    if n == 0 { return; }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let flen = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                while buf.len() < flen {
                    let n = sock.read(&mut tmp).await.unwrap();
                    if n == 0 { return; }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let wire: Vec<u8> = buf.drain(..flen).collect();
                let ce = srv_crypto.open_data_frame(&wire).unwrap();
                let req = unpack_chat_element_frame(&ce, SOCKET_KEY_DATA).unwrap();
                if req.cmd == 1230 {
                    let push_ce = pack_chat_element_frame(
                        br#"[{"type":188,"id":"9001","item":[{"groupId":"42"}]}]"#,
                        100_000_101,
                        3,
                        3,
                        600,
                        0,
                        99,
                        0,
                        0,
                        0,
                        0,
                        0,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    );
                    sock.write_all(&srv_crypto.seal_data_frame(&push_ce).unwrap()).await.unwrap();

                    let resp_ce = pack_chat_element_frame(
                        br#"{"error_code":0,"data":{"items":[1,2,3]}}"#,
                        100_000_101,
                        3,
                        3,
                        1230,
                        6,
                        req.seq_id,
                        0,
                        0,
                        0,
                        0,
                        0,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    );
                    sock.write_all(&srv_crypto.seal_data_frame(&resp_ce).unwrap()).await.unwrap();
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        });

        let trace = Arc::new(MobileTrace::new());
        let cfg = MobileSocketConfig {
            uid: 100_000_101,
            session_key: "p-5E.100000101.a1.MOCK".into(),
            zcid: "1_ABCDEF".into(),
            device_model: "iP16Pro_@26.3.1_@NJ".into(),
            imei: DEFAULT_IDFA.into(),
            key_set_id: key_set_id.into(),
            key_set_value: key_b64,
            previous_key_set_value: None,
            endpoints: vec![("127.0.0.1".into(), addr.port(), srv_pub_b64)],
            heartbeat_interval: Duration::from_secs(30),
            per_endpoint_timeout: Duration::from_secs(3),
        };

        let (socket, mut push_rx) = MobileSocket::connect(cfg, Some(trace.clone())).await.unwrap();
        let resp = socket
            .send_command(1230, 6, b"req_bytes", Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(resp["data"]["items"], json!([1, 2, 3]));

        let push = tokio::time::timeout(Duration::from_secs(2), push_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(push.seq_id, 99);
        assert!(std::str::from_utf8(&push.body).unwrap().contains("9001"));

        socket.close();
        assert!(socket.is_closed());
        server_task.abort();
    }

    /// Đo thật 13/12/2026 (8095): AUTHEN bị từ chối retCode=-67 về dạng wireType 6 mã hoá
    /// bằng khoá X25519; endpoint IPv6 đứng sau cùng trong danh sách không nối được ⇒ trước
    /// đây người dùng chỉ thấy «Network is unreachable», Ralo không đi nhánh làm mới keySet.
    #[tokio::test]
    async fn authen_reject_wiretype6_surfaces_retcode_not_later_tcp_error() {
        use aes_gcm::{Aes256Gcm, KeyInit as _, Nonce, aead::Aead as _};
        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let key_set_id = "ks_test_00000001";
        let key_32 = [0x61_u8; 32];

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];
            let pos = loop {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_crlf_crlf(&buf) { break pos; }
            };
            buf.drain(..pos + 4);
            while buf.len() < 4 || buf.len() < u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let (_, _, client_eph_pub) =
                SocketCrypto::open_authen_frame(&buf, srv_priv, |_| Some(key_32)).unwrap();
            let reject_ce = pack_chat_element_frame(
                b"", 0, 2, 3, 1, 3, 0, 0, 0, 0, 0, ERR_INVALID_SESSION_KEY,
                CHAT_ELEMENT_VERSION, SOCKET_KEY_DATA,
            );
            let outer = crate::mobile::x25519::x25519(srv_priv, client_eph_pub);
            let nonce = [7_u8; 12];
            let ct = Aes256Gcm::new_from_slice(&outer)
                .unwrap()
                .encrypt(Nonce::from_slice(&nonce), &reject_ce[5..])
                .unwrap();
            let mut wire = ((5 + ct.len() + 12) as u32).to_le_bytes().to_vec();
            wire.push(CHAT_ELEMENT_VERSION as u8 + 4);
            wire.extend_from_slice(&ct);
            wire.extend_from_slice(&nonce);
            assert_eq!(wire[4], 6);
            sock.write_all(b"HTTP/1.0 200 OK\r\n\r\n").await.unwrap();
            sock.write_all(&wire).await.unwrap();
            tokio::time::sleep(Duration::from_millis(200)).await;
        });

        // Cổng đã đóng ⇒ endpoint sau cùng không nối được TCP.
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead.local_addr().unwrap().port();
        drop(dead);

        let cfg = MobileSocketConfig {
            uid: 100_000_101,
            session_key: "p-5E.100000101.a1.MOCK".into(),
            zcid: "1_ABCDEF".into(),
            device_model: "iP16Pro_@26.3.1_@NJ".into(),
            imei: DEFAULT_IDFA.into(),
            key_set_id: key_set_id.into(),
            key_set_value: STANDARD.encode(key_32),
            previous_key_set_value: None,
            endpoints: vec![
                ("127.0.0.1".into(), addr.port(), srv_pub_b64.clone()),
                ("127.0.0.1".into(), dead_port, srv_pub_b64),
            ],
            heartbeat_interval: Duration::from_secs(30),
            per_endpoint_timeout: Duration::from_secs(3),
        };
        let err = MobileSocket::connect(cfg, None).await.err().expect("AUTHEN phải bị từ chối");
        assert_eq!(err.code(), Some(ERR_INVALID_SESSION_KEY), "{err}");
        server_task.abort();
    }

    #[tokio::test]
    async fn send_command_records_trace_on_body_error_and_timeout() {
        let srv_priv = [0x42_u8; 32];
        let srv_pub_b64 = STANDARD.encode(x25519_public_key(srv_priv));
        let key_set_id = "ks_test_00000001";
        let key_32 = [0x61_u8; 32];
        let key_b64 = STANDARD.encode(key_32);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 4096];

            loop {
                let n = sock.read(&mut tmp).await.unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_crlf_crlf(&buf) {
                    buf.drain(..pos + 4);
                    break;
                }
            }

            while buf.len() < 4 {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
            while buf.len() < auth_len {
                let n = sock.read(&mut tmp).await.unwrap();
                buf.extend_from_slice(&tmp[..n]);
            }
            let auth_wire: Vec<u8> = buf.drain(..auth_len).collect();
            let (ce_auth, _, _) = SocketCrypto::open_authen_frame(&auth_wire, srv_priv, |id| {
                if id == key_set_id { Some(key_32) } else { None }
            })
            .unwrap();
            let unpacked_auth = unpack_chat_element_frame(&ce_auth, SOCKET_KEY_DATA).unwrap();

            let srv_crypto = SocketCrypto::new(key_set_id, &STANDARD.encode(key_32)).unwrap();
            let auth_ack_ce = pack_chat_element_frame(
                b"",
                100_000_101,
                3,
                3,
                1,
                5,
                unpacked_auth.seq_id,
                0,
                0,
                0,
                0,
                0,
                CHAT_ELEMENT_VERSION,
                SOCKET_KEY_DATA,
            );
            let auth_ack_wire = srv_crypto.seal_data_frame(&auth_ack_ce).unwrap();
            sock.write_all(b"HTTP/1.1 200 OK\r\nServer: Zalo\r\n\r\n").await.unwrap();
            sock.write_all(&auth_ack_wire).await.unwrap();

            loop {
                while buf.len() < 4 {
                    let n = sock.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let flen = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                while buf.len() < flen {
                    let n = sock.read(&mut tmp).await.unwrap();
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let wire: Vec<u8> = buf.drain(..flen).collect();
                let ce = srv_crypto.open_data_frame(&wire).unwrap();
                let req = unpack_chat_element_frame(&ce, SOCKET_KEY_DATA).unwrap();
                if req.cmd == 1230 {
                    let resp_ce = pack_chat_element_frame(
                        br#"{"error_code": 502, "error_message": "fail"}"#,
                        100_000_101,
                        3,
                        3,
                        1230,
                        6,
                        req.seq_id,
                        0,
                        0,
                        0,
                        0,
                        0,
                        CHAT_ELEMENT_VERSION,
                        SOCKET_KEY_DATA,
                    );
                    sock.write_all(&srv_crypto.seal_data_frame(&resp_ce).unwrap())
                        .await
                        .unwrap();
                }
                // Intentionally ignore cmd 1231 so client times out.
            }
        });

        let trace = Arc::new(MobileTrace::new());
        let cfg = MobileSocketConfig {
            uid: 100_000_101,
            session_key: "p-5E.100000101.a1.MOCK".into(),
            zcid: "1_ABCDEF".into(),
            device_model: "iP16Pro_@26.3.1_@NJ".into(),
            imei: DEFAULT_IDFA.into(),
            key_set_id: key_set_id.into(),
            key_set_value: key_b64,
            previous_key_set_value: None,
            endpoints: vec![("127.0.0.1".into(), addr.port(), srv_pub_b64)],
            heartbeat_interval: Duration::from_secs(30),
            per_endpoint_timeout: Duration::from_secs(3),
        };

        let (socket, _push_rx) = MobileSocket::connect(cfg, Some(trace.clone())).await.unwrap();

        let resp = socket
            .send_command(1230, 6, b"req_body_err", Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(resp["error_code"], 502);

        let err = socket
            .send_command(1231, 1, b"req_timeout", Duration::from_millis(120))
            .await
            .unwrap_err();
        assert!(matches!(err, MobileError::Timeout(_)));

        let entries = trace.snapshot();
        let err_entry = entries
            .iter()
            .find(|e| e.cmd == 1230 && !e.note.starts_with("rx "))
            .expect("trace for cmd 1230");
        assert!(err_entry.req_bytes > 0);
        assert!(err_entry.resp_bytes > 0);
        assert_eq!(err_entry.error_code, 502);
        assert!(!err_entry.ok);
        assert_eq!(err_entry.note, "body_error");

        let to_entry = entries
            .iter()
            .find(|e| e.cmd == 1231 && !e.note.starts_with("rx "))
            .expect("trace for cmd 1231");
        assert!(to_entry.req_bytes > 0);
        assert_eq!(to_entry.resp_bytes, 0);
        assert_eq!(to_entry.error_code, -1);
        assert!(!to_entry.ok);
        assert_eq!(to_entry.note, "timeout");

        socket.close();
        server_task.abort();
    }
}

#[cfg(test)]
#[path = "transport_chat_tests.rs"]
mod chat_tests;
