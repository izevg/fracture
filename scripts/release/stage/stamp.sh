#!/usr/bin/env bash
# Sourced by stage/<os>.sh: write bundle-staging/STAMP and verify the staged service.
# STAMP format (read by apps/fracture-multiplatform/build.rs): "<semver> <40-hex HEAD sha>\n".
set -euo pipefail

workspace_version() {
  sed -n '/^\[workspace.package\]/,/^\[/{s/^version *= *"\(.*\)"/\1/p;}' "${REPO_ROOT}/Cargo.toml" | head -n1
}

sha256_of() {
  if command -v sha256sum >/dev/null; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

# Run a command with a 10s cap (a stale binary without --version would start the daemon).
run_bounded() {
  local tmp pid i
  tmp="$(mktemp)"
  "$@" >"${tmp}" 2>/dev/null </dev/null &
  pid=$!
  for ((i = 0; i < 100; i++)); do
    kill -0 "${pid}" 2>/dev/null || break
    sleep 0.1
  done
  if kill -0 "${pid}" 2>/dev/null; then kill "${pid}" 2>/dev/null || true; fi
  wait "${pid}" 2>/dev/null || true
  cat "${tmp}"
  rm -f "${tmp}"
}

# write_stamp [--verify <staged service binary>]
write_stamp() {
  local version head
  version="$(workspace_version)"
  head="$(git -C "${REPO_ROOT}" rev-parse HEAD)"
  if [[ -z "${version}" || ${#head} -ne 40 ]]; then
    echo "ERROR: cannot determine version/HEAD for STAMP" >&2
    exit 1
  fi
  if [[ "${1:-}" == "--verify" ]]; then
    local out expected
    expected="fracture-service ${version} (${head:0:7})"
    out="$(run_bounded "$2" --version || true)"
    if [[ "${out}" != "${expected}" ]]; then
      echo "ERROR: staged service reports \"${out}\", expected \"${expected}\"" >&2
      exit 1
    fi
  fi
  printf '%s %s\n' "${version}" "${head}" >"${STAGING}/STAMP"
  echo "  ${STAGING}/STAMP: ${version} ${head}"
}
