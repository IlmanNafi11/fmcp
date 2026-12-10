import { useState } from "react";

/**
 * One-time token reveal (plan 04 Task 3, review focus 1).
 *
 * The plaintext token exists only in the create response; this dialog
 * is the single place it is ever rendered. Copy button + the
 * "You won't see this again" warning are the acceptance surface:
 * closing (or reloading) destroys the only copy — there is no
 * endpoint to view the token again.
 */
export function KeyCreatedDialog({
  token,
  keyName,
  onClose,
}: {
  token: string;
  keyName: string;
  onClose: () => void;
}) {
  const [copied, setCopied] = useState(false);

  async function copy() {
    try {
      await navigator.clipboard.writeText(token);
      setCopied(true);
    } catch {
      // Clipboard API unavailable (permissions/insecure context): the
      // token stays visible for manual copy; do not claim success.
      setCopied(false);
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-black/40 p-4"
      data-testid="key-created-dialog"
      onClick={onClose}
    >
      <div
        role="dialog"
        aria-label="Virtual key created"
        className="w-full max-w-lg rounded-lg bg-white p-6 shadow-xl"
        onClick={(e) => e.stopPropagation()}
      >
        <h2 className="text-lg font-semibold">Virtual key created</h2>
        <p className="mt-1 text-sm text-muted">
          Key <span className="font-medium text-ink">{keyName}</span> is ready. Copy the token now
          and store it somewhere safe.
        </p>

        <p
          data-testid="key-created-warning"
          role="alert"
          className="mt-3 rounded-md bg-amber-50 px-3 py-2 text-sm text-amber-800"
        >
          You won&apos;t see this again — this is the only time the full token is shown.
        </p>

        <div className="mt-3 flex items-start gap-2">
          <code
            data-testid="key-created-token"
            className="min-w-0 flex-1 break-all rounded-md bg-black/5 px-3 py-2 font-mono text-sm"
          >
            {token}
          </code>
          <button
            type="button"
            data-testid="key-created-copy"
            className="shrink-0 rounded-md border border-line px-3 py-1.5 text-sm hover:bg-black/5"
            onClick={() => void copy()}
          >
            {copied ? "Copied" : "Copy"}
          </button>
        </div>

        <div className="mt-4 flex justify-end">
          <button
            type="button"
            data-testid="key-created-close"
            className="rounded-md bg-accent px-3 py-1.5 text-sm font-medium text-white"
            onClick={onClose}
          >
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
