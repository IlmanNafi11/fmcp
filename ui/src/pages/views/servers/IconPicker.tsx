import { useId, useRef, useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import type { IconDraft } from "../../../api/servers";
import { ICON_ERROR, readIconFile } from "./icon-file";

/**
 * Create Server dialog, row 1 column 1: a 40×40 tile that takes an SVG,
 * PNG or ICO up to 64 KB, square (`docs/design/specs/servers.md` → Icon).
 * Empty draws a dashed hairline plus a dashed-plus glyph so it reads as
 * "add an image"; filled shows the image with a remove control. The
 * label is the only row-1 field without a hint because nothing is
 * required, and a bad file reports the spec's one sentence underneath.
 */
export function IconPicker({
  value,
  onChange,
  disabled,
}: {
  value: IconDraft | null;
  onChange: (icon: IconDraft | null) => void;
  disabled?: boolean;
}) {
  const inputId = useId();
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function onPick(file: File | undefined) {
    if (file === undefined) return;
    const draft = await readIconFile(file);
    if (draft === null) {
      setError(ICON_ERROR);
      return;
    }
    setError(null);
    onChange(draft);
  }

  return (
    <div className="flex flex-col gap-1">
      <span className="text-[11px] font-medium text-faint">Icon</span>
      <div className="flex items-center gap-2">
        <label
          htmlFor={inputId}
          className="relative flex size-10 cursor-pointer items-center justify-center overflow-hidden rounded-lg border border-dashed border-white/18 bg-transparent text-faint transition-colors hover:border-white/30 hover:text-label focus-within:ring-2 focus-within:ring-ring focus-within:ring-offset-2 focus-within:ring-offset-surface"
          data-testid="server-form-icon-picker"
          title={value === null ? "Choose an icon" : value.name}
        >
          {value === null ? (
            <Plus className="size-4" strokeDasharray="2 2" aria-hidden="true" />
          ) : (
            <img
              src={`data:${value.mime};base64,${value.data_base64}`}
              alt=""
              className="size-full object-cover"
            />
          )}
          <input
            ref={inputRef}
            id={inputId}
            type="file"
            accept=".svg,.png,.ico,image/svg+xml,image/png,image/x-icon"
            className="sr-only"
            disabled={disabled}
            data-testid="server-form-icon-input"
            aria-label="Server icon"
            onChange={(e) => {
              void onPick(e.target.files?.[0]);
              // Re-picking the same file must fire change again.
              e.target.value = "";
            }}
          />
        </label>
        {value !== null && (
          <button
            type="button"
            className="rounded-md p-1.5 text-faint hover:bg-glass-strong hover:text-ink"
            aria-label="Remove icon"
            data-testid="server-form-icon-remove"
            onClick={() => {
              setError(null);
              onChange(null);
              inputRef.current?.focus();
            }}
          >
            <Trash2 className="size-3.5" aria-hidden="true" />
          </button>
        )}
      </div>
      {error !== null && (
        <p className="text-[11px] text-destructive" role="alert" data-testid="server-form-icon-error">
          {error}
        </p>
      )}
    </div>
  );
}
