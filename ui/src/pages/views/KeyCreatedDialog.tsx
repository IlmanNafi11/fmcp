import { useState } from "react";
import { copyLabel } from "../../lib/clipboard";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

/**
 * One-time token reveal (plan 04 Task 3, review focus 1).
 *
 * The plaintext token exists only in the create response; this dialog
 * is the single place it is ever rendered. Copy button + the
 * "You won't see this again" warning are the acceptance surface:
 * closing (or reloading) destroys the only copy — there is no
 * endpoint to view the token again. On clipboard failure the token
 * stays visible for manual copy and the button never claims success.
 * The outer testids (`key-created-dialog`, `key-created-warning`,
 * `key-created-token`, `key-created-copy`, `key-created-close`) are
 * preserved from the hand-rolled version.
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
      setCopied(false);
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent data-testid="key-created-dialog" aria-label="Virtual key created">
        <DialogHeader>
          <DialogTitle>Virtual key created</DialogTitle>
          <DialogDescription>
            Key <span className="font-medium text-ink">{keyName}</span> is ready. Copy the token
            now and store it somewhere safe.
          </DialogDescription>
        </DialogHeader>

        <p
          data-testid="key-created-warning"
          role="alert"
          className="rounded-md bg-amber-50 px-3 py-2 text-sm text-amber-800"
        >
          You won&apos;t see this again — this is the only time the full token is shown.
        </p>

        <div className="flex items-start gap-2">
          <code
            data-testid="key-created-token"
            className="min-w-0 flex-1 break-all rounded-md bg-black/5 px-3 py-2 font-mono text-sm"
          >
            {token}
          </code>
          <Button
            type="button"
            variant="outline"
            data-testid="key-created-copy"
            className="shrink-0"
            onClick={() => void copy()}
          >
            {copyLabel(copied)}
          </Button>
        </div>

        <DialogFooter>
          <Button type="button" data-testid="key-created-close" onClick={onClose}>
            Done
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
