import { useState } from "react";
import { Loader2 } from "lucide-react";
import {
  useCreateKey,
  useKeyDetail,
  useKeyView,
  useRotateKey,
  useRevokeVirtualKey,
  useUpdateKey,
  useVirtualKeys,
  useVmcps,
  type CreatedKey,
  type KeyViewResponse,
  type VirtualKeyView,
} from "../api/virtual";
import { useServers } from "../api/servers";
import { ApiClientError } from "../api/client";
import {
  KeyFormDialog,
  blankKeyForm,
  keyFormFromDetail,
  type KeyFormPayload,
} from "./views/virtual-keys/KeyFormDialog";
import { KeyCreatedDialog } from "./views/virtual-keys/KeyCreatedDialog";
import { KeyGrantsViewDialog } from "./views/virtual-keys/KeyGrantsViewDialog";
import { VirtualKeysList } from "./views/virtual-keys/VirtualKeysList";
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
import { DialogShell } from "@/components/ui/dialog";

/**
 * Virtual Keys page (`design-project/docs/design/specs/virtual-keys.md`,
 * `docs/architecture/contracts.md` §16–22): composes the list surface
 * with the one Create/Edit dialog, the one-time Created dialog, the
 * read-only View grants dialog, and the Rotate/Revoke confirmations.
 *
 * Every write is one request: Create sends name + preset + grants in
 * one `POST /api/virtual-keys`, Edit sends name + preset + grants in one
 * `PUT /api/virtual-keys/{id}`, Rotate calls `POST /{id}/rotate` once
 * behind a confirmation naming the key, and Revoke calls `DELETE /{id}`.
 * The list holds only token-free views; the plaintext token lands in the
 * Created dialog only (ADR-008). Status, delete and rotate eligibility
 * come from the server's `status` field, never from timestamps.
 */

type FormMode =
  | { kind: "closed" }
  | { kind: "create" }
  | { kind: "edit"; key: VirtualKeyView };

const NOT_ACTIVE_MESSAGE =
  "This key is expired or revoked; its expiry and grants cannot be edited.";

export function VirtualKeys() {
  const { data: keys, isPending, isError, error } = useVirtualKeys({ refetchInterval: 5_000 });
  const { data: servers } = useServers();
  const { data: vmcps } = useVmcps();
  const createKey = useCreateKey();
  const updateKey = useUpdateKey();
  const rotateKey = useRotateKey();
  const revokeKey = useRevokeVirtualKey();

  const [formMode, setFormMode] = useState<FormMode>({ kind: "closed" });
  const [formError, setFormError] = useState<string | null>(null);
  const [editConflict, setEditConflict] = useState(false);
  const [created, setCreated] = useState<CreatedKey | null>(null);
  const [viewFor, setViewFor] = useState<VirtualKeyView | null>(null);
  const [rotateTarget, setRotateTarget] = useState<VirtualKeyView | null>(null);
  const [revokeTarget, setRevokeTarget] = useState<VirtualKeyView | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const rows = keys ?? [];
  const detailQuery = useKeyDetail(formMode.kind === "edit" ? formMode.key.id : null);
  const viewQuery = useKeyView(viewFor?.id ?? null);

  const serverOptions = (servers ?? []).map((server) => ({
    id: server.id,
    slug: server.slug,
    name: server.name,
    enabled: server.enabled,
    iconUrl: server.icon_url,
    transport: server.transport,
    authMode: server.auth_mode,
    toolCount: server.status.status === "connected" ? server.status.tools : undefined,
    accounts: server.accounts ?? [],
  }));
  const vmcpOptions = (vmcps ?? []).map((vmcp) => ({
    id: vmcp.id,
    slug: vmcp.slug,
    name: vmcp.name,
    enabled: vmcp.enabled,
    toolCount: vmcp.enabled ? vmcp.tools_exposed : undefined,
  }));
  const targetServers = serverOptions.map((server) => ({ id: server.id, name: server.name }));
  const targetVmcps = vmcpOptions.map((vmcp) => ({ id: vmcp.id, name: vmcp.name }));

  const pending =
    createKey.isPending || updateKey.isPending || rotateKey.isPending || revokeKey.isPending;

  function openCreate() {
    setActionError(null);
    setFormError(null);
    setEditConflict(false);
    setFormMode({ kind: "create" });
  }

  function openEdit(row: VirtualKeyView) {
    setActionError(null);
    setFormError(null);
    setEditConflict(false);
    setFormMode({ kind: "edit", key: row });
  }

  async function onCreate(payload: KeyFormPayload) {
    setFormError(null);
    setEditConflict(false);
    try {
      const result = await createKey.mutateAsync({
        name: payload.name,
        expiry_preset: payload.expiry_preset ?? "30d",
        grants: payload.grants,
      });
      setFormMode({ kind: "closed" });
      setCreated(result);
    } catch (err) {
      setFormError(err instanceof Error ? err.message : "Create failed.");
    }
  }

  async function onEdit(payload: KeyFormPayload) {
    if (formMode.kind !== "edit") return;
    setFormError(null);
    setEditConflict(false);
    try {
      await updateKey.mutateAsync({
        id: formMode.key.id,
        input: {
          name: payload.name,
          ...(payload.expiry_preset !== undefined ? { expiry_preset: payload.expiry_preset } : {}),
          grants: payload.grants,
        },
      });
      setFormMode({ kind: "closed" });
    } catch (err) {
      if (err instanceof ApiClientError && err.code === "key_not_active") {
        setFormError(NOT_ACTIVE_MESSAGE);
        setEditConflict(true);
      } else {
        setFormError(err instanceof Error ? err.message : "Save failed.");
      }
    }
  }

  async function onRotate(row: VirtualKeyView) {
    setActionError(null);
    try {
      const result = await rotateKey.mutateAsync(row.id);
      setRotateTarget(null);
      setCreated(result);
    } catch (err) {
      setRotateTarget(null);
      setActionError(
        `Could not rotate ${row.name}: ${err instanceof Error ? err.message : "request failed"}`,
      );
    }
  }

  async function onRevoke(row: VirtualKeyView) {
    setActionError(null);
    try {
      await revokeKey.mutateAsync(row.id);
      setRevokeTarget(null);
    } catch (err) {
      setRevokeTarget(null);
      setActionError(
        `Could not revoke ${row.name}: ${err instanceof Error ? err.message : "request failed"}`,
      );
    }
  }

  const handlers = {
    onCreate: openCreate,
    onViewGrants: (row: VirtualKeyView) => setViewFor(row),
    onRotate: (row: VirtualKeyView) => setRotateTarget(row),
    onEdit: openEdit,
    onRevoke: (row: VirtualKeyView) => setRevokeTarget(row),
  };

  const editKey = formMode.kind === "edit" ? formMode.key : null;
  const detail = detailQuery.data;
  const formReady = formMode.kind === "create" || (detail !== undefined && editKey !== null);
  const detailError =
    detailQuery.isError && !editConflict
      ? `Could not load this key: ${detailQuery.error instanceof Error ? detailQuery.error.message : "unknown error"}`
      : null;

  return (
    <>
      <VirtualKeysList
        keys={rows}
        servers={targetServers}
        vmcps={targetVmcps}
        handlers={handlers}
        isPending={isPending}
        isError={isError}
        errorMessage={error instanceof Error ? error.message : null}
        actionError={actionError}
        pending={pending}
      />

      {formMode.kind !== "closed" &&
        (formMode.kind === "edit" && detailError !== null ? (
          <DialogShell
            title="Edit virtual key"
            testId="key-detail-error"
            onClose={() => setFormMode({ kind: "closed" })}
            panelClassName="flex w-full max-w-[560px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
            headerClassName="shrink-0 px-6 pt-[22px] pb-4"
          >
            <Alert variant="destructive" role="alert" className="m-6">
              {detailError}
            </Alert>
          </DialogShell>
        ) : !formReady ? (
          <div
            className="fixed inset-0 z-40 flex items-center justify-center bg-black/66"
            data-testid="key-detail-loading"
          >
            <div className="flex items-center gap-2 rounded-2xl border border-white/10 bg-elevated px-6 py-4 text-sm text-muted">
              <Loader2 className="size-4 animate-spin" aria-hidden="true" />
              Loading key…
            </div>
          </div>
        ) : (
          <KeyFormDialog
            mode={formMode.kind === "create" ? "create" : "edit"}
            initial={
              formMode.kind === "create" || detail === undefined || editKey === null
                ? blankKeyForm()
                : keyFormFromDetail(detail.key, detail.grants)
            }
            servers={serverOptions}
            vmcps={vmcpOptions}
            storedGrants={formMode.kind === "edit" ? (detail?.grants ?? []) : undefined}
            currentExpiresAt={editKey?.expires_at ?? null}
            pending={pending}
            error={formError}
            conflict={
              formMode.kind === "edit" && editConflict && editKey !== null
                ? {
                    onRotate: () => {
                      const target = editKey;
                      setFormMode({ kind: "closed" });
                      setRotateTarget(target);
                    },
                    onCreate: openCreate,
                  }
                : null
            }
            onSubmit={(payload) => {
              if (formMode.kind === "create") void onCreate(payload);
              else void onEdit(payload);
            }}
            onClose={() => setFormMode({ kind: "closed" })}
          />
        ))}

      {created !== null && (
        <KeyCreatedDialog created={created} onClose={() => setCreated(null)} />
      )}

      {viewFor !== null && (
        <>
          {viewQuery.isPending ? (
            <DialogShell
              title={viewFor.name}
              testId="key-view-loading"
              onClose={() => setViewFor(null)}
              panelClassName="flex w-full max-w-[620px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
              headerClassName="shrink-0 px-6 pt-[22px] pb-4"
            >
              <div className="flex items-center gap-2 px-6 py-10 text-sm text-muted">
                <Loader2 className="size-4 animate-spin" aria-hidden="true" />
                Loading grants…
              </div>
            </DialogShell>
          ) : viewQuery.isError ? (
            <DialogShell
              title={viewFor.name}
              testId="key-view-error"
              onClose={() => setViewFor(null)}
              panelClassName="flex w-full max-w-[620px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
              headerClassName="shrink-0 px-6 pt-[22px] pb-4"
            >
              <Alert variant="destructive" role="alert" className="m-6">
                Could not load grants:{" "}
                {viewQuery.error instanceof Error ? viewQuery.error.message : "unknown error"}
              </Alert>
            </DialogShell>
          ) : (
            <KeyGrantsViewDialog
              view={viewQuery.data as KeyViewResponse}
              onClose={() => setViewFor(null)}
              onEdit={() => {
                const row = rows.find((item) => item.id === viewFor.id) ?? viewFor;
                setViewFor(null);
                openEdit(row);
              }}
            />
          )}
        </>
      )}

      <AlertDialog
        open={rotateTarget !== null}
        onOpenChange={(open) => {
          if (!open) setRotateTarget(null);
        }}
      >
        <AlertDialogContent data-testid="virtual-key-rotate-confirm-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>
              {rotateTarget ? `Rotate ${rotateTarget.name} key?` : "Rotate virtual key?"}
            </AlertDialogTitle>
            <AlertDialogDescription data-testid="virtual-key-rotate-confirm">
              {rotateTarget
                ? "A replacement key with the same name, expiry and grants is created. The old key stops working immediately."
                : ""}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="virtual-key-rotate-cancel">Cancel</AlertDialogCancel>
            <AlertDialogAction
              data-testid="virtual-key-rotate-confirm-action"
              disabled={rotateKey.isPending}
              onClick={() => {
                if (rotateTarget !== null) void onRotate(rotateTarget);
              }}
            >
              Rotate key
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog
        open={revokeTarget !== null}
        onOpenChange={(open) => {
          if (!open) setRevokeTarget(null);
        }}
      >
        <AlertDialogContent data-testid="virtual-key-revoke-confirm-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>Revoke virtual key?</AlertDialogTitle>
            <AlertDialogDescription data-testid="virtual-key-revoke-confirm">
              {revokeTarget
                ? `“${revokeTarget.name}” will stop working immediately. The record stays for audit.`
                : ""}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="virtual-key-revoke-cancel">Cancel</AlertDialogCancel>
            <AlertDialogAction
              data-testid="virtual-key-revoke-confirm-action"
              disabled={revokeKey.isPending}
              onClick={() => {
                if (revokeTarget !== null) void onRevoke(revokeTarget);
              }}
            >
              Confirm revoke
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
