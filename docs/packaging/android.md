# Android app runtime

Scope: Android runtime, build and signing.

Fracture on Android is a **separate runtime** from the desktop tray + system-proxy daemon. This document describes the current mobile runtime: subscription flow, VPNService lifecycle, telemetry/log bridge, and AAR integration requirements.

## Release status

Android build is production-capable only when `libXray.aar` is bundled into `app/libs`. Without AAR, VPN start is intentionally blocked with status `xray_runtime_missing`.

## Architecture

```mermaid
flowchart TB
  subgraph ui [Tauri WebView React]
    MobileUI[MobileApp tabs]
  end
  subgraph rust [fracture-multiplatform mobile target]
    MobileCmd[mobile commands]
    ProxyCore[proxy-core]
    Persist[mobile_persistence]
    SettingsBridge[AndroidSettingsPlugin]
  end
  subgraph native [Android native layer]
    VPN[VpnService]
    TUN[TUN fd]
    Xray[libXray gomobile AAR]
  end
  MobileUI --> MobileCmd
  MobileCmd --> ProxyCore
  MobileCmd --> Persist
  MobileCmd --> SettingsBridge
  SettingsBridge --> AndroidSettings[Android Settings intents]
  VPN --> TUN
  TUN -.-> Xray
  ProxyCore -.-> Xray
```

| Layer | Responsibility |
|-------|----------------|
| `proxy-core` | Subscription parse, `XrayInboundProfile::AndroidTun`, rules, routing tag `tun-in` |
| `apps/fracture-multiplatform` mobile | `#[cfg(mobile)]` setup without tray/IPC; preview + runtime status commands |
| Android native | `VpnService`, foreground notification, TUN fd handoff to libXray |
| Desktop adapters | **Not used** on Android (no WinINET / networksetup) |

## Config split

- Desktop: `local_port`, `managed_network_services`, `manage_winhttp`, mixed inbound.
- Android: `AppConfig.android` (`AndroidRuntimeConfig`: `tun_stack`, `per_app_mode`) plus TUN inbound in generated Xray JSON.

## Mobile UI

On `get_app_surface() === "mobile"`, React loads `MobileApp` with screens: **Connection**, **Subscriptions**, **Routing**, **Advanced**, and **Setup wizard**. Desktop UI remains unchanged behind `DesktopApp`.

**Edge-to-edge safe area.** `MainActivity` calls `enableEdgeToEdge()`. The shell uses `viewport-fit=cover` in `index.html` and the scoped `mobile-safe-area` utility (`env(safe-area-inset-*)` padding) so headers and actions are not hidden under the status or navigation bars.

**Connection** — real VPN toggle, status banners, active profile card, live log stream.

**Subscriptions** — URL | Body source toggle. **Preview** calls `preview_android_xray_config`; **Install / Save** calls `install_android_subscription`; delete clears stored subscription and desired VPN reconnect state.

**Routing** — topology, runtime/setup checklist, settings deep-links.

**Advanced** — telemetry charts, log stream, utility actions, and runtime diagnostics.

## Mobile commands

| Command | Purpose |
|---------|---------|
| `get_mobile_runtime_status` | Platform, VPN phase, typed `setup_steps` checklist |
| `get_android_permission_status` | SDK version, notifications, battery optimization (where queryable) |
| `open_android_settings` | Deep link to Android Settings via `AndroidSettingsPlugin` |
| `preview_android_xray_config` | Validate URL or body; preview Android TUN config (no persist) |
| `install_android_subscription` | Validate, preview, and persist foundation subscription |
| `get_stored_android_subscription` | Restore persisted subscription for UI on launch |
| `prepare_android_vpn` / `start_android_vpn` / `stop_android_vpn` | VPN permission flow and VPNService lifecycle control |
| `get_android_vpn_status` / `get_android_vpn_logs` / `get_android_vpn_metrics` | Runtime status, sanitized logs, telemetry snapshots |

No desktop service IPC, LaunchDaemon, WinINET, or system-proxy adapters are used on mobile.

## Permissions & setup wizard

The Permissions tab implements the foundation setup wizard (not a production VPN grant flow). Steps cover VPN readiness (`planned` until `VpnService.prepare()` exists), notifications (`POST_NOTIFICATIONS` on Android 13+), battery optimization exemption, app details, and VPN settings fallbacks.

`AndroidManifest.xml` declares `android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` for the battery-exemption request intent. No root-only or privileged hacks.

## Local development

### Prerequisites

- Android SDK + NDK (Android Studio or `sdkmanager`)
- Android API 28+ device/emulator (`libXray.aar` declares minSdk 28)
- Rust Android targets: `aarch64-linux-android`, `armv7-linux-androideabi`, `i686-linux-android`, `x86_64-linux-android`
- Java 17+

### Initialize Android project (once per machine)

From repository root:

```bash
cd apps/fracture-multiplatform
cargo tauri android init
```

This creates `gen/android/` and Gradle wiring. Requires `ANDROID_HOME` or `ANDROID_SDK_ROOT`.

### Build APK/AAB

```bash
git submodule update --init --recursive
./scripts/release/build/android.sh
```

`scripts/release/build/android.sh` verifies submodule pins, builds and stages `libXray.aar`, installs frontend dependencies, and builds the Android packages with Tauri. `FRACTURE_ANDROID_TARGET` defaults to `aarch64` and accepts `armv7`, `i686`, `x86_64`, a comma-separated target list, or `universal` for all four ABIs. By default, Gradle puts the selected ABIs in its universal APK and AAB flavors. Set `FRACTURE_ANDROID_SPLIT_APK=true` with multiple targets to build one APK per ABI and one AAB for all selected ABIs.

### Local signed release APK/AAB

Load the local signing settings and build the same package set as release CI.

```bash
source ~/.fracture/android-signing.env
FRACTURE_ANDROID_REQUIRE_RELEASE_SIGNING=true FRACTURE_ANDROID_TARGET=aarch64,armv7 \
  FRACTURE_ANDROID_SPLIT_APK=true ./scripts/release/build/android.sh
./scripts/release/package-artifacts.sh android arm64
./scripts/release/package-artifacts.sh android armv7
./scripts/release/package-artifacts.sh android universal
```

Release packages go in `target/release/dist/`.

- `fracture-<version>-android-arm64.apk` for direct installation on `arm64-v8a` devices.
- `fracture-<version>-android-armv7.apk` for direct installation on `armeabi-v7a` devices, including Android TVs with a 32-bit userspace.
- `fracture-<version>-android-universal.aab` for Google Play and bundle installers that support ABI splits. It contains both ARM ABIs.

Direct in-app updates select the APK that matches the running app's ABI.

For CI, set `FRACTURE_ANDROID_KEYSTORE_BASE64`, `FRACTURE_ANDROID_KEYSTORE_PASSWORD`, `FRACTURE_ANDROID_KEY_ALIAS`, and `FRACTURE_ANDROID_KEY_PASSWORD` in GitHub Actions secrets. Tagged releases set `FRACTURE_ANDROID_REQUIRE_RELEASE_SIGNING=true`; manual smoke builds can omit signing secrets.

### Without SDK (Rust-only smoke)

```bash
rustup target add aarch64-linux-android
cd apps/fracture-multiplatform
cargo check --target aarch64-linux-android -p fracture-multiplatform
```

Requires `gen/android` from `tauri android init` for full mobile linking.

## CI

Primary CI (`quality-gates`) builds desktop tray + frontend. The Android lane verifies the committed Gradle scaffold and runs the reproducible `libXray.aar` build so `app/libs/libXray.aar` is present before packaging. The AAR build strips Go symbol and debug tables and checks that shared libraries retain 16 KB page alignment. Release CI verifies the signatures and native libraries of all three Android packages before uploading them.

## Xray spike verdict

See [`build/xray/android/README.md`](../../build/xray/android/README.md):

- **GO**: gomobile AAR + Xray `tun` inbound with VPNService TUN fd (preferred).
- **NO-GO**: Reusing desktop `CGO_ENABLED=0` static `xray` binaries on Android.

## Related files

- `apps/fracture-multiplatform/tauri/mobile/mod.rs` — mobile commands and setup-step DTOs
- `apps/fracture-multiplatform/tauri/mobile/subscription.rs` — URL/body fetch and validation
- `apps/fracture-multiplatform/tauri/mobile/persistence.rs` — `AppData/mobile-foundation/subscription.json`
- `apps/fracture-multiplatform/tauri/android/settings_plugin.rs` — Rust wrapper for settings bridge
- `apps/fracture-multiplatform/gen/android/app/src/main/java/io/fracture/client/plugin/AndroidSettingsPlugin.kt` — Settings intents
- `apps/fracture-multiplatform/src/platforms/mobile/MobileApp.tsx` — tab shell and shared state
- `apps/fracture-multiplatform/src/platforms/mobile/screens/*` — Overview, Permissions, Subscription, Diagnostics tabs
- `apps/fracture-multiplatform/tauri/lib.rs` — `#[cfg(desktop)]` vs `#[cfg(mobile)]`
- `crates/proxy-core/src/config/mobile.rs` — Android config fields
- `crates/proxy-core/src/xray/config/` — `XrayInboundProfile::AndroidTun`
