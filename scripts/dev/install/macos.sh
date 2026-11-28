#!/bin/zsh
# DEV-ONLY: local macOS service install for developers. Not a production user install path.
# Production: signed Fracture.app + DMG/MSI — see docs/architecture/overview.md
set -euo pipefail

USER_HOME="${HOME}"
IPC_SOCKET_GROUP="staff"
if [[ -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
  USER_HOME="$(/usr/bin/dscl . -read "/Users/${SUDO_USER}" NFSHomeDirectory 2>/dev/null | /usr/bin/awk '{print $2}')"
  [[ -n "${USER_HOME}" ]] || USER_HOME="/Users/${SUDO_USER}"
  IPC_SOCKET_GROUP="$(/usr/bin/id -gn "${SUDO_USER}" 2>/dev/null || echo "staff")"
fi

export PATH="/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/opt/homebrew/opt/rustup/bin:/usr/local/bin:${USER_HOME}/.cargo/bin:${HOME}/.cargo/bin"

LABEL="io.fracture.service"
BINARY="/usr/local/bin/fracture-service"
CONFIG_DIR="/usr/local/etc/fracture"
CONFIG_FILE="${CONFIG_DIR}/config.toml"
STATE_DIR="/usr/local/var/lib/fracture"
LOG_DIR="/usr/local/var/log/fracture"
PLIST="/Library/LaunchDaemons/${LABEL}.plist"
PORT="12334"
IPC_SOCKET="/var/run/fracture.sock"

LEGACY_LABEL="local.access.proxy"
LEGACY_BINARY="/usr/local/bin/access-proxy-service"
LEGACY_PLIST="/Library/LaunchDaemons/${LEGACY_LABEL}.plist"
LEGACY_SOCKET="/var/run/access-proxy.sock"

SCRIPT_DIR="$(/usr/bin/dirname "$0")"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && /bin/pwd)"

if [[ "${EUID}" -ne 0 ]]; then
  echo "Re-running with sudo..."
  exec /usr/bin/sudo "$0" "$@"
fi

write_root_file() {
  local mode="$1"
  local path="$2"
  local tmp
  tmp="$(/usr/bin/mktemp)"
  /bin/cat > "${tmp}"
  /usr/bin/install -o root -g wheel -m "${mode}" "${tmp}" "${path}"
  /bin/rm -f "${tmp}"
  echo "write: ${path}"
}

echo "== remove legacy Access Proxy install (if present) =="
if /bin/launchctl print "system/${LEGACY_LABEL}" >/dev/null 2>&1; then
  echo "bootout legacy service: system/${LEGACY_LABEL}"
  /bin/launchctl bootout system "${LEGACY_PLIST}" || true
fi
if [[ -f "${LEGACY_PLIST}" ]]; then
  /bin/rm -f "${LEGACY_PLIST}"
  echo "removed: ${LEGACY_PLIST}"
fi
if [[ -x "${LEGACY_BINARY}" ]]; then
  /bin/rm -f "${LEGACY_BINARY}"
  echo "removed: ${LEGACY_BINARY}"
fi
if [[ -e "${LEGACY_SOCKET}" ]]; then
  /bin/rm -f "${LEGACY_SOCKET}"
  echo "removed: ${LEGACY_SOCKET}"
fi

echo
echo "== preflight =="
CARGO_BIN="$(command -v cargo || true)"
if [[ -z "${CARGO_BIN}" && -x "${USER_HOME}/.cargo/bin/cargo" ]]; then
  CARGO_BIN="${USER_HOME}/.cargo/bin/cargo"
fi
if [[ -z "${CARGO_BIN}" && -x "/opt/homebrew/opt/rustup/bin/cargo" ]]; then
  CARGO_BIN="/opt/homebrew/opt/rustup/bin/cargo"
fi
if [[ -z "${CARGO_BIN}" && -x "/usr/local/bin/cargo" ]]; then
  CARGO_BIN="/usr/local/bin/cargo"
fi

if [[ -z "${CARGO_BIN}" ]]; then
  echo "ERROR: cargo not found on PATH"
  echo "Checked PATH and ${USER_HOME}/.cargo/bin/cargo"
  echo "Install Rust: https://rustup.rs/"
  exit 1
fi
echo "cargo: ${CARGO_BIN}"

XRAY_BIN="$(command -v xray || true)"
if [[ -z "${XRAY_BIN}" && -x "/opt/homebrew/opt/xray/bin/xray" ]]; then
  XRAY_BIN="/opt/homebrew/opt/xray/bin/xray"
fi
if [[ -z "${XRAY_BIN}" && -x "/usr/local/bin/xray" ]]; then
  XRAY_BIN="/usr/local/bin/xray"
fi
if [[ -z "${XRAY_BIN}" ]]; then
  echo "ERROR: xray not found on PATH"
  echo "Install first: brew install xray"
  exit 1
fi
echo "xray: ${XRAY_BIN}"
"${XRAY_BIN}" version

echo
echo "== build release binary =="
(
  cd "${REPO_ROOT}"
  "${CARGO_BIN}" build --release -p proxy-service
)
BIN_SRC="${REPO_ROOT}/target/release/fracture-service"
if [[ ! -x "${BIN_SRC}" ]]; then
  echo "ERROR: expected binary at ${BIN_SRC}"
  exit 1
fi

echo
echo "== directories =="
/usr/bin/install -d -o root -g wheel -m 0755 "${CONFIG_DIR}"
/usr/bin/install -d -o root -g wheel -m 0755 "${STATE_DIR}"
/usr/bin/install -d -o root -g wheel -m 0755 "${LOG_DIR}"

echo
echo "== install binary =="
/usr/bin/install -o root -g wheel -m 0755 "${BIN_SRC}" "${BINARY}"
echo "install: ${BINARY}"

if [[ ! -f "${CONFIG_FILE}" ]]; then
  echo
  echo "== default config =="
  write_root_file 0644 "${CONFIG_FILE}" <<'EOF'
local_port = 12334
managed_network_services = ["Wi-Fi"]
EOF
else
  echo "keep: ${CONFIG_FILE}"
fi

echo
echo "== LaunchDaemon plist =="
write_root_file 0644 "${PLIST}" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>${LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${BINARY}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>FRACTURE_CONFIG</key>
    <string>${CONFIG_FILE}</string>
    <key>FRACTURE_STATE_DIR</key>
    <string>${STATE_DIR}</string>
    <key>FRACTURE_SOCKET_GROUP</key>
    <string>${IPC_SOCKET_GROUP}</string>
    <key>FRACTURE_XRAY</key>
    <string>${XRAY_BIN}</string>
    <key>RUST_LOG</key>
    <string>info</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>WorkingDirectory</key>
  <string>${STATE_DIR}</string>
  <key>StandardOutPath</key>
  <string>${LOG_DIR}/stdout.log</string>
  <key>StandardErrorPath</key>
  <string>${LOG_DIR}/stderr.log</string>
</dict>
</plist>
EOF

echo
echo "== launchd bootstrap =="
if /bin/launchctl print "system/${LABEL}" >/dev/null 2>&1; then
  echo "bootout existing service"
  /bin/launchctl bootout system "${PLIST}" || true
fi
/bin/launchctl bootstrap system "${PLIST}"
/bin/launchctl enable "system/${LABEL}"
/bin/launchctl kickstart -k "system/${LABEL}"

echo
echo "== listener check =="
for _ in 1 2 3 4 5; do
  if /usr/bin/nc -z 127.0.0.1 "${PORT}" >/dev/null 2>&1; then
    echo "ok: 127.0.0.1:${PORT}"
    break
  fi
  /bin/sleep 1
done
if ! /usr/bin/nc -z 127.0.0.1 "${PORT}" >/dev/null 2>&1; then
  echo "warn: 127.0.0.1:${PORT} not listening yet (engine may start after subscription install)"
fi

echo
echo "== IPC socket =="
if [[ -S "${IPC_SOCKET}" ]]; then
  echo "ok: ${IPC_SOCKET}"
else
  echo "pending: ${IPC_SOCKET} (created when service binds IPC listener)"
fi

echo
echo "Installed Fracture dev service."
echo
echo "Paths:"
echo "  binary:  ${BINARY}"
echo "  config:  ${CONFIG_FILE}"
echo "  logs:    ${LOG_DIR}/"
echo "  IPC:     ${IPC_SOCKET}"
echo "  launchd: system/${LABEL}"
echo
echo "Status checks:"
echo "  sudo launchctl print system/${LABEL}"
echo "  nc -z 127.0.0.1 ${PORT} && echo listener ok"
echo "  tail -f ${LOG_DIR}/stderr.log"
echo "  scutil --proxy"
echo
echo "Enable/disable system proxy via tray or IPC DisableProxy/EnableProxy."
echo "Uninstall: sudo ${REPO_ROOT}/scripts/dev/uninstall/macos.sh"
