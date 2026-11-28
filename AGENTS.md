---
canonical_project: fracture
---

# AGENTS — Fracture

Guide for AI coding agents and human contributors. Fracture is a cross-platform system proxy: an Xray mixed inbound plus OS HTTP/HTTPS/SOCKS settings, driven from a Tauri tray UI (desktop) and a VPN service (Android). Contribution flow: [CONTRIBUTING.md](CONTRIBUTING.md). Architecture: [docs/architecture/overview.md](docs/architecture/overview.md).

## Repo map

| Path | Contents |
| --- | --- |
| `crates/proxy-core` | Shared types, constants (`consts/`), Xray config builders, telemetry. No I/O. |
| `crates/proxy-ipc` | IPC transport, peer auth, product paths. |
| `crates/proxy-os` | OS adapters (`macos`, `windows`, `linux`) behind traits in `core/adapter.rs`. |
| `crates/proxy-service` | Service: command actor, subscriptions, engine/ops. |
| `apps/fracture-multiplatform/src` | TypeScript/React UI (`app/`, `platforms/`, `features/`, `design-system/`, `shared/`). |
| `apps/fracture-multiplatform/tauri` | Tauri shell Rust (never inside `src/`). |
| `apps/fracture-multiplatform/gen/android` | Android Gradle project (Kotlin VPN service). |
| `apps/fracture-multiplatform/bundle` | Per-OS bundle inputs (`macos`, `windows`, `linux`). |
| `build/xray` | Xray build/pin scripts and manifests. |
| `scripts/check.sh` | Developer quality gate. |
| `scripts/ci` | CI guards (`check-layout.sh`, `check-version.sh`). |
| `scripts/dev` | Dev install/uninstall and tooling. |
| `scripts/release` | Version bump, packaging, artifact manifest. |
| `docs` | Architecture, development, packaging, release docs. |
| `third_party` | `xray-core` and `libXray` submodules (vendor; do not edit). |

## Build and test

```bash
# repository root
git submodule update --init --recursive
cargo build --workspace
pnpm -C apps/fracture-multiplatform install

./scripts/check.sh                              # fmt, clippy, tests, cross-target check
./scripts/ci/quality-stages.sh layout           # fast stages: layout|lint|typecheck|architecture|unit|mutation
pnpm -C apps/fracture-multiplatform typecheck
pnpm -C apps/fracture-multiplatform test        # vitest
scripts/ci/check-layout.sh --report             # layout guard
```

Stage map and hookah ownership: [docs/quality.md](docs/quality.md). `scripts/check.sh` is unchanged as the full gate.

Android unit tests run through Gradle in `apps/fracture-multiplatform/gen/android` (`:app:testUniversalDebugUnitTest`).

## Layout rule

- At most **4 tracked files per directory** (subdirectories not counted; `mod.rs`, `index.ts` and tests count).
- Exemptions only via `scripts/ci/layout-allow.txt`; do not add lines without maintainer approval.
- Group code into packages by feature or domain, never `utils`/`helpers`/`misc`/`common` dumping grounds.
- Tests: Rust inline or `tests/<area>/main.rs`; TS colocated (`__tests__/` when the directory would exceed 4 files); Kotlin tests mirror packages.
- Cross-crate/cross-language constants (ports, tags, labels) live only in `crates/proxy-core/src/consts/`; TS reads `src/types/generated/consts.ts` via `@/shared/constants`; Kotlin reads `FractureConsts` with a parity test. Change a constant once in Rust and regenerate.
- FE layers: `app/` → `platforms/` → `features/` → `design-system/` + `shared/`. Imports go downward only; features expose `index.ts` (public API only); use the `@/` alias, no `../../..`.

## Architecture rules

- One owner per concern. Never re-derive in Kotlin/TS what Rust computed; pass typed values.
- Service state has one owner: the command actor in `proxy-service`. Mutations go through an `mpsc` channel; reads come from a cached `watch` snapshot. No lock held across I/O, process spawn, or HTTP.
- Every OS mutation is snapshot → apply → restore and idempotent; restore on disconnect, crash, SIGTERM/service stop and on startup.
- IPC is the trust boundary: authenticate the peer; never let client-supplied filesystem paths reach privileged code.
- Contract changes (IPC/serde/settings) land first in `proxy-core` types (TS is generated), then consumers follow.
- Single Xray pin: `build/xray/pins/xray.txt` matches the xray-core version used by libXray.

## Code style

**Rust**
- Edition 2021; `cargo fmt`; `cargo clippy --workspace --all-targets -- -D warnings` clean.
- `thiserror` enums per crate; no `String` errors across crate boundaries. IPC errors carry a typed `IpcErrorKind`; the UI never matches on message text.
- No blocking process/FS/network calls in async fns; use `tokio::process` or `spawn_blocking`.
- `#[cfg(target_os)]` only at module boundaries, not inside functions.
- Files stay under ~600 lines of production code; split by responsibility.
- Unit tests next to code; contract tests in `crates/*/tests/`; pure builders (Xray config) get golden-JSON tests.
- serde: `rename_all = "snake_case"`; additive fields use `#[serde(default)]`; new enum variants must keep old config files loading (add a migration test).

**TypeScript / React**
- React 19 function components; strict TS; no `any`, no non-null `!` on external data, no `as` casts on IPC results (use generated types and guards).
- No effect-driven navigation: `useEffect` must not call `setScreen`/`setStep`. Use user events or a single reducer transition.
- State machines via `useReducer` with discriminated unions; pure selectors for derived values. One source of truth per fact.
- Hooks stay under ~300 lines. IPC wrappers live only in `src/shared/ipc/tauri.ts`; the mock in `src/shared/ipc/mock.ts` must simulate transitional states.
- Never swallow listener/IPC errors silently: `console.warn` with the `[fracture]` prefix and fall back explicitly.
- Tests: vitest + jsdom; reducers/selectors unit-tested exhaustively; screens mounted with mock IPC.

**Kotlin (Android)**
- minSdk 28; remove dead `SDK_INT < 28` branches when touching a file.
- Call `libXray.LibXray.*` directly; no reflection over compile-time-linked libraries.
- Lifecycle on a named single-thread executor; sampling on a `HandlerThread`/executor; main thread only for UI and notifications. `startForeground` first in `onStartCommand(START)`; `stopSelfResult(startId)`.
- `SharedPreferences.commit()` only on background executors where ordering matters.
- Unit tests under `gen/android/app/src/test/java/io/fracture/client/` (JUnit4); no tautological tests.

**UI**
- Follow `docs/design/DESIGN.md`. Interactive elements get the shared focus ring; never `outline: none` without a replacement. Touch targets ≥ 44px.
- Respect `prefers-reduced-motion`; use existing motion tokens only.

## Commits and releases

- [Conventional Commits](https://www.conventionalcommits.org/) (`feat(service): …`, `fix(ui): …`, `refactor(core): …`, `docs: …`, `chore(ci): …`); one logical change per commit/PR.
- Move files with `git mv`. Never commit subscription URLs, credentials, signing material or machine-specific paths.
- Versioning is SemVer with a single source (`[workspace.package] version`); use `scripts/release/bump-version.sh` and gate with `scripts/ci/check-version.sh`.
