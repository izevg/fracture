# Technical debt

## ICE Signaling Channel validation

The credential-backed channel passed authenticated local testing. Publishing its capability requires an end-to-end check with credentials authorized for the operator's fixed Xray gateway. The WebRTC Signaling Channel and Direct can be verified independently.

On macOS and Android, verify discovery through a private manifest and independent HTTPS through the ICE Signaling Channel with the test client's Direct route disabled. Verify Direct before and after rolling back the staging configuration. [Relay acceptance checks](architecture/wl-bypass/vps.md#приёмка-и-откат)

## Public release blockers

- **Linux Proxy.** The installed Debian 12 arm64 package passed mode selection, HTTPS egress through Xray, and PAC restoration in an isolated GNOME settings session. Complete the graphical login and recovery checks and verify the other supported Linux release targets. [Linux Proxy design and evidence](architecture/linux-proxy.md)
- **Linux VPN Tunnel.** The arm64 package passed a clean Ubuntu 24.04 install under systemd, HTTPS and DNS through VLESS/REALITY with `systemd-resolved`, and rollback after a disconnect, a service stop and a service crash. Repeat packaged verification on the remaining Linux release targets. [Packaged Tunnel verification](packaging/linux.md#packaged-tunnel-verification)
- **macOS VPN Tunnel.** The arm64 DMG passed native Tunnel routing, DNS, HTTPS egress and recovery after disconnect, service stop and crash in an isolated Tahoe VM. Complete the release smoke matrix on supported macOS hosts. [Packaged Tahoe verification](development/manual-testing.md#macos-tunnel-on-tahoe)

Applications can be built and tested privately while these blockers are open. [Public release matrix](release/RELEASING.md#readiness-for-a-public-repository)
