/**
 * Connect-guide snippet builders (pure).
 *
 * URLs mirror the inbound mounts in `fmcp-server::mount`: streamable
 * HTTP at `{base}/mcp` (union) and `{base}/mcp/{slug}` (per VMCP),
 * legacy SSE at `{base}/mcp/sse` and `{base}/mcp/{slug}/sse`.
 *
 * Snippet shapes are verified against current client docs:
 * - Claude Code: `claude mcp add --transport http <name> <url>
 *   --header "Authorization: Bearer …"` (code.claude.com/docs/en/mcp).
 *   SSE servers use `--transport http` too — the `/sse` URL selects
 *   the legacy endpoint server-side.
 * - Cursor: `~/.cursor/mcp.json` `mcpServers` entry with `url` +
 *   `headers` and no `type` field (cursor.com/docs/mcp).
 * - VS Code: `.vscode/mcp.json` `servers` entry with `"type": "http"`
 *   + `url` + `headers` (code.visualstudio.com/docs/agents/reference/mcp-configuration).
 * - Codex: `~/.codex/config.toml` `[mcp_servers.<name>]` with `url`
 *   and `bearer_token_env_var` (developers.openai.com Codex docs) —
 *   the token travels via env var, never literally in the snippet.
 *
 * Only the placeholder token is ever emitted; a real key is created
 * per-user and pasted in by hand.
 */
export const TOKEN_PLACEHOLDER = "fmk_<your-virtual-key>";

export interface ConnectSnippet {
  id: string;
  title: string;
  code: string;
}

export type ConfigLanguage = "shell" | "json" | "toml";

/** One Dashboard Connect block: client label, file path and copied text. */
export interface DashboardConfig {
  id: "claude-code" | "cursor" | "vscode" | "codex";
  client: string;
  path: string;
  language: ConfigLanguage;
  code: string;
}

function trimBase(base: string): string {
  return base.trim().replace(/\/+$/, "");
}

/**
 * Resolve the public origin guides are built on: `public_base_url`
 * from `/api/me` (trimmed, trailing `/` stripped) when set, else the
 * page origin. There is no override argument or storage (ADR-012).
 */
export function resolveBaseUrl(
  me: { public_base_url: string | null },
  origin: string,
): string {
  if (me.public_base_url !== null) {
    const trimmed = trimBase(me.public_base_url);
    if (trimmed.length > 0) return trimmed;
  }
  return trimBase(origin);
}

/**
 * POSIX shell single-quoting for values interpolated into the Claude
 * Code snippet. Single quotes preserve everything literally except
 * `'` itself, which closes/reopens around an escaped quote
 * (`'\''`) — the standard idiom. Name is a validated slug in
 * practice; URL comes from config and must not break out.
 */
function shellQuote(value: string): string {
  return `'${value.replace(/'/g, "'\\''")}'`;
}

function claudeCode(name: string, url: string): string {
  return [
    `claude mcp add --transport http ${shellQuote(name)} \\`,
    `  ${shellQuote(url)} \\`,
    `  --header "Authorization: Bearer ${TOKEN_PLACEHOLDER}"`,
  ].join("\n");
}

function cursorJson(name: string, url: string): string {
  return JSON.stringify(
    {
      mcpServers: {
        [name]: {
          url,
          headers: { Authorization: `Bearer ${TOKEN_PLACEHOLDER}` },
        },
      },
    },
    null,
    2,
  );
}

function vscodeJson(name: string, url: string): string {
  return JSON.stringify(
    {
      servers: {
        [name]: {
          type: "http",
          url,
          headers: { Authorization: `Bearer ${TOKEN_PLACEHOLDER}` },
        },
      },
    },
    null,
    2,
  );
}

/**
 * TOML basic-string escaping for values interpolated into the Codex
 * snippet. Slugs come from `is_valid_slug` (bare-key safe) and the
 * base URL from the deployment origin, but a base carrying `"` or
 * `\` must not break out of the quoted string — escape the TOML
 * basic-string specials.
 */
function tomlBasicString(value: string): string {
  return value
    .replace(/\\/g, "\\\\")
    .replace(/"/g, '\\"')
    .replace(/\n/g, "\\n")
    .replace(/\r/g, "\\r")
    .replace(/\t/g, "\\t");
}

function codexToml(name: string, url: string): string {
  // `[mcp_servers.<name>]`: a dotted name would split into nested
  // tables, and a name with `"`/`]` would break out of the header.
  // Bare keys stay bare (every server-validated slug qualifies, so
  // the standard snippet is unchanged); anything outside the bare
  // charset is quoted as a TOML basic string.
  const key = /^[A-Za-z0-9_-]+$/.test(name) ? name : `"${tomlBasicString(name)}"`;
  return [
    `# export FMCP_TOKEN=${TOKEN_PLACEHOLDER}`,
    `# FMCP_TOKEN must be exported in the shell that starts Codex`,
    `[mcp_servers.${key}]`,
    `url = "${tomlBasicString(url)}"`,
    `bearer_token_env_var = "FMCP_TOKEN"`,
  ].join("\n");
}

/**
 * The four Dashboard Connect blocks for `base`, in spec order: Claude
 * Code (`shell`), Cursor (`~/.cursor/mcp.json`), VS Code
 * (`.vscode/mcp.json`) and Codex (`~/.codex/config.toml`), all against
 * the union endpoint `<base>/mcp`.
 */
export function buildDashboardConfigs(base: string): DashboardConfig[] {
  const root = trimBase(base);
  const url = `${root}/mcp`;
  return [
    {
      id: "claude-code",
      client: "Claude Code",
      path: "shell",
      language: "shell",
      code: claudeCode("fmcp", url),
    },
    {
      id: "cursor",
      client: "Cursor",
      path: "~/.cursor/mcp.json",
      language: "json",
      code: cursorJson("fmcp", url),
    },
    {
      id: "vscode",
      client: "VS Code",
      path: ".vscode/mcp.json",
      language: "json",
      code: vscodeJson("fmcp", url),
    },
    {
      id: "codex",
      client: "Codex",
      path: "~/.codex/config.toml",
      language: "toml",
      code: codexToml("fmcp", url),
    },
  ];
}

/**
 * All connect snippets for `base` + one set per VMCP slug. Union
 * (all servers the key is granted) first, then per-VMCP endpoints.
 * SSE variants are Claude-Code-only: the other clients speak
 * streamable HTTP natively, and their SSE entries would just repeat
 * the URL shape with a different transport key.
 */
export function buildConnectSnippets(base: string, vmcpSlugs: string[]): ConnectSnippet[] {
  const root = trimBase(base);
  const snippets: ConnectSnippet[] = [
    {
      id: "claude-code",
      title: "Claude Code — all granted servers",
      code: claudeCode("fmcp", `${root}/mcp`),
    },
    {
      id: "claude-code-sse",
      title: "Claude Code — legacy SSE transport",
      code: claudeCode("fmcp-sse", `${root}/mcp/sse`),
    },
    {
      id: "cursor",
      title: "Cursor — ~/.cursor/mcp.json",
      code: cursorJson("fmcp", `${root}/mcp`),
    },
    {
      id: "vscode",
      title: "VS Code — .vscode/mcp.json",
      code: vscodeJson("fmcp", `${root}/mcp`),
    },
    {
      id: "codex",
      title: "Codex — ~/.codex/config.toml",
      code: codexToml("fmcp", `${root}/mcp`),
    },
  ];

  for (const slug of vmcpSlugs) {
    const name = `fmcp-${slug}`;
    snippets.push(
      {
        id: `claude-code-${slug}`,
        title: `Claude Code — virtual MCP “${slug}”`,
        code: claudeCode(name, `${root}/mcp/${slug}`),
      },
      {
        id: `claude-code-${slug}-sse`,
        title: `Claude Code — virtual MCP “${slug}” (SSE)`,
        code: claudeCode(`${name}-sse`, `${root}/mcp/${slug}/sse`),
      },
      {
        id: `cursor-${slug}`,
        title: `Cursor — virtual MCP “${slug}”`,
        code: cursorJson(name, `${root}/mcp/${slug}`),
      },
      {
        id: `codex-${slug}`,
        title: `Codex — virtual MCP “${slug}”`,
        code: codexToml(name, `${root}/mcp/${slug}`),
      },
    );
  }

  return snippets;
}
