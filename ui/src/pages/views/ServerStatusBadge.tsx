import { Badge } from "@/components/ui/badge";
import { badgeVariant, statusLabel, type BadgeVariant, type ServerStatus } from "../../api/servers";

const VARIANT_MAP: Record<BadgeVariant, "success" | "warning" | "danger" | "gray"> = {
  green: "success",
  yellow: "warning",
  red: "danger",
  gray: "gray",
};

/**
 * Status pill for one upstream server (plan 04 Task 2 roles):
 * connected green, reconnecting/connecting yellow, needs_reauth/failed
 * red, disabled gray. Label carries tools count / attempt / last_error.
 * Renders on the shared Badge primitive; the pill shades are the
 * legacy ones (`bg-emerald-100 text-emerald-800` etc.).
 */
export function ServerStatusBadge({ status }: { status: ServerStatus }) {
  return (
    <Badge variant={VARIANT_MAP[badgeVariant(status)]} data-testid="server-status-badge">
      {statusLabel(status)}
    </Badge>
  );
}
