//! Virtual-key authentication: SHA-256 hash lookup (the indexed
//! `token_hash` equality IS the credential check — no secondary
//! constant-time comparison is meaningful here, the DB index lookup
//! timing dominates), identical failure for
//! malformed/unknown/revoked/expired tokens.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fmcp_core::crypto::sha256_hex;
use fmcp_core::error::FmcpError;
use fmcp_store::VirtualRepo;
use fmcp_store::r#virtual::{Grant, VirtualKey};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Stable failure code for every virtual-key rejection (plan-03 Task 3).
pub const INVALID_API_KEY: &str = "invalid_api_key";

/// Minimum interval between `last_used_at` DB writes per key.
pub const TOUCH_INTERVAL: Duration = Duration::from_secs(60);

/// Soft cap on tracked last-touch entries; past it, stale entries are
/// evicted on the next claim (see `claim_touch`).
const LAST_TOUCH_MAX: usize = 1024;

fn invalid() -> FmcpError {
    FmcpError::Auth(INVALID_API_KEY.into())
}

/// A key that passed authentication, with its grants for the MCP path.
#[derive(Debug, Clone)]
pub struct AuthenticatedKey {
    pub key_id: String,
    pub name: String,
    pub display_id: String,
    pub grants: Vec<Grant>,
}

/// Pure gate: should this auth write `last_used_at` to the DB?
pub fn should_touch(last: Option<Instant>, now: Instant) -> bool {
    match last {
        None => true,
        Some(last) => now.duration_since(last) >= TOUCH_INTERVAL,
    }
}

/// Resolves virtual keys from the store. Holds in-memory last-touch times so
/// the hot auth path writes `last_used_at` at most once per key per minute.
pub struct VirtualKeyAuth {
    repo: Arc<VirtualRepo>,
    last_touch: Mutex<HashMap<String, Instant>>,
}

impl VirtualKeyAuth {
    pub fn new(repo: Arc<VirtualRepo>) -> Self {
        Self {
            repo,
            last_touch: Mutex::new(HashMap::new()),
        }
    }

    /// Look up a plaintext token; return the stored key row.
    ///
    /// Fails with `FmcpError::Auth("invalid_api_key")` identically for
    /// malformed, unknown, revoked, and expired tokens. On success,
    /// `last_used_at` is stamped best-effort, throttled to once per
    /// [`TOUCH_INTERVAL`] per key.
    pub async fn authenticate(&self, token: &str) -> Result<VirtualKey, FmcpError> {
        if token.is_empty() {
            return Err(invalid());
        }
        let hash = sha256_hex(token);
        let Some(key) = self.repo.get_key_by_token_hash(&hash).await? else {
            return Err(invalid());
        };
        if key.revoked_at.is_some() {
            return Err(invalid());
        }
        if let Some(expires_at) = &key.expires_at {
            let expires = OffsetDateTime::parse(expires_at, &Rfc3339).map_err(|_| invalid())?;
            if expires <= OffsetDateTime::now_utc() {
                return Err(invalid());
            }
        }
        if self.claim_touch(&key.id) {
            // Best-effort: a failed stamp never rejects a valid key.
            let _ = self.touch(&key.id).await;
        }
        Ok(key)
    }

    /// Like [`Self::authenticate`], with grants loaded for the MCP path.
    pub async fn authenticate_key(&self, token: &str) -> Result<AuthenticatedKey, FmcpError> {
        let key = self.authenticate(token).await?;
        let grants = self.repo.grants_for_key(&key.id).await?;
        Ok(AuthenticatedKey {
            key_id: key.id,
            name: key.name,
            display_id: key.display_id,
            grants,
        })
    }

    /// Claim the per-key touch slot if the interval has elapsed. Returns
    /// true when the caller should perform the DB write. The slot is
    /// consumed even if that write then fails (best-effort stamping), so a
    /// broken DB is not hammered on every request.
    fn claim_touch(&self, key_id: &str) -> bool {
        let now = Instant::now();
        let mut last_touch = self
            .last_touch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !should_touch(last_touch.get(key_id).copied(), now) {
            return false;
        }
        last_touch.insert(key_id.to_owned(), now);
        // Bound memory: entries for keys silent longer than the touch
        // interval are useless (their next auth reclaims the slot
        // anyway), so evict them opportunistically on insert. Without
        // this the map grows one entry per distinct key forever.
        if last_touch.len() > LAST_TOUCH_MAX {
            last_touch.retain(|_, at| now.duration_since(*at) < TOUCH_INTERVAL);
        }
        true
    }

    /// Stamp `last_used_at` with the current time. Internal only: the
    /// throttled entry point is [`Self::authenticate`]; an unthrottled
    /// public stamp would let any caller force a DB write per request.
    async fn touch(&self, key_id: &str) -> Result<(), FmcpError> {
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|e| FmcpError::Internal(format!("timestamp formatting failed: {e}")))?;
        self.repo.touch_last_used(key_id, &now).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_touch_first_time_and_after_interval() {
        let now = Instant::now();
        assert!(should_touch(None, now));
        assert!(!should_touch(Some(now), now));
        assert!(!should_touch(Some(now), now + Duration::from_secs(59)));
        assert!(should_touch(Some(now), now + Duration::from_secs(60)));
        assert!(should_touch(Some(now), now + Duration::from_secs(3600)));
    }

    #[tokio::test]
    async fn touch_throttle_writes_at_most_once_per_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = fmcp_store::Store::open(&dir.path().join("fmcp.sqlite"))
            .await
            .unwrap();
        let repo = Arc::new(VirtualRepo::new(store.pool().clone()));
        let (key, _plaintext) = repo
            .create_key(&fmcp_store::r#virtual::NewKey {
                name: "k".into(),
                expires_at: None,
            })
            .await
            .unwrap();
        let auth = VirtualKeyAuth::new(repo.clone());
        // First touch claims the slot and performs the write path; the stamp
        // is best-effort. A second immediate touch must be gated out.
        assert!(auth.claim_touch(&key.id), "first touch claims the slot");
        assert!(
            !auth.claim_touch(&key.id),
            "immediate second touch is gated"
        );
        // Direct touch() still writes unconditionally.
        auth.touch(&key.id).await.unwrap();
        let stamped = repo.get_key(&key.id).await.unwrap().unwrap();
        assert!(stamped.last_used_at.is_some());
    }

    #[tokio::test]
    async fn authenticate_success_stamps_last_used_failure_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = fmcp_store::Store::open(&dir.path().join("fmcp.sqlite"))
            .await
            .unwrap();
        let repo = Arc::new(VirtualRepo::new(store.pool().clone()));
        let (key, plaintext) = repo
            .create_key(&fmcp_store::r#virtual::NewKey {
                name: "k".into(),
                expires_at: None,
            })
            .await
            .unwrap();
        let auth = VirtualKeyAuth::new(repo.clone());

        // Failed authentication must not stamp.
        assert!(auth.authenticate("fmk_bogus-token").await.is_err());
        let before = repo.get_key(&key.id).await.unwrap().unwrap();
        assert!(before.last_used_at.is_none(), "failure must not stamp");

        // Successful authentication stamps last_used_at.
        auth.authenticate(&plaintext).await.unwrap();
        let after = repo.get_key(&key.id).await.unwrap().unwrap();
        assert!(
            after.last_used_at.is_some(),
            "successful authenticate() must stamp last_used_at"
        );
    }

    #[tokio::test]
    async fn concurrent_claim_touch_has_exactly_one_winner() {
        // /ship test gap: the throttle claim is mutex-guarded; N racing
        // claims for one key must yield exactly one DB-touch winner and
        // leave the map unpoisoned.
        let dir = tempfile::tempdir().unwrap();
        let store = fmcp_store::Store::open(&dir.path().join("fmcp.sqlite"))
            .await
            .unwrap();
        let repo = Arc::new(VirtualRepo::new(store.pool().clone()));
        let (key, _plaintext) = repo
            .create_key(&fmcp_store::r#virtual::NewKey {
                name: "k".into(),
                expires_at: None,
            })
            .await
            .unwrap();
        let auth = Arc::new(VirtualKeyAuth::new(repo.clone()));

        let mut handles = Vec::new();
        for _ in 0..32 {
            let auth = auth.clone();
            let id = key.id.clone();
            handles.push(tokio::spawn(async move { auth.claim_touch(&id) }));
        }
        let mut winners = 0;
        for h in handles {
            if h.await.unwrap() {
                winners += 1;
            }
        }
        assert_eq!(winners, 1, "exactly one racing claim may win the slot");
    }

    #[tokio::test]
    async fn concurrent_authenticate_same_key_all_succeed_and_stamp_once() {
        // /ship test gap: concurrent authenticate() with one valid key —
        // every caller succeeds (the touch race must never reject a
        // valid key) and last_used_at ends up stamped.
        let dir = tempfile::tempdir().unwrap();
        let store = fmcp_store::Store::open(&dir.path().join("fmcp.sqlite"))
            .await
            .unwrap();
        let repo = Arc::new(VirtualRepo::new(store.pool().clone()));
        let (key, plaintext) = repo
            .create_key(&fmcp_store::r#virtual::NewKey {
                name: "k".into(),
                expires_at: None,
            })
            .await
            .unwrap();
        let auth = Arc::new(VirtualKeyAuth::new(repo.clone()));

        let mut handles = Vec::new();
        for _ in 0..16 {
            let auth = auth.clone();
            let token = plaintext.clone();
            handles.push(tokio::spawn(async move { auth.authenticate(&token).await }));
        }
        for h in handles {
            h.await
                .unwrap()
                .expect("valid key must authenticate under race");
        }
        let stamped = repo.get_key(&key.id).await.unwrap().unwrap();
        assert!(
            stamped.last_used_at.is_some(),
            "racing authentications stamp last_used_at"
        );
    }
}
