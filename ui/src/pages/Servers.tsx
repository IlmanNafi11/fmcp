import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { MoreHorizontal } from "lucide-react";
import {
  catalogPrefill,
  failedReason,
  oauthCallbackUrl,
  toServerInput,
  useAuthorizeServer,
  useCatalog,
  useCreateServer,
  useDeleteServer,
  useDisconnectServer,
  useServers,
  useServerTools,
  useSetServerEnabled,
  useTestServer,
  useUpdateServer,
  type CatalogEntry,
  type FormState,
  type ServerView,
  type TestResult,
} from "../api/servers";
import { blankForm, formFromServer, ServerForm } from "./views/ServerForm";
import { AuthorizeDialog } from "./views/AuthorizeDialog";
import { useMe } from "../lib/session";
import { resolveBaseUrl } from "../lib/connect";
import { ServerStatusBadge } from "./views/ServerStatusBadge";
import { EmptyState } from "@/components/EmptyState";
import { LoadingState } from "@/components/LoadingState";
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
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";

/**
 * MCP Servers page (plan 04 Task 2): registry table with live supervisor
 * status (polled every 5 s by `useServers`), create/edit dialog form,
 * add-from-catalog dialog, per-row dropdown actions (edit / test /
 * tools / authorize / enable-toggle / delete-confirm), and the OAuth
 * re-auth loop for `needs_reauth` servers.
 *
 * All legacy `server-*` / `servers-*` testids are preserved; only the
 * presentation changed (shared Table/DropdownMenu/Dialog primitives).
 *
 * Authorize opens `AuthorizeDialog` (sign-in in a new tab + paste-URL
 * fallback) instead of navigating this tab away. The global callback
 * redirects back to `/workspace/servers?reauth=ok`; that param shows
 * a confirmation and is stripped from the URL so a refresh doesn't
 * re-announce it. A successful paste shows the same confirmation
 * locally (no navigation involved). When the token saved but the live
 * reconnect failed, the callback redirects with `?reauth=saved_not_applied`
 * and the page shows a warning telling the admin to retry/restart.
 */

type FormMode =
  | { kind: "closed" }
  | { kind: "create"; initial: FormState }
  | { kind: "edit"; server: ServerView };

type AuthorizeState =
  | { kind: "open"; server: ServerView; authorizeUrl: string }
  | { kind: "failed"; server: ServerView; error: string };

export function Servers() {
  const queryClient = useQueryClient();
  const [searchParams, setSearchParams] = useSearchParams();
  const { data: servers, isPending, isError, error } = useServers();
  const { data: catalog } = useCatalog();
  const createServer = useCreateServer();
  const deleteServer = useDeleteServer();
  const disconnectServer = useDisconnectServer();
  const testServer = useTestServer();
  const authorizeServer = useAuthorizeServer();
  const setServerEnabled = useSetServerEnabled();

  const [formMode, setFormMode] = useState<FormMode>({ kind: "closed" });
  const [catalogOpen, setCatalogOpen] = useState(false);
  const [toolsFor, setToolsFor] = useState<ServerView | null>(null);
  const [testResults, setTestResults] = useState<Record<string, TestResult>>({});
  const [deleteTarget, setDeleteTarget] = useState<ServerView | null>(null);
  const [disconnectTarget, setDisconnectTarget] = useState<ServerView | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [authorizeState, setAuthorizeState] = useState<AuthorizeState | null>(null);
  const [pasteReauthOk, setPasteReauthOk] = useState(false);
  const me = useMe();

  const callbackUrl = useMemo(() => {
    if (!me.data) return null;
    return oauthCallbackUrl(resolveBaseUrl(me.data, "", window.location.origin));
  }, [me.data]);

  const reauthParam = searchParams.get("reauth");
  const reauthOk = reauthParam === "ok" || pasteReauthOk;
  const reauthSavedNotApplied = reauthParam === "saved_not_applied";
  const updateServer = useUpdateServer(formMode.kind === "edit" ? formMode.server.id : "");

  const toolsQuery = useServerTools(toolsFor?.id ?? null);

  function openCreate(initial: FormState = blankForm()) {
    setFormError(null);
    setCatalogOpen(false);
    setFormMode({ kind: "create", initial });
  }

  function pickCatalog(entry: CatalogEntry) {
    openCreate(catalogPrefill(entry));
  }

  async function onSubmit(form: FormState) {
    setFormError(null);
    try {
      if (formMode.kind === "create") {
        await createServer.mutateAsync(toServerInput(form, { mode: "create" }));
      } else if (formMode.kind === "edit") {
        const { existing } = formFromServer(formMode.server);
        await updateServer.mutateAsync(toServerInput(form, { mode: "edit", existing }));
      }
      setFormMode({ kind: "closed" });
      void queryClient.invalidateQueries({ queryKey: ["mcp-servers"] });
    } catch (err) {
      setFormError(err instanceof Error ? err.message : "Save failed.");
    }
  }

  async function onTest(server: ServerView) {
    setActionError(null);
    try {
      const result = await testServer.mutateAsync(server.id);
      setTestResults((prev) => ({ ...prev, [server.id]: result }));
      void queryClient.invalidateQueries({ queryKey: ["mcp-servers"] });
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Test connection failed.");
    }
  }

  async function onAuthorize(server: ServerView) {
    setActionError(null);
    try {
      const { authorize_url } = await authorizeServer.mutateAsync(server.id);
      setAuthorizeState({ kind: "open", server, authorizeUrl: authorize_url });
    } catch (err) {
      // Actionable failure (e.g. DCR refused): keep the dialog as the
      // surface with the settings escape hatch, not a page-level alert.
      setAuthorizeState({
        kind: "failed",
        server,
        error: err instanceof Error ? err.message : "Could not start authorization.",
      });
    }
  }

  function onAuthorizeComplete() {
    setAuthorizeState(null);
    setPasteReauthOk(true);
    void queryClient.invalidateQueries({ queryKey: ["mcp-servers"] });
  }

  function onAuthorizeOpenSettings() {
    if (authorizeState === null) return;
    const server = authorizeState.server;
    setAuthorizeState(null);
    setFormError(null);
    setFormMode({ kind: "edit", server });
  }

  async function onToggleEnabled(server: ServerView) {
    setActionError(null);
    try {
      await setServerEnabled.mutateAsync({ id: server.id, enabled: !server.enabled });
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Could not update server.");
    }
  }

  async function onDelete(server: ServerView) {
    setActionError(null);
    try {
      await deleteServer.mutateAsync(server.id);
      setDeleteTarget(null);
      setTestResults((prev) => {
        const next = { ...prev };
        delete next[server.id];
        return next;
      });
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Delete failed.");
    }
  }

  async function onDisconnect(server: ServerView) {
    setActionError(null);
    try {
      await disconnectServer.mutateAsync(server.id);
      setDisconnectTarget(null);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Disconnect failed.");
    }
  }

  function dismissReauth() {
    setPasteReauthOk(false);
    const next = new URLSearchParams(searchParams);
    next.delete("reauth");
    setSearchParams(next, { replace: true });
  }

  return (
    <section>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold">Servers</h1>
        <div className="flex gap-2">
          <Button
            type="button"
            variant="outline"
            data-testid="servers-add-from-catalog"
            onClick={() => setCatalogOpen(true)}
          >
            Add from catalog
          </Button>
          <Button type="button" data-testid="servers-add" onClick={() => openCreate()}>
            Add server
          </Button>
        </div>
      </div>

      {reauthOk && (
        <Alert variant="success" className="mt-3 flex items-center justify-between">
          <span data-testid="servers-reauth-ok">
            Authorization complete. The server should reconnect shortly.
          </span>
          <button
            type="button"
            data-testid="servers-reauth-dismiss"
            className="ml-2 underline"
            onClick={dismissReauth}
          >
            Dismiss
          </button>
        </Alert>
      )}

      {reauthSavedNotApplied && (
        <Alert variant="warning" className="mt-3 flex items-center justify-between">
          <span data-testid="servers-reauth-saved-not-applied">
            Authorization saved, but the server did not reconnect. Retry or restart the server.
          </span>
          <button
            type="button"
            data-testid="servers-reauth-saved-not-applied-dismiss"
            className="ml-2 underline"
            onClick={dismissReauth}
          >
            Dismiss
          </button>
        </Alert>
      )}

      {actionError && (
        <Alert variant="destructive" role="alert" data-testid="servers-action-error" className="mt-3">
          {actionError}
        </Alert>
      )}

      {isPending ? (
        <LoadingState variant="table" rows={3} data-testid="servers-loading" className="mt-6" />
      ) : isError ? (
        <Alert variant="destructive" role="alert" data-testid="servers-load-error" className="mt-6">
          Could not load servers: {error instanceof Error ? error.message : "unknown error"}
        </Alert>
      ) : servers && servers.length === 0 ? (
        <EmptyState
          data-testid="servers-empty"
          className="mt-6"
          title="No servers yet"
          description="Add one manually or from the catalog."
        />
      ) : (
        <div className="mt-6">
          <Table data-testid="servers-table">
            <TableHeader>
              <TableRow>
                <TableHead>Name</TableHead>
                <TableHead>Slug</TableHead>
                <TableHead>Transport</TableHead>
                <TableHead>Status</TableHead>
                <TableHead>Actions</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(servers ?? []).map((server) => {
                const test = testResults[server.id];
                const reason = failedReason(server);
                return (
                  <TableRow key={server.id}>
                    <TableCell className="font-medium" data-testid="server-row-name">
                      {server.name}
                    </TableCell>
                    <TableCell className="text-muted">{server.slug}</TableCell>
                    <TableCell>{server.transport}</TableCell>
                    <TableCell>
                      <ServerStatusBadge status={server.status} />
                      {reason && (
                        <p className="mt-1 text-xs text-destructive" data-testid="server-row-status-detail">
                          {reason}
                        </p>
                      )}
                      {test && (
                        <p className="mt-1 text-xs text-muted" data-testid="server-test-result">
                          Test: {test.status.status} · {test.tools} tools
                        </p>
                      )}
                    </TableCell>
                    <TableCell>
                      <DropdownMenu>
                        <DropdownMenuTrigger asChild>
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            data-testid={`server-actions-${server.id}`}
                            aria-label={`Actions for ${server.name}`}
                          >
                            <MoreHorizontal className="h-4 w-4" />
                          </Button>
                        </DropdownMenuTrigger>
                        <DropdownMenuContent align="end">
                          <DropdownMenuItem
                            data-testid="server-edit"
                            onSelect={() => {
                              setFormError(null);
                              setFormMode({ kind: "edit", server });
                            }}
                          >
                            Edit
                          </DropdownMenuItem>
                          <DropdownMenuItem
                            data-testid="server-toggle-enabled"
                            disabled={setServerEnabled.isPending}
                            onSelect={() => void onToggleEnabled(server)}
                          >
                            {server.enabled ? "Disable server" : "Enable server"}
                          </DropdownMenuItem>
                          <DropdownMenuItem
                            data-testid="server-test"
                            disabled={testServer.isPending}
                            onSelect={() => void onTest(server)}
                          >
                            Test connection
                          </DropdownMenuItem>
                          <DropdownMenuItem
                            data-testid="server-tools"
                            onSelect={() => setToolsFor(server)}
                          >
                            Tools
                          </DropdownMenuItem>
                          {server.auth_mode === "oauth2_code" && (
                            <DropdownMenuItem
                              data-testid="server-authorize"
                              onSelect={() => void onAuthorize(server)}
                            >
                              Authorize
                            </DropdownMenuItem>
                          )}
                          {server.auth_mode !== "none" && (
                            <DropdownMenuItem
                              data-testid="server-disconnect"
                              className="text-red-700 focus:bg-red-50 focus:text-red-800"
                              onSelect={() => setDisconnectTarget(server)}
                            >
                              Disconnect account
                            </DropdownMenuItem>
                          )}
                          <DropdownMenuSeparator />
                          <DropdownMenuItem
                            data-testid="server-delete"
                            className="text-red-700 focus:bg-red-50 focus:text-red-800"
                            onSelect={() => setDeleteTarget(server)}
                          >
                            Delete
                          </DropdownMenuItem>
                        </DropdownMenuContent>
                      </DropdownMenu>
                    </TableCell>
                  </TableRow>
                );
              })}
            </TableBody>
          </Table>
        </div>
      )}

      {/* Render even while `/api/me` is pending: the callback block
          inside suppresses itself until the URL is known, but the
          authorize action must never silently no-op. */}
      {authorizeState !== null && (
        <AuthorizeDialog
          serverName={authorizeState.server.name}
          authorizeUrl={authorizeState.kind === "open" ? authorizeState.authorizeUrl : undefined}
          authorizeError={authorizeState.kind === "failed" ? authorizeState.error : undefined}
          callbackUrl={callbackUrl ?? undefined}
          onClose={() => setAuthorizeState(null)}
          onComplete={onAuthorizeComplete}
          onOpenSettings={onAuthorizeOpenSettings}
        />
      )}

      {formMode.kind !== "closed" && (
        <DialogShell
          title={formMode.kind === "create" ? "Add server" : `Edit ${formMode.server.name}`}
          testId="server-form-modal"
          onClose={() => setFormMode({ kind: "closed" })}
        >
          {formError && (
            <Alert variant="destructive" role="alert" data-testid="server-form-error" className="mb-3">
              {formError}
            </Alert>
          )}
          {formMode.kind === "create" ? (
            <ServerForm
              initial={formMode.initial}
              submitLabel="Create server"
              pending={createServer.isPending}
              onSubmit={(form) => void onSubmit(form)}
            />
          ) : (
            <ServerForm
              key={formMode.server.id}
              initial={formFromServer(formMode.server).form}
              existing={formFromServer(formMode.server).existing}
              submitLabel="Save changes"
              pending={updateServer.isPending}
              onSubmit={(form) => void onSubmit(form)}
            />
          )}
        </DialogShell>
      )}

      {catalogOpen && (
        <DialogShell title="Add from catalog" testId="catalog-modal" onClose={() => setCatalogOpen(false)}>
          {!catalog ? (
            <p className="text-sm text-muted" data-testid="catalog-loading">
              Loading catalog…
            </p>
          ) : (
            <ul className="space-y-3" data-testid="catalog-list">
              {catalog.map((entry) => (
                <li key={entry.slug} className="flex items-start justify-between gap-4 rounded-md border border-line p-3">
                  <div>
                    <p className="font-medium">
                      {entry.name}{" "}
                      <span className="text-xs text-muted">
                        ({entry.slug} · {entry.transport} · {entry.auth_mode})
                      </span>
                    </p>
                    <p className="mt-1 text-sm text-muted">{entry.description}</p>
                    <p className="mt-1 text-xs text-muted">
                      {entry.verified_at ? `Verified ${entry.verified_at}` : "Not yet verified"}
                      {entry.configured ? " · already configured" : ""}
                    </p>
                  </div>
                  <Button
                    type="button"
                    data-testid="catalog-pick"
                    className="shrink-0"
                    onClick={() => pickCatalog(entry)}
                  >
                    {entry.configured ? "Configure" : "Add"}
                  </Button>
                </li>
              ))}
            </ul>
          )}
        </DialogShell>
      )}

      {toolsFor && (
        <DialogShell title={`Tools — ${toolsFor.name}`} testId="server-tools-modal" onClose={() => setToolsFor(null)}>
          {toolsQuery.isPending ? (
            <p className="text-sm text-muted" data-testid="server-tools-loading">
              Loading tools…
            </p>
          ) : toolsQuery.isError ? (
            <Alert variant="destructive" role="alert" data-testid="server-tools-error">
              No tool snapshot yet ({toolsQuery.error instanceof Error ? toolsQuery.error.message : "unknown error"}).
            </Alert>
          ) : (
            <div>
              <p className="mb-2 text-xs text-muted" data-testid="server-tools-meta">
                Fetched {toolsQuery.data.fetched_at}
                {toolsQuery.data.stale ? " · stale (served from cache)" : ""}
              </p>
              <ul className="space-y-1 text-sm" data-testid="server-tools-list">
                {toolsQuery.data.tools.map((tool) => (
                  <li key={tool.name} className="rounded-md bg-black/5 px-2 py-1 font-mono text-xs">
                    {tool.name}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </DialogShell>
      )}

      <AlertDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open) setDeleteTarget(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Delete server?</AlertDialogTitle>
            <AlertDialogDescription>
              {deleteTarget
                ? `“${deleteTarget.name}” and its stored credentials will be permanently removed. Virtual MCP rules referencing it will lose its tools.`
                : ""}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="server-delete-cancel">Cancel</AlertDialogCancel>
            <AlertDialogAction
              data-testid="server-delete-confirm"
              disabled={deleteServer.isPending}
              onClick={() => {
                if (deleteTarget) void onDelete(deleteTarget);
              }}
            >
              Confirm delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog
        open={disconnectTarget !== null}
        onOpenChange={(open) => {
          if (!open) setDisconnectTarget(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Disconnect account?</AlertDialogTitle>
            <AlertDialogDescription>
              {disconnectTarget
                ? `The stored credential for “${disconnectTarget.name}” is removed locally and the server is reconnected without it. You are not signed out at the provider; authorize again to pick an account.`
                : ""}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="server-disconnect-cancel">Cancel</AlertDialogCancel>
            <AlertDialogAction
              data-testid="server-disconnect-confirm"
              disabled={disconnectServer.isPending}
              onClick={() => {
                if (disconnectTarget) void onDisconnect(disconnectTarget);
              }}
            >
              Disconnect
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
