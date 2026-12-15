#!/usr/bin/env bash
set +x
set -euo pipefail
umask 077

DMG="${1:?usage: notarize-dmg.sh <dmg>}"
[[ -f "${DMG}" ]] || exit 1
WORK="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/fracture-notary.XXXXXX")"
trap 'rm -rf -- "${WORK}"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ -n "${FRACTURE_NOTARY_PROFILE:-}" ]]; then
  AUTH=(--keychain-profile "${FRACTURE_NOTARY_PROFILE}")
else
  : "${APPLE_API_KEY_P8:?missing Apple notarization key}"
  : "${APPLE_API_KEY:?missing Apple notarization Key ID}"
  : "${APPLE_API_ISSUER:?missing Apple notarization Issuer ID}"
  printf '%s' "${APPLE_API_KEY_P8}" > "${WORK}/notary.p8"
  unset APPLE_API_KEY_P8
  AUTH=(--key "${WORK}/notary.p8" --key-id "${APPLE_API_KEY}" --issuer "${APPLE_API_ISSUER}")
fi

if ! xcrun notarytool submit "${DMG}" "${AUTH[@]}" --no-wait \
  --output-format json > "${WORK}/submission.json" 2>"${WORK}/error.log"; then
  echo "error: Apple notarization upload failed" >&2
  exit 1
fi
submission="$(jq -er '.id | select(type == "string" and test("^[a-fA-F0-9-]{36}$"))' "${WORK}/submission.json")"
printf 'Submitted DMG to Apple for notarization. Submission: %s\n' "${submission}"

if ! xcrun notarytool wait "${submission}" "${AUTH[@]}" --timeout 60m \
  --output-format json > "${WORK}/result.json" 2>"${WORK}/error.log" \
  || ! jq -e '.status == "Accepted"' "${WORK}/result.json" >/dev/null; then
  printf 'error: notarization did not return Accepted\nSubmission: %s\n' "${submission}" >&2
  exit 1
fi

xcrun stapler staple -q "${DMG}"
xcrun stapler validate -q "${DMG}"
echo "Apple notarization accepted and ticket attached"
