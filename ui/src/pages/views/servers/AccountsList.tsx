import type { AccountStatus, AccountView, ServerView } from "../../../api/servers";
import { ServerIcon } from "./ServerIcon";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

/**
 * Accounts list (`docs/architecture/plan.md` → Servers / Accounts,
 * Servers / Mobile Accounts): one row/card per account with its immutable
 * handle, optional email, primary badge, live per-account status and the
 * actions the account supports. The list never writes; the dialog owns
 * mutations and confirmations.
 */

export function accountStatusLabel(status: AccountStatus): string {
  switch (status) {
    case "connected":
      return "Connected";
    case "connecting":
      return "Connecting";
    case "reconnecting":
      return "Reconnecting";
    case "needs_reauth":
      return "Needs reauth";
    case "unavailable":
      return "Unavailable";
    case "disabled":
      return "Disabled";
  }
}

export function accountStatusTone(status: AccountStatus): "ok" | "busy" | "error" | "muted" {
  switch (status) {
    case "connected":
      return "ok";
    case "connecting":
    case "reconnecting":
      return "busy";
    case "needs_reauth":
    case "unavailable":
      return "error";
    case "disabled":
      return "muted";
  }
}

/** Connected/configured accounts re-authorize in place; a fresh one authorizes. */
export function oauthActionLabel(account: Pick<AccountView, "status" | "oauth">): string {
  return account.status === "needs_reauth" || account.oauth?.configured === true
    ? "Reauthorize"
    : "Authorize";
}

/** No-auth servers keep their single primary account and cannot add another. */
export function canAddAccount(server: Pick<ServerView, "auth_mode">): boolean {
  return server.auth_mode !== "none";
}

export function AccountStatusBadge({
  testId,
  status,
}: {
  testId: string;
  status: AccountStatus;
}) {
  const tone = accountStatusTone(status);
  return (
    <span
      data-testid={testId}
      data-tone={tone}
      className={cn(
        "flex shrink-0 items-center gap-1.5 text-[12px]/[16px]",
        tone === "ok" && "text-success",
        tone === "busy" && "text-warning",
        tone === "error" && "text-destructive",
        tone === "muted" && "text-faint",
      )}
    >
      <span aria-hidden="true">●</span>
      <span>{accountStatusLabel(status)}</span>
    </span>
  );
}

export function AccountsList({
  server,
  accounts,
  pending,
  actionError,
  onAdd,
  onEdit,
  onDelete,
  onReauthorize,
  onClose,
}: {
  server: ServerView;
  accounts: AccountView[];
  pending: boolean;
  actionError: string | null;
  onAdd: () => void;
  onEdit: (account: AccountView) => void;
  onDelete: (account: AccountView) => void;
  onReauthorize: (account: AccountView) => void;
  onClose: () => void;
}) {
  return (
    <div data-testid="accounts-list" className="flex flex-col gap-4">
      <ul role="list" className="flex flex-col gap-2.5">
        {accounts.map((account) => {
          const needsReauth = account.status === "needs_reauth";
          return (
            <li
              key={account.id}
              data-testid={`account-row-${account.id}`}
              className={cn(
                "flex flex-col gap-2.5 rounded-[10px] border p-3.5 sm:flex-row sm:items-center sm:gap-3",
                needsReauth
                  ? "border-destructive/35 bg-destructive/5"
                  : "border-line bg-panel",
              )}
            >
              <div className="flex min-w-0 flex-1 items-center gap-3">
                <ServerIcon
                  name={account.name}
                  slug={server.slug}
                  iconUrl={server.icon_url}
                  size={36}
                />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      data-testid={`account-name-${account.id}`}
                      className="truncate text-[14px]/[20px] font-semibold text-ink"
                      title={account.name}
                    >
                      {account.name}
                    </span>
                    {account.is_primary ? (
                      <span
                        data-testid={`account-primary-${account.id}`}
                        className="rounded-[4px] border border-white/14 px-1.5 py-0.5 text-[10px]/[14px] font-semibold uppercase tracking-[0.06em] text-muted"
                      >
                        Primary
                      </span>
                    ) : null}
                  </div>
                  <p
                    data-testid={`account-meta-${account.id}`}
                    className="truncate text-[12px]/[16px] text-faint"
                  >
                    <span className="font-mono">handle {account.handle}</span>
                    {account.email !== null && account.email.length > 0
                      ? ` · ${account.email}`
                      : ""}
                  </p>
                </div>
                <AccountStatusBadge
                  testId={`account-status-${account.id}`}
                  status={account.status}
                />
              </div>

              <div className="flex items-center gap-2 sm:shrink-0">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid={`account-edit-${account.id}`}
                  disabled={pending}
                  onClick={() => onEdit(account)}
                  className="h-[30px] flex-1 rounded-[7px] px-2.5 text-[12px] sm:flex-none"
                >
                  Edit
                </Button>
                {!account.is_primary ? (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    data-testid={`account-delete-${account.id}`}
                    disabled={pending}
                    onClick={() => onDelete(account)}
                    className="h-[30px] flex-1 rounded-[7px] border-destructive/30 px-2.5 text-[12px] text-destructive hover:text-destructive sm:flex-none"
                  >
                    Delete
                  </Button>
                ) : null}
                {server.auth_mode === "oauth2_code" ? (
                  <Button
                    type="button"
                    variant={needsReauth ? "default" : "outline"}
                    size="sm"
                    data-testid={`account-reauthorize-${account.id}`}
                    disabled={pending}
                    onClick={() => onReauthorize(account)}
                    className={cn(
                      "h-[30px] flex-1 rounded-[7px] px-2.5 text-[12px] sm:flex-none",
                      needsReauth && "bg-ink font-semibold text-black hover:bg-ink/90",
                    )}
                  >
                    {oauthActionLabel(account)}
                  </Button>
                ) : null}
              </div>
            </li>
          );
        })}
      </ul>

      {actionError !== null ? (
        <Alert variant="destructive" data-testid="accounts-action-error">
          {actionError}
        </Alert>
      ) : null}

      <div className="flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between">
        {canAddAccount(server) ? (
          <Button
            type="button"
            variant="outline"
            data-testid="accounts-add"
            disabled={pending}
            onClick={onAdd}
            className="h-9 rounded-lg px-3.5 text-[13px]"
          >
            + Add account
          </Button>
        ) : (
          <p data-testid="accounts-no-add" className="text-[12px]/[16px] text-faint">
            No-auth servers support a single account.
          </p>
        )}
        <Button
          type="button"
          variant="outline"
          data-testid="accounts-close"
          onClick={onClose}
          className="h-9 rounded-lg px-4 text-[13px]"
        >
          Close
        </Button>
      </div>
    </div>
  );
}
