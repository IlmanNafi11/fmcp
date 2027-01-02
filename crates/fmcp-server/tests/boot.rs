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
    // Insert an account whose sealed columns look legacy (v1:) but cannot
    // be decrypted — reseal must propagate, and run_boot must abort.
    sqlx::query(
        "INSERT INTO mcp_servers \
         (id, slug, name, transport, url, command, args_json, auth_mode, enabled, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind("srv-broken")
    .bind("broken")
    .bind("Broken")
    .bind("streamable_http")
    .bind("http://127.0.0.1:9/mcp")
    .bind("")
    .bind("[]")
    .bind("none")
    .bind(0_i64)
    .bind("2026-01-01T00:00:00Z")
    .bind("2026-01-01T00:00:00Z")
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mcp_server_accounts \
         (id, server_id, name, handle, is_primary, email, enabled, auth_config_enc, env_enc, created_at, updated_at) \
         VALUES ('acct-broken', 'srv-broken', 'Broken', 'acctbrok', 1, NULL, 1, ?, ?, \
         '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .bind("v1:notavalidnonce:notavalidct")
    .bind("v1:notavalidnonce:notavalidct")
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

// --- N14: the whole boot reseal is one transaction per repo ---

fn legacy_creds(token: &str) -> String {
    serde_json::to_string(&fmcp_mcp::types::StoredCredentials {
        client_id: "client".into(),
        client_secret: None,
        access_token: token.into(),
        refresh_token: None,
        expires_at: "2999-01-01T00:00:00Z".into(),
        scope: None,
        token_type: None,
    })
    .unwrap()
}

/// Seed one upstream row plus one credential row. `legacy` seals both in the
/// pre-AAD v1 format (what an upgrade leaves behind); otherwise they are
/// current v2 rows under their row contexts.
async fn seed_secrets_row(store: &Store, state: &fmcp_server::AppState, id: &str, legacy: bool) {
    let crypto = state.crypto.clone();
    let account_id = format!("acct{}", id.replace('-', ""));
    let handle = fmcp_store::accounts::handle_for_id(&account_id);
    let auth_json = serde_json::to_string(&AuthConfig::default()).unwrap();
    let ctx_auth = format!("account_auth:{account_id}");
    let ctx_env = format!("account_env:{account_id}");
    let (auth, env) = if legacy {
        (
            crypto.encrypt(&auth_json).unwrap(),
            crypto.encrypt("{}").unwrap(),
        )
    } else {
        (
            crypto.encrypt_ctx(&auth_json, &ctx_auth).unwrap(),
            crypto.encrypt_ctx("{}", &ctx_env).unwrap(),
        )
    };
    assert_eq!(auth.starts_with("v1:"), legacy, "fixture shape for {id}");
    sqlx::query(
        "INSERT INTO mcp_servers \
         (id, slug, name, transport, url, command, args_json, auth_mode, enabled, created_at, updated_at) \
         VALUES (?, ?, 'N', 'streamable_http', 'http://127.0.0.1:9/mcp', NULL, '[]', 'oauth2_code', 0, 't', 't')",
    )
    .bind(id)
    .bind(id)
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mcp_server_accounts \
         (id, server_id, name, handle, is_primary, email, enabled, auth_config_enc, env_enc, created_at, updated_at) \
         VALUES (?, ?, 'N', ?, 1, NULL, 0, ?, ?, 't', 't')",
    )
    .bind(&account_id)
    .bind(id)
    .bind(&handle)
    .bind(&auth)
    .bind(&env)
    .execute(store.pool())
    .await
    .unwrap();
    let sealed = if legacy {
        crypto.encrypt(&legacy_creds(&format!("tok-{id}"))).unwrap()
    } else {
        crypto
            .encrypt_ctx(
                &legacy_creds(&format!("tok-{id}")),
                &format!("oauth_cred:{account_id}"),
            )
            .unwrap()
    };
    sqlx::query(
        "INSERT INTO oauth_credentials (account_id, credentials_enc, updated_at) VALUES (?, ?, 't')",
    )
    .bind(&account_id)
    .bind(&sealed)
    .execute(store.pool())
    .await
    .unwrap();
}

async fn sealed_columns(store: &Store, id: &str) -> (String, String, String) {
    let server: (String, String) = sqlx::query_as(
        "SELECT a.auth_config_enc, a.env_enc FROM mcp_server_accounts a \
         JOIN mcp_servers s ON s.id = a.server_id \
         WHERE s.id = ? AND a.is_primary = 1",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    let creds: String = sqlx::query_scalar(
        "SELECT o.credentials_enc FROM oauth_credentials o \
         JOIN mcp_server_accounts a ON a.id = o.account_id \
         WHERE a.server_id = ? AND a.is_primary = 1",
    )
    .bind(id)
    .fetch_one(store.pool())
    .await
    .unwrap();
    (server.0, server.1, creds)
}

/// N14: the v1→v2 reseal runs at boot, before any traffic, over every
/// pre-existing row an upgrade left behind. It used to be one autocommit
/// write per row, so a fleet of legacy rows meant thousands of separate
/// commits. The whole pass is one `BEGIN IMMEDIATE` transaction per repo, so
/// it either lands for every row or for none — and a row already sealed
/// contextually is never rewritten.
#[tokio::test]
async fn boot_reseal_migrates_every_legacy_row_and_leaves_current_rows_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = fresh_state(&dir).await;
    for (i, legacy) in [(0, true), (1, true), (2, false)] {
        seed_secrets_row(&store, &state, &format!("srv-n14-{i}"), legacy).await;
    }
    let current_before = sealed_columns(&store, "srv-n14-2").await;

    run_boot(&state).await.unwrap();

    for i in 0..3 {
        let id = format!("srv-n14-{i}");
        let rec = state
            .mcp_servers_repo()
            .get(&id)
            .await
            .unwrap()
            .expect("row survives reseal");
        assert_eq!(rec.auth_config, AuthConfig::default(), "resealed {id}");
        let stored =
            fmcp_store::OAuthCredentialRepo::new(store.pool().clone(), state.crypto.clone())
                .load(&id)
                .await
                .unwrap()
                .expect("credentials row");
        assert_eq!(
            stored.access_token,
            format!("tok-{id}"),
            "resealed creds {id}"
        );
    }
    assert_eq!(
        sealed_columns(&store, "srv-n14-2").await,
        current_before,
        "an already-current row is never rewritten"
    );
}

/// N14: the reseal is all-or-nothing. A row that cannot be decrypted aborts
/// boot (unchanged contract), and because the pass is one transaction, not
/// one row of it has been resealed — no half-migrated fleet. The credential
/// pass has the same guarantee in its own transaction.
#[tokio::test]
async fn boot_reseal_failure_leaves_every_row_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = fresh_state(&dir).await;
    seed_secrets_row(&store, &state, "srv-n14-good", true).await;
    let good_before = sealed_columns(&store, "srv-n14-good").await;

    // A second legacy account whose ciphertext cannot be decrypted: valid
    // token shape, garbage bytes.
    let corrupt = "v1:AAAAAAAAAAAAAAAA:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    sqlx::query(
        "INSERT INTO mcp_servers \
         (id, slug, name, transport, url, command, args_json, auth_mode, enabled, created_at, updated_at) \
         VALUES ('srv-n14-bad', 'srv-n14-bad', 'N', 'streamable_http', 'http://127.0.0.1:9/mcp', NULL, '[]', 'none', 0, 't', 't')",
    )
    .execute(store.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO mcp_server_accounts \
         (id, server_id, name, handle, is_primary, email, enabled, auth_config_enc, env_enc, created_at, updated_at) \
         VALUES ('acctbadn14', 'srv-n14-bad', 'N', 'acctbadn', 1, NULL, 0, ?, ?, 't', 't')",
    )
    .bind(corrupt)
    .bind(corrupt)
    .execute(store.pool())
    .await
    .unwrap();

    run_boot(&state)
        .await
        .expect_err("an undecryptable legacy row must still abort boot");
    let after_account_failure = sealed_columns(&store, "srv-n14-good").await;
    assert_eq!(
        (
            after_account_failure.0.as_str(),
            after_account_failure.1.as_str()
        ),
        (good_before.0.as_str(), good_before.1.as_str()),
        "the failed account pass must not reseal any account row: one transaction"
    );
    assert!(
        after_account_failure.2.starts_with("v2:"),
        "the earlier OAuth pass commits in its own transaction"
    );

    // Same guarantee for the credentials pass: with the upstream row fixed,
    // one corrupt credential row leaves the good one legacy.
    sqlx::query("DELETE FROM mcp_servers WHERE id = 'srv-n14-bad'")
        .execute(store.pool())
        .await
        .unwrap();
    let creds_before = sealed_columns(&store, "srv-n14-good").await.2;
    let good_account: String = sqlx::query_scalar(
        "SELECT id FROM mcp_server_accounts WHERE server_id = 'srv-n14-good' AND is_primary = 1",
    )
    .fetch_one(store.pool())
    .await
    .unwrap();
    sqlx::query("DELETE FROM oauth_credentials WHERE account_id = ?")
        .bind(&good_account)
        .execute(store.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO oauth_credentials (account_id, credentials_enc, updated_at) VALUES (?, ?, 't')",
    )
    .bind(&good_account)
    .bind(corrupt)
    .execute(store.pool())
    .await
    .unwrap();
    run_boot(&state)
        .await
        .expect_err("an undecryptable credential row must still abort boot");
    assert_eq!(
        sealed_columns(&store, "srv-n14-good").await.2,
        corrupt.to_owned(),
        "a failed credentials pass reseals nothing, including the row it replaced"
    );
    assert_ne!(creds_before, corrupt);
}

/// U9: a pre-U9 OAuth credential row (old `oauth_cred:{server_id}` AAD) is
/// re-sealed at boot under `oauth_cred:{account_id}` for the server's primary
/// account and loads through the account-keyed repo; the old context no
/// longer decrypts it.
#[tokio::test]
async fn boot_reseals_pre_u9_oauth_row_to_primary_account_context() {
    let dir = tempfile::tempdir().unwrap();
    let (store, state) = fresh_state(&dir).await;
    let rec = McpServerRecord {
        id: "srv-u9".into(),
        slug: "srv-u9".into(),
        name: "U9 OAuth".into(),
        transport: Transport::StreamableHttp,
        url: Some("http://127.0.0.1:9/mcp".into()),
        command: None,
        args: vec![],
        env: Default::default(),
        auth_mode: AuthMode::OAuth2Code,
        auth_config: AuthConfig::default(),
        enabled: false,
        created_at: "2027-01-01T00:00:00Z".into(),
        updated_at: "2027-01-01T00:00:00Z".into(),
        verified_at: None,
    };
    state.mcp_servers_repo().insert(&rec).await.unwrap();
    let primary = state
        .accounts_repo()
        .primary_for_server("srv-u9")
        .await
        .unwrap()
        .expect("primary account");
    let crypto = Crypto::resolve(None, dir.path()).unwrap();
    let creds = fmcp_mcp::types::StoredCredentials {
        client_id: "legacy-client".into(),
        client_secret: None,
        access_token: "tok-legacy".into(),
        refresh_token: Some("refresh-legacy".into()),
        expires_at: "2999-01-01T00:00:00Z".into(),
        scope: None,
        token_type: Some("Bearer".into()),
    };
    let old = crypto
        .encrypt_ctx(&serde_json::to_string(&creds).unwrap(), "oauth_cred:srv-u9")
        .unwrap();
    sqlx::query(
        "INSERT INTO oauth_credentials (account_id, credentials_enc, updated_at) \
         VALUES (?, ?, 't')",
    )
    .bind(&primary.id)
    .bind(&old)
    .execute(store.pool())
    .await
    .unwrap();

    run_boot(&state).await.unwrap();

    let enc: String =
        sqlx::query_scalar("SELECT credentials_enc FROM oauth_credentials WHERE account_id = ?")
            .bind(&primary.id)
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_ne!(enc, old, "boot must re-seal under the account context");
    assert!(enc.starts_with("v2:"));
    assert!(
        crypto.decrypt_ctx(&enc, "oauth_cred:srv-u9").is_err(),
        "old server context must no longer decrypt the re-sealed row"
    );
    let repo = fmcp_store::OAuthCredentialRepo::new(store.pool().clone(), Arc::new(crypto));
    let loaded = repo.load(&primary.id).await.unwrap().expect("account row");
    assert_eq!(loaded.access_token, "tok-legacy");
    assert_eq!(loaded.refresh_token.as_deref(), Some("refresh-legacy"));
}
