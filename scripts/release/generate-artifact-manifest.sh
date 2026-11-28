#!/usr/bin/env bash
# Writes or updates fracture-artifacts-manifest.json with SHA256 checksums for release artifacts.
# Also writes SHA256SUMS next to it (sha256sum format, one line per artifact).
# Usage: generate-artifact-manifest.sh [dist_dir] [version] [git_commit]
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
DIST_DIR="${1:-${REPO_ROOT}/target/release/dist}"
VERSION="${2:-${GITHUB_REF_NAME:-dev}}"
GIT_COMMIT="${3:-${GITHUB_SHA:-unknown}}"

# Strip leading v from tags like v0.1.0
VERSION="${VERSION#v}"

MANIFEST="${DIST_DIR}/fracture-artifacts-manifest.json"
XRAY_MANIFEST="${REPO_ROOT}/target/xray/manifest.json"
ANDROID_XRAY_MANIFEST="${REPO_ROOT}/target/xray/android/manifest.json"
# Per-job xray manifests collected next to the artifacts by release publish (xray-manifest-*.json).

if [[ ! -d "${DIST_DIR}" ]]; then
  echo "error: dist directory missing: ${DIST_DIR}" >&2
  exit 1
fi

python3 - "${DIST_DIR}" "${MANIFEST}" "${VERSION}" "${GIT_COMMIT}" "${XRAY_MANIFEST}" "${ANDROID_XRAY_MANIFEST}" <<'PY'
import hashlib
import json
import re
import sys
from datetime import datetime, timezone
from pathlib import Path

dist_dir = Path(sys.argv[1])
manifest_path = Path(sys.argv[2])
version = sys.argv[3]
git_commit = sys.argv[4]
xray_manifest = Path(sys.argv[5])
android_xray_manifest = Path(sys.argv[6])

NAME_RE = re.compile(r"^fracture-.+-(?P<platform>macos|windows|linux|android)-(?P<arch>[a-z0-9_]+)\.[a-zA-Z]+$")

artifacts = []
for path in sorted(dist_dir.iterdir()):
    if not path.is_file():
        continue
    if path.name == manifest_path.name:
        continue
    suffix = path.suffix.lower()
    if suffix not in {".dmg", ".exe", ".msi", ".deb", ".rpm", ".appimage", ".apk", ".aab", ".app", ".zip"}:
        continue
    with path.open("rb") as file:
        digest = hashlib.sha256()
        for chunk in iter(lambda: file.read(1024 * 1024), b""):
            digest.update(chunk)
        sha256 = digest.hexdigest()
    platform = "unknown"
    arch = "unknown"
    # fracture-<ver>-<platform>-<arch>.<ext>
    match = NAME_RE.match(path.name)
    if match:
        platform, arch = match.group("platform"), match.group("arch")
    name = path.name
    artifacts.append(
        {
            "name": name,
            "path": str(path.relative_to(dist_dir.parent.parent)).replace("\\", "/"),
            "sha256": sha256,
            "size_bytes": path.stat().st_size,
            "platform": platform,
            "arch": arch,
        }
    )

if not artifacts:
    print(f"warning: no release artifacts in {dist_dir}", file=sys.stderr)

xray_entries = []
seen = set()
for source in [xray_manifest, android_xray_manifest, *sorted(dist_dir.glob("xray-manifest-*.json"))]:
    if not source.is_file():
        continue
    for entry in json.loads(source.read_text(encoding="utf-8")).get("entries") or []:
        key = json.dumps(entry, sort_keys=True)
        if key not in seen:
            seen.add(key)
            xray_entries.append(entry)

doc = {
    "product": "fracture",
    "version": version,
    "git_commit": git_commit,
    "generated_at": datetime.now(timezone.utc).isoformat(),
    "artifacts": artifacts,
    "xray": xray_entries or None,
}

manifest_path.write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
sums = "".join(f"{a['sha256']}  {a['name']}\n" for a in artifacts)
(dist_dir / "SHA256SUMS").write_text(sums, encoding="utf-8")
print(f"wrote {manifest_path} ({len(artifacts)} artifact(s))")
PY
