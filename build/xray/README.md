# Xray build tooling

Pinned official [Xray-core](https://github.com/XTLS/Xray-core) source and reproducible desktop binaries for Fracture release packaging (Tauri `externalBin`, service bundling).

## Requirements

- **Go ≥ `pins/go.txt`** (currently 1.26.2) on `PATH`; `build.sh` and `android/build-aar.sh` fail fast via `require_pinned_go` (in `ensure-source.sh`) when older
- **Git** for fetching `third_party/xray-core`
- Network access on first clone (or `git submodule update --init`)

Pinned release tag is in [`pins/xray.txt`](pins/xray.txt) (currently **v26.3.27**). One pin serves both the desktop binary and the Android AAR.

### Pin mapping

- `pins/xray.txt` = xray-core tag `vYY.M.D`; libXray `go.mod` requires the same release as Go version `v1.YYMMDD.0` (`v26.3.27` ↔ `v1.260327.0`).
- `pins/go.txt` = max of the `go` directives in `third_party/xray-core/go.mod` and `third_party/libXray/go.mod`.
- `scripts/release/verify-submodule.sh` checks both submodule tags/gitlinks, the libXray↔xray-core mapping, and the Go pin.
- `android/build-aar.sh` adds `go mod edit -replace github.com/xtls/xray-core=<repo>/third_party/xray-core` in the copied libXray work dir and records `xray_core_tag`/`xray_core_commit` in the AAR manifest.
- Geo data (`geoip.dat`/`geosite.dat`) is not bundled; rules with `geoip:`/`geosite:` prefixes are rejected.

### Desktop bundle resources per platform

- macOS: `tauri.macos.conf.json` bundles `fracture-service` + `xray` from `bundle-staging/`.
- Windows: `tauri.windows.conf.json` lists `wintun.dll`; the WiX installer places the executables and `wintun.dll` beside `xray.exe` (pin: `build/xray/pins/wintun.txt`).
- Linux: `tauri.linux.conf.json` (`bundle.linux.deb.files` + `bundle/linux/{postinst,prerm}.sh`) ships `fracture-service`, `xray` and the systemd unit `bundle/linux/fracture.service` in the `.deb`; developer install: `scripts/dev/install/linux.sh`.

## Source layout

| Path | Role |
|------|------|
| `third_party/xray-core` | Git submodule / shallow clone at pinned tag |
| `build/xray/ensure-source.sh` | Ensures `main/main.go` exists; sourced, provides `require_pinned_go` |
| `build/xray/build.sh` | Cross-compile one target triple |
| `build/xray/generate-manifest.sh` | Writes checksum manifest after builds |
| `build/xray/fixtures/minimal-config.json` | Smoke test config for `xray run -test -c` |

Initialize submodule (recommended for reproducible CI):

```bash
git submodule update --init third_party/xray-core
./scripts/release/verify-submodule.sh
```

Without a parent git repo, `ensure-source.sh` shallow-clones at the pinned tag; `verify-submodule.sh` still validates tag/commit in `third_party/xray-core` but skips gitlink checks.

## Build

From repository root:

```bash
./build/xray/ensure-source.sh
./build/xray/build.sh
```

Optional **Rust/Tauri-style target triple** (env or first argument):

```bash
TARGET_TRIPLE=x86_64-apple-darwin ./build/xray/build.sh
./build/xray/build.sh x86_64-pc-windows-msvc
```

Supported triples:

| Triple | GOOS / GOARCH |
|--------|----------------|
| `aarch64-apple-darwin` | darwin / arm64 |
| `x86_64-apple-darwin` | darwin / amd64 |
| `x86_64-unknown-linux-gnu` | linux / amd64 |
| `aarch64-unknown-linux-gnu` | linux / arm64 |
| `x86_64-pc-windows-msvc` | windows / amd64 |
| `aarch64-pc-windows-msvc` | windows / arm64 |

Build flags: `CGO_ENABLED=0`, `-trimpath`, `-ldflags "-s -w"`, package `./main` inside `third_party/xray-core`.

## Output layout

```
target/xray/<triple>/xray          # Unix
target/xray/<triple>/xray.exe      # Windows
target/xray/manifest.json          # after generate-manifest.sh
```

Example (native macOS Apple Silicon):

```
target/xray/aarch64-apple-darwin/xray
```

## Manifest

After one or more builds:

```bash
./build/xray/generate-manifest.sh
```

`target/xray/manifest.json` contains `entries[]` with `triple`, `path`, `sha256`, `go_version`, `source_tag`, `source_commit`.

## Smoke test

```bash
./target/xray/aarch64-apple-darwin/xray run -test -c ./build/xray/fixtures/minimal-config.json
```

(Adjust triple/path for your platform.)

## Android

See [`android/README.md`](android/README.md). Android artifacts are a separate lane (NDK/CGO or gomobile); desktop binaries are not used inside `VPNService`.
