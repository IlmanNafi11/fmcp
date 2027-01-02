//! Virtual-key, grant and rotation tests over the real SQLite store.

use super::*;

#[tokio::test]
async fn create_key_returns_token_once_and_db_stores_hash_only() {
    let (_d, repo) = open_repo().await;
    let (key, plaintext) = repo
        .create_key(&NewKey {
            name: "CI pipeline".into(),
            expires_at: None,
        })
        .await
        .unwrap();

    assert_eq!(plaintext.len(), 47, "fmk_ + 32 bytes base64url = 47 chars");
    assert!(plaintext.starts_with("fmk_"));

    // The plaintext appears nowhere in the DB; only hash + the
    // non-secret display label (no key material, /ship low).
    let (hash, prefix): (String, String) =
        sqlx::query_as("SELECT token_hash, display_id FROM virtual_keys WHERE id = ?")
            .bind(&key.id)
            .fetch_one(repo.pool())
            .await
            .unwrap();
    assert_eq!(hash, sha256_hex(&plaintext));
    assert_ne!(
        prefix,
        &plaintext[..8],
        "display_id must not embed token material"
    );
    assert!(prefix.starts_with("fmk_"), "display label shape: {prefix}");
    assert!(!hash.contains(&plaintext), "hash must not embed the token");

    // Lookup by hash finds the key.
    let found = repo
        .get_key_by_token_hash(&sha256_hex(&plaintext))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, key.id);
    assert_eq!(found.name, "CI pipeline");
    assert!(found.revoked_at.is_none());
}

#[tokio::test]
async fn revoke_keeps_record_and_hash_lookup_still_finds() {
    let (_d, repo) = open_repo().await;
    let (key, plaintext) = repo
        .create_key(&NewKey {
            name: "temp".into(),
            expires_at: None,
        })
        .await
        .unwrap();

    repo.revoke_key(&key.id).await.unwrap();
    let revoked = repo.get_key(&key.id).await.unwrap().unwrap();
    assert!(revoked.revoked_at.is_some());

    let found = repo
        .get_key_by_token_hash(&sha256_hex(&plaintext))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, key.id);
    assert!(found.revoked_at.is_some());
}

#[tokio::test]
async fn key_delete_cascades_grants() {
    let (_d, repo) = open_repo().await;
    let _primary = seed_primary_server(&repo, "srv-1").await;
    let (key, _token) = repo
        .create_key(&NewKey {
            name: "k".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    repo.set_grants(
        &key.id,
        &[Grant {
            target: GrantTarget::Server("srv-1".into()),
            server_id: None,
            account_id: None,
            tool_pattern: Some("*".into()),
            mode: GrantMode::All,
        }],
    )
    .await
    .unwrap();
    let grants = repo.grants_for_key(&key.id).await.unwrap();
    assert_eq!(grants.len(), 1);

    repo.delete_key(&key.id).await.unwrap();
    assert!(repo.get_key(&key.id).await.unwrap().is_none());
    assert!(repo.grants_for_key(&key.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn grants_are_unique_per_key_target_pattern_mode() {
    let (_d, repo) = open_repo().await;
    let _primary = seed_primary_server(&repo, "srv-1").await;
    let (key, _token) = repo
        .create_key(&NewKey {
            name: "k".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    let include = Grant {
        target: GrantTarget::Server("srv-1".into()),
        server_id: None,
        account_id: None,
        tool_pattern: Some("create_*".into()),
        mode: GrantMode::Include,
    };
    // Duplicate include grant (same pattern) collides with the UNIQUE index.
    let err = repo
        .set_grants(&key.id, &[include.clone(), include])
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_core::error::FmcpError::Conflict(_)));

    // Duplicate `all` grant: tool_pattern is NULL there, so uniqueness must
    // treat NULL as '' (same pair twice → conflict, not silently distinct).
    let all = Grant {
        target: GrantTarget::Server("srv-1".into()),
        server_id: None,
        account_id: None,
        tool_pattern: None,
        mode: GrantMode::All,
    };
    let err = repo
        .set_grants(&key.id, &[all.clone(), all])
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_core::error::FmcpError::Conflict(_)));
}

/// D2: `server_id` round-trips through set_grants/grants_for_key;
/// `None` (legacy unscoped) reads back as `None`, and the same exact
/// tool pattern scoped to two different servers inside one VMCP is
/// two distinct grants (the extended UNIQUE must not collide them).
#[tokio::test]
async fn scoped_grants_roundtrip_and_coexist() {
    let (_d, repo) = open_repo().await;
    let primary_a = seed_primary_server(&repo, "srv-a").await;
    let primary_b = seed_primary_server(&repo, "srv-b").await;
    let (key, _token) = repo
        .create_key(&NewKey {
            name: "k".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    let scoped_a = Grant {
        target: GrantTarget::Vmcp("vmcp-1".into()),
        server_id: Some("srv-a".into()),
        account_id: Some(primary_a.clone()),
        tool_pattern: Some("get_users".into()),
        mode: GrantMode::Include,
    };
    let scoped_b = Grant {
        target: GrantTarget::Vmcp("vmcp-1".into()),
        server_id: Some("srv-b".into()),
        account_id: Some(primary_b.clone()),
        tool_pattern: Some("get_users".into()),
        mode: GrantMode::Include,
    };
    let wide = Grant {
        target: GrantTarget::Vmcp("vmcp-1".into()),
        server_id: Some("srv-a".into()),
        account_id: Some(primary_a),
        tool_pattern: Some("get_*".into()),
        mode: GrantMode::Include,
    };
    repo.set_grants(&key.id, &[scoped_a.clone(), scoped_b.clone(), wide.clone()])
        .await
        .unwrap();
    let grants = repo.grants_for_key(&key.id).await.unwrap();
    assert_eq!(grants.len(), 3);
    assert!(grants.contains(&scoped_a));
    assert!(grants.contains(&scoped_b));
    assert!(grants.contains(&wide));

    // Exact duplicate of a scoped grant still conflicts.
    let err = repo
        .set_grants(&key.id, &[scoped_a.clone(), scoped_a])
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_core::error::FmcpError::Conflict(_)));
}

/// Regression (CI run 48959625461): a deferred BEGIN that reads before
/// writing fails with `database is locked` (SQLITE_BUSY_SNAPSHOT) when a
/// concurrent writer commits between the read and the write. set_grants
/// now opens with BEGIN IMMEDIATE, so its writes must succeed even while
/// an external writer keeps committing. A deferred BEGIN would still be
/// inside its read snapshot and fail here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_grants_survives_concurrent_writer_commits() {
    let (_d, repo) = open_repo().await;
    let _primary = seed_primary_server(&repo, "srv-1").await;
    let (key, _token) = repo
        .create_key(&NewKey {
            name: "k".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    let grant = Grant {
        target: GrantTarget::Server("srv-1".into()),
        server_id: None,
        account_id: None,
        tool_pattern: None,
        mode: GrantMode::All,
    };
    let cancel = std::sync::Arc::new(tokio::sync::Notify::new());
    let writer = {
        let pool = repo.pool().clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let mut i = 0u64;
            loop {
                tokio::select! {
                    _ = cancel.notified() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(1)) => {}
                }
                let _ = sqlx::query(
                    "INSERT INTO events (at, level, message) \
                     VALUES ('2026-01-01T00:00:00Z', 'info', ?)",
                )
                .bind(format!("hammer-{i}"))
                .execute(&pool)
                .await;
                i += 1;
            }
        })
    };
    let mut result = Ok(());
    for _ in 0..30 {
        if let Err(e) = repo.set_grants(&key.id, std::slice::from_ref(&grant)).await {
            result = Err(e);
            break;
        }
    }
    cancel.notify_one();
    let _ = writer.await;
    result.unwrap();
    assert_eq!(repo.grants_for_key(&key.id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn touch_last_used_stamps_timestamp() {
    let (_d, repo) = open_repo().await;
    let (key, _token) = repo
        .create_key(&NewKey {
            name: "k".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    assert!(
        repo.get_key(&key.id)
            .await
            .unwrap()
            .unwrap()
            .last_used_at
            .is_none()
    );
    repo.touch_last_used(&key.id, "2026-12-10T00:00:00Z")
        .await
        .unwrap();
    assert_eq!(
        repo.get_key(&key.id).await.unwrap().unwrap().last_used_at,
        Some("2026-12-10T00:00:00Z".into())
    );
}

/// Pre-0009 upgrade path (B4): a database written by the old schema
/// (with `token_prefix` holding a token-derived value) must migrate
/// without losing rows, and every existing row's display_id must be
/// backfilled from its UUID by 0010 — never keep the token-derived
/// value. 0009 stays byte-identical to what shipped because sqlx
/// verifies migration checksums; the backfill is its own migration.
/// Migrations 0001–0008 are applied from the shipped files verbatim,
/// legacy rows (incl. a revoked one) are inserted, then 0009 and
/// 0010 run from their files.
#[tokio::test]
async fn migration_0009_0010_backfills_display_id_on_existing_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", db.display()))
        .await
        .unwrap();
    for sql in [
        include_str!("../../../migrations/0001_init.sql"),
        include_str!("../../../migrations/0002_session_indexes.sql"),
        include_str!("../../../migrations/0003_mcp_servers.sql"),
        include_str!("../../../migrations/0004_oauth_credentials.sql"),
        include_str!("../../../migrations/0005_catalog.sql"),
        include_str!("../../../migrations/0006_virtual_mcp.sql"),
        include_str!("../../../migrations/0007_virtual_keys.sql"),
        include_str!("../../../migrations/0008_event_log.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    // Pre-upgrade rows: token_prefix holds 4 chars of token secret.
    // One live, one revoked — the backfill is row-independent and
    // must rewrite both (a revoked key's prefix is still a leaked
    // token fragment when shown in the admin list).
    let legacy_id = "9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d";
    let revoked_id = "3f5c2a10-7e8b-4c1d-9a2e-5b6d8f0a1c3d";
    sqlx::query(
        "INSERT INTO virtual_keys \
         (id, name, token_hash, token_prefix, created_at) \
         VALUES (?, 'legacy', 'hash-1', 'fmk_AbCd', '2026-01-01T00:00:00Z')",
    )
    .bind(legacy_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_keys \
         (id, name, token_hash, token_prefix, created_at, revoked_at) \
         VALUES (?, 'revoked', 'hash-2', 'fmk_Zz9Q', '2026-01-02T00:00:00Z', \
         '2026-02-01T00:00:00Z')",
    )
    .bind(revoked_id)
    .execute(&pool)
    .await
    .unwrap();
    // The shipped 0009 (rename only) and 0010 (backfill), verbatim.
    sqlx::raw_sql(include_str!(
        "../../../migrations/0009_virtual_key_display_id.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0010_virtual_key_display_id_backfill.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    for sql in [
        include_str!("../../../migrations/0011_grant_server_scope.sql"),
        include_str!("../../../migrations/0012_password_reset_tokens.sql"),
        include_str!("../../../migrations/0013_server_icons_and_slug_registry.sql"),
        include_str!("../../../migrations/0014_virtual_mcp_enabled.sql"),
        include_str!("../../../migrations/0015_virtual_key_preset_owner_rotation.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let repo = VirtualRepo::new(pool);
    let keys = repo.list_keys().await.unwrap();
    assert_eq!(keys.len(), 2, "existing rows survive migration");
    let by_id: std::collections::BTreeMap<&str, &str> = keys
        .iter()
        .map(|k| (k.id.as_str(), k.display_id.as_str()))
        .collect();
    assert_eq!(
        by_id[legacy_id], "fmk_…9b1d",
        "display_id backfilled from UUID, token-derived value gone"
    );
    assert_eq!(
        by_id[revoked_id], "fmk_…3f5c",
        "revoked rows are backfilled too"
    );
    let got = repo
        .get_key(legacy_id)
        .await
        .unwrap()
        .expect("row readable");
    assert_eq!(got.name, "legacy");

    // A grant referencing a migrated key still resolves (the rename
    // must not orphan virtual_key_grants rows).
    sqlx::query(
        "INSERT INTO virtual_key_grants \
         (id, key_id, target_kind, target_id, tool_pattern, mode) \
         VALUES ('grant-1', ?, 'server', 'srv-1', '', 'all')",
    )
    .bind(legacy_id)
    .execute(repo.pool())
    .await
    .unwrap();

    // Fresh installs (all migrations via Store::open) agree with the
    // backfill derivation, and the repo still creates keys.
    let (_d2, repo2) = open_repo().await;
    let (fresh, _token) = repo2
        .create_key(&NewKey {
            name: "fresh".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    assert_eq!(fresh.display_id, format!("fmk_…{}", &fresh.id[..4]));
}

/// D2 upgrade path: a 0010 database with live legacy grants is migrated
/// forward through 0020 — 0011 keeps every row verbatim, the parent
/// servers and VMCP seeded here give 0018 accounts to fan out to, and
/// 0020's account rebuild preserves them all (target-wide VMCP grants
/// fan out to both member primaries, never narrowed or widened). The
/// extended UNIQUE then admits the same pattern scoped to two different
/// accounts while an exact duplicate still conflicts. Fresh installs
/// agree via Store::open.
#[tokio::test]
async fn migration_0011_to_0020_preserves_legacy_grants_and_fans_out_to_primaries() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", db.display()))
        .await
        .unwrap();
    for sql in [
        include_str!("../../../migrations/0001_init.sql"),
        include_str!("../../../migrations/0002_session_indexes.sql"),
        include_str!("../../../migrations/0003_mcp_servers.sql"),
        include_str!("../../../migrations/0004_oauth_credentials.sql"),
        include_str!("../../../migrations/0005_catalog.sql"),
        include_str!("../../../migrations/0006_virtual_mcp.sql"),
        include_str!("../../../migrations/0007_virtual_keys.sql"),
        include_str!("../../../migrations/0008_event_log.sql"),
        include_str!("../../../migrations/0009_virtual_key_display_id.sql"),
        include_str!("../../../migrations/0010_virtual_key_display_id_backfill.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let key_id = "9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d";
    let revoked_id = "3f5c2a10-7e8b-4c1d-9a2e-5b6d8f0a1c3d";
    for (id, name, hash, _revoked) in [
        (key_id, "legacy", "hash-1", false),
        (revoked_id, "revoked", "hash-2", true),
    ] {
        sqlx::query(
            "INSERT INTO virtual_keys \
             (id, name, token_hash, display_id, created_at, revoked_at) \
             VALUES (?, ?, ?, ?, '2026-01-01T00:00:00Z', ?)",
        )
        .bind(id)
        .bind(name)
        .bind(hash)
        .bind(format!("fmk_…{}", &id[..4]))
        .bind(if _revoked {
            Some("2026-02-01T00:00:00Z")
        } else {
            None
        })
        .execute(&pool)
        .await
        .unwrap();
    }
    // Parent servers and a VMCP with one rule per server so migration 0018
    // has accounts to backfill and 0020's NOT NULL rebuild succeeds.
    for id in ["srv-a", "srv-b"] {
        sqlx::query(
            "INSERT INTO mcp_servers (id, slug, name, transport, url, command, args_json, \
             env_enc, auth_mode, auth_config_enc, enabled, created_at, updated_at) \
             VALUES (?, ?, 'Server', 'streamable_http', NULL, NULL, '[]', '', 'none', '', 1, \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        )
        .bind(id)
        .bind(format!("slug-{id}"))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO virtual_mcps (id, slug, name, description, created_at, updated_at) \
         VALUES ('vmcp-1', 'design', 'Design', NULL, '2026-01-01T00:00:00Z', \
         '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_mcp_tools (id, vmcp_id, server_id, tool_pattern, mode) \
         VALUES ('rule-a', 'vmcp-1', 'srv-a', '*', 'include'), \
                ('rule-b', 'vmcp-1', 'srv-b', '*', 'include')",
    )
    .execute(&pool)
    .await
    .unwrap();
    // Legacy grants in the pre-0011 shape (no server_id column):
    // an `all` grant, a pattern include, a pattern exclude, and
    // one on a revoked key — the rebuild must preserve all four.
    for (gid, kid, pattern, mode) in [
        ("g-all", key_id, "", "all"),
        ("g-inc", key_id, "get_*", "include"),
        ("g-exc", key_id, "delete_*", "exclude"),
        ("g-rev", revoked_id, "get_*", "include"),
    ] {
        sqlx::query(
            "INSERT INTO virtual_key_grants \
             (id, key_id, target_kind, target_id, tool_pattern, mode) \
             VALUES (?, ?, 'vmcp', 'vmcp-1', ?, ?)",
        )
        .bind(gid)
        .bind(kid)
        .bind(pattern)
        .bind(mode)
        .execute(&pool)
        .await
        .unwrap();
    }

    sqlx::raw_sql(include_str!(
        "../../../migrations/0011_grant_server_scope.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    for sql in [
        include_str!("../../../migrations/0012_password_reset_tokens.sql"),
        include_str!("../../../migrations/0013_server_icons_and_slug_registry.sql"),
        include_str!("../../../migrations/0014_virtual_mcp_enabled.sql"),
        include_str!("../../../migrations/0015_virtual_key_preset_owner_rotation.sql"),
        include_str!("../../../migrations/0016_event_telemetry.sql"),
        include_str!("../../../migrations/0017_drop_app_meta.sql"),
        include_str!("../../../migrations/0018_multi_account.sql"),
        include_str!("../../../migrations/0019_event_account_identity.sql"),
        include_str!("../../../migrations/0020_multi_account_cleanup.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }

    let primary_a: String = sqlx::query_scalar(
        "SELECT id FROM mcp_server_accounts WHERE server_id = 'srv-a' AND is_primary = 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let primary_b: String = sqlx::query_scalar(
        "SELECT id FROM mcp_server_accounts WHERE server_id = 'srv-b' AND is_primary = 1",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let repo = VirtualRepo::new(pool);
    let migrated = repo.grants_for_key(key_id).await.unwrap();
    assert_eq!(
        migrated.len(),
        6,
        "three legacy grants fan out to both member primaries: {migrated:?}"
    );
    assert!(
        migrated
            .iter()
            .all(|g| g.account_id.is_some() && g.server_id.is_some()),
        "every migrated row targets an account and derives its server: {migrated:?}"
    );
    for (server_id, account_id) in [("srv-a", &primary_a), ("srv-b", &primary_b)] {
        assert!(migrated.contains(&Grant {
            target: GrantTarget::Vmcp("vmcp-1".into()),
            server_id: Some(server_id.into()),
            account_id: Some(account_id.clone()),
            tool_pattern: None,
            mode: GrantMode::All,
        }));
        assert!(migrated.contains(&Grant {
            target: GrantTarget::Vmcp("vmcp-1".into()),
            server_id: Some(server_id.into()),
            account_id: Some(account_id.clone()),
            tool_pattern: Some("get_*".into()),
            mode: GrantMode::Include,
        }));
    }
    assert_eq!(
        repo.grants_for_key(revoked_id).await.unwrap().len(),
        2,
        "revoked key's grant survives the rebuild too"
    );

    // The extended UNIQUE admits the same pattern on two accounts…
    let scoped = |srv: &str, account: &str| Grant {
        target: GrantTarget::Vmcp("vmcp-1".into()),
        server_id: Some(srv.into()),
        account_id: Some(account.into()),
        tool_pattern: Some("get_users".into()),
        mode: GrantMode::Include,
    };
    repo.set_grants(
        key_id,
        &[scoped("srv-a", &primary_a), scoped("srv-b", &primary_b)],
    )
    .await
    .unwrap();
    let after = repo.grants_for_key(key_id).await.unwrap();
    assert_eq!(after.len(), 2);
    assert!(after.contains(&scoped("srv-a", &primary_a)));
    assert!(after.contains(&scoped("srv-b", &primary_b)));

    // …while an exact duplicate still conflicts.
    let err = repo
        .set_grants(
            key_id,
            &[scoped("srv-a", &primary_a), scoped("srv-a", &primary_a)],
        )
        .await
        .unwrap_err();
    assert!(matches!(err, fmcp_core::error::FmcpError::Conflict(_)));

    // Fresh installs run the same 0011 and agree.
    let (_d2, repo2) = open_repo().await;
    let (fresh_key, _token) = repo2
        .create_key(&NewKey {
            name: "fresh".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    assert!(
        repo2
            .grants_for_key(&fresh_key.id)
            .await
            .unwrap()
            .is_empty()
    );
}

fn all_grant() -> Grant {
    Grant {
        target: GrantTarget::Server("srv-1".into()),
        server_id: Some("srv-1".into()),
        account_id: None,
        tool_pattern: None,
        mode: GrantMode::All,
    }
}

/// Migration 0015 upgrade path: a pre-0015 database with a legacy key
/// and grant migrated forward reads null preset, null owner, zero
/// rotation count and null lineage, keeps authenticating, and the CHECK
/// rejects any preset outside the four allowed values.
#[tokio::test]
async fn migration_0015_legacy_rows_read_null_preset_and_check_rejects_bad_preset() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.db");
    let pool = sqlx::SqlitePool::connect(&format!("sqlite://{}?mode=rwc", db.display()))
        .await
        .unwrap();
    for sql in [
        include_str!("../../../migrations/0001_init.sql"),
        include_str!("../../../migrations/0002_session_indexes.sql"),
        include_str!("../../../migrations/0003_mcp_servers.sql"),
        include_str!("../../../migrations/0004_oauth_credentials.sql"),
        include_str!("../../../migrations/0005_catalog.sql"),
        include_str!("../../../migrations/0006_virtual_mcp.sql"),
        include_str!("../../../migrations/0007_virtual_keys.sql"),
        include_str!("../../../migrations/0008_event_log.sql"),
        include_str!("../../../migrations/0009_virtual_key_display_id.sql"),
        include_str!("../../../migrations/0010_virtual_key_display_id_backfill.sql"),
        include_str!("../../../migrations/0011_grant_server_scope.sql"),
        include_str!("../../../migrations/0012_password_reset_tokens.sql"),
        include_str!("../../../migrations/0013_server_icons_and_slug_registry.sql"),
        include_str!("../../../migrations/0014_virtual_mcp_enabled.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let legacy_id = "9b1deb4d-3b7d-4bad-9bdd-2b0d7b3dcb6d";
    sqlx::query(
        "INSERT INTO virtual_keys \
         (id, name, token_hash, display_id, created_at, expires_at) \
         VALUES (?, 'legacy', 'hash-1', 'fmk_…9b1d', '2026-01-01T00:00:00Z', \
         '2099-01-01T00:00:00Z')",
    )
    .bind(legacy_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO virtual_key_grants \
         (id, key_id, target_kind, target_id, server_id, tool_pattern, mode) \
         VALUES ('g-1', ?, 'server', 'srv-1', 'srv-1', '', 'all')",
    )
    .bind(legacy_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../migrations/0015_virtual_key_preset_owner_rotation.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    for sql in [
        include_str!("../../../migrations/0016_event_telemetry.sql"),
        include_str!("../../../migrations/0017_drop_app_meta.sql"),
        include_str!("../../../migrations/0018_multi_account.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let repo = VirtualRepo::new(pool.clone());
    let key = repo
        .get_key(legacy_id)
        .await
        .unwrap()
        .expect("row readable");
    assert_eq!(key.expiry_preset, None);
    assert_eq!(key.created_by_email, None);
    assert_eq!(key.rotation_count, 0);
    assert_eq!(key.rotated_from_id, None);
    assert_eq!(key.status_at(OffsetDateTime::now_utc()), KeyStatus::Active);
    assert_eq!(repo.grants_for_key(legacy_id).await.unwrap().len(), 1);

    let bad = sqlx::query("UPDATE virtual_keys SET expiry_preset = '45d' WHERE id = ?")
        .bind(legacy_id)
        .execute(&pool)
        .await;
    assert!(
        bad.is_err(),
        "CHECK must reject preset outside the four values"
    );
    let ok = sqlx::query("UPDATE virtual_keys SET expiry_preset = '90d' WHERE id = ?")
        .bind(legacy_id)
        .execute(&pool)
        .await;
    assert!(ok.is_ok(), "allowed preset is accepted");
}

#[tokio::test]
async fn create_key_with_grants_writes_both_tables_and_refuses_empty() {
    let (_d, repo) = open_repo().await;
    let primary = seed_primary_server(&repo, "srv-1").await;
    let input = NewKeyWithGrants {
        name: "design ops".into(),
        expiry_preset: Some("90d".into()),
        expires_at: Some("2027-03-24T09:00:00Z".into()),
        created_by_email: Some("alan@example.com".into()),
        grants: vec![
            all_grant(),
            Grant {
                target: GrantTarget::Vmcp("vmcp-1".into()),
                server_id: Some("srv-1".into()),
                account_id: Some(primary),
                tool_pattern: None,
                mode: GrantMode::All,
            },
        ],
    };
    let (key, token) = repo.create_key_with_grants(&input).await.unwrap();
    assert!(token.starts_with("fmk_"));
    assert_eq!(key.expiry_preset.as_deref(), Some("90d"));
    assert_eq!(key.created_by_email.as_deref(), Some("alan@example.com"));
    assert_eq!(key.rotation_count, 0);
    assert_eq!(key.rotated_from_id, None);
    assert_eq!(key.expires_at.as_deref(), Some("2027-03-24T09:00:00Z"));
    let stored = repo.grants_for_key(&key.id).await.unwrap();
    assert_eq!(stored.len(), 2);

    // The token is never stored, only its hash.
    let row = repo.get_key(&key.id).await.unwrap().unwrap();
    assert_eq!(row, key);
    let token_hash: String = sqlx::query_scalar("SELECT token_hash FROM virtual_keys WHERE id = ?")
        .bind(&key.id)
        .fetch_one(repo.pool())
        .await
        .unwrap();
    assert_eq!(token_hash, sha256_hex(&token));

    // Empty grants refused before any write.
    let empty = NewKeyWithGrants {
        name: "empty".into(),
        expiry_preset: Some("never".into()),
        expires_at: None,
        created_by_email: None,
        grants: vec![],
    };
    let err = repo.create_key_with_grants(&empty).await.unwrap_err();
    assert!(matches!(err, FmcpError::Conflict(_)), "got {err:?}");
    assert_eq!(repo.list_keys().await.unwrap().len(), 1);
}

/// A forced grant-insert failure rolls the key row back: no key without
/// grants, no grants without a key.
#[tokio::test]
async fn create_key_with_grants_rolls_back_on_grant_failure() {
    let (_d, repo) = open_repo().await;
    let _primary = seed_primary_server(&repo, "srv-1").await;
    let before = repo.list_keys().await.unwrap().len();
    let dup = all_grant();
    let input = NewKeyWithGrants {
        name: "broken".into(),
        expiry_preset: Some("30d".into()),
        expires_at: Some("2026-12-31T00:00:00Z".into()),
        created_by_email: Some("a@b.c".into()),
        grants: vec![dup.clone(), dup],
    };
    let err = repo.create_key_with_grants(&input).await.unwrap_err();
    assert!(matches!(err, FmcpError::Conflict(_)), "got {err:?}");
    assert_eq!(repo.list_keys().await.unwrap().len(), before);
    let grants: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM virtual_key_grants")
        .fetch_one(repo.pool())
        .await
        .unwrap();
    let keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM virtual_keys")
        .fetch_one(repo.pool())
        .await
        .unwrap();
    assert_eq!((keys, grants), (0, 0));
}

/// Saving the same preset never moves `expires_at`; changing the preset
/// on an Active key recomputes it; a change on a non-Active key is
/// `KeyNotActive`, while an identical body is a no-op success.
#[tokio::test]
async fn update_key_keeps_expiry_for_same_preset_and_refuses_inactive_change() {
    let (_d, repo) = open_repo().await;
    let primary = seed_primary_server(&repo, "srv-1").await;
    let original_expiry = "2099-03-24T09:00:00Z";
    let (key, _token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "design ops".into(),
            expiry_preset: Some("90d".into()),
            expires_at: Some(original_expiry.into()),
            created_by_email: Some("a@b.c".into()),
            grants: vec![all_grant()],
        })
        .await
        .unwrap();

    // Same preset, new name, new grants: expiry kept byte-identical.
    let new_grant = Grant {
        target: GrantTarget::Vmcp("vmcp-1".into()),
        server_id: Some("srv-1".into()),
        account_id: Some(primary.clone()),
        tool_pattern: None,
        mode: GrantMode::All,
    };
    let updated = repo
        .update_key(
            &key.id,
            &UpdateKey {
                name: Some("design ops (laptop)".into()),
                expiry_preset: Some("90d".into()),
                expires_at: Some("2099-02-01T00:00:00Z".into()),
                grants: Some(vec![new_grant.clone()]),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.expires_at.as_deref(), Some(original_expiry));
    assert_eq!(updated.name, "design ops (laptop)");
    assert_eq!(updated.expiry_preset.as_deref(), Some("90d"));
    assert_eq!(repo.grants_for_key(&key.id).await.unwrap(), vec![new_grant]);

    // Different preset on an Active key recomputes from the sent value.
    let updated = repo
        .update_key(
            &key.id,
            &UpdateKey {
                name: None,
                expiry_preset: Some("1y".into()),
                expires_at: Some("2098-01-01T00:00:00Z".into()),
                grants: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.expiry_preset.as_deref(), Some("1y"));
    assert_eq!(updated.expires_at.as_deref(), Some("2098-01-01T00:00:00Z"));

    // Non-Active key: a real change is refused, an identical body is not.
    repo.revoke_key(&key.id).await.unwrap();
    let err = repo
        .update_key(
            &key.id,
            &UpdateKey {
                name: Some("renamed".into()),
                ..UpdateKey::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, FmcpError::KeyNotActive), "got {err:?}");
    let noop = repo
        .update_key(
            &key.id,
            &UpdateKey {
                name: Some("design ops (laptop)".into()),
                expiry_preset: Some("1y".into()),
                expires_at: None,
                grants: Some(vec![Grant {
                    target: GrantTarget::Vmcp("vmcp-1".into()),
                    server_id: Some("srv-1".into()),
                    account_id: Some(primary),
                    tool_pattern: None,
                    mode: GrantMode::All,
                }]),
            },
        )
        .await
        .unwrap();
    assert_eq!(noop.name, "design ops (laptop)");
    assert!(noop.revoked_at.is_some());
}

/// Expired key: changing it returns `KeyNotActive`; expired beats active.
#[tokio::test]
async fn update_expired_key_is_conflict() {
    let (_d, repo) = open_repo().await;
    let _primary = seed_primary_server(&repo, "srv-1").await;
    let (key, _token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "old".into(),
            expiry_preset: Some("30d".into()),
            expires_at: Some("2000-01-01T00:00:00Z".into()),
            created_by_email: None,
            grants: vec![all_grant()],
        })
        .await
        .unwrap();
    assert_eq!(key.status_at(OffsetDateTime::now_utc()), KeyStatus::Expired);
    let err = repo
        .update_key(
            &key.id,
            &UpdateKey {
                expiry_preset: Some("1y".into()),
                expires_at: Some("2098-01-01T00:00:00Z".into()),
                ..UpdateKey::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, FmcpError::KeyNotActive), "got {err:?}");
    let still = repo.get_key(&key.id).await.unwrap().unwrap();
    assert_eq!(still.expiry_preset.as_deref(), Some("30d"));
    assert_eq!(still.expires_at.as_deref(), Some("2000-01-01T00:00:00Z"));
}

/// Rotate revokes the old key and mints a replacement with the same name,
/// preset, absolute expiry and grant rows in one transaction; a second
/// rotate is `KeyNotActive`.
#[tokio::test]
async fn rotate_key_mints_replacement_copies_grants_and_revokes_old() {
    let (_d, repo) = open_repo().await;
    let primary = seed_primary_server(&repo, "srv-1").await;
    let scoped = Grant {
        target: GrantTarget::Vmcp("vmcp-1".into()),
        server_id: Some("srv-1".into()),
        account_id: Some(primary),
        tool_pattern: Some("search_*".into()),
        mode: GrantMode::Include,
    };
    let (old, old_token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "design ops".into(),
            expiry_preset: Some("90d".into()),
            expires_at: Some("2099-03-10T08:00:00Z".into()),
            created_by_email: Some("alan@example.com".into()),
            grants: vec![all_grant(), scoped.clone()],
        })
        .await
        .unwrap();

    let (replacement, new_token) = repo
        .rotate_key(&old.id, Some("rotator@example.com"))
        .await
        .unwrap();
    assert_ne!(replacement.id, old.id);
    assert_ne!(new_token, old_token);
    assert_eq!(replacement.name, old.name);
    assert_eq!(replacement.expiry_preset, old.expiry_preset);
    assert_eq!(replacement.expires_at, old.expires_at);
    assert_eq!(replacement.rotation_count, 1);
    assert_eq!(
        replacement.rotated_from_id.as_deref(),
        Some(old.id.as_str())
    );
    assert_eq!(
        replacement.created_by_email.as_deref(),
        Some("rotator@example.com")
    );
    assert_eq!(
        replacement.status_at(OffsetDateTime::now_utc()),
        KeyStatus::Active
    );

    let old_after = repo.get_key(&old.id).await.unwrap().unwrap();
    assert!(old_after.revoked_at.is_some());
    assert_eq!(old_after.rotated_from_id, None);
    assert_eq!(
        old_after.status_at(OffsetDateTime::now_utc()),
        KeyStatus::Revoked
    );
    let replacement_grants = repo.grants_for_key(&replacement.id).await.unwrap();
    assert_eq!(replacement_grants.len(), 2);
    assert!(replacement_grants.contains(&scoped));

    // The replacement token authenticates; the old one no longer resolves.
    let found = repo
        .get_key_by_token_hash(&sha256_hex(&new_token))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.id, replacement.id);
    let old_hash_found = repo
        .get_key_by_token_hash(&sha256_hex(&old_token))
        .await
        .unwrap()
        .unwrap();
    assert!(old_hash_found.revoked_at.is_some());

    // A second rotate on the old key is `KeyNotActive`; nothing new lands.
    let err = repo
        .rotate_key(&old.id, Some("rotator@example.com"))
        .await
        .unwrap_err();
    assert!(matches!(err, FmcpError::KeyNotActive), "got {err:?}");
    assert_eq!(repo.list_keys().await.unwrap().len(), 2);

    // Unknown id is NotFound.
    let err = repo.rotate_key("missing", None).await.unwrap_err();
    assert!(matches!(err, FmcpError::NotFound(_)), "got {err:?}");
}

/// A failed replacement insert rolls the revoke back: the old key stays
/// active and no replacement row exists.
#[tokio::test]
async fn rotate_key_failure_leaves_old_key_active() {
    let (_d, repo) = open_repo().await;
    let _primary = seed_primary_server(&repo, "srv-1").await;
    let (old, _token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "design ops".into(),
            expiry_preset: Some("never".into()),
            expires_at: None,
            created_by_email: None,
            grants: vec![all_grant()],
        })
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_rotate BEFORE INSERT ON virtual_keys \
         WHEN NEW.rotated_from_id IS NOT NULL \
         BEGIN SELECT RAISE(ABORT, 'forced rotate failure'); END",
    )
    .execute(repo.pool())
    .await
    .unwrap();
    let err = repo.rotate_key(&old.id, None).await.unwrap_err();
    assert!(
        matches!(err, FmcpError::Database(_) | FmcpError::Storage(_)),
        "got {err:?}"
    );
    let old_after = repo.get_key(&old.id).await.unwrap().unwrap();
    assert!(old_after.revoked_at.is_none(), "old key must stay active");
    assert_eq!(repo.list_keys().await.unwrap().len(), 1);
}

/// Two racing rotates yield exactly one revoked old key and one
/// replacement; the loser gets `KeyNotActive`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_rotates_produce_one_replacement() {
    let (_d, repo) = open_repo().await;
    let _primary = seed_primary_server(&repo, "srv-1").await;
    let (old, _token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "race".into(),
            expiry_preset: Some("never".into()),
            expires_at: None,
            created_by_email: None,
            grants: vec![all_grant()],
        })
        .await
        .unwrap();
    let repo = std::sync::Arc::new(repo);
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let repo = repo.clone();
        let barrier = barrier.clone();
        let id = old.id.clone();
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            repo.rotate_key(&id, Some("racer@example.com")).await
        }));
    }
    let mut ok = 0;
    let mut conflict = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok((replacement, _token)) => {
                assert_eq!(
                    replacement.rotated_from_id.as_deref(),
                    Some(old.id.as_str())
                );
                ok += 1;
            }
            Err(FmcpError::KeyNotActive) => conflict += 1,
            Err(other) => panic!("unexpected rotate error: {other:?}"),
        }
    }
    assert_eq!((ok, conflict), (1, 1), "exactly one rotate wins");
    let keys = repo.list_keys().await.unwrap();
    assert_eq!(keys.len(), 2);
    let revoked = keys
        .iter()
        .filter(|k| k.status_at(OffsetDateTime::now_utc()) == KeyStatus::Revoked)
        .count();
    assert_eq!(revoked, 1);
}

/// The list summary carries distinct target ids and counts only rows
/// with a real scope or tool pattern; no per-key queries.
#[tokio::test]
async fn list_keys_with_summary_returns_distinct_ids_and_scoped_rows() {
    let (_d, repo) = open_repo().await;
    let primary_1 = seed_primary_server(&repo, "srv-1").await;
    let primary_2 = seed_primary_server(&repo, "srv-2").await;
    let (with_grants, _token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "with grants".into(),
            expiry_preset: Some("never".into()),
            expires_at: None,
            created_by_email: Some("a@b.c".into()),
            grants: vec![
                all_grant(),
                // Duplicate target, different mode row: still one id.
                Grant {
                    target: GrantTarget::Server("srv-1".into()),
                    server_id: Some("srv-1".into()),
                    account_id: None,
                    tool_pattern: Some("get_*".into()),
                    mode: GrantMode::Include,
                },
                Grant {
                    target: GrantTarget::Vmcp("vmcp-1".into()),
                    server_id: Some("srv-1".into()),
                    account_id: Some(primary_1.clone()),
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
                Grant {
                    target: GrantTarget::Vmcp("vmcp-1".into()),
                    server_id: Some("srv-1".into()),
                    account_id: Some(primary_1),
                    tool_pattern: Some("secret_*".into()),
                    mode: GrantMode::Exclude,
                },
                Grant {
                    target: GrantTarget::Vmcp("vmcp-2".into()),
                    server_id: Some("srv-2".into()),
                    account_id: Some(primary_2),
                    tool_pattern: None,
                    mode: GrantMode::All,
                },
            ],
        })
        .await
        .unwrap();
    let (no_grants, _token) = repo
        .create_key(&NewKey {
            name: "legacy".into(),
            expires_at: None,
        })
        .await
        .unwrap();

    let rows = repo.list_keys_with_summary().await.unwrap();
    assert_eq!(rows.len(), 2);
    let a = rows.iter().find(|r| r.key.id == with_grants.id).unwrap();
    assert_eq!(a.summary.server_ids, vec!["srv-1".to_string()]);
    assert_eq!(
        a.summary.vmcp_ids,
        vec!["vmcp-1".to_string(), "vmcp-2".to_string()]
    );
    // scoped rows: srv-1 include pattern and vmcp-1 exclude pattern.
    // Pattern-less all rows are not scoped after the server_id column drop.
    assert_eq!(a.summary.scoped_rows, 2);
    let b = rows.iter().find(|r| r.key.id == no_grants.id).unwrap();
    assert_eq!(b.summary, GrantsSummary::default());
}

/// Per-account grants round-trip, summarize distinct accounts in first-seen
/// order, and rotate copies every account-scoped row.
#[tokio::test]
async fn account_scoped_grants_roundtrip_summary_and_rotate() {
    let (_d, repo) = open_repo().await;
    let servers = mcp_servers(&repo).await;
    insert_server(&servers, "srv-a", "srva").await;
    let primary = primary_account(&repo, "srv-a").await;
    let personal = insert_extra_account(&repo, "srv-a", "Personal").await;
    let grants = vec![
        Grant {
            target: GrantTarget::Server("srv-a".into()),
            server_id: Some("srv-a".into()),
            account_id: Some(personal.clone()),
            tool_pattern: Some("list_*".into()),
            mode: GrantMode::Include,
        },
        Grant {
            target: GrantTarget::Vmcp("vmcp-1".into()),
            server_id: Some("srv-a".into()),
            account_id: Some(primary.clone()),
            tool_pattern: Some("search_*".into()),
            mode: GrantMode::Exclude,
        },
        Grant {
            target: GrantTarget::Server("srv-a".into()),
            server_id: Some("srv-a".into()),
            account_id: Some(primary.clone()),
            tool_pattern: None,
            mode: GrantMode::All,
        },
    ];
    let (key, _token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "accounts".into(),
            expiry_preset: Some("never".into()),
            expires_at: None,
            created_by_email: None,
            grants: grants.clone(),
        })
        .await
        .unwrap();
    assert_eq!(repo.grants_for_key(&key.id).await.unwrap(), grants);

    let rows = repo.list_keys_with_summary().await.unwrap();
    let summary = &rows[0].summary;
    assert_eq!(summary.server_ids, vec!["srv-a"]);
    assert_eq!(summary.vmcp_ids, vec!["vmcp-1"]);
    assert_eq!(summary.account_ids, vec![personal, primary]);
    assert_eq!(summary.scoped_rows, 2);

    let (replacement, _new_token) = repo
        .rotate_key(&key.id, Some("rotator@example.com"))
        .await
        .unwrap();
    assert_eq!(repo.grants_for_key(&replacement.id).await.unwrap(), grants);
}

/// Legacy account-less input resolves the server's primary account for both
/// server targets and server-scoped VMCP grants; the resolved rows round-trip
/// and rotate copies their account ids. Migration 0020 makes NULL account ids
/// impossible.
#[tokio::test]
async fn legacy_grants_read_as_primary_and_rotate_preserves_scope() {
    let (_d, repo) = open_repo().await;
    let primary = seed_primary_server(&repo, "srv-a").await;

    let legacy_grants = vec![
        Grant {
            target: GrantTarget::Server("srv-a".into()),
            server_id: Some("srv-a".into()),
            account_id: None,
            tool_pattern: None,
            mode: GrantMode::All,
        },
        Grant {
            target: GrantTarget::Vmcp("vmcp-1".into()),
            server_id: Some("srv-a".into()),
            account_id: None,
            tool_pattern: Some("get_*".into()),
            mode: GrantMode::Include,
        },
    ];
    let (written, _token) = repo
        .create_key_with_grants(&NewKeyWithGrants {
            name: "legacy write".into(),
            expiry_preset: Some("never".into()),
            expires_at: None,
            created_by_email: None,
            grants: legacy_grants,
        })
        .await
        .unwrap();
    let resolved = repo.grants_for_key(&written.id).await.unwrap();
    assert_eq!(resolved.len(), 2);
    assert_eq!(resolved[0].account_id.as_deref(), Some(primary.as_str()));
    assert_eq!(resolved[1].account_id.as_deref(), Some(primary.as_str()));
    assert_eq!(resolved[0].server_id.as_deref(), Some("srv-a"));
    assert_eq!(resolved[1].server_id.as_deref(), Some("srv-a"));

    let null_insert = sqlx::query(
        "INSERT INTO virtual_key_grants \
         (id, key_id, target_kind, target_id, account_id, tool_pattern, mode) \
         VALUES ('g-null', ?, 'server', 'srv-a', NULL, '', 'all')",
    )
    .bind(&written.id)
    .execute(repo.pool())
    .await;
    assert!(
        null_insert.is_err(),
        "0020 requires an account on every grant row"
    );

    let rows = repo.list_keys_with_summary().await.unwrap();
    let summary = rows
        .iter()
        .find(|row| row.key.id == written.id)
        .unwrap()
        .summary
        .clone();
    assert_eq!(summary.account_ids, vec![primary.clone()]);
    assert_eq!(summary.scoped_rows, 1);

    let (replacement, _new_token) = repo.rotate_key(&written.id, None).await.unwrap();
    assert_eq!(
        repo.grants_for_key(&replacement.id).await.unwrap(),
        resolved
    );
    let stored: Vec<(String, String)> = sqlx::query_as(
        "SELECT target_id, account_id FROM virtual_key_grants \
         WHERE key_id = ? ORDER BY rowid",
    )
    .bind(&replacement.id)
    .fetch_all(repo.pool())
    .await
    .unwrap();
    assert_eq!(
        stored,
        vec![
            ("srv-a".to_string(), primary.clone()),
            ("vmcp-1".to_string(), primary),
        ]
    );
}

/// Status boundary: a revoked key reads revoked even when expired; an
/// expired key reads expired; an expiry at exactly `now` is expired.
#[tokio::test]
async fn status_is_revoked_beats_expired_beats_active() {
    let (_d, repo) = open_repo().await;
    let (mut key, _token) = repo
        .create_key(&NewKey {
            name: "k".into(),
            expires_at: None,
        })
        .await
        .unwrap();
    let now = OffsetDateTime::now_utc();
    assert_eq!(key.status_at(now), KeyStatus::Active);
    key.expires_at = Some(now.format(&Rfc3339).unwrap());
    assert_eq!(key.status_at(now), KeyStatus::Expired, "<= now is expired");
    key.revoked_at = Some("2026-01-01T00:00:00Z".into());
    assert_eq!(key.status_at(now), KeyStatus::Revoked);
    key.expires_at = Some("2099-01-01T00:00:00Z".into());
    assert_eq!(key.status_at(now), KeyStatus::Revoked);
}
