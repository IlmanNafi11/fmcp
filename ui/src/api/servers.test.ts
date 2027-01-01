import assert from "node:assert/strict";
import { describe, test } from "node:test";
import {
  catalogPrefill,
  commandStatusMessage,
  failedReason,
  oauthCallbackUrl,
  probeCommandStatus,
  toAccountInput,
  toServerEnabledInput,
  toServerInput,
  type CatalogEntry,
  type EditServerForms,
  type FormState,
} from "./servers.ts";

/** Shared fixtures: one catalog entry per auth family + a form state factory. */

const catalogApiKey: CatalogEntry = {
  slug: "context7",
  name: "Context7",
  description: "docs",
  transport: "streamable_http",
  url: "https://mcp.context7.com/mcp",
  command: null,
  args: [],
  auth_mode: "api_key",
  category: "docs",
  auth_detail: "API key · header CONTEXT7_API_KEY",
  endpoint: "https://mcp.context7.com/mcp",
  doc_url: "https://example.com/context7",
  verified_at: "2026-12-09T00:00:00Z",
  configured: false,
};

const catalogStdio: CatalogEntry = {
  slug: "shadcn",
  name: "Shadcn-UI",
  description: "components",
  transport: "stdio",
  url: null,
  command: "npx",
  args: ["-y", "shadcn@latest", "mcp"],
  auth_mode: "none",
  category: "code",
  auth_detail: "None · no login on the default registry",
  endpoint: "npx -y shadcn@latest mcp",
  doc_url: "https://example.com/shadcn",
  verified_at: "2026-12-09T00:00:00Z",
  configured: true,
};

function form(overrides: Partial<FormState> = {}): FormState {
  return {
    slug: "context7",
    name: "Context7",
    transport: "streamable_http",
    url: "https://mcp.context7.com/mcp",
    command: "",
    args: "",
    env: [],
    authMode: "api_key",
    apiKeyLocation: "header",
    apiKeyName: "CONTEXT7_API_KEY",
    apiKeyValue: "sekret",
    oauthClientId: "",
    oauthClientSecret: "",
    oauthClearClient: false,
    oauthScopes: "",
    oauthAuthorizeUrl: "",
    oauthTokenUrl: "",
    headers: [],
    enabled: true,
    icon: null,
    iconRemoved: false,
    ...overrides,
  };
}

describe("toAccountInput", () => {
  test("trims name/email and drops blank optional fields", () => {
    assert.deepEqual(toAccountInput({ name: "  Canva work  ", email: "  me@example.com " }), {
      name: "Canva work",
      email: "me@example.com",
    });
    assert.deepEqual(toAccountInput({ name: "Canva work", email: "   " }), {
      name: "Canva work",
      email: null,
    });
    assert.deepEqual(toAccountInput({ name: "Canva work", email: null }), {
      name: "Canva work",
      email: null,
    });
  });

  test("drops blank name and empty env so stored values survive an edit", () => {
    assert.deepEqual(
      toAccountInput({ name: "   ", enabled: false, env: { "  ": "x", " API_KEY ": "v" } }),
      { enabled: false, env: { API_KEY: "v" } },
    );
    assert.equal("env" in toAccountInput({ env: {} }), false);
  });

  test("forwards auth verbatim and keeps clear_oauth2 only when true", () => {
    const auth = {
      api_key: { location: "header" as const, name: "Authorization", value: "sk-live" },
      oauth2: null,
      headers: {},
    };
    assert.deepEqual(toAccountInput({ auth, clear_oauth2: true }), {
      auth,
      clear_oauth2: true,
    });
    assert.equal("clear_oauth2" in toAccountInput({ clear_oauth2: false }), false);
  });

  test("never adds a handle field (server-derived only)", () => {
    const input = toAccountInput({ name: "Canva work" });
    assert.deepEqual(Object.keys(input), ["name"]);
  });
});

describe("toServerEnabledInput", () => {
  test("disable sends only { enabled: false } (partial PUT keeps the rest)", () => {
    assert.deepEqual(toServerEnabledInput(false), { enabled: false });
  });

  test("enable sends only { enabled: true }", () => {
    assert.deepEqual(toServerEnabledInput(true), { enabled: true });
  });
});

describe("catalogPrefill", () => {
  test("streamable-http api_key entry fills url; api-key fields start blank", () => {
    const f = catalogPrefill(catalogApiKey);
    assert.equal(f.slug, "context7");
    assert.equal(f.name, "Context7");
    assert.equal(f.transport, "streamable_http");
    assert.equal(f.url, "https://mcp.context7.com/mcp");
    assert.equal(f.command, "");
    assert.equal(f.authMode, "api_key");
    assert.equal(f.apiKeyValue, "");
    assert.equal(f.enabled, true);
  });

  test("stdio entry fills command + args line; url blank", () => {
    const f = catalogPrefill(catalogStdio);
    assert.equal(f.transport, "stdio");
    assert.equal(f.command, "npx");
    assert.equal(f.args, "-y shadcn@latest mcp");
    assert.equal(f.url, "");
    assert.equal(f.authMode, "none");
  });
});

describe("toServerInput (create)", () => {
  test("api_key streamable: sends header config, ignores stale stdio fields", () => {
    const input = toServerInput(form({ command: "leftover", env: [{ key: "X", value: "y" }] }), { mode: "create" });
    assert.equal(input.transport, "streamable_http");
    assert.equal(input.url, "https://mcp.context7.com/mcp");
    assert.equal("command" in input, false);
    assert.equal("env" in input, false);
    assert.deepEqual(input.auth, {
      api_key: { location: "header", name: "CONTEXT7_API_KEY", value: "sekret" },
      oauth2: null,
      headers: {},
    });
  });

  test("stdio: splits args on whitespace, drops blank env/headers pairs", () => {
    const input = toServerInput(
      form({
        transport: "stdio",
        url: "",
        command: "npx",
        args: "  -y   shadcn@latest  mcp ",
        authMode: "none",
        env: [{ key: "A", value: "1" }, { key: "", value: "ignored" }],
        headers: [{ key: " ", value: "x" }],
      }),
      { mode: "create" },
    );
    assert.equal(input.command, "npx");
    assert.equal("url" in input, false);
    assert.deepEqual(input.args, ["-y", "shadcn@latest", "mcp"]);
    assert.deepEqual(input.env, { A: "1" });
    assert.deepEqual(input.auth?.headers, {});
  });

  test("oauth2_code: sends oauth2 block with scope list split on whitespace", () => {
    const input = toServerInput(
      form({
        authMode: "oauth2_code",
        oauthClientId: "cid",
        oauthClientSecret: "csecret",
        oauthScopes: "read  write",
        oauthAuthorizeUrl: "https://example.com/authorize",
        oauthTokenUrl: "https://example.com/token",
        headers: [{ key: "X-Trace", value: "1" }],
      }),
      { mode: "create" },
    );
    assert.deepEqual(input.auth?.oauth2, {
      client_id: "cid",
      client_secret: "csecret",
      scopes: ["read", "write"],
      authorize_url: "https://example.com/authorize",
      token_url: "https://example.com/token",
    });
    assert.deepEqual(input.auth?.api_key, null);
    assert.deepEqual(input.auth?.headers, { "X-Trace": "1" });
  });
});

describe("toServerInput (edit, existing secrets)", () => {
  const existing: EditServerForms = {
    hasApiKey: true,
    hasOauthSecret: true,
    hasOauthClientId: true,
    envKeys: ["OLD_KEY"],
    headerNames: ["X-Old"],
  };

  test("blank api-key value omits auth entirely so the stored key survives", () => {
    const input = toServerInput(form({ apiKeyValue: "   " }), { mode: "edit", existing });
    assert.equal("auth" in input, false);
  });

  test("blank oauth secret omits auth so stored client_secret survives", () => {
    const input = toServerInput(
      form({ authMode: "oauth2_client_credentials", oauthClientSecret: "" }),
      { mode: "edit", existing },
    );
    assert.equal("auth" in input, false);
  });

  test("blank env/header rows omitted on edit (stored values kept server-side)", () => {
    const input = toServerInput(
      form({ apiKeyValue: "", env: [{ key: "", value: "" }], headers: [{ key: "", value: "" }] }),
      { mode: "edit", existing },
    );
    assert.equal("env" in input, false);
    assert.equal("auth" in input, false);
  });

  test("typed replacement secret is sent", () => {
    const input = toServerInput(form({ apiKeyValue: "new-key" }), { mode: "edit", existing });
    assert.equal(input.auth?.api_key?.value, "new-key");
  });

  test("none auth mode on edit omits auth (no-op server-side, nothing to replace)", () => {
    const input = toServerInput(form({ authMode: "none", apiKeyValue: "" }), { mode: "edit", existing });
    assert.equal("auth" in input, false);
  });

  test("blank secret without clear flag omits auth and clear_oauth2 (stored client survives)", () => {
    const input = toServerInput(
      form({ authMode: "oauth2_code", oauthClientSecret: "" }),
      { mode: "edit", existing },
    );
    assert.equal("auth" in input, false);
    assert.equal("clear_oauth2" in input, false);
  });

  test("clear flag sends clear_oauth2: true and no auth (explicit signal only)", () => {
    const input = toServerInput(
      form({ authMode: "oauth2_code", oauthClientSecret: "", oauthClearClient: true }),
      { mode: "edit", existing },
    );
    assert.equal(input.clear_oauth2, true);
    assert.equal("auth" in input, false);
  });

  test("clear flag on create is never sent (server rejects it there)", () => {
    const input = toServerInput(
      form({ authMode: "oauth2_code", oauthClientSecret: "s", oauthClearClient: true }),
      { mode: "create" },
    );
    assert.equal("clear_oauth2" in input, false);
  });
});

describe("oauthCallbackUrl", () => {
  test("trims trailing slashes from the public base and appends the global path", () => {
    assert.equal(
      oauthCallbackUrl("https://pub.example.com/"),
      "https://pub.example.com/api/oauth/callback",
    );
    assert.equal(
      oauthCallbackUrl("https://pub.example.com///"),
      "https://pub.example.com/api/oauth/callback",
    );
    assert.equal(
      oauthCallbackUrl("https://pub.example.com"),
      "https://pub.example.com/api/oauth/callback",
    );
  });
});

describe("commandStatusMessage", () => {
  test("host and managed are ok, missing is warn; text is detail verbatim", () => {
    assert.deepEqual(commandStatusMessage("host", "npx found on PATH"), {
      tone: "ok",
      text: "npx found on PATH",
    });
    assert.equal(commandStatusMessage("managed", "Node 26.15.0 cached").tone, "ok");
    assert.equal(commandStatusMessage("managed", "Node 26.15.0 cached").text, "Node 26.15.0 cached");
    assert.deepEqual(commandStatusMessage("missing", "npx not found"), {
      tone: "warn",
      text: "npx not found",
    });
    // A missing that first-connect downloads is informational, not a
    // warning: the command will be provisioned on connect.
    assert.deepEqual(
      commandStatusMessage(
        "missing",
        "`npx` not on PATH; managed node 26.15.0 will download on first connect",
      ),
      {
        tone: "ok",
        text: "`npx` not on PATH; managed node 26.15.0 will download on first connect",
      },
    );
  });
});

describe("probeCommandStatus", () => {
  test("POSTs transport+command to the preview endpoint and returns the probe", async () => {
    const calls: { url: string; body: unknown }[] = [];
    const original = globalThis.fetch;
    globalThis.fetch = (async (input: unknown, init?: RequestInit) => {
      const url =
        typeof input === "string"
          ? input
          : input !== null && typeof input === "object" && "url" in input && typeof input.url === "string"
            ? input.url
            : "";
      calls.push({ url, body: init?.body ? JSON.parse(String(init.body)) : null });
      return {
        status: 200,
        ok: true,
        text: async () => JSON.stringify({ status: "missing", detail: "`npx` not on PATH; managed node 26.15.0 will download on first connect" }),
      } as Response;
    }) as typeof fetch;
    try {
      const result = await probeCommandStatus({ transport: "stdio", command: "npx" });
      assert.deepEqual(result, {
        status: "missing",
        detail: "`npx` not on PATH; managed node 26.15.0 will download on first connect",
      });
      assert.equal(calls.length, 1);
      assert.equal(calls[0].url, "/api/mcp-servers/command-status");
      assert.deepEqual(calls[0].body, { transport: "stdio", command: "npx" });
    } finally {
      globalThis.fetch = original;
    }
  });
});

describe("failedReason", () => {
  test("parked STDIO shows curated command_detail, else stable last_error code", () => {
    assert.equal(
      failedReason({
        status: { status: "failed", last_error: "upstream_config_error" },
        command_detail: "`npx` not on PATH; managed downloads disabled",
      }),
      "`npx` not on PATH; managed downloads disabled",
    );
    assert.equal(
      failedReason({ status: { status: "failed", last_error: "upstream_config_error" } }),
      "upstream_config_error",
    );
    assert.equal(failedReason({ status: { status: "connected", tools: 1, since: "t" } }), null);
  });
});
