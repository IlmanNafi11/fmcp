import { useMemo, useState } from "react";
import { useSearchParams } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { Grid2x2, Plus, Search } from "lucide-react";
import {
  catalogPrefill,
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
  toServerInput,
  type CatalogEntry,
  type FormState,
  type ServerView,
  type TestResult,
} from "../api/servers";
import { ApiClientError } from "../api/client";
import { blankForm, formFromServer } from "./views/ServerForm";
import { ICON_ERROR } from "./views/servers/icon-file";
import { AuthorizeDialog } from "./views/AuthorizeDialog";
import { useMe } from "../lib/session";
import { resolveBaseUrl } from "../lib/connect";
import { CatalogDialog, ServerFormDialog } from "./views/servers/ServerFormDialog";
import {
  PanelHeader,
  ServerCard,
  ServersEmpty,
  ServersTable,
  type RowHandlers,
} from "./views/servers/ServerList";
import { Alert } from "@/components/ui/alert";
import { DialogShell } from "@/components/ui/dialog";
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

/**
 * MCP Servers page (`docs/design/specs/servers.md`): a 64px top bar (title
 * + `N of N` count, search, Catalogs, Add server), then the servers panel —
 * 52px header, a five-column table at desktop and stacked cards at 390px,
 * the spec empty state when the registry is empty. The panel body is the
 * page's own scroll area; the top bar stays put.
 *
 * All legacy `server-*` / `servers-*` test ids are preserved. Authorize
 * opens `AuthorizeDialog` (sign-in in a new tab + paste-URL fallback)
 * instead of navigating this tab away; the global callback returns to
 * `/workspace/servers?reauth=ok` (or `?reauth=saved_not_applied`) and the
 * banner is dismissed and stripped from the URL so a refresh cannot
 * re-announce it.
 */

type FormMode =
  | { kind: "closed" }
  | { kind: "create"; initial: FormState }
  | { kind: "edit"; server: ServerView };

type AuthorizeState =
  | { kind: "open"; server: ServerView; authorizeUrl: string }
  | { kind: "failed"; server: ServerView; error: string };

/** Slug conflict copy from `docs/architecture/contracts.md` §7. */
function slugConflictMessage(slug: string): string {
  return `\`${slug}\` is already used by another server.`;
}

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
  const me = useMe();

  const [formMode, setFormMode] = useState<FormMode>({ kind: "closed" });
  const [catalogOpen, setCatalogOpen] = useState(false);
  const [toolsFor, setToolsFor] = useState<ServerView | null>(null);
  const [testResults, setTestResults] = useState<Record<string, TestResult>>({});
  const [deleteTarget, setDeleteTarget] = useState<ServerView | null>(null);
  const [disconnectTarget, setDisconnectTarget] = useState<ServerView | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [slugError, setSlugError] = useState<string | null>(null);
  const [iconError, setIconError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [authorizeState, setAuthorizeState] = useState<AuthorizeState | null>(null);
  const [pasteReauthOk, setPasteReauthOk] = useState(false);

  const origin = useMemo(
    () => resolveBaseUrl(me.data ?? { public_base_url: null }, window.location.origin),
    [me.data],
  );
  const toolsQuery = useServerTools(toolsFor?.id ?? null);

  const reauthParam = searchParams.get("reauth");
  const reauthOk = reauthParam === "ok" || pasteReauthOk;
  const reauthSavedNotApplied = reauthParam === "saved_not_applied";
  const updateServer = useUpdateServer(formMode.kind === "edit" ? formMode.server.id : "");

  const shown = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const rows = servers ?? [];
    if (needle.length === 0) return rows;
    return rows.filter((server) =>
      [server.name, server.slug, server.transport, server.auth_mode].some((field) =>
        field.toLowerCase().includes(needle),
      ),
    );
  }, [servers, query]);

  const handlers: RowHandlers = {
    onEdit: (server) => {
      setFormError(null);
      setSlugError(null);
      setIconError(null);
      setFormMode({ kind: "edit", server });
    },
    onToggleEnabled: (server) => void onToggleEnabled(server),
    onTest: (server) => void onTest(server),
    onTools: (server) => setToolsFor(server),
    onAuthorize: (server) => void onAuthorize(server),
    onDisconnect: (server) => setDisconnectTarget(server),
    onDelete: (server) => setDeleteTarget(server),
  };

  function openCreate(initial: FormState = blankForm()) {
    setFormError(null);
    setSlugError(null);
    setIconError(null);
    setCatalogOpen(false);
    setFormMode({ kind: "create", initial });
  }

  function pickCatalog(entry: CatalogEntry) {
    openCreate(catalogPrefill(entry));
  }

  async function onSubmit(form: FormState) {
    setFormError(null);
    setSlugError(null);
    setIconError(null);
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
      // A taken slug belongs under the Slug field (contract §7) and an
      // icon the server refused belongs under the picker, with the spec's
      // one sentence; every other failure stays a dialog-level banner.
      if (err instanceof ApiClientError && (err.status === 409 || err.code === "conflict")) {
        setSlugError(slugConflictMessage(form.slug.trim()));
      } else if (
        err instanceof ApiClientError &&
        err.code === "validation_error" &&
        /(^|[^a-z])icon:/.test(err.message)
      ) {
        setIconError(ICON_ERROR);
      } else {
        setFormError(err instanceof Error ? err.message : "Save failed.");
      }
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
      // Actionable failure (e.g. DCR refused): keep the dialog, which
      // carries the settings escape hatch, instead of a page-level alert.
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
      void queryClient.invalidateQueries({ queryKey: ["mcp-servers"] });
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Disconnect failed.");
    }
  }

  function dismissReauth() {
    setPasteReauthOk(false);
    setSearchParams({}, { replace: true });
  }

  const total = servers?.length ?? 0;
  const pending = setServerEnabled.isPending || testServer.isPending;

  return (
    <div className="flex h-[calc(100vh-4rem)] flex-col">
      <header className="flex h-16 shrink-0 items-center justify-between gap-3 border-b border-line px-4 md:px-8">
        <div className="flex min-w-0 items-baseline gap-2.5">
          <h1 className="text-xl/[28px] font-semibold tracking-[-0.3px] text-ink">Servers</h1>
          <span className="text-[13px]/[18px] text-faint" data-testid="servers-count">
            {query.trim().length > 0 ? `${shown.length} of ${total}` : `${total} of ${total}`}
          </span>
        </div>
        <div className="flex items-center gap-2 sm:gap-3">
          <div className="relative hidden sm:block">
            <Search
              className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-faint"
              aria-hidden="true"
            />
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              data-testid="servers-search"
              aria-label="Search servers"
              placeholder="Search servers"
              className="h-9 w-[240px] rounded-lg border border-line bg-glass pl-9 pr-3 text-[13px] text-ink placeholder:text-faint focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            />
          </div>
          <button
            type="button"
            data-testid="servers-add-from-catalog"
            onClick={() => setCatalogOpen(true)}
            className="console-quiet hidden h-9 items-center gap-2 rounded-lg px-3 text-[13px] font-medium text-label transition-colors hover:text-ink sm:inline-flex"
          >
            <Grid2x2 className="size-3.5 text-muted" aria-hidden="true" />
            Catalogs
          </button>
          <button
            type="button"
            data-testid="servers-add"
            onClick={() => openCreate()}
            className="console-glass hidden h-9 items-center gap-1.5 rounded-lg px-3 text-[13px] font-medium text-ink transition-colors hover:[background-image:linear-gradient(180deg,rgb(255_255_255/0.16)_0%,rgb(255_255_255/0.07)_100%)] sm:inline-flex"
          >
            <Plus className="size-3" aria-hidden="true" />
            Add server
          </button>
          <button
            type="button"
            data-testid="servers-add-mobile"
            aria-label="Add server"
            onClick={() => openCreate()}
            className="console-glass inline-flex h-11 items-center gap-1.5 rounded-[10px] px-3 text-[13px] font-medium text-ink sm:hidden"
          >
            <Plus className="size-3" aria-hidden="true" />
            Add
          </button>
          <button
            type="button"
            data-testid="servers-catalogs-mobile"
            aria-label="Catalogs"
            onClick={() => setCatalogOpen(true)}
            className="inline-flex size-11 items-center justify-center rounded-[10px] border border-line bg-glass-strong text-ink sm:hidden"
          >
            <Grid2x2 className="size-4" aria-hidden="true" />
          </button>
        </div>
      </header>

      <div className="flex min-h-0 flex-1 flex-col gap-3 px-4 py-3.5 sm:px-8 sm:py-8">
        {reauthOk && (
          <Alert variant="success" className="flex items-center justify-between">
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
          <Alert variant="warning" className="flex items-center justify-between">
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

        {actionError !== null && (
          <Alert variant="destructive" data-testid="servers-action-error">
            {actionError}
          </Alert>
        )}

        <section
          className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-line bg-panel"
          aria-label="Servers"
          aria-busy={isPending}
        >
          <PanelHeader total={total} />
          {isPending ? (
            <div className="flex flex-1 items-center justify-center" data-testid="servers-loading">
              <p className="text-sm text-muted">Loading servers…</p>
            </div>
          ) : isError ? (
            <div className="flex flex-1 items-center justify-center px-6" data-testid="servers-load-error">
              <p className="text-sm text-destructive" role="alert">
                Could not load servers: {error instanceof Error ? error.message : "unknown error"}
              </p>
            </div>
          ) : total === 0 ? (
            <ServersEmpty onAdd={() => openCreate()} />
          ) : shown.length === 0 ? (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 text-center">
              <p className="text-sm text-ink">No servers match</p>
              <button
                type="button"
                className="text-xs text-muted underline underline-offset-4 hover:text-ink"
                onClick={() => setQuery("")}
              >
                Clear search
              </button>
            </div>
          ) : (
            <div className="min-h-0 flex-1 overflow-y-auto">
              <div className="hidden sm:block">
                <ServersTable
                  servers={shown}
                  handlers={handlers}
                  origin={origin}
                  testResults={testResults}
                  pending={pending}
                />
              </div>
              <div className="sm:hidden">
                {shown.map((server) => (
                  <ServerCard
                    key={server.id}
                    server={server}
                    handlers={handlers}
                    origin={origin}
                    testResult={testResults[server.id]}
                    pending={pending}
                  />
                ))}
              </div>
            </div>
          )}
        </section>
      </div>

      {/* Render even while `/api/me` is pending: the callback block inside
          suppresses itself until the URL is known, but the authorize action
          must never silently no-op. */}
      {authorizeState !== null && (
        <AuthorizeDialog
          serverName={authorizeState.server.name}
          authorizeUrl={authorizeState.kind === "open" ? authorizeState.authorizeUrl : undefined}
          authorizeError={authorizeState.kind === "failed" ? authorizeState.error : undefined}
          callbackUrl={
            me.data === undefined
              ? undefined
              : `${resolveBaseUrl(me.data, window.location.origin)}/api/oauth/callback`
          }
          onClose={() => setAuthorizeState(null)}
          onComplete={onAuthorizeComplete}
          onOpenSettings={onAuthorizeOpenSettings}
        />
      )}

      {formMode.kind !== "closed" && (
        <ServerFormDialog
          mode={formMode}
          pending={createServer.isPending || updateServer.isPending}
          error={formError}
          slugError={slugError}
          iconError={iconError}
          endpointBase={me.data === undefined ? null : origin}
          onSubmit={(form) => void onSubmit(form)}
          onClose={() => setFormMode({ kind: "closed" })}
        />
      )}

      {catalogOpen && (
        <CatalogDialog
          catalog={catalog ?? []}
          onPick={pickCatalog}
          onClose={() => setCatalogOpen(false)}
        />
      )}

      {toolsFor !== null && (
        <DialogShell
          title={`Tools — ${toolsFor.name}`}
          testId="server-tools-modal"
          onClose={() => setToolsFor(null)}
          panelClassName="flex h-auto max-h-[min(640px,calc(100dvh-32px))] w-full max-w-[min(920px,calc(100vw-32px))] flex-col gap-0 overflow-hidden"
          headerClassName="shrink-0"
        >
          {toolsQuery.isPending ? (
            <p className="text-sm text-muted" data-testid="server-tools-loading">
              Loading tools…
            </p>
          ) : toolsQuery.isError ? (
            <Alert variant="destructive" data-testid="server-tools-error">
              No tool snapshot yet (
              {toolsQuery.error instanceof Error ? toolsQuery.error.message : "unknown error"}
              ).
            </Alert>
          ) : (
            // `min-h-0 flex-1` is what makes the list scroll: without it the
            // body grows to its content, the panel's max-height clips it, and
            // the tools past the fold are unreachable.
            <div
              className="flex min-h-0 flex-1 flex-col"
              data-testid="server-tools-body"
            >
              <p className="mb-2 shrink-0 text-xs text-faint" data-testid="server-tools-meta">
                Fetched {toolsQuery.data.fetched_at}
                {toolsQuery.data.stale ? " · stale (served from cache)" : ""}
                {" · "}
                {toolsQuery.data.tools.length} tools
              </p>
              {/* A server can report 50+ tools: the grid spends the width
                  (1 column on phones, 2 from sm, 3 from xl) and the list
                  owns the scroll inside the capped panel. */}
              <ul
                className="grid min-h-0 flex-1 grid-cols-1 content-start gap-1.5 overflow-y-auto overscroll-contain pr-1 sm:grid-cols-2 xl:grid-cols-3"
                data-testid="server-tools-list"
              >
                {toolsQuery.data.tools.map((tool) => (
                  <li
                    key={tool.name}
                    className="rounded-md border border-line bg-glass px-2 py-1 text-xs"
                  >
                    <p className="font-mono text-ink">{tool.name}</p>
                    {tool.description ? (
                      <p className="mt-0.5 line-clamp-2 font-sans text-[11px]/[15px] text-faint">
                        {tool.description}
                      </p>
                    ) : null}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </DialogShell>
      )}

      {deleteTarget !== null && (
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
                This removes the server and its stored credentials. Virtual keys that reference it
                lose access immediately.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel data-testid="server-delete-cancel">Cancel</AlertDialogCancel>
              <AlertDialogAction
                data-testid="server-delete-confirm"
                onClick={() => void onDelete(deleteTarget)}
              >
                Delete server
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}

      {disconnectTarget !== null && (
        <AlertDialog
          open
          onOpenChange={(open) => {
            if (!open) setDisconnectTarget(null);
          }}
        >
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>Disconnect {disconnectTarget.name}?</AlertDialogTitle>
              <AlertDialogDescription>
                The stored credential is removed locally; you are not signed out at the provider.
              </AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel data-testid="server-disconnect-cancel">Cancel</AlertDialogCancel>
              <AlertDialogAction
                data-testid="server-disconnect-confirm"
                onClick={() => void onDisconnect(disconnectTarget)}
              >
                Disconnect account
              </AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      )}
    </div>
  );
}
