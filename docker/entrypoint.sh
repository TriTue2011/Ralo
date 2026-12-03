#!/usr/bin/env bash
set -euo pipefail

OPTIONS_FILE="${ZALO_PC_OPTIONS_FILE:-/data/options.json}"

set_str_opt() {
  local opt_key="$1"
  local env_var="$2"
  if [ -n "${!env_var:-}" ]; then
    return 0
  fi
  local val
  val="$(jq -r --arg k "$opt_key" 'if has($k) and .[$k] != null then (.[$k] | tostring) else "" end' "$OPTIONS_FILE")"
  if [ -n "$val" ]; then
    export "${env_var}=${val}"
  fi
}

set_bool_opt() {
  local opt_key="$1"
  local env_var="$2"
  if [ -n "${!env_var:-}" ]; then
    return 0
  fi
  local val
  val="$(jq -r --arg k "$opt_key" 'if (.[$k] | type) == "boolean" then (if .[$k] then "1" else "0" end) else "" end' "$OPTIONS_FILE")"
  if [ -n "$val" ]; then
    export "${env_var}=${val}"
  fi
}

if [ -f "$OPTIONS_FILE" ] && [ -r "$OPTIONS_FILE" ] && command -v jq >/dev/null 2>&1; then
  # Tách dữ liệu riêng tư sang thư mục con để không đổi quyền thư mục gốc chứa options.json.
  if [ "${ZALO_PC_DATA_DIR:-/data}" = "/data" ]; then
    export ZALO_PC_DATA_DIR="/data/state"
  fi

  set_str_opt "app_user" "ZALO_PC_APP_USER"
  set_str_opt "app_password" "ZALO_PC_APP_PASSWORD"
  set_str_opt "app_password_hash" "ZALO_PC_APP_PASSWORD_HASH"
  set_bool_opt "ui" "ZALO_PC_UI"
  set_str_opt "udp_port" "ZALO_PC_UDP_PORT"
  set_str_opt "session_hours" "ZALO_PC_APP_SESSION_HOURS"
  set_str_opt "login_max_fails" "ZALO_PC_APP_LOGIN_MAX_FAILS"
  set_bool_opt "cookie_secure" "ZALO_PC_APP_COOKIE_SECURE"
  set_str_opt "app_pin" "ZALO_PC_APP_PIN"
  set_str_opt "app_pin_hash" "ZALO_PC_APP_PIN_HASH"
  set_str_opt "app_pin_minutes" "ZALO_PC_APP_PIN_MINUTES"
  set_str_opt "webhook_url" "ZALO_PC_WEBHOOK_URL"
  set_bool_opt "ws_enabled" "ZALO_PC_WS"
  set_str_opt "ws_ping_seconds" "ZALO_PC_WS_PING_SECONDS"
  set_str_opt "computer_name" "ZALO_PC_COMPUTER_NAME"
  set_bool_opt "save_photos" "ZALO_PC_SAVE_PHOTOS"
  set_str_opt "p2p_hosts" "ZALO_PC_P2P_HOSTS"
  set_str_opt "incoming_init_backups" "ZALO_PC_INCOMING_INIT_BACKUPS"
  set_bool_opt "incoming_no_platform" "ZALO_PC_INCOMING_NO_PLATFORM"
  set_bool_opt "incoming_gcc_off" "ZALO_PC_INCOMING_GCC_OFF"

  if [ -z "${ZALO_PC_P2P:-}" ]; then
    p2p_val="$(jq -r 'if has("p2p") and .p2p != null then (.p2p | tostring) else "" end' "$OPTIONS_FILE")"
    if [ "$p2p_val" = "1" ] || [ "$p2p_val" = "0" ]; then
      export "ZALO_PC_P2P=${p2p_val}"
    fi
  fi
fi

# Add-on Home Assistant (có options.json): bật Ingress như bản Python (docker-entrypoint.py `_apply_addon_extras`).
if [ -f "$OPTIONS_FILE" ] && [ -z "${ZALO_PC_INGRESS:-}" ]; then
  export ZALO_PC_INGRESS=1
fi

LOGIN_INFO_NAME="THONG-TIN-DANG-NHAP.txt"
DATA_DIR="${ZALO_PC_DATA_DIR:-/data}"

# Không đặt tài khoản app ⇒ TỰ SINH như Python (`_auto_credentials`): biến rỗng = chưa đặt; có HASH hoặc đủ USER+PASSWORD thì giữ nguyên.
# Mật khẩu lưu ở THONG-TIN-DANG-NHAP.txt (0600) để khởi động lại không đổi; in ra log đúng một lần lúc sinh.
auto_credentials() {
  [ -n "${ZALO_PC_APP_PASSWORD_HASH:-}" ] && return 0
  local user="${ZALO_PC_APP_USER:-}" password="${ZALO_PC_APP_PASSWORD:-}"
  if [ -n "$user" ] && [ -n "$password" ]; then return 0; fi
  user="${user:-admin}"
  local info="$DATA_DIR/$LOGIN_INFO_NAME" generated=""
  if [ -z "$password" ]; then
    if [ -r "$info" ]; then
      password="$(sed -n 's/^Mat khau: //p' "$info" | head -n1)"
    fi
    if [ -z "$password" ]; then
      password="$(head -c 24 /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n' | head -c 16)"
      generated=1
      if mkdir -p "$DATA_DIR" 2>/dev/null && (umask 077; printf 'Ten dang nhap: %s\nMat khau: %s\n' "$user" "$password" > "$info") 2>/dev/null; then :; else
        echo "entrypoint: khong luu duoc $info" >&2
      fi
    fi
  fi
  export ZALO_PC_APP_USER="$user" ZALO_PC_APP_PASSWORD="$password"
  if [ -n "$generated" ]; then
    echo "Zalo RS: khong dat ZALO_PC_APP_USER/PASSWORD nen TU SINH tai khoan app: $user / $password (luu o $info; doi duoc trong WebUI hoac dich vu HA)"
  fi
}
auto_credentials

if [ "$#" -eq 0 ]; then
  set -- serve
fi

# Khởi động bằng root để chown thư mục dữ liệu (ổ gắn từ máy chủ thường thuộc root) rồi HẠ QUYỀN xuống user zalo như Python (`_fix_data_dir`,
# `_drop_privileges`): chỉ chown chính thư mục (không đệ quy) và chỉ khi khác chủ; chown lỗi (ổ chỉ đọc) chỉ cảnh báo, máy chủ sẽ báo rõ nếu không ghi được.
if [ "$(id -u)" = "0" ]; then
  mkdir -p "$DATA_DIR" 2>/dev/null || echo "entrypoint: khong tao duoc $DATA_DIR" >&2
  if [ "$(stat -c %u:%g "$DATA_DIR" 2>/dev/null)" != "10001:10001" ]; then
    chown 10001:10001 "$DATA_DIR" 2>/dev/null || echo "entrypoint: khong chown duoc $DATA_DIR" >&2
  fi
  if command -v setpriv >/dev/null 2>&1; then
    exec setpriv --reuid=10001 --regid=10001 --clear-groups -- zalo-rs "$@"
  fi
  echo "entrypoint: thieu setpriv, chay bang root" >&2
fi

exec zalo-rs "$@"
