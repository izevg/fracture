#!/usr/bin/env bash
# DEV-ONLY: developer quality gate (fmt, clippy, test, tray build). Not an installer.
# Fast stages (layout, lint, typecheck, architecture, unit, mutation): scripts/ci/quality-stages.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT}"

echo "== cargo fmt --check =="
cargo fmt --check

echo
echo "== cross-target cargo check (linux-gnu, windows-msvc) =="
SYSROOT="$(rustc --print sysroot)"
for target in x86_64-unknown-linux-gnu x86_64-pc-windows-msvc; do
  if [ -d "${SYSROOT}/lib/rustlib/${target}" ]; then
    :
  elif command -v rustup >/dev/null 2>&1 && rustup target add "${target}"; then
    :
  else
    echo "SKIP: ${target} std not installed"
    continue
  fi
  cargo check -p proxy-os -p proxy-ipc -p proxy-core --all-targets --target "${target}"
done

echo
echo "== stage native service, pinned Xray and relay for the Tauri build script =="
./scripts/release/stage/macos.sh

echo
echo "== cargo clippy =="
cargo clippy --workspace --all-targets -- -D warnings

echo
echo "== verify pinned Xray (native triple) =="
./build/xray/generate-manifest.sh
XRAY_BIN="$(find target/xray -maxdepth 2 \( -name xray -o -name 'xray.exe' \) -type f | head -1)"
test -n "${XRAY_BIN}"
"${XRAY_BIN}" run -test -c ./build/xray/fixtures/minimal-config.json

echo
echo "== cargo test =="
FRACTURE_REQUIRE_XRAY_TESTS=1 cargo test --workspace -- --test-threads=1

echo
./scripts/ci/quality-stages.sh unit-relay

echo
echo "== Android Rust target smoke (aarch64-linux-android) =="
if command -v aarch64-linux-android-clang >/dev/null 2>&1; then
  cargo check --target aarch64-linux-android -p fracture-multiplatform
else
  echo "SKIP: aarch64-linux-android-clang not found. Install Android NDK toolchain to enable this gate."
fi

echo
echo "== Android libXray AAR presence check =="
if ls apps/fracture-multiplatform/gen/android/app/libs/*.aar >/dev/null 2>&1; then
  echo "OK: libXray AAR detected in app/libs"
else
  echo "WARN: no AAR in app/libs. Android VPN start will report xray_runtime_missing."
fi

echo
echo "== Fracture frontend typecheck + build =="
(cd apps/fracture-multiplatform && pnpm install)
(cd apps/fracture-multiplatform && pnpm typecheck && pnpm build)

echo
echo "== Fracture tray build smoke =="
cargo build -p fracture-multiplatform

echo
echo "== release packager self-test =="
./scripts/release/package-artifacts.sh --self-test

echo
echo "== bundle staging layout smoke =="
test -x apps/fracture-multiplatform/bundle-staging/fracture-service
test -x apps/fracture-multiplatform/bundle-staging/xray
test -x apps/fracture-multiplatform/bundle-staging/fracture-relay

echo
echo "== stage STAMP + fracture-service --version smoke =="
expected_stamp="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' Cargo.toml | head -n1) $(git rev-parse HEAD)"
test "$(cat apps/fracture-multiplatform/bundle-staging/STAMP)" = "${expected_stamp}"
version_out="$(apps/fracture-multiplatform/bundle-staging/fracture-service --version </dev/null)"
test "${version_out}" = "fracture-service ${expected_stamp%% *} ($(git rev-parse --short=7 HEAD))"

echo
echo "All quality gates passed."
