import { useEffect, useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  SERVER_ACCOUNTS_QUERY_KEY,
  rowsToRecord,
  useAuthorizeAccount,
  useCreateAccount,
  useDeleteAccount,
  useServerAccounts,
  useUpdateAccount,
  type AccountInput,
  type AccountView,
  type KvRow,
  type ServerView,
} from "../../../api/servers";
import { useMe } from "../../../lib/session";
import { resolveBaseUrl } from "../../../lib/connect";
import { AuthorizeDialog } from "../AuthorizeDialog";
import { AccountStatusBadge, AccountsList, oauthActionLabel } from "./AccountsList";
import { Alert } from "@/components/ui/alert";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { cn } from "@/lib/utils";

/**
 * Servers / Accounts dialog plus the Account Create / Account Edit form
 * (`docs/architecture/plan.md` artboards `6txt5q7xxu81`, `42c00gv0qdi3`,
 * `qktuj46lb23l`, `hll2bvsp25o6`). The dialog owns the list, the form
 * switch, the delete confirmation and the per-account OAuth authorize
 * hand-off; the API hooks own invalidation and polling.
 */

export interface AccountFormValues {
  name: string;
  email: string;
  enabled: boolean;
  apiKey: string;
  oauthClientId: string;
  oauthClientSecret: string;
  oauthAuthorizeUrl: string;
  oauthTokenUrl: string;
  oauthScopes: string;
  replaceClient: boolean;
  env: KvRow[];
}

export function blankAccountForm(): AccountFormValues {
  return {
    name: "",
    email: "",
    enabled: true,
    apiKey: "",
    oauthClientId: "",
    oauthClientSecret: "",
    oauthAuthorizeUrl: "",
    oauthTokenUrl: "",
    oauthScopes: "",
    replaceClient: false,
    env: [],
  };
}

export function accountFormFromAccount(account: AccountView): AccountFormValues {
  return {
    name: account.name,
    email: account.email ?? "",
    enabled: account.enabled,
    apiKey: "",
    oauthClientId: account.oauth?.client_id ?? "",
    oauthClientSecret: "",
    oauthAuthorizeUrl: account.oauth?.authorize_url ?? "",
    oauthTokenUrl: account.oauth?.token_url ?? "",
    oauthScopes: (account.oauth?.scopes ?? []).join(" "),
    replaceClient: false,
    env: [],
  };
}

function splitScopes(line: string): string[] {
  return line
    .split(/\s+/)
    .map((scope) => scope.trim())
    .filter((scope) => scope.length > 0);
}

/**
 * Form → POST/PUT account payload. Blank optional fields are omitted so an
 * edit keeps stored credentials; `handle` is never sent. Single-account
 * implicit auth stays absent until the admin enters a credential.
 */
export function accountFormToInput(
  server: ServerView,
  values: AccountFormValues,
  mode: { kind: "create" } | { kind: "edit"; account: AccountView },
): AccountInput & { name: string } {
  const input: AccountInput & { name: string } = {
    name: values.name.trim(),
    email: values.email.trim().length > 0 ? values.email.trim() : null,
    enabled: values.enabled,
  };
  if (server.auth_mode === "api_key") {
    const value = values.apiKey.trim();
    if (value.length > 0) {
      const location = server.auth.api_key_location ?? "header";
      const name =
        server.auth.api_key_header ?? (location === "query" ? "key" : "Authorization");
      input.auth = {
        api_key: { location, name, value },
        oauth2: null,
        headers: {},
      };
    }
  } else if (
    server.auth_mode === "oauth2_code" ||
    server.auth_mode === "oauth2_client_credentials"
  ) {
    const shouldSend =
      mode.kind === "create"
        ? values.oauthClientId.trim().length > 0 ||
          values.oauthClientSecret.trim().length > 0 ||
          values.oauthTokenUrl.trim().length > 0 ||
          values.oauthAuthorizeUrl.trim().length > 0 ||
          values.oauthScopes.trim().length > 0
        : values.replaceClient;
    if (shouldSend) {
      input.auth = {
        api_key: null,
        oauth2: {
          client_id: values.oauthClientId.trim(),
          client_secret:
            values.oauthClientSecret.trim().length > 0 ? values.oauthClientSecret : null,
          scopes: splitScopes(values.oauthScopes),
          authorize_url: values.oauthAuthorizeUrl.trim() || null,
          token_url: values.oauthTokenUrl.trim() || null,
        },
        headers: {},
      };
    }
  }
  if (server.transport === "stdio") {
    const env = rowsToRecord(values.env);
    if (Object.keys(env).length > 0) input.env = env;
  }
  return input;
}

export function validateAccountForm(
  server: ServerView,
  values: AccountFormValues,
  mode: { kind: "create" } | { kind: "edit"; account: AccountView },
): string | null {
  if (values.name.trim().length === 0) return "Name is required.";
  if (server.auth_mode === "api_key" && mode.kind === "create" && values.apiKey.trim().length === 0) {
    return "API key is required.";
  }
  if (server.auth_mode === "oauth2_code") {
    const editingClient = mode.kind === "edit" && values.replaceClient;
    const creatingClient = mode.kind === "create";
    if (
      (editingClient || creatingClient) &&
      values.oauthClientId.trim().length === 0 &&
      values.oauthClientSecret.trim().length > 0
    ) {
      return "Client ID is required when a client secret is entered.";
    }
    if (editingClient && values.oauthClientId.trim().length === 0) {
      return "Client ID is required.";
    }
  }
  if (
    server.auth_mode === "oauth2_client_credentials" &&
    (mode.kind === "create" || values.replaceClient)
  ) {
    if (values.oauthClientId.trim().length === 0) return "Client ID is required.";
    if (values.oauthClientSecret.trim().length === 0) return "Client secret is required.";
    if (values.oauthTokenUrl.trim().length === 0) return "Token URL is required.";
  }
  return null;
}

function EnvEditor({
  rows,
  onChange,
  disabled,
}: {
  rows: KvRow[];
  onChange: (rows: KvRow[]) => void;
  disabled: boolean;
}) {
  const update = (index: number, patch: Partial<KvRow>) =>
    onChange(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  return (
    <div className="space-y-2">
      {rows.map((row, index) => (
        <div
          key={row.id ?? `env-${index}`}
          className="flex items-center gap-2 rounded-[10px] border border-line bg-elevated p-[5px] pl-1.5"
        >
          <Input
            aria-label="Environment key"
            data-testid="account-form-env-key"
            placeholder="KEY"
            value={row.key}
            disabled={disabled}
            onChange={(e) => update(index, { key: e.target.value })}
            className="h-7 min-h-7 flex-1 rounded-md px-2 font-mono text-[11px]"
          />
          <Input
            aria-label="Environment value"
            data-testid="account-form-env-value"
            type="password"
            autoComplete="off"
            placeholder="value"
            value={row.value}
            disabled={disabled}
            onChange={(e) => update(index, { value: e.target.value })}
            className="h-7 min-h-7 flex-[1.25] rounded-md px-2 font-mono text-[11px]"
          />
          <button
            type="button"
            data-testid="account-form-env-remove"
            aria-label="Remove environment variable"
            disabled={disabled}
            onClick={() => onChange(rows.filter((_, i) => i !== index))}
            className="flex size-6 shrink-0 items-center justify-center rounded-md text-faint hover:bg-glass-strong hover:text-ink"
          >
            ×
          </button>
        </div>
      ))}
      <button
        type="button"
        data-testid="account-form-env-add"
        disabled={disabled}
        onClick={() => onChange([...rows, { id: crypto.randomUUID(), key: "", value: "" }])}
        className="text-[11px]/[16px] font-medium text-muted hover:text-ink"
      >
        Add variable
      </button>
    </div>
  );
}

function AccountForm({
  server,
  mode,
  pending,
  error,
  onSubmit,
  onCancel,
  onDelete,
  onReauthorize,
}: {
  server: ServerView;
  mode: { kind: "create" } | { kind: "edit"; account: AccountView };
  pending: boolean;
  error: string | null;
  onSubmit: (values: AccountFormValues) => void;
  onCancel: () => void;
  onDelete: () => void;
  onReauthorize: () => void;
}) {
  const editing = mode.kind === "edit";
  const account = editing ? mode.account : null;
  const [values, setValues] = useState<AccountFormValues>(() =>
    account === null ? blankAccountForm() : accountFormFromAccount(account),
  );
  const [localError, setLocalError] = useState<string | null>(null);
  const isOAuth =
    server.auth_mode === "oauth2_code" || server.auth_mode === "oauth2_client_credentials";
  const showOAuthFields = isOAuth && (!editing || values.replaceClient);
  const disableEnabled =
    editing && account !== null && account.is_primary && server.enabled;
  const shownError = localError ?? error;

  function patch(next: Partial<AccountFormValues>): void {
    setLocalError(null);
    setValues((prev) => ({ ...prev, ...next }));
  }

  function keepCurrentClient(): void {
    if (account === null) return;
    const initial = accountFormFromAccount(account);
    setLocalError(null);
    setValues((prev) => ({
      ...prev,
      replaceClient: false,
      oauthClientId: initial.oauthClientId,
      oauthClientSecret: "",
      oauthAuthorizeUrl: initial.oauthAuthorizeUrl,
      oauthTokenUrl: initial.oauthTokenUrl,
      oauthScopes: initial.oauthScopes,
    }));
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    const validation = validateAccountForm(server, values, mode);
    if (validation !== null) {
      setLocalError(validation);
      return;
    }
    onSubmit(values);
  }

  return (
    <form
      data-testid="account-form"
      onSubmit={handleSubmit}
      className="flex min-h-0 flex-1 flex-col"
    >
      <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 pb-3 sm:px-6">
        {shownError !== null ? (
          <Alert variant="destructive" role="alert" data-testid="account-form-error">
            {shownError}
          </Alert>
        ) : null}

        <div className="flex flex-col gap-1.5">
          <Label className="flex flex-col gap-1.5">
            <span className="text-[13px] font-medium text-ink">
              Name <span className="font-normal text-faint">Required</span>
            </span>
            <Input
              data-testid="account-form-name"
              placeholder="Canva personal"
              value={values.name}
              disabled={pending}
              aria-invalid={localError === "Name is required." || undefined}
              onChange={(e) => patch({ name: e.target.value })}
            />
          </Label>
        </div>

        <div className="flex flex-col gap-1.5">
          <Label className="flex flex-col gap-1.5">
            <span className="text-[13px] font-medium text-ink">
              Email{" "}
              <span className="font-normal text-faint">
                {editing ? "optional" : "optional identity metadata"}
              </span>
            </span>
            <Input
              data-testid="account-form-email"
              type="email"
              placeholder="me@example.com"
              value={values.email}
              disabled={pending}
              onChange={(e) => patch({ email: e.target.value })}
            />
          </Label>
        </div>

        {isOAuth && editing && !values.replaceClient && account !== null ? (
          <div
            data-testid="account-form-oauth-summary"
            className="flex flex-col gap-2.5 rounded-[10px] border border-line bg-panel p-3.5"
          >
            <div className="flex items-center justify-between gap-2">
              <span className="text-[12px] font-semibold uppercase tracking-[0.06em] text-muted">
                OAuth credential
              </span>
              <AccountStatusBadge testId="account-form-oauth-status" status={account.status} />
            </div>
            <p
              data-testid="account-form-oauth-summary-line"
              className="text-[12px]/[16px] text-faint"
            >
              Client {account.oauth?.client_id ?? "auto-registered on authorize"} ·{" "}
              {account.oauth?.has_client_secret ? "client secret stored" : "no client secret"} ·
              stored under account AAD
            </p>
            <div className="flex flex-wrap gap-2.5">
              {server.auth_mode === "oauth2_code" ? (
                <Button
                  type="button"
                  variant={account.status === "needs_reauth" ? "default" : "outline"}
                  size="sm"
                  data-testid="account-form-reauthorize"
                  disabled={pending}
                  onClick={onReauthorize}
                  className={cn(
                    "h-[34px] rounded-lg px-3 text-[12px]",
                    account.status === "needs_reauth" &&
                      "bg-ink font-semibold text-black hover:bg-ink/90",
                  )}
                >
                  {oauthActionLabel(account)}
                </Button>
              ) : null}
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="account-form-replace-client"
                disabled={pending}
                onClick={() => patch({ replaceClient: true })}
                className="h-[34px] rounded-lg px-3 text-[12px]"
              >
                Replace client
              </Button>
            </div>
          </div>
        ) : null}

        {isOAuth && showOAuthFields ? (
          <div
            data-testid="account-form-oauth-fields"
            className="flex flex-col gap-2.5 rounded-[10px] border border-line bg-panel p-3.5"
          >
            <span className="text-[12px] font-semibold uppercase tracking-[0.06em] text-muted">
              OAuth client · per account
            </span>
            <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <Label className="flex flex-col gap-1.5">
                <span className="text-[12px]/[16px] text-muted">Client ID</span>
                <Input
                  data-testid="account-form-oauth-client-id"
                  value={values.oauthClientId}
                  disabled={pending}
                  onChange={(e) => patch({ oauthClientId: e.target.value })}
                  className="h-[38px] font-mono text-[12px]"
                />
              </Label>
              <Label className="flex flex-col gap-1.5">
                <span className="text-[12px]/[16px] text-muted">Client secret</span>
                <Input
                  data-testid="account-form-oauth-client-secret"
                  type="password"
                  autoComplete="off"
                  placeholder={
                    editing && account?.oauth?.has_client_secret ? "•••••••• (stored)" : ""
                  }
                  value={values.oauthClientSecret}
                  disabled={pending}
                  onChange={(e) => patch({ oauthClientSecret: e.target.value })}
                  className="h-[38px] font-mono text-[12px]"
                />
              </Label>
            </div>
            {server.auth_mode === "oauth2_client_credentials" ? (
              <>
                <Label className="flex flex-col gap-1.5">
                  <span className="text-[12px]/[16px] text-muted">Token URL</span>
                  <Input
                    data-testid="account-form-oauth-token-url"
                    type="url"
                    placeholder="https://provider.example/oauth/token"
                    value={values.oauthTokenUrl}
                    disabled={pending}
                    onChange={(e) => patch({ oauthTokenUrl: e.target.value })}
                    className="h-[38px] font-mono text-[12px]"
                  />
                </Label>
                <Label className="flex flex-col gap-1.5">
                  <span className="text-[12px]/[16px] text-muted">Scopes</span>
                  <Input
                    data-testid="account-form-oauth-scopes"
                    placeholder="read write"
                    value={values.oauthScopes}
                    disabled={pending}
                    onChange={(e) => patch({ oauthScopes: e.target.value })}
                    className="h-[38px]"
                  />
                </Label>
              </>
            ) : null}
            <p className="text-[12px]/[16px] text-faint">
              Sealed with account-bound AAD; never returned by the API. Reauthorize updates
              this account in place.
            </p>
            {editing ? (
              <button
                type="button"
                data-testid="account-form-cancel-replace"
                disabled={pending}
                onClick={keepCurrentClient}
                className="self-start text-[11px]/[16px] text-muted underline underline-offset-2 hover:text-ink"
              >
                Keep current client
              </button>
            ) : null}
          </div>
        ) : null}

        {server.auth_mode === "api_key" ? (
          <div
            data-testid="account-form-api-key-section"
            className="flex flex-col gap-2.5 rounded-[10px] border border-line bg-panel p-3.5"
          >
            <span className="text-[12px] font-semibold uppercase tracking-[0.06em] text-muted">
              API key · per account
            </span>
            <Label className="flex flex-col gap-1.5">
              <span className="text-[12px]/[16px] text-muted">API key</span>
              <Input
                data-testid="account-form-api-key"
                type="password"
                autoComplete="off"
                placeholder={editing ? "Leave blank to keep the stored key" : ""}
                value={values.apiKey}
                disabled={pending}
                onChange={(e) => patch({ apiKey: e.target.value })}
              />
            </Label>
            <p className="text-[12px]/[16px] text-faint">
              Sent as {server.auth.api_key_location === "query" ? "query" : "header"}{" "}
              <span className="font-mono">
                {server.auth.api_key_header ??
                  (server.auth.api_key_location === "query" ? "key" : "Authorization")}
              </span>
              . Sealed with account-bound AAD; never returned by the API.
            </p>
          </div>
        ) : null}

        {server.transport === "stdio" ? (
          <div
            data-testid="account-form-env-section"
            className="flex flex-col gap-2.5 rounded-[10px] border border-line bg-panel p-3.5"
          >
            <span className="text-[12px] font-semibold uppercase tracking-[0.06em] text-muted">
              Environment · per account
            </span>
            <EnvEditor
              rows={values.env}
              onChange={(rows) => patch({ env: rows })}
              disabled={pending}
            />
            <p className="text-[12px]/[16px] text-faint">
              {editing
                ? "Enter variables to replace the stored environment; leave empty to keep it."
                : "Values are write-only; they are never shown back."}
            </p>
          </div>
        ) : null}

        <div className="flex items-center justify-between gap-3 rounded-[10px] border border-line bg-panel px-3.5 py-3">
          <div className="min-w-0">
            <p className="text-[13px]/[18px] font-medium text-ink">Enabled</p>
            <p className="text-[12px]/[16px] text-faint">
              {editing
                ? disableEnabled
                  ? "Primary account stays enabled while the server is enabled"
                  : "Disabling stops only this account; its data and grants stay"
                : "Start this account's supervisor immediately"}
            </p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={values.enabled}
            aria-label="Enabled"
            data-testid="account-form-enabled"
            disabled={pending || disableEnabled}
            onClick={() => patch({ enabled: !values.enabled })}
            className={cn("console-switch", (pending || disableEnabled) && "opacity-40")}
          >
            <span aria-hidden="true" />
          </button>
        </div>
      </div>

      <div className="flex shrink-0 flex-col gap-2 border-t border-white/10 px-4 py-3.5 sm:flex-row sm:items-center sm:justify-between sm:px-6">
        {editing && account !== null && !account.is_primary ? (
          <button
            type="button"
            data-testid="account-form-delete"
            disabled={pending}
            onClick={onDelete}
            className="self-start text-[12px]/[16px] text-destructive hover:underline disabled:opacity-50"
          >
            Delete account
          </button>
        ) : (
          <span />
        )}
        <div className="flex items-center justify-end gap-2.5">
          <Button
            type="button"
            variant="outline"
            data-testid="account-form-cancel"
            disabled={pending}
            onClick={onCancel}
            className="h-9 rounded-lg px-4 text-[13px]"
          >
            Cancel
          </Button>
          <Button
            type="submit"
            data-testid="account-form-submit"
            disabled={pending}
            className="h-9 rounded-lg bg-ink px-4 text-[13px] font-semibold text-black hover:bg-ink/90"
          >
            {pending ? "Saving…" : editing ? "Save changes" : "Add account →"}
          </Button>
        </div>
      </div>
    </form>
  );
}

type DialogMode =
  | { kind: "list" }
  | { kind: "create" }
  // The id, not a snapshot: the 5 s account poll re-resolves the row so an
  // open form and the authorize → "Open settings" path never edit stale
  // account data.
  | { kind: "edit"; accountId: string };

type AuthorizeState =
  | { account: AccountView; authorizeUrl: string; error?: undefined }
  | { account: AccountView; authorizeUrl?: undefined; error: string };

export function AccountsDialog({
  server,
  onClose,
}: {
  server: ServerView;
  onClose: () => void;
}) {
  const queryClient = useQueryClient();
  const me = useMe();
  const accountsQuery = useServerAccounts(server.id);
  const createAccount = useCreateAccount(server.id);
  const updateAccount = useUpdateAccount(server.id);
  const deleteAccount = useDeleteAccount(server.id);
  const authorizeAccount = useAuthorizeAccount(server.id);

  const [mode, setMode] = useState<DialogMode>({ kind: "list" });
  const [formError, setFormError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<AccountView | null>(null);
  const [authorizeState, setAuthorizeState] = useState<AuthorizeState | null>(null);

  const accounts = accountsQuery.data ?? [];
  const pending = createAccount.isPending || updateAccount.isPending || deleteAccount.isPending;

  // The edited account re-resolved from the polled list on every render;
  // `null` only once a poll confirms the row is gone.
  const editing =
    mode.kind === "edit"
      ? (accounts.find((account) => account.id === mode.accountId) ?? null)
      : null;

  // The row vanished while the form was open (deleted elsewhere): back to
  // the list instead of editing a ghost.
  useEffect(() => {
    if (mode.kind === "edit" && accountsQuery.isSuccess && editing === null) {
      setFormError(null);
      setActionError(null);
      setMode({ kind: "list" });
    }
  }, [mode, accountsQuery.isSuccess, editing]);

  function openCreate(): void {
    setFormError(null);
    setActionError(null);
    setMode({ kind: "create" });
  }

  function openEdit(account: AccountView): void {
    setFormError(null);
    setActionError(null);
    setMode({ kind: "edit", accountId: account.id });
  }

  function backToList(): void {
    setFormError(null);
    setActionError(null);
    setMode({ kind: "list" });
  }

  async function onReauthorize(account: AccountView): Promise<void> {
    setActionError(null);
    try {
      const result = await authorizeAccount.mutateAsync(account.id);
      setAuthorizeState({ account, authorizeUrl: result.authorize_url });
    } catch (err) {
      setAuthorizeState({
        account,
        error: err instanceof Error ? err.message : "Could not start authorization.",
      });
    }
  }

  async function onSubmit(values: AccountFormValues): Promise<void> {
    setFormError(null);
    setActionError(null);
    try {
      if (mode.kind === "create") {
        await createAccount.mutateAsync(
          accountFormToInput(server, values, { kind: "create" }),
        );
      } else if (mode.kind === "edit" && editing !== null) {
        await updateAccount.mutateAsync({
          accountId: mode.accountId,
          input: accountFormToInput(server, values, { kind: "edit", account: editing }),
        });
      } else {
        return;
      }
      setMode({ kind: "list" });
    } catch (err) {
      setFormError(err instanceof Error ? err.message : "Save failed.");
    }
  }

  async function onConfirmDelete(account: AccountView): Promise<void> {
    setActionError(null);
    setFormError(null);
    try {
      await deleteAccount.mutateAsync(account.id);
      setDeleteTarget(null);
      if (mode.kind === "edit" && mode.accountId === account.id) {
        setMode({ kind: "list" });
      }
    } catch (err) {
      setDeleteTarget(null);
      const message = err instanceof Error ? err.message : "Delete failed.";
      if (mode.kind === "list") setActionError(message);
      else setFormError(message);
    }
  }

  function onAuthorizeComplete(): void {
    setAuthorizeState(null);
    setMode({ kind: "list" });
    void queryClient.invalidateQueries({
      queryKey: [SERVER_ACCOUNTS_QUERY_KEY[0], server.id],
    });
    void queryClient.invalidateQueries({ queryKey: ["mcp-servers"] });
  }

  if (authorizeState !== null) {
    return (
      <AuthorizeDialog
        serverName={`${server.name} · ${authorizeState.account.name}`}
        authorizeUrl={authorizeState.authorizeUrl}
        authorizeError={authorizeState.error}
        callbackUrl={
          me.data === undefined
            ? undefined
            : `${resolveBaseUrl(me.data, window.location.origin)}/api/oauth/callback`
        }
        onClose={() => setAuthorizeState(null)}
        onComplete={onAuthorizeComplete}
        onOpenSettings={() => {
          const account = authorizeState.account;
          setAuthorizeState(null);
          openEdit(account);
        }}
      />
    );
  }

  const listing = mode.kind === "list";
  const title = listing
    ? `Accounts — ${server.name}`
    : mode.kind === "create"
      ? "Add account"
      : "Edit account";
  const subtitle = listing ? (
    <p className="-mt-0.5 text-[13px]/[18px] text-muted">
      <span className="sm:hidden">
        {server.name} · {accounts.length} {accounts.length === 1 ? "account" : "accounts"}
      </span>
      <span className="hidden sm:inline">
        Each account holds its own credential and OAuth health.
      </span>
    </p>
  ) : mode.kind === "create" ? (
    <p className="-mt-0.5 text-[13px]/[18px] text-muted">
      {server.name} · {server.auth_mode} · new credential identity
    </p>
  ) : (
    <p className="-mt-0.5 text-[13px]/[18px] text-muted">
      {server.name} · handle {editing?.handle ?? ""} · immutable
    </p>
  );

  return (
    <>
      <DialogShell
        title={title}
        subtitle={subtitle}
        testId={listing ? "accounts-dialog" : "account-form-modal"}
        onClose={onClose}
        closeFirst
        titleClassName="text-[18px]/[24px] font-semibold tracking-[-0.2px] sm:text-[20px]/[26px]"
        panelClassName={cn(
          "flex h-[100dvh] max-h-[100dvh] w-full max-w-none flex-col gap-0 overflow-hidden rounded-none border-x-0 bg-elevated p-0",
          "sm:h-auto sm:max-h-[min(760px,calc(100dvh-32px))] sm:rounded-2xl sm:border-x",
          listing ? "sm:max-w-[580px]" : "sm:max-w-[560px]",
        )}
        headerClassName="shrink-0 px-4 pt-4 pb-3 sm:px-6 sm:pt-[22px] sm:pb-3.5"
      >
        {listing ? (
          accountsQuery.isPending ? (
            <div
              data-testid="accounts-loading"
              className="px-4 py-8 text-sm text-muted sm:px-6"
            >
              Loading accounts…
            </div>
          ) : accountsQuery.isError ? (
            <div className="flex min-h-0 flex-1 flex-col gap-3 px-4 py-4 sm:px-6">
              <Alert variant="destructive" data-testid="accounts-load-error">
                Could not load accounts:{" "}
                {accountsQuery.error instanceof Error
                  ? accountsQuery.error.message
                  : "unknown error"}
              </Alert>
              <Button
                type="button"
                variant="outline"
                data-testid="accounts-close"
                onClick={onClose}
                className="self-end h-9 rounded-lg px-4 text-[13px]"
              >
                Close
              </Button>
            </div>
          ) : (
            <div className="min-h-0 flex-1 overflow-y-auto px-4 py-4 sm:px-6 sm:pb-5 sm:pt-2">
              <AccountsList
                server={server}
                accounts={accounts}
                pending={pending}
                actionError={actionError}
                onAdd={openCreate}
                onEdit={openEdit}
                onDelete={(account) => setDeleteTarget(account)}
                onReauthorize={(account) => void onReauthorize(account)}
                onClose={onClose}
              />
            </div>
          )
        ) : mode.kind === "create" ? (
          <AccountForm
            key="new"
            server={server}
            mode={{ kind: "create" }}
            pending={pending}
            error={formError ?? actionError}
            onSubmit={(values) => void onSubmit(values)}
            onCancel={backToList}
            onDelete={() => {}}
            onReauthorize={() => {}}
          />
        ) : editing !== null ? (
          <AccountForm
            key={mode.kind === "edit" ? mode.accountId : "new"}
            server={server}
            mode={{ kind: "edit", account: editing }}
            pending={pending}
            error={formError ?? actionError}
            onSubmit={(values) => void onSubmit(values)}
            onCancel={backToList}
            onDelete={() => setDeleteTarget(editing)}
            onReauthorize={() => void onReauthorize(editing)}
          />
        ) : null}
      </DialogShell>

      {deleteTarget !== null ? (
        <AlertDialog
          open
          onOpenChange={(open) => {
            if (!open) setDeleteTarget(null);
          }}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Delete {deleteTarget.name}?</AlertDialogTitle>
              <AlertDialogDescription>
                This removes the account, its stored credential, grants and virtual MCP
                rules. Sibling accounts keep running.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel data-testid="account-delete-cancel">Cancel</AlertDialogCancel>
              <AlertDialogAction
                data-testid="account-delete-confirm"
                onClick={() => void onConfirmDelete(deleteTarget)}
              >
                Delete account
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      ) : null}
    </>
  );
}
