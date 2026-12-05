# Releasing

Fracture packages are built from one source revision and version per release.

Private candidates are built locally or with the manual GitHub Actions package run. Automatic publication starts from successful CI on the public repository.

## Versioning & channels

- **SemVer** `MAJOR.MINOR.PATCH`. While `0.x`, a MINOR bump may contain breaking changes.
- **Single source of truth:** `[workspace.package] version` in the root `Cargo.toml`. Every crate uses `version.workspace = true`; `apps/fracture-multiplatform/package.json` and `tauri.conf.json` are written by `scripts/release/bump-version.sh` and never edited by hand.
- **Android `versionCode`** = `MAJOR*1_000_000 + MINOR*1_000 + PATCH` (pre-release suffix ignored), written to `tauri.conf.json` `bundle.android.versionCode` by the bump script.

| Channel | Tag | Result |
| --- | --- | --- |
| stable | `vX.Y.Z` | GitHub Release (`latest`) |
| pre-release | `vX.Y.Z-rc.N`, `vX.Y.Z-beta.N` | GitHub Release, `prerelease: true` |
| dev | none | local test artifacts or manual CI smoke artifacts |

Any other `v*` tag fails the version gate.

## Commits and changelog

Commits follow [Conventional Commits](https://www.conventionalcommits.org/). Semantic-release generates the version and Markdown changelog for the successful main commit. The matrix applies that version to the manifests before packing. The published tag points to the tested source commit. GitHub publishes the notes in the release body and includes a CHANGELOG.md asset for that version.

For a private candidate, create a local release branch, run the version bump script with the intended version and run the version gate with the corresponding tag. The local version bump uses [git-cliff](https://git-cliff.org). The notes and manifests are committed for local candidates.

## Version gate

`scripts/ci/check-version.sh [--tag <ref>]` checks that all manifests equal the workspace version and the Android `versionCode` matches. With `--tag`, it also checks that the tag equals `v<version>` and that `CHANGELOG.md` has a `## [<version>]` section. `--self-test` exercises the gate on temporary copies.

## Platform matrix (CI vs product target)

| Platform | Product target | CI / Release today | Notes |
|----------|----------------|-------------------|--------|
| macOS arm64 | Yes | `ci.yml`, `release.yml` | Primary desktop lane |
| macOS x86_64 | Yes | **Deferred** | Build locally: `TARGET_TRIPLE=x86_64-apple-darwin ./build/xray/build.sh` + Tauri on Intel runner or cross-build policy TBD |
| Windows x64 | Yes | `ci.yml`, `release.yml` | Primary desktop lane |
| Windows arm64 | Optional | **Deferred** | Xray triple supported; MSI lane not wired in CI yet |
| Linux amd64 / arm64 | Yes | `release.yml` for amd64 | Build native Debian packages locally |
| Android arm64 and armv7 | Yes | `ci.yml`, `release.yml` | Builds the pinned `libXray.aar`. Use the Android release keystore for local release builds |

Use the package for each platform to run the release checks below. The manual workflows can produce smoke artifacts when runners are available.

### Readiness for a public repository

Local candidates may be distributed privately while regressions are being resolved. Before making the repository public, resolve all known release regressions and complete the following matrix using packaged builds.

| Platform | Proxy | VPN Tunnel |
|----------|-------|------------|
| macOS | Required | Required |
| Linux | Required | Required |
| Windows | Required | Required |
| Android | — | Required |

For each required mode, verify connection, HTTPS egress, disconnect, and restoration of the OS settings the mode changes. Re-run reported regressions on their affected platforms. See the [known blockers](../technical-debt.md#public-release-blockers).

## Workflows

| Workflow | Trigger | Output |
|----------|---------|--------|
| [`ci.yml`](../../.github/workflows/ci.yml) | Pull request, push to main or manual dispatch | Validation and smoke artifacts |
| [`auto-release.yml`](../../.github/workflows/auto-release.yml) | Green CI for a push on the public main branch | Version and changelog |
| [`release.yml`](../../.github/workflows/release.yml) | Auto-release call or manual dispatch | macOS DMG, Windows EXE and MSI, Linux DEB, RPM and AppImage, signed Android arm64 and armv7 APKs and universal AAB |

Manual package runs from `main` use the workspace version and upload the packages and the signed update manifest. To publish the initial stable release, run `release.yml` from public `main` with `publish` enabled after the private rehearsal passes. The publisher creates the version tag. Later releases use that tag as the baseline for semantic-release. Publication starts after the entire package set and signed update manifest are ready.

## Build order (release)

1. Verify `third_party/xray-core` and `third_party/libXray` match their pin files
2. On desktop, run `scripts/release/stage/<platform>.sh` to build the service and pinned Xray and stage the platform resources.
3. Run the Tauri build from `apps/fracture-multiplatform`. Its `beforeBuildCommand` builds the frontend.
4. On Android, use `scripts/release/build/android.sh` to build the pinned AAR and run the Tauri Android build.
5. Run `scripts/release/package-artifacts.sh` to put the versioned installers in `target/release/dist/`.
6. Run `scripts/release/generate-artifact-manifest.sh` to produce the manifest and `SHA256SUMS`.
7. On desktop, check the bundled Xray with `xray run -test -c build/xray/fixtures/minimal-config.json`.

The Android entry point prepares the Rust and Gradle context for the APKs and AAB. Use direct Gradle commands for diagnostics and unit tests.

## Canonical artifact names

| Platform | File |
|----------|------|
| macOS arm64 | `fracture-<version>-macos-arm64.dmg` |
| Windows x64 | `fracture-<version>-windows-x64.exe`, `fracture-<version>-windows-x64.msi` |
| Linux amd64 | `fracture-<version>-linux-amd64.deb`, `fracture-<version>-linux-amd64.rpm`, `fracture-<version>-linux-amd64.AppImage` |
| Linux arm64 | `fracture-<version>-linux-arm64.deb` (local) |
| Android arm64 | `fracture-<version>-android-arm64.apk` |
| Android armv7 | `fracture-<version>-android-armv7.apk` |
| Android universal | `fracture-<version>-android-universal.aab` with `arm64-v8a` and `armeabi-v7a` |

Manifest: `target/release/dist/fracture-artifacts-manifest.json` (includes desktop Xray and Android libXray provenance entries when present).

## Local release builds

Start from the repository root on each target platform. Initialize the pinned submodules and run the version gate.

```bash
git submodule update --init --recursive
./scripts/ci/check-version.sh
pnpm -C apps/fracture-multiplatform install --frozen-lockfile
```

Run the block for the target platform. For macOS, set up the Developer ID identity and notarization profile in the [macOS packaging guide](../packaging/macos.md#developer-id-and-notarization). For Android release signing, load the keystore settings from your local environment file first. [Tauri ad-hoc signing](https://v2.tauri.app/distribute/sign/macos/#ad-hoc-signing) · [Android signing](../packaging/android.md#local-signed-release-apkaab)

```bash
# macOS Developer ID release
./scripts/release/stage/macos.sh
(cd apps/fracture-multiplatform && umask 022 && cargo tauri build --no-bundle --ci)
./scripts/release/sign/macos-bundle.sh
FRACTURE_MACOS_NOTARIZE=1 FRACTURE_NOTARY_PROFILE=fracture-notary ./scripts/release/package-artifacts.sh macos arm64

# Windows (Git Bash)
./scripts/release/stage/windows.sh
(cd apps/fracture-multiplatform && cargo tauri build --bundles msi)
FRACTURE_DESKTOP_PACKAGES=all ./scripts/release/package-artifacts.sh windows x64

# Linux (amd64)
./scripts/release/stage/linux.sh
(cd apps/fracture-multiplatform && cargo tauri build --bundles deb,rpm,appimage)
FRACTURE_DESKTOP_PACKAGES=all ./scripts/release/package-artifacts.sh linux amd64

# Linux (local arm64)
./scripts/release/stage/linux.sh
(cd apps/fracture-multiplatform && cargo tauri build --bundles deb)
./scripts/release/package-artifacts.sh linux arm64

# Android (with local signing configuration loaded)
FRACTURE_ANDROID_REQUIRE_RELEASE_SIGNING=true FRACTURE_ANDROID_TARGET=aarch64,armv7 \
  FRACTURE_ANDROID_SPLIT_APK=true ./scripts/release/build/android.sh
./scripts/release/package-artifacts.sh android arm64
./scripts/release/package-artifacts.sh android armv7
./scripts/release/package-artifacts.sh android universal
```

Generate the manifest from the repository root where the verified installers are collected.

```bash
version="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml | head -n1)"
./scripts/release/generate-artifact-manifest.sh target/release/dist "$version" "$(git rev-parse HEAD)"
```

### Artifact verification (mandatory)

- Use `package-artifacts.sh` to populate `target/release/dist/` and `target/release/dist-local/` with installers. It checks for the workspace version in desktop bundle names (`Fracture_<ver>_*.dmg|msi`, `*_<ver>_*.deb`).
- For macOS it mounts the DMG read-only via `scripts/release/verify/dmg.sh` and fails (non-zero, nothing published) unless `Info.plist` `CFBundleShortVersionString` == workspace version, `Resources/fracture-service` sha256 == `bundle-staging/fracture-service`, and `bundle-staging/STAMP` == `<version> <git HEAD>`. It prints `verified <path> bytes=<n> sha256=<hex> plist=<ver> service_sha=<16hex>` per published file; record only those values in `ops.local_artifacts`.
- `package-artifacts.sh` always calls `verify/dmg.sh --strict`: a missing `bundle-staging/fracture-service` or `STAMP` fails the publish (nothing written). Standalone `verify/dmg.sh [--strict] <dmg> [<version>]` prints `skipped` for absent staging without `--strict`; run it before installing or recording a DMG.
- The file-name version may be the workspace version or `<ws>-dev-<7..40 hex sha>` (CI dev builds); bundle sources and the plist check always use the workspace version. Anything else is refused. `package-artifacts.sh --self-test` covers the source-name filter.

## Installer and updater signing

The macOS release uses Developer ID Application signing and Apple notarization. For a local ad-hoc build, run `APPLE_SIGNING_IDENTITY=- cargo tauri build --bundles dmg` in the app directory after staging and package without `FRACTURE_MACOS_NOTARIZE`. Windows installers are unsigned. The EXE runs the same service-aware MSI distributed in the release. DEB and RPM install the Linux service. AppImage requires a matching Linux service installed from DEB or RPM.

Set the following secrets in the GitHub Actions environment `macos-signing`. Set its deployment branch policy to allow only the `main` branch. Export the signing identity with its private key as a password-protected PKCS#12 file. Transfer it as base64 via standard input to `gh secret set --env macos-signing APPLE_CERTIFICATE`. Keep the certificate and API key files out of the checkout. [GitHub environments](https://docs.github.com/en/actions/how-tos/deploy/configure-and-manage-deployments/manage-environments)

| Environment secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE` | Base64 of the exported Developer ID Application `.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | PKCS#12 export password |
| `APPLE_API_KEY` | App Store Connect Team API Key ID |
| `APPLE_API_ISSUER` | App Store Connect Issuer ID |
| `APPLE_API_KEY_P8` | Contents of the downloaded App Store Connect `.p8` |

The macOS job signs after compilation. It uses a temporary keychain and deletes its private inputs after use. Release packaging fails if Developer ID verification, notarization or stapling fails. Artifact hashes and the updater manifest cover the finished DMG with its ticket.

Generate and back up a long-lived Tauri updater key outside the source tree. Store the private key and password as `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` in Actions secrets. Store the Tauri public key under Actions variables as `FRACTURE_UPDATER_PUBLIC_KEY`. The public key is compiled into the desktop and Android apps. [Actions secrets](https://docs.github.com/en/actions/security-for-github-actions/security-guides/using-secrets-in-github-actions) · [Tauri updater key generation](https://v2.tauri.app/plugin/updater/#signing-updates)

The release signs `fracture-updates.json` with that key and uploads `fracture-updates.json.sig`. The manifest binds the release version and exact file size and SHA-256 digest for every update package, including both Android APKs. The universal AAB ships through the release artifact list and `SHA256SUMS`. The APKs and AAB use the separate Android signing procedure. [Android signing](../packaging/android.md#local-signed-release-apkaab)

The Android job reads `FRACTURE_ANDROID_KEYSTORE_BASE64`, `FRACTURE_ANDROID_KEYSTORE_PASSWORD`, `FRACTURE_ANDROID_KEY_ALIAS` and `FRACTURE_ANDROID_KEY_PASSWORD` from Actions secrets. It verifies both APK signatures with `apksigner`, verifies the AAB signature with `jarsigner`, and inspects the native libraries in each archive for the expected ABIs before upload. Use the existing release key so installed Android builds can update in place.

## Related docs

- [Architecture overview](../architecture/overview.md) — paths, matrix, signing policy
- [macOS packaging](../packaging/macos.md)
- [Windows packaging](../packaging/windows.md)
- [Android packaging](../packaging/android.md)
