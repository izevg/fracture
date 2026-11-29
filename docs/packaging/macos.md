# macOS production install

Scope: MacOS production install, signing and DMG.

Download the macOS arm64 **DMG** from [GitHub Releases](https://github.com/izevg/fracture/releases/latest) and copy **Fracture.app** into **Applications**. Public packages are ad-hoc signed.

## Artifact

| Item | Location in bundle |
|------|-------------------|
| Tray | `Contents/MacOS/fracture` |
| Privileged daemon | `Contents/Resources/fracture-service` |
| Bundled Xray | `Contents/Resources/xray` |
| LaunchDaemon plist | `Contents/Library/LaunchDaemons/io.fracture.service.plist` |

Registration uses **SMAppService** (`SMAppService.daemon(plistName: "io.fracture.service.plist")`) on macOS 13+.

## User flow

1. Open the installed **Fracture.app** from **Applications**. If Gatekeeper blocks the first launch, use **System Settings → Privacy & Security → Open Anyway**. For the official download, the Terminal equivalent is:

   ```bash
   xattr -dr com.apple.quarantine "/Applications/Fracture.app"
   open "/Applications/Fracture.app"
   ```

   See the [macOS user installation guide](https://izevg.github.io/fracture/guide/install/) and [Apple's instructions](https://support.apple.com/en-us/102445).
2. If the service is not reachable, Fracture opens the **Start the Fracture background service** wizard.
3. Click **Register service**.
4. If status is **requires approval**, click **Open Login Items**, then enable `io.fracture.service` in System Settings → General → Login Items.
5. For unsigned OSS/local builds, click **Install unsigned service**. macOS shows an administrator prompt; Fracture copies bundled `fracture-service` + `xray` to `/usr/local/bin` and registers `/Library/LaunchDaemons/io.fracture.service.plist`.
6. Return to Fracture and click **Retry connection**.
7. Install subscription and enable proxy as in [setup.md](../development/setup.md).

Tray does **not** run privileged network operations directly. The signed path uses `SMAppService`; the unsigned fallback runs a fixed, app-owned `osascript` admin action for local/OSS builds only.

## Build (release engineering)

Use the macOS block in the [local release build procedure](../release/RELEASING.md#local-release-builds).

`apps/fracture-multiplatform/tauri.conf.json` + `tauri.macos.conf.json` (platform merge file holding `bundle.resources`) map bundle inputs as follows:

| Config key | Source | Bundle destination |
|------------|--------|------------------|
| `bundle.resources` | `bundle-staging/fracture-service`, `bundle-staging/xray`, `bundle-staging/fracture-relay` | `Contents/Resources/` |
| `bundle.macos.files` | `macos/io.fracture.service.plist` | `Contents/Library/LaunchDaemons/io.fracture.service.plist` |

Tauri copies `bundle.resources` only into `Contents/Resources/`. LaunchDaemon plists for SMAppService must use `bundle.macos.files`, which copies paths relative to `Contents/`.

## Developer ID and notarization

| Component | Requirement |
|-----------|-------------|
| Fracture.app | Developer ID Application, Hardened Runtime |
| Embedded `fracture-service`, `xray`, `fracture-relay` | Same signing team, nested in app signature |
| LaunchDaemon plist | Signed as part of app bundle (`Code Sign On Copy`) |
| DMG | Notarize + staple |

Verify locally:

```bash
codesign --verify --deep --strict path/to/Fracture.app
xcrun stapler validate path/to/Fracture.dmg
```

The GitHub workflow currently builds an ad-hoc signed DMG. For standard Gatekeeper acceptance outside the Mac App Store, build with a **Developer ID Application** certificate from an Apple Developer Program team, enable Hardened Runtime and secure timestamps for the app and its executables, submit the distribution using `xcrun notarytool`, then staple the accepted ticket to the DMG before publishing. Verify with Gatekeeper on a fresh Mac. [Developer ID](https://developer.apple.com/developer-id/) · [Notarization](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)

The signature on the Fracture update manifest authenticates the downloaded installer independently of Gatekeeper. macOS applies its normal launch checks to the installed app.

## Config and logs

The embedded plist uses the same paths as production layout:

- Config: `/usr/local/etc/fracture/config.toml`
- State: `/usr/local/var/lib/fracture`
- Logs: `/usr/local/var/log/fracture/`

On first `fracture-service` start, missing config/state/log directories are created and a default `config.toml` is seeded when absent. `FRACTURE_SOCKET_GROUP=staff` in the plist matches standard macOS console users; custom primary groups may require a future `.pkg` wrapper or admin adjustment.

## Uninstall

1. Disable proxy in the app (or tray).
2. **Unregister service** in Settings. Signed installs call `SMAppService.unregister()`; unsigned fallback installs remove the LaunchDaemon through an administrator prompt.
3. Delete `Fracture.app`.

### Legacy Access Proxy (migration)

If upgrading from Access Proxy dev installs, remove legacy `local.access.proxy` **before** registering Fracture — see [troubleshooting.md — Legacy Access Proxy conflict](../development/troubleshooting.md#legacy-access-proxy-conflict). Production flow does not use `scripts/dev/uninstall/macos.sh`, but the same launchd artifacts must be cleared with administrator access.

## Dev-only paths

`scripts/dev/install/macos.sh` remains for developers. It is **not** the production user install path (see [Architecture overview](../architecture/overview.md)).

## Local release builds must be staged

Run the local bundle build with `umask 022` so the installed application is readable and executable by its user after installation. The DMG verifier checks these permissions during packaging.

`cargo tauri build` (release profile) fails unless `apps/fracture-multiplatform/bundle-staging/STAMP` matches the workspace version and `git rev-parse HEAD`. Run `scripts/release/stage/<os>.sh` (`macos`, `linux`, `windows`) first: it rebuilds `fracture-service` and the pinned Xray, writes the STAMP and (macOS/Linux) verifies `fracture-service --version`. Debug builds, `cargo build --workspace` and Android are not gated. `FRACTURE_SKIP_STAGE_STAMP=1` bypasses the gate for dev only; CI must never set it.
