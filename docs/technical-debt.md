# Technical debt

## VK TURN provider validation

VK TURN is deferred from the Telemost release. Keep `vk_turn` out of published relay capabilities until the live acceptance checks pass. Telemost SFU and the existing direct Xray path can ship independently.

Fracture accepts provider-issued TURN credentials and the authenticated local TURN test passed. The remaining dependency is a VK-issued TURN grant that authorizes relaying to the operator's fixed gateway. [Operator inputs](../deploy/relay/runbook/operator-inputs.md)

Close this item after both macOS and Android discover the VK route through a private manifest and pass HTTPS through live VK TURN with direct access denied. Verify legacy direct connectivity before and after rolling back the staging configuration. [Relay acceptance checks](../deploy/relay/runbook/canary.md)

## Public release blockers

- **Linux Proxy.** The installed Debian 12 arm64 package passed mode selection, HTTPS egress through Xray, and PAC restoration in an isolated GNOME settings session. Complete the graphical login and recovery checks and verify the other supported Linux release targets. [Linux Proxy design and evidence](architecture/linux-proxy.md)
- **Linux VPN Tunnel.** The arm64 package passed a clean Ubuntu 24.04 install under systemd, HTTPS and DNS through VLESS/REALITY with `systemd-resolved`, and rollback after a disconnect, a service stop and a service crash. Repeat packaged verification on the remaining Linux release targets. [Packaged Tunnel verification](packaging/linux.md#packaged-tunnel-verification)
- **macOS VPN Tunnel.** The arm64 DMG passed native Tunnel routing, DNS, HTTPS egress and recovery after disconnect, service stop and crash in an isolated Tahoe VM. Complete the release smoke matrix on supported macOS hosts. [Packaged Tahoe verification](development/manual-testing.md#macos-tunnel-on-tahoe)

Applications can be built and tested privately while these blockers are open. [Public release matrix](release/RELEASING.md#readiness-for-a-public-repository)
