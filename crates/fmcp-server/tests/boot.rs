//! Boot-sequence integration tests (/ship test gaps): `run_boot` end to
//! end — legacy reseal, expired-session cleanup, event pruning, catalog
//! seeding, and first-admin env seeding. The abort path is the point:
//! an undecryptable legacy secret must FAIL boot, never serve.

use std::sync::Arc;
use std::time::Duration;

use fmcp_auth::AuthService;
use fmcp_core::config::Config;
use fmcp_core::crypto::Crypto;
use fmcp_mcp::types::{AuthConfig, AuthMode, McpServerRecord, ServerStatus, Transport};
use fmcp_server::{AppStateBuilder, boot::run_boot};
use fmcp_store::{Session, Store};
use tokio_util::sync::CancellationToken;

const EMAIL: &str = "a@b.c";
const PASSWORD: &str = "password1234";

async fn fresh_state(dir: &tempfile::TempDir) -> (Store, fmcp_server::AppState) {
    let cfg = Config::from_parts(None, &[]).unwrap();
    let crypto = Arc::new(Crypto::resolve(None, dir.path()).unwrap());
    let store = Store::open(&dir.path().join("fmcp.sqlite")).await.unwrap();
    let state = AppStateBuilder::new()
        .config(Arc::new(cfg))
        .crypto(crypto)
        .store(store.clone())
        .build()
        .unwrap();
    (store, state)
}

// --- enabled upstreams get a live supervisor at boot (restart regression) ---

/// Regression (issue: stuck `connecting` after restart): a server that was
/// enabled+connected before the process stopped must be supervised again
/// after `run_boot` — auto-connected, with no manual disable/enable cycle.
/// Before the fix, `run_boot` never called `start_all`, so no supervisor
/// existed and the read model fell back to `Connecting` forever.
#[tokio::test]
async fn boot_starts_supervisors_for_enabled_servers() {
    let dir = tempfile::tempdir().unwrap();
    let (_store, state) = fresh_state(&dir).await;
    let url = fmcp_mcp::fixture::spawn_echo_http(CancellationToken::new(), None).await;
    let rec = McpServerRecord {
        id: "srv-boot-1".into(),
        slug: "boot-echo".into(),
        name: "Boot Echo".into(),
        transport: Transport::StreamableHttp,
        url: Some(url),
        command: None,
        args: vec![],
        env: Default::default(),
        auth_mode: AuthMode::None,
        auth_config: AuthConfig::default(),
        enabled: true,
        created_at: "2026-12-09T00:00:00Z".into(),
        updated_at: "2026-12-09T00:00:00Z".into(),
        verified_at: None,
    };
    state.mcp_servers_repo().insert(&rec).await.unwrap();

    run_boot(&state).await.unwrap();

    // Poll briefly: connect/discovery is async, but must settle on Connected
    // without any apply_change / disable-enable cycle.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match state.upstreams.status("srv-boot-1") {
            Some(ServerStatus::Connected { tools, .. }) => {
                assert!(tools >= 1, "echo upstream exposes its tools");
                break;
            }
            other => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "enabled server never connected after boot: {other:?}"
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// --- expired sessions are pruned at boot, live ones survive ---

#[tokio::test]
async fn boot_deletes_expired_sessions_only() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = fresh_state(&dir).await;
    // sessions FK to admins: seed the owner first (id must be admin-1's
    // row id — insert_admin mints it, so read it back via login session).
    let auth = AuthService::new(store.clone(), Duration::from_secs(3600));
    auth.create_admin("owner@example.com", PASSWORD)
        .await
        .unwrap();
    let owner_session = auth.login("owner@example.com", PASSWORD).await.unwrap();
    let owner = auth.session_admin(&owner_session).await.unwrap();
    let session = |id: &str, expires_at: &str| Session {
        id: id.into(),
        admin_id: owner.id.clone(),
        expires_at: expires_at.into(),
    };
    store
        .insert_session(&session("expired", "2000-01-01T00:00:00Z"))
        .await
        .unwrap();
    store
        .insert_session(&session("live", "2999-01-01T00:00:00Z"))
        .await
        .unwrap();

    run_boot(&state).await.unwrap();

    assert!(
        store.get_session("expired").await.unwrap().is_none(),
        "expired session pruned"
    );
    assert!(
        store.get_session("live").await.unwrap().is_some(),
        "live session survives boot"
    );
}

// --- event log retention: boot prunes rows older than 30 days (best-effort) ---

#[tokio::test]
async fn boot_prunes_event_log_by_age() {
    let dir = tempfile::tempdir().unwrap();
    let (_store, state) = fresh_state(&dir).await;
    let events = fmcp_store::EventsRepo::new(state.store.pool().clone());
    for (at, message) in [
        ("2026-01-01T00:00:00Z", "boot-test-old"),
        ("2026-12-24T00:00:00Z", "boot-test-fresh"),
    ] {
        sqlx::query(
            "INSERT INTO events (at, level, kind, message) VALUES (?, 'info', 'lifecycle', ?)",
        )
        .bind(at)
        .bind(message)
        .execute(state.store.pool())
        .await
        .unwrap();
    }
    assert_eq!(events.count().await.unwrap(), 2);
    // Keep the fresh row inside the retention window regardless of wall time.
    sqlx::query("UPDATE events SET at = ? WHERE message = 'boot-test-fresh'")
        .bind(fmcp_core::datetime::now_rfc3339())
        .execute(state.store.pool())
        .await
        .unwrap();

    run_boot(&state).await.unwrap();

    assert_eq!(
        events.count().await.unwrap(),
        1,
        "boot prunes rows older than 30 days and keeps the rest"
    );
    let old: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE message = 'boot-test-old'")
            .fetch_one(state.store.pool())
            .await
            .unwrap();
    assert_eq!(old, 0);
}

// --- first-admin seeding: env pair only, only when zero admins ---

#[tokio::test]
async fn boot_seeds_first_admin_from_env_when_none_exist() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = fresh_state(&dir).await;
    // SAFETY: this test is the only env-mutating test in the binary and
    // runs against its own temp store; no other test reads these vars.
    unsafe {
        std::env::set_var("FMCP_ADMIN_EMAIL", "seeded@example.com");
        std::env::set_var("FMCP_ADMIN_PASSWORD", PASSWORD);
    }
    let boot = run_boot(&state).await;
    unsafe {
        std::env::remove_var("FMCP_ADMIN_EMAIL");
        std::env::remove_var("FMCP_ADMIN_PASSWORD");
    }
    boot.unwrap();

    let auth = AuthService::new(store.clone(), Duration::from_secs(3600));
    assert_eq!(
        auth.admin_count().await.unwrap(),
        1,
        "seeded exactly one admin"
    );
    // The seeded admin can actually log in (password stored hashed).
    let session_id = auth.login("seeded@example.com", PASSWORD).await.unwrap();
    let user = auth.session_admin(&session_id).await.unwrap();
    assert_eq!(user.email, "seeded@example.com");
}

#[tokio::test]
async fn boot_does_not_seed_admin_when_one_already_exists() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = fresh_state(&dir).await;
    store
        .insert_admin(EMAIL, &fmcp_core::crypto::hash_password(PASSWORD).unwrap())
        .await
        .unwrap();
    unsafe {
        std::env::set_var("FMCP_ADMIN_EMAIL", "intruder@example.com");
        std::env::set_var("FMCP_ADMIN_PASSWORD", PASSWORD);
    }
    let boot = run_boot(&state).await;
    unsafe {
        std::env::remove_var("FMCP_ADMIN_EMAIL");
        std::env::remove_var("FMCP_ADMIN_PASSWORD");
    }
    boot.unwrap();

    let auth = AuthService::new(store.clone(), Duration::from_secs(3600));
    assert_eq!(
        auth.admin_count().await.unwrap(),
        1,
        "no second admin seeded"
    );
}

// --- abort path: undecryptable legacy secret fails boot HARD ---

#[tokio::test]
async fn boot_aborts_on_undecryptable_legacy_secret() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = fresh_state(&dir).await;
    // Insert a row whose sealed columns look legacy (v1:) but cannot be
    // decrypted — reseal must propagate, and run_boot must abort.
    sqlx::query(
        "INSERT INTO mcp_servers \
         (id, slug, name, transport, url, command, args_json, auth_mode, auth_config_enc, env_enc, enabled, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind("srv-broken")
    .bind("broken")
    .bind("Broken")
    .bind("streamable_http")
    .bind("http://127.0.0.1:9/mcp")
    .bind("")
    .bind("[]")
    .bind("none")
    .bind("v1:notavalidnonce:notavalidct")
    .bind("v1:notavalidnonce:notavalidct")
    .bind(0_i64)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(store.pool())
    .await
    .unwrap();

    let err = run_boot(&state).await.expect_err(
        "boot must abort when a legacy secret cannot be re-sealed — \
         serving unreadable secrets would brick the upstream silently",
    );
    let shown = format!("{err:?}").to_lowercase();
    assert!(
        shown.contains("decrypt") || shown.contains("crypto") || shown.contains("nonce"),
        "abort cause is the secret-decrypt failure: {err:?}"
    );
}
