# Third-Party Relay Adapter Notices

Fracture itself is licensed under MPL-2.0 (see repository `LICENSE`).
The relay adapter pipeline incorporates and patches the following pinned upstream repositories at build time (`build/relay/ensure-upstream.sh`):

## TheAirBlow/Turnable (v0.8.7)
- Upstream repository: https://github.com/TheAirBlow/Turnable
- Pinned commit: `dc945325eb9794c031d401b3cf09168336115791`
- Upstream license: GNU General Public License v2.0 (GPLv2)
- Local patches: `build/relay/patches/turnable-v0.8.7.patch`
  - Pre-bound listener injection (`StartWithListeners`, `BoundAddr`) to eliminate loopback close/rebind races.
  - Per-session `NetHooks` injection (`DialContext`, `ListenPacket`, `LookupIP`, proxy-free HTTP/WS, no disk DNS cache).
  - Removal of `QUIT_AFTER_AUTH` process exits and captcha challenge automation; returns `ErrChallengeRequired` so Fracture fails closed with `bootstrap_unavailable`.
  - Explicit TURN credential support for controlled fixture verification.

## kulikov0/whitelist-bypass (v0.5.2)
- Upstream repository: https://github.com/kulikov0/whitelist-bypass
- Pinned commit: `c2db47afaf6708d6734478b2d5ce01865043f5ed`
- Upstream license: MIT License
- Local patches: `build/relay/patches/whitelist-bypass-v0.5.2.patch`
  - Injects custom `DialContext` into `TelemostHeadlessJoiner` for HTTP and WebSocket signaling so socket protection/binding and endpoint approval apply to all external sockets.
  - Enables strict TLS certificate verification (`InsecureSkipVerify: false` with `ServerName`).
  - Interruptible waiting-room polling on `Close()`.

Distribution note: Any release artifact combining GPLv2 Turnable code (such as `libXray.aar` when built with VK relay enabled or the desktop `fracture-relay` binary) must comply with GPLv2 source-availability and notice obligations before distribution.
