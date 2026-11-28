# Generated libXray AAR

Fracture's Android VPN layer uses **reflection** to talk to [libXray](https://github.com/XTLS/libXray). The app compiles and runs without this library, but VPN start will transition to `xray_runtime_missing` until an AAR is bundled.

## Build the AAR

Use the repository pipeline from the workspace root:

```bash
git submodule update --init --recursive
./build/xray/android/build-aar.sh
```

The script builds upstream `third_party/libXray` in a clean copy under `target/xray/android/libXray-src`, then copies the produced AAR here:

```text
apps/fracture-multiplatform/gen/android/app/libs/libXray.aar
```

`*.aar` files in this directory are generated release inputs and are ignored by git. CI runs the same script before Android Gradle/Tauri builds.

## Runtime contract

At runtime Fracture looks for `libXray.LibXray` and calls:

1. `setTunFd(int)` — must run **before** starting Xray, using a **duplicated** fd from `VpnService.Builder.establish()` (`ParcelFileDescriptor.dup()`). Never pass the raw VpnService PFD fd: Java close recycles the number while gVisor may still hold it, and the next connect crashes the process. After `stopXray()`, Fracture writes `setTunFd(-1)` so `XRAY_TUN_FD` cannot leak into the next session.
2. `registerDialerController` / `registerListenerController` — `VpnService.protect(fd)` for outbound sockets.
3. `runXrayFromJSON(String)` — base64-encoded JSON request:

   ```json
   {
     "datDir": "<filesDir>/xray",
     "mphCachePath": "<filesDir>/xray/mph.cache",
     "configJSON": "<full Xray config JSON>"
   }
   ```

4. `stopXray()` — best-effort shutdown on stop/revoke/destroy.

Pin: `build/xray/pins/libxray.txt` (currently **v26.3.27+** with TUN fd API).

Geo data files (`geoip.dat`, `geosite.dat`) are not bundled; rules with `geoip:`/`geosite:` prefixes are rejected by validation.

## Verify

After building the AAR, rebuild the APK and confirm VPN start reaches `connected` instead of `xray_runtime_missing`. Check logcat tag `FractureVpnService` for startup errors.

Release note:

- `proguard-rules.pro` contains keep rules for `libXray.LibXray` reflection path.
- On Android 13+, app notifications must be enabled, otherwise VPN start is rejected before service launch.
