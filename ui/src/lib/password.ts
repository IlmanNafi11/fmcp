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

/** Resend button is disabled for this many seconds after a request. */
export const RESET_COOLDOWN_SECONDS = 45;

/** Minimum length of a reset password (matches the server policy). */
export const MIN_RESET_PASSWORD_LEN = 12;

export type ResetField = "password" | "confirmPassword";

export interface FieldError {
  field: ResetField;
  message: string;
}

/**
 * Client-side reset password validation: the same rules the server enforces,
 * so a failing submit is caught before the request. The re-type mismatch is
 * reported on the second field (design: reserved helper line, no dialog).
 */
export function validateNewPassword(
  password: string,
  confirmPassword: string,
): FieldError | null {
  if (password.length < MIN_RESET_PASSWORD_LEN) {
    return { field: "password", message: "Use at least 12 characters." };
  }
  if (!/[0-9]/.test(password)) {
    return { field: "password", message: "Add a number." };
  }
  if (!/[^A-Za-z0-9]/.test(password)) {
    return { field: "password", message: "Add a symbol." };
  }
  if (password !== confirmPassword) {
    return { field: "confirmPassword", message: "Passwords do not match." };
  }
  return null;
}

/** Label for the disabled resend button at `secondsLeft`. */
export function resendLabel(secondsLeft: number): string {
  return secondsLeft > 0 ? `Resend in ${secondsLeft}s` : "Resend link";
}
