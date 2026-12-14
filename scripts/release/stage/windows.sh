#!/usr/bin/env bash
# Release tooling: copy service + Xray into Tauri bundle-staging before Windows `tauri build --bundles msi`.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
STAGING="${REPO_ROOT}/apps/fracture-multiplatform/bundle-staging"
BUILD_XRAY="${REPO_ROOT}/build/xray/build.sh"
# shellcheck source=scripts/release/stage/stamp.sh
source "${SCRIPT_DIR}/stamp.sh"

WINTUN_PIN="${REPO_ROOT}/build/xray/pins/wintun.txt"

DRY_RUN=0
TRIPLE="${TARGET_TRIPLE:-}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) DRY_RUN=1 ;;
    --target) TRIPLE="${2:?--target needs a triple}"; shift ;;
    *) echo "usage: $0 [--dry-run] [--target <windows triple>]" >&2; exit 2 ;;
  esac
  shift
done

if [[ -z "${TRIPLE}" ]]; then
  TRIPLE="$(rustc -vV | awk '/host:/ {print $2}')"
fi
case "${TRIPLE}" in
  x86_64-*) WINTUN_ARCH="amd64" ;;
  aarch64-*) WINTUN_ARCH="arm64" ;;
  *) echo "ERROR: unsupported Windows arch in triple ${TRIPLE}" >&2; exit 1 ;;
esac

SERVICE_BIN="${REPO_ROOT}/target/release/fracture-service.exe"
XRAY_BIN="${REPO_ROOT}/target/xray/${TRIPLE}/xray.exe"

pin_value() { sed -n "s/^$1=//p" "${WINTUN_PIN}"; }
WINTUN_VERSION="$(pin_value version)"
WINTUN_URL="$(pin_value url)"
WINTUN_SHA256="$(pin_value sha256)"
if [[ -z "${WINTUN_VERSION}" || -z "${WINTUN_URL}" || -z "${WINTUN_SHA256}" ]]; then
  echo "ERROR: incomplete ${WINTUN_PIN}" >&2
  exit 1
fi

extract_wintun_zip() {
  local archive="$1" dest="$2"
  local member="wintun/bin/${WINTUN_ARCH}/wintun.dll"
  if command -v unzip >/dev/null 2>&1; then
    unzip -q -o "${archive}" "${member}" -d "${dest}"
  elif command -v tar >/dev/null 2>&1 && tar -xf "${archive}" -C "${dest}" "${member}" 2>/dev/null; then
    :
  else
    local win_zip win_dest
    win_zip="$(cygpath -w "${archive}" 2>/dev/null || printf '%s' "${archive}")"
    win_dest="$(cygpath -w "${dest}" 2>/dev/null || printf '%s' "${dest}")"
    powershell.exe -NoLogo -NoProfile -NonInteractive -Command \
      "Expand-Archive -LiteralPath '${win_zip}' -DestinationPath '${win_dest}' -Force"
  fi
}

stage_wintun() {
  local tmp zip
  tmp="$(mktemp -d)"
  zip="${tmp}/wintun.zip"
  echo "== wintun ${WINTUN_VERSION} (${WINTUN_ARCH}) =="
  curl -fsSL --retry 3 -o "${zip}" "${WINTUN_URL}"
  if [[ "$(sha256_of "${zip}")" != "${WINTUN_SHA256}" ]]; then
    echo "ERROR: wintun zip sha256 mismatch (expected ${WINTUN_SHA256})" >&2
    rm -rf "${tmp}"
    exit 1
  fi
  extract_wintun_zip "${zip}" "${tmp}"
  mkdir -p "${STAGING}"
  cp -f "${tmp}/wintun/bin/${WINTUN_ARCH}/wintun.dll" "${STAGING}/wintun.dll"
  rm -rf "${tmp}"
}

if [[ "${DRY_RUN}" -eq 1 ]]; then
  echo "[dry-run] target ${TRIPLE}"
  echo "[dry-run] cargo build --release -p proxy-service"
  echo "[dry-run] ${BUILD_XRAY} ${TRIPLE}"
  echo "[dry-run] stage ${SERVICE_BIN} -> ${STAGING}/fracture-service.exe"
  echo "[dry-run] stage ${XRAY_BIN} -> ${STAGING}/xray.exe"
  echo "[dry-run] download ${WINTUN_URL}"
  echo "[dry-run] verify sha256 ${WINTUN_SHA256}"
  echo "[dry-run] stage wintun/bin/${WINTUN_ARCH}/wintun.dll -> ${STAGING}/wintun.dll"
  exit 0
fi

echo "== build fracture-service (release) =="
cargo build --release -p proxy-service

if [[ ! -f "${SERVICE_BIN}" ]]; then
  echo "ERROR: missing ${SERVICE_BIN}" >&2
  exit 1
fi

echo "== build pinned Xray for ${TRIPLE} =="
"${BUILD_XRAY}" "${TRIPLE}"

if [[ ! -f "${XRAY_BIN}" ]]; then
  echo "ERROR: missing ${XRAY_BIN}" >&2
  exit 1
fi

stage_wintun

mkdir -p "${STAGING}"
cp -f "${SERVICE_BIN}" "${STAGING}/fracture-service.exe"
cp -f "${XRAY_BIN}" "${STAGING}/xray.exe"

write_stamp --no-verify

echo "staged:"
echo "  ${STAGING}/fracture-service.exe"
echo "  ${STAGING}/xray.exe"
echo "  ${STAGING}/wintun.dll"
echo "Next: cd apps/fracture-multiplatform && cargo tauri build --bundles msi"
