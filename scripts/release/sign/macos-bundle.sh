#!/usr/bin/env bash
# Sign the staged resources, then let Tauri sign the app and disk image.
set +x
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
APP_DIR="${REPO_ROOT}/apps/fracture-multiplatform"
STAGING="${APP_DIR}/bundle-staging"
KEYCHAIN=""
KEYCHAIN_DIR=""
PREVIOUS_KEYCHAINS=()

cleanup() {
  if [[ -n "${KEYCHAIN_DIR}" ]]; then
    security list-keychains -d user -s ${PREVIOUS_KEYCHAINS[@]+"${PREVIOUS_KEYCHAINS[@]}"} >/dev/null 2>&1 || true
    security delete-keychain "${KEYCHAIN}" >/dev/null 2>&1 || true
    rm -rf -- "${KEYCHAIN_DIR}"
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

fail() {
  printf 'error: %s\n' "$1" >&2
  exit 1
}

[[ "$(uname -s)" == Darwin ]] || fail "Developer ID signing requires macOS"
for binary in fracture-service xray fracture-relay; do
  [[ -x "${STAGING}/${binary}" ]] || fail "stage the macOS binaries before signing"
done

case "${1:-}" in
  --ci-keychain)
    : "${APPLE_CERTIFICATE:?missing Apple signing certificate}"
    : "${APPLE_CERTIFICATE_PASSWORD:?missing Apple signing certificate password}"
    while IFS= read -r path; do
      PREVIOUS_KEYCHAINS+=("${path}")
    done < <(security list-keychains -d user | sed -n 's/^[[:space:]]*"\(.*\)"$/\1/p')

    KEYCHAIN_DIR="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fracture-sign.XXXXXX")"
    KEYCHAIN="${KEYCHAIN_DIR}/signing.keychain-db"
    certificate="${KEYCHAIN_DIR}/developer-id.p12"
    password="$(openssl rand -hex 32)"
    (umask 077; printf '%s' "${APPLE_CERTIFICATE}" | base64 -D > "${certificate}")
    unset APPLE_CERTIFICATE
    security create-keychain -p "${password}" "${KEYCHAIN}" >/dev/null
    security set-keychain-settings -lut 3600 "${KEYCHAIN}" >/dev/null
    security unlock-keychain -p "${password}" "${KEYCHAIN}" >/dev/null
    security import "${certificate}" -f pkcs12 -k "${KEYCHAIN}" \
      -P "${APPLE_CERTIFICATE_PASSWORD}" -T /usr/bin/codesign >/dev/null
    unset APPLE_CERTIFICATE_PASSWORD
    rm -f -- "${certificate}"

    # A Keychain Access export can omit the intermediate. Install Apple's
    # public G2 certificate in the CI keychain using default trust settings.
    developer_id_g2_sha256=f16cd3c54c7f83cea4bf1a3e6a0819c8aaa8e4a1528fd144715f350643d2df3a
    if ! security find-certificate -a -Z -c 'Developer ID Certification Authority' "${KEYCHAIN}" \
      | grep -Fi "SHA-256 hash: ${developer_id_g2_sha256}" >/dev/null; then
      intermediate="${KEYCHAIN_DIR}/DeveloperIDG2CA.cer"
      curl --proto '=https' --fail --silent --show-error --max-time 30 --retry 2 \
        --output "${intermediate}" https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer
      printf '%s  %s\n' "${developer_id_g2_sha256}" "${intermediate}" \
        | shasum -a 256 --check >/dev/null
      security import "${intermediate}" -k "${KEYCHAIN}" -t cert -f x509 >/dev/null
    fi

    security set-key-partition-list -S apple-tool:,apple:,codesign: -s \
      -k "${password}" "${KEYCHAIN}" >/dev/null
    unset password
    security list-keychains -d user -s "${KEYCHAIN}" ${PREVIOUS_KEYCHAINS[@]+"${PREVIOUS_KEYCHAINS[@]}"}
    ;;
  "") ;;
  *) fail "usage: macos-bundle.sh [--ci-keychain]" ;;
esac

if [[ -n "${KEYCHAIN}" ]]; then
  identities="$(security find-identity -v -p codesigning "${KEYCHAIN}")"
else
  identities="$(security find-identity -v -p codesigning)"
fi
# Use the fingerprint to select the exact key without logging the certificate subject.
requested_identity="${FRACTURE_MACOS_IDENTITY:-}"
identity="$(awk -v requested="${requested_identity}" '
  /"Developer ID Application: / && (requested == "" || toupper(requested) == $2) {
    selected = $2
    count++
  }
  END { if (count == 1) print selected }
' <<< "${identities}")"
[[ "${identity}" =~ ^[A-F0-9]{40}$ ]] \
  || fail "exactly one matching Developer ID Application identity is required"
unset identities

# These binaries are bundle.resources. Tauri copies them as-is and seals them in the app.
for binary in fracture-service xray fracture-relay; do
  codesign --force --sign "${identity}" --options runtime --timestamp \
    "${STAGING}/${binary}" >/dev/null 2>&1 || fail "could not sign ${binary}"
done

# The distribution being notarized is the final, signed disk image.
unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
unset APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH
export APPLE_SIGNING_IDENTITY="${identity}"
cd "${APP_DIR}"
umask 022
CI=true cargo tauri bundle --bundles dmg --ci
