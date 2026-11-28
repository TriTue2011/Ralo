use super::*;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct DesktopDevice {
    pub(super) kind: &'static str,
    pub(super) name: String,
    pub(super) transport: &'static str,
}

fn normalize_audio_transport(raw: Option<&str>) -> &'static str {
    let Some(raw) = raw else {
        return "unknown";
    };
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return "unknown";
    }
    if s == "builtin"
        || s == "built-in"
        || s.ends_with("_builtin")
        || s.contains("built-in")
    {
        "builtin"
    } else if s == "usb" || s.ends_with("_usb") || s.contains("_usb_") {
        "usb"
    } else if s.contains("bluetooth") {
        "bluetooth"
    } else if s.contains("virtual") || s.contains("aggregate") {
        "virtual"
    } else if [
        "hdmi",
        "displayport",
        "thunderbolt",
        "airplay",
        "continuity",
        "pci",
        "firewire",
        "avb",
        "external",
    ]
    .iter()
    .any(|kw| s.contains(kw))
    {
        "external"
    } else {
        "unknown"
    }
}

fn classify_camera_transport(item: &Value) -> &'static str {
    for key in ["spcamera_transport", "transport"] {
        let norm = normalize_audio_transport(item.get(key).and_then(Value::as_str));
        if norm != "unknown" {
            return norm;
        }
    }

    let model = item
        .get("spcamera_model-id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let unique = item
        .get("spcamera_unique-id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let name = item
        .get("_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if model.contains("virtual") {
        "virtual"
    } else if model.contains("continuity") || unique.contains("continuity") {
        "external"
    } else if model.contains("builtin")
        || model.contains("built-in")
        || model.starts_with("appleh")
        || model.contains("applecamera")
        || model.contains("apple_camera")
        || model.contains("vendorid_0x106b")
        || model.contains("vendorid_4203")
    {
        "builtin"
    } else if model.contains("uvc") || model.contains("usb") {
        let apple_vendor = model.contains("vendorid_1452") || model.contains("05ac");
        let builtin_hint = model.contains("built-in")
            || name.contains("built-in")
            || name.contains("facetime")
            || name.contains("isight");
        if apple_vendor && builtin_hint {
            "builtin"
        } else {
            "usb"
        }
    } else if model.is_empty() && name.contains("built-in") {
        "builtin"
    } else {
        "unknown"
    }
}

fn has_positive_count(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Number(n)) => {
            n.as_u64().is_some_and(|v| v > 0)
                || n.as_i64().is_some_and(|v| v > 0)
                || n.as_f64().is_some_and(|v| v.is_finite() && v > 0.0)
        }
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .is_ok_and(|v| v.is_finite() && v > 0.0),
        _ => false,
    }
}

fn has_non_empty_str(val: Option<&Value>) -> bool {
    val.and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

fn collect_audio_devices(nodes: &[Value], out: &mut Vec<DesktopDevice>) {
    for item in nodes {
        let name = item
            .get("_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !name.is_empty() {
            let transport = normalize_audio_transport(
                item.get("coreaudio_device_transport").and_then(Value::as_str),
            );
            let has_input = has_positive_count(item.get("coreaudio_device_input"))
                || has_non_empty_str(item.get("coreaudio_input_source"));
            let has_output = has_positive_count(item.get("coreaudio_device_output"))
                || has_non_empty_str(item.get("coreaudio_output_source"));
            if has_input {
                out.push(DesktopDevice {
                    kind: "mic",
                    name: name.to_owned(),
                    transport,
                });
            }
            if has_output {
                out.push(DesktopDevice {
                    kind: "speaker",
                    name: name.to_owned(),
                    transport,
                });
            }
        }
        if let Some(children) = item.get("_items").and_then(Value::as_array) {
            collect_audio_devices(children, out);
        }
    }
}

fn is_camera_container(item: &Value) -> bool {
    item.get("_items").is_some_and(Value::is_array)
        && ![
            "spcamera_model-id",
            "spcamera_unique-id",
            "spcamera_transport",
            "transport",
        ]
        .iter()
        .any(|key| item.get(*key).is_some())
}

fn collect_camera_devices(nodes: &[Value], out: &mut Vec<DesktopDevice>) {
    for item in nodes {
        let name = item
            .get("_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !name.is_empty() && !is_camera_container(item) {
            out.push(DesktopDevice {
                kind: "camera",
                name: name.to_owned(),
                transport: classify_camera_transport(item),
            });
        }
        if let Some(children) = item.get("_items").and_then(Value::as_array) {
            collect_camera_devices(children, out);
        }
    }
}

pub(super) fn parse_system_profiler_json(raw: &[u8]) -> Vec<DesktopDevice> {
    let Ok(root) = serde_json::from_slice::<Value>(raw) else {
        return Vec::new();
    };
    let mut devices = Vec::new();
    if let Some(audio) = root.get("SPAudioDataType").and_then(Value::as_array) {
        collect_audio_devices(audio, &mut devices);
    }
    if let Some(cameras) = root.get("SPCameraDataType").and_then(Value::as_array) {
        collect_camera_devices(cameras, &mut devices);
    }
    devices
}

async fn probe_macos_devices() -> Vec<DesktopDevice> {
    let mut cmd = tokio::process::Command::new("/usr/sbin/system_profiler");
    cmd.args(["SPAudioDataType", "SPCameraDataType", "-json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let Ok(Ok(out)) = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        cmd.output(),
    )
    .await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_system_profiler_json(&out.stdout)
}

pub(super) async fn devices(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if app.config.desktop.as_deref() != Some("macos") {
        return error(StatusCode::NOT_FOUND, "not_found");
    }
    if !authenticated(&app, &headers) {
        return error(StatusCode::UNAUTHORIZED, "chua_dang_nhap_app");
    }
    Json(probe_macos_devices().await).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tests::{login_ok, send};

    #[tokio::test]
    async fn app_status_includes_desktop_only_when_configured() {
        let root = crate::test_support::Fixture::new();

        let normal_app = router(root.config(&[]).unwrap());
        let (_, _, normal_unauth) = send(&normal_app, "GET", "/api/app/status", "", "").await;
        assert!(normal_unauth.get("desktop").is_none());
        let normal_cookie = login_ok(&normal_app).await;
        let (_, _, normal_auth) = send(&normal_app, "GET", "/api/app/status", &normal_cookie, "").await;
        assert!(normal_auth.get("desktop").is_none());

        let personal_app = router(root.config(&[("ZALO_PC_PERSONAL_MODE", "1")]).unwrap());
        let (_, _, personal_unauth) = send(&personal_app, "GET", "/api/app/status", "", "").await;
        assert_eq!(personal_unauth["personal_mode"], true);
        assert!(personal_unauth.get("desktop").is_none());
        let personal_cookie = login_ok(&personal_app).await;
        let (_, _, personal_auth) = send(&personal_app, "GET", "/api/app/status", &personal_cookie, "").await;
        assert_eq!(personal_auth["personal_mode"], true);
        assert!(personal_auth.get("desktop").is_none());

        let macos_app = router(root.config(&[("ZALO_PC_DESKTOP", "macos")]).unwrap());
        let (_, _, macos_unauth) = send(&macos_app, "GET", "/api/app/status", "", "").await;
        assert_eq!(macos_unauth["logged_in"], false);
        assert_eq!(macos_unauth["desktop"], "macos");
        let macos_cookie = login_ok(&macos_app).await;
        let (_, _, macos_auth) = send(&macos_app, "GET", "/api/app/status", &macos_cookie, "").await;
        assert_eq!(macos_auth["logged_in"], true);
        assert_eq!(macos_auth["desktop"], "macos");
    }

    #[tokio::test]
    async fn desktop_devices_404_unless_macos_and_requires_app_auth() {
        let root = crate::test_support::Fixture::new();

        let normal_app = router(root.config(&[]).unwrap());
        let normal_cookie = login_ok(&normal_app).await;
        assert_eq!(send(&normal_app, "GET", "/api/desktop/devices", "", "").await.0, 404);
        assert_eq!(send(&normal_app, "GET", "/api/desktop/devices", &normal_cookie, "").await.0, 404);

        let personal_app = router(root.config(&[("ZALO_PC_PERSONAL_MODE", "1")]).unwrap());
        let personal_cookie = login_ok(&personal_app).await;
        assert_eq!(send(&personal_app, "GET", "/api/desktop/devices", &personal_cookie, "").await.0, 404);

        let macos_app = router(root.config(&[("ZALO_PC_DESKTOP", "macos")]).unwrap());
        let (code_unauth, _, body_unauth) = send(&macos_app, "GET", "/api/desktop/devices", "", "").await;
        assert_eq!((code_unauth, body_unauth), (401, json!({"error": "chua_dang_nhap_app"})));

        let macos_cookie = login_ok(&macos_app).await;
        let (code_ok, _, body_ok) = send(&macos_app, "GET", "/api/desktop/devices", &macos_cookie, "").await;
        assert_eq!(code_ok, 200);
        assert!(body_ok.is_array());
    }

    #[test]
    fn parse_system_profiler_json_classifies_builtin_usb_and_other_transports() {
        let fixture = serde_json::json!({
            "SPAudioDataType": [
                {
                    "_name": "Audio",
                    "_items": [
                        {
                            "_name": "MacBook Pro Microphone",
                            "coreaudio_device_input": 1,
                            "coreaudio_device_transport": "coreaudio_device_type_builtin",
                            "coreaudio_input_source": "Internal Microphone"
                        },
                        {
                            "_name": "MacBook Pro Speakers",
                            "coreaudio_device_output": 2,
                            "coreaudio_device_transport": "coreaudio_device_type_builtin",
                            "coreaudio_output_source": "Internal Speakers"
                        },
                        {
                            "_name": "Jabra Speak 510 USB",
                            "coreaudio_device_input": 1,
                            "coreaudio_device_output": 2,
                            "coreaudio_device_transport": "coreaudio_device_type_usb"
                        },
                        {
                            "_name": "AirPods Pro",
                            "coreaudio_device_input": "1",
                            "coreaudio_device_output": 2.0,
                            "coreaudio_device_transport": "coreaudio_device_type_bluetooth"
                        },
                        {
                            "_name": "BlackHole 2ch",
                            "coreaudio_input_source": "Default",
                            "coreaudio_device_transport": "coreaudio_device_type_virtual"
                        },
                        {
                            "_name": "   ",
                            "coreaudio_device_input": 1,
                            "coreaudio_device_transport": "usb"
                        }
                    ]
                }
            ],
            "SPCameraDataType": [
                {
                    "_name": "FaceTime HD Camera",
                    "spcamera_model-id": "AppleH13CamIn",
                    "spcamera_unique-id": "0x8020000005ac8514"
                },
                {
                    "_name": "FaceTime HD Camera (Built-in)",
                    "spcamera_model-id": "UVC Camera VendorID_1452 ProductID_34068",
                    "spcamera_unique-id": "0x1420000005ac8514"
                },
                {
                    "_name": "Logitech C920 HD Pro Webcam",
                    "spcamera_model-id": "UVC Camera VendorID_1133 ProductID_2144",
                    "spcamera_unique-id": "0x14100000046d082d"
                }
            ]
        });

        let parsed = parse_system_profiler_json(&serde_json::to_vec(&fixture).unwrap());
        assert_eq!(
            parsed,
            vec![
                DesktopDevice {
                    kind: "mic",
                    name: "MacBook Pro Microphone".into(),
                    transport: "builtin",
                },
                DesktopDevice {
                    kind: "speaker",
                    name: "MacBook Pro Speakers".into(),
                    transport: "builtin",
                },
                DesktopDevice {
                    kind: "mic",
                    name: "Jabra Speak 510 USB".into(),
                    transport: "usb",
                },
                DesktopDevice {
                    kind: "speaker",
                    name: "Jabra Speak 510 USB".into(),
                    transport: "usb",
                },
                DesktopDevice {
                    kind: "mic",
                    name: "AirPods Pro".into(),
                    transport: "bluetooth",
                },
                DesktopDevice {
                    kind: "speaker",
                    name: "AirPods Pro".into(),
                    transport: "bluetooth",
                },
                DesktopDevice {
                    kind: "mic",
                    name: "BlackHole 2ch".into(),
                    transport: "virtual",
                },
                DesktopDevice {
                    kind: "camera",
                    name: "FaceTime HD Camera".into(),
                    transport: "builtin",
                },
                DesktopDevice {
                    kind: "camera",
                    name: "FaceTime HD Camera (Built-in)".into(),
                    transport: "builtin",
                },
                DesktopDevice {
                    kind: "camera",
                    name: "Logitech C920 HD Pro Webcam".into(),
                    transport: "usb",
                },
            ]
        );

        assert!(parse_system_profiler_json(b"{not-json").is_empty());
        assert!(parse_system_profiler_json(b"{}").is_empty());
    }
}
