import { Eye, Pencil, Power, Trash2 } from "lucide-react";
import type { VmcpView } from "../../../api/virtual";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { MoreHorizontal } from "lucide-react";
import { cn } from "@/lib/utils";

/**
 * Virtual MCP row menu (`docs/design/specs/virtual-mcp.md` → Actions menu,
 * `components.md` → Virtual MCP Actions Menu): 212px wide, 4px padding, 32px
 * items with a leading 14px glyph, one rule above the destructive Delete.
 * The toggle is never hidden or disabled: a disabled endpoint offers
 * `Enable <name>` in the same slot as `Disable <name>`.
 *
 * The trigger keeps the pressed fill and `0.10` border while the menu is
 * open, so the row does not reflow, and is named for its row.
 */
export function ActionsMenu({
  vmcp,
  pending,
  onUpdate,
  onView,
  onToggleEnabled,
  onDelete,
}: {
  vmcp: VmcpView;
  pending: boolean;
  onUpdate: () => void;
  onView: () => void;
  onToggleEnabled: () => void;
  onDelete: () => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          data-testid={`vmcp-actions-${vmcp.id}`}
          aria-label={`Actions for ${vmcp.name}`}
          aria-haspopup="menu"
          title={`Actions for ${vmcp.name}`}
          className="inline-flex size-8 items-center justify-center rounded-lg border border-transparent text-muted transition-colors hover:bg-glass-strong hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-surface data-[state=open]:border-white/10 data-[state=open]:bg-glass-strong data-[state=open]:text-ink"
        >
          <MoreHorizontal className="size-4" aria-hidden="true" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" sideOffset={8} className="w-[212px]">
        <DropdownMenuItem data-testid="vmcp-edit" onSelect={onUpdate}>
          <Pencil aria-hidden="true" />
          Update
        </DropdownMenuItem>
        <DropdownMenuItem data-testid="vmcp-view" onSelect={onView}>
          <Eye aria-hidden="true" />
          View
        </DropdownMenuItem>
        <DropdownMenuItem
          data-testid="vmcp-toggle-enabled"
          disabled={pending}
          onSelect={onToggleEnabled}
        >
          <Power aria-hidden="true" />
          {vmcp.enabled ? `Disable ${vmcp.name}` : `Enable ${vmcp.name}`}
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem
          data-testid="vmcp-delete"
          className={cn(
            "text-destructive [&_svg]:text-destructive",
            "focus:bg-destructive/10 focus:text-destructive",
          )}
          onSelect={onDelete}
        >
          <Trash2 aria-hidden="true" />
          Delete
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
