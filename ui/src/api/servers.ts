import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "./client.ts";
/**
 * Typed client for `/api/mcp-servers` + `/api/catalog` (plan 04 Task 2).
 *
 * Wire shapes mirror Rust exactly:
 * - `ServerView` = `McpServerSummary` (flattened, secret-free) + `status`.
 * - `ServerStatus` is internally tagged on `status` (`connected` carries
 *   `tools`/`since`, `reconnecting` carries `attempt`/`last_error`, ...).
 * - `transport`: `streamable_http | sse | stdio`; `auth_mode`:
 *   `none | api_key | oauth2_client_credentials | oauth2_code`.
 *
 * SECRET RULE (edit path): the API never returns secret values, and a PUT
 * with a present `auth`/`env` *replaces* the stored ones wholesale
 * (`handlers/mcp_servers.rs` update). So on edit, blank secret fields
 * must OMIT the whole `auth` object (and blank rows omit `env`/`headers`)
 * — sending empty strings would wipe the stored credentials. Only a
 * freshly typed value is sent. See `toServerInput` + `EditServerForms`.
 */

export type Transport = "streamable_http" | "sse" | "stdio";

export type AuthMode = "none" | "api_key" | "oauth2_client_credentials" | "oauth2_code";

export type ApiKeyLocation = "header" | "query";

/** Internally-tagged supervisor status (`#[serde(tag = "status")]`). */
export type ServerStatus =
  | { status: "disabled" }
  | { status: "connecting" }
  | { status: "connected"; tools: number; since: string }
  | { status: "reconnecting"; attempt: number; last_error: string }
  | { status: "needs_reauth" }
  | { status: "failed"; last_error: string };

/** Secret-free auth summary returned in place of `auth_config`. */
export interface AuthSummary {
  has_api_key: boolean;
  api_key_location: ApiKeyLocation | null;
  api_key_header: string | null;
  has_oauth_client_secret: boolean;
  oauth_client_id: string | null;
  header_names: string[];
}

/** STDIO command resolvability (`CommandAvailability`, snake_case wire). */
export type CommandAvailability = "host" | "managed" | "missing";

/** Non-fetching probe result: curated, secret-free detail only (never raw OS/network text). */
export interface CommandStatus {
  status: CommandAvailability;
  detail: string;
}

/** Per-account supervisor status (contracts §27). */
export type AccountStatus =
  | "connected"
  | "connecting"
  | "reconnecting"
  | "needs_reauth"
  | "unavailable"
  | "disabled";

/** Secret-free OAuth client summary of one account. */
export interface AccountOAuthView {
  configured: boolean;
  client_id: string | null;
  has_client_secret: boolean;
  authorize_url: string | null;
  token_url: string | null;
  scopes: string[];
}

/** Secret-free account row embedded in `ServerView` (contracts §31). */
export interface AccountSummary {
  id: string;
  name: string;
  handle: string;
  is_primary: boolean;
  enabled: boolean;
  status: AccountStatus;
}

/** `GET /api/mcp-servers/{id}/accounts` element (contracts §27). */
export interface AccountView extends AccountSummary {
  server_id: string;
  email: string | null;
  oauth: AccountOAuthView | null;
  created_at: string;
  updated_at: string;
}

/** Account create/update body; `handle` is server-derived and never sent. */
export interface AccountInput {
  name?: string;
  email?: string | null;
  enabled?: boolean;
  auth?: AuthConfigInput;
  env?: Record<string, string>;
  clear_oauth2?: boolean;
}

export interface AccountCreateInput extends AccountInput {
  name: string;
}

/** `GET /api/mcp-servers` element: redacted summary + live status. */
export interface ServerView {
  id: string;
  slug: string;
  name: string;
  transport: Transport;
  url: string | null;
  command: string | null;
  args: string[];
  env_keys: string[];
  auth_mode: AuthMode;
  auth: AuthSummary;
  enabled: boolean;
  created_at: string;
  updated_at: string;
  verified_at: string | null;
  status: ServerStatus;
  account_count: number;
  accounts: AccountSummary[];
  /** STDIO-only probe fields; absent for HTTP/SSE records. */
  command_status?: CommandAvailability;
  command_detail?: string;
  /**
   * Gateway endpoint (`<public_base_url>/mcp/<slug>`); `null` when the
   * deployment sets no `public_base_url` (the page then composes it from
   * the origin). Never the upstream URL.
   */
  base_url: string | null;
  /** Authenticated, cache-busted icon URL; `null` when the server has none. */
  icon_url: string | null;
}

/** `GET /api/catalog` element. */
export interface CatalogEntry {
  slug: string;
  name: string;
  description: string;
  transport: Transport;
  url: string | null;
  command: string | null;
  args: string[];
  auth_mode: AuthMode;
  /** Card group: `code | docs | design | issues | search`. */
  category: string;
  /** Display string for the implemented auth mode, naming the vendor constraint. */
  auth_detail: string;
  /** Card endpoint line: the URL, or `command args` for STDIO entries. */
  endpoint: string;
  doc_url: string;
  verified_at: string | null;
  configured: boolean;
}

/** `POST /api/mcp-servers` icon input: validated base64 bytes (ADR-004). */
export interface IconInput {
  mime: string;
  data_base64: string;
}

/**
 * A picked icon held by the form: the wire fields plus nothing else —
 * the preview is the same base64 string, so no object URL leaks.
 */
export interface IconDraft extends IconInput {
  /** Original file name, for the picker's title/aria text. */
  name: string;
}

/** `POST /api/mcp-servers/:id/test` response. */
export interface TestResult {
  status: ServerStatus;
  tools: number;
}

/** `POST /api/mcp-servers/:id[/accounts/:account_id]/oauth/authorize` response. */
export interface AuthorizeResult {
  authorize_url: string;
  account_id: string;
}

export interface ApiKeyAuthInput {
  location: ApiKeyLocation;
  name: string;
  value: string;
}

export interface OAuth2AuthInput {
  client_id: string;
  client_secret: string | null;
  scopes: string[];
  authorize_url: string | null;
  token_url: string | null;
}

export interface AuthConfigInput {
  api_key: ApiKeyAuthInput | null;
  oauth2: OAuth2AuthInput | null;
  headers: Record<string, string>;
}

/**
 * POST/PUT body. Optional fields are OMITTED (never `undefined`-filled by
 * the caller) so the server's partial-update merge keeps stored values —
 * see the SECRET RULE above. `url`/`command` are present only for the
 * matching transport (the server rejects cross-transport wiring).
 */
export interface ServerInput {
  slug: string;
  name: string;
  transport: Transport;
  url?: string;
  command?: string;
  args: string[];
  env?: Record<string, string>;
  auth_mode: AuthMode;
  auth?: AuthConfigInput;
  /** Update-only explicit clear of the stored OAuth client; omitted otherwise. */
  clear_oauth2?: boolean;
  enabled: boolean;
  /** Absent keeps the stored icon (update) / means none (create); `null` clears. */
  icon?: IconInput | null;
}

/**
 * One key/value row in the form editors (env vars, custom headers).
 * `id` is a client-only stable React key assigned at row creation —
 * index keys remount inputs on row removal. Optional so wire-shaped
 * fixtures stay valid; `toServerInput` never reads it.
 */
export interface KvRow {
  id?: string;
  key: string;
  value: string;
}

/**
 * Form state shared by create, edit, and catalog prefill. KV editors keep
 * rows (so blank trailing rows render); whitespace splitting happens in
 * `toServerInput`.
 */
export interface FormState {
  slug: string;
  name: string;
  transport: Transport;
  url: string;
  command: string;
  /** Whitespace-separated args line, e.g. `"-y shadcn@latest mcp"`. */
  args: string;
  env: KvRow[];
  authMode: AuthMode;
  apiKeyLocation: ApiKeyLocation;
  apiKeyName: string;
  /** Blank on edit = keep stored key (omitted from payload). */
  apiKeyValue: string;
  oauthClientId: string;
  /** Blank on edit = keep stored secret (omitted from payload). */
  oauthClientSecret: string;
  /** Edit-only: explicit "Clear OAuth client" pressed (sends clear_oauth2). */
  oauthClearClient: boolean;
  /** Whitespace-separated scope list. */
  oauthScopes: string;
  oauthAuthorizeUrl: string;
  oauthTokenUrl: string;
  headers: KvRow[];
  enabled: boolean;
  /** Icon picked in this form session (never the stored one). */
  icon: IconDraft | null;
  /** Edit-only: the admin removed the stored icon (sends `icon: null`). */
  iconRemoved: boolean;
}

/**
 * What the edit form knows about the stored record's secrets (from
 * `AuthSummary` + `env_keys`): only *presence* — never values. Used to
 * render "leave blank to keep" hints and to decide omission.
 */
export interface EditServerForms {
  hasApiKey: boolean;
  hasOauthSecret: boolean;
  /** Stored client_id presence (non-secret): gates the Clear action. */
  hasOauthClientId: boolean;
  envKeys: string[];
  headerNames: string[];
}

/**
 * Map a probe result to a form status line. `host`/`managed` → `ok`;
 * `missing` is `warn` when the command cannot run at all, but a
 * "will download on first connect" missing is informational (`ok`)
 * — first connect will provision it. Text is the curated detail
 * verbatim (the server builds it secret-free — raw detail never
 * reaches the API, spec D10).
 */
export function commandStatusMessage(
  status: CommandAvailability,
  detail: string,
): { tone: "ok" | "warn"; text: string } {
  if (status !== "missing") return { tone: "ok", text: detail };
  if (detail.includes("will download on first connect")) {
    return { tone: "ok", text: detail };
  }
  return { tone: "warn", text: detail };
}

/** Preview probe for an unsaved form; never downloads (stat/PATH server-side). */
export function probeCommandStatus(input: {
  transport: string;
  command: string;
}): Promise<CommandStatus> {
  return api<CommandStatus>("/api/mcp-servers/command-status", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

/**
 * Parked-row reason for a `failed` STDIO record: the curated probe
 * detail when present, else the stable `last_error` code. Never raw
 * connect detail (tracing-only server-side).
 */
export function failedReason(server: Pick<ServerView, "status" | "command_detail">): string | null {
  if (server.status.status !== "failed") return null;
  return server.command_detail ?? server.status.last_error;
}

/**
 * Prefill a create form from a catalog entry. Secret fields start blank
 * (the catalog template carries names/locations, never values); the
 * admin types the key / OAuth client after picking the entry.
 */
export function catalogPrefill(entry: CatalogEntry): FormState {
  return {
    slug: entry.slug,
    name: entry.name,
    transport: entry.transport,
    url: entry.url ?? "",
    command: entry.command ?? "",
    args: entry.args.join(" "),
    env: [],
    authMode: entry.auth_mode,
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
  };
}

/** Split a whitespace-separated line into tokens, dropping empties. */
function splitWords(line: string): string[] {
  return line.split(/\s+/).filter((w) => w.length > 0);
}

/** KV rows → record, dropping rows with a blank key. */
export function rowsToRecord(rows: KvRow[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const row of rows) {
    const key = row.key.trim();
    if (key.length > 0) out[key] = row.value;
  }
  return out;
}

/**
 * Build the POST/PUT payload from form state.
 *
 * - HTTP-family transports send `url` only; stdio sends `command` only
 *   (cross-transport wiring is rejected server-side).
 * - `args` splits on whitespace (no quoting support — matches the
 *   catalog's simple token lists).
 * - Create: `auth` always present for the chosen mode (server validates);
 *   `env` present only for stdio.
 * - Edit: a blank secret value omits the WHOLE `auth` object so the
 *   server merges over the stored credentials instead of replacing them
 *   with empty strings (see module SECRET RULE). Likewise blank KV rows
 *   omit `env`/`headers` entirely rather than sending `{}` wipes.
 */
export function toServerInput(
  form: FormState,
  ctx: { mode: "create" } | { mode: "edit"; existing: EditServerForms },
): ServerInput {
  const isStdio = form.transport === "stdio";
  const input: ServerInput = {
    slug: form.slug.trim(),
    name: form.name.trim(),
    transport: form.transport,
    args: splitWords(form.args),
    auth_mode: form.authMode,
    enabled: form.enabled,
  };
  if (isStdio) {
    input.command = form.command.trim();
  } else {
    input.url = form.url.trim();
  }

  const env = rowsToRecord(form.env);
  if (isStdio && (ctx.mode === "create" || Object.keys(env).length > 0)) {
    input.env = env;
  }

  const headers = rowsToRecord(form.headers);
  const blank = (s: string) => s.trim().length === 0;

  // Icon tri-state: a picked icon replaces, an explicit removal clears
  // (edit only; a create has nothing stored to clear), absent keeps.
  if (form.icon !== null) {
    input.icon = { mime: form.icon.mime, data_base64: form.icon.data_base64 };
  } else if (ctx.mode === "edit" && form.iconRemoved) {
    input.icon = null;
  }

  if (form.authMode === "none") {
    // No secret-bearing block; on edit there is nothing to replace.
    if (ctx.mode === "create") {
      input.auth = { api_key: null, oauth2: null, headers };
    }
    return input;
  }

  if (form.authMode === "api_key") {
    if (ctx.mode === "edit" && blank(form.apiKeyValue)) return input; // keep stored key
    input.auth = {
      api_key: {
        location: form.apiKeyLocation,
        name: form.apiKeyName.trim(),
        value: form.apiKeyValue,
      },
      oauth2: null,
      headers,
    };
    return input;
  }

  // oauth2_client_credentials | oauth2_code
  // Explicit clear (edit only) is the ONE signal that may wipe the
  // stored client; it wins over a simultaneously typed replacement,
  // matching the server update merge order.
  if (ctx.mode === "edit" && form.oauthClearClient) {
    input.clear_oauth2 = true;
    return input;
  }
  if (ctx.mode === "edit" && blank(form.oauthClientSecret)) return input; // keep stored secret
  input.auth = {
    api_key: null,
    oauth2: {
      client_id: form.oauthClientId.trim(),
      client_secret: form.oauthClientSecret.trim() || null,
      scopes: splitWords(form.oauthScopes),
      authorize_url: form.oauthAuthorizeUrl.trim() || null,
      token_url: form.oauthTokenUrl.trim() || null,
    },
    headers,
  };
  return input;
}

/**
 * Normalize an account create/update payload: trim name/email, drop blank
 * optional fields so the server keeps stored values, and keep `clear_oauth2`
 * only when explicitly true. Secrets in `auth`/`env` are forwarded verbatim
 * when present; blank secrets are omitted by the caller.
 */
export function toAccountInput(input: AccountInput): AccountInput {
  const out: AccountInput = {};
  if (input.name !== undefined) {
    const name = input.name.trim();
    if (name.length > 0) out.name = name;
  }
  if (input.email !== undefined) {
    out.email = input.email === null ? null : input.email.trim() || null;
  }
  if (input.enabled !== undefined) out.enabled = input.enabled;
  if (input.auth !== undefined) out.auth = input.auth;
  if (input.env !== undefined) {
    const env: Record<string, string> = {};
    for (const [key, value] of Object.entries(input.env)) {
      const trimmed = key.trim();
      if (trimmed.length > 0) env[trimmed] = value;
    }
    if (Object.keys(env).length > 0) out.env = env;
  }
  if (input.clear_oauth2 === true) out.clear_oauth2 = true;
  return out;
}

export const SERVERS_QUERY_KEY = ["mcp-servers"] as const;
export const CATALOG_QUERY_KEY = ["catalog"] as const;
export const SERVER_ACCOUNTS_QUERY_KEY = ["mcp-server-accounts"] as const;

/**
 * Global OAuth callback URL shown to the admin (authorize dialog +
 * edit form): the single redirect URI every `oauth2_code` server
 * shares, derived from the deployment origin (`/api/me`
 * `public_base_url` via `resolveBaseUrl`, or the page origin).
 * Trailing slashes on the base are trimmed, matching the server's
 * `callback_url()` construction.
 */
export function oauthCallbackUrl(base: string): string {
  return `${base.trim().replace(/\/+$/, "")}/api/oauth/callback`;
}

/**
 * Server list, polled every 5 s so supervisor status changes (connect,
 * reconnect, needs_reauth) show up without a manual refresh (plan 04).
 */
export function useServers() {
  return useQuery<ServerView[]>({
    queryKey: SERVERS_QUERY_KEY,
    queryFn: () => api<ServerView[]>("/api/mcp-servers"),
    refetchInterval: 5_000,
  });
}

/** Accounts of one server, polled every 5 s while a dialog is open. */
export function useServerAccounts(serverId: string | null) {
  return useQuery<AccountView[]>({
    queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], serverId] as const,
    queryFn: () =>
      api<AccountView[]>(
        `/api/mcp-servers/${encodeURIComponent(serverId ?? "")}/accounts`,
      ),
    enabled: serverId !== null,
    refetchInterval: 5_000,
  });
}

function invalidateAccountViews(
  queryClient: ReturnType<typeof useQueryClient>,
  serverId: string,
) {
  void queryClient.invalidateQueries({
    queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], serverId],
  });
  void queryClient.invalidateQueries({ queryKey: SERVERS_QUERY_KEY });
}

export function useCreateAccount(serverId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: AccountCreateInput) =>
      api<AccountView>(`/api/mcp-servers/${encodeURIComponent(serverId)}/accounts`, {
        method: "POST",
        body: JSON.stringify(toAccountInput(input)),
      }),
    onSuccess: () => invalidateAccountViews(queryClient, serverId),
  });
}

export function useUpdateAccount(serverId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      accountId,
      input,
    }: {
      accountId: string;
      input: AccountInput;
    }) =>
      api<AccountView>(
        `/api/mcp-servers/${encodeURIComponent(serverId)}/accounts/${encodeURIComponent(accountId)}`,
        {
          method: "PUT",
          body: JSON.stringify(toAccountInput(input)),
        },
      ),
    onSuccess: () => invalidateAccountViews(queryClient, serverId),
  });
}

export function useDeleteAccount(serverId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (accountId: string) =>
      api<unknown>(
        `/api/mcp-servers/${encodeURIComponent(serverId)}/accounts/${encodeURIComponent(accountId)}`,
        { method: "DELETE" },
      ),
    onSuccess: () => invalidateAccountViews(queryClient, serverId),
  });
}

export function useAuthorizeAccount(serverId: string) {
  return useMutation({
    mutationFn: (accountId: string) =>
      api<AuthorizeResult>(
        `/api/mcp-servers/${encodeURIComponent(serverId)}/accounts/${encodeURIComponent(accountId)}/oauth/authorize`,
        { method: "POST" },
      ),
  });
}

/** Built-in catalog entries with the `configured` flag. */
export function useCatalog() {
  return useQuery<CatalogEntry[]>({
    queryKey: CATALOG_QUERY_KEY,
    queryFn: () => api<CatalogEntry[]>("/api/catalog"),
  });
}

export function useCreateServer() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: ServerInput) =>
      api<ServerView>("/api/mcp-servers", { method: "POST", body: JSON.stringify(input) }),
    onSuccess: (created) => {
      void queryClient.invalidateQueries({ queryKey: SERVERS_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: CATALOG_QUERY_KEY });
      void queryClient.invalidateQueries({
        queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], created.id],
      });
    },
  });
}

export function useUpdateServer(id: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: ServerInput) =>
      api<ServerView>(`/api/mcp-servers/${encodeURIComponent(id)}`, {
        method: "PUT",
        body: JSON.stringify(input),
      }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: SERVERS_QUERY_KEY });
      void queryClient.invalidateQueries({
        queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], id],
      });
    },
  });
}

/**
 * Partial-PUT body for the enable/disable shortcut. Carries only
 * `enabled`: every other `ServerInput` field is optional and the
 * update handler keeps the stored value for absent fields, so
 * toggling never needs the full edit dialog (or its secrets).
 */
export function toServerEnabledInput(enabled: boolean): { enabled: boolean } {
  return { enabled };
}

/** Enable/disable a server in place (row action; no dialog round-trip). */
export function useSetServerEnabled() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, enabled }: { id: string; enabled: boolean }) =>
      api<ServerView>(`/api/mcp-servers/${encodeURIComponent(id)}`, {
        method: "PUT",
        body: JSON.stringify(toServerEnabledInput(enabled)),
      }),
    onSuccess: (_data, variables) => {
      void queryClient.invalidateQueries({ queryKey: SERVERS_QUERY_KEY });
      void queryClient.invalidateQueries({
        queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], variables.id],
      });
    },
  });
}

export function useDeleteServer() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) =>
      api<unknown>(`/api/mcp-servers/${encodeURIComponent(id)}`, { method: "DELETE" }),
    onSuccess: (_data, id) => {
      void queryClient.invalidateQueries({ queryKey: SERVERS_QUERY_KEY });
      void queryClient.invalidateQueries({ queryKey: CATALOG_QUERY_KEY });
      void queryClient.invalidateQueries({
        queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], id],
      });
    },
  });
}

/**
 * Drop the stored credential (OAuth token or API key value) and reconnect:
 * the server re-parks in `needs_reauth`. Returns the fresh view.
 */
export function useDisconnectServer() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) =>
      api<ServerView>(`/api/mcp-servers/${encodeURIComponent(id)}/disconnect`, {
        method: "POST",
      }),
    onSuccess: (_data, id) => {
      void queryClient.invalidateQueries({ queryKey: SERVERS_QUERY_KEY });
      void queryClient.invalidateQueries({
        queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], id],
      });
    },
  });
}

/** Force a fresh connect and report status + tool count. */
export function useTestServer() {
  return useMutation({
    mutationFn: (id: string) =>
      api<TestResult>(`/api/mcp-servers/${encodeURIComponent(id)}/test`, { method: "POST" }),
  });
}

/** One tool in a server's snapshot (`ToolDef` on the wire; schema omitted, picker needs labels). */
export interface ServerToolDef {
  name: string;
  title?: string | null;
  description?: string | null;
}

/** Layer-1 tool cache snapshot for one server: key and fetch, no hook. */
export function serverToolsQuery(id: string) {
  return {
    queryKey: ["mcp-server-tools", id] as const,
    queryFn: () =>
      api<{ server_id: string; tools: ServerToolDef[]; fetched_at: string; stale: boolean }>(
        `/api/mcp-servers/${encodeURIComponent(id)}/tools`,
      ),
  };
}

/** Layer-1 tool cache snapshot (Tools action + picker source). */
export function useServerTools(id: string | null) {
  return useQuery({
    ...serverToolsQuery(id ?? ""),
    enabled: id !== null,
  });
}

/**
 * Complete a pending OAuth2 code flow by pasting the provider's
 * redirect URL (cross-device / unreachable-callback fallback).
 * Same completion path server-side as the GET callback; success
 * response is `{"status":"complete"}`.
 */
export function useCompleteOAuth() {
  return useMutation({
    mutationFn: (url: string) =>
      api<{ status: string }>("/api/oauth/complete", {
        method: "POST",
        body: JSON.stringify({ url }),
      }),
  });
}

/** Begin the OAuth2 code flow; caller opens `authorize_url` in a new tab. */
export function useAuthorizeServer() {
  return useMutation({
    mutationFn: (id: string) =>
      api<AuthorizeResult>(`/api/mcp-servers/${encodeURIComponent(id)}/oauth/authorize`, {
        method: "POST",
      }),
  });
}
