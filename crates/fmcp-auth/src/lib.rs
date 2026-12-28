//! `fmcp-auth`: admin login, sessions, and the in-memory login throttle.

pub mod password;
pub mod reset;
pub mod session;
pub mod throttle;
pub mod virtual_key;

use std::time::Duration;

use fmcp_core::error::FmcpError;
use fmcp_store::{AdminUser, Store};

pub use throttle::{LoginThrottle, ThrottleKey};

const MIN_PASSWORD_LEN: usize = 12;

/// Admin authentication over the store; owns no request state.
pub struct AuthService {
    store: Store,
    session_ttl: Duration,
}

impl AuthService {
    pub fn new(store: Store, session_ttl: Duration) -> Self {
        Self { store, session_ttl }
    }

    pub async fn admin_count(&self) -> Result<i64, FmcpError> {
        self.store.count_admins().await
    }

    /// Validate and insert an admin. Email is lowercased by the store;
    /// a duplicate email surfaces as `FmcpError::Conflict`.
    pub async fn create_admin(&self, email: &str, password: &str) -> Result<AdminUser, FmcpError> {
        let email = email.trim();
        if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
            return Err(FmcpError::Config("email must contain '@'".into()));
        }
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(FmcpError::Config(format!(
                "password must be at least {MIN_PASSWORD_LEN} characters"
            )));
        }
        let hash = password::hash_password(password)?;
        self.store.insert_admin(email, &hash).await
    }

    /// Verify credentials and create a session.
    ///
    /// argon2 verification always runs — against a dummy hash when the email
    /// is unknown — so unknown-email and wrong-password take the same path.
    pub async fn login(&self, email: &str, password: &str) -> Result<String, FmcpError> {
        let admin = self.store.get_admin_by_email(email).await?;
        let verified = match &admin {
            Some(admin) => password::verify_password(password, &admin.password_hash)?,
            None => password::verify_dummy(password)?,
        };
        match admin {
            Some(admin) if verified => {
                session::create(&self.store, &admin.id, self.session_ttl).await
            }
            _ => Err(FmcpError::Auth("invalid_credentials".into())),
        }
    }

    pub async fn session_admin(&self, session_id: &str) -> Result<AdminUser, FmcpError> {
        session::admin_for(&self.store, session_id).await
    }

    pub async fn logout(&self, session_id: &str) -> Result<(), FmcpError> {
        session::delete(&self.store, session_id).await
    }
}

#[cfg(test)]
mod reset_tests {
    use super::reset::*;
    use super::*;

    const PASSWORD: &str = "Correct-Horse-42!";

    async fn setup() -> (tempfile::TempDir, AuthService) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
        let auth = AuthService::new(store, Duration::from_secs(3600));
        auth.create_admin("Admin@Example.com", PASSWORD)
            .await
            .unwrap();
        (dir, auth)
    }

    #[test]
    fn policy_requires_length_digit_and_symbol() {
        assert_eq!(
            validate_password_policy("short1!"),
            Err(PolicyViolation::TooShort)
        );
        assert_eq!(
            validate_password_policy("abcdefghijkl!"),
            Err(PolicyViolation::MissingNumber)
        );
        assert_eq!(
            validate_password_policy("abcdefghijk12"),
            Err(PolicyViolation::MissingSymbol)
        );
        assert!(validate_password_policy(PASSWORD).is_ok());
        assert_eq!(generate_reset_token().len(), 43);
    }

    #[test]
    fn expiry_helpers_add_the_fixed_durations() {
        let base = "2026-12-23T00:00:00Z";
        assert_eq!(reset_expiry(base).unwrap(), "2026-12-23T00:30:00Z");
        assert_eq!(cooldown_until(base).unwrap(), "2026-12-23T00:00:45Z");
    }

    #[tokio::test]
    async fn request_issues_token_and_enforces_cooldown() {
        let (_d, auth) = setup().await;
        let t0 = "2026-12-23T00:00:00Z";
        let first = auth
            .request_password_reset_at("admin@example.com", t0)
            .await
            .unwrap();
        let ResetRequest::Send {
            token,
            expires_at,
            email,
        } = first
        else {
            panic!("first request must send");
        };
        assert_eq!(email, "admin@example.com");
        assert_eq!(expires_at, "2026-12-23T00:30:00Z");
        assert_eq!(token.len(), 43);

        // Inside the 45 s window nothing new is issued.
        assert_eq!(
            auth.request_password_reset_at("admin@example.com", "2026-12-23T00:00:44Z")
                .await
                .unwrap(),
            ResetRequest::Cooldown
        );
        // At 45 s a new token replaces the old one.
        let second = auth
            .request_password_reset_at("admin@example.com", "2026-12-23T00:00:45Z")
            .await
            .unwrap();
        assert!(matches!(second, ResetRequest::Send { .. }));
        assert_eq!(
            auth.confirm_password_reset_at(&token, "New-Password-99!", "2026-12-23T00:01:00Z")
                .await
                .unwrap(),
            ConfirmOutcome::TokenInvalid,
            "replaced token must not work"
        );
    }

    #[tokio::test]
    async fn unknown_address_is_indistinguishable_from_cooldown() {
        let (_d, auth) = setup().await;
        assert_eq!(
            auth.request_password_reset_at("nobody@example.com", "2026-12-23T00:00:00Z")
                .await
                .unwrap(),
            ResetRequest::Unknown
        );
    }

    #[tokio::test]
    async fn confirm_updates_password_once_and_revokes_sessions() {
        let (_d, auth) = setup().await;
        let token = match auth
            .request_password_reset_at("admin@example.com", "2026-12-23T00:00:00Z")
            .await
            .unwrap()
        {
            ResetRequest::Send { token, .. } => token,
            other => panic!("expected Send, got {other:?}"),
        };
        let old_session = auth.login("admin@example.com", PASSWORD).await.unwrap();

        let outcome = auth
            .confirm_password_reset_at(&token, "New-Password-99!", "2026-12-23T00:05:00Z")
            .await
            .unwrap();
        assert_eq!(outcome, ConfirmOutcome::Updated);
        assert!(auth.session_admin(&old_session).await.is_err());
        // Replay is rejected with the same outcome as an unknown token.
        assert_eq!(
            auth.confirm_password_reset_at(&token, "Another-Password-88!", "2026-12-23T00:06:00Z")
                .await
                .unwrap(),
            ConfirmOutcome::TokenInvalid
        );
        assert_eq!(
            auth.confirm_password_reset_at(
                "not-a-token",
                "Another-Password-88!",
                "2026-12-23T00:06:00Z"
            )
            .await
            .unwrap(),
            ConfirmOutcome::TokenInvalid
        );
        // Old password no longer works, new one does.
        assert!(auth.login("admin@example.com", PASSWORD).await.is_err());
        assert!(
            auth.login("admin@example.com", "New-Password-99!")
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn confirm_rejects_policy_violation_expiry_and_reuse() {
        let (_d, auth) = setup().await;
        let token = match auth
            .request_password_reset_at("admin@example.com", "2026-12-23T00:00:00Z")
            .await
            .unwrap()
        {
            ResetRequest::Send { token, .. } => token,
            other => panic!("expected Send, got {other:?}"),
        };
        assert_eq!(
            auth.confirm_password_reset_at(&token, "short", "2026-12-23T00:05:00Z")
                .await
                .unwrap(),
            ConfirmOutcome::Policy(PolicyViolation::TooShort)
        );
        assert_eq!(
            auth.confirm_password_reset_at(&token, PASSWORD, "2026-12-23T00:05:00Z")
                .await
                .unwrap(),
            ConfirmOutcome::Reused
        );
        assert_eq!(
            auth.confirm_password_reset_at(&token, "New-Password-99!", "2026-12-23T00:30:00Z")
                .await
                .unwrap(),
            ConfirmOutcome::TokenInvalid,
            "30 minutes is expired"
        );
    }

    #[tokio::test]
    async fn google_login_requires_verified_email_matching_existing_admin() {
        let (_d, auth) = setup().await;
        assert!(
            auth.complete_google_login(true, "admin@example.com")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            auth.complete_google_login(true, "ADMIN@example.com")
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(
            auth.complete_google_login(false, "admin@example.com")
                .await
                .unwrap(),
            None,
            "unverified email must not authenticate"
        );
        assert_eq!(
            auth.complete_google_login(true, "new@example.com")
                .await
                .unwrap(),
            None,
            "unknown email must not authenticate"
        );
        assert_eq!(
            auth.admin_count().await.unwrap(),
            1,
            "Google never creates an admin"
        );
    }
}

#[cfg(test)]
mod tests {
    use fmcp_store::Session;
    use tempfile::TempDir;

    use super::*;

    async fn setup(ttl: Duration) -> (TempDir, Store, AuthService) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
        let auth = AuthService::new(store.clone(), ttl);
        (dir, store, auth)
    }

    #[tokio::test]
    async fn create_admin_validates_email_and_password() {
        let (_dir, _store, auth) = setup(Duration::from_secs(3600)).await;
        assert!(matches!(
            auth.create_admin("nope", "password1234").await,
            Err(FmcpError::Config(_))
        ));
        assert!(matches!(
            auth.create_admin("a@b.c", "short").await,
            Err(FmcpError::Config(_))
        ));
        assert!(
            matches!(
                auth.create_admin("a@b.c", "password123").await,
                Err(FmcpError::Config(_))
            ),
            "11 chars must be rejected by the 12-char minimum"
        );
        auth.create_admin("A@B.C", "password1234").await.unwrap();
        assert_eq!(auth.admin_count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn duplicate_admin_email_is_conflict() {
        let (_dir, _store, auth) = setup(Duration::from_secs(3600)).await;
        auth.create_admin("a@b.c", "password1234").await.unwrap();
        assert!(matches!(
            auth.create_admin("A@b.c", "password1234").await,
            Err(FmcpError::Conflict(_))
        ));
    }

    #[tokio::test]
    async fn login_creates_session_and_logout_invalidates_it() {
        let (_dir, _store, auth) = setup(Duration::from_secs(3600)).await;
        auth.create_admin("a@b.c", "password1234").await.unwrap();

        let session_id = auth.login("A@B.C", "password1234").await.unwrap();
        let admin = auth.session_admin(&session_id).await.unwrap();
        assert_eq!(admin.email, "a@b.c");

        auth.logout(&session_id).await.unwrap();
        assert!(matches!(
            auth.session_admin(&session_id).await,
            Err(FmcpError::Auth(m)) if m == "invalid_credentials"
        ));
    }

    #[tokio::test]
    async fn wrong_password_and_unknown_email_share_one_error() {
        let (_dir, _store, auth) = setup(Duration::from_secs(3600)).await;
        auth.create_admin("a@b.c", "password1234").await.unwrap();

        let wrong = auth.login("a@b.c", "not-the-password").await.unwrap_err();
        let unknown = auth
            .login("missing@b.c", "not-the-password")
            .await
            .unwrap_err();
        assert!(matches!(&wrong, FmcpError::Auth(m) if m == "invalid_credentials"));
        assert_eq!(wrong.to_string(), unknown.to_string());
    }

    #[tokio::test]
    async fn expired_session_is_rejected_and_deleted() {
        let (_dir, store, auth) = setup(Duration::from_secs(3600)).await;
        auth.create_admin("a@b.c", "password1234").await.unwrap();
        let admin = store.get_admin_by_email("a@b.c").await.unwrap().unwrap();
        store
            .insert_session(&Session {
                id: fmcp_core::crypto::sha256_hex("expired-session"),
                admin_id: admin.id,
                expires_at: "2000-01-01T00:00:00Z".into(),
            })
            .await
            .unwrap();

        assert!(matches!(
            auth.session_admin("expired-session").await,
            Err(FmcpError::Auth(m)) if m == "invalid_credentials"
        ));
        assert!(
            store
                .get_session(&fmcp_core::crypto::sha256_hex("expired-session"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn unknown_session_is_rejected() {
        let (_dir, _store, auth) = setup(Duration::from_secs(3600)).await;
        assert!(matches!(
            auth.session_admin("does-not-exist").await,
            Err(FmcpError::Auth(m)) if m == "invalid_credentials"
        ));
    }

    #[tokio::test]
    async fn dummy_hash_never_authenticates_unknown_email() {
        let (_dir, _store, auth) = setup(Duration::from_secs(3600)).await;
        assert!(matches!(
            auth.login("missing@b.c", "fmcp-dummy-password-0000").await,
            Err(FmcpError::Auth(m)) if m == "invalid_credentials"
        ));
    }

    #[tokio::test]
    async fn corrupt_session_expiry_is_storage_error() {
        let (_dir, store, auth) = setup(Duration::from_secs(3600)).await;
        auth.create_admin("a@b.c", "password1234").await.unwrap();
        let admin = store.get_admin_by_email("a@b.c").await.unwrap().unwrap();
        store
            .insert_session(&Session {
                id: fmcp_core::crypto::sha256_hex("corrupt"),
                admin_id: admin.id,
                expires_at: "not-a-timestamp".into(),
            })
            .await
            .unwrap();
        assert!(matches!(
            auth.session_admin("corrupt").await,
            Err(FmcpError::Storage(_))
        ));
    }

    #[tokio::test]
    async fn absurd_session_ttl_is_config_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
        let auth = AuthService::new(store, Duration::MAX);
        auth.create_admin("a@b.c", "password1234").await.unwrap();
        assert!(matches!(
            auth.login("a@b.c", "password1234").await,
            Err(FmcpError::Config(_))
        ));
    }
}
