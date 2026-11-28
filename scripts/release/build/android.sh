#!/usr/bin/env bash
# Supported Android release entrypoint. Direct Gradle assemble is a diagnostic path only:
# Tauri CLI prepares the Rust/Android build context that Gradle's rust tasks expect.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
APP_DIR="${REPO_ROOT}/apps/fracture-multiplatform"

# FRACTURE_ANDROID_TARGET: aarch64 (default) | armv7 | i686 | x86_64 | universal (all four ABIs).
ANDROID_TARGET="${FRACTURE_ANDROID_TARGET:-aarch64}"
PNPM_INSTALL_ARGS="${FRACTURE_PNPM_INSTALL_ARGS:---frozen-lockfile}"
if [[ "${ANDROID_TARGET}" == "universal" ]]; then
  ANDROID_TARGETS=(aarch64 armv7 i686 x86_64)
else
  ANDROID_TARGETS=("${ANDROID_TARGET}")
fi
BUILD_FLAGS=("--apk" "--aab" "--ci" "--target" "${ANDROID_TARGETS[@]}")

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

"${SCRIPT_DIR}/../verify-submodule.sh"
"${REPO_ROOT}/build/xray/android/build-aar.sh"

if command -v rustup >/dev/null 2>&1; then
  for target in "${ANDROID_TARGETS[@]}"; do
    rustup target add "$(rust_target_for_android "${target}")"
  done
fi

(
  cd "${APP_DIR}"
  # shellcheck disable=SC2086 # intentional word splitting of extra flags
  pnpm install ${PNPM_INSTALL_ARGS}
  CARGO="${CARGO:-cargo}" cargo tauri android build "${BUILD_FLAGS[@]}"
)
