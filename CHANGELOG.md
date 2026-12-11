# Changelog

All notable changes to FMCP are documented here. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Release channels and promotion (`dev` → `staging` → `main`) are described in
[`docs/release.md`](docs/release.md). Entries are grouped by GitHub Release
tag (`vX.Y.Z`); unreleased work accumulates under **Unreleased**.

## [Unreleased]

### Fixed

- **Docker runtime crash (`serve: not found`)**: the image copied the binary
  to `/fmcp` but `CMD ["serve", ...]` resolved through `PATH`, which does not
  contain `/`. `CMD` is now the absolute path
  `["/fmcp", "serve", "--config", "/data/fmcp.toml"]`, so a plain
  `docker run` starts the server.
- **Non-root container user**: the image now runs as an unprivileged `fmcp`
  user (`USER fmcp`) that owns `/data`; the entrypoint still writes the
  default config on first run. Base images (`node:22-alpine`, `rust:1-alpine`,
  `alpine:3`) are pinned to `@sha256` digests for reproducible builds.
- **Release gate exit 127**: `check:fast` failed in CI because `semgrep` was
  not on `PATH` (`mise install` provides uv, not the tool itself). The CI and
  release gate jobs now install semgrep with `uv tool install semgrep` and add
  `$HOME/.local/bin` to `GITHUB_PATH` before running the gate.
- **CI security hardening**: every `uses:` action is pinned to a full-length
  commit SHA; the `curl https://mise.run | sh` bootstrap in the release
  workflow is replaced by the pinned `jdx/mise-action`; workflows run with
  least-privilege permissions (only the GitHub Release job gets
  `contents: write`).

### Added

- **CI coverage jobs**: `ci.yml` now runs the embed-UI tests
  (`cargo test -p fmcp-server --features embed-ui --test embed_ui` after a UI
  build, previously never run in CI), the UI unit tests (`npm test`), and a
  `cargo llvm-cov` job gated by `scripts/coverage-gate.mjs`, which fails when
  changed Rust lines are covered below the 80% threshold in `CONSTRAINTS.md`.
- **Shared UI `Modal` component** (`ui/src/components/Modal.tsx`) used by the
  Servers, Virtual Keys, and Virtual MCP pages: backdrop click and Escape to
  close, initial focus on the close button, Tab focus-trap cycling, focus
  restore on unmount, `role="dialog"` / `aria-modal`. The pure trap math
  lives in `modalFocus.ts` with node:test coverage.
- **`make test-ui-unit`** target and a `"test"` script in `ui/package.json`
  (`node --test src/api/*.test.ts src/components/*.test.ts`).
- **Docs**: rollback runbook and backup/restore procedures in
  `docs/release.md`; deployment/security section in `README.md` (loopback by
  default, TLS-terminating reverse proxy required for non-loopback,
  `/data` backup warning, Docker quickstart).
