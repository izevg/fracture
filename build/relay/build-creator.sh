#!/usr/bin/env bash
# Builds the fixed-backend mTLS Telemost creator binary (default: linux/amd64 for VPS).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
RELAY_DIR="${REPO_ROOT}/adapters/relay"

GOOS_TARGET="${1:-linux}"
GOARCH_TARGET="${2:-amd64}"

"${SCRIPT_DIR}/ensure-upstream.sh"

OUT_DIR="${REPO_ROOT}/target/relay/${GOOS_TARGET}-${GOARCH_TARGET}"
OUT_BIN="${OUT_DIR}/fracture-telemost-creator"
mkdir -p "${OUT_DIR}"

echo "building fracture-telemost-creator (${GOOS_TARGET}/${GOARCH_TARGET}) -> ${OUT_BIN}"
(
  cd "${RELAY_DIR}"
  CGO_ENABLED=0 GOOS="${GOOS_TARGET}" GOARCH="${GOARCH_TARGET}" \
    go build -trimpath -ldflags "-s -w" -o "${OUT_BIN}" ./cmd/telemost-creator
)

chmod 0755 "${OUT_BIN}" 2>/dev/null || true
echo "built ${OUT_BIN}"
