# Troubleshooting

Scope: Diagnosing common install and runtime failures.

Symptoms, checks, and fixes for Fracture desktop installs. For install tiers (dev vs production), see [install-paths.md](../architecture/install-paths.md).

## Quick diagnosis

| Symptom | Likely cause | First action |
|---------|--------------|--------------|
| Tray shows **Error** / IPC failed | Service not running or wrong socket | [Service missing](#service-missing-or-ipc-unreachable) |
| **Connected** but no traffic | Stale OS proxy or wrong port | [Stale proxy](#stale-system-proxy) |
| Engine **not listening** | Xray missing or bad config | [Xray missing](#xray-binary-not-found) |
| Android VPN status `xray_runtime_missing` | `libXray.aar` not bundled | [Android libXray missing](#android-libxray-missing) |
| Android connect rejected on 13+ | App notifications disabled | [Android notifications disabled](#android-notifications-disabled) |
| Subscription install fails at **validating** | Generated config rejected by Xray | [Validation failed](#xray-config-validation-failed) |
| macOS **Register service** fails | SMAppService approval denied | [Approval denied](#macos-service-approval-denied) |
| Two proxies fighting | Legacy Access Proxy still installed | [Legacy service conflict](#legacy-access-proxy-conflict) |

---

## Service missing or IPC unreachable

**macOS**

```bash
ls -l /var/run/fracture.sock
sudo launchctl print system/io.fracture.service
tail -n 50 /usr/local/var/log/fracture/stderr.log
```

- Socket missing → start service: `sudo launchctl kickstart -k system/io.fracture.service`
- Dev without install script: run with `FRACTURE_IPC=/tmp/fracture.sock` and matching tray env

**Windows**

```powershell
Get-Service FractureService
# Pipe: \\.\pipe\Fracture (default)
```

- Service stopped → `sc.exe start FractureService`
- Check `%ProgramData%\Fracture\logs\` if configured

---

## Xray binary not found

Status / Settings shows **Xray binary not found** with searched paths.

**Production installs** must use the bundled Xray next to `fracture-service` or in `Fracture.app/Contents/Resources/`. Homebrew and PATH are **not** searched in release builds.

**Developer installs**

1. Build pinned Xray: `./build/xray/build.sh`
2. Or set `FRACTURE_XRAY` (legacy `ACCESS_PROXY_XRAY`) to an absolute path
3. Debug builds also search Homebrew/`PATH`; release builds require `FRACTURE_ALLOW_DEV_XRAY_FALLBACK=1` to enable that

```bash
./build/xray/build.sh
FRACTURE_XRAY="$(pwd)/target/xray/$(rustc -vV | awk '/host:/ {print $2}')/xray" \
  fracture-service
```

---

## Xray config validation failed

Subscription install or tuning change failed at **validating** phase. The **active** config file is not replaced.

1. Read service log (stderr) for `xray run -test` output
2. Test manually:

```bash
xray run -test -c /usr/local/etc/fracture/xray-config.json   # macOS dev path
```

3. Fix subscription link or transport tuning preset; retry install
4. Experimental presets may require newer Xray — check version in Settings → Xray engine

---

## Android libXray missing

`FractureVpnService` reports `xray_runtime_missing` when `libXray.LibXray` is absent at runtime.

1. Run `git submodule update --init --recursive`
2. Run `./build/xray/android/build-aar.sh`
3. Confirm `apps/fracture-multiplatform/gen/android/app/libs/libXray.aar` exists
4. Rebuild APK/AAB
5. Re-run VPN connect and confirm state reaches `connected`

Reference: [apps/fracture-multiplatform/gen/android/app/libs/README.md](../../apps/fracture-multiplatform/gen/android/app/libs/README.md).

---

## Android notifications disabled

On Android 13+, foreground VPN start is blocked when app notifications are disabled.

1. Open Android app settings → Notifications
2. Enable notifications for Fracture
3. Retry VPN connect from the app

The setup wizard should show the notifications step as **Готово** after refresh.

---

## Stale system proxy

Proxy enabled in OS settings but Fracture shows Disabled, or traffic fails after crash.

**Preferred:** Tray or Settings → **Disable Proxy** (restores snapshot via service).

**Fallback macOS**

```bash
python3 scripts/dev/tools/ipc-disable-proxy.py   # FRACTURE_IPC=/var/run/fracture.sock
# or
networksetup -setwebproxystate Wi-Fi off
networksetup -setsecurewebproxystate Wi-Fi off
networksetup -setsocksfirewallproxystate Wi-Fi off
scutil --proxy
```

**Fallback Windows**

```powershell
.\apps\fracture-multiplatform\bundle\windows\ipc-disable-proxy.ps1
netsh winhttp reset proxy
```

Then re-enable proxy only when the engine is listening (`nc -z 127.0.0.1 12334` / `Test-NetConnection`).

---

## Sleep and network recovery

Symptoms after sleep, lid close, Doze, or network handover: proxy shows connected but traffic fails, engine not listening, or Android VPN stuck until subscription reinstall.

### Desktop (tray health recovery)

Fracture tray polls status every 4s and runs automatic recovery when:

- proxy is enabled but the engine is not listening → `RestartEngine` (cooldown 30s, max 3 attempts)
- OS user proxy is on without the service → disable stale OS proxy via IPC + WinINET cleanup (Windows)

Wake hooks: `RunEvent::Resumed` and Settings window focus trigger an immediate health check.

**Expected after wake**

- Working proxy+engine restored automatically, **or**
- Settings → Connection shows **Ошибка** with `recovery_message` (actionable hint), not a silent false Connected state.

**Manual checks**

```bash
# macOS — engine listening after wake
nc -z 127.0.0.1 12334
scutil --proxy
```

```powershell
# Windows
Test-NetConnection 127.0.0.1 -Port 12334
netsh winhttp show proxy
```

If recovery is exhausted: tray → **Restart Engine** or **Disable Proxy**, then re-enable when engine listens.

Recovery uses **persisted** service config only — it does **not** re-download subscriptions.

### Android (VPN service network callback)

`FractureVpnService` registers `ConnectivityManager.NetworkCallback`. On validated network after loss/Doze:

- reconnects using **SharedPreferences** persisted Xray JSON (`user_wants_vpn` flag)
- shows `reconnecting` state in UI; does not call subscription update/fetch

**Expected**

- Wi‑Fi ↔ mobile handover: `reconnecting` → `connected`
- User **Stop** or VPN revoke: clears desired connection; no ghost reconnect
- `no_subscription` only when config was never installed — not after transient network loss

**Manual checks**

```bash
adb logcat -s FractureVpnService
# Toggle airplane mode or: adb shell svc wifi disable && adb shell svc wifi enable
```

---

## macOS service approval denied

Settings → macOS Background Service shows **requires approval**.

1. Open **Login Items** (button in Settings)
2. Enable `io.fracture.service` under Background Items
3. Retry **Register service**

Production `.app` must be signed with Developer ID; unsigned local builds may not register SMAppService reliably.

For unsigned OSS/local builds, use the setup wizard's **Install unsigned service** action. It asks for an administrator password with macOS `osascript`, copies the bundled `fracture-service` and `xray` to `/usr/local/bin`, and registers `/Library/LaunchDaemons/io.fracture.service.plist`.

---

## Legacy Access Proxy conflict

Symptoms: duplicate launchd labels, wrong socket (`access-proxy.sock`), or proxy toggles fighting.

### Production (DMG / signed `.app`)

1. Quit any legacy Access tray app.
2. Disable proxy in Fracture Settings if IPC is reachable.
3. Remove legacy daemon with administrator access:

```bash
# If legacy dev install is still present:
sudo launchctl bootout system /Library/LaunchDaemons/local.access.proxy.plist 2>/dev/null || true
sudo rm -f /Library/LaunchDaemons/local.access.proxy.plist
sudo rm -f /usr/local/bin/access-proxy-service
sudo rm -f /var/run/access-proxy.sock
```

4. Install Fracture from DMG, open **Settings → macOS Background Service → Register service**, approve in Login Items.
5. If registration is blocked because legacy launchd is still loaded, complete step 3 first.

### Developer installs

1. Disable proxy in any running tray
2. Re-run install (dev script removes legacy before Fracture) or:

```bash
sudo ./scripts/dev/uninstall/macos.sh   # disables proxy, removes both labels
sudo ./scripts/dev/install/macos.sh
```

Windows production: MSI runs IPC **DisableProxy** on legacy `AccessProxy` pipe before removing `AccessProxyService`. Windows uninstall runs **DisableProxy** on `Fracture` before stopping `FractureService`.

---

## Safe uninstall (proxy was enabled)

Always disable proxy **before** removing the service.

**macOS production:** Settings → Disable Proxy, then **Unregister service** (or remove `io.fracture.service` in Login Items). For unsigned fallback installs, **Unregister service** removes the LaunchDaemon through an administrator prompt. Config under `/usr/local/etc/fracture` is kept.

**Windows production:** Tray → Disable Proxy, then uninstall MSI (runs bundled `ipc-disable-proxy.ps1` before service removal).

**Developer scripts:**

```bash
sudo ./scripts/dev/uninstall/macos.sh
```

```powershell
.\scripts\dev/uninstall/windows.ps1
```

Order: IPC **DisableProxy** (restore snapshot) → OS fallback if IPC down → stop service → optional binary removal. Config under `/usr/local/etc/fracture` or `%ProgramData%\Fracture` is kept by default.

---

## Upgrade without broken proxy state

1. Disable proxy in tray
2. Install new build (MSI/DMG)
3. macOS: open Fracture → **Register service** if needed; approve Login Items
4. Legacy `access-proxy` paths migrate automatically on first `fracture-service` start if Fracture paths are empty
5. Re-install subscription only if config migration did not copy your `config.toml`

See [install-paths.md — Upgrade](../architecture/install-paths.md#upgrade-from-access-proxy).

---

## Still stuck?

- [setup.md](setup.md) — developer workflows
- [manual-testing.md](manual-testing.md) — step-by-step verification
- [setup.md](setup.md) — dev install only
