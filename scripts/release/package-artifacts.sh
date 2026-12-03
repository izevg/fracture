#!/usr/bin/env bash
# Copies Tauri bundle outputs into target/release/dist and target/release/dist-local as
# fracture-<ver>-<platform>-<arch>.<ext>. Only Tauri-named sources carrying the version are
# accepted (Fracture_<ver>_*.dmg|msi, *_<ver>_*.deb); unversioned fracture-<os>-<arch>.* is refused.
# macOS DMGs are mounted read-only and verified (scripts/release/verify/dmg.sh) before publishing.
# Usage: package-artifacts.sh <platform> <arch> [version] | --self-test
#   FRACTURE_DESKTOP_PACKAGES=all also requires the Windows EXE and Linux RPM/AppImage.
#   FRACTURE_MACOS_NOTARIZE=1 requires Developer ID signatures and notarizes the DMG before copying.
#   platform: macos | windows | linux | android
#   arch: arm64 | x64 | x86_64 | amd64 | universal (x64 in macos/windows names, amd64 in linux names)
#   version: file-name version; default $FRACTURE_VERSION, else the root Cargo.toml workspace version.
#     Must equal the workspace version or be <ws>-dev-<7..40 hex> (CI dev builds); sources are always
#     searched by the workspace (bundle) version because Tauri names bundles after it.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
# shellcheck source=stage/stamp.sh
source "${SCRIPT_DIR}/stage/stamp.sh"

# source_pattern <platform> <version>: the only bundle file names accepted as sources.
source_pattern() {
  case "$1" in
    macos) echo "Fracture_$2_*.dmg" ;;
    windows) echo "Fracture_$2_*.msi" ;;
    linux) echo "*_$2_*.deb" ;;
    rpm) echo "*-$2-*.rpm" ;;
    appimage) echo "*_$2_*.AppImage" ;;
    *) return 1 ;;
  esac
}

# name_version_ok <bundle-version> <name-version>: exact match or <bundle>-dev-<7..40 hex>.
name_version_ok() {
  [[ "$2" == "$1" || "$2" =~ ^${1//./\\.}-dev-[0-9a-f]{7,40}$ ]]
}

self_test() {
  local t=0 pat
  check() { # check <platform> <version> <name> <accept|refuse>
    pat="$(source_pattern "$1" "$2")"
    # shellcheck disable=SC2053
    if [[ "$3" == ${pat} ]]; then got=accept; else got=refuse; fi
    if [[ "${got}" != "$4" ]]; then
      echo "FAIL ${1} ${2} ${3}: expected=${4} got=${got}" >&2
      t=1
    fi
  }
  check macos 1.0.6 Fracture_1.0.6_aarch64.dmg accept
  check macos 1.0.6 Fracture_1.0.5_aarch64.dmg refuse
  check macos 1.0.6 fracture-macos-arm64.dmg refuse
  check macos 1.0.6 fracture-1.0.6-macos-arm64.dmg refuse
  check windows 1.0.6 Fracture_1.0.6_x64_en-US.msi accept
  check windows 1.0.6 fracture-windows-x64.msi refuse
  check linux 1.0.6 Fracture_1.0.6_amd64.deb accept
  check linux 1.0.6 Fracture_1.0.5_amd64.deb refuse
  check rpm 1.0.6 Fracture-1.0.6-1.x86_64.rpm accept
  check rpm 1.0.6 Fracture-1.0.5-1.x86_64.rpm refuse
  check appimage 1.0.6 Fracture_1.0.6_amd64.AppImage accept
  check appimage 1.0.6 Fracture_1.0.5_amd64.AppImage refuse
  vcheck() { # vcheck <bundle> <name-version> <accept|refuse>
    if name_version_ok "$1" "$2"; then got=accept; else got=refuse; fi
    if [[ "${got}" != "$3" ]]; then
      echo "FAIL version ${1} ${2}: expected=${3} got=${got}" >&2
      t=1
    fi
  }
  vcheck 1.0.6 1.0.6 accept
  vcheck 1.0.6 1.0.6-dev-b6eaed8 accept
  vcheck 1.0.6 1.0.7 refuse
  vcheck 1.0.6 1.0.6-rc1 refuse
  vcheck 1.0.6 1.0.6-dev-xyz refuse
  vcheck 1.0.6 1.0.6-dev-b6eaed refuse
  vcheck 1.0.6 1x0y6 refuse
  check macos 1.0.6 Fracture_1.0.6_aarch64.dmg accept # bundle pattern is used for dev names too
  [[ $t -eq 0 ]] && echo "self-test ok"
  return $t
}

if [[ "${1:-}" == "--self-test" ]]; then
  self_test
  exit $?
fi

PLATFORM="${1:?platform required (macos|windows|linux|android)}"
ARCH_RAW="${2:?arch required (arm64|x64|universal|...)}"
VERSION="${3:-${FRACTURE_VERSION:-}}"
BUNDLE_VERSION="$(workspace_version)"
if [[ -z "${VERSION}" ]]; then
  VERSION="${BUNDLE_VERSION}"
fi
VERSION="${VERSION#v}"
if [[ -z "${BUNDLE_VERSION}" || -z "${VERSION}" ]]; then
  echo "error: cannot determine artifact version" >&2
  exit 1
fi
if ! name_version_ok "${BUNDLE_VERSION}" "${VERSION}"; then
  echo "error: version expected=${BUNDLE_VERSION}[-dev-<sha>] got=${VERSION}" >&2
  exit 1
fi

normalize_arch() {
  case "$1" in
    x86_64 | amd64 | x64) echo "x64" ;;
    arm64 | aarch64) echo "arm64" ;;
    *) echo "$1" ;;
  esac
}

ARCH="$(normalize_arch "${ARCH_RAW}")"
DIST="${REPO_ROOT}/target/release/dist"
DIST_LOCAL="${REPO_ROOT}/target/release/dist-local"

target_triple() {
  case "${PLATFORM}:${ARCH}" in
    macos:arm64) echo "aarch64-apple-darwin" ;;
    macos:x64) echo "x86_64-apple-darwin" ;;
    windows:x64) echo "x86_64-pc-windows-msvc" ;;
    windows:arm64) echo "aarch64-pc-windows-msvc" ;;
    linux:x64) echo "x86_64-unknown-linux-gnu" ;;
    *) echo "" ;;
  esac
}

bundle_roots() {
  local triple
  triple="$(target_triple)"
  if [[ -n "${triple}" ]]; then
    printf '%s\n' "${REPO_ROOT}/target/${triple}/release/bundle"
  fi
  printf '%s\n' "${REPO_ROOT}/target/release/bundle"
}

android_apk_roots() {
  printf '%s\n' \
    "${REPO_ROOT}/apps/fracture-multiplatform/gen/android/app/build/outputs/apk" \
    "${REPO_ROOT}/target/release/bundle"
}

android_aab_roots() {
  printf '%s\n' \
    "${REPO_ROOT}/apps/fracture-multiplatform/gen/android/app/build/outputs/bundle" \
    "${REPO_ROOT}/target/release/bundle"
}

file_mtime() {
  local file="$1"
  if stat -f %m "${file}" >/dev/null 2>&1; then
    stat -f %m "${file}"
  else
    stat -c %Y "${file}"
  fi
}

find_one() {
  local pattern="$1"
  local root
  local best=""
  local hit
  local mtime
  local best_mtime=0
  while IFS= read -r root; do
    [[ -d "${root}" ]] || continue
    while IFS= read -r hit; do
      [[ -n "${hit}" ]] || continue
      if [[ "${hit}" == *"Access Proxy"* || "${hit}" == *"access-proxy"* ]]; then
        echo "error: refusing to package legacy artifact ${hit}" >&2
        exit 1
      fi
      mtime="$(file_mtime "${hit}")"
      if [[ "${mtime}" -ge "${best_mtime}" ]]; then
        best_mtime="${mtime}"
        best="${hit}"
      fi
    done < <(find "${root}" -type f -name "${pattern}" 2>/dev/null || true)
  done < <(bundle_roots)

  if [[ -n "${best}" ]]; then
    echo "${best}"
    return
  fi

  echo "error: no bundle file matching ${pattern} under known release bundle roots (unversioned or other-version names are refused)" >&2
  exit 1
}

# newest file under the Android output roots matching `find` args; empty when none.
newest_android_apk() {
  local root hit mtime best="" best_mtime=0
  while IFS= read -r root; do
    [[ -d "${root}" ]] || continue
    while IFS= read -r hit; do
      [[ -n "${hit}" ]] || continue
      mtime="$(file_mtime "${hit}")"
      if [[ "${mtime}" -ge "${best_mtime}" ]]; then
        best_mtime="${mtime}"
        best="${hit}"
      fi
    done < <(find "${root}" -type f "$@" 2>/dev/null || true)
  done < <(android_apk_roots)
  printf '%s' "${best}"
}

find_android_apk() {
  local best=""
  # Universal packaging prefers the universal-flavor output (signed, then unsigned).
  if [[ "${ARCH}" == "universal" ]]; then
    best="$(newest_android_apk -name '*universal*release.apk')"
    [[ -n "${best}" ]] || best="$(newest_android_apk -name '*universal*release-unsigned.apk')"
  fi
  # Signed release, unsigned release (local smoke without keystore), any non-debug, any.
  [[ -n "${best}" ]] || best="$(newest_android_apk -name '*release*.apk' ! -name '*-unsigned.apk')"
  [[ -n "${best}" ]] || best="$(newest_android_apk -name '*release*-unsigned.apk')"
  [[ -n "${best}" ]] || best="$(newest_android_apk -name '*.apk' ! -path '*/debug/*')"
  [[ -n "${best}" ]] || best="$(newest_android_apk -name '*.apk')"

  if [[ -n "${best}" ]]; then
    echo "${best}"
    return
  fi

  echo "error: no .apk under known Android output roots" >&2
  exit 1
}

find_android_aab() {
  local root
  local best=""
  local hit
  local mtime
  local best_mtime=0
  while IFS= read -r root; do
    [[ -d "${root}" ]] || continue
    while IFS= read -r hit; do
      [[ -n "${hit}" ]] || continue
      mtime="$(file_mtime "${hit}")"
      if [[ "${mtime}" -ge "${best_mtime}" ]]; then
        best_mtime="${mtime}"
        best="${hit}"
      fi
    done < <(find "${root}" -type f -name '*release*.aab' 2>/dev/null || true)
  done < <(android_aab_roots)

  if [[ -n "${best}" ]]; then
    echo "${best}"
    return
  fi
}

# publish <src> <name>: copy into dist and dist-local; print one verified line per file.
# Extra fields (e.g. plist=.. service_sha=..) come from $PUBLISH_EXTRA.
publish() {
  local src="$1" name="$2" dir dest src_sha dest_sha
  src_sha="$(sha256_of "${src}")"
  for dir in "${DIST}" "${DIST_LOCAL}"; do
    mkdir -p "${dir}"
    dest="${dir}/${name}"
    rm -f "${dest}"
    cp -f "${src}" "${dest}"
    dest_sha="$(sha256_of "${dest}")"
    if [[ "${dest_sha}" != "${src_sha}" ]]; then
      rm -f "${dest}"
      echo "error: sha256 ${dest} expected=${src_sha} got=${dest_sha}" >&2
      exit 1
    fi
    echo "verified ${dest} bytes=$(wc -c <"${dest}" | tr -d ' ') sha256=${dest_sha}${PUBLISH_EXTRA:-}"
  done
}

# macOS: verify the DMG content before anything is written to dist.
publish_macos() {
  local src out
  local verify_args=(--strict)
  src="$(find_one "$(source_pattern macos "${BUNDLE_VERSION}")")"
  if [[ "${FRACTURE_MACOS_NOTARIZE:-}" == 1 ]]; then
    verify_args+=(--developer-id)
  fi
  out="$("${SCRIPT_DIR}/verify/dmg.sh" "${verify_args[@]}" "${src}" "${BUNDLE_VERSION}")" || exit 1
  printf '%s\n' "${out}" | sed '$d'
  if [[ "${FRACTURE_MACOS_NOTARIZE:-}" == 1 ]]; then
    "${SCRIPT_DIR}/sign/notarize-dmg.sh" "${src}"
  fi
  # last line: "ok plist=<ver> service_sha=<16hex>"
  PUBLISH_EXTRA=" $(printf '%s\n' "${out}" | tail -n1 | sed 's/^ok //')"
  publish "${src}" "fracture-${VERSION}-macos-${ARCH}.dmg"
}

publish_windows() {
  local msi installer_dir
  msi="$(find_one "$(source_pattern windows "${BUNDLE_VERSION}")")"
  if [[ "${FRACTURE_DESKTOP_PACKAGES:-}" == all ]]; then
    installer_dir="$(mktemp -d)"
    # Use relative paths to avoid MSYS translating a makensis define as a path.
    (
      trap 'rm -rf -- "$installer_dir"' EXIT
      cp "$msi" "$installer_dir/input.msi"
      cp "${SCRIPT_DIR}/installer/windows.nsi" "$installer_dir/installer.nsi"
      cp "${REPO_ROOT}/apps/fracture-multiplatform/icons/icon.ico" "$installer_dir/application.ico"
      cd "$installer_dir"
      makensis -DAPP_ICON=application.ico -DINPUT_MSI=input.msi -DOUTPUT_EXE=setup.exe installer.nsi
      publish "$installer_dir/setup.exe" "fracture-${VERSION}-windows-${ARCH}.exe"
    )
  fi
  publish "$msi" "fracture-${VERSION}-windows-${ARCH}.msi"
}

case "${PLATFORM}" in
  macos)
    publish_macos
    ;;
  windows)
    publish_windows
    ;;
  linux)
    # Debian arch naming: x64 -> amd64.
    deb_arch="${ARCH/x64/amd64}"
    publish "$(find_one "$(source_pattern linux "${BUNDLE_VERSION}")")" "fracture-${VERSION}-linux-${deb_arch}.deb"
    if [[ "${FRACTURE_DESKTOP_PACKAGES:-}" == all ]]; then
      publish "$(find_one "$(source_pattern rpm "${BUNDLE_VERSION}")")" "fracture-${VERSION}-linux-${deb_arch}.rpm"
      publish "$(find_one "$(source_pattern appimage "${BUNDLE_VERSION}")")" "fracture-${VERSION}-linux-${deb_arch}.AppImage"
    fi
    ;;
  android)
    publish "$(find_android_apk)" "fracture-${VERSION}-android-${ARCH}.apk"

    AAB_SRC="$(find_android_aab || true)"
    if [[ -n "${AAB_SRC}" ]]; then
      publish "${AAB_SRC}" "fracture-${VERSION}-android-${ARCH}.aab"
    fi
    ;;
  *)
    echo "error: unknown platform ${PLATFORM}" >&2
    exit 1
    ;;
esac
