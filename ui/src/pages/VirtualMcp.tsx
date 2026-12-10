import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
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

/**
 * Virtual MCP page (plan 04 Task 3): table of VMCPs with their rule
 * counts, create/edit modal (slug, name, description + rules editor),
 * delete with inline confirm, and a tools preview modal fed by
 * `GET /api/virtual-mcp/:id/preview-tools` — the VMCP-only view through
 * the same matcher the inbound MCP path uses, so an `exclude` rule
 * visibly empties the preview.
 *
 * Rules save separately (`PUT /:id/tools`) after the VMCP exists:
 * create → POST then PUT tools; edit → PUT then PUT tools. A failed
 * tools save surfaces as a form error and leaves the VMCP in place
 * (retry by re-opening edit).
 */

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
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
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
      setConfirmDeleteId(null);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Delete failed.");
    }
  }

  return (
    <section>
      <div className="flex items-center justify-between">
        <h1 className="text-2xl font-semibold">Virtual MCP</h1>
        <button
          type="button"
          data-testid="vmcps-add"
          className="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white"
          onClick={() => {
            setFormError(null);
            setFormMode({ kind: "create" });
          }}
        >
          Add virtual MCP
        </button>
      </div>

      {actionError && (
        <p
          data-testid="vmcps-action-error"
          role="alert"
          className="mt-3 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
        >
          {actionError}
        </p>
      )}

      {isPending ? (
        <p className="mt-4 text-sm text-muted" data-testid="vmcps-loading">
          Loading virtual MCPs…
        </p>
      ) : isError ? (
        <p
          data-testid="vmcps-load-error"
          role="alert"
          className="mt-4 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
        >
          Could not load virtual MCPs: {error instanceof Error ? error.message : "unknown error"}
        </p>
      ) : vmcps && vmcps.length === 0 ? (
        <p className="mt-4 text-sm text-muted" data-testid="vmcps-empty">
          No virtual MCPs yet. Create one to compose upstream tools under a single slug.
        </p>
      ) : (
        <div className="mt-4 overflow-x-auto">
          <table className="w-full text-left text-sm" data-testid="vmcps-table">
            <thead>
              <tr className="border-b border-line text-muted">
                <th className="py-2 pr-4 font-medium">Name</th>
                <th className="py-2 pr-4 font-medium">Slug</th>
                <th className="py-2 pr-4 font-medium">Description</th>
                <th className="py-2 pr-4 font-medium">Rules</th>
                <th className="py-2 font-medium">Actions</th>
              </tr>
            </thead>
            <tbody>
              {(vmcps ?? []).map((vmcp) => (
                <tr key={vmcp.id} className="border-b border-line align-top">
                  <td className="py-2 pr-4 font-medium" data-testid="vmcp-row-name">
                    {vmcp.name}
                  </td>
                  <td className="py-2 pr-4 text-muted">{vmcp.slug}</td>
                  <td className="py-2 pr-4 text-muted">{vmcp.description ?? "—"}</td>
                  <td className="py-2 pr-4">{vmcp.tools.length}</td>
                  <td className="py-2">
                    <div className="flex flex-wrap gap-1">
                      <button
                        type="button"
                        data-testid="vmcp-edit"
                        className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                        onClick={() => {
                          setFormError(null);
                          setFormMode({ kind: "edit", vmcp });
                        }}
                      >
                        Edit
                      </button>
                      <button
                        type="button"
                        data-testid="vmcp-preview"
                        className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                        onClick={() => setPreviewFor(vmcp)}
                      >
                        Preview tools
                      </button>
                      {confirmDeleteId === vmcp.id ? (
                        <>
                          <button
                            type="button"
                            data-testid="vmcp-delete-confirm"
                            className="rounded-md bg-red-600 px-2 py-1 font-medium text-white hover:bg-red-700"
                            disabled={deleteVmcp.isPending}
                            onClick={() => void onDelete(vmcp)}
                          >
                            Confirm delete
                          </button>
                          <button
                            type="button"
                            data-testid="vmcp-delete-cancel"
                            className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                            onClick={() => setConfirmDeleteId(null)}
                          >
                            Cancel
                          </button>
                        </>
                      ) : (
                        <button
                          type="button"
                          data-testid="vmcp-delete"
                          className="rounded-md border border-line px-2 py-1 text-red-700 hover:bg-red-50"
                          onClick={() => setConfirmDeleteId(vmcp.id)}
                        >
                          Delete
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {formMode.kind !== "closed" && (
        <Modal
          title={formMode.kind === "create" ? "Add virtual MCP" : `Edit ${formMode.vmcp.name}`}
          testId="vmcp-form-modal"
          onClose={() => setFormMode({ kind: "closed" })}
        >
          {formError && (
            <p
              data-testid="vmcp-form-error"
              role="alert"
              className="mb-3 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
            >
              {formError}
            </p>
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
        </Modal>
      )}

      {previewFor && (
        <Modal
          title={`Preview — ${previewFor.name}`}
          testId="vmcp-preview-modal"
          onClose={() => setPreviewFor(null)}
        >
          {previewQuery.isPending ? (
            <p className="text-sm text-muted" data-testid="vmcp-preview-loading">
              Loading preview…
            </p>
          ) : previewQuery.isError ? (
            <p
              data-testid="vmcp-preview-error"
              role="alert"
              className="rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
            >
              Could not load preview:{" "}
              {previewQuery.error instanceof Error ? previewQuery.error.message : "unknown error"}
            </p>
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
        </Modal>
      )}
    </section>
  );
}
