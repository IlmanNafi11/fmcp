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

/**
 * The FMCP mark, drawn from `design-project` → Straye `Sidebar` (16px
 * glyph) and `Login / Desktop` (24px glyph): one outlined rounded square
 * with an "F", so the tile carries the identity at every size. The login
 * tile adds the 48×48 glass frame; the sidebar uses the bare mark.
 */
export function LogoMark({ size = 16 }: { size?: 16 | 24 }) {
  const stroke = size === 24 ? 1.6 : 1.4;
  return (
    <svg
      width={size}
      height={size}
      viewBox={size === 24 ? "0 0 24 24" : "0 0 16 16"}
      fill="none"
      aria-hidden="true"
    >
      <rect
        x={size === 24 ? 3 : 1.5}
        y={size === 24 ? 3 : 1.5}
        width={size === 24 ? 18 : 13}
        height={size === 24 ? 18 : 13}
        rx={size === 24 ? 5 : 3}
        stroke="#F0F0F0"
        strokeWidth={stroke}
      />
      <path
        d={size === 24 ? "M8 16V8h5a3 3 0 0 1 0 6H8M12 14l4 3" : "M5 10.5V5.5H8.2C9.4 5.5 10.2 6.1 10.2 7.2C10.2 8.3 9.4 8.9 8.2 8.9H6.6V10.5M8.6 8.9L10.6 10.5"}
        stroke="#F0F0F0"
        strokeWidth={stroke}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

/** 48×48 glass tile with the 24px mark (`specs/login.md` → Logo Mark). */
export function AuthLogo() {
  return (
    <div className="auth-logo" aria-hidden="true" data-testid="auth-logo">
      <LogoMark size={24} />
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
