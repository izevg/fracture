#!/usr/bin/env bash
# Layout guard: fail when a non-exempt directory holds more than 4 tracked files
# (canon.structure: <= 4 files per directory; subdirectories do not count).
#
# Usage: check-layout.sh [--report] [--root DIR] | --self-test
#   --report     print violations as `path<TAB>count`, always exit 0
#   --root DIR   repository to inspect (default: current directory)
#   --self-test  run the built-in fixture test
# Exemptions: scripts/ci/layout-allow.txt next to this script (or in --root).
set -euo pipefail

MAX_FILES=4

# Prints 0 when $1 matches glob $2. `*` stays inside one segment; `dir/**` = subtree.
matches() {
  local dir=$1 pat=$2 base
  if [[ $pat == *'/**' ]]; then
    base=${pat%/**}
    [[ $dir == "$base" || $dir == "$base"/* ]] && return 0
    return 1
  fi
  # shellcheck disable=SC2053
  if [[ $dir == $pat ]]; then
    local a=${dir//[^\/]/} b=${pat//[^\/]/}
    [[ ${#a} -eq ${#b} ]] && return 0
  fi
  return 1
}

is_allowed() {
  local dir=$1 pat
  for pat in "${ALLOW[@]+"${ALLOW[@]}"}"; do
    matches "$dir" "$pat" && return 0
  done
  return 1
}

load_allow() {
  local file=$1 line
  ALLOW=()
  [[ -f $file ]] || return 0
  while IFS= read -r line || [[ -n $line ]]; do
    line=${line%%#*}
    line=${line#"${line%%[![:space:]]*}"}
    line=${line%"${line##*[![:space:]]}"}
    [[ -n $line ]] && ALLOW+=("$line")
  done <"$file"
  return 0
}

# Emits `path<TAB>count` for every non-exempt violating directory.
scan() {
  local root=$1 allow=$2 path dir count
  load_allow "$allow"
  git -C "$root" ls-files -z | while IFS= read -r -d '' path; do
    dir=${path%/*}
    [[ $dir == "$path" ]] && dir=.
    printf '%s\n' "$dir"
  done | sort | uniq -c | while read -r count dir; do
    if [[ $count -gt $MAX_FILES ]] && ! is_allowed "$dir"; then
      printf '%s\t%s\n' "$dir" "$count"
    fi
  done
}

self_test() {
  local tmp out rc=0
  tmp=$(mktemp -d)
  git -C "$tmp" init -q
  mkdir -p "$tmp/pkg/sub" "$tmp/ok" "$tmp/exempt"
  for i in 1 2 3 4 5; do : >"$tmp/pkg/f$i"; : >"$tmp/exempt/f$i"; done
  for i in 1 2 3 4; do : >"$tmp/ok/f$i"; done
  : >"$tmp/pkg/sub/a"
  printf '# test\nexempt\n' >"$tmp/allow.txt"
  git -C "$tmp" add -A
  out=$(scan "$tmp" "$tmp/allow.txt")
  [[ $out == $'pkg\t5' ]] || { echo "FAIL: unexpected output: $out" >&2; return 1; }
  matches a/b/c 'a/**' || { echo "FAIL: ** prefix" >&2; return 1; }
  ! matches crates/x/src 'crates/*' || { echo "FAIL: * crossed /" >&2; return 1; }
  matches crates/x 'crates/*' || { echo "FAIL: * single seg" >&2; return 1; }
  bash "$0" --root "$tmp" >/dev/null 2>&1 && rc=0 || rc=$?
  [[ $rc -eq 1 ]] || { echo "FAIL: expected exit 1, got $rc" >&2; return 1; }
  bash "$0" --report --root "$tmp" >/dev/null || { echo "FAIL: --report must exit 0" >&2; return 1; }
  rm -rf "$tmp"
  echo "self-test ok"
}

main() {
  local report=0 root=. here out
  here=$(cd "$(dirname "$0")" && pwd)
  while [[ $# -gt 0 ]]; do
    case $1 in
      --report) report=1 ;;
      --root) root=${2:?--root needs DIR}; shift ;;
      --self-test) self_test; return $? ;;
      *) echo "usage: check-layout.sh [--report] [--root DIR] | --self-test" >&2; return 2 ;;
    esac
    shift
  done
  # In --self-test fixtures the allow file is passed via scan; here use the repo's.
  local allow="$root/scripts/ci/layout-allow.txt"
  [[ -f $allow ]] || allow="$here/layout-allow.txt"
  out=$(scan "$root" "$allow")
  [[ -n $out ]] && printf '%s\n' "$out"
  [[ $report -eq 1 || -z $out ]] && return 0
  return 1
}

main "$@"
