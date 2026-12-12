import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { MoreHorizontal } from "lucide-react";
import {
  toVmcpInput,
  toVmcpToolsInput,
  useCreateVmcp,
  useDeleteVmcp,
  useSetVmcpTools,
  useUpdateVmcp,
  useVmcpPreview,
  useVmcps,
  type VmcpView,
} from "../api/virtual";
import { useServers } from "../api/servers";
import { blankVmcpForm, formFromVmcp, VmcpForm } from "./views/VmcpForm";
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
 * Virtual MCP page (plan 04 Task 3): table of VMCPs with their rule
 * counts, create/edit dialog (slug, name, description + per-server
 * tool-picker groups), delete via AlertDialog, and a tools preview
 * dialog fed by `GET /api/virtual-mcp/:id/preview-tools` — the
 * VMCP-only view through the same matcher the inbound MCP path uses,
 * so an `exclude` rule visibly empties the preview.
 *
 * Rules save separately (`PUT /:id/tools`) after the VMCP exists:
 * create → POST then PUT tools; edit → PUT then PUT tools. A failed
 * tools save surfaces as a form error and leaves the VMCP in place
 * (retry by re-opening edit).
 */

type FormMode =
  | { kind: "closed" }
  | { kind: "create" }
  | { kind: "edit"; vmcp: VmcpView };

export function VirtualMcp() {
  const queryClient = useQueryClient();
  const { data: vmcps, isPending, isError, error } = useVmcps();
  const { data: servers } = useServers();
  const createVmcp = useCreateVmcp();
  const deleteVmcp = useDeleteVmcp();

  const [formMode, setFormMode] = useState<FormMode>({ kind: "closed" });
  const [previewFor, setPreviewFor] = useState<VmcpView | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<VmcpView | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const updateVmcp = useUpdateVmcp();
  const setTools = useSetVmcpTools();
  const previewQuery = useVmcpPreview(previewFor?.id ?? null);

  const serverOptions = (servers ?? []).map((server) => ({
    id: server.id,
    slug: server.slug,
    name: server.name,
  }));

  async function onSubmit(form: {
    slug: string;
    name: string;
    description: string;
    rules: { serverId: string; toolPattern: string; mode: "include" | "exclude" }[];
  }) {
    setFormError(null);
    try {
      const input = toVmcpInput(form, formMode.kind === "edit" ? "edit" : "create");
      let vmcpId: string;
      if (formMode.kind === "create") {
        const created = await createVmcp.mutateAsync(input);
        vmcpId = created.id;
      } else if (formMode.kind === "edit") {
        await updateVmcp.mutateAsync({ id: formMode.vmcp.id, input });
        vmcpId = formMode.vmcp.id;
      } else {
        return;
      }
      const toolsInput = toVmcpToolsInput(form.rules);
      await setTools.mutateAsync({ id: vmcpId, input: toolsInput });
      setFormMode({ kind: "closed" });
      void queryClient.invalidateQueries({ queryKey: ["virtual-mcp"] });
    } catch (err) {
      setFormError(err instanceof Error ? err.message : "Save failed.");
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

  return (
    <section>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold">Virtual MCP</h1>
        <Button
          type="button"
          data-testid="vmcps-add"
          onClick={() => {
            setFormError(null);
            setFormMode({ kind: "create" });
          }}
        >
          Add virtual MCP
        </Button>
      </div>

      {actionError && (
        <Alert variant="destructive" role="alert" data-testid="vmcps-action-error" className="mt-3">
          {actionError}
        </Alert>
      )}

      {isPending ? (
        <LoadingState variant="table" rows={3} data-testid="vmcps-loading" className="mt-6" />
      ) : isError ? (
        <Alert variant="destructive" role="alert" data-testid="vmcps-load-error" className="mt-6">
          Could not load virtual MCPs: {error instanceof Error ? error.message : "unknown error"}
        </Alert>
      ) : vmcps && vmcps.length === 0 ? (
        <EmptyState
          data-testid="vmcps-empty"
          className="mt-6"
          title="No virtual MCPs yet"
          description="Create one to compose upstream tools under a single slug."
        />
      ) : (
        <div className="mt-6">
          <Table data-testid="vmcps-table">
            <TableHeader>
              <TableRow>
                <TableHead>Name</TableHead>
                <TableHead>Slug</TableHead>
                <TableHead>Description</TableHead>
                <TableHead>Rules</TableHead>
                <TableHead>Actions</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(vmcps ?? []).map((vmcp) => (
                <TableRow key={vmcp.id}>
                  <TableCell className="font-medium" data-testid="vmcp-row-name">
                    {vmcp.name}
                  </TableCell>
                  <TableCell className="text-muted">{vmcp.slug}</TableCell>
                  <TableCell className="text-muted">{vmcp.description ?? "—"}</TableCell>
                  <TableCell>{vmcp.tools.length}</TableCell>
                  <TableCell>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          data-testid={`vmcp-actions-${vmcp.id}`}
                          aria-label={`Actions for ${vmcp.name}`}
                        >
                          <MoreHorizontal className="h-4 w-4" />
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <DropdownMenuItem
                          data-testid="vmcp-edit"
                          onSelect={() => {
                            setFormError(null);
                            setFormMode({ kind: "edit", vmcp });
                          }}
                        >
                          Edit
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          data-testid="vmcp-preview"
                          onSelect={() => setPreviewFor(vmcp)}
                        >
                          Preview tools
                        </DropdownMenuItem>
                        <DropdownMenuSeparator />
                        <DropdownMenuItem
                          data-testid="vmcp-delete"
                          className="text-red-700 focus:bg-red-50 focus:text-red-800"
                          onSelect={() => setDeleteTarget(vmcp)}
                        >
                          Delete
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}

      {formMode.kind !== "closed" && (
        <DialogShell
          title={formMode.kind === "create" ? "Add virtual MCP" : `Edit ${formMode.vmcp.name}`}
          testId="vmcp-form-modal"
          onClose={() => setFormMode({ kind: "closed" })}
          panelClassName="max-w-3xl"
        >
          {formError && (
            <Alert variant="destructive" role="alert" data-testid="vmcp-form-error" className="mb-3">
              {formError}
            </Alert>
          )}
          {formMode.kind === "create" ? (
            <VmcpForm
              initial={blankVmcpForm()}
              servers={serverOptions}
              submitLabel="Create virtual MCP"
              pending={createVmcp.isPending}
              onSubmit={(form) => void onSubmit(form)}
            />
          ) : (
            <VmcpForm
              key={formMode.vmcp.id}
              initial={formFromVmcp(formMode.vmcp)}
              servers={serverOptions}
              submitLabel="Save changes"
              pending={updateVmcp.isPending || setTools.isPending}
              onSubmit={(form) => void onSubmit(form)}
            />
          )}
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
          ) : previewQuery.data.length === 0 ? (
            <p className="text-sm text-muted" data-testid="vmcp-preview-empty">
              No tools visible through this virtual MCP. Check its rules and that the referenced
              servers have cached tools.
            </p>
          ) : (
            <ul className="space-y-1 text-sm" data-testid="vmcp-preview-list">
              {previewQuery.data.map((tool) => (
                <li
                  key={tool.exposed_name}
                  className="flex items-center justify-between rounded-md bg-black/5 px-2 py-1"
                >
                  <span className="font-mono text-xs">{tool.exposed_name}</span>
                  <span className="text-xs text-muted">
                    {tool.server_slug} · {tool.tool}
                  </span>
                </li>
              ))}
            </ul>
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
    </section>
  );
}
