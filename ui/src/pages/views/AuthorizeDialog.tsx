import { useState } from "react";
import { useCompleteOAuth } from "../../api/servers";
import { copyLabel } from "@/lib/clipboard";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { DialogShell } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

/**
 * Whether the provider sign-in URL carries a loopback `redirect_uri`, i.e.
 * the flow will end on a URL the browser can only open when FMCP runs on
 * the same machine (RFC 8252 §7.3). Read from the URL itself: the server
 * decides the redirect per provider, so the dialog must not assume.
 */
export function isLoopbackCallback(authorizeUrl: string | undefined): boolean {
  if (!authorizeUrl) return false;
  let redirect: string | null = null;
  try {
    redirect = new URL(authorizeUrl).searchParams.get("redirect_uri");
  } catch {
    return false;
  }
  if (!redirect) return false;
  try {
    const host = new URL(redirect).hostname;
    return host === "127.0.0.1" || host === "::1" || host === "localhost";
  } catch {
    return false;
  }
}

/**
 * OAuth2 authorization dialog (appears after `POST .../oauth/authorize`
 * succeeds, instead of navigating the current tab away): the sign-in
 * page opens in a new tab so this tab keeps the paste field, the
 * global callback URL is copyable for manual provider registration,
 * and the pasted redirect URL completes the flow through the same
 * server path as the GET callback (`POST /api/oauth/complete`).
 * After a successful paste the parent invalidates the servers query
 * and shows the `servers-reauth-ok` confirmation; a failure keeps
 * the dialog open with the server's safe message inline.
 *
 * When authorize itself failed (e.g. the provider refused DCR and no
 * manual client is stored), `authorizeUrl` is absent and
 * `authorizeError` carries the actionable message, with an
 * open-settings action instead of a dead end.
 */
export function AuthorizeDialog({
  serverName,
  authorizeUrl,
  authorizeError,
  callbackUrl,
  onClose,
  onComplete,
  onOpenSettings,
}: {
  serverName: string;
  authorizeUrl?: string;
  authorizeError?: string;
  /**
   * Global callback URL, when `/api/me` has loaded. Absent while the
   * me query is pending/failed: the dialog still renders (paste works
   * without it) and only the callback block is suppressed.
   */
  callbackUrl?: string;
  onClose: () => void;
  onComplete: () => void;
  onOpenSettings?: () => void;
}) {
  const completeOAuth = useCompleteOAuth();
  const [pastedUrl, setPastedUrl] = useState("");
  const [pasteError, setPasteError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  async function copyCallback(): Promise<void> {
    if (!callbackUrl) return;
    try {
      await navigator.clipboard.writeText(callbackUrl);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }

  async function submitPaste(): Promise<void> {
    setPasteError(null);
    try {
      await completeOAuth.mutateAsync(pastedUrl.trim());
      onComplete();
    } catch (err) {
      setPasteError(err instanceof Error ? err.message : "Could not complete authorization.");
    }
  }

  return (
    <DialogShell
      title={`Authorize ${serverName}`}
      testId="servers-authorize-dialog"
      onClose={onClose}
    >
      <div className="space-y-4">
        {authorizeError ? (
          <Alert variant="destructive" role="alert" data-testid="servers-authorize-error">
            {authorizeError}
          </Alert>
        ) : (
          <>
            <p className="text-sm text-muted">
              Sign in at the provider, then return here. If the redirect cannot reach this
              browser, paste the full redirect URL from the address bar below.
            </p>
            {isLoopbackCallback(authorizeUrl) && (
              // Providers such as Canva only authorize a loopback redirect
              // for registered clients. On a hosted deployment the browser
              // cannot connect back to 127.0.0.1, so the sign-in tab ends
              // on a "can't be reached" page — expected, not a failure: the
              // address bar still holds the code, and that is what gets
              // pasted here.
              <Alert data-testid="servers-authorize-loopback-hint">
                This provider only accepts a loopback redirect. After signing in, the sign-in
                tab may fail to load <code>127.0.0.1</code>; that is expected. Copy that
                address from the tab and paste it below.
              </Alert>
            )}
            <div>
              <a
                data-testid="servers-authorize-open"
                href={authorizeUrl}
                target="_blank"
                rel="noopener noreferrer"
                className="font-medium text-accent underline underline-offset-4"
              >
                Open sign-in page
              </a>
            </div>
            <form
              className="space-y-2"
              onSubmit={(e) => {
                e.preventDefault();
                void submitPaste();
              }}
            >
              <Label className="block">
                Paste the redirect URL
                <div className="mt-1">
                  {/* type="text", not "url": the server also accepts a
                      bare query string, which native URL validation
                      would reject before submit ever fires. */}
                  <Input
                    data-testid="servers-authorize-paste-url"
                    type="text"
                    inputMode="url"
                    placeholder="…/api/oauth/callback?code=…&state=…"
                    value={pastedUrl}
                    onChange={(e) => setPastedUrl(e.target.value)}
                    required
                  />
                </div>
              </Label>
              {pasteError && (
                <Alert variant="destructive" role="alert" data-testid="servers-authorize-paste-error">
                  {pasteError}
                </Alert>
              )}
              <Button
                type="submit"
                data-testid="servers-authorize-paste-submit"
                disabled={completeOAuth.isPending}
              >
                {completeOAuth.isPending ? "Completing…" : "Complete authorization"}
              </Button>
            </form>
          </>
        )}

        {callbackUrl && (
        <div className="space-y-1">
          <p className="text-xs font-medium text-muted">Callback URL (register with the provider if manual setup is needed)</p>
          <div className="flex items-center gap-2">
            <code
              data-testid="servers-authorize-callback-url"
              className="break-all rounded-md bg-black/5 px-2 py-1.5 font-mono text-xs"
            >
              {callbackUrl}
            </code>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="servers-authorize-copy-callback"
              onClick={() => void copyCallback()}
            >
              {copyLabel(copied)}
            </Button>
          </div>
        </div>
        )}

        <div className="flex gap-2">
          {authorizeError && onOpenSettings && (
            <Button
              type="button"
              data-testid="servers-authorize-open-settings"
              onClick={onOpenSettings}
            >
              Open server settings
            </Button>
          )}
          <Button
            type="button"
            variant="outline"
            data-testid="servers-authorize-cancel"
            onClick={onClose}
          >
            Cancel
          </Button>
        </div>
      </div>
    </DialogShell>
  );
}
