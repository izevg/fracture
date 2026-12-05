# Fracture — Release Architecture Baseline

Scope: Architecture of the desktop service, tray app, Android host and packaging; C3/C4 views.

This document fixes the **production layout**. It is the canonical reference for paths, artifacts, signing, and runtime boundaries.


Related docs:

- [Developer runbook](../development/setup.md) — day-to-day dev workflows (not user install)
- [Install paths](install-paths.md) — dev vs production tiers
- [Troubleshooting](../development/troubleshooting.md) — common failures and safe uninstall
- [Dev setup](../development/setup.md) — local smoke path
- [Manual smoke checklist](../development/manual-testing.md) — on-machine verification

---

## 1. Canonical brand contract

All production-facing identifiers use the **Fracture** OSS brand.

| Kind | Value |
|------|--------|
| Display / product name | `Fracture` |
| Machine prefix | `fracture` |
| Desktop tray app (bundle) | `Fracture.app` |
| Tray Tauri identifier | `io.fracture.client` |
| Service binary | `fracture-service` / `fracture-service.exe` |
| Tray binary (Cargo output) | `fracture` |
| Windows SCM service name | `FractureService` |
| macOS privileged service label | `io.fracture.service` |
| IPC (Unix) | `/var/run/fracture.sock` |
| IPC (Windows) | `\\.\pipe\Fracture` |
| Env vars (primary) | `FRACTURE_CONFIG`, `FRACTURE_STATE_DIR`, `FRACTURE_XRAY`, `FRACTURE_IPC`, `FRACTURE_SOCKET_GROUP` |
| Legacy env fallbacks | `ACCESS_PROXY_*` (honored when `FRACTURE_*` unset; migration only) |

Internal Rust crate names (`proxy-core`, `proxy-service`, `proxy-ipc`, `proxy-os`) and the Cargo package `fracture-multiplatform` remain **implementation modules** — not user-facing product names.

Artifact file names must use the `fracture-*` prefix (e.g. `fracture-<version>-macos-arm64.dmg`, `fracture-<version>-windows-x64.msi`).

---

## 2. Desktop hexagonal architecture

The desktop UI sends typed commands through local IPC, which authenticates the peer before forwarding requests. A single command actor owns connection state and coordinates Xray, network changes, and transport selection. The OS adapter snapshots the settings before applying changes and restores them on disconnect or recovery.

```mermaid
flowchart TD
    UI["Desktop UI shell"] --> IPC["Authenticated IPC boundary"]
    IPC --> Actor["Single-owner command actor"]
    Actor --> OS["OS network adapter: snapshot, apply, restore"]
    Actor --> Xray["Xray core"]
    Actor --> Registry["Pluggable transport registry"]
```

### Layering rules

| Crate / app | Role |
|-------------|------|
| `proxy-core` | Pure domain: config DTOs, Xray config generation, rules, IPC message types. No OS APIs, no Tauri. |
| `proxy-ipc` | Transport: Unix socket / named pipe, framing, default paths and env resolution. |
| `proxy-os` | `SystemProxyAdapter` implementations (macOS `networksetup`, Windows WinHTTP / WinINET split). |
| `proxy-service` | Daemon: config persistence, subscription pipeline, **Xray lifecycle**, IPC handlers, Windows SCM entry. |
| `apps/fracture-multiplatform` | Tray + settings window: IPC client only; **no** privileged proxy or Xray operations. |

Tray invokes service commands; service owns engine start/stop, config files, and system-layer proxy where configured.

---

## 3. Xray runtime ownership

**Rule:** The Xray process is always spawned and supervised by `fracture-service`, never by the tray GUI.

| Concern | Owner |
|---------|--------|
| Xray binary resolution | `proxy-service` (`engine.rs`) |
| Xray config write + `xray run -test` validation | `proxy-service` + `proxy-core` |
| Xray start/stop/restart | `proxy-service` |
| Subscription fetch / config generation | `proxy-service` + `proxy-core` |

**Tauri `bundle.externalBin`:** Allowed as a **bundling transport** — ship `xray` / `xray.exe` inside the app/installer layout so the service can resolve an executable-relative path in production. The tray must not exec Xray directly.

**Build source:** Official `third_party/xray-core` git submodule pinned via `build/xray/pinned-version.txt` (currently v26.3.27). Build with `./build/xray/build.sh`; artifacts in `target/xray/<target-triple>/xray(.exe)`; checksum manifest at `target/xray/manifest.json`. See [build/xray/README.md](../../build/xray/README.md). Built binaries are not committed to git.

**Dev override:** `FRACTURE_XRAY` (legacy `ACCESS_PROXY_XRAY`) points to a custom binary for local testing. Production must not depend on Homebrew, PATH, or manual installs.

### macOS production install

Signed `Fracture.app` + optional `.dmg` bundle:

- `fracture-service` and `xray` in `Contents/Resources/`
- `io.fracture.service.plist` in `Contents/Library/LaunchDaemons/`
- Registration via SMAppService from the tray app (no user shell scripts)

See [macOS production install](../packaging/macos.md).

---

## 4. Mobile and Android TV architecture

The Android UI adapts to phones, tablets, and TVs. Android's VpnService owns the VPN lifecycle and runs Xray locally. On Android TV, a phone can scan a QR code and send a subscription through a temporary HTTP listener on the TV. The transfer requires the same local Wi-Fi network and works without internet access.

```mermaid
flowchart TD
    UI["Adaptive UI: phone, tablet, TV"] --> VPN["VpnService and local runtime"]
    UI --> TV["Android TV pairing screen"]
    TV <-->|"Temporary pairing session"| LAN["Local Wi-Fi HTTP listener"]
    LAN <-->|"Scan QR, send subscription"| Phone["Phone browser"]
```

Two **product runtimes** share `proxy-core` config generation but use different OS integration.

| Aspect | Desktop (macOS / Windows) | Android (foundation 10.7) |
|--------|---------------------------|---------------------------|
| UI | Tauri tray (`io.fracture.client`) + Vite React settings SPA | Tauri Android + React |
| Privileged network path | LaunchDaemon / SCM service + OS proxy APIs | `VPNService` + TUN fd |
| Xray integration | Child process of `fracture-service` | `libXray.aar` built from `third_party/libXray` (separate from desktop binary) |
| System proxy | `networksetup`, WinHTTP (service), WinINET (tray user) | Not applicable — full-device VPN tunnel |
| Packaging | `.app` / `.dmg` / `.msi` | `.apk` / `.aab` |
| Shared code | `proxy-core` (config, VLESS, rules, tuning overlays) | Same `proxy-core`; platform lifecycle in Android layer |

Android is a **parallel runtime branch**: it shares product release gates, but not desktop service/process architecture. Do not port macOS LaunchDaemon or Windows SCM models to Android.

### Pluggable signaling transports

The core requests a connection through a transport port. The registry resolves the route to Direct, a credential-backed ICE Signaling Channel, or a subscription-provisioned WebRTC Signaling Channel. The alternate paths require user consent. The selected Xray profile still identifies the destination. [Signaling transport contracts](wl-bypass/README.md)

```mermaid
flowchart TD
    Port["Core transport port"] --> Registry["Transport registry"]
    Registry --> Direct["Direct adapter"]
    Registry --> ICE["ICE Signaling Channel adapter"]
    Registry --> RTC["WebRTC Signaling Channel adapter"]
```

---

## 5. OS support matrix (release targets)

Build and release targets:

| Platform | Architecture | Priority | Notes |
|----------|--------------|----------|--------|
| macOS | `arm64` (Apple Silicon) | **P0** | Primary dev and smoke platform |
| macOS | `x86_64` (Intel) | **P1** | Separate build or universal `.app` strategy in CI 10.9 |
| Windows | `x64` | **P0** | MSI + SCM service |
| Windows | `arm64` | **P2** | Build if official Xray Windows arm64 validates in 10.2 |
| Android | `arm64-v8a` | **P1** | Split APK and universal AAB |
| Android | `armeabi-v7a` | **P1** | Split APK and universal AAB for 32-bit devices, including Android TVs |
| Android | `x86_64` / `amd64` (emulator) | **P2** | Emulator smoke |

Linux desktop is **out of scope** for production installers (workspace may still compile on Linux for CI).

---

## 6. Production on-disk layout

Canonical paths are implemented in `crates/proxy-ipc/src/paths/product.rs` and honored by `fracture-service` with one-time migration from legacy Access Proxy paths.

### macOS

| Resource | Production path |
|----------|-----------------|
| Service binary (dev install script) | `/usr/local/bin/fracture-service` |
| Service binary (production install) | Inside signed app bundle / helper (10.4) |
| App config | `/usr/local/etc/fracture/config.toml` |
| Xray runtime config | `<config-dir>/xray-config.json` (default beside config) |
| State / working dir | `/usr/local/var/lib/fracture` |
| Logs | `/usr/local/var/log/fracture/` (`stdout.log`, `stderr.log` for LaunchDaemon) |
| IPC socket | `/var/run/fracture.sock` |
| LaunchDaemon label | `io.fracture.service` |

### Windows

| Resource | Production path |
|----------|-----------------|
| Service + Xray binaries | `%ProgramFiles%\Fracture\bin\fracture-service.exe`, `xray.exe` |
| Tray app | `%ProgramFiles%\Fracture\` (or per-user install dir per MSI design) |
| App config | `%ProgramData%\Fracture\config.toml` |
| Xray runtime config | `%ProgramData%\Fracture\xray-config.json` |
| Logs | `%ProgramData%\Fracture\logs\` |
| State (service) | `%ProgramData%\Fracture\state\` |
| Current-user proxy snapshot | `%LOCALAPPDATA%\Fracture\state\` |
| IPC | `\\.\pipe\Fracture` |
| SCM service name | `FractureService` |

### Environment overrides

| Variable | Purpose |
|----------|---------|
| `FRACTURE_CONFIG` | Absolute path to `config.toml` |
| `FRACTURE_STATE_DIR` | Service state directory (macOS default fixed; elsewhere derived from config parent) |
| `FRACTURE_XRAY` | Dev/test Xray binary override |
| `FRACTURE_IPC` | Unix socket path or Windows pipe name |
| `FRACTURE_SOCKET_GROUP` | Unix socket group (`staff` / user group in dev) |
| `RUST_LOG` | Tracing filter for service |

---

## 7. Production bundle contents (target layout)

### macOS — signed `.app` (primary runtime carrier)

Planned layout after 10.4 (conceptual):

```
Fracture.app/
  Contents/
    MacOS/fracture                 # tray binary
    Resources/
      fracture-service             # privileged helper binary (or Helper.app)
      xray                           # bundled Xray (from build pipeline)
      io.fracture.service.plist      # LaunchDaemon template for SMAppService
    Info.plist
```

- **Distribution:** `.dmg` (user download) wrapping `Fracture.app`.
- **Optional:** `.pkg` as **installer wrapper** only (first-boot convenience), not a runtime shell-script install path.
- **Privilege registration:** `SMAppService.daemon(plistName:)` from tray or Swift bridge — not `sudo` scripts.
- Tray registers/controls service; GUI never runs `networksetup` directly.

### Windows — MSI (primary)

See **[Windows packaging](../packaging/windows.md)**.

| Component | Install location |
|-----------|------------------|
| `fracture-service.exe` | `%ProgramFiles%\Fracture\bin\` |
| `xray.exe` | `%ProgramFiles%\Fracture\bin\` |
| Tray (`fracture.exe`) | `%ProgramFiles%\Fracture\` |
| Config / logs / state | `%ProgramData%\Fracture\` |
| SCM registration | `FractureService` via WiX `ServiceInstall` / `ServiceControl` |
| Shortcuts | Start menu; per-user `Run` autostart for tray |
| NSIS | **Secondary** — bootstrapper only if MSI UX requires it |

**WinINET / WinHTTP split (unchanged):** service manages WinHTTP when configured; tray manages current-user WinINET on enable/disable.

---

## 8. Production artifacts

| Platform | Primary artifact | Secondary / notes |
|----------|------------------|-------------------|
| macOS arm64 | `Fracture.app` + `fracture-<version>-macos-arm64.dmg` | Universal binary or separate Intel DMG |
| macOS x86_64 | `fracture-<version>-macos-x64.dmg` | Or universal `.app` |
| Windows x64 | `fracture-<version>-windows-x64.msi` | WiX via Tauri bundle |
| Windows arm64 | `fracture-<version>-windows-arm64.msi` | If Xray + CI validate |
| Linux amd64 / arm64 | `fracture-<version>-linux-<arch>.deb` | Native Debian package |
| Android arm64 | `fracture-<version>-android-arm64.apk` | Direct installation on `arm64-v8a` |
| Android armv7 | `fracture-<version>-android-armv7.apk` | Direct installation on `armeabi-v7a` |
| Android universal | `fracture-<version>-android-universal.aab` | Bundle distribution with both ARM ABIs |
| Android x86_64 | Emulator APK | CI / emulator lane |

Checksums + small metadata manifest (Xray commit, Go version, SHA256) ship alongside artifacts in release CI (10.9).

**Not production install paths:**

- `scripts/dev/install/macos.sh`, `scripts/dev/uninstall/macos.sh`
- `scripts/dev/install/windows.ps1`, `scripts/dev/uninstall/windows.ps1`
- `scripts/dev/tools/ipc-disable-proxy.py`, `apps/fracture-multiplatform/bundle/windows/ipc-disable-proxy.ps1`
- Manual `cargo run` / `cargo build` without installer

`scripts/check.sh` is a **developer quality gate**, not an end-user installer.

---

## 9. Signing and notarization assumptions

| Platform | Requirement | Posture |
|----------|-------------|---------------------|
| macOS app + helpers | Developer ID Application, Hardened Runtime | Required for production distributive; CI may skip until secrets configured (10.9) |
| macOS | Notarize + staple DMG/pkg | Required before public release |
| Windows | Authenticode on exe + MSI | Tray, service, Xray (if policy allows), MSI signed with timestamp |
| Android | Play signing / release keystore | The release workflow requires CI keystore secrets. CI smoke packages can be unsigned |

Unsigned CI artifacts are acceptable for **internal** matrix builds until signing secrets and release workflow land in 10.9.

---

## 10. Update boundaries

| Boundary | Policy |
|----------|--------|
| Tray app vs service | Tray may update UI without service restart; service upgrade may require tray reconnect to IPC |
| Config / Xray config | Service owns files; atomic replace after `xray run -test`; tray reads via IPC |
| Xray binary | Updated by installer or in-app “repair”; service resolves new path on restart |
| OS proxy state | Disable proxy on uninstall **before** removing binaries (both platforms) |
| Subscription secrets | Only in local `config.toml`; never logged; not in installer defaults |
| Legacy Access Proxy | One-time migration on service start (config, state, logs); install/uninstall scripts remove old SCM/launchd labels before Fracture |

Migration and uninstall details: [install-paths.md](install-paths.md), [troubleshooting.md](../development/troubleshooting.md).

### Signed in-app updates and distribution

Fracture checks for a newer release. Android store installations open the store, which manages package verification and installation. For direct Android and desktop updates, Fracture verifies the signed release manifest and the matching package before installation. On Android, the updater selects the APK for the running app's ABI.

```mermaid
flowchart TD
    Release["New release available"] --> Channel{"Platform and installation source"}
    Channel -->|"Android store"| Store["App store verifies and installs update"]
    Channel -->|"Android direct or desktop"| Verify{"Signed manifest and package valid?"}
    Verify -->|No| Stop["Reject update"]
    Verify -->|"Yes, Android"| APK["PackageInstaller"]
    Verify -->|"Yes, desktop"| Desktop["Desktop updater"]
```

See [release signing and distribution](../release/RELEASING.md).

---

## 11. CI baseline vs release pipeline

**CI** (`.github/workflows/ci.yml`) — manual smoke:

- `macos-latest`: `fmt`, `clippy`, `test`, pinned Xray build, frontend typecheck/build, unsigned `fracture-<version>-macos-arm64.dmg`
- `windows-latest`: `cargo check`, pinned Xray build, unsigned `fracture-<version>-windows-x64.msi`
- `ubuntu-latest`: Android SDK/NDK smoke, pinned `libXray.aar` build, Gradle resolve
- Submodule checkout + `scripts/release/verify-submodule.sh` before Xray/libXray builds

**Release** — installers are built locally. The manual workflow in `.github/workflows/release.yml` mirrors this build order.

1. Build Xray/libXray from pinned submodules per target lane
2. Build `fracture-service`
3. Build React frontend (`pnpm build` via Tauri)
4. Build the Tauri bundle (DMG, MSI, DEB, APK or AAB). Use `scripts/release/build/android.sh` for Android.
5. Package `fracture-*` names + `fracture-artifacts-manifest.json` (SHA256)
6. Smoke: `xray run -test`; codesign/signing verify when signing secrets present
7. Distribute the local installers and checksum manifest. The manual workflow can publish them to GitHub when run for a tag.

Details and signing secret placeholders: [release/RELEASING.md](../release/RELEASING.md).

---

## 12. Tauri configuration notes

Current `apps/fracture-multiplatform/tauri.conf.json`:

- `productName`: `Fracture`, `identifier`: `io.fracture.client`
- `bundle.targets`: `app`, `dmg`, `msi`
- **Frontend:** Vite + React + TypeScript (`apps/fracture-multiplatform/src/`), shadcn-style UI components
- `beforeDevCommand`: `pnpm dev` (port 1420), `devUrl`: `http://localhost:1420`
- `beforeBuildCommand`: `pnpm build`, `frontendDist`: `./dist`
- `bundle.resources`: staged `fracture-service` + `xray` (macOS); Windows service/Xray via WiX fragment
- `bundle.macos.files`: LaunchDaemon plist → `Contents/Library/LaunchDaemons/`
- `bundle.windows.wix`: `wix/fracture-production.wxs` (SCM service, ProgramData, tray autostart)

Local UI dev: `cd apps/fracture-multiplatform && pnpm dev` alongside `cargo tauri dev` (or tray with built assets).

---

## 13. Verification checklist (this document)

- [x] Release matrix: macOS arm64/x86_64, Windows x64/arm64, Android arm64/amd64 foundation
- [x] Artifact list: `.app`/`.dmg`/optional `.pkg`, `.msi`, `.apk`/`.aab`
- [x] Dev scripts explicitly excluded from user install path
- [x] Xray owned by service; Tauri externalBin is transport only
- [x] Desktop vs Android runtime split documented
- [x] Paths aligned with `proxy-ipc::product_paths`

When implementation changes paths or artifacts, update this file **before** merging packaging code.

---

## Architecture: C3 and C4


### C3: current

```
                          ┌────────────────────── desktop (macOS / Windows; Linux: NONE) ──────────────────────┐
 user ─► Tray app (Tauri, apps/fracture-multiplatform)                                                          │
         React UI ──invoke──► commands.rs ──IPC (len-prefixed JSON)──► fracture-service (root / LocalSystem)     │
         lib.rs poller GetStatus 4s                 /var/run/fracture.sock (0660 staff!)                         │
         health_recovery.rs                         \\.\pipe\Fracture (SDDL IU = any interactive user!)          │
         Windows: tray writes HKCU WinINet itself   handler.rs ── engine.rs ── spawn `xray run -c` (v25.10.15)  │
                                                    proxy-os: networksetup / netsh winhttp                       │
                          └──────────────────────────────────────────────────────────────────────────────────────┘
                          ┌────────────────────────────────── Android ───────────────────────────────────────────┐
 user ─► WebView UI ──invoke──► mobile.rs (sync cmds) ──run_mobile_plugin──► AndroidVpnPlugin.kt (Rust JNI thread)│
                                 build_android_xray_config_json (proxy-core)      │ startForegroundService      │
                                                                                  ▼                              │
                                 FractureVpnService.kt (main + worker threads) ─ VpnService.establish() ─ PFD   │
                                 XrayRuntime.kt (reflection) ─ libXray.aar (xray-core v26.3.27, tun inbound fd) │
                                 VpnStatusStore / VpnMetricsStore (HTTP /debug/vars, duplicate of Rust sampler) │
                          └──────────────────────────────────────────────────────────────────────────────────────┘
```

### C3: target

```
Tray app (UI only; no OS writes except per-user WinINet via service-approved path)
   │  typed IPC (ts-rs generated TS types), peer-authenticated
   ▼
fracture-service (root/SYSTEM; macOS launchd, Windows SCM, Linux systemd NEW)
   ├─ CommandActor (single owner of state, serialized mutations, no lock across I/O)
   ├─ ConnectionStrategy ── SystemProxy (proxy-os SystemProxyAdapter)
   │                     └─ Tunnel     (proxy-os TunnelRouteAdapter NEW: routes + DNS + snapshot/restore)
   ├─ XraySupervisor (state enum Stopped/Starting/Ready/Failed, watchdog, kill_on_drop/Job Object, cached version)
   ├─ SubscriptionCache (fetch once; build config from cache)
   └─ MetricsSampler (proxy-core xray_metrics parser — single implementation)
xray (single pin v26.3.27 for desktop AND libXray AAR)
   desktop proxy mode : mixed inbound
   desktop tunnel mode: tun inbound (utun / wintun / linux tun) + mixed inbound (probe/metrics), outbounds sockopt.interface bound to physical NIC

Android:
   mobile.rs (async cmds) ── XraySessionSpec (Rust-owned: config JSON, metrics port, inbound tag, MTU, DNS, log path)
   AndroidVpnPlugin ─► FractureVpnService: ONE serial lifecycle executor, startForeground-first, stopSelfResult(startId),
                       fd barrier (PFD closed only after StopXray returned AND GetXrayState()==false)
   XrayRuntime.kt: direct libXray calls (no reflection), TestXray preflight
   Status: single writer (service), push events via ACL-granted plugin listener; seq-numbered
```

### Ownership boundaries

| Concern | Owner | Notes |
| --- | --- | --- |
| xray JSON generation | `crates/proxy-core/src/xray/config/` ONLY | Kotlin must not rewrite/parse config (delete `prepareConfigForXray`, `extractActiveOutbound`, `resolveMetricsPort`, `resolveInboundTag`). |
| Share-link parsing | `crates/proxy-core/src/vless.rs` | libXray `ConvertShareLinksToXrayJson` not used (desktop has no libXray). |
| xray runtime desktop | `crates/proxy-service` supervisor | binary `xray` v26.3.27 from `third_party/xray-core`. |
| xray runtime Android | `XrayRuntime.kt` thin adapter over libXray AAR | AAR built with `replace github.com/xtls/xray-core => ../xray-core` so submodule is the single pin. |
| Metrics parse | `crates/proxy-core/src/xray_metrics.rs` | Desktop service + Android Rust side; Kotlin keeps OS-counter fallback only. |
| Routes/DNS in tunnel | `crates/proxy-os` `TunnelRouteAdapter` | xray v26.3.27 tun does NOT auto-route. |
| geo assets | none shipped (no geo rules supported) | untrack `gen/android/app/src/main/assets/geo*.dat`; validate rules reject `geoip:`/`geosite:` until a product decision. |
