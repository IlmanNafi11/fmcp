import type { FormEvent } from "react";
import { useState } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { useQueryClient } from "@tanstack/react-query";
import { Eye, EyeOff } from "lucide-react";
import { api, ApiClientError } from "../api/client";
import { ME_QUERY_KEY, type Me } from "../lib/session";
import { togglePasswordType, type PasswordInputType } from "../lib/password";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import logoUrl from "@/assets/logo.webp";

/**
 * Admin login. Posts to `POST /api/login`; on success the session
 * cookie is set and we land on `?next=` (or `/`) — `/api/me` is then
 * refetched so the layout renders with the new session.
 */
export function Login() {
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [passwordType, setPasswordType] = useState<PasswordInputType>("password");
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

  const passwordVisible = passwordType === "text";

  return (
    <main className="flex min-h-screen items-center justify-center px-4 py-8">
      <Card className="w-full max-w-sm">
        <CardContent className="p-6">
          <img src={logoUrl} alt="" className="h-12 w-12 rounded-lg object-cover" />
          <h1 className="mt-4 text-xl font-semibold">Sign in to fmcp</h1>
          <p className="mt-1 text-sm text-muted">Admin console for your MCP gateway.</p>

          <form onSubmit={onSubmit} data-testid="login-form" className="mt-5">
            <Label htmlFor="login-email">Email</Label>
            <Input
              id="login-email"
              data-testid="login-email-input"
              type="email"
              autoComplete="username"
              required
              value={email}
              onChange={(e) => setEmail(e.target.value)}
              className="mt-1"
            />

            <Label htmlFor="login-password" className="mt-4">
              Password
            </Label>
            <div className="relative mt-1">
              <Input
                id="login-password"
                data-testid="login-password-input"
                type={passwordType}
                autoComplete="current-password"
                required
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                className="pr-11"
              />
              <button
                type="button"
                data-testid="login-password-toggle"
                aria-pressed={passwordVisible}
                aria-label={passwordVisible ? "Hide password" : "Show password"}
                onClick={() => setPasswordType((t) => togglePasswordType(t))}
                className="absolute right-1 top-1/2 flex h-10 w-10 -translate-y-1/2 items-center justify-center rounded-md text-muted hover:text-ink focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
              >
                {passwordVisible ? <EyeOff className="h-5 w-5" /> : <Eye className="h-5 w-5" />}
              </button>
            </div>

            {error ? (
              <p role="alert" data-testid="login-error" className="mt-4 text-sm text-red-600">
                {error}
              </p>
            ) : null}

            <Button type="submit" data-testid="login-submit-button" disabled={submitting} className="mt-6 w-full">
              {submitting ? "Signing in…" : "Sign in"}
            </Button>
          </form>
        </CardContent>
      </Card>
    </main>
  );
}
