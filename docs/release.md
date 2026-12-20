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

**OAuth callback log redaction:** the global callback carries provider
`code` and CSRF `state` in its query string. Configure every TLS reverse proxy,
access log, APM agent, and request-tracing layer to omit or redact the query
string for `/api/oauth/callback`; never retain or export those parameter
values. FMCP's application callback logs do not include the raw query string.

**Gate coverage limits:** `check:fast` / `check:task` / `check:full` never
touch the live network — managed-runtime downloads are exercised only
against loopback fixtures and pinned-digest fakes, so a broken upstream
host, TLS drift, or a catalog URL that moved is invisible to the gate.
Before promoting `staging` → `main`, run the Docker smoke against a
real image with downloads enabled (a first-connect STDIO record must
provision its runtime from the official host) and confirm the beta
image boots and serves `/health` on both architectures reachable from
the promotion host. Never promote on gate-green alone.

Docker tags (`:beta`, `:stable`, `:vX.Y.Z`) are **multi-arch manifests**
(`linux/amd64` + `linux/arm64`): `docker pull`/`docker run` resolve the
right image for the host architecture automatically — no per-arch tag to
pick. The Dockerfile derives its musl target from BuildKit's `TARGETARCH`
(amd64 → `x86_64-unknown-linux-musl`, arm64 → `aarch64-unknown-linux-musl`);
local single-arch builds can pin it with
`--build-arg FMCP_TARGET=<target-triple>`.

Each architecture is built **natively**, on a runner of that architecture:
`linux/amd64` on `ubuntu-latest`, `linux/arm64` on `ubuntu-24.04-arm` (the
same runner `release.yml` uses for the arm64 binary). The per-arch jobs push
an untagged image by digest; a single `merge` job assembles the index with
`docker buildx imagetools create`, so provenance and SBOM attestations stay
attached. No QEMU emulation is used anywhere: the first multi-arch publish
built both platforms in one emulated job and did not finish within 2h40m.
`merge` is the only job that moves `:beta` / `:stable` / `:vX.Y.Z`, so a
failed per-arch build leaves the previous tag intact.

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

## Backup and restore

The state that matters lives in the data directory (`/data` in the image,
`data_dir` in `fmcp.toml` locally):

| File | Contents | Why it matters |
|------|----------|----------------|
| `fmcp.db` (+ `-wal` / `-shm`) | servers, virtual keys, grants, VMCPs, audit log | the registry and grants themselves |
| `secret.key` | encryption key for stored credentials | without it, the DB's encrypted secrets are unreadable |
| `fmcp.toml` | listen address, `data_dir`, `public_base_url` | deployment config |

| `runtimes/` (+ `stdio-homes/`) | managed STDIO runtime cache + per-server homes (see below) | **regenerable cache — outside the backup unit** |

**Managed runtime cache (`runtimes/`, `stdio-homes/`):** `runtimes/`
holds checksum-verified Node/uv/Bun installs downloaded on first STDIO
connect under `<arch>-<libc>/<runtime>/<version>/`; `stdio-homes/<server_id>/`
holds the per-server `HOME`/`TMPDIR` for managed spawns only. Both are
derived state: exclude them from backup snapshots (they re-download /
re-create on next connect), and never delete them automatically while
the service runs. Restoring a snapshot without them is correct — first
connect re-fetches. For offline deployments, pre-seed by copying a
populated `runtimes/` into the volume (`cp -a runtimes/ <volume>/`,
`.ok` markers intact) and set `FMCP_STDIO_RUNTIMES_ENABLED=false`. The
`.ok` marker carries the archive SHA-256; keep the runtime dir private
(`0700`) — write access to the cache can substitute binaries. Per-server
`HOME`/`TMPDIR` prevents accidental cross-talk between children, not a
malicious child running as the same user. The cache is single-writer:
run one `fmcp serve` per runtimes dir. Install locks are in-process
only, so a second writer on the same dir is **unsupported** — its
swap/sweep can race the first writer's rename and corrupt the cache,
not merely cause a re-download.

**Defaults and residual trust (accepted at ship):** managed downloads
are **on by default** (`stdio_runtimes_enabled` / `FMCP_STDIO_RUNTIMES_ENABLED`),
so the first connect of a catalog STDIO record (`npx`, `uvx`, `python3`,
…) downloads pinned, checksum-verified third-party code from official
upstream release hosts and executes it — deliberate operator opt-out is
`FMCP_STDIO_RUNTIMES_ENABLED=false` (cached installs still honored).
The `python`/`python3` shims delegate to the pinned `uv` binary with
interpreter downloads disabled (`UV_PYTHON_DOWNLOADS=never`,
`--no-managed-python`): they use only an already-provisioned
interpreter (host `python3` on PATH or a pre-seeded uv-managed
interpreter in the per-server home) and fail closed (parked
`Unavailable` backoff) when none exists. No unpinned interpreter is
fetched at spawn time, so the pinned catalog remains the only code
channel. The cache root must be a plain, euid-owned directory with no
group/other write bits (refused otherwise - see the F1 gate in
`crates/fmcp-mcp/src/connect/runtime/mod.rs`); per-server stdio homes
are created `0700` and symlinked home components are refused.

### Bumping a pinned runtime catalog entry

Releases pin exact runtime versions + SHA-256 per `(arch, libc)` in
`crates/fmcp-mcp/src/connect/runtime/mod.rs` (Node, uv, Bun). To bump one
entry (e.g. Node):

1. Download the new official artifacts for every supported
   `(arch, libc)` and record their SHA-256 (`sha256sum`); keep the
   allowlisted official URLs, update the version string.
2. Respect real gaps: do **not** fabricate an aarch64-musl Node entry
   (upstream publishes none; arm64-musl Node must stay absent) — a parked
   (`failed`) combination gets a curated reason, not a 404 at fetch time.
3. Update the pin tests in the same module (version/asset-count
   assertions), never by weakening them.
4. Gate: `cargo test -p fmcp-mcp connect::runtime` and `cargo deny check`
   green (new archive deps are pinned exact; if a dep fails `cargo deny`,
   drop that runtime from the catalog — never weaken `deny.toml`).
5. Announce per "Announcing a breaking change" above if available
   `(arch, libc)` combinations shrink.

**The DB without `secret.key` is useless, and vice versa.** Always snapshot
all three files together, with the same timestamp.

### Before every upgrade

1. Stop the service (or checkpoint the WAL, see below) so the snapshot is
   transactionally consistent.
2. Snapshot the whole data directory:

   ```bash
   tar -czf fmcp-data-$(date +%F).tar.gz -C /data .
   ```

3. Keep the snapshot off the host (object storage / another machine) and
   retain at least the previous release's snapshot.

**Upgrading an existing Docker deployment (pre-`USER fmcp` images):**
volumes created by root-running images are root-owned. New images run
as `fmcp` and cannot read the root-owned `secret.key` (0600) or write
the SQLite WAL — the container crash-loops. Two supported paths:

1. **Automatic**: start the new container once as root
   (`docker run --user root …`). The entrypoint `chown`s the data dir
   to `fmcp` and drops privileges before exec'ing the server. Verify
   `/health`, then remove `--user root`.
2. **Manual**: `chown -R fmcp:fmcp /data` on the volume (host-side, with
   the service stopped), then start normally.

Rolling back to a root-running image afterwards is safe: root reads
files owned by any user.

WAL note: SQLite runs in WAL mode. If you snapshot while the service is
running, checkpoint first so recent commits are folded into `fmcp.db`
instead of only living in `fmcp.db-wal`:

```bash
sqlite3 /data/fmcp.db 'PRAGMA wal_checkpoint(TRUNCATE);'
```

(Stopping the service cleanly checkpoints on shutdown; a raw copy of a
running data dir that skips `-wal`/`-shm` can silently lose the newest
commits.)

### Restore

1. Stop the service.
2. Replace the data directory contents with the snapshot (all three files).
3. Start the service; verify `/health` and the admin UI, then spot-check a
   server connect and a virtual-key call.

## Rollback runbook

Rollback has two independent halves: the **binary/image** and the **data**.
Roll them back together — a new binary against a migrated DB (or an old
binary against a DB written by a newer schema) is the usual failure mode.

### 1. Roll back the binary (by digest, never by mutable tag)

`:stable` and `:beta` move; digests do not. Resolve the digest of the last
known-good image and redeploy exactly that:

```bash
# find the digest that was running before the bad release
docker inspect --format '{{index .RepoDigests 0}}' fmcp:stable
docker pull ghcr.io/ilmannafi11/fmcp@sha256:<previous-digest>
docker run -d --name fmcp \
  ghcr.io/ilmannafi11/fmcp@sha256:<previous-digest>
```

For a bare-binary install, download the previous release's
`fmcp-x86_64-unknown-linux-musl` from the GitHub Release, verify it with the
bundled `.sha256`, and reinstall it over the broken binary.

### 2. Roll back the data (only if the upgrade migrated it)

If the bad version already applied migrations, restore the pre-upgrade
snapshot taken by the backup procedure above (stop → restore all three
files → start). If the upgrade was code-only and no migration ran, keep the
current data dir — but confirm no migration ran before assuming this.

### 3. Rotate secrets exposed by the incident

If the rollback followed a suspected compromise (not just a bad deploy):

1. Rotate every upstream credential stored in FMCP (API keys, OAuth client
   secrets) at the upstream provider, then re-enter them in the admin UI.
2. Revoke all virtual keys issued before the incident and reissue; keys are
   the bearer credentials clients use, so treat them as burned until
   reissued:

   ```bash
   # per key, in the admin UI: Virtual Keys -> Revoke
   # (or DELETE /api/virtual-keys/<id> with an admin token)
   ```

3. If `secret.key` itself may have leaked, generate a new one and re-enter
   stored credentials — existing encrypted values cannot be decrypted under
   a new key, so the DB alone does not carry over.

### 4. Verify the rollback

- `GET /health` returns OK on the rolled-back instance.
- Admin UI loads; server list shows connected upstreams.
- One virtual-key MCP call succeeds end to end.
- Record the incident (bad digest, restored snapshot, rotated secrets) in
  the release notes / changelog so the next promotion skips the bad build.
