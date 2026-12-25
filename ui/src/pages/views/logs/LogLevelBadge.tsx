import type { EventLevel } from "../../../api/events";
import { cn } from "@/lib/utils";

const LEVEL_STYLES: Record<EventLevel, string> = {
  error: "border-destructive/[0.28] bg-destructive/10 text-destructive",
  warn: "border-warning/[0.28] bg-warning/10 text-warning",
  info: "border-muted/[0.28] bg-muted/10 text-muted",
  debug: "border-faint/[0.28] bg-faint/10 text-faint",
};

const LEVEL_DOTS: Record<EventLevel, string> = {
  error: "bg-destructive",
  warn: "bg-warning",
  info: "bg-muted",
  debug: "bg-faint",
};

const LEVEL_LABELS: Record<EventLevel, string> = {
  error: "Error",
  warn: "Warn",
  info: "Info",
  debug: "Debug",
};

/**
 * Log Level Badge (`design-project/docs/design/specs/logs.md`,
 * `components.md` → Log Level Badge): 20px pill with a 5px dot and the
 * uppercase level word (word hidden below 640px, dot + `aria-label` keep
 * the level in the accessible name). Colours are tinted at 0.10 with a
 * 0.28 border per level.
 */
export function LogLevelBadge({
  level,
  className,
}: {
  level: EventLevel;
  className?: string;
}) {
  const label = LEVEL_LABELS[level];
  return (
    <span
      data-testid="log-row-level"
      data-level={level}
      aria-label={label}
      title={label}
      className={cn(
        "inline-flex h-5 items-center gap-1 rounded-[5px] border px-1.5 text-[10px]/[14px] font-semibold tracking-[0.04em]",
        LEVEL_STYLES[level],
        className,
      )}
    >
      <span
        aria-hidden="true"
        className={cn("size-[5px] shrink-0 rounded-full", LEVEL_DOTS[level])}
      />
      <span className="hidden uppercase sm:inline" aria-hidden="true">
        {level.toUpperCase()}
      </span>
    </span>
  );
}

export const LOG_LEVEL_LABELS = LEVEL_LABELS;
export const LOG_LEVEL_STYLES = LEVEL_STYLES;
