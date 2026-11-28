# Fracture

Cross-platform system proxy with a tray UI. Fracture runs an [Xray](https://github.com/XTLS/Xray-core) mixed inbound and configures the operating system's HTTP, HTTPS and SOCKS proxy to use it, with a tunnel (VPN) mode in progress. Desktop (macOS, Windows, Linux) and Android.

![Fracture main screen](docs/design/desktop/01-main/screenshot.png)

## Why

- One subscription URL, one switch: the privileged service installs the proxy settings and restores them when you disconnect, quit or crash.
- Small trust boundary: the UI is unprivileged and talks to a root/LocalSystem service over authenticated local IPC.
- Pinned, reproducible Xray builds shipped inside the installer.

## Install

Download the latest build from [GitHub Releases](https://github.com/izevg/fracture/releases) and verify it against `SHA256SUMS`.

| Platform | Artifact | Install guide |
| --- | --- | --- |
| macOS (arm64) | `.dmg` | [docs/packaging/macos.md](docs/packaging/macos.md) |
| Windows (x64) | `.msi` | [docs/packaging/windows.md](docs/packaging/windows.md) |
| Linux | `.deb` | [docs/packaging/](docs/packaging/) |
| Android | universal `.apk` | [docs/packaging/android.md](docs/packaging/android.md) |

Do not commit subscription URLs or credentials; configure them only in the app.

## Build from source

```bash
# repository root
git submodule update --init --recursive
cargo build --workspace
pnpm -C apps/fracture-multiplatform install
./scripts/check.sh
```

Dev install, running the tray app and troubleshooting: [docs/development/setup.md](docs/development/setup.md).

## Architecture

```
 tray app (Tauri + React, unprivileged)
        |  authenticated local IPC (Unix socket / named pipe)
        v
 fracture-service (root / LocalSystem)
        |-- proxy-os: OS proxy and route adapters (snapshot -> apply -> restore)
        '-- xray (pinned) : mixed inbound, optional tun inbound

 Android: WebView UI -> Tauri plugin -> VpnService -> libXray
```

Crates: `proxy-core` (domain types and contracts), `proxy-ipc` (transport), `proxy-os` (platform adapters), `proxy-service` (daemon). The app lives in `apps/fracture-multiplatform`. Details: [docs/architecture/overview.md](docs/architecture/overview.md).

## Documentation

[docs/README.md](docs/README.md) indexes everything. See also [CONTRIBUTING.md](CONTRIBUTING.md), [SECURITY.md](SECURITY.md) and [CHANGELOG.md](CHANGELOG.md).

## License

[MPL-2.0](LICENSE). Vendored Xray-core and libXray are MPL-2.0 under `third_party/`.
