#!/usr/bin/env bash
set -euo pipefail

XRAY_BUILD_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${XRAY_BUILD_DIR}/../.." && pwd)"
SRC_DIR="${REPO_ROOT}/third_party/xray-core"
PINNED_FILE="${XRAY_BUILD_DIR}/pins/xray.txt"
ARTIFACT_ROOT="${REPO_ROOT}/target/xray"
MANIFEST="${ARTIFACT_ROOT}/manifest.json"

TAG="$(tr -d '[:space:]' < "${PINNED_FILE}")"

# `.git` is a directory (clone) or a gitlink file (submodule). `rev-parse --is-inside-work-tree`
# is not enough: an uninitialized submodule dir resolves to the superproject checkout.
if [[ ! -e "${SRC_DIR}/.git" ]]; then
  echo "error: ${SRC_DIR} is not a git checkout; run ensure-source.sh first" >&2
  exit 1
fi

SOURCE_COMMIT="$(git -C "${SRC_DIR}" rev-parse HEAD)"
GO_VERSION="$(go version | awk '{print $3}')"

python3 - "${ARTIFACT_ROOT}" "${MANIFEST}" "${TAG}" "${SOURCE_COMMIT}" "${GO_VERSION}" <<'PY'
import hashlib
import json
import sys
from pathlib import Path

artifact_root = Path(sys.argv[1])
manifest_path = Path(sys.argv[2])
source_tag = sys.argv[3]
source_commit = sys.argv[4]
go_version = sys.argv[5]

entries = []
if artifact_root.is_dir():
    for triple_dir in sorted(artifact_root.iterdir()):
        if not triple_dir.is_dir() or triple_dir.name == "__pycache__":
            continue
        triple = triple_dir.name
        goos, goarch = "", ""
        if "-" in triple:
            arch_part, platform_part = triple.split("-", 1)
            goarch = arch_part
            if "apple-darwin" in platform_part:
                goos = "darwin"
            elif "linux-gnu" in platform_part:
                goos = "linux"
            elif "windows-msvc" in platform_part:
                goos = "windows"
        for name in ("xray", "xray.exe"):
            candidate = triple_dir / name
            if not candidate.is_file():
                continue
            data = candidate.read_bytes()
            sha256 = hashlib.sha256(data).hexdigest()
            rel = candidate.relative_to(artifact_root.parent.parent)
            entries.append(
                {
                    "triple": triple,
                    "goos": goos,
                    "goarch": goarch,
                    "path": str(rel).replace("\\", "/"),
                    "sha256": sha256,
                    "go_version": go_version,
                    "source_tag": source_tag,
                    "source_commit": source_commit,
                }
            )

if not entries:
    print(f"error: no xray binaries under {artifact_root}", file=sys.stderr)
    sys.exit(1)

manifest_path.parent.mkdir(parents=True, exist_ok=True)
manifest_path.write_text(
    json.dumps({"entries": entries}, indent=2) + "\n",
    encoding="utf-8",
)
print(f"wrote {manifest_path} ({len(entries)} entr{'y' if len(entries) == 1 else 'ies'})")
PY
