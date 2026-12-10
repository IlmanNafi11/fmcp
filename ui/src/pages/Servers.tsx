import { useState } from "react";
import { useSearchParams } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import {
  catalogPrefill,
  toServerInput,
  useAuthorizeServer,
  useCatalog,
  useCreateServer,
  useDeleteServer,
  useServers,
  useServerTools,
  useTestServer,
  useUpdateServer,
  type CatalogEntry,
  type FormState,
  type ServerView,
  type TestResult,
} from "../api/servers";
import { blankForm, formFromServer, ServerForm } from "./views/ServerForm";
import { ServerStatusBadge } from "./views/ServerStatusBadge";

/**
 * MCP Servers page (plan 04 Task 2): registry table with live supervisor
 * status (polled every 5 s by `useServers`), create/edit modal form,
 * add-from-catalog modal, per-row test/tools/delete actions, and the
 * OAuth re-auth loop for `needs_reauth` servers.
 *
 * The OAuth callback redirects back to `/workspace/servers?reauth=ok`
 * (see `handlers/mcp_servers.rs`); that param shows a confirmation and
 * is stripped from the URL so a refresh doesn't re-announce it.
 */

/** Modal shell: fixed overlay + centred panel; close on backdrop click. */
function Modal({
  title,
  testId,
  onClose,
  children,
}: {
  title: string;
  testId: string;
  onClose: () => void;
  children: React.ReactNode;
}) {
  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-black/40 p-4"
      data-testid={testId}
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-label={title}
        className="w-full max-w-2xl rounded-lg bg-white p-6 shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="mb-4 flex items-center justify-between">
          <h2 className="text-lg font-semibold">{title}</h2>
          <button
            type="button"
            data-testid={`${testId}-close`}
            className="rounded-md border border-line px-2 py-1 text-sm hover:bg-black/5"
            onClick={onClose}
          >
            Close
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}

type FormMode =
  | { kind: "closed" }
  | { kind: "create"; initial: FormState }
  | { kind: "edit"; server: ServerView };

export function Servers() {
  const queryClient = useQueryClient();
  const [searchParams, setSearchParams] = useSearchParams();
  const { data: servers, isPending, isError, error } = useServers();
  const { data: catalog } = useCatalog();
  const createServer = useCreateServer();
  const deleteServer = useDeleteServer();
  const testServer = useTestServer();
  const authorizeServer = useAuthorizeServer();

  const [formMode, setFormMode] = useState<FormMode>({ kind: "closed" });
  const [catalogOpen, setCatalogOpen] = useState(false);
  const [toolsFor, setToolsFor] = useState<ServerView | null>(null);
  const [testResults, setTestResults] = useState<Record<string, TestResult>>({});
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const reauthOk = searchParams.get("reauth") === "ok";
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
      window.location.href = authorize_url;
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Could not start authorization.");
    }
  }

  async function onDelete(server: ServerView) {
    setActionError(null);
    try {
      await deleteServer.mutateAsync(server.id);
      setConfirmDeleteId(null);
      setTestResults((prev) => {
        const next = { ...prev };
        delete next[server.id];
        return next;
      });
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Delete failed.");
    }
  }

  function dismissReauth() {
    const next = new URLSearchParams(searchParams);
    next.delete("reauth");
    setSearchParams(next, { replace: true });
  }

  return (
    <section>
      <div className="flex items-center justify-between">
        <h1 className="text-2xl font-semibold">Servers</h1>
        <div className="flex gap-2">
          <button
            type="button"
            data-testid="servers-add-from-catalog"
            className="rounded-md border border-line px-3 py-1.5 text-sm hover:bg-black/5"
            onClick={() => setCatalogOpen(true)}
          >
            Add from catalog
          </button>
          <button
            type="button"
            data-testid="servers-add"
            className="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white"
            onClick={() => openCreate()}
          >
            Add server
          </button>
        </div>
      </div>

      {reauthOk && (
        <p
          data-testid="servers-reauth-ok"
          className="mt-3 flex items-center justify-between rounded-md bg-emerald-50 px-3 py-2 text-sm text-emerald-800"
        >
          Authorization complete. The server should reconnect shortly.
          <button
            type="button"
            data-testid="servers-reauth-dismiss"
            className="ml-2 underline"
            onClick={dismissReauth}
          >
            Dismiss
          </button>
        </p>
      )}

      {actionError && (
        <p data-testid="servers-action-error" role="alert" className="mt-3 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700">
          {actionError}
        </p>
      )}

      {isPending ? (
        <p className="mt-4 text-sm text-muted" data-testid="servers-loading">
          Loading servers…
        </p>
      ) : isError ? (
        <p data-testid="servers-load-error" role="alert" className="mt-4 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700">
          Could not load servers: {error instanceof Error ? error.message : "unknown error"}
        </p>
      ) : servers && servers.length === 0 ? (
        <p className="mt-4 text-sm text-muted" data-testid="servers-empty">
          No servers yet. Add one manually or from the catalog.
        </p>
      ) : (
        <div className="mt-4 overflow-x-auto">
          <table className="w-full text-left text-sm" data-testid="servers-table">
            <thead>
              <tr className="border-b border-line text-muted">
                <th className="py-2 pr-4 font-medium">Name</th>
                <th className="py-2 pr-4 font-medium">Slug</th>
                <th className="py-2 pr-4 font-medium">Transport</th>
                <th className="py-2 pr-4 font-medium">Status</th>
                <th className="py-2 font-medium">Actions</th>
              </tr>
            </thead>
            <tbody>
              {(servers ?? []).map((server) => {
                const test = testResults[server.id];
                return (
                  <tr key={server.id} className="border-b border-line align-top">
                    <td className="py-2 pr-4 font-medium" data-testid="server-row-name">
                      {server.name}
                    </td>
                    <td className="py-2 pr-4 text-muted">{server.slug}</td>
                    <td className="py-2 pr-4">{server.transport}</td>
                    <td className="py-2 pr-4">
                      <ServerStatusBadge status={server.status} />
                      {test && (
                        <p className="mt-1 text-xs text-muted" data-testid="server-test-result">
                          Test: {test.status.status} · {test.tools} tools
                        </p>
                      )}
                    </td>
                    <td className="py-2">
                      <div className="flex flex-wrap gap-1">
                        <button
                          type="button"
                          data-testid="server-edit"
                          className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                          onClick={() => {
                            setFormError(null);
                            setFormMode({ kind: "edit", server });
                          }}
                        >
                          Edit
                        </button>
                        <button
                          type="button"
                          data-testid="server-test"
                          className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                          disabled={testServer.isPending}
                          onClick={() => void onTest(server)}
                        >
                          Test connection
                        </button>
                        <button
                          type="button"
                          data-testid="server-tools"
                          className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                          onClick={() => setToolsFor(server)}
                        >
                          Tools
                        </button>
                        {server.status.status === "needs_reauth" && (
                          <button
                            type="button"
                            data-testid="server-authorize"
                            className="rounded-md bg-red-600 px-2 py-1 font-medium text-white hover:bg-red-700"
                            onClick={() => void onAuthorize(server)}
                          >
                            Authorize
                          </button>
                        )}
                        {confirmDeleteId === server.id ? (
                          <>
                            <button
                              type="button"
                              data-testid="server-delete-confirm"
                              className="rounded-md bg-red-600 px-2 py-1 font-medium text-white hover:bg-red-700"
                              disabled={deleteServer.isPending}
                              onClick={() => void onDelete(server)}
                            >
                              Confirm delete
                            </button>
                            <button
                              type="button"
                              data-testid="server-delete-cancel"
                              className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                              onClick={() => setConfirmDeleteId(null)}
                            >
                              Cancel
                            </button>
                          </>
                        ) : (
                          <button
                            type="button"
                            data-testid="server-delete"
                            className="rounded-md border border-line px-2 py-1 text-red-700 hover:bg-red-50"
                            onClick={() => setConfirmDeleteId(server.id)}
                          >
                            Delete
                          </button>
                        )}
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {formMode.kind !== "closed" && (
        <Modal
          title={formMode.kind === "create" ? "Add server" : `Edit ${formMode.server.name}`}
          testId="server-form-modal"
          onClose={() => setFormMode({ kind: "closed" })}
        >
          {formError && (
            <p data-testid="server-form-error" role="alert" className="mb-3 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700">
              {formError}
            </p>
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
        </Modal>
      )}

      {catalogOpen && (
        <Modal title="Add from catalog" testId="catalog-modal" onClose={() => setCatalogOpen(false)}>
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
                      Verified {entry.verified_at}
                      {entry.configured ? " · already configured" : ""}
                    </p>
                  </div>
                  <button
                    type="button"
                    data-testid="catalog-pick"
                    className="shrink-0 rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white"
                    onClick={() => pickCatalog(entry)}
                  >
                    {entry.configured ? "Configure" : "Add"}
                  </button>
                </li>
              ))}
            </ul>
          )}
        </Modal>
      )}

      {toolsFor && (
        <Modal title={`Tools — ${toolsFor.name}`} testId="server-tools-modal" onClose={() => setToolsFor(null)}>
          {toolsQuery.isPending ? (
            <p className="text-sm text-muted" data-testid="server-tools-loading">
              Loading tools…
            </p>
          ) : toolsQuery.isError ? (
            <p data-testid="server-tools-error" role="alert" className="rounded-md bg-red-50 px-3 py-2 text-sm text-red-700">
              No tool snapshot yet ({toolsQuery.error instanceof Error ? toolsQuery.error.message : "unknown error"}).
            </p>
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
        </Modal>
      )}
    </section>
  );
}
