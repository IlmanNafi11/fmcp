/**
 * Copy-button label shared by `CodeBlock` and `KeyCreatedDialog`, plus the
 * clipboard write the console's copy controls share.
 *
 * Kept in a `.ts` module (not inside the `.tsx` components) so the
 * `node --test` harness can import the decision without a transpile
 * step — same convention as the previously retired hand-rolled Modal.
 * The label only claims success after the clipboard write resolves;
 * on failure the text stays visible for manual copying.
 */
export function copyLabel(copied: boolean): string {
  return copied ? "Copied" : "Copy";
}

/**
 * Write `text` to the clipboard; `false` when the platform refused it.
 * `navigator.clipboard` needs a secure context, so an insecure origin (a
 * LAN address without TLS) reports the failure instead of throwing.
 */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}
