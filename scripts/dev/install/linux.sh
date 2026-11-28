#!/usr/bin/env bash
# DEV-ONLY: local Linux systemd install for developers (no deb/rpm). See docs/development/setup.md
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
LIB_DIR="/usr/lib/fracture"
UNIT_SRC="${REPO_ROOT}/apps/fracture-multiplatform/bundle/linux/fracture.service"
UNIT_DST="/etc/systemd/system/fracture.service"
GROUP="fracture"
SERVICE_BIN="${FRACTURE_SERVICE_BIN:-${REPO_ROOT}/target/release/fracture-service}"
XRAY_BIN="${FRACTURE_XRAY:-}"

if [[ "${EUID}" -ne 0 ]]; then
  echo "Re-running with sudo..."
  exec sudo -E "$0" "$@"
fi

if [[ -z "${XRAY_BIN}" ]]; then
  triple="$(rustc -vV 2>/dev/null | awk '/host:/ {print $2}' || true)"
  for candidate in "${REPO_ROOT}/target/xray/${triple}/xray" "$(command -v xray || true)"; do
    if [[ -n "${candidate}" && -x "${candidate}" ]]; then
      XRAY_BIN="${candidate}"
      break
    fi
  done
fi

[[ -x "${SERVICE_BIN}" ]] || { echo "ERROR: missing ${SERVICE_BIN} (cargo build --release -p proxy-service)" >&2; exit 1; }
[[ -n "${XRAY_BIN}" && -x "${XRAY_BIN}" ]] || { echo "ERROR: xray not found (build/xray/build.sh or set FRACTURE_XRAY)" >&2; exit 1; }
[[ -f "${UNIT_SRC}" ]] || { echo "ERROR: missing ${UNIT_SRC}" >&2; exit 1; }

echo "== group =="
if ! getent group "${GROUP}" >/dev/null; then
  groupadd --system "${GROUP}"
  echo "created group ${GROUP}"
fi
if [[ -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
  if ! id -nG "${SUDO_USER}" | tr ' ' '\n' | grep -qx "${GROUP}"; then
    usermod -aG "${GROUP}" "${SUDO_USER}"
    echo "added ${SUDO_USER} to ${GROUP} (re-login required)"
  fi
fi

echo "== binaries =="
install -d -m 0755 "${LIB_DIR}"
install -m 0755 "${SERVICE_BIN}" "${LIB_DIR}/fracture-service"
install -m 0755 "${XRAY_BIN}" "${LIB_DIR}/xray"

echo "== unit =="
install -m 0644 "${UNIT_SRC}" "${UNIT_DST}"
systemctl daemon-reload
systemctl enable fracture.service
systemctl restart fracture.service

echo "installed. status: systemctl status fracture.service ; socket: /run/fracture/fracture.sock"
