//! Password reset policy, token issuance and confirmation.
//!
//! Transport-free: `fmcp-auth` never knows how the email is delivered. The
//! server sends the plaintext token returned by [`AuthService::request_password_reset`]
//! and discards it; the store keeps only `sha256_hex(token)`.

use fmcp_core::crypto::{generate_opaque_token, sha256_hex, verify_password};
use fmcp_core::error::FmcpError;
use fmcp_store::{NewResetToken, RESEND_COOLDOWN, RESET_TOKEN_TTL};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Minimum length of a new password (fixed per design).
pub const MIN_PASSWORD_LEN: usize = 12;

/// Plaintext reset token: 32 random bytes, unpadded base64url (43 chars).
pub fn generate_reset_token() -> String {
    generate_opaque_token()
}

/// Why a candidate password is rejected by the reset policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyViolation {
    TooShort,
    MissingNumber,
    MissingSymbol,
}

impl PolicyViolation {
    pub fn message(self) -> &'static str {
        match self {
            PolicyViolation::TooShort => "password must be at least 12 characters",
            PolicyViolation::MissingNumber => "password must include a number",
            PolicyViolation::MissingSymbol => "password must include a symbol",
        }
    }
}

/// Validate the reset password policy: ≥ 12 characters, one ASCII digit and
/// one non-alphanumeric symbol.
pub fn validate_password_policy(password: &str) -> Result<(), PolicyViolation> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(PolicyViolation::TooShort);
    }
    if !password.bytes().any(|b| b.is_ascii_digit()) {
        return Err(PolicyViolation::MissingNumber);
    }
    if !password.chars().any(|c| !c.is_alphanumeric()) {
        return Err(PolicyViolation::MissingSymbol);
    }
    Ok(())
}

/// Outcome of a reset request. Only `Send` carries anything the server may
/// act on; `Unknown` and `Cooldown` must produce the same public answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetRequest {
    Send {
        email: String,
        token: String,
        expires_at: String,
    },
    Cooldown,
    Unknown,
}

/// Outcome of a reset confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmOutcome {
    Updated,
    Policy(PolicyViolation),
    Reused,
    TokenInvalid,
}

fn parse_rfc3339(value: &str) -> Result<OffsetDateTime, FmcpError> {
    OffsetDateTime::parse(value, &Rfc3339)
        .map_err(|e| FmcpError::Storage(format!("corrupt timestamp {value:?}: {e}")))
}

fn format_rfc3339(value: OffsetDateTime) -> Result<String, FmcpError> {
    value
        .format(&Rfc3339)
        .map_err(|e| FmcpError::Internal(format!("timestamp formatting failed: {e}")))
}

fn add_working_time(created_at: &str, delta: time::Duration) -> Result<String, FmcpError> {
    let base = parse_rfc3339(created_at)?;
    let next = base
        .checked_add(delta)
        .ok_or_else(|| FmcpError::Internal("timestamp overflow".into()))?;
    format_rfc3339(next)
}

/// RFC3339 timestamp `base + 30 min` (reset link expiry).
pub fn reset_expiry(base: &str) -> Result<String, FmcpError> {
    let ttl = time::Duration::try_from(RESET_TOKEN_TTL)
        .map_err(|_| FmcpError::Config("reset ttl out of range".into()))?;
    add_working_time(base, ttl)
}

/// RFC3339 timestamp `base + 45 s` (resend cooldown end).
pub fn cooldown_until(base: &str) -> Result<String, FmcpError> {
    let cd = time::Duration::try_from(RESEND_COOLDOWN)
        .map_err(|_| FmcpError::Config("resend cooldown out of range".into()))?;
    add_working_time(base, cd)
}

impl super::AuthService {
    /// Issue a reset token for a known admin. The caller sends
    /// [`ResetRequest::Send`]'s token by email; inside the cooldown window (or
    /// for an unknown address) nothing is issued and the public answer stays
    /// identical.
    pub async fn request_password_reset(&self, email: &str) -> Result<ResetRequest, FmcpError> {
        let now = fmcp_core::datetime::now_rfc3339();
        self.request_password_reset_at(email, &now).await
    }

    /// [`Self::request_password_reset`] with an explicit clock, so expiry and
    /// cooldown boundaries are testable without sleeping.
    pub async fn request_password_reset_at(
        &self,
        email: &str,
        now: &str,
    ) -> Result<ResetRequest, FmcpError> {
        let normalized = email.trim().to_lowercase();
        let Some(admin) = self.store.get_admin_by_email(&normalized).await? else {
            return Ok(ResetRequest::Unknown);
        };
        if let Some(active) = self.store.active_reset_token_for_admin(&admin.id).await? {
            let until = cooldown_until(&active.created_at)?;
            if until.as_str() > now {
                return Ok(ResetRequest::Cooldown);
            }
        }
        let token = generate_reset_token();
        let expires_at = reset_expiry(now)?;
        self.store
            .replace_active_reset_token(&NewResetToken {
                id: uuid::Uuid::new_v4().to_string(),
                admin_id: admin.id,
                token_hash: sha256_hex(&token),
                created_at: now.to_owned(),
                expires_at: expires_at.clone(),
            })
            .await?;
        Ok(ResetRequest::Send {
            email: admin.email,
            token,
            expires_at,
        })
    }

    /// Validate and consume a reset token: the password policy and reuse
    /// check run before the single-use transaction.
    pub async fn confirm_password_reset(
        &self,
        token: &str,
        new_password: &str,
    ) -> Result<ConfirmOutcome, FmcpError> {
        let now = fmcp_core::datetime::now_rfc3339();
        self.confirm_password_reset_at(token, new_password, &now)
            .await
    }

    /// [`Self::confirm_password_reset`] with an explicit clock.
    pub async fn confirm_password_reset_at(
        &self,
        token: &str,
        new_password: &str,
        now: &str,
    ) -> Result<ConfirmOutcome, FmcpError> {
        if let Err(violation) = validate_password_policy(new_password) {
            return Ok(ConfirmOutcome::Policy(violation));
        }
        let hash = sha256_hex(token);
        let Some(row) = self.store.reset_token_by_hash(&hash).await? else {
            return Ok(ConfirmOutcome::TokenInvalid);
        };
        if !row.is_active(now) {
            return Ok(ConfirmOutcome::TokenInvalid);
        }
        let Some(admin) = self.store.get_admin_by_id(&row.admin_id).await? else {
            return Ok(ConfirmOutcome::TokenInvalid);
        };
        if verify_password(new_password, &admin.password_hash)? {
            return Ok(ConfirmOutcome::Reused);
        }
        let new_hash = crate::password::hash_password(new_password)?;
        let consumed = self
            .store
            .consume_reset_token(&hash, &new_hash, now)
            .await?;
        if consumed.is_some() {
            Ok(ConfirmOutcome::Updated)
        } else {
            Ok(ConfirmOutcome::TokenInvalid)
        }
    }

    /// Finish Google sign-in: only a verified email that matches an existing
    /// admin authenticates. Never creates an admin.
    pub async fn complete_google_login(
        &self,
        email_verified: bool,
        email: &str,
    ) -> Result<Option<String>, FmcpError> {
        if !email_verified {
            return Ok(None);
        }
        let normalized = email.trim().to_lowercase();
        if normalized.is_empty() {
            return Ok(None);
        }
        let Some(admin) = self.store.get_admin_by_email(&normalized).await? else {
            return Ok(None);
        };
        let session_id = super::session::create(&self.store, &admin.id, self.session_ttl).await?;
        Ok(Some(session_id))
    }
}
