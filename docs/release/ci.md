# CI

The GitHub Actions workflows check source changes and build packages. See the [release procedure](RELEASING.md).

| Workflow | Trigger | Purpose |
| --- | --- | --- |
| `.github/workflows/ci.yml` | pull request, push to `main` | Quality gates (`./scripts/check.sh`), Rust and TypeScript tests, Android unit tests, unsigned installer builds, tunnel smoke jobs |
| `.github/workflows/auto-release.yml` | Successful push CI on the public default branch | Calculate version and changelog from Conventional Commits |
| `.github/workflows/release.yml` | Auto-release call or manual dispatch | Build desktop packages and signed Android packages, then publish the complete release with a signed desktop update manifest on auto-release |

Run the same gate locally before opening a pull request:

```bash
# repository root
./scripts/check.sh
```

The layout guard `scripts/ci/check-layout.sh` enforces the structure canon (at most four files per directory); see [AGENTS.md](../../AGENTS.md#layout-rule).

The lint job calls [`scripts/ci/quality-stages.sh`](../../scripts/ci/quality-stages.sh) for layout, fmt + shellcheck, generated-contract parity, `tsc`, and Vitest. Clippy, the version gate, workspace `cargo test`, and the Gradle unit-test task stay their own steps. Mutation and `hookah check` are local; see [quality stages](../quality.md).

## Release permissions

The planner computes metadata with a read token. The publication job signs the exact update manifest and uses a write token to create a GitHub Release. Only a green push to the repository's own main branch can start publishing. The workflow rechecks main before publication. Pull requests and manual package runs cannot publish.
