#!/usr/bin/env bash
# Supported Android release entrypoint. Direct Gradle assemble is a diagnostic path only:
# Tauri CLI prepares the Rust/Android build context that Gradle's rust tasks expect.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
APP_DIR="${REPO_ROOT}/apps/fracture-multiplatform"

# FRACTURE_ANDROID_TARGET: aarch64 (default), armv7, i686, x86_64, a comma-separated list, or universal.
# FRACTURE_ANDROID_SPLIT_APK=true produces per-ABI APKs and one AAB for multiple targets.
ANDROID_TARGET="${FRACTURE_ANDROID_TARGET:-aarch64}"
PNPM_INSTALL_ARGS="${FRACTURE_PNPM_INSTALL_ARGS:---frozen-lockfile}"
if [[ "${ANDROID_TARGET}" == "universal" ]]; then
  ANDROID_TARGETS=(aarch64 armv7 i686 x86_64)
elif [[ "${ANDROID_TARGET}" =~ ^[a-z0-9_]+(,[a-z0-9_]+)*$ ]]; then
  IFS=, read -r -a ANDROID_TARGETS <<< "${ANDROID_TARGET}"
else
  echo "error: invalid FRACTURE_ANDROID_TARGET=${ANDROID_TARGET}" >&2
  exit 1
fi

rust_target_for_android() {
  case "$1" in
    aarch64) echo "aarch64-linux-android" ;;
    armv7) echo "armv7-linux-androideabi" ;;
    i686) echo "i686-linux-android" ;;
    x86_64) echo "x86_64-linux-android" ;;
    *)
      echo "error: unsupported FRACTURE_ANDROID_TARGET=$1" >&2
      exit 1
      ;;
  esac
}

RUST_TARGETS=()
for target in "${ANDROID_TARGETS[@]}"; do
  rust_target="$(rust_target_for_android "${target}")"
  RUST_TARGETS+=("${rust_target}")
done

"${SCRIPT_DIR}/../verify-submodule.sh"
if [[ "${FRACTURE_USE_CACHED_AAR:-0}" == "1" \
  && -s "${APP_DIR}/gen/android/app/libs/libXray.aar" \
  && -s "${REPO_ROOT}/target/xray/android/manifest.json" ]]; then
  echo "reusing cached libXray.aar"
else
  "${REPO_ROOT}/build/xray/android/build-aar.sh"
fi

if command -v rustup >/dev/null 2>&1; then
  rustup target add "${RUST_TARGETS[@]}"
fi

(
  cd "${APP_DIR}"
  # shellcheck disable=SC2086 # intentional word splitting of extra flags
  pnpm install ${PNPM_INSTALL_ARGS}
  export CARGO="${CARGO:-cargo}"
  if [[ "${FRACTURE_ANDROID_SPLIT_APK:-}" == true && ${#ANDROID_TARGETS[@]} -gt 1 ]]; then
    cargo tauri android build --apk --split-per-abi --ci --target "${ANDROID_TARGETS[@]}"
    cargo tauri android build --aab --ci --target "${ANDROID_TARGETS[@]}"
  else
    cargo tauri android build --apk --aab --ci --target "${ANDROID_TARGETS[@]}"
  fi
)
