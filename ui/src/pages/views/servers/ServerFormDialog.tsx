import { useState } from "react";
import type { CatalogEntry, FormState, ServerView } from "../../../api/servers";
import { formFromServer, ServerForm } from "../ServerForm";
import { CatalogBody } from "./CatalogDialog";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";

/**
 * Catalog dialog (`docs/design/specs/servers-catalog.md`): 1040px on
 * desktop, a full-height sheet with no radius on mobile. Picking a card
 * prefills the Create server form and writes nothing; the close button,
 * Escape and the footer Close all leave without creating anything.
 */
export function CatalogDialog({
  catalog,
  onPick,
  onClose,
}: {
  catalog: CatalogEntry[];
  onPick: (entry: CatalogEntry) => void;
  onClose: () => void;
}) {
  return (
    <DialogShell
      title="Catalogs"
      testId="catalog-modal"
      onClose={onClose}
      panelClassName="flex h-[100dvh] w-full max-w-none flex-col gap-4 rounded-none border-x-0 p-4 sm:h-[min(86vh,860px)] sm:max-w-[1040px] sm:rounded-2xl sm:border-x sm:p-0"
      headerClassName="px-0 pt-0 sm:px-6 sm:pt-[22px] sm:pb-3.5"
    >
      <div className="flex flex-col gap-4 sm:min-h-0 sm:flex-1 sm:px-6 sm:pb-0">
        <p className="text-[13px]/[18px] text-muted sm:mt-1">
          Pick a known platform and the Create server form opens with its endpoint, transport and
          auth filled in.
        </p>
        <CatalogBody
          catalog={catalog}
          onAdd={onPick}
          className="sm:min-h-0 sm:flex-1"
        />
      </div>
      <div className="flex justify-end border-t border-white/10 pt-4 sm:px-6 sm:py-3.5">
        <Button type="button" variant="outline" onClick={onClose} data-testid="catalog-close">
          Close
        </Button>
      </div>
    </DialogShell>
  );
}

/**
 * The Create server / Edit server dialog: 560px, 16px radius, `#0A0A0A`,
 * 1px hairline, the spec's 32px shadow. The Icon / Name / Slug row keeps
 * the HTTP form inside 900px.
 */
export function ServerFormDialog({
  mode,
  pending,
  error,
  slugError,
  iconError,
  endpointBase,
  onSubmit,
  onClose,
}: {
  mode: { kind: "create"; initial: FormState } | { kind: "edit"; server: ServerView };
  pending: boolean;
  error: string | null;
  slugError: string | null;
  iconError: string | null;
  endpointBase: string | null;
  onSubmit: (form: FormState) => void;
  onClose: () => void;
}) {
  const [dirty, setDirty] = useState(false);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const editing = mode.kind === "edit";
  const initial = editing ? formFromServer(mode.server).form : mode.initial;
  const existing = editing ? formFromServer(mode.server).existing : undefined;

  function requestClose() {
    // Discard confirmation only when something was typed into a create
    // form; an edit's blank-secret "keep" semantics make dirtiness
    // ambiguous, so closing an edit never asks.
    if (!editing && dirty) {
      setConfirmDiscard(true);
      return;
    }
    onClose();
  }

  return (
    <DialogShell
      title={editing ? `Edit ${mode.server.name}` : "Create server"}
      testId="server-form-modal"
      onClose={requestClose}
      panelClassName="flex max-h-[calc(100dvh-32px)] w-full max-w-[560px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
      headerClassName="shrink-0 px-6 pt-[22px] pb-3.5"
    >
      {/* The body scrolls, the header and the form's sticky footer do not
          (spec → Sizes: "the footer stays pinned"). */}
      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-6">
        <p className="-mt-1 text-[13px]/[18px] text-muted">
          {editing
            ? "Secrets stay stored unless you type a replacement."
            : "Any MCP server the gateway can reach: an HTTP or SSE endpoint, or a command it runs."}
        </p>
        {confirmDiscard && (
          <div className="flex items-center justify-between gap-3 rounded-md border border-line bg-glass px-3 py-2">
            <p className="text-xs text-muted">Discard what you typed?</p>
            <div className="flex gap-2">
              <Button type="button" variant="outline" size="sm" onClick={() => setConfirmDiscard(false)}>
                Keep editing
              </Button>
              <Button
                type="button"
                variant="destructive"
                size="sm"
                data-testid="server-form-discard"
                onClick={onClose}
              >
                Discard
              </Button>
            </div>
          </div>
        )}
        {error !== null && (
          <p
            className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive"
            role="alert"
            data-testid="server-form-error"
          >
            {error}
          </p>
        )}
        <div>
          {editing ? (
            <ServerForm
              key={mode.server.id}
              initial={initial}
              existing={existing}
              submitLabel="Save changes"
              pending={pending}
              onSubmit={onSubmit}
              onCancel={requestClose}
              slugError={slugError}
            />
          ) : (
            <ServerForm
              initial={initial}
              submitLabel="Create server"
              pending={pending}
              onSubmit={onSubmit}
              onCancel={requestClose}
              slugError={slugError}
              endpointBase={endpointBase}
              onDirtyChange={setDirty}
            />
          )}
        </div>
        {iconError !== null && (
          <p className="text-[11px] text-destructive" role="alert" data-testid="server-form-icon-error">
            {iconError}
          </p>
        )}
      </div>
    </DialogShell>
  );
}
