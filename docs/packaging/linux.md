# Linux packaging and development install

Scope: Linux Debian package and local development install.

## Debian package

Run `./scripts/release/stage/linux.sh` from the repository root, then run `cargo tauri build --bundles deb` from `apps/fracture-multiplatform`. The stage builds both services and checks their revision before packaging. The package installs `fracture-proxy-session.service` as a systemd user unit and enables it for graphical logins. The worker registers only in a GNOME session. [systemd graphical session target](https://www.freedesktop.org/software/systemd/man/latest/systemd.special.html#graphical-session.target)

Add the desktop account to the `fracture` group and log out and back in so the user manager inherits socket access. In GNOME, `systemctl --user status fracture-proxy-session.service` shows the desktop worker and `systemctl status fracture.service` shows the system service. Removing the package disables the user unit and stops the system service. Its socket closure triggers settings restoration by the worker.

## Development install

1. `cargo build --release -p proxy-service` and `./build/xray/build.sh` (or set `FRACTURE_XRAY`).
2. `sudo ./scripts/dev/install/linux.sh` — creates group `fracture`, adds `$SUDO_USER`, installs
   `fracture-service` + `xray` to `/usr/lib/fracture/`, installs and enables `fracture.service`.
3. Re-login so group membership applies. `sudo ./scripts/dev/uninstall/linux.sh` reverses it.

## IPC socket (platform data, not a wire change)

| Item | Value |
| --- | --- |
| Path | `/run/fracture/fracture.sock` (`proxy_ipc::paths::LINUX_SOCKET_PATH`) |
| Directory | systemd `RuntimeDirectory=fracture`, `Group=fracture` → `root:fracture 0750` (group can traverse) |
| Group | `fracture` (unit sets `FRACTURE_SOCKET_GROUP`) |
| Mode | `0660` (`root:fracture`; the access gate — others get EACCES) |

macOS keeps `/var/run/fracture.sock`; Windows keeps `\\.\pipe\Fracture`. `FRACTURE_IPC` still overrides.

## Unit

`packaging/linux/fracture.service`: root (v1), `AmbientCapabilities=CAP_NET_ADMIN CAP_NET_BIND_SERVICE`,
`Group=fracture`, `Restart=on-failure`, hardening (`NoNewPrivileges`, `ProtectSystem=true`, `ProtectHome`, `PrivateTmp`, `RestrictAddressFamilies`). The service writes its configuration and the plain resolver under `/etc`. Tunnel mode needs access to `/dev/net/tun` and `CAP_NET_ADMIN`.

## Packaged Tunnel verification

The arm64 `.deb` from `3d4f2f0` passed a clean install on Ubuntu 24.04 with systemd 255 and an active `systemd-resolved`. The installer enabled and started the system daemon and enabled the graphical-session unit. An unprivileged client imported a profile over the Fracture IPC socket and connected in Tunnel mode. An independent HTTPS request returned `200`, and the VLESS/REALITY server observed the HTTPS and DNS connections.

For `systemd-resolved`, Fracture journals a host-only IPv4 address when the TUN interface has no global IPv4 address. That address lets the resolver activate DNS on the link. The test checked the routing domain, the TUN address, and a DNS answer attributed to the TUN link. Disconnect, `systemctl stop`, and an automatic restart after SIGKILL restored the route tables, rules, and original resolver state. Uninstall removed the daemon, socket, and enabled unit links. [systemd link eligibility](https://github.com/systemd/systemd/blob/v255/src/resolve/resolved-link.c#L616-L644)

## Verify permissions / troubleshooting

```bash
stat -c '%U:%G %a' /run/fracture /run/fracture/fracture.sock   # root:fracture 750 / root:fracture 660
id -nG                                                          # must list `fracture`
socat - UNIX-CONNECT:/run/fracture/fracture.sock </dev/null     # no "Permission denied"
```

`EACCES` / "Permission denied" on connect: the shell predates the group change. Log out and back in
(or `newgrp fracture`) and re-check `id -nG`. If `id -nG` lists it and the dir is not `root:fracture`, run
`sudo systemctl restart fracture` (the runtime dir is recreated on start).
