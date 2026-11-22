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

  if [ -z "${ZALO_PC_P2P:-}" ]; then
    p2p_val="$(jq -r 'if has("p2p") and .p2p != null then (.p2p | tostring) else "" end' "$OPTIONS_FILE")"
    if [ "$p2p_val" = "1" ] || [ "$p2p_val" = "0" ]; then
      export "ZALO_PC_P2P=${p2p_val}"
    fi
  fi
fi

if [ "$#" -eq 0 ]; then
  set -- serve
fi

exec zalo-rs "$@"
