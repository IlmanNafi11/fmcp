import { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import type { DashboardConfig } from "../../../lib/connect";
import { copyText } from "../../../lib/clipboard";
import { cn } from "@/lib/utils";

type CopyState = "idle" | "copied" | "failed";

/**
 * One Dashboard Connect config block (`specs/dashboard.md` → Connect panel):
 * a 26px header row (client 13px 500, path 11px mono, right a 26px Copy
 * button) over a `pre/code` surface that fills the block. Copy writes the
 * exact displayed string through the shared clipboard helper and announces
 * the result in a polite live region.
 */
export function ConfigBlock({ config }: { config: DashboardConfig }) {
  const [state, setState] = useState<CopyState>("idle");
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => {
    return () => clearTimeout(timer.current);
  }, []);

  async function onCopy() {
    const ok = await copyText(config.code);
    setState(ok ? "copied" : "failed");
    clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setState("idle"), 1500);
  }

  const announcement =
    state === "copied"
      ? `${config.client} config copied`
      : state === "failed"
        ? `Could not copy ${config.client} config`
        : "";

  return (
    <div
      data-testid={`dashboard-config-${config.id}`}
      data-language={config.language}
      className="flex min-h-0 min-w-0 flex-col gap-2 rounded-[10px] border border-white/[0.06] bg-white/[0.015] p-2.5 md:gap-2.5 md:p-3.5"
    >
      <div className="flex h-[26px] shrink-0 items-center justify-between gap-2">
        <div className="flex min-w-0 items-baseline gap-2">
          <h3 className="shrink-0 text-[13px]/[18px] font-medium text-ink">{config.client}</h3>
          <span
            className="truncate font-mono text-[10px]/[16px] text-faint md:text-[11px]/[16px]"
            title={config.path}
          >
            {config.path}
          </span>
        </div>
        <button
          type="button"
          data-testid={`dashboard-config-${config.id}-copy`}
          aria-label={`Copy ${config.client} config`}
          onClick={() => void onCopy()}
          className={cn(
            "inline-flex h-[26px] w-[88px] shrink-0 items-center justify-center gap-1.5 rounded-md border border-line bg-glass text-[11px]/[16px] font-medium transition-colors hover:bg-glass-strong focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
            state === "copied" ? "text-ink" : state === "failed" ? "text-destructive" : "text-muted",
          )}
        >
          {state === "copied" ? (
            <Check className="size-3 shrink-0" aria-hidden="true" />
          ) : (
            <Copy className="size-3 shrink-0" aria-hidden="true" />
          )}
          <span>
            {state === "copied" ? "Copied" : state === "failed" ? "Copy failed" : "Copy"}
          </span>
        </button>
      </div>

      <pre className="min-h-0 min-w-0 flex-1 overflow-hidden rounded-lg border border-white/[0.05] bg-glass p-2 font-mono text-[8.5px]/[14px] text-label md:p-2.5 md:text-[11px]/[16px]">
        <code
          data-testid={`dashboard-config-${config.id}-code`}
          className="block whitespace-pre"
        >
          {config.code}
        </code>
      </pre>

      <span
        className="sr-only"
        role="status"
        aria-live="polite"
        data-testid={`dashboard-config-${config.id}-status`}
      >
        {announcement}
      </span>
    </div>
  );
}
