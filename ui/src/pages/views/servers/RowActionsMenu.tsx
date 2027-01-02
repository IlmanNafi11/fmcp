import { MoreHorizontal } from "lucide-react";
import type { ServerView } from "../../../api/servers";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";

/**
 * One row's action menu (`docs/design/components.md` → Dropdown Menu):
 * Edit, Accounts, enable/disable, Test connection, Tools — rule — Authorize,
 * Disconnect account — rule — Delete server. Both rules keep their
 * positions even when a whole group is hidden, so Delete stays fenced off
 * as the destructive action. `align="end"` gives the spec's right-edge
 * alignment under the 32px trigger, and Radix flips the menu upward when
 * the row is near the viewport bottom.
 *
 * The trigger keeps the legacy `server-actions-<id>` test id and the
 * "Actions for <name>" accessible name.
 */
export function RowActionsMenu({
  server,
  toolCount,
  capabilities,
  pending,
  onEdit,
  onAccounts,
  onToggleEnabled,
  onTest,
  onTools,
  onAuthorize,
  onDisconnect,
  onDelete,
}: {
  server: ServerView;
  toolCount: number | undefined;
  capabilities: { tools: boolean; authorize: boolean; disconnect: boolean };
  pending: boolean;
  onEdit: () => void;
  onAccounts: () => void;
  onToggleEnabled: () => void;
  onTest: () => void;
  onTools: () => void;
  onAuthorize: () => void;
  onDisconnect: () => void;
  onDelete: () => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          data-testid={`server-actions-${server.id}`}
          aria-label={`Actions for ${server.name}`}
          aria-haspopup="menu"
          title={`Actions for ${server.name}`}
          className="inline-flex size-8 items-center justify-center rounded-lg border border-transparent text-muted transition-colors hover:bg-glass-strong hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-surface data-[state=open]:border-white/10 data-[state=open]:bg-glass-strong data-[state=open]:text-ink"
        >
          <MoreHorizontal className="size-4" aria-hidden="true" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" sideOffset={8} className="w-[212px]">
        <DropdownMenuItem data-testid="server-edit" onSelect={onEdit}>
          Edit
        </DropdownMenuItem>
        <DropdownMenuItem data-testid="server-accounts" onSelect={onAccounts}>
          Accounts
        </DropdownMenuItem>
        <DropdownMenuItem
          data-testid="server-toggle-enabled"
          disabled={pending}
          onSelect={onToggleEnabled}
        >
          {server.enabled ? "Disable server" : "Enable server"}
        </DropdownMenuItem>
        <DropdownMenuItem data-testid="server-test" disabled={pending} onSelect={onTest}>
          Test connection
        </DropdownMenuItem>
        {capabilities.tools ? (
          <DropdownMenuItem data-testid="server-tools" onSelect={onTools}>
            Tools
            {toolCount !== undefined && toolCount > 0 ? (
              <span className="ml-auto font-mono text-[11px] text-faint">{toolCount}</span>
            ) : null}
          </DropdownMenuItem>
        ) : null}

        <DropdownMenuSeparator />

        {capabilities.authorize ? (
          <DropdownMenuItem data-testid="server-authorize" onSelect={onAuthorize}>
            Authorize
          </DropdownMenuItem>
        ) : null}
        {capabilities.disconnect ? (
          <DropdownMenuItem data-testid="server-disconnect" onSelect={onDisconnect}>
            Disconnect account
          </DropdownMenuItem>
        ) : null}

        <DropdownMenuSeparator />

        <DropdownMenuItem
          data-testid="server-delete"
          className={cn(
            "text-destructive [&_svg]:text-destructive",
            "focus:bg-destructive/10 focus:text-destructive",
          )}
          onSelect={onDelete}
        >
          Delete server
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
