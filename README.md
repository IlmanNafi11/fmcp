# FMCP

FMCP is an MCP gateway bridge in one Rust binary: MCP clients (Claude Code, Cursor, Copilot, Codex,
VS Code) connect to a single FMCP endpoint, and FMCP forwards to registered upstream MCP servers.
It adds a **virtual MCP** layer (named tool subsets across upstreams) and **virtual keys**
(per-holder grants deciding exactly which servers and tools are visible and callable).

Status: under active development; see `SPEC.md` for the V1 contract and `tasks/plan.md` for the
task plan.

## Development

Toolchain is pinned via [mise](https://mise.jdx.dev/) (`mise.toml`; Rust stable, MSRV 1.88).
All Rust commands run through `mise exec --`; the npm scripts mirror the quality gates defined in
`CONSTRAINTS.md`.

```bash
mise exec -- cargo build --workspace
npm run check:fast   # fmt + clippy -D warnings + semgrep + gitleaks
npm run check:task   # check:fast + cargo test --workspace
npm run check:full   # check:task + cargo deny check + osv-scanner
```

Architecture rule: `rmcp` usage is confined to the `fmcp-mcp` crate (enforced by
`scripts/check-arch.sh` and `deny.toml` at review time).

## License

MIT — see [LICENSE](LICENSE).
