#!/usr/bin/env bash
# DEV-ONLY: remove the local Linux systemd install. Idempotent.
set -euo pipefail

if [[ "${EUID}" -ne 0 ]]; then
  echo "Re-running with sudo..."
  exec sudo -E "$0" "$@"
fi

if systemctl list-unit-files fracture.service >/dev/null 2>&1; then
  systemctl disable --now fracture.service 2>/dev/null || true
fi
rm -f /etc/systemd/system/fracture.service
systemctl daemon-reload || true
rm -rf /usr/lib/fracture
rm -f /run/fracture/fracture.sock
echo "removed service and /usr/lib/fracture (group 'fracture' and config in /etc/fracture kept)"
