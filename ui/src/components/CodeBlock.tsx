import { useState } from "react";
import { Check, Copy } from "lucide-react";

import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { copyLabel } from "@/lib/clipboard";

export interface CodeBlockProps {
  code: string;
  language?: string;
  className?: string;
  /** Legacy-style testid: copy button at `${testId}-copy`, code at `${testId}-code`. */
  testId?: string;
}

/**
 * Config/code block with a copy button, for the connect guides.
 * The text is always rendered (never hidden behind the button), so
 * a clipboard failure degrades to manual copy instead of data loss.
 */
export function CodeBlock({ code, language, className, testId }: CodeBlockProps) {
  const [copied, setCopied] = useState(false);

  async function copy(): Promise<void> {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }

  return (
    <div
      data-slot="code-block"
      className={cn("overflow-hidden rounded-md border border-line bg-black/5", className)}
    >
      <div className="flex items-center justify-between border-b border-line px-3 py-1.5">
        <span className="text-xs font-medium text-muted">{language ?? "config"}</span>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          data-testid={testId ? `${testId}-copy` : undefined}
          onClick={() => void copy()}
          className="h-8 px-2 text-xs"
        >
          {copied ? <Check className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
          {copyLabel(copied)}
        </Button>
      </div>
      <pre className="overflow-x-auto p-3">
        <code
          data-testid={testId ? `${testId}-code` : undefined}
          className="font-mono text-xs leading-relaxed"
        >
          {code}
        </code>
      </pre>
    </div>
  );
}
