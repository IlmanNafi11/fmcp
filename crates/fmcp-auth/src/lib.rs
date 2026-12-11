//! `fmcp-auth`: admin login, sessions, and the in-memory login throttle.

pub mod password;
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
