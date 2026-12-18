//! Ứng dụng Zalo macOS (.app) — Single process: embedded axum server + native WKWebView qua wry/tao.
//!
//! Chỉ biên dịch và chạy trên macOS khi bật feature `macos-app`.

#[cfg(any(target_os = "macos", test))]
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env_client = std::env::var("RALO_CLIENT").ok();
    let env_url = std::env::var("RALO_SERVER_URL").ok();
    match parse_launch_mode(&args, env_client.as_deref(), env_url.as_deref()) {
        LaunchMode::Client { cli_url } => run_macos_client(cli_url),
        LaunchMode::LocalServer => run_macos_app(),
    }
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

/// P3-7 (RALO-TRIEN-KHAI-1-14): vùng làm việc của một màn hình (tọa độ logic:
/// gốc trên-trái, đã trừ thanh menu + Dock). Runtime macOS lấy từ
/// `NSScreen::visibleFrame` (qua `MonitorHandleExtMacOS::ns_screen()`); khi
/// không lấy được thì dùng hình chữ nhật màn hình đầy đủ.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
struct WorkArea {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// P3-7: lọc đường dẫn thả từ Finder — chỉ giữ file thật đang tồn tại,
/// tối đa 64 file, giữ thứ tự, bỏ trùng. Thư mục và đường dẫn không tồn tại
/// bị loại (tránh stage nhầm / đọc nhầm).
#[cfg(any(target_os = "macos", test))]
fn sanitize_dropped_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut kept: Vec<PathBuf> = Vec::new();
    for p in paths {
        if kept.len() >= 64 {
            break;
        }
        if !p.is_file() || kept.contains(p) {
            continue;
        }
        kept.push(p.clone());
    }
    kept
}

/// P3-7: đổi các khung `visibleFrame` của Cocoa (gốc DƯỚI-trái của MÀN HÌNH CHÍNH, y hướng lên; mỗi phần tử là
/// `(x, y, rộng, cao)`) sang vùng làm việc gốc TRÊN-trái đúng như tao/`outer_position`: tao đổi bằng chiều cao màn hình
/// chính (`CGDisplay::main().pixels_high() - (y + h)`, tao-0.37.3 `platform_impl/macos/util/mod.rs`), nên gốc ở đây cũng
/// phải là chiều cao màn hình chính — KHÔNG phải mép trên cao nhất của mọi màn hình (màn phụ đặt phía trên màn chính sẽ
/// có y âm, đúng như tao báo). `primary_height` là `frame().size.height` của `NSScreen::screens()[0]`.
#[cfg(any(target_os = "macos", test))]
fn work_areas_from_cocoa(primary_height: f64, visible: &[(f64, f64, f64, f64)]) -> Vec<WorkArea> {
    visible
        .iter()
        .map(|&(x, y, width, height)| WorkArea {
            x,
            y: primary_height - (y + height),
            width,
            height,
        })
        .collect()
}

/// P3-7: vùng làm việc của mọi màn hình đang tồn tại (tọa độ logic, gốc
/// trên-trái của màn hình chính như tao). Lấy từ `NSScreen::visibleFrame` (đã
/// trừ thanh menu + Dock). Không lấy được marker luồng chính hoặc không có
/// màn hình nào -> rỗng (clamp giữ nguyên bounds).
#[cfg(target_os = "macos")]
fn current_work_areas() -> Vec<WorkArea> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = NSScreen::screens(mtm);
    // Phần tử đầu của NSScreen.screens là màn hình chính (có thanh menu) — cùng màn hình với CGDisplay::main().
    let Some(primary) = screens.iter().next() else {
        return Vec::new();
    };
    let primary_height = primary.frame().size.height;
    let visible: Vec<(f64, f64, f64, f64)> = screens
        .iter()
        .map(|s| {
            let v = s.visibleFrame();
            (v.origin.x, v.origin.y, v.size.width, v.size.height)
        })
        .collect();
    work_areas_from_cocoa(primary_height, &visible)
}

/// P3-7: kẹp vị trí cửa sổ video vào vùng làm việc của màn hình đang tồn tại.
///
/// - Chưa có vị trí lưu, hoặc không có màn hình nào → giữ nguyên.
/// - Chọn vùng làm việc giao nhau nhiều nhất với cửa sổ; không giao vùng nào
///   (màn hình đã lưu đã bị rút) → dùng vùng đầu tiên (màn hình chính).
/// - Chỉ kẹp vị trí, không đổi kích thước; cửa sổ rộng hơn vùng thì ghim vào
///   mép trái/trên của vùng.
#[cfg(any(target_os = "macos", test))]
fn clamp_bounds_to_work_areas(
    bounds: VideoWindowBounds,
    areas: &[WorkArea],
) -> VideoWindowBounds {
    let b = bounds.sanitized();
    let (Some(x), Some(y)) = (b.x, b.y) else {
        return b;
    };
    if areas.is_empty() {
        return b;
    }
    let mut best: Option<&WorkArea> = None;
    let mut best_overlap = 0.0_f64;
    for area in areas {
        let overlap_x = ((x + b.width).min(area.x + area.width) - x.max(area.x)).max(0.0);
        let overlap_y = ((y + b.height).min(area.y + area.height) - y.max(area.y)).max(0.0);
        let overlap = overlap_x * overlap_y;
        if overlap > best_overlap {
            best_overlap = overlap;
            best = Some(area);
        }
    }
    let area = best.unwrap_or(&areas[0]);
    let nx = if b.width >= area.width {
        area.x
    } else {
        x.clamp(area.x, area.x + area.width - b.width)
    };
    let ny = if b.height >= area.height {
        area.y
    } else {
        y.clamp(area.y, area.y + area.height - b.height)
    };
    VideoWindowBounds {
        width: b.width,
        height: b.height,
        x: Some(nx),
        y: Some(ny),
    }
}

/// Bảng chính sách quyền media cho WKWebView (05/12/2026, chủ máy: «làm giống Telegram»).
///
/// Ứng dụng native như Telegram chỉ bị macOS hỏi MỘT lần (TCC: «Ralo muốn truy cập
/// camera»). Trước đây (P3-2) WKWebView còn bật thêm hộp thoại «“127.0.0.1” muốn dùng
/// camera» mỗi lần gọi. Nay camera/mic được tự cấp ở tầng WebKit khi trang trong cửa sổ
/// chắc chắn là giao diện của chính Ralo; lớp TCC của macOS vẫn giữ nguyên (người dùng
/// vẫn tắt được trong Quyền riêng tư & Bảo mật).
///
/// wry không cho handler biết nguồn (origin) của yêu cầu, nên dựa vào điều hướng: hai
/// cửa sổ chỉ cho nạp nguồn nội bộ `127.0.0.1:<cổng>` (cùng blob:/about:blank thừa kế
/// nguồn đó). Cửa sổ chính còn cho nạp `data:` (nguồn mờ, nội dung có thể từ ngoài) — một
/// khi cửa sổ đã điều hướng tới `data:` thì cửa sổ đó quay về hỏi người dùng tới hết phiên.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaPermissionDecision {
    /// Tự cấp ở tầng WebKit (TCC của macOS vẫn hỏi lần đầu).
    Allow,
    /// Hành vi mặc định của WebKit: hỏi người dùng bằng hộp thoại.
    Default,
}

#[cfg(any(target_os = "macos", test))]
fn media_permission_decision(kind: &str, trang_noi_bo: bool) -> MediaPermissionDecision {
    match kind {
        "camera" | "microphone" if trang_noi_bo => MediaPermissionDecision::Allow,
        _ => MediaPermissionDecision::Default,
    }
}

/// Điều hướng này có làm cửa sổ mất tư cách «chỉ trang nội bộ» không: `data:` là nguồn
/// mờ mà nội dung có thể đến từ tin nhắn ngoài.
#[cfg(any(target_os = "macos", test))]
fn navigation_taints_media(url: &str) -> bool {
    starts_with_ignore_ascii_case(url.trim(), "data:")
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

/// Cửa sổ chính (ứng dụng chạy một bản — single-instance — nên chỉ có một): còn là trang nội bộ không.
/// Hạ xuống khi cửa sổ chính điều hướng tới `data:`; không bao giờ bật lại trong phiên.
#[cfg(target_os = "macos")]
static MAIN_TRANG_NOI_BO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Dịch bảng chính sách thuần sang `wry::PermissionResponse` (Default ⇒ WebKit hỏi).
#[cfg(target_os = "macos")]
fn permission_response_for(
    kind: wry::PermissionKind,
    trang_noi_bo: &std::sync::atomic::AtomicBool,
) -> wry::PermissionResponse {
    let noi_bo = trang_noi_bo.load(std::sync::atomic::Ordering::Acquire);
    let decision = match kind {
        wry::PermissionKind::Camera => media_permission_decision("camera", noi_bo),
        wry::PermissionKind::Microphone => media_permission_decision("microphone", noi_bo),
        _ => media_permission_decision("other", noi_bo),
    };
    match decision {
        MediaPermissionDecision::Allow => wry::PermissionResponse::Allow,
        MediaPermissionDecision::Default => wry::PermissionResponse::Default,
    }
}

// ---------------------------------------------------------------------------
// P3-4 (RALO-TRIEN-KHAI-1-14): single-instance + menu/tray — phần thuần
// (chạy được trên Linux để test; phần macOS-only ở cuối file).
// ---------------------------------------------------------------------------

/// P3-4: hành động từ menu bar / menu tray (ánh xạ thuần từ id của item).
/// Quit/Close là `PredefinedMenuItem` của muda nên AppKit tự xử lý, không
/// phát MenuEvent — chỉ Find (menu bar) và Show/Quit (tray) đi qua kênh này.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    /// Mở ô tìm kiếm trong đoạn chat (Cmd+F).
    Find,
    /// Đổi địa chỉ máy chủ (chế độ Client).
    ChangeServer,
    /// Hiện + focus cửa sổ chính.
    ShowMainWindow,
    /// Thoát ứng dụng.
    Quit,
}

/// P3-4: id item menu -> hành động. Id do mã tự đặt khi tạo menu/tray.
#[cfg(any(target_os = "macos", test))]
fn menu_action_for(id: &str) -> Option<MenuAction> {
    match id {
        "mac-find" => Some(MenuAction::Find),
        "mac-change-server" => Some(MenuAction::ChangeServer),
        "tray-show" => Some(MenuAction::ShowMainWindow),
        "tray-quit" => Some(MenuAction::Quit),
        _ => None,
    }
}

/// P3-4: thông tin bản chạy đầu tiên, để bản thứ hai gửi focus.
/// Ghi vào `<data_dir>/single-instance.json` sau khi bản đầu bind xong cổng.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct InstanceInfo {
    pid: u32,
    port: u16,
}

/// P3-4: đường dẫn file lock single-instance (flock).
#[cfg(any(target_os = "macos", test))]
fn single_instance_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join("single-instance.lock")
}

/// P3-4: đường dẫn file thông tin bản đầu tiên.
#[cfg(any(target_os = "macos", test))]
fn single_instance_info_path(data_dir: &Path) -> PathBuf {
    data_dir.join("single-instance.json")
}

/// P3-4: thử giữ lock single-instance (fs2 `flock`, non-blocking).
/// - `Ok(Some(file))`: bản đầu tiên — GIỮ `file` sống suốt thời gian chạy;
///   drop `file` là thả lock (kernel giải phóng flock khi đóng fd).
/// - `Ok(None)`: một bản khác đang giữ (lỗi `WouldBlock`).
/// - `Err`: lỗi I/O thật (không tạo được/mở được file lock).
#[cfg(any(target_os = "macos", test))]
fn try_acquire_single_instance_lock(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    use fs2::FileExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(path)?;
    match file.try_lock_exclusive() {
        Ok(()) => Ok(Some(file)),
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e),
    }
}

/// P3-4: ghi thông tin bản đầu tiên (pid + cổng loopback).
#[cfg(any(target_os = "macos", test))]
fn write_instance_info(data_dir: &Path, info: &InstanceInfo) -> std::io::Result<()> {
    let text = serde_json::json!({ "pid": info.pid, "port": info.port }).to_string();
    std::fs::write(single_instance_info_path(data_dir), text)
}

/// P3-4: đọc + kiểm tra `single-instance.json`. Chỉ nhận đúng dạng
/// `{"pid": <u32>, "port": <u16 khác 0>}`; mọi thứ khác -> None.
#[cfg(any(target_os = "macos", test))]
fn parse_instance_info(text: &str) -> Option<InstanceInfo> {
    let val: serde_json::Value = serde_json::from_str(text).ok()?;
    let pid = val.get("pid")?.as_u64()?;
    let port = val.get("port")?.as_u64()?;
    if pid > u32::MAX as u64 || port == 0 || port > u16::MAX as u64 {
        return None;
    }
    Some(InstanceInfo {
        pid: pid as u32,
        port: port as u16,
    })
}

/// P3-4: đọc thông tin bản đầu tiên (không chờ).
#[cfg(any(target_os = "macos", test))]
fn read_instance_info(data_dir: &Path) -> Option<InstanceInfo> {
    let text = std::fs::read_to_string(single_instance_info_path(data_dir)).ok()?;
    parse_instance_info(&text)
}

/// P3-4: đọc thông tin bản đầu tiên, thử lại vài lần (bản đầu có thể đang
/// giữ lock nhưng chưa kịp ghi file sau khi bind). Trả None khi hết lượt.
#[cfg(any(target_os = "macos", test))]
fn read_instance_info_with_retry(
    data_dir: &Path,
    attempts: u32,
    delay_ms: u64,
) -> Option<InstanceInfo> {
    for _ in 0..attempts {
        if let Some(info) = read_instance_info(data_dir) {
            return Some(info);
        }
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
    }
    None
}

/// P3-4: URL focus của bản đầu tiên (route `POST /__mac/focus`, xem dưới).
#[cfg(any(target_os = "macos", test))]
fn focus_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/__mac/focus")
}

/// P3-4: bản thứ hai gửi POST `/__mac/focus` tới bản đầu tiên.
/// Dùng TcpStream thô thay vì client HTTP: chỉ cần một request loopback
/// fire-and-forget, không muốn kéo thêm dependency. Đọc tối đa 512 byte
/// phản hồi rồi đóng; lỗi đọc không làm hỏng kết quả gửi.
#[cfg(any(target_os = "macos", test))]
fn post_focus(port: u16) -> std::io::Result<()> {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let req = format!(
        "POST /__mac/focus HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    let mut buf = [0u8; 512];
    let _ = stream.read(&mut buf);
    Ok(())
}

/// P3-4: giải mã PNG thành RGBA 8-bit cho icon tray (`tray-icon` trên macOS
/// chỉ nhận `Icon::from_rgba`). Nhận RGBA trực tiếp; RGB được nâng lên RGBA
/// (alpha 255); các kiểu khác (xám, palette 16-bit...) -> None.
/// Dùng `png` thuần (không qua `image`) để giữ cây dependency nhỏ.
#[cfg(any(target_os = "macos", test))]
// ---------------------------------------------------------------------------
// P3-5 (RALO-TRIEN-KHAI-1-14): thông báo hệ thống + badge Dock + tự khởi động
// — phần thuần (chạy được trên Linux để test; phần macOS-only ở cuối file).
// ---------------------------------------------------------------------------

/// P3-5: lệnh app-level từ webui (không phải lệnh cửa sổ video — chúng đi
/// qua `parse_ipc_command` riêng).
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum AppIpcCommand {
    /// Gửi thông báo hệ thống macOS (UNUserNotificationCenter).
    NotifyMessage {
        title: String,
        body: String,
        tag: String,
    },
    /// Đặt nhãn badge Dock theo số tin chưa đọc (0 = xóa badge).
    SetBadge { count: u32 },
    /// Bật/tắt tự khởi động cùng macOS (LaunchAgent).
    SetAutostart { enabled: bool },
    /// Xin quyền thông báo hệ thống (UNUserNotificationCenter).
    RequestNotificationPermission,
}

/// P3-5: phân tích IPC app-level. Trả None cho mọi type khác (kể cả lệnh
/// cửa sổ video). Title/tag thiếu hoặc rỗng -> mặc định "Ralo"/"ralo-message";
/// ký tự điều khiển bị lọc; độ dài bị cắt (title 128, body 256, tag 128);
/// count bị kẹp 0..=9999.
#[cfg(any(target_os = "macos", test))]
fn parse_app_ipc(val: &serde_json::Value) -> Option<AppIpcCommand> {
    match val.get("type").and_then(|v| v.as_str())? {
        "notify_message" => {
            let raw_title = val.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let title = sanitize_control_text(raw_title.trim(), 128);
            let title = if title.is_empty() {
                "Ralo".to_string()
            } else {
                title
            };
            let body =
                sanitize_control_text(val.get("body").and_then(|v| v.as_str()).unwrap_or(""), 256);
            let raw_tag = val.get("tag").and_then(|v| v.as_str()).unwrap_or("");
            let tag = sanitize_control_text(raw_tag.trim(), 128);
            let tag = if tag.is_empty() {
                "ralo-message".to_string()
            } else {
                tag
            };
            Some(AppIpcCommand::NotifyMessage { title, body, tag })
        }
        "set_notification_badge" => {
            let count = val.get("count").and_then(|v| v.as_u64())?;
            Some(AppIpcCommand::SetBadge {
                count: count.min(9999) as u32,
            })
        }
        "set_autostart" => {
            let enabled = val.get("enabled").and_then(|v| v.as_bool())?;
            Some(AppIpcCommand::SetAutostart { enabled })
        }
        "request_notification_permission" => Some(AppIpcCommand::RequestNotificationPermission),
        _ => None,
    }
}

/// P3-5: nhãn badge Dock theo số chưa đọc — 0 là xóa badge.
#[cfg(any(target_os = "macos", test))]
fn dock_badge_label(count: u32) -> Option<String> {
    if count == 0 {
        None
    } else {
        Some(count.to_string())
    }
}

/// P3-5: thoát ký tự đặc biệt XML cho nội dung plist.
#[cfg(any(target_os = "macos", test))]
fn escape_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// P3-5: đường dẫn chương trình trong bundle (.app/Contents/MacOS/<bin>).
#[cfg(any(target_os = "macos", test))]
fn launch_agent_program_path(bundle_path: &Path) -> PathBuf {
    bundle_path
        .join("Contents")
        .join("MacOS")
        .join("zalo-rs-macos")
}

/// P3-5: nội dung plist LaunchAgent tự khởi động (RunAtLoad).
#[cfg(any(target_os = "macos", test))]
fn build_launch_agent_plist(bundle_path: &Path) -> String {
    let program = escape_xml_text(&launch_agent_program_path(bundle_path).to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>Label</key>\n\
         \t<string>io.github.tritue2011.ralo</string>\n\
         \t<key>ProgramArguments</key>\n\
         \t<array>\n\
         \t\t<string>{program}</string>\n\
         \t</array>\n\
         \t<key>RunAtLoad</key>\n\
         \t<true/>\n\
         </dict>\n\
         </plist>\n"
    )
}

/// P3-5: đường dẫn file LaunchAgent trong nhà người dùng.
#[cfg(any(target_os = "macos", test))]
fn launch_agent_path(home: &Path) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join("io.github.tritue2011.ralo.plist")
}

/// P3-5: suy đường dẫn bundle (.app) từ đường dẫn thực thi.
/// Chỉ nhận dạng .../<Tên>.app/Contents/MacOS/<bin>; chạy từ cargo target
/// hay đường dẫn khác -> None (không đoán bundle).
#[cfg(any(target_os = "macos", test))]
fn bundle_path_from_exe(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let bundle = contents_dir.parent()?;
    let name = bundle.file_name().and_then(|n| n.to_str())?;
    if !name.ends_with(".app") {
        return None;
    }
    Some(bundle.to_path_buf())
}

/// P3-4: giải mã PNG icon tray (AppIcon.png -> RGBA).
#[cfg(any(target_os = "macos", test))]
fn decode_png_rgba(bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    // Decoder yêu cầu Read + Seek -> bọc slice trong Cursor.
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = buf[..info.buffer_size()].to_vec();
    match info.color_type {
        png::ColorType::Rgba => Some((data, info.width, info.height)),
        png::ColorType::Rgb => {
            let mut rgba = Vec::with_capacity(data.len() / 3 * 4);
            for px in data.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            Some((rgba, info.width, info.height))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Chế độ macOS Client — kết nối tới máy chủ Ralo từ xa (không chạy server cục bộ)
// ---------------------------------------------------------------------------

#[cfg(any(target_os = "macos", test))]
const CLIENT_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15 RaloClient/0.2.52";

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum LaunchMode {
    LocalServer,
    Client { cli_url: Option<String> },
}

#[cfg(any(target_os = "macos", test))]
fn parse_launch_mode(
    args: &[String],
    env_client: Option<&str>,
    env_url: Option<&str>,
) -> LaunchMode {
    let mut is_client = env_client
        .map(str::trim)
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    let mut cli_url: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].trim();
        if arg == "--client" {
            is_client = true;
        } else if arg == "--server" || arg == "--url" {
            is_client = true;
            if let Some(next) = args.get(i + 1) {
                let next_trimmed = next.trim();
                if !next_trimmed.starts_with("--") {
                    if !next_trimmed.is_empty() {
                        cli_url = Some(next_trimmed.to_owned());
                    }
                    i += 1;
                }
            }
        } else if let Some(val) = arg
            .strip_prefix("--server=")
            .or_else(|| arg.strip_prefix("--url="))
        {
            is_client = true;
            let val_trimmed = val.trim();
            if !val_trimmed.is_empty() {
                cli_url = Some(val_trimmed.to_owned());
            }
        }
        i += 1;
    }

    let env_url_clean = env_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if env_url_clean.is_some() {
        is_client = true;
    }

    if is_client {
        LaunchMode::Client {
            cli_url: cli_url.or(env_url_clean),
        }
    } else {
        LaunchMode::LocalServer
    }
}

#[cfg(any(target_os = "macos", test))]
fn normalize_client_server_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Vui lòng nhập địa chỉ máy chủ.".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Địa chỉ máy chủ không được chứa khoảng trắng.".to_string());
    }
    let (scheme, rest) = if starts_with_ignore_ascii_case(trimmed, "https://") {
        ("https", &trimmed[8..])
    } else if starts_with_ignore_ascii_case(trimmed, "http://") {
        ("http", &trimmed[7..])
    } else {
        return Err("Địa chỉ máy chủ phải bắt đầu bằng https:// hoặc http://.".to_string());
    };
    if trimmed.contains('#') {
        return Err("Địa chỉ máy chủ không được chứa fragment (#).".to_string());
    }
    let split_idx = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..split_idx];
    let suffix = &rest[split_idx..];
    if authority.is_empty() {
        return Err("Địa chỉ máy chủ thiếu tên miền hoặc IP.".to_string());
    }
    if authority.contains('@') {
        return Err("Địa chỉ máy chủ không được chứa thông tin đăng nhập (user:pass@).".to_string());
    }
    if authority.contains('\\') || authority.chars().any(|ch| ch.is_control()) {
        return Err("Địa chỉ máy chủ chứa ký tự không hợp lệ.".to_string());
    }
    if authority.starts_with('[') {
        let Some(end_bracket) = authority.find(']') else {
            return Err("Địa chỉ IPv6 thiếu dấu ngoặc đóng ].".to_string());
        };
        let host = &authority[1..end_bracket];
        if host.is_empty() {
            return Err("Địa chỉ IPv6 không hợp lệ.".to_string());
        }
        let port_part = &authority[end_bracket + 1..];
        if !port_part.is_empty() {
            let Some(port_str) = port_part.strip_prefix(':') else {
                return Err("Cổng máy chủ không hợp lệ.".to_string());
            };
            let port = port_str
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0 && port_str.bytes().all(|b| b.is_ascii_digit()));
            if port.is_none() {
                return Err("Cổng máy chủ phải nằm trong khoảng 1..=65535.".to_string());
            }
        }
    } else if let Some((host, port_str)) = authority.split_once(':') {
        if host.is_empty() || port_str.contains(':') {
            return Err("Địa chỉ máy chủ hoặc cổng không hợp lệ.".to_string());
        }
        let port = port_str
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0 && port_str.bytes().all(|b| b.is_ascii_digit()));
        if port.is_none() {
            return Err("Cổng máy chủ phải nằm trong khoảng 1..=65535.".to_string());
        }
    }
    let clean_suffix = if suffix.bytes().all(|b| b == b'/') {
        ""
    } else {
        suffix
    };
    Ok(format!(
        "{scheme}://{}{clean_suffix}",
        authority.to_ascii_lowercase()
    ))
}

#[cfg(any(target_os = "macos", test))]
fn extract_url_origin(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let (scheme, rest) = if starts_with_ignore_ascii_case(trimmed, "https://") {
        ("https", &trimmed[8..])
    } else if starts_with_ignore_ascii_case(trimmed, "http://") {
        ("http", &trimmed[7..])
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

#[cfg(any(target_os = "macos", test))]
fn is_client_origin(url: &str, server_origin: &str) -> bool {
    extract_url_origin(url).is_some_and(|o| o.eq_ignore_ascii_case(server_origin))
}

#[cfg(any(target_os = "macos", test))]
fn is_client_allowed_url(url: &str, server_origin: Option<&str>) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("about:blank")
        || starts_with_ignore_ascii_case(trimmed, "blob:")
        || starts_with_ignore_ascii_case(trimmed, "data:")
        || server_origin.is_some_and(|o| is_client_origin(trimmed, o))
}

#[cfg(any(target_os = "macos", test))]
fn is_client_external_openable_url(url: &str, server_origin: Option<&str>) -> bool {
    let trimmed = url.trim();
    if server_origin.is_some_and(|o| is_client_origin(trimmed, o)) {
        return false;
    }
    starts_with_ignore_ascii_case(trimmed, "https://")
        || starts_with_ignore_ascii_case(trimmed, "http://")
        || starts_with_ignore_ascii_case(trimmed, "mailto:")
}

#[cfg(any(target_os = "macos", test))]
fn is_client_downloadable_url(url: &str, server_origin: Option<&str>) -> bool {
    let trimmed = url.trim();
    is_client_allowed_url(trimmed, server_origin)
        || starts_with_ignore_ascii_case(trimmed, "https://")
        || starts_with_ignore_ascii_case(trimmed, "http://")
}

#[cfg(any(target_os = "macos", test))]
fn client_config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("client.json")
}

#[cfg(any(target_os = "macos", test))]
fn load_client_server_url(data_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(client_config_path(data_dir)).ok()?;
    let val: serde_json::Value = serde_json::from_str(&text).ok()?;
    let raw = val.get("server_url")?.as_str()?;
    normalize_client_server_url(raw).ok()
}

#[cfg(any(target_os = "macos", test))]
fn save_client_server_url(data_dir: &Path, url: &str) -> std::io::Result<()> {
    let normalized = normalize_client_server_url(url)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
    std::fs::create_dir_all(data_dir)?;
    let text = serde_json::json!({ "server_url": normalized }).to_string();
    std::fs::write(client_config_path(data_dir), text)
}

#[cfg(any(target_os = "macos", test))]
fn parse_client_ipc(body: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(body).ok()?;
    if val.get("type")?.as_str()? != "save_server" {
        return None;
    }
    let url = val.get("url")?.as_str()?;
    Some(url.to_string())
}

#[cfg(any(target_os = "macos", test))]
fn escape_html_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn build_client_setup_html(current_url: Option<&str>, error_msg: Option<&str>) -> String {
    let escaped_url = escape_html_text(current_url.unwrap_or(""));
    let err_text = error_msg.map(str::trim).unwrap_or("");
    let escaped_err = escape_html_text(err_text);
    let err_class = if err_text.is_empty() {
        "err hidden"
    } else {
        "err"
    };
    let template = r##"<!doctype html>
<html lang="vi">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Kết nối máy chủ Ralo</title>
<style>
* { box-sizing: border-box; }
body { margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; background: #f3f5f8; color: #1b2430; display: flex; align-items: center; justify-content: center; min-height: 100vh; padding: 24px; }
.card { width: 100%; max-width: 480px; background: #ffffff; border-radius: 14px; padding: 28px; box-shadow: 0 10px 30px rgba(15, 23, 42, 0.08); }
h1 { margin: 0 0 8px; font-size: 20px; font-weight: 600; }
.sub { margin: 0 0 18px; color: #526071; font-size: 14px; line-height: 1.5; }
label { display: block; font-size: 13px; font-weight: 600; margin-bottom: 6px; }
input[type="url"] { width: 100%; padding: 10px 12px; font-size: 14px; border: 1px solid #cbd5e1; border-radius: 8px; outline: none; }
input[type="url"]:focus { border-color: #0068ff; box-shadow: 0 0 0 3px rgba(0, 104, 255, 0.14); }
.btn { margin-top: 14px; width: 100%; padding: 10px 14px; border: 0; border-radius: 8px; background: #0068ff; color: #ffffff; font-size: 14px; font-weight: 600; cursor: pointer; }
.btn:hover { background: #0056d6; }
.err { margin-top: 12px; padding: 10px 12px; border-radius: 8px; background: #fef2f2; color: #b91c1c; border: 1px solid #fecaca; font-size: 13px; }
.err.hidden { display: none; }
.note { margin-top: 16px; padding: 12px; border-radius: 8px; background: #f8fafc; border: 1px solid #e2e8f0; color: #475569; font-size: 12.5px; line-height: 1.55; }
</style>
</head>
<body>
<main class="card">
  <h1>Kết nối máy chủ Ralo</h1>
  <p class="sub">Nhập địa chỉ máy chủ Ralo của bạn (ví dụ <code>__HTTPS_DOMAIN__</code> hoặc <code>__HTTP_IP__</code>).</p>
  <form id="setup-form" novalidate>
    <label for="server-url">Địa chỉ máy chủ</label>
    <input id="server-url" name="url" type="url" autocomplete="url" spellcheck="false" placeholder="__HTTPS_DOMAIN__" value="__CURRENT_URL__" required autofocus>
    <button class="btn" type="submit">Kết nối</button>
  </form>
  <div id="error-box" class="__ERR_CLASS__" role="alert">__ERROR_MSG__</div>
  <div class="note">
    <strong>Lưu ý:</strong> Kết nối <code>__HTTP_SCHEME__</code> trong mạng LAN không được mã hóa, và trình duyệt nhúng <code>WKWebView</code> có thể hạn chế <code>getUserMedia</code> (camera/micro) trên các nguồn không phải HTTPS ngoài localhost.
  </div>
</main>
<script>
(function () {
  var form = document.getElementById("setup-form");
  var input = document.getElementById("server-url");
  var errorBox = document.getElementById("error-box");
  window.__raloClientSetupError = function (msg) {
    errorBox.textContent = msg || "";
    if (msg) {
      errorBox.classList.remove("hidden");
    } else {
      errorBox.classList.add("hidden");
    }
  };
  form.addEventListener("submit", function (ev) {
    ev.preventDefault();
    window.__raloClientSetupError("");
    var payload = JSON.stringify({ type: "save_server", url: input.value });
    if (window.ipc && typeof window.ipc.postMessage === "function") {
      window.ipc.postMessage(payload);
    } else if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.ipc && typeof window.webkit.messageHandlers.ipc.postMessage === "function") {
      window.webkit.messageHandlers.ipc.postMessage(payload);
    } else {
      window.__raloClientSetupError("Không tìm thấy kênh giao tiếp với ứng dụng.");
    }
  });
})();
</script>
</body>
</html>"##;
    template
        .replace("__HTTPS_DOMAIN__", "https://domain")
        .replace("__HTTP_IP__", "http://ip:port")
        .replace("__HTTPS_SCHEME__", "https://")
        .replace("__HTTP_SCHEME__", "http://")
        .replace("__CURRENT_URL__", &escaped_url)
        .replace("__ERR_CLASS__", err_class)
        .replace("__ERROR_MSG__", &escaped_err)
}

/// Mở URL ngoài bằng `/usr/bin/open` và THU HỒI tiến trình con (wait ở luồng riêng, `open` thoát sau vài ms) —
/// trước đây `.spawn()` rồi bỏ `Child` ⇒ mỗi lần bấm liên kết để lại một tiến trình zombie tới khi ứng dụng thoát.
#[cfg(target_os = "macos")]
fn open_external(url: &str) {
    if let Ok(mut child) = std::process::Command::new("/usr/bin/open").arg("--").arg(url).spawn() {
        let _ = std::thread::Builder::new().name("zrs-open-reap".into()).spawn(move || { let _ = child.wait(); });
    }
}

/// P3-4: menu bar macOS (muda). Quit/Close/Minimize/... là PredefinedMenuItem
/// nên AppKit tự chạy selector gốc (Cmd+Q/Cmd+W có sẵn, không phát MenuEvent);
/// chỉ Find là MenuItem thường (id "mac-find", Cmd+F) và phát MenuEvent.
/// Lỗi muda được đổi thành String (tránh phụ thuộc `Error` của crate) vì mã
/// này chỉ biên dịch trên macOS, không kiểm được bằng `cargo check` trên Linux.
#[cfg(target_os = "macos")]
fn build_mac_menu(client_mode: bool) -> Result<muda::Menu, Box<dyn std::error::Error>> {
    use muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};
    let menu = Menu::new();
    let app_menu = if client_mode {
        let change_server_item =
            MenuItem::with_id("mac-change-server", "Đổi máy chủ…", true, None);
        Submenu::with_items(
            "Ralo",
            true,
            &[
                &PredefinedMenuItem::about(None, None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::services(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(None),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &change_server_item,
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::quit(None),
            ],
        )
    } else {
        Submenu::with_items(
            "Ralo",
            true,
            &[
                &PredefinedMenuItem::about(None, None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::services(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(None),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::quit(None),
            ],
        )
    }
    .map_err(|e| format!("không tạo được menu App: {e}"))?;
    let find_accel: muda::accelerator::Accelerator = "CmdOrCtrl+F"
        .parse()
        .map_err(|e| format!("accelerator Find không hợp lệ: {e}"))?;
    let find_item = MenuItem::with_id("mac-find", "Find…", true, Some(find_accel));
    // WKWebView nhận Cmd+Z/X/C/V/A qua menu chính (performKeyEquivalent); thiếu các mục này thì không dán/chép được
    // bằng bàn phím trong ô soạn tin. tao không tạo menu mặc định nên phải tự thêm.
    let edit_menu = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
            &PredefinedMenuItem::separator(),
            &find_item,
        ],
    )
    .map_err(|e| format!("không tạo được menu Edit: {e}"))?;
    let window_menu = Submenu::with_items(
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(None),
            &PredefinedMenuItem::zoom(None),
            &PredefinedMenuItem::fullscreen(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::close_window(None),
        ],
    )
    .map_err(|e| format!("không tạo được menu Window: {e}"))?;
    menu.append_items(&[&app_menu, &edit_menu, &window_menu])
        .map_err(|e| format!("không gắn được menu bar: {e}"))?;
    menu.init_for_nsapp();
    Ok(menu)
}

/// P3-4: tray icon macOS (tray-icon + menu muda). Bấm trái hiện cửa sổ (xử
/// lý ở `TrayIconEvent`, chỉ tính lúc nhấn xuống); bấm phải mở menu
/// (Hiện cửa sổ / Thoát). Trả None khi bất cứ bước nào lỗi — tray là tính
/// năng phụ, ứng dụng vẫn chạy không có tray.
#[cfg(target_os = "macos")]
fn build_tray_icon() -> Option<tray_icon::TrayIcon> {
    let (rgba, width, height) = decode_png_rgba(include_bytes!("../../deploy/macos/AppIcon.png"))?;
    let icon = tray_icon::Icon::from_rgba(rgba, width, height).ok()?;
    let tray_menu = muda::Menu::new();
    let show_item = muda::MenuItem::with_id("tray-show", "Hiện cửa sổ", true, None);
    let quit_item = muda::MenuItem::with_id("tray-quit", "Thoát", true, None);
    tray_menu.append_items(&[&show_item, &quit_item]).ok()?;
    tray_icon::TrayIconBuilder::new()
        .with_menu(Box::new(tray_menu))
        .with_tooltip("Ralo")
        .with_menu_on_left_click(false)
        .with_icon(icon)
        .build()
        .ok()
}

/// P3-5: xin quyền thông báo hệ thống (UNUserNotificationCenter) — chỉ gọi
/// một lần mỗi lần chạy (cờ tĩnh); hệ thống cũng chỉ hiện hộp thoại lần đầu.
/// Gọi lười khi webui bật thông báo hoặc khi có tin mới đầu tiên. Không dùng
/// NSUserNotification (đã deprecated) — kiểm tra mã nguồn crate:
/// objc2-user-notifications 0.3.2 gọi thẳng UNUserNotificationCenter.
#[cfg(target_os = "macos")]
fn request_notification_authorization() {
    use objc2_foundation::NSError;
    use objc2_user_notifications::{UNAuthorizationOptions, UNUserNotificationCenter};
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ASKED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let options = UNAuthorizationOptions::Alert
        | UNAuthorizationOptions::Sound
        | UNAuthorizationOptions::Badge;
    let block = block2::RcBlock::new(|granted: objc2::runtime::Bool, _error: *mut NSError| {
        if !granted.as_bool() {
            eprintln!(
                "Ralo macOS: chưa có quyền thông báo hệ thống (bật ở System Settings > Notifications)"
            );
        }
    });
    center.requestAuthorizationWithOptions_completionHandler(options, &block);
}

/// P3-5: gửi thông báo hệ thống qua UNUserNotificationCenter (`trigger:
/// None` = gửi ngay). `tag` làm identifier nên tin cùng tag sẽ thay thế
/// tin cũ. Click vào thông báo chỉ kích hoạt lại app theo mặc định hệ thống
/// — chưa có delegate riêng (UNUserNotificationCenterDelegate cần define
/// class, lớp macOS-only dày hơn khuôn mẫu phiếu) nên chưa focus cửa sổ chủ
/// động; ghi rõ trong báo cáo, không bịa.
#[cfg(target_os = "macos")]
fn send_system_notification(title: &str, body: &str, tag: &str) {
    use objc2_foundation::NSString;
    use objc2_user_notifications::{
        UNMutableNotificationContent, UNNotificationRequest, UNUserNotificationCenter,
    };
    request_notification_authorization();
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(tag),
        &content,
        None,
    );
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let block = block2::RcBlock::new(|error: *mut objc2_foundation::NSError| {
        if !error.is_null() {
            eprintln!("Ralo macOS: gửi thông báo hệ thống lỗi (xem Console.app)");
        }
    });
    center.addNotificationRequest_withCompletionHandler(&request, Some(&block));
}

/// P3-5: đặt nhãn badge Dock (số chưa đọc; 0 = xóa). Cần MainThreadMarker —
/// gọi từ vòng lặp sự kiện tao nên luôn ở luồng chính; nếu không lấy được
/// marker thì bỏ qua (không crash app).
#[cfg(target_os = "macos")]
fn set_dock_badge(count: u32) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::NSString;
    let Some(mtm) = MainThreadMarker::new() else {
        eprintln!("Ralo macOS: không đặt được badge Dock (không ở luồng chính)");
        return;
    };
    let label = dock_badge_label(count);
    let ns_label = label.as_deref().map(NSString::from_str);
    NSApplication::sharedApplication(mtm)
        .dockTile()
        .setBadgeLabel(ns_label.as_deref());
}

/// P3-5: bật/tắt tự khởi động: CHỈ ghi/xóa plist LaunchAgent. Không gọi `launchctl load/unload`: LaunchAgent có
/// `RunAtLoad` và Label trùng bundle id, nên khi ứng dụng đang chạy do chính launchd khởi động lúc đăng nhập thì
/// `launchctl unload` gửi SIGTERM cho chính tiến trình này (tắt «tự khởi động» làm ứng dụng biến mất), còn `load` khi
/// đang chạy tay thì bật thêm bản thứ hai. launchd tự đọc `~/Library/LaunchAgents` ở lần đăng nhập sau nên không cần
/// nạp ngay. Trả Err(String) để vòng lặp ghi log, không crash app.
#[cfg(target_os = "macos")]
fn apply_autostart(enabled: bool) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|_| "không đọc được HOME".to_string())?;
    let path = launch_agent_path(Path::new(&home));
    if enabled {
        let exe = std::env::current_exe()
            .map_err(|e| format!("không đọc được đường dẫn thực thi: {e}"))?;
        let bundle = bundle_path_from_exe(&exe)
            .ok_or_else(|| "không suy được bundle .app từ đường dẫn thực thi".to_string())?;
        let plist = build_launch_agent_plist(&bundle);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("không tạo được ~/Library/LaunchAgents: {e}"))?;
        }
        std::fs::write(&path, plist)
            .map_err(|e| format!("không ghi được plist tự khởi động: {e}"))?;
        Ok(())
    } else {
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("không xóa được plist tự khởi động: {e}")),
        }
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
    /// P3-4: bản thứ hai gửi POST /__mac/focus -> hiện cửa sổ chính.
    FocusMainWindow,
    /// P3-4: hành động từ menu bar / menu tray (Find / Hiện cửa sổ / Thoát).
    MenuAction(MenuAction),
    /// P3-4: bấm trái vào icon tray -> hiện cửa sổ chính.
    ShowMainWindow,
    /// P3-5: lệnh app-level từ webui (thông báo / badge Dock / tự khởi động).
    AppIpc(AppIpcCommand),
    /// Chế độ Client: điều hướng cửa sổ chính tới URL máy chủ.
    ConnectServer(String),
    /// Chế độ Client: hiển thị lỗi kiểm tra URL trên màn hình cấu hình.
    ClientSetupError(String),
}

#[cfg(target_os = "macos")]
macro_rules! with_common_webview_opts {
    ($builder:expr, $flag:expr) => {
        $builder
            .with_devtools(cfg!(debug_assertions))
            .with_autoplay(true)
            .with_clipboard(true)
            .with_permission_handler(|kind| permission_response_for(kind, $flag))
    };
}

#[cfg(target_os = "macos")]
fn handle_app_ipc_command(cmd: AppIpcCommand) {
    match cmd {
        AppIpcCommand::NotifyMessage { title, body, tag } => {
            send_system_notification(&title, &body, &tag);
        }
        AppIpcCommand::SetBadge { count } => {
            set_dock_badge(count);
        }
        AppIpcCommand::SetAutostart { enabled } => {
            if let Err(e) = apply_autostart(enabled) {
                eprintln!("Ralo macOS: tự khởi động lỗi: {e}");
            }
        }
        AppIpcCommand::RequestNotificationPermission => {
            request_notification_authorization();
        }
    }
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

    // 1b. P3-4: single-instance — giữ flock suốt thời gian chạy. Bản thứ hai
    // không giữ được lock thì gửi focus cho bản đầu rồi thoát 0, không bind
    // thêm server. Giữ `file` trong `_instance_lock` tới khi thoát.
    let _instance_lock = match try_acquire_single_instance_lock(&single_instance_lock_path(
        &data_dir,
    )) {
        Ok(Some(file)) => Some(file),
        Ok(None) => match read_instance_info_with_retry(&data_dir, 20, 100) {
            Some(info) => {
                if post_focus(info.port).is_ok() {
                    eprintln!(
                        "Ralo đã chạy (pid {}); đã gửi yêu cầu hiện cửa sổ.",
                        info.pid
                    );
                } else {
                    eprintln!(
                        "Ralo đã chạy (pid {}) nhưng không gửi được focus tới cổng {}; vẫn thoát để tránh chạy trùng.",
                        info.pid, info.port
                    );
                }
                return Ok(());
            }
            None => {
                return Err(
                    "Ralo đã chạy (không giữ được lock single-instance) nhưng không đọc được thông tin bản đầu tiên.".into(),
                );
            }
        },
        Err(e) => return Err(format!("Không giữ được lock single-instance: {e}").into()),
    };

    // 2. Sinh khóa phiên ngẫu nhiên (32 bytes hex) trao trực tiếp cho webview
    let mut random_bytes = [0u8; 32];
    getrandom::fill(&mut random_bytes).map_err(|e| format!("Không lấy được entropy: {e}"))?;
    let personal_token = random_bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();

    // 2b. P3-4: khởi tạo Event Loop của Tao TRƯỚC server — proxy cần cho
    // route focus `/__mac/focus` (đăng ký ở bước 4) và cho handler menu/tray.
    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    let main_proxy = event_loop.create_proxy();
    let video_proxy = event_loop.create_proxy();

    // P3-4: chuyển tiếp sự kiện menu bar (muda) vào vòng lặp tao. Chỉ các
    // MenuItem thường mới phát MenuEvent (Find, item của tray); Quit/Close
    // là PredefinedMenuItem nên AppKit tự xử lý, không qua kênh này.
    let menu_proxy = main_proxy.clone();
    muda::MenuEvent::set_event_handler(Some(move |event: muda::MenuEvent| {
        if let Some(action) = menu_action_for(event.id().as_ref()) {
            let _ = menu_proxy.send_event(AppEvent::MenuAction(action));
        }
    }));
    // P3-4: bấm trái vào icon tray (chỉ tính lúc nhấn xuống, tránh đếm 2 lần
    // Down/Up) -> hiện cửa sổ chính. Menu của tray vẫn mở khi bấm phải.
    let tray_proxy = main_proxy.clone();
    tray_icon::TrayIconEvent::set_event_handler(Some(move |event: tray_icon::TrayIconEvent| {
        if let tray_icon::TrayIconEvent::Click {
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Down,
            ..
        } = event
        {
            let _ = tray_proxy.send_event(AppEvent::ShowMainWindow);
        }
    }));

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

        // P3-4: route focus cho bản thứ hai. Ghép TRƯỚC router chính để giữ
        // nguyên fallback_service của nó (kiểm tra token/tài khoản); route
        // khớp trước fallback nên POST này không cần token phiên (bản thứ
        // hai không biết token) và không chạm tới tài khoản.
        let focus_proxy = main_proxy.clone();
        let app = axum::Router::new()
            .route(
                "/__mac/focus",
                // axum 0.8: handler phải là closure trả Future (closure trả thẳng &str không phải Handler).
                axum::routing::post(move || async move {
                    let _ = focus_proxy.send_event(AppEvent::FocusMainWindow);
                    "ok"
                }),
            )
            .merge(zalo_rs::router(config));
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await;
        });

        Ok::<_, Box<dyn std::error::Error>>((port, handle))
    })?;

    // P3-4: bản đầu đã bind xong cổng -> ghi thông tin cho bản thứ hai đọc.
    let _ = write_instance_info(
        &data_dir,
        &InstanceInfo {
            pid: std::process::id(),
            port: actual_port,
        },
    );

    // 5. Khởi tạo cửa sổ chính (Event Loop đã tạo ở bước 2b)
    let window = WindowBuilder::new()
        .with_title("Ralo")
        .with_inner_size(Size::Logical(LogicalSize::new(1280.0, 760.0)))
        .with_min_inner_size(Size::Logical(LogicalSize::new(920.0, 600.0)))
        .build(&event_loop)?;
    let main_window_id = window.id();

    // 6. Khởi tạo Wry WebView trỏ vào loopback kèm token phiên
    let start_url = format!("http://127.0.0.1:{actual_port}/?token={personal_token}");
    let webview = with_common_webview_opts!(
        WebViewBuilder::new().with_url(&start_url),
        &MAIN_TRANG_NOI_BO
    )
        .with_navigation_handler(move |url| {
            if is_allowed_webview_url(&url, actual_port) {
                if navigation_taints_media(&url) {
                    MAIN_TRANG_NOI_BO.store(false, std::sync::atomic::Ordering::Release);
                }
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
                // P3-5: lệnh app-level (thông báo / badge / tự khởi động).
                if let Some(cmd) = parse_app_ipc(&val) {
                    let _ = main_proxy.send_event(AppEvent::AppIpc(cmd));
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

    // P3-4: menu bar macOS (App/Edit/Window). Giữ `Menu` sống suốt thời gian
    // chạy — drop Menu đang là main menu thì AppKit tự gỡ nó khỏi NSApp.
    let _mac_menu = match build_mac_menu(false) {
        Ok(menu) => Some(menu),
        Err(e) => {
            eprintln!("Ralo macOS: không tạo được menu bar: {e}");
            None
        }
    };

    let mut video_win: Option<VideoWindow> = None;
    let mut video_bounds = load_video_window_bounds(&data_dir);

    // 7. Vòng lặp sự kiện: Đóng cửa sổ chính = Ẩn xuống nền; Bấm Dock/Reopen = Hiện lại;
    //    quản lý cửa sổ gọi video độc lập qua UserEvent.
    // P3-4: tray icon tạo lười ở lần Init đầu (tray-icon yêu cầu vòng lặp đã
    // đang chạy, không chỉ mới tạo) và giữ sống trong closure.
    let mut tray_icon: Option<tray_icon::TrayIcon> = None;
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                // Đảm bảo cửa sổ hiển thị và có focus khi bắt đầu
                window.set_visible(true);
                window.set_focus();
                if tray_icon.is_none() {
                    tray_icon = build_tray_icon();
                    if tray_icon.is_none() {
                        eprintln!("Ralo macOS: không tạo được tray icon");
                    }
                }
            }
            // P3-4: bản thứ hai (POST /__mac/focus) hoặc bấm trái tray.
            Event::UserEvent(AppEvent::FocusMainWindow)
            | Event::UserEvent(AppEvent::ShowMainWindow) => {
                window.set_visible(true);
                window.set_focus();
            }
            // P3-4: hành động từ menu bar / menu tray.
            Event::UserEvent(AppEvent::MenuAction(action)) => match action {
                MenuAction::Find => {
                    let _ = webview.evaluate_script(
                        "window.__raloMacOpenChatSearch && window.__raloMacOpenChatSearch();",
                    );
                }
                MenuAction::ChangeServer => {}
                MenuAction::ShowMainWindow => {
                    window.set_visible(true);
                    window.set_focus();
                }
                MenuAction::Quit => {
                    *control_flow = ControlFlow::Exit;
                }
            },
            // P3-5: lệnh app-level từ webui (thông báo / badge / tự khởi động).
            Event::UserEvent(AppEvent::AppIpc(cmd)) => {
                handle_app_ipc_command(cmd);
            }
            Event::UserEvent(AppEvent::ConnectServer(_))
            | Event::UserEvent(AppEvent::ClientSetupError(_)) => {}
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
static CLIENT_SERVER_ORIGIN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(target_os = "macos")]
static CLIENT_ON_SERVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "macos")]
static CLIENT_IN_SETUP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "macos")]
fn get_client_server_origin() -> Option<String> {
    CLIENT_SERVER_ORIGIN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

#[cfg(target_os = "macos")]
fn set_client_server_origin(origin: Option<String>) {
    *CLIENT_SERVER_ORIGIN
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = origin;
}

#[cfg(target_os = "macos")]
fn client_open_external(url: &str) {
    let origin = get_client_server_origin();
    if is_client_external_openable_url(url, origin.as_deref()) {
        open_external(url);
    }
}

#[cfg(target_os = "macos")]
fn run_macos_client(cli_url: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = match std::env::var("RALO_CLIENT_DATA_DIR") {
        Ok(dir) if !dir.trim().is_empty() => PathBuf::from(dir.trim()),
        _ => {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Ralo")
        }
    };
    std::fs::create_dir_all(&data_dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&data_dir, std::fs::Permissions::from_mode(0o700));
    }

    let _instance_lock =
        match try_acquire_single_instance_lock(&single_instance_lock_path(&data_dir)) {
            Ok(Some(file)) => Some(file),
            Ok(None) => {
                eprintln!("Ralo Client đã chạy; thoát bản trùng.");
                return Ok(());
            }
            Err(e) => return Err(format!("Không giữ được lock single-instance: {e}").into()),
        };

    let mut invalid_cli_url: Option<String> = None;
    let mut initial_error: Option<String> = None;
    let initial_url: Option<String> = match cli_url {
        Some(raw) => match normalize_client_server_url(&raw) {
            Ok(url) => {
                if let Err(e) = save_client_server_url(&data_dir, &url) {
                    eprintln!("Ralo Client: không lưu được client.json: {e}");
                }
                Some(url)
            }
            Err(err) => {
                invalid_cli_url = Some(raw);
                initial_error = Some(err);
                None
            }
        },
        None => load_client_server_url(&data_dir),
    };

    set_client_server_origin(initial_url.as_deref().and_then(extract_url_origin));
    CLIENT_ON_SERVER.store(
        initial_url.is_some(),
        std::sync::atomic::Ordering::Release,
    );
    CLIENT_IN_SETUP.store(
        initial_url.is_none(),
        std::sync::atomic::Ordering::Release,
    );

    let event_loop = EventLoopBuilder::<AppEvent>::with_user_event().build();
    let main_proxy = event_loop.create_proxy();

    let menu_proxy = main_proxy.clone();
    muda::MenuEvent::set_event_handler(Some(move |event: muda::MenuEvent| {
        if let Some(action) = menu_action_for(event.id().as_ref()) {
            let _ = menu_proxy.send_event(AppEvent::MenuAction(action));
        }
    }));

    let tray_proxy = main_proxy.clone();
    tray_icon::TrayIconEvent::set_event_handler(Some(move |event: tray_icon::TrayIconEvent| {
        if let tray_icon::TrayIconEvent::Click {
            button: tray_icon::MouseButton::Left,
            button_state: tray_icon::MouseButtonState::Down,
            ..
        } = event
        {
            let _ = tray_proxy.send_event(AppEvent::ShowMainWindow);
        }
    }));

    let window = WindowBuilder::new()
        .with_title("Ralo")
        .with_inner_size(Size::Logical(LogicalSize::new(1280.0, 760.0)))
        .with_min_inner_size(Size::Logical(LogicalSize::new(920.0, 600.0)))
        .build(&event_loop)?;
    let main_window_id = window.id();

    let _mac_menu = match build_mac_menu(true) {
        Ok(menu) => Some(menu),
        Err(e) => {
            eprintln!("Ralo macOS: không tạo được menu bar: {e}");
            None
        }
    };

    let ipc_data_dir = data_dir.clone();
    let ipc_proxy = main_proxy.clone();

    let builder = with_common_webview_opts!(
        WebViewBuilder::new().with_user_agent(CLIENT_USER_AGENT),
        &CLIENT_ON_SERVER
    )
        .with_navigation_handler(move |url| {
            let origin = get_client_server_origin();
            if !is_client_allowed_url(&url, origin.as_deref()) {
                client_open_external(&url);
                return false;
            }
            if navigation_taints_media(&url) {
                CLIENT_ON_SERVER.store(false, std::sync::atomic::Ordering::Release);
            } else if origin
                .as_deref()
                .is_some_and(|o| is_client_origin(&url, o))
            {
                CLIENT_ON_SERVER.store(true, std::sync::atomic::Ordering::Release);
                CLIENT_IN_SETUP.store(false, std::sync::atomic::Ordering::Release);
            }
            true
        })
        .with_new_window_req_handler(move |url, _features| {
            client_open_external(&url);
            NewWindowResponse::Deny
        })
        .with_download_started_handler(move |url, path| {
            let origin = get_client_server_origin();
            if !is_client_downloadable_url(&url, origin.as_deref()) {
                return false;
            }
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            let downloads_dir = PathBuf::from(home).join("Downloads");
            let _ = std::fs::create_dir_all(&downloads_dir);
            *path = resolve_download_path(&downloads_dir, path);
            true
        })
        .with_ipc_handler(move |req| {
            let on_server = CLIENT_ON_SERVER.load(std::sync::atomic::Ordering::Acquire);
            let in_setup = CLIENT_IN_SETUP.load(std::sync::atomic::Ordering::Acquire);
            let uri_str = req.uri().to_string();
            if in_setup && !on_server {
                let trimmed_uri = uri_str.trim();
                if starts_with_ignore_ascii_case(trimmed_uri, "http://")
                    || starts_with_ignore_ascii_case(trimmed_uri, "https://")
                    || starts_with_ignore_ascii_case(trimmed_uri, "data:")
                {
                    return;
                }
                if let Some(raw_url) = parse_client_ipc(req.body()) {
                    match normalize_client_server_url(&raw_url) {
                        Ok(url) => {
                            if let Err(e) = save_client_server_url(&ipc_data_dir, &url) {
                                let _ = ipc_proxy.send_event(AppEvent::ClientSetupError(format!(
                                    "Không lưu được cấu hình máy chủ: {e}"
                                )));
                            } else {
                                let _ = ipc_proxy.send_event(AppEvent::ConnectServer(url));
                            }
                        }
                        Err(err) => {
                            let _ = ipc_proxy.send_event(AppEvent::ClientSetupError(err));
                        }
                    }
                }
                return;
            }
            if !on_server {
                return;
            }

            let origin = get_client_server_origin();
            if !origin
                .as_deref()
                .is_some_and(|o| is_client_origin(&uri_str, o))
            {
                return;
            }
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(req.body()) {
                if let Some(kind) = parse_permission_denied_ipc(&val) {
                    eprintln!(
                        "Ralo macOS: quyền {kind} bị từ chối ở tầng WKWebView (người dùng không cho phép)"
                    );
                    return;
                }
                if let Some(cmd) = parse_app_ipc(&val) {
                    let _ = ipc_proxy.send_event(AppEvent::AppIpc(cmd));
                }
            }
        });

    let setup_html = if initial_url.is_none() {
        Some(build_client_setup_html(
            invalid_cli_url.as_deref(),
            initial_error.as_deref(),
        ))
    } else {
        None
    };
    let builder = match (&initial_url, &setup_html) {
        (Some(url), _) => builder.with_url(url.as_str()),
        (None, Some(html)) => builder.with_html(html.as_str()),
        (None, None) => unreachable!(),
    };
    let webview = builder.build(&window)?;

    let mut tray_icon: Option<tray_icon::TrayIcon> = None;
    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::NewEvents(StartCause::Init) => {
                window.set_visible(true);
                window.set_focus();
                if tray_icon.is_none() {
                    tray_icon = build_tray_icon();
                    if tray_icon.is_none() {
                        eprintln!("Ralo macOS: không tạo được tray icon");
                    }
                }
            }
            Event::UserEvent(AppEvent::FocusMainWindow)
            | Event::UserEvent(AppEvent::ShowMainWindow) => {
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(AppEvent::MenuAction(action)) => match action {
                MenuAction::Find => {
                    let _ = webview.evaluate_script(
                        "window.__raloMacOpenChatSearch && window.__raloMacOpenChatSearch();",
                    );
                }
                MenuAction::ChangeServer => {
                    let current = load_client_server_url(&data_dir);
                    CLIENT_IN_SETUP.store(true, std::sync::atomic::Ordering::Release);
                    CLIENT_ON_SERVER.store(false, std::sync::atomic::Ordering::Release);
                    set_client_server_origin(None);
                    let html = build_client_setup_html(current.as_deref(), None);
                    let _ = webview.load_html(&html);
                    window.set_visible(true);
                    window.set_focus();
                }
                MenuAction::ShowMainWindow => {
                    window.set_visible(true);
                    window.set_focus();
                }
                MenuAction::Quit => {
                    *control_flow = ControlFlow::Exit;
                }
            },
            Event::UserEvent(AppEvent::ConnectServer(url)) => {
                set_client_server_origin(extract_url_origin(&url));
                CLIENT_IN_SETUP.store(false, std::sync::atomic::Ordering::Release);
                CLIENT_ON_SERVER.store(true, std::sync::atomic::Ordering::Release);
                let _ = webview.load_url(&url);
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(AppEvent::ClientSetupError(msg)) => {
                let json_msg = serde_json::to_string(&msg)
                    .unwrap_or_else(|_| "\"Địa chỉ máy chủ không hợp lệ.\"".to_string());
                let script = format!(
                    "window.__raloClientSetupError && window.__raloClientSetupError({});",
                    escape_js_json(&json_msg)
                );
                let _ = webview.evaluate_script(&script);
            }
            Event::UserEvent(AppEvent::AppIpc(cmd)) => {
                handle_app_ipc_command(cmd);
            }
            Event::UserEvent(AppEvent::VideoWindow(_)) => {}
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } if window_id == main_window_id => {
                window.set_visible(false);
            }
            Event::Reopen { .. } => {
                window.set_visible(true);
                window.set_focus();
            }
            _ => {}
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
    // P3-7: kẹp bounds vào vùng làm việc của màn hình đang tồn tại (rút màn
    // phụ rồi mở lại thì cửa sổ không kẹt ngoài màn hình). Bounds lưu từ lần
    // trước cũng được kẹp ở đây vì chỉ dùng qua hàm này (clamp đã sanitize).
    let sanitized = clamp_bounds_to_work_areas(bounds, &current_work_areas());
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
        // Cửa sổ video chỉ nạp được about:blank + trang video nội bộ ⇒ luôn là trang của Ralo.
        .with_permission_handler(|kind| {
            static NOI_BO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
            permission_response_for(kind, &NOI_BO)
        })
        // P3-7: chặn thả tệp vào cửa sổ video — call-video.html không có chỗ
        // thả tệp, để mặc định thì WebKit sẽ điều hướng cửa sổ khỏi cuộc gọi.
        // Cửa sổ chính KHÔNG gắn handler: DOM đã stage File thật qua mainpane;
        // gắn thêm sẽ hoặc nuốt mất DOM drop (Drop -> true) hoặc ép Copy ở vị
        // trí bất kỳ (Drop -> false, xem wry drag_drop.rs) — cả hai đều tệ
        // hơn hành vi hiện tại.
        .with_drag_drop_handler(|event| {
            use wry::DragDropEvent;
            match event {
                DragDropEvent::Enter { .. }
                | DragDropEvent::Over { .. }
                | DragDropEvent::Leave => false,
                DragDropEvent::Drop { paths, .. } => {
                    let kept = sanitize_dropped_paths(&paths);
                    eprintln!(
                        "Ralo macOS: thả {} tệp vào cửa sổ video — đã chặn (gửi tệp từ cửa sổ chính)",
                        kept.len()
                    );
                    true
                }
                // wry::DragDropEvent là #[non_exhaustive]: biến thể mới (nếu có) cứ để WebKit xử lý như Enter/Over.
                _ => false,
            }
        })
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
    fn media_permission_allows_camera_and_mic_only_for_internal_pages() {
        // Giống app native: trang nội bộ của Ralo được tự cấp camera/mic (TCC macOS vẫn hỏi).
        assert_eq!(media_permission_decision("camera", true), MediaPermissionDecision::Allow);
        assert_eq!(media_permission_decision("microphone", true), MediaPermissionDecision::Allow);
        // Cửa sổ từng nạp data: ⇒ quay về hỏi người dùng.
        assert_eq!(media_permission_decision("camera", false), MediaPermissionDecision::Default);
        assert_eq!(media_permission_decision("microphone", false), MediaPermissionDecision::Default);
        // Các quyền khác luôn theo mặc định của WebKit.
        for kind in ["geolocation", "notifications", "clipboard", "other", ""] {
            for noi_bo in [true, false] {
                assert_eq!(media_permission_decision(kind, noi_bo), MediaPermissionDecision::Default, "kind {kind:?}");
            }
        }
    }

    #[test]
    fn only_data_navigation_taints_media_permission() {
        assert!(navigation_taints_media("data:text/html,<script>x</script>"));
        assert!(navigation_taints_media("  DATA:image/png;base64,AAAA"));
        for url in ["http://127.0.0.1:4123/?token=x", "about:blank", "blob:http://127.0.0.1:4123/abc"] {
            assert!(!navigation_taints_media(url), "{url}");
        }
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

    /// M9: gốc toạ độ phải là chiều cao MÀN HÌNH CHÍNH (như tao), không phải mép trên cao nhất của mọi màn hình.
    /// Bố cục: màn chính 1440x900 (Cocoa y 0..900, thanh menu 25 → visibleFrame cao 875) và màn phụ 1440x800 đặt
    /// PHÍA TRÊN (Cocoa y 900..1700). Theo tao, màn phụ nằm ở y âm (-800..0).
    #[test]
    fn work_areas_use_primary_screen_height_as_origin_when_secondary_is_above() {
        let areas = work_areas_from_cocoa(
            900.0,
            &[(0.0, 0.0, 1440.0, 875.0), (0.0, 900.0, 1440.0, 800.0)],
        );
        assert_eq!(
            areas[0],
            WorkArea { x: 0.0, y: 25.0, width: 1440.0, height: 875.0 }
        );
        assert_eq!(
            areas[1],
            WorkArea { x: 0.0, y: -800.0, width: 1440.0, height: 800.0 }
        );
        // Cửa sổ hợp lệ trên màn chính (toạ độ tao) phải được giữ nguyên, không bị «cứu» sang màn phụ.
        let on_primary = VideoWindowBounds { width: 680.0, height: 520.0, x: Some(100.0), y: Some(100.0) }.sanitized();
        assert_eq!(clamp_bounds_to_work_areas(on_primary, &areas), on_primary);
        // Cửa sổ trên màn phụ phía trên (y âm) cũng được giữ nguyên.
        let on_secondary = VideoWindowBounds { width: 680.0, height: 520.0, x: Some(100.0), y: Some(-700.0) }.sanitized();
        assert_eq!(clamp_bounds_to_work_areas(on_secondary, &areas), on_secondary);
        // Một màn hình: kết quả khớp công thức cũ.
        assert_eq!(
            work_areas_from_cocoa(900.0, &[(0.0, 0.0, 1440.0, 875.0)]),
            vec![WorkArea { x: 0.0, y: 25.0, width: 1440.0, height: 875.0 }]
        );
    }

    #[test]
    fn clamp_bounds_to_work_areas_keeps_inside_and_recovers_removed_monitor() {
        let primary = WorkArea {
            x: 0.0,
            y: 25.0,
            width: 1440.0,
            height: 875.0,
        };
        let second = WorkArea {
            x: 1440.0,
            y: 25.0,
            width: 1920.0,
            height: 1055.0,
        };
        // Nằm gọn trong màn hình → giữ nguyên.
        let inside = VideoWindowBounds {
            width: 680.0,
            height: 520.0,
            x: Some(100.0),
            y: Some(100.0),
        }
        .sanitized();
        assert_eq!(
            clamp_bounds_to_work_areas(inside, &[primary, second]),
            inside
        );
        // Màn phụ đã rút (x=2000, chỉ còn màn chính) → dời vào màn chính.
        let gone = VideoWindowBounds {
            width: 680.0,
            height: 520.0,
            x: Some(2000.0),
            y: Some(100.0),
        }
        .sanitized();
        let clamped = clamp_bounds_to_work_areas(gone, &[primary]);
        assert!(clamped.x.unwrap() >= 0.0 && clamped.x.unwrap() + clamped.width <= 1440.0);
        assert_eq!(clamped.y, Some(100.0));
        // Lệch một phần ra ngoài mép phải → kẹp mép phải vào trong.
        let off_right = VideoWindowBounds {
            width: 680.0,
            height: 520.0,
            x: Some(1200.0),
            y: Some(100.0),
        }
        .sanitized();
        assert_eq!(
            clamp_bounds_to_work_areas(off_right, &[primary]).x,
            Some(760.0)
        );
        // Không có vị trí lưu → giữ nguyên (tao tự căn giữa).
        let no_pos = VideoWindowBounds::default_bounds();
        assert_eq!(clamp_bounds_to_work_areas(no_pos, &[primary]), no_pos);
        // Không có màn hình nào → giữ nguyên.
        assert_eq!(clamp_bounds_to_work_areas(inside, &[]), inside);
        // Rộng hơn cả màn hình → ghim vào mép trái vùng làm việc.
        let wide = VideoWindowBounds {
            width: 2000.0,
            height: 520.0,
            x: Some(100.0),
            y: Some(100.0),
        }
        .sanitized();
        assert_eq!(
            clamp_bounds_to_work_areas(wide, &[primary]).x,
            Some(0.0)
        );
    }

    // P3-4: single-instance — bản thứ hai không giữ được lock.
    #[test]
    fn single_instance_lock_second_acquire_returns_none() {
        let guard = TempDirGuard::new("single-instance");
        let path = single_instance_lock_path(&guard.0);
        let first =
            try_acquire_single_instance_lock(&path).expect("acquire lần đầu phải thành công");
        assert!(first.is_some(), "bản đầu tiên giữ được lock");
        let second = try_acquire_single_instance_lock(&path)
            .expect("acquire lần hai phải trả WouldBlock, không phải lỗi khác");
        assert!(second.is_none(), "bản thứ hai không giữ được lock");
        drop(first);
        let third = try_acquire_single_instance_lock(&path)
            .expect("sau khi bản đầu thả lock phải giữ được lại");
        assert!(third.is_some(), "thả lock rồi giữ lại được");
    }

    // P3-4: ghi/đọc single-instance.json khứ hồi; JSON hỏng bị từ chối.
    #[test]
    fn instance_info_round_trip_and_parse_rejects_bad_json() {
        let guard = TempDirGuard::new("instance-info");
        let info = InstanceInfo {
            pid: 4242,
            port: 18080,
        };
        write_instance_info(&guard.0, &info).expect("ghi instance info");
        let read = read_instance_info(&guard.0).expect("đọc được instance info vừa ghi");
        assert_eq!(read, info);
        assert!(parse_instance_info("không phải json").is_none());
        assert!(parse_instance_info("{\"pid\": 1}").is_none());
        assert!(parse_instance_info("{\"pid\": 1, \"port\": 0}").is_none());
        assert!(parse_instance_info("{\"pid\": 1, \"port\": 18080, \"thua\": true}").is_some());
    }

    // P3-4: đọc info khi chưa có file -> None ngay (không chờ).
    #[test]
    fn read_instance_info_with_retry_missing_returns_none() {
        let guard = TempDirGuard::new("instance-info-missing");
        assert!(read_instance_info_with_retry(&guard.0, 1, 0).is_none());
    }

    // P3-4: URL focus của bản đầu tiên.
    #[test]
    fn focus_url_format() {
        assert_eq!(focus_url(18080), "http://127.0.0.1:18080/__mac/focus");
    }

    // P3-4: post_focus gửi đúng "POST /__mac/focus" tới loopback.
    #[test]
    fn post_focus_sends_post_to_focus_path() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener test");
        let port = listener.local_addr().expect("local addr").port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 512];
            let n = stream.read(&mut buf).expect("read request");
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        post_focus(port).expect("post_focus phải thành công");
        let request = handle.join().expect("server thread");
        assert!(
            request.starts_with("POST /__mac/focus HTTP/1.1\r\n"),
            "request phải là POST /__mac/focus, nhận được: {request:?}"
        );
        assert!(request.contains(&format!("Host: 127.0.0.1:{port}")));
    }

    // P3-4: ánh xạ id menu/tray -> hành động.
    #[test]
    fn menu_action_for_maps_known_ids() {
        assert_eq!(menu_action_for("mac-find"), Some(MenuAction::Find));
        assert_eq!(
            menu_action_for("tray-show"),
            Some(MenuAction::ShowMainWindow)
        );
        assert_eq!(menu_action_for("tray-quit"), Some(MenuAction::Quit));
        assert_eq!(menu_action_for("mac-quit"), None);
        assert_eq!(menu_action_for(""), None);
    }

    // P3-4: giải mã PNG icon tray (AppIcon.png thật: 1024x1024 RGBA).
    #[test]
    fn decode_png_rgba_decodes_app_icon() {
        let bytes = include_bytes!("../../deploy/macos/AppIcon.png");
        let (rgba, width, height) =
            decode_png_rgba(bytes).expect("AppIcon.png phải giải mã được thành RGBA");
        assert_eq!((width, height), (1024, 1024));
        assert_eq!(rgba.len(), 1024 * 1024 * 4);
        assert!(decode_png_rgba(b"khong phai png").is_none());
        assert!(decode_png_rgba(&[]).is_none());
    }

    // P3-5: IPC notify_message — hợp lệ, mặc định title/tag, lọc ký tự
    // điều khiển, cắt vượt giới hạn.
    #[test]
    fn parse_app_ipc_notify_message_validates_and_sanitizes() {
        assert_eq!(
            parse_app_ipc(&serde_json::json!({
                "type": "notify_message",
                "title": "An",
                "body": "Chào bạn",
                "tag": "message|123",
            })),
            Some(AppIpcCommand::NotifyMessage {
                title: "An".to_string(),
                body: "Chào bạn".to_string(),
                tag: "message|123".to_string(),
            })
        );
        // Thiếu title/tag -> mặc định "Ralo" / "ralo-message".
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "notify_message", "body": "x"})),
            Some(AppIpcCommand::NotifyMessage {
                title: "Ralo".to_string(),
                body: "x".to_string(),
                tag: "ralo-message".to_string(),
            })
        );
        // Title toàn khoảng trắng -> mặc định "Ralo".
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "notify_message", "title": "   "})),
            Some(AppIpcCommand::NotifyMessage {
                title: "Ralo".to_string(),
                body: String::new(),
                tag: "ralo-message".to_string(),
            })
        );
        // Title dài bị cắt ở 128 ký tự; ký tự điều khiển trong body bị lọc.
        let cmd = parse_app_ipc(&serde_json::json!({
            "type": "notify_message",
            "title": "A".repeat(200),
            "body": "b\nc",
        }))
        .expect("notify_message hợp lệ");
        match cmd {
            AppIpcCommand::NotifyMessage { title, body, .. } => {
                assert_eq!(title.chars().count(), 128);
                assert_eq!(body, "bc");
            }
            other => panic!("sai lệnh: {other:?}"),
        }
    }

    // P3-5: IPC set_notification_badge — kẹp 0..=9999, từ chối số âm/thực/chuỗi.
    #[test]
    fn parse_app_ipc_badge_clamps_and_rejects_bad_count() {
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_notification_badge", "count": 0})),
            Some(AppIpcCommand::SetBadge { count: 0 })
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_notification_badge", "count": 42})),
            Some(AppIpcCommand::SetBadge { count: 42 })
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_notification_badge", "count": 10000})),
            Some(AppIpcCommand::SetBadge { count: 9999 })
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_notification_badge"})),
            None
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_notification_badge", "count": -1})),
            None
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_notification_badge", "count": 1.5})),
            None
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_notification_badge", "count": "3"})),
            None
        );
    }

    // P3-5: IPC set_autostart / request_notification_permission + loại lạ.
    #[test]
    fn parse_app_ipc_autostart_and_permission() {
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_autostart", "enabled": true})),
            Some(AppIpcCommand::SetAutostart { enabled: true })
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_autostart", "enabled": false})),
            Some(AppIpcCommand::SetAutostart { enabled: false })
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_autostart", "enabled": "yes"})),
            None
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "set_autostart"})),
            None
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "request_notification_permission"})),
            Some(AppIpcCommand::RequestNotificationPermission)
        );
        assert_eq!(
            parse_app_ipc(&serde_json::json!({"type": "open_video_window", "call_id": "1"})),
            None
        );
        assert_eq!(parse_app_ipc(&serde_json::json!("not-an-object")), None);
        assert_eq!(parse_app_ipc(&serde_json::json!({})), None);
    }

    // P3-5: nhãn badge Dock — 0 là xóa, còn lại là số tin.
    #[test]
    fn dock_badge_label_zero_clears_others_show_count() {
        assert_eq!(dock_badge_label(0), None);
        assert_eq!(dock_badge_label(1).as_deref(), Some("1"));
        assert_eq!(dock_badge_label(42).as_deref(), Some("42"));
        assert_eq!(dock_badge_label(9999).as_deref(), Some("9999"));
    }

    // P3-5: đường dẫn LaunchAgent + đường dẫn chương trình trong bundle.
    #[test]
    fn launch_agent_paths_use_ralo_label() {
        let home = Path::new("/Users/an");
        assert_eq!(
            launch_agent_path(home),
            PathBuf::from("/Users/an/Library/LaunchAgents/io.github.tritue2011.ralo.plist")
        );
        assert_eq!(
            launch_agent_program_path(Path::new("/Applications/Ralo.app")),
            PathBuf::from("/Applications/Ralo.app/Contents/MacOS/zalo-rs-macos")
        );
    }

    // P3-5: suy bundle từ đường dẫn thực thi — chỉ nhận .../*.app/Contents/MacOS/*.
    #[test]
    fn bundle_path_from_exe_requires_app_contents_macos() {
        assert_eq!(
            bundle_path_from_exe(Path::new(
                "/Applications/Ralo.app/Contents/MacOS/zalo-rs-macos"
            )),
            Some(PathBuf::from("/Applications/Ralo.app"))
        );
        assert_eq!(
            bundle_path_from_exe(Path::new("/Applications/Ralo.app/Contents/MacOS/khac")),
            Some(PathBuf::from("/Applications/Ralo.app"))
        );
        // Chạy từ target/debug (cargo) -> không có bundle.
        assert_eq!(
            bundle_path_from_exe(Path::new("/home/u/du-an/target/debug/zalo-rs-macos")),
            None
        );
        // Thiếu tầng MacOS.
        assert_eq!(
            bundle_path_from_exe(Path::new("/Applications/Ralo.app/Contents/zalo-rs-macos")),
            None
        );
        // Thư mục cha không kết thúc bằng .app.
        assert_eq!(
            bundle_path_from_exe(Path::new("/Applications/Ralo/Contents/MacOS/zalo-rs-macos")),
            None
        );
    }

    // P3-5: plist tự khởi động — đúng Label/Program/RunAtLoad, thoát ký tự XML.
    #[test]
    fn build_launch_agent_plist_contains_label_program_run_at_load() {
        let plist = build_launch_agent_plist(Path::new("/Applications/Ralo.app"));
        assert!(
            plist.contains("<string>io.github.tritue2011.ralo</string>"),
            "plist: {plist}"
        );
        assert!(
            plist.contains("<string>/Applications/Ralo.app/Contents/MacOS/zalo-rs-macos</string>"),
            "plist: {plist}"
        );
        assert!(plist.contains("<key>RunAtLoad</key>"), "plist: {plist}");
        assert!(plist.contains("<true/>"), "plist: {plist}");
        // Đường dẫn chứa ký tự đặc biệt XML phải được thoát.
        let escaped = build_launch_agent_plist(Path::new("/Applications/R & D <Test>.app"));
        assert!(
            escaped.contains("R &amp; D &lt;Test&gt;.app"),
            "plist: {escaped}"
        );
        assert!(!escaped.contains("R & D"), "plist chưa thoát &: {escaped}");
    }

    // P3-5: thoát ký tự XML cho nội dung plist.
    #[test]
    fn escape_xml_text_escapes_special_chars() {
        assert_eq!(escape_xml_text("a&b<c>d\"e"), "a&amp;b&lt;c&gt;d\"e");
        assert_eq!(escape_xml_text("bình thường"), "bình thường");
    }

    // P3-7: chỉ giữ file thật đang tồn tại, tối đa 64 file, giữ thứ tự, bỏ trùng.
    #[test]
    fn sanitize_dropped_paths_keeps_existing_files_up_to_64() {
        let guard = TempDirGuard::new("dropped-paths");
        let dir = &guard.0;
        let mut files = Vec::new();
        for i in 0..70 {
            let p = dir.join(format!("f{i:02}.png"));
            std::fs::write(&p, b"x").expect("write test file");
            files.push(p);
        }
        let missing = dir.join("khong-co.png");
        let subdir = dir.join("thu-muc");
        std::fs::create_dir(&subdir).expect("create subdir");

        // 70 file thật + 1 thiếu + 1 thư mục + 1 trùng -> 64 file, giữ thứ tự.
        let mut input = files.clone();
        input.push(missing);
        input.push(subdir.clone());
        input.push(files[3].clone());
        let kept = sanitize_dropped_paths(&input);
        assert_eq!(kept.len(), 64, "chỉ giữ tối đa 64 file");
        assert_eq!(kept, files[..64].to_vec(), "giữ thứ tự, bỏ phần thừa cuối");
        assert!(kept.iter().all(|p| p.is_file()));

        // Rỗng -> rỗng; toàn thiếu -> rỗng.
        assert!(sanitize_dropped_paths(&[]).is_empty());
        assert!(sanitize_dropped_paths(&[dir.join("a"), dir.join("b")]).is_empty());
        // Thư mục không được giữ (chỉ file).
        assert!(sanitize_dropped_paths(std::slice::from_ref(&subdir)).is_empty());
    }

    // Client mode: parse_launch_mode ưu tiên CLI URL hơn env URL, nhận cờ --client/--server/--url và env.
    #[test]
    fn parse_launch_mode_handles_cli_and_env() {
        assert_eq!(parse_launch_mode(&[], None, None), LaunchMode::LocalServer);
        assert_eq!(
            parse_launch_mode(&[], Some("0"), Some("   ")),
            LaunchMode::LocalServer
        );

        for flag in ["1", "true", "TRUE", "yes", "on"] {
            assert_eq!(
                parse_launch_mode(&[], Some(flag), None),
                LaunchMode::Client { cli_url: None }
            );
        }

        assert_eq!(
            parse_launch_mode(&["--client".to_string()], None, None),
            LaunchMode::Client { cli_url: None }
        );
        assert_eq!(
            parse_launch_mode(
                &["--server=https://ralo.example.com".to_string()],
                None,
                Some("https://env.example.com"),
            ),
            LaunchMode::Client {
                cli_url: Some("https://ralo.example.com".to_string())
            }
        );
        assert_eq!(
            parse_launch_mode(
                &["--server".to_string(), "https://s.example.com".to_string()],
                None,
                None,
            ),
            LaunchMode::Client {
                cli_url: Some("https://s.example.com".to_string())
            }
        );
        assert_eq!(
            parse_launch_mode(
                &["--url=http://192.168.1.50:8080".to_string()],
                None,
                None,
            ),
            LaunchMode::Client {
                cli_url: Some("http://192.168.1.50:8080".to_string())
            }
        );
        assert_eq!(
            parse_launch_mode(
                &["--url".to_string(), "https://u.example.com".to_string()],
                None,
                Some("https://env.example.com"),
            ),
            LaunchMode::Client {
                cli_url: Some("https://u.example.com".to_string())
            }
        );
        assert_eq!(
            parse_launch_mode(&[], None, Some("https://env.example.com")),
            LaunchMode::Client {
                cli_url: Some("https://env.example.com".to_string())
            }
        );
    }

    // Client mode: normalize_client_server_url chuẩn hóa https/http, bỏ dấu / cuối ở root, từ chối URL lỗi.
    #[test]
    fn normalize_client_server_url_validates_and_normalizes() {
        assert_eq!(
            normalize_client_server_url("HTTPS://Ralo.Example.COM/"),
            Ok("https://ralo.example.com".to_string())
        );
        assert_eq!(
            normalize_client_server_url("http://192.168.1.10:8080///"),
            Ok("http://192.168.1.10:8080".to_string())
        );
        assert_eq!(
            normalize_client_server_url("http://[::1]:3000/"),
            Ok("http://[::1]:3000".to_string())
        );
        assert_eq!(
            normalize_client_server_url("https://ralo.example.com/app"),
            Ok("https://ralo.example.com/app".to_string())
        );

        assert!(normalize_client_server_url("").is_err());
        assert!(normalize_client_server_url("   ").is_err());
        assert!(normalize_client_server_url("https://ralo example.com").is_err());
        assert!(normalize_client_server_url("https://user:pass@ralo.example.com").is_err());
        assert!(normalize_client_server_url("https://ralo.example.com/#frag").is_err());
        assert!(normalize_client_server_url("ftp://ralo.example.com").is_err());
        assert!(normalize_client_server_url("javascript:alert(1)").is_err());
        assert!(normalize_client_server_url("ralo.example.com").is_err());
        assert!(normalize_client_server_url("https://ralo.example.com:0").is_err());
        assert!(normalize_client_server_url("https://").is_err());
    }

    // Client mode: extract_url_origin, is_client_origin, is_client_allowed_url.
    #[test]
    fn client_origin_and_allowed_urls() {
        assert_eq!(
            extract_url_origin("HTTPS://Ralo.Example.COM:8443/chat?x=1#y"),
            Some("https://ralo.example.com:8443".to_string())
        );
        assert_eq!(
            extract_url_origin("http://192.168.1.2/"),
            Some("http://192.168.1.2".to_string())
        );
        assert_eq!(extract_url_origin("data:text/html,hi"), None);
        assert_eq!(extract_url_origin("https://u:p@example.com"), None);

        assert!(is_client_origin(
            "https://ralo.example.com/messages",
            "https://ralo.example.com"
        ));
        assert!(!is_client_origin(
            "https://evil.example.com/messages",
            "https://ralo.example.com"
        ));
        assert!(!is_client_origin(
            "http://ralo.example.com/messages",
            "https://ralo.example.com"
        ));

        assert!(is_client_allowed_url("about:blank", None));
        assert!(is_client_allowed_url("blob:https://ralo.example.com/1", None));
        assert!(is_client_allowed_url("data:text/html,<h1>x</h1>", None));
        assert!(!is_client_allowed_url("https://ralo.example.com", None));
        assert!(is_client_allowed_url(
            "https://ralo.example.com/app",
            Some("https://ralo.example.com")
        ));
        assert!(!is_client_allowed_url(
            "https://other.example.com",
            Some("https://ralo.example.com")
        ));
    }

    // Client mode: đọc/ghi client.json và parse_client_ipc.
    #[test]
    fn client_config_round_trip_and_ipc_parse() {
        let guard = TempDirGuard::new("client-config");
        assert_eq!(load_client_server_url(&guard.0), None);
        assert_eq!(
            client_config_path(&guard.0),
            guard.0.join("client.json")
        );

        save_client_server_url(&guard.0, "https://ralo.example.com/")
            .expect("lưu client.json");
        assert_eq!(
            load_client_server_url(&guard.0),
            Some("https://ralo.example.com".to_string())
        );

        std::fs::write(client_config_path(&guard.0), "{broken").expect("write bad json");
        assert_eq!(load_client_server_url(&guard.0), None);

        assert_eq!(
            parse_client_ipc(r#"{"type":"save_server","url":"https://ralo.vn"}"#),
            Some("https://ralo.vn".to_string())
        );
        assert_eq!(
            parse_client_ipc(r#"{"type":"other","url":"https://ralo.vn"}"#),
            None
        );
        assert_eq!(parse_client_ipc("not json"), None);
    }

    // Client mode: menu_action_for("mac-change-server") và build_client_setup_html thoát XSS.
    #[test]
    fn client_menu_action_and_setup_html_escapes_xss() {
        assert_eq!(
            menu_action_for("mac-change-server"),
            Some(MenuAction::ChangeServer)
        );
        let html = build_client_setup_html(
            Some("https://a.com/\"><script>alert(1)</script>"),
            Some("<img src=x onerror='alert(2)'>"),
        );
        assert!(html.contains("https://domain"));
        assert!(html.contains("http://ip:port"));
        assert!(html.contains("getUserMedia"));
        assert!(html.contains("save_server"));
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(!html.contains("<img src=x"));
        assert!(html.contains("&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("&lt;img src=x onerror=&#39;alert(2)&#39;&gt;"));
    }
}
