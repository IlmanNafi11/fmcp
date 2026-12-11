//! `fmcp-server::boot`: startup maintenance shared by `serve` and tests.
//!
//! Boot is best-effort for seeding — a failed seed logs a warning and the
//! server continues, so one bad env pair never takes down a healthy process.
//! Expired-session cleanup is a plain maintenance pass.

use tracing::warn;

use crate::state::AppState;
use fmcp_core::error::FmcpError;

/// Runtime boot sequence: re-seal legacy v1 secrets to v2 (hard error —
/// serving unreadable secrets is never acceptable), delete expired
/// sessions, then seed the first admin from `FMCP_ADMIN_EMAIL` +
/// `FMCP_ADMIN_PASSWORD` when the store has none.
pub async fn run_boot(state: &AppState) -> Result<(), FmcpError> {
    migrate_legacy_secrets(state).await?;
    let now = fmcp_core::datetime::now_rfc3339();
    state.store.delete_expired_sessions(&now).await?;
    prune_events(state).await;
    seed_catalog(state).await;
    seed_first_admin(state).await;
    Ok(())
}

/// Re-seal legacy `v1:` secrets (upstreams + OAuth credentials) to the
/// AAD-bound `v2:` format. Runs before anything serves traffic and
/// propagates failures: booting on top of unreadable secrets would brick
/// every pre-existing upstream silently.
async fn migrate_legacy_secrets(state: &AppState) -> Result<(), FmcpError> {
    let servers = state.mcp_servers_repo().migrate_legacy_secrets().await?;
    let oauth_creds =
        fmcp_store::OAuthCredentialRepo::new(state.store.pool().clone(), state.crypto.clone())
            .migrate_legacy_secrets()
            .await?;
    if servers > 0 || oauth_creds > 0 {
        tracing::info!(servers, oauth_creds, "re-sealed legacy v1 secrets to v2");
    }
    Ok(())
}

/// Best-effort event-log retention: drop rows beyond the newest cap so a
/// long-lived DB cannot grow without bound. Never fails boot.
async fn prune_events(state: &AppState) {
    if let Err(err) = state.events.prune_to_cap().await {
        warn!(error = %err, "event log prune failed; continuing");
    }
}

/// Best-effort built-in catalog seed: insert absent `CATALOG` entries as
/// disabled records. Never fails boot; warns on error.
async fn seed_catalog(state: &AppState) {
    let seeder =
        fmcp_store::catalog::CatalogSeeder::new(state.store.pool().clone(), state.crypto.clone());
    if let Err(err) = seeder.seed_catalog().await {
        warn!(error = %err, "built-in catalog seeding failed; continuing");
    }
}

/// Seed the first admin when the store has zero admins and both env vars are
/// set. Partial env is treated as unset (no half-configured seeding).
///
/// Failure here is a warning, never a boot error (dev fallback decision).
async fn seed_first_admin(state: &AppState) {
    let Some((email, password)) = admin_seed_env() else {
        return;
    };
    // A failed count must not seed on top of existing admins: treat it as
    // "admins exist" and let the operator see the warning instead.
    match state.auth.admin_count().await {
        Ok(0) => {}
        Ok(_) => {
            tracing::debug!("admins already exist; skipping env seeding");
            return;
        }
        Err(err) => {
            warn!(error = %err, "admin count failed; skipping env seeding");
            return;
        }
    }
    if let Err(err) = state.auth.create_admin(&email, &password).await {
        warn!(error = %err, "env admin seeding failed; continuing without a seeded admin");
    }
}

/// Read the seed pair; `Some` only when both `FMCP_ADMIN_EMAIL` and
/// `FMCP_ADMIN_PASSWORD` are non-empty.
fn admin_seed_env() -> Option<(String, String)> {
    let email = std::env::var("FMCP_ADMIN_EMAIL")
        .ok()
        .filter(|v| !v.is_empty());
    let password = std::env::var("FMCP_ADMIN_PASSWORD")
        .ok()
        .filter(|v| !v.is_empty());
    Some((email?, password?))
}
