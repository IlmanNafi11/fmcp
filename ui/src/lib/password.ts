/**
 * Login password visibility toggle decision (pure).
 *
 * Kept in a `.ts` module so the `node --test` harness can pin the
 * state flip without a DOM — same convention as `lib/clipboard.ts`.
 * The toggle only flips the input `type`; the value and the
 * `aria-pressed` state follow from it in the component.
 */
export type PasswordInputType = "password" | "text";

export function togglePasswordType(current: PasswordInputType): PasswordInputType {
  return current === "password" ? "text" : "password";
}
