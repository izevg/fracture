# Windows production install (MSI / WiX)

Scope: Windows production install, MSI and service.

Production users install via **signed `.msi`**, not `scripts/dev/install/windows.ps1`.

## User flow

1. Run `fracture-<version>-windows-x64.msi` (elevated installer).
2. MSI installs tray app to `%ProgramFiles%\Fracture\`, service + Xray to `%ProgramFiles%\Fracture\bin\`.
3. `FractureService` is registered and started via WiX `ServiceInstall` / `ServiceControl`.
4. Tray autostart is added for the installing user (`HKCU\...\Run\Fracture`).
5. Open Fracture from Start menu or tray; install subscription and enable proxy.

## Build (release engineer)

Use Git Bash from the repository root on Windows x64.

```bash
./scripts/release/stage/windows.sh
cd apps/fracture-multiplatform
cargo tauri build --bundles msi
```

Artifact: `target/release/bundle/msi/Fracture_0.1.0_x64_en-US.msi` (name may vary with version/locale).

## Install layout

| Component | Path |
|-----------|------|
| Tray (`fracture.exe`) | `%ProgramFiles%\Fracture\` |
| `fracture-service.exe` | `%ProgramFiles%\Fracture\bin\` |
| `xray.exe` | `%ProgramFiles%\Fracture\bin\` |
| Config | `%ProgramData%\Fracture\config.toml` (seeded once, `NeverOverwrite`) |
| Logs | `%ProgramData%\Fracture\logs\` |
| State (service) | `%ProgramData%\Fracture\state\` |
| User proxy snapshot | `%LOCALAPPDATA%\Fracture\state\` |
| SCM service | `FractureService` (`--service`) |
| IPC | `\\.\pipe\Fracture` |

## WiX integration

Tauri MSI uses `bundle.windows.wix` in `tauri.conf.json`:

| Setting | Role |
|---------|------|
| `fragmentPaths` | `wix/fracture-production.wxs` — service, Xray, ProgramData, autostart |
| `componentGroupRefs` | `FractureProductionComponents` |
| `upgradeCode` | Stable GUID for upgrades/repair (do not change after first release) |

`bundle.resources` is **macOS-only** (`tauri.macos.conf.json`; Tauri merges `tauri.<platform>.conf.json` over `tauri.conf.json`). `tauri.windows.conf.json` keeps resources empty: Windows binaries (`bundle-staging/*.exe`) are installed by the WiX fragment.

## WinINET / WinHTTP

- **Service** (`fracture-service.exe`): WinHTTP when `manage_winhttp = true` in config.
- **Tray** (`fracture.exe`): current-user WinINET on enable/disable.

Installer ensures tray starts in the user session (Run key + optional launch checkbox in MSI UI).

## Legacy Access Proxy

MSI runs a deferred custom action to stop/delete `AccessProxyService` before registering `FractureService`. Dev installs should still use updated scripts that remove legacy services.

## Uninstall / repair

- **Uninstall**: MSI removes `FractureService`, binaries, and shortcuts. Disable proxy via tray before uninstall if possible; `%ProgramData%\Fracture\` may remain unless removed manually (config preservation).
- **Repair**: standard MSI repair re-applies files and service registration.
- **Upgrade**: same `upgradeCode`; MajorUpgrade via Tauri WiX template.

## Code signing (production)

| Artifact | Signing |
|----------|---------|
| `fracture.exe`, `fracture-service.exe`, `xray.exe` | Authenticode (timestamped) |
| `.msi` | Sign MSI after `light.exe` |

Unsigned builds are valid for local VM smoke. CI skips signing until secrets are configured (see `docs/architecture/overview.md` §9).

## Verification

```powershell
Get-Service FractureService
sc.exe qc FractureService
Test-Path "$env:ProgramFiles\Fracture\bin\xray.exe"
Test-Path "$env:ProgramData\Fracture\config.toml"
```

After login, tray should appear; `Get-ItemProperty HKCU:\Software\Microsoft\Windows\CurrentVersion\Run\Fracture`.

## Dev-only alternative

`scripts/dev/install/windows.ps1` — elevated PowerShell, `cargo build`, `sc.exe create`. **Not** for end users.

## wintun.dll (two copies, intentional)

WiX (`fracture-production.wxs`) installs `wintun.dll` into `FRACTUREBIN` next to `xray.exe` (where Go wintun loads it).
`tauri.windows.conf.json` also lists it as a bundle resource so non-WiX / `tauri dev` bundles carry it beside the app; JSON cannot hold a comment, hence this note.
