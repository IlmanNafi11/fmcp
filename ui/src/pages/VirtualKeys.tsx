import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { MoreHorizontal } from "lucide-react";
import {
  grantWireToGroups,
  groupsToGrantInputs,
  keyStatusLabel,
  useCreateVirtualKey,
  useKeyGrants,
  useRevokeVirtualKey,
  useSetGrants,
  useVirtualKeys,
  useVmcps,
  type CreatedKey,
  type GrantGroup,
} from "../api/virtual";
import { useServers } from "../api/servers";
import { GrantsEditor } from "./views/GrantsEditor";
import { KeyCreatedDialog } from "./views/KeyCreatedDialog";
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
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";

/**
 * Virtual Keys page (plan 04 Task 3): key table (name, token prefix,
 * created/expires/last-used, status badge), create form (name +
 * optional expiry) whose success opens the one-time `KeyCreatedDialog`,
 * per-key grants editor dialog, and revoke via AlertDialog.
 *
 * The badge comes from `keyStatusLabel` (active / revoked / expired).
 * Revoked keys stay in the table for audit; the Revoke action is hidden
 * once a key is revoked. Expired-but-not-revoked keys keep the action
 * (revoking an expired key is harmless and completes the audit trail).
 *
 * Grants seed from `GET /api/virtual-keys/:id/grants` (`useKeyGrants`
 * + `grantWireToGroups`, D1) so scoped and legacy patterns open as
 * stored; saving replaces the whole set — surfaced in the editor copy
 * so the replace semantics are never a surprise.
 */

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
      ? "destructive"
      : label === "Expired"
        ? "warning"
        : "success";
  return (
    <Badge variant={variant} data-testid="virtual-key-status-badge">
      {label}
    </Badge>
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
  const [revokeTargetId, setRevokeTargetId] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [grantsError, setGrantsError] = useState<string | null>(null);
  const [grantsSavedFor, setGrantsSavedFor] = useState<string | null>(null);
  const [newName, setNewName] = useState("");
  const [newExpires, setNewExpires] = useState("");

  const grantsQuery = useKeyGrants(grantsFor);

  const serverOptions = (servers ?? []).map((server) => ({
    id: server.id,
    slug: server.slug,
    name: server.name,
  }));
  const vmcpOptions = (vmcps ?? []).map((vmcp) => ({
    id: vmcp.id,
    slug: vmcp.slug,
    name: vmcp.name,
    // Member servers from the VMCP's stored rules: the grants scope
    // dropdown must offer a member even when its tools are all
    // rule-excluded (preview empty), where preview-derived options
    // would silently drop it.
    memberServerIds: [...new Set(vmcp.tools.map((rule) => rule.server_id))],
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
      setRevokeTargetId(null);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Revoke failed.");
    }
  }

  async function onSaveGrants(keyId: string, groups: GrantGroup[]) {
    setGrantsError(null);
    setGrantsSavedFor(null);
    try {
      await setGrants.mutateAsync({
        id: keyId,
        input: { grants: groupsToGrantInputs(groups) },
      });
      setGrantsSavedFor(keyId);
      void queryClient.invalidateQueries({ queryKey: ["virtual-key-grants", keyId] });
      void queryClient.invalidateQueries({ queryKey: ["virtual-keys"] });
    } catch (err) {
      setGrantsError(err instanceof Error ? err.message : "Save grants failed.");
    }
  }

  const grantsKey = keys?.find((key) => key.id === grantsFor) ?? null;
  const revokeKeyName = keys?.find((key) => key.id === revokeTargetId)?.name ?? "";

  return (
    <section>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold">Virtual Keys</h1>
        <Button
          type="button"
          data-testid="virtual-keys-add"
          onClick={() => {
            setActionError(null);
            setCreateOpen(true);
          }}
        >
          New key
        </Button>
      </div>

      {actionError && (
        <Alert variant="destructive" role="alert" data-testid="virtual-keys-action-error" className="mt-3">
          {actionError}
        </Alert>
      )}

      {isPending ? (
        <LoadingState variant="table" rows={3} data-testid="virtual-keys-loading" className="mt-6" />
      ) : isError ? (
        <Alert variant="destructive" role="alert" data-testid="virtual-keys-load-error" className="mt-6">
          Could not load virtual keys: {error instanceof Error ? error.message : "unknown error"}
        </Alert>
      ) : keys && keys.length === 0 ? (
        <EmptyState
          data-testid="virtual-keys-empty"
          className="mt-6"
          title="No virtual keys yet"
          description="Create one and grant it access to servers or virtual MCPs."
        />
      ) : (
        <div className="mt-6">
          <Table data-testid="virtual-keys-table">
            <TableHeader>
              <TableRow>
                <TableHead>Name</TableHead>
                <TableHead>Token prefix</TableHead>
                <TableHead>Created</TableHead>
                <TableHead>Expires</TableHead>
                <TableHead>Last used</TableHead>
                <TableHead>Status</TableHead>
                <TableHead>Actions</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(keys ?? []).map((key) => (
                <TableRow key={key.id}>
                  <TableCell className="font-medium" data-testid="virtual-key-row-name">
                    {key.name}
                  </TableCell>
                  <TableCell className="font-mono text-xs">{key.display_id}</TableCell>
                  <TableCell className="text-muted">{key.created_at}</TableCell>
                  <TableCell className="text-muted">{key.expires_at ?? "Never"}</TableCell>
                  <TableCell className="text-muted">{key.last_used_at ?? "Never"}</TableCell>
                  <TableCell>
                    <KeyStatusBadge revokedAt={key.revoked_at} expiresAt={key.expires_at} />
                  </TableCell>
                  <TableCell>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          data-testid={`virtual-key-actions-${key.id}`}
                          aria-label={`Actions for ${key.name}`}
                        >
                          <MoreHorizontal className="h-4 w-4" />
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <DropdownMenuItem
                          data-testid="virtual-key-grants"
                          disabled={key.revoked_at !== null}
                          onSelect={() => {
                            setGrantsError(null);
                            setGrantsSavedFor(null);
                            setGrantsFor(key.id);
                          }}
                        >
                          Grants
                        </DropdownMenuItem>
                        {key.revoked_at === null ? (
                          <>
                            <DropdownMenuSeparator />
                            <DropdownMenuItem
                              data-testid="virtual-key-revoke"
                              className="text-red-700 focus:bg-red-50 focus:text-red-800"
                              onSelect={() => setRevokeTargetId(key.id)}
                            >
                              Revoke
                            </DropdownMenuItem>
                          </>
                        ) : null}
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}

      {createOpen && (
        <DialogShell
          title="New virtual key"
          testId="virtual-key-create-modal"
          onClose={() => setCreateOpen(false)}
          panelClassName="max-w-3xl"
        >
          <form className="space-y-4" onSubmit={(e) => void onCreate(e)}>
            <div>
              <Label htmlFor="virtual-key-create-name">Name</Label>
              <Input
                id="virtual-key-create-name"
                data-testid="virtual-key-create-name"
                className="mt-1"
                placeholder="claude-code-laptop"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                required
              />
            </div>
            <div>
              <Label htmlFor="virtual-key-create-expires">Expires (optional)</Label>
              <Input
                id="virtual-key-create-expires"
                data-testid="virtual-key-create-expires"
                type="date"
                className="mt-1"
                value={newExpires}
                onChange={(e) => setNewExpires(e.target.value)}
              />
              <p className="mt-1 text-xs text-muted">Leave blank for a key that never expires.</p>
            </div>
            <Button type="submit" data-testid="virtual-key-create-submit" disabled={createKey.isPending}>
              {createKey.isPending ? "Creating…" : "Create key"}
            </Button>
          </form>
        </DialogShell>
      )}

      {created && (
        <KeyCreatedDialog token={created.token} keyName={created.name} onClose={() => setCreated(null)} />
      )}

      {grantsFor !== null && (
        <DialogShell
          title={`Grants — ${grantsKey?.name ?? ""}`}
          testId="virtual-key-grants-modal"
          onClose={() => setGrantsFor(null)}
          panelClassName="max-w-3xl"
        >
          {grantsError && (
            <Alert variant="destructive" role="alert" data-testid="virtual-key-grants-error" className="mb-3">
              {grantsError}
            </Alert>
          )}
          {grantsSavedFor === grantsFor && (
            <Alert variant="success" data-testid="virtual-key-grants-saved" className="mb-3">
              Grants saved.
            </Alert>
          )}
          {grantsQuery.isPending ? (
            <LoadingState
              variant="form"
              rows={2}
              data-testid="virtual-key-grants-loading"
              aria-label="Loading stored grants"
            />
          ) : grantsQuery.isError ? (
            <Alert variant="destructive" role="alert" data-testid="virtual-key-grants-load-error">
              Could not load stored grants:{" "}
              {grantsQuery.error instanceof Error ? grantsQuery.error.message : "unknown error"}
            </Alert>
          ) : (
            <GrantsEditor
              key={grantsFor}
              servers={serverOptions}
              vmcps={vmcpOptions}
              initialGroups={grantWireToGroups(grantsQuery.data ?? [])}
              pending={setGrants.isPending}
              onSave={(groups) => void onSaveGrants(grantsFor, groups)}
            />
          )}
        </DialogShell>
      )}

      <AlertDialog
        open={revokeTargetId !== null}
        onOpenChange={(open) => {
          if (!open) setRevokeTargetId(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>Revoke virtual key?</AlertDialogTitle>
            <AlertDialogDescription>
              {revokeKeyName
                ? `“${revokeKeyName}” will stop working immediately. The record stays for audit.`
                : ""}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="virtual-key-revoke-cancel">Cancel</AlertDialogCancel>
            <AlertDialogAction
              data-testid="virtual-key-revoke-confirm"
              disabled={revokeKey.isPending}
              onClick={() => {
                if (revokeTargetId !== null) void onRevoke(revokeTargetId);
              }}
            >
              Confirm revoke
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
