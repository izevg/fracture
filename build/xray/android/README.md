# Android libXray AAR pipeline

Desktop Xray builds under `build/xray/` produce static, `CGO_ENABLED=0` Go binaries for macOS, Linux, and Windows. **That pipeline does not produce a suitable artifact for Android VPN integration.**

## Why Android is separate

- Fracture on Android expects Xray inside or beside the VPN / service process model (`VPNService`, per-app routing, possibly JNI).
- Official Xray on Android typically requires **Android NDK**, **CGO**, or a **gomobile** / AAR packaging path—not the same as shipping `target/xray/<desktop-triple>/xray`.
- Tauri Android and Play delivery may need ABI splits (`arm64-v8a`, `armeabi-v7a`, `x86_64`) and distinct signing/notarization rules.

## Source pin

Android uses the upstream [XTLS/libXray](https://github.com/XTLS/libXray) submodule at `third_party/libXray`, pinned by `pins/libxray.txt`.

`libXray` is intentionally separate from `third_party/xray-core`: the desktop pipeline builds a standalone CLI binary from `Xray-core`, while Android needs the gomobile wrapper and AAR surface exposed by `libXray`.

## Build locally

From repository root:

```bash
git submodule update --init --recursive
./scripts/release/verify-submodule.sh
./build/xray/android/build-aar.sh
```

The script:

1. Checks the libXray and Xray-core source pins and copies libXray to `target/xray/android/libXray-src`.
2. Resolves the staged Go module with local replacements for libXray and Xray-core.
3. Uses `gomobile` and `gobind` from the pin in `build/relay/pins/mobile.txt`. It installs them in `target/xray/android/mobile-tools` when the pinned binaries are missing.
4. Binds libXray and the relay API by default. Pass `--direct` to bind only libXray.
5. Checks the archive's Java APIs, four ABIs and 16 KiB native library alignment.
6. Writes `target/xray/android/libXray.aar` and its provenance manifest, then stages the archive in `apps/fracture-multiplatform/gen/android/app/libs`.

## Required tools

- Go from `../pins/go.txt`.
- Python 3 and a JDK.
- Android SDK and NDK.
- The direct archive uses Android API 21. The combined archive and Fracture use API 28.

## CI / release

CI and release workflows call `./build/xray/android/build-aar.sh` before Android Gradle/Tauri build steps. The checked-in `app/libs/README.md` stays as documentation only; `libXray.aar` is generated and ignored by git.

## Verdict

| Path | Verdict | Rationale |
|------|---------|-----------|
| Desktop static binary (`build/xray/build.sh`) on Android | **NO-GO** | No TUN fd integration; wrong artifact type for VPNService. |
| External `xray` subprocess on device | **NO-GO** | Process lifecycle, fd passing, and Play policy are not needed with gomobile. |
| **gomobile AAR + tun inbound** | **GO** | Aligns with `XrayInboundProfile::AndroidTun`, `VpnService` TUN fd handoff, and upstream `libXray.SetTunFd`. |

## Documentation

- Product architecture: [`docs/packaging/android.md`](../../../docs/packaging/android.md)
