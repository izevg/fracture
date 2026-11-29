# Quality stages

Scope: how Fracture runs the checks [hookah](https://github.com/izevg/hookah) already knows, without adding a second toolchain. The full developer gate is still [`scripts/check.sh`](../scripts/check.sh). These stages are the short path: cheap checks first, heavy suite and mutation only when asked.

hookah 0.5.0 reads `[env]` from the root [`.hookah.toml`](../.hookah.toml) and ignores every other key. Format, lint, typecheck, tests, and mutation stay on auto-detection. Do not put project paths or JDK homes into a hook command.

## Inventory

Checked with `hookah detect` on representative first-party files (hookah 0.5.0). Vendor trees under `third_party/` are out of scope.

| Surface | Present tools | hookah runs them when | Not configured (left absent on purpose) |
| --- | --- | --- | --- |
| Rust workspace (`Cargo.toml` members `proxy-core`, `proxy-ipc`, `proxy-os`, `proxy-probe`, `proxy-service`, `relay-publisher`, `fracture-multiplatform`) | rustfmt, Clippy (`-D warnings`), `cargo test`, `cargo-mutants` on `PATH`, [`.cargo/mutants.toml`](../.cargo/mutants.toml) | edit: `rustfmt`, `cargo clippy -p <pkg>` plus path dependents; stop: `cargo test` for the package; mutation: `cargo mutants` into `target/hookah-mutants` | The root manifest is a virtual workspace. Point `hookah detect` at a `.rs` file |
| React / TypeScript (`apps/fracture-multiplatform`, Vite 6, Vitest 4, `tsc --noEmit`) | TypeScript, Vitest, Stryker and Storybook in `devDependencies`. Unit tests are `src/**/*.test.ts(x)` in `vite.config.ts` | after `pnpm install`, because a tool counts only when its binary is in `node_modules/.bin` | Biome, Prettier, ESLint, dependency-cruiser, Knip. No formatter means the edit phase does not rewrite TS |
| Kotlin / Gradle (`gen/android`, minSdk 28, JUnit 4) | `:app:testUniversalDebugUnitTest`, `.editorconfig` | nothing on `.kt` files. The nearest Gradle build is detected as Java, and the Java adapter checks `.java` only. This tree has no `.java` sources | Spotless, Checkstyle, PMD, SpotBugs, PIT, ktlint, detekt |
| Scripts | `scripts/check.sh`, `scripts/ci/check-layout.sh`, `scripts/ci/check-version.sh`, shellcheck in CI | not a hookah ecosystem | — |

`scripts/check.sh` also keeps the gates that are not hook stages: cross-target `cargo check`, pinned Xray, Android NDK smoke, the tray build, and release packager self-test.

## Stages

From the repository root:

```bash
./scripts/ci/quality-stages.sh layout
./scripts/ci/quality-stages.sh lint
./scripts/ci/quality-stages.sh typecheck
./scripts/ci/quality-stages.sh architecture
./scripts/ci/quality-stages.sh unit
./scripts/ci/quality-stages.sh unit-storybook
./scripts/ci/quality-stages.sh unit-relay
./scripts/ci/quality-stages.sh mutation
./scripts/ci/quality-stages.sh hookah-file crates/proxy-core/src/lib.rs
./scripts/ci/quality-stages.sh hookah-changed
```

| Stage | Command | Queue |
| --- | --- | --- |
| `unit-relay` | Go race tests and vet for the adapters and patched upstream joiner and RTC packages. The stage applies the checked-in patches to the pinned commits in a temporary workspace | `~/orca/bin/heavy` when installed |
| `layout` | `check-layout.sh --self-test` and the scan (at most four tracked files per directory) | direct |
| `lint` | `cargo fmt --check`, then shellcheck on `scripts/*.sh`, `scripts/ci/*.sh`, `build/*.sh`, and bundle shell scripts. zsh and `scripts/orch-*` stay excluded. Clippy is the CI lint job and hookah's edit phase, not a second full workspace run here | direct |
| `typecheck` | `pnpm install --frozen-lockfile` and `pnpm typecheck` (`tsc --noEmit`). If `pnpm --version` is not the `packageManager` pin, the stage uses `corepack pnpm` so the lockfile major matches | `~/orca/bin/heavy` when installed |
| `architecture` | `cargo test -p proxy-core --features ts`, then a clean diff of `src/types/generated` and the Kotlin `consts.json` fixture. That is the enforced contract. Layering (`app/` → `platforms/` → `features/` → `design-system/` + `shared/`) has no dependency-cruiser config | heavy for Cargo |
| `unit` | `pnpm test` (Vitest). Story files are not in `test.include`. A `corepack pnpm` fallback is unclassified and takes the heavy slot | heavy classifies plain `pnpm test` as light |
| `unit-storybook` | `pnpm test:storybook` runs [Storybook interaction tests](../apps/fracture-multiplatform/.storybook/vitest.config.ts) and [native pointer and keyboard tests](../apps/fracture-multiplatform/.storybook/browser.config.ts) in headless Chromium | heavy |
| `unit-rust` | `FRACTURE_REQUIRE_XRAY_TESTS=1 cargo test --workspace -- --test-threads=1` (same as `scripts/check.sh`) | heavy |
| `unit-android` | `./gradlew :app:testUniversalDebugUnitTest --no-daemon` | heavy |
| `mutation` | `hookah check --changed --root <repo>`. File selection, the 3-file/150-line budget, cargo-mutants, and Stryker stay inside hookah | heavy |

`~/orca/bin/heavy` uses the heavy slot for commands it cannot classify. GitHub Actions runs queued commands directly because the wrapper is unavailable there.

For local Storybook tests, install the UI dependencies and then run `pnpm exec playwright install chromium` from `apps/fracture-multiplatform` before running `unit-storybook`. On Linux, add `--with-deps` to install system dependencies.

For `unit-relay`, install the pinned Go toolchain, enable cgo, and provide a native C compiler. The stage uses the Go module cache and fetches the pinned upstream commits when its local Git cache lacks them.

## Owners

| Contract | Owner | This tree does |
| --- | --- | --- |
| `.hookah.toml`, `scripts/ci/quality-stages.sh`, this doc, the lint-job wiring | quality harness | run the tools already declared |
| `.cargo/mutants.toml` | Neon | hookah reads it when the stop phase runs cargo-mutants. This repo does not pass `--file` or `--mutate` itself |
| `@stryker-mutator/core` and `apps/fracture-multiplatform/stryker.config.*` | Hydrogen | hookah runs Stryker when the package and config are installed. This repo does not invoke `stryker run` |
| Storybook and `*.stories.*` | Sol | `unit-storybook` runs browser tests from the dedicated Vitest config |

No stage writes product sources under `apps/fracture-multiplatform/src` or the Android Kotlin tree.

For frontend mutation, Hookah passes the changed source paths to Stryker. Stryker keeps one incremental report per normalized set of target paths under `apps/fracture-multiplatform/reports/stryker-incremental/`. Repeated runs for the same set can reuse mutant results. Each run writes the JSON report Hookah reads to `apps/fracture-multiplatform/reports/mutation/mutation.json`.

The pnpm package extension gives Stryker Core 10.1.1 the TypeScript 6 JavaScript API it needs for sandbox `tsconfig` preprocessing. The app uses TypeScript 7 for typechecking. See [Stryker issue #6111](https://github.com/stryker-mutator/stryker-js/issues/6111).

### Verify mutation selection and reuse

In a disposable checkout, make a small change to a source file and one of its tests. Run the mutation stage twice with the same Git diff. For Stryker, check that the report has mutants only in the expected source and that the tool reports reused results on the second run. For cargo-mutants, check the source paths in `target/hookah-mutants/mutants.out/mutants.json` on the first run. On the second run, `previously_caught.txt` beside it lists the mutants already caught or found unviable, and missed mutants run again. The second run can finish with an empty `mutants.json` when all selected mutants already have a result. [Hookah mutation rules](https://github.com/izevg/hookah/blob/main/docs/mutation.md)

## Hooks

Edit phase (one file, format and lint, no tests):

```bash
hookah check crates/proxy-probe/src/lib.rs
```

Stop phase (everything changed since `HEAD`, then related tests and, when the budget and a changed test allow it, mutation):

```bash
hookah check --changed --root .
```

Cursor's project hook file would be `.cursor/hooks.json`. This repository gitignores `.cursor/` except `mcp.json`, so `hookah setup cursor` stays a local install and is not part of the commit. `hookah check` is the check both phases share.

## CI

`.github/workflows/ci.yml` runs on `workflow_dispatch`. The `lint` job calls `layout`, `lint`, `architecture`, `typecheck`, `unit`, and `unit-storybook`. It installs Chromium and its system dependencies with `pnpm exec playwright install chromium --with-deps` before running `unit-storybook`. Clippy, the version gate, and the Xray submodule check stay inline. `test-linux`, `test-macos`, and `test-windows` run `cargo test --workspace`. `test-linux` also runs `unit-relay`. The Android job runs `:app:testUniversalDebugUnitTest`. Mutation and `hookah check` run locally.
