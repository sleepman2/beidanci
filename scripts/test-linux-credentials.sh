#!/usr/bin/env bash
# 通过独立的会话总线和临时密钥环验证真实后端，避免测试触及桌面登录凭据。
set -euo pipefail
umask 077

# 密钥环、运行时套接字和配置都只存在于本轮测试目录。
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
unset GNOME_KEYRING_CONTROL GNOME_KEYRING_PID
export XDG_DATA_HOME="$scratch/data" XDG_RUNTIME_DIR="$scratch/run" XDG_CONFIG_HOME="$scratch/config"
mkdir -p "$XDG_DATA_HOME" "$XDG_RUNTIME_DIR/keyring" "$XDG_CONFIG_HOME"

dbus-run-session -- bash -euo pipefail -c '
  # 为本次测试创建新密钥环，退出会话后随临时目录清理。
  head -c 32 /dev/urandom | base64 | tr -d "\n" |
    gnome-keyring-daemon --daemonize --unlock --components=secrets \
      --control-directory="$XDG_RUNTIME_DIR/keyring" >/dev/null
  BEIDANCI_TEST_SECRET_SERVICE=1 cargo test --locked --manifest-path src-tauri/Cargo.toml \
    --lib -- --ignored --exact platform::credentials::tests::isolated_secret_service_round_trip
'
