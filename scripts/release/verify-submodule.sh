#!/usr/bin/env bash
# Verifies Xray-related submodules are pinned to their declared source tags.
# In a full git repo, also checks each submodule gitlink matches the pinned commit.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

# Shallow, tag-less submodules (actions/checkout) lack the pinned tag: fetch just that tag.
resolve_pinned_commit() {
  local dir="$1" tag="$2" commit
  if commit="$(git -C "${dir}" rev-parse --verify --quiet "refs/tags/${tag}^{commit}")"; then
    echo "${commit}"
    return 0
  fi
  git -C "${dir}" fetch --quiet --depth=1 origin "refs/tags/${tag}:refs/tags/${tag}" >&2 || return 1
  git -C "${dir}" rev-parse --verify --quiet "refs/tags/${tag}^{commit}"
}

verify_submodule() {
  local name="$1"
  local pinned_file="$2"
  local src_dir="$3"
  local sentinel_file="$4"
  local add_hint="$5"

  if [[ ! -f "${pinned_file}" ]]; then
    echo "error: missing ${pinned_file}" >&2
    exit 1
  fi

  local pinned_tag
  pinned_tag="$(tr -d '[:space:]' < "${pinned_file}")"
  if [[ -z "${pinned_tag}" ]]; then
    echo "error: ${name} pinned version is empty" >&2
    exit 1
  fi

  if [[ ! -f "${src_dir}/${sentinel_file}" ]]; then
    echo "error: ${name} source missing at ${src_dir}; run git submodule update --init --recursive" >&2
    exit 1
  fi

  # `.git` is a directory (clone) or a gitlink file (submodule); see build/xray/generate-manifest.sh.
  if [[ ! -e "${src_dir}/.git" ]]; then
    echo "error: ${src_dir} is not a git checkout" >&2
    exit 1
  fi

  local pinned_commit checkout_commit
  if ! pinned_commit="$(resolve_pinned_commit "${src_dir}" "${pinned_tag}")"; then
    echo "error: cannot resolve pinned tag ${pinned_tag} in ${src_dir} (offline or tag missing)" >&2
    exit 1
  fi
  checkout_commit="$(git -C "${src_dir}" rev-parse HEAD)"
  if [[ "${checkout_commit}" != "${pinned_commit}" ]]; then
    local actual_tag
    actual_tag="$(git -C "${src_dir}" describe --tags --exact-match 2>/dev/null || true)"
    echo "error: ${name} checkout commit mismatch — expected ${pinned_commit} (${pinned_tag}), got ${checkout_commit} (${actual_tag:-detached})" >&2
    exit 1
  fi

  if git -C "${REPO_ROOT}" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
    local rel_path gitlink_commit
    rel_path="${src_dir#"${REPO_ROOT}/"}"
    gitlink_commit="$(git -C "${REPO_ROOT}" ls-tree HEAD "${rel_path}" 2>/dev/null | awk '{print $3}')"
    if [[ -z "${gitlink_commit}" ]]; then
      echo "warning: ${rel_path} has no gitlink in HEAD — add submodule:" >&2
      echo "  ${add_hint}" >&2
    elif [[ "${gitlink_commit}" != "${pinned_commit}" ]]; then
      echo "error: ${rel_path} gitlink does not match pinned tag ${pinned_tag} (${pinned_commit})" >&2
      echo "  gitlink: ${gitlink_commit}" >&2
      exit 1
    fi
  else
    echo "note: not a git repository — skipped ${name} gitlink check (source tag/commit OK)"
  fi

  echo "${name} submodule OK: ${pinned_tag} @ ${checkout_commit}"
}

verify_submodule \
  "xray-core" \
  "${REPO_ROOT}/build/xray/pins/xray.txt" \
  "${REPO_ROOT}/third_party/xray-core" \
  "main/main.go" \
  "git submodule add https://github.com/XTLS/Xray-core.git third_party/xray-core && git -C third_party/xray-core checkout <tag>"

verify_submodule \
  "libXray" \
  "${REPO_ROOT}/build/xray/pins/libxray.txt" \
  "${REPO_ROOT}/third_party/libXray" \
  "build/main.py" \
  "git submodule add https://github.com/XTLS/libXray.git third_party/libXray && git -C third_party/libXray checkout <tag>"

# libXray's go.mod must require the same xray-core release as our submodule pin.
# Mapping: Go pseudo-semver `v1.YYMMDD.0` <-> xray tag `vYY.M.D`
#   (e.g. v1.260327.0 <-> v26.3.27; leading zeros of month/day are dropped in the tag).
xray_tag_from_gomod_version() {
  local ver="$1" rest mid
  case "${ver}" in
    v1.[0-9][0-9][0-9][0-9][0-9][0-9].[0-9]*) ;;
    *)
      echo "error: unexpected xray-core version in libXray go.mod: ${ver}" >&2
      return 1
      ;;
  esac
  rest="${ver#v1.}"
  mid="${rest%%.*}"
  echo "v$((10#${mid:0:2})).$((10#${mid:2:2})).$((10#${mid:4:2}))"
}

LIBXRAY_GOMOD="${REPO_ROOT}/third_party/libXray/go.mod"
XRAY_GOMOD_VER="$(awk '$1=="github.com/xtls/xray-core"{print $2; exit}' "${LIBXRAY_GOMOD}")"
if [[ -z "${XRAY_GOMOD_VER}" ]]; then
  echo "error: libXray go.mod has no github.com/xtls/xray-core require line" >&2
  exit 1
fi
LIBXRAY_XRAY_TAG="$(xray_tag_from_gomod_version "${XRAY_GOMOD_VER}")"
XRAY_PINNED_TAG="$(tr -d '[:space:]' < "${REPO_ROOT}/build/xray/pins/xray.txt")"
if [[ "${LIBXRAY_XRAY_TAG}" != "${XRAY_PINNED_TAG}" ]]; then
  echo "error: libXray requires xray-core ${XRAY_GOMOD_VER} (${LIBXRAY_XRAY_TAG}) but build/xray/pins/xray.txt is ${XRAY_PINNED_TAG}" >&2
  exit 1
fi
echo "libXray ↔ xray-core pin OK: ${XRAY_GOMOD_VER} == ${XRAY_PINNED_TAG}"

# pins/go.txt must equal the max `go` directive of both modules.
go_directive() { awk '$1=="go"{print $2; exit}' "$1"; }
GO_X="$(go_directive "${REPO_ROOT}/third_party/xray-core/go.mod")"
GO_L="$(go_directive "${LIBXRAY_GOMOD}")"
GO_PINNED="$(tr -d '[:space:]' < "${REPO_ROOT}/build/xray/pins/go.txt")"
norm() { local a b c; IFS=. read -r a b c <<< "$1"; echo "${a:-0}.${b:-0}.${c:-0}"; }
GO_MAX="$(printf '%s\n%s\n' "$(norm "${GO_X}")" "$(norm "${GO_L}")" | sort -t. -k1,1n -k2,2n -k3,3n | tail -1)"
if [[ "$(norm "${GO_PINNED}")" != "${GO_MAX}" ]]; then
  echo "error: pins/go.txt (${GO_PINNED}) != max(xray-core go ${GO_X}, libXray go ${GO_L}) = ${GO_MAX}" >&2
  exit 1
fi
echo "go pin OK: ${GO_PINNED} (xray-core ${GO_X}, libXray ${GO_L})"
