#!/usr/bin/env bash
# Standalone macOS DMG verifier. Mounts read-only, never writes, always detaches.
# Usage: dmg.sh [--strict] [--developer-id] <dmg> [<expected-version>]
#   expected-version defaults to the workspace version in Cargo.toml.
# Checks:
#   1. Fracture.app Info.plist CFBundleShortVersionString == expected version
#   2. sha256(Contents/Resources/fracture-service) == sha256(bundle-staging/fracture-service)
#   3. bundle-staging/STAMP == "<workspace version> <git HEAD>"
#   4. New builds contain the staged, executable fracture-relay sidecar
#   5. Installed users can read the bundle metadata and run its executables
#   6. Strict builds use the packaged Fracture application icon
# Checks 2 and 3 print "skipped" when bundle-staging is absent, unless --strict (always used by
# package-artifacts.sh): then a missing staged fracture-service or STAMP is an error. Override the staging dir with
# FRACTURE_BUNDLE_STAGING and the HEAD sha with FRACTURE_STAMP_HEAD (proof runs on old commits).
# On success the last stdout line is: ok plist=<ver> service_sha=<16hex>
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
# shellcheck source=../stage/stamp.sh
source "${REPO_ROOT}/scripts/release/stage/stamp.sh"

STRICT=0
DEVELOPER_ID=0
if [[ "${1:-}" == "--strict" ]]; then
  STRICT=1
  shift
fi
if [[ "${1:-}" == "--developer-id" ]]; then
  DEVELOPER_ID=1
  shift
fi
DMG="${1:?usage: dmg.sh [--strict] [--developer-id] <dmg> [<expected-version>]}"
STAGING="${FRACTURE_BUNDLE_STAGING:-${REPO_ROOT}/apps/fracture-multiplatform/bundle-staging}"
WS_VERSION="$(workspace_version)"
EXPECTED="${2:-${WS_VERSION}}"
EXPECTED="${EXPECTED#v}"

MOUNT=""
cleanup() {
  if [[ -n "${MOUNT}" ]]; then
    hdiutil detach "${MOUNT}" -force >/dev/null 2>&1 || true
    rmdir "${MOUNT}" 2>/dev/null || true
  fi
}
trap cleanup EXIT

fail() { # fail <field> <expected> <got>
  echo "error: ${1} expected=${2} got=${3}" >&2
  exit 1
}

require_mode() {
  local path="$1" required="$2" mode
  mode="$(stat -f '%Lp' "${path}")" || fail "bundle permissions" "${path#"${APP}/"} present" "missing"
  if ! (( (8#${mode} & required) == required )); then
    fail "bundle permissions ${path#"${MOUNT}/"}" "at least $(printf '%03o' "${required}")" "${mode}"
  fi
}

developer_id_team() {
  local path="$1" details team
  codesign --verify --strict \
    -R '=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' \
    "${path}" >/dev/null 2>&1 || fail "signature" "valid Developer ID Application" "${path##*/}"
  details="$(codesign --display --verbose=4 "${path}" 2>&1)"
  team="$(sed -n 's/^TeamIdentifier=//p' <<< "${details}")"
  [[ "${team}" =~ ^[A-Z0-9]{10}$ && "${details}" == *$'\nTimestamp='* ]] \
    || fail "signature" "team and secure timestamp" "${path##*/}"
  if [[ "${path}" != "${DMG}" ]] \
    && ! grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\(([^,()]+,)*runtime[,)]' <<< "${details}"; then
    fail "signature" "Hardened Runtime" "${path##*/}"
  fi
  printf '%s\n' "${team}"
}

if [[ "${STRICT}" -eq 1 ]]; then
  [[ -f "${STAGING}/fracture-service" ]] || fail "staged fracture-service" "existing file" "${STAGING}/fracture-service missing"
  [[ -x "${STAGING}/fracture-relay" ]] || fail "staged fracture-relay" "executable" "missing"
  [[ -f "${STAGING}/STAMP" ]] || fail "staged STAMP" "existing file" "${STAGING}/STAMP missing"
fi
[[ -f "${DMG}" ]] || fail "dmg" "existing file" "${DMG}"
[[ -n "${EXPECTED}" ]] || fail "expected-version" "non-empty" "empty"
if [[ "${DEVELOPER_ID}" -eq 1 ]]; then
  TEAM="$(developer_id_team "${DMG}")"
fi

MOUNT="$(mktemp -d)"
hdiutil attach -nobrowse -noautoopen -readonly -noverify -mountpoint "${MOUNT}" "${DMG}" >/dev/null \
  || fail "mount" "ok" "hdiutil attach failed"

APP="${MOUNT}/Fracture.app"
[[ -d "${APP}" ]] || fail "app" "Fracture.app" "missing"

for directory in "${APP}" "${APP}/Contents" "${APP}/Contents/MacOS" "${APP}/Contents/Resources"; do
  require_mode "${directory}" "$((055))"
done
require_mode "${APP}/Contents/Info.plist" "$((044))"

if [[ "${STRICT}" -eq 1 ]]; then
  ICON_FILE="$(plutil -extract CFBundleIconFile raw -o - "${APP}/Contents/Info.plist" 2>/dev/null || true)"
  [[ "${ICON_FILE}" == "icon.icns" || "${ICON_FILE}" == "icon" ]] \
    || fail "plist CFBundleIconFile" "icon.icns" "${ICON_FILE:-<none>}"
  cmp -s "${APP}/Contents/Resources/icon.icns" "${REPO_ROOT}/apps/fracture-multiplatform/icons/icon.icns" \
    || fail "bundle icon" "approved application icon" "missing or different"
fi

PLIST_VER="$(plutil -extract CFBundleShortVersionString raw -o - "${APP}/Contents/Info.plist" 2>/dev/null || true)"
[[ "${PLIST_VER}" == "${EXPECTED}" ]] || fail "plist CFBundleShortVersionString" "${EXPECTED}" "${PLIST_VER:-<none>}"
APP_EXEC="$(plutil -extract CFBundleExecutable raw -o - "${APP}/Contents/Info.plist" 2>/dev/null || true)"
[[ "${APP_EXEC}" =~ ^[A-Za-z0-9._-]+$ && -f "${APP}/Contents/MacOS/${APP_EXEC}" ]] \
  || fail "plist CFBundleExecutable" "a bundled program name" "missing or invalid"
require_mode "${APP}/Contents/MacOS/${APP_EXEC}" "$((055))"
require_mode "${APP}/Contents/Resources/xray" "$((055))"

SERVICE="${APP}/Contents/Resources/fracture-service"
[[ -f "${SERVICE}" ]] || fail "service" "Contents/Resources/fracture-service" "missing"
require_mode "${SERVICE}" "$((055))"
SERVICE_SHA="$(shasum -a 256 "${SERVICE}" | cut -d' ' -f1)"

if [[ -f "${STAGING}/fracture-service" ]]; then
  STAGED_SHA="$(shasum -a 256 "${STAGING}/fracture-service" | cut -d' ' -f1)"
  [[ "${SERVICE_SHA}" == "${STAGED_SHA}" ]] || fail "service sha256" "${STAGED_SHA}" "${SERVICE_SHA}"
else
  echo "service_sha_vs_staging: skipped (no ${STAGING}/fracture-service)"
fi

if [[ -f "${STAGING}/fracture-relay" ]]; then
  RELAY="${APP}/Contents/Resources/fracture-relay"
  [[ -x "${RELAY}" ]] || fail "relay" "executable Contents/Resources/fracture-relay" "missing"
  require_mode "${RELAY}" "$((055))"
  RELAY_SHA="$(shasum -a 256 "${RELAY}" | cut -d' ' -f1)"
  STAGED_RELAY_SHA="$(shasum -a 256 "${STAGING}/fracture-relay" | cut -d' ' -f1)"
  [[ "${RELAY_SHA}" == "${STAGED_RELAY_SHA}" ]] || fail "relay sha256" "${STAGED_RELAY_SHA}" "${RELAY_SHA}"
fi

if [[ -f "${STAGING}/STAMP" ]]; then
  HEAD_SHA="${FRACTURE_STAMP_HEAD:-$(git -C "${REPO_ROOT}" rev-parse HEAD)}"
  WANT_STAMP="${WS_VERSION} ${HEAD_SHA}"
  GOT_STAMP="$(tr -d '\n' <"${STAGING}/STAMP")"
  [[ "${GOT_STAMP}" == "${WANT_STAMP}" ]] || fail "STAMP" "${WANT_STAMP}" "${GOT_STAMP}"
  echo "stamp: ok ${GOT_STAMP}"
else
  echo "stamp: skipped"
fi

if [[ "${DEVELOPER_ID}" -eq 1 ]]; then
  codesign --verify --deep --strict "${APP}" >/dev/null 2>&1 \
    || fail "app signature" "valid sealed bundle" "verification failed"
  for artifact in "${APP}" "${SERVICE}" "${APP}/Contents/Resources/xray" "${APP}/Contents/Resources/fracture-relay"; do
    ARTIFACT_TEAM="$(developer_id_team "${artifact}")"
    [[ "${ARTIFACT_TEAM}" == "${TEAM}" ]] \
      || fail "signature team" "same team as the DMG" "${artifact##*/}"
  done
  echo "Developer ID signatures verified"
fi

echo "ok plist=${PLIST_VER} service_sha=${SERVICE_SHA:0:16}"
