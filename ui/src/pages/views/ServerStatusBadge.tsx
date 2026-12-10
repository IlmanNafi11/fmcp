import { badgeVariant, statusLabel, type BadgeVariant, type ServerStatus } from "../../api/servers";

const VARIANT_CLASSES: Record<BadgeVariant, string> = {
  green: "bg-emerald-100 text-emerald-800",
  yellow: "bg-amber-100 text-amber-800",
  red: "bg-red-100 text-red-800",
  gray: "bg-gray-100 text-gray-700",
};

/**
 * Status pill for one upstream server (plan 04 Task 2 roles):
 * connected green, reconnecting/connecting yellow, needs_reauth/failed
 * red, disabled gray. Label carries tools count / attempt / last_error.
 */
export function ServerStatusBadge({ status }: { status: ServerStatus }) {
  return (
    <span
      data-testid="server-status-badge"
      className={`inline-block rounded-full px-2 py-0.5 text-xs font-medium ${VARIANT_CLASSES[badgeVariant(status)]}`}
    >
      {statusLabel(status)}
    </span>
  );
}
