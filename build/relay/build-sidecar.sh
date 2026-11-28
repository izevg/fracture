#!/usr/bin/env bash
# Builds the desktop fracture-relay sidecar binary for the requested Rust target triple.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
RELAY_DIR="${REPO_ROOT}/adapters/relay"

TRIPLE="${1:-$(rustc -vV | awk '/host:/ {print $2}')}"
case "${TRIPLE}" in
  aarch64-apple-darwin)
    export GOOS=darwin GOARCH=arm64
    OUT_NAME="fracture-relay"
    ;;
  x86_64-apple-darwin)
    export GOOS=darwin GOARCH=amd64
    OUT_NAME="fracture-relay"
    ;;
  aarch64-unknown-linux-gnu)
    export GOOS=linux GOARCH=arm64
    OUT_NAME="fracture-relay"
    ;;
  x86_64-unknown-linux-gnu)
    export GOOS=linux GOARCH=amd64
    OUT_NAME="fracture-relay"
    ;;
  x86_64-pc-windows-msvc|x86_64-pc-windows-gnu)
    export GOOS=windows GOARCH=amd64
    OUT_NAME="fracture-relay.exe"
    ;;
  *)
    echo "error: unsupported target triple ${TRIPLE}" >&2
    exit 1
    ;;
esac

"${SCRIPT_DIR}/ensure-upstream.sh"

OUT_DIR="${REPO_ROOT}/target/relay/${TRIPLE}"
OUT_BIN="${OUT_DIR}/${OUT_NAME}"
mkdir -p "${OUT_DIR}"

echo "building ${OUT_NAME} (${GOOS}/${GOARCH}) -> ${OUT_BIN}"
(
  cd "${RELAY_DIR}"
  CGO_ENABLED=0 go build -trimpath -ldflags "-s -w" -o "${OUT_BIN}" ./cmd/fracture-relay
)

chmod 0755 "${OUT_BIN}" 2>/dev/null || true
echo "built ${OUT_BIN}"
