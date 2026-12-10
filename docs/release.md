# Release runbook (plan 04 Task 7 / T29)

FMCP ships two channels from the branch model `dev → staging → main`:

| Channel | Trigger | Binaries | Docker (GHCR) | GitHub Release |
|---------|---------|----------|---------------|----------------|
| beta | push to `staging` | musl x86_64 + aarch64, per-target artifacts with `.sha256` | `ghcr.io/ilmannafi11/fmcp:beta` | none |
| stable | push to `main` or tag `vX.Y.Z` | same artifacts, checksums verified before attach | `:stable` (+ `:vX.Y.Z` on tags) | yes, with changelog |

Pipelines: `.github/workflows/release.yml` (binaries + GitHub Release) and
`.github/workflows/docker.yml` (GHCR image). Both gate on
`npm run check:fast` and `npm run check:task` before packaging; binaries embed
the UI (`--features embed-ui`, built with `npm ci`).

## Cutting a stable release

1. Merge `staging` into `main` (or push the release commit to `main`).
2. Tag the release: `git tag vX.Y.Z && git push origin vX.Y.Z` (matches the
   workspace version in `Cargo.toml`).
3. CI builds both musl targets, verifies `.sha256` files, and attaches
   `fmcp-x86_64-unknown-linux-musl`, `fmcp-aarch64-unknown-linux-musl` (each
   with its checksum) to the GitHub Release named `vX.Y.Z`. The release notes
   are generated from commit subjects since the previous tag.
4. `docker.yml` publishes `ghcr.io/ilmannafi11/fmcp:stable` and `:vX.Y.Z`.

A plain push to `main` without a tag also refreshes the `stable` binaries and
`:stable` image, attaching to the `v<workspace-version>` release if it exists.

## Beta

Pushing to `staging` publishes beta binaries (workflow artifacts, not a
GitHub Release) and the `:beta` image. Use beta to validate a change before
promoting `staging` → `main`.

## Announcing a breaking change

Any change that breaks the public contract — `/api/*` response shapes,
migration behavior, config keys, MCP wire behavior, or a pinned dependency
bump (`rmcp`, `sse-stream`, `reqwest`, …) — is a breaking change:

1. Land it on `staging` first so it ships as beta and gets soaked.
2. Call it out in the PR description and the `main` merge commit.
3. Bump the version tag (`vX.Y.Z` → next minor/major per semver) so the
   GitHub Release notes and the `:vX.Y.Z` image make the break visible.
4. Note upgrade steps (migration, config change) in `docs/release.md` or the
   release notes before tagging.

Per `SPEC.md` ("Ask first"), changing the pinned `rmcp` version or the
release channels themselves needs owner confirmation.

## Verify an artifact

```bash
sha256sum -c fmcp-x86_64-unknown-linux-musl.sha256
docker pull ghcr.io/ilmannafi11/fmcp:stable
```
