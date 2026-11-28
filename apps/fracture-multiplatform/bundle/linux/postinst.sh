#!/bin/sh
# Debian postinst and RPM %post: system group, default config (never overwritten), unit enable.
set -e

GROUP="fracture"
CONF_DIR="/etc/fracture"

case "$1" in
  configure | [1-9]*)
    if ! getent group "$GROUP" >/dev/null 2>&1; then
      groupadd --system "$GROUP"
    fi

    install -d -m 0755 "$CONF_DIR"
    install -d -m 0755 /var/log/fracture
    if [ ! -f "$CONF_DIR/config.toml" ]; then
      install -m 0644 /usr/share/fracture/default-config.toml "$CONF_DIR/config.toml"
    fi

    if command -v systemctl >/dev/null 2>&1; then
      systemctl --global enable fracture-proxy-session.service
    fi

    if [ -d /run/systemd/system ]; then
      systemctl daemon-reload || true
      systemctl enable fracture.service || true
      systemctl restart fracture.service || true
    fi
    ;;
esac

exit 0
