import assert from "node:assert/strict";
import { describe, test } from "node:test";

import {
  buildDashboardConfigs,
  resolveBaseUrl,
  TOKEN_PLACEHOLDER,
} from "../lib/connect.ts";

const ORIGIN = "http://localhost:8080";

describe("resolveBaseUrl", () => {
  test("public_base_url wins over origin (trimmed, trailing slash stripped)", () => {
    assert.equal(
      resolveBaseUrl({ public_base_url: "https://pub.example.com/" }, ORIGIN),
      "https://pub.example.com",
    );
  });

  test("falls back to origin when public_base_url is null or blank", () => {
    assert.equal(resolveBaseUrl({ public_base_url: null }, ORIGIN), ORIGIN);
    assert.equal(resolveBaseUrl({ public_base_url: "  " }, ORIGIN), ORIGIN);
  });

  test("strips multiple trailing slashes but keeps the origin path intact", () => {
    assert.equal(
      resolveBaseUrl({ public_base_url: "https://pub.example.com///" }, ORIGIN),
      "https://pub.example.com",
    );
  });
});

describe("buildDashboardConfigs", () => {
  const configs = buildDashboardConfigs("https://fmcp.example.com/");
  const byId = new Map(configs.map((config) => [config.id, config]));

  test("returns exactly four blocks in spec order with paths and languages", () => {
    assert.deepEqual(
      configs.map((config) => [config.id, config.client, config.path, config.language]),
      [
        ["claude-code", "Claude Code", "shell", "shell"],
        ["cursor", "Cursor", "~/.cursor/mcp.json", "json"],
        ["vscode", "VS Code", ".vscode/mcp.json", "json"],
        ["codex", "Codex", "~/.codex/config.toml", "toml"],
      ],
    );
  });

  test("Claude Code block is the three-line shell command with the placeholder", () => {
    assert.equal(
      byId.get("claude-code")!.code,
      [
        "claude mcp add --transport http 'fmcp' \\",
        "  'https://fmcp.example.com/mcp' \\",
        "  --header \"Authorization: Bearer fmk_<your-virtual-key>\"",
      ].join("\n"),
    );
  });

  test("Cursor block is mcpServers.fmcp with url and Authorization header", () => {
    assert.deepEqual(JSON.parse(byId.get("cursor")!.code), {
      mcpServers: {
        fmcp: {
          url: "https://fmcp.example.com/mcp",
          headers: { Authorization: `Bearer ${TOKEN_PLACEHOLDER}` },
        },
      },
    });
  });

  test("VS Code block is servers.fmcp with type http, url and headers", () => {
    assert.deepEqual(JSON.parse(byId.get("vscode")!.code), {
      servers: {
        fmcp: {
          type: "http",
          url: "https://fmcp.example.com/mcp",
          headers: { Authorization: `Bearer ${TOKEN_PLACEHOLDER}` },
        },
      },
    });
  });

  test("Codex block is TOML with url, env var and the two export comment lines", () => {
    const code = byId.get("codex")!.code;
    const lines = code.split("\n");
    assert.equal(lines[0], "# export FMCP_TOKEN=fmk_<your-virtual-key>");
    assert.equal(lines[1], "# FMCP_TOKEN must be exported in the shell that starts Codex");
    assert.match(code, /\[mcp_servers\.fmcp\]/);
    assert.match(code, /url = "https:\/\/fmcp\.example\.com\/mcp"/);
    assert.match(code, /bearer_token_env_var = "FMCP_TOKEN"/);
    assert.ok(!code.includes("fmk_<your-virtual-key>\n[") || code.includes("FMCP_TOKEN"));
  });

  test("every dashboard block carries only the placeholder and never a real token", () => {
    for (const config of configs) {
      assert.ok(config.code.includes(TOKEN_PLACEHOLDER), `${config.id} placeholder`);
      assert.doesNotMatch(config.code, /fmk_[A-Za-z0-9]{16,}/, `${config.id} token-looking`);
    }
  });

  test("base with trailing slash never double-slashes URLs", () => {
    for (const config of configs) {
      assert.doesNotMatch(config.code, /example\.com\/\//, `${config.id} double slash`);
    }
  });
});
