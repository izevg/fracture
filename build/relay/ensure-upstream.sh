#!/usr/bin/env bash
# Ensures pinned upstream relay sources are checked out and patched under target/relay/upstream/.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
PINS_DIR="${SCRIPT_DIR}/pins"
PATCHES_DIR="${SCRIPT_DIR}/patches"
UPSTREAM_ROOT="${REPO_ROOT}/target/relay/upstream"

# shellcheck source=build/xray/ensure-source.sh
source "${REPO_ROOT}/build/xray/ensure-source.sh"
require_pinned_go

sync_upstream() {
  local name="$1"
  local url="$2"
  local pin_file="$3"
  local patch_file="$4"
  local dest_dir="${UPSTREAM_ROOT}/${name}"
  local ref_dir="${REPO_ROOT}/target/upstream/${name}"
  local -a checkout_repo=(git -C "${dest_dir}" --git-dir="${dest_dir}/.git" --work-tree="${dest_dir}")

  if [[ ! -f "${pin_file}" ]]; then
    echo "error: missing pin file ${pin_file}" >&2
    exit 1
  fi
  local commit
  commit="$(tr -d '[:space:]' < "${pin_file}")"
  if [[ -z "${commit}" ]]; then
    echo "error: empty pin in ${pin_file}" >&2
    exit 1
  fi

  mkdir -p "${UPSTREAM_ROOT}"

  # A restored cache can contain an incomplete .git directory. Scope every
  # operation to this checkout so Git cannot discover the enclosing repository.
  if ! "${checkout_repo[@]}" rev-parse --git-dir >/dev/null 2>&1; then
    if [[ ! -e "${dest_dir}" && -e "${ref_dir}/.git" ]] &&
      git --git-dir="${ref_dir}/.git" cat-file -e "${commit}^{commit}" 2>/dev/null; then
      git clone --local --no-checkout "${ref_dir}" "${dest_dir}" >/dev/null
    else
      git init -q "${dest_dir}"
    fi
  fi

  if ! "${checkout_repo[@]}" cat-file -e "${commit}^{commit}" 2>/dev/null; then
    echo "fetching relay upstream ${name} @ ${commit}"
    "${checkout_repo[@]}" fetch --depth 1 "${url}" "${commit}"
  fi

  "${checkout_repo[@]}" checkout -f --detach "${commit}" >/dev/null 2>&1
  "${checkout_repo[@]}" clean -fdx >/dev/null 2>&1

  local head_commit
  head_commit="$("${checkout_repo[@]}" rev-parse HEAD)"
  if [[ "${head_commit}" != "${commit}" ]]; then
    echo "error: ${name} commit mismatch: expected ${commit}, got ${head_commit}" >&2
    exit 1
  fi

  if [[ -f "${patch_file}" ]] && [[ -s "${patch_file}" ]]; then
    "${checkout_repo[@]}" apply --check "${patch_file}"
    "${checkout_repo[@]}" apply "${patch_file}"
  fi

  echo "relay upstream OK: ${name} @ ${commit}"
}

sync_upstream \
  "turnable" \
  "https://github.com/TheAirBlow/Turnable.git" \
  "${PINS_DIR}/turnable.txt" \
  "${PATCHES_DIR}/turnable-v0.8.7.patch"

sync_upstream \
  "whitelist-bypass" \
  "https://github.com/kulikov0/whitelist-bypass.git" \
  "${PINS_DIR}/whitelist-bypass.txt" \
  "${PATCHES_DIR}/whitelist-bypass-v0.5.2.patch"
