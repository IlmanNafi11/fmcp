# FMCP Plan — Vertical Slicing of SPEC V1

Source of truth: `SPEC.md`, `docs/superpowers/specs/2026-12-09-fmcp-design.md`, `docs/superpowers/plans/2026-12-09-fmcp-plan-series.md`, `docs/superpowers/plans/2026-12-09-fmcp-plan-01-foundations.md`, `docs/superpowers/plans/2026-12-09-fmcp-plan-02-upstreams.md`, `docs/superpowers/plans/2026-12-09-fmcp-plan-03-virtual-mcp-inbound.md`, `docs/superpowers/plans/2026-12-09-fmcp-plan-04-ui-packaging-release.md`, `CONSTRAINTS.md`.

Rules that apply: no new suppression comments; no unimplemented stubs; no skipped/deleted tests without a reason; no secrets in source; do not weaken `CONSTRAINTS.md`; changing a pinned dependency (`rmcp`, `sse-stream`, `reqwest`, …) requires user confirmation.

Scope decision (read-only plan, no code written): the repo is scaffolding only (empty crate skeletons). The four plans are the blueprint. No issue tracker is designated in the project rules, so the task list target is `tasks/todo.md`.

## Dependency graph (high level)

```mermaid
graph TD
    T1[Plan 01 foundations] --> T2 --> T3 --> T4 --> T5 --> T6
    T7 --> T8 --> T9 --> T10 --> T11 --> T12 --> T13
    T14 --> T15 --> T16
    T9 --> T17
    T16 --> T17
    T17 --> T18, T19, T20
    T21 --> T22
    T23 --> T24, T25, T26, T27 --> T28 --> T29
```

Task-level edges (task depends on the tasks its plan lists as files/Modify, plus plan order):

- T1 → T2 (store patterns from foundation first)
- T2 → T3 (store patterns from foundation first)
- T3 → T4 (store migrations used by later tasks)
- T4 → T5 (auth/session used by HTTP server)
- T5 → T6 (server endpoints used by binary)
- T7 → T8 (domain types from fmcp-mcp)
- T8 → T9 (store registry used by connectors)
- T9 → T10 (connectors used by OAuth)
- T10 → T11 (oauth creds used by supervisor)
- T9, T10, T11 → T12 (upstream runtime used by REST)
- T12 → T13 (catalog entries reference server slugs)
- T14 → T15 (schema types from store)
- T15 → T16 (pure matcher used by auth/routes)
- T14, T15 → T16 (virtual key store + matcher used by auth)
- T11, T16, T14 → T17 (inbound tools need upstream connections + key scope)
- T17 → T18, T19 (client error abstraction + relay depend on inbound handler)
- T17 → T20 (stdio bridge uses key auth + union)
- T20 → T21 (end-to-end criteria 1–2 need virtual MCP + key scope + stdio)
- T11, T17 → T22 (benchmark measures layer-2 proxy path)
- T6, T16 → T23 (UI consumes admin API + virtual key auth)
- T23 → T24, T25, T26, T27
- T27 → T28 (Docker image needs embed + Makefile)
- T28 → T29 (release needs docker)

## Task List (ordered index)

Index of tasks; full detail (files, acceptance criteria, verification steps) is in `tasks/todo.md`.

| ID | Task | Depends on |
|----|------|------------|
| T1 | Workspace skeleton, CI check, config/error types | — |
| T2 | Crypto — secret key, AES-256-GCM, argon2 | T1 |
| T3 | Store — migrations, app_meta, admin_users, sessions | T1, T2 |
| T4 | Auth service — login, sessions, login throttle | T3 |
| T5 | HTTP server — router, middleware, admin endpoints | T4 |
| T6 | Binary `fmcp` — serve, admin create, boot seeding | T5 |
| T7 | `fmcp-mcp` crate — domain types, traits, error mapping | T1 |
| T8 | Store registry — mcp_servers CRUD, secrets encrypted | T7 |
| T9 | Connectors — streamable HTTP, SSE, STDIO | T8 |
| T10 | OAuth2 — client credentials & code+PKCE, encrypted store | T9, T8 |
| T11 | Supervisor — status, health, reconnect, tool cache | T9, T10 |
| T12 | REST mcp-servers — CRUD, test, status, oauth routes | T11 |
| T13 | Built-in catalog — 6 entries seeded | T12 |
| T14 | Store — virtual MCP, virtual keys, grants tables | T3 |
| T15 | Pure matcher + tool view resolution | T14, T1 |
| T16 | Virtual key auth + key/vmcp admin routes | T14, T15 |
| T17 | Inbound MCP — Streamable HTTP + SSE (union & per-slug) | T11, T16 |
| T18 | Client error abstraction (keyed-token filter) | T17 |
| T19 | Relay server-initiated (sampling/elicitation/roots/notifications) | T17 |
| T20 | STDIO bridge subcommand | T17 |
| T21 | End-to-end acceptance (success criteria 1–2) | T20 |
| T22 | Benchmark — proxy overhead | T11, T17 |
| T23 | UI scaffold + auth flow | T6, T16 |
| T24 | Servers page | T23, T12 |
| T25 | Virtual MCP + Virtual Keys pages | T23, T16 |
| T26 | Logs + Health page | T23, T11 |
| T27 | Embed + SPA fallback + Makefile | T23 |
| T28 | Docker image | T27 |
| T29 | Release pipeline (beta/stable) | T28 |
| T30 | Final V1 acceptance checklist | T24, T25, T26, T29 |

## Checkpoints (between phases)

- Checkpoint 1 — after T6 (foundations complete): binary boots, admin create/login work, `/health` serves, secrets boot correctly.
- Checkpoint 2 — after T13 (upstream phase complete): registry CRUD, three transport connectors, OAuth2, supervisor status/reconnect, and built-in catalog all work against in-process mock upstreams.
- Checkpoint 3 — after T20 (virtual phase complete): virtual MCP per key scope, inbound Streamable HTTP + legacy SSE, sampling/elicitation/roots relay, client error abstraction, and stdio bridge are testable end to end.
- Checkpoint 4 — after T22 (benchmark): proxy-overhead bench exists and README records results; layer-2 overhead target (< 5 ms p99, mean < 2 ms) is documented.
- Checkpoint 5 — after T30 (final V1 acceptance): full manual checklist (GitHub/Notion/Context7 onboarding, key scope, docker run, release channels) is recorded.
