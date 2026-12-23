import { useMemo, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Plus, Search } from "lucide-react";
import {
  useCreateVmcp,
  useDeleteVmcp,
  useToggleVmcp,
  useUpdateVmcp,
  useVmcpPreview,
  useVmcps,
  type VmcpView,
} from "../api/virtual";
import { useServers } from "../api/servers";
import { ApiClientError } from "../api/client";
import {
  blankVmcpDialog,
  dialogFromVmcp,
  dialogToVmcpPayload,
  VirtualMcpFormDialog,
  type VmcpFormValues,
} from "./views/virtual-mcp/VirtualMcpFormDialog";
import {
  PanelHeader,
  VmcpCard,
  VmcpTable,
  VirtualMcpEmpty,
  vmcpEndpoint,
  type ServerMark,
  type VmcpRowHandlers,
} from "./views/virtual-mcp/VirtualMcpList";
import { useMe } from "../lib/session";
import { resolveBaseUrl } from "../lib/connect";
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
import { DialogShell } from "@/components/ui/dialog";

/**
 * Virtual MCP page (`docs/design/specs/virtual-mcp.md`): a 64px/54px top
 * bar (title + `N of N` count, 240×36 search, New virtual MCP), then the
 * panel — 52px header, five-column table at desktop and stacked 390px
 * cards. The row menu offers Update, View, Disable/Enable (a partial
 * `PUT {"enabled": b}` that patches the cached row, never a refetch), and
 * Delete behind a confirmation naming the endpoint.
 *
 * The endpoint cell/row always prints the gateway path `<base>/mcp/<slug>`
 * (`base_url` when the deployment sets `public_base_url`, else the page
 * origin) — never `/virtual/<slug>` (recorded override, building-blocks).
 */

type FormMode =
  | { kind: "closed" }
  | { kind: "create" }
  | { kind: "edit"; vmcp: VmcpView };

export function VirtualMcp() {
  const queryClient = useQueryClient();
  const { data: vmcps, isPending, isError, error } = useVmcps({ refetchInterval: 5_000 });
  const { data: servers } = useServers();
  const me = useMe();
  const createVmcp = useCreateVmcp();
  const deleteVmcp = useDeleteVmcp();
  const updateVmcp = useUpdateVmcp();
  const toggleVmcp = useToggleVmcp();

  const [formMode, setFormMode] = useState<FormMode>({ kind: "closed" });
  const [previewFor, setPreviewFor] = useState<VmcpView | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<VmcpView | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [slugError, setSlugError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const [query, setQuery] = useState("");

  const previewQuery = useVmcpPreview(previewFor?.id ?? null);

  const origin = useMemo(
    () => resolveBaseUrl(me.data ?? { public_base_url: null }, "", window.location.origin),
    [me.data],
  );

  const marks = useMemo<Record<string, ServerMark>>(() => {
    const map: Record<string, ServerMark> = {};
    for (const server of servers ?? []) {
      map[server.id] = { slug: server.slug, name: server.name, iconUrl: server.icon_url };
    }
    return map;
  }, [servers]);

  const serverOptions = (servers ?? []).map((server) => ({
    id: server.id,
    slug: server.slug,
    name: server.name,
  }));

  const shown = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const rows = vmcps ?? [];
    if (needle.length === 0) return rows;
    return rows.filter((vmcp) =>
      [vmcp.name, vmcp.slug, vmcp.description ?? ""].some((field) =>
        field.toLowerCase().includes(needle),
      ),
    );
  }, [vmcps, query]);

  async function onSubmit(values: VmcpFormValues, knownTools: Record<string, string[]>) {
    setFormError(null);
    setSlugError(null);
    const payload = dialogToVmcpPayload(values, knownTools);
    try {
      if (formMode.kind === "create") {
        await createVmcp.mutateAsync(payload);
      } else if (formMode.kind === "edit") {
        await updateVmcp.mutateAsync({ id: formMode.vmcp.id, input: payload });
      } else {
        return;
      }
      setFormMode({ kind: "closed" });
      void queryClient.invalidateQueries({ queryKey: ["virtual-mcp"] });
    } catch (err) {
      if (
        err instanceof ApiClientError &&
        (err.code === "slug_taken" || err.status === 409 || err.code === "conflict")
      ) {
        setSlugError(`\`${values.slug.trim()}\` is already used by another server.`);
      } else {
        setFormError(err instanceof Error ? err.message : "Save failed.");
      }
    }
  }

  async function onToggleEnabled(vmcp: VmcpView) {
    setActionError(null);
    try {
      const updated = await toggleVmcp.mutateAsync({ id: vmcp.id, enabled: !vmcp.enabled });
      setAnnouncement(`${vmcp.name} ${updated.enabled ? "enabled" : "disabled"}`);
    } catch (err) {
      setActionError(
        `Could not ${vmcp.enabled ? "disable" : "enable"} ${vmcp.name}: ${
          err instanceof Error ? err.message : "request failed"
        }`,
      );
    }
  }

  async function onDelete(vmcp: VmcpView) {
    setActionError(null);
    try {
      await deleteVmcp.mutateAsync(vmcp.id);
      setDeleteTarget(null);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Delete failed.");
    }
  }

  const handlers: VmcpRowHandlers = {
    onUpdate: (vmcp) => {
      setFormError(null);
      setSlugError(null);
      setFormMode({ kind: "edit", vmcp });
    },
    onView: (vmcp) => setPreviewFor(vmcp),
    onToggleEnabled: (vmcp) => void onToggleEnabled(vmcp),
    onDelete: (vmcp) => setDeleteTarget(vmcp),
  };

  const total = vmcps?.length ?? 0;
  const pending = toggleVmcp.isPending || deleteVmcp.isPending;

  return (
    <div className="flex h-[calc(100vh-4rem)] flex-col">
      <header className="flex h-[54px] shrink-0 items-center justify-between gap-3 border-b border-line px-4 sm:h-16 md:px-8">
        <div className="flex min-w-0 items-baseline gap-2.5">
          <h1 className="text-lg/[24px] font-semibold tracking-[-0.2px] text-ink sm:text-xl/[28px] sm:tracking-[-0.3px]">
            Virtual MCP
          </h1>
          <span className="text-[13px]/[18px] text-faint" data-testid="vmcps-count">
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
              data-testid="vmcps-search"
              aria-label="Search virtual MCPs"
              placeholder="Search virtual MCPs"
              className="h-9 w-[240px] rounded-lg border border-line bg-glass pl-9 pr-3 text-[13px] text-ink placeholder:text-faint focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            />
          </div>
          <button
            type="button"
            data-testid="vmcps-add"
            onClick={() => {
              setFormError(null);
              setSlugError(null);
              setFormMode({ kind: "create" });
            }}
            className="console-glass inline-flex h-11 items-center gap-1.5 rounded-[10px] px-3 text-[13px] font-medium text-ink transition-colors hover:[background-image:linear-gradient(180deg,rgb(255_255_255/0.16)_0%,rgb(255_255_255/0.07)_100%)] sm:h-9 sm:rounded-lg"
          >
            <Plus className="size-3" aria-hidden="true" />
            <span className="sm:hidden">New</span>
            <span className="hidden sm:inline">New virtual MCP</span>
          </button>
        </div>
      </header>

      <div className="flex min-h-0 flex-1 flex-col gap-3 px-4 py-3.5 sm:px-8 sm:py-8">
        {actionError !== null && (
          <Alert variant="destructive" role="alert" data-testid="vmcps-action-error">
            {actionError}
          </Alert>
        )}

        <span className="sr-only" role="status" aria-live="polite" data-testid="vmcps-announce">
          {announcement}
        </span>

        <section
          className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl border border-line bg-panel"
          aria-label="Virtual MCPs"
          aria-busy={isPending}
        >
          <PanelHeader total={total} />
          {isPending ? (
            <div
              className="flex flex-1 items-center justify-center"
              data-testid="vmcps-loading"
            >
              <p className="text-sm text-muted">Loading virtual MCPs…</p>
            </div>
          ) : isError ? (
            <div
              className="flex flex-1 items-center justify-center px-6"
              data-testid="vmcps-load-error"
            >
              <p className="text-sm text-destructive" role="alert">
                Could not load virtual MCPs:{" "}
                {error instanceof Error ? error.message : "unknown error"}
              </p>
            </div>
          ) : total === 0 ? (
            <VirtualMcpEmpty
              onCreate={() => {
                setFormError(null);
                setSlugError(null);
                setFormMode({ kind: "create" });
              }}
            />
          ) : shown.length === 0 ? (
            <div
              className="flex flex-1 flex-col items-center justify-center gap-3 text-center"
              data-testid="vmcps-no-match"
            >
              <p className="text-sm text-ink">No virtual MCPs match</p>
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
                <VmcpTable
                  vmcps={shown}
                  marks={marks}
                  origin={origin}
                  handlers={handlers}
                  pending={pending}
                />
              </div>
              <div className="sm:hidden">
                {shown.map((vmcp) => (
                  <VmcpCard
                    key={vmcp.id}
                    vmcp={vmcp}
                    marks={marks}
                    origin={origin}
                    handlers={handlers}
                    pending={pending}
                  />
                ))}
              </div>
            </div>
          )}
        </section>
      </div>

      {formMode.kind !== "closed" && (
        <DialogShell
          title={formMode.kind === "create" ? "Create virtual MCP" : `Update ${formMode.vmcp.name}`}
          testId="vmcp-form-modal"
          onClose={() => setFormMode({ kind: "closed" })}
          panelClassName="flex max-h-[calc(100dvh-32px)] w-full max-w-[600px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
          headerClassName="shrink-0 px-6 pt-[22px] pb-3.5"
        >
          <p className="-mt-1 px-6 pb-3 text-[13px]/[18px] text-muted">
            {formMode.kind === "create"
              ? "Compose upstream servers under one endpoint and pick which tools it exposes."
              : "Saves the endpoint, its attached servers and its tool rules together."}
          </p>
          <VirtualMcpFormDialog
            key={formMode.kind === "edit" ? formMode.vmcp.id : "create"}
            mode={formMode.kind === "create" ? "create" : "edit"}
            initial={
              formMode.kind === "create" ? blankVmcpDialog() : dialogFromVmcp(formMode.vmcp)
            }
            servers={serverOptions}
            endpointBase={origin}
            pending={createVmcp.isPending || updateVmcp.isPending}
            error={formError}
            slugError={slugError}
            onSubmit={(values, knownTools) => void onSubmit(values, knownTools)}
            onClose={() => setFormMode({ kind: "closed" })}
          />
        </DialogShell>
      )}

      {previewFor && (
        <DialogShell
          title={`Preview — ${previewFor.name}`}
          testId="vmcp-preview-modal"
          onClose={() => setPreviewFor(null)}
        >
          {previewQuery.isPending ? (
            <p className="text-sm text-muted" data-testid="vmcp-preview-loading">
              Loading preview…
            </p>
          ) : previewQuery.isError ? (
            <Alert variant="destructive" role="alert" data-testid="vmcp-preview-error">
              Could not load preview:{" "}
              {previewQuery.error instanceof Error ? previewQuery.error.message : "unknown error"}
            </Alert>
          ) : previewQuery.data.tools.length === 0 ? (
            <p className="text-sm text-muted" data-testid="vmcp-preview-empty">
              No tools visible through this virtual MCP. Check its rules and that the referenced
              servers have cached tools.
            </p>
          ) : (
            <>
              <p className="truncate font-mono text-xs text-muted">
                {vmcpEndpoint(previewFor, origin)}
              </p>
              <ul className="space-y-1 text-sm" data-testid="vmcp-preview-list">
                {previewQuery.data.tools.map((tool) => (
                  <li
                    key={tool.exposed_name}
                    className="flex items-center justify-between rounded-md bg-glass px-2 py-1"
                  >
                    <span className="font-mono text-xs">{tool.exposed_name}</span>
                    <span className="text-xs text-muted">
                      {tool.server_slug} · {tool.tool}
                    </span>
                  </li>
                ))}
              </ul>
            </>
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
            <AlertDialogTitle>Delete virtual MCP?</AlertDialogTitle>
            <AlertDialogDescription>
              {deleteTarget
                ? `“${deleteTarget.name}” will be permanently removed. Keys granted to it will lose its tools.`
                : ""}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="vmcp-delete-cancel">Cancel</AlertDialogCancel>
            <AlertDialogAction
              data-testid="vmcp-delete-confirm"
              disabled={deleteVmcp.isPending}
              onClick={() => {
                if (deleteTarget) void onDelete(deleteTarget);
              }}
            >
              Confirm delete
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
