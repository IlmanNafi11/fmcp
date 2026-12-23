import { useEffect, useState, type ReactNode, type SubmitEvent } from "react";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router";
import { api, ApiClientError } from "../api/client";
import {
  RESET_COOLDOWN_SECONDS,
  resendLabel,
  togglePasswordType,
  validateNewPassword,
  type FieldError,
  type PasswordInputType,
} from "../lib/password";
import { AuthLogo, AuthScreen, EyeGlyph } from "@/components/AuthChrome";

/** Shared heading block (logo, title, optional body) for the three steps. */
function StepHeader({
  title,
  body,
  children,
}: {
  title: string;
  body?: string;
  children?: ReactNode;
}) {
  return (
    <>
      <AuthLogo />
      <div className="auth-heading-block">
        <h1 className="auth-title">{title}</h1>
        {body ? <p className="auth-body">{body}</p> : null}
        {children}
      </div>
    </>
  );
}

function Notice({ text }: { text: string }) {
  return (
    <p className="auth-notice" role="status" data-testid="reset-notice">
      {text}
    </p>
  );
}

/** Step 1: ask for the address. */
function EmailStep({ initialEmail, notice }: { initialEmail: string; notice: string | null }) {
  const [email, setEmail] = useState(initialEmail);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const navigate = useNavigate();

  async function onSubmit(event: SubmitEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setError(null);
    setSubmitting(true);
    try {
      await api<{ status: string }>("/api/password-reset/request", {
        method: "POST",
        body: JSON.stringify({ email }),
      });
      // The sent step is reached by URL, carrying the address for the chip.
      navigate(`/reset-password/sent?email=${encodeURIComponent(email)}`);
    } catch {
      setError("Could not reach the server. Try again.");
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <AuthScreen>
      {notice ? (
        <div style={{ marginBottom: 16, width: "100%" }}>
          <Notice text={notice} />
        </div>
      ) : null}
      <StepHeader
        title="Reset your password"
        body="Enter the email on your account and we’ll send you a link to choose a new password."
      />
      <div className="auth-section">
        <form className="auth-form" onSubmit={onSubmit} data-testid="reset-email-form">
          <div className="auth-field">
            <label className="auth-label" htmlFor="reset-email">
              Email
            </label>
            <div className="auth-input-wrap">
              <input
                id="reset-email"
                data-testid="reset-email-input"
                className="auth-glass"
                type="email"
                inputMode="email"
                autoComplete="email"
                placeholder="alan.turing@example.com"
                required
                value={email}
                onChange={(e) => setEmail(e.target.value)}
              />
            </div>
          </div>
          {error ? (
            <p role="alert" className="auth-form-error">
              {error}
            </p>
          ) : null}
          <button
            type="submit"
            className="auth-button"
            data-testid="reset-send-button"
            disabled={submitting}
          >
            Send reset link
          </button>
        </form>
        <p className="auth-footer" style={{ marginTop: 0 }}>
          Remembered it? <Link to="/login">Log in</Link>
        </p>
      </div>
    </AuthScreen>
  );
}

/** Step 2: the sent confirmation with the address chip and cooldown resend. */
function SentStep({ address }: { address: string }) {
  const [secondsLeft, setSecondsLeft] = useState(RESET_COOLDOWN_SECONDS);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (secondsLeft <= 0) return;
    const id = setTimeout(() => setSecondsLeft((s) => s - 1), 1000);
    return () => clearTimeout(id);
  }, [secondsLeft]);

  async function resend(): Promise<void> {
    setError(null);
    try {
      await api<{ status: string }>("/api/password-reset/request", {
        method: "POST",
        body: JSON.stringify({ email: address }),
      });
      setSecondsLeft(RESET_COOLDOWN_SECONDS);
    } catch {
      setError("Could not reach the server. Try again.");
    }
  }

  return (
    <AuthScreen>
      <StepHeader title="Check your inbox">
        <p className="auth-body" style={{ marginTop: 0 }}>
          We sent a reset link to this address:
        </p>
        <span className="auth-chip" data-testid="reset-sent-address">
          {address}
        </span>
        <p className="auth-body">
          The link works once and expires in 30 minutes.
          <span className="auth-mobile-hide">
            {" "}
            If nothing arrives, check spam before asking for another.
          </span>
        </p>
      </StepHeader>
      <div className="auth-section">
        <button
          type="button"
          className="auth-button auth-button-ghost"
          data-testid="reset-resend-button"
          aria-disabled={secondsLeft > 0}
          disabled={secondsLeft > 0}
          onClick={resend}
        >
          {resendLabel(secondsLeft)}
        </button>
        <span className="sr-only" role="status" aria-live="polite">
          {secondsLeft > 0
            ? `You can resend in ${RESET_COOLDOWN_SECONDS} seconds`
            : ""}
        </span>
        {error ? (
          <p role="alert" className="auth-form-error">
            {error}
          </p>
        ) : null}
        <p className="auth-footer" style={{ marginTop: 0 }}>
          Wrong address?{" "}
          <Link to={`/reset-password?email=${encodeURIComponent(address)}`}>
            Use a different email
          </Link>
        </p>
      </div>
    </AuthScreen>
  );
}

/** Step 3: choose a new password with two independent visibility toggles. */
function ChangeStep({ token }: { token: string }) {
  const [password, setPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [passwordType, setPasswordType] = useState<PasswordInputType>("password");
  const [confirmType, setConfirmType] = useState<PasswordInputType>("password");
  const [fieldError, setFieldError] = useState<FieldError | null>(null);
  const [formError, setFormError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const navigate = useNavigate();

  async function onSubmit(event: SubmitEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setFormError(null);
    const local = validateNewPassword(password, confirmPassword);
    if (local) {
      setFieldError(local);
      return;
    }
    setFieldError(null);
    setSubmitting(true);
    try {
      await api<{ status: string }>("/api/password-reset/confirm", {
        method: "POST",
        body: JSON.stringify({
          token,
          password,
          confirm_password: confirmPassword,
        }),
      });
      navigate("/login", { replace: true });
    } catch (err) {
      if (err instanceof ApiClientError) {
        if (err.code === "reset_token_invalid") {
          // Design: replace the password step with the email step + notice.
          navigate("/reset-password?notice=expired", { replace: true });
          return;
        }
        if (err.code === "password_reused") {
          setFieldError({
            field: "password",
            message: "Pick a password you have not used here before.",
          });
          return;
        }
        if (err.code === "validation_error") {
          setFieldError({ field: "password", message: err.message });
          return;
        }
        setFormError(err.message);
      } else {
        setFormError("Could not reach the server. Try again.");
      }
    } finally {
      setSubmitting(false);
    }
  }

  const passwordVisible = passwordType === "text";
  const confirmVisible = confirmType === "text";
  const passwordError =
    fieldError?.field === "password" ? fieldError.message : null;
  const confirmError =
    fieldError?.field === "confirmPassword" ? fieldError.message : null;

  return (
    <AuthScreen>
      <StepHeader title="Choose a new password" body="Pick something you haven’t used here before." />
      <div className="auth-section">
        <form className="auth-form" onSubmit={onSubmit} data-testid="reset-change-form">
          <div className="auth-field">
            <label className="auth-label" htmlFor="reset-password">
              New password
            </label>
            <div className="auth-input-wrap has-toggle">
              <input
                id="reset-password"
                data-testid="reset-password-input"
                className="auth-glass"
                type={passwordType}
                autoComplete="new-password"
                placeholder="At least 12 characters"
                aria-invalid={passwordError ? "true" : undefined}
                aria-describedby="reset-password-help"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
              <button
                type="button"
                className="auth-toggle"
                data-testid="reset-password-toggle"
                aria-pressed={passwordVisible}
                aria-label={passwordVisible ? "Hide new password" : "Show new password"}
                onClick={() => setPasswordType((t) => togglePasswordType(t))}
              >
                <EyeGlyph visible={passwordVisible} />
              </button>
            </div>
            <p
              id="reset-password-help"
              className={`auth-help${passwordError ? " auth-help-error" : ""}`}
              data-testid="reset-password-help"
            >
              {passwordError ?? "12 characters or more, with a number and a symbol."}
            </p>
          </div>

          <div className="auth-field">
            <label className="auth-label" htmlFor="reset-confirm-password">
              Re-type new password
            </label>
            <div className="auth-input-wrap has-toggle">
              <input
                id="reset-confirm-password"
                data-testid="reset-confirm-password-input"
                className="auth-glass"
                type={confirmType}
                autoComplete="new-password"
                placeholder="Same password again"
                aria-invalid={confirmError ? "true" : undefined}
                aria-describedby="reset-confirm-help"
                value={confirmPassword}
                onChange={(e) => setConfirmPassword(e.target.value)}
              />
              <button
                type="button"
                className="auth-toggle"
                data-testid="reset-confirm-password-toggle"
                aria-pressed={confirmVisible}
                aria-label={
                  confirmVisible
                    ? "Hide re-typed password"
                    : "Show re-typed password"
                }
                onClick={() => setConfirmType((t) => togglePasswordType(t))}
              >
                <EyeGlyph visible={confirmVisible} />
              </button>
            </div>
            <p
              id="reset-confirm-help"
              className={`auth-help${confirmError ? " auth-help-error" : ""}`}
              data-testid="reset-confirm-help"
            >
              {confirmError ?? ""}
            </p>
          </div>

          {formError ? (
            <p role="alert" className="auth-form-error">
              {formError}
            </p>
          ) : null}

          <button
            type="submit"
            className="auth-button"
            data-testid="reset-update-button"
            disabled={submitting}
          >
            Update password
          </button>
        </form>
        <p className="auth-footer" style={{ marginTop: 0 }}>
          <Link to="/login">Cancel and return to log in</Link>
        </p>
      </div>
    </AuthScreen>
  );
}

/**
 * Three-route reset flow (`specs/reset-password.md`): email step, sent step
 * (address chip + 45s cooldown), password step. Each step is its own URL.
 */
export function ResetPassword() {
  const [searchParams] = useSearchParams();
  const pathname = useLocation().pathname;
  const email = searchParams.get("email") ?? "";
  const token = searchParams.get("token") ?? "";
  const noticeParam = searchParams.get("notice");
  const notice =
    noticeParam === "expired"
      ? "That reset link has expired. Request a new one."
      : null;

  const step = pathname.endsWith("/reset-password/sent")
    ? "sent"
    : pathname.endsWith("/reset-password/change")
      ? "change"
      : "email";

  if (step === "sent") return <SentStep address={email} />;
  if (step === "change") return <ChangeStep token={token} />;
  return <EmailStep initialEmail={email} notice={notice} />;
}
