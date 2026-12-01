//! Ứng dụng Zalo macOS (.app) — Single process: embedded axum server + native WKWebView qua wry/tao.
//!
//! Chỉ biên dịch và chạy trên macOS khi bật feature `macos-app`.

#[cfg(any(target_os = "macos", test))]
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    run_macos_app()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Nhị phân zalo-rs-macos chỉ hỗ trợ hệ điều hành macOS.");
    std::process::exit(1);
}

#[cfg(any(target_os = "macos", test))]
fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

#[cfg(any(target_os = "macos", test))]
fn is_local_origin(url: &str, local_port: u16) -> bool {
    let origin = format!("http://127.0.0.1:{local_port}");
    let Some(head) = url.get(..origin.len()) else {
        return false;
    };
    let rest = &url[origin.len()..];
    head.eq_ignore_ascii_case(&origin)
        && (rest.is_empty()
            || rest.starts_with('/')
            || rest.starts_with('?')
            || rest.starts_with('#'))
}

#[cfg(any(target_os = "macos", test))]
fn is_allowed_webview_url(url: &str, local_port: u16) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("about:blank")
        || starts_with_ignore_ascii_case(trimmed, "blob:")
        || starts_with_ignore_ascii_case(trimmed, "data:")
        || is_local_origin(trimmed, local_port)
}

#[cfg(any(target_os = "macos", test))]
fn is_external_openable_url(url: &str, local_port: u16) -> bool {
    let trimmed = url.trim();
    if is_local_origin(trimmed, local_port) {
        return false;
    }
    starts_with_ignore_ascii_case(trimmed, "https://")
        || starts_with_ignore_ascii_case(trimmed, "http://")
        || starts_with_ignore_ascii_case(trimmed, "mailto:")
}

#[cfg(any(target_os = "macos", test))]
fn is_downloadable_url(url: &str, local_port: u16) -> bool {
    let trimmed = url.trim();
    is_local_origin(trimmed, local_port)
        || starts_with_ignore_ascii_case(trimmed, "blob:")
        || starts_with_ignore_ascii_case(trimmed, "https://")
        || starts_with_ignore_ascii_case(trimmed, "http://")
}

#[cfg(any(target_os = "macos", test))]
fn unique_download_path(dir: &Path, filename: &str) -> PathBuf {
    let base = Path::new(filename)
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::trim)
        .unwrap_or("");
    let sanitized = if base.is_empty()
        || base == "."
        || base == ".."
        || base.contains('/')
        || base.contains('\\')
        || base.contains('\0')
    {
        "ralo-download"
    } else {
        base
    };

    let candidate = dir.join(sanitized);
    if !candidate.exists() {
        return candidate;
    }

    let sanitized_path = Path::new(sanitized);
    let stem = sanitized_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("ralo-download");
    let ext = sanitized_path
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty());

    let mut counter: usize = 1;
    loop {
        let next_name = match ext {
            Some(ext) => format!("{stem} ({counter}).{ext}"),
            None => format!("{stem} ({counter})"),
        };
        let next_path = dir.join(next_name);
        if !next_path.exists() {
            return next_path;
        }
        counter += 1;
    }
}

#[cfg(any(target_os = "macos", test))]
fn resolve_download_path(downloads_dir: &Path, suggested: &Path) -> PathBuf {
    let filename = suggested
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("ralo-download");
    unique_download_path(downloads_dir, filename)
}

#[cfg(any(target_os = "macos", test))]
const VIDEO_WINDOW_DEFAULT_WIDTH: f64 = 680.0;
#[cfg(any(target_os = "macos", test))]
const VIDEO_WINDOW_DEFAULT_HEIGHT: f64 = 520.0;
#[cfg(any(target_os = "macos", test))]
const VIDEO_WINDOW_MIN_WIDTH: f64 = 360.0;
#[cfg(any(target_os = "macos", test))]
const VIDEO_WINDOW_MIN_HEIGHT: f64 = 260.0;
#[cfg(any(target_os = "macos", test))]
const VIDEO_WINDOW_MAX_WIDTH: f64 = 3840.0;
#[cfg(any(target_os = "macos", test))]
const VIDEO_WINDOW_MAX_HEIGHT: f64 = 2160.0;
#[cfg(any(target_os = "macos", test))]
const VIDEO_WINDOW_BOUNDS_FILE: &str = "video-window-bounds.json";

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum CallControlAction {
    ToggleMic,
    ToggleCam,
    ToggleSpeaker,
    Hangup,
    SetVolume {
        level: u16,
    },
    SelectDevice {
        kind: String,
        device_id: String,
        label: String,
    },
    RequestState,
    RefreshDevices,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum VideoUiAction {
    Swap,
    Fullscreen,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct VideoDeviceItem {
    id: String,
    label: String,
    transport: String,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct VideoCallControlState {
    mic: bool,
    cam: bool,
    speaker: bool,
    volume: u16,
    busy: String,
    can_select_speaker: bool,
    selected_mic: String,
    selected_cam: String,
    selected_spk: String,
    mic_devices: Vec<VideoDeviceItem>,
    cam_devices: Vec<VideoDeviceItem>,
    spk_devices: Vec<VideoDeviceItem>,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum VideoWindowCommand {
    Open {
        call_id: String,
        title: String,
        account: Option<String>,
    },
    Update {
        call_id: String,
        title: String,
    },
    Focus,
    Close {
        notify_main: bool,
    },
    CallControl(CallControlAction),
    SyncState(VideoCallControlState),
    UiAction(VideoUiAction),
}

#[cfg(any(target_os = "macos", test))]
fn sanitize_call_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 20
        || !trimmed.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let parsed = trimmed.parse::<u32>().ok()?;
    if parsed == 0 {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(any(target_os = "macos", test))]
fn sanitize_account_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(any(target_os = "macos", test))]
fn format_video_window_title(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned: String = collapsed.chars().take(80).collect();
    if cleaned.is_empty() {
        "Cuộc gọi video — Ralo".to_owned()
    } else {
        format!("Video · {cleaned} — Ralo")
    }
}

#[cfg(any(target_os = "macos", test))]
fn is_allowed_video_window_url(url: &str, local_port: u16) -> bool {
    let trimmed = url.trim();
    if !is_local_origin(trimmed, local_port) {
        return false;
    }
    let origin = format!("http://127.0.0.1:{local_port}");
    let rest = &trimmed[origin.len()..];
    let path = rest.split(['?', '#']).next().unwrap_or("");
    path == "/call-video"
}

#[cfg(any(target_os = "macos", test))]
fn build_video_window_url(
    local_port: u16,
    call_id: &str,
    token: &str,
    account: Option<&str>,
) -> Option<String> {
    let cid = sanitize_call_id(call_id)?;
    let tok = token.trim();
    if tok.is_empty()
        || !tok
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let acc = match account {
        Some(raw) if !raw.trim().is_empty() => Some(sanitize_account_id(raw)?),
        _ => None,
    };
    let url = match acc {
        Some(acc) => format!(
            "http://127.0.0.1:{local_port}/call-video?call_id={cid}&account={acc}&token={tok}"
        ),
        None => format!("http://127.0.0.1:{local_port}/call-video?call_id={cid}&token={tok}"),
    };
    if is_allowed_video_window_url(&url, local_port) {
        Some(url)
    } else {
        None
    }
}

#[cfg(any(target_os = "macos", test))]
fn sanitize_control_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|ch| !ch.is_control())
        .take(max_chars)
        .collect()
}

#[cfg(any(target_os = "macos", test))]
fn sanitize_device_kind(raw: &str) -> Option<String> {
    match raw {
        "mic" | "cam" | "spk" => Some(raw.to_owned()),
        _ => None,
    }
}

#[cfg(any(target_os = "macos", test))]
fn sanitize_busy_key(raw: &str) -> String {
    match raw {
        "mic" | "cam" | "video" | "speaker" => raw.to_owned(),
        _ => String::new(),
    }
}

#[cfg(any(target_os = "macos", test))]
fn parse_device_list(val: Option<&serde_json::Value>) -> Vec<VideoDeviceItem> {
    let Some(arr) = val.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in arr.iter().take(64) {
        let Some(raw_id) = entry.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let id = sanitize_control_text(raw_id.trim(), 256);
        if id.is_empty() {
            continue;
        }
        let label = sanitize_control_text(
            entry.get("label").and_then(|v| v.as_str()).unwrap_or(""),
            256,
        );
        let transport = sanitize_control_text(
            entry.get("transport").and_then(|v| v.as_str()).unwrap_or(""),
            32,
        );
        items.push(VideoDeviceItem {
            id,
            label,
            transport,
        });
    }
    items
}

#[cfg(any(target_os = "macos", test))]
fn parse_video_control_state(val: &serde_json::Value) -> Option<VideoCallControlState> {
    if !val.is_object() {
        return None;
    }
    let mic = val.get("mic").and_then(|v| v.as_bool()).unwrap_or(false);
    let cam = val.get("cam").and_then(|v| v.as_bool()).unwrap_or(false);
    let speaker = val
        .get("speaker")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let can_select_speaker = val
        .get("can_select_speaker")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let volume = match val.get("volume").and_then(|v| v.as_f64()) {
        Some(v) if v.is_finite() => v.clamp(0.0_f64, 300.0_f64).round() as u16,
        _ => 100_u16,
    };
    let busy = sanitize_busy_key(val.get("busy").and_then(|v| v.as_str()).unwrap_or(""));
    let selected = val.get("selected");
    let selected_field = |key: &str| -> String {
        let raw = selected
            .and_then(|obj| obj.get(key))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        sanitize_control_text(raw.trim(), 256)
    };
    let selected_mic = selected_field("mic");
    let selected_cam = selected_field("cam");
    let selected_spk = selected_field("spk");
    let devices = val.get("devices");
    let mic_devices = parse_device_list(devices.and_then(|obj| obj.get("mic")));
    let cam_devices = parse_device_list(devices.and_then(|obj| obj.get("cam")));
    let spk_devices = parse_device_list(devices.and_then(|obj| obj.get("spk")));
    Some(VideoCallControlState {
        mic,
        cam,
        speaker,
        volume,
        busy,
        can_select_speaker,
        selected_mic,
        selected_cam,
        selected_spk,
        mic_devices,
        cam_devices,
        spk_devices,
    })
}

#[cfg(any(target_os = "macos", test))]
fn escape_js_json(json: &str) -> String {
    json.replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[cfg(any(target_os = "macos", test))]
fn serialize_call_control_js(action: &CallControlAction) -> String {
    let payload = match action {
        CallControlAction::ToggleMic => serde_json::json!({ "action": "toggle_mic" }),
        CallControlAction::ToggleCam => serde_json::json!({ "action": "toggle_cam" }),
        CallControlAction::ToggleSpeaker => serde_json::json!({ "action": "toggle_speaker" }),
        CallControlAction::Hangup => serde_json::json!({ "action": "hangup" }),
        CallControlAction::SetVolume { level } => serde_json::json!({
            "action": "set_volume",
            "level": level,
        }),
        CallControlAction::SelectDevice {
            kind,
            device_id,
            label,
        } => serde_json::json!({
            "action": "select_device",
            "kind": kind,
            "device_id": device_id,
            "label": label,
        }),
        CallControlAction::RequestState => serde_json::json!({ "action": "request_state" }),
        CallControlAction::RefreshDevices => serde_json::json!({ "action": "refresh_devices" }),
    };
    let escaped = escape_js_json(&payload.to_string());
    format!("window.__raloMacVideoControl && window.__raloMacVideoControl({escaped});")
}

#[cfg(any(target_os = "macos", test))]
fn serialize_video_control_state_js(state: &VideoCallControlState) -> String {
    let encode_devices = |items: &[VideoDeviceItem]| -> Vec<serde_json::Value> {
        items
            .iter()
            .map(|item| {
                serde_json::json!({
                    "id": item.id,
                    "label": item.label,
                    "transport": item.transport,
                })
            })
            .collect()
    };
    let payload = serde_json::json!({
        "mic": state.mic,
        "cam": state.cam,
        "speaker": state.speaker,
        "volume": state.volume,
        "busy": state.busy,
        "can_select_speaker": state.can_select_speaker,
        "selected": {
            "mic": state.selected_mic,
            "cam": state.selected_cam,
            "spk": state.selected_spk,
        },
        "devices": {
            "mic": encode_devices(&state.mic_devices),
            "cam": encode_devices(&state.cam_devices),
            "spk": encode_devices(&state.spk_devices),
        },
    });
    let escaped = escape_js_json(&payload.to_string());
    format!("window.__raloMacVideoState && window.__raloMacVideoState({escaped});")
}

#[cfg(any(target_os = "macos", test))]
fn serialize_video_ui_action_js(action: &VideoUiAction) -> String {
    let action_str = match action {
        VideoUiAction::Swap => "swap",
        VideoUiAction::Fullscreen => "fullscreen",
    };
    format!("window.__raloMacVideoUiAction && window.__raloMacVideoUiAction(\"{action_str}\");")
}

#[cfg(any(target_os = "macos", test))]
fn parse_ipc_command(raw: &str) -> Option<VideoWindowCommand> {
    let val = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    match val.get("type").and_then(|v| v.as_str())? {
        "open_video_window" => {
            let call_id = sanitize_call_id(val.get("call_id").and_then(|v| v.as_str())?)?;
            let account = match val.get("account") {
                None | Some(serde_json::Value::Null) => None,
                Some(v) => {
                    let s = v.as_str()?;
                    if s.trim().is_empty() {
                        None
                    } else {
                        Some(sanitize_account_id(s)?)
                    }
                }
            };
            let title = format_video_window_title(
                val.get("title").and_then(|v| v.as_str()).unwrap_or(""),
            );
            Some(VideoWindowCommand::Open {
                call_id,
                title,
                account,
            })
        }
        "update_video_window" => {
            let call_id = sanitize_call_id(val.get("call_id").and_then(|v| v.as_str())?)?;
            let title = format_video_window_title(
                val.get("title").and_then(|v| v.as_str()).unwrap_or(""),
            );
            Some(VideoWindowCommand::Update { call_id, title })
        }
        "focus_video_window" => Some(VideoWindowCommand::Focus),
        "close_video_window" => Some(VideoWindowCommand::Close { notify_main: false }),
        "dock_video_window" => Some(VideoWindowCommand::Close { notify_main: true }),
        "call_control" => {
            let action = match val.get("action").and_then(|v| v.as_str())? {
                "toggle_mic" => CallControlAction::ToggleMic,
                "toggle_cam" => CallControlAction::ToggleCam,
                "toggle_speaker" => CallControlAction::ToggleSpeaker,
                "hangup" => CallControlAction::Hangup,
                "request_state" => CallControlAction::RequestState,
                "refresh_devices" => CallControlAction::RefreshDevices,
                "set_volume" => {
                    let raw_level = val.get("level").and_then(|v| v.as_f64())?;
                    if !raw_level.is_finite() {
                        return None;
                    }
                    let level = raw_level.clamp(0.0_f64, 300.0_f64).round() as u16;
                    CallControlAction::SetVolume { level }
                }
                "select_device" => {
                    let kind = sanitize_device_kind(val.get("kind").and_then(|v| v.as_str())?)?;
                    let raw_device_id = val.get("device_id").and_then(|v| v.as_str())?;
                    let device_id = sanitize_control_text(raw_device_id.trim(), 256);
                    let label = sanitize_control_text(
                        val.get("label").and_then(|v| v.as_str()).unwrap_or(""),
                        256,
                    );
                    CallControlAction::SelectDevice {
                        kind,
                        device_id,
                        label,
                    }
                }
                _ => return None,
            };
            Some(VideoWindowCommand::CallControl(action))
        }
        "sync_video_state" => val
            .get("state")
            .and_then(parse_video_control_state)
            .map(VideoWindowCommand::SyncState),
        "video_window_action" => {
            let action = match val.get("action").and_then(|v| v.as_str())? {
                "swap" => VideoUiAction::Swap,
                "fullscreen" => VideoUiAction::Fullscreen,
                _ => return None,
            };
            Some(VideoWindowCommand::UiAction(action))
        }
        _ => None,
    }
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
struct VideoWindowBounds {
    width: f64,
    height: f64,
    x: Option<f64>,
    y: Option<f64>,
}

#[cfg(any(target_os = "macos", test))]
impl VideoWindowBounds {
    fn default_bounds() -> Self {
        Self {
            width: VIDEO_WINDOW_DEFAULT_WIDTH,
            height: VIDEO_WINDOW_DEFAULT_HEIGHT,
            x: None,
            y: None,
        }
    }

    fn sanitized(self) -> Self {
        let width = if self.width.is_finite() {
            self.width
                .clamp(VIDEO_WINDOW_MIN_WIDTH, VIDEO_WINDOW_MAX_WIDTH)
        } else {
            VIDEO_WINDOW_DEFAULT_WIDTH
        };
        let height = if self.height.is_finite() {
            self.height
                .clamp(VIDEO_WINDOW_MIN_HEIGHT, VIDEO_WINDOW_MAX_HEIGHT)
        } else {
            VIDEO_WINDOW_DEFAULT_HEIGHT
        };
        let valid_coord = |v: Option<f64>| -> Option<f64> {
            v.filter(|c| c.is_finite() && (-10000.0..=10000.0).contains(c))
        };
        let (x, y) = match (valid_coord(self.x), valid_coord(self.y)) {
            (Some(x), Some(y)) => (Some(x), Some(y)),
            _ => (None, None),
        };
        Self { width, height, x, y }
    }
}

#[cfg(any(target_os = "macos", test))]
fn parse_video_window_bounds(raw: &str) -> VideoWindowBounds {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return VideoWindowBounds::default_bounds();
    };
    let width = val
        .get("width")
        .and_then(|v| v.as_f64())
        .unwrap_or(VIDEO_WINDOW_DEFAULT_WIDTH);
    let height = val
        .get("height")
        .and_then(|v| v.as_f64())
        .unwrap_or(VIDEO_WINDOW_DEFAULT_HEIGHT);
    let x = val.get("x").and_then(|v| v.as_f64());
    let y = val.get("y").and_then(|v| v.as_f64());
    VideoWindowBounds { width, height, x, y }.sanitized()
}

#[cfg(any(target_os = "macos", test))]
fn serialize_video_window_bounds(bounds: VideoWindowBounds) -> String {
    let b = bounds.sanitized();
    serde_json::json!({
        "width": b.width,
        "height": b.height,
        "x": b.x,
        "y": b.y,
    })
    .to_string()
}

#[cfg(any(target_os = "macos", test))]
fn load_video_window_bounds(data_dir: &Path) -> VideoWindowBounds {
    let path = data_dir.join(VIDEO_WINDOW_BOUNDS_FILE);
    match std::fs::read_to_string(path) {
        Ok(raw) => parse_video_window_bounds(&raw),
        Err(_) => VideoWindowBounds::default_bounds(),
    }
}

#[cfg(any(target_os = "macos", test))]
fn save_video_window_bounds(data_dir: &Path, bounds: VideoWindowBounds) {
    let path = data_dir.join(VIDEO_WINDOW_BOUNDS_FILE);
    let json = serialize_video_window_bounds(bounds);
    let _ = std::fs::write(path, json);
}

/// P3-2 (RALO-TRIEN-KHAI-1-14): bảng chính sách quyền media cho WKWebView.
///
/// Camera/microphone LUÔN hỏi người dùng (Prompt). Wry không đặt permission
/// handler thì tự cấp quyền (Grant) — xem `wry::wkwebview::class::
/// wry_web_view_ui_delegate` (`request_media_capture_permission`: không có
/// handler → `WKPermissionDecision::Grant`; `PermissionResponse::Default` →
/// `WKPermissionDecision::Prompt`). Vì vậy handler là bắt buộc và không có
/// nhánh nào được trả Allow: enum này không có biến thể Allow nên chính sách
/// không thể vô tình cấp quyền từ mã.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaPermissionDecision {
    /// Hỏi người dùng bằng hộp thoại native của WebKit.
    Prompt,
    /// Hành vi mặc định của nền tảng (các loại quyền không phải media).
    Default,
}

#[cfg(any(target_os = "macos", test))]
fn media_permission_decision(kind: &str) -> MediaPermissionDecision {
    match kind {
        "camera" | "microphone" => MediaPermissionDecision::Prompt,
        _ => MediaPermissionDecision::Default,
    }
}

#[cfg(any(target_os = "macos", test))]
fn media_permission_requires_prompt(kind: &str) -> bool {
    media_permission_decision(kind) == MediaPermissionDecision::Prompt
}

/// P3-2: IPC báo quyền camera/mic bị từ chối ở tầng WKWebView.
/// Chỉ nhận kind "cam"/"mic"; mọi giá trị khác → None (không ghi log rác).
#[cfg(any(target_os = "macos", test))]
fn parse_permission_denied_ipc(val: &serde_json::Value) -> Option<&'static str> {
    if val.get("type").and_then(|v| v.as_str())? != "mac_permission_denied" {
        return None;
    }
    match val.get("kind").and_then(|v| v.as_str()) {
        Some("cam") => Some("cam"),
        Some("mic") => Some("mic"),
        _ => None,
    }
}

/// P3-2: dịch bảng chính sách thuần sang `wry::PermissionResponse`.
/// Trên macOS, `Default` → `WKPermissionDecision::Prompt` nên cả Prompt lẫn
/// Default đều dịch thành Default; không có đường nào dịch thành Allow.
#[cfg(target_os = "macos")]
fn permission_response_for(kind: wry::PermissionKind) -> wry::PermissionResponse {
    let decision = match kind {
        wry::PermissionKind::Camera => media_permission_decision("camera"),
        wry::PermissionKind::Microphone => media_permission_decision("microphone"),
        _ => media_permission_decision("other"),
    };
    match decision {
        MediaPermissionDecision::Prompt | MediaPermissionDecision::Default => {
            wry::PermissionResponse::Default
        }
    }
}

/// Mở URL ngoài bằng `/usr/bin/open` và THU HỒI tiến trình con (wait ở luồng riêng, `open` thoát sau vài ms) —
/// trước đây `.spawn()` rồi bỏ `Child` ⇒ mỗi lần bấm liên kết để lại một tiến trình zombie tới khi ứng dụng thoát.
#[cfg(target_os = "macos")]
fn open_external(url: &str) {
    if let Ok(mut child) = std::process::Command::new("/usr/bin/open").arg("--").arg(url).spawn() {
        let _ = std::thread::Builder::new().name("zrs-open-reap".into()).spawn(move || { let _ = child.wait(); });
    }
}

#[cfg(target_os = "macos")]
use tao::{
    dpi::{LogicalPosition, LogicalSize, Position, Size},
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
    window::{Window, WindowBuilder},
};
#[cfg(target_os = "macos")]
use wry::{NewWindowResponse, WebViewBuilder};

#[cfg(target_os = "macos")]
#[derive(Debug, Clone)]
enum AppEvent {
    VideoWindow(VideoWindowCommand),
}

#[cfg(target_os = "macos")]
struct VideoWindow {
    // Khai báo webview trước window để WKWebView được giải phóng trước NSWindow.
    webview: wry::WebView,
    window: Window,
    call_id: String,
    account: Option<String>,
}

#[cfg(target_os = "macos")]
fn run_macos_app() -> Result<(), Box<dyn std::error::Error>> {
    use std::net::SocketAddr;

    // 1. Xác định thư mục dữ liệu chuẩn macOS: ~/Library/Application Support/zalo-rs
    let data_dir = match std::env::var("ZALO_PC_DATA_DIR") {
        Ok(dir) if !dir.trim().is_empty() => PathBuf::from(dir.trim()),
        _ => {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join("Library").join("Application Support").join("zalo-rs")
        }
    };
    std::fs::create_dir_all(&data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700));
    }

    // 2. Sinh khóa phiên ngẫu nhiên (32 bytes hex) trao trực tiếp cho webview
    let mut random_bytes = [0u8; 32];
    getrandom::fill(&mut random_bytes).map_err(|e| format!("Không lấy được entropy: {e}"))?;
    let personal_token = random_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();

    // 3. Khởi tạo runtime Tokio nền cho máy chủ Axum
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    // 4. Mở listener trên loopback cổng tự do 127.0.0.1:0
    let requested_port = std::env::var("ZALO_PC_PORT").ok().and_then(|p| p.parse::<u16>().ok()).unwrap_or(0);
    let (actual_port, server_handle) = runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", requested_port)).await?;
        let addr = listener.local_addr()?;
        let port = addr.port();

        let data_dir_str = data_dir.to_str().unwrap_or("./data").to_owned();
        let personal_tok_clone = personal_token.clone();

        let config = zalo_rs::config::Config::from_values(move |key| match key {
            "ZALO_PC_PERSONAL_MODE" => Some("1".into()),
            "ZALO_PC_PERSONAL_TOKEN" => Some(personal_tok_clone.clone()),
            "ZALO_PC_HOST" => Some("127.0.0.1".into()),
            "ZALO_PC_PORT" => Some(port.to_string()),
            "ZALO_PC_DATA_DIR" => Some(data_dir_str.clone()),
            "ZALO_PC_UI" => Some("1".into()),
            "ZALO_PC_DESKTOP" => Some("macos".into()),
            "ZALO_PC_NATIVE_APP" => Some("1".into()),
            _ => std::env::var(key).ok(),
        }).map_err(std::io::Error::other)?;

        let app = zalo_rs::router(config);
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await;
        });

        Ok::<_, Box<dyn std::error::Error>>((port, handle))
    })?;

    // 5. Khởi tạo Event Loop của Tao và cửa sổ chính
    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    let main_proxy = event_loop.create_proxy();
    let video_proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Ralo")
        .with_inner_size(Size::Logical(LogicalSize::new(1280.0, 760.0)))
        .with_min_inner_size(Size::Logical(LogicalSize::new(920.0, 600.0)))
        .build(&event_loop)?;
    let main_window_id = window.id();

    // 6. Khởi tạo Wry WebView trỏ vào loopback kèm token phiên
    let start_url = format!("http://127.0.0.1:{actual_port}/?token={personal_token}");
    let webview = WebViewBuilder::new()
        .with_url(&start_url)
        .with_devtools(cfg!(debug_assertions))
        .with_autoplay(true)
        .with_clipboard(true)
        // P3-2: camera/mic luôn hỏi người dùng (Prompt), không tự cấp.
        .with_permission_handler(permission_response_for)
        .with_navigation_handler(move |url| {
            if is_allowed_webview_url(&url, actual_port) {
                true
            } else {
                if is_external_openable_url(&url, actual_port) {
                    open_external(&url);
                }
                false
            }
        })
        .with_new_window_req_handler(move |url, _features| {
            if is_external_openable_url(&url, actual_port) {
                open_external(&url);
            }
            NewWindowResponse::Deny
        })
        .with_download_started_handler(move |url, path| {
            if !is_downloadable_url(&url, actual_port) {
                return false;
            }
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            let downloads_dir = PathBuf::from(home).join("Downloads");
            let _ = std::fs::create_dir_all(&downloads_dir);
            *path = resolve_download_path(&downloads_dir, path);
            true
        })
        .with_ipc_handler(move |req| {
            if !is_local_origin(&req.uri().to_string(), actual_port) {
                return;
            }
            // P3-2: webui báo quyền camera/mic bị từ chối ở tầng WKWebView —
            // chỉ ghi log, không tự cấp lại quyền.
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(req.body()) {
                if let Some(kind) = parse_permission_denied_ipc(&val) {
                    eprintln!(
                        "Ralo macOS: quyền {kind} bị từ chối ở tầng WKWebView (người dùng không cho phép)"
                    );
                    return;
                }
            }
            if let Some(cmd) = parse_ipc_command(req.body()) {
                if matches!(
                    cmd,
                    VideoWindowCommand::Open { .. }
                        | VideoWindowCommand::Update { .. }
                        | VideoWindowCommand::Focus
                        | VideoWindowCommand::Close { .. }
                        | VideoWindowCommand::SyncState(_)
                        | VideoWindowCommand::UiAction(_)
                ) {
                    let _ = main_proxy.send_event(AppEvent::VideoWindow(cmd));
                }
            }
        })
        .build(&window)?;

    let mut video_win: Option<VideoWindow> = None;
    let mut video_bounds = load_video_window_bounds(&data_dir);

    // 7. Vòng lặp sự kiện: Đóng cửa sổ chính = Ẩn xuống nền; Bấm Dock/Reopen = Hiện lại;
    //    quản lý cửa sổ gọi video độc lập qua UserEvent.
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                // Đảm bảo cửa sổ hiển thị và có focus khi bắt đầu
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(AppEvent::VideoWindow(cmd)) => match cmd {
                VideoWindowCommand::Open {
                    call_id,
                    title,
                    account,
                } => {
                    if let Some(video_url) = build_video_window_url(
                        actual_port,
                        &call_id,
                        &personal_token,
                        account.as_deref(),
                    ) {
                        if let Some(vw) = video_win.as_mut() {
                            vw.window.set_title(&title);
                            if vw.call_id != call_id || vw.account != account {
                                let _ = vw.webview.load_url(&video_url);
                                vw.call_id = call_id;
                                vw.account = account;
                            }
                            vw.window.set_visible(true);
                            vw.window.set_focus();
                        } else {
                            match build_video_window(
                                target,
                                &title,
                                &video_url,
                                call_id,
                                account,
                                video_bounds,
                                actual_port,
                                video_proxy.clone(),
                            ) {
                                Ok(vw) => {
                                    vw.window.set_visible(true);
                                    vw.window.set_focus();
                                    video_win = Some(vw);
                                }
                                Err(_) => {
                                    let _ = webview.evaluate_script(
                                        "window.__raloMacVideoWindowClosed && window.__raloMacVideoWindowClosed('error');",
                                    );
                                }
                            }
                        }
                    } else {
                        let _ = webview.evaluate_script(
                            "window.__raloMacVideoWindowClosed && window.__raloMacVideoWindowClosed('error');",
                        );
                    }
                }
                VideoWindowCommand::Update { call_id, title } => {
                    if let Some(vw) = video_win.as_ref() {
                        if vw.call_id == call_id {
                            vw.window.set_title(&title);
                        }
                    }
                }
                VideoWindowCommand::Focus => {
                    if let Some(vw) = video_win.as_ref() {
                        vw.window.set_visible(true);
                        vw.window.set_focus();
                    }
                }
                VideoWindowCommand::Close { notify_main } => {
                    cleanup_video_window(&mut video_win, &mut video_bounds, &data_dir);
                    if notify_main {
                        let _ = webview.evaluate_script(
                            "window.__raloMacVideoWindowClosed && window.__raloMacVideoWindowClosed('user');",
                        );
                        window.set_visible(true);
                        window.set_focus();
                    }
                }
                VideoWindowCommand::CallControl(action) => {
                    let _ = webview.evaluate_script(&serialize_call_control_js(&action));
                }
                VideoWindowCommand::SyncState(state) => {
                    if let Some(vw) = video_win.as_ref() {
                        let _ = vw
                            .webview
                            .evaluate_script(&serialize_video_control_state_js(&state));
                    }
                }
                VideoWindowCommand::UiAction(action) => {
                    if let Some(vw) = video_win.as_ref() {
                        if matches!(action, VideoUiAction::Fullscreen) {
                            vw.window.set_visible(true);
                            vw.window.set_focus();
                        }
                        let _ = vw
                            .webview
                            .evaluate_script(&serialize_video_ui_action_js(&action));
                    }
                }
            },
            Event::WindowEvent {
                window_id,
                event: win_event,
                ..
            } => {
                if window_id == main_window_id {
                    if let WindowEvent::CloseRequested = win_event {
                        // YÊU CẦU CỐT LÕI: Đóng cửa sổ mà chưa thoát thì vẫn nhận tin
                        // Không dừng tiến trình, chỉ ẩn cửa sổ
                        window.set_visible(false);
                    }
                } else if video_win
                    .as_ref()
                    .is_some_and(|vw| vw.window.id() == window_id)
                {
                    match win_event {
                        WindowEvent::CloseRequested => {
                            cleanup_video_window(&mut video_win, &mut video_bounds, &data_dir);
                            let _ = webview.evaluate_script(
                                "window.__raloMacVideoWindowClosed && window.__raloMacVideoWindowClosed('user');",
                            );
                        }
                        WindowEvent::Resized(_) | WindowEvent::Moved(_) => {
                            if let Some(vw) = video_win.as_ref() {
                                video_bounds =
                                    capture_video_window_bounds(&vw.window, video_bounds);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Event::Reopen { .. } => {
                // Khi người dùng bấm lại vào icon Zalo trên Dock
                window.set_visible(true);
                window.set_focus();
            }
            Event::LoopDestroyed => {
                cleanup_video_window(&mut video_win, &mut video_bounds, &data_dir);
                server_handle.abort();
            }
            _ => {
                let _ = &webview;
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn capture_video_window_bounds(window: &Window, prev: VideoWindowBounds) -> VideoWindowBounds {
    let scale = window.scale_factor();
    let inner = window.inner_size().to_logical::<f64>(scale);
    let pos = window
        .outer_position()
        .ok()
        .map(|p| p.to_logical::<f64>(scale));
    VideoWindowBounds {
        width: inner.width,
        height: inner.height,
        x: pos.as_ref().map(|p| p.x).or(prev.x),
        y: pos.as_ref().map(|p| p.y).or(prev.y),
    }
    .sanitized()
}

#[cfg(target_os = "macos")]
fn cleanup_video_window(
    video_win: &mut Option<VideoWindow>,
    video_bounds: &mut VideoWindowBounds,
    data_dir: &Path,
) {
    if let Some(vw) = video_win.take() {
        *video_bounds = capture_video_window_bounds(&vw.window, *video_bounds);
        save_video_window_bounds(data_dir, *video_bounds);
        let _ = vw.webview.load_url("about:blank");
        drop(vw);
    }
}

#[cfg(target_os = "macos")]
fn build_video_window(
    target: &EventLoopWindowTarget<AppEvent>,
    title: &str,
    video_url: &str,
    call_id: String,
    account: Option<String>,
    bounds: VideoWindowBounds,
    child_port: u16,
    child_proxy: EventLoopProxy<AppEvent>,
) -> Result<VideoWindow, Box<dyn std::error::Error>> {
    let sanitized = bounds.sanitized();
    let mut builder = WindowBuilder::new()
        .with_title(title)
        .with_resizable(true)
        .with_inner_size(Size::Logical(LogicalSize::new(
            sanitized.width,
            sanitized.height,
        )))
        .with_min_inner_size(Size::Logical(LogicalSize::new(
            VIDEO_WINDOW_MIN_WIDTH,
            VIDEO_WINDOW_MIN_HEIGHT,
        )));
    if let (Some(x), Some(y)) = (sanitized.x, sanitized.y) {
        builder = builder.with_position(Position::Logical(LogicalPosition::new(x, y)));
    }
    let video_window = builder.build(target)?;
    let webview = WebViewBuilder::new()
        .with_url(video_url)
        .with_devtools(cfg!(debug_assertions))
        .with_autoplay(true)
        .with_clipboard(true)
        // P3-2: camera/mic luôn hỏi người dùng (Prompt), không tự cấp.
        .with_permission_handler(permission_response_for)
        .with_navigation_handler(move |url| {
            let trimmed = url.trim();
            trimmed.eq_ignore_ascii_case("about:blank")
                || is_allowed_video_window_url(trimmed, child_port)
        })
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_ipc_handler(move |req| {
            if !is_local_origin(&req.uri().to_string(), child_port) {
                return;
            }
            if let Some(cmd) = parse_ipc_command(req.body()) {
                if matches!(
                    cmd,
                    VideoWindowCommand::Close { .. } | VideoWindowCommand::CallControl(_)
                ) {
                    let _ = child_proxy.send_event(AppEvent::VideoWindow(cmd));
                }
            }
        })
        .build(&video_window)?;

    Ok(VideoWindow {
        webview,
        window: video_window,
        call_id,
        account,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "zalo-rs-macos-test-{label}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn allowed_webview_url_accepts_local_and_internal_schemes_only() {
        assert!(is_allowed_webview_url("about:blank", 4123));
        assert!(is_allowed_webview_url("ABOUT:BLANK", 4123));
        assert!(is_allowed_webview_url("blob:http://127.0.0.1:4123/abc", 4123));
        assert!(is_allowed_webview_url("data:image/png;base64,AAAA", 4123));
        assert!(is_allowed_webview_url("http://127.0.0.1:4123", 4123));
        assert!(is_allowed_webview_url("http://127.0.0.1:4123/?token=secret", 4123));
        assert!(is_allowed_webview_url("http://127.0.0.1:4123#frag", 4123));

        assert!(!is_allowed_webview_url("http://127.0.0.1:41230/", 4123));
        assert!(!is_allowed_webview_url("http://127.0.0.1:9999/", 4123));
        assert!(!is_allowed_webview_url("https://example.com", 4123));
        assert!(!is_allowed_webview_url("javascript:alert(1)", 4123));
        assert!(!is_allowed_webview_url("file:///etc/passwd", 4123));
        assert!(!is_allowed_webview_url("smb://nas/share", 4123));
        assert!(!is_allowed_webview_url("ssh://host", 4123));
    }

    #[test]
    fn external_openable_url_allows_safe_external_and_rejects_local_or_unsafe() {
        assert!(is_external_openable_url("https://zalo.me", 4123));
        assert!(is_external_openable_url("HTTPS://example.com/a?b=1", 4123));
        assert!(is_external_openable_url("mailto:user@example.com", 4123));
        assert!(is_external_openable_url("MAILTO:user@example.com", 4123));
        assert!(is_external_openable_url("http://example.com/page", 4123));

        assert!(!is_external_openable_url("http://127.0.0.1:4123", 4123));
        assert!(!is_external_openable_url("http://127.0.0.1:4123/?token=secret", 4123));
        assert!(!is_external_openable_url("javascript:alert(1)", 4123));
        assert!(!is_external_openable_url("file:///etc/passwd", 4123));
        assert!(!is_external_openable_url("data:text/html,hi", 4123));
        assert!(!is_external_openable_url("smb://nas/share", 4123));
        assert!(!is_external_openable_url("ssh://user@host", 4123));
        assert!(!is_external_openable_url("about:blank", 4123));
        assert!(!is_external_openable_url("blob:https://example.com/1", 4123));
    }

    #[test]
    fn downloadable_url_accepts_expected_schemes_and_rejects_unsafe() {
        assert!(is_downloadable_url("http://127.0.0.1:4123/api/media/1", 4123));
        assert!(is_downloadable_url("blob:http://127.0.0.1:4123/123", 4123));
        assert!(is_downloadable_url("https://cdn.example.com/file.pdf", 4123));
        assert!(is_downloadable_url("http://example.com/file.zip", 4123));

        assert!(!is_downloadable_url("javascript:alert(1)", 4123));
        assert!(!is_downloadable_url("file:///etc/passwd", 4123));
        assert!(!is_downloadable_url("data:text/plain,abc", 4123));
        assert!(!is_downloadable_url("smb://nas/file", 4123));
        assert!(!is_downloadable_url("ssh://host/file", 4123));
    }

    #[test]
    fn unique_and_resolve_download_path_sanitize_and_avoid_clobbering() {
        let guard = TempDirGuard::new("downloads");
        let dir = &guard.0;

        let first = unique_download_path(dir, "photo.png");
        assert_eq!(first, dir.join("photo.png"));
        std::fs::write(&first, b"1").expect("write first");

        let second = unique_download_path(dir, "photo.png");
        assert_eq!(second, dir.join("photo (1).png"));
        std::fs::write(&second, b"2").expect("write second");

        let third = unique_download_path(dir, "photo.png");
        assert_eq!(third, dir.join("photo (2).png"));

        let readme = unique_download_path(dir, "README");
        assert_eq!(readme, dir.join("README"));
        std::fs::write(&readme, b"r").expect("write readme");
        assert_eq!(unique_download_path(dir, "README"), dir.join("README (1)"));

        assert_eq!(unique_download_path(dir, ""), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, "."), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, ".."), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, "foo\\bar.png"), dir.join("ralo-download"));
        assert_eq!(unique_download_path(dir, "../../secret.txt"), dir.join("secret.txt"));

        assert_eq!(
            resolve_download_path(dir, Path::new("/Users/test/tmp/report.pdf")),
            dir.join("report.pdf")
        );
        assert_eq!(
            resolve_download_path(dir, Path::new("/Users/test/tmp/photo.png")),
            dir.join("photo (2).png")
        );
        assert_eq!(
            resolve_download_path(dir, Path::new("..")),
            dir.join("ralo-download")
        );
    }

    #[test]
    fn allowed_video_window_url_restricts_to_call_video_on_local_port() {
        assert!(is_allowed_video_window_url(
            "http://127.0.0.1:4123/call-video",
            4123
        ));
        assert!(is_allowed_video_window_url(
            "  http://127.0.0.1:4123/call-video?call_id=42&token=abc#frag  ",
            4123
        ));
        assert!(is_allowed_video_window_url(
            "http://127.0.0.1:4123/call-video#section",
            4123
        ));

        assert!(!is_allowed_video_window_url(
            "http://127.0.0.1:4123/",
            4123
        ));
        assert!(!is_allowed_video_window_url(
            "http://127.0.0.1:4123/call-video/extra",
            4123
        ));
        assert!(!is_allowed_video_window_url(
            "http://127.0.0.1:4123/call-video2",
            4123
        ));
        assert!(!is_allowed_video_window_url(
            "http://127.0.0.1:41230/call-video",
            4123
        ));
        assert!(!is_allowed_video_window_url(
            "http://127.0.0.1:9999/call-video",
            4123
        ));
        assert!(!is_allowed_video_window_url(
            "https://example.com/call-video",
            4123
        ));
        assert!(!is_allowed_video_window_url("about:blank", 4123));
        assert!(!is_allowed_video_window_url("javascript:alert(1)", 4123));
    }

    #[test]
    fn build_video_window_url_validates_inputs_and_prevents_injection() {
        assert_eq!(
            build_video_window_url(4123, " 42 ", "tok_1-A", None),
            Some("http://127.0.0.1:4123/call-video?call_id=42&token=tok_1-A".to_owned())
        );
        assert_eq!(
            build_video_window_url(4123, "42", "tok_1-A", Some("   ")),
            Some("http://127.0.0.1:4123/call-video?call_id=42&token=tok_1-A".to_owned())
        );
        assert_eq!(
            build_video_window_url(4123, "42", "tok_1-A", Some(" acc_01-z ")),
            Some(
                "http://127.0.0.1:4123/call-video?call_id=42&account=acc_01-z&token=tok_1-A"
                    .to_owned()
            )
        );

        assert_eq!(build_video_window_url(4123, "", "tok", None), None);
        assert_eq!(build_video_window_url(4123, "0", "tok", None), None);
        assert_eq!(build_video_window_url(4123, "000", "tok", None), None);
        assert_eq!(build_video_window_url(4123, "42&x=1", "tok", None), None);
        assert_eq!(
            build_video_window_url(4123, "000000000000000000001", "tok", None),
            None
        );
        assert_eq!(build_video_window_url(4123, "42", "", None), None);
        assert_eq!(build_video_window_url(4123, "42", "tok&admin=1", None), None);
        assert_eq!(
            build_video_window_url(4123, "42", "tok", Some("acc&token=evil")),
            None
        );
        let too_long_account = "a".repeat(65);
        assert_eq!(
            build_video_window_url(4123, "42", "tok", Some(&too_long_account)),
            None
        );
    }

    #[test]
    fn format_video_window_title_sanitizes_control_chars_and_truncates() {
        assert_eq!(
            format_video_window_title(""),
            "Cuộc gọi video — Ralo"
        );
        assert_eq!(
            format_video_window_title("  \n\t\r  "),
            "Cuộc gọi video — Ralo"
        );
        assert_eq!(
            format_video_window_title("  Nguyen\nVan\tA  "),
            "Video · Nguyen Van A — Ralo"
        );

        let long_name = "x".repeat(120);
        let formatted = format_video_window_title(&long_name);
        let expected = format!("Video · {} — Ralo", "x".repeat(80));
        assert_eq!(formatted, expected);
    }

    #[test]
    fn parse_ipc_command_validates_supported_messages() {
        let open_msg = serde_json::json!({
            "type": "open_video_window",
            "call_id": " 123 ",
            "title": "Alice\nBob",
            "account": " acc_9 ",
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&open_msg),
            Some(VideoWindowCommand::Open {
                call_id: "123".to_owned(),
                title: "Video · Alice Bob — Ralo".to_owned(),
                account: Some("acc_9".to_owned()),
            })
        );

        let open_null_account = serde_json::json!({
            "type": "open_video_window",
            "call_id": "77",
            "account": null,
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&open_null_account),
            Some(VideoWindowCommand::Open {
                call_id: "77".to_owned(),
                title: "Cuộc gọi video — Ralo".to_owned(),
                account: None,
            })
        );

        let open_bad_account_type = serde_json::json!({
            "type": "open_video_window",
            "call_id": "77",
            "account": 123,
        })
        .to_string();
        assert_eq!(parse_ipc_command(&open_bad_account_type), None);

        let open_bad_account_chars = serde_json::json!({
            "type": "open_video_window",
            "call_id": "77",
            "account": "bad&x=1",
        })
        .to_string();
        assert_eq!(parse_ipc_command(&open_bad_account_chars), None);

        let update_msg = serde_json::json!({
            "type": "update_video_window",
            "call_id": "88",
            "title": "Group Call",
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&update_msg),
            Some(VideoWindowCommand::Update {
                call_id: "88".to_owned(),
                title: "Video · Group Call — Ralo".to_owned(),
            })
        );

        let focus_msg = serde_json::json!({ "type": "focus_video_window" }).to_string();
        assert_eq!(parse_ipc_command(&focus_msg), Some(VideoWindowCommand::Focus));

        let close_msg = serde_json::json!({ "type": "close_video_window" }).to_string();
        assert_eq!(
            parse_ipc_command(&close_msg),
            Some(VideoWindowCommand::Close { notify_main: false })
        );

        let dock_msg = serde_json::json!({ "type": "dock_video_window" }).to_string();
        assert_eq!(
            parse_ipc_command(&dock_msg),
            Some(VideoWindowCommand::Close { notify_main: true })
        );

        let unknown_msg = serde_json::json!({ "type": "exec_shell" }).to_string();
        assert_eq!(parse_ipc_command(&unknown_msg), None);
        assert_eq!(parse_ipc_command("not-json"), None);
    }

    #[test]
    fn video_window_bounds_sanitizes_and_persists_in_temp_dir() {
        let defaults = VideoWindowBounds::default_bounds();
        assert_eq!(defaults.width, VIDEO_WINDOW_DEFAULT_WIDTH);
        assert_eq!(defaults.height, VIDEO_WINDOW_DEFAULT_HEIGHT);
        assert_eq!(defaults.x, None);
        assert_eq!(defaults.y, None);

        let clamped = VideoWindowBounds {
            width: 100.0,
            height: 9999.0,
            x: Some(120.5),
            y: Some(240.0),
        }
        .sanitized();
        assert_eq!(clamped.width, VIDEO_WINDOW_MIN_WIDTH);
        assert_eq!(clamped.height, VIDEO_WINDOW_MAX_HEIGHT);
        assert_eq!(clamped.x, Some(120.5));
        assert_eq!(clamped.y, Some(240.0));

        let bad_numbers = VideoWindowBounds {
            width: f64::NAN,
            height: f64::INFINITY,
            x: Some(20000.0),
            y: Some(50.0),
        }
        .sanitized();
        assert_eq!(bad_numbers.width, VIDEO_WINDOW_DEFAULT_WIDTH);
        assert_eq!(bad_numbers.height, VIDEO_WINDOW_DEFAULT_HEIGHT);
        assert_eq!(bad_numbers.x, None);
        assert_eq!(bad_numbers.y, None);

        let partial_pos = VideoWindowBounds {
            width: 720.0,
            height: 540.0,
            x: Some(10.0),
            y: None,
        }
        .sanitized();
        assert_eq!(partial_pos.x, None);
        assert_eq!(partial_pos.y, None);

        assert_eq!(parse_video_window_bounds("corrupt"), defaults);

        let guard = TempDirGuard::new("video-bounds");
        let dir = &guard.0;
        assert_eq!(load_video_window_bounds(dir), defaults);

        let saved = VideoWindowBounds {
            width: 820.0,
            height: 610.0,
            x: Some(150.0),
            y: Some(90.0),
        };
        save_video_window_bounds(dir, saved);
        assert!(dir.join(VIDEO_WINDOW_BOUNDS_FILE).exists());
        assert_eq!(load_video_window_bounds(dir), saved);
    }

    #[test]
    fn parse_ipc_command_handles_call_control_actions_and_validation() {
        for (raw_action, expected) in [
            ("toggle_mic", CallControlAction::ToggleMic),
            ("toggle_cam", CallControlAction::ToggleCam),
            ("toggle_speaker", CallControlAction::ToggleSpeaker),
            ("hangup", CallControlAction::Hangup),
            ("request_state", CallControlAction::RequestState),
            ("refresh_devices", CallControlAction::RefreshDevices),
        ] {
            let msg = serde_json::json!({
                "type": "call_control",
                "action": raw_action,
            })
            .to_string();
            assert_eq!(
                parse_ipc_command(&msg),
                Some(VideoWindowCommand::CallControl(expected))
            );
        }

        let vol_low = serde_json::json!({
            "type": "call_control",
            "action": "set_volume",
            "level": -15.2,
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&vol_low),
            Some(VideoWindowCommand::CallControl(
                CallControlAction::SetVolume { level: 0_u16 }
            ))
        );

        let vol_mid = serde_json::json!({
            "type": "call_control",
            "action": "set_volume",
            "level": 149.6,
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&vol_mid),
            Some(VideoWindowCommand::CallControl(
                CallControlAction::SetVolume { level: 150_u16 }
            ))
        );

        let vol_high = serde_json::json!({
            "type": "call_control",
            "action": "set_volume",
            "level": 999.0,
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&vol_high),
            Some(VideoWindowCommand::CallControl(
                CallControlAction::SetVolume { level: 300_u16 }
            ))
        );

        let select_auto = serde_json::json!({
            "type": "call_control",
            "action": "select_device",
            "kind": "mic",
            "device_id": "   ",
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&select_auto),
            Some(VideoWindowCommand::CallControl(
                CallControlAction::SelectDevice {
                    kind: "mic".to_owned(),
                    device_id: String::new(),
                    label: String::new(),
                }
            ))
        );

        let select_sanitized = serde_json::json!({
            "type": "call_control",
            "action": "select_device",
            "kind": "spk",
            "device_id": "  dev\u{0007}-1  ",
            "label": format!("Headset\n{}", "a".repeat(300)),
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&select_sanitized),
            Some(VideoWindowCommand::CallControl(
                CallControlAction::SelectDevice {
                    kind: "spk".to_owned(),
                    device_id: "dev-1".to_owned(),
                    label: format!("Headset{}", "a".repeat(249)),
                }
            ))
        );

        for invalid_msg in [
            serde_json::json!({ "type": "call_control", "action": "exec" }),
            serde_json::json!({ "type": "call_control", "action": "set_volume" }),
            serde_json::json!({ "type": "call_control", "action": "set_volume", "level": null }),
            serde_json::json!({ "type": "call_control", "action": "set_volume", "level": "100" }),
            serde_json::json!({
                "type": "call_control",
                "action": "select_device",
                "kind": "screen",
                "device_id": "d1",
            }),
            serde_json::json!({
                "type": "call_control",
                "action": "select_device",
                "kind": "cam",
                "device_id": 42,
            }),
        ] {
            assert_eq!(parse_ipc_command(&invalid_msg.to_string()), None);
        }
    }

    #[test]
    fn parse_ipc_command_handles_sync_video_state_and_ui_actions() {
        let mut mic_list = Vec::new();
        mic_list.push(serde_json::json!({ "id": "   ", "label": "Ignored", "transport": "usb" }));
        for idx in 0..70 {
            mic_list.push(serde_json::json!({
                "id": format!(" mic-{idx}\n "),
                "label": format!("Mic\x00 {idx}"),
                "transport": "bluetooth-very-long-transport-descriptor-exceeding-32",
            }));
        }

        let sync_msg = serde_json::json!({
            "type": "sync_video_state",
            "state": {
                "mic": true,
                "cam": false,
                "speaker": true,
                "volume": 450.2,
                "busy": "speaker",
                "can_select_speaker": true,
                "selected": {
                    "mic": " mic-1\t",
                    "cam": "cam-1\u{0008}",
                    "spk": "spk-1",
                },
                "devices": {
                    "mic": mic_list,
                    "cam": [{ "id": "cam-1", "label": "FaceTime", "transport": "built-in" }],
                    "spk": [{ "id": "spk-1", "label": "Speakers", "transport": "built-in" }],
                },
            }
        })
        .to_string();

        let parsed = parse_ipc_command(&sync_msg);
        let Some(VideoWindowCommand::SyncState(state)) = parsed else {
            panic!("expected SyncState command");
        };
        assert!(state.mic);
        assert!(!state.cam);
        assert!(state.speaker);
        assert_eq!(state.volume, 300_u16);
        assert_eq!(state.busy, "speaker");
        assert!(state.can_select_speaker);
        assert_eq!(state.selected_mic, "mic-1");
        assert_eq!(state.selected_cam, "cam-1");
        assert_eq!(state.selected_spk, "spk-1");
        assert_eq!(state.mic_devices.len(), 63);
        assert_eq!(state.mic_devices[0].id, "mic-0");
        assert_eq!(state.mic_devices[0].label, "Mic 0");
        assert_eq!(state.mic_devices[0].transport.chars().count(), 32);
        assert_eq!(state.cam_devices.len(), 1);
        assert_eq!(state.spk_devices.len(), 1);

        let fallback_state = parse_video_control_state(&serde_json::json!({
            "volume": null,
            "busy": "invalid_busy",
        }))
        .expect("object state should parse with defaults");
        assert_eq!(fallback_state.volume, 100_u16);
        assert_eq!(fallback_state.busy, "");
        assert!(!fallback_state.mic);
        assert_eq!(parse_video_control_state(&serde_json::json!("not-an-object")), None);

        let non_finite = parse_video_control_state(&serde_json::json!({
            "volume": serde_json::Value::Null,
        }))
        .expect("null volume falls back to 100");
        assert_eq!(non_finite.volume, 100_u16);

        let swap_msg = serde_json::json!({
            "type": "video_window_action",
            "action": "swap",
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&swap_msg),
            Some(VideoWindowCommand::UiAction(VideoUiAction::Swap))
        );

        let fs_msg = serde_json::json!({
            "type": "video_window_action",
            "action": "fullscreen",
        })
        .to_string();
        assert_eq!(
            parse_ipc_command(&fs_msg),
            Some(VideoWindowCommand::UiAction(VideoUiAction::Fullscreen))
        );

        let bad_ui_msg = serde_json::json!({
            "type": "video_window_action",
            "action": "minimize",
        })
        .to_string();
        assert_eq!(parse_ipc_command(&bad_ui_msg), None);
    }

    #[test]
    fn serialize_js_helpers_format_and_escape_line_separators() {
        assert_eq!(
            escape_js_json("a\u{2028}b\u{2029}c"),
            "a\\u2028b\\u2029c"
        );

        let select_js = serialize_call_control_js(&CallControlAction::SelectDevice {
            kind: "mic".to_owned(),
            device_id: "id-1".to_owned(),
            label: "Line\u{2028}Sep\u{2029}".to_owned(),
        });
        assert!(select_js.starts_with("window.__raloMacVideoControl && window.__raloMacVideoControl("));
        assert!(select_js.ends_with(");"));
        assert!(!select_js.contains("\"type\""));
        assert!(select_js.contains("\\u2028"));
        assert!(select_js.contains("\\u2029"));

        let vol_js = serialize_call_control_js(&CallControlAction::SetVolume { level: 125_u16 });
        assert!(vol_js.contains("\"action\":\"set_volume\""));
        assert!(vol_js.contains("\"level\":125"));
        assert!(!vol_js.contains("\"type\""));

        let state_js = serialize_video_control_state_js(&VideoCallControlState {
            mic: true,
            cam: false,
            speaker: true,
            volume: 85_u16,
            busy: "cam".to_owned(),
            can_select_speaker: false,
            selected_mic: "m1\u{2028}".to_owned(),
            selected_cam: String::new(),
            selected_spk: String::new(),
            mic_devices: vec![VideoDeviceItem {
                id: "m1".to_owned(),
                label: "Built-in\u{2029}".to_owned(),
                transport: "internal".to_owned(),
            }],
            cam_devices: Vec::new(),
            spk_devices: Vec::new(),
        });
        assert!(state_js.starts_with("window.__raloMacVideoState && window.__raloMacVideoState("));
        assert!(state_js.ends_with(");"));
        assert!(state_js.contains("\\u2028"));
        assert!(state_js.contains("\\u2029"));
        assert!(state_js.contains("\"selected\":{"));
        assert!(state_js.contains("\"devices\":{"));

        assert_eq!(
            serialize_video_ui_action_js(&VideoUiAction::Swap),
            "window.__raloMacVideoUiAction && window.__raloMacVideoUiAction(\"swap\");"
        );
        assert_eq!(
            serialize_video_ui_action_js(&VideoUiAction::Fullscreen),
            "window.__raloMacVideoUiAction && window.__raloMacVideoUiAction(\"fullscreen\");"
        );
    }

    #[test]
    fn media_permission_decision_requires_prompt_for_camera_and_mic() {
        // P3-2: camera/mic LUÔN hỏi người dùng (Prompt), không bao giờ tự cấp.
        assert_eq!(
            media_permission_decision("camera"),
            MediaPermissionDecision::Prompt
        );
        assert_eq!(
            media_permission_decision("microphone"),
            MediaPermissionDecision::Prompt
        );
        // Các loại quyền khác dùng hành vi mặc định của nền tảng.
        for kind in ["geolocation", "notifications", "clipboard", "other", ""] {
            assert_eq!(
                media_permission_decision(kind),
                MediaPermissionDecision::Default,
                "kind {:?} phải dùng Default",
                kind
            );
        }
        // Bảng chính sách là duy nhất: chỉ camera + microphone được Prompt.
        assert!(media_permission_requires_prompt("camera"));
        assert!(media_permission_requires_prompt("microphone"));
        assert!(!media_permission_requires_prompt("geolocation"));
    }

    #[test]
    fn parse_permission_denied_ipc_accepts_only_cam_or_mic() {
        assert_eq!(
            parse_permission_denied_ipc(&serde_json::json!({
                "type": "mac_permission_denied",
                "kind": "cam",
            })),
            Some("cam")
        );
        assert_eq!(
            parse_permission_denied_ipc(&serde_json::json!({
                "type": "mac_permission_denied",
                "kind": "mic",
            })),
            Some("mic")
        );
        assert_eq!(
            parse_permission_denied_ipc(&serde_json::json!({
                "type": "mac_permission_denied",
                "kind": "screen",
            })),
            None
        );
        assert_eq!(
            parse_permission_denied_ipc(&serde_json::json!({
                "type": "mac_permission_denied",
            })),
            None
        );
        assert_eq!(
            parse_permission_denied_ipc(&serde_json::json!({
                "type": "close_video_window",
                "kind": "cam",
            })),
            None
        );
        assert_eq!(
            parse_permission_denied_ipc(&serde_json::json!("not-an-object")),
            None
        );
    }
}
