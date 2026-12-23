import type { ReactNode } from "react";

/**
 * Shared auth chrome for the login screen and the three reset steps:
 * pure-black canvas, full-bleed animated backdrop, centered column and the
 * outlined monogram tile. Matches `design-project/docs/design/specs/login.md`
 * and `specs/reset-password.md`.
 */
export function AuthScreen({ children }: { children: ReactNode }) {
  return (
    <main className="auth-screen" data-testid="auth-screen">
      <div className="auth-backdrop" aria-hidden="true" data-testid="auth-backdrop" />
      <div className="auth-column">{children}</div>
    </main>
  );
}

/** 48×48 glass tile with the outlined monogram (24px). */
export function AuthLogo() {
  return (
    <div className="auth-logo" aria-hidden="true" data-testid="auth-logo">
      <svg width="24" height="24" viewBox="0 0 24 24" fill="none" role="presentation">
        <path
          d="M6 4h12v4H10v3h7v4h-7v5H6V4Z"
          stroke="currentColor"
          strokeWidth="1.6"
          strokeLinejoin="round"
        />
      </svg>
    </div>
  );
}

/** Eye glyph: plain when masked, slashed when shown. */
export function EyeGlyph({ visible }: { visible: boolean }) {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M2 12s3.6-6.5 10-6.5S22 12 22 12s-3.6 6.5-10 6.5S2 12 2 12Z" />
      <circle cx="12" cy="12" r="2.8" />
      {visible ? <path d="M4 20 20 4" /> : null}
    </svg>
  );
}

/** Google glyph in monochrome, 20px. */
export function GoogleGlyph() {
  return (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" aria-hidden="true">
      <path
        d="M21.6 12.23c0-.68-.06-1.33-.18-1.96H12v3.71h5.38a4.6 4.6 0 0 1-2 3.02v2.51h3.24c1.9-1.75 2.98-4.33 2.98-7.28Z"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
      <path
        d="M12 22c2.7 0 4.96-.9 6.62-2.44l-3.24-2.51c-.9.6-2.05.96-3.38.96-2.6 0-4.8-1.75-5.6-4.11H3.06v2.59A10 10 0 0 0 12 22Z"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
      <path
        d="M6.4 13.9a6 6 0 0 1 0-3.8V7.51H3.06a10 10 0 0 0 0 8.98L6.4 13.9Z"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
      <path
        d="M12 5.99c1.47 0 2.79.5 3.82 1.5l2.86-2.86C16.96 3.02 14.7 2 12 2A10 10 0 0 0 3.06 7.51L6.4 10.1c.8-2.36 3-4.11 5.6-4.11Z"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinejoin="round"
      />
    </svg>
  );
}
