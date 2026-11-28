#!/bin/zsh
# DEV-ONLY: uninstall local macOS dev service. See docs/architecture/overview.md for production uninstall.
set -euo pipefail
export PATH="/usr/bin:/bin:/usr/sbin:/sbin"

LABEL="io.fracture.service"
BINARY="/usr/local/bin/fracture-service"
CONFIG_DIR="/usr/local/etc/fracture"
CONFIG_FILE="${CONFIG_DIR}/config.toml"
PLIST="/Library/LaunchDaemons/${LABEL}.plist"
IPC_SOCKET="/var/run/fracture.sock"
SCRIPT_DIR="$(/usr/bin/dirname "$0")"

LEGACY_LABEL="local.access.proxy"
LEGACY_BINARY="/usr/local/bin/access-proxy-service"
LEGACY_PLIST="/Library/LaunchDaemons/${LEGACY_LABEL}.plist"
LEGACY_SOCKET="/var/run/access-proxy.sock"

if [[ "${EUID}" -ne 0 ]]; then
  echo "Re-running with sudo..."
  exec /usr/bin/sudo "$0" "$@"
fi

parse_managed_services() {
  local config="$1"
  if [[ ! -f "${config}" ]]; then
    echo "Wi-Fi"
    return
  fi

  /usr/bin/python3 - "${config}" <<'PY'
import re
import sys

path = sys.argv[1]
text = open(path, encoding="utf-8").read()
match = re.search(r"managed_network_services\s*=\s*\[(.*?)\]", text, re.S)
if not match:
    print("Wi-Fi")
    raise SystemExit(0)

services = re.findall(r'"([^"]+)"', match.group(1))
if not services:
    print("Wi-Fi")
else:
    for service in services:
        print(service)
PY
}

disable_system_proxy() {
  echo "== disable system proxy on managed services =="
  local service
  while IFS= read -r service; do
    [[ -z "${service}" ]] && continue
    echo "disable proxy: ${service}"
    /usr/sbin/networksetup -setwebproxystate "${service}" off 2>/dev/null || true
    /usr/sbin/networksetup -setsecurewebproxystate "${service}" off 2>/dev/null || true
    /usr/sbin/networksetup -setsocksfirewallproxystate "${service}" off 2>/dev/null || true
  done < <(parse_managed_services "${CONFIG_FILE}")
}

try_ipc_disable_proxy() {
  local helper="${SCRIPT_DIR}/../tools/ipc-disable-proxy.py"
  if [[ ! -f "${helper}" ]]; then
    return 1
  fi
  if [[ -S "${IPC_SOCKET}" ]] || [[ -e "${IPC_SOCKET}" ]]; then
    echo "== IPC DisableProxy (restore snapshot when service is up) =="
    FRACTURE_IPC="${IPC_SOCKET}" /usr/bin/python3 "${helper}" && return 0
  fi
  return 1
}

echo "== Fracture dev uninstall =="
echo

if ! try_ipc_disable_proxy; then
  echo "IPC DisableProxy skipped or failed; falling back to networksetup."
  disable_system_proxy
else
  echo "IPC DisableProxy succeeded; networksetup fallback skipped."
fi

echo
echo "== stop launchd service =="
if /bin/launchctl print "system/${LABEL}" >/dev/null 2>&1; then
  /bin/launchctl bootout system "${PLIST}" || true
  echo "bootout: system/${LABEL}"
else
  echo "not loaded: system/${LABEL}"
fi

if [[ -f "${PLIST}" ]]; then
  /bin/rm -f "${PLIST}"
  echo "removed: ${PLIST}"
fi

if [[ -e "${IPC_SOCKET}" ]]; then
  /bin/rm -f "${IPC_SOCKET}"
  echo "removed: ${IPC_SOCKET}"
fi

echo
echo "== remove legacy Access Proxy remnants (if present) =="
if /bin/launchctl print "system/${LEGACY_LABEL}" >/dev/null 2>&1; then
  /bin/launchctl bootout system "${LEGACY_PLIST}" || true
  echo "bootout legacy: system/${LEGACY_LABEL}"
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
echo "== optional binary removal =="
if [[ -x "${BINARY}" ]]; then
  if [[ -t 0 ]]; then
    printf "Remove binary ${BINARY}? [y/N] "
    read -r REMOVE_BIN
  else
    REMOVE_BIN="n"
    echo "non-interactive: keeping ${BINARY}"
  fi
  if [[ "${REMOVE_BIN}" =~ ^[Yy]$ ]]; then
    /bin/rm -f "${BINARY}"
    echo "removed: ${BINARY}"
  else
    echo "keep: ${BINARY}"
  fi
else
  echo "missing: ${BINARY}"
fi

echo
echo "Kept by default:"
echo "  ${CONFIG_DIR}/ (config and generated xray config)"
echo "  /usr/local/var/log/fracture/"
echo "  /usr/local/var/lib/fracture/"
echo
echo "Current scutil --proxy:"
/usr/sbin/scutil --proxy
