#!/bin/sh
# Debian prerm and RPM %preun: stop and disable the unit. Group and /etc/fracture are kept.
set -e

case "$1" in
  remove | deconfigure | 0)
    if command -v systemctl >/dev/null 2>&1; then
      systemctl --global disable fracture-proxy-session.service || true
    fi
    if [ -d /run/systemd/system ]; then
      systemctl disable --now fracture.service || true
    fi
    ;;
esac

exit 0
