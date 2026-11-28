# Contributing

Thanks for helping. This project is licensed under [MPL-2.0](LICENSE); contributions are accepted under the same license. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Setup

Requirements: Rust (stable), Node.js with pnpm, and the submodules.

```bash
# repository root
git submodule update --init --recursive
cargo build --workspace
pnpm -C apps/fracture-multiplatform install
```

Platform notes, dev install scripts and the run/debug loop: [docs/development/setup.md](docs/development/setup.md). Problems: [troubleshooting](docs/development/troubleshooting.md).

## Before you open a pull request

```bash
# repository root
./scripts/check.sh
pnpm -C apps/fracture-multiplatform typecheck
pnpm -C apps/fracture-multiplatform test
```

UI changes also need the checks in [docs/development/manual-testing.md](docs/development/manual-testing.md).

## Commits and pull requests

- Use [Conventional Commits](https://www.conventionalcommits.org/): `feat(service): ...`, `fix(ui): ...`, `refactor(core): ...`, `docs: ...`, `chore(ci): ...`. The changelog is generated from them.
- Keep one logical change per pull request and fill in the pull request template.
- Move files with `git mv` so history follows them.
- Never commit subscription URLs, credentials or signing material.

## Code structure

- At most 4 files per directory; group code into packages by feature or domain, not by kind (no `utils`/`helpers` dumping grounds).
- Shared constants (ports, tags, service labels, socket names) live in one place, `proxy-core::consts`, and are generated outward to TypeScript and Kotlin.
- Tauri Rust sources live apart from the TypeScript UI.

The full layout rules are in [AGENTS.md](AGENTS.md#layout-rule). Architecture: [docs/architecture/overview.md](docs/architecture/overview.md).

## Code style

Rust, TypeScript, Kotlin and UI conventions are maintained in one place: [AGENTS.md](AGENTS.md#code-style).

## Security issues

Report privately, see [SECURITY.md](SECURITY.md).
