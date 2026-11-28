#!/usr/bin/env bash
# Release tooling: stage the service, Xray and relay before `tauri build`.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
STAGING="${REPO_ROOT}/apps/fracture-multiplatform/bundle-staging"
BUILD_XRAY="${REPO_ROOT}/build/xray/build.sh"
# shellcheck source=scripts/release/stage/stamp.sh
source "${SCRIPT_DIR}/stamp.sh"

SERVICE_BIN="${REPO_ROOT}/target/release/fracture-service"
TRIPLE="$(rustc -vV | awk '/host:/ {print $2}')"
XRAY_BIN="${REPO_ROOT}/target/xray/${TRIPLE}/xray"
RELAY_BIN="${REPO_ROOT}/target/relay/${TRIPLE}/fracture-relay"

echo "== build fracture-service (release) =="
cargo build --release -p proxy-service

if [[ ! -x "${SERVICE_BIN}" ]]; then
  echo "ERROR: missing ${SERVICE_BIN}" >&2
  exit 1
fi

echo "== build pinned Xray for ${TRIPLE} =="
"${BUILD_XRAY}" "${TRIPLE}"

if [[ ! -f "${XRAY_BIN}" ]]; then
  echo "ERROR: missing ${XRAY_BIN}" >&2
  exit 1
fi

echo "== build relay sidecar for ${TRIPLE} =="
"${REPO_ROOT}/build/relay/build-sidecar.sh" "${TRIPLE}"
if [[ ! -x "${RELAY_BIN}" ]]; then
  echo "ERROR: missing ${RELAY_BIN}" >&2
  exit 1
fi

mkdir -p "${STAGING}"
install -m 0755 "${SERVICE_BIN}" "${STAGING}/fracture-service"
install -m 0755 "${XRAY_BIN}" "${STAGING}/xray"
install -m 0755 "${RELAY_BIN}" "${STAGING}/fracture-relay"

write_stamp --verify "${STAGING}/fracture-service"

echo "staged:"
echo "  ${STAGING}/fracture-service"
echo "  ${STAGING}/xray"
echo "  ${STAGING}/fracture-relay"
echo "Next: cd apps/fracture-multiplatform && cargo tauri build (or CI release job)"
