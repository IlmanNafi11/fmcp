import { MoreHorizontal, Pencil, RotateCw, ShieldCheck, Trash2 } from "lucide-react";
import type { VirtualKeyView } from "../../../api/virtual";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";

/**
 * Virtual Key row menu (`design-project/docs/design/specs/virtual-keys.md`,
 * `components.md` → Virtual Key Actions Menu): 212px wide, 32px items with a
 * leading 14px glyph. Visibility follows the key's server-computed status:
 * View grants and Edit always, Rotate only on an Active key, Revoke on every
 * non-revoked key (the rule rides with Revoke). Revoked rows drop Revoke and
 * the rule; Expired rows drop Rotate and keep Revoke (constraints.md records
 * the deviation from the revoked artboard). Rotate is named for its row so a
 * screen reader hears the target before the action.
 */
export function ActionsMenu({
  row,
  pending,
  onViewGrants,
  onRotate,
  onEdit,
  onRevoke,
}: {
  row: VirtualKeyView;
  pending: boolean;
  onViewGrants: () => void;
  onRotate: () => void;
  onEdit: () => void;
  onRevoke: () => void;
}) {
  const canRotate = row.status === "active";
  const canRevoke = row.status !== "revoked";
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          data-testid={`virtual-key-actions-${row.id}`}
          aria-label={`Actions for ${row.name}`}
          aria-haspopup="menu"
          title={`Actions for ${row.name}`}
          className="inline-flex size-8 items-center justify-center rounded-lg border border-transparent text-muted transition-colors hover:bg-glass-strong hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-surface data-[state=open]:border-white/10 data-[state=open]:bg-glass-strong data-[state=open]:text-ink"
        >
          <MoreHorizontal className="size-4" aria-hidden="true" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" sideOffset={8} className="w-[212px]">
        <DropdownMenuItem data-testid="virtual-key-grants" onSelect={onViewGrants}>
          <ShieldCheck aria-hidden="true" />
          View grants
        </DropdownMenuItem>
        {canRotate ? (
          <DropdownMenuItem data-testid="virtual-key-rotate" disabled={pending} onSelect={onRotate}>
            <RotateCw aria-hidden="true" />
            Rotate {row.name} key
          </DropdownMenuItem>
        ) : null}
        <DropdownMenuItem data-testid="virtual-key-edit" onSelect={onEdit}>
          <Pencil aria-hidden="true" />
          Edit
        </DropdownMenuItem>
        {canRevoke ? (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuItem
              data-testid="virtual-key-revoke"
              disabled={pending}
              className={cn(
                "text-destructive [&_svg]:text-destructive",
                "focus:bg-destructive/10 focus:text-destructive",
              )}
              onSelect={onRevoke}
            >
              <Trash2 aria-hidden="true" />
              Revoke
            </DropdownMenuItem>
          </>
        ) : null}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
