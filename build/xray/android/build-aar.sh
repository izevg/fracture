#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
PINNED_FILE="${SCRIPT_DIR}/../pins/libxray.txt"
XRAY_SRC_DIR="${REPO_ROOT}/third_party/xray-core"
SRC_DIR="${REPO_ROOT}/third_party/libXray"
WORK_DIR="${REPO_ROOT}/target/xray/android/libXray-src"
RELAY_BIND_SRC="${REPO_ROOT}/build/relay/android"
RELAY_BIND_WORK="${REPO_ROOT}/target/xray/android/relay-bind"
ARTIFACT_ROOT="${REPO_ROOT}/target/xray/android"
OUT_AAR="${ARTIFACT_ROOT}/libXray.aar"
APP_LIBS_DIR="${REPO_ROOT}/apps/fracture-multiplatform/gen/android/app/libs"
APP_AAR="${APP_LIBS_DIR}/libXray.aar"
MANIFEST="${ARTIFACT_ROOT}/manifest.json"

MODE="${FRACTURE_ANDROID_AAR_MODE:-relay}"
for arg in "$@"; do
  case "${arg}" in
    --direct) MODE="direct" ;;
    --relay) MODE="relay" ;;
    *)
      echo "usage: $0 [--relay|--direct]" >&2
      exit 2
      ;;
  esac
done

if [[ "${MODE}" == "relay" ]] && [[ ! -f "${RELAY_BIND_SRC}/bind.go" ]]; then
  MODE="direct"
fi

if [[ ! -f "${PINNED_FILE}" ]]; then
  echo "error: missing ${PINNED_FILE}" >&2
  exit 1
fi

PINNED_TAG="$(tr -d '[:space:]' < "${PINNED_FILE}")"
if [[ -z "${PINNED_TAG}" ]]; then
  echo "error: pinned libXray version is empty" >&2
  exit 1
fi

if [[ ! -f "${SRC_DIR}/build/main.py" ]]; then
  echo "error: libXray source missing at ${SRC_DIR}; run git submodule update --init --recursive" >&2
  exit 1
fi

# `.git` is a directory (clone) or a gitlink file (submodule); see build/xray/generate-manifest.sh.
if [[ ! -e "${SRC_DIR}/.git" ]]; then
  echo "error: ${SRC_DIR} is not a git checkout" >&2
  exit 1
fi

PINNED_COMMIT="$(git -C "${SRC_DIR}" rev-parse "${PINNED_TAG}^{commit}")"
CHECKOUT_COMMIT="$(git -C "${SRC_DIR}" rev-parse HEAD)"
if [[ "${CHECKOUT_COMMIT}" != "${PINNED_COMMIT}" ]]; then
  echo "error: libXray checkout mismatch; expected ${PINNED_TAG} (${PINNED_COMMIT}), got ${CHECKOUT_COMMIT}" >&2
  exit 1
fi

if git -C "${REPO_ROOT}" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  for sub_rel in third_party/libXray third_party/xray-core; do
    gitlink="$(git -C "${REPO_ROOT}" ls-tree HEAD "${sub_rel}" 2>/dev/null | awk '{print $3}')"
    actual="$(git -C "${REPO_ROOT}/${sub_rel}" rev-parse HEAD)"
    if [[ -n "${gitlink}" && "${gitlink}" != "${actual}" ]]; then
      echo "error: ${sub_rel} gitlink ${gitlink} != checkout ${actual}" >&2
      exit 1
    fi
  done
fi

# shellcheck source=../ensure-source.sh
source "${SCRIPT_DIR}/../ensure-source.sh"
require_pinned_go || exit 1

if [[ ! -f "${XRAY_SRC_DIR}/main/main.go" ]]; then
  echo "error: xray-core source missing at ${XRAY_SRC_DIR}; run git submodule update --init --recursive" >&2
  exit 1
fi
XRAY_CORE_COMMIT="$(git -C "${XRAY_SRC_DIR}" rev-parse HEAD)"
XRAY_CORE_TAG="$(tr -d '[:space:]' < "${REPO_ROOT}/build/xray/pins/xray.txt")"

GOPATH_BIN="$(go env GOPATH)/bin"
export PATH="${GOPATH_BIN}:${PATH}"

# Resolve Android SDK & NDK (prefer pinned 27.2.12479018).
if [[ -z "${ANDROID_HOME:-}" ]]; then
  if [[ -d "${HOME}/Library/Android/sdk" ]]; then
    export ANDROID_HOME="${HOME}/Library/Android/sdk"
  elif [[ -d "/opt/homebrew/share/android-commandlinetools" ]]; then
    export ANDROID_HOME="/opt/homebrew/share/android-commandlinetools"
  fi
fi
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-}}"

if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
  for candidate in \
    "${ANDROID_HOME:-}/ndk/27.2.12479018" \
    "/opt/homebrew/share/android-commandlinetools/ndk/27.2.12479018"; do
    if [[ -d "${candidate}" ]]; then
      export ANDROID_NDK_HOME="${candidate}"
      break
    fi
  done
fi
if [[ -z "${ANDROID_NDK_HOME:-}" && -n "${ANDROID_HOME:-}" && -d "${ANDROID_HOME}/ndk" ]]; then
  latest_ndk="$(
    for candidate in "${ANDROID_HOME}/ndk/"*; do
      if [[ -d "${candidate}" ]]; then
        printf '%s\n' "${candidate##*/}"
      fi
    done | sort -V | tail -n1
  )"
  if [[ -n "${latest_ndk}" ]]; then
    export ANDROID_NDK_HOME="${ANDROID_HOME}/ndk/${latest_ndk}"
  fi
fi
if [[ -n "${ANDROID_NDK_HOME:-}" ]]; then
  export ANDROID_NDK_ROOT="${ANDROID_NDK_HOME}"
fi

# Resolve a non-shim python3 binary first when available (avoids mise/pyenv shim recursion).
PYTHON3_BIN=""
for py_candidate in /opt/homebrew/bin/python3 /usr/local/bin/python3 /usr/bin/python3; do
  if [[ -x "${py_candidate}" ]]; then
    PYTHON3_BIN="${py_candidate}"
    break
  fi
done
if [[ -z "${PYTHON3_BIN}" ]]; then
  PYTHON3_BIN="$(command -v python3)"
fi

mkdir -p "${ARTIFACT_ROOT}" "${APP_LIBS_DIR}"

"${PYTHON3_BIN}" - "${SRC_DIR}" "${WORK_DIR}" <<'PY'
import shutil
import sys
from pathlib import Path

src = Path(sys.argv[1])
dst = Path(sys.argv[2])

if dst.exists():
    shutil.rmtree(dst)

ignore = shutil.ignore_patterns(
    ".git",
    "__pycache__",
    "LibXray.xcframework",
    "libXray.aar",
    "libXray-sources.jar",
    "libXray-source.jar",
)
shutil.copytree(src, dst, ignore=ignore)
PY

TURNABLE_COMMIT=""
WHITELIST_BYPASS_COMMIT=""
RELAY_INCLUDED="false"

MOBILE_PIN="$(tr -d '[:space:]' < "${REPO_ROOT}/build/relay/pins/mobile.txt")"

mobile_tool_version() {
  local tool_bin
  tool_bin="$(command -v "$1")" || return 0
  go version -m "${tool_bin}" | awk '$1=="mod" && $2=="golang.org/x/mobile" {print $3; exit}'
}

if [[ "$(mobile_tool_version gomobile)" != "${MOBILE_PIN}" ||
      "$(mobile_tool_version gobind)" != "${MOBILE_PIN}" ]]; then
  MOBILE_TOOL_DIR="${ARTIFACT_ROOT}/mobile-tools"
  mkdir -p "${MOBILE_TOOL_DIR}"
  export PATH="${MOBILE_TOOL_DIR}:${PATH}"
  for tool in gomobile gobind; do
    if [[ "$(mobile_tool_version "${tool}")" != "${MOBILE_PIN}" ]]; then
      GOBIN="${MOBILE_TOOL_DIR}" go install "golang.org/x/mobile/cmd/${tool}@${MOBILE_PIN}"
    fi
  done
fi

for tool in gomobile gobind; do
  tool_ver="$(mobile_tool_version "${tool}")"
  if [[ "${tool_ver}" != "${MOBILE_PIN}" ]]; then
    echo "error: ${tool} version mismatch: expected ${MOBILE_PIN}, got ${tool_ver:-unknown}" >&2
    exit 1
  fi
done

if [[ -z "${ANDROID_NDK_HOME:-}" || ! -d "${ANDROID_NDK_HOME}" ]]; then
  echo "error: ANDROID_NDK_HOME is not set or missing" >&2
  exit 1
fi

if [[ "${MODE}" == "direct" ]]; then
  echo "building direct libXray ${PINNED_TAG} for Android (xray-core ${XRAY_CORE_TAG} @ ${XRAY_CORE_COMMIT}) -> ${OUT_AAR}"
  STOCK_BIND_WORK="${ARTIFACT_ROOT}/stock-bind"
  rm -rf "${STOCK_BIND_WORK}"
  mkdir -p "${STOCK_BIND_WORK}"
  cp "${WORK_DIR}/go.sum" "${STOCK_BIND_WORK}/go.sum"
  cat > "${STOCK_BIND_WORK}/bind.go" <<'GO'
package androidbind

import (
	_ "github.com/xtls/libxray"
	_ "golang.org/x/mobile/bind"
)
GO
  (
    # The upstream Python builder recreates go.mod and installs gomobile@latest.
    # Bind from a pinned module so its Xray replacement survives dependency resolution.
    cd "${STOCK_BIND_WORK}"
    go mod init fracture.local/stock-android-bind
    go mod edit \
      -go="$(tr -d '[:space:]' < "${REPO_ROOT}/build/xray/pins/go.txt")" \
      -require "github.com/xtls/libxray@v0.0.0" \
      -require "golang.org/x/mobile@${MOBILE_PIN}" \
      -replace "github.com/xtls/libxray=${WORK_DIR}" \
      -replace "github.com/xtls/xray-core=${XRAY_SRC_DIR}"
    go mod tidy
    resolved_libxray="$(go list -m -f '{{if .Replace}}{{.Replace.Dir}}{{end}}' github.com/xtls/libxray)"
    resolved_xray="$(go list -m -f '{{if .Replace}}{{.Replace.Dir}}{{end}}' github.com/xtls/xray-core)"
    resolved_mobile="$(go list -m -f '{{.Version}}' golang.org/x/mobile)"
    if [[ "${resolved_libxray}" != "${WORK_DIR}" || "${resolved_xray}" != "${XRAY_SRC_DIR}" ||
          "${resolved_mobile}" != "${MOBILE_PIN}" ]]; then
      echo "error: direct AAR module graph does not match the libXray, Xray-core and mobile pins" >&2
      exit 1
    fi
    gomobile bind -v \
      -target android \
      -androidapi 21 \
      -ldflags="-s -w -extldflags=-Wl,-z,max-page-size=16384" \
      -o "${STOCK_BIND_WORK}/libXray.aar" \
      github.com/xtls/libxray
  )
  BUILT_AAR="${STOCK_BIND_WORK}/libXray.aar"
else
  RELAY_INCLUDED="true"
  "${REPO_ROOT}/build/relay/ensure-upstream.sh"
  TURNABLE_COMMIT="$(tr -d '[:space:]' < "${REPO_ROOT}/build/relay/pins/turnable.txt")"
  WHITELIST_BYPASS_COMMIT="$(tr -d '[:space:]' < "${REPO_ROOT}/build/relay/pins/whitelist-bypass.txt")"
  rm -rf "${RELAY_BIND_WORK}"
  mkdir -p "${RELAY_BIND_WORK}"
  cp -f "${RELAY_BIND_SRC}/go.mod" "${RELAY_BIND_SRC}/bind.go" "${RELAY_BIND_WORK}/"
  if [[ -f "${RELAY_BIND_SRC}/go.sum" ]]; then
    cp -f "${RELAY_BIND_SRC}/go.sum" "${RELAY_BIND_WORK}/"
  else
    # Seed checksums from checked-in module go.sums so offline/restricted sumdb lookups succeed.
    cat "${REPO_ROOT}/adapters/relay/go.sum" "${WORK_DIR}/go.sum" "${XRAY_SRC_DIR}/go.sum" 2>/dev/null \
      | awk 'NF>=3 && !seen[$1,$2,$3]++ {print $1, $2, $3}' > "${RELAY_BIND_WORK}/go.sum" || true
  fi
  GOMODCACHE_DIR="$(go env GOMODCACHE)"
  if [[ -d "${GOMODCACHE_DIR}/cache/download" ]] && [[ -z "${FRACTURE_KEEP_GOPROXY:-}" ]]; then
    export GOPROXY="file://${GOMODCACHE_DIR}/cache/download,${GOPROXY:-https://proxy.golang.org,direct}"
  fi

  echo "building combined libXray + relay/mobile AAR (${PINNED_TAG}, mobile ${MOBILE_PIN}) -> ${OUT_AAR}"
  (
    cd "${WORK_DIR}"
    go mod edit -replace "github.com/xtls/xray-core=${XRAY_SRC_DIR}"

    cd "${RELAY_BIND_WORK}"
    go mod edit \
      -replace "github.com/xtls/libxray=${WORK_DIR}" \
      -replace "github.com/xtls/xray-core=${XRAY_SRC_DIR}" \
      -replace "fracture.local/relay=${REPO_ROOT}/adapters/relay" \
      -replace "github.com/theairblow/turnable=${REPO_ROOT}/target/relay/upstream/turnable" \
      -replace "whitelist-bypass=${REPO_ROOT}/target/relay/upstream/whitelist-bypass" \
      -replace "github.com/wlynxg/anet=github.com/BieHDC/anet@v0.0.6-0.20241226223613-d47f8b766b3c"

    go mod tidy

    "${PYTHON3_BIN}" - "${WORK_DIR}" "${XRAY_SRC_DIR}" "${REPO_ROOT}/adapters/relay" "${MOBILE_PIN}" <<'PY'
import json
import subprocess
import sys
from pathlib import Path

want_libxray = str(Path(sys.argv[1]).resolve())
want_xray = str(Path(sys.argv[2]).resolve())
want_relay = str(Path(sys.argv[3]).resolve())
want_mobile = sys.argv[4]

def mod_info(path: str) -> dict:
    out = subprocess.check_output(["go", "list", "-m", "-json", path], text=True)
    return json.loads(out)

for mod_path, want_dir in [
    ("github.com/xtls/libxray", want_libxray),
    ("github.com/xtls/xray-core", want_xray),
    ("fracture.local/relay", want_relay),
]:
    info = mod_info(mod_path)
    rep = info.get("Replace") or {}
    got_dir = str(Path(rep.get("Dir", "")).resolve()) if rep.get("Dir") else ""
    if got_dir != want_dir:
        raise SystemExit(f"error: {mod_path} Replace.Dir={got_dir!r} != {want_dir!r}")

mobile_info = mod_info("golang.org/x/mobile")
if mobile_info.get("Version") != want_mobile:
    raise SystemExit(f"error: golang.org/x/mobile={mobile_info.get('Version')!r} != {want_mobile!r}")
print("module graph verification OK")
PY

    gomobile bind -v \
      -target android \
      -androidapi 28 \
      -ldflags="-s -w -extldflags=-Wl,-z,max-page-size=16384" \
      -o "${RELAY_BIND_WORK}/libXray.aar" \
      github.com/xtls/libxray \
      fracture.local/relay/mobile
  )
  BUILT_AAR="${RELAY_BIND_WORK}/libXray.aar"
fi

if [[ ! -f "${BUILT_AAR}" ]]; then
  echo "error: build did not produce ${BUILT_AAR}" >&2
  exit 1
fi

# Verify Java classes, JNI ABIs, and 16 KiB ELF alignment for both modes.
VERIFY_DIR="${ARTIFACT_ROOT}/verify-aar"
rm -rf "${VERIFY_DIR}"
mkdir -p "${VERIFY_DIR}"
unzip -q "${BUILT_AAR}" -d "${VERIFY_DIR}"

for abi in arm64-v8a armeabi-v7a x86 x86_64; do
  so_path="${VERIFY_DIR}/jni/${abi}/libgojni.so"
  if [[ ! -f "${so_path}" ]]; then
    echo "error: missing ${so_path} in ${MODE} AAR" >&2
    exit 1
  fi
done

READELF_BIN="$(find "${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt" -name llvm-readelf -print -quit)"
if [[ ! -x "${READELF_BIN}" ]]; then
  echo "error: llvm-readelf is missing from the Android NDK" >&2
  exit 1
fi
"${PYTHON3_BIN}" - "${READELF_BIN}" "${VERIFY_DIR}/jni" <<'PY'
import subprocess
import sys
from pathlib import Path

readelf = sys.argv[1]
jni_dir = Path(sys.argv[2])
for so in sorted(jni_dir.glob("*/libgojni.so")):
    out = subprocess.check_output([readelf, "-lW", str(so)], text=True)
    loads = [line for line in out.splitlines() if line.strip().startswith("LOAD")]
    if not loads:
        raise SystemExit(f"error: no LOAD segments in {so}")
    for line in loads:
        align_tok = line.split()[-1]
        align = int(align_tok, 16) if align_tok.startswith("0x") else int(align_tok)
        if align < 16384:
            raise SystemExit(f"error: {so} LOAD alignment {align_tok} < 0x4000 (16 KiB)")
print("ELF 16 KiB alignment verification OK for all ABIs")
PY

if ! command -v javap >/dev/null 2>&1; then
  echo "error: javap is required to verify the AAR Java API" >&2
  exit 1
fi

CLASSES_JAR="${VERIFY_DIR}/classes.jar"
if [[ ! -f "${CLASSES_JAR}" ]]; then
  echo "error: missing classes.jar in ${BUILT_AAR}" >&2
  exit 1
fi
LIBXRAY_SIGS="$(javap -cp "${CLASSES_JAR}" libXray.LibXray)"
for needle in "setTunFd" "runXrayFromJSON" "stopXray" "registerDialerController" "registerListenerController"; do
  grep -q "${needle}" <<<"${LIBXRAY_SIGS}" || { echo "error: missing libXray.LibXray.${needle}" >&2; exit 1; }
done
if [[ "${MODE}" == "relay" ]]; then
  MOBILE_SIGS="$(javap -cp "${CLASSES_JAR}" mobile.Mobile)"
  HOOKS_SIGS="$(javap -cp "${CLASSES_JAR}" mobile.NetworkHooks)"
  EVENTS_SIGS="$(javap -cp "${CLASSES_JAR}" mobile.Events)"
  for needle in "prepare" "stop"; do
    grep -q "${needle}" <<<"${MOBILE_SIGS}" || { echo "error: missing mobile.Mobile.${needle}" >&2; exit 1; }
  done
  for needle in "protectAndBind" "resolve"; do
    grep -q "${needle}" <<<"${HOOKS_SIGS}" || { echo "error: missing mobile.NetworkHooks.${needle}" >&2; exit 1; }
  done
  grep -q "onEvent" <<<"${EVENTS_SIGS}" || { echo "error: missing mobile.Events.onEvent" >&2; exit 1; }
  echo "Java signature verification OK (libXray.LibXray + mobile.Mobile)"
else
  if javap -cp "${CLASSES_JAR}" mobile.Mobile >/dev/null 2>&1; then
    echo "error: direct AAR contains mobile.Mobile" >&2
    exit 1
  fi
  echo "Java signature verification OK (libXray.LibXray)"
fi

cp -f "${BUILT_AAR}" "${OUT_AAR}"
cp -f "${OUT_AAR}" "${APP_AAR}"

SOURCE_COMMIT="$(git -C "${SRC_DIR}" rev-parse HEAD)"
GO_VERSION="$(go version | awk '{print $3}')"
GOMOBILE_VERSION="$(
  go version -m "$(command -v gomobile)" 2>/dev/null | awk '$1=="mod" && $2=="golang.org/x/mobile" {print $3; exit}' || true
)"

"${PYTHON3_BIN}" - "${REPO_ROOT}" "${OUT_AAR}" "${APP_AAR}" "${MANIFEST}" "${PINNED_TAG}" "${SOURCE_COMMIT}" "${GO_VERSION}" "${GOMOBILE_VERSION}" "${XRAY_CORE_TAG}" "${XRAY_CORE_COMMIT}" "${RELAY_INCLUDED}" "${TURNABLE_COMMIT}" "${WHITELIST_BYPASS_COMMIT}" <<'PY'
import hashlib
import json
import sys
import zipfile
from pathlib import Path

repo_root = Path(sys.argv[1])
out_aar = Path(sys.argv[2])
app_aar = Path(sys.argv[3])
manifest_path = Path(sys.argv[4])
source_tag = sys.argv[5]
source_commit = sys.argv[6]
go_version = sys.argv[7]
gomobile_version = sys.argv[8]
xray_core_tag = sys.argv[9]
xray_core_commit = sys.argv[10]
relay_included = sys.argv[11] == "true"
turnable_commit = sys.argv[12]
wb_commit = sys.argv[13]

abis = set()
with zipfile.ZipFile(out_aar, "r") as zf:
    for name in zf.namelist():
        if name.startswith("jni/") and name.endswith("/libgojni.so"):
            parts = name.split("/")
            if len(parts) >= 3:
                abis.add(parts[1])

data = out_aar.read_bytes()
entry = {
    "kind": "android-aar",
    "platform": "android",
    "arch": "universal",
    "abis": sorted(abis),
    "path": str(out_aar.relative_to(repo_root)).replace("\\", "/"),
    "app_libs_path": str(app_aar.relative_to(repo_root)).replace("\\", "/"),
    "sha256": hashlib.sha256(data).hexdigest(),
    "size_bytes": len(data),
    "go_version": go_version,
    "gomobile_version": gomobile_version,
    "source_repo": "https://github.com/XTLS/libXray.git",
    "source_tag": source_tag,
    "source_commit": source_commit,
    "xray_core_tag": xray_core_tag,
    "xray_core_commit": xray_core_commit,
    "relay_included": relay_included,
}
if relay_included:
    entry["turnable_commit"] = turnable_commit
    entry["whitelist_bypass_commit"] = wb_commit

manifest_path.write_text(json.dumps({"entries": [entry]}, indent=2) + "\n", encoding="utf-8")
print(f"wrote {manifest_path}")
PY

echo "built ${OUT_AAR}"
echo "copied ${APP_AAR}"
