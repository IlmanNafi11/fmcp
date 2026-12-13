import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  buildConnectSnippets,
  resolveBaseUrl,
  TOKEN_PLACEHOLDER,
} from "../lib/connect.ts";

const ORIGIN = "http://localhost:8080";

describe("resolveBaseUrl", () => {
  test("override wins over public_base_url and origin (trimmed, trailing slash stripped)", () => {
    assert.equal(
      resolveBaseUrl({ public_base_url: "https://pub.example.com" }, "  https://mine.example.com/  ", ORIGIN),
      "https://mine.example.com",
    );
  });

  test("public_base_url wins over origin when override is blank", () => {
    assert.equal(
      resolveBaseUrl({ public_base_url: "https://pub.example.com/" }, "   ", ORIGIN),
      "https://pub.example.com",
    );
  });

  test("falls back to origin when neither override nor public_base_url is set", () => {
    assert.equal(resolveBaseUrl({ public_base_url: null }, "", ORIGIN), ORIGIN);
    assert.equal(resolveBaseUrl({ public_base_url: "  " }, "", ORIGIN), ORIGIN);
  });

  test("strips multiple trailing slashes but keeps the origin path intact", () => {
    assert.equal(
      resolveBaseUrl({ public_base_url: "https://pub.example.com///" }, "", ORIGIN),
      "https://pub.example.com",
    );
  });
});

describe("buildConnectSnippets", () => {
  const snippets = buildConnectSnippets("https://fmcp.example.com", ["alpha", "beta"]);
  const byId = new Map(snippets.map((s) => [s.id, s]));

  test("includes union streamable + sse entries for Claude Code, Cursor, VS Code, Codex", () => {
    for (const id of [
      "claude-code",
      "claude-code-sse",
      "cursor",
      "vscode",
      "codex",
    ]) {
      assert.ok(byId.has(id), `missing snippet ${id}`);
    }
  });

  test("Claude Code union snippet uses streamable http + bearer placeholder header", () => {
    const code = byId.get("claude-code")!.code;
    assert.match(code, /claude mcp add --transport http/);
    assert.match(code, /https:\/\/fmcp\.example\.com\/mcp\b/);
    assert.match(code, /--header "Authorization: Bearer fmk_/);
    assert.ok(code.includes(TOKEN_PLACEHOLDER));
  });

  test("Claude Code SSE variant points at /mcp/sse with http transport", () => {
    const code = byId.get("claude-code-sse")!.code;
    assert.match(code, /claude mcp add --transport http/);
    assert.match(code, /https:\/\/fmcp\.example\.com\/mcp\/sse/);
  });

  test("per-VMCP snippets address /mcp/<slug> and /mcp/<slug>/sse", () => {
    assert.ok(byId.has("claude-code-alpha"));
    assert.match(byId.get("claude-code-alpha")!.code, /https:\/\/fmcp\.example\.com\/mcp\/alpha\b/);
    assert.ok(byId.has("claude-code-alpha-sse"));
    assert.match(
      byId.get("claude-code-alpha-sse")!.code,
      /https:\/\/fmcp\.example\.com\/mcp\/alpha\/sse/,
    );
    assert.ok(byId.has("cursor-beta"));
    assert.match(byId.get("cursor-beta")!.code, /https:\/\/fmcp\.example\.com\/mcp\/beta/);
    assert.ok(byId.has("codex-beta"));
  });

  test("Cursor snippet is mcpServers JSON with url + Authorization header (no type field)", () => {
    const parsed = JSON.parse(byId.get("cursor")!.code) as {
      mcpServers: Record<string, { url: string; headers?: Record<string, string> }>;
    };
    const entry = parsed.mcpServers.fmcp;
    assert.equal(entry.url, "https://fmcp.example.com/mcp");
    assert.equal(entry.headers?.Authorization, `Bearer ${TOKEN_PLACEHOLDER}`);
  });

  test("VS Code snippet is mcp.servers JSON with type http + url + headers", () => {
    const parsed = JSON.parse(byId.get("vscode")!.code) as {
      servers: Record<string, { type: string; url: string; headers?: Record<string, string> }>;
    };
    const entry = parsed.servers.fmcp;
    assert.equal(entry.type, "http");
    assert.equal(entry.url, "https://fmcp.example.com/mcp");
    assert.equal(entry.headers?.Authorization, `Bearer ${TOKEN_PLACEHOLDER}`);
  });

  test("Codex snippet is TOML with url and bearer_token_env_var (never a literal token)", () => {
    const code = byId.get("codex")!.code;
    assert.match(code, /\[mcp_servers\.fmcp\]/);
    assert.match(code, /url = "https:\/\/fmcp\.example\.com\/mcp"/);
    assert.match(code, /bearer_token_env_var = "FMCP_TOKEN"/);
  });

  test("Claude Code snippet shell-quotes name and URL (hostile base cannot inject)", () => {
    // /ship Low: `claude mcp add` interpolates into a shell command an
    // admin copy-pastes — a base with spaces/`;`/`$()` must stay one
    // single-quoted word, embedded `'` escaped as '\''.
    const hostile = buildConnectSnippets("https://x.example.com/a b;$(touch pwn)", []);
    const code = hostile.find((s) => s.id === "claude-code")!.code;
    assert.ok(
      code.includes("'https://x.example.com/a b;$(touch pwn)/mcp'"),
      `url must be one shell-quoted word: ${code}`,
    );
    assert.ok(code.includes("'fmcp'"), `name must be shell-quoted: ${code}`);
    const quote = buildConnectSnippets("https://x.example.com/it's", []);
    const quoted = quote.find((s) => s.id === "claude-code")!.code;
    assert.ok(
      quoted.includes("'https://x.example.com/it'\\''s/mcp'"),
      `embedded quote must use the '\\'' idiom: ${quoted}`,
    );
  });

  test("Codex TOML escapes quotes/backslashes in a hostile base URL", () => {
    // A base carrying `"` or `\` (hand-typed override) must not break
    // out of the TOML basic string and inject extra keys.
    const hostile = buildConnectSnippets('https://x.example.com/"\\', []);
    const code = hostile.find((s) => s.id === "codex")!.code;
    assert.match(code, /url = "https:\/\/x\.example\.com\/\\"\\\\\/mcp"/);
    assert.equal(
      (code.match(/bearer_token_env_var/g) ?? []).length,
      1,
      "injected key must not create a second bearer_token_env_var",
    );
  });

  test("every snippet contains the placeholder token shape and never a real-looking key", () => {
    for (const snippet of snippets) {
      assert.ok(snippet.code.includes("fmk_"), `${snippet.id} must carry the fmk_ placeholder`);
      assert.doesNotMatch(
        snippet.code,
        /fmk_[A-Za-z0-9]{16,}/,
        `${snippet.id} must never contain a real-looking token`,
      );
    }
  });

  test("base with trailing slash never double-slashes URLs", () => {
    const withSlash = buildConnectSnippets("https://fmcp.example.com/", ["alpha"]);
    for (const snippet of withSlash) {
      assert.doesNotMatch(snippet.code, /example\.com\/\//, `${snippet.id} double slash`);
    }
  });

  test("empty slug list returns only the union snippets", () => {
    const unionOnly = buildConnectSnippets("https://fmcp.example.com", []);
    assert.deepEqual(
      unionOnly.map((s) => s.id),
      ["claude-code", "claude-code-sse", "cursor", "vscode", "codex"],
    );
  });
});
