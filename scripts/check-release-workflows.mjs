#!/usr/bin/env node
// T29 (plan 04 Task 7) structure guard: the beta/stable release pipelines
// and their runbook must keep the properties SPEC success criterion 7 and
// plan 04 Task 7 require. Pure text checks (no YAML parser dep), scoped
// to the properties that matter. This script — not actionlint — is the
// gate for these properties; it runs in CI (`check` job) and in
// `check:full`. No workflow-syntax linter is wired.
// Run: node scripts/check-release-workflows.mjs
import { readFileSync } from "node:fs";

const failures = [];
const check = (ok, msg) => {
  if (!ok) failures.push(msg);
};
const load = (p) => {
  try {
    return readFileSync(p, "utf8");
  } catch {
    failures.push(`missing file: ${p}`);
    return "";
  }
};
const lines = (s) => s.split("\n").map((l) => l.trim());
// Comment-free text, for negative checks: a comment may name the thing a
// check forbids (pointing out why it is forbidden) without using it.
const code = (s) => s.split("\n").filter((l) => !l.trim().startsWith("#")).join("\n");

const release = load(".github/workflows/release.yml");
const docker = load(".github/workflows/docker.yml");
const doc = load("docs/release.md");
const ci = load(".github/workflows/ci.yml");
const rl = lines(release);
const dl = lines(docker);
const cil = lines(ci);

// No unpinned third-party actions in the new workflows (exact tags only).
// dtolnay/rust-toolchain@stable is branch-pinned by design (see ci.yml).
const PIN_EXEMPT = new Set(["dtolnay/rust-toolchain@stable"]);
for (const [name, ls] of [
  [".github/workflows/release.yml", rl],
  [".github/workflows/docker.yml", dl],
  [".github/workflows/ci.yml", cil],
]) {
  for (const l of ls) {
    const m = l.match(/uses:\s*([^\s#]+)/);
    // SHA-pinned actions are immutable (stronger than a version tag).
    const is_sha_pin = m && /@[0-9a-f]{40}$/.test(m[1]);
    if (m && !PIN_EXEMPT.has(m[1]) && !is_sha_pin && !/@v\d+\.\d+\.\d+$/.test(m[1])) {
      failures.push(`${name}: unpinned action '${m[1]}' (exact @vX.Y.Z required)`);
    }
  }
}

// release.yml — triggers: staging → beta; main / v* tag → stable.
check(rl.includes("branches: [staging, main]"), "release.yml: must trigger on push to staging (beta) and main (stable)");
check(rl.includes("tags: ['v*']"), "release.yml: must trigger on tags v* (stable)");
check(rl.includes("channel: ${{ (github.ref_type == 'tag' || github.ref_name == 'main') && 'stable' || 'beta' }}"),
  "release.yml: must derive channel stable/beta from ref");
check(rl.includes("if: needs.vars.outputs.channel == 'stable'"),
  "release.yml: GitHub Release step must be gated to stable only");
check(release.includes("gh release create") || release.includes("action-gh-release"),
  "release.yml: stable must create a GitHub Release");
check(release.includes("sha256sum"), "release.yml: must publish sha256 checksums");
check(release.includes("binaries-${{ matrix.target }}") || release.includes("binaries-${{matrix.target}}"),
  "release.yml: must upload per-target binary artifacts");
check(release.includes("x86_64-unknown-linux-musl") && release.includes("aarch64-unknown-linux-musl"),
  "release.yml: beta/stable must build musl x86_64 + aarch64");
// Gate: builds reuse the check:* gates before packaging.
for (const gate of ["npm run check:fast", "npm run check:task"]) {
  check(release.includes(gate), `release.yml: must gate on '${gate}'`);
}
check(release.includes("embed-ui"), "release.yml: binaries must embed the UI (--features embed-ui)");
check(release.includes("setup-node") && release.includes("npm ci"),
  "release.yml: must build the UI with npm ci before embedding");
// C dependencies (ring via cc-rs) need the native musl compiler on the
// per-arch runner; a glibc cross gcc does not satisfy cc-rs's lookup.
check(release.includes("musl-dev") && release.includes("musl-tools"),
  "release.yml: must install the musl C toolchain (musl-dev/musl-tools) for ring/cc-rs");
check(!release.includes("gcc-aarch64-linux-gnu"),
  "release.yml: must not use the glibc aarch64 cross gcc for musl targets");

// docker.yml — GHCR publish: beta from staging; stable + version from main/tag.
check(dl.includes("branches: [staging, main]"), "docker.yml: must trigger on push to staging (beta) and main (stable)");
check(dl.includes("tags: ['v*']"), "docker.yml: must trigger on tags v* (versioned image)");
check(docker.includes("ghcr.io"), "docker.yml: must publish to GHCR (ghcr.io)");
// ghcr.io requires lowercase repository names; github.repository keeps the
// owner's casing (IlmanNafi11) and the by-digest push fails to parse the ref.
check(!docker.includes("ghcr.io/${{ github.repository }}"),
  "docker.yml: must not build the image ref from github.repository (mixed-case owner)");
check(docker.includes("docker/login-action") || docker.includes("login-action"),
  "docker.yml: must log in to GHCR before push");
check(docker.includes("type=raw,value=beta,enable=${{ github.ref_name == 'staging' }}"),
  "docker.yml: staging push must tag image 'beta'");
check(docker.includes("type=raw,value=stable,enable=${{ github.ref_type == 'tag' || github.ref_name == 'main' }}"),
  "docker.yml: main push / v* tag must tag image 'stable'");
check(docker.includes("type=semver,pattern={{version}}"),
  "docker.yml: v* tag must also tag the image with the version");
// Multi-arch manifest: beta/stable tags must resolve on amd64 AND arm64 hosts.
check(docker.includes("linux/amd64"), "docker.yml: must publish linux/amd64 (multi-arch manifest)");
check(docker.includes("linux/arm64"), "docker.yml: must publish linux/arm64 (multi-arch manifest)");
check(!docker.includes("Dockerfile targets musl x86_64"), "docker.yml: stale single-arch comment — remove the x86_64-only note");
// PRs build-check the image (no push) so Dockerfile breakage fails
// review, not the release pipeline; publish stays push/tag-only.
check(dl.includes("pull_request:"), "docker.yml: must trigger a build-check on pull_request");
check(docker.includes("build-check:"), "docker.yml: must define a build-check job for PRs");
check(docker.includes("if: github.event_name == 'pull_request'"),
  "docker.yml: build-check job must be gated to pull_request events");
check(docker.includes("push: false"), "docker.yml: build-check must build without pushing");
check(docker.includes("if: github.event_name != 'pull_request'"),
  "docker.yml: publish job must be gated off pull_request events");
// Multi-arch is built natively, one architecture per runner, then merged:
// the first multi-arch publish compiled arm64 under QEMU in a single job and
// did not finish in 2h40m, while the same arm64 build takes ~2 min natively.
// Tags may only move in the merge job, and the merge must keep attestations.
check(docker.includes("ubuntu-24.04-arm"), "docker.yml: must build arm64 on a native ARM runner");
check(!code(docker).includes("setup-qemu-action"), "docker.yml: must not use QEMU emulation (native per-arch runners)");
check(docker.includes("push-by-digest=true"), "docker.yml: per-arch builds must push by digest; only the merge moves tags");
check(docker.includes("imagetools create"), "docker.yml: must merge with 'docker buildx imagetools create' (keeps provenance/SBOM)");
check(!code(docker).includes("docker manifest"), "docker.yml: must not use 'docker manifest create' (drops attestations)");
// Artifact names reject '/': naming the digest artifact from
// matrix.platform (linux/arm64) fails the upload after a green build.
check(!code(docker).includes("digests-${{ matrix.platform }}"),
  "docker.yml: digest artifact name must not use matrix.platform (contains '/')");
// Artifact file paths reject ':': naming the digest file with the full
// sha256:… form fails the upload after the by-digest push succeeded.
check(!code(docker).includes("digests/${{ steps.build.outputs.digest }}"),
  "docker.yml: digest file must be named by hex only (strip the sha256: prefix)");
check(docker.includes("@sha256:$"), "docker.yml: merge job must restore the sha256: prefix when rebuilding sources");
check(/\btimeout-minutes:/.test(docker), "docker.yml: jobs must bound wall-clock time with timeout-minutes");

// docs/release.md — the runbook T29 acceptance names.
for (const needle of ["staging", "beta", "stable", "vX.Y.Z", "GHCR", "breaking"]) {
  check(doc.toLowerCase().includes(needle.toLowerCase()), `docs/release.md: must document '${needle}'`);
}

// Dockerfile + entrypoint — runtime contract the published image needs:
// absolute-path CMD (the binary is copied to /fmcp, not on PATH), non-root
// USER, HEALTHCHECK against /health, and the entrypoint privilege-drop
// chown stays symlink-safe (--no-dereference). Regressions here crash-loop
// the container silently (found in the first /ship fan-out).
const dockerfile = load("Dockerfile");
const entrypoint = load("docker/entrypoint.sh");
const dfl = lines(dockerfile);
check(dfl.some((l) => l.startsWith('CMD ["/fmcp"')), "Dockerfile: CMD must use the absolute /fmcp path (binary is copied to /fmcp, not PATH)");
check(dfl.includes("USER fmcp"), "Dockerfile: must run as the unprivileged fmcp user");
check(dockerfile.includes("HEALTHCHECK"), "Dockerfile: must define a HEALTHCHECK");
check(dockerfile.includes("/fmcp health --url http://127.0.0.1:8080"), "Dockerfile: HEALTHCHECK must probe the service health command on 8080");
check(dockerfile.includes("embed-ui"), "Dockerfile: image binary must embed the UI (--features embed-ui)");
check(dockerfile.includes("TARGETARCH"), "Dockerfile: must derive musl target from TARGETARCH (multi-arch)");
check(!dfl.some((l) => l.includes("--target x86_64-unknown-linux-musl")), "Dockerfile: must not hardcode the x86_64 musl target");
check(entrypoint.includes("chown -R --no-dereference fmcp:fmcp"), "docker/entrypoint.sh: upgrade chown must stay --no-dereference (symlink-safe)");
check(entrypoint.includes('exec su fmcp'), "docker/entrypoint.sh: root start must drop privileges via su before exec");
check(entrypoint.includes('exec "$@"'), "docker/entrypoint.sh: non-root start must exec the CMD directly");

// ci.yml — coverage gate refs. On pull_request synchronize, event.before
// is the previous PR head, so the gate must prefer pull_request.base.sha
// (it once diffed one commit and passed with "no changed Rust lines").
check(ci.includes("BASE_REF: ${{ github.event.pull_request.base.sha || github.event.before }}"),
  "ci.yml: coverage BASE_REF must prefer pull_request.base.sha over event.before");
check(ci.includes("HEAD_REF: ${{ github.event.pull_request.head.sha || github.event.after || github.sha }}"),
  "ci.yml: coverage HEAD_REF must prefer pull_request.head.sha over event.after");
check(!code(ci).includes("event.before || github.event.pull_request.base.sha"),
  "ci.yml: coverage BASE_REF must not put event.before ahead of pull_request.base.sha");

if (failures.length > 0) {
  console.error(`release workflow check FAILED (${failures.length}):`);
  for (const f of failures) console.error(`  - ${f}`);
  process.exit(1);
}
console.log("release workflow check ok: release.yml + docker.yml + docs/release.md + Dockerfile + entrypoint");
