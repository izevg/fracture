#!/usr/bin/env bash
# Bump the product version everywhere from one command (canon.release).
#
# Usage: bump-version.sh [--no-changelog] [--root DIR] <X.Y.Z[-rc.N|-beta.N]> | --self-test
# Updates: [workspace.package] version (root Cargo.toml), apps/fracture-multiplatform/package.json,
# tauri.conf.json (version + bundle.android.versionCode), Cargo.lock (cargo update -w),
# and splices the new release section from git-cliff into CHANGELOG.md.
# All-or-nothing: every edit is staged in a temp dir; files are replaced only after all steps
# succeeded, and are restored from backups if the final `cargo update -w` fails.
# Exit: 0 ok, 1 failure (one-line reason on stderr), 2 usage.
set -euo pipefail

SEMVER_RE='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-(rc|beta)\.[0-9]+)?$'
APP=apps/fracture-multiplatform
USAGE="usage: bump-version.sh [--no-changelog] [--root DIR] <X.Y.Z[-rc.N|-beta.N]> | --self-test"
REPO_URL=https://github.com/izevg/fracture
STAGE=
BACKUP=

die() { echo "bump-version: $*" >&2; exit 1; }

cleanup() { [[ -z $STAGE ]] || rm -rf "$STAGE"; [[ -z $BACKUP ]] || rm -rf "$BACKUP"; }

# versionCode = MAJOR*1_000_000 + MINOR*1_000 + PATCH (pre-release suffix ignored).
version_code() {
  local base=${1%%-*} major minor patch
  IFS=. read -r major minor patch <<<"$base"
  echo $((10#$major * 1000000 + 10#$minor * 1000 + 10#$patch))
}

# Replace the first line matching $2 (ERE) in staged file $1 with the single-line $3.
# Values go through ENVIRON, not -v (BSD awk rejects newlines/escapes in -v).
replace_line() {
  local file=$1 tmp
  tmp=$(mktemp "$STAGE/rl.XXXXXX")
  RE=$2 REPL=$3 awk 'BEGIN{d=0} !d && $0 ~ ENVIRON["RE"] {print ENVIRON["REPL"]; d=1; next} {print} END{exit d?0:3}' "$file" >"$tmp" \
    || die "no line matching /$2/ in $file"
  cat "$tmp" >"$file"; rm -f "$tmp"
}

# Replace the first line matching $2 only after the line matching $3 (section start).
replace_in_section() {
  local file=$1 tmp
  tmp=$(mktemp "$STAGE/ris.XXXXXX")
  RE=$2 SEC=$3 REPL=$4 awk \
    '$0 ~ ENVIRON["SEC"] {in_sec=1} in_sec && !d && $0 ~ ENVIRON["RE"] {print ENVIRON["REPL"]; d=1; next} {print} END{exit d?0:3}' "$file" >"$tmp" \
    || die "no /$2/ after /$3/ in $file"
  cat "$tmp" >"$file"; rm -f "$tmp"
}

# Insert single line $3 after the first line matching $2 in staged file $1.
insert_after_line() {
  local file=$1 tmp
  tmp=$(mktemp "$STAGE/ial.XXXXXX")
  RE=$2 REPL=$3 awk '{print} !d && $0 ~ ENVIRON["RE"] {print ENVIRON["REPL"]; d=1} END{exit d?0:3}' "$file" >"$tmp" \
    || die "no line matching /$2/ in $file"
  cat "$tmp" >"$file"; rm -f "$tmp"
}

run_cliff() {
  if command -v git-cliff >/dev/null 2>&1; then git-cliff "$@"
  elif command -v npx >/dev/null 2>&1; then npx --yes git-cliff@2 "$@"
  else die "git-cliff not found (install it or provide npx)"; fi
}

# Stage the new CHANGELOG.md at $STAGE/CHANGELOG.md.
stage_changelog() {
  local ver=$1 file=CHANGELOG.md section prev tmp
  [[ -f $file ]] || die "$file missing"
  if grep -q "^## \[$ver\]" "$file"; then die "$file already has a section for $ver"; fi
  section=$(run_cliff --config cliff.toml --unreleased --tag "v$ver" --strip all) || die "git-cliff failed"
  [[ -n $section ]] || die "git-cliff produced an empty section"
  printf '%s\n' "$section" >"$STAGE/section.txt"
  prev=$(sed -n 's/^## \[\([0-9][^]]*\)\].*/\1/p' "$file" | head -n 1)
  cp "$file" "$STAGE/CHANGELOG.md"
  tmp=$(mktemp "$STAGE/cl.XXXXXX")
  SECFILE=$STAGE/section.txt awk '{print} /^## \[Unreleased\]/ && !d {print ""; while ((getline l < ENVIRON["SECFILE"]) > 0) print l; close(ENVIRON["SECFILE"]); d=1}' "$file" >"$tmp" \
    || die "splice failed"
  cat "$tmp" >"$STAGE/CHANGELOG.md"; rm -f "$tmp"
  # Compare links: Unreleased now diffs against the new tag; the new version diffs against the previous one.
  replace_line "$STAGE/CHANGELOG.md" '^\[Unreleased\]:' "[Unreleased]: $REPO_URL/compare/v$ver...HEAD"
  if [[ -n $prev ]]; then
    insert_after_line "$STAGE/CHANGELOG.md" '^\[Unreleased\]:' "[$ver]: $REPO_URL/compare/v$prev...v$ver"
  fi
}

# Move staged $1 over repo file $2 (path relative to cwd), keeping a backup of the original.
install_file() {
  mkdir -p "$BACKUP/$(dirname "$2")"
  cp -p "$2" "$BACKUP/$2"
  cat "$1" >"$2"
}

restore_all() {
  local f
  while IFS= read -r f; do cp -p "$BACKUP/$f" "$f"; done < <(cd "$BACKUP" && find . -type f | sed 's|^\./||')
}

bump() {
  local root=$1 changelog=$2 ver=$3 code
  cd "$root"
  STAGE=$(mktemp -d); BACKUP=$(mktemp -d)
  trap cleanup EXIT
  code=$(version_code "$ver")

  cp Cargo.toml "$STAGE/Cargo.toml"
  cp "$APP/package.json" "$STAGE/package.json"
  cp "$APP/tauri.conf.json" "$STAGE/tauri.conf.json"
  replace_in_section "$STAGE/Cargo.toml" '^version[[:space:]]*=' '^\[workspace\.package\]' "version = \"$ver\""
  replace_line "$STAGE/package.json" '^  "version":' "  \"version\": \"$ver\","
  replace_line "$STAGE/tauri.conf.json" '^  "version":' "  \"version\": \"$ver\","
  replace_line "$STAGE/tauri.conf.json" '"versionCode":' "      \"versionCode\": $code"
  if [[ $changelog -eq 1 ]]; then stage_changelog "$ver"; fi

  # Commit phase: every staged edit succeeded.
  [[ ! -f Cargo.lock ]] || { mkdir -p "$BACKUP"; cp -p Cargo.lock "$BACKUP/Cargo.lock"; }
  install_file "$STAGE/Cargo.toml" Cargo.toml
  install_file "$STAGE/package.json" "$APP/package.json"
  install_file "$STAGE/tauri.conf.json" "$APP/tauri.conf.json"
  if [[ $changelog -eq 1 ]]; then install_file "$STAGE/CHANGELOG.md" CHANGELOG.md; fi
  if command -v cargo >/dev/null 2>&1; then
    if ! cargo update -w >/dev/null 2>&1; then
      restore_all
      die "cargo update -w failed (all files restored)"
    fi
  else
    echo "bump-version: warning: cargo not found, Cargo.lock not refreshed" >&2
  fi
  echo "bump-version: $ver (versionCode $code)"
}

self_test() {
  local here tmp bin t=0 sum0
  here=$(cd "$(dirname "$0")/../.." && pwd)
  tmp=$(mktemp -d)
  # shellcheck disable=SC2064
  trap "rm -rf '$tmp'" RETURN
  bin=$tmp/bin; mkdir -p "$bin" "$tmp/w/$APP"
  cat >"$bin/git-cliff" <<'STUB'
#!/usr/bin/env bash
[[ ${STUB_CLIFF:-ok} == ok ]] || exit 7
printf '## [%s] - 2026-01-01\n\n### Features\n- stub entry\n' "${5#v}"
STUB
  cat >"$bin/cargo" <<'STUB'
#!/usr/bin/env bash
[[ ${STUB_CARGO:-ok} == ok ]]
STUB
  chmod +x "$bin/git-cliff" "$bin/cargo"
  cp "$here/Cargo.toml" "$here/cliff.toml" "$tmp/w/"
  cp "$here/$APP/package.json" "$here/$APP/tauri.conf.json" "$tmp/w/$APP/"
  # Hermetic fixtures: pin 0.1.0 so the test never depends on the live version or CHANGELOG.
  sed -i.bak '/^\[workspace\.package\]/,/^\[/ s/^version[[:space:]]*=.*/version = "0.1.0"/' "$tmp/w/Cargo.toml"
  sed -i.bak 's/^  "version": ".*",/  "version": "0.1.0",/' "$tmp/w/$APP/package.json" "$tmp/w/$APP/tauri.conf.json"
  sed -i.bak 's/"versionCode": [0-9]*/"versionCode": 1000/' "$tmp/w/$APP/tauri.conf.json"
  rm -f "$tmp/w/Cargo.toml.bak" "$tmp/w/$APP"/*.bak
  cat >"$tmp/w/CHANGELOG.md" <<'CL'
# Changelog

## [Unreleased]

## [0.1.0] - 2026-01-01

### Features

- first release

[Unreleased]: https://github.com/izevg/fracture/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/izevg/fracture/releases/tag/v0.1.0
CL
  echo lock >"$tmp/w/Cargo.lock"
  sum() { (cd "$tmp/w" && cat Cargo.toml Cargo.lock CHANGELOG.md "$APP/package.json" "$APP/tauri.conf.json" | cksum); }
  run() { PATH="$bin:$PATH" bash "$here/scripts/release/bump-version.sh" --root "$tmp/w" "$@" >"$tmp/out" 2>&1; }
  expect() { # want-rc, label, args...
    local want=$1 label=$2 rc=0; shift 2
    run "$@" || rc=$?
    [[ $rc -eq $want ]] || { echo "FAIL: $label (rc $rc, want $want)" >&2; cat "$tmp/out" >&2; t=1; }
  }
  sum0=$(sum)
  STUB_CLIFF=fail expect 1 "git-cliff failure" 0.2.0
  [[ $(sum) == "$sum0" ]] || { echo "FAIL: tree changed after git-cliff failure" >&2; t=1; }
  STUB_CARGO=fail expect 1 "cargo failure" 0.2.0
  [[ $(sum) == "$sum0" ]] || { echo "FAIL: tree changed after cargo failure" >&2; t=1; }
  expect 1 "leading zero rejected" 01.2.0
  expect 1 "bad version rejected" 1.2
  [[ $(sum) == "$sum0" ]] || { echo "FAIL: tree changed after rejected input" >&2; t=1; }
  expect 0 "happy path multi-line" 0.2.0
  grep -q '^- stub entry' "$tmp/w/CHANGELOG.md" || { echo "FAIL: section not spliced" >&2; t=1; }
  grep -q '^\[0.2.0\]: .*compare/v0.1.0...v0.2.0' "$tmp/w/CHANGELOG.md" || { echo "FAIL: compare link missing" >&2; t=1; }
  grep -q '"version": "0.2.0"' "$tmp/w/$APP/package.json" || { echo "FAIL: package.json not bumped" >&2; t=1; }
  grep -q '"versionCode": 2000' "$tmp/w/$APP/tauri.conf.json" || { echo "FAIL: versionCode not bumped" >&2; t=1; }
  grep -q '^\[Unreleased\]: .*compare/v0.2.0...HEAD' "$tmp/w/CHANGELOG.md" || { echo "FAIL: Unreleased link not updated" >&2; t=1; }
  expect 1 "duplicate section" 0.2.0
  expect 0 "pre-release tag" 0.3.0-rc.1
  grep -q '"version": "0.3.0-rc.1"' "$tmp/w/$APP/tauri.conf.json" || { echo "FAIL: rc not bumped" >&2; t=1; }
  [[ $t -eq 0 ]] && echo "self-test ok"
  return $t
}

main() {
  local root=. changelog=1 ver=
  while [[ $# -gt 0 ]]; do
    case $1 in
      --self-test) self_test; return $? ;;
      --no-changelog) changelog=0 ;;
      --root) root=${2:?--root needs DIR}; shift ;;
      -*) echo "$USAGE" >&2; exit 2 ;;
      *) [[ -z $ver ]] || { echo "$USAGE" >&2; exit 2; }; ver=$1 ;;
    esac
    shift
  done
  [[ -n $ver ]] || { echo "$USAGE" >&2; exit 2; }
  [[ $ver =~ $SEMVER_RE ]] || die "'$ver' is not X.Y.Z[-rc.N|-beta.N] (no leading zeros)"
  bump "$root" "$changelog" "$ver"
}

main "$@"
