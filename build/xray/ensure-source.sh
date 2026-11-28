#!/usr/bin/env bash
# Pinned-toolchain helpers for the Xray build pipeline.
#   Executed: ./build/xray/ensure-source.sh  -> ensure third_party/xray-core is checked out at pins/xray.txt
#   Sourced:  source build/xray/ensure-source.sh && require_pinned_go   (fail fast on a missing/old Go)
set -euo pipefail

_XRAY_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_XRAY_REPO_ROOT="$(cd "${_XRAY_DIR}/../.." && pwd)"
_XRAY_PINS="${_XRAY_DIR}/pins"

# Go must be >= build/xray/pins/go.txt (max of xray-core and libXray go.mod `go` directives).
require_pinned_go() {
  local pinned_file="${_XRAY_PINS}/go.txt" want have
  if [[ ! -f "${pinned_file}" ]]; then
    echo "error: missing ${pinned_file}" >&2
    return 1
  fi
  want="$(tr -d '[:space:]' < "${pinned_file}")"
  if ! command -v go >/dev/null 2>&1; then
    echo "error: go not found on PATH; need >= go${want}" >&2
    return 1
  fi
  have="$(go version | awk '{print $3}' | sed 's/^go//')"
  if [[ -z "${want}" || -z "${have}" ]]; then
    echo "error: cannot determine Go versions (pinned='${want}', installed='${have}')" >&2
    return 1
  fi

  # Compare numeric dotted versions; missing components are 0 (1.26 == 1.26.0).
  local IFS=.
  local -a w h
  read -r -a w <<< "${want}"
  read -r -a h <<< "${have%%[!0-9.]*}"
  local i wi hi
  for i in 0 1 2; do
    wi="${w[i]:-0}"
    hi="${h[i]:-0}"
    if (( 10#${hi} > 10#${wi} )); then return 0; fi
    if (( 10#${hi} < 10#${wi} )); then
      echo "error: Go toolchain too old: need >= go${want}, got go${have}" >&2
      return 1
    fi
  done
  return 0
}

ensure_xray_source() {
  local pinned_file="${_XRAY_PINS}/xray.txt"
  local src_dir="${_XRAY_REPO_ROOT}/third_party/xray-core"
  local main_go="${src_dir}/main/main.go" tag

  if [[ ! -f "${pinned_file}" ]]; then
    echo "error: missing ${pinned_file}" >&2
    return 1
  fi
  tag="$(tr -d '[:space:]' < "${pinned_file}")"
  if [[ -z "${tag}" ]]; then
    echo "error: pinned version is empty" >&2
    return 1
  fi

  if [[ -f "${main_go}" ]]; then
    echo "xray-core source present at ${src_dir} (${tag})"
    return 0
  fi

  mkdir -p "${_XRAY_REPO_ROOT}/third_party"

  if [[ -e "${src_dir}/.git" ]]; then
    echo "fetching tag ${tag} into existing checkout..."
    git -C "${src_dir}" fetch --depth 1 origin "refs/tags/${tag}:refs/tags/${tag}" 2>/dev/null || \
      git -C "${src_dir}" fetch --depth 1 origin "${tag}"
    git -C "${src_dir}" checkout --detach "${tag}"
  else
    echo "shallow clone Xray-core ${tag} -> ${src_dir}"
    git clone --depth 1 --branch "${tag}" https://github.com/XTLS/Xray-core.git "${src_dir}"
  fi

  if [[ ! -f "${main_go}" ]]; then
    echo "error: expected ${main_go} after checkout" >&2
    return 1
  fi

  echo "xray-core source ready at ${src_dir} (${tag})"
}

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  ensure_xray_source
fi
