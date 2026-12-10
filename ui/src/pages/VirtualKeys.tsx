import { useState, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  keyStatusLabel,
  toGrantsInput,
  useCreateVirtualKey,
  useRevokeVirtualKey,
  useSetGrants,
  useVirtualKeys,
  useVmcps,
  type CreatedKey,
} from "../api/virtual";
import { useServers } from "../api/servers";
import { GrantsEditor } from "./views/GrantsEditor";
import { KeyCreatedDialog } from "./views/KeyCreatedDialog";

/**
 * Virtual Keys page (plan 04 Task 3): key table (name, token prefix,
 * created/expires/last-used, status badge), create form (name +
 * optional expiry) whose success opens the one-time `KeyCreatedDialog`,
 * per-key grants editor modal, and revoke with inline confirm.
 *
 * The badge comes from `keyStatusLabel` (active / revoked / expired).
 * Revoked keys stay in the table for audit; the Revoke action is hidden
 * once a key is revoked. Expired-but-not-revoked keys keep the action
 * (revoking an expired key is harmless and completes the audit trail).
 *
 * Grants: there is no GET grants endpoint, so the editor starts from a
 * fresh in-session row set and saving replaces the key's whole grant
 * set (see `GrantsEditor` hint). This is surfaced in the modal copy so
 * the replace semantics are never a surprise.
 */

const inputClass = "w-full rounded-md border border-line px-2 py-1.5 text-sm";
const labelClass = "block text-sm font-medium";
const hintClass = "mt-1 text-xs text-muted";

function Modal({
  title,
  testId,
  onClose,
  children,
}: {
  title: string;
  testId: string;
  onClose: () => void;
  children: ReactNode;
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
        className="w-full max-w-3xl rounded-lg bg-white p-6 shadow-xl"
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

function KeyStatusBadge({
  revokedAt,
  expiresAt,
}: {
  revokedAt: string | null;
  expiresAt: string | null;
}) {
  const label = keyStatusLabel({ revoked_at: revokedAt, expires_at: expiresAt });
  const variant =
    label === "Revoked"
      ? "bg-red-100 text-red-800"
      : label === "Expired"
        ? "bg-amber-100 text-amber-800"
        : "bg-emerald-100 text-emerald-800";
  return (
    <span
      data-testid="virtual-key-status-badge"
      className={`inline-block rounded-full px-2 py-0.5 text-xs font-medium ${variant}`}
    >
      {label}
    </span>
  );
}

export function VirtualKeys() {
  const queryClient = useQueryClient();
  const { data: keys, isPending, isError, error } = useVirtualKeys();
  const { data: servers } = useServers();
  const { data: vmcps } = useVmcps();
  const createKey = useCreateVirtualKey();
  const revokeKey = useRevokeVirtualKey();
  const setGrants = useSetGrants();

  const [createOpen, setCreateOpen] = useState(false);
  const [created, setCreated] = useState<CreatedKey | null>(null);
  const [grantsFor, setGrantsFor] = useState<string | null>(null);
  const [confirmRevokeId, setConfirmRevokeId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [grantsError, setGrantsError] = useState<string | null>(null);
  const [grantsSavedFor, setGrantsSavedFor] = useState<string | null>(null);
  const [newName, setNewName] = useState("");
  const [newExpires, setNewExpires] = useState("");

  const serverOptions = (servers ?? []).map((server) => ({
    id: server.id,
    slug: server.slug,
    name: server.name,
  }));
  const vmcpOptions = (vmcps ?? []).map((vmcp) => ({
    id: vmcp.id,
    slug: vmcp.slug,
    name: vmcp.name,
  }));

  async function onCreate(e: React.FormEvent) {
    e.preventDefault();
    setActionError(null);
    try {
      const trimmedName = newName.trim();
      const input: { name: string; expires_at?: string } = { name: trimmedName };
      if (newExpires.trim().length > 0) {
        // `<input type="date">` yields YYYY-MM-DD; the API wants RFC3339.
        // End-of-day UTC keeps the chosen calendar day fully valid.
        input.expires_at = `${newExpires.trim()}T23:59:59Z`;
      }
      const result = await createKey.mutateAsync(input);
      setCreateOpen(false);
      setNewName("");
      setNewExpires("");
      setCreated(result);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Create failed.");
    }
  }

  async function onRevoke(id: string) {
    setActionError(null);
    try {
      await revokeKey.mutateAsync(id);
      setConfirmRevokeId(null);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Revoke failed.");
    }
  }

  async function onSaveGrants(
    keyId: string,
    rows: { targetKind: "server" | "vmcp"; targetId: string; toolPattern: string; mode: "all" | "include" | "exclude" }[],
  ) {
    setGrantsError(null);
    setGrantsSavedFor(null);
    try {
      await setGrants.mutateAsync({ id: keyId, input: toGrantsInput(rows) });
      setGrantsSavedFor(keyId);
      void queryClient.invalidateQueries({ queryKey: ["virtual-keys"] });
    } catch (err) {
      setGrantsError(err instanceof Error ? err.message : "Save grants failed.");
    }
  }

  const grantsKeyName = keys?.find((key) => key.id === grantsFor)?.name ?? "";

  return (
    <section>
      <div className="flex items-center justify-between">
        <h1 className="text-2xl font-semibold">Virtual Keys</h1>
        <button
          type="button"
          data-testid="virtual-keys-add"
          className="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white"
          onClick={() => {
            setActionError(null);
            setCreateOpen(true);
          }}
        >
          New key
        </button>
      </div>

      {actionError && (
        <p
          data-testid="virtual-keys-action-error"
          role="alert"
          className="mt-3 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
        >
          {actionError}
        </p>
      )}

      {isPending ? (
        <p className="mt-4 text-sm text-muted" data-testid="virtual-keys-loading">
          Loading virtual keys…
        </p>
      ) : isError ? (
        <p
          data-testid="virtual-keys-load-error"
          role="alert"
          className="mt-4 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
        >
          Could not load virtual keys:{" "}
          {error instanceof Error ? error.message : "unknown error"}
        </p>
      ) : keys && keys.length === 0 ? (
        <p className="mt-4 text-sm text-muted" data-testid="virtual-keys-empty">
          No virtual keys yet. Create one and grant it access to servers or virtual MCPs.
        </p>
      ) : (
        <div className="mt-4 overflow-x-auto">
          <table className="w-full text-left text-sm" data-testid="virtual-keys-table">
            <thead>
              <tr className="border-b border-line text-muted">
                <th className="py-2 pr-4 font-medium">Name</th>
                <th className="py-2 pr-4 font-medium">Token prefix</th>
                <th className="py-2 pr-4 font-medium">Created</th>
                <th className="py-2 pr-4 font-medium">Expires</th>
                <th className="py-2 pr-4 font-medium">Last used</th>
                <th className="py-2 pr-4 font-medium">Status</th>
                <th className="py-2 font-medium">Actions</th>
              </tr>
            </thead>
            <tbody>
              {(keys ?? []).map((key) => (
                <tr key={key.id} className="border-b border-line align-top">
                  <td className="py-2 pr-4 font-medium" data-testid="virtual-key-row-name">
                    {key.name}
                  </td>
                  <td className="py-2 pr-4 font-mono text-xs">{key.token_prefix}…</td>
                  <td className="py-2 pr-4 text-muted">{key.created_at}</td>
                  <td className="py-2 pr-4 text-muted">{key.expires_at ?? "Never"}</td>
                  <td className="py-2 pr-4 text-muted">{key.last_used_at ?? "Never"}</td>
                  <td className="py-2 pr-4">
                    <KeyStatusBadge revokedAt={key.revoked_at} expiresAt={key.expires_at} />
                  </td>
                  <td className="py-2">
                    <div className="flex flex-wrap gap-1">
                      <button
                        type="button"
                        data-testid="virtual-key-grants"
                        className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                        disabled={key.revoked_at !== null}
                        onClick={() => {
                          setGrantsError(null);
                          setGrantsSavedFor(null);
                          setGrantsFor(key.id);
                        }}
                      >
                        Grants
                      </button>
                      {key.revoked_at === null &&
                        (confirmRevokeId === key.id ? (
                          <>
                            <button
                              type="button"
                              data-testid="virtual-key-revoke-confirm"
                              className="rounded-md bg-red-600 px-2 py-1 font-medium text-white hover:bg-red-700"
                              disabled={revokeKey.isPending}
                              onClick={() => void onRevoke(key.id)}
                            >
                              Confirm revoke
                            </button>
                            <button
                              type="button"
                              data-testid="virtual-key-revoke-cancel"
                              className="rounded-md border border-line px-2 py-1 hover:bg-black/5"
                              onClick={() => setConfirmRevokeId(null)}
                            >
                              Cancel
                            </button>
                          </>
                        ) : (
                          <button
                            type="button"
                            data-testid="virtual-key-revoke"
                            className="rounded-md border border-line px-2 py-1 text-red-700 hover:bg-red-50"
                            onClick={() => setConfirmRevokeId(key.id)}
                          >
                            Revoke
                          </button>
                        ))}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}

      {createOpen && (
        <Modal title="New virtual key" testId="virtual-key-create-modal" onClose={() => setCreateOpen(false)}>
          <form className="space-y-4" onSubmit={(e) => void onCreate(e)}>
            <label className={labelClass}>
              Name
              <input
                data-testid="virtual-key-create-name"
                className={`${inputClass} mt-1`}
                placeholder="claude-code-laptop"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                required
              />
            </label>
            <label className={labelClass}>
              Expires (optional)
              <input
                data-testid="virtual-key-create-expires"
                type="date"
                className={`${inputClass} mt-1`}
                value={newExpires}
                onChange={(e) => setNewExpires(e.target.value)}
              />
              <span className={hintClass}>Leave blank for a key that never expires.</span>
            </label>
            <button
              type="submit"
              data-testid="virtual-key-create-submit"
              disabled={createKey.isPending}
              className="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white disabled:opacity-50"
            >
              {createKey.isPending ? "Creating…" : "Create key"}
            </button>
          </form>
        </Modal>
      )}

      {created && (
        <KeyCreatedDialog token={created.token} keyName={created.name} onClose={() => setCreated(null)} />
      )}

      {grantsFor && (
        <Modal
          title={`Grants — ${grantsKeyName}`}
          testId="virtual-key-grants-modal"
          onClose={() => setGrantsFor(null)}
        >
          {grantsError && (
            <p
              data-testid="virtual-key-grants-error"
              role="alert"
              className="mb-3 rounded-md bg-red-50 px-3 py-2 text-sm text-red-700"
            >
              {grantsError}
            </p>
          )}
          {grantsSavedFor === grantsFor && (
            <p
              data-testid="virtual-key-grants-saved"
              className="mb-3 rounded-md bg-emerald-50 px-3 py-2 text-sm text-emerald-800"
            >
              Grants saved.
            </p>
          )}
          <GrantsEditor
            key={grantsFor}
            servers={serverOptions}
            vmcps={vmcpOptions}
            pending={setGrants.isPending}
            onSave={(rows) => void onSaveGrants(grantsFor, rows)}
          />
        </Modal>
      )}
    </section>
  );
}
