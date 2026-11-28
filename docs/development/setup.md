# Fracture — Developer Runbook

Scope: Building, running and dev-installing Fracture from source.

Production packaging, artifacts, and signing baseline: **[Architecture overview](../architecture/overview.md)**. Scripts under `scripts/` are **dev-only** — not end-user install paths.

## Project structure

```
.
├── Cargo.toml                 # Rust workspace root
├── crates/
│   ├── proxy-core/            # Domain logic: config, status, IPC DTOs, rules
│   ├── proxy-ipc/             # IPC transport (Unix socket / named pipe)
│   ├── proxy-os/              # Platform SystemProxyAdapter (macOS / Windows)
│   └── proxy-service/         # Daemon binary (config store, engine, IPC server)
├── apps/
│   └── fracture-multiplatform/            # Tauri v2 tray app (binary: fracture)
├── docs/                      # Runbooks, release architecture, install guides
├── scripts/                   # **Dev-only** install/uninstall tooling — NOT production install path
└── xray-*.sh                  # Legacy macOS prototype scripts (unchanged)
```

Layering rules:

- `proxy-core` has no Tauri, OS API, or shell dependencies.
- `proxy-os` implements privileged proxy toggles behind traits.
- `proxy-service` owns daemon lifecycle, config persistence, and IPC.
- `fracture-multiplatform` is a non-root GUI that talks to the service over IPC.

## Build

From the repository root:

```bash
cargo build --workspace
```

**Pinned Xray (production pipeline):** `./build/xray/build.sh` builds official source from `third_party/xray-core` (tag in `build/xray/pinned-version.txt`) into `target/xray/<triple>/xray`. The service resolver checks bundled paths (next to `fracture-service`, `%ProgramFiles%\Fracture\bin\xray.exe`, repo `target/xray/<host-triple>/`) before dev fallbacks. Dev fallbacks (Homebrew, `PATH`, `which xray`) apply only in **debug** builds or when `FRACTURE_ALLOW_DEV_XRAY_FALLBACK=1`. Override with `FRACTURE_XRAY` for dev. See [build/xray/README.md](../../build/xray/README.md).

Build a single crate:

```bash
cargo build -p proxy-service
cargo build -p fracture-multiplatform
```

Run the service skeleton:

```bash
cargo run -p proxy-service
```

Environment:

- `RUST_LOG=info` — enable structured logs from `tracing`.

## IPC server

The service exposes a typed IPC API over length-prefixed JSON frames. The tray app will connect via `proxy_ipc::IpcClient`; for local development you run the service directly.

### IPC endpoints

| Platform | Default endpoint |
|----------|------------------|
| macOS / Linux (Unix) | `/var/run/fracture.sock` |
| Linux fallback (non-Unix cfg) | `/tmp/fracture.sock` |
| Windows | `\\.\pipe\Fracture` |

Override the endpoint for dev with the `FRACTURE_IPC` environment variable (Unix socket path or Windows pipe name). Legacy `ACCESS_PROXY_IPC` is still honored when `FRACTURE_IPC` is unset.

Override the config file path with `FRACTURE_CONFIG` (defaults to `/usr/local/etc/fracture/config.toml` on macOS). Legacy `ACCESS_PROXY_CONFIG` is still honored when unset.

Override the service state directory (macOS proxy snapshot storage) with `FRACTURE_STATE_DIR` (defaults to `/usr/local/var/lib/fracture` on macOS, or `<config-dir>/state` elsewhere). Legacy `ACCESS_PROXY_STATE_DIR` is still honored when unset.

### Migration from Access Proxy dev installs

Install scripts remove legacy services before registering Fracture (`local.access.proxy` → `io.fracture.service`, `AccessProxyService` → `FractureService`). See the migration notes in this guide for the full path and env var mapping.

### Run the service locally

Use a user-writable socket path so root is not required:

```bash
FRACTURE_IPC=/tmp/fracture.sock \
FRACTURE_CONFIG=/tmp/fracture-config.toml \
RUST_LOG=info cargo run -p proxy-service
```

The service logs the active endpoint on startup (`IPC listening`). Press Ctrl+C to stop.

### IPC commands

All commands are defined in `proxy-core` as `IpcCommand` / `IpcResponse` enums. The service handles:

- `GetStatus`, `EnableProxy`, `DisableProxy`, `RestartEngine`
- `GetConfig`, `SaveConfig`, `GetRules`, `SaveRules`
- `InstallSubscription`, `UpdateSubscription` (progress streaming; download stub)

### Testing IPC

Unit tests in `proxy-service` use `tokio::io::duplex` and `proxy_ipc::handle_connection` to exercise handlers without a real socket. Integration testing from the shell is not required — the Tauri tray will use `IpcClient`.

Quality gates for this crate:

```bash
cargo test -p proxy-service
cargo clippy -p proxy-service --all-targets -- -D warnings
```

## Xray engine and subscription pipeline

The service connects `proxy-core` Xray config generation to the running service: fetch subscription → parse VLESS links → build config → validate with `xray run -test` → atomic write → engine start/restart.

### Xray binary resolution

The service resolves the Xray binary in this order:

1. `FRACTURE_XRAY` environment variable (absolute path to the binary or mock script).
2. Homebrew paths: `/opt/homebrew/opt/xray/bin/xray`, `/usr/local/bin/xray`.
3. `which xray`.
4. Fallback name `xray` on `PATH`.

For local development and tests, point at the mock fixture:

```bash
export FRACTURE_XRAY="$(pwd)/crates/proxy-service/tests/support/fixtures/mock-xray.sh"
```

The mock accepts `run -test` (exit 0) and `run -c` (sleeps as a stand-in daemon).

### Xray config path

Generated runtime config is written to `xray-config.json` next to the app config directory by default (see `ConfigWriter::default_xray_config_path`). Override via `AppConfig.xray_config_path` in the service TOML.

Example layout for dev:

| File | Default path (macOS) |
|------|----------------------|
| App config | `/usr/local/etc/fracture/config.toml` |
| Xray config | `/usr/local/etc/fracture/xray-config.json` |

With `FRACTURE_CONFIG=/tmp/fracture-config.toml`, Xray config defaults to `/tmp/xray-config.json`.

Atomic apply: write temp file in the same directory → `xray run -test -c <temp>` → rename existing to `.bak.<timestamp>` → rename temp to target. Failed validation leaves the previous config untouched.

### Subscription install flow

`InstallSubscription` / `UpdateSubscription` stream progress phases:

1. **Downloading** — HTTP GET (User-Agent `fracture-service/1.0`, 30s timeout, no proxy) or read local file.
2. **Generating** — `parse_subscription_links` + `build_xray_config` (port, whitelist, bypass from stored app config).
3. **Validating** — `ConfigWriter::apply_json` (runs `xray run -test` internally).
4. **Applying** — persist `subscription_source` and metadata (`profile_count`, `last_update`, clear `last_error`) via `config_store::save`.
5. **Done** — returns `Subscription` response with metadata.

On validation/apply failure, the existing Xray config is not replaced; `subscription_metadata.last_error` is set.

After a successful apply, the engine is started if it was stopped, or restarted if it was already running. System proxy state (`proxy_enabled`) is not changed.

`SaveRules` and `SaveConfig` (when port or rules change and a subscription is installed) re-fetch the subscription, regenerate Xray config, and restart the engine only if it was already running.

### Run with Xray locally

```bash
FRACTURE_XRAY=/opt/homebrew/opt/xray/bin/xray \
FRACTURE_IPC=/tmp/fracture.sock \
FRACTURE_CONFIG=/tmp/fracture-config.toml \
RUST_LOG=info cargo run -p proxy-service
```

Install a local subscription file over IPC:

```bash
# Example: write a minimal VLESS line to a file, then InstallSubscription with LocalFile source
echo 'vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test' > /tmp/sub.txt
```

Quality gates:

```bash
cargo test -p proxy-service
cargo clippy -p proxy-service --all-targets -- -D warnings
```

## macOS dev service install

Dev-first LaunchDaemon install for local testing. Requires **sudo**, Rust (`cargo`), and Xray (Homebrew: `brew install xray`) for the engine to listen on the mixed inbound port.

### Install

From the repository root:

```bash
sudo ./scripts/dev/install/macos.sh
```

The script:

1. Builds `fracture-service` with `cargo build --release -p proxy-service`.
2. Installs the binary to `/usr/local/bin/fracture-service`.
3. Creates config, state, and log directories.
4. Writes a minimal `config.toml` if missing (port `12334`, `managed_network_services = ["Wi-Fi"]`, no subscription).
5. Installs and bootstraps LaunchDaemon `io.fracture.service`.

### Uninstall

```bash
sudo ./scripts/dev/uninstall/macos.sh
```

The script disables system proxy on managed network services (from config, default `Wi-Fi`), unloads launchd, removes the plist and IPC socket, and optionally removes the binary. **Config under `/usr/local/etc/fracture/` is kept by default.**

Before uninstall, prefer disabling proxy via the tray app or IPC `DisableProxy` when the service is reachable.

### Paths

| Resource | Path |
|----------|------|
| Service binary | `/usr/local/bin/fracture-service` |
| App config | `/usr/local/etc/fracture/config.toml` |
| Xray runtime config | `/usr/local/etc/fracture/xray-config.json` (after subscription install) |
| Logs | `/usr/local/var/log/fracture/` (`stdout.log`, `stderr.log`) |
| State / working dir | `/usr/local/var/lib/fracture/` |
| IPC socket | `/var/run/fracture.sock` |
| LaunchDaemon plist | `/Library/LaunchDaemons/io.fracture.service.plist` |
| launchd label | `io.fracture.service` |

LaunchDaemon sets `FRACTURE_CONFIG=/usr/local/etc/fracture/config.toml`, `FRACTURE_STATE_DIR=/usr/local/var/lib/fracture`, and `RUST_LOG=info`.

### Status and troubleshooting

**launchd**

```bash
sudo launchctl print system/io.fracture.service
sudo launchctl kickstart -k system/io.fracture.service
```

**Listener** (mixed inbound; requires subscription + engine start, or manual engine enable via IPC):

```bash
nc -z 127.0.0.1 12334 && echo ok
tail -f /usr/local/var/log/fracture/stderr.log
```

If the port is not listening: check logs for Xray resolution errors, install Xray (`brew install xray`), or set `FRACTURE_XRAY` in the plist `EnvironmentVariables` for dev.

**System proxy** (after `EnableProxy` via IPC or tray):

```bash
scutil --proxy
networksetup -getwebproxy Wi-Fi
networksetup -getsecurewebproxy Wi-Fi
networksetup -getsocksfirewallproxy Wi-Fi
```

**IPC** (service must be running as root):

```bash
# Example: service logs IPC endpoint on startup
ls -l /var/run/fracture.sock
```

For local dev without root, use user-writable paths (see the IPC server section) instead of the install script.

### Reinstall after code changes

Re-run the install script; it rebuilds the release binary and kickstarts launchd:

```bash
sudo ./scripts/dev/install/macos.sh
```

## Windows dev service install

Dev-first Windows service install for local testing. Requires **elevated PowerShell (Administrator)**, Rust (`cargo`), and Xray (`xray.exe`) in the service bin directory or on `PATH` / `FRACTURE_XRAY` for the engine to listen on the mixed inbound port.

### Install

From the repository root in an elevated PowerShell session:

```powershell
.\scripts\dev/install/windows.ps1
```

The script:

1. Builds `fracture-service.exe` with `cargo build --release -p proxy-service`.
2. Installs the binary to `%ProgramFiles%\Fracture\bin\fracture-service.exe`.
3. Creates config and log directories under `%ProgramData%\Fracture\`.
4. Writes a minimal `config.toml` if missing (port `12334`, `manage_winhttp = false`, no subscription).
5. Registers and starts Windows service `FractureService` with `binPath= "<exe>" --service"`.

Place `xray.exe` next to the service binary or configure `FRACTURE_XRAY` in the service environment for engine resolution.

### Uninstall

```powershell
.\scripts\dev/uninstall/windows.ps1
```

The script stops and deletes `FractureService`, runs `netsh winhttp reset proxy` to clear the WinHTTP system proxy layer, and optionally removes the installed binary. **Config under `%ProgramData%\Fracture\` is kept by default.**

Before uninstall, prefer disabling proxy via the tray app or IPC `DisableProxy` when the service is reachable. WinINET (per-user HKCU) proxy is not reset by the uninstall script — restore it via Windows Settings or the tray when available.

### Paths

| Resource | Path |
|----------|------|
| Service binary | `%ProgramFiles%\Fracture\bin\fracture-service.exe` |
| App config | `%ProgramData%\Fracture\config.toml` |
| Xray runtime config | `%ProgramData%\Fracture\xray-config.json` (after subscription install) |
| Logs directory | `%ProgramData%\Fracture\logs\` |
| IPC named pipe | `\\.\pipe\Fracture` |
| Service name | `FractureService` |

Default config path is `%ProgramData%\Fracture\config.toml` when `FRACTURE_CONFIG` is unset. Override IPC with `FRACTURE_IPC` and config with `FRACTURE_CONFIG`.

### Service vs console mode

| Mode | Command | Shutdown |
|------|---------|----------|
| Console (dev) | `fracture-service.exe` | Ctrl+C |
| Windows service | `fracture-service.exe --service` | SCM Stop / system shutdown |

The install script registers the service with `--service`. For local debugging without SCM, run the binary directly from an elevated or user shell with user-writable `FRACTURE_IPC` / `FRACTURE_CONFIG` (see the IPC server section).

Tracing uses `RUST_LOG` (default filter from `tracing-subscriber` env filter). Set service environment variables via Registry (`HKLM\SYSTEM\CurrentControlSet\Services\FractureService\Environment`) or `sc.exe config` wrappers if needed for dev.

### WinINET vs WinHTTP and `manage_winhttp`

Windows has two relevant proxy layers:

- **WinINET / user proxy (HKCU)** — browsers and most desktop apps. Restored on `DisableProxy` via saved snapshot.
- **WinHTTP system proxy** — service-aware apps. Controlled when `manage_winhttp = true` in config.

Set `manage_winhttp = true` in `config.toml` (or via IPC `SaveConfig`) when the service should also manage the WinHTTP layer on enable/disable. The uninstall script only resets WinHTTP via `netsh winhttp reset proxy`; it does not restore a previous WinHTTP snapshot (full restore is via IPC `DisableProxy` when the adapter is implemented).

UI should show two statuses when on Windows: **User proxy** (WinINET) and **Service proxy** (WinHTTP).

### Status and troubleshooting

**Service**

```powershell
sc.exe query FractureService
Get-Service FractureService
```

**Listener** (mixed inbound; requires subscription + engine start, or manual enable via IPC):

```powershell
Test-NetConnection -ComputerName 127.0.0.1 -Port 12334
```

**WinHTTP**

```powershell
netsh winhttp show proxy
```

**IPC** (service must be running):

Named pipe `\\.\pipe\Fracture` (override with `FRACTURE_IPC`).

### Reinstall after code changes

Re-run the install script from an elevated shell; it rebuilds the release binary, replaces the exe, and re-registers the service:

```powershell
.\scripts\dev/install/windows.ps1
```

## Tauri tray UI

The tray app is a non-privileged GUI that talks to the service over IPC only.

### Run locally (dev)

Terminal 1 — service:

```bash
FRACTURE_IPC=/tmp/fracture.sock \
FRACTURE_CONFIG=/tmp/fracture-config.toml \
RUST_LOG=info cargo run -p proxy-service
```

Terminal 2 — tray:

```bash
FRACTURE_IPC=/tmp/fracture.sock cargo run -p fracture-multiplatform
```

After `dev/install/macos.sh`, the service uses `/var/run/fracture.sock`; the tray picks up the default endpoint automatically.

### Tray menu (Rust-side)

- Enable / Disable Proxy (toggle)
- Status: Connected / Disabled / Error
- Update Subscription, Restart Engine, Settings, Quit Tray (closes UI only)

### Settings window

- Subscription install/update, port, whitelist/bypass editors, macOS managed services, Windows WinHTTP flag
- **Save** — config fields; **Apply** — dry-run summary then `save_config` + `save_rules`
- Close button hides the window; the app keeps running in the tray

### Build

```bash
cargo build -p fracture-multiplatform   # produces fracture binary
cargo test -p fracture-multiplatform
```

## macOS install

Dev packaging is complete. For the full walkthrough see the sections above.

### Install / uninstall

```bash
sudo ./scripts/dev/install/macos.sh
sudo ./scripts/dev/uninstall/macos.sh
```

Uninstall order: **DisableProxy via IPC** (while service runs) → fallback `networksetup off` → stop launchd → remove plist/socket.

### Tray after install

The install script registers the **service only**. Run the tray separately:

```bash
cargo run -p fracture-multiplatform
# or: cargo build --release -p fracture-multiplatform && ./target/release/fracture
```

### Secrets policy

- **Never** commit subscription URLs, UUIDs, or credentials to git.
- Store subscription source only in `/usr/local/etc/fracture/config.toml` (or dev path via `FRACTURE_CONFIG`).
- Example configs in docs use placeholders only.

### Production (not provided by dev scripts)

| Requirement | Notes |
|-------------|--------|
| macOS signing | Developer ID + notarization for service and tray |
| macOS deployment | Prefer `SMAppService` over raw LaunchDaemon for production |
| Windows signing | Authenticode for service binary and tray |
| Windows installer | [MSI/WiX production install](../packaging/windows.md) |
| IPC hardening | Restrict pipe/socket ACLs to admin + interactive user |

## Windows dev install

See the sections above for the logical flow. Windows-specific commands:

```powershell
.\scripts\dev/install/windows.ps1
.\scripts\dev/uninstall/windows.ps1
```

Uninstall: **IPC DisableProxy** (`apps/fracture-multiplatform/bundle/windows/ipc-disable-proxy.ps1`) → `netsh winhttp reset proxy` → `sc delete FractureService`.

WinINET (per-user) restore requires IPC DisableProxy while the service is running; the netsh fallback only clears WinHTTP.

### Troubleshooting (both platforms)

See [troubleshooting.md](troubleshooting.md) for **dead listener** and **broken proxy** playbooks.

Additional Windows checks:

```powershell
Get-Service FractureService
Test-NetConnection 127.0.0.1 -Port 12334
netsh winhttp show proxy
```

## Tests and quality gates

### Automated gates

From the repository root:

```bash
./scripts/check.sh
```

This runs, in order:

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo build -p fracture-multiplatform` (produces `fracture` tray binary)

CI (GitHub Actions, macOS): `.github/workflows/ci.yml` — same steps on push/PR to `main`/`master`.

### Test coverage by risk

| Area | Location |
|------|----------|
| Subscription parsing + Xray config | `proxy-core` (`vless`, `xray_config`, `subscription_body`, integration tests) |
| IPC contract serde | `proxy-core/tests/contract/ipc.rs`, `proxy-ipc/protocol`, `proxy-core/commands` |
| Whitelist/bypass validation | `proxy-core/rules` (domain, IP, CIDR, duplicates, disabled entries) |
| Snapshot model | `proxy-os/snapshot`, macOS/Windows adapter mock tests |
| Service IPC handlers | `proxy-service/ipc/handler` (Install/Update/GetRules/SaveRules/GetStatus/Enable) |
| Config atomic write | `proxy-service/config/writer` with mock-xray |

### Manual smoke

Pass [manual-testing.md](manual-testing.md) (`pnpm dev:web` + CDP) first, then use [manual-testing.md](manual-testing.md) on macOS and/or Windows VM after dev install.

---

## Quickstart (macOS dev install)


Step-by-step guide for a **local developer** install on macOS. This is **not** the production user install path — see [Architecture overview](../architecture/overview.md) for distributives (DMG, MSI, signed `.app`).

Windows steps are analogous — see [setup.md](setup.md) the Windows install sections.

**Prerequisites:** Rust (`cargo`), Xray (`brew install xray` on macOS), sudo/admin for system install.

**Security:** Do not commit subscription URLs or credentials. Keep them only in local `config.toml` on disk.

---

## Migration from Access Proxy dev installs

If you previously installed the Access Proxy dev service, re-run the install script — it removes the legacy launchd label (`local.access.proxy`), old binary (`access-proxy-service`), and IPC socket (`/var/run/access-proxy.sock`) before installing Fracture.

| Resource | Legacy (Access Proxy) | Fracture |
|----------|----------------------|----------|
| macOS launchd label | `local.access.proxy` | `io.fracture.service` |
| Service binary | `/usr/local/bin/access-proxy-service` | `/usr/local/bin/fracture-service` |
| Config | `/usr/local/etc/access-proxy/` | `/usr/local/etc/fracture/` |
| IPC (Unix) | `/var/run/access-proxy.sock` | `/var/run/fracture.sock` |
| Windows service | `AccessProxyService` | `FractureService` |
| Windows binary | `%ProgramFiles%\AccessProxy\bin\access-proxy-service.exe` | `%ProgramFiles%\Fracture\bin\fracture-service.exe` |
| IPC (Windows) | `\\.\pipe\AccessProxy` | `\\.\pipe\Fracture` |
| Env vars | `ACCESS_PROXY_*` | `FRACTURE_*` (legacy `ACCESS_PROXY_*` still honored) |

---

## 1. Build the workspace

```bash
cd "$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
cargo build --workspace
cargo test --workspace
```

## 2. Install the service (macOS)

```bash
sudo ./scripts/dev/install/macos.sh
```

Verify:

```bash
sudo launchctl print system/io.fracture.service
ls -l /var/run/fracture.sock
tail -n 20 /usr/local/var/log/fracture/stderr.log
```

The Xray listener on `127.0.0.1:12334` appears **after** a subscription is installed and the engine is started — an idle service without subscription is normal.

## 3. Start the tray app

```bash
cargo run -p fracture-multiplatform
```

The tray connects to `/var/run/fracture.sock` by default. No sudo required for the tray. The built binary is `fracture` (not `fracture-multiplatform`).

## 4. Install a subscription

1. Open **Settings** from the tray menu.
2. Paste your subscription URL (not stored in git).

On desktop, for a 3x-ui subscription with a `leastPing` Auto profile, paste the
panel's **JSON subscription** URL if the standard URL returns plain links.
Fracture supports a 3x-ui Auto pool with one catch-all rule when its members
match the imported VLESS XHTTP/REALITY profiles. Select **Auto · 3x-ui** to use the panel's
balancer. Selecting an individual profile sends proxied traffic through
that entry. Fracture still configures its own listeners and local bypass rules.
3. Click **Install Subscription**.
4. Wait for progress: downloading → generating → validating → applying → done.
5. Confirm **profile count** and **last update** in the subscription section.

## 5. Enable proxy

1. Tray menu → **Enable Proxy** (or toggle from Disabled).
2. Status should show **Connected** when:
   - engine is listening on the configured port, and
   - system proxy is enabled.

Verify on macOS:

```bash
nc -z 127.0.0.1 12334 && echo listener ok
scutil --proxy
networksetup -getwebproxy Wi-Fi
```

## 6. Check status

- Tray: **Status: Connected / Disabled / Error**
- Settings header badge updates every few seconds
- Service logs: `tail -f /usr/local/var/log/fracture/stderr.log`

## 7. Disable proxy

- Tray menu → **Disable Proxy**
- System proxy is restored from snapshot (macOS) or WinINET/WinHTTP snapshot (Windows)
- Xray engine keeps running unless you stop the service

Verify:

```bash
scutil --proxy   # proxies should be off or restored
```

## 8. Edit rules (optional)

1. Settings → **Whitelist** / **Bypass** sections
2. Add or disable entries
3. **Apply** → review dry-run summary → confirm
4. Invalid rules are rejected by the service; the previous config stays active

## 9. Uninstall

```bash
sudo ./scripts/dev/uninstall/macos.sh
```

The uninstall script:

1. Sends **IPC DisableProxy** while the service is still running (restores proxy snapshot)
2. Falls back to `networksetup off` (macOS) or `netsh winhttp reset` (Windows) if IPC is unavailable
3. Stops and removes the system service
4. Keeps config under `/usr/local/etc/fracture/` by default

---

## Troubleshooting

See **[troubleshooting.md](troubleshooting.md)** for service missing, Xray not found, validation failures, stale proxy, macOS approval denied, and safe uninstall.

Dev-only quick checks:

```bash
nc -z 127.0.0.1 12334 && echo listener ok
tail -n 30 /usr/local/var/log/fracture/stderr.log
```

---

## Production (out of scope for dev scripts)

Dev install scripts do **not** sign or notarize binaries. See [install-paths.md](../architecture/install-paths.md) for dev vs production tiers.

| Platform | Production requirements |
|----------|-------------------------|
| macOS | Developer ID signing, notarization, `SMAppService` or signed LaunchDaemon bundle |
| Windows | Authenticode signing, MSI installer |

See [packaging/macos.md](../packaging/macos.md) and [packaging/windows.md](../packaging/windows.md).
