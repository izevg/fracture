#!/usr/bin/env bash
# Version gate (canon.release): every manifest carries the workspace version.
#
# Usage: check-version.sh [--tag <ref>] [--root DIR] | --self-test
#   (no flag)   manifests only: root [workspace.package] version is SemVer, every crate inherits it,
#               package.json / tauri.conf.json equal it, android versionCode matches.
#   --tag REF   also: REF (vX.Y.Z or refs/tags/vX.Y.Z) == v<version> and CHANGELOG.md has a section for it.
# Exit: 0 ok, 1 gate failed (one-line reason on stderr), 2 usage.
# Reads manifests as text so it needs no cargo/jq (bash 3.2 + node/awk only).
set -euo pipefail

# SemVer: numeric components without leading zeros.
SEMVER_RE='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(rc|beta)\.[0-9]+)?$'
APP=apps/fracture-multiplatform

fail() { echo "check-version: FAIL: $*" >&2; return 1; }

json_get() { # file, dotted path -> value (empty when absent)
  node -e 'let v=JSON.parse(require("fs").readFileSync(process.argv[1],"utf8"));
for (const k of process.argv[2].split(".")) { v = v == null ? v : v[k]; }
if (v != null) process.stdout.write(String(v));' "$1" "$2"
}

workspace_version() {
  awk '/^\[/ {s=($0=="[workspace.package]")} s && /^version[[:space:]]*=/ {gsub(/.*=[[:space:]]*"|".*/,""); print; exit}' "$1/Cargo.toml"
}

inherits_version() { # Cargo.toml has `version.workspace = true` inside [package]
  awk '/^\[/ {s=($0=="[package]")} s && /^version\.workspace[[:space:]]*=[[:space:]]*true/ {f=1} END{exit f?0:1}' "$1"
}

version_code() {
  local base=${1%%-*} major minor patch
  IFS=. read -r major minor patch <<<"$base"
  echo $((10#$major * 1000000 + 10#$minor * 1000 + 10#$patch))
}

check() {
  local root=$1 tag=$2 ver f got want
  ver=$(workspace_version "$root")
  [[ -n $ver ]] || { fail "no [workspace.package] version in Cargo.toml"; return 1; }
  [[ $ver =~ $SEMVER_RE ]] || { fail "workspace version '$ver' is not X.Y.Z[-rc.N|-beta.N] (no leading zeros)"; return 1; }

  for f in "$root"/crates/*/Cargo.toml "$root/$APP/Cargo.toml"; do
    inherits_version "$f" || { fail "${f#"$root"/} must use version.workspace = true"; return 1; }
  done
  for f in package.json tauri.conf.json; do
    got=$(json_get "$root/$APP/$f" version)
    [[ $got == "$ver" ]] || { fail "$APP/$f version '$got' != workspace '$ver'"; return 1; }
  done
  got=$(json_get "$root/$APP/tauri.conf.json" bundle.android.versionCode)
  want=$(version_code "$ver")
  [[ $got == "$want" ]] || { fail "tauri.conf.json bundle.android.versionCode '$got' != $want"; return 1; }

  if [[ -n $tag ]]; then
    tag=${tag#refs/tags/}
    [[ $tag == "v$ver" ]] || { fail "tag '$tag' != v$ver"; return 1; }
    grep -q "^## \[$ver\]" "$root/CHANGELOG.md" 2>/dev/null \
      || { fail "CHANGELOG.md has no '## [$ver]' section"; return 1; }
  fi
  echo "check-version: ok ($ver${tag:+, tag $tag})"
}

self_test() {
  local here tmp t=0
  here=$(cd "$(dirname "$0")/../.." && pwd)
  tmp=$(mktemp -d)
  # shellcheck disable=SC2064
  trap "rm -rf '$tmp'" RETURN
  mkdir -p "$tmp/$APP" "$tmp/crates"
  cp "$here/Cargo.toml" "$here/CHANGELOG.md" "$tmp/"
  cp "$here/$APP/Cargo.toml" "$here/$APP/package.json" "$here/$APP/tauri.conf.json" "$tmp/$APP/"
  for d in "$here"/crates/*/; do mkdir -p "$tmp/crates/$(basename "$d")"; cp "$d/Cargo.toml" "$tmp/crates/$(basename "$d")/"; done

  expect() { # want-rc, label, args...
    local want=$1 label=$2 rc=0; shift 2
    bash "$here/scripts/ci/check-version.sh" --root "$tmp" "$@" >/dev/null 2>&1 || rc=$?
    [[ $rc -eq $want ]] || { echo "FAIL: $label (rc $rc, want $want)" >&2; t=1; }
  }
  local ver; ver=$(workspace_version "$tmp")
  expect 0 "clean manifests"
  expect 0 "tag matches" --tag "v$ver"
  expect 0 "refs/tags form" --tag "refs/tags/v$ver"
  expect 1 "tag mismatch" --tag "v9.9.9"
  expect 1 "tag without v" --tag "$ver"
  sed -i.bak "s/\"version\": \"$ver\"/\"version\": \"0.0.1\"/" "$tmp/$APP/package.json"
  expect 1 "package.json drift"
  cp "$here/$APP/package.json" "$tmp/$APP/package.json"
  sed -i.bak 's/"versionCode": [0-9]*/"versionCode": 7/' "$tmp/$APP/tauri.conf.json"
  expect 1 "versionCode drift"
  cp "$here/$APP/tauri.conf.json" "$tmp/$APP/tauri.conf.json"
  sed -i.bak 's/^version.workspace = true/version = "0.1.0"/' "$tmp/crates/proxy-core/Cargo.toml"
  expect 1 "crate not inheriting"
  cp "$here/crates/proxy-core/Cargo.toml" "$tmp/crates/proxy-core/Cargo.toml"
  sed -i.bak 's/^version = ".*"/version = "1.0"/' "$tmp/Cargo.toml"
  expect 1 "non-semver workspace version"
  cp "$here/Cargo.toml" "$tmp/Cargo.toml"
  sed -i.bak 's/^version = ".*"/version = "01.2.3"/' "$tmp/Cargo.toml"
  expect 1 "leading zero major"
  cp "$here/Cargo.toml" "$tmp/Cargo.toml"
  sed -i.bak 's/^version = ".*"/version = "1.08.0"/' "$tmp/Cargo.toml"
  expect 1 "leading zero minor"
  cp "$here/Cargo.toml" "$tmp/Cargo.toml"
  sed -i.bak "s/^## \[$ver\]/## [x$ver]/" "$tmp/CHANGELOG.md"
  expect 1 "missing changelog section on tag" --tag "v$ver"
  expect 0 "missing changelog ok without tag"
  [[ $t -eq 0 ]] && echo "self-test ok"
  return $t
}

main() {
  local root=. tag=
  while [[ $# -gt 0 ]]; do
    case $1 in
      --tag) tag=${2:?--tag needs REF}; shift ;;
      --root) root=${2:?--root needs DIR}; shift ;;
      --self-test) self_test; return $? ;;
      *) echo "usage: check-version.sh [--tag <ref>] [--root DIR] | --self-test" >&2; return 2 ;;
    esac
    shift
  done
  check "$root" "$tag"
}

main "$@"
