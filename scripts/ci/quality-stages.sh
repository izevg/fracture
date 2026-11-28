#!/usr/bin/env bash
# Staged quality checks. scripts/check.sh stays the full dev gate.
#
# Usage:
#   quality-stages.sh <stage>
#   quality-stages.sh hookah-file <path> [...]
#   quality-stages.sh --self-test
#
# Stages:
#   lint            cargo fmt --check + shellcheck (clippy stays in CI / hookah edit)
#   typecheck       pnpm install --frozen-lockfile && tsc --noEmit
#   layout          scripts/ci/check-layout.sh
#   architecture    proxy-core --features ts and generated-contract diff
#   unit            vitest (light). Native stages: unit-rust, unit-android, unit-relay
#   unit-storybook  Storybook tests in headless Chromium
#   unit-relay      Go race tests and vet on freshly patched relay sources
#   mutation        native stop phase: hookah check --changed (budgets stay inside hookah)
#   hookah-file     edit phase: hookah check <path>
#   hookah-changed  stop phase: hookah check --changed
#
# ~/orca/bin/heavy queues cargo, gradle, pnpm, and hookah when the binary exists.
# rustfmt, shellcheck, and the layout guard run directly: heavy treats an
# unclassified command as heavy and would occupy the build slot.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
APP="${ROOT}/apps/fracture-multiplatform"
ANDROID="${APP}/gen/android"
HEAVY="${HOME}/orca/bin/heavy"

cd "${ROOT}"

usage() {
  echo "usage: quality-stages.sh <lint|typecheck|layout|architecture|unit|unit-storybook|unit-rust|unit-android|unit-relay|mutation|hookah-file|hookah-changed|--self-test>" >&2
}

run_queued() {
  if [[ -x "${HEAVY}" ]]; then
    "${HEAVY}" "$@"
  else
    "$@"
  fi
}

# PATH pnpm is often a different major than packageManager. corepack selects the pin
# when cwd is the UI package. On CI the setup action already matches, so plain pnpm
# stays classified (install heavy, typecheck/test light).
run_pnpm() {
  local path_ver="" want=""
  if command -v pnpm >/dev/null 2>&1; then
    path_ver="$(pnpm --version 2>/dev/null || true)"
  fi
  want="$(node -e 'const p=require(process.argv[1]).packageManager||""; const m=/^pnpm@([^+]+)/.exec(p); if(m) process.stdout.write(m[1]);' "${APP}/package.json")"
  if [[ -n "${want}" && "${path_ver}" == "${want}" ]]; then
    run_queued pnpm "$@"
  elif command -v corepack >/dev/null 2>&1; then
    run_queued corepack pnpm "$@"
  else
    run_queued pnpm "$@"
  fi
}

shellcheck_scripts() {
  local files=() f
  # zsh scripts are outside shellcheck; orch-* is agent tooling.
  while IFS= read -r -d '' f; do
    case "${f}" in
      scripts/orch-*) continue ;;
    esac
    if head -n1 "${f}" | grep -q zsh; then
      continue
    fi
    files+=("${f}")
  done < <(git ls-files -z -- 'scripts/*.sh' 'scripts/ci/*.sh' 'build/*.sh' 'apps/fracture-multiplatform/bundle/*.sh')
  if [[ ${#files[@]} -eq 0 ]]; then
    echo "shellcheck: no scripts"
    return 0
  fi
  shellcheck -x -P SCRIPTDIR "${files[@]}"
}

mutation_stage() {
  hookah_changed
}

layout_stage() {
  echo "== layout =="
  ./scripts/ci/check-layout.sh --self-test
  ./scripts/ci/check-layout.sh
}

lint_stage() {
  echo "== lint: cargo fmt --check =="
  cargo fmt --check
  echo "== lint: shellcheck =="
  shellcheck_scripts
}

typecheck_stage() {
  echo "== typecheck: tsc --noEmit =="
  (
    cd "${APP}"
    run_pnpm install --frozen-lockfile
    run_pnpm typecheck
  )
}

architecture_stage() {
  echo "== architecture: generated contracts =="
  run_queued cargo test -p proxy-core --features ts
  git diff --exit-code -- \
    apps/fracture-multiplatform/src/types/generated \
    apps/fracture-multiplatform/gen/android/app/src/test/resources/consts.json
}

unit_stage() {
  echo "== unit: vitest =="
  (
    cd "${APP}"
    run_pnpm test
  )
}

unit_storybook_stage() {
  echo "== unit-storybook: vitest in Chromium =="
  (
    cd "${APP}"
    run_pnpm test:storybook
  )
}

unit_rust_stage() {
  echo "== unit: cargo test --workspace =="
  FRACTURE_REQUIRE_XRAY_TESTS=1 run_queued cargo test --workspace -- --test-threads=1
}

unit_android_stage() {
  echo "== unit: Gradle :app:testUniversalDebugUnitTest =="
  (
    cd "${ANDROID}"
    run_queued ./gradlew :app:testUniversalDebugUnitTest --no-daemon
  )
}

unit_relay_stage() (
  local relay_workspace upstream_packages
  relay_workspace="$(mktemp -d "${TMPDIR:-/tmp}/fracture-relay-check.XXXXXXXX")"
  trap 'rm -rf -- "${relay_workspace}"' EXIT

  mkdir -p "${relay_workspace}/adapters" "${relay_workspace}/build/xray/pins" "${relay_workspace}/target"
  cp -R "${ROOT}/adapters/relay" "${relay_workspace}/adapters/"
  cp -R "${ROOT}/build/relay" "${relay_workspace}/build/"
  cp "${ROOT}/build/xray/ensure-source.sh" "${relay_workspace}/build/xray/"
  cp "${ROOT}/build/xray/pins/go.txt" "${relay_workspace}/build/xray/pins/"

  # Reuse cached Git objects while applying the current patches in the temporary workspace.
  if [[ -d "${ROOT}/target/relay/upstream" ]]; then
    ln -s "${ROOT}/target/relay/upstream" "${relay_workspace}/target/upstream"
  fi
  "${relay_workspace}/build/relay/ensure-upstream.sh"

  cd "${relay_workspace}/adapters/relay"
  upstream_packages=(whitelist-bypass/relay/pion/headless-joiner-common whitelist-bypass/relay/tunnel/rtc)
  echo "== unit-relay: go test -race and go vet =="
  run_queued go test -race -count=1 ./... "${upstream_packages[@]}"
  run_queued go vet ./... "${upstream_packages[@]}"
)

hookah_file() {
  if [[ $# -eq 0 ]]; then
    echo "quality-stages: hookah-file needs a path" >&2
    return 2
  fi
  echo "== hookah check (edit phase) =="
  run_queued hookah check "$@"
}

hookah_changed() {
  echo "== hookah check --changed (stop phase) =="
  run_queued hookah check --changed --root "${ROOT}"
}

self_test() {
  local body
  body="$(awk '/^mutation_stage\(\)/,/^}/' "${BASH_SOURCE[0]}")"
  [[ "${body}" == *hookah_changed* ]] || {
    echo "FAIL: mutation stage must delegate to hookah check --changed" >&2
    return 1
  }
  if [[ "${body}" == *mutants* || "${body}" == *stryker* || "${body}" == *--file* ]]; then
    echo "FAIL: mutation stage must not select files or invoke mutants itself" >&2
    return 1
  fi
  [[ -x "${ROOT}/scripts/ci/check-layout.sh" ]] || {
    echo "FAIL: layout guard missing" >&2
    return 1
  }
  echo "quality-stages self-test ok"
}

main() {
  local cmd="${1:-}"
  case "${cmd}" in
    lint) lint_stage ;;
    typecheck) typecheck_stage ;;
    layout) layout_stage ;;
    architecture) architecture_stage ;;
    unit) unit_stage ;;
    unit-storybook) unit_storybook_stage ;;
    unit-rust) unit_rust_stage ;;
    unit-android) unit_android_stage ;;
    unit-relay) unit_relay_stage ;;
    mutation) mutation_stage ;;
    hookah-file)
      shift
      hookah_file "$@"
      ;;
    hookah-changed) hookah_changed ;;
    --self-test) self_test ;;
    -h | --help | help) usage ;;
    *)
      usage
      return 2
      ;;
  esac
}

main "$@"
