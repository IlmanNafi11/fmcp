import { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { copyText } from "../../../lib/clipboard";
import { cn } from "@/lib/utils";

/**
 * Copy the gateway endpoint of one server. Geometry from the specs: 24×24
 * on a table row (radius 6, quiet fill, hairline), 28×28 on a mobile card.
 * The glyph swaps to a check for 1600ms and the result is announced in a
 * polite live region, not by colour alone; a failed copy says so instead
 * of pretending. The button keeps a 44px hit box without moving the glyph.
 */
export function CopyEndpointButton({
  endpoint,
  name,
  size = 24,
}: {
  endpoint: string;
  name: string;
  size?: 24 | 28;
}) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  const timer = useRef<number | undefined>(undefined);

  useEffect(() => {
    return () => clearTimeout(timer.current);
  }, []);

  async function onCopy() {
    const ok = await copyText(endpoint);
    setState(ok ? "copied" : "failed");
    clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setState("idle"), 1600);
  }

  return (
    <span className="relative inline-flex shrink-0 items-center justify-center">
      <button
        type="button"
        onClick={() => void onCopy()}
        data-testid="server-copy-base-url"
        aria-label={`Copy ${name} base URL`}
        title={state === "failed" ? "Copy failed" : `Copy ${endpoint}`}
        className={cn(
          "inline-flex items-center justify-center rounded-md border border-line bg-glass text-muted transition-colors hover:bg-glass-strong hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-surface",
          state === "failed" && "text-destructive",
        )}
        style={{ width: size, height: size }}
      >
        {state === "copied" ? (
          <Check className="size-3" aria-hidden="true" />
        ) : (
          <Copy className="size-3" aria-hidden="true" />
        )}
      </button>
      {/* 44px touch target: grows the hit area, not the glyph. */}
      <span className="absolute inset-0 m-auto size-11" aria-hidden="true" />
      <span className="sr-only" role="status" aria-live="polite">
        {state === "copied"
          ? `${name} base URL copied`
          : state === "failed"
            ? `Could not copy ${name} base URL`
            : ""}
      </span>
    </span>
  );
}
