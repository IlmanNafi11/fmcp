import type { Ref } from "react";
import { Search } from "lucide-react";
import { cn } from "@/lib/utils";

export interface SearchFieldProps {
  value: string;
  onChange: (value: string) => void;
  /** The input's `data-testid`; the input is the only target inside the field. */
  testId: string;
  ariaLabel: string;
  placeholder: string;
  /**
   * `header` (default) is the top bar's 240×36 box, hidden below `sm`;
   * `dialog` fills its column at 40px on mobile and 36px from `sm`.
   */
  variant?: "header" | "dialog";
  /**
   * Replaces the base `text-[13px]` leading where the page's spec pins
   * one (the Dashboard, Logs and Virtual Keys boxes use 13px/18px).
   */
  leadingClassName?: string;
  /** The input node, for a page that focuses it after a filter change. */
  inputRef?: Ref<HTMLInputElement>;
}

const HEADER_INPUT = "h-9 w-[240px]";
const DIALOG_INPUT = "h-10 w-full sm:h-9";
const FIELD =
  "rounded-lg border border-line bg-glass pl-9 pr-3 text-ink placeholder:text-faint focus-visible:border-white/24 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40";

/**
 * The console's one search box (audit 2026-12-27 C4): the Search icon in
 * a relative wrapper, and the 13px glass input on the page's own sizing.
 * Header fields stay hidden below `sm`, as the pages' top bars do.
 */
export function SearchField({
  value,
  onChange,
  testId,
  ariaLabel,
  placeholder,
  variant = "header",
  leadingClassName = "text-[13px]",
  inputRef,
}: SearchFieldProps) {
  const dialog = variant === "dialog";
  return (
    <div className={dialog ? "relative shrink-0" : "relative hidden sm:block"}>
      <Search
        className="pointer-events-none absolute left-3 top-1/2 size-3.5 -translate-y-1/2 text-faint"
        aria-hidden="true"
      />
      <input
        ref={inputRef}
        type="search"
        value={value}
        onChange={(event) => onChange(event.target.value)}
        data-testid={testId}
        aria-label={ariaLabel}
        placeholder={placeholder}
        className={cn(FIELD, dialog ? DIALOG_INPUT : HEADER_INPUT, leadingClassName)}
      />
    </div>
  );
}
