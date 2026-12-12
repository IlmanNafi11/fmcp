import type { FormEvent } from "react";
import { useState } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { api, ApiClientError } from "../api/client";
import { ME_QUERY_KEY, type Me } from "../lib/session";

/**
 * Admin login. Posts to `POST /api/login`; on success the session
 * cookie is set and we land on `?next=` (or `/`) — `/api/me` is then
 * refetched so the layout renders with the new session.
 */
export function Login() {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [searchParams] = useSearchParams();
  const next = searchParams.get("next") ?? "/";

  async function onSubmit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setError(null);
    setSubmitting(true);
    try {
      await api<Me>("/api/login", {
        method: "POST",
        body: JSON.stringify({ email, password }),
      });
      await queryClient.invalidateQueries({ queryKey: ME_QUERY_KEY });
      // `next` may be an absolute path like /workspace/servers; strip
      // the router basename so react-router resolves it relatively.
      // Targets pointing back at /login (stale bookmarks from the old
      // bounce loop) normalize to home so login cannot re-enter itself.
      const stripped = next.startsWith("/workspace")
        ? next.slice("/workspace".length) || "/"
        : next;
      const target =
        stripped === "/login" || stripped.startsWith("/login?") ? "/" : stripped;
      navigate(target, { replace: true });
    } catch (err) {
      if (err instanceof ApiClientError) {
        setError(err.message);
      } else {
        setError("Could not reach the server. Try again.");
      }
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <main className="flex min-h-screen items-center justify-center px-4">
      <form
        onSubmit={onSubmit}
        className="w-full max-w-sm rounded-xl border border-line bg-white p-6 shadow-sm"
        data-testid="login-form"
      >
        <h1 className="text-xl font-semibold">Sign in to fmcp</h1>
        <p className="mt-1 text-sm text-muted">Admin console for your MCP gateway.</p>

        <label className="mt-5 block text-sm font-medium" htmlFor="login-email">
          Email
        </label>
        <input
          id="login-email"
          data-testid="login-email-input"
          type="email"
          autoComplete="username"
          required
          value={email}
          onChange={(e) => setEmail(e.target.value)}
          className="mt-1 w-full rounded-md border border-line px-3 py-2 text-sm focus:border-accent focus:outline-none"
        />

        <label className="mt-4 block text-sm font-medium" htmlFor="login-password">
          Password
        </label>
        <input
          id="login-password"
          data-testid="login-password-input"
          type="password"
          autoComplete="current-password"
          required
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          className="mt-1 w-full rounded-md border border-line px-3 py-2 text-sm focus:border-accent focus:outline-none"
        />

        {error ? (
          <p role="alert" data-testid="login-error" className="mt-4 text-sm text-red-600">
            {error}
          </p>
        ) : null}

        <button
          type="submit"
          data-testid="login-submit-button"
          disabled={submitting}
          className="mt-6 w-full rounded-md bg-accent px-4 py-2 text-sm font-medium text-white disabled:opacity-50"
        >
          {submitting ? "Signing in…" : "Sign in"}
        </button>
      </form>
    </main>
  );
}
