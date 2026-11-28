#!/usr/bin/env bash
# Stage both Linux services and Xray before building the Debian package.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
STAGING="${REPO_ROOT}/apps/fracture-multiplatform/bundle-staging"
BUILD_XRAY="${REPO_ROOT}/build/xray/build.sh"
# shellcheck source=scripts/release/stage/stamp.sh
source "${SCRIPT_DIR}/stamp.sh"

SERVICE_BIN="${REPO_ROOT}/target/release/fracture-service"
SESSION_BIN="${REPO_ROOT}/target/release/fracture-proxy-session"
TRIPLE="$(rustc -vV | awk '/host:/ {print $2}')"
XRAY_BIN="${REPO_ROOT}/target/xray/${TRIPLE}/xray"

echo "== build fracture-service (release) =="
cargo build --locked --release -p proxy-service --bin fracture-service
cargo build --locked --release -p proxy-service --features gnome-session --bin fracture-proxy-session

for binary in "${SERVICE_BIN}" "${SESSION_BIN}"; do
  if [[ ! -x "${binary}" ]]; then
    echo "ERROR: missing ${binary}" >&2
    exit 1
  fi
done

head="$(git -C "${REPO_ROOT}" rev-parse HEAD)"
expected_session="fracture-proxy-session $(workspace_version) (${head:0:7})"
session_version="$(run_bounded "${SESSION_BIN}" --version)"
if [[ "${session_version}" != "${expected_session}" ]]; then
  echo "ERROR: session worker reports '${session_version}', expected '${expected_session}'" >&2
  exit 1
fi

echo "== build pinned Xray for ${TRIPLE} =="
"${BUILD_XRAY}" "${TRIPLE}"

if [[ ! -f "${XRAY_BIN}" ]]; then
  echo "ERROR: missing ${XRAY_BIN}" >&2
  exit 1
fi

mkdir -p "${STAGING}"
install -m 0755 "${SERVICE_BIN}" "${STAGING}/fracture-service"
install -m 0755 "${SESSION_BIN}" "${STAGING}/fracture-proxy-session"
install -m 0755 "${XRAY_BIN}" "${STAGING}/xray"

write_stamp --verify "${STAGING}/fracture-service"

echo "staged:"
echo "  ${STAGING}/fracture-service"
echo "  ${STAGING}/fracture-proxy-session"
echo "  ${STAGING}/xray"
echo "Next: cd apps/fracture-multiplatform && cargo tauri build --bundles deb"
