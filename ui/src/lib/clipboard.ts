/**
 * Copy-button label shared by `CodeBlock` and `KeyCreatedDialog`.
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
