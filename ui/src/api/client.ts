/**
 * Fetch wrapper for the admin REST API.
 *
 * Wire errors are `{"error":{"code","message"}}` (see `api_error.rs`).
 * A 401 means the session cookie is missing/expired: the wrapper sends
 * the user to the login page instead of surfacing a raw error — except
 * for the login request itself, where 401 *is* the credentials error
 * and must render inline.
 */

import { APP_BASENAME } from "../lib/share.ts";

export class ApiClientError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "ApiClientError";
    this.status = status;
    this.code = code;
  }
}

const LOGIN_PATH = "/api/login";

/** Full pages (basename included) that must never be bounced to login. */
const LOGIN_PAGE = `${APP_BASENAME}/login`;
const RESET_PAGES = [`${APP_BASENAME}/reset-password`, `${APP_BASENAME}/reset-password/`] as const;

/**
 * URL for the session-expired bounce, or `null` when already on the
 * login page. Bouncing from there re-encodes the login URL (with its
 * `?next=`) into a longer `next` every round until the browser rejects
 * the request line with 414 URI Too Long.
 */
export function loginBounceUrl(fullPathWithSearch: string): string | null {
  const pathname = fullPathWithSearch.split("?")[0];
  if (pathname === LOGIN_PAGE || pathname === LOGIN_PAGE + "/") {
    return null;
  }
  // The reset flow is reached unauthenticated; its own 401 handler must
  // surface the failure instead of bouncing to login and losing the token.
  if (
    pathname === RESET_PAGES[0] ||
    pathname === RESET_PAGES[1] ||
    pathname.startsWith(RESET_PAGES[1])
  ) {
    return null;
  }
  return `${LOGIN_PAGE}?next=${encodeURIComponent(fullPathWithSearch)}`;
}

/** Parse `{"error":{"code","message"}}` with `in` narrowing; fall back to status-based text. */
function toClientError(status: number, body: unknown): ApiClientError {
  if (body !== null && typeof body === "object" && "error" in body) {
    const err = body.error;
    if (err !== null && typeof err === "object" && "code" in err && "message" in err) {
      const code = err.code;
      const message = err.message;
      if (typeof code === "string" && typeof message === "string") {
        return new ApiClientError(status, code, message);
      }
    }
  }
  return new ApiClientError(status, "unknown_error", `Request failed (${status}).`);
}

export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    credentials: "same-origin",
    headers: { "Content-Type": "application/json", ...(init?.headers ?? {}) },
    ...init,
  });

  if (res.status === 401 && path !== LOGIN_PATH) {
    // Session gone (expired/logged out elsewhere): go to login, keeping
    // the attempted path so the user lands back after signing in. On the
    // login page itself there is nowhere to bounce: App renders the form
    // and the 401 query error is handled by not navigating at all.
    const bounce = loginBounceUrl(window.location.pathname + window.location.search);
    if (bounce !== null) {
      window.location.assign(bounce);
    }
    throw new ApiClientError(401, "unauthenticated", "Session expired.");
  }

  const text = await res.text();
  let body: unknown = null;
  if (text.length > 0) {
    try {
      body = JSON.parse(text);
    } catch {
      body = null;
    }
  }

  if (!res.ok) {
    throw toClientError(res.status, body);
  }
  return body as T;
}
