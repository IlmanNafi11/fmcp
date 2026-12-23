//! Password-reset routes and the Resend email sender.
//!
//! The public answer never reveals whether an address belongs to an admin:
//! known, unknown, cooldown and mailer-failure all return the same
//! `202 {"status":"accepted"}`. Transport lives behind [`ResetMailer`] so
//! tests inject a capturing fake; production posts to Resend's HTTPS API.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use fmcp_auth::ThrottleKey;
use fmcp_auth::reset::{ConfirmOutcome, PolicyViolation, ResetRequest};
use fmcp_core::error::FmcpError;
use serde::{Deserialize, Serialize};

use crate::api_error::ApiError;
use crate::handlers::admin::{clear_session_cookie_headers, no_store_headers};
use crate::middleware::ClientIp;
use crate::state::AppState;

const RESEND_API_URL: &str = "https://api.resend.com/emails";
const MAIL_TIMEOUT: Duration = Duration::from_secs(10);
const RESET_SUBJECT: &str = "Reset your FMCP password";

/// One password-reset email to deliver: recipient and the one-time link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetEmail {
    pub to: String,
    pub link: String,
}

/// Email transport, injectable for tests.
#[async_trait::async_trait]
pub trait ResetMailer: Send + Sync {
    /// Send `email`; errors are logged server-side and never reach the caller.
    async fn send(&self, email: &ResetEmail) -> Result<(), String>;
}

/// Production sender: Resend `POST /emails` with a bearer API key.
pub struct ResendMailer {
    client: reqwest::Client,
    api_key: String,
    from: String,
}

impl ResendMailer {
    pub fn new(api_key: String, from: String) -> Option<Self> {
        let client = reqwest::Client::builder()
            .timeout(MAIL_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        Some(Self {
            client,
            api_key,
            from,
        })
    }
}

/// Plain-text and HTML bodies for the reset link. The token only appears in
/// the link; nothing else is echoed.
fn reset_email_bodies(link: &str) -> (String, String) {
    let text = format!(
        "Use this link to reset your FMCP password. It works once and expires in 30 minutes:\n\n{link}\n\nIf you did not request this, ignore this email."
    );
    let html = format!(
        "<p>Use this link to reset your FMCP password. It works once and expires in 30 minutes:</p><p><a href=\"{link}\">{link}</a></p><p>If you did not request this, ignore this email.</p>"
    );
    (text, html)
}

#[async_trait::async_trait]
impl ResetMailer for ResendMailer {
    async fn send(&self, email: &ResetEmail) -> Result<(), String> {
        let (text, html) = reset_email_bodies(&email.link);
        let body = serde_json::json!({
            "from": self.from,
            "to": [email.to],
            "subject": RESET_SUBJECT,
            "text": text,
            "html": html,
        });
        let resp = self
            .client
            .post(RESEND_API_URL)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("resend request failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("resend status {}", resp.status()));
        }
        Ok(())
    }
}

/// Used when Resend is not configured: the API still answers generically and
/// the operator sees one warning instead of a silent drop.
pub struct UnconfiguredMailer;

#[async_trait::async_trait]
impl ResetMailer for UnconfiguredMailer {
    async fn send(&self, _email: &ResetEmail) -> Result<(), String> {
        Err("reset mailer is not configured".into())
    }
}

fn reset_link(state: &AppState, token: &str) -> Option<String> {
    let base = state
        .cfg
        .public_base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .trim_end_matches('/');
    Some(format!(
        "{base}/workspace/reset-password/change?token={token}"
    ))
}

fn too_many_attempts() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "too_many_attempts",
        "Too many attempts; retry in a few minutes.",
    )
}

fn validation(field: &str, reason: &str) -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "validation_error",
        format!("validation error: {field}: {reason}"),
    )
}

#[derive(Debug, Deserialize)]
pub struct ResetRequestInput {
    pub email: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct AcceptedResponse {
    pub status: &'static str,
}

/// `POST /api/password-reset/request` — always `202 {"status":"accepted"}`
/// unless the request is throttled or storage fails.
pub async fn request(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(input): Json<ResetRequestInput>,
) -> Result<(StatusCode, Json<AcceptedResponse>), ApiError> {
    let key = ThrottleKey {
        ip,
        email: input.email.trim().to_lowercase(),
    };
    if let Err(err) = state.throttle.check(&key) {
        if matches!(err, FmcpError::Auth(_)) {
            return Err(too_many_attempts());
        }
        return Err(err.into());
    }
    // Every request spends one unit of the per-(ip, email) budget: bursts are
    // bounded while a human can retry a few times in a window.
    state.throttle.record_failure(&key);

    match state.auth.request_password_reset(&input.email).await? {
        ResetRequest::Send { email, token, .. } => {
            if let Some(link) = reset_link(&state, &token) {
                if let Err(err) = state
                    .reset_mailer
                    .send(&ResetEmail { to: email, link })
                    .await
                {
                    tracing::warn!(error = %err, "password reset mail failed");
                }
            } else {
                tracing::warn!("public_base_url unset; password reset mail not sent");
            }
        }
        ResetRequest::Cooldown | ResetRequest::Unknown => {}
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(AcceptedResponse { status: "accepted" }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct ConfirmInput {
    pub token: String,
    pub password: String,
    pub confirm_password: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct UpdatedResponse {
    pub status: &'static str,
}

fn reset_token_invalid() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "reset_token_invalid",
        "This reset link is invalid or has expired. Request a new one.",
    )
}

fn password_reused() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        "password_reused",
        "Choose a password you have not used here before.",
    )
}

fn policy_error(violation: PolicyViolation) -> ApiError {
    let field = match violation {
        PolicyViolation::TooShort => "password",
        PolicyViolation::MissingNumber => "password",
        PolicyViolation::MissingSymbol => "password",
    };
    validation(field, violation.message())
}

/// `POST /api/password-reset/confirm` — set a new password from a reset link.
pub async fn confirm(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Json(input): Json<ConfirmInput>,
) -> Result<Response, ApiError> {
    let key = ThrottleKey {
        ip,
        email: format!("reset:{}", fmcp_core::crypto::sha256_hex(&input.token)),
    };
    if let Err(err) = state.throttle.check(&key) {
        if matches!(err, FmcpError::Auth(_)) {
            return Err(too_many_attempts());
        }
        return Err(err.into());
    }
    if input.password != input.confirm_password {
        return Err(validation("confirm_password", "passwords do not match"));
    }
    match state
        .auth
        .confirm_password_reset(&input.token, &input.password)
        .await?
    {
        ConfirmOutcome::Updated => {
            state.throttle.clear(&key);
            let mut headers = clear_session_cookie_headers(&state);
            headers.extend(no_store_headers());
            Ok((
                headers,
                Json(UpdatedResponse {
                    status: "password_updated",
                }),
            )
                .into_response())
        }
        ConfirmOutcome::Policy(violation) => Err(policy_error(violation)),
        ConfirmOutcome::Reused => Err(password_reused()),
        ConfirmOutcome::TokenInvalid => {
            state.throttle.record_failure(&key);
            Err(reset_token_invalid())
        }
    }
}
