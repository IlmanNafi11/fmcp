# Feature: CLI and STDIO bridge

The `fmcp` binary's non-server subcommands and the bridge for
STDIO-only MCP clients.

## Sub-features

- `fmcp serve [--config]` (the harness target).
- `fmcp admin create --email … [--password-stdin]`.
- `fmcp health --url <base>`: exit 0 healthy, 1 otherwise.
- `fmcp stdio --url --key [--slug] [--allow-cidrs]`: newline JSON-RPC on
  stdin/stdout, `Mcp-Session-Id` reused, session DELETEd on stdin EOF,
  diagnostics on stderr only. `--slug` validates `[a-z0-9-]{1,40}`
  without leading/trailing/double hyphen; `--allow-cidrs` accepts a
  comma-separated CIDR list and mirrors `FMCP_UPSTREAM_ALLOW_CIDRS`.

## How to get to it (user POV)

A terminal: `fmcp health --url http://127.0.0.1:8080`, or a client
config `command: fmcp, args: [stdio, --url, …, --key, fmk_…]`.

## Driving it with the harness

`bash .verify/drive/api.sh`:

- `fmcp health --url $BASE` exits 0;
- a scripted JSON-RPC session piped through `fmcp stdio` lists the
  granted tool.

## Gotchas

- The bridge tears the session down on stdin EOF, so messages piped all
  at once race the last response: the drive keeps stdin open between
  messages (sleep) and only then closes.
- stdout is the MCP channel: parse only stdout, send diagnostics to
  stderr (`2>/dev/null` in the drive).
- `admin create` is repeatable: only a duplicate email conflicts; a
  different email succeeds on a populated directory. Only `serve`'s env
  seeding (`FMCP_ADMIN_EMAIL` / `FMCP_ADMIN_PASSWORD`, used by the
  feature-map fixture) skips when admins already exist; the redirect
  helper harness creates its admin with `admin create --password-stdin`.
