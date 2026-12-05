#!/usr/bin/env bash
# Copies Tauri bundle outputs into target/release/dist and target/release/dist-local as
# fracture-<ver>-<platform>-<arch>.<ext>. Desktop source bundles must carry the version.
# Android source bundles must match the requested release flavor.
# macOS DMGs are mounted read-only and verified (scripts/release/verify/dmg.sh) before publishing.
# Usage: package-artifacts.sh <platform> <arch> [version] | --self-test
#   FRACTURE_DESKTOP_PACKAGES=all also requires the Windows EXE and Linux RPM/AppImage.
#   FRACTURE_MACOS_NOTARIZE=1 requires Developer ID signatures and notarizes the DMG before copying.
#   platform: macos | windows | linux | android
#   arch: arm64 | armv7 | x64 | x86_64 | amd64 | x86 | universal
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
  self_test_android || t=1
  [[ $t -eq 0 ]] && echo "self-test ok"
  return $t
}

self_test_android() (
  local version=1.0.6
  scratch="$(mktemp -d)" || return 1
  trap 'rm -rf -- "${scratch}"' EXIT
  cd "${scratch}" || return 1
  local outputs=apps/fracture-multiplatform/gen/android/app/build/outputs
  local package_script=scripts/release/package-artifacts.sh
  local dist=target/release/dist
  mkdir -p scripts/release/stage "${outputs}/apk" "${outputs}/bundle"
  cp "${SCRIPT_DIR}/package-artifacts.sh" "${package_script}"
  cp "${SCRIPT_DIR}/stage/stamp.sh" scripts/release/stage/
  printf '[workspace.package]\nversion = "%s"\n' "${version}" >Cargo.toml

  printf 'APK arm64\n' >"${outputs}/apk/app-arm64-release.apk"
  printf 'APK arm64 unsigned\n' >"${outputs}/apk/app-arm64-release-unsigned.apk"
  printf 'APK armv7\n' >"${outputs}/apk/app-arm-release-unsigned.apk"
  printf 'AAB universal\n' >"${outputs}/bundle/app-universal-release.aab"
  printf 'AAB other ABI\n' >"${outputs}/bundle/app-x86-release.aab"
  touch -t 200001010000 "${outputs}/apk/app-arm64-release.apk" \
    "${outputs}/apk/app-arm-release-unsigned.apk" \
    "${outputs}/bundle/app-universal-release.aab"

  check_package() {
    local arch="$1" source="$2" suffix="$3"
    bash "${package_script}" android "${arch}" "${version}" >/dev/null || return 1
    cmp "${outputs}/${source}" "${dist}/fracture-${version}-android-${suffix}"
  }
  check_package arm64 apk/app-arm64-release.apk arm64.apk || return 1
  check_package armv7 apk/app-arm-release-unsigned.apk armv7.apk || return 1
  rm "${dist}/fracture-${version}-android-armv7.apk"
  check_package arm apk/app-arm-release-unsigned.apk armv7.apk || return 1
  check_package universal bundle/app-universal-release.aab universal.aab || return 1
  if [[ -e "${dist}/fracture-${version}-android-universal.apk" ||
        -e "${dist}/fracture-${version}-android-arm64.aab" ||
        -e "${dist}/fracture-${version}-android-armv7.aab" ]]; then
    echo 'FAIL Android packaging accepted an artifact of the wrong flavor' >&2
    return 1
  fi

  printf 'APK universal\n' >"${outputs}/apk/app-universal-release.apk"
  rm "${dist}/fracture-${version}-android-universal.aab"
  check_package universal apk/app-universal-release.apk universal.apk || return 1
  cmp "${outputs}/bundle/app-universal-release.aab" "${dist}/fracture-${version}-android-universal.aab" || return 1

  rm "${outputs}/bundle/app-universal-release.aab" "${dist}/fracture-${version}-android-universal.aab"
  check_package universal apk/app-universal-release.apk universal.apk || return 1
  if [[ -e "${dist}/fracture-${version}-android-universal.aab" ]]; then
    echo 'FAIL Android packaging accepted an AAB of the wrong flavor' >&2
    return 1
  fi
  if bash "${package_script}" android x64 "${version}" >/dev/null 2>&1; then
    echo 'FAIL Android packaging succeeded without an artifact of the requested flavor' >&2
    return 1
  fi
)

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

# Newest file under the given Android output roots matching the find arguments.
newest_android_artifact() {
  local roots="$1"
  shift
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
  done < <("${roots}")
  printf '%s' "${best}"
}

find_android_apk() {
  local pattern="*$1*release*.apk"
  local best
  best="$(newest_android_artifact android_apk_roots -name "${pattern}" ! -name '*-unsigned.apk')"
  if [[ -n "${best}" ]]; then
    printf '%s' "${best}"
  else
    newest_android_artifact android_apk_roots -name "${pattern}"
  fi
}

find_android_aab() {
  newest_android_artifact android_aab_roots -name "*$1*release*.aab"
}

publish_android() {
  local arch="${ARCH}" flavor apk aab
  case "${arch}" in
    arm | armv7) arch=armv7; flavor=arm- ;;
    x64) flavor=x86_64 ;;
    x86 | i686) flavor=x86- ;;
    arm64 | universal) flavor="${arch}" ;;
    *) echo "error: unsupported Android artifact arch ${arch}" >&2; return 1 ;;
  esac

  apk="$(find_android_apk "${flavor}")"
  aab="$(find_android_aab "${flavor}")"
  if [[ -z "${apk}" && -z "${aab}" ]]; then
    echo "error: no release APK or AAB for Android ${arch} under known Android output roots" >&2
    return 1
  fi
  if [[ -n "${apk}" ]]; then
    publish "${apk}" "fracture-${VERSION}-android-${arch}.apk"
  fi
  if [[ -n "${aab}" ]]; then
    publish "${aab}" "fracture-${VERSION}-android-${arch}.aab"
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
    publish_android
    ;;
  *)
    echo "error: unknown platform ${PLATFORM}" >&2
    exit 1
    ;;
esac
