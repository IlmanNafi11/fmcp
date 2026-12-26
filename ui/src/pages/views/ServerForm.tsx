import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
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
import { IconPicker } from "./servers/IconPicker";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { cn } from "@/lib/utils";

/**
 * Create/edit form for an upstream MCP server, on the console surface.
 *
 * Layout follows `docs/design/specs/servers.md` → Create Server dialog:
 * row 1 is `40px 1fr 1fr` (Icon, Name, Slug) so the icon costs no height;
 * transport is a segmented control; authentication is four radio cards;
 * the detail group below them is set by the chosen card; custom headers
 * (HTTP) or Environment (STDIO) sit last; the enable switch lives in the
 * footer next to the submit.
 *
 * Conditional wiring is unchanged: `url` for streamable_http/sse,
 * `command` for stdio; secrets are never shown back, and a blank secret on
 * edit means "keep" (`toServerInput` omits the block). Every control keeps
 * its legacy `server-form-*` test id.
 */

const FIELD_ERROR = "text-[11px]/[14px] text-destructive";

/**
 * Field shell: label above the control, optional hint or error under it.
 * The control is a render prop so it can carry `aria-invalid` and
 * `aria-describedby` pointing at the error paragraph, whose accessible
 * text is prefixed "Error:" (spec → Validation, Accessibility).
 */
function Field({
  label,
  hint,
  error,
  children,
}: {
  label: string;
  hint?: string;
  error?: string;
  children: (a11y: { errorId?: string; invalid: boolean }) => ReactNode;
}) {
  const errorId = useId();
  const invalid = error !== undefined;
  return (
    <Label className="flex flex-col gap-1.5">
      <span className="text-[11px]/[16px] font-medium text-label">{label}</span>
      <div>{children({ errorId: invalid ? errorId : undefined, invalid })}</div>
      {invalid ? (
        <p id={errorId} className={FIELD_ERROR} role="alert">
          Error: {error}
        </p>
      ) : hint !== undefined ? (
        <p className="mt-1 text-[11px]/[14px] text-faint">{hint}</p>
      ) : null}
    </Label>
  );
}

/**
 * Key/value rows: 28px inputs in a 2px-padded quiet row. Every row is
 * removable, the last one included — a blank row is already dropped on
 * submit, so the remove control only exists to clear a planned row away
 * before that; disabling it on the last row left a typed-but-unwanted
 * row (an invalid name, say) with no way out.
 */
function KvEditor({
  testId,
  rows,
  onChange,
  keyPlaceholder,
  valuePlaceholder,
  addLabel,
  maskValues,
}: {
  testId: string;
  rows: KvRow[];
  onChange: (rows: KvRow[]) => void;
  keyPlaceholder: string;
  valuePlaceholder: string;
  addLabel: string;
  maskValues?: boolean;
}) {
  const update = (index: number, patch: Partial<KvRow>) =>
    onChange(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  const hasBlankRow = rows.some((row) => row.key.trim().length === 0);
  return (
    <div className="space-y-2">
      {rows.map((row, i) => (
        <div
          key={row.id ?? `row-${i}`}
          className="flex items-center gap-2 rounded-[10px] border border-line bg-panel p-[5px] pl-1.5"
        >
          <Input
            aria-label="key"
            data-testid={`${testId}-key`}
            placeholder={keyPlaceholder}
            value={row.key}
            onChange={(e) => update(i, { key: e.target.value })}
            className="h-7 min-h-7 flex-1 rounded-md px-2 font-mono text-[11px]"
          />
          <Input
            aria-label="value"
            data-testid={`${testId}-value`}
            type={maskValues === true ? "password" : "text"}
            autoComplete="off"
            placeholder={valuePlaceholder}
            value={row.value}
            onChange={(e) => update(i, { value: e.target.value })}
            className="h-7 min-h-7 flex-[1.25] rounded-md px-2 font-mono text-[11px]"
          />
          <button
            type="button"
            data-testid={`${testId}-remove`}
            aria-label="Remove row"
            onClick={() => onChange(rows.filter((_, index) => index !== i))}
            className="flex size-6 shrink-0 items-center justify-center rounded-md text-faint hover:bg-glass-strong hover:text-ink"
          >
            ×
          </button>
        </div>
      ))}
      {/* One empty row at a time is enough to type into. */}
      {hasBlankRow ? null : (
        <button
          type="button"
          data-testid={`${testId}-add`}
          onClick={() => onChange([...rows, { key: "", value: "" }])}
          className="text-[11px]/[16px] font-medium text-muted hover:text-ink"
        >
          {addLabel}
        </button>
      )}
    </div>
  );
}

const TRANSPORTS = [
  { value: "streamable_http", label: "Streamable HTTP" },
  { value: "sse", label: "SSE" },
  { value: "stdio", label: "STDIO" },
] as const;

const AUTH_MODES = [
  { value: "api_key", label: "API key" },
  { value: "none", label: "None" },
  { value: "oauth2_client_credentials", label: "OAuth · Client credentials" },
  { value: "oauth2_code", label: "OAuth · Authorization code" },
] as const;

const AUTH_TITLES: Record<FormState["authMode"], string> = {
  none: "No authentication",
  api_key: "API KEY",
  oauth2_client_credentials: "CLIENT CREDENTIALS",
  oauth2_code: "AUTHORIZATION CODE · PKCE",
};

/** Segmented control: 38px, one active segment, radiogroup semantics. */
function Segmented({
  testId,
  options,
  value,
  onChange,
}: {
  testId: string;
  options: readonly { value: string; label: string }[];
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <div
      role="radiogroup"
      data-testid={testId}
      className="grid h-[38px] grid-cols-3 gap-1 rounded-lg border border-line bg-panel p-1"
    >
      {options.map((option) => {
        const active = option.value === value;
        return (
          <button
            key={option.value}
            type="button"
            role="radio"
            aria-checked={active}
            data-testid={`${testId}-${option.value}`}
            onClick={() => onChange(option.value)}
            className={cn(
              "rounded-md text-[12px] font-medium transition-colors",
              active
                ? "bg-glass-strong text-ink shadow-[inset_0_0_0_1px_rgb(255_255_255/0.08)]"
                : "text-muted hover:text-ink",
            )}
          >
            {option.label}
          </button>
        );
      })}
    </div>
  );
}

const SLUG_RULE = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const URL_RULE = /^https?:\/\/\S+$/i;
const HEADER_RULE = /^[A-Za-z0-9-]+$/;
const ENV_RULE = /^[A-Z][A-Z0-9_]*$/;

/** Name → slug the way the spec derives it on the first keystroke. */
function slugify(name: string): string {
  return name
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40);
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
    icon: null,
    iconRemoved: false,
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
      icon: null,
      iconRemoved: false,
    },
    existing: {
      hasApiKey: server.auth.has_api_key,
      hasOauthSecret: server.auth.has_oauth_client_secret,
      hasOauthClientId:
        server.auth.oauth_client_id !== null && server.auth.oauth_client_id.length > 0,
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
  onCancel,
  slugError,
  endpointBase,
  onDirtyChange,
}: {
  initial: FormState;
  /** Present on edit: enables "leave blank to keep" hints. */
  existing?: EditServerForms;
  submitLabel: string;
  pending: boolean;
  onSubmit: (form: FormState) => void;
  onCancel?: () => void;
  /** Create form: reports whether the values still equal `initial`. */
  onDirtyChange?: (dirty: boolean) => void;
  /** Server-side conflict for the slug field, shown under Slug. */
  slugError?: string | null;
  /**
   * Origin the endpoint preview is built on (`public_base_url`, else the
   * page origin). `null` while `/api/me` is pending: the preview then
   * shows the path alone instead of guessing a host.
   */
  endpointBase?: string | null;
}) {
  const [form, setForm] = useState<FormState>(initial);
  const [submitted, setSubmitted] = useState(false);
  const [slugTouched, setSlugTouched] = useState(initial.slug.length > 0);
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
    return oauthCallbackUrl(resolveBaseUrl(me.data, window.location.origin));
  }, [me.data]);
  const [callbackCopied, setCallbackCopied] = useState(false);

  useEffect(() => {
    if (!callbackCopied) return;
    const timer = setTimeout(() => setCallbackCopied(false), 1600);
    return () => clearTimeout(timer);
  }, [callbackCopied]);

  async function copyCallbackUrl() {
    if (callbackUrl === null) return;
    await navigator.clipboard.writeText(callbackUrl);
    setCallbackCopied(true);
  }

  const set = <K extends keyof FormState>(key: K, value: FormState[K]) =>
    setForm((prev) => ({ ...prev, [key]: value }));

  useEffect(() => {
    onDirtyChange?.(JSON.stringify(form) !== JSON.stringify(initial));
  }, [form, initial, onDirtyChange]);

  // Command probe: STDIO only, debounced, and the line belongs to the
  // command that produced it so a slow answer cannot overwrite a newer one.
  const trimmedCommand = form.command.trim();
  const [commandProbe, setCommandProbe] = useState<{
    forCommand: string;
    result: CommandStatus;
  } | null>(null);
  useEffect(() => {
    if (!isStdio || trimmedCommand.length === 0) {
      setCommandProbe(null);
      return;
    }
    setCommandProbe(null);
    let cancelled = false;
    const asked = trimmedCommand;
    const timer = setTimeout(() => {
      probeCommandStatus({ transport: "stdio", command: asked })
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

  // Errors appear on submit and on blur after the first submit, never while
  // a field is first being typed (spec → Validation). The rule set is
  // computed unconditionally so a submit can test it in the same tick it
  // flips `submitted` — reading the rendered `errors` there would still
  // see the previous render's `show`.
  const show = submitted;
  function validate(values: FormState) {
    const stdio = values.transport === "stdio";
    return {
      name: values.name.trim().length === 0 ? "Name is required." : undefined,
      slug: !SLUG_RULE.test(values.slug)
        ? "Use lowercase letters, numbers and dashes."
        : undefined,
      url: !stdio && !URL_RULE.test(values.url.trim())
        ? "Enter the full upstream URL, including https://."
        : undefined,
      command: stdio && values.command.trim().length === 0
        ? "A STDIO server needs a command to run."
        : undefined,
      env: values.env.find((row) => row.key.length > 0 && !ENV_RULE.test(row.key))
        ? "Keys use capital letters, numbers and underscores."
        : undefined,
      oauthClientId:
        (values.authMode === "oauth2_code" || values.authMode === "oauth2_client_credentials") &&
        values.oauthClientId.trim().length === 0 &&
        !(values.authMode === "oauth2_code" && existing === undefined)
          ? "Client ID is required for this grant."
          : undefined,
      headers:
        values.headers.find((row) => row.key.length > 0 && !HEADER_RULE.test(row.key)) !== undefined
          ? "Header names use letters, numbers and dashes."
          : values.headers.find((row) => row.key.length === 0 && row.value.length > 0)
            ? "Name this header or remove the row."
            : undefined,
    };
  }
  const current = validate(form);
  const errors = {
    name: current.name,
    slug: show ? current.slug : undefined,
    url: show ? current.url : undefined,
    command: show ? current.command : undefined,
    env: show ? current.env : undefined,
    oauthClientId: show ? current.oauthClientId : undefined,
    headers: show ? current.headers : undefined,
  };

  // The spec's validation order doubles as the focus order: the first
  // invalid field takes focus on a rejected submit.
  const formRef = useRef<HTMLFormElement | null>(null);
  const FIELD_FOR_ERROR: Record<string, string> = {
    name: "server-form-name",
    slug: "server-form-slug",
    url: "server-form-url",
    command: "server-form-command",
    env: "server-form-env-key",
    oauthClientId: "server-form-oauth-client-id",
    headers: "server-form-headers-key",
  };

  function submit() {
    setSubmitted(true);
    // Validate the live values, not the rendered copy: the first submit
    // happens in the same tick as the `submitted` flip.
    const checked = validate(form);
    if (Object.values(checked).some((value) => value !== undefined)) {
      const first = Object.keys(FIELD_FOR_ERROR).find(
        (key) => checked[key as keyof typeof checked] !== undefined,
      );
      if (first !== undefined) {
        formRef.current
          ?.querySelector<HTMLElement>(`[data-testid="${FIELD_FOR_ERROR[first]}"]`)
          ?.focus();
      }
      return;
    }
    onSubmit(form);
  }

  const endpointPreview =
    endpointBase === null || endpointBase === undefined
      ? `/mcp/${form.slug || "…"}`
      : `${endpointBase.replace(/\/+$/, "")}/mcp/${form.slug || "…"}`;

  return (
    <form
      ref={formRef}
      className="flex flex-col gap-3"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      {/* Row 1: Icon / Name / Slug — the icon costs no height. */}
      <div className="grid grid-cols-[40px_1fr_1fr] items-start gap-3">
        {/* No extra top offset: Icon, Name and Slug share the field's 6px
            label→control rhythm (`specs/servers.md` → Icon), so the tile's
            top edge sits on the inputs' top edge. */}
        <div>
          <IconPicker
            value={form.icon}
            disabled={pending}
            onChange={(icon) => set("icon", icon)}
          />
        </div>
        <Field label="Name" error={show ? errors.name : undefined}>
          {({ errorId, invalid }) => (
            <Input
              data-testid="server-form-name"
              placeholder="Canva"
              value={form.name}
              autoFocus
              aria-invalid={invalid || undefined}
              aria-describedby={errorId}
              onChange={(e) => {
                const name = e.target.value;
                setForm((prev) => ({
                  ...prev,
                  name,
                  // Derived until the operator edits the slug themselves.
                  slug: slugTouched ? prev.slug : slugify(name),
                }));
              }}
              required
            />
          )}
        </Field>
        <Field label="Slug" error={(show ? errors.slug : undefined) ?? slugError ?? undefined}>
          {({ errorId, invalid }) => (
            <div
              className={cn(
                "flex h-10 items-center rounded-lg border bg-glass pl-3 focus-within:ring-2 focus-within:ring-ring/40",
                invalid ? "border-destructive/60" : "border-line",
              )}
            >
              <span className="font-mono text-[13px] text-faint">/mcp/</span>
              <input
                data-testid="server-form-slug"
                placeholder="canva"
                value={form.slug}
                aria-invalid={invalid || undefined}
                aria-describedby={errorId}
                onChange={(e) => {
                  setSlugTouched(true);
                  set("slug", e.target.value);
                }}
                required
                className="h-full min-w-0 flex-1 bg-transparent pr-3 font-mono text-[13px] text-ink outline-none placeholder:text-faint"
              />
            </div>
          )}
        </Field>
      </div>
      <p
        className={cn(
          "-mt-1 pl-[52px] font-mono text-[10px]/[14px]",
          isStdio ? "text-faint/60" : "text-faint",
        )}
        data-testid="server-form-endpoint-preview"
        title={isStdio ? "STDIO servers are reached through the gateway, not proxied" : undefined}
      >
        {endpointPreview}
      </p>

      <Field label="Transport">
        {() => (
          <Segmented
            testId="server-form-transport"
            options={TRANSPORTS}
            value={form.transport}
            onChange={(value) => set("transport", value as FormState["transport"])}
          />
        )}
      </Field>

      {isStdio ? (
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-[1.4fr_1fr] gap-3">
            <Field label="Command" error={errors.command}>
              {({ errorId, invalid }) => (
                <Input
                  data-testid="server-form-command"
                  placeholder="npx"
                  value={form.command}
                  aria-invalid={invalid || undefined}
                  aria-describedby={errorId}
                  onChange={(e) => set("command", e.target.value)}
                  required
                  className="font-mono"
                />
              )}
            </Field>
            <Field label="Arguments">
              {() => (
                <Input
                  data-testid="server-form-args"
                  placeholder="-y package@latest mcp"
                  value={form.args}
                  onChange={(e) => set("args", e.target.value)}
                  className="font-mono"
                />
              )}
            </Field>
          </div>
          {commandMessage && (
            <p
              data-testid="server-form-command-status"
              data-tone={commandMessage.tone}
              role="status"
              className={cn(
                "rounded-md border px-2.5 py-1.5 text-[11px]/[16px]",
                commandMessage.tone === "warn"
                  ? "border-destructive/30 bg-destructive/10 text-destructive"
                  : "border-line bg-glass text-muted",
              )}
            >
              {commandMessage.text}
            </p>
          )}
          <Field
            label="Environment"
            error={errors.env}
            hint={
              existing && existing.envKeys.length > 0
                ? `Stored keys: ${existing.envKeys.join(", ")}. Blank values keep stored secrets.`
                : "Values are write-only; they are never shown back."
            }
          >
            {() => (
              <KvEditor
                testId="server-form-env"
                rows={form.env}
                onChange={(rows) => set("env", rows)}
                keyPlaceholder="KEY"
                valuePlaceholder="value"
                addLabel="Add variable"
                maskValues
              />
            )}
          </Field>
        </div>
      ) : (
        <Field label="Server URL" error={errors.url}>
          {({ errorId, invalid }) => (
            <Input
              data-testid="server-form-url"
              type="url"
              inputMode="url"
              placeholder="https://mcp.canva.com/mcp"
              value={form.url}
              aria-invalid={invalid || undefined}
              aria-describedby={errorId}
              onChange={(e) => set("url", e.target.value)}
              required
              className="font-mono"
            />
          )}
        </Field>
      )}

      <div className="flex flex-col gap-2">
        <span className="text-[11px]/[16px] font-medium text-label">Authentication</span>
        <div role="radiogroup" aria-label="Authentication" data-testid="server-form-auth-mode" className="grid grid-cols-2 gap-2">
          {AUTH_MODES.map((mode) => {
            const active = form.authMode === mode.value;
            return (
              <button
                key={mode.value}
                type="button"
                role="radio"
                aria-checked={active}
                data-testid={`server-form-auth-mode-${mode.value}`}
                onClick={() => set("authMode", mode.value)}
                className={cn(
                  "flex h-[42px] items-center rounded-lg border px-3 text-left text-xs font-medium transition-colors",
                  active
                    ? "border-white/18 bg-glass-strong text-ink"
                    : "border-line bg-panel text-muted hover:text-ink",
                )}
              >
                {mode.label}
              </button>
            );
          })}
        </div>
      </div>

      {form.authMode !== "none" && (
        <div
          className="flex flex-col gap-3 rounded-lg border border-line bg-panel p-3"
          aria-live="polite"
        >
          <div className="flex items-center gap-2">
            <span className="text-[10px] font-medium uppercase tracking-[0.06em] text-faint">
              {AUTH_TITLES[form.authMode]}
            </span>
            {form.authMode === "oauth2_code" && (
              <span className="rounded border border-line px-1.5 py-0.5 text-[10px] font-medium text-muted">
                S256
              </span>
            )}
          </div>

          {form.authMode === "api_key" && (
            <>
              <div className="grid grid-cols-[140px_1fr] gap-3">
                <Field label="Location">
                  {() => (
                    <Select
                      value={form.apiKeyLocation}
                      disabled={pending}
                      onValueChange={(value) =>
                        set("apiKeyLocation", value as FormState["apiKeyLocation"])
                      }
                    >
                      <SelectTrigger data-testid="server-form-api-key-location">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="header" data-testid="server-form-api-key-location-header">
                          Header
                        </SelectItem>
                        <SelectItem value="query" data-testid="server-form-api-key-location-query">
                          Query
                        </SelectItem>
                      </SelectContent>
                    </Select>
                  )}
                </Field>
                <Field label="Header / query name">
                  {() => (
                    <Input
                      data-testid="server-form-api-key-name"
                      placeholder="Authorization"
                      value={form.apiKeyName}
                      onChange={(e) => set("apiKeyName", e.target.value)}
                      className="font-mono"
                    />
                  )}
                </Field>
              </div>
              <Field label="API key value" hint={keepApiKeyHint}>
                {() => (
                  <Input
                    data-testid="server-form-api-key-value"
                    type="password"
                    autoComplete="off"
                    placeholder={existing?.hasApiKey ? "•••••••• (stored)" : ""}
                    value={form.apiKeyValue}
                    onChange={(e) => set("apiKeyValue", e.target.value)}
                  />
                )}
              </Field>
            </>
          )}

          {(form.authMode === "oauth2_client_credentials" ||
            form.authMode === "oauth2_code") && (
            <>
              <Field
                label="Client ID"
                error={errors.oauthClientId}
                hint={
                  form.authMode === "oauth2_code"
                    ? "Leave blank to auto-register when the provider supports it."
                    : undefined
                }
              >
                {({ errorId, invalid }) => (
                  <Input
                    data-testid="server-form-oauth-client-id"
                    value={form.oauthClientId}
                    aria-invalid={invalid || undefined}
                    aria-describedby={errorId}
                    onChange={(e) => set("oauthClientId", e.target.value)}
                  />
                )}
              </Field>
              {form.authMode === "oauth2_code" && callbackUrl !== null && (
                <div className="space-y-1">
                  <p className="text-[11px]/[16px] font-medium text-label">
                    Redirect URI (register it with the provider if manual setup is needed)
                  </p>
                  <div className="flex items-center gap-2">
                    <code
                      data-testid="server-form-oauth-callback-url"
                      className="min-w-0 flex-1 break-all rounded-md border border-line bg-glass px-2 py-1.5 font-mono text-[11px] text-muted"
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
                    <p className="text-[11px]/[16px] text-faint" role="status">
                      The stored OAuth client will be cleared on save; a new one will be
                      auto-registered on the next authorization.
                    </p>
                  )}
                </div>
              )}
              <Field label="Client secret" hint={keepOauthHint}>
                {() => (
                  <Input
                    data-testid="server-form-oauth-client-secret"
                    type="password"
                    autoComplete="off"
                    onChange={(e) => set("oauthClientSecret", e.target.value)}
                  />
                )}
              </Field>
              <Field label="Scopes">
                {() => (
                  <Input
                    data-testid="server-form-oauth-scopes"
                    placeholder="read write"
                    value={form.oauthScopes}
                    onChange={(e) => set("oauthScopes", e.target.value)}
                  />
                )}
              </Field>
              {form.authMode === "oauth2_code" && (
                <div className="grid grid-cols-2 gap-3">
                  <Field label="Authorize URL">
                    {() => (
                      <Input
                        data-testid="server-form-oauth-authorize-url"
                        type="url"
                        value={form.oauthAuthorizeUrl}
                        onChange={(e) => set("oauthAuthorizeUrl", e.target.value)}
                        className="font-mono text-[11px]"
                      />
                    )}
                  </Field>
                  <Field label="Token URL">
                    {() => (
                      <Input
                        data-testid="server-form-oauth-token-url"
                        type="url"
                        value={form.oauthTokenUrl}
                        onChange={(e) => set("oauthTokenUrl", e.target.value)}
                        className="font-mono text-[11px]"
                      />
                    )}
                  </Field>
                </div>
              )}
            </>
          )}
        </div>
      )}

      {!isStdio && form.authMode !== "none" && (
        <div className="flex flex-col gap-2">
          <div className="flex items-baseline justify-between">
            <span className="text-[11px]/[16px] font-medium text-label">
              Custom headers
              <span className="ml-1.5 font-normal text-faint">sent on every upstream request</span>
            </span>
          </div>
          <KvEditor
            testId="server-form-headers"
            rows={form.headers}
            onChange={(rows) => set("headers", rows)}
            keyPlaceholder="X-Header"
            valuePlaceholder="value"
            addLabel="+ Add header"
          />
          {errors.headers !== undefined ? (
            <p className={FIELD_ERROR} role="alert">
              {errors.headers}
            </p>
          ) : (
            <p className="text-[10px]/[14px] text-faint">
              Reserved names: Authorization, Host, Content-Length. Credentials go in
              Authentication.
            </p>
          )}
        </div>
      )}

      <div className="sticky bottom-0 z-10 -mx-6 mt-1 flex items-center justify-between gap-3 border-t border-white/10 bg-elevated px-6 py-3.5">
        <div className="flex items-center gap-2.5">
          <button
            type="button"
            role="switch"
            aria-checked={form.enabled}
            data-testid="server-form-enabled"
            onClick={() => set("enabled", !form.enabled)}
            className="console-switch"
          >
            <span aria-hidden="true" />
          </button>
          <div className="leading-tight">
            <p className="text-xs/[16px] font-medium text-label">Enable server</p>
            <p className="text-[10px]/[14px] text-faint">
              {form.enabled ? "The gateway connects on save." : "Saved, but not connected."}
            </p>
          </div>
        </div>
        <div className="flex items-center gap-2">
          {onCancel !== undefined && (
            <Button type="button" variant="outline" onClick={onCancel} disabled={pending}>
              Cancel
            </Button>
          )}
          <Button
            type="submit"
            data-testid="server-form-submit"
            disabled={pending}
            className="bg-ink text-black hover:bg-ink/90"
          >
            {pending ? "Saving…" : submitLabel}
          </Button>
        </div>
      </div>
    </form>
  );
}
