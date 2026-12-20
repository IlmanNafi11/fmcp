import { useEffect, useMemo, useState, type ReactNode } from "react";
import {
  commandStatusMessage,
  oauthCallbackUrl,
  probeCommandStatus,
  type CommandStatus,
  type EditServerForms,
  type FormState,
  type KvRow,
  type ServerView,
} from "../../api/servers";
import { useMe } from "../../lib/session";
import { resolveBaseUrl } from "../../lib/connect";
import { copyLabel } from "@/lib/clipboard";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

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

const hintClass = "mt-1 text-xs text-muted";

/**
 * Form field shell: the label wraps its control (legacy plan-04
 * pattern, so clicking the label focuses the first control), now
 * rendered with the shared Label primitive. `htmlFor` is not used;
 * the wrap association is what the tests and a11y tree rely on.
 */
function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <Label className="block">
      {label}
      <div className="mt-1">{children}</div>
      {hint ? <p className={hintClass}>{hint}</p> : null}
    </Label>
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
        <div key={row.id ?? `row-${i}`} className="flex gap-2">
          <Input
            aria-label="key"
            data-testid={`${testId}-key`}
            placeholder={keyPlaceholder}
            value={row.key}
            onChange={(e) => update(i, { key: e.target.value })}
          />
          <Input
            aria-label="value"
            data-testid={`${testId}-value`}
            placeholder={valuePlaceholder}
            value={row.value}
            onChange={(e) => update(i, { value: e.target.value })}
          />
          <Button
            type="button"
            variant="outline"
            data-testid={`${testId}-remove`}
            className="shrink-0"
            onClick={() => onChange(rows.filter((_, j) => j !== i))}
          >
            Remove
          </Button>
        </div>
      ))}
      <Button
        type="button"
        variant="outline"
        size="sm"
        data-testid={`${testId}-add`}
        onClick={() => onChange([...rows, blankKvRow()])}
      >
        Add row
      </Button>
    </div>
  );
}

/** Fresh KV row with a stable client id for React keys. */
function blankKvRow(key = ""): KvRow {
  return { id: crypto.randomUUID(), key, value: "" };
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
    oauthClearClient: false,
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
      env: server.env_keys.map((key) => blankKvRow(key)),
      authMode: server.auth_mode,
      apiKeyLocation: server.auth.api_key_location ?? "header",
      apiKeyName: server.auth.api_key_header ?? "",
      apiKeyValue: "",
      oauthClientId: server.auth.oauth_client_id ?? "",
      oauthClientSecret: "",
      oauthClearClient: false,
      oauthScopes: "",
      oauthAuthorizeUrl: "",
      oauthTokenUrl: "",
      headers: server.auth.header_names.map((key) => blankKvRow(key)),
      enabled: server.enabled,
    },
    existing: {
      hasApiKey: server.auth.has_api_key,
      hasOauthSecret: server.auth.has_oauth_client_secret,
      hasOauthClientId: server.auth.oauth_client_id !== null && server.auth.oauth_client_id.length > 0,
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
  const me = useMe();
  const callbackUrl = useMemo(() => {
    if (!me.data) return null;
    return oauthCallbackUrl(resolveBaseUrl(me.data, "", window.location.origin));
  }, [me.data]);
  const [callbackCopied, setCallbackCopied] = useState(false);

  async function copyCallbackUrl(): Promise<void> {
    if (callbackUrl === null) return;
    try {
      await navigator.clipboard.writeText(callbackUrl);
      setCallbackCopied(true);
    } catch {
      setCallbackCopied(false);
    }
  }

  const set = <K extends keyof FormState>(key: K, value: FormState[K]) =>
    setForm((prev) => ({ ...prev, [key]: value }));

  // Debounced STDIO resolvability probe (spec D14): stat/PATH only,
  // never downloads. Runs only for STDIO with a non-empty command;
  // a failed probe hides the line rather than showing raw errors.
  // Probe result is tagged with the command it answered for, so a
  // slow stale response can never render under a newer command.
  const [commandProbe, setCommandProbe] = useState<{ forCommand: string; result: CommandStatus } | null>(null);
  const trimmedCommand = form.command.trim();
  useEffect(() => {
    // Changing command/transport clears the previous line immediately
    // (no stale detail through the debounce window).
    setCommandProbe((prev) => (prev && prev.forCommand === trimmedCommand && isStdio ? prev : null));
    if (!isStdio || trimmedCommand.length === 0) {
      return;
    }
    let cancelled = false;
    const asked = trimmedCommand;
    const timer = setTimeout(() => {
      void probeCommandStatus({ transport: form.transport, command: asked })
        .then((result) => {
          if (!cancelled) setCommandProbe({ forCommand: asked, result });
        })
        .catch(() => {
          if (!cancelled) setCommandProbe(null);
        });
    }, 300);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [isStdio, form.transport, trimmedCommand]);
  const commandMessage =
    commandProbe && commandProbe.forCommand === trimmedCommand && isStdio
      ? commandStatusMessage(commandProbe.result.status, commandProbe.result.detail)
      : null;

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
          <Input
            data-testid="server-form-slug"
            placeholder="my-server"
            value={form.slug}
            onChange={(e) => set("slug", e.target.value)}
            required
          />
        </Field>
        <Field label="Name">
          <Input
            data-testid="server-form-name"
            placeholder="My Server"
            value={form.name}
            onChange={(e) => set("name", e.target.value)}
            required
          />
        </Field>
      </div>

      <Field label="Transport">
        <Select
          value={form.transport}
          onValueChange={(value) => set("transport", value as FormState["transport"])}
        >
          <SelectTrigger data-testid="server-form-transport" className="w-full">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="streamable_http">Streamable HTTP</SelectItem>
            <SelectItem value="sse">SSE (legacy)</SelectItem>
            <SelectItem value="stdio">STDIO</SelectItem>
          </SelectContent>
        </Select>
      </Field>

      {isStdio ? (
        <>
          <Field label="Command">
            <Input
              data-testid="server-form-command"
              placeholder="npx"
              value={form.command}
              onChange={(e) => set("command", e.target.value)}
              required
            />
          </Field>
          {commandMessage && (
            <p
              data-testid="server-form-command-status"
              data-tone={commandMessage.tone}
              role="status"
              className={
                commandMessage.tone === "warn"
                  ? "mt-1 rounded-md bg-destructive/10 px-3 py-2 text-xs text-destructive"
                  : "mt-1 rounded-md bg-secondary px-3 py-2 text-xs text-foreground"
              }
            >
              {commandMessage.text}
            </p>
          )}
          <Field label="Args (space-separated)" hint="One field; split on whitespace.">
            <Input
              data-testid="server-form-args"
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
          <Input
            data-testid="server-form-url"
            type="url"
            placeholder="https://example.com/mcp"
            value={form.url}
            onChange={(e) => set("url", e.target.value)}
            required
          />
        </Field>
      )}

      <Field label="Auth mode">
        <Select
          value={form.authMode}
          onValueChange={(value) => set("authMode", value as FormState["authMode"])}
        >
          <SelectTrigger data-testid="server-form-auth-mode" className="w-full">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="none">None</SelectItem>
            <SelectItem value="api_key">API key</SelectItem>
            <SelectItem value="oauth2_client_credentials">OAuth2 client credentials</SelectItem>
            <SelectItem value="oauth2_code">OAuth2 authorization code (+PKCE)</SelectItem>
          </SelectContent>
        </Select>
      </Field>

      {form.authMode === "api_key" && (
        <div className="space-y-4 rounded-md border border-line p-3">
          <div className="grid gap-4 sm:grid-cols-2">
            <Field label="Key location">
              <Select
                value={form.apiKeyLocation}
                onValueChange={(value) =>
                  set("apiKeyLocation", value as FormState["apiKeyLocation"])
                }
              >
                <SelectTrigger data-testid="server-form-api-key-location" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="header">Header</SelectItem>
                  <SelectItem value="query">Query</SelectItem>
                </SelectContent>
              </Select>
            </Field>
            <Field label="Header / query name">
              <Input
                data-testid="server-form-api-key-name"
                placeholder="Authorization"
                value={form.apiKeyName}
                onChange={(e) => set("apiKeyName", e.target.value)}
              />
            </Field>
          </div>
          <Field label="API key value" hint={keepApiKeyHint}>
            <Input
              data-testid="server-form-api-key-value"
              type="password"
              autoComplete="off"
              placeholder={existing?.hasApiKey ? "•••••••• (stored)" : ""}
              value={form.apiKeyValue}
              onChange={(e) => set("apiKeyValue", e.target.value)}
            />
          </Field>
        </div>
      )}

      {(form.authMode === "oauth2_client_credentials" || form.authMode === "oauth2_code") && (
        <div className="space-y-4 rounded-md border border-line p-3">
          <Field
            label="Client ID"
            hint={
              form.authMode === "oauth2_code"
                ? "Leave blank to auto-register when the provider supports it."
                : undefined
            }
          >
            <Input
              data-testid="server-form-oauth-client-id"
              value={form.oauthClientId}
              onChange={(e) => set("oauthClientId", e.target.value)}
            />
          </Field>
          {form.authMode === "oauth2_code" && callbackUrl !== null && (
            <div className="space-y-1">
              <p className="text-xs font-medium text-muted">
                Callback URL (register this with the provider for manual setup)
              </p>
              <div className="flex items-center gap-2">
                <code
                  data-testid="server-form-oauth-callback-url"
                  className="break-all rounded-md bg-black/5 px-2 py-1.5 font-mono text-xs"
                >
                  {callbackUrl}
                </code>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="server-form-oauth-copy-callback"
                  onClick={() => void copyCallbackUrl()}
                >
                  {copyLabel(callbackCopied)}
                </Button>
              </div>
            </div>
          )}
          {form.authMode === "oauth2_code" && existing?.hasOauthClientId && (
            <div className="space-y-1">
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="server-form-oauth-clear"
                disabled={form.oauthClearClient}
                onClick={() => set("oauthClearClient", true)}
              >
                Clear OAuth client
              </Button>
              {form.oauthClearClient && (
                <p className="text-xs text-muted" role="status">
                  The stored OAuth client will be cleared on save; a new one will be
                  auto-registered on the next authorization.
                </p>
              )}
            </div>
          )}
          <Field label="Client secret" hint={keepOauthHint}>
            <Input
              data-testid="server-form-oauth-client-secret"
              type="password"
              autoComplete="off"
              onChange={(e) => set("oauthClientSecret", e.target.value)}
            />
          </Field>
          <Field label="Scopes (space-separated)">
            <Input
              data-testid="server-form-oauth-scopes"
              placeholder="read write"
              value={form.oauthScopes}
              onChange={(e) => set("oauthScopes", e.target.value)}
            />
          </Field>
          {form.authMode === "oauth2_code" && (
            <div className="grid gap-4 sm:grid-cols-2">
              <Field label="Authorize URL">
                <Input
                  data-testid="server-form-oauth-authorize-url"
                  type="url"
                  value={form.oauthAuthorizeUrl}
                  onChange={(e) => set("oauthAuthorizeUrl", e.target.value)}
                />
              </Field>
              <Field label="Token URL">
                <Input
                  data-testid="server-form-oauth-token-url"
                  type="url"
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

      <div className="flex items-center gap-2">
        <Checkbox
          id="server-form-enabled-input"
          data-testid="server-form-enabled"
          checked={form.enabled}
          onCheckedChange={(checked) => set("enabled", checked === true)}
        />
        <Label htmlFor="server-form-enabled-input">Enabled</Label>
      </div>

      <Button type="submit" data-testid="server-form-submit" disabled={pending}>
        {pending ? "Saving…" : submitLabel}
      </Button>
    </form>
  );
}
