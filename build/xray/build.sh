#!/usr/bin/env bash
set -euo pipefail

XRAY_BUILD_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${XRAY_BUILD_DIR}/../.." && pwd)"
SRC_DIR="${REPO_ROOT}/third_party/xray-core"
PINNED_FILE="${XRAY_BUILD_DIR}/pins/xray.txt"

# Optional: TARGET_TRIPLE env or first argument (Rust/Tauri-style triple).
TARGET_TRIPLE="${TARGET_TRIPLE:-${1:-}}"

native_triple() {
  local goos goarch
  goos="$(go env GOOS)"
  goarch="$(go env GOARCH)"
  case "${goos}-${goarch}" in
    darwin-arm64) echo "aarch64-apple-darwin" ;;
    darwin-amd64) echo "x86_64-apple-darwin" ;;
    linux-amd64) echo "x86_64-unknown-linux-gnu" ;;
    linux-arm64) echo "aarch64-unknown-linux-gnu" ;;
    windows-amd64) echo "x86_64-pc-windows-msvc" ;;
    windows-arm64) echo "aarch64-pc-windows-msvc" ;;
    *)
      echo "error: unsupported native GOOS/GOARCH ${goos}/${goarch}" >&2
      exit 1
      ;;
  esac
}

triple_to_goos_goarch() {
  case "$1" in
    aarch64-apple-darwin) echo "darwin arm64" ;;
    x86_64-apple-darwin) echo "darwin amd64" ;;
    x86_64-unknown-linux-gnu) echo "linux amd64" ;;
    aarch64-unknown-linux-gnu) echo "linux arm64" ;;
    x86_64-pc-windows-msvc) echo "windows amd64" ;;
    aarch64-pc-windows-msvc) echo "windows arm64" ;;
    *)
      echo "error: unknown TARGET_TRIPLE $1" >&2
      exit 1
      ;;
  esac
}

is_windows_triple() {
  case "$1" in
    *-pc-windows-*) return 0 ;;
    *) return 1 ;;
  esac
}

# shellcheck source=ensure-source.sh
source "${XRAY_BUILD_DIR}/ensure-source.sh"
require_pinned_go || exit 1
ensure_xray_source || exit 1

if [[ -z "${TARGET_TRIPLE}" ]]; then
  TARGET_TRIPLE="$(native_triple)"
fi

read -r GOOS GOARCH <<< "$(triple_to_goos_goarch "${TARGET_TRIPLE}")"

OUT_DIR="${REPO_ROOT}/target/xray/${TARGET_TRIPLE}"
mkdir -p "${OUT_DIR}"

if is_windows_triple "${TARGET_TRIPLE}"; then
  OUT_BIN="${OUT_DIR}/xray.exe"
else
  OUT_BIN="${OUT_DIR}/xray"
fi

TAG="$(tr -d '[:space:]' < "${PINNED_FILE}")"
if [[ "${FRACTURE_USE_CACHED_XRAY:-0}" == "1" && -s "${OUT_BIN}" ]]; then
  echo "reusing cached xray ${TAG} for ${TARGET_TRIPLE} -> ${OUT_BIN}"
  exit 0
fi
echo "building xray ${TAG} for ${TARGET_TRIPLE} (GOOS=${GOOS} GOARCH=${GOARCH}) -> ${OUT_BIN}"

(
  cd "${SRC_DIR}"
  CGO_ENABLED=0 GOOS="${GOOS}" GOARCH="${GOARCH}" \
    go build -trimpath -ldflags "-s -w" -o "${OUT_BIN}" ./main
)

echo "built ${OUT_BIN}"
