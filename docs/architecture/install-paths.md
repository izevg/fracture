# Install paths — dev, local test, and production

Scope: Where files, sockets and services live per platform and install tier.

Fracture has three distinct install tiers. End-user documentation must **never** point to `scripts/dev/install/*` or Homebrew for production.

| Tier | Audience | How to install | Xray source | Signing |
|------|----------|----------------|-------------|---------|
| **Developer** | Repo contributors | `scripts/dev/install/macos.sh` / `dev/install/windows.ps1` | Bundled in app when built via release scripts; dev may use `FRACTURE_XRAY` or Homebrew fallback (debug builds only) | None |
| **Local test** | Release engineering / CI | [Local release builds](../release/RELEASING.md#local-release-builds) or manual CI smoke artifacts | Bundled next to service / in app Resources | Ad-hoc on macOS |
| **Production distributive** | End users | `fracture-macos-*.dmg`, `fracture-windows-*.msi` from tagged release | Always bundled with installer | Developer ID / Authenticode when secrets configured |

## Path layout (production and dev install)

Canonical paths live in `crates/proxy-ipc/src/paths/product.rs`. Legacy Access Proxy paths are migrated once on service start (config, state, logs).

| Resource | macOS | Windows |
|----------|-------|---------|
| Config | `/usr/local/etc/fracture/config.toml` | `%ProgramData%\Fracture\config.toml` |
| State | `/usr/local/var/lib/fracture` | `%ProgramData%\Fracture\state` |
| Logs | `/usr/local/var/log/fracture` | `%ProgramData%\Fracture\logs` |
| Service binary (prod) | `Fracture.app` → `Contents/Resources/fracture-service` | `%ProgramFiles%\Fracture\bin\fracture-service.exe` |
| Xray (prod) | `Contents/Resources/xray` | `%ProgramFiles%\Fracture\bin\xray.exe` |
| IPC | `/var/run/fracture.sock` | `\\.\pipe\Fracture` |

## Upgrade from Access Proxy

1. **Disable proxy** in the old or new tray if either is still running.
2. Run the new install path (dev script re-run, or production MSI/DMG).
3. Install scripts remove legacy services **before** registering Fracture:
   - macOS: `local.access.proxy`, `access-proxy-service`, `/var/run/access-proxy.sock`
   - Windows: `AccessProxyService`
4. On first `fracture-service` start, missing Fracture config/state/logs are copied from legacy `access-proxy` directories when present.
5. Env vars: `FRACTURE_*` preferred; `ACCESS_PROXY_*` still honored for migration.

See also [setup.md — Migration](../development/setup.md).

## Uninstall safety

Dev and production uninstall flows must **disable proxy first** (IPC `DisableProxy` restores OS snapshot), then stop the service.

| Script / action | Proxy cleanup | Service removal |
|-----------------|---------------|-----------------|
| `scripts/dev/uninstall/macos.sh` | IPC DisableProxy → `networksetup` fallback | `io.fracture.service` + legacy label |
| `scripts/dev/uninstall/windows.ps1` | IPC DisableProxy → `netsh winhttp reset` | `FractureService` + `AccessProxyService` |
| Production MSI uninstall | Bundled IPC DisableProxy → service stop/remove | SCM removal |

Config and logs are kept by default so reinstall does not lose subscription metadata.

## Related docs

- [troubleshooting.md](../development/troubleshooting.md) — common failures
- [Architecture overview](overview.md) — artifacts and signing
- [packaging/macos.md](../packaging/macos.md)
- [packaging/windows.md](../packaging/windows.md)
- [release/RELEASING.md](../release/RELEASING.md)
