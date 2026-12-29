import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Copy } from "lucide-react";
import type { CreatedKey } from "../../../api/virtual";
import { copyLabel, copyText } from "../../../lib/clipboard";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";

/**
 * One-time token reveal (`design-project/docs/design/specs/
 * virtual-keys.md` → Created surface): 540px. The plaintext token exists
 * only in the create/rotate response and is rendered only here (ADR-008).
 * Escape and the scrim are blocked until Copy has been pressed once, so a
 * key cannot be dismissed uncopied; `Close` only dismisses, `Copy and
 * close` copies then dismisses; the copy result is announced politely
 * (`Key copied` / `Copy failed`) and the label flips for 2 s.
 */

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** `12 Mar 2027` in UTC (the table and dialog share this format). */
export function createdExpiryText(expiresAt: string | null): string {
  if (expiresAt === null) return "never expires";
  const date = new Date(expiresAt);
  if (Number.isNaN(date.getTime())) return `expires ${expiresAt}`;
  return `expires ${date.getUTCDate()} ${MONTHS[date.getUTCMonth()]} ${date.getUTCFullYear()}`;
}

/** `<name> · expires <date> · <n> servers · <n> virtual MCPs`. */
export function createdMeta(created: CreatedKey): string {
  const servers = created.grants_summary.server_ids.length;
  const vmcps = created.grants_summary.vmcp_ids.length;
  return [
    created.name,
    createdExpiryText(created.expires_at),
    `${servers} ${servers === 1 ? "server" : "servers"}`,
    `${vmcps} virtual ${vmcps === 1 ? "MCP" : "MCPs"}`,
  ].join(" · ");
}

type CopyStatus = "copied" | "failed";

export function KeyCreatedDialog({
  created,
  onClose,
}: {
  created: CreatedKey;
  onClose: () => void;
}) {
  const [status, setStatus] = useState<CopyStatus | null>(null);
  const [pressed, setPressed] = useState(false);
  const pressRef = useRef(false);
  const copyRef = useRef<HTMLButtonElement | null>(null);
  const tokenRef = useRef<HTMLElement | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(() => {
    copyRef.current?.focus();
    tokenRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || pressRef.current) return;
      event.preventDefault();
      event.stopPropagation();
    };
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      clearTimeout(timerRef.current);
    };
  }, []);

  /** Block scrim/Escape dismissal until Copy was pressed at least once. */
  const requestClose = useCallback(() => {
    if (!pressRef.current) return;
    onClose();
  }, [onClose]);

  async function copy(): Promise<void> {
    pressRef.current = true;
    setPressed(true);
    const ok = await copyText(created.token);
    setStatus(ok ? "copied" : "failed");
    clearTimeout(timerRef.current);
    timerRef.current = setTimeout(() => setStatus(null), 2000);
  }

  async function copyAndClose(): Promise<void> {
    pressRef.current = true;
    setPressed(true);
    const ok = await copyText(created.token);
    setStatus(ok ? "copied" : "failed");
    onClose();
  }

  const label =
    status === "copied" ? copyLabel(true) : status === "failed" ? "Copy failed" : copyLabel(false);

  return (
    <DialogShell
      title="Virtual key created"
      subtitle={
        <p className="-mt-0.5 text-[13px]/[18px] text-muted">
          Store it somewhere safe before closing this dialog.
        </p>
      }
      testId="key-created-modal"
      onClose={requestClose}
      titleClassName="leading-[24px] tracking-[-0.2px]"
      panelClassName="flex max-h-[calc(100dvh-32px)] w-full max-w-[540px] flex-col gap-0 overflow-hidden rounded-2xl border-white/10 bg-elevated p-0"
      headerClassName="shrink-0 px-6 pt-[22px] pb-4"
      dismissOnOutsideClick={pressed}
    >
      <div
        data-testid="key-created-dialog"
        aria-label="Virtual key created"
        className="flex min-h-0 flex-1 flex-col"
      >
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-6 pb-5 pt-0.5">
          <p className="flex items-center gap-2 text-[13px]/[18px] text-label">
            <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-success" />
            Key created. This is the only time it is shown.
          </p>

          <div className="overflow-hidden rounded-[10px] border border-white/10 bg-glass">
            <div className="flex items-center gap-2.5 p-3">
              <code
                ref={tokenRef}
                tabIndex={-1}
                data-testid="key-created-token"
                className="min-w-0 flex-1 break-all font-mono text-[13px]/[18px] text-ink"
              >
                {created.token}
              </code>
              <button
                ref={copyRef}
                type="button"
                data-testid="key-created-copy"
                onClick={() => void copy()}
                className="inline-flex h-7 shrink-0 items-center gap-1.5 rounded-[7px] border border-white/10 bg-glass-strong px-2.5 text-[11px]/[16px] font-medium text-label hover:bg-white/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Copy className="size-[11px]" aria-hidden="true" />
                {label}
              </button>
            </div>
            <p
              data-testid="key-created-meta"
              className="border-t border-white/[0.07] bg-white/[0.015] px-3 py-2 text-[11px]/[16px] text-faint"
            >
              {createdMeta(created)}
            </p>
          </div>

          <div
            role="note"
            data-testid="key-created-warning"
            className="flex items-start gap-[9px] rounded-[9px] border border-[rgba(245,181,68,0.22)] bg-[rgba(245,181,68,0.07)] px-3 py-2.5"
          >
            <AlertTriangle
              className="mt-px size-3.5 shrink-0 text-[#F5B544]"
              aria-hidden="true"
            />
            <div className="flex flex-col gap-0.5">
              <p className="text-xs/[16px] font-semibold text-[#F5B544]">
                You cannot see this key again
              </p>
              <p className="text-[11px]/[16px] text-[#C9B48F]">
                The gateway stores only a hash. If you lose it, revoke this key and create a new
                one — there is no recovery.
              </p>
            </div>
          </div>

          <div className="flex flex-col gap-1.5">
            <p className="text-[11px]/[16px] font-medium text-muted">Where the key goes</p>
            <p
              data-testid="key-created-snippet"
              className="overflow-x-auto whitespace-pre rounded-[8px] border border-white/[0.06] bg-white/[0.02] px-2.5 py-[9px] font-mono text-[11px]/[16px] text-muted"
            >
              {'--header "Authorization: Bearer $FMCP_KEY"'}
            </p>
          </div>

          <p role="status" aria-live="polite" className="sr-only" data-testid="key-created-live">
            {status === "copied" ? "Key copied" : status === "failed" ? "Copy failed" : ""}
          </p>
        </div>

        <div className="flex shrink-0 items-center justify-end gap-3 border-t border-white/[0.08] px-6 py-3.5">
          <Button
            type="button"
            variant="ghost"
            data-testid="key-created-close"
            onClick={onClose}
            className="text-[12px]/[16px] font-medium"
          >
            Close
          </Button>
          <Button
            type="button"
            data-testid="key-created-copy-close"
            onClick={() => void copyAndClose()}
            className="text-[12px]/[16px] font-semibold"
          >
            Copy and close
          </Button>
        </div>
      </div>
    </DialogShell>
  );
}
