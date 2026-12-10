import { useState, type ReactNode } from "react";
import type { EditServerForms, FormState, KvRow, ServerView } from "../../api/servers";

/**
 * Create/edit form for an upstream MCP server (plan 04 Task 2).
 *
 * Conditional wiring: url for streamable_http/sse, command for stdio;
 * auth fields switch on auth mode. On edit the form receives the
 * redacted `ServerView`: secret values are never shown (blank = keep
 * stored — `toServerInput` omits them), env/header *names* prefill as
 * blank-value rows so the admin sees what exists without a wipe risk.
 *
 * Layout follows the plan-04 rule: labels wrap their controls; native
 * selects/inputs only. Every interactive element has a `data-testid`.
 */

const inputClass = "w-full rounded-md border border-line px-2 py-1.5 text-sm";
const labelClass = "block text-sm font-medium";
const hintClass = "mt-1 text-xs text-muted";

function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <label className={labelClass}>
      {label}
      <div className="mt-1">{children}</div>
      {hint ? <p className={hintClass}>{hint}</p> : null}
    </label>
  );
}

function KvEditor({
  testId,
  rows,
  onChange,
  keyPlaceholder,
  valuePlaceholder,
}: {
  testId: string;
  rows: KvRow[];
  onChange: (rows: KvRow[]) => void;
  keyPlaceholder: string;
  valuePlaceholder: string;
}) {
  const update = (index: number, patch: Partial<KvRow>) =>
    onChange(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  return (
    <div className="space-y-2">
      {rows.map((row, i) => (
        <div key={i} className="flex gap-2">
          <input
            aria-label="key"
            data-testid={`${testId}-key`}
            className={inputClass}
            placeholder={keyPlaceholder}
            value={row.key}
            onChange={(e) => update(i, { key: e.target.value })}
          />
          <input
            aria-label="value"
            data-testid={`${testId}-value`}
            className={inputClass}
            placeholder={valuePlaceholder}
            value={row.value}
            onChange={(e) => update(i, { value: e.target.value })}
          />
          <button
            type="button"
            data-testid={`${testId}-remove`}
            className="rounded-md border border-line px-2 text-sm hover:bg-black/5"
            onClick={() => onChange(rows.filter((_, j) => j !== i))}
          >
            Remove
          </button>
        </div>
      ))}
      <button
        type="button"
        data-testid={`${testId}-add`}
        className="rounded-md border border-line px-3 py-1 text-sm hover:bg-black/5"
        onClick={() => onChange([...rows, { key: "", value: "" }])}
      >
        Add row
      </button>
    </div>
  );
}

/** FormState for a brand-new (or catalog-prefilled) server. */
export function blankForm(prefill?: Partial<FormState>): FormState {
  return {
    slug: "",
    name: "",
    transport: "streamable_http",
    url: "",
    command: "",
    args: "",
    env: [],
    authMode: "none",
    apiKeyLocation: "header",
    apiKeyName: "",
    apiKeyValue: "",
    oauthClientId: "",
    oauthClientSecret: "",
    oauthScopes: "",
    oauthAuthorizeUrl: "",
    oauthTokenUrl: "",
    headers: [],
    enabled: true,
    ...prefill,
  };
}

/** FormState from a redacted server view (edit). Secrets stay blank. */
export function formFromServer(server: ServerView): { form: FormState; existing: EditServerForms } {
  return {
    form: {
      slug: server.slug,
      name: server.name,
      transport: server.transport,
      url: server.url ?? "",
      command: server.command ?? "",
      args: server.args.join(" "),
      env: server.env_keys.map((key) => ({ key, value: "" })),
      authMode: server.auth_mode,
      apiKeyLocation: server.auth.api_key_location ?? "header",
      apiKeyName: server.auth.api_key_header ?? "",
      apiKeyValue: "",
      oauthClientId: server.auth.oauth_client_id ?? "",
      oauthClientSecret: "",
      oauthScopes: "",
      oauthAuthorizeUrl: "",
      oauthTokenUrl: "",
      headers: server.auth.header_names.map((key) => ({ key, value: "" })),
      enabled: server.enabled,
    },
    existing: {
      hasApiKey: server.auth.has_api_key,
      hasOauthSecret: server.auth.has_oauth_client_secret,
      envKeys: server.env_keys,
      headerNames: server.auth.header_names,
    },
  };
}

export function ServerForm({
  initial,
  existing,
  submitLabel,
  pending,
  onSubmit,
}: {
  initial: FormState;
  /** Present on edit: enables "leave blank to keep" hints. */
  existing?: EditServerForms;
  submitLabel: string;
  pending: boolean;
  onSubmit: (form: FormState) => void;
}) {
  const [form, setForm] = useState<FormState>(initial);
  const isStdio = form.transport === "stdio";
  const keepApiKeyHint = existing?.hasApiKey
    ? "Leave blank to keep the stored key. Type a new value to replace it."
    : undefined;
  const keepOauthHint = existing?.hasOauthSecret
    ? "Leave blank to keep the stored secret. Type a new value to replace it."
    : undefined;

  const set = <K extends keyof FormState>(key: K, value: FormState[K]) =>
    setForm((prev) => ({ ...prev, [key]: value }));

  return (
    <form
      className="space-y-4"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit(form);
      }}
    >
      <div className="grid gap-4 sm:grid-cols-2">
        <Field label="Slug">
          <input
            data-testid="server-form-slug"
            className={inputClass}
            placeholder="my-server"
            value={form.slug}
            onChange={(e) => set("slug", e.target.value)}
            required
          />
        </Field>
        <Field label="Name">
          <input
            data-testid="server-form-name"
            className={inputClass}
            placeholder="My Server"
            value={form.name}
            onChange={(e) => set("name", e.target.value)}
            required
          />
        </Field>
      </div>

      <Field label="Transport">
        <select
          data-testid="server-form-transport"
          className={inputClass}
          value={form.transport}
          onChange={(e) => set("transport", e.target.value as FormState["transport"])}
        >
          <option value="streamable_http">Streamable HTTP</option>
          <option value="sse">SSE (legacy)</option>
          <option value="stdio">STDIO</option>
        </select>
      </Field>

      {isStdio ? (
        <>
          <Field label="Command">
            <input
              data-testid="server-form-command"
              className={inputClass}
              placeholder="npx"
              value={form.command}
              onChange={(e) => set("command", e.target.value)}
              required
            />
          </Field>
          <Field label="Args (space-separated)" hint="One field; split on whitespace.">
            <input
              data-testid="server-form-args"
              className={inputClass}
              placeholder="-y package@latest mcp"
              value={form.args}
              onChange={(e) => set("args", e.target.value)}
            />
          </Field>
          <Field
            label="Environment variables"
            hint={
              existing && existing.envKeys.length > 0
                ? `Stored keys: ${existing.envKeys.join(", ")}. Blank values keep stored secrets.`
                : "Values are write-only; they are never shown back."
            }
          >
            <KvEditor
              testId="server-form-env"
              rows={form.env}
              onChange={(rows) => set("env", rows)}
              keyPlaceholder="KEY"
              valuePlaceholder="value"
            />
          </Field>
        </>
      ) : (
        <Field label="URL">
          <input
            data-testid="server-form-url"
            type="url"
            className={inputClass}
            placeholder="https://example.com/mcp"
            value={form.url}
            onChange={(e) => set("url", e.target.value)}
            required
          />
        </Field>
      )}

      <Field label="Auth mode">
        <select
          data-testid="server-form-auth-mode"
          className={inputClass}
          value={form.authMode}
          onChange={(e) => set("authMode", e.target.value as FormState["authMode"])}
        >
          <option value="none">None</option>
          <option value="api_key">API key</option>
          <option value="oauth2_client_credentials">OAuth2 client credentials</option>
          <option value="oauth2_code">OAuth2 authorization code (+PKCE)</option>
        </select>
      </Field>

      {form.authMode === "api_key" && (
        <div className="space-y-4 rounded-md border border-line p-3">
          <div className="grid gap-4 sm:grid-cols-2">
            <Field label="Key location">
              <select
                data-testid="server-form-api-key-location"
                className={inputClass}
                value={form.apiKeyLocation}
                onChange={(e) => set("apiKeyLocation", e.target.value as FormState["apiKeyLocation"])}
              >
                <option value="header">Header</option>
                <option value="query">Query</option>
              </select>
            </Field>
            <Field label="Header / query name">
              <input
                data-testid="server-form-api-key-name"
                className={inputClass}
                placeholder="Authorization"
                value={form.apiKeyName}
                onChange={(e) => set("apiKeyName", e.target.value)}
              />
            </Field>
          </div>
          <Field label="API key value" hint={keepApiKeyHint}>
            <input
              data-testid="server-form-api-key-value"
              type="password"
              autoComplete="off"
              className={inputClass}
              placeholder={existing?.hasApiKey ? "•••••••• (stored)" : ""}
              value={form.apiKeyValue}
              onChange={(e) => set("apiKeyValue", e.target.value)}
            />
          </Field>
        </div>
      )}

      {(form.authMode === "oauth2_client_credentials" || form.authMode === "oauth2_code") && (
        <div className="space-y-4 rounded-md border border-line p-3">
          <Field label="Client ID">
            <input
              data-testid="server-form-oauth-client-id"
              className={inputClass}
              value={form.oauthClientId}
              onChange={(e) => set("oauthClientId", e.target.value)}
            />
          </Field>
          <Field label="Client secret" hint={keepOauthHint}>
            <input
              data-testid="server-form-oauth-client-secret"
              type="password"
              autoComplete="off"
              onChange={(e) => set("oauthClientSecret", e.target.value)}
            />
          </Field>
          <Field label="Scopes (space-separated)">
            <input
              data-testid="server-form-oauth-scopes"
              className={inputClass}
              placeholder="read write"
              value={form.oauthScopes}
              onChange={(e) => set("oauthScopes", e.target.value)}
            />
          </Field>
          {form.authMode === "oauth2_code" && (
            <div className="grid gap-4 sm:grid-cols-2">
              <Field label="Authorize URL">
                <input
                  data-testid="server-form-oauth-authorize-url"
                  type="url"
                  className={inputClass}
                  value={form.oauthAuthorizeUrl}
                  onChange={(e) => set("oauthAuthorizeUrl", e.target.value)}
                />
              </Field>
              <Field label="Token URL">
                <input
                  data-testid="server-form-oauth-token-url"
                  type="url"
                  className={inputClass}
                  value={form.oauthTokenUrl}
                  onChange={(e) => set("oauthTokenUrl", e.target.value)}
                />
              </Field>
            </div>
          )}
        </div>
      )}

      {form.authMode !== "none" && (
        <Field
          label="Custom headers"
          hint={
            existing && existing.headerNames.length > 0
              ? `Stored headers: ${existing.headerNames.join(", ")}. Blank values keep stored secrets.`
              : "Extra headers sent on every upstream request."
          }
        >
          <KvEditor
            testId="server-form-headers"
            rows={form.headers}
            onChange={(rows) => set("headers", rows)}
            keyPlaceholder="X-Header"
            valuePlaceholder="value"
          />
        </Field>
      )}

      <label className="flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          data-testid="server-form-enabled"
          checked={form.enabled}
          onChange={(e) => set("enabled", e.target.checked)}
        />
        Enabled
      </label>

      <button
        type="submit"
        data-testid="server-form-submit"
        disabled={pending}
        className="rounded-md bg-accent px-4 py-2 text-sm font-medium text-white disabled:opacity-50"
      >
        {pending ? "Saving…" : submitLabel}
      </button>
    </form>
  );
}
