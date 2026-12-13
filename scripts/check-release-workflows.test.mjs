#!/usr/bin/env node
/**
 * Tests for check-release-workflows.mjs: the guard passes on minimal
 * fixture files satisfying every text check, and each targeted mutation
 * fails with a message naming the broken property. The guard resolves
 * files relative to CWD, so each test runs it in a temp fixture tree.
 */
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import assert from "node:assert/strict";

const guard = join(dirname(fileURLToPath(import.meta.url)), "check-release-workflows.mjs");

const GOOD = {
  ".github/workflows/release.yml": [
    "on:",
    "  push:",
    "    branches: [staging, main]",
    "    tags: ['v*']",
    "jobs:",
    "  vars:",
    "    outputs:",
    "      channel: ${{ (github.ref_type == 'tag' || github.ref_name == 'main') && 'stable' || 'beta' }}",
    "  build:",
    "    steps:",
    "      - uses: actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683 # v4.2.2",
    "      - run: npm run check:fast",
    "      - run: npm run check:task",
    "      - uses: actions/setup-node@v4.2.0",
    "      - run: npm ci",
    "      - run: cargo build --features embed-ui",
    "      - run: sudo apt-get install -y musl-dev musl-tools",
    "      - run: sha256sum binaries-x86_64-unknown-linux-musl",
    "      - run: echo binaries-${{ matrix.target }} x86_64-unknown-linux-musl aarch64-unknown-linux-musl",
    "      - name: Publish release",
    "        if: needs.vars.outputs.channel == 'stable'",
    "        run: gh release create v1",
    "",
  ].join("\n"),
  ".github/workflows/docker.yml": [
    "on:",
    "  push:",
    "    branches: [staging, main]",
    "    tags: ['v*']",
    "  pull_request:",
    "    branches: [staging, main]",
    "jobs:",
    "  build-check:",
    "    if: github.event_name == 'pull_request'",
    "    steps:",
    "      - run: echo push: false",
    "  publish:",
    "    if: github.event_name != 'pull_request'",
    "    steps:",
    "      - uses: docker/login-action@v3.3.0",
    "      - run: echo ghcr.io/example/fmcp",
    "      - run: echo type=raw,value=beta,enable=${{ github.ref_name == 'staging' }}",
    "      - run: echo type=raw,value=stable,enable=${{ github.ref_type == 'tag' || github.ref_name == 'main' }}",
    "      - run: echo type=semver,pattern={{version}}",
    "      - run: echo platforms linux/amd64,linux/arm64",
  ].join("\n"),
  ".github/workflows/ci.yml": [
    "jobs:",
    "  check:",
    "    steps:",
    "      - uses: actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683 # v4.2.2",
    "      - uses: jdx/mise-action@v2.0.0",
    "",
  ].join("\n"),
  "docs/release.md": "# Release\nstaging beta stable vX.Y.Z GHCR breaking\n",
  Dockerfile: [
    "FROM scratch",
    'CMD ["/fmcp", "serve"]',
    "USER fmcp",
    "HEALTHCHECK CMD /fmcp health --url http://127.0.0.1:8080",
    "# embed-ui",
    "ARG TARGETARCH",
    "RUN rustup target add ${FMCP_TARGET}",
    "",
  ].join("\n"),
  "docker/entrypoint.sh": [
    "#!/bin/sh",
    "chown -R --no-dereference fmcp:fmcp /data",
    "exec su fmcp -c \"$@\"",
    "exec \"$@\"",
    "",
  ].join("\n"),
};

function runGuard(mutate) {
  const dir = mkdtempSync(join(tmpdir(), "fmcp-release-guard-"));
  try {
    const files = { ...GOOD };
    if (mutate) mutate(files);
    for (const [rel, content] of Object.entries(files)) {
      const abs = join(dir, rel);
      mkdirSync(dirname(abs), { recursive: true });
      writeFileSync(abs, content);
    }
    const r = spawnSync(process.execPath, [guard], { cwd: dir, encoding: "utf8" });
    return { status: r.status, out: `${r.stdout}\n${r.stderr}` };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("passes on a minimal valid fixture tree", () => {
  const { status, out } = runGuard(null);
  assert.equal(status, 0, out);
  assert.match(out, /release workflow check ok/);
});

test("fails when a stable gate is removed from release.yml", () => {
  const { status, out } = runGuard((f) => {
    f[".github/workflows/release.yml"] = f[".github/workflows/release.yml"].replace(
      "if: needs.vars.outputs.channel == 'stable'",
      "# stable gate removed",
    );
  });
  assert.equal(status, 1);
  assert.match(out, /GitHub Release step must be gated to stable only/);
});

test("fails when an action is unpinned in docker.yml", () => {
  const { status, out } = runGuard((f) => {
    f[".github/workflows/docker.yml"] = f[".github/workflows/docker.yml"].replace(
      "docker/login-action@v3.3.0",
      "docker/login-action@main",
    );
  });
  assert.equal(status, 1);
  assert.match(out, /unpinned action 'docker\/login-action@main'/);
});

test("fails when Dockerfile drops the non-root USER", () => {
  const { status, out } = runGuard((f) => {
    f["Dockerfile"] = f["Dockerfile"].replace("USER fmcp", "USER root");
  });
  assert.equal(status, 1);
  assert.match(out, /must run as the unprivileged fmcp user/);
});

test("fails loudly when a required file is missing", () => {
  const { status, out } = runGuard((f) => {
    delete f["docker/entrypoint.sh"];
  });
  assert.equal(status, 1);
  assert.match(out, /missing file: docker\/entrypoint\.sh/);
});

test("fails when docker.yml drops the linux/arm64 platform", () => {
  const { status, out } = runGuard((f) => {
    f[".github/workflows/docker.yml"] = f[".github/workflows/docker.yml"].replace(
      "linux/amd64,linux/arm64",
      "linux/amd64",
    );
  });
  assert.equal(status, 1);
  assert.match(out, /must publish linux\/arm64 \(multi-arch manifest\)/);
});

test("fails when the Dockerfile hardcodes the x86_64 musl target", () => {
  const { status, out } = runGuard((f) => {
    f["Dockerfile"] = f["Dockerfile"].replace(
      "rustup target add ${FMCP_TARGET}",
      "rustup target add x86_64-unknown-linux-musl --target x86_64-unknown-linux-musl",
    );
  });
  assert.equal(status, 1);
  assert.match(out, /must not hardcode the x86_64 musl target/);
});

test("fails when docker.yml loses its PR build-check gate", () => {
  const { status, out } = runGuard((f) => {
    f[".github/workflows/docker.yml"] = f[".github/workflows/docker.yml"].replace(
      "if: github.event_name == 'pull_request'",
      "# gate removed",
    );
  });
  assert.equal(status, 1);
  assert.match(out, /build-check job must be gated to pull_request events/);
});

test("fails when an action is unpinned in ci.yml", () => {
  const { status, out } = runGuard((f) => {
    f[".github/workflows/ci.yml"] = f[".github/workflows/ci.yml"].replace(
      "jdx/mise-action@v2.0.0",
      "jdx/mise-action@main",
    );
  });
  assert.equal(status, 1);
  assert.match(out, /unpinned action 'jdx\/mise-action@main'/);
});

test("fails when the musl C toolchain is removed from release.yml", () => {
  const { status, out } = runGuard((f) => {
    f[".github/workflows/release.yml"] = f[".github/workflows/release.yml"].replace(
      "musl-dev musl-tools",
      "gcc-aarch64-linux-gnu",
    );
  });
  assert.equal(status, 1);
  assert.match(out, /must install the musl C toolchain/);
  assert.match(out, /must not use the glibc aarch64 cross gcc/);
});
