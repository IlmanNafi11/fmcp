import { useState, type SubmitEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate, useSearchParams } from "react-router";
import { api, ApiClientError } from "../api/client";
import { ME_QUERY_KEY, type Me } from "../lib/session";
import { togglePasswordType, type PasswordInputType } from "../lib/password";
import { safeNextTarget } from "../lib/share";
import { AuthLogo, AuthScreen, EyeGlyph, GoogleGlyph } from "@/components/AuthChrome";

interface AuthProviders {
  google: boolean;
}

/**
 * Admin login screen matching the Straye artboard (`specs/login.md`):
 * centered 512px glass column over the animated backdrop, optional Google
 * button above an "or" divider, then email + password and the primary action.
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
  const next = safeNextTarget(searchParams.get("next"));
  const authError = searchParams.get("auth_error");

  const providers = useQuery<AuthProviders>({
    queryKey: ["auth-providers"],
    queryFn: () => api<AuthProviders>("/api/auth/providers"),
    retry: false,
    staleTime: 60_000,
  });
  const googleEnabled = providers.data?.google === true;

  async function onSubmit(event: SubmitEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setError(null);
    setSubmitting(true);
    try {
      await api<Me>("/api/login", {
        method: "POST",
        body: JSON.stringify({ email, password }),
      });
      await queryClient.invalidateQueries({ queryKey: ME_QUERY_KEY });
      navigate(next, { replace: true });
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
  const googleHref = `/api/auth/google/start?next=${encodeURIComponent(next)}`;
  const inlineError =
    authError === "google" ? "Could not sign in with Google. Try again." : error;

  return (
    <AuthScreen>
      <AuthLogo />
      <h1 className="auth-title">Log in to Design Portal</h1>

      <div className="auth-stack">
        {googleEnabled ? (
          <>
            <a
              className="auth-button auth-button-google"
              data-testid="login-google-button"
              href={googleHref}
            >
              <GoogleGlyph />
              Log in with Google
            </a>
            <div className="auth-divider" role="separator" aria-label="or">
              <span>or</span>
            </div>
          </>
        ) : null}

        <form className="auth-form" onSubmit={onSubmit} data-testid="login-form">
          <div className="auth-field">
            <label className="auth-label" htmlFor="login-email">
              Email
            </label>
            <div className="auth-input-wrap">
              <input
                id="login-email"
                data-testid="login-email-input"
                className="auth-glass"
                type="email"
                inputMode="email"
                autoComplete="email"
                placeholder="alan.turing@example.com"
                required
                aria-describedby={inlineError ? "login-error" : undefined}
                value={email}
                onChange={(e) => setEmail(e.target.value)}
              />
            </div>
          </div>

          <div className="auth-field">
            <div className="auth-label-row">
              <label className="auth-label" htmlFor="login-password">
                Password
              </label>
              <Link className="auth-link" to="/reset-password">
                Forgot your password?
              </Link>
            </div>
            <div className="auth-input-wrap has-toggle">
              <input
                id="login-password"
                data-testid="login-password-input"
                className="auth-glass"
                type={passwordType}
                autoComplete="current-password"
                placeholder="Password"
                required
                aria-describedby={inlineError ? "login-error" : undefined}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
              <button
                type="button"
                className="auth-toggle"
                data-testid="login-password-toggle"
                aria-pressed={passwordVisible}
                aria-label={passwordVisible ? "Hide password" : "Show password"}
                onClick={() => setPasswordType((t) => togglePasswordType(t))}
              >
                <EyeGlyph visible={passwordVisible} />
              </button>
            </div>
          </div>

          {inlineError ? (
            <p
              role="alert"
              id="login-error"
              data-testid="login-error"
              className="auth-form-error"
            >
              {inlineError}
            </p>
          ) : null}

          <button
            type="submit"
            className="auth-button auth-button-primary"
            data-testid="login-submit-button"
            disabled={submitting}
          >
            {submitting ? "Logging in…" : "Log In"}
          </button>
        </form>
      </div>
    </AuthScreen>
  );
}
